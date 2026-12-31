//! Pure decisions of `vise_link` (the Windows script host), so the Linux test build runs them too (src/hook.rs includes
//! this file under `cfg(test)`).
//!
//! Load order. VISE (xinput1_4.dll -> vise_core.dll, VISE core_dll.cpp worker_main) installs its script-tick hook at the
//! interpreter entry only after it matched the title's image and loaded its plugins, and `InlineHook::install`
//! (inline_hook.cpp) refuses unless the 19 original prologue bytes are still there. This DLL (winmm proxy) is loaded
//! first. If it hooked the entry first, VISE would refuse and tick its plugins from its own worker thread, so every
//! VISE native would run off the script thread. So while VISE is about, this DLL leaves the entry alone until VISE's
//! detour is there (then it chains in front), and hooks the entry itself only when VISE is known absent or never came.

/// Longest wait for VISE's hook while VISE is starting (its worker waits for the title's image to match first).
pub const VISE_WAIT_MS: u64 = 90_000;
/// How long to look for VISE before deciding there is none.
pub const ABSENT_GRACE_MS: u64 = 3_000;
/// VISE reports ACTIVE (`vise_core_get_status`) just before it installs its script hook, with no wait between
/// (core_dll.cpp worker_main): an entry still original this long after ACTIVE means VISE placed no hook.
pub const ACTIVE_GRACE_MS: u64 = 5_000;

/// The first bytes of the interpreter entry as found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Head {
    /// The title's own prologue.
    Original,
    /// `jmp [rip+0]` (14 bytes) or `jmp rel32` (5 bytes): another tool's detour is there.
    Detour,
    /// Anything else (unreadable, or code this DLL does not know).
    Other,
}

pub fn classify_head(found: &[u8], original: &[u8]) -> Head {
    let is_ff25_rip0 = found.len() >= 14 && found[..6] == [0xFF, 0x25, 0, 0, 0, 0];
    let is_ff25_disp = found.len() >= 6 && found[0] == 0xFF && found[1] == 0x25 && found[2..6] != [0, 0, 0, 0];
    let is_rel32 = found.len() >= 5 && found[0] == 0xE9;
    let is_mov_rax_jmp = found.len() >= 12 && found[0] == 0x48 && found[1] == 0xB8 && found[10] == 0xFF && found[11] == 0xE0;
    if found.len() == original.len() && found == original {
        Head::Original
    } else if is_ff25_rip0 || is_ff25_disp || is_rel32 || is_mov_rax_jmp {
        Head::Detour
    } else {
        Head::Other
    }
}

/// VISE as seen from here, from its own module and status export (core_runtime.h vise_core_get_status).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vise {
    /// No vise_core.dll loaded and no VISE proxy (an xinput1_4.dll with vise_core.dll beside it).
    Absent,
    /// VISE's proxy or core is there but the core is not ACTIVE yet (stopped, waiting for the image, no status).
    Starting,
    /// The core reported ACTIVE this many ms ago.
    Active(u64),
    /// The core reported FAILED: it places no hook.
    Failed,
}

/// VISE core states (core_runtime.h vise_core_state_t).
pub fn vise_from_state(state: i32, active_for_ms: u64) -> Vise {
    match state {
        2 => Vise::Active(active_for_ms),
        3 => Vise::Failed,
        _ => Vise::Starting,
    }
}

/// Which case this DLL ended up in; logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// A detour (VISE's) was already at the entry: chained in front of it.
    DetourPresent,
    /// No VISE after the grace: hooked the entry itself.
    ViseAbsent,
    /// VISE is there but placed no hook (none after ACTIVE, FAILED, or the start wait ran out): hooked the entry itself.
    ViseNoHook,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    Wait,
    Hook(Why),
    /// Unknown bytes at the entry for the whole wait: nothing is written.
    Refuse,
}

pub fn plan(vise: Vise, head: Head, waited_ms: u64) -> Plan {
    if head == Head::Detour {
        return Plan::Hook(Why::DetourPresent);
    }
    let (done, why) = match vise {
        Vise::Absent => (waited_ms >= ABSENT_GRACE_MS, Why::ViseAbsent),
        Vise::Starting => (waited_ms >= VISE_WAIT_MS, Why::ViseNoHook),
        Vise::Active(a) => (a >= ACTIVE_GRACE_MS || waited_ms >= VISE_WAIT_MS, Why::ViseNoHook),
        Vise::Failed => (true, Why::ViseNoHook),
    };
    match (head, done) {
        (_, false) => Plan::Wait,
        (Head::Original, true) => Plan::Hook(why),
        _ => Plan::Refuse,
    }
}

/// Handler faults in one session after which no more natives are called (a fault abandons the handler's frames, so a
/// lock it held stays held; see guard.rs).
pub const FAULT_LIMIT: u32 = 3;

/// What recording one fault means.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FaultVerdict {
    /// First fault of this native hash: log it.
    pub log_it: bool,
    /// This fault reached the limit: natives stop now.
    pub latched_now: bool,
}

