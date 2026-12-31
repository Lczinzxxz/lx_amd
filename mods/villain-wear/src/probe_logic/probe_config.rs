use super::*;

// ------------------------------------------------------------------------------------------------ config

/// Parsed probe switches and parameters. Defaults are what an absent line means.
#[derive(Clone, Debug, PartialEq)]
pub struct ProbeConfig {
    pub e0: bool,
    /// Frames between E0 rounds.
    pub e0_every: u32,
    /// Rounds to run (0 = no limit; the log line budget still applies).
    pub e0_rounds: u32,
    /// Item list file beside the DLL; the built-in list is used when it is missing.
    pub items_file: String,
    pub hat: bool,
    pub hat_item: Option<u32>,
    /// 0 = the item's default variation (BuildItemKey writes 0x44E21C90).
    pub hat_pack: u32,
    /// The gate requires this player model key.
    pub hat_model: u64,
    /// The protagonist the game loads varies between launches (owner 2026-12-10): when the player is `hat_alt_model`
    /// the machine uses `hat_alt_item` instead, decided before any game call (`probe_hat_alt_item`/`_model`).
    pub hat_alt_item: Option<u32>,
    pub hat_alt_model: Option<u64>,
    /// `probe_capture = on`: ask the host capture folder (`probe_capture_dir`) for frame pictures around the hat:
    /// before the equip, during the hold, after the restore (capture milestone, 2026-12-10).
    pub capture: bool,
    /// `probe_capture_dir = <path>`: folder where `now` trigger files are written when `probe_capture = on`.
    pub capture_dir: Option<String>,
    /// `probe_scene = on`: the read-only scene watcher (shop stand-in, camera block, studio-shot records; experiments
    /// BW and BV-E0, owner approval 2026-12-10). Reads only: no game call, no write.
    pub scene: bool,
    /// `probe_takeover = on` (needs probe_scene): the wardrobe takeover. While a same-model stand-in stands within
    /// `TAKEOVER_RADIUS_M` of the player (the home wardrobe's preview copy), it is dressed with `takeover_items`, one at a
    /// time, `takeover_cycle_s` each. Only the stand-in is ever called on; the player is never a target.
    pub takeover: bool,
    /// `preview_copy = on` (needs probe_takeover and VISE with plugins/villain-wear.asi): while the menu is open a copy of
    /// the player stands in their place (Modmee method, findings/CA) and is the takeover's stand-in; the player is hidden.
    pub preview_copy: bool,
    /// `preview_dress = collection` (default) or `pieces`: the preview copy is dressed by one outfit collection per look
    /// through VISE (findings/CL-collection-dressing.md), or piece by piece with DirectEquipItem as before.
    pub dress_collection: bool,
    /// `preview_dress_single = on|off` (default on, owner 12-12: "only applying the current item/removing whatever the
    /// current item replaces, not recreating the entire model every time"): with whole-outfit dressing, a change after
    /// the first dress puts on / takes off only the pieces that differ (`single_plan`); whole outfits stay for the first
    /// dress, Reset, whole-look previews, the parlor copy and as fallback. Off: every change is a whole outfit.
    pub dress_single: bool,
    /// `model_swap = on` (needs VISE): the model list's Apply becomes that model where you stand (Kerosene method).
    pub model_swap: bool,
    /// `section_cam = on` (needs preview_copy): the camera frames the body part of the open section (Modmee method).
    pub section_cam: bool,
    /// `noon = on`: the clock is held at 12:00 while the studio is open, and put back when it closes.
    pub noon: bool,
    pub takeover_items: Vec<u32>,
    pub takeover_cycle_s: u32,
    pub settle_s: u32,
    pub wait_s: u32,
    pub resident_s: u32,
    pub verify_s: u32,
    /// `None` = forever (E-SAVE).
    pub hold_s: Option<u32>,
    pub grace_s: u32,
    pub restore_wait_s: u32,
    /// RequestAsset's third argument (Kerosene 0, Menyoo 0x1d; meaning not investigated, A-wardrobe s2).
    pub request_flag: u32,
    /// key[10] LOD mask (Kerosene 0x0F).
    pub lod: u8,
    /// One forced autosave once the hat is held (only with `probe_hat = on` and `probe_hat_hold = forever`).
    pub force_save: bool,
    pub force_delay_s: u32,
    pub force_wait_s: u32,
    pub force_timeout_s: u32,
}

