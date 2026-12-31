#pragma once

// The decisions of VISE's QoL worker (upstream core/src/qol_worker.cpp, v0.9.7), apart from the
// calls that feed them, so they run off-game (tests/qol.rs). Every constant and rule here is
// upstream's; port/qol_platform.cpp answers each Win32 call with the PengVIn host's.

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>

namespace vise::port::qol {

// ---- Controller activity (upstream PadReader::signature) --------------------------------------

// One host pad slot as input.pad_state reads it (pengvin_pad_t's fields).
struct PadSample {
    bool connected = false;
    uint32_t buttons = 0;
    float left_trigger = 0.0f;
    float right_trigger = 0.0f;
    float left_x = 0.0f;
    float left_y = 0.0f;
    float right_x = 0.0f;
    float right_y = 0.0f;
};

// Upstream's reader mixes every pad it can see (XInput users 0-3, SDL3 pads, WinMM ids 0-7) into one
// FNV-1a signature; any change means "a controller moved". PengVIn hands every pad, whatever its
// vendor, through one slot table, so the slots are read once with upstream's XInput quantization:
// sticks to XInput's int16 range, ignored inside 7500, kept to their top 6 bits (>> 10); triggers to
// XInput's 0-255, ignored up to 40, kept to their top 4 bits (>> 4).
class PadSignature {
public:
    void mix(uint64_t v) noexcept
    {
        h_ ^= v;
        h_ *= 0x100000001b3ull;
    }
    uint64_t value() const noexcept { return h_; }

    static int16_t thumb(float v) noexcept
    {
        const float scaled = std::round(std::clamp(v, -1.0f, 1.0f) * 32767.0f);
        return static_cast<int16_t>(scaled);
    }
    static uint8_t trigger(float v) noexcept
    {
        return static_cast<uint8_t>(std::round(std::clamp(v, 0.0f, 1.0f) * 255.0f));
    }

    void add(uint32_t slot, const PadSample& pad) noexcept
    {
        if (!pad.connected)
            return;
        auto stick = [](float v) -> int16_t {
            const int16_t raw = thumb(v);
            return std::abs(raw) > 7500 ? static_cast<int16_t>(raw >> 10) : int16_t{0};
        };
        const int16_t lx = stick(pad.left_x);
        const int16_t ly = stick(pad.left_y);
        const int16_t rx = stick(pad.right_x);
        const int16_t ry = stick(pad.right_y);
        const uint8_t lt_raw = trigger(pad.left_trigger);
        const uint8_t rt_raw = trigger(pad.right_trigger);
        const uint8_t lt = lt_raw > 40 ? static_cast<uint8_t>(lt_raw >> 4) : uint8_t{0};
        const uint8_t rt = rt_raw > 40 ? static_cast<uint8_t>(rt_raw >> 4) : uint8_t{0};
        mix((static_cast<uint64_t>(slot) << 48) | pad.buttons);
        mix((static_cast<uint64_t>(static_cast<uint16_t>(lx)) << 48) |
            (static_cast<uint64_t>(static_cast<uint16_t>(ly)) << 32) |
            (static_cast<uint64_t>(static_cast<uint16_t>(rx)) << 16) |
            static_cast<uint64_t>(static_cast<uint16_t>(ry)));
        mix((static_cast<uint64_t>(lt) << 8) | rt);
    }

private:
    uint64_t h_ = 0xcbf29ce484222325ull;
};

// ---- Keyboard and mouse activity (upstream GetLastInputInfo) ------------------------------------

// GetLastInputInfo's tick moves on every keyboard or mouse input the system takes. The port counts
// the same events from the host's key and mouse callbacks: every key edge (repeats included, as
// Windows' auto-repeat is input) but the pad's PENGVIN_VK_GAMEPAD_* edges (pad input, which
// GetLastInputInfo does not count), and every mouse report that moves, scrolls or changes a button
// (the host reports the mouse every poll, moving or not).
class KbmCounter {
public:
    static constexpr bool is_pad_vk(uint8_t vk) noexcept { return vk >= 0xC3u && vk <= 0xDAu; }

