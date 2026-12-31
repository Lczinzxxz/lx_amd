#pragma once

#include "menu_overlay_mesh.hpp"
#include "overlay_ui.hpp"

#include <imgui.h>
#include <imgui_internal.h>
#include <pengvin_mod.h>

#include <atomic>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

namespace vise::port {

struct PluginImGuiFrameResult {
    bool has_interactive_window = false;
    bool wants_mouse = false;
    bool wants_keyboard = false;
    bool wants_text = false;
};

struct PluginImGuiMouse {
    bool valid = false;
    float x = 0.0f;
    float y = 0.0f;
    uint8_t buttons_down = 0u;    // bits 0..2: left, right, middle
    uint8_t buttons_pressed = 0u; // pressed edges since last frame
    float wheel = 0.0f;
};

// Dedicated Dear ImGui 1.91.6 context for native plugins' register_ui callbacks.
// Kept separate from VISE Menu's own ImGui context so neither clobbers the other's
// style, fonts, or frame state. Renders ImGui draw lists through PengVIn's overlay
// mesh API (OverlayMesh) after OverlayUi's recorded replay and before VISE Menu.
class PluginImGuiHost {
public:
    using WantTextFn = void (*)(bool want) noexcept;

    PluginImGuiHost() = default;
    ~PluginImGuiHost() { shutdown(nullptr); }

    PluginImGuiHost(const PluginImGuiHost&) = delete;
    PluginImGuiHost& operator=(const PluginImGuiHost&) = delete;

    // Returns the active ImGuiContext* ONLY while inside an active register_ui
    // frame on the overlay thread. Returns nullptr otherwise (C5).
    [[nodiscard]] ImGuiContext* context_for_current_thread() const noexcept
    {
        if (!in_frame_.load(std::memory_order_acquire))
            return nullptr;
        if (frame_thread_.load(std::memory_order_acquire) != std::this_thread::get_id())
            return nullptr;
        return ctx_;
    }

    void set_font_path(std::filesystem::path regular_ttf)
    {
        std::scoped_lock lock(mutex_);
        font_path_ = std::move(regular_ttf);
    }

    void set_want_text_cb(WantTextFn cb) noexcept
    {
        std::scoped_lock lock(mutex_);
        want_text_cb_ = cb;
    }

    void push_key(uint8_t vk, bool down, uint8_t modifiers) noexcept
    {
        try {
            std::scoped_lock lock(key_mutex_);
            if (pending_keys_.size() < 128u)
                pending_keys_.push_back({vk, down, modifiers});
        } catch (...) {
        }
    }

    void clear_pending_keys() noexcept
    {
        std::scoped_lock lock(key_mutex_);
        pending_keys_.clear();
    }

