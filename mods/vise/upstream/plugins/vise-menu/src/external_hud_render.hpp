#pragma once

#include <vise/core_runtime.h>

#include <imgui.h>

#include <algorithm>
#include <cfloat>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <vector>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#endif

namespace vise_menu {

struct ExternalHudScale {
    float scale_x = 1.0f;
    float scale_y = 1.0f;
    float font_scale = 1.0f;
};

// Matches vise::core::compute_overlay_scale_transform so external HUD commands
// map identically to the DX12 ImGui overlay when viewport extents differ.
[[nodiscard]] inline ExternalHudScale compute_external_hud_scale(
    float target_w, float target_h,
    float src_w, float src_h) noexcept
{
    ExternalHudScale out{};
    const bool valid =
        std::isfinite(target_w) && std::isfinite(target_h) &&
        std::isfinite(src_w) && std::isfinite(src_h) &&
        target_w > 1.0f && target_h > 1.0f &&
        src_w > 1.0f && src_h > 1.0f &&
        target_w <= 1.0e6f && target_h <= 1.0e6f &&
        src_w <= 1.0e6f && src_h <= 1.0e6f;
    if (!valid)
        return out;

    out.scale_x = target_w / src_w;
    out.scale_y = target_h / src_h;
    float fs = (out.scale_x < out.scale_y) ? out.scale_x : out.scale_y;
    if (!(fs > 0.25f))
        fs = 0.25f;
    else if (fs > 4.0f)
        fs = 4.0f;
    out.font_scale = fs;
    return out;
}

inline ImFont* pick_external_hud_font(ImFont* body_font,
                                      ImFont* bold_font,
                                      std::int32_t weight) noexcept
{
    if (weight >= VISE_TEXT_WEIGHT_SEMIBOLD && bold_font != nullptr && bold_font->IsLoaded())
        return bold_font;
    if (body_font != nullptr && body_font->IsLoaded())
        return body_font;
    if (ImGui::GetCurrentContext() != nullptr) {
        ImFont* current = ImGui::GetFont();
        if (current != nullptr && current->IsLoaded())
            return current;
    }
    return nullptr;
}

// Renders a captured external HUD command list onto `dl` (ImGui background draw list).
// Returns the number of drawable primitives emitted. Always leaves the clip rect
// stack balanced even if the command stream contains unmatched pushes.
inline std::size_t render_external_hud_commands(
    ImDrawList* dl,
    float target_w,
    float target_h,
    float src_w,
    float src_h,
    ImFont* body_font,
    ImFont* bold_font,
    const vise_external_hud_cmd_v1_t* cmds,
    std::uint32_t cmd_count,
    const char* text_pool,
    std::uint32_t text_bytes) noexcept
{
    if (dl == nullptr || cmds == nullptr || cmd_count == 0u)
        return 0u;

    const ExternalHudScale sc = compute_external_hud_scale(target_w, target_h, src_w, src_h);
    const float sx = sc.scale_x;
    const float sy = sc.scale_y;
    const float fs = sc.font_scale;

    int clip_depth = 0;
    std::size_t drawn = 0u;
    for (std::uint32_t i = 0u; i < cmd_count; ++i) {
        const vise_external_hud_cmd_v1_t& c = cmds[i];
        switch (static_cast<vise_external_hud_cmd_kind_t>(c.kind)) {
            case VISE_EXT_HUD_CMD_RECT: {
                if (c.w <= 0.0f || c.h <= 0.0f || c.a <= 0.0f)
                    break;
                const ImU32 col = ImGui::ColorConvertFloat4ToU32(ImVec4(c.r, c.g, c.b, c.a));
                const float x0 = c.x * sx;
                const float y0 = c.y * sy;
                const float x1 = (c.x + c.w) * sx;
                const float y1 = (c.y + c.h) * sy;
                const float rounding = (c.param0 > 0.0f) ? (c.param0 * fs) : 0.0f;
                dl->AddRectFilled(ImVec2(x0, y0), ImVec2(x1, y1), col, rounding);
                ++drawn;
                break;
            }
            case VISE_EXT_HUD_CMD_RECT_OUTLINE: {
                if (c.w <= 0.0f || c.h <= 0.0f || c.a <= 0.0f)
                    break;
                const ImU32 col = ImGui::ColorConvertFloat4ToU32(ImVec4(c.r, c.g, c.b, c.a));
                const float x0 = c.x * sx;
                const float y0 = c.y * sy;
                const float x1 = (c.x + c.w) * sx;
                const float y1 = (c.y + c.h) * sy;
                const float rounding = (c.param0 > 0.0f) ? (c.param0 * fs) : 0.0f;
                const float thickness = std::max(0.5f, (c.param1 > 0.0f ? c.param1 : 1.0f) * fs);
                dl->AddRect(ImVec2(x0, y0), ImVec2(x1, y1), col, rounding, 0, thickness);
                ++drawn;
                break;
            }
            case VISE_EXT_HUD_CMD_RECT_GRADIENT: {
                if (c.w <= 0.0f || c.h <= 0.0f || (c.a <= 0.0f && c.a1 <= 0.0f))
                    break;
                const ImU32 c0 = ImGui::ColorConvertFloat4ToU32(ImVec4(c.r, c.g, c.b, c.a));
                const ImU32 c1 = ImGui::ColorConvertFloat4ToU32(ImVec4(c.r1, c.g1, c.b1, c.a1));
                const ImVec2 p_min(c.x * sx, c.y * sy);
                const ImVec2 p_max((c.x + c.w) * sx, (c.y + c.h) * sy);
                if (c.flags == VISE_GRADIENT_VERTICAL) {
                    dl->AddRectFilledMultiColor(p_min, p_max, c0, c0, c1, c1);
                } else {
                    dl->AddRectFilledMultiColor(p_min, p_max, c0, c1, c1, c0);
                }
                ++drawn;
                break;
            }
            case VISE_EXT_HUD_CMD_LINE: {
                if (c.a <= 0.0f)
                    break;
                const ImU32 col = ImGui::ColorConvertFloat4ToU32(ImVec4(c.r, c.g, c.b, c.a));
                const float thickness = std::max(0.5f, (c.param0 > 0.0f ? c.param0 : 1.0f) * fs);
                dl->AddLine(ImVec2(c.x * sx, c.y * sy), ImVec2(c.w * sx, c.h * sy), col, thickness);
                ++drawn;
                break;
            }
            case VISE_EXT_HUD_CMD_TEXT: {
                if (text_pool == nullptr || c.text_len == 0u || c.a <= 0.0f)
                    break;
                if (c.text_offset > text_bytes || c.text_len > text_bytes - c.text_offset)
                    break;
                ImFont* font = pick_external_hud_font(body_font, bold_font, c.weight);
                if (font == nullptr)
                    break;
                const char* begin = text_pool + c.text_offset;
                const char* end = begin + c.text_len;
                const float base_px =
                    (c.param0 > 0.0f)
                        ? c.param0
                        : (16.0f * (c.param1 > 0.0f ? c.param1 : 1.0f));
                const float font_size = base_px * fs;
                if (!(font_size > 0.0f))
                    break;
                float draw_x = c.x * sx;
                const float draw_y = std::round(c.y * sy);
                if (c.flags == VISE_TEXT_ALIGN_CENTER || c.flags == VISE_TEXT_ALIGN_RIGHT) {
                    const ImVec2 sz = font->CalcTextSizeA(font_size, FLT_MAX, 0.0f, begin, end);
                    if (c.flags == VISE_TEXT_ALIGN_CENTER)
                        draw_x -= sz.x * 0.5f;
                    else
                        draw_x -= sz.x;
                }
                draw_x = std::round(draw_x);
                const ImU32 col = ImGui::ColorConvertFloat4ToU32(ImVec4(c.r, c.g, c.b, c.a));
                dl->AddText(font, font_size, ImVec2(draw_x, draw_y), col, begin, end);
                ++drawn;
                break;
            }
            case VISE_EXT_HUD_CMD_PUSH_CLIP: {
                if (clip_depth < 32 && c.w >= 0.0f && c.h >= 0.0f) {
                    dl->PushClipRect(ImVec2(c.x * sx, c.y * sy),
                                     ImVec2((c.x + c.w) * sx, (c.y + c.h) * sy),
                                     true);
                    ++clip_depth;
                }
                break;
            }
            case VISE_EXT_HUD_CMD_POP_CLIP: {
                if (clip_depth > 0) {
                    dl->PopClipRect();
                    --clip_depth;
                }
                break;
            }
            case VISE_EXT_HUD_CMD_NONE:
            default:
                break;
        }
    }
    while (clip_depth > 0) {
        dl->PopClipRect();
        --clip_depth;
    }
    return drawn;
}

// Dynamic client for vise_core.dll!vise_core_poll_external_hud_v1.
// Uses GetModuleHandleW + GetProcAddress strictly so vise-menu.asi keeps a
// KERNEL32.dll-only static load-time import table.
class ExternalHudClient {
public:
    static constexpr std::uint32_t kInitialCmdCapacity = 512u;
    static constexpr std::uint32_t kInitialTextCapacity = 8192u;
    static constexpr std::uint32_t kMaxCmdCapacity = 8192u;
    static constexpr std::uint32_t kMaxTextCapacity = 256u * 1024u;

