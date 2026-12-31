//! Pure configuration, detection, and message-routing logic for TrueKeys coexistence.
//!
//! Boundary facts (call-site RVAs, routine prologues, image size, keyboard buffer RVA, and
//! cursor-sync message ID) are verified against the supported 1.0.2.1 `game_scarlett_master.exe`
//! binary and cross-checked with FiveNine/truekeys (GPL-3.0). No TrueKeys code is copied.

/// Render config key (`villain-wear-render.txt`): `truekeys_compat = on|off`, default `on`.
pub const KEY: &str = "truekeys_compat";

/// `SizeOfImage` of the stock 1.0.2.1 `game_scarlett_master.exe` PE header.
/// Callers with a return address outside `[base, base + STOCK_IMAGE_SIZE)` are external modules
/// (standalone DLLs, native `.so` mods, or patched sections appended past the stock image).
pub const STOCK_IMAGE_SIZE: usize = 0x0B06_D000;

/// Title input-update routine (`void input_update()`); polls devices into `RVA_KEYBOARD_STATE`.
pub const RVA_INPUT_UPDATE: usize = 0x041C_B8E0;
/// `push rsi; sub rsp, 0x20` (5 bytes, position-independent).
pub const PROLOGUE_INPUT_UPDATE: [u8; 5] = [0x56, 0x48, 0x83, 0xEC, 0x20];

/// Title input-queue push routine (`void push_key(queue, *const RawEvent)`).
pub const RVA_PUSH_KEY: usize = 0x041C_94D0;
/// `push rsi; push rdi; push rbx; sub rsp, 0x20` (7 bytes, position-independent).
pub const PROLOGUE_PUSH_KEY: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20];
/// `RawEvent::flags` offset (+4 bytes) and values: 7 = press, 11 = release.
pub const PUSH_KEY_FLAGS_OFF: usize = 4;
pub const PUSH_KEY_FLAG_PRESS: u32 = 7;
pub const PUSH_KEY_FLAG_RELEASE: u32 = 11;

/// Title weapon equip routine (`u32 equip(equipped, guid, slot, options)`).
pub const RVA_EQUIP: usize = 0x0053_32F0;
/// `push r15; push r14; push rsi; push rdi; push rbx` (7 bytes, position-independent).
pub const PROLOGUE_EQUIP: [u8; 7] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53];

/// Gameplay camera relative heading / pitch request routines (`void set(angle, rate, flag)`).
pub const RVA_HEADING_SET: usize = 0x0422_CE20;
pub const RVA_PITCH_SET: usize = 0x0422_CFC0;
/// `push rbx; sub rsp, 0x40` (5 bytes, position-independent; identical on both routines).
pub const PROLOGUE_CAM_SET: [u8; 5] = [0x53, 0x48, 0x83, 0xEC, 0x40];

/// Stock action-row read routine and the two call sites TrueKeys redirects (`row_thunk_now` / `row_thunk_prev`).
pub const RVA_ACTION_ROW_READ: usize = 0x04DB_8680;
pub const RVA_ROW_CUR: usize = 0x04DB_8656;
pub const RVA_ROW_PREV: usize = 0x0501_BD26;

/// Stock camera look-pull routine (`u64 look_pull(block, flag)`) and its two consumer call sites.
pub const RVA_LOOK_PULL: usize = 0x00E4_E3D0;
pub const RVA_LOOK_PULL_CALLS: [usize; 2] = [0x0322_0CD3, 0x0420_A142];
/// Look-input flag fields stamped by TrueKeys after adding mouse deltas (`+0x8C..+0x95`).
pub const LOOK_FLAGS_OFF: usize = 0x8C;
pub const LOOK_FLAGS_LEN: usize = 9;

/// Title keyboard state double-buffer (`2 * 256` bytes) read by TrueKeys's per-frame step.
pub const RVA_KEYBOARD_STATE: usize = 0x09AB_17E8;
pub const KEYBOARD_STATE_LEN: usize = 512;

/// Win32 cursor-sync message (`WM_APP + 0x174B`) posted by TrueKeys's game thread to its window subclass.
pub const WM_APP_SYNC_CURSOR: u32 = 0x8000 + 0x174B;

const WM_ACTIVATE: u32 = 0x0006;
const WM_SETFOCUS: u32 = 0x0007;
const WM_KILLFOCUS: u32 = 0x0008;
const WM_ACTIVATEAPP: u32 = 0x001C;
const WM_NCDESTROY: u32 = 0x0082;