    bool begin_frame(const pengvin_overlay_t& surface, const PluginImGuiMouse& mouse,
                     bool captured, const pengvin_host_api_t* host,
                     bool menu_wants_text) noexcept
    {
        std::scoped_lock lock(mutex_);
        if (!has_mesh_surface(surface) || surface.width <= 0.0f || surface.height <= 0.0f)
            return false;

        prev_ctx_ = ImGui::GetCurrentContext();
        if (!ensure_context_locked(surface)) {
            ImGui::SetCurrentContext(prev_ctx_);
            prev_ctx_ = nullptr;
            return false;
        }
        ImGui::SetCurrentContext(ctx_);

        auto& io = ImGui::GetIO();
        const auto now = std::chrono::steady_clock::now();
        float dt = 1.0f / 60.0f;
        if (has_last_time_) {
            dt = std::chrono::duration<float>(now - last_time_).count();
            if (!(dt > 0.0f) || dt > 0.25f)
                dt = 1.0f / 60.0f;
        }
        last_time_ = now;
        has_last_time_ = true;

        io.DisplaySize = ImVec2(surface.width, surface.height);
        io.DisplayFramebufferScale = ImVec2(1.0f, 1.0f);
        io.DeltaTime = dt;
        if (!overlay_focused_) {
            io.AddFocusEvent(true);
            overlay_focused_ = true;
        }

        if (captured && mouse.valid) {
            io.AddMousePosEvent(mouse.x, mouse.y);
            for (int i = 0; i < 3; ++i) {
                const uint8_t bit = static_cast<uint8_t>(1u << i);
                const bool down = (mouse.buttons_down & bit) != 0u;
                const bool pressed = (mouse.buttons_pressed & bit) != 0u;
                if (pressed && !down) {
                    // Sub-frame click (down + up between overlay frames): enqueue both edges (I1).
                    io.AddMouseButtonEvent(i, true);
                    io.AddMouseButtonEvent(i, false);
                } else {
                    io.AddMouseButtonEvent(i, down);
                }
            }
            if (mouse.wheel != 0.0f)
                io.AddMouseWheelEvent(0.0f, mouse.wheel);
        } else {
            io.AddMousePosEvent(-FLT_MAX, -FLT_MAX);
            for (int i = 0; i < 3; ++i)
                io.AddMouseButtonEvent(i, false);
        }

        // Drain queued key events (I3).
        std::vector<QueuedKey> keys;
        {
            std::scoped_lock klock(key_mutex_);
            keys.swap(pending_keys_);
        }
        for (const auto& k : keys) {
            io.AddKeyEvent(ImGuiMod_Ctrl, (k.modifiers & PENGVIN_MOD_CTRL) != 0u);
            io.AddKeyEvent(ImGuiMod_Shift, (k.modifiers & PENGVIN_MOD_SHIFT) != 0u);
            io.AddKeyEvent(ImGuiMod_Alt, (k.modifiers & PENGVIN_MOD_ALT) != 0u);
            const ImGuiKey ik = vk_to_imgui_key(k.vk);
            if (ik != ImGuiKey_None)
                io.AddKeyEvent(ik, k.down);
        }

        // Only drain PengVIn's shared typed-char queue when ImGui wants text and
        // VISE Menu's filter is not actively consuming it (C4).
        if (host && host->input_ext.drain_typed && want_text_held_ && !menu_wants_text) {
            uint32_t chars[32]{};
            size_t n = 0u;
            while ((n = host->input_ext.drain_typed(host->input_ext.ctx, chars, 32u)) > 0u) {
                for (size_t i = 0u; i < n; ++i) {
                    if (chars[i] != 0u)
                        io.AddInputCharacter(chars[i]);
                }
                if (n < 32u)
                    break;
            }
        }

        ImGui::NewFrame();
        ImGui::ErrorRecoveryStoreState(&recovery_state_);
        has_recovery_state_ = true;
        has_render_data_ = false;
        frame_thread_.store(std::this_thread::get_id(), std::memory_order_release);
        in_frame_.store(true, std::memory_order_release);
        return true;
    }

    // Recovers any unbalanced Begin/PushStyle/PushID left by a plugin bug or a
    // fault long-jumped out by invoke_guarded (C3). Safe to call per tab and at
    // end of dispatch_ui.
    void recover_tab_state() noexcept
    {
        if (!in_frame_.load(std::memory_order_acquire) || !ctx_ || !has_recovery_state_)
            return;
        ImGui::SetCurrentContext(ctx_);
        ImGui::ErrorRecoveryTryToRecoverState(&recovery_state_);
    }

    // Finalizes ImGui::Render() right after dispatch_ui, before OverlayUi replays.
    // Call draw_to_surface() afterwards (after OverlayUi::end_frame()) so ImGui
    // windows are not painted over by OverlayUi's recorded replay (C1).
    PluginImGuiFrameResult end_frame_collect() noexcept
    {
        std::scoped_lock lock(mutex_);
        PluginImGuiFrameResult res{};
        if (!in_frame_.load(std::memory_order_acquire) || !ctx_)
            return res;

        ImGui::SetCurrentContext(ctx_);
        if (has_recovery_state_) {
            ImGui::ErrorRecoveryTryToRecoverState(&recovery_state_);
            has_recovery_state_ = false;
        }

        in_frame_.store(false, std::memory_order_release);
        frame_thread_.store(std::thread::id{}, std::memory_order_release);

        ImGui::Render();

        auto& io = ImGui::GetIO();
        bool interactive = false;
        for (const ImGuiWindow* w : ctx_->Windows) {
            if (w && w->Active && !w->Hidden && !w->IsFallbackWindow &&
                (w->Flags & ImGuiWindowFlags_NoInputs) == 0) {
                interactive = true;
                break;
            }
        }
        const ImDrawData* dd = ImGui::GetDrawData();
        has_render_data_ = (dd && dd->Valid && dd->CmdListsCount > 0);
        res.has_interactive_window = interactive;
        res.wants_mouse = io.WantCaptureMouse || (ctx_->WantCaptureMouseNextFrame == 1);
        res.wants_keyboard = io.WantCaptureKeyboard || (ctx_->WantCaptureKeyboardNextFrame == 1);
        res.wants_text = io.WantTextInput || (ctx_->WantTextInputNextFrame == 1);

        update_want_text_locked(res.wants_text);

        ImGui::SetCurrentContext(prev_ctx_);
        prev_ctx_ = nullptr;
        return res;
    }

