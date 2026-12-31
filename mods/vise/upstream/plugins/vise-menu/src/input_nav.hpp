#pragma once

#include "sdl3_gamepad.hpp"

#include <array>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <string>
#include <string_view>

namespace vise_menu {

// Clean-room XInput gamepad button bitmasks (documented Windows XInput ABI).
inline constexpr std::uint16_t kXInputDpadUp        = 0x0001u;
inline constexpr std::uint16_t kXInputDpadDown      = 0x0002u;
inline constexpr std::uint16_t kXInputDpadLeft      = 0x0004u;
inline constexpr std::uint16_t kXInputDpadRight     = 0x0008u;
inline constexpr std::uint16_t kXInputStart         = 0x0010u;
inline constexpr std::uint16_t kXInputBack          = 0x0020u;
inline constexpr std::uint16_t kXInputLeftShoulder  = 0x0100u;
inline constexpr std::uint16_t kXInputRightShoulder = 0x0200u;
inline constexpr std::uint16_t kXInputA             = 0x1000u;
inline constexpr std::uint16_t kXInputB             = 0x2000u;
inline constexpr std::uint16_t kXInputX             = 0x4000u;
inline constexpr std::uint16_t kXInputY             = 0x8000u;

enum class GamepadCombo : int {
    RbDpadLeft  = 0, // RB / R1 + D-Pad Left (default)
    RbA         = 1, // RB / R1 + A / Cross
    LbDpadLeft  = 2, // LB / L1 + D-Pad Left
    LbDpadRight = 3, // LB / L1 + D-Pad Right
    Count       = 4,
};

// Sentinel for hosts (such as PengVIn) that own the controller toggle hotkey externally.
inline constexpr int kGamepadComboExternal = -1;

// Rewrites the trailing toggle segment of an already-translated footer_nav_hint() string to show
// an external host's live binding (preserving translated text in zh-CN/zh-TW/tr/ko-KR).
[[nodiscard]] inline std::string format_external_footer_hint(std::string translated,
                                                             std::string_view external_toggle,
                                                             bool controller_variant) {
    const std::size_t sep = translated.rfind(" | ");
    const std::size_t tail = sep == std::string::npos ? 0u : sep + 3u;
    if (external_toggle.empty() || external_toggle == "Unbound") {
        if (sep != std::string::npos) {
            translated.resize(sep);
        }
        return translated;
    }
    const std::string_view needle = controller_variant ? std::string_view{"F4/"} : std::string_view{"F4"};
    const std::size_t pos = translated.find(needle, tail);
    if (pos != std::string::npos) {
        translated.replace(pos, needle.size(), external_toggle);
    }
    return translated;
}

[[nodiscard]] inline const char* gamepad_combo_label(int combo,
                                                     GamepadKind kind = GamepadKind::Xbox) noexcept {
    if (is_playstation_gamepad(kind)) {
        switch (static_cast<GamepadCombo>(combo)) {
            case GamepadCombo::RbA:         return "R1 + Cross";
            case GamepadCombo::LbDpadLeft:  return "L1 + D-Pad Left";
            case GamepadCombo::LbDpadRight: return "L1 + D-Pad Right";
            case GamepadCombo::RbDpadLeft:
            default:                        return "R1 + D-Pad Left";
        }
    }
    switch (static_cast<GamepadCombo>(combo)) {
        case GamepadCombo::RbA:         return "RB + A";
        case GamepadCombo::LbDpadLeft:  return "LB + D-Pad Left";
        case GamepadCombo::LbDpadRight: return "LB + D-Pad Right";
        case GamepadCombo::RbDpadLeft:
        default:                        return "RB + D-Pad Left";
    }
}

[[nodiscard]] inline const char* gamepad_combo_short_hint(int combo,
                                                          GamepadKind kind = GamepadKind::Xbox) noexcept {
    if (is_playstation_gamepad(kind)) {
        switch (static_cast<GamepadCombo>(combo)) {
            case GamepadCombo::RbA:         return "R1+Cross";
            case GamepadCombo::LbDpadLeft:  return "L1+Left";
            case GamepadCombo::LbDpadRight: return "L1+Right";
            case GamepadCombo::RbDpadLeft:
            default:                        return "R1+Left";
        }
    }
    switch (static_cast<GamepadCombo>(combo)) {
        case GamepadCombo::RbA:         return "RB+A";
        case GamepadCombo::LbDpadLeft:  return "LB+Left";
        case GamepadCombo::LbDpadRight: return "LB+Right";
        case GamepadCombo::RbDpadLeft:
        default:                        return "RB+Left";
    }
}

struct RepeatButtonState {
    static constexpr std::int64_t kInitialDelayMs  = 350;
    static constexpr std::int64_t kRepeatIntervalMs = 75;