impl Default for ProbeConfig {
    fn default() -> Self {
        ProbeConfig {
            e0: false,
            e0_every: 600,
            e0_rounds: 6,
            items_file: "villain-wear-probe-items.txt".into(),
            hat: false,
            hat_item: None,
            hat_pack: 0,
            hat_model: LUCIA_KEY,
            hat_alt_item: None,
            hat_alt_model: None,
            capture: false,
            capture_dir: None,
            scene: false,
            takeover: false,
            preview_copy: false,
            dress_collection: true,
            dress_single: true,
            model_swap: false,
            section_cam: false,
            noon: false,
            takeover_items: DEFAULT_TAKEOVER_ITEMS.to_vec(),
            takeover_cycle_s: 8,
            settle_s: 30,
            wait_s: 900,
            resident_s: 10,
            verify_s: 10,
            hold_s: Some(30),
            grace_s: 6,
            restore_wait_s: 120,
            request_flag: 0,
            lod: 0x0f,
            force_save: false,
            force_delay_s: 5,
            force_wait_s: 120,
            force_timeout_s: 120,
        }
    }
}

/// `key = value` (last line wins, `#` starts a comment, key case-insensitive), as `wears_logic::parse_value`, but the value
/// is kept as written (trimmed).
pub fn config_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut out = None;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        if k.trim().eq_ignore_ascii_case(key) {
            out = Some(v.trim());
        }
    }
    out
}

/// `0x...` or plain hex digits (an item id is always hex, as in the catalogs), or decimal with a `d` prefix? No: hex only.
pub fn parse_hex_u64(v: &str) -> Option<u64> {
    let t = v.trim();
    let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    if t.is_empty() || t.len() > 16 {
        return None;
    }
    u64::from_str_radix(t, 16).ok()
}

pub fn parse_hex_u32(v: &str) -> Option<u32> {
    parse_hex_u64(v).and_then(|x| u32::try_from(x).ok())
}

