//! Pure logic of the DXGI hooks (`dll/src/render/dxgi_hook.rs`). No Windows calls, no dependencies, so every
//! rule that must hold on the Present path is tested on the host. All types here are lock-free and never
//! allocate after construction.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::*};

/// Vtable slot numbers (index of the function pointer, counting IUnknown's three first). Derived from the
/// interface inheritance chains and cross-checked against the field order of the `*_Vtbl` structs in the
/// `windows` 0.62.2 crate sources.
pub mod slot {
    /// IDXGIFactory::CreateSwapChain (IUnknown 0-2, IDXGIObject 3-6, IDXGIFactory 7..=11).
    pub const FACTORY_CREATE_SWAPCHAIN: usize = 10;
    /// IDXGIFactory2::CreateSwapChainForHwnd (IDXGIFactory1 12-13, IDXGIFactory2 14..).
    pub const FACTORY2_CREATE_FOR_HWND: usize = 15;
    pub const FACTORY2_CREATE_FOR_CORE_WINDOW: usize = 16;
    pub const FACTORY2_CREATE_FOR_COMPOSITION: usize = 24;
    /// IDXGISwapChain (IDXGIDeviceSubObject GetDevice = 7): Present, GetDesc, ResizeBuffers.
    pub const SWAPCHAIN_PRESENT: usize = 8;
    pub const SWAPCHAIN_GET_DESC: usize = 12;
    pub const SWAPCHAIN_RESIZE_BUFFERS: usize = 13;
    /// IDXGISwapChain1 starts at 18 (GetDesc1); Present1 is its fifth method.
    pub const SWAPCHAIN1_PRESENT1: usize = 22;
    /// IDXGISwapChain2 29..=35, IDXGISwapChain3 36..=39 (ResizeBuffers1 last).
    pub const SWAPCHAIN3_RESIZE_BUFFERS1: usize = 39;
    /// Highest slot index each interface must have for the slot above to exist (vtable length - 1).
    pub const FACTORY_LAST: usize = 11;
    pub const FACTORY2_LAST: usize = 24;
    pub const SWAPCHAIN_LAST: usize = 17;
    pub const SWAPCHAIN1_LAST: usize = 28;
    pub const SWAPCHAIN3_LAST: usize = 39;
    /// IUnknown::QueryInterface, ::Release.
    pub const QUERY_INTERFACE: usize = 0;
    pub const RELEASE: usize = 2;
}

/// `DXGI_PRESENT_TEST`: such a Present draws nothing and must not be touched.
pub const DXGI_PRESENT_TEST: u32 = 0x1;

// ---------------------------------------------------------------------------------------------------------
// Present statistics
// ---------------------------------------------------------------------------------------------------------

/// What `PresentStats::record` found worth logging.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StatsEvent {
    /// This was the very first call.
    pub first: bool,
    /// Set on every `period`-th call.
    pub report: Option<Report>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Report {
    pub calls: u64,
    pub window_calls: u64,
    pub window_ms: u64,
    pub switches_total: u64,
    pub switches_window: u64,
}

impl Report {
    /// Presents per second over the window.
    pub fn rate(&self) -> f64 {
        if self.window_ms == 0 { 0.0 } else { self.window_calls as f64 * 1000.0 / self.window_ms as f64 }
    }
}

/// Counts presents, thread switches (the calling thread differs from the previous caller's) and the rate over
/// each window of `period` calls. Safe to call from several threads at once; exactly one caller gets each
/// report (the one whose increment lands on a multiple of `period`).
pub struct PresentStats {
    period: u64,
    calls: AtomicU64,
    last_tid: AtomicU32,
    switches: AtomicU64,
    window_start_ms: AtomicU64,
    window_start_switches: AtomicU64,
}

impl PresentStats {
    pub const fn new(period: u64) -> PresentStats {
        PresentStats {
            period,
            calls: AtomicU64::new(0),
            last_tid: AtomicU32::new(0),
            switches: AtomicU64::new(0),
            window_start_ms: AtomicU64::new(0),
            window_start_switches: AtomicU64::new(0),
        }
    }

    pub fn calls(&self) -> u64 {
        self.calls.load(Relaxed)
    }

