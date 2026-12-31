#include "vise_menu_overlay_pengvin.hpp"
#include "overlay_glyph_ranges.hpp"

#include "input_nav.hpp"
#include "menu_i18n.hpp"
#include "menu_overlay_mesh.hpp"
#include "menu_settings.hpp"
#include "pengvin_host.hpp"
#include "preview_cache.hpp"
#include "sdl3_gamepad.hpp"
#include "vise_menu_cjk_glyphs.hpp"
#include "vise_menu_platform.hpp"

#include <imgui.h>
#include <pengvin_mod.h>

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <string>
#include <vector>

// port/pengvin_vise.cpp: one bit of PengVIn's want-text switch.
extern "C" void pengvin_vise_set_want_text(uint32_t owner_bit, bool want) noexcept;
// luau/src/plugin.cpp: whether the windows scripts open with the menu are drawn.
extern "C" void vise_luau_set_script_windows(bool shown) noexcept;

namespace vise_menu {
namespace {

std::atomic<OverlayPengvin*> g_active{nullptr};

using Clock = std::chrono::steady_clock;

// The Windows overlays' UI clicks (overlay_dx12.cpp MenuSoundPlayer), played through PengVIn's
// audio instead of PlaySoundW. Same tones, same envelope.
class MenuSounds {
public:
    MenuSounds()
    {
        tones_[index(MenuSoundEvent::Open)] = tone(520.0f, 780.0f, 42, 0.13f);
        tones_[index(MenuSoundEvent::Close)] = tone(660.0f, 440.0f, 38, 0.12f);
        tones_[index(MenuSoundEvent::Navigate)] = tone(880.0f, 880.0f, 14, 0.09f);
        tones_[index(MenuSoundEvent::Select)] = tone(1040.0f, 1180.0f, 24, 0.13f);
        tones_[index(MenuSoundEvent::Back)] = tone(480.0f, 400.0f, 22, 0.11f);
        tones_[index(MenuSoundEvent::ToggleOn)] = tone(740.0f, 990.0f, 26, 0.12f);
        tones_[index(MenuSoundEvent::ToggleOff)] = tone(720.0f, 500.0f, 26, 0.11f);
        tones_[index(MenuSoundEvent::SliderStep)] = tone(940.0f, 940.0f, 11, 0.08f);
        tones_[index(MenuSoundEvent::Favorite)] = tone(920.0f, 1340.0f, 44, 0.14f);
    }

    void play(MenuSoundEvent ev) const noexcept
    {
        const auto* h = platform::host();
        const std::size_t i = index(ev);
        if (!h || !h->audio.clip_play_pcm || i >= tones_.size() || tones_[i].empty())
            return;
        (void)h->audio.clip_play_pcm(h->audio.ctx, kSlot, kRate, 1u, tones_[i].data(), tones_[i].size(), 1.0f);
    }

private:
    static constexpr std::uint32_t kRate = 22050u;
    static constexpr std::uint32_t kSlot = 0u;

    static std::size_t index(MenuSoundEvent ev) noexcept { return static_cast<std::size_t>(ev); }

    static std::vector<float> tone(float freq_start, float freq_end, int duration_ms, float gain)
    {
        constexpr float kTwoPi = 6.28318530717958647692f;
        const auto samples = std::max<std::uint32_t>(
            64u, static_cast<std::uint32_t>((kRate * static_cast<std::uint32_t>(duration_ms)) / 1000u));
        std::vector<float> out(samples);
        float phase = 0.0f;
        for (std::uint32_t i = 0u; i < samples; ++i) {
            const float t = static_cast<float>(i) / static_cast<float>(samples);
            const float freq = freq_start + (freq_end - freq_start) * t;
            phase += (kTwoPi * freq) / static_cast<float>(kRate);
            const float attack = std::min(1.0f, t * 18.0f);
            const float decay = std::exp(-4.5f * t);
            out[i] = std::clamp(std::sin(phase) * gain * attack * decay, -1.0f, 1.0f);
        }
        return out;
    }

