// VISE's update reminder on PengVIn (see update_reminder_platform.hpp).
//
// Upstream's WinHTTP request becomes one http.get:
//   - URL and headers: the WinHttpOpen agent ("VISE/<version>") as User-Agent and the one added
//     header, Accept: application/vnd.github+json. WinHTTP sends no Accept of its own with
//     WINHTTP_DEFAULT_ACCEPT_TYPES; PengVIn adds Host as WinHTTP does.
//   - Timeouts: WinHttpSetTimeouts gives resolve, connect, send and receive 4 s each. PengVIn has a
//     budget for resolve + connect (connect_timeout_ms) and one for the whole request (timeout_ms):
//     connect_timeout_ms = resolve + connect = 8 s, timeout_ms = all four = 16 s (at most
//     PENGVIN_HTTP_MOST_TIMEOUT_MS). WinHTTP's receive timeout counts per read, so a body trickling
//     in under 4 s a read could outlast 16 s there; the release JSON is a few KiB and arrives in
//     one or two reads.
//   - body_cap: upstream's read loop stops at 64 KiB (kBodyCap) and parses what it read; a longer
//     body is cut at the same 64 KiB here.
//   - Threading: upstream reads and applies on a thread of its own; here done runs on a PengVIn
//     thread and applies there. UpdateReminderState is atomics and a mutex, as upstream relies on.
//   - Stopping: upstream closes the request handle and joins its thread for at most 2 s + 0.5 s,
//     leaking the session when WinHTTP ignores the close. http.cancel stops the transfer and returns
//     once no done call runs, so the session is always freed.
#include "update_reminder_platform.hpp"

#include <algorithm>
#include <atomic>
#include <cstddef>
#include <mutex>

namespace vise::port::update_reminder {

ReleaseRequest build_release_request(std::string_view version)
{
    ReleaseRequest request{};
    request.url.assign(kReleaseUrl);
    request.headers = "User-Agent: VISE/";
    request.headers.append(version.substr(0u, 64u));
    request.headers.append("\r\nAccept: application/vnd.github+json\r\n");
    request.connect_timeout_ms = kResolveTimeoutMs + kConnectTimeoutMs;
    request.timeout_ms = std::min<uint32_t>(
        kResolveTimeoutMs + kConnectTimeoutMs + kSendTimeoutMs + kReceiveTimeoutMs, PENGVIN_HTTP_MOST_TIMEOUT_MS);
    request.body_cap = kBodyCap;
    return request;
}

namespace {

// PengVIn revision suffixes (e.g. "1.1.0-pengvin.1") mark port-only rebuilds on top of an
// upstream release; under SemVer prerelease rules they would sort older than "1.1.0".
std::string_view strip_pengvin_suffix(std::string_view version) noexcept
{
    const std::size_t pos = version.find("-pengvin");
    if (pos == std::string_view::npos)
        return version;
    return version.substr(0u, pos);
}

} // namespace

AnswerOutcome handle_release_answer(vise::core::UpdateReminderState& state, std::string_view current,
                                    bool stopping, int32_t error, uint32_t status, std::string_view body)
{
    // fetch_latest: stop_ checked after the read loop; run() records nothing once stop_ is set.
    if (stopping)
        return AnswerOutcome::dropped;
    // WinHttpReceiveResponse failing, a status other than 200, no body or no tag_name: false after
    // the send, which run() records as a failed check.
    std::string tag;
    if (error != 0 || status != 200u || body.empty() || !vise::core::extract_release_tag_name(body, tag)) {
        state.note_check_failed();
        return AnswerOutcome::failed;
    }
    state.apply_fetched_release(strip_pengvin_suffix(current), tag);
    return AnswerOutcome::applied;
}

namespace {

class UpdateCheckSession {
public:
    UpdateCheckSession(const pengvin_http_api_t* http, bool reminder_enabled, bool overlay_enabled, LogFn log)
        : http_(http), overlay_enabled_(overlay_enabled), log_(log)
    {
        vise::core::update_reminder_state().set_enabled(reminder_enabled);
    }

    UpdateCheckSession(const UpdateCheckSession&) = delete;
    UpdateCheckSession& operator=(const UpdateCheckSession&) = delete;

