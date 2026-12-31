#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <mutex>

namespace vise::luau {

namespace evdev {

// Standard Linux input-event-codes.h constants (numeric values so the mapping
// and state machine compile and test identically on Windows and Linux without
// requiring <linux/input.h> or X11).
inline constexpr std::uint16_t kEvSyn = 0x00u;
inline constexpr std::uint16_t kEvKey = 0x01u;

inline constexpr std::uint16_t kSynReport = 0x00u;
inline constexpr std::uint16_t kSynDropped = 0x03u;

inline constexpr std::int32_t kKeyRelease = 0;
inline constexpr std::int32_t kKeyPress = 1;
inline constexpr std::int32_t kKeyRepeat = 2;

inline constexpr std::uint16_t kKeyMax = 0x2FFu;
inline constexpr std::size_t kKeyBitmapBytes = (static_cast<std::size_t>(kKeyMax) + 1u + 7u) / 8u;

// Keyboard keycodes (Linux KEY_*).
inline constexpr std::uint16_t kKeyEsc = 1u;
inline constexpr std::uint16_t kKey1 = 2u;
inline constexpr std::uint16_t kKey2 = 3u;
inline constexpr std::uint16_t kKey3 = 4u;
inline constexpr std::uint16_t kKey4 = 5u;
inline constexpr std::uint16_t kKey5 = 6u;
inline constexpr std::uint16_t kKey6 = 7u;
inline constexpr std::uint16_t kKey7 = 8u;
inline constexpr std::uint16_t kKey8 = 9u;
inline constexpr std::uint16_t kKey9 = 10u;
inline constexpr std::uint16_t kKey0 = 11u;
inline constexpr std::uint16_t kKeyMinus = 12u;
inline constexpr std::uint16_t kKeyEqual = 13u;
inline constexpr std::uint16_t kKeyBackspace = 14u;
inline constexpr std::uint16_t kKeyTab = 15u;
inline constexpr std::uint16_t kKeyQ = 16u;
inline constexpr std::uint16_t kKeyW = 17u;
inline constexpr std::uint16_t kKeyE = 18u;
inline constexpr std::uint16_t kKeyR = 19u;
inline constexpr std::uint16_t kKeyT = 20u;
inline constexpr std::uint16_t kKeyY = 21u;
inline constexpr std::uint16_t kKeyU = 22u;
inline constexpr std::uint16_t kKeyI = 23u;
inline constexpr std::uint16_t kKeyO = 24u;
inline constexpr std::uint16_t kKeyP = 25u;
inline constexpr std::uint16_t kKeyLeftBrace = 26u;
inline constexpr std::uint16_t kKeyRightBrace = 27u;
inline constexpr std::uint16_t kKeyEnter = 28u;
inline constexpr std::uint16_t kKeyLeftCtrl = 29u;
inline constexpr std::uint16_t kKeyA = 30u;
inline constexpr std::uint16_t kKeyS = 31u;
inline constexpr std::uint16_t kKeyD = 32u;
inline constexpr std::uint16_t kKeyF = 33u;
inline constexpr std::uint16_t kKeyG = 34u;
inline constexpr std::uint16_t kKeyH = 35u;
inline constexpr std::uint16_t kKeyJ = 36u;
inline constexpr std::uint16_t kKeyK = 37u;
inline constexpr std::uint16_t kKeyL = 38u;
inline constexpr std::uint16_t kKeySemicolon = 39u;
inline constexpr std::uint16_t kKeyApostrophe = 40u;
inline constexpr std::uint16_t kKeyGrave = 41u;
inline constexpr std::uint16_t kKeyLeftShift = 42u;
inline constexpr std::uint16_t kKeyBackslash = 43u;
inline constexpr std::uint16_t kKeyZ = 44u;
inline constexpr std::uint16_t kKeyX = 45u;
inline constexpr std::uint16_t kKeyC = 46u;
inline constexpr std::uint16_t kKeyV = 47u;
inline constexpr std::uint16_t kKeyB = 48u;
inline constexpr std::uint16_t kKeyN = 49u;
inline constexpr std::uint16_t kKeyM = 50u;
inline constexpr std::uint16_t kKeyComma = 51u;
inline constexpr std::uint16_t kKeyDot = 52u;
inline constexpr std::uint16_t kKeySlash = 53u;
inline constexpr std::uint16_t kKeyRightShift = 54u;
inline constexpr std::uint16_t kKeyKpAsterisk = 55u;
inline constexpr std::uint16_t kKeyLeftAlt = 56u;
inline constexpr std::uint16_t kKeySpace = 57u;
inline constexpr std::uint16_t kKeyCapsLock = 58u;
inline constexpr std::uint16_t kKeyF1 = 59u;
inline constexpr std::uint16_t kKeyF2 = 60u;
inline constexpr std::uint16_t kKeyF3 = 61u;
inline constexpr std::uint16_t kKeyF4 = 62u;
inline constexpr std::uint16_t kKeyF5 = 63u;
inline constexpr std::uint16_t kKeyF6 = 64u;
inline constexpr std::uint16_t kKeyF7 = 65u;
inline constexpr std::uint16_t kKeyF8 = 66u;
inline constexpr std::uint16_t kKeyF9 = 67u;
inline constexpr std::uint16_t kKeyF10 = 68u;
inline constexpr std::uint16_t kKeyKp7 = 71u;
inline constexpr std::uint16_t kKeyKp8 = 72u;
inline constexpr std::uint16_t kKeyKp9 = 73u;
inline constexpr std::uint16_t kKeyKpMinus = 74u;
inline constexpr std::uint16_t kKeyKp4 = 75u;
inline constexpr std::uint16_t kKeyKp5 = 76u;
inline constexpr std::uint16_t kKeyKp6 = 77u;
inline constexpr std::uint16_t kKeyKpPlus = 78u;
inline constexpr std::uint16_t kKeyKp1 = 79u;
inline constexpr std::uint16_t kKeyKp2 = 80u;
inline constexpr std::uint16_t kKeyKp3 = 81u;
inline constexpr std::uint16_t kKeyKp0 = 82u;
inline constexpr std::uint16_t kKeyKpDot = 83u;
inline constexpr std::uint16_t kKeyF11 = 87u;
inline constexpr std::uint16_t kKeyF12 = 88u;
inline constexpr std::uint16_t kKeyKpEnter = 96u;
inline constexpr std::uint16_t kKeyRightCtrl = 97u;
inline constexpr std::uint16_t kKeyKpSlash = 98u;
inline constexpr std::uint16_t kKeyRightAlt = 100u;
inline constexpr std::uint16_t kKeyHome = 102u;
inline constexpr std::uint16_t kKeyUp = 103u;
inline constexpr std::uint16_t kKeyPageUp = 104u;
inline constexpr std::uint16_t kKeyLeft = 105u;
inline constexpr std::uint16_t kKeyRight = 106u;
inline constexpr std::uint16_t kKeyEnd = 107u;
inline constexpr std::uint16_t kKeyDown = 108u;
inline constexpr std::uint16_t kKeyPageDown = 109u;
inline constexpr std::uint16_t kKeyInsert = 110u;
inline constexpr std::uint16_t kKeyDelete = 111u;
inline constexpr std::uint16_t kKeyPause = 119u;
inline constexpr std::uint16_t kKeyF13 = 183u;
inline constexpr std::uint16_t kKeyF14 = 184u;
inline constexpr std::uint16_t kKeyF15 = 185u;
inline constexpr std::uint16_t kKeyF16 = 186u;
inline constexpr std::uint16_t kKeyF17 = 187u;
inline constexpr std::uint16_t kKeyF18 = 188u;
inline constexpr std::uint16_t kKeyF19 = 189u;
inline constexpr std::uint16_t kKeyF20 = 190u;
inline constexpr std::uint16_t kKeyF21 = 191u;
inline constexpr std::uint16_t kKeyF22 = 192u;
inline constexpr std::uint16_t kKeyF23 = 193u;
inline constexpr std::uint16_t kKeyF24 = 194u;

// Mouse button codes (Linux BTN_*).
inline constexpr std::uint16_t kBtnLeft = 0x110u;
inline constexpr std::uint16_t kBtnRight = 0x111u;
inline constexpr std::uint16_t kBtnMiddle = 0x112u;
inline constexpr std::uint16_t kBtnSide = 0x113u;
inline constexpr std::uint16_t kBtnExtra = 0x114u;

} // namespace evdev

// Maps a VISE / Win32 virtual-key code in [0, 255] to its primary Linux evdev
// keycode (KEY_* or BTN_*), or -1 if unmapped or out of range.
int vk_to_evdev_code(int vk) noexcept;

// Maps a VISE / Win32 virtual-key code that spans two physical Linux evdev keys
// (VK_SHIFT, VK_CONTROL, VK_MENU, VK_RETURN) to its secondary Linux evdev
// keycode (e.g. KEY_RIGHTSHIFT, KEY_RIGHTCTRL, KEY_RIGHTALT, KEY_KPENTER), or -1.
int vk_to_evdev_secondary_code(int vk) noexcept;

// Maps a Linux evdev keycode (KEY_* or BTN_*) back to its canonical VISE / Win32
// virtual-key code in [0, 255], or -1 if unmapped.
int evdev_code_to_vk(int evdev_code) noexcept;

// Cross-platform live key state tracker backed by an evdev-compatible key bitmap.
class EvdevKeyState {
public:
    void reset() noexcept;
    void apply_event(std::uint16_t type, std::uint16_t code, std::int32_t value) noexcept;
    void apply_key_bitmap(const std::uint8_t* bits, std::size_t byte_len) noexcept;
    void set_key_bitmap(const std::uint8_t* bits, std::size_t byte_len) noexcept;
    void merge_from(const EvdevKeyState& other) noexcept;