    bool was_down = false;
    std::int64_t next_repeat_ms = 0;

    void reset() noexcept {
        was_down = false;
        next_repeat_ms = 0;
    }

    void arm_held(std::int64_t now_ms) noexcept {
        was_down = true;
        constexpr std::int64_t kMax = std::numeric_limits<std::int64_t>::max();
        next_repeat_ms = (now_ms > kMax - kInitialDelayMs) ? kMax : (now_ms + kInitialDelayMs);
    }

    [[nodiscard]] bool poll(bool is_down, std::int64_t now_ms, bool allow_repeat) noexcept {
        if (!is_down) {
            was_down = false;
            return false;
        }
        auto sat_add = [](std::int64_t base, std::int64_t delta) noexcept -> std::int64_t {
            constexpr std::int64_t kMax = std::numeric_limits<std::int64_t>::max();
            if (delta > 0 && base > kMax - delta) {
                return kMax;
            }
            return base + delta;
        };
        if (!was_down) {
            was_down = true;
            next_repeat_ms = sat_add(now_ms, kInitialDelayMs);
            return true;
        }
        if (allow_repeat && now_ms >= next_repeat_ms) {
            next_repeat_ms = sat_add(now_ms, kRepeatIntervalMs);
            return true;
        }
        return false;
    }
};

// Each toggle alias has its own edge. A held Insert must not prevent a new
// F4 press (or vice versa), and Alt+F4 must remain the window-close shortcut.
struct MenuToggleKeys {
    std::array<bool, 2> held{};

    void reset() noexcept { held = {}; }

    template <typename KeyDownFn>
    [[nodiscard]] bool poll(int primary, int secondary, bool alt, KeyDownFn&& is_down) noexcept {
        const std::array<int, 2> keys{primary, secondary};
        bool pressed = false;
        for (std::size_t i = 0; i < keys.size(); ++i) {
            const bool down = is_down(keys[i]);
            if (down && !held[i] && !(alt && keys[i] == 0x73)) {
                pressed = true;
            }
            held[i] = down;
        }
        return pressed;
    }
};

struct GamepadNavActions {
    bool toggle    = false;
    bool up        = false;
    bool down      = false;
    bool left      = false;
    bool right     = false;
    bool page_up   = false;
    bool page_down = false;
    bool select    = false;
    bool back      = false;
    bool secondary = false;

    [[nodiscard]] bool any() const noexcept {
        return toggle || up || down || left || right ||
               page_up || page_down || select || back || secondary;
    }
};

// Pure state machine translating XInput / SDL3 gamepad snapshots into debounced /
// repeatable menu navigation actions with clean chord suppression.
class GamepadNavPoller {
public:
    void reset_all() noexcept {
        toggle_.reset();
        reset_nav();
        suppress_until_release_ = false;
        suppress_key_mask_ = 0u;
    }

    void reset_nav() noexcept {
        up_.reset();
        down_.reset();
        left_.reset();
        right_.reset();
        select_.reset();
        back_.reset();
        secondary_.reset();
        lb_held_ = false;
        lb_chord_used_ = false;
        lb_repeat_ms_ = 0;
        rb_held_ = false;
        rb_chord_used_ = false;
        rb_repeat_ms_ = 0;
    }

    // Suppresses navigation until every button in `mask` is released (used when an external
    // host hotkey toggles the menu while controller buttons are still held).
    void suppress_buttons(std::uint16_t mask) noexcept {
        if (mask == 0u) {
            return;
        }
        suppress_until_release_ = true;
        suppress_key_mask_ = static_cast<std::uint16_t>(suppress_key_mask_ | mask);
        reset_nav();
    }

    void suppress_snapshot(const GamepadSnapshot& snap) noexcept {
        suppress_buttons(gamepad_snapshot_to_nav_buttons(snap));
    }