#[derive(Debug, Default)]
pub struct FaultCount {
    hashes: Vec<u64>,
    count: u32,
}

impl FaultCount {
    pub const fn new() -> FaultCount {
        FaultCount { hashes: Vec::new(), count: 0 }
    }

    pub fn record(&mut self, hash: u64) -> FaultVerdict {
        self.count += 1;
        let log_it = !self.hashes.contains(&hash);
        if log_it {
            self.hashes.push(hash);
        }
        FaultVerdict { log_it, latched_now: self.count == FAULT_LIMIT }
    }

    pub fn latched(&self) -> bool {
        self.count >= FAULT_LIMIT
    }

    pub fn count(&self) -> u32 {
        self.count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIG: [u8; 19] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0xD8, 0x04, 0x00, 0x00];

    #[test]
    fn head_is_classified() {
        assert_eq!(classify_head(&ORIG, &ORIG), Head::Original);
        let mut vise = ORIG;
        vise[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
        assert_eq!(classify_head(&vise, &ORIG), Head::Detour);
        let mut rel = ORIG;
        rel[0] = 0xE9;
        assert_eq!(classify_head(&rel, &ORIG), Head::Detour);
        let mut rip_disp = ORIG;
        rip_disp[..6].copy_from_slice(&[0xFF, 0x25, 0x10, 0, 0, 0]);
        assert_eq!(classify_head(&rip_disp, &ORIG), Head::Detour);
        let mut mov_jmp = ORIG;
        mov_jmp[..12].copy_from_slice(&[0x48, 0xB8, 1, 2, 3, 4, 5, 6, 0, 0, 0xFF, 0xE0]);
        assert_eq!(classify_head(&mov_jmp, &ORIG), Head::Detour);
        let mut other = ORIG;
        other[0] = 0xCC;
        assert_eq!(classify_head(&other, &ORIG), Head::Other);
        assert_eq!(classify_head(&[], &ORIG), Head::Other);
    }

    #[test]
    fn waits_for_vise_hook_and_chains_when_it_comes() {
        assert_eq!(plan(Vise::Starting, Head::Original, 0), Plan::Wait);
        assert_eq!(plan(Vise::Starting, Head::Original, VISE_WAIT_MS - 1), Plan::Wait);
        assert_eq!(plan(Vise::Active(10), Head::Original, 20_000), Plan::Wait);
        assert_eq!(plan(Vise::Active(10), Head::Detour, 20_000), Plan::Hook(Why::DetourPresent));
        assert_eq!(plan(Vise::Absent, Head::Detour, 0), Plan::Hook(Why::DetourPresent));
    }

    #[test]
    fn hooks_itself_when_vise_is_absent_or_placed_no_hook() {
        assert_eq!(plan(Vise::Absent, Head::Original, ABSENT_GRACE_MS - 1), Plan::Wait);
        assert_eq!(plan(Vise::Absent, Head::Original, ABSENT_GRACE_MS), Plan::Hook(Why::ViseAbsent));
        assert_eq!(plan(Vise::Starting, Head::Original, ABSENT_GRACE_MS), Plan::Wait);
        assert_eq!(plan(Vise::Starting, Head::Original, VISE_WAIT_MS), Plan::Hook(Why::ViseNoHook));
        assert_eq!(plan(Vise::Active(ACTIVE_GRACE_MS), Head::Original, 6_000), Plan::Hook(Why::ViseNoHook), "ACTIVE and no hook: none comes");
        assert_eq!(plan(Vise::Failed, Head::Original, 0), Plan::Hook(Why::ViseNoHook));
    }

    #[test]
    fn vise_state_is_read_from_its_status() {
        assert_eq!(vise_from_state(0, 0), Vise::Starting);
        assert_eq!(vise_from_state(1, 0), Vise::Starting);
        assert_eq!(vise_from_state(2, 7), Vise::Active(7));
        assert_eq!(vise_from_state(3, 0), Vise::Failed);
    }

    #[test]
    fn unknown_bytes_are_refused_after_the_wait() {
        assert_eq!(plan(Vise::Absent, Head::Other, 0), Plan::Wait);
        assert_eq!(plan(Vise::Absent, Head::Other, ABSENT_GRACE_MS), Plan::Refuse);
        assert_eq!(plan(Vise::Starting, Head::Other, ABSENT_GRACE_MS), Plan::Wait);
        assert_eq!(plan(Vise::Starting, Head::Other, VISE_WAIT_MS), Plan::Refuse);
    }

    #[test]
    fn faults_log_once_per_hash_and_latch_at_the_limit() {
        let mut f = FaultCount::new();
        assert!(!f.latched());
        assert_eq!(f.record(7), FaultVerdict { log_it: true, latched_now: false });
        assert_eq!(f.record(7), FaultVerdict { log_it: false, latched_now: false });
        assert!(!f.latched());
        assert_eq!(f.record(9), FaultVerdict { log_it: true, latched_now: true });
        assert!(f.latched());
        assert_eq!(f.record(9), FaultVerdict { log_it: false, latched_now: false });
        assert_eq!(f.count(), 4);
    }
}
