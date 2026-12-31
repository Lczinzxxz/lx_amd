#pragma once

namespace vise::compat {

enum class KeyboardPollAction { none, press, release };

// A queued message wins for this tick. Kerosene can intercept every subsequent
// message while editing, so even a single physical sample must count as an edge.
constexpr KeyboardPollAction keyboard_poll(bool down, bool was_down, bool message_seen) noexcept
{
    if (message_seen || down == was_down)
        return KeyboardPollAction::none;
    return down ? KeyboardPollAction::press : KeyboardPollAction::release;
}

} // namespace vise::compat