    [[nodiscard]] GamepadNavActions poll_snapshot(const GamepadSnapshot& snap,
                                                  bool menu_open,
                                                  bool gamepad_enabled,
                                                  int gamepad_combo,
                                                  std::int64_t now_ms) noexcept {
        if (!snap.connected || !gamepad_enabled) {
            reset_all();
            return GamepadNavActions{};
        }
        const std::uint16_t buttons = gamepad_snapshot_to_nav_buttons(snap);
        return poll(buttons, menu_open, gamepad_enabled, gamepad_combo, now_ms);
    }

    [[nodiscard]] GamepadNavActions poll(std::uint16_t buttons,
                                         bool menu_open,
                                         bool gamepad_enabled,
                                         int gamepad_combo,
                                         std::int64_t now_ms) noexcept {
        GamepadNavActions out{};
        if (!gamepad_enabled) {
            reset_all();
            return out;
        }

        const bool internal_toggle = gamepad_combo >= 0;
        const std::uint16_t mod_mask = internal_toggle ? combo_modifier_mask(gamepad_combo) : 0u;
        const std::uint16_t key_mask = internal_toggle ? combo_secondary_mask(gamepad_combo) : 0u;
        const bool mod_held = internal_toggle && (buttons & mod_mask) != 0u;
        const bool combo_held = mod_held && ((buttons & key_mask) != 0u);

        if (internal_toggle) {
            if (toggle_.poll(combo_held, now_ms, false)) {
                out.toggle = true;
                suppress_until_release_ = true;
                suppress_key_mask_ = key_mask;
                reset_nav();
                return out;
            }
        } else {
            toggle_.reset();
        }

        if (suppress_until_release_) {
            if (!combo_held && (buttons & suppress_key_mask_) == 0u) {
                suppress_until_release_ = false;
                suppress_key_mask_ = 0u;
            } else {
                reset_nav();
                return out;
            }
        }

        if (!menu_open) {
            reset_nav();
            return out;
        }

        // Suppress the combo's secondary button while its modifier shoulder is held
        // so opening/closing the menu never accidentally triggers nav_left/right/select.
        const bool lb_down     = (buttons & kXInputLeftShoulder) != 0u;
        const bool rb_down     = (buttons & kXInputRightShoulder) != 0u;
        const bool up_down     = (buttons & kXInputDpadUp) != 0u;
        const bool down_down   = (buttons & kXInputDpadDown) != 0u;
        const bool left_down   = ((buttons & kXInputDpadLeft) != 0u) &&
                                 !(mod_held && key_mask == kXInputDpadLeft);
        const bool right_down  = ((buttons & kXInputDpadRight) != 0u) &&
                                 !(mod_held && key_mask == kXInputDpadRight);
        const bool select_down = ((buttons & kXInputA) != 0u) &&
                                 !(mod_held && key_mask == kXInputA);
        const bool back_down   = (buttons & kXInputB) != 0u;
        const bool sec_down    = ((buttons & (kXInputX | kXInputY)) != 0u);

        out.up        = up_.poll(up_down, now_ms, true);
        out.down      = down_.poll(down_down, now_ms, true);
        out.left      = left_.poll(left_down, now_ms, true);
        out.right     = right_.poll(right_down, now_ms, true);
        out.select    = select_.poll(select_down, now_ms, false);
        out.back      = back_.poll(back_down, now_ms, false);
        out.secondary = secondary_.poll(sec_down, now_ms, false);

        // Shoulder buttons (L1/LB = Page Up, R1/RB = Page Down) fire on clean tap-release
        // or after initial hold delay when not consumed by a toggle chord, preventing
        // accidental page jumps while initiating RB/R1 or LB/L1 open/close chords.
        out.page_up   = poll_shoulder_page(lb_down, now_ms, lb_held_, lb_chord_used_, lb_repeat_ms_);
        out.page_down = poll_shoulder_page(rb_down, now_ms, rb_held_, rb_chord_used_, rb_repeat_ms_);
        return out;
    }

private:
    static std::int64_t sat_add(std::int64_t base, std::int64_t delta) noexcept {
        constexpr std::int64_t kMax = std::numeric_limits<std::int64_t>::max();
        if (delta > 0 && base > kMax - delta) {
            return kMax;
        }
        return base + delta;
    }