    std::array<std::vector<float>, 16> tones_{};
};

const MenuSounds& menu_sounds()
{
    static const MenuSounds sounds;
    return sounds;
}

// The Windows overlay's pad pulses: only after the pad was the last input, on the controller
// the menu reads (overlay_dx12.cpp g_last_input_was_gamepad, XInputPad::vibrate).
std::atomic<bool> g_last_input_was_gamepad{false};
std::atomic<std::uint32_t> g_pad_slot{0u};

// One PengVIn rumble per event: PengVIn keeps the motors at that strength for the duration,
// which the Windows overlay does by sending the pulse again every frame until it ends.
// 0 ms stops it. Hosts before ABI 1.6 have no rumble call; the menu then stays still, as the
// Windows overlay does without XInputSetState.
void rumble(std::uint16_t left, std::uint16_t right, std::uint32_t duration_ms) noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(input_more);
    if (h && h->input_more.rumble)
        (void)h->input_more.rumble(h->input_more.ctx, g_pad_slot.load(std::memory_order_acquire), left, right,
                                   duration_ms);
}

void menu_feedback(MenuSoundEvent ev)
{
    menu_sounds().play(ev);
    if (!g_last_input_was_gamepad.load(std::memory_order_acquire))
        return;
    // Same haptic language as the Windows overlays.
    std::uint16_t left = 0;
    std::uint16_t right = 0;
    std::uint32_t duration_ms = 0;
    switch (ev) {
    case MenuSoundEvent::Navigate:
    case MenuSoundEvent::SliderStep:
        right = 5200;
        duration_ms = 22;
        break;
    case MenuSoundEvent::Select:
    case MenuSoundEvent::ToggleOn:
    case MenuSoundEvent::Favorite:
        left = 4200;
        right = 11800;
        duration_ms = 36;
        break;
    case MenuSoundEvent::ToggleOff:
    case MenuSoundEvent::Back:
        right = 7600;
        duration_ms = 26;
        break;
    case MenuSoundEvent::Open:
    case MenuSoundEvent::Close:
        left = 5000;
        right = 9000;
        duration_ms = 32;
        break;
    default:
        return;
    }
    rumble(left, right, duration_ms);
}

std::int16_t stick(float v) noexcept
{
    return static_cast<std::int16_t>(std::lround(std::clamp(v, -1.0f, 1.0f) * 32767.0f));
}

std::uint8_t trigger(float v) noexcept
{
    return static_cast<std::uint8_t>(std::lround(std::clamp(v, 0.0f, 1.0f) * 255.0f));
}

// The first connected controller, as the Windows overlay's XInput/SDL3 merge reports it.
bool poll_pad(GamepadSnapshot& out)
{
    const auto* h = platform::host();
    for (std::uint32_t slot = 0u; slot < 4u; ++slot) {
        platform::PadState pad{};
        if (!platform::pad_state(slot, pad))
            continue;
        g_pad_slot.store(slot, std::memory_order_release);
        // PengVIn's sticks are already positive-up, like XInput's.
        out = make_xinput_gamepad_snapshot(platform::xinput_buttons(pad.buttons), trigger(pad.left_trigger),
                                           trigger(pad.right_trigger), stick(pad.left_x), stick(pad.left_y),
                                           stick(pad.right_x), stick(pad.right_y));
        const auto vendor = h && h->input.pad_vendor ? h->input.pad_vendor(slot) : PENGVIN_PAD_VENDOR_GENERIC;
        switch (vendor) {
        case PENGVIN_PAD_VENDOR_PLAYSTATION:
            out.kind = GamepadKind::DualSense;
            out.device_name = "PlayStation Controller";
            break;
        case PENGVIN_PAD_VENDOR_SWITCH:
            out.kind = GamepadKind::Nintendo;
            out.device_name = "Nintendo Controller";
            break;
        case PENGVIN_PAD_VENDOR_XBOX:
            break;
        default:
            out.kind = GamepadKind::Generic;
            out.device_name = "Controller";
            break;
        }
        return true;
    }
    out = GamepadSnapshot{};
    return false;
}

// PengVIn's want-text switch is shared with the plugins' ImGui and script text fields (port/pengvin_vise.cpp):
// the menu holds bit 1 of it.
void set_want_text(bool want) noexcept
{
    pengvin_vise_set_want_text(1u, want);
}

// Characters typed since the last call, from PengVIn's text input (the keyboard layout is the
// desktop's, as ToUnicode gives the Windows overlay).
std::size_t drain_typed(std::uint32_t* out, std::size_t cap) noexcept
{
    const auto* h = platform::host();
    return h && h->input_ext.drain_typed ? h->input_ext.drain_typed(h->input_ext.ctx, out, cap) : 0u;
}

// Live PengVIn controller chord for "toggle_overlay" in XInput button bit order (0 if unbound or unavailable).
std::uint16_t query_bound_pad_xinput_mask() noexcept
{
    const std::uint32_t id = platform::menu_toggle_action_id();
    if (id == 0u)
        return 0u;
    const auto* h = PENGVIN_VISE_HOST_WITH(actions_ext);
    if (!h || !h->actions_ext.get_binding)
        return 0u;
    pengvin_key_chord_t key{};
    pengvin_pad_chord_t pad{};
    if (!h->actions_ext.get_binding(h->actions_ext.ctx, id, &key, &pad) || pad.buttons == 0u)
        return 0u;
    return platform::xinput_buttons(pad.buttons);
}

// Live PengVIn binding label for "toggle_overlay" (empty if unavailable).
std::string query_formatted_toggle_binding()
{
    const std::uint32_t id = platform::menu_toggle_action_id();
    if (id == 0u)
        return {};
    const auto* h = PENGVIN_VISE_HOST_WITH(actions_ext);
    if (!h || !h->actions_ext.format_binding)
        return {};
    std::uint8_t buf[128]{};
    const std::size_t n = h->actions_ext.format_binding(h->actions_ext.ctx, id, buf, sizeof(buf));
    if (n == 0u)
        return {};
    return std::string(reinterpret_cast<const char*>(buf), std::min(n, sizeof(buf)));
}

} // namespace

