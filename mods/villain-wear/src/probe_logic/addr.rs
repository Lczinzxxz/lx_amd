// ------------------------------------------------------------------------------------------------ addresses (RVAs)

/// Local player CPed pointer (global). A-wardrobe s2, probe.rs, gate_feed.rs (Experiment 1 PROVEN readable).
pub const PLAYER_PED_PTR: usize = 0x0ab5_6e38;
#[cfg(feature = "testkit")]
/// Player vehicle pointer (nonzero = in a vehicle). Experiment 1 (gate_signals.rs).
pub const VEHICLE_PTR: usize = 0x0ab7_60c8;
#[cfg(feature = "testkit")]
/// Pause byte: 0 running, 1 pause menu or phone, 2 load or menu transition. Experiment 1.
pub const GAME_PAUSED_BYTE: usize = 0x0744_6278;
/// Per-metaped-type item tables: `[this] + type*0x30` (metaped_lookup_item 0x65FB0, disassembly).
pub const METAPED_TABLES: usize = 0x0ab5_66c0;
/// Entity component pool (0xFE83B0 / 0x4DD490 disassembly): stride u32, index map u16[], slab table (start, size) x col.
pub const POOL_STRIDE: usize = 0x0abb_eecc;
pub const POOL_MAP: usize = 0x0abb_eed8;
pub const POOL_SLABS: usize = 0x0abb_eee8;
/// Component columns: MetaPed (0xFE83B0 adds 7, slab +0x70/+0x78), inventory (0x4DD490 adds 0x26, slab +0x260/+0x268).
pub const COL_METAPED: u32 = 7;
pub const COL_INVENTORY: u32 = 0x26;
/// 0x4DD470 returns `[component + 0x18]` = CPedInventory*.
pub const INV_FROM_COMPONENT: usize = 0x18;

pub const PED_RECORD: usize = 0x20; // model record pointer (AA1, wears.rs)
pub const PED_DRAW: usize = 0x28; // draw proxy; APPLY refuses a ped with 0 here (BL s1)
pub const PED_ENT: usize = 0x9c; // entity id (A-wardrobe s2)
pub const REC_MODEL_KEY: usize = 0x60; // 64-bit model key (live_world.rs, logged in Experiment 4)
pub const REC_MARKER: usize = 0x264; // gender marker; 0x2799490 returns marker != MALE_MARKER
pub const MALE_MARKER: u32 = 0xF6A7_0676;
pub const LUCIA_KEY: u64 = 0x6B13_B6B4_3F95_9856;
/// Jason (`player_story000_01`, findings/AH-runtime-hashes.md; seen as the player in E0 run 01, 2026-12-10).
pub const JASON_KEY: u64 = 0xFBF1_DAE4_1545_B75D;

/// MetaPed component list (A-wardrobe s2, Menyoo hook.rs 24320): count u32 +0x160, inline chunk pointers +0x168, three
/// 0x28-byte slots per chunk, slot+0 = item definition, def+0x50 item, def+0x54 category.
pub const META_COUNT: usize = 0x160;
pub const META_CHUNKS: usize = 0x168;
pub const SLOT_SIZE: usize = 0x28;
pub const DEF_ITEM: usize = 0x50;
pub const DEF_CAT: usize = 0x54;
/// Worn list entries refused beyond this (Menyoo caps at 128/256).
pub const MAX_WORN: u32 = 256;

/// Default variation ("pack"): BuildItemKey writes it when the pack argument is 0 (disassembly 0x1A6797E).
pub const DEFAULT_PACK: u32 = 0x44E2_1C90;

/// Game functions called by the probes, with the first bytes this build has at each (checked before any call).
pub const FN_LOOKUP: usize = 0x0006_5fb0;
pub const FN_BUILD_KEY: usize = 0x01a6_7930;
pub const FN_REQUEST: usize = 0x007a_0e80;
pub const FN_RESIDENT: usize = 0x019e_4dd0;
pub const FN_EQUIP: usize = 0x019e_4e60;
pub const FN_REMOVE: usize = 0x019e_50c0;

