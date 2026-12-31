//! The preview copy (owner decisions 2026-12-10: the menu works anywhere; "utilize the Modmee method"; go with VISE).
//! While the Villain Wear menu is open, a copy of the played character stands in their place and is the one dressed;
//! the played character is hidden behind it and never dressed. On close the copy is deleted and the player shown again.
//!
//! Method (findings/BZ, from Modmee 0.26.2 creator.inc / plugin.cpp, GPL-3.0, and VISE 0.3.2 core, MIT):
//! - the copy is created by PED::_CREATE_PED_OUTFIT_VARIANT through VISE on the game's script thread, with the running
//!   script program's ped task token; the async task is pinned and polled through the script's strong-handle table;
//! - a ped made this way belongs to that script: it is touched and deleted only while that script runs (DELETE_PED
//!   from another script read a null pointer, Modmee 12-06);
//! - it arrives invisible: freeze, invincible, no collision, then shown;
//! - the player is hidden with ENTITY::SET_ENTITY_VISIBLE only while the copy stands, from the copy's script (a show
//!   only takes back a hide filed under its own script); a failed copy leaves the player shown;
//! - close: the takeover lets go of the copy first (no dress job may be in flight at delete), then the copy is
//!   deleted and the player shown, said again for 3 s.
//! The dressing itself is the wardrobe takeover's (probe_live::takeover_frame), pointed at `COPY_PED`.
//!
//! Targets (owner 12-11, `target.rs`): the same machine stands in for the other lead (a copy of THEIR model, dressed to
//! their own outfit, read from their real ped) and for a person: the nearest person of the world (adopted, held still,
//! dressed directly, given back unfrozen, never deleted) or a person created in front of the player (the model loaded
//! first, bounded; deleted on close from its own script unless kept). The player is hidden only behind a copy. Before a
//! person is let go its kept look goes back on (the hovered preview comes off; bounded, `npc_settled`).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering::*};
use std::sync::Mutex;
use std::time::Instant;

use crate::target_logic::Kind;
use crate::vise_link::invoke;

/// Config `preview_copy = on` (default off).
pub static ENABLED: AtomicBool = AtomicBool::new(false);
/// The menu is open (overlay thread).
pub static WANT: AtomicBool = AtomicBool::new(false);
static PREV_WANT: AtomicBool = AtomicBool::new(false);
/// Clean button pressed in UI: wash blood, dirt, grime, and wetness off the player and preview copy on the script thread.
pub static CLEAN_REQUESTED: AtomicBool = AtomicBool::new(false);
/// The copy's CPed* while it stands and may be dressed; 0 otherwise. Read by the takeover on the frame thread.
pub static COPY_PED: AtomicUsize = AtomicUsize::new(0);
/// Last `now_ms()` the `St::On` owner script ticked (used to detect save-reload script death).
static LAST_OWNER_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// New copies asked after a lost owner script (`owner_retry`) this session, and the cap.
static OWNER_RETRY: AtomicU32 = AtomicU32::new(0);
const OWNER_RETRIES: u32 = 3;
/// The stand-in's model (the takeover accepts a stand-in of this model, not only the player's), 0 = none.
pub static TARGET_MODEL: AtomicU64 = AtomicU64::new(0);
/// Where the takeover's base look comes from: `BASE_PLAYER` (the player's worn list), `BASE_PED_PTR` (the CPed* in
/// `BASE_PED`: the other lead's real ped) or `BASE_OWN` (what the stand-in wears when first taken: a person).
pub static BASE_SRC: AtomicU8 = AtomicU8::new(BASE_PLAYER);
pub static BASE_PED: AtomicUsize = AtomicUsize::new(0);
/// The takeover's look book key for this stand-in (target_logic::look_key).
pub static LOOK_KEY: AtomicU64 = AtomicU64::new(0);
/// The Mandy parlor copy's CPed* while it stands ready beside Lucia's copy (owner 12-11, option A; `parlor.rs`), 0 none.
/// The takeover dresses it only while `parlor::IN_USE`.
pub static PARLOR_PED: AtomicUsize = AtomicUsize::new(0);
pub const BASE_OWN: u8 = 0;
pub const BASE_PLAYER: u8 = 1;
pub const BASE_PED_PTR: u8 = 2;
static SETTLE_SEQ: AtomicU32 = AtomicU32::new(1);
/// Ped pointer of the parked preview copy while the menu is closed (`COPY_PED` is cleared on close,
/// but the parked ped stays in the pool wearing the player's mask and must not trip `mesh_patch` shared checks).
pub static PARKED_COPY_PED: AtomicUsize = AtomicUsize::new(0);
/// Ped pointer of the parked parlor copy while the menu is closed.
pub static PARKED_PARLOR_PED: AtomicUsize = AtomicUsize::new(0);

/// True when `p` is any active or parked preview/parlor copy owned by Villain Wear.
pub fn is_our_ped(p: usize) -> bool {
    p != 0
        && (p == COPY_PED.load(Acquire)
            || p == PARLOR_PED.load(Acquire)
            || p == PARKED_COPY_PED.load(Acquire)
            || p == PARKED_PARLOR_PED.load(Acquire))
}

/// Alias for [`is_our_ped`]: matches any active or parked preview/parlor copy.
pub fn is_any_copy(p: usize) -> bool {
    is_our_ped(p)
}

/// Config `preview_copy_keep = on|off` (default on, owner 12-11): a lead's copy is parked on close (hidden, frozen, no
/// collision, dressed) and used again on the next open instead of a new spawn; recreated only when it is gone or the
/// player, model, target or base source changed (target_logic::reuse_parked).
pub static KEEP_ALIVE: AtomicBool = AtomicBool::new(true);
/// When the copy's own script last ran (preview_copy clock, ms): the takeover's whole-outfit dressing needs it
/// (probe_live CollLink::alive; live r18e 07:19 it went quiet for 33 s).
pub static OWNER_SEEN_MS: AtomicU64 = AtomicU64::new(0);
/// DLL unload asked (DllMain: a flag only): a parked or standing copy is deleted from its script on the next tick.
static UNLOADING: AtomicBool = AtomicBool::new(false);
/// A parked copy whose script has not run for this long is forgotten (it cannot be touched from another script).
const PARKED_OWNER_LOST_MS: u64 = 60_000;
/// A parked copy is looked at (exists, same player) at most this often while the menu is closed.
const PARKED_CHECK_MS: u64 = 1_000;

pub(crate) mod nat {
    pub const PLAYER_PED_ID: u64 = 0x6471F11FF69D8A77;
    pub const GET_ENTITY_MODEL: u64 = 0x6DEF2C9A2589560C;
    pub const GET_ENTITY_COORDS: u64 = 0x6C660BB25792A0F9;
    pub const GET_ENTITY_HEADING: u64 = 0x91D0AAF83DCF226A;
    pub const DOES_ENTITY_EXIST: u64 = 0xD1F0E9882BD42914;
    pub const FREEZE_ENTITY_POSITION: u64 = 0x294E68AB82610485;
    pub const SET_ENTITY_INVINCIBLE: u64 = 0x3BD903475A3C78C9;
    pub const SET_ENTITY_COMPLETELY_DISABLE_COLLISION: u64 = 0xB7EC78A51FA7F137;
    pub const SET_ENTITY_VISIBLE: u64 = 0x37B27ED0E86B4B03;
    pub const RESET_ENTITY_ALPHA: u64 = 0xB88626548BB4610B;
    pub const DELETE_PED: u64 = 0x066C9A3A33F10EBF;
    /// PED::IS_PED_READY_TO_RENDER (Ped) -> BOOL (natives.1.0.2.1.json, rva 0x04BD14F0): the game's mesh build finished.
    pub const IS_PED_READY_TO_RENDER: u64 = 0x273014C35F437051;
    pub const DELETE_ENTITY: u64 = 0x42E65B68B32C7387;
    pub const CREATE_PED_OUTFIT_VARIANT: u64 = 0x84FAC91ED5FE7B56;
    pub const SET_ENTITY_COORDS: u64 = 0xF9F5FD94F97BC258;
    pub const SET_ENTITY_HEADING: u64 = 0xBA3B9AE430D463F9;
    /// TASK_STAND_STILL(Ped, int ms): -1 holds a plain idle stand (findings/ED-kerosene-vise-deep.md s5.5, PROVEN).
    pub const TASK_STAND_STILL: u64 = 0x126CE6A66E641EC1;
    /// CLEAR_PED_TASKS_IMMEDIATELY(Ped, b, b) (VISE natives-verified-1.0.2.1): no task at all, as the parlor copy
    /// stands (owner 12-12: the face close-up should hold still like the tattoo parlor).
    pub const CLEAR_PED_TASKS_IMMEDIATELY: u64 = 0x834CDF67555CB075;
    /// SET_PED_CAN_HEAD_IK(Ped, b) / TASK_CLEAR_LOOK_AT(Ped): the head stops turning to look at things.
    pub const SET_PED_CAN_HEAD_IK: u64 = 0xD3AACF233EE3E7F6;
    pub const TASK_CLEAR_LOOK_AT: u64 = 0x4E646976F07FB0E2;
    /// _IS_CUTSCENE_PLAYING (anim_wheel.rs): no hide is taken back while one plays (it may own the hide).
    pub const IS_CUTSCENE_PLAYING: u64 = 0x5729_0336_25ED_A6F2;
    /// SET_PED_CAN_PLAY_AMBIENT_ANIMS / _AMBIENT_BASE_ANIMS / _GESTURE_ANIMS(Ped, BOOL): off stops the idle
    /// fidgets TASK_STAND_STILL still plays (VISE native table).
    pub const SET_PED_CAN_PLAY_AMBIENT_ANIMS: u64 = 0x66DA58F19C8C2ECB;
    pub const SET_PED_CAN_PLAY_AMBIENT_BASE_ANIMS: u64 = 0xEADAB8BFF14FA7A2;
    pub const SET_PED_CAN_PLAY_GESTURE_ANIMS: u64 = 0xCDFA7FDB450DF3AB;
    pub const CLEAR_PED_BLOOD_DAMAGE: u64 = 0x5A5BA7E8701DD98A;
    pub const CLEAR_PED_ENV_DIRT: u64 = 0x597BAD5A9A7A26AA;
    pub const CLEAR_PED_WETNESS: u64 = 0x255BC181638DF889;
    pub const CLEAR_PED_SWEAT: u64 = 0xEBD9415696ACCF5C;
    pub const SET_OUTFIT_DIRT_LEVEL: u64 = 0x93CA7214A2F6FBF2;
    pub const SET_OUTFIT_WETNESS_LEVEL: u64 = 0xF035151831499B64;
    pub const SET_PED_HAIR_WETNESS: u64 = 0x10128FD6A87EE4A5;
    pub const CLEAR_PED_BLOOD_DAMAGE_BY_ZONE: u64 = 0xABF7_260B_A91C_4873;
    pub const CLEAR_PED_DAMAGE_DECAL_BY_ZONE: u64 = 0x1033_B5D5_ADC3_8651;
    pub const CLEAR_PED_OVERLAY_DAMAGE_BY_ZONE: u64 = 0x778E_AF02_CB3E_EEEB;
    pub const CLEAR_PED_WEAR_DECALS_BY_ZONE: u64 = 0xFDF5_C228_1251_A7EC;
    pub const SET_PED_WETNESS_AMOUNT: u64 = 0x8F17_5D34_0630_0A44;
    pub const SET_PED_SWEAT: u64 = 0xA69C_82E0_D84F_BFA0;
    pub const GET_PERSCHAR_INDEX_FROM_PED_INDEX: u64 = 0xC2AF_EF69_CD5E_1C47;
    pub const GET_PERSCHAR_INFO_HASH: u64 = 0xE14D_40F7_F7B2_B95D;
    pub const SET_PERSCHAR_DIRT_INTENSITY: u64 = 0x8F56_9CB8_9CA9_B778;
    pub const SET_PERSCHAR_DIRT_ZONE_LEVEL: u64 = 0x5599_F0AA_2537_F0C7;
    pub const RESET_SPECIFIC_PERSCHAR_DIRT_ZONE_BY_HASH: u64 = 0x1BEB_B141_206D_576B;
    pub const RESET_PERSCHAR_DIRT: u64 = 0xB97D_FBC7_24BF_CF47;
}

/// Game routines called directly, by RVA in game_scarlett_master.exe 1.0.2.1, each checked by its first 16 bytes.
pub(crate) struct Site {
    pub(crate) rva: usize,
    pub(crate) bytes: [u8; 16],
}
const S_TASK_PIN: Site = Site { rva: 0x0381_A110, bytes: [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x38, 0x48, 0x89, 0xd7] };
const S_TASK_UNPIN: Site = Site { rva: 0x0205_D410, bytes: [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x28, 0x83, 0x39, 0x00] };
const S_ENTITY_TO_GUID: Site = Site { rva: 0x002A_6520, bytes: [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x38, 0xc5, 0xf8, 0x57, 0xc0, 0x48, 0x89, 0xd6] };
const S_RESOLVE_ENTITY: Site = Site { rva: 0x0526_E340, bytes: [0x56, 0x48, 0x83, 0xec, 0x20, 0xe8, 0x86, 0x8f, 0x1c, 0xfb, 0x48, 0x85, 0xc0, 0x74, 0x1e, 0x48] };
static RESOLVE_FAULTED: AtomicBool = AtomicBool::new(false);
const RVA_PED_POOL: usize = 0x0ABB_6918;
const PED_TASK_TYPE_HASH: u64 = 0x50C4_00F3_3D4A_0D55;

const SPAWN_TIMEOUT_MS: u64 = 15_000;
const RELEASE_WAIT_MS: u64 = 50;
const SHOW_FOR_MS: u64 = 3_000;
const OWNER_WAIT_LOG_MS: u64 = 5_000;
/// The copy stays unseen (the player shown) until its first look went on, at most this long (owner 12-10: the default
/// Jason showed for ~2 s before the outfit). UNVERIFIED: that the unseen copy takes the apply.
const SHOW_BY_MS: u64 = 3_000;
/// Create NPC: the model loads in this long (model_swap's LOAD_MS), then a script has this long to make the person.
const MODEL_LOAD_MS: u64 = 8_000;
const NO_SCRIPT_MS: u64 = 10_000;
/// A person's kept look going back on before it is let go: at most this long (coll_dress waits up to 15 s itself).
const SETTLE_MS: u64 = 16_000;

pub(crate) type H = (u64, u64);

#[derive(Debug, Clone, Copy, PartialEq)]
enum St {
    Off,
    /// Create NPC: the model is being loaded (bounded, MODEL_LOAD_MS).
    Loading,
    Spawning,
    Setup,
    On,
    /// The takeover was told to let go; delete (or let go of a person) after RELEASE_WAIT_MS.
    Releasing,
        /// Copy deleted (or gone) or parked: show the player for SHOW_FOR_MS.
    Showing,
    /// A lead's copy kept between menu opens (`KEEP_ALIVE`): hidden, frozen, no collision, wearing its last look.
    Parked,
    /// A spawn failed: nothing more until the menu closes.
    Failed,
}

/// The parlor copy's own states (inside a standing lead copy; same script, parked and deleted with it).
#[derive(Debug, Clone, Copy, PartialEq)]
enum PSt {
    Off,
    Spawning,
    Ready,
    /// Given up for this session (`parlor::fail` said why).
    Gone,
}

/// The Mandy parlor copy: a cs_mandy ped made by the lead copy's script, in the copy's place, unseen until the
/// takeover dresses it (then the lead copy is unseen instead).
#[derive(Clone, Copy)]
struct Parlor {
    st: PSt,
    since: u64,
    sp: Spawn,
    h: H,
    ptr: usize,
    /// Seen now (the lead copy unseen).
    shown: bool,
    /// When the takeover took it up (it is shown once dressed, or after SHOW_BY_MS).
    use_since: u64,
    /// Copies of it that went away by themselves (a third is not made).
    lost: u8,
    /// Her pack's state before she is made was logged once.
    pack_noted: bool,
}

const NO_PARLOR: Parlor = Parlor { st: PSt::Off, since: 0, sp: Spawn::NONE, h: (0, 0), ptr: 0, shown: false, use_since: 0, lost: 0, pack_noted: false };

