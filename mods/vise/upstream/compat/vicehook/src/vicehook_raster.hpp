#pragma once

// CPU picture of a ViceHook overlay frame, painted the way ViceHook paints it.
//
// ViceHook draws its overlay with Direct2D and DirectWrite on the CPU (software
// target, 96 dpi, grayscale text antialiasing) into a premultiplied picture that
// covers the game window. This class paints a bridge frame the same way on a
// worker thread and hands each new picture, as straight-alpha RGBA8, to a sink
// that shows it over the game (the DX12 overlay draws it as one full-viewport
// texture). Text keeps ViceHook's fonts, images their bilinear scaling, and
// drawImageAdd its additive light, so a plugin looks the same under VISE.

#include "compat_overlay.hpp"

#ifdef _WIN32
#ifndef NOMINMAX
#  define NOMINMAX
#endif
#include <windows.h>
#else
#include "vicehook_platform.hpp"
#endif

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdint>
#include <memory>
#include <mutex>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

namespace vise::compat {

// file_path is an existing font file, or null when family_utf8 names an installed family.
// Family weight 0 is 400. File weight 0 keeps the face's own weight. Id >= 64, or -1.
int vicehook_create_font(const wchar_t* file_path, const char* family_utf8, int weight, bool italic) noexcept;

// Styled text descriptor matching ViceHook's 0.21.0 VhTextStyle (minus the leading size field).
struct ViceHookTextStyle {
    int font = 0;
    float text_size = 0.0f;
    uint32_t rgba = 0u;
    uint32_t rgba_bottom = 0u;
    float outline = 0.0f;
    uint32_t outline_rgba = 0u;
    float shadow_x = 0.0f;
    float shadow_y = 0.0f;
    float shadow_blur = 0.0f;
    uint32_t shadow_rgba = 0u;
    float tracking = 0.0f;
    int no_kerning = 0;
    int align = 0;
    int fit = 0;
    float line_spacing = 0.0f;

    bool operator==(const ViceHookTextStyle&) const = default;
};

// Registers a deduplicated text style (0..255), or -1 on invalid floats / 256-style cap.
int vicehook_create_text_style(const ViceHookTextStyle& style) noexcept;
bool vicehook_get_text_style(int id, ViceHookTextStyle& out) noexcept;

// Still pictures: frames = 1, duration_ms = 0. False when the file cannot be read.
bool vicehook_image_info(const std::string& utf8_path, int& width, int& height, int& frames,
                         int& duration_ms) noexcept;

// Encodes tight 32-bit BGRA8 pixels to a PNG file via Windows Imaging Component (WIC).
bool vicehook_write_png_bgra(const std::wstring& path, uint32_t width, uint32_t height,
                             const uint8_t* bgra) noexcept;

class ViceHookRaster {
public:
    using Command = CompatOverlayState::DrawCommand;
    // Receives a w x h straight-alpha RGBA8 picture (tight rows). Called on the
    // raster thread. Returns false when the picture could not be shown.
    using SinkFn = int (*)(void* ctx, const uint8_t* rgba, uint32_t w, uint32_t h);

    ViceHookRaster() = default;
    ViceHookRaster(const ViceHookRaster&) = delete;
    ViceHookRaster& operator=(const ViceHookRaster&) = delete;
    ~ViceHookRaster();

    // Only live hosts with a foreground window provider allow desktop fallback.
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    using ForegroundFn = HWND (WINAPI*)();
#else
    using ForegroundFn = HWND (*)();
#endif
    // Starts the raster thread. False if Direct2D, DirectWrite or the thread are unavailable.
    bool start(SinkFn sink, void* sink_ctx, ForegroundFn foreground = nullptr);
    // Stops and joins the raster thread. Never call it while holding a lock the sink takes.
    void stop() noexcept;
    bool running() const noexcept { return running_.load(std::memory_order_acquire); }

    // Viewport size in pixels, from the HUD render thread.
    void set_viewport(uint32_t width, uint32_t height) noexcept;
    // Image commands carry a file path or an immutable pixel snapshot.
    void submit(std::vector<Command> commands) noexcept;
    // True while the last submitted frame draws something and its picture has been delivered.
    bool showing() const noexcept;
    HWND window_owner() const noexcept { return window_owner_.load(std::memory_order_acquire); }
    // True when the sink refused the last picture (the host could not show it).
    bool refused() const noexcept { return refused_.load(std::memory_order_acquire); }

    bool has_texture_requests() noexcept
    {
        std::lock_guard lock(mutex_);
        return !releases_.empty();
    }
    // Decodes textures ahead of time on a worker thread.
    void preload(std::vector<std::string> utf8_paths) noexcept;
    // Lets a texture's decoded pixels go (decoded again if drawn later).
    void release(std::string utf8_path) noexcept;

    // Copies the most recently painted straight-alpha RGBA8 overlay picture, if any.
    bool copy_latest_rgba(std::vector<uint8_t>& out_rgba, uint32_t& out_width,
                          uint32_t& out_height) const noexcept;

    // Paints commands synchronously into a w x h straight-alpha RGBA8 picture (tests).
    static bool paint_once(const std::vector<Command>& commands, uint32_t width, uint32_t height,
                           std::vector<uint8_t>& out_rgba);
    // Width as a fraction of viewport_w, trailing spaces included.
    // font 0 is drawText. Built-ins are 0..5. Custom ids start at 64. Any other id measures as font 0.
    static float measure_text_width(std::string_view utf8, float size,
                                    float viewport_w, float viewport_h, int font = 0) noexcept;
    // Height as a fraction of viewport_h, multi-line '\n' aware, including line leading/descent.
    static float measure_text_height(std::string_view utf8, float size,
                                     float viewport_w, float viewport_h, int font = 0) noexcept;

    struct Impl;

private:
    void thread_main(ForegroundFn foreground) noexcept;

    std::shared_ptr<Impl> impl_;
    std::atomic_int ready_{0};
    std::thread thread_;
    std::atomic_bool running_{false};
    std::atomic_bool has_content_{false};
    std::atomic_bool delivered_{false};
    std::atomic_bool refused_{false};
    std::atomic<HWND> window_owner_{nullptr};
    std::chrono::steady_clock::time_point last_hud_{};

    std::mutex mutex_;
    std::condition_variable wake_;
    bool quit_ = false;
    bool frame_ready_ = false;
    std::vector<Command> next_;
    uint32_t width_ = 0u;
    uint32_t height_ = 0u;
    std::vector<std::string> releases_;
    SinkFn sink_ = nullptr;
    void* sink_ctx_ = nullptr;

    mutable std::mutex latest_mutex_;
    std::vector<uint8_t> latest_rgba_;
    uint32_t latest_width_ = 0u;
    uint32_t latest_height_ = 0u;
};

} // namespace vise::compat