/// Parses `truekeys_compat = on|off` from `villain-wear-render.txt` (default `true`).
/// Unknown values keep the current setting and return a warning for the log.
pub fn parse_config(cfg: &str) -> (bool, Option<String>) {
    let mut enabled = true;
    let mut warn = None;
    for raw in cfg.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        if !k.trim().eq_ignore_ascii_case(KEY) {
            continue;
        }
        let val = v.trim();
        match val.to_ascii_lowercase().as_str() {
            "on" | "1" | "true" | "yes" => enabled = true,
            "off" | "0" | "false" | "no" => enabled = false,
            _ => {
                warn = Some(format!(
                    "truekeys_compat: unknown value `{val}` (expected on/off); keeping {}",
                    if enabled { "on" } else { "off" }
                ));
            }
        }
    }
    (enabled, warn)
}

/// Decodes the absolute destination of a 5-byte `call rel32` (`E8 <i32>`) at `site`.
pub fn call_rel32_target(bytes: &[u8], site: usize) -> Option<usize> {
    if bytes.len() < 5 || bytes[0] != 0xE8 {
        return None;
    }
    let rel = i32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
    let dest = (site as i64).checked_add(5)?.checked_add(i64::from(rel))?;
    usize::try_from(dest).ok().filter(|&a| a >= 0x1_0000)
}

/// Returns `Some(target)` when `bytes` at `site` is a `call rel32` redirected away from `stock_target`
/// and not pointing into our own hook code.
pub fn redirected_call_target(bytes: &[u8], site: usize, stock_target: usize, is_ours: bool) -> Option<usize> {
    let target = call_rel32_target(bytes, site)?;
    (target != stock_target && !is_ours).then_some(target)
}

/// TrueKeys is considered active once both action-row call sites OR both camera look-pull call sites
/// have been redirected away from their stock title targets (TrueKeys patches these synchronously in
/// `start()` after completing its own prologue checks on `EQUIP`, `HEADING_SET`, and `PITCH_SET`).
pub fn is_truekeys_detected(
    row_cur: Option<usize>,
    row_prev: Option<usize>,
    look0: Option<usize>,
    look1: Option<usize>,
) -> bool {
    (row_cur.is_some() && row_prev.is_some()) || (look0.is_some() && look1.is_some())
}

/// Whether `push_key` (`0x041C_94D0`) should be refused while Villain Wear owns focus.
/// Blocks key presses (`flags == 7`) and always allows releases (`flags == 11`) so nothing sticks down.
pub fn should_block_push_key(muted: bool, flags: u32) -> bool {
    muted && flags == PUSH_KEY_FLAG_PRESS
}

/// Whether an entry call to `EQUIP`, `HEADING_SET`, or `PITCH_SET` should be refused.
/// Only blocks external callers (return address outside `[base, base + STOCK_IMAGE_SIZE)`) while muted;
/// title/NPC calls inside the stock image always pass through.
pub fn should_block_external_call(muted: bool, ret_addr: usize, base: usize) -> bool {
    if !muted || base == 0 {
        return false;
    }
    let end = base.saturating_add(STOCK_IMAGE_SIZE);
    ret_addr < base || ret_addr >= end
}

/// Whether a window message is TrueKeys's private cursor-sync ping (`WM_APP + 0x174B`).
pub fn is_truekeys_sync_cursor_msg(msg: u32) -> bool {
    msg == WM_APP_SYNC_CURSOR
}

/// Whether a window message is a focus-loss notification that a front WndProc (such as TrueKeys's
/// `wheel_wndproc`) should still observe while Villain Wear is open so it releases cursor confinement
/// and stops raw-input accumulation on Alt-Tab.
pub fn is_focus_loss_msg(msg: u32, wparam: usize) -> bool {
    match msg {
        WM_KILLFOCUS => true,
        WM_ACTIVATEAPP => wparam == 0,
        WM_ACTIVATE => (wparam & 0xFFFF) == 0,
        _ => false,
    }
}

/// Whether a window message is a focus-gain notification withheld from TrueKeys's front WndProc while
/// Villain Wear is open (replayed cleanly on close if the title window is still in the foreground).
pub fn is_focus_gain_msg(msg: u32, wparam: usize) -> bool {
    match msg {
        WM_SETFOCUS => true,
        WM_ACTIVATEAPP => wparam != 0,
        WM_ACTIVATE => (wparam & 0xFFFF) != 0,
        _ => false,
    }
}

