// PengVIn port of VISE's built-in QoL worker (upstream core/src/qol_worker.cpp, v0.9.7). The worker
// loop is upstream's QolWorker::start thread body, pass for pass; its decisions are in qol_logic.hpp.
// Each Win32 call upstream makes is answered by the host:
//
//   find_game_window (EnumWindows: the process's largest visible window)
//       -> keyboard.window_state & PENGVIN_WINDOW_VISIBLE: the host has the one title window.
//   PadReader::signature (XInput users 0-3, SDL3 pads, WinMM joysticks 0-7)
//       -> input.pad_state on slots 0-7: PengVIn reads every pad, whatever its vendor, into these.
//   GetLastInputInfo (keyboard and mouse input tick)
//       -> the key and mouse reports the host hands VISE (qol_note_key / qol_note_mouse), plus the
//          pointer over the window and its buttons (input.pointer_pos, input_more.mouse_buttons) for
//          the mouse while the title does not take it.
//   ensure_cursor_hook + set_cursor_hidden (a WH_CALLWNDPROCRET hook answering WM_SETCURSOR over the
//   client area with no cursor, refreshed by a WM_SETCURSOR SendMessageTimeout)
//       -> window.set_cursor_hidden: the host hides the pointer over the title window itself; no
//          hook or refresh message is needed.
//   sample_title_screen_bg (PrintWindow(PW_RENDERFULLCONTENT) of the client area, read at the 3x3
//   grid; when focused and that missed, GetPixel of the desktop at the same points)
//       -> window.sample_shown of the same grid on the window's size: it reads the presented frame
//          whether the window is covered, unfocused or not, so the focused desktop fallback (for a
//          blank PrintWindow) has nothing left to do and is not ported; GetForegroundWindow fed only
//          that fallback.
//   ensure_pad_hook (PE section walk for the title's GameInput reading vtable, slot 22
//   GetGamepadState patched to OR the injected buttons into the reading)
//       -> the host's pad filter (pengvin_mod_callbacks_t.on_gamepad, forwarded by src/lib.rs to
//          pengvin_vise_on_gamepad): every pad reading passes through it before the title sees it,
//          so there is no table to find and upstream's "hook not installed" branch never comes.
//   post_bg_key_tap (PostMessage WM_KEYDOWN / WM_KEYUP to the window, 60 ms apart)
//       -> input_ext.inject_key down / up, 60 ms apart.
//   GetTickCount64 -> std::chrono::steady_clock in milliseconds.

#include "qol_platform.hpp"

#include "pengvin_host.hpp"
#include "qol_logic.hpp"

#include <atomic>
#include <chrono>
#include <exception>
#include <mutex>
#include <string>
#include <thread>

namespace vise::port {
namespace {

static_assert(qol::kPadABit == PENGVIN_PAD_A, "upstream's injected A is GameInput's A");

// The host's pad slots read; upstream's widest reader (WinMM) polls 8 joystick ids.
constexpr uint32_t kPadSlots = 8;

qol::KbmCounter g_kbm;
qol::PadPulse g_pad_pulse;
std::atomic<bool> g_stop{false};
std::atomic<bool> g_hide_cursor{false};
// QolWorker::notify_gameplay_started's flag. As upstream, nothing calls it: core_dll.cpp never does.
std::atomic<bool> g_gameplay_started{false};
std::mutex g_thread_mutex;
std::thread g_thread;
QolLogFn g_log = nullptr;

uint64_t now_ms() noexcept
{
    return static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                                     std::chrono::steady_clock::now().time_since_epoch())
                                     .count());
}

void log_info(const char* msg) noexcept
{
    // core_dll.cpp's callback: CoreRuntime::log(VISE_LOG_INFO, msg).
    if (!g_log)
        return;
    try {
        g_log(VISE_LOG_INFO, std::string(msg));
    } catch (...) {
    }
}

bool cursor_calls(const pengvin_host_api_t* host) noexcept
{
    return host && host->keyboard.window_state && host->input.pad_state && host->input.pointer_pos &&
           host->input_more.mouse_buttons && host->window.set_cursor_hidden;
}

bool intro_calls(const pengvin_host_api_t* host) noexcept
{
    return host && host->keyboard.window_state && host->window.sample_shown && host->input_ext.inject_key;
}

uint64_t pad_signature(const pengvin_host_api_t* host) noexcept
{
    qol::PadSignature sig;
    for (uint32_t slot = 0; slot < kPadSlots; ++slot) {
        pengvin_pad_t p{};
        qol::PadSample s;
        s.connected = host->input.pad_state(slot, &p);
        if (s.connected) {
            s.buttons = p.buttons;
            s.left_trigger = p.left_trigger;
            s.right_trigger = p.right_trigger;
            s.left_x = p.left_x;
            s.left_y = p.left_y;
            s.right_x = p.right_x;
            s.right_y = p.right_y;
        }
        sig.add(slot, s);
    }
    return sig.value();
}

