#include "script_stand_in.hpp"

#include <cstring>

namespace {
using vise::port::ScriptStandIn;
using Turn = ScriptStandIn::Turn;

constexpr uintptr_t kElected = 0x100u, kRare = 0x200u, kSteady = 0x300u;

// One frame: the elected script (found or not), one that runs each fifth frame and one that runs in each.
// Answers which script did the work, 0 for none, ~0 for more than one.
struct Game {
    ScriptStandIn s;
    uint32_t frame = 1000u;
    bool elected_found = false, steady_found = true, steady_runs = true, elected_runs = true;

    uintptr_t step()
    {
        ++frame;
        uintptr_t did = 0u;
        const auto work = [&did](uintptr_t script) { did = did ? ~uintptr_t{0} : script; };
        const auto turn = [&](uintptr_t script, bool found) {
            if (s.any(frame, script, [found] { return found; }))
                work(script);
        };
        if (elected_runs) {
            turn(kElected, elected_found);
            if (s.elected(frame, elected_found) == Turn::run)
                work(kElected);
        }
        if (s.active() && frame % 5u == 0u)
            turn(kRare, true);
        if (s.active() && steady_runs)
            turn(kSteady, steady_found);
        return did;
    }
};

const char* check_found_is_left_alone()
{
    Game g;
    g.elected_found = true;
    for (int i = 0; i < 300; ++i)
        if (g.step() != kElected || g.s.active())
            return "the elected script did not do the work alone";
    return nullptr;
}

const char* check_never_found_gets_steadiest()
{
    Game g;
    int waited = 0;
    while (g.step() == 0u)
        if (++waited > 40)
            return "nothing stands in";
    for (int i = 0; i < 300; ++i)
        if (g.step() != kSteady)
            return "not each frame's work was done once, in the steadiest script";
    return nullptr;
}

const char* check_short_wait_returns()
{
    Game g;
    for (int i = 0; i < 10; ++i)
        if (g.step() != 0u)
            return "work was done in a script too early";
    g.elected_found = true;
    if (g.step() != kElected || g.s.active())
        return "did not return to the elected script";
    return nullptr;
}

const char* check_keeps_stand_in()
{
    Game g;
    for (int i = 0; i < 60; ++i)
        g.step();
    g.elected_found = true;
    for (int i = 0; i < 300; ++i)
        if (g.step() != kSteady)
            return "left a stand-in that still runs";
    return nullptr;
}

const char* replaced(bool ends, bool then_found)
{
    Game g;
    for (int i = 0; i < 60; ++i)
        g.step();
    (ends ? g.steady_runs : g.steady_found) = false;
    g.elected_found = then_found;
    uintptr_t last = 0u;
    for (int i = 0; i < 200; ++i)
        if (const uintptr_t did = g.step())
            last = did;
    return last == (then_found ? kElected : kRare) ? nullptr : "the lost stand-in was not replaced";
}
}

extern "C" const char* vise_script_stand_in_test(const char* name)
{
    const auto is = [name](const char* s) { return std::strcmp(name, s) == 0; };
    if (is("found_is_left_alone")) return check_found_is_left_alone();
    if (is("never_found_gets_steadiest")) return check_never_found_gets_steadiest();
    if (is("short_wait_returns")) return check_short_wait_returns();
    if (is("keeps_stand_in")) return check_keeps_stand_in();
    if (is("ended_replaced")) return replaced(true, false);
    if (is("ended_back_to_elected")) return replaced(true, true);
    if (is("not_found_any_more_replaced")) return replaced(false, false);
    return "unknown test";
}
