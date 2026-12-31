#pragma once

// Row key bindings: bind a key or a Ctrl/Alt/Shift chord to any action or
// toggle row of the menu (issue #219, PR 1).
//
// Everything in this header is pure and portable (no Win32, no natives, no
// MenuUi): stable row ids, chord parse/format, conflict checks, edge-triggered
// firing, the key-capture state machine, and the sanitiser for the persisted
// list. Key states come in through a `bool(int vk)` callable, so the tests can
// drive every path with a fake keyboard.
//
// Addon and Luau hotkeys reserve a virtual key, not a chord. The menu refuses
// that key with the owner's name, and an addon refuses a key the menu, a
// quick hotkey, or another addon already holds. Trainer::bind_row_key is the
// call site that should copy live reserves into RowBindingConflictContext.

#include <algorithm>
#include <array>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <iterator>
#include <optional>
#include <string>
#include <string_view>
#include <unordered_map>
#include <unordered_set>
#include <utility>
#include <vector>

namespace vise_menu {

inline constexpr std::size_t kMaxRowKeyBindings = 64u;
inline constexpr std::size_t kMaxRowIdLen = 160u;
inline constexpr std::size_t kMaxRowSlugLen = 64u;
inline constexpr std::size_t kMaxRowBindingLabelLen = 80u;

// Virtual-key codes used by the logic below (the documented Win32 values).
inline constexpr int kRowBindVkShift = 0x10;
inline constexpr int kRowBindVkControl = 0x11;
inline constexpr int kRowBindVkMenu = 0x12; // Alt
inline constexpr int kRowBindVkEscape = 0x1B;
inline constexpr int kRowBindVkReturn = 0x0D;
inline constexpr int kRowBindVkDelete = 0x2E;
inline constexpr int kRowBindVkF2 = 0x71;
inline constexpr int kRowBindVkF4 = 0x73;

// Ctrl + this key on a highlighted row starts "press a key to bind".
inline constexpr int kRowBindCaptureVk = 'K';

// ---------------------------------------------------------------------------
// Stable row ids
// ---------------------------------------------------------------------------
//
// A row id is "<page id>/<slug>", where the slug comes from the UNTRANSLATED
// (English) row label that the page builder produces. Translation happens later
// in MenuUi, so a language change never changes an id. Rules:
//   * ASCII letters and digits are kept (lowercased); every other run of ASCII
//     characters becomes one '_'; leading/trailing '_' are dropped.
//   * Bytes >= 0x80 are written as two lowercase hex digits, so a non-ASCII
//     label still gets a deterministic id.
//   * A trailing live counter such as " (3)", " (12/64)" or " (45%)" is
//     dropped, so "Recently Spawned Vehicles (3)" keeps its id as the count
//     changes.
//   * The slug is capped at kMaxRowSlugLen; an empty slug becomes "row".
//   * Explicit ids (MenuRow::id) are reserved for their first row on that page.
//   * Derived ids that collide get a numeric suffix ("page/x~2", "page/x~3").
//   * Section headers get no id (they are not rows you can run).
// Page ids are unique per page, so ids are unique across the whole menu.

[[nodiscard]] inline bool is_row_counter_char(char c) noexcept {
    return (c >= '0' && c <= '9') || c == '/' || c == ' ' || c == '.' || c == ',' ||
           c == '%' || c == '+' || c == '-' || c == 'x';
}

[[nodiscard]] constexpr char row_key_ascii_lower(char c) noexcept {
    return c >= 'A' && c <= 'Z' ? static_cast<char>(c + ('a' - 'A')) : c;
}

// Drops one trailing " (<digits...>)" counter from a label.
[[nodiscard]] inline std::string_view strip_row_label_counter(std::string_view label) noexcept {
    while (!label.empty() && label.back() == ' ') {
        label.remove_suffix(1u);
    }
    if (label.size() < 4u || label.back() != ')') {
        return label;
    }
    const std::size_t open = label.rfind('(');
    if (open == std::string_view::npos || open == 0u) {
        return label;
    }
    const std::string_view inner = label.substr(open + 1u, label.size() - open - 2u);
    bool has_digit = false;
    for (char c : inner) {
        if (!is_row_counter_char(c)) {
            return label;
        }
        has_digit = has_digit || (c >= '0' && c <= '9');
    }
    if (!has_digit) {
        return label;
    }
    std::string_view head = label.substr(0u, open);
    while (!head.empty() && head.back() == ' ') {
        head.remove_suffix(1u);
    }
    return head.empty() ? label : head;
}

[[nodiscard]] inline std::string make_row_slug(std::string_view label) {
    static constexpr char kHex[] = "0123456789abcdef";
    const std::string_view src = strip_row_label_counter(label);
    std::string out;
    out.reserve(std::min<std::size_t>(src.size(), kMaxRowSlugLen));
    bool pending_sep = false;
    for (char c : src) {
        if (out.size() >= kMaxRowSlugLen) {
            break;
        }
        const auto uc = static_cast<unsigned char>(c);
        std::string piece;
        if (uc >= 0x80u) {
            piece.push_back(kHex[(uc >> 4u) & 0x0Fu]);
            piece.push_back(kHex[uc & 0x0Fu]);
        } else if (const char lower = row_key_ascii_lower(c);
                   (lower >= 'a' && lower <= 'z') || (lower >= '0' && lower <= '9')) {
            piece.push_back(lower);
        } else {
            pending_sep = !out.empty();
            continue;
        }
        if (pending_sep) {
            out.push_back('_');
            pending_sep = false;
        }
        out += piece;
    }
    if (out.size() > kMaxRowSlugLen) {
        out.resize(kMaxRowSlugLen);
    }
    while (!out.empty() && out.back() == '_') {
        out.pop_back();
    }
    return out.empty() ? std::string("row") : out;
}

// Printable ASCII without quotes, backslashes or spaces: safe in JSON and logs.
[[nodiscard]] inline bool is_row_id_char(char c) noexcept {
    const auto uc = static_cast<unsigned char>(c);
    return uc > 0x20u && uc < 0x7Fu && c != '"' && c != '\\';
}

[[nodiscard]] inline bool is_valid_row_page_id(std::string_view page_id) noexcept {
    if (page_id.empty() || page_id.size() > kMaxRowIdLen - kMaxRowSlugLen - 8u) {
        return false;
    }
    return std::all_of(page_id.begin(), page_id.end(), [](char c) { return is_row_id_char(c); });
}

// A row id is "<page>/<rest>" with a non-empty page and rest, printable, bounded.
[[nodiscard]] inline bool is_valid_row_id(std::string_view row_id) noexcept {
    if (row_id.size() < 3u || row_id.size() > kMaxRowIdLen) {
        return false;
    }
    if (!std::all_of(row_id.begin(), row_id.end(), [](char c) { return is_row_id_char(c); })) {
        return false;
    }
    const std::size_t slash = row_id.rfind('/');
    return slash != std::string_view::npos && slash > 0u && slash + 1u < row_id.size();
}

// The page a row id lives on (everything before the last '/'); slugs never
// contain '/', so page ids that do still split correctly.
[[nodiscard]] inline std::string_view row_id_page(std::string_view row_id) noexcept {
    const std::size_t slash = row_id.rfind('/');
    if (slash == std::string_view::npos || slash == 0u) {
        return {};
    }
    return row_id.substr(0u, slash);
}

[[nodiscard]] inline std::string make_row_id(std::string_view page_id, std::string_view label) {
    if (!is_valid_row_page_id(page_id)) {
        return {};
    }
    std::string id(page_id);
    id.push_back('/');
    id += make_row_slug(label);
    return id;
}

// Gives every row except the skipped ones (section headers) its id, in place.
// `Row` needs `std::string id` and `std::string label`.
template <class Row, class SkipFn>
void assign_row_ids(std::string_view page_id, std::vector<Row>& rows, SkipFn skip) {
    std::unordered_set<std::string> used;
    used.reserve(rows.size());
    for (auto& row : rows) {
        if (skip(row) || !is_valid_row_id(row.id) || row_id_page(row.id) != page_id ||
            !used.insert(row.id).second) {
            row.id.clear();
        }
    }

    std::unordered_map<std::string, std::size_t> suffixes;
    for (auto& row : rows) {
        if (!row.id.empty() || skip(row)) {
            continue;
        }
        std::string base = make_row_id(page_id, row.label);
        if (base.empty()) {
            continue;
        }
        if (used.insert(base).second) {
            row.id = std::move(base);
        } else {
            auto& suffix = suffixes.try_emplace(base, 2u).first->second;
            do {
                row.id = base + "~" + std::to_string(suffix++);
            } while (!used.insert(row.id).second);
        }
    }
}

// ---------------------------------------------------------------------------
// Key chords
// ---------------------------------------------------------------------------

struct KeyChord {
    int vk = 0;
    bool ctrl = false;
    bool alt = false;
    bool shift = false;

