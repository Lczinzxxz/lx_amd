//! Direct 1:1 mouse camera (`LARP_MOUSE_CAMERA=direct`, default on when MnK is
//! active), for build 1.0.2.1 (RVAs from the preferred base `0x140000000`). Set
//! `LARP_MOUSE_CAMERA=stick` (or `0`/`off`) to restore emulated right-stick
//! camera control (`gameinput::mouse`).
//!
//! Ported from Darner (`crates/darner-hle/src/mousehook.rs`, GPL-3.0,
//! TrustNo1, git.gtahub.st/trustno1/Darner): the look hook and the radial
//! wheel check.
//!
//! Hooks `look_pull` (`0x140e4e3d0`), the one consumer that fills the
//! `LookInputBlock` `(dHeading, dPitch)` radian deltas for both of the
//! title's look cameras. When it returns, the raw mouse motion since the last
//! call, times the sensitivity and the title's own zoom scale (`[block +
//! 0x30]`, `[block + 0x34]`), is added to the deltas `[block + 0x00]`
//! (heading) and `[block + 0x04]` (pitch): no stick, no dead zone, no
//! smoothing, no acceleration. While the weapon / radio wheel is open, or
//! the title has not asked for the camera lately (menus, the map), the mouse
//! goes to the right stick as before. Nothing is hooked unless the hook's
//! prologue matches that build's bytes.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use larp_loader::callhook::{self, Regs};

use crate::modules::gameinput::mouse;

const PREFERRED: usize = 0x1_4000_0000;
const LOOK_PULL: usize = 0x00e4_e3d0;
const LOOK_PULL_PROLOGUE: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53];

const ENGINE_TIME_MS: usize = 0x0abb_ef40;
const UI_FRONTEND_ACTIVE: usize = 0x0984_8c01;
const USER_PAUSE: usize = 0x0abb_e2e0;
const MENU_PAUSE: usize = 0x0abb_e2e1;
const SYS_PAUSE: usize = 0x0744_6278;
const LOCAL_PLAYER: usize = 0x0ab5_6e38;
const UI_HUD_MGR: usize = 0x0999_abd8;
const HUD_STD_STATE_VFN: usize = 0x04df_8430;

/// The weapon / equipment / radio wheel.
const HUD_QUICK_SELECT: u32 = crate::namehash::joaat("hud_quick_select");
const HUD_PAUSE_MENU: u32 = crate::namehash::joaat("pause_menu");
const HUD_SHOP_MENU: u32 = crate::namehash::joaat("shop_menu");

/// Radians per mouse count at `sensitivity = 1.0` (Darner's default).
const DEFAULT_CAMERA_SENS: f32 = 0.0015;
/// The camera counts as live while the title asked for it this recently.
const LIVE_US: u64 = 100_000;
/// A second look camera that asks within this time gets the same motion.
const BLEND_US: u64 = 1_500;
/// Maximum age of the cached radial-wheel hint before falling back to a live HUD check.
const RADIAL_HINT_MAX_AGE_US: u64 = 50_000;

/// The image, once the look hook is in (0: not hooked).
static BASE: AtomicUsize = AtomicUsize::new(0);
static AFTER: AtomicUsize = AtomicUsize::new(0);
/// Cached radial-wheel flag refreshed on the 8 ms poll so `look_returned` avoids
/// walking the HUD table on the camera thread.
static RADIAL_WHEEL_CACHED: AtomicBool = AtomicBool::new(false);
static RADIAL_WHEEL_CACHED_US: AtomicU64 = AtomicU64::new(0);
/// Mouse counts not yet given to the camera.
static CAM_DX: AtomicI32 = AtomicI32::new(0);
static CAM_DY: AtomicI32 = AtomicI32::new(0);
/// When the title last asked for the camera (µs since [`START`]; 0: never).
static LAST_LOOK_US: AtomicU64 = AtomicU64::new(0);
/// A mouse contribution to one camera block and the native input it was added to.
#[derive(Clone, Copy)]
struct LastTurn {
    block: usize,
    native: [f32; 2],
    written: [f32; 2],
}

