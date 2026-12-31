#pragma once

#include <vise/core_runtime.h>
#include <vise/frame_gen_compat.hpp>

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <string>
#include <vector>

namespace vise::core {

// Routing state for VISE's 2D HUD fallback when the in-process DX12 Present
// hook is skipped or unavailable (e.g. frame_gen_compat = safe or auto under
// NVIDIA Streamline / DLSS-G / FSR3 Frame Generation).
enum class ExternalHudMode : std::uint8_t {
    disabled = 0,        // enable_overlay = false, session stopped, or fatal error
    standby = 1,         // waiting for DX12 installer boot settle / decision
    dx12_active = 2,     // in-process DX12 overlay owns HUD (external HUD suppressed)
    external_active = 3, // DX12 Present hook skipped/inactive -> external D3D11 overlay renders HUD
};

// Pure decision helper mapping a DX12 install result to the external HUD mode.
[[nodiscard]] constexpr ExternalHudMode external_hud_mode_for_dx12_install(
    bool overlay_enabled,
    bool dx12_succeeded,
    std::uint32_t dx12_hr,
    bool stack_overflow) noexcept
{
    if (!overlay_enabled || stack_overflow)
        return ExternalHudMode::disabled;
    if (dx12_succeeded)
        return ExternalHudMode::dx12_active;
    if (is_frame_gen_safe_skip(dx12_hr))
        return ExternalHudMode::external_active;
    return ExternalHudMode::external_active;
}

// Effective external HUD activity check, including late-loaded frame-gen slot
// restoration when auto mode initially hooked shared vtables and later restored them.
[[nodiscard]] constexpr bool external_hud_should_serve(ExternalHudMode mode,
                                                       bool dx12_slots_restored) noexcept
{
    if (mode == ExternalHudMode::external_active)
        return true;
    if (mode == ExternalHudMode::dx12_active && dx12_slots_restored)
        return true;
    return false;
}

// How many external polls with an unchanged DX12 present count mean the
// in-process hook is not the picture on screen (LMB 0.9.1 binds the Luau HUD
// bridge, then presents the menu on a different swap chain).
inline constexpr std::uint32_t kExternalHudIdlePolls = 30u;

// `idle_polls` is how many polls have seen the same `frames_rendered`.
// A DX12 hook that never presents gives the menu overlay the HUD. Once that
// hook does present, it owns the HUD again. Frame-gen external mode (no DX12
// hook) stays external.
[[nodiscard]] constexpr ExternalHudMode external_hud_mode_after_present_sample(
    ExternalHudMode mode,
    std::uint64_t frames_rendered,
    std::uint32_t idle_polls,
    bool promoted_because_idle) noexcept
{
    if (mode == ExternalHudMode::dx12_active && frames_rendered == 0u &&
        idle_polls >= kExternalHudIdlePolls)
        return ExternalHudMode::external_active;
    if (mode == ExternalHudMode::external_active && promoted_because_idle && frames_rendered > 0u)
        return ExternalHudMode::dx12_active;
    return mode;
}

class ExternalHudBuffer;

// Active per-frame recording context bound on the capture thread while HUD
// callbacks (vise.ui.on_hud / host->register_hud) execute.
class ExternalHudCaptureContext {
public:
    static constexpr std::uint32_t kMaxCommands = 8192u;
    static constexpr std::uint32_t kMaxTextBytes = 256u * 1024u;
    static constexpr std::uint32_t kMaxSingleTextBytes = 4096u;
    static constexpr int kMaxClipDepth = 32;
    static constexpr float kDefaultFontPx = 16.0f;

    void reset(float viewport_w, float viewport_h,
               vise_external_hud_measure_text_fn measure_fn = nullptr,
               void* measure_ctx = nullptr) noexcept;

    [[nodiscard]] float viewport_w() const noexcept { return viewport_w_; }
    [[nodiscard]] float viewport_h() const noexcept { return viewport_h_; }

    void record_rect(float x, float y, float w, float h,
                     float r, float g, float b, float a,
                     float rounding) noexcept;
    void record_rect_outline(float x, float y, float w, float h,
                             float r, float g, float b, float a,
                             float rounding, float thickness) noexcept;
    void record_rect_gradient(float x, float y, float w, float h,
                              float r0, float g0, float b0, float a0,
                              float r1, float g1, float b1, float a1,
                              std::int32_t direction) noexcept;
    void record_line(float x1, float y1, float x2, float y2,
                     float r, float g, float b, float a,
                     float thickness) noexcept;
    void record_text_view(float x, float y, const char* text, std::size_t len,
                          float size_px, float font_scale, std::int32_t weight,
                          float r, float g, float b, float a,
                          std::int32_t align) noexcept;
    void record_text(float x, float y, const char* text,
                     float size_px, float font_scale, std::int32_t weight,
                     float r, float g, float b, float a,
                     std::int32_t align) noexcept;
    void record_push_clip_rect(float x, float y, float w, float h) noexcept;
    void record_pop_clip_rect() noexcept;

