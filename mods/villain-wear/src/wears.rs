//! Calls into game functions for the takeover's dressing (the garment-capture self-test calls are in the testkit) (the Vicky look hooks that used to live here are
//! gone: the built-in Protagonist Swap, `pswap`, dresses the leads).

/// The game routines the garment-capture self-test probes call (findings/BR-probe-build.md; `live::LiveGame` wired and
/// `probe_live`). They sit here because this file is the DLL's one place for calls into game functions (source audit in
/// wears-pure `hardened_audit`). Contract for every caller: the routine's prologue was checked against
/// `probe_logic::PROLOGUES` for this `base` (`probe_live::configure` refuses otherwise), the call runs on the frame hook
/// thread inside `guard::guarded`, and pointers passed are the caller's own buffers. Nothing here is reached unless
/// `probe_e0` or `probe_hat` is on.
pub mod probe_calls {
    use crate::probe_logic::{FN_BUILD_KEY, FN_LOOKUP, FN_EQUIP, FN_REMOVE, FN_REQUEST, FN_RESIDENT};

    #[repr(C, align(32))]
    struct Block32([u8; 32]);
    #[repr(C, align(16))]
    struct Pos16([u8; 16]);

    /// metaped_lookup_item 0x65FB0(type, item) -> item record or 0 (pure table lookup).
    pub fn lookup(base: usize, mtype: u8, item: u32) -> u64 {
        // SAFETY: see the module contract.
        unsafe {
            let f: unsafe extern "win64" fn(u8, u32) -> u64 = std::mem::transmute(base + FN_LOOKUP);
            f(mtype, item)
        }
    }

    /// BuildItemKey 0x1A67930(key, item, metaped type, pack): writes only the 12-byte key (zeroed when refused).
    pub fn build_key(base: usize, key: &mut [u8; 12], item: u32, mtype: u32, pack: u32) {
        // SAFETY: see the module contract; `key` is 12 bytes of ours.
        unsafe {
            let f: unsafe extern "win64" fn(*mut u8, u32, u32, u32) -> *mut u8 = std::mem::transmute(base + FN_BUILD_KEY);
            f(key.as_mut_ptr(), item, mtype, pack);
        }
    }

    /// RequestMetaPedAsset 0x7A0E80(out, key, flag, pos, delegate, delegate): zeroed 16-aligned pos and zeroed 32-byte
    /// delegate blocks (never null, A-wardrobe s2).
    pub fn request(base: usize, key: &[u8; 12], flag: u32) {
        let mut out = Block32([0; 32]);
        let pos = Pos16([0; 16]);
        let (a, b) = (Block32([0; 32]), Block32([0; 32]));
        // SAFETY: see the module contract; all blocks are ours and live across the call.
        unsafe {
            let f: unsafe extern "win64" fn(*mut u8, *const u8, u32, *const u8, *const u8, *const u8) = std::mem::transmute(base + FN_REQUEST);
            f(out.0.as_mut_ptr(), key.as_ptr(), flag, pos.0.as_ptr(), a.0.as_ptr(), b.0.as_ptr());
        }
    }

    /// IsResident 0x19E4DD0(key) -> nonzero when the item's files are loaded.
    pub fn resident(base: usize, key: &[u8; 12]) -> u8 {
        // SAFETY: see the module contract.
        unsafe {
            let f: unsafe extern "win64" fn(*const u8) -> u8 = std::mem::transmute(base + FN_RESIDENT);
            f(key.as_ptr())
        }
    }

    /// DirectEquipItem 0x19E4E60(ped, key, mode, null list, delegate, delegate) -> 0 when refused. Mode 1 = additive.
    pub fn equip(base: usize, ped: usize, key: &[u8; 12], mode: u8) -> u8 {
        let (a, b) = (Block32([0; 32]), Block32([0; 32]));
        // SAFETY: see the module contract; `ped` is the live player CPed the caller just re-read.
        unsafe {
            let f: unsafe extern "win64" fn(usize, *const u8, u8, *const u8, *const u8, *const u8) -> u8 = std::mem::transmute(base + FN_EQUIP);
            f(ped, key.as_ptr(), mode, std::ptr::null(), a.0.as_ptr(), b.0.as_ptr())
        }
    }

    /// RemoveMetaPedItem 0x19E50C0(entity id, item, hide).
    pub fn remove(base: usize, ent: u32, item: u32, hide: u32) {
        // SAFETY: see the module contract.
        unsafe {
            let f: unsafe extern "win64" fn(u32, u32, u32) = std::mem::transmute(base + FN_REMOVE);
            f(ent, item, hide);
        }
    }
}