impl LastTurn {
    fn without_retained_mouse(self, current: [f32; 2], factor: [f32; 2]) -> Option<[f32; 2]> {
        if current == [0.0; 2]
            || !current.into_iter().chain(factor).all(f32::is_finite)
            || current != [self.written[0] * factor[0], self.written[1] * factor[1]]
        {
            return None;
        }

        // A cleared axis is ambiguous. Leave it neutral, even if the other
        // axis still carries the exact scaled value we wrote.
        let native = std::array::from_fn(|axis| {
            if current[axis] == 0.0 { current[axis] } else { self.native[axis] * factor[axis] }
        });
        (native != current && native.into_iter().all(f32::is_finite)).then_some(native)
    }
}

/// The two most recent camera blocks that actually received a mouse delta.
struct LookHistory {
    turns: [Option<LastTurn>; 2],
}

impl LookHistory {
    const fn new() -> Self {
        Self { turns: [None; 2] }
    }

    fn slot(&self, block: usize) -> Option<usize> {
        self.turns.iter().position(|turn| turn.is_some_and(|turn| turn.block == block))
    }

    fn apply(
        &mut self,
        block: usize,
        current: [f32; 2],
        factor: [f32; 2],
        mouse_delta: [f32; 2],
    ) -> Option<[f32; 2]> {
        let restored = self.slot(block).and_then(|i| {
            let turn = self.turns[i].take();
            if i == 0 {
                self.turns[0] = self.turns[1].take();
            }
            turn.and_then(|turn| turn.without_retained_mouse(current, factor))
        });
        if mouse_delta == [0.0; 2] {
            return restored;
        }

        let native = restored.unwrap_or(current).map(|v| if v.is_finite() { v } else { 0.0 });
        let written = [native[0] + mouse_delta[0], native[1] + mouse_delta[1]];
        if !written.into_iter().all(f32::is_finite) {
            return restored;
        }
        if written != native && written != [0.0; 2] {
            self.turns = [Some(LastTurn { block, native, written }), self.turns[0]];
        }
        Some(written)
    }
}

struct CameraMotion {
    /// Last raw counts, reused when the other camera asks during the blend.
    blend: Option<(usize, u64, i32, i32)>,
    retained: LookHistory,
    generation: u64,
}

impl CameraMotion {
    const fn new() -> Self {
        Self { blend: None, retained: LookHistory::new(), generation: 0 }
    }

    fn blended_motion(&self, block: usize, now: u64) -> Option<(i32, i32)> {
        let (last_block, last_us, dx, dy) = self.blend?;
        (block != last_block && now.saturating_sub(last_us) < BLEND_US).then_some((dx, dy))
    }

    fn clear(&mut self) {
        *self = Self { generation: self.generation.wrapping_add(1), ..Self::new() };
    }
}

static CAMERA_MOTION: Mutex<CameraMotion> = Mutex::new(CameraMotion::new());
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

fn parse_direct_camera(value: Option<&str>) -> bool {
    match value.map(|v| v.trim().to_ascii_lowercase()) {
        None => true,
        Some(v) if v.is_empty() => true,
        Some(v) => !matches!(v.as_str(), "0" | "off" | "false" | "no" | "stick" | "emulated"),
    }
}

fn hook_wanted(mode: mouse::ControlsMode, camera: Option<&str>) -> bool {
    mode != mouse::ControlsMode::Pad && parse_direct_camera(camera)
}

/// Reserve the direct camera hook before launch for modes that can enable it in F10.
static WANTED: LazyLock<bool> = LazyLock::new(|| {
    hook_wanted(mouse::controls_mode(), std::env::var("LARP_MOUSE_CAMERA").ok().as_deref())
});
/// Radians per count at `sensitivity = 1.0` (`LARP_MOUSE_CAMERA_SENS`).
static CAMERA_SENS: LazyLock<f32> = LazyLock::new(|| {
    std::env::var("LARP_MOUSE_CAMERA_SENS")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite() && (0.00005..=0.05).contains(v))
        .unwrap_or(DEFAULT_CAMERA_SENS)
});