    // Draws the ImDrawData produced by end_frame_collect() onto the real surface.
    void draw_to_surface(const pengvin_overlay_t& surface) noexcept
    {
        std::scoped_lock lock(mutex_);
        if (!has_render_data_ || !ctx_)
            return;
        has_render_data_ = false;
        ImGuiContext* prev = ImGui::GetCurrentContext();
        ImGui::SetCurrentContext(ctx_);
        try {
            if (const ImDrawData* dd = ImGui::GetDrawData(); dd && dd->Valid && dd->CmdListsCount > 0)
                (void)mesh_.draw(surface, *dd);
        } catch (...) {
        }
        ImGui::SetCurrentContext(prev);
    }

    // Clears ImGui active focus and releases want-text when the overlay closes (M6).
    void on_overlay_closed() noexcept
    {
        std::scoped_lock lock(mutex_);
        has_render_data_ = false;
        clear_pending_keys();
        update_want_text_locked(false);
        if (overlay_focused_ && ctx_) {
            overlay_focused_ = false;
            ImGuiContext* prev = ImGui::GetCurrentContext();
            ImGui::SetCurrentContext(ctx_);
            ImGui::GetIO().AddFocusEvent(false);
            ImGui::ClearActiveID();
            ImGui::SetCurrentContext(prev);
        } else {
            overlay_focused_ = false;
        }
    }

    void shutdown(const pengvin_overlay_t* surface) noexcept
    {
        std::scoped_lock lock(mutex_);
        in_frame_.store(false, std::memory_order_release);
        frame_thread_.store(std::thread::id{}, std::memory_order_release);
        has_recovery_state_ = false;
        has_render_data_ = false;
        clear_pending_keys();
        update_want_text_locked(false);
        if (surface && surface->canvas_destroy && font_texture_ != 0u)
            surface->canvas_destroy(surface->ctx, font_texture_);
        font_texture_ = 0u;
        if (ctx_) {
            // ImGui::DestroyContext automatically restores the previous context when different (M5).
            ImGui::DestroyContext(ctx_);
            ctx_ = nullptr;
        }
        fonts_loaded_ = false;
        has_last_time_ = false;
        overlay_focused_ = false;
        prev_ctx_ = nullptr;
    }

    [[nodiscard]] bool has_live_font_canvas() const noexcept
    {
        std::scoped_lock lock(mutex_);
        return font_texture_ != 0u;
    }

private:
    struct QueuedKey {
        uint8_t vk = 0u;
        bool down = false;
        uint8_t modifiers = 0u;
    };

    static bool has_mesh_surface(const pengvin_overlay_t& s) noexcept
    {
        constexpr size_t kMinSize = offsetof(pengvin_overlay_t, draw_mesh) + sizeof(s.draw_mesh);
        if (s.size != 0u && s.size < kMinSize)
            return false;
        return s.draw_mesh && s.canvas_create && s.canvas_update && s.push_clip && s.pop_clip;
    }

    static bool file_readable(const std::filesystem::path& path) noexcept
    {
        std::error_code ec;
        if (path.empty() || !std::filesystem::is_regular_file(path, ec))
            return false;
        const auto sz = std::filesystem::file_size(path, ec);
        if (ec || sz == 0u)
            return false;
        std::ifstream f(path, std::ios::binary);
        return f.good();
    }

    void update_want_text_locked(bool want) noexcept
    {
        if (want == want_text_held_)
            return;
        want_text_held_ = want;
        if (want_text_cb_)
            want_text_cb_(want);
    }

