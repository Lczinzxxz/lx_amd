// VISE's update reminder (core_dll.cpp 0.9.7: UpdateCheckSession, set_update_reminder_native,
// UpdateCheckGuard, draw_outdated_release_watermark) on PengVIn: the one releases/latest GET goes
// through the host's http.get instead of WinHTTP, the watermark through the HUD draw API instead
// of an ImGui window. The version parsing, comparison and the live state are upstream's
// update_reminder.hpp.
#pragma once

#include <vise.h>
#include <vise/native_registry.hpp>
#include <vise/update_reminder.hpp>

#include <cstdint>
#include <string>
#include <string_view>

#include <pengvin_mod.h>

namespace vise::port::update_reminder {

// core_dll.cpp's WinHttpConnect(L"api.github.com", 443) + WinHttpOpenRequest(L"GET",
// L"/repos/letilav0/VISE/releases/latest", WINHTTP_FLAG_SECURE).
inline constexpr std::string_view kReleaseUrl{"https://api.github.com/repos/letilav0/VISE/releases/latest"};

// core_dll.cpp's WinHttpSetTimeouts(session, 4000, 4000, 4000, 4000): resolve, connect, send, receive.
inline constexpr uint32_t kResolveTimeoutMs = 4000u;
inline constexpr uint32_t kConnectTimeoutMs = 4000u;
inline constexpr uint32_t kSendTimeoutMs = 4000u;
inline constexpr uint32_t kReceiveTimeoutMs = 4000u;

// core_dll.cpp's kBodyCap: the read loop stops at 64 KiB and parses what it has.
inline constexpr uint64_t kBodyCap = 64u * 1024u;

// The watermark (draw_outdated_release_watermark): kMargin, the ImGui default font (16 px, regular),
// ItemSpacing.y, the default WindowMinSize, and ImGuiCol_Text pushed as 210/210/210/110.
inline constexpr float kWatermarkMargin = 24.0f;
inline constexpr float kWatermarkFontPx = 16.0f;
inline constexpr float kWatermarkLineGap = 2.0f;
inline constexpr float kWatermarkMinWindow = 32.0f;
inline constexpr float kWatermarkGrey = 210.0f / 255.0f;
inline constexpr float kWatermarkAlpha = 110.0f / 255.0f;

struct ReleaseRequest {
    std::string url;
    std::string headers;
    uint32_t timeout_ms = 0u;
    uint32_t connect_timeout_ms = 0u;
    uint64_t body_cap = 0u;
};

// The GET upstream's fetch_latest makes, for VISE `version` (the WinHttpOpen agent is "VISE/" and
// the first 64 bytes of it; the one added header is the GitHub Accept).
[[nodiscard]] ReleaseRequest build_release_request(std::string_view version);

enum class AnswerOutcome {
    applied, // apply_fetched_release ran (fetch_latest returned true)
    failed,  // note_check_failed ran (an attempted fetch that did not apply)
    dropped, // stopping: nothing recorded, as upstream's run() when stop_ is set
};

// What fetch_latest + run() make of a finished request: transport error, status, body.
AnswerOutcome handle_release_answer(vise::core::UpdateReminderState& state, std::string_view current,
                                    bool stopping, int32_t error, uint32_t status, std::string_view body);

using LogFn = void (*)(vise_log_level_t level, const std::string& text) noexcept;

// UpdateCheckSession: created at the core's start (worker_main) with config.update_reminder and
// whether the overlay may draw (config.enable_overlay), started there and again when the native turns
// the reminder on, stopped with the core. `http` is the host's http table, or null when the host has
// none. One session at a time.
void start(const pengvin_http_api_t* http, bool reminder_enabled, bool overlay_enabled, LogFn log) noexcept;
// UpdateCheckGuard's destructor: cancels the GET (http.cancel returns once no done call runs) and
// frees the session.
void stop() noexcept;

// Live toggle from VISE Settings pause menu: updates state and triggers the release check if turned on.
void set_enabled(bool enabled) noexcept;

// VISE::_SET_UPDATE_REMINDER(enabled) -> enabled, core_dll.cpp's set_update_reminder_native.
vise_status_t set_native(void* user, vise::core::NativeCallContext& ctx) noexcept;

struct WatermarkLayout {
    float title_x = 0.0f;
    float title_y = 0.0f;
    float line_x = 0.0f;
    float line_y = 0.0f;
};

// Where the ImGui window "##vise_update_watermark" puts its two right-aligned lines: the window is
// auto-sized to the text (widths rounded up as ImGui::CalcTextSize does, at least WindowMinSize),
// pivoted at its bottom-right corner on (display - kMargin), its position truncated.
[[nodiscard]] WatermarkLayout layout_watermark(float display_w, float display_h, float title_w,
                                               float line_w) noexcept;

// draw_outdated_release_watermark on the HUD draw API: nothing unless the watermark is visible,
// there is an update line and the viewport has a size.
void draw_watermark(const vise::core::UpdateReminderState& state, const vise_draw_api_v1& draw) noexcept;

} // namespace vise::port::update_reminder