thread_local! {
    /// Calls of `look_pull` under way on this thread: `(real_ret, block)`.
    static LOOK_CALLS: RefCell<Vec<(u64, u64)>> = const { RefCell::new(Vec::new()) };
}

fn now_us() -> u64 {
    START.elapsed().as_micros() as u64 + 1
}

fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

/// The mapped image's size, from its headers.
fn image_size(base: usize) -> usize {
    // SAFETY: a mapped image keeps its headers: `e_lfanew` at 0x3c, and the
    // 64-bit optional header's `SizeOfImage` at NT headers + 0x50.
    unsafe {
        let nt = base + ((base + 0x3c) as *const u32).read_unaligned() as usize;
        ((nt + 0x50) as *const u32).read_unaligned() as usize
    }
}

fn bytes(base: usize, rva: usize, n: usize) -> Vec<u8> {
    if rva.saturating_add(n) > image_size(base) {
        return Vec::new();
    }
    // SAFETY: inside the mapped image, whose headers gave its size.
    unsafe { std::slice::from_raw_parts((base + rva) as *const u8, n) }.to_vec()
}

/// Whether the direct 1:1 mouse camera hook is installed (`LARP_MOUSE_CAMERA=direct`).
pub fn active() -> bool {
    BASE.load(Ordering::Acquire) != 0
}

/// Refreshes the cached radial-wheel state from the 8 ms input poll thread.
pub fn refresh_radial_wheel_cache() -> bool {
    let open = is_radial_wheel_active();
    RADIAL_WHEEL_CACHED.store(open, Ordering::Relaxed);
    RADIAL_WHEEL_CACHED_US.store(now_us(), Ordering::Release);
    open
}

fn cached_radial_wheel_active() -> bool {
    let last = RADIAL_WHEEL_CACHED_US.load(Ordering::Acquire);
    if last != 0 && now_us().saturating_sub(last) <= RADIAL_HINT_MAX_AGE_US {
        RADIAL_WHEEL_CACHED.load(Ordering::Relaxed)
    } else {
        is_radial_wheel_active()
    }
}

/// Raw mouse motion (counts), from `WM_INPUT` while the mouse is captured.
pub fn add_motion(dx: i32, dy: i32) {
    if BASE.load(Ordering::Relaxed) != 0 {
        CAM_DX.fetch_add(dx, Ordering::Relaxed);
        CAM_DY.fetch_add(dy, Ordering::Relaxed);
    }
}

/// Drops the pending counts, the shared blend sample, and both block histories.
pub fn clear_motion() {
    let mut motion = CAMERA_MOTION.lock().unwrap_or_else(|e| e.into_inner());
    CAM_DX.store(0, Ordering::Relaxed);
    CAM_DY.store(0, Ordering::Relaxed);
    motion.clear();
}

/// Whether the mouse turns the camera directly now: the hook is in, the
/// title asked for the camera lately, and no weapon / radio wheel is open.
/// Otherwise the mouse goes to the right stick.
pub fn camera_live() -> bool {
    if BASE.load(Ordering::Relaxed) == 0 || mouse::right_stick_mouse_active() {
        return false;
    }
    let last = LAST_LOOK_US.load(Ordering::Relaxed);
    last != 0 && now_us().saturating_sub(last) < LIVE_US && !cached_radial_wheel_active()
}

/// The motion since the last hand-out; repeated for the second camera that
/// asks within [`BLEND_US`]. Motion gathered while the camera was not asked
/// for (menus, the map) is dropped, so the view does not jump afterwards.
fn take_motion(motion: &mut CameraMotion, block: usize, now: u64) -> (i32, i32) {
    let last = LAST_LOOK_US.swap(now, Ordering::Relaxed);
    if let Some(blended) = motion.blended_motion(block, now) {
        return blended;
    }
    let dx = CAM_DX.swap(0, Ordering::AcqRel);
    let dy = CAM_DY.swap(0, Ordering::AcqRel);
    let (dx, dy) = if last == 0 || now.saturating_sub(last) >= LIVE_US { (0, 0) } else { (dx, dy) };
    motion.blend = Some((block, now, dx, dy));
    (dx, dy)
}

