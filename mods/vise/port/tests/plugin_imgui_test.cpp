// Offline verification harness for PluginImGuiHost (vise/port/plugin_imgui_host.hpp).
// Covers:
//   - C1: ImGui draw_mesh runs after OverlayUi replay (never covered by "VISE plugins" rect)
//   - C2: ImGui-only plugin tab activates pointer capture without any Luau/OverlayUi widgets
//   - C3: Unbalanced ImGui::Begin() in a plugin tab recovers cleanly without abort()
//   - C4: InputText triggers set_want_text(true), receives drain_typed chars, releases on close
//   - C5: context getter returns nullptr outside frame, off-thread, and when canvas_create fails
//   - I3: keyboard events forwarded and swallowed when ImGui has keyboard/text focus
//   - I6: version & allocator exports match Dear ImGui 1.91.6

#include <pengvin_mod.h>
#include <vise.h>
#include <imgui.h>

#include <atomic>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <iostream>
#include <string>
#include <thread>
#include <vector>

extern "C" {
bool pengvin_vise_init(const pengvin_host_api_t* host, const char* scripts_dir) noexcept;
void pengvin_vise_register_plugin(const char* name, uintptr_t init_ptr, uintptr_t shutdown_ptr) noexcept;
void pengvin_vise_toggle_menu() noexcept;
void pengvin_vise_overlay(const pengvin_overlay_t* surface) noexcept;
bool pengvin_vise_on_key(uint8_t vk, bool down, uint16_t repeats, uint8_t modifiers) noexcept;
bool pengvin_vise_on_mouse(uint8_t buttons, int32_t dx, int32_t dy, int32_t wheel) noexcept;
void pengvin_vise_shutdown() noexcept;
void* pengvin_vise_get_imgui_context() noexcept;
void pengvin_vise_get_imgui_alloc_funcs(void** out_alloc, void** out_free, void** out_user) noexcept;
const char* pengvin_vise_get_imgui_version() noexcept;
void pengvin_vise_set_menu_open(int32_t open) noexcept;
void vise_core_set_menu_open(int32_t open) { pengvin_vise_set_menu_open(open); }
int vise_opus_decode_s16(const uint8_t*, size_t, int16_t*, size_t, uint32_t*, uint32_t*) { return 0; }
}

