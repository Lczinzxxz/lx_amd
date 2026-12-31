#include "pause_hold.hpp"

#include <cstring>

namespace {
using vise::port::PauseHold;

const char* check_play_is_not_held()
{
    PauseHold h;
    for (int32_t t = 0; t < 1000; t += 16)
        if (h.update(false, t))
            return "held during play";
    return nullptr;
}

const char* check_still_timer_alone_is_not_held()
{
    PauseHold h;
    for (int i = 0; i < 100; ++i)
        if (h.update(false, 5000))
            return "a timer that stands still without the menu held the scripts";
    return nullptr;
}

const char* check_menu_holds()
{
    PauseHold h;
    (void)h.update(false, 5000);
    for (int i = 0; i < 100; ++i)
        if (!h.update(true, 5016))
            return "a tick got through while the menu was open";
    // The menu alone is enough: the timer may move on for a frame while it opens.
    return h.update(true, 5032) ? nullptr : "a moving timer ended the hold under the open menu";
}

const char* check_hidden_menu_page_holds()
{
    PauseHold h;
    (void)h.update(true, 5000);
    for (int i = 0; i < 100; ++i)
        if (!h.update(false, 5000))
            return "a page that hides the menu ended the hold";
    return nullptr;
}

const char* check_resume_ends_at_once()
{
    PauseHold h;
    (void)h.update(true, 5000);
    (void)h.update(false, 5000);
    if (h.update(false, 5016))
        return "still held after the game went on";
    return h.update(false, 5016) ? "held again without the menu" : nullptr;
}

const char* check_loaded_save_ends_it()
{
    PauseHold h;
    (void)h.update(true, 900000);
    return h.update(false, 1200) ? "still held in a loaded save, whose timer went back" : nullptr;
}
}

extern "C" const char* vise_pause_hold_test(const char* name)
{
    const auto is = [name](const char* s) { return std::strcmp(name, s) == 0; };
    if (is("play_is_not_held")) return check_play_is_not_held();
    if (is("still_timer_alone_is_not_held")) return check_still_timer_alone_is_not_held();
    if (is("menu_holds")) return check_menu_holds();
    if (is("hidden_menu_page_holds")) return check_hidden_menu_page_holds();
    if (is("resume_ends_at_once")) return check_resume_ends_at_once();
    if (is("loaded_save_ends_it")) return check_loaded_save_ends_it();
    return "unknown test";
}