uint64_t kbm_signature(const pengvin_host_api_t* host, bool& out_has_pointer, float& out_x,
                       float& out_y) noexcept
{
    out_x = 0.0f;
    out_y = 0.0f;
    out_has_pointer = host->input.pointer_pos(&out_x, &out_y);
    const uint32_t buttons = host->input_more.mouse_buttons(host->input_more.ctx);
    return qol::kbm_signature(g_kbm.events(), out_has_pointer, out_x, out_y, buttons);
}

// sample_title_screen_bg: the 3x3 inset grid of the window's client area, 6 of 9 matching blue-biased slate.
bool sample_title_screen(const pengvin_host_api_t* host) noexcept
{
    uint32_t w = 0;
    uint32_t h = 0;
    if (!host->window.sample_shown(host->window.ctx, nullptr, 0, nullptr, &w, &h))
        return false;
    qol::Point grid[qol::kTitlePoints];
    if (!qol::title_points(w, h, grid))
        return false;
    pengvin_window_point_t points[qol::kTitlePoints];
    for (uint32_t i = 0; i < qol::kTitlePoints; ++i)
        points[i] = pengvin_window_point_t{grid[i].x, grid[i].y};
    uint8_t rgba[qol::kTitlePoints * 4u] = {};
    // false when the window changed size in between: no match this pass, as a failed PrintWindow.
    if (!host->window.sample_shown(host->window.ctx, points, qol::kTitlePoints, rgba, nullptr, nullptr))
        return false;
    return qol::title_screen_matches(rgba, qol::kTitlePoints);
}

// post_bg_key_tap: key down, 60 ms, key up.
void key_tap(const pengvin_host_api_t* host, uint8_t vk) noexcept
{
    (void)host->input_ext.inject_key(host->input_ext.ctx, vk, true);
    std::this_thread::sleep_for(std::chrono::milliseconds(60));
    (void)host->input_ext.inject_key(host->input_ext.ctx, vk, false);
}

void worker(const pengvin_host_api_t* host, bool auto_skip_intro) noexcept
{
    log_info("qol: worker started");

    qol::ActivityTracker activity;
    qol::CursorState cursor;
    qol::TitleWatcher title(auto_skip_intro);
    bool have_pointer = false;
    float last_pointer_x = 0.0f;
    float last_pointer_y = 0.0f;
    {
        int64_t discard_dx = 0, discard_dy = 0;
        g_kbm.take_mouse_delta(discard_dx, discard_dy);
    }
    // The host's pad filter is part of VISE's callbacks table from load on (upstream: its
    // GameInput reading hook found and installed).
    constexpr bool kPadFilter = true;

    while (!g_stop.load(std::memory_order_acquire)) {
        const uint64_t now = now_ms();
        g_pad_pulse.expire(now);

        const uint32_t window = host->keyboard.window_state(host->keyboard.ctx);
        const bool hide_cursor = g_hide_cursor.load(std::memory_order_acquire);
        if ((window & PENGVIN_WINDOW_VISIBLE) != 0u) {
            title.note_window(now);

            if (hide_cursor) {
                bool has_ptr = false;
                float px = 0.0f;
                float py = 0.0f;
                const uint64_t kbm_sig = kbm_signature(host, has_ptr, px, py);
                int64_t rel_dx = 0, rel_dy = 0;
                g_kbm.take_mouse_delta(rel_dx, rel_dy);
                // Match upstream's > 2 px squared motion threshold so 1-count mouse jitter cannot override pad.
                bool mouse_moved = (rel_dx * rel_dx + rel_dy * rel_dy) > 4;
                if (has_ptr) {
                    if (have_pointer) {
                        const float dx = px - last_pointer_x;
                        const float dy = py - last_pointer_y;
                        if (dx * dx + dy * dy > 4.0f)
                            mouse_moved = true;
                    }
                    last_pointer_x = px;
                    last_pointer_y = py;
                    have_pointer = true;
                } else {
                    have_pointer = false;
                }
                (void)activity.update(kbm_sig, pad_signature(host), mouse_moved);
            } else {
                have_pointer = false;
                int64_t discard_dx = 0, discard_dy = 0;
                g_kbm.take_mouse_delta(discard_dx, discard_dy);
            }

            if (!title.done()) {
                if (g_gameplay_started.load(std::memory_order_acquire)) {
                    if (title.gameplay_started())
                        log_info("qol: gameplay started; auto_skip_intro finished");
                } else {
                    const bool flat = sample_title_screen(host);
                    const qol::TitleAction act = title.on_sample(now, flat, kPadFilter);
                    if (act.log_detected)
                        log_info("qol: startup title screen detected (background-safe)");
                    if (act.press_pad_a)
                        g_pad_pulse.press(qol::kPadABit, act.pad_until);
                    // Background-safe keyboard skip straight to the title (never steals focus).
                    if (act.tap_keys) {
                        key_tap(host, PENGVIN_VK_LSHIFT);
                        key_tap(host, PENGVIN_VK_RETURN);
                    }
                    if (act.log_finished)
                        log_info("qol: startup title watcher finished");
                }
            }

            if (hide_cursor) {
                if (cursor.change(activity.pad_active()))
                    host->window.set_cursor_hidden(host->window.ctx, cursor.hidden());
            } else if (cursor.release()) {
                host->window.set_cursor_hidden(host->window.ctx, false);
            }
        } else if (!hide_cursor && cursor.release()) {
            host->window.set_cursor_hidden(host->window.ctx, false);
        }

        std::this_thread::sleep_for(std::chrono::milliseconds(33));
    }

    g_pad_pulse.clear();
    // uninstall_cursor_hook: a hidden cursor is shown again.
    if (cursor.release())
        host->window.set_cursor_hidden(host->window.ctx, false);
}

} // namespace

