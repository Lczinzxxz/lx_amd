#include <vise/compat/keyboard_poll.hpp>

int main()
{
    using Action = vise::compat::KeyboardPollAction;
    using vise::compat::keyboard_poll;

    static_assert(keyboard_poll(true, false, false) == Action::press);
    static_assert(keyboard_poll(false, true, false) == Action::release);
    static_assert(keyboard_poll(true, true, false) == Action::none);
    static_assert(keyboard_poll(false, false, false) == Action::none);
    static_assert(keyboard_poll(true, false, true) == Action::none);
    static_assert(keyboard_poll(false, true, true) == Action::none);
}
