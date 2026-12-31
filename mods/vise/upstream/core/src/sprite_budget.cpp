#include <vise/sprite_budget.hpp>

#include <atomic>
#include <mutex>

namespace vise::core {
namespace {

struct State {
    std::atomic<uint32_t> frame{0u};
    std::atomic<uint32_t> current{0u};
    std::atomic<uint32_t> peak{0u};
    std::atomic<uint32_t> other{0u};
    std::atomic<uint32_t> seen{0u};
    std::atomic<SpriteBudgetLog> log{nullptr};
};

State& state() noexcept
{
    static State s;
    return s;
}

} // namespace

void sprite_budget_note(uint64_t hash) noexcept
{
    if (hash == kScriptSpriteUvHash)
        state().current.fetch_add(1u, std::memory_order_relaxed);
    else if (hash == kDrawSpriteUvHash || hash == kDrawSpriteArxUvHash)
        state().other.fetch_add(1u, std::memory_order_relaxed);
}

void sprite_budget_set_log(SpriteBudgetLog log) noexcept
{
    state().log.store(log, std::memory_order_release);
}

void sprite_budget_reset_for_tests() noexcept
{
    auto& s = state();
    s.frame.store(0u, std::memory_order_relaxed);
    s.current.store(0u, std::memory_order_relaxed);
    s.peak.store(0u, std::memory_order_relaxed);
    s.other.store(0u, std::memory_order_relaxed);
    s.seen.store(0u, std::memory_order_relaxed);
    s.log.store(nullptr, std::memory_order_relaxed);
}

void sprite_budget_roll(uint32_t frame) noexcept
{
    auto& s = state();
    if (s.seen.load(std::memory_order_relaxed) != 0u &&
        s.frame.load(std::memory_order_relaxed) == frame)
        return;

    const uint32_t current = s.current.load(std::memory_order_relaxed);
    if (SpriteBudgetLog log = s.log.load(std::memory_order_acquire)) {
        if (current >= kSpriteBudgetCap)
            log(current, 1);
        else if (current >= kSpriteBudgetWarn)
            log(current, 0);
    }
    uint32_t peak = s.peak.load(std::memory_order_relaxed);
    while (current > peak &&
           !s.peak.compare_exchange_weak(peak, current, std::memory_order_relaxed)) {
    }
    s.current.store(0u, std::memory_order_relaxed);
    s.other.store(0u, std::memory_order_relaxed);
    s.frame.store(frame, std::memory_order_relaxed);
    s.seen.store(1u, std::memory_order_relaxed);
}

SpriteBudgetView sprite_budget_view() noexcept
{
    const auto& s = state();
    SpriteBudgetView view;
    view.frame = s.frame.load(std::memory_order_relaxed);
    view.current = s.current.load(std::memory_order_relaxed);
    view.peak = s.peak.load(std::memory_order_relaxed);
    view.other = s.other.load(std::memory_order_relaxed);
    return view;
}

} // namespace vise::core