struct Copy {
    st: St,
    since: u64,
    sp: Spawn,
    owner: usize,
    h: H,
    player: H,
    model: u64,
    hidden: bool,
    hide_at: u64,
    /// A delete waits for the ped's build (target_logic::delete_gate): (when first wanted, when seen ready), 0 = unset.
    del_gate: (u64, u64),
    owner_wait_logged: bool,
    /// The copy is shown (and the player hidden): only once it wears its first look, or after SHOW_BY_MS.
    shown: bool,
    /// What stands (owner 12-11, target.rs): the played lead's copy, the other lead's copy, or a person.
    kind: Kind,
    /// Whose outfit variants the collections use: the player, the other lead's real ped, or the person itself.
    source: H,
    /// The stand-in's CPed* while it stands.
    ptr: usize,
    /// Where the takeover's base look comes from (BASE_SRC) and the other lead's CPed* (BASE_PED).
    base_src: u8,
    base_ped: usize,
    /// A person this menu created (Create NPC), and whether the owner kept it.
    ours: bool,
    kept: bool,
    /// Play as NPC was confirmed: model_swap takes the person once it is let go.
    play_after: bool,
    /// A person's kept look going back on before it is let go: (dress seq, since).
    settle: Option<(u32, u64)>,
    /// The person's kept look (the takeover's base for this stand-in), taken while it stood.
    npc_base: Option<(Vec<u32>, Vec<(u32, u32)>)>,
    next_status: u64,
    /// Showing after a park (not a delete): Parked follows, the copy is kept.
    park: bool,
    /// When the copy's script last ran (Parked: forgotten after PARKED_OWNER_LOST_MS without it).
    owner_seen: u64,
    /// The Mandy parlor copy beside a Lucia copy (owner 12-11, option A).
    parlor: Parlor,
}

const NO_COPY: Copy = Copy {
    st: St::Off,
    since: 0,
    sp: Spawn::NONE,
    owner: 0,
    h: (0, 0),
    player: (0, 0),
    model: 0,
    hidden: false,
    hide_at: 0,
    del_gate: (0, 0),
    owner_wait_logged: false,
    shown: false,
    kind: Kind::Me,
    source: (0, 0),
    ptr: 0,
    base_src: BASE_PLAYER,
    base_ped: 0,
    ours: false,
    kept: false,
    play_after: false,
    settle: None,
    npc_base: None,
    next_status: 0,
    park: false,
    owner_seen: 0,
    parlor: NO_PARLOR,
};

static STATE: Mutex<Copy> = Mutex::new(NO_COPY);
static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
static TLS_SLOT: AtomicUsize = AtomicUsize::new(usize::MAX);

pub(crate) fn now_ms() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// One line in the probe log (`VWPROBE/1 ... ev=copy_<what>`).
pub fn note(what: &str, detail: &str) {
    crate::probe_live::emit_ext(&format!("copy_{what}"), &[("detail", detail.to_string())]);
}

pub fn note_with(what: &str, detail: impl FnOnce() -> String) {
    crate::probe_live::emit_lazy("copy_", what, detail);
}

/// The game's image as `lib.rs` found it (under the larp hosts the process exe is the launcher, not the game).
pub(crate) fn base() -> usize {
    crate::GAME_BASE.load(Relaxed)
}

fn image_size(base: usize) -> usize {
    // the PE header's SizeOfImage never changes while the image stays mapped: read it once per base (it ran on every tick)
    static CACHED: (AtomicUsize, AtomicUsize) = (AtomicUsize::new(0), AtomicUsize::new(0));
    if base != 0 && CACHED.0.load(Relaxed) == base {
        return CACHED.1.load(Relaxed);
    }
    let pe = crate::mem::u32(base + 0x3c).unwrap_or(0) as usize;
    let size = crate::mem::u32(base + pe + 0x50).unwrap_or(0) as usize;
    if base != 0 && size != 0 {
        CACHED.1.store(size, Relaxed);
        CACHED.0.store(base, Relaxed);
    }
    size
}

pub(crate) fn site_ok(base: usize, s: &Site) -> bool {
    if base == 0 {
        return false;
    }
    static CACHE: std::sync::Mutex<Vec<(usize, usize)>> = std::sync::Mutex::new(Vec::new());
    if let Ok(g) = CACHE.lock() {
        if g.contains(&(base, s.rva)) {
            return true;
        }
    }
    let mut b = [0u8; 16];
    if !crate::mem::bytes(base + s.rva, &mut b) {
        return false;
    }
    let ok = if HOOKED_RVAS.contains(&s.rva) {
        // we patch this entry ourselves (fur copies at 0x65FB0): the check stays exact, our own jump over the
        // routine's first bytes leaves it callable
        crate::hook::same_or_hooked(base + s.rva, &b, &s.bytes)
    } else {
        // called only, never patched by us (the scene lock routines, outfit lookups, pack-hold calls ...): another
        // loader's detour at the entry (Bandaid, VISE, ExtendedShops) still runs the routine
        crate::hook::call_site_ok(&b, &s.bytes)
    };
    if ok {
        if let Ok(mut g) = CACHE.lock() {
            if !g.contains(&(base, s.rva)) && g.len() < 256 {
                g.push((base, s.rva));
            }
        }
    }
    ok
}

/// Routines this mod puts an entry hook on that are also checked as call sites: exact bytes (or our own jump).
/// 0x65FB0 is the item lookup (add_items S_LOOKUP, fur copies).
const HOOKED_RVAS: [usize; 1] = [0x0006_5FB0];

pub(crate) fn rd(a: usize) -> Option<usize> {
    if a < 0x10000 {
        return None;
    }
    crate::mem::u64(a).map(|v| v as usize)
}

fn tls_block(slot: usize) -> Option<usize> {
    if slot >= 128 {
        return None;
    }
    // On Windows the thread's own TLS array holds the host's libraries: the title's block is the host's to name.
    #[cfg(windows)]
    if let Some(h) = crate::host() {
        return (slot == 0).then(|| h.memory().title_tls_block()).filter(|b| *b >= 0x10000);
    }
    let arr: usize;
    // SAFETY: reads this thread's TEB field 0x58 (the TLS array pointer); no memory is written.
    unsafe { std::arch::asm!("mov {}, gs:[0x58]", out(reg) arr, options(nostack, readonly, preserves_flags)) };
    rd(arr + slot * 8).filter(|b| *b >= 0x10000)
}

/// The script program running on this thread (vtable slot 4 of the script context at [TLS block + 0x1478]).
fn program_at(base: usize, size: usize, slot: usize) -> Option<usize> {
    let b = tls_block(slot)?;
    let ctx = rd(b + 0x1478)?;
    let fb = rd(ctx + 0x40)?;
    let cf = rd(ctx + 0x48)?;
    if cf < fb {
        return None;
    }
    let vt = rd(ctx)?;
    let in_image = |a: usize| a >= base && a < base + size;
    if !in_image(vt) {
        return None;
    }
    let f4 = rd(vt + 0x20)?;
    if !in_image(f4) {
        return None;
    }
    // SAFETY: the context's own GetProgram (vtable slot 4, inside the exe), called with the context, guarded.
    let prog = crate::guard::guarded(|| unsafe { std::mem::transmute::<usize, extern "win64" fn(usize) -> usize>(f4)(ctx) }).ok()?;
    let count = crate::mem::u32(prog + 0x144)?;
    if prog < 0x10000 || count == 0 || count > 64 || rd(prog + 0x148).is_none() {
        return None;
    }
    Some(prog)
}

fn current_program(base: usize, size: usize) -> Option<(usize, usize)> {
    let s = TLS_SLOT.load(Relaxed);
    if s < 128 {
        if let Some(p) = program_at(base, size, s) {
            return Some((p, s));
        }
    }
    (0..128).find_map(|k| program_at(base, size, k).map(|p| (p, k))).inspect(|(_, k)| TLS_SLOT.store(*k, Relaxed))
}

/// The script program the preview copy belongs to, 0 when there is none (or the state is busy).
pub(crate) fn owner_program() -> usize {
    STATE.try_lock().map_or(0, |c| c.owner)
}

/// Whether `prog` has a ped task type, so the preview copy can be asked for through it. Remembered per program:
/// the script host asks on every script entry until one answers yes.
pub(crate) fn has_ped_task(prog: usize) -> bool {
    static SEEN: Mutex<Vec<(usize, bool)>> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&(_, has)) = seen.iter().find(|(p, _)| *p == prog) {
        return has;
    }
    let has = task_token(prog) != 0;
    if seen.len() >= 1024 {
        seen.clear();
    }
    seen.push((prog, has));
    has
}

/// Looks up a script task type token by `type_hash` in `prog`'s task-type table (0 if none).
pub(crate) fn task_token_for(prog: usize, type_hash: u64) -> u32 {
    let (Some(tab), Some(count)) = (rd(prog + 0x148), crate::mem::u32(prog + 0x144)) else { return 0 };
    const STRIDE: usize = 136;
    for i in 0..count.min(64) as usize {
        let e = tab + i * 24;
        let (Some(m), Some(bt), Some(et)) = (rd(e), crate::mem::u32(e + 16), crate::mem::u32(e + 20)) else { continue };
        if et <= bt || et - bt > 200_000 {
            continue;
        }
        let Some(recs) = rd(m + 0x30) else { continue };
        for t in bt..et {
            match crate::mem::u64(recs + (t - bt) as usize * STRIDE + 0x10) {
                Some(h) if h == type_hash => return t,
                Some(_) => {}
                None => break,
            }
        }
    }
    0
}

/// The ped task token of the current script program (its task-type table), 0 if none.
fn task_token(prog: usize) -> u32 {
    task_token_for(prog, PED_TASK_TYPE_HASH)
}

fn strong_target(slot: usize, strong: u32) -> Option<usize> {
    let b = tls_block(slot)?;
    let heap = rd(b + 0x1470)?;
    let slots = rd(heap + 0x1610)?;
    let stride = crate::mem::u32(heap + 0x161C)? as usize;
    if !(8..=0x1000).contains(&stride) {
        return None;
    }
    rd(slots + ((strong as usize >> 4) & 0xFF_FFFF) * stride).map(|t| t & 0x00FF_FFFF_FFFF_FFFF)
}

pub(crate) fn handle_args(h: H) -> [u64; 2] {
    [h.0, h.1]
}

pub(crate) fn ent_bool(hash: u64, h: H, a: bool) {
    let _ = invoke(hash, &[h.0, h.1, a as u64]);
}

pub(crate) fn exists(h: H) -> bool {
    (h.0 | h.1) != 0 && invoke(nat::DOES_ENTITY_EXIST, &handle_args(h)).is_some_and(|r| r[0] & 1 == 1)
}

/// The game says `h` has finished building its look (Kerosene wearlook.cpp / game.cpp poll this before they read, dress,
/// switch to or delete a new ped). False when the native cannot be asked: the callers' 2 s cap bounds every wait.
pub(crate) fn ready_to_render(h: H) -> bool {
    (h.0 | h.1) != 0 && invoke(nat::IS_PED_READY_TO_RENDER, &handle_args(h)).is_some_and(|r| r[0] & 1 == 1)
}

pub(crate) fn player() -> Option<H> {
    invoke(nat::PLAYER_PED_ID, &[]).map(|r| (r[0], r[1])).filter(|h| (h.0 | h.1) != 0)
}

/// A ped the running script asked the game to create (Kerosene spawn.cpp method): the async create's task, pinned,
/// polled through the script's strong-handle table. `owner` is the script program the ped belongs to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Spawn {
    holder: [u64; 4],
    strong: u32,
    slot: usize,
    pub owner: usize,
    since: u64,
}

impl Spawn {
    const NONE: Spawn = Spawn { holder: [0; 4], strong: 0, slot: 0, owner: 0, since: 0 };
}

pub(crate) enum Polled {
    Wait,
    Done(H),
    Failed(String),
}

thread_local! {
    /// The program/slot the script host already looked up for this frame's tick (None outside it).
    static FRAME_CUR: std::cell::Cell<Option<(usize, usize)>> = const { std::cell::Cell::new(None) };
}

/// Shares the script host's `current()` result with `tick` so the TLS lookup runs once per frame.
pub(crate) fn set_frame_current(c: Option<(usize, usize)>) {
    FRAME_CUR.with(|f| f.set(c));
}

/// The script program running on this thread and its TLS slot (only from inside the VISE tick).
pub(crate) fn current() -> Option<(usize, usize)> {
    if let Some(c) = FRAME_CUR.with(|f| f.get()) {
        return Some(c);
    }
    let base = base();
    if base == 0 {
        return None;
    }
    current_program(base, image_size(base))
}

/// Asks the game for a ped of `model` at `pos` (two cells: x|y, z|w), facing `heading` (f32 radian bits, as
/// GET_ENTITY_HEADING returns it). `Ok(None)`: the script on this thread has no ped task yet, try a later tick.
pub(crate) fn spawn_begin(model: u64, pos: [u64; 2], heading: u32) -> Result<Option<Spawn>, String> {
    let base = base();
    let Some((prog, slot)) = (base != 0).then(current).flatten() else {
        waiting("no script program on this thread (TLS scan found none)");
        return Ok(None);
    };
    let token = task_token(prog);
    if token == 0 {
        waiting("the running script has no ped task type");
        return Ok(None);
    }
    if !site_ok(base, &S_TASK_PIN) || !site_ok(base, &S_TASK_UNPIN) {
        return Err("pin/unpin routines are not what this build expects".into());
    }
    let args = [model, pos[0], pos[1], u64::from(heading), 1, 0, 1, 0, 0, (-15_793_149i32) as u32 as u64, 1, 0, 0, u64::from(token)];
    let Some(r) = invoke(nat::CREATE_PED_OUTFIT_VARIANT, &args) else { return Err("the create call was refused".into()) };
    let task = r[0] as usize;
    if crate::mem::u64(task).is_none() {
        return Err(format!("bad task pointer {task:#x}"));
    }
    let mut holder = [0u64; 4];
    let pin: extern "win64" fn(*mut [u64; 4], usize) = unsafe { std::mem::transmute(base + S_TASK_PIN.rva) };
    // SAFETY: the game's task pin (bytes checked) with a 32-byte holder and the task it returned; guarded.
    if crate::guard::guarded(|| pin(&mut holder, task)).is_err() || holder[0] as u32 == 0 {
        return Err("could not pin the spawn task".into());
    }
    Ok(Some(Spawn { holder, strong: holder[0] as u32, slot, owner: prog, since: now_ms() }))
}

/// Polls a spawn once. On timeout the task stays pinned: never unpin a running task (heap corruption, Kerosene).
pub(crate) fn spawn_poll(sp: &Spawn, now: u64) -> Polled {
    let base = base();
    if let Some(at) = strong_target(sp.slot, sp.strong) {
        let q: Vec<u64> = (0..8).map_while(|i| crate::mem::u64(at + i * 8)).collect();
        if q.len() == 8 {
            let status = (q[2] >> 16) & 0xFF;
            if status >= 5 {
                let unpin: extern "win64" fn(*mut [u64; 4], usize) = unsafe { std::mem::transmute(base + S_TASK_UNPIN.rva) };
                let mut holder = sp.holder;
                // SAFETY: the game's unpin (bytes checked at begin) on the holder its pin filled; guarded.
                let _ = crate::guard::guarded(|| unpin(&mut holder, 0));
                if status != 5 || q[4] != 0 || (q[5] | q[6]) == 0 {
                    return Polled::Failed(format!("status={status} error={:#x}", q[4]));
                }
                return Polled::Done((q[5], q[6]));
            }
        }
    }
    if now.saturating_sub(sp.since) > SPAWN_TIMEOUT_MS {
        return Polled::Failed("no ped in 15 s (the task stays pinned)".into());
    }
    Polled::Wait
}

/// Polls a timed-out ped spawn task so a late-arriving ped can be unpinned and deleted instead of leaking.
/// Returns `None` while still running; `Some(Ok(h))` if a ped arrived; `Some(Err(...))` if the task ended without one.
pub(crate) fn spawn_poll_late(sp: &Spawn) -> Option<Result<H, String>> {
    let base = base();
    if base == 0 {
        return None;
    }
    let at = strong_target(sp.slot, sp.strong)?;
    let q: Vec<u64> = (0..8).map_while(|i| crate::mem::u64(at + i * 8)).collect();
    if q.len() < 8 {
        return None;
    }
    let status = (q[2] >> 16) & 0xFF;
    if status < 5 {
        return None;
    }
    let unpin: extern "win64" fn(*mut [u64; 4], usize) = unsafe { std::mem::transmute(base + S_TASK_UNPIN.rva) };
    let mut holder = sp.holder;
    // SAFETY: unpin (bytes checked at begin) on the holder filled by pin; guarded.
    let _ = crate::guard::guarded(|| unpin(&mut holder, 0));
    if status != 5 || q[4] != 0 || (q[5] | q[6]) == 0 {
        return Some(Err(format!("status={status} error={:#x}", q[4])));
    }
    Some(Ok((q[5], q[6])))
}

