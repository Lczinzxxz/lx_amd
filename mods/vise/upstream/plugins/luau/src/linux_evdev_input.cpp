#include "linux_evdev_input.hpp"

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>

#if defined(__linux__)
#include <cerrno>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dirent.h>
#include <fcntl.h>
#include <linux/input.h>
#include <string_view>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <unistd.h>
#endif

namespace vise::luau {

namespace {

struct VkEvdevEntry {
    int vk;
    std::uint16_t evdev;
};

// Complete canonical 1:1 mapping for all 114 non-generic VISE virtual keys.
// Generic modifiers (VK_SHIFT=0x10, VK_CONTROL=0x11, VK_MENU=0x12) map to
// their left physical key as primary and right physical key as secondary.
constexpr std::array<VkEvdevEntry, 114> kCanonicalVkEvdevTable{{
    // Mouse buttons (5)
    {0x01, evdev::kBtnLeft},
    {0x02, evdev::kBtnRight},
    {0x04, evdev::kBtnMiddle},
    {0x05, evdev::kBtnSide},
    {0x06, evdev::kBtnExtra},

    // Editing & Navigation (17 non-generic)
    {0x08, evdev::kKeyBackspace},
    {0x09, evdev::kKeyTab},
    {0x0D, evdev::kKeyEnter},
    {0x13, evdev::kKeyPause},
    {0x14, evdev::kKeyCapsLock},
    {0x1B, evdev::kKeyEsc},
    {0x20, evdev::kKeySpace},
    {0x21, evdev::kKeyPageUp},
    {0x22, evdev::kKeyPageDown},
    {0x23, evdev::kKeyEnd},
    {0x24, evdev::kKeyHome},
    {0x25, evdev::kKeyLeft},
    {0x26, evdev::kKeyUp},
    {0x27, evdev::kKeyRight},
    {0x28, evdev::kKeyDown},
    {0x2D, evdev::kKeyInsert},
    {0x2E, evdev::kKeyDelete},

    // Digits 0..9 (10)
    {0x30, evdev::kKey0},
    {0x31, evdev::kKey1},
    {0x32, evdev::kKey2},
    {0x33, evdev::kKey3},
    {0x34, evdev::kKey4},
    {0x35, evdev::kKey5},
    {0x36, evdev::kKey6},
    {0x37, evdev::kKey7},
    {0x38, evdev::kKey8},
    {0x39, evdev::kKey9},

    // Letters A..Z (26)
    {0x41, evdev::kKeyA},
    {0x42, evdev::kKeyB},
    {0x43, evdev::kKeyC},
    {0x44, evdev::kKeyD},
    {0x45, evdev::kKeyE},
    {0x46, evdev::kKeyF},
    {0x47, evdev::kKeyG},
    {0x48, evdev::kKeyH},
    {0x49, evdev::kKeyI},
    {0x4A, evdev::kKeyJ},
    {0x4B, evdev::kKeyK},
    {0x4C, evdev::kKeyL},
    {0x4D, evdev::kKeyM},
    {0x4E, evdev::kKeyN},
    {0x4F, evdev::kKeyO},
    {0x50, evdev::kKeyP},
    {0x51, evdev::kKeyQ},
    {0x52, evdev::kKeyR},
    {0x53, evdev::kKeyS},
    {0x54, evdev::kKeyT},
    {0x55, evdev::kKeyU},
    {0x56, evdev::kKeyV},
    {0x57, evdev::kKeyW},
    {0x58, evdev::kKeyX},
    {0x59, evdev::kKeyY},
    {0x5A, evdev::kKeyZ},

    // Numpad (15)
    {0x60, evdev::kKeyKp0},
    {0x61, evdev::kKeyKp1},
    {0x62, evdev::kKeyKp2},
    {0x63, evdev::kKeyKp3},
    {0x64, evdev::kKeyKp4},
    {0x65, evdev::kKeyKp5},
    {0x66, evdev::kKeyKp6},
    {0x67, evdev::kKeyKp7},
    {0x68, evdev::kKeyKp8},
    {0x69, evdev::kKeyKp9},
    {0x6A, evdev::kKeyKpAsterisk},
    {0x6B, evdev::kKeyKpPlus},
    {0x6D, evdev::kKeyKpMinus},
    {0x6E, evdev::kKeyKpDot},
    {0x6F, evdev::kKeyKpSlash},

    // Function keys F1..F24 (24)
    {0x70, evdev::kKeyF1},
    {0x71, evdev::kKeyF2},
    {0x72, evdev::kKeyF3},
    {0x73, evdev::kKeyF4},
    {0x74, evdev::kKeyF5},
    {0x75, evdev::kKeyF6},
    {0x76, evdev::kKeyF7},
    {0x77, evdev::kKeyF8},
    {0x78, evdev::kKeyF9},
    {0x79, evdev::kKeyF10},
    {0x7A, evdev::kKeyF11},
    {0x7B, evdev::kKeyF12},
    {0x7C, evdev::kKeyF13},
    {0x7D, evdev::kKeyF14},
    {0x7E, evdev::kKeyF15},
    {0x7F, evdev::kKeyF16},
    {0x80, evdev::kKeyF17},
    {0x81, evdev::kKeyF18},
    {0x82, evdev::kKeyF19},
    {0x83, evdev::kKeyF20},
    {0x84, evdev::kKeyF21},
    {0x85, evdev::kKeyF22},
    {0x86, evdev::kKeyF23},
    {0x87, evdev::kKeyF24},

    // Left/Right Modifiers (6)
    {0xA0, evdev::kKeyLeftShift},
    {0xA1, evdev::kKeyRightShift},
    {0xA2, evdev::kKeyLeftCtrl},
    {0xA3, evdev::kKeyRightCtrl},
    {0xA4, evdev::kKeyLeftAlt},
    {0xA5, evdev::kKeyRightAlt},

    // Punctuation & Single-Char Symbols (11)
    {0xBA, evdev::kKeySemicolon},
    {0xBB, evdev::kKeyEqual},
    {0xBC, evdev::kKeyComma},
    {0xBD, evdev::kKeyMinus},
    {0xBE, evdev::kKeyDot},
    {0xBF, evdev::kKeySlash},
    {0xC0, evdev::kKeyGrave},
    {0xDB, evdev::kKeyLeftBrace},
    {0xDC, evdev::kKeyBackslash},
    {0xDD, evdev::kKeyRightBrace},
    {0xDE, evdev::kKeyApostrophe},
}};

constexpr std::array<int, 256> build_vk_to_evdev_lut() noexcept
{
    std::array<int, 256> lut{};
    for (int& slot : lut)
        slot = -1;
    for (const auto& entry : kCanonicalVkEvdevTable)
        lut[static_cast<std::size_t>(entry.vk)] = static_cast<int>(entry.evdev);
    // Generic modifiers default to their left physical key as primary.
    lut[0x10] = static_cast<int>(evdev::kKeyLeftShift);
    lut[0x11] = static_cast<int>(evdev::kKeyLeftCtrl);
    lut[0x12] = static_cast<int>(evdev::kKeyLeftAlt);
    return lut;
}

constexpr std::array<int, static_cast<std::size_t>(evdev::kKeyMax) + 1u> build_evdev_to_vk_lut() noexcept
{
    std::array<int, static_cast<std::size_t>(evdev::kKeyMax) + 1u> lut{};
    for (int& slot : lut)
        slot = -1;
    for (const auto& entry : kCanonicalVkEvdevTable)
        lut[static_cast<std::size_t>(entry.evdev)] = entry.vk;
    // Secondary physical Enter key on numpad maps back to VK_RETURN.
    lut[static_cast<std::size_t>(evdev::kKeyKpEnter)] = 0x0D;
    return lut;
}

constexpr auto kVkToEvdevLut = build_vk_to_evdev_lut();
constexpr auto kEvdevToVkLut = build_evdev_to_vk_lut();

#if defined(__linux__)

bool test_bit_in_bytes(const std::uint8_t* bits, std::size_t byte_len, std::size_t bit) noexcept
{
    const std::size_t byte_idx = bit / 8u;
    if (byte_idx >= byte_len)
        return false;
    return (bits[byte_idx] & static_cast<std::uint8_t>(1u << (bit % 8u))) != 0u;
}

static_assert(sizeof(struct input_event) <= LinuxEvdevBackend::kPendingBufferBytes);

bool equals_ascii_icase(std::string_view a, std::string_view b) noexcept
{
    if (a.size() != b.size())
        return false;
    for (std::size_t i = 0u; i < a.size(); ++i) {
        char ca = a[i];
        char cb = b[i];
        if (ca >= 'A' && ca <= 'Z')
            ca = static_cast<char>(ca - 'A' + 'a');
        if (cb >= 'A' && cb <= 'Z')
            cb = static_cast<char>(cb - 'A' + 'a');
        if (ca != cb)
            return false;
    }
    return true;
}

bool parse_env_truthy(const char* value) noexcept
{
    if (!value || !value[0])
        return false;
    const std::string_view sv(value);
    return sv == "1" || equals_ascii_icase(sv, "true") || equals_ascii_icase(sv, "on") ||
           equals_ascii_icase(sv, "yes");
}

bool parse_env_falsy(const char* value) noexcept
{
    if (!value || !value[0])
        return false;
    const std::string_view sv(value);
    return sv == "0" || equals_ascii_icase(sv, "false") || equals_ascii_icase(sv, "off") ||
           equals_ascii_icase(sv, "no");
}

bool is_event_device_name(const char* name) noexcept
{
    if (!name || std::strncmp(name, "event", 5) != 0 || name[5] == '\0')
        return false;
    for (const char* p = name + 5; *p != '\0'; ++p) {
        if (*p < '0' || *p > '9')
            return false;
    }
    return true;
}

// glibc declares the request as unsigned long, musl as int. Preserve the
// kernel's request bits without an implicit narrowing conversion.
template <typename Request>
constexpr Request ioctl_request(int (*)(int, Request, ...), unsigned long bits) noexcept
{
    return static_cast<Request>(bits);
}

bool device_has_keyboard_or_mouse_keys(int fd) noexcept
{
    std::array<std::uint8_t, (EV_MAX + 1 + 7) / 8> ev_bits{};
    if (::ioctl(fd, ioctl_request(&::ioctl, EVIOCGBIT(0, ev_bits.size())), ev_bits.data()) < 0)
        return false;
    if (!test_bit_in_bytes(ev_bits.data(), ev_bits.size(), EV_KEY))
        return false;

    std::array<std::uint8_t, evdev::kKeyBitmapBytes> key_bits{};
    if (::ioctl(fd, ioctl_request(&::ioctl, EVIOCGBIT(EV_KEY, key_bits.size())), key_bits.data()) < 0)
        return false;

    return test_bit_in_bytes(key_bits.data(), key_bits.size(), evdev::kKeyEsc) ||
           test_bit_in_bytes(key_bits.data(), key_bits.size(), evdev::kKeySpace) ||
           test_bit_in_bytes(key_bits.data(), key_bits.size(), evdev::kKeyA) ||
           test_bit_in_bytes(key_bits.data(), key_bits.size(), evdev::kKeyEnter) ||
           test_bit_in_bytes(key_bits.data(), key_bits.size(), evdev::kBtnLeft);
}

void sync_fd_key_bitmap(int fd, EvdevKeyState& state) noexcept
{
    std::array<std::uint8_t, evdev::kKeyBitmapBytes> live_bits{};
    if (::ioctl(fd, ioctl_request(&::ioctl, EVIOCGKEY(live_bits.size())), live_bits.data()) >= 0)
        state.apply_key_bitmap(live_bits.data(), live_bits.size());
}

#endif // defined(__linux__)

} // namespace

int vk_to_evdev_code(int vk) noexcept
{
    if (vk < 0 || vk > 255)
        return -1;
    return kVkToEvdevLut[static_cast<std::size_t>(vk)];
}

int vk_to_evdev_secondary_code(int vk) noexcept
{
    switch (vk) {
    case 0x0D: return static_cast<int>(evdev::kKeyKpEnter);
    case 0x10: return static_cast<int>(evdev::kKeyRightShift);
    case 0x11: return static_cast<int>(evdev::kKeyRightCtrl);
    case 0x12: return static_cast<int>(evdev::kKeyRightAlt);
    default: return -1;
    }
}

int evdev_code_to_vk(int evdev_code) noexcept
{
    if (evdev_code < 0 || evdev_code > static_cast<int>(evdev::kKeyMax))
        return -1;
    return kEvdevToVkLut[static_cast<std::size_t>(evdev_code)];
}

void EvdevKeyState::reset() noexcept
{
    pressed_.fill(0u);
}

void EvdevKeyState::apply_event(std::uint16_t type, std::uint16_t code, std::int32_t value) noexcept
{
    if (type != evdev::kEvKey || code > evdev::kKeyMax)
        return;

    const std::size_t byte_idx = static_cast<std::size_t>(code) / 8u;
    const auto mask = static_cast<std::uint8_t>(1u << (code % 8u));
    if (value == evdev::kKeyRelease) {
        pressed_[byte_idx] = static_cast<std::uint8_t>(pressed_[byte_idx] & ~mask);
    } else if (value == evdev::kKeyPress || value == evdev::kKeyRepeat) {
        pressed_[byte_idx] = static_cast<std::uint8_t>(pressed_[byte_idx] | mask);
    }
}

void EvdevKeyState::apply_key_bitmap(const std::uint8_t* bits, std::size_t byte_len) noexcept
{
    if (!bits || byte_len == 0u)
        return;
    const std::size_t count = std::min(byte_len, pressed_.size());
    for (std::size_t i = 0u; i < count; ++i)
        pressed_[i] = static_cast<std::uint8_t>(pressed_[i] | bits[i]);
}

void EvdevKeyState::set_key_bitmap(const std::uint8_t* bits, std::size_t byte_len) noexcept
{
    reset();
    apply_key_bitmap(bits, byte_len);
}

void EvdevKeyState::merge_from(const EvdevKeyState& other) noexcept
{
    for (std::size_t i = 0u; i < pressed_.size(); ++i)
        pressed_[i] = static_cast<std::uint8_t>(pressed_[i] | other.pressed_[i]);
}

bool EvdevKeyState::is_evdev_key_down(std::uint16_t code) const noexcept
{
    if (code > evdev::kKeyMax)
        return false;
    const std::size_t byte_idx = static_cast<std::size_t>(code) / 8u;
    const auto mask = static_cast<std::uint8_t>(1u << (code % 8u));
    return (pressed_[byte_idx] & mask) != 0u;
}

bool EvdevKeyState::is_vk_down(int vk) const noexcept
{
    const int primary = vk_to_evdev_code(vk);
    if (primary < 0)
        return false;
    if (is_evdev_key_down(static_cast<std::uint16_t>(primary)))
        return true;
    const int secondary = vk_to_evdev_secondary_code(vk);
    if (secondary >= 0 && is_evdev_key_down(static_cast<std::uint16_t>(secondary)))
        return true;
    return false;
}

LinuxEvdevBackend::~LinuxEvdevBackend()
{
    shutdown();
}

void LinuxEvdevBackend::rebuild_aggregate_state_locked() noexcept
{
    state_.reset();
    for (std::size_t i = 0u; i < fd_count_; ++i)
        state_.merge_from(slots_[i].state);
}

void LinuxEvdevBackend::ensure_initialized_locked() noexcept
{
    if (initialized_)
        return;
    initialized_ = true;

#if defined(__linux__)
    const char* opt_env = std::getenv("VISE_LINUX_INPUT");
    if (parse_env_falsy(opt_env))
        return;

    auto is_duplicate_device = [this](std::uint64_t dev_id, std::uint64_t ino_id) noexcept {
        for (std::size_t i = 0u; i < fd_count_; ++i) {
            if (slots_[i].dev_id == dev_id && slots_[i].ino_id == ino_id)
                return true;
        }
        return false;
    };

    const char* dev_env = std::getenv("VISE_LINUX_INPUT_DEV");
    if (dev_env && dev_env[0] != '\0') {
        const std::string_view list(dev_env);
        std::size_t pos = 0u;
        while (pos < list.size() && fd_count_ < kMaxDevices) {
            std::size_t sep = list.find_first_of(":,", pos);
            if (sep == std::string_view::npos)
                sep = list.size();
            const std::string_view item = list.substr(pos, sep - pos);
            pos = (sep < list.size()) ? (sep + 1u) : list.size();
            if (item.empty() || item.size() >= 512u)
                continue;
            char path_buf[512]{};
            std::memcpy(path_buf, item.data(), item.size());
            path_buf[item.size()] = '\0';
            const int fd = ::open(path_buf, O_RDONLY | O_NONBLOCK | O_CLOEXEC);
            if (fd < 0)
                continue;
            struct stat st{};
            if (::fstat(fd, &st) != 0 || S_ISDIR(st.st_mode)) {
                ::close(fd);
                continue;
            }
            const auto dev_id = static_cast<std::uint64_t>(st.st_dev);
            const auto ino_id = static_cast<std::uint64_t>(st.st_ino);
            if (is_duplicate_device(dev_id, ino_id)) {
                ::close(fd);
                continue;
            }
            DeviceSlot& slot = slots_[fd_count_++];
            slot = DeviceSlot{};
            slot.fd = fd;
            slot.dev_id = dev_id;
            slot.ino_id = ino_id;
            sync_fd_key_bitmap(fd, slot.state);
        }
        rebuild_aggregate_state_locked();
        return;
    }

    if (!parse_env_truthy(opt_env))
        return;

    DIR* dir = ::opendir("/dev/input");
    if (!dir)
        return;

    while (fd_count_ < kMaxDevices) {
        const struct dirent* ent = ::readdir(dir);
        if (!ent)
            break;
        if (!is_event_device_name(ent->d_name))
            continue;
        char path_buf[512]{};
        const int written = std::snprintf(path_buf, sizeof(path_buf), "/dev/input/%s", ent->d_name);
        if (written <= 0 || static_cast<std::size_t>(written) >= sizeof(path_buf))
            continue;
        const int fd = ::open(path_buf, O_RDONLY | O_NONBLOCK | O_CLOEXEC);
        if (fd < 0)
            continue;
        struct stat st{};
        if (::fstat(fd, &st) != 0 || S_ISDIR(st.st_mode) || !device_has_keyboard_or_mouse_keys(fd)) {
            ::close(fd);
            continue;
        }
        const auto dev_id = static_cast<std::uint64_t>(st.st_dev);
        const auto ino_id = static_cast<std::uint64_t>(st.st_ino);
        if (is_duplicate_device(dev_id, ino_id)) {
            ::close(fd);
            continue;
        }
        DeviceSlot& slot = slots_[fd_count_++];
        slot = DeviceSlot{};
        slot.fd = fd;
        slot.dev_id = dev_id;
        slot.ino_id = ino_id;
        sync_fd_key_bitmap(fd, slot.state);
    }
    ::closedir(dir);
    rebuild_aggregate_state_locked();
#endif
}

void LinuxEvdevBackend::poll_locked() noexcept
{
    ensure_initialized_locked();

#if defined(__linux__)
    if (fd_count_ == 0u)
        return;

    bool state_changed = false;
    std::size_t idx = 0u;
    while (idx < fd_count_) {
        DeviceSlot& slot = slots_[idx];
        const int fd = slot.fd;
        bool device_lost = false;
        bool slot_resync = false;

        // Bounded non-blocking drain per poll so a noisy device cannot stall a tick.
        for (int batch = 0; batch < 8; ++batch) {
            std::array<std::uint8_t, sizeof(struct input_event) * 32u> raw_buf{};
            if (slot.pending_len > 0u)
                std::memcpy(raw_buf.data(), slot.pending.data(), slot.pending_len);
            const std::size_t read_cap = raw_buf.size() - slot.pending_len;
            const ssize_t bytes = ::read(fd, raw_buf.data() + slot.pending_len, read_cap);
            if (bytes > 0) {
                const std::size_t total_bytes =
                    slot.pending_len + static_cast<std::size_t>(bytes);
                const std::size_t count = total_bytes / sizeof(struct input_event);
                const std::size_t consumed = count * sizeof(struct input_event);
                const std::size_t rem = total_bytes - consumed;
                for (std::size_t j = 0u; j < count; ++j) {
                    struct input_event ev{};
                    std::memcpy(&ev, raw_buf.data() + j * sizeof(struct input_event), sizeof(ev));
                    if (ev.type == evdev::kEvSyn && ev.code == evdev::kSynDropped) {
                        slot_resync = true;
                    } else {
                        slot.state.apply_event(ev.type, ev.code, ev.value);
                    }
                }
                if (rem > 0u)
                    std::memcpy(slot.pending.data(), raw_buf.data() + consumed, rem);
                slot.pending_len = rem;
                if (count > 0u)
                    state_changed = true;
                if (static_cast<std::size_t>(bytes) < read_cap)
                    break;
            } else if (bytes < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
                break;
            } else if (bytes < 0 && errno == EINTR) {
                continue;
            } else {
                device_lost = true;
                break;
            }
        }

        if (device_lost) {
            ::close(fd);
            for (std::size_t move_i = idx + 1u; move_i < fd_count_; ++move_i)
                slots_[move_i - 1u] = slots_[move_i];
            --fd_count_;
            slots_[fd_count_] = DeviceSlot{};
            state_changed = true;
        } else {
            if (slot_resync) {
                slot.state.reset();
                sync_fd_key_bitmap(fd, slot.state);
                state_changed = true;
            }
            ++idx;
        }
    }

    if (state_changed)
        rebuild_aggregate_state_locked();
#endif
}

void LinuxEvdevBackend::close_all_locked() noexcept
{
#if defined(__linux__)
    for (std::size_t i = 0u; i < fd_count_; ++i) {
        if (slots_[i].fd >= 0) {
            ::close(slots_[i].fd);
            slots_[i] = DeviceSlot{};
        }
    }
#else
    for (std::size_t i = 0u; i < fd_count_; ++i)
        slots_[i] = DeviceSlot{};
#endif
    fd_count_ = 0u;
    state_.reset();
    initialized_ = false;
}

void LinuxEvdevBackend::poll() noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    poll_locked();
}

bool LinuxEvdevBackend::is_vk_down(int vk) noexcept
{
    if (vk < 0 || vk > 255)
        return false;
    std::lock_guard<std::mutex> lock(mutex_);
    poll_locked();
    if (fd_count_ == 0u)
        return false;
    return state_.is_vk_down(vk);
}

void LinuxEvdevBackend::shutdown() noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    close_all_locked();
}

std::size_t LinuxEvdevBackend::open_device_count() const noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    return fd_count_;
}

LinuxEvdevBackend& global_linux_evdev_backend() noexcept
{
    static LinuxEvdevBackend backend{};
    return backend;
}

} // namespace vise::luau
