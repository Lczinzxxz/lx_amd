#pragma once

#include <string_view>

namespace vise_menu {

inline constexpr double kDevOutfitPollIntervalSec = 0.5;
inline constexpr double kDevStateDemandWindowSec = 5.0;

[[nodiscard]] inline bool is_wardrobe_menu_page(std::string_view page_id) noexcept {
    return page_id.starts_with("wardrobe");
}

[[nodiscard]] inline bool should_poll_dev_outfit_state(bool ped_valid,
                                                       bool image_ready,
                                                       bool dev_watch_active,
                                                       bool wardrobe_activity,
                                                       bool menu_open,
                                                       std::string_view open_page,
                                                       bool event_sig_changed,
                                                       double timer_sec) noexcept {
    if (!ped_valid || !image_ready) {
        return false;
    }
    const bool needed = dev_watch_active || wardrobe_activity ||
                        (menu_open && is_wardrobe_menu_page(open_page));
    if (!needed) {
        return false;
    }
    return event_sig_changed || timer_sec >= kDevOutfitPollIntervalSec;
}

[[nodiscard]] inline bool should_poll_mission_replay_page(bool menu_open,
                                                          std::string_view open_page,
                                                          bool stream_active) noexcept {
    if (stream_active) {
        return true;
    }
    if (!menu_open) {
        return false;
    }
    return open_page == "world" || open_page == "world_missions" ||
           open_page.starts_with("mission_detail_");
}

[[nodiscard]] inline bool should_refresh_menu_diagnostics(bool menu_open) noexcept {
    return menu_open;
}

} // namespace vise_menu