/// Pins an arbitrary async script task returned by natives like `VI_GIVE_ITEM_TO_PED_ASYNC` (Kerosene `spawn.cpp:235`).
pub(crate) fn pin_async_task(task: usize) -> Option<Spawn> {
    let base = base();
    if base == 0 || !site_ok(base, &S_TASK_PIN) || !site_ok(base, &S_TASK_UNPIN) {
        return None;
    }
    if crate::mem::u64(task).is_none() {
        return None;
    }
    let (prog, slot) = current_program(base, image_size(base))?;
    let mut holder = [0u64; 4];
    let pin: extern "win64" fn(*mut [u64; 4], usize) = unsafe { std::mem::transmute(base + S_TASK_PIN.rva) };
    if crate::guard::guarded(|| pin(&mut holder, task)).is_err() || holder[0] as u32 == 0 {
        return None;
    }
    Some(Spawn { holder, strong: holder[0] as u32, slot, owner: prog, since: now_ms() })
}

/// Polls a generic pinned async task; returns `Some(status == 5)` once done (`status >= 5`, unpinning it), or `None` while running.
pub(crate) fn poll_async_task(sp: &Spawn) -> Option<bool> {
    let base = base();
    if base == 0 {
        return None;
    }
    let at = strong_target(sp.slot, sp.strong)?;
    let q2 = crate::mem::u64(at + 16)?;
    let status = (q2 >> 16) & 0xFF;
    if status < 5 {
        return None;
    }
    let unpin: extern "win64" fn(*mut [u64; 4], usize) = unsafe { std::mem::transmute(base + S_TASK_UNPIN.rva) };
    let mut holder = sp.holder;
    let _ = crate::guard::guarded(|| unpin(&mut holder, 0));
    Some(status == 5)
}

pub(crate) fn active_copy(ped: usize) -> Option<H> {
    let c = STATE.try_lock().ok()?;
    (c.st == St::On && c.ptr == ped && (c.h.0 | c.h.1) != 0).then_some(c.h)
}

/// `ped` is the standing copy of a lead (Me or Partner): a ped our script created, which only our code dresses and which
/// is deleted, or parked hidden, on close. Never a person of the world or one created to be kept. false while the lock
/// is busy.
pub(crate) fn is_lead_copy(ped: usize) -> bool {
    STATE.try_lock().is_ok_and(|c| c.st == St::On && ped != 0 && c.ptr == ped && matches!(c.kind, Kind::Me | Kind::Partner))
}

/// What the section camera frames: the copy while it stands, else the player (only from inside the VISE tick).
pub(crate) fn target() -> Option<H> {
    match STATE.try_lock() {
        // the Mandy parlor copy while it is the one seen (the takeover dresses it): the camera and the tattoo aim follow it
        Ok(c) if c.st == St::On && c.parlor.shown && c.parlor.st == PSt::Ready && exists(c.parlor.h) => Some(c.parlor.h),
        Ok(c) if c.st == St::On && exists(c.h) => Some(c.h),
        _ => player(),
    }
}

/// The preview copy's and the parlor copy's handles (zero ones left out), for features that must never touch them
/// (fur_hostility.rs, menu_calm.rs). None when the lock is busy: callers skip their scan then instead of risking the copy.
pub(crate) fn own_peds_checked() -> Option<Vec<H>> {
    STATE.try_lock().ok().map(|c| [c.h, c.parlor.h].into_iter().filter(|h| (h.0 | h.1) != 0).collect())
}

static WAIT_NOTED: Mutex<String> = Mutex::new(String::new());

/// Why no copy is asked for yet: logged once per reason per opening (silence told nothing in run 05).
fn waiting(why: &str) {
    if let Ok(mut w) = WAIT_NOTED.try_lock() {
        if *w != why {
            *w = why.to_string();
            note("waiting", why);
        }
    }
}

/// No copy stands and nothing of the copy's is in flight (a model change waits for this).
pub(crate) fn idle() -> bool {
    // a parked copy is idle too: after a model change it is found stale and deleted on the next look (Parked)
    STATE.try_lock().is_ok_and(|c| c.st == St::Off || c.st == St::Parked || c.st == St::Failed && !c.hidden)
}

/// DllMain DLL_PROCESS_DETACH: a flag only; the next script tick (if any) deletes the copy from its own script.
pub fn unload() {
    UNLOADING.store(true, Relaxed);
}

/// Save-load teardown: release menu wants, active dress jobs, animations, face hold, and (when running inside the
/// copy's owner script, or when no copy owner exists) delete our preview/parlor peds and release `cs_mandy`.
/// Safe to call repeatedly while `save_loading(base)` is true until the owner script deletes any remaining copy.
pub fn on_save_load(base: usize) {
    WANT.store(false, Release);
    PREV_WANT.store(false, Relaxed);
    CLEAN_REQUESTED.store(false, Relaxed);
    crate::coll_dress::drop_all();
    clear_target();
    PARKED_COPY_PED.store(0, Release);
    PARKED_PARLOR_PED.store(0, Release);
    let cur = (base != 0).then(|| current_program(base, image_size(base))).flatten().map(|(p, _)| p);
    let Ok(mut c) = STATE.try_lock() else {
        crate::anim_play::release(None);
        return;
    };
    let in_owner = c.owner == 0 || cur == Some(c.owner);
    let held_mandy = MANDY_HELD_BY.load(Relaxed);
    if held_mandy != 0 && (cur == Some(held_mandy) || c.owner == 0) {
        MANDY_HELD_BY.store(0, Relaxed);
        let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[crate::parlor_logic::MANDY_MODEL]);
    }
    if in_owner {
        face_hold_release(exists(c.h).then_some(c.h));
        crate::anim_play::release(exists(c.h).then_some(c.h));
        parlor_delete(&mut c);
        if (c.h.0 | c.h.1) != 0 && exists(c.h) {
            match c.kind {
                Kind::Me | Kind::Partner => {
                    #[repr(align(16))]
                    struct A([u64; 2]);
                    let mut a = A([c.h.0, c.h.1]);
                    let _ = crate::guard::guarded(|| invoke(nat::DELETE_PED, &[std::ptr::addr_of_mut!(a.0) as u64]));
                }
                Kind::Create(_) | Kind::Stand(_) => {
                    if crate::target_logic::may_delete(c.ours, c.kept, c.h, player()) {
                        delete_ped(c.h);
                    }
                    if c.hidden {
                        set_hidden(&mut c, false);
                    }
                }
                Kind::Nearest => {
                    let _ = gcall(nat::FREEZE_ENTITY_POSITION, &[c.h.0, c.h.1, 0]);
                    let _ = gcall(crate::target::nat::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, &[c.h.0, c.h.1, 0]);
                }
            }
        }
        if c.model != 0
            && (c.st == St::Loading
                || c.st == St::Off
                || (c.st == St::Spawning && (c.kind.is_npc() || c.kind == Kind::Partner)))
        {
            let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[c.model]);
        }
        if c.hidden && exists(c.player) {
            set_hidden(&mut c, false);
        }
        LAST_OWNER_MS.store(0, Relaxed);
        *c = NO_COPY;
    } else {
        face_hold_release(None);
        crate::anim_play::release(None);
        c.ptr = 0;
        c.parlor.ptr = 0;
        if !exists(c.h) && !exists(c.parlor.h) {
            LAST_OWNER_MS.store(0, Relaxed);
            *c = NO_COPY;
        } else {
            c.park = false;
            c.st = St::Releasing;
            c.since = now_ms();
        }
    }
}

/// Called once `save_loading(base)` returns to false: drops any leftover pre-load owner state whose script never ran again.
pub(crate) fn on_save_load_done() {
    MANDY_HELD_BY.store(0, Relaxed);
    LAST_OWNER_MS.store(0, Relaxed);
    PARKED_COPY_PED.store(0, Release);
    PARKED_PARLOR_PED.store(0, Release);
    clear_target();
    if let Ok(mut c) = STATE.try_lock() {
        if c.st != St::Off || c.owner != 0 {
            *c = NO_COPY;
        }
    }
}

/// Main thread at load (lib.rs): `preview_copy_keep = off` turns keep-alive off (default on).
pub fn configure_keep(cfg_text: &str) {
    let mut keep = true;
    for line in cfg_text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case("preview_copy_keep") {
                keep = !v.trim().eq_ignore_ascii_case("off");
            }
        }
    }
    KEEP_ALIVE.store(keep, Relaxed);
}

/// Model size factors of the people in the world now (owner 12-11 height rule, core `height`): a read-only walk of the
/// ped pool, each ped's model data (+0x20) giving its model key (+0x60) and size factor (+0x1CC, Modmee plugin.cpp
/// `frame_of`, KLVS and Z-ROX, GPL-3.0-or-later). Every read fails instead of faulting (`crate::mem`); only factors the
/// game can hold (0.8 .. 1.25) are returned, one per model. Any thread.
#[cfg(feature = "testkit")]
pub(crate) fn pool_frames() -> Vec<(u64, f32)> {
    let base = base();
    let mut out: Vec<(u64, f32)> = Vec::new();
    if base == 0 {
        return out;
    }
    let scan = shared_pool_scan(base);
    for &(p, model) in &scan.peds {
        if model == 0 || out.iter().any(|(m, _)| *m == model) {
            continue;
        }
        let Some(arch) = rd(p + 0x20) else { continue };
        let Some(bits) = crate::mem::u32(arch + 0x1CC) else { continue };
        let f = f32::from_bits(bits);
        if cac_core::height::valid(f) && out.len() < 1024 {
            out.push((model, f));
        }
    }
    out
}

/// Every live ped with its model key from the shared 40 ms bulk pool scan (single pass for multi-model callers).
pub(crate) fn live_peds_with_models(base: usize) -> Vec<(usize, u64)> {
    if base == 0 {
        return Vec::new();
    }
    shared_pool_scan(base).peds.clone()
}

/// Every live ped of `model` in the ped pool (CPed*), at most 16 (hair colour: the game's mirror shows a ped of the
/// player's model of its own, owner 12-12). Answers from one pool scan shared by every caller within `POOL_SCAN_TTL_MS`
/// (mesh_patch, hair_colour and body_shape asked for ~14 scans a second, one host read per pool slot each).
pub(crate) fn peds_of_model(base: usize, model: u64) -> Vec<usize> {
    if model == 0 {
        return Vec::new();
    }
    let scan = shared_pool_scan(base);
    scan.peds.iter().filter(|(_, m)| *m == model).map(|(p, _)| *p).take(16).collect()
}

/// Every live ped in the pool, as of one shared scan at most `POOL_SCAN_TTL_MS` old; `None` when the pool header or
/// a slot state could not be read (`mesh_patch` treats an unreadable pool as shared).
pub(crate) fn live_peds_shared(base: usize) -> Option<Vec<usize>> {
    let scan = shared_pool_scan(base);
    scan.complete.then(|| scan.peds.iter().map(|(p, _)| *p).collect())
}

/// How long one scan of the ped pool answers every `peds_of_model` caller (ms).
const POOL_SCAN_TTL_MS: u64 = 40;

/// One scan of the ped pool: every live ped with its model key (0 when the model data could not be read), in slot
/// order; `complete` is false when the header was unusable or a slot state could not be read.
#[derive(Default)]
struct PoolScanData {
    peds: Vec<(usize, u64)>,
    complete: bool,
}

type PoolScan = std::sync::Arc<PoolScanData>;

static POOL_SCAN: std::sync::Mutex<Option<(u64, usize, PoolScan)>> = std::sync::Mutex::new(None);

fn shared_pool_scan(base: usize) -> PoolScan {
    cached_scan(&POOL_SCAN, crate::mem::tick_ms(), base, || scan_ped_pool(base))
}

/// The scan in `cache` when it was made for `key` less than `POOL_SCAN_TTL_MS` before `now`, else a new one from `scan`.
fn cached_scan(
    cache: &std::sync::Mutex<Option<(u64, usize, PoolScan)>>,
    now: u64,
    key: usize,
    scan: impl FnOnce() -> PoolScanData,
) -> PoolScan {
    if let Some((at, k, v)) = cache.lock().ok().and_then(|g| g.clone()) {
        if k == key && now.saturating_sub(at) < POOL_SCAN_TTL_MS {
            return v;
        }
    }
    let fresh = std::sync::Arc::new(scan());
    if let Ok(mut g) = cache.lock() {
        *g = Some((now, key, fresh.clone()));
    }
    fresh
}

/// Every live ped in the pool with its model key, in slot order. The slot states are read in blocks, not one host
/// call per slot; a block that cannot be read is read slot by slot and the scan ends at the first slot that fails
/// (as the one-slot-at-a-time walk did).
fn scan_ped_pool(base: usize) -> PoolScanData {
    let mut out = PoolScanData::default();
    let Some(pool) = rd(base + RVA_PED_POOL) else { return out };
    out.complete = scan_pool_at(pool, &mut out.peds);
    out
}

/// Appends the live peds of the pool at `pool`; false when the header is unusable or a slot state is unreadable.
fn scan_pool_at(pool: usize, out: &mut Vec<(usize, u64)>) -> bool {
    let (Some(storage), Some(stride), Some(cap), Some(slots), Some(mask)) =
        (rd(pool), crate::mem::u32(pool + 8), crate::mem::u32(pool + 12), rd(pool + 0x28), crate::mem::u32(pool + 0x30))
    else {
        return false;
    };
    if !(0x40..=0x4000).contains(&stride) || cap == 0 || cap > 16384 || mask == 0 {
        return false;
    }
    const BLOCK: usize = 256;
    let cap = cap as usize;
    let mut buf = [0u8; BLOCK * 4];
    let mut i0 = 0;
    while i0 < cap {
        let n = BLOCK.min(cap - i0);
        let whole = crate::mem::bytes(slots + i0 * 4, &mut buf[..n * 4]);
        for j in 0..n {
            let st = if whole {
                u32::from_le_bytes([buf[j * 4], buf[j * 4 + 1], buf[j * 4 + 2], buf[j * 4 + 3]])
            } else {
                let Some(st) = crate::mem::u32(slots + (i0 + j) * 4) else { return false };
                st
            };
            if st & mask != mask {
                continue;
            }
            let p = storage + (i0 + j) * stride as usize;
            let model = rd(p + 0x20).and_then(|arch| crate::mem::u64(arch + 0x60)).unwrap_or(0);
            out.push((p, model));
        }
        i0 += n;
    }
    true
}

/// Whether a ped of `model` lives at `ped` right now.
pub(crate) fn ped_there(base: usize, ped: usize, model: u64) -> bool {
    base != 0 && scan_ped_pool(base).peds.contains(&(ped, model))
}

/// Every live ped in the ped pool (CPed*), at most `max`, via the shared 256-slot bulk scan cache. Any thread.
pub(crate) fn pool_peds(base: usize, max: usize) -> Vec<usize> {
    if base == 0 || max == 0 {
        return Vec::new();
    }
    shared_pool_scan(base).peds.iter().map(|&(p, _)| p).take(max).collect()
}

/// The CPed* of a handle: O(1) via `ResolveEntity`, falling back to matching-model live peds from the shared 256-slot bulk pool scan.
pub(crate) fn ped_ptr(base: usize, h: H, model: u64) -> usize {
    if base == 0 {
        return 0;
    }
    if !RESOLVE_FAULTED.load(Acquire) && site_ok(base, &S_RESOLVE_ENTITY) {
        #[repr(C, align(16))]
        struct Aligned([u64; 2]);
        let arg = Aligned([h.0, h.1]);
        let f: extern "win64" fn(*const [u64; 2]) -> usize = unsafe { std::mem::transmute(base + S_RESOLVE_ENTITY.rva) };
        // SAFETY: the title's entity handle resolver (bytes checked) with a 16-aligned handle; guarded.
        match crate::guard::guarded(|| f(&arg.0)) {
            Ok(0) => return 0,
            Ok(p) => {
                return if p >= 0x10000
                    && (model == 0 || rd(p + 0x20).and_then(|a| crate::mem::u64(a + 0x60)) == Some(model))
                {
                    p
                } else {
                    0
                };
            }
            Err(_) => {
                RESOLVE_FAULTED.store(true, Release);
            }
        }
    }
    if !site_ok(base, &S_ENTITY_TO_GUID) {
        return 0;
    }
    let f: extern "win64" fn(usize, *mut [u64; 2], i32) = unsafe { std::mem::transmute(base + S_ENTITY_TO_GUID.rva) };
    let scan = shared_pool_scan(base);
    for &(p, m) in &scan.peds {
        if m != model {
            continue;
        }
        #[repr(align(16))]
        struct A([u64; 2]);
        let mut out = A([0; 2]);
        // SAFETY: the game's entity-to-handle routine (bytes checked), a pool entry and a 16-aligned out buffer; guarded.
        if crate::guard::guarded(|| f(p, &mut out.0, 2)).is_ok() && (out.0[0], out.0[1]) == h {
            return p;
        }
    }
    0
}

/// The player was left hidden for the next tried-on character (Stand): shown again in Off if none comes.
static PLAYER_HELD: AtomicBool = AtomicBool::new(false);