    void on_key(uint8_t vk) noexcept
    {
        if (!is_pad_vk(vk))
            events_.fetch_add(1u, std::memory_order_acq_rel);
    }
    void on_mouse(uint8_t buttons, int32_t dx, int32_t dy, int32_t wheel) noexcept
    {
        const uint8_t prev = buttons_.exchange(buttons, std::memory_order_acq_rel);
        if (dx != 0)
            mouse_dx_.fetch_add(dx, std::memory_order_acq_rel);
        if (dy != 0)
            mouse_dy_.fetch_add(dy, std::memory_order_acq_rel);
        if (dx != 0 || dy != 0 || wheel != 0 || prev != buttons)
            events_.fetch_add(1u, std::memory_order_acq_rel);
    }
    uint64_t events() const noexcept { return events_.load(std::memory_order_acquire); }
    void take_mouse_delta(int64_t& dx, int64_t& dy) noexcept
    {
        dx = mouse_dx_.exchange(0, std::memory_order_acq_rel);
        dy = mouse_dy_.exchange(0, std::memory_order_acq_rel);
    }

private:
    std::atomic<uint64_t> events_{0};
    std::atomic<int64_t> mouse_dx_{0};
    std::atomic<int64_t> mouse_dy_{0};
    std::atomic<uint8_t> buttons_{0};
};

// The pointer moving over the window, or its buttons changing, outside the host's mouse reports
// (those come only while the title takes the mouse) is input as well: the worker folds the pointer
// position and held buttons it polls into the callbacks' count.
inline uint64_t kbm_signature(uint64_t events, bool has_pointer, float pointer_x, float pointer_y,
                              uint32_t mouse_buttons) noexcept
{
    PadSignature h;
    h.mix(events);
    uint32_t xb = 0;
    uint32_t yb = 0;
    if (has_pointer) {
        static_assert(sizeof(float) == sizeof(uint32_t));
        std::memcpy(&xb, &pointer_x, sizeof(xb));
        std::memcpy(&yb, &pointer_y, sizeof(yb));
    }
    h.mix((static_cast<uint64_t>(has_pointer ? 1u : 0u) << 32) | mouse_buttons);
    h.mix((static_cast<uint64_t>(xb) << 32) | yb);
    return h.value();
}

// Upstream's activity rule: the first reading is the baseline; after it, direct mouse motion takes
// priority over simultaneous HID/pad noise; otherwise a pad change makes the pad active, else a
// keyboard or mouse change makes it inactive. The cursor is hidden while the pad is active.
class ActivityTracker {
public:
    bool update(uint64_t kbm_sig, uint64_t pad_sig, bool mouse_moved = false) noexcept
    {
        if (!init_) {
            init_ = true;
            last_kbm_ = kbm_sig;
            last_pad_ = pad_sig;
        } else {
            const bool kbm_moved = (kbm_sig != last_kbm_) || mouse_moved;
            const bool pad_moved = pad_sig != last_pad_;
            last_kbm_ = kbm_sig;
            last_pad_ = pad_sig;
            if (pad_moved && !mouse_moved)
                pad_active_ = true;
            else if (kbm_moved)
                pad_active_ = false;
        }
        return pad_active_;
    }
    bool pad_active() const noexcept { return pad_active_; }

private:
    bool init_ = false;
    uint64_t last_kbm_ = 0;
    uint64_t last_pad_ = 0;
    bool pad_active_ = false;
};

// Upstream's set_cursor_hidden sends a refresh only when the wanted state changes (from shown).
class CursorState {
public:
    // True when the host must be told `hide`.
    bool change(bool hide) noexcept
    {
        const bool prev = hidden_;
        hidden_ = hide;
        return prev != hide;
    }
    // On stop: true when the cursor was hidden and must be shown again.
    bool release() noexcept
    {
        const bool was = hidden_;
        hidden_ = false;
        return was;
    }
    bool hidden() const noexcept { return hidden_; }

private:
    bool hidden_ = false;
};

// ---- Startup title screen (upstream sample_title_screen_bg) ------------------------------------

constexpr int kTitleRgb[3] = {32, 32, 44};
constexpr int kTitleTol = 16;
constexpr int kTitleBlueTol = 18;
constexpr uint64_t kTitleFlatMs = 1000;
constexpr uint64_t kTitleRetryMs = 1500;
constexpr uint32_t kTitleMaxTries = 12;
constexpr uint64_t kTitleGiveUpMs = 180000;
constexpr uint64_t kPadHoldMs = 150;
constexpr uint32_t kPadABit = 0x4u; // GameInput's A, as PENGVIN_PAD_A
constexpr uint32_t kTitlePoints = 9;
constexpr uint32_t kTitleMinSide = 200;
constexpr uint32_t kTitleMinHits = 6;

inline bool pixel_matches_title(int r, int g, int b) noexcept
{
    // Require a clear blue bias before either branch so neutral grey frames
    // (e.g. RGB(32, 32, 32)) are always rejected.
    if (b < r + 4 || b < g + 4)
        return false;
    const bool near_sdr = std::abs(r - kTitleRgb[0]) <= kTitleTol &&
                          std::abs(g - kTitleRgb[1]) <= kTitleTol &&
                          std::abs(b - kTitleRgb[2]) <= kTitleBlueTol;
    const bool dark_slate = r >= 12 && r <= 72 && std::abs(r - g) <= 10 && b <= 96;
    return near_sdr || dark_slate;
}

struct Point {
    int32_t x;
    int32_t y;
};

// Upstream's 3x3 inset interior grid on a w x h client area: false (no sample) below 200 pixels a side.
inline bool title_points(uint32_t width, uint32_t height, Point (&out)[kTitlePoints]) noexcept
{
    if (width < kTitleMinSide || height < kTitleMinSide)
        return false;
    const int w = static_cast<int>(width);
    const int h = static_cast<int>(height);
    const int xs[3] = {
        std::clamp(w * 12 / 100, 10, w - 1),
        std::clamp(w / 2, 10, w - 1),
        std::clamp(w * 88 / 100, 10, w - 1),
    };
    const int ys[3] = {
        std::clamp(h * 14 / 100, 10, h - 1),
        std::clamp(h * 46 / 100, 10, h - 1),
        std::clamp(h * 78 / 100, 10, h - 1),
    };
    for (int i = 0; i < static_cast<int>(kTitlePoints); ++i) {
        out[i].x = xs[i % 3];
        out[i].y = ys[i / 3];
    }
    return true;
}

// The sampled points (4 bytes each, R G B A) show the flat title screen when 6 of 9 match.
inline bool title_screen_matches(const uint8_t* rgba, uint32_t count) noexcept
{
    uint32_t hits = 0;
    for (uint32_t i = 0; i < count; ++i) {
        const uint8_t* p = rgba + static_cast<size_t>(i) * 4u;
        if (pixel_matches_title(p[0], p[1], p[2]))
            ++hits;
    }
    return hits >= kTitleMinHits;
}

// What one pass of the worker loop does for auto_skip_intro.
struct TitleAction {
    bool log_detected = false; // "qol: startup title screen detected (background-safe)"
    bool log_finished = false; // "qol: startup title watcher finished"
    bool press_pad_a = false;  // hold the pad's A until pad_until
    uint64_t pad_until = 0;
    bool tap_keys = false; // Shift, then Return
};

// Upstream's try/timing state machine, as its worker loop keeps it.
class TitleWatcher {
public:
    explicit TitleWatcher(bool enabled) noexcept : done_(!enabled) {}