impl ProbeConfig {
    /// Parses the config text. Out-of-range or malformed values keep the default and add a warning.
    pub fn parse(text: &str) -> (ProbeConfig, Vec<String>) {
        let mut c = ProbeConfig::default();
        let mut warn = Vec::new();
        let flag = |k: &str| config_value(text, k).is_some_and(|v| v.eq_ignore_ascii_case("on"));
        c.e0 = flag("probe_e0");
        c.hat = flag("probe_hat");
        let mut num = |k: &str, lo: u32, hi: u32, slot: &mut u32| {
            if let Some(v) = config_value(text, k) {
                match v.parse::<u32>() {
                    Ok(n) if (lo..=hi).contains(&n) => *slot = n,
                    _ => warn.push(format!("{k}={v} is not a number in {lo}..={hi}; default {slot} kept")),
                }
            }
        };
        num("probe_e0_every", 30, 36_000, &mut c.e0_every);
        num("probe_e0_rounds", 0, 10_000, &mut c.e0_rounds);
        num("probe_hat_settle_s", 1, 3_600, &mut c.settle_s);
        num("probe_hat_wait_s", 10, 36_000, &mut c.wait_s);
        num("probe_hat_resident_s", 1, 120, &mut c.resident_s);
        num("probe_hat_verify_s", 1, 120, &mut c.verify_s);
        num("probe_hat_grace_s", 0, 120, &mut c.grace_s);
        num("probe_hat_restore_wait_s", 1, 3_600, &mut c.restore_wait_s);
        num("probe_force_save_delay_s", 0, 600, &mut c.force_delay_s);
        num("probe_force_save_wait_s", 1, 3_600, &mut c.force_wait_s);
        num("probe_force_save_timeout_s", 5, 3_600, &mut c.force_timeout_s);
        num("takeover_cycle_s", 2, 600, &mut c.takeover_cycle_s);
        if let Some(v) = config_value(text, "probe_e0_items") {
            let ok = !v.is_empty() && v.len() <= 64 && v.chars().all(|ch| ch.is_ascii_alphanumeric() || "-_.".contains(ch)) && !v.starts_with('.');
            if ok {
                c.items_file = v.to_string();
            } else {
                warn.push(format!("probe_e0_items={v} must be a plain file name beside the DLL; default kept"));
            }
        }
        if let Some(v) = config_value(text, "probe_hat_item") {
            match parse_hex_u32(v) {
                Some(x) if x != 0 => c.hat_item = Some(x),
                _ => warn.push(format!("probe_hat_item={v} is not a nonzero hex item id")),
            }
        }
        if let Some(v) = config_value(text, "probe_hat_pack") {
            match parse_hex_u32(v) {
                Some(x) => c.hat_pack = x,
                None => warn.push(format!("probe_hat_pack={v} is not hex; 0 (default variation) kept")),
            }
        }
        if let Some(v) = config_value(text, "probe_hat_model") {
            match parse_hex_u64(v) {
                Some(x) if x != 0 => c.hat_model = x,
                _ => warn.push(format!("probe_hat_model={v} is not a nonzero hex model key; Lucia kept")),
            }
        }
        if let Some(v) = config_value(text, "probe_hat_alt_item") {
            match parse_hex_u32(v) {
                Some(x) if x != 0 => c.hat_alt_item = Some(x),
                _ => warn.push(format!("probe_hat_alt_item={v} is not a nonzero hex item id")),
            }
        }
        if let Some(v) = config_value(text, "probe_hat_alt_model") {
            match parse_hex_u64(v) {
                Some(x) if x != 0 => c.hat_alt_model = Some(x),
                _ => warn.push(format!("probe_hat_alt_model={v} is not a nonzero hex model key")),
            }
        }
        if let Some(v) = config_value(text, "probe_capture") {
            c.capture = matches!(v.to_ascii_lowercase().as_str(), "on" | "1" | "yes" | "true");
        }
        if let Some(v) = config_value(text, "probe_capture_dir") {
            if !v.is_empty() {
                c.capture_dir = Some(v.to_string());
            }
        }
        if let Some(v) = config_value(text, "probe_scene") {
            c.scene = matches!(v.to_ascii_lowercase().as_str(), "on" | "1" | "yes" | "true");
        }
        if let Some(v) = config_value(text, "model_swap") {
            c.model_swap = matches!(v.to_ascii_lowercase().as_str(), "on" | "1" | "yes" | "true");
        }
        if let Some(v) = config_value(text, "noon") {
            c.noon = matches!(v.to_ascii_lowercase().as_str(), "on" | "1" | "yes" | "true");
        }
        if let Some(v) = config_value(text, "section_cam") {
            c.section_cam = matches!(v.to_ascii_lowercase().as_str(), "on" | "1" | "yes" | "true");
        }
        if let Some(v) = config_value(text, "preview_copy") {
            c.preview_copy = matches!(v.to_ascii_lowercase().as_str(), "on" | "1" | "yes" | "true");
        }
        if let Some(v) = config_value(text, "preview_dress") {
            match v.to_ascii_lowercase().as_str() {
                "collection" | "on" => c.dress_collection = true,
                "pieces" | "off" => c.dress_collection = false,
                _ => warn.push(format!("preview_dress={v} must be collection or pieces; collection kept")),
            }
        }
        if let Some(v) = config_value(text, "preview_dress_single") {
            c.dress_single = matches!(v.to_ascii_lowercase().as_str(), "on" | "1" | "yes" | "true");
        }
        if let Some(v) = config_value(text, "probe_takeover") {
            c.takeover = matches!(v.to_ascii_lowercase().as_str(), "on" | "1" | "yes" | "true");
        }
        if let Some(v) = config_value(text, "takeover_items") {
            let ids: Vec<Option<u32>> = v.split(',').map(|t| parse_hex_u32(t).filter(|x| *x != 0)).collect();
            if !ids.is_empty() && ids.len() <= 64 && ids.iter().all(Option::is_some) {
                c.takeover_items = ids.into_iter().flatten().collect();
            } else {
                warn.push(format!("takeover_items={v} must be 1..=64 comma-separated nonzero hex item ids; default kept"));
            }
        }
        if let Some(v) = config_value(text, "probe_hat_hold") {
            if v.eq_ignore_ascii_case("forever") {
                c.hold_s = None;
            } else {
                match v.parse::<u32>() {
                    Ok(n) if (1..=3_600).contains(&n) => c.hold_s = Some(n),
                    _ => warn.push(format!("probe_hat_hold={v} is neither forever nor 1..=3600 seconds; 30 kept")),
                }
            }
        }
        if let Some(v) = config_value(text, "probe_hat_request_flag") {
            match parse_hex_u32(v) {
                Some(x) if x <= 0xff => c.request_flag = x,
                _ => warn.push(format!("probe_hat_request_flag={v} is not hex 0..=ff; 0 kept")),
            }
        }
        if let Some(v) = config_value(text, "probe_hat_lod") {
            match parse_hex_u32(v) {
                Some(x) if (1..=0xff).contains(&x) => c.lod = x as u8,
                _ => warn.push(format!("probe_hat_lod={v} is not hex 1..=ff; 0x0f kept")),
            }
        }
        if config_value(text, "probe_force_save").is_some_and(|v| v.eq_ignore_ascii_case("on")) {
            if c.hat && c.hold_s.is_none() {
                c.force_save = true;
            } else {
                warn.push("probe_force_save=on needs probe_hat=on and probe_hat_hold=forever; it stays off".into());
            }
        }
        (c, warn)
    }

}