    [[nodiscard]] bool valid() const noexcept { return vk > 0 && vk < 256; }
    [[nodiscard]] bool has_modifier() const noexcept { return ctrl || alt || shift; }
    friend bool operator==(const KeyChord& a, const KeyChord& b) noexcept {
        return a.vk == b.vk && a.ctrl == b.ctrl && a.alt == b.alt && a.shift == b.shift;
    }
    friend bool operator!=(const KeyChord& a, const KeyChord& b) noexcept { return !(a == b); }
};

struct KeyNameEntry {
    int vk;
    const char* name;
};

// Every key a binding may use, with the name stored in the settings file.
// Names never contain '+', so "Ctrl+Shift+F9" splits cleanly.
inline constexpr KeyNameEntry kKeyNames[] = {
    {0x04, "MouseMiddle"}, {0x05, "Mouse4"}, {0x06, "Mouse5"},
    {0x08, "Backspace"}, {0x09, "Tab"}, {0x0D, "Enter"}, {0x13, "Pause"},
    {0x14, "CapsLock"}, {0x1B, "Esc"}, {0x20, "Space"},
    {0x21, "PageUp"}, {0x22, "PageDown"}, {0x23, "End"}, {0x24, "Home"},
    {0x25, "Left"}, {0x26, "Up"}, {0x27, "Right"}, {0x28, "Down"},
    {0x2D, "Insert"}, {0x2E, "Delete"},
    {0x30, "0"}, {0x31, "1"}, {0x32, "2"}, {0x33, "3"}, {0x34, "4"},
    {0x35, "5"}, {0x36, "6"}, {0x37, "7"}, {0x38, "8"}, {0x39, "9"},
    {0x41, "A"}, {0x42, "B"}, {0x43, "C"}, {0x44, "D"}, {0x45, "E"}, {0x46, "F"},
    {0x47, "G"}, {0x48, "H"}, {0x49, "I"}, {0x4A, "J"}, {0x4B, "K"}, {0x4C, "L"},
    {0x4D, "M"}, {0x4E, "N"}, {0x4F, "O"}, {0x50, "P"}, {0x51, "Q"}, {0x52, "R"},
    {0x53, "S"}, {0x54, "T"}, {0x55, "U"}, {0x56, "V"}, {0x57, "W"}, {0x58, "X"},
    {0x59, "Y"}, {0x5A, "Z"},
    {0x60, "Num0"}, {0x61, "Num1"}, {0x62, "Num2"}, {0x63, "Num3"}, {0x64, "Num4"},
    {0x65, "Num5"}, {0x66, "Num6"}, {0x67, "Num7"}, {0x68, "Num8"}, {0x69, "Num9"},
    {0x6A, "NumMultiply"}, {0x6B, "NumAdd"}, {0x6D, "NumSubtract"},
    {0x6E, "NumDecimal"}, {0x6F, "NumDivide"},
    {0x70, "F1"}, {0x71, "F2"}, {0x72, "F3"}, {0x73, "F4"}, {0x74, "F5"},
    {0x75, "F6"}, {0x76, "F7"}, {0x77, "F8"}, {0x78, "F9"}, {0x79, "F10"},
    {0x7A, "F11"}, {0x7B, "F12"}, {0x7C, "F13"}, {0x7D, "F14"}, {0x7E, "F15"},
    {0x7F, "F16"}, {0x80, "F17"}, {0x81, "F18"}, {0x82, "F19"}, {0x83, "F20"},
    {0x84, "F21"}, {0x85, "F22"}, {0x86, "F23"}, {0x87, "F24"},
    {0x91, "ScrollLock"},
    {0xBA, "Semicolon"}, {0xBB, "Equals"}, {0xBC, "Comma"}, {0xBD, "Minus"},
    {0xBE, "Period"}, {0xBF, "Slash"}, {0xC0, "Backtick"},
    {0xDB, "LeftBracket"}, {0xDC, "Backslash"}, {0xDD, "RightBracket"}, {0xDE, "Quote"},
};

[[nodiscard]] inline const char* key_name_for_vk(int vk) noexcept {
    for (const auto& e : kKeyNames) {
        if (e.vk == vk) {
            return e.name;
        }
    }
    return nullptr;
}

[[nodiscard]] inline bool ascii_iequals(std::string_view a, std::string_view b) noexcept {
    if (a.size() != b.size()) {
        return false;
    }
    for (std::size_t i = 0u; i < a.size(); ++i) {
        if (row_key_ascii_lower(a[i]) != row_key_ascii_lower(b[i])) {
            return false;
        }
    }
    return true;
}

[[nodiscard]] inline int vk_for_key_name(std::string_view name) noexcept {
    for (const auto& e : kKeyNames) {
        if (ascii_iequals(name, e.name)) {
            return e.vk;
        }
    }
    if (ascii_iequals(name, "Escape")) return kRowBindVkEscape;
    if (ascii_iequals(name, "Del")) return kRowBindVkDelete;
    if (ascii_iequals(name, "Return")) return kRowBindVkReturn;
    return 0;
}

[[nodiscard]] inline bool is_modifier_vk(int vk) noexcept {
    return vk == kRowBindVkShift || vk == kRowBindVkControl || vk == kRowBindVkMenu ||
           (vk >= 0xA0 && vk <= 0xA5) || // left/right Shift, Ctrl, Alt
           vk == 0x5B || vk == 0x5C;     // Windows keys
}

// Keys a binding may use: every named key except Esc (cancels capture),
// Delete (clears a binding during capture) and Enter (confirms prompts).
[[nodiscard]] inline bool is_bindable_vk(int vk) noexcept {
    if (vk == kRowBindVkEscape || vk == kRowBindVkDelete || vk == kRowBindVkReturn) {
        return false;
    }
    return key_name_for_vk(vk) != nullptr;
}

[[nodiscard]] inline std::string format_key_chord(const KeyChord& chord) {
    const char* name = key_name_for_vk(chord.vk);
    if (!chord.valid() || name == nullptr) {
        return {};
    }
    std::string out;
    if (chord.ctrl) out += "Ctrl+";
    if (chord.alt) out += "Alt+";
    if (chord.shift) out += "Shift+";
    out += name;
    return out;
}

// Parses "F9", "ctrl+alt+K", " Shift + Num5 " (any modifier order, case-insensitive).
// Rejects unknown names, repeated modifiers, a missing or second key, and keys
// that cannot be bound.
[[nodiscard]] inline std::optional<KeyChord> parse_key_chord(std::string_view text) {
    if (text.empty() || text.size() > 64u) {
        return std::nullopt;
    }
    KeyChord chord{};
    std::size_t pos = 0u;
    while (pos <= text.size()) {
        std::size_t plus = text.find('+', pos);
        if (plus == std::string_view::npos) {
            plus = text.size();
        }
        std::string_view tok = text.substr(pos, plus - pos);
        while (!tok.empty() && tok.front() == ' ') tok.remove_prefix(1u);
        while (!tok.empty() && tok.back() == ' ') tok.remove_suffix(1u);
        if (tok.empty()) {
            return std::nullopt;
        }
        if (ascii_iequals(tok, "Ctrl") || ascii_iequals(tok, "Control")) {
            if (chord.ctrl) return std::nullopt;
            chord.ctrl = true;
        } else if (ascii_iequals(tok, "Alt")) {
            if (chord.alt) return std::nullopt;
            chord.alt = true;
        } else if (ascii_iequals(tok, "Shift")) {
            if (chord.shift) return std::nullopt;
            chord.shift = true;
        } else {
            if (chord.vk != 0) return std::nullopt;
            chord.vk = vk_for_key_name(tok);
            if (chord.vk == 0) return std::nullopt;
        }
        if (plus == text.size()) {
            break;
        }
        pos = plus + 1u;
    }
    if (!is_bindable_vk(chord.vk)) {
        return std::nullopt;
    }
    return chord;
}

// Chords no row may ever hold: Alt+F4 (with any other modifier) closes the game.
[[nodiscard]] inline bool is_forbidden_row_chord(const KeyChord& chord) noexcept {
    return chord.vk == kRowBindVkF4 && chord.alt;
}

// ---------------------------------------------------------------------------
// Bindings, conditions and the persisted list
// ---------------------------------------------------------------------------

enum class BindCondition : std::uint8_t {
    Always = 0,
    OnFoot = 1,
    InVehicle = 2,
};

[[nodiscard]] inline const char* bind_condition_token(BindCondition c) noexcept {
    switch (c) {
        case BindCondition::OnFoot:    return "on_foot";
        case BindCondition::InVehicle: return "in_vehicle";
        case BindCondition::Always:
        default:                       return "always";
    }
}

[[nodiscard]] inline const char* bind_condition_label(BindCondition c) noexcept {
    switch (c) {
        case BindCondition::OnFoot:    return "On foot only";
        case BindCondition::InVehicle: return "In a vehicle only";
        case BindCondition::Always:
        default:                       return "Always";
    }
}

[[nodiscard]] inline BindCondition parse_bind_condition(std::string_view token) noexcept {
    if (ascii_iequals(token, "on_foot")) return BindCondition::OnFoot;
    if (ascii_iequals(token, "in_vehicle")) return BindCondition::InVehicle;
    return BindCondition::Always;
}

[[nodiscard]] inline BindCondition next_bind_condition(BindCondition c) noexcept {
    switch (c) {
        case BindCondition::Always: return BindCondition::OnFoot;
        case BindCondition::OnFoot: return BindCondition::InVehicle;
        case BindCondition::InVehicle:
        default:                    return BindCondition::Always;
    }
}

[[nodiscard]] inline bool bind_condition_allows(BindCondition c, bool in_vehicle) noexcept {
    switch (c) {
        case BindCondition::OnFoot:    return !in_vehicle;
        case BindCondition::InVehicle: return in_vehicle;
        case BindCondition::Always:
        default:                       return true;
    }
}

struct RowKeyBinding {
    std::string row_id;   // Stable untranslated id, e.g. "self/godmode".
    KeyChord chord{};
    BindCondition condition = BindCondition::Always;
    std::string label;    // English row label when bound; shown if the row disappears.
};

// Off and empty by default. Unknown row ids are kept (shown as unavailable).
struct RowKeyBindingSet {
    bool enabled = false;
    std::vector<RowKeyBinding> items;
};

[[nodiscard]] inline std::string sanitize_row_binding_label(std::string_view raw) {
    std::string out;
    out.reserve(std::min<std::size_t>(raw.size(), kMaxRowBindingLabelLen));
    for (char c : raw) {
        const auto uc = static_cast<unsigned char>(c);
        if (uc < 0x20u || uc == 0x7Fu) {
            continue;
        }
        if (out.size() >= kMaxRowBindingLabelLen) {
            break;
        }
        out.push_back(c);
    }
    // Drop an incomplete UTF-8 sequence if the byte cap cut through it.
    if (out.size() == kMaxRowBindingLabelLen) {
        std::size_t start = out.size() - 1u;
        while (start > 0u && (static_cast<unsigned char>(out[start]) & 0xC0u) == 0x80u) {
            --start;
        }
        const auto lead = static_cast<unsigned char>(out[start]);
        const std::size_t width = lead < 0xC0u ? 1u : lead < 0xE0u ? 2u : lead < 0xF0u ? 3u : 4u;
        if (out.size() - start < width) {
            out.resize(start);
        }
    }
    return out;
}

// Drops entries with a bad id or key, keeps the first binding per row and per
// chord, and caps the list at kMaxRowKeyBindings. Never fails.
[[nodiscard]] inline RowKeyBindingSet sanitize_row_key_bindings(RowKeyBindingSet set) {
    RowKeyBindingSet out{};
    out.enabled = set.enabled;
    std::unordered_set<std::string> rows;
    std::vector<KeyChord> chords;
    for (auto& b : set.items) {
        if (out.items.size() >= kMaxRowKeyBindings) {
            break;
        }
        if (!is_valid_row_id(b.row_id) || !b.chord.valid() || !is_bindable_vk(b.chord.vk) ||
            is_forbidden_row_chord(b.chord)) {
            continue;
        }
        if (!rows.insert(b.row_id).second) {
            continue;
        }
        if (std::find(chords.begin(), chords.end(), b.chord) != chords.end()) {
            rows.erase(b.row_id);
            continue;
        }
        chords.push_back(b.chord);
        if (b.condition != BindCondition::OnFoot && b.condition != BindCondition::InVehicle) {
            b.condition = BindCondition::Always;
        }
        b.label = sanitize_row_binding_label(b.label);
        out.items.push_back(std::move(b));
    }
    return out;
}

// ---------------------------------------------------------------------------
// Startup toggles: toggle rows the player pinned (F7, X / Square) to switch ON once
// per game launch. Only the pin is stored, never a live on/off value.
// ---------------------------------------------------------------------------

inline constexpr std::size_t kMaxStartupToggles = 64u;
inline constexpr double kStartupToggleDelaySec = 5.0;  // let the player ped settle
inline constexpr double kStartupToggleRetrySec = 1.0;
inline constexpr double kStartupToggleGiveUpSec = 60.0; // extension rows may register late
// Longer than the 2 s after which hud_snapshot() reports a stalled script, so the
// previous extension row has always run before the next one is queued.
inline constexpr double kStartupToggleExtensionGapSec = 2.5;

struct StartupToggle {
    std::string row_id; // Stable untranslated id, e.g. "self/super_jump".
    std::string label;  // English label when pinned.
};

inline constexpr std::string_view kStartupBlockedRows[] = {
    // Sent once to the vehicle of that moment.
    "vehicle/engine_on_off", "vehicle/lock_doors", "vehicle/hazard_lights",
    "vehicle/interior_light", "vehicle/handbrake",
    // Grab a nearby entity or take over the controls.
    "world_carry/carry_gravity_hold", "self/noclip", "camera/freecam",
    "camera_freecam/free_cam_photo_mode", "misc/pause_game",
};

// False for toggles that must not be replayed at launch: the rows above, settings the
// menu already saves itself, and pages for the current vehicle, the story or script files.
[[nodiscard]] inline bool is_startup_row_allowed(std::string_view row_id) noexcept {
    static constexpr std::string_view kPagePrefixes[] = {
        "settings", "luau_", "self_criminal_profile", "self_training",
        "world_missions", "veh_mods", "veh_extras",
    };
    if (!is_valid_row_id(row_id)) {
        return false;
    }
    const std::string_view page = row_id_page(row_id);
    return std::none_of(std::begin(kPagePrefixes), std::end(kPagePrefixes),
                        [&](std::string_view p) { return page.starts_with(p); }) &&
           std::find(std::begin(kStartupBlockedRows), std::end(kStartupBlockedRows), row_id) ==
               std::end(kStartupBlockedRows);
}

// Drops bad ids, blocked rows and duplicates, and caps the list. Never fails.
[[nodiscard]] inline std::vector<StartupToggle> sanitize_startup_toggles(std::vector<StartupToggle> items) {
    std::vector<StartupToggle> out;
    std::unordered_set<std::string> rows;
    for (auto& t : items) {
        if (out.size() >= kMaxStartupToggles) {
            break;
        }
        if (!is_startup_row_allowed(t.row_id) || !rows.insert(t.row_id).second) {
            continue;
        }
        t.label = sanitize_row_binding_label(t.label);
        out.push_back(std::move(t));
    }
    return out;
}

// Applies the pinned rows once. `apply(row_id)` returns false while the row
// does not exist (yet); such rows are retried until kStartupToggleGiveUpSec.
// Luau rows share custom_menu_cmd.json, which holds one command, so extension rows are
// applied kStartupToggleExtensionGapSec apart. A row waiting for its turn is never given up on.
class StartupToggleRunner {
public:
    explicit StartupToggleRunner(std::vector<StartupToggle> items = {}) : pending_(std::move(items)) {}