    [[nodiscard]] static bool poll_shoulder_page(bool is_down,
                                                 std::int64_t now_ms,
                                                 bool& was_down,
                                                 bool& chord_or_repeated,
                                                 std::int64_t& next_repeat_ms) noexcept {
        if (is_down) {
            if (!was_down) {
                was_down = true;
                chord_or_repeated = false;
                next_repeat_ms = sat_add(now_ms, RepeatButtonState::kInitialDelayMs);
                return false;
            }
            if (now_ms >= next_repeat_ms) {
                chord_or_repeated = true;
                next_repeat_ms = sat_add(now_ms, RepeatButtonState::kRepeatIntervalMs);
                return true;
            }
            return false;
        }
        const bool fire_tap = was_down && !chord_or_repeated;
        was_down = false;
        chord_or_repeated = false;
        next_repeat_ms = 0;
        return fire_tap;
    }

    [[nodiscard]] static std::uint16_t combo_modifier_mask(int combo) noexcept {
        switch (static_cast<GamepadCombo>(combo)) {
            case GamepadCombo::LbDpadLeft:
            case GamepadCombo::LbDpadRight: return kXInputLeftShoulder;
            case GamepadCombo::RbA:
            case GamepadCombo::RbDpadLeft:
            default:                        return kXInputRightShoulder;
        }
    }

    [[nodiscard]] static std::uint16_t combo_secondary_mask(int combo) noexcept {
        switch (static_cast<GamepadCombo>(combo)) {
            case GamepadCombo::RbA:         return kXInputA;
            case GamepadCombo::LbDpadRight: return kXInputDpadRight;
            case GamepadCombo::LbDpadLeft:
            case GamepadCombo::RbDpadLeft:
            default:                        return kXInputDpadLeft;
        }
    }