/// True when (`hwnd`, `msg`) is the message being forwarded coming back through the front procedure's chain. It comes
/// back once, so it is cleared: the same message sent again while it is handled is a new one.
pub fn take_reentry(forwarding: &std::cell::Cell<Option<(usize, u32)>>, hwnd: usize, msg: u32) -> bool {
    let back = forwarding.get() == Some((hwnd, msg));
    if back {
        forwarding.set(None);
    }
    back
}

/// Decides whether `h_window_proc` should forward `msg` through `FRONT_PREV_WNDPROC` (a subclass placed
/// in front of ours, e.g. TrueKeys's `wheel_wndproc`) or route straight to `PREV_WNDPROC`.
///
/// While Villain Wear is open and TrueKeys is detected, ordinary messages (`WM_MOUSEMOVE`, `WM_PAINT`,
/// `WM_NCHITTEST`, etc.) bypass `FRONT_PREV_WNDPROC` so TrueKeys's `confine::after` cannot re-pin or
/// hide the cursor on every message. Focus-loss and window-destruction messages still reach it.
pub fn should_forward_to_front_wndproc(open: bool, truekeys_detected: bool, msg: u32, wparam: usize) -> bool {
    if !open || !truekeys_detected {
        return true;
    }
    msg == WM_NCDESTROY || is_focus_loss_msg(msg, wparam)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_forwarded_message_counts_as_coming_back() {
        let c = std::cell::Cell::new(Some((7, WM_ACTIVATE)));
        assert!(!take_reentry(&c, 7, WM_SETFOCUS), "sent while WM_ACTIVATE is handled");
        assert!(!take_reentry(&c, 8, WM_ACTIVATE), "another window's");
        assert!(take_reentry(&c, 7, WM_ACTIVATE));
        assert!(!take_reentry(&c, 7, WM_ACTIVATE), "comes back once");
    }

    #[test]
    fn parse_config_defaults_on_and_handles_toggles_and_typos() {
        assert_eq!(parse_config(""), (true, None));
        assert_eq!(parse_config("# truekeys_compat = off\n"), (true, None));
        for off in [
            "truekeys_compat = off",
            "TRUEKEYS_COMPAT = FALSE",
            "truekeys_compat=0",
            "truekeys_compat = no # comment",
        ] {
            assert_eq!(parse_config(off), (false, None), "{off}");
        }
        assert_eq!(parse_config("truekeys_compat = off\ntruekeys_compat = on\n"), (true, None));
        let (en, warn) = parse_config("truekeys_compat = maybe\n");
        assert!(en);
        assert!(warn.is_some());
        let (en, warn) = parse_config("truekeys_compat = off\ntruekeys_compat = bog\n");
        assert!(!en);
        assert!(warn.is_some());
    }

    #[test]
    fn call_rel32_decodes_positive_and_negative_offsets() {
        // 0x14000_0000 + 0x04DB_8656: stock `e8 25 00 00 00` -> +0x04DB_8680
        let base = 0x1_4000_0000usize;
        let site = base + RVA_ROW_CUR;
        let stock = base + RVA_ACTION_ROW_READ;
        let stock_bytes = [0xE8, 0x25, 0x00, 0x00, 0x00];
        assert_eq!(call_rel32_target(&stock_bytes, site), Some(stock));
        assert_eq!(redirected_call_target(&stock_bytes, site, stock, false), None);

        // 0x14000_0000 + 0x0501_BD26: stock `e8 55 c9 d9 ff` -> +0x04DB_8680 (negative rel32)
        let prev_site = base + RVA_ROW_PREV;
        let prev_stock_bytes = [0xE8, 0x55, 0xC9, 0xD9, 0xFF];
        assert_eq!(call_rel32_target(&prev_stock_bytes, prev_site), Some(stock));
        assert_eq!(redirected_call_target(&prev_stock_bytes, prev_site, stock, false), None);

        // Redirected call to a foreign stub
        let foreign_target = base + 0x0B08_0000;
        let rel = (foreign_target as i64 - (site as i64 + 5)) as i32;
        let mut hooked = [0xE8, 0, 0, 0, 0];
        hooked[1..5].copy_from_slice(&rel.to_le_bytes());
        assert_eq!(redirected_call_target(&hooked, site, stock, false), Some(foreign_target));
        assert_eq!(redirected_call_target(&hooked, site, stock, true), None);

        // Non-call opcode rejected
        assert_eq!(call_rel32_target(&[0xE9, 0x25, 0x00, 0x00, 0x00], site), None);
    }

    #[test]
    fn detection_requires_complete_row_or_look_pair() {
        assert!(!is_truekeys_detected(None, None, None, None));
        assert!(!is_truekeys_detected(Some(0x20000), None, None, None));
        assert!(!is_truekeys_detected(None, Some(0x20000), Some(0x30000), None));
        assert!(is_truekeys_detected(Some(0x20000), Some(0x20010), None, None));
        assert!(is_truekeys_detected(None, None, Some(0x30000), Some(0x30010)));
        assert!(is_truekeys_detected(Some(0x20000), Some(0x20010), Some(0x30000), Some(0x30010)));
    }

    #[test]
    fn push_key_blocks_only_presses_while_muted() {
        assert!(!should_block_push_key(false, PUSH_KEY_FLAG_PRESS));
        assert!(!should_block_push_key(false, PUSH_KEY_FLAG_RELEASE));
        assert!(should_block_push_key(true, PUSH_KEY_FLAG_PRESS));
        assert!(!should_block_push_key(true, PUSH_KEY_FLAG_RELEASE));
        assert!(!should_block_push_key(true, 0));
    }

    #[test]
    fn external_call_filter_allows_title_and_blocks_dll_and_appended_sections() {
        let base = 0x1_4000_0000usize;
        // Title code inside stock image always allowed
        assert!(!should_block_external_call(true, base + 0x1234, base));
        assert!(!should_block_external_call(true, base + STOCK_IMAGE_SIZE - 1, base));
        // Appended `.tkeys` section at or past STOCK_IMAGE_SIZE blocked when muted
        assert!(should_block_external_call(true, base + STOCK_IMAGE_SIZE, base));
        assert!(should_block_external_call(true, base + STOCK_IMAGE_SIZE + 0x4000, base));
        // Standalone DLL / native `.so` below or above image blocked when muted
        assert!(should_block_external_call(true, 0x7FF8_1234_0000, base));
        assert!(should_block_external_call(true, 0x0001_0000, base));
        // Never blocked when unmuted or base unknown
        assert!(!should_block_external_call(false, 0x7FF8_1234_0000, base));
        assert!(!should_block_external_call(true, 0x7FF8_1234_0000, 0));
    }

    #[test]
    fn front_wndproc_routing_bypasses_normal_messages_only_while_open_with_truekeys() {
        assert!(is_truekeys_sync_cursor_msg(0x974B));
        assert!(!is_truekeys_sync_cursor_msg(0x0200));

        // Closed or TrueKeys absent: always forward to front WndProc
        assert!(should_forward_to_front_wndproc(false, true, 0x0200, 0));
        assert!(should_forward_to_front_wndproc(true, false, 0x0200, 0));

        // Open + TrueKeys present: bypass normal messages (`WM_MOUSEMOVE`, `WM_PAINT`, `WM_NCHITTEST`, `WM_SETFOCUS`)
        for msg in [0x0200u32, 0x000F, 0x0084, WM_SETFOCUS, 0x0231, 0x0232] {
            assert!(!should_forward_to_front_wndproc(true, true, msg, 0), "msg {msg:#x}");
        }
        assert!(!should_forward_to_front_wndproc(true, true, WM_ACTIVATE, 1));
        assert!(!should_forward_to_front_wndproc(true, true, WM_ACTIVATEAPP, 1));

        // Focus-loss and destroy still reach front WndProc
        assert!(should_forward_to_front_wndproc(true, true, WM_KILLFOCUS, 0));
        assert!(should_forward_to_front_wndproc(true, true, WM_ACTIVATE, 0));
        assert!(should_forward_to_front_wndproc(true, true, WM_ACTIVATEAPP, 0));
        assert!(should_forward_to_front_wndproc(true, true, WM_NCDESTROY, 0));

        assert!(is_focus_gain_msg(WM_SETFOCUS, 0));
        assert!(is_focus_gain_msg(WM_ACTIVATE, 1));
        assert!(is_focus_gain_msg(WM_ACTIVATEAPP, 1));
        assert!(!is_focus_gain_msg(WM_ACTIVATE, 0));
        assert!(!is_focus_gain_msg(WM_KILLFOCUS, 0));
    }
}