    void start_if_enabled() noexcept
    {
        try {
            std::lock_guard<std::mutex> lock(life_mu_);
            if (stop_.load(std::memory_order_acquire) || started_ || !overlay_enabled_)
                return;
            if (!vise::core::update_reminder_state().enabled())
                return;
            started_ = true;
            // fetch_latest: a WinHttpOpen / WinHttpConnect / WinHttpOpenRequest / WinHttpSendRequest
            // that fails is an attempt that failed. A host without the call, or one refusing it, is that.
            if (http_ == nullptr || http_->get == nullptr) {
                if (log_ != nullptr)
                    log_(VISE_LOG_WARN, "update reminder: PengVIn has no HTTP call for mods; no release check");
                vise::core::update_reminder_state().note_check_failed();
                return;
            }
            const ReleaseRequest request = build_release_request(vise::core::kEmbeddedReleaseVersion);
            pengvin_http_get_t get{};
            get.size = sizeof(get);
            get.timeout_ms = request.timeout_ms;
            get.connect_timeout_ms = request.connect_timeout_ms;
            get.url = pengvin_utf8_t{reinterpret_cast<const uint8_t*>(request.url.data()), request.url.size()};
            get.headers =
                pengvin_utf8_t{reinterpret_cast<const uint8_t*>(request.headers.data()), request.headers.size()};
            get.body_cap = request.body_cap;
            get.done = &UpdateCheckSession::on_done;
            get.user = reinterpret_cast<uintptr_t>(this);
            const int64_t handle = http_->get(http_->ctx, &get);
            if (handle > 0)
                handle_ = handle;
            else
                vise::core::update_reminder_state().note_check_failed();
        } catch (...) {
        }
    }

    // request_stop + stop_and_join. done is not called once cancel returns, and a done already
    // running has finished.
    void stop() noexcept
    {
        int64_t handle = 0;
        try {
            std::lock_guard<std::mutex> lock(life_mu_);
            stop_.store(true, std::memory_order_release);
            handle = handle_;
            handle_ = 0;
        } catch (...) {
            stop_.store(true, std::memory_order_release);
        }
        if (handle > 0 && http_ != nullptr && http_->cancel != nullptr)
            http_->cancel(http_->ctx, handle);
    }

private:
    // PengVIn's thread. Takes no lock of the session's: stop() may be waiting in cancel for it.
    static void on_done(uintptr_t user, int64_t, const pengvin_http_answer_t* answer)
    {
        auto* self = reinterpret_cast<UpdateCheckSession*>(user);
        if (self == nullptr || answer == nullptr)
            return;
        try {
            auto& state = vise::core::update_reminder_state();
            const std::string_view body(answer->body != nullptr ? reinterpret_cast<const char*>(answer->body) : "",
                                        answer->body != nullptr ? static_cast<std::size_t>(answer->len) : 0u);
            const AnswerOutcome outcome =
                handle_release_answer(state, vise::core::kEmbeddedReleaseVersion,
                                      self->stop_.load(std::memory_order_acquire), answer->error, answer->status,
                                      body);
            if (outcome == AnswerOutcome::applied && !self->stop_.load(std::memory_order_acquire) &&
                state.outdated()) {
                const std::string latest = state.latest_version();
                if (!latest.empty() && self->log_ != nullptr)
                    self->log_(VISE_LOG_INFO, "update reminder: newer release " + latest);
            }
        } catch (...) {
            // run(): a throw in fetch_latest is an attempt that failed.
            try {
                if (!self->stop_.load(std::memory_order_acquire))
                    vise::core::update_reminder_state().note_check_failed();
            } catch (...) {
            }
        }
    }