    pub fn switches(&self) -> u64 {
        self.switches.load(Relaxed)
    }

    pub fn record(&self, tid: u32, now_ms: u64) -> StatsEvent {
        let n = self.calls.fetch_add(1, Relaxed) + 1;
        let prev = self.last_tid.swap(tid, Relaxed);
        if n > 1 && prev != tid {
            self.switches.fetch_add(1, Relaxed);
        }
        let first = n == 1;
        if first {
            self.window_start_ms.store(now_ms, Relaxed);
        }
        let report = if self.period != 0 && n % self.period == 0 {
            let start = self.window_start_ms.swap(now_ms, Relaxed);
            let sw = self.switches.load(Relaxed);
            let sw_start = self.window_start_switches.swap(sw, Relaxed);
            Some(Report {
                calls: n,
                window_calls: if n == self.period { n } else { self.period },
                window_ms: now_ms.saturating_sub(start),
                switches_total: sw,
                switches_window: sw.saturating_sub(sw_start),
            })
        } else {
            None
        };
        StatsEvent { first, report }
    }
}

// ---------------------------------------------------------------------------------------------------------
// Three strikes
// ---------------------------------------------------------------------------------------------------------

pub const STRIKE_LIMIT: u32 = 3;
/// Least time between two logged overlay errors.
pub const ERROR_LOG_GAP_MS: u64 = 5000;

/// What to do after an overlay error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ErrorAction {
    /// Write the error to the log (first one, then at most one per `ERROR_LOG_GAP_MS`; always on disable).
    pub log: bool,
    /// This error was the third in a row: drawing is now off.
    pub disable: bool,
}

/// Three consecutive overlay errors switch drawing off; a success in between resets the count.
pub struct Strikes {
    consecutive: AtomicU32,
    disabled: AtomicBool,
    total: AtomicU64,
    logged_once: AtomicBool,
    last_log_ms: AtomicU64,
}

impl Strikes {
    pub const fn new() -> Strikes {
        Strikes {
            consecutive: AtomicU32::new(0),
            disabled: AtomicBool::new(false),
            total: AtomicU64::new(0),
            logged_once: AtomicBool::new(false),
            last_log_ms: AtomicU64::new(0),
        }
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled.load(Relaxed)
    }

    pub fn total_errors(&self) -> u64 {
        self.total.load(Relaxed)
    }

    pub fn on_ok(&self) {
        self.consecutive.store(0, Relaxed);
    }

    pub fn on_error(&self, now_ms: u64) -> ErrorAction {
        self.total.fetch_add(1, Relaxed);
        let n = self.consecutive.fetch_add(1, Relaxed) + 1;
        let disable = n >= STRIKE_LIMIT && !self.disabled.swap(true, Relaxed);
        let mut log = disable;
        if !log {
            if !self.logged_once.swap(true, Relaxed) {
                log = true;
            } else if now_ms.saturating_sub(self.last_log_ms.load(Relaxed)) >= ERROR_LOG_GAP_MS {
                log = true;
            }
        } else {
            self.logged_once.store(true, Relaxed);
        }
        if log {
            self.last_log_ms.store(now_ms, Relaxed);
        }
        ErrorAction { log, disable }
    }

    /// Drawing is wanted again (the mode was set anew): forget the strikes.
    pub fn reset(&self) {
        self.consecutive.store(0, Relaxed);
        self.disabled.store(false, Relaxed);
        self.logged_once.store(false, Relaxed);
    }
}

// ---------------------------------------------------------------------------------------------------------
// Busy guard
// ---------------------------------------------------------------------------------------------------------

/// A flag with `try_lock` only (no waiting in the Present path). `lock_spin` exists for the resize and
/// shutdown paths, which may wait a bounded time.
pub struct Busy(AtomicBool);

pub struct Held<'a>(&'a AtomicBool);

impl Busy {
    pub const fn new() -> Busy {
        Busy(AtomicBool::new(false))
    }