    RepeatButtonState toggle_{};
    RepeatButtonState up_{};
    RepeatButtonState down_{};
    RepeatButtonState left_{};
    RepeatButtonState right_{};
    RepeatButtonState select_{};
    RepeatButtonState back_{};
    RepeatButtonState secondary_{};
    bool lb_held_ = false;
    bool lb_chord_used_ = false;
    std::int64_t lb_repeat_ms_ = 0;
    bool rb_held_ = false;
    bool rb_chord_used_ = false;
    std::int64_t rb_repeat_ms_ = 0;
    bool suppress_until_release_ = false;
    std::uint16_t suppress_key_mask_ = 0u;
};

// XInput buttons consumed by vise-menu while open (masked out from game XInputGetState).
inline constexpr std::uint16_t kXInputMenuSuppressMask =
    kXInputDpadUp | kXInputDpadDown | kXInputDpadLeft | kXInputDpadRight |
    kXInputA | kXInputB | kXInputX;

[[nodiscard]] constexpr std::uint16_t gamepad_suppress_mask(bool open, bool lock_game_input) noexcept {
    if (!open) return 0u;
    return lock_game_input ? static_cast<std::uint16_t>(0xFFFFu) : kXInputMenuSuppressMask;
}

// Pure predicate deciding whether a Win32 virtual-key code should be swallowed
// from the game's WndProc / Raw Input while vise-menu is open (Issue #10).
[[nodiscard]] inline bool should_suppress_game_vk(std::uint32_t vk,
                                                  bool menu_open,
                                                  bool filter_active) noexcept {
    if (!menu_open) {
        return false;
    }

    switch (vk) {
        case 0x26u: // VK_UP
        case 0x28u: // VK_DOWN
        case 0x25u: // VK_LEFT
        case 0x27u: // VK_RIGHT
        case 0x0Du: // VK_RETURN
        case 0x08u: // VK_BACK
        case 0x21u: // VK_PRIOR (PageUp)
        case 0x22u: // VK_NEXT (PageDown)
        case 0x23u: // VK_END
        case 0x24u: // VK_HOME
        case 0x60u: // VK_NUMPAD0
        case 0x62u: // VK_NUMPAD2
        case 0x64u: // VK_NUMPAD4
        case 0x65u: // VK_NUMPAD5
        case 0x66u: // VK_NUMPAD6
        case 0x68u: // VK_NUMPAD8
        case 0xBFu: // VK_OEM_2 ('/')
            return true;
        default:
            break;
    }

    if (filter_active) {
        if ((vk >= 0x30u && vk <= 0x39u) || // '0'-'9'
            (vk >= 0x41u && vk <= 0x5Au) || // 'A'-'Z'
            (vk >= 0x60u && vk <= 0x6Fu) || // Numpad digits & ops
            (vk >= 0xBAu && vk <= 0xDFu) || // OEM punctuation
            vk == 0xE2u ||                  // VK_OEM_102 (ISO <>|)
            vk == 0x20u ||                  // VK_SPACE
            vk == 0x1Bu ||                  // VK_ESCAPE
            vk == 0x2Eu) {                  // VK_DELETE
            return true;
        }
    }

    return false;
}

// Complete list of printable Win32 virtual keys polled by filter / text-input boxes.
inline constexpr int kPrintableFilterVks[] = {
    'A','B','C','D','E','F','G','H','I','J','K','L','M',
    'N','O','P','Q','R','S','T','U','V','W','X','Y','Z',
    '0','1','2','3','4','5','6','7','8','9',
    0x60, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, // VK_NUMPAD0..9
    0x6A, 0x6B, 0x6D, 0x6E, 0x6F,                               // VK_MULTIPLY/ADD/SUBTRACT/DECIMAL/DIVIDE
    0x20,                                                       // VK_SPACE
    0xBA, 0xBB, 0xBC, 0xBD, 0xBE, 0xBF, 0xC0,                   // VK_OEM_1..3, PLUS, COMMA, MINUS, PERIOD
    0xDB, 0xDC, 0xDD, 0xDE, 0xDF, 0xE2,                         // VK_OEM_4..8, VK_OEM_102
};

// Portable US-QWERTY fallback mapping for printable ASCII (0x20..0x7E) including
// shifted digits ('@', '!', '#', etc.) and OEM punctuation ('_', '+', '~', etc.).
[[nodiscard]] inline char fallback_filter_char_us(int vk, bool shift) noexcept {
    if (vk >= 'A' && vk <= 'Z') {
        return shift ? static_cast<char>(vk) : static_cast<char>(vk + ('a' - 'A'));
    }
    if (vk >= '0' && vk <= '9') {
        if (!shift) {
            return static_cast<char>(vk);
        }
        static constexpr char kShiftedDigits[10] = {')', '!', '@', '#', '$', '%', '^', '&', '*', '('};
        return kShiftedDigits[vk - '0'];
    }
    if (vk >= 0x60 && vk <= 0x69) {
        return static_cast<char>('0' + (vk - 0x60));
    }
    switch (vk) {
        case 0x6A: return '*';
        case 0x6B: return '+';
        case 0x6D: return '-';
        case 0x6E: return '.';
        case 0x6F: return '/';
        case 0x20: return ' ';
        case 0xBA: return shift ? ':' : ';';
        case 0xBB: return shift ? '+' : '=';
        case 0xBC: return shift ? '<' : ',';
        case 0xBD: return shift ? '_' : '-';
        case 0xBE: return shift ? '>' : '.';
        case 0xBF: return shift ? '?' : '/';
        case 0xC0: return shift ? '~' : '`';
        case 0xDB: return shift ? '{' : '[';
        case 0xDC: return shift ? '|' : '\\';
        case 0xDD: return shift ? '}' : ']';
        case 0xDE: return shift ? '"' : '\'';
        case 0xE2: return shift ? '>' : '<';
        default: return '\0';
    }
}

struct KbdNavActions {
    bool toggle           = false;
    bool begin_filter     = false;
    bool clear_filter     = false;
    bool up               = false;
    bool down             = false;
    bool left             = false;
    bool right            = false;
    bool page_up          = false;
    bool page_down        = false;
    bool home             = false;
    bool end              = false;
    bool select           = false;
    bool back             = false;
    bool secondary        = false;
    bool filter_backspace = false;
    bool filter_paste     = false;
    char filter_chars[16]{};
    int  filter_char_count = 0;

    [[nodiscard]] bool any() const noexcept {
        return toggle || begin_filter || clear_filter || up || down || left || right ||
               page_up || page_down || home || end || select || back || secondary ||
               filter_backspace || filter_paste || filter_char_count > 0;
    }
};

// Pure keyboard navigation + filter/text-input state machine used by the DX12 overlay.
// Shares select/back/escape latches across normal navigation and text-input/filter modes so
// Enter/Space opening a TextInput row never double-submits or injects a leading space,
// Escape exiting text input never bleeds into nav_back(), Backspace repeats when held,
// Up/Down/PageUp/PageDown still navigate filtered lists, and unfocused windows are ignored.
class KbdNavPoller {
public:
    void reset_all() noexcept {
        toggle_.reset();
        reset_nav();
    }