    const pengvin_http_api_t* http_ = nullptr;
    bool overlay_enabled_ = false;
    LogFn log_ = nullptr;
    std::atomic<bool> stop_{false};
    std::mutex life_mu_{};
    bool started_ = false;
    int64_t handle_ = 0;
};

// g_update_check. The mutex keeps the native from using a session stop() is freeing.
std::mutex g_session_mu;
UpdateCheckSession* g_session = nullptr;

} // namespace

void start(const pengvin_http_api_t* http, bool reminder_enabled, bool overlay_enabled, LogFn log) noexcept
{
    stop();
    try {
        auto* session = new UpdateCheckSession(http, reminder_enabled, overlay_enabled, log);
        {
            std::lock_guard<std::mutex> lock(g_session_mu);
            g_session = session;
        }
        session->start_if_enabled();
    } catch (...) {
    }
}

void stop() noexcept
{
    UpdateCheckSession* owned = nullptr;
    try {
        std::lock_guard<std::mutex> lock(g_session_mu);
        owned = g_session;
        g_session = nullptr;
    } catch (...) {
        return;
    }
    if (owned == nullptr)
        return;
    owned->stop();
    delete owned;
}

void set_enabled(bool enabled) noexcept
{
    try {
        vise::core::update_reminder_state().set_enabled(enabled);
        if (enabled) {
            std::lock_guard<std::mutex> lock(g_session_mu);
            if (g_session != nullptr)
                g_session->start_if_enabled();
        }
    } catch (...) {
    }
}

vise_status_t set_native(void*, vise::core::NativeCallContext& ctx) noexcept
{
    try {
        auto& state = vise::core::update_reminder_state();
        if (ctx.arg_count >= 1u) {
            const bool on = ctx.arg_i32(0) != 0;
            state.set_enabled(on);
            if (on) {
                std::lock_guard<std::mutex> lock(g_session_mu);
                if (g_session != nullptr)
                    g_session->start_if_enabled();
            }
        }
        (void)ctx.set_return_i32(state.enabled() ? 1 : 0);
        return VISE_OK;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

WatermarkLayout layout_watermark(float display_w, float display_h, float title_w, float line_w) noexcept
{
    // ImGui::CalcTextSize rounds a width up to a whole pixel.
    const auto text_w = [](float w) { return static_cast<float>(static_cast<int>(w + 0.99999f)); };
    const float tw = text_w(title_w);
    const float lw = text_w(line_w);
    const float block_w = tw > lw ? tw : lw;
    // Two lines of the 16 px font with ItemSpacing.y 2 between them, no padding or border; the
    // auto-fit size is at least WindowMinSize.
    const float content_h = kWatermarkFontPx + kWatermarkLineGap + kWatermarkFontPx;
    const float win_w = std::max(block_w, kWatermarkMinWindow);
    const float win_h = std::max(content_h, kWatermarkMinWindow);
    // SetNextWindowPos(display - margin, pivot (1, 1)): Pos = ImTrunc(pos - size * pivot).
    const auto trunc = [](float v) { return static_cast<float>(static_cast<int>(v)); };
    const float x = trunc(display_w - kWatermarkMargin - win_w);
    const float y = trunc(display_h - kWatermarkMargin - win_h);
    WatermarkLayout out{};
    out.title_x = x + (block_w - tw);
    out.title_y = y;
    out.line_x = x + (block_w - lw);
    out.line_y = y + kWatermarkFontPx + kWatermarkLineGap;
    return out;
}

void draw_watermark(const vise::core::UpdateReminderState& state, const vise_draw_api_v1& draw) noexcept
{
    try {
        if (!state.watermark_visible())
            return;
        const std::string update_line = state.watermark_update_line();
        if (update_line.empty())
            return;
        if (draw.viewport_width <= 0.0f || draw.viewport_height <= 0.0f)
            return;
        if (draw.size < offsetof(vise_draw_api_v1, measure_text_px) + sizeof(void*) || draw.draw_text_px == nullptr ||
            draw.measure_text_px == nullptr)
            return;
        const std::string_view title = vise::core::kOutdatedWatermarkTitle;
        const vise_str_view_t title_sv{title.data(), title.size()};
        const vise_str_view_t line_sv{update_line.data(), update_line.size()};
        float title_w = 0.0f;
        float line_w = 0.0f;
        float unused_h = 0.0f;
        draw.measure_text_px(draw.ctx, title_sv, kWatermarkFontPx, VISE_TEXT_WEIGHT_REGULAR, &title_w, &unused_h);
        draw.measure_text_px(draw.ctx, line_sv, kWatermarkFontPx, VISE_TEXT_WEIGHT_REGULAR, &line_w, &unused_h);
        const WatermarkLayout at = layout_watermark(draw.viewport_width, draw.viewport_height, title_w, line_w);
        draw.draw_text_px(draw.ctx, at.title_x, at.title_y, title_sv, kWatermarkFontPx, VISE_TEXT_WEIGHT_REGULAR,
                          kWatermarkGrey, kWatermarkGrey, kWatermarkGrey, kWatermarkAlpha, VISE_TEXT_ALIGN_LEFT);
        draw.draw_text_px(draw.ctx, at.line_x, at.line_y, line_sv, kWatermarkFontPx, VISE_TEXT_WEIGHT_REGULAR,
                          kWatermarkGrey, kWatermarkGrey, kWatermarkGrey, kWatermarkAlpha, VISE_TEXT_ALIGN_LEFT);
    } catch (...) {
    }
}

} // namespace vise::port::update_reminder