    void set_poll_fn_for_test(vise_core_poll_external_hud_v1_fn fn) noexcept
    {
        poll_fn_ = fn;
        custom_fn_ = (fn != nullptr);
    }

    void clear() noexcept
    {
        active_ = false;
        cmd_count_ = 0u;
        text_bytes_ = 0u;
        frame_w_ = 0.0f;
        frame_h_ = 0.0f;
    }

    [[nodiscard]] bool active() const noexcept { return active_; }
    [[nodiscard]] bool has_commands() const noexcept { return active_ && cmd_count_ > 0u; }
    [[nodiscard]] std::uint32_t command_count() const noexcept { return cmd_count_; }

    void poll(float viewport_w, float viewport_h, ImFont* body_font, ImFont* bold_font) noexcept
    {
        if (!custom_fn_ && poll_fn_ == nullptr)
            resolve_proc();
        if (poll_fn_ == nullptr) {
            clear();
            return;
        }

        try {
            if (cmds_.empty())
                cmds_.resize(kInitialCmdCapacity);
            if (text_.empty())
                text_.resize(kInitialTextCapacity);
        } catch (...) {
            clear();
            return;
        }

        MeasureCtx measure_ctx{body_font, bold_font};

        const bool can_measure = (body_font != nullptr && body_font->IsLoaded()) ||
                                 (bold_font != nullptr && bold_font->IsLoaded());

        vise_external_hud_poll_v1_t req{};
        req.size = static_cast<std::uint32_t>(sizeof(req));
        req.flags = VISE_EXT_HUD_POLL_CAPTURE;
        req.viewport_width = viewport_w;
        req.viewport_height = viewport_h;
        req.measure_text = can_measure ? &measure_text_cb : nullptr;
        req.measure_ctx = can_measure ? &measure_ctx : nullptr;
        req.out_cmds = cmds_.data();
        req.cmd_capacity = static_cast<std::uint32_t>(cmds_.size());
        req.out_text = text_.data();
        req.text_capacity = static_cast<std::uint32_t>(text_.size());

        if (poll_fn_(&req) == 0 || req.out_active == 0) {
            clear();
            return;
        }

        if (req.out_truncated != 0) {
            const std::uint32_t want_cmds = std::min(req.out_cmd_count, kMaxCmdCapacity);
            const std::uint32_t want_text = std::min(req.out_text_bytes, kMaxTextCapacity);
            try {
                if (want_cmds > cmds_.size())
                    cmds_.resize(want_cmds);
                if (want_text > text_.size())
                    text_.resize(want_text);
            } catch (...) {
                clear();
                return;
            }
            req.flags = VISE_EXT_HUD_POLL_READ_ONLY;
            req.out_cmds = cmds_.data();
            req.cmd_capacity = static_cast<std::uint32_t>(cmds_.size());
            req.out_text = text_.data();
            req.text_capacity = static_cast<std::uint32_t>(text_.size());
            if (poll_fn_(&req) == 0 || req.out_active == 0 || req.out_truncated != 0) {
                clear();
                return;
            }
        }

        active_ = true;
        cmd_count_ = req.out_cmd_count;
        text_bytes_ = req.out_text_bytes;
        frame_w_ = (req.out_viewport_width > 0.0f) ? req.out_viewport_width : viewport_w;
        frame_h_ = (req.out_viewport_height > 0.0f) ? req.out_viewport_height : viewport_h;
    }

