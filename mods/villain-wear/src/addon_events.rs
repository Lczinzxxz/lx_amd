//! Add-on registration over PengVIn's cross-mod event bus (the PengVIn side of `addon_host`): an add-on mod posts
//! `villain_wear:register_addon` with its init function, and a 2-hop startup barrier lets every add-on register,
//! whatever the load order, before the catalog and UI start.

use std::path::PathBuf;
use std::sync::atomic::AtomicU64;

use crate::addon_host::{init_registered_addons, register_addon, WearAddonInitFn};

static ADDON_EVENT_HANDLE: AtomicU64 = AtomicU64::new(0);
static BARRIER_EVENT_HANDLE: AtomicU64 = AtomicU64::new(0);

/// Unescapes a JSON string literal starting right after its opening `"` and returns
/// `(unescaped_text, rest_after_closing_quote)`.
fn parse_json_string(mut s: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some((out, chars.as_str())),
            '\\' => {
                let esc = chars.next()?;
                match esc {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'b' => out.push('\u{0008}'),
                    'f' => out.push('\u{000C}'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'u' => {
                        let hex: String = chars.by_ref().take(4).collect();
                        if hex.len() != 4 {
                            return None;
                        }
                        let code = u32::from_str_radix(&hex, 16).ok()?;
                        out.push(char::from_u32(code)?);
                    }
                    _ => return None,
                }
            }
            other => out.push(other),
        }
        s = chars.as_str();
    }
    let _ = s;
    None
}

fn parse_addr(raw: &str) -> Option<usize> {
    let t = raw.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        usize::from_str_radix(hex, 16).ok().filter(|&v| v != 0)
    } else {
        usize::from_str_radix(t, 16)
            .or_else(|_| t.parse::<usize>())
            .ok()
            .filter(|&v| v != 0)
    }
}

/// Parses a `"villain_wear:register_addon"` event payload into `(init_fn_addr, addon_dir)`.
///
/// Supported JSON formats (required by the host event bus):
/// - Object (recommended): `{"init":"0x7f...","dir":"/path/to/addon"}` (or numeric `"init":12345`)
/// - String: `"0x7f...\t/path/to/addon"`
/// Also accepts raw `"0x7f...\t/path/to/addon"` for direct callers.
pub(crate) fn parse_addon_event_payload(payload: &str) -> Option<(usize, PathBuf)> {
    let trimmed = payload.trim();
    if let Some(inner) = trimmed.strip_prefix('"') {
        let (decoded, rest) = parse_json_string(inner)?;
        if !rest.trim().is_empty() {
            return None;
        }
        let (fn_str, dir_str) = decoded.split_once('\t')?;
        return Some((parse_addr(fn_str)?, PathBuf::from(dir_str.trim())));
    }
    if let Some(mut rest) = trimmed.strip_prefix('{') {
        let mut init_addr: Option<usize> = None;
        let mut dir = PathBuf::new();
        loop {
            rest = rest.trim_start();
            if let Some(after) = rest.strip_prefix('}') {
                if !after.trim().is_empty() {
                    return None;
                }
                break;
            }
            let key_inner = rest.strip_prefix('"')?;
            let (key, after_key) = parse_json_string(key_inner)?;
            rest = after_key.trim_start().strip_prefix(':')?.trim_start();
            if let Some(val_inner) = rest.strip_prefix('"') {
                let (val, after_val) = parse_json_string(val_inner)?;
                match key.as_str() {
                    "init" => init_addr = parse_addr(&val),
                    "dir" => dir = PathBuf::from(val.trim()),
                    _ => {}
                }
                rest = after_val.trim_start();
            } else {
                let end = rest
                    .find(|c: char| matches!(c, ',' | '}' | ' ' | '\t' | '\r' | '\n'))
                    .unwrap_or(rest.len());
                let token = &rest[..end];
                if key == "init" {
                    init_addr = token.parse::<usize>().ok().filter(|&v| v != 0);
                }
                rest = rest[end..].trim_start();
            }
            if let Some(after_comma) = rest.strip_prefix(',') {
                rest = after_comma;
            } else if !rest.starts_with('}') {
                return None;
            }
        }
        return Some((init_addr?, dir));
    }
    let (fn_str, dir_str) = trimmed.split_once('\t')?;
    Some((parse_addr(fn_str)?, PathBuf::from(dir_str.trim())))
}