    bool is_evdev_key_down(std::uint16_t code) const noexcept;
    bool is_vk_down(int vk) const noexcept;

private:
    std::array<std::uint8_t, evdev::kKeyBitmapBytes> pressed_{};
};

// Opt-in, zero-X11, zero-thread Linux evdev input backend.
// On Linux:
//   - Controlled by VISE_LINUX_INPUT (1/true/on/yes to auto-scan readable
//     /dev/input/event* keyboard/mouse devices; 0/false/off/no to disable) or
//     VISE_LINUX_INPUT_DEV (/dev/input/eventX, or colon/comma-separated paths).
//   - Opens devices with O_RDONLY | O_NONBLOCK | O_CLOEXEC, initializes key
//     state via EVIOCGKEY, and drains struct input_event on poll().
//   - Gracefully falls back to no-op if unconfigured, unreadable, or sandboxed.
// On non-Linux platforms:
//   - Device operations are safe no-ops; state tracking and event injection
//     remain testable cross-platform.
class LinuxEvdevBackend {
public:
    static constexpr std::size_t kMaxDevices = 16u;
    static constexpr std::size_t kPendingBufferBytes = 32u;

    LinuxEvdevBackend() = default;
    ~LinuxEvdevBackend();

    LinuxEvdevBackend(const LinuxEvdevBackend&) = delete;
    LinuxEvdevBackend& operator=(const LinuxEvdevBackend&) = delete;

