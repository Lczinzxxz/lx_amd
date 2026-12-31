// OverlayD3D11 worker lifecycle, including recovery from a closed overlay HWND.

#include "../src/external_hud_render.hpp"
#include "../src/menu_ui.hpp"
#include "../src/overlay_d3d11.hpp"

#include <vise/dx12_imgui_overlay.hpp>
#include <vise/external_hud.hpp>

#include <imgui.h>

#include <atomic>
#include <chrono>
#include <cstdio>
#include <windows.h>

namespace {

int g_failures = 0;

#define CHECK(cond)                                                       \
    do {                                                                  \
        if (!(cond)) {                                                    \
            std::fprintf(stderr, "FAIL (line %d): %s\n", __LINE__, #cond); \
            ++g_failures;                                                 \
        }                                                                 \
    } while (0)

void test_worker_exit_callback_runs_once_per_worker() {
    vise_menu::MenuUi ui;
    vise_menu::OverlayD3D11 overlay;
    std::atomic<int> exits{0};
    auto hud = []() { return vise_menu::HudState{}; };
    auto on_exit = [&exits]() { exits.fetch_add(1, std::memory_order_acq_rel); };

    // A stop straight after start may reach the worker before its loop does;
    // the exit callback still runs.
    CHECK(overlay.start(&ui, hud, {}, on_exit));
    overlay.stop();
    CHECK(!overlay.is_running());
    CHECK(exits.load() == 1);

    // A second worker runs it again, once.
    CHECK(overlay.start(&ui, hud, {}, on_exit));
    overlay.stop();
    CHECK(exits.load() == 2);

    // stop() on a stopped overlay runs nothing more.
    overlay.stop();
    CHECK(exits.load() == 2);
}

void test_no_exit_callback_is_fine() {
    vise_menu::MenuUi ui;
    vise_menu::OverlayD3D11 overlay;
    CHECK(overlay.start(&ui, []() { return vise_menu::HudState{}; }));
    overlay.stop();
    CHECK(!overlay.is_running());
}

template <typename Predicate>
bool wait_for(Predicate&& ready) {
    const auto end = std::chrono::steady_clock::now() + std::chrono::seconds(10);
    while (std::chrono::steady_clock::now() < end) {
        MSG msg{};
        while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if (ready()) return true;
        Sleep(16);
    }
    return false;
}

void test_worker_recovers_window_close() {
    const HWND game = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP, L"STATIC", L"Game window fixture",
                                     WS_POPUP | WS_VISIBLE, 0, 0, 800, 600,
                                     nullptr, nullptr, GetModuleHandleW(nullptr), nullptr);
    CHECK(game != nullptr);
    if (!game) return;

    vise_menu::MenuUi ui;
    vise_menu::OverlayD3D11 overlay;
    std::atomic<bool> menu_reported_open{false};
    std::atomic<int> exits{0};
    CHECK(overlay.start(&ui, [&]() {
        menu_reported_open.store(ui.is_open());
        return vise_menu::HudState{};
    }, {}, [&]() { ++exits; }));
    ui.request_open();

    constexpr auto overlay_class = L"ViseMenuTransparentOverlayClass";
    HWND first = nullptr;
    const bool opened = wait_for([&]() {
        first = FindWindowW(overlay_class, nullptr);
        return first && IsWindowVisible(first) && menu_reported_open.load();
    });
    CHECK(opened);
    if (opened) {
        CHECK(PostMessageW(first, WM_CLOSE, 0, 0));
        CHECK(wait_for([&]() {
            const HWND replacement = FindWindowW(overlay_class, nullptr);
            return replacement && replacement != first && IsWindowVisible(replacement);
        }));
        CHECK(overlay.is_running());
        CHECK(exits.load() == 0);
    }

    // Losing the game HWND must also release the published menu/input state.
    DestroyWindow(game);
    CHECK(wait_for([&]() { return !menu_reported_open.load(); }));
    overlay.stop();
    CHECK(exits.load() == 1);
}

vise::core::ExternalHudBuffer* g_test_ext_hud_buf = nullptr;

int VISE_CALL test_poll_external_hud(vise_external_hud_poll_v1_t* io_poll) {
    if (!g_test_ext_hud_buf)
        return 0;
    return g_test_ext_hud_buf->read_snapshot(io_poll, false);
}

void test_external_hud_client_and_imgui_render() {
    using namespace vise::core;

    ExternalHudBuffer buf;
    g_test_ext_hud_buf = &buf;

    vise_menu::ExternalHudClient client;
    client.set_poll_fn_for_test(&test_poll_external_hud);

    // Build a minimal headless ImGui context (CPU font atlas only, zero GPU).
    ImGuiContext* ctx = ImGui::CreateContext();
    CHECK(ctx != nullptr);
    ImGui::SetCurrentContext(ctx);
    ImGuiIO& io = ImGui::GetIO();
    io.IniFilename = nullptr;
    io.DisplaySize = ImVec2(2560.0f, 1440.0f);
    ImFont* font = io.Fonts->AddFontDefault();
    unsigned char* pixels = nullptr;
    int tex_w = 0, tex_h = 0;
    io.Fonts->GetTexDataAsRGBA32(&pixels, &tex_w, &tex_h);
    CHECK(font != nullptr && font->IsLoaded());

    // 1. When DX12 overlay is active, external HUD is suppressed -> overlay stays idle.
    buf.set_mode(ExternalHudMode::dx12_active);
    client.poll(2560.0f, 1440.0f, font, font);
    CHECK(!client.active());
    CHECK(!client.has_commands());
    CHECK(!vise_menu::overlay_hwnd_should_show(false, client.has_commands(), true, false, false));

    // 2. When DX12 Present is skipped (frame_gen_compat = safe), external HUD activates.
    buf.set_mode(ExternalHudMode::external_active);
    ExternalHudCaptureContext cap;
    cap.reset(1920.0f, 1080.0f);
    cap.record_push_clip_rect(10.0f, 10.0f, 600.0f, 400.0f);
    cap.record_rect(20.0f, 20.0f, 280.0f, 90.0f, 0.08f, 0.10f, 0.16f, 0.88f, 8.0f);
    cap.record_rect_outline(20.0f, 20.0f, 280.0f, 90.0f, 0.40f, 0.80f, 1.00f, 0.90f, 8.0f, 1.5f);
    cap.record_rect_gradient(24.0f, 24.0f, 272.0f, 12.0f,
                             1.0f, 0.2f, 0.6f, 0.9f,
                             0.2f, 0.8f, 1.0f, 0.9f,
                             VISE_GRADIENT_HORIZONTAL);
    cap.record_line(30.0f, 60.0f, 290.0f, 60.0f, 0.9f, 0.9f, 0.9f, 0.7f, 1.5f);
    cap.record_text(160.0f, 70.0f, "Emotes", 18.0f, 1.0f,
                    VISE_TEXT_WEIGHT_BOLD, 1.0f, 1.0f, 1.0f, 1.0f, VISE_TEXT_ALIGN_CENTER);
    // Intentionally leave clip rect unpopped before publish; finish_frame balances it.
    buf.publish(cap);

    client.poll(2560.0f, 1440.0f, font, font);
    CHECK(client.active());
    CHECK(client.has_commands());
    // Menu closed + non-empty external HUD => D3D11 overlay HWND wakes up.
    CHECK(vise_menu::overlay_hwnd_should_show(false, client.has_commands(), true, false, false));

    ImGui::NewFrame();
    ImDrawList* dl = ImGui::GetBackgroundDrawList();
    const int clip_depth_before = dl->_ClipRectStack.Size;
    const int vtx_before = dl->VtxBuffer.Size;
    const std::size_t rendered = client.render(dl, 2560.0f, 1440.0f, font, font);
    CHECK(rendered == 5u);
    CHECK(dl->VtxBuffer.Size > vtx_before);
    CHECK(dl->_ClipRectStack.Size == clip_depth_before);

    // Also verify render_external_hud_commands itself balances an unmatched raw PUSH_CLIP.
    vise_external_hud_cmd_v1_t raw_cmds[2]{};
    raw_cmds[0].kind = VISE_EXT_HUD_CMD_PUSH_CLIP;
    raw_cmds[0].x = 0.0f; raw_cmds[0].y = 0.0f; raw_cmds[0].w = 100.0f; raw_cmds[0].h = 100.0f;
    raw_cmds[1].kind = VISE_EXT_HUD_CMD_RECT;
    raw_cmds[1].x = 5.0f; raw_cmds[1].y = 5.0f; raw_cmds[1].w = 20.0f; raw_cmds[1].h = 20.0f;
    raw_cmds[1].r = 1.0f; raw_cmds[1].g = 1.0f; raw_cmds[1].b = 1.0f; raw_cmds[1].a = 1.0f;
    CHECK(vise_menu::render_external_hud_commands(
              dl, 2560.0f, 1440.0f, 1920.0f, 1080.0f, font, font, raw_cmds, 2u, nullptr, 0u) == 1u);
    CHECK(dl->_ClipRectStack.Size == clip_depth_before);
    ImGui::EndFrame();

    // 3. Consumer stops drawing -> zero stale frames, overlay returns to idle/hidden.
    cap.reset(2560.0f, 1440.0f);
    buf.publish(cap);
    client.poll(2560.0f, 1440.0f, font, font);
    CHECK(client.active());
    CHECK(!client.has_commands());
    CHECK(!vise_menu::overlay_hwnd_should_show(false, client.has_commands(), true, false, false));

    ImGui::DestroyContext(ctx);
    g_test_ext_hud_buf = nullptr;
}

void test_dx12_bridge_and_public_api_external_hud_routing() {
    using namespace vise::core;

    // Ensure no ImGui context is current during capture — proves the bridge and
    // public draw API route cleanly to ExternalHudCaptureContext without DX12 ImGui.
    ImGui::SetCurrentContext(nullptr);

    auto& global_buf = external_hud_buffer();
    global_buf.set_mode(ExternalHudMode::external_active);
    global_buf.set_viewport_size(1920.0f, 1080.0f);

    const ViseUiDrawBridge bridge = make_imgui_ui_draw_bridge();
    CHECK(bridge.draw_rect != nullptr);
    CHECK(bridge.draw_rect_outline != nullptr);
    CHECK(bridge.draw_rect_gradient != nullptr);
    CHECK(bridge.draw_line != nullptr);
    CHECK(bridge.draw_text != nullptr);
    CHECK(bridge.draw_text_ex != nullptr);
    CHECK(bridge.draw_text_px != nullptr);
    CHECK(bridge.measure_text != nullptr);
    CHECK(bridge.measure_text_px != nullptr);
    CHECK(bridge.get_viewport_size != nullptr);
    CHECK(bridge.push_clip_rect != nullptr);
    CHECK(bridge.pop_clip_rect != nullptr);

    // Outside capture scope, get_viewport_size still returns the external overlay size.
    float vp_w = 0.0f;
    float vp_h = 0.0f;
    bridge.get_viewport_size(bridge.ctx, &vp_w, &vp_h);
    CHECK(vp_w == 1920.0f && vp_h == 1080.0f);

    ExternalHudCaptureContext cap;
    cap.reset(1920.0f, 1080.0f);
    {
        ScopedExternalHudCapture scope(&cap);

        float cap_w = 0.0f;
        float cap_h = 0.0f;
        bridge.get_viewport_size(bridge.ctx, &cap_w, &cap_h);
        CHECK(cap_w == 1920.0f && cap_h == 1080.0f);

        // Emulate vi_emotes.luau calling vise.ui.* bridge methods.
        bridge.push_clip_rect(bridge.ctx, 0.0f, 0.0f, 800.0f, 600.0f);
        bridge.draw_rect(bridge.ctx, 40.0f, 40.0f, 220.0f, 64.0f, 0.05f, 0.05f, 0.08f, 0.85f, 6.0f);
        bridge.draw_rect_outline(bridge.ctx, 40.0f, 40.0f, 220.0f, 64.0f, 1.0f, 1.0f, 1.0f, 0.5f, 6.0f, 1.0f);
        bridge.draw_rect_gradient(bridge.ctx, 44.0f, 44.0f, 212.0f, 8.0f,
                                  1.0f, 0.3f, 0.5f, 1.0f,
                                  0.2f, 0.7f, 1.0f, 1.0f,
                                  VISE_GRADIENT_HORIZONTAL);
        bridge.draw_line(bridge.ctx, 44.0f, 72.0f, 256.0f, 72.0f, 1.0f, 1.0f, 1.0f, 0.4f, 1.0f);
        bridge.draw_text(bridge.ctx, 52.0f, 52.0f, "Wave", 1.0f, 1.0f, 1.0f, 1.0f);
        bridge.draw_text_ex(bridge.ctx, 52.0f, 76.0f, "Dance", 0.9f, 0.9f, 1.0f, 1.0f, 0u);
        bridge.draw_text_px(bridge.ctx, 150.0f, 90.0f, "Sit", 16.0f, VISE_TEXT_WEIGHT_BOLD,
                            1.0f, 0.9f, 0.2f, 1.0f, VISE_TEXT_ALIGN_CENTER);
        float tw = 0.0f;
        float th = 0.0f;
        bridge.measure_text(bridge.ctx, "Wave", 0u, &tw, &th);
        CHECK(tw > 0.0f && th > 0.0f);
        bridge.measure_text_px(bridge.ctx, "Wave", 24.0f, VISE_TEXT_WEIGHT_BOLD, &tw, &th);
        CHECK(tw > 0.0f && th >= 20.0f);
        bridge.pop_clip_rect(bridge.ctx);

        // Emulate a native register_hud plugin calling vise_draw_api_v1.
        const vise_draw_api_v1 api = make_external_overlay_draw_api(1920.0f, 1080.0f);
        CHECK(api.viewport_width == 1920.0f && api.viewport_height == 1080.0f);
        CHECK(api.draw_rect != nullptr);
        CHECK(api.draw_text != nullptr);
        CHECK(api.draw_text_px != nullptr);
        CHECK(api.measure_text != nullptr);
        CHECK(api.measure_text_px != nullptr);
        CHECK(api.draw_rect_gradient != nullptr);
        api.draw_rect(api.ctx, 300.0f, 40.0f, 120.0f, 40.0f, 0.1f, 0.2f, 0.3f, 0.9f, 4.0f);
        const vise_str_view_t sv_pose{"Pose", 4u};
        const vise_str_view_t sv_active{"Active", 6u};
        api.draw_text(api.ctx, 310.0f, 50.0f, sv_pose, 1.25f, 1.0f, 1.0f, 1.0f, 1.0f, VISE_TEXT_ALIGN_LEFT);
        api.draw_text_px(api.ctx, 360.0f, 65.0f, sv_active, 15.0f, VISE_TEXT_WEIGHT_REGULAR,
                         0.4f, 1.0f, 0.6f, 1.0f, VISE_TEXT_ALIGN_CENTER);
        float ptw = 0.0f;
        float pth = 0.0f;
        api.measure_text(api.ctx, sv_pose, 1.5f, &ptw, &pth);
        CHECK(ptw > 0.0f && pth > 0.0f);
    }

    global_buf.publish(cap);
    CHECK(global_buf.has_published_commands());

    g_test_ext_hud_buf = &global_buf;
    vise_menu::ExternalHudClient client;
    client.set_poll_fn_for_test(&test_poll_external_hud);

    ImGuiContext* ctx = ImGui::CreateContext();
    CHECK(ctx != nullptr);
    ImGui::SetCurrentContext(ctx);
    ImGuiIO& io = ImGui::GetIO();
    io.IniFilename = nullptr;
    io.DisplaySize = ImVec2(1920.0f, 1080.0f);
    ImFont* font = io.Fonts->AddFontDefault();
    unsigned char* pixels = nullptr;
    int tex_w = 0, tex_h = 0;
    io.Fonts->GetTexDataAsRGBA32(&pixels, &tex_w, &tex_h);

    client.poll(1920.0f, 1080.0f, font, font);
    CHECK(client.active());
    CHECK(client.has_commands());

    ImGui::NewFrame();
    ImDrawList* dl = ImGui::GetBackgroundDrawList();
    // 7 visible bridge primitives + 3 visible native API primitives = 10 drawn primitives
    // (PUSH_CLIP / POP_CLIP are applied and balanced, not counted as drawn primitives).
    const std::size_t rendered = client.render(dl, 1920.0f, 1080.0f, font, font);
    CHECK(rendered == 10u);
    ImGui::EndFrame();

    ImGui::DestroyContext(ctx);
    global_buf.clear_published();
    global_buf.set_mode(ExternalHudMode::disabled);
    g_test_ext_hud_buf = nullptr;
}

} // namespace

int main() {
    test_worker_exit_callback_runs_once_per_worker();
    test_no_exit_callback_is_fine();
    test_worker_recovers_window_close();
    test_external_hud_client_and_imgui_render();
    test_dx12_bridge_and_public_api_external_hud_routing();
    if (g_failures > 0) {
        std::fprintf(stderr, "vise_menu_overlay_tests FAILED (%d failure(s))\n", g_failures);
        return 1;
    }
    std::puts("vise_menu_overlay_tests PASS");
    return 0;
}