unsafe extern "C" fn look_entered(regs: *mut Regs) {
    if !mouse::mnk_enabled() {
        return;
    }
    // SAFETY: `callhook`'s saved volatile registers and stack return slot.
    let regs = unsafe { &mut *regs };
    let block = regs.rcx;
    if !ptr_ok(block) {
        return;
    }
    LOOK_CALLS.with(|c| c.borrow_mut().push((regs.ret, block)));
    regs.ret = AFTER.load(Ordering::Relaxed) as u64;
}

unsafe extern "C" fn look_returned(_rax: u64, slot: *mut u64) {
    let Some((ret, block)) = LOOK_CALLS.with(|c| c.borrow_mut().pop()) else {
        crate::hook_return_lost("the mouse look hook (mousehook)");
    };
    // SAFETY: `after_code`'s return-address slot on the stack.
    unsafe { *slot = ret };

    if !mouse::mouse_captured() || !mouse::mnk_enabled() {
        clear_motion();
        LAST_LOOK_US.store(now_us(), Ordering::Relaxed);
        return;
    }
    if cached_radial_wheel_active() || mouse::right_stick_mouse_active() {
        clear_motion();
        // The title is still asking for the camera: releasing Alt, a drag or the
        // wheel hands straight back to the direct camera. (larp 9112afa7.)
        LAST_LOOK_US.store(now_us(), Ordering::Relaxed);
        return;
    }
    let (dx, dy, generation) = {
        let mut motion = CAMERA_MOTION.lock().unwrap_or_else(|e| e.into_inner());
        let (dx, dy) = take_motion(&mut motion, block as usize, now_us());
        if dx == 0 && dy == 0 && motion.retained.slot(block as usize).is_none() {
            return;
        }
        (dx, dy, motion.generation)
    };

    let _ = std::panic::catch_unwind(|| {
        let moved = dx != 0 || dy != 0;
        // These getters can lock the controls store, which can clear motion.
        let look = moved.then(|| (*CAMERA_SENS * mouse::look_sensitivity(), mouse::look_invert_y()));
        let mut motion = CAMERA_MOTION.lock().unwrap_or_else(|e| e.into_inner());
        if motion.generation != generation || !mouse::mouse_captured() || mouse::right_stick_mouse_active() {
            return;
        }
        let base = BASE.load(Ordering::Relaxed);
        // SAFETY: `block` is the live `LookInputBlock` whose callee just
        // filled `+0x00..+0x38`; `base + ENGINE_TIME_MS` lies inside mapped `.data`.
        unsafe {
            let zoom_x = (block as *const u8).add(0x30).cast::<f32>().read_unaligned();
            let zoom_y = (block as *const u8).add(0x34).cast::<f32>().read_unaligned();
            let scale_x = (block as *const u8).add(0x20).cast::<f32>().read_unaligned();
            let scale_y = (block as *const u8).add(0x24).cast::<f32>().read_unaligned();
            // When the title leaves the previous deltas in place, it scales
            // them by these products before returning the block.
            let factor = [scale_x * zoom_x, scale_y * zoom_y];
            let delta = if let Some((sens, invert_y)) = look {
                let sx = if zoom_x.is_finite() && (0.02..=2.0).contains(&zoom_x) { zoom_x } else { 1.0 };
                let sy = if zoom_y.is_finite() && (0.02..=2.0).contains(&zoom_y) { zoom_y } else { 1.0 };
                // Z up, right handed: mouse right turns clockwise, mouse up raises pitch.
                let dh = -(dx as f32) * sens * sx;
                let dp = if invert_y { dy as f32 } else { -(dy as f32) } * sens * sy;
                [dh, dp]
            } else {
                [0.0; 2]
            };
            let heading_ptr = (block as *mut u8).cast::<f32>();
            let pitch_ptr = (block as *mut u8).add(0x04).cast::<f32>();
            let current = [heading_ptr.read_unaligned(), pitch_ptr.read_unaligned()];
            if let Some([heading, pitch]) = motion.retained.apply(block as usize, current, factor, delta) {
                heading_ptr.write_unaligned(heading);
                pitch_ptr.write_unaligned(pitch);
                if moved {
                    // Only actual mouse movement refreshes the title's look timestamp.
                    let now_ms = ((base + ENGINE_TIME_MS) as *const u32).read_unaligned();
                    (block as *mut u8).add(0x8c).cast::<f32>().write_unaligned(1.0);
                    (block as *mut u8).add(0x90).cast::<u32>().write_unaligned(now_ms);
                    (block as *mut u8).add(0x94).write(1);
                }
            }
        }
    });
}