/// A hidden player handed to the next stand-in when one is asked, else shown again now.
fn hand_over_hidden(c: &mut Copy) {
    if crate::target::wanted().hides_player() && WANT.load(Relaxed) {
        PLAYER_HELD.store(true, Relaxed);
        c.hidden = false;
    } else {
        set_hidden(c, false);
        ensure_player_shown(c.player);
    }
}

fn set_hidden(c: &mut Copy, hide: bool) {
    ent_bool(nat::SET_ENTITY_VISIBLE, c.player, !hide);
    if !hide {
        let _ = invoke(nat::RESET_ENTITY_ALPHA, &handle_args(c.player));
    }
    c.hidden = hide;
}

/// A guarded native (target.rs `call`): the person paths use it for every call.
fn gcall(hash: u64, args: &[u64]) -> Option<[u64; crate::vise_link::MAX_RETURNS]> {
    crate::target::call(hash, args)
}

fn npc_note(what: &str, detail: &str) {
    crate::probe_live::emit_ext(&format!("npc_{what}"), &[("detail", detail.to_string())]);
}

fn npc_note_with(what: &str, detail: impl FnOnce() -> String) {
    crate::probe_live::emit_lazy("npc_", what, detail);
}

/// The frame thread's view of the stand-in (takeover): its model, where its base look comes from, its look book key.
fn publish_target(c: &Copy) {
    TARGET_MODEL.store(c.model, Release);
    BASE_SRC.store(c.base_src, Release);
    BASE_PED.store(c.base_ped, Release);
    LOOK_KEY.store(crate::target_logic::look_key(c.kind, c.model), Release);
}

fn clear_target() {
    face_hold_release(None);
    crate::coll_dress::forget_under_npc();
    crate::eye_colour::forget_copy();
    COPY_PED.store(0, Release);
    PARLOR_PED.store(0, Release);
    TARGET_MODEL.store(0, Release);
    BASE_SRC.store(BASE_PLAYER, Release);
    BASE_PED.store(0, Release);
    LOOK_KEY.store(0, Release);
}

/// The menu's line about the target (target::status), at most twice a second.
fn publish_status(c: &mut Copy, now: u64) {
    if now < c.next_status {
        return;
    }
    c.next_status = now + 500;
    let played = player().map_or(0, |me| crate::target::model_of(me));
    let on = c.st == St::On;
    crate::target::publish(crate::target::Status {
        kind: on.then_some(c.kind),
        lead_male: if on && c.kind.uses_copy() { crate::target_logic::male_of_model(c.model) } else { None },
        played_male: crate::target_logic::male_of_model(played),
        npc_model: if c.kind.is_npc() { c.model } else { 0 },
        kept: c.kept,
        playing_other: crate::model_swap::playing_other(),
        busy: matches!(c.st, St::Loading | St::Spawning | St::Setup | St::Releasing),
    });
}

/// Lets go of the stand-in (menu closed, another target, Play as NPC). A person first gets its kept look back (the
/// hovered preview comes off) when it is not about to be deleted.
fn release_begin(c: &mut Copy, now: u64, in_owner: bool, why: &str) {
    c.del_gate = (0, 0);
    clear_target();
    crate::coll_dress::drop_all();
    // the Animations tab: stopped from the stand-in's own script when it runs now, else only dicts released
    crate::anim_play::release(in_owner.then_some(c.h));
    c.settle = None;
    let deleting = crate::target_logic::release_of(c.kind, c.kept) != crate::target_logic::Release::LetGo;
    if c.kind.is_npc() && !deleting && c.ptr != 0 {
        // only when the person does not wear its kept look now (a preview is on): an unchanged person is not redressed
        let worn_now = {
            let r = crate::probe_logic::read_ped(&crate::live::ProcMem, base(), c.ptr);
            r.meta.and_then(|m| crate::probe_logic::read_worn(&crate::live::ProcMem, m).ok()).map(|(w, _)| crate::probe_logic::items_of(&w))
        };
        let same = |a: &[u32], b: &[u32]| {
            let (mut a, mut b) = (a.to_vec(), b.to_vec());
            a.sort_unstable();
            a.dedup();
            b.sort_unstable();
            b.dedup();
            a == b
        };
        let wears_base = c.npc_base.as_ref().zip(worn_now.as_ref()).is_some_and(|((l, _), w)| same(l, w));
        if wears_base {
            npc_note("settle_skipped", "the person wears its kept look already");
        }
        if let Some((look, vars)) = c.npc_base.clone().filter(|(l, _)| !l.is_empty() && !wears_base) {
            let seq = SETTLE_SEQ.fetch_add(1, Relaxed) | 0x8000_0000;
            crate::coll_dress::post_vars(seq, c.ptr, &look, &vars);
            c.settle = Some((seq, now));
            npc_note_with("settling", || format!("seq={seq:#x} pieces={}", look.len()));
        }
    }
    c.st = St::Releasing;
    c.since = now;
    note("closing", why);
}

/// Back to Off after a person was let go or deleted (the player was never hidden for a person).
fn npc_done(c: &mut Copy) {
    *c = Copy { next_status: 0, ..NO_COPY };
}

fn delete_ped(h: H) {
    #[repr(align(16))]
    struct A([u64; 2]);
    let _ = gcall(crate::target::nat::SET_ENTITY_AS_MISSION_ENTITY, &[h.0, h.1, 1, 1]);
    let mut a = A([h.0, h.1]);
    let _ = gcall(nat::DELETE_PED, &[std::ptr::addr_of_mut!(a.0) as u64]);
    if exists(h) {
        let mut a = A([h.0, h.1]);
        let _ = gcall(nat::DELETE_ENTITY, &[std::ptr::addr_of_mut!(a.0) as u64]);
    }
}

/// The partner's ped as `target::resolve_partner` gave it, for the exclusion list (no logging).
pub(crate) fn partner_handle() -> Option<H> {
    gcall(crate::target::nat::GET_PARTNER_PED, &[]).map(|r| (r[0], r[1])).filter(|h| (h.0 | h.1) != 0)
}

/// The confirmed Play as NPC: checked now, then the person is let go (kept if ours) and model_swap takes it.
fn play_begin(c: &mut Copy, now: u64, in_owner: bool) {
    let refuse = |why: &str| {
        crate::target::emit("npc_play_refused", &[("why", crate::probe_logic::clean(why))]);
        crate::target::tell(&format!("Play as NPC: not now ({why})."), false);
    };
    if !crate::model_swap::ENABLED.load(Relaxed) {
        return refuse("model change is off: set model_swap = on in villain-wear-render.txt");
    }
    if !c.kind.is_npc() {
        return refuse("choose Nearest NPC or Create NPC first");
    }
    let Some(me) = player() else { return refuse("no player character") };
    let ex = crate::target_logic::Exclude { player: me, partner: partner_handle(), copy: None, original: crate::model_swap::original() };
    if let Some(why) = crate::target::refuse_play(me, c.h, &ex, c.ours) {
        return refuse(why);
    }
    if c.ours {
        c.kept = true; // the played person must not be deleted under the player
    }
    c.play_after = true;
    crate::target::ask(Kind::Me);
    npc_note_with("play_begin", || format!("ped={:#x}:{:#x} ours={}", c.h.0, c.h.1, c.ours));
    release_begin(c, now, in_owner, "play as npc");
}

fn clean_ped(h: H, ptr: usize) {
    if !exists(h) {
        return;
    }
    let args = [h.0, h.1];
    let zero_f = [h.0, h.1, u64::from(0.0f32.to_bits())];
    let b = base();
    let mut ent_id_called = 0u32;
    if b != 0 && ptr != 0 {
        if let Some(ent_id) = crate::mem::u32(ptr + 0x9c) {
            if ent_id != 0 {
                let clean_dmg: extern "win64" fn(u32) = unsafe { std::mem::transmute(b + 0x0586_ce30) };
                if crate::guard::guarded(|| clean_dmg(ent_id)).is_ok() {
                    ent_id_called = ent_id;
                }
            }
        }
    }
    let _ = invoke(nat::CLEAR_PED_BLOOD_DAMAGE, &args);
    let _ = invoke(nat::CLEAR_PED_ENV_DIRT, &args);
    let _ = invoke(nat::CLEAR_PED_WETNESS, &args);
    let _ = invoke(nat::CLEAR_PED_SWEAT, &args);
    let _ = invoke(nat::SET_OUTFIT_DIRT_LEVEL, &zero_f);
    let _ = invoke(nat::SET_OUTFIT_WETNESS_LEVEL, &zero_f);
    let _ = invoke(nat::SET_PED_HAIR_WETNESS, &zero_f);
    // Whole-body (zone = 17) CPedECS_C36 decal/blood/overlay/wear clears + wetness/sweat setters.
    let _ = invoke(nat::CLEAR_PED_BLOOD_DAMAGE_BY_ZONE, &[h.0, h.1, 17]);
    let _ = invoke(nat::CLEAR_PED_DAMAGE_DECAL_BY_ZONE, &[h.0, h.1, 17, 0x4583_5226]);
    let _ = invoke(nat::CLEAR_PED_OVERLAY_DAMAGE_BY_ZONE, &[h.0, h.1, 17]);
    let _ = invoke(nat::CLEAR_PED_WEAR_DECALS_BY_ZONE, &[h.0, h.1, 17]);
    let _ = invoke(nat::SET_PED_WETNESS_AMOUNT, &zero_f);
    let _ = invoke(nat::SET_PED_SWEAT, &zero_f);
    // Replicate the in-game shower via PERSCHAR natives (guarded).
    let mut pc_hash_called = 0u64;
    if let Some(r) = gcall(nat::GET_PERSCHAR_INDEX_FROM_PED_INDEX, &args) {
        let pc = (r[0], r[1]);
        if (pc.0 | pc.1) != 0 {
            if let Some(hr) = gcall(nat::GET_PERSCHAR_INFO_HASH, &[pc.0, pc.1]) {
                let pc_hash = hr[0] & 0xFFFF_FFFF;
                if pc_hash != 0 {
                    pc_hash_called = pc_hash;
                    let _ = gcall(nat::SET_PERSCHAR_DIRT_INTENSITY, &[pc_hash, 0u64]);
                    for z in [0xA40C_2AD1u64, 0x6B15_10E2, 0x186C_51D3, 0xBA9D_BD81] {
                        let _ = gcall(nat::SET_PERSCHAR_DIRT_ZONE_LEVEL, &[pc_hash, z, 0u64]);
                        let _ = gcall(nat::RESET_SPECIFIC_PERSCHAR_DIRT_ZONE_BY_HASH, &[pc_hash, z]);
                    }
                    let _ = gcall(nat::RESET_PERSCHAR_DIRT, &[pc_hash]);
                }
            }
        }
    }
    note_with("clean_ped", || format!("cleaned handle={:#x}:{:#x} ptr={:#x} ent_id={:#x} pc_hash={:#x}", h.0, h.1, ptr, ent_id_called, pc_hash_called));
}