    void reset_nav() noexcept {
        up_.reset();
        down_.reset();
        left_.reset();
        right_.reset();
        page_up_.reset();
        page_down_.reset();
        home_.reset();
        end_.reset();
        select_.reset();
        back_.reset();
        secondary_.reset();
        filter_activate_.reset();
        filter_esc_.reset();
        reset_filter_keys();
    }

    void reset_filter_keys() noexcept {
        filter_bs_.reset();
        filter_paste_.reset();
        for (auto& k : filter_keys_) {
            k.reset();
        }
    }

    template <typename KeyDownFn, typename CharMapFn>
    [[nodiscard]] KbdNavActions poll(bool foreground,
                                     bool menu_open,
                                     bool filter_active,
                                     bool page_searchable,
                                     bool has_filter_text,
                                     int toggle_vk_0,
                                     int toggle_vk_1,
                                     bool home_key_free,
                                     std::int64_t now_ms,
                                     KeyDownFn&& is_down,
                                     CharMapFn&& map_char) noexcept {
        KbdNavActions out{};
        if (!foreground) {
            reset_all();
            return out;
        }

        constexpr int kVkBack      = 0x08;
        constexpr int kVkTab       = 0x09;
        constexpr int kVkReturn    = 0x0D;
        constexpr int kVkShift     = 0x10;
        constexpr int kVkControl   = 0x11;
        constexpr int kVkMenu      = 0x12;
        constexpr int kVkEscape    = 0x1B;
        constexpr int kVkSpace     = 0x20;
        constexpr int kVkPrior     = 0x21;
        constexpr int kVkNext      = 0x22;
        constexpr int kVkEnd       = 0x23;
        constexpr int kVkHome      = 0x24;
        constexpr int kVkLeft      = 0x25;
        constexpr int kVkUp        = 0x26;
        constexpr int kVkRight     = 0x27;
        constexpr int kVkDown      = 0x28;
        constexpr int kVkInsert    = 0x2D;
        constexpr int kVkNumpad0   = 0x60;
        constexpr int kVkNumpad2   = 0x62;
        constexpr int kVkNumpad4   = 0x64;
        constexpr int kVkNumpad5   = 0x65;
        constexpr int kVkNumpad6   = 0x66;
        constexpr int kVkNumpad8   = 0x68;
        constexpr int kVkMultiply  = 0x6A;
        constexpr int kVkDivide    = 0x6F;
        constexpr int kVkF7        = 0x76;
        constexpr int kVkLShift    = 0xA0;
        constexpr int kVkRShift    = 0xA1;
        constexpr int kVkLControl  = 0xA2;
        constexpr int kVkRControl  = 0xA3;
        constexpr int kVkRMenu     = 0xA5;
        constexpr int kVkOem2      = 0xBF;

        const bool alt_down = is_down(kVkMenu);
        out.toggle = toggle_.poll(toggle_vk_0, toggle_vk_1, alt_down, is_down);

        if (!menu_open) {
            reset_nav();
            return out;
        }

        const bool shift = is_down(kVkShift) || is_down(kVkLShift) || is_down(kVkRShift);
        const bool ctrl  = is_down(kVkControl) || is_down(kVkLControl) || is_down(kVkRControl);
        const bool altgr = is_down(kVkRMenu) && is_down(kVkLControl);

        // Activate interactive catalog search via '/' (or Numpad '/') or Ctrl+F.
        const bool slash_chord  = (is_down(kVkOem2) && !shift && !ctrl) || is_down(kVkDivide);
        const bool ctrl_f_chord = ctrl && is_down('F');
        if (filter_activate_.poll(slash_chord || ctrl_f_chord, now_ms, false)) {
            if (!filter_active && page_searchable) {
                out.begin_filter = true;
                reset_filter_keys();
                // Pre-arm the activating key so it is never typed into the newly opened filter.
                if (ctrl_f_chord) {
                    filter_keys_[static_cast<std::size_t>('F')].arm_held(now_ms);
                }
                if (is_down(kVkOem2)) {
                    filter_keys_[static_cast<std::size_t>(kVkOem2)].arm_held(now_ms);
                }
                if (is_down(kVkDivide)) {
                    filter_keys_[static_cast<std::size_t>(kVkDivide)].arm_held(now_ms);
                }
                return out;
            }
        }

        // Escape clears an active filter/text prompt (or non-empty filter query) without bleeding into nav_back.
        const bool esc_down = is_down(kVkEscape);
        if (filter_esc_.poll(esc_down, now_ms, false)) {
            if (filter_active || has_filter_text) {
                out.clear_filter = true;
                reset_filter_keys();
                // Keep back_ latched while Escape stays physically held so the next frame never fires nav_back().
                back_.arm_held(now_ms);
                return out;
            }
        }

        if (filter_active) {
            out.up        = up_.poll(is_down(kVkUp), now_ms, true);
            out.down      = down_.poll(is_down(kVkDown), now_ms, true);
            out.page_up   = page_up_.poll(is_down(kVkPrior), now_ms, true);
            out.page_down = page_down_.poll(is_down(kVkNext), now_ms, true);
            // Share select_ with normal nav so Enter opening a TextInput row never double-submits.
            out.select = select_.poll(is_down(kVkReturn), now_ms, false);
            if (out.select && (esc_down || is_down(kVkBack))) {
                back_.arm_held(now_ms);
            }
            const bool bs_down = is_down(kVkBack);
            out.filter_backspace = filter_bs_.poll(bs_down, now_ms, true);
            const bool paste_chord = (ctrl && !altgr && is_down('V')) ||
                                     (shift && !ctrl && !altgr && is_down(kVkInsert));
            out.filter_paste = filter_paste_.poll(paste_chord, now_ms, false);
            if (out.filter_paste && is_down('V')) {
                filter_keys_[static_cast<std::size_t>('V')].arm_held(now_ms);
            }
            // Keep back_ latched if Backspace/Escape is held so exiting filter never leaks into nav_back().
            if (bs_down || esc_down) {
                back_.arm_held(now_ms);
            }
            if (!ctrl || altgr) {
                for (int vk : kPrintableFilterVks) {
                    if (filter_keys_[static_cast<std::size_t>(vk)].poll(is_down(vk), now_ms, true)) {
                        const char ch = map_char(vk, shift, altgr);
                        if (ch != '\0' && out.filter_char_count < 16) {
                            out.filter_chars[out.filter_char_count++] = ch;
                        }
                    }
                }
            }
            return out;
        }

        reset_filter_keys();

        out.up        = up_.poll(is_down(kVkUp) || is_down('W') || is_down(kVkNumpad8), now_ms, true);
        out.down      = down_.poll(is_down(kVkDown) || is_down('S') || is_down(kVkNumpad2), now_ms, true);
        out.left      = left_.poll(is_down(kVkLeft) || is_down('A') || is_down(kVkNumpad4), now_ms, true);
        out.right     = right_.poll(is_down(kVkRight) || is_down('D') || is_down(kVkNumpad6), now_ms, true);
        out.page_up   = page_up_.poll(is_down(kVkPrior), now_ms, true);
        out.page_down = page_down_.poll(is_down(kVkNext), now_ms, true);
        out.home      = home_.poll(home_key_free && is_down(kVkHome), now_ms, false);
        out.end       = end_.poll(is_down(kVkEnd), now_ms, false);
        out.select    = select_.poll(is_down(kVkReturn) || is_down(kVkSpace) || is_down(kVkNumpad5), now_ms, false);
        out.back      = back_.poll(esc_down || is_down(kVkBack) || is_down(kVkNumpad0), now_ms, false);
        out.secondary = secondary_.poll(is_down(kVkTab) || is_down(kVkF7) || is_down(kVkMultiply), now_ms, false);

        // If select fired while Space is held (e.g. opening a TextInput row with Space), pre-arm
        // filter_keys_[VK_SPACE] so the next frame never injects a leading space into the prompt.
        if (out.select && is_down(kVkSpace)) {
            filter_keys_[static_cast<std::size_t>(kVkSpace)].arm_held(now_ms);
        }
        return out;
    }

private:
    MenuToggleKeys toggle_{};
    RepeatButtonState up_{};
    RepeatButtonState down_{};
    RepeatButtonState left_{};
    RepeatButtonState right_{};
    RepeatButtonState page_up_{};
    RepeatButtonState page_down_{};
    RepeatButtonState home_{};
    RepeatButtonState end_{};
    RepeatButtonState select_{};
    RepeatButtonState back_{};
    RepeatButtonState secondary_{};
    RepeatButtonState filter_activate_{};
    RepeatButtonState filter_esc_{};
    RepeatButtonState filter_bs_{};
    RepeatButtonState filter_paste_{};
    std::array<RepeatButtonState, 256> filter_keys_{};
};

} // namespace vise_menu