/// Forced autosave (findings/BP s3, s6): the autosave native 0x4461180 does lock-enter 0x4B40(0xAAD44E0), 0x44817F0(),
/// lock-leave 0x4D9DAB0(0xAAD44E0). 0x44817F0 itself refuses when 0x78B27F1 != 0, the profile flag is not 1 or 0x9DF77C0 != 0.
pub const FN_LOCK_ENTER: usize = 0x0000_4b40;
pub const FN_AUTOSAVE: usize = 0x0448_17f0;
pub const FN_LOCK_LEAVE: usize = 0x04d9_dab0;
#[cfg(feature = "testkit")]
pub const SAVE_LOCK: usize = 0x0aad_44e0;
#[cfg(feature = "testkit")]
/// The lock word when nobody holds it: 0x4B40 takes it by `lock cmpxchg` from exactly this value to (thread id << 32) | 1,
/// and 0x4D9DAB0 puts the high half back to 0xFFFFFFFF (disassembly).
pub const LOCK_FREE: u64 = 0xFFFF_FFFF_0000_0000;
#[cfg(feature = "testkit")]
/// 0x4B40 reads the caller's game thread id at [[gs:0x58][0] + 0x1454] (0xFFFFFFFF = not yet assigned; 0x4B40 would
/// then assign one, the probe does not). 0x4B40 can block (0xA7C330) when the word is not free, so the probe never
/// calls it: it takes the lock with the same single `lock cmpxchg` (LOCK_FREE to `lock_taken(tid)`), sets the
/// recursion count at +0x10 to 1 like 0x4BDF, and on any other word gives up for that frame (no wait, no spin).
pub const GAME_TID_OFFSET: usize = 0x1454;
#[cfg(feature = "testkit")]
pub const LOCK_COUNT_OFFSET: usize = 0x10;
#[cfg(feature = "testkit")]
pub const NO_GAME_TID: u32 = 0xFFFF_FFFF;

#[cfg(feature = "testkit")]
/// The lock word 0x4B40 writes when it takes a free lock for thread `tid`.
pub fn lock_taken(tid: u32) -> u64 {
    ((tid as u64) << 32) | 1
}

#[cfg(feature = "testkit")]
/// Save-signal heartbeat while a save is in progress (state != 0) or a forced save is being watched.
pub const SIG_HEARTBEAT_MS: u64 = 1000;

// Save signals (BP s2, s3): the words the title's save code keeps; the wear actions wait on them.
/// Save state machine word (0 = idle; REQUEST_SAVE refuses while nonzero).
pub const SIG_SAVE_STATE: usize = 0x078c_cd78;
#[cfg(feature = "testkit")]
/// Set 1 at the start of save processing, 0 or 2 later.
pub const SIG_IN_PROGRESS: usize = 0x0692_cf3c;
#[cfg(feature = "testkit")]
/// Slot being saved (15 = autosave, container SARC0015).
pub const SIG_SLOT: usize = 0x0692_cf38;
#[cfg(feature = "testkit")]
/// Autosave flag byte (slot < 0).
pub const SIG_AUTOSAVE: usize = 0x078c_cd7c;
/// Load requested byte (0x28BBF90 sets it; 0x44817F0 refuses while set).
pub const SIG_LOAD: usize = 0x09df_77c0;
/// Second busy word (REQUEST_SAVE refuses while nonzero).
pub const SIG_BUSY2: usize = 0x09df_77c4;
#[cfg(feature = "testkit")]
/// Autosave-blocked byte (0x44817F0 refuses while nonzero).
pub const SIG_BLOCKED: usize = 0x078b_27f1;

pub struct Prologue {
    pub name: &'static str,
    pub rva: usize,
    pub bytes: &'static [u8],
    /// Needed only by `probe_hat` (writes); E0 needs only the lookup.
    pub hat_only: bool,
    /// Needed only by `probe_force_save`.
    pub force_only: bool,
}

