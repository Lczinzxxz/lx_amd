#ifndef VISE_SPRITE_BUDGET_HPP
#define VISE_SPRITE_BUDGET_HPP

// Process-wide count of script-sprite draws that share the game's 400-sprite
// list. NativeRegistry::invoke increments it. The script tick rolls it when
// the game frame changes. Calls that never enter NativeRegistry are invisible.

#include <stdint.h>

namespace vise::core {

inline constexpr uint64_t kScriptSpriteUvHash = 0x9F47B86CD5A28148ull;
inline constexpr uint64_t kDrawSpriteUvHash = 0x8D4DB9B0A2CE7065ull;
inline constexpr uint64_t kDrawSpriteArxUvHash = 0x7EA9CE4910A25596ull;

inline constexpr uint32_t kSpriteBudgetCap = 400u;
inline constexpr uint32_t kSpriteBudgetWarn = 360u;

// over == 0: current is in [warn, cap). over != 0: current >= cap.
using SpriteBudgetLog = void (*)(uint32_t current, int over) noexcept;

void sprite_budget_note(uint64_t hash) noexcept;
void sprite_budget_roll(uint32_t frame) noexcept;
void sprite_budget_set_log(SpriteBudgetLog log) noexcept;
void sprite_budget_reset_for_tests() noexcept;

struct SpriteBudgetView {
    uint32_t frame = 0u;
    uint32_t current = 0u;
    uint32_t peak = 0u;
    uint32_t cap = kSpriteBudgetCap;
    uint32_t warn_at = kSpriteBudgetWarn;
    uint32_t other = 0u;
};

SpriteBudgetView sprite_budget_view() noexcept;

} // namespace vise::core

#endif
