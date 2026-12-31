#include <vise/external_hud.hpp>

#include <algorithm>
#include <cmath>
#include <cstring>

namespace vise::core {
namespace {

thread_local ExternalHudCaptureContext* g_tls_external_hud_capture = nullptr;

bool finite_f(float v) noexcept
{
    return std::isfinite(v);
}

float clamp01(float v) noexcept
{
    if (!std::isfinite(v) || v <= 0.0f)
        return 0.0f;
    if (v >= 1.0f)
        return 1.0f;
    return v;
}

std::size_t bounded_cstr_len(const char* text, std::size_t max_len) noexcept
{
    if (text == nullptr)
        return 0u;
    std::size_t len = 0u;
    while (len < max_len && text[len] != '\0')
        ++len;
    return len;
}

// Fallback UTF-8 text extent estimate used only if the external overlay has not
// yet initialized its ImGui font atlas (e.g. first wake-up probe frame).
void estimate_utf8_text_size(const char* text, std::size_t len, float font_size,
                             float* out_w, float* out_h) noexcept
{
    float w = 0.0f;
    float h = 0.0f;
    if (text != nullptr && len > 0u && std::isfinite(font_size) && font_size > 0.0f) {
        std::size_t lines = 1u;
        std::size_t cur_cols = 0u;
        std::size_t max_cols = 0u;
        for (std::size_t i = 0u; i < len; ++i) {
            const auto ch = static_cast<unsigned char>(text[i]);
            if (ch == '\n') {
                if (cur_cols > max_cols)
                    max_cols = cur_cols;
                cur_cols = 0u;
                ++lines;
            } else if ((ch & 0xC0u) != 0x80u) {
                // Count UTF-8 leading bytes as one character; CJK codepoints are wider.
                cur_cols += (ch >= 0xE0u) ? 2u : 1u;
            }
        }
        if (cur_cols > max_cols)
            max_cols = cur_cols;
        w = static_cast<float>(max_cols) * font_size * 0.52f;
        h = static_cast<float>(lines) * font_size * 1.15f;
    }
    if (out_w != nullptr)
        *out_w = w;
    if (out_h != nullptr)
        *out_h = h;
}

} // namespace

void ExternalHudCaptureContext::reset(float viewport_w, float viewport_h,
                                      vise_external_hud_measure_text_fn measure_fn,
                                      void* measure_ctx) noexcept
{
    viewport_w_ = (std::isfinite(viewport_w) && viewport_w > 0.0f) ? viewport_w : 0.0f;
    viewport_h_ = (std::isfinite(viewport_h) && viewport_h > 0.0f) ? viewport_h : 0.0f;
    measure_fn_ = measure_fn;
    measure_ctx_ = measure_ctx;
    cmds_.clear();
    text_.clear();
    clip_push_stack_.clear();
    clip_push_depth_ = 0;
    drawable_count_ = 0u;
}

void ExternalHudCaptureContext::push_cmd(const vise_external_hud_cmd_v1_t& cmd, bool drawable) noexcept
{
    if (cmds_.size() >= kMaxCommands)
        return;
    try {
        cmds_.push_back(cmd);
        if (drawable)
            ++drawable_count_;
    } catch (...) {
    }
}

void ExternalHudCaptureContext::record_rect(float x, float y, float w, float h,
                                            float r, float g, float b, float a,
                                            float rounding) noexcept
{
    if (!finite_f(x) || !finite_f(y) || !finite_f(w) || !finite_f(h) ||
        !finite_f(r) || !finite_f(g) || !finite_f(b) || !finite_f(a) || !finite_f(rounding)) {
        return;
    }
    if (w <= 0.0f || h <= 0.0f)
        return;
    const float alpha = clamp01(a);
    if (alpha <= 0.0f)
        return;

    vise_external_hud_cmd_v1_t cmd{};
    cmd.kind = static_cast<std::uint32_t>(VISE_EXT_HUD_CMD_RECT);
    cmd.x = x;
    cmd.y = y;
    cmd.w = w;
    cmd.h = h;
    cmd.r = clamp01(r);
    cmd.g = clamp01(g);
    cmd.b = clamp01(b);
    cmd.a = alpha;
    cmd.param0 = rounding < 0.0f ? 0.0f : rounding;
    push_cmd(cmd, true);
}

void ExternalHudCaptureContext::record_rect_outline(float x, float y, float w, float h,
                                                    float r, float g, float b, float a,
                                                    float rounding, float thickness) noexcept
{
    if (!finite_f(x) || !finite_f(y) || !finite_f(w) || !finite_f(h) ||
        !finite_f(r) || !finite_f(g) || !finite_f(b) || !finite_f(a) ||
        !finite_f(rounding) || !finite_f(thickness)) {
        return;
    }
    if (w <= 0.0f || h <= 0.0f)
        return;
    const float alpha = clamp01(a);
    if (alpha <= 0.0f)
        return;

    vise_external_hud_cmd_v1_t cmd{};
    cmd.kind = static_cast<std::uint32_t>(VISE_EXT_HUD_CMD_RECT_OUTLINE);
    cmd.x = x;
    cmd.y = y;
    cmd.w = w;
    cmd.h = h;
    cmd.r = clamp01(r);
    cmd.g = clamp01(g);
    cmd.b = clamp01(b);
    cmd.a = alpha;
    cmd.param0 = rounding < 0.0f ? 0.0f : rounding;
    cmd.param1 = thickness <= 0.0f ? 1.0f : thickness;
    push_cmd(cmd, true);
}

void ExternalHudCaptureContext::record_rect_gradient(float x, float y, float w, float h,
                                                     float r0, float g0, float b0, float a0,
                                                     float r1, float g1, float b1, float a1,
                                                     std::int32_t direction) noexcept
{
    if (!finite_f(x) || !finite_f(y) || !finite_f(w) || !finite_f(h) ||
        !finite_f(r0) || !finite_f(g0) || !finite_f(b0) || !finite_f(a0) ||
        !finite_f(r1) || !finite_f(g1) || !finite_f(b1) || !finite_f(a1)) {
        return;
    }
    if (w <= 0.0f || h <= 0.0f || !finite_f(x + w) || !finite_f(y + h))
        return;
    const float alpha0 = clamp01(a0);
    const float alpha1 = clamp01(a1);
    if (alpha0 <= 0.0f && alpha1 <= 0.0f)
        return;

    vise_external_hud_cmd_v1_t cmd{};
    cmd.kind = static_cast<std::uint32_t>(VISE_EXT_HUD_CMD_RECT_GRADIENT);
    cmd.flags = (direction == VISE_GRADIENT_VERTICAL) ? VISE_GRADIENT_VERTICAL : VISE_GRADIENT_HORIZONTAL;
    cmd.x = x;
    cmd.y = y;
    cmd.w = w;
    cmd.h = h;
    cmd.r = clamp01(r0);
    cmd.g = clamp01(g0);
    cmd.b = clamp01(b0);
    cmd.a = alpha0;
    cmd.r1 = clamp01(r1);
    cmd.g1 = clamp01(g1);
    cmd.b1 = clamp01(b1);
    cmd.a1 = alpha1;
    push_cmd(cmd, true);
}

void ExternalHudCaptureContext::record_line(float x1, float y1, float x2, float y2,
                                            float r, float g, float b, float a,
                                            float thickness) noexcept
{
    if (!finite_f(x1) || !finite_f(y1) || !finite_f(x2) || !finite_f(y2) ||
        !finite_f(r) || !finite_f(g) || !finite_f(b) || !finite_f(a) || !finite_f(thickness)) {
        return;
    }
    const float alpha = clamp01(a);
    if (alpha <= 0.0f)
        return;

    vise_external_hud_cmd_v1_t cmd{};
    cmd.kind = static_cast<std::uint32_t>(VISE_EXT_HUD_CMD_LINE);
    cmd.x = x1;
    cmd.y = y1;
    cmd.w = x2;
    cmd.h = y2;
    cmd.r = clamp01(r);
    cmd.g = clamp01(g);
    cmd.b = clamp01(b);
    cmd.a = alpha;
    cmd.param0 = thickness <= 0.0f ? 1.0f : thickness;
    push_cmd(cmd, true);
}

void ExternalHudCaptureContext::record_text_view(float x, float y, const char* text, std::size_t len,
                                                 float size_px, float font_scale, std::int32_t weight,
                                                 float r, float g, float b, float a,
                                                 std::int32_t align) noexcept
{
    if (text == nullptr || len == 0u)
        return;
    if (!finite_f(x) || !finite_f(y) || !finite_f(size_px) || !finite_f(font_scale) ||
        !finite_f(r) || !finite_f(g) || !finite_f(b) || !finite_f(a)) {
        return;
    }
    if (size_px < 0.0f)
        return;
    const float alpha = clamp01(a);
    if (alpha <= 0.0f)
        return;
    if (cmds_.size() >= kMaxCommands)
        return;

    const std::size_t capped_len = std::min<std::size_t>(len, kMaxSingleTextBytes);
    if (capped_len == 0u || text_.size() >= kMaxTextBytes ||
        capped_len > static_cast<std::size_t>(kMaxTextBytes) - text_.size()) {
        return;
    }

    const auto offset = static_cast<std::uint32_t>(text_.size());
    try {
        text_.append(text, capped_len);
    } catch (...) {
        return;
    }

    vise_external_hud_cmd_v1_t cmd{};
    cmd.kind = static_cast<std::uint32_t>(VISE_EXT_HUD_CMD_TEXT);
    cmd.flags = (align == VISE_TEXT_ALIGN_CENTER || align == VISE_TEXT_ALIGN_RIGHT)
                    ? align
                    : VISE_TEXT_ALIGN_LEFT;
    cmd.weight = (weight == VISE_TEXT_WEIGHT_SEMIBOLD || weight == VISE_TEXT_WEIGHT_BOLD)
                     ? weight
                     : VISE_TEXT_WEIGHT_REGULAR;
    cmd.text_offset = offset;
    cmd.text_len = static_cast<std::uint32_t>(capped_len);
    cmd.x = x;
    cmd.y = y;
    cmd.r = clamp01(r);
    cmd.g = clamp01(g);
    cmd.b = clamp01(b);
    cmd.a = alpha;
    cmd.param0 = size_px;
    cmd.param1 = (font_scale > 0.0f) ? font_scale : 1.0f;
    push_cmd(cmd, true);
}

void ExternalHudCaptureContext::record_text(float x, float y, const char* text,
                                            float size_px, float font_scale, std::int32_t weight,
                                            float r, float g, float b, float a,
                                            std::int32_t align) noexcept
{
    const std::size_t len = bounded_cstr_len(text, kMaxSingleTextBytes);
    record_text_view(x, y, text, len, size_px, font_scale, weight, r, g, b, a, align);
}

void ExternalHudCaptureContext::record_push_clip_rect(float x, float y, float w, float h) noexcept
{
    if (!finite_f(x) || !finite_f(y) || !finite_f(w) || !finite_f(h) ||
        w < 0.0f || h < 0.0f || clip_push_depth_ >= kMaxClipDepth ||
        cmds_.size() >= kMaxCommands) {
        try {
            clip_push_stack_.push_back(0u);
        } catch (...) {
        }
        return;
    }
    try {
        clip_push_stack_.push_back(1u);
    } catch (...) {
        return;
    }
    vise_external_hud_cmd_v1_t cmd{};
    cmd.kind = static_cast<std::uint32_t>(VISE_EXT_HUD_CMD_PUSH_CLIP);
    cmd.x = x;
    cmd.y = y;
    cmd.w = w;
    cmd.h = h;
    push_cmd(cmd, false);
    ++clip_push_depth_;
}

void ExternalHudCaptureContext::record_pop_clip_rect() noexcept
{
    if (clip_push_stack_.empty())
        return;
    const std::uint8_t accepted = clip_push_stack_.back();
    clip_push_stack_.pop_back();
    if (accepted == 0u || clip_push_depth_ <= 0)
        return;

    --clip_push_depth_;
    vise_external_hud_cmd_v1_t cmd{};
    cmd.kind = static_cast<std::uint32_t>(VISE_EXT_HUD_CMD_POP_CLIP);
    // Always balance an already-recorded push even if kMaxCommands was reached
    // on draw commands, so consumers never receive an unclosed clip stack.
    try {
        cmds_.push_back(cmd);
    } catch (...) {
    }
}

void ExternalHudCaptureContext::restore_clip_depth(std::size_t saved_depth) noexcept
{
    while (clip_push_stack_.size() > saved_depth)
        record_pop_clip_rect();
}

void ExternalHudCaptureContext::finish_frame() noexcept
{
    restore_clip_depth(0u);
    if (drawable_count_ == 0u) {
        cmds_.clear();
        text_.clear();
    }
}

void ExternalHudCaptureContext::measure_text_view(const char* text, std::size_t len,
                                                  float size_px, float font_scale,
                                                  std::int32_t weight,
                                                  float* out_w, float* out_h) const noexcept
{
    float w = 0.0f;
    float h = 0.0f;
    if (text != nullptr && len > 0u && finite_f(size_px) && finite_f(font_scale)) {
        const std::size_t capped_len = std::min<std::size_t>(len, kMaxSingleTextBytes);
        float eff_size = 0.0f;
        if (size_px > 0.0f) {
            eff_size = size_px;
        } else if (size_px == 0.0f) {
            const float scale = (font_scale > 0.0f) ? font_scale : 1.0f;
            eff_size = kDefaultFontPx * scale;
        }
        if (eff_size > 0.0f) {
            if (measure_fn_ != nullptr) {
                const std::int32_t norm_weight =
                    (weight == VISE_TEXT_WEIGHT_SEMIBOLD || weight == VISE_TEXT_WEIGHT_BOLD)
                        ? weight
                        : VISE_TEXT_WEIGHT_REGULAR;
                measure_fn_(measure_ctx_, text, static_cast<std::uint32_t>(capped_len),
                            eff_size, norm_weight, &w, &h);
                if (!finite_f(w) || w < 0.0f)
                    w = 0.0f;
                if (!finite_f(h) || h < 0.0f)
                    h = 0.0f;
            } else {
                estimate_utf8_text_size(text, capped_len, eff_size, &w, &h);
            }
        }
    }
    if (out_w != nullptr)
        *out_w = w;
    if (out_h != nullptr)
        *out_h = h;
}

void ExternalHudCaptureContext::measure_text(const char* text,
                                             float size_px, float font_scale, std::int32_t weight,
                                             float* out_w, float* out_h) const noexcept
{
    const std::size_t len = bounded_cstr_len(text, kMaxSingleTextBytes);
    measure_text_view(text, len, size_px, font_scale, weight, out_w, out_h);
}

void ExternalHudBuffer::set_mode(ExternalHudMode mode) noexcept
{
    mode_.store(static_cast<std::uint8_t>(mode), std::memory_order_release);
    if (mode != ExternalHudMode::external_active)
        clear_published();
}

void ExternalHudBuffer::set_viewport_size(float w, float h) noexcept
{
    if (!finite_f(w) || !finite_f(h) || w <= 0.0f || h <= 0.0f)
        return;
    viewport_w_.store(w, std::memory_order_relaxed);
    viewport_h_.store(h, std::memory_order_relaxed);
}

void ExternalHudBuffer::get_viewport_size(float* out_w, float* out_h) const noexcept
{
    if (out_w != nullptr)
        *out_w = viewport_w_.load(std::memory_order_relaxed);
    if (out_h != nullptr)
        *out_h = viewport_h_.load(std::memory_order_relaxed);
}

void ExternalHudBuffer::publish(ExternalHudCaptureContext& capture,
                                bool dx12_slots_restored) noexcept
{
    capture.finish_frame();
    if (!is_external_active(dx12_slots_restored)) {
        clear_published();
        return;
    }

    const bool non_empty = capture.has_drawable_commands();
    try {
        std::lock_guard<std::mutex> lock(mutex_);
        if (!is_external_active(dx12_slots_restored)) {
            published_.cmds.clear();
            published_.text.clear();
            published_non_empty_.store(false, std::memory_order_release);
            return;
        }
        staging_.viewport_w = capture.viewport_w();
        staging_.viewport_h = capture.viewport_h();
        staging_.generation = next_generation_++;
        if (non_empty) {
            staging_.cmds = capture.commands();
            staging_.text = capture.text_pool();
        } else {
            staging_.cmds.clear();
            staging_.text.clear();
        }
        std::swap(published_, staging_);
        published_non_empty_.store(!published_.cmds.empty(), std::memory_order_release);
    } catch (...) {
        clear_published();
    }
}

void ExternalHudBuffer::clear_published() noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    if (!published_.cmds.empty() || !published_.text.empty()) {
        published_.cmds.clear();
        published_.text.clear();
        published_.generation = next_generation_++;
    }
    published_non_empty_.store(false, std::memory_order_release);
}