void qol_start(const vise::core::CoreConfig& config, QolLogFn log) noexcept
{
    bool hide_cursor = config.hide_cursor;
    bool auto_skip_intro = config.auto_skip_intro;
    if (!hide_cursor && !auto_skip_intro)
        return;
    g_log = log;
    // The window calls are ABI 1.6's last table: an older PengVIn has neither feature's calls.
    const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(window);
    try {
        if (hide_cursor && !cursor_calls(host)) {
            hide_cursor = false;
            if (log)
                log(VISE_LOG_WARN, "qol: hide_cursor needs PengVIn's window.set_cursor_hidden, which this "
                                   "PengVIn does not have; continuing without it");
        }
        if (auto_skip_intro && !intro_calls(host)) {
            auto_skip_intro = false;
            if (log)
                log(VISE_LOG_WARN, "qol: auto_skip_intro needs PengVIn's window.sample_shown, which this "
                                   "PengVIn does not have; continuing without it");
        }
    } catch (...) {
    }
    if (!hide_cursor && !auto_skip_intro)
        return;

    std::scoped_lock lock(g_thread_mutex);
    g_hide_cursor.store(hide_cursor, std::memory_order_release);
    if (g_thread.joinable())
        return;
    g_stop.store(false, std::memory_order_release);
    g_gameplay_started.store(false, std::memory_order_release);
    g_pad_pulse.clear();
    try {
        g_thread = std::thread(&worker, host, auto_skip_intro);
    } catch (const std::exception& ex) {
        if (log) {
            try {
                log(VISE_LOG_WARN,
                    std::string("qol: failed to start worker thread (continuing without QoL): ") + ex.what());
            } catch (...) {
            }
        }
    } catch (...) {
        if (log)
            log(VISE_LOG_WARN, "qol: failed to start worker thread (continuing without QoL)");
    }
}

void qol_set_hide_cursor(bool on, QolLogFn log) noexcept
{
    std::scoped_lock lock(g_thread_mutex);
    if (!on) {
        g_hide_cursor.store(false, std::memory_order_release);
        return;
    }
    const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(window);
    if (!cursor_calls(host)) {
        if (log) {
            try {
                log(VISE_LOG_WARN, "qol: hide_cursor needs PengVIn's window.set_cursor_hidden, which this "
                                   "PengVIn does not have; continuing without it");
            } catch (...) {
            }
        }
        return;
    }
    g_hide_cursor.store(true, std::memory_order_release);
    if (g_thread.joinable())
        return;
    g_log = log;
    g_stop.store(false, std::memory_order_release);
    g_gameplay_started.store(false, std::memory_order_release);
    g_pad_pulse.clear();
    try {
        g_thread = std::thread(&worker, host, false);
    } catch (...) {
        g_hide_cursor.store(false, std::memory_order_release);
        if (log) {
            try {
                log(VISE_LOG_WARN, "qol: failed to lazy-start worker thread");
            } catch (...) {
            }
        }
    }
}

void qol_stop() noexcept
{
    std::scoped_lock lock(g_thread_mutex);
    g_hide_cursor.store(false, std::memory_order_release);
    g_stop.store(true, std::memory_order_release);
    if (g_thread.joinable())
        g_thread.join();
    g_pad_pulse.clear();
}

void qol_note_key(uint8_t vk) noexcept
{
    g_kbm.on_key(vk);
}

void qol_note_mouse(uint8_t buttons, int32_t dx, int32_t dy, int32_t wheel) noexcept
{
    g_kbm.on_mouse(buttons, dx, dy, wheel);
}

} // namespace vise::port

extern "C" uint32_t pengvin_vise_on_gamepad(uint32_t slot, bool connected, pengvin_pad_t* pad) noexcept
{
    (void)slot;
    if (pad)
        vise::port::g_pad_pulse.apply(connected, pad->buttons);
    return 0u; // consumes nothing
}