    // Lazily opens configured evdev devices (on Linux) and drains pending events.
    void poll() noexcept;

    // Polls (if active) and returns whether vk is currently pressed.
    bool is_vk_down(int vk) noexcept;

    // Closes all open file descriptors and clears tracked key state.
    void shutdown() noexcept;

    // Returns the number of currently open evdev device file descriptors (0 when
    // disabled, sandboxed, or on non-Linux platforms).
    std::size_t open_device_count() const noexcept;

private:
    struct DeviceSlot {
        int fd = -1;
        std::uint64_t dev_id = 0u;
        std::uint64_t ino_id = 0u;
        EvdevKeyState state{};
        std::array<std::uint8_t, kPendingBufferBytes> pending{};
        std::size_t pending_len = 0u;
    };

    void ensure_initialized_locked() noexcept;
    void poll_locked() noexcept;
    void close_all_locked() noexcept;
    void rebuild_aggregate_state_locked() noexcept;

    mutable std::mutex mutex_{};
    EvdevKeyState state_{};
    std::array<DeviceSlot, kMaxDevices> slots_{};
    std::size_t fd_count_ = 0u;
    bool initialized_ = false;
};

// Shared process-wide Linux evdev backend used by vise.input on Linux.
LinuxEvdevBackend& global_linux_evdev_backend() noexcept;

} // namespace vise::luau
