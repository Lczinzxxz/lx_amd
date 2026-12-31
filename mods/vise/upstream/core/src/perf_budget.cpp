#include <vise/perf_budget.hpp>

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <limits>

namespace vise {
namespace {

constexpr std::uint32_t sat_u32(std::uint64_t value) noexcept
{
    if (value > std::numeric_limits<std::uint32_t>::max())
        return std::numeric_limits<std::uint32_t>::max();
    return static_cast<std::uint32_t>(value);
}

} // namespace

bool PerfBudgetTracker::name_eq(const Slot& slot, std::string_view name) noexcept
{
    const std::size_t stored = slot.name_len;
    const std::size_t cap = name_capacity - 1;
    const std::size_t clipped = name.size() > cap ? cap : name.size();
    if (stored != clipped)
        return false;
    if (stored == 0)
        return false;
    return std::memcmp(slot.name, name.data(), stored) == 0;
}

void PerfBudgetTracker::copy_name(Slot& slot, std::string_view name) noexcept
{
    const std::size_t cap = name_capacity - 1;
    const std::size_t n = name.size() > cap ? cap : name.size();
    if (n > 0)
        std::memcpy(slot.name, name.data(), n);
    slot.name[n] = '\0';
    slot.name_len = static_cast<std::uint8_t>(n);
}

std::uint32_t PerfBudgetTracker::percentile95(const std::uint32_t* sorted, std::uint32_t count) noexcept
{
    if (count == 0 || sorted == nullptr)
        return 0;
    // Nearest-rank: 1-based rank = ceil(0.95 * count).
    std::uint32_t rank = (count * 95u + 99u) / 100u;
    if (rank < 1u)
        rank = 1u;
    if (rank > count)
        rank = count;
    return sorted[rank - 1u];
}

void PerfBudgetTracker::fill_scope(ScopeStats& out, const Slot& slot) noexcept
{
    out = ScopeStats{};
    std::memcpy(out.name, slot.name, name_capacity);
    out.sample_count = slot.count;
    if (slot.count == 0)
        return;

    std::uint32_t window[window_size]{};
    const std::uint32_t n = slot.count;
    std::uint64_t sum = 0;
    std::uint32_t max_us = 0;
    std::uint32_t hitches = 0;
    std::uint32_t severe = 0;
    for (std::uint32_t i = 0; i < n; ++i) {
        const std::uint32_t sample = slot.samples[i];
        window[i] = sample;
        sum += sample;
        if (sample > max_us)
            max_us = sample;
        if (sample > hitch_us)
            ++hitches;
        if (sample > severe_hitch_us)
            ++severe;
    }
    std::sort(window, window + n);
    out.avg_us = sat_u32((sum + (n / 2u)) / n);
    out.p95_us = percentile95(window, n);
    out.max_us = max_us;
    out.hitch_count = hitches;
    out.severe_hitch_count = severe;
}

bool PerfBudgetTracker::record(std::string_view name, std::uint64_t duration_us)
{
    if (name.empty())
        return false;

    const std::size_t cap = name_capacity - 1;
    if (name.size() > cap)
        name = name.substr(0, cap);
    if (name.empty())
        return false;

    std::lock_guard<std::mutex> guard(mutex_);

    Slot* slot = nullptr;
    for (std::uint32_t i = 0; i < slot_count_; ++i) {
        if (slots_[i].used && name_eq(slots_[i], name)) {
            slot = &slots_[i];
            break;
        }
    }
    if (slot == nullptr) {
        if (slot_count_ >= max_slots)
            return false;
        slot = &slots_[slot_count_];
        *slot = Slot{};
        copy_name(*slot, name);
        slot->used = true;
        ++slot_count_;
    }

    const std::uint32_t stored = sat_u32(duration_us);
    if (slot->count < window_size) {
        slot->samples[slot->count] = stored;
        ++slot->count;
        slot->head = slot->count % static_cast<std::uint32_t>(window_size);
    } else {
        slot->samples[slot->head] = stored;
        slot->head = (slot->head + 1u) % static_cast<std::uint32_t>(window_size);
    }
    slot->frame_us += stored;
    return true;
}

void PerfBudgetTracker::end_frame()
{
    std::lock_guard<std::mutex> guard(mutex_);

    struct Contributor {
        std::uint64_t cost = 0;
        const char* name = "";
    };
    Contributor tops[top_contributor_count]{};

    std::uint64_t total = 0;
    for (std::uint32_t i = 0; i < slot_count_; ++i) {
        Slot& slot = slots_[i];
        const std::uint64_t cost = slot.frame_us;
        slot.frame_us = 0;
        if (cost == 0)
            continue;
        total += cost;
        for (std::uint32_t t = 0; t < top_contributor_count; ++t) {
            if (cost > tops[t].cost) {
                for (std::uint32_t s = top_contributor_count - 1; s > t; --s)
                    tops[s] = tops[s - 1];
                tops[t] = {cost, slot.name};
                break;
            }
        }
    }

    ++frames_;
    last_frame_us_ = total;
    if (total > hitch_us && tops[0].name[0] != '\0') {
        ++frame_hitch_count_;
        const bool severe = total > severe_hitch_us;
        if (severe)
            ++frame_severe_count_;
        const char* kind = severe ? "severe" : "hitch";
        int pos = std::snprintf(last_hitch_, diag_capacity, "%s %lluus top",
                                kind, static_cast<unsigned long long>(total));
        if (pos < 0)
            pos = 0;
        for (std::uint32_t t = 0;
             t < top_contributor_count && static_cast<std::size_t>(pos) < diag_capacity - 1;
             ++t) {
            if (tops[t].cost == 0 || tops[t].name[0] == '\0')
                break;
            const char* sep = (t == 0) ? " " : ", ";
            const int wrote = std::snprintf(
                last_hitch_ + pos,
                diag_capacity - static_cast<std::size_t>(pos),
                "%s%s %lluus",
                sep, tops[t].name,
                static_cast<unsigned long long>(tops[t].cost));
            if (wrote > 0)
                pos += wrote;
        }
        last_hitch_[diag_capacity - 1] = '\0';
    }
}

void PerfBudgetTracker::reset()
{
    std::lock_guard<std::mutex> guard(mutex_);
    for (std::uint32_t i = 0; i < max_slots; ++i)
        slots_[i] = Slot{};
    slot_count_ = 0;
    frames_ = 0;
    frame_hitch_count_ = 0;
    frame_severe_count_ = 0;
    last_frame_us_ = 0;
    last_hitch_[0] = '\0';
}

PerfBudgetTracker::Snapshot PerfBudgetTracker::snapshot() const
{
    std::lock_guard<std::mutex> guard(mutex_);
    Snapshot out;
    out.slot_count = slot_count_;
    out.frames = frames_;
    out.frame_hitch_count = frame_hitch_count_;
    out.frame_severe_count = frame_severe_count_;
    out.last_frame_us = last_frame_us_;
    std::memcpy(out.last_hitch, last_hitch_, diag_capacity);
    for (std::uint32_t i = 0; i < slot_count_; ++i)
        fill_scope(out.scopes[i], slots_[i]);
    return out;
}

} // namespace vise