/// Whether the HUD component `hash` is shown, from the HUD manager's sorted
/// table (`count` entries at `entries`).
unsafe fn hud_comp_visible(base: usize, entries: u64, count: usize, hash: u32) -> bool {
    let (mut lo, mut hi) = (0usize, count);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let entry = entries + (mid * 16) as u64;
        // SAFETY: the caller checked `entries` points at a table of `count` entries.
        let entry_hash = unsafe { (entry as *const u32).read_unaligned() };
        match entry_hash.cmp(&hash) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => {
                // SAFETY: each pointer is checked before it is read through.
                unsafe {
                    let comp = ((entry + 8) as *const u64).read_unaligned();
                    if !ptr_ok(comp) {
                        return false;
                    }
                    let vtbl = (comp as *const u64).read_unaligned();
                    if !ptr_ok(vtbl)
                        || ((vtbl + 0x28) as *const u64).read_unaligned()
                            != (base + HUD_STD_STATE_VFN) as u64
                    {
                        return false;
                    }
                    if ((comp + 0x3a) as *const u8).read() != 2
                        || ((comp + 0x38) as *const u16).read_unaligned() != 0
                    {
                        return false;
                    }
                    let vis = ((comp + 0x34) as *const u32).read_unaligned();
                    return (vis & 2) != 0 || (vis & 1) == 0;
                }
            }
        }
    }
    false
}

/// The HUD table, when it is there: `(entries, count)`.
unsafe fn hud_table(base: usize) -> Option<(u64, usize)> {
    // SAFETY: `base + UI_HUD_MGR` lies in the known build's `.data`; the
    // manager is checked before it is read through.
    unsafe {
        let mgr = ((base + UI_HUD_MGR) as *const u64).read_unaligned();
        if !ptr_ok(mgr) {
            return None;
        }
        let entries = ((mgr + 0x20) as *const u64).read_unaligned();
        let count = ((mgr + 0x28) as *const u16).read_unaligned() as usize;
        ((1..=4096).contains(&count) && ptr_ok(entries)).then_some((entries, count))
    }
}

/// Whether the title shows its weapon / equipment / radio wheel
/// (`hud_quick_select`), and no pause or shop menu.
pub fn is_radial_wheel_active() -> bool {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return false;
    }
    // SAFETY: `BASE` is set only for the known build; the RVAs lie in its `.data`.
    unsafe {
        if *((base + UI_FRONTEND_ACTIVE) as *const u8) != 0
            || *((base + USER_PAUSE) as *const u8) != 0
            || *((base + MENU_PAUSE) as *const u8) != 0
            || *((base + SYS_PAUSE) as *const u8) != 0
            || ((base + LOCAL_PLAYER) as *const u64).read_unaligned() == 0
        {
            return false;
        }
        if let Some((entries, count)) = hud_table(base) {
            if hud_comp_visible(base, entries, count, HUD_PAUSE_MENU)
                || hud_comp_visible(base, entries, count, HUD_SHOP_MENU)
            {
                return false;
            }
            return hud_comp_visible(base, entries, count, HUD_QUICK_SELECT);
        }
    }
    false
}