    bool done() const noexcept { return done_; }

    // Each pass while the window is there, before the title check.
    void note_window(uint64_t now) noexcept
    {
        if (window_since_ == 0)
            window_since_ = now;
    }

    // notify_gameplay_started was called (upstream never calls it; kept as upstream has it).
    bool gameplay_started() noexcept
    {
        if (done_)
            return false;
        done_ = true;
        return true; // "qol: gameplay started; auto_skip_intro finished"
    }

    // One sample of the window. pad_filter: the pad A press can reach the title (upstream: its
    // GameInput reading hook is installed).
    TitleAction on_sample(uint64_t now, bool flat, bool pad_filter) noexcept
    {
        TitleAction act;
        if (done_)
            return act;
        if (flat) {
            if (!seen_title_) {
                seen_title_ = true;
                act.log_detected = true;
            }
            if (flat_since_ == 0)
                flat_since_ = now;
            if (tries_ < kTitleMaxTries && (now - flat_since_) >= kTitleFlatMs &&
                (now - last_try_) >= kTitleRetryMs) {
                last_try_ = now;
                ++tries_;
                if (pad_filter) {
                    act.press_pad_a = true;
                    act.pad_until = now + kPadHoldMs;
                }
                if (!pad_filter || tries_ > 2)
                    act.tap_keys = true;
            }
        } else {
            flat_since_ = 0;
            if ((seen_title_ && tries_ > 0) || (now - window_since_) >= kTitleGiveUpMs) {
                done_ = true;
                act.log_finished = true;
            }
        }
        return act;
    }

    uint32_t tries() const noexcept { return tries_; }

private:
    bool done_;
    uint64_t window_since_ = 0;
    uint64_t flat_since_ = 0;
    uint64_t last_try_ = 0;
    uint32_t tries_ = 0;
    bool seen_title_ = false;
};

// Upstream's pad A hold: set on a try, cleared at the top of the first pass at or after pad_until.
class PadPulse {
public:
    void press(uint32_t bits, uint64_t until) noexcept
    {
        bits_.store(bits, std::memory_order_release);
        until_ = until;
    }
    // Top of every pass.
    void expire(uint64_t now) noexcept
    {
        if (until_ != 0 && now >= until_) {
            bits_.store(0u, std::memory_order_release);
            until_ = 0;
        }
    }
    void clear() noexcept
    {
        bits_.store(0u, std::memory_order_release);
        until_ = 0;
    }
    // The host's pad filter: ORs the held bits into a connected pad's reading (upstream's
    // hooked_pad_state ORs them into a reading GetGamepadState answered).
    void apply(bool connected, uint32_t& buttons) const noexcept
    {
        const uint32_t inject = bits_.load(std::memory_order_acquire);
        if (connected && inject != 0u)
            buttons |= inject;
    }
    uint32_t bits() const noexcept { return bits_.load(std::memory_order_acquire); }

private:
    std::atomic<uint32_t> bits_{0};
    uint64_t until_ = 0; // worker thread only
};

} // namespace vise::port::qol
