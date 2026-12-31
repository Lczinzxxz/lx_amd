use super::*;
use super::item::{Source, PengBoolItem, PengFloatItem, PengIntItem, SectionVec, action_item, bool_item, float_item, int_item, push_action_title, push_item_to_section, section as open_section};
use crate::pengvin_menu::hook::{hook_inline_n, read64, rva_if_image};
use crate::pengvin_menu::sys;
use pengvin_linux::input::icons::Family as PadFamily;
use pengvin_runtime::mods::{
    active_pad_family, active_pad_label_state, live, ConfigKind, HotkeyDevice, ModConfigRow,
    ModHotkeyRow, ModSettingsSection,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::AtomicU8;

// Dynamic strings, setting IDs, and actions for native mods in Settings -> PengVIn -> Mods.
pub(super) const H_MOD_TEXT_BASE: u32 = 0x505c_0000;
const SID_MOD_CONFIG_BASE: u32 = 0x4000_0000;
const ACT_MOD_BUTTON_BASE: u32 = 0x505d_0000;
const ACT_MOD_HOTKEY_BASE: u32 = 0x505e_0000;
const ACT_MOD_NAV_BACK: u32 = 0x505f_0001;
const ACT_MOD_NAV_CONFLICTS_KEY: u32 = 0x505f_0002;
const ACT_MOD_NAV_CONFLICTS_PAD: u32 = 0x505f_0003;
const ACT_MOD_NAV_OPEN_BASE: u32 = 0x505f_1000;
pub(super) const H_MOD_HOTKEY_TITLE_BASE: u32 = 0x5060_0000;

const HOTKEY_ACTION_MASK: u32 = 0x3fff;
const HOTKEY_TITLE_ALT_BIT: u32 = 0x4000;
const HOTKEY_DEVICE_BIT: u32 = 0x8000;

// `fwuiText` rich-text icon resolver (Series 1.0.2.1): `(mgr, tag_ptr, out_icon_list) -> u8`,
// called at +0x1be3e06 with 3 args (`rcx`/`rdx`/`r8`); `out_icon_list` is initialized at +0x1a680e0
// and consumed by the `Main_Button_%d` spawner at +0x2a52d80.
const FN_PARSE_RICH_ICON_RVA: usize = 0x5b6_c900;
const PARSE_RICH_ICON_HEAD: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54];
const PV_PAD_TAG_PREFIX: &str = "INPUT_PV_PAD_";

static ORIG_PARSE_RICH_ICON: AtomicUsize = AtomicUsize::new(0);

/// Interned dynamic mod text hashes (`H_MOD_TEXT_BASE + index`), kept allocated for the process.
static MOD_TEXTS: Mutex<Vec<&'static [u8]>> = Mutex::new(Vec::new());

static LAST_PAD_LABEL_STATE: AtomicU8 = AtomicU8::new(u8::MAX);
static HAS_HOTKEY_ROWS: AtomicBool = AtomicBool::new(false);

fn pad_family_code(family: PadFamily) -> char {
    match family {
        PadFamily::Xbox => 'X',
        PadFamily::PlayStation => 'P',
        PadFamily::Nintendo => 'N',
        PadFamily::Steam => 'S',
    }
}

fn pad_kind_from_code(code: &str) -> Option<rico::keyboard_events::PadKind> {
    match code {
        "X" => Some(rico::keyboard_events::PadKind::Xbox),
        "P" => Some(rico::keyboard_events::PadKind::PlayStation),
        "N" => Some(rico::keyboard_events::PadKind::Nintendo),
        "S" => Some(rico::keyboard_events::PadKind::Steam),
        _ => None,
    }
}

fn rich_pad_icons_ready() -> bool {
    ORIG_PARSE_RICH_ICON.load(Ordering::Acquire) != 0
}

unsafe extern "win64" fn hk_parse_rich_icon(mgr: usize, tag_ptr: usize, out_icon_list: usize) -> u8 {
    if tag_ptr >= 0x10000
        && out_icon_list >= 0x10000
        && let Some(bytes) = sys::peek(tag_ptr, 32)
    {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        if let Ok(raw) = std::str::from_utf8(&bytes[..end]) {
            let trimmed = raw.strip_prefix('~').unwrap_or(raw);
            let token = trimmed.split('~').next().unwrap_or(trimmed);
            if let Some(rest) = token.strip_prefix(PV_PAD_TAG_PREFIX)
                && let Some((family_code, icon_str)) = rest.split_once('_')
                && let Some(kind) = pad_kind_from_code(family_code)
                && let Ok(base_icon) = icon_str.parse::<u32>()
                && (4..=39).contains(&base_icon)
            {
                let icon_id = pengvin_game::prompts::controller_icon_for(base_icon, kind);
                // SAFETY: `out_icon_list` is a stack-allocated icon-list struct initialized by +0x1a680e0
                // and read by +0x1be3e52/+0x2a52d80: `+0x00` icons[6], `+0x18` count, `+0x1c` kind
                // (5 = input button icon), `+0x20` action ptr (0 = use `Main_Button_%d` directly),
                // `+0x28` sentinel (-1), `+0x2c` modifier flags (0 = plain).
                unsafe {
                    std::ptr::write_volatile(out_icon_list as *mut u32, icon_id);
                    std::ptr::write_volatile((out_icon_list + 0x18) as *mut u32, 1);
                    std::ptr::write_volatile((out_icon_list + 0x1c) as *mut u32, 5);
                    std::ptr::write_volatile((out_icon_list + 0x20) as *mut u64, 0);
                    std::ptr::write_volatile((out_icon_list + 0x28) as *mut u32, u32::MAX);
                    std::ptr::write_volatile((out_icon_list + 0x2c) as *mut u8, 0);
                }
                return 1;
            }
        }
    }
    let orig: extern "win64" fn(usize, usize, usize) -> u8 =
        unsafe { std::mem::transmute(ORIG_PARSE_RICH_ICON.load(Ordering::Acquire)) };
    orig(mgr, tag_ptr, out_icon_list)
}

