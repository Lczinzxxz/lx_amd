//! Shared Voice tab state between the UI (`cac-ui`) and host (`villain-wear` `voice_mod.rs`).
//! Nothing here touches disk or the game; the host discovers `VillainVoice` packs and writes the
//! live-reloading INI when the user picks a pack.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceState {
    pub available: bool,
    /// Pack ids in display order; `"default"` (game's own voice) is always first when available.
    pub packs: Vec<String>,
    /// Active pack id (`"default"` or folder/archive name).
    pub active: String,
    /// Short status line (e.g. INI path / reload note).
    pub status: String,
}

impl Default for VoiceState {
    fn default() -> Self {
        Self {
            available: false,
            packs: Vec::new(),
            active: "default".to_string(),
            status: String::new(),
        }
    }
}

static STATE: Mutex<VoiceState> = Mutex::new(VoiceState {
    available: false,
    packs: Vec::new(),
    active: String::new(),
    status: String::new(),
});
static VER: AtomicU64 = AtomicU64::new(0);
static AVAILABLE: AtomicBool = AtomicBool::new(false);
static PENDING: Mutex<Option<String>> = Mutex::new(None);
static RESCAN: AtomicBool = AtomicBool::new(false);

pub fn available() -> bool {
    AVAILABLE.load(Relaxed)
}

pub fn snapshot() -> (VoiceState, u64) {
    let st = STATE.lock().map(|g| g.clone()).unwrap_or_default();
    (st, VER.load(Relaxed))
}

pub fn publish(available: bool, packs: Vec<String>, active: String, status: String) {
    AVAILABLE.store(available, Relaxed);
    let next = VoiceState { available, packs, active, status };
    if let Ok(mut g) = STATE.lock() {
        if *g != next {
            *g = next;
            VER.fetch_add(1, Relaxed);
        }
    }
}

pub fn request_pack(pack: String) {
    if let Ok(mut p) = PENDING.lock() {
        *p = Some(pack.clone());
    }
    if let Ok(mut g) = STATE.lock() {
        if g.active != pack {
            g.active = pack;
            VER.fetch_add(1, Relaxed);
        }
    }
}

pub fn take_pending() -> Option<String> {
    PENDING.lock().ok().and_then(|mut p| p.take())
}

pub fn request_rescan() {
    RESCAN.store(true, Relaxed);
}

pub fn take_rescan() -> bool {
    RESCAN.swap(false, Relaxed)
}

/// Human-friendly display label for a pack id.
pub fn display_label(id: &str) -> String {
    if id.eq_ignore_ascii_case("default") || id.is_empty() {
        return "Default (Game Voice / Off)".to_string();
    }
    let mut out = String::with_capacity(id.len());
    let mut cap = true;
    for ch in id.chars() {
        if ch == '_' || ch == '-' {
            out.push(' ');
            cap = true;
        } else if cap {
            for u in ch.to_uppercase() {
                out.push(u);
            }
            cap = false;
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_label_formats_default_and_pack_names() {
        assert_eq!(display_label("default"), "Default (Game Voice / Off)");
        assert_eq!(display_label("vicki"), "Vicki");
        assert_eq!(display_label("raul_poc"), "Raul Poc");
    }

    #[test]
    fn request_pack_updates_active_and_queues_pending() {
        publish(true, vec!["default".into(), "vicki".into()], "vicki".into(), String::new());
        request_pack("default".into());
        assert_eq!(take_pending().as_deref(), Some("default"));
        assert_eq!(take_pending(), None);
        assert_eq!(snapshot().0.active, "default");
    }
}