    bool ensure_context_locked(const pengvin_overlay_t& surface) noexcept
    {
        try {
            if (!ctx_) {
                ctx_ = ImGui::CreateContext();
                if (!ctx_)
                    return false;
                ImGui::SetCurrentContext(ctx_);
                auto& io = ImGui::GetIO();
                io.IniFilename = nullptr;
                io.LogFilename = nullptr;
                io.BackendFlags |= ImGuiBackendFlags_RendererHasVtxOffset;
                // Never abort the title on a plugin's unbalanced Begin/Pop or fault (C3).
                // Use a rate-limited ErrorCallback instead of DebugLogBuf so repeated plugin errors
                // cannot grow ImGui's internal log buffer without limit.
                io.ConfigErrorRecovery = true;
                io.ConfigErrorRecoveryEnableAssert = false;
                io.ConfigErrorRecoveryEnableDebugLog = false;
                io.ConfigErrorRecoveryEnableTooltip = false;
                ctx_->ErrorCallback = [](ImGuiContext*, void* user, const char* msg) {
                    auto* count = static_cast<uint32_t*>(user);
                    if (count && *count < 8u) {
                        ++(*count);
                        std::fprintf(stderr, "[vise-plugin-imgui] %s\n", msg ? msg : "error");
                    }
                };
                ctx_->ErrorCallbackUserData = &error_log_count_;
                ImGui::StyleColorsDark();
            }
            ImGui::SetCurrentContext(ctx_);
            auto& io = ImGui::GetIO();
            if (!fonts_loaded_) {
                io.Fonts->Clear();
                ImFont* loaded = nullptr;
                if (file_readable(font_path_)) {
                    loaded = io.Fonts->AddFontFromFileTTF(
                        font_path_.string().c_str(), 17.0f, nullptr,
                        io.Fonts->GetGlyphRangesCyrillic());
                }
                if (!loaded)
                    io.Fonts->AddFontDefault();
                fonts_loaded_ = true;
            }
            if (font_texture_ == 0u) {
                unsigned char* pixels = nullptr;
                int w = 0, h = 0;
                io.Fonts->GetTexDataAsRGBA32(&pixels, &w, &h);
                if (!pixels || w <= 0 || h <= 0)
                    return false;
                const uint32_t id = surface.canvas_create(
                    surface.ctx, static_cast<uint32_t>(w), static_cast<uint32_t>(h));
                if (id == 0u)
                    return false;
                const uint32_t stride = static_cast<uint32_t>(w) * 4u;
                if (surface.canvas_update(surface.ctx, id, pixels,
                                          static_cast<size_t>(h) * stride, stride) == 0) {
                    if (surface.canvas_destroy)
                        surface.canvas_destroy(surface.ctx, id);
                    return false;
                }
                font_texture_ = id;
                io.Fonts->SetTexID(static_cast<ImTextureID>(static_cast<uintptr_t>(id)));
            }
            return true;
        } catch (...) {
            return false;
        }
    }

    static ImGuiKey vk_to_imgui_key(uint8_t vk) noexcept
    {
        switch (vk) {
        case 0x08u: return ImGuiKey_Backspace;
        case 0x09u: return ImGuiKey_Tab;
        case 0x0Du: return ImGuiKey_Enter;
        case 0x1Bu: return ImGuiKey_Escape;
        case 0x20u: return ImGuiKey_Space;
        case 0x21u: return ImGuiKey_PageUp;
        case 0x22u: return ImGuiKey_PageDown;
        case 0x23u: return ImGuiKey_End;
        case 0x24u: return ImGuiKey_Home;
        case 0x25u: return ImGuiKey_LeftArrow;
        case 0x26u: return ImGuiKey_UpArrow;
        case 0x27u: return ImGuiKey_RightArrow;
        case 0x28u: return ImGuiKey_DownArrow;
        case 0x2Du: return ImGuiKey_Insert;
        case 0x2Eu: return ImGuiKey_Delete;
        default: break;
        }
        if (vk >= '0' && vk <= '9')
            return static_cast<ImGuiKey>(ImGuiKey_0 + (vk - '0'));
        if (vk >= 'A' && vk <= 'Z')
            return static_cast<ImGuiKey>(ImGuiKey_A + (vk - 'A'));
        if (vk >= 0x70u && vk <= 0x7Bu)
            return static_cast<ImGuiKey>(ImGuiKey_F1 + (vk - 0x70u));
        return ImGuiKey_None;
    }

    mutable std::mutex mutex_;
    std::mutex key_mutex_;
    std::vector<QueuedKey> pending_keys_;
    ImGuiContext* ctx_ = nullptr;
    ImGuiContext* prev_ctx_ = nullptr;
    ImGuiErrorRecoveryState recovery_state_{};
    bool has_recovery_state_ = false;
    bool has_render_data_ = false;
    uint32_t font_texture_ = 0u;
    bool fonts_loaded_ = false;
    bool has_last_time_ = false;
    bool overlay_focused_ = false;
    bool want_text_held_ = false;
    uint32_t error_log_count_ = 0u;
    WantTextFn want_text_cb_ = nullptr;
    std::atomic<bool> in_frame_{false};
    std::atomic<std::thread::id> frame_thread_{};
    std::chrono::steady_clock::time_point last_time_{};
    std::filesystem::path font_path_;
    OverlayMesh mesh_;
};

} // namespace vise::port