pub const PROLOGUES: [Prologue; 12] = [
    Prologue { name: "metaped_lookup_item", rva: FN_LOOKUP, bytes: &[0x0f, 0xb6, 0xc1, 0x48, 0x8d, 0x0c, 0x40, 0xc1, 0xe1, 0x04], hat_only: false, force_only: false },
    Prologue { name: "BuildItemKey", rva: FN_BUILD_KEY, bytes: &[0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x44, 0x89, 0xc0], hat_only: true, force_only: false },
    Prologue { name: "RequestAsset", rva: FN_REQUEST, bytes: &[0x56, 0x57, 0x48, 0x83, 0xec, 0x78, 0x4c, 0x89, 0xc8], hat_only: true, force_only: false },
    Prologue { name: "IsResident", rva: FN_RESIDENT, bytes: &[0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0xce], hat_only: true, force_only: false },
    Prologue { name: "DirectEquipItem", rva: FN_EQUIP, bytes: &[0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0x90, 0x00, 0x00, 0x00], hat_only: true, force_only: false },
    Prologue { name: "RemoveMetaPedItem", rva: FN_REMOVE, bytes: &[0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x44, 0x89, 0xc3], hat_only: true, force_only: false },
    Prologue { name: "lock_enter", rva: FN_LOCK_ENTER, bytes: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28], hat_only: true, force_only: true },
    Prologue { name: "autosave_request", rva: FN_AUTOSAVE, bytes: &[0x48, 0x83, 0xec, 0x28, 0xe8, 0x37, 0x00, 0x00, 0x00, 0x84, 0xc0], hat_only: true, force_only: true },
    Prologue { name: "lock_leave", rva: FN_LOCK_LEAVE, bytes: &[0x48, 0x8b, 0x01, 0xff, 0x49, 0x10, 0x75, 0x2a], hat_only: true, force_only: true },
    // the parts of 0x4B40 the probe's own try-enter repeats: the thread id read, the free-word cmpxchg, the count store
    Prologue { name: "lock_enter_tid_read", rva: 0x4b52, bytes: &[0x65, 0x48, 0x8b, 0x04, 0x25, 0x58, 0x00, 0x00, 0x00, 0x48, 0x89, 0xce, 0x48, 0x8b, 0x00, 0x8b, 0xb8, 0x54, 0x14, 0x00, 0x00], hat_only: true, force_only: true },
    Prologue { name: "lock_enter_cmpxchg", rva: 0x4bab, bytes: &[0x49, 0xbe, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0x4c, 0x39, 0xf3, 0x75, 0x0f, 0x4c, 0x89, 0xf0, 0xf0, 0x4c, 0x0f, 0xb1, 0x3e], hat_only: true, force_only: true },
    Prologue { name: "lock_enter_count", rva: 0x4bdf, bytes: &[0xc7, 0x46, 0x10, 0x01, 0x00, 0x00, 0x00], hat_only: true, force_only: true },
];

/// RVA of the game thread-id read inside 0x4B40 (`mov rax, gs:[0x58]; mov rsi, rcx; mov rax, [rax]; mov edi, [rax+0x1454]`).
pub const TID_READ_RVA: usize = 0x4b52;
/// The original `mov rax, gs:[0x58]` at `TID_READ_RVA`.
pub const TLS_LOAD_RAX: [u8; 9] = [0x65, 0x48, 0x8b, 0x04, 0x25, 0x58, 0x00, 0x00, 0x00];
/// The larp host maps the exe as a DLL, so the OS gives its static TLS an index other than 0; the host rewrites every
/// `mov r64, gs:[0x58]` as `call thunk; nop4` (glimzzy-new/tree/crates/larp-loader/src/tls.rs `patch`), and the thunk
/// yields `&array[index]`. Observed at runtime 2026-12-10 (E0 run 01: `ev=prologues ok=no mismatch=lock_enter_tid_read`).
pub const NOP4: [u8; 4] = [0x0f, 0x1f, 0x40, 0x00];

/// `b` is `orig` (which starts with a 9-byte `mov r64, gs:[0x58]`) with that load rewritten by the host as `call; nop4`.
pub fn host_patched_load(b: &[u8], orig: &[u8]) -> bool {
    b.len() == orig.len() && b.len() >= 9 && b[0] == 0xe8 && b[5..9] == NOP4 && b[9..] == orig[9..]
}

/// The displacement (index * 8) of a host TLS thunk for rax: `mov rax, gs:[0x58]; lea rax, [rax + disp32]; ret`
/// (`65 48 8B 04 25 58 00 00 00 48 8D 80 d32 C3`). None if `t` is not exactly that form or disp is not a multiple of 8.
pub fn host_tls_thunk_disp(t: &[u8; 17]) -> Option<u32> {
    if t[..9] != TLS_LOAD_RAX || t[9..12] != [0x48, 0x8d, 0x80] || t[16] != 0xc3 {
        return None;
    }
    let d = u32::from_le_bytes([t[12], t[13], t[14], t[15]]);
    (d % 8 == 0 && d < 0x8000).then_some(d)
}

/// Names of the prologues that do not match (`read` reads image bytes at an RVA). Empty = all match.
pub fn prologue_mismatches(read: &mut dyn FnMut(usize, &mut [u8]) -> bool, hat: bool, force: bool) -> Vec<&'static str> {
    let mut bad = Vec::new();
    for p in PROLOGUES.iter().filter(|p| (hat || !p.hat_only) && (force || !p.force_only)) {
        let mut b = vec![0u8; p.bytes.len()];
        if !read(p.rva, &mut b) || (b != p.bytes && !(p.rva == TID_READ_RVA && host_patched_load(&b, p.bytes))) {
            bad.push(p.name);
        }
    }
    bad
}