OverlayPengvin* active_pengvin_overlay() noexcept
{
    return g_active.load(std::memory_order_acquire);
}

bool OverlayPengvin::start(MenuUi* ui, std::function<HudState()> hud_provider,
                           std::function<void()> on_quick_waypoint, std::function<void()> on_worker_exit)
{
    std::lock_guard lock(mutex_);
    if (!ui || running_.load(std::memory_order_acquire))
        return false;
    OverlayPengvin* expected = nullptr;
    if (!g_active.compare_exchange_strong(expected, this, std::memory_order_acq_rel))
        return false;
    ui_ = ui;
    hud_provider_ = std::move(hud_provider);
    on_quick_waypoint_ = std::move(on_quick_waypoint);
    on_worker_exit_ = std::move(on_worker_exit);
    ui_->set_feedback_callback([](MenuSoundEvent ev) { menu_feedback(ev); });
    running_.store(true, std::memory_order_release);
    return true;
}

OverlayPengvin::OverlayPengvin() = default;
OverlayPengvin::~OverlayPengvin() { stop(); }

void OverlayPengvin::stop()
{
    std::function<void()> exit_cb;
    {
        std::lock_guard lock(mutex_);
        if (!running_.exchange(false, std::memory_order_acq_rel))
            return;
        OverlayPengvin* self = this;
        (void)g_active.compare_exchange_strong(self, nullptr, std::memory_order_acq_rel);
        if (want_text_)
            set_want_text(false);
        want_text_ = false;
        menu_open_.store(false, std::memory_order_release);
        lock_game_input_.store(false, std::memory_order_release);
        filter_open_.store(false, std::memory_order_release);
        if (ui_) {
            ui_->set_fallback_glyph_provider({});
            ui_->set_feedback_callback({});
        }
        rumble(0u, 0u, 0u);
        g_last_input_was_gamepad.store(false, std::memory_order_release);
        // No overlay surface here: canvas_destroy only exists on one. Hosts with ABI 1.6 free the
        // canvases through session.canvas_release; older ones keep them, as before.
        if (const auto* h = PENGVIN_VISE_HOST_WITH(session); h && h->session.canvas_release) {
            for (const std::uint32_t id : {font_texture_, picture_canvas_, cjk_canvas_})
                if (id)
                    (void)h->session.canvas_release(h->session.ctx, id);
        }
        cjk_canvas_ = 0u;
        cjk_atlas_.reset();
        toggle_hint_seeded_ = false;
        last_toggle_hint_.clear();
        release_textures(nullptr);
        if (context_) {
            ImGui::DestroyContext(context_);
            context_ = nullptr;
        }
        exit_cb = std::move(on_worker_exit_);
        ui_ = nullptr;
        hud_provider_ = nullptr;
        on_quick_waypoint_ = nullptr;
        on_worker_exit_ = nullptr;
    }
    if (exit_cb) {
        try {
            exit_cb();
        } catch (...) {
        }
    }
}