    [[nodiscard]] bool done() const noexcept { return pending_.empty(); }

    // Returns the rows given up on this call. `now_sec` is a monotonic clock.
    template <class ApplyFn>
    std::vector<StartupToggle> poll(bool ready, double now_sec, ApplyFn apply) {
        if (done()) {
            return {};
        }
        if (!ready) {
            ready_since_.reset(); // loading screen or stalled script: start over
            return {};
        }
        if (!ready_since_) {
            ready_since_ = now_sec;
            next_try_ = now_sec + kStartupToggleDelaySec;
        }
        if (now_sec < next_try_) {
            return {};
        }
        next_try_ = now_sec + kStartupToggleRetrySec;
        const bool give_up = now_sec - *ready_since_ >= kStartupToggleGiveUpSec;
        std::vector<StartupToggle> left;
        std::vector<StartupToggle> missing;
        for (auto& t : pending_) {
            const bool extension = t.row_id.starts_with("ext_") || t.row_id.starts_with("extensions/");
            if (extension && now_sec < next_extension_) {
                left.push_back(std::move(t)); // a later poll
            } else if (apply(t.row_id)) {
                if (extension) {
                    next_extension_ = now_sec + kStartupToggleExtensionGapSec;
                }
            } else {
                (give_up ? missing : left).push_back(std::move(t));
            }
        }
        pending_ = std::move(left);
        return missing;
    }

private:
    std::vector<StartupToggle> pending_;
    std::optional<double> ready_since_;
    double next_try_ = 0.0;
    double next_extension_ = 0.0;
};

// One line for all rows given up on: the first name and how many more, as a toast
// replaces the previous one. `translate(label)` returns the name to show.
template <class TranslateFn>
[[nodiscard]] std::string describe_missing_startup_toggles(const std::vector<StartupToggle>& missing,
                                                           TranslateFn translate) {
    if (missing.empty()) {
        return {};
    }
    const StartupToggle& first = missing.front();
    std::string out = translate(first.label.empty() ? first.row_id : first.label);
    if (missing.size() > 1u) {
        out += " (+" + std::to_string(missing.size() - 1u) + ")";
    }
    return out;
}

[[nodiscard]] inline std::size_t find_row_binding(const std::vector<RowKeyBinding>& items,
                                                  std::string_view row_id) noexcept {
    for (std::size_t i = 0u; i < items.size(); ++i) {
        if (items[i].row_id == row_id) {
            return i;
        }
    }
    return static_cast<std::size_t>(-1);
}

// ---------------------------------------------------------------------------
// "Is the bound row still there?" cache for the Key Bindings page
// ---------------------------------------------------------------------------
//
// Checking a binding means building its row's page, and some pages are large
// catalogs. The Key Bindings page is rebuilt often, so the answers are cached
// per row id. Each check builds a page once and answers every binding on it.
// A binding never checked before is checked at once; of the stale answers,
// only `max_stale_pages` pages are rebuilt per call (oldest first), so an open
// Key Bindings page never rebuilds every bound page in one frame.

struct RowAvailabilityEntry {
    bool available = false;
    std::chrono::steady_clock::time_point checked{};
};
using RowAvailabilityCache = std::unordered_map<std::string, RowAvailabilityEntry>;

[[nodiscard]] inline std::vector<std::string> row_availability_pages_to_check(
    const std::vector<RowKeyBinding>& items,
    const RowAvailabilityCache& cache,
    std::chrono::steady_clock::time_point now,
    std::chrono::steady_clock::duration max_age,
    std::size_t max_stale_pages) {
    std::vector<std::string> pages;
    auto add_page = [&pages](std::string_view page) {
        if (!page.empty() && std::find(pages.begin(), pages.end(), page) == pages.end()) {
            pages.emplace_back(page);
        }
    };
    struct Stale {
        std::string_view page;
        std::chrono::steady_clock::time_point checked;
    };
    std::vector<Stale> stale;
    for (const auto& b : items) {
        const auto it = cache.find(b.row_id);
        if (it == cache.end()) {
            add_page(row_id_page(b.row_id));
        } else if (now - it->second.checked > max_age) {
            stale.push_back({row_id_page(b.row_id), it->second.checked});
        }
    }
    std::stable_sort(stale.begin(), stale.end(),
                     [](const Stale& a, const Stale& b) { return a.checked < b.checked; });
    std::size_t taken = 0u;
    for (const auto& s : stale) {
        if (taken >= max_stale_pages) {
            break;
        }
        if (s.page.empty() || std::find(pages.begin(), pages.end(), s.page) != pages.end()) {
            continue;
        }
        pages.emplace_back(s.page);
        ++taken;
    }
    return pages;
}

// ---------------------------------------------------------------------------
// Conflict checks
// ---------------------------------------------------------------------------

// One virtual key held by an addon, a Luau script, or another plugin.
// Modifiers are ignored: the key is never shared.
struct ReservedChord {
    KeyChord chord{};
    std::string owner;
};

struct RowBindingConflictContext {
    std::array<int, 2> menu_toggle_vks{0x2D, 0x2D}; // Insert by default
    std::vector<int> quick_hotkey_vks;               // Non-zero Quick Hotkeys
    std::vector<ReservedChord> reserved;             // Addon / script keys
};

// Toast-safe owner: control characters dropped, 48 bytes, empty becomes nothing.
[[nodiscard]] inline std::string addon_owner_label(std::string_view owner) {
    std::string out;
    out.reserve(owner.size() < 48u ? owner.size() : 48u);
    for (const char ch : owner) {
        const auto uc = static_cast<unsigned char>(ch);
        if (uc < 0x20u || uc == 0x7Fu) {
            continue;
        }
        out.push_back(ch);
        if (out.size() == 48u) {
            break;
        }
    }
    std::size_t begin = 0u;
    while (begin < out.size() && out[begin] == ' ') {
        ++begin;
    }
    std::size_t end = out.size();
    while (end > begin && out[end - 1u] == ' ') {
        --end;
    }
    return out.substr(begin, end - begin);
}

[[nodiscard]] inline std::string key_label_for_vk(int vk) {
    if (const char* name = key_name_for_vk(vk)) {
        return name;
    }
    return "that key";
}

enum class RowBindVerdict : std::uint8_t {
    Ok,     // Store it.
    Warn,   // Store it, but tell the player why it may surprise them.
    Refuse, // Do not store it.
};

struct RowBindCheck {
    RowBindVerdict verdict = RowBindVerdict::Ok;
    std::string reason;                                     // English, for a toast.
    std::size_t conflict_index = static_cast<std::size_t>(-1); // Binding that already uses the chord.
};

[[nodiscard]] inline RowBindCheck check_row_binding(const KeyChord& chord,
                                                    std::string_view row_id,
                                                    const std::vector<RowKeyBinding>& existing,
                                                    const RowBindingConflictContext& ctx) {
    RowBindCheck out{};
    auto refuse = [&](std::string why) {
        out.verdict = RowBindVerdict::Refuse;
        out.reason = std::move(why);
        return out;
    };
    if (!is_valid_row_id(row_id)) {
        return refuse("This row cannot be bound");
    }
    if (!chord.valid() || !is_bindable_vk(chord.vk)) {
        return refuse("This key cannot be bound");
    }
    // Windows closes the game on Alt+F4, and a binding fires with the menu
    // closed, so nothing would keep the keystroke from the game.
    if (is_forbidden_row_chord(chord)) {
        return refuse("Alt+F4 closes the game");
    }
    // The menu opens on its key unless Alt is held, whatever else is held.
    bool alt_menu_key = false;
    for (int vk : ctx.menu_toggle_vks) {
        if (vk != 0 && chord.vk == vk) {
            if (!chord.alt) {
                return refuse(std::string(key_name_for_vk(vk)) + " opens the menu");
            }
            alt_menu_key = true;
        }
    }
    // Quick Hotkeys fire on the bare key, whatever modifiers are held.
    for (int vk : ctx.quick_hotkey_vks) {
        if (vk != 0 && chord.vk == vk) {
            return refuse(std::string(key_name_for_vk(vk)) + " is already a Quick Hotkey");
        }
    }
    // Addon and script hotkeys own the virtual key, modifiers included.
    for (const ReservedChord& held : ctx.reserved) {
        if (held.chord.vk != 0 && held.chord.vk == chord.vk) {
            const std::string who = addon_owner_label(held.owner);
            return refuse(key_label_for_vk(chord.vk) + " is used by " + (who.empty() ? "an addon" : who));
        }
    }
    for (std::size_t i = 0u; i < existing.size(); ++i) {
        if (existing[i].chord == chord && existing[i].row_id != row_id) {
            out.conflict_index = i;
            const std::string who = existing[i].label.empty() ? existing[i].row_id : existing[i].label;
            return refuse(format_key_chord(chord) + " is already bound to " + who);
        }
    }
    if (find_row_binding(existing, row_id) == static_cast<std::size_t>(-1) &&
        existing.size() >= kMaxRowKeyBindings) {
        return refuse("All " + std::to_string(kMaxRowKeyBindings) + " key bindings are in use");
    }
    if (alt_menu_key) {
        out.verdict = RowBindVerdict::Warn;
        out.reason = "without Alt, " + std::string(key_name_for_vk(chord.vk)) + " opens the menu";
        return out;
    }
    if (chord.vk == kRowBindVkF2 && !chord.has_modifier()) {
        out.verdict = RowBindVerdict::Warn;
        out.reason = "vise-mnk also uses F2";
        return out;
    }
    const bool plain_game_key = !chord.has_modifier() &&
        ((chord.vk >= '0' && chord.vk <= '9') || (chord.vk >= 'A' && chord.vk <= 'Z') ||
         chord.vk == 0x20 || chord.vk == 0x09 || chord.vk == 0x04 || chord.vk == 0x05 || chord.vk == 0x06);
    if (plain_game_key) {
        out.verdict = RowBindVerdict::Warn;
        out.reason = "the game still gets this key too";
    }
    return out;
}

// An addon claiming VK. The same owner may claim that key again.
// A key the menu opens on, a Quick Hotkey, a row binding, or another addon
// is refused, and the reason names who has it.
[[nodiscard]] inline RowBindCheck check_addon_hotkey(int vk,
                                                     std::string_view owner,
                                                     const std::vector<RowKeyBinding>& menu_bindings,
                                                     const RowBindingConflictContext& ctx) {
    RowBindCheck out{};
    auto refuse = [&](std::string why) {
        out.verdict = RowBindVerdict::Refuse;
        out.reason = std::move(why);
        return out;
    };
    const std::string who = addon_owner_label(owner);
    if (who.empty()) {
        return refuse("An addon needs a name");
    }
    if (!is_bindable_vk(vk)) {
        return refuse("This key cannot be bound");
    }
    for (const int toggle : ctx.menu_toggle_vks) {
        if (toggle != 0 && toggle == vk) {
            return refuse(key_label_for_vk(vk) + " opens the menu");
        }
    }
    for (const int quick : ctx.quick_hotkey_vks) {
        if (quick != 0 && quick == vk) {
            return refuse(key_label_for_vk(vk) + " is already a Quick Hotkey");
        }
    }
    for (const RowKeyBinding& binding : menu_bindings) {
        if (binding.chord.vk == vk) {
            const std::string row = binding.label.empty() ? binding.row_id : binding.label;
            return refuse(key_label_for_vk(vk) + " is already bound to " + row);
        }
    }
    for (const ReservedChord& held : ctx.reserved) {
        if (held.chord.vk == vk && addon_owner_label(held.owner) != who) {
            return refuse(key_label_for_vk(vk) + " is used by " + addon_owner_label(held.owner));
        }
    }
    return out;
}

// ---------------------------------------------------------------------------
// Firing: edge-triggered, suppressed, condition-aware
// ---------------------------------------------------------------------------

struct RowBindingFireContext {
    bool enabled = false;          // Master switch.
    bool foreground = false;       // Game window focused.
    bool menu_open = false;        // Menu visible.
    bool text_prompt_open = false; // Search, text prompt or key capture active.
    bool natives_ready = false;    // Script thread / natives live.
    bool in_vehicle = false;
    bool allow_resume = false;     // Menu owns a world pause, even if ticks stopped.
};

[[nodiscard]] inline bool row_bindings_suppressed(const RowBindingFireContext& ctx) noexcept {
    return !ctx.enabled || !ctx.foreground || ctx.menu_open || ctx.text_prompt_open ||
           (!ctx.natives_ready && !ctx.allow_resume);
}

struct RowBindingPollResult {
    std::vector<std::size_t> fired;        // Indices into the binding list, in list order.
    std::vector<std::size_t> wrong_state;  // Pressed, but the on-foot/in-vehicle condition said no.
};

// One run per press: when a bound key goes down, the most specific binding on
// it whose modifiers are held fires (extra Ctrl/Shift are tolerated, Alt must
// match). Holding the key never repeats. While suppressed (menu or
// prompt open, game unfocused, switch off) the key states are only latched, so
// a key held through the menu closing does not fire on the first open frame.
class RowBindingPoller {
public:
    void reset() noexcept { prev_.fill(false); }

