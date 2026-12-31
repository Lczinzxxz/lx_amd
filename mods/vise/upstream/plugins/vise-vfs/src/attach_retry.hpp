#pragma once

#include <cstdint>

namespace vise_vfs {

// Tick thread only. Each hook has its own budget after the initial attempt.
class AttachRetry {
public:
    static constexpr unsigned limit = 7;

    bool due(uint64_t tick) const noexcept {
        return failures_ < limit && tick >= next_;
    }

    // True only on the failure that exhausts this budget.
    bool failed(uint64_t tick) noexcept {
        if (failures_ == limit) {
            return false;
        }
        ++failures_;
        next_ = tick + (30ull << failures_);
        return failures_ == limit;
    }

private:
    uint64_t next_ = 30;
    unsigned failures_ = 0;
};

} // namespace vise_vfs
