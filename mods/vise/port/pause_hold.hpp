// Whether scripts and plugins wait because the game is paused. On Windows VISE ticks from the title's own scripts,
// which stand still while it is paused, and plugins count on that: NativeQuit takes any tick for "the game goes on"
// and closes its question, Custom Radio takes missing ticks for a pause. The host ticks during a pause too.
#pragma once
#include <cstdint>

namespace vise::port {
class PauseHold {
public:
    /// One tick of the host. `menu_open`: the title shows its pause menu; `timer`: its game timer, in ms, which
    /// stands still while it is paused. The menu starts a hold. It ends once the menu is gone and the timer moves:
    /// the menu is hidden behind some of its own pages (map, settings), and the timer alone may stand still elsewhere.
    bool update(bool menu_open, int32_t timer) noexcept
    {
        const bool still = known_ && timer == timer_;
        timer_ = timer;
        known_ = true;
        held_ = menu_open || (held_ && still);
        return held_;
    }

    bool held() const noexcept { return held_; }

private:
    int32_t timer_ = 0;
    bool known_ = false;
    bool held_ = false;
};
} // namespace vise::port