    template <class KeyDownFn>
    [[nodiscard]] RowBindingPollResult poll(const std::vector<RowKeyBinding>& bindings,
                                            const RowBindingFireContext& ctx,
                                            KeyDownFn&& key_down) {
        RowBindingPollResult out{};
        if (bindings.empty()) {
            prev_.fill(false);
            return out;
        }
        std::array<bool, 256> now{};
        std::array<bool, 256> queried{};
        for (const auto& b : bindings) {
            if (!b.chord.valid()) {
                continue;
            }
            const auto idx = static_cast<std::size_t>(b.chord.vk);
            if (!queried[idx]) {
                queried[idx] = true;
                now[idx] = static_cast<bool>(key_down(b.chord.vk));
            }
        }
        if (!row_bindings_suppressed(ctx)) {
            const bool ctrl = static_cast<bool>(key_down(kRowBindVkControl));
            const bool alt = static_cast<bool>(key_down(kRowBindVkMenu));
            const bool shift = static_cast<bool>(key_down(kRowBindVkShift));
            // Most specific match per key that went down: among the bindings
            // on that key whose Alt matches and whose Ctrl/Shift are all held,
            // the one with the most modifiers wins (the exact chord when it is
            // bound; ties go to the earlier binding). So a bare F9 still fires
            // while Shift (sprint) or Ctrl is held, Ctrl+F9 wins over F9 while
            // Ctrl is held, and nothing without Alt fires while Alt is held.
            std::array<int, 256> best{};
            best.fill(-1);
            std::array<int, 256> best_score{};
            for (std::size_t i = 0u; i < bindings.size(); ++i) {
                const auto& b = bindings[i];
                if (!b.chord.valid()) {
                    continue;
                }
                const auto idx = static_cast<std::size_t>(b.chord.vk);
                if (!now[idx] || prev_[idx]) {
                    continue; // No new press of this key.
                }
                if (b.chord.alt != alt || (b.chord.ctrl && !ctrl) || (b.chord.shift && !shift)) {
                    continue;
                }
                const int score = (b.chord.ctrl ? 1 : 0) + (b.chord.shift ? 1 : 0);
                if (best[idx] < 0 || score > best_score[idx]) {
                    best[idx] = static_cast<int>(i);
                    best_score[idx] = score;
                }
            }
            for (std::size_t i = 0u; i < bindings.size(); ++i) {
                const auto& b = bindings[i];
                if (!b.chord.valid() || best[static_cast<std::size_t>(b.chord.vk)] != static_cast<int>(i)) {
                    continue;
                }
                if (!ctx.natives_ready && b.row_id != "misc/pause_game") continue;
                if (bind_condition_allows(b.condition, ctx.in_vehicle)) {
                    out.fired.push_back(i);
                } else {
                    out.wrong_state.push_back(i);
                }
            }
        }
        for (std::size_t vk = 0u; vk < prev_.size(); ++vk) {
            prev_[vk] = queried[vk] && now[vk];
        }
        return out;
    }

private:
    std::array<bool, 256> prev_{};
};

// ---------------------------------------------------------------------------
// "Press a key to bind" capture
// ---------------------------------------------------------------------------

enum class KeyCaptureEvent : std::uint8_t {
    None,      // Still waiting.
    Bound,     // `out` holds the chord.
    Cleared,   // Delete: remove the row's binding.
    Cancelled, // Esc.
};

// Waits until every non-modifier key is up (so the Ctrl+K that started the
// capture is not captured), then takes the first key that goes down together
// with the Ctrl/Alt/Shift held at that moment. Keys that cannot be bound
// (Enter, modifiers alone, mouse left/right) are ignored.
//
// After Bound / Cleared / Cancelled the machine drains: the caller keeps the
// prompt up (so the overlays keep routing keys to it and away from menu
// navigation) until poll_drain() reports every non-modifier key released.
// Otherwise the captured key, still held on the next frame, would reach the
// overlay's Enter/Space/Left/Right/Back pollers as a fresh press and run the
// row that was just bound.
class KeyCaptureMachine {
public:
    void start() noexcept {
        armed_ = false;
        draining_ = false;
    }