/// On the game's script thread, through VISE, every script tick.
pub fn tick() {
    let b = base();
    if crate::vise_link::save_loading(b) {
        return;
    }
    if CLEAN_REQUESTED.swap(false, AcqRel) {
        let me = player();
        if let Some(h) = me {
            let me_ptr = if b != 0 {
                let m = invoke(nat::GET_ENTITY_MODEL, &handle_args(h)).map_or(0, |r| r[0]);
                if m != 0 { ped_ptr(b, h, m) } else { 0 }
            } else {
                0
            };
            clean_ped(h, me_ptr);
        }
        if let Ok(c) = STATE.try_lock() {
            for (h, ptr) in [(c.h, c.ptr), (c.parlor.h, c.parlor.ptr)] {
                if Some(h) != me && exists(h) {
                    clean_ped(h, ptr);
                }
            }
        }
    }
    if !ENABLED.load(Relaxed) {
        return;
    }
    let want = WANT.load(Relaxed) && !crate::model_swap::BUSY.load(Relaxed);
    let prev = PREV_WANT.swap(want, Relaxed);
    let just_opened = want && !prev;
    if just_opened {
        // Cancel any Take Cover sprint triggered by pressing RB right before D-pad Left on gamepad open.
        if let Some(me) = player() {
            if !crate::vehicle_gate_logic::should_close(crate::vehicle_gate::effective()) {
                let _ = invoke(nat::CLEAR_PED_TASKS_IMMEDIATELY, &[me.0, me.1, 0, 0]);
            }
        }
    }
    let Ok(mut c) = STATE.try_lock() else { return };
    let now = now_ms();
    let base = base();
    if base == 0 {
        return; // the game's image is not found yet
    }
    let size = image_size(base);
    let cur = FRAME_CUR.with(|f| f.get()).or_else(|| current_program(base, size));
    mandy_release_if_unused(&c, cur.map(|(p, _)| p), now);
    let in_owner = c.owner != 0 && cur.is_some_and(|(p, _)| p == c.owner);
    if in_owner {
        c.owner_seen = now;
        OWNER_SEEN_MS.store(now, Relaxed);
    }
    publish_status(&mut c, now);
    match c.st {
        St::Off => {
            if PLAYER_HELD.load(Relaxed) && !(want && matches!(crate::target::wanted(), Kind::Stand(_))) && (in_owner || c.owner == 0) {
                PLAYER_HELD.store(false, Relaxed);
                if let Some(me) = player() {
                    ent_bool(nat::SET_ENTITY_VISIBLE, me, true);
                    let _ = invoke(nat::RESET_ENTITY_ALPHA, &handle_args(me));
                }
                ensure_player_shown((0, 0));
            }
            if !want {
                if c.model != 0 {
                    let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[c.model]);
                    c.model = 0;
                    c.since = 0;
                }
                if let Ok(mut w) = WAIT_NOTED.lock() {
                    w.clear();
                }
                return;
            }
            // not while the game is still loading (run 13: a copy asked for the loading screen's model was owned by a
            // script that never ticked again, and every later open found it stuck): only once the played character is
            // known (scene watcher)
            if crate::probe_logic::PLAYER_BODY.load(Relaxed) == 0 {
                waiting("the played character is not known yet (loading)");
                return;
            }
            let Some(me) = player() else {
                waiting(if invoke(nat::PLAYER_PED_ID, &[]).is_none() { "VISE refused PLAYER_PED_ID" } else { "no player ped" });
                return;
            };
            let kind = crate::target::wanted();
            if kind != Kind::Partner && c.model != 0 {
                let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[c.model]);
                c.model = 0;
                c.since = 0;
            }
            match kind {
                Kind::Me | Kind::Partner => {
                    let player_model = invoke(nat::GET_ENTITY_MODEL, &handle_args(me)).map_or(0, |r| r[0]);
                    // the other lead (owner 12-11): a copy of THEIR model stands in the player's place, dressed to their
                    // own outfit (read from their real ped), their variants from that ped
                    let (model, source, base_src, base_ped) = if kind == Kind::Partner {
                        match crate::target::resolve_partner(me) {
                            Err(why) => {
                                if c.model != 0 {
                                    let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[c.model]);
                                    *c = NO_COPY;
                                }
                                return crate::target::refuse(kind, why);
                            }
                            Ok(pt) => {
                                // the other lead's model is streamed for their parked ped as a rule; asked anyway (bounded)
                                let loaded = gcall(crate::target::nat::HAS_MODEL_LOADED, &[pt.model]).is_some_and(|r| r[0] & 0xFF != 0);
                                if !loaded {
                                    if c.model != pt.model || c.since == 0 {
                                        if c.model != 0 && c.model != pt.model {
                                            let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[c.model]);
                                        }
                                        c.model = pt.model;
                                        c.since = now.max(1);
                                    }
                                    if now.saturating_sub(c.since) > MODEL_LOAD_MS {
                                        let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[pt.model]);
                                        *c = NO_COPY;
                                        return crate::target::refuse(kind, "the other lead's model did not load");
                                    }
                                    let _ = gcall(crate::target::nat::REQUEST_MODEL, &[pt.model, 0]);
                                    waiting("the other lead's model is loading");
                                    return;
                                }
                                let pp = ped_ptr(base, pt.ped, pt.model);
                                if pp == 0 {
                                    if c.model != 0 {
                                        let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[c.model]);
                                        *c = NO_COPY;
                                    }
                                    return crate::target::refuse(kind, "the other lead's character is not loaded");
                                }
                                crate::target::emit("swap_lead_partner", &[("ped", format!("{:#x}:{:#x}", pt.ped.0, pt.ped.1)), ("cped", format!("{pp:#x}")), ("lead", crate::target_logic::lead_name(pt.male).into())]);
                                (pt.model, pt.ped, BASE_PED_PTR, pp)
                            }
                        }
                    } else {
                        (player_model, me, BASE_PLAYER, 0)
                    };
                    let pos = invoke(nat::GET_ENTITY_COORDS, &[me.0, me.1, 1]);
                    let heading = invoke(nat::GET_ENTITY_HEADING, &handle_args(me)).map_or(0, |r| r[0] as u32);
                    let (Some(pos), true) = (pos, model != 0) else {
                        waiting("no model or position for the player");
                        return;
                    };
                    // the game sets a new ped down a metre above the place asked for (Modmee creator.inc, log 12-09: asked
                    // 2.9, stood at 3.9; owner 12-10: indoors the copy stood in the ceiling): asked a metre lower
                    let z = f32::from_bits(pos[1] as u32) - 1.0;
                    let zw = (pos[1] & !0xFFFF_FFFF) | u64::from(z.to_bits());
                    match spawn_begin(model, [pos[0], zw], heading) {
                        Ok(None) => {} // no script with a ped task on this thread yet: wait for one
                        Ok(Some(sp)) => {
                            *c = Copy { st: St::Spawning, since: now, sp, owner: sp.owner, h: (0, 0), player: me, model, kind, source, base_src, base_ped, ..NO_COPY };
                            note_with("asked", || format!("model={model:#x} program={:#x} tls_slot={} target={}", sp.owner, sp.slot, kind.tag()));
                        }
                        Err(e) => {
                            note("spawn_failed", &e);
                            if kind == Kind::Partner {
                                if c.model != 0 {
                                    let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[c.model]);
                                }
                                *c = NO_COPY;
                                return crate::target::refuse(kind, &e);
                            }
                            c.st = St::Failed;
                        }
                    }
                }
                Kind::Create(key) | Kind::Stand(key) => {
                    // a person of the chosen model, in front of the player (owner 12-11, behind the menu's confirm), or
                    // in the player's place (Stand: a character tried on, the player untouched until Wear)
                    match gcall(crate::target::nat::IS_MODEL_A_PED, &[key]) {
                        Some(r) if r[0] & 0xFF != 0 => {}
                        Some(_) => return crate::target::refuse(kind, "not a character model in this game build"),
                        None => return crate::target::refuse(kind, "IS_MODEL_A_PED refused"),
                    }
                    let _ = gcall(crate::target::nat::REQUEST_MODEL, &[key, 0]);
                    *c = Copy { st: St::Loading, since: now, player: me, model: key, kind, ours: true, base_src: BASE_OWN, ..NO_COPY };
                    npc_note_with("loading", || format!("model={key:#x}"));
                }
                Kind::Nearest => {
                    let Some((prog, _)) = cur else {
                        waiting("no script program on this thread (TLS scan found none)");
                        return;
                    };
                    let ex = crate::target_logic::Exclude { player: me, partner: partner_handle(), copy: None, original: crate::model_swap::original() };
                    match crate::target::nearest(me, &ex, &[]) {
                        Err(e) => crate::target::refuse(kind, &e),
                        Ok((h, model)) => {
                            *c = Copy { st: St::Setup, since: now, owner: prog, h, player: me, model, kind, source: h, base_src: BASE_OWN, ..NO_COPY };
                            npc_note_with("adopted", || format!("ped={:#x}:{:#x} model={model:#x} program={prog:#x}", h.0, h.1));
                        }
                    }
                }
            }
        }
        St::Loading => {
            let kind = c.kind;
            let Some(key) = kind.made_model() else {
                c.st = St::Off;
                return;
            };
            if !want || crate::target::wanted() != c.kind {
                let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[key]);
                npc_note("load_dropped", "the menu closed or another target was asked");
                return npc_done(&mut c);
            }
            let loaded = gcall(crate::target::nat::HAS_MODEL_LOADED, &[key]).is_some_and(|r| r[0] & 0xFF != 0);
            if !loaded && now.saturating_sub(c.since) < MODEL_LOAD_MS {
                let _ = gcall(crate::target::nat::REQUEST_MODEL, &[key, 0]);
                return;
            }
            let Some(me) = player() else { return };
            // Stand: in the player's own place, a metre lower as for the copy (the game sets a new ped down a metre above)
            let place = if let Kind::Stand(_) = kind {
                invoke(nat::GET_ENTITY_COORDS, &[me.0, me.1, 1]).map(|p| {
                    let z = f32::from_bits(p[1] as u32) - 1.0;
                    let heading = invoke(nat::GET_ENTITY_HEADING, &handle_args(me)).map_or(0, |r| r[0] as u32);
                    ([p[0], (p[1] & !0xFFFF_FFFF) | u64::from(z.to_bits())], heading)
                })
            } else {
                crate::target::spawn_spot(me)
            };
            let Some((spot, heading)) = place else {
                let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[key]);
                npc_done(&mut c);
                return crate::target::refuse(kind, "the spot in front of you is unknown");
            };
            match spawn_begin(key, spot, heading) {
                Ok(None) if now.saturating_sub(c.since) < MODEL_LOAD_MS + NO_SCRIPT_MS => {}
                Ok(None) => {
                    let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[key]);
                    npc_done(&mut c);
                    crate::target::refuse(Kind::Create(key), "no game script could make the person here");
                }
                Ok(Some(sp)) => {
                    c.sp = sp;
                    c.owner = sp.owner;
                    c.st = St::Spawning;
                    c.since = now;
                    npc_note_with("spawning", || format!("model={key:#x} loaded={loaded} program={:#x}", sp.owner));
                }
                Err(e) => {
                    let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[key]);
                    npc_done(&mut c);
                    crate::target::refuse(Kind::Create(key), &e);
                }
            }
        }
        St::Spawning => match spawn_poll(&c.sp, now) {
            Polled::Wait => {}
            Polled::Done(h) => {
                c.h = h;
                if c.kind.is_npc() {
                    c.source = h;
                    let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[c.model]);
                    npc_note_with("created", || format!("after {} ms, handle {:#x}:{:#x}", now - c.since, h.0, h.1));
                } else {
                    note_with("in", || format!("after {} ms, handle {:#x}:{:#x}", now - c.since, h.0, h.1));
                }
                c.st = St::Setup;
                c.since = now;
            }
            Polled::Failed(e) => {
                if c.kind.is_npc() {
                    let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[c.model]);
                    let k = c.kind;
                    npc_note("spawn_refused", &e);
                    npc_done(&mut c);
                    return crate::target::refuse(k, &format!("the game did not make the person ({e})"));
                }
                note("spawn_refused", &e);
                if c.kind == Kind::Partner {
                    let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[c.model]);
                    let k = c.kind;
                    *c = NO_COPY;
                    return crate::target::refuse(k, &e);
                }
                c.st = St::Failed;
            }
        },
        St::Setup => {
            if !in_owner {
                // its script no longer runs (run 13): give it up after 8 s so the next open asks again
                if now.saturating_sub(c.since) > 8_000 {
                    note("owner_gone", "the copy's script did not tick for 8 s; given up (the next open asks again)");
                    // owner 12-12 (r18j, r18k): the first open after launch lost its copy this way and the whole menu
                    // session stayed dead (no worn list, no tattoo strip, Edit Jason did nothing). Ask a new copy from
                    // the script that runs now, at most OWNER_RETRIES times a session; the lost one was never shown
                    // (shown only once dressed) and stays where it was made.
                    if !c.kind.is_npc() && !c.hidden && OWNER_RETRY.fetch_add(1, Relaxed) < OWNER_RETRIES {
                        note_with("owner_retry", || format!("asking a new copy (lost handle {:#x}:{:#x})", c.h.0, c.h.1));
                        *c = NO_COPY;
                        return;
                    }
                    if c.kind.is_npc() {
                        let k = c.kind;
                        npc_note("abandoned", "its script stopped before setup; left in the world");
                        npc_done(&mut c);
                        return crate::target::refuse(k, "the game script holding the person stopped");
                    }
                    c.st = St::Failed;
                }
                return;
            }
            if !exists(c.h) {
                note("gone", "the copy disappeared before setup");
                if c.kind.is_npc() {
                    let k = c.kind;
                    npc_done(&mut c);
                    return crate::target::refuse(k, "the person disappeared");
                }
                c.st = St::Failed;
                return;
            }
            // Kerosene wearlook.cpp:423-433: a new ped is dressed and read only once the game has built it (bounded 2 s
            // from when it arrived; c.since is set when the spawn finished).
            if !crate::target_logic::render_gate(ready_to_render(c.h), c.since, now) {
                return;
            }
            if crate::target_logic::setup_stale(want, c.kind, crate::target::wanted()) {
                match c.kind {
                    Kind::Create(_) | Kind::Stand(_) => {
                        delete_ped(c.h);
                        npc_note("setup_dropped", "menu closed or target changed before setup");
                        npc_done(&mut c);
                    }
                    Kind::Me | Kind::Partner => {
                        #[repr(align(16))]
                        struct A([u64; 2]);
                        let mut a = A([c.h.0, c.h.1]);
                        let _ = invoke(nat::DELETE_PED, &[std::ptr::addr_of_mut!(a.0) as u64]);
                        if c.kind == Kind::Partner && c.model != 0 {
                            let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[c.model]);
                        }
                        note("setup_dropped", "menu closed or target changed before setup");
                        *c = NO_COPY;
                    }
                    Kind::Nearest => {
                        npc_note("setup_dropped", "menu closed or target changed before setup");
                        npc_done(&mut c);
                    }
                }
                return;
            }
            let h = c.h;
            if let Kind::Stand(key) = c.kind {
                let _ = gcall(crate::target::nat::SET_ENTITY_AS_MISSION_ENTITY, &[h.0, h.1, 1, 1]);
                // a person of the street falls over when bumped (owner 12-16 video: stand-ins lying on the ground)
                let _ = gcall(SET_PED_CAN_RAGDOLL, &[h.0, h.1, 0]);
                // could a lead wear this person's look the Protagonist Swap way (owner 12-16: through cutscenes)
                let seen = crate::guard::guarded(|| crate::pswap::wears::looks_of(key));
                npc_note("pswap_looks", &match seen {
                    Ok(Some((n, filed, looks))) => format!("model={key:#018x} number={n} filed={filed:#010x} looks={looks}"),
                    Ok(None) => format!("model={key:#018x} not found"),
                    Err(f) => format!("model={key:#018x} fault={:#010x}", f.code),
                });
            }
            match c.kind {
                Kind::Me | Kind::Partner | Kind::Stand(_) => {
                    ent_bool(nat::FREEZE_ENTITY_POSITION, h, true);
                    ent_bool(nat::SET_ENTITY_INVINCIBLE, h, true);
                    let _ = invoke(nat::SET_ENTITY_COMPLETELY_DISABLE_COLLISION, &[h.0, h.1, 0, 1]);
                    calm(h, c.player);
                    holster(h, c.player, now, true);
                    // owner 12-12: the copy should stand still in the menu (and for the card photos), not fidget
                    let _ = invoke(nat::TASK_STAND_STILL, &[h.0, h.1, u64::MAX]);
                    for n in [nat::SET_PED_CAN_PLAY_AMBIENT_ANIMS, nat::SET_PED_CAN_PLAY_AMBIENT_BASE_ANIMS, nat::SET_PED_CAN_PLAY_GESTURE_ANIMS] {
                        let _ = invoke(n, &[h.0, h.1, 0]);
                    }
                }
                Kind::Create(_) => {
                    // stands still where it was made, cannot be hurt, does not stream out, does not run off
                    let _ = gcall(nat::FREEZE_ENTITY_POSITION, &[h.0, h.1, 1]);
                    let _ = gcall(nat::SET_ENTITY_INVINCIBLE, &[h.0, h.1, 1]);
                    let _ = gcall(crate::target::nat::SET_ENTITY_AS_MISSION_ENTITY, &[h.0, h.1, 1, 1]);
                    let _ = gcall(crate::target::nat::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, &[h.0, h.1, 1]);
                }
                Kind::Nearest => {
                    // a person of the world: held still while dressed, given back as it was (never deleted)
                    let _ = gcall(nat::FREEZE_ENTITY_POSITION, &[h.0, h.1, 1]);
                    let _ = gcall(crate::target::nat::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, &[h.0, h.1, 1]);
                }
            }
            let p = ped_ptr(base, c.h, c.model);
            note_with("standing", || format!("ped={p:#x} target={}", c.kind.tag()));
            if p == 0 {
                // without its CPed* nothing can dress it: take it away again (a person is let go or deleted as usual)
                if c.kind.is_npc() {
                    crate::target::tell("This person cannot be dressed (not found in the game's memory).", false);
                    crate::target::ask(Kind::Me);
                }
                c.st = St::Releasing;
                c.since = now;
                return;
            }
            c.ptr = p;
            publish_target(&c);
            COPY_PED.store(p, Release);
            // shown once dressed (coll_dress), not in the model's default clothes; a person of the world is seen already
            c.shown = c.kind == Kind::Nearest;
            c.since = now;
            c.st = St::On;
            if let Kind::Stand(_) = c.kind {
                crate::target::tell("Trying on this character. Wear makes you them.", true);
            } else if c.kind.is_npc() {
                crate::target::tell(if c.kind == Kind::Nearest { "Dressing the nearest person." } else { "Dressing the new person. Keep NPC keeps them after the menu closes." }, true);
            } else if c.kind == Kind::Partner {
                crate::target::tell("Editing the other lead. Wear dresses them at once.", true);
            }
        }
        St::On => {
            let asked = crate::target::wanted();
            if UNLOADING.load(Relaxed) {
                return release_begin(&mut c, now, in_owner, "dll unload");
            }
            // Wear on a character tried on (it may close the menu in the same frame): the player becomes it
            if matches!(c.kind, Kind::Stand(_)) && crate::target::take_play() {
                return play_begin(&mut c, now, in_owner);
            }
            if !want || asked != c.kind {
                return release_begin(&mut c, now, in_owner, if want { "another target was asked" } else { "menu closed: the takeover lets go" });
            }
            if in_owner {
                LAST_OWNER_MS.store(now, Relaxed);
                if !exists(c.h) {
                    clear_target();
                    crate::coll_dress::drop_all();
                    parlor_delete(&mut c);
                    note("gone", "the copy disappeared");
                    crate::anim_play::release(None);
                    if c.kind.is_npc() {
                        let k = c.kind;
                        npc_done(&mut c);
                        return crate::target::refuse(k, "the person disappeared");
                    }
                    c.h = (0, 0);
                    c.ptr = 0;
                    c.st = St::Showing;
                    c.since = now;
                    return;
                }
                // a lead's copy never holds a weapon drawn (checked about once a second)
                if crate::target_logic::copy_is_made_unarmed(c.kind) {
                    holster(c.h, c.player, now, false);
                }
                // the photo session (photo_spot.rs) moves the copy beside the player at the photo spot and back; the
                // section camera follows it (it frames `target()`). UNVERIFIED: that a frozen ped takes SET_ENTITY_COORDS.
                #[cfg(feature = "testkit")]
                {
                    if let Some((seq, p)) = crate::photo_spot::COPY_MOVE.try_lock().ok().and_then(|mut m| m.take()) {
                        let xy = u64::from(p.pos[0].to_bits()) | (u64::from(p.pos[1].to_bits()) << 32);
                        let h = c.h;
                        let moved = matches!(crate::guard::guarded(|| {
                            invoke(nat::SET_ENTITY_COORDS, &[h.0, h.1, xy, u64::from(p.pos[2].to_bits()), 0, 0, 0, 0, u64::from((-1.0f32).to_bits())]).is_some()
                                && invoke(nat::SET_ENTITY_HEADING, &[h.0, h.1, u64::from(p.heading.to_bits())]).is_some()
                        }), Ok(true));
                        if moved {
                            crate::photo_spot::COPY_MOVED.store(seq, Release);
                            // the parlor copy goes along (the tattoo block may be shot there)
                            if c.parlor.st == PSt::Ready && exists(c.parlor.h) {
                                let ok = parlor_place(&c);
                                parlor_note_with("moved", || format!("with the copy for the photo session: {}", if ok { "ok" } else { "FAILED" }));
                            }
                        }
                        note_with("moved", || format!("to ({:.2},{:.2},{:.2}) heading {:.3} for the photo session: {}", p.pos[0], p.pos[1], p.pos[2], p.heading, if moved { "ok" } else { "FAILED" }));
                    }
                }
                // the dressing script serves the stand-in the takeover dresses: the Mandy parlor copy while in use (her own
                // variants), else the copy
                if parlor_in_use(&c) {
                    crate::coll_dress::tick(c.parlor.h, c.parlor.h, c.parlor.ptr, now);
                } else {
                    crate::coll_dress::tick(c.h, c.source, COPY_PED.load(Acquire), now);
                }
                if c.kind.is_npc() {
                    // the person's kept look (the takeover's base for this stand-in): put back before it is let go
                    if let Some(b) = crate::player_wear::published_base_for(c.ptr) {
                        if c.npc_base.as_ref().is_none_or(|(l, v)| *l != b.0 || *v != b.1) {
                            c.npc_base = Some(b);
                        }
                    }
                    if crate::target::take_keep() {
                        if c.ours {
                            if !c.kept {
                                c.kept = true;
                                npc_note_with("kept", || format!("ped={:#x}:{:#x} stays in the world", c.h.0, c.h.1));
                            }
                            crate::target::tell("Kept: this person stays in the world after the menu closes.", true);
                        } else {
                            crate::target::tell("People of the world always stay; Keep NPC is for a person you created.", false);
                        }
                    }
                    if crate::target::take_play() {
                        return play_begin(&mut c, now, in_owner);
                    }
                } else {
                    if crate::target::take_keep() {
                        crate::target::tell("Keep NPC is for a person you created.", false);
                    }
                    if crate::target::take_play() {
                        crate::target::tell("Play as NPC: choose Nearest NPC or Create NPC first.", false);
                    }
                }
                if !c.shown {
                    let dressed = crate::coll_dress::dressed_or_off();
                    if !dressed && now.saturating_sub(c.since) < SHOW_BY_MS {
                        return;
                    }
                    ent_bool(nat::SET_ENTITY_VISIBLE, c.h, true);
                    if c.kind.hides_player() {
                        set_hidden(&mut c, true);
                        PLAYER_HELD.store(false, Relaxed);
                    }
                    c.shown = true;
                    note_with("dressed_shown", || format!("after {} ms, {}", now.saturating_sub(c.since), if dressed { "dressed" } else { "not dressed yet (bound reached)" }));
                    return;
                }
                if c.kind.hides_player() {
                    // Kerosene hide() is called once: the player is hidden when the copy is shown, and again only when a
                    // character change made a new player person (owner 12-16: Random character showed the new character
                    // beside the copy) or the game shows the hidden one again (read back, never re-written blindly).
                    let me = player().filter(|p| (p.0 | p.1) != 0 && *p != c.player);
                    let visible = if me.is_none() { gcall(IS_ENTITY_VISIBLE, &handle_args(c.player)).map(|r| r[0] & 1 == 1) } else { None };
                    if crate::target_logic::hide_again(me.is_some(), visible) {
                        if let Some(me) = me {
                            note_with("player_changed", || format!("{:#x}:{:#x} -> {:#x}:{:#x}", c.player.0, c.player.1, me.0, me.1));
                            c.player = me;
                        } else {
                            note("player_reshown", "the game showed the hidden player again");
                        }
                        set_hidden(&mut c, true); // from the same script
                    }
                }
                // the Mandy parlor copy beside a Lucia copy (made, shown while dressed, hidden again)
                if c.kind.uses_copy() {
                    parlor_tick(&mut c, now, base);
                }
                let active = if c.parlor.shown && exists(c.parlor.h) { c.parlor.h } else { c.h };
                face_hold(active);
                // the Animations tab and held capture poses play on the visible stand-in (including parlor Mandy), never the player
                crate::anim_play::tick(active, now);
            } else {
                let last = LAST_OWNER_MS.load(Relaxed);
                if last != 0 && now.saturating_sub(last) > 3_000 {
                    clear_target();
                    crate::coll_dress::drop_all();
                    crate::anim_play::release(None);
                    note("save_reload_reset", "copy owner script gone >3s (save reload); respawning copy");
                    *c = NO_COPY;
                    LAST_OWNER_MS.store(0, Relaxed);
                }
            }
        }
        St::Releasing => {
            let held_h = if c.parlor.shown && exists(c.parlor.h) {
                Some(c.parlor.h)
            } else {
                exists(c.h).then_some(c.h)
            };
            face_hold_release(held_h);
            // a person's kept look goes back on first (bounded)
            if let Some((seq, since)) = c.settle {
                if in_owner {
                    crate::coll_dress::tick(c.h, c.source, c.ptr, now);
                }
                let a = crate::coll_dress::poll(seq);
                if a == crate::probe_logic::DressAnswer::Pending && now.saturating_sub(since) < SETTLE_MS && exists(c.h) {
                    return;
                }
                npc_note_with("settled", || format!("{a:?}").replace(' ', "_"));
                crate::coll_dress::drop_all();
                c.settle = None;
            }
            if now.saturating_sub(c.since) < RELEASE_WAIT_MS {
                return;
            }
            if in_owner && c.parlor.shown {
                parlor_hide(&mut c);
            }
            if !in_owner {
                if now.saturating_sub(c.since) > 8_000 {
                    clear_target();
                    crate::coll_dress::drop_all();
                    crate::anim_play::release(None);
                    note("release_abandoned", "copy owner script gone >8s during release; reset to idle");
                    *c = NO_COPY;
                    LAST_OWNER_MS.store(0, Relaxed);
                    return;
                }
                if now.saturating_sub(c.since) > OWNER_WAIT_LOG_MS && !c.owner_wait_logged {
                    c.owner_wait_logged = true;
                    note("waiting_owner", "the copy's script has not run for 5 s: delete and show wait for it");
                }
                return;
            }
            use crate::target_logic::Release as R;
            // a copy is parked only at 0.80 at least, read back (the next open dresses it before the size guard watches
            // it); one that cannot be put back is deleted instead, decided once (a delete under way stays one)
            let park = c.del_gate.0 == 0
                && matches!(crate::target_logic::release_of(c.kind, c.kept), R::DeleteCopy)
                && crate::target_logic::park_on_close(c.kind, KEEP_ALIVE.load(Relaxed), UNLOADING.load(Relaxed))
                && exists(c.h)
                && crate::body_shape::floor_now(c.ptr).is_ok();
            // Kerosene wearlook.cpp:444-448: a ped is deleted only once its build has landed (ready to render, polled up
            // to 2 s) and 100 ms after: one deleted while the game still builds its look can take the game down. The
            // wait is this state staying put, never a blocking sleep.
            let will_delete = match crate::target_logic::release_of(c.kind, c.kept) {
                R::DeleteCopy => !park,
                R::Delete => crate::target_logic::may_delete(c.ours, c.kept, c.h, player()),
                R::LetGo => false,
            } && (exists(c.h) || exists(c.parlor.h));
            if will_delete {
                if c.del_gate.0 == 0 {
                    c.del_gate.0 = now.max(1);
                }
                let ready = [c.h, c.parlor.h].into_iter().filter(|h| exists(*h)).all(ready_to_render);
                let since = c.del_gate.0;
                if !crate::target_logic::delete_gate(since, &mut c.del_gate.1, ready, now) {
                    return;
                }
            }
            c.del_gate = (0, 0);
            match crate::target_logic::release_of(c.kind, c.kept) {
                R::DeleteCopy if park => {
                    // kept for the next open (owner 12-11): unseen, still frozen, invincible and without collision
                    ent_bool(nat::SET_ENTITY_VISIBLE, c.h, false);
                    parlor_hide(&mut c); // the parlor copy is parked with it (unseen, frozen, no collision)
                    // owner 12-12: "Fighting invisible NPC when I come out of wear": an unseen ped beside the player is
                    // still a melee target. Parked 200 m under where it stood (reuse puts it back by the player).
                    for h in [c.h, c.parlor.h].into_iter().filter(|h| (h.0 | h.1) != 0 && exists(*h)) {
                        if let Some(p) = invoke(nat::GET_ENTITY_COORDS, &[h.0, h.1, 1]) {
                            let z = f32::from_bits(p[1] as u32) - 200.0;
                            let _ = invoke(nat::SET_ENTITY_COORDS, &[h.0, h.1, p[0], u64::from(z.to_bits()), 0, 0, 0, 0, u64::from((-1.0f32).to_bits())]);
                        }
                    }
                    note_with("parked", || format!("ped={:#x} model={:#x} target={} parlor={:#x}", c.ptr, c.model, c.kind.tag(), c.parlor.ptr));
                    PARKED_COPY_PED.store(c.ptr, Release);
                    PARKED_PARLOR_PED.store(c.parlor.ptr, Release);
                    c.park = true;
                    c.st = St::Showing;
                    c.since = now;
                }
                R::DeleteCopy => {
                    parlor_delete(&mut c);
                    if exists(c.h) {
                        #[repr(align(16))]
                        struct A([u64; 2]);
                        let mut a = A([c.h.0, c.h.1]);
                        let _ = invoke(nat::DELETE_PED, &[std::ptr::addr_of_mut!(a.0) as u64]);
                    }
                    note("deleted", "");
                    crate::size_guard::forget(c.ptr);
                    c.h = (0, 0);
                    c.ptr = 0;
                    c.st = St::Showing;
                    c.since = now;
                }
                R::Delete => {
                    // only a person this menu created and the owner did not keep; never the played ped
                    if crate::target_logic::may_delete(c.ours, c.kept, c.h, player()) && exists(c.h) {
                        delete_ped(c.h);
                        npc_note_with("deleted", || format!("ped={:#x}:{:#x} gone={}", c.h.0, c.h.1, !exists(c.h)));
                    } else {
                        npc_note_with("not_deleted", || format!("ped={:#x}:{:#x} ours={} kept={}", c.h.0, c.h.1, c.ours, c.kept));
                    }
                    if c.hidden {
                        hand_over_hidden(&mut c);
                    }
                    if matches!(c.kind, Kind::Stand(_)) && !WANT.load(Relaxed) {
                        // closed without Wear: the player stays who they were, and the menu opens on them next time
                        crate::target::ask(Kind::Me);
                    }
                    npc_done(&mut c);
                }
                R::LetGo => {
                    let h = c.h;
                    if exists(h) {
                        let _ = gcall(nat::FREEZE_ENTITY_POSITION, &[h.0, h.1, 0]);
                        let _ = gcall(crate::target::nat::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, &[h.0, h.1, 0]);
                        if c.ours {
                            // kept: an ordinary person from now on (still a mission entity, so it does not stream out)
                            let _ = gcall(nat::SET_ENTITY_INVINCIBLE, &[h.0, h.1, 0]);
                            ent_bool(nat::SET_ENTITY_VISIBLE, h, true);
                        }
                    }
                    npc_note_with("let_go", || format!("ped={:#x}:{:#x} ours={} kept={} play={}", h.0, h.1, c.ours, c.kept, c.play_after));
                    if c.hidden {
                        // the player taken over hides itself (model_swap); this script's hide is taken back
                        set_hidden(&mut c, false);
                    }
                    if c.play_after && exists(h) {
                        crate::model_swap::ask(crate::model_swap::Ask::BecomePed { ped: h, owner: c.owner, ours: c.ours });
                        crate::target::tell("Switching to this person...", true);
                    }
                    npc_done(&mut c);
                }
            }
        }
        St::Showing => {
            if want && c.hidden && matches!(crate::target::wanted(), Kind::Stand(_)) {
                // a character tried on next: the player stays hidden until it stands in their place (no flash of them)
                PLAYER_HELD.store(true, Relaxed);
                c.hidden = false;
            }
            if want && !c.hidden {
                if PLAYER_HELD.load(Relaxed) {
                    if c.park {
                        c.park = false;
                        c.st = St::Parked;
                    } else {
                        *c = NO_COPY;
                    }
                    return;
                }
                ensure_player_shown(c.player);
                if c.park {
                    // opened again within the show time: the parked copy is taken up at once
                    c.park = false;
                    c.st = St::Parked;
                } else {
                    // switching to another target while the menu is open: don't sleep SHOW_FOR_MS
                    *c = NO_COPY;
                }
                return;
            }
            if !crate::target_logic::showing_should_unhide(
                crate::model_swap::playing_other(),
                crate::model_swap::BUSY.load(Relaxed),
            ) {
                c.hidden = false;
                if c.park {
                    c.park = false;
                    c.st = St::Parked;
                    c.since = now;
                    c.hide_at = 0;
                    return;
                }
                *c = NO_COPY;
                return;
            }
            if c.hidden || now.saturating_sub(c.since) < SHOW_FOR_MS {
                if in_owner || c.owner == 0 {
                    set_hidden(&mut c, false);
                }
                // owner 12-12: "invisible upon exit, but reappeared after a couple seconds": seen at once, not after
                // SHOW_FOR_MS (a hide the copy's script cannot take back is taken back from the list)
                ensure_player_shown(c.player);
                return;
            }
            note("shown", "player shown again");
            ensure_player_shown(c.player);
            if c.park {
                c.park = false;
                c.st = St::Parked;
                c.since = now;
                c.hide_at = 0;
                return;
            }
            *c = NO_COPY;
        }
        St::Parked => parked(&mut c, now, base, want, in_owner),
        St::Failed => {
            clear_target();
            if c.hidden && in_owner {
                set_hidden(&mut c, false);
            }
            if !want && !c.hidden {
                *c = NO_COPY;
            }
        }
    }
}