    pub fn try_lock(&self) -> Option<Held<'_>> {
        self.0.compare_exchange(false, true, Acquire, Relaxed).ok().map(|_| Held(&self.0))
    }

    /// Tries up to `spins` times, calling `relax` between tries (the caller passes a yield/sleep).
    pub fn lock_spin(&self, spins: u32, mut relax: impl FnMut()) -> Option<Held<'_>> {
        for i in 0..spins {
            if let Some(h) = self.try_lock() {
                return Some(h);
            }
            if i + 1 < spins {
                relax();
            }
        }
        None
    }

    pub fn is_held(&self) -> bool {
        self.0.load(Relaxed)
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0.store(false, Release);
    }
}

// ---------------------------------------------------------------------------------------------------------
// Swapchain registry
// ---------------------------------------------------------------------------------------------------------

pub const MAX_SWAPCHAINS: usize = 8;
/// The registered swapchain is replaced by another created one after this long without a Present.
pub const STALE_MS: u64 = 3000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// This is the swapchain we draw on. `generation` changes whenever the registration changed (a new
    /// swapchain took over, or the registered address was created again): the renderer must drop its
    /// resources for the old one (`Overlay::release`) when the number differs from the one it last saw.
    Draw { generation: u32 },
    /// Pass through untouched.
    Ignore,
}

/// The swapchains created through our factory hooks with a D3D12 queue (up to 8, with the queue of each),
/// and which one is drawn on. The first to present wins; another takes over only after the first has been
/// silent for `STALE_MS` (the game rebuilt its swapchain). Lock-free; callable from any thread.
pub struct Registry {
    sc: [AtomicUsize; MAX_SWAPCHAINS],
    queue: [AtomicUsize; MAX_SWAPCHAINS],
    next: AtomicUsize,
    primary: AtomicUsize,
    last_present_ms: AtomicU64,
    generation: AtomicU32,
}

impl Registry {
    pub const fn new() -> Registry {
        Registry {
            sc: [const { AtomicUsize::new(0) }; MAX_SWAPCHAINS],
            queue: [const { AtomicUsize::new(0) }; MAX_SWAPCHAINS],
            next: AtomicUsize::new(0),
            primary: AtomicUsize::new(0),
            last_present_ms: AtomicU64::new(0),
            generation: AtomicU32::new(0),
        }
    }

    fn find(&self, sc: usize) -> Option<usize> {
        (0..MAX_SWAPCHAINS).find(|&i| self.sc[i].load(Acquire) == sc)
    }

    /// A swapchain was created with this queue. Creating the address of the drawn swapchain again means the
    /// old object is gone: the registration is cleared (and the generation moves) so the next Present on
    /// that address starts afresh.
    pub fn note_created(&self, sc: usize, queue: usize) {
        if sc == 0 {
            return;
        }
        let i = self.find(sc).unwrap_or_else(|| self.next.fetch_add(1, Relaxed) % MAX_SWAPCHAINS);
        // Slot reuse by round robin may evict the drawn swapchain's entry: then it is unregistered too.
        let old = self.sc[i].load(Relaxed);
        if old != 0 && old == self.primary.load(Relaxed) {
            self.primary.store(0, Release);
            self.generation.fetch_add(1, Relaxed);
        }
        self.queue[i].store(queue, Release);
        self.sc[i].store(sc, Release);
    }

    pub fn queue_of(&self, sc: usize) -> Option<usize> {
        self.find(sc).map(|i| self.queue[i].load(Acquire)).filter(|&q| q != 0)
    }

    pub fn primary(&self) -> usize {
        self.primary.load(Acquire)
    }

    /// The wrapper swapchain presents and must draw: it becomes the drawn swapchain at once, whichever one was
    /// before (the overlay's resources are rebuilt: the generation moves). Unregistered swapchains stay ignored.
    pub fn take_over(&self, sc: usize, now_ms: u64) -> Role {
        if sc == 0 || self.find(sc).is_none() {
            return Role::Ignore;
        }
        let p = self.primary.swap(sc, AcqRel);
        self.last_present_ms.store(now_ms, Relaxed);
        if p == sc {
            return Role::Draw { generation: self.generation.load(Relaxed) };
        }
        Role::Draw { generation: self.generation.fetch_add(1, Relaxed) + 1 }
    }