    std::size_t render(ImDrawList* dl,
                       float target_w,
                       float target_h,
                       ImFont* body_font,
                       ImFont* bold_font) const noexcept
    {
        if (!has_commands())
            return 0u;
        return render_external_hud_commands(
            dl, target_w, target_h, frame_w_, frame_h_,
            body_font, bold_font,
            cmds_.data(), cmd_count_,
            text_.data(), text_bytes_);
    }

private:
    struct MeasureCtx {
        ImFont* body = nullptr;
        ImFont* bold = nullptr;
    };

    static void VISE_CALL measure_text_cb(void* raw_ctx,
                                          const char* text,
                                          std::uint32_t text_len,
                                          float size_px,
                                          std::int32_t weight,
                                          float* out_w,
                                          float* out_h) noexcept
    {
        float w = 0.0f;
        float h = 0.0f;
        const auto* ctx = static_cast<const MeasureCtx*>(raw_ctx);
        if (ctx != nullptr && text != nullptr && text_len > 0u &&
            std::isfinite(size_px) && size_px > 0.0f) {
            ImFont* font = pick_external_hud_font(ctx->body, ctx->bold, weight);
            if (font != nullptr) {
                const ImVec2 sz = font->CalcTextSizeA(size_px, FLT_MAX, 0.0f, text, text + text_len);
                w = sz.x;
                h = sz.y;
            }
        }
        if (out_w != nullptr)
            *out_w = w;
        if (out_h != nullptr)
            *out_h = h;
    }

    void resolve_proc() noexcept
    {
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
        if (HMODULE core = GetModuleHandleW(L"vise_core.dll")) {
            FARPROC raw = GetProcAddress(core, "vise_core_poll_external_hud_v1");
            if (raw != nullptr) {
                vise_core_poll_external_hud_v1_fn fn = nullptr;
                static_assert(sizeof(fn) == sizeof(raw), "external hud proc pointer");
                std::memcpy(&fn, &raw, sizeof(fn));
                poll_fn_ = fn;
            }
        }
#endif
    }

    vise_core_poll_external_hud_v1_fn poll_fn_ = nullptr;
    bool custom_fn_ = false;
    bool active_ = false;
    std::uint32_t cmd_count_ = 0u;
    std::uint32_t text_bytes_ = 0u;
    float frame_w_ = 0.0f;
    float frame_h_ = 0.0f;
    std::vector<vise_external_hud_cmd_v1_t> cmds_{};
    std::vector<char> text_{};
};

} // namespace vise_menu