namespace {

bool g_fail_canvas = false;
int g_canvas_creates = 0;
int g_mesh_draws = 0;
int g_rect_draws = 0;
int g_last_rect_seq = 0;
int g_first_plugin_mesh_seq = 0;
int g_draw_seq = 0;
bool g_want_text_state = false;
int g_want_text_true_calls = 0;
int g_want_text_false_calls = 0;
std::vector<uint32_t> g_typed_queue;
bool g_pointer_queried = false;

uint32_t fake_canvas_create(uintptr_t, uint32_t, uint32_t)
{
    if (g_fail_canvas)
        return 0u;
    return static_cast<uint32_t>(++g_canvas_creates);
}

int32_t fake_canvas_update(uintptr_t, uint32_t, const uint8_t*, size_t, uint32_t) { return 1; }
void fake_canvas_destroy(uintptr_t, uint32_t) {}
void fake_push_clip(uintptr_t, float, float, float, float) {}
void fake_pop_clip(uintptr_t) {}

void fake_rect(uintptr_t, float, float, float, float, float, float, float, float, float)
{
    ++g_rect_draws;
    g_last_rect_seq = ++g_draw_seq;
}

void fake_draw_mesh(uintptr_t, uint32_t, const pengvin_mesh_vertex_t*, size_t vcount,
                    const uint32_t*, size_t icount)
{
    const int seq = ++g_draw_seq;
    if (vcount > 0 && icount > 0) {
        ++g_mesh_draws;
        if (g_first_plugin_mesh_seq == 0 && g_last_rect_seq > 0)
            g_first_plugin_mesh_seq = seq;
    }
}

bool fake_pointer_pos(float* x, float* y)
{
    g_pointer_queried = true;
    *x = 120.0f;
    *y = 120.0f;
    return true;
}

void fake_set_want_text(uintptr_t, bool want)
{
    g_want_text_state = want;
    if (want)
        ++g_want_text_true_calls;
    else
        ++g_want_text_false_calls;
}

size_t fake_drain_typed(uintptr_t, uint32_t* out, size_t cap)
{
    if (!g_want_text_state || g_typed_queue.empty())
        return 0u;
    const size_t n = std::min(cap, g_typed_queue.size());
    for (size_t i = 0u; i < n; ++i)
        out[i] = g_typed_queue[i];
    g_typed_queue.erase(g_typed_queue.begin(), g_typed_queue.begin() + static_cast<std::ptrdiff_t>(n));
    return n;
}

// Plugin state
vise_handle_t g_ui_handle{};
bool g_test_unbalanced = false;
bool g_focus_input = false;
char g_input_buf[64] = {};
void* g_seen_ctx_in_callback = nullptr;
bool g_off_thread_ctx_was_null = false;
bool g_enter_down_in_imgui = false;

void VISE_CALL test_plugin_ui(void*)
{
    g_seen_ctx_in_callback = pengvin_vise_get_imgui_context();
    // C5: off-thread call must return nullptr even while inside a frame.
    std::thread other([] {
        g_off_thread_ctx_was_null = (pengvin_vise_get_imgui_context() == nullptr);
    });
    other.join();

    if (!g_seen_ctx_in_callback)
        return;

    ImGui::SetNextWindowPos(ImVec2(80.0f, 80.0f), ImGuiCond_Always);
    ImGui::SetNextWindowSize(ImVec2(300.0f, 160.0f), ImGuiCond_Always);
    if (g_focus_input)
        ImGui::SetNextWindowFocus();
    if (ImGui::Begin("ImGui Test Plugin")) {
        ImGui::TextUnformatted("Hello from ImGui");
        if (g_focus_input)
            ImGui::SetKeyboardFocusHere();
        ImGui::InputText("##txt", g_input_buf, sizeof(g_input_buf));
        g_enter_down_in_imgui = ImGui::IsKeyDown(ImGuiKey_Enter);
        if (!g_test_unbalanced)
            ImGui::End();
        // When g_test_unbalanced == true, intentionally omit ImGui::End() to test C3 recovery!
    }
}

vise_status_t VISE_CALL test_plugin_init(const vise_host_api_v1* host, vise_plugin_info_v1* info)
{
    if (info) {
        info->size = sizeof(*info);
        info->abi_major = VISE_ABI_MAJOR;
        info->abi_minor = VISE_ABI_MINOR;
        info->name = {"imgui_test", 10};
        info->version = {"1.0.0", 5};
        info->author = {"test", 4};
    }
    if (host && host->register_ui) {
        vise_str_view_t tab{"ImGui Test", 10};
        (void)host->register_ui(host->ctx, tab, &test_plugin_ui, nullptr, &g_ui_handle);
    }
    return VISE_OK;
}

void VISE_CALL test_plugin_shutdown(const vise_host_api_v1* host)
{
    if (host && host->unregister_ui && g_ui_handle.id != 0) {
        (void)host->unregister_ui(host->ctx, g_ui_handle);
        g_ui_handle = {};
    }
}

void check(bool cond, const char* msg)
{
    if (!cond) {
        std::cerr << "FAIL: " << msg << "\n";
        std::_Exit(1);
    }
    std::cout << "PASS: " << msg << "\n";
}

} // namespace

