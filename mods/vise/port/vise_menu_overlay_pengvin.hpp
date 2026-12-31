// VISE Menu's renderer on PengVIn. It takes the place of the Windows DX12 / D3D11 overlays
// (overlay_dx12.cpp, overlay_d3d11.cpp): the same MenuUi, keyboard and pad navigation, sounds and
// pictures, drawn through PengVIn's overlay surface (ImGui draw lists as meshes) instead of a
// swap chain hook.
#pragma once

#include "menu_ui.hpp"

#include <atomic>
#include <functional>
#include <memory>
#include <mutex>

struct pengvin_overlay;
struct ImGuiContext;
struct ImFont;

namespace vise_menu {

namespace art {
class PreviewCache;
}
class CjkGlyphAtlas;

class OverlayPengvin {
public:
    OverlayPengvin();
    ~OverlayPengvin();
    OverlayPengvin(const OverlayPengvin&) = delete;
    OverlayPengvin& operator=(const OverlayPengvin&) = delete;

    bool start(MenuUi* ui, std::function<HudState()> hud_provider, std::function<void()> on_quick_waypoint,
               std::function<void()> on_worker_exit);
    void stop();
    [[nodiscard]] bool is_running() const noexcept { return running_.load(std::memory_order_acquire); }

    // PengVIn's overlay pass, once per presented frame.
    void render(const pengvin_overlay& surface);
    // The game tick: keeps the game from acting on input while the menu is open.
    void tick();
    // VISE's PengVIn hotkey ("Open VISE Menu").
    void request_toggle() noexcept { toggle_requested_.store(true, std::memory_order_release); }
    [[nodiscard]] bool menu_open() const noexcept { return menu_open_.load(std::memory_order_acquire); }
    // True while the player has clicked into a script window: the arrows, Enter, Space and Tab are that window's,
    // so the menu doesn't navigate with them meanwhile.
    void set_script_window_keyboard(bool on) noexcept { script_keyboard_.store(on, std::memory_order_release); }
    // True while a script slider's text field is open: typed text and every menu key are the field's, and the
    // menu keeps PengVIn's text input on for it.
    void set_script_text_input(bool on) noexcept { script_text_.store(on, std::memory_order_release); }
    // True while a native plugin's ImGui window has the keyboard or typed text: no menu key acts meanwhile
    // (Backspace/Esc back, / and Ctrl+F filter, PgUp/PgDn, Home/End included).
    void set_text_capture(bool on) noexcept { text_capture_.store(on, std::memory_order_release); }
    // The menu's filter is taking typed text.
    [[nodiscard]] bool filter_open() const noexcept { return filter_open_.load(std::memory_order_acquire); }

private:
    bool ensure_context(const pengvin_overlay& surface);
    void load_fonts(const pengvin_overlay& surface);
    void release_textures(const pengvin_overlay* surface);

    std::mutex mutex_;  // render / stop
    MenuUi* ui_ = nullptr;
    std::function<HudState()> hud_provider_;
    std::function<void()> on_quick_waypoint_;
    std::function<void()> on_worker_exit_;
    std::atomic<bool> running_{false};
    std::atomic<bool> toggle_requested_{false};
    std::atomic<bool> menu_open_{false};
    std::atomic<bool> lock_game_input_{false};
    std::atomic<bool> filter_open_{false};
    std::atomic<bool> script_keyboard_{false};
    std::atomic<bool> script_text_{false};
    std::atomic<bool> text_capture_{false};
    bool want_text_ = false;

    ImGuiContext* context_ = nullptr;
    std::uint32_t font_texture_ = 0u;
    ImFont* font_body_ = nullptr;
    ImFont* font_bold_ = nullptr;
    ImFont* font_title_ = nullptr;
    float font_density_ = 0.0f;
    bool fonts_loaded_ = false;

    std::unique_ptr<art::PreviewCache> pictures_;
    std::uint32_t picture_canvas_ = 0u;
    std::uint64_t picture_shown_ = 0u;

    // Glyphs the fonts lack, drawn on demand (the Windows overlay's CjkGlyphAtlas).
    std::unique_ptr<CjkGlyphAtlas> cjk_atlas_;
    std::uint32_t cjk_canvas_ = 0u;
    bool toggle_hint_seeded_ = false;
    std::string last_toggle_hint_{};
};

// The running menu overlay, for VISE's PengVIn glue (overlay pass, tick, hotkey). Null when
// VISE Menu isn't running.
OverlayPengvin* active_pengvin_overlay() noexcept;

} // namespace vise_menu
