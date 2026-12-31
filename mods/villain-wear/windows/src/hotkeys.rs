//! The Windows side of the hotkey interface (PengVIn: src/hotkeys.rs, the Hotkey Editor's rebindable actions). On
//! Windows the keys come from `villain-wear-render.txt` (`studio_key`, `studio_pad`, `compare_key`, `section_cam_key`,
//! `focus_key`, `save_key`; parsed and validated in `cac_core::hotkey_cfg`). The defaults are the old fixed keys: F3 or
//! RB + D-pad Left opens the studio, C holds the compare view, Numpad * toggles the section camera, V moves the
//! focus, backslash saves (Shift + backslash wears). The menu's Settings page (Keys) rebinds them
//! live. Focus, Save and Wear stay keymap keys.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU32};

use cac_core::anim_wheel::PadChord;
use cac_core::hotkey_cfg::{self, Hotkeys};
use cac_input_pure::InputSink;
use cac_ui::app::PadButton;

pub const ACT_SECTION_CAM: u32 = 1 << 0;
pub const ACT_CYCLE_FOCUS: u32 = 1 << 1;
pub const ACT_SAVE_LOOK: u32 = 1 << 2;
pub const ACT_WEAR_LOOK: u32 = 1 << 3;

/// Focus, Save and Wear come as keymap keys here (PengVIn: host actions).
pub const HOST_ACTIONS: bool = false;

static PENDING: AtomicU32 = AtomicU32::new(0);
static COMPARE: AtomicBool = AtomicBool::new(false);

fn keys() -> Hotkeys {
    crate::key_binds::hotkeys()
}

/// Mod load: reads the keys from the config text; a bad value is logged and its default kept.
pub fn configure(cfg: &str) {
    for w in crate::key_binds::install(cfg) {
        crate::log(&format!("hotkeys: {w}"));
    }
    let h = keys();
    crate::log(&format!(
        "hotkeys: {}; compare {}, section camera {}, focus {}, save {}",
        h.open_hint(),
        hotkey_cfg::pretty_key(h.compare_key),
        hotkey_cfg::pretty_key(h.section_cam_key),
        hotkey_cfg::pretty_key(h.focus_key),
        hotkey_cfg::pretty_key(h.save_key)
    ));
}

/// Puts the open key and the pad chord on the input sink (before the hooks run).
pub fn apply_sink(sink: &InputSink) {
    let h = keys();
    sink.set_open_key(h.studio_key.map_or(0, u32::from));
    match h.studio_pad {
        Some(c) => sink.set_chord(c.first, c.mask),
        None => sink.set_chord(0, 0),
    }
}

/// A key as the shared keymap knows it: the configured focus / save keys read as V / backslash.
pub fn remap_vk(vk: u16) -> u16 {
    keys().remap_vk(vk)
}

/// A key from the overlay's input: the compare key holds the compare view; the section camera key is taken on the
/// next frame.
pub fn on_key(vk: u16, down: bool) {
    let h = keys();
    if vk == h.compare_key {
        COMPARE.store(down, Relaxed);
    }
    if down && vk == h.section_cam_key {
        PENDING.fetch_or(ACT_SECTION_CAM, Relaxed);
    }
}

/// The title's window is not in front: the compare key's release went to another program.
pub fn forget_held() {
    COMPARE.store(false, Relaxed);
}

pub fn take_pending_actions() -> u32 {
    PENDING.swap(0, Relaxed)
}

pub fn is_compare_down() -> bool {
    COMPARE.load(Relaxed)
}

/// The studio toggle's binding: always present on Windows (PengVIn: the Hotkey Editor's chords).
pub fn toggle_studio_binding() -> Option<(Option<u16>, Option<PadChord>)> {
    let h = keys();
    Some((h.studio_key, h.studio_pad))
}

/// PengVIn: the Hotkey Editor's keys for the Settings page. None here, every key is the page's own.
pub fn show_host_keys() {}

/// The animation wheel has this key.
pub fn taken(vk: u16) -> bool {
    u8::try_from(vk).is_ok_and(|k| crate::anim_wheel::opener_key_down(&[k]))
}

fn pad_button(bit: u16) -> Option<PadButton> {
    use cac_core::anim_wheel::pad;
    Some(match bit {
        b if b == pad::A => PadButton::A,
        b if b == pad::B => PadButton::B,
        b if b == pad::X => PadButton::X,
        b if b == pad::Y => PadButton::Y,
        b if b == pad::LB => PadButton::Lb,
        b if b == pad::RB => PadButton::Rb,
        b if b == pad::L3 => PadButton::Ls,
        b if b == pad::R3 => PadButton::Rs,
        b if b == pad::BACK => PadButton::View,
        b if b == pad::START => PadButton::Menu,
        b if b == pad::UP => PadButton::Up,
        b if b == pad::DOWN => PadButton::Down,
        b if b == pad::LEFT => PadButton::Left,
        b if b == pad::RIGHT => PadButton::Right,
        _ => return None,
    })
}

/// The hint bar's Close entry for the studio toggle: its key, and its pad chord in press order.
pub fn toggle_studio_hint((key, pad): (Option<u16>, Option<PadChord>)) -> (Option<String>, Vec<PadButton>) {
    let key = key.map(hotkey_cfg::pretty_key);
    let pad = pad.map(|c| hotkey_cfg::pad_bits_in_order(c).into_iter().filter_map(pad_button).collect()).unwrap_or_default();
    (key, pad)
}

/// The overlay's start line: how the studio opens.
pub fn open_hint() -> String {
    keys().open_hint()
}

/// Mod load (anim_wheel::configure): no Hotkey Editor on Windows; the wheel keeps its config's key and pad chord.
pub fn register_anim_wheel(_wheel: Option<cac_core::anim_wheel::Config>) {}

/// The wheel's input from a Hotkey Editor binding: none on Windows (the config's key and chord are read instead).
pub fn anim_wheel_input(_buttons: u16) -> Option<(bool, u16, bool, bool)> {
    None
}

/// The wheel's binding as text: none on Windows (the hint shows the config's key and chord).
pub fn format_anim_wheel_binding() -> Option<String> {
    None
}

/// A wheel press from the Hotkey Editor: none on Windows.
pub fn take_anim_wheel_pressed() -> bool {
    false
}