int ExternalHudBuffer::read_snapshot(vise_external_hud_poll_v1_t* io_poll,
                                     bool dx12_slots_restored) const noexcept
{
    if (io_poll == nullptr || io_poll->size < sizeof(vise_external_hud_poll_v1_t))
        return 0;

    io_poll->out_cmd_count = 0u;
    io_poll->out_text_bytes = 0u;
    io_poll->out_viewport_width = 0.0f;
    io_poll->out_viewport_height = 0.0f;
    io_poll->out_generation = 0u;
    io_poll->out_truncated = 0;

    if (!is_external_active(dx12_slots_restored)) {
        io_poll->out_active = 0;
        return 1;
    }

    io_poll->out_active = 1;
    if (!published_non_empty_.load(std::memory_order_acquire)) {
        std::lock_guard<std::mutex> lock(mutex_);
        io_poll->out_viewport_width = published_.viewport_w;
        io_poll->out_viewport_height = published_.viewport_h;
        io_poll->out_generation = published_.generation;
        return 1;
    }

    std::lock_guard<std::mutex> lock(mutex_);
    if (!is_external_active(dx12_slots_restored)) {
        io_poll->out_active = 0;
        return 1;
    }

    const auto total_cmds = static_cast<std::uint32_t>(published_.cmds.size());
    const auto total_text = static_cast<std::uint32_t>(published_.text.size());
    io_poll->out_cmd_count = total_cmds;
    io_poll->out_text_bytes = total_text;
    io_poll->out_viewport_width = published_.viewport_w;
    io_poll->out_viewport_height = published_.viewport_h;
    io_poll->out_generation = published_.generation;

    const bool cmds_fit = (total_cmds == 0u) ||
                          (io_poll->out_cmds != nullptr && io_poll->cmd_capacity >= total_cmds);
    const bool text_fit = (total_text == 0u) ||
                          (io_poll->out_text != nullptr && io_poll->text_capacity >= total_text);
    if (!cmds_fit || !text_fit) {
        io_poll->out_truncated = 1;
        return 1;
    }

    if (total_cmds > 0u) {
        std::memcpy(io_poll->out_cmds, published_.cmds.data(),
                    static_cast<std::size_t>(total_cmds) * sizeof(vise_external_hud_cmd_v1_t));
    }
    if (total_text > 0u) {
        std::memcpy(io_poll->out_text, published_.text.data(),
                    static_cast<std::size_t>(total_text));
    }
    return 1;
}