void OverlayPengvin::release_textures(const pengvin_overlay* surface)
{
    if (surface && surface->canvas_destroy) {
        if (font_texture_)
            surface->canvas_destroy(surface->ctx, font_texture_);
        if (picture_canvas_)
            surface->canvas_destroy(surface->ctx, picture_canvas_);
        if (cjk_canvas_)
            surface->canvas_destroy(surface->ctx, cjk_canvas_);
        cjk_canvas_ = 0u;
    }
    font_texture_ = 0u;
    picture_canvas_ = 0u;
    picture_shown_ = 0u;
    pictures_.reset();
}

void OverlayPengvin::load_fonts(const pengvin_overlay& surface)
{
    auto& io = ImGui::GetIO();
    const auto dir = platform::mod_dir() / "menu" / "fonts";
    const auto regular_path = dir / "LiberationSans-Regular.ttf";
    const auto bold_path = dir / "LiberationSans-Bold.ttf";
    std::error_code ec;
    const bool have_regular = std::filesystem::is_regular_file(regular_path, ec) && !ec;
    ec.clear();
    const bool have_bold = std::filesystem::is_regular_file(bold_path, ec) && !ec;
    const float density = ui_ ? menu_font_density(ui_->settings(), surface.width, surface.height, false) : 1.0f;
    io.Fonts->Clear();
    // Same faces and sizes as the Windows overlay (body 17 px, title 72 px).
    // Raise RasterizerDensity to match painted size on 4K/high-DPI screens (upstream #540).
    // Pass upstream primary glyph ranges (Basic Latin, Latin-1/Ext-A/B, Cyrillic,
    // Latin Extended Additional for Vietnamese, punctuation, arrows).
    static_assert(sizeof(ImWchar) == sizeof(std::uint16_t),
                  "kOverlayPrimaryRanges expects 16-bit ImWchar");
    const ImWchar* const primary_ranges = reinterpret_cast<const ImWchar*>(kOverlayPrimaryRanges);
    ImFontConfig body_cfg;
    body_cfg.RasterizerDensity = density;
    font_body_ = have_regular ? io.Fonts->AddFontFromFileTTF(regular_path.string().c_str(), 17.0f, &body_cfg, primary_ranges) : nullptr;
    font_bold_ = have_bold ? io.Fonts->AddFontFromFileTTF(bold_path.string().c_str(), 17.0f, &body_cfg, primary_ranges) : nullptr;
    font_title_ = have_bold ? io.Fonts->AddFontFromFileTTF(bold_path.string().c_str(), 72.0f, nullptr, primary_ranges) : nullptr;
    if (!font_body_ || !font_bold_ || !font_title_) {
        // A broken install: the menu still draws, in ImGui's built-in font.
        io.Fonts->Clear();
        io.Fonts->AddFontDefault();
        font_body_ = font_bold_ = font_title_ = nullptr;
    }
    font_density_ = density;
    fonts_loaded_ = true;
}

bool OverlayPengvin::ensure_context(const pengvin_overlay& surface)
{
    if (!surface.draw_mesh || !surface.canvas_create || !surface.canvas_update || !surface.push_clip ||
        !surface.pop_clip)
        return false;
    if (!context_) {
        context_ = ImGui::CreateContext();
        ImGui::SetCurrentContext(context_);
        auto& io = ImGui::GetIO();
        io.IniFilename = nullptr;
        io.LogFilename = nullptr;
        io.BackendFlags |= ImGuiBackendFlags_RendererHasVtxOffset;
    }
    ImGui::SetCurrentContext(context_);
    const float wanted_density = ui_ ? menu_font_density(ui_->settings(), surface.width, surface.height, false) : 1.0f;
    if (fonts_loaded_ && std::fabs(wanted_density - font_density_) > 0.05f) {
        if (font_texture_ != 0u && surface.canvas_destroy)
            surface.canvas_destroy(surface.ctx, font_texture_);
        font_texture_ = 0u;
        fonts_loaded_ = false;
    }
    if (!fonts_loaded_)
        load_fonts(surface);
    if (!font_texture_) {
        auto& io = ImGui::GetIO();
        unsigned char* pixels = nullptr;
        int width = 0, height = 0;
        io.Fonts->GetTexDataAsRGBA32(&pixels, &width, &height);
        if (!pixels || width <= 0 || height <= 0)
            return false;
        const auto id = surface.canvas_create(surface.ctx, static_cast<uint32_t>(width), static_cast<uint32_t>(height));
        if (!id)
            return false;
        const auto stride = static_cast<uint32_t>(width) * 4u;
        if (surface.canvas_update(surface.ctx, id, pixels, static_cast<size_t>(height) * stride, stride) == 0) {
            if (surface.canvas_destroy)
                surface.canvas_destroy(surface.ctx, id);
            return false;
        }
        font_texture_ = id;
        io.Fonts->SetTexID(static_cast<ImTextureID>(id));
    }
    return true;
}