// ------------------------------------------------------------------ the Mandy parlor copy (owner 12-11, option A)

fn parlor_note(what: &str, detail: &str) {
    crate::probe_live::emit_ext(&format!("parlor_{what}"), &[("detail", detail.to_string())]);
}

fn parlor_note_with(what: &str, detail: impl FnOnce() -> String) {
    crate::probe_live::emit_lazy("parlor_", what, detail);
}

/// A model's size factor (model data +0x1CC; core `height`), read only.
fn size_factor(ped: usize) -> Option<f32> {
    let arch = rd(ped + 0x20)?;
    let f = f32::from_bits(crate::mem::u32(arch + 0x1CC)?);
    cac_core::height::valid(f).then_some(f)
}

/// The parlor copy belongs beside this copy: Mandy wanted (`parlor_model = mandy`, not failed), the copy is Lucia and
/// the card capture still has tattoo cards to take (owner 12-11 run 37: Mandy only for tattoo card captures; live
/// browsing never makes her). A parlor copy already made stays parked with the lead copy (unseen) until it goes.
fn parlor_wanted(c: &Copy) -> bool {
    crate::parlor_logic::spawn_wanted(
        crate::parlor::MANDY.load(Relaxed),
        crate::parlor::FAILED.load(Relaxed),
        c.kind.uses_copy() && c.model == crate::target_logic::LUCIA_MODEL,
        crate::parlor::CAPTURE_WANTS.load(Relaxed),
    )
}

/// The takeover dresses the parlor copy now.
fn parlor_in_use(c: &Copy) -> bool {
    c.parlor.st == PSt::Ready && c.parlor.ptr != 0 && crate::parlor::IN_USE.load(Acquire) && PARLOR_PED.load(Acquire) == c.parlor.ptr
}

fn parlor_give_up(c: &mut Copy, why: &str) {
    parlor_delete(c);
    c.parlor.st = PSt::Gone;
    crate::parlor::fail(why);
}

/// Deletes the parlor copy (only from the lead copy's own script) and forgets it.
fn parlor_delete(c: &mut Copy) {
    PARLOR_PED.store(0, Release);
    let p = c.parlor;
    if (p.h.0 | p.h.1) != 0 && exists(p.h) {
        #[repr(align(16))]
        struct A([u64; 2]);
        let mut a = A([p.h.0, p.h.1]);
        let _ = crate::guard::guarded(|| invoke(nat::DELETE_PED, &[std::ptr::addr_of_mut!(a.0) as u64]));
        parlor_note_with("deleted", || format!("ped={:#x} gone={}", p.ptr, !exists(p.h)));
    }
    c.parlor = Parlor { lost: p.lost, ..NO_PARLOR };
}

/// Hides the parlor copy (parking, closing): the lead copy's own visibility is the caller's.
fn parlor_hide(c: &mut Copy) {
    if c.parlor.st == PSt::Ready && exists(c.parlor.h) {
        ent_bool(nat::SET_ENTITY_VISIBLE, c.parlor.h, false);
    }
    c.parlor.shown = false;
    c.parlor.use_since = 0;
}

/// Puts the parlor copy exactly where the lead copy stands, facing as it does (a frozen ped takes SET_ENTITY_COORDS:
/// the photo session and the parked reuse do the same). A metre lower than the lead copy's coords, as in the parked
/// reuse: SET_ENTITY_COORDS sets a ped down a metre above the place asked for (owner run 37 12-11: the Tattoos tab
/// brought the character up a metre).
fn parlor_place(c: &Copy) -> bool {
    let (h, p) = (c.h, c.parlor.h);
    let Some(pos) = invoke(nat::GET_ENTITY_COORDS, &[h.0, h.1, 1]) else { return false };
    let heading = invoke(nat::GET_ENTITY_HEADING, &handle_args(h)).map_or(0, |r| r[0] as u32);
    let z = f32::from_bits(pos[1] as u32) - 1.0;
    matches!(
        crate::guard::guarded(|| invoke(nat::SET_ENTITY_COORDS, &[p.0, p.1, pos[0], u64::from(z.to_bits()), 0, 0, 0, 0, u64::from((-1.0f32).to_bits())]).is_some()
            && invoke(nat::SET_ENTITY_HEADING, &[p.0, p.1, u64::from(heading)]).is_some()),
        Ok(true)
    )
}