ExternalHudBuffer& external_hud_buffer() noexcept
{
    static ExternalHudBuffer* instance = new ExternalHudBuffer();
    return *instance;
}

ExternalHudCaptureContext* current_external_hud_capture() noexcept
{
    return g_tls_external_hud_capture;
}

ScopedExternalHudCapture::ScopedExternalHudCapture(ExternalHudCaptureContext* ctx) noexcept
    : previous_(g_tls_external_hud_capture)
{
    g_tls_external_hud_capture = ctx;
}

ScopedExternalHudCapture::~ScopedExternalHudCapture() noexcept
{
    g_tls_external_hud_capture = previous_;
}

void record_external_outdated_watermark(ExternalHudCaptureContext& capture,
                                        const char* title,
                                        std::size_t title_len,
                                        const char* update_line,
                                        std::size_t update_line_len) noexcept
{
    if (title == nullptr || title_len == 0u || update_line == nullptr || update_line_len == 0u)
        return;
    const float vw = capture.viewport_w();
    const float vh = capture.viewport_h();
    if (!finite_f(vw) || !finite_f(vh) || vw <= 0.0f || vh <= 0.0f)
        return;

    constexpr float kMargin = 24.0f;
    constexpr float kGap = 2.0f;
    constexpr float kGray = 210.0f / 255.0f;
    constexpr float kAlpha = 110.0f / 255.0f;

    float title_w = 0.0f;
    float title_h = 0.0f;
    float line_w = 0.0f;
    float line_h = 0.0f;
    capture.measure_text_view(title, title_len, 0.0f, 1.0f, VISE_TEXT_WEIGHT_REGULAR, &title_w, &title_h);
    capture.measure_text_view(update_line, update_line_len, 0.0f, 1.0f, VISE_TEXT_WEIGHT_REGULAR, &line_w, &line_h);
    if (title_h <= 0.0f)
        title_h = ExternalHudCaptureContext::kDefaultFontPx;
    if (line_h <= 0.0f)
        line_h = ExternalHudCaptureContext::kDefaultFontPx;

    const float right_x = vw - kMargin;
    const float line_y = vh - kMargin - line_h;
    const float title_y = line_y - kGap - title_h;

    capture.record_text_view(right_x, title_y, title, title_len, 0.0f, 1.0f,
                             VISE_TEXT_WEIGHT_REGULAR, kGray, kGray, kGray, kAlpha,
                             VISE_TEXT_ALIGN_RIGHT);
    capture.record_text_view(right_x, line_y, update_line, update_line_len, 0.0f, 1.0f,
                             VISE_TEXT_WEIGHT_REGULAR, kGray, kGray, kGray, kAlpha,
                             VISE_TEXT_ALIGN_RIGHT);
}

} // namespace vise::core