int main()
{
    const auto tmp = std::filesystem::temp_directory_path() / "vise_plugin_imgui_hardened_test";
    std::filesystem::remove_all(tmp);
    const auto scripts_dir = tmp / "scripts";
    std::filesystem::create_directories(scripts_dir);

    const std::string mod_dir = std::filesystem::current_path().string() + "/vise";
    pengvin_host_api_t host{};
    host.abi_version = PENGVIN_MOD_ABI_VERSION;
    host.mod_dir = {reinterpret_cast<const uint8_t*>(mod_dir.data()), mod_dir.size()};
    host.input.window_focused = []() -> bool { return true; };
    host.input.pointer_pos = &fake_pointer_pos;
    host.input_ext.set_want_text = &fake_set_want_text;
    host.input_ext.drain_typed = &fake_drain_typed;

    check(pengvin_vise_init(&host, scripts_dir.c_str()), "pengvin_vise_init succeeded");
    check(std::strcmp(pengvin_vise_get_imgui_version(), IMGUI_VERSION) == 0,
          "I6: vise_core_get_imgui_version matches IMGUI_VERSION");
    void *a = nullptr, *f = nullptr, *u = nullptr;
    pengvin_vise_get_imgui_alloc_funcs(&a, &f, &u);
    check(a != nullptr && f != nullptr, "I6: vise_core_get_imgui_alloc_funcs valid");
    check(pengvin_vise_get_imgui_context() == nullptr,
          "C5: context getter returns nullptr outside overlay frame");

    pengvin_vise_register_plugin("imgui_test",
                                 reinterpret_cast<uintptr_t>(&test_plugin_init),
                                 reinterpret_cast<uintptr_t>(&test_plugin_shutdown));

    pengvin_overlay_t surface{};
    surface.size = sizeof(surface);
    surface.width = 1920.0f;
    surface.height = 1080.0f;
    surface.canvas_create = &fake_canvas_create;
    surface.canvas_update = &fake_canvas_update;
    surface.canvas_destroy = &fake_canvas_destroy;
    surface.push_clip = &fake_push_clip;
    surface.pop_clip = &fake_pop_clip;
    surface.rect = &fake_rect;
    surface.draw_mesh = &fake_draw_mesh;

    // Open VISE Menu (frame 1 toggles menu open).
    pengvin_vise_toggle_menu();
    pengvin_vise_overlay(&surface);

    // C5: canvas_create failure -> begin_frame fails -> context getter returns nullptr inside callback.
    g_fail_canvas = true;
    g_seen_ctx_in_callback = reinterpret_cast<void*>(1);
    pengvin_vise_overlay(&surface);
    check(g_seen_ctx_in_callback == nullptr,
          "C5: failed font canvas returns nullptr context inside register_ui");
    g_fail_canvas = false;

    // Normal frame + C3 unbalanced Begin() recovery test.
    g_test_unbalanced = true;
    g_rect_draws = 0;
    g_last_rect_seq = 0;
    g_first_plugin_mesh_seq = 0;
    g_draw_seq = 0;
    pengvin_vise_overlay(&surface);
    check(g_seen_ctx_in_callback != nullptr, "active ImGui context provided inside register_ui");
    check(g_off_thread_ctx_was_null, "C5: off-thread context getter returns nullptr during frame");
    check(pengvin_vise_get_imgui_context() == nullptr,
          "C5: context getter returns nullptr immediately after frame");
    check(g_first_plugin_mesh_seq > g_last_rect_seq || g_rect_draws == 0,
          "C1: ImGui mesh drawn after OverlayUi rects");
    g_test_unbalanced = false;

    // C2: ImGui-only tab enabled pointer capture on previous frame -> next frame queries pointer!
    g_pointer_queried = false;
    g_focus_input = true;
    pengvin_vise_overlay(&surface);
    g_focus_input = false;
    pengvin_vise_overlay(&surface);
    check(g_pointer_queried, "C2: ImGui-only plugin window activated pointer capture");
    check(g_want_text_state && g_want_text_true_calls >= 1,
          "C4: focused InputText enabled set_want_text(true)");

    // I3: keys swallowed while ImGui has text/keyboard focus.
    check(pengvin_vise_on_key('A', true, 0, 0),
          "I3: pengvin_vise_on_key swallows keys while ImGui has keyboard/text focus");

    // C4: typed characters arrive in InputText via drain_typed.
    g_focus_input = false;
    g_typed_queue = {'H', 'i', '!'};
    pengvin_vise_overlay(&surface);
    check(std::string(g_input_buf) == "Hi!",
          "C4: InputText received typed characters via drain_typed");

    // Stuck-key regression test: Enter down ends InputText focus on next frame; Enter up
    // arrives after focus dropped and must STILL reach ImGui so Enter is not stuck down.
    check(pengvin_vise_on_key(0x0Du, true, 0, 0),
          "I3: Enter down swallowed while InputText focused");
    pengvin_vise_overlay(&surface);
    (void)pengvin_vise_on_key(0x0Du, false, 0, 0);
    pengvin_vise_overlay(&surface);
    check(!g_enter_down_in_imgui,
          "I3: Enter key-up delivered after InputText unfocus (no stuck key)");

    // Close overlay -> releases want_text (C4 / M6).
    pengvin_vise_toggle_menu();
    pengvin_vise_overlay(&surface);
    pengvin_vise_overlay(&surface);
    check(!g_want_text_state && g_want_text_false_calls >= 1,
          "C4/M6: closing overlay releases set_want_text(false)");

    pengvin_vise_shutdown();
    check(pengvin_vise_get_imgui_context() == nullptr, "clean shutdown destroys context");

    std::filesystem::remove_all(tmp);
    std::cout << "ALL HARDENED PLUGIN IMGUI CHECKS PASSED!\n";
    return 0;
}