    /// Called on every non-test Present with the swapchain pointer.
    pub fn decide(&self, sc: usize, now_ms: u64) -> Role {
        let p = self.primary.load(Acquire);
        if p == sc && sc != 0 {
            self.last_present_ms.store(now_ms, Relaxed);
            return Role::Draw { generation: self.generation.load(Relaxed) };
        }
        if self.find(sc).is_none() {
            return Role::Ignore; // created before the hooks, or by a path we did not see
        }
        if p == 0 {
            if self.primary.compare_exchange(0, sc, AcqRel, Acquire).is_ok() {
                self.last_present_ms.store(now_ms, Relaxed);
                return Role::Draw { generation: self.generation.load(Relaxed) };
            }
            return Role::Ignore;
        }
        if now_ms.saturating_sub(self.last_present_ms.load(Relaxed)) >= STALE_MS
            && self.primary.compare_exchange(p, sc, AcqRel, Acquire).is_ok()
        {
            self.last_present_ms.store(now_ms, Relaxed);
            let g = self.generation.fetch_add(1, Relaxed) + 1;
            return Role::Draw { generation: g };
        }
        Role::Ignore
    }
}

// ---------------------------------------------------------------------------------------------------------
// Module range check for chaining
// ---------------------------------------------------------------------------------------------------------

/// `overlay_before_fg` in `villain-wear-render.txt`: where the menu is drawn when a frame-generation wrapper
/// swapchain (NVIDIA Streamline's `sl.interposer.dll`, or any swapchain whose vtable is not dxgi.dll's) exists.
/// `Auto` (default): on the wrapper while it presents, on the native swapchain otherwise. `On`: always the
/// wrapper once one is hooked. `Off`: never hook a wrapper, always the native swapchain (the behaviour before the key).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayBeforeFg {
    Auto,
    On,
    Off,
}

impl OverlayBeforeFg {
    /// `value` is the lowercased config value (`None` = key absent). Unknown values mean `Auto`; the bool says
    /// the value was understood (false = log it).
    pub fn parse(value: Option<&str>) -> (OverlayBeforeFg, bool) {
        match value.map(str::trim) {
            None | Some("") | Some("auto") => (OverlayBeforeFg::Auto, true),
            Some("on") | Some("true") | Some("1") | Some("yes") => (OverlayBeforeFg::On, true),
            Some("off") | Some("false") | Some("0") | Some("no") => (OverlayBeforeFg::Off, true),
            Some(_) => (OverlayBeforeFg::Auto, false),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            OverlayBeforeFg::Auto => "auto",
            OverlayBeforeFg::On => "on",
            OverlayBeforeFg::Off => "off",
        }
    }
}

/// Whether a freshly created swapchain whose vtable belongs to `owner` (module file name) is hooked as the
/// frame-generation wrapper: any owner other than dxgi.dll, unless the policy is `Off`.
pub fn hook_as_wrapper(policy: OverlayBeforeFg, owner: &str) -> bool {
    policy != OverlayBeforeFg::Off && !owner.eq_ignore_ascii_case("dxgi.dll")
}

/// Whether `owner` is Streamline's interposer (its `slGetNativeInterface` unwraps device and queue).
pub fn is_streamline_owner(owner: &str) -> bool {
    owner.eq_ignore_ascii_case("sl.interposer.dll")
}

/// Facts for one Present call, for `should_draw`.
#[derive(Debug, Clone, Copy)]
pub struct DrawInputs {
    pub policy: OverlayBeforeFg,
    /// This Present is on the hooked wrapper swapchain (false = a native / ordinary swapchain).
    pub this_is_wrapper: bool,
    /// A wrapper swapchain has been hooked.
    pub wrapper_hooked: bool,
    /// Milliseconds since the wrapper last presented (`None` = never).
    pub wrapper_idle_ms: Option<u64>,
}