/// The lead copy's script, every tick while the copy stands and is shown: spawn the parlor copy once (model loaded
/// first, bounded), set it up unseen in the copy's place, check its height against Lucia's once, then show it instead
/// of the lead copy while the takeover dresses it (`parlor::IN_USE`) and hide it again after.
/// The game script (program) whose request for cs_mandy Villain Wear holds for the parlor copy; 0: none. One request,
/// one release, both from this script: what other code or the game itself holds on the model is never let go here.
static MANDY_HELD_BY: AtomicUsize = AtomicUsize::new(0);
/// The program holding cs_mandy for the parlor copy (0: none); pack_hold holds her pack for exactly as long.
pub(crate) fn mandy_holder() -> usize {
    MANDY_HELD_BY.load(Relaxed)
}
/// When the holding script last ran (ms).
static MANDY_HELD_SEEN: AtomicU64 = AtomicU64::new(0);

/// Releases cs_mandy once no parlor copy is loading, spawning or standing, whatever way it went (deleted, given up,
/// disappeared, the whole copy reset or forgotten): one place, so no exit path keeps the model in.
fn mandy_release_if_unused(c: &Copy, cur: Option<usize>, now: u64) {
    // Off with `since` set is the model loading (the Off arm requests it), not idle
    let idle = c.parlor.st == PSt::Gone || (c.parlor.st == PSt::Off && c.parlor.since == 0);
    let held_by = MANDY_HELD_BY.load(Relaxed);
    if held_by == 0 {
        return;
    }
    if cur == Some(held_by) {
        MANDY_HELD_SEEN.store(now, Relaxed);
    } else {
        // a holder that stopped running for good (its script ended): its requests go with it in the game's own script
        // cleanup (UNVERIFIED); forgotten here without a release from any other script
        if now.saturating_sub(MANDY_HELD_SEEN.load(Relaxed)) > PARKED_OWNER_LOST_MS {
            MANDY_HELD_BY.store(0, Relaxed);
            parlor_note_with("model_hold_abandoned", || format!("program {held_by:#x} has not run for {PARKED_OWNER_LOST_MS} ms; not released by another script"));
        }
        return;
    }
    // the parlor of another owner never keeps this hold: the copy that made it is gone
    if idle || c.owner != held_by {
        MANDY_HELD_BY.store(0, Relaxed);
        let _ = gcall(crate::target::nat::SET_MODEL_AS_NO_LONGER_NEEDED, &[crate::parlor_logic::MANDY_MODEL]);
        // the program is the current one, checked equal to the holder above (one hold, one release, same script)
        parlor_note_with("model_released", || format!("cs_mandy released by program {held_by:#x} ({})", if idle { "no parlor copy" } else { "the copy has another owner" }));
    }
}

fn parlor_tick(c: &mut Copy, now: u64, base: usize) {
    let mut p = c.parlor;
    match p.st {
        PSt::Gone => {}
        PSt::Off => {
            if !parlor_wanted(c) {
                c.parlor.since = 0; // a load given up: idle again, so cs_mandy is released
                return;
            }
            let key = crate::parlor_logic::MANDY_MODEL;
            // exactly one request, from this script (parlor_tick runs only inside the copy's owner script), held until
            // `mandy_release_if_unused` releases it from the same script; made even when the model is in already
            // (another reader may let it go). A hold of an earlier owner is never taken over: wait until that script
            // releases or is forgotten (`since` stays 0 meanwhile, so the earlier owner sees the parlor idle).
            match MANDY_HELD_BY.load(Relaxed) {
                0 => {
                    let _ = gcall(crate::target::nat::REQUEST_MODEL, &[key, 0]);
                    MANDY_HELD_BY.store(c.owner, Relaxed);
                    MANDY_HELD_SEEN.store(now, Relaxed);
                    parlor_note_with("model_held", || format!("cs_mandy requested by program {:#x}", c.owner));
                }
                h if h == c.owner => {}
                _ => {
                    c.parlor = Parlor { since: 0, ..p };
                    return;
                }
            }
            if p.since == 0 {
                p.since = now.max(1);
                parlor_note_with("loading", || format!("model={key:#x}"));
            }
            // polled only: no second request while it loads
            let loaded = gcall(crate::target::nat::HAS_MODEL_LOADED, &[key]).is_some_and(|r| r[0] & 0xFF != 0);
            if !loaded {
                if now.saturating_sub(p.since) > MODEL_LOAD_MS {
                    c.parlor = p;
                    return parlor_give_up(c, "Mandy's model (cs_mandy) did not load in 8 s");
                }
                c.parlor = p;
                return;
            }
            // her pack-only pieces (pack_hold, MANDY_PACK_ITEMS) in the item table before she is made and dressed
            match crate::pack_hold::parlor_pack(now) {
                crate::pack_hold_logic::ParlorPack::In => {
                    if !p.pack_noted {
                        p.pack_noted = true;
                        parlor_note_with("pack_in", || format!("her pack-only pieces are known after {} ms", now.saturating_sub(p.since)));
                    }
                }
                crate::pack_hold_logic::ParlorPack::Loading if now.saturating_sub(p.since) < MODEL_LOAD_MS + crate::pack_hold_logic::MANDY_WAIT_MS => {
                    c.parlor = p;
                    return;
                }
                crate::pack_hold_logic::ParlorPack::Loading => {
                    if !p.pack_noted {
                        p.pack_noted = true;
                        parlor_note("pack_unprotected", "her pack was not asked in time; made without it");
                    }
                }
                crate::pack_hold_logic::ParlorPack::Unprotected(why) => {
                    if !p.pack_noted {
                        p.pack_noted = true;
                        parlor_note("pack_unprotected", why);
                    }
                }
            }
            let h = c.h;
            let (Some(pos), heading) = (invoke(nat::GET_ENTITY_COORDS, &[h.0, h.1, 1]), invoke(nat::GET_ENTITY_HEADING, &handle_args(h)).map_or(0, |r| r[0] as u32)) else {
                c.parlor = p;
                return;
            };
            // a metre lower: the game sets a new ped down a metre above the place asked for (placed exactly after)
            let z = f32::from_bits(pos[1] as u32) - 1.0;
            let zw = (pos[1] & !0xFFFF_FFFF) | u64::from(z.to_bits());
            match spawn_begin(key, [pos[0], zw], heading) {
                Ok(None) if now.saturating_sub(p.since) > MODEL_LOAD_MS + NO_SCRIPT_MS => {
                    c.parlor = p;
                    return parlor_give_up(c, "no game script could make the Mandy copy here");
                }
                Ok(None) => {}
                Ok(Some(sp)) if sp.owner != c.owner => {
                    // made by another script than the lead copy's: it could not be parked or deleted with it
                    c.parlor = p;
                    parlor_note_with("spawn_other_script", || format!("program={:#x} copy={:#x}", sp.owner, c.owner));
                    return parlor_give_up(c, "the parlor copy was made by another game script than the preview copy");
                }
                Ok(Some(sp)) => {
                    p.sp = sp;
                    p.st = PSt::Spawning;
                    p.since = now;
                    parlor_note_with("asked", || format!("model={key:#x} program={:#x}", sp.owner));
                }
                Err(e) => {
                    c.parlor = p;
                    return parlor_give_up(c, &format!("the game did not make Mandy ({e})"));
                }
            }
        }
        PSt::Spawning => match spawn_poll(&p.sp, now) {
            Polled::Wait => {}
            Polled::Failed(e) => {
                c.parlor = p;
                return parlor_give_up(c, &format!("the game did not make Mandy ({e})"));
            }
            Polled::Done(h) => {
                p.h = h;
                // cs_mandy stays requested while her copy lives (released by `mandy_release_if_unused`): 12-12 overnight the game
                // refused her own head and body pieces on the next collection after her first look was applied (05:45
                // after 3.6 s, 06:10 after 11 s; run 37 12-11 from the third), the model having been released here at
                // spawn. Lucia's pieces, whose model is always in, were never refused. UNVERIFIED: live check pending.
                ent_bool(nat::SET_ENTITY_VISIBLE, h, false);
                ent_bool(nat::FREEZE_ENTITY_POSITION, h, true);
                ent_bool(nat::SET_ENTITY_INVINCIBLE, h, true);
                let _ = invoke(nat::SET_ENTITY_COMPLETELY_DISABLE_COLLISION, &[h.0, h.1, 0, 1]);
                c.parlor = p;
                let placed = parlor_place(c);
                let ptr = ped_ptr(base, h, crate::parlor_logic::MANDY_MODEL);
                parlor_note_with("in", || format!("after {} ms, handle {:#x}:{:#x} ped={ptr:#x} placed={placed}", now.saturating_sub(p.since), h.0, h.1));
                if ptr == 0 {
                    return parlor_give_up(c, "the Mandy copy was not found in the game's memory");
                }
                c.parlor.ptr = ptr;
                // the owner's adult rule (>= 90 percent of Lucia), measured live once per copy
                let (m, l) = (size_factor(ptr), size_factor(c.ptr));
                let (ratio, ok) = match (m, l) {
                    (Some(m), Some(l)) => crate::parlor_logic::height_check(m, l),
                    _ => (0.0, false),
                };
                crate::probe_live::emit_ext(
                    "parlor_height",
                    &[("mandy", m.map_or("-".into(), |v| format!("{v:.3}"))), ("lucia", l.map_or("-".into(), |v| format!("{v:.3}"))), ("ratio", format!("{ratio:.3}")), ("ok", ok.to_string())],
                );
                if let (Some(m), Some(l)) = (m, l) {
                    crate::parlor::set_height(m, l);
                }
                if !ok {
                    return parlor_give_up(c, &format!("height check: Mandy {} of Lucia {} (needs 90 percent)", m.map_or("unread".into(), |v| format!("{v:.3}")), l.map_or("unread".into(), |v| format!("{v:.3}"))));
                }
                c.parlor.st = PSt::Ready;
                PARLOR_PED.store(ptr, Release);
                return;
            }
        },
        PSt::Ready => {
            if !exists(p.h) {
                PARLOR_PED.store(0, Release);
                let lost = p.lost.saturating_add(1);
                parlor_note_with("gone", || format!("the Mandy copy disappeared ({lost} so far)"));
                c.parlor = Parlor { lost, ..NO_PARLOR };
                if c.shown {
                    ent_bool(nat::SET_ENTITY_VISIBLE, c.h, true);
                }
                if lost >= 2 {
                    c.parlor.st = PSt::Gone;
                    crate::parlor::fail("the Mandy copy disappeared twice");
                }
                return;
            }
            let used = parlor_in_use(c);
            if used && !p.shown {
                if p.use_since == 0 {
                    p.use_since = now.max(1);
                }
                // seen once its first parlor look went on (not in her own clothes), at most SHOW_BY_MS later
                let dressed = crate::coll_dress::dressed_or_off();
                if dressed || now.saturating_sub(p.use_since) >= SHOW_BY_MS {
                    ent_bool(nat::SET_ENTITY_VISIBLE, p.h, true);
                    ent_bool(nat::SET_ENTITY_VISIBLE, c.h, false);
                    p.shown = true;
                    parlor_note_with("shown", || format!("after {} ms, {}", now.saturating_sub(p.use_since), if dressed { "dressed" } else { "not dressed yet (bound reached)" }));
                }
            } else if !used && p.shown {
                ent_bool(nat::SET_ENTITY_VISIBLE, p.h, false);
                if c.shown {
                    ent_bool(nat::SET_ENTITY_VISIBLE, c.h, true);
                }
                p.shown = false;
                p.use_since = 0;
                parlor_note("hidden", "the lead copy is seen again");
            } else if !used {
                p.use_since = 0;
            }
        }
    }
    c.parlor = p;
}

/// A parked copy: kept unseen while the menu is closed (dropped when gone, stale or on unload), taken up again when it
/// opens if nothing changed (target_logic::reuse_parked), else deleted so the Off state makes a new one.
fn parked(c: &mut Copy, now: u64, base: usize, want: bool, in_owner: bool) {
    if crate::vise_link::save_loading(base) {
        return;
    }
    let unloading = UNLOADING.load(Relaxed);
    if !in_owner {
        // its script must run to touch or delete it; a script that stopped for good takes it nowhere we can reach
        if now.saturating_sub(c.owner_seen) > PARKED_OWNER_LOST_MS || (want && now.saturating_sub(c.owner_seen) > 2_000) {
            note_with("parked_forgotten", || format!("its script has not run for {} ms; a new copy is made when needed", now.saturating_sub(c.owner_seen)));
            PARKED_COPY_PED.store(0, Release);
            PARKED_PARLOR_PED.store(0, Release);
            *c = NO_COPY;
        }
        return;
    }
    let drop_it = |c: &mut Copy, why: &str| {
        parlor_delete(c);
        if exists(c.h) {
            #[repr(align(16))]
            struct A([u64; 2]);
            let mut a = A([c.h.0, c.h.1]);
            let _ = invoke(nat::DELETE_PED, &[std::ptr::addr_of_mut!(a.0) as u64]);
        }
        note("parked_dropped", why);
        PARKED_COPY_PED.store(0, Release);
        PARKED_PARLOR_PED.store(0, Release);
        *c = NO_COPY;
    };
    if unloading || !KEEP_ALIVE.load(Relaxed) {
        return drop_it(c, if unloading { "dll_unload" } else { "keep_alive_off" });
    }
    if !want {
        if now < c.hide_at {
            return;
        }
        c.hide_at = now + PARKED_CHECK_MS;
        // the player is always seen while the copy is parked (owner 12-11: "character now invisible" after close)
        ensure_player_shown(c.player);
        if !exists(c.h) {
            note("parked_gone", "the parked copy is gone");
            parlor_delete(c);
            PARKED_COPY_PED.store(0, Release);
            PARKED_PARLOR_PED.store(0, Release);
            *c = NO_COPY;
        } else if player() != Some(c.player) {
            drop_it(c, "player_changed");
        } else if c.kind == crate::target_logic::Kind::Me
            && invoke(nat::GET_ENTITY_MODEL, &handle_args(c.player)).is_some_and(|r| r[0] != 0 && r[0] != c.model)
        {
            // same ped, other model (owner 12-11: after swapping back from Vicki the menu showed Lucia in the Vicki
            // outfit she left with): a copy of the old model must not be reused
            drop_it(c, "player_model_changed");
        }
        return;
    }
    let me = player();
    let kind = crate::target::wanted();
    let ptr_now = ped_ptr(base, c.h, c.model);
    let (same_model, same_source) = match (me, c.kind) {
        (Some(me), Kind::Me) => (invoke(nat::GET_ENTITY_MODEL, &handle_args(me)).is_some_and(|r| r[0] == c.model), true),
        (Some(me), Kind::Partner) => match crate::target::resolve_partner(me) {
            Ok(pt) => (pt.model == c.model, ped_ptr(base, pt.ped, pt.model) == c.base_ped && c.base_ped != 0),
            Err(_) => (false, false),
        },
        _ => (false, false),
    };
    let facts = crate::target_logic::ParkedFacts {
        exists: exists(c.h),
        same_player: me == Some(c.player),
        same_kind: kind == c.kind,
        same_model,
        same_ptr: ptr_now != 0 && ptr_now == c.ptr,
        same_source,
        playing_other: c.kind == Kind::Partner && crate::model_swap::playing_other(),
    };
    if let Err(why) = crate::target_logic::reuse_parked(&facts) {
        return drop_it(c, why);
    }
    let Some(me) = me else { return };
    // back in the player's place (exact: SET_ENTITY_COORDS takes the place as given, as the photo session does)
    let pos = invoke(nat::GET_ENTITY_COORDS, &[me.0, me.1, 1]);
    let heading = invoke(nat::GET_ENTITY_HEADING, &handle_args(me)).map_or(0, |r| r[0] as u32);
    let h = c.h;
    // a metre lower than the player's coords, as for a new copy: SET_ENTITY_COORDS sets a ped down a metre above the
    // place asked for (live r18e 12-11: the reused copy stood 1 m in the air; the photo session's dz 0.95 too)
    let moved = pos.is_some_and(|p| {
        let z = f32::from_bits(p[1] as u32) - 1.0;
        matches!(
            crate::guard::guarded(|| invoke(nat::SET_ENTITY_COORDS, &[h.0, h.1, p[0], u64::from(z.to_bits()), 0, 0, 0, 0, u64::from((-1.0f32).to_bits())]).is_some()
                && invoke(nat::SET_ENTITY_HEADING, &[h.0, h.1, u64::from(heading)]).is_some()),
            Ok(true)
        )
    });
    if !moved {
        return drop_it(c, "not_moved_to_the_player");
    }
    ent_bool(nat::FREEZE_ENTITY_POSITION, h, true);
    ent_bool(nat::SET_ENTITY_INVINCIBLE, h, true);
    let _ = invoke(nat::SET_ENTITY_COMPLETELY_DISABLE_COLLISION, &[h.0, h.1, 0, 1]);
    calm(h, me);
    holster(h, me, now, true);
    publish_target(c);
    COPY_PED.store(c.ptr, Release);
    // the parked parlor copy comes along to the new place (gone or not wanted: deleted, made again when needed)
    if c.parlor.st == PSt::Ready {
        if exists(c.parlor.h) && parlor_wanted(c) && ped_ptr(base, c.parlor.h, crate::parlor_logic::MANDY_MODEL) == c.parlor.ptr && parlor_place(c) {
            ent_bool(nat::FREEZE_ENTITY_POSITION, c.parlor.h, true);
            ent_bool(nat::SET_ENTITY_INVINCIBLE, c.parlor.h, true);
            let _ = invoke(nat::SET_ENTITY_COMPLETELY_DISABLE_COLLISION, &[c.parlor.h.0, c.parlor.h.1, 0, 1]);
            PARLOR_PED.store(c.parlor.ptr, Release);
            parlor_note_with("reused", || format!("ped={:#x}", c.parlor.ptr));
        } else {
            parlor_delete(c);
        }
    }
    // shown once its base look is on again (coll_dress), as a new copy is
    let parked_ms = now.saturating_sub(c.since);
    c.shown = false;
    c.since = now;
    c.st = St::On;
    note_with("reused", || format!("ped={:#x} after {parked_ms} ms parked, target={}", c.ptr, c.kind.tag()));
}