void OverlayPengvin::tick()
{
    // Like the Windows overlay's input swallow: while the menu is open the game doesn't get the
    // keyboard or the controller buttons the menu navigates with (or all pad + mouse when
    // lock_game_input is enabled). PengVIn lets a block lapse after a tick, so it is renewed every tick.
    const auto* h = platform::host();
    if (!h || !h->input.block_title || !menu_open_.load(std::memory_order_acquire))
        return;
    const uint32_t mask = lock_game_input_.load(std::memory_order_acquire)
        ? (PENGVIN_BLOCK_KEYBOARD | PENGVIN_BLOCK_ALL_PAD | PENGVIN_BLOCK_MOUSE)
        : (PENGVIN_BLOCK_KEYBOARD | PENGVIN_BLOCK_PAD_NAV);
    h->input.block_title(h->input.ctx, mask);
}

void OverlayPengvin::render(const pengvin_overlay& surface)
{
    std::lock_guard lock(mutex_);
    if (!running_.load(std::memory_order_acquire) || !ui_)
        return;

    struct RestoreContext {
        ImGuiContext* previous = ImGui::GetCurrentContext();
        ~RestoreContext() { ImGui::SetCurrentContext(previous); }
    } restore;
    if (!ensure_context(surface))
        return;

    static KbdNavPoller kbd_nav{};
    static GamepadNavPoller pad_nav{};
    static auto last = Clock::now();
    const auto now = Clock::now();
    const std::int64_t now_ms =
        std::chrono::duration_cast<std::chrono::milliseconds>(now.time_since_epoch()).count();
    const float dt = std::chrono::duration<float>(now - last).count();
    last = now;

    const MenuSettings cfg = ui_->settings();
    vise_luau_set_script_windows(cfg.script_windows);
    const bool fg = platform::game_foreground();

    GamepadSnapshot pad_snap{};
    const bool pad_connected = poll_pad(pad_snap);
    ui_->set_active_gamepad(pad_snap.kind, pad_snap.backend, pad_snap.device_name);

    if (!toggle_hint_seeded_ || ui_->is_open()) {
        if (std::string hint = query_formatted_toggle_binding(); !toggle_hint_seeded_ || hint != last_toggle_hint_) {
            toggle_hint_seeded_ = true;
            last_toggle_hint_ = hint;
            ui_->set_external_toggle_hint(std::move(hint));
        }
    }

    const std::uint16_t pad_buttons =
        pad_connected ? gamepad_snapshot_to_nav_buttons(pad_snap) : 0u;
    const std::uint16_t bound_pad = query_bound_pad_xinput_mask();
    const bool bound_chord_down =
        pad_connected && bound_pad != 0u && (pad_buttons & bound_pad) == bound_pad;

    if (toggle_requested_.exchange(false, std::memory_order_acq_rel) && fg) {
        if (bound_chord_down)
            g_last_input_was_gamepad.store(true, std::memory_order_release);
        ui_->toggle_open();
        if (pad_connected && pad_buttons != 0u)
            pad_nav.suppress_buttons(pad_buttons);
    }

    // Both keyboard and controller menu toggles belong to PengVIn's hotkeys (request_toggle),
    // so neither poller checks its own toggle binding.
    KbdNavActions kbd = kbd_nav.poll(
        fg, ui_->is_open(), ui_->is_filter_active(), ui_->is_page_searchable(), !ui_->filter_text().empty(), 0, 0,
        true, now_ms, [](int vk) noexcept { return platform::key_down(vk); },
        // Typed text comes from PengVIn's text input below.
        [](int, bool, bool) noexcept { return '\0'; });
    // While a script window the player clicked into has the keyboard, the keys it navigates with are its own. The
    // poller still runs, so a key held across the hand-back doesn't fire in the menu as a new press.
    if (script_keyboard_.load(std::memory_order_acquire)) {
        kbd.up = kbd.down = kbd.left = kbd.right = false;
        kbd.select = kbd.secondary = false;
    }
    // While a script slider's text field is open every key is the field's (Escape cancels it, not the page);
    // likewise while a native plugin's ImGui window has the keyboard. The poller ran, so the key latches stay
    // consistent.
    const bool script_text = script_text_.load(std::memory_order_acquire);
    if (script_text || text_capture_.load(std::memory_order_acquire))
        kbd = KbdNavActions{};
    if (kbd.any())
        g_last_input_was_gamepad.store(false, std::memory_order_release);
    if (kbd.begin_filter)     ui_->begin_filter();
    if (kbd.clear_filter)     ui_->clear_filter();
    if (kbd.up)               ui_->nav_up();
    if (kbd.down)             ui_->nav_down();
    if (kbd.left)             ui_->nav_left();
    if (kbd.right)            ui_->nav_right();
    if (kbd.page_up)          ui_->nav_page_up();
    if (kbd.page_down)        ui_->nav_page_down();
    if (kbd.home)             ui_->nav_home();
    if (kbd.end)              ui_->nav_end();
    if (kbd.select)           ui_->nav_select();
    if (kbd.back)             ui_->nav_back();
    if (kbd.secondary)        ui_->nav_secondary();
    if (kbd.filter_backspace) ui_->filter_backspace();

    const bool filter_now = ui_->is_open() && ui_->is_filter_active();
    // The script's text field drains its own typed text (pengvin_vise_overlay); the switch stays on for either.
    const bool want_text = filter_now || script_text;
    if (want_text != want_text_) {
        set_want_text(want_text);
        want_text_ = want_text;
        if (!script_text) {
            std::uint32_t discard[32];
            while (drain_typed(discard, std::size(discard)) == std::size(discard)) {
            }
        }
    } else if (filter_now && !script_text) {
        std::uint32_t typed[32];
        std::size_t n = 0u;
        while ((n = drain_typed(typed, std::size(typed))) > 0u) {
            for (std::size_t i = 0u; i < n; ++i) {
                // The filter takes printable ASCII, as on Windows.
                if (typed[i] >= 0x20u && typed[i] <= 0x7Eu)
                    ui_->filter_push_char(static_cast<char>(typed[i]));
            }
            if (n < std::size(typed))
                break;
        }
    }

    if (fg && cfg.gamepad_enabled && pad_connected) {
        // PengVIn delivers the toggle callback on the script tick thread, while this overlay frame
        // sees raw controller state immediately. Suppress the bound toggle chord before polling so
        // closing the menu with a controller chord cannot edit or activate the focused row first.
        if (bound_chord_down) {
            g_last_input_was_gamepad.store(true, std::memory_order_release);
            pad_nav.suppress_buttons(bound_pad);
        }
        const GamepadNavActions actions =
            pad_nav.poll_snapshot(pad_snap, ui_->is_open(), cfg.gamepad_enabled, kGamepadComboExternal, now_ms);
        if (actions.any())
            g_last_input_was_gamepad.store(true, std::memory_order_release);
        if (ui_->is_open()) {
            if (actions.up)        ui_->nav_up();
            if (actions.down)      ui_->nav_down();
            if (actions.page_up)   ui_->nav_page_up();
            if (actions.page_down) ui_->nav_page_down();
            if (actions.left)      ui_->nav_left();
            if (actions.right)     ui_->nav_right();
            if (actions.select)    ui_->nav_select();
            if (actions.back)      ui_->nav_back();
            if (actions.secondary) ui_->nav_secondary();
        }
    } else {
        pad_nav.reset_all();
    }

    ui_->apply_open_request(fg);
    (void)ui_->apply_dev_actions(fg);
    menu_open_.store(ui_->is_open(), std::memory_order_release);
    lock_game_input_.store(ui_->settings().lock_game_input, std::memory_order_release);
    filter_open_.store(ui_->is_open() && ui_->is_filter_active(), std::memory_order_release);

    HudState hud{};
    if (hud_provider_)
        hud = hud_provider_();

    if (surface.width <= 1.0f || surface.height <= 1.0f)
        return;
    auto& io = ImGui::GetIO();
    io.DisplaySize = ImVec2(surface.width, surface.height);
    io.DeltaTime = dt > 0.0f ? dt : 1.0f / 60.0f;
    ImGui::NewFrame();
    ImDrawList* dl = ImGui::GetForegroundDrawList();
    FallbackGlyphProvider fb_provider{};
    if (dl && (ui_->is_open() || global_menu_i18n().active_language_needs_cjk())) {
        if (!cjk_atlas_) {
            cjk_atlas_ = std::make_unique<CjkGlyphAtlas>();
            // Pre-warm built-in and community locale names (CJK, Latin-Extended, Cyrillic)
            // so the Language picker renders every option crisply on the first frame.
            const std::string_view warm = "简体中文 한국어 Español Português Deutsch Français Русский Tiếng Việt";
            std::size_t wpos = 0u;
            std::uint32_t wcp = 0u;
            FallbackGlyphMetrics wm{};
            while (decode_utf8_codepoint(warm, wpos, wcp))
                (void)cjk_atlas_->lookup_or_rasterize(wcp, wm);
        }
        if (cjk_canvas_ == 0u) {
            cjk_canvas_ = surface.canvas_create(surface.ctx, CjkGlyphAtlas::kAtlasSize, CjkGlyphAtlas::kAtlasSize);
            if (cjk_canvas_ != 0u) {
                if (surface.canvas_update(surface.ctx, cjk_canvas_, cjk_atlas_->rgba.data(), cjk_atlas_->rgba.size(),
                                          CjkGlyphAtlas::kAtlasSize * 4u) != 0)
                    cjk_atlas_->mark_uploaded();
                else
                    cjk_atlas_->dirty = true; // tried again after the menu draws
            }
        }
        if (cjk_canvas_ != 0u) {
            fb_provider.ctx = cjk_atlas_.get();
            fb_provider.reference_size_px = CjkGlyphAtlas::kRefFontPx;
            fb_provider.texture_id = cjk_canvas_;
            fb_provider.lookup_glyph = &CjkGlyphAtlas::lookup_thunk;
        }
    }
    ui_->set_fallback_glyph_provider(fb_provider);
    ui_->render(dl, surface.width, surface.height, font_title_, font_body_, font_bold_, hud, dt,
        [this, &surface](art::Picture pic, float x, float y, float w, float h) {
            if (!pictures_)
                pictures_ = std::make_unique<art::PreviewCache>();
            if (!picture_canvas_ || picture_shown_ != pic.key) {
                const auto frame = pictures_->get(pic);
                if (!frame)
                    return false;
                if (!picture_canvas_)
                    picture_canvas_ = surface.canvas_create(surface.ctx, art::Frame::width, art::Frame::height);
                if (!picture_canvas_ ||
                    surface.canvas_update(surface.ctx, picture_canvas_,
                                          reinterpret_cast<const uint8_t*>(frame->rgba.data()),
                                          frame->rgba.size() * 4u, art::Frame::width * 4u) == 0)
                    return false;
                picture_shown_ = pic.key;
            }
            ImGui::GetForegroundDrawList()->AddImage(static_cast<ImTextureID>(picture_canvas_), ImVec2(x, y),
                                                     ImVec2(x + w, y + h));
            return true;
        });

    // Upload the glyphs drawn this frame before the frame's meshes reach the canvas.
    if (cjk_canvas_ != 0u && cjk_atlas_ && cjk_atlas_->dirty) {
        std::uint32_t x = 0u, y = 0u, w = 0u, h = 0u;
        constexpr std::uint32_t stride = CjkGlyphAtlas::kAtlasSize * 4u;
        bool done = false;
        if (surface.canvas_update_rect && cjk_atlas_->dirty_rect(x, y, w, h)) {
            const std::size_t first = static_cast<std::size_t>(y) * stride + static_cast<std::size_t>(x) * 4u;
            const std::size_t len = static_cast<std::size_t>(h - 1u) * stride + static_cast<std::size_t>(w) * 4u;
            done = surface.canvas_update_rect(surface.ctx, cjk_canvas_, x, y, w, h, cjk_atlas_->rgba.data() + first,
                                              len, stride) != 0;
        }
        if (!done)
            done = surface.canvas_update(surface.ctx, cjk_canvas_, cjk_atlas_->rgba.data(), cjk_atlas_->rgba.size(),
                                         stride) != 0;
        if (done)
            cjk_atlas_->mark_uploaded();
    }
    ImGui::Render();
    static OverlayMesh mesh;
    (void)mesh.draw(surface, *ImGui::GetDrawData());
}

} // namespace vise_menu
