#pragma once
// The pause menu's own mission commands (skip this stage, restart the stage, restart the mission, quit it), sent
// through the game's UI event dispatcher as choosing them in the pause menu would. Ported from yasmani-menu by kaazyxx
// (GPL-3.0, src/crates/yasmani-rt/src/engine.rs mission_ui_action), whose addresses and values come from chiev-vi
// (src/games/gta6/vi_menyoo.h, GPL-3.0). Build 1.0.2.1 only: the build and the function's first bytes are checked
// before it is called, and the call runs under SEH.
#include <windows.h>

#include <cstdint>
#include <cstring>

#include "game.hpp"

namespace missions {

enum Command { SKIP_STAGE = 0, RESTART_STAGE = 1, RESTART_MISSION = 2, QUIT_MISSION = 3 };

namespace detail {
constexpr uint32_t kStamp = 1794606036u;
constexpr uint64_t kDispatchRva = 0x01B96760, kUiEventManagerRva = 0x074FC240;
constexpr uint32_t kPauseChannel = 0x01C46AD2, kItemSelected = 0xB841988C;
constexpr uint32_t kItems[4] = {0xB0D1F534, 0x1BA4EF77, 0x686063B4, 0xC9738CD6};
inline const uint8_t kPrologue[24] = {0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53,
                                      0x48, 0x81, 0xEC, 0x78, 0x01, 0x00, 0x00, 0xC5, 0x78, 0x29, 0x84, 0x24};
struct alignas(16) Payload { uint32_t v[6]; };
using DispatchFn = uint8_t(__fastcall*)(uint64_t manager, uint32_t channel, const Payload* payload);

inline bool readable(uint64_t p, size_t n) {
    if (p < 0x10000 || p + n < p) return false;
    MEMORY_BASIC_INFORMATION mi;
    for (uint64_t q = p & ~0xFFFull; q < p + n; q += 0x1000)
        if (!VirtualQuery(reinterpret_cast<void*>(q), &mi, sizeof(mi)) || mi.State != MEM_COMMIT ||
            (mi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) || !(mi.Protect & 0xEE))
            return false;
    return true;
}
inline bool plausible(uint64_t p) { return p >= 0x10000 && p < 0x7FFFFFFF0000ull && !(p & 7); }

// The game's base when it is build 1.0.2.1 and the dispatcher is where that build has it; 0 otherwise.
inline uint64_t base() {
    static int state = 0;  // 0 unchecked, 1 ok, -1 not
    static uint64_t b = 0;
    if (state) return state > 0 ? b : 0;
    state = -1;
    b = reinterpret_cast<uint64_t>(getGameBase());
    if (!readable(b, 0x400)) return 0;
    const uint32_t pe = *reinterpret_cast<const uint32_t*>(b + 0x3C);
    if (pe < 0x40 || pe > 0x1000 || *reinterpret_cast<const uint32_t*>(b + pe + 8) != kStamp) return 0;
    if (!readable(b + kDispatchRva, sizeof kPrologue) || memcmp(reinterpret_cast<const void*>(b + kDispatchRva), kPrologue, sizeof kPrologue))
        return 0;
    state = 1;
    return b;
}

inline int guardedDispatch(uint64_t fn, uint64_t manager, const Payload* p) {
    __try {
        return reinterpret_cast<DispatchFn>(fn)(manager, kPauseChannel, p) ? 1 : 0;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return -1;
    }
}
}  // namespace detail

// 1: the game took it (it acts only while a mission runs), 0: it refused, -1: not this game version.
inline int command(Command c) {
    using namespace detail;
    const uint64_t b = base();
    if (!b || c < 0 || c > 3 || !readable(b + kUiEventManagerRva, 8)) return -1;
    const uint64_t manager = *reinterpret_cast<const uint64_t*>(b + kUiEventManagerRva);
    if (!plausible(manager)) return -1;
    const Payload p{{kItemSelected, 0, kItems[c], 0, 0, 0}};
    return guardedDispatch(b + kDispatchRva, manager, &p);
}

}  // namespace missions