    [[nodiscard]] bool draining() const noexcept { return draining_; }

    // True once nothing that can end or feed a capture is held any more.
    template <class KeyDownFn>
    [[nodiscard]] bool poll_drain(KeyDownFn&& key_down) {
        if (!draining_) {
            return true;
        }
        for (const auto& e : kKeyNames) {
            if (static_cast<bool>(key_down(e.vk))) {
                return false;
            }
        }
        draining_ = false;
        return true;
    }

    template <class KeyDownFn>
    [[nodiscard]] KeyCaptureEvent poll(KeyDownFn&& key_down, KeyChord& out) {
        const KeyCaptureEvent ev = poll_keys(key_down, out);
        if (ev != KeyCaptureEvent::None) {
            draining_ = true;
        }
        return ev;
    }

    [[nodiscard]] bool armed() const noexcept { return armed_; }

private:
    template <class KeyDownFn>
    [[nodiscard]] KeyCaptureEvent poll_keys(KeyDownFn&& key_down, KeyChord& out) {
        if (draining_) {
            return KeyCaptureEvent::None;
        }
        bool any_down = false;
        int first_bindable = 0;
        bool esc = false;
        bool del = false;
        for (const auto& e : kKeyNames) {
            if (!static_cast<bool>(key_down(e.vk))) {
                continue;
            }
            any_down = true;
            if (e.vk == kRowBindVkEscape) {
                esc = true;
            } else if (e.vk == kRowBindVkDelete) {
                del = true;
            } else if (first_bindable == 0 && is_bindable_vk(e.vk)) {
                first_bindable = e.vk;
            }
        }
        if (!armed_) {
            if (!any_down) {
                armed_ = true;
            }
            return KeyCaptureEvent::None;
        }
        if (esc) {
            return KeyCaptureEvent::Cancelled;
        }
        if (del) {
            return KeyCaptureEvent::Cleared;
        }
        if (first_bindable == 0) {
            return KeyCaptureEvent::None;
        }
        out = KeyChord{};
        out.vk = first_bindable;
        out.ctrl = static_cast<bool>(key_down(kRowBindVkControl));
        out.alt = static_cast<bool>(key_down(kRowBindVkMenu));
        out.shift = static_cast<bool>(key_down(kRowBindVkShift));
        return KeyCaptureEvent::Bound;
    }

    bool armed_ = false;
    bool draining_ = false;
};

// Edge detector for the Ctrl+K capture chord.
[[nodiscard]] inline bool poll_capture_trigger(bool& was_down, bool ctrl_down, bool k_down) noexcept {
    const bool down = ctrl_down && k_down;
    const bool edge = down && !was_down;
    was_down = down;
    return edge;
}

} // namespace vise_menu