/// Which swapchain draws. A wrapper in the chain makes the wrapper draw (the menu is in the back buffer before
/// frame generation reads it, so generated frames keep it); the native swapchain it presents into then draws
/// nothing. With no wrapper (AMD, frame generation off) or policy `Off` the native swapchain draws as ever.
/// `Auto` hands drawing back to the native swapchain when the wrapper has been silent for `STALE_MS` or never
/// presented; `On` does not.
pub fn should_draw(i: DrawInputs) -> bool {
    if i.policy == OverlayBeforeFg::Off || !i.wrapper_hooked {
        return !i.this_is_wrapper;
    }
    if i.this_is_wrapper {
        return true;
    }
    match i.policy {
        OverlayBeforeFg::On => false,
        _ => !matches!(i.wrapper_idle_ms, Some(ms) if ms < STALE_MS),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotState {
    /// The entry already is our hook: do not patch again.
    Ours,
    /// Inside the module that owns the vtable: untouched, this is the real function.
    Original,
    /// Outside it: another tool hooked it. The value is the next one in the chain; it is saved as the
    /// "original" all the same.
    Chained,
    /// The owning module's range is unknown (`hi <= lo`): cannot tell.
    Unknown,
}

/// Classifies the current content of a vtable entry. `lo..hi` is the address range of the module owning the
/// vtable.
pub fn classify(current: usize, ours: usize, lo: usize, hi: usize) -> SlotState {
    if current == ours {
        SlotState::Ours
    } else if hi <= lo {
        SlotState::Unknown
    } else if current >= lo && current < hi {
        SlotState::Original
    } else {
        SlotState::Chained
    }
}

// ---------------------------------------------------------------------------------------------------------
// Mode cell (seqlock over plain words)
// ---------------------------------------------------------------------------------------------------------

/// `N` words that one thread at a time stores and any thread loads without ever seeing a half-written set.
/// Loads never block (they retry a few times, then give up with `None`).
pub struct PackedCell<const N: usize> {
    seq: AtomicU32,
    words: [AtomicU32; N],
}

impl<const N: usize> PackedCell<N> {
    pub const fn new() -> PackedCell<N> {
        PackedCell { seq: AtomicU32::new(0), words: [const { AtomicU32::new(0) }; N] }
    }

    /// Writers exclude each other by taking the odd sequence value; the wait is a few instructions long.
    pub fn store(&self, v: [u32; N]) {
        let s = loop {
            let s = self.seq.load(Relaxed);
            if s & 1 == 0 && self.seq.compare_exchange_weak(s, s.wrapping_add(1), Acquire, Relaxed).is_ok() {
                break s;
            }
            std::hint::spin_loop();
        };
        for (w, x) in self.words.iter().zip(v) {
            w.store(x, Relaxed);
        }
        self.seq.store(s.wrapping_add(2), Release);
    }

    pub fn load(&self) -> Option<[u32; N]> {
        for _ in 0..8 {
            let s1 = self.seq.load(Acquire);
            if s1 & 1 != 0 {
                std::hint::spin_loop();
                continue;
            }
            let mut out = [0u32; N];
            for (o, w) in out.iter_mut().zip(&self.words) {
                *o = w.load(Relaxed);
            }
            std::sync::atomic::fence(Acquire);
            if self.seq.load(Relaxed) == s1 {
                return Some(out);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{hook_as_wrapper, should_draw, DrawInputs, OverlayBeforeFg as P, Role};

    fn inp(policy: P, wrapper: bool, hooked: bool, idle: Option<u64>) -> DrawInputs {
        DrawInputs { policy, this_is_wrapper: wrapper, wrapper_hooked: hooked, wrapper_idle_ms: idle }
    }

    #[test]
    fn no_wrapper_native_draws_as_before() {
        for p in [P::Auto, P::On, P::Off] {
            assert!(should_draw(inp(p, false, false, None)));
        }
    }

    #[test]
    fn wrapper_live_draws_on_wrapper_only() {
        for p in [P::Auto, P::On] {
            assert!(should_draw(inp(p, true, true, Some(0))));
            assert!(!should_draw(inp(p, false, true, Some(5))));
        }
    }

    #[test]
    fn policy_off_never_draws_on_wrapper() {
        assert!(!should_draw(inp(P::Off, true, true, Some(0))));
        assert!(should_draw(inp(P::Off, false, true, Some(0))));
    }

    #[test]
    fn auto_falls_back_to_native_when_wrapper_silent_or_never_presented() {
        assert!(should_draw(inp(P::Auto, false, true, None)));
        assert!(should_draw(inp(P::Auto, false, true, Some(super::STALE_MS))));
        assert!(!should_draw(inp(P::Auto, false, true, Some(super::STALE_MS - 1))));
        // `on` never falls back
        assert!(!should_draw(inp(P::On, false, true, None)));
        assert!(!should_draw(inp(P::On, false, true, Some(super::STALE_MS * 10))));
    }

    #[test]
    fn exactly_one_swapchain_draws_when_wrapper_live() {
        for p in [P::Auto, P::On] {
            let draws = [true, false].iter().filter(|&&w| should_draw(inp(p, w, true, Some(1)))).count();
            assert_eq!(draws, 1);
        }
    }

    #[test]
    fn wrapper_owner_rules() {
        assert!(hook_as_wrapper(P::Auto, "sl.interposer.dll"));
        assert!(hook_as_wrapper(P::On, "SomeProxy.dll"));
        assert!(!hook_as_wrapper(P::Auto, "DXGI.DLL"));
        assert!(!hook_as_wrapper(P::Off, "sl.interposer.dll"));
        assert!(super::is_streamline_owner("SL.Interposer.dll"));
        assert!(!super::is_streamline_owner("dxgi.dll"));
    }

    #[test]
    fn policy_parse() {
        assert_eq!(P::parse(None), (P::Auto, true));
        assert_eq!(P::parse(Some("auto")), (P::Auto, true));
        assert_eq!(P::parse(Some("on")), (P::On, true));
        assert_eq!(P::parse(Some("off")), (P::Off, true));
        assert_eq!(P::parse(Some("maybe")), (P::Auto, false));
    }

    #[test]
    fn take_over_moves_the_drawn_swapchain_at_once() {
        let r = super::Registry::new();
        r.note_created(0x10, 0xa);
        r.note_created(0x20, 0xb);
        assert!(matches!(r.decide(0x10, 100), Role::Draw { generation: 0 }));
        assert_eq!(r.decide(0x20, 101), Role::Ignore);
        assert!(matches!(r.take_over(0x20, 102), Role::Draw { generation: 1 }));
        assert_eq!(r.primary(), 0x20);
        assert!(matches!(r.take_over(0x20, 103), Role::Draw { generation: 1 }));
        assert_eq!(r.decide(0x10, 104), Role::Ignore);
        assert_eq!(r.take_over(0x99, 105), Role::Ignore);
    }

    use super::*;
    use std::sync::Arc;

    #[test]
    fn slots_match_interface_layout() {
        // IUnknown 3 + IDXGIObject 4 = 7 = first own method of IDXGIFactory / IDXGIDeviceSubObject.
        assert_eq!(slot::FACTORY_CREATE_SWAPCHAIN, 7 + 3);
        // IDXGIFactory ends at 11, IDXGIFactory1 adds 2 (12, 13), IDXGIFactory2: IsWindowedStereoEnabled 14.
        assert_eq!(slot::FACTORY2_CREATE_FOR_HWND, 14 + 1);
        assert_eq!(slot::FACTORY2_CREATE_FOR_CORE_WINDOW, 14 + 2);
        // 8 more methods (GetSharedResourceAdapterLuid .. UnregisterOcclusionStatus) sit between 16 and 24.
        assert_eq!(slot::FACTORY2_CREATE_FOR_COMPOSITION, 16 + 8);
        assert_eq!(slot::SWAPCHAIN_PRESENT, 7 + 1);
        assert_eq!(slot::SWAPCHAIN_GET_DESC, 7 + 5);
        assert_eq!(slot::SWAPCHAIN_RESIZE_BUFFERS, 7 + 6);
        // IDXGISwapChain has 11 methods (GetDevice, Present .. GetLastPresentCount): 7..=17, SwapChain1 from 18.
        assert_eq!(slot::SWAPCHAIN_LAST + 1, 18);
        assert_eq!(slot::SWAPCHAIN1_PRESENT1, 18 + 4);
        // SwapChain1 has 11 methods: 18..=28; SwapChain2 has 7: 29..=35; SwapChain3: 36, 37, 38, 39.
        assert_eq!(slot::SWAPCHAIN1_LAST, 18 + 10);
        assert_eq!(slot::SWAPCHAIN3_RESIZE_BUFFERS1, 29 + 7 + 3);
        assert_eq!(slot::SWAPCHAIN3_LAST, slot::SWAPCHAIN3_RESIZE_BUFFERS1);
    }

    #[test]
    fn stats_first_and_report() {
        let s = PresentStats::new(4);
        let e = s.record(1, 1000);
        assert!(e.first && e.report.is_none());
        assert!(s.record(1, 1100).report.is_none());
        assert!(s.record(2, 1200).report.is_none()); // switch 1
        let r = s.record(2, 1400).report.unwrap();
        assert_eq!(r.calls, 4);
        assert_eq!(r.switches_total, 1);
        assert_eq!(r.window_ms, 400);
        assert!((r.rate() - 10.0).abs() < 1e-9);
        // next window: 4 more calls, alternating threads = 4 switches (the first call of the window follows tid 2)
        for (i, t) in [1u32, 2, 1, 2].iter().enumerate() {
            let e = s.record(*t, 1500 + i as u64 * 100);
            if i == 3 {
                let r = e.report.unwrap();
                assert_eq!(r.calls, 8);
                assert_eq!(r.window_calls, 4);
                assert_eq!(r.window_ms, 1800 - 1400);
                assert_eq!(r.switches_window, 4);
                assert_eq!(r.switches_total, 5);
            } else {
                assert!(e.report.is_none());
            }
        }
    }

    #[test]
    fn stats_one_reporter_under_threads() {
        let s = Arc::new(PresentStats::new(600));
        let hs: Vec<_> = (0..4)
            .map(|t| {
                let s = s.clone();
                std::thread::spawn(move || (0..3000).filter(|_| s.record(t, 5).report.is_some()).count())
            })
            .collect();
        let reports: usize = hs.into_iter().map(|h| h.join().unwrap()).sum();
        assert_eq!(s.calls(), 12000);
        assert_eq!(reports, 20);
    }

    #[test]
    fn strikes_disable_on_third_consecutive() {
        let s = Strikes::new();
        assert_eq!(s.on_error(0), ErrorAction { log: true, disable: false });
        assert_eq!(s.on_error(10), ErrorAction { log: false, disable: false }); // rate-limited
        assert!(!s.is_disabled());
        let a = s.on_error(20);
        assert!(a.disable && a.log);
        assert!(s.is_disabled());
        let a = s.on_error(30);
        assert!(!a.disable); // reported once
        assert_eq!(s.total_errors(), 4);
    }

    #[test]
    fn strikes_success_resets_count() {
        let s = Strikes::new();
        s.on_error(0);
        s.on_error(1);
        s.on_ok();
        s.on_error(2);
        s.on_error(3);
        assert!(!s.is_disabled());
        assert!(s.on_error(4).disable);
    }

    #[test]
    fn strikes_log_rate_limit_and_reset() {
        let s = Strikes::new();
        assert!(s.on_error(0).log);
        s.on_ok();
        assert!(!s.on_error(4999).log);
        s.on_ok();
        assert!(s.on_error(5000).log);
        s.reset();
        assert!(!s.is_disabled());
        assert!(s.on_error(5001).log); // first after reset
    }

    #[test]
    fn busy_skips_when_held() {
        let b = Busy::new();
        let h = b.try_lock().unwrap();
        assert!(b.try_lock().is_none());
        assert!(b.is_held());
        drop(h);
        assert!(!b.is_held());
        assert!(b.try_lock().is_some());
    }

    #[test]
    fn busy_lock_spin_bounded() {
        let b = Busy::new();
        let _h = b.try_lock().unwrap();
        let mut relaxed = 0;
        assert!(b.lock_spin(5, || relaxed += 1).is_none());
        assert_eq!(relaxed, 4);
    }

    #[test]
    fn busy_mutual_exclusion_under_threads() {
        static B: Busy = Busy::new();
        static INSIDE: AtomicU32 = AtomicU32::new(0);
        static VIOLATIONS: AtomicU32 = AtomicU32::new(0);
        let hs: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(|| {
                    for _ in 0..20000 {
                        if let Some(_h) = B.try_lock() {
                            if INSIDE.fetch_add(1, SeqCst) != 0 {
                                VIOLATIONS.fetch_add(1, SeqCst);
                            }
                            INSIDE.fetch_sub(1, SeqCst);
                        }
                    }
                })
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        assert_eq!(VIOLATIONS.load(SeqCst), 0);
    }

    #[test]
    fn registry_first_wins_and_unknown_ignored() {
        let r = Registry::new();
        r.note_created(0x100, 0x900);
        r.note_created(0x200, 0x900);
        assert_eq!(r.decide(0x999, 0), Role::Ignore); // never created through us
        assert_eq!(r.decide(0x100, 10), Role::Draw { generation: 0 });
        assert_eq!(r.decide(0x200, 20), Role::Ignore);
        assert_eq!(r.decide(0x100, 30), Role::Draw { generation: 0 });
        assert_eq!(r.queue_of(0x200), Some(0x900));
        assert_eq!(r.queue_of(0x300), None);
    }

    #[test]
    fn registry_takeover_after_stale() {
        let r = Registry::new();
        r.note_created(0x100, 1);
        r.note_created(0x200, 2);
        assert_eq!(r.decide(0x100, 1000), Role::Draw { generation: 0 });
        assert_eq!(r.decide(0x200, 1000 + STALE_MS - 1), Role::Ignore);
        assert_eq!(r.decide(0x200, 1000 + STALE_MS), Role::Draw { generation: 1 });
        assert_eq!(r.decide(0x100, 1000 + STALE_MS + 1), Role::Ignore);
        assert_eq!(r.primary(), 0x200);
    }

    #[test]
    fn registry_recreated_address_starts_afresh() {
        let r = Registry::new();
        r.note_created(0x100, 1);
        assert_eq!(r.decide(0x100, 0), Role::Draw { generation: 0 });
        r.note_created(0x100, 7); // same address created again
        assert_eq!(r.queue_of(0x100), Some(7));
        assert_eq!(r.decide(0x100, 5), Role::Draw { generation: 1 });
    }

    #[test]
    fn registry_round_robin_eviction_clears_drawn() {
        let r = Registry::new();
        r.note_created(0x1000, 1);
        assert_eq!(r.decide(0x1000, 0), Role::Draw { generation: 0 });
        for i in 1..=MAX_SWAPCHAINS {
            r.note_created(0x1000 + i * 0x10, 1);
        }
        // the 8-slot table wrapped around and evicted the drawn one
        assert_eq!(r.primary(), 0);
        assert_eq!(r.decide(0x1000, 1), Role::Ignore);
    }

    #[test]
    fn classify_slot() {
        assert_eq!(classify(0x1500, 0x9000, 0x1000, 0x2000), SlotState::Original);
        assert_eq!(classify(0x2000, 0x9000, 0x1000, 0x2000), SlotState::Chained); // hi is exclusive
        assert_eq!(classify(0x500, 0x9000, 0x1000, 0x2000), SlotState::Chained);
        assert_eq!(classify(0x9000, 0x9000, 0x1000, 0x2000), SlotState::Ours);
        assert_eq!(classify(0x1500, 0x9000, 0, 0), SlotState::Unknown);
    }

    #[test]
    fn packed_cell_roundtrip_and_no_tearing() {
        let c = PackedCell::<4>::new();
        assert_eq!(c.load(), Some([0; 4]));
        c.store([1, 2, 3, 4]);
        assert_eq!(c.load(), Some([1, 2, 3, 4]));
        static C: PackedCell<4> = PackedCell::new();
        let w = std::thread::spawn(|| {
            for i in 1..50000u32 {
                C.store([i; 4]);
            }
        });
        let r = std::thread::spawn(|| {
            for _ in 0..50000 {
                if let Some(v) = C.load() {
                    assert!(v.iter().all(|&x| x == v[0]), "torn read {v:?}");
                }
            }
        });
        w.join().unwrap();
        r.join().unwrap();
    }
}