/// Subscribes to `"villain_wear:register_addon"` and `"villain_wear:startup_barrier"` on the
/// host's cross-mod event bus, then emits `"villain_wear:ready"` and a 2-hop startup barrier so
/// add-ons finish registering regardless of load order before catalog/UI startup runs.
///
/// Recommended JSON payload for `"villain_wear:register_addon"`:
/// `{"init":"0x<hex_init_fn_ptr>","dir":"<addon_dir>"}`
pub fn subscribe_events(host: pengvin_mod::Host) {
    unsafe extern "C" fn on_addon_event(
        _user: usize,
        _name: pengvin_mod::Utf8,
        payload: pengvin_mod::Utf8,
    ) {
        let _ = std::panic::catch_unwind(|| {
            let Some(text) = (unsafe { payload.text(8192) }) else {
                return;
            };
            let Some((addr, dir)) = parse_addon_event_payload(text) else {
                return;
            };
            let init_fn: WearAddonInitFn = unsafe { std::mem::transmute(addr) };
            register_addon(dir, init_fn);
            if let Some(data_dir) = crate::data_dir() {
                init_registered_addons(data_dir);
            }
        });
    }
    unsafe extern "C" fn on_startup_barrier(
        _user: usize,
        _name: pengvin_mod::Utf8,
        payload: pengvin_mod::Utf8,
    ) {
        let _ = std::panic::catch_unwind(|| {
            let Some(text) = (unsafe { payload.text(32) }) else {
                return;
            };
            match text.trim() {
                "1" => {
                    if let Some(h) = crate::host() {
                        let _ = h.events().emit("villain_wear:startup_barrier", "2", 0);
                    }
                }
                "2" => {
                    crate::finish_startup_after_addons();
                }
                _ => {}
            }
        });
    }
    if let Some(handle) = host.events().subscribe("villain_wear:register_addon", on_addon_event, 0) {
        ADDON_EVENT_HANDLE.store(handle, std::sync::atomic::Ordering::Release);
    }
    if let Some(handle) =
        host.events().subscribe("villain_wear:startup_barrier", on_startup_barrier, 0)
    {
        BARRIER_EVENT_HANDLE.store(handle, std::sync::atomic::Ordering::Release);
    }
    let _ = host.events().emit(
        "villain_wear:ready",
        "",
        pengvin_mod::events::EVENT_EXCLUDE_SELF,
    );
    let _ = host.events().emit("villain_wear:startup_barrier", "1", 0);
}

pub fn shutdown() {
    let handle = ADDON_EVENT_HANDLE.swap(0, std::sync::atomic::Ordering::AcqRel);
    let barrier = BARRIER_EVENT_HANDLE.swap(0, std::sync::atomic::Ordering::AcqRel);
    if let Some(host) = crate::host() {
        if handle != 0 {
            host.events().unsubscribe(handle);
        }
        if barrier != 0 {
            host.events().unsubscribe(barrier);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_addon_event_payload_accepts_json_object_json_string_and_raw() {
        assert_eq!(
            parse_addon_event_payload(r#"{"init":"0x7f123456","dir":"/mods/NSFWear"}"#),
            Some((0x7f12_3456, PathBuf::from("/mods/NSFWear")))
        );
        assert_eq!(
            parse_addon_event_payload(r#"{"dir":"C:\\mods\\NSFWear","init":4096}"#),
            Some((4096, PathBuf::from(r"C:\mods\NSFWear")))
        );
        assert_eq!(
            parse_addon_event_payload(r#""0xdeadbeef\t/mods/NSFWear""#),
            Some((0xdead_beef, PathBuf::from("/mods/NSFWear")))
        );
        assert_eq!(
            parse_addon_event_payload("0x1234\t/mods/legacy"),
            Some((0x1234, PathBuf::from("/mods/legacy")))
        );
        assert_eq!(parse_addon_event_payload(r#"{"init":"0x0","dir":"/mods/NSFWear"}"#), None);
        assert_eq!(parse_addon_event_payload(r#"{"dir":"/mods/NSFWear"}"#), None);
        assert_eq!(parse_addon_event_payload("invalid"), None);
    }
}
