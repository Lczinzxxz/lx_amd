#pragma once

// The game's own watchdog. A thread of the game checks once a second that the
// game is still moving on; after 30 checks in a row without progress it ends
// the process on purpose by writing to address 0 (on 1.0.2.1 the write sits
// at game_scarlett_master.exe+0x23CF683, and crash reports show an access
// violation writing 0x0 there). Anything that holds the game for half a
// minute trips it: a debugger stopped at a breakpoint in a plugin, a slow
// synchronous load inside a tick, a deadlock.
//
// Bit 0 of one byte in the game's data is the game's own request for that
// thread to stop: the thread reads it on every pass and returns when it is
// set, and the game's shutdown code sets it the same way. The profile names
// that byte through code patterns (hooks.game_watchdog.locate, see
// vise/profile.hpp), and VISE sets the bit only when vise.ini asks for it
// (stop_game_watchdog = true). There is no way back: once the thread has
// returned, a real hang stays hung until the game is closed.

#include <cstdint>
#include <string_view>

namespace vise::core {

// The step of hooks.game_watchdog.locate that gives the byte.
inline constexpr std::string_view game_watchdog_locate_step = "quit_flag";

// Sets bit 0 of the byte at `flag` and leaves its other bits, under the fault
// guard. Returns false when `flag` is null or the write faulted.
bool stop_game_watchdog(std::uint8_t* flag) noexcept;

} // namespace vise::core
