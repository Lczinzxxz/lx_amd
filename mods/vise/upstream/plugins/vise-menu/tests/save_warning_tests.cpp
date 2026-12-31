#include "menu_settings.hpp"
#include "save_protection.hpp"

#include <cmath>
#include <cstdio>
#include <filesystem>
#include <string>
#include <string_view>

namespace {

int g_failures = 0;

void check(bool cond, const char* expr, int line) {
    if (!cond) {
        std::fprintf(stderr, "[FAIL] save_warning_tests.cpp:%d: %s\n", line, expr);
        ++g_failures;
    }
}

#define CHECK(expr) check(static_cast<bool>(expr), #expr, __LINE__)

bool almost_eq(double a, double b) noexcept {
    return std::fabs(a - b) <= 1e-9;
}

struct ScopedTempDir {
    std::filesystem::path path;
    explicit ScopedTempDir(std::string_view suffix) {
        std::error_code ec;
        path = std::filesystem::temp_directory_path(ec) / ("vise_save_warning_" + std::string(suffix));
        std::filesystem::remove_all(path, ec);
        std::filesystem::create_directories(path, ec);
    }
    ~ScopedTempDir() {
        std::error_code ec;
        std::filesystem::remove_all(path, ec);
    }
};

using vise_menu::SaveWarning;
using vise_menu::SaveWarningMode;

vise_menu::SaveWarningBannerView banner_of(const vise_menu::SaveWarningBannerClock& clock,
                                            SaveWarning protection,
                                            SaveWarningMode mode,
                                            bool freecam_hud_hidden) {
    return vise_menu::resolve_save_warning_banner(
        protection, mode, clock.remaining_sec(), freecam_hud_hidden);
}

void test_protection_is_independent_of_the_banner() {
    vise_menu::SaveProtection protection;
    protection.observe(false, 4);
    protection.observe(true, 4);
    CHECK(protection.disguised());
    CHECK(protection.warning() == SaveWarning::disguised);

    vise_menu::SaveWarningBannerClock clock;
    clock.note_model_swap();
    clock.advance(protection.warning(), 0.0);
    clock.advance(protection.warning(), vise_menu::kSaveWarningTemporarySeconds);

    const auto hidden = banner_of(clock, protection.warning(), SaveWarningMode::Off, false);
    CHECK(hidden.warning == SaveWarning::none);
    CHECK(protection.disguised());
    CHECK(protection.warning() == SaveWarning::disguised);

    protection.observe(true, 9);
    CHECK(protection.warning() == SaveWarning::save_submitted);
    const auto still_off = banner_of(clock, protection.warning(), SaveWarningMode::Off, false);
    CHECK(still_off.warning == SaveWarning::none);
    CHECK(protection.warning() == SaveWarning::save_submitted);
    CHECK(protection.disguised());

    protection.observe(false, 9);
    CHECK(protection.warning() == SaveWarning::none);
    CHECK(!protection.disguised());
}

void test_temporary_timer_fade_and_reswap() {
    CHECK(vise_menu::kSaveWarningTemporarySeconds == 8.0);
    CHECK(vise_menu::kSaveWarningFadeSeconds == 0.45);

    vise_menu::SaveWarningBannerClock clock;
    clock.note_model_swap();
    clock.advance(SaveWarning::disguised, 0.0);
    auto shown = banner_of(clock, SaveWarning::disguised, SaveWarningMode::Temporary, false);
    CHECK(shown.warning == SaveWarning::disguised);
    CHECK(almost_eq(shown.opacity_sec, 8.0));
    CHECK(shown.opacity_sec > vise_menu::kSaveWarningFadeSeconds);

    clock.advance(SaveWarning::disguised, 7.75);
    shown = banner_of(clock, SaveWarning::disguised, SaveWarningMode::Temporary, false);
    CHECK(shown.warning == SaveWarning::disguised);
    CHECK(almost_eq(shown.opacity_sec, 0.25));
    CHECK(shown.opacity_sec > 0.0);
    CHECK(shown.opacity_sec < vise_menu::kSaveWarningFadeSeconds);

    // A save landing while disguised changes the text, not the timer.
    const double before_submit = clock.remaining_sec();
    clock.advance(SaveWarning::save_submitted, 0.0);
    CHECK(almost_eq(clock.remaining_sec(), before_submit));
    shown = banner_of(clock, SaveWarning::save_submitted, SaveWarningMode::Temporary, false);
    CHECK(shown.warning == SaveWarning::save_submitted);

    clock.advance(SaveWarning::save_submitted, 0.25);
    shown = banner_of(clock, SaveWarning::save_submitted, SaveWarningMode::Temporary, false);
    CHECK(shown.warning == SaveWarning::none);
    CHECK(almost_eq(clock.remaining_sec(), 0.0));
    CHECK(clock.episode_active());

    // Junk dt must not rewind or skip on its own.
    clock.note_model_swap();
    clock.advance(SaveWarning::disguised, 0.0);
    clock.advance(SaveWarning::disguised, -4.0);
    clock.advance(SaveWarning::disguised, std::nan(""));
    CHECK(almost_eq(clock.remaining_sec(), 8.0));

    // Re-swap while still disguised restarts the window.
    clock.advance(SaveWarning::disguised, 8.0);
    CHECK(banner_of(clock, SaveWarning::disguised, SaveWarningMode::Temporary, false).warning ==
          SaveWarning::none);
    clock.note_model_swap();
    clock.advance(SaveWarning::disguised, 0.0);
    shown = banner_of(clock, SaveWarning::disguised, SaveWarningMode::Temporary, false);
    CHECK(shown.warning == SaveWarning::disguised);
    CHECK(almost_eq(shown.opacity_sec, 8.0));

    // Restore clears it, and the next swap shows a full window again.
    clock.advance(SaveWarning::disguised, 3.0);
    clock.note_restore();
    clock.advance(SaveWarning::none, 1.0);
    CHECK(!clock.episode_active());
    CHECK(almost_eq(clock.remaining_sec(), 0.0));
    CHECK(banner_of(clock, SaveWarning::none, SaveWarningMode::Temporary, false).warning == SaveWarning::none);
    clock.note_model_swap();
    clock.advance(SaveWarning::disguised, 0.0);
    shown = banner_of(clock, SaveWarning::disguised, SaveWarningMode::Temporary, false);
    CHECK(shown.warning == SaveWarning::disguised);
    CHECK(almost_eq(shown.opacity_sec, 8.0));
}

void test_always_and_off() {
    vise_menu::SaveWarningBannerClock clock;
    clock.note_model_swap();
    clock.advance(SaveWarning::disguised, 0.0);
    clock.advance(SaveWarning::disguised, 8.0);

    const auto always = banner_of(clock, SaveWarning::disguised, SaveWarningMode::Always, false);
    CHECK(always.warning == SaveWarning::disguised);
    CHECK(almost_eq(always.opacity_sec, 1.0));

    const auto submitted = vise_menu::resolve_save_warning_banner(
        SaveWarning::save_submitted, SaveWarningMode::Always, 0.0, false);
    CHECK(submitted.warning == SaveWarning::save_submitted);
    CHECK(almost_eq(submitted.opacity_sec, 1.0));

    const auto off = banner_of(clock, SaveWarning::disguised, SaveWarningMode::Off, false);
    CHECK(off.warning == SaveWarning::none);
    CHECK(almost_eq(off.opacity_sec, 0.0));

    const auto off_fresh = vise_menu::resolve_save_warning_banner(
        SaveWarning::save_submitted, SaveWarningMode::Off, 8.0, false);
    CHECK(off_fresh.warning == SaveWarning::none);

    CHECK(vise_menu::resolve_save_warning_banner(
              SaveWarning::none, SaveWarningMode::Always, 8.0, false)
              .warning == SaveWarning::none);
}

void test_freecam_hud_hide_suppresses_every_mode() {
    CHECK(!vise_menu::freecam_photo_hud_hides_save_warning(false, false, false));
    CHECK(!vise_menu::freecam_photo_hud_hides_save_warning(true, false, false));
    CHECK(!vise_menu::freecam_photo_hud_hides_save_warning(false, true, false));
    CHECK(vise_menu::freecam_photo_hud_hides_save_warning(true, true, false));
    CHECK(vise_menu::freecam_photo_hud_hides_save_warning(false, false, true));
    CHECK(vise_menu::freecam_photo_hud_hides_save_warning(true, true, true));

    vise_menu::SaveWarningBannerClock clock;
    clock.note_model_swap();
    clock.advance(SaveWarning::disguised, 0.0);
    const double remaining_before = clock.remaining_sec();

    const bool hidden = vise_menu::freecam_photo_hud_hides_save_warning(true, true, false);
    const auto always = banner_of(clock, SaveWarning::disguised, SaveWarningMode::Always, hidden);
    CHECK(always.warning == SaveWarning::none);
    const auto temporary = banner_of(clock, SaveWarning::disguised, SaveWarningMode::Temporary, hidden);
    CHECK(temporary.warning == SaveWarning::none);
    const auto submitted = vise_menu::resolve_save_warning_banner(
        SaveWarning::save_submitted, SaveWarningMode::Always, 1.0, true);
    CHECK(submitted.warning == SaveWarning::none);

    // Hiding the banner does not burn the Temporary window by itself.
    CHECK(almost_eq(clock.remaining_sec(), remaining_before));
    const auto back = banner_of(clock, SaveWarning::disguised, SaveWarningMode::Always, false);
    CHECK(back.warning == SaveWarning::disguised);
    const auto temporary_back = banner_of(clock, SaveWarning::disguised, SaveWarningMode::Temporary, false);
    CHECK(temporary_back.warning == SaveWarning::disguised);
    CHECK(almost_eq(temporary_back.opacity_sec, 8.0));
}

void test_settings_json_round_trip() {
    using vise_menu::MenuProfileData;
    using vise_menu::MenuSettings;
    using vise_menu::MenuSettingsStore;
    using vise_menu::sanitize_menu_settings;

    CHECK(MenuSettings{}.save_warning_mode == SaveWarningMode::Temporary);
    CHECK(std::string_view(vise_menu::save_warning_mode_label(SaveWarningMode::Temporary)) == "Temporary");
    CHECK(std::string_view(vise_menu::save_warning_mode_label(SaveWarningMode::Always)) == "Always");
    CHECK(std::string_view(vise_menu::save_warning_mode_label(SaveWarningMode::Off)) == "Off");
    CHECK(vise_menu::save_warning_mode_index(SaveWarningMode::Temporary) == 0);
    CHECK(vise_menu::save_warning_mode_index(SaveWarningMode::Always) == 1);
    CHECK(vise_menu::save_warning_mode_index(SaveWarningMode::Off) == 2);
    CHECK(vise_menu::save_warning_mode_from_text(" ALWAYS ") == SaveWarningMode::Always);
    CHECK(vise_menu::save_warning_mode_from_text("off") == SaveWarningMode::Off);
    CHECK(vise_menu::save_warning_mode_from_text("nope") == SaveWarningMode::Temporary);

    MenuSettings dirty{};
    dirty.save_warning_mode = static_cast<SaveWarningMode>(9);
    CHECK(sanitize_menu_settings(dirty).save_warning_mode == SaveWarningMode::Temporary);
    dirty.save_warning_mode = SaveWarningMode::Off;
    CHECK(sanitize_menu_settings(dirty).save_warning_mode == SaveWarningMode::Off);

    MenuProfileData legacy{};
    CHECK(MenuSettingsStore::parse_json(
        "{\"version\":1,\"ui\":{\"theme\":2},\"tuning\":{\"save_protection\":true}}", legacy));
    CHECK(legacy.ui.save_warning_mode == SaveWarningMode::Temporary);
    CHECK(legacy.prefs.save_protection);
    CHECK(legacy.ui.theme == 2);

    MenuProfileData numeric{};
    CHECK(MenuSettingsStore::parse_json("{\"version\":1,\"ui\":{\"save_warning_mode\":1}}", numeric));
    CHECK(numeric.ui.save_warning_mode == SaveWarningMode::Always);
    CHECK(MenuSettingsStore::parse_json("{\"version\":1,\"ui\":{\"save_warning_mode\":2}}", numeric));
    CHECK(numeric.ui.save_warning_mode == SaveWarningMode::Off);
    CHECK(MenuSettingsStore::parse_json("{\"version\":1,\"ui\":{\"save_warning_mode\":99}}", numeric));
    CHECK(numeric.ui.save_warning_mode == SaveWarningMode::Temporary);
    CHECK(MenuSettingsStore::parse_json(
        "{\"version\":1,\"ui\":{\"save_warning_mode\":\"  Off  \"}}", numeric));
    CHECK(numeric.ui.save_warning_mode == SaveWarningMode::Off);

    ScopedTempDir tmp("json");
    MenuSettingsStore store(tmp.path / "vise-menu-settings.json");
    MenuProfileData profile{};
    profile.ui.save_warning_mode = SaveWarningMode::Off;
    profile.ui.theme = 3;
    profile.prefs.save_protection = false;
    profile.prefs.godmode = true;
    store.set_data(profile);

    const std::string json = store.serialize_json();
    CHECK(json.find("\"save_warning_mode\": \"Off\"") != std::string::npos);
    CHECK(json.find("\"save_protection\": false") != std::string::npos);

    MenuProfileData parsed{};
    CHECK(MenuSettingsStore::parse_json(json, parsed));
    CHECK(parsed.ui.save_warning_mode == SaveWarningMode::Off);
    CHECK(!parsed.prefs.save_protection);
    CHECK(parsed.prefs.godmode);
    CHECK(parsed.ui.theme == 3);

    CHECK(store.save());
    MenuSettingsStore loaded(tmp.path / "vise-menu-settings.json");
    CHECK(loaded.load());
    CHECK(loaded.data().ui.save_warning_mode == SaveWarningMode::Off);
    CHECK(!loaded.data().prefs.save_protection);

    profile.ui.save_warning_mode = SaveWarningMode::Always;
    profile.prefs.save_protection = true;
    store.set_data(profile);
    CHECK(store.save());
    CHECK(loaded.load());
    CHECK(loaded.data().ui.save_warning_mode == SaveWarningMode::Always);
    CHECK(loaded.data().prefs.save_protection);

    profile.ui.save_warning_mode = SaveWarningMode::Temporary;
    store.set_data(profile);
    MenuProfileData temporary{};
    CHECK(MenuSettingsStore::parse_json(store.serialize_json(), temporary));
    CHECK(temporary.ui.save_warning_mode == SaveWarningMode::Temporary);
    CHECK(temporary.prefs.save_protection);
}

} // namespace

int main() {
    test_protection_is_independent_of_the_banner();
    test_temporary_timer_fade_and_reswap();
    test_always_and_off();
    test_freecam_hud_hide_suppresses_every_mode();
    test_settings_json_round_trip();
    if (g_failures != 0) {
        std::fprintf(stderr, "%d save-warning check(s) failed\n", g_failures);
        return 1;
    }
    std::printf("save_warning_tests ok\n");
    return 0;
}
