#include "../src/explosion_catalog.hpp"
#include "../src/factory_versions.hpp"
#include "../src/input_nav.hpp"
#include "../src/leonida_landmarks.hpp"
#include "../src/loadout_presets.hpp"
#include "../src/luau_script_manager.hpp"
#include "../src/menu_control_pipe.hpp"
#include "../src/menu_settings.hpp"
#include "../src/menu_banner.hpp"
#include "../src/menu_ui.hpp"
#include "../src/natives.hpp"
#include "../src/object_ped_catalog.hpp"
#include "../src/plugin_menu_registry.hpp"
#include "../src/saved_locations.hpp"
#include "../src/scenario_catalog.hpp"
#include "../src/scarlett_runtime.hpp"
#include "../src/trainer.hpp"
#include "../src/vehicle_catalog.hpp"
#include "../src/vehicle_favorites.hpp"
#include "../src/world_poi_catalog.hpp"

#include <vise_story.hpp>

#include <imgui.h>
#include <Windows.h>

#include <array>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <limits>
#include <string>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <cstdlib>
#include <cstring>
#include <set>
#include <vector>

namespace {

int g_failures = 0;

void check_impl(bool cond, const char* expr, const char* file, int line) {
    if (!cond) {
        std::fprintf(stderr, "FAIL [%s:%d]: %s\n", file, line, expr);
        ++g_failures;
    }
}

#define CHECK(expr) check_impl(static_cast<bool>(expr), #expr, __FILE__, __LINE__)

bool approx_eq(float a, float b, float eps = 1e-4f) noexcept {
    return std::fabs(a - b) <= eps;
}

vise_menu::MenuRow make_header(std::string label) {
    vise_menu::MenuRow r{};
    r.kind = vise_menu::RowKind::SectionHeader;
    r.label = std::move(label);
    return r;
}

vise_menu::MenuRow make_action(std::string label, std::function<void()> cb = {}) {
    vise_menu::MenuRow r{};
    r.kind = vise_menu::RowKind::Action;
    r.label = std::move(label);
    r.description = "Action description";
    r.on_activate = std::move(cb);
    return r;
}

vise_menu::MenuRow make_submenu(std::string label, std::string target, std::function<void()> cb = {}) {
    vise_menu::MenuRow r{};
    r.kind = vise_menu::RowKind::Submenu;
    r.label = std::move(label);
    r.target_menu = std::move(target);
    r.description = "Submenu description";
    r.on_activate = std::move(cb);
    return r;
}

void test_open_request() {
    vise_menu::MenuUi ui{};
    ui.request_open();
    ui.apply_open_request(false);
    ui.apply_open_request(true);
    CHECK(!ui.is_open());

    ui.request_open();
    ui.request_open();
    CHECK(!ui.is_open());
    ui.apply_open_request(true);
    CHECK(ui.is_open());
    ui.request_open();
    ui.apply_open_request(true);
    CHECK(ui.is_open());
    ui.nav_back();
    ui.apply_open_request(true);
    CHECK(!ui.is_open());
}

void test_open_close_and_settings() {
    vise_menu::MenuUi ui{};
    CHECK(!ui.is_open());
    CHECK(ui.current_menu_id() == "main");
    CHECK(ui.selected_index() == 0);

    ui.set_open(true);
    CHECK(ui.is_open());
    ui.set_open(true);
    CHECK(ui.is_open());

    ui.toggle_open();
    CHECK(!ui.is_open());
    ui.toggle_open();
    CHECK(ui.is_open());

    // At root with empty nav stack, nav_back() closes the menu.
    ui.nav_back();
    CHECK(!ui.is_open());

    vise_menu::MenuSettings s = ui.settings();
    s.theme = static_cast<int>(vise_menu::ThemeId::ViceDusk);
    s.pos_x = 0.05f;
    s.pos_y = 0.08f;
    s.width = 0.25f;
    s.toggle_vk = 0x2D;
    ui.set_settings(s);

    const vise_menu::MenuSettings got = ui.settings();
    CHECK(got.theme == static_cast<int>(vise_menu::ThemeId::ViceDusk));
    CHECK(approx_eq(got.pos_x, 0.05f));
    CHECK(approx_eq(got.pos_y, 0.08f));
    CHECK(approx_eq(got.width, 0.25f));
    CHECK(got.toggle_vk == 0x2D);
}

void test_navigation_wraparound_and_section_headers() {
    vise_menu::MenuUi ui{};
    ui.set_page_builder([](const std::string& id) {
        vise_menu::MenuPage page{};
        page.id = id;
        page.subtitle = "Navigation Test";
        page.rows.push_back(make_header("Leading Header"));  // 0
        page.rows.push_back(make_action("First"));           // 1
        page.rows.push_back(make_header("Middle Header A")); // 2
        page.rows.push_back(make_header("Middle Header B")); // 3
        page.rows.push_back(make_action("Second"));          // 4
        page.rows.push_back(make_action("Third"));           // 5
        page.rows.push_back(make_header("Trailing Header")); // 6
        return page;
    });

    // Initial clamp skips the leading SectionHeader.
    CHECK(ui.selected_index() == 1);

    // Down skips consecutive middle SectionHeaders.
    ui.nav_down();
    CHECK(ui.selected_index() == 4);
    ui.nav_down();
    CHECK(ui.selected_index() == 5);

    // Down wraps past trailing + leading SectionHeaders back to index 1.
    ui.nav_down();
    CHECK(ui.selected_index() == 1);

    // Up wraps backwards past leading + trailing SectionHeaders to index 5.
    ui.nav_up();
    CHECK(ui.selected_index() == 5);
    ui.nav_up();
    CHECK(ui.selected_index() == 4);

    // Up skips consecutive middle SectionHeaders backwards.
    ui.nav_up();
    CHECK(ui.selected_index() == 1);

    // Empty page safety.
    ui.set_page_builder([](const std::string& id) {
        vise_menu::MenuPage empty{};
        empty.id = id;
        return empty;
    });
    CHECK(ui.selected_index() == 0);
    ui.nav_up();
    ui.nav_down();
    ui.nav_left();
    ui.nav_right();
    ui.nav_select();
    CHECK(ui.selected_index() == 0);

    // Headers-only page safety (no selectable rows).
    ui.set_page_builder([](const std::string& id) {
        vise_menu::MenuPage hdrs{};
        hdrs.id = id;
        hdrs.rows.push_back(make_header("Only A"));
        hdrs.rows.push_back(make_header("Only B"));
        return hdrs;
    });
    CHECK(ui.selected_index() == 0);
    ui.nav_down();
    ui.nav_up();
    ui.nav_left();
    ui.nav_right();
    ui.nav_select();
    CHECK(ui.selected_index() == 0);
}

void test_submenu_push_pop_and_memory() {
    int vehicle_activate_count = 0;

    vise_menu::MenuUi ui{};
    ui.set_open(true);
    ui.set_page_builder([&](const std::string& id) {
        vise_menu::MenuPage page{};
        page.id = id;
        if (id == "main") {
            page.subtitle = "Main Menu";
            page.rows.push_back(make_action("Self Action"));
            page.rows.push_back(make_submenu("Empty Target", ""));
            page.rows.push_back(make_submenu("Vehicle Menu", "vehicle", [&] { ++vehicle_activate_count; }));
            page.rows.push_back(make_action("Misc"));
        } else if (id == "vehicle") {
            page.subtitle = "Vehicle Menu";
            page.rows.push_back(make_header("Vehicle Header")); // 0
            page.rows.push_back(make_action("Repair"));          // 1
            page.rows.push_back(make_action("Boost"));           // 2
            page.rows.push_back(make_submenu("Spawner", "spawner")); // 3
        } else if (id == "spawner") {
            page.subtitle = "Vehicle Spawner";
            page.rows.push_back(make_action("Banshee"));         // 0
            page.rows.push_back(make_action("Cheetah2"));        // 1
            page.rows.push_back(make_action("Hydra"));           // 2
        }
        return page;
    });

    CHECK(ui.current_menu_id() == "main");
    CHECK(ui.selected_index() == 0);

    // Empty target submenu should not push onto stack or change menu id.
    ui.nav_down();
    CHECK(ui.selected_index() == 1);
    ui.nav_select();
    CHECK(ui.current_menu_id() == "main");
    CHECK(ui.is_open());

    // Enter "vehicle" from index 2.
    ui.nav_down();
    CHECK(ui.selected_index() == 2);
    ui.nav_select();
    CHECK(vehicle_activate_count == 1);
    CHECK(ui.current_menu_id() == "vehicle");
    CHECK(ui.selected_index() == 1); // Skips leading header at 0.

    // Move to "Spawner" (index 3) and enter "spawner".
    ui.nav_down();
    ui.nav_down();
    CHECK(ui.selected_index() == 3);
    ui.nav_select();
    CHECK(ui.current_menu_id() == "spawner");
    CHECK(ui.selected_index() == 0);

    // Move to "Hydra" (index 2) inside "spawner".
    ui.nav_down();
    ui.nav_down();
    CHECK(ui.selected_index() == 2);

    // Pop back to "vehicle" -> restores index 3.
    ui.nav_back();
    CHECK(ui.is_open());
    CHECK(ui.current_menu_id() == "vehicle");
    CHECK(ui.selected_index() == 3);

    // Pop back to "main" -> restores index 2.
    ui.nav_back();
    CHECK(ui.is_open());
    CHECK(ui.current_menu_id() == "main");
    CHECK(ui.selected_index() == 2);

    // Re-entering "vehicle" restores last_selected_["vehicle"] == 3.
    ui.nav_select();
    CHECK(vehicle_activate_count == 2);
    CHECK(ui.current_menu_id() == "vehicle");
    CHECK(ui.selected_index() == 3);

    // Re-entering "spawner" restores last_selected_["spawner"] == 2.
    ui.nav_select();
    CHECK(ui.current_menu_id() == "spawner");
    CHECK(ui.selected_index() == 2);

    // Pop twice back to root, then one more nav_back() closes the menu.
    ui.nav_back();
    CHECK(ui.current_menu_id() == "vehicle");
    ui.nav_back();
    CHECK(ui.current_menu_id() == "main");
    CHECK(ui.is_open());
    ui.nav_back();
    CHECK(!ui.is_open());
}

// A float slider keeps its value inside the registered range: tiny ranges are not
// snapped to zero, and a huge step does not overflow past the maximum.
void test_float_slider_range_edges() {
    float tiny = 5e-7f;
    float huge = 3e38f;
    float noisy = -0.1f;
    vise_menu::MenuUi ui{};
    ui.set_open(true);
    ui.set_page_builder([&](const std::string& id) {
        vise_menu::MenuPage page{};
        page.id = id;
        const auto row = [&](const char* label, float& value, float lo, float hi, float step) {
            vise_menu::MenuRow r{};
            r.kind = vise_menu::RowKind::FloatSlider;
            r.label = label;
            r.float_val = value;
            r.float_min = lo;
            r.float_max = hi;
            r.float_step = step;
            r.on_float = [&value](float v) { value = v; };
            page.rows.push_back(std::move(r));
        };
        row("Tiny", tiny, 5e-7f, 9e-7f, 1e-7f);
        row("Huge", huge, 0.0f, 3e38f, 1e38f);
        row("Noisy", noisy, -0.2f, 0.2f, 0.1f);
        return page;
    });

    ui.nav_right();
    CHECK(tiny >= 5e-7f && tiny <= 9e-7f);
    CHECK(tiny != 0.0f);
    ui.nav_down();
    ui.nav_right();
    CHECK(huge == 3e38f);
    ui.nav_down();
    ui.nav_right(); // -0.1f + 0.1f is float noise around zero, still snapped.
    CHECK(noisy == 0.0f);
}

void test_horizontal_controls_and_callbacks() {
    bool toggle_val = false;
    int toggle_calls = 0;

    int int_val = 10;
    int int_calls = 0;

    int int2_val = 5;
    int int2_calls = 0;
    int int2_activate_calls = 0;

    float float_val = -0.1f;
    int float_calls = 0;

    int choice_idx = 0;
    int choice_calls = 0;

    int choice2_idx = 0;
    int choice2_calls = 0;
    int choice2_activate_calls = 0;

    int empty_choice_calls = 0;
    int action_calls = 0;

    vise_menu::MenuUi ui{};
    ui.set_open(true);
    ui.set_page_builder([&](const std::string& id) {
        vise_menu::MenuPage page{};
        page.id = id;
        page.subtitle = "Controls";

        // 0: Toggle
        {
            vise_menu::MenuRow r{};
            r.kind = vise_menu::RowKind::Toggle;
            r.label = "God Mode";
            r.bool_val = toggle_val;
            r.on_toggle = [&](bool v) {
                toggle_val = v;
                ++toggle_calls;
            };
            page.rows.push_back(std::move(r));
        }
        // 1: IntSlider (standard)
        {
            vise_menu::MenuRow r{};
            r.kind = vise_menu::RowKind::IntSlider;
            r.label = "Boost";
            r.int_val = int_val;
            r.int_min = 0;
            r.int_max = 20;
            r.int_step = 5;
            r.on_int = [&](int v) {
                int_val = v;
                ++int_calls;
            };
            page.rows.push_back(std::move(r));
        }
        // 2: IntSlider (reversed bounds, step <= 0 defaults to 1, custom on_activate)
        {
            vise_menu::MenuRow r{};
            r.kind = vise_menu::RowKind::IntSlider;
            r.label = "Reversed Int";
            r.int_val = int2_val;
            r.int_min = 10;
            r.int_max = 0;
            r.int_step = 0;
            r.on_int = [&](int v) {
                int2_val = v;
                ++int2_calls;
            };
            r.on_activate = [&] { ++int2_activate_calls; };
            page.rows.push_back(std::move(r));
        }
        // 3: FloatSlider (with near-zero snap)
        {
            vise_menu::MenuRow r{};
            r.kind = vise_menu::RowKind::FloatSlider;
            r.label = "Gravity Offset";
            r.float_val = float_val;
            r.float_min = -0.2f;
            r.float_max = 0.2f;
            r.float_step = 0.1f;
            r.on_float = [&](float v) {
                float_val = v;
                ++float_calls;
            };
            page.rows.push_back(std::move(r));
        }
        // 4: Choice (wraparound, no on_activate -> nav_select steps right)
        {
            vise_menu::MenuRow r{};
            r.kind = vise_menu::RowKind::Choice;
            r.label = "Theme";
            r.choices = {"Alpha", "Beta", "Gamma"};
            r.choice_index = choice_idx;
            r.on_choice = [&](int v) {
                choice_idx = v;
                ++choice_calls;
            };
            page.rows.push_back(std::move(r));
        }
        // 5: Choice (with on_activate -> nav_select invokes on_activate without stepping)
        {
            vise_menu::MenuRow r{};
            r.kind = vise_menu::RowKind::Choice;
            r.label = "Weather";
            r.choices = {"Clear", "Rain"};
            r.choice_index = choice2_idx;
            r.on_choice = [&](int v) {
                choice2_idx = v;
                ++choice2_calls;
            };
            r.on_activate = [&] { ++choice2_activate_calls; };
            page.rows.push_back(std::move(r));
        }
        // 6: Choice (empty choices list)
        {
            vise_menu::MenuRow r{};
            r.kind = vise_menu::RowKind::Choice;
            r.label = "Empty Choice";
            r.on_choice = [&](int) { ++empty_choice_calls; };
            page.rows.push_back(std::move(r));
        }
        // 7: Action
        page.rows.push_back(make_action("Run Action", [&] { ++action_calls; }));
        return page;
    });

    // Row 0: Toggle
    CHECK(ui.selected_index() == 0);
    ui.nav_right();
    CHECK(toggle_val == true);
    CHECK(toggle_calls == 1);
    ui.nav_left();
    CHECK(toggle_val == false);
    CHECK(toggle_calls == 2);
    ui.nav_select();
    CHECK(toggle_val == true);
    CHECK(toggle_calls == 3);

    // Row 1: IntSlider
    ui.nav_down();
    CHECK(ui.selected_index() == 1);
    ui.nav_right();
    CHECK(int_val == 15);
    ui.nav_right();
    CHECK(int_val == 20);
    ui.nav_right(); // Clamped at max.
    CHECK(int_val == 20);
    ui.nav_left();
    CHECK(int_val == 15);
    ui.nav_left();
    ui.nav_left();
    ui.nav_left();
    CHECK(int_val == 0);
    ui.nav_left(); // Clamped at min.
    CHECK(int_val == 0);
    const int calls_before_select = int_calls;
    ui.nav_select(); // Without on_activate, re-applies current value via on_int.
    CHECK(int_calls == calls_before_select + 1);
    CHECK(int_val == 0);

    // Row 2: IntSlider (reversed bounds, step <= 0 -> 1, custom on_activate)
    ui.nav_down();
    CHECK(ui.selected_index() == 2);
    ui.nav_right();
    CHECK(int2_val == 6);
    CHECK(int2_calls == 1);
    ui.nav_select();
    CHECK(int2_activate_calls == 1);
    CHECK(int2_calls == 1); // on_activate took precedence over on_int.

    // Row 3: FloatSlider
    ui.nav_down();
    CHECK(ui.selected_index() == 3);
    ui.nav_right(); // -0.1f + 0.1f -> snapped to exact 0.0f
    CHECK(float_val == 0.0f);
    ui.nav_right();
    CHECK(approx_eq(float_val, 0.1f));
    ui.nav_right();
    CHECK(approx_eq(float_val, 0.2f));
    ui.nav_right(); // Clamped at 0.2f.
    CHECK(approx_eq(float_val, 0.2f));
    for (int i = 0; i < 6; ++i) {
        ui.nav_left();
    }
    CHECK(approx_eq(float_val, -0.2f)); // Clamped at -0.2f.
    const int float_calls_before = float_calls;
    ui.nav_select();
    CHECK(float_calls == float_calls_before + 1);

    // Row 4: Choice wraparound + nav_select stepping
    ui.nav_down();
    CHECK(ui.selected_index() == 4);
    ui.nav_left(); // Wrap 0 -> 2.
    CHECK(choice_idx == 2);
    ui.nav_right(); // Wrap 2 -> 0.
    CHECK(choice_idx == 0);
    ui.nav_right(); // 0 -> 1.
    CHECK(choice_idx == 1);
    ui.nav_select(); // No on_activate -> advances 1 -> 2.
    CHECK(choice_idx == 2);
    CHECK(choice_calls == 4);

    // Row 5: Choice with on_activate
    ui.nav_down();
    CHECK(ui.selected_index() == 5);
    ui.nav_select();
    CHECK(choice2_activate_calls == 1);
    CHECK(choice2_calls == 0);
    CHECK(choice2_idx == 0);
    ui.nav_right();
    CHECK(choice2_idx == 1);
    CHECK(choice2_calls == 1);

    // Row 6: Choice with empty options
    ui.nav_down();
    CHECK(ui.selected_index() == 6);
    ui.nav_left();
    ui.nav_right();
    ui.nav_select();
    CHECK(empty_choice_calls == 0);

    // Row 7: Action ignores left/right, fires on select
    ui.nav_down();
    CHECK(ui.selected_index() == 7);
    ui.nav_left();
    ui.nav_right();
    CHECK(action_calls == 0);
    ui.nav_select();
    CHECK(action_calls == 1);
}

void test_reset_to_root() {
    vise_menu::MenuUi ui{};
    ui.set_open(true);
    ui.set_page_builder([](const std::string& id) {
        vise_menu::MenuPage page{};
        page.id = id;
        if (id == "main") {
            page.rows.push_back(make_header("Root Header"));
            page.rows.push_back(make_submenu("Sub One", "sub1"));
            page.rows.push_back(make_action("Root Tail"));
        } else if (id == "sub1") {
            page.rows.push_back(make_action("S1 Item"));
            page.rows.push_back(make_submenu("Sub Two", "sub2"));
        } else {
            page.rows.push_back(make_action("S2 A"));
            page.rows.push_back(make_action("S2 B"));
        }
        return page;
    });

    CHECK(ui.current_menu_id() == "main");
    CHECK(ui.selected_index() == 1);
    ui.nav_select();
    CHECK(ui.current_menu_id() == "sub1");
    ui.nav_down();
    ui.nav_select();
    CHECK(ui.current_menu_id() == "sub2");
    ui.nav_down();
    CHECK(ui.selected_index() == 1);

    ui.reset_to_root();
    CHECK(ui.current_menu_id() == "main");
    CHECK(ui.selected_index() == 1); // Skips Root Header at 0.
    CHECK(ui.is_open());

    // Stack was cleared, so nav_back() closes the menu immediately.
    ui.nav_back();
    CHECK(!ui.is_open());
}

void test_toast_expiry_and_headless_render() {
    IMGUI_CHECKVERSION();
    ImGuiContext* ctx = ImGui::CreateContext();
    ImGui::SetCurrentContext(ctx);
    ImGuiIO& io = ImGui::GetIO();
    io.IniFilename = nullptr;
    io.DisplaySize = ImVec2(1280.0f, 720.0f);
    io.DeltaTime = 1.0f / 60.0f;

    ImFont* font = io.Fonts->AddFontDefault();
    unsigned char* tex_pixels = nullptr;
    int tex_w = 0;
    int tex_h = 0;
    io.Fonts->GetTexDataAsRGBA32(&tex_pixels, &tex_w, &tex_h);

    auto render_and_count_vtx = [&](vise_menu::MenuUi& ui, const vise_menu::HudState& hud, float dt) -> int {
        io.DisplaySize = ImVec2(1280.0f, 720.0f);
        io.DeltaTime = dt > 0.0f ? dt : (1.0f / 60.0f);
        ImGui::NewFrame();
        ImDrawList* dl = ImGui::GetBackgroundDrawList();
        const int before = dl->VtxBuffer.Size;
        ui.render(dl, 1280.0f, 720.0f, font, font, font, hud, dt);
        const int after = dl->VtxBuffer.Size;
        ImGui::EndFrame();
        return after - before;
    };

    vise_menu::MenuUi ui{};
    vise_menu::HudState hud{};

    // Guard rails: null draw list or tiny screen dimensions must be safe no-ops.
    ui.render(nullptr, 1280.0f, 720.0f, font, font, font, hud, 0.016f);
    ImGui::NewFrame();
    ui.render(ImGui::GetBackgroundDrawList(), 8.0f, 8.0f, font, font, font, hud, 0.016f);
    ImGui::EndFrame();

    // Menu closed, speedometer off, no toast -> 0 vertices.
    CHECK(render_and_count_vtx(ui, hud, 0.05f) == 0);

    // Push a 0.35s toast and advance in 0.10s frames:
    // Remaining after each frame: 0.25 -> 0.15 -> 0.05 -> 0.00 (expired).
    ui.push_toast("Toast Expiry Test", 0.35);
    CHECK(render_and_count_vtx(ui, hud, 0.10f) > 0);
    CHECK(render_and_count_vtx(ui, hud, 0.10f) > 0);
    CHECK(render_and_count_vtx(ui, hud, 0.10f) > 0);
    CHECK(render_and_count_vtx(ui, hud, 0.10f) == 0);
    CHECK(render_and_count_vtx(ui, hud, 0.10f) == 0);

    // dt_sec is clamped to 0.1s per render call and minimum duration is 0.25s:
    // A single huge dt (5.0s) must subtract at most 0.1s -> remaining 0.15s > 0.
    ui.push_toast("Clamped Delta", 0.05); // Clamped up to 0.25s.
    CHECK(render_and_count_vtx(ui, hud, 5.0f) > 0);  // 0.15s left
    CHECK(render_and_count_vtx(ui, hud, 5.0f) > 0);  // 0.05s left
    CHECK(render_and_count_vtx(ui, hud, 5.0f) == 0); // 0.00s -> expired

    // Pushing an empty toast clears an active toast immediately.
    ui.push_toast("Clear Me", 3.0);
    CHECK(render_and_count_vtx(ui, hud, 0.05f) > 0);
    ui.push_toast("");
    CHECK(render_and_count_vtx(ui, hud, 0.05f) == 0);

    // Full open menu + scrolling (> 12 rows) + speedometer across all 5 themes.
    ui.set_page_builder([](const std::string& id) {
        vise_menu::MenuPage page{};
        page.id = id;
        page.subtitle = "Theme Stress";
        page.rows.push_back(make_header("Section 1"));
        page.rows.push_back(make_submenu("Submenu", "sub"));
        {
            vise_menu::MenuRow r{};
            r.kind = vise_menu::RowKind::Toggle;
            r.label = "Toggle On";
            r.bool_val = true;
            r.description = "Enabled toggle row";
            page.rows.push_back(std::move(r));
        }
        {
            vise_menu::MenuRow r{};
            r.kind = vise_menu::RowKind::IntSlider;
            r.label = "Int Slider";
            r.int_val = 42;
            r.int_min = 0;
            r.int_max = 100;
            page.rows.push_back(std::move(r));
        }
        {
            vise_menu::MenuRow r{};
            r.kind = vise_menu::RowKind::FloatSlider;
            r.label = "Float Slider";
            r.float_val = 1.5f;
            r.float_fmt = "%.1fx";
            page.rows.push_back(std::move(r));
        }
        {
            vise_menu::MenuRow r{};
            r.kind = vise_menu::RowKind::Choice;
            r.label = "Choice";
            r.choices = {"A", "B", "C"};
            r.choice_index = 1;
            page.rows.push_back(std::move(r));
        }
        page.rows.push_back(make_header("Section 2"));
        for (int i = 0; i < 10; ++i) {
            vise_menu::MenuRow r = make_action("Extra Row " + std::to_string(i));
            r.right_text = "F" + std::to_string(i + 1);
            page.rows.push_back(std::move(r));
        }
        return page;
    });

    ui.set_open(true);
    hud.show_speedometer = true;
    hud.in_vehicle = true;
    hud.speed_kmh = 215.0f;
    ui.push_toast("Theme Render Check", 2.0);

    for (int t = 0; t < static_cast<int>(vise_menu::ThemeId::Count); ++t) {
        vise_menu::MenuSettings s = ui.settings();
        s.theme = t;
        ui.set_settings(s);
        ui.nav_down();
        CHECK(render_and_count_vtx(ui, hud, 1.0f / 60.0f) > 100);
    }

    // Exercise scroll window moving past kMaxVisibleRows (12) and back up onto Section 2.
    for (int i = 0; i < 14; ++i) {
        ui.nav_down();
    }
    CHECK(render_and_count_vtx(ui, hud, 1.0f / 60.0f) > 100);
    for (int i = 0; i < 10; ++i) {
        ui.nav_up();
    }
    CHECK(render_and_count_vtx(ui, hud, 1.0f / 60.0f) > 100);

    ImGui::DestroyContext(ctx);
}

void test_breadcrumb_scrollbar_and_feedback_events() {
    std::vector<vise_menu::MenuSoundEvent> events;
    bool starred = false;
    bool toggle_val = false;
    int slider_val = 5;

    vise_menu::MenuUi ui{};
    ui.set_feedback_callback([&](vise_menu::MenuSoundEvent ev) {
        events.push_back(ev);
    });

    ui.set_page_builder([&](const std::string& id) {
        vise_menu::MenuPage page{};
        page.id = id;
        if (id == "main") {
            page.subtitle = "MAIN MENU";
            page.rows.push_back(make_submenu("Vehicle Menu", "vehicle"));
            page.rows.push_back(make_action("Tail"));
        } else if (id == "vehicle") {
            page.subtitle = "VEHICLE MENU";
            page.rows.push_back(make_submenu("Vehicle Spawner", "veh_spawner"));
            {
                vise_menu::MenuRow r{};
                r.kind = vise_menu::RowKind::Toggle;
                r.label = "Vehicle God";
                r.bool_val = toggle_val;
                r.on_toggle = [&](bool v) { toggle_val = v; };
                page.rows.push_back(std::move(r));
            }
            {
                vise_menu::MenuRow r{};
                r.kind = vise_menu::RowKind::IntSlider;
                r.label = "Boost";
                r.int_val = slider_val;
                r.int_min = 0;
                r.int_max = 10;
                r.int_step = 1;
                r.on_int = [&](int v) { slider_val = v; };
                page.rows.push_back(std::move(r));
            }
        } else if (id == "veh_spawner") {
            page.subtitle = "VEHICLE SPAWNER (110)";
            page.rows.push_back(make_submenu("Super", "veh_cat_super"));
        } else {
            page.subtitle = "SUPER";
            vise_menu::MenuRow car = make_action("Pegassi Tempesta");
            car.starred = starred;
            car.on_secondary = [&] { starred = !starred; };
            page.rows.push_back(std::move(car));
        }
        return page;
    });

    CHECK(ui.breadcrumb_text() == "MAIN MENU");
    ui.set_open(true);
    CHECK(!events.empty() && events.back() == vise_menu::MenuSoundEvent::Open);

    // Enter vehicle -> spawner -> super and verify breadcrumbs
    ui.nav_select();
    CHECK(ui.breadcrumb_text() == "MAIN > VEHICLE");
    CHECK(events.back() == vise_menu::MenuSoundEvent::Select);

    // Test toggle & slider feedback
    ui.nav_down();
    CHECK(events.back() == vise_menu::MenuSoundEvent::Navigate);
    ui.nav_select();
    CHECK(toggle_val == true);
    CHECK(events.back() == vise_menu::MenuSoundEvent::ToggleOn);
    ui.nav_select();
    CHECK(toggle_val == false);
    CHECK(events.back() == vise_menu::MenuSoundEvent::ToggleOff);

    ui.nav_down();
    ui.nav_right();
    CHECK(slider_val == 6);
    CHECK(events.back() == vise_menu::MenuSoundEvent::SliderStep);

    // Move back to Vehicle Spawner -> enter -> enter Super
    ui.nav_up();
    ui.nav_up();
    ui.nav_select();
    CHECK(ui.breadcrumb_text() == "MAIN > VEHICLE > VEHICLE SPAWNER");
    ui.nav_select();
    CHECK(ui.breadcrumb_text() == "MAIN > VEHICLE > VEHICLE SPAWNER > SUPER");

    // Star via nav_secondary (Gamepad X / F7) and unstar via nav_right (Action secondary)
    ui.nav_secondary();
    CHECK(starred == true);
    CHECK(events.back() == vise_menu::MenuSoundEvent::Favorite);
    ui.nav_right();
    CHECK(starred == false);
    CHECK(events.back() == vise_menu::MenuSoundEvent::Favorite);

    // Back unwinds breadcrumbs cleanly
    ui.nav_back();
    CHECK(ui.breadcrumb_text() == "MAIN > VEHICLE > VEHICLE SPAWNER");
    CHECK(events.back() == vise_menu::MenuSoundEvent::Back);

    // Suppressing sound_haptics stops further feedback events
    const size_t count_before = events.size();
    auto cfg = ui.settings();
    cfg.sound_haptics = false;
    ui.set_settings(cfg);
    ui.nav_back();
    ui.nav_back();
    ui.nav_back();
    CHECK(!ui.is_open());
    CHECK(events.size() == count_before);
}

void test_telemetry_hud_and_themes() {
    IMGUI_CHECKVERSION();
    ImGuiContext* ctx = ImGui::CreateContext();
    ImGui::SetCurrentContext(ctx);
    ImGuiIO& io = ImGui::GetIO();
    io.IniFilename = nullptr;
    io.DisplaySize = ImVec2(1280.0f, 720.0f);
    io.DeltaTime = 1.0f / 60.0f;

    ImFont* font = io.Fonts->AddFontDefault();
    unsigned char* tex_pixels = nullptr;
    int tex_w = 0;
    int tex_h = 0;
    io.Fonts->GetTexDataAsRGBA32(&tex_pixels, &tex_w, &tex_h);

    auto render_vtx = [&](vise_menu::MenuUi& ui, const vise_menu::HudState& hud, float dt) -> int {
        ImGui::NewFrame();
        ImDrawList* dl = ImGui::GetBackgroundDrawList();
        const int before = dl->VtxBuffer.Size;
        ui.render(dl, 1280.0f, 720.0f, font, font, font, hud, dt);
        const int after = dl->VtxBuffer.Size;
        ImGui::EndFrame();
        return after - before;
    };

    vise_menu::MenuUi ui{};
    vise_menu::HudState hud{};
    hud.player_x = -2275.58f;
    hud.player_y = -5708.98f;
    hud.player_z = 4.33f;
    hud.clock_hour = 19;
    hud.clock_min = 30;
    hud.wanted_level = 3;
    hud.noclip_active = true;
    hud.natives_ready = true;

    // Default show_telemetry_hud is false -> 0 vertices when menu closed.
    CHECK(!ui.settings().show_telemetry_hud);
    CHECK(render_vtx(ui, hud, 1.0f / 60.0f) == 0);
    CHECK(ui.current_fps() > 55.0f && ui.current_fps() < 65.0f);

    // Enable Telemetry HUD -> draws across all 5 themes and all 0..6 wanted star levels.
    for (int t = 0; t < static_cast<int>(vise_menu::ThemeId::Count); ++t) {
        auto s = ui.settings();
        s.theme = t;
        s.show_telemetry_hud = true;
        ui.set_settings(s);
        hud.wanted_level = t;
        hud.noclip_active = (t % 2 == 0);
        CHECK(render_vtx(ui, hud, 1.0f / 60.0f) > 80);
    }

    // Verify 6-star HUD rendering (levels 0..6, including 6th star) across full width.
    {
        auto s = ui.settings();
        s.show_telemetry_hud = true;
        ui.set_settings(s);
        for (int stars = 0; stars <= 6; ++stars) {
            hud.wanted_level = stars;
            CHECK(render_vtx(ui, hud, 1.0f / 60.0f) > 80);
        }
        // Verify 6-star HUD renders 6 gold stars (exact gold RGB IM_COL32(255, 206, 68, 255))
        // with 10 triangles (30 vertices) per star -> 180 gold vertices at 6 stars vs 150 at 5 stars.
        auto count_gold_star_vtx = [&](int stars) -> int {
            hud.wanted_level = stars;
            ImGui::NewFrame();
            ImDrawList* dl = ImGui::GetBackgroundDrawList();
            const int before = dl->VtxBuffer.Size;
            ui.render(dl, 1280.0f, 720.0f, font, font, font, hud, 1.0f / 60.0f);
            int gold = 0;
            const ImU32 gold_col = IM_COL32(255, 206, 68, 255);
            for (int i = before; i < dl->VtxBuffer.Size; ++i) {
                if (dl->VtxBuffer[i].col == gold_col) {
                    ++gold;
                }
            }
            ImGui::EndFrame();
            return gold;
        };
        const int gold_0 = count_gold_star_vtx(0);
        const int gold_5 = count_gold_star_vtx(5);
        const int gold_6 = count_gold_star_vtx(6);
        const int gold_99 = count_gold_star_vtx(99);
        CHECK(gold_0 == 0);
        CHECK(gold_5 == 5 * 30);
        CHECK(gold_6 == 6 * 30);
        CHECK(gold_99 == 6 * 30); // Clamped to 6 stars (WANTED_LEVEL6)
    }

    // Explicit hud.fps overrides dt-derived FPS, and NaN/Inf coords remain safe.
    hud.fps = 120.0f;
    hud.player_x = std::numeric_limits<float>::quiet_NaN();
    hud.player_y = std::numeric_limits<float>::infinity();
    hud.wanted_level = 99;
    hud.clock_hour = -5;
    const int vtx_without_protag = render_vtx(ui, hud, 1.0f / 60.0f);
    CHECK(vtx_without_protag > 80);
    CHECK(approx_eq(ui.current_fps(), 120.0f));

    // Stalled game session must report 0 FPS instead of fabricating overlay ~57 FPS from dt_sec.
    hud.natives_ready = true;
    hud.fps = 0.0f;
    hud.script_tick_status = vise_menu::ScriptTickStatus::Stalled;
    (void)render_vtx(ui, hud, 1.0f / 57.0f);
    CHECK(approx_eq(ui.current_fps(), 0.0f));
    hud.script_tick_status = vise_menu::ScriptTickStatus::Live;

    // Live tick_hz overrides overlay dt_sec when frame counter has not sampled yet.
    hud.tick_hz = 34.0f;
    (void)render_vtx(ui, hud, 1.0f / 57.0f);
    CHECK(approx_eq(ui.current_fps(), 34.0f));
    hud.tick_hz = 0.0f;

    // GameFpsWindow tracks real game render FPS across 38 FPS, 3 FPS stalls, and duplicate ticks.
    {
        vise_menu::GameFpsWindow win{};
        double t = 10.0;
        for (std::uint32_t f = 100u; f <= 138u; ++f) {
            win.record(f, t);
            win.record(f, t + 0.004); // duplicate frame on same render frame ignored
            t += (1.0 / 38.0);
        }
        CHECK(win.current_fps > 36.0 && win.current_fps < 40.0);

        // Sudden drop to ~3 FPS (333 ms per frame) converges cleanly below 5 FPS.
        for (std::uint32_t f = 139u; f <= 143u; ++f) {
            t += (1.0 / 3.0);
            win.record(f, t);
        }
        CHECK(win.current_fps > 2.5 && win.current_fps < 3.6);
    }
    hud.natives_ready = false;
    hud.fps = 120.0f;

    // Telemetry HUD Protagonist Badge (Jason / Lucia) renders cleanly and adds badge geometry.
    hud.protagonist_name = "Jason";
    const int vtx_jason = render_vtx(ui, hud, 1.0f / 60.0f);
    CHECK(vtx_jason > vtx_without_protag);
    hud.protagonist_name = "Lucia";
    const int vtx_lucia = render_vtx(ui, hud, 1.0f / 60.0f);
    CHECK(vtx_lucia > vtx_without_protag);

    // Menu open + docked on top-right still renders both cleanly without crash.
    auto s = ui.settings();
    s.pos_x = 0.72f;
    s.pos_y = 0.02f;
    s.show_telemetry_hud = true;
    ui.set_settings(s);
    ui.set_page_builder([](const std::string& id) {
        vise_menu::MenuPage p{};
        p.id = id;
        p.subtitle = "LONG SUBMENU BREADCRUMB TITLE";
        for (int i = 0; i < 18; ++i) {
            auto r = make_action("Starred Row " + std::to_string(i));
            r.starred = (i % 3 == 0);
            p.rows.push_back(std::move(r));
        }
        return p;
    });
    ui.set_open(true);
    CHECK(render_vtx(ui, hud, 1.0f / 60.0f) > 200);
    for (int i = 0; i < 15; ++i) {
        ui.nav_down();
        CHECK(render_vtx(ui, hud, 1.0f / 60.0f) > 200);
    }

    ImGui::DestroyContext(ctx);
}

void test_gamepad_navigation_and_combos() {
    using namespace vise_menu;
    GamepadNavPoller pad{};

    // Combo 0 (RB + D-Pad Left) opens menu without firing nav_left.
    auto a = pad.poll(kXInputRightShoulder | kXInputDpadLeft, false, true,
                      static_cast<int>(GamepadCombo::RbDpadLeft), 1000);
    CHECK(a.toggle);
    CHECK(!a.left);

    // Holding the combo on subsequent frames must not re-toggle or leak left.
    a = pad.poll(kXInputRightShoulder | kXInputDpadLeft, true, true,
                 static_cast<int>(GamepadCombo::RbDpadLeft), 1100);
    CHECK(!a.toggle && !a.left);

    // Releasing combo clears suppression.
    a = pad.poll(0u, true, true, static_cast<int>(GamepadCombo::RbDpadLeft), 1150);
    CHECK(!a.any());

    // D-Pad Down: initial press fires immediately, no repeat before 350ms, repeats every 75ms after.
    a = pad.poll(kXInputDpadDown, true, true, 0, 2000);
    CHECK(a.down);
    a = pad.poll(kXInputDpadDown, true, true, 0, 2300);
    CHECK(!a.down);
    a = pad.poll(kXInputDpadDown, true, true, 0, 2350);
    CHECK(a.down);
    a = pad.poll(kXInputDpadDown, true, true, 0, 2400);
    CHECK(!a.down);
    a = pad.poll(kXInputDpadDown, true, true, 0, 2425);
    CHECK(a.down);

    // A (Select), B (Back), X (Secondary/Favorite) fire once and do not repeat.
    a = pad.poll(kXInputA, true, true, 0, 3000);
    CHECK(a.select);
    a = pad.poll(kXInputA, true, true, 0, 3500);
    CHECK(!a.select);

    a = pad.poll(kXInputB, true, true, 0, 3600);
    CHECK(a.back);
    a = pad.poll(kXInputB, true, true, 0, 4100);
    CHECK(!a.back);

    a = pad.poll(kXInputX, true, true, 0, 4200);
    CHECK(a.secondary);
    a = pad.poll(kXInputX, true, true, 0, 4700);
    CHECK(!a.secondary);

    // Combo 1 (RB + A) toggles menu without leaking select.
    pad.reset_all();
    a = pad.poll(kXInputRightShoulder, true, true, static_cast<int>(GamepadCombo::RbA), 5000);
    CHECK(!a.any());
    a = pad.poll(kXInputRightShoulder | kXInputA, true, true, static_cast<int>(GamepadCombo::RbA), 5020);
    CHECK(a.toggle && !a.select);

    // Combo 2 (LB + D-Pad Left) toggles menu without leaking left.
    pad.reset_all();
    a = pad.poll(kXInputLeftShoulder | kXInputDpadLeft, true, true, static_cast<int>(GamepadCombo::LbDpadLeft), 6000);
    CHECK(a.toggle && !a.left);

    // Disabled gamepad ignores everything.
    pad.reset_all();
    a = pad.poll(kXInputRightShoulder | kXInputDpadLeft | kXInputA, true, false, 0, 7000);
    CHECK(!a.any());

    // Menu closed suppresses all nav buttons.
    pad.reset_all();
    a = pad.poll(kXInputDpadUp | kXInputA | kXInputB | kXInputX, false, true, 0, 8000);
    CHECK(!a.any());
}

void test_vehicle_favorites_search_and_presets() {
    using namespace vise_menu;

    VehicleFavoritesStore store{};
    CHECK(!store.is_favorite("tempesta"));
    CHECK(store.toggle_favorite("Tempesta") == true);
    CHECK(store.is_favorite("tempesta"));
    CHECK(store.is_favorite("TEMPESTA"));
    CHECK(store.favorites().size() == 1u);

    CHECK(store.toggle_favorite("banshee") == true);
    CHECK(store.favorites().size() == 2u);
    CHECK(store.toggle_favorite("tempesta") == false);
    CHECK(!store.is_favorite("tempesta"));
    CHECK(store.is_favorite("banshee"));

    // Custom presets + clamping
    VehiclePreset pr{};
    pr.name = "My Track Furia";
    pr.model = "FURIA";
    pr.display_name = "Piccia Furia";
    pr.god_mode = true;
    pr.bulletproof_tyres = true;
    pr.nitrous = true;
    pr.top_speed_mult = 99.0f; // clamped to 5.0f
    pr.lights_mode = 99;       // clamped to 3
    pr.clean = true;
    store.add_preset(pr);

    CHECK(store.presets().size() == 1u);
    CHECK(store.presets()[0].model == "furia");
    CHECK(approx_eq(store.presets()[0].top_speed_mult, 5.0f));
    CHECK(store.presets()[0].lights_mode == 3);

    // Round-trip persistence to temp favorites.json
    const auto temp_path = std::filesystem::temp_directory_path() / L"vise_menu_unit_favorites_test.json";
    std::error_code ec;
    std::filesystem::remove(temp_path, ec);

    CHECK(store.save_to_file(temp_path));

    VehicleFavoritesStore reloaded{};
    CHECK(reloaded.load_from_file(temp_path));
    CHECK(reloaded.favorites().size() == 1u);
    CHECK(reloaded.is_favorite("banshee"));
    CHECK(reloaded.presets().size() == 1u);
    CHECK(reloaded.presets()[0].name == "My Track Furia");
    CHECK(reloaded.presets()[0].model == "furia");
    CHECK(reloaded.presets()[0].god_mode == true);
    CHECK(reloaded.presets()[0].nitrous == true);
    CHECK(approx_eq(reloaded.presets()[0].top_speed_mult, 5.0f));
    CHECK(reloaded.presets()[0].lights_mode == 3);

    std::filesystem::remove(temp_path, ec);

    // Corrupt JSON does not crash or clobber existing state
    CHECK(!reloaded.parse_json("not valid json {{{"));
    CHECK(reloaded.is_favorite("banshee"));

    // Search & filter tests
    VehicleSearchFilter f{};
    CHECK(f.is_default());
    CHECK(vehicle_matches_filter("banshee", "Bravado Banshee", "veh_cat_sports", true, f));

    // Filter by Favorites Only
    f.domain_index = 1;
    CHECK(vehicle_matches_filter("banshee", "Bravado Banshee", "veh_cat_sports", true, f));
    CHECK(!vehicle_matches_filter("tempesta", "Pegassi Tempesta", "veh_cat_super", false, f));

    // Filter by Brand ("Bravado" = index 1) + Letter ('B' = index 2)
    f.reset();
    f.brand_index = 1; // Bravado
    f.letter_index = 2; // B
    CHECK(vehicle_matches_filter("banshee", "Bravado Banshee", "veh_cat_sports", false, f));
    CHECK(!vehicle_matches_filter("tempesta", "Pegassi Tempesta", "veh_cat_super", false, f));

    // Filter by Air domain (4)
    f.reset();
    f.domain_index = 4;
    CHECK(vehicle_matches_filter("hydra", "Mammoth Hydra", "veh_cat_planes", false, f));
    CHECK(vehicle_matches_filter("buzzard", "Bottcher Buzzard", "veh_cat_helicopters", false, f));
    CHECK(!vehicle_matches_filter("banshee", "Bravado Banshee", "veh_cat_sports", false, f));

    // Filter by 0-9 letter index (27) matches "'95 Grotti Cheetah" and "216cstreamer"
    f.reset();
    f.letter_index = 27;
    CHECK(vehicle_matches_filter("216cstreamer", "Streamer 216-C", "veh_cat_planes", false, f));
    CHECK(vehicle_matches_filter("cheetah2", "'95 Grotti Cheetah", "veh_cat_sports_classics", false, f));
    CHECK(!vehicle_matches_filter("banshee", "Bravado Banshee", "veh_cat_sports", false, f));
}

void test_verified_vehicle_catalog_329() {
    using namespace vise_menu;

    CHECK(kVehicleCatalog.size() == 329u);
    CHECK(kVehicleCategories.size() == 25u);

    std::unordered_map<std::string, size_t> expected_counts;
    std::unordered_map<std::string, size_t> actual_counts;
    size_t declared_total = 0u;
    for (const auto& cat : kVehicleCategories) {
        CHECK(cat.id != nullptr && cat.id[0] != '\0');
        CHECK(cat.label != nullptr && cat.label[0] != '\0');
        CHECK(cat.subtitle != nullptr && cat.subtitle[0] != '\0');
        CHECK(cat.description != nullptr && cat.description[0] != '\0');
        CHECK(cat.count > 0u);
        CHECK(expected_counts.emplace(cat.id, cat.count).second);
        declared_total += cat.count;
    }
    CHECK(declared_total == 329u);

    std::unordered_set<std::string> seen_models;
    std::unordered_set<uint64_t> seen_hashes;
    seen_models.reserve(kVehicleCatalog.size());
    seen_hashes.reserve(kVehicleCatalog.size());

    for (const auto& entry : kVehicleCatalog) {
        CHECK(entry.model != nullptr && entry.model[0] != '\0');
        CHECK(entry.display != nullptr && entry.display[0] != '\0');
        CHECK(entry.category != nullptr && entry.category[0] != '\0');

        const std::string model(entry.model);
        // Every model name must be strictly lowercase ASCII without whitespace.
        for (char c : model) {
            const auto uc = static_cast<unsigned char>(c);
            CHECK(uc >= 0x21u && uc <= 0x7Eu);
            CHECK(!(uc >= 'A' && uc <= 'Z'));
        }

        // Unique model names.
        CHECK(seen_models.insert(model).second);

        // Valid category ID present in kVehicleCategories.
        CHECK(find_vehicle_category(entry.category) != nullptr);
        ++actual_counts[entry.category];

        // Non-zero MurmurHash3_x64_128 low64 matching scarlett-1.0.2.1-assets.json.
        const uint64_t computed_hash = natives::model_hash64(model);
        CHECK(computed_hash != 0u);
        CHECK(computed_hash == entry.expected_mm3_lo64);
        CHECK(seen_hashes.insert(computed_hash).second);
    }

    CHECK(seen_models.size() == 329u);
    CHECK(seen_hashes.size() == 329u);

    for (const auto& cat : kVehicleCategories) {
        CHECK(actual_counts[cat.id] == cat.count);
    }

    // Spot-check lookup helpers & expanded domain/brand filter integration.
    const auto* tempesta = find_catalog_vehicle_by_model("TEMPESTA");
    CHECK(tempesta != nullptr && std::string_view(tempesta->model) == "tempesta");
    CHECK(find_catalog_vehicle_by_hash(natives::model_hash64("tempesta")) == tempesta);

    const auto* zion2 = find_catalog_vehicle_by_model("zion2");
    CHECK(zion2 != nullptr && std::string_view(zion2->category) == "veh_cat_coupes");

    VehicleSearchFilter street{};
    street.domain_index = 2; // Street & Sport
    CHECK(vehicle_matches_filter(zion2->model, zion2->display, zion2->category, false, street));

    VehicleSearchFilter offroad{};
    offroad.domain_index = 3; // Off-Road & SUV (includes Pickups & Vans)
    const auto* bison = find_catalog_vehicle_by_model("bison");
    CHECK(bison != nullptr);
    CHECK(vehicle_matches_filter(bison->model, bison->display, bison->category, false, offroad));

    VehicleSearchFilter heavy{};
    heavy.domain_index = 6; // Utility & Trains (includes Commercial, Industrial, Trailers, Trains)
    const auto* train = find_catalog_vehicle_by_model("train");
    CHECK(train != nullptr && std::string_view(train->category) == "veh_cat_trains");
    CHECK(vehicle_matches_filter(train->model, train->display, train->category, false, heavy));
}

void test_verified_leonida_landmarks() {
    using namespace vise_menu;

    CHECK(kTeleportPresets.size() == 27u);
    CHECK(is_within_leonida_bounds(-10156.0f, -8574.0f));
    CHECK(is_within_leonida_bounds(4712.0f, 10742.0f));
    CHECK(!is_within_leonida_bounds(-10157.0f, 0.0f));
    CHECK(!is_within_leonida_bounds(4713.0f, 0.0f));
    CHECK(!is_within_leonida_bounds(0.0f, -8575.0f));
    CHECK(!is_within_leonida_bounds(0.0f, 10743.0f));

    std::unordered_set<std::string> seen_names;
    bool has_vice_city = false;
    bool has_vice_keys = false;
    bool has_south_coast = false;
    bool has_port_gellhorn = false;
    bool has_mountains = false;
    bool has_sky = false;

    for (const auto& lm : kTeleportPresets) {
        CHECK(lm.name != nullptr && lm.name[0] != '\0');
        CHECK(lm.description != nullptr && lm.description[0] != '\0');
        CHECK(lm.tag != nullptr && lm.tag[0] != '\0');
        CHECK(lm.section != nullptr && lm.section[0] != '\0');
        CHECK(seen_names.insert(lm.name).second);

        CHECK(std::isfinite(lm.x) && std::isfinite(lm.y) && std::isfinite(lm.fallback_z) && std::isfinite(lm.heading));
        CHECK(is_within_leonida_bounds(lm.x, lm.y));

        const std::string_view sec(lm.section);
        if (sec == "vice_city")   has_vice_city = true;
        if (sec == "vice_keys")   has_vice_keys = true;
        if (sec == "south_coast") has_south_coast = true;
        if (sec == "north_nw" && approx_eq(lm.x, -6373.7f, 0.5f)) has_port_gellhorn = true;
        if (sec == "north_nw" && approx_eq(lm.x, -2868.0f, 0.5f)) has_mountains = true;
        if (sec == "sky") {
            has_sky = true;
            CHECK(!lm.need_ground);
            CHECK(lm.fallback_z >= 300.0f);
        }
    }

    CHECK(has_vice_city);
    CHECK(has_vice_keys);
    CHECK(has_south_coast);
    CHECK(has_port_gellhorn);
    CHECK(has_mountains);
    CHECK(has_sky);
}

void test_luau_script_manager() {
    using namespace vise_menu;
    namespace fs = std::filesystem;

    // 1. Filename validation & display name formatting.
    CHECK(is_valid_luau_filename("heartbeat.luau"));
    CHECK(is_valid_luau_filename("storm_director.luau"));
    CHECK(is_valid_luau_filename("My-Mod.v2.luau"));
    CHECK(is_valid_luau_filename("UPPER.LUAU"));

    CHECK(!is_valid_luau_filename(""));
    CHECK(!is_valid_luau_filename(".luau"));
    CHECK(!is_valid_luau_filename(".hidden.luau"));
    CHECK(!is_valid_luau_filename(".disabled"));
    CHECK(!is_valid_luau_filename("hello.lua"));
    CHECK(!is_valid_luau_filename("notes.txt"));
    CHECK(!is_valid_luau_filename("../escape.luau"));
    CHECK(!is_valid_luau_filename("..\\escape.luau"));
    CHECK(!is_valid_luau_filename("sub/mod.luau"));
    CHECK(!is_valid_luau_filename("lib\\helper.luau"));
    CHECK(!is_valid_luau_filename("a..b.luau"));
    CHECK(!is_valid_luau_filename("C:drive.luau"));
    CHECK(!is_valid_luau_filename("bad*name.luau"));
    CHECK(!is_valid_luau_filename("con.luau"));
    CHECK(!is_valid_luau_filename("NUL.luau"));
    CHECK(!is_valid_luau_filename("com1.extra.luau"));
    CHECK(!is_valid_luau_filename("lpt9.luau"));
    CHECK(!is_valid_luau_filename("trailspace.luau "));
    CHECK(!is_valid_luau_filename("bad\nchar.luau"));

    CHECK(format_luau_display_name("storm_director.luau") == "Storm Director");
    CHECK(format_luau_display_name("stunt-vehicle-plus.luau") == "Stunt Vehicle Plus");

    // Helper to create a unique temp root cleaned up via RAII.
    const auto stamp = std::chrono::steady_clock::now().time_since_epoch().count();
    const fs::path temp_root = fs::temp_directory_path() /
        (L"vise_menu_luau_mgr_test_" + std::to_wstring(stamp));
    struct ScopedTempCleanup {
        fs::path root;
        ~ScopedTempCleanup() {
            std::error_code ec;
            fs::remove_all(root, ec);
        }
    } cleanup{temp_root};

    auto write_text = [](const fs::path& p, const std::string& body) -> bool {
        std::error_code ec;
        if (p.has_parent_path()) {
            fs::create_directories(p.parent_path(), ec);
        }
        std::ofstream ofs(p, std::ios::binary | std::ios::trunc);
        if (!ofs) {
            return false;
        }
        ofs << body;
        return ofs.good();
    };

    // 2. Scripts path resolution: <asi_dir>/../scripts preferred, fallback to <exe_dir>/scripts.
    const fs::path runner_root = temp_root / L"runner";
    const fs::path runner_plugins = runner_root / L"plugins";
    const fs::path runner_scripts = runner_root / L"scripts";
    const fs::path game_dir = temp_root / L"game";
    const fs::path game_scripts = game_dir / L"scripts";
    std::error_code ec;
    fs::create_directories(runner_plugins, ec);
    fs::create_directories(game_scripts, ec);
    CHECK(!ec);

    // Before runner/scripts exists, fallback picks <exe_dir>/scripts.
    const fs::path resolved_fallback = resolve_scripts_dir_from_paths(
        runner_plugins / L"vise-menu.asi", game_dir / L"Scarlett.exe");
    CHECK(resolved_fallback == game_scripts);

    // Once runner/scripts exists, <asi_dir>/../scripts takes priority.
    fs::create_directories(runner_scripts, ec);
    CHECK(!ec);
    const fs::path resolved_runner = resolve_scripts_dir_from_paths(
        runner_plugins / L"vise-menu.asi", game_dir / L"Scarlett.exe");
    CHECK(resolved_runner == runner_scripts);

    // 3. Discovery: active + disabled sorted alphabetically, ignoring lib/, subdirs, non-.luau, dotfiles.
    const fs::path scripts_dir = temp_root / L"scripts_main";
    const fs::path disabled_dir = scripts_dir / L".disabled";
    const fs::path examples_dir = scripts_dir / L"examples";
    const fs::path lib_dir = scripts_dir / L"lib";
    const fs::path sub_dir = scripts_dir / L"nested";
    fs::create_directories(scripts_dir, ec);
    fs::create_directories(disabled_dir, ec);
    fs::create_directories(examples_dir, ec);
    fs::create_directories(lib_dir, ec);
    fs::create_directories(sub_dir, ec);
    CHECK(!ec);

    CHECK(write_text(scripts_dir / L"zeta.luau", "return 1\n"));
    CHECK(write_text(scripts_dir / L"alpha.luau", "return 2\n"));
    CHECK(write_text(scripts_dir / L"README.md", "ignore\n"));
    CHECK(write_text(scripts_dir / L"legacy.lua", "ignore\n"));
    CHECK(write_text(scripts_dir / L".hidden.luau", "ignore\n"));
    CHECK(write_text(lib_dir / L"shared.luau", "ignore lib\n"));
    CHECK(write_text(sub_dir / L"deep.luau", "ignore subdir\n"));
    CHECK(write_text(disabled_dir / L"beta.luau", "return 3\n"));
    // Duplicate of active alpha.luau in .disabled/ must not produce a duplicate row.
    CHECK(write_text(disabled_dir / L"alpha.luau", "return 99\n"));
    // Bundled examples (with non-.luau files ignored).
    CHECK(write_text(examples_dir / L"freecam.luau", "print('freecam')\n"));
    CHECK(write_text(examples_dir / L"chaos_guns.luau", "print('chaos')\n"));
    CHECK(write_text(examples_dir / L"hello.lua", "print('ignore')\n"));
    CHECK(write_text(examples_dir / L"README.md", "docs\n"));

    LuauScriptManager mgr(scripts_dir);
    auto snap = mgr.scan();
    CHECK(snap.scripts_dir_exists);
    CHECK(!snap.scripts_dir_rejected);
    CHECK(snap.active_count == 2u);
    CHECK(snap.disabled_count == 1u);
    CHECK(snap.scripts.size() == 3u);
    if (snap.scripts.size() == 3u) {
        CHECK(snap.scripts[0].filename == "alpha.luau" && snap.scripts[0].active);
        CHECK(snap.scripts[1].filename == "beta.luau" && !snap.scripts[1].active);
        CHECK(snap.scripts[2].filename == "zeta.luau" && snap.scripts[2].active);
    }
    CHECK(snap.examples.size() == 2u);
    if (snap.examples.size() == 2u) {
        CHECK(snap.examples[0].filename == "chaos_guns.luau" && !snap.examples[0].already_installed);
        CHECK(snap.examples[1].filename == "freecam.luau" && !snap.examples[1].already_installed);
    }

    // Conflict protection: disabling alpha.luau fails because .disabled/alpha.luau already exists.
    CHECK(!mgr.disable_script("alpha.luau").ok);
    CHECK(fs::exists(scripts_dir / L"alpha.luau", ec));
    // Remove stale duplicate so alpha.luau can be toggled cleanly.
    fs::remove(disabled_dir / L"alpha.luau", ec);

    // 4. Enable / disable moves.
    const auto dis_res = mgr.disable_script("zeta.luau");
    CHECK(dis_res.ok);
    CHECK(!fs::exists(scripts_dir / L"zeta.luau", ec));
    CHECK(fs::exists(disabled_dir / L"zeta.luau", ec));

    snap = mgr.scan();
    CHECK(snap.active_count == 1u);
    CHECK(snap.disabled_count == 2u);

    const auto en_res = mgr.enable_script("beta.luau");
    CHECK(en_res.ok);
    CHECK(fs::exists(scripts_dir / L"beta.luau", ec));
    CHECK(!fs::exists(disabled_dir / L"beta.luau", ec));

    // Toggle helper round-trip.
    CHECK(mgr.toggle_script("beta.luau", false).ok);
    CHECK(fs::exists(disabled_dir / L"beta.luau", ec));
    CHECK(mgr.toggle_script("beta.luau", true).ok);
    CHECK(fs::exists(scripts_dir / L"beta.luau", ec));

    // 5. Hot-reload timestamp touch (strictly advances last_write_time).
    const fs::path alpha_path = scripts_dir / L"alpha.luau";
    const auto t0 = fs::last_write_time(alpha_path, ec);
    CHECK(!ec);
    CHECK(mgr.reload_script("alpha.luau").ok);
    const auto t1 = fs::last_write_time(alpha_path, ec);
    CHECK(!ec);
    CHECK(t1 > t0);
    // Calling reload immediately again still strictly advances the timestamp.
    CHECK(mgr.reload_script("alpha.luau").ok);
    const auto t2 = fs::last_write_time(alpha_path, ec);
    CHECK(!ec);
    CHECK(t2 > t1);

    // Reloading a disabled or missing script fails cleanly.
    CHECK(!mgr.reload_script("zeta.luau").ok);
    CHECK(!mgr.reload_script("nonexistent.luau").ok);

    // Reload All Active touches both active scripts (alpha.luau + beta.luau) and leaves zeta.luau disabled.
    const auto b_before = fs::last_write_time(scripts_dir / L"beta.luau", ec);
    const auto z_before = fs::last_write_time(disabled_dir / L"zeta.luau", ec);
    CHECK(mgr.reload_all_active().ok);
    CHECK(fs::last_write_time(alpha_path, ec) > t2);
    CHECK(fs::last_write_time(scripts_dir / L"beta.luau", ec) > b_before);
    CHECK(fs::last_write_time(disabled_dir / L"zeta.luau", ec) == z_before);

    // 6. Example activation & duplicate/oversize guards.
    CHECK(mgr.install_example("freecam.luau").ok);
    CHECK(fs::exists(scripts_dir / L"freecam.luau", ec));
    CHECK(fs::exists(examples_dir / L"freecam.luau", ec)); // Original example preserved.

    snap = mgr.scan();
    CHECK(snap.active_count == 3u);
    bool found_installed_example = false;
    for (const auto& ex : snap.examples) {
        if (ex.filename == "freecam.luau") {
            found_installed_example = true;
            CHECK(ex.already_installed);
            CHECK(ex.active_installed);
        }
    }
    CHECK(found_installed_example);

    // Second install without overwrite refuses to clobber active copy.
    CHECK(!mgr.install_example("freecam.luau", false).ok);
    // Disabling freecam.luau and re-installing without overwrite refuses because disabled copy exists.
    CHECK(mgr.disable_script("freecam.luau").ok);
    CHECK(!mgr.install_example("freecam.luau", false).ok);

    // Oversized example (> 64 KB) is rejected.
    CHECK(write_text(examples_dir / L"huge.luau", std::string(kLuauMaxScriptBytes + 16u, ' ')));
    CHECK(!mgr.install_example("huge.luau").ok);
    CHECK(!fs::exists(scripts_dir / L"huge.luau", ec));

    // 7. Path-traversal & non-directory .disabled safety.
    CHECK(write_text(temp_root / L"outside.luau", "secret\n"));
    CHECK(!mgr.enable_script("../outside.luau").ok);
    CHECK(!mgr.disable_script("../outside.luau").ok);
    CHECK(!mgr.reload_script("../outside.luau").ok);
    CHECK(!mgr.install_example("../outside.luau").ok);
    CHECK(!mgr.disable_script("lib/shared.luau").ok);
    CHECK(!mgr.reload_script("nested\\deep.luau").ok);
    CHECK(fs::exists(temp_root / L"outside.luau", ec));

    // Regular file named ".disabled" must be rejected by disable_script.
    const fs::path bad_dis_root = temp_root / L"bad_disabled";
    CHECK(write_text(bad_dis_root / L"one.luau", "return 1\n"));
    CHECK(write_text(bad_dis_root / L".disabled", "not a directory\n"));
    LuauScriptManager bad_dis_mgr(bad_dis_root);
    CHECK(!bad_dis_mgr.disable_script("one.luau").ok);
    CHECK(fs::exists(bad_dis_root / L"one.luau", ec));

    // Active script cap (default 64/64 and vise.ini [luau] max_scripts override).
    const fs::path cap_dir = temp_root / L"cap_scripts";
    for (int i = 1; i <= static_cast<int>(kLuauActiveScriptLimit); ++i) {
        CHECK(write_text(cap_dir / (L"mod_" + std::to_wstring(i) + L".luau"), "return 0\n"));
    }
    CHECK(write_text(cap_dir / L".disabled" / L"extra_disabled.luau", "return 9\n"));
    CHECK(write_text(cap_dir / L"examples" / L"extra.luau", "return 10\n"));
    LuauScriptManager cap_mgr(cap_dir);
    const auto cap_snap = cap_mgr.scan();
    CHECK(cap_snap.active_count == kLuauActiveScriptLimit);
    CHECK(cap_snap.active_script_limit == kLuauActiveScriptLimit);
    const auto blocked_enable = cap_mgr.enable_script("extra_disabled.luau");
    CHECK(!blocked_enable.ok);
    CHECK(blocked_enable.message.find("64/64") != std::string::npos);
    CHECK(!cap_mgr.install_example("extra.luau").ok);

    // Raising max_scripts in ../vise.ini unlocks enabling additional scripts cleanly.
    const fs::path ini_root = temp_root / L"ini_cap_root";
    const fs::path ini_scripts = ini_root / L"scripts";
    CHECK(write_text(ini_root / L"vise.ini", "[luau]\nmax_scripts = 64\nmax_source_bytes = 524288\n"));
    for (int i = 1; i <= 33; ++i) {
        CHECK(write_text(ini_scripts / (L"mod_" + std::to_wstring(i) + L".luau"), "return 0\n"));
    }
    CHECK(write_text(ini_scripts / L".disabled" / L"thirty_fourth.luau", "return 34\n"));
    LuauScriptManager ini_mgr(ini_scripts);
    const auto ini_snap = ini_mgr.scan();
    CHECK(ini_snap.active_script_limit == 64u);
    CHECK(ini_snap.max_script_bytes == 524288u);
    CHECK(ini_mgr.enable_script("thirty_fourth.luau").ok);
    CHECK(ini_mgr.scan().active_count == 34u);

    // 8. Symlink safety (exercised whenever the OS allows symlink creation).
    std::error_code sym_ec;
    const fs::path sym_file = scripts_dir / L"sym_escape.luau";
    fs::create_symlink(temp_root / L"outside.luau", sym_file, sym_ec);
    if (!sym_ec) {
        const auto sym_snap = mgr.scan();
        for (const auto& s : sym_snap.scripts) {
            CHECK(s.filename != "sym_escape.luau");
        }
        CHECK(!mgr.reload_script("sym_escape.luau").ok);
        CHECK(!mgr.disable_script("sym_escape.luau").ok);
    }

    std::error_code dir_sym_ec;
    const fs::path sym_dir = temp_root / L"sym_scripts_dir";
    fs::create_directory_symlink(scripts_dir, sym_dir, dir_sym_ec);
    if (!dir_sym_ec) {
        LuauScriptManager sym_mgr(sym_dir);
        const auto sym_root_snap = sym_mgr.scan();
        CHECK(sym_root_snap.scripts_dir_rejected);
        CHECK(!sym_root_snap.scripts_dir_exists);
        CHECK(sym_root_snap.scripts.empty());
        CHECK(!sym_mgr.reload_script("alpha.luau").ok);
        CHECK(!sym_mgr.disable_script("alpha.luau").ok);
    }
}

void test_verified_explosion_catalog_59() {
    using namespace vise_menu;

    CHECK(kVerifiedExplosionTags.size() == 59u);

    std::unordered_set<int32_t> seen_ids;
    std::unordered_set<std::string> seen_names;
    seen_ids.reserve(kVerifiedExplosionTags.size());
    seen_names.reserve(kVerifiedExplosionTags.size());

    for (const auto& entry : kVerifiedExplosionTags) {
        CHECK(entry.id >= kExplosionTagMin && entry.id <= kExplosionTagMax);
        CHECK(entry.enum_name != nullptr && entry.enum_name[0] != '\0');
        CHECK(entry.friendly_name != nullptr && entry.friendly_name[0] != '\0');
        CHECK(entry.joaat32_lower != 0u);
        CHECK(entry.joaat32_cs != 0u);
        CHECK(seen_ids.insert(entry.id).second);
        CHECK(seen_names.insert(entry.enum_name).second);
        CHECK(natives::joaat32(entry.enum_name) == entry.joaat32_lower);
        CHECK(find_explosion_tag(entry.id) == &entry);
        CHECK(find_explosion_tag_by_name(entry.enum_name) == &entry);
    }

    // Spot-check critical 1.0.2.1 renumbered eExplosionTag IDs (different from V!).
    const auto* dontcare = find_explosion_tag(-1);
    CHECK(dontcare != nullptr && std::string_view(dontcare->enum_name) == "EXP_TAG_DONTCARE");

    const auto* grenade = find_explosion_tag(0);
    CHECK(grenade != nullptr && std::string_view(grenade->enum_name) == "EXP_TAG_GRENADE");
    CHECK(format_explosion_tag_label(0) == "0: Grenade");

    const auto* sticky = find_explosion_tag_by_name("EXP_TAG_STICKYBOMB");
    CHECK(sticky != nullptr && sticky->id == 1);
    CHECK(format_explosion_tag_label(1) == "1: Sticky Bomb");

    const auto* molotov = find_explosion_tag_by_name("EXP_TAG_MOLOTOV");
    CHECK(molotov != nullptr && molotov->id == 2);
    CHECK(format_explosion_tag_label(2) == "2: Molotov");

    const auto* smoke = find_explosion_tag_by_name("EXP_TAG_SMOKEGRENADE");
    CHECK(smoke != nullptr && smoke->id == 13);
    CHECK(format_explosion_tag_label(13) == "13: Smoke Grenade");

    const auto* rocket = find_explosion_tag_by_name("EXP_TAG_ROCKET");
    CHECK(rocket != nullptr && rocket->id == 38);
    CHECK(format_explosion_tag_label(38) == "38: Rocket");

    const auto* tank_shell = find_explosion_tag_by_name("EXP_TAG_TANK_SHELL");
    CHECK(tank_shell != nullptr && tank_shell->id == 40);
    CHECK(format_explosion_tag_label(40) == "40: Tank Shell");

    const auto* flashbang = find_explosion_tag_by_name("EXP_TAG_FLASHBANG");
    CHECK(flashbang != nullptr && flashbang->id == 53);
    CHECK(format_explosion_tag_label(53) == "53: Flashbang");

    const auto* prox_mine = find_explosion_tag_by_name("EXP_TAG_PROXIMITY_MINE");
    CHECK(prox_mine != nullptr && prox_mine->id == 54);
    CHECK(format_explosion_tag_label(54) == "54: Proximity Mine");

    const auto* breaching = find_explosion_tag_by_name("EXP_TAG_BREACHING_CHARGE");
    CHECK(breaching != nullptr && breaching->id == 58);
    CHECK(format_explosion_tag_label(58) == "58: Breaching Charge");

    const auto* electric_car = find_explosion_tag_by_name("EXP_TAG_CAR_ELECTRIC");
    CHECK(electric_car != nullptr && electric_car->id == 61);
    CHECK(format_explosion_tag_label(61) == "61: Electric Car");

    const auto* hydrant_low = find_explosion_tag_by_name("EXP_TAG_DIR_WATER_HYDRANT_LOW");
    CHECK(hydrant_low != nullptr && hydrant_low->id == 63);

    // Uncracked valid engine IDs (e.g. 49) return nullptr + graceful fallback label.
    CHECK(find_explosion_tag(49) == nullptr);
    CHECK(format_explosion_tag_label(49) == "49: Uncracked Tag");
}

void test_protagonist_hashes_and_wave2_constants() {
    using namespace vise_menu;

    // Protagonist persCharHash JOAAT32 verification (Jason <-> Lucia).
    CHECK(scarlett::kPersCharJason == 0x072B3FF4u);
    CHECK(scarlett::kPersCharLucia == 0xD058819Fu);
    CHECK(natives::joaat32("player_jason") == scarlett::kPersCharJason);
    CHECK(natives::joaat32("player_lucia") == scarlett::kPersCharLucia);
    CHECK(std::string_view(scarlett::protagonist_name_from_hash(scarlett::kPersCharJason)) == "Jason");
    CHECK(std::string_view(scarlett::protagonist_name_from_hash(scarlett::kPersCharLucia)) == "Lucia");
    CHECK(std::string_view(scarlett::protagonist_name_from_hash(0u)).empty());
    CHECK(std::string_view(scarlett::protagonist_name_from_hash(0x12345678u)).empty());

    // Verified 1.0.2.1 vehicle mod part & slot hashes.
    CHECK(natives::joaat32("BOOST") == scarlett::kNitrousCategoryHash);
    CHECK(natives::joaat32("NITROUS_BOOST_BASIC") == scarlett::kNitrousPartHash);
    CHECK(natives::joaat32("TRACKER") == scarlett::kTrackerSlotHash);
    CHECK(natives::joaat32("BASIC_TRACKER") == scarlett::kBasicTrackerHash);
    CHECK(natives::joaat32("ADVANCED_TRACKER") == scarlett::kAdvancedTrackerHash);
    CHECK(natives::joaat32("MILITARY_TRACKER") == scarlett::kMilitaryTrackerHash);
    CHECK(scarlett::kVerifiedModParts.size() == 6u);
    CHECK(std::string_view(scarlett::mod_part_name_from_hash(scarlett::kNitrousPartHash)) == "Nitrous Boost (Basic)");
    CHECK(std::string_view(scarlett::mod_part_name_from_hash(scarlett::kMilitaryTrackerHash)) == "Military Tracker (Tier 5)");

    // Verified 1.0.2.1 radio OFF & AnimPostFX stack hashes.
    CHECK(natives::joaat32("OFF") == scarlett::kRadioStationOffHash);
    CHECK(scarlett::kPostFxNightVision == 0xBA6F5E18u);
    CHECK(scarlett::kPostFxThermalVision == 0x26B87DACu);
    CHECK(natives::joaat32("CamPushInNeutral") == scarlett::kPostFxCamPushInNeutral);
    CHECK(natives::joaat32("PlayerImpactFall") == scarlett::kPostFxPlayerImpactFall);
    CHECK(natives::joaat32("SwitchHUDIn") == scarlett::kPostFxSwitchHudIn);
    CHECK(scarlett::kVerifiedPostFxPresets.size() == 5u);
}

void test_wave2_trainer_submenu_builders() {
    using namespace vise_menu;

    Trainer trainer{};

    auto find_row = [](const MenuPage& page, std::string_view label) -> const MenuRow* {
        for (const auto& r : page.rows) {
            if (r.label == label) {
                return &r;
            }
        }
        return nullptr;
    };

    // 1. Self -> Protagonist (Jason <-> Lucia)
    const MenuPage self_page = trainer.build_page("self");
    const MenuRow* protag_sub = find_row(self_page, "Protagonist (Jason <-> Lucia)");
    CHECK(protag_sub != nullptr && protag_sub->kind == RowKind::Submenu &&
          protag_sub->target_menu == "self_protagonist");

    const MenuPage protag_page = trainer.build_page("self_protagonist");
    CHECK(protag_page.id == "self_protagonist");
    CHECK(find_row(protag_page, "Swap to Partner") != nullptr);
    CHECK(find_row(protag_page, "Switch to Jason") != nullptr);
    CHECK(find_row(protag_page, "Switch to Lucia") != nullptr);
    CHECK(find_row(protag_page, "Check Protagonist & Partner Status") != nullptr);

    // 1b. Self -> Criminal Profile
    const MenuRow* crim_sub = find_row(self_page, "Criminal Profile");
    CHECK(crim_sub != nullptr && crim_sub->kind == RowKind::Submenu &&
          crim_sub->target_menu == "self_criminal_profile");
    const MenuPage crim_page = trainer.build_page("self_criminal_profile");
    CHECK(crim_page.id == "self_criminal_profile");
    const MenuRow* crim_target = find_row(crim_page, "Target Profile");
    CHECK(crim_target != nullptr && crim_target->kind == RowKind::Choice && crim_target->choices.size() == 5u &&
          crim_target->choices.front() == "Professional" && crim_target->choices.back() == "Irredeemable");
    CHECK(find_row(crim_page, "Character") != nullptr);
    CHECK(find_row(crim_page, "Apply Target Profile") != nullptr);
    CHECK(find_row(crim_page, "Warning: Changes Your Story Save") != nullptr);
    const MenuRow* crim_lock = find_row(crim_page, "Lock Profile");
    CHECK(crim_lock != nullptr && crim_lock->kind == RowKind::Toggle && !crim_lock->bool_val);

    // 2. Vehicle -> Mod Parts (1.0.2.1)
    const MenuPage veh_page = trainer.build_page("vehicle");
    const MenuRow* mods_sub = find_row(veh_page, "Mod Parts (1.0.2.1)");
    CHECK(mods_sub != nullptr && mods_sub->kind == RowKind::Submenu &&
          mods_sub->target_menu == "veh_mods");

    const MenuPage mods_page = trainer.build_page("veh_mods");
    CHECK(mods_page.id == "veh_mods");
    CHECK(find_row(mods_page, "Install Nitrous Boost (Basic)") != nullptr);
    CHECK(find_row(mods_page, "Remove Nitrous Boost (Basic)") != nullptr);
    CHECK(find_row(mods_page, "Install Basic Tracker (Tier 1)") != nullptr);
    CHECK(find_row(mods_page, "Install Advanced Tracker (Tier 3)") != nullptr);
    CHECK(find_row(mods_page, "Install Military Tracker (Tier 5)") != nullptr);
    CHECK(find_row(mods_page, "Remove Active Tracker (Any Tier)") != nullptr);
    CHECK(find_row(mods_page, "Inspect Boost & Tracker Slots") != nullptr);

    // 3. Weapon -> Friendly eExplosionTag display + slider update
    MenuPage weapon_page = trainer.build_page("weapon");
    const MenuRow* exp_row = find_row(weapon_page, "Explosion Type");
    CHECK(exp_row != nullptr && exp_row->kind == RowKind::IntSlider);
    CHECK(exp_row->right_text == "38: Rocket");
    CHECK(find_row(weapon_page, "Detonate Explosion Ahead") != nullptr);
    if (exp_row && exp_row->on_int) {
        exp_row->on_int(1);
    }
    weapon_page = trainer.build_page("weapon");
    exp_row = find_row(weapon_page, "Explosion Type");
    CHECK(exp_row != nullptr && exp_row->right_text == "1: Sticky Bomb");
    if (exp_row && exp_row->on_int) {
        exp_row->on_int(53);
    }
    weapon_page = trainer.build_page("weapon");
    exp_row = find_row(weapon_page, "Explosion Type");
    CHECK(exp_row != nullptr && exp_row->right_text == "53: Flashbang");

    // 4. World -> Audio & Radio + Visual FX / PostFX + Trigger Explosion Ahead
    const MenuPage world_page = trainer.build_page("world");
    const MenuRow* audio_sub = find_row(world_page, "Audio & Radio");
    CHECK(audio_sub != nullptr && audio_sub->kind == RowKind::Submenu &&
          audio_sub->target_menu == "world_audio");
    const MenuRow* fx_sub = find_row(world_page, "Visual FX / PostFX");
    CHECK(fx_sub != nullptr && fx_sub->kind == RowKind::Submenu &&
          fx_sub->target_menu == "world_fx");
    const MenuRow* world_exp = find_row(world_page, "Trigger Explosion Ahead");
    CHECK(world_exp != nullptr && world_exp->right_text == "53: Flashbang");

    const MenuPage audio_page = trainer.build_page("world_audio");
    CHECK(audio_page.id == "world_audio");
    const MenuRow* station_row = find_row(audio_page, "Current Radio Station Hash");
    CHECK(station_row != nullptr && station_row->right_text == "OFF");
    CHECK(find_row(audio_page, "Skip Radio Forward (+5 min)") != nullptr);
    CHECK(find_row(audio_page, "Turn Vehicle Radio Off") != nullptr);
    CHECK(find_row(audio_page, "Next Unlocked Vehicle Station") != nullptr);

    const MenuPage fx_page = trainer.build_page("world_fx");
    CHECK(fx_page.id == "world_fx");
    CHECK(find_row(fx_page, "NightVision") != nullptr);
    CHECK(find_row(fx_page, "ThermalVision") != nullptr);
    CHECK(find_row(fx_page, "CamPushInNeutral") != nullptr);
    CHECK(find_row(fx_page, "PlayerImpactFall") != nullptr);
    CHECK(find_row(fx_page, "SwitchHUDIn") != nullptr);
    CHECK(find_row(fx_page, "Stop All PostFX") != nullptr);
    CHECK(find_row(fx_page, "Clear Timecycle Modifier") != nullptr);
}

void test_invoker_frame_memo() {
    using namespace vise_menu;
    struct Host {
        int calls = 0;
        bool exists = true;
        static vise_status_t VISE_CALL invoke(void* ctx, uint64_t h, vise_native_ctx_v1* nc) {
            auto* st = static_cast<Host*>(ctx);
            ++st->calls;
            nc->return_count = 0u;
            if (h == natives::hash::DOES_ENTITY_EXIST) {
                nc->returns[0] = st->exists ? 1u : 0u;
                nc->return_count = 1u;
            } else if (h == natives::hash::DELETE_ENTITY) {
                st->exists = false;
            }
            return VISE_OK;
        }
        static vise_status_t VISE_CALL caps(void*, vise_str_view_t name, int32_t* out) {
            *out = (std::string_view(name.data, name.len) == "natives") ? 1 : 0;
            return VISE_OK;
        }
    } st{};
    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &st;
    host.query_capability = &Host::caps;
    host.invoke_native = &Host::invoke;
    natives::Invoker inv{};
    inv.bind(&host);
    const vise::NativeHandle a{0x11u, 0x22u};
    const vise::NativeHandle b{0x33u, 0x44u};

    // No frame: every call reaches the game.
    CHECK(inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, a));
    CHECK(inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, a));
    CHECK(st.calls == 2);

    inv.begin_frame();
    st.calls = 0;
    CHECK(inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, a));
    CHECK(inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, a));
    CHECK(st.calls == 1); // the second read was answered from the memo
    CHECK(inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, b));
    CHECK(st.calls == 2); // other arguments are their own entry
    (void)inv.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, a, true);
    CHECK(inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, a));
    CHECK(st.calls == 3); // a plain read keeps the memo
    inv.call<void>(natives::hash::DELETE_ENTITY, a);
    CHECK(!inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, a));
    CHECK(st.calls == 5); // a write empties it: the deletion is seen
    bool other_thread_reached_game = false;
    std::thread([&] {
        const int before = st.calls;
        (void)inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, a);
        other_thread_reached_game = (st.calls == before + 1);
    }).join();
    CHECK(other_thread_reached_game); // only the frame's own thread uses the memo
    inv.end_frame();
    st.calls = 0;
    (void)inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, a);
    (void)inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, a);
    CHECK(st.calls == 2); // nothing is kept after the frame
}

void test_1021_native_abi_fixes() {
    using namespace vise_menu;

    struct RecordedCall {
        uint64_t hash = 0u;
        uint32_t arg_count = 0u;
        std::array<uint64_t, VISE_NATIVE_MAX_ARGS> args{};
    };

    struct MockHostState {
        vise::NativeHandle ped{0x1122334455667788ULL, 0x99AABBCCDDEEFF01ULL};
        vise::NativeHandle veh{0xCAFEBABE12345678ULL, 0x0FEDBCA987654321ULL};
        int32_t player_id = 0;
        int32_t inventory_id = static_cast<int32_t>(0xC0000003u); // Jason protagonist inventory ID (negative signed int32)
        int32_t wanted_level = 6;
        int64_t cash_wallet = 12500LL;
        int64_t cash_bank = 250000LL;
        int64_t cash_stash = 45000LL;
        uint32_t add_cash_fail_give_pathset = 0u; // VISE::_ADD_CASH returns -1 for a positive delta here
        bool in_vehicle = true;
        bool falling = false;
        bool ragdoll = false;
        bool action_mode = false;
        bool waypoint_active = true;
        bool load_scene_active = false;
        bool load_scene_loaded = true;
        bool player_switch_active = false;
        bool fail_create_camera_with_params = false;
        bool veh_has_nitrous = false;
        bool veh_on_all_wheels = false;
        float veh_speed = 0.0f;
        int32_t next_cam_handle = 0x1201;
        int32_t active_cam_handle = -1;
        uint32_t weather_prev_hash = 0x47AE791Au; // SUN
        uint32_t weather_next_hash = 0x54A69840u; // RAIN
        float weather_blend = 0.25f;
        bool weather_frozen = false;
        std::vector<RecordedCall> calls;

        static void VISE_CALL log_fn(void*, vise_log_level_t, vise_str_view_t) {}

        static vise_status_t VISE_CALL query_cap_fn(void*, vise_str_view_t name, int32_t* out_present) {
            if (!out_present) {
                return VISE_ERR_INVALID_ARG;
            }
            const std::string_view sv(name.data, name.len);
            *out_present = (sv == "natives") ? 1 : 0;
            return VISE_OK;
        }

        static vise_status_t VISE_CALL invoke_fn(void* ctx, uint64_t h, vise_native_ctx_v1* nc) {
            auto* st = static_cast<MockHostState*>(ctx);
            if (!st || !nc) {
                return VISE_ERR_INVALID_ARG;
            }

            RecordedCall rec{};
            rec.hash = h;
            rec.arg_count = nc->arg_count;
            for (uint32_t i = 0; i < nc->arg_count && i < VISE_NATIVE_MAX_ARGS; ++i) {
                rec.args[i] = nc->args[i];
            }
            st->calls.push_back(rec);

            nc->return_count = 0u;
            auto ret_bool = [&](bool v) {
                nc->returns[0] = v ? 1u : 0u;
                nc->return_count = 1u;
            };
            auto ret_i32 = [&](int32_t v) {
                nc->returns[0] = static_cast<uint64_t>(static_cast<uint32_t>(v));
                nc->return_count = 1u;
            };
            auto ret_f32 = [&](float v) {
                uint32_t bits = 0u;
                std::memcpy(&bits, &v, sizeof(bits));
                nc->returns[0] = static_cast<uint64_t>(bits);
                nc->return_count = 1u;
            };
            auto ret_handle = [&](vise::NativeHandle hd) {
                nc->returns[0] = hd.lo;
                nc->returns[1] = hd.hi;
                nc->return_count = 2u;
            };
            auto ret_vec3 = [&](float x, float y, float z) {
                uint32_t bx = 0u, by = 0u, bz = 0u;
                std::memcpy(&bx, &x, sizeof(bx));
                std::memcpy(&by, &y, sizeof(by));
                std::memcpy(&bz, &z, sizeof(bz));
                nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
                nc->returns[1] = static_cast<uint64_t>(bz);
                nc->return_count = 2u;
            };

            switch (h) {
                case natives::hash::IS_PED_FALLING:
                    ret_bool(st->falling);
                    break;
                case natives::hash::IS_PED_RAGDOLL:
                    ret_bool(st->ragdoll);
                    break;
                case natives::hash::IS_PED_USING_ACTION_MODE:
                    ret_bool(st->action_mode);
                    break;
                case natives::hash::SET_PED_USING_ACTION_MODE:
                    st->action_mode = nc->args[2] != 0;
                    break;
                case natives::hash::GET_PLAYER_PED:
                case natives::hash::PLAYER_PED_ID:
                    ret_handle(st->ped);
                    break;
                case natives::hash::PLAYER_ID:
                    ret_i32(st->player_id);
                    break;
                case natives::hash::DOES_ENTITY_EXIST:
                    ret_bool(true);
                    break;
                case natives::hash::GET_VEHICLE_PED_IS_USING:
                    ret_handle(st->in_vehicle ? st->veh : vise::NativeHandle{});
                    break;
                case natives::hash::GET_ENTITY_COORDS:
                    ret_vec3(-100.0f, 200.0f, 25.0f);
                    break;
                case natives::hash::GET_ENTITY_HEADING:
                    ret_f32(1.0f);
                    break;
                case natives::hash::GET_ENTITY_FORWARD_VECTOR:
                    ret_vec3(0.0f, 1.0f, 0.0f);
                    break;
                case natives::hash::GET_ENTITY_VELOCITY:
                    ret_vec3(0.0f, 10.0f, 0.0f);
                    break;
                case natives::hash::GET_ENTITY_SPEED:
                    ret_f32(st->veh_speed);
                    break;
                case natives::hash::IS_VEHICLE_ON_ALL_WHEELS:
                    ret_bool(st->veh_on_all_wheels);
                    break;
                case natives::hash::SET_VEHICLE_ON_GROUND_PROPERLY:
                    ret_bool(true);
                    break;
                case natives::hash::HAS_NITROUS:
                    ret_bool(st->veh_has_nitrous);
                    break;
                case natives::hash::OVERRIDE_NITROUS_CAPACITY:
                    if (nc->arg_count >= 3u) {
                        float cap = 0.0f;
                        const uint32_t bits = static_cast<uint32_t>(nc->args[2]);
                        std::memcpy(&cap, &bits, sizeof(cap));
                        if (cap > 0.0f) {
                            st->veh_has_nitrous = true;
                        }
                    }
                    break;
                case natives::hash::IS_NITROUS_ACTIVE:
                    ret_bool(false);
                    break;
                case natives::hash::GET_VEHICLE_PETROL_CAPACITY_AND_LEVEL:
                    if (nc->arg_count >= 4u) {
                        auto* out_cap = reinterpret_cast<float*>(static_cast<uintptr_t>(nc->args[2]));
                        auto* out_lvl = reinterpret_cast<float*>(static_cast<uintptr_t>(nc->args[3]));
                        if (out_cap) *out_cap = 65.0f;
                        if (out_lvl) *out_lvl = 42.5f;
                    }
                    break;
                case natives::hash::GET_NUMBER_OF_VEHICLE_DOORS:
                    ret_i32(4);
                    break;
                case natives::hash::DOES_VEHICLE_HAVE_DOOR:
                    ret_bool(nc->arg_count >= 3u && static_cast<int32_t>(nc->args[2]) < 4);
                    break;
                case natives::hash::IS_VEHICLE_DOOR_DAMAGED:
                    ret_bool(false);
                    break;
                case natives::hash::GET_PED_MAX_HEALTH:
                    ret_i32(250);
                    break;
                case natives::hash::GET_ENTITY_HEALTH:
                    ret_i32(100);
                    break;
                case natives::hash::GET_PED_MAX_ARMOUR_BODY_PART:
                    ret_f32(50.0f);
                    break;
                case natives::hash::GET_PED_TOTAL_ARMOUR:
                    ret_f32(300.0f);
                    break;
                case natives::hash::GET_PLAYER_WANTED_LEVEL:
                    ret_i32(st->wanted_level);
                    break;
                case natives::hash::IS_WAYPOINT_ACTIVE:
                    ret_bool(st->waypoint_active);
                    break;
                case natives::hash::GET_WAYPOINT_COORDS:
                    ret_vec3(500.0f, -600.0f, 0.0f);
                    break;
                case natives::hash::GET_GROUND_Z_AND_NORMAL:
                    if (nc->arg_count >= 4u) {
                        auto* out_z = reinterpret_cast<float*>(static_cast<uintptr_t>(nc->args[2]));
                        auto* out_n = reinterpret_cast<natives::AlignedVec3*>(static_cast<uintptr_t>(nc->args[3]));
                        if (out_z) *out_z = 12.5f;
                        if (out_n) *out_n = {0.0f, 0.0f, 1.0f, 0.0f};
                    }
                    ret_bool(true);
                    break;
                case natives::hash::HAS_COLLISION_LOADED_AT_POS:
                    ret_bool(true);
                    break;
                case natives::hash::IS_PLAYER_SWITCH_IN_PROGRESS:
                    ret_bool(st->player_switch_active);
                    break;
                case natives::hash::LOAD_SCENE_START_SPHERE:
                    st->load_scene_active = true;
                    ret_bool(true);
                    break;
                case natives::hash::IS_LOAD_SCENE_ACTIVE:
                    ret_bool(st->load_scene_active);
                    break;
                case natives::hash::IS_LOAD_SCENE_LOADED:
                    ret_bool(st->load_scene_active && st->load_scene_loaded);
                    break;
                case natives::hash::LOAD_SCENE_STOP:
                    st->load_scene_active = false;
                    break;
                case natives::hash::GET_GAMEPLAY_CAM_COORD:
                    ret_vec3(-10.0f, 20.0f, 30.0f);
                    break;
                case natives::hash::GET_GAMEPLAY_CAM_ROT:
                    // Raw RADIANS (~-0.25 pitch, 0 roll, 1.25 yaw).
                    ret_vec3(-0.25f, 0.0f, 1.25f);
                    break;
                case natives::hash::GET_GAMEPLAY_CAM_FOV:
                    ret_f32(55.0f);
                    break;
                case natives::hash::CREATE_CAMERA_WITH_PARAMS:
                    if (st->fail_create_camera_with_params) {
                        ret_i32(-1);
                    } else {
                        st->active_cam_handle = st->next_cam_handle++;
                        ret_i32(st->active_cam_handle);
                    }
                    break;
                case natives::hash::CREATE_CAMERA:
                    st->active_cam_handle = st->next_cam_handle++;
                    ret_i32(st->active_cam_handle);
                    break;
                case natives::hash::DOES_CAM_EXIST: {
                    const int32_t cam = static_cast<int32_t>(nc->args[0]);
                    ret_bool(st->active_cam_handle >= 0 && cam == st->active_cam_handle);
                    break;
                }
                case natives::hash::DESTROY_CAM: {
                    const int32_t cam = static_cast<int32_t>(nc->args[0]);
                    if (cam == st->active_cam_handle) {
                        st->active_cam_handle = -1;
                    }
                    break;
                }
                case natives::hash::GET_CLOCK_HOURS:
                    ret_i32(14);
                    break;
                case natives::hash::GET_CLOCK_MINUTES:
                    ret_i32(30);
                    break;
                case natives::hash::GET_CURR_WEATHER_STATE:
                    if (nc->arg_count >= 3u) {
                        auto* out_prev = reinterpret_cast<uint32_t*>(static_cast<uintptr_t>(nc->args[0]));
                        auto* out_next = reinterpret_cast<uint32_t*>(static_cast<uintptr_t>(nc->args[1]));
                        auto* out_blend = reinterpret_cast<float*>(static_cast<uintptr_t>(nc->args[2]));
                        if (out_prev) *out_prev = st->weather_prev_hash;
                        if (out_next) *out_next = st->weather_next_hash;
                        if (out_blend) *out_blend = st->weather_blend;
                    }
                    break;
                case natives::hash::GET_WEATHER_TYPE_FROZEN:
                    ret_bool(st->weather_frozen);
                    break;
                case natives::hash::INVENTORY_GET_INVENTORY_ID_FROM_PED:
                    ret_i32(st->inventory_id);
                    break;
                case natives::hash::SET_LONGARM_CARRY_LIMIT:
                case natives::hash::RESET_LONGARM_CARRY_LIMIT:
                    ret_bool(true);
                    break;
                case natives::hash::INVENTORY_GET_ITEM_QUANTITY_IN_PATHSET: {
                    int64_t bal = 0;
                    if (nc->arg_count >= 3u &&
                        static_cast<uint32_t>(nc->args[1]) == scarlett::kCurrencyCashHash) {
                        const uint32_t ps = static_cast<uint32_t>(nc->args[2]);
                        if (ps == scarlett::kPathsetPlayerCurrency) {
                            bal = st->cash_wallet;
                        } else if (ps == scarlett::kPathsetPlayerCurrencyBank) {
                            bal = st->cash_bank;
                        } else if (ps == scarlett::kPathsetPlayerCurrencyStash) {
                            bal = st->cash_stash;
                        }
                    }
                    nc->returns[0] = static_cast<uint64_t>(bal);
                    nc->return_count = 1u;
                    break;
                }
                case natives::hash::VISE_ADD_CASH: {
                    const uint32_t ps = static_cast<uint32_t>(nc->args[0]);
                    const int64_t delta = static_cast<int64_t>(nc->args[1]);
                    int64_t* bucket = ps == scarlett::kPathsetPlayerCurrency     ? &st->cash_wallet
                                    : ps == scarlett::kPathsetPlayerCurrencyBank  ? &st->cash_bank
                                    : ps == scarlett::kPathsetPlayerCurrencyStash ? &st->cash_stash
                                                                                  : nullptr;
                    int64_t result = -1;
                    if (bucket != nullptr && !(delta > 0 && ps == st->add_cash_fail_give_pathset)) {
                        *bucket = std::clamp<int64_t>(*bucket + delta, 0, scarlett::kMaxCashBalance);
                        result = *bucket;
                    }
                    nc->returns[0] = static_cast<uint64_t>(result);
                    nc->return_count = 1u;
                    break;
                }
                default:
                    break;
            }
            return VISE_OK;
        }
    };

    MockHostState mock{};
    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = &MockHostState::log_fn;
    host.query_capability = &MockHostState::query_cap_fn;
    host.invoke_native = &MockHostState::invoke_fn;

    const auto wave4_tmp = std::filesystem::temp_directory_path();
    const auto wave4_favs = wave4_tmp / L"vise_menu_wave4_favs.json";
    const auto wave4_cfg = wave4_tmp / L"vise_menu_wave4_settings.json";
    {
        std::error_code ec;
        std::filesystem::remove(wave4_favs, ec);
        std::filesystem::remove(wave4_cfg, ec);
    }
    Trainer trainer{};
    trainer.set_favorites_file_path(wave4_favs);
    trainer.set_settings_file_path(wave4_cfg);
    trainer.attach_host(&host);

    // An idle tick (nothing switched on) asks the game only what it needs:
    // the per-tick memo answers the repeated player/vehicle/existence reads.
    for (const bool in_car : {true, false}) {
        mock.in_vehicle = in_car;
        for (int i = 0; i < 120; ++i) trainer.on_script_tick(0.016);
        mock.calls.clear();
        constexpr int ticks = 600;
        for (int i = 0; i < ticks; ++i) trainer.on_script_tick(0.016);
        int vehicle_reads = 0;
        for (const auto& c : mock.calls)
            vehicle_reads += (c.hash == natives::hash::GET_VEHICLE_PED_IS_USING) ? 1 : 0;
        CHECK(mock.calls.size() <= static_cast<std::size_t>(ticks) * (in_car ? 12u : 9u));
        CHECK(vehicle_reads <= ticks + ticks / 10);
    }
    mock.in_vehicle = true;
    mock.calls.clear();

    auto find_row = [](const MenuPage& page, std::string_view label) -> const MenuRow* {
        for (const auto& r : page.rows) {
            if (r.label == label) {
                return &r;
            }
        }
        return nullptr;
    };

    auto find_last_call = [&](uint64_t h) -> const RecordedCall* {
        for (auto it = mock.calls.rbegin(); it != mock.calls.rend(); ++it) {
            if (it->hash == h) {
                return &(*it);
            }
        }
        return nullptr;
    };

    // 1. Wanted Level UI sliders (0..6) & 16-byte Ped scrGuid ABI verification.
    {
        MenuPage wanted_page = trainer.build_page("wanted");
        const MenuRow* set_lvl = find_row(wanted_page, "Set Wanted Level");
        const MenuRow* max_lvl = find_row(wanted_page, "Max Wanted Level");
        const MenuRow* pol_ign = find_row(wanted_page, "Police Ignore Player");
        const MenuRow* all_ign = find_row(wanted_page, "Everyone Ignore Player");
        const MenuRow* clr_now = find_row(wanted_page, "Clear Wanted Level Now");
        CHECK(set_lvl != nullptr && set_lvl->int_min == 0 && set_lvl->int_max == 6);
        CHECK(max_lvl != nullptr && max_lvl->int_min == 0 && max_lvl->int_max == 6 && max_lvl->int_val == 6);
        CHECK(pol_ign != nullptr && pol_ign->kind == RowKind::Toggle);
        CHECK(all_ign != nullptr && all_ign->kind == RowKind::Toggle);
        CHECK(clr_now != nullptr && clr_now->kind == RowKind::Action);

        // Set 6 stars (and verify out-of-range 9 clamps to 6).
        // Open menu so closed-menu HUD throttling doesn't skip GET_PLAYER_WANTED_LEVEL.
        trainer.set_menu_input_state(true, false);
        set_lvl->on_int(9);
        pol_ign->on_toggle(true);
        all_ign->on_toggle(true);
        clr_now->on_activate();
        trainer.on_script_tick(0.016);
        trainer.set_menu_input_state(false, false);

        const auto* c_set_wanted = find_last_call(natives::hash::SET_PLAYER_WANTED_LEVEL);
        CHECK(c_set_wanted != nullptr);
        if (c_set_wanted) {
            CHECK(c_set_wanted->arg_count == 3u);
            CHECK(c_set_wanted->args[0] == mock.ped.lo);
            CHECK(c_set_wanted->args[1] == mock.ped.hi);
            CHECK(static_cast<int32_t>(c_set_wanted->args[2]) == 6);
        }

        const auto* c_get_wanted = find_last_call(natives::hash::GET_PLAYER_WANTED_LEVEL);
        CHECK(c_get_wanted != nullptr);
        if (c_get_wanted) {
            CHECK(c_get_wanted->arg_count == 2u);
            CHECK(c_get_wanted->args[0] == mock.ped.lo);
            CHECK(c_get_wanted->args[1] == mock.ped.hi);
        }
        CHECK(trainer.hud_snapshot().wanted_level == 6);

        const auto* c_clr_wanted = find_last_call(natives::hash::CLEAR_PLAYER_WANTED_LEVEL);
        CHECK(c_clr_wanted != nullptr);
        if (c_clr_wanted) {
            CHECK(c_clr_wanted->arg_count == 2u);
            CHECK(c_clr_wanted->args[0] == mock.ped.lo);
            CHECK(c_clr_wanted->args[1] == mock.ped.hi);
        }

        const auto* c_pol_ign = find_last_call(natives::hash::SET_POLICE_IGNORE_PLAYER);
        CHECK(c_pol_ign != nullptr);
        if (c_pol_ign) {
            CHECK(c_pol_ign->arg_count == 3u);
            CHECK(c_pol_ign->args[0] == mock.ped.lo);
            CHECK(c_pol_ign->args[1] == mock.ped.hi);
            CHECK(c_pol_ign->args[2] == 1u);
        }

        const auto* c_all_ign = find_last_call(natives::hash::SET_EVERYONE_IGNORE_PLAYER);
        CHECK(c_all_ign != nullptr);
        if (c_all_ign) {
            CHECK(c_all_ign->arg_count == 3u);
            CHECK(c_all_ign->args[0] == mock.ped.lo);
            CHECK(c_all_ign->args[1] == mock.ped.hi);
            CHECK(c_all_ign->args[2] == 1u);
        }

        // Disable ignore toggles so God Mode test below checks isolation cleanly.
        pol_ign->on_toggle(false);
        all_ign->on_toggle(false);
        trainer.on_script_tick(0.016);
    }

    // Ignore toggles must leave story AI flags untouched on both enable and disable.
    for (const auto& call : mock.calls) {
        if (call.hash != natives::hash::SET_PED_CONFIG_FLAG || call.arg_count != 4u) continue;
        const auto flag = call.args[2];
        CHECK(flag != 7u && flag != 96u && flag != 97u && flag != 113u && flag != 57u && flag != 193u);
    }

    // 1b. Wanted > Criminal Record & Heat: 4-step heat wipe, timed exemption seconds,
    //     revoke, and per-tick witness-report suppression restored on toggle-off.
    {
        MenuPage wanted_page = trainer.build_page("wanted");
        const MenuRow* rec_link = find_row(wanted_page, "Criminal Record & Heat");
        CHECK(rec_link != nullptr && rec_link->kind == RowKind::Submenu && rec_link->target_menu == "wanted_record");

        MenuPage rec_page = trainer.build_page("wanted_record");
        CHECK(find_row(rec_page, "Law pursuers: 0") != nullptr);
        const MenuRow* wipe = find_row(rec_page, "Wipe All Heat & ID");
        const MenuRow* dur = find_row(rec_page, "Exemption Duration");
        const MenuRow* exempt = find_row(rec_page, "Timed Law Exemption");
        const MenuRow* revoke = find_row(rec_page, "Revoke Law Exemption");
        const MenuRow* witness = find_row(rec_page, "Auto-suppress Witness Reports");
        CHECK(wipe != nullptr && wipe->on_activate);
        CHECK(dur != nullptr && dur->kind == RowKind::Choice && dur->choices.size() == 3u && dur->choice_index == 1);
        CHECK(exempt != nullptr && exempt->on_activate);
        CHECK(revoke != nullptr && revoke->on_activate);
        CHECK(witness != nullptr && witness->kind == RowKind::Toggle && !witness->bool_val);
        CHECK(find_row(rec_page, "Clear Crime Record") != nullptr);
        CHECK(find_row(rec_page, "Absolve Crimes") != nullptr);
        CHECK(find_row(rec_page, "Absolve Witnesses") != nullptr);
        CHECK(find_row(rec_page, "Absolve Recognition") != nullptr);

        if (wipe && dur && exempt && revoke && witness) {
            mock.calls.clear();
            wipe->on_activate();
            trainer.on_script_tick(0.016);
            const uint64_t plan[] = {
                natives::hash::CLEAR_CRIME_RECORD_FOR_PED,
                natives::hash::ABSOLVE_PED_CRIMES,
                natives::hash::ABSOLVE_PED_FROM_WITNESSES,
                natives::hash::ABSOLVE_PED_RECOGNITION,
            };
            std::size_t next = 0u;
            for (const auto& c : mock.calls) {
                if (next < std::size(plan) && c.hash == plan[next]) {
                    CHECK(c.args[0] == mock.ped.lo);
                    CHECK(c.args[1] == mock.ped.hi);
                    ++next;
                }
            }
            CHECK(next == std::size(plan));
            const auto* c_clr = find_last_call(natives::hash::CLEAR_CRIME_RECORD_FOR_PED);
            CHECK(c_clr != nullptr && c_clr->arg_count == 3u);
            const auto* c_rec = find_last_call(natives::hash::ABSOLVE_PED_RECOGNITION);
            CHECK(c_rec != nullptr && c_rec->arg_count == 5u);

            mock.calls.clear();
            dur->on_choice(2);
            exempt->on_activate();
            trainer.on_script_tick(0.016);
            const auto* c_ex = find_last_call(natives::hash::SET_PED_TIMED_LAW_EXEMPTION);
            CHECK(c_ex != nullptr);
            if (c_ex) {
                CHECK(c_ex->arg_count == 4u);
                CHECK(c_ex->args[0] == mock.ped.lo);
                CHECK(std::bit_cast<float>(static_cast<uint32_t>(c_ex->args[3])) == 300.0f);
            }

            mock.calls.clear();
            revoke->on_activate();
            trainer.on_script_tick(0.016);
            const auto* c_rv = find_last_call(natives::hash::REVOKE_PED_TIMED_LAW_EXEMPTION);
            CHECK(c_rv != nullptr && c_rv->arg_count == 3u);

            // Pursuer count is skipped while menu & HUD are closed, and polled twice a second when open.
            mock.calls.clear();
            for (int i = 0; i < 3; ++i) trainer.on_script_tick(0.25);
            CHECK(find_last_call(natives::hash::GET_NUM_LAW_PURSUERS) == nullptr);
            trainer.set_menu_input_state(true, false);
            mock.calls.clear();
            for (int i = 0; i < 3; ++i) trainer.on_script_tick(0.25);
            const auto* c_np = find_last_call(natives::hash::GET_NUM_LAW_PURSUERS);
            CHECK(c_np != nullptr && c_np->arg_count == 2u);
            mock.calls.clear();
            trainer.on_script_tick(0.016);
            CHECK(find_last_call(natives::hash::GET_NUM_LAW_PURSUERS) == nullptr);
            trainer.set_menu_input_state(false, false);

            mock.calls.clear();
            witness->on_toggle(true);
            trainer.on_script_tick(0.016);
            const auto* c_on = find_last_call(natives::hash::SUPPRESS_WITNESS_REPORTS_FOR_PED);
            CHECK(c_on != nullptr && c_on->arg_count == 3u && c_on->args[2] == 1u);
            CHECK(trainer.build_page("wanted_record").rows.size() == rec_page.rows.size());

            mock.calls.clear();
            witness->on_toggle(false);
            trainer.on_script_tick(0.016);
            const auto* c_off = find_last_call(natives::hash::SUPPRESS_WITNESS_REPORTS_FOR_PED);
            CHECK(c_off != nullptr && c_off->arg_count == 3u && c_off->args[2] == 0u);

            mock.calls.clear();
            trainer.on_script_tick(0.016);
            CHECK(find_last_call(natives::hash::SUPPRESS_WITNESS_REPORTS_FOR_PED) == nullptr);
        }
    }

    // 2. God Mode uses ENTITY::SET_ENTITY_INVINCIBLE only.
    //    PLAYER::SET_PLAYER_INVINCIBLE (0x7FB384F8DD8F14DF) writes the action-mode
    //    byte at CPedECS_C33+0x1078+0x14C and must not run while God Mode is on (#336).
    {
        auto count_hash = [&](uint64_t h) {
            int n = 0;
            for (const auto& c : mock.calls) {
                if (c.hash == h) {
                    ++n;
                }
            }
            return n;
        };
        mock.calls.clear();
        mock.action_mode = false;
        MenuPage self_page = trainer.build_page("self");
        const MenuRow* god = find_row(self_page, "God Mode");
        CHECK(god != nullptr && god->on_toggle);
        god->on_toggle(true);
        trainer.on_script_tick(0.016);

        CHECK(find_last_call(natives::hash::SET_PLAYER_INVINCIBLE) == nullptr);
        CHECK(count_hash(natives::hash::SET_ENTITY_INVINCIBLE) == 1);
        const auto* c_einv = find_last_call(natives::hash::SET_ENTITY_INVINCIBLE);
        CHECK(c_einv != nullptr && c_einv->arg_count == 3u &&
              c_einv->args[0] == mock.ped.lo && c_einv->args[1] == mock.ped.hi && c_einv->args[2] == 1u);
        CHECK(find_last_call(natives::hash::SET_PED_USING_ACTION_MODE) == nullptr);
        CHECK(find_last_call(natives::hash::SET_POLICE_IGNORE_PLAYER) == nullptr);
        CHECK(find_last_call(natives::hash::SET_ENTITY_PROOFS) == nullptr);
        CHECK(find_last_call(natives::hash::SET_ENTITY_HEALTH) == nullptr);
        CHECK(find_last_call(natives::hash::SET_ENTITY_MAX_HEALTH) == nullptr);
        CHECK(find_last_call(natives::hash::SET_PED_CAN_RAGDOLL) == nullptr);
        CHECK(find_last_call(natives::hash::CLEAR_PED_BLOOD_DAMAGE) == nullptr);
        CHECK(find_last_call(natives::hash::FORCE_SET_PED_ARMOUR_ON_BODY_PART) == nullptr);
        constexpr uint64_t kMisnamedSetPedArmour = 0x344739AAF8F29535ULL;
        CHECK(find_last_call(kMisnamedSetPedArmour) == nullptr);

        // Steady ticks must not re-apply invincibility or touch action mode.
        mock.calls.clear();
        trainer.on_script_tick(0.016);
        trainer.on_script_tick(0.016);
        CHECK(find_last_call(natives::hash::SET_PLAYER_INVINCIBLE) == nullptr);
        CHECK(find_last_call(natives::hash::SET_ENTITY_INVINCIBLE) == nullptr);
        CHECK(find_last_call(natives::hash::SET_PED_USING_ACTION_MODE) == nullptr);
        CHECK(find_last_call(natives::hash::SET_ENTITY_PROOFS) == nullptr);
        CHECK(mock.action_mode == false);
    }

    // A ragdoll from a protected fall clears only the action mode raised by that fall.
    {
        mock.falling = true;
        trainer.on_script_tick(0.016);
        mock.falling = false;
        mock.ragdoll = true;
        mock.action_mode = true;
        trainer.on_script_tick(0.016);
        mock.calls.clear();
        mock.ragdoll = false;
        trainer.on_script_tick(0.016);
        const auto* clear_action = find_last_call(natives::hash::SET_PED_USING_ACTION_MODE);
        CHECK(clear_action != nullptr && clear_action->arg_count == 4u &&
              clear_action->args[0] == mock.ped.lo && clear_action->args[1] == mock.ped.hi &&
              clear_action->args[2] == 0u && static_cast<int32_t>(clear_action->args[3]) == -1);
        CHECK(!mock.action_mode && find_last_call(natives::hash::SET_ENTITY_INVINCIBLE) == nullptr);
        mock.action_mode = true;
        trainer.on_script_tick(0.016);
        mock.falling = true;
        trainer.on_script_tick(0.016);
        mock.falling = false;
        mock.ragdoll = true;
        trainer.on_script_tick(0.016);
        mock.calls.clear();
        mock.ragdoll = false;
        trainer.on_script_tick(0.016);
        CHECK(mock.action_mode && find_last_call(natives::hash::SET_PED_USING_ACTION_MODE) == nullptr);
        mock.action_mode = false;
    }

    // Toggle-off drops invincibility and the combat/action latch, then stays quiet.
    {
        mock.action_mode = true;
        mock.calls.clear();
        MenuPage self_page = trainer.build_page("self");
        const MenuRow* god = find_row(self_page, "God Mode");
        CHECK(god != nullptr && god->on_toggle);
        god->on_toggle(false);
        trainer.on_script_tick(0.016);

        int pinv_at = -1;
        int einv_at = -1;
        int action_at = -1;
        int pinv_n = 0;
        int einv_n = 0;
        int action_n = 0;
        for (int i = 0; i < static_cast<int>(mock.calls.size()); ++i) {
            const auto& c = mock.calls[static_cast<std::size_t>(i)];
            if (c.hash == natives::hash::SET_PLAYER_INVINCIBLE) {
                pinv_at = i;
                ++pinv_n;
            } else if (c.hash == natives::hash::SET_ENTITY_INVINCIBLE) {
                einv_at = i;
                ++einv_n;
            } else if (c.hash == natives::hash::SET_PED_USING_ACTION_MODE) {
                action_at = i;
                ++action_n;
            }
        }
        CHECK(pinv_n == 1 && einv_n == 1 && action_n == 1);
        CHECK(pinv_at >= 0 && einv_at > pinv_at && action_at > einv_at);
        const auto* c_pinv = find_last_call(natives::hash::SET_PLAYER_INVINCIBLE);
        CHECK(c_pinv != nullptr && c_pinv->arg_count == 2u &&
              static_cast<int32_t>(c_pinv->args[0]) == mock.player_id && c_pinv->args[1] == 0u);
        const auto* c_einv = find_last_call(natives::hash::SET_ENTITY_INVINCIBLE);
        CHECK(c_einv != nullptr && c_einv->arg_count == 3u &&
              c_einv->args[0] == mock.ped.lo && c_einv->args[1] == mock.ped.hi && c_einv->args[2] == 0u);
        const auto* c_act = find_last_call(natives::hash::SET_PED_USING_ACTION_MODE);
        CHECK(c_act != nullptr && c_act->arg_count == 4u &&
              c_act->args[0] == mock.ped.lo && c_act->args[1] == mock.ped.hi &&
              c_act->args[2] == 0u && static_cast<int32_t>(c_act->args[3]) == -1);
        CHECK(mock.action_mode == false);
        CHECK(find_last_call(natives::hash::SET_ENTITY_PROOFS) == nullptr);
        CHECK(find_last_call(natives::hash::SET_ENTITY_HEALTH) == nullptr);
        CHECK(find_last_call(natives::hash::SET_PED_CAN_RAGDOLL) == nullptr);

        mock.calls.clear();
        trainer.on_script_tick(0.016);
        CHECK(find_last_call(natives::hash::SET_PLAYER_INVINCIBLE) == nullptr);
        CHECK(find_last_call(natives::hash::SET_ENTITY_INVINCIBLE) == nullptr);
        CHECK(find_last_call(natives::hash::SET_PED_USING_ACTION_MODE) == nullptr);

        mock.action_mode = false;
        god->on_toggle(true);
        trainer.on_script_tick(0.016);
    }

    // 3. Real 6-Zone Body Armour + exact 7-cell ENTITY::SET_ENTITY_HEALTH (never calls misnamed SET_PED_ARMOUR).
    {
        mock.calls.clear();
        MenuPage self_page = trainer.build_page("self");
        const MenuRow* heal = find_row(self_page, "Heal & Full Armor");
        CHECK(heal != nullptr && heal->on_activate);
        heal->on_activate();
        trainer.on_script_tick(0.016);

        constexpr uint64_t kMisnamedSetPedArmourHash = 0x344739AAF8F29535ULL;
        CHECK(find_last_call(kMisnamedSetPedArmourHash) == nullptr);

        const auto* c_hp = find_last_call(natives::hash::SET_ENTITY_HEALTH);
        CHECK(c_hp != nullptr);
        if (c_hp) {
            CHECK(c_hp->arg_count == 7u);
            CHECK(c_hp->args[0] == mock.ped.lo);
            CHECK(c_hp->args[1] == mock.ped.hi);
            CHECK(static_cast<int32_t>(c_hp->args[2]) == 250);
            CHECK(c_hp->args[3] == 0u && c_hp->args[4] == 0u);
            CHECK(c_hp->args[5] == 0u && c_hp->args[6] == 0u);
        }

        int armour_zone_calls = 0;
        uint32_t seen_zones_mask = 0u;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::FORCE_SET_PED_ARMOUR_ON_BODY_PART) {
                ++armour_zone_calls;
                CHECK(c.arg_count == 5u);
                CHECK(c.args[0] == mock.ped.lo && c.args[1] == mock.ped.hi);
                float val = 0.0f;
                const uint32_t bits = static_cast<uint32_t>(c.args[2]);
                std::memcpy(&val, &bits, sizeof(val));
                CHECK(approx_eq(val, 50.0f));
                const int32_t zone = static_cast<int32_t>(c.args[3]);
                CHECK(zone >= 0 && zone < 6);
                if (zone >= 0 && zone < 6) {
                    seen_zones_mask |= (1u << static_cast<uint32_t>(zone));
                }
                CHECK(c.args[4] == 0u); // dmgMode = false
            }
        }
        CHECK(armour_zone_calls == 6);
        CHECK(seen_zones_mask == 0x3Fu);
        const auto* c_tot_armour = find_last_call(natives::hash::GET_PED_TOTAL_ARMOUR);
        CHECK(c_tot_armour != nullptr && c_tot_armour->arg_count == 2u &&
              c_tot_armour->args[0] == mock.ped.lo && c_tot_armour->args[1] == mock.ped.hi);
    }

    // 4. 3-cell ENTITY::GET_ENTITY_VELOCITY (Entity 16B + boneIdx=-1) & 4-cell TASK::CLEAR_PED_TASKS_IMMEDIATELY.
    {
        mock.calls.clear();
        MenuPage veh_page = trainer.build_page("vehicle");
        const MenuRow* boost = find_row(veh_page, "Speed Boost Now");
        const MenuRow* del_veh = find_row(veh_page, "Delete Current Vehicle");
        CHECK(boost != nullptr && boost->on_activate);
        CHECK(del_veh != nullptr && del_veh->on_activate);
        boost->on_activate();
        del_veh->on_activate();
        trainer.on_script_tick(0.016);

        const auto* c_get_vel = find_last_call(natives::hash::GET_ENTITY_VELOCITY);
        CHECK(c_get_vel != nullptr);
        if (c_get_vel) {
            CHECK(c_get_vel->arg_count == 3u);
            CHECK(c_get_vel->args[0] == mock.veh.lo);
            CHECK(c_get_vel->args[1] == mock.veh.hi);
            CHECK(static_cast<int32_t>(c_get_vel->args[2]) == -1);
        }

        const auto* c_clr_tasks = find_last_call(natives::hash::CLEAR_PED_TASKS_IMMEDIATELY);
        CHECK(c_clr_tasks != nullptr);
        if (c_clr_tasks) {
            CHECK(c_clr_tasks->arg_count == 4u);
            CHECK(c_clr_tasks->args[0] == mock.ped.lo);
            CHECK(c_clr_tasks->args[1] == mock.ped.hi);
            CHECK(c_clr_tasks->args[2] == 0u);
            CHECK(c_clr_tasks->args[3] == 1u);
        }
        constexpr uint64_t kWrongClearTasksHash = 0x8A0947B3918CD635ULL;
        CHECK(find_last_call(kWrongClearTasksHash) == nullptr);
    }

    // 4b. VI 1.0.2.1 VEHICLE:: ABI Verification:
    //     - Normalized [0.0f..1.0f] Engine / Body / Petrol Tank Health (NEVER 1000.0f!)
    //     - Normalized [0.0f..1.0f] Exterior & Interior Dirt Level (NEVER 15.0f!)
    //     - SET_VEHICLE_LIGHTS only receives 1 (Off) or 2 (On) (NEVER 0 or >= 3!)
    //     - 4-cell SET_VEHICLE_FORWARD_SPEED (+0x18 BOOL) & 5-cell SET_VEHICLE_ON_GROUND_PROPERLY
    //     - Verified Nitrous & Multi-Tank Fuel controls, real SET_VEHICLE_BURNOUT hash,
    //       and NEVER calling misnamed IS_VEHICLE_EXTRA_TURNED_ON or stubbed door lock natives.
    {
        auto unpack_f32 = [](uint64_t cell) noexcept -> float {
            float v = 0.0f;
            const uint32_t bits = static_cast<uint32_t>(cell);
            std::memcpy(&v, &bits, sizeof(v));
            return v;
        };

        mock.calls.clear();
        mock.veh_has_nitrous = false;
        mock.veh_on_all_wheels = false;
        mock.veh_speed = 0.5f;

        MenuPage veh_page = trainer.build_page("vehicle");
        MenuPage extras_page = trainer.build_page("veh_extras");

        // (a) Repair & Wash Now -> normalized 1.0f (NOT 1000.0f) to ENGINE/BODY/PETROL_TANK_HEALTH
        const MenuRow* repair_row = find_row(veh_page, "Repair & Wash Now");
        CHECK(repair_row != nullptr && repair_row->on_activate);
        if (repair_row && repair_row->on_activate) {
            repair_row->on_activate();
        }
        trainer.on_script_tick(0.016);

        const auto* c_eng = find_last_call(natives::hash::SET_VEHICLE_ENGINE_HEALTH);
        const auto* c_body = find_last_call(natives::hash::SET_VEHICLE_BODY_HEALTH);
        const auto* c_tank = find_last_call(natives::hash::SET_VEHICLE_PETROL_TANK_HEALTH);
        CHECK(c_eng != nullptr && c_eng->arg_count == 3u &&
              c_eng->args[0] == mock.veh.lo && c_eng->args[1] == mock.veh.hi &&
              approx_eq(unpack_f32(c_eng->args[2]), 1.0f));
        CHECK(c_body != nullptr && c_body->arg_count == 3u &&
              c_body->args[0] == mock.veh.lo && c_body->args[1] == mock.veh.hi &&
              approx_eq(unpack_f32(c_body->args[2]), 1.0f));
        CHECK(c_tank != nullptr && c_tank->arg_count == 3u &&
              c_tank->args[0] == mock.veh.lo && c_tank->args[1] == mock.veh.hi &&
              approx_eq(unpack_f32(c_tank->args[2]), 1.0f));

        // Also test Engine Health slider clamp [0.0f..1.0f] against legacy 1000.0f / negative / NaN.
        const MenuRow* eng_slider = find_row(extras_page, "Engine Health");
        CHECK(eng_slider != nullptr && eng_slider->kind == RowKind::FloatSlider);
        CHECK(approx_eq(eng_slider->float_min, 0.0f) && approx_eq(eng_slider->float_max, 1.0f));
        mock.calls.clear();
        if (eng_slider && eng_slider->on_float) {
            eng_slider->on_float(1000.0f);
            eng_slider->on_float(-5.0f);
            eng_slider->on_float(std::numeric_limits<float>::quiet_NaN());
            eng_slider->on_float(0.65f);
        }
        trainer.on_script_tick(0.016);
        int eng_slider_calls = 0;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_VEHICLE_ENGINE_HEALTH) {
                ++eng_slider_calls;
                CHECK(c.arg_count == 3u);
                const float hv = unpack_f32(c.args[2]);
                CHECK(std::isfinite(hv) && hv >= 0.0f && hv <= 1.0f);
            }
        }
        CHECK(eng_slider_calls == 4);

        // Auto-Repair & Vehicle God Mode pass 1.0f health + verified protection flags.
        mock.calls.clear();
        const MenuRow* vgod_row = find_row(veh_page, "Vehicle God Mode");
        const MenuRow* arep_row = find_row(veh_page, "Auto-Repair Vehicle");
        CHECK(vgod_row != nullptr && vgod_row->on_toggle);
        CHECK(arep_row != nullptr && arep_row->on_toggle);
        vgod_row->on_toggle(true);
        arep_row->on_toggle(true);
        for (int i = 0; i < 6; ++i) {
            trainer.on_script_tick(0.20); // >= 1.0s triggers periodic auto-repair
        }
        const auto* c_strong = find_last_call(natives::hash::SET_VEHICLE_STRONG);
        const auto* c_visdmg = find_last_call(natives::hash::SET_VEHICLE_CAN_BE_VISIBLY_DAMAGED);
        const auto* c_deform = find_last_call(natives::hash::SET_VEHICLE_DEFORMATION_DISABLED);
        const auto* c_shield = find_last_call(natives::hash::SHIELD_VEHICLE_PROOFS);
        CHECK(c_strong != nullptr && c_strong->arg_count == 3u && c_strong->args[2] == 1u);
        CHECK(c_visdmg != nullptr && c_visdmg->arg_count == 3u && c_visdmg->args[2] == 0u);
        CHECK(c_deform != nullptr && c_deform->arg_count == 3u && c_deform->args[2] == 1u);
        CHECK(c_shield != nullptr && c_shield->arg_count == 3u && c_shield->args[2] == 0u); // inverted!
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_VEHICLE_ENGINE_HEALTH ||
                c.hash == natives::hash::SET_VEHICLE_BODY_HEALTH ||
                c.hash == natives::hash::SET_VEHICLE_PETROL_TANK_HEALTH) {
                CHECK(approx_eq(unpack_f32(c.args[2]), 1.0f));
            }
        }
        vgod_row->on_toggle(false);
        arep_row->on_toggle(false);
        trainer.on_script_tick(0.016);

        // (b) Dirt Level strictly clamped [0.0f..1.0f] (never V 15.0f!)
        mock.calls.clear();
        const MenuRow* ext_dirt = find_row(extras_page, "Exterior Dirt Level");
        const MenuRow* int_dirt = find_row(extras_page, "Interior Dirt Level");
        const MenuRow* max_dirt = find_row(extras_page, "Max Dirt (Exterior + Interior)");
        const MenuRow* clean_dirt = find_row(extras_page, "Deep Wash (Exterior + Interior)");
        CHECK(ext_dirt != nullptr && approx_eq(ext_dirt->float_min, 0.0f) && approx_eq(ext_dirt->float_max, 1.0f));
        CHECK(int_dirt != nullptr && approx_eq(int_dirt->float_min, 0.0f) && approx_eq(int_dirt->float_max, 1.0f));
        CHECK(max_dirt != nullptr && clean_dirt != nullptr);
        if (ext_dirt && ext_dirt->on_float) {
            ext_dirt->on_float(-2.0f);
            ext_dirt->on_float(0.45f);
            ext_dirt->on_float(15.0f);
            ext_dirt->on_float(std::numeric_limits<float>::quiet_NaN());
        }
        if (int_dirt && int_dirt->on_float) {
            int_dirt->on_float(-1.0f);
            int_dirt->on_float(15.0f);
        }
        if (max_dirt && max_dirt->on_activate) max_dirt->on_activate();
        if (clean_dirt && clean_dirt->on_activate) clean_dirt->on_activate();
        trainer.on_script_tick(0.016);

        int ext_dirt_calls = 0;
        int int_dirt_calls = 0;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_VEHICLE_DIRT_LEVEL) {
                ++ext_dirt_calls;
                CHECK(c.arg_count == 3u);
                const float dv = unpack_f32(c.args[2]);
                CHECK(std::isfinite(dv) && dv >= 0.0f && dv <= 1.0f);
            } else if (c.hash == natives::hash::SET_INTERIOR_DIRT_LEVEL) {
                ++int_dirt_calls;
                CHECK(c.arg_count == 3u);
                const float dv = unpack_f32(c.args[2]);
                CHECK(std::isfinite(dv) && dv >= 0.0f && dv <= 1.0f);
            }
        }
        CHECK(ext_dirt_calls == 5);
        CHECK(int_dirt_calls == 3);

        const auto check_wash = [&]() {
            for (const auto hash : {natives::hash::RESET_ALL_VEHICLE_DIRT,
                                    natives::hash::WASH_DECALS_FROM_VEHICLE,
                                    natives::hash::REMOVE_DECALS_FROM_VEHICLE}) {
                const auto* call = find_last_call(hash);
                const bool wash = hash == natives::hash::WASH_DECALS_FROM_VEHICLE;
                CHECK(call && call->arg_count == (wash ? 3u : 2u) &&
                      call->args[0] == mock.veh.lo && call->args[1] == mock.veh.hi &&
                      (!wash || unpack_f32(call->args[2]) == 1.0f));
            }
        };
        check_wash();
        const auto* auto_clean = find_row(veh_page, "Auto-Clean");
        CHECK(auto_clean && auto_clean->on_toggle);
        auto_clean->on_toggle(true);
        arep_row->on_toggle(true);
        const auto original_vehicle = mock.veh;
        for (int frame = 0; frame < 4; ++frame) {
            mock.calls.clear();
            trainer.on_script_tick(0.20);
            check_wash();
        }
        mock.calls.clear();
        mock.in_vehicle = false;
        trainer.on_script_tick(0.016);
        CHECK(!find_last_call(natives::hash::RESET_ALL_VEHICLE_DIRT));
        mock.in_vehicle = true;
        mock.veh.lo += 1u;
        trainer.on_script_tick(0.016);
        check_wash();
        max_dirt->on_activate();
        mock.calls.clear();
        trainer.on_script_tick(0.016);
        CHECK(!find_last_call(natives::hash::REMOVE_DECALS_FROM_VEHICLE));
        mock.veh = original_vehicle;
        arep_row->on_toggle(false);

        // (c) SET_VEHICLE_LIGHTS: Off=1, On=2 (NEVER 0 or >= 3!)
        mock.calls.clear();
        const MenuRow* hl_main = find_row(veh_page, "Headlights");
        const MenuRow* hl_ext = find_row(extras_page, "Headlights Mode");
        CHECK(hl_main != nullptr && hl_main->choices.size() == 2u &&
              hl_main->choices[0] == "Off" && hl_main->choices[1] == "On");
        CHECK(hl_ext != nullptr && hl_ext->choices.size() == 2u &&
              hl_ext->choices[0] == "Off" && hl_ext->choices[1] == "On");
        if (hl_main && hl_main->on_choice) {
            hl_main->on_choice(0);  // Off -> 1
            hl_main->on_choice(1);  // On -> 2
            hl_main->on_choice(3);  // Out-of-range -> clamped to 2, NEVER 3
            hl_main->on_choice(-1); // Out-of-range -> clamped to 1, NEVER 0
        }
        if (hl_ext && hl_ext->on_choice) {
            hl_ext->on_choice(0);
            hl_ext->on_choice(1);
        }
        trainer.on_script_tick(0.016);

        std::vector<int32_t> light_modes;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_VEHICLE_LIGHTS) {
                CHECK(c.arg_count == 3u);
                CHECK(c.args[0] == mock.veh.lo && c.args[1] == mock.veh.hi);
                const int32_t m = static_cast<int32_t>(c.args[2]);
                CHECK(m == 1 || m == 2);
                light_modes.push_back(m);
            }
        }
        CHECK(light_modes.size() == 6u);
        if (light_modes.size() == 6u) {
            CHECK(light_modes[0] == 1 && light_modes[1] == 2 &&
                  light_modes[2] == 2 && light_modes[3] == 1 &&
                  light_modes[4] == 1 && light_modes[5] == 2);
        }

        // (d) 4-cell SET_VEHICLE_FORWARD_SPEED (+0x18 BOOL) & 5-cell SET_VEHICLE_ON_GROUND_PROPERLY
        mock.calls.clear();
        const MenuRow* boost_row = find_row(veh_page, "Speed Boost Now");
        const MenuRow* stop_row = find_row(veh_page, "Instant Stop Vehicle");
        const MenuRow* flip_row = find_row(veh_page, "Flip Upright Now");
        const MenuRow* auto_flip_row = find_row(veh_page, "Auto-Flip Upright");
        CHECK(boost_row != nullptr && stop_row != nullptr && flip_row != nullptr && auto_flip_row != nullptr);
        boost_row->on_activate();
        stop_row->on_activate();
        flip_row->on_activate();
        auto_flip_row->on_toggle(true);
        trainer.on_script_tick(0.20);
        trainer.on_script_tick(0.20); // >= 0.35s triggers Auto-Flip
        auto_flip_row->on_toggle(false);
        trainer.on_script_tick(0.016);

        int fwd_speed_calls = 0;
        int on_ground_calls = 0;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_VEHICLE_FORWARD_SPEED) {
                ++fwd_speed_calls;
                CHECK(c.arg_count == 4u);
                CHECK(c.args[0] == mock.veh.lo && c.args[1] == mock.veh.hi);
                CHECK(std::isfinite(unpack_f32(c.args[2])) && unpack_f32(c.args[2]) >= 0.0f);
                CHECK(c.args[3] == 0u); // +0x18 BOOL bFlag
            } else if (c.hash == natives::hash::SET_VEHICLE_ON_GROUND_PROPERLY) {
                ++on_ground_calls;
                CHECK(c.arg_count == 5u);
                CHECK(c.args[0] == mock.veh.lo && c.args[1] == mock.veh.hi);
                CHECK(c.args[2] == 0u); // +0x10 BOOL b1
                CHECK(c.args[3] == 0u); // +0x18 i32 nFlags
                CHECK(c.args[4] == 0u); // +0x20 BOOL b3
            }
        }
        CHECK(fwd_speed_calls == 2);
        CHECK(on_ground_calls == 2);

        // (e) Powertrain Nitrous & Fuel Controls + Burnout hash + Doors (never misnamed IS_VEHICLE_EXTRA_TURNED_ON)
        mock.calls.clear();
        mock.veh_has_nitrous = false;
        const MenuRow* refill_nf = find_row(veh_page, "Refill Nitrous & Fuel");
        const MenuRow* inf_nos = find_row(veh_page, "Infinite Nitrous");
        const MenuRow* inf_fuel = find_row(veh_page, "Infinite Fuel");
        const MenuRow* burnout_row = find_row(veh_page, "Burnout Mode");
        const MenuRow* top_spd_row = find_row(veh_page, "Top Speed Multiplier");
        const MenuRow* inspect_nf = find_row(extras_page, "Inspect Fuel & Nitrous");
        const MenuRow* inspect_doors = find_row(extras_page, "Inspect Vehicle Doors (0..5)");
        CHECK(refill_nf != nullptr && inf_nos != nullptr && inf_fuel != nullptr);
        CHECK(burnout_row != nullptr && top_spd_row != nullptr);
        CHECK(inspect_nf != nullptr && inspect_doors != nullptr);
        CHECK(find_row(extras_page, "Inspect Active Vehicle Extras") == nullptr);

        refill_nf->on_activate();
        inf_nos->on_toggle(true);
        inf_fuel->on_toggle(true);
        burnout_row->on_toggle(true);
        top_spd_row->on_float(1.50f);
        inspect_nf->on_activate();
        inspect_doors->on_activate();
        trainer.on_script_tick(0.016);

        const auto* c_ov_nos = find_last_call(natives::hash::OVERRIDE_NITROUS_CAPACITY);
        const auto* c_set_nos = find_last_call(natives::hash::SET_NITROUS_LEVEL);
        const auto* c_set_fuel = find_last_call(natives::hash::SET_PETROL_LEVEL_FRACTION);
        const auto* c_min_fuel = find_last_call(natives::hash::SET_MIN_PETROL_LEVEL_FRACTION);
        const auto* c_get_fuel = find_last_call(natives::hash::GET_VEHICLE_PETROL_CAPACITY_AND_LEVEL);
        const auto* c_burnout = find_last_call(natives::hash::SET_VEHICLE_BURNOUT);
        const auto* c_top_spd = find_last_call(natives::hash::MODIFY_VEHICLE_TOP_SPEED);
        const auto* c_cheat_pow = find_last_call(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE);
        const auto* c_ndoors = find_last_call(natives::hash::GET_NUMBER_OF_VEHICLE_DOORS);

        CHECK(c_ov_nos != nullptr && c_ov_nos->arg_count == 3u && approx_eq(unpack_f32(c_ov_nos->args[2]), 100.0f));
        CHECK(c_set_nos != nullptr && c_set_nos->arg_count == 3u && approx_eq(unpack_f32(c_set_nos->args[2]), 1.0f));
        CHECK(c_set_fuel != nullptr && c_set_fuel->arg_count == 3u && approx_eq(unpack_f32(c_set_fuel->args[2]), 1.0f));
        CHECK(c_min_fuel != nullptr && c_min_fuel->arg_count == 3u && approx_eq(unpack_f32(c_min_fuel->args[2]), 1.0f));
        CHECK(c_get_fuel != nullptr && c_get_fuel->arg_count == 4u && c_get_fuel->args[2] != 0u && c_get_fuel->args[3] != 0u);
        CHECK(c_burnout != nullptr && c_burnout->arg_count == 3u && c_burnout->args[2] == 1u);
        CHECK(c_top_spd != nullptr && c_top_spd->arg_count == 3u && approx_eq(unpack_f32(c_top_spd->args[2]), 50.0f));
        CHECK(c_cheat_pow != nullptr && c_cheat_pow->arg_count == 3u && approx_eq(unpack_f32(c_cheat_pow->args[2]), 0.0f));
        CHECK(c_ndoors != nullptr && c_ndoors->arg_count == 2u);

        // Forbidden misnamed / stubbed VEHICLE:: hashes must NEVER be called.
        constexpr uint64_t kMisnamedExtraTurnedOn = 0xDAE82BAE3137EEBDULL;
        constexpr uint64_t kWrongBurnoutCommandeer = 0x59D3075D3CDA5945ULL;
        constexpr uint64_t kStubbedDoorsLockedAll = 0x56B70723DC7E6882ULL;
        constexpr uint64_t kStubbedDoorsLockedPlayer = 0x047290F0CA65715EULL;
        CHECK(find_last_call(kMisnamedExtraTurnedOn) == nullptr);
        CHECK(find_last_call(kWrongBurnoutCommandeer) == nullptr);
        CHECK(find_last_call(kStubbedDoorsLockedAll) == nullptr);
        CHECK(find_last_call(kStubbedDoorsLockedPlayer) == nullptr);

        // Clean up toggles so subsequent sections start neutral.
        inf_nos->on_toggle(false);
        inf_fuel->on_toggle(false);
        burnout_row->on_toggle(false);
        top_spd_row->on_float(1.0f);
        trainer.on_script_tick(0.016);

        const auto* c_min_fuel_off = find_last_call(natives::hash::SET_MIN_PETROL_LEVEL_FRACTION);
        CHECK(c_min_fuel_off != nullptr && approx_eq(unpack_f32(c_min_fuel_off->args[2]), 0.0f));
        const auto* c_top_spd_off = find_last_call(natives::hash::MODIFY_VEHICLE_TOP_SPEED);
        CHECK(c_top_spd_off != nullptr && approx_eq(unpack_f32(c_top_spd_off->args[2]), 0.0f));
        const auto* c_cheat_pow_off = find_last_call(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE);
        CHECK(c_cheat_pow_off != nullptr && approx_eq(unpack_f32(c_cheat_pow_off->args[2]), 0.0f));
    }

    // 5. Waypoint teleport (MAP::IS_WAYPOINT_ACTIVE + MAP::_GET_WAYPOINT_COORDS),
    //    16-byte aligned Ground-Z probe, and STREAMING::LOAD_SCENE_START_SPHERE / IS_LOAD_SCENE_LOADED /
    //    LOAD_SCENE_STOP (0x63C1863CA574FEE6, NEVER misnamed NEW_LOAD_SCENE_STOP 0x0027EED4D15D9B32).
    {
        auto unpack_vec3 = [](uint64_t lo, uint64_t hi) noexcept -> vise::Vec3 {
            float x = 0.0f, y = 0.0f, z = 0.0f;
            const uint32_t bx = static_cast<uint32_t>(lo & 0xFFFFFFFFu);
            const uint32_t by = static_cast<uint32_t>(lo >> 32u);
            const uint32_t bz = static_cast<uint32_t>(hi & 0xFFFFFFFFu);
            std::memcpy(&x, &bx, sizeof(x));
            std::memcpy(&y, &by, sizeof(y));
            std::memcpy(&z, &bz, sizeof(z));
            return {x, y, z};
        };

        mock.calls.clear();
        trainer.trigger_quick_waypoint();
        // Advance through load-scene wait, 3 ground/collision samples (>= 0.2s), and settle (>= 0.15s).
        for (int i = 0; i < 10; ++i) {
            trainer.on_script_tick(0.08);
        }

        constexpr uint64_t kMisnamedNewLoadSceneStop = 0x0027EED4D15D9B32ULL;
        constexpr uint64_t kRemovedGetFirstBlipInfoId = 0x1BEDE233E6CD2A1FULL;
        CHECK(find_last_call(kMisnamedNewLoadSceneStop) == nullptr);
        CHECK(find_last_call(kRemovedGetFirstBlipInfoId) == nullptr);

        const auto* c_wp_active = find_last_call(natives::hash::IS_WAYPOINT_ACTIVE);
        CHECK(c_wp_active != nullptr && c_wp_active->arg_count == 0u);
        const auto* c_wp_coords = find_last_call(natives::hash::GET_WAYPOINT_COORDS);
        CHECK(c_wp_coords != nullptr && c_wp_coords->arg_count == 0u);

        const auto* c_sw = find_last_call(natives::hash::IS_PLAYER_SWITCH_IN_PROGRESS);
        CHECK(c_sw != nullptr && c_sw->arg_count == 0u);

        const auto* c_focus = find_last_call(natives::hash::SET_FOCUS_POS_AND_VEL);
        CHECK(c_focus != nullptr && c_focus->arg_count == 4u);
        if (c_focus) {
            const vise::Vec3 fp = unpack_vec3(c_focus->args[0], c_focus->args[1]);
            const vise::Vec3 fv = unpack_vec3(c_focus->args[2], c_focus->args[3]);
            CHECK(approx_eq(fp.x, 500.0f) && approx_eq(fp.y, -600.0f) && approx_eq(fp.z, 200.0f));
            CHECK(approx_eq(fv.x, 0.0f) && approx_eq(fv.y, 0.0f) && approx_eq(fv.z, 0.0f));
        }

        const auto* c_col = find_last_call(natives::hash::REQUEST_COLLISION_AT_COORD);
        CHECK(c_col != nullptr && c_col->arg_count == 2u);

        const auto* c_ls_start = find_last_call(natives::hash::LOAD_SCENE_START_SPHERE);
        CHECK(c_ls_start != nullptr && c_ls_start->arg_count == 4u);
        if (c_ls_start) {
            const vise::Vec3 lp = unpack_vec3(c_ls_start->args[0], c_ls_start->args[1]);
            float radius = 0.0f;
            const uint32_t rbits = static_cast<uint32_t>(c_ls_start->args[2]);
            std::memcpy(&radius, &rbits, sizeof(radius));
            CHECK(approx_eq(lp.x, 500.0f) && approx_eq(lp.y, -600.0f));
            CHECK(approx_eq(radius, 60.0f));
            CHECK(static_cast<int32_t>(c_ls_start->args[3]) == 0);
        }

        const auto* c_ls_loaded = find_last_call(natives::hash::IS_LOAD_SCENE_LOADED);
        CHECK(c_ls_loaded != nullptr && c_ls_loaded->arg_count == 0u);

        const auto* c_ls_stop = find_last_call(natives::hash::LOAD_SCENE_STOP);
        CHECK(c_ls_stop != nullptr && c_ls_stop->arg_count == 0u);
        CHECK(!mock.load_scene_active);

        const auto* c_clr_focus = find_last_call(natives::hash::CLEAR_FOCUS);
        CHECK(c_clr_focus != nullptr && c_clr_focus->arg_count == 0u);

        const auto* c_freeze = find_last_call(natives::hash::FREEZE_ENTITY_POSITION);
        CHECK(c_freeze != nullptr && c_freeze->arg_count == 3u && c_freeze->args[2] == 0u);

        const auto* c_gz = find_last_call(natives::hash::GET_GROUND_Z_AND_NORMAL);
        CHECK(c_gz != nullptr);
        if (c_gz) {
            CHECK(c_gz->arg_count == 4u);
            CHECK(c_gz->args[2] != 0u); // float* outZ
            CHECK(c_gz->args[3] == 0u || (c_gz->args[3] & 15u) == 0u); // alignas(16) outNormal or nullptr
        }
    }

    // 5b. Freecam / Script Camera ABI (CAMERA::CREATE_CAMERA_WITH_PARAMS, CREATE_CAMERA fallback
    //     with DEFAULT_ANIMATED_CAMERA=0x397ED48C, 4-cell SET_CAM_COORD, 5-cell SET_CAM_ROT in RADIANS,
    //     SET_CAM_FOV in DEGREES, 6-cell RENDER_SCRIPT_CAMS, 2-cell DESTROY_CAM).
    {
        auto unpack_vec3 = [](uint64_t lo, uint64_t hi) noexcept -> vise::Vec3 {
            float x = 0.0f, y = 0.0f, z = 0.0f;
            const uint32_t bx = static_cast<uint32_t>(lo & 0xFFFFFFFFu);
            const uint32_t by = static_cast<uint32_t>(lo >> 32u);
            const uint32_t bz = static_cast<uint32_t>(hi & 0xFFFFFFFFu);
            std::memcpy(&x, &bx, sizeof(x));
            std::memcpy(&y, &by, sizeof(y));
            std::memcpy(&z, &bz, sizeof(z));
            return {x, y, z};
        };

        // Path A: CREATE_CAMERA_WITH_PARAMS succeeds
        mock.calls.clear();
        mock.fail_create_camera_with_params = false;
        MenuPage cam_page = trainer.build_page("camera");
        const MenuRow* fc_row = find_row(cam_page, "Freecam");
        const MenuRow* fov_row = find_row(cam_page, "Freecam FOV");
        CHECK(fc_row != nullptr && fc_row->on_toggle);
        CHECK(fov_row != nullptr && fov_row->on_float);

        fc_row->on_toggle(true);
        trainer.on_script_tick(0.016);
        const int32_t created_cam = mock.active_cam_handle;
        CHECK(created_cam >= 0);

        const auto* c_create_p = find_last_call(natives::hash::CREATE_CAMERA_WITH_PARAMS);
        CHECK(c_create_p != nullptr && c_create_p->arg_count == 8u);
        if (c_create_p) {
            CHECK(static_cast<uint32_t>(c_create_p->args[0]) == 0x019286A9u); // DEFAULT_SCRIPTED_CAMERA
            const vise::Vec3 rot = unpack_vec3(c_create_p->args[3], c_create_p->args[4]);
            CHECK(approx_eq(rot.x, -0.25f) && approx_eq(rot.y, 0.0f) && approx_eq(rot.z, 1.25f));
            float fov_deg = 0.0f;
            const uint32_t fbits = static_cast<uint32_t>(c_create_p->args[5]);
            std::memcpy(&fov_deg, &fbits, sizeof(fov_deg));
            CHECK(approx_eq(fov_deg, 60.0f));
            CHECK(c_create_p->args[6] == 1u);
            CHECK(static_cast<int32_t>(c_create_p->args[7]) == 2);
        }

        const auto* c_coord = find_last_call(natives::hash::SET_CAM_COORD);
        CHECK(c_coord != nullptr && c_coord->arg_count == 4u);
        if (c_coord) {
            CHECK(static_cast<int32_t>(c_coord->args[0]) == created_cam);
            const vise::Vec3 pos = unpack_vec3(c_coord->args[1], c_coord->args[2]);
            CHECK(approx_eq(pos.x, -10.0f) && approx_eq(pos.y, 20.0f) && approx_eq(pos.z, 30.0f));
            CHECK(c_coord->args[3] == 0u); // +0x18 BOOL bSetDirtyFlag
        }

        const auto* c_rot = find_last_call(natives::hash::SET_CAM_ROT);
        CHECK(c_rot != nullptr && c_rot->arg_count == 5u);
        if (c_rot) {
            CHECK(static_cast<int32_t>(c_rot->args[0]) == created_cam);
            const vise::Vec3 rot = unpack_vec3(c_rot->args[1], c_rot->args[2]);
            // Must remain in RADIANS (NOT scaled by 180/pi).
            CHECK(approx_eq(rot.x, -0.25f) && approx_eq(rot.y, 0.0f) && approx_eq(rot.z, 1.25f));
            CHECK(static_cast<int32_t>(c_rot->args[3]) == 2); // +0x18 i32 rotOrder
            CHECK(c_rot->args[4] == 0u);                      // +0x20 BOOL bSetDirtyFlag
        }

        const auto* c_rcam = find_last_call(natives::hash::RENDER_SCRIPT_CAMS);
        CHECK(c_rcam != nullptr && c_rcam->arg_count == 6u && c_rcam->args[0] == 1u);

        // Adjust FOV -> verifies 2-cell SET_CAM_FOV in DEGREES
        fov_row->on_float(84.0f);
        trainer.on_script_tick(0.016);
        const auto* c_fov = find_last_call(natives::hash::SET_CAM_FOV);
        CHECK(c_fov != nullptr && c_fov->arg_count == 2u);
        if (c_fov) {
            CHECK(static_cast<int32_t>(c_fov->args[0]) == created_cam);
            float fov_deg = 0.0f;
            const uint32_t fbits = static_cast<uint32_t>(c_fov->args[1]);
            std::memcpy(&fov_deg, &fbits, sizeof(fov_deg));
            CHECK(approx_eq(fov_deg, 84.0f));
        }

        // Disable Freecam -> verifies RENDER_SCRIPT_CAMS(false) + DESTROY_CAM(cam, false) + CLEAR_FOCUS
        fc_row->on_toggle(false);
        trainer.on_script_tick(0.016);
        const auto* c_destroy = find_last_call(natives::hash::DESTROY_CAM);
        CHECK(c_destroy != nullptr && c_destroy->arg_count == 2u &&
              static_cast<int32_t>(c_destroy->args[0]) == created_cam && c_destroy->args[1] == 0u);
        CHECK(mock.active_cam_handle == -1);

        // Path B: CREATE_CAMERA_WITH_PARAMS fails -> falls back to CREATE_CAMERA(DEFAULT_ANIMATED_CAMERA=0x397ED48C, true)
        mock.calls.clear();
        mock.fail_create_camera_with_params = true;
        fc_row->on_toggle(true);
        trainer.on_script_tick(0.016);
        const int32_t fallback_cam = mock.active_cam_handle;
        CHECK(fallback_cam >= 0);

        const auto* c_create_fb = find_last_call(natives::hash::CREATE_CAMERA);
        CHECK(c_create_fb != nullptr && c_create_fb->arg_count == 2u);
        if (c_create_fb) {
            CHECK(static_cast<uint32_t>(c_create_fb->args[0]) == 0x397ED48Cu); // DEFAULT_ANIMATED_CAMERA
            CHECK(c_create_fb->args[1] == 1u);
        }
        const auto* c_fb_coord = find_last_call(natives::hash::SET_CAM_COORD);
        CHECK(c_fb_coord != nullptr && c_fb_coord->arg_count == 4u &&
              static_cast<int32_t>(c_fb_coord->args[0]) == fallback_cam);
        const auto* c_fb_rot = find_last_call(natives::hash::SET_CAM_ROT);
        CHECK(c_fb_rot != nullptr && c_fb_rot->arg_count == 5u &&
              static_cast<int32_t>(c_fb_rot->args[0]) == fallback_cam);
        const auto* c_fb_fov = find_last_call(natives::hash::SET_CAM_FOV);
        CHECK(c_fb_fov != nullptr && c_fb_fov->arg_count == 2u &&
              static_cast<int32_t>(c_fb_fov->args[0]) == fallback_cam);

        fc_row->on_toggle(false);
        trainer.on_script_tick(0.016);
        mock.fail_create_camera_with_params = false;
    }

    // 5c. Hide Radar / Minimap toggle under World & Time (synced with Misc) -> MAP::_SET_SHOW_MINIMAP_OVERRIDE.
    {
        mock.calls.clear();
        MenuPage world_page = trainer.build_page("world");
        const MenuRow* hide_radar = find_row(world_page, "Hide Radar / Minimap");
        CHECK(hide_radar != nullptr && hide_radar->kind == RowKind::Toggle && hide_radar->on_toggle);
        if (hide_radar && hide_radar->on_toggle) {
            hide_radar->on_toggle(true);
        }
        trainer.on_script_tick(0.016);
        const auto* c_mm = find_last_call(natives::hash::SET_SHOW_MINIMAP_OVERRIDE);
        CHECK(c_mm != nullptr && c_mm->arg_count == 1u && c_mm->args[0] == 0u);

        MenuPage misc_page = trainer.build_page("misc");
        const MenuRow* misc_mm = find_row(misc_page, "Hide Minimap");
        CHECK(misc_mm != nullptr && misc_mm->bool_val == true);
    }

    // 5d. Reveal Full Map (Hide Fog of War) toggle under World & Time (synced with Misc) -> MAP::SET_MINIMAP_HIDE_FOW.
    {
        mock.calls.clear();
        MenuPage world_page = trainer.build_page("world");
        const MenuRow* reveal_row = find_row(world_page, "Reveal Full Map (Hide Fog of War)");
        CHECK(reveal_row != nullptr && reveal_row->kind == RowKind::Toggle && reveal_row->on_toggle);
        if (reveal_row && reveal_row->on_toggle) {
            reveal_row->on_toggle(true);
        }
        trainer.on_script_tick(0.016);
        const auto* c_fow = find_last_call(natives::hash::SET_MINIMAP_HIDE_FOW);
        CHECK(c_fow != nullptr && c_fow->arg_count == 1u && c_fow->args[0] == 1u);

        MenuPage misc_page = trainer.build_page("misc");
        const MenuRow* misc_reveal = find_row(misc_page, "Reveal Full Map (Hide Fog of War)");
        CHECK(misc_reveal != nullptr && misc_reveal->bool_val == true);

        if (misc_reveal && misc_reveal->on_toggle) {
            misc_reveal->on_toggle(false);
        }
        trainer.on_script_tick(0.016);
        const auto* c_fow_off = find_last_call(natives::hash::SET_MINIMAP_HIDE_FOW);
        CHECK(c_fow_off != nullptr && c_fow_off->arg_count == 1u && c_fow_off->args[0] == 0u);
    }

    // 6. MISC::SET_TIME_SCALE safety clamp (never passes 0.0f or NaN that locks g_TimeScaleLocked).
    {
        mock.calls.clear();
        MenuPage world_page = trainer.build_page("world");
        const MenuRow* ts_row = find_row(world_page, "Time Scale / Slow-Mo");
        CHECK(ts_row != nullptr && ts_row->on_float);
        CHECK(approx_eq(ts_row->float_min, 0.05f));
        CHECK(approx_eq(ts_row->float_max, 1.0f));

        ts_row->on_float(0.0f);
        ts_row->on_float(-3.0f);
        ts_row->on_float(std::numeric_limits<float>::quiet_NaN());
        ts_row->on_float(4.0f);
        trainer.on_script_tick(0.016);

        int ts_calls = 0;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_TIME_SCALE) {
                ++ts_calls;
                CHECK(c.arg_count == 1u);
                float val = 0.0f;
                const uint32_t bits = static_cast<uint32_t>(c.args[0]);
                std::memcpy(&val, &bits, sizeof(val));
                CHECK(std::isfinite(val));
                CHECK(val >= 0.05f && val <= 1.0f);
            }
        }
        CHECK(ts_calls == 4);
    }

    // 6b. Combat Cheats, Outgoing Damage Modifier (One-Hit Kill direction safety),
    //     Longarm Carry Limit [2..50], and Wallet/Bank/Stash Currency Buckets.
    {
        auto unpack_f32 = [](uint64_t cell) noexcept -> float {
            float v = 0.0f;
            const uint32_t bits = static_cast<uint32_t>(cell);
            std::memcpy(&v, &bits, sizeof(v));
            return v;
        };

        std::vector<std::string> toasts;
        trainer.set_toast_sink([&](std::string msg) {
            toasts.push_back(std::move(msg));
        });

        constexpr uint64_t kForbiddenIncomingTotalDamageMod = 0xF14EF1058EFF53D6ULL;

        MenuPage weapon_page = trainer.build_page("weapon");
        const MenuRow* inf_ammo_row = find_row(weapon_page, "Infinite Ammo");
        const MenuRow* no_reload_row = find_row(weapon_page, "No Reload / Infinite Clip");
        const MenuRow* exp_ammo_row = find_row(weapon_page, "Explosive Ammo");
        const MenuRow* fire_ammo_row = find_row(weapon_page, "Fire Ammo");
        const MenuRow* ohk_row = find_row(weapon_page, "One-Hit Kill");
        const MenuRow* dmg_mult_row = find_row(weapon_page, "Damage Multiplier");
        const MenuRow* longarm_row = find_row(weapon_page, "Longarm Carry Limit");

        CHECK(inf_ammo_row != nullptr && inf_ammo_row->kind == RowKind::Toggle && inf_ammo_row->on_toggle);
        CHECK(no_reload_row != nullptr && no_reload_row->kind == RowKind::Toggle && no_reload_row->on_toggle);
        CHECK(exp_ammo_row != nullptr && exp_ammo_row->kind == RowKind::Toggle && exp_ammo_row->on_toggle);
        CHECK(fire_ammo_row != nullptr && fire_ammo_row->kind == RowKind::Toggle && fire_ammo_row->on_toggle);
        CHECK(ohk_row != nullptr && ohk_row->kind == RowKind::Toggle && ohk_row->on_toggle);
        CHECK(dmg_mult_row != nullptr && dmg_mult_row->kind == RowKind::FloatSlider && dmg_mult_row->on_float);
        CHECK(longarm_row != nullptr && longarm_row->kind == RowKind::IntSlider && longarm_row->on_int);
        CHECK(longarm_row != nullptr && longarm_row->int_min == 2 && longarm_row->int_max == 50 && longarm_row->int_val == 2);

        // (a) Explosive Ammo -> PLAYER::_SET_EXPLOSIVE_AMMO_CHEAT
        mock.calls.clear();
        exp_ammo_row->on_toggle(true);
        trainer.on_script_tick(0.016);
        const auto* c_exp_on = find_last_call(natives::hash::SET_EXPLOSIVE_AMMO_CHEAT);
        CHECK(c_exp_on != nullptr && c_exp_on->arg_count == 2u &&
              static_cast<int32_t>(c_exp_on->args[0]) == mock.player_id && c_exp_on->args[1] == 1u);

        mock.calls.clear();
        exp_ammo_row->on_toggle(false);
        trainer.on_script_tick(0.016);
        const auto* c_exp_off = find_last_call(natives::hash::SET_EXPLOSIVE_AMMO_CHEAT);
        CHECK(c_exp_off != nullptr && c_exp_off->arg_count == 2u &&
              static_cast<int32_t>(c_exp_off->args[0]) == mock.player_id && c_exp_off->args[1] == 0u);

        // (b) Fire Ammo -> PLAYER::_SET_FORCE_PLAYER_CHEAT_FLAG
        mock.calls.clear();
        fire_ammo_row->on_toggle(true);
        trainer.on_script_tick(0.016);
        const auto* c_fire_on = find_last_call(natives::hash::SET_FORCE_PLAYER_CHEAT_FLAG);
        CHECK(c_fire_on != nullptr && c_fire_on->arg_count == 2u &&
              static_cast<int32_t>(c_fire_on->args[0]) == mock.player_id && c_fire_on->args[1] == 1u);

        mock.calls.clear();
        fire_ammo_row->on_toggle(false);
        trainer.on_script_tick(0.016);
        const auto* c_fire_off = find_last_call(natives::hash::SET_FORCE_PLAYER_CHEAT_FLAG);
        CHECK(c_fire_off != nullptr && c_fire_off->arg_count == 2u &&
              static_cast<int32_t>(c_fire_off->args[0]) == mock.player_id && c_fire_off->args[1] == 0u);

        // (c) Infinite Ammo -> WEAPON::_SET_PED_INFINITE_AMMO_ALL, No Reload -> WEAPON::_SET_PED_INFINITE_AMMO_CLIP
        mock.calls.clear();
        inf_ammo_row->on_toggle(true);
        no_reload_row->on_toggle(true);
        trainer.on_script_tick(0.016);
        const auto* c_ia_on = find_last_call(natives::hash::SET_PED_INFINITE_AMMO_ALL);
        const auto* c_nr_on = find_last_call(natives::hash::SET_PED_INFINITE_AMMO_CLIP);
        CHECK(c_ia_on != nullptr && c_ia_on->arg_count == 3u &&
              c_ia_on->args[0] == mock.ped.lo && c_ia_on->args[1] == mock.ped.hi && c_ia_on->args[2] == 1u);
        CHECK(c_nr_on != nullptr && c_nr_on->arg_count == 3u &&
              c_nr_on->args[0] == mock.ped.lo && c_nr_on->args[1] == mock.ped.hi && c_nr_on->args[2] == 1u);

        mock.calls.clear();
        inf_ammo_row->on_toggle(false);
        no_reload_row->on_toggle(false);
        trainer.on_script_tick(0.016);
        const auto* c_ia_off = find_last_call(natives::hash::SET_PED_INFINITE_AMMO_ALL);
        const auto* c_nr_off = find_last_call(natives::hash::SET_PED_INFINITE_AMMO_CLIP);
        CHECK(c_ia_off != nullptr && c_ia_off->arg_count == 3u && c_ia_off->args[2] == 0u);
        CHECK(c_nr_off != nullptr && c_nr_off->arg_count == 3u && c_nr_off->args[2] == 0u);

        // (d) One-Hit Kill & Damage Multiplier -> PED::_SET_DAMAGE_MODIFIER_FOR_DAMAGE_TYPE(ped, 0..18, mult)
        //     and NEVER PED::_SET_TOTAL_PED_DAMAGE_MODIFIER (0xF14EF1058EFF53D6)!
        mock.calls.clear();
        ohk_row->on_toggle(true);
        trainer.on_script_tick(0.016);
        CHECK(find_last_call(kForbiddenIncomingTotalDamageMod) == nullptr);
        uint32_t seen_ohk_mask = 0u;
        int ohk_calls = 0;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_DAMAGE_MODIFIER_FOR_DAMAGE_TYPE) {
                ++ohk_calls;
                CHECK(c.arg_count == 4u);
                CHECK(c.args[0] == mock.ped.lo && c.args[1] == mock.ped.hi);
                const int32_t dt = static_cast<int32_t>(c.args[2]);
                CHECK(dt >= 0 && dt <= 18);
                if (dt >= 0 && dt <= 18) {
                    seen_ohk_mask |= (1u << static_cast<uint32_t>(dt));
                }
                CHECK(approx_eq(unpack_f32(c.args[3]), 100.0f));
            }
        }
        CHECK(ohk_calls == 19);
        CHECK(seen_ohk_mask == 0x7FFFFu);

        // Disable One-Hit Kill -> restores 1.0f across all 0..18
        mock.calls.clear();
        ohk_row->on_toggle(false);
        trainer.on_script_tick(0.016);
        CHECK(find_last_call(kForbiddenIncomingTotalDamageMod) == nullptr);
        uint32_t seen_restore_mask = 0u;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_DAMAGE_MODIFIER_FOR_DAMAGE_TYPE) {
                const int32_t dt = static_cast<int32_t>(c.args[2]);
                if (dt >= 0 && dt <= 18) {
                    seen_restore_mask |= (1u << static_cast<uint32_t>(dt));
                }
                CHECK(approx_eq(unpack_f32(c.args[3]), 1.0f));
            }
        }
        CHECK(seen_restore_mask == 0x7FFFFu);

        // Damage Multiplier slider -> applies outgoing multiplier across 0..18, then restores 1.0f
        mock.calls.clear();
        dmg_mult_row->on_float(5.5f);
        trainer.on_script_tick(0.016);
        CHECK(find_last_call(kForbiddenIncomingTotalDamageMod) == nullptr);
        uint32_t seen_mult_mask = 0u;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_DAMAGE_MODIFIER_FOR_DAMAGE_TYPE) {
                const int32_t dt = static_cast<int32_t>(c.args[2]);
                if (dt >= 0 && dt <= 18) {
                    seen_mult_mask |= (1u << static_cast<uint32_t>(dt));
                }
                CHECK(approx_eq(unpack_f32(c.args[3]), 5.5f));
            }
        }
        CHECK(seen_mult_mask == 0x7FFFFu);
        dmg_mult_row->on_float(1.0f);
        trainer.on_script_tick(0.016);

        // (e) Longarm Carry Limit -> INVENTORY::_SET_LONGARM_CARRY_LIMIT strictly clamped [2..50]
        mock.calls.clear();
        longarm_row->on_int(0);   // clamps -> 2
        longarm_row->on_int(1);   // clamps -> 2
        longarm_row->on_int(12);  // exact -> 12
        longarm_row->on_int(999); // clamps -> 50
        trainer.on_script_tick(0.016);

        std::vector<uint32_t> longarm_vals;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_LONGARM_CARRY_LIMIT) {
                CHECK(c.arg_count == 2u);
                CHECK(static_cast<int32_t>(c.args[0]) == mock.inventory_id);
                const uint32_t lim = static_cast<uint32_t>(c.args[1]);
                CHECK(lim >= 2u && lim <= 50u);
                longarm_vals.push_back(lim);
            }
        }
        CHECK(longarm_vals.size() == 4u);
        if (longarm_vals.size() == 4u) {
            CHECK(longarm_vals[0] == 2u && longarm_vals[1] == 2u &&
                  longarm_vals[2] == 12u && longarm_vals[3] == 50u);
        }

        // (f) Wallet / Bank / Stash Currency Buckets (0x96F2DE61, 0x545AA73A, 0xA1768710)
        CHECK(scarlett::cash_bucket_pathset_hash(scarlett::CashBucket::Wallet) == 0x96F2DE61u);
        CHECK(scarlett::cash_bucket_pathset_hash(scarlett::CashBucket::Bank) == 0x545AA73Au);
        CHECK(scarlett::cash_bucket_pathset_hash(scarlett::CashBucket::Stash) == 0xA1768710u);

        mock.calls.clear();
        toasts.clear();
        MenuPage self_page = trainer.build_page("self");
        const MenuRow* bucket_row = find_row(self_page, "Cash Bucket");
        const MenuRow* check_all_row = find_row(self_page, "Check All Cash Balances");
        const MenuRow* check_one_row = find_row(self_page, "Check Cash Balance");
        CHECK(bucket_row != nullptr && bucket_row->kind == RowKind::Choice &&
              bucket_row->choices.size() == 3u &&
              bucket_row->choices[0] == "Wallet" &&
              bucket_row->choices[1] == "Bank" &&
              bucket_row->choices[2] == "Stash");
        CHECK(check_all_row != nullptr && check_all_row->on_activate);
        CHECK(check_one_row != nullptr && check_one_row->on_activate);

        check_all_row->on_activate();
        bucket_row->on_choice(1); // Bank
        check_one_row->on_activate();
        bucket_row->on_choice(2); // Stash
        check_one_row->on_activate();
        trainer.on_script_tick(0.016);

        std::unordered_set<uint32_t> queried_pathsets;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::INVENTORY_GET_ITEM_QUANTITY_IN_PATHSET) {
                CHECK(c.arg_count == 3u);
                CHECK(static_cast<int32_t>(c.args[0]) == mock.inventory_id);
                CHECK(static_cast<uint32_t>(c.args[1]) == scarlett::kCurrencyCashHash);
                queried_pathsets.insert(static_cast<uint32_t>(c.args[2]));
            }
        }
        CHECK(queried_pathsets.count(scarlett::kPathsetPlayerCurrency) == 1u);
        CHECK(queried_pathsets.count(scarlett::kPathsetPlayerCurrencyBank) == 1u);
        CHECK(queried_pathsets.count(scarlett::kPathsetPlayerCurrencyStash) == 1u);

        bool saw_combined_toast = false;
        bool saw_bank_toast = false;
        bool saw_stash_toast = false;
        for (const auto& t : toasts) {
            if (t.find("Wallet: $12,500") != std::string::npos &&
                t.find("Bank: $250,000") != std::string::npos &&
                t.find("Stash: $45,000") != std::string::npos) {
                saw_combined_toast = true;
            }
            if (t == "Bank Cash: $250,000") saw_bank_toast = true;
            if (t == "Stash Cash: $45,000") saw_stash_toast = true;
        }
        CHECK(saw_combined_toast);
        CHECK(saw_bank_toast);
        CHECK(saw_stash_toast);

        // (g) Typed cash amounts and Transfer Money via VISE::_ADD_CASH (delta 0 reads, rollback on failure).
        {
            auto saw_toast = [&](std::string_view needle) {
                for (const auto& t : toasts) {
                    if (t.find(needle) != std::string::npos) return true;
                }
                return false;
            };
            auto count_add_cash = [&]() {
                std::size_t n = 0u;
                for (const auto& c : mock.calls) {
                    if (c.hash == natives::hash::VISE_ADD_CASH) ++n;
                }
                return n;
            };
            self_page = trainer.build_page("self"); // bucket is Stash after (f)
            const MenuRow* add_amount = find_row(self_page, "Add Amount...");
            const MenuRow* remove_amount = find_row(self_page, "Remove Amount...");
            const MenuRow* set_amount = find_row(self_page, "Set Amount...");
            const MenuRow* from_row = find_row(self_page, "From");
            const MenuRow* to_row = find_row(self_page, "To");
            const MenuRow* amount_row = find_row(self_page, "Amount");
            const MenuRow* transfer_row = find_row(self_page, "Transfer");
            CHECK(add_amount != nullptr && add_amount->kind == RowKind::TextInput && add_amount->on_text_submit);
            CHECK(remove_amount != nullptr && remove_amount->kind == RowKind::TextInput && remove_amount->on_text_submit);
            CHECK(set_amount != nullptr && set_amount->kind == RowKind::TextInput && set_amount->on_text_submit);
            CHECK(from_row != nullptr && from_row->kind == RowKind::Choice && from_row->choices.size() == 3u);
            CHECK(to_row != nullptr && to_row->kind == RowKind::Choice && to_row->choices.size() == 3u);
            CHECK(amount_row != nullptr && amount_row->kind == RowKind::TextInput && amount_row->on_text_submit);
            CHECK(transfer_row != nullptr && transfer_row->on_activate);
            if (add_amount && remove_amount && set_amount && from_row && to_row && amount_row && transfer_row) {
                mock.calls.clear();
                toasts.clear();
                set_amount->on_text_submit("$50,000");
                trainer.on_script_tick(0.016);
                CHECK(mock.cash_stash == 50'000);
                remove_amount->on_text_submit("5,000");
                trainer.on_script_tick(0.016);
                CHECK(mock.cash_stash == 45'000);
                add_amount->on_text_submit("12.5");
                trainer.on_script_tick(0.016);
                CHECK(mock.cash_stash == 45'000);
                CHECK(saw_toast("Invalid amount"));

                // Bank -> Wallet $20,000
                from_row->on_choice(1);
                to_row->on_choice(0);
                amount_row->on_text_submit("$20,000");
                toasts.clear();
                transfer_row->on_activate();
                trainer.on_script_tick(0.016);
                CHECK(mock.cash_bank == 230'000 && mock.cash_wallet == 32'500);
                CHECK(saw_toast("Transferred $20,000 from Bank to Wallet"));

                // Wallet cap: 32,500 + 990,000 > 1,000,000 is refused without booking.
                amount_row->on_text_submit("990,000");
                mock.calls.clear();
                toasts.clear();
                transfer_row->on_activate();
                trainer.on_script_tick(0.016);
                CHECK(mock.cash_bank == 230'000 && mock.cash_wallet == 32'500);
                CHECK(saw_toast("Transfer refused"));
                for (const auto& c : mock.calls) {
                    if (c.hash == natives::hash::VISE_ADD_CASH) CHECK(c.args[1] == 0u);
                }

                // Insufficient funds: Stash (45,000) -> Bank 50,000.
                from_row->on_choice(2);
                to_row->on_choice(1);
                amount_row->on_text_submit("50000");
                toasts.clear();
                transfer_row->on_activate();
                trainer.on_script_tick(0.016);
                CHECK(mock.cash_stash == 45'000 && mock.cash_bank == 230'000);
                CHECK(saw_toast("Not enough money"));

                // Give fails: Bank -> Stash 1,000 rolls back to Bank.
                from_row->on_choice(1);
                to_row->on_choice(2);
                amount_row->on_text_submit("1,000");
                mock.add_cash_fail_give_pathset = scarlett::kPathsetPlayerCurrencyStash;
                mock.calls.clear();
                toasts.clear();
                transfer_row->on_activate();
                trainer.on_script_tick(0.016);
                CHECK(mock.cash_bank == 230'000 && mock.cash_stash == 45'000);
                CHECK(saw_toast("Bank restored"));
                CHECK(count_add_cash() >= 5u); // 2 reads, take, give, rollback
                mock.add_cash_fail_give_pathset = 0u;

                // Live Diagnostics shows the balances once the menu is open.
                trainer.set_menu_input_state(true, false);
                for (int i = 0; i < 16; ++i) trainer.on_script_tick(0.016);
                const MenuPage diag_page = trainer.build_page("misc_diagnostics");
                const MenuRow* cash_diag = find_row(diag_page, "Cash (Wallet / Bank / Stash)");
                CHECK(cash_diag != nullptr && cash_diag->right_text == "$32,500 / $230,000 / $45,000");
                trainer.set_menu_input_state(false, false);
            }
        }

        // Leave combat cheats + longarm limit active so section 7 verifies shutdown_restore()!
        exp_ammo_row->on_toggle(true);
        fire_ammo_row->on_toggle(true);
        inf_ammo_row->on_toggle(true);
        no_reload_row->on_toggle(true);
        ohk_row->on_toggle(true);
        longarm_row->on_int(16);
        trainer.on_script_tick(0.016);
        trainer.set_toast_sink({});
    }

    // 6c. Binary-verified 1.0.2.1 Weather, Clock, Surface Wetness, and Ocean/Water (Flood Leonida) ABI:
    //     - 4-arg CLOCK::SET_CLOCK_TIME (+0x18 BOOL skipTime)
    //     - 4-arg MISC::SET_CURR_WEATHER_STATE (+0x18 BOOL freeze)
    //     - Surface Wetness Override & Clear (0xA0A82DD5D52BBF6E / 0xA117AF47CF2C2E11), NEVER orphaned MISC::SET_RAIN
    //     - WATER::_OVERRIDE_OCEAN_BEAUFORT_SCALE clamped [-1..12]
    //     - WATER::_SET_GLOBAL_WATER_HEIGHT_OFFSET [-10.0m..+100.0m] + quick Reset Water Level (0m)
    //     - WATER::SET_CALMED_WAVE_HEIGHT_SCALER [0.1..5.0] strictly > 0.0f
    {
        auto unpack_f32 = [](uint64_t cell) noexcept -> float {
            float v = 0.0f;
            const uint32_t bits = static_cast<uint32_t>(cell);
            std::memcpy(&v, &bits, sizeof(v));
            return v;
        };

        constexpr uint64_t kOrphanedSetRainHash = 0xD97CF029E6C203FAULL;

        // (a) 4-arg CLOCK::SET_CLOCK_TIME across presets and +1h / -1h
        mock.calls.clear();
        MenuPage time_page = trainer.build_page("world_time");
        const MenuRow* noon_row = find_row(time_page, "Noon (12:00)");
        const MenuRow* plus_1h = find_row(time_page, "+1 Hour");
        const MenuRow* minus_1h = find_row(time_page, "-1 Hour");
        CHECK(noon_row != nullptr && noon_row->on_activate);
        CHECK(plus_1h != nullptr && plus_1h->on_activate);
        CHECK(minus_1h != nullptr && minus_1h->on_activate);
        noon_row->on_activate();
        plus_1h->on_activate();
        minus_1h->on_activate();
        trainer.on_script_tick(0.016);

        std::vector<std::array<int32_t, 4>> clock_calls;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_CLOCK_TIME) {
                CHECK(c.arg_count == 4u);
                clock_calls.push_back({
                    static_cast<int32_t>(c.args[0]),
                    static_cast<int32_t>(c.args[1]),
                    static_cast<int32_t>(c.args[2]),
                    static_cast<int32_t>(c.args[3]),
                });
            }
        }
        CHECK(clock_calls.size() == 3u);
        if (clock_calls.size() == 3u) {
            CHECK(clock_calls[0][0] == 12 && clock_calls[0][1] == 0  && clock_calls[0][2] == 0 && clock_calls[0][3] == 1);
            CHECK(clock_calls[1][0] == 15 && clock_calls[1][1] == 30 && clock_calls[1][2] == 0 && clock_calls[1][3] == 1);
            CHECK(clock_calls[2][0] == 13 && clock_calls[2][1] == 30 && clock_calls[2][2] == 0 && clock_calls[2][3] == 1);
        }

        // (b) 4-arg MISC::SET_CURR_WEATHER_STATE + Surface Wetness Override / Clear (NEVER SET_RAIN)
        mock.calls.clear();
        MenuPage weather_page = trainer.build_page("world_weather");
        CHECK(find_row(weather_page, "Rain Intensity") == nullptr);
        const MenuRow* thunder_row = find_row(weather_page, "Thunder");
        const MenuRow* restore_weather_row = find_row(weather_page, "Restore Original Weather");
        const MenuRow* wetness_row = find_row(weather_page, "Surface Wetness Override");
        const MenuRow* clear_wetness_row = find_row(weather_page, "Clear Surface Wetness Override");
        CHECK(thunder_row != nullptr && thunder_row->on_activate);
        CHECK(restore_weather_row != nullptr && restore_weather_row->on_activate);
        CHECK(wetness_row != nullptr && wetness_row->kind == RowKind::FloatSlider &&
              approx_eq(wetness_row->float_min, 0.0f) && approx_eq(wetness_row->float_max, 1.0f) &&
              wetness_row->on_float);
        CHECK(clear_wetness_row != nullptr && clear_wetness_row->on_activate);

        thunder_row->on_activate();
        wetness_row->on_float(-0.5f);                                  // clamps -> 0.0f
        wetness_row->on_float(0.75f);                                  // exact -> 0.75f
        wetness_row->on_float(3.0f);                                   // clamps -> 1.0f
        wetness_row->on_float(std::numeric_limits<float>::quiet_NaN()); // NaN -> 0.0f
        clear_wetness_row->on_activate();
        restore_weather_row->on_activate();
        trainer.on_script_tick(0.016);

        CHECK(find_last_call(kOrphanedSetRainHash) == nullptr);

        std::vector<const RecordedCall*> weather_calls;
        std::vector<float> wetness_vals;
        int clear_wetness_calls = 0;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_CURR_WEATHER_STATE) {
                CHECK(c.arg_count == 4u);
                weather_calls.push_back(&c);
            } else if (c.hash == natives::hash::SET_WETNESS_OVERRIDE) {
                CHECK(c.arg_count == 1u);
                const float wv = unpack_f32(c.args[0]);
                CHECK(std::isfinite(wv) && wv >= 0.0f && wv <= 1.0f);
                wetness_vals.push_back(wv);
            } else if (c.hash == natives::hash::CLEAR_WETNESS_OVERRIDE) {
                CHECK(c.arg_count == 0u);
                ++clear_wetness_calls;
            }
        }
        CHECK(weather_calls.size() == 2u);
        if (weather_calls.size() == 2u) {
            const uint32_t thunder_hash = natives::joaat32("thunder");
            CHECK(thunder_hash == 0xB677829Fu);
            CHECK(static_cast<uint32_t>(weather_calls[0]->args[0]) == thunder_hash);
            CHECK(static_cast<uint32_t>(weather_calls[0]->args[1]) == thunder_hash);
            CHECK(approx_eq(unpack_f32(weather_calls[0]->args[2]), 0.0f));
            CHECK(weather_calls[0]->args[3] == 1u);

            CHECK(static_cast<uint32_t>(weather_calls[1]->args[0]) == mock.weather_prev_hash);
            CHECK(static_cast<uint32_t>(weather_calls[1]->args[1]) == mock.weather_next_hash);
            CHECK(approx_eq(unpack_f32(weather_calls[1]->args[2]), mock.weather_blend));
            CHECK(weather_calls[1]->args[3] == (mock.weather_frozen ? 1u : 0u));
        }
        CHECK(wetness_vals.size() == 4u);
        if (wetness_vals.size() == 4u) {
            CHECK(approx_eq(wetness_vals[0], 0.0f));
            CHECK(approx_eq(wetness_vals[1], 0.75f));
            CHECK(approx_eq(wetness_vals[2], 1.0f));
            CHECK(approx_eq(wetness_vals[3], 0.0f));
        }
        CHECK(clear_wetness_calls == 2); // Clear action + Restore Original Weather

        // (c) Ocean & Water (Flood Leonida): Beaufort [-1..12], Flood [-10..+100m] + Reset (0m),
        //     Calmed Wave Height Scaler [0.1..5.0] strictly > 0.0f
        mock.calls.clear();
        MenuPage world_page = trainer.build_page("world");
        const MenuRow* water_sub = find_row(world_page, "Ocean & Water");
        CHECK(water_sub != nullptr && water_sub->kind == RowKind::Submenu &&
              water_sub->target_menu == "world_water");

        MenuPage water_page = trainer.build_page("world_water");
        const MenuRow* beaufort_row = find_row(water_page, "Ocean Wave Intensity (Beaufort)");
        const MenuRow* flood_row = find_row(water_page, "Global Water Height Offset (Flood)");
        const MenuRow* reset_water_lvl_row = find_row(water_page, "Reset Water Level (0m)");
        const MenuRow* calmed_row = find_row(water_page, "Calmed Wave Height Scaler");
        CHECK(beaufort_row != nullptr && beaufort_row->kind == RowKind::IntSlider &&
              beaufort_row->int_min == -1 && beaufort_row->int_max == 12 &&
              beaufort_row->int_val == -1 && beaufort_row->on_int);
        CHECK(flood_row != nullptr && flood_row->kind == RowKind::FloatSlider &&
              approx_eq(flood_row->float_min, -10.0f) && approx_eq(flood_row->float_max, 100.0f) &&
              approx_eq(flood_row->float_val, 0.0f) && flood_row->on_float);
        CHECK(reset_water_lvl_row != nullptr && reset_water_lvl_row->on_activate);
        CHECK(calmed_row != nullptr && calmed_row->kind == RowKind::FloatSlider &&
              approx_eq(calmed_row->float_min, 0.1f) && approx_eq(calmed_row->float_max, 5.0f) &&
              approx_eq(calmed_row->float_val, 1.0f) && calmed_row->on_float);

        beaufort_row->on_int(-5); // clamps -> -1, bImmediate=false
        beaufort_row->on_int(0);  // 0 Glassy Calm, bImmediate=true
        beaufort_row->on_int(12); // 12 Hurricane, bImmediate=true
        beaufort_row->on_int(99); // clamps -> 12, bImmediate=true

        flood_row->on_float(-50.0f);                                  // clamps -> -10.0f
        flood_row->on_float(42.5f);                                   // exact -> 42.5f
        flood_row->on_float(250.0f);                                  // clamps -> 100.0f
        flood_row->on_float(std::numeric_limits<float>::quiet_NaN()); // NaN -> 0.0f
        reset_water_lvl_row->on_activate();                           // exact -> 0.0f

        calmed_row->on_float(0.0f);                                    // clamps -> 0.1f (> 0.0f!)
        calmed_row->on_float(-2.0f);                                   // clamps -> 0.1f (> 0.0f!)
        calmed_row->on_float(2.5f);                                    // exact -> 2.5f
        calmed_row->on_float(9.0f);                                    // clamps -> 5.0f
        calmed_row->on_float(std::numeric_limits<float>::quiet_NaN()); // NaN -> 1.0f
        trainer.on_script_tick(0.016);

        std::vector<std::pair<int32_t, uint64_t>> beaufort_calls;
        std::vector<float> flood_vals;
        std::vector<float> calmed_vals;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::OVERRIDE_OCEAN_BEAUFORT_SCALE) {
                CHECK(c.arg_count == 2u);
                const int32_t sc = static_cast<int32_t>(c.args[0]);
                CHECK(sc >= -1 && sc <= 12);
                beaufort_calls.push_back({sc, c.args[1]});
            } else if (c.hash == natives::hash::SET_GLOBAL_WATER_HEIGHT_OFFSET) {
                CHECK(c.arg_count == 1u);
                const float hv = unpack_f32(c.args[0]);
                CHECK(std::isfinite(hv) && hv >= -10.0f && hv <= 100.0f);
                flood_vals.push_back(hv);
            } else if (c.hash == natives::hash::SET_CALMED_WAVE_HEIGHT_SCALER) {
                CHECK(c.arg_count == 1u);
                const float cv = unpack_f32(c.args[0]);
                CHECK(std::isfinite(cv) && cv >= 0.1f && cv <= 5.0f && cv > 0.0f);
                calmed_vals.push_back(cv);
            }
        }
        CHECK(beaufort_calls.size() == 4u);
        if (beaufort_calls.size() == 4u) {
            CHECK(beaufort_calls[0].first == -1 && beaufort_calls[0].second == 0u);
            CHECK(beaufort_calls[1].first == 0  && beaufort_calls[1].second == 1u);
            CHECK(beaufort_calls[2].first == 12 && beaufort_calls[2].second == 1u);
            CHECK(beaufort_calls[3].first == 12 && beaufort_calls[3].second == 1u);
        }
        CHECK(flood_vals.size() == 5u);
        if (flood_vals.size() == 5u) {
            CHECK(approx_eq(flood_vals[0], -10.0f));
            CHECK(approx_eq(flood_vals[1], 42.5f));
            CHECK(approx_eq(flood_vals[2], 100.0f));
            CHECK(approx_eq(flood_vals[3], 0.0f));
            CHECK(approx_eq(flood_vals[4], 0.0f));
        }
        CHECK(calmed_vals.size() == 5u);
        if (calmed_vals.size() == 5u) {
            CHECK(approx_eq(calmed_vals[0], 0.1f));
            CHECK(approx_eq(calmed_vals[1], 0.1f));
            CHECK(approx_eq(calmed_vals[2], 2.5f));
            CHECK(approx_eq(calmed_vals[3], 5.0f));
            CHECK(approx_eq(calmed_vals[4], 1.0f));
        }

        // Leave weather, surface wetness, Beaufort, Flood Leonida, and Calmed Wave active
        // so section 7 verifies shutdown_restore() cleanly resets every override!
        thunder_row->on_activate();
        wetness_row->on_float(0.8f);
        beaufort_row->on_int(10);
        flood_row->on_float(35.0f);
        calmed_row->on_float(2.5f);
        trainer.on_script_tick(0.016);
    }

    // 6d. Binary-verified 1.0.2.1 ePedScriptConfigFlags & Ragdoll ABI:
    //     - Seatbelt: PCF_DisableExitThroughWindscreen = 6 (true = ON, NEVER V flag 32!) + SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE(1)
    //     - Infinite Stamina: PCF_InfiniteStamina = 540 (true = ON, false on disable/restore)
    //     - No Critical Hits: PCF_NoCriticalHits = 209 (true = ON, false on disable/restore)
    //     - Never Drown: PCF_DrownsInWater = 211 (false = never drown, true on disable/restore)
    //     - No Ragdoll: SET_PED_CAN_RAGDOLL(false) + SET_PED_CAN_RAGDOLL_FROM_PLAYER_IMPACT(false)
    //     - Prevent Auto-Shuffle to Driver: PCF_PreventAutoShuffleToDriversSeat = 51 (true = ON, false on disable/restore)
    //     - NEVER call removed V natives (SET_PED_RESET_FLAG, GET_PED_RESET_FLAG, SET_PED_SUFFERS_CRITICAL_HITS, SET_PED_TO_RAGDOLL)
    {
        constexpr uint64_t kRemovedSetPedResetFlag         = 0xC1E8A365BF3B29F2ULL;
        constexpr uint64_t kRemovedGetPedResetFlag         = 0xAF9E59B1B1FBF2A0ULL;
        constexpr uint64_t kRemovedSetPedSuffersCritHits   = 0xEBD76F2359F190ACULL;
        constexpr uint64_t kRemovedSetPedToRagdoll         = 0xAE99FB955581844AULL;

        auto find_last_pcf_call = [&](int32_t flag_id) -> const RecordedCall* {
            for (auto it = mock.calls.rbegin(); it != mock.calls.rend(); ++it) {
                if (it->hash == natives::hash::SET_PED_CONFIG_FLAG &&
                    it->arg_count == 4u &&
                    static_cast<int32_t>(it->args[2]) == flag_id) {
                    return &(*it);
                }
            }
            return nullptr;
        };

        auto check_no_removed_ped_natives = [&]() {
            CHECK(find_last_call(kRemovedSetPedResetFlag) == nullptr);
            CHECK(find_last_call(kRemovedGetPedResetFlag) == nullptr);
            CHECK(find_last_call(kRemovedSetPedSuffersCritHits) == nullptr);
            CHECK(find_last_call(kRemovedSetPedToRagdoll) == nullptr);
            CHECK(find_last_pcf_call(32) == nullptr); // V's wrong seatbelt flag 32 must NEVER be used!
        };

        MenuPage self_page = trainer.build_page("self");
        const MenuRow* no_crit_row     = find_row(self_page, "No Critical Hits");
        const MenuRow* no_ragdoll_row  = find_row(self_page, "No Ragdoll");
        const MenuRow* inf_stam_row    = find_row(self_page, "Infinite Stamina");
        const MenuRow* never_drown_row = find_row(self_page, "Never Drown");
        CHECK(no_crit_row != nullptr && no_crit_row->kind == RowKind::Toggle && no_crit_row->on_toggle);
        CHECK(no_ragdoll_row != nullptr && no_ragdoll_row->kind == RowKind::Toggle && no_ragdoll_row->on_toggle);
        CHECK(inf_stam_row != nullptr && inf_stam_row->kind == RowKind::Toggle && inf_stam_row->on_toggle);
        CHECK(never_drown_row != nullptr && never_drown_row->kind == RowKind::Toggle && never_drown_row->on_toggle);

        MenuPage veh_page = trainer.build_page("vehicle");
        const MenuRow* seatbelt_row     = find_row(veh_page, "Seatbelt (No Fly Thru Windscreen)");
        const MenuRow* auto_shuffle_row = find_row(veh_page, "Prevent Auto-Shuffle to Driver");
        CHECK(seatbelt_row != nullptr && seatbelt_row->kind == RowKind::Toggle && seatbelt_row->on_toggle);
        CHECK(auto_shuffle_row != nullptr && auto_shuffle_row->kind == RowKind::Toggle && auto_shuffle_row->on_toggle);

        // Enable all 6 toggles and verify exact 1.0.2.1 flag IDs and polarities.
        mock.calls.clear();
        seatbelt_row->on_toggle(true);
        auto_shuffle_row->on_toggle(true);
        inf_stam_row->on_toggle(true);
        no_crit_row->on_toggle(true);
        never_drown_row->on_toggle(true);
        no_ragdoll_row->on_toggle(true);
        trainer.on_script_tick(0.016);

        check_no_removed_ped_natives();

        const auto* c_sb_pcf = find_last_pcf_call(natives::ped_config_flag::DISABLE_EXIT_THROUGH_WINDSCREEN);
        CHECK(c_sb_pcf != nullptr && c_sb_pcf->arg_count == 4u &&
              c_sb_pcf->args[0] == mock.ped.lo && c_sb_pcf->args[1] == mock.ped.hi &&
              static_cast<int32_t>(c_sb_pcf->args[2]) == 6 && c_sb_pcf->args[3] == 1u);
        const auto* c_sb_bike = find_last_call(natives::hash::SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE);
        CHECK(c_sb_bike != nullptr && c_sb_bike->arg_count == 3u &&
              c_sb_bike->args[0] == mock.ped.lo && c_sb_bike->args[1] == mock.ped.hi &&
              static_cast<int32_t>(c_sb_bike->args[2]) == 1);

        const auto* c_shuf_pcf = find_last_pcf_call(natives::ped_config_flag::PREVENT_AUTO_SHUFFLE_TO_DRIVERS_SEAT);
        CHECK(c_shuf_pcf != nullptr && c_shuf_pcf->arg_count == 4u &&
              c_shuf_pcf->args[0] == mock.ped.lo && c_shuf_pcf->args[1] == mock.ped.hi &&
              static_cast<int32_t>(c_shuf_pcf->args[2]) == 51 && c_shuf_pcf->args[3] == 1u);

        const auto* c_stam_pcf = find_last_pcf_call(natives::ped_config_flag::INFINITE_STAMINA);
        CHECK(c_stam_pcf != nullptr && c_stam_pcf->arg_count == 4u &&
              c_stam_pcf->args[0] == mock.ped.lo && c_stam_pcf->args[1] == mock.ped.hi &&
              static_cast<int32_t>(c_stam_pcf->args[2]) == 540 && c_stam_pcf->args[3] == 1u);

        const auto* c_crit_pcf = find_last_pcf_call(natives::ped_config_flag::NO_CRITICAL_HITS);
        CHECK(c_crit_pcf != nullptr && c_crit_pcf->arg_count == 4u &&
              c_crit_pcf->args[0] == mock.ped.lo && c_crit_pcf->args[1] == mock.ped.hi &&
              static_cast<int32_t>(c_crit_pcf->args[2]) == 209 && c_crit_pcf->args[3] == 1u);

        const auto* c_drown_pcf = find_last_pcf_call(natives::ped_config_flag::DROWNS_IN_WATER);
        CHECK(c_drown_pcf != nullptr && c_drown_pcf->arg_count == 4u &&
              c_drown_pcf->args[0] == mock.ped.lo && c_drown_pcf->args[1] == mock.ped.hi &&
              static_cast<int32_t>(c_drown_pcf->args[2]) == 211 && c_drown_pcf->args[3] == 0u);

        const auto* c_rag = find_last_call(natives::hash::SET_PED_CAN_RAGDOLL);
        CHECK(c_rag != nullptr && c_rag->arg_count == 3u &&
              c_rag->args[0] == mock.ped.lo && c_rag->args[1] == mock.ped.hi && c_rag->args[2] == 0u);
        const auto* c_rag_imp = find_last_call(natives::hash::SET_PED_CAN_RAGDOLL_FROM_PLAYER_IMPACT);
        CHECK(c_rag_imp != nullptr && c_rag_imp->arg_count == 3u &&
              c_rag_imp->args[0] == mock.ped.lo && c_rag_imp->args[1] == mock.ped.hi && c_rag_imp->args[2] == 0u);

        // Disable all 6 toggles and verify exact restoration values on tick.
        mock.calls.clear();
        seatbelt_row->on_toggle(false);
        auto_shuffle_row->on_toggle(false);
        inf_stam_row->on_toggle(false);
        no_crit_row->on_toggle(false);
        never_drown_row->on_toggle(false);
        no_ragdoll_row->on_toggle(false);
        trainer.on_script_tick(0.016);

        check_no_removed_ped_natives();

        const auto* c_sb_off = find_last_pcf_call(6);
        CHECK(c_sb_off != nullptr && c_sb_off->args[3] == 0u);
        const auto* c_sb_bike_off = find_last_call(natives::hash::SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE);
        CHECK(c_sb_bike_off != nullptr && static_cast<int32_t>(c_sb_bike_off->args[2]) == 0);
        const auto* c_shuf_off = find_last_pcf_call(51);
        CHECK(c_shuf_off != nullptr && c_shuf_off->args[3] == 0u);
        const auto* c_stam_off = find_last_pcf_call(540);
        CHECK(c_stam_off != nullptr && c_stam_off->args[3] == 0u);
        const auto* c_crit_off = find_last_pcf_call(209);
        CHECK(c_crit_off != nullptr && c_crit_off->args[3] == 0u);
        const auto* c_drown_off = find_last_pcf_call(211);
        CHECK(c_drown_off != nullptr && c_drown_off->args[3] == 1u);
        const auto* c_rag_off = find_last_call(natives::hash::SET_PED_CAN_RAGDOLL);
        CHECK(c_rag_off != nullptr && c_rag_off->args[2] == 1u);
        const auto* c_rag_imp_off = find_last_call(natives::hash::SET_PED_CAN_RAGDOLL_FROM_PLAYER_IMPACT);
        CHECK(c_rag_imp_off != nullptr && c_rag_imp_off->args[2] == 1u);

        // Re-enable all 6 so section 7 verifies shutdown_restore() cleanly restores every flag!
        seatbelt_row->on_toggle(true);
        auto_shuffle_row->on_toggle(true);
        inf_stam_row->on_toggle(true);
        no_crit_row->on_toggle(true);
        never_drown_row->on_toggle(true);
        no_ragdoll_row->on_toggle(true);
        trainer.on_script_tick(0.016);
    }

    // 6d. Traffic & Population Density Controls (1.0.2.1 binary-verified):
    //     - Ghost Town Mode (0x Traffic & Peds) emits 0.0f across all traffic & ped density natives
    //     - Traffic Density Multiplier (3.0x) raises persistent VEHICLE::_SET_VEHICLE_DENSITY_MULTIPLIER_CAP(3.0f)
    //       alongside SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME(3.0f) + SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME(3.0f)
    //     - Ped Crowd Density Multiplier (3.0x) calls unclamped SET_PED_DENSITY_MULTIPLIER_THIS_FRAME(3.0f)
    //       + clamped SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME(1.0f)
    //     - Quick Presets (Rush Hour Chaos 3x / Normal Population 1x)
    //     - Clear Area Around Player (100m) emits exact 4-cell MISC::CLEAR_AREA (packed 16B Vec3, f32 100.0f, u64 clearFlagsMask)
    {
        auto unpack_f32_pop = [](uint64_t cell) noexcept -> float {
            float v = 0.0f;
            const uint32_t bits = static_cast<uint32_t>(cell);
            std::memcpy(&v, &bits, sizeof(v));
            return v;
        };
        auto unpack_vec3_pop = [](uint64_t lo, uint64_t hi) noexcept -> vise::Vec3 {
            float x = 0.0f, y = 0.0f, z = 0.0f;
            const uint32_t bx = static_cast<uint32_t>(lo & 0xFFFFFFFFu);
            const uint32_t by = static_cast<uint32_t>(lo >> 32u);
            const uint32_t bz = static_cast<uint32_t>(hi & 0xFFFFFFFFu);
            std::memcpy(&x, &bx, sizeof(x));
            std::memcpy(&y, &by, sizeof(y));
            std::memcpy(&z, &bz, sizeof(z));
            return {x, y, z};
        };

        const MenuPage world_page = trainer.build_page("world");
        const MenuRow* pop_sub = find_row(world_page, "Traffic & Population");
        CHECK(pop_sub != nullptr && pop_sub->kind == RowKind::Submenu && pop_sub->target_menu == "world_pop");

        MenuPage pop_page = trainer.build_page("world_pop");
        CHECK(pop_page.id == "world_pop");
        const MenuRow* ghost_row    = find_row(pop_page, "Ghost Town Mode (0x Traffic & Peds)");
        const MenuRow* rush_row     = find_row(pop_page, "Quick Preset: Rush Hour Chaos (3x Traffic & Crowds)");
        const MenuRow* normal_row   = find_row(pop_page, "Quick Preset: Normal Population (1x)");
        const MenuRow* traffic_row  = find_row(pop_page, "Traffic Density Multiplier");
        const MenuRow* parked_row   = find_row(pop_page, "Parked Vehicle Density");
        const MenuRow* ped_row      = find_row(pop_page, "Ped Crowd Density Multiplier");
        const MenuRow* scen_row     = find_row(pop_page, "Scenario Ped Density");
        const MenuRow* clear100_row = find_row(pop_page, "Clear Area Around Player (100m)");
        CHECK(ghost_row != nullptr && ghost_row->kind == RowKind::Toggle && ghost_row->on_toggle);
        CHECK(rush_row != nullptr && rush_row->kind == RowKind::Action && rush_row->on_activate);
        CHECK(normal_row != nullptr && normal_row->kind == RowKind::Action && normal_row->on_activate);
        CHECK(traffic_row != nullptr && traffic_row->kind == RowKind::FloatSlider &&
              approx_eq(traffic_row->float_min, 0.0f) && approx_eq(traffic_row->float_max, 3.0f) &&
              approx_eq(traffic_row->float_val, 1.0f) && traffic_row->on_float);
        CHECK(parked_row != nullptr && parked_row->kind == RowKind::FloatSlider &&
              approx_eq(parked_row->float_min, 0.0f) && approx_eq(parked_row->float_max, 3.0f));
        CHECK(ped_row != nullptr && ped_row->kind == RowKind::FloatSlider &&
              approx_eq(ped_row->float_min, 0.0f) && approx_eq(ped_row->float_max, 3.0f) &&
              approx_eq(ped_row->float_val, 1.0f) && ped_row->on_float);
        CHECK(scen_row != nullptr && scen_row->kind == RowKind::FloatSlider &&
              approx_eq(scen_row->float_min, 0.0f) && approx_eq(scen_row->float_max, 1.0f));
        CHECK(clear100_row != nullptr && clear100_row->kind == RowKind::Action && clear100_row->on_activate);

        // (a) Ghost Town Mode ON -> emits 0.0f across all traffic & ped density natives + sweeps ambient pop.
        mock.calls.clear();
        ghost_row->on_toggle(true);
        trainer.on_script_tick(0.016);

        const auto* c_gt_cap = find_last_call(natives::hash::SET_VEHICLE_DENSITY_MULTIPLIER_CAP);
        const auto* c_gt_veh = find_last_call(natives::hash::SET_VEHICLE_DENSITY_MULT_FRAME);
        const auto* c_gt_rnd = find_last_call(natives::hash::SET_RANDOM_VEH_DENSITY_MULT_FRAME);
        const auto* c_gt_prk = find_last_call(natives::hash::SET_PARKED_VEH_DENSITY_MULT_FRAME);
        const auto* c_gt_rds = find_last_call(natives::hash::SET_VEHICLE_DENSITY_ON_ROADS_FRAME);
        const auto* c_gt_ped = find_last_call(natives::hash::SET_PED_DENSITY_MULT_FRAME);
        const auto* c_gt_scn = find_last_call(natives::hash::SET_SCENARIO_PED_DENSITY_FRAME);
        const auto* c_gt_wnd = find_last_call(natives::hash::SET_WANDERING_PED_DENSITY_FRAME);
        const auto* c_gt_cv  = find_last_call(natives::hash::CLEAR_AMBIENT_VEHICLE_POPULATION);
        const auto* c_gt_cp  = find_last_call(natives::hash::CLEAR_ALL_PED_POPULATION);
        CHECK(c_gt_cap != nullptr && c_gt_cap->arg_count == 1u && approx_eq(unpack_f32_pop(c_gt_cap->args[0]), 0.0f));
        CHECK(c_gt_veh != nullptr && c_gt_veh->arg_count == 1u && approx_eq(unpack_f32_pop(c_gt_veh->args[0]), 0.0f));
        CHECK(c_gt_rnd != nullptr && c_gt_rnd->arg_count == 1u && approx_eq(unpack_f32_pop(c_gt_rnd->args[0]), 0.0f));
        CHECK(c_gt_prk != nullptr && c_gt_prk->arg_count == 1u && approx_eq(unpack_f32_pop(c_gt_prk->args[0]), 0.0f));
        CHECK(c_gt_rds != nullptr && c_gt_rds->arg_count == 1u && approx_eq(unpack_f32_pop(c_gt_rds->args[0]), 0.0f));
        CHECK(c_gt_ped != nullptr && c_gt_ped->arg_count == 1u && approx_eq(unpack_f32_pop(c_gt_ped->args[0]), 0.0f));
        CHECK(c_gt_scn != nullptr && c_gt_scn->arg_count == 1u && approx_eq(unpack_f32_pop(c_gt_scn->args[0]), 0.0f));
        CHECK(c_gt_wnd != nullptr && c_gt_wnd->arg_count == 1u && approx_eq(unpack_f32_pop(c_gt_wnd->args[0]), 0.0f));
        CHECK(c_gt_cv != nullptr && c_gt_cv->arg_count == 0u);
        CHECK(c_gt_cp != nullptr && c_gt_cp->arg_count == 3u &&
              c_gt_cp->args[0] == 1u && c_gt_cp->args[1] == 1u && c_gt_cp->args[2] == 1u);

        // Turn Ghost Town OFF -> restores persistent vehicle cap to 1.0f.
        mock.calls.clear();
        ghost_row->on_toggle(false);
        trainer.on_script_tick(0.016);
        const auto* c_gt_off_cap = find_last_call(natives::hash::SET_VEHICLE_DENSITY_MULTIPLIER_CAP);
        CHECK(c_gt_off_cap != nullptr && c_gt_off_cap->arg_count == 1u &&
              approx_eq(unpack_f32_pop(c_gt_off_cap->args[0]), 1.0f));

        // (b) 3.0x Traffic Density Multiplier + 3.0x Ped Crowd Density Multiplier.
        mock.calls.clear();
        traffic_row->on_float(5.0f); // Out-of-range clamps cleanly to 3.0f.
        ped_row->on_float(3.0f);
        trainer.on_script_tick(0.016);

        const auto* c_3x_cap = find_last_call(natives::hash::SET_VEHICLE_DENSITY_MULTIPLIER_CAP);
        const auto* c_3x_veh = find_last_call(natives::hash::SET_VEHICLE_DENSITY_MULT_FRAME);
        const auto* c_3x_rnd = find_last_call(natives::hash::SET_RANDOM_VEH_DENSITY_MULT_FRAME);
        const auto* c_3x_rds = find_last_call(natives::hash::SET_VEHICLE_DENSITY_ON_ROADS_FRAME);
        const auto* c_3x_ped = find_last_call(natives::hash::SET_PED_DENSITY_MULT_FRAME);
        const auto* c_3x_scn = find_last_call(natives::hash::SET_SCENARIO_PED_DENSITY_FRAME);
        CHECK(c_3x_cap != nullptr && c_3x_cap->arg_count == 1u && approx_eq(unpack_f32_pop(c_3x_cap->args[0]), 3.0f));
        CHECK(c_3x_veh != nullptr && c_3x_veh->arg_count == 1u && approx_eq(unpack_f32_pop(c_3x_veh->args[0]), 3.0f));
        CHECK(c_3x_rnd != nullptr && c_3x_rnd->arg_count == 1u && approx_eq(unpack_f32_pop(c_3x_rnd->args[0]), 3.0f));
        CHECK(c_3x_rds != nullptr && c_3x_rds->arg_count == 1u && approx_eq(unpack_f32_pop(c_3x_rds->args[0]), 3.0f));
        CHECK(c_3x_ped != nullptr && c_3x_ped->arg_count == 1u && approx_eq(unpack_f32_pop(c_3x_ped->args[0]), 3.0f));
        // Scenario ped setter is reduction-only in 1.0.2.1 -> must be clamped to [0.0f..1.0f]!
        CHECK(c_3x_scn != nullptr && c_3x_scn->arg_count == 1u && approx_eq(unpack_f32_pop(c_3x_scn->args[0]), 1.0f));

        // Quick Preset: Normal Population (1x) restores persistent cap to 1.0f.
        mock.calls.clear();
        normal_row->on_activate();
        trainer.on_script_tick(0.016);
        const auto* c_norm_cap = find_last_call(natives::hash::SET_VEHICLE_DENSITY_MULTIPLIER_CAP);
        CHECK(c_norm_cap != nullptr && c_norm_cap->arg_count == 1u &&
              approx_eq(unpack_f32_pop(c_norm_cap->args[0]), 1.0f));

        // (c) Clear Area Around Player (100m) -> exact 4-cell MISC::CLEAR_AREA with packed 16B Vec3 & u64 mask.
        mock.calls.clear();
        clear100_row->on_activate();
        trainer.on_script_tick(0.016);
        const auto* c_clr_area = find_last_call(natives::hash::CLEAR_AREA);
        CHECK(c_clr_area != nullptr && c_clr_area->arg_count == 4u);
        if (c_clr_area) {
            const vise::Vec3 pos = unpack_vec3_pop(c_clr_area->args[0], c_clr_area->args[1]);
            CHECK(approx_eq(pos.x, -100.0f) && approx_eq(pos.y, 200.0f) && approx_eq(pos.z, 25.0f));
            CHECK(approx_eq(unpack_f32_pop(c_clr_area->args[2]), 100.0f));
            CHECK(c_clr_area->args[3] == 0x00000007FF7FDD37ULL);
        }
        const auto* c_clr_peds = find_last_call(natives::hash::CLEAR_AREA_OF_PEDS);
        CHECK(c_clr_peds != nullptr && c_clr_peds->arg_count == 6u &&
              approx_eq(unpack_f32_pop(c_clr_peds->args[2]), 100.0f) &&
              c_clr_peds->args[3] == 1u && c_clr_peds->args[4] == 0u &&
              static_cast<int32_t>(c_clr_peds->args[5]) == 0);

        // (d) Activate Rush Hour Chaos (3x) and leave it active so section 7 verifies shutdown_restore() resets cap to 1.0f!
        mock.calls.clear();
        rush_row->on_activate();
        trainer.on_script_tick(0.016);
        const auto* c_rush_cap = find_last_call(natives::hash::SET_VEHICLE_DENSITY_MULTIPLIER_CAP);
        const auto* c_rush_veh = find_last_call(natives::hash::SET_VEHICLE_DENSITY_MULT_FRAME);
        const auto* c_rush_fv  = find_last_call(natives::hash::INSTANTLY_FILL_VEHICLE_POPULATION);
        const auto* c_rush_fp  = find_last_call(natives::hash::INSTANTLY_FILL_PED_POPULATION);
        CHECK(c_rush_cap != nullptr && approx_eq(unpack_f32_pop(c_rush_cap->args[0]), 3.0f));
        CHECK(c_rush_veh != nullptr && approx_eq(unpack_f32_pop(c_rush_veh->args[0]), 3.0f));
        CHECK(c_rush_fv != nullptr && c_rush_fv->arg_count == 0u);
        CHECK(c_rush_fp != nullptr && c_rush_fp->arg_count == 0u);
    }

    // 7. shutdown_restore restores max wanted level to 6, stops any active load scene via
    //    STREAMING::LOAD_SCENE_STOP (0x63C1863CA574FEE6), restores minimap override, clears
    //    combat cheats / damage modifiers / longarm carry limit, restores weather / wetness /
    //    Beaufort (-1) / global water height (0.0f) / calmed wave scaler (1.0f), and clears
    //    all 1.0.2.1 ePedScriptConfigFlags & ragdoll flags.
    {
        // Start an in-flight teleport so shutdown_restore must stop the active load scene cleanly.
        mock.load_scene_loaded = false;
        trainer.trigger_quick_waypoint();
        trainer.on_script_tick(0.016);
        CHECK(mock.load_scene_active);

        mock.calls.clear();
        trainer.shutdown_restore();
        const auto* c_ls_stop = find_last_call(natives::hash::LOAD_SCENE_STOP);
        CHECK(c_ls_stop != nullptr && c_ls_stop->arg_count == 0u);
        CHECK(!mock.load_scene_active);
        constexpr uint64_t kMisnamedNewLoadSceneStop = 0x0027EED4D15D9B32ULL;
        constexpr uint64_t kForbiddenIncomingTotalDamageMod = 0xF14EF1058EFF53D6ULL;
        constexpr uint64_t kOrphanedSetRainHash = 0xD97CF029E6C203FAULL;
        constexpr uint64_t kRemovedSetPedResetFlag = 0xC1E8A365BF3B29F2ULL;
        constexpr uint64_t kRemovedGetPedResetFlag = 0xAF9E59B1B1FBF2A0ULL;
        constexpr uint64_t kRemovedSetPedSuffersCritHits = 0xEBD76F2359F190ACULL;
        constexpr uint64_t kRemovedSetPedToRagdoll = 0xAE99FB955581844AULL;
        CHECK(find_last_call(kMisnamedNewLoadSceneStop) == nullptr);
        CHECK(find_last_call(kForbiddenIncomingTotalDamageMod) == nullptr);
        CHECK(find_last_call(kOrphanedSetRainHash) == nullptr);
        CHECK(find_last_call(kRemovedSetPedResetFlag) == nullptr);
        CHECK(find_last_call(kRemovedGetPedResetFlag) == nullptr);
        CHECK(find_last_call(kRemovedSetPedSuffersCritHits) == nullptr);
        CHECK(find_last_call(kRemovedSetPedToRagdoll) == nullptr);

        auto find_last_pcf_restore = [&](int32_t flag_id) -> const RecordedCall* {
            for (auto it = mock.calls.rbegin(); it != mock.calls.rend(); ++it) {
                if (it->hash == natives::hash::SET_PED_CONFIG_FLAG &&
                    it->arg_count == 4u &&
                    static_cast<int32_t>(it->args[2]) == flag_id) {
                    return &(*it);
                }
            }
            return nullptr;
        };
        CHECK(find_last_pcf_restore(32) == nullptr);
        const auto* c_pcf_sb_rst = find_last_pcf_restore(6);
        CHECK(c_pcf_sb_rst != nullptr && c_pcf_sb_rst->args[0] == mock.ped.lo &&
              c_pcf_sb_rst->args[1] == mock.ped.hi && c_pcf_sb_rst->args[3] == 0u);
        const auto* c_bike_rst = find_last_call(natives::hash::SET_PED_CAN_BE_KNOCKED_OFF_VEHICLE);
        CHECK(c_bike_rst != nullptr && c_bike_rst->arg_count == 3u &&
              c_bike_rst->args[0] == mock.ped.lo && c_bike_rst->args[1] == mock.ped.hi &&
              static_cast<int32_t>(c_bike_rst->args[2]) == 0);
        const auto* c_pcf_shuf_rst = find_last_pcf_restore(51);
        CHECK(c_pcf_shuf_rst != nullptr && c_pcf_shuf_rst->args[0] == mock.ped.lo &&
              c_pcf_shuf_rst->args[1] == mock.ped.hi && c_pcf_shuf_rst->args[3] == 0u);
        const auto* c_pcf_crit_rst = find_last_pcf_restore(209);
        CHECK(c_pcf_crit_rst != nullptr && c_pcf_crit_rst->args[0] == mock.ped.lo &&
              c_pcf_crit_rst->args[1] == mock.ped.hi && c_pcf_crit_rst->args[3] == 0u);
        const auto* c_pcf_drown_rst = find_last_pcf_restore(211);
        CHECK(c_pcf_drown_rst != nullptr && c_pcf_drown_rst->args[0] == mock.ped.lo &&
              c_pcf_drown_rst->args[1] == mock.ped.hi && c_pcf_drown_rst->args[3] == 1u);
        const auto* c_pcf_stam_rst = find_last_pcf_restore(540);
        CHECK(c_pcf_stam_rst != nullptr && c_pcf_stam_rst->args[0] == mock.ped.lo &&
              c_pcf_stam_rst->args[1] == mock.ped.hi && c_pcf_stam_rst->args[3] == 0u);
        const auto* c_rag_rst = find_last_call(natives::hash::SET_PED_CAN_RAGDOLL);
        CHECK(c_rag_rst != nullptr && c_rag_rst->arg_count == 3u &&
              c_rag_rst->args[0] == mock.ped.lo && c_rag_rst->args[1] == mock.ped.hi && c_rag_rst->args[2] == 1u);
        const auto* c_rag_imp_rst = find_last_call(natives::hash::SET_PED_CAN_RAGDOLL_FROM_PLAYER_IMPACT);
        CHECK(c_rag_imp_rst != nullptr && c_rag_imp_rst->arg_count == 3u &&
              c_rag_imp_rst->args[0] == mock.ped.lo && c_rag_imp_rst->args[1] == mock.ped.hi && c_rag_imp_rst->args[2] == 1u);

        auto unpack_f32_restore = [](uint64_t cell) noexcept -> float {
            float v = 0.0f;
            const uint32_t bits = static_cast<uint32_t>(cell);
            std::memcpy(&v, &bits, sizeof(v));
            return v;
        };
        const auto* c_weather_rst = find_last_call(natives::hash::SET_CURR_WEATHER_STATE);
        CHECK(c_weather_rst != nullptr && c_weather_rst->arg_count == 4u &&
              static_cast<uint32_t>(c_weather_rst->args[0]) == mock.weather_prev_hash &&
              static_cast<uint32_t>(c_weather_rst->args[1]) == mock.weather_next_hash &&
              approx_eq(unpack_f32_restore(c_weather_rst->args[2]), mock.weather_blend) &&
              c_weather_rst->args[3] == (mock.weather_frozen ? 1u : 0u));
        const auto* c_wet_clr = find_last_call(natives::hash::CLEAR_WETNESS_OVERRIDE);
        CHECK(c_wet_clr != nullptr && c_wet_clr->arg_count == 0u);
        const auto* c_beaufort_rst = find_last_call(natives::hash::OVERRIDE_OCEAN_BEAUFORT_SCALE);
        CHECK(c_beaufort_rst != nullptr && c_beaufort_rst->arg_count == 2u &&
              static_cast<int32_t>(c_beaufort_rst->args[0]) == -1 && c_beaufort_rst->args[1] == 0u);
        const auto* c_flood_rst = find_last_call(natives::hash::SET_GLOBAL_WATER_HEIGHT_OFFSET);
        CHECK(c_flood_rst != nullptr && c_flood_rst->arg_count == 1u &&
              approx_eq(unpack_f32_restore(c_flood_rst->args[0]), 0.0f));
        const auto* c_calmed_rst = find_last_call(natives::hash::SET_CALMED_WAVE_HEIGHT_SCALER);
        CHECK(c_calmed_rst != nullptr && c_calmed_rst->arg_count == 1u &&
              approx_eq(unpack_f32_restore(c_calmed_rst->args[0]), 1.0f));
        const auto* c_veh_cap_rst = find_last_call(natives::hash::SET_VEHICLE_DENSITY_MULTIPLIER_CAP);
        CHECK(c_veh_cap_rst != nullptr && c_veh_cap_rst->arg_count == 1u &&
              approx_eq(unpack_f32_restore(c_veh_cap_rst->args[0]), 1.0f));
        const MenuPage pop_after_rst = trainer.build_page("world_pop");
        const MenuRow* traffic_after_rst = find_row(pop_after_rst, "Traffic Density Multiplier");
        const MenuRow* ghost_after_rst = find_row(pop_after_rst, "Ghost Town Mode (0x Traffic & Peds)");
        CHECK(traffic_after_rst != nullptr && approx_eq(traffic_after_rst->float_val, 1.0f));
        CHECK(ghost_after_rst != nullptr && ghost_after_rst->bool_val == false);
        const auto* c_mm_restore = find_last_call(natives::hash::SET_SHOW_MINIMAP_OVERRIDE);
        CHECK(c_mm_restore != nullptr && c_mm_restore->arg_count == 1u && c_mm_restore->args[0] == 1u);
        const auto* c_max_w = find_last_call(natives::hash::SET_MAX_WANTED_LEVEL);
        CHECK(c_max_w != nullptr && c_max_w->arg_count == 1u && static_cast<int32_t>(c_max_w->args[0]) == 6);
        const auto* c_pinv = find_last_call(natives::hash::SET_PLAYER_INVINCIBLE);
        CHECK(c_pinv != nullptr && c_pinv->arg_count == 2u &&
              static_cast<int32_t>(c_pinv->args[0]) == mock.player_id && c_pinv->args[1] == 0u);
        const auto* c_exp_rst = find_last_call(natives::hash::SET_EXPLOSIVE_AMMO_CHEAT);
        CHECK(c_exp_rst != nullptr && c_exp_rst->arg_count == 2u &&
              static_cast<int32_t>(c_exp_rst->args[0]) == mock.player_id && c_exp_rst->args[1] == 0u);
        const auto* c_fire_rst = find_last_call(natives::hash::SET_FORCE_PLAYER_CHEAT_FLAG);
        CHECK(c_fire_rst != nullptr && c_fire_rst->arg_count == 2u &&
              static_cast<int32_t>(c_fire_rst->args[0]) == mock.player_id && c_fire_rst->args[1] == 0u);
        const auto* c_ia_rst = find_last_call(natives::hash::SET_PED_INFINITE_AMMO_ALL);
        CHECK(c_ia_rst != nullptr && c_ia_rst->arg_count == 3u &&
              c_ia_rst->args[0] == mock.ped.lo && c_ia_rst->args[1] == mock.ped.hi && c_ia_rst->args[2] == 0u);
        const auto* c_nr_rst = find_last_call(natives::hash::SET_PED_INFINITE_AMMO_CLIP);
        CHECK(c_nr_rst != nullptr && c_nr_rst->arg_count == 3u &&
              c_nr_rst->args[0] == mock.ped.lo && c_nr_rst->args[1] == mock.ped.hi && c_nr_rst->args[2] == 0u);
        uint32_t dmg_rst_mask = 0u;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_DAMAGE_MODIFIER_FOR_DAMAGE_TYPE) {
                float mult = 0.0f;
                const uint32_t bits = static_cast<uint32_t>(c.args[3]);
                std::memcpy(&mult, &bits, sizeof(mult));
                CHECK(approx_eq(mult, 1.0f));
                const int32_t dt = static_cast<int32_t>(c.args[2]);
                if (dt >= 0 && dt <= 18) {
                    dmg_rst_mask |= (1u << static_cast<uint32_t>(dt));
                }
            }
        }
        CHECK(dmg_rst_mask == 0x7FFFFu);
        const auto* c_longarm_rst = find_last_call(natives::hash::SET_LONGARM_CARRY_LIMIT);
        CHECK(c_longarm_rst != nullptr && c_longarm_rst->arg_count == 2u &&
              static_cast<int32_t>(c_longarm_rst->args[0]) == mock.inventory_id &&
              static_cast<uint32_t>(c_longarm_rst->args[1]) == 2u);
        const auto* c_longarm_reset_fn = find_last_call(natives::hash::RESET_LONGARM_CARRY_LIMIT);
        CHECK(c_longarm_reset_fn != nullptr && c_longarm_reset_fn->arg_count == 1u &&
              static_cast<int32_t>(c_longarm_reset_fn->args[0]) == mock.inventory_id);
        const auto* c_pol = find_last_call(natives::hash::SET_POLICE_IGNORE_PLAYER);
        CHECK(c_pol != nullptr && c_pol->arg_count == 3u &&
              c_pol->args[0] == mock.ped.lo && c_pol->args[1] == mock.ped.hi && c_pol->args[2] == 0u);
        const auto* c_all = find_last_call(natives::hash::SET_EVERYONE_IGNORE_PLAYER);
        CHECK(c_all != nullptr && c_all->arg_count == 3u &&
              c_all->args[0] == mock.ped.lo && c_all->args[1] == mock.ped.hi && c_all->args[2] == 0u);
    }

    trainer.detach_host();
}

void test_menu_settings_and_bookmarks() {
    using namespace vise_menu;

    // 1. Leonida region classification across all 6 verified sectors + out-of-bounds / NaN.
    {
        CHECK(std::string(classify_leonida_region(-1102.21f, 789.84f)) == "Vice City");
        CHECK(std::string(classify_leonida_region(-488.0f, 1252.0f)) == "Vice City");
        CHECK(std::string(classify_leonida_region(-2275.58f, -5708.98f)) == "Vice Beach / Keys");
        CHECK(std::string(classify_leonida_region(123.02f, -1631.72f)) == "Vice Beach / Keys");
        CHECK(std::string(classify_leonida_region(-3066.57f, -3686.25f)) == "South Coast");
        CHECK(std::string(classify_leonida_region(-4495.0f, -3739.0f)) == "South Coast");
        CHECK(std::string(classify_leonida_region(-6373.7f, 3844.0f)) == "Port Gellhorn");
        CHECK(std::string(classify_leonida_region(-5366.2f, 3482.3f)) == "Leonida Highlands");
        CHECK(std::string(classify_leonida_region(-2868.0f, 6081.0f)) == "Leonida Highlands");
        CHECK(std::string(classify_leonida_region(25000.0f, 0.0f)) == "Out of Bounds");
        CHECK(std::string(classify_leonida_region(std::numeric_limits<float>::quiet_NaN(), 0.0f)) == "Out of Bounds");
        CHECK(std::string(classify_leonida_region(0.0f, std::numeric_limits<float>::infinity())) == "Out of Bounds");
    }

    // Create an isolated temp folder for persistence / atomic write tests.
    std::error_code ec;
    const auto stamp = static_cast<unsigned long long>(
        std::chrono::steady_clock::now().time_since_epoch().count());
    const std::filesystem::path temp_root =
        std::filesystem::temp_directory_path(ec) /
        ("vise_menu_settings_test_" + std::to_string(stamp));
    std::filesystem::create_directories(temp_root, ec);
    CHECK(!ec && std::filesystem::exists(temp_root));

    // 2. Path resolution next to vise-menu.asi & path-safety checks.
    {
        const auto next_to_asi = resolve_settings_path_from_paths(
            temp_root / L"plugins" / L"vise-menu.asi",
            temp_root / L"fallback");
        CHECK(next_to_asi == (temp_root / L"plugins" / L"vise-menu-settings.json"));

        const auto fallback_only = resolve_settings_path_from_paths({}, temp_root / L"fallback");
        CHECK(fallback_only == (temp_root / L"fallback" / L"vise-menu-settings.json"));

        // Reject traversal paths, empty paths, and directory targets.
        MenuSettingsStore unsafe_traversal(temp_root / L".." / L"escape.json");
        CHECK(!unsafe_traversal.save());
        CHECK(!unsafe_traversal.load());

        MenuSettingsStore empty_path_store(std::filesystem::path{});
        CHECK(!empty_path_store.save());
        CHECK(!empty_path_store.load());

        MenuSettingsStore dir_target_store(temp_root);
        CHECK(!dir_target_store.save());
        CHECK(!dir_target_store.load());
    }

    // 3. Round-trip save/load of settings, favorite tuning sliders, and bookmarks + atomic write check.
    const std::filesystem::path settings_file = temp_root / L"vise-menu-settings.json";
    {
        MenuSettingsStore store(settings_file);
        MenuProfileData prof{};
        prof.ui.theme = static_cast<int>(ThemeId::ViceDusk);
        prof.ui.pos_x = 0.04f;
        prof.ui.pos_y = 0.06f;
        prof.ui.width = 0.25f;
        prof.ui.toggle_vk = 0x2D; // VK_INSERT
        prof.ui.picture_previews = false;
        prof.ui.show_telemetry_hud = true;
        prof.ui.gamepad_enabled = false;
        prof.ui.gamepad_combo = 2;
        prof.ui.sound_haptics = false;

        prof.prefs.speedometer_enabled = true;
        prof.prefs.speed_use_mph = true;
        prof.prefs.fast_run_mult = 2.25f;
        prof.prefs.super_jump = true;
        prof.prefs.boost_speed = 120.0f;
        prof.prefs.longarm_carry_limit = 14;
        prof.prefs.noclip_speed = 85.0f;
        prof.prefs.freecam_speed = 65.0f;
        store.set_data(prof);

        const auto bm1 = store.add_bookmark(-1102.21f, 789.84f, 5.5f, 1.25f);
        CHECK(bm1.has_value() && bm1->name == "Vice City #1");
        const auto bm2 = store.add_bookmark(-6373.7f, 3844.0f, 17.5f, -0.5f);
        CHECK(bm2.has_value() && bm2->name == "Port Gellhorn #2");
        const auto bm3 = store.add_bookmark(-2275.58f, -5708.98f, 4.33f, 2.0f, "Custom } ] \"Keys\" Spot");
        CHECK(bm3.has_value() && bm3->name == "Custom } ] \"Keys\" Spot");

        CHECK(store.save());
        // Atomic write must leave no lingering .tmp file.
        std::filesystem::path tmp_file = settings_file;
        tmp_file += L".tmp";
        CHECK(std::filesystem::exists(settings_file));
        CHECK(!std::filesystem::exists(tmp_file));

        // Second atomic overwrite replaces cleanly.
        CHECK(store.save());
        CHECK(!std::filesystem::exists(tmp_file));

        MenuSettingsStore reloaded(settings_file);
        CHECK(reloaded.load());
        const auto& got = reloaded.data();
        CHECK(got.ui.theme == static_cast<int>(ThemeId::ViceDusk));
        CHECK(approx_eq(got.ui.pos_x, 0.04f));
        CHECK(approx_eq(got.ui.pos_y, 0.06f));
        CHECK(approx_eq(got.ui.width, 0.25f));
        CHECK(got.ui.toggle_vk == 0x2D);
        CHECK(!got.ui.picture_previews);
        CHECK(got.ui.show_telemetry_hud == true);
        CHECK(got.ui.gamepad_enabled == false);
        CHECK(got.ui.gamepad_combo == 2);
        CHECK(got.ui.sound_haptics == false);

        CHECK(got.prefs.speedometer_enabled == true);
        CHECK(got.prefs.speed_use_mph == true);
        CHECK(got.prefs.speedometer_mode() == 2);
        CHECK(approx_eq(got.prefs.fast_run_mult, 2.25f));
        CHECK(got.prefs.super_jump == true);
        CHECK(approx_eq(got.prefs.boost_speed, 120.0f));
        CHECK(got.prefs.longarm_carry_limit == 14);
        CHECK(approx_eq(got.prefs.noclip_speed, 85.0f));
        CHECK(approx_eq(got.prefs.freecam_speed, 65.0f));

        CHECK(got.bookmarks.size() == 3u);
        if (got.bookmarks.size() == 3u) {
            CHECK(got.bookmarks[0].name == "Vice City #1");
            CHECK(approx_eq(got.bookmarks[0].x, -1102.21f, 0.01f));
            CHECK(approx_eq(got.bookmarks[0].heading_rad, 1.25f, 0.001f));
            CHECK(got.bookmarks[1].name == "Port Gellhorn #2");
            CHECK(got.bookmarks[2].name == "Custom } ] \"Keys\" Spot");
        }
    }

    // 4. Corrupt / truncated / empty file graceful fallback.
    {
        const std::filesystem::path corrupt_file = temp_root / L"corrupt-settings.json";
        auto write_raw = [&](std::string_view text) {
            std::ofstream ofs(corrupt_file, std::ios::binary | std::ios::trunc);
            ofs.write(text.data(), static_cast<std::streamsize>(text.size()));
        };

        // Truncated JSON mid-object
        write_raw("{\"version\": 1, \"ui\": {\"theme\": 2, \"pos_x\": 0.05");
        MenuSettingsStore s_trunc(corrupt_file);
        CHECK(!s_trunc.load());
        CHECK(s_trunc.data().ui.theme == static_cast<int>(ThemeId::ClassicBlue));
        CHECK(s_trunc.bookmarks().empty());

        // Garbage bytes
        write_raw("not valid json {{{ !!!");
        MenuSettingsStore s_garb(corrupt_file);
        CHECK(!s_garb.load());
        CHECK(s_garb.data().prefs.longarm_carry_limit == 2);

        // Empty file
        write_raw("");
        MenuSettingsStore s_empty(corrupt_file);
        CHECK(!s_empty.load());

        // Missing file
        MenuSettingsStore s_missing(temp_root / L"does-not-exist.json");
        CHECK(!s_missing.load());
        CHECK(s_missing.data().ui.theme == static_cast<int>(ThemeId::ClassicBlue));
    }

    // 5. Max bookmark cap (64), non-finite rejection, and delete operations.
    {
        MenuSettingsStore cap_store(temp_root / L"cap-settings.json");
        CHECK(!cap_store.add_bookmark(std::numeric_limits<float>::quiet_NaN(), 0.0f, 0.0f, 0.0f).has_value());
        CHECK(!cap_store.add_bookmark(0.0f, std::numeric_limits<float>::infinity(), 0.0f, 0.0f).has_value());

        for (std::size_t i = 0u; i < MenuSettingsStore::kMaxBookmarks; ++i) {
            const auto added = cap_store.add_bookmark(-1100.0f + static_cast<float>(i), 780.0f, 5.0f, 0.25f);
            CHECK(added.has_value());
        }
        CHECK(cap_store.bookmarks().size() == MenuSettingsStore::kMaxBookmarks);
        // 65th bookmark must be rejected cleanly at cap.
        CHECK(!cap_store.add_bookmark(-1100.0f, 780.0f, 5.0f, 0.0f).has_value());
        CHECK(cap_store.bookmarks().size() == MenuSettingsStore::kMaxBookmarks);

        // Delete middle bookmark & last bookmark.
        std::string removed;
        CHECK(cap_store.delete_bookmark(10u, &removed));
        CHECK(removed == "Vice City #11");
        CHECK(cap_store.bookmarks().size() == 63u);

        CHECK(cap_store.delete_last_bookmark(&removed));
        CHECK(removed == "Vice City #64");
        CHECK(cap_store.bookmarks().size() == 62u);

        // Out-of-bounds delete returns false safely.
        CHECK(!cap_store.delete_bookmark(999u));

        // Adding another bookmark after deletion succeeds with a unique name.
        const auto after_del = cap_store.add_bookmark(-6373.7f, 3844.0f, 17.5f, 0.0f);
        CHECK(after_del.has_value());
        CHECK(after_del->name.rfind("Port Gellhorn #", 0) == 0);
        CHECK(cap_store.bookmarks().size() == 63u);
    }

    // 6. Live Diagnostics page builder + Trainer Saved Bookmarks & Settings wiring.
    {
        struct DiagMockHost {
            vise::NativeHandle ped{0xA101u, 0xB202u};
            vise::NativeHandle veh{0xC303u, 0xD404u};
            bool in_vehicle = true;
            float px = -6373.7f;
            float py = 3844.0f;
            float pz = 17.5f;
            float heading_rad = 1.5707963f; // 90.0 deg
            float speed_mps = 30.0f;        // 108.0 KM/H | 67.1 MPH
            float engine_rpm = 4200.0f;     // 4,200 RPM via GET_VEHICLE_ENVEFF_SCALE
            uint64_t veh_model = natives::model_hash64("banshee");
            float engine_health = 0.82f;    // 82%
            float fuel_cap = 65.0f;
            float fuel_lvl = 42.25f;        // 65%
            int32_t wanted = 3;
            uint32_t protag_hash = scarlett::kPersCharJason;
            uint32_t radio_hash = 0x12345678u;
            bool load_scene_started = false;
            std::vector<std::string> logs;

            static void VISE_CALL log_fn(void* user, vise_log_level_t, vise_str_view_t msg) noexcept {
                auto* st = static_cast<DiagMockHost*>(user);
                if (st && msg.data && msg.len > 0u) {
                    st->logs.emplace_back(msg.data, msg.len);
                }
            }
            static vise_status_t VISE_CALL query_cap_fn(void*, vise_str_view_t name, int32_t* out_present) noexcept {
                if (!out_present) {
                    return VISE_ERR_INVALID_ARG;
                }
                const std::string_view sv(name.data, name.len);
                *out_present = (sv == "natives") ? 1 : 0;
                return VISE_OK;
            }
            static vise_status_t VISE_CALL invoke_fn(void* user, uint64_t hash, vise_native_ctx_v1* nc) noexcept {
                auto* st = static_cast<DiagMockHost*>(user);
                if (!st || !nc) return VISE_ERR_INVALID_ARG;
                nc->return_count = 0u;
                auto ret_u64 = [&](uint64_t v) { nc->returns[0] = v; nc->return_count = 1u; };
                auto ret_i32 = [&](int32_t v) { ret_u64(static_cast<uint64_t>(static_cast<uint32_t>(v))); };
                auto ret_bool = [&](bool v) { ret_u64(v ? 1u : 0u); };
                auto ret_f32 = [&](float v) {
                    uint32_t bits = 0u;
                    std::memcpy(&bits, &v, sizeof(bits));
                    ret_u64(static_cast<uint64_t>(bits));
                };
                auto ret_handle = [&](vise::NativeHandle h) {
                    nc->returns[0] = h.lo;
                    nc->returns[1] = h.hi;
                    nc->return_count = 2u;
                };
                auto ret_vec3 = [&](float x, float y, float z) {
                    uint32_t bx = 0u, by = 0u, bz = 0u;
                    std::memcpy(&bx, &x, sizeof(bx));
                    std::memcpy(&by, &y, sizeof(by));
                    std::memcpy(&bz, &z, sizeof(bz));
                    nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
                    nc->returns[1] = static_cast<uint64_t>(bz);
                    nc->return_count = 2u;
                };

                switch (hash) {
                    case natives::hash::GET_PLAYER_PED:
                    case natives::hash::PLAYER_PED_ID:
                        ret_handle(st->ped);
                        break;
                    case natives::hash::DOES_ENTITY_EXIST:
                        ret_bool(true);
                        break;
                    case natives::hash::GET_VEHICLE_PED_IS_USING:
                        ret_handle(st->in_vehicle ? st->veh : vise::NativeHandle{});
                        break;
                    case natives::hash::GET_ENTITY_COORDS:
                        ret_vec3(st->px, st->py, st->pz);
                        break;
                    case natives::hash::GET_ENTITY_HEADING:
                        ret_f32(st->heading_rad);
                        break;
                    case natives::hash::GET_ENTITY_SPEED:
                        ret_f32(st->speed_mps);
                        break;
                    case natives::hash::GET_ENTITY_MODEL:
                        ret_u64(st->veh_model);
                        break;
                    case natives::hash::GET_VEHICLE_ENGINE_HEALTH:
                        ret_f32(st->engine_health);
                        break;
                    case natives::hash::GET_VEHICLE_ENVEFF_SCALE:
                        ret_f32(st->engine_rpm);
                        break;
                    case natives::hash::GET_VEHICLE_PETROL_CAPACITY_AND_LEVEL:
                        if (nc->arg_count >= 4u) {
                            auto* out_cap = reinterpret_cast<float*>(static_cast<uintptr_t>(nc->args[2]));
                            auto* out_lvl = reinterpret_cast<float*>(static_cast<uintptr_t>(nc->args[3]));
                            if (out_cap) *out_cap = st->fuel_cap;
                            if (out_lvl) *out_lvl = st->fuel_lvl;
                        }
                        break;
                    case natives::hash::GET_PLAYER_WANTED_LEVEL:
                        ret_i32(st->wanted);
                        break;
                    case natives::hash::GET_PLAYER_CHARACTER_HASH:
                        ret_u64(st->protag_hash);
                        break;
                    case natives::hash::GET_PLAYER_RADIO_STATION_HASH:
                        ret_u64(st->radio_hash);
                        break;
                    case natives::hash::GET_CLOCK_HOURS:
                        ret_i32(14);
                        break;
                    case natives::hash::GET_CLOCK_MINUTES:
                        ret_i32(30);
                        break;
                    case natives::hash::IS_PLAYER_SWITCH_IN_PROGRESS:
                    case natives::hash::IS_LOAD_SCENE_ACTIVE:
                        ret_bool(false);
                        break;
                    case natives::hash::LOAD_SCENE_START_SPHERE:
                        st->load_scene_started = true;
                        ret_bool(true);
                        break;
                    default:
                        break;
                }
                return VISE_OK;
            }
        };

        auto find_row = [](const MenuPage& page, std::string_view label) -> const MenuRow* {
            for (const auto& r : page.rows) {
                if (r.label == label) return &r;
            }
            return nullptr;
        };

        DiagMockHost mock{};
        vise_host_api_v1 host{};
        host.size = sizeof(host);
        host.abi_major = VISE_ABI_MAJOR;
        host.abi_minor = VISE_ABI_MINOR;
        host.ctx = &mock;
        host.log = &DiagMockHost::log_fn;
        host.query_capability = &DiagMockHost::query_cap_fn;
        host.invoke_native = &DiagMockHost::invoke_fn;

        const std::filesystem::path trainer_cfg = temp_root / L"trainer-profile.json";
        std::vector<std::string> toasts;

        Trainer trainer;
        trainer.set_settings_file_path(trainer_cfg);
        trainer.set_toast_sink([&](std::string msg) { toasts.push_back(std::move(msg)); });
        trainer.attach_host(&host);
        (void)trainer.load_settings();

        // Single live tick with menu open refreshes all diagnostics immediately.
        trainer.set_menu_input_state(true, false);
        trainer.on_script_tick(0.016);

        // Misc page links to Live Diagnostics.
        const MenuPage misc_page = trainer.build_page("misc");
        const MenuRow* diag_sub = find_row(misc_page, "Live Diagnostics");
        CHECK(diag_sub != nullptr && diag_sub->kind == RowKind::Submenu &&
              diag_sub->target_menu == "misc_diagnostics");

        // Verify all Live Diagnostics rows.
        const MenuPage diag_page = trainer.build_page("misc_diagnostics");
        CHECK(diag_page.id == "misc_diagnostics");
        const MenuRow* r_protag = find_row(diag_page, "Protagonist");
        const MenuRow* r_xyz    = find_row(diag_page, "Player XYZ");
        const MenuRow* r_hdg    = find_row(diag_page, "Heading");
        const MenuRow* r_region = find_row(diag_page, "Leonida Region");
        const MenuRow* r_vmodel = find_row(diag_page, "Vehicle Model Hash");
        const MenuRow* r_vspeed = find_row(diag_page, "Vehicle Speed");
        const MenuRow* r_vrpm   = find_row(diag_page, "Engine RPM");
        const MenuRow* r_veng   = find_row(diag_page, "Engine Health");
        const MenuRow* r_vfuel  = find_row(diag_page, "Fuel Level");
        const MenuRow* r_vplate = find_row(diag_page, "License Plate");
        const MenuRow* r_wanted = find_row(diag_page, "Wanted Level");
        const MenuRow* r_radio  = find_row(diag_page, "Active Radio Station");
        const MenuRow* r_luau   = find_row(diag_page, "Active Luau Scripts");
        const MenuRow* r_build  = find_row(diag_page, "VISE Menu Build");
        const MenuRow* r_log    = find_row(diag_page, "Log Full Telemetry Snapshot");
        const MenuRow* r_savebm = find_row(diag_page, "Save Current Spot to Bookmarks");

        CHECK(r_protag != nullptr && r_protag->right_text == "Jason (0x072B3FF4)");
        CHECK(r_xyz != nullptr && r_xyz->right_text == "-6373.7, 3844.0, 17.5");
        CHECK(r_hdg != nullptr && r_hdg->right_text.find("90.0 deg") != std::string::npos &&
              r_hdg->right_text.find("1.57 rad") != std::string::npos);
        CHECK(r_region != nullptr && r_region->right_text == "Port Gellhorn");
        CHECK(r_vmodel != nullptr && r_vmodel->right_text == "0x4892BE1F9E76DE37" &&
              r_vmodel->description.find("Banshee") != std::string::npos);
        CHECK(r_vspeed != nullptr && r_vspeed->right_text == "108 KM/H | 67 MPH");
        CHECK(r_vrpm != nullptr && r_vrpm->right_text == "4,200 RPM");
        CHECK(r_veng != nullptr && r_veng->right_text == "82%");
        CHECK(r_vfuel != nullptr && r_vfuel->right_text == "65%");
        CHECK(r_vplate != nullptr && r_vplate->right_text == "N/A");
        CHECK(r_wanted != nullptr && r_wanted->right_text == "3 / 6 Stars");
        CHECK(r_radio != nullptr && r_radio->right_text == "0x12345678");
        CHECK(r_luau != nullptr &&
              r_luau->right_text.find("/ " + std::to_string(kLuauActiveScriptLimit)) != std::string::npos &&
              r_luau->description.find("8-script") == std::string::npos &&
              r_luau->description.find("configured active script limit") != std::string::npos);
        CHECK(r_build != nullptr && r_build->right_text.find("1.0.2.1") != std::string::npos);
        CHECK(r_log != nullptr && r_log->on_activate);
        CHECK(r_savebm != nullptr && r_savebm->on_activate);

        // Quick action: Log Full Telemetry Snapshot -> logs to vise.log + toast.
        mock.logs.clear();
        toasts.clear();
        r_log->on_activate();
        bool found_telemetry_log = false;
        for (const auto& l : mock.logs) {
            if (l.find("telemetry:") != std::string::npos &&
                l.find("Jason(0x072B3FF4)") != std::string::npos &&
                l.find("Port Gellhorn") != std::string::npos) {
                found_telemetry_log = true;
            }
        }
        CHECK(found_telemetry_log);
        CHECK(!toasts.empty() && toasts.back().find("vise.log") != std::string::npos);

        // Quick action: Save Current Spot to Bookmarks -> persists auto-named Port Gellhorn #1.
        r_savebm->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(trainer.custom_bookmarks().size() == 1u);
        if (!trainer.custom_bookmarks().empty()) {
            CHECK(trainer.custom_bookmarks()[0].name == "Port Gellhorn #1");
        }

        // Teleport -> Saved Bookmarks lists the bookmark and triggers 1.0.2.1 async streaming warp.
        const MenuPage tp_page = trainer.build_page("teleport");
        const MenuRow* tp_bm_sub = find_row(tp_page, "Saved Bookmarks");
        CHECK(tp_bm_sub != nullptr && tp_bm_sub->target_menu == "tp_saved" &&
              tp_bm_sub->right_text == "1/64");

        const MenuPage bm_page = trainer.build_page("tp_saved");
        const MenuRow* bm_row = find_row(bm_page, "Port Gellhorn #1");
        CHECK(bm_row != nullptr && bm_row->on_activate && bm_row->on_secondary);
        mock.load_scene_started = false;
        bm_row->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(mock.load_scene_started);

        // Settings changes + Save Settings Now persist across fresh Trainer instance.
        const MenuPage settings_page = trainer.build_page("settings");
        const MenuRow* theme_row = find_row(settings_page, "Theme");
        const MenuRow* speedo_row = find_row(settings_page, "Speedometer HUD");
        const MenuRow* save_now_row = find_row(settings_page, "Save Settings Now");
        const MenuRow* reset_row = find_row(settings_page, "Reset Settings to Defaults");
        CHECK(theme_row != nullptr && theme_row->on_choice);
        CHECK(speedo_row != nullptr && speedo_row->on_choice);
        CHECK(save_now_row != nullptr && save_now_row->on_activate);
        CHECK(reset_row != nullptr && reset_row->on_activate);

        theme_row->on_choice(static_cast<int>(ThemeId::Emerald));
        speedo_row->on_choice(2); // MPH
        save_now_row->on_activate();

        Trainer trainer2;
        trainer2.set_settings_file_path(trainer_cfg);
        const MenuSettings loaded2 = trainer2.load_settings();
        CHECK(loaded2.theme == static_cast<int>(ThemeId::Emerald));
        CHECK(trainer2.custom_bookmarks().size() == 1u);
        const MenuPage s2 = trainer2.build_page("settings");
        const MenuRow* s2_speedo = find_row(s2, "Speedometer HUD");
        CHECK(s2_speedo != nullptr && s2_speedo->choice_index == 2);

        // Per-bookmark secondary delete removes bookmark and persists cleanly.
        const MenuPage bm_page2 = trainer2.build_page("tp_saved");
        const MenuRow* bm_row2 = find_row(bm_page2, "Port Gellhorn #1");
        CHECK(bm_row2 != nullptr && bm_row2->on_secondary);
        bm_row2->on_secondary();
        CHECK(trainer2.custom_bookmarks().empty());

        // Reset Settings to Defaults restores ClassicBlue & Speedometer Off.
        const MenuPage s2_reset_page = trainer2.build_page("settings");
        const MenuRow* s2_reset = find_row(s2_reset_page, "Reset Settings to Defaults");
        CHECK(s2_reset != nullptr && s2_reset->on_activate);
        s2_reset->on_activate();
        CHECK(trainer2.menu_settings().theme == static_cast<int>(ThemeId::ClassicBlue));

        trainer.detach_host();
    }

    std::filesystem::remove_all(temp_root, ec);
}

void test_paints_rpm_hazards_light_groups_and_plates() {
    using namespace vise_menu;

    // 1. Plate text sanitization (max 8 chars, uppercase ASCII, safe chars only) & offline SEH safety.
    {
        CHECK(scarlett::kMaxPlateTextLen == 8u);
        CHECK(scarlett::sanitize_plate_text("vise") == "VISE");
        CHECK(scarlett::sanitize_plate_text("  leonida12345  ") == "LEONIDA1");
        CHECK(scarlett::sanitize_plate_text("vice-6!\n\t") == "VICE6");
        CHECK(scarlett::sanitize_plate_text("  a b c  ") == "A B C");
        CHECK(scarlett::sanitize_plate_text("1234567 9") == "1234567");
        CHECK(scarlett::sanitize_plate_text("   !@#$%\xFF\x80   ").empty());
        CHECK(scarlett::sanitize_plate_text("").empty());

        for (const char* preset : scarlett::kPlatePresets) {
            const std::string clean = scarlett::sanitize_plate_text(preset);
            CHECK(clean == preset);
            CHECK(!clean.empty() && clean.size() <= scarlett::kMaxPlateTextLen);
        }

        // Offline / non-1.0.2.1 binary must safely no-op without faulting.
        CHECK(!scarlett::plate_writer_ready());
        std::string read_out = "STALE";
        CHECK(!scarlett::read_vehicle_plate_text(vise::NativeHandle{1u, 2u}, read_out));
        CHECK(read_out.empty());
        std::string applied = "STALE";
        CHECK(!scarlett::set_vehicle_plate_text(vise::NativeHandle{1u, 2u}, "VISE", &applied));
        CHECK(applied.empty());
    }

    // 2. Mock host verifying RPM via GET_VEHICLE_ENVEFF_SCALE, Hazard Lights + shutdown_restore,
    //    verified light-group toggles via _SET_LIGHTS_STATE, plate presets & _RESET_VEHICLE_NUMBER_PLATE_TEXT,
    //    and auditing that IS_VEHICLE_WHEEL_DESTROYED (0xD1B461FC37233075) is NEVER called.
    {
        struct CallRec {
            uint64_t hash = 0u;
            uint32_t arg_count = 0u;
            uint64_t args[8]{};
        };
        struct CosmeticsMock {
            vise::NativeHandle ped{0x1111u, 0x2222u};
            vise::NativeHandle veh{0x3333u, 0x4444u};
            bool in_vehicle = true;
            float speed_mps = 35.0f;
            float engine_rpm = 4200.0f;
            std::vector<CallRec> calls;
            std::vector<std::string> logs;

            static void VISE_CALL log_fn(void* user, vise_log_level_t, vise_str_view_t msg) noexcept {
                auto* st = static_cast<CosmeticsMock*>(user);
                if (st && msg.data && msg.len > 0u) {
                    st->logs.emplace_back(msg.data, msg.len);
                }
            }
            static vise_status_t VISE_CALL query_cap_fn(void*, vise_str_view_t name, int32_t* out_present) noexcept {
                if (!out_present) return VISE_ERR_INVALID_ARG;
                const std::string_view sv(name.data, name.len);
                *out_present = (sv == "natives") ? 1 : 0;
                return VISE_OK;
            }
            static vise_status_t VISE_CALL invoke_fn(void* user, uint64_t hash, vise_native_ctx_v1* nc) noexcept {
                auto* st = static_cast<CosmeticsMock*>(user);
                if (!st || !nc) return VISE_ERR_INVALID_ARG;
                CallRec rec{};
                rec.hash = hash;
                rec.arg_count = nc->arg_count;
                for (uint32_t i = 0u; i < nc->arg_count && i < 8u; ++i) {
                    rec.args[i] = nc->args[i];
                }
                st->calls.push_back(rec);
                nc->return_count = 0u;

                auto ret_u64 = [&](uint64_t v) { nc->returns[0] = v; nc->return_count = 1u; };
                auto ret_bool = [&](bool v) { ret_u64(v ? 1u : 0u); };
                auto ret_f32 = [&](float v) {
                    uint32_t bits = 0u;
                    std::memcpy(&bits, &v, sizeof(bits));
                    ret_u64(static_cast<uint64_t>(bits));
                };
                auto ret_handle = [&](vise::NativeHandle h) {
                    nc->returns[0] = h.lo;
                    nc->returns[1] = h.hi;
                    nc->return_count = 2u;
                };
                auto ret_vec3 = [&](float x, float y, float z) {
                    uint32_t bx = 0u, by = 0u, bz = 0u;
                    std::memcpy(&bx, &x, sizeof(bx));
                    std::memcpy(&by, &y, sizeof(by));
                    std::memcpy(&bz, &z, sizeof(bz));
                    nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
                    nc->returns[1] = static_cast<uint64_t>(bz);
                    nc->return_count = 2u;
                };

                switch (hash) {
                    case natives::hash::PLAYER_PED_ID:
                    case natives::hash::GET_PLAYER_PED:
                        ret_handle(st->ped);
                        break;
                    case natives::hash::DOES_ENTITY_EXIST:
                        ret_bool(true);
                        break;
                    case natives::hash::GET_VEHICLE_PED_IS_USING:
                        ret_handle(st->in_vehicle ? st->veh : vise::NativeHandle{});
                        break;
                    case natives::hash::GET_ENTITY_COORDS:
                        ret_vec3(-1000.0f, 800.0f, 10.0f);
                        break;
                    case natives::hash::GET_ENTITY_HEADING:
                        ret_f32(0.0f);
                        break;
                    case natives::hash::GET_ENTITY_SPEED:
                        ret_f32(st->speed_mps);
                        break;
                    case natives::hash::GET_VEHICLE_ENVEFF_SCALE:
                        ret_f32(st->engine_rpm);
                        break;
                    case natives::hash::GET_VEHICLE_ENGINE_HEALTH:
                        ret_f32(1.0f);
                        break;
                    default:
                        break;
                }
                return VISE_OK;
            }
        };

        auto find_row = [](const MenuPage& page, std::string_view label) -> const MenuRow* {
            for (const auto& r : page.rows) {
                if (r.label == label) return &r;
            }
            return nullptr;
        };

        CosmeticsMock mock{};
        vise_host_api_v1 host{};
        host.size = sizeof(host);
        host.abi_major = VISE_ABI_MAJOR;
        host.abi_minor = VISE_ABI_MINOR;
        host.ctx = &mock;
        host.log = &CosmeticsMock::log_fn;
        host.query_capability = &CosmeticsMock::query_cap_fn;
        host.invoke_native = &CosmeticsMock::invoke_fn;

        std::vector<std::string> toasts;
        Trainer trainer{};
        trainer.set_toast_sink([&](std::string msg) { toasts.push_back(std::move(msg)); });
        trainer.attach_host(&host);

        auto find_last = [&](uint64_t h) -> const CallRec* {
            for (auto it = mock.calls.rbegin(); it != mock.calls.rend(); ++it) {
                if (it->hash == h) return &(*it);
            }
            return nullptr;
        };

        // (a) Live Engine RPM via GET_VEHICLE_ENVEFF_SCALE (0xC69FD0AC27EBDCDC)
        trainer.set_menu_input_state(true, false);
        trainer.on_script_tick(0.016);
        CHECK(find_last(natives::hash::GET_VEHICLE_ENVEFF_SCALE) != nullptr);
        CHECK(approx_eq(trainer.hud_snapshot().engine_rpm, 4200.0f));
        CHECK(approx_eq(trainer.diagnostics_snapshot().engine_rpm, 4200.0f));
        {
            const MenuPage diag = trainer.build_page("misc_diagnostics");
            const MenuRow* rpm_row = find_row(diag, "Engine RPM");
            const MenuRow* plate_row = find_row(diag, "License Plate");
            CHECK(rpm_row != nullptr && rpm_row->right_text == "4,200 RPM");
            CHECK(plate_row != nullptr && plate_row->right_text == "N/A");
            const MenuRow* log_row = find_row(diag, "Log Full Telemetry Snapshot");
            CHECK(log_row != nullptr && log_row->on_activate);
            mock.logs.clear();
            log_row->on_activate();
            bool has_rpm = false;
            for (const auto& l : mock.logs) {
                if (l.find("rpm=4200") != std::string::npos) has_rpm = true;
            }
            CHECK(has_rpm);
        }

        // Invalid RPM (-1.0f) reports -1.0f / "N/A".
        mock.engine_rpm = -1.0f;
        trainer.on_script_tick(0.016);
        CHECK(trainer.hud_snapshot().engine_rpm < 0.0f);
        {
            const MenuPage diag = trainer.build_page("misc_diagnostics");
            const MenuRow* rpm_row = find_row(diag, "Engine RPM");
            CHECK(rpm_row != nullptr && rpm_row->right_text == "N/A");
        }
        mock.engine_rpm = 4200.0f;
        trainer.set_menu_input_state(false, false);

        // (b) Vehicle -> Sirens, Lights & Appearance: Hazard Lights + Verified Light-Group Overrides + Plates
        const MenuPage extras = trainer.build_page("veh_extras");
        CHECK(extras.subtitle == "SIRENS, LIGHTS & APPEARANCE");
        CHECK(find_row(extras, "Force All Lights On") == nullptr);

        const MenuRow* siren_row = find_row(extras, "Emergency Siren");
        CHECK(siren_row != nullptr && siren_row->kind == RowKind::Toggle && siren_row->on_toggle);
        for (const bool on : {true, false}) {
            mock.calls.clear();
            siren_row->on_toggle(on);
            trainer.on_script_tick(0.016);
            const auto* c_siren = find_last(natives::hash::SET_VEHICLE_SPECIAL_LIGHTS);
            CHECK(c_siren != nullptr && c_siren->arg_count == 3u &&
                  c_siren->args[0] == mock.veh.lo && c_siren->args[1] == mock.veh.hi &&
                  c_siren->args[2] == (on ? 1u : 0u));
        }

        const MenuRow* hazard_row = find_row(extras, "Hazard Lights");
        CHECK(hazard_row != nullptr && hazard_row->kind == RowKind::Toggle && hazard_row->on_toggle);
        mock.calls.clear();
        hazard_row->on_toggle(true);
        trainer.on_script_tick(0.016);
        {
            const auto* c_haz = find_last(natives::hash::SET_VEHICLE_ALL_LIGHTS_ON);
            CHECK(c_haz != nullptr && c_haz->arg_count == 3u &&
                  c_haz->args[0] == mock.veh.lo && c_haz->args[1] == mock.veh.hi && c_haz->args[2] == 1u);
        }

        // Hazards drive both sides: each indicator via SET_VEHICLE_INDICATOR_LIGHTS and both
        // indicator light groups held on via _SET_LIGHTS_STATE.
        auto count_group = [&](uint64_t h, uint32_t group, uint64_t on) {
            int n = 0;
            for (const auto& c : mock.calls) {
                if (c.hash == h && c.arg_count == 6u && c.args[0] == mock.veh.lo && c.args[1] == mock.veh.hi &&
                    static_cast<uint32_t>(c.args[2]) == group && c.args[3] == on &&
                    c.args[4] == 0u && c.args[5] == 0u) {
                    ++n;
                }
            }
            return n;
        };
        auto count_signal = [&](uint64_t left_side, uint64_t on) {
            int n = 0;
            for (const auto& c : mock.calls) {
                if (c.hash == natives::hash::SET_VEHICLE_INDICATOR_LIGHTS && c.arg_count == 4u &&
                    c.args[0] == mock.veh.lo && c.args[1] == mock.veh.hi &&
                    c.args[2] == left_side && c.args[3] == on) {
                    ++n;
                }
            }
            return n;
        };
        constexpr uint32_t kLeftGroup = scarlett::kLightGroupIndicatorLeft;
        constexpr uint32_t kRightGroup = scarlett::kLightGroupIndicatorRight;
        CHECK(count_signal(1u, 1u) == 1);
        CHECK(count_signal(0u, 1u) == 1);
        CHECK(count_group(natives::hash::SET_LIGHTS_STATE, kLeftGroup, 1u) == 1);
        CHECK(count_group(natives::hash::SET_LIGHTS_STATE, kRightGroup, 1u) == 1);

        // Re-applied at most twice a second while the player stays in that vehicle.
        mock.calls.clear();
        for (int i = 0; i < 75; ++i) trainer.on_script_tick(1.0 / 60.0);
        CHECK(count_group(natives::hash::SET_LIGHTS_STATE, kLeftGroup, 1u) == 2);
        CHECK(count_group(natives::hash::SET_LIGHTS_STATE, kRightGroup, 1u) == 2);
        CHECK(find_last(natives::hash::SET_VEHICLE_ALL_LIGHTS_ON) == nullptr);

        // Not re-applied while the player is out of the vehicle; resumes on return.
        mock.calls.clear();
        mock.in_vehicle = false;
        for (int i = 0; i < 75; ++i) trainer.on_script_tick(1.0 / 60.0);
        CHECK(find_last(natives::hash::SET_LIGHTS_STATE) == nullptr);
        mock.in_vehicle = true;
        for (int i = 0; i < 75; ++i) trainer.on_script_tick(1.0 / 60.0);
        CHECK(count_group(natives::hash::SET_LIGHTS_STATE, kLeftGroup, 1u) >= 1);

        // Switching off turns both sides off and releases both groups, except a group the
        // player holds from its own light-group row (here the left one).
        {
            const MenuRow* lg_left_row = find_row(extras, "Light Group: Left Indicator");
            CHECK(lg_left_row != nullptr && lg_left_row->on_toggle);
            lg_left_row->on_toggle(true);
            trainer.on_script_tick(0.016);
            mock.calls.clear();
            hazard_row->on_toggle(false);
            trainer.on_script_tick(0.016);
            const auto* c_off = find_last(natives::hash::SET_VEHICLE_ALL_LIGHTS_ON);
            CHECK(c_off != nullptr && c_off->arg_count == 3u && c_off->args[2] == 0u);
            CHECK(count_signal(1u, 0u) == 1);
            CHECK(count_signal(0u, 0u) == 1);
            CHECK(count_signal(1u, 1u) == 0 && count_signal(0u, 1u) == 0);
            CHECK(count_group(natives::hash::SET_LIGHTS_TO_CONTROL_INPUT_STATE, kRightGroup, 0u) == 1);
            CHECK(count_group(natives::hash::SET_LIGHTS_STATE, kRightGroup, 0u) == 1);
            CHECK(count_group(natives::hash::SET_LIGHTS_TO_CONTROL_INPUT_STATE, kLeftGroup, 0u) == 0);
            CHECK(count_group(natives::hash::SET_LIGHTS_STATE, kLeftGroup, 0u) == 0);

            // Off costs nothing per tick: no light-group call of any kind, on any vehicle.
            mock.calls.clear();
            for (int i = 0; i < 75; ++i) trainer.on_script_tick(1.0 / 60.0);
            CHECK(find_last(natives::hash::SET_LIGHTS_STATE) == nullptr);
            CHECK(find_last(natives::hash::SET_LIGHTS_TO_CONTROL_INPUT_STATE) == nullptr);

            lg_left_row->on_toggle(false);
            trainer.on_script_tick(0.016);
        }

        // A Turn Signal row only survives the hazards in the vehicle it was switched on in.
        {
            const MenuRow* left_sig = find_row(extras, "Left Turn Signal");
            CHECK(left_sig != nullptr && left_sig->on_toggle);
            auto signal_on_calls = [&](vise::NativeHandle v) {
                int n = 0;
                for (const auto& c : mock.calls) {
                    if (c.hash == natives::hash::SET_VEHICLE_INDICATOR_LIGHTS && c.arg_count == 4u &&
                        c.args[0] == v.lo && c.args[1] == v.hi && c.args[3] == 1u) {
                        ++n;
                    }
                }
                return n;
            };
            const vise::NativeHandle veh_b = mock.veh;
            const vise::NativeHandle veh_c{0x7777u, 0x8888u};

            // (1) Left signal on in car C, never turned off; hazards on then off in car B.
            mock.veh = veh_c;
            left_sig->on_toggle(true);
            trainer.on_script_tick(0.016);
            mock.veh = veh_b;
            hazard_row->on_toggle(true);
            trainer.on_script_tick(0.016);
            mock.calls.clear();
            hazard_row->on_toggle(false);
            trainer.on_script_tick(0.016);
            CHECK(signal_on_calls(veh_b) == 0);
            CHECK(signal_on_calls(veh_c) == 0);
            CHECK(count_signal(1u, 0u) == 1 && count_signal(0u, 0u) == 1);

            // (2) Hazards on in A (here C), move to B, Left signal on in B, hazards on in B:
            //     releasing C must not light C's left indicator.
            mock.veh = veh_c;
            left_sig->on_toggle(false);
            hazard_row->on_toggle(true);
            trainer.on_script_tick(0.016);
            mock.veh = veh_b;
            left_sig->on_toggle(true);
            trainer.on_script_tick(0.016);
            mock.calls.clear();
            hazard_row->on_toggle(true);
            trainer.on_script_tick(0.016);
            CHECK(signal_on_calls(veh_c) == 0);
            CHECK(find_last(natives::hash::SET_VEHICLE_ALL_LIGHTS_ON) != nullptr);

            // (3) The same vehicle keeps the side its own Turn Signal row set.
            mock.calls.clear();
            hazard_row->on_toggle(false);
            trainer.on_script_tick(0.016);
            CHECK(count_signal(1u, 1u) == 1);
            CHECK(count_signal(0u, 0u) == 1 && count_signal(0u, 1u) == 0);
            left_sig->on_toggle(false);
            trainer.on_script_tick(0.016);
        }

        // Release All Light Overrides also switches the hazards off, so the indicator groups
        // are not re-held behind the "Released" message.
        {
            const MenuRow* release_all = find_row(extras, "Release All Light Overrides");
            CHECK(release_all != nullptr && release_all->on_activate);
            hazard_row->on_toggle(true);
            trainer.on_script_tick(0.016);
            toasts.clear();
            mock.calls.clear();
            release_all->on_activate();
            trainer.on_script_tick(0.016);
            CHECK(!toasts.empty() && toasts.back().find("Hazard Lights off") != std::string::npos);
            const auto* c_rel_haz = find_last(natives::hash::SET_VEHICLE_ALL_LIGHTS_ON);
            CHECK(c_rel_haz != nullptr && c_rel_haz->args[2] == 0u);
            mock.calls.clear();
            for (int i = 0; i < 75; ++i) trainer.on_script_tick(1.0 / 60.0);
            CHECK(find_last(natives::hash::SET_LIGHTS_STATE) == nullptr);
            const MenuPage extras_rel = trainer.build_page("veh_extras");
            const MenuRow* haz_rel = find_row(extras_rel, "Hazard Lights");
            CHECK(haz_rel != nullptr && haz_rel->bool_val == false);

            // Switching an indicator light-group row off while the hazards hold it says so.
            const MenuRow* lg_right_row = find_row(extras, "Light Group: Right Indicator");
            CHECK(lg_right_row != nullptr && lg_right_row->on_toggle);
            hazard_row->on_toggle(true);
            lg_right_row->on_toggle(true);
            trainer.on_script_tick(0.016);
            toasts.clear();
            lg_right_row->on_toggle(false);
            trainer.on_script_tick(0.016);
            CHECK(!toasts.empty() && toasts.back().find("Hazard Lights still holds") != std::string::npos);
        }

        // Leave the hazards on for the shutdown_restore checks below.
        hazard_row->on_toggle(true);
        trainer.on_script_tick(0.016);

        // Toggle verified light groups (Headlights, Brake Lights, Left Indicator, Interior Cabin) via _SET_LIGHTS_STATE.
        const MenuRow* lg_head = find_row(extras, "Light Group: Headlights");
        const MenuRow* lg_brake = find_row(extras, "Light Group: Brake Lights");
        const MenuRow* lg_left = find_row(extras, "Light Group: Left Indicator");
        const MenuRow* lg_right = find_row(extras, "Light Group: Right Indicator");
        const MenuRow* lg_int = find_row(extras, "Light Group: Interior Cabin");
        CHECK(lg_head != nullptr && lg_head->on_toggle);
        CHECK(lg_brake != nullptr && lg_brake->on_toggle);
        CHECK(lg_left != nullptr && lg_left->on_toggle);
        CHECK(lg_right != nullptr && lg_right->on_toggle);
        CHECK(lg_int != nullptr && lg_int->on_toggle);

        mock.calls.clear();
        lg_brake->on_toggle(true);
        lg_int->on_toggle(true);
        trainer.on_script_tick(0.016);
        {
            int matched_brake = 0;
            int matched_int = 0;
            for (const auto& c : mock.calls) {
                if (c.hash == natives::hash::SET_LIGHTS_STATE && c.arg_count == 6u &&
                    c.args[0] == mock.veh.lo && c.args[1] == mock.veh.hi &&
                    c.args[3] == 1u && c.args[4] == 0u && c.args[5] == 0u) {
                    if (static_cast<uint32_t>(c.args[2]) == scarlett::kLightGroupBrake) ++matched_brake;
                    if (static_cast<uint32_t>(c.args[2]) == scarlett::kLightGroupInterior) ++matched_int;
                }
            }
            CHECK(matched_brake == 1);
            CHECK(matched_int == 1);
        }

        // Turning off Interior Cabin releases override via _SET_LIGHTS_TO_CONTROL_INPUT_STATE.
        mock.calls.clear();
        lg_int->on_toggle(false);
        trainer.on_script_tick(0.016);
        {
            const auto* c_rel = find_last(natives::hash::SET_LIGHTS_TO_CONTROL_INPUT_STATE);
            CHECK(c_rel != nullptr && c_rel->arg_count == 6u &&
                  c_rel->args[0] == mock.veh.lo && c_rel->args[1] == mock.veh.hi &&
                  static_cast<uint32_t>(c_rel->args[2]) == scarlett::kLightGroupInterior &&
                  c_rel->args[3] == 0u && c_rel->args[4] == 0u && c_rel->args[5] == 0u);
        }

        // All 6 plate presets exist & safely no-op offline; Reset License Plate calls _RESET_VEHICLE_NUMBER_PLATE_TEXT.
        for (const char* preset : scarlett::kPlatePresets) {
            const MenuRow* pr = find_row(extras, std::string("Set Plate: ") + preset);
            CHECK(pr != nullptr && pr->kind == RowKind::Action && pr->right_text == preset && pr->on_activate);
        }
        toasts.clear();
        find_row(extras, "Set Plate: VISE")->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(!toasts.empty() && toasts.back().find("1.0.2.1") != std::string::npos);

        const MenuRow* reset_plate = find_row(extras, "Reset License Plate");
        CHECK(reset_plate != nullptr && reset_plate->kind == RowKind::Action && reset_plate->on_activate);
        mock.calls.clear();
        reset_plate->on_activate();
        trainer.on_script_tick(0.016);
        {
            const auto* c_rp = find_last(natives::hash::RESET_VEHICLE_NUMBER_PLATE_TEXT);
            CHECK(c_rp != nullptr && c_rp->arg_count == 2u &&
                  c_rp->args[0] == mock.veh.lo && c_rp->args[1] == mock.veh.hi);
        }

        // (c) shutdown_restore() cleanly disables active Hazard Lights & Brake Light override!
        //     A Left Turn Signal set in the same car is handed back too, not re-lit.
        find_row(extras, "Left Turn Signal")->on_toggle(true);
        trainer.on_script_tick(0.016);
        mock.calls.clear();
        trainer.shutdown_restore();
        {
            CHECK(count_signal(1u, 1u) == 0 && count_signal(0u, 1u) == 0);
            const auto* c_haz_off = find_last(natives::hash::SET_VEHICLE_ALL_LIGHTS_ON);
            CHECK(c_haz_off != nullptr && c_haz_off->arg_count == 3u &&
                  c_haz_off->args[0] == mock.veh.lo && c_haz_off->args[1] == mock.veh.hi && c_haz_off->args[2] == 0u);
            CHECK(count_signal(1u, 0u) == 1 && count_signal(0u, 0u) == 1);
            CHECK(count_group(natives::hash::SET_LIGHTS_TO_CONTROL_INPUT_STATE, kLeftGroup, 0u) == 1);
            CHECK(count_group(natives::hash::SET_LIGHTS_TO_CONTROL_INPUT_STATE, kRightGroup, 0u) == 1);

            const auto* c_brk_off = find_last(natives::hash::SET_LIGHTS_STATE);
            CHECK(c_brk_off != nullptr && c_brk_off->arg_count == 6u &&
                  static_cast<uint32_t>(c_brk_off->args[2]) == scarlett::kLightGroupBrake &&
                  c_brk_off->args[3] == 0u);

            const auto* c_brk_rel = find_last(natives::hash::SET_LIGHTS_TO_CONTROL_INPUT_STATE);
            CHECK(c_brk_rel != nullptr && c_brk_rel->arg_count == 6u &&
                  static_cast<uint32_t>(c_brk_rel->args[2]) == scarlett::kLightGroupBrake &&
                  c_brk_rel->args[3] == 0u);

            // Audit: IS_VEHICLE_WHEEL_DESTROYED (0xD1B461FC37233075) must NEVER be invoked!
            constexpr uint64_t kCrashTrapIsWheelDestroyed = 0xD1B461FC37233075ULL;
            CHECK(find_last(kCrashTrapIsWheelDestroyed) == nullptr);

            const MenuPage extras_after = trainer.build_page("veh_extras");
            const MenuRow* haz_after = find_row(extras_after, "Hazard Lights");
            const MenuRow* brk_after = find_row(extras_after, "Light Group: Brake Lights");
            const MenuRow* sig_after = find_row(extras_after, "Left Turn Signal");
            CHECK(haz_after != nullptr && haz_after->bool_val == false);
            CHECK(brk_after != nullptr && brk_after->bool_val == false);
            CHECK(sig_after != nullptr && sig_after->bool_val == false);
        }

        trainer.detach_host();
    }

    // 3. Speedometer HUD RPM pill & tachometer bar headless ImDrawList render verification.
    {
        IMGUI_CHECKVERSION();
        ImGuiContext* ctx = ImGui::CreateContext();
        ImGui::SetCurrentContext(ctx);
        ImGuiIO& io = ImGui::GetIO();
        io.IniFilename = nullptr;
        io.DisplaySize = ImVec2(1920.0f, 1080.0f);
        io.DeltaTime = 1.0f / 60.0f;

        ImFont* font = io.Fonts->AddFontDefault();
        unsigned char* tex_pixels = nullptr;
        int tex_w = 0;
        int tex_h = 0;
        io.Fonts->GetTexDataAsRGBA32(&tex_pixels, &tex_w, &tex_h);

        MenuUi ui{};
        auto render_speedo_vtx = [&](float rpm_val) -> int {
            HudState hud{};
            hud.show_speedometer = true;
            hud.in_vehicle = true;
            hud.speed_kmh = 180.0f;
            hud.engine_rpm = rpm_val;
            ImGui::NewFrame();
            ImDrawList* dl = ImGui::GetBackgroundDrawList();
            const int before = dl->VtxBuffer.Size;
            ui.render(dl, 1920.0f, 1080.0f, font, font, font, hud, 1.0f / 60.0f);
            const int after = dl->VtxBuffer.Size;
            ImGui::EndFrame();
            return after - before;
        };

        const int vtx_no_rpm = render_speedo_vtx(-1.0f);
        const int vtx_nan_rpm = render_speedo_vtx(std::numeric_limits<float>::quiet_NaN());
        const int vtx_idle_rpm = render_speedo_vtx(850.0f);
        const int vtx_mid_rpm = render_speedo_vtx(4200.0f);
        const int vtx_amber_rpm = render_speedo_vtx(6800.0f);
        const int vtx_redline_rpm = render_speedo_vtx(8600.0f);

        CHECK(vtx_no_rpm > 0);
        CHECK(vtx_nan_rpm == vtx_no_rpm);
        CHECK(vtx_idle_rpm > vtx_no_rpm);
        CHECK(vtx_mid_rpm > vtx_no_rpm);
        CHECK(vtx_amber_rpm > vtx_no_rpm);
        CHECK(vtx_redline_rpm > vtx_no_rpm);

        ImGui::DestroyContext(ctx);
    }
}

void test_overlay_visibility_and_panel_bounds() {
    vise_menu::MenuUi ui{};
    vise_menu::HudState hud{};

    // Closed with no HUD/toasts -> overlay stays hidden (zero interference with mouse/game).
    CHECK(!ui.has_visible_content(hud));

    // Speedometer only counts when inside a vehicle.
    hud.show_speedometer = true;
    hud.in_vehicle = false;
    CHECK(!ui.has_visible_content(hud));
    hud.in_vehicle = true;
    CHECK(ui.has_visible_content(hud));
    hud.show_speedometer = false;
    hud.in_vehicle = false;
    CHECK(!ui.has_visible_content(hud));

    // Telemetry HUD makes overlay active.
    auto cfg = ui.settings();
    cfg.show_telemetry_hud = true;
    ui.set_settings(cfg);
    CHECK(ui.has_visible_content(hud));
    cfg.show_telemetry_hud = false;
    ui.set_settings(cfg);
    CHECK(!ui.has_visible_content(hud));

    // Toast makes overlay active until expired.
    ui.push_toast("Hello", 1.0);
    CHECK(ui.has_visible_content(hud));
    ui.push_toast("", 0.0);
    CHECK(!ui.has_visible_content(hud));

    // Open menu makes overlay active and computes valid compact bounds for HWND fallback.
    ui.set_page_builder([](const std::string& id) {
        vise_menu::MenuPage p{};
        p.id = id;
        p.subtitle = "Main";
        for (int i = 0; i < 6; ++i) {
            vise_menu::MenuRow r{};
            r.kind = vise_menu::RowKind::Action;
            r.label = "Row " + std::to_string(i);
            r.description = "Sample description text for bounds check.";
            p.rows.push_back(std::move(r));
        }
        return p;
    });
    ui.set_open(true);
    CHECK(ui.has_visible_content(hud));

    const auto est = ui.menu_panel_bounds(1920.0f, 1080.0f);
    CHECK(est.x >= 8.0f && est.y >= 8.0f);
    CHECK(est.width >= 280.0f && est.width <= 480.0f);
    CHECK(est.height >= 200.0f && est.height <= 1080.0f);
    CHECK(est.x + est.width <= 1920.0f);
    CHECK(est.y + est.height <= 1080.0f);

    // After a real headless render, menu_panel_bounds returns exact rendered bounds.
    ImGuiContext* ctx = ImGui::CreateContext();
    ImGui::SetCurrentContext(ctx);
    ImGuiIO& io = ImGui::GetIO();
    io.IniFilename = nullptr;
    io.DisplaySize = ImVec2(1920.0f, 1080.0f);
    unsigned char* tex_px = nullptr;
    int tex_w = 0, tex_h = 0;
    io.Fonts->GetTexDataAsRGBA32(&tex_px, &tex_w, &tex_h);
    ImGui::NewFrame();
    ui.render(ImGui::GetBackgroundDrawList(), 1920.0f, 1080.0f, nullptr, nullptr, nullptr, hud, 0.016f);
    ImGui::Render();
    const auto exact = ui.menu_panel_bounds(1920.0f, 1080.0f);
    CHECK(exact.width == est.width);
    CHECK(exact.height >= 200.0f && exact.height <= 1080.0f);
    ImGui::DestroyContext(ctx);
}

void test_interactive_catalog_search_filter() {
    std::string last_activated;

    vise_menu::MenuUi ui{};
    ui.set_open(true);
    ui.set_page_builder([&](const std::string& id) {
        vise_menu::MenuPage page{};
        page.id = id;
        if (id == "main") {
            page.subtitle = "Main Menu";
            page.rows.push_back(make_submenu("Vehicles", "catalog"));
            page.rows.push_back(make_submenu("Short Searchable", "short_search"));
        } else if (id == "catalog") {
            page.subtitle = "Vehicle Catalog";
            page.rows.push_back(make_header("Supercars"));
            {
                vise_menu::MenuRow trig{};
                trig.kind = vise_menu::RowKind::SearchTrigger;
                trig.label = "[Search...]";
                trig.description = "Filter this catalog";
                page.rows.push_back(std::move(trig));
            }
            const std::vector<std::pair<std::string, std::string>> items = {
                {"Grotti Cheetah Classic", "cheetah2"},
                {"Pegassi Tempesta", "tempesta"},
                {"Bravado Banshee", "banshee"},
                {"Vapid Dominator", "dominator"},
                {"Pfister Comet", "comet2"},
                {"Declasse Sabre Turbo", "sabregt"},
                {"Karin Sultan RS", "sultanrs"},
                {"Albany Buccaneer", "buccaneer"},
                {"Benefactor Schafter", "schafter2"},
                {"Dinka Jester", "jester"},
                {"Nagasaki Shotaro", "shotaro"},
                {"Western Bagger", "bagger"},
            };
            for (const auto& [disp, model] : items) {
                vise_menu::MenuRow r = make_action(disp, [&, disp]() { last_activated = disp; });
                r.right_text = model;
                r.description = "Spawn " + disp + " (" + model + ")";
                page.rows.push_back(std::move(r));
            }
        } else if (id == "short_search") {
            page.subtitle = "Short Searchable";
            page.searchable = true;
            page.rows.push_back(make_action("Alpha Item", [&]() { last_activated = "Alpha Item"; }));
            page.rows.push_back(make_action("Beta Item", [&]() { last_activated = "Beta Item"; }));
        }
        return page;
    });

    // Main menu has only 2 rows and searchable=false -> not searchable.
    CHECK(!ui.is_page_searchable());
    ui.begin_filter();
    CHECK(!ui.is_filter_active());

    // Enter catalog (>= 12 selectable rows -> auto-searchable).
    ui.nav_select();
    CHECK(ui.current_menu_id() == "catalog");
    CHECK(ui.is_page_searchable());
    CHECK(!ui.is_filter_active());
    CHECK(ui.filter_text().empty());

    // Selecting the [Search...] trigger row activates filter mode.
    CHECK(ui.selected_row() != nullptr && ui.selected_row()->kind == vise_menu::RowKind::SearchTrigger);
    ui.nav_select();
    CHECK(ui.is_filter_active());

    // Case-insensitive typing filters by label and right_text/description.
    ui.filter_push_char('C');
    ui.filter_push_char('h');
    ui.filter_push_char('E');
    ui.filter_push_char('e');
    CHECK(ui.filter_text() == "ChEe");
    CHECK(ui.filtered_row_count() == 1);
    CHECK(ui.selected_index() == 0);
    CHECK(ui.selected_row() != nullptr && ui.selected_row()->label == "Grotti Cheetah Classic");

    // Enter activates the filtered item!
    ui.nav_select();
    CHECK(last_activated == "Grotti Cheetah Classic");

    // Typing a non-matching query clamps cleanly to 0 rows without crashing.
    ui.set_filter_text("zzzz_no_match");
    CHECK(ui.filtered_row_count() == 0);
    CHECK(ui.selected_index() == 0);
    CHECK(ui.selected_row() == nullptr);
    ui.nav_down();
    ui.nav_up();
    ui.nav_select();
    CHECK(ui.selected_index() == 0);

    // Backspace & filter matching on right_text (model name "sultanrs").
    ui.set_filter_text("SULTANR");
    ui.filter_push_char('S');
    CHECK(ui.filtered_row_count() == 1);
    CHECK(ui.selected_row() != nullptr && ui.selected_row()->label == "Karin Sultan RS");
    ui.filter_backspace();
    CHECK(ui.filter_text() == "SULTANR");
    CHECK(ui.filtered_row_count() == 1);

    // Control characters are ignored and length is capped at 48 chars.
    ui.filter_push_char('\n');
    ui.filter_push_char('\t');
    CHECK(ui.filter_text() == "SULTANR");
    for (int i = 0; i < 60; ++i) {
        ui.filter_push_char('x');
    }
    CHECK(ui.filter_text().size() == 48u);

    // First nav_back() clears the filter without leaving the submenu.
    ui.nav_back();
    CHECK(ui.current_menu_id() == "catalog");
    CHECK(!ui.is_filter_active());
    CHECK(ui.filter_text().empty());
    CHECK(ui.filtered_row_count() == 14); // 1 header + 1 trigger + 12 vehicles

    // Second nav_back() pops back to main.
    ui.nav_back();
    CHECK(ui.current_menu_id() == "main");

    // Enter short_search (explicit searchable=true), activate filter, then close menu -> clears cleanly.
    ui.nav_down();
    ui.nav_select();
    CHECK(ui.current_menu_id() == "short_search");
    CHECK(ui.is_page_searchable());
    ui.begin_filter();
    ui.filter_push_char('b');
    CHECK(ui.filtered_row_count() == 1);
    CHECK(ui.selected_row() != nullptr && ui.selected_row()->label == "Beta Item");

    // Headless render while filter bar is active.
    ImGuiContext* ctx = ImGui::CreateContext();
    ImGui::SetCurrentContext(ctx);
    ImGuiIO& io = ImGui::GetIO();
    io.IniFilename = nullptr;
    io.DisplaySize = ImVec2(1280.0f, 720.0f);
    unsigned char* tex_px = nullptr;
    int tex_w = 0, tex_h = 0;
    io.Fonts->GetTexDataAsRGBA32(&tex_px, &tex_w, &tex_h);
    vise_menu::HudState hud{};
    ImGui::NewFrame();
    ImDrawList* dl = ImGui::GetBackgroundDrawList();
    const int before = dl->VtxBuffer.Size;
    ui.render(dl, 1280.0f, 720.0f, nullptr, nullptr, nullptr, hud, 0.016f);
    CHECK(dl->VtxBuffer.Size > before);
    ImGui::EndFrame();
    ImGui::DestroyContext(ctx);

    // Closing menu clears filter cleanly.
    ui.set_open(false);
    CHECK(!ui.is_filter_active());
    CHECK(ui.filter_text().empty());
}

void test_loadout_presets_json_and_edge_cases() {
    vise_menu::LoadoutPresetStore store{};
    CHECK(store.empty());

    vise_menu::LoadoutPreset p1{};
    p1.name = "  Vice Drift  ";
    p1.vehicle_model = "  CHEETAH2 ";
    p1.vehicle_display_name = "Grotti Cheetah Classic";
    p1.paint_primary_mod_hash = 0x12345678u;
    p1.paint_secondary_mod_hash = 0x87654321u;
    p1.paint_preset_name = "Vice Sunset";
    p1.plate_text = "  vice-6!@#123 ";
    p1.vehicle_god_mode = true;
    p1.bulletproof_tyres = true;
    p1.infinite_nitrous = true;
    p1.god_mode = true;
    p1.never_wanted = true;
    p1.super_jump = true;
    p1.infinite_ammo = true;
    p1.no_reload = true;
    p1.fast_run_mult = 2.5f;
    p1.primary_weapon_hash = 0xCAFEBABEu;
    p1.has_position = true;
    p1.pos_x = 123.45f;
    p1.pos_y = -678.90f;
    p1.pos_z = 24.50f;
    p1.heading_rad = 1.5708f;

    const auto stored = store.upsert(p1);
    CHECK(stored.name == "Vice Drift");
    CHECK(stored.vehicle_model == "cheetah2");
    CHECK(stored.plate_text == "VICE6123"); // sanitized uppercase, stripped punctuation, capped 8 chars
    CHECK(store.size() == 1u);

    // Case-insensitive upsert replaces existing preset.
    vise_menu::LoadoutPreset p1_update = p1;
    p1_update.name = "vice drift";
    p1_update.fast_run_mult = 9.0f; // should clamp to 3.0f
    p1_update.plate_text = "LEONIDA";
    store.upsert(p1_update);
    CHECK(store.size() == 1u);
    CHECK(approx_eq(store.presets()[0].fast_run_mult, 3.0f));
    CHECK(store.presets()[0].plate_text == "LEONIDA");

    // NaN coordinates sanitize safely to has_position=false.
    vise_menu::LoadoutPreset bad_pos{};
    bad_pos.name = "";
    bad_pos.vehicle_model = "banshee";
    bad_pos.has_position = true;
    bad_pos.pos_x = std::numeric_limits<float>::quiet_NaN();
    bad_pos.pos_y = 10.0f;
    bad_pos.pos_z = 20.0f;
    const auto stored_bad = store.upsert(bad_pos);
    CHECK(!stored_bad.name.empty());
    CHECK(!stored_bad.has_position);
    CHECK(store.size() == 2u);

    // JSON round-trip via string and atomic disk save/load.
    const std::string json = store.serialize_json();
    vise_menu::LoadoutPresetStore parsed{};
    CHECK(parsed.parse_json(json));
    CHECK(parsed.size() == 2u);
    CHECK(parsed.presets()[0].vehicle_model == "cheetah2");
    CHECK(parsed.presets()[0].paint_primary_mod_hash == 0x12345678u);
    CHECK(parsed.presets()[0].paint_secondary_mod_hash == 0x87654321u);
    CHECK(parsed.presets()[0].plate_text == "LEONIDA");
    CHECK(parsed.presets()[0].primary_weapon_hash == 0xCAFEBABEu);
    CHECK(parsed.presets()[0].has_position);
    CHECK(approx_eq(parsed.presets()[0].pos_x, 123.45f, 0.01f));
    CHECK(approx_eq(parsed.presets()[0].pos_y, -678.90f, 0.01f));

    // Temp file atomic round-trip.
    std::error_code ec;
    const auto tmp_path = std::filesystem::temp_directory_path(ec) / L"vise_test_loadouts_roundtrip.json";
    std::filesystem::remove(tmp_path, ec);
    CHECK(store.save_to_file(tmp_path));
    vise_menu::LoadoutPresetStore from_disk{};
    CHECK(from_disk.load_from_file(tmp_path));
    CHECK(from_disk.size() == 2u);
    std::filesystem::remove(tmp_path, ec);

    // Malformed JSON rejected safely.
    vise_menu::LoadoutPresetStore bad_store{};
    CHECK(!bad_store.parse_json("not json"));
    CHECK(!bad_store.parse_json("{}"));

    // Removal by name & index.
    CHECK(from_disk.remove_by_name("VICE DRIFT"));
    CHECK(from_disk.size() == 1u);
    CHECK(from_disk.remove_by_index(0u));
    CHECK(from_disk.empty());

    // Cap enforcement at kMaxLoadoutPresets (32).
    for (int i = 0; i < 40; ++i) {
        vise_menu::LoadoutPreset lp{};
        lp.name = "Slot " + std::to_string(i);
        from_disk.upsert(lp);
    }
    CHECK(from_disk.size() == vise_menu::kMaxLoadoutPresets);
}

void test_verified_paints_cosmetics_and_pre_swap_ux() {
    // Verify binary-verified 1.0.2.1 cosmetic native hashes.
    CHECK(vise_menu::natives::hash::GET_PURCHASABLE_PAINT_RGB == 0xCC9674C536710C5CULL);
    CHECK(vise_menu::natives::hash::APPLY_VEHICLE_PRESET_BY_HASH == 0x6641A3E95C5A9BCFULL);
    CHECK(vise_menu::natives::hash::GET_VEHICLE_WINDOW_TINT == 0x7B4F18B61EF608ECULL);
    CHECK(vise_menu::natives::hash::SET_MUD_LEVEL_FOR_VEHICLE == 0x9B34CD75B2EA1B68ULL);
    CHECK(vise_menu::natives::hash::SET_INTERIOR_DIRT_COLOUR == 0xF572D40E6E37C972ULL);
    CHECK(vise_menu::natives::hash::LOWER_CONVERTIBLE_ROOF == 0x2B04D92D74EB602DULL);
    CHECK(vise_menu::natives::hash::RAISE_CONVERTIBLE_ROOF == 0x7B979FB614C5499EULL);
    CHECK(vise_menu::natives::hash::SET_VEHICLE_HAS_UNBREAKABLE_LIGHTS == 0xFD75FA0D36FC7AA1ULL);
    CHECK(vise_menu::natives::hash::SET_VEHICLE_WHEELS_CAN_BREAK == 0xFD8A04887C6EC83BULL);
    CHECK(vise_menu::natives::hash::RESET_VEHICLE_WHEELS == 0x2D591A002FDD2F1DULL);

    // Test closest paint matching with slot preference and fallback.
    const std::vector<vise_menu::scarlett::PaintModItem> catalog = {
        {0x11111111u, vise_menu::scarlett::kSlotPaint1, 250, 60, 140},
        {0x22222222u, vise_menu::scarlett::kSlotPaint2, 255, 160, 40},
        {0x33333333u, vise_menu::scarlett::kSlotPaint1, 20, 22, 28},
    };
    uint32_t matched = 0u;
    CHECK(vise_menu::scarlett::find_closest_paint_mod_item(
        catalog, 255, 62, 142, vise_menu::scarlett::kSlotPaint1, matched));
    CHECK(matched == 0x11111111u);

    CHECK(vise_menu::scarlett::find_closest_paint_mod_item(
        catalog, 255, 158, 44, vise_menu::scarlett::kSlotPaint2, matched));
    CHECK(matched == 0x22222222u);

    // Fallback when preferred slot is absent.
    CHECK(vise_menu::scarlett::find_closest_paint_mod_item(
        catalog, 22, 24, 29, vise_menu::scarlett::kSlotPaint3, matched));
    CHECK(matched == 0x33333333u);

    // Empty catalog returns false cleanly.
    const std::vector<vise_menu::scarlett::PaintModItem> empty_cat;
    CHECK(!vise_menu::scarlett::find_closest_paint_mod_item(
        empty_cat, 255, 0, 0, vise_menu::scarlett::kSlotPaint1, matched));

    // A fitted mod kit can supply paints when the direct catalog scan is empty.
    struct PaintHost {
        std::array<uint32_t, 12> primary{0, 0, 2, 2, 4, 0, 0, 0, 0, 0, 0x11111111u, 0x22222222u};
        std::array<uint32_t, 12> secondary{0, 0, 2, 1, 4, 0, 0, 0, 0, 0, 0x33333333u, 0x44444444u};

        static vise_status_t VISE_CALL query(void*, vise_str_view_t, int32_t* out) {
            if (out) *out = 1;
            return VISE_OK;
        }
        static vise_status_t VISE_CALL invoke(void* user, uint64_t hash, vise_native_ctx_v1* call) {
            auto& host = *static_cast<PaintHost*>(user);
            if (hash == vise_menu::natives::hash::GET_MOD_ITEMS_IN_VEHICLE_SLOT && call->arg_count == 4u) {
                auto* out = reinterpret_cast<uintptr_t*>(call->args[3]);
                *out = reinterpret_cast<uintptr_t>(call->args[2] == vise_menu::scarlett::kSlotPaint1
                    ? host.primary.data()
                    : host.secondary.data());
                return VISE_OK;
            }
            if (hash == vise_menu::natives::hash::GET_PURCHASABLE_PAINT_RGB && call->arg_count == 4u) {
                *reinterpret_cast<int32_t*>(call->args[1]) = 235;
                *reinterpret_cast<int32_t*>(call->args[2]) = 45;
                *reinterpret_cast<int32_t*>(call->args[3]) = 100;
                call->returns[0] = 1;
                call->return_count = 1u;
                return VISE_OK;
            }
            return VISE_ERR_NOT_FOUND;
        }
    } paint_host;
    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &paint_host;
    host.query_capability = &PaintHost::query;
    host.invoke_native = &PaintHost::invoke;
    vise_menu::natives::Invoker inv;
    inv.bind(&host);
    const auto fallback = vise_menu::scarlett::enumerate_vehicle_paint_items(inv, {1, 2});
    CHECK(fallback.size() == 2u);
    if (fallback.size() == 2u) {
        CHECK(fallback[0].mod_item_hash == 0x11111111u && fallback[0].slot_hash == vise_menu::scarlett::kSlotPaint1);
        CHECK(fallback[1].mod_item_hash == 0x22222222u && fallback[1].r == 235);
    }

    // Verify Trainer page builders for Mod Parts, Protagonist (Pre-Swap Spot), and Loadout Presets.
    vise_menu::Trainer trainer{};
    const auto mods_page = trainer.build_page("veh_mods");
    CHECK(mods_page.searchable);
    bool found_vice_sunset = false;
    bool found_tint = false;
    bool found_mud = false;
    bool found_roof = false;
    for (const auto& r : mods_page.rows) {
        if (r.label == "Paint: Vice Sunset") found_vice_sunset = true;
        if (r.label == "Apply Dark Window Tint") found_tint = true;
        if (r.label == "Mud Level") found_mud = true;
        if (r.label == "Lower Convertible Roof") found_roof = true;
    }
    CHECK(found_vice_sunset);
    CHECK(found_tint);
    CHECK(found_mud);
    CHECK(found_roof);

    const auto protag_page = trainer.build_page("self_protagonist");
    bool found_pre_swap_tp = false;
    for (const auto& r : protag_page.rows) {
        if (r.label == "Teleport to Pre-Swap Spot") {
            found_pre_swap_tp = true;
        }
    }
    CHECK(found_pre_swap_tp);
    CHECK(!trainer.has_pre_swap_spot());

    const auto loadouts_page = trainer.build_page("loadouts");
    CHECK(loadouts_page.id == "loadouts");
    bool found_save_loadout = false;
    for (const auto& r : loadouts_page.rows) {
        if (r.label == "Save Current Loadout") {
            found_save_loadout = true;
        }
    }
    CHECK(found_save_loadout);
}

void test_round2_zones_vehicle_bodyguards_and_luau() {
    using namespace vise_menu;

    // 1. HudState zone fields + RowKind::Toggle right_text headless ImGui render check.
    {
        ImGuiContext* ctx = ImGui::CreateContext();
        ImGuiIO& io = ImGui::GetIO();
        io.DisplaySize = ImVec2(1920.0f, 1080.0f);
        unsigned char* pixels = nullptr;
        int w = 0, h = 0;
        io.Fonts->GetTexDataAsRGBA32(&pixels, &w, &h);
        io.Fonts->SetTexID(static_cast<ImTextureID>(1));

        MenuUi ui{};
        MenuSettings s{};
        s.show_telemetry_hud = true;
        ui.set_settings(s);
        ui.set_open(true);
        ui.set_page_builder([](const std::string&) {
            MenuPage p{};
            p.id = "main";
            p.subtitle = "ROUND 2";
            MenuRow tog{};
            tog.kind = RowKind::Toggle;
            tog.label = "starter_demo.luau";
            tog.right_text = "512 B";
            tog.bool_val = true;
            p.rows.push_back(std::move(tog));
            return p;
        });

        HudState hud{};
        hud.natives_ready = true;
        hud.protagonist_name = "Lucia";
        hud.zone_name = "Vice City";
        hud.street_hash = 0x12345678u;
        hud.on_road = true;
        hud.player_x = 120.0f;
        hud.player_y = -240.0f;
        hud.player_z = 15.0f;
        hud.clock_hour = 19;
        hud.clock_min = 45;
        hud.fps = 60.0f;

        ImGui::NewFrame();
        ui.render(ImGui::GetForegroundDrawList(), 1920.0f, 1080.0f, nullptr, nullptr, nullptr, hud, 0.016f);
        ImGui::Render();
        ImGui::DestroyContext(ctx);
    }

    // 2. LuauScriptManager::create_starter_script() + reload_all_active() confirmation toast.
    {
        namespace fs = std::filesystem;
        const fs::path tmp_root = fs::temp_directory_path() / L"vise_menu_round2_luau_test";
        std::error_code ec;
        fs::remove_all(tmp_root, ec);
        fs::create_directories(tmp_root, ec);

        LuauScriptManager mgr(tmp_root);
        const auto r1 = mgr.create_starter_script();
        CHECK(r1.ok);
        CHECK(r1.message.find("starter_demo.luau") != std::string::npos);

        const auto r2 = mgr.create_starter_script();
        CHECK(r2.ok);
        CHECK(r2.message.find("starter_demo_2.luau") != std::string::npos);

        const auto snap = mgr.scan();
        CHECK(snap.active_count == 2u);
        CHECK(snap.scripts.size() == 2u);
        CHECK(snap.scripts[0].size_bytes > 0u);

        const auto rel = mgr.reload_all_active();
        CHECK(rel.ok);
        CHECK(rel.message.find("hot-reload triggered") != std::string::npos);

        fs::remove_all(tmp_root, ec);
    }

    // 3. Full mock-host ABI & menu verification for Zones/Pathfind, Vehicle Quick-Actions, and Bodyguards.
    struct RecordedCall {
        uint64_t hash = 0u;
        uint32_t arg_count = 0u;
        std::array<uint64_t, VISE_NATIVE_MAX_ARGS> args{};
    };

    struct MockR2Host {
        vise::NativeHandle ped{0x1111222233334444ULL, 0x5555666677778888ULL};
        vise::NativeHandle partner{0xAAAA1111BBBB2222ULL, 0xCCCC3333DDDD4444ULL};
        vise::NativeHandle group{0x9999000011112222ULL, 0x3333444455556666ULL};
        vise::NativeHandle veh{0xCAFE000012345678ULL, 0x876543210000FEDCULL};
        bool partner_exists = true;
        bool in_driver_seat = true;
        bool flip_succeeds = true;
        std::vector<RecordedCall> calls;

        static void VISE_CALL log_fn(void*, vise_log_level_t, vise_str_view_t) {}
        static vise_status_t VISE_CALL query_cap_fn(void*, vise_str_view_t name, int32_t* out_present) {
            if (!out_present) return VISE_ERR_INVALID_ARG;
            *out_present = (std::string_view(name.data, name.len) == "natives") ? 1 : 0;
            return VISE_OK;
        }
        static vise_status_t VISE_CALL invoke_fn(void* ctx, uint64_t h, vise_native_ctx_v1* nc) {
            auto* st = static_cast<MockR2Host*>(ctx);
            if (!st || !nc) return VISE_ERR_INVALID_ARG;
            RecordedCall rec{};
            rec.hash = h;
            rec.arg_count = nc->arg_count;
            for (uint32_t i = 0; i < nc->arg_count && i < VISE_NATIVE_MAX_ARGS; ++i) {
                rec.args[i] = nc->args[i];
            }
            st->calls.push_back(rec);
            nc->return_count = 0u;

            auto ret_bool = [&](bool v) { nc->returns[0] = v ? 1u : 0u; nc->return_count = 1u; };
            auto ret_i32 = [&](int32_t v) { nc->returns[0] = static_cast<uint64_t>(static_cast<uint32_t>(v)); nc->return_count = 1u; };
            auto ret_u64 = [&](uint64_t v) { nc->returns[0] = v; nc->return_count = 1u; };
            auto ret_f32 = [&](float v) {
                uint32_t b = 0u; std::memcpy(&b, &v, 4);
                nc->returns[0] = b; nc->return_count = 1u;
            };
            auto ret_handle = [&](vise::NativeHandle hd) {
                nc->returns[0] = hd.lo; nc->returns[1] = hd.hi; nc->return_count = 2u;
            };
            auto ret_vec3 = [&](float x, float y, float z) {
                uint32_t bx = 0u, by = 0u, bz = 0u;
                std::memcpy(&bx, &x, 4); std::memcpy(&by, &y, 4); std::memcpy(&bz, &z, 4);
                nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
                nc->returns[1] = static_cast<uint64_t>(bz);
                nc->return_count = 2u;
            };

            switch (h) {
                case natives::hash::GET_PLAYER_PED:
                case natives::hash::PLAYER_PED_ID:
                    ret_handle(st->ped);
                    break;
                case natives::hash::GET_PARTNER_PED:
                    ret_handle(st->partner);
                    break;
                case natives::hash::DOES_ENTITY_EXIST: {
                    const bool is_partner = (nc->arg_count >= 2u &&
                        nc->args[0] == st->partner.lo && nc->args[1] == st->partner.hi);
                    ret_bool(is_partner ? st->partner_exists : true);
                    break;
                }
                case natives::hash::GET_VEHICLE_PED_IS_USING:
                    ret_handle(st->veh);
                    break;
                case natives::hash::GET_ENTITY_COORDS:
                    ret_vec3(250.0f, -150.0f, 18.0f);
                    break;
                case natives::hash::GET_ENTITY_HEADING:
                    ret_f32(1.25f);
                    break;
                case natives::hash::GET_ENTITY_FORWARD_VECTOR:
                    ret_vec3(0.0f, 1.0f, 0.0f);
                    break;
                case natives::hash::GET_ENTITY_VELOCITY:
                    ret_vec3(0.0f, 5.0f, 0.0f);
                    break;
                case natives::hash::GET_ENTITY_MODEL:
                    ret_u64(0x9132B1FA6B156C7CULL); // emerus
                    break;
                case natives::hash::GET_PED_IN_VEHICLE_SEAT:
                    ret_handle(st->in_driver_seat ? st->ped : vise::NativeHandle{});
                    break;
                case natives::hash::SET_VEHICLE_ON_GROUND_PROPERLY:
                    ret_bool(st->flip_succeeds);
                    break;
                case natives::hash::HAS_NITROUS:
                    ret_bool(true);
                    break;
                case natives::hash::GET_PED_MAX_HEALTH:
                    ret_i32(250);
                    break;
                case natives::hash::GET_PED_MAX_ARMOUR_BODY_PART:
                    ret_f32(50.0f);
                    break;
                case natives::hash::GET_PED_TOTAL_ARMOUR:
                    ret_f32(300.0f);
                    break;
                case natives::hash::GET_PED_GROUP_INDEX:
                    ret_handle(st->group);
                    break;
                case natives::hash::DOES_GROUP_EXIST:
                    ret_bool(true);
                    break;
                case natives::hash::GET_PED_RELATIONSHIP_GROUP_HASH:
                    ret_u64(0x6F0783F5u); // PLAYER
                    break;
                case natives::hash::CREATE_PED_OUTFIT:
                    ret_u64(0xABCD1234ULL);
                    break;
                case natives::hash::PATH_GET_STREET_NAME_AT_COORD:
                    if (nc->arg_count >= 4u) {
                        auto* s = reinterpret_cast<uint32_t*>(static_cast<uintptr_t>(nc->args[2]));
                        auto* c = reinterpret_cast<uint32_t*>(static_cast<uintptr_t>(nc->args[3]));
                        if (s) *s = 0xDEADBEEFu;
                        if (c) *c = 0x00C0FFEEu;
                    }
                    break;
                case natives::hash::PATH_IS_POINT_ON_ROAD:
                    ret_bool(true);
                    break;
                case natives::hash::PATH_GET_NTH_CLOSEST_NODE_ID_HDG:
                    if (nc->arg_count >= 5u) {
                        auto* hdg = reinterpret_cast<float*>(static_cast<uintptr_t>(nc->args[3]));
                        auto* lanes = reinterpret_cast<int32_t*>(static_cast<uintptr_t>(nc->args[4]));
                        if (hdg) *hdg = 0.5f;
                        if (lanes) *lanes = 2;
                    }
                    ret_i32(0x00020010);
                    break;
                case natives::hash::PATH_IS_VEHICLE_NODE_ID_VALID:
                    ret_bool(true);
                    break;
                case natives::hash::PATH_GET_ROAD_NODE_SPEED_LIMIT:
                    ret_f32(45.0f);
                    break;
                case natives::hash::PATH_GET_CLOSEST_VEH_NODE_HEADING:
                    if (nc->arg_count >= 4u) {
                        auto* out_p = reinterpret_cast<natives::AlignedVec3*>(static_cast<uintptr_t>(nc->args[2]));
                        auto* out_h = reinterpret_cast<float*>(static_cast<uintptr_t>(nc->args[3]));
                        if (out_p) *out_p = {260.0f, -140.0f, 18.0f, 0.0f};
                        if (out_h) *out_h = 0.75f;
                    }
                    ret_bool(true);
                    break;
                case natives::hash::PATH_GET_RANDOM_VEHICLE_NODE:
                    if (nc->arg_count >= 8u) {
                        auto* out_p = reinterpret_cast<natives::AlignedVec3*>(static_cast<uintptr_t>(nc->args[6]));
                        auto* out_id = reinterpret_cast<int32_t*>(static_cast<uintptr_t>(nc->args[7]));
                        if (out_p) *out_p = {300.0f, -100.0f, 20.0f, 0.0f};
                        if (out_id) *out_id = 0x00010005;
                    }
                    ret_bool(true);
                    break;
                case natives::hash::IS_LOAD_SCENE_ACTIVE:
                    ret_bool(false);
                    break;
                case natives::hash::LOAD_SCENE_START_SPHERE:
                    ret_bool(true);
                    break;
                default:
                    break;
            }
            return VISE_OK;
        }
    };

    MockR2Host mock{};
    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = &MockR2Host::log_fn;
    host.query_capability = &MockR2Host::query_cap_fn;
    host.invoke_native = &MockR2Host::invoke_fn;

    const auto wave4_tmp = std::filesystem::temp_directory_path();
    const auto wave4_favs = wave4_tmp / L"vise_menu_wave4_favs.json";
    const auto wave4_cfg = wave4_tmp / L"vise_menu_wave4_settings.json";
    {
        std::error_code ec;
        std::filesystem::remove(wave4_favs, ec);
        std::filesystem::remove(wave4_cfg, ec);
    }
    Trainer trainer{};
    trainer.set_favorites_file_path(wave4_favs);
    trainer.set_settings_file_path(wave4_cfg);
    trainer.attach_host(&host);
    trainer.on_script_tick(0.016);

    auto find_row = [](const MenuPage& page, std::string_view label) -> const MenuRow* {
        for (const auto& r : page.rows) {
            if (r.label == label) return &r;
        }
        return nullptr;
    };
    auto find_last_call = [&](uint64_t h) -> const RecordedCall* {
        for (auto it = mock.calls.rbegin(); it != mock.calls.rend(); ++it) {
            if (it->hash == h) return &(*it);
        }
        return nullptr;
    };

    // 3a. Live HUD & Diagnostics zone/street/road telemetry.
    // Road and cash lookups stay idle while the menu is closed. 40 ticks cover
    // more than two slow refreshes (one every 15 ticks).
    auto count_diag_lookups = [&]() {
        std::size_t n = 0u;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::PATH_GET_STREET_NAME_AT_COORD ||
                c.hash == natives::hash::PATH_IS_POINT_ON_ROAD ||
                c.hash == natives::hash::PATH_GET_NTH_CLOSEST_NODE_ID_HDG ||
                c.hash == natives::hash::PATH_GET_ROAD_NODE_SPEED_LIMIT ||
                c.hash == natives::hash::VISE_ADD_CASH) {
                ++n;
            }
        }
        return n;
    };
    for (int i = 0; i < 40; ++i) {
        trainer.on_script_tick(0.016);
    }
    CHECK(count_diag_lookups() == 0u);
    CHECK(find_last_call(natives::hash::GET_PLAYER_CHARACTER_HASH) == nullptr); // closed-menu HUD fast-path skips slow telemetry

    // Opening the menu refreshes them on the next tick.
    trainer.set_menu_input_state(true, false);
    trainer.on_script_tick(0.016);
    CHECK(count_diag_lookups() == 7u); // 3 cash buckets + 4 road reads
    CHECK(find_last_call(natives::hash::GET_PLAYER_CHARACTER_HASH) != nullptr);

    trainer.set_menu_input_state(false, false);
    mock.calls.clear();
    for (int i = 0; i < 40; ++i) {
        trainer.on_script_tick(0.016);
    }
    CHECK(count_diag_lookups() == 0u);

    const HudState hud = trainer.hud_snapshot();
    const LiveDiagnosticsSnapshot diag = trainer.diagnostics_snapshot();
    CHECK(!hud.zone_name.empty());
    CHECK(hud.street_hash == 0xDEADBEEFu);
    CHECK(hud.on_road);
    CHECK(diag.street_hash == 0xDEADBEEFu);
    CHECK(diag.crossing_hash == 0x00C0FFEEu);
    CHECK(diag.on_road);
    CHECK(approx_eq(diag.road_speed_limit_mph, 45.0f));

    // 3b. World -> Zones & Pathfind + Teleport to Nearest Road + Random Nearby Road (8-cell skipped pads).
    const MenuPage world_page = trainer.build_page("world");
    const MenuRow* zones_sub = find_row(world_page, "Zones & Pathfind");
    CHECK(zones_sub != nullptr && zones_sub->kind == RowKind::Submenu && zones_sub->target_menu == "world_zones");

    const MenuPage zones_page = trainer.build_page("world_zones");
    const MenuRow* tp_road = find_row(zones_page, "Teleport to Nearest Road");
    const MenuRow* tp_rand = find_row(zones_page, "Teleport to Random Nearby Road (500m)");
    const MenuRow* rst_zone = find_row(zones_page, "Reset Minimap Zone to WORLD");
    const MenuRow* pm_ovr = find_row(zones_page, "Pausemap Zone Override");
    CHECK(tp_road != nullptr && tp_rand != nullptr && rst_zone != nullptr && pm_ovr != nullptr);

    const MenuPage tp_page = trainer.build_page("teleport");
    CHECK(find_row(tp_page, "Teleport to Nearest Road") != nullptr);

    mock.calls.clear();
    tp_road->on_activate();
    tp_rand->on_activate();
    rst_zone->on_activate();
    pm_ovr->on_toggle(true);
    trainer.on_script_tick(0.016);

    const auto* c_closest = find_last_call(natives::hash::PATH_GET_CLOSEST_VEH_NODE_HEADING);
    CHECK(c_closest != nullptr && c_closest->arg_count == 5u);
    if (c_closest) {
        CHECK((c_closest->args[2] & 0xFu) == 0u); // alignas(16) vmovaps outPos!
    }
    const auto* c_rand = find_last_call(natives::hash::PATH_GET_RANDOM_VEHICLE_NODE);
    CHECK(c_rand != nullptr && c_rand->arg_count == 8u);
    if (c_rand) {
        CHECK(c_rand->args[3] == 0u); // +0x18 skipped cell pad
        CHECK(c_rand->args[5] == 0u); // +0x28 skipped cell pad
    }
    CHECK(find_last_call(natives::hash::MAP_RESET_MINIMAP_CURRENT_ZONE) != nullptr);
    const auto* c_pm = find_last_call(natives::hash::MAP_SET_PAUSEMAP_ZONE_OVERRIDE);
    CHECK(c_pm != nullptr && c_pm->arg_count == 1u && c_pm->args[0] == 1u);

    // 3c. Vehicle Quick-Actions: Full Pit Stop, Flip Vehicle Upright (with fallback), Clone, Super Boost, Seat Swap.
    const MenuPage veh_page = trainer.build_page("vehicle");
    const MenuRow* pit_stop = find_row(veh_page, "Full Pit Stop (Repair + Wash + Refuel + Fix Wheels)");
    const MenuRow* flip_veh = find_row(veh_page, "Flip Vehicle Upright");
    const MenuRow* clone_veh = find_row(veh_page, "Clone Current Vehicle");
    const MenuRow* super_boost = find_row(veh_page, "Super Boost (Launch)");
    const MenuRow* seat_swap = find_row(veh_page, "Seat Swap (Driver / Passenger)");
    CHECK(pit_stop != nullptr && flip_veh != nullptr && clone_veh != nullptr &&
          super_boost != nullptr && seat_swap != nullptr);

    mock.calls.clear();
    mock.flip_succeeds = false;
    mock.in_driver_seat = true;
    pit_stop->on_activate();
    flip_veh->on_activate();
    clone_veh->on_activate();
    super_boost->on_activate();
    seat_swap->on_activate();
    trainer.on_script_tick(0.016);

    CHECK(find_last_call(natives::hash::SET_VEHICLE_FIXED) != nullptr);
    CHECK(find_last_call(natives::hash::RESET_VEHICLE_WHEELS) != nullptr);
    CHECK(find_last_call(natives::hash::RESET_ALL_VEHICLE_DIRT) != nullptr);
    CHECK(find_last_call(natives::hash::WASH_DECALS_FROM_VEHICLE) != nullptr);
    CHECK(find_last_call(natives::hash::REMOVE_DECALS_FROM_VEHICLE) != nullptr);
    CHECK(find_last_call(natives::hash::SET_PETROL_LEVEL_FRACTION) != nullptr);
    CHECK(find_last_call(natives::hash::SET_VEHICLE_ON_GROUND_PROPERLY) != nullptr);
    CHECK(find_last_call(natives::hash::SET_ENTITY_ROTATION) != nullptr); // fallback triggered
    CHECK(find_last_call(natives::hash::SET_VEHICLE_FORWARD_SPEED) != nullptr);
    const auto* c_warp = find_last_call(natives::hash::TASK_WARP_PED_INTO_VEHICLE);
    CHECK(c_warp != nullptr && c_warp->arg_count == 5u && static_cast<int32_t>(c_warp->args[4]) == 0);

    // 3d. Self -> Bodyguards & Companions: Recruit Partner, Spawn Async, Teleport, Heal, Formation, Stale Pruning, Dismiss.
    const MenuPage self_page = trainer.build_page("self");
    const MenuRow* bg_sub = find_row(self_page, "Bodyguards & Companions");
    CHECK(bg_sub != nullptr && bg_sub->kind == RowKind::Submenu && bg_sub->target_menu == "self_bodyguards");

    const MenuPage bg_page = trainer.build_page("self_bodyguards");
    const MenuRow* recruit_row = find_row(bg_page, "Recruit Partner as Bodyguard");
    const MenuRow* spawn_bg = find_row(bg_page, "Spawn Random Bodyguard");
    const MenuRow* any_npc_bg = find_row(bg_page, "Spawn Any NPC as Bodyguard");
    const MenuRow* tp_bg = find_row(bg_page, "Teleport All Bodyguards to Me");
    const MenuRow* heal_bg = find_row(bg_page, "Heal All Bodyguards");
    const MenuRow* form_bg = find_row(bg_page, "Group Formation");
    const MenuRow* dismiss_bg = find_row(bg_page, "Dismiss All Bodyguards");
    CHECK(recruit_row != nullptr && spawn_bg != nullptr && any_npc_bg != nullptr &&
          any_npc_bg->kind == RowKind::Submenu && any_npc_bg->target_menu == "bg_spawn_hub" &&
          tp_bg != nullptr && heal_bg != nullptr && form_bg != nullptr && dismiss_bg != nullptr);

    mock.calls.clear();
    recruit_row->on_activate();
    spawn_bg->on_activate();
    tp_bg->on_activate();
    heal_bg->on_activate();
    form_bg->on_choice(2);
    trainer.on_script_tick(0.016);

    constexpr uint64_t kTrapGetPlayerGroup = 0xCF9B81F4F8A39054ULL;
    CHECK(find_last_call(kTrapGetPlayerGroup) == nullptr);
    CHECK(find_last_call(natives::hash::GET_PED_GROUP_INDEX) != nullptr);
    CHECK(find_last_call(natives::hash::SET_PED_AS_GROUP_MEMBER) != nullptr);
    CHECK(find_last_call(natives::hash::BUDDY_ADD_PED) != nullptr);
    CHECK(find_last_call(natives::hash::SET_ENABLE_BUDDY_MODE) != nullptr);
    // Must NEVER call the crashing CREATE_PED_OUTFIT path; uses TLS ped task spawner instead.
    CHECK(find_last_call(natives::hash::CREATE_PED_OUTFIT) == nullptr);
    const auto* c_form = find_last_call(natives::hash::SET_GROUP_FORMATION);
    CHECK(c_form != nullptr && c_form->arg_count == 3u && static_cast<int32_t>(c_form->args[2]) == 2);

    // Dismiss cleanly (partner is NOT deleted via DELETE_PED).
    mock.calls.clear();
    dismiss_bg->on_activate();
    trainer.on_script_tick(0.016);
    CHECK(find_last_call(natives::hash::REMOVE_PED_FROM_GROUP) != nullptr);
    CHECK(find_last_call(natives::hash::DELETE_PED) == nullptr);

    // Stale-handle pruning: recruit partner, then mark partner as non-existent -> Heal must safely skip without calling SET_ENTITY_HEALTH.
    recruit_row->on_activate();
    trainer.on_script_tick(0.016);
    mock.partner_exists = false;
    mock.calls.clear();
    heal_bg->on_activate();
    trainer.on_script_tick(0.016);
    CHECK(find_last_call(natives::hash::SET_ENTITY_HEALTH) == nullptr);

    // 3e. Luau Scripts page exposes Create Starter Script.
    const MenuPage luau_page = trainer.build_page("luau_scripts");
    CHECK(find_row(luau_page, "Create Starter Script") != nullptr);
}

void test_plugin_menu_registry_and_json_bridge() {
    using namespace vise_menu;

    // 1. C11 extension vtable compatibility check.
    const vise_menu_ext_v1* ext = global_plugin_menu_ext_v1();
    CHECK(ext != nullptr);
    CHECK(vise_menu_ext_compatible(ext) == 1);
    CHECK(ext->size == sizeof(vise_menu_ext_v1));
    CHECK(ext->abi_major == VISE_MENU_EXT_ABI_MAJOR);
    CHECK(ext->abi_minor == VISE_MENU_EXT_ABI_MINOR);
    CHECK(ext->register_submenu != nullptr && ext->unregister_submenu != nullptr);
    CHECK(ext->register_action != nullptr && ext->register_toggle != nullptr);
    CHECK(ext->unregister_item != nullptr && ext->set_toggle_state != nullptr);

    // 1b. Menu extension ABI 1.1 appends is_menu_open after set_toggle_state.
    // It reports the open state vise-menu publishes from its overlay thread.
    CHECK(VISE_MENU_EXT_ABI_MINOR >= 1);
    CHECK(offsetof(vise_menu_ext_v1, is_menu_open) ==
          offsetof(vise_menu_ext_v1, set_toggle_state) + sizeof(void*));
    CHECK(ext->is_menu_open != nullptr);
    CHECK(ext->is_menu_open() == 0);
    global_plugin_menu_registry().set_menu_open(true);
    CHECK(ext->is_menu_open() == 1);
    global_plugin_menu_registry().set_menu_open(false);
    CHECK(ext->is_menu_open() == 0);

    // 2. Register, invoke action/toggle, re-entrant callback, unregister.
    PluginMenuRegistry reg{};
    vise_menu_ext_handle_t sub_h = 0u;
    CHECK(reg.register_submenu("", "Invalid", "desc", &sub_h) == VISE_ERR_INVALID_ARG);
    CHECK(reg.register_submenu("drift_mod", "", "desc", &sub_h) == VISE_ERR_INVALID_ARG);
    CHECK(reg.register_submenu("drift_mod", "Drift Physics", "Custom drift tuning", &sub_h) == VISE_OK);
    CHECK(sub_h != 0u);

    int action_count = 0;
    bool toggle_seen = false;
    vise_menu_ext_handle_t act_h = 0u;
    vise_menu_ext_handle_t tog_h = 0u;
    vise_menu_ext_handle_t root_act_h = 0u;

    // Registering against an unknown submenu fails cleanly.
    CHECK(reg.register_action("missing_page", "Noop", "", []() {}, &act_h) == VISE_ERR_NOT_FOUND);

    // Register action + toggle inside drift_mod, and a quick root item.
    CHECK(reg.register_action("drift_mod", "Kick Tail", "Applies lateral drift impulse.",
        [&]() {
            ++action_count;
            // Verify re-entrant call into registry does not deadlock.
            CHECK(reg.submenu_count() >= 1u);
        }, &act_h) == VISE_OK);
    CHECK(reg.register_toggle("drift_mod", "Drift Smoke", "Thick tire smoke toggle.", false,
        [&](bool v) { toggle_seen = v; }, &tog_h) == VISE_OK);
    CHECK(reg.register_action("", "Quick Drift Reset", "Root extension action.",
        [&]() { action_count += 10; }, &root_act_h) == VISE_OK);

    CHECK(reg.invoke_action(act_h));
    CHECK(action_count == 1);
    CHECK(reg.invoke_action(root_act_h));
    CHECK(action_count == 11);
    CHECK(reg.invoke_toggle(tog_h, true));
    CHECK(toggle_seen == true);

    auto items = reg.snapshot_items("drift_mod");
    CHECK(items.size() == 2u);
    if (items.size() == 2u) {
        CHECK(items[1].kind == ExtItemKind::Toggle && items[1].toggle_state == true);
    }

    CHECK(reg.set_toggle_state(tog_h, false) == VISE_OK);
    items = reg.snapshot_items("drift_mod");
    CHECK(items.size() == 2u && items[1].toggle_state == false);

    // 3. Trainer integration ("Extensions & Custom Menus" + empty state + dynamic submenu).
    Trainer trainer{};
    PluginMenuRegistry empty_reg{};
    trainer.set_extension_registry(&empty_reg);

    auto find_row = [](const MenuPage& page, std::string_view label) -> const MenuRow* {
        for (const auto& r : page.rows) {
            if (r.label == label) {
                return &r;
            }
        }
        return nullptr;
    };

    const MenuPage main_page = trainer.build_page("main");
    const MenuRow* ext_main_row = find_row(main_page, "Extensions & Custom Menus");
    CHECK(ext_main_row != nullptr && ext_main_row->kind == RowKind::Submenu &&
          ext_main_row->target_menu == "extensions");

    const MenuPage empty_ext_page = trainer.build_page("extensions");
    CHECK(find_row(empty_ext_page, "No custom plugin or script menus yet") != nullptr);
    CHECK(find_row(empty_ext_page, "Refresh Script Menus (custom_menu.json)") != nullptr);

    trainer.set_extension_registry(&reg);
    const MenuPage populated_ext_page = trainer.build_page("extensions");
    const MenuRow* drift_sub_row = find_row(populated_ext_page, "Drift Physics");
    CHECK(drift_sub_row != nullptr && drift_sub_row->kind == RowKind::Submenu &&
          drift_sub_row->target_menu == "ext_drift_mod");
    CHECK(find_row(populated_ext_page, "Quick Drift Reset") != nullptr);

    const MenuPage drift_page = trainer.build_page("ext_drift_mod");
    const MenuRow* kick_row = find_row(drift_page, "Kick Tail");
    const MenuRow* smoke_row = find_row(drift_page, "Drift Smoke");
    CHECK(kick_row != nullptr && kick_row->kind == RowKind::Action && kick_row->on_activate);
    CHECK(smoke_row != nullptr && smoke_row->kind == RowKind::Toggle && smoke_row->on_toggle);
    if (kick_row && kick_row->on_activate) {
        kick_row->on_activate();
    }
    if (smoke_row && smoke_row->on_toggle) {
        smoke_row->on_toggle(true);
    }
    CHECK(action_count == 12);
    CHECK(toggle_seen == true);

    // 4. Luau JSON bridge (custom_menu.json -> sync_json_bridge -> custom_menu_cmd.json).
    const auto temp_dir = std::filesystem::temp_directory_path() / "vise_menu_ext_bridge_test";
    std::error_code ec;
    std::filesystem::remove_all(temp_dir, ec);
    std::filesystem::create_directories(temp_dir, ec);
    const auto menu_json = temp_dir / "custom_menu.json";
    const auto cmd_json = temp_dir / "custom_menu_cmd.json";
    reg.set_json_bridge_paths(menu_json, cmd_json);

    {
        std::ofstream ofs(menu_json, std::ios::binary | std::ios::trunc);
        ofs << "{\n"
            << "  \"menus\": [\n"
            << "    {\n"
            << "      \"id\": \"luau_chaos\",\n"
            << "      \"title\": \"Luau Chaos Mod\",\n"
            << "      \"description\": \"Scripted chaos events\",\n"
            << "      \"items\": [\n"
            << "        {\"type\": \"action\", \"id\": \"meteor_rain\", \"label\": \"Meteor Rain\", \"description\": \"Drops meteors\"},\n"
            << "        {\"type\": \"toggle\", \"id\": \"rainbow_sky\", \"label\": \"Rainbow Sky\", \"value\": true}\n"
            << "      ]\n"
            << "    }\n"
            << "  ]\n"
            << "}\n";
    }

    CHECK(reg.sync_json_bridge(true));
    CHECK(reg.submenu_count() == 2u); // Native drift_mod preserved + Luau luau_chaos added
    const auto luau_items = reg.snapshot_items("luau_chaos");
    CHECK(luau_items.size() == 2u);
    if (luau_items.size() == 2u) {
        CHECK(luau_items[0].kind == ExtItemKind::Action && luau_items[0].command_id == "meteor_rain");
        CHECK(luau_items[1].kind == ExtItemKind::Toggle && luau_items[1].toggle_state == true);
        CHECK(reg.invoke_toggle(luau_items[1].handle, false));
        CHECK(std::filesystem::exists(cmd_json, ec));
        std::ifstream ifs(cmd_json, std::ios::binary);
        std::ostringstream ss;
        ss << ifs.rdbuf();
        const std::string cmd_text = ss.str();
        CHECK(cmd_text.find("\"session\": \"") != std::string::npos);
        CHECK(cmd_text.find("\"menu_id\": \"luau_chaos\"") != std::string::npos);
        CHECK(cmd_text.find("\"item_id\": \"rainbow_sky\"") != std::string::npos);
        CHECK(cmd_text.find("\"type\": \"toggle\"") != std::string::npos);
        CHECK(cmd_text.find("\"value\": false") != std::string::npos);
    }

    // Re-sync preserves Luau toggle state and never removes NativePlugin submenus.
    CHECK(reg.sync_json_bridge(true));
    const auto luau_items_after = reg.snapshot_items("luau_chaos");
    CHECK(luau_items_after.size() == 2u && luau_items_after[1].toggle_state == false);
    CHECK(reg.find_submenu("drift_mod").has_value());

    // Failed writes must never produce an ON/OFF success toast.
    const auto custom_page = trainer.build_page("ext_luau_chaos");
    const auto* sky = find_row(custom_page, "Rainbow Sky");
    const auto* rain = find_row(custom_page, "Meteor Rain");
    CHECK(sky && sky->on_toggle && rain && rain->on_activate);
    if (sky && sky->on_toggle && rain && rain->on_activate) {
        std::vector<std::string> messages;
        trainer.set_toast_sink([&](std::string msg) { messages.push_back(std::move(msg)); });
        reg.set_json_bridge_paths(menu_json, menu_json / "blocked.json");
        sky->on_toggle(true);
        rain->on_activate();
        CHECK(messages.size() == 2u && messages[0] == "Could not send command for Rainbow Sky" &&
              messages[1] == "Could not send command for Meteor Rain");
        reg.set_json_bridge_paths(menu_json, cmd_json);
        sky->on_toggle(true);
        CHECK(messages.size() == 3u && messages.back() == "Rainbow Sky ON");
        trainer.set_toast_sink({});
    }

    // A replacement invalidates cached handles and starts with an empty page.
    vise_menu_ext_handle_t replacement = 0u;
    CHECK(reg.register_submenu("drift_mod", "Drift Reloaded", "New description", &replacement) == VISE_OK);
    CHECK(replacement != 0u && replacement != sub_h);
    CHECK(reg.unregister_submenu(sub_h) == VISE_ERR_NOT_FOUND);
    CHECK(reg.snapshot_items("drift_mod").empty());
    CHECK(!reg.invoke_action(act_h));
    CHECK(!reg.invoke_toggle(tog_h, true));
    CHECK(reg.snapshot_items("").size() == 1u);
    CHECK(reg.snapshot_items("luau_chaos").size() == 2u);
    const auto reloaded = reg.find_submenu("drift_mod");
    CHECK(reloaded.has_value() && reloaded->title == "Drift Reloaded" &&
          reloaded->description == "New description");
    vise_menu_ext_handle_t new_action = 0u;
    CHECK(reg.register_action("drift_mod", "New Drift Action", "", [&]() { action_count += 100; },
                              &new_action) == VISE_OK);
    CHECK(reg.snapshot_items("drift_mod").size() == 1u);
    const auto before_reload_action = action_count;
    CHECK(reg.invoke_action(new_action));
    CHECK(action_count == before_reload_action + 100);

    CHECK(reg.unregister_item(root_act_h) == VISE_OK);
    CHECK(reg.unregister_item(root_act_h) == VISE_ERR_NOT_FOUND);
    CHECK(reg.unregister_submenu(replacement) == VISE_OK);
    CHECK(!reg.find_submenu("drift_mod").has_value());
    CHECK(reg.snapshot_items("drift_mod").empty());

    std::filesystem::remove_all(temp_dir, ec);

    // 5. Thread-safety stress test across 4 concurrent worker threads.
    PluginMenuRegistry stress_reg{};
    std::atomic<int> total_invocations{0};
    std::vector<std::thread> workers;
    workers.reserve(4u);
    for (int t = 0; t < 4; ++t) {
        workers.emplace_back([&, t]() {
            const std::string pid = "thread_sub_" + std::to_string(t);
            vise_menu_ext_handle_t sh = 0u;
            if (stress_reg.register_submenu(pid, "Sub " + std::to_string(t), "stress", &sh) == VISE_OK) {
                for (int i = 0; i < 20; ++i) {
                    vise_menu_ext_handle_t ih = 0u;
                    if (stress_reg.register_action(pid, "Act " + std::to_string(i), "",
                            [&]() { total_invocations.fetch_add(1, std::memory_order_relaxed); }, &ih) == VISE_OK) {
                        (void)stress_reg.invoke_action(ih);
                        (void)stress_reg.snapshot_submenus();
                        (void)stress_reg.snapshot_items(pid);
                        (void)stress_reg.unregister_item(ih);
                    }
                }
                (void)stress_reg.unregister_submenu(sh);
            }
        });
    }
    for (auto& w : workers) {
        w.join();
    }
    CHECK(total_invocations.load(std::memory_order_relaxed) == 80);
    CHECK(stress_reg.submenu_count() == 0u);
    CHECK(stress_reg.item_count() == 0u);
}

void test_font_scale_setting() {
    using namespace vise_menu;

    // 1. Sanitization & preset index mapping.
    CHECK(approx_eq(sanitize_font_scale(std::numeric_limits<float>::quiet_NaN()), 1.0f));
    CHECK(approx_eq(sanitize_font_scale(0.10f), kFontScaleMin));
    CHECK(approx_eq(sanitize_font_scale(4.00f), kFontScaleMax));
    CHECK(font_scale_to_preset_index(1.00f) == 1);
    CHECK(font_scale_to_preset_index(1.30f) == 3);
    CHECK(approx_eq(MenuSettings{}.font_scale, 1.0f));

    // 2. JSON round-trip; a file without the key keeps the default; out-of-range clamps.
    MenuSettingsStore store{};
    MenuProfileData prof{};
    prof.ui.font_scale = 1.15f;
    store.set_data(prof);
    const std::string json = store.serialize_json();
    CHECK(json.find("\"font_scale\": 1.15") != std::string::npos);
    MenuProfileData parsed{};
    CHECK(MenuSettingsStore::parse_json(json, parsed));
    CHECK(approx_eq(parsed.ui.font_scale, 1.15f));

    MenuProfileData legacy{};
    CHECK(MenuSettingsStore::parse_json("{\"ui\":{\"ui_scale\":1.30}}", legacy));
    CHECK(approx_eq(legacy.ui.font_scale, 1.0f));

    MenuProfileData clamped_hi{};
    CHECK(MenuSettingsStore::parse_json("{\"ui\":{\"font_scale\":9.0}}", clamped_hi));
    CHECK(approx_eq(clamped_hi.ui.font_scale, kFontScaleMax));

    // 3. Font size grows text only: panel geometry stays put.
    MenuSettings cfg{};
    const MenuLayout base = compute_menu_layout(cfg, 1920.0f, 1080.0f, true);
    cfg.font_scale = 1.30f;
    const MenuLayout big = compute_menu_layout(cfg, 1920.0f, 1080.0f, true);
    CHECK(approx_eq(big.text_scale, 1.30f));
    CHECK(approx_eq(big.body_size, base.body_size * 1.30f, 0.01f));
    CHECK(approx_eq(big.row_h, base.row_h));
    CHECK(approx_eq(big.menu_w, base.menu_w));
    CHECK(approx_eq(big.header_h, base.header_h));
    CHECK(big.body_size < big.row_h); // Largest preset still fits a row.

    // 4. Settings page lists Font Size right below UI Scale and applies presets.
    Trainer trainer{};
    const MenuPage page = trainer.build_page("settings");
    std::size_t ui_idx = page.rows.size();
    std::size_t font_idx = page.rows.size();
    for (std::size_t i = 0; i < page.rows.size(); ++i) {
        if (page.rows[i].label == "UI Scale") ui_idx = i;
        if (page.rows[i].label == "Font Size") font_idx = i;
    }
    CHECK(font_idx < page.rows.size() && font_idx == ui_idx + 1);
    if (font_idx < page.rows.size()) {
        const MenuRow& row = page.rows[font_idx];
        CHECK(row.kind == RowKind::Choice);
        CHECK(row.choices.size() == kFontScalePresets.size());
        CHECK(row.choice_index == 1);
        if (row.on_choice) {
            row.on_choice(3);
        }
        CHECK(approx_eq(trainer.menu_settings().font_scale, 1.30f));
    }
}

void test_ui_scale_persistence_clamping_and_rendering() {
    using namespace vise_menu;

    // 1. Sanitization & preset index mapping.
    CHECK(approx_eq(sanitize_ui_scale(std::numeric_limits<float>::quiet_NaN()), 1.0f));
    CHECK(approx_eq(sanitize_ui_scale(std::numeric_limits<float>::infinity()), 1.0f));
    CHECK(approx_eq(sanitize_ui_scale(0.10f), kUiScaleMin));
    CHECK(approx_eq(sanitize_ui_scale(4.00f), kUiScaleMax));
    CHECK(approx_eq(sanitize_ui_scale(1.15f), 1.15f));

    CHECK(ui_scale_to_preset_index(0.85f) == 0);
    CHECK(ui_scale_to_preset_index(1.00f) == 1);
    CHECK(ui_scale_to_preset_index(1.15f) == 2);
    CHECK(ui_scale_to_preset_index(1.30f) == 3);
    CHECK(ui_scale_to_preset_index(1.50f) == 4);

    // 2. MenuSettingsStore JSON round-trip and out-of-range clamping.
    MenuSettingsStore store{};
    MenuProfileData prof{};
    prof.ui.ui_scale = 1.30f;
    store.set_data(prof);
    const std::string json = store.serialize_json();
    CHECK(json.find("\"ui_scale\": 1.30") != std::string::npos);

    MenuProfileData parsed{};
    CHECK(MenuSettingsStore::parse_json(json, parsed));
    CHECK(approx_eq(parsed.ui.ui_scale, 1.30f));

    // Out-of-range JSON values clamp cleanly to [0.85, 1.50].
    MenuProfileData clamped_lo{};
    CHECK(MenuSettingsStore::parse_json("{\"ui\":{\"ui_scale\":0.25}}", clamped_lo));
    CHECK(approx_eq(clamped_lo.ui.ui_scale, 0.85f));

    MenuProfileData clamped_hi{};
    CHECK(MenuSettingsStore::parse_json("{\"ui\":{\"ui_scale\":3.75}}", clamped_hi));
    CHECK(approx_eq(clamped_hi.ui.ui_scale, 1.50f));

    // 3. Settings -> Appearance exposes UI Scale choice and updates MenuSettings.
    Trainer trainer{};
    const MenuPage settings_page = trainer.build_page("settings");
    const MenuRow* appearance_hdr = nullptr;
    const MenuRow* ui_scale_row = nullptr;
    for (const auto& r : settings_page.rows) {
        if (r.kind == RowKind::SectionHeader && r.label == "APPEARANCE") {
            appearance_hdr = &r;
        } else if (r.label == "UI Scale") {
            ui_scale_row = &r;
        }
    }
    CHECK(appearance_hdr != nullptr);
    CHECK(ui_scale_row != nullptr && ui_scale_row->kind == RowKind::Choice);
    if (ui_scale_row) {
        CHECK(ui_scale_row->choices.size() == 5u);
        CHECK(ui_scale_row->choice_index == 1); // 1.0x default
        if (ui_scale_row->on_choice) {
            ui_scale_row->on_choice(4); // 1.5x
        }
        CHECK(approx_eq(trainer.menu_settings().ui_scale, 1.50f));
        if (ui_scale_row->on_choice) {
            ui_scale_row->on_choice(0); // 0.85x
        }
        CHECK(approx_eq(trainer.menu_settings().ui_scale, 0.85f));
    }

    // 4. MenuUi bounds and headless rendering across 0.85x, 1.0x, 1.5x (including 1280x800 Steam Deck).
    MenuUi ui{};
    ui.set_open(true);
    ui.set_page_builder([](const std::string& id) {
        MenuPage p{};
        p.id = id;
        p.subtitle = "Main";
        for (int i = 0; i < 6; ++i) {
            MenuRow r{};
            r.kind = RowKind::Action;
            r.label = "Option " + std::to_string(i);
            r.description = "Scaling verification row.";
            p.rows.push_back(std::move(r));
        }
        return p;
    });

    auto s = ui.settings();
    s.ui_scale = 0.85f;
    ui.set_settings(s);
    const auto b_small = ui.menu_panel_bounds(2560.0f, 1440.0f);

    s.ui_scale = 1.00f;
    ui.set_settings(s);
    const auto b_default = ui.menu_panel_bounds(2560.0f, 1440.0f);

    s.ui_scale = 1.50f;
    ui.set_settings(s);
    const auto b_large = ui.menu_panel_bounds(2560.0f, 1440.0f);

    CHECK(b_small.width < b_default.width && b_default.width < b_large.width);
    CHECK(b_small.height < b_default.height && b_default.height < b_large.height);

    // Steam Deck 1280x800 at 1.5x stays safely within viewport bounds.
    const auto b_deck = ui.menu_panel_bounds(1280.0f, 800.0f);
    CHECK(b_deck.x >= 8.0f && b_deck.y >= 8.0f);
    CHECK(b_deck.x + b_deck.width <= 1280.0f);
    CHECK(b_deck.y + b_deck.height <= 800.0f);

    ImGuiContext* ctx = ImGui::CreateContext();
    ImGui::SetCurrentContext(ctx);
    ImGuiIO& io = ImGui::GetIO();
    io.IniFilename = nullptr;
    io.DisplaySize = ImVec2(1280.0f, 800.0f);
    unsigned char* tex_px = nullptr;
    int tex_w = 0, tex_h = 0;
    io.Fonts->GetTexDataAsRGBA32(&tex_px, &tex_w, &tex_h);
    HudState hud{};
    hud.show_speedometer = true;
    hud.in_vehicle = true;
    hud.speed_kmh = 142.0f;
    hud.engine_rpm = 5400.0f;
    s.show_telemetry_hud = true;
    ui.set_settings(s);
    ui.push_toast("UI Scale 1.5x", 1.5);
    ImGui::NewFrame();
    ui.render(ImGui::GetBackgroundDrawList(), 1280.0f, 800.0f, nullptr, nullptr, nullptr, hud, 0.016f);
    ImGui::Render();
    const auto b_deck_exact = ui.menu_panel_bounds(1280.0f, 800.0f);
    CHECK(b_deck_exact.x + b_deck_exact.width <= 1280.0f);
    CHECK(b_deck_exact.y + b_deck_exact.height <= 800.0f);
    ImGui::DestroyContext(ctx);
}

void test_wave4_freecam_favorites_reset_and_timescale() {
    using namespace vise_menu;

    // 1. Pure clamping & preset helpers (Freecam FOV, Speed Scale, Time Scale)
    CHECK(approx_eq(sanitize_freecam_fov(5.0f), 20.0f));
    CHECK(approx_eq(sanitize_freecam_fov(20.0f), 20.0f));
    CHECK(approx_eq(sanitize_freecam_fov(72.0f), 72.0f));
    CHECK(approx_eq(sanitize_freecam_fov(110.0f), 110.0f));
    CHECK(approx_eq(sanitize_freecam_fov(120.0f), 120.0f));
    CHECK(approx_eq(sanitize_freecam_fov(180.0f), 120.0f));
    CHECK(approx_eq(sanitize_freecam_fov(std::numeric_limits<float>::quiet_NaN()), 60.0f));
    CHECK(approx_eq(sanitize_freecam_fov(std::numeric_limits<float>::infinity()), 60.0f));

    CHECK(approx_eq(sanitize_freecam_speed_mult(0.0f), 0.25f));
    CHECK(approx_eq(sanitize_freecam_speed_mult(-2.0f), 0.25f));
    CHECK(approx_eq(sanitize_freecam_speed_mult(0.25f), 0.25f));
    CHECK(approx_eq(sanitize_freecam_speed_mult(2.5f), 2.5f));
    CHECK(approx_eq(sanitize_freecam_speed_mult(5.0f), 5.0f));
    CHECK(approx_eq(sanitize_freecam_speed_mult(99.0f), 5.0f));
    CHECK(approx_eq(sanitize_freecam_speed_mult(std::numeric_limits<float>::quiet_NaN()), 1.0f));

    CHECK(approx_eq(sanitize_time_scale(0.0f), 0.05f));
    CHECK(approx_eq(sanitize_time_scale(-0.5f), 0.05f));
    CHECK(approx_eq(sanitize_time_scale(0.1f), 0.1f));
    CHECK(approx_eq(sanitize_time_scale(0.25f), 0.25f));
    CHECK(approx_eq(sanitize_time_scale(0.5f), 0.5f));
    CHECK(approx_eq(sanitize_time_scale(1.0f), 1.0f));
    CHECK(approx_eq(sanitize_time_scale(3.0f), 1.0f));
    CHECK(approx_eq(sanitize_time_scale(std::numeric_limits<float>::quiet_NaN()), 1.0f));
    CHECK(approx_eq(sanitize_time_scale(std::numeric_limits<float>::infinity()), 1.0f));

    CHECK(time_scale_to_preset_index(1.0f) == 0);
    CHECK(time_scale_to_preset_index(0.5f) == 1);
    CHECK(time_scale_to_preset_index(0.25f) == 2);
    CHECK(time_scale_to_preset_index(0.1f) == 3);
    CHECK(time_scale_to_preset_index(0.0f) == 3); // Clamps to 0.05f -> closest preset is 0.1x

    // 2. Recent Vehicle Spawn History (max 10, MRU deduplication, JSON persistence, top_favorite)
    {
        VehicleFavoritesStore store{};
        CHECK(!store.top_favorite().has_value());
        CHECK(store.recent_spawns().empty());

        store.toggle_favorite("banshee");
        store.toggle_favorite("tempesta");
        CHECK(store.top_favorite().has_value() && *store.top_favorite() == "banshee");

        // Record 12 distinct models -> capped at 10, most recent at index 0.
        for (int i = 1; i <= 12; ++i) {
            store.record_recent_spawn("Model_" + std::to_string(i), "Vehicle " + std::to_string(i));
        }
        CHECK(store.recent_spawns().size() == VehicleFavoritesStore::kMaxRecentSpawns);
        CHECK(store.recent_spawns().front().model == "model_12");
        CHECK(store.recent_spawns().back().model == "model_3");

        // Re-spawning an existing entry moves it to index 0 without duplicating.
        store.record_recent_spawn("MODEL_5", "Vehicle 5");
        CHECK(store.recent_spawns().size() == VehicleFavoritesStore::kMaxRecentSpawns);
        CHECK(store.recent_spawns()[0].model == "model_5");
        CHECK(store.recent_spawns()[1].model == "model_12");

        // Blank model ignored.
        store.record_recent_spawn("   ", "");
        CHECK(store.recent_spawns().size() == VehicleFavoritesStore::kMaxRecentSpawns);

        // JSON round-trip preserves favorites + recent spawns.
        const std::string json = store.serialize_json();
        VehicleFavoritesStore reloaded{};
        CHECK(reloaded.parse_json(json));
        CHECK(reloaded.top_favorite().has_value() && *reloaded.top_favorite() == "banshee");
        CHECK(reloaded.recent_spawns().size() == VehicleFavoritesStore::kMaxRecentSpawns);
        CHECK(reloaded.recent_spawns()[0].model == "model_5");
        CHECK(reloaded.recent_spawns()[0].display_name == "Vehicle 5");

        // Legacy JSON without "recent" still parses cleanly.
        VehicleFavoritesStore legacy{};
        CHECK(legacy.parse_json("{\"favorites\": [\"furia\"], \"presets\": []}"));
        CHECK(legacy.is_favorite("furia"));
        CHECK(legacy.recent_spawns().empty());

        store.clear_recent_spawns();
        CHECK(store.recent_spawns().empty());
    }

    // 3. Mock Host API tests for Freecam / Photo Mode, Player Quick-Reset, Recent Spawns & Time-Scale
    struct CallLog {
        uint64_t hash = 0;
        uint32_t arg_count = 0;
        std::array<uint64_t, 12> args{};
    };
    struct Wave4Mock {
        std::vector<CallLog> calls;
        int32_t active_cam = -1;
        int32_t next_cam = 100;
        bool in_veh = true;
        uint64_t veh_model = 0x1234567890ABCDEFULL;
        bool hud_enabled = true;
        bool clock_paused = false;
        float last_time_scale = 1.0f;

        static void VISE_CALL log_fn(void*, vise_log_level_t, vise_str_view_t) {}
        static vise_status_t VISE_CALL query_cap_fn(void*, vise_str_view_t, int32_t* out) {
            if (out) *out = 1;
            return VISE_OK;
        }
        static vise_status_t VISE_CALL invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
            auto* st = static_cast<Wave4Mock*>(ctx);
            if (!st || !nc) return VISE_ERR_INVALID_ARG;

            CallLog log{};
            log.hash = hash;
            log.arg_count = nc->arg_count;
            for (uint32_t i = 0; i < nc->arg_count && i < log.args.size(); ++i) {
                log.args[i] = nc->args[i];
            }
            st->calls.push_back(log);
            nc->return_count = 0u;

            auto write_vec3 = [&](float x, float y, float z) {
                uint32_t bx = 0, by = 0, bz = 0;
                std::memcpy(&bx, &x, sizeof(x));
                std::memcpy(&by, &y, sizeof(y));
                std::memcpy(&bz, &z, sizeof(z));
                nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
                nc->returns[1] = static_cast<uint64_t>(bz);
                nc->return_count = 2u;
            };
            auto ret_u64 = [&](uint64_t v) { nc->returns[0] = v; nc->return_count = 1u; };
            auto ret_f32 = [&](float f) {
                uint32_t b = 0;
                std::memcpy(&b, &f, sizeof(f));
                nc->returns[0] = b;
                nc->return_count = 1u;
            };

            switch (hash) {
                case natives::hash::PLAYER_PED_ID:
                    nc->returns[0] = 0x101u;
                    nc->returns[1] = 0u;
                    nc->return_count = 2u;
                    break;
                case natives::hash::PLAYER_ID:
                    ret_u64(0u);
                    break;
                case natives::hash::DOES_ENTITY_EXIST:
                    ret_u64((nc->arg_count >= 1u && nc->args[0] != 0u) ? 1u : 0u);
                    break;
                case natives::hash::GET_VEHICLE_PED_IS_USING:
                    nc->returns[0] = st->in_veh ? 0x202u : 0u;
                    nc->returns[1] = 0u;
                    nc->return_count = 2u;
                    break;
                case natives::hash::GET_ENTITY_MODEL:
                    ret_u64(st->veh_model);
                    break;
                case natives::hash::GET_ENTITY_COORDS:
                    write_vec3(10.0f, 20.0f, 30.0f);
                    break;
                case natives::hash::GET_ENTITY_HEADING:
                    ret_f32(0.5f);
                    break;
                case natives::hash::GET_PED_MAX_HEALTH:
                    ret_u64(200u);
                    break;
                case natives::hash::GET_PED_MAX_ARMOUR_BODY_PART:
                    ret_f32(100.0f);
                    break;
                case natives::hash::GET_GAMEPLAY_CAM_COORD:
                    write_vec3(100.0f, 200.0f, 50.0f);
                    break;
                case natives::hash::GET_GAMEPLAY_CAM_ROT:
                    write_vec3(-0.15f, 0.0f, 1.10f);
                    break;
                case natives::hash::CREATE_CAMERA_WITH_PARAMS:
                    st->active_cam = st->next_cam++;
                    ret_u64(static_cast<uint64_t>(st->active_cam));
                    break;
                case natives::hash::DOES_CAM_EXIST: {
                    const int32_t h = (nc->arg_count >= 1u) ? static_cast<int32_t>(nc->args[0]) : -1;
                    ret_u64((h >= 0 && h == st->active_cam) ? 1u : 0u);
                    break;
                }
                case natives::hash::DESTROY_CAM:
                    if (nc->arg_count >= 1u && static_cast<int32_t>(nc->args[0]) == st->active_cam) {
                        st->active_cam = -1;
                    }
                    break;
                case natives::hash::SET_HUD_ENABLED:
                    if (nc->arg_count >= 1u) st->hud_enabled = (nc->args[0] != 0u);
                    break;
                case natives::hash::PAUSE_CLOCK:
                    if (nc->arg_count >= 1u) st->clock_paused = (nc->args[0] != 0u);
                    break;
                case natives::hash::SET_TIME_SCALE:
                    if (nc->arg_count >= 1u) {
                        const uint32_t b = static_cast<uint32_t>(nc->args[0]);
                        std::memcpy(&st->last_time_scale, &b, sizeof(float));
                    }
                    break;
                case natives::hash::LOAD_SCENE_START_SPHERE:
                case natives::hash::IS_LOAD_SCENE_LOADED:
                case natives::hash::HAS_COLLISION_LOADED_AT_POS:
                    ret_u64(1u);
                    break;
                default:
                    break;
            }
            return VISE_OK;
        }
    };

    Wave4Mock mock{};
    CHECK(!kVehicleCatalog.empty());
    mock.veh_model = kVehicleCatalog[0].expected_mm3_lo64;

    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = &Wave4Mock::log_fn;
    host.query_capability = &Wave4Mock::query_cap_fn;
    host.invoke_native = &Wave4Mock::invoke_fn;

    auto find_row = [](const MenuPage& page, const std::string& label) -> const MenuRow* {
        for (const auto& r : page.rows) {
            if (r.label == label) return &r;
        }
        return nullptr;
    };
    auto has_call = [&](uint64_t h) -> bool {
        for (const auto& c : mock.calls) {
            if (c.hash == h) return true;
        }
        return false;
    };
    auto count_calls = [&](uint64_t h) -> int {
        int n = 0;
        for (const auto& c : mock.calls) {
            if (c.hash == h) ++n;
        }
        return n;
    };

    const auto wave4_tmp = std::filesystem::temp_directory_path();
    const auto wave4_favs = wave4_tmp / L"vise_menu_wave4_favs.json";
    const auto wave4_cfg = wave4_tmp / L"vise_menu_wave4_settings.json";
    {
        std::error_code ec;
        std::filesystem::remove(wave4_favs, ec);
        std::filesystem::remove(wave4_cfg, ec);
    }
    Trainer trainer{};
    trainer.set_favorites_file_path(wave4_favs);
    trainer.set_settings_file_path(wave4_cfg);
    trainer.attach_host(&host);

    // 3a. Freecam / Photo Mode submenu + FOV/Speed clamping + Freeze Time + Hide HUD + Safe Teleport + Search suppression
    {
        MenuPage cam_root = trainer.build_page("camera");
        const MenuRow* photo_sub = find_row(cam_root, "Freecam / Photo Mode");
        CHECK(photo_sub != nullptr && photo_sub->kind == RowKind::Submenu && photo_sub->target_menu == "camera_freecam");

        MenuPage world_root = trainer.build_page("world");
        const MenuRow* world_fc_sub = find_row(world_root, "Free-Cam / Photo Mode");
        CHECK(world_fc_sub != nullptr && world_fc_sub->kind == RowKind::Submenu && world_fc_sub->target_menu == "camera_freecam");

        MenuPage photo = trainer.build_page("camera_freecam");
        const MenuRow* toggle_fc   = find_row(photo, "Free-Cam / Photo Mode");
        const MenuRow* preset_row  = find_row(photo, "Speed Preset");
        const MenuRow* speed_row   = find_row(photo, "Freecam Speed");
        const MenuRow* fov_row     = find_row(photo, "Freecam FOV");
        const MenuRow* roll_row    = find_row(photo, "Camera Roll");
        const MenuRow* freeze_row  = find_row(photo, "Freeze World / Pause Clock");
        const MenuRow* hud_row     = find_row(photo, "Hide HUD");
        const MenuRow* tp_row      = find_row(photo, "Teleport Player to Camera");
        CHECK(toggle_fc != nullptr && toggle_fc->on_toggle);
        CHECK(preset_row != nullptr && preset_row->on_choice && preset_row->choices.size() == 4u);
        CHECK(speed_row != nullptr && speed_row->on_float && approx_eq(speed_row->float_min, 0.25f) && approx_eq(speed_row->float_max, 5.0f));
        CHECK(fov_row != nullptr && fov_row->on_float && approx_eq(fov_row->float_min, 20.0f) && approx_eq(fov_row->float_max, 120.0f));
        CHECK(roll_row != nullptr && roll_row->on_float && approx_eq(roll_row->float_min, -80.0f) && approx_eq(roll_row->float_max, 80.0f));
        CHECK(freeze_row != nullptr && freeze_row->on_toggle);
        CHECK(hud_row != nullptr && hud_row->on_toggle);
        CHECK(tp_row != nullptr && tp_row->on_activate);

        // Search-active suppression state
        CHECK(!trainer.is_menu_search_active());
        trainer.set_menu_input_state(true, true);
        CHECK(trainer.is_menu_search_active());
        trainer.set_menu_input_state(false, false);
        CHECK(!trainer.is_menu_search_active());

        // Turn Freecam ON, adjust speed & out-of-range FOV (clamped to 120), roll tilt, freeze time, hide HUD.
        mock.calls.clear();
        toggle_fc->on_toggle(true);
        speed_row->on_float(10.0f); // clamps to 5.0x
        fov_row->on_float(150.0f);  // clamps to 120 deg
        roll_row->on_float(15.0f);
        freeze_row->on_toggle(true);
        hud_row->on_toggle(true);
        trainer.on_script_tick(0.016);

        CHECK(trainer.is_freecam_active());
        CHECK(mock.active_cam >= 0);
        CHECK(mock.clock_paused);
        CHECK(!mock.hud_enabled);

        // Verify clamped slider values on rebuild.
        MenuPage photo2 = trainer.build_page("camera_freecam");
        const MenuRow* speed_row2 = find_row(photo2, "Freecam Speed");
        const MenuRow* fov_row2 = find_row(photo2, "Freecam FOV");
        const MenuRow* roll_row2 = find_row(photo2, "Camera Roll");
        CHECK(speed_row2 != nullptr && approx_eq(speed_row2->float_val, 5.0f));
        CHECK(fov_row2 != nullptr && approx_eq(fov_row2->float_val, 120.0f));
        CHECK(roll_row2 != nullptr && approx_eq(roll_row2->float_val, 15.0f));

        // Verify Settings > Diagnostics > Plugin Performance hierarchy + Reset Peak Stats + Perf HUD toggle.
        MenuPage settings_p = trainer.build_page("settings");
        const MenuRow* diag_sub = find_row(settings_p, "Diagnostics");
        CHECK(diag_sub != nullptr && diag_sub->kind == RowKind::Submenu && diag_sub->target_menu == "settings_diagnostics");
        MenuPage diag_p = trainer.build_page("settings_diagnostics");
        const MenuRow* perf_sub = find_row(diag_p, "Plugin Performance");
        CHECK(perf_sub != nullptr && perf_sub->kind == RowKind::Submenu && perf_sub->target_menu == "settings_perf");
        MenuPage perf_p = trainer.build_page("settings_perf");
        const MenuRow* reset_peaks = find_row(perf_p, "Reset Peak Stats");
        const MenuRow* perf_hud_row = find_row(perf_p, "Compact Perf HUD (FPS + Tick ms)");
        CHECK(reset_peaks != nullptr && reset_peaks->on_activate);
        CHECK(perf_hud_row != nullptr && perf_hud_row->on_toggle);
        CHECK(trainer.perf_snapshot().total_ticks > 0u);
        reset_peaks->on_activate();
        perf_hud_row->on_toggle(true);
        CHECK(trainer.menu_settings().show_perf_hud);
        perf_hud_row->on_toggle(false);

        // Verify Teleport Player to Camera initiates safe ground-sweep teleport (LOAD_SCENE_START_SPHERE).
        mock.calls.clear();
        tp_row->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(has_call(natives::hash::LOAD_SCENE_START_SPHERE));
        CHECK(has_call(natives::hash::REQUEST_COLLISION_AT_COORD));

        // Turning Freecam OFF cleanly restores Photo Mode Hide HUD & Pause Clock.
        toggle_fc->on_toggle(false);
        trainer.on_script_tick(0.016);
        CHECK(!trainer.is_freecam_active());
        CHECK(mock.hud_enabled);
        CHECK(!mock.clock_paused);

        // Re-enable Freecam + Photo Mode toggles so the end-of-test shutdown_restore() check verifies unload cleanup too.
        toggle_fc->on_toggle(true);
        freeze_row->on_toggle(true);
        hud_row->on_toggle(true);
        trainer.on_script_tick(0.016);
        CHECK(trainer.is_freecam_active());
        CHECK(mock.clock_paused);
        CHECK(!mock.hud_enabled);
    }

    // 3b. Player Quick-Reset at the top of Self
    {
        mock.calls.clear();
        MenuPage self_page = trainer.build_page("self");
        CHECK(!self_page.rows.empty());
        CHECK(self_page.rows[0].label == "Full Player Reset (Heal + Armor + Clear Wanted + Clean)");
        CHECK(self_page.rows[0].on_activate != nullptr);
        self_page.rows[0].on_activate();
        trainer.on_script_tick(0.016);

        CHECK(has_call(natives::hash::SET_ENTITY_HEALTH));
        CHECK(count_calls(natives::hash::FORCE_SET_PED_ARMOUR_ON_BODY_PART) == 6);
        CHECK(has_call(natives::hash::CLEAR_PLAYER_WANTED_LEVEL));
        CHECK(has_call(natives::hash::CLEAR_PED_BLOOD_DAMAGE));
        CHECK(has_call(natives::hash::CLEAR_PED_WETNESS));
    }

    // 3b2. Self > Jason & Lucia Relationship: nothing is written until Apply, then bounds are widened, set, cleared
    {
        MenuPage self_page = trainer.build_page("self");
        const MenuRow* rel_row = find_row(self_page, "Jason & Lucia Relationship");
        CHECK(rel_row != nullptr && rel_row->target_menu == "self_relationship");

        mock.calls.clear();
        MenuPage rel_page = trainer.build_page("self_relationship");
        const MenuRow* target_row = find_row(rel_page, "Target Value");
        const MenuRow* apply_row = find_row(rel_page, "Apply Target Value");
        const MenuRow* lock_row = find_row(rel_page, "Lock Relationship Level");
        const MenuRow* unlock_row = find_row(rel_page, "Unlock Relationship Level");
        CHECK(target_row != nullptr && apply_row != nullptr && lock_row != nullptr && unlock_row != nullptr);
        if (target_row != nullptr && apply_row != nullptr) {
            CHECK(target_row->choices.size() == 21u);
            target_row->on_choice(14);
            trainer.on_script_tick(0.016);
            CHECK(!has_call(natives::hash::SET_RELATIONSHIP_VALUE));

            apply_row->on_activate();
            trainer.on_script_tick(0.016);
            const std::array<uint64_t, 5> expected{
                natives::hash::SET_RELATIONSHIP_VALUE_LOWER_BOUND,
                natives::hash::SET_RELATIONSHIP_VALUE_UPPER_BOUND,
                natives::hash::SET_RELATIONSHIP_VALUE,
                natives::hash::CLEAR_RELATIONSHIP_VALUE_LOWER_BOUND,
                natives::hash::CLEAR_RELATIONSHIP_VALUE_UPPER_BOUND,
            };
            std::size_t next = 0u;
            for (const auto& c : mock.calls) {
                if (next < expected.size() && c.hash == expected[next]) {
                    if (c.hash == natives::hash::SET_RELATIONSHIP_VALUE) {
                        CHECK(c.arg_count == 2u && static_cast<int32_t>(c.args[0]) == 70);
                    }
                    ++next;
                }
            }
            CHECK(next == expected.size());
            CHECK(count_calls(natives::hash::LOCK_PROTAGONIST_RELATIONSHIP_LEVEL) == 0);
        }
        // First press on Lock prompts confirmation without calling the native; second press locks.
        if (lock_row != nullptr && unlock_row != nullptr) {
            lock_row->on_activate();
            trainer.on_script_tick(0.016);
            CHECK(count_calls(natives::hash::LOCK_PROTAGONIST_RELATIONSHIP_LEVEL) == 0);
            lock_row->on_activate();
            trainer.on_script_tick(0.016);
            CHECK(count_calls(natives::hash::LOCK_PROTAGONIST_RELATIONSHIP_LEVEL) == 1);
            // Unlock runs cleanly on offline host (reports unavailable without crashing).
            unlock_row->on_activate();
            trainer.on_script_tick(0.016);
        }
    }

    // 3c. Vehicle Menu: Pin/Unpin Current Vehicle, Quick-Spawn Top Favorite, Recently Spawned submenu & Spawn Options
    {
        const MenuPage spawner = trainer.build_page("veh_spawner");
        CHECK(spawner.subtitle == "VEHICLE SPAWNER (409)");
        const auto versions = trainer.build_page("veh_versions");
        CHECK(versions.searchable && versions.show_preview_status &&
              versions.rows.size() == std::size(vise_menu::factory::models) + 1u);
        CHECK(std::size(vise_menu::factory::models) >= 327u);
        size_t presets_seen = 0, previews_seen = 0;
        for (const auto& model : versions.rows) {
            if (model.kind != RowKind::Submenu) continue;
            CHECK(model.hover_preview.kind == HoverPreviewKind::Vehicle &&
                  model.hover_preview.hash != 0u && model.hover_preview.variant == 0u);
            const auto list = trainer.build_page(model.target_menu);
            CHECK(list.searchable && list.show_preview_status && list.rows.size() >= 2u);
            CHECK(list.rows[0].kind == RowKind::Action && list.rows[0].right_text == "STOCK" &&
                  list.rows[0].hover_preview.variant == 0u && list.rows[0].on_activate);
            for (size_t i = 1; i < list.rows.size(); ++i) {
                const auto& row = list.rows[i];
                CHECK(row.on_activate && !row.id.empty() && row.hover_preview.variant != 0u);
                ++presets_seen;
                if (row.picture.key) ++previews_seen;
            }
        }
        CHECK(presets_seen == std::size(vise_menu::factory::versions) &&
              presets_seen >= 3879u && previews_seen >= 3254u);
        CHECK(trainer.build_page("veh_versions_nonexistent").rows.empty());
        const auto super_page = trainer.build_page("veh_cat_super");
        CHECK(super_page.rows.size() == 8u);
        const auto* model_row = find_row(super_page, "Progen Emerus");
        CHECK(model_row && model_row->kind == RowKind::Submenu &&
              model_row->target_menu == "veh_versions_emerus" &&
              model_row->bind_target_row_id == "veh_versions_emerus/stock");
        CHECK(model_row && model_row->picture.key == vise_menu::art::vehicle(vise_menu::natives::model_hash64("emerus")).key);
        CHECK(model_row && model_row->picture.key != 0 &&
              model_row->hover_preview.hash == vise_menu::natives::model_hash64("emerus") &&
              model_row->hover_preview.variant == 0u);
        const auto boats_page = trainer.build_page("veh_cat_boats");
        const auto* flamingo_row = find_row(boats_page, "Inflatable Flamingo");
        CHECK(flamingo_row && flamingo_row->kind == RowKind::Submenu &&
              flamingo_row->target_menu == "veh_versions_inflatableflamingo" &&
              flamingo_row->picture.key != 0);
        const auto* jetmax_row = find_row(boats_page, "Jetmax");
        CHECK(jetmax_row && jetmax_row->kind == RowKind::Action &&
              jetmax_row->on_activate && jetmax_row->target_menu.empty());
        const auto helis_page = trainer.build_page("veh_cat_helicopters");
        const auto* annihilator_row = find_row(helis_page, "Annihilator");
        CHECK(annihilator_row && annihilator_row->kind == RowKind::Action &&
              annihilator_row->on_activate && annihilator_row->target_menu.empty());
        const auto mods_preview = trainer.build_page("veh_mods");
        const auto* paint_row = find_row(mods_preview, "Paint: Vice Sunset");
        CHECK(paint_row && paint_row->picture.style == vise_menu::art::Style::Paint);
        const auto* police = find_row(spawner, "Police & Emergency (42)");
        const auto* service = find_row(spawner, "Service & Buses (11)");
        CHECK(police != nullptr && police->target_menu == "veh_cat_emergency");
        CHECK(service != nullptr && service->target_menu == "veh_cat_service");

        const MenuPage emergency_page = trainer.build_page("veh_cat_emergency");
        CHECK(emergency_page.rows.size() == 42u);
        const auto* amb_row = find_row(emergency_page, "Declasse Ambulance");
        CHECK(amb_row != nullptr && amb_row->kind == RowKind::Submenu &&
              amb_row->target_menu == "veh_versions_ambulance");
        CHECK(find_row(emergency_page, "Declasse Ambulance 1") == nullptr);
        CHECK(find_row(emergency_page, "Police Montagne") != nullptr);
        CHECK(find_row(emergency_page, "Police Lowline 6") != nullptr);

        // Standout & Named Variants + Live Preset Catalog pages (#454)
        CHECK(find_row(spawner, "Standout & Named Variants (80)") != nullptr);
        CHECK(find_row(spawner, "Live Preset Catalog (Runtime)") != nullptr);
        const MenuPage standout = trainer.build_page("veh_standout_variants");
        CHECK(standout.searchable && standout.show_preview_status && standout.rows.size() == 81u);
        const auto* wrapped_row = find_row(standout, "Invetero Coquette D10 (Wrapped 1)");
        CHECK(wrapped_row != nullptr && wrapped_row->description.find("coquette4:0x5D4BA9DE") != std::string::npos);
        const auto* stockade_row = find_row(standout, "Gruppe Sechs Stockade");
        CHECK(stockade_row != nullptr && stockade_row->description.find("stockade:0x526BC3A0") != std::string::npos);
        const MenuPage caracara_versions = trainer.build_page("veh_versions_caracara4x4");
        const auto* caracara_v1 = find_row(caracara_versions, "Caracara 4x4 #1");
        CHECK(caracara_v1 != nullptr && caracara_v1->description.find("caracara4x4:0x1AF8E89A") != std::string::npos);
        const auto* caracara_standout = find_row(caracara_versions, "Old Glory Caracara");
        CHECK(caracara_standout != nullptr && caracara_standout->description.find("caracara4x4:0xE3517767") != std::string::npos);
        const MenuPage live_presets = trainer.build_page("veh_live_presets");
        CHECK(live_presets.searchable);
        CHECK(find_row(live_presets, "Apply Preset by 0xHash (Current Vehicle)") != nullptr);
        CHECK(find_row(live_presets, "Scan Current Vehicle Presets") != nullptr);
        CHECK(find_row(live_presets, "Scan Live Vehicle Preset Catalog") != nullptr);
        CHECK(find_row(live_presets, "Unlisted / Standout Presets Only") != nullptr);
        const MenuPage service_page = trainer.build_page("veh_cat_service");
        CHECK(service_page.rows.size() == 11u);
        CHECK(find_row(service_page, "Stanier G2 Taxi 3") != nullptr);
        const auto* variant_preview = find_row(service_page, "Stanier G2 Taxi 3");
        CHECK(variant_preview && variant_preview->picture.key == 0xD8C0E56EC5D2FD4CULL &&
              variant_preview->picture.badge == nullptr);
        CHECK(variant_preview && variant_preview->description.find("stanierg2:0x6A501E37") != std::string::npos);
        const MenuPage military_page = trainer.build_page("veh_cat_military");
        CHECK(military_page.rows.size() == 10u);
        const auto* mil_patriot = find_row(military_page, "Military Patriot 4");
        CHECK(mil_patriot != nullptr && mil_patriot->picture.key && mil_patriot->picture.badge != nullptr);
        const MenuPage search_page = trainer.build_page("veh_search");
        CHECK(search_page.searchable);
        CHECK(find_row(search_page, "Filter Vehicles (/ or Ctrl+F)") != nullptr);
        const auto* search_emerus = find_row(search_page, "Progen Emerus");
        CHECK(search_emerus && search_emerus->kind == RowKind::Submenu &&
              search_emerus->target_menu == "veh_versions_emerus");
        const auto* search_jetmax = find_row(search_page, "Jetmax");
        CHECK(search_jetmax && search_jetmax->kind == RowKind::Action && search_jetmax->on_activate);
        CHECK(find_row(search_page, "Police Montagne") != nullptr);
        for (const auto* name : {"Pegassi Tempesta (Black)", "Gruppe Sechs Stockade",
                                 "Del Perro Scorcher (Version 2)", "Invetero Coquette D10 (Wrapped 2)"}) {
            const auto* row = find_row(search_page, name);
            CHECK(row && row->picture.key && row->picture.badge && row->on_activate &&
                  row->description.find(":0x") != std::string::npos);
        }
        const auto variants = trainer.build_page("weap_cat_variants");
        CHECK(!variants.bindable && variants.searchable && variants.rows.size() == 131u);
        for (const auto& row : variants.rows) {
            if (row.kind == RowKind::SearchTrigger) continue;
            CHECK(row.picture.key && row.picture.badge && !row.on_activate);
        }
        const auto unused = trainer.build_page("weap_cat_unused");
        CHECK(!unused.bindable && unused.rows.size() == 14u);
        for (const auto& row : unused.rows) CHECK(!row.picture.key && !row.on_activate);

        trainer.record_recent_vehicle_spawn(kVehicleCatalog[0].model, kVehicleCatalog[0].display);
        trainer.record_recent_vehicle_spawn(kVehicleCatalog[1].model, kVehicleCatalog[1].display);
        CHECK(trainer.recent_vehicle_spawns().size() == 2u);
        CHECK(trainer.recent_vehicle_spawns()[0].model == kVehicleCatalog[1].model);

        MenuPage recent_page = trainer.build_page("veh_recent");
        CHECK(find_row(recent_page, kVehicleCatalog[1].display) != nullptr);
        CHECK(find_row(recent_page, kVehicleCatalog[0].display) != nullptr);
        CHECK(find_row(recent_page, "Clear Recent Spawn History") != nullptr);

        MenuPage veh_page = trainer.build_page("vehicle");
        const MenuRow* pin_row = find_row(veh_page, "Pin / Unpin Current Vehicle to Favorites");
        const MenuRow* quick_fav_row = find_row(veh_page, "Quick-Spawn Top Favorite");
        CHECK(pin_row != nullptr && pin_row->on_activate);
        CHECK(quick_fav_row != nullptr && quick_fav_row->on_activate);

        // Ensure kVehicleCatalog[0] is not already pinned from a prior local run.
        if (quick_fav_row && quick_fav_row->right_text == kVehicleCatalog[0].display) {
            pin_row->on_activate();
            trainer.on_script_tick(0.016);
        }

        // Pin current vehicle (mock.veh_model == kVehicleCatalog[0])
        pin_row->on_activate();
        trainer.on_script_tick(0.016);

        MenuPage veh_page2 = trainer.build_page("vehicle");
        const MenuRow* quick_fav_row2 = find_row(veh_page2, "Quick-Spawn Top Favorite");
        CHECK(quick_fav_row2 != nullptr && quick_fav_row2->right_text == kVehicleCatalog[0].display);

        // Clean up pin so repeated runs remain idempotent.
        pin_row->on_activate();
        trainer.on_script_tick(0.016);

        // Spawn Options toggles
        MenuPage opts_page = trainer.build_page("veh_spawn_opts");
        CHECK(find_row(opts_page, "Auto-Warp Into Spawned Vehicle") != nullptr);
        const MenuRow* upgraded_row = find_row(opts_page, "Spawn Upgraded / Pit-Stopped");
        CHECK(upgraded_row != nullptr && upgraded_row->on_toggle);
        CHECK(find_row(opts_page, "Delete Previous Spawned Vehicle") != nullptr);
        const MenuRow* trackers_row = find_row(opts_page, "Remove Trackers on Spawn");
        CHECK(trackers_row != nullptr && trackers_row->kind == RowKind::Toggle &&
              trackers_row->bool_val == false && trackers_row->on_toggle != nullptr);
        trackers_row->on_toggle(true);
        upgraded_row->on_toggle(true);
        MenuPage opts_page2 = trainer.build_page("veh_spawn_opts");
        const MenuRow* upgraded_row2 = find_row(opts_page2, "Spawn Upgraded / Pit-Stopped");
        CHECK(upgraded_row2 != nullptr && upgraded_row2->bool_val == true);
        const MenuRow* trackers_row2 = find_row(opts_page2, "Remove Trackers on Spawn");
        CHECK(trackers_row2 != nullptr && trackers_row2->bool_val == true);
        trackers_row2->on_toggle(false);
        MenuPage opts_page3 = trainer.build_page("veh_spawn_opts");
        const MenuRow* trackers_row3 = find_row(opts_page3, "Remove Trackers on Spawn");
        CHECK(trackers_row3 != nullptr && trackers_row3->bool_val == false);
    }

    // 3d. Slow-Motion Presets (1.0x, 0.5x, 0.25x, 0.1x) + Shutdown Restore cleanup
    {
        MenuPage world_page = trainer.build_page("world");
        const MenuRow* slowmo_row = find_row(world_page, "Slow-Motion Preset");
        CHECK(slowmo_row != nullptr && slowmo_row->kind == RowKind::Choice && slowmo_row->choices.size() == 4u);
        CHECK(slowmo_row->on_choice != nullptr);

        slowmo_row->on_choice(2); // 0.25x
        trainer.on_script_tick(0.016);
        CHECK(approx_eq(mock.last_time_scale, 0.25f));

        slowmo_row->on_choice(3); // 0.1x
        trainer.on_script_tick(0.016);
        CHECK(approx_eq(mock.last_time_scale, 0.1f));

        // Shutdown restores Freecam, Time Scale (1.0f), Clock Pause (false), and Game HUD (true).
        mock.calls.clear();
        trainer.shutdown_restore();
        CHECK(mock.active_cam == -1);
        CHECK(has_call(natives::hash::RENDER_SCRIPT_CAMS));
        CHECK(has_call(natives::hash::DESTROY_CAM));
        CHECK(approx_eq(mock.last_time_scale, 1.0f));
        CHECK(!mock.clock_paused);
        CHECK(mock.hud_enabled);
    }

    trainer.detach_host();
}

void test_wave5_kits_atmosphere_compass_and_opacity() {
    using namespace vise_menu;

    // 1. 8-point Compass Cardinal helper (boundaries, negative angles, wraparound, non-finite)
    {
        CHECK(std::string(cardinal_from_heading_deg(0.0f)) == "N");
        CHECK(std::string(cardinal_from_heading_deg(22.4f)) == "N");
        CHECK(std::string(cardinal_from_heading_deg(22.5f)) == "NE");
        CHECK(std::string(cardinal_from_heading_deg(45.0f)) == "NE");
        CHECK(std::string(cardinal_from_heading_deg(90.0f)) == "E");
        CHECK(std::string(cardinal_from_heading_deg(135.0f)) == "SE");
        CHECK(std::string(cardinal_from_heading_deg(180.0f)) == "S");
        CHECK(std::string(cardinal_from_heading_deg(225.0f)) == "SW");
        CHECK(std::string(cardinal_from_heading_deg(270.0f)) == "W");
        CHECK(std::string(cardinal_from_heading_deg(315.0f)) == "NW");
        CHECK(std::string(cardinal_from_heading_deg(337.4f)) == "NW");
        CHECK(std::string(cardinal_from_heading_deg(337.5f)) == "N");
        CHECK(std::string(cardinal_from_heading_deg(360.0f)) == "N");
        CHECK(std::string(cardinal_from_heading_deg(405.0f)) == "NE");
        CHECK(std::string(cardinal_from_heading_deg(-45.0f)) == "NW");
        CHECK(std::string(cardinal_from_heading_deg(-90.0f)) == "W");
        CHECK(std::string(cardinal_from_heading_deg(-180.0f)) == "S");
        CHECK(std::string(cardinal_from_heading_deg(std::numeric_limits<float>::quiet_NaN())) == "N");
        CHECK(std::string(cardinal_from_heading_deg(std::numeric_limits<float>::infinity())) == "N");
        CHECK(std::string(cardinal_from_heading_deg(-std::numeric_limits<float>::infinity())) == "N");
    }

    // 2. Menu Opacity clamping, preset mapping & JSON persistence
    {
        const MenuSettings defaults{};
        CHECK(approx_eq(defaults.menu_opacity, 0.95f));
        CHECK(menu_opacity_to_preset_index(defaults.menu_opacity) == 2);

        CHECK(approx_eq(sanitize_menu_opacity(0.10f), 0.80f));
        CHECK(approx_eq(sanitize_menu_opacity(0.80f), 0.80f));
        CHECK(approx_eq(sanitize_menu_opacity(0.90f), 0.90f));
        CHECK(approx_eq(sanitize_menu_opacity(0.95f), 0.95f));
        CHECK(approx_eq(sanitize_menu_opacity(1.00f), 1.00f));
        CHECK(approx_eq(sanitize_menu_opacity(2.50f), 1.00f));
        CHECK(approx_eq(sanitize_menu_opacity(std::numeric_limits<float>::quiet_NaN()), 0.95f));
        CHECK(approx_eq(sanitize_menu_opacity(std::numeric_limits<float>::infinity()), 0.95f));

        CHECK(menu_opacity_to_preset_index(0.80f) == 0);
        CHECK(menu_opacity_to_preset_index(0.90f) == 1);
        CHECK(menu_opacity_to_preset_index(0.95f) == 2);
        CHECK(menu_opacity_to_preset_index(1.00f) == 3);

        // JSON serialization & parsing roundtrip
        const std::filesystem::path tmp_path =
            std::filesystem::temp_directory_path() / "vise_menu_wave5_opacity_test.json";
        std::error_code ec;
        std::filesystem::remove(tmp_path, ec);

        MenuSettingsStore store(tmp_path);
        MenuProfileData prof{};
        prof.ui.menu_opacity = 0.80f;
        prof.ui.show_telemetry_hud = true;
        store.set_data(prof);
        CHECK(store.save());

        MenuSettingsStore loaded(tmp_path);
        CHECK(loaded.load());
        CHECK(approx_eq(loaded.data().ui.menu_opacity, 0.80f));
        CHECK(loaded.data().ui.show_telemetry_hud == true);

        // Out-of-range opacity in JSON is clamped safely
        MenuProfileData clamped_prof{};
        CHECK(MenuSettingsStore::parse_json(R"({"version":1,"ui":{"menu_opacity":0.25}})", clamped_prof));
        CHECK(approx_eq(clamped_prof.ui.menu_opacity, 0.80f));
        CHECK(MenuSettingsStore::parse_json(R"({"version":1,"ui":{"menu_opacity":5.0}})", clamped_prof));
        CHECK(approx_eq(clamped_prof.ui.menu_opacity, 1.00f));
        // Legacy JSON without menu_opacity falls back to default 0.95f
        CHECK(MenuSettingsStore::parse_json(R"({"version":1,"ui":{"theme":1}})", clamped_prof));
        CHECK(approx_eq(clamped_prof.ui.menu_opacity, 0.95f));

        std::filesystem::remove(tmp_path, ec);
    }

    // 3. Headless render with Telemetry HUD Compass + Menu Opacity presets
    {
        MenuUi ui;
        ui.set_page_builder([](const std::string&) {
            MenuPage p{};
            p.id = "main";
            p.subtitle = "MAIN MENU";
            MenuRow r{};
            r.kind = RowKind::Action;
            r.label = "Wave 5 Item";
            r.description = "Opacity & compass render check.";
            p.rows.push_back(std::move(r));
            return p;
        });

        IMGUI_CHECKVERSION();
        ImGuiContext* ctx = ImGui::CreateContext();
        ImGui::SetCurrentContext(ctx);
        ImGuiIO& io = ImGui::GetIO();
        io.IniFilename = nullptr;
        io.DisplaySize = ImVec2(1920.0f, 1080.0f);
        io.DeltaTime = 1.0f / 60.0f;
        unsigned char* pixels = nullptr;
        int w = 0, h = 0;
        io.Fonts->GetTexDataAsRGBA32(&pixels, &w, &h);
        ImFont* font = io.Fonts->Fonts[0];

        HudState hud{};
        hud.show_speedometer = true;
        hud.in_vehicle = true;
        hud.speed_kmh = 128.0f;
        hud.heading_deg = 225.0f; // SW 225
        hud.player_x = 120.5f;
        hud.player_y = -340.2f;
        hud.player_z = 14.8f;
        hud.zone_name = "Vice City";
        hud.protagonist_name = "Lucia";

        for (float op : kMenuOpacityPresets) {
            MenuSettings s = ui.settings();
            s.menu_opacity = op;
            s.show_telemetry_hud = true;
            ui.set_settings(s);
            ui.set_open(true);
            CHECK(approx_eq(ui.settings().menu_opacity, op));

            ImGui::NewFrame();
            ImDrawList* dl = ImGui::GetBackgroundDrawList();
            const int before_vtx = dl->VtxBuffer.Size;
            const int before_idx = dl->IdxBuffer.Size;
            ui.render(dl, 1920.0f, 1080.0f, font, font, font, hud, 0.016f);
            CHECK(dl->VtxBuffer.Size > before_vtx);
            CHECK(dl->IdxBuffer.Size > before_idx);
            ImGui::EndFrame();
        }

        ImGui::DestroyContext(ctx);
    }

    // 4. Trainer integration: Settings -> Menu Opacity, Weapon Kits, Refill All Ammo, Atmosphere Presets, HUD Heading
    struct Wave5Call {
        uint64_t hash = 0u;
        uint32_t argc = 0u;
        std::array<uint64_t, 8> args{};
    };
    struct Wave5Mock {
        vise::NativeHandle ped{0x11112222ULL, 0x33334444ULL};
        uint32_t current_weapon = 0x5875B5DCu; // Klose K17
        int32_t reserve = 0;
        bool reject_reserve = false;
        bool reject_clip = false;
        bool clamp_clip = false;
        std::unordered_map<uint64_t, int32_t> loaded;
        bool use_defaults = false;
        std::vector<uint64_t> magazines;
        float heading_rad = 1.5707963f;        // 90 deg -> E
        std::vector<Wave5Call> calls;
        std::vector<std::string> toasts;

        static void log_fn(void*, vise_log_level_t, vise_str_view_t) {}
        static vise_status_t query_cap_fn(void*, vise_str_view_t, int32_t* out) {
            if (out) *out = 1;
            return VISE_OK;
        }
        static vise_status_t invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
            auto* st = static_cast<Wave5Mock*>(ctx);
            Wave5Call rec{};
            rec.hash = hash;
            rec.argc = nc->arg_count;
            for (uint32_t i = 0u; i < nc->arg_count && i < rec.args.size(); ++i) {
                rec.args[i] = nc->args[i];
            }
            st->calls.push_back(rec);

            nc->return_count = 0u;
            auto ret_u64 = [&](uint64_t v) { nc->returns[0] = v; nc->return_count = 1u; };
            auto ret_f32 = [&](float v) {
                uint32_t bits = 0u;
                std::memcpy(&bits, &v, sizeof(bits));
                ret_u64(static_cast<uint64_t>(bits));
            };

            if (hash == natives::hash::PLAYER_PED_ID) {
                nc->returns[0] = st->ped.lo;
                nc->returns[1] = st->ped.hi;
                nc->return_count = 2u;
            } else if (hash == natives::hash::DOES_ENTITY_EXIST) {
                ret_u64(1u);
            } else if (hash == natives::hash::GET_VEHICLE_PED_IS_USING) {
                nc->returns[0] = 0u;
                nc->returns[1] = 0u;
                nc->return_count = 2u;
            } else if (hash == natives::hash::GET_ENTITY_HEADING) {
                ret_f32(st->heading_rad);
            } else if (hash == natives::hash::IS_WEAPON_VALID) {
                ret_u64(1u);
            } else if (hash == natives::hash::HAS_PED_GOT_WEAPON) {
                const uint32_t wkey = (nc->arg_count >= 3u) ? static_cast<uint32_t>(nc->args[2]) : 0u;
                const bool owned = (wkey == 0x5875B5DCu || wkey == 0x9B877501u || wkey == 0x2E40179Cu ||
                                    wkey == 0x4969611Cu || wkey == 0x298D4E30u || wkey == 0xCF339C0Du ||
                                    wkey == 0x58A6DAA2u || wkey == 0xC24E18BFu || wkey == 0xD1882243u ||
                                    wkey == 0x1FEF3CBDu || wkey == 0x7115D13Au || wkey == 0x25EAE03Cu ||
                                    wkey == 0x9FCAD864u || wkey == 0x78F78BADu || wkey == 0x2F824957u ||
                                    wkey == 0x82ACE2D4u);
                ret_u64(owned ? 1u : 0u);
            } else if (hash == natives::hash::GET_CURRENT_PED_WEAPON) {
                if (nc->arg_count >= 3u && nc->args[2] != 0u) {
                    *reinterpret_cast<uint32_t*>(static_cast<uintptr_t>(nc->args[2])) = st->current_weapon;
                }
                ret_u64(1u);
            } else if (hash == natives::hash::GET_CURRENT_AMMO_TYPE_FROM_GUID) {
                CHECK(nc->arg_count == 3 && nc->args[0] == st->ped.lo && nc->args[1] == st->ped.hi);
                const auto* guid = reinterpret_cast<const vise::NativeHandle*>(nc->args[2]);
                CHECK(guid && guid->hi == 42);
                ret_u64(st->use_defaults || guid->lo == 0x4969611Cu ? 0u : 123u);
            } else if (hash == natives::hash::GET_PED_AMMO_TYPE_FROM_WEAPON) {
                ret_u64(st->use_defaults || nc->args[2] == 0x4969611Cu ? 0u : 789u);
            } else if (hash == natives::hash::GET_DEFAULT_AMMO_TYPE_FOR_WEAPON) {
                ret_u64(nc->args[0] == 0x4969611Cu ? 0u : 456u);
            } else if (hash == natives::hash::GET_MAX_AMMO_BY_TYPE || hash == natives::hash::GET_MAX_AMMO) {
                CHECK(nc->arg_count == 4 && nc->args[2] != 0);
                if (hash == natives::hash::GET_MAX_AMMO_BY_TYPE) {
                    CHECK(nc->args[3] == (st->use_defaults ? 456u : 123u));
                    if (st->use_defaults) return VISE_OK;
                } else {
                    CHECK(nc->args[3] == st->current_weapon);
                }
                *reinterpret_cast<int32_t*>(nc->args[2]) = 180;
                ret_u64(1u);
            } else if (hash == natives::hash::GET_PED_AMMO_BY_TYPE) {
                ret_u64(st->reserve);
            } else if (hash == natives::hash::SET_PED_AMMO_BY_TYPE) {
                CHECK(nc->arg_count == 5 && nc->args[2] == (st->use_defaults ? 456u : 123u));
                CHECK(nc->args[3] == 180 && nc->args[4] == 0xE5191663u);
                if (!st->reject_reserve) st->reserve = static_cast<int32_t>(nc->args[3]);
            } else if (hash == natives::hash::INVENTORY_GET_INVENTORY_ID_FROM_PED) {
                ret_u64(17);
            } else if (hash == natives::hash::GET_CURRENT_PED_WEAPON_GUID) {
                CHECK(nc->arg_count == 3 && nc->args[2] % 16 == 0);
                *reinterpret_cast<vise::NativeHandle*>(nc->args[2]) = {st->current_weapon, 42};
                ret_u64(1);
            } else if (hash == natives::hash::INVENTORY_GUID_FROM_ITEM) {
                CHECK(nc->arg_count == 5 && nc->args[0] == 17 && nc->args[1] == 0);
                CHECK(nc->args[2] != 0 && nc->args[3] == 0xA1212100u && nc->args[4] != 0);
                *reinterpret_cast<vise::NativeHandle*>(nc->args[4]) = {nc->args[2], 42};
                ret_u64(1);
            } else if (hash == natives::hash::GET_MAX_AMMO_IN_CLIP_BY_GUID) {
                CHECK(nc->arg_count == 2 && nc->args[0] == 17);
                ret_u64(st->use_defaults ? 0 : 19);
            } else if (hash == natives::hash::GET_MAX_AMMO_IN_CLIP) {
                ret_u64(12);
            } else if (hash == natives::hash::GET_AMMO_IN_CLIP_BY_INVENTORY_UID) {
                CHECK(nc->arg_count == 4 && nc->args[0] == st->ped.lo && nc->args[1] == st->ped.hi);
                const auto* guid = reinterpret_cast<const vise::NativeHandle*>(nc->args[3]);
                CHECK(guid && guid->hi == 42 && nc->args[2] != 0);
                *reinterpret_cast<int32_t*>(nc->args[2]) = st->loaded[guid->lo];
                ret_u64(1);
            } else if (hash == natives::hash::SET_AMMO_IN_CLIP) {
                CHECK(nc->arg_count == 4 && nc->args[3] == (st->use_defaults ? 12u : 19u));
                const auto* guid = reinterpret_cast<const vise::NativeHandle*>(nc->args[2]);
                CHECK(guid && guid->hi == 42 && guid->lo != 0);
                st->magazines.push_back(guid->lo);
                if (!st->reject_clip && !st->clamp_clip) st->loaded[guid->lo] = static_cast<int32_t>(nc->args[3]);
                ret_u64(!st->reject_clip);
            } else if (hash == natives::hash::GET_CURR_WEATHER_STATE) {
                if (nc->arg_count >= 3u) {
                    if (nc->args[0] != 0u) *reinterpret_cast<uint32_t*>(static_cast<uintptr_t>(nc->args[0])) = natives::joaat32("sunny");
                    if (nc->args[1] != 0u) *reinterpret_cast<uint32_t*>(static_cast<uintptr_t>(nc->args[1])) = natives::joaat32("sunny");
                    if (nc->args[2] != 0u) *reinterpret_cast<float*>(static_cast<uintptr_t>(nc->args[2])) = 0.0f;
                }
            }
            return VISE_OK;
        }
    };

    Wave5Mock mock{};

    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = &Wave5Mock::log_fn;
    host.query_capability = &Wave5Mock::query_cap_fn;
    host.invoke_native = &Wave5Mock::invoke_fn;

    Trainer trainer;
    trainer.set_toast_sink([&](std::string msg) { mock.toasts.push_back(std::move(msg)); });
    trainer.attach_host(&host);

    auto find_row = [](const MenuPage& p, const std::string& label) -> const MenuRow* {
        for (const auto& r : p.rows) {
            if (r.label == label) return &r;
        }
        return nullptr;
    };
    auto find_last_call = [&](uint64_t h) -> const Wave5Call* {
        for (auto it = mock.calls.rbegin(); it != mock.calls.rend(); ++it) {
            if (it->hash == h) return &(*it);
        }
        return nullptr;
    };
    auto count_calls = [&](uint64_t h) -> int {
        int n = 0;
        for (const auto& c : mock.calls) {
            if (c.hash == h) ++n;
        }
        return n;
    };

    // 4a. HUD heading_deg populated from GET_ENTITY_HEADING radians when telemetry HUD is active
    {
        MenuSettings hud_on = trainer.menu_settings();
        hud_on.show_telemetry_hud = true;
        trainer.set_menu_settings(hud_on);
        trainer.on_script_tick(0.016);
        const HudState snap = trainer.hud_snapshot();
        CHECK(approx_eq(snap.heading_deg, 90.0f, 0.5f));
        CHECK(std::string(cardinal_from_heading_deg(snap.heading_deg)) == "E");
        hud_on.show_telemetry_hud = false;
        trainer.set_menu_settings(hud_on);
    }

    // 4b. Settings -> Appearance -> Menu Opacity choice row
    {
        MenuPage settings_page = trainer.build_page("settings");
        const MenuRow* op_row = find_row(settings_page, "Menu Opacity");
        CHECK(op_row != nullptr && op_row->kind == RowKind::Choice);
        CHECK(op_row->choices.size() == 4u);
        CHECK(op_row->choice_index == 2); // 95% default
        CHECK(op_row->on_choice != nullptr);
        op_row->on_choice(0); // 80%
        CHECK(approx_eq(trainer.menu_settings().menu_opacity, 0.80f));
        op_row->on_choice(3); // 100%
        CHECK(approx_eq(trainer.menu_settings().menu_opacity, 1.00f));
    }

    // 4c. Weapon Kits (4 curated kits + Refill All Ammo)
    {
        MenuPage weap_page = trainer.build_page("weapon");
        const MenuRow* k_starter  = find_row(weap_page, "Vice Starter Kit");
        const MenuRow* k_tactical = find_row(weap_page, "Tactical Assault Kit");
        const MenuRow* k_heavy    = find_row(weap_page, "Heavy Chaos Kit");
        const MenuRow* k_stealth  = find_row(weap_page, "Stealth Kit");
        const MenuRow* refill_all = find_row(weap_page, "Refill All Ammo");
        CHECK(k_starter != nullptr && k_starter->on_activate != nullptr);
        CHECK(k_tactical != nullptr && k_tactical->on_activate != nullptr);
        CHECK(k_heavy != nullptr && k_heavy->on_activate != nullptr);
        CHECK(k_stealth != nullptr && k_stealth->on_activate != nullptr);
        CHECK(refill_all != nullptr && refill_all->on_activate != nullptr);

        // Every curated kit has 4 non-zero verified weapon keys
        for (const auto& kit : kCuratedWeaponKits) {
            for (const auto& item : kit.items) {
                CHECK(item.key != 0u);
                CHECK(item.ammo >= 1u);
            }
        }

        // Activate Vice Starter Kit
        mock.calls.clear();
        mock.toasts.clear();
        k_starter->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(count_calls(natives::hash::IS_WEAPON_VALID) == 4);
        CHECK(count_calls(natives::hash::HAS_PED_GOT_WEAPON) == 4);
        CHECK(count_calls(natives::hash::SET_CURRENT_PED_WEAPON) == 4);
        CHECK(count_calls(natives::hash::SET_PED_AMMO_BY_TYPE) == 1);
        CHECK(count_calls(natives::hash::SET_AMMO_IN_CLIP) == 3);
        CHECK(!mock.toasts.empty());

        // Activate Heavy Chaos Kit
        mock.calls.clear();
        mock.toasts.clear();
        k_heavy->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(count_calls(natives::hash::IS_WEAPON_VALID) == 4);
        CHECK(count_calls(natives::hash::SET_CURRENT_PED_WEAPON) == 4);
        CHECK(!mock.toasts.empty());

        // Activate Refill All Ammo
        mock.calls.clear();
        mock.toasts.clear();
        mock.reserve = 0;
        mock.magazines.clear();
        mock.loaded.clear();
        refill_all->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(find_last_call(natives::hash::GET_CURRENT_PED_WEAPON) != nullptr);
        CHECK(count_calls(natives::hash::SET_CURRENT_PED_WEAPON) == 0);
        CHECK(count_calls(natives::hash::INVENTORY_GUID_FROM_ITEM) == 14);
        CHECK(count_calls(natives::hash::GET_CURRENT_PED_WEAPON_GUID) == 1);
        CHECK(count_calls(natives::hash::SET_PED_AMMO_BY_TYPE) == 1);
        CHECK(mock.reserve == 180);
        CHECK(mock.magazines.size() == 15);
        CHECK(std::count(mock.magazines.begin(), mock.magazines.end(), mock.current_weapon) == 1);
        CHECK(std::count(mock.magazines.begin(), mock.magazines.end(), 0x9B877501u) == 1);
        CHECK(!mock.toasts.empty());

        const auto* refill = find_row(weap_page, "Refill Current Ammo");
        CHECK(refill && refill->on_activate);
        mock.reserve = 0;
        mock.loaded.clear();
        mock.use_defaults = true;
        mock.calls.clear();
        refill->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(count_calls(natives::hash::GET_MAX_AMMO) == 1);
        CHECK(count_calls(natives::hash::GET_MAX_AMMO_IN_CLIP) == 1);
        CHECK(mock.reserve == 180 && mock.magazines.back() == mock.current_weapon);
        CHECK(mock.toasts.back() == "Current weapon ammo refilled");
        mock.reserve = 0;
        mock.reject_reserve = true;
        mock.loaded.clear();
        mock.calls.clear();
        mock.toasts.clear();
        refill->on_activate();
        for (int frame = 0; frame < 3; ++frame) trainer.on_script_tick(0.016);
        CHECK(count_calls(natives::hash::SET_PED_AMMO_BY_TYPE) == 1);
        CHECK(count_calls(natives::hash::SET_AMMO_IN_CLIP) == 0);
        CHECK(mock.toasts.empty());
        mock.reserve = 180; // Inventory completion arrives after several frames.
        trainer.on_script_tick(0.016);
        CHECK(mock.loaded[mock.current_weapon] == 12);
        CHECK(mock.toasts.back() == "Current weapon ammo refilled");

        for (int failure = 0; failure < 3; ++failure) {
            mock.calls.clear();
            mock.toasts.clear();
            mock.loaded.clear();
            mock.reserve = failure == 0 ? 0 : 180;
            mock.reject_clip = failure == 1;
            mock.clamp_clip = failure == 2; // SET returns true but readback is still zero.
            refill->on_activate();
            for (int frame = 0; frame < 31; ++frame) trainer.on_script_tick(0.016);
            CHECK(count_calls(natives::hash::SET_PED_AMMO_BY_TYPE) == (failure == 0 ? 1 : 0));
            CHECK(mock.toasts.size() == 1 && mock.toasts.back() == "Weapon refill not confirmed");
        }
    }

    // 4d. World -> Atmosphere Presets (4 presets + Reset to Live Weather & Clock)
    {
        MenuPage world_page = trainer.build_page("world");
        const MenuRow* p_sunset    = find_row(world_page, "Vice Sunset");
        const MenuRow* p_storm     = find_row(world_page, "Neon Midnight Storm");
        const MenuRow* p_sunrise   = find_row(world_page, "Golden Sunrise");
        const MenuRow* p_hurricane = find_row(world_page, "Tropical Hurricane");
        const MenuRow* p_reset     = find_row(world_page, "Reset to Live Weather & Clock");
        CHECK(p_sunset != nullptr && p_sunset->on_activate != nullptr);
        CHECK(p_storm != nullptr && p_storm->on_activate != nullptr);
        CHECK(p_sunrise != nullptr && p_sunrise->on_activate != nullptr);
        CHECK(p_hurricane != nullptr && p_hurricane->on_activate != nullptr);
        CHECK(p_reset != nullptr && p_reset->on_activate != nullptr);

        // Vice Sunset: 18:30 + Clear + Beaufort 1
        mock.calls.clear();
        p_sunset->on_activate();
        trainer.on_script_tick(0.016);
        {
            const auto* c_clk = find_last_call(natives::hash::SET_CLOCK_TIME);
            const auto* c_wth = find_last_call(natives::hash::SET_CURR_WEATHER_STATE);
            const auto* c_bft = find_last_call(natives::hash::OVERRIDE_OCEAN_BEAUFORT_SCALE);
            CHECK(c_clk != nullptr && static_cast<int32_t>(c_clk->args[0]) == 18 && static_cast<int32_t>(c_clk->args[1]) == 30);
            CHECK(c_wth != nullptr && static_cast<uint32_t>(c_wth->args[0]) == natives::joaat32("clear"));
            CHECK(c_bft != nullptr && static_cast<int32_t>(c_bft->args[0]) == 1 && c_bft->args[1] == 1u);
        }

        // Neon Midnight Storm: 01:00 + Thunder + Beaufort 7
        mock.calls.clear();
        p_storm->on_activate();
        trainer.on_script_tick(0.016);
        {
            const auto* c_clk = find_last_call(natives::hash::SET_CLOCK_TIME);
            const auto* c_wth = find_last_call(natives::hash::SET_CURR_WEATHER_STATE);
            const auto* c_bft = find_last_call(natives::hash::OVERRIDE_OCEAN_BEAUFORT_SCALE);
            CHECK(c_clk != nullptr && static_cast<int32_t>(c_clk->args[0]) == 1 && static_cast<int32_t>(c_clk->args[1]) == 0);
            CHECK(c_wth != nullptr && static_cast<uint32_t>(c_wth->args[0]) == natives::joaat32("thunder"));
            CHECK(c_bft != nullptr && static_cast<int32_t>(c_bft->args[0]) == 7 && c_bft->args[1] == 1u);
        }

        // Golden Sunrise: 06:30 + Sunny + Beaufort 2
        mock.calls.clear();
        p_sunrise->on_activate();
        trainer.on_script_tick(0.016);
        {
            const auto* c_clk = find_last_call(natives::hash::SET_CLOCK_TIME);
            const auto* c_wth = find_last_call(natives::hash::SET_CURR_WEATHER_STATE);
            const auto* c_bft = find_last_call(natives::hash::OVERRIDE_OCEAN_BEAUFORT_SCALE);
            CHECK(c_clk != nullptr && static_cast<int32_t>(c_clk->args[0]) == 6 && static_cast<int32_t>(c_clk->args[1]) == 30);
            CHECK(c_wth != nullptr && static_cast<uint32_t>(c_wth->args[0]) == natives::joaat32("sunny"));
            CHECK(c_bft != nullptr && static_cast<int32_t>(c_bft->args[0]) == 2 && c_bft->args[1] == 1u);
        }

        // Tropical Hurricane: 15:00 + Hurricane + Beaufort 11
        mock.calls.clear();
        p_hurricane->on_activate();
        trainer.on_script_tick(0.016);
        {
            const auto* c_clk = find_last_call(natives::hash::SET_CLOCK_TIME);
            const auto* c_wth = find_last_call(natives::hash::SET_CURR_WEATHER_STATE);
            const auto* c_bft = find_last_call(natives::hash::OVERRIDE_OCEAN_BEAUFORT_SCALE);
            CHECK(c_clk != nullptr && static_cast<int32_t>(c_clk->args[0]) == 15 && static_cast<int32_t>(c_clk->args[1]) == 0);
            CHECK(c_wth != nullptr && static_cast<uint32_t>(c_wth->args[0]) == natives::joaat32("hurricane"));
            CHECK(c_bft != nullptr && static_cast<int32_t>(c_bft->args[0]) == 11 && c_bft->args[1] == 1u);
        }

        // Reset to Live Weather & Clock
        mock.calls.clear();
        p_reset->on_activate();
        trainer.on_script_tick(0.016);
        {
            const auto* c_wth = find_last_call(natives::hash::SET_CURR_WEATHER_STATE);
            const auto* c_wet = find_last_call(natives::hash::CLEAR_WETNESS_OVERRIDE);
            const auto* c_wnd = find_last_call(natives::hash::SET_WIND_SPEED);
            const auto* c_pau = find_last_call(natives::hash::PAUSE_CLOCK);
            const auto* c_bft = find_last_call(natives::hash::OVERRIDE_OCEAN_BEAUFORT_SCALE);
            CHECK(c_wth != nullptr && static_cast<uint32_t>(c_wth->args[0]) == natives::joaat32("sunny"));
            CHECK(c_wet != nullptr);
            CHECK(c_wnd != nullptr);
            CHECK(c_pau != nullptr && c_pau->args[0] == 0u);
            CHECK(c_bft != nullptr && static_cast<int32_t>(c_bft->args[0]) == -1 && c_bft->args[1] == 0u);
        }
    }

    trainer.detach_host();
}

void test_wave6_bookmarks_fun_and_input_suppression() {
    using namespace vise_menu;

    // 1. Issue #10 input suppression predicate & XInput suppression mask
    {
        // Nothing suppressed when menu is closed (regardless of filter_active).
        const uint32_t sample_vks[] = {
            0x26u, 0x28u, 0x25u, 0x27u, // Arrows
            0x0Du, 0x08u, 0x20u, 0x1Bu, // Enter, Backspace, Space, Escape
            0x60u, 0x62u, 0x64u, 0x65u, 0x66u, 0x68u, // Numpad nav
            0xBFu, // '/'
            'W', 'A', 'S', 'D', 'E', '0', '9', 0x73u, // WASD, E, digits, F4
        };
        for (uint32_t vk : sample_vks) {
            CHECK(!should_suppress_game_vk(vk, false, false));
            CHECK(!should_suppress_game_vk(vk, false, true));
        }

        // Menu open, filter inactive: nav keys suppressed, WASD & typing NOT suppressed.
        const uint32_t nav_vks[] = {
            0x26u, 0x28u, 0x25u, 0x27u,
            0x0Du, 0x08u,
            0x21u, 0x22u, 0x23u, 0x24u,
            0x60u, 0x62u, 0x64u, 0x65u, 0x66u, 0x68u,
            0xBFu,
        };
        for (uint32_t vk : nav_vks) {
            CHECK(should_suppress_game_vk(vk, true, false));
            CHECK(should_suppress_game_vk(vk, true, true));
        }

        const uint32_t gameplay_vks[] = {'W', 'A', 'S', 'D', 'E', 'F', '0', '5', 0x20u, 0x1Bu, 0x2Eu, 0x73u};
        for (uint32_t vk : gameplay_vks) {
            CHECK(!should_suppress_game_vk(vk, true, false));
        }

        // Menu open, filter active: typing keys suppressed; F4 remains unsuppressed.
        const uint32_t filter_typing_vks[] = {'W', 'A', 'S', 'D', 'E', 'Z', '0', '9', 0x20u, 0x1Bu, 0x2Eu, 0x6Au, 0xBAu};
        for (uint32_t vk : filter_typing_vks) {
            CHECK(should_suppress_game_vk(vk, true, true));
        }
        CHECK(!should_suppress_game_vk(0x2Du, true, true)); // Insert toggle key
        CHECK(!should_suppress_game_vk(0x73u, true, true)); // F4 toggle key

        // XInput mask covers D-Pad + A/B/X and leaves Start/Back/Shoulders/Y untouched.
        CHECK((kXInputMenuSuppressMask & kXInputDpadUp) != 0u);
        CHECK((kXInputMenuSuppressMask & kXInputDpadDown) != 0u);
        CHECK((kXInputMenuSuppressMask & kXInputDpadLeft) != 0u);
        CHECK((kXInputMenuSuppressMask & kXInputDpadRight) != 0u);
        CHECK((kXInputMenuSuppressMask & kXInputA) != 0u);
        CHECK((kXInputMenuSuppressMask & kXInputB) != 0u);
        CHECK((kXInputMenuSuppressMask & kXInputX) != 0u);
        CHECK((kXInputMenuSuppressMask & kXInputY) == 0u);
        CHECK((kXInputMenuSuppressMask & kXInputStart) == 0u);
        CHECK((kXInputMenuSuppressMask & kXInputBack) == 0u);
        CHECK((kXInputMenuSuppressMask & kXInputLeftShoulder) == 0u);
        CHECK((kXInputMenuSuppressMask & kXInputRightShoulder) == 0u);
    }

    // 2. SavedLocationStore JSON persistence, save/delete/clear, and corrupt-file resilience
    const std::filesystem::path temp_root =
        std::filesystem::temp_directory_path() / "vise_menu_wave6_tests";
    std::error_code ec;
    std::filesystem::remove_all(temp_root, ec);
    std::filesystem::create_directories(temp_root, ec);
    const std::filesystem::path loc_file = temp_root / "saved_locations.json";

    {
        SavedLocationStore store{};
        CHECK(store.empty());

        // Rejects NaN / Inf coordinates.
        CHECK(!store.add_auto_named(std::numeric_limits<float>::quiet_NaN(), 0.0f, 0.0f, 0.0f, "Vice Beach").has_value());
        CHECK(store.empty());

        const auto a = store.add_auto_named(100.5f, -200.25f, 15.75f, -90.0f, "Vice Beach");
        const auto b = store.add_auto_named(310.0f, 420.0f, 22.0f, 450.0f, "Vice Beach");
        const auto c = store.add_auto_named(-900.0f, 1200.0f, 45.0f, 180.0f, "Port Gellhorn");
        CHECK(a.has_value() && a->name == "Vice Beach #1" && a->zone_name == "Vice Beach" && approx_eq(a->heading_deg, 270.0f));
        CHECK(b.has_value() && b->name == "Vice Beach #2" && approx_eq(b->heading_deg, 90.0f));
        CHECK(c.has_value() && c->name == "Port Gellhorn #1" && approx_eq(c->heading_deg, 180.0f));
        CHECK(store.size() == 3u);

        // Atomic save + reload round-trip.
        CHECK(store.save_to_file(loc_file));
        CHECK(std::filesystem::exists(loc_file, ec));

        SavedLocationStore reloaded{};
        CHECK(reloaded.load_from_file(loc_file));
        CHECK(reloaded.size() == 3u);
        CHECK(reloaded.locations()[0].name == "Vice Beach #1");
        CHECK(approx_eq(reloaded.locations()[0].x, 100.5f, 0.01f));
        CHECK(approx_eq(reloaded.locations()[0].y, -200.25f, 0.01f));
        CHECK(approx_eq(reloaded.locations()[0].z, 15.75f, 0.01f));
        CHECK(approx_eq(reloaded.locations()[0].heading_deg, 270.0f, 0.01f));
        CHECK(reloaded.locations()[0].zone_name == "Vice Beach");
        CHECK(reloaded.locations()[2].name == "Port Gellhorn #1");

        // Corrupt-file resilience: invalid/truncated/missing-key JSON fails cleanly and preserves existing entries.
        const std::filesystem::path corrupt_file = temp_root / "corrupt_locations.json";
        {
            std::ofstream ofs(corrupt_file, std::ios::binary | std::ios::trunc);
            ofs << "{ not valid json !!! [";
        }
        CHECK(!reloaded.load_from_file(corrupt_file));
        CHECK(reloaded.size() == 3u);

        CHECK(!reloaded.parse_json("{\"schema_version\": 1}"));
        CHECK(reloaded.size() == 3u);

        CHECK(!reloaded.parse_json("{\"locations\": [{\"name\": \"Truncated\""));
        CHECK(reloaded.size() == 3u);

        // Valid JSON with one malformed entry (missing coords) skips bad entry and loads good one.
        SavedLocationStore partial{};
        CHECK(partial.parse_json(
            "{\"schema_version\": 1, \"locations\": ["
            "{\"name\": \"BadSpot\"},"
            "{\"name\": \"GoodSpot #1\", \"x\": 12.5, \"y\": -34.5, \"z\": 5.0, \"heading_deg\": 45.0, \"zone_name\": \"Vice City\"}"
            "]}"));
        CHECK(partial.size() == 1u);
        CHECK(partial.locations()[0].name == "GoodSpot #1");

        // Delete last & clear.
        std::string removed;
        CHECK(reloaded.delete_last(&removed) && removed == "Port Gellhorn #1");
        CHECK(reloaded.size() == 2u);
        CHECK(reloaded.remove_at(0u, &removed) && removed == "Vice Beach #1");
        CHECK(reloaded.size() == 1u);
        reloaded.clear();
        CHECK(reloaded.empty());
        CHECK(!reloaded.delete_last(&removed));
        CHECK(!reloaded.load_from_file(temp_root / "does_not_exist.json"));
    }

    // 3. Trainer integration: Saved Locations menu + Vehicle Fun toggles (auto_repair, horn_boost, rainbow_paint, vehicle_invisible)
    struct Wave6Call {
        uint64_t hash = 0u;
        uint32_t argc = 0u;
        std::array<uint64_t, 8> args{};
    };
    struct Wave6Mock {
        vise::NativeHandle ped{0xA1A1B1B1ULL, 0xC1C1D1D1ULL};
        vise::NativeHandle veh{0xE2E2F2F2ULL, 0x12345678ULL};
        bool in_vehicle = true;
        vise::Vec3 pos{220.0f, -180.0f, 12.0f};
        float heading_rad = 1.5707963f; // 90 deg
        float engine_health = 1.0f;
        float body_health = 1.0f;
        float tank_health = 1.0f;
        int32_t broken_off_parts = 0;
        float body_damage_level = 0.0f;
        uint32_t door_damaged_mask = 0u;
        uint32_t door_broken_mask = 0u;
        bool load_scene_started = false;
        std::vector<Wave6Call> calls;

        static void log_fn(void*, vise_log_level_t, vise_str_view_t) {}
        static vise_status_t query_cap_fn(void*, vise_str_view_t, int32_t* out) {
            if (out) *out = 1;
            return VISE_OK;
        }
        static vise_status_t invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
            auto* st = static_cast<Wave6Mock*>(ctx);
            Wave6Call rec{};
            rec.hash = hash;
            rec.argc = nc->arg_count;
            for (uint32_t i = 0u; i < nc->arg_count && i < rec.args.size(); ++i) {
                rec.args[i] = nc->args[i];
            }
            st->calls.push_back(rec);

            nc->return_count = 0u;
            auto ret_u64 = [&](uint64_t v) { nc->returns[0] = v; nc->return_count = 1u; };
            auto ret_f32 = [&](float v) {
                uint32_t bits = 0u;
                std::memcpy(&bits, &v, sizeof(bits));
                ret_u64(static_cast<uint64_t>(bits));
            };
            auto ret_vec3 = [&](vise::Vec3 v) {
                uint32_t bx = 0u, by = 0u, bz = 0u;
                std::memcpy(&bx, &v.x, sizeof(bx));
                std::memcpy(&by, &v.y, sizeof(by));
                std::memcpy(&bz, &v.z, sizeof(bz));
                nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
                nc->returns[1] = static_cast<uint64_t>(bz);
                nc->return_count = 2u;
            };

            if (hash == natives::hash::PLAYER_PED_ID) {
                nc->returns[0] = st->ped.lo;
                nc->returns[1] = st->ped.hi;
                nc->return_count = 2u;
            } else if (hash == natives::hash::DOES_ENTITY_EXIST) {
                ret_u64(1u);
            } else if (hash == natives::hash::GET_VEHICLE_PED_IS_USING) {
                nc->returns[0] = st->in_vehicle ? st->veh.lo : 0u;
                nc->returns[1] = st->in_vehicle ? st->veh.hi : 0u;
                nc->return_count = 2u;
            } else if (hash == natives::hash::GET_ENTITY_COORDS) {
                ret_vec3(st->pos);
            } else if (hash == natives::hash::GET_ENTITY_HEADING) {
                ret_f32(st->heading_rad);
            } else if (hash == natives::hash::GET_VEHICLE_ENGINE_HEALTH) {
                ret_f32(st->engine_health);
            } else if (hash == natives::hash::GET_VEHICLE_BODY_HEALTH) {
                ret_f32(st->body_health);
            } else if (hash == natives::hash::GET_VEHICLE_PETROL_TANK_HEALTH) {
                ret_f32(st->tank_health);
            } else if (hash == natives::hash::GET_VEHICLE_NUM_OF_BROKEN_OFF_PARTS) {
                ret_u64(static_cast<uint64_t>(static_cast<uint32_t>(st->broken_off_parts)));
            } else if (hash == natives::hash::GET_VEHICLE_BODY_DAMAGE_LEVEL) {
                ret_f32(st->body_damage_level);
            } else if (hash == natives::hash::IS_VEHICLE_DOOR_DAMAGED) {
                const uint32_t door = nc->arg_count >= 3u ? static_cast<uint32_t>(nc->args[2]) : 99u;
                ret_u64((door < 6u && ((st->door_damaged_mask & (1u << door)) != 0u)) ? 1u : 0u);
            } else if (hash == natives::hash::IS_VEHICLE_DOOR_BROKEN) {
                const uint32_t door = nc->arg_count >= 3u ? static_cast<uint32_t>(nc->args[2]) : 99u;
                ret_u64((door < 6u && ((st->door_broken_mask & (1u << door)) != 0u)) ? 1u : 0u);
            } else if (hash == natives::hash::LOAD_SCENE_START_SPHERE) {
                st->load_scene_started = true;
                ret_u64(1u);
            } else if (hash == natives::hash::IS_VEHICLE_TYRE_BURST) {
                ret_u64(0u);
            }
            return VISE_OK;
        }
    };

    Wave6Mock mock{};
    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = &Wave6Mock::log_fn;
    host.query_capability = &Wave6Mock::query_cap_fn;
    host.invoke_native = &Wave6Mock::invoke_fn;

    auto find_row = [](const MenuPage& p, std::string_view label) -> const MenuRow* {
        for (const auto& r : p.rows) {
            if (r.label == label) return &r;
        }
        return nullptr;
    };
    auto count_calls = [&](uint64_t hash) -> std::size_t {
        std::size_t n = 0u;
        for (const auto& c : mock.calls) {
            if (c.hash == hash) ++n;
        }
        return n;
    };
    auto find_last_call = [&](uint64_t hash) -> const Wave6Call* {
        for (auto it = mock.calls.rbegin(); it != mock.calls.rend(); ++it) {
            if (it->hash == hash) return &(*it);
        }
        return nullptr;
    };

    const std::filesystem::path trainer_loc_file = temp_root / "trainer_saved_locations.json";
    {
        Trainer trainer;
        trainer.set_saved_locations_file_path(trainer_loc_file);
        trainer.attach_host(&host);
        trainer.on_script_tick(0.016);

        // Teleport -> Saved Locations is mounted at the top of Teleport menu.
        const MenuPage tp_page = trainer.build_page("teleport");
        CHECK(!tp_page.rows.empty());
        CHECK(tp_page.rows[0].label == "Saved Locations");
        CHECK(tp_page.rows[0].target_menu == "tp_saved_locations");
        CHECK(tp_page.rows[0].right_text == "0/64");

        // Save Current Spot auto-names and persists immediately.
        const MenuPage sl_page = trainer.build_page("tp_saved_locations");
        const MenuRow* r_save = find_row(sl_page, "Save Current Spot");
        const MenuRow* r_del_last = find_row(sl_page, "Delete Last Saved Spot");
        const MenuRow* r_clear_all = find_row(sl_page, "Clear All Saved Spots");
        CHECK(r_save != nullptr && r_save->on_activate);
        CHECK(r_del_last != nullptr && r_del_last->on_activate);
        CHECK(r_clear_all != nullptr && r_clear_all->on_activate);

        r_save->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(trainer.saved_locations().size() == 1u);
        CHECK(std::filesystem::exists(trainer_loc_file, ec));

        const std::string spot_name = trainer.saved_locations()[0].name;
        CHECK(spot_name.find("#1") != std::string::npos);

        // 1-click teleport triggers safe multi-tick ground sweep (LOAD_SCENE_START_SPHERE).
        const MenuPage sl_page_after = trainer.build_page("tp_saved_locations");
        const MenuRow* r_spot = find_row(sl_page_after, spot_name);
        CHECK(r_spot != nullptr && r_spot->on_activate);
        mock.load_scene_started = false;
        r_spot->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(mock.load_scene_started);

        // Reload in a fresh Trainer instance verifies persistence.
        {
            Trainer trainer2;
            trainer2.set_saved_locations_file_path(trainer_loc_file);
            CHECK(trainer2.load_saved_locations());
            CHECK(trainer2.saved_locations().size() == 1u);
            CHECK(trainer2.saved_locations()[0].name == spot_name);
        }

        // Save a second spot, delete last, then clear all.
        r_save->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(trainer.saved_locations().size() == 2u);
        r_del_last->on_activate();
        CHECK(trainer.saved_locations().size() == 1u);
        r_clear_all->on_activate();
        CHECK(trainer.saved_locations().empty());

        // Vehicle Fun toggles: Auto-Repair, Horn Boost, Rainbow Paint Cycle, Vehicle Invisibility.
        const MenuPage veh_page = trainer.build_page("vehicle");
        const MenuRow* r_autorep = find_row(veh_page, "Auto-Repair Vehicle");
        const MenuRow* r_horn = find_row(veh_page, "Horn Boost (Hold E)");
        const MenuRow* r_rainbow = find_row(veh_page, "Rainbow Paint Cycle");
        const MenuRow* r_invis = find_row(veh_page, "Vehicle Invisibility");
        CHECK(r_autorep != nullptr && r_autorep->on_toggle);
        CHECK(r_horn != nullptr && r_horn->on_toggle);
        CHECK(r_rainbow != nullptr && r_rainbow->on_toggle);
        CHECK(r_invis != nullptr && r_invis->on_toggle);

        // Auto-Repair: skips SET_VEHICLE_FIXED when undamaged, repairs every ~0.5s when damaged.
        // Note: on_script_tick clamps dt to 0.25s, so two 0.25s ticks advance the 0.5s repair timer.
        const auto step_repair_window = [&]() {
            trainer.on_script_tick(0.25);
            trainer.on_script_tick(0.25);
        };
        r_autorep->on_toggle(true);
        mock.engine_health = 1.0f;
        mock.body_health = 1.0f;
        mock.tank_health = 1.0f;
        mock.calls.clear();
        step_repair_window();
        CHECK(count_calls(natives::hash::SET_VEHICLE_FIXED) == 0u);

        mock.engine_health = 0.45f;
        mock.calls.clear();
        step_repair_window();
        CHECK(count_calls(natives::hash::SET_VEHICLE_FIXED) == 1u);
        CHECK(count_calls(natives::hash::SET_VEHICLE_ENGINE_HEALTH) >= 1u);

        // Detached bumper (broken_off_parts > 0) repairs even when health floats stay 1.0f & god_mode is ON.
        const MenuRow* r_vgod = find_row(veh_page, "Vehicle God Mode");
        CHECK(r_vgod != nullptr && r_vgod->on_toggle);
        r_vgod->on_toggle(true);
        mock.engine_health = 1.0f;
        mock.body_health = 1.0f;
        mock.tank_health = 1.0f;
        mock.broken_off_parts = 1;
        mock.calls.clear();
        step_repair_window();
        CHECK(count_calls(natives::hash::SET_VEHICLE_FIXED) == 1u);
        CHECK(count_calls(natives::hash::SET_VEHICLE_STRONG) >= 1u);
        mock.broken_off_parts = 0;

        // Damaged / broken door or body damage level also triggers SET_VEHICLE_FIXED at 1.0f health.
        mock.door_broken_mask = (1u << 1u);
        mock.calls.clear();
        step_repair_window();
        CHECK(count_calls(natives::hash::SET_VEHICLE_FIXED) == 1u);
        mock.door_broken_mask = 0u;

        mock.door_damaged_mask = (1u << 0u);
        mock.calls.clear();
        step_repair_window();
        CHECK(count_calls(natives::hash::SET_VEHICLE_FIXED) == 1u);
        mock.door_damaged_mask = 0u;

        mock.body_damage_level = 0.25f;
        mock.calls.clear();
        step_repair_window();
        CHECK(count_calls(natives::hash::SET_VEHICLE_FIXED) == 1u);
        mock.body_damage_level = 0.0f;

        // Clean vehicle with both auto_repair & god_mode skips SET_VEHICLE_FIXED.
        mock.calls.clear();
        step_repair_window();
        CHECK(count_calls(natives::hash::SET_VEHICLE_FIXED) == 0u);

        r_vgod->on_toggle(false);
        r_autorep->on_toggle(false);

        // Horn Boost toggle flips state cleanly and respects menu_open state.
        r_horn->on_toggle(true);
        CHECK(find_row(trainer.build_page("vehicle"), "Horn Boost (Hold E)")->bool_val == true);
        trainer.set_menu_input_state(true, false);
        trainer.on_script_tick(0.05);
        trainer.set_menu_input_state(false, false);
        trainer.on_script_tick(0.05);
        r_horn->on_toggle(false);
        CHECK(find_row(trainer.build_page("vehicle"), "Horn Boost (Hold E)")->bool_val == false);

        // Rainbow Paint Cycle: toggles and advances through curated paint presets every ~0.45s.
        r_rainbow->on_toggle(true);
        CHECK(find_row(trainer.build_page("vehicle"), "Rainbow Paint Cycle")->bool_val == true);
        trainer.on_script_tick(0.5);
        trainer.on_script_tick(0.5);
        r_rainbow->on_toggle(false);
        CHECK(find_row(trainer.build_page("vehicle"), "Rainbow Paint Cycle")->bool_val == false);

        // Vehicle Invisibility: SET_ENTITY_ALPHA(veh, 0, false), RESET_ENTITY_ALPHA on exit & toggle off.
        mock.calls.clear();
        r_invis->on_toggle(true);
        trainer.on_script_tick(0.016);
        {
            const auto* c_alpha = find_last_call(natives::hash::SET_ENTITY_ALPHA);
            CHECK(c_alpha != nullptr && c_alpha->argc == 4u &&
                  c_alpha->args[0] == mock.veh.lo && c_alpha->args[1] == mock.veh.hi &&
                  static_cast<int32_t>(c_alpha->args[2]) == 0 && c_alpha->args[3] == 0u);
        }

        // Exiting vehicle cleanly calls RESET_ENTITY_ALPHA on previous vehicle.
        mock.calls.clear();
        mock.in_vehicle = false;
        trainer.on_script_tick(0.016);
        {
            const auto* c_reset = find_last_call(natives::hash::RESET_ENTITY_ALPHA);
            CHECK(c_reset != nullptr && c_reset->argc == 2u &&
                  c_reset->args[0] == mock.veh.lo && c_reset->args[1] == mock.veh.hi);
        }

        // Re-entering re-applies alpha; toggling off cleanly calls RESET_ENTITY_ALPHA.
        mock.calls.clear();
        mock.in_vehicle = true;
        trainer.on_script_tick(0.016);
        CHECK(count_calls(natives::hash::SET_ENTITY_ALPHA) == 1u);

        mock.calls.clear();
        r_invis->on_toggle(false);
        trainer.on_script_tick(0.016);
        {
            const auto* c_reset = find_last_call(natives::hash::RESET_ENTITY_ALPHA);
            CHECK(c_reset != nullptr && c_reset->argc == 2u &&
                  c_reset->args[0] == mock.veh.lo && c_reset->args[1] == mock.veh.hi);
        }

        // Shutdown restore also cleans up active vehicle invisibility.
        r_invis->on_toggle(true);
        trainer.on_script_tick(0.016);
        mock.calls.clear();
        trainer.shutdown_restore();
        CHECK(count_calls(natives::hash::RESET_ENTITY_ALPHA) >= 1u);

        trainer.detach_host();
    }

    std::filesystem::remove_all(temp_root, ec);
}

void test_wave7_objects_models_wardrobe_and_text_input() {
    using namespace vise_menu;

    // 1. Catalog parser helpers (MM3-64 names, 64-bit 0xHex, JOAAT32 names, 32-bit 0xHex, invalid inputs).
    {
        uint64_t h64 = 0u;
        std::string lbl;
        CHECK(parse_model_name_or_hash64("0x2C99CD370F6D3C78", h64, lbl));
        CHECK(h64 == 0x2C99CD370F6D3C78ULL);
        CHECK(lbl == "Construction Lift");

        CHECK(parse_model_name_or_hash64("  a_c_alligator_01  ", h64, lbl));
        CHECK(h64 == 0xE16499EB1B7A6734ULL);
        CHECK(lbl == "a_c_alligator_01");

        CHECK(parse_model_name_or_hash64("0XDEADBEEFCAFEBABE", h64, lbl));
        CHECK(h64 == 0xDEADBEEFCAFEBABEULL);
        CHECK(lbl == "0xDEADBEEFCAFEBABE");

        CHECK(!parse_model_name_or_hash64("", h64, lbl));
        CHECK(!parse_model_name_or_hash64("0x", h64, lbl));
        CHECK(!parse_model_name_or_hash64("0xZZZZ", h64, lbl));
        CHECK(!parse_model_name_or_hash64("0x0", h64, lbl));

        uint32_t h32 = 0u;
        CHECK(parse_hash32_or_name("0x65D316E0", h32, lbl));
        CHECK(h32 == 0x65D316E0u);
        CHECK(parse_hash32_or_name("hats", h32, lbl));
        CHECK(h32 == natives::joaat32("hats"));
        CHECK(!parse_hash32_or_name("0x123456789", h32, lbl));
        CHECK(!parse_hash32_or_name("   ", h32, lbl));
    }

    // 2. MenuUi RowKind::TextInput interactive typing, submit, cancel, and headless render.
    {
        std::string submitted_value;
        int submit_count = 0;

        MenuUi ui{};
        ui.set_open(true);
        ui.set_page_builder([&](const std::string& id) {
            MenuPage page{};
            page.id = id;
            page.subtitle = "TEXT INPUT TEST";
            MenuRow inp{};
            inp.kind = RowKind::TextInput;
            inp.label = "Custom Prop";
            inp.description = "Enter prop name or 0xHash";
            inp.input_prompt = "PROP";
            inp.on_text_submit = [&](const std::string& text) {
                submitted_value = text;
                ++submit_count;
            };
            page.rows.push_back(std::move(inp));
            page.rows.push_back(make_action("Second Row"));
            return page;
        });

        CHECK(!ui.is_text_input_active());
        CHECK(!ui.is_filter_active());

        // Select TextInput row -> enters interactive prompt mode.
        ui.nav_select();
        CHECK(ui.is_text_input_active());
        CHECK(ui.is_filter_active());
        CHECK(ui.text_input_prompt() == "PROP");

        // Up/Down ignored while typing; filter_push_char / filter_backspace route to text input.
        ui.nav_down();
        CHECK(ui.selected_index() == 0);
        for (char c : std::string("0x2C99X")) {
            ui.filter_push_char(c);
        }
        ui.filter_backspace();
        ui.filter_push_char('A');
        CHECK(ui.text_input_text() == "0x2C99A");

        // Headless ImGui render while text input prompt bar is active.
        IMGUI_CHECKVERSION();
        ImGuiContext* ctx = ImGui::CreateContext();
        ImGui::SetCurrentContext(ctx);
        ImGuiIO& io = ImGui::GetIO();
        io.IniFilename = nullptr;
        io.DisplaySize = ImVec2(1280.0f, 720.0f);
        io.DeltaTime = 1.0f / 60.0f;
        ImFont* font = io.Fonts->AddFontDefault();
        unsigned char* pixels = nullptr;
        int tw = 0, th = 0;
        io.Fonts->GetTexDataAsRGBA32(&pixels, &tw, &th);
        ImGui::NewFrame();
        ImDrawList* dl = ImGui::GetBackgroundDrawList();
        const int vtx_before = dl->VtxBuffer.Size;
        ui.render(dl, 1280.0f, 720.0f, font, font, font, HudState{}, 0.016f);
        CHECK(dl->VtxBuffer.Size - vtx_before > 100);
        ImGui::EndFrame();
        ImGui::DestroyContext(ctx);

        // Enter submits and exits text input mode.
        ui.nav_select();
        CHECK(!ui.is_text_input_active());
        CHECK(!ui.is_filter_active());
        CHECK(submit_count == 1);
        CHECK(submitted_value == "0x2C99A");

        // Escape (clear_filter) cancels without invoking submit callback.
        ui.nav_select();
        CHECK(ui.is_text_input_active());
        ui.filter_push_char('z');
        ui.clear_filter();
        CHECK(!ui.is_text_input_active());
        CHECK(submit_count == 1);

        // Back (nav_back) cancels without closing menu.
        ui.nav_select();
        CHECK(ui.is_text_input_active());
        ui.nav_back();
        CHECK(!ui.is_text_input_active());
        CHECK(ui.is_open());
        CHECK(submit_count == 1);
    }

    // 3. Offline Trainer navigation across Object Spawner, Model Changer, and Wardrobe (zero crashes).
    {
        Trainer trainer;
        MenuUi ui{};
        ui.set_open(true);
        ui.set_page_builder([&](const std::string& id) {
            return trainer.build_page(id);
        });

        auto navigate_to_row_label = [&](std::string_view target_label) -> bool {
            const int n = ui.filtered_row_count();
            for (int step = 0; step < n + 4; ++step) {
                const MenuRow* r = ui.selected_row();
                if (r && r->label == target_label) {
                    return true;
                }
                ui.nav_down();
            }
            return false;
        };

        CHECK(navigate_to_row_label("Vehicle Menu"));
        ui.nav_select();
        CHECK(navigate_to_row_label("My Garage"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "veh_garage");
        CHECK(navigate_to_row_label("Save Current Vehicle"));
        ui.nav_back();
        ui.nav_back();

        CHECK(navigate_to_row_label("World & Time"));
        ui.nav_select();
        CHECK(navigate_to_row_label("Object Spawner"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "obj_spawner");
        CHECK(navigate_to_row_label("Saved Prop Sets"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "obj_sets");
        CHECK(navigate_to_row_label("Save Current Placed Props"));
        ui.nav_back();
        CHECK(navigate_to_row_label("Nearby / Live World Props (Human-Scale)"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "obj_live");
        CHECK(ui.is_page_searchable());
        ui.nav_back();
        CHECK(ui.current_menu_id() == "obj_spawner");

        CHECK(navigate_to_row_label("Prop Catalog (4774)"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "obj_catalog");
        const auto hub = trainer.build_page("obj_catalog");
        CHECK(hub.rows.size() == 21u);
        size_t grouped = 0;
        for (const auto& cat : hub.rows) {
            if (!cat.target_menu.starts_with("obj_group_")) continue;
            const auto sub = trainer.build_page(cat.target_menu);
            CHECK(sub.id == cat.target_menu && sub.searchable && sub.rows.size() > 1u);
            grouped += sub.rows.size() - 1u;
        }
        CHECK(grouped == 4774u);
        CHECK(trainer.build_page("obj_group_99").rows.empty());
        CHECK(navigate_to_row_label("With Pictures (26)"));
        ui.nav_select();
        const auto prop_pictures = trainer.build_page("obj_pictures");
        CHECK(prop_pictures.rows.size() == 27u);
        for (const auto& row : prop_pictures.rows) {
            if (row.kind != RowKind::SearchTrigger) CHECK(row.picture.key && row.on_activate);
        }
        ui.nav_back();
        CHECK(navigate_to_row_label("Search All Props"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "obj_all");
        ui.set_filter_text("prop_am_basketball_01a");
        CHECK(ui.filtered_row_count() == 1);
        ui.clear_filter();
        ui.nav_back();
        ui.nav_back();
        CHECK(ui.current_menu_id() == "obj_spawner");

        // Verify the ugly 4 *_batchlod giant shells were removed from default kVerifiedPropCatalog
        CHECK(kVerifiedPropCatalog.size() == 2u);
        for (const auto& prop : kVerifiedPropCatalog) {
            CHECK(std::string(prop.internal_name).find("batchlod") == std::string::npos);
        }

        // Verify human-scale AABB prop filter rejects >14m shells and <0.08m markers, accepts furniture/crates
        {
            int tier = -1;
            float score = 0.0f;
            CHECK(scarlett::evaluate_human_scale_prop_aabb(1.2f, 0.8f, 0.9f, true, tier, score));
            CHECK(tier == 0);
            CHECK(!scarlett::evaluate_human_scale_prop_aabb(25.0f, 18.0f, 12.0f, true, tier, score));
            CHECK(!scarlett::evaluate_human_scale_prop_aabb(0.02f, 0.02f, 0.02f, true, tier, score));
        }

        // Manage Spawned Objects (empty offline safety)
        CHECK(navigate_to_row_label("Manage Spawned Objects (0)"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "obj_manage");
        ui.nav_back();

        // Toggle Spawn Options
        CHECK(navigate_to_row_label("Place On Ground"));
        ui.nav_select();
        CHECK(trainer.object_spawn_options().place_on_ground == false);
        ui.nav_select();
        CHECK(trainer.object_spawn_options().place_on_ground == true);

        CHECK(navigate_to_row_label("Spawn Frozen"));
        ui.nav_select();
        CHECK(trainer.object_spawn_options().spawn_frozen == false);

        CHECK(navigate_to_row_label("Dynamic Physics"));
        ui.nav_select();
        CHECK(trainer.object_spawn_options().dynamic == true);

        // Custom Prop TextInput row (secondary at bottom) -> submit offline
        CHECK(navigate_to_row_label("Custom Prop (Name / 0xHash)"));
        ui.nav_select();
        CHECK(ui.is_text_input_active());
        for (char c : std::string("0x2C99CD370F6D3C78")) {
            ui.filter_push_char(c);
        }
        ui.nav_select();
        CHECK(!ui.is_text_input_active());

        // Out-of-bounds object inspector, nearby NPC action, ped & wardrobe category pages fail safely.
        CHECK(!trainer.build_page("obj_inspect_99").rows.empty());
        CHECK(!trainer.build_page("model_nearby_act_99").rows.empty());
        CHECK(!trainer.build_page("model_cat_99").rows.empty());
        CHECK(!trainer.build_page("wardrobe_cat_99").rows.empty());

        // Return to Main -> Wardrobe & Model Changer -> Model Changer (2,530 named peds across 9 categories)
        ui.nav_back();
        CHECK(ui.current_menu_id() == "world");
        ui.nav_back();
        CHECK(ui.current_menu_id() == "main");
        CHECK(navigate_to_row_label("Wardrobe & Model Changer"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "wardrobe_models");

        CHECK(navigate_to_row_label("Model Changer (NPCs & Peds)"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "model_changer");

        // Verify all 9 Ped Categories are present and total 2,530 named peds
        CHECK(ped_catalog::kPedCategories.size() == 9u);
        CHECK(ped_catalog::kPedCatalog.size() == 2530u);
        for (const auto& cat : ped_catalog::kPedCategories) {
            CHECK(navigate_to_row_label(cat.name));
        }

        // Shared catalog rows must be searchable by label and original model.
        CHECK(ped_catalog::kPedCategories[4].count == 305u);
        for (const auto* page_id : {"model_cat_4", "model_all", "bg_spawn_cat_4", "bg_spawn_all"}) {
            const auto page = trainer.build_page(page_id);
            std::size_t pictures = 0;
            bool panther = false, original = false;
            for (const auto& row : page.rows) {
                if (row.picture.key) ++pictures;
                if (row.label == "Legendary Panther") {
                    panther = row.picture.key != 0 &&
                              row.description.find("crm_panther_legendary_m_00") != std::string::npos;
                }
                if (row.label == "Leonida Alligator") {
                    original = row.id == make_row_id(page_id, "a_c_alligator_01") && row.picture.key != 0;
                }
            }
            CHECK(pictures == 270u);
            CHECK(panther && original);
        }
        // Enter Animals category and filter for alligator / shark
        CHECK(navigate_to_row_label("Animals"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "model_cat_4");
        CHECK(ui.is_page_searchable());
        ui.set_filter_text("Legendary Panther");
        CHECK(ui.filtered_row_count() == 1);
        ui.set_filter_text("crm_panther_legendary_m_00");
        CHECK(ui.filtered_row_count() == 1);
        ui.set_filter_text("gator");
        CHECK(ui.filtered_row_count() >= 1);
        ui.nav_select(); // Queues ped morph safely in offline mode
        ui.clear_filter();
        ui.nav_back();
        CHECK(ui.current_menu_id() == "model_changer");

        // Search All 2,500+ Peds page
        CHECK(navigate_to_row_label("Search All 2,500+ Peds"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "model_all");
        CHECK(ui.is_page_searchable());
        ui.set_filter_text("shark");
        CHECK(ui.filtered_row_count() >= 1);
        ui.clear_filter();
        ui.nav_back();

        CHECK(navigate_to_row_label("Nearby NPCs (Refresh)"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "model_nearby");
        ui.nav_back();

        CHECK(navigate_to_row_label("Live Loaded Ped Models (CModelInfo)"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "model_live");
        ui.nav_back();

        CHECK(navigate_to_row_label("Custom Name / 0xHash"));
        ui.nav_select();
        CHECK(ui.is_text_input_active());
        for (char c : std::string("a_c_sharktiger")) {
            ui.filter_push_char(c);
        }
        ui.nav_select();
        CHECK(!ui.is_text_input_active());

        // Back to Wardrobe & Model Changer -> Character Customizer & Wardrobe (6,311 named items, 43 categories)
        ui.nav_back();
        CHECK(ui.current_menu_id() == "wardrobe_models");
        CHECK(navigate_to_row_label("Character Customizer & Wardrobe"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "wardrobe_customizer");

        // Verify Clothing Categories (31) + entering a category + equip/unequip offline
        CHECK(wardrobe_catalog::kWardrobeCategories.size() == 43u);
        CHECK(wardrobe_catalog::kWardrobeItems.size() == 6311u);
        CHECK(navigate_to_row_label("Clothing Categories (31)"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "wardrobe_clothing");
        CHECK(ui.is_page_searchable());
        CHECK(navigate_to_row_label("T-Shirts & Tops"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "wardrobe_cat_0");
        CHECK(ui.is_page_searchable());
        CHECK(ui.filtered_row_count() > 10);
        ui.nav_down(); // Skip search trigger
        ui.nav_down(); // Skip Show All Genders toggle -> first item
        ui.nav_select(); // Equip offline
        ui.nav_secondary(); // Unequip offline
        ui.nav_back();
        ui.nav_back();
        CHECK(ui.current_menu_id() == "wardrobe_customizer");

        // Verify Hair & Body Categories (12) + entering Hairstyles
        CHECK(navigate_to_row_label("Hair & Body Categories (12)"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "wardrobe_hair_body");
        CHECK(ui.is_page_searchable());
        CHECK(navigate_to_row_label("Hairstyles"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "wardrobe_cat_31");
        CHECK(ui.is_page_searchable());
        ui.nav_back();
        ui.nav_back();
        CHECK(ui.current_menu_id() == "wardrobe_customizer");

        // Verify Search All Wardrobe Items + gender filter toggle
        CHECK(navigate_to_row_label("Show All Genders"));
        CHECK(!trainer.wardrobe_show_all_genders());
        ui.nav_select();
        CHECK(trainer.wardrobe_show_all_genders());
        CHECK(navigate_to_row_label("Search All Wardrobe Items"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "wardrobe_all");
        CHECK(ui.is_page_searchable());
        CHECK(ui.filtered_row_count() >= static_cast<int>(wardrobe_catalog::kWardrobeItems.size()));
        ui.set_filter_text("Hoodie");
        CHECK(ui.filtered_row_count() >= 1);
        ui.clear_filter();
        ui.nav_back();
        CHECK(ui.current_menu_id() == "wardrobe_customizer");

        // Submenus: Outfit Presets & Live Catalog Items + Strip by Slot Tag
        CHECK(navigate_to_row_label("Outfit Presets & Live Catalog Items"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "wardrobe_catalog");
        CHECK(ui.is_page_searchable());
        ui.nav_back();

        CHECK(navigate_to_row_label("Strip / Remove by Slot Tag"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "wardrobe_strip");
        CHECK(ui.filtered_row_count() == static_cast<int>(kWardrobeStripTags.size()));
        ui.nav_select(); // Remove Hat / Headwear
        ui.nav_back();

        // Grooming sliders + Facial Mood + Clean All
        CHECK(navigate_to_row_label("Dirt Level"));
        ui.nav_right();
        CHECK(approx_eq(trainer.wardrobe_state_snapshot().outfit_dirt, 0.05f));

        CHECK(navigate_to_row_label("Wetness Level"));
        ui.nav_right();
        CHECK(approx_eq(trainer.wardrobe_state_snapshot().outfit_wetness, 0.05f));

        CHECK(navigate_to_row_label("Hair Wetness"));
        ui.nav_right();
        CHECK(approx_eq(trainer.wardrobe_state_snapshot().hair_wetness, 0.05f));

        CHECK(navigate_to_row_label("Sweat Level"));
        ui.nav_right();
        CHECK(approx_eq(trainer.wardrobe_state_snapshot().ped_sweat, 0.05f));

        CHECK(navigate_to_row_label("Clean All (Blood/Dirt/Wet/Sweat)"));
        ui.nav_select();
        {
            const auto wst = trainer.wardrobe_state_snapshot();
            CHECK(approx_eq(wst.outfit_dirt, 0.0f));
            CHECK(approx_eq(wst.outfit_wetness, 0.0f));
            CHECK(approx_eq(wst.hair_wetness, 0.0f));
            CHECK(approx_eq(wst.ped_sweat, 0.0f));
        }

        CHECK(navigate_to_row_label("Facial Mood"));
        ui.nav_right();
        CHECK(trainer.wardrobe_state_snapshot().facial_mood_index == 1);

        // Offline ticks drain queued actions cleanly without crashing.
        trainer.on_script_tick(0.016);
        trainer.shutdown_restore();
    }

    // 4. Mock-host verification: Object Spawner lifecycle + Object Inspector + Wardrobe Grooming natives + Fun Guns + Persistence.
    struct Wave7Call {
        uint64_t hash = 0u;
        uint32_t argc = 0u;
        std::array<uint64_t, 16> args{};
    };
    struct Wave7Mock {
        vise::NativeHandle ped{0xA001ULL, 0xB001ULL};
        vise::NativeHandle obj{0xC001ULL, 0xD001ULL};
        vise::Vec3 ped_pos{10.0f, 20.0f, 5.0f};
        vise::Vec3 obj_pos{14.0f, 20.0f, 5.0f};
        vise::Vec3 obj_rot{0.0f, 0.0f, 0.0f};
        bool obj_exists = false;
        std::vector<Wave7Call> calls;

        static void log_fn(void*, vise_log_level_t, vise_str_view_t) {}
        static vise_status_t query_cap_fn(void*, vise_str_view_t, int32_t* out) {
            if (out) *out = 1;
            return VISE_OK;
        }
        static vise_status_t invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
            auto* st = static_cast<Wave7Mock*>(ctx);
            Wave7Call rec{};
            rec.hash = hash;
            rec.argc = nc->arg_count;
            for (uint32_t i = 0u; i < nc->arg_count && i < rec.args.size(); ++i) {
                rec.args[i] = nc->args[i];
            }
            st->calls.push_back(rec);

            nc->return_count = 0u;
            auto ret_u64 = [&](uint64_t v) { nc->returns[0] = v; nc->return_count = 1u; };
            auto ret_handle = [&](vise::NativeHandle h) {
                nc->returns[0] = h.lo;
                nc->returns[1] = h.hi;
                nc->return_count = 2u;
            };
            auto ret_vec3 = [&](vise::Vec3 v) {
                uint32_t bx = 0u, by = 0u, bz = 0u;
                std::memcpy(&bx, &v.x, sizeof(bx));
                std::memcpy(&by, &v.y, sizeof(by));
                std::memcpy(&bz, &v.z, sizeof(bz));
                nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
                nc->returns[1] = static_cast<uint64_t>(bz);
                nc->return_count = 2u;
            };

            if (hash == natives::hash::PLAYER_PED_ID) {
                ret_handle(st->ped);
            } else if (hash == natives::hash::DOES_ENTITY_EXIST) {
                const bool is_ped = (nc->args[0] == st->ped.lo && nc->args[1] == st->ped.hi);
                const bool is_obj = (nc->args[0] == st->obj.lo && nc->args[1] == st->obj.hi);
                ret_u64((is_ped || (is_obj && st->obj_exists)) ? 1u : 0u);
            } else if (hash == natives::hash::GET_ENTITY_COORDS) {
                const bool is_obj = (nc->args[0] == st->obj.lo && nc->args[1] == st->obj.hi);
                ret_vec3(is_obj ? st->obj_pos : st->ped_pos);
            } else if (hash == natives::hash::GET_ENTITY_ROTATION) {
                ret_vec3(st->obj_rot);
            } else if (hash == natives::hash::GET_ENTITY_FORWARD_VECTOR) {
                ret_vec3(vise::Vec3{1.0f, 0.0f, 0.0f});
            } else if (hash == natives::hash::IS_MODEL_VALID || hash == natives::hash::HAS_MODEL_LOADED) {
                ret_u64(1u);
            } else if (hash == natives::hash::IS_MODEL_A_PED) {
                ret_u64((nc->arg_count >= 1u && nc->args[0] == 0x6B13B6B43F959856ULL) ? 1u : 0u);
            } else if (hash == natives::hash::CREATE_OBJECT || hash == natives::hash::CREATE_OBJECT_NO_OFFSET) {
                st->obj_exists = true;
                ret_u64(0x5555ULL);
            } else if (hash == natives::hash::GET_CLOSEST_OBJECT_OF_TYPE) {
                ret_handle(st->obj_exists ? st->obj : vise::NativeHandle{});
            } else if (hash == natives::hash::DELETE_OBJECT) {
                st->obj_exists = false;
                if (nc->arg_count >= 1u && nc->args[0] != 0u) {
                    auto* p = reinterpret_cast<uint64_t*>(static_cast<uintptr_t>(nc->args[0]));
                    p[0] = 0u;
                    p[1] = 0u;
                }
            } else if (hash == natives::hash::PLACE_OBJECT_ON_GROUND_PROPERLY) {
                ret_u64(1u);
            } else if (hash == natives::hash::REQUEST_OUTFIT_COLLECTION) {
                ret_u64(0x00010002u);
            } else if (hash == natives::hash::COPY_PED_OUTFIT_TO_COLLECTION ||
                       hash == natives::hash::FORCE_APPLY_OUTFIT_AND_OV_FROM_COLL ||
                       hash == natives::hash::REMOVE_OUTFIT_COLL_ITEMS_WITH_TAG) {
                ret_u64(1u);
            }
            return VISE_OK;
        }
    };

    Wave7Mock mock{};
    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = &Wave7Mock::log_fn;
    host.query_capability = &Wave7Mock::query_cap_fn;
    host.invoke_native = &Wave7Mock::invoke_fn;

    auto find_row = [](const MenuPage& p, std::string_view label) -> const MenuRow* {
        for (const auto& r : p.rows) {
            if (r.label == label) return &r;
        }
        return nullptr;
    };
    auto find_last_call = [&](uint64_t hash) -> const Wave7Call* {
        for (auto it = mock.calls.rbegin(); it != mock.calls.rend(); ++it) {
            if (it->hash == hash) return &(*it);
        }
        return nullptr;
    };

    {
        Trainer trainer;
        const auto prop_set_dir = std::filesystem::temp_directory_path() / "vise-menu-ui-wave7-prop-sets";
        const auto prop_set_file = prop_set_dir / "vise-menu-propsets.json";
        std::error_code file_error;
        std::filesystem::remove(prop_set_file, file_error);
        trainer.set_settings_file_path(prop_set_dir / "settings.json");
        trainer.attach_host(&host);
        trainer.on_script_tick(0.016);

        // Spawn a verified prop and advance async pipeline until tracked.
        trainer.spawn_object_by_hash(0x2C99CD370F6D3C78ULL, "Construction Lift", true, false, true);
        trainer.on_script_tick(0.05);
        trainer.on_script_tick(0.10);
        trainer.on_script_tick(0.10);

        const auto tracked = trainer.spawned_objects_snapshot();
        CHECK(tracked.size() == 1u);
        CHECK(tracked[0].label == "Construction Lift");

        // Verify Manage Spawned Objects (1) and Object Inspector controls.
        const MenuPage spawner_page = trainer.build_page("obj_spawner");
        CHECK(find_row(spawner_page, "Manage Spawned Objects (1)") != nullptr);

        const MenuPage manage_page = trainer.build_page("obj_manage");
        const MenuRow* r_item = find_row(manage_page, "#1 Construction Lift");
        CHECK(r_item != nullptr && r_item->target_menu == "obj_inspect_0");

        const MenuPage insp = trainer.build_page("obj_inspect_0");
        // Addressed by list position: its rows cannot be bound to a key (#219).
        CHECK(!insp.bindable);
        CHECK(manage_page.bindable);
        {
            MenuUi ui{};
            ui.set_page_builder([&trainer](const std::string& id) { return trainer.build_page(id); });
            CHECK(ui.find_row_by_id("obj_inspect_0/delete_object").has_value());
            CHECK(ui.run_row_by_id("obj_inspect_0/delete_object").status == RowRunOutcome::Status::NotBindable);
            CHECK(trainer.spawned_objects_snapshot().size() == 1u); // Not deleted.
        }
        const MenuRow* r_bring  = find_row(insp, "Bring To Me");
        const MenuRow* r_tp     = find_row(insp, "Teleport To Object");
        const MenuRow* r_ground = find_row(insp, "Place On Ground");
        const MenuRow* r_freeze = find_row(insp, "Freeze Position");
        const MenuRow* r_col    = find_row(insp, "Collision");
        const MenuRow* r_vis    = find_row(insp, "Visible");
        const MenuRow* r_attach = find_row(insp, "Attach To Player");
        const MenuRow* r_nx     = find_row(insp, "Nudge X (+0.5m)");
        const MenuRow* r_ry     = find_row(insp, "Rotate Yaw (+15 deg)");
        const MenuRow* r_del    = find_row(insp, "Delete Object");
        CHECK(r_bring && r_tp && r_ground && r_freeze && r_col && r_vis && r_attach && r_nx && r_ry && r_del);

        r_bring->on_activate();
        r_tp->on_activate();
        r_ground->on_activate();
        r_freeze->on_toggle(false);
        r_col->on_toggle(false);
        r_vis->on_toggle(false);
        r_attach->on_toggle(true);
        r_nx->on_activate();
        r_ry->on_activate();
        trainer.on_script_tick(0.016);

        CHECK(find_last_call(natives::hash::ATTACH_ENTITY_TO_ENTITY) != nullptr);
        CHECK(find_last_call(natives::hash::SET_ENTITY_ROTATION) != nullptr);

        const auto sets = trainer.build_page("obj_sets");
        const auto* save_props = find_row(sets, "Save Current Placed Props");
        CHECK(save_props && save_props->on_text_submit);
        if (save_props && save_props->on_text_submit) save_props->on_text_submit("Construction Layout");
        trainer.on_script_tick(0.016);
        CHECK(std::filesystem::is_regular_file(prop_set_file));

        // Detach then delete object cleanly.
        r_attach->on_toggle(false);
        r_del->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(find_last_call(natives::hash::DETACH_ENTITY) != nullptr);
        CHECK(find_last_call(natives::hash::DELETE_OBJECT) != nullptr);
        CHECK(trainer.spawned_objects_snapshot().empty());

        const auto saved_sets = trainer.build_page("obj_sets");
        const auto* saved_layout = find_row(saved_sets, "Construction Layout");
        CHECK(saved_layout);
        if (saved_layout) {
            const auto layout = trainer.build_page(saved_layout->target_menu);
            const auto* spawn_set = find_row(layout, "Load / Spawn Set at Original World Coords");
            const auto* clear_set = find_row(saved_sets, "Clear Loaded Props");
            CHECK(spawn_set && clear_set);
            if (spawn_set && clear_set) {
                spawn_set->on_activate();
                for (int tick = 0; tick < 5; ++tick) trainer.on_script_tick(0.10);
                const auto loaded = trainer.spawned_objects_snapshot();
                CHECK(loaded.size() == 1 && loaded.front().from_prop_set);
                CHECK(loaded.size() == 1 && !loaded.front().frozen && !loaded.front().collision_enabled);
                clear_set->on_activate();
                trainer.on_script_tick(0.016);
                CHECK(trainer.spawned_objects_snapshot().empty());
                CHECK(!mock.obj_exists);
            }
        }
        std::filesystem::remove(prop_set_file, file_error);
        std::filesystem::remove(prop_set_dir, file_error);

        // Grooming & wardrobe natives: dirt, wetness, hair, sweat, facial mood, knock off props (+0x10 pad=0).
        mock.calls.clear();
        const MenuPage ward = trainer.build_page("wardrobe_customizer");
        const MenuRow* r_dirt  = find_row(ward, "Dirt Level");
        const MenuRow* r_wet   = find_row(ward, "Wetness Level");
        const MenuRow* r_hair  = find_row(ward, "Hair Wetness");
        const MenuRow* r_sweat = find_row(ward, "Sweat Level");
        const MenuRow* r_mood  = find_row(ward, "Facial Mood");
        const MenuRow* r_knock = find_row(ward, "Knock Off Hat / Props");
        const MenuRow* r_reset = find_row(ward, "Reset Props Visibility");
        const MenuRow* r_snap  = find_row(ward, "Save Current Outfit Snapshot");
        CHECK(r_dirt && r_wet && r_hair && r_sweat && r_mood && r_knock && r_reset && r_snap);

        r_dirt->on_int(60);
        r_wet->on_int(40);
        r_hair->on_int(80);
        r_sweat->on_int(50);
        r_mood->on_choice(1);
        r_knock->on_activate();
        r_reset->on_activate();
        r_snap->on_activate();
        trainer.on_script_tick(0.016);

        CHECK(find_last_call(natives::hash::SET_OUTFIT_DIRT_LEVEL) != nullptr);
        CHECK(find_last_call(natives::hash::SET_OUTFIT_WETNESS_LEVEL) != nullptr);
        CHECK(find_last_call(natives::hash::SET_PED_HAIR_WETNESS) != nullptr);
        CHECK(find_last_call(natives::hash::SET_PED_SWEAT) != nullptr);
        CHECK(find_last_call(natives::hash::SET_PLAYER_FACIAL_MOOD) != nullptr);
        CHECK(find_last_call(natives::hash::RESET_ALL_PED_PROPS_VISIBILITY) != nullptr);
        {
            const auto* c_knock = find_last_call(natives::hash::KNOCK_OFF_PED_PROP);
            CHECK(c_knock != nullptr && c_knock->argc == 6u && c_knock->args[2] == 0u);
        }

        // Wardrobe random outfit rows: slot choice, per-slot locks, and a spread-out full reroll.
        {
            const MenuRow* r_rand  = find_row(ward, "Randomize Outfit");
            const MenuRow* r_rslot = find_row(ward, "Randomize Slot");
            const MenuRow* r_lock  = find_row(ward, "Lock Hair");
            CHECK(r_rand && r_rslot && r_lock);
            CHECK(find_row(ward, "Lock Shoes") != nullptr);
            if (r_rand && r_rslot && r_lock) {
                CHECK(r_rslot->choices.size() == wardrobe_random::kRandomSlotCount);
                CHECK(static_cast<bool>(r_rslot->on_activate));
                r_lock->on_toggle(true);
                CHECK(trainer.wardrobe_random_lock_mask() == wardrobe_random::random_slot_bit(0u));
                CHECK(trainer.build_page("wardrobe_customizer").rows.size() == ward.rows.size());
                r_lock->on_toggle(false);
                CHECK(trainer.wardrobe_random_lock_mask() == 0u);
                r_rand->on_activate();
                r_rslot->on_choice(6);
                r_rslot->on_activate();
                for (int i = 0; i < 120; ++i) {
                    trainer.on_script_tick(0.016);
                }
            }
        }

        // Verify Fun Guns rows in Weapon page.
        const MenuPage weap = trainer.build_page("weapon");
        CHECK(find_row(weap, "Teleport Gun") != nullptr);
        CHECK(find_row(weap, "Delete Gun") != nullptr);
        CHECK(find_row(weap, "Vehicle Cannon") != nullptr);
        CHECK(find_row(weap, "Vehicle Cannon Ammo") != nullptr);
        CHECK(find_row(weap, "Vehicle Cannon Speed") != nullptr);
        CHECK(find_row(weap, "Vehicle Cannon Pitch Lift") != nullptr);
        CHECK(find_row(weap, "Launch / Gravity Gun") != nullptr);

        // Verify lazy IS_MODEL_A_PED category filtering hides unavailable entries unless Show All is ON.
        {
            const std::size_t before_rows = trainer.build_page("model_cat_0").rows.size();
            CHECK(before_rows == 2u + ped_catalog::kPedCategories[0].count);
            trainer.validate_ped_category(0u);
            trainer.on_script_tick(0.016);
            const MenuPage filtered_cat0 = trainer.build_page("model_cat_0");
            CHECK(filtered_cat0.rows.size() == 3u); // search + toggle + 1 valid model (player_story000_00)
            CHECK(find_row(filtered_cat0, "player_story000_00") != nullptr);
            trainer.set_ped_show_all_models(true);
            CHECK(trainer.build_page("model_cat_0").rows.size() == 2u + ped_catalog::kPedCategories[0].count);
            trainer.set_ped_show_all_models(false);
        }

        // Verify Settings -> Persist Core Gameplay Toggles row & backward-compatible JSON round-trip.
        const MenuPage set_page = trainer.build_page("settings");
        CHECK(find_row(set_page, "Persist Core Gameplay Toggles") != nullptr);

        // 4b. Verify task-spawner diagnostic reasons, transient retry classification, and offline ped morph abort.
        {
            CHECK(scarlett::is_transient_task_token_reason("no_tls_prog"));
            CHECK(scarlett::is_transient_task_token_reason("no_task_token"));
            CHECK(scarlett::is_transient_task_token_reason("no_task_token(slot=0,prog=0x12345678,ranges=4)"));
            CHECK(!scarlett::is_transient_task_token_reason(""));
            CHECK(!scarlett::is_transient_task_token_reason("no_img_base"));
            CHECK(!scarlett::is_transient_task_token_reason("pin_rva_not_exec"));
            CHECK(!scarlett::is_transient_task_token_reason("native_call_failed"));
            CHECK(!scarlett::is_transient_task_token_reason("bad_task_ptr(0x0)"));
            CHECK(!scarlett::is_transient_task_token_reason("pin_failed"));
            CHECK(!scarlett::is_transient_task_token_reason("zero_strong_handle"));

            natives::Invoker unready_inv{};
            scarlett::AsyncEntityTask task{};
            std::string reason;
            CHECK(!scarlett::submit_ped_create_task(
                unready_inv, 0x6B13B6B43F959856ULL, {1.0f, 2.0f, 3.0f}, 0.0f, task, &reason));
            CHECK(reason == "invoker_not_ready");

            CHECK(!scarlett::submit_object_create_task(
                unready_inv, 0x2C99CD370F6D3C78ULL, {1.0f, 2.0f, 3.0f}, false, false, 0u, task, &reason));
            CHECK(reason == "invoker_not_ready");

            CHECK(!scarlett::submit_give_item_task(
                unready_inv, mock.ped, 0x12345678u, 1, task, &reason));
            CHECK(reason == "invoker_not_ready");

            natives::Invoker mock_inv{};
            mock_inv.bind(&host);
            CHECK(!scarlett::submit_ped_create_task(
                mock_inv, 0u, {1.0f, 2.0f, 3.0f}, 0.0f, task, &reason));
            CHECK(reason == "invalid_args");

            CHECK(!scarlett::submit_object_create_task(
                mock_inv, 0x2C99CD370F6D3C78ULL,
                {std::numeric_limits<float>::quiet_NaN(), 0.0f, 0.0f}, false, false, 0u, task, &reason));
            CHECK(reason == "invalid_args");

            CHECK(!scarlett::submit_give_item_task(
                mock_inv, mock.ped, 0x12345678u, 0, task, &reason));
            CHECK(reason == "invalid_args");

            CHECK(!scarlett::submit_ped_create_task(
                mock_inv, 0x6B13B6B43F959856ULL, {1.0f, 2.0f, 3.0f}, 0.0f, task, &reason));
            CHECK(reason == "no_img_base");

            CHECK(!scarlett::submit_object_create_task(
                mock_inv, 0x2C99CD370F6D3C78ULL, {1.0f, 2.0f, 3.0f}, false, false, 0u, task, &reason));
            CHECK(reason == "no_img_base");

            CHECK(!scarlett::submit_give_item_task(
                mock_inv, mock.ped, 0x12345678u, 1, task, &reason));
            CHECK(reason == "no_img_base");

            // poll_async_entity_task offline safety.
            vise::NativeHandle polled{};
            bool refused = false;
            scarlett::AsyncEntityTask inactive_task{};
            CHECK(scarlett::poll_async_entity_task(inactive_task, polled, refused) == -1);

            scarlett::AsyncEntityTask zero_item_task{};
            zero_item_task.active = true;
            zero_item_task.is_item_task = true;
            zero_item_task.strong_handle = 0u;
            CHECK(scarlett::poll_async_entity_task(zero_item_task, polled, refused) == 1);
            CHECK(!zero_item_task.active);

            scarlett::AsyncEntityTask unpinned_entity_task{};
            unpinned_entity_task.active = true;
            unpinned_entity_task.strong_handle = 0u;
            CHECK(scarlett::poll_async_entity_task(unpinned_entity_task, polled, refused) == -1);
            CHECK(!unpinned_entity_task.active);

            // Pinned tasks must keep active=true offline rather than dropping a live pin.
            scarlett::AsyncEntityTask active_entity_task{};
            active_entity_task.active = true;
            active_entity_task.strong_handle = 0x10u;
            CHECK(scarlett::poll_async_entity_task(active_entity_task, polled, refused) == 0);
            CHECK(active_entity_task.active);
            CHECK(scarlett::async_entity_task_pinned(active_entity_task));
            CHECK(scarlett::retire_async_entity_task(active_entity_task));
            CHECK(!active_entity_task.active);

            // Offline ped morph aborts cleanly with exact diagnostic reason (no_img_base)
            // and never gets stuck in WaitingModel.
            std::vector<std::string> toasts;
            trainer.set_toast_sink([&](std::string msg) { toasts.push_back(std::move(msg)); });
            mock.calls.clear();
            trainer.change_player_model_hash(0x6B13B6B43F959856ULL, "player_story000_00");
            trainer.on_script_tick(0.06);
            trainer.on_script_tick(0.06);
            bool saw_diag_toast = false;
            for (const auto& t : toasts) {
                if (t.find("Ped task spawner unavailable") != std::string::npos &&
                    t.find("(no_img_base)") != std::string::npos) {
                    saw_diag_toast = true;
                }
            }
            CHECK(saw_diag_toast);
            CHECK(find_last_call(natives::hash::SET_MODEL_AS_NO_LONGER_NEEDED) != nullptr);
            trainer.set_toast_sink({});
        }

        trainer.shutdown_restore();
        trainer.detach_host();
    }

    // 5. Core toggle persistence JSON backward compatibility & round-trip.
    {
        MenuProfileData old_profile{};
        CHECK(MenuSettingsStore::parse_json(
            R"({"schema_version":1,"settings":{"theme":1},"trainer":{"auto_save":false},"bookmarks":[]})",
            old_profile));
        CHECK(old_profile.prefs.save_toggles == true);
        CHECK(old_profile.prefs.save_protection);
        CHECK(old_profile.prefs.godmode == false);
        CHECK(old_profile.prefs.never_wanted == false);

        MenuProfileData saved{};
        saved.prefs.save_toggles = true;
        saved.prefs.save_protection = false;
        saved.prefs.godmode = true;
        saved.prefs.never_wanted = true;
        saved.prefs.infinite_ammo = true;
        saved.prefs.vehicle_godmode = true;
        saved.prefs.seatbelt = true;

        MenuSettingsStore store{};
        store.set_data(saved);
        const std::string json = store.serialize_json();
        MenuProfileData reloaded{};
        CHECK(MenuSettingsStore::parse_json(json, reloaded));
        CHECK(reloaded.prefs.save_toggles == true);
        CHECK(!reloaded.prefs.save_protection);
        CHECK(reloaded.prefs.godmode == true);
        CHECK(reloaded.prefs.never_wanted == true);
        CHECK(reloaded.prefs.infinite_ammo == true);
        CHECK(reloaded.prefs.vehicle_godmode == true);
        CHECK(reloaded.prefs.seatbelt == true);
    }
}

void test_criminal_profile_lock_persists() {
    using namespace vise_menu;
    constexpr std::uint32_t kLockKey = 0x257E5BACu;

    MenuProfileData profile{};
    profile.ui.theme = static_cast<int>(ThemeId::ViceDusk);
    profile.ui.pos_x = 0.22f;
    profile.prefs.criminal_profile_lock = true;
    profile.prefs.criminal_profile_lock_key = kLockKey;
    profile.prefs.criminal_profile_lock_value = -26.0f;
    profile.prefs.criminal_profile_lock_condition = 0;
    profile.prefs.criminal_profile_character = 1;
    profile.prefs.fast_run_mult = 1.5f;

    MenuSettingsStore round_trip;
    round_trip.set_data(profile);
    MenuProfileData loaded{};
    CHECK(MenuSettingsStore::parse_json(round_trip.serialize_json(), loaded));
    CHECK(loaded.ui.theme == static_cast<int>(ThemeId::ViceDusk));
    CHECK(approx_eq(loaded.ui.pos_x, 0.22f));
    CHECK(loaded.prefs.criminal_profile_lock);
    CHECK(loaded.prefs.criminal_profile_lock_key == kLockKey);
    CHECK(approx_eq(loaded.prefs.criminal_profile_lock_value, -26.0f));
    CHECK(loaded.prefs.criminal_profile_lock_condition == 0);
    CHECK(loaded.prefs.criminal_profile_character == 1);
    CHECK(approx_eq(loaded.prefs.fast_run_mult, 1.5f));

    const std::string partial =
        std::string("{\n  \"version\": 1,\n  \"ui\": {\"theme\": ") +
        std::to_string(static_cast<int>(ThemeId::ViceDusk)) +
        ", \"pos_x\": 0.22, \"unknown_ui\": 7},\n"
        "  \"tuning\": {\"criminal_profile_lock\": true, \"criminal_profile_lock_key\": " +
        std::to_string(kLockKey) +
        ", \"criminal_profile_lock_value\": -26, \"criminal_profile_lock_condition\": 0,"
        " \"criminal_profile_character\": 1, \"not_a_real_setting\": 123},\n"
        "  \"bookmarks\": [\n"
        "    {\"name\": \"Kept\", \"x\": 1, \"y\": 2, \"z\": 3, \"heading_rad\": 0.5},\n"
        "    {\"name\": \"Cut\", \"x\": 4\n"
        "  ]\n}\n";
    MenuProfileData partial_data{};
    CHECK(MenuSettingsStore::parse_json(partial, partial_data));
    CHECK(partial_data.ui.theme == static_cast<int>(ThemeId::ViceDusk));
    CHECK(partial_data.prefs.criminal_profile_lock);
    CHECK(partial_data.prefs.criminal_profile_lock_key == kLockKey);
    CHECK(partial_data.bookmarks.size() == 1u);
    if (!partial_data.bookmarks.empty()) {
        CHECK(partial_data.bookmarks[0].name == "Kept");
    }

    const std::string cutoff =
        std::string("{\n  \"ui\": {\"theme\": ") +
        std::to_string(static_cast<int>(ThemeId::ViceDusk)) +
        ", \"pos_x\": 0.22},\n"
        "  \"tuning\": {\"criminal_profile_lock\": true, \"criminal_profile_lock_key\": " +
        std::to_string(kLockKey) +
        ", \"criminal_profile_lock_value\": -26, \"criminal_profile_lock_condition\": 3,"
        " \"criminal_profile_character\": 2},\n"
        "  \"bookmarks\": [{\"name\": \"Dropped\", \"x\": 1";
    MenuProfileData cutoff_data{};
    CHECK(MenuSettingsStore::parse_json(cutoff, cutoff_data));
    CHECK(cutoff_data.prefs.criminal_profile_lock);
    CHECK(cutoff_data.prefs.criminal_profile_lock_key == kLockKey);
    CHECK(cutoff_data.prefs.criminal_profile_lock_condition == 3);
    CHECK(cutoff_data.prefs.criminal_profile_character == 2);
    CHECK(cutoff_data.bookmarks.empty());

    MenuProfileData garbage{};
    CHECK(!MenuSettingsStore::parse_json("not valid json {{{ !!!", garbage));

    std::error_code ec;
    const auto stamp = static_cast<unsigned long long>(
        std::chrono::steady_clock::now().time_since_epoch().count());
    const std::filesystem::path root =
        std::filesystem::temp_directory_path(ec) /
        ("vise_menu_criminal_lock_" + std::to_string(stamp));
    std::filesystem::create_directories(root, ec);
    CHECK(!ec);

    const std::filesystem::path case_dir = root / L"case";
    std::filesystem::create_directories(case_dir, ec);
    {
        std::ofstream upper(case_dir / L"VISE-MENU-SETTINGS.JSON", std::ios::binary | std::ios::trunc);
        const std::string body = round_trip.serialize_json();
        upper.write(body.data(), static_cast<std::streamsize>(body.size()));
        CHECK(upper.good());
    }
    MenuSettingsStore cased(case_dir / L"vise-menu-settings.json");
    CHECK(cased.load());
    CHECK(cased.data().prefs.criminal_profile_lock);
    CHECK(cased.data().prefs.criminal_profile_lock_key == kLockKey);
    {
        const std::wstring got = cased.path().filename().wstring();
        const std::wstring want = L"vise-menu-settings.json";
        CHECK(got.size() == want.size());
        if (got.size() == want.size()) {
            for (std::size_t i = 0u; i < got.size(); ++i) {
                wchar_t a = got[i];
                wchar_t b = want[i];
                if (a >= L'A' && a <= L'Z') a = static_cast<wchar_t>(a - L'A' + L'a');
                if (b >= L'A' && b <= L'Z') b = static_cast<wchar_t>(b - L'A' + L'a');
                CHECK(a == b);
            }
        }
    }

    const std::filesystem::path real_dir = root / L"real";
    std::filesystem::create_directories(real_dir, ec);
    const std::filesystem::path link_dir = root / L"link";
    std::filesystem::create_directory_symlink(real_dir, link_dir, ec);
    if (!ec) {
        MenuSettingsStore linked(link_dir / L"vise-menu-settings.json");
        linked.set_data(profile);
        CHECK(linked.save());
        MenuSettingsStore linked_load(link_dir / L"vise-menu-settings.json");
        CHECK(linked_load.load());
        CHECK(linked_load.data().prefs.criminal_profile_lock);
        CHECK(linked_load.data().ui.theme == static_cast<int>(ThemeId::ViceDusk));
    }

    const std::filesystem::path real_file = root / L"vise-menu-settings.json";
    {
        MenuSettingsStore direct(real_file);
        direct.set_data(profile);
        CHECK(direct.save());
    }
    const std::filesystem::path file_link = root / L"settings-link.json";
    ec.clear();
    std::filesystem::create_symlink(real_file, file_link, ec);
    if (!ec) {
        MenuSettingsStore linked_file(file_link);
        CHECK(!linked_file.load());
        CHECK(!linked_file.save());
    }

    Trainer trainer;
    trainer.set_settings_file_path(real_file);
    (void)trainer.load_settings();
    const MenuPage page = trainer.build_page("self_criminal_profile");
    const MenuRow* lock_row = nullptr;
    const MenuRow* character_row = nullptr;
    for (const MenuRow& row : page.rows) {
        if (row.label == "Lock Profile") lock_row = &row;
        if (row.label == "Character") character_row = &row;
    }
    CHECK(lock_row != nullptr && lock_row->bool_val);
    CHECK(character_row != nullptr && character_row->choice_index == 1);

    std::filesystem::remove_all(root, ec);
}

} // namespace

namespace vise_menu {

struct TrainerTestAccess {
    static void seed_nearest_candidate(Trainer& trainer, vise::NativeHandle vehicle, uint64_t model) {
        trainer.addon_handle_ = vehicle;
        trainer.addon_hash_ = model;
    }

    static void seed_spawn_result(Trainer& trainer, vise::NativeHandle owner, vise::NativeHandle vehicle) {
        auto& pending = trainer.pending_spawn_;
        pending = {};
        pending.owner_ped = owner;
        pending.result_vehicle = vehicle;
        pending.phase = Trainer::SpawnPhase::WaitingTaskResult;
        pending.timing.next_poll = 0.0;
        pending.model_name = "tempesta";
        pending.display_name = "Tempesta";
    }

    static void clear_recent_vehicle_spawns(Trainer& trainer) {
        std::lock_guard<std::mutex> lk(trainer.state_mutex_);
        trainer.favorites_.clear_recent_spawns();
    }

    static void seed_spawn_result_with_preset(Trainer& trainer, vise::NativeHandle owner,
                                              vise::NativeHandle vehicle, std::string model_name,
                                              std::string display_name, uint32_t factory_preset) {
        auto& pending = trainer.pending_spawn_;
        pending = {};
        pending.owner_ped = owner;
        pending.result_vehicle = vehicle;
        pending.phase = Trainer::SpawnPhase::WaitingTaskResult;
        pending.timing.next_poll = 0.0;
        pending.model_hash = natives::model_hash64(model_name);
        pending.model_name = std::move(model_name);
        pending.display_name = std::move(display_name);
        pending.factory_preset = factory_preset;
    }

    static void seed_morphed_state(Trainer& trainer,
                                   vise::NativeHandle orig_ped,
                                   uint64_t orig_model_hash,
                                   uint32_t orig_perschar_hash,
                                   vise::NativeHandle temp_morphed_ped) {
        trainer.original_protagonist_ped_ = orig_ped;
        trainer.original_protagonist_model_hash_ = orig_model_hash;
        trainer.original_protagonist_perschar_hash_ = orig_perschar_hash;
        trainer.original_protagonist_hidden_ = true;
        trainer.morphed_temp_peds_.clear();
        if (temp_morphed_ped.valid()) {
            trainer.morphed_temp_peds_.push_back(temp_morphed_ped);
        }
    }

    static bool is_original_hidden(const Trainer& trainer) noexcept {
        return trainer.original_protagonist_hidden_;
    }

    static std::size_t temp_ped_count(const Trainer& trainer) noexcept {
        return trainer.morphed_temp_peds_.size();
    }

    static void set_fast_run(Trainer& trainer, float mult, bool noclip, bool freecam) {
        std::lock_guard<std::mutex> lk(trainer.state_mutex_);
        trainer.self_.fast_run_mult = mult;
        trainer.self_.noclip = noclip;
        trainer.camera_.freecam = freecam;
        if (!freecam) {
            trainer.freecam_has_state_ = false;
        }
    }

    static void apply_self_tick(Trainer& trainer, vise::NativeHandle ped) {
        trainer.apply_self_tick(ped, 0.016);
    }

    static chaos_logic::Runtime& chaos_runtime(Trainer& trainer) noexcept {
        return trainer.chaos_rt_;
    }

    static void poll_quick_hotkeys(Trainer& trainer,
                                   bool foreground,
                                   bool suppressed,
                                   bool noclip_down,
                                   bool freecam_down,
                                   bool waypoint_down,
                                   bool heal_down,
                                   bool firstperson_down = false) {
        trainer.poll_quick_hotkeys_with_state(
            foreground, suppressed, noclip_down, freecam_down, waypoint_down, heal_down, firstperson_down);
    }

    static void seed_nearby_npcs(Trainer& trainer,
                                 std::vector<NearbyPedEntry> entries,
                                 std::vector<std::pair<int32_t, int32_t>> health_pairs) {
        std::lock_guard<std::mutex> lk(trainer.state_mutex_);
        trainer.nearby_npcs_cache_ = std::move(entries);
        trainer.nearby_npcs_inspect_cache_.clear();
        for (const auto& hp : health_pairs) {
            trainer.nearby_npcs_inspect_cache_.push_back({hp.first, hp.second});
        }
    }

    static void seed_spawned_npc(Trainer& trainer, vise::NativeHandle handle, std::string label) {
        std::lock_guard<std::mutex> lk(trainer.spawned_npcs_mutex_);
        trainer.spawned_npcs_.push_back(Trainer::TrackedNpc{handle, std::move(label)});
    }

    static std::size_t spawned_npc_count(const Trainer& trainer) {
        return trainer.spawned_npcs_snapshot().size();
    }

    static bool has_pending_npc_spawn(const Trainer& trainer) noexcept {
        return trainer.pending_npc_spawn_.phase != Trainer::NpcSpawnPhase::Idle;
    }

    static bool has_active_spawned_npc_anim(const Trainer& trainer) noexcept {
        return trainer.spawned_npc_anim_target_.valid() ||
               trainer.spawned_npc_anim_request_.phase != anims::AnimRequestPhase::Idle;
    }

    static void seed_pending_npc_outfit_strip(Trainer& trainer,
                                              vise::NativeHandle ped,
                                              uint32_t collection,
                                              uint64_t req_lo,
                                              uint32_t req_hi,
                                              std::string label) {
        trainer.pending_outfit_strip_.phase = Trainer::OutfitStripPhase::WaitingRequest;
        trainer.pending_outfit_strip_.collection = collection;
        trainer.pending_outfit_strip_.ped = ped;
        trainer.pending_outfit_strip_.target_is_spawned_npc = true;
        trainer.pending_outfit_strip_.label = std::move(label);
        trainer.pending_outfit_strip_.request_lo = req_lo;
        trainer.pending_outfit_strip_.request_hi = req_hi;
        trainer.pending_outfit_strip_.elapsed_sec = 0.0;
    }

    static bool has_pending_outfit_strip(const Trainer& trainer) noexcept {
        return trainer.pending_outfit_strip_.phase != Trainer::OutfitStripPhase::Idle;
    }

    static void seed_bookmark(Trainer& trainer, float x, float y, float z, std::string name) {
        std::lock_guard<std::mutex> lk(trainer.state_mutex_);
        (void)trainer.settings_store_.add_bookmark(x, y, z, 0.0f, std::move(name));
    }

    static bool remove_bookmark_at(Trainer& trainer, std::size_t idx) {
        std::lock_guard<std::mutex> lk(trainer.state_mutex_);
        return trainer.settings_store_.delete_bookmark(idx);
    }

    static void attach_vehicle_blip(Trainer& trainer, vise::NativeHandle veh) {
        trainer.last_spawned_veh_ = veh;
        trainer.attach_spawned_vehicle_blip(veh);
    }

    static void remove_vehicle_blip(Trainer& trainer, vise::NativeHandle veh) {
        trainer.remove_spawned_vehicle_blip(veh);
    }

    static std::size_t tracked_bookmark_blip_count(const Trainer& trainer) noexcept {
        return trainer.bookmark_blips_.size();
    }

    static std::size_t tracked_vehicle_blip_count(const Trainer& trainer) noexcept {
        return trainer.spawned_vehicle_blips_.size();
    }

    static void seed_noclip_landing_grace(Trainer& trainer,
                                          vise::NativeHandle ent,
                                          vise::NativeHandle ped,
                                          double grace_sec) noexcept {
        trainer.noclip_land_ent_ = ent;
        trainer.noclip_land_ped_ = ped;
        trainer.noclip_land_grace_sec_ = grace_sec;
    }

    static bool has_noclip_landing_grace(const Trainer& trainer) noexcept {
        return trainer.noclip_land_grace_sec_ > 0.0 ||
               trainer.noclip_land_ent_.valid() ||
               trainer.noclip_land_ped_.valid();
    }

    static int32_t freecam_handle(const Trainer& trainer) noexcept {
        return trainer.freecam_handle_;
    }

    static int32_t fp_cam_handle(const Trainer& trainer) noexcept {
        return trainer.fp_cam_handle_;
    }

    static void set_vehicle_cannon_enabled(Trainer& trainer, bool on) {
        std::lock_guard<std::mutex> lk(trainer.state_mutex_);
        trainer.weapon_.vehicle_cannon = on;
    }

    static uint64_t cannon_preloaded_model(const Trainer& trainer) noexcept {
        return trainer.cannon_preloaded_model_;
    }

    static void seed_dev_telemetry_sample(Trainer& trainer) {
        trainer.perf_profiler_.reset_all();
        trainer.perf_profiler_.record_tick_interval(1.0 / 60.0);
        trainer.perf_profiler_.record_game_frame(100u, 1.0);
        trainer.perf_profiler_.record_game_frame(160u, 2.0);
        trainer.perf_profiler_.record_section(PerfSection::TotalTick, 1.25);
        trainer.perf_profiler_.record_section(PerfSection::ActionQueue, 0.10);
        trainer.perf_profiler_.record_section(PerfSection::SelfAndCamera, 0.20);
        trainer.perf_profiler_.record_section(PerfSection::WorldAndPop, 0.30);
        trainer.perf_profiler_.record_section(PerfSection::VehicleAndWeapon, 0.40);
        trainer.perf_profiler_.record_section(PerfSection::MissionsAnimsHud, 0.15);
        trainer.perf_profiler_.record_section(PerfSection::ExtensionsBridge, 0.05);

        std::lock_guard<std::mutex> lk(trainer.state_mutex_);
        trainer.self_.god_mode = true;
        trainer.self_.fast_run_mult = 2.25f;
        trainer.self_.noclip = true;
        trainer.camera_.freecam = true;
        trainer.vehicle_.horn_boost = true;
        trainer.vehicle_.infinite_nitrous = true;
        trainer.weapon_.infinite_ammo = true;
        trainer.weapon_.vehicle_cannon = true;
        trainer.weapon_.airstrike_gun = true;
        trainer.pop_.ghost_town = true;
        trainer.pop_.keep_area_clear = true;
        trainer.world_.time_scale = 0.50f;
        trainer.sandbox_cfg_.tornado = true;
        trainer.sandbox_cfg_.black_hole = true;
        trainer.sandbox_cfg_.fire_trail = true;
    }

    static void apply_weapon_tick(Trainer& trainer, vise::NativeHandle ped, double dt) {
        trainer.apply_weapon_tick(ped, dt);
    }

    static void advance_cannon(Trainer& trainer, vise::NativeHandle ped, double dt) {
        trainer.advance_cannon_vehicle(ped, dt);
    }

    static double cannon_cooldown(const Trainer& trainer) noexcept {
        return trainer.cannon_shot_cooldown_sec_;
    }

    static int cannon_phase(const Trainer& trainer) noexcept {
        return static_cast<int>(trainer.pending_cannon_veh_.phase);
    }

    static bool cannon_queued(const Trainer& trainer) noexcept {
        return trainer.queued_cannon_shot_.valid;
    }

    static std::size_t cannon_shell_count(const Trainer& trainer) noexcept {
        return trainer.cannon_vehicles_.size();
    }

    static vise::NativeHandle cannon_shell_at(const Trainer& trainer, std::size_t index) {
        return trainer.cannon_vehicles_.at(index);
    }

    static void seed_cannon_waiting_model(Trainer& trainer, uint64_t model_hash) {
        trainer.pending_cannon_veh_ = {};
        trainer.pending_cannon_veh_.phase = Trainer::CannonVehiclePhase::WaitingModel;
        trainer.pending_cannon_veh_.model_hash = model_hash;
        trainer.pending_cannon_veh_.spawn_pos = {14.0f, 0.0f, 2.0f};
        trainer.pending_cannon_veh_.launch_dir = {0.0f, 1.0f, 0.0f};
        trainer.pending_cannon_veh_.spawn_heading = 0.0f;
        trainer.cannon_preloaded_model_ = model_hash;
        trainer.cannon_spawn_task_ = {};
        set_vehicle_cannon_enabled(trainer, true);
    }

    static void seed_cannon_settle(Trainer& trainer,
                                   std::deque<vise::NativeHandle> existing,
                                   vise::NativeHandle shell,
                                   vise::Vec3 launch_dir) {
        trainer.cannon_vehicles_ = std::move(existing);
        trainer.cannon_impulses_.clear();
        trainer.cannon_spawn_task_ = {};
        trainer.queued_cannon_shot_ = {};
        trainer.pending_cannon_veh_ = {};
        trainer.pending_cannon_veh_.phase = Trainer::CannonVehiclePhase::WaitingSettle;
        trainer.pending_cannon_veh_.vehicle = shell;
        trainer.pending_cannon_veh_.launch_dir = launch_dir;
        trainer.pending_cannon_veh_.made_room = false;
        trainer.pending_cannon_veh_.elapsed_sec = 0.2;
        set_vehicle_cannon_enabled(trainer, true);
    }
};

} // namespace vise_menu

namespace {

void test_noclip_safety_and_protagonist_reselect() {
    using namespace vise_menu;

    struct CallRec {
        uint64_t hash = 0u;
        uint32_t argc = 0u;
        std::array<uint64_t, 16> args{};
    };

    struct SafetyMock {
        vise::NativeHandle jason_ped{0x1101ULL, 0x2201ULL};
        vise::NativeHandle lucia_ped{0x1102ULL, 0x2202ULL};
        vise::NativeHandle temp_ped{0x1103ULL, 0x2203ULL};
        vise::NativeHandle active_ped{0x1101ULL, 0x2201ULL};
        vise::NativeHandle active_veh{};
        bool jason_exists = true;
        bool lucia_exists = true;
        bool temp_exists = false;
        bool veh_exists = false;
        int32_t ped_seat = -1;

        vise::Vec3 ped_pos{100.0f, 200.0f, 10.0f};
        float ped_heading = 1.25f;
        bool ground_probe_hit = false;
        float ground_z_offset = 0.0f;

        bool report_dead_flag = false;
        bool report_health = false;
        int32_t ped_health = 200;

        uint32_t player_char_hash = scarlett::kPersCharJason;
        uint32_t partner_char_hash = scarlett::kPersCharLucia;
        int32_t next_cam_id = 42;
        int32_t active_cam_id = -1;

        std::vector<CallRec> calls;

        static void log_fn(void*, vise_log_level_t, vise_str_view_t) {}
        static vise_status_t query_cap_fn(void*, vise_str_view_t, int32_t* out) {
            if (out) *out = 1;
            return VISE_OK;
        }
        static bool same_h(const vise_native_ctx_v1* nc, vise::NativeHandle h) noexcept {
            return nc->arg_count >= 2u && nc->args[0] == h.lo && nc->args[1] == h.hi;
        }
        static float unpack_f32(uint32_t bits) noexcept {
            float v = 0.0f;
            std::memcpy(&v, &bits, sizeof(v));
            return v;
        }

        static vise_status_t invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
            auto* st = static_cast<SafetyMock*>(ctx);
            CallRec rec{};
            rec.hash = hash;
            rec.argc = nc->arg_count;
            for (uint32_t i = 0u; i < nc->arg_count && i < rec.args.size(); ++i) {
                rec.args[i] = nc->args[i];
            }
            st->calls.push_back(rec);

            nc->return_count = 0u;
            auto ret_u64 = [&](uint64_t v) { nc->returns[0] = v; nc->return_count = 1u; };
            auto ret_handle = [&](vise::NativeHandle h) {
                nc->returns[0] = h.lo;
                nc->returns[1] = h.hi;
                nc->return_count = 2u;
            };
            auto ret_vec3 = [&](vise::Vec3 v) {
                uint32_t bx = 0u, by = 0u, bz = 0u;
                std::memcpy(&bx, &v.x, sizeof(bx));
                std::memcpy(&by, &v.y, sizeof(by));
                std::memcpy(&bz, &v.z, sizeof(bz));
                nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
                nc->returns[1] = static_cast<uint64_t>(bz);
                nc->return_count = 2u;
            };

            constexpr uint64_t kHashIsEntityDead = 0x18AFB44582A4E077ULL;

            if (hash == natives::hash::PLAYER_PED_ID || hash == natives::hash::GET_PLAYER_PED) {
                ret_handle(st->active_ped);
            } else if (hash == natives::hash::PLAYER_ID) {
                ret_u64(0u);
            } else if (hash == natives::hash::DOES_ENTITY_EXIST) {
                bool ok = false;
                if (same_h(nc, st->jason_ped)) ok = st->jason_exists;
                else if (same_h(nc, st->lucia_ped)) ok = st->lucia_exists;
                else if (same_h(nc, st->temp_ped)) ok = st->temp_exists;
                else if (st->active_veh.valid() && same_h(nc, st->active_veh)) ok = st->veh_exists;
                ret_u64(ok ? 1u : 0u);
            } else if (hash == natives::hash::GET_VEHICLE_PED_IS_USING) {
                ret_handle(st->veh_exists ? st->active_veh : vise::NativeHandle{});
            } else if (hash == natives::hash::GET_PED_IN_VEHICLE_SEAT) {
                if (st->veh_exists && nc->arg_count >= 3u &&
                    static_cast<int32_t>(nc->args[2]) == st->ped_seat) {
                    ret_handle(st->active_ped);
                } else {
                    ret_handle({});
                }
            } else if (hash == natives::hash::GET_ENTITY_COORDS) {
                ret_vec3(st->ped_pos);
            } else if (hash == natives::hash::GET_ENTITY_HEADING) {
                uint32_t bits = 0u;
                std::memcpy(&bits, &st->ped_heading, sizeof(bits));
                ret_u64(bits);
            } else if (hash == natives::hash::SET_ENTITY_COORDS_NO_OFFSET && nc->arg_count >= 4u) {
                st->ped_pos.x = unpack_f32(static_cast<uint32_t>(nc->args[2] & 0xFFFFFFFFu));
                st->ped_pos.y = unpack_f32(static_cast<uint32_t>(nc->args[2] >> 32u));
                st->ped_pos.z = unpack_f32(static_cast<uint32_t>(nc->args[3] & 0xFFFFFFFFu));
            } else if (hash == natives::hash::GET_GROUND_Z_AND_NORMAL) {
                if (st->ground_probe_hit && nc->arg_count >= 4u && nc->args[2] != 0u) {
                    auto* out_z = reinterpret_cast<float*>(static_cast<uintptr_t>(nc->args[2]));
                    *out_z = st->ped_pos.z + st->ground_z_offset;
                    ret_u64(1u);
                } else {
                    ret_u64(0u);
                }
            } else if (hash == natives::hash::GET_GAMEPLAY_CAM_COORD) {
                ret_vec3({st->ped_pos.x, st->ped_pos.y - 4.0f, st->ped_pos.z + 1.5f});
            } else if (hash == natives::hash::GET_GAMEPLAY_CAM_ROT) {
                ret_vec3({0.0f, 0.0f, 0.0f});
            } else if (hash == natives::hash::CREATE_CAMERA_WITH_PARAMS || hash == natives::hash::CREATE_CAMERA) {
                st->active_cam_id = st->next_cam_id++;
                ret_u64(static_cast<uint64_t>(st->active_cam_id));
            } else if (hash == natives::hash::DOES_CAM_EXIST) {
                const int32_t cam = (nc->arg_count >= 1u) ? static_cast<int32_t>(nc->args[0]) : -1;
                ret_u64((cam >= 0 && cam == st->active_cam_id) ? 1u : 0u);
            } else if (hash == natives::hash::DESTROY_CAM) {
                st->active_cam_id = -1;
            } else if (hash == kHashIsEntityDead) {
                ret_u64(st->report_dead_flag ? 1u : 0u);
            } else if (hash == natives::hash::GET_ENTITY_HEALTH) {
                if (st->report_health) {
                    ret_u64(static_cast<uint64_t>(static_cast<uint32_t>(st->ped_health)));
                }
            } else if (hash == natives::hash::GET_PLAYER_CHARACTER_HASH) {
                ret_u64(st->player_char_hash);
            } else if (hash == natives::hash::GET_PARTNER_PLAYER_CHARACTER_HASH) {
                ret_u64(st->partner_char_hash);
            } else if (hash == natives::hash::GET_PARTNER_PED) {
                ret_handle(st->partner_char_hash == scarlett::kPersCharLucia ? st->lucia_ped : st->jason_ped);
            } else if (hash == natives::hash::IS_PROTAGONIST_PED_READY_FOR_SWITCH) {
                ret_u64(1u);
            } else if (hash == natives::hash::GET_PLAYER_CHARACTER_SWAP_ACTIVE) {
                ret_u64(0u);
            } else if (hash == natives::hash::CHANGE_PLAYER_TO_PED && nc->arg_count >= 3u) {
                st->active_ped = {nc->args[1], nc->args[2]};
                if (st->active_ped.lo == st->lucia_ped.lo && st->active_ped.hi == st->lucia_ped.hi) {
                    st->player_char_hash = scarlett::kPersCharLucia;
                    st->partner_char_hash = scarlett::kPersCharJason;
                } else if (st->active_ped.lo == st->jason_ped.lo && st->active_ped.hi == st->jason_ped.hi) {
                    st->player_char_hash = scarlett::kPersCharJason;
                    st->partner_char_hash = scarlett::kPersCharLucia;
                }
                ret_u64(1u);
            } else if (hash == natives::hash::DELETE_PED && nc->arg_count >= 1u && nc->args[0] != 0u) {
                auto* p = reinterpret_cast<uint64_t*>(static_cast<uintptr_t>(nc->args[0]));
                if (p[0] == st->temp_ped.lo && p[1] == st->temp_ped.hi) {
                    st->temp_exists = false;
                }
                p[0] = 0u;
                p[1] = 0u;
            } else if (hash == natives::hash::GET_ENTITY_MODEL) {
                if (same_h(nc, st->jason_ped)) {
                    ret_u64(0x6B13B6B43F959856ULL);
                } else if (same_h(nc, st->lucia_ped)) {
                    ret_u64(natives::model_hash64("player_story001_00"));
                } else {
                    ret_u64(0xE16499EB1B7A6734ULL);
                }
            } else if (hash == natives::hash::IS_MODEL_VALID || hash == natives::hash::IS_MODEL_A_PED) {
                ret_u64(1u);
            }
            return VISE_OK;
        }
    };

    SafetyMock mock{};
    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = &SafetyMock::log_fn;
    host.query_capability = &SafetyMock::query_cap_fn;
    host.invoke_native = &SafetyMock::invoke_fn;

    auto find_row = [](const MenuPage& p, std::string_view label) -> const MenuRow* {
        for (const auto& r : p.rows) {
            if (r.label == label) return &r;
        }
        return nullptr;
    };

    auto count_calls = [&](uint64_t hash) -> std::size_t {
        std::size_t n = 0u;
        for (const auto& c : mock.calls) {
            if (c.hash == hash) ++n;
        }
        return n;
    };

    auto has_collision_enable = [&](vise::NativeHandle h) -> bool {
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_ENTITY_COLLISION &&
                c.argc >= 5u && c.args[0] == h.lo && c.args[1] == h.hi &&
                c.args[2] == 1u && c.args[3] == 1u && c.args[4] == 0u) {
                return true;
            }
        }
        return false;
    };

    auto has_unfreeze = [&](vise::NativeHandle h) -> bool {
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::FREEZE_ENTITY_POSITION &&
                c.argc >= 3u && c.args[0] == h.lo && c.args[1] == h.hi &&
                c.args[2] == 0u) {
                return true;
            }
        }
        return false;
    };

    auto has_invincible_set = [&](vise::NativeHandle h, bool enabled) -> bool {
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_ENTITY_INVINCIBLE &&
                c.argc >= 3u && c.args[0] == h.lo && c.args[1] == h.hi &&
                c.args[2] == (enabled ? 1u : 0u)) {
                return true;
            }
        }
        return false;
    };

    Trainer trainer;
    std::vector<std::string> toasts;
    trainer.set_toast_sink([&](std::string m) { toasts.push_back(std::move(m)); });
    trainer.attach_host(&host);
    trainer.on_script_tick(0.016);

    // 1. Repeated Noclip ON -> OFF -> ON -> OFF cycles:
    //    - NEVER invoke SET_ENTITY_COMPLETELY_DISABLE_COL (0xB7EC78A51FA7F137)
    //    - ALWAYS invoke SET_ENTITY_COLLISION(ent, true, true, false) + FREEZE_ENTITY_POSITION(ent, false)
    //      on exit AND across all 3 release reinforcement ticks.
    for (int cycle = 0; cycle < 3; ++cycle) {
        const MenuPage self_on = trainer.build_page("self");
        const MenuRow* r_noclip = find_row(self_on, "Noclip");
        CHECK(r_noclip != nullptr && r_noclip->bool_val == false);
        r_noclip->on_toggle(true);
        trainer.on_script_tick(0.016);
        trainer.on_script_tick(0.016);

        const MenuPage self_off = trainer.build_page("self");
        const MenuRow* r_noclip_off = find_row(self_off, "Noclip");
        CHECK(r_noclip_off != nullptr && r_noclip_off->bool_val == true);
        mock.calls.clear();
        r_noclip_off->on_toggle(false);

        // Exit tick + 3 reinforcement ticks = 4 consecutive ticks of collision + unfreeze restore.
        for (int t = 0; t < 4; ++t) {
            mock.calls.clear();
            trainer.on_script_tick(0.016);
            CHECK(count_calls(natives::hash::SET_ENTITY_COMPLETELY_DISABLE_COL) == 0u);
            CHECK(has_collision_enable(mock.jason_ped));
            CHECK(has_unfreeze(mock.jason_ped));
        }
    }

    // 2. Safe lift above an intersecting roof (GET_GROUND_Z_AND_NORMAL returning cur.z + 0.8m)
    //    BEFORE re-enabling collision!
    {
        mock.ped_pos = {100.0f, 200.0f, 10.0f};
        mock.ground_probe_hit = true;
        mock.ground_z_offset = 0.8f; // roof surface 0.8m above ped origin

        const MenuPage sp = trainer.build_page("self");
        find_row(sp, "Noclip")->on_toggle(true);
        trainer.on_script_tick(0.016);

        mock.calls.clear();
        find_row(trainer.build_page("self"), "Noclip")->on_toggle(false);
        trainer.on_script_tick(0.016);

        std::size_t lift_idx = mock.calls.size();
        std::size_t col_idx = mock.calls.size();
        float lifted_z = 0.0f;
        for (std::size_t i = 0u; i < mock.calls.size(); ++i) {
            const auto& c = mock.calls[i];
            if (lift_idx == mock.calls.size() &&
                c.hash == natives::hash::SET_ENTITY_COORDS_NO_OFFSET && c.argc >= 4u) {
                lift_idx = i;
                lifted_z = SafetyMock::unpack_f32(static_cast<uint32_t>(c.args[3] & 0xFFFFFFFFu));
            }
            if (col_idx == mock.calls.size() &&
                c.hash == natives::hash::SET_ENTITY_COLLISION &&
                c.argc >= 5u && c.args[2] == 1u && c.args[3] == 1u && c.args[4] == 0u) {
                col_idx = i;
            }
        }
        CHECK(lift_idx < col_idx);
        CHECK(approx_eq(lifted_z, 10.0f + 0.8f + 1.05f, 0.01f));
        CHECK(count_calls(natives::hash::SET_ENTITY_COMPLETELY_DISABLE_COL) == 0u);
        mock.ground_probe_hit = false;
    }

    // 3. Landing invincibility grace period (4.0s):
    //    - Cleared after 4.0s when God Mode is OFF.
    //    - Preserved when God Mode is ON.
    {
        // 3a. God Mode OFF
        find_row(trainer.build_page("self"), "Noclip")->on_toggle(true);
        trainer.on_script_tick(0.016);
        find_row(trainer.build_page("self"), "Noclip")->on_toggle(false);
        trainer.on_script_tick(0.016); // starts 4.0s grace

        mock.calls.clear();
        for (int i = 0; i < 10; ++i) { // 2.5s elapsed
            trainer.on_script_tick(0.25);
        }
        CHECK(!has_invincible_set(mock.jason_ped, false));

        for (int i = 0; i < 8; ++i) { // 4.5s total -> grace expired
            trainer.on_script_tick(0.25);
        }
        CHECK(has_invincible_set(mock.jason_ped, false));

        // 3b. God Mode ON -> landing grace expiry must NOT strip invincibility
        find_row(trainer.build_page("self"), "God Mode")->on_toggle(true);
        trainer.on_script_tick(0.016);
        find_row(trainer.build_page("self"), "Noclip")->on_toggle(true);
        trainer.on_script_tick(0.016);
        find_row(trainer.build_page("self"), "Noclip")->on_toggle(false);
        trainer.on_script_tick(0.016);

        mock.calls.clear();
        for (int i = 0; i < 20; ++i) { // 5.0s elapsed
            trainer.on_script_tick(0.25);
        }
        CHECK(!has_invincible_set(mock.jason_ped, false));

        // Turn God Mode back off cleanly
        find_row(trainer.build_page("self"), "God Mode")->on_toggle(false);
        trainer.on_script_tick(0.016);
    }

    // 4. Mutual exclusion between Noclip and Freecam:
    //    - Enabling Noclip cleanly turns off Freecam.
    //    - Enabling Freecam cleanly turns off Noclip without fighting over FREEZE_ENTITY_POSITION.
    {
        find_row(trainer.build_page("camera"), "Freecam")->on_toggle(true);
        trainer.on_script_tick(0.016);
        CHECK(trainer.is_freecam_active());
        CHECK(mock.active_cam_id >= 0);

        // Turn Noclip ON while Freecam is ON -> Freecam turns OFF cleanly
        find_row(trainer.build_page("self"), "Noclip")->on_toggle(true);
        trainer.on_script_tick(0.016);
        CHECK(!trainer.is_freecam_active());
        CHECK(mock.active_cam_id == -1);
        CHECK(find_row(trainer.build_page("self"), "Noclip")->bool_val == true);

        // Turn Freecam ON while Noclip is ON -> Noclip turns OFF cleanly & no freeze tug-of-war
        mock.calls.clear();
        find_row(trainer.build_page("camera_freecam"), "Free-Cam / Photo Mode")->on_toggle(true);
        trainer.on_script_tick(0.016);
        CHECK(trainer.is_freecam_active());
        CHECK(find_row(trainer.build_page("self"), "Noclip")->bool_val == false);
        CHECK(has_collision_enable(mock.jason_ped));

        // Next tick: Freecam holds freeze, Noclip must NOT call FREEZE_ENTITY_POSITION(false)
        mock.calls.clear();
        trainer.on_script_tick(0.016);
        CHECK(!has_unfreeze(mock.jason_ped));

        // Turn Freecam OFF cleanly
        find_row(trainer.build_page("camera"), "Freecam")->on_toggle(false);
        trainer.on_script_tick(0.016);
        CHECK(!trainer.is_freecam_active());
    }

    // 5. Player death while in Noclip cleanly disables Noclip and restores collision/freeze:
    {
        // 5a. Via IS_ENTITY_DEAD == true
        toasts.clear();
        find_row(trainer.build_page("self"), "Noclip")->on_toggle(true);
        trainer.on_script_tick(0.016);
        CHECK(find_row(trainer.build_page("self"), "Noclip")->bool_val == true);

        mock.calls.clear();
        mock.report_dead_flag = true;
        trainer.on_script_tick(0.016);
        CHECK(find_row(trainer.build_page("self"), "Noclip")->bool_val == false);
        CHECK(has_collision_enable(mock.jason_ped));
        CHECK(has_unfreeze(mock.jason_ped));
        CHECK(has_invincible_set(mock.jason_ped, false));
        mock.report_dead_flag = false;

        // 5b. Via GET_ENTITY_HEALTH <= 0
        find_row(trainer.build_page("self"), "Noclip")->on_toggle(true);
        trainer.on_script_tick(0.016);
        CHECK(find_row(trainer.build_page("self"), "Noclip")->bool_val == true);

        mock.calls.clear();
        mock.report_health = true;
        mock.ped_health = 0;
        trainer.on_script_tick(0.016);
        CHECK(find_row(trainer.build_page("self"), "Noclip")->bool_val == false);
        CHECK(has_collision_enable(mock.jason_ped));
        CHECK(has_unfreeze(mock.jason_ped));
        mock.report_health = false;
        mock.ped_health = 200;
    }

    // 6. Protagonist catalog re-selection restores original_protagonist_ped_ instantaneously
    //    (including vehicle seat warp + temp ped deletion + ZERO duplicate REQUEST_MODEL calls),
    //    and selecting the other story protagonist while not morphed routes via Path A!
    {
        mock.active_ped = mock.temp_ped;
        mock.temp_exists = true;
        mock.active_veh = {0x9001ULL, 0x9002ULL};
        mock.veh_exists = true;
        mock.ped_seat = -1;
        TrainerTestAccess::seed_morphed_state(
            trainer,
            mock.jason_ped,
            0x6B13B6B43F959856ULL,
            scarlett::kPersCharJason,
            mock.temp_ped);

        toasts.clear();
        mock.calls.clear();
        trainer.change_player_model_hash(0x6B13B6B43F959856ULL, "player_story000_00");
        trainer.on_script_tick(0.016);

        CHECK(count_calls(natives::hash::REQUEST_MODEL) == 0u);
        CHECK(mock.active_ped.lo == mock.jason_ped.lo && mock.active_ped.hi == mock.jason_ped.hi);
        CHECK(!mock.temp_exists);
        CHECK(!TrainerTestAccess::is_original_hidden(trainer));
        CHECK(TrainerTestAccess::temp_ped_count(trainer) == 0u);
        CHECK(count_calls(natives::hash::SET_ENTITY_VISIBLE_REAL) >= 1u);
        CHECK(has_collision_enable(mock.jason_ped));
        CHECK(has_unfreeze(mock.jason_ped));
        CHECK(count_calls(natives::hash::CHANGE_PLAYER_TO_PED) == 1u);
        CHECK(count_calls(natives::hash::TASK_WARP_PED_INTO_VEHICLE) == 1u);
        CHECK(count_calls(natives::hash::DELETE_PED) == 1u);
        CHECK(!toasts.empty() && toasts.back() == "Restored Jason");

        // Now NOT morphed and playing as Jason: picking player_story000_00 reports already playing (no REQUEST_MODEL).
        mock.veh_exists = false;
        toasts.clear();
        mock.calls.clear();
        trainer.change_player_model_hash(0x6B13B6B43F959856ULL, "player_story000_00");
        trainer.on_script_tick(0.016);
        CHECK(count_calls(natives::hash::REQUEST_MODEL) == 0u);
        CHECK(!toasts.empty() && toasts.back() == "Already playing as Jason");

        // Now NOT morphed and playing as Jason: picking player_story001_00 (Lucia) routes cleanly via Path A swap!
        toasts.clear();
        mock.calls.clear();
        trainer.change_player_model_hash(natives::model_hash64("player_story001_00"), "player_story001_00");
        trainer.on_script_tick(0.016);
        CHECK(count_calls(natives::hash::REQUEST_MODEL) == 0u);
        CHECK(count_calls(natives::hash::CHANGE_PLAYER_TO_PED) == 1u);
        CHECK(mock.active_ped.lo == mock.lucia_ped.lo && mock.active_ped.hi == mock.lucia_ped.hi);
    }

    trainer.shutdown_restore();
    trainer.detach_host();
}

void test_wave8_opt_in_hotkeys_and_ped_quick_picks() {
    using namespace vise_menu;

    // 1. Default quick hotkeys are 0 (Off) -> zero collision with Kerosene F5/F6/F7/F8/F11 or vise-mnk F2.
    {
        const TrainerPreferences def{};
        CHECK(def.noclip_hotkey_vk == 0);
        CHECK(def.freecam_hotkey_vk == 0);
        CHECK(def.waypoint_tp_hotkey_vk == 0);
        CHECK(def.heal_hotkey_vk == 0);
        CHECK(std::string(quick_hotkey_vk_label(0)) == "Off");
        CHECK(std::string(quick_hotkey_vk_label(0x78)) == "F9");
        CHECK(std::string(quick_hotkey_vk_label(0x65)) == "Num 5");
        CHECK(!is_valid_quick_hotkey_vk(0x71)); // VK_F2 disallowed
        CHECK(!is_valid_quick_hotkey_vk(0x41)); // 'A' disallowed
        CHECK(sanitize_quick_hotkey_vk(0x71) == 0);
        CHECK(sanitize_quick_hotkey_vk(-1) == 0);
        CHECK(sanitize_quick_hotkey_vk(9999) == 0);
        CHECK(sanitize_quick_hotkey_vk(0x78) == 0x78);
    }

    // 2. MenuSettingsStore backward-compatible JSON load (old JSON without hotkey fields)
    //    AND round-trip save/load with non-zero hotkey VKs + invalid VK sanitization.
    {
        std::error_code ec;
        const auto stamp = static_cast<unsigned long long>(
            std::chrono::steady_clock::now().time_since_epoch().count());
        const std::filesystem::path temp_root =
            std::filesystem::temp_directory_path(ec) /
            ("vise_menu_hotkeys_test_" + std::to_string(stamp));
        std::filesystem::create_directories(temp_root, ec);
        CHECK(!ec && std::filesystem::exists(temp_root));

        const std::filesystem::path legacy_file = temp_root / L"legacy-settings.json";
        {
            const std::string legacy_json =
                "{\n"
                "  \"version\": 1,\n"
                "  \"ui\": { \"theme\": 1, \"toggle_vk\": 115 },\n"
                "  \"tuning\": {\n"
                "    \"speedometer_enabled\": true,\n"
                "    \"noclip_speed\": 50.0,\n"
                "    \"freecam_speed\": 40.0,\n"
                "    \"save_toggles\": true,\n"
                "    \"godmode\": true\n"
                "  },\n"
                "  \"bookmarks\": []\n"
                "}\n";
            std::ofstream ofs(legacy_file, std::ios::binary | std::ios::trunc);
            ofs.write(legacy_json.data(), static_cast<std::streamsize>(legacy_json.size()));
        }

        MenuSettingsStore legacy_store(legacy_file);
        CHECK(legacy_store.load());
        CHECK(legacy_store.data().prefs.godmode == true);
        CHECK(legacy_store.data().prefs.noclip_hotkey_vk == 0);
        CHECK(legacy_store.data().prefs.freecam_hotkey_vk == 0);
        CHECK(legacy_store.data().prefs.waypoint_tp_hotkey_vk == 0);
        CHECK(legacy_store.data().prefs.heal_hotkey_vk == 0);

        // Round-trip save & load with valid non-zero quick hotkeys
        const std::filesystem::path rt_file = temp_root / L"roundtrip-settings.json";
        MenuSettingsStore rt_store(rt_file);
        MenuProfileData prof{};
        prof.prefs.noclip_hotkey_vk = 0x78;      // F9
        prof.prefs.freecam_hotkey_vk = 0x79;     // F10
        prof.prefs.waypoint_tp_hotkey_vk = 0x67; // Num 7
        prof.prefs.heal_hotkey_vk = 0x69;        // Num 9
        rt_store.set_data(prof);
        CHECK(rt_store.save());

        MenuSettingsStore rt_loaded(rt_file);
        CHECK(rt_loaded.load());
        CHECK(rt_loaded.data().prefs.noclip_hotkey_vk == 0x78);
        CHECK(rt_loaded.data().prefs.freecam_hotkey_vk == 0x79);
        CHECK(rt_loaded.data().prefs.waypoint_tp_hotkey_vk == 0x67);
        CHECK(rt_loaded.data().prefs.heal_hotkey_vk == 0x69);

        // Invalid VK codes in JSON must sanitize cleanly to 0 (Off)
        const std::filesystem::path bad_vk_file = temp_root / L"bad-vk-settings.json";
        {
            const std::string bad_json =
                "{\n"
                "  \"version\": 1,\n"
                "  \"ui\": { \"theme\": 0 },\n"
                "  \"tuning\": {\n"
                "    \"noclip_hotkey_vk\": 113,\n"       // VK_F2 (vise-mnk) -> invalid
                "    \"freecam_hotkey_vk\": 65,\n"       // 'A' -> invalid
                "    \"waypoint_tp_hotkey_vk\": -42,\n"  // negative -> invalid
                "    \"heal_hotkey_vk\": 9999\n"         // out of range -> invalid
                "  }\n"
                "}\n";
            std::ofstream ofs(bad_vk_file, std::ios::binary | std::ios::trunc);
            ofs.write(bad_json.data(), static_cast<std::streamsize>(bad_json.size()));
        }
        MenuSettingsStore bad_store(bad_vk_file);
        CHECK(bad_store.load());
        CHECK(bad_store.data().prefs.noclip_hotkey_vk == 0);
        CHECK(bad_store.data().prefs.freecam_hotkey_vk == 0);
        CHECK(bad_store.data().prefs.waypoint_tp_hotkey_vk == 0);
        CHECK(bad_store.data().prefs.heal_hotkey_vk == 0);

        // Settings page selectors auto-save to disk and Teleport page reflects bound waypoint key
        Trainer settings_trainer;
        const std::filesystem::path trainer_file = temp_root / L"trainer-hotkeys.json";
        settings_trainer.set_settings_file_path(trainer_file);
        (void)settings_trainer.load_settings();

        auto find_row = [](const MenuPage& page, const char* label) -> const MenuRow* {
            for (const auto& r : page.rows) {
                if (r.label == label) return &r;
            }
            return nullptr;
        };

        const MenuPage tp_default = settings_trainer.build_page("teleport");
        const MenuRow* wp_row_def = find_row(tp_default, "Teleport to Waypoint");
        CHECK(wp_row_def != nullptr && wp_row_def->right_text == "TP");

        const MenuPage sp = settings_trainer.build_page("settings");
        const MenuRow* nc_row = find_row(sp, "Noclip Quick Hotkey");
        const MenuRow* fc_row = find_row(sp, "Freecam Quick Hotkey");
        const MenuRow* wp_row = find_row(sp, "Waypoint TP Quick Hotkey");
        const MenuRow* hl_row = find_row(sp, "Heal & Repair Quick Hotkey");
        CHECK(nc_row != nullptr && nc_row->choice_index == 0);
        CHECK(fc_row != nullptr && fc_row->choice_index == 0);
        CHECK(wp_row != nullptr && wp_row->choice_index == 0);
        CHECK(hl_row != nullptr && hl_row->choice_index == 0);

        nc_row->on_choice(quick_hotkey_vk_to_index(0x78)); // F9
        fc_row->on_choice(quick_hotkey_vk_to_index(0x79)); // F10
        wp_row->on_choice(quick_hotkey_vk_to_index(0x7B)); // F12
        hl_row->on_choice(quick_hotkey_vk_to_index(0x63)); // Num 3

        const MenuPage tp_bound = settings_trainer.build_page("teleport");
        const MenuRow* wp_row_bound = find_row(tp_bound, "Teleport to Waypoint");
        CHECK(wp_row_bound != nullptr && wp_row_bound->right_text == "F12");

        // Reload into a fresh Trainer and verify persistence
        Trainer reloaded_trainer;
        reloaded_trainer.set_settings_file_path(trainer_file);
        (void)reloaded_trainer.load_settings();
        const QuickHotkeyBindings loaded_hk = reloaded_trainer.quick_hotkeys();
        CHECK(loaded_hk.noclip_vk == 0x78);
        CHECK(loaded_hk.freecam_vk == 0x79);
        CHECK(loaded_hk.waypoint_tp_vk == 0x7B);
        CHECK(loaded_hk.heal_vk == 0x63);

        // Reset to defaults clears all 4 quick hotkeys back to 0 (Off)
        reloaded_trainer.reset_settings_to_defaults();
        const QuickHotkeyBindings reset_hk = reloaded_trainer.quick_hotkeys();
        CHECK(reset_hk.noclip_vk == 0);
        CHECK(reset_hk.freecam_vk == 0);
        CHECK(reset_hk.waypoint_tp_vk == 0);
        CHECK(reset_hk.heal_vk == 0);

        std::filesystem::remove_all(temp_root, ec);
    }

    // 3. Quick-Pick Ped Favorites: every hash resolves cleanly in ped_catalog::find_ped_catalog_entry
    //    and matches both model_name and MM3-64 hash; UI exposes Quick Picks submenu cleanly.
    {
        CHECK(!kPedQuickPicks.empty());
        std::size_t animal_count = 0u;
        std::size_t service_count = 0u;
        std::unordered_set<uint64_t> seen_hashes;
        for (const auto& pick : kPedQuickPicks) {
            CHECK(pick.display_name != nullptr && pick.display_name[0] != '\0');
            CHECK(pick.model_name != nullptr && pick.model_name[0] != '\0');
            CHECK(pick.badge != nullptr && pick.badge[0] != '\0');
            CHECK(pick.model_hash64 != 0u);
            CHECK(seen_hashes.insert(pick.model_hash64).second);
            CHECK(natives::model_hash64(pick.model_name) == pick.model_hash64);

            const ped_catalog::PedCatalogEntry* found =
                ped_catalog::find_ped_catalog_entry(pick.model_hash64);
            CHECK(found != nullptr);
            if (found != nullptr) {
                CHECK(std::string(found->name) == pick.model_name);
            }
            if (pick.is_animal) {
                ++animal_count;
            } else {
                ++service_count;
            }
        }
        CHECK(animal_count >= 10u);
        CHECK(service_count >= 6u);

        Trainer ped_trainer;
        const MenuPage mc = ped_trainer.build_page("model_changer");
        bool found_quick_submenu = false;
        for (const auto& r : mc.rows) {
            if (r.kind == RowKind::Submenu && r.target_menu == "model_quick_picks") {
                found_quick_submenu = true;
                break;
            }
        }
        CHECK(found_quick_submenu);

        const MenuPage qp = ped_trainer.build_page("model_quick_picks");
        CHECK(qp.searchable);
        for (const auto& pick : kPedQuickPicks) {
            bool found_row = false;
            for (const auto& r : qp.rows) {
                if (r.kind == RowKind::Action && r.label == pick.display_name) {
                    found_row = true;
                    break;
                }
            }
            CHECK(found_row);
        }
    }

    // 4. Hotkey trigger helpers & edge-triggered polling under mock host
    //    (Noclip toggle, Freecam mutual exclusion, Heal & Vehicle Repair, suppression guards).
    {
        struct CallRec {
            uint64_t hash = 0u;
            uint32_t argc = 0u;
            std::array<uint64_t, 8> args{};
        };

        struct HotkeyMock {
            vise::NativeHandle player_ped{0x3101ULL, 0x4101ULL};
            vise::NativeHandle player_veh{0x5101ULL, 0x6101ULL};
            bool in_vehicle = false;
            int32_t active_cam_id = -1;
            int32_t next_cam_id = 77;
            std::vector<CallRec> calls;

            static void log_fn(void*, vise_log_level_t, vise_str_view_t) {}
            static vise_status_t query_cap_fn(void*, vise_str_view_t, int32_t* out) {
                if (out) *out = 1;
                return VISE_OK;
            }
            static bool same_h(const vise_native_ctx_v1* nc, vise::NativeHandle h) noexcept {
                return nc->arg_count >= 2u && nc->args[0] == h.lo && nc->args[1] == h.hi;
            }
            static vise_status_t invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
                auto* st = static_cast<HotkeyMock*>(ctx);
                CallRec rec{};
                rec.hash = hash;
                rec.argc = nc->arg_count;
                for (uint32_t i = 0u; i < nc->arg_count && i < rec.args.size(); ++i) {
                    rec.args[i] = nc->args[i];
                }
                st->calls.push_back(rec);

                nc->return_count = 0u;
                auto ret_u64 = [&](uint64_t v) { nc->returns[0] = v; nc->return_count = 1u; };
                auto ret_handle = [&](vise::NativeHandle h) {
                    nc->returns[0] = h.lo;
                    nc->returns[1] = h.hi;
                    nc->return_count = 2u;
                };
                auto ret_vec3 = [&](vise::Vec3 v) {
                    uint32_t bx = 0u, by = 0u, bz = 0u;
                    std::memcpy(&bx, &v.x, sizeof(bx));
                    std::memcpy(&by, &v.y, sizeof(by));
                    std::memcpy(&bz, &v.z, sizeof(bz));
                    nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
                    nc->returns[1] = static_cast<uint64_t>(bz);
                    nc->return_count = 2u;
                };

                if (hash == natives::hash::PLAYER_PED_ID || hash == natives::hash::GET_PLAYER_PED) {
                    ret_handle(st->player_ped);
                } else if (hash == natives::hash::PLAYER_ID) {
                    ret_u64(0u);
                } else if (hash == natives::hash::DOES_ENTITY_EXIST) {
                    const bool ok = same_h(nc, st->player_ped) ||
                                    (st->in_vehicle && same_h(nc, st->player_veh));
                    ret_u64(ok ? 1u : 0u);
                } else if (hash == natives::hash::GET_VEHICLE_PED_IS_USING) {
                    ret_handle(st->in_vehicle ? st->player_veh : vise::NativeHandle{});
                } else if (hash == natives::hash::GET_ENTITY_COORDS ||
                           hash == natives::hash::GET_GAMEPLAY_CAM_COORD ||
                           hash == natives::hash::GET_GAMEPLAY_CAM_ROT) {
                    ret_vec3({10.0f, 20.0f, 30.0f});
                } else if (hash == natives::hash::GET_PED_MAX_HEALTH) {
                    ret_u64(250u);
                } else if (hash == natives::hash::CREATE_CAMERA_WITH_PARAMS || hash == natives::hash::CREATE_CAMERA) {
                    st->active_cam_id = st->next_cam_id++;
                    ret_u64(static_cast<uint64_t>(st->active_cam_id));
                } else if (hash == natives::hash::DOES_CAM_EXIST) {
                    const int32_t cid = nc->arg_count >= 1u ? static_cast<int32_t>(nc->args[0]) : -1;
                    ret_u64((st->active_cam_id >= 0 && cid == st->active_cam_id) ? 1u : 0u);
                } else if (hash == natives::hash::DESTROY_CAM) {
                    st->active_cam_id = -1;
                } else if (hash == natives::hash::GET_GAMEPLAY_CAM_FOV) {
                    uint32_t bits = 0u;
                    const float fov = 60.0f;
                    std::memcpy(&bits, &fov, sizeof(bits));
                    ret_u64(bits);
                }
                return VISE_OK;
            }
        };

        HotkeyMock mock{};
        vise_host_api_v1 host{};
        host.size = sizeof(host);
        host.abi_major = VISE_ABI_MAJOR;
        host.abi_minor = VISE_ABI_MINOR;
        host.ctx = &mock;
        host.log = &HotkeyMock::log_fn;
        host.query_capability = &HotkeyMock::query_cap_fn;
        host.invoke_native = &HotkeyMock::invoke_fn;

        Trainer trainer;
        std::vector<std::string> toasts;
        trainer.set_toast_sink([&](std::string msg) { toasts.push_back(std::move(msg)); });
        trainer.attach_host(&host);
        trainer.on_script_tick(0.016);

        auto find_row = [](const MenuPage& page, const char* label) -> const MenuRow* {
            for (const auto& r : page.rows) {
                if (r.label == label) return &r;
            }
            return nullptr;
        };
        auto count_calls = [&](uint64_t hash) -> std::size_t {
            std::size_t n = 0u;
            for (const auto& c : mock.calls) {
                if (c.hash == hash) ++n;
            }
            return n;
        };

        // 4a. Unfocused (!foreground) or suppressed (TextInput/Search active) MUST NOT trigger hotkeys,
        //     and holding the key across the transition back to active MUST NOT spuriously fire!
        toasts.clear();
        TrainerTestAccess::poll_quick_hotkeys(trainer, /*fg=*/false, /*suppressed=*/false, true, false, false, false);
        TrainerTestAccess::poll_quick_hotkeys(trainer, /*fg=*/true,  /*suppressed=*/false, true, false, false, false);
        trainer.on_script_tick(0.016);
        CHECK(find_row(trainer.build_page("self"), "Noclip")->bool_val == false);
        CHECK(toasts.empty());

        TrainerTestAccess::poll_quick_hotkeys(trainer, /*fg=*/true, /*suppressed=*/false, false, false, false, false);
        TrainerTestAccess::poll_quick_hotkeys(trainer, /*fg=*/true, /*suppressed=*/true,  true, false, false, false);
        TrainerTestAccess::poll_quick_hotkeys(trainer, /*fg=*/true, /*suppressed=*/false, true, false, false, false);
        trainer.on_script_tick(0.016);
        CHECK(find_row(trainer.build_page("self"), "Noclip")->bool_val == false);
        CHECK(toasts.empty());

        // Release all keys
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, false);

        // 4b. Edge-triggered Noclip toggle ON (held for 2 ticks -> fires once)
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, true, false, false, false);
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, true, false, false, false);
        trainer.on_script_tick(0.016);
        CHECK(find_row(trainer.build_page("self"), "Noclip")->bool_val == true);
        CHECK(toasts.size() == 1u && toasts.back().find("Noclip ON") != std::string::npos);

        // Release Noclip key, then press Freecam hotkey -> mutual exclusion disables Noclip & enables Freecam
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, false);
        toasts.clear();
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, true, false, false);
        trainer.on_script_tick(0.016);
        CHECK(trainer.is_freecam_active());
        CHECK(find_row(trainer.build_page("self"), "Noclip")->bool_val == false);
        CHECK(mock.active_cam_id >= 0);
        CHECK(!toasts.empty() && toasts.back().find("Freecam ON (Noclip disabled)") != std::string::npos);

        // Release Freecam key, then press Noclip hotkey -> mutual exclusion disables Freecam & enables Noclip
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, false);
        toasts.clear();
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, true, false, false, false);
        trainer.on_script_tick(0.016);
        CHECK(!trainer.is_freecam_active());
        CHECK(mock.active_cam_id == -1);
        CHECK(find_row(trainer.build_page("self"), "Noclip")->bool_val == true);
        CHECK(!toasts.empty() && toasts.back().find("Noclip ON (Freecam disabled)") != std::string::npos);

        // Release & press Noclip hotkey again -> Noclip OFF + clean unfreeze/collision restore
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, false);
        mock.calls.clear();
        toasts.clear();
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, true, false, false, false);
        trainer.on_script_tick(0.016);
        CHECK(find_row(trainer.build_page("self"), "Noclip")->bool_val == false);
        CHECK(count_calls(natives::hash::SET_ENTITY_COLLISION) >= 1u);
        CHECK(!toasts.empty() && toasts.back() == "Noclip OFF");

        // 4c. Heal & Repair hotkey on foot (heals ped + 6-zone armor, no vehicle repair)
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, false);
        mock.in_vehicle = false;
        mock.calls.clear();
        toasts.clear();
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, true);
        trainer.on_script_tick(0.016);
        CHECK(count_calls(natives::hash::SET_ENTITY_HEALTH) == 1u);
        CHECK(count_calls(natives::hash::FORCE_SET_PED_ARMOUR_ON_BODY_PART) == 6u);
        CHECK(count_calls(natives::hash::SET_VEHICLE_FIXED) == 0u);
        CHECK(!toasts.empty() && toasts.back() == "Health & 6-Zone Armor refilled");

        // 4d. Heal & Repair hotkey inside vehicle (heals ped + 6-zone armor + full vehicle repair!)
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, false);
        mock.in_vehicle = true;
        mock.calls.clear();
        toasts.clear();
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, true);
        trainer.on_script_tick(0.016);
        CHECK(count_calls(natives::hash::SET_ENTITY_HEALTH) == 1u);
        CHECK(count_calls(natives::hash::FORCE_SET_PED_ARMOUR_ON_BODY_PART) == 6u);
        CHECK(count_calls(natives::hash::SET_VEHICLE_FIXED) == 1u);
        CHECK(count_calls(natives::hash::SET_VEHICLE_ENGINE_HEALTH) == 1u);
        CHECK(count_calls(natives::hash::SET_VEHICLE_BODY_HEALTH) == 1u);
        CHECK(count_calls(natives::hash::SET_VEHICLE_PETROL_TANK_HEALTH) == 1u);
        CHECK(!toasts.empty() && toasts.back() == "Healed, Armor refilled & Vehicle repaired");

        // 4e. Waypoint TP hotkey fires cleanly
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, false);
        mock.calls.clear();
        toasts.clear();
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, true, false);
        trainer.on_script_tick(0.016);
        CHECK(count_calls(natives::hash::IS_WAYPOINT_ACTIVE) >= 1u || !toasts.empty());

        trainer.shutdown_restore();
        trainer.detach_host();
    }
}

void test_wave9_firstperson_clear_area_and_weapon_loadouts() {
    using namespace vise_menu;

    auto find_row = [](const MenuPage& page, const char* label) -> const MenuRow* {
        for (const auto& r : page.rows) {
            if (r.label == label) return &r;
        }
        return nullptr;
    };

    // 1. First-Person View sanitizers, scripted eye-cam lifecycle, ped death & vehicle pause,
    //    mutual exclusion with Freecam, and clean restore on OFF / shutdown_restore().
    {
        CHECK(approx_eq(sanitize_first_person_fov(std::numeric_limits<float>::quiet_NaN()), 75.0f));
        CHECK(approx_eq(sanitize_first_person_fov(10.0f), kMinFirstPersonFovDeg));
        CHECK(approx_eq(sanitize_first_person_fov(160.0f), kMaxFirstPersonFovDeg));
        CHECK(approx_eq(sanitize_first_person_forward(std::numeric_limits<float>::infinity()), 0.16f));
        CHECK(approx_eq(sanitize_first_person_forward(-5.0f), kMinFirstPersonForwardOffset));
        CHECK(approx_eq(sanitize_first_person_forward(5.0f), kMaxFirstPersonForwardOffset));
        CHECK(approx_eq(sanitize_first_person_height(std::numeric_limits<float>::quiet_NaN()), 0.06f));
        CHECK(approx_eq(sanitize_first_person_height(-2.0f), kMinFirstPersonHeightOffset));
        CHECK(approx_eq(sanitize_first_person_height(2.0f), kMaxFirstPersonHeightOffset));

        struct CallRec {
            uint64_t hash = 0u;
            uint32_t argc = 0u;
            std::array<uint64_t, 8> args{};
        };

        struct FpMock {
            vise::NativeHandle player_ped{0xA101ULL, 0xB101ULL};
            vise::NativeHandle player_veh{0xA202ULL, 0xB202ULL};
            bool ped_dead = false;
            bool in_vehicle = false;
            int32_t next_cam_id = 300;
            std::unordered_set<int32_t> live_cams;
            bool rendering_script_cams = false;
            std::vector<CallRec> calls;

            static void log_fn(void*, vise_log_level_t, vise_str_view_t) {}
            static vise_status_t query_cap_fn(void*, vise_str_view_t, int32_t* out) {
                if (out) *out = 1;
                return VISE_OK;
            }
            static bool same_h(const vise_native_ctx_v1* nc, vise::NativeHandle h) noexcept {
                return nc->arg_count >= 2u && nc->args[0] == h.lo && nc->args[1] == h.hi;
            }
            static vise_status_t invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
                auto* st = static_cast<FpMock*>(ctx);
                CallRec rec{};
                rec.hash = hash;
                rec.argc = nc->arg_count;
                for (uint32_t i = 0u; i < nc->arg_count && i < rec.args.size(); ++i) {
                    rec.args[i] = nc->args[i];
                }
                st->calls.push_back(rec);

                nc->return_count = 0u;
                auto ret_u64 = [&](uint64_t v) { nc->returns[0] = v; nc->return_count = 1u; };
                auto ret_handle = [&](vise::NativeHandle h) {
                    nc->returns[0] = h.lo;
                    nc->returns[1] = h.hi;
                    nc->return_count = 2u;
                };
                auto ret_vec3 = [&](vise::Vec3 v) {
                    uint32_t bx = 0u, by = 0u, bz = 0u;
                    std::memcpy(&bx, &v.x, sizeof(bx));
                    std::memcpy(&by, &v.y, sizeof(by));
                    std::memcpy(&bz, &v.z, sizeof(bz));
                    nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
                    nc->returns[1] = static_cast<uint64_t>(bz);
                    nc->return_count = 2u;
                };

                if (hash == natives::hash::PLAYER_PED_ID || hash == natives::hash::GET_PLAYER_PED) {
                    ret_handle(st->player_ped);
                } else if (hash == natives::hash::PLAYER_ID) {
                    ret_u64(0u);
                } else if (hash == natives::hash::DOES_ENTITY_EXIST) {
                    const bool ok = same_h(nc, st->player_ped) ||
                                    (st->in_vehicle && same_h(nc, st->player_veh));
                    ret_u64(ok ? 1u : 0u);
                } else if (hash == natives::hash::IS_ENTITY_DEAD) {
                    ret_u64(st->ped_dead ? 1u : 0u);
                } else if (hash == natives::hash::GET_VEHICLE_PED_IS_USING) {
                    ret_handle(st->in_vehicle ? st->player_veh : vise::NativeHandle{});
                } else if (hash == natives::hash::GET_ENTITY_COORDS) {
                    ret_vec3({100.0f, 200.0f, 30.0f});
                } else if (hash == natives::hash::GET_PED_BONE_COORDS) {
                    ret_vec3({100.0f, 200.0f, 30.72f});
                } else if (hash == natives::hash::GET_GAMEPLAY_CAM_COORD) {
                    ret_vec3({98.0f, 198.0f, 31.0f});
                } else if (hash == natives::hash::GET_GAMEPLAY_CAM_ROT) {
                    ret_vec3({0.05f, 0.0f, 0.5f});
                } else if (hash == natives::hash::CREATE_CAMERA_WITH_PARAMS || hash == natives::hash::CREATE_CAMERA) {
                    const int32_t id = st->next_cam_id++;
                    st->live_cams.insert(id);
                    ret_u64(static_cast<uint64_t>(id));
                } else if (hash == natives::hash::DOES_CAM_EXIST) {
                    const int32_t cid = nc->arg_count >= 1u ? static_cast<int32_t>(nc->args[0]) : -1;
                    ret_u64(st->live_cams.count(cid) > 0u ? 1u : 0u);
                } else if (hash == natives::hash::DESTROY_CAM) {
                    const int32_t cid = nc->arg_count >= 1u ? static_cast<int32_t>(nc->args[0]) : -1;
                    st->live_cams.erase(cid);
                } else if (hash == natives::hash::RENDER_SCRIPT_CAMS) {
                    st->rendering_script_cams = (nc->arg_count >= 1u && nc->args[0] != 0u);
                }
                return VISE_OK;
            }
        };

        FpMock mock{};
        vise_host_api_v1 host{};
        host.size = sizeof(host);
        host.abi_major = VISE_ABI_MAJOR;
        host.abi_minor = VISE_ABI_MINOR;
        host.ctx = &mock;
        host.log = &FpMock::log_fn;
        host.query_capability = &FpMock::query_cap_fn;
        host.invoke_native = &FpMock::invoke_fn;

        Trainer trainer;
        std::vector<std::string> toasts;
        trainer.set_toast_sink([&](std::string msg) { toasts.push_back(std::move(msg)); });
        trainer.attach_host(&host);
        trainer.on_script_tick(0.016);

        // Verify Camera submenu exposes all First-Person rows.
        const MenuPage cam_page = trainer.build_page("camera");
        const MenuRow* fp_toggle = find_row(cam_page, "First-Person View");
        const MenuRow* fp_mode   = find_row(cam_page, "First-Person Mode");
        const MenuRow* fp_veh    = find_row(cam_page, "First-Person in Vehicles");
        const MenuRow* fp_fov    = find_row(cam_page, "First-Person FOV");
        const MenuRow* fp_fwd    = find_row(cam_page, "Head Forward Offset");
        const MenuRow* fp_ht     = find_row(cam_page, "Head Height Offset");
        CHECK(fp_toggle != nullptr && fp_toggle->kind == RowKind::Toggle && fp_toggle->on_toggle);
        CHECK(fp_mode != nullptr && fp_mode->kind == RowKind::Choice && fp_mode->choices.size() == 2u);
        CHECK(fp_veh != nullptr && fp_veh->kind == RowKind::Toggle && !fp_veh->bool_val);
        CHECK(fp_fov != nullptr && fp_fov->kind == RowKind::FloatSlider && fp_fov->on_float);
        CHECK(fp_fwd != nullptr && fp_fwd->kind == RowKind::FloatSlider && fp_fwd->on_float);
        CHECK(fp_ht != nullptr && fp_ht->kind == RowKind::FloatSlider && fp_ht->on_float);

        auto count_calls = [&](uint64_t hash) -> std::size_t {
            std::size_t n = 0u;
            for (const auto& c : mock.calls) {
                if (c.hash == hash) ++n;
            }
            return n;
        };

        // Enable First-Person -> creates exactly 1 scripted cam, sets near clip, renders script cams.
        mock.calls.clear();
        fp_toggle->on_toggle(true);
        trainer.on_script_tick(0.016);
        CHECK(trainer.is_first_person_active());
        CHECK(mock.live_cams.size() == 1u);
        CHECK(mock.rendering_script_cams);
        CHECK(count_calls(natives::hash::SET_CAM_NEAR_CLIP) == 1u);

        // An unchanged camera pose needs no update or replacement.
        mock.calls.clear();
        trainer.on_script_tick(0.016);
        CHECK(mock.live_cams.size() == 1u);
        CHECK(count_calls(natives::hash::CREATE_CAMERA_WITH_PARAMS) == 0u);
        CHECK(count_calls(natives::hash::SET_CAM_COORD) == 0u);
        CHECK(count_calls(natives::hash::SET_CAM_ROT) == 0u);

        // Adjusting First-Person FOV live updates the active camera.
        mock.calls.clear();
        fp_fov->on_float(92.0f);
        trainer.on_script_tick(0.016);
        CHECK(count_calls(natives::hash::SET_CAM_FOV) == 1u);
        CHECK(count_calls(natives::hash::CREATE_CAMERA_WITH_PARAMS) == 0u);

        // Ped death pauses First-Person cleanly (destroys script cam & stops rendering script cams).
        mock.ped_dead = true;
        mock.calls.clear();
        trainer.on_script_tick(0.016);
        CHECK(trainer.is_first_person_active());
        CHECK(mock.live_cams.empty());
        CHECK(!mock.rendering_script_cams);
        CHECK(count_calls(natives::hash::DESTROY_CAM) == 1u);

        // Respawn restores First-Person cam cleanly.
        mock.ped_dead = false;
        trainer.on_script_tick(0.016);
        CHECK(mock.live_cams.size() == 1u);
        CHECK(mock.rendering_script_cams);

        // Entering a vehicle (with First-Person in Vehicles OFF) pauses & destroys cam cleanly.
        mock.in_vehicle = true;
        trainer.on_script_tick(0.016);
        CHECK(mock.live_cams.empty());
        CHECK(!mock.rendering_script_cams);

        // Exiting vehicle resumes First-Person cam cleanly.
        mock.in_vehicle = false;
        trainer.on_script_tick(0.016);
        CHECK(mock.live_cams.size() == 1u);
        CHECK(mock.rendering_script_cams);

        // Mutual exclusion: enabling Freecam disables First-Person & leaves only 1 cam (Freecam).
        toasts.clear();
        trainer.set_freecam_enabled(true, false);
        trainer.on_script_tick(0.016);
        CHECK(trainer.is_freecam_active());
        CHECK(!trainer.is_first_person_active());
        CHECK(mock.live_cams.size() == 1u);
        CHECK(!toasts.empty() && toasts.back().find("First-Person disabled") != std::string::npos);

        // Mutual exclusion reverse: enabling First-Person disables Freecam & leaves only 1 cam (FP).
        toasts.clear();
        trainer.set_first_person_enabled(true);
        trainer.on_script_tick(0.016);
        CHECK(trainer.is_first_person_active());
        CHECK(!trainer.is_freecam_active());
        CHECK(mock.live_cams.size() == 1u);
        CHECK(!toasts.empty() && toasts.back().find("Freecam disabled") != std::string::npos);

        // Toggle First-Person OFF -> RENDER_SCRIPT_CAMS(false) + DESTROY_CAM, zero leaked cameras!
        mock.calls.clear();
        trainer.set_first_person_enabled(false);
        trainer.on_script_tick(0.016);
        CHECK(!trainer.is_first_person_active());
        CHECK(mock.live_cams.empty());
        CHECK(!mock.rendering_script_cams);
        CHECK(count_calls(natives::hash::DESTROY_CAM) == 1u);
        CHECK(count_calls(natives::hash::RENDER_SCRIPT_CAMS) >= 1u);

        // Re-enable and verify shutdown_restore() cleans up with zero leaked cameras.
        trainer.set_first_person_enabled(true);
        trainer.on_script_tick(0.016);
        CHECK(mock.live_cams.size() == 1u);
        trainer.shutdown_restore();
        CHECK(!trainer.is_first_person_active());
        CHECK(mock.live_cams.empty());
        CHECK(!mock.rendering_script_cams);
        trainer.detach_host();
    }

    // 2. Working Clear Area: respects radius (25/50/100/200m), mode (Vehicles/Peds/Everything),
    //    mission entity sparing, and NEVER deletes player ped, current/last vehicle, or preserved protagonist!
    {
        struct EntState {
            vise::NativeHandle handle{};
            vise::Vec3 pos{};
            bool is_ped = false;
            bool is_veh = false;
            bool is_player = false;
            uint32_t pop_type = 4u; // 4 = ambient, 7 = story mission
            bool exists = true;
            vise::NativeHandle driver{};
            bool engine_clears = false; // CLEAR_AREA_OF_PEDS deletes it, like the game's own cleanup
        };

        struct ClearMock {
            vise::NativeHandle player_ped{0xC100ULL, 0xD100ULL};
            vise::NativeHandle player_veh{0xC101ULL, 0xD101ULL};
            vise::NativeHandle orig_protag{0xC102ULL, 0xD102ULL};
            vise::NativeHandle last_veh{0xC103ULL, 0xD103ULL};
            vise::NativeHandle mission_ped{0xC104ULL, 0xD104ULL};
            vise::NativeHandle near_npc{0xC105ULL, 0xD105ULL};
            vise::NativeHandle far_npc{0xC106ULL, 0xD106ULL};
            vise::NativeHandle near_veh{0xC107ULL, 0xD107ULL};
            vise::NativeHandle near_driver{0xC108ULL, 0xD108ULL};
            vise::NativeHandle far_veh{0xC109ULL, 0xD109ULL};
            vise::NativeHandle engine_npc{0xC10AULL, 0xD10AULL};

            std::vector<EntState> ents;
            // Natives called on a deleted entity's handle. On 1.0.2.1 the handle
            // still finds the freed entity, so each of these faults in the game
            // (hundreds of them crashed it on Clear Area).
            int freed_touches = 0;
            std::vector<uint64_t> ped_scr_array;
            std::vector<uint64_t> veh_scr_array;
            std::vector<uint64_t> called_hashes;

            void rebuild_arrays() {
                ped_scr_array.clear();
                veh_scr_array.clear();
                ped_scr_array.resize(5u, 0u);
                veh_scr_array.resize(5u, 0u);
                uint64_t pcnt = 0u;
                uint64_t vcnt = 0u;
                for (const auto& e : ents) {
                    if (!e.exists) continue;
                    if (e.is_ped) {
                        ped_scr_array.push_back(e.handle.lo);
                        ped_scr_array.push_back(e.handle.hi);
                        ++pcnt;
                    } else if (e.is_veh) {
                        veh_scr_array.push_back(e.handle.lo);
                        veh_scr_array.push_back(e.handle.hi);
                        ++vcnt;
                    }
                }
                ped_scr_array[2] = pcnt;
                veh_scr_array[2] = vcnt;
            }

            EntState* find_ent(vise::NativeHandle h) noexcept {
                for (auto& e : ents) {
                    if (e.handle.lo == h.lo && e.handle.hi == h.hi) return &e;
                }
                return nullptr;
            }

            static void log_fn(void*, vise_log_level_t, vise_str_view_t) {}
            static vise_status_t query_cap_fn(void*, vise_str_view_t, int32_t* out) {
                if (out) *out = 1;
                return VISE_OK;
            }
            static vise_status_t invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
                auto* st = static_cast<ClearMock*>(ctx);
                st->called_hashes.push_back(hash);
                nc->return_count = 0u;
                if (nc->arg_count >= 2u) {
                    const EntState* touched = st->find_ent({nc->args[0], nc->args[1]});
                    if (touched != nullptr && !touched->exists) {
                        ++st->freed_touches;
                    }
                }

                auto ret_u64 = [&](uint64_t v) { nc->returns[0] = v; nc->return_count = 1u; };
                auto ret_handle = [&](vise::NativeHandle h) {
                    nc->returns[0] = h.lo;
                    nc->returns[1] = h.hi;
                    nc->return_count = 2u;
                };
                auto ret_vec3 = [&](vise::Vec3 v) {
                    uint32_t bx = 0u, by = 0u, bz = 0u;
                    std::memcpy(&bx, &v.x, sizeof(bx));
                    std::memcpy(&by, &v.y, sizeof(by));
                    std::memcpy(&bz, &v.z, sizeof(bz));
                    nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
                    nc->returns[1] = static_cast<uint64_t>(bz);
                    nc->return_count = 2u;
                };
                auto arg_h = [&]() -> vise::NativeHandle {
                    if (nc->arg_count < 2u) return {};
                    return {nc->args[0], nc->args[1]};
                };

                if (hash == natives::hash::PLAYER_PED_ID || hash == natives::hash::GET_PLAYER_PED) {
                    ret_handle(st->player_ped);
                } else if (hash == natives::hash::PLAYER_ID) {
                    ret_u64(0u);
                } else if (hash == natives::hash::GET_VEHICLE_PED_IS_USING) {
                    ret_handle(st->player_veh);
                } else if (hash == natives::hash::GET_PLAYERS_LAST_VEHICLE) {
                    ret_handle(st->last_veh);
                } else if (hash == natives::hash::DOES_ENTITY_EXIST) {
                    const EntState* e = st->find_ent(arg_h());
                    ret_u64((e != nullptr && e->exists) ? 1u : 0u);
                } else if (hash == natives::hash::GET_ENTITY_COORDS) {
                    const EntState* e = st->find_ent(arg_h());
                    ret_vec3(e != nullptr ? e->pos : vise::Vec3{});
                } else if (hash == natives::hash::IS_PED_A_PLAYER) {
                    const EntState* e = st->find_ent(arg_h());
                    ret_u64((e != nullptr && e->is_player) ? 1u : 0u);
                } else if (hash == natives::hash::GET_ENTITY_POPULATION_TYPE) {
                    const EntState* e = st->find_ent(arg_h());
                    ret_u64(e != nullptr ? static_cast<uint64_t>(e->pop_type) : 0u);
                } else if (hash == natives::hash::GET_PED_IN_VEHICLE_SEAT) {
                    const EntState* e = st->find_ent(arg_h());
                    const int32_t seat = nc->arg_count >= 3u ? static_cast<int32_t>(nc->args[2]) : -2;
                    if (e != nullptr && e->exists && seat == -1 && e->driver.valid()) {
                        const EntState* drv = st->find_ent(e->driver);
                        ret_handle((drv != nullptr && drv->exists) ? e->driver : vise::NativeHandle{});
                    } else {
                        ret_handle({});
                    }
                } else if (hash == natives::hash::GET_PED_NEARBY_PEDS) {
                    st->rebuild_arrays();
                    if (nc->arg_count >= 3u && nc->args[2] != 0u) {
                        auto* buf = reinterpret_cast<uint64_t*>(static_cast<uintptr_t>(nc->args[2]));
                        buf[0] = reinterpret_cast<uintptr_t>(st->ped_scr_array.data());
                    }
                } else if (hash == natives::hash::GET_PED_NEARBY_VEHICLES) {
                    st->rebuild_arrays();
                    if (nc->arg_count >= 3u && nc->args[2] != 0u) {
                        auto* buf = reinterpret_cast<uint64_t*>(static_cast<uintptr_t>(nc->args[2]));
                        buf[0] = reinterpret_cast<uintptr_t>(st->veh_scr_array.data());
                    }
                } else if (hash == natives::hash::DELETE_PED ||
                           hash == natives::hash::DELETE_VEHICLE ||
                           hash == natives::hash::DELETE_ENTITY) {
                    if (nc->arg_count >= 1u && nc->args[0] != 0u) {
                        auto* ptr = reinterpret_cast<natives::AlignedHandle*>(static_cast<uintptr_t>(nc->args[0]));
                        if (EntState* e = st->find_ent(ptr->to_handle())) {
                            e->exists = false;
                        }
                        ptr->lo = 0u;
                        ptr->hi = 0u;
                    }
                } else if (hash == natives::hash::DELETE_ENTITY_DEFERRED) {
                    if (EntState* e = st->find_ent(arg_h())) {
                        e->exists = false;
                    }
                } else if (hash == natives::hash::CLEAR_AREA_OF_PEDS) {
                    for (auto& e : st->ents) {
                        if (e.engine_clears) {
                            e.exists = false;
                        }
                    }
                }
                return VISE_OK;
            }
        };

        ClearMock mock{};
        mock.ents = {
            {mock.player_ped,  {0.0f, 0.0f, 0.0f},    true,  false, true,  4u, true, {}},
            {mock.player_veh,  {0.0f, 0.0f, 0.0f},    false, true,  false, 4u, true, mock.player_ped},
            {mock.orig_protag, {0.0f, 0.0f, -20.0f},  true,  false, false, 4u, true, {}},
            {mock.last_veh,    {10.0f, 0.0f, 0.0f},   false, true,  false, 4u, true, {}},
            {mock.mission_ped, {15.0f, 0.0f, 0.0f},   true,  false, false, 7u, true, {}},
            {mock.near_npc,    {20.0f, 0.0f, 0.0f},   true,  false, false, 4u, true, {}},
            {mock.far_npc,     {80.0f, 0.0f, 0.0f},   true,  false, false, 4u, true, {}},
            {mock.near_veh,    {30.0f, 0.0f, 0.0f},   false, true,  false, 4u, true, mock.near_driver},
            {mock.near_driver, {30.0f, 0.0f, 0.0f},   true,  false, false, 4u, true, {}},
            {mock.far_veh,     {150.0f, 0.0f, 0.0f},  false, true,  false, 4u, true, {}},
            {mock.engine_npc,  {25.0f, 0.0f, 0.0f},   true,  false, false, 4u, true, {}, true},
        };

        vise_host_api_v1 host{};
        host.size = sizeof(host);
        host.abi_major = VISE_ABI_MAJOR;
        host.abi_minor = VISE_ABI_MINOR;
        host.ctx = &mock;
        host.log = &ClearMock::log_fn;
        host.query_capability = &ClearMock::query_cap_fn;
        host.invoke_native = &ClearMock::invoke_fn;

        Trainer trainer;
        trainer.attach_host(&host);
        // Preserve original protagonist ped (simulates active model morph).
        TrainerTestAccess::seed_morphed_state(trainer, mock.orig_protag, 0x1111ULL, scarlett::kPersCharJason, {});
        trainer.on_script_tick(0.016);

        MenuPage pop_page = trainer.build_page("world_pop");
        const MenuRow* rad_row   = find_row(pop_page, "Clear Area Radius");
        const MenuRow* spare_row = find_row(pop_page, "Spare Story Mission Entities");
        const MenuRow* clr_all   = find_row(pop_page, "Clear Everything (Radius)");
        const MenuRow* clr_veh   = find_row(pop_page, "Clear Vehicles (Radius)");
        const MenuRow* clr_peds  = find_row(pop_page, "Clear NPCs / Peds (Radius)");
        const MenuRow* keep_clr  = find_row(pop_page, "Keep Area Clear");
        CHECK(rad_row != nullptr && rad_row->kind == RowKind::Choice && rad_row->choices.size() == 4u);
        CHECK(spare_row != nullptr && spare_row->kind == RowKind::Toggle && spare_row->bool_val);
        CHECK(clr_all != nullptr && clr_all->on_activate);
        CHECK(clr_veh != nullptr && clr_veh->on_activate);
        CHECK(clr_peds != nullptr && clr_peds->on_activate);
        CHECK(keep_clr != nullptr && keep_clr->kind == RowKind::Toggle);

        // Select 50m radius (index 1) and run Clear Vehicles -> deletes near_veh + near_driver ONLY!
        rad_row->on_choice(1);
        clr_veh->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(!mock.find_ent(mock.near_veh)->exists);
        CHECK(!mock.find_ent(mock.near_driver)->exists);
        CHECK(mock.find_ent(mock.far_veh)->exists);      // 150m > 50m -> untouched
        CHECK(mock.find_ent(mock.player_veh)->exists);   // player's current vehicle -> NEVER deleted
        CHECK(mock.find_ent(mock.last_veh)->exists);     // player's last vehicle -> NEVER deleted
        CHECK(mock.find_ent(mock.player_ped)->exists);   // player ped -> NEVER deleted
        CHECK(mock.find_ent(mock.orig_protag)->exists);  // preserved protagonist -> NEVER deleted
        CHECK(mock.find_ent(mock.near_npc)->exists);     // Clear Vehicles mode spares pedestrians
        CHECK(mock.find_ent(mock.mission_ped)->exists);

        // Run Clear NPCs / Peds (50m) -> deletes near_npc (20m), spares far_npc (80m), mission_ped, player, orig_protag!
        clr_peds->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(!mock.find_ent(mock.near_npc)->exists);
        CHECK(!mock.find_ent(mock.engine_npc)->exists);
        CHECK(mock.find_ent(mock.far_npc)->exists);      // 80m > 50m -> untouched
        CHECK(mock.find_ent(mock.mission_ped)->exists);  // pop_type 7 spared
        CHECK(mock.find_ent(mock.player_ped)->exists);   // NEVER deleted
        CHECK(mock.find_ent(mock.orig_protag)->exists);  // NEVER deleted

        // Raise radius to 200m (index 3) and run Clear Everything -> clears far_npc & far_veh,
        // invokes STOP_FIRE_IN_RANGE & REMOVE_DECALS_IN_RANGE, STILL spares player/vehicles/protagonist/mission!
        mock.called_hashes.clear();
        rad_row->on_choice(3);
        clr_all->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(!mock.find_ent(mock.far_npc)->exists);
        CHECK(!mock.find_ent(mock.far_veh)->exists);
        CHECK(mock.find_ent(mock.player_ped)->exists);
        CHECK(mock.find_ent(mock.player_veh)->exists);
        CHECK(mock.find_ent(mock.last_veh)->exists);
        CHECK(mock.find_ent(mock.orig_protag)->exists);
        CHECK(mock.find_ent(mock.mission_ped)->exists);
        bool saw_stop_fire = false;
        bool saw_decals = false;
        for (uint64_t h : mock.called_hashes) {
            if (h == natives::hash::STOP_FIRE_IN_RANGE) saw_stop_fire = true;
            if (h == natives::hash::REMOVE_DECALS_IN_RANGE) saw_decals = true;
        }
        CHECK(saw_stop_fire);
        CHECK(saw_decals);

        // Disable Spare Story Mission Entities -> mission_ped is now cleared, player/protagonist/vehicles STILL protected!
        spare_row->on_toggle(false);
        clr_all->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(!mock.find_ent(mock.mission_ped)->exists);
        CHECK(mock.find_ent(mock.player_ped)->exists);
        CHECK(mock.find_ent(mock.player_veh)->exists);
        CHECK(mock.find_ent(mock.last_veh)->exists);
        CHECK(mock.find_ent(mock.orig_protag)->exists);

        // No native was ever called on a handle after its entity was deleted
        // (by the menu or by the game's own area cleanup).
        CHECK(mock.freed_touches == 0);

        trainer.shutdown_restore();
        trainer.detach_host();
    }

    // 3. Weapon Loadout Presets (Street Starter, Tactical SWAT, Heavy Firepower, Stealth Ops + Save/Apply Saved Loadout)
    {
        struct WeaponMock {
            vise::NativeHandle player_ped{0xE100ULL, 0xF100ULL};
            std::unordered_set<uint32_t> carried_weapons;
            uint32_t current_weapon = 0x5875B5DCu; // Klose K17
            std::vector<uint32_t> equipped_hashes;
            std::vector<uint32_t> validated_hashes;
            int clear_cat_calls = 0;
            int refill_calls = 0;

            static void log_fn(void*, vise_log_level_t, vise_str_view_t) {}
            static vise_status_t query_cap_fn(void*, vise_str_view_t, int32_t* out) {
                if (out) *out = 1;
                return VISE_OK;
            }
            static vise_status_t invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
                auto* st = static_cast<WeaponMock*>(ctx);
                nc->return_count = 0u;
                auto ret_u64 = [&](uint64_t v) { nc->returns[0] = v; nc->return_count = 1u; };
                auto ret_handle = [&](vise::NativeHandle h) {
                    nc->returns[0] = h.lo;
                    nc->returns[1] = h.hi;
                    nc->return_count = 2u;
                };

                if (hash == natives::hash::PLAYER_PED_ID || hash == natives::hash::GET_PLAYER_PED) {
                    ret_handle(st->player_ped);
                } else if (hash == natives::hash::PLAYER_ID) {
                    ret_u64(0u);
                } else if (hash == natives::hash::DOES_ENTITY_EXIST) {
                    ret_u64(1u);
                } else if (hash == natives::hash::IS_WEAPON_VALID) {
                    const uint32_t w = nc->arg_count >= 1u ? static_cast<uint32_t>(nc->args[0]) : 0u;
                    st->validated_hashes.push_back(w);
                    ret_u64(w != 0u ? 1u : 0u);
                } else if (hash == natives::hash::HAS_PED_GOT_WEAPON) {
                    ret_u64(1u);
                } else if (hash == natives::hash::IS_PED_CARRYING_WEAPON) {
                    const uint32_t w = nc->arg_count >= 3u ? static_cast<uint32_t>(nc->args[2]) : 0u;
                    ret_u64(st->carried_weapons.count(w) > 0u ? 1u : 0u);
                } else if (hash == natives::hash::GET_CURRENT_PED_WEAPON) {
                    if (nc->arg_count >= 3u && nc->args[2] != 0u) {
                        *reinterpret_cast<uint32_t*>(static_cast<uintptr_t>(nc->args[2])) = st->current_weapon;
                    }
                    ret_u64(1u);
                } else if (hash == natives::hash::SET_CURRENT_PED_WEAPON) {
                    const uint32_t w = nc->arg_count >= 3u ? static_cast<uint32_t>(nc->args[2]) : 0u;
                    st->equipped_hashes.push_back(w);
                    st->current_weapon = w;
                } else if (hash == natives::hash::GET_PED_AMMO_TYPE_FROM_WEAPON) {
                    // Equip may have moved on to the last weapon before we poll.
                    CHECK(nc->arg_count == 3 && nc->args[0] == st->player_ped.lo && nc->args[1] == st->player_ped.hi);
                    const auto key = static_cast<uint32_t>(nc->args[2]);
                    CHECK(std::find(st->equipped_hashes.begin(), st->equipped_hashes.end(), key) != st->equipped_hashes.end());
                    ret_u64(key == 0x304358EDu ? 0u : (key ^ 0x1234u));
                } else if (hash == natives::hash::GET_MAX_AMMO_BY_TYPE) {
                    *reinterpret_cast<int32_t*>(nc->args[2]) = 80;
                    ret_u64(1u);
                } else if (hash == natives::hash::SET_PED_AMMO_BY_TYPE) {
                    CHECK(nc->arg_count == 5 && nc->args[3] == 80u && nc->args[4] == 0xE5191663u);
                    const auto key = static_cast<uint32_t>(nc->args[2]) ^ 0x1234u;
                    CHECK(std::find(st->equipped_hashes.begin(), st->equipped_hashes.end(), key) != st->equipped_hashes.end());
                    ++st->refill_calls;
                } else if (hash == natives::hash::REMOVE_ALL_PED_WEAPONS_OF_CATEGORY) {
                    ++st->clear_cat_calls;
                }
                return VISE_OK;
            }
        };

        // Sanity-check all 4 presets have unique, non-zero verified weapon hashes.
        CHECK(kWeaponLoadoutPresets.size() == 4u);
        for (const auto& preset : kWeaponLoadoutPresets) {
            std::unordered_set<uint32_t> seen;
            for (const auto& item : preset.items) {
                CHECK(item.key != 0u);
                CHECK(item.ammo >= 1u);
                CHECK(seen.insert(item.key).second);
            }
        }

        WeaponMock mock{};
        mock.carried_weapons = {0x298D4E30u, 0x5875B5DCu, 0x4969611Cu}; // Duke 556, Klose K17, Combat Knife
        mock.current_weapon = 0x298D4E30u;

        vise_host_api_v1 host{};
        host.size = sizeof(host);
        host.abi_major = VISE_ABI_MAJOR;
        host.abi_minor = VISE_ABI_MINOR;
        host.ctx = &mock;
        host.log = &WeaponMock::log_fn;
        host.query_capability = &WeaponMock::query_cap_fn;
        host.invoke_native = &WeaponMock::invoke_fn;

        Trainer trainer;
        std::vector<std::string> toasts;
        trainer.set_toast_sink([&](std::string msg) { toasts.push_back(std::move(msg)); });
        trainer.attach_host(&host);
        trainer.on_script_tick(0.016);

        const MenuPage weap_page = trainer.build_page("weapon");
        const MenuRow* lo_sub = find_row(weap_page, "Weapon Loadout Presets");
        CHECK(lo_sub != nullptr && lo_sub->kind == RowKind::Submenu && lo_sub->target_menu == "weap_loadouts");

        const MenuPage lo_page = trainer.build_page("weap_loadouts");
        const MenuRow* r_street  = find_row(lo_page, "Street Starter");
        const MenuRow* r_swat    = find_row(lo_page, "Tactical SWAT");
        const MenuRow* r_heavy   = find_row(lo_page, "Heavy Firepower");
        const MenuRow* r_stealth = find_row(lo_page, "Stealth Ops");
        const MenuRow* r_save    = find_row(lo_page, "Save Current Loadout");
        const MenuRow* r_apply   = find_row(lo_page, "Apply Saved Loadout");
        const MenuRow* r_clear   = find_row(lo_page, "Clear Saved Loadout");
        CHECK(r_street != nullptr && r_street->on_activate);
        CHECK(r_swat != nullptr && r_swat->on_activate);
        CHECK(r_heavy != nullptr && r_heavy->on_activate);
        CHECK(r_stealth != nullptr && r_stealth->on_activate);
        CHECK(r_save != nullptr && r_save->on_activate);
        CHECK(r_apply != nullptr && r_apply->on_activate);
        CHECK(r_clear != nullptr && r_clear->on_activate);

        // Activate Tactical SWAT -> clears 3 carry classes & dispatches all 5 verified hashes cleanly.
        mock.validated_hashes.clear();
        mock.equipped_hashes.clear();
        mock.clear_cat_calls = 0;
        mock.refill_calls = 0;
        r_swat->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(mock.clear_cat_calls == 3);
        CHECK(mock.validated_hashes.size() == 5u);
        CHECK(mock.equipped_hashes.size() == 5u);
        CHECK(mock.refill_calls == 4); // The baton has no ammo type.
        for (std::size_t i = 0u; i < kWeaponLoadoutPresets[1].items.size(); ++i) {
            CHECK(mock.equipped_hashes[i] == kWeaponLoadoutPresets[1].items[i].key);
        }

        // Save Current Loadout -> captures 3 carried weapons, then Apply Saved Loadout dispatches them with active weapon last.
        mock.current_weapon = 0x298D4E30u;
        r_save->on_activate();
        trainer.on_script_tick(0.016);
        const auto saved = trainer.saved_weapon_loadout_snapshot();
        CHECK(saved.size() == 3u);

        mock.equipped_hashes.clear();
        r_apply->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(mock.equipped_hashes.size() == 3u);
        CHECK(!mock.equipped_hashes.empty() && mock.equipped_hashes.back() == 0x298D4E30u);

        // Clear Saved Loadout empties the snapshot cleanly.
        r_clear->on_activate();
        CHECK(trainer.saved_weapon_loadout_snapshot().empty());

        trainer.shutdown_restore();
        trainer.detach_host();
    }
}

void test_wave10_blips_firstperson_hotkey_and_npc_inspector() {
    using namespace vise_menu;

    auto find_row = [](const MenuPage& page, const char* label) -> const MenuRow* {
        for (const auto& r : page.rows) {
            if (r.label == label) return &r;
        }
        return nullptr;
    };

    // 1. Verify binary-verified 1.0.2.1 blip hashes & firstperson_hotkey_vk JSON backward compat + persistence.
    CHECK(natives::hash::BLIP_ADD_FOR_COORDS  == 0x09692FFDAAB262ACULL);
    CHECK(natives::hash::BLIP_ADD_FOR_ENTITY  == 0x2591839EDC08B3D0ULL);
    CHECK(natives::hash::DOES_BLIP_EXIST      == 0xBF7F4C4E327D05E8ULL);
    CHECK(natives::hash::REMOVE_BLIP          == 0xB8555AB50D3C3625ULL);
    CHECK(natives::hash::SET_BLIP_SPRITE      == 0xF812ADA38B08B2CDULL);
    CHECK(natives::hash::BLIP_OVERRIDE_COLOUR == 0xB8122E322D15FD34ULL);
    CHECK(natives::hash::SET_BLIP_SCALE       == 0x84D05DA82C78BBE9ULL);

    {
        // Legacy JSON missing firstperson_hotkey_vk loads cleanly as 0 (Off).
        const char* kLegacyJson = R"({
  "version": 1,
  "ui": { "theme": 1 },
  "tuning": {
    "noclip_hotkey_vk": 120,
    "freecam_hotkey_vk": 121,
    "waypoint_tp_hotkey_vk": 122,
    "heal_hotkey_vk": 123
  },
  "bookmarks": []
})";
        MenuProfileData legacy{};
        CHECK(MenuSettingsStore::parse_json(kLegacyJson, legacy));
        CHECK(legacy.prefs.noclip_hotkey_vk == 120);
        CHECK(legacy.prefs.firstperson_hotkey_vk == 0);

        // Sanitization rejects invalid VKs for firstperson_hotkey_vk.
        TrainerPreferences bad{};
        bad.firstperson_hotkey_vk = 0x41; // 'A' is not allowed
        const TrainerPreferences cleaned = sanitize_trainer_prefs(bad);
        CHECK(cleaned.firstperson_hotkey_vk == 0);

        // Round-trip serialization + Trainer settings UI + Reset to Defaults.
        std::error_code ec;
        const auto temp_root = std::filesystem::temp_directory_path(ec) / L"vise_menu_wave10_test";
        std::filesystem::remove_all(temp_root, ec);
        std::filesystem::create_directories(temp_root, ec);
        const auto settings_file = temp_root / L"vise-menu-settings.json";

        Trainer t1;
        t1.set_settings_file_path(settings_file);
        (void)t1.load_settings();
        CHECK(t1.quick_hotkeys().firstperson_vk == 0);

        const MenuPage sp = t1.build_page("settings");
        const MenuRow* fp_hk_row = find_row(sp, "First-Person Quick Hotkey");
        CHECK(fp_hk_row != nullptr && fp_hk_row->kind == RowKind::Choice && fp_hk_row->choice_index == 0);
        fp_hk_row->on_choice(quick_hotkey_vk_to_index(0x7A)); // F11
        CHECK(t1.quick_hotkeys().firstperson_vk == 0x7A);

        Trainer t2;
        t2.set_settings_file_path(settings_file);
        (void)t2.load_settings();
        CHECK(t2.quick_hotkeys().firstperson_vk == 0x7A);

        t2.reset_settings_to_defaults();
        CHECK(t2.quick_hotkeys().firstperson_vk == 0);

        std::filesystem::remove_all(temp_root, ec);
    }

    // 2. Minimap Blips (bookmarks + spawned vehicles), First-Person Hotkey + Freecam mutual exclusion,
    //    and Nearby NPC Inspector / Quick Actions under a live mock host.
    {
        struct Wave10Mock {
            vise::NativeHandle player_ped{0xA101ULL, 0xB101ULL};
            vise::NativeHandle orig_protag_ped{0xA102ULL, 0xB102ULL};
            vise::NativeHandle partner_ped{0xA103ULL, 0xB103ULL};
            vise::NativeHandle npc_ped{0xA104ULL, 0xB104ULL};
            vise::NativeHandle veh_a{0xC101ULL, 0xD101ULL};
            vise::NativeHandle veh_b{0xC102ULL, 0xD102ULL};
            vise::NativeHandle active_veh{};

            bool npc_exists = true;
            bool veh_a_exists = true;
            bool veh_b_exists = true;

            vise::Vec3 player_pos{100.0f, 200.0f, 10.0f};
            vise::Vec3 player_fwd{0.0f, 1.0f, 0.0f};
            vise::Vec3 npc_pos{130.0f, 240.0f, 10.0f};
            vise::Vec3 npc_fwd{1.0f, 0.0f, 0.0f};

            int32_t next_blip_id = 500;
            std::unordered_set<int32_t> live_blips;
            int add_coord_blip_calls = 0;
            int add_entity_blip_calls = 0;
            int remove_blip_calls = 0;
            int color_override_calls = 0;

            int32_t next_cam_id = 90;
            int32_t active_cam_id = -1;

            int npc_heal_calls = 0;
            int npc_blood_clear_calls = 0;
            int npc_wet_clear_calls = 0;
            int npc_bring_calls = 0;
            vise::Vec3 last_npc_moved_pos{};
            int player_tp_calls = 0;
            vise::Vec3 last_player_tp_pos{};
            int delete_ped_calls = 0;
            std::vector<vise::NativeHandle> deleted_peds;

            static void log_fn(void*, vise_log_level_t, vise_str_view_t) {}
            static vise_status_t query_cap_fn(void*, vise_str_view_t, int32_t* out) {
                if (out) *out = 1;
                return VISE_OK;
            }
            static bool same_h(const vise_native_ctx_v1* nc, vise::NativeHandle h, uint32_t off = 0u) noexcept {
                return nc->arg_count >= off + 2u && nc->args[off] == h.lo && nc->args[off + 1u] == h.hi;
            }
            static vise::Vec3 unpack_vec3(const vise_native_ctx_v1* nc, uint32_t off) noexcept {
                vise::Vec3 out{};
                if (nc->arg_count < off + 2u) return out;
                const uint32_t bx = static_cast<uint32_t>(nc->args[off] & 0xFFFFFFFFu);
                const uint32_t by = static_cast<uint32_t>(nc->args[off] >> 32u);
                const uint32_t bz = static_cast<uint32_t>(nc->args[off + 1u] & 0xFFFFFFFFu);
                std::memcpy(&out.x, &bx, sizeof(out.x));
                std::memcpy(&out.y, &by, sizeof(out.y));
                std::memcpy(&out.z, &bz, sizeof(out.z));
                return out;
            }
            static vise_status_t invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
                auto* st = static_cast<Wave10Mock*>(ctx);
                nc->return_count = 0u;
                auto ret_u64 = [&](uint64_t v) { nc->returns[0] = v; nc->return_count = 1u; };
                auto ret_handle = [&](vise::NativeHandle h) {
                    nc->returns[0] = h.lo;
                    nc->returns[1] = h.hi;
                    nc->return_count = 2u;
                };
                auto ret_vec3 = [&](vise::Vec3 v) {
                    uint32_t bx = 0u, by = 0u, bz = 0u;
                    std::memcpy(&bx, &v.x, sizeof(bx));
                    std::memcpy(&by, &v.y, sizeof(by));
                    std::memcpy(&bz, &v.z, sizeof(bz));
                    nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
                    nc->returns[1] = static_cast<uint64_t>(bz);
                    nc->return_count = 2u;
                };

                if (hash == natives::hash::PLAYER_PED_ID || hash == natives::hash::GET_PLAYER_PED) {
                    ret_handle(st->player_ped);
                } else if (hash == natives::hash::PLAYER_ID) {
                    ret_u64(0u);
                } else if (hash == natives::hash::GET_PARTNER_PED) {
                    ret_handle(st->partner_ped);
                } else if (hash == natives::hash::GET_VEHICLE_PED_IS_USING) {
                    ret_handle(st->active_veh);
                } else if (hash == natives::hash::IS_PED_A_PLAYER) {
                    ret_u64(same_h(nc, st->player_ped) ? 1u : 0u);
                } else if (hash == natives::hash::DOES_ENTITY_EXIST) {
                    bool ok = false;
                    if (same_h(nc, st->player_ped)) ok = true;
                    else if (same_h(nc, st->orig_protag_ped)) ok = true;
                    else if (same_h(nc, st->partner_ped)) ok = true;
                    else if (same_h(nc, st->npc_ped)) ok = st->npc_exists;
                    else if (same_h(nc, st->veh_a)) ok = st->veh_a_exists;
                    else if (same_h(nc, st->veh_b)) ok = st->veh_b_exists;
                    ret_u64(ok ? 1u : 0u);
                } else if (hash == natives::hash::GET_ENTITY_COORDS) {
                    if (same_h(nc, st->npc_ped)) ret_vec3(st->npc_pos);
                    else ret_vec3(st->player_pos);
                } else if (hash == natives::hash::GET_ENTITY_FORWARD_VECTOR) {
                    if (same_h(nc, st->npc_ped)) ret_vec3(st->npc_fwd);
                    else ret_vec3(st->player_fwd);
                } else if (hash == natives::hash::GET_ENTITY_HEADING) {
                    ret_u64(0u);
                } else if (hash == natives::hash::GET_PED_MAX_HEALTH) {
                    ret_u64(250u);
                } else if (hash == natives::hash::SET_ENTITY_HEALTH) {
                    if (same_h(nc, st->npc_ped) && nc->arg_count == 7u) {
                        ++st->npc_heal_calls;
                    }
                } else if (hash == natives::hash::CLEAR_PED_BLOOD_DAMAGE) {
                    if (same_h(nc, st->npc_ped)) ++st->npc_blood_clear_calls;
                } else if (hash == natives::hash::CLEAR_PED_WETNESS) {
                    if (same_h(nc, st->npc_ped)) ++st->npc_wet_clear_calls;
                } else if (hash == natives::hash::SET_ENTITY_COORDS_HEADING_NO_OFF) {
                    if (same_h(nc, st->npc_ped)) {
                        ++st->npc_bring_calls;
                        st->last_npc_moved_pos = unpack_vec3(nc, 2u);
                    } else if (same_h(nc, st->player_ped)) {
                        ++st->player_tp_calls;
                        st->last_player_tp_pos = unpack_vec3(nc, 2u);
                    }
                } else if (hash == natives::hash::DELETE_PED) {
                    ++st->delete_ped_calls;
                    if (nc->arg_count >= 1u && nc->args[0] != 0u) {
                        auto* ptr = reinterpret_cast<natives::AlignedHandle*>(static_cast<uintptr_t>(nc->args[0]));
                        const vise::NativeHandle h = ptr->to_handle();
                        st->deleted_peds.push_back(h);
                        if (h.lo == st->npc_ped.lo && h.hi == st->npc_ped.hi) {
                            st->npc_exists = false;
                        }
                        ptr->lo = 0u;
                        ptr->hi = 0u;
                    }
                } else if (hash == natives::hash::DELETE_ENTITY_DEFERRED) {
                    if (same_h(nc, st->veh_a)) st->veh_a_exists = false;
                    else if (same_h(nc, st->veh_b)) st->veh_b_exists = false;
                } else if (hash == natives::hash::BLIP_ADD_FOR_COORDS) {
                    CHECK(nc->arg_count == 3u);
                    ++st->add_coord_blip_calls;
                    const int32_t id = st->next_blip_id++;
                    st->live_blips.insert(id);
                    ret_u64(static_cast<uint64_t>(id));
                } else if (hash == natives::hash::BLIP_ADD_FOR_ENTITY) {
                    CHECK(nc->arg_count == 8u);
                    ++st->add_entity_blip_calls;
                    const int32_t id = st->next_blip_id++;
                    st->live_blips.insert(id);
                    ret_u64(static_cast<uint64_t>(id));
                } else if (hash == natives::hash::DOES_BLIP_EXIST) {
                    const int32_t id = (nc->arg_count >= 1u) ? static_cast<int32_t>(nc->args[0]) : 0;
                    ret_u64(st->live_blips.count(id) > 0u ? 1u : 0u);
                } else if (hash == natives::hash::REMOVE_BLIP) {
                    ++st->remove_blip_calls;
                    if (nc->arg_count >= 1u && nc->args[0] != 0u) {
                        auto* ptr = reinterpret_cast<int32_t*>(static_cast<uintptr_t>(nc->args[0]));
                        st->live_blips.erase(*ptr);
                        *ptr = 0; // Mirrors 1.0.2.1 dword [rsi] = 0
                    }
                } else if (hash == natives::hash::BLIP_OVERRIDE_COLOUR) {
                    CHECK(nc->arg_count == 3u);
                    ++st->color_override_calls;
                    ret_u64(1u);
                } else if (hash == natives::hash::SET_BLIP_SCALE) {
                    ret_u64(1u);
                } else if (hash == natives::hash::CREATE_CAMERA_WITH_PARAMS || hash == natives::hash::CREATE_CAMERA) {
                    st->active_cam_id = st->next_cam_id++;
                    ret_u64(static_cast<uint64_t>(st->active_cam_id));
                } else if (hash == natives::hash::DOES_CAM_EXIST) {
                    const int32_t cid = (nc->arg_count >= 1u) ? static_cast<int32_t>(nc->args[0]) : -1;
                    ret_u64((st->active_cam_id >= 0 && cid == st->active_cam_id) ? 1u : 0u);
                } else if (hash == natives::hash::DESTROY_CAM) {
                    st->active_cam_id = -1;
                } else if (hash == natives::hash::GET_GAMEPLAY_CAM_COORD ||
                           hash == natives::hash::GET_GAMEPLAY_CAM_ROT) {
                    ret_vec3({10.0f, 20.0f, 30.0f});
                } else if (hash == natives::hash::GET_GAMEPLAY_CAM_FOV) {
                    uint32_t bits = 0u;
                    const float fov = 60.0f;
                    std::memcpy(&bits, &fov, sizeof(bits));
                    ret_u64(bits);
                }
                return VISE_OK;
            }
        };

        Wave10Mock mock{};
        vise_host_api_v1 host{};
        host.size = sizeof(host);
        host.abi_major = VISE_ABI_MAJOR;
        host.abi_minor = VISE_ABI_MINOR;
        host.ctx = &mock;
        host.log = &Wave10Mock::log_fn;
        host.query_capability = &Wave10Mock::query_cap_fn;
        host.invoke_native = &Wave10Mock::invoke_fn;

        Trainer trainer;
        std::vector<std::string> toasts;
        trainer.set_toast_sink([&](std::string msg) { toasts.push_back(std::move(msg)); });
        trainer.attach_host(&host);
        trainer.on_script_tick(0.016);

        // 2a. Bookmark Blips: creation, add/delete sync, toggle-OFF removal, and shutdown zero-leak.
        CHECK(!trainer.show_bookmark_blips_enabled());
        CHECK(mock.live_blips.empty());

        TrainerTestAccess::seed_bookmark(trainer, 10.0f, 20.0f, 30.0f, "Vice Pier");
        TrainerTestAccess::seed_bookmark(trainer, 40.0f, 50.0f, 60.0f, "Ocean Beach");
        trainer.on_script_tick(0.016);
        CHECK(mock.live_blips.empty()); // Still OFF

        const MenuPage world_page = trainer.build_page("world");
        const MenuRow* bm_blip_world = find_row(world_page, "Show Bookmark Blips on Minimap");
        const MenuPage saved_page = trainer.build_page("tp_saved");
        const MenuRow* bm_blip_saved = find_row(saved_page, "Show Bookmark Blips on Minimap");
        CHECK(bm_blip_world != nullptr && bm_blip_world->kind == RowKind::Toggle && !bm_blip_world->bool_val);
        CHECK(bm_blip_saved != nullptr && bm_blip_saved->kind == RowKind::Toggle && !bm_blip_saved->bool_val);

        bm_blip_saved->on_toggle(true);
        trainer.on_script_tick(0.016);
        CHECK(trainer.show_bookmark_blips_enabled());
        CHECK(mock.live_blips.size() == 2u);
        CHECK(TrainerTestAccess::tracked_bookmark_blip_count(trainer) == 2u);
        CHECK(mock.add_coord_blip_calls == 2);

        // Adding a 3rd bookmark syncs cleanly without recreating the first 2.
        TrainerTestAccess::seed_bookmark(trainer, 70.0f, 80.0f, 90.0f, "Starfish Island");
        trainer.on_script_tick(0.016);
        CHECK(mock.live_blips.size() == 3u);
        CHECK(mock.add_coord_blip_calls == 3);

        // Deleting 1 bookmark removes only that 1 blip cleanly.
        CHECK(TrainerTestAccess::remove_bookmark_at(trainer, 1u));
        trainer.on_script_tick(0.016);
        CHECK(mock.live_blips.size() == 2u);
        CHECK(TrainerTestAccess::tracked_bookmark_blip_count(trainer) == 2u);

        // Toggle OFF -> removes ALL bookmark blips cleanly.
        bm_blip_world->on_toggle(false);
        trainer.on_script_tick(0.016);
        CHECK(!trainer.show_bookmark_blips_enabled());
        CHECK(mock.live_blips.empty());
        CHECK(TrainerTestAccess::tracked_bookmark_blip_count(trainer) == 0u);

        // 2b. Spawned Vehicle Blips: attach, delete cleanup, toggle-OFF removal.
        const MenuPage vopts = trainer.build_page("veh_spawn_opts");
        const MenuRow* tag_veh_row = find_row(vopts, "Tag Spawned Vehicles on Minimap");
        CHECK(tag_veh_row != nullptr && tag_veh_row->kind == RowKind::Toggle && !tag_veh_row->bool_val);

        tag_veh_row->on_toggle(true);
        trainer.on_script_tick(0.016);
        CHECK(trainer.tag_spawned_vehicles_blip_enabled());

        TrainerTestAccess::attach_vehicle_blip(trainer, mock.veh_a);
        TrainerTestAccess::attach_vehicle_blip(trainer, mock.veh_b);
        CHECK(mock.live_blips.size() == 2u);
        CHECK(TrainerTestAccess::tracked_vehicle_blip_count(trainer) == 2u);
        CHECK(mock.add_entity_blip_calls == 2);

        // Delete veh_a (simulated world deletion) -> tick prunes veh_a's blip cleanly.
        mock.veh_a_exists = false;
        trainer.on_script_tick(0.016);
        CHECK(mock.live_blips.size() == 1u);
        CHECK(TrainerTestAccess::tracked_vehicle_blip_count(trainer) == 1u);

        // Toggle OFF -> removes remaining vehicle blip cleanly.
        tag_veh_row->on_toggle(false);
        trainer.on_script_tick(0.016);
        CHECK(mock.live_blips.empty());
        CHECK(TrainerTestAccess::tracked_vehicle_blip_count(trainer) == 0u);

        // Re-enable both blips and verify shutdown_restore() leaks ZERO blips.
        bm_blip_saved->on_toggle(true);
        tag_veh_row->on_toggle(true);
        trainer.on_script_tick(0.016);
        TrainerTestAccess::attach_vehicle_blip(trainer, mock.veh_b);
        CHECK(mock.live_blips.size() == 3u); // 2 bookmarks + 1 vehicle

        // 2c. Edge-triggered First-Person quick hotkey + Freecam mutual exclusion.
        toasts.clear();
        // Suppressed when unfocused or menu search active (holding across boundary must NOT fire).
        TrainerTestAccess::poll_quick_hotkeys(trainer, /*fg=*/false, false, false, false, false, false, true);
        TrainerTestAccess::poll_quick_hotkeys(trainer, /*fg=*/true,  false, false, false, false, false, true);
        trainer.on_script_tick(0.016);
        CHECK(!trainer.is_first_person_active());
        CHECK(toasts.empty());

        // Release, then press First-Person hotkey & hold across 2 polls -> fires ONCE (no double-toggle).
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, false, false);
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, false, true);
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, false, true);
        trainer.on_script_tick(0.016);
        CHECK(trainer.is_first_person_active());
        CHECK(toasts.size() == 1u && toasts.back() == "First-Person View ON");

        // Mutual exclusion: pressing Freecam hotkey disables First-Person & enables Freecam.
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, false, false);
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, true,  false, false, false);
        trainer.on_script_tick(0.016);
        CHECK(trainer.is_freecam_active());
        CHECK(!trainer.is_first_person_active());

        // Mutual exclusion reverse: pressing First-Person hotkey disables Freecam & enables First-Person.
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, false, false);
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, false, true);
        trainer.on_script_tick(0.016);
        CHECK(trainer.is_first_person_active());
        CHECK(!trainer.is_freecam_active());
        CHECK(!toasts.empty() && toasts.back().find("Freecam disabled") != std::string::npos);

        // Toggle First-Person OFF via hotkey.
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, false, false);
        TrainerTestAccess::poll_quick_hotkeys(trainer, true, false, false, false, false, false, true);
        trainer.on_script_tick(0.016);
        CHECK(!trainer.is_first_person_active());

        // 2d. Nearby NPC Inspector & Quick Actions (Bring, Teleport To, Heal, Delete protection).
        TrainerTestAccess::seed_morphed_state(
            trainer, mock.orig_protag_ped, 0xB7431D4F0C0A634FULL, scarlett::kPersCharJason, {});

        std::vector<NearbyPedEntry> seeded_npcs = {
            {mock.npc_ped,         0x905A787467808668ULL, "Vice City Police Officer", 14.5f},
            {mock.player_ped,      0xB7431D4F0C0A634FULL, "Player Ped",               0.0f},
            {mock.orig_protag_ped, 0xB7431D4F0C0A634FULL, "Jason (Preserved)",        5.0f},
            {mock.partner_ped,     0xA6B910D64A400959ULL, "Lucia (Partner)",          8.0f},
        };
        TrainerTestAccess::seed_nearby_npcs(trainer, seeded_npcs, {{120, 250}, {250, 250}, {250, 250}, {250, 250}});

        const MenuPage npc_page = trainer.build_page("model_nearby_act_0");
        CHECK(!npc_page.bindable); // Addressed by list position (#219).
        {
            MenuUi ui{};
            ui.set_page_builder([&trainer](const std::string& id) { return trainer.build_page(id); });
            CHECK(ui.run_row_by_id("model_nearby_act_0/become_this_npc").status ==
                  RowRunOutcome::Status::NotBindable);
        }
        CHECK(find_row(npc_page, "Model Name") != nullptr);
        CHECK(find_row(npc_page, "MM3-64 Hash") != nullptr);
        const MenuRow* dist_hp_row = find_row(npc_page, "Distance & Health");
        CHECK(dist_hp_row != nullptr && dist_hp_row->right_text.find("HP 120 / 250") != std::string::npos);
        CHECK(find_row(npc_page, "Become This NPC") != nullptr);
        CHECK(find_row(npc_page, "Copy Outfit from This NPC") != nullptr);
        const MenuRow* tp_npc_row    = find_row(npc_page, "Teleport To NPC");
        const MenuRow* bring_npc_row = find_row(npc_page, "Bring NPC Here");
        const MenuRow* heal_npc_row  = find_row(npc_page, "Heal NPC");
        const MenuRow* guard_npc_row = find_row(npc_page, "Spawn Copy as Bodyguard");
        const MenuRow* del_npc_row   = find_row(npc_page, "Delete NPC");
        CHECK(tp_npc_row != nullptr && tp_npc_row->on_activate);
        CHECK(bring_npc_row != nullptr && bring_npc_row->on_activate);
        CHECK(heal_npc_row != nullptr && heal_npc_row->on_activate);
        CHECK(guard_npc_row != nullptr && guard_npc_row->on_activate);
        CHECK(del_npc_row != nullptr && del_npc_row->on_activate);

        // Bring NPC Here -> moves NPC ~2m in front of player_pos (100, 200, 10) along player_fwd (0, 1, 0) -> (100, 202, 10.1).
        bring_npc_row->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(mock.npc_bring_calls == 1);
        CHECK(std::fabs(mock.last_npc_moved_pos.x - 100.0f) < 0.05f);
        CHECK(std::fabs(mock.last_npc_moved_pos.y - 202.0f) < 0.05f);

        // Teleport To NPC -> moves player ped ~2m behind npc_pos (130, 240, 10) along npc_fwd (1, 0, 0) -> (128, 240, 10.1).
        tp_npc_row->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(mock.player_tp_calls == 1);
        CHECK(std::fabs(mock.last_player_tp_pos.x - 128.0f) < 0.05f);
        CHECK(std::fabs(mock.last_player_tp_pos.y - 240.0f) < 0.05f);

        // Heal NPC -> calls 7-cell SET_ENTITY_HEALTH + clears blood/wetness & updates inspected HP to 250/250.
        heal_npc_row->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(mock.npc_heal_calls == 1);
        CHECK(mock.npc_blood_clear_calls == 1);
        CHECK(mock.npc_wet_clear_calls == 1);
        const MenuPage npc_page_healed = trainer.build_page("model_nearby_act_0");
        const MenuRow* dist_hp_after = find_row(npc_page_healed, "Distance & Health");
        CHECK(dist_hp_after != nullptr && dist_hp_after->right_text.find("HP 250 / 250") != std::string::npos);

        // Delete protection: MUST refuse player ped (idx 1), preserved original protagonist (idx 2), and partner (idx 3)!
        trainer.delete_nearby_npc(1u);
        trainer.delete_nearby_npc(2u);
        trainer.delete_nearby_npc(3u);
        trainer.on_script_tick(0.016);
        CHECK(mock.delete_ped_calls == 0);
        CHECK(trainer.nearby_npcs_snapshot().size() == 4u);

        // Delete allowed for normal NPC (idx 0) -> calls DELETE_PED and prunes from cache.
        del_npc_row->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(mock.delete_ped_calls == 1);
        CHECK(!mock.npc_exists);
        CHECK(trainer.nearby_npcs_snapshot().size() == 3u);

        // Final shutdown_restore() MUST remove ALL active blips (0 leaked blips!).
        trainer.shutdown_restore();
        CHECK(mock.live_blips.empty());
        CHECK(TrainerTestAccess::tracked_bookmark_blip_count(trainer) == 0u);
        CHECK(TrainerTestAccess::tracked_vehicle_blip_count(trainer) == 0u);
        trainer.detach_host();
    }
}

void test_wave11_carry_telekinesis_footer_hint_and_shutdown_audit() {
    using namespace vise_menu;

    auto find_row = [](const MenuPage& page, const char* label) -> const MenuRow* {
        for (const auto& r : page.rows) {
            if (r.label == label) return &r;
        }
        return nullptr;
    };

    // 1. Large-page footer navigation hint (> 24 selectable rows renders PgUp/PgDn: Fast cleanly without clipping).
    {
        IMGUI_CHECKVERSION();
        ImGuiContext* ctx = ImGui::CreateContext();
        ImGui::SetCurrentContext(ctx);
        ImGuiIO& io = ImGui::GetIO();
        io.IniFilename = nullptr;
        io.DisplaySize = ImVec2(1280.0f, 720.0f);
        io.DeltaTime = 1.0f / 60.0f;

        ImFont* font = io.Fonts->AddFontDefault();
        unsigned char* tex_pixels = nullptr;
        int tex_w = 0;
        int tex_h = 0;
        io.Fonts->GetTexDataAsRGBA32(&tex_pixels, &tex_w, &tex_h);

        auto render_page_vtx = [&](int row_count, bool gamepad_on, float screen_w, float screen_h,
                                   MenuPanelBounds& out_bounds) -> int {
            MenuUi ui{};
            MenuSettings cfg = ui.settings();
            cfg.gamepad_enabled = gamepad_on;
            ui.set_settings(cfg);
            ui.set_open(true);
            ui.set_page_builder([row_count](const std::string& id) {
                MenuPage page{};
                page.id = id;
                page.subtitle = "CATALOG";
                for (int i = 0; i < row_count; ++i) {
                    MenuRow r = make_action("Entry " + std::to_string(i));
                    r.description = "Catalog item description";
                    page.rows.push_back(std::move(r));
                }
                return page;
            });

            io.DisplaySize = ImVec2(screen_w, screen_h);
            ImGui::NewFrame();
            ImDrawList* dl = ImGui::GetBackgroundDrawList();
            const int before = dl->VtxBuffer.Size;
            HudState hud{};
            ui.render(dl, screen_w, screen_h, font, font, font, hud, 1.0f / 60.0f);
            const int after = dl->VtxBuffer.Size;
            out_bounds = ui.menu_panel_bounds(screen_w, screen_h);
            ImGui::EndFrame();
            return after - before;
        };

        // 24 rows (at threshold) vs 25 rows (> 24 triggers "PgUp/PgDn: Fast" hint with additional glyphs).
        // Both pages cap visible list rows at 12 and both are auto-searchable, so vertex delta isolates footer hint!
        MenuPanelBounds b_small_gp{}, b_large_gp{};
        const int vtx_24_gp = render_page_vtx(24, true, 1280.0f, 720.0f, b_small_gp);
        const int vtx_25_gp = render_page_vtx(25, true, 1280.0f, 720.0f, b_large_gp);
        CHECK(vtx_25_gp > vtx_24_gp);
        CHECK(b_large_gp.x >= 0.0f && b_large_gp.y >= 0.0f);
        CHECK(b_large_gp.x + b_large_gp.width <= 1280.0f + 0.5f);
        CHECK(b_large_gp.y + b_large_gp.height <= 720.0f + 0.5f);

        // Narrow 1024x768 panel in keyboard-only mode also renders cleanly inside bounds.
        MenuPanelBounds b_large_kb{};
        const int vtx_40_kb = render_page_vtx(40, false, 1024.0f, 768.0f, b_large_kb);
        CHECK(vtx_40_kb > 100);
        CHECK(b_large_kb.x + b_large_kb.width <= 1024.0f + 0.5f);
        CHECK(b_large_kb.y + b_large_kb.height <= 768.0f + 0.5f);

        ImGui::DestroyContext(ctx);
    }

    // 2. Carry / Telekinesis Throw + Protection + Full shutdown_restore() Audit under Mock Host.
    {
        struct EntState {
            vise::NativeHandle handle{};
            vise::Vec3 pos{};
            vise::Vec3 vel{};
            bool is_ped = false;
            bool is_veh = false;
            bool is_player = false;
            bool exists = true;
            bool dead = false;
            bool collision = true;
            bool frozen = false;
            bool ped_gravity = true;
            bool veh_gravity = true;
            bool invincible = false;
            bool visible = true;
            bool alpha_reset = false;
            vise::NativeHandle driver{};
        };

        struct CarryAuditMock {
            vise::NativeHandle active_ped{0xF101ULL, 0xE101ULL};
            vise::NativeHandle orig_protag{0xF102ULL, 0xE102ULL};
            vise::NativeHandle temp_morphed_ped{0xF103ULL, 0xE103ULL};
            vise::NativeHandle player_veh{0xF201ULL, 0xE201ULL};
            vise::NativeHandle prev_land_veh{0xF202ULL, 0xE202ULL};
            vise::NativeHandle npc_a{0xF301ULL, 0xE301ULL};
            vise::NativeHandle veh_a{0xF401ULL, 0xE401ULL};
            vise::NativeHandle veh_with_protag{0xF402ULL, 0xE402ULL};

            vise::Vec3 cam_pos{100.0f, 200.0f, 12.0f};
            // rot_rad = {0, 0, 0} -> cam_rot_rad_to_forward = {0, 1, 0} (exact +Y forward)
            vise::Vec3 cam_rot{0.0f, 0.0f, 0.0f};

            bool ground_probe_hit = false;
            float ground_probe_z = 12.0f;

            std::vector<EntState> ents;
            std::vector<uint64_t> ped_scr_array;
            std::vector<uint64_t> veh_scr_array;

            int32_t next_cam_id = 300;
            std::unordered_set<int32_t> live_cams;
            bool rendering_script_cams = false;

            int32_t next_blip_id = 700;
            std::unordered_set<int32_t> live_blips;

            float last_time_scale = 1.0f;
            bool weather_frozen = false;
            uint32_t weather_prev = 0x11111111u;
            uint32_t weather_next = 0x11111111u;
            int set_weather_frozen_false_calls = 0;
            int change_player_to_ped_calls = 0;
            int set_coords_calls_on_carried = 0;
            int lift_coords_calls = 0;

            void rebuild_arrays() {
                ped_scr_array.assign(5u, 0u);
                veh_scr_array.assign(5u, 0u);
                uint64_t pcnt = 0u;
                uint64_t vcnt = 0u;
                for (const auto& e : ents) {
                    if (!e.exists) continue;
                    if (e.is_ped) {
                        ped_scr_array.push_back(e.handle.lo);
                        ped_scr_array.push_back(e.handle.hi);
                        ++pcnt;
                    } else if (e.is_veh) {
                        veh_scr_array.push_back(e.handle.lo);
                        veh_scr_array.push_back(e.handle.hi);
                        ++vcnt;
                    }
                }
                ped_scr_array[2] = pcnt;
                veh_scr_array[2] = vcnt;
            }

            EntState* find_ent(vise::NativeHandle h) noexcept {
                for (auto& e : ents) {
                    if (e.handle.lo == h.lo && e.handle.hi == h.hi) return &e;
                }
                return nullptr;
            }

            static void log_fn(void*, vise_log_level_t, vise_str_view_t) {}
            static vise_status_t query_cap_fn(void*, vise_str_view_t, int32_t* out) {
                if (out) *out = 1;
                return VISE_OK;
            }
            static vise::Vec3 unpack_vec3(const vise_native_ctx_v1* nc, uint32_t off) noexcept {
                vise::Vec3 out{};
                if (nc->arg_count < off + 2u) return out;
                const uint32_t bx = static_cast<uint32_t>(nc->args[off] & 0xFFFFFFFFu);
                const uint32_t by = static_cast<uint32_t>(nc->args[off] >> 32u);
                const uint32_t bz = static_cast<uint32_t>(nc->args[off + 1u] & 0xFFFFFFFFu);
                std::memcpy(&out.x, &bx, sizeof(out.x));
                std::memcpy(&out.y, &by, sizeof(out.y));
                std::memcpy(&out.z, &bz, sizeof(out.z));
                return out;
            }
            static float unpack_f32(uint64_t raw) noexcept {
                const uint32_t bits = static_cast<uint32_t>(raw & 0xFFFFFFFFu);
                float f = 0.0f;
                std::memcpy(&f, &bits, sizeof(f));
                return f;
            }
            static vise_status_t invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
                auto* st = static_cast<CarryAuditMock*>(ctx);
                nc->return_count = 0u;
                auto ret_u64 = [&](uint64_t v) { nc->returns[0] = v; nc->return_count = 1u; };
                auto ret_handle = [&](vise::NativeHandle h) {
                    nc->returns[0] = h.lo;
                    nc->returns[1] = h.hi;
                    nc->return_count = 2u;
                };
                auto ret_vec3 = [&](vise::Vec3 v) {
                    uint32_t bx = 0u, by = 0u, bz = 0u;
                    std::memcpy(&bx, &v.x, sizeof(bx));
                    std::memcpy(&by, &v.y, sizeof(by));
                    std::memcpy(&bz, &v.z, sizeof(bz));
                    nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
                    nc->returns[1] = static_cast<uint64_t>(bz);
                    nc->return_count = 2u;
                };
                auto arg_h = [&](uint32_t off = 0u) -> vise::NativeHandle {
                    if (nc->arg_count < off + 2u) return {};
                    return {nc->args[off], nc->args[off + 1u]};
                };

                if (hash == natives::hash::PLAYER_PED_ID || hash == natives::hash::GET_PLAYER_PED) {
                    ret_handle(st->active_ped);
                } else if (hash == natives::hash::PLAYER_ID) {
                    ret_u64(0u);
                } else if (hash == natives::hash::GET_VEHICLE_PED_IS_USING) {
                    const vise::NativeHandle p = arg_h();
                    if (p.lo == st->active_ped.lo && p.hi == st->active_ped.hi) {
                        const EntState* pv = st->find_ent(st->player_veh);
                        ret_handle((pv != nullptr && pv->exists && pv->driver.lo == p.lo && pv->driver.hi == p.hi)
                                       ? st->player_veh
                                       : vise::NativeHandle{});
                    } else {
                        ret_handle({});
                    }
                } else if (hash == natives::hash::DOES_ENTITY_EXIST) {
                    const EntState* e = st->find_ent(arg_h());
                    ret_u64((e != nullptr && e->exists) ? 1u : 0u);
                } else if (hash == natives::hash::IS_ENTITY_DEAD) {
                    const EntState* e = st->find_ent(arg_h());
                    ret_u64((e != nullptr && e->dead) ? 1u : 0u);
                } else if (hash == natives::hash::GET_ENTITY_HEALTH) {
                    const EntState* e = st->find_ent(arg_h());
                    ret_u64((e != nullptr && !e->dead) ? 200u : 0u);
                } else if (hash == natives::hash::IS_PED_A_PLAYER) {
                    const EntState* e = st->find_ent(arg_h());
                    ret_u64((e != nullptr && e->is_player) ? 1u : 0u);
                } else if (hash == natives::hash::IS_ENTITY_A_VEHICLE) {
                    const EntState* e = st->find_ent(arg_h());
                    ret_u64((e != nullptr && e->is_veh) ? 1u : 0u);
                } else if (hash == natives::hash::GET_ENTITY_COORDS) {
                    const EntState* e = st->find_ent(arg_h());
                    ret_vec3(e != nullptr ? e->pos : vise::Vec3{});
                } else if (hash == natives::hash::GET_ENTITY_FORWARD_VECTOR) {
                    ret_vec3({0.0f, 1.0f, 0.0f});
                } else if (hash == natives::hash::GET_ENTITY_HEADING) {
                    ret_u64(0u);
                } else if (hash == natives::hash::GET_PED_BONE_COORDS) {
                    const EntState* e = st->find_ent(arg_h());
                    ret_vec3(e != nullptr ? vise::Vec3{e->pos.x, e->pos.y, e->pos.z + 0.65f} : vise::Vec3{});
                } else if (hash == natives::hash::GET_PED_IN_VEHICLE_SEAT) {
                    const EntState* e = st->find_ent(arg_h());
                    const int32_t seat = nc->arg_count >= 3u ? static_cast<int32_t>(nc->args[2]) : -2;
                    if (e != nullptr && e->exists && seat == -1 && e->driver.valid()) {
                        const EntState* drv = st->find_ent(e->driver);
                        ret_handle((drv != nullptr && drv->exists) ? e->driver : vise::NativeHandle{});
                    } else {
                        ret_handle({});
                    }
                } else if (hash == natives::hash::GET_PED_NEARBY_PEDS) {
                    st->rebuild_arrays();
                    if (nc->arg_count >= 3u && nc->args[2] != 0u) {
                        auto* buf = reinterpret_cast<uint64_t*>(static_cast<uintptr_t>(nc->args[2]));
                        buf[0] = reinterpret_cast<uintptr_t>(st->ped_scr_array.data());
                    }
                } else if (hash == natives::hash::GET_PED_NEARBY_VEHICLES) {
                    st->rebuild_arrays();
                    if (nc->arg_count >= 3u && nc->args[2] != 0u) {
                        auto* buf = reinterpret_cast<uint64_t*>(static_cast<uintptr_t>(nc->args[2]));
                        buf[0] = reinterpret_cast<uintptr_t>(st->veh_scr_array.data());
                    }
                } else if (hash == natives::hash::GET_GAMEPLAY_CAM_COORD) {
                    ret_vec3(st->cam_pos);
                } else if (hash == natives::hash::GET_GAMEPLAY_CAM_ROT) {
                    ret_vec3(st->cam_rot);
                } else if (hash == natives::hash::GET_GAMEPLAY_CAM_FOV) {
                    const float fov = 60.0f;
                    uint32_t bits = 0u;
                    std::memcpy(&bits, &fov, sizeof(bits));
                    ret_u64(bits);
                } else if (hash == natives::hash::GET_GROUND_Z_AND_NORMAL) {
                    if (st->ground_probe_hit && nc->arg_count >= 4u && nc->args[2] != 0u) {
                        *reinterpret_cast<float*>(static_cast<uintptr_t>(nc->args[2])) = st->ground_probe_z;
                        ret_u64(1u);
                    } else {
                        ret_u64(0u);
                    }
                } else if (hash == natives::hash::SET_ENTITY_COLLISION) {
                    if (EntState* e = st->find_ent(arg_h())) {
                        e->collision = (nc->arg_count >= 3u && nc->args[2] != 0u);
                    }
                } else if (hash == natives::hash::FREEZE_ENTITY_POSITION) {
                    if (EntState* e = st->find_ent(arg_h())) {
                        e->frozen = (nc->arg_count >= 3u && nc->args[2] != 0u);
                    }
                } else if (hash == natives::hash::SET_ENTITY_COORDS_NO_OFFSET) {
                    if (EntState* e = st->find_ent(arg_h())) {
                        const vise::Vec3 np = unpack_vec3(nc, 2u);
                        if (st->ground_probe_hit && np.z > st->ground_probe_z + 0.9f) {
                            ++st->lift_coords_calls;
                        }
                        e->pos = np;
                        ++st->set_coords_calls_on_carried;
                    }
                } else if (hash == natives::hash::SET_ENTITY_VELOCITY) {
                    if (EntState* e = st->find_ent(arg_h())) {
                        e->vel = unpack_vec3(nc, 2u);
                    }
                } else if (hash == natives::hash::SET_ENTITY_HAS_GRAVITY) {
                    if (EntState* e = st->find_ent(arg_h())) {
                        e->ped_gravity = (nc->arg_count >= 3u && nc->args[2] != 0u);
                    }
                } else if (hash == natives::hash::SET_VEHICLE_GRAVITY) {
                    if (EntState* e = st->find_ent(arg_h())) {
                        e->veh_gravity = (nc->arg_count >= 3u && nc->args[2] != 0u);
                    }
                } else if (hash == natives::hash::SET_ENTITY_INVINCIBLE) {
                    if (EntState* e = st->find_ent(arg_h())) {
                        e->invincible = (nc->arg_count >= 3u && nc->args[2] != 0u);
                    }
                } else if (hash == natives::hash::SET_ENTITY_VISIBLE || hash == natives::hash::SET_ENTITY_VISIBLE_REAL) {
                    if (EntState* e = st->find_ent(arg_h())) {
                        e->visible = (nc->arg_count >= 3u && nc->args[2] != 0u);
                    }
                } else if (hash == natives::hash::RESET_ENTITY_ALPHA) {
                    if (EntState* e = st->find_ent(arg_h())) {
                        e->alpha_reset = true;
                        e->visible = true;
                    }
                } else if (hash == natives::hash::SET_ENTITY_ALPHA) {
                    if (EntState* e = st->find_ent(arg_h())) {
                        const int32_t a = nc->arg_count >= 3u ? static_cast<int32_t>(nc->args[2]) : 255;
                        e->visible = (a > 0);
                    }
                } else if (hash == natives::hash::CHANGE_PLAYER_TO_PED) {
                    const vise::NativeHandle target_p = arg_h(1u);
                    if (EntState* e = st->find_ent(target_p)) {
                        if (EntState* old = st->find_ent(st->active_ped)) {
                            old->is_player = false;
                        }
                        st->active_ped = target_p;
                        e->is_player = true;
                        ++st->change_player_to_ped_calls;
                        ret_u64(1u);
                    } else {
                        ret_u64(0u);
                    }
                } else if (hash == natives::hash::DELETE_PED) {
                    if (nc->arg_count >= 1u && nc->args[0] != 0u) {
                        auto* ptr = reinterpret_cast<natives::AlignedHandle*>(static_cast<uintptr_t>(nc->args[0]));
                        if (EntState* e = st->find_ent(ptr->to_handle())) {
                            e->exists = false;
                        }
                        ptr->lo = 0u;
                        ptr->hi = 0u;
                    }
                } else if (hash == natives::hash::CREATE_CAMERA_WITH_PARAMS || hash == natives::hash::CREATE_CAMERA) {
                    const int32_t cid = st->next_cam_id++;
                    st->live_cams.insert(cid);
                    ret_u64(static_cast<uint64_t>(cid));
                } else if (hash == natives::hash::DOES_CAM_EXIST) {
                    const int32_t cid = (nc->arg_count >= 1u) ? static_cast<int32_t>(nc->args[0]) : -1;
                    ret_u64(st->live_cams.count(cid) > 0u ? 1u : 0u);
                } else if (hash == natives::hash::DESTROY_CAM) {
                    const int32_t cid = (nc->arg_count >= 1u) ? static_cast<int32_t>(nc->args[0]) : -1;
                    st->live_cams.erase(cid);
                } else if (hash == natives::hash::RENDER_SCRIPT_CAMS) {
                    st->rendering_script_cams = (nc->arg_count >= 1u && nc->args[0] != 0u);
                } else if (hash == natives::hash::BLIP_ADD_FOR_COORDS || hash == natives::hash::BLIP_ADD_FOR_ENTITY) {
                    const int32_t bid = st->next_blip_id++;
                    st->live_blips.insert(bid);
                    ret_u64(static_cast<uint64_t>(bid));
                } else if (hash == natives::hash::DOES_BLIP_EXIST) {
                    const int32_t bid = (nc->arg_count >= 1u) ? static_cast<int32_t>(nc->args[0]) : 0;
                    ret_u64(st->live_blips.count(bid) > 0u ? 1u : 0u);
                } else if (hash == natives::hash::REMOVE_BLIP) {
                    if (nc->arg_count >= 1u && nc->args[0] != 0u) {
                        auto* ptr = reinterpret_cast<int32_t*>(static_cast<uintptr_t>(nc->args[0]));
                        st->live_blips.erase(*ptr);
                        *ptr = 0;
                    }
                } else if (hash == natives::hash::SET_TIME_SCALE) {
                    if (nc->arg_count >= 1u) {
                        st->last_time_scale = unpack_f32(nc->args[0]);
                    }
                } else if (hash == natives::hash::GET_CURR_WEATHER_STATE) {
                    if (nc->arg_count >= 3u) {
                        if (nc->args[0]) *reinterpret_cast<uint32_t*>(static_cast<uintptr_t>(nc->args[0])) = st->weather_prev;
                        if (nc->args[1]) *reinterpret_cast<uint32_t*>(static_cast<uintptr_t>(nc->args[1])) = st->weather_next;
                        if (nc->args[2]) *reinterpret_cast<float*>(static_cast<uintptr_t>(nc->args[2])) = 0.0f;
                    }
                } else if (hash == natives::hash::GET_WEATHER_TYPE_FROZEN) {
                    ret_u64(st->weather_frozen ? 1u : 0u);
                } else if (hash == natives::hash::SET_CURR_WEATHER_STATE) {
                    if (nc->arg_count >= 4u) {
                        st->weather_prev = static_cast<uint32_t>(nc->args[0]);
                        st->weather_next = static_cast<uint32_t>(nc->args[1]);
                        st->weather_frozen = (nc->args[3] != 0u);
                    }
                } else if (hash == natives::hash::SET_WEATHER_TYPE_FROZEN) {
                    const bool frz = (nc->arg_count >= 1u && nc->args[0] != 0u);
                    st->weather_frozen = frz;
                    if (!frz) {
                        ++st->set_weather_frozen_false_calls;
                    }
                }
                return VISE_OK;
            }
        };

        CarryAuditMock mock{};
        // Start with player on temp_morphed_ped while orig_protag is preserved & hidden.
        mock.active_ped = mock.temp_morphed_ped;
        mock.ents = {
            {mock.temp_morphed_ped, {100.0f, 200.0f, 10.0f}, {}, true,  false, true,  true},
            {mock.orig_protag,      {100.0f, 202.0f, 10.0f}, {}, true,  false, false, true},
            {mock.player_veh,       {100.0f, 200.0f, 10.0f}, {}, false, true,  false, true, false, true, false, true, true, false, true, false, mock.temp_morphed_ped},
            {mock.prev_land_veh,    {110.0f, 200.0f, 10.0f}, {}, false, true,  false, true, false, true, false, true, true, true,  true, false, {}},
            {mock.veh_with_protag,  {100.0f, 204.0f, 10.0f}, {}, false, true,  false, true, false, true, false, true, true, false, true, false, mock.orig_protag},
            {mock.npc_a,            {100.0f, 206.0f, 10.0f}, {}, true,  false, false, false}, // Initially absent to test protected refusal
            {mock.veh_a,            {100.0f, 209.0f, 10.0f}, {}, false, true,  false, false}, // Initially absent to test protected refusal
        };
        mock.find_ent(mock.orig_protag)->frozen = true;
        mock.find_ent(mock.orig_protag)->visible = false;
        mock.find_ent(mock.orig_protag)->collision = false;

        vise_host_api_v1 host{};
        host.size = sizeof(host);
        host.abi_major = VISE_ABI_MAJOR;
        host.abi_minor = VISE_ABI_MINOR;
        host.ctx = &mock;
        host.log = &CarryAuditMock::log_fn;
        host.query_capability = &CarryAuditMock::query_cap_fn;
        host.invoke_native = &CarryAuditMock::invoke_fn;

        Trainer trainer;
        trainer.attach_host(&host);
        TrainerTestAccess::seed_morphed_state(
            trainer, mock.orig_protag, 0xB7431D4F0C0A634FULL, scarlett::kPersCharJason, mock.temp_morphed_ped);
        trainer.on_script_tick(0.016);

        // Verify Carry submenu is reachable from both World and Weapons -> Fun Guns.
        const MenuPage world_p = trainer.build_page("world");
        const MenuPage weap_p  = trainer.build_page("weapon");
        const MenuRow* w_carry = find_row(world_p, "Carry / Telekinesis Throw");
        const MenuRow* g_carry = find_row(weap_p,  "Carry / Gravity Hold");
        CHECK(w_carry != nullptr && w_carry->kind == RowKind::Submenu && w_carry->target_menu == "world_carry");
        CHECK(g_carry != nullptr && g_carry->kind == RowKind::Submenu && g_carry->target_menu == "world_carry");

        const MenuPage carry_p = trainer.build_page("world_carry");
        const MenuRow* r_hold_tog = find_row(carry_p, "Carry / Gravity Hold");
        const MenuRow* r_pick_npc = find_row(carry_p, "Pick Up Nearest NPC");
        const MenuRow* r_pick_veh = find_row(carry_p, "Pick Up Nearest Vehicle");
        const MenuRow* r_drop     = find_row(carry_p, "Drop Gently");
        const MenuRow* r_throw    = find_row(carry_p, "Throw Forward!");
        const MenuRow* r_spd      = find_row(carry_p, "Throw Strength");
        const MenuRow* r_dist     = find_row(carry_p, "Hold Distance");
        CHECK(r_hold_tog != nullptr && r_hold_tog->kind == RowKind::Toggle);
        CHECK(r_pick_npc != nullptr && r_pick_npc->on_activate);
        CHECK(r_pick_veh != nullptr && r_pick_veh->on_activate);
        CHECK(r_drop     != nullptr && r_drop->on_activate);
        CHECK(r_throw    != nullptr && r_throw->on_activate);
        CHECK(r_spd      != nullptr && r_spd->kind == RowKind::FloatSlider);
        CHECK(r_dist     != nullptr && r_dist->kind == RowKind::FloatSlider);

        // Throw speed clamping [15..80 m/s].
        r_spd->on_float(5.0f);
        CHECK(approx_eq(trainer.carry_throw_speed(), 15.0f));
        r_spd->on_float(120.0f);
        CHECK(approx_eq(trainer.carry_throw_speed(), 80.0f));
        r_spd->on_float(65.0f);
        CHECK(approx_eq(trainer.carry_throw_speed(), 65.0f));

        // 2a. Refusal to grab player ped, preserved original protagonist, current vehicle, or protagonist's vehicle!
        // Remove prev_land_veh temporarily from nearby vehicles so only player_veh & veh_with_protag exist.
        mock.find_ent(mock.prev_land_veh)->exists = false;
        r_pick_npc->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(!trainer.is_carrying_entity());

        r_pick_veh->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(!trainer.is_carrying_entity());
        mock.find_ent(mock.prev_land_veh)->exists = true;

        // 2b. Pick up valid NPC -> holds smoothly in front of gameplay camera (cam_pos + fwd * hold_dist).
        mock.find_ent(mock.npc_a)->exists = true;
        mock.find_ent(mock.veh_a)->exists = true;
        r_dist->on_float(6.0f);
        r_pick_npc->on_activate();
        for (int i = 0; i < 20; ++i) {
            trainer.on_script_tick(0.05);
        }
        CHECK(trainer.is_carrying_entity());
        CHECK(!trainer.is_carrying_vehicle());
        {
            const EntState* npc = mock.find_ent(mock.npc_a);
            CHECK(!npc->collision);
            CHECK(npc->frozen);
            CHECK(approx_eq(npc->vel.x, 0.0f) && approx_eq(npc->vel.y, 0.0f) && approx_eq(npc->vel.z, 0.0f));
            // Target hold position = cam_pos (100, 200, 12) + {0, 1, 0} * 6 = (100, 206, 12)
            CHECK(std::fabs(npc->pos.x - 100.0f) < 0.05f);
            CHECK(std::fabs(npc->pos.y - 206.0f) < 0.05f);
            CHECK(std::fabs(npc->pos.z - 12.0f)  < 0.05f);
        }

        // 2c. Gentle Drop lifts cleanly above ground geometry and restores collision/freeze/gravity!
        mock.ground_probe_hit = true;
        mock.ground_probe_z = 12.5f;
        mock.lift_coords_calls = 0;
        r_drop->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(!trainer.is_carrying_entity());
        {
            const EntState* npc = mock.find_ent(mock.npc_a);
            CHECK(mock.lift_coords_calls >= 1);
            CHECK(npc->pos.z >= 13.5f); // 12.5 + 1.05
            CHECK(npc->collision);
            CHECK(!npc->frozen);
            CHECK(npc->ped_gravity);
            CHECK(std::fabs(npc->vel.y) < 0.01f);
        }
        mock.ground_probe_hit = false;

        // 2d. Pick up nearest Vehicle & Throw Forward! -> applies fwd * 65.0 m/s velocity cleanly.
        r_pick_veh->on_activate();
        trainer.on_script_tick(0.05);
        CHECK(trainer.is_carrying_entity());
        CHECK(trainer.is_carrying_vehicle());
        CHECK(!mock.find_ent(mock.veh_a)->collision);
        CHECK(mock.find_ent(mock.veh_a)->frozen);

        r_throw->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(!trainer.is_carrying_entity());
        {
            const EntState* va = mock.find_ent(mock.veh_a);
            CHECK(va->collision);
            CHECK(!va->frozen);
            CHECK(va->veh_gravity);
            CHECK(std::fabs(va->vel.x - 0.0f)  < 0.05f);
            CHECK(std::fabs(va->vel.y - 65.0f) < 0.05f);
            CHECK(std::fabs(va->vel.z - 0.0f)  < 0.05f);
        }

        // 2e. Auto-drop on Toggle OFF, Target Deletion, and Player Ped Death!
        r_pick_npc->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(trainer.is_carrying_entity());
        r_hold_tog->on_toggle(false);
        trainer.on_script_tick(0.016);
        CHECK(!trainer.is_carrying_entity());
        CHECK(mock.find_ent(mock.npc_a)->collision);
        CHECK(!mock.find_ent(mock.npc_a)->frozen);

        r_pick_npc->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(trainer.is_carrying_entity());
        mock.find_ent(mock.npc_a)->exists = false;
        trainer.on_script_tick(0.016);
        CHECK(!trainer.is_carrying_entity());

        r_pick_veh->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(trainer.is_carrying_entity());
        mock.find_ent(mock.active_ped)->dead = true;
        trainer.on_script_tick(0.016);
        CHECK(!trainer.is_carrying_entity());
        CHECK(mock.find_ent(mock.veh_a)->collision);
        CHECK(!mock.find_ent(mock.veh_a)->frozen);
        mock.find_ent(mock.active_ped)->dead = false;

        // 2f. Full shutdown_restore() Audit: activate EVERY major runtime state simultaneously,
        //     then call shutdown_restore() and assert ZERO leaks across cameras, blips, carry,
        //     protagonist, landing invincibility, invisibility, gravity, time scale, and weather freeze!
        // Put player on foot for scripted first-person eye cam, moving player_veh out of pickup range so veh_a (5m) is nearest.
        mock.find_ent(mock.player_veh)->driver = {};
        mock.find_ent(mock.player_veh)->pos = {250.0f, 200.0f, 10.0f};
        mock.find_ent(mock.veh_a)->pos = {100.0f, 205.0f, 10.0f};
        // Seed prior noclip landing-grace invincibility on prev_land_veh (simulating exited noclip vehicle).
        mock.find_ent(mock.prev_land_veh)->invincible = true;
        TrainerTestAccess::seed_noclip_landing_grace(trainer, mock.prev_land_veh, mock.active_ped, 3.0);

        // Enable Noclip, Scripted Eye Cam First-Person, Bookmark Blips, Vehicle Blips, Carry, Invisibility, Gravity, Slow-Mo, Weather Freeze!
        const MenuPage self_p = trainer.build_page("self");
        const MenuRow* r_invis = find_row(self_p, "Invisible");
        const MenuRow* r_nograv = find_row(self_p, "No Gravity");
        CHECK(r_invis != nullptr && r_invis->on_toggle);
        CHECK(r_nograv != nullptr && r_nograv->on_toggle);
        r_invis->on_toggle(true);
        r_nograv->on_toggle(true);

        const MenuPage cam_p = trainer.build_page("camera");
        const MenuRow* r_fp_mode = find_row(cam_p, "First-Person Mode");
        CHECK(r_fp_mode != nullptr && r_fp_mode->on_choice);
        r_fp_mode->on_choice(1); // Scripted Eye Cam
        trainer.set_first_person_enabled(true);
        trainer.set_noclip_enabled(true);

        TrainerTestAccess::seed_bookmark(trainer, 50.0f, 60.0f, 10.0f, "Audit Spot");
        trainer.set_show_bookmark_blips(true);
        trainer.set_tag_spawned_vehicles_blip(true);

        const MenuPage wp_world = trainer.build_page("world");
        const MenuRow* r_slowmo = find_row(wp_world, "Slow-Motion Preset");
        CHECK(r_slowmo != nullptr && r_slowmo->on_choice);
        r_slowmo->on_choice(2); // 0.25x

        const MenuPage wp_weather = trainer.build_page("world_weather");
        const MenuRow* r_thunder = find_row(wp_weather, "Thunder");
        CHECK(r_thunder != nullptr && r_thunder->on_activate);
        r_thunder->on_activate();

        r_pick_veh->on_activate();
        trainer.on_script_tick(0.016);
        TrainerTestAccess::attach_vehicle_blip(trainer, mock.veh_a);

        // Verify all states are genuinely active before shutdown_restore().
        CHECK(trainer.is_carrying_entity());
        CHECK(trainer.is_first_person_active());
        CHECK(!mock.live_cams.empty());
        CHECK(mock.live_blips.size() == 2u);
        CHECK(approx_eq(mock.last_time_scale, 0.25f));
        CHECK(mock.weather_frozen);
        CHECK(!mock.find_ent(mock.veh_a)->collision);
        CHECK(mock.find_ent(mock.veh_a)->frozen);

        // Run full shutdown_restore()!
        trainer.shutdown_restore();

        // Zero leaked cameras (freecam + first-person)
        CHECK(mock.live_cams.empty());
        CHECK(!mock.rendering_script_cams);
        CHECK(!trainer.is_freecam_active());
        CHECK(!trainer.is_first_person_active());
        CHECK(TrainerTestAccess::freecam_handle(trainer) == -1);
        CHECK(TrainerTestAccess::fp_cam_handle(trainer) == -1);

        // Zero leaked blips (bookmarks + spawned vehicles)
        CHECK(mock.live_blips.empty());
        CHECK(TrainerTestAccess::tracked_bookmark_blip_count(trainer) == 0u);
        CHECK(TrainerTestAccess::tracked_vehicle_blip_count(trainer) == 0u);

        // Carried vehicle cleanly released
        CHECK(!trainer.is_carrying_entity());
        CHECK(mock.find_ent(mock.veh_a)->collision);
        CHECK(!mock.find_ent(mock.veh_a)->frozen);
        CHECK(mock.find_ent(mock.veh_a)->veh_gravity);

        // Preserved original protagonist restored & temp morphed ped cleaned up
        CHECK(mock.change_player_to_ped_calls == 1);
        CHECK(mock.active_ped.lo == mock.orig_protag.lo && mock.active_ped.hi == mock.orig_protag.hi);
        CHECK(!mock.find_ent(mock.temp_morphed_ped)->exists);
        CHECK(!TrainerTestAccess::is_original_hidden(trainer));
        CHECK(TrainerTestAccess::temp_ped_count(trainer) == 0u);

        // Restored protagonist ped has visibility, gravity, collision, freeze & invincibility restored
        {
            const EntState* op = mock.find_ent(mock.orig_protag);
            CHECK(op->visible);
            CHECK(op->alpha_reset);
            CHECK(op->ped_gravity);
            CHECK(op->collision);
            CHECK(!op->frozen);
            CHECK(!op->invincible);
        }

        // Temporary landing invincibility cleared on BOTH previous landing vehicle and player ped!
        CHECK(!mock.find_ent(mock.prev_land_veh)->invincible);
        CHECK(!TrainerTestAccess::has_noclip_landing_grace(trainer));

        // Time scale & Weather freeze cleanly restored!
        CHECK(approx_eq(mock.last_time_scale, 1.0f));
        CHECK(!mock.weather_frozen);
        CHECK(mock.set_weather_frozen_false_calls >= 1);

        trainer.detach_host();
    }
}

void test_wave12_wardrobe_lucia_strip_and_retry() {
    using namespace vise_menu;

    struct WardrobeMock {
        vise::NativeHandle lucia_ped{0x1111u, 0x2222u};
        vise::NativeHandle lucia_perschar{0x3333u, 0x4444u};
        uint32_t story_outfit_lucia = 0xAABBCCDDu;
        uint32_t ped_preset_outfit = 0x11223344u;
        bool remove_tag_returns_true = false;
        int force_apply_coll_calls = 0;
        int fill_calls = 0;
        int appearance_calls = 0;
        int has_loaded_polls = 0;
        int apply_request_calls = 0;
        int release_coll_calls = 0;
        uint64_t apply_req_lo = 0u;
        uint32_t apply_req_hi = 0u;
        uint32_t apply_coll = 0u;
        bool apply_saw_ped = false;
        bool fill_filters_empty = false;
        int remove_tag_calls = 0;
        uint32_t last_remove_tag = 0u;
        bool saw_tanktops_tag = false;
        bool saw_basetops_tag = false;
        bool saw_shirts_tag = false;
        std::vector<std::pair<uint64_t, bool>> equip_calls;
        int perschar_set_outfit_zero_calls = 0;
        int ped_set_preset_zero_calls = 0;
        int perschar_set_outfit_calls = 0;
        int force_despawn_calls = 0;
        int change_player_calls = 0;
        int get_player_character_calls = 0;
        vise::NativeHandle npc_ped{0xABCDu, 0x5555u};
        bool player_is_npc = false;
    };
    static WardrobeMock* s_wm = nullptr;
    WardrobeMock mock{};
    s_wm = &mock;

    vise_host_api_v1 api{};
    api.size = sizeof(api);
    api.abi_major = VISE_ABI_MAJOR;
    api.abi_minor = VISE_ABI_MINOR;
    api.ctx = &mock;
    api.log = [](void*, vise_log_level_t, vise_str_view_t) {};
    api.query_capability = [](void*, vise_str_view_t, int32_t* out_supported) -> vise_status_t {
        if (out_supported) *out_supported = 1;
        return VISE_OK;
    };
    api.invoke_native = [](void* ud, uint64_t hash, vise_native_ctx_v1* nc) -> vise_status_t {
        auto* m = static_cast<WardrobeMock*>(ud);
        const uint64_t* args = nc ? nc->args : nullptr;
        const size_t argc = nc ? nc->arg_count : 0u;
        auto set_ret0 = [&](uint64_t v) {
            if (nc) { nc->returns[0] = v; nc->return_count = 1u; }
        };
        auto set_handle = [&](vise::NativeHandle h) {
            if (nc) { nc->returns[0] = h.lo; nc->returns[1] = h.hi; nc->return_count = 2u; }
        };
        if (hash == natives::hash::PLAYER_PED_ID) {
            set_handle(m->player_is_npc ? m->npc_ped : m->lucia_ped);
            return VISE_OK;
        }
        if (hash == natives::hash::DOES_ENTITY_EXIST) {
            set_ret0(1u);
            return VISE_OK;
        }
        if (hash == natives::hash::PERSCHAR_GET_INDEX_FROM_PED) {
            if (argc >= 2u && args[0] == m->lucia_ped.lo && args[1] == m->lucia_ped.hi) {
                set_handle(m->lucia_perschar);
            }
            return VISE_OK;
        }
        if (hash == natives::hash::PERSCHAR_GET_INFO_HASH) {
            // Live 1.0.2.1 behavior: ONLY succeeds when given a PersChar handle, returns 0 for Ped handles!
            if (argc >= 2u && args[0] == m->lucia_perschar.lo && args[1] == m->lucia_perschar.hi) {
                set_ret0(scarlett::kPersCharLucia);
            } else {
                set_ret0(0u);
            }
            return VISE_OK;
        }
        if (hash == natives::hash::GET_PLAYER_CHARACTER_HASH) {
            ++m->get_player_character_calls;
            set_ret0(scarlett::kPersCharLucia);
            return VISE_OK;
        }
        if (hash == natives::hash::GET_ENTITY_MODEL) {
            if (argc >= 2u && args[0] == m->npc_ped.lo && args[1] == m->npc_ped.hi) {
                set_ret0(0x00A10F0000000001ULL); // morphed NPC, not player_lucia / player_jason
            } else {
                set_ret0(0xA6B910D64A400959ULL); // player_lucia
            }
            return VISE_OK;
        }
        if (hash == natives::hash::PERSCHAR_SET_OUTFIT) {
            ++m->perschar_set_outfit_calls;
        }
        if (hash == natives::hash::PERSCHAR_FORCE_DESPAWN) {
            ++m->force_despawn_calls;
            return VISE_OK;
        }
        if (hash == natives::hash::CHANGE_PLAYER_TO_PED) {
            ++m->change_player_calls;
            set_ret0(1u);
            return VISE_OK;
        }
        if (hash == natives::hash::INVENTORY_EQUIP_ITEM_WITH_GUID) {
            if (argc >= 4u && args[1] != 0u) {
                const auto* g = reinterpret_cast<const uint64_t*>(static_cast<uintptr_t>(args[1]));
                m->equip_calls.emplace_back(g[0], args[2] != 0u);
            }
            set_ret0(1u);
            return VISE_OK;
        }
        if (hash == natives::hash::PERSCHAR_GET_OUTFIT) {
            set_ret0((argc >= 1u && static_cast<uint32_t>(args[0]) == scarlett::kPersCharLucia)
                         ? m->story_outfit_lucia
                         : 0u);
            return VISE_OK;
        }
        if (hash == natives::hash::PERSCHAR_SET_OUTFIT) {
            if (argc >= 2u && static_cast<uint32_t>(args[0]) == scarlett::kPersCharLucia &&
                static_cast<uint32_t>(args[1]) == 0u) {
                m->story_outfit_lucia = 0u;
                ++m->perschar_set_outfit_zero_calls;
            }
            return VISE_OK;
        }
        if (hash == natives::hash::GET_EQUIPPED_OUTFIT_FOR_PED) {
            set_ret0(m->ped_preset_outfit);
            return VISE_OK;
        }
        if (hash == natives::hash::SET_PRESET_OUTFIT_FOR_PED) {
            if (argc >= 3u && static_cast<uint32_t>(args[2]) == 0u) {
                m->ped_preset_outfit = 0u;
                ++m->ped_set_preset_zero_calls;
            }
            set_ret0(1u);
            return VISE_OK;
        }
        if (hash == natives::hash::REQUEST_OUTFIT_COLLECTION) {
            set_ret0(1u);
            return VISE_OK;
        }
        if (hash == natives::hash::COPY_PED_OUTFIT_TO_COLLECTION) {
            set_ret0(1u);
            return VISE_OK;
        }
        if (hash == natives::hash::REMOVE_OUTFIT_COLL_ITEMS_WITH_TAG) {
            ++m->remove_tag_calls;
            if (argc >= 2u) {
                m->last_remove_tag = static_cast<uint32_t>(args[1]);
                if (m->last_remove_tag == 0x3F50F104u) {
                    m->saw_tanktops_tag = true;
                }
                if (m->last_remove_tag == 0x34596CE1u) {
                    m->saw_basetops_tag = true;
                }
                if (m->last_remove_tag == 0x1B3E549Cu) {
                    m->saw_shirts_tag = true;
                }
            }
            set_ret0(m->remove_tag_returns_true ? 1u : 0u);
            return VISE_OK;
        }
        if (hash == natives::hash::FORCE_APPLY_OUTFIT_AND_OV_FROM_COLL) {
            ++m->force_apply_coll_calls;
            set_ret0(1u);
            return VISE_OK;
        }
        if (hash == natives::hash::FILL_OUTFIT_COLLECTION_WITH_FILTER) {
            ++m->fill_calls;
            m->fill_filters_empty = false;
            if (argc >= 6u && args[1] != 0u && args[2] != 0u && args[3] == 0u && args[4] == 0u && args[5] == 0u) {
                const auto* src = reinterpret_cast<const uint32_t*>(static_cast<uintptr_t>(args[1]));
                const auto* app = reinterpret_cast<const uint32_t*>(static_cast<uintptr_t>(args[2]));
                m->fill_filters_empty = src[2] == 0u && app[2] == 0u;
                m->apply_coll = static_cast<uint32_t>(args[0]);
            }
            set_ret0(1u);
            return VISE_OK;
        }
        if (hash == natives::hash::GET_APPEARANCE_OF_OUTFIT_COLLECTION) {
            ++m->appearance_calls;
            if (nc) {
                nc->returns[0] = 0x1111222233334444ULL;
                nc->returns[1] = 0x55u;
                nc->return_count = 2u;
            }
            return VISE_OK;
        }
        if (hash == natives::hash::HAS_OUTFIT_REQUEST_LOADED) {
            ++m->has_loaded_polls;
            set_ret0(m->has_loaded_polls >= 2 ? 1u : 0u);
            return VISE_OK;
        }
        if (hash == natives::hash::APPLY_OUTFIT_REQUEST_TO_PED) {
            ++m->apply_request_calls;
            if (argc >= 5u) {
                const auto ped = m->player_is_npc ? m->npc_ped : m->lucia_ped;
                m->apply_saw_ped = args[0] == ped.lo && args[1] == ped.hi && args[4] == 0u;
                m->apply_req_lo = args[2];
                m->apply_req_hi = static_cast<uint32_t>(args[3]);
            }
            set_ret0(1u);
            return VISE_OK;
        }
        if (hash == natives::hash::RELEASE_OUTFIT_COLLECTION) {
            ++m->release_coll_calls;
            return VISE_OK;
        }
        if (hash == natives::hash::INVENTORY_GET_INVENTORY_ID_FROM_PED) {
            set_ret0(static_cast<uint64_t>(static_cast<int64_t>(-1)));
            return VISE_OK;
        }
        return VISE_OK;
    };

    natives::Invoker inv{};
    inv.bind(&api);

    // 1. resolve_ped_perschar_hash must resolve Lucia via PERSCHAR_GET_INDEX_FROM_PED -> PERSCHAR_GET_INFO_HASH.
    CHECK(inv.call<uint32_t>(natives::hash::PERSCHAR_GET_INFO_HASH, mock.lucia_ped) == 0u);
    CHECK(scarlett::resolve_ped_perschar_hash(inv, mock.lucia_ped) == scarlett::kPersCharLucia);

    // 2. Equipping a Lucia shirt (0xC2896A70, cat 0) must unequip a conflicting full-body jumpsuit (0xD3A6F89B, cat 8)
    //    AND clear both PERSCHAR_SET_OUTFIT(Lucia, 0) and SET_PRESET_OUTFIT_FOR_PED(ped, 0)!
    scarlett::PlayerWardrobeState lucia_state{};
    lucia_state.inventory_id = 77;
    lucia_state.is_male = false;
    {
        scarlett::WardrobeOwnedItem jumpsuit{};
        jumpsuit.item_hash = 0xD3A6F89Bu; // cat 8: Dresses & Jumpsuits
        jumpsuit.slot_hash = 0x100u;
        jumpsuit.worn = true;
        jumpsuit.guid[0] = 0xAAA1u;
        lucia_state.items.push_back(jumpsuit);

        scarlett::WardrobeOwnedItem shirt{};
        shirt.item_hash = 0xC2896A70u; // cat 0: T-Shirts & Tops
        shirt.slot_hash = 0x200u;
        shirt.worn = false;
        shirt.guid[0] = 0xBBB2u;
        lucia_state.items.push_back(shirt);
    }

    scarlett::AsyncEntityTask give_task{};
    std::string reason;
    const auto st = scarlett::equip_wardrobe_inventory_item(
        inv, mock.lucia_ped, lucia_state, 0xC2896A70u, true, give_task, &reason);
    CHECK(st == scarlett::WardrobeEquipStatus::EquippedImmediately);
    CHECK(mock.equip_calls.size() == 2u);
    CHECK(mock.equip_calls[0].first == 0xAAA1u && !mock.equip_calls[0].second); // jumpsuit unequipped
    CHECK(mock.equip_calls[1].first == 0xBBB2u && mock.equip_calls[1].second);  // shirt equipped
    CHECK(mock.perschar_set_outfit_zero_calls == 1);
    CHECK(mock.ped_set_preset_zero_calls == 1);

    // 3. strip_wardrobe_inventory_slot:
    //    - Eyewear slot with nothing worn -> returns false (no false positive!)
    //    - Shirt slot while wearing full-body jumpsuit -> unequips jumpsuit + clears story outfit override!
    mock.equip_calls.clear();
    mock.story_outfit_lucia = 0xDEADBEEFu;
    size_t unequipped = 0u;
    bool cleared_preset = false;
    CHECK(!scarlett::strip_wardrobe_inventory_slot(
        inv, mock.lucia_ped, lucia_state, natives::joaat32("eyewear"), &unequipped, &cleared_preset));
    CHECK(unequipped == 0u && !cleared_preset);

    CHECK(scarlett::strip_wardrobe_inventory_slot(
        inv, mock.lucia_ped, lucia_state, natives::joaat32("shirts_full"), &unequipped, &cleared_preset));
    CHECK(unequipped == 1u && cleared_preset);
    CHECK(mock.equip_calls.size() == 1u && mock.equip_calls[0].first == 0xAAA1u && !mock.equip_calls[0].second);

    // 4. Non-protagonist Trainer::remove_wardrobe_tag must NOT apply or claim success when
    //    REMOVE_OUTFIT_COLL_ITEMS_WITH_TAG returns false!
    Trainer trainer;
    trainer.attach_host(&api);
    mock.remove_tag_returns_true = false;
    mock.force_apply_coll_calls = 0;
    trainer.remove_wardrobe_tag(natives::joaat32("eyewear"), "Glasses / Eyewear");
    trainer.on_script_tick(0.016);
    CHECK(mock.force_apply_coll_calls == 0);
    CHECK(mock.remove_tag_calls == 7);

    mock.remove_tag_returns_true = true;
    mock.release_coll_calls = 0;
    trainer.remove_wardrobe_tag(natives::joaat32("eyewear"), "Glasses / Eyewear");
    trainer.on_script_tick(0.016);
    CHECK(mock.force_apply_coll_calls == 0);
    CHECK(mock.fill_calls == 1);
    CHECK(mock.fill_filters_empty);
    CHECK(mock.appearance_calls == 1);
    CHECK(mock.apply_request_calls == 0);
    CHECK(mock.release_coll_calls == 0);
    CHECK(mock.has_loaded_polls == 1);
    trainer.on_script_tick(0.016);
    CHECK(mock.apply_request_calls == 1);
    CHECK(mock.apply_saw_ped);
    CHECK(mock.apply_req_lo == 0x1111222233334444ULL);
    CHECK(mock.apply_req_hi == 0x55u);
    CHECK(mock.release_coll_calls == 1);
    CHECK(mock.force_apply_coll_calls == 0);

    // 4b. Morphed NPC: resolve must stay 0 even though GET_PLAYER_CHARACTER_HASH is Lucia,
    //     and stripping must not touch PersChar / player swap.
    mock.get_player_character_calls = 0;
    CHECK(scarlett::resolve_ped_perschar_hash(inv, mock.npc_ped) == 0u);
    CHECK(mock.get_player_character_calls == 0);
    mock.player_is_npc = true;
    mock.remove_tag_returns_true = true;
    mock.perschar_set_outfit_calls = 0;
    mock.force_despawn_calls = 0;
    mock.change_player_calls = 0;
    mock.force_apply_coll_calls = 0;
    mock.fill_calls = 0;
    mock.apply_request_calls = 0;
    mock.release_coll_calls = 0;
    mock.has_loaded_polls = 0;
    mock.apply_saw_ped = false;
    const int tags_before_shirt = mock.remove_tag_calls;
    trainer.remove_wardrobe_tag(natives::joaat32("shirts_full"), "Shirt / Top");
    trainer.on_script_tick(0.016);
    CHECK(mock.perschar_set_outfit_calls == 0);
    CHECK(mock.force_despawn_calls == 0);
    CHECK(mock.change_player_calls == 0);
    CHECK(mock.force_apply_coll_calls == 0);
    CHECK(mock.fill_calls == 1);
    CHECK(mock.release_coll_calls == 0);
    trainer.on_script_tick(0.016);
    CHECK(mock.apply_request_calls == 1);
    CHECK(mock.apply_saw_ped);
    CHECK(mock.perschar_set_outfit_calls == 0);
    CHECK(mock.force_despawn_calls == 0);
    CHECK(mock.change_player_calls == 0);
    CHECK(mock.release_coll_calls == 1);
    // Shirt strip must hit the MetaPed categories (shirts / tanktops / basetops) via
    // REMOVE_OUTFIT_COLL_ITEMS_WITH_TAG (coll, tag) exactly once each, then one apply.
    CHECK(mock.remove_tag_calls - tags_before_shirt == 21);
    CHECK(mock.saw_shirts_tag);
    CHECK(mock.saw_tanktops_tag);
    CHECK(mock.saw_basetops_tag);
    mock.has_loaded_polls = 0;
    mock.release_coll_calls = 0;
    mock.apply_request_calls = 0;
    trainer.remove_wardrobe_tag(natives::joaat32("shirts_full"), "Shirt / Top");
    trainer.on_script_tick(0.016);
    CHECK(mock.release_coll_calls == 0);
    CHECK(mock.apply_request_calls == 0);
    trainer.shutdown_restore();
    CHECK(mock.release_coll_calls == 1);
    CHECK(mock.apply_request_calls == 0);
    mock.player_is_npc = false;

    // 5. Strip page includes Full Outfit / Jumpsuit at the top.
    const MenuPage strip_page = trainer.build_page("wardrobe_strip");
    bool found_full_outfit = false;
    for (const auto& r : strip_page.rows) {
        if (r.label == "Remove Full Outfit / Jumpsuit") {
            found_full_outfit = true;
            break;
        }
    }
    CHECK(found_full_outfit);

    trainer.detach_host();
    (void)s_wm;
    s_wm = nullptr;
}

void test_milestone15_persistence_io_and_longarm_sync() {
    using namespace vise_menu;

    // 1. VehicleFavoritesStore string/escape-aware JSON parsing & atomic save + safe path check
    {
        VehicleFavoritesStore store{};
        store.toggle_favorite("banshee");
        store.toggle_favorite("tempesta");

        VehiclePreset tricky{};
        tricky.name = "Drift [Pro] {S+} \"model\":\"decoy\" \\ end";
        tricky.model = "FURIA";
        tricky.display_name = "Grotti [Furia] {GT}";
        tricky.god_mode = true;
        tricky.bulletproof_tyres = true;
        tricky.nitrous = true;
        tricky.top_speed_mult = 2.25f;
        tricky.lights_mode = 2;
        tricky.clean = false;
        store.add_preset(tricky);

        VehiclePreset second{};
        second.name = "Cruise [2]";
        second.model = "comet2";
        second.display_name = "Pfister Comet {S2}";
        second.top_speed_mult = 1.50f;
        second.lights_mode = 1;
        store.add_preset(second);

        store.record_recent_spawn("banshee", "Bravado [Banshee] {900R}");
        store.record_recent_spawn("furia", "Grotti \"Furia\" ] }");

        const auto temp_dir = std::filesystem::temp_directory_path();
        const auto fav_path = temp_dir / L"vise_menu_m15_favorites.json";
        std::filesystem::path tmp_path = fav_path;
        tmp_path += L".tmp";
        std::error_code ec;
        std::filesystem::remove(fav_path, ec);
        std::filesystem::remove(tmp_path, ec);

        CHECK(store.save_to_file(fav_path));
        CHECK(std::filesystem::exists(fav_path, ec));
        CHECK(!std::filesystem::exists(tmp_path, ec));

        VehicleFavoritesStore reloaded{};
        CHECK(reloaded.load_from_file(fav_path));
        CHECK(reloaded.favorites().size() == 2u);
        CHECK(reloaded.is_favorite("banshee"));
        CHECK(reloaded.is_favorite("tempesta"));
        CHECK(reloaded.presets().size() == 2u);
        if (reloaded.presets().size() == 2u) {
            CHECK(reloaded.presets()[0].name == tricky.name);
            CHECK(reloaded.presets()[0].model == "furia");
            CHECK(reloaded.presets()[0].display_name == tricky.display_name);
            CHECK(reloaded.presets()[0].god_mode == true);
            CHECK(reloaded.presets()[0].clean == false);
            CHECK(approx_eq(reloaded.presets()[0].top_speed_mult, 2.25f));
            CHECK(reloaded.presets()[0].lights_mode == 2);
            CHECK(reloaded.presets()[1].name == "Cruise [2]");
            CHECK(reloaded.presets()[1].model == "comet2");
            CHECK(reloaded.presets()[1].display_name == "Pfister Comet {S2}");
        }
        CHECK(reloaded.recent_spawns().size() == 2u);
        if (reloaded.recent_spawns().size() == 2u) {
            CHECK(reloaded.recent_spawns()[0].model == "furia");
            CHECK(reloaded.recent_spawns()[0].display_name == "Grotti \"Furia\" ] }");
            CHECK(reloaded.recent_spawns()[1].model == "banshee");
            CHECK(reloaded.recent_spawns()[1].display_name == "Bravado [Banshee] {900R}");
        }

        // Safe path checks reject empty and parent-traversal paths
        CHECK(!store.save_to_file(std::filesystem::path{}));
        CHECK(!store.save_to_file(temp_dir / L".." / L"vise_menu_m15_escape.json"));
        CHECK(!reloaded.load_from_file(temp_dir / L".." / L"vise_menu_m15_escape.json"));

        std::filesystem::remove(fav_path, ec);
        std::filesystem::remove(tmp_path, ec);
    }

    // 2. Trainer set_favorites_file_path() isolation & serialized concurrent disk writes (io_mutex_)
    {
        const auto temp_dir = std::filesystem::temp_directory_path();
        const auto prof_path = temp_dir / L"vise_menu_m15_profile.json";
        const auto locs_path = temp_dir / L"vise_menu_m15_locations.json";
        const auto favs_path = temp_dir / L"vise_menu_m15_trainer_favs.json";
        std::error_code ec;
        std::filesystem::remove(prof_path, ec);
        std::filesystem::remove(locs_path, ec);
        std::filesystem::remove(favs_path, ec);

        Trainer trainer;
        trainer.set_settings_file_path(prof_path);
        trainer.set_saved_locations_file_path(locs_path);
        trainer.set_favorites_file_path(favs_path);

        trainer.record_recent_vehicle_spawn("furia", "Grotti [Furia] {Test}");
        CHECK(trainer.save_favorites());
        CHECK(std::filesystem::exists(favs_path, ec));

        Trainer trainer2;
        trainer2.set_favorites_file_path(favs_path);
        CHECK(trainer2.load_favorites());
        const auto recents = trainer2.recent_vehicle_spawns();
        CHECK(recents.size() == 1u);
        if (!recents.empty()) {
            CHECK(recents[0].model == "furia");
            CHECK(recents[0].display_name == "Grotti [Furia] {Test}");
        }

        // Concurrent saves across profile, saved locations, and favorites
        std::atomic<int> failures{0};
        std::vector<std::thread> workers;
        for (int t = 0; t < 4; ++t) {
            workers.emplace_back([&, t]() {
                for (int i = 0; i < 8; ++i) {
                    if (!trainer.save_profile()) {
                        failures.fetch_add(1);
                    }
                    if (!trainer.save_saved_locations()) {
                        failures.fetch_add(1);
                    }
                    if ((t + i) % 2 == 0) {
                        trainer.record_recent_vehicle_spawn("banshee", "Bravado Banshee");
                    }
                    if (!trainer.save_favorites()) {
                        failures.fetch_add(1);
                    }
                }
            });
        }
        for (auto& w : workers) {
            w.join();
        }
        CHECK(failures.load() == 0);

        VehicleFavoritesStore verify_favs{};
        CHECK(verify_favs.load_from_file(favs_path));
        CHECK(!verify_favs.recent_spawns().empty());

        std::filesystem::remove(prof_path, ec);
        std::filesystem::remove(locs_path, ec);
        std::filesystem::remove(favs_path, ec);
    }

    // 3. Persisted weapon_.longarm_carry_limit live reconciliation in apply_weapon_tick()
    {
        const auto prof_path = std::filesystem::temp_directory_path() / L"vise_menu_m15_longarm.json";
        std::error_code ec;
        std::filesystem::remove(prof_path, ec);

        {
            MenuSettingsStore seed(prof_path);
            MenuProfileData data{};
            data.prefs.longarm_carry_limit = 18;
            seed.set_data(data);
            CHECK(seed.save());
        }

        struct LongarmSyncMock {
            vise::NativeHandle player_ped{0x9001u, 0x1u};
            int32_t inventory_id = 401;
            std::vector<std::pair<int32_t, uint32_t>> set_calls;

            static void log_fn(void*, vise_log_level_t, vise_str_view_t) {}
            static vise_status_t query_cap_fn(void*, vise_str_view_t, int32_t* out) {
                if (out) *out = 1;
                return VISE_OK;
            }
            static vise_status_t invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
                auto* st = static_cast<LongarmSyncMock*>(ctx);
                nc->return_count = 0u;
                if (hash == natives::hash::PLAYER_PED_ID || hash == natives::hash::GET_PLAYER_PED) {
                    nc->returns[0] = st->player_ped.lo;
                    nc->returns[1] = st->player_ped.hi;
                    nc->return_count = 2u;
                } else if (hash == natives::hash::DOES_ENTITY_EXIST) {
                    nc->returns[0] = 1u;
                    nc->return_count = 1u;
                } else if (hash == natives::hash::INVENTORY_GET_INVENTORY_ID_FROM_PED) {
                    nc->returns[0] = static_cast<uint64_t>(static_cast<uint32_t>(st->inventory_id));
                    nc->return_count = 1u;
                } else if (hash == natives::hash::SET_LONGARM_CARRY_LIMIT) {
                    if (nc->arg_count >= 2u) {
                        st->set_calls.emplace_back(static_cast<int32_t>(nc->args[0]),
                                                   static_cast<uint32_t>(nc->args[1]));
                    }
                    nc->returns[0] = 1u;
                    nc->return_count = 1u;
                }
                return VISE_OK;
            }
        };

        LongarmSyncMock mock{};
        vise_host_api_v1 host{};
        host.size = sizeof(host);
        host.abi_major = VISE_ABI_MAJOR;
        host.abi_minor = VISE_ABI_MINOR;
        host.ctx = &mock;
        host.log = &LongarmSyncMock::log_fn;
        host.query_capability = &LongarmSyncMock::query_cap_fn;
        host.invoke_native = &LongarmSyncMock::invoke_fn;

        Trainer trainer;
        trainer.set_settings_file_path(prof_path);
        (void)trainer.load_settings();
        trainer.attach_host(&host);

        // First live tick reconciles persisted limit (18) to active inventory_id (401).
        trainer.on_script_tick(0.016);
        CHECK(mock.set_calls.size() == 1u);
        if (mock.set_calls.size() == 1u) {
            CHECK(mock.set_calls[0].first == 401 && mock.set_calls[0].second == 18u);
        }

        // Second tick with unchanged inventory_id & limit does not spam native calls.
        trainer.on_script_tick(0.016);
        CHECK(mock.set_calls.size() == 1u);

        // Protagonist/inventory swap (401 -> 502) automatically re-applies persisted limit (18).
        mock.inventory_id = 502;
        trainer.on_script_tick(0.016);
        CHECK(mock.set_calls.size() == 2u);
        if (mock.set_calls.size() == 2u) {
            CHECK(mock.set_calls[1].first == 502 && mock.set_calls[1].second == 18u);
        }

        // Resetting settings to defaults reconciles live limit back down to 2.
        trainer.reset_settings_to_defaults();
        trainer.on_script_tick(0.016);
        CHECK(mock.set_calls.size() == 3u);
        if (mock.set_calls.size() == 3u) {
            CHECK(mock.set_calls[2].first == 502 && mock.set_calls[2].second == 2u);
        }

        trainer.detach_host();
        std::filesystem::remove(prof_path, ec);
    }
}

void test_vehicle_cannon_spawn_and_abi() {
    using namespace vise_menu;
    CHECK(natives::hash::DOES_ENTITY_EXIST == 0xD1F0E9882BD42914ULL);
    CHECK(natives::hash::kDoesEntityExistArgCells == 2u);
    CHECK(natives::hash::kDoesEntityExistRetCells == 1u);
    CHECK(natives::hash::SET_ENTITY_VELOCITY == 0x91692E90E3664484ULL);
    CHECK(natives::hash::kSetEntityVelocityArgCells == 4u);
    CHECK(natives::hash::kSetEntityVelocityRetCells == 0u);
    CHECK(natives::hash::SET_ENTITY_HEADING == 0xBA3B9AE430D463F9ULL);
    CHECK(natives::hash::kSetEntityHeadingArgCells == 3u);
    CHECK(natives::hash::GET_GAMEPLAY_CAM_ROT == 0xA7D6A859FDAD2D4AULL);

    const vise::NativeHandle poisoned{~0ull, ~0ull};
    const vise::NativeHandle lane{~0u, 0x11ULL};
    const vise::NativeHandle empty{};
    const vise::NativeHandle live{0x100ULL, 0x200ULL};
    CHECK(!Trainer::entity_guid_callable(poisoned));
    CHECK(!Trainer::entity_guid_callable(lane));
    CHECK(!Trainer::entity_guid_callable(empty));
    CHECK(Trainer::entity_guid_callable(live));

    // Over-the-shoulder camera sits behind the ped and looks +Y.
    // cam + forward * 4 would land on the ped's back (y=0). The cannon must
    // clear the ped by at least 8m along that same forward.
    const vise::Vec3 ped{0.0f, 0.0f, 10.0f};
    const vise::Vec3 cam{0.0f, -4.0f, 12.0f};
    const vise::Vec3 rot{0.0f, 0.0f, 0.0f};
    const VehicleCannonLaunch pose = compute_vehicle_cannon_launch(ped, cam, rot);
    CHECK(pose.spawn_pos.y >= 8.0f - 0.05f);
    CHECK(std::fabs(pose.spawn_pos.x) < 0.05f);
    CHECK(pose.spawn_pos.z >= ped.z + 0.6f - 0.01f);
    CHECK(pose.launch_dir.y > 0.9f);
    CHECK(pose.launch_dir.z >= 0.0f);
    CHECK(std::fabs(pose.heading_rad) < 0.01f);

    // Short camera ray (the old cam_pos + cam_fwd * small_dist case) still
    // has to be pushed in front of the ped rather than left on their back.
    const vise::Vec3 close_cam{0.0f, -1.5f, 11.0f};
    const VehicleCannonLaunch close_pose = compute_vehicle_cannon_launch(ped, close_cam, rot);
    CHECK(close_pose.spawn_pos.y >= 7.5f);

    // Looking down must not aim the launch into the ped.
    const vise::Vec3 down{-1.2f, 0.0f, 0.0f};
    const VehicleCannonLaunch down_pose = compute_vehicle_cannon_launch(ped, cam, down);
    CHECK(down_pose.spawn_pos.y >= 8.0f - 0.05f);
    CHECK(down_pose.launch_dir.z >= 0.0f);
    const float h = std::sqrt(down_pose.launch_dir.x * down_pose.launch_dir.x +
                              down_pose.launch_dir.y * down_pose.launch_dir.y);
    CHECK(h > 0.9f);

    // Spawn height tracks camera height instead of a fixed flat ped_pos.z + 1.35.
    const vise::Vec3 high_cam{0.0f, -4.0f, 15.0f};
    const VehicleCannonLaunch high_cam_pose = compute_vehicle_cannon_launch(ped, high_cam, rot);
    CHECK(high_cam_pose.spawn_pos.z > pose.spawn_pos.z + 2.5f);
    CHECK(std::fabs(high_cam_pose.spawn_pos.z - high_cam.z) < 0.05f);

    // Aiming upward raises both spawn height and launch direction along the aim pitch.
    const vise::Vec3 up{0.5235988f, 0.0f, 0.0f}; // +30 deg pitch
    const VehicleCannonLaunch up_pose = compute_vehicle_cannon_launch(ped, cam, up);
    CHECK(up_pose.spawn_pos.z > pose.spawn_pos.z + 4.0f);
    CHECK(up_pose.launch_dir.z > 0.45f);
    CHECK(up_pose.launch_dir.y > 0.80f);

    // Low camera close to pavement still clears the ground safely.
    const vise::Vec3 low_cam{0.0f, -4.0f, 10.1f};
    const VehicleCannonLaunch low_pose = compute_vehicle_cannon_launch(ped, low_cam, rot);
    CHECK(low_pose.spawn_pos.z >= ped.z + 0.95f);
}

void test_vehicle_cannon_preload_controls_and_dev_telemetry() {
    using namespace vise_menu;

    struct CallRec {
        uint64_t hash = 0u;
        uint32_t argc = 0u;
        std::array<uint64_t, 8> args{};
    };
    struct Mock {
        std::vector<CallRec> calls;
        static void log_fn(void*, vise_log_level_t, vise_str_view_t) {}
        static vise_status_t query_cap_fn(void*, vise_str_view_t, int32_t* out) {
            if (out) *out = 1;
            return VISE_OK;
        }
        static float unpack_f32(uint64_t bits) noexcept {
            const uint32_t lo = static_cast<uint32_t>(bits);
            float value = 0.0f;
            std::memcpy(&value, &lo, sizeof(value));
            return value;
        }
        static vise_status_t invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
            auto* st = static_cast<Mock*>(ctx);
            CallRec rec{};
            rec.hash = hash;
            rec.argc = nc->arg_count;
            for (uint32_t i = 0u; i < nc->arg_count && i < rec.args.size(); ++i) {
                rec.args[i] = nc->args[i];
            }
            st->calls.push_back(rec);
            nc->return_count = 0u;
            const bool truth = hash == natives::hash::IS_MODEL_VALID ||
                               hash == natives::hash::HAS_MODEL_LOADED ||
                               (hash == natives::hash::DOES_ENTITY_EXIST &&
                                nc->arg_count >= 2u && nc->args[0] != 0u && nc->args[1] != 0u);
            if (truth) {
                nc->returns[0] = 1u;
                nc->return_count = 1u;
            }
            return VISE_OK;
        }
    } mock;

    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = &Mock::log_fn;
    host.query_capability = &Mock::query_cap_fn;
    host.invoke_native = &Mock::invoke_fn;

    auto find_call = [&](uint64_t hash, uint64_t arg0) -> bool {
        for (const CallRec& c : mock.calls) {
            if (c.hash == hash && c.argc >= 1u && c.args[0] == arg0) {
                return true;
            }
        }
        return false;
    };

    Trainer trainer;
    trainer.attach_host(&host);
    const vise::NativeHandle ped{0x3101ULL, 0x4101ULL};

    // 1. Preload as soon as vehicle_cannon is enabled (before any shot is fired).
    CHECK(TrainerTestAccess::cannon_preloaded_model(trainer) == 0u);
    TrainerTestAccess::set_vehicle_cannon_enabled(trainer, true);
    TrainerTestAccess::advance_cannon(trainer, ped, 0.016);
    CHECK(TrainerTestAccess::cannon_preloaded_model(trainer) == sandbox::kVehicleCannonModelHashes[0]);
    CHECK(find_call(natives::hash::REQUEST_MODEL, sandbox::kVehicleCannonModelHashes[0]));

    // 2. Switching vehicle_cannon_model_idx while enabled releases old and preloads new immediately.
    mock.calls.clear();
    trainer.set_vehicle_cannon_model_index(2); // Progen Emerus
    TrainerTestAccess::advance_cannon(trainer, ped, 0.016);
    CHECK(TrainerTestAccess::cannon_preloaded_model(trainer) == sandbox::kVehicleCannonModelHashes[2]);
    CHECK(find_call(natives::hash::SET_MODEL_AS_NO_LONGER_NEEDED, sandbox::kVehicleCannonModelHashes[0]));
    CHECK(find_call(natives::hash::REQUEST_MODEL, sandbox::kVehicleCannonModelHashes[2]));

    // 3. Toggling off releases the preloaded model cleanly.
    mock.calls.clear();
    TrainerTestAccess::set_vehicle_cannon_enabled(trainer, false);
    TrainerTestAccess::advance_cannon(trainer, ped, 0.016);
    CHECK(TrainerTestAccess::cannon_preloaded_model(trainer) == 0u);
    CHECK(find_call(natives::hash::SET_MODEL_AS_NO_LONGER_NEEDED, sandbox::kVehicleCannonModelHashes[2]));

    // 4. Menu controls for launch speed + pitch lift update trainer state and shell velocity.
    const MenuPage weap = trainer.build_page("weapon");
    const MenuRow* speed_row = nullptr;
    const MenuRow* lift_row = nullptr;
    for (const MenuRow& r : weap.rows) {
        if (r.label == "Vehicle Cannon Speed") speed_row = &r;
        if (r.label == "Vehicle Cannon Pitch Lift") lift_row = &r;
    }
    CHECK(speed_row != nullptr && speed_row->on_float);
    CHECK(lift_row != nullptr && lift_row->on_float);
    if (speed_row && speed_row->on_float) {
        speed_row->on_float(125.0f);
    }
    if (lift_row && lift_row->on_float) {
        lift_row->on_float(22.0f);
    }
    CHECK(std::fabs(trainer.vehicle_cannon_launch_speed() - 125.0f) < 0.01f);
    CHECK(std::fabs(trainer.vehicle_cannon_pitch_lift() - 22.0f) < 0.01f);

    // Clamp verification on setters.
    trainer.set_vehicle_cannon_launch_speed(999.0f);
    CHECK(std::fabs(trainer.vehicle_cannon_launch_speed() - sandbox::kVehicleCannonMaxLaunchSpeedMps) < 0.01f);
    trainer.set_vehicle_cannon_pitch_lift(-10.0f);
    CHECK(std::fabs(trainer.vehicle_cannon_pitch_lift() - sandbox::kVehicleCannonMinPitchLiftMps) < 0.01f);

    // Verify custom speed & pitch lift are passed into SET_ENTITY_VELOCITY on wake.
    trainer.set_vehicle_cannon_launch_speed(110.0f);
    trainer.set_vehicle_cannon_pitch_lift(16.0f);
    mock.calls.clear();
    TrainerTestAccess::seed_cannon_settle(
        trainer, {}, vise::NativeHandle{0x501ULL, 0x11ULL}, vise::Vec3{0.0f, 1.0f, 0.0f});
    TrainerTestAccess::advance_cannon(trainer, ped, 0.016);
    bool saw_vel = false;
    for (const CallRec& c : mock.calls) {
        if (c.hash == natives::hash::SET_ENTITY_VELOCITY) {
            saw_vel = true;
            const float vx = Mock::unpack_f32(c.args[2]);
            const float vy = Mock::unpack_f32(c.args[2] >> 32u);
            const float vz = Mock::unpack_f32(c.args[3]);
            CHECK(std::fabs(vx) < 0.05f);
            CHECK(std::fabs(vy - 110.0f) < 0.05f);
            CHECK(std::fabs(vz - 16.0f) < 0.05f);
        }
    }
    CHECK(saw_vel);

    // 5. DevBridge /v1/menu telemetry JSON includes perf & toggles.
    TrainerTestAccess::seed_dev_telemetry_sample(trainer);
    const std::string json = trainer.dev_state_json();
    CHECK(json.find("\"perf\":{\"tick_hz\":60.00,\"game_fps\":60.00,\"sections\":{") != std::string::npos);
    CHECK(json.find("\"total\":{\"last_ms\":1.250,\"avg_ms\":1.250,\"max_ms\":1.250}") != std::string::npos);
    CHECK(json.find("\"action_queue\":{\"last_ms\":0.100") != std::string::npos);
    CHECK(json.find("\"self_camera\":{\"last_ms\":0.200") != std::string::npos);
    CHECK(json.find("\"world_pop\":{\"last_ms\":0.300") != std::string::npos);
    CHECK(json.find("\"vehicle_weapon\":{\"last_ms\":0.400") != std::string::npos);
    CHECK(json.find("\"missions_anims_hud\":{\"last_ms\":0.150") != std::string::npos);
    CHECK(json.find("\"extensions_bridge\":{\"last_ms\":0.050") != std::string::npos);

    CHECK(json.find("\"toggles\":{\"self\":{\"god_mode\":true,\"infinite_health\":false,"
                    "\"infinite_stamina\":false,\"fast_run_mult\":2.25,\"super_jump\":false,"
                    "\"noclip\":true,\"invisible\":false,\"no_ragdoll\":false,\"low_gravity\":false,"
                    "\"sprint_indoors\":false,\"no_restricted_areas\":false}") != std::string::npos);
    CHECK(json.find("\"camera\":{\"freecam\":true,\"first_person\":false}") != std::string::npos);
    CHECK(json.find("\"vehicle\":{\"god_mode\":false,\"auto_repair\":false,\"seatbelt\":false,"
                    "\"horn_boost\":true,\"rainbow_paint\":false,\"no_gravity\":false,"
                    "\"infinite_nitrous\":true,\"auto_drive\":false}") != std::string::npos);
    CHECK(json.find("\"weapon\":{\"infinite_ammo\":true,\"no_reload\":false,\"explosive_ammo\":false,"
                    "\"fire_ammo\":false,\"one_hit_kill\":false,\"vehicle_cannon\":true,"
                    "\"delete_gun\":false,\"launch_gun\":false,\"teleport_gun\":false,"
                    "\"explosion_gun\":false,\"airstrike_gun\":true}") != std::string::npos);
    CHECK(json.find("\"world\":{\"ghost_town\":true,\"keep_area_clear\":true,\"time_scale\":0.50}") != std::string::npos);
    CHECK(json.find("\"sandbox_toys\":[\"tornado\",\"black_hole\",\"fire_trail\"]") != std::string::npos);
}

void test_vehicle_cannon_wake_ring_cooldown_and_pool() {
    using namespace vise_menu;
    using sandbox::kVehicleCannonLaunchSpeedMps;
    using sandbox::kVehicleCannonShotCooldownSec;
    using sandbox::kVehicleCannonUpArcMps;

    struct CallRec {
        uint64_t hash = 0u;
        uint32_t argc = 0u;
        std::array<uint64_t, 8> args{};
    };
    struct Mock {
        std::vector<CallRec> calls;
        static void log_fn(void*, vise_log_level_t, vise_str_view_t) {}
        static vise_status_t query_cap_fn(void*, vise_str_view_t, int32_t* out) {
            if (out) *out = 1;
            return VISE_OK;
        }
        static float unpack_f32(uint64_t bits) noexcept {
            const uint32_t lo = static_cast<uint32_t>(bits);
            float value = 0.0f;
            std::memcpy(&value, &lo, sizeof(value));
            return value;
        }
        static vise_status_t invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
            auto* st = static_cast<Mock*>(ctx);
            CallRec rec{};
            rec.hash = hash;
            rec.argc = nc->arg_count;
            for (uint32_t i = 0u; i < nc->arg_count && i < rec.args.size(); ++i) {
                rec.args[i] = nc->args[i];
            }
            st->calls.push_back(rec);
            nc->return_count = 0u;
            const bool truth = hash == natives::hash::IS_PED_SHOOTING ||
                               hash == natives::hash::IS_MODEL_VALID ||
                               hash == natives::hash::HAS_MODEL_LOADED ||
                               (hash == natives::hash::DOES_ENTITY_EXIST &&
                                nc->arg_count >= 2u && nc->args[0] != 0u && nc->args[1] != 0u);
            if (truth) {
                nc->returns[0] = 1u;
                nc->return_count = 1u;
            }
            return VISE_OK;
        }
    } mock;

    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = &Mock::log_fn;
    host.query_capability = &Mock::query_cap_fn;
    host.invoke_native = &Mock::invoke_fn;

    auto count_hash = [&](uint64_t hash) {
        std::size_t n = 0u;
        for (const CallRec& call : mock.calls) {
            if (call.hash == hash) {
                ++n;
            }
        }
        return n;
    };
    auto find_hash = [&](uint64_t hash) -> const CallRec* {
        for (const CallRec& call : mock.calls) {
            if (call.hash == hash) {
                return &call;
            }
        }
        return nullptr;
    };

    const std::uint64_t scans_base = scarlett::vehicle_pool_scan_count();
    scarlett::VehiclePoolSnapshot snap{};
    CHECK(!scarlett::snapshot_vehicle_pool(snap));
    CHECK(scarlett::vehicle_pool_scan_count() == scans_base + 1u);
    const std::uint64_t scans_armed = scarlett::vehicle_pool_scan_count();

    Trainer trainer;
    trainer.attach_host(&host);
    const vise::NativeHandle ped{0x3101ULL, 0x4101ULL};
    TrainerTestAccess::set_vehicle_cannon_enabled(trainer, true);

    TrainerTestAccess::seed_cannon_waiting_model(trainer, 0x81C17FD1616D25F4ULL);
    TrainerTestAccess::advance_cannon(trainer, ped, 0.016);
    CHECK(TrainerTestAccess::cannon_phase(trainer) == 0);
    CHECK(count_hash(natives::hash::SET_ENTITY_HEADING) == 0u);
    CHECK(scarlett::vehicle_pool_scan_count() == scans_armed);

    TrainerTestAccess::apply_weapon_tick(trainer, ped, 0.016);
    CHECK(TrainerTestAccess::cannon_phase(trainer) == 1);
    CHECK(!TrainerTestAccess::cannon_queued(trainer));
    CHECK(TrainerTestAccess::cannon_cooldown(trainer) == kVehicleCannonShotCooldownSec);

    const double cooled = sandbox::cannon_cooldown_remaining(kVehicleCannonShotCooldownSec, 0.016);
    TrainerTestAccess::apply_weapon_tick(trainer, ped, 0.016);
    CHECK(TrainerTestAccess::cannon_cooldown(trainer) == cooled);
    CHECK(cooled > 0.0);
    CHECK(!TrainerTestAccess::cannon_queued(trainer));
    CHECK(TrainerTestAccess::cannon_phase(trainer) == 1);

    TrainerTestAccess::apply_weapon_tick(trainer, ped, 0.40);
    CHECK(TrainerTestAccess::cannon_queued(trainer));
    CHECK(TrainerTestAccess::cannon_cooldown(trainer) == kVehicleCannonShotCooldownSec);
    CHECK(TrainerTestAccess::cannon_phase(trainer) == 1);
    CHECK(count_hash(natives::hash::SET_ENTITY_HEADING) == 0u);
    CHECK(scarlett::vehicle_pool_scan_count() == scans_armed);

    TrainerTestAccess::advance_cannon(trainer, ped, 0.016);
    CHECK(TrainerTestAccess::cannon_phase(trainer) == 0);
    CHECK(TrainerTestAccess::cannon_queued(trainer));
    CHECK(scarlett::vehicle_pool_scan_count() == scans_armed);

    std::deque<vise::NativeHandle> ring;
    for (std::uint64_t i = 1u; i <= 8u; ++i) {
        ring.push_back(vise::NativeHandle{i, 0x11ULL});
    }
    const vise::NativeHandle shell{9ULL, 0x11ULL};
    mock.calls.clear();
    TrainerTestAccess::seed_cannon_settle(trainer, ring, shell, vise::Vec3{0.0f, 1.0f, -3.0f});
    TrainerTestAccess::advance_cannon(trainer, ped, 0.016);

    CHECK(TrainerTestAccess::cannon_phase(trainer) == 0);
    CHECK(TrainerTestAccess::cannon_shell_count(trainer) == 8u);
    CHECK(TrainerTestAccess::cannon_shell_at(trainer, 0u).lo == 2u);
    CHECK(TrainerTestAccess::cannon_shell_at(trainer, 7u).lo == shell.lo);
    CHECK(count_hash(natives::hash::DELETE_ENTITY_DEFERRED) == 1u);
    CHECK(count_hash(natives::hash::SET_ENTITY_HEADING) == 0u);
    CHECK(count_hash(natives::hash::APPLY_FORCE_TO_ENTITY) == 1u);
    CHECK(count_hash(natives::hash::SET_ENTITY_VELOCITY) == 1u);
    CHECK(scarlett::vehicle_pool_scan_count() == scans_armed);

    const CallRec* deleted = find_hash(natives::hash::DELETE_ENTITY_DEFERRED);
    CHECK(deleted != nullptr && deleted->args[0] == 1u && deleted->args[1] == 0x11ULL);

    const uint64_t wake_order[] = {
        natives::hash::SET_ENTITY_AS_MISSION_ENTITY,
        natives::hash::SET_ENTITY_LOAD_COLLISION_FLAG,
        natives::hash::SET_ENTITY_SHOULD_FREEZE_WAITING_ON_COLLISION,
        natives::hash::SET_ENTITY_COLLISION,
        natives::hash::FREEZE_ENTITY_POSITION,
        natives::hash::SET_ENTITY_DYNAMIC,
        natives::hash::SET_ENTITY_HAS_GRAVITY,
        natives::hash::SET_VEHICLE_GRAVITY,
        natives::hash::ACTIVATE_PHYSICS,
        natives::hash::SET_VEHICLE_ENGINE_ON,
        natives::hash::SET_VEHICLE_FORWARD_SPEED,
        natives::hash::SET_ENTITY_VELOCITY,
        natives::hash::APPLY_FORCE_TO_ENTITY,
    };
    std::size_t wake_at = mock.calls.size();
    for (std::size_t i = 0u; i < mock.calls.size(); ++i) {
        if (mock.calls[i].hash != natives::hash::DELETE_ENTITY_DEFERRED) {
            continue;
        }
        bool match = i + 1u + (sizeof(wake_order) / sizeof(wake_order[0])) <= mock.calls.size();
        for (std::size_t step = 0u; match && step < sizeof(wake_order) / sizeof(wake_order[0]); ++step) {
            if (mock.calls[i + 1u + step].hash != wake_order[step]) {
                match = false;
            }
        }
        if (match) {
            wake_at = i + 1u;
            break;
        }
    }
    CHECK(wake_at < mock.calls.size());
    if (wake_at < mock.calls.size()) {
        const CallRec& freeze_wait = mock.calls[wake_at + 2u];
        const CallRec& collision = mock.calls[wake_at + 3u];
        const CallRec& unfreeze = mock.calls[wake_at + 4u];
        const CallRec& dynamic = mock.calls[wake_at + 5u];
        const CallRec& forward = mock.calls[wake_at + 10u];
        const CallRec& velocity = mock.calls[wake_at + 11u];
        CHECK(freeze_wait.hash == natives::hash::SET_ENTITY_SHOULD_FREEZE_WAITING_ON_COLLISION);
        CHECK(freeze_wait.args[2] == 0u);
        CHECK(collision.args[2] == 1u && collision.args[3] == 1u && collision.args[4] == 0u);
        CHECK(unfreeze.args[2] == 0u);
        CHECK(dynamic.args[2] == 1u);
        CHECK(forward.args[0] == shell.lo && forward.args[1] == shell.hi);
        CHECK(velocity.args[0] == shell.lo && velocity.args[1] == shell.hi);
        const float speed = Mock::unpack_f32(forward.args[2]);
        const float expect_speed = std::sqrt(kVehicleCannonLaunchSpeedMps * kVehicleCannonLaunchSpeedMps +
                                              kVehicleCannonUpArcMps * kVehicleCannonUpArcMps);
        CHECK(std::fabs(speed - expect_speed) < 0.02f);
        const float vx = Mock::unpack_f32(velocity.args[2]);
        const float vy = Mock::unpack_f32(velocity.args[2] >> 32u);
        const float vz = Mock::unpack_f32(velocity.args[3]);
        CHECK(std::fabs(vx) < 0.02f);
        CHECK(std::fabs(vy - kVehicleCannonLaunchSpeedMps) < 0.02f);
        CHECK(std::fabs(vz - kVehicleCannonUpArcMps) < 0.02f);
    }

    TrainerTestAccess::advance_cannon(trainer, ped, 0.016);
    CHECK(count_hash(natives::hash::APPLY_FORCE_TO_ENTITY) == 1u);
    CHECK(count_hash(natives::hash::SET_ENTITY_HEADING) == 0u);
    CHECK(scarlett::vehicle_pool_scan_count() == scans_armed);

    trainer.detach_host();
}

} // namespace

void test_script_thread_banner() {
    using namespace vise_menu;
    struct Log {
        int waits = 0;
        static void VISE_CALL receive(void* context, vise_log_level_t level, vise_str_view_t message) {
            const std::string_view text(message.data, message.len);
            if (level == VISE_LOG_WARN && text.find("Waiting for game script thread") != std::string_view::npos) {
                ++static_cast<Log*>(context)->waits;
            }
        }
    } log;
    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &log;
    host.log = &Log::receive;
    Trainer trainer;
    trainer.attach_host(&host);
    MenuUi ui;
    ui.set_action_observer([&] { trainer.warn_if_waiting_for_script(); });
    int actions = 0;
    ui.set_page_builder([&](const std::string& id) {
        MenuPage page{};
        page.id = id;
        MenuRow row{};
        row.kind = RowKind::Action;
        row.label = "Apply weather";
        row.on_activate = [&] { ++actions; };
        page.rows.push_back(std::move(row));
        return page;
    });

    CHECK(trainer.hud_snapshot().script_tick_status == ScriptTickStatus::Waiting);
    CHECK(ui.script_status_banner(ScriptTickStatus::Waiting) == nullptr);
    ui.set_open(true);
    const char* banner = ui.script_status_banner(trainer.hud_snapshot().script_tick_status);
    CHECK(banner && std::string_view(banner) == "Waiting for game script thread (actions inactive)");
    CHECK(ui.script_status_banner(ScriptTickStatus::Stalled) != nullptr);
    CHECK(log.waits == 0);
    ui.nav_select();
    ui.nav_select();
    CHECK(actions == 2 && log.waits == 1);
    trainer.on_script_tick(0.016);
    CHECK(trainer.hud_snapshot().script_tick_status == ScriptTickStatus::Live);
    CHECK(ui.script_status_banner(trainer.hud_snapshot().script_tick_status) == nullptr);
    ui.nav_select();
    CHECK(actions == 3 && log.waits == 1);
    trainer.detach_host();
}

void test_fast_run_scripted_multiplier() {
    using namespace vise_menu;
    struct CallRec {
        uint64_t hash = 0u;
        uint32_t argc = 0u;
        std::array<uint64_t, 4> args{};
    };
    struct Mock {
        vise::NativeHandle ped{0x3101ULL, 0x4101ULL};
        vise::NativeHandle veh{0x5101ULL, 0x6101ULL};
        bool in_vehicle = false;
        bool ability_enabled = false;
        std::vector<CallRec> calls;
        static void log_fn(void*, vise_log_level_t, vise_str_view_t) {}
        static vise_status_t query_cap_fn(void*, vise_str_view_t, int32_t* out) {
            if (out) *out = 1;
            return VISE_OK;
        }
        static bool same_h(const vise_native_ctx_v1* nc, vise::NativeHandle h) noexcept {
            return nc->arg_count >= 2u && nc->args[0] == h.lo && nc->args[1] == h.hi;
        }
        static vise_status_t invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
            auto* st = static_cast<Mock*>(ctx);
            CallRec rec{};
            rec.hash = hash;
            rec.argc = nc->arg_count;
            for (uint32_t i = 0u; i < nc->arg_count && i < rec.args.size(); ++i) {
                rec.args[i] = nc->args[i];
            }
            st->calls.push_back(rec);
            nc->return_count = 0u;
            if (hash == natives::hash::DOES_ENTITY_EXIST) {
                const bool ok = same_h(nc, st->ped) || (st->in_vehicle && same_h(nc, st->veh));
                nc->returns[0] = ok ? 1u : 0u;
                nc->return_count = 1u;
            } else if (hash == natives::hash::GET_VEHICLE_PED_IS_USING) {
                const vise::NativeHandle h = st->in_vehicle ? st->veh : vise::NativeHandle{};
                nc->returns[0] = h.lo;
                nc->returns[1] = h.hi;
                nc->return_count = 2u;
            } else if (hash == natives::hash::PLAYER_PED_ID || hash == natives::hash::GET_PLAYER_PED) {
                nc->returns[0] = st->ped.lo;
                nc->returns[1] = st->ped.hi;
                nc->return_count = 2u;
            } else if (hash == natives::hash::IS_SPECIAL_ABILITY_ENABLED) {
                nc->returns[0] = st->ability_enabled ? 1u : 0u;
                nc->return_count = 1u;
            } else if (hash == natives::hash::PLAYER_ID) {
                nc->returns[0] = 0u;
                nc->return_count = 1u;
            }
            return VISE_OK;
        }
    };

    auto count = [](const Mock& m, uint64_t hash) {
        std::size_t n = 0u;
        for (const auto& c : m.calls) {
            if (c.hash == hash) ++n;
        }
        return n;
    };
    auto last_of = [](const Mock& m, uint64_t hash) -> const CallRec* {
        const CallRec* found = nullptr;
        for (const auto& c : m.calls) {
            if (c.hash == hash) found = &c;
        }
        return found;
    };

    Mock mock{};
    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = &Mock::log_fn;
    host.query_capability = &Mock::query_cap_fn;
    host.invoke_native = &Mock::invoke_fn;

    Trainer trainer;
    trainer.attach_host(&host);
    trainer.set_menu_input_state(true, false);
    trainer.on_script_tick(0.016);
    CHECK(count(mock, natives::hash::RESET_SCRIPTED_PLAYER_MOVE_SPEED_MULTIPLIER) == 1u);
    CHECK(count(mock, natives::hash::CLEAR_PED_MOVE_RATE_OVERRIDE) == 1u);
    for (const int group : {0, 2}) {
        for (const char* action : {"INPUT_ATTACK", "INPUT_PHONE", "INPUT_GAME_MENU_UP", "INPUT_MOVE_LR",
                                   "INPUT_LOOK_UD", "INPUT_VEH_MOVE_LR", "INPUT_VEH_ACCELERATE", "INPUT_VEH_HORN",
                                   "INPUT_SELECT_NEXT_WEAPON", "INPUT_MELEE_ATTACK"}) {
            CHECK(std::any_of(mock.calls.begin(), mock.calls.end(), [&](const CallRec& c) {
                return c.hash == natives::hash::DISABLE_CONTROL_ACTION && c.argc == 3u &&
                       c.args[0] == static_cast<uint64_t>(group) && c.args[1] == natives::joaat32(action) &&
                       c.args[2] == 1u;
            }));
        }
    }
    auto input_settings = trainer.menu_settings();
    input_settings.lock_game_input = false;
    trainer.set_menu_settings(input_settings);
    mock.calls.clear();
    trainer.on_script_tick(0.016);
    CHECK(count(mock, natives::hash::DISABLE_CONTROL_ACTION) == 0u);
    input_settings.lock_game_input = true;
    trainer.set_menu_settings(input_settings);
    mock.calls.clear();
    trainer.on_script_tick(0.016);
    CHECK(count(mock, natives::hash::DISABLE_CONTROL_ACTION) > 0u);
    CHECK(std::any_of(mock.calls.begin(), mock.calls.end(), [](const CallRec& c) {
        return c.hash == natives::hash::SET_PLAYER_CONTROL && c.argc == 3u && c.args[0] == 0u &&
               c.args[1] == 0u && c.args[2] == 0u;
    }));
    trainer.set_menu_input_state(false, false);
    mock.calls.clear();
    trainer.on_script_tick(0.016);
    CHECK(count(mock, natives::hash::RESET_SCRIPTED_PLAYER_MOVE_SPEED_MULTIPLIER) == 0u);
    CHECK(count(mock, natives::hash::DISABLE_CONTROL_ACTION) == 0u);
    CHECK(std::any_of(mock.calls.begin(), mock.calls.end(), [](const CallRec& c) {
        return c.hash == natives::hash::SET_PLAYER_CONTROL && c.argc == 3u && c.args[0] == 0u &&
               c.args[1] == 1u && c.args[2] == 0u;
    }));

    const MenuPage self = trainer.build_page("self");
    const auto focus = std::find_if(self.rows.begin(), self.rows.end(), [](const MenuRow& row) {
        return row.label == "Infinite Focus";
    });
    CHECK(focus != self.rows.end() && !focus->bool_val && focus->on_toggle);
    if (focus != self.rows.end() && focus->on_toggle) {
        focus->on_toggle(true);
        mock.calls.clear();
        trainer.on_script_tick(0.016);
        CHECK(count(mock, natives::hash::IS_SPECIAL_ABILITY_ENABLED) == 1u);
        CHECK(count(mock, natives::hash::CHANGE_PED_SPECIAL_ABILITY_METER) == 0u);
        mock.ability_enabled = true;
        trainer.on_script_tick(0.25);
        CHECK(count(mock, natives::hash::CHANGE_PED_SPECIAL_ABILITY_METER) == 1u);
        trainer.on_script_tick(0.016);
        CHECK(count(mock, natives::hash::CHANGE_PED_SPECIAL_ABILITY_METER) == 1u);
        focus->on_toggle(false);
        trainer.on_script_tick(0.25);
        CHECK(count(mock, natives::hash::CHANGE_PED_SPECIAL_ABILITY_METER) == 1u);
    }

    mock.calls.clear();
    TrainerTestAccess::set_fast_run(trainer, 3.0f, false, false);
    TrainerTestAccess::apply_self_tick(trainer, mock.ped);

    const CallRec* set_speed = last_of(mock, natives::hash::SET_SCRIPTED_PLAYER_MOVE_SPEED_MULTIPLIER);
    CHECK(set_speed != nullptr);
    CHECK(set_speed->argc == 2u);
    uint32_t bits = 0u;
    std::memcpy(&bits, &set_speed->args[0], sizeof(bits));
    float got = 0.0f;
    std::memcpy(&got, &bits, sizeof(got));
    CHECK(std::fabs(got - 3.0f) < 0.001f);
    // Disassembly @ 0x140FDC7DF: bool=false (0) applies the post-clamp multiplier at 0x140FDC80E.
    CHECK(set_speed->args[1] == 0u);

    const CallRec* move = last_of(mock, natives::hash::SET_PED_MOVE_RATE_OVERRIDE);
    CHECK(move != nullptr);
    CHECK(move->argc == 3u);
    CHECK(move->args[0] == mock.ped.lo && move->args[1] == mock.ped.hi);
    std::memcpy(&bits, &move->args[2], sizeof(bits));
    std::memcpy(&got, &bits, sizeof(got));
    // Offline fallback clamps SET_PED_MOVE_RATE_OVERRIDE to 1.15f (1.0.2.1 rejects > 1.15f);
    // live gameplay writes unclamped rate via CPed move component +0x1D1C/+0x1D20.
    CHECK(std::fabs(got - 1.15f) < 0.001f);
    // Idle ped (not sprinting/running) must NOT receive velocity injection.
    CHECK(count(mock, natives::hash::SET_ENTITY_VELOCITY) == 0u);
    CHECK(count(mock, natives::hash::SET_ENTITY_COORDS_NO_OFFSET) == 0u);

    // Bodyguard spawner hub pages build cleanly and expose all 2,530 peds.
    const MenuPage bg_hub = trainer.build_page("bg_spawn_hub");
    CHECK(bg_hub.id == "bg_spawn_hub");
    CHECK(bg_hub.rows.size() >= ped_catalog::kPedCategories.size() + 3u);
    const MenuPage bg_quick = trainer.build_page("bg_spawn_quick");
    CHECK(bg_quick.id == "bg_spawn_quick" && bg_quick.searchable);
    const MenuPage bg_all = trainer.build_page("bg_spawn_all");
    CHECK(bg_all.id == "bg_spawn_all" && bg_all.searchable);
    CHECK(bg_all.rows.size() >= ped_catalog::kPedCatalog.size());
    const MenuPage bg_cat0 = trainer.build_page("bg_spawn_cat_0");
    CHECK(bg_cat0.id == "bg_spawn_cat_0" && bg_cat0.searchable);

    mock.calls.clear();
    mock.in_vehicle = true;
    TrainerTestAccess::apply_self_tick(trainer, mock.ped);
    CHECK(count(mock, natives::hash::SET_SCRIPTED_PLAYER_MOVE_SPEED_MULTIPLIER) == 0u);
    CHECK(count(mock, natives::hash::RESET_SCRIPTED_PLAYER_MOVE_SPEED_MULTIPLIER) == 1u);
    CHECK(count(mock, natives::hash::CLEAR_PED_MOVE_RATE_OVERRIDE) >= 1u);

    mock.calls.clear();
    mock.in_vehicle = false;
    TrainerTestAccess::set_fast_run(trainer, 2.5f, true, false);
    TrainerTestAccess::apply_self_tick(trainer, mock.ped);
    CHECK(count(mock, natives::hash::SET_SCRIPTED_PLAYER_MOVE_SPEED_MULTIPLIER) == 0u);

    mock.calls.clear();
    TrainerTestAccess::set_fast_run(trainer, 2.0f, false, false);
    TrainerTestAccess::apply_self_tick(trainer, mock.ped);
    CHECK(count(mock, natives::hash::SET_SCRIPTED_PLAYER_MOVE_SPEED_MULTIPLIER) == 1u);

    mock.calls.clear();
    TrainerTestAccess::set_fast_run(trainer, 1.0f, false, false);
    TrainerTestAccess::apply_self_tick(trainer, mock.ped);
    CHECK(count(mock, natives::hash::RESET_SCRIPTED_PLAYER_MOVE_SPEED_MULTIPLIER) == 1u);
    CHECK(count(mock, natives::hash::SET_SCRIPTED_PLAYER_MOVE_SPEED_MULTIPLIER) == 0u);
    const CallRec* cleared = last_of(mock, natives::hash::CLEAR_PED_MOVE_RATE_OVERRIDE);
    CHECK(cleared != nullptr);
    CHECK(cleared->argc == 2u);
    CHECK(cleared->args[0] == mock.ped.lo && cleared->args[1] == mock.ped.hi);

    mock.calls.clear();
    TrainerTestAccess::set_fast_run(trainer, 3.0f, false, false);
    TrainerTestAccess::apply_self_tick(trainer, mock.ped);
    mock.calls.clear();
    trainer.shutdown_restore();
    CHECK(count(mock, natives::hash::RESET_SCRIPTED_PLAYER_MOVE_SPEED_MULTIPLIER) >= 1u);
    CHECK(count(mock, natives::hash::CLEAR_PED_MOVE_RATE_OVERRIDE) >= 1u);
    trainer.detach_host();
}

void test_world_poi_and_scenario_catalogs() {
    using namespace vise_menu;

    // 1. Validate World POI catalog integrity, Leonida bounds, and category counts.
    CHECK(kWorldPoiCategories.size() == 16u);
    CHECK(kWorldPoiCatalog.size() == 2757u);
    std::unordered_map<std::string, std::size_t> poi_counts;
    for (const auto& entry : kWorldPoiCatalog) {
        CHECK(entry.name != nullptr && entry.name[0] != '\0');
        CHECK(entry.category != nullptr && entry.category[0] != '\0');
        CHECK(std::isfinite(entry.x) && std::isfinite(entry.y) && std::isfinite(entry.z));
        CHECK(is_within_leonida_bounds(entry.x, entry.y));
        ++poi_counts[entry.category];
    }
    std::size_t poi_sum = 0u;
    for (const auto& cat : kWorldPoiCategories) {
        CHECK(cat.count > 0u);
        CHECK(poi_counts[cat.id] == cat.count);
        poi_sum += cat.count;
    }
    CHECK(poi_sum == kWorldPoiCatalog.size());

    // 2. Validate all 742 NPC scenarios, category counts, and JOAAT32 hashes.
    CHECK(kScenarioCategories.size() == 10u);
    CHECK(kScenarioCatalog.size() == 742u);
    std::unordered_map<std::string, std::size_t> scen_counts;
    for (const auto& entry : kScenarioCatalog) {
        CHECK(entry.raw_name != nullptr && entry.raw_name[0] != '\0');
        CHECK(entry.display != nullptr && entry.display[0] != '\0');
        CHECK(entry.hash != 0u);
        CHECK(entry.hash == natives::joaat32(entry.raw_name));
        ++scen_counts[entry.category];
    }
    std::size_t scen_sum = 0u;
    for (const auto& cat : kScenarioCategories) {
        CHECK(cat.count > 0u);
        CHECK(scen_counts[cat.id] == cat.count);
        scen_sum += cat.count;
    }
    CHECK(scen_sum == kScenarioCatalog.size());

    // 3. Validate Trainer submenu pages for World POIs & Scenarios.
    Trainer trainer;
    const MenuPage tp_pois = trainer.build_page("tp_pois");
    CHECK(tp_pois.id == "tp_pois");
    CHECK(tp_pois.searchable);
    CHECK(tp_pois.rows.size() >= kWorldPoiCategories.size() + 2u);

    const MenuPage tp_poi_all = trainer.build_page("tp_poi_all");
    CHECK(tp_poi_all.id == "tp_poi_all");
    CHECK(tp_poi_all.searchable);
    CHECK(tp_poi_all.rows.size() == kWorldPoiCatalog.size());

    const MenuPage guns = trainer.build_page("poi_cat_gun_stores");
    CHECK(guns.id == "poi_cat_gun_stores");
    CHECK(guns.searchable);
    CHECK(guns.rows.size() == poi_counts["poi_cat_gun_stores"]);

    const MenuPage self_scens = trainer.build_page("self_scenarios");
    CHECK(self_scens.id == "self_scenarios");
    CHECK(self_scens.searchable);
    CHECK(self_scens.rows.size() >= kScenarioCategories.size() + 2u);

    const MenuPage all_scens = trainer.build_page("self_scen_all");
    CHECK(all_scens.id == "self_scen_all");
    CHECK(all_scens.searchable);
    CHECK(all_scens.rows.size() == kScenarioCatalog.size() + 1u);

    const MenuPage sit_scens = trainer.build_page("scen_cat_sit");
    CHECK(sit_scens.id == "scen_cat_sit");
    CHECK(sit_scens.searchable);
    CHECK(sit_scens.rows.size() == scen_counts["scen_cat_sit"] + 1u);
}

// Fresh installs default to Insert (0x2D) so F4 stays free for Kerosene.
// Users who keep F4 (0x73) also keep Insert as a secondary key, and Home is
// not also "jump to top" when it is the key that opens the menu.
void test_toggle_keys_do_not_collide() {
    using vise_menu::MenuSettings;
    using vise_menu::menu_home_key_is_free;
    using vise_menu::menu_toggle_key_label;
    using vise_menu::menu_toggle_keys;
    CHECK(MenuSettings{}.toggle_vk == 0x2D);
    CHECK((menu_toggle_keys(0x2D) == std::array<int, 2>{0x2D, 0x2D}));
    CHECK((menu_toggle_keys(0) == std::array<int, 2>{0x2D, 0x2D}));
    CHECK((menu_toggle_keys(0x73) == std::array<int, 2>{0x73, 0x2D}));
    CHECK((menu_toggle_keys(0x74) == std::array<int, 2>{0x74, 0x74}));
    CHECK((menu_toggle_keys(0x24) == std::array<int, 2>{0x24, 0x24}));
    CHECK(!menu_home_key_is_free(0x24));
    CHECK(menu_home_key_is_free(0x2D));
    CHECK(menu_home_key_is_free(0x73));
    CHECK(menu_toggle_key_label(0x2D) == "Insert");
    CHECK(menu_toggle_key_label(0) == "Insert");
    CHECK(menu_toggle_key_label(0x73) == "F4 or Insert");
    CHECK(menu_toggle_key_label(0x74) == "F5");
    CHECK(menu_toggle_key_label(0x24) == "Home");
}

void test_menu_font_density_matches_painted_size() {
    using vise_menu::compute_menu_layout;
    using vise_menu::kMenuFontPx;
    using vise_menu::menu_font_density;
    vise_menu::MenuSettings s{};

    // Glyphs are rasterized at the size the rows are painted at.
    for (const float height : {1080.0f, 1440.0f, 2160.0f}) {
        const float width = height * 16.0f / 9.0f;
        const float painted = compute_menu_layout(s, width, height, false).body_size;
        CHECK(approx_eq(menu_font_density(s, width, height, false) * kMenuFontPx, painted, 0.01f));
    }

    // Never below the font's own size, never past the cap.
    CHECK(approx_eq(menu_font_density(s, 1280.0f, 720.0f, false), 1.0f));
    s.ui_scale = 1.5f;
    s.font_scale = 1.5f;
    CHECK(approx_eq(menu_font_density(s, 7680.0f, 4320.0f, false), vise_menu::kMaxMenuFontDensity));

    // Sizes past the CJK cap ask for the same atlas, so resizing does not rebuild it.
    CHECK(menu_font_density(s, 3840.0f, 2152.0f, true) == vise_menu::kMaxCjkFontDensity);
    CHECK(menu_font_density(s, 3840.0f, 2160.0f, true) == vise_menu::kMaxCjkFontDensity);
}

void test_menu_layout_scales_with_ui_scale_and_resolution() {
    using vise_menu::compute_menu_layout;
    vise_menu::MenuSettings s{};

    // 1080p at 1.0x: identical to the pre-layout formulas.
    const auto l1080 = compute_menu_layout(s, 1920.0f, 1080.0f, false);
    CHECK(approx_eq(l1080.scale, 1.0f));
    CHECK(approx_eq(l1080.row_h, 38.0f));
    CHECK(approx_eq(l1080.header_h, 121.0f));
    CHECK(approx_eq(l1080.body_size, 19.0f));
    CHECK(approx_eq(l1080.menu_w, 432.0f));

    // 4K: the whole panel doubles, so text keeps its share of the screen.
    const auto l4k = compute_menu_layout(s, 3840.0f, 2160.0f, false);
    CHECK(approx_eq(l4k.scale, 2.0f));
    CHECK(approx_eq(l4k.header_h, l1080.header_h * 2.0f, 1.0f));
    CHECK(approx_eq(l4k.row_h, l1080.row_h * 2.0f, 1.0f));
    CHECK(approx_eq(l4k.body_size, l1080.body_size * 2.0f, 1.0f));
    CHECK(approx_eq(l4k.menu_w, l1080.menu_w * 2.0f, 1.0f));

    // ui_scale 1.5 at 1080p scales text and rows, not just the panel width.
    s.ui_scale = 1.5f;
    const auto l15 = compute_menu_layout(s, 1920.0f, 1080.0f, false);
    CHECK(approx_eq(l15.scale, 1.5f));
    CHECK(approx_eq(l15.body_size, 28.5f));
    CHECK(approx_eq(l15.row_h, l1080.row_h * 1.5f, 1.0f));
    s.ui_scale = 1.0f;

    // 720p keeps the old small-screen behaviour.
    const auto l720 = compute_menu_layout(s, 1280.0f, 720.0f, false);
    CHECK(approx_eq(l720.scale, 1.0f));
    CHECK(approx_eq(l720.body_size, 16.2f));
    CHECK(approx_eq(l720.row_h, 27.0f));

    // The estimated panel at 4K stays on screen.
    vise_menu::MenuUi ui{};
    ui.set_open(true);
    ui.set_page_builder([](const std::string& id) {
        vise_menu::MenuPage p{};
        p.id = id;
        p.subtitle = "Main";
        for (int i = 0; i < 20; ++i) {
            p.rows.push_back(make_action("Row " + std::to_string(i)));
        }
        return p;
    });
    const auto b4k = ui.menu_panel_bounds(3840.0f, 2160.0f);
    CHECK(b4k.x >= 8.0f && b4k.y >= 8.0f);
    CHECK(b4k.x + b4k.width <= 3840.0f);
    CHECK(b4k.y + b4k.height <= 2160.0f);
}

void test_handling_submenu_and_i18n_ui_rendering() {
    using namespace vise_menu;

    // Ensure clean default language on entry and exit.
    struct LangGuard {
        ~LangGuard() { (void)global_menu_i18n().set_language("en"); }
    } lang_guard;
    (void)global_menu_i18n().set_language("en");

    Trainer trainer;
    const MenuPage veh_page = trainer.build_page("vehicle");
    bool has_handling_sub = false;
    for (const auto& r : veh_page.rows) {
        if (r.kind == RowKind::Submenu && r.target_menu == "veh_handling") {
            has_handling_sub = true;
            break;
        }
    }
    CHECK(has_handling_sub);

    const MenuPage h_page = trainer.build_page("veh_handling");
    CHECK(h_page.id == "veh_handling");
    CHECK(h_page.subtitle == "HANDLING & STANCE");
    bool found_drift = false;
    bool found_camber = false;
    bool found_reset = false;
    for (const auto& r : h_page.rows) {
        if (r.label == "Drift Mode (Low Grip)" && r.on_toggle) {
            found_drift = true;
            r.on_toggle(true);
        }
        if (r.label == "Front Wheel Camber" && r.on_float) {
            found_camber = true;
            r.on_float(-8.5f);
        }
        if (r.label == "Reset Handling & Stance to Stock" && r.on_activate) {
            found_reset = true;
        }
    }
    CHECK(found_drift && found_camber && found_reset);
    const VehicleHandlingTuning tuned = trainer.vehicle_handling_tuning();
    CHECK(tuned.drift_mode);
    CHECK(approx_eq(tuned.front_camber_deg, -8.5f));

    trainer.reset_vehicle_handling_to_stock();
    CHECK(handling_tuning_is_stock(trainer.vehicle_handling_tuning()));

    // Verify Settings > Appearance > Language switches live to zh-CN & translates MenuUi + renders via fallback glyphs.
    MenuUi ui;
    ui.set_open(true);
    ui.set_page_builder([&trainer](const std::string& id) { return trainer.build_page(id); });
    trainer.set_settings_sink([&ui](const MenuSettings& s) { ui.set_settings(s); });

    const MenuPage set_page = trainer.build_page("settings");
    bool switched_zh = false;
    for (const auto& r : set_page.rows) {
        if (r.label == "Language" && r.kind == RowKind::Choice && r.on_choice) {
            CHECK(r.choices.size() >= 2u);
            CHECK(r.choices[0] == "English");
            CHECK(r.choices[1] == "简体中文");
            r.on_choice(1);
            switched_zh = true;
            break;
        }
    }
    CHECK(switched_zh);
    CHECK(ui.settings().language == "zh-CN");
    CHECK(global_menu_i18n().language() == "zh-CN");
    {
        trainer.set_wardrobe_show_all_genders(true);
        trainer.set_ped_show_all_models(true);
#ifdef _WIN32
        char* report_path = nullptr;
        size_t path_size = 0;
        _dupenv_s(&report_path, &path_size, "VISE_ZH_AUDIT");
        const std::string path = report_path ? report_path : "";
        std::free(report_path);
#else
        const auto* env = std::getenv("VISE_ZH_AUDIT");
        const std::string path = env ? env : "";
#endif
        std::ofstream out;
        if (!path.empty()) {
            out.open(path, std::ios::binary);
            CHECK(out.good());
        }
        std::set<std::string> visited;
        std::vector<std::string> ids = {
            "main", "self", "self_protagonist", "self_criminal_profile", "self_relationship",
            "self_bodyguards", "bg_spawn_hub", "bg_spawn_quick", "bg_spawn_all", "self_scenarios",
            "self_scen_all", "self_animations", "self_anim_favorites", "self_anim_all", "self_core_stats",
            "wanted", "wanted_record", "vehicle", "veh_mods", "veh_extras",
            "veh_handling", "veh_spawner", "veh_favorites", "veh_recent", "veh_search",
            "veh_presets", "veh_spawn_opts", "weapon", "weap_loadouts", "weap_give",
            "teleport", "tp_presets", "tp_pois", "tp_poi_all", "tp_saved_locations",
            "tp_saved", "tp_bookmarks", "tp_saved_delete", "camera", "camera_freecam",
            "world", "world_missions", "world_missions_verified", "world_missions_all", "world_carry",
            "world_zones", "world_audio", "world_weather", "world_water", "world_fx",
            "world_pop", "world_time", "luau_scripts", "luau_examples", "extensions",
            "misc", "misc_diagnostics", "loadouts", "loadouts_delete", "settings",
            "settings_diagnostics", "settings_perf", "obj_spawner", "obj_verified", "obj_live",
            "obj_manage", "wardrobe_models", "model_changer", "model_quick_picks", "model_all",
            "model_nearby", "model_verified", "model_live", "wardrobe_customizer", "wardrobe_clothing",
            "wardrobe_hair_body", "wardrobe_all", "wardrobe_catalog", "wardrobe_strip",
        };
        for (auto x : {"model_nearby_act_0","obj_inspect_0","ext_empty"}) ids.emplace_back(x);
        auto clean = [](std::string value) {
            for (char& c : value) if(c == '\t' || c == '\n' || c == '\r') c = ' ';
            return value;
        };
        for (std::size_t j=0;j<ids.size() && j<20000;++j) {
            const auto id=ids[j];
            if (!visited.insert(id).second) continue;
            const auto before=trainer.build_page(id);
            auto after=before;
            localize_menu_page(after, global_menu_i18n());
            CHECK(before.id == after.id);
            CHECK(before.rows.size() == after.rows.size());
            if (id == "world_zones") CHECK(after.rows.size() == 15);
            if (id == "wardrobe_all") CHECK(after.rows.size() >= wardrobe_catalog::kWardrobeItems.size());
            if (id == "model_all") CHECK(after.rows.size() >= ped_catalog::kPedCatalog.size());
            if (id == "tp_poi_all") CHECK(after.rows.size() == kWorldPoiCatalog.size());
            auto record=[&](int n,const char* field,const std::string& a,const std::string& b) {
                if (!a.empty()) CHECK(!b.empty());
                const std::string_view kind(field);
                // Catalogue labels may be proper nouns, raw IDs or player-supplied names.
                // All help text, input prompts and built-in titles must pass translation.
                if (!a.empty() && (kind == "desc" || kind == "input" || kind == "subtitle" ||
                    (id == "world_zones" && (kind == "label" || kind == "right"))) &&
                    a.find_first_of("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ") != std::string::npos) {
                    if (std::none_of(b.begin(), b.end(), [](unsigned char c) { return c >= 0xE0; })) {
                        std::fprintf(stderr, "Unlocalized field: %s #%d %s: %s\n",id.c_str(),n,field,a.c_str());
                        CHECK(false);
                    }
                }
                if (out.is_open() && !a.empty()) out<<id<<'\t'<<n<<'\t'<<field<<'\t'<<clean(a)<<'\t'<<clean(b)<<'\n';
            };
            record(-1,"id",id,before.id);
            record(-1,"subtitle",before.subtitle,after.subtitle);
            for (std::size_t k=0;k<before.rows.size();++k) {
                const auto& a=before.rows[k];
                const auto& b=after.rows[k];
                CHECK(a.target_menu == b.target_menu);
                CHECK(a.input_initial == b.input_initial);
                CHECK(a.choices.size() == b.choices.size());
                // Skip host-machine user mod entries from %LOCALAPPDATA%\VISE\custom_menu.json.
                if (id == "extensions" && a.target_menu.starts_with("ext_") && a.target_menu != "ext_empty")
                    continue;
                if (a.label != b.label) CHECK(b.search_aliases.starts_with(a.label));
                if(!a.target_menu.empty()) ids.push_back(a.target_menu);
                record(int(k),"label",a.label,b.label);
                record(int(k),"desc",a.description,b.description);
                record(int(k),"right",a.right_text,b.right_text);
                record(int(k),"input",a.input_prompt,b.input_prompt);
                for (std::size_t x=0;x<a.choices.size();++x) record(int(k),"choice",a.choices[x],b.choices[x]);
            }
        }
        CHECK(ids.size() < 20000);
        CHECK(visited.size() >= 316);
        const auto& zh = global_menu_i18n();
        CHECK(zh.translate("Current Area / Region") == "当前位置／区域");
        CHECK(zh.translate("Vice Beach / Keys") == "罪城海滩／群岛");
        CHECK(zh.translate("Off Road | N/A") == "不在道路上 · 无数据");
        CHECK(zh.translate("On Road | N/A") == "在道路上 · 无数据");
        CHECK(zh.translate("On Road | 45 MPH") == "在道路上 · 45 英里/小时");
        CHECK(zh.translate("Off Road | 0 MPH") == "不在道路上 · 0 英里/小时");
        CHECK(zh.translate("0x1234ABCD") == "0x1234ABCD");
        CHECK(zh.translate_in("en","On Road | 45 MPH") == "On Road | 45 MPH");
        CHECK(zh.translate("Weather: Drizzle") == "天气：毛毛雨");
        CHECK(zh.translate("No safe ped coord found nearby") == "附近没有安全的落脚点");
        CHECK(zh.translate("Current Street Hash") == "当前街道哈希值");
        CHECK(zh.translate("Pausemap Zone Override") == "覆盖暂停菜单地图区域");

        // Enforce 100% zh-CN coverage with zero leftover untranslated English words across all 4,774 Prop Catalog rows.
        {
            const auto is_allowed_prop_ascii = [](std::string_view tok) -> bool {
                if (tok.empty()) return true;
                // Pure variant codes like 01A, 02B, 15A, 01Aa, 2A, 00.
                if (tok[0] >= '0' && tok[0] <= '9') {
                    std::size_t idx = 0;
                    while (idx < tok.size() && tok[idx] >= '0' && tok[idx] <= '9') ++idx;
                    if (tok.size() - idx <= 2) {
                        bool ok = true;
                        for (; idx < tok.size(); ++idx) {
                            const char c = tok[idx];
                            if (!((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z'))) { ok = false; break; }
                        }
                        if (ok) return true;
                    }
                }
                // Explicit technical / brand / measurement / variant-letter whitelist only.
                static constexpr std::string_view kAllowed[] = {
                    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M",
                    "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
                    "AC", "AM", "ATM", "ATV", "AV", "BBQ", "BMX", "CCTV", "CD", "CO2",
                    "CPU", "Ctrl", "DC", "DJ", "DVD", "EU", "FM", "FPS", "GPS", "GT",
                    "HD", "HDMI", "HP", "HVAC", "ID", "IPA", "LED", "LP", "LPG", "LTD",
                    "MP3", "PC", "PVC", "RFID", "RV", "SOS", "SUV", "TV", "UK", "US",
                    "USA", "USB", "UV", "VC", "VIP", "VR", "WC", "WiFi", "Wi", "Fi",
                    "XL", "XXL", "XS", "ABI", "Dodo",
                    "A1", "B1", "C1", "C3", "D1", "D2", "E1", "F1", "G1", "G2", "G3", "N1",
                    "BK04", "DS08", "DS13", "MAR03", "NM01", "SB07", "SJ152", "SN42", "TW2", "TW10", "LOLR4",
                    "V8", "3D", "4K", "5G",
                };
                for (std::string_view ok : kAllowed) {
                    if (tok == ok) return true;
                }
                return false;
            };
            std::vector<std::string> prop_pages = {"obj_all", "obj_pictures"};
            for (int gi = 0; gi < 19; ++gi) prop_pages.push_back("obj_group_" + std::to_string(gi));
            std::size_t prop_rows_checked = 0;
            std::size_t prop_failures = 0;
            for (const auto& pid : prop_pages) {
                auto page = trainer.build_page(pid);
                localize_menu_page(page, zh);
                for (std::size_t r = 0; r < page.rows.size(); ++r) {
                    const auto& row = page.rows[r];
                    if (row.kind != RowKind::Action) continue;
                    if (pid == "obj_all") ++prop_rows_checked;
                    const std::string& lbl = row.label;
                    const bool has_cjk = std::any_of(lbl.begin(), lbl.end(),
                        [](unsigned char c) { return c >= 0xE0; });
                    if (!has_cjk) {
                        if (prop_failures < 40) {
                            std::fprintf(stderr, "Prop missing CJK: %s #%zu: %s\n", pid.c_str(), r, lbl.c_str());
                        }
                        ++prop_failures;
                        CHECK(false);
                        continue;
                    }
                    // Check every contiguous ASCII alphanumeric token in lbl.
                    std::size_t pos = 0;
                    while (pos < lbl.size()) {
                        const auto uc = static_cast<unsigned char>(lbl[pos]);
                        if ((uc >= 'A' && uc <= 'Z') || (uc >= 'a' && uc <= 'z') || (uc >= '0' && uc <= '9')) {
                            const std::size_t start = pos;
                            bool has_letter = false;
                            while (pos < lbl.size()) {
                                const auto c = static_cast<unsigned char>(lbl[pos]);
                                if ((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z')) { has_letter = true; ++pos; }
                                else if (c >= '0' && c <= '9') { ++pos; }
                                else break;
                            }
                            if (has_letter) {
                                const std::string_view tok(lbl.data() + start, pos - start);
                                if (!is_allowed_prop_ascii(tok)) {
                                    if (prop_failures < 40) {
                                        std::fprintf(stderr, "Prop leftover ASCII token '%.*s': %s #%zu: %s\n",
                                                     int(tok.size()), tok.data(), pid.c_str(), r, lbl.c_str());
                                    }
                                    ++prop_failures;
                                    CHECK(false);
                                }
                            }
                        } else {
                            ++pos;
                        }
                    }
                }
            }
            CHECK(prop_rows_checked == 4774u);
            std::fprintf(stderr, "prop catalog zh-CN audit: %zu rows, %zu failures\n", prop_rows_checked, prop_failures);
        }
        std::fprintf(stderr,"audit pages=%zu\n",visited.size());
        trainer.set_wardrobe_show_all_genders(false);
        trainer.set_ped_show_all_models(false);
    }
    const auto check_localized = [&](const std::string& id, bool catalogue) {
        const auto page = trainer.build_page(id);
        CHECK(!page.rows.empty());
        auto check = [&](const std::string& value) {
            if (value.find_first_of("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ") == std::string::npos) return;
            if (global_menu_i18n().translate(value) == value) {
                std::fprintf(stderr, "Missing zh-CN %s: %s\n", id.c_str(), value.c_str());
                CHECK(false);
            }
        };
        check(page.subtitle);
        for (const auto& row : page.rows) {
            if (!catalogue || !row.on_activate) check(row.label);
            check(row.description);
            check(row.right_text);
            check(row.input_prompt);
            for (const auto& choice : row.choices) check(choice);
        }
    };
    for (const auto* id : {"wardrobe_models","model_changer","model_nearby","model_live","wardrobe_customizer",
                           "wardrobe_clothing","wardrobe_hair_body","wardrobe_catalog","wardrobe_strip",
                           "model_quick_picks","model_verified"}) check_localized(id, false);
    for (const auto* id : {"model_all","wardrobe_all"}) check_localized(id, true);
    for (int i = 0; i < 9; ++i) check_localized("model_cat_" + std::to_string(i), true);
    for (int i = 0; i < 43; ++i) check_localized("wardrobe_cat_" + std::to_string(i), true);
    CHECK(global_menu_i18n().translate("RB+Left") == "RB+左");
    CHECK(global_menu_i18n().translate("Restore Lucia") == "切换回露西娅");
    CHECK(global_menu_i18n().translate("Model Changer (NPCs & Peds)") == "切换模型（人物与动物）");
    CHECK(global_menu_i18n().translate("12.0m | HP 90") == "12.0 米 · 生命值 90");
    CHECK(global_menu_i18n().translate("2319 peds") == "2319 个模型");
    CHECK(global_menu_i18n().translate("12 peds") == "12 个模型");
    CHECK(global_menu_i18n().translate("wardrobe.label.Brand Tank (Light Pink)") == "Brand 背心（浅粉色）");
    CHECK(global_menu_i18n().translate_in("en", "Restore Lucia") == "Restore Lucia");
    // Exercise actual page-builder fields, not just the item catalog.
    for (const auto* id : {"weapon","weap_loadouts"}) {
        const auto page = trainer.build_page(id);
        CHECK(!page.rows.empty());
        for (const auto& row : page.rows) {
            for (const auto& value : {row.label, row.right_text, row.description}) {
                if (value.find_first_of("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ") == std::string::npos) continue;
                if (global_menu_i18n().translate(value) == value) {
                    std::fprintf(stderr, "Missing zh-CN: %s\n", value.c_str());
                    CHECK(false);
                }
            }
        }
    }
    CHECK(std::string(ui.script_status_banner(ScriptTickStatus::Waiting)) ==
          "正在等待游戏脚本线程（操作暂未生效）");

    // Verify localize_menu_page, search_aliases, pinyin search, and veh_versions_ subtitle handling.
    {
        auto main_page = trainer.build_page("main");
        auto loc_main = main_page;
        localize_menu_page(loc_main, global_menu_i18n());
        CHECK(loc_main.subtitle == "主菜单");
        CHECK(loc_main.rows.size() == main_page.rows.size());
        CHECK(!loc_main.rows.empty());
        CHECK(loc_main.rows[0].label == "玩家选项");
        CHECK(loc_main.rows[0].search_aliases.starts_with("Self Menu"));

        MenuPage vers{};
        vers.id = "veh_versions_test";
        vers.subtitle = "Test Car (4)";
        localize_menu_page(vers, global_menu_i18n());
        CHECK(vers.subtitle.starts_with("原厂预设 · "));

        // Verify pinyin alias attachment and search matching through MenuUi filter.
        MenuPage pinyin_page{};
        pinyin_page.id = "veh_pinyin_test";
        pinyin_page.subtitle = "PINYIN TEST";
        pinyin_page.searchable = true;
        {
            MenuRow r{};
            r.kind = RowKind::Action;
            r.label = "PISTOLS"; // translates to "手枪" -> pinyin "shouqiang sq"
            pinyin_page.rows.push_back(std::move(r));
            MenuRow r2{};
            r2.kind = RowKind::Action;
            r2.label = "MELEE"; // translates to "近战武器" -> pinyin "jinzhanwuqi jzwq"
            pinyin_page.rows.push_back(std::move(r2));
        }
        auto loc_pinyin = pinyin_page;
        localize_menu_page(loc_pinyin, global_menu_i18n());
        CHECK(loc_pinyin.rows[0].label == "手枪");
        CHECK(loc_pinyin.rows[0].search_aliases.find("shouqiang") != std::string::npos);

        MenuUi search_ui;
        search_ui.set_page_builder([pinyin_page](const std::string&) { return pinyin_page; });
        search_ui.set_open(true);
        search_ui.set_filter_text("shouqiang");
        CHECK(search_ui.filtered_row_count() == 1);
        search_ui.set_filter_text("jzwq");
        CHECK(search_ui.filtered_row_count() == 1);
        search_ui.set_filter_text("PISTOLS");
        CHECK(search_ui.filtered_row_count() == 1);
        search_ui.clear_filter();
        CHECK(search_ui.filtered_row_count() == 2);

        MenuPage accent_page{};
        accent_page.id = "accent_search_test";
        accent_page.searchable = true;
        for (const char* label : {"Điểm đến ưa thích", "Bảo vệ lượt chơi"}) {
            MenuRow r{};
            r.kind = RowKind::Action;
            r.label = label;
            accent_page.rows.push_back(std::move(r));
        }
        MenuUi accent_ui;
        accent_ui.set_page_builder([accent_page](const std::string&) { return accent_page; });
        accent_ui.set_open(true);
        for (const char* query : {"ƯA THÍCH", "ĐIỂM ĐẾN", "BẢO VỆ", "CHƠI"}) {
            accent_ui.set_filter_text(query);
            CHECK(accent_ui.filtered_row_count() == 1);
        }

        // Regression checks for review findings: exact wardrobe override priority,
        // scoped prop.model lookup vs bare-model expansion, and pinyin lookup with
        // model-ID suffixes while keeping full-label aliases first.
        std::error_code ec;
        const auto tmp_dir = std::filesystem::temp_directory_path(ec) / "vise_menu_zhcn_review_ui";
        std::filesystem::remove_all(tmp_dir, ec);
        std::filesystem::create_directories(tmp_dir, ec);
        {
            std::ofstream zh(tmp_dir / "zh-CN.json", std::ios::binary);
            zh << R"json({
                "Blue Jacket": "自定义夹克",
                "cnw.Blue Jacket": "蓝色夹克",
                "cnw.Red Cap": "红帽",
                "prop_test_bare_override_99x": "工业门 · prop_test_bare_override_99x",
                "prop.model.prop_custom_explicit": "显式模型翻译",
                "Bravado Banshee": "女妖 · banshee",
                "Ambulance 1": "救护车 · 1"
            })json";
        }
        MenuI18n review_i18n(tmp_dir);
        CHECK(review_i18n.set_language("zh-CN"));

        MenuPage ward_page{};
        ward_page.id = "wardrobe_all";
        {
            MenuRow exact_row{};
            exact_row.kind = RowKind::Action;
            exact_row.label = "Blue Jacket";
            exact_row.on_secondary = []() {};
            ward_page.rows.push_back(std::move(exact_row));

            MenuRow fallback_row{};
            fallback_row.kind = RowKind::Action;
            fallback_row.label = "Red Cap";
            fallback_row.on_secondary = []() {};
            ward_page.rows.push_back(std::move(fallback_row));
        }
        localize_menu_page(ward_page, review_i18n);
        CHECK(ward_page.rows[0].label == "自定义夹克");
        CHECK(ward_page.rows[1].label == "红帽");

        MenuPage prop_page{};
        prop_page.id = "obj_all";
        {
            MenuRow miss_scoped{};
            miss_scoped.kind = RowKind::Action;
            miss_scoped.id = "obj_all/prop_test_bare_override_99x";
            miss_scoped.label = "Door 01A R";
            prop_page.rows.push_back(std::move(miss_scoped));

            MenuRow hit_scoped{};
            hit_scoped.kind = RowKind::Action;
            hit_scoped.id = "obj_all/prop_custom_explicit";
            hit_scoped.label = "Custom Explicit";
            prop_page.rows.push_back(std::move(hit_scoped));
        }
        localize_menu_page(prop_page, review_i18n);
        CHECK(!prop_page.rows[0].label.starts_with("prop.model."));
        CHECK(prop_page.rows[1].label == "显式模型翻译");

        MenuPage model_pinyin_page{};
        model_pinyin_page.id = "veh_cat_sports";
        {
            MenuRow banshee{};
            banshee.kind = RowKind::Action;
            banshee.label = "Bravado Banshee";
            model_pinyin_page.rows.push_back(std::move(banshee));

            MenuRow amb{};
            amb.kind = RowKind::Action;
            amb.label = "Ambulance 1";
            model_pinyin_page.rows.push_back(std::move(amb));
        }
        localize_menu_page(model_pinyin_page, review_i18n);
        CHECK(model_pinyin_page.rows[0].label == "女妖 · banshee");
        CHECK(model_pinyin_page.rows[0].search_aliases.find("nvyao ny") != std::string::npos);
        CHECK(model_pinyin_page.rows[1].label == "救护车 · 1");
        CHECK(model_pinyin_page.rows[1].search_aliases.find("jiuhuche · 1") != std::string::npos);

        std::filesystem::remove_all(tmp_dir, ec);
    }

    // Headless render with mock DX12 fallback glyph provider verifying CJK lookup + AddImage emission.
    ImGuiContext* ctx = ImGui::CreateContext();
    CHECK(ctx != nullptr);
    ImGui::SetCurrentContext(ctx);
    ImGuiIO& io = ImGui::GetIO();
    io.DisplaySize = ImVec2(1920.0f, 1080.0f);
    unsigned char* px = nullptr;
    int w = 0, h = 0;
    io.Fonts->GetTexDataAsRGBA32(&px, &w, &h);
    io.Fonts->SetTexID(static_cast<ImTextureID>(1u));

    int cjk_lookups = 0;
    FallbackGlyphProvider fb{};
    fb.ctx = &cjk_lookups;
    fb.reference_size_px = 24.0f;
    fb.texture_id = 0xCAFEu;
    fb.lookup_glyph = [](void* c, std::uint32_t cp, FallbackGlyphMetrics& out) noexcept -> bool {
        if (is_cjk_codepoint(cp)) {
            ++(*static_cast<int*>(c));
        }
        out.valid = true;
        out.advance_x = 22.0f;
        out.x0 = 0.0f;
        out.y0 = 0.0f;
        out.x1 = 20.0f;
        out.y1 = 22.0f;
        out.u0 = 0.0f;
        out.v0 = 0.0f;
        out.u1 = 0.1f;
        out.v1 = 0.1f;
        return true;
    };
    ui.set_fallback_glyph_provider(fb);
    ui.push_toast("Handling & stance reset to stock");

    ImGui::NewFrame();
    ImDrawList* dl = ImGui::GetForegroundDrawList();
    HudState hud{};
    hud.script_tick_status = ScriptTickStatus::Waiting;
    ui.render(dl, 1920.0f, 1080.0f, nullptr, nullptr, nullptr, hud, 0.016f);
    ImGui::Render();

    CHECK(cjk_lookups > 20);
    CHECK(ui.breadcrumb_text() == "主菜单");

    // Verify telemetry bar fits a very long translated zone name inside the viewport
    // without pushing coordinates/FPS off-screen.
    {
        auto hud_cfg = ui.settings();
        hud_cfg.show_telemetry_hud = true;
        ui.set_settings(hud_cfg);
        ui.set_open(false);
        ImGui::NewFrame();
        ImDrawList* tdl = ImGui::GetForegroundDrawList();
        HudState long_zone_hud{};
        long_zone_hud.zone_name =
            "罪恶都市超长自定义区域名称测试罪恶都市超长自定义区域名称测试罪恶都市超长自定义区域名称测试罪恶都市超长自定义区域名称测试";
        long_zone_hud.protagonist_name = "Jason";
        ui.render(tdl, 1280.0f, 720.0f, nullptr, nullptr, nullptr, long_zone_hud, 0.016f);
        ImGui::Render();
        float max_vtx_x = 0.0f;
        for (const ImDrawVert& v : tdl->VtxBuffer) {
            if (v.pos.x > max_vtx_x) max_vtx_x = v.pos.x;
        }
        CHECK(tdl->VtxBuffer.Size > 0);
        CHECK(max_vtx_x <= 1280.0f);
    }
    ImGui::DestroyContext(ctx);
}

// Row key bindings (issue #219): ids on real pages, capture UX, run-by-id, Trainer store.
void test_row_key_bindings_menu_ui() {
    using namespace vise_menu;

    // --- Secondary on a toggle pins it; the row's own secondary action wins ---
    for (const bool own_action : {false, true}) {
        int own_runs = 0;
        int flips = 0;
        std::vector<std::string> pins;
        MenuUi ui{};
        ui.set_page_builder([&](const std::string& id) {
            MenuPage p{};
            p.id = id;
            MenuRow t{};
            t.kind = RowKind::Toggle;
            t.label = "Super Jump";
            t.on_toggle = [&](bool) { ++flips; };
            if (own_action) {
                t.on_secondary = [&]() { ++own_runs; };
            }
            p.rows.push_back(t);
            return p;
        });
        CHECK(ui.startup_pin_hint().empty()); // no handler installed
        ui.set_startup_pin_handler([&](const StartupToggle& t) { pins.push_back(t.row_id); },
                                   [&](std::string_view id) { return !pins.empty() && pins.back() == id; });
        MenuSettings cfg = ui.settings();
        cfg.gamepad_enabled = true;
        ui.set_settings(cfg);
        CHECK(ui.startup_pin_hint() == (own_action ? "" : "F7 / X: Default ON / OFF"));
        ui.set_active_gamepad_kind(GamepadKind::DualSense);
        CHECK(ui.startup_pin_hint() == (own_action ? "" : "F7 / Square: Default ON / OFF"));
        cfg.gamepad_enabled = false;
        ui.set_settings(cfg);
        ui.nav_secondary();
        CHECK(ui.startup_pin_hint() == (own_action ? "" : "F7: Default ON / OFF"));
        CHECK(flips == 0);
        CHECK(own_runs == (own_action ? 1 : 0));
        CHECK(pins.size() == (own_action ? 0u : 1u));
        CHECK(own_action || pins[0] == "main/super_jump");
    }

    // --- Blocked rows are real toggles (a renamed label is noticed) and cannot be pinned ---
    {
        Trainer trainer{};
        for (const std::string_view id : kStartupBlockedRows) {
            MenuPage page = trainer.build_page(std::string(row_id_page(id)));
            assign_menu_row_ids(page, row_id_page(id));
            CHECK(std::any_of(page.rows.begin(), page.rows.end(),
                              [&](const MenuRow& r) { return r.id == id && r.kind == RowKind::Toggle; }));
        }
        int pins = 0;
        MenuUi ui{};
        ui.set_page_builder([&](const std::string& id) {
            MenuPage p{};
            p.id = id;
            MenuRow t{};
            t.kind = RowKind::Toggle;
            t.id = id + "/lock_game_input";
            t.label = "Lock Game Input";
            p.rows.push_back(t);
            p.rows.push_back(make_submenu("Settings", "settings"));
            return p;
        });
        ui.set_startup_pin_handler([&](const StartupToggle&) { ++pins; });
        CHECK(!ui.startup_pin_hint().empty());
        ui.nav_down();
        CHECK(ui.startup_pin_hint().empty()); // not a toggle
        ui.nav_select();
        CHECK(ui.current_menu_id() == "settings" && ui.startup_pin_hint().empty());
        ui.nav_secondary();
        CHECK(pins == 0);
    }

    // --- The ON by default dot is drawn only while the row is pinned -----------------
    {
        IMGUI_CHECKVERSION();
        ImGuiContext* ctx = ImGui::CreateContext();
        ImGuiIO& io = ImGui::GetIO();
        io.IniFilename = nullptr;
        io.DisplaySize = ImVec2(1280.0f, 720.0f);
        ImFont* font = io.Fonts->AddFontDefault();
        unsigned char* pixels = nullptr;
        int fw = 0;
        int fh = 0;
        io.Fonts->GetTexDataAsRGBA32(&pixels, &fw, &fh);
        bool pinned = false;
        MenuUi ui{};
        ui.set_page_builder([](const std::string& id) {
            MenuPage p{};
            p.id = id;
            MenuRow t{};
            t.kind = RowKind::Toggle;
            t.label = "Super Jump";
            p.rows.push_back(t);
            return p;
        });
        ui.set_startup_pin_handler([](const StartupToggle&) {}, [&](std::string_view) { return pinned; });
        ui.set_open(true);
        const auto vertices = [&] {
            ImGui::NewFrame();
            ImDrawList* dl = ImGui::GetBackgroundDrawList();
            ui.render(dl, 1280.0f, 720.0f, font, font, font, HudState{}, 0.0f);
            const int count = dl->VtxBuffer.Size;
            ImGui::EndFrame();
            return count;
        };
        const int plain = vertices();
        CHECK(plain > 0 && vertices() == plain);
        pinned = true;
        CHECK(vertices() > plain);
        pinned = false;
        CHECK(vertices() == plain);
        ImGui::DestroyContext(ctx);
    }

    // --- Settings: Save / Load / Reset stay under PERSISTENCE, the pins come last ---
    {
        Trainer trainer{};
        trainer.toggle_startup_pin({"self/super_jump", "Super Jump"});
        CHECK(trainer.is_startup_pinned("self/super_jump"));
        const MenuPage page = trainer.build_page("settings");
        std::string section;
        std::string reset_section;
        for (const auto& row : page.rows) {
            if (row.kind == RowKind::SectionHeader) { section = row.label; }
            if (row.label == "Reset Settings to Defaults") { reset_section = section; }
        }
        CHECK(reset_section == "PERSISTENCE" && section == "ON BY DEFAULT");
        CHECK(page.rows.back().label == "Remove ON by default: Super Jump");
        trainer.toggle_startup_pin({"self/super_jump", "Super Jump"});
        CHECK(!trainer.is_startup_pinned("self/super_jump"));
    }

    // --- MenuUi: ids, capture, run by id -----------------------------------
    {
        bool god = false;
        int heal_runs = 0;
        int weather = 0;
        int slider_applied = -1;
        MenuUi ui{};
        ui.set_page_builder([&](const std::string& id) {
            MenuPage p{};
            p.id = id;
            if (id != "main") {
                return p;
            }
            p.rows.push_back(make_header("PLAYER"));
            MenuRow t{};
            t.kind = RowKind::Toggle;
            t.label = "Godmode";
            t.bool_val = god;
            t.on_toggle = [&](bool v) { god = v; };
            p.rows.push_back(t);
            p.rows.push_back(make_action("Heal & Repair", [&] { ++heal_runs; }));
            p.rows.push_back(make_submenu("Vehicles", "veh"));
            MenuRow c{};
            c.kind = RowKind::Choice;
            c.label = "Weather";
            c.choices = {"Sunny", "Rain", "Storm"};
            c.choice_index = weather;
            c.on_choice = [&](int i) { weather = i; };
            p.rows.push_back(c);
            MenuRow s{};
            s.kind = RowKind::IntSlider;
            s.label = "Wanted Level";
            s.int_val = 3;
            s.int_max = 5;
            s.on_int = [&](int v) { slider_applied = v; };
            p.rows.push_back(s);
            MenuRow ti{};
            ti.kind = RowKind::TextInput;
            ti.label = "Spawn by Name";
            p.rows.push_back(ti);
            p.rows.push_back(make_action("Heal & Repair")); // Duplicate label.
            return p;
        });
        ui.set_open(true);
        CHECK(ui.selected_row() != nullptr && ui.selected_row()->id == "main/godmode");
        ui.nav_down();
        CHECK(ui.selected_row() != nullptr && ui.selected_row()->id == "main/heal_repair");
        ui.nav_end();
        CHECK(ui.selected_row() != nullptr && ui.selected_row()->id == "main/heal_repair~2");
        ui.nav_home();

        std::array<bool, 256> keys{};
        const std::function<bool(int)> down = [&](int vk) {
            return vk > 0 && vk < 256 && keys[static_cast<std::size_t>(vk)];
        };

        // Ctrl+K on Godmode starts the capture; it blocks navigation and typing.
        keys[0x11] = true;
        keys['K'] = true;
        CHECK(ui.poll_row_binding_keys(down).event == KeyCaptureEvent::None);
        CHECK(ui.is_key_capture_active());
        CHECK(ui.is_filter_active() && ui.is_text_input_active()); // Overlays route keys to it.
        CHECK(ui.footer_nav_hint().find("Esc") != std::string::npos);
        ui.nav_down();
        ui.filter_push_char('x');
        ui.filter_backspace();
        ui.nav_select(); // Enter does not end the capture.
        ui.toggle_open(); // The menu key is handled by capture's conflict check.
        CHECK(ui.is_open());
        CHECK(ui.is_key_capture_active());
        CHECK(ui.text_input_text().empty());
        CHECK(ui.poll_row_binding_keys(down).event == KeyCaptureEvent::None); // Still held.
        keys['K'] = false;
        CHECK(ui.poll_row_binding_keys(down).event == KeyCaptureEvent::None); // Armed.
        keys[0x78] = true; // Ctrl+F9
        KeyCaptureResult res = ui.poll_row_binding_keys(down);
        CHECK(res.event == KeyCaptureEvent::Bound);
        CHECK(res.row_id == "main/godmode" && res.label == "Godmode");
        CHECK(res.chord == *parse_key_chord("Ctrl+F9"));
        // The prompt stays up until F9 is released, so the overlays keep the
        // key away from menu navigation.
        CHECK(ui.is_key_capture_active() && ui.is_filter_active());
        CHECK(ui.poll_row_binding_keys(down).event == KeyCaptureEvent::None); // No re-trigger while held.
        CHECK(ui.is_key_capture_active() && ui.is_filter_active());
        keys = {};
        CHECK(ui.poll_row_binding_keys(down).event == KeyCaptureEvent::None);
        CHECK(!ui.is_key_capture_active() && !ui.is_filter_active());
        CHECK(ui.selected_row() != nullptr && ui.selected_row()->id == "main/godmode");
        CHECK(!god);

        // The bound key held after the capture never reaches the row (review:
        // Space is the overlay's select key, Right steps a slider, Backspace is
        // Back). One simulated overlay frame per poll: while the prompt is up
        // the overlay routes keys to the prompt; once it is gone, a key that is
        // still held is not a new press (both overlays reset or latch it).
        ui.nav_down(); // Heal & Repair
        CHECK(ui.selected_row() != nullptr && ui.selected_row()->id == "main/heal_repair");
        auto overlay_frame = [&](bool fresh_press) {
            if (ui.is_filter_active()) {
                if (keys[0x20]) ui.filter_push_char(' ');
                if (keys[0x08]) ui.filter_backspace();
                if (keys[0x0D]) ui.nav_select();
                return;
            }
            if (!fresh_press) return;
            if (keys[0x20] || keys[0x0D]) ui.nav_select();
            if (keys[0x08]) ui.nav_back();
        };
        keys = {};
        keys[0x11] = true;
        keys['K'] = true;
        (void)ui.poll_row_binding_keys(down);
        keys = {};
        (void)ui.poll_row_binding_keys(down); // Armed.
        keys[0x20] = true;                    // Space: allowed, with a warning.
        res = ui.poll_row_binding_keys(down);
        overlay_frame(true);
        CHECK(res.event == KeyCaptureEvent::Bound && res.row_id == "main/heal_repair" && res.chord.vk == 0x20);
        for (int frame = 0; frame < 3; ++frame) { // Space still held.
            CHECK(ui.poll_row_binding_keys(down).event == KeyCaptureEvent::None);
            overlay_frame(false);
            CHECK(ui.is_filter_active());
        }
        CHECK(heal_runs == 0);
        keys[0x20] = false;
        (void)ui.poll_row_binding_keys(down);
        overlay_frame(false);
        CHECK(!ui.is_filter_active() && heal_runs == 0);
        CHECK(ui.is_open() && ui.current_menu_id() == "main");
        // Esc ends a capture the same way: Back is not run while it is held.
        keys[0x11] = true;
        keys['K'] = true;
        (void)ui.poll_row_binding_keys(down);
        keys = {};
        (void)ui.poll_row_binding_keys(down);
        keys[0x1B] = true;
        ui.clear_filter();  // D3D11 Esc path runs first: it leaves the capture to the poll.
        ui.end_filter(true); // DX12 Esc path.
        CHECK(ui.is_key_capture_active());
        CHECK(ui.poll_row_binding_keys(down).event == KeyCaptureEvent::Cancelled);
        ui.nav_back(); // A gamepad Back while draining does nothing either.
        CHECK(ui.is_key_capture_active() && ui.is_open());
        keys = {};
        (void)ui.poll_row_binding_keys(down);
        CHECK(!ui.is_key_capture_active() && ui.is_open());
        ui.nav_home();

        // Esc / Delete / Back / closing the menu.
        auto start_capture = [&]() {
            keys = {};
            (void)ui.poll_row_binding_keys(down);
            keys[0x11] = true;
            keys['K'] = true;
            (void)ui.poll_row_binding_keys(down);
            keys = {};
            (void)ui.poll_row_binding_keys(down);
        };
        start_capture();
        CHECK(ui.is_key_capture_active());
        keys[0x1B] = true;
        CHECK(ui.poll_row_binding_keys(down).event == KeyCaptureEvent::Cancelled);
        start_capture();
        keys[0x2E] = true;
        res = ui.poll_row_binding_keys(down);
        CHECK(res.event == KeyCaptureEvent::Cleared && res.row_id == "main/godmode");
        start_capture();
        ui.nav_back(); // Backspace / B / Circle
        CHECK(!ui.is_key_capture_active());
        CHECK(ui.is_open());
        start_capture();
        ui.clear_filter(); // D3D11 Esc path: the capture handles Esc itself.
        CHECK(ui.is_key_capture_active());
        ui.end_filter(true); // DX12 Esc path
        CHECK(ui.is_key_capture_active());
        keys[0x1B] = true;
        CHECK(ui.poll_row_binding_keys(down).event == KeyCaptureEvent::Cancelled);
        start_capture();
        ui.set_open(false);
        CHECK(!ui.is_key_capture_active());
        ui.set_open(true);

        // Rows that open something cannot be bound.
        ui.nav_home();
        ui.nav_down();
        ui.nav_down(); // Vehicles (submenu)
        CHECK(ui.selected_row() != nullptr && ui.selected_row()->kind == RowKind::Submenu);
        start_capture();
        CHECK(!ui.is_key_capture_active());
        ui.nav_end();
        ui.nav_up(); // Spawn by Name (text input)
        CHECK(ui.selected_row() != nullptr && ui.selected_row()->kind == RowKind::TextInput);
        start_capture();
        CHECK(!ui.is_key_capture_active());
        // No capture while searching.
        ui.nav_home();
        ui.begin_text_input("NAME", "", {});
        start_capture();
        CHECK(!ui.is_key_capture_active() && ui.is_text_input_active());
        ui.cancel_text_input();
        // Nothing happens while the menu is closed.
        ui.set_open(false);
        start_capture();
        CHECK(!ui.is_key_capture_active());

        // Pages addressed by list position (MenuPage::bindable = false) refuse
        // a capture and never run a bound row.
        {
            int deletes = 0;
            MenuUi listed{};
            listed.set_page_builder([&](const std::string& id) {
                MenuPage p{};
                p.id = id;
                p.bindable = false; // e.g. obj_inspect_<n>, model_nearby_act_<n>
                p.rows.push_back(make_action("Delete Object", [&] { ++deletes; }));
                return p;
            });
            listed.set_open(true);
            CHECK(listed.selected_row() != nullptr && listed.selected_row()->id == "main/delete_object");
            keys = {};
            (void)listed.poll_row_binding_keys(down);
            keys[0x11] = true;
            keys['K'] = true;
            (void)listed.poll_row_binding_keys(down);
            CHECK(!listed.is_key_capture_active() && !listed.is_filter_active());
            keys = {};
            listed.set_open(false);
            CHECK(listed.find_row_by_id("main/delete_object").has_value());
            CHECK(listed.run_row_by_id("main/delete_object").status == RowRunOutcome::Status::NotBindable);
            CHECK(deletes == 0);
        }

        // run_row_by_id works with the menu closed and does what Enter does.
        RowRunOutcome out = ui.run_row_by_id("main/godmode");
        CHECK(out.status == RowRunOutcome::Status::Ran && out.kind == RowKind::Toggle && out.toggle_state && god);
        out = ui.run_row_by_id("main/godmode");
        CHECK(out.status == RowRunOutcome::Status::Ran && !out.toggle_state && !god);
        out = ui.run_row_by_id("main/heal_repair");
        CHECK(out.status == RowRunOutcome::Status::Ran && heal_runs == 1 && out.label == "Heal & Repair");
        out = ui.run_row_by_id("main/weather");
        CHECK(out.status == RowRunOutcome::Status::Ran && weather == 1 && out.choice_label == "Rain");
        (void)ui.run_row_by_id("main/weather");
        (void)ui.run_row_by_id("main/weather");
        CHECK(weather == 0); // Wraps around.
        out = ui.run_row_by_id("main/wanted_level");
        CHECK(out.status == RowRunOutcome::Status::Ran && slider_applied == 3);
        CHECK(ui.run_row_by_id("main/vehicles").status == RowRunOutcome::Status::NotBindable);
        CHECK(ui.run_row_by_id("main/spawn_by_name").status == RowRunOutcome::Status::NotBindable);
        CHECK(ui.run_row_by_id("main/removed_row").status == RowRunOutcome::Status::NotFound);
        CHECK(ui.run_row_by_id("nopage/godmode").status == RowRunOutcome::Status::NotFound);
        CHECK(ui.run_row_by_id("not an id").status == RowRunOutcome::Status::NotFound);
        CHECK(!ui.is_open());
        CHECK(heal_runs == 1);

        MenuUi bare{};
        CHECK(bare.run_row_by_id("main/godmode").status == RowRunOutcome::Status::NoBuilder);
        CHECK(!bare.find_row_by_id("main/godmode").has_value());
    }

    // --- Every reachable page: ids unique, language-independent ------------
    {
        Trainer trainer{};
        auto walk = [&trainer](std::size_t& pages, std::size_t& bindable) {
            std::vector<std::string> ids;
            std::unordered_set<std::string> visited;
            std::vector<std::string> queue{"main"};
            pages = 0u;
            bindable = 0u;
            while (!queue.empty() && pages < 4000u) {
                const std::string page_id = queue.back();
                queue.pop_back();
                if (!visited.insert(page_id).second) {
                    continue;
                }
                ++pages;
                MenuPage page = trainer.build_page(page_id);
                assign_menu_row_ids(page, page_id);
                for (const auto& row : page.rows) {
                    if (row.kind == RowKind::SectionHeader) {
                        CHECK(row.id.empty());
                        continue;
                    }
                    CHECK(is_valid_row_id(row.id));
                    CHECK(row_id_page(row.id) == page_id);
                    ids.push_back(row.id);
                    if (is_row_kind_bindable(row.kind)) {
                        ++bindable;
                    }
                    if (row.kind == RowKind::Submenu && !row.target_menu.empty()) {
                        queue.push_back(row.target_menu);
                    }
                }
            }
            return ids;
        };
        std::size_t pages_en = 0u;
        std::size_t bindable_en = 0u;
        auto& i18n = global_menu_i18n();
        const std::string prev_lang = i18n.language();
        (void)i18n.set_language("en");
        std::vector<std::string> ids_en = walk(pages_en, bindable_en);
        CHECK(pages_en >= 309u);
        CHECK(bindable_en > 200u);
        std::unordered_set<std::string> unique(ids_en.begin(), ids_en.end());
        CHECK(unique.size() == ids_en.size());
        CHECK(unique.count("settings/key_bindings") == 1u);
        CHECK(unique.count("settings_key_bindings/enable_key_bindings") == 1u);
        CHECK(unique.count("self_animations/play_custom_dict_clip") == 1u);
        CHECK(unique.count("luau_scripts/reload_all_active_scripts") == 1u);
        CHECK(unique.count("settings_diagnostics/active_controller") == 1u);

        (void)i18n.set_language("zh-CN");
        std::size_t pages_zh = 0u;
        std::size_t bindable_zh = 0u;
        std::vector<std::string> ids_zh = walk(pages_zh, bindable_zh);
        (void)i18n.set_language(prev_lang);
        CHECK(pages_zh == pages_en);
        CHECK(ids_zh == ids_en); // Same rows, same ids, whatever the language.
        std::printf("row key bindings: %zu pages, %zu rows with ids, %zu bindable\n",
                    pages_en, ids_en.size(), bindable_en);
    }

    // --- Trainer: conflicts, storage, settings page ------------------------
    {
        std::error_code ec;
        const std::filesystem::path dir = std::filesystem::temp_directory_path(ec) / "vise_menu_row_key_bindings_test";
        std::filesystem::remove_all(dir, ec);
        std::filesystem::create_directories(dir, ec);
        const std::filesystem::path cfg = dir / "vise-menu-settings.json";

        Trainer trainer{};
        trainer.set_settings_file_path(cfg);
        (void)trainer.load_settings(); // Missing file: defaults, auto-save on.
        RowKeyBindingSet set = trainer.row_key_bindings();
        CHECK(!set.enabled && set.items.empty()); // Off and empty by default.

        const MenuPage kb_empty = trainer.build_page("settings_key_bindings");
        CHECK(kb_empty.rows.size() >= 3u);
        CHECK(!kb_empty.rows.empty() && kb_empty.rows[0].kind == RowKind::Toggle && !kb_empty.rows[0].bool_val);

        // A real toggle row from the Self page.
        MenuPage self_page = trainer.build_page("self");
        assign_menu_row_ids(self_page, "self");
        std::string toggle_id;
        std::string toggle_label;
        for (const auto& r : self_page.rows) {
            if (r.kind == RowKind::Toggle) {
                toggle_id = r.id;
                toggle_label = r.label;
                break;
            }
        }
        CHECK(!toggle_id.empty());

        CHECK(trainer.bind_row_key(toggle_id, toggle_label, *parse_key_chord("Insert")).verdict == RowBindVerdict::Refuse);
        CHECK(trainer.bind_row_key(toggle_id, toggle_label, *parse_key_chord("F4")).verdict == RowBindVerdict::Ok);
        CHECK(trainer.clear_row_key_binding(toggle_id));
        MenuSettings legacy_keys = trainer.menu_settings();
        legacy_keys.toggle_vk = 0x73; // F4 with Insert as the secondary menu key.
        trainer.set_menu_settings(legacy_keys);
        const std::uint64_t rev0 = trainer.row_key_bindings_revision();
        CHECK(trainer.bind_row_key(toggle_id, toggle_label, *parse_key_chord("F4")).verdict == RowBindVerdict::Refuse);
        CHECK(trainer.bind_row_key(toggle_id, toggle_label, *parse_key_chord("Insert")).verdict == RowBindVerdict::Refuse);
        QuickHotkeyBindings hk = trainer.quick_hotkeys();
        hk.heal_vk = 0x78; // F9
        trainer.set_quick_hotkeys(hk);
        CHECK(trainer.bind_row_key(toggle_id, toggle_label, *parse_key_chord("Shift+F9")).verdict == RowBindVerdict::Refuse);
        CHECK(trainer.row_key_bindings().items.empty());
        CHECK(trainer.row_key_bindings_revision() == rev0); // Refusals change nothing.

        CHECK(trainer.bind_row_key(toggle_id, toggle_label, *parse_key_chord("Ctrl+F10")).verdict == RowBindVerdict::Ok);
        CHECK(trainer.row_key_bindings_revision() != rev0);
        CHECK(trainer.bind_row_key("self/another_row", "Another", *parse_key_chord("Ctrl+F10")).verdict ==
              RowBindVerdict::Refuse); // Duplicate key.
        CHECK(trainer.bind_row_key(toggle_id, toggle_label, *parse_key_chord("Ctrl+F11")).verdict == RowBindVerdict::Ok);
        set = trainer.row_key_bindings();
        CHECK(set.items.size() == 1u && set.items[0].chord == *parse_key_chord("Ctrl+F11")); // One key per row.
        CHECK(trainer.bind_row_key("gone/row_from_old_version", "Old Row", *parse_key_chord("Alt+F12")).verdict ==
              RowBindVerdict::Ok);
        trainer.cycle_row_key_binding_condition(toggle_id);
        trainer.set_row_key_bindings_enabled(true);

        // The Key Bindings page lists both; the missing row is marked, not dropped.
        const MenuPage kb = trainer.build_page("settings_key_bindings");
        CHECK(kb.rows[0].bool_val);
        const MenuRow* live_row = nullptr;
        const MenuRow* gone_row = nullptr;
        for (const auto& r : kb.rows) {
            if (r.label == toggle_label) live_row = &r;
            if (r.label == "Old Row") gone_row = &r;
        }
        CHECK(live_row != nullptr && live_row->right_text.find("Ctrl+F11") != std::string::npos &&
              live_row->right_text.find("Foot") != std::string::npos &&
              live_row->right_text.find("N/A") == std::string::npos && static_cast<bool>(live_row->on_secondary));
        CHECK(gone_row != nullptr && gone_row->right_text.find("N/A") != std::string::npos &&
              gone_row->description.find("Unavailable") != std::string::npos);

        // Saved in vise-menu-settings.json and read back by a fresh Trainer.
        CHECK(std::filesystem::exists(cfg));
        Trainer reloaded{};
        reloaded.set_settings_file_path(cfg);
        (void)reloaded.load_settings();
        const RowKeyBindingSet back = reloaded.row_key_bindings();
        CHECK(back.enabled && back.items.size() == 2u);
        CHECK(back.items.size() == 2u && back.items[0].row_id == toggle_id &&
              back.items[0].condition == BindCondition::OnFoot && back.items[1].row_id == "gone/row_from_old_version");

        // Remove one, reset keeps the list but switches it off, remove-all needs two presses.
        CHECK(reloaded.clear_row_key_binding("gone/row_from_old_version"));
        CHECK(!reloaded.clear_row_key_binding("gone/row_from_old_version"));
        reloaded.reset_settings_to_defaults();
        CHECK(!reloaded.row_key_bindings().enabled && reloaded.row_key_bindings().items.size() == 1u);
        MenuPage kb2 = reloaded.build_page("settings_key_bindings");
        {
            MenuI18n zh_kb;
            zh_kb.set_language("zh-CN");
            MenuPage kb2_zh = kb2;
            localize_menu_page(kb2_zh, zh_kb);
            bool saw_remove_all_zh = false;
            for (const auto& r : kb2_zh.rows) {
                if (r.label == "清除全部按键绑定") {
                    saw_remove_all_zh = true;
                    CHECK(std::any_of(r.description.begin(), r.description.end(),
                                      [](unsigned char c) { return c >= 0xE0u; }));
                }
            }
            CHECK(saw_remove_all_zh);
        }
        const MenuRow* remove_all = nullptr;
        for (const auto& r : kb2.rows) {
            if (r.label == "Remove All Key Bindings") remove_all = &r;
        }
        CHECK(remove_all != nullptr);
        if (remove_all != nullptr && remove_all->on_activate) {
            remove_all->on_activate();
            CHECK(reloaded.row_key_bindings().items.size() == 1u);
            remove_all->on_activate();
            CHECK(reloaded.row_key_bindings().items.empty());
        }

        // The Settings page links to the Key Bindings page.
        const MenuPage settings = trainer.build_page("settings");
        bool linked = false;
        for (const auto& r : settings.rows) {
            linked = linked || (r.kind == RowKind::Submenu && r.target_menu == "settings_key_bindings");
        }
        CHECK(linked);
        std::filesystem::remove_all(dir, ec);
    }
}

void test_playstation_hints_and_controller_diagnostics() {
    using namespace vise_menu;

    auto find_row = [](const MenuPage& page, const char* label) -> const MenuRow* {
        for (const auto& r : page.rows) {
            if (r.label == label) {
                return &r;
            }
        }
        return nullptr;
    };

    // Reset locale to English so hint assertions are deterministic.
    (void)global_menu_i18n().set_language("en");

    // 1. Dynamic PlayStation vs Xbox footer hint switching in MenuUi.
    MenuUi ui{};
    MenuSettings cfg = ui.settings();
    cfg.gamepad_enabled = true;
    cfg.gamepad_combo = static_cast<int>(GamepadCombo::RbDpadLeft);
    ui.set_settings(cfg);

    // Default (None / Xbox) shows Xbox button hints.
    CHECK(ui.footer_back_hint() == "BACK (B)");
    const std::string xbox_hint = ui.footer_nav_hint(false);
    CHECK(xbox_hint.find("Enter/A: Select") != std::string::npos);
    CHECK(xbox_hint.find("Back/B") != std::string::npos);
    CHECK(xbox_hint.find("RB+Left") != std::string::npos);
    CHECK(xbox_hint.find("Cross") == std::string::npos);

    // Switch to DualSense -> PlayStation button hints (Cross, Circle, L1/R1, R1+Left).
    ui.set_active_gamepad(GamepadKind::DualSense, GamepadBackend::Sdl3, "DualSense Wireless Controller");
    CHECK(ui.active_gamepad_kind() == GamepadKind::DualSense);
    CHECK(ui.active_gamepad_backend() == GamepadBackend::Sdl3);
    CHECK(ui.active_gamepad_name() == "DualSense Wireless Controller");
    CHECK(ui.footer_back_hint() == "BACK (Circle)");
    const std::string ps5_hint = ui.footer_nav_hint(false);
    CHECK(ps5_hint.find("Cross: Select") != std::string::npos);
    CHECK(ps5_hint.find("Circle: Back") != std::string::npos);
    CHECK(ps5_hint.find("L1/R1: Step") != std::string::npos);
    CHECK(ps5_hint.find("R1+Left") != std::string::npos);
    const std::string ps5_fast_hint = ui.footer_nav_hint(true);
    CHECK(ps5_fast_hint.find("L1/R1: Page") != std::string::npos);
    CHECK(ps5_fast_hint.find("Cross: Select") != std::string::npos);
    CHECK(ps5_fast_hint.find("Circle: Back") != std::string::npos);

    // DualShock with L1 + D-Pad Right combo -> L1+Right short hint.
    cfg.gamepad_combo = static_cast<int>(GamepadCombo::LbDpadRight);
    ui.set_settings(cfg);
    ui.set_active_gamepad(GamepadKind::DualShock, GamepadBackend::Sdl3, "DualShock 4");
    CHECK(ui.footer_back_hint() == "BACK (Circle)");
    CHECK(ui.footer_nav_hint(false).find("L1+Right") != std::string::npos);

    // Switch seamlessly back to Xbox -> restores Xbox hints.
    ui.set_active_gamepad(GamepadKind::Xbox, GamepadBackend::XInput, "Xbox Controller");
    CHECK(ui.footer_back_hint() == "BACK (B)");
    const std::string xbox_back = ui.footer_nav_hint(false);
    CHECK(xbox_back.find("Enter/A: Select") != std::string::npos);
    CHECK(xbox_back.find("LB+Right") != std::string::npos);
    CHECK(xbox_back.find("Circle") == std::string::npos);

    // Headless render with DualSense hints succeeds cleanly.
    {
        IMGUI_CHECKVERSION();
        ImGuiContext* ctx = ImGui::CreateContext();
        ImGui::SetCurrentContext(ctx);
        ImGuiIO& io = ImGui::GetIO();
        io.IniFilename = nullptr;
        io.DisplaySize = ImVec2(1280.0f, 720.0f);
        io.DeltaTime = 1.0f / 60.0f;
        ImFont* font = io.Fonts->AddFontDefault();
        unsigned char* px = nullptr;
        int w = 0, h = 0;
        io.Fonts->GetTexDataAsRGBA32(&px, &w, &h);

        ui.set_active_gamepad(GamepadKind::DualSense, GamepadBackend::Sdl3, "DualSense Wireless Controller");
        ui.set_open(true);
        ui.set_page_builder([](const std::string& id) {
            MenuPage p{};
            p.id = id;
            p.subtitle = "PS5 TEST";
            p.rows.push_back(make_action("Item 1"));
            return p;
        });

        ImGui::NewFrame();
        ImDrawList* dl = ImGui::GetBackgroundDrawList();
        const int before = dl->VtxBuffer.Size;
        HudState hud{};
        ui.render(dl, 1280.0f, 720.0f, font, font, font, hud, 1.0f / 60.0f);
        CHECK(dl->VtxBuffer.Size > before);
        ImGui::EndFrame();
        ImGui::DestroyContext(ctx);
    }

    // 2. Settings > Diagnostics and Settings > Gamepad Open Combo reflect active controller.
    Trainer trainer{};
    {
        const MenuPage diag_none = trainer.build_page("settings_diagnostics");
        const MenuRow* ctrl = find_row(diag_none, "Active Controller");
        CHECK(ctrl != nullptr && ctrl->right_text == "None");
    }
    trainer.set_active_gamepad_info(GamepadKind::DualSense, GamepadBackend::Sdl3, "DualSense Wireless Controller");
    {
        const MenuPage diag_ps5 = trainer.build_page("settings_diagnostics");
        const MenuRow* ctrl = find_row(diag_ps5, "Active Controller");
        CHECK(ctrl != nullptr && ctrl->right_text == "DualSense (SDL3)");
        CHECK(ctrl->description.find("DualSense Wireless Controller") != std::string::npos);

        const MenuPage live_diag = trainer.build_page("misc_diagnostics");
        const MenuRow* live_ctrl = find_row(live_diag, "Active Controller");
        CHECK(live_ctrl != nullptr && live_ctrl->right_text == "DualSense (SDL3)");

        const MenuPage settings = trainer.build_page("settings");
        const MenuRow* combo = find_row(settings, "Gamepad Open Combo");
        CHECK(combo != nullptr && combo->choices.size() == static_cast<std::size_t>(GamepadCombo::Count));
        CHECK(combo->choices[static_cast<std::size_t>(GamepadCombo::LbDpadRight)] == "L1 + D-Pad Right");
    }
    trainer.set_active_gamepad_info(GamepadKind::Xbox, GamepadBackend::XInput, "Xbox Controller");
    {
        const MenuPage diag_xbox = trainer.build_page("settings_diagnostics");
        const MenuRow* ctrl = find_row(diag_xbox, "Active Controller");
        CHECK(ctrl != nullptr && ctrl->right_text == "Xbox (XInput)");

        const MenuPage settings = trainer.build_page("settings");
        const MenuRow* combo = find_row(settings, "Gamepad Open Combo");
        CHECK(combo != nullptr && combo->choices.size() == static_cast<std::size_t>(GamepadCombo::Count));
        CHECK(combo->choices[static_cast<std::size_t>(GamepadCombo::LbDpadRight)] == "LB + D-Pad Right");
    }
}

void test_save_protection_warning() {
    using namespace vise_menu;
    SaveProtection protection;
    protection.observe(false, 4);
    protection.observe(true, 4);
    CHECK(protection.warning() == SaveWarning::disguised);
    protection.observe(true, 5);
    CHECK(protection.warning() == SaveWarning::save_submitted);
    protection.observe(false, 5);
    CHECK(protection.warning() == SaveWarning::none);
    protection.observe(true, std::nullopt);
    CHECK(protection.warning() == SaveWarning::disguised);
}

void test_save_warning_settings_row() {
    using namespace vise_menu;

    Trainer trainer{};
    CHECK(trainer.menu_settings().save_warning_mode == SaveWarningMode::Temporary);

    auto find_row = [](const MenuPage& page, std::string_view label) -> const MenuRow* {
        for (const auto& row : page.rows) {
            if (row.label == label) {
                return &row;
            }
        }
        return nullptr;
    };

    const MenuPage settings = trainer.build_page("settings");
    const MenuRow* warning = find_row(settings, "Save Warning");
    CHECK(warning != nullptr);
    CHECK(warning->kind == RowKind::Choice);
    CHECK(warning->choices.size() == 3u);
    CHECK(warning->choices[0] == "Temporary");
    CHECK(warning->choices[1] == "Always");
    CHECK(warning->choices[2] == "Off");
    CHECK(warning->choice_index == save_warning_mode_index(SaveWarningMode::Temporary));
    CHECK(static_cast<bool>(warning->on_choice));

    const MenuPage self_before = trainer.build_page("wardrobe_models");
    const MenuRow* protection_before = find_row(self_before, "Save Protection");
    CHECK(protection_before != nullptr);
    if (protection_before != nullptr) {
        CHECK(protection_before->kind == RowKind::Toggle);
        CHECK(protection_before->bool_val);
    }

    warning->on_choice(save_warning_mode_index(SaveWarningMode::Off));
    CHECK(trainer.menu_settings().save_warning_mode == SaveWarningMode::Off);

    const MenuPage self_after = trainer.build_page("wardrobe_models");
    const MenuRow* protection_after = find_row(self_after, "Save Protection");
    CHECK(protection_after != nullptr);
    if (protection_after != nullptr) {
        CHECK(protection_after->bool_val);
    }

    warning->on_choice(save_warning_mode_index(SaveWarningMode::Always));
    CHECK(trainer.menu_settings().save_warning_mode == SaveWarningMode::Always);
    const MenuPage settings_again = trainer.build_page("settings");
    const MenuRow* warning_again = find_row(settings_again, "Save Warning");
    CHECK(warning_again != nullptr);
    CHECK(warning_again->choice_index == save_warning_mode_index(SaveWarningMode::Always));
}

void test_core_stats_attribute_routes() {
    using namespace vise_menu;
    namespace hash = natives::hash;
    struct Write {
        uint64_t native;
        uint64_t ped;
        int32_t index;
        int32_t rank;
    };
    struct Mock {
        vise::NativeHandle active{10, 20};
        std::array<std::array<int32_t, 32>, 2> ranks{};
        std::vector<Write> writes;

        static vise_status_t invoke(void* ctx, uint64_t native, vise_native_ctx_v1* nc) {
            auto& m = *static_cast<Mock*>(ctx);
            nc->return_count = 0;
            auto ret = [&](uint64_t value) {
                nc->returns[0] = value;
                nc->return_count = 1;
            };
            if (native == hash::GET_PLAYER_PED || native == hash::PLAYER_PED_ID) {
                ret(m.active.lo);
                nc->returns[1] = m.active.hi;
                nc->return_count = 2;
            } else if (native == hash::DOES_ENTITY_EXIST) {
                ret(nc->args[0] == 10 || nc->args[0] == 11);
            } else if (native == hash::GET_PLAYER_CHARACTER_HASH) {
                ret(training::kCharacterHashes[m.active.lo == 10 ? 0 : 1]);
            } else if (native == hash::GET_PLAYER_ID_FROM_PLAYER_CHARACTER_HASH) {
                ret(nc->args[0] == training::kCharacterHashes[0] ? 0 : 1);
            } else if (native == hash::GET_PED_MAX_HEALTH || native == hash::GET_ENTITY_HEALTH) {
                ret(200);
            } else if (native == hash::GET_ATTRIBUTE_RANK || native == hash::SET_ATTRIBUTE_BASE_RANK ||
                       native == hash::SET_ATTRIBUTE_BASE_RANK_TO_DEFAULT) {
                const auto index = static_cast<int32_t>(nc->args[2]);
                CHECK(attributes::find_attribute(index) != nullptr);
                if (!attributes::find_attribute(index)) return VISE_ERR_INVALID_ARG;
                auto& rank = m.ranks[nc->args[0] == 10 ? 0 : 1][index];
                if (native == hash::GET_ATTRIBUTE_RANK) {
                    ret(rank);
                } else {
                    rank = native == hash::SET_ATTRIBUTE_BASE_RANK ? static_cast<int32_t>(nc->args[3]) : 80;
                    m.writes.push_back({native, nc->args[0], index, rank});
                }
            } else if (native == hash::GET_CHARACTER_STAT_VALUE) {
                // Force the fitness edit to exercise both character and live ped writes.
                ret(80);
            } else if (native == hash::SET_CHARACTER_STAT_VALUE) {
                const auto index = static_cast<int32_t>(nc->args[1]);
                CHECK(attributes::find_attribute(index) != nullptr);
                m.writes.push_back({native, nc->args[0], index, static_cast<int32_t>(nc->args[2])});
            }
            return VISE_OK;
        }
    } mock;
    for (auto& ranks : mock.ranks) ranks.fill(80);
    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = [](void*, vise_log_level_t, vise_str_view_t) {};
    host.query_capability = [](void*, vise_str_view_t, int32_t* out) -> vise_status_t {
        *out = 1;
        return VISE_OK;
    };
    host.invoke_native = &Mock::invoke;
    Trainer trainer;
    trainer.attach_host(&host);
    auto find_row = [](const MenuPage& page, std::string_view label) -> const MenuRow* {
        for (const auto& row : page.rows) if (row.label == label) return &row;
        return nullptr;
    };
    auto activate = [&](const MenuPage& page, std::string_view label) {
        const auto* row = find_row(page, label);
        CHECK(row && row->on_activate);
        if (row && row->on_activate) row->on_activate();
        trainer.on_script_tick(0.016);
    };
    auto set_rank = [&](const MenuPage& page, std::string_view label, int rank) {
        const auto* row = find_row(page, label);
        CHECK(row && row->on_int);
        if (row && row->on_int) row->on_int(rank);
        trainer.on_script_tick(0.016);
    };

    const auto core = trainer.build_page("self_core_stats");
    const auto fitness = trainer.build_page("self_training_jason");
    CHECK(!find_row(core, "Focus / Special Rank"));
    CHECK(!find_row(core, "Melee / Grit Rank"));
    const auto* focus = find_row(core, "Refill Focus / Special Ability");
    CHECK(focus && focus->description.find("duration and depletion controls are unverified") != std::string::npos);
    activate(core, "Restore Default Core Stats");
    CHECK(mock.writes.empty());
    activate(core, "Max Out Protagonist Cores (HP 500 + Boosts)");
    CHECK(mock.writes.empty());

    constexpr std::array<int32_t, 4> indices{30, 31, 29, 14};
    for (std::size_t i = 0; i < indices.size(); ++i) {
        const auto& attr = stats::kCoreAttributes[i];
        const auto* cr = find_row(core, attr.name);
        const auto* fr = find_row(fitness, attr.name);
        CHECK(cr && fr);
        if (cr && fr) {
            CHECK(cr->int_min == fr->int_min && cr->int_max == fr->int_max);
        }
        set_rank(core, attr.name, 9999);
        CHECK(mock.ranks[0][indices[i]] == (i < 2 ? 1000 : 100));
    }
    CHECK(mock.writes.size() == 4);
    mock.writes.clear();
    // Switch protagonists: restoration must target the ped whose ranks were edited.
    mock.active = {11, 21};
    activate(core, "Restore Default Core Stats");
    CHECK(mock.writes.size() == 4);
    for (const auto& write : mock.writes) {
        CHECK(write.native == hash::SET_ATTRIBUTE_BASE_RANK_TO_DEFAULT);
        CHECK(write.ped == 10);
        CHECK(attributes::find_attribute(write.index) != nullptr);
    }
    mock.writes.clear();
    activate(core, "Restore Default Core Stats");
    CHECK(mock.writes.empty());

    mock.active = {10, 20};
    set_rank(core, "Max Health Rank (Attr 30)", 300);
    mock.writes.clear();
    for (const auto& attr : stats::kCoreAttributes) set_rank(fitness, attr.name, 90);
    CHECK(mock.writes.size() == 8);
    for (const auto& write : mock.writes) {
        CHECK(attributes::find_attribute(write.index) != nullptr);
        CHECK(write.native == hash::SET_ATTRIBUTE_BASE_RANK || write.native == hash::SET_CHARACTER_STAT_VALUE);
    }
    mock.writes.clear();
    activate(core, "Restore Default Core Stats");
    CHECK(mock.writes.empty());
    set_rank(core, "Max Stamina Rank (Attr 31)", 200);
    mock.writes.clear();
    trainer.shutdown_restore();
    CHECK(mock.writes.size() == 1);
    if (!mock.writes.empty()) {
        CHECK(mock.writes.front().native == hash::SET_ATTRIBUTE_BASE_RANK_TO_DEFAULT);
        CHECK(mock.writes.front().index == 31 && mock.writes.front().ped == 10);
    }
}

void test_training_and_sandbox_pages() {
    vise_menu::Trainer trainer;
    const auto self_page = trainer.build_page("self");
    bool has_training_link = false;
    for (const auto& row : self_page.rows) {
        if (row.target_menu == "self_training") {
            has_training_link = true;
        }
    }
    CHECK(has_training_link);

    const auto train_hub = trainer.build_page("self_training");
    CHECK(train_hub.id == "self_training");
    bool has_jason = false;
    bool has_lucia = false;
    for (const auto& row : train_hub.rows) {
        if (row.target_menu == "self_training_jason") has_jason = true;
        if (row.target_menu == "self_training_lucia") has_lucia = true;
    }
    CHECK(has_jason && has_lucia);

    const auto jason_page = trainer.build_page("self_training_jason");
    const auto lucia_page = trainer.build_page("self_training_lucia");
    CHECK(jason_page.id == "self_training_jason" && !jason_page.rows.empty());
    CHECK(lucia_page.id == "self_training_lucia" && !lucia_page.rows.empty());

    const auto world_page = trainer.build_page("world");
    bool has_sandbox_link = false;
    for (const auto& row : world_page.rows) {
        if (row.target_menu == "world_sandbox") {
            has_sandbox_link = true;
        }
    }
    CHECK(has_sandbox_link);

    for (const char* pid : {
             "world_sandbox",
             "world_sandbox_wave",
             "world_sandbox_tornado",
             "world_sandbox_blackhole",
             "world_sandbox_gravity",
             "world_sandbox_combat",
             "world_sandbox_chaos",
         }) {
        const auto sp = trainer.build_page(pid);
        CHECK(sp.id == pid && sp.rows.size() >= 6u);
    }

    // Offline tick + shutdown must remain clean with zero native host attached.
    trainer.on_script_tick(0.016);
    trainer.shutdown_restore();
}

void test_menu_audit_fixes() {
    using namespace vise_menu;

    struct AuditCall {
        uint64_t hash = 0u;
        uint32_t argc = 0u;
        std::array<uint64_t, 12> args{};
    };
    struct AuditMock {
        vise::NativeHandle jason{0x1010ULL, 0x2010ULL};
        vise::NativeHandle lucia{0x1020ULL, 0x2020ULL};
        vise::NativeHandle veh{0x5050ULL, 0x6060ULL};
        vise::NativeHandle active_ped{0x1010ULL, 0x2010ULL};
        bool in_vehicle = false;
        vise::Vec3 jason_pos{100.0f, 200.0f, 15.0f};
        vise::Vec3 lucia_pos{900.0f, 900.0f, 12.0f};
        float ground_z = -12.0f; // sea bed
        float water_z = 0.0f;    // sea surface
        bool has_water = true;
        std::vector<AuditCall> calls;

        static void log_fn(void*, vise_log_level_t, vise_str_view_t) {}
        static vise_status_t query_cap_fn(void*, vise_str_view_t, int32_t* out) {
            if (out) *out = 1;
            return VISE_OK;
        }
        static bool same_h(const vise_native_ctx_v1* nc, vise::NativeHandle h) noexcept {
            return nc->arg_count >= 2u && nc->args[0] == h.lo && nc->args[1] == h.hi;
        }
        static void ret_vec3(vise_native_ctx_v1* nc, vise::Vec3 v) noexcept {
            uint32_t bx = 0u, by = 0u, bz = 0u;
            std::memcpy(&bx, &v.x, 4u);
            std::memcpy(&by, &v.y, 4u);
            std::memcpy(&bz, &v.z, 4u);
            nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
            nc->returns[1] = static_cast<uint64_t>(bz);
            nc->return_count = 2u;
        }
        static vise_status_t invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
            auto* st = static_cast<AuditMock*>(ctx);
            AuditCall rec{};
            rec.hash = hash;
            rec.argc = nc->arg_count;
            for (uint32_t i = 0u; i < nc->arg_count && i < rec.args.size(); ++i) {
                rec.args[i] = nc->args[i];
            }
            st->calls.push_back(rec);
            nc->return_count = 0u;

            if (hash == natives::hash::PLAYER_PED_ID || hash == natives::hash::GET_PLAYER_PED) {
                nc->returns[0] = st->active_ped.lo;
                nc->returns[1] = st->active_ped.hi;
                nc->return_count = 2u;
            } else if (hash == natives::hash::PLAYER_ID) {
                nc->returns[0] = 0u;
                nc->return_count = 1u;
            } else if (hash == natives::hash::DOES_ENTITY_EXIST) {
                const bool ok = same_h(nc, st->jason) || same_h(nc, st->lucia) ||
                                (st->in_vehicle && same_h(nc, st->veh));
                nc->returns[0] = ok ? 1u : 0u;
                nc->return_count = 1u;
            } else if (hash == natives::hash::GET_VEHICLE_PED_IS_USING) {
                const auto h = st->in_vehicle ? st->veh : vise::NativeHandle{};
                nc->returns[0] = h.lo;
                nc->returns[1] = h.hi;
                nc->return_count = 2u;
            } else if (hash == natives::hash::GET_ENTITY_COORDS) {
                if (same_h(nc, st->lucia)) {
                    ret_vec3(nc, st->lucia_pos);
                } else {
                    ret_vec3(nc, st->jason_pos);
                }
            } else if (hash == natives::hash::GET_ENTITY_HEADING) {
                float hdg = 0.5f;
                uint32_t b = 0u;
                std::memcpy(&b, &hdg, 4u);
                nc->returns[0] = b;
                nc->return_count = 1u;
            } else if (hash == natives::hash::GET_ENTITY_HEALTH) {
                nc->returns[0] = 200u;
                nc->return_count = 1u;
            } else if (hash == natives::hash::GET_PED_MAX_HEALTH) {
                nc->returns[0] = 200u;
                nc->return_count = 1u;
            } else if (hash == natives::hash::GET_PLAYER_CHARACTER_HASH) {
                nc->returns[0] = (st->active_ped.lo == st->lucia.lo)
                    ? scarlett::kPersCharLucia : scarlett::kPersCharJason;
                nc->return_count = 1u;
            } else if (hash == natives::hash::QUERY_PERSCHAR_INDEX_FROM_HASH) {
                const uint32_t h = static_cast<uint32_t>(nc->args[0]);
                nc->returns[0] = (h == scarlett::kPersCharLucia) ? 0xAA02ULL : 0xAA01ULL;
                nc->returns[1] = 0xBB00ULL;
                nc->return_count = 2u;
            } else if (hash == natives::hash::PERSCHAR_IS_PERSISTENT_CHAR_VALID ||
                       hash == natives::hash::IS_PERSISTENT_CHARACTER_ENTITY_READY ||
                       hash == natives::hash::IS_PROTAGONIST_PED_READY_FOR_SWITCH ||
                       hash == natives::hash::HAS_COLLISION_LOADED_AT_POS ||
                       hash == natives::hash::IS_LOAD_SCENE_LOADED ||
                       hash == natives::hash::LOAD_SCENE_START_SPHERE ||
                       hash == natives::hash::IS_WAYPOINT_ACTIVE) {
                nc->returns[0] = 1u;
                nc->return_count = 1u;
            } else if (hash == natives::hash::GET_PERSCHAR_PED_INDEX) {
                const auto p = (nc->args[0] == 0xAA02ULL) ? st->lucia : st->jason;
                nc->returns[0] = p.lo;
                nc->returns[1] = p.hi;
                nc->return_count = 2u;
            } else if (hash == natives::hash::GET_WAYPOINT_COORDS) {
                ret_vec3(nc, {450.0f, -320.0f, 0.0f});
            } else if (hash == natives::hash::GET_GROUND_Z_AND_NORMAL) {
                if (nc->arg_count >= 3u && nc->args[2] != 0u) {
                    *reinterpret_cast<float*>(static_cast<uintptr_t>(nc->args[2])) = st->ground_z;
                }
                nc->returns[0] = 1u;
                nc->return_count = 1u;
            } else if (hash == natives::hash::GET_WATER_HEIGHT_NO_WAVES) {
                if (st->has_water && nc->arg_count >= 3u && nc->args[2] != 0u) {
                    *reinterpret_cast<float*>(static_cast<uintptr_t>(nc->args[2])) = st->water_z;
                    nc->returns[0] = 1u;
                } else {
                    nc->returns[0] = 0u;
                }
                nc->return_count = 1u;
            } else if (hash == natives::hash::PATH_GET_APPROX_HEIGHT_FOR_POINT) {
                float approx = 12.0f;
                uint32_t b = 0u;
                std::memcpy(&b, &approx, 4u);
                nc->returns[0] = b;
                nc->return_count = 1u;
            } else if (hash == natives::hash::GET_GAMEPLAY_CAM_ROT) {
                ret_vec3(nc, {0.0f, 0.0f, 0.25f});
            } else if (hash == natives::hash::CHANGE_PLAYER_TO_PED) {
                nc->returns[0] = 1u;
                nc->return_count = 1u;
            } else if (hash == natives::hash::GET_ENTITY_VELOCITY) {
                ret_vec3(nc, {1.0f, 0.0f, 0.0f});
            }
            return VISE_OK;
        }
    };

    AuditMock mock{};
    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = &AuditMock::log_fn;
    host.query_capability = &AuditMock::query_cap_fn;
    host.invoke_native = &AuditMock::invoke_fn;

    Trainer trainer;
    trainer.attach_host(&host);
    trainer.set_menu_input_state(false, false);

    auto find_row = [](const MenuPage& page, std::string_view label) -> const MenuRow* {
        for (const auto& row : page.rows) {
            if (row.label == label) return &row;
        }
        return nullptr;
    };

    // 1. Fast Run must pass 3 cells to GET_ENTITY_VELOCITY with boneIdx = -1 (root).
    {
        const MenuPage self_pg = trainer.build_page("self");
        const MenuRow* fr = find_row(self_pg, "Fast Run Speed");
        CHECK(fr != nullptr && fr->on_float);
        if (fr && fr->on_float) {
            fr->on_float(2.0f);
            mock.calls.clear();
            trainer.on_script_tick(0.016);
            bool saw_vel = false;
            for (const auto& c : mock.calls) {
                if (c.hash == natives::hash::GET_ENTITY_VELOCITY) {
                    saw_vel = true;
                    CHECK(c.argc == 3u);
                    CHECK(static_cast<int32_t>(c.args[2] & 0xFFFFFFFFu) == -1);
                }
            }
            CHECK(saw_vel);
            fr->on_float(1.0f);
            trainer.on_script_tick(0.016);
        }
    }

    // 2. Path A pre-swap bring must call SET_ENTITY_COORDS_NO_OFFSET with 8 cells (packed Vec3 + f32).
    {
        mock.calls.clear();
        trainer.restore_protagonist(true); // switch Jason -> Lucia while Lucia is 900m away
        trainer.on_script_tick(0.016);
        bool saw_bring = false;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_ENTITY_COORDS_NO_OFFSET &&
                c.args[0] == mock.lucia.lo && c.args[1] == mock.lucia.hi) {
                saw_bring = true;
                CHECK(c.argc == 8u);
                float x = 0.0f, y = 0.0f, z = 0.0f;
                const uint32_t ux = static_cast<uint32_t>(c.args[2] & 0xFFFFFFFFu);
                const uint32_t uy = static_cast<uint32_t>(c.args[2] >> 32u);
                const uint32_t uz = static_cast<uint32_t>(c.args[3] & 0xFFFFFFFFu);
                std::memcpy(&x, &ux, 4u);
                std::memcpy(&y, &uy, 4u);
                std::memcpy(&z, &uz, 4u);
                CHECK(std::fabs(x - 100.0f) < 0.01f);
                CHECK(std::fabs(y - 200.0f) < 0.01f);
                CHECK(std::fabs(z - 15.05f) < 0.01f);
            }
        }
        CHECK(saw_bring);
    }

    // 3. Vehicle repair must fix all 8 tyres (0..7) and Headlights Off must clear fullbeam.
    {
        mock.in_vehicle = true;
        mock.calls.clear();
        const MenuPage veh_pg = trainer.build_page("vehicle");
        const MenuRow* repair_row = find_row(veh_pg, "Repair & Wash Now");
        CHECK(repair_row != nullptr && repair_row->on_activate);
        if (repair_row && repair_row->on_activate) {
            repair_row->on_activate();
            trainer.on_script_tick(0.016);
        }
        int fixed_tyres = 0;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_VEHICLE_TYRE_FIXED) {
                ++fixed_tyres;
            }
        }
        CHECK(fixed_tyres == 8);

        const MenuRow* hl_row = find_row(veh_pg, "Headlights");
        CHECK(hl_row != nullptr && hl_row->on_choice);
        mock.calls.clear();
        if (hl_row && hl_row->on_choice) {
            hl_row->on_choice(1); // On
            trainer.on_script_tick(0.016);
            hl_row->on_choice(0); // Off (must clear fullbeam!)
            trainer.on_script_tick(0.016);
        }
        bool saw_fullbeam_off = false;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_VEHICLE_FULLBEAM && c.argc == 3u && c.args[2] == 0u) {
                saw_fullbeam_off = true;
            }
        }
        CHECK(saw_fullbeam_off);
        mock.in_vehicle = false;
    }

    // 4. Noclip must disable movement controls while flying (even with menu closed).
    {
        const MenuPage self_pg = trainer.build_page("self");
        const MenuRow* nc = find_row(self_pg, "Noclip");
        CHECK(nc != nullptr && nc->on_toggle);
        nc->on_toggle(true);
        mock.calls.clear();
        trainer.on_script_tick(0.016);
        bool disabled_move = false;
        const uint32_t move_lr = natives::joaat32("INPUT_MOVE_LR");
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::DISABLE_CONTROL_ACTION &&
                c.argc == 3u && static_cast<uint32_t>(c.args[1]) == move_lr) {
                disabled_move = true;
            }
        }
        CHECK(disabled_move);
        nc->on_toggle(false);
        trainer.on_script_tick(0.016);
    }

    // 5. Ground-sweep waypoint teleport over water must land on the water surface (not seabed) and zero velocity.
    {
        mock.calls.clear();
        const MenuPage tp_pg = trainer.build_page("teleport");
        const MenuRow* wp = find_row(tp_pg, "Teleport to Waypoint");
        CHECK(wp != nullptr && wp->on_activate);
        wp->on_activate();
        for (int i = 0; i < 8; ++i) {
            trainer.on_script_tick(0.1);
        }
        bool checked_water = false;
        bool landed_above_water = false;
        bool zeroed_vel = false;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::GET_WATER_HEIGHT_NO_WAVES) {
                checked_water = true;
            }
            if (c.hash == natives::hash::SET_ENTITY_COORDS_HEADING_NO_OFF && c.argc == 8u) {
                float z = 0.0f;
                const uint32_t uz = static_cast<uint32_t>(c.args[3] & 0xFFFFFFFFu);
                std::memcpy(&z, &uz, 4u);
                if (z >= 0.0f && z <= 2.0f) {
                    landed_above_water = true;
                }
            }
            if (c.hash == natives::hash::SET_ENTITY_VELOCITY && c.argc == 4u &&
                c.args[2] == 0u && c.args[3] == 0u) {
                zeroed_vel = true;
            }
        }
        CHECK(checked_water);
        CHECK(landed_above_water);
        CHECK(zeroed_vel);
    }

    // 6. Restore Character (Failsafe) row exists in Model Changer and resets visibility/props/control.
    {
        const MenuPage mc = trainer.build_page("model_changer");
        const MenuRow* fs = find_row(mc, "Restore Character (Failsafe)");
        CHECK(fs != nullptr && fs->on_activate);
        mock.calls.clear();
        trainer.restore_character_failsafe();
        trainer.on_script_tick(0.016);
        bool reset_alpha = false;
        bool reset_props = false;
        bool set_ctrl = false;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::RESET_ENTITY_ALPHA) reset_alpha = true;
            if (c.hash == natives::hash::RESET_ALL_PED_PROPS_VISIBILITY) reset_props = true;
            if (c.hash == natives::hash::SET_PLAYER_CONTROL && c.argc == 3u && c.args[1] == 1u) set_ctrl = true;
        }
        CHECK(reset_alpha);
        CHECK(reset_props);
        CHECK(set_ctrl);
    }

    // 7. BuckMe credit_bank_transaction returns Unsupported cleanly off live 1.0.2.1 image.
    {
        int64_t fits = -1;
        CHECK(scarlett::credit_bank_transaction(5000, fits) == scarlett::BankCreditStatus::Unsupported);
        CHECK(fits == 0);
        CHECK(scarlett::credit_bank_transaction(0, fits) == scarlett::BankCreditStatus::InvalidAmount);
        CHECK(std::string(scarlett::bank_credit_status_text(scarlett::BankCreditStatus::AccountFull)).find("full") !=
              std::string::npos);
    }
}

void test_vehicle_handling_and_spawn_options() {
    using namespace vise_menu;

    struct CallRec {
        uint64_t hash = 0u;
        uint32_t argc = 0u;
        std::array<uint64_t, 8> args{};
    };
    struct MockHost {
        vise::NativeHandle ped{0x1111u, 1u};
        vise::NativeHandle active_veh{};
        bool veh_a_exists = true;
        bool veh_b_exists = true;
        vise::NativeHandle veh_a{0x2222u, 2u};
        vise::NativeHandle veh_b{0x3333u, 3u};
        uint64_t model = natives::model_hash64("tempesta");
        vise::Vec3 speed_vec{0.0f, 0.0f, 0.0f};
        float brake_in = 0.0f;
        float throttle_in = 0.0f;
        std::vector<CallRec> calls;

        static void VISE_CALL log_fn(void*, vise_log_level_t, vise_str_view_t) noexcept {}
        static vise_status_t VISE_CALL cap_fn(void*, vise_str_view_t, int32_t* out_supported) noexcept {
            if (out_supported) *out_supported = 1;
            return VISE_OK;
        }
        static vise_status_t VISE_CALL invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) noexcept {
            auto* st = static_cast<MockHost*>(ctx);
            if (!nc) return VISE_ERR_INVALID_ARG;
            CallRec rec{};
            rec.hash = hash;
            rec.argc = nc->arg_count;
            for (uint32_t i = 0u; i < nc->arg_count && i < 8u; ++i) rec.args[i] = nc->args[i];
            st->calls.push_back(rec);
            nc->return_count = 0u;

            auto ret_handle = [&](vise::NativeHandle h) {
                nc->returns[0] = h.lo;
                nc->returns[1] = h.hi;
                nc->return_count = 2u;
            };
            auto ret_bool = [&](bool v) {
                nc->returns[0] = v ? 1u : 0u;
                nc->return_count = 1u;
            };
            auto ret_f32 = [&](float f) {
                uint32_t bits = 0u;
                std::memcpy(&bits, &f, sizeof(bits));
                nc->returns[0] = bits;
                nc->return_count = 1u;
            };

            if (hash == natives::hash::PLAYER_PED_ID) {
                ret_handle(st->ped);
            } else if (hash == natives::hash::PLAYER_ID) {
                nc->returns[0] = 0u;
                nc->return_count = 1u;
            } else if (hash == natives::hash::IS_PED_IN_ANY_VEHICLE) {
                ret_bool(st->active_veh.valid());
            } else if (hash == natives::hash::GET_VEHICLE_PED_IS_USING) {
                ret_handle(st->active_veh);
            } else if (hash == natives::hash::DOES_ENTITY_EXIST) {
                const vise::NativeHandle h{nc->args[0], nc->args[1]};
                if (h.lo == st->ped.lo && h.hi == st->ped.hi) ret_bool(true);
                else if (h.lo == st->veh_a.lo && h.hi == st->veh_a.hi) ret_bool(st->veh_a_exists);
                else if (h.lo == st->veh_b.lo && h.hi == st->veh_b.hi) ret_bool(st->veh_b_exists);
                else ret_bool(false);
            } else if (hash == natives::hash::GET_ENTITY_MODEL) {
                nc->returns[0] = st->model;
                nc->return_count = 1u;
            } else if (hash == natives::hash::GET_CURRENT_MOD_ITEM_IN_SLOT &&
                       nc->arg_count == 3u && nc->args[2] == scarlett::kTrackerSlotHash) {
                nc->returns[0] = scarlett::kBasicTrackerHash;
                nc->return_count = 1u;
            } else if (hash == natives::hash::GET_VEHICLE_ESTIMATED_MAX_SPEED) {
                ret_f32(55.0f);
            } else if (hash == natives::hash::GET_ENTITY_SPEED_VECTOR) {
                uint32_t bx = 0u, by = 0u, bz = 0u;
                std::memcpy(&bx, &st->speed_vec.x, sizeof(bx));
                std::memcpy(&by, &st->speed_vec.y, sizeof(by));
                std::memcpy(&bz, &st->speed_vec.z, sizeof(bz));
                nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
                nc->returns[1] = static_cast<uint64_t>(bz);
                nc->return_count = 2u;
            } else if (hash == natives::hash::GET_ENTITY_VELOCITY) {
                uint32_t bx = 0u, by = 0u, bz = 0u;
                std::memcpy(&bx, &st->speed_vec.x, sizeof(bx));
                std::memcpy(&by, &st->speed_vec.y, sizeof(by));
                std::memcpy(&bz, &st->speed_vec.z, sizeof(bz));
                nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
                nc->returns[1] = static_cast<uint64_t>(bz);
                nc->return_count = 2u;
            } else if (hash == natives::hash::TRY_GET_VEHICLE_CONTROL_INPUT_VALUE && nc->arg_count >= 4u) {
                auto* out_ptr = reinterpret_cast<float*>(static_cast<uintptr_t>(nc->args[3]));
                if (out_ptr) {
                    if (nc->args[2] == static_cast<uint64_t>(kVehicleInputBrake)) {
                        *out_ptr = st->brake_in;
                    } else if (nc->args[2] == static_cast<uint64_t>(kVehicleInputThrottle)) {
                        *out_ptr = st->throttle_in;
                    } else {
                        *out_ptr = 0.0f;
                    }
                }
                ret_bool(true);
            }
            return VISE_OK;
        }
    };

    auto find_row = [](const MenuPage& p, std::string_view label) -> const MenuRow* {
        for (const auto& r : p.rows) {
            if (r.label == label) return &r;
        }
        return nullptr;
    };

    MockHost mock{};
    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = &MockHost::log_fn;
    host.query_capability = &MockHost::cap_fn;
    host.invoke_native = &MockHost::invoke_fn;

    auto count_calls = [&](uint64_t hash) {
        int n = 0;
        for (const auto& c : mock.calls) {
            if (c.hash == hash) ++n;
        }
        return n;
    };
    auto unpack_f32 = [](uint64_t raw) noexcept -> float {
        float f = 0.0f;
        const uint32_t bits = static_cast<uint32_t>(raw & 0xFFFFFFFFu);
        std::memcpy(&f, &bits, sizeof(f));
        return f;
    };
    auto find_last = [&](uint64_t hash) -> const CallRec* {
        for (auto it = mock.calls.rbegin(); it != mock.calls.rend(); ++it) {
            if (it->hash == hash) return &(*it);
        }
        return nullptr;
    };

    const auto wave4_tmp = std::filesystem::temp_directory_path();
    const auto wave4_favs = wave4_tmp / L"vise_menu_wave4_favs.json";
    const auto wave4_cfg = wave4_tmp / L"vise_menu_wave4_settings.json";
    {
        std::error_code ec;
        std::filesystem::remove(wave4_favs, ec);
        std::filesystem::remove(wave4_cfg, ec);
    }
    Trainer trainer{};
    trainer.set_favorites_file_path(wave4_favs);
    trainer.set_settings_file_path(wave4_cfg);
    trainer.attach_host(&host);

    // 1. Enable Top Speed Multiplier (2.5x) while on foot, then enter Car A and drive 120 frames (1.92s).
    const MenuPage veh_page = trainer.build_page("vehicle");
    const MenuRow* top_spd = find_row(veh_page, "Top Speed Multiplier");
    CHECK(top_spd != nullptr && top_spd->on_float);
    top_spd->on_float(2.5f);
    trainer.on_script_tick(0.016); // still on foot

    mock.calls.clear();
    mock.active_veh = mock.veh_a;
    for (int i = 0; i < 120; ++i) {
        trainer.on_script_tick(0.016);
    }

    // Must apply handling natives ONCE on vehicle entry, NEVER 120 times per 2 seconds.
    CHECK(count_calls(natives::hash::MODIFY_VEHICLE_TOP_SPEED) == 1);
    CHECK(count_calls(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE) == 1);
    CHECK(count_calls(natives::hash::SET_VEHICLE_REDUCE_GRIP) == 1);
    CHECK(count_calls(natives::hash::GET_VEHICLE_ESTIMATED_MAX_SPEED) == 1);
    {
        const auto* c_top = find_last(natives::hash::MODIFY_VEHICLE_TOP_SPEED);
        const auto* c_pow = find_last(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE);
        CHECK(c_top != nullptr && c_top->args[0] == mock.veh_a.lo && approx_eq(unpack_f32(c_top->args[2]), 100.0f));
        // 2.5x target with +100% top speed already gives 2.0x -> additive bonus is 0.5f.
        CHECK(c_pow != nullptr && c_pow->args[0] == mock.veh_a.lo && approx_eq(unpack_f32(c_pow->args[2]), 0.5f));
    }

    // 2. Changing Top Speed Multiplier to 3.5x applies once, then stays silent across 60 frames.
    mock.calls.clear();
    top_spd->on_float(3.5f);
    for (int i = 0; i < 60; ++i) {
        trainer.on_script_tick(0.016);
    }
    CHECK(count_calls(natives::hash::MODIFY_VEHICLE_TOP_SPEED) == 1);
    CHECK(count_calls(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE) == 1);
    {
        const auto* c_pow = find_last(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE);
        // 3.5x target with +100% top speed -> additive bonus is 1.5f.
        CHECK(c_pow != nullptr && approx_eq(unpack_f32(c_pow->args[2]), 1.5f));
    }

    // 3. Switching from Car A to Car B restores Car A once (with 0.0f bonus!) and applies Car B once across 60 frames.
    mock.calls.clear();
    mock.active_veh = mock.veh_b;
    for (int i = 0; i < 60; ++i) {
        trainer.on_script_tick(0.016);
    }
    CHECK(count_calls(natives::hash::MODIFY_VEHICLE_TOP_SPEED) == 2); // 1 restore Car A + 1 apply Car B
    CHECK(count_calls(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE) == 2);
    CHECK(count_calls(natives::hash::SET_VEHICLE_REDUCE_GRIP) == 2);
    {
        bool found_car_a_restore_zero = false;
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE &&
                c.args[0] == mock.veh_a.lo && approx_eq(unpack_f32(c.args[2]), 0.0f)) {
                found_car_a_restore_zero = true;
            }
        }
        CHECK(found_car_a_restore_zero);
        const auto* c_pow = find_last(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE);
        CHECK(c_pow != nullptr && c_pow->args[0] == mock.veh_b.lo && approx_eq(unpack_f32(c_pow->args[2]), 1.5f));
    }

    // 4. Exiting Car B (on foot) and re-entering Car B re-applies cleanly once, then stays silent.
    mock.active_veh = {};
    trainer.on_script_tick(0.016);
    mock.calls.clear();
    mock.active_veh = mock.veh_b;
    for (int i = 0; i < 60; ++i) {
        trainer.on_script_tick(0.016);
    }
    CHECK(count_calls(natives::hash::MODIFY_VEHICLE_TOP_SPEED) == 1);
    CHECK(count_calls(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE) == 1);
    CHECK(count_calls(natives::hash::SET_VEHICLE_REDUCE_GRIP) == 1);

    // 5. Resetting Top Speed Multiplier back to 1.0x restores Car B to stock (0.0f bonus!) once, then stays silent.
    mock.calls.clear();
    top_spd->on_float(1.0f);
    for (int i = 0; i < 60; ++i) {
        trainer.on_script_tick(0.016);
    }
    CHECK(count_calls(natives::hash::MODIFY_VEHICLE_TOP_SPEED) == 1);
    CHECK(count_calls(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE) == 1);
    {
        const auto* c_top = find_last(natives::hash::MODIFY_VEHICLE_TOP_SPEED);
        const auto* c_pow = find_last(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE);
        CHECK(c_top != nullptr && approx_eq(unpack_f32(c_top->args[2]), 0.0f));
        CHECK(c_pow != nullptr && approx_eq(unpack_f32(c_pow->args[2]), 0.0f));
    }

    // 6. Handling submenu Drift Mode + Power Multiplier also avoids per-frame spam.
    const MenuPage h_page = trainer.build_page("veh_handling");
    const MenuRow* drift_row = find_row(h_page, "Drift Mode (Low Grip)");
    const MenuRow* power_row = find_row(h_page, "Power / Torque Multiplier");
    const MenuRow* brake_str_row = find_row(h_page, "Brake Strength");
    const MenuRow* brake_bias_row = find_row(h_page, "Brake Bias (Rear <-> Front)");
    CHECK(drift_row != nullptr && drift_row->on_toggle);
    CHECK(power_row != nullptr && power_row->on_float);
    CHECK(brake_str_row != nullptr && brake_str_row->on_float);
    CHECK(brake_bias_row != nullptr && brake_bias_row->on_float);
    mock.calls.clear();
    drift_row->on_toggle(true);
    power_row->on_float(2.0f);
    for (int i = 0; i < 90; ++i) {
        trainer.on_script_tick(0.016);
    }
    // Two slider/toggle actions enqueued before the first tick, then ZERO redundant calls across 90 frames.
    CHECK(count_calls(natives::hash::SET_VEHICLE_REDUCE_GRIP) <= 2);
    CHECK(count_calls(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE) <= 2);
    CHECK(count_calls(natives::hash::MODIFY_VEHICLE_TOP_SPEED) <= 2);
    {
        const auto* c_drift = find_last(natives::hash::SET_VEHICLE_REDUCE_GRIP);
        const auto* c_pow = find_last(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE);
        CHECK(c_drift != nullptr && c_drift->args[2] == 1u);
        // 2.0x power with 0% top speed boost -> additive bonus is 1.0f.
        CHECK(c_pow != nullptr && approx_eq(unpack_f32(c_pow->args[2]), 1.0f));
    }

    // 7. Reverse-suspend & signed-speed brake assist end-to-end:
    //    forward braking engages brake assist without suspending boost; shifting into reverse
    //    clears residual brake force once, suspends top-speed/power once, stays silent across
    //    60 reverse frames, and re-applies once on forward acceleration.
    {
        top_spd->on_float(3.0f);
        brake_str_row->on_float(2.5f);
        brake_bias_row->on_float(-0.6f);
        mock.speed_vec = {0.0f, 15.0f, 0.0f};
        mock.throttle_in = 0.8f;
        mock.brake_in = 0.0f;
        trainer.on_script_tick(0.016);

        // Hard braking at high forward speed: brake assist engages, no reverse suspend!
        mock.calls.clear();
        mock.speed_vec = {0.0f, 14.0f, 0.0f};
        mock.throttle_in = 0.0f;
        mock.brake_in = 0.9f;
        trainer.on_script_tick(0.016);
        CHECK(count_calls(natives::hash::MODIFY_VEHICLE_TOP_SPEED) == 0);
        CHECK(count_calls(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE) == 0);
        CHECK(count_calls(natives::hash::SET_VEHICLE_BRAKE) == 1);
        CHECK(count_calls(natives::hash::SET_VEHICLE_HANDBRAKE) == 1);
        {
            const auto* c_brk = find_last(natives::hash::SET_VEHICLE_BRAKE);
            CHECK(c_brk != nullptr && unpack_f32(c_brk->args[2]) > 1.0f);
        }

        // Come to stop while holding reverse/brake: suspend once & clear residual brake once!
        mock.calls.clear();
        mock.speed_vec = {0.0f, 0.2f, 0.0f};
        mock.throttle_in = 0.0f;
        mock.brake_in = 0.8f;
        trainer.on_script_tick(0.016);
        CHECK(count_calls(natives::hash::MODIFY_VEHICLE_TOP_SPEED) == 1);
        CHECK(count_calls(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE) == 1);
        CHECK(count_calls(natives::hash::SET_VEHICLE_BRAKE) == 1);
        CHECK(count_calls(natives::hash::SET_VEHICLE_HANDBRAKE) == 1);
        {
            const auto* c_top = find_last(natives::hash::MODIFY_VEHICLE_TOP_SPEED);
            const auto* c_pow = find_last(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE);
            const auto* c_brk = find_last(natives::hash::SET_VEHICLE_BRAKE);
            const auto* c_hb = find_last(natives::hash::SET_VEHICLE_HANDBRAKE);
            CHECK(c_top != nullptr && approx_eq(unpack_f32(c_top->args[2]), 0.0f));
            CHECK(c_pow != nullptr && approx_eq(unpack_f32(c_pow->args[2]), 0.0f));
            CHECK(c_brk != nullptr && approx_eq(unpack_f32(c_brk->args[2]), 0.0f));
            CHECK(c_hb != nullptr && c_hb->args[2] == 0u);
        }

        // Actively reversing at -8 m/s for 60 frames: ZERO boost calls & ZERO brake assist!
        mock.calls.clear();
        mock.speed_vec = {0.0f, -8.0f, 0.0f};
        mock.throttle_in = -1.0f;
        mock.brake_in = 1.0f;
        for (int i = 0; i < 60; ++i) {
            trainer.on_script_tick(0.016);
        }
        CHECK(count_calls(natives::hash::MODIFY_VEHICLE_TOP_SPEED) == 0);
        CHECK(count_calls(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE) == 0);
        CHECK(count_calls(natives::hash::SET_VEHICLE_BRAKE) == 0);
        CHECK(count_calls(natives::hash::SET_VEHICLE_HANDBRAKE) == 0);

        // Accelerate forward again -> resumes boost ONCE, then stays silent for 60 steady frames.
        mock.calls.clear();
        mock.speed_vec = {0.0f, 0.2f, 0.0f};
        mock.throttle_in = 0.6f;
        mock.brake_in = 0.0f;
        trainer.on_script_tick(0.016);
        mock.speed_vec = {0.0f, 16.0f, 0.0f};
        for (int i = 0; i < 60; ++i) {
            trainer.on_script_tick(0.016);
        }
        CHECK(count_calls(natives::hash::MODIFY_VEHICLE_TOP_SPEED) == 1);
        CHECK(count_calls(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE) == 1);
        CHECK(count_calls(natives::hash::SET_VEHICLE_BRAKE) == 0);
        {
            const auto* c_top = find_last(natives::hash::MODIFY_VEHICLE_TOP_SPEED);
            const auto* c_pow = find_last(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE);
            CHECK(c_top != nullptr && approx_eq(unpack_f32(c_top->args[2]), 100.0f));
            CHECK(c_pow != nullptr && approx_eq(unpack_f32(c_pow->args[2]), 1.0f));
        }

        // Reset to stock resets cheat power bonus to 0.0f (not 1.0f!).
        mock.calls.clear();
        mock.speed_vec = {0.0f, 0.0f, 0.0f};
        mock.throttle_in = 0.0f;
        mock.brake_in = 0.0f;
    }

    trainer.reset_vehicle_handling_to_stock();
    trainer.on_script_tick(0.016);
    {
        const auto* c_top = find_last(natives::hash::MODIFY_VEHICLE_TOP_SPEED);
        const auto* c_pow = find_last(natives::hash::SET_VEHICLE_CHEAT_POWER_INCREASE);
        CHECK(c_top != nullptr && approx_eq(unpack_f32(c_top->args[2]), 0.0f));
        CHECK(c_pow != nullptr && approx_eq(unpack_f32(c_pow->args[2]), 0.0f));
    }

    // Use the add-on candidate path to exercise nearest-vehicle selection without a live pool.
    mock.active_veh = {};
    TrainerTestAccess::seed_nearest_candidate(trainer, mock.veh_a, mock.model);
    const auto opts = trainer.build_page("veh_spawn_opts");
    const auto* strip = find_row(opts, "Remove Trackers on Spawn");
    const auto* warp = find_row(veh_page, "Warp Into Nearest Vehicle");
    const auto* seat = find_row(opts, "Auto-Warp Into Spawned Vehicle");
    const bool have_actions = strip && strip->on_toggle && warp && warp->on_activate && seat && seat->on_toggle;
    CHECK(have_actions);
    if (have_actions) {
        strip->on_toggle(true);
        seat->on_toggle(false);
        mock.calls.clear();
        warp->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(count_calls(natives::hash::TASK_WARP_PED_INTO_VEHICLE) == 1);
        CHECK(count_calls(natives::hash::SET_VEHICLE_DOORS_LOCKED) == 1);
        mock.active_veh = mock.veh_a;
        for (int i = 0; i < 50; ++i) trainer.on_script_tick(0.1);
        CHECK(count_calls(natives::hash::SET_VEHICLE_MOD_REMOVE) == 0);
        CHECK(count_calls(natives::hash::SET_VEHICLE_HAS_BEEN_OWNED_BY_PLAYER) == 0);
        CHECK(count_calls(natives::hash::SET_VEHICLE_IS_STOLEN) == 0);
        CHECK(count_calls(natives::hash::SET_VEHICLE_ALARM) == 0);

        // Spawn B while still in A. Only B gets immediate and delayed cleanup.
        mock.calls.clear();
        TrainerTestAccess::seed_spawn_result(trainer, mock.ped, mock.veh_b);
        trainer.on_script_tick(0.016);
        const auto immediate = count_calls(natives::hash::SET_VEHICLE_MOD_REMOVE);
        CHECK(immediate > 0);
        for (int i = 0; i < 50; ++i) trainer.on_script_tick(0.1);
        CHECK(count_calls(natives::hash::SET_VEHICLE_MOD_REMOVE) > immediate);
        CHECK(count_calls(natives::hash::TASK_WARP_PED_INTO_VEHICLE) == 0);
        for (const auto& c : mock.calls) {
            if (c.hash == natives::hash::SET_VEHICLE_MOD_REMOVE ||
                c.hash == natives::hash::SET_VEHICLE_IS_STOLEN) {
                CHECK(c.args[0] == mock.veh_b.lo && c.args[1] == mock.veh_b.hi);
            }
        }
    }
    trainer.detach_host();
}

void test_story_flow_page_gate_and_pass() {
    using namespace vise_menu;

    struct StoryHost {
        vise::NativeHandle ped{0xA101u, 0xB202u};
        int running_calls = 0;
        int pass_calls = 0;
        uint32_t active_node = 0;
        uint32_t active_count = 0;

        static void VISE_CALL log_fn(void*, vise_log_level_t, vise_str_view_t) noexcept {}

        static vise_status_t VISE_CALL query_cap(void*, vise_str_view_t name, int32_t* out) noexcept {
            if (!out) {
                return VISE_ERR_INVALID_ARG;
            }
            const std::string_view sv(name.data, name.len);
            *out = (sv == "natives") ? 1 : 0;
            return VISE_OK;
        }

        static vise_status_t VISE_CALL invoke(void* user, uint64_t hash, vise_native_ctx_v1* nc) noexcept {
            auto* st = static_cast<StoryHost*>(user);
            if (!st || !nc) {
                return VISE_ERR_INVALID_ARG;
            }
            nc->return_count = 0u;
            auto ret_u64 = [&](uint64_t v) {
                nc->returns[0] = v;
                nc->return_count = 1u;
            };
            auto ret_bool = [&](bool v) { ret_u64(v ? 1u : 0u); };
            auto ret_handle = [&](vise::NativeHandle h) {
                nc->returns[0] = h.lo;
                nc->returns[1] = h.hi;
                nc->return_count = 2u;
            };
            if (hash == natives::hash::GET_PLAYER_PED || hash == natives::hash::PLAYER_PED_ID) {
                ret_handle(st->ped);
                return VISE_OK;
            }
            if (hash == natives::hash::DOES_ENTITY_EXIST) {
                ret_bool(true);
                return VISE_OK;
            }
            if (hash == vise::story::flow_is_running_hash) {
                ++st->running_calls;
                ret_bool(st->active_count > 0u);
                return VISE_OK;
            }
            if (hash == vise::story::flow_active_count_hash) {
                ret_u64(st->active_count);
                return VISE_OK;
            }
            if (hash == vise::story::flow_active_node_hash) {
                const uint32_t index = nc->arg_count > 0u ? static_cast<uint32_t>(nc->args[0]) : 0u;
                ret_u64(index == 0u ? st->active_node : 0u);
                return VISE_OK;
            }
            if (hash == vise::story::flow_refresh_hash || hash == vise::story::mission_active_hash) {
                ret_bool(hash == vise::story::flow_refresh_hash);
                return VISE_OK;
            }
            if (hash == vise::story::flow_pass_node_hash) {
                ++st->pass_calls;
                CHECK(nc->arg_count >= 2u);
                CHECK(static_cast<uint32_t>(nc->args[0]) == 0x8584206Eu);
                CHECK(static_cast<int32_t>(nc->args[1]) == 0);
                ret_bool(true);
                return VISE_OK;
            }
            if (hash == vise::story::flow_status_hash) {
                ret_u64(0u);
                return VISE_OK;
            }
            return VISE_OK;
        }
    };

    auto find_row = [](const MenuPage& page, std::string_view label) -> const MenuRow* {
        for (const auto& row : page.rows) {
            if (row.label == label) {
                return &row;
            }
        }
        return nullptr;
    };

    StoryHost mock{};
    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = &StoryHost::log_fn;
    host.query_capability = &StoryHost::query_cap;
    host.invoke_native = &StoryHost::invoke;

    std::vector<std::string> toasts;
    Trainer trainer;
    trainer.set_toast_sink([&](std::string msg) { toasts.push_back(std::move(msg)); });
    trainer.attach_host(&host);

    {
        const MenuPage chapter = trainer.build_page("story_flow_chapter_3");
        const MenuRow* heders = find_row(chapter, "Meet the Heders");
        CHECK(heders != nullptr);
        if (heders != nullptr) {
            const MenuPage detail = trainer.build_page(heders->target_menu);
            const MenuRow* run = find_row(detail, "Run Story Flow");
            CHECK(run != nullptr && run->description.find("Lorena") != std::string::npos &&
                  run->description.find("Halifax") != std::string::npos &&
                  run->description.find("pumping LT") != std::string::npos);
        }
        const MenuPage active = trainer.build_page("story_flow_active_node_2AEA11A4");
        const MenuRow* pass = find_row(active, "Skip / Pass Active Node");
        CHECK(pass != nullptr && pass->description.find("Lorena") != std::string::npos &&
              pass->description.find("Halifax") != std::string::npos);
    }

    auto tick_page = [&](const char* page) {
        trainer.set_open_menu_page(page);
        trainer.on_script_tick(0.016);
    };

    tick_page("vehicle");
    CHECK(mock.running_calls == 0);
    tick_page("world_missions");
    CHECK(mock.running_calls == 1);
    tick_page("world_missions");
    CHECK(mock.running_calls == 1);
    trainer.set_open_menu_page("vehicle");
    std::this_thread::sleep_for(std::chrono::milliseconds(1100));
    trainer.on_script_tick(0.016);
    CHECK(mock.running_calls == 1);
    tick_page("story_flow_active_node_8584206E");
    CHECK(mock.running_calls == 2);
    tick_page("story_flow_active");
    CHECK(mock.running_calls == 2);

    {
        const MenuPage detail = trainer.build_page("story_flow_active_node_8584206E");
        const MenuRow* pass = find_row(detail, "Skip / Pass Active Node");
        CHECK(pass != nullptr && pass->right_text == "STALE" && static_cast<bool>(pass->on_activate));
        CHECK(pass != nullptr && pass->description.find("side-task setup") != std::string::npos);
        toasts.clear();
        pass->on_activate();
        CHECK(!toasts.empty() && toasts.back().find("Press again") != std::string::npos);
        pass->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(mock.pass_calls == 0);
        bool stale = false;
        for (const auto& toast : toasts) {
            if (toast.find("no longer active") != std::string::npos &&
                toast.find("Refresh Active Story Nodes") != std::string::npos) {
                stale = true;
            }
        }
        CHECK(stale);
    }

    mock.active_count = 1u;
    mock.active_node = 0x8584206Eu;
    {
        const MenuPage active = trainer.build_page("story_flow_active");
        const MenuRow* refresh = find_row(active, "Refresh Active Story Nodes");
        CHECK(refresh != nullptr && static_cast<bool>(refresh->on_activate));
        toasts.clear();
        refresh->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(!toasts.empty() && toasts.back() == "Story Flow refreshed (1 active)");
    }
    {
        const MenuPage detail = trainer.build_page("story_flow_active_node_8584206E");
        const MenuRow* pass = find_row(detail, "Skip / Pass Active Node");
        CHECK(pass != nullptr && pass->right_text == "PASS (0)" && static_cast<bool>(pass->on_activate));
        pass->on_activate();
        pass->on_activate();
        const int before = mock.pass_calls;
        trainer.on_script_tick(0.016);
        CHECK(mock.pass_calls == before + 1);
    }
    trainer.detach_host();
}

// Headless ImDrawList check for the procedural banner. Anti-aliased fringe
// vertices sit about a pixel outside the shape, so bounds are padded. Counts
// are lower bounds: exact vertex totals shift with the ImGui AA path.
void test_banner_render_vertices() {
    IMGUI_CHECKVERSION();
    ImGuiContext* ctx = ImGui::CreateContext();
    ImGui::SetCurrentContext(ctx);
    ImGuiIO& io = ImGui::GetIO();
    io.IniFilename = nullptr;
    io.DisplaySize = ImVec2(1920.0f, 1080.0f);
    io.DeltaTime = 1.0f / 60.0f;

    ImFont* font = io.Fonts->AddFontDefault();
    unsigned char* tex_pixels = nullptr;
    int tex_w = 0;
    int tex_h = 0;
    io.Fonts->GetTexDataAsRGBA32(&tex_pixels, &tex_w, &tex_h);

    vise_menu::MenuUi ui{};
    ui.set_page_builder([](const std::string& id) {
        vise_menu::MenuPage page{};
        page.id = id;
        page.subtitle = "Banner";
        page.rows.push_back(make_action("One"));
        page.rows.push_back(make_action("Two"));
        page.rows.push_back(make_action("Three"));
        return page;
    });
    ui.set_open(true);

    vise_menu::HudState hud{};
    hud.show_speedometer = false;

    const auto same_rgb = [](ImU32 col, int r, int g, int b) noexcept {
        constexpr ImU32 rgb_mask = IM_COL32(255, 255, 255, 0);
        const ImU32 want = IM_COL32(r, g, b, 0);
        return (col & rgb_mask) == (want & rgb_mask);
    };

    for (int theme = 0; theme < static_cast<int>(vise_menu::ThemeId::Count); ++theme) {
        vise_menu::MenuSettings settings = ui.settings();
        settings.theme = theme;
        settings.show_telemetry_hud = false;
        settings.show_perf_hud = false;
        settings.picture_previews = false;
        settings.menu_opacity = 0.95f;
        ui.set_settings(settings);

        const vise_menu::MenuSettings applied = ui.settings();
        const vise_menu::MenuLayout layout =
            vise_menu::compute_menu_layout(applied, 1920.0f, 1080.0f, false);
        const vise_menu::banner::BannerColors tone =
            vise_menu::banner::derive_banner_colors(vise_menu::banner::theme_palette(applied.theme));
        const vise_menu::banner::BannerGeometry geom = vise_menu::banner::build_banner_geometry(
            layout.menu_x, layout.menu_y, layout.menu_w, layout.header_h);

        io.DisplaySize = ImVec2(1920.0f, 1080.0f);
        io.DeltaTime = 1.0f / 60.0f;
        ImGui::NewFrame();
        ImDrawList* dl = ImGui::GetBackgroundDrawList();
        const int before = dl->VtxBuffer.Size;
        ui.render(dl, 1920.0f, 1080.0f, font, font, font, hud, 1.0f / 60.0f);
        const int after = dl->VtxBuffer.Size;

        const float hx0 = layout.menu_x - 6.0f;
        const float hy0 = layout.menu_y - 6.0f;
        const float hx1 = layout.menu_x + layout.menu_w + 6.0f;
        const float hy1 = layout.menu_y + layout.header_h + 6.0f;
        const float header_bottom = layout.menu_y + layout.header_h;
        // Core neon is the bottom ~3px. Corner ticks sit higher (~0.055h), and the
        // breadcrumb accent is only a few pixels wide on the left, so a right-edge
        // hit in this band is the neon rule itself.
        const float band_top = header_bottom - 3.0f;
        const float band_bot = header_bottom + 2.0f;
        const float right_x = layout.menu_x + layout.menu_w - 12.0f;
        const float bx0 = geom.badge.x0 - 8.0f;
        const float by0 = geom.badge.y0 - 8.0f;
        const float bx1 = geom.badge.x1 + 8.0f;
        const float by1 = geom.badge.y1 + 8.0f;

        int beam_n = 0;
        int beam_soft_n = 0;
        int beam_outside = 0;
        int neon_n = 0;
        int neon_right_n = 0;
        int badge_n = 0;
        int badge_outside = 0;
        int white_n = 0;

        for (int i = before; i < after; ++i) {
            const ImDrawVert& v = dl->VtxBuffer[i];
            const bool in_header = v.pos.x >= hx0 && v.pos.x <= hx1 && v.pos.y >= hy0 && v.pos.y <= hy1;
            if (same_rgb(v.col, tone.beam.r, tone.beam.g, tone.beam.b)) {
                ++beam_n;
                if (!in_header) {
                    ++beam_outside;
                }
            }
            if (same_rgb(v.col, tone.beam_soft.r, tone.beam_soft.g, tone.beam_soft.b)) {
                ++beam_soft_n;
                if (!in_header) {
                    ++beam_outside;
                }
            }
            const bool in_band = v.pos.x >= hx0 && v.pos.x <= hx1 && v.pos.y >= band_top && v.pos.y <= band_bot;
            if (in_band && same_rgb(v.col, tone.neon.r, tone.neon.g, tone.neon.b)) {
                ++neon_n;
                if (v.pos.x >= right_x) {
                    ++neon_right_n;
                }
            }
            if (same_rgb(v.col, tone.badge_fill.r, tone.badge_fill.g, tone.badge_fill.b)) {
                const bool in_badge = v.pos.x >= bx0 && v.pos.x <= bx1 && v.pos.y >= by0 && v.pos.y <= by1;
                if (in_badge && in_header) {
                    ++badge_n;
                } else {
                    ++badge_outside;
                }
            }
            if (in_header && same_rgb(v.col, 255, 255, 255)) {
                ++white_n;
            }
        }

        const bool layout_ok = layout.menu_w >= 280.0f && layout.header_h >= 96.0f;
        const bool drew = (after - before) > 100;
        const bool beam_ok = beam_n >= 8 && beam_soft_n >= 8 && beam_outside == 0;
        const bool neon_ok = neon_n >= 4 && neon_right_n >= 2;
        const bool badge_ok = badge_n >= 4 && badge_outside == 0;
        const bool white_ok = white_n >= 8;
        CHECK(layout_ok);
        CHECK(drew);
        CHECK(beam_ok);
        CHECK(neon_ok);
        CHECK(badge_ok);
        CHECK(white_ok);

        ImGui::EndFrame();
    }

    ImGui::DestroyContext(ctx);
}

void test_pause_without_script_ticks() {
    // Reserve the title's address range, committing only the two writer stubs,
    // the timer requests and the applied user pause byte.
    constexpr size_t size = 0xB06D000u;
    auto* base = static_cast<uint8_t*>(VirtualAlloc(nullptr, size, MEM_RESERVE, PAGE_NOACCESS));
    CHECK(base != nullptr);
    if (!base) return;
    constexpr uint8_t writers[] = {
        0xc6,0x05,0x23,0xf8,0x21,0x05,0x01,0xc6,0x05,0x1d,0xf8,0x21,0x05,0x00,0xc3,0xcc,
        0xc6,0x05,0x13,0xf8,0x21,0x05,0x00,0xc6,0x05,0x0d,0xf8,0x21,0x05,0x01,0xc3
    };
    auto* code = base + 0x2226A50;
    auto* requests = base + 0x744627A;
    auto* paused = base + 0xABBE2E0;
    if (!VirtualAlloc(code, sizeof(writers), MEM_COMMIT, PAGE_READWRITE) ||
        !VirtualAlloc(requests, 2, MEM_COMMIT, PAGE_READWRITE) ||
        !VirtualAlloc(paused, 2, MEM_COMMIT, PAGE_READWRITE)) {
        CHECK(false);
        VirtualFree(base, 0, MEM_RELEASE);
        return;
    }
    vise_menu::scarlett::set_host_target_image(reinterpret_cast<uintptr_t>(base), size, 0x6AF783D4u);
    {
        vise_menu::Trainer trainer;
        trainer.set_menu_input_state(true, false);
        trainer.on_script_tick(0.016);
        // No further script dispatch. Model the two one-shot requests consumed
        // by the frame timer independently of the script scheduler.
        const auto consume = [&](bool value) {
            CHECK(requests[0] == (value ? 1 : 0));
            CHECK(requests[1] == (value ? 0 : 1));
            if (requests[0]) *paused = 1;
            if (requests[1]) *paused = 0;
            requests[0] = requests[1] = 0;
        };
        const auto row = [&]() {
            auto page = trainer.build_page("misc");
            for (auto& r : page.rows) {
                if (r.label == "Pause Game") return r;
            }
            CHECK(false);
            return vise_menu::MenuRow{};
        };
        auto toggle = row().on_toggle;
        CHECK(toggle);
        if (toggle) {
            toggle(true); // Unknown code must fail closed.
            CHECK(!row().bool_val && !requests[0]);
            std::memcpy(code, writers, sizeof(writers));
            *paused = 1;
            toggle(true); // Never take ownership of another pause.
            toggle(false);
            CHECK(!row().bool_val && !requests[0] && !requests[1]);
            *paused = 0;
            toggle(true);
            consume(true);
            CHECK(row().bool_val);
            toggle(false);
            consume(false);
            CHECK(!row().bool_val);
            toggle(true);
            toggle(false); // Cancel before the timer consumes ON.
            consume(false);
            toggle(true);
            consume(true);
            DWORD old = 0;
            CHECK(VirtualProtect(requests, 2, PAGE_READONLY, &old));
            trainer.set_menu_input_state(false, false);
            CHECK(row().bool_val);
            CHECK(VirtualProtect(requests, 2, PAGE_READWRITE, &old));
            trainer.set_menu_input_state(false, false);
            consume(false);
            CHECK(!row().bool_val);
            toggle(true);
            consume(true);
            trainer.reset_settings_to_defaults();
            consume(false);
            toggle(true);
            consume(true);
            trainer.shutdown_restore();
            consume(false);
        }
    }
    vise_menu::scarlett::clear_host_target_image();
    VirtualFree(base, 0, MEM_RELEASE);
}

void test_pause_quit_row_registration_and_toggle() {
    struct MockPauseHost {
        int register_calls = 0;
        int unregister_calls = 0;
        int stock_icon_requests = 0;
        std::uint32_t last_flags = 0u;
        bool supports_quit_icon = true;
        std::uint32_t last_icon_kind = VISE_PAUSE_ICON_DEFAULT;
        std::uint32_t last_icon_index = 0u;
        std::string last_label;
        vise_pause_select_fn last_on_select = nullptr;
        void* last_user = nullptr;
        vise_handle_t active_handle{};
        std::uint32_t next_id = 1u;
    } mock{};

    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = [](void*, vise_log_level_t, vise_str_view_t) {};
    host.query_capability = [](void*, vise_str_view_t name, int32_t* out_supported) -> vise_status_t {
        if (!out_supported) {
            return VISE_ERR_INVALID_ARG;
        }
        const std::string_view cap(name.data ? name.data : "", name.len);
        *out_supported = (cap == "pause_menu") ? 1 : 0;
        return VISE_OK;
    };
    host.register_pause_entry = [](void* ctx, const vise_pause_entry_desc_v1* desc,
                                   vise_handle_t* out_handle) -> vise_status_t {
        auto* m = static_cast<MockPauseHost*>(ctx);
        if (!m || !desc || !out_handle || !desc->on_select || !desc->label.data) {
            return VISE_ERR_INVALID_ARG;
        }
        if (desc->size >= VISE_PAUSE_ENTRY_DESC_ICON_SIZE &&
            desc->icon_kind == VISE_PAUSE_ICON_STOCK) {
            ++m->stock_icon_requests;
            if (!m->supports_quit_icon) {
                return VISE_ERR_INVALID_ARG;
            }
        }
        ++m->register_calls;
        m->last_flags = desc->flags;
        m->last_icon_kind = desc->icon_kind;
        m->last_icon_index = desc->icon_index;
        m->last_label.assign(desc->label.data, desc->label.len);
        m->last_on_select = desc->on_select;
        m->last_user = desc->user;
        m->active_handle.id = m->next_id++;
        *out_handle = m->active_handle;
        return VISE_OK;
    };
    host.unregister_pause_entry = [](void* ctx, vise_handle_t handle) -> vise_status_t {
        auto* m = static_cast<MockPauseHost*>(ctx);
        if (!m || handle.id == 0u || handle.id != m->active_handle.id) {
            return VISE_ERR_NOT_FOUND;
        }
        ++m->unregister_calls;
        m->active_handle = {};
        m->last_on_select = nullptr;
        m->last_user = nullptr;
        return VISE_OK;
    };

    vise_menu::Trainer trainer;
    std::vector<std::string> toasts;
    trainer.set_toast_sink([&](std::string msg) { toasts.push_back(std::move(msg)); });
    trainer.attach_host(&host);

    // Default OFF: ticking does not register any pause row.
    trainer.on_script_tick(0.016);
    CHECK(mock.register_calls == 0);
    CHECK(mock.stock_icon_requests == 0);
    CHECK(mock.unregister_calls == 0);

    // Find and enable the toggle on the Settings page.
    auto find_quit_toggle = [&](vise_menu::MenuPage& page) -> vise_menu::MenuRow* {
        for (auto& r : page.rows) {
            if (r.kind == vise_menu::RowKind::Toggle && r.label == "Pause Menu: Quit Game") {
                return &r;
            }
        }
        return nullptr;
    };

    {
        auto page = trainer.build_page("settings");
        auto* row = find_quit_toggle(page);
        CHECK(row != nullptr);
        if (row) {
            CHECK(!row->bool_val);
            row->on_toggle(true);
        }
    }

    trainer.on_script_tick(0.016);
    CHECK(mock.register_calls == 1);
    CHECK(mock.unregister_calls == 0);
    CHECK(mock.last_label == "Quit Game");
    CHECK(mock.last_flags == VISE_PAUSE_ENTRY_FLAG_TOP_LEVEL);
    CHECK(mock.stock_icon_requests == 1);
    CHECK(mock.last_icon_kind == VISE_PAUSE_ICON_STOCK);
    CHECK(mock.last_icon_index == 6u);
    CHECK(mock.last_on_select != nullptr);

    // First selection arms confirmation (does not exit) and emits the confirm toast.
    if (mock.last_on_select != nullptr) {
        toasts.clear();
        const std::int32_t handled = mock.last_on_select(mock.last_user, mock.active_handle);
        CHECK(handled != 0);
        bool saw_confirm_toast = false;
        for (const auto& t : toasts) {
            if (t.find("confirm") != std::string::npos) {
                saw_confirm_toast = true;
            }
        }
        CHECK(saw_confirm_toast);
    }

    // Turning the toggle OFF unregisters the pause row on the next tick.
    {
        auto page = trainer.build_page("settings");
        auto* row = find_quit_toggle(page);
        CHECK(row != nullptr);
        if (row) {
            CHECK(row->bool_val);
            row->on_toggle(false);
        }
    }
    trainer.on_script_tick(0.016);
    CHECK(mock.unregister_calls == 1);
    CHECK(mock.active_handle.id == 0u);

    // Older hosts may reject the Quit icon. Re-enabling falls back to the default icon.
    mock.supports_quit_icon = false;
    {
        auto page = trainer.build_page("settings");
        auto* row = find_quit_toggle(page);
        if (row) {
            row->on_toggle(true);
        }
    }
    trainer.on_script_tick(0.016);
    CHECK(mock.register_calls == 2);
    CHECK(mock.stock_icon_requests == 2);
    CHECK(mock.last_icon_kind == VISE_PAUSE_ICON_DEFAULT);
    CHECK(mock.active_handle.id != 0u);

    trainer.detach_host();
    CHECK(mock.unregister_calls == 2);
    CHECK(mock.active_handle.id == 0u);
}

void test_world_chaos_menu() {
    using namespace vise_menu;

    struct RecordedCall {
        uint64_t hash = 0u;
        uint32_t arg_count = 0u;
        std::array<uint64_t, VISE_NATIVE_MAX_ARGS> args{};
    };
    struct NearbyBlob {
        alignas(16) uint8_t raw[128]{};
        void set_one(uint64_t lo, uint64_t hi) {
            std::memset(raw, 0, sizeof(raw));
            auto* words = reinterpret_cast<uint64_t*>(raw);
            words[2] = 1u;
            auto* handle = reinterpret_cast<uint64_t*>(raw + 0x28);
            handle[0] = lo;
            handle[1] = hi;
        }
    };
    struct MockHostState {
        vise::NativeHandle ped{0x1111ULL, 0x4ULL};
        vise::NativeHandle driver{0xD00DULL, 0x1ULL};
        vise::NativeHandle vehicle{0xCE110ULL, 0x2ULL};
        vise::NativeHandle ambient{0xA11BULL, 0x3ULL};
        int32_t wanted_level = 1;
        bool weapon_owned = true;
        uint32_t best_weapon = 0u;
        NearbyBlob vehicles{};
        NearbyBlob peds{};
        std::vector<RecordedCall> calls;

        static void VISE_CALL log_fn(void*, vise_log_level_t, vise_str_view_t) {}
        static vise_status_t VISE_CALL query_cap_fn(void*, vise_str_view_t name, int32_t* out_present) {
            if (!out_present) return VISE_ERR_INVALID_ARG;
            const std::string_view sv(name.data, name.len);
            *out_present = (sv == "natives") ? 1 : 0;
            return VISE_OK;
        }
        static vise_status_t VISE_CALL invoke_fn(void* ctx, uint64_t h, vise_native_ctx_v1* nc) {
            auto* st = static_cast<MockHostState*>(ctx);
            if (!st || !nc) return VISE_ERR_INVALID_ARG;
            RecordedCall rec{};
            rec.hash = h;
            rec.arg_count = nc->arg_count;
            for (uint32_t i = 0; i < nc->arg_count && i < VISE_NATIVE_MAX_ARGS; ++i) rec.args[i] = nc->args[i];
            st->calls.push_back(rec);
            nc->return_count = 0u;
            auto ret_bool = [&](bool v) { nc->returns[0] = v ? 1u : 0u; nc->return_count = 1u; };
            auto ret_i32 = [&](int32_t v) {
                nc->returns[0] = static_cast<uint64_t>(static_cast<uint32_t>(v));
                nc->return_count = 1u;
            };
            auto ret_handle = [&](vise::NativeHandle hd) {
                nc->returns[0] = hd.lo;
                nc->returns[1] = hd.hi;
                nc->return_count = 2u;
            };
            auto ret_vec3 = [&](float x, float y, float z) {
                uint32_t bx = 0u, by = 0u, bz = 0u;
                std::memcpy(&bx, &x, sizeof(bx));
                std::memcpy(&by, &y, sizeof(by));
                std::memcpy(&bz, &z, sizeof(bz));
                nc->returns[0] = static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u);
                nc->returns[1] = static_cast<uint64_t>(bz);
                nc->return_count = 2u;
            };
            auto write_nearby = [&](NearbyBlob& blob) {
                if (nc->arg_count >= 3u && nc->args[2] != 0u) {
                    *reinterpret_cast<uint64_t*>(static_cast<uintptr_t>(nc->args[2])) =
                        reinterpret_cast<uintptr_t>(blob.raw);
                }
            };
            switch (h) {
                case natives::hash::GET_PLAYER_PED:
                case natives::hash::PLAYER_PED_ID:
                    ret_handle(st->ped);
                    break;
                case natives::hash::DOES_ENTITY_EXIST:
                    ret_bool(true);
                    break;
                case natives::hash::GET_ENTITY_COORDS:
                    ret_vec3(10.0f, 20.0f, 5.0f);
                    break;
                case natives::hash::GET_ENTITY_HEADING:
                    nc->returns[0] = 0u;
                    nc->return_count = 1u;
                    break;
                case natives::hash::IS_ENTITY_DEAD:
                case natives::hash::IS_PED_A_PLAYER:
                    ret_bool(false);
                    break;
                case natives::hash::GET_ENTITY_POPULATION_TYPE:
                    ret_i32(0);
                    break;
                case natives::hash::GET_ENTITY_HEALTH:
                    ret_i32(40);
                    break;
                case natives::hash::GET_ENTITY_MAX_HEALTH:
                case natives::hash::GET_PED_MAX_HEALTH:
                    ret_i32(1000);
                    break;
                case natives::hash::GET_PLAYER_WANTED_LEVEL:
                    ret_i32(st->wanted_level);
                    break;
                case natives::hash::SET_PLAYER_WANTED_LEVEL:
                    if (nc->arg_count >= 3u) st->wanted_level = static_cast<int32_t>(nc->args[2]);
                    break;
                case natives::hash::GET_WANTED_INCIDENT_FOR_PED:
                    ret_i32(42);
                    break;
                case natives::hash::GET_PED_NEARBY_VEHICLES:
                    write_nearby(st->vehicles);
                    break;
                case natives::hash::GET_PED_NEARBY_PEDS:
                    write_nearby(st->peds);
                    break;
                case natives::hash::GET_PED_IN_VEHICLE_SEAT:
                    ret_handle(st->driver);
                    break;
                case natives::hash::IS_PED_IN_ANY_VEHICLE:
                    ret_bool(nc->arg_count >= 1u && nc->args[0] == st->driver.lo);
                    break;
                case natives::hash::IS_WEAPON_VALID:
                    ret_bool(true);
                    break;
                case natives::hash::HAS_PED_GOT_WEAPON:
                    ret_bool(st->weapon_owned);
                    break;
                case chaos_logic::kGetBestPedWeapon:
                    nc->returns[0] = st->best_weapon;
                    nc->return_count = 1u;
                    break;
                default:
                    break;
            }
            return VISE_OK;
        }
    };

    MockHostState mock{};
    mock.vehicles.set_one(mock.vehicle.lo, mock.vehicle.hi);
    mock.peds.set_one(mock.ambient.lo, mock.ambient.hi);

    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = &MockHostState::log_fn;
    host.query_capability = &MockHostState::query_cap_fn;
    host.invoke_native = &MockHostState::invoke_fn;

    const auto tmp = std::filesystem::temp_directory_path();
    const auto favs = tmp / L"vise_menu_chaos_favs.json";
    const auto cfg = tmp / L"vise_menu_chaos_settings.json";
    {
        std::error_code ec;
        std::filesystem::remove(favs, ec);
        std::filesystem::remove(cfg, ec);
    }
    Trainer trainer{};
    trainer.set_favorites_file_path(favs);
    trainer.set_settings_file_path(cfg);
    trainer.attach_host(&host);
    std::vector<std::string> toasts;
    trainer.set_toast_sink([&](std::string msg) { toasts.push_back(std::move(msg)); });

    auto find_row = [](const MenuPage& page, std::string_view label) -> const MenuRow* {
        for (const auto& row : page.rows) {
            if (row.label == label) return &row;
        }
        return nullptr;
    };
    auto count_hash = [&](uint64_t hash) {
        int n = 0;
        for (const auto& call : mock.calls) n += (call.hash == hash) ? 1 : 0;
        return n;
    };
    auto last_call = [&](uint64_t hash) -> const RecordedCall* {
        for (auto it = mock.calls.rbegin(); it != mock.calls.rend(); ++it) {
            if (it->hash == hash) return &(*it);
        }
        return nullptr;
    };
    auto float_arg = [](const RecordedCall& call, uint32_t index) {
        float value = 0.0f;
        const uint32_t bits = static_cast<uint32_t>(call.args[index]);
        std::memcpy(&value, &bits, sizeof(value));
        return value;
    };
    const uint64_t chaos_hashes[] = {
        natives::hash::SET_DRIVER_AGGRESSIVENESS,
        natives::hash::SET_DRIVER_ABILITY,
        natives::hash::SET_DRIVE_TASK_CRUISE_SPEED,
        natives::hash::SET_DRIVE_TASK_DRIVING_STYLE,
        natives::hash::SET_VEHICLE_FORWARD_SPEED,
        natives::hash::GET_PED_NEARBY_VEHICLES,
        natives::hash::GET_PED_NEARBY_PEDS,
        natives::hash::GET_WANTED_INCIDENT_FOR_PED,
        natives::hash::SET_INCIDENT_DISPATCH_ENABLED,
        natives::hash::SET_USE_DISPATCH_RESPONSE,
        natives::hash::SET_WANTED_CHASE_ENABLED,
        natives::hash::SET_WANTED_DISPATCH_RESPONSE_FLAG,
        natives::hash::SET_WANTED_FORCE_MAX_RESPONSE,
        natives::hash::SET_WANTED_LEVEL_DIFFICULTY_FOR_PED,
        natives::hash::RESET_WANTED_LEVEL_DIFFICULTY,
        natives::hash::SET_PED_COMBAT_ABILITY,
        natives::hash::SET_PED_COMBAT_ATTRIBUTES,
        natives::hash::SET_CURRENT_PED_WEAPON,
        natives::hash::REMOVE_PED_ALL_WEAPONS,
        natives::hash::GIVE_ITEM_TO_PED_ASYNC,
        natives::hash::SET_PLAYER_WANTED_LEVEL,
    };
    auto chaos_calls = [&]() {
        int n = 0;
        for (uint64_t hash : chaos_hashes) n += count_hash(hash);
        return n;
    };

    const MenuPage world = trainer.build_page("world");
    const MenuRow* link = find_row(world, "World Chaos");
    CHECK(link != nullptr && link->target_menu == "world_chaos");
    CHECK(link->right_text.empty());

    const MenuPage page = trainer.build_page("world_chaos");
    CHECK(page.id == "world_chaos");
    CHECK(page.subtitle == "WORLD CHAOS");
    const MenuRow* section = find_row(page, "CHAOS CONTROLS");
    const MenuRow* rage = find_row(page, "Rage Drivers");
    const MenuRow* weapons = find_row(page, "Random Ped Weapons");
    const MenuRow* speed = find_row(page, "Traffic Speed Multiplier");
    const MenuRow* floor = find_row(page, "Minimum Wanted Stars");
    const MenuRow* cops = find_row(page, "Cop Response Scale");
    CHECK(section != nullptr && section->kind == RowKind::SectionHeader);
    CHECK(rage && !rage->bool_val && weapons && !weapons->bool_val);
    CHECK(speed && speed->float_val == 1.0f && speed->float_min == 1.0f && speed->float_max == 3.0f);
    CHECK(floor && floor->int_val == 0 && floor->int_min == 0 && floor->int_max == 6);
    CHECK(cops && cops->choice_index == 0 && cops->choices.size() == 4u);
    CHECK(cops->choices[0] == "Off" && cops->choices[1] == "Steady" &&
          cops->choices[2] == "Heavy" && cops->choices[3] == "Maximum");

    for (int i = 0; i < 40; ++i) trainer.on_script_tick(0.016);
    CHECK(chaos_calls() == 0);
    mock.calls.clear();

    rage->on_toggle(true);
    weapons->on_toggle(true);
    speed->on_float(2.0f);
    floor->on_int(3);
    cops->on_choice(2);
    CHECK(!toasts.empty());
    bool saw_rage = false;
    bool saw_speed = false;
    bool saw_floor = false;
    bool saw_cops = false;
    for (const auto& toast : toasts) {
        if (toast == "Rage Drivers ON") saw_rage = true;
        if (toast == "Traffic speed 2.00x") saw_speed = true;
        if (toast == "Wanted floor 3 stars") saw_floor = true;
        if (toast == "Cop response heavy") saw_cops = true;
    }
    CHECK(saw_rage && saw_speed && saw_floor && saw_cops);

    const MenuPage armed = trainer.build_page("world");
    const MenuRow* armed_link = find_row(armed, "World Chaos");
    CHECK(armed_link && armed_link->right_text == "ON");

    trainer.on_script_tick(0.016);
    const RecordedCall* nearby_veh = last_call(natives::hash::GET_PED_NEARBY_VEHICLES);
    const RecordedCall* nearby_ped = last_call(natives::hash::GET_PED_NEARBY_PEDS);
    CHECK(nearby_veh && nearby_veh->arg_count == 3u);
    CHECK(nearby_ped && nearby_ped->arg_count == 4u);
    const RecordedCall* agg = last_call(natives::hash::SET_DRIVER_AGGRESSIVENESS);
    const RecordedCall* ability = last_call(natives::hash::SET_DRIVER_ABILITY);
    const RecordedCall* cruise = last_call(natives::hash::SET_DRIVE_TASK_CRUISE_SPEED);
    const RecordedCall* style = last_call(natives::hash::SET_DRIVE_TASK_DRIVING_STYLE);
    const RecordedCall* surge = last_call(natives::hash::SET_VEHICLE_FORWARD_SPEED);
    CHECK(agg && agg->arg_count == 3u && agg->args[0] == mock.driver.lo && float_arg(*agg, 2) == 1.0f);
    CHECK(ability && ability->arg_count == 3u && float_arg(*ability, 2) == 1.0f);
    CHECK(cruise && cruise->arg_count == 3u && float_arg(*cruise, 2) == 32.0f);
    CHECK(style && style->arg_count == 3u && style->args[2] == 0x00184200u);
    CHECK(surge && surge->arg_count == 4u && surge->args[0] == mock.vehicle.lo &&
          float_arg(*surge, 2) == 32.0f && surge->args[3] == 1u);
    const RecordedCall* equip = last_call(natives::hash::SET_CURRENT_PED_WEAPON);
    const RecordedCall* fight = last_call(natives::hash::SET_PED_COMBAT_ABILITY);
    const RecordedCall* attr = last_call(natives::hash::SET_PED_COMBAT_ATTRIBUTES);
    const RecordedCall* inf_ammo = last_call(natives::hash::SET_PED_INFINITE_AMMO_ALL);
    const RecordedCall* inf_clip = last_call(natives::hash::SET_PED_INFINITE_AMMO_CLIP);
    CHECK(equip && equip->arg_count == 8u && equip->args[0] == mock.ambient.lo && equip->args[2] == 0x42A2194Au);
    CHECK(inf_ammo && inf_ammo->arg_count == 3u && inf_ammo->args[0] == mock.ambient.lo && inf_ammo->args[2] == 1u);
    CHECK(inf_clip && inf_clip->arg_count == 3u && inf_clip->args[0] == mock.ambient.lo && inf_clip->args[2] == 1u);
    CHECK(fight && fight->arg_count == 3u && static_cast<int32_t>(fight->args[2]) == 2);
    CHECK(attr && attr->arg_count == 4u && static_cast<int32_t>(attr->args[2]) == 7 && attr->args[3] == 1u);
    CHECK(count_hash(natives::hash::GIVE_ITEM_TO_PED_ASYNC) == 0);
    const RecordedCall* wanted = last_call(natives::hash::SET_PLAYER_WANTED_LEVEL);
    CHECK(wanted && wanted->arg_count == 3u && wanted->args[0] == mock.ped.lo &&
          static_cast<int32_t>(wanted->args[2]) == 3);
    CHECK(mock.wanted_level == 3);
    const RecordedCall* incident = last_call(natives::hash::GET_WANTED_INCIDENT_FOR_PED);
    CHECK(incident && incident->arg_count == 4u);
    const RecordedCall* difficulty = last_call(natives::hash::SET_WANTED_LEVEL_DIFFICULTY_FOR_PED);
    CHECK(difficulty && difficulty->arg_count == 3u && float_arg(*difficulty, 2) == 0.70f);
    const RecordedCall* chase = last_call(natives::hash::SET_WANTED_CHASE_ENABLED);
    CHECK(chase && chase->arg_count == 2u && static_cast<int32_t>(chase->args[0]) == 42 && chase->args[1] == 1u);
    const RecordedCall* dispatch = last_call(natives::hash::SET_INCIDENT_DISPATCH_ENABLED);
    CHECK(dispatch && dispatch->arg_count == 2u && dispatch->args[1] == 1u);
    const RecordedCall* use_dispatch = last_call(natives::hash::SET_USE_DISPATCH_RESPONSE);
    CHECK(use_dispatch && use_dispatch->arg_count == 2u);
    CHECK(count_hash(natives::hash::SET_WANTED_DISPATCH_RESPONSE_FLAG) == 0);
    CHECK(count_hash(natives::hash::SET_WANTED_FORCE_MAX_RESPONSE) == 0);
    const RecordedCall* create_cops = last_call(natives::hash::SET_CREATE_RANDOM_COPS);
    CHECK(create_cops && create_cops->arg_count == 1u && create_cops->args[0] == 1u);

    const int nearby_after_arm = count_hash(natives::hash::GET_PED_NEARBY_VEHICLES);
    for (int i = 0; i < 10; ++i) trainer.on_script_tick(0.016);
    CHECK(count_hash(natives::hash::GET_PED_NEARBY_VEHICLES) == nearby_after_arm);
    CHECK(count_hash(natives::hash::GET_PED_NEARBY_PEDS) == 1);

    rage->on_toggle(false);
    weapons->on_toggle(false);
    speed->on_float(1.0f);
    floor->on_int(0);
    cops->on_choice(0);
    const int before_restore = static_cast<int>(mock.calls.size());
    trainer.on_script_tick(0.016);
    const RecordedCall* calm_agg = last_call(natives::hash::SET_DRIVER_AGGRESSIVENESS);
    const RecordedCall* calm_style = last_call(natives::hash::SET_DRIVE_TASK_DRIVING_STYLE);
    CHECK(calm_agg && float_arg(*calm_agg, 2) == 0.5f);
    CHECK(calm_style && calm_style->args[2] == 0x00104083u);
    const RecordedCall* calm_cruise = last_call(natives::hash::SET_DRIVE_TASK_CRUISE_SPEED);
    CHECK(calm_cruise && float_arg(*calm_cruise, 2) == 12.0f);
    const RecordedCall* calm_ability = last_call(natives::hash::SET_PED_COMBAT_ABILITY);
    const RecordedCall* calm_attr = last_call(natives::hash::SET_PED_COMBAT_ATTRIBUTES);
    CHECK(calm_ability && static_cast<int32_t>(calm_ability->args[2]) == 0);
    CHECK(calm_attr && calm_attr->args[3] == 0u);
    CHECK(count_hash(natives::hash::REMOVE_PED_ALL_WEAPONS) == 0);
    const RecordedCall* restored_wanted = last_call(natives::hash::SET_PLAYER_WANTED_LEVEL);
    CHECK(restored_wanted && static_cast<int32_t>(restored_wanted->args[2]) == 1);
    CHECK(mock.wanted_level == 1);
    const RecordedCall* reset_diff = last_call(natives::hash::RESET_WANTED_LEVEL_DIFFICULTY);
    CHECK(reset_diff && reset_diff->arg_count == 2u && reset_diff->args[0] == mock.ped.lo);
    const RecordedCall* chase_off = last_call(natives::hash::SET_WANTED_CHASE_ENABLED);
    CHECK(chase_off && chase_off->args[1] == 0u);
    CHECK(before_restore < static_cast<int>(mock.calls.size()));

    const int quiet = chaos_calls();
    for (int i = 0; i < 30; ++i) trainer.on_script_tick(0.016);
    CHECK(chaos_calls() == quiet);

    mock.weapon_owned = false;
    mock.calls.clear();
    weapons->on_toggle(true);
    trainer.on_script_tick(0.016);
    CHECK(count_hash(natives::hash::SET_CURRENT_PED_WEAPON) == 0);
    CHECK(count_hash(natives::hash::GIVE_ITEM_TO_PED_ASYNC) == 0);
    CHECK(count_hash(natives::hash::SET_PED_COMBAT_ABILITY) == 1);
    weapons->on_toggle(false);
    trainer.on_script_tick(0.016);
    CHECK(count_hash(natives::hash::REMOVE_PED_ALL_WEAPONS) == 0);
    const int after_weapon_off = chaos_calls();
    for (int i = 0; i < 8; ++i) trainer.on_script_tick(0.016);
    CHECK(chaos_calls() == after_weapon_off);

    // Already-armed ambient peds are skipped so they never receive duplicate weapon drops.
    mock.weapon_owned = true;
    mock.best_weapon = chaos_logic::kChaosWeapons[0].key;
    mock.calls.clear();
    weapons->on_toggle(true);
    trainer.on_script_tick(0.016);
    CHECK(count_hash(natives::hash::SET_CURRENT_PED_WEAPON) == 0);
    CHECK(count_hash(natives::hash::GIVE_ITEM_TO_PED_ASYNC) == 0);
    CHECK(count_hash(natives::hash::SET_PED_INFINITE_AMMO_ALL) == 0);
    CHECK(count_hash(natives::hash::SET_PED_COMBAT_ABILITY) == 0);
    weapons->on_toggle(false);
    trainer.on_script_tick(0.016);
    mock.best_weapon = 0u;

    floor->on_int(4);
    cops->on_choice(3);
    trainer.on_script_tick(0.016);
    CHECK(last_call(natives::hash::SET_WANTED_FORCE_MAX_RESPONSE) != nullptr);
    CHECK(last_call(natives::hash::SET_WANTED_DISPATCH_RESPONSE_FLAG) != nullptr);
    const std::size_t shutdown_at = mock.calls.size();
    trainer.shutdown_restore();
    bool saw_reset = false;
    bool saw_floor_restore = false;
    for (std::size_t i = shutdown_at; i < mock.calls.size(); ++i) {
        if (mock.calls[i].hash == natives::hash::RESET_WANTED_LEVEL_DIFFICULTY) saw_reset = true;
        if (mock.calls[i].hash == natives::hash::SET_PLAYER_WANTED_LEVEL &&
            static_cast<int32_t>(mock.calls[i].args[2]) == 1) {
            saw_floor_restore = true;
        }
    }
    CHECK(saw_reset);
    CHECK(saw_floor_restore);
    const MenuPage cleared = trainer.build_page("world_chaos");
    const MenuRow* cleared_rage = find_row(cleared, "Rage Drivers");
    const MenuRow* cleared_floor = find_row(cleared, "Minimum Wanted Stars");
    const MenuRow* cleared_cops = find_row(cleared, "Cop Response Scale");
    const MenuRow* cleared_speed = find_row(cleared, "Traffic Speed Multiplier");
    const MenuRow* cleared_weapons = find_row(cleared, "Random Ped Weapons");
    CHECK(cleared_rage && !cleared_rage->bool_val);
    CHECK(cleared_weapons && !cleared_weapons->bool_val);
    CHECK(cleared_speed && cleared_speed->float_val == 1.0f);
    CHECK(cleared_floor && cleared_floor->int_val == 0);
    CHECK(cleared_cops && cleared_cops->choice_index == 0);
}

void test_world_chaos_longarm_and_ammo_fixes() {
    using namespace vise_menu;

    struct RecordedCall {
        uint64_t hash = 0u;
        uint32_t arg_count = 0u;
        std::array<uint64_t, VISE_NATIVE_MAX_ARGS> args{};
    };
    struct NearbyBlob {
        alignas(16) uint8_t raw[128]{};
        void set_one(uint64_t lo, uint64_t hi) {
            std::memset(raw, 0, sizeof(raw));
            auto* words = reinterpret_cast<uint64_t*>(raw);
            words[2] = 1u;
            auto* handle = reinterpret_cast<uint64_t*>(raw + 0x28);
            handle[0] = lo;
            handle[1] = hi;
        }
    };
    struct MockHostState {
        vise::NativeHandle jason{0x1111ULL, 0x4ULL};
        vise::NativeHandle lucia{0x2222ULL, 0x5ULL};
        vise::NativeHandle active_ped{0x1111ULL, 0x4ULL};
        vise::NativeHandle ambient{0xA11BULL, 0x3ULL};
        vise::NativeHandle weapon_guid{0x7777ULL, 0x8888ULL};

        // Longarm mock state
        uint32_t player_weapon = 0x298D4E30u; // Duke 556 longarm
        bool player_weapon_is_longarm = true;
        bool jason_door_ik = false;
        bool jason_entry_interrupt = true;
        bool lucia_door_ik = true;
        bool lucia_entry_interrupt = false;

        // Ambient weapon/ammo mock state
        bool ambient_has_weapon = true;
        uint32_t ambient_current_weapon = 0u;
        uint32_t ammo_type = 0x55667788u;
        int32_t max_reserve = 250;
        int32_t reserve_ammo = 0;
        int32_t pending_reserve_ammo = 0;
        int32_t max_clip = 30;
        int32_t clip_ammo = 0;
        bool allow_drop = true;
        bool block_drop_when_dead = false;
        NearbyBlob peds{};
        std::vector<RecordedCall> calls;

        void commit_pending_reserve() {
            if (pending_reserve_ammo > 0) {
                reserve_ammo = pending_reserve_ammo;
                pending_reserve_ammo = 0;
            }
        }

        static void VISE_CALL log_fn(void*, vise_log_level_t, vise_str_view_t) {}
        static vise_status_t VISE_CALL query_cap_fn(void*, vise_str_view_t name, int32_t* out_present) {
            if (!out_present) return VISE_ERR_INVALID_ARG;
            const std::string_view sv(name.data, name.len);
            *out_present = (sv == "natives") ? 1 : 0;
            return VISE_OK;
        }
        static vise_status_t VISE_CALL invoke_fn(void* ctx, uint64_t h, vise_native_ctx_v1* nc) {
            auto* st = static_cast<MockHostState*>(ctx);
            if (!st || !nc) return VISE_ERR_INVALID_ARG;
            RecordedCall rec{};
            rec.hash = h;
            rec.arg_count = nc->arg_count;
            for (uint32_t i = 0; i < nc->arg_count && i < VISE_NATIVE_MAX_ARGS; ++i) rec.args[i] = nc->args[i];
            st->calls.push_back(rec);
            nc->return_count = 0u;
            auto ret_bool = [&](bool v) { nc->returns[0] = v ? 1u : 0u; nc->return_count = 1u; };
            auto ret_i32 = [&](int32_t v) {
                nc->returns[0] = static_cast<uint64_t>(static_cast<uint32_t>(v));
                nc->return_count = 1u;
            };
            auto ret_u32 = [&](uint32_t v) { nc->returns[0] = v; nc->return_count = 1u; };
            auto ret_handle = [&](vise::NativeHandle hd) {
                nc->returns[0] = hd.lo;
                nc->returns[1] = hd.hi;
                nc->return_count = 2u;
            };
            switch (h) {
                case natives::hash::GET_PLAYER_PED:
                case natives::hash::PLAYER_PED_ID:
                    ret_handle(st->active_ped);
                    break;
                case natives::hash::DOES_ENTITY_EXIST:
                case natives::hash::IS_WEAPON_VALID:
                case chaos_logic::kIsPedHuman:
                    ret_bool(true);
                    break;
                case natives::hash::IS_ENTITY_DEAD:
                case natives::hash::IS_PED_A_PLAYER:
                case natives::hash::IS_PED_IN_ANY_VEHICLE:
                    ret_bool(false);
                    break;
                case natives::hash::GET_ENTITY_POPULATION_TYPE:
                    ret_i32(0);
                    break;
                case natives::hash::GET_PED_NEARBY_PEDS:
                    if (nc->arg_count >= 3u && nc->args[2] != 0u) {
                        *reinterpret_cast<uint64_t*>(static_cast<uintptr_t>(nc->args[2])) =
                            reinterpret_cast<uintptr_t>(st->peds.raw);
                    }
                    break;
                case chaos_logic::kGetBestPedWeapon:
                    ret_u32(0u);
                    break;
                case chaos_logic::kIsWeaponLongarm:
                    ret_bool(st->player_weapon_is_longarm);
                    break;
                case natives::hash::GET_CURRENT_PED_WEAPON: {
                    const bool is_amb = (nc->arg_count >= 1u && nc->args[0] == st->ambient.lo);
                    const uint32_t w = is_amb ? st->ambient_current_weapon : st->player_weapon;
                    if (nc->arg_count >= 3u && nc->args[2] != 0u) {
                        *reinterpret_cast<uint32_t*>(static_cast<uintptr_t>(nc->args[2])) = w;
                    }
                    ret_bool(w != 0u);
                    break;
                }
                case natives::hash::SET_CURRENT_PED_WEAPON:
                    if (nc->arg_count >= 3u && nc->args[0] == st->ambient.lo) {
                        st->ambient_current_weapon = static_cast<uint32_t>(nc->args[2]);
                    }
                    break;
                case natives::hash::GET_PED_CONFIG_FLAG: {
                    const uint64_t ped_lo = nc->arg_count >= 1u ? nc->args[0] : 0u;
                    const int32_t flag = nc->arg_count >= 3u ? static_cast<int32_t>(nc->args[2]) : -1;
                    bool val = false;
                    if (ped_lo == st->jason.lo) {
                        if (flag == chaos_logic::kFlagOpenDoorArmIk) val = st->jason_door_ik;
                        if (flag == chaos_logic::kFlagAllowEntryInterrupt) val = st->jason_entry_interrupt;
                    } else if (ped_lo == st->lucia.lo) {
                        if (flag == chaos_logic::kFlagOpenDoorArmIk) val = st->lucia_door_ik;
                        if (flag == chaos_logic::kFlagAllowEntryInterrupt) val = st->lucia_entry_interrupt;
                    }
                    ret_bool(val);
                    break;
                }
                case natives::hash::SET_PED_CONFIG_FLAG: {
                    const uint64_t ped_lo = nc->arg_count >= 1u ? nc->args[0] : 0u;
                    const int32_t flag = nc->arg_count >= 3u ? static_cast<int32_t>(nc->args[2]) : -1;
                    const bool val = nc->arg_count >= 4u && nc->args[3] != 0u;
                    if (ped_lo == st->jason.lo) {
                        if (flag == chaos_logic::kFlagOpenDoorArmIk) st->jason_door_ik = val;
                        if (flag == chaos_logic::kFlagAllowEntryInterrupt) st->jason_entry_interrupt = val;
                    } else if (ped_lo == st->lucia.lo) {
                        if (flag == chaos_logic::kFlagOpenDoorArmIk) st->lucia_door_ik = val;
                        if (flag == chaos_logic::kFlagAllowEntryInterrupt) st->lucia_entry_interrupt = val;
                    }
                    break;
                }
                case natives::hash::HAS_PED_GOT_WEAPON:
                case natives::hash::IS_PED_CARRYING_WEAPON:
                    ret_bool(st->ambient_has_weapon);
                    break;
                case natives::hash::GET_CURRENT_PED_WEAPON_GUID:
                    if (st->ambient_current_weapon != 0u && nc->arg_count >= 3u && nc->args[2] != 0u) {
                        *reinterpret_cast<vise::NativeHandle*>(static_cast<uintptr_t>(nc->args[2])) =
                            st->weapon_guid;
                        ret_bool(true);
                    } else {
                        ret_bool(false);
                    }
                    break;
                case natives::hash::INVENTORY_GET_INVENTORY_ID_FROM_PED:
                    ret_i32(7);
                    break;
                case natives::hash::INVENTORY_GUID_FROM_ITEM:
                    if (st->ambient_has_weapon && nc->arg_count >= 5u && nc->args[4] != 0u) {
                        *reinterpret_cast<vise::NativeHandle*>(static_cast<uintptr_t>(nc->args[4])) =
                            st->weapon_guid;
                        ret_bool(true);
                    } else {
                        ret_bool(false);
                    }
                    break;
                case natives::hash::GET_CURRENT_AMMO_TYPE_FROM_GUID:
                case natives::hash::GET_PED_AMMO_TYPE_FROM_WEAPON:
                case natives::hash::GET_DEFAULT_AMMO_TYPE_FOR_WEAPON:
                    ret_u32(st->ammo_type);
                    break;
                case natives::hash::GET_MAX_AMMO_BY_TYPE:
                case natives::hash::GET_MAX_AMMO:
                    if (nc->arg_count >= 3u && nc->args[2] != 0u) {
                        *reinterpret_cast<int32_t*>(static_cast<uintptr_t>(nc->args[2])) = st->max_reserve;
                    }
                    ret_bool(true);
                    break;
                case natives::hash::GET_PED_AMMO_BY_TYPE:
                    ret_i32(st->reserve_ammo);
                    break;
                case natives::hash::SET_PED_AMMO_BY_TYPE:
                    // Async inventory transaction: commits on next tick via commit_pending_reserve().
                    if (nc->arg_count >= 4u) {
                        st->pending_reserve_ammo = static_cast<int32_t>(nc->args[3]);
                    }
                    break;
                case natives::hash::GET_MAX_AMMO_IN_CLIP_BY_GUID:
                case natives::hash::GET_MAX_AMMO_IN_CLIP:
                    ret_i32(st->max_clip);
                    break;
                case natives::hash::GET_AMMO_IN_CLIP_BY_INVENTORY_UID:
                    if (nc->arg_count >= 3u && nc->args[2] != 0u) {
                        *reinterpret_cast<int32_t*>(static_cast<uintptr_t>(nc->args[2])) = st->clip_ammo;
                    }
                    ret_bool(true);
                    break;
                case natives::hash::SET_AMMO_IN_CLIP:
                    if (nc->arg_count >= 4u) {
                        const int32_t req = static_cast<int32_t>(nc->args[3]);
                        st->clip_ammo = (st->reserve_ammo > 0) ? std::min(req, st->reserve_ammo) : 0;
                    }
                    ret_bool(true);
                    break;
                case natives::hash::SET_ALLOW_ANY_WEAPON_DROP:
                    if (nc->arg_count >= 3u) st->allow_drop = (nc->args[2] != 0u);
                    break;
                case natives::hash::SET_PED_DROPS_WEAPONS_WHEN_DEAD:
                    if (nc->arg_count >= 4u && static_cast<int32_t>(nc->args[2]) == 1) {
                        st->block_drop_when_dead = (nc->args[3] != 0u);
                    }
                    break;
                default:
                    break;
            }
            return VISE_OK;
        }
    };

    MockHostState mock{};
    mock.peds.set_one(mock.ambient.lo, mock.ambient.hi);

    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = &MockHostState::log_fn;
    host.query_capability = &MockHostState::query_cap_fn;
    host.invoke_native = &MockHostState::invoke_fn;

    const auto tmp = std::filesystem::temp_directory_path();
    const auto favs = tmp / L"vise_menu_chaos_fix_favs.json";
    const auto cfg = tmp / L"vise_menu_chaos_fix_settings.json";
    {
        std::error_code ec;
        std::filesystem::remove(favs, ec);
        std::filesystem::remove(cfg, ec);
    }
    Trainer trainer{};
    trainer.set_favorites_file_path(favs);
    trainer.set_settings_file_path(cfg);
    trainer.attach_host(&host);

    auto find_row = [](const MenuPage& page, std::string_view label) -> const MenuRow* {
        for (const auto& row : page.rows) {
            if (row.label == label) return &row;
        }
        return nullptr;
    };
    auto count_hash = [&](uint64_t hash) {
        int n = 0;
        for (const auto& call : mock.calls) n += (call.hash == hash) ? 1 : 0;
        return n;
    };
    auto last_call = [&](uint64_t hash) -> const RecordedCall* {
        for (auto it = mock.calls.rbegin(); it != mock.calls.rend(); ++it) {
            if (it->hash == hash) return &(*it);
        }
        return nullptr;
    };

    constexpr uint64_t kBlankBulletsHash = 0x74A4D9418BADF123ULL;

    const MenuPage page = trainer.build_page("world_chaos");
    const MenuRow* longarm = find_row(page, "Long-Arm Interaction Bypass");
    const MenuRow* weapons = find_row(page, "Random Ped Weapons");
    const MenuRow* arm_nearby = find_row(page, "Arm All Nearby Peds");
    CHECK(longarm && weapons && arm_nearby);

    // 1. Bug 1: Long-Arm Interaction Bypass never calls 0x74A4D9418BADF123 and restores on Jason <-> Lucia swap.
    longarm->on_toggle(true);
    trainer.on_script_tick(0.016);
    CHECK(count_hash(kBlankBulletsHash) == 0);
    CHECK(mock.jason_door_ik == true);
    CHECK(mock.jason_entry_interrupt == true);

    // Swap character Jason -> Lucia while still holding a longarm: Jason must restore saved flags, Lucia gets bypass.
    mock.active_ped = mock.lucia;
    trainer.on_script_tick(0.016);
    CHECK(count_hash(kBlankBulletsHash) == 0);
    CHECK(mock.jason_door_ik == false);
    CHECK(mock.jason_entry_interrupt == true);
    CHECK(mock.lucia_door_ik == true);
    CHECK(mock.lucia_entry_interrupt == true);

    // Turn toggle OFF while on Lucia: Lucia restores her own original flags (true, false), still zero blank-bullet calls.
    longarm->on_toggle(false);
    trainer.on_script_tick(0.016);
    CHECK(count_hash(kBlankBulletsHash) == 0);
    CHECK(mock.lucia_door_ik == true);
    CHECK(mock.lucia_entry_interrupt == false);

    // 2. Bug 2A: Random Ped Weapons tops up 0-ammo ped across async reserve tx -> clip fill + suppresses drops.
    mock.calls.clear();
    mock.active_ped = mock.jason;
    mock.ambient_has_weapon = true;
    mock.ambient_current_weapon = 0u;
    mock.reserve_ammo = 0;
    mock.pending_reserve_ammo = 0;
    mock.clip_ammo = 0;
    mock.allow_drop = true;
    mock.block_drop_when_dead = false;

    weapons->on_toggle(true);
    trainer.on_script_tick(0.016);
    // Tick 1: weapon equipped, drop suppressed (both verified natives), reserve ammo requested (reason 0xE5191663).
    CHECK(mock.ambient_current_weapon == chaos_logic::pick_weapon(mock.ambient.lo).key);
    CHECK(!mock.allow_drop);
    CHECK(mock.block_drop_when_dead);
    const RecordedCall* drop_any = last_call(natives::hash::SET_ALLOW_ANY_WEAPON_DROP);
    const RecordedCall* drop_dead = last_call(natives::hash::SET_PED_DROPS_WEAPONS_WHEN_DEAD);
    const RecordedCall* set_ammo = last_call(natives::hash::SET_PED_AMMO_BY_TYPE);
    CHECK(drop_any && drop_any->arg_count == 3u && drop_any->args[2] == 0u);
    CHECK(drop_dead && drop_dead->arg_count == 4u && drop_dead->args[2] == 1u && drop_dead->args[3] == 1u);
    CHECK(set_ammo && set_ammo->arg_count == 5u && set_ammo->args[2] == mock.ammo_type &&
          static_cast<int32_t>(set_ammo->args[3]) == mock.max_reserve &&
          static_cast<uint32_t>(set_ammo->args[4]) == 0xE5191663u);
    // Reserve has not committed yet, so TouchAmmoPending remains active and clip isn't loaded yet.
    CHECK(mock.clip_ammo == 0);
    CHECK(TrainerTestAccess::chaos_runtime(trainer).any_touch(chaos_logic::TouchAmmoPending));

    // Tick 2: async reserve transaction commits -> drain loads clip via SET_AMMO_IN_CLIP and clears TouchAmmoPending.
    mock.commit_pending_reserve();
    trainer.on_script_tick(0.016);
    CHECK(mock.reserve_ammo == mock.max_reserve);
    CHECK(mock.clip_ammo == mock.max_clip);
    CHECK(!TrainerTestAccess::chaos_runtime(trainer).any_touch(chaos_logic::TouchAmmoPending));
    CHECK(count_hash(natives::hash::SET_PED_AMMO_BY_TYPE) == 1);
    CHECK(count_hash(natives::hash::SET_AMMO_IN_CLIP) == 1);
    CHECK(count_hash(natives::hash::GET_PED_NEARBY_PEDS) == 1);

    // Toggle OFF: restores drop flags (allow_drop=true, block_drop_when_dead=false).
    weapons->on_toggle(false);
    trainer.on_script_tick(0.016);
    CHECK(mock.allow_drop);
    CHECK(!mock.block_drop_when_dead);

    // 3. Bug 2B: Delayed async weapon delivery (TouchAmmoPending waits until HAS_PED_GOT_WEAPON flips true).
    mock.calls.clear();
    mock.ambient_has_weapon = false;
    mock.ambient_current_weapon = 0u;
    mock.reserve_ammo = 0;
    mock.pending_reserve_ammo = 0;
    mock.clip_ammo = 0;
    mock.allow_drop = true;
    mock.block_drop_when_dead = false;

    const uint32_t expected_weapon = chaos_logic::pick_weapon(mock.ambient.lo).key;
    arm_nearby->on_toggle(true);
    trainer.on_script_tick(0.016); // Offline submit_give_item_task returns false; seed pending async grant directly.
    {
        auto& rt = TrainerTestAccess::chaos_runtime(trainer);
        CHECK(rt.note(mock.ambient.lo, mock.ambient.hi, chaos_logic::TouchArmed));
        CHECK(rt.arm_ammo_pending(mock.ambient.lo, mock.ambient.hi, expected_weapon));
        rt.arm_armed = true;
    }
    // Tick while weapon has not arrived yet: must NOT equip or request ammo prematurely.
    trainer.on_script_tick(0.016);
    CHECK(mock.ambient_current_weapon == 0u);
    CHECK(count_hash(natives::hash::SET_PED_AMMO_BY_TYPE) == 0);
    CHECK(TrainerTestAccess::chaos_runtime(trainer).any_touch(chaos_logic::TouchAmmoPending));

    // Async weapon arrives: next tick equips, suppresses drops, and requests reserve ammo.
    mock.ambient_has_weapon = true;
    trainer.on_script_tick(0.016);
    CHECK(mock.ambient_current_weapon == expected_weapon);
    CHECK(!mock.allow_drop && mock.block_drop_when_dead);
    CHECK(count_hash(natives::hash::SET_PED_AMMO_BY_TYPE) == 1);
    CHECK(TrainerTestAccess::chaos_runtime(trainer).any_touch(chaos_logic::TouchAmmoPending));

    // Reserve commits: next tick fills clip and finishes TouchAmmoPending.
    mock.commit_pending_reserve();
    trainer.on_script_tick(0.016);
    CHECK(mock.clip_ammo == mock.max_clip);
    CHECK(!TrainerTestAccess::chaos_runtime(trainer).any_touch(chaos_logic::TouchAmmoPending));

    // Toggle Arm All Nearby Peds OFF: restores drop flags and removes granted weapon.
    arm_nearby->on_toggle(false);
    trainer.on_script_tick(0.016);
    CHECK(mock.allow_drop && !mock.block_drop_when_dead);
    CHECK(count_hash(natives::hash::REMOVE_PED_ALL_WEAPONS) == 1);
    CHECK(count_hash(kBlankBulletsHash) == 0);
}

void test_npc_spawner_lifecycle_and_safety() {
    using namespace vise_menu;

    struct NpcMock {
        vise::NativeHandle player_ped{0x101u, 0x1u};
        vise::NativeHandle partner_ped{0x202u, 0x1u};
        vise::NativeHandle npc_a{0xA01u, 0x1u};
        vise::NativeHandle npc_b{0xB02u, 0x1u};
        vise::NativeHandle npc_gone{0xC03u, 0x1u};
        bool player_ready = true;
        bool model_valid = true;
        bool model_loaded = false;
        bool npc_a_exists = true;
        bool npc_b_exists = true;
        bool delete_should_succeed = true;
        bool anim_dict_exists = true;
        bool anim_dict_loaded = false;
        bool outfit_req_loaded = false;
        bool outfit_apply_ok = true;
        int request_model_calls = 0;
        int release_model_calls = 0;
        int delete_ped_calls = 0;
        int remove_anim_dict_calls = 0;
        int request_anim_dict_calls = 0;
        int play_scripted_anim_calls = 0;
        int play_scenario_calls = 0;
        int clear_tasks_calls = 0;
        int release_coll_calls = 0;
        int apply_outfit_calls = 0;

        static void VISE_CALL log_fn(void*, vise_log_level_t, vise_str_view_t) {}
        static vise_status_t VISE_CALL query_cap_fn(void*, vise_str_view_t cap, int32_t* out_present) {
            if (!out_present) return VISE_ERR_INVALID_ARG;
            *out_present = (std::string_view(cap.data, cap.len) == "natives") ? 1 : 0;
            return VISE_OK;
        }
        static vise_status_t VISE_CALL invoke_fn(void* ctx, uint64_t hash, vise_native_ctx_v1* nc) {
            auto* m = static_cast<NpcMock*>(ctx);
            if (!m || !nc) return VISE_ERR_INVALID_ARG;
            nc->return_count = 0u;
            auto ret_bool = [&](bool v) {
                nc->returns[0] = v ? 1u : 0u;
                nc->return_count = 1u;
            };
            auto ret_handle = [&](vise::NativeHandle hd) {
                nc->returns[0] = hd.lo;
                nc->returns[1] = hd.hi;
                nc->return_count = 2u;
            };
            auto h_eq = [](vise::NativeHandle a, vise::NativeHandle b) {
                return a.lo == b.lo && a.hi == b.hi;
            };
            auto arg_h = [&]() {
                return vise::NativeHandle{nc->args[0], nc->args[1]};
            };

            if (hash == natives::hash::GET_PLAYER_PED || hash == natives::hash::PLAYER_PED_ID) {
                ret_handle(m->player_ready ? m->player_ped : vise::NativeHandle{});
            } else if (hash == natives::hash::GET_PARTNER_PED) {
                ret_handle(m->partner_ped);
            } else if (hash == natives::hash::GET_ENTITY_COORDS) {
                nc->returns[0] = 0u;
                nc->returns[1] = 0u;
                nc->return_count = 2u;
            } else if (hash == natives::hash::GET_ENTITY_HEADING) {
                nc->returns[0] = 0u;
                nc->return_count = 1u;
            } else if (hash == natives::hash::IS_PED_A_PLAYER && nc->arg_count >= 2u) {
                ret_bool(h_eq(arg_h(), m->player_ped));
            } else if (hash == natives::hash::IS_MODEL_VALID || hash == natives::hash::IS_MODEL_A_PED) {
                ret_bool(m->model_valid);
            } else if (hash == natives::hash::REQUEST_MODEL) {
                ++m->request_model_calls;
            } else if (hash == natives::hash::SET_MODEL_AS_NO_LONGER_NEEDED) {
                ++m->release_model_calls;
            } else if (hash == natives::hash::HAS_MODEL_LOADED) {
                ret_bool(m->model_loaded);
            } else if (hash == natives::hash::DOES_ENTITY_EXIST && nc->arg_count >= 2u) {
                const auto h = arg_h();
                bool ex = false;
                if (h_eq(h, m->player_ped)) ex = m->player_ready;
                else if (h_eq(h, m->partner_ped)) ex = true;
                else if (h_eq(h, m->npc_a)) ex = m->npc_a_exists;
                else if (h_eq(h, m->npc_b)) ex = m->npc_b_exists;
                else if (h_eq(h, m->npc_gone)) ex = false;
                ret_bool(ex);
            } else if (hash == natives::hash::DELETE_PED && nc->arg_count >= 1u && nc->args[0] != 0u) {
                ++m->delete_ped_calls;
                auto* ah = reinterpret_cast<natives::AlignedHandle*>(static_cast<uintptr_t>(nc->args[0]));
                if (m->delete_should_succeed && ah != nullptr) {
                    if (h_eq(ah->to_handle(), m->npc_a)) m->npc_a_exists = false;
                    if (h_eq(ah->to_handle(), m->npc_b)) m->npc_b_exists = false;
                    ah->lo = 0u;
                    ah->hi = 0u;
                }
            } else if (hash == natives::hash::DOES_ANIM_DICT_EXIST) {
                ret_bool(m->anim_dict_exists);
            } else if (hash == natives::hash::REQUEST_ANIM_DICT) {
                ++m->request_anim_dict_calls;
            } else if (hash == natives::hash::HAS_ANIM_DICT_LOADED) {
                ret_bool(m->anim_dict_loaded);
            } else if (hash == natives::hash::REMOVE_ANIM_DICT) {
                ++m->remove_anim_dict_calls;
            } else if (hash == natives::hash::PLAY_ENTITY_SCRIPTED_ANIM) {
                ++m->play_scripted_anim_calls;
            } else if (hash == natives::hash::IS_ENTITY_PLAYING_ANIM) {
                ret_bool(true);
            } else if (hash == natives::hash::TASK_START_SCENARIO_IN_PLACE_HASH ||
                       hash == natives::hash::TASK_START_SCENARIO_AT_POSITION) {
                ++m->play_scenario_calls;
            } else if (hash == natives::hash::CLEAR_PED_TASKS ||
                       hash == natives::hash::CLEAR_PED_TASKS_IMMEDIATELY) {
                ++m->clear_tasks_calls;
            } else if (hash == natives::hash::HAS_OUTFIT_REQUEST_LOADED) {
                ret_bool(m->outfit_req_loaded);
            } else if (hash == natives::hash::APPLY_OUTFIT_REQUEST_TO_PED) {
                ++m->apply_outfit_calls;
                ret_bool(m->outfit_apply_ok);
            } else if (hash == natives::hash::RELEASE_OUTFIT_COLLECTION) {
                ++m->release_coll_calls;
            }
            return VISE_OK;
        }
    };

    NpcMock mock{};
    vise_host_api_v1 host{};
    host.size = sizeof(host);
    host.abi_major = VISE_ABI_MAJOR;
    host.abi_minor = VISE_ABI_MINOR;
    host.ctx = &mock;
    host.log = &NpcMock::log_fn;
    host.query_capability = &NpcMock::query_cap_fn;
    host.invoke_native = &NpcMock::invoke_fn;

    const auto tmp = std::filesystem::temp_directory_path();
    const auto cfg = tmp / L"vise_menu_npc_spawner_test_settings.json";
    const auto favs = tmp / L"vise_menu_npc_spawner_test_favs.json";
    {
        std::error_code ec;
        std::filesystem::remove(cfg, ec);
        std::filesystem::remove(favs, ec);
    }

    Trainer trainer{};
    trainer.set_settings_file_path(cfg);
    trainer.set_favorites_file_path(favs);
    std::vector<std::string> toasts;
    trainer.set_toast_sink([&](std::string msg) { toasts.push_back(std::move(msg)); });
    trainer.attach_host(&host);
    trainer.on_script_tick(0.016);

    auto find_row = [](const MenuPage& page, std::string_view label) -> const MenuRow* {
        for (const auto& r : page.rows) {
            if (r.label == label) return &r;
        }
        return nullptr;
    };
    auto has_toast = [&](std::string_view needle) {
        for (const auto& t : toasts) {
            if (t.find(needle) != std::string::npos) return true;
        }
        return false;
    };

    // 1. Main menu exposes NPC Spawner and all subpages build cleanly.
    const MenuPage main_page = trainer.build_page("main");
    const MenuRow* spawner_row = find_row(main_page, "NPC Spawner");
    CHECK(spawner_row != nullptr && spawner_row->kind == RowKind::Submenu &&
          spawner_row->target_menu == "npc_spawner");

    const MenuPage hub = trainer.build_page("npc_spawner");
    CHECK(find_row(hub, "Spawn Quick Picks") != nullptr);
    CHECK(find_row(hub, "Search All NPCs") != nullptr);
    CHECK(find_row(hub, "Browse Categories") != nullptr);
    CHECK(find_row(hub, "Custom NPC (Name / 0xHash)") != nullptr);
    CHECK(find_row(hub, "Spawned NPCs") != nullptr);

    const MenuPage quick = trainer.build_page("npc_spawn_quick");
    CHECK(quick.searchable && quick.rows.size() > 5u);
    const MenuPage all_page = trainer.build_page("npc_spawn_all");
    CHECK(all_page.searchable && all_page.rows.size() > 100u);
    const MenuPage cats_page = trainer.build_page("npc_spawn_categories");
    CHECK(cats_page.searchable && cats_page.rows.size() > 3u);
    const MenuPage cat0 = trainer.build_page("npc_spawn_cat_0");
    CHECK(cat0.searchable && !cat0.rows.empty());
    const MenuPage invalid_detail = trainer.build_page("npc_spawned_npc_99");
    CHECK(find_row(invalid_detail, "NPC no longer tracked") != nullptr);
    const MenuPage invalid_anim = trainer.build_page("npc_spawned_anim_99");
    CHECK(find_row(invalid_anim, "NPC no longer tracked") != nullptr);

    // 2. Spawn request validation, !ped.valid() timeout progression, and model release.
    toasts.clear();
    trainer.spawn_npc_by_name("   ");
    CHECK(has_toast("Enter a valid ped model name"));

    toasts.clear();
    trainer.spawn_npc_by_hash(0x1122334455667788ULL, "TestCop");
    trainer.on_script_tick(0.016);
    CHECK(mock.request_model_calls == 1);
    CHECK(TrainerTestAccess::has_pending_npc_spawn(trainer));

    // Advance timeout even when player ped temporarily becomes invalid (dt clamped to 0.25s/tick).
    mock.player_ready = false;
    for (int tick = 0; tick < 52; ++tick) {
        trainer.on_script_tick(0.25);
    }
    CHECK(!TrainerTestAccess::has_pending_npc_spawn(trainer));
    CHECK(mock.release_model_calls == 1);
    CHECK(has_toast("NPC spawn timed out: TestCop"));
    mock.player_ready = true;

    // 3. Tracked NPC management, handle binding, anim cancellation, and deletion safety.
    TrainerTestAccess::seed_spawned_npc(trainer, mock.npc_a, "Alligator");
    TrainerTestAccess::seed_spawned_npc(trainer, mock.npc_b, "SWAT Officer");
    TrainerTestAccess::seed_spawned_npc(trainer, mock.npc_gone, "Vanished Ped");
    TrainerTestAccess::seed_spawned_npc(trainer, mock.partner_ped, "Partner");
    CHECK(TrainerTestAccess::spawned_npc_count(trainer) == 4u);

    const MenuPage npc0_page = trainer.build_page("npc_spawned_npc_0");
    CHECK(npc0_page.subtitle == "Alligator");
    {
        MenuI18n zh_npc;
        zh_npc.set_language("zh-CN");
        const auto check_page_zh = [&](const std::string& pid) {
            MenuPage page = trainer.build_page(pid);
            localize_menu_page(page, zh_npc);
            if (!page.subtitle.empty() && page.subtitle != "Alligator") {
                CHECK(std::any_of(page.subtitle.begin(), page.subtitle.end(),
                                  [](unsigned char c) { return c >= 0xE0u; }));
            }
            for (const auto& r : page.rows) {
                if (!r.description.empty()) {
                    CHECK(std::any_of(r.description.begin(), r.description.end(),
                                      [](unsigned char c) { return c >= 0xE0u; }));
                }
                if (!r.input_prompt.empty()) {
                    CHECK(std::any_of(r.input_prompt.begin(), r.input_prompt.end(),
                                      [](unsigned char c) { return c >= 0xE0u; }));
                }
            }
            return page;
        };
        const MenuPage z_list = check_page_zh("npc_spawned");
        CHECK(find_row(z_list, "删除所有已生成的 NPC") != nullptr);
        CHECK(find_row(z_list, "删除所有已生成的 NPC")->right_text == "全删");
        (void)check_page_zh("npc_spawned_npc_0");
        const MenuPage z_outfit = check_page_zh("npc_spawned_outfit_0");
        CHECK(!z_outfit.rows.empty());
        for (const auto& r : z_outfit.rows) {
            CHECK(r.label.find("卸载") == std::string::npos);
        }
        const MenuPage z_anim = check_page_zh("npc_spawned_anim_0");
        CHECK(find_row(z_anim, "自定义动画字典与片段") != nullptr);
        const MenuPage z_fav = check_page_zh("npc_spawned_anim_favorites_0");
        CHECK(find_row(z_fav, "暂无收藏") != nullptr);
        (void)check_page_zh("npc_spawned_anim_all_0");
        (void)check_page_zh("npc_spawned_anim_custom_0");
        const MenuPage z_zcd = check_page_zh("npc_spawned_anim_zcd_0_00000001");
        CHECK(find_row(z_zcd, "该动作片段字典已取消注册") != nullptr);
        const MenuPage z_inv = check_page_zh("npc_spawned_npc_99");
        CHECK(find_row(z_inv, "该 NPC 已不在追踪列表中") != nullptr);
        CHECK(find_row(z_inv, "该 NPC 已不在追踪列表中")->right_text == "无效");
    }
    const MenuRow* del0 = find_row(npc0_page, "Delete NPC");
    CHECK(del0 != nullptr && del0->on_activate);

    // Start custom anim on npc_a, then switch to curated preset -> cancels pending custom dict first.
    const MenuPage anim0_page = trainer.build_page("npc_spawned_anim_0");
    const MenuRow* set_dict = find_row(anim0_page, "Set Anim Dict (Name or 0xHEX)");
    const MenuRow* set_clip = find_row(anim0_page, "Set Anim Clip (Name or 0xHEX)");
    const MenuRow* play_custom = find_row(anim0_page, "Play Custom Dict + Clip");
    CHECK(set_dict && set_clip && play_custom);
    set_dict->on_text_submit("0x12345678");
    set_clip->on_text_submit("0x87654321");
    play_custom->on_activate();
    trainer.on_script_tick(0.016);
    CHECK(mock.request_anim_dict_calls == 1);
    CHECK(TrainerTestAccess::has_active_spawned_npc_anim(trainer));

    const MenuPage anim_all0 = trainer.build_page("npc_spawned_anim_all_0");
    CHECK(anim_all0.rows.size() >= 2u && anim_all0.rows[1].on_activate);
    anim_all0.rows[1].on_activate();
    trainer.on_script_tick(0.016);
    CHECK(mock.remove_anim_dict_calls == 1);
    CHECK(mock.play_scenario_calls == 1);
    CHECK(!TrainerTestAccess::has_active_spawned_npc_anim(trainer));

    // Re-arm custom anim on npc_a, then test failed DELETE_PED retains npc_a.
    play_custom->on_activate();
    trainer.on_script_tick(0.016);
    CHECK(TrainerTestAccess::has_active_spawned_npc_anim(trainer));
    mock.delete_should_succeed = false;
    toasts.clear();
    del0->on_activate();
    trainer.on_script_tick(0.016);
    CHECK(mock.delete_ped_calls == 1);
    CHECK(TrainerTestAccess::spawned_npc_count(trainer) == 4u);
    CHECK(has_toast("NPC deletion failed; NPC remains tracked"));
    CHECK(!TrainerTestAccess::has_active_spawned_npc_anim(trainer));

    // Now allow DELETE_PED to succeed -> removes npc_a; re-firing stale del0 MUST NOT touch npc_b!
    mock.delete_should_succeed = true;
    toasts.clear();
    del0->on_activate();
    trainer.on_script_tick(0.016);
    CHECK(TrainerTestAccess::spawned_npc_count(trainer) == 3u);
    CHECK(has_toast("Deleted NPC: Alligator"));

    toasts.clear();
    del0->on_activate(); // stale handle (was npc_a, slot 0 is now npc_b)
    trainer.on_script_tick(0.016);
    CHECK(TrainerTestAccess::spawned_npc_count(trainer) == 3u);
    CHECK(mock.npc_b_exists);
    CHECK(has_toast("Spawned NPC changed; select it again"));

    // 4. Shared outfit strip slot reservation & spawned NPC completion toast.
    TrainerTestAccess::seed_pending_npc_outfit_strip(
        trainer, mock.npc_b, 7u, 0xABCDu, 0x12u, "Hat");
    toasts.clear();
    trainer.remove_wardrobe_tag(0x5555u, "Hat");
    trainer.on_script_tick(0.016);
    CHECK(has_toast("Another outfit request is still pending"));
    CHECK(TrainerTestAccess::has_pending_outfit_strip(trainer));

    // Delete All must also wait while an NPC outfit strip is pending.
    const MenuPage spawned_list = trainer.build_page("npc_spawned");
    const MenuRow* del_all = find_row(spawned_list, "Delete All Spawned NPCs");
    CHECK(del_all != nullptr && del_all->on_activate);
    toasts.clear();
    del_all->on_activate();
    trainer.on_script_tick(0.016);
    CHECK(has_toast("Wait for the NPC outfit request to finish"));

    // Complete outfit strip -> notifies success and releases collection.
    mock.outfit_req_loaded = true;
    toasts.clear();
    trainer.on_script_tick(0.016);
    CHECK(mock.apply_outfit_calls == 1);
    CHECK(mock.release_coll_calls == 1);
    CHECK(!TrainerTestAccess::has_pending_outfit_strip(trainer));
    CHECK(has_toast("NPC outfit stripped: Hat"));

    // Delete All now deletes npc_b, prunes npc_gone, and skips protected partner_ped.
    toasts.clear();
    del_all->on_activate();
    trainer.on_script_tick(0.016);
    CHECK(!mock.npc_b_exists);
    CHECK(TrainerTestAccess::spawned_npc_count(trainer) == 1u); // only protected partner_ped remains
    CHECK(has_toast("Deleted 1 spawned NPC(s)"));

    // 5. delete_nearby_npc cancels spawned NPC animation and removes tracked entry.
    mock.npc_a_exists = true;
    TrainerTestAccess::seed_spawned_npc(trainer, mock.npc_a, "Alligator");
    NearbyPedEntry near_a{};
    near_a.handle = mock.npc_a;
    near_a.label = "Alligator";
    near_a.model_hash64 = 0x11223344ULL;
    TrainerTestAccess::seed_nearby_npcs(trainer, {near_a}, {{200, 200}});
    const MenuPage anim1_page = trainer.build_page("npc_spawned_anim_1");
    const MenuRow* play_custom1 = find_row(anim1_page, "Play Custom Dict + Clip");
    CHECK(play_custom1 != nullptr);
    play_custom1->on_activate();
    trainer.on_script_tick(0.016);
    CHECK(TrainerTestAccess::has_active_spawned_npc_anim(trainer));
    const int remove_before = mock.remove_anim_dict_calls;
    trainer.delete_nearby_npc(0u);
    trainer.on_script_tick(0.016);
    CHECK(!TrainerTestAccess::has_active_spawned_npc_anim(trainer));
    CHECK(mock.remove_anim_dict_calls == remove_before + 1);
    CHECK(TrainerTestAccess::spawned_npc_count(trainer) == 1u);

    // 6. Shutdown cleans tracked NPCs and reports no pinned async tasks.
    CHECK(!trainer.has_pinned_async_tasks());
    trainer.shutdown_restore();
    CHECK(TrainerTestAccess::spawned_npc_count(trainer) == 0u);
    trainer.detach_host();

    // 7. Top toast renders cleanly with both Telemetry and Perf HUDs enabled.
    MenuUi ui;
    MenuSettings ui_settings = ui.settings();
    ui_settings.show_telemetry_hud = true;
    ui_settings.show_perf_hud = true;
    ui.set_settings(ui_settings);
    ui.set_open(true);
    ui.set_page_builder([](const std::string& id) {
        MenuPage p{};
        p.id = id;
        p.subtitle = "TEST";
        MenuRow r{};
        r.kind = RowKind::Action;
        r.label = "Item";
        r.description = "Desc";
        p.rows.push_back(std::move(r));
        return p;
    });
    ImGuiContext* ctx = ImGui::CreateContext();
    ImGui::SetCurrentContext(ctx);
    ImGuiIO& io = ImGui::GetIO();
    io.DisplaySize = ImVec2(1920.0f, 1080.0f);
    unsigned char* pixels = nullptr;
    int w = 0, h = 0;
    io.Fonts->GetTexDataAsRGBA32(&pixels, &w, &h);
    ImGui::NewFrame();
    HudState hud{};
    hud.natives_ready = true;
    hud.fps = 60.0f;
    hud.save_warning = SaveWarning::disguised;
    hud.animal_hint = "This animal needs water";
    ui.render(ImGui::GetBackgroundDrawList(), 1920.0f, 1080.0f, nullptr, nullptr, nullptr, hud, 0.016f);
    ImGui::Render();
    CHECK(ImGui::GetDrawData() != nullptr);
    ImGui::DestroyContext(ctx);

    {
        std::error_code ec;
        std::filesystem::remove(cfg, ec);
        std::filesystem::remove(favs, ec);
    }
}

int run_hover_preview_tests();

void test_vehicle_standout_and_live_presets_454() {
    using namespace vise_menu;
    struct MockManagedU32Array {
        uint64_t vtable = 0u;
        uint32_t count = 0u;
        uint32_t capacity = 0u;
        uint32_t stride = sizeof(uint32_t);
        uint32_t pad0 = 0u;
        uint64_t pad1 = 0u;
        uint64_t pad2 = 0u;
        uint32_t items[8]{};
    };
    static_assert(offsetof(MockManagedU32Array, count) == 0x08u);
    static_assert(offsetof(MockManagedU32Array, capacity) == 0x0Cu);
    static_assert(offsetof(MockManagedU32Array, stride) == 0x10u);
    static_assert(offsetof(MockManagedU32Array, items) == 0x28u);

    struct PresetMockHost {
        vise::NativeHandle ped{0x1111u, 0x2222u};
        vise::NativeHandle veh{0x3333u, 0x4444u};
        uint64_t veh_model = natives::model_hash64("caracara4x4");
        MockManagedU32Array preset_array{};
        std::vector<std::pair<uint64_t, uint32_t>> applied_presets;
        std::vector<vise::NativeHandle> deleted_entities;
        int get_possible_calls = 0;

        static void VISE_CALL log_fn(void*, vise_log_level_t, vise_str_view_t) noexcept {}
        static vise_status_t VISE_CALL query_cap_fn(void*, vise_str_view_t name, int32_t* out) noexcept {
            if (!out) return VISE_ERR_INVALID_ARG;
            *out = (std::string_view(name.data, name.len) == "natives") ? 1 : 0;
            return VISE_OK;
        }
        static vise_status_t VISE_CALL invoke_fn(void* user, uint64_t hash, vise_native_ctx_v1* nc) noexcept {
            auto* st = static_cast<PresetMockHost*>(user);
            if (!st || !nc) return VISE_ERR_INVALID_ARG;
            nc->return_count = 0u;
            auto ret_u64 = [&](uint64_t v) { nc->returns[0] = v; nc->return_count = 1u; };
            auto ret_handle = [&](vise::NativeHandle h) {
                nc->returns[0] = h.lo;
                nc->returns[1] = h.hi;
                nc->return_count = 2u;
            };
            switch (hash) {
                case natives::hash::GET_PLAYER_PED:
                case natives::hash::PLAYER_PED_ID:
                    ret_handle(st->ped);
                    break;
                case natives::hash::DOES_ENTITY_EXIST:
                    ret_u64(1u);
                    break;
                case natives::hash::GET_VEHICLE_PED_IS_USING:
                    ret_handle(st->veh);
                    break;
                case natives::hash::GET_ENTITY_MODEL:
                    ret_u64(st->veh_model);
                    break;
                case natives::hash::GET_POSSIBLE_PRESETS_FOR_VEHICLE:
                    ++st->get_possible_calls;
                    if (nc->arg_count >= 3u) {
                        auto* out_buf = reinterpret_cast<uint64_t*>(static_cast<uintptr_t>(nc->args[2]));
                        if (out_buf) {
                            out_buf[0] = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(&st->preset_array));
                        }
                    }
                    break;
                case natives::hash::GET_VEHICLE_PRESET_MAKE_ITEM:
                    if (nc->arg_count >= 1u && static_cast<uint32_t>(nc->args[0]) == 0xCAFEBABEu) {
                        ret_u64(0x13579BDFu);
                    } else {
                        ret_u64(0u);
                    }
                    break;
                case natives::hash::APPLY_VEHICLE_PRESET_BY_HASH:
                    if (nc->arg_count >= 3u) {
                        st->applied_presets.emplace_back(nc->args[0], static_cast<uint32_t>(nc->args[2]));
                    }
                    break;
                case natives::hash::DELETE_ENTITY_DEFERRED:
                    if (nc->arg_count >= 2u) {
                        st->deleted_entities.push_back(vise::NativeHandle{nc->args[0], nc->args[1]});
                    }
                    break;
                default:
                    break;
            }
            return VISE_OK;
        }
    };

    PresetMockHost host{};
    host.preset_array.count = 3u;
    host.preset_array.capacity = 8u;
    host.preset_array.stride = sizeof(uint32_t);
    host.preset_array.items[0] = 0x1AF8E89Au; // known Caracara 4x4 #1
    host.preset_array.items[1] = 0xCAFEBABEu; // unlisted standout preset
    host.preset_array.items[2] = 0xCAFEBABEu; // duplicate to verify normalization

    auto find_row = [](const MenuPage& page, std::string_view label) -> const MenuRow* {
        for (const auto& r : page.rows) {
            if (r.label == label) return &r;
        }
        return nullptr;
    };

    vise_host_api_v1 api{};
    api.size = sizeof(api);
    api.abi_major = VISE_ABI_MAJOR;
    api.abi_minor = VISE_ABI_MINOR;
    api.ctx = &host;
    api.log = &PresetMockHost::log_fn;
    api.query_capability = &PresetMockHost::query_cap_fn;
    api.invoke_native = &PresetMockHost::invoke_fn;

    Trainer trainer;
    trainer.attach_host(&api);

    // 1. Recent spawns must preserve unlisted model:0xPresetHash entries.
    trainer.record_recent_vehicle_spawn("caracara4x4", "Vapid Caracara 4x4 [0xCAFEBABE]", 0xCAFEBABEu);
    {
        const MenuPage recent = trainer.build_page("veh_recent");
        const auto* custom_recent = find_row(recent, "Vapid Caracara 4x4 [0xCAFEBABE]");
        CHECK(custom_recent != nullptr);
        CHECK(custom_recent && custom_recent->hover_preview.variant == 0xCAFEBABEu);
        CHECK(custom_recent && custom_recent->description.find("caracara4x4:0xCAFEBABE") != std::string::npos);
    }

    // 2. Scan Current Vehicle Presets queries _GET_POSSIBLE_PRESETS_FOR_VEHICLE and scopes results.
    {
        const MenuPage before = trainer.build_page("veh_live_presets");
        const auto* scan_cur = find_row(before, "Scan Current Vehicle Presets");
        CHECK(scan_cur != nullptr && scan_cur->on_activate);
        scan_cur->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(host.get_possible_calls == 1);
    }

    // Default filter is Unlisted / Standout Presets Only = true -> only 0xCAFEBABE shown.
    {
        const MenuPage unlisted = trainer.build_page("veh_live_presets");
        CHECK(find_row(unlisted, "UNLISTED FOR Vapid Caracara 4x4 (1 / 2)") != nullptr);
        const auto* found_unlisted = find_row(unlisted, "Runtime Preset 0xCAFEBABE");
        CHECK(found_unlisted != nullptr && found_unlisted->right_text == "caracara4x4");
        CHECK(found_unlisted && found_unlisted->description.find("caracara4x4:0xCAFEBABE") != std::string::npos);
        CHECK(found_unlisted && found_unlisted->description.find("0x13579BDF") != std::string::npos);
        CHECK(find_row(unlisted, "Caracara 4x4 #1") == nullptr);

        // Verify zh-CN localization covers populated live-preset page cleanly.
        MenuI18n zh_i18n;
        zh_i18n.set_language("zh-CN");
        MenuPage localized = unlisted;
        localize_menu_page(localized, zh_i18n);
        const auto* zh_runtime = find_row(localized, "运行时预设 0xCAFEBABE");
        CHECK(zh_runtime != nullptr);
        CHECK(zh_runtime && zh_runtime->description.find("Make item") == std::string::npos);
        CHECK(zh_runtime && zh_runtime->description.find("部件项 0x13579BDF") != std::string::npos);
        for (const auto& row : localized.rows) {
            if (!row.description.empty()) {
                const bool has_utf8 = std::any_of(row.description.begin(), row.description.end(),
                                                  [](unsigned char c) { return c >= 0xE0u; });
                CHECK(has_utf8);
            }
        }

        // Activating the discovered unlisted preset dispatches APPLY_VEHICLE_PRESET_BY_HASH.
        found_unlisted->on_activate();
        trainer.on_script_tick(0.016);
        CHECK(host.applied_presets.size() == 1u);
        CHECK(host.applied_presets[0].first == host.veh.lo && host.applied_presets[0].second == 0xCAFEBABEu);

        // Disable unlisted-only filter -> both known factory preset and unlisted preset appear.
        const auto* toggle = find_row(unlisted, "Unlisted / Standout Presets Only");
        CHECK(toggle != nullptr && toggle->on_toggle);
        toggle->on_toggle(false);
    }

    {
        const MenuPage all = trainer.build_page("veh_live_presets");
        CHECK(find_row(all, "PRESETS FOR Vapid Caracara 4x4 (2 / 2)") != nullptr);
        const auto* known_row = find_row(all, "Caracara 4x4 #1");
        CHECK(known_row != nullptr && known_row->description.find("caracara4x4:0x1AF8E89A") != std::string::npos);
        CHECK(find_row(all, "Runtime Preset 0xCAFEBABE") != nullptr);

        // Apply Preset by 0xHash text input dispatches APPLY_VEHICLE_PRESET_BY_HASH directly.
        const auto* input = find_row(all, "Apply Preset by 0xHash (Current Vehicle)");
        CHECK(input != nullptr && input->on_text_submit);
        input->on_text_submit("0x1AF8E89A");
        trainer.on_script_tick(0.016);
        CHECK(host.applied_presets.size() == 2u);
        CHECK(host.applied_presets[1].first == host.veh.lo && host.applied_presets[1].second == 0x1AF8E89Au);
    }

    // 3. Spawner hierarchy: Category -> Model Submenu -> Stock (Row 0) / Preset (Row 1+),
    //    Left/Right starring on Submenu, bind_target_row_id forwarding, per-preset favorites,
    //    and own-kit vs other-kit preset application in advance_vehicle_spawn.
    {
        std::error_code ec;
        const auto tmp_favs = std::filesystem::temp_directory_path(ec) / L"vise_menu_preset_picker_favs.json";
        std::filesystem::remove(tmp_favs, ec);
        trainer.set_favorites_file_path(tmp_favs);
        (void)trainer.load_favorites();

        MenuUi ui;
        ui.set_page_builder([&trainer](const std::string& id) { return trainer.build_page(id); });
        ui.set_open(true);

        // Plain submenu without bind_target_row_id remains NotBindable.
        CHECK(!ui.begin_key_capture());
        CHECK(ui.run_row_by_id("main/vehicle_menu").status == RowRunOutcome::Status::NotBindable);

        // Navigate Main -> Vehicle Menu -> Vehicle Spawner -> Super -> Progen Emerus.
        auto nav_to_label = [&](std::string_view label) {
            for (int step = 0; step < 60; ++step) {
                if (const MenuRow* sel = ui.selected_row(); sel && sel->label == label) {
                    return true;
                }
                ui.nav_down();
            }
            return false;
        };
        CHECK(nav_to_label("Vehicle Menu"));
        ui.nav_select();
        CHECK(nav_to_label("Vehicle Spawner"));
        ui.nav_select();
        CHECK(nav_to_label("Super (8)"));
        ui.nav_select();
        CHECK(ui.current_menu_id() == "veh_cat_super");
        CHECK(ui.selected_row() != nullptr && ui.selected_row()->label == "Progen Emerus");
        CHECK(ui.selected_row()->kind == RowKind::Submenu);
        CHECK(!ui.selected_row()->starred);

        // Left/Right horizontal starring works directly on Model Submenu rows.
        ui.nav_right();
        CHECK(ui.selected_row() != nullptr && ui.selected_row()->starred);
        ui.nav_left();
        CHECK(ui.selected_row() != nullptr && !ui.selected_row()->starred);

        // Legacy/model Submenu row_id forwards key capture & run_row_by_id to veh_versions_<model>/stock.
        CHECK(ui.run_row_by_id("veh_cat_super/progen_emerus").status == RowRunOutcome::Status::Ran);
        // Legacy version-page stock row_id resolves to veh_versions_<model>/stock.
        const RowRunOutcome legacy_stock_run = ui.run_row_by_id("veh_versions_emerus/progen_emerus");
        CHECK(legacy_stock_run.status == RowRunOutcome::Status::Ran &&
              legacy_stock_run.label == "Progen Emerus");
        // Legacy removed same-category variant row_id resolves to veh_versions_<model>/<0xhex>.
        const RowRunOutcome legacy_variant_run = ui.run_row_by_id("veh_cat_super/pegassi_tempesta_wrapped_1");
        CHECK(legacy_variant_run.status == RowRunOutcome::Status::Ran &&
              legacy_variant_run.label == "Pegassi Tempesta (Wrapped 1)");
        // Control-pipe status queries resolve legacy aliases too and preserve the requested legacy row_id.
        {
            HudState status_hud{};
            ControlPipeRequest status_req{};
            status_req.cmd = ControlPipeCmd::Status;
            status_req.row_id = "veh_cat_super/pegassi_tempesta_wrapped_1";
            const std::string variant_status = execute_control_pipe_request(
                status_req, ui, trainer, status_hud, true, "\\\\.\\pipe\\VISE-Menu-Control");
            CHECK(variant_status.find("\"ok\":true") != std::string::npos);
            CHECK(variant_status.find("\"id\":\"veh_cat_super/pegassi_tempesta_wrapped_1\"") != std::string::npos);
            CHECK(variant_status.find("\"page\":\"veh_cat_super\"") != std::string::npos);
            CHECK(variant_status.find("\"kind\":\"action\"") != std::string::npos);
            CHECK(variant_status.find("\"bindable\":true") != std::string::npos);

            status_req.row_id = "veh_versions_emerus/progen_emerus";
            const std::string stock_status = execute_control_pipe_request(
                status_req, ui, trainer, status_hud, true, "\\\\.\\pipe\\VISE-Menu-Control");
            CHECK(stock_status.find("\"ok\":true") != std::string::npos);
            CHECK(stock_status.find("\"id\":\"veh_versions_emerus/progen_emerus\"") != std::string::npos);
            CHECK(stock_status.find("\"page\":\"veh_versions_emerus\"") != std::string::npos);
            CHECK(stock_status.find("\"kind\":\"action\"") != std::string::npos);
            CHECK(stock_status.find("\"bindable\":true") != std::string::npos);

            // Bindable model-submenu rows resolve bindable metadata, stock hotkey, and list_rows filter.
            CHECK(trainer.bind_row_key(
                      "veh_versions_emerus/stock", "Progen Emerus",
                      *parse_key_chord("Ctrl+F12")).verdict == RowBindVerdict::Ok);
            status_req.row_id = "veh_cat_super/progen_emerus";
            const std::string submenu_status = execute_control_pipe_request(
                status_req, ui, trainer, status_hud, true, "\\\\.\\pipe\\VISE-Menu-Control");
            CHECK(submenu_status.find("\"ok\":true") != std::string::npos);
            CHECK(submenu_status.find("\"id\":\"veh_cat_super/progen_emerus\"") != std::string::npos);
            CHECK(submenu_status.find("\"bindable\":true") != std::string::npos);
            CHECK(submenu_status.find("\"hotkey\":\"Ctrl+F12\"") != std::string::npos);

            ControlPipeRequest list_req{};
            list_req.cmd = ControlPipeCmd::ListRows;
            list_req.page = "veh_cat_super";
            list_req.bindable_only = true;
            const std::string bindable_list = execute_control_pipe_request(
                list_req, ui, trainer, status_hud, true, "\\\\.\\pipe\\VISE-Menu-Control");
            CHECK(bindable_list.find("\"id\":\"veh_cat_super/progen_emerus\"") != std::string::npos);
            CHECK(bindable_list.find("\"hotkey\":\"Ctrl+F12\"") != std::string::npos);
            CHECK(trainer.clear_row_key_binding("veh_versions_emerus/stock"));
        }
        // Saved profile bindings migrate category-page variants, category base models, and version-page stock rows.
        {
            const auto tmp_cfg = std::filesystem::temp_directory_path(ec) / L"vise_menu_legacy_bind_migrate.json";
            std::filesystem::remove(tmp_cfg, ec);
            Trainer seed_trainer{};
            seed_trainer.set_settings_file_path(tmp_cfg);
            (void)seed_trainer.load_settings();
            CHECK(seed_trainer.bind_row_key(
                      "veh_versions_emerus/progen_emerus", "Progen Emerus",
                      *parse_key_chord("Ctrl+F10")).verdict == RowBindVerdict::Ok);
            CHECK(seed_trainer.bind_row_key(
                      "veh_cat_super/pegassi_tempesta_wrapped_1", "Pegassi Tempesta (Wrapped 1)",
                      *parse_key_chord("Ctrl+F11")).verdict == RowBindVerdict::Ok);
            CHECK(seed_trainer.bind_row_key(
                      "veh_cat_super/pegassi_tempesta", "Pegassi Tempesta",
                      *parse_key_chord("Ctrl+F12")).verdict == RowBindVerdict::Ok);
            CHECK(std::filesystem::exists(tmp_cfg));

            Trainer migrate_trainer{};
            migrate_trainer.set_settings_file_path(tmp_cfg);
            (void)migrate_trainer.load_settings();
            const RowKeyBindingSet migrated = migrate_trainer.row_key_bindings();
            CHECK(migrated.items.size() == 3u);
            bool saw_stock = false;
            bool saw_var = false;
            bool saw_cat_model = false;
            for (const auto& item : migrated.items) {
                if (item.row_id == "veh_versions_emerus/stock") saw_stock = true;
                if (item.row_id.starts_with("veh_versions_tempesta/0x")) saw_var = true;
                if (item.row_id == "veh_versions_tempesta/stock") saw_cat_model = true;
            }
            CHECK(saw_stock && saw_var && saw_cat_model);
            std::filesystem::remove(tmp_cfg, ec);

            // Collision guard: when both legacy category-model and canonical stock bindings exist
            // (in either order), migration preserves both without dropping either binding.
            for (int order = 0; order < 2; ++order) {
                std::filesystem::remove(tmp_cfg, ec);
                Trainer col_seed{};
                col_seed.set_settings_file_path(tmp_cfg);
                (void)col_seed.load_settings();
                if (order == 0) {
                    CHECK(col_seed.bind_row_key("veh_cat_super/progen_emerus", "Progen Emerus",
                                                *parse_key_chord("Ctrl+F10")).verdict == RowBindVerdict::Ok);
                    CHECK(col_seed.bind_row_key("veh_versions_emerus/stock", "Progen Emerus",
                                                *parse_key_chord("Ctrl+F11")).verdict == RowBindVerdict::Ok);
                } else {
                    CHECK(col_seed.bind_row_key("veh_versions_emerus/stock", "Progen Emerus",
                                                *parse_key_chord("Ctrl+F11")).verdict == RowBindVerdict::Ok);
                    CHECK(col_seed.bind_row_key("veh_cat_super/progen_emerus", "Progen Emerus",
                                                *parse_key_chord("Ctrl+F10")).verdict == RowBindVerdict::Ok);
                }
                Trainer col_loaded{};
                col_loaded.set_settings_file_path(tmp_cfg);
                (void)col_loaded.load_settings();
                const RowKeyBindingSet kept = col_loaded.row_key_bindings();
                CHECK(kept.items.size() == 2u);
                bool has_cat = false;
                bool has_stk = false;
                for (const auto& item : kept.items) {
                    if (item.row_id == "veh_cat_super/progen_emerus" &&
                        item.chord == *parse_key_chord("Ctrl+F10")) has_cat = true;
                    if (item.row_id == "veh_versions_emerus/stock" &&
                        item.chord == *parse_key_chord("Ctrl+F11")) has_stk = true;
                }
                CHECK(has_cat && has_stk);
                std::filesystem::remove(tmp_cfg, ec);
            }
        }
        CHECK(ui.begin_key_capture());
        CHECK(ui.is_key_capture_active());
        ui.cancel_text_input();

        // Enter on Progen Emerus opens veh_versions_emerus with Row 0 = Stock highlighted immediately.
        ui.nav_select();
        CHECK(ui.current_menu_id() == "veh_versions_emerus");
        CHECK(ui.selected_index() == 0);
        CHECK(ui.selected_row() != nullptr && ui.selected_row()->right_text == "STOCK" &&
              ui.selected_row()->hover_preview.variant == 0u);
        ui.nav_down();
        CHECK(ui.selected_row() != nullptr && ui.selected_row()->hover_preview.variant != 0u &&
              ui.selected_row()->picture.badge != nullptr);

        // Headless zh-CN picture preview badge render:
        // - When 3D live_hover_previews is ON, generic "BASE MODEL" fallback 2D photo is suppressed on preset rows.
        // - When 3D live_hover_previews is OFF, "BASE MODEL" -> "基础车型预览" renders via FallbackGlyphProvider.
        // - Dedicated role photos (e.g. Police Lowline) use exact TTPF texture with badge == nullptr.
        {
            const auto lowline_page = trainer.build_page("veh_versions_lowline");
            const auto* pol_lowline = find_row(lowline_page, "Police Lowline 1");
            CHECK(pol_lowline != nullptr && pol_lowline->picture.key == 0x78C31B5EE1F4DBC4ULL &&
                  pol_lowline->picture.badge == nullptr);

            const std::string prev_lang = global_menu_i18n().language();
            MenuSettings s = ui.settings();
            s.language = "zh-CN";
            s.picture_previews = true;
            s.live_hover_previews = true;
            ui.set_settings(s);
            ImGuiContext* ctx = ImGui::CreateContext();
            ImGui::SetCurrentContext(ctx);
            ImGuiIO& io = ImGui::GetIO();
            io.DisplaySize = ImVec2(1920.0f, 1080.0f);
            unsigned char* px = nullptr;
            int w = 0, h = 0;
            io.Fonts->GetTexDataAsRGBA32(&px, &w, &h);
            io.Fonts->SetTexID(static_cast<ImTextureID>(1u));
            int badge_cjk = 0;
            FallbackGlyphProvider fb{};
            fb.ctx = &badge_cjk;
            fb.reference_size_px = 24.0f;
            fb.texture_id = 0xBEEFu;
            fb.lookup_glyph = [](void* c, std::uint32_t cp, FallbackGlyphMetrics& out) noexcept -> bool {
                if (cp >= 0x4E00u) ++(*static_cast<int*>(c));
                out.valid = true;
                out.advance_x = 18.0f;
                out.x1 = 18.0f;
                out.y1 = 18.0f;
                out.u1 = 1.0f;
                out.v1 = 1.0f;
                return true;
            };
            ui.set_fallback_glyph_provider(fb);
            ImGui::NewFrame();
            ImDrawList* dl = ImGui::GetBackgroundDrawList();
            ImFont* font = io.Fonts->Fonts[0];
            HudState hud{};
            int draw_calls_3d_on = 0;
            ui.render(dl, 1920.0f, 1080.0f, font, font, font, hud, 0.016f,
                      [&](const art::Picture&, float, float, float, float) { ++draw_calls_3d_on; return true; });
            CHECK(draw_calls_3d_on == 0);
            ImGui::EndFrame();

            badge_cjk = 0;
            s.live_hover_previews = false;
            ui.set_settings(s);
            ImGui::NewFrame();
            dl = ImGui::GetBackgroundDrawList();
            int draw_calls_3d_off = 0;
            float pic_x = 0.0f, pic_iy = 0.0f, pic_w = 0.0f, pic_h = 0.0f;
            ui.render(dl, 1920.0f, 1080.0f, font, font, font, hud, 0.016f,
                      [&](const art::Picture&, float px, float iy, float pw, float ph) {
                          ++draw_calls_3d_off;
                          pic_x = px;
                          pic_iy = iy;
                          pic_w = pw;
                          pic_h = ph;
                          return true;
                      });
            int badge_fallback_verts = 0;
            const ImTextureID fb_tex = static_cast<ImTextureID>(fb.texture_id);
            for (int ci = 0; ci < dl->CmdBuffer.Size; ++ci) {
                const ImDrawCmd& cmd = dl->CmdBuffer[ci];
                if (cmd.GetTexID() != fb_tex) continue;
                for (unsigned int ei = 0u; ei < cmd.ElemCount; ++ei) {
                    const ImDrawIdx idx = dl->IdxBuffer[static_cast<int>(cmd.IdxOffset + ei)];
                    const ImDrawVert& v = dl->VtxBuffer[static_cast<int>(cmd.VtxOffset) + static_cast<int>(idx)];
                    if (v.pos.x >= pic_x + pic_w * 0.5f && v.pos.x <= pic_x + pic_w &&
                        v.pos.y < pic_iy) {
                        ++badge_fallback_verts;
                    }
                }
            }
            CHECK(draw_calls_3d_off == 1 && pic_w > 0.0f && pic_h > 0.0f && badge_fallback_verts > 0);
            ImGui::EndFrame();
            ImGui::DestroyContext(ctx);
            s.language = prev_lang;
            s.live_hover_previews = true;
            ui.set_settings(s);
            (void)global_menu_i18n().set_language(prev_lang);
        }

        ui.nav_back();
        CHECK(ui.current_menu_id() == "veh_cat_super");

        // Per-preset favoriting (model:0xHEX): stars only that preset and exposes 1-click Action in Favorites.
        const MenuPage gauntlet_page = trainer.build_page("veh_versions_gauntlet4");
        const auto* devils_row = find_row(gauntlet_page, "Devil's Rope Gauntlet");
        CHECK(devils_row != nullptr && !devils_row->starred && devils_row->on_secondary);
        devils_row->on_secondary();

        const MenuPage gauntlet_after = trainer.build_page("veh_versions_gauntlet4");
        CHECK(!gauntlet_after.rows.empty() && !gauntlet_after.rows[0].starred);
        const auto* devils_after = find_row(gauntlet_after, "Devil's Rope Gauntlet");
        CHECK(devils_after != nullptr && devils_after->starred);

        const MenuPage fav_page = trainer.build_page("veh_favorites");
        const auto* fav_devils = find_row(fav_page, "Devil's Rope Gauntlet");
        CHECK(fav_devils != nullptr && fav_devils->kind == RowKind::Action &&
              fav_devils->hover_preview.variant == 0xD6B5257Bu && fav_devils->on_secondary);
        const MenuPage veh_top = trainer.build_page("vehicle");
        const auto* quick_top = find_row(veh_top, "Quick-Spawn Top Favorite");
        CHECK(quick_top != nullptr && quick_top->right_text == "Devil's Rope Gauntlet");

        fav_devils->on_secondary();
        CHECK(find_row(trainer.build_page("veh_favorites"), "Devil's Rope Gauntlet") == nullptr);

        // Own-kit vs other-kit preset handling in advance_vehicle_spawn:
        // Own-kit (0x1AF8E89A) dispatches APPLY_VEHICLE_PRESET_BY_HASH; other-kit (0x2F56BEA2 Alpha Bison) skips it.
        host.applied_presets.clear();
        CHECK(!factory::is_other_kit_preset(0x1AF8E89Au));
        TrainerTestAccess::seed_spawn_result_with_preset(
            trainer, host.ped, host.veh, "caracara4x4", "Caracara 4x4 #1", 0x1AF8E89Au);
        trainer.on_script_tick(0.016);
        trainer.on_script_tick(0.15);
        CHECK(host.applied_presets.size() == 1u && host.applied_presets[0].second == 0x1AF8E89Au);
        CHECK(!trainer.recent_vehicle_spawns().empty() &&
              trainer.recent_vehicle_spawns()[0].factory_preset == 0x1AF8E89Au);

        host.applied_presets.clear();
        CHECK(factory::is_other_kit_preset(0x2F56BEA2u));
        CHECK(factory::is_other_kit_preset_for_model("bison1800", 0x2F56BEA2u));
        CHECK(!factory::is_other_kit_preset_for_model("emerus", 0x2F56BEA2u));
        const uint64_t saved_veh_model = host.veh_model;
        host.veh_model = natives::model_hash64("bison1800");
        TrainerTestAccess::seed_spawn_result_with_preset(
            trainer, host.ped, host.veh, "bison1800", "Alpha Bison", 0x2F56BEA2u);
        trainer.on_script_tick(0.016);
        trainer.on_script_tick(0.15);
        CHECK(host.applied_presets.empty());
        CHECK(!trainer.recent_vehicle_spawns().empty() &&
              trainer.recent_vehicle_spawns()[0].model == "bison1800" &&
              trainer.recent_vehicle_spawns()[0].factory_preset == 0x2F56BEA2u);

        // If a preset-created entity returns a mismatched model, Trainer must delete
        // the mismatched entity and abort without recording it into recent spawns.
        TrainerTestAccess::clear_recent_vehicle_spawns(trainer);
        CHECK(trainer.recent_vehicle_spawns().empty());
        host.deleted_entities.clear();
        host.veh_model = natives::model_hash64("emerus");
        TrainerTestAccess::seed_spawn_result_with_preset(
            trainer, host.ped, host.veh, "bison1800", "Alpha Bison", 0x2F56BEA2u);
        trainer.on_script_tick(0.016);
        trainer.on_script_tick(0.15);
        CHECK(trainer.recent_vehicle_spawns().empty());
        CHECK(host.deleted_entities.size() == 1u &&
              host.deleted_entities[0].lo == host.veh.lo &&
              host.deleted_entities[0].hi == host.veh.hi);
        host.veh_model = saved_veh_model;

        std::filesystem::remove(tmp_favs, ec);
    }
}

void test_dynamic_ext_binds_and_control_pipe_e2e() {
    using namespace vise_menu;

    // 1. Dynamic C++ plugin & Luau JSON extension rows: stable IDs, rebind in Settings -> Key Bindings,
    //    closed-menu hotkey dispatch, and menu_ext 1.3 toggle-state lookup.
    std::error_code ec;
    const auto temp_dir = std::filesystem::temp_directory_path(ec) / "vise_menu_219_e2e_test";
    std::filesystem::remove_all(temp_dir, ec);
    std::filesystem::create_directories(temp_dir, ec);
    const auto cfg_path = temp_dir / "vise-menu-settings.json";
    const auto menu_json = temp_dir / "custom_menu.json";
    const auto cmd_json = temp_dir / "custom_menu_cmd.json";

    PluginMenuRegistry reg{};
    reg.set_json_bridge_paths(menu_json, cmd_json);

    vise_menu_ext_handle_t sub_h = 0u, act_h = 0u, tog_h = 0u;
    int cpp_action_runs = 0;
    bool cpp_toggle_state = false;
    CHECK(reg.register_submenu("drift_mod", "Drift Physics", "Custom drift tuning", &sub_h) == VISE_OK);
    CHECK(reg.register_action("drift_mod", "Kick Tail", "Lateral impulse",
                              [&]() { ++cpp_action_runs; }, &act_h) == VISE_OK);
    CHECK(reg.register_toggle("drift_mod", "Drift Smoke", "Tire smoke toggle", false,
                              [&](bool v) { cpp_toggle_state = v; }, &tog_h) == VISE_OK);

    {
        std::ofstream ofs(menu_json, std::ios::binary | std::ios::trunc);
        ofs << "{\n"
            << "  \"menus\": [\n"
            << "    {\n"
            << "      \"id\": \"luau_chaos\",\n"
            << "      \"title\": \"Luau Chaos\",\n"
            << "      \"items\": [\n"
            << "        {\"type\": \"action\", \"id\": \"meteor_rain\", \"label\": \"Meteor Rain\"},\n"
            << "        {\"type\": \"toggle\", \"id\": \"rainbow_sky\", \"label\": \"Rainbow Sky\", \"value\": false}\n"
            << "      ]\n"
            << "    }\n"
            << "  ]\n"
            << "}\n";
    }
    CHECK(reg.sync_json_bridge(true));

    Trainer trainer{};
    trainer.set_extension_registry(&reg);
    trainer.set_settings_file_path(cfg_path);
    (void)trainer.load_settings();
    // Opt-in local control pipe is strictly disabled by default.
    CHECK(!trainer.menu_settings().control_pipe_enabled);

    MenuUi ui{};
    ui.set_page_builder([&](const std::string& pid) { return trainer.build_page(pid); });

    // Stable IDs on dynamic extension rows survive C++ set_label() renames.
    const auto drift_smoke_before = ui.find_row_by_id("ext_drift_mod/drift_smoke");
    CHECK(drift_smoke_before.has_value() && drift_smoke_before->kind == RowKind::Toggle);
    CHECK(reg.set_label(tog_h, "Drift Smoke [ACTIVE]") == VISE_OK);
    const auto drift_smoke_after = ui.find_row_by_id("ext_drift_mod/drift_smoke");
    CHECK(drift_smoke_after.has_value() && drift_smoke_after->label == "Drift Smoke [ACTIVE]");
    CHECK(ui.find_row_by_id("ext_luau_chaos/meteor_rain").has_value());
    CHECK(ui.find_row_by_id("ext_luau_chaos/rainbow_sky").has_value());
    // Unknown page fallback must NOT match rows from "main".
    CHECK(!ui.find_row_by_id("nonexistent_page/self_menu").has_value());
    CHECK(!ui.build_page_snapshot("nonexistent_page").has_value());

    // Bind dynamic C++ and Luau rows, persist, and rebind from Settings -> Key Bindings via Ctrl+K.
    CHECK(trainer.bind_row_key("ext_drift_mod/drift_smoke", "Drift Smoke",
                               *parse_key_chord("Ctrl+Shift+F10")).verdict == RowBindVerdict::Ok);
    CHECK(trainer.bind_row_key("ext_luau_chaos/meteor_rain", "Meteor Rain",
                               *parse_key_chord("Alt+F11")).verdict == RowBindVerdict::Ok);
    trainer.set_row_key_bindings_enabled(true);

    ui.set_open(true);
    ui.set_page_builder([&](const std::string& pid) {
        if (pid == "main") {
            return trainer.build_page("settings_key_bindings");
        }
        return trainer.build_page(pid);
    });
    ui.reset_to_root();
    bool found_drift_bind = false;
    for (int step = 0; step < 12; ++step) {
        if (ui.selected_row() != nullptr &&
            ui.selected_row()->bind_target_row_id == "ext_drift_mod/drift_smoke") {
            found_drift_bind = true;
            break;
        }
        ui.nav_down();
    }
    CHECK(found_drift_bind);
    if (found_drift_bind) {
        std::array<bool, 256> keys{};
        auto down = [&](int vk) { return vk > 0 && vk < 256 && keys[static_cast<std::size_t>(vk)]; };
        keys[kRowBindVkControl] = true;
        keys['K'] = true;
        (void)ui.poll_row_binding_keys(down);
        CHECK(ui.is_key_capture_active());
        keys = {};
        (void)ui.poll_row_binding_keys(down); // Armed
        keys[kRowBindVkControl] = true;
        keys[0x7B] = true; // Ctrl+F12
        const KeyCaptureResult cap = ui.poll_row_binding_keys(down);
        CHECK(cap.event == KeyCaptureEvent::Bound);
        CHECK(cap.row_id == "ext_drift_mod/drift_smoke");
        CHECK(cap.chord == *parse_key_chord("Ctrl+F12"));
        CHECK(trainer.bind_row_key(cap.row_id, cap.label, cap.chord).verdict == RowBindVerdict::Ok);
        keys = {};
        (void)ui.poll_row_binding_keys(down); // Drain
        CHECK(!ui.is_key_capture_active());
    }

    // Restore normal builder & close menu; fire both bound extension rows while menu is closed.
    ui.set_page_builder([&](const std::string& pid) { return trainer.build_page(pid); });
    ui.reset_to_root();
    ui.set_open(false);
    {
        const RowKeyBindingSet active_binds = trainer.row_key_bindings();
        RowBindingPoller poller{};
        RowBindingFireContext fctx{};
        fctx.enabled = active_binds.enabled;
        fctx.foreground = true;
        fctx.menu_open = false;
        fctx.text_prompt_open = false;
        fctx.natives_ready = true;
        std::array<bool, 256> keys{};
        auto down = [&](int vk) { return vk > 0 && vk < 256 && keys[static_cast<std::size_t>(vk)]; };

        keys[kRowBindVkControl] = true;
        keys[0x7B] = true; // Ctrl+F12 -> ext_drift_mod/drift_smoke
        const auto res1 = poller.poll(active_binds.items, fctx, down);
        CHECK(res1.fired.size() == 1u);
        if (res1.fired.size() == 1u) {
            const auto out = ui.run_row_by_id(active_binds.items[res1.fired[0]].row_id);
            CHECK(out.status == RowRunOutcome::Status::Ran && out.toggle_state && cpp_toggle_state);
        }

        keys = {};
        (void)poller.poll(active_binds.items, fctx, down);
        keys[kRowBindVkMenu] = true;
        keys[0x7A] = true; // Alt+F11 -> ext_luau_chaos/meteor_rain
        const auto res2 = poller.poll(active_binds.items, fctx, down);
        CHECK(res2.fired.size() == 1u);
        if (res2.fired.size() == 1u) {
            const auto out = ui.run_row_by_id(active_binds.items[res2.fired[0]].row_id);
            CHECK(out.status == RowRunOutcome::Status::Ran);
            CHECK(std::filesystem::exists(cmd_json, ec));
        }
    }

    // Verify Trainer::get_row_toggle_state (menu_ext 1.3 helper).
    bool tog_val = false;
    CHECK(trainer.get_row_toggle_state("ext_drift_mod/drift_smoke", tog_val) == VISE_OK && tog_val);
    CHECK(trainer.get_row_toggle_state("self/god_mode", tog_val) == VISE_OK && !tog_val);
    CHECK(trainer.get_row_toggle_state("ext_drift_mod/kick_tail", tog_val) == VISE_ERR_NOT_FOUND);
    CHECK(trainer.get_row_toggle_state("nonexistent/row", tog_val) == VISE_ERR_NOT_FOUND);

    // 2. Win32 Local Control Pipe DACL security & fail-closed checks.
    {
        LocalPipeSecurityDescriptor failed_sd{};
        std::string fail_err;
        CHECK(!build_local_user_pipe_sd(failed_sd, &fail_err, /*simulate_advapi_failure=*/true));
        CHECK(failed_sd.sd == nullptr && !fail_err.empty());

        LocalPipeSecurityDescriptor live_sd{};
        std::string ok_err;
        CHECK(build_local_user_pipe_sd(live_sd, &ok_err, false));
        CHECK(live_sd.sd != nullptr && ok_err.empty());
        if (live_sd.sd != nullptr) {
            HMODULE advapi = ::LoadLibraryW(L"advapi32.dll");
            CHECK(advapi != nullptr);
            if (advapi != nullptr) {
                using GetSdControlFn = BOOL(WINAPI*)(PSECURITY_DESCRIPTOR, PSECURITY_DESCRIPTOR_CONTROL, LPDWORD);
                using GetSdDaclFn = BOOL(WINAPI*)(PSECURITY_DESCRIPTOR, LPBOOL, PACL*, LPBOOL);
                using GetAclInfoFn = BOOL(WINAPI*)(PACL, LPVOID, DWORD, ACL_INFORMATION_CLASS);
                using GetAceFn = BOOL(WINAPI*)(PACL, DWORD, LPVOID*);
                using OpenProcTokFn = BOOL(WINAPI*)(HANDLE, DWORD, PHANDLE);
                using GetTokInfoFn = BOOL(WINAPI*)(HANDLE, TOKEN_INFORMATION_CLASS, LPVOID, DWORD, PDWORD);
                using EqualSidFn = BOOL(WINAPI*)(PSID, PSID);
                const auto pGetCtrl = reinterpret_cast<GetSdControlFn>(::GetProcAddress(advapi, "GetSecurityDescriptorControl"));
                const auto pGetDacl = reinterpret_cast<GetSdDaclFn>(::GetProcAddress(advapi, "GetSecurityDescriptorDacl"));
                const auto pGetAclInfo = reinterpret_cast<GetAclInfoFn>(::GetProcAddress(advapi, "GetAclInformation"));
                const auto pGetAce = reinterpret_cast<GetAceFn>(::GetProcAddress(advapi, "GetAce"));
                const auto pOpenTok = reinterpret_cast<OpenProcTokFn>(::GetProcAddress(advapi, "OpenProcessToken"));
                const auto pGetTok = reinterpret_cast<GetTokInfoFn>(::GetProcAddress(advapi, "GetTokenInformation"));
                const auto pEqualSid = reinterpret_cast<EqualSidFn>(::GetProcAddress(advapi, "EqualSid"));
                CHECK(pGetCtrl && pGetDacl && pGetAclInfo && pGetAce && pOpenTok && pGetTok && pEqualSid);
                if (pGetCtrl && pGetDacl && pGetAclInfo && pGetAce && pOpenTok && pGetTok && pEqualSid) {
                    SECURITY_DESCRIPTOR_CONTROL ctrl = 0u;
                    DWORD rev = 0u;
                    CHECK(pGetCtrl(live_sd.sd, &ctrl, &rev) != 0);
                    CHECK((ctrl & SE_DACL_PROTECTED) != 0);

                    BOOL dacl_present = FALSE;
                    BOOL dacl_defaulted = TRUE;
                    PACL dacl = nullptr;
                    CHECK(pGetDacl(live_sd.sd, &dacl_present, &dacl, &dacl_defaulted) != 0);
                    CHECK(dacl_present && !dacl_defaulted && dacl != nullptr);

                    ACL_SIZE_INFORMATION acl_info{};
                    CHECK(pGetAclInfo(dacl, &acl_info, sizeof(acl_info), AclSizeInformation) != 0);
                    CHECK(acl_info.AceCount == 1u);

                    LPVOID raw_ace = nullptr;
                    CHECK(pGetAce(dacl, 0u, &raw_ace) != 0 && raw_ace != nullptr);
                    const auto* ace = static_cast<const ACCESS_ALLOWED_ACE*>(raw_ace);
                    CHECK(ace->Header.AceType == ACCESS_ALLOWED_ACE_TYPE);

                    HANDLE tok = nullptr;
                    CHECK(pOpenTok(::GetCurrentProcess(), TOKEN_QUERY, &tok) != 0 && tok != nullptr);
                    DWORD sz = 0u;
                    (void)pGetTok(tok, TokenUser, nullptr, 0u, &sz);
                    std::vector<std::uint8_t> tbuf(sz, 0u);
                    CHECK(pGetTok(tok, TokenUser, tbuf.data(), sz, &sz) != 0);
                    const auto* user = reinterpret_cast<const TOKEN_USER*>(tbuf.data());
                    CHECK(pEqualSid(const_cast<DWORD*>(&ace->SidStart), user->User.Sid) != 0);
                    ::CloseHandle(tok);
                }
                ::FreeLibrary(advapi);
            }
        }
    }

    // 3. Real Win32 Named Pipe end-to-end round-trip + negative regressions + anti-squatting + teardown.
    {
        MenuControlPipeServer server{};
        CHECK(!server.is_running());
        CHECK(!server.start(L"C:\\temp\\bad"));
        CHECK(!server.start(L"\\\\other-host\\pipe\\VISE-Menu-Control"));

        const std::wstring test_pipe =
            L"\\\\.\\pipe\\VISE-Menu-Control-Test-" + std::to_wstring(::GetCurrentProcessId());
        CHECK(server.start(test_pipe));
        CHECK(server.is_running());

        MenuControlPipeServer squatter{};
        CHECK(!squatter.start(test_pipe));
        CHECK(!squatter.is_running());

        std::atomic<bool> pump_stop{false};
        HudState hud{};
        hud.natives_ready = true;
        hud.script_tick_status = ScriptTickStatus::Live;
        std::thread tick_pump([&]() {
            while (!pump_stop.load(std::memory_order_acquire)) {
                (void)server.dispatcher().drain_pending([&](const ControlPipeRequest& r) {
                    return execute_control_pipe_request(r, ui, trainer, hud, true, server.pipe_name_utf8());
                });
                std::this_thread::sleep_for(std::chrono::milliseconds(1));
            }
        });

        auto send_line = [](HANDLE h, std::string_view line, std::string& out_reply) -> bool {
            out_reply.clear();
            DWORD written = 0u;
            if (!::WriteFile(h, line.data(), static_cast<DWORD>(line.size()), &written, nullptr) ||
                written != line.size()) {
                return false;
            }
            char ch = '\0';
            DWORD got = 0u;
            while (out_reply.size() < kMaxPipeResponseBytes) {
                if (!::ReadFile(h, &ch, 1u, &got, nullptr) || got == 0u) {
                    return !out_reply.empty();
                }
                if (ch == '\n') {
                    return true;
                }
                if (ch != '\r') {
                    out_reply.push_back(ch);
                }
            }
            return false;
        };

        auto open_client = [&]() -> HANDLE {
            for (int attempt = 0; attempt < 50; ++attempt) {
                HANDLE h = ::CreateFileW(test_pipe.c_str(), GENERIC_READ | GENERIC_WRITE, 0u,
                                         nullptr, OPEN_EXISTING, 0u, nullptr);
                if (h != INVALID_HANDLE_VALUE) {
                    return h;
                }
                ::Sleep(10u);
            }
            return INVALID_HANDLE_VALUE;
        };

        HANDLE client = open_client();
        CHECK(client != INVALID_HANDLE_VALUE);
        if (client != INVALID_HANDLE_VALUE) {
            std::string reply;
            CHECK(send_line(client, "{\"cmd\":\"ping\"}\n", reply));
            CHECK(reply.find("\"ok\":true") != std::string::npos &&
                  reply.find("\"cmd\":\"ping\"") != std::string::npos);

            CHECK(send_line(client, "{\"cmd\":\"status\"}\n", reply));
            CHECK(reply.find("\"ok\":true") != std::string::npos &&
                  reply.find("\"binds_enabled\":true") != std::string::npos &&
                  reply.find("\"god_mode\":false") != std::string::npos);

            CHECK(send_line(client, "{\"cmd\":\"list_binds\"}\n", reply));
            CHECK(reply.find("ext_drift_mod/drift_smoke") != std::string::npos &&
                  reply.find("Ctrl+F12") != std::string::npos);

            CHECK(send_line(client, "{\"cmd\":\"list_rows\",\"page\":\"ext_drift_mod\"}\n", reply));
            CHECK(reply.find("ext_drift_mod/kick_tail") != std::string::npos &&
                  reply.find("ext_drift_mod/drift_smoke") != std::string::npos);

            CHECK(send_line(client, "{\"cmd\":\"list_rows\",\"page\":\"ext_luau_chaos\"}\n", reply));
            CHECK(reply.find("ext_luau_chaos/meteor_rain") != std::string::npos &&
                  reply.find("ext_luau_chaos/rainbow_sky") != std::string::npos);

            const int before_runs = cpp_action_runs;
            CHECK(send_line(client, "{\"cmd\":\"invoke\",\"row_id\":\"ext_drift_mod/kick_tail\"}\n", reply));
            CHECK(reply.find("\"ok\":true") != std::string::npos && cpp_action_runs == before_runs + 1);

            CHECK(send_line(client, "{\"cmd\":\"toggle\",\"row_id\":\"ext_drift_mod/drift_smoke\",\"value\":true}\n", reply));
            CHECK(reply.find("\"ok\":true") != std::string::npos &&
                  reply.find("\"value\":true") != std::string::npos &&
                  reply.find("\"changed\":false") != std::string::npos);

            CHECK(send_line(client, "{\"cmd\":\"toggle\",\"row_id\":\"ext_drift_mod/drift_smoke\",\"value\":false}\n", reply));
            CHECK(reply.find("\"ok\":true") != std::string::npos &&
                  reply.find("\"value\":false") != std::string::npos &&
                  reply.find("\"changed\":true") != std::string::npos && !cpp_toggle_state);

            CHECK(!ui.is_open());
            CHECK(send_line(client, "{\"cmd\":\"toggle\"}\n", reply));
            CHECK(reply.find("\"menu_open\":true") != std::string::npos && ui.is_open());
            CHECK(send_line(client, "{\"cmd\":\"toggle\",\"value\":false}\n", reply));
            CHECK(reply.find("\"menu_open\":false") != std::string::npos && !ui.is_open());

            CHECK(send_line(client, "{malformed json\n", reply));
            CHECK(reply.find("\"ok\":false") != std::string::npos &&
                  reply.find("\"error\":\"malformed_json\"") != std::string::npos);

            CHECK(send_line(client, "{\"cmd\":\"exec\",\"row_id\":\"self/god_mode\"}\n", reply));
            CHECK(reply.find("\"error\":\"unknown_command\"") != std::string::npos);

            CHECK(send_line(client, "{\"cmd\":\"invoke\",\"row_id\":\"main/vehicle_menu\"}\n", reply));
            CHECK(reply.find("\"error\":\"not_bindable\"") != std::string::npos);

            CHECK(send_line(client, "{\"cmd\":\"toggle\",\"row_id\":\"ext_drift_mod/kick_tail\"}\n", reply));
            CHECK(reply.find("\"error\":\"not_a_toggle\"") != std::string::npos);

            CHECK(send_line(client, "{\"cmd\":\"list_rows\",\"page\":\"no_such_page\"}\n", reply));
            CHECK(reply.find("\"error\":\"page_not_found\"") != std::string::npos);

            // Default list_rows (omitted page) scans core + extension pages with offset/bindable filtering.
            CHECK(send_line(client, "{\"cmd\":\"list_rows\",\"bindable_only\":true,\"limit\":10,\"offset\":2}\n", reply));
            CHECK(reply.find("\"ok\":true") != std::string::npos &&
                  reply.find("\"offset\":2") != std::string::npos &&
                  reply.find("\"bindable\":false") == std::string::npos &&
                  reply.size() <= kMaxPipeResponseBytes);

            // page == "all" builds every discovered page at most once and stays bounded.
            CHECK(send_line(client, "{\"cmd\":\"list_rows\",\"page\":\"all\",\"limit\":50}\n", reply));
            CHECK(reply.find("\"ok\":true") != std::string::npos &&
                  reply.find("\"truncated\":true") != std::string::npos &&
                  reply.size() <= kMaxPipeResponseBytes);

            // Oversized request (> 6000 bytes with trailing '\n') emits ONE request_too_large and disconnects.
            const std::string huge_nl = "{\"cmd\":\"ping\",\"junk\":\"" +
                                        std::string(6400u, 'X') + "\"}\n";
            CHECK(send_line(client, huge_nl, reply));
            CHECK(reply.find("\"ok\":false") != std::string::npos &&
                  reply.find("\"error\":\"request_too_large\"") != std::string::npos);
            char eof_ch = '\0';
            DWORD eof_got = 0u;
            CHECK(!::ReadFile(client, &eof_ch, 1u, &eof_got, nullptr) || eof_got == 0u);
            ::CloseHandle(client);
        }

        // Oversized request (> 4096 bytes with NO '\n') must emit ONE request_too_large and disconnect immediately.
        HANDLE client_no_nl = open_client();
        CHECK(client_no_nl != INVALID_HANDLE_VALUE);
        if (client_no_nl != INVALID_HANDLE_VALUE) {
            const std::string huge_no_nl(kMaxPipeRequestBytes + 1024u, 'A');
            std::string reply;
            CHECK(send_line(client_no_nl, huge_no_nl, reply));
            CHECK(reply.find("\"ok\":false") != std::string::npos &&
                  reply.find("\"error\":\"request_too_large\"") != std::string::npos);
            char eof_ch = '\0';
            DWORD eof_got = 0u;
            CHECK(!::ReadFile(client_no_nl, &eof_ch, 1u, &eof_got, nullptr) || eof_got == 0u);
            ::CloseHandle(client_no_nl);
        }

        HANDLE client2 = open_client();
        CHECK(client2 != INVALID_HANDLE_VALUE);
        if (client2 != INVALID_HANDLE_VALUE) {
            std::string reply;
            CHECK(send_line(client2, "{\"cmd\":\"ping\"}\n", reply));
            CHECK(reply.find("\"ok\":true") != std::string::npos);
            ::CloseHandle(client2);
        }

        server.stop();
        CHECK(!server.is_running());

        HANDLE after_stop = ::CreateFileW(test_pipe.c_str(), GENERIC_READ | GENERIC_WRITE, 0u,
                                          nullptr, OPEN_EXISTING, 0u, nullptr);
        CHECK(after_stop == INVALID_HANDLE_VALUE);
        if (after_stop != INVALID_HANDLE_VALUE) {
            ::CloseHandle(after_stop);
        }

        // Verify clean OFF -> ON restart on the same pipe name and graceful final stop.
        CHECK(server.start(test_pipe));
        CHECK(server.is_running());
        HANDLE client3 = open_client();
        CHECK(client3 != INVALID_HANDLE_VALUE);
        if (client3 != INVALID_HANDLE_VALUE) {
            std::string reply;
            CHECK(send_line(client3, "{\"cmd\":\"ping\"}\n", reply));
            CHECK(reply.find("\"ok\":true") != std::string::npos);
            ::CloseHandle(client3);
        }
        server.stop();
        pump_stop.store(true, std::memory_order_release);
        tick_pump.join();
        CHECK(!server.is_running());
    }

    std::filesystem::remove_all(temp_dir, ec);
}

int main() {
    // No PE at this address. The runtime must use Core's patched image directly.
    constexpr uintptr_t host_base = 0x170000000ull;
    vise_menu::scarlett::set_host_target_image(host_base, 188571648u, 0x6AF783D4u);
    CHECK(vise_menu::scarlett::game_image_base() == host_base);
    vise_menu::scarlett::clear_host_target_image();

    g_failures += run_hover_preview_tests();
    test_save_protection_warning();
    test_save_warning_settings_row();
    test_training_and_sandbox_pages();
    test_core_stats_attribute_routes();
    test_menu_audit_fixes();
    test_open_request();
    test_open_close_and_settings();
    test_navigation_wraparound_and_section_headers();
    test_submenu_push_pop_and_memory();
    test_horizontal_controls_and_callbacks();
    test_float_slider_range_edges();
    test_reset_to_root();
    test_toast_expiry_and_headless_render();
    test_banner_render_vertices();
    test_breadcrumb_scrollbar_and_feedback_events();
    test_telemetry_hud_and_themes();
    test_gamepad_navigation_and_combos();
    test_vehicle_favorites_search_and_presets();
    test_verified_vehicle_catalog_329();
    test_verified_leonida_landmarks();
    test_luau_script_manager();
    test_verified_explosion_catalog_59();
    test_protagonist_hashes_and_wave2_constants();
    test_wave2_trainer_submenu_builders();
    test_invoker_frame_memo();
    test_1021_native_abi_fixes();
    test_menu_settings_and_bookmarks();
    test_criminal_profile_lock_persists();
    test_paints_rpm_hazards_light_groups_and_plates();
    test_overlay_visibility_and_panel_bounds();
    test_interactive_catalog_search_filter();
    test_loadout_presets_json_and_edge_cases();
    test_verified_paints_cosmetics_and_pre_swap_ux();
    test_round2_zones_vehicle_bodyguards_and_luau();
    test_plugin_menu_registry_and_json_bridge();
    test_ui_scale_persistence_clamping_and_rendering();
    test_font_scale_setting();
    test_wave4_freecam_favorites_reset_and_timescale();
    test_wave5_kits_atmosphere_compass_and_opacity();
    test_wave6_bookmarks_fun_and_input_suppression();
    test_wave7_objects_models_wardrobe_and_text_input();
    test_noclip_safety_and_protagonist_reselect();
    test_wave8_opt_in_hotkeys_and_ped_quick_picks();
    test_wave9_firstperson_clear_area_and_weapon_loadouts();
    test_wave10_blips_firstperson_hotkey_and_npc_inspector();
    test_wave11_carry_telekinesis_footer_hint_and_shutdown_audit();
    test_wave12_wardrobe_lucia_strip_and_retry();
    test_milestone15_persistence_io_and_longarm_sync();
    test_vehicle_cannon_spawn_and_abi();
    test_vehicle_cannon_preload_controls_and_dev_telemetry();
    test_vehicle_cannon_wake_ring_cooldown_and_pool();
    test_script_thread_banner();
    test_fast_run_scripted_multiplier();
    test_world_poi_and_scenario_catalogs();
    test_toggle_keys_do_not_collide();
    test_menu_font_density_matches_painted_size();
    test_menu_layout_scales_with_ui_scale_and_resolution();
    test_handling_submenu_and_i18n_ui_rendering();
    test_vehicle_handling_and_spawn_options();
    test_story_flow_page_gate_and_pass();
    test_playstation_hints_and_controller_diagnostics();
    test_row_key_bindings_menu_ui();
    test_pause_without_script_ticks();
    test_pause_quit_row_registration_and_toggle();
    test_world_chaos_menu();
    test_world_chaos_longarm_and_ammo_fixes();
    test_npc_spawner_lifecycle_and_safety();
    test_vehicle_standout_and_live_presets_454();
    test_dynamic_ext_binds_and_control_pipe_e2e();

    if (g_failures != 0) {
        std::fprintf(stderr, "vise_menu_ui_tests FAILED (%d assertion failure(s))\n", g_failures);
        return 1;
    }

    std::puts("vise_menu_ui_tests PASS");
    return 0;
}
