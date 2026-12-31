#include <vise/game_watchdog.hpp>

#include <vise/fault_guard.hpp>

#include <atomic>

namespace vise::core {

namespace {

void set_quit_bit_thunk(void* user)
{
    // Atomic read-modify-write preserves concurrent updates to bits 1..7 and
    // publishes bit 0 cleanly to the watchdog thread.
    auto* flag = static_cast<std::uint8_t*>(user);
    std::atomic_ref<std::uint8_t>(*flag).fetch_or(std::uint8_t{1u}, std::memory_order_acq_rel);
}

} // namespace

bool stop_game_watchdog(std::uint8_t* flag) noexcept
{
    if (flag == nullptr)
        return false;
    return !invoke_guarded(set_quit_bit_thunk, flag).faulted;
}

} // namespace vise::core