/// Places the look hook when `LARP_MOUSE_CAMERA=direct` and the image is
/// build 1.0.2.1 (its hook's prologue matches).
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(base: usize) {
    if !*WANTED {
        return;
    }
    let found = bytes(base, LOOK_PULL, LOOK_PULL_PROLOGUE.len());
    if found != LOOK_PULL_PROLOGUE {
        tracing::warn!(
            ?found,
            "mouse camera: the title's look function differs (another build?): the mouse stays on the right stick"
        );
        return;
    }
    let stub = match callhook::after_stub(look_returned) {
        Ok(stub) => stub,
        Err(e) => {
            tracing::warn!(error = %e, "mouse camera: no direct camera (after_stub failed)");
            return;
        }
    };
    AFTER.store(stub, Ordering::Relaxed);
    BASE.store(base, Ordering::Release);
    // SAFETY: the caller's promise; `hook_entry` checks the 8-byte prologue again.
    match unsafe { callhook::hook_entry(base + LOOK_PULL, &LOOK_PULL_PROLOGUE, look_entered) } {
        Ok(()) => tracing::info!(
            at = format_args!("{:#x}", PREFERRED + LOOK_PULL),
            radians_per_count = *CAMERA_SENS,
            "mouse camera: direct 1:1 camera hook installed (LARP_MOUSE_CAMERA=direct)"
        ),
        Err(e) => {
            BASE.store(0, Ordering::Release);
            tracing::warn!(error = %e, "mouse camera: hook not placed; the mouse stays on the right stick");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{hook_wanted, mouse::ControlsMode, parse_direct_camera};

    /// The HUD names hash to the values the title's HUD manager keys by.
    #[test]
    fn hud_names_hash_to_the_titles_keys() {
        assert_eq!(super::HUD_QUICK_SELECT, 0x2c79_0e9c);
        assert_eq!(super::HUD_PAUSE_MENU, 0x01c4_6ad2);
        assert_eq!(super::HUD_SHOP_MENU, 0x4ce0_2008);
    }

    #[test]
    fn direct_camera_hook_allows_live_auto_but_keeps_pad_and_stick_opt_outs() {
        assert!(hook_wanted(ControlsMode::Auto, None));
        assert!(hook_wanted(ControlsMode::Mnk, Some("direct")));
        assert!(!hook_wanted(ControlsMode::Pad, Some("direct")));
        assert!(!hook_wanted(ControlsMode::Auto, Some("stick")));
    }

    #[test]
    fn direct_camera_defaults_on_with_stick_opt_out() {
        assert!(parse_direct_camera(None));
        assert!(parse_direct_camera(Some("")));
        assert!(parse_direct_camera(Some("direct")));
        assert!(parse_direct_camera(Some("1")));
        assert!(parse_direct_camera(Some("native")));
        assert!(!parse_direct_camera(Some("stick")));
        assert!(!parse_direct_camera(Some("emulated")));
        assert!(!parse_direct_camera(Some("0")));
        assert!(!parse_direct_camera(Some("off")));
        assert!(!parse_direct_camera(Some("false")));
        assert!(!parse_direct_camera(Some(" OFF ")));
    }
}

#[cfg(test)]
mod retained_mouse_tests {
    use super::{BLEND_US, CameraMotion, LookHistory};

    const A: usize = 0x13000;
    const B: usize = 0x14000;
    const C: usize = 0x15000;
    const UNCHANGED: [f32; 2] = [1.0; 2];
    const IDLE: [f32; 2] = [0.0; 2];

    #[test]
    fn removes_scaled_mouse_motion_from_two_interleaved_blocks_on_idle() {
        let mut history = LookHistory::new();
        assert_eq!(history.apply(A, [0.25, 0.5], UNCHANGED, [0.125, -0.25]), Some([0.375, 0.25]));
        assert_eq!(history.apply(B, [0.5, 0.25], UNCHANGED, [-0.25, 0.125]), Some([0.25, 0.375]));

        assert_eq!(history.apply(A, [0.1875, 0.0625], [0.5, 0.25], IDLE), Some([0.125, 0.125]));
        assert_eq!(history.apply(B, [0.0625, 0.1875], [0.25, 0.5], IDLE), Some([0.125, 0.125]));
        assert_eq!(history.apply(A, [0.125, 0.125], UNCHANGED, IDLE), None);
    }

    #[test]
    fn replaces_retained_mouse_motion_before_adding_a_new_sample() {
        let mut history = LookHistory::new();
        assert_eq!(history.apply(A, [0.25, 0.5], UNCHANGED, [0.25, 0.25]), Some([0.5, 0.75]));
        assert_eq!(history.apply(A, [0.25, 0.375], [0.5; 2], [0.25, -0.125]), Some([0.375, 0.125]));
        assert_eq!(history.apply(A, [0.375, 0.125], UNCHANGED, IDLE), Some([0.125, 0.25]));
    }

    #[test]
    fn preserves_fresh_stick_input_if_even_one_axis_differs() {
        let mut history = LookHistory::new();
        let _ = history.apply(A, [0.25, 0.5], UNCHANGED, [0.25, 0.25]);
        assert_eq!(history.apply(A, [0.25, 0.125], [0.5; 2], IDLE), None);
        assert_eq!(history.apply(A, [0.25, 0.375], [0.5; 2], IDLE), None);

        let _ = history.apply(A, [0.25, 0.5], UNCHANGED, [0.25, 0.25]);
        assert_eq!(history.apply(A, [0.25, 0.125], [0.5; 2], [0.125, 0.0]), Some([0.375, 0.125]));
    }

    #[test]
    fn never_restores_a_native_value_into_a_cleared_axis() {
        let mut history = LookHistory::new();
        let _ = history.apply(A, [0.25, 0.25], UNCHANGED, [-0.25, 0.25]);
        assert_eq!(history.apply(A, [0.0, 0.25], [0.5; 2], IDLE), Some([0.0, 0.125]));
        let _ = history.apply(A, [0.25, 0.25], UNCHANGED, [-0.25, -0.25]);
        assert_eq!(history.apply(A, IDLE, UNCHANGED, IDLE), None);
    }

    #[test]
    fn evicts_the_oldest_of_three_blocks() {
        let mut history = LookHistory::new();
        for block in [A, B, C] {
            let _ = history.apply(block, IDLE, UNCHANGED, [0.125; 2]);
        }

        assert_eq!(history.apply(A, [0.125; 2], UNCHANGED, IDLE), None);
        assert_eq!(history.apply(B, [0.125; 2], UNCHANGED, IDLE), Some(IDLE));
        assert_eq!(history.apply(C, [0.125; 2], UNCHANGED, IDLE), Some(IDLE));
    }

    #[test]
    fn leaves_unrecognized_or_nonfinite_values_alone_when_idle() {
        let mut history = LookHistory::new();
        let _ = history.apply(A, IDLE, UNCHANGED, [0.125; 2]);
        assert_eq!(history.apply(A, [0.125; 2], [f32::INFINITY, 1.0], IDLE), None);
        assert_eq!(history.apply(B, [f32::NAN, 0.25], UNCHANGED, IDLE), None);
    }

    #[test]
    fn reuses_the_rapid_second_camera_sample_until_a_clear() {
        let mut motion = CameraMotion::new();
        motion.blend = Some((A, 1, 20, -8));
        assert_eq!(motion.blended_motion(A, 2), None);
        assert_eq!(motion.blended_motion(B, BLEND_US), Some((20, -8)));
        assert_eq!(motion.blended_motion(B, BLEND_US + 1), None);

        for block in [A, B] {
            let _ = motion.retained.apply(block, IDLE, UNCHANGED, [0.125; 2]);
        }
        assert_eq!(motion.retained.apply(A, [0.125; 2], UNCHANGED, IDLE), Some(IDLE));
        let _ = motion.retained.apply(A, IDLE, UNCHANGED, [0.125; 2]);
        let still_in_flight = motion.generation;
        motion.clear();
        assert_ne!(motion.generation, still_in_flight);
        assert_eq!(motion.blended_motion(B, 2), None);
        for block in [A, B] {
            assert_eq!(motion.retained.apply(block, [0.125; 2], UNCHANGED, IDLE), None);
        }
    }
}