const GET_PED_RELATIONSHIP_GROUP_HASH: u64 = 0x9D26_A0FB_8242_2FB7; // (Ped) -> Hash, vi-natives corroborated
const SET_PED_RELATIONSHIP_GROUP_HASH: u64 = 0x7D62_226D_37F5_8B53; // (Ped, Hash), vi-natives corroborated

/// When a standing copy is next looked at for a drawn weapon (preview_copy clock).
static NEXT_HOLSTER: AtomicU64 = AtomicU64::new(0);

/// The weapon a ped holds now (cell 0 of the out buffer, as Kerosene weapons.cpp currentWeapon), None when unread.
fn current_weapon(h: H) -> Option<u32> {
    #[repr(align(16))]
    struct A([u64; 2]);
    let mut out = A([0, 0]);
    let r = gcall(crate::target_logic::GET_CURRENT_PED_WEAPON, &[h.0, h.1, std::ptr::addr_of_mut!(out.0) as u64, 0, 0])?;
    (r[0] as u8 != 0).then_some(out.0[0] as u32)
}

/// The lead's copy holds no weapon (owner 12-11 run 37: "it looks like I've got my gun out in the menu"). Reads what
/// the copy holds and, when a weapon is drawn, puts it away with SET_CURRENT_PED_WEAPON(copy, WEAPON_UNARMED). Only the
/// copy is touched: no inventory call, nothing on the player. `first` = at setup or reuse (act at once and log what the
/// copy and the player hold, read only, so a run tells which one was armed); otherwise at most every HOLSTER_CHECK_MS.
/// UNVERIFIED in game: that the copy ever holds a weapon, and that the unarmed hash takes (the read-back is logged).
fn holster(h: H, player: H, now: u64, first: bool) {
    use crate::target_logic as tl;
    if !first && now < NEXT_HOLSTER.load(Relaxed) {
        return;
    }
    NEXT_HOLSTER.store(now + tl::HOLSTER_CHECK_MS, Relaxed);
    let read = current_weapon(h);
    if first {
        let fmt = |w: Option<u32>| w.map_or("unread".to_string(), |w| format!("{w:08x}"));
        note_with("weapons", || format!("copy={} player={} (read only; unarmed={:08x})", fmt(read), fmt(current_weapon(player)), tl::WEAPON_UNARMED));
    }
    if tl::holster_due(read, now, 0, true) {
        let _ = gcall(tl::SET_CURRENT_PED_WEAPON, &tl::holster_args(h));
        let after = current_weapon(h);
        note_with("holstered", || format!("copy held {:08x}; now {}", read.unwrap_or(0), after.map_or("unread".to_string(), |w| format!("{w:08x}"))));
    }
}

/// The lead's copy never reacts to the world or takes sides (owner 12-11 run 36: "npc is trying to fight me"): it
/// ignores events (SET_BLOCKING_OF_NON_TEMPORARY_EVENTS) and joins the player's relationship group, so neither it nor
/// people who see it treat the player as an enemy. UNVERIFIED in game that the copy was the cause.
fn calm(h: H, player: H) {
    let _ = gcall(crate::target::nat::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS, &[h.0, h.1, 1]);
    let group = gcall(GET_PED_RELATIONSHIP_GROUP_HASH, &[player.0, player.1]).map(|r| r[0] as u32).filter(|g| *g != 0);
    if let Some(g) = group {
        let _ = gcall(SET_PED_RELATIONSHIP_GROUP_HASH, &[h.0, h.1, u64::from(g)]);
    }
    note_with("calm", || format!("events_blocked group={}", group.map_or("unread".into(), |g| format!("{g:08x}"))));
}

const SET_PED_CAN_RAGDOLL: u64 = 0xA95A_B1D5_4ED7_C88F; // (Ped, BOOL), pengvin-loader native_catalog
const IS_ENTITY_VISIBLE: u64 = 0x805B_FB35_0036_9134; // (Entity) -> BOOL, vi-natives corroborated
const SET_ENTITY_COLLISION: u64 = 0xF6BA_C473_0990_7DF6; // (Entity, BOOL, BOOL, BOOL), vi-natives corroborated

/// After a close and while parked: the played character is visible and solid, whatever happened to the hide/show
/// requests (owner 12-11 live r18e: invisible after closing). Shows it from the current script when it reads hidden.
/// The game's list of hides on a person. SET_ENTITY_VISIBLE on a person files {script thread id, reason
/// VIS_REASON_SCRIPT} in list 3 of the person's visibility part (S_VIS_PART), and a show takes back only the entry of
/// the script thread that shows. A hide filed under a thread that no longer runs (owner 12-12: invisible after Wear,
/// then close; the show ran from the copy's program and still left her hidden) is taken back with the game's own
/// routine (S_VIS_TAKE: part + 0x10, list, key), the one every show ends in. Port of ModMee 0.31.7 creator.inc
/// cc_vis_untangle.
const S_VIS_PART: Site = Site { rva: 0x051C_CAF0, bytes: [0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x8B, 0x15, 0xAB, 0xEC, 0x77, 0x05, 0x8B, 0x82, 0x48] };
const S_VIS_TAKE: Site = Site { rva: 0x019D_0A70, bytes: [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x48] };
const VIS_REASON_SCRIPT: u32 = 0x4839_1b87;
const VIS_LIST_SCRIPT: i32 = 3;
const RVA_PLAYER_PED: usize = 0x0AB5_6E38;

/// Takes back every script hide on the played person; returns what it did, for the log.
fn vis_untangle() -> String {
    let base = base();
    if base == 0 || !site_ok(base, &S_VIS_PART) || !site_ok(base, &S_VIS_TAKE) {
        return "hide list: sites not 1.0.2.1".into();
    }
    let Some(ent) = rd(base + RVA_PLAYER_PED) else { return "hide list: no player".into() };
    if crate::mem::u32(ent + 0x30).map(|v| v as u8) != Some(3) {
        return "hide list: player is not a person".into();
    }
    let get: extern "win64" fn(usize) -> usize = unsafe { std::mem::transmute(base + S_VIS_PART.rva) };
    // SAFETY: the game's visibility-part getter (bytes checked) on the played person; guarded.
    let part = crate::guard::guarded(|| get(ent)).unwrap_or(0);
    if part < 0x10000 {
        return "hide list: unread".into();
    }
    // list k: {u32 groups, u32 entries, groups*} at part + 0x10 + k*16 + 8; a group is 16 marks + 16 entries of 8 bytes
    let set = part + 0x10 + VIS_LIST_SCRIPT as usize * 16 + 8;
    let (Some(n), Some(groups)) = (crate::mem::u32(set), rd(set + 8)) else { return "hide list: unread".into() };
    if n == 0 || n > 64 || !n.is_power_of_two() {
        return "hide list: empty".into();
    }
    let mut keys = Vec::new();
    for g in 0..n as usize {
        let mut grp = [0u8; 0x90];
        if !crate::mem::bytes(groups + g * 0x90, &mut grp) {
            break;
        }
        for k in 0..16 {
            if grp[k] >= 0x80 {
                continue; // empty or taken back
            }
            let at = 0x10 + k * 8;
            let id = u32::from_le_bytes(grp[at..at + 4].try_into().unwrap());
            let reason = u32::from_le_bytes(grp[at + 4..at + 8].try_into().unwrap());
            if reason == VIS_REASON_SCRIPT {
                keys.push((reason as u64) << 32 | id as u64);
            }
        }
    }
    let take: extern "win64" fn(usize, i32, u64) = unsafe { std::mem::transmute(base + S_VIS_TAKE.rva) };
    let mut taken = 0;
    for &key in &keys {
        // SAFETY: the game's own take-back routine (bytes checked) on the part's list, with an entry read from it; guarded.
        if crate::guard::guarded(|| take(part + 0x10, VIS_LIST_SCRIPT, key)).is_ok() {
            taken += 1;
        }
    }
    format!("script hides {} taken back {taken} (ids {})", keys.len(), keys.iter().map(|k| format!("{}", *k as u32)).collect::<Vec<_>>().join("+"))
}

static FACE_HELD_FOR: AtomicU64 = AtomicU64::new(0);

/// Releases any active face-hold on `h` (or clears the handle latch when the copy is gone) so `Kind::Nearest` NPCs
/// regain head IK and a parked copy re-runs `CLEAR_PED_TASKS_IMMEDIATELY` on next Face/Eyes open.
fn face_hold_release(h: Option<H>) {
    if FACE_HELD_FOR.swap(0, Relaxed) != 0 {
        if let Some(h) = h {
            ent_bool(nat::SET_PED_CAN_HEAD_IK, h, true);
        }
    }
}

/// The face close-up (Face tab and face sections) holds the copy in one pose: on entering it every task is cleared
/// and the head stops looking around; on leaving it the idle stand comes back. Owner 12-12: "She's moving around
/// when trying to do face sculpts, should be locked into pose like in tattoo parlor".
fn face_hold(h: H) {
    let want = crate::section_cam::WANT_VIEW.load(Relaxed) == crate::section_cam::view_index(crate::section_cam::View::Face);
    let key = if want { h.1 } else { 0 };
    if key == FACE_HELD_FOR.load(Relaxed) {
        return;
    }
    FACE_HELD_FOR.store(key, Relaxed);
    let clear_tasks = crate::anim_play::face_hold_clears_tasks(crate::anim_play::pose_wanted());
    if want {
        if clear_tasks {
            let _ = invoke(nat::CLEAR_PED_TASKS_IMMEDIATELY, &[h.0, h.1, 0, 0]);
        }
        let _ = invoke(nat::TASK_CLEAR_LOOK_AT, &handle_args(h));
        ent_bool(nat::SET_PED_CAN_HEAD_IK, h, false);
        for n in [nat::SET_PED_CAN_PLAY_AMBIENT_ANIMS, nat::SET_PED_CAN_PLAY_AMBIENT_BASE_ANIMS, nat::SET_PED_CAN_PLAY_GESTURE_ANIMS] {
            let _ = invoke(n, &[h.0, h.1, 0]);
        }
        if clear_tasks {
            let _ = invoke(nat::TASK_STAND_STILL, &[h.0, h.1, u64::MAX]);
        }
    } else {
        ent_bool(nat::SET_PED_CAN_HEAD_IK, h, true);
        if clear_tasks {
            let _ = invoke(nat::TASK_STAND_STILL, &[h.0, h.1, u64::MAX]);
        }
    }
    note("face_hold", if want { "held" } else { "let go" });
}

fn ensure_player_shown(_was: H) {
    if crate::vise_link::save_loading(base()) {
        return;
    }
    let Some(me) = player().filter(|p| (p.0 | p.1) != 0) else { return };
    let visible = gcall(IS_ENTITY_VISIBLE, &handle_args(me)).map(|r| r[0] as u8 != 0);
    if visible == Some(false) {
        ent_bool(nat::SET_ENTITY_VISIBLE, me, true);
        let _ = invoke(nat::RESET_ENTITY_ALPHA, &handle_args(me));
        let _ = gcall(SET_ENTITY_COLLISION, &[me.0, me.1, 1, 1, 0]);
        let mut again = gcall(IS_ENTITY_VISIBLE, &handle_args(me)).map(|r| r[0] as u8 != 0);
        let mut untangled = String::new();
        if again == Some(false) && !gcall(nat::IS_CUTSCENE_PLAYING, &[]).is_some_and(|r| r[0] as u8 != 0) {
            untangled = format!(", {}", vis_untangle());
            again = gcall(IS_ENTITY_VISIBLE, &handle_args(me)).map(|r| r[0] as u8 != 0);
        }
        note_with("player_visible", || format!("was hidden after close: shown again{untangled}, now visible={}", again.map_or("unread".into(), |v| v.to_string())));
    } else {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            note_with("player_visible", || format!("after close: visible={}", visible.map_or("unread".into(), |v| v.to_string())));
        }
    }
}

#[cfg(test)]
mod pool_scan_tests {
    use super::*;

    /// A ped pool in our own memory: `cap` slots of `stride` bytes, live peds (slot, model) given.
    struct FakePool {
        _storage: Vec<u8>,
        _slots: Vec<u32>,
        _archs: Vec<[u64; 16]>,
        header: Vec<u64>,
        storage_at: usize,
    }

    fn fake_pool(cap: usize, live: &[(usize, u64)]) -> FakePool {
        let stride = 0x100usize;
        let mut storage = vec![0u8; cap * stride];
        let mut slots = vec![0u32; cap];
        let mut archs = vec![[0u64; 16]; live.len()];
        for (k, (slot, model)) in live.iter().enumerate() {
            slots[*slot] = 0x8000_0001;
            archs[k][0x60 / 8] = *model;
        }
        let archs_at = archs.as_ptr() as usize;
        for (k, (slot, _)) in live.iter().enumerate() {
            let a = archs_at + k * 128;
            storage[slot * stride + 0x20..slot * stride + 0x28].copy_from_slice(&(a as u64).to_le_bytes());
        }
        let mut header = vec![0u64; 8];
        header[0] = storage.as_ptr() as u64;
        header[1] = stride as u64 | ((cap as u64) << 32);
        header[5] = slots.as_ptr() as u64;
        header[6] = 0x8000_0001;
        let storage_at = storage.as_ptr() as usize;
        FakePool { _storage: storage, _slots: slots, _archs: archs, header, storage_at }
    }

    #[test]
    fn the_pool_scan_finds_every_live_ped_across_slot_blocks_in_slot_order() {
        let live = [(0usize, 7u64), (255, 9), (256, 7), (599, 7)];
        let pool = fake_pool(600, &live);
        crate::mem::read_snapshot_now();
        let mut out = Vec::new();
        let done = scan_pool_at(pool.header.as_ptr() as usize, &mut out);
        let want: Vec<(usize, u64)> = live.iter().map(|(s, m)| (pool.storage_at + s * 0x100, *m)).collect();
        assert_eq!(out, want);
        assert!(done);
    }

    #[test]
    fn a_pool_with_an_unusable_header_scans_to_nothing() {
        let mut pool = fake_pool(8, &[(1, 7)]);
        pool.header[1] = 0x10 | (8u64 << 32); // stride below 0x40
        crate::mem::read_snapshot_now();
        let mut out = Vec::new();
        assert!(!scan_pool_at(pool.header.as_ptr() as usize, &mut out));
        assert!(out.is_empty());
    }

    #[test]
    fn callers_within_the_ttl_share_one_scan_and_a_later_or_other_key_scans_again() {
        let cache = std::sync::Mutex::new(None);
        let calls = std::cell::Cell::new(0);
        let scan = || {
            calls.set(calls.get() + 1);
            PoolScanData { peds: vec![(1usize, 5u64)], complete: true }
        };
        cached_scan(&cache, 1000, 1, scan);
        cached_scan(&cache, 1000 + POOL_SCAN_TTL_MS - 1, 1, scan);
        assert_eq!(calls.get(), 1);
        cached_scan(&cache, 1000 + POOL_SCAN_TTL_MS, 1, scan);
        assert_eq!(calls.get(), 2);
        cached_scan(&cache, 1000 + POOL_SCAN_TTL_MS, 2, scan);
        assert_eq!(calls.get(), 3);
    }
}
