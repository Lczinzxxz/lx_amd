#pragma once
// Which rack VISE::_STORE_COUNTER_OPEN may use, and which store list a running
// VISE::_STORE_OPEN_SECTION redirect answers for. Plain state, no locking: the
// callers hold their own lock (native_counter.cpp, native_store.cpp).
#include <cstdint>

namespace vise::core {

// A rack's category is 0 until the shop script labels its browse option, and
// some stores never do. Such a rack still opens (its listener needs only the
// position and the action), so it counts unless the caller asked for one category.
constexpr bool store_rack_usable(uint32_t category, uint32_t wanted_category) noexcept
{
    return wanted_category == 0u || category == wanted_category;
}

class StoreListGate {
public:
    // Every redirected list answers.
    void open_all() noexcept
    {
        only_ = 0u;
        first_ = false;
    }
    // Only this list answers. 0 = the rack's list is not known: the first
    // redirected list the menu asks for is that rack's, and becomes the only one.
    void narrow(uint32_t node_key) noexcept
    {
        only_ = node_key;
        first_ = node_key == 0u;
    }
    // Call for a redirected list only, while the redirect runs.
    bool admits(uint32_t node_key) noexcept
    {
        if (first_) {
            only_ = node_key;
            first_ = false;
        }
        return only_ == 0u || only_ == node_key;
    }

    // True for a list the running redirect answers for, without choosing it.
    bool covers(uint32_t node_key) const noexcept
    {
        return first_ || only_ == 0u || only_ == node_key;
    }

private:
    uint32_t only_ = 0u;
    bool first_ = false;
};

} // namespace vise::core