pub(super) fn install_hooks(base: usize, cave_cursor: &mut usize) {
    hook_inline_n(
        "fwuiText::ParseRichIcon",
        base + FN_PARSE_RICH_ICON_RVA,
        &PARSE_RICH_ICON_HEAD,
        hk_parse_rich_icon as *const () as usize,
        &ORIG_PARSE_RICH_ICON,
        cave_cursor,
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct HotkeySlot {
    action_id: u32,
    device: HotkeyDevice,
}

impl HotkeySlot {
    fn encode_low(self) -> Option<u32> {
        if self.action_id == 0 || self.action_id > HOTKEY_ACTION_MASK {
            return None;
        }
        let dev_bit = match self.device {
            HotkeyDevice::Keyboard => 0,
            HotkeyDevice::Controller => HOTKEY_DEVICE_BIT,
        };
        Some(self.action_id | dev_bit)
    }

    fn decode_low(low: u32) -> Option<Self> {
        let action_id = low & HOTKEY_ACTION_MASK;
        if action_id == 0 {
            return None;
        }
        let device = if (low & HOTKEY_DEVICE_BIT) != 0 {
            HotkeyDevice::Controller
        } else {
            HotkeyDevice::Keyboard
        };
        Some(Self { action_id, device })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum ModsView {
    #[default]
    Root,
    Conflicts(HotkeyDevice),
    Mod(String),
}

struct ModHotkeyRowState {
    slot: HotkeySlot,
    mod_prefix: Option<String>,
    current_cstr: &'static [u8],
    known_cstrs: Vec<&'static [u8]>,
}

static MOD_HOTKEY_CSTRS: Mutex<BTreeMap<(HotkeySlot, String), &'static [u8]>> = Mutex::new(BTreeMap::new());

#[derive(Default)]
struct ModTab {
    view: ModsView,
    order: Vec<String>,
    choices: BTreeMap<u32, Vec<&'static [u8]>>,
    rows: Vec<ModHotkeyRowState>,
    nodes: Vec<HotkeyTitleNode>,
}

fn tab() -> pengvin_probe::MutexGuard<'static, ModTab> {
    static TAB: std::sync::LazyLock<Mutex<ModTab>> = std::sync::LazyLock::new(Mutex::default);
    TAB.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether this file draws the tab on screen: Mods, or Keyboard, whose rows are hotkey rows too.
pub(super) fn draws_tab() -> bool {
    ACTIVE_TAB_ID.load(Ordering::Acquire) == TAB_MODS_ID || keys::shown()
}

fn sections() -> Vec<ModSettingsSection> {
    if keys::shown() {
        return keys::sections();
    }
    live().map(|m| m.settings_sections()).unwrap_or_default()
}

pub(super) fn is_mod_config_sid(sid: u32) -> bool {
    sid >= SID_MOD_CONFIG_BASE
}

pub(super) fn mod_config_id(sid: u32) -> u32 {
    sid - SID_MOD_CONFIG_BASE
}

fn mod_button_action_hash(config_id: u32) -> u32 {
    ACT_MOD_BUTTON_BASE | (config_id & 0xffff)
}

fn mod_button_config_id(action_hash: u32) -> Option<u32> {
    ((action_hash & 0xffff_0000) == ACT_MOD_BUTTON_BASE).then_some(action_hash & 0xffff)
}

fn mod_hotkey_action_hash(slot: HotkeySlot) -> Option<u32> {
    slot.encode_low().map(|low| ACT_MOD_HOTKEY_BASE | low)
}

fn mod_hotkey_action_slot(action_hash: u32) -> Option<HotkeySlot> {
    ((action_hash & 0xffff_0000) == ACT_MOD_HOTKEY_BASE)
        .then(|| HotkeySlot::decode_low(action_hash & 0xffff))
        .flatten()
}

fn mod_hotkey_title_hash(slot: HotkeySlot) -> Option<u32> {
    slot.encode_low().map(|low| H_MOD_HOTKEY_TITLE_BASE | low)
}

fn mod_hotkey_title_slot(hash: u32) -> Option<HotkeySlot> {
    ((hash & 0xffff_0000) == H_MOD_HOTKEY_TITLE_BASE)
        .then(|| HotkeySlot::decode_low((hash & 0xffff) & !HOTKEY_TITLE_ALT_BIT))
        .flatten()
}

/// Allocates a distinct C-string per `(HotkeySlot, text)` pair so two hotkey rows sharing identical
/// formatted text (such as Keyboard `Y` and Controller `Y` for the same action) still have distinct
/// pointers and never leak across repeated menu opens.
fn mod_hotkey_cstr(slot: HotkeySlot, text: &str) -> &'static [u8] {
    let clean = if text.as_bytes().contains(&0) {
        text.replace('\0', "")
    } else {
        text.to_owned()
    };
    let mut cache = MOD_HOTKEY_CSTRS.lock().unwrap_or_else(|e| e.into_inner());
    cache
        .entry((slot, clean.clone()))
        .or_insert_with(|| leak_cstr(clean))
}

pub(super) fn mod_hotkey_title_bytes(hash: u32) -> Option<&'static [u8]> {
    let slot = mod_hotkey_title_slot(hash)?;
    tab().rows.iter().find(|r| r.slot == slot).map(|r| r.current_cstr)
}

pub(super) fn pad_labels_changed() -> bool {
    HAS_HOTKEY_ROWS.load(Ordering::Acquire)
        && LAST_PAD_LABEL_STATE.load(Ordering::Relaxed) != active_pad_label_state()
}

fn mod_nav_open_hash(idx: usize) -> u32 {
    ACT_MOD_NAV_OPEN_BASE | ((idx as u32) & 0x0fff)
}

fn mod_nav_open_index(action_hash: u32) -> Option<usize> {
    ((action_hash & 0xffff_f000) == ACT_MOD_NAV_OPEN_BASE).then_some((action_hash & 0x0fff) as usize)
}

pub(super) fn in_mods_subview() -> bool {
    ACTIVE_TAB_ID.load(Ordering::Acquire) == TAB_MODS_ID
        && !matches!(tab().view, ModsView::Root)
}

pub(super) fn clamp_i64_to_i32(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

fn chinese() -> bool {
    pengvin_core::hud::menu_zh_cn()
}

fn mod_label(text: &str) -> &str {
    if !chinese() {
        return text;
    }
    match text {
        "Conflicts" => "快捷键冲突",
        "Conflicts  —  None" => "无快捷键冲突",
        "No hotkey conflicts detected." => "未检测到快捷键冲突。",
        "Keyboard Conflicts" => "键盘快捷键冲突",
        "Controller Conflicts" => "手柄快捷键冲突",
        "No keyboard hotkey conflicts" => "无键盘快捷键冲突",
        "All keyboard mod hotkeys are conflict-free." => "所有模组的键盘快捷键均无冲突。",
        "No controller hotkey conflicts" => "无手柄快捷键冲突",
        "All controller mod hotkeys are conflict-free." => "所有模组的手柄快捷键均无冲突。",
        "Mods" => "模组",
        "Select to configure this mod." => "选择此项可配置该模组。",
        "Back to Mods" => "返回模组列表",
        "Return to the Mods list (or press Esc / B)." => "返回模组列表，也可按 Esc 或手柄返回键。",
        "Keyboard Hotkeys" => "键盘快捷键",
        "Controller Hotkeys" => "手柄快捷键",
        "Settings" => "设置",
        "lobo claus" => "圣诞企鹅洛博",
        "Lobo Claus" => "圣诞企鹅洛博",
        "They say a snowman near you would do anything for a cookie." => {
            "听说附近有个雪人，为了一块饼干什么都愿意做。"
        }
        "Press a key combo. Esc or Back cancels, Backspace or Delete clears." => {
            "请按下键盘组合键。按 Esc 或手柄返回键取消，按退格键或 Delete 解除绑定。"
        }
        "Press controller button(s). Esc cancels, Backspace or Delete clears." => {
            "请按下手柄按键。按 Esc 取消，按退格键或 Delete 解除绑定。"
        }
        "Select to rebind. While capturing, Backspace or Delete clears." => {
            "选择此项可重新绑定。等待输入时，按退格键或 Delete 解除绑定。"
        }
        "Unbound" => "未绑定",
        "On" => "开",
        "Off" => "关",
        "Auto" => "自动",
        "Default" => "默认",
        _ => text,
    }
}

fn mod_text_hash(text: &str) -> u32 {
    let bytes = if text.as_bytes().contains(&0) {
        intern(&text.replace('\0', ""))
    } else {
        intern(text)
    };
    let mut texts = MOD_TEXTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(index) = texts.iter().position(|&existing| existing == bytes) {
        return H_MOD_TEXT_BASE + index as u32;
    }
    let Ok(index) = u16::try_from(texts.len()) else {
        return H_DESC_MODS_EMPTY;
    };
    texts.push(bytes);
    H_MOD_TEXT_BASE + u32::from(index)
}

pub(super) fn mod_text_bytes(hash: u32) -> Option<&'static [u8]> {
    if (hash & 0xffff_0000) != H_MOD_TEXT_BASE {
        return None;
    }
    let index = (hash & 0xffff) as usize;
    let texts = MOD_TEXTS.lock().unwrap_or_else(|e| e.into_inner());
    texts.get(index).copied()
}

pub(super) fn lookup_mod_choice_label(sid: u32, idx: usize) -> Option<&'static [u8]> {
    tab().choices.get(&sid)?.get(idx).copied()
}

pub(super) fn mod_config_kind(sid: u32) -> Option<ConfigKind> {
    live()?.config_kind(mod_config_id(sid))
}

fn device_display(hk: &ModHotkeyRow, device: HotkeyDevice) -> &str {
    match device {
        HotkeyDevice::Keyboard => &hk.key_display,
        HotkeyDevice::Controller => &hk.pad_display,
    }
}

fn device_conflicts(hk: &ModHotkeyRow, device: HotkeyDevice) -> &[String] {
    match device {
        HotkeyDevice::Keyboard => &hk.key_conflicts,
        HotkeyDevice::Controller => &hk.pad_conflicts,
    }
}

fn format_pad_rich_display(hk: &ModHotkeyRow) -> Option<String> {
    if !rich_pad_icons_ready() || hk.pad_icons.is_empty() {
        return None;
    }
    let family = pad_family_code(active_pad_family());
    let parts: Vec<String> = hk
        .pad_icons
        .iter()
        .map(|icon| format!("~{PV_PAD_TAG_PREFIX}{family}_{icon}~"))
        .collect();
    Some(parts.join(" + "))
}

fn format_mod_hotkey_title_with_prefix(
    mod_prefix: Option<&str>,
    hk: &ModHotkeyRow,
    device: HotkeyDevice,
) -> String {
    let name = match mod_prefix {
        Some(prefix) => format!("{}: {}", mod_label(prefix), mod_label(&hk.label)),
        None => mod_label(&hk.label).to_owned(),
    };
    if hk.capturing == Some(device) {
        return match (device, chinese()) {
            (HotkeyDevice::Keyboard, true) => format!("{name}  —  请按键盘按键…"),
            (HotkeyDevice::Keyboard, false) => format!("{name}  —  Press a key..."),
            (HotkeyDevice::Controller, true) => format!("{name}  —  请按手柄按键…"),
            (HotkeyDevice::Controller, false) => format!("{name}  —  Press controller button(s)..."),
        };
    }
    let shown = match device {
        HotkeyDevice::Controller => format_pad_rich_display(hk)
            .unwrap_or_else(|| mod_label(&hk.pad_display).to_owned()),
        HotkeyDevice::Keyboard => mod_label(&hk.key_display).to_owned(),
    };
    if !device_conflicts(hk, device).is_empty() {
        if chinese() {
            format!("{name}  —  {shown} [冲突]")
        } else {
            format!("{name}  —  {shown} [Conflict]")
        }
    } else {
        format!("{name}  —  {shown}")
    }
}

fn format_mod_hotkey_desc(hk: &ModHotkeyRow, device: HotkeyDevice) -> String {
    if keys::is_row(hk.id) {
        return hk.description.clone();
    }
    if hk.capturing == Some(device) {
        return match device {
            HotkeyDevice::Keyboard => {
                mod_label("Press a key combo. Esc or Back cancels, Backspace or Delete clears.")
                    .to_owned()
            }
            HotkeyDevice::Controller => {
                mod_label("Press controller button(s). Esc cancels, Backspace or Delete clears.")
                    .to_owned()
            }
        };
    }
    let mut parts = Vec::new();
    let desc = hk.description.trim();
    if !desc.is_empty() {
        parts.push(mod_label(desc).to_owned());
    }
    let conflicts = device_conflicts(hk, device);
    if !conflicts.is_empty() {
        parts.push(if chinese() {
            format!("冲突项：{}", conflicts.join("、"))
        } else {
            format!("Conflicts with: {}", conflicts.join(", "))
        });
    }
    parts.push(mod_label("Select to rebind. While capturing, Backspace or Delete clears.").to_owned());
    parts.join("\n")
}

fn conflicts_fit(
    device: HotkeyDevice,
    rows: &[ModHotkeyRowState],
    sections: &[ModSettingsSection],
) -> bool {
    sections.iter().flat_map(|s| &s.hotkeys).all(|hk| {
        device_conflicts(hk, device).is_empty()
            || rows.iter().any(|r| r.slot == HotkeySlot { action_id: hk.id, device })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HotkeyTitleNode {
    node: usize,
    row_container: Option<usize>,
    slot: HotkeySlot,
}

fn note_hotkey_node(
    nodes: &mut Vec<HotkeyTitleNode>,
    node: usize,
    row_container: Option<usize>,
    slot: Option<HotkeySlot>,
) {
    match (nodes.iter().position(|entry| entry.node == node), slot) {
        (Some(at), Some(slot)) => {
            nodes[at].slot = slot;
            if row_container.is_some() {
                nodes[at].row_container = row_container;
            }
        }
        (Some(at), None) => {
            nodes.remove(at);
        }
        (None, Some(slot)) => {
            if nodes.len() >= 128 {
                nodes.drain(0..32);
            }
            nodes.push(HotkeyTitleNode {
                node,
                row_container,
                slot,
            });
        }
        (None, None) => {}
    }
}

fn row_matches_text(row: &ModHotkeyRowState, text: &str) -> bool {
    row.known_cstrs
        .iter()
        .any(|c| c.strip_suffix(b"\0") == Some(text.as_bytes()))
}

fn resolve_mod_hotkey_node(
    rows: &[ModHotkeyRowState],
    nodes: &mut Vec<HotkeyTitleNode>,
    node: usize,
    row_container: Option<usize>,
    text_addr: usize,
    text: &str,
) -> Option<(HotkeySlot, Option<&'static [u8]>)> {
    // 1. Exact pointer identity from per-slot `mod_hotkey_cstr` (immune to duplicate labels).
    let ptr_match = rows.iter().find(|r| {
        r.known_cstrs
            .iter()
            .any(|c| c.as_ptr() as usize == text_addr)
    });

    let matched_row = if let Some(row) = ptr_match {
        Some(row)
    } else {
        // 2. Existing binding on this node (or another text node inside the same row container)
        //    as long as the incoming text still belongs to that row.
        let existing_slot = nodes
            .iter()
            .find(|entry| {
                entry.node == node
                    || (row_container.is_some() && entry.row_container == row_container)
            })
            .map(|entry| entry.slot);
        let kept = existing_slot.and_then(|slot| {
            rows.iter()
                .find(|r| r.slot == slot && row_matches_text(r, text))
        });
        if let Some(row) = kept {
            Some(row)
        } else {
            let matching: Vec<&ModHotkeyRowState> = rows
                .iter()
                .filter(|r| row_matches_text(r, text))
                .collect();
            if matching.is_empty() {
                // Node is showing a non-hotkey label (recycled widget): release any stale claim.
                note_hotkey_node(nodes, node, None, None);
                return None;
            }
            if matching.len() == 1 {
                Some(matching[0])
            } else {
                // Duplicate-label rows: claim the first matching row not already owned by another
                // node/row container. If every duplicate is already owned elsewhere, refuse to
                // guess so another row's capture text is never mirrored here.
                let is_claimed_elsewhere = |slot: HotkeySlot| {
                    nodes.iter().any(|entry| {
                        entry.slot == slot
                            && entry.node != node
                            && (row_container.is_none() || entry.row_container != row_container)
                    })
                };
                matching
                    .into_iter()
                    .find(|r| !is_claimed_elsewhere(r.slot))
            }
        }
    }?;

    note_hotkey_node(nodes, node, row_container, Some(matched_row.slot));
    let override_cstr = (matched_row.current_cstr.strip_suffix(b"\0") != Some(text.as_bytes()))
        .then_some(matched_row.current_cstr);
    Some((matched_row.slot, override_cstr))
}

pub(super) fn hotkey_text(
    node: usize,
    row_container: Option<usize>,
    text_addr: usize,
    text: &str,
) -> Option<Option<&'static [u8]>> {
    let ModTab { rows, nodes, .. } = &mut *tab();
    resolve_mod_hotkey_node(rows, nodes, node, row_container, text_addr, text).map(|(_, shown)| shown)
}

pub(super) fn forget_hotkey_node(node: usize) {
    note_hotkey_node(&mut tab().nodes, node, None, None);
}

pub(super) fn sync_hotkeys_in_place() {
    if !draws_tab() {
        return;
    }
    sync_mod_hotkeys_in_place_with_sections(&sections(), active_pad_label_state());
}

fn sync_mod_hotkeys_in_place_with_sections(sections: &[ModSettingsSection], pad_state: u8) {
    let prev_pad_state = LAST_PAD_LABEL_STATE.swap(pad_state, Ordering::Relaxed);
    let pad_family_changed = prev_pad_state != u8::MAX && prev_pad_state != pad_state;
    let by_id: BTreeMap<_, _> = sections.iter().flat_map(|s| &s.hotkeys).map(|hk| (hk.id, hk)).collect();
    let mut dirty_slots = BTreeSet::new();
    {
        for row in &mut tab().rows {
            if let Some(hk) = by_id.get(&row.slot.action_id) {
                let new_title = format_mod_hotkey_title_with_prefix(
                    row.mod_prefix.as_deref(),
                    hk,
                    row.slot.device,
                );
                let new_cstr = mod_hotkey_cstr(row.slot, &new_title);
                if row.current_cstr != new_cstr {
                    row.current_cstr = new_cstr;
                    if !row.known_cstrs.contains(&new_cstr) {
                        row.known_cstrs.push(new_cstr);
                    }
                    dirty_slots.insert(row.slot);
                } else if pad_family_changed && row.slot.device == HotkeyDevice::Controller {
                    dirty_slots.insert(row.slot);
                }
            }
        }
    }
    let snapshot: Vec<(u32, usize, ItemKind)> = ACTIVE_TAB_ITEMS
        .lock()
        .map(|v| v.clone())
        .unwrap_or_default();
    for (_, ptr, kind) in snapshot {
        if kind != ItemKind::Action || ptr < 0x10000 {
            continue;
        }
        let Some(action_hash) = read32(ptr + std::mem::offset_of!(PengItemHeader, action_hash)) else {
            continue;
        };
        let Some(slot) = mod_hotkey_action_slot(action_hash) else {
            continue;
        };
        let Some(hk) = by_id.get(&slot.action_id) else {
            continue;
        };
        let Some(base_title_hash) = mod_hotkey_title_hash(slot) else {
            continue;
        };
        let new_desc_hash = mod_text_hash(&format_mod_hotkey_desc(hk, slot.device));
        unsafe {
            let hdr = &mut *(ptr as *mut PengItemHeader);
            hdr.desc_hash = new_desc_hash;
            if dirty_slots.contains(&slot) {
                let alt = (hdr.title_hash & HOTKEY_TITLE_ALT_BIT) ^ HOTKEY_TITLE_ALT_BIT;
                push_action_title(ptr, base_title_hash | alt);
            } else if (hdr.title_hash & !HOTKEY_TITLE_ALT_BIT) != base_title_hash {
                push_action_title(ptr, base_title_hash);
                dirty_slots.insert(slot);
            }
        }
    }

    if !dirty_slots.is_empty() {
        let nodes = tab().nodes.clone();
        crate::pengvin_menu::log(&format!("[PengVIn] key rows changed: {} of {} drawn rows known", dirty_slots.iter()
            .filter(|slot| nodes.iter().any(|node| node.slot == **slot)).count(), nodes.len()));
        for entry in nodes {
            if !dirty_slots.contains(&entry.slot) || entry.node < 0x10000 {
                continue;
            }
            if read64(entry.node).and_then(rva_if_image) != Some(VT_FWUI_TEXT_RVA) {
                continue;
            }
            if let Some(flags) = sys::peek(entry.node + 0x14d, 1) {
                // fwuiText::Draw (vtable[38], RVA +0x7bed20) checks `(+0x14d & 0x02)` to re-run
                // ApplyText in place and then clears bit 1.
                unsafe {
                    std::ptr::write_volatile((entry.node + 0x14d) as *mut u8, flags[0] | 0x02);
                }
            }
        }
    }

    PENDING_INFO_REFRESH.store(true, Ordering::SeqCst);
}

fn sync_mod_configs_in_place(configs: &[ModConfigRow]) {
    let snapshot: Vec<(u32, usize, ItemKind)> = ACTIVE_TAB_ITEMS
        .lock()
        .map(|v| v.clone())
        .unwrap_or_default();
    let by_id: BTreeMap<u32, &ModConfigRow> = configs.iter().map(|cfg| (cfg.id, cfg)).collect();
    for (sid, ptr, kind) in snapshot {
        if !is_mod_config_sid(sid) || ptr < 0x10000 {
            continue;
        }
        let Some(cfg) = by_id.get(&mod_config_id(sid)) else {
            continue;
        };
        let value_changed = unsafe {
            match (kind, &cfg.kind) {
                (ItemKind::Bool, ConfigKind::Bool { value, .. }) => {
                    ((*(ptr as *const PengBoolItem)).value != 0) != *value
                }
                (ItemKind::Int, ConfigKind::Int { value, .. }) => {
                    let it = &*(ptr as *const PengIntItem);
                    it.value != clamp_i64_to_i32(*value).clamp(it.min, it.max)
                }
                (ItemKind::Int, ConfigKind::Choice { value, .. }) => {
                    let it = &*(ptr as *const PengIntItem);
                    it.value != (*value as i32).clamp(it.min, it.max)
                }
                (ItemKind::Float, ConfigKind::Float { value, .. }) => {
                    let it = &*(ptr as *const PengFloatItem);
                    it.value.to_bits() != (*value as f32).clamp(it.min, it.max).to_bits()
                }
                _ => false,
            }
        };
        if value_changed {
            unsafe { push_item_in_place(ptr, kind) };
        }
    }
}

pub(super) fn sync_or_refresh_mods_tab() {
    if ACTIVE_TAB_ID.load(Ordering::Acquire) != TAB_MODS_ID {
        return;
    }
    if PENDING_UI_REFRESH.load(Ordering::SeqCst) {
        return;
    }
    let pad_state = active_pad_label_state();
    let sections = live().map(|m| m.settings_sections()).unwrap_or_default();
    let configs = {
        let mounted = tab();
        match &mounted.view {
            ModsView::Mod(id) => sections.iter().find(|s| s.mod_id == *id).map(|s| s.configs.as_slice()),
            ModsView::Conflicts(device)
                if !sections.is_empty() && conflicts_fit(*device, &mounted.rows, &sections) =>
            {
                Some([].as_slice())
            }
            _ => None,
        }
    };
    if let Some(configs) = configs {
        sync_mod_hotkeys_in_place_with_sections(&sections, pad_state);
        if !configs.is_empty() {
            sync_mod_configs_in_place(configs);
        }
    } else {
        PENDING_UI_REFRESH.store(true, Ordering::SeqCst);
        PENDING_INFO_REFRESH.store(true, Ordering::SeqCst);
    }
}

fn show(view: ModsView) {
    if let Some(mods) = live() {
        mods.cancel_hotkey_capture();
    }
    tab().view = view;
    PENDING_UI_REFRESH.store(true, Ordering::SeqCst);
    PENDING_INFO_REFRESH.store(true, Ordering::SeqCst);
}

pub(super) fn show_root() {
    show(ModsView::Root);
}

pub(super) fn leave() {
    keys::leave();
    if let Some(mods) = live() {
        mods.cancel_hotkey_capture();
    }
    HAS_HOTKEY_ROWS.store(false, Ordering::Release);
    LAST_PAD_LABEL_STATE.store(u8::MAX, Ordering::Relaxed);
    *tab() = ModTab::default();
}

pub(super) fn enter_tab(previous: u32, current: u32) {
    if previous != current && [TAB_MODS_ID, keys::TAB_ID].contains(&previous) {
        leave();
    }
    if [TAB_MODS_ID, keys::TAB_ID].contains(&current) {
        HAS_HOTKEY_ROWS.store(false, Ordering::Release);
        LAST_PAD_LABEL_STATE.store(u8::MAX, Ordering::Relaxed);
        let mut page = tab();
        let view = std::mem::take(&mut page.view);
        *page = ModTab { view, ..ModTab::default() };
    }
}

pub(super) fn is_action(hash: u32) -> bool {
    matches!(
        hash,
        ACT_MOD_NAV_BACK | ACT_MOD_NAV_CONFLICTS_KEY | ACT_MOD_NAV_CONFLICTS_PAD
    ) || mod_button_config_id(hash).is_some()
        || mod_hotkey_action_slot(hash).is_some()
        || mod_nav_open_index(hash).is_some()
}

pub(super) fn act(hash: u32) -> bool {
    if let Some(id) = mod_hotkey_action_slot(hash).map(|slot| slot.action_id).filter(|&id| keys::is_row(id)) {
        if keys::ask(id) {
            sync_hotkeys_in_place();
        }
        return true;
    }
    let Some(mods) = live() else { return false };
    if let Some(id) = mod_button_config_id(hash) {
        mods.trigger_config_button(id);
        crate::pengvin_menu::log(&format!("[PengVIn] Mod button triggered: id={id}"));
    } else if hash == ACT_MOD_NAV_BACK {
        show(ModsView::Root);
    } else if hash == ACT_MOD_NAV_CONFLICTS_KEY {
        show(ModsView::Conflicts(HotkeyDevice::Keyboard));
    } else if hash == ACT_MOD_NAV_CONFLICTS_PAD {
        show(ModsView::Conflicts(HotkeyDevice::Controller));
    } else if let Some(idx) = mod_nav_open_index(hash) {
        let target = tab().order.get(idx).cloned();
        if let Some(mod_id) = target {
            show(ModsView::Mod(mod_id));
        }
    } else if let Some(slot) = mod_hotkey_action_slot(hash) {
        if mods.start_hotkey_capture(slot.action_id, slot.device) {
            sync_hotkeys_in_place();
            crate::pengvin_menu::log(&format!(
                "[PengVIn] Started {:?} hotkey capture for mod action id={}",
                slot.device, slot.action_id
            ));
        }
    } else {
        return false;
    }
    true
}

/// A row that holds a key: one of the Keyboard tab, or a mod's hotkey.
pub(super) fn is_hotkey(action: u32) -> bool {
    mod_hotkey_action_slot(action).is_some()
}

/// Gives the row its usual key.
pub(super) fn restore_hotkey(action: u32) -> bool {
    let Some(slot) = mod_hotkey_action_slot(action) else { return false };
    if keys::shown() {
        let is_reset = keys::reset_row(slot.action_id);
        if is_reset {
            sync_hotkeys_in_place();
        }
        return is_reset;
    }
    let is_reset = live().is_some_and(|mods| mods.reset_action_hotkey(slot.action_id, slot.device));
    if is_reset {
        sync_or_refresh_mods_tab();
    }
    is_reset
}

pub(super) fn restore_focused((sid, ptr, kind): (u32, usize, ItemKind), tag: &str) {
    if keys::shown() {
        if kind == ItemKind::Action
            && let Some(hash) = read32(ptr + std::mem::offset_of!(PengItemHeader, action_hash))
            && mod_hotkey_action_slot(hash).is_some_and(|slot| keys::reset_row(slot.action_id))
        {
            sync_hotkeys_in_place();
        }
        return;
    }
    let Some(mods) = live() else { return };
    if is_mod_config_sid(sid) {
        let id = mod_config_id(sid);
        if mods.reset_config_item(id) {
            unsafe { push_item_in_place(ptr, kind) };
            PENDING_INFO_REFRESH.store(true, Ordering::SeqCst);
            crate::pengvin_menu::log(&format!("[PengVIn] {tag} -> reset focused mod setting id={id}"));
        }
        return;
    }
    if kind == ItemKind::Action
        && let Some(action_hash) = read32(ptr + std::mem::offset_of!(PengItemHeader, action_hash))
        && let Some(slot) = mod_hotkey_action_slot(action_hash)
        && mods.reset_action_hotkey(slot.action_id, slot.device)
    {
        sync_or_refresh_mods_tab();
        crate::pengvin_menu::log(&format!(
            "[PengVIn] {tag} -> reset focused {:?} mod hotkey id={}",
            slot.device, slot.action_id
        ));
    }
}

pub(super) fn restore_all(tag: &str) {
    if keys::shown() {
        keys::reset_all();
        sync_hotkeys_in_place();
        return;
    }
    let Some(mods) = live() else { return };
    mods.reset_all_settings();
    mods.reset_all_hotkeys();
    PENDING_UI_REFRESH.store(true, Ordering::SeqCst);
    PENDING_INFO_REFRESH.store(true, Ordering::SeqCst);
    crate::pengvin_menu::log(&format!("[PengVIn] {tag} -> reset all mod settings and hotkeys"));
}

fn format_mod_conflict_summary(kb: usize, pad: usize) -> Option<String> {
    match (kb, pad, chinese()) {
        (0, 0, _) => None,
        (k, 0, true) => Some(format!("{k} 个键盘快捷键冲突。")),
        (k, 0, false) => Some(format!("{k} keyboard conflict(s).")),
        (0, p, true) => Some(format!("{p} 个手柄快捷键冲突。")),
        (0, p, false) => Some(format!("{p} controller conflict(s).")),
        (k, p, true) => Some(format!("{k} 个键盘快捷键冲突，{p} 个手柄快捷键冲突。")),
        (k, p, false) => Some(format!("{k} keyboard conflict(s), {p} controller conflict(s).")),
    }
}

unsafe fn push_hotkey_row(
    base: usize,
    sec: *mut SectionVec,
    mod_prefix: Option<&str>,
    hk: &ModHotkeyRow,
    device: HotkeyDevice,
) {
    let slot = HotkeySlot { action_id: hk.id, device };
    let (Some(title), Some(action)) = (mod_hotkey_title_hash(slot), mod_hotkey_action_hash(slot)) else {
        return;
    };
    let title_str = format_mod_hotkey_title_with_prefix(mod_prefix, hk, device);
    let cstr = mod_hotkey_cstr(slot, &title_str);
    let desc = mod_text_hash(&format_mod_hotkey_desc(hk, device));
    tab().rows.push(ModHotkeyRowState {
        slot,
        mod_prefix: mod_prefix.map(str::to_owned),
        current_cstr: cstr,
        known_cstrs: vec![cstr],
    });
    HAS_HOTKEY_ROWS.store(true, Ordering::Release);
    unsafe { push_item_to_section(base, sec, action_item(title, desc, action, None)) };
}

/// The Keyboard tab: a section for each group, a row for each thing to do.
pub(super) unsafe fn fill_keys(base: usize, items: usize) {
    for (at, group) in keys::sections().iter().enumerate() {
        let section = unsafe { open_section(base, items, mod_text_hash(&group.mod_name), 1000 - at as u32) };
        for hk in &group.hotkeys {
            unsafe { push_hotkey_row(base, section, None, hk, HotkeyDevice::Keyboard) };
        }
    }
}

pub(super) unsafe fn fill(base: usize, items: usize) {
    let get_sec = |hash: u32, sort_order: u32| unsafe { open_section(base, items, hash, sort_order) };
    let push = |sec: *mut SectionVec, item: *mut u8| unsafe { push_item_to_section(base, sec, item) };
    LAST_PAD_LABEL_STATE.store(active_pad_label_state(), Ordering::Relaxed);
    HAS_HOTKEY_ROWS.store(false, Ordering::Release);
    let sections = live().map(|m| m.settings_sections()).unwrap_or_default();
    if sections.is_empty() {
        tab().view = ModsView::Root;
        let sec = get_sec(H_SEC_MODS_EMPTY, 100);
        push(sec, action_item(H_OPT_MODS_EMPTY, H_DESC_MODS_EMPTY, 0, Some(H_DESC_MODS_EMPTY)));
        return;
    }
    let push_hotkey_row = |sec, mod_prefix: Option<&str>, hk: &ModHotkeyRow, device| unsafe {
        push_hotkey_row(base, sec, mod_prefix, hk, device)
    };

    let mut view = tab().view.clone();
    if let ModsView::Mod(ref target_id) = view
        && !sections.iter().any(|s| s.mod_id == *target_id)
    {
        view = ModsView::Root;
        tab().view = ModsView::Root;
    }

    match view {
        ModsView::Root => {
            let kb_conflicts: usize = sections
                .iter()
                .flat_map(|s| s.hotkeys.iter())
                .filter(|hk| !hk.key_conflicts.is_empty())
                .count();
            let pad_conflicts: usize = sections
                .iter()
                .flat_map(|s| s.hotkeys.iter())
                .filter(|hk| !hk.pad_conflicts.is_empty())
                .count();
            let sec_conflicts = get_sec(mod_text_hash(mod_label("Conflicts")), 1000);
            if kb_conflicts == 0 && pad_conflicts == 0 {
                let title = mod_text_hash(mod_label("Conflicts  —  None"));
                let desc = mod_text_hash(mod_label("No hotkey conflicts detected."));
                push(sec_conflicts, action_item(title, desc, 0, Some(desc)));
            } else {
                if kb_conflicts > 0 {
                    let title = mod_text_hash(&format!(
                        "{} ({kb_conflicts})",
                        mod_label("Keyboard Conflicts")
                    ));
                    let desc = mod_text_hash(if chinese() {
                        "选择此项可查看并解决键盘冲突。"
                    } else {
                        "Select to view and fix keyboard conflicts."
                    });
                    push(sec_conflicts, action_item(title, desc, ACT_MOD_NAV_CONFLICTS_KEY, None));
                }
                if pad_conflicts > 0 {
                    let title = mod_text_hash(&format!(
                        "{} ({pad_conflicts})",
                        mod_label("Controller Conflicts")
                    ));
                    let desc = mod_text_hash(if chinese() {
                        "选择此项可查看并解决手柄冲突。"
                    } else {
                        "Select to view and fix controller conflicts."
                    });
                    push(sec_conflicts, action_item(title, desc, ACT_MOD_NAV_CONFLICTS_PAD, None));
                }
            }

            let sec_mods = get_sec(mod_text_hash(mod_label("Mods")), 900);
            tab().order = sections.iter().map(|s| s.mod_id.clone()).collect();
            for (idx, section) in sections.iter().enumerate() {
                let title = mod_text_hash(mod_label(&section.mod_name));
                let mod_kb_conflicts = section
                    .hotkeys
                    .iter()
                    .filter(|hk| !hk.key_conflicts.is_empty())
                    .count();
                let mod_pad_conflicts = section
                    .hotkeys
                    .iter()
                    .filter(|hk| !hk.pad_conflicts.is_empty())
                    .count();
                let mut desc_parts = Vec::new();
                desc_parts.push(if chinese() {
                    format!("{} 个快捷键，{} 项设置。", section.hotkeys.len(), section.configs.len())
                } else {
                    format!(
                        "{} hotkey(s), {} setting(s).",
                        section.hotkeys.len(),
                        section.configs.len()
                    )
                });
                if let Some(conflict_line) =
                    format_mod_conflict_summary(mod_kb_conflicts, mod_pad_conflicts)
                {
                    desc_parts.push(conflict_line);
                }
                desc_parts.push(mod_label("Select to configure this mod.").to_owned());
                let desc = mod_text_hash(&desc_parts.join("\n"));
                push(sec_mods, action_item(title, desc, mod_nav_open_hash(idx), None));
            }
        }
        ModsView::Conflicts(device) => {
            let sec_title = match device {
                HotkeyDevice::Keyboard => mod_label("Keyboard Conflicts"),
                HotkeyDevice::Controller => mod_label("Controller Conflicts"),
            };
            let sec = get_sec(mod_text_hash(sec_title), 1000);
            let back_title = mod_text_hash(mod_label("Back to Mods"));
            let back_desc = mod_text_hash(mod_label("Return to the Mods list (or press Esc / B)."));
            push(sec, action_item(back_title, back_desc, ACT_MOD_NAV_BACK, None));

            let mut conflicting: Vec<(String, &ModHotkeyRow)> = sections
                .iter()
                .flat_map(|s| {
                    s.hotkeys
                        .iter()
                        .filter(|hk| !device_conflicts(hk, device).is_empty())
                        .map(|hk| (s.mod_name.clone(), hk))
                })
                .collect();
            conflicting.sort_by(|(mod_a, a), (mod_b, b)| {
                device_display(a, device)
                    .cmp(device_display(b, device))
                    .then_with(|| mod_a.cmp(mod_b))
                    .then_with(|| a.label.cmp(&b.label))
            });
            if conflicting.is_empty() {
                let (empty_title, empty_desc) = match device {
                    HotkeyDevice::Keyboard => (
                        mod_text_hash(mod_label("No keyboard hotkey conflicts")),
                        mod_text_hash(mod_label("All keyboard mod hotkeys are conflict-free.")),
                    ),
                    HotkeyDevice::Controller => (
                        mod_text_hash(mod_label("No controller hotkey conflicts")),
                        mod_text_hash(mod_label("All controller mod hotkeys are conflict-free.")),
                    ),
                };
                push(sec, action_item(empty_title, empty_desc, 0, Some(empty_desc)));
            } else {
                for (mod_name, hk) in conflicting {
                    push_hotkey_row(sec, Some(&mod_name), hk, device);
                }
            }
        }
        ModsView::Mod(target_id) => {
            if let Some(section) = sections.into_iter().find(|s| s.mod_id == target_id) {
                let sec_head = get_sec(mod_text_hash(mod_label(&section.mod_name)), 1000);
                let back_title = mod_text_hash(mod_label("Back to Mods"));
                let back_desc = mod_text_hash(mod_label("Return to the Mods list (or press Esc / B)."));
                push(sec_head, action_item(back_title, back_desc, ACT_MOD_NAV_BACK, None));

                if !section.hotkeys.is_empty() {
                    let sec_kb = get_sec(mod_text_hash(mod_label("Keyboard Hotkeys")), 960);
                    for hk in &section.hotkeys {
                        push_hotkey_row(sec_kb, None, hk, HotkeyDevice::Keyboard);
                    }
                    let sec_pad = get_sec(mod_text_hash(mod_label("Controller Hotkeys")), 940);
                    for hk in &section.hotkeys {
                        push_hotkey_row(sec_pad, None, hk, HotkeyDevice::Controller);
                    }
                }

                if !section.configs.is_empty() {
                    let sec_cfg = get_sec(mod_text_hash(mod_label("Settings")), 900);
                    for cfg in section.configs {
                        let title = mod_text_hash(mod_label(&cfg.label));
                        let desc = mod_text_hash(mod_label(&cfg.description));
                        let sid = SID_MOD_CONFIG_BASE + cfg.id;
                        let item = match cfg.kind {
                            ConfigKind::Bool { value, .. } => bool_item(title, desc, Source::Mod(sid), value, None),
                            ConfigKind::Int { value, min, max, step, .. } => {
                                let min = clamp_i64_to_i32(min);
                                let max = clamp_i64_to_i32(max).max(min);
                                let val = clamp_i64_to_i32(value).clamp(min, max);
                                let step = clamp_i64_to_i32(step).max(1);
                                int_item(title, desc, Source::Mod(sid), [val, min, max, step], None)
                            }
                            ConfigKind::Float { value, min, max, step, .. } => {
                                let min = min as f32;
                                let max = (max as f32).max(min);
                                let val = (value as f32).clamp(min, max);
                                let step = (step as f32).max(1e-4);
                                float_item(title, desc, Source::Mod(sid), [val, min, max, step], None)
                            }
                            ConfigKind::Choice { value, options, .. } => {
                                let last = options.len().saturating_sub(1) as i32;
                                let val = (value as i32).clamp(0, last);
                                tab().choices.insert(sid, options.iter().map(|opt| intern(mod_label(opt))).collect());
                                int_item(title, desc, Source::Mod(sid), [val, 0, last, 1], None)
                            }
                            ConfigKind::Button => action_item(title, desc, mod_button_action_hash(cfg.id), None),
                        };
                        push(sec_cfg, item);
                    }
                }
            }
        }
    }
}