    void measure_text_view(const char* text, std::size_t len,
                           float size_px, float font_scale, std::int32_t weight,
                           float* out_w, float* out_h) const noexcept;
    void measure_text(const char* text,
                      float size_px, float font_scale, std::int32_t weight,
                      float* out_w, float* out_h) const noexcept;

    [[nodiscard]] std::size_t save_clip_depth() const noexcept { return clip_push_stack_.size(); }
    void restore_clip_depth(std::size_t saved_depth) noexcept;
    void finish_frame() noexcept;

    [[nodiscard]] bool has_drawable_commands() const noexcept { return drawable_count_ > 0u; }
    [[nodiscard]] const std::vector<vise_external_hud_cmd_v1_t>& commands() const noexcept { return cmds_; }
    [[nodiscard]] const std::string& text_pool() const noexcept { return text_; }

private:
    void push_cmd(const vise_external_hud_cmd_v1_t& cmd, bool drawable) noexcept;

    float viewport_w_ = 0.0f;
    float viewport_h_ = 0.0f;
    vise_external_hud_measure_text_fn measure_fn_ = nullptr;
    void* measure_ctx_ = nullptr;

    std::vector<vise_external_hud_cmd_v1_t> cmds_{};
    std::string text_{};
    std::vector<std::uint8_t> clip_push_stack_{};
    int clip_push_depth_ = 0;
    std::uint32_t drawable_count_ = 0u;
};

// Thread-safe double-buffered HUD snapshot store shared between HUD producers
// (capture passes) and the external D3D11 overlay consumer.
class ExternalHudBuffer {
public:
    struct Frame {
        float viewport_w = 0.0f;
        float viewport_h = 0.0f;
        std::uint64_t generation = 0u;
        std::vector<vise_external_hud_cmd_v1_t> cmds;
        std::string text;
    };

    void set_mode(ExternalHudMode mode) noexcept;
    [[nodiscard]] ExternalHudMode mode() const noexcept
    {
        return static_cast<ExternalHudMode>(mode_.load(std::memory_order_acquire));
    }

    [[nodiscard]] bool is_external_active(bool dx12_slots_restored = false) const noexcept
    {
        return external_hud_should_serve(mode(), dx12_slots_restored);
    }

    void set_viewport_size(float w, float h) noexcept;
    void get_viewport_size(float* out_w, float* out_h) const noexcept;

    [[nodiscard]] bool has_published_commands() const noexcept
    {
        return published_non_empty_.load(std::memory_order_acquire);
    }

    // Publishes a completed capture into the front buffer. If the buffer is not
    // in an active external mode (or capture has zero drawable commands), the
    // front buffer becomes empty so stale frames can never linger.
    void publish(ExternalHudCaptureContext& capture, bool dx12_slots_restored = false) noexcept;

    // Clears the published front buffer and bumps generation if it was non-empty.
    void clear_published() noexcept;

    // Copies the latest published frame into a C-ABI poll struct.
    // Always returns 1 for a valid struct, 0 on null/invalid size.
    int read_snapshot(vise_external_hud_poll_v1_t* io_poll,
                      bool dx12_slots_restored = false) const noexcept;

private:
    std::atomic<std::uint8_t> mode_{static_cast<std::uint8_t>(ExternalHudMode::disabled)};
    std::atomic<bool> published_non_empty_{false};
    std::atomic<float> viewport_w_{0.0f};
    std::atomic<float> viewport_h_{0.0f};

    mutable std::mutex mutex_{};
    Frame published_{};
    Frame staging_{};
    std::uint64_t next_generation_ = 1u;
};

// Process-wide external HUD buffer owned by vise_core.
ExternalHudBuffer& external_hud_buffer() noexcept;

// Thread-local active capture context (non-null strictly during an external HUD
// capture pass on the calling thread; always null on DX12 Present frames).
ExternalHudCaptureContext* current_external_hud_capture() noexcept;

// RAII binder for thread-local external HUD capture.
class ScopedExternalHudCapture {
public:
    explicit ScopedExternalHudCapture(ExternalHudCaptureContext* ctx) noexcept;
    ~ScopedExternalHudCapture() noexcept;

    ScopedExternalHudCapture(const ScopedExternalHudCapture&) = delete;
    ScopedExternalHudCapture& operator=(const ScopedExternalHudCapture&) = delete;

private:
    ExternalHudCaptureContext* previous_ = nullptr;
};

// Utility to emit the bottom-right "Outdated VISE" watermark into an external
// HUD capture when the DX12 overlay is inactive.
void record_external_outdated_watermark(ExternalHudCaptureContext& capture,
                                        const char* title,
                                        std::size_t title_len,
                                        const char* update_line,
                                        std::size_t update_line_len) noexcept;

} // namespace vise::core
