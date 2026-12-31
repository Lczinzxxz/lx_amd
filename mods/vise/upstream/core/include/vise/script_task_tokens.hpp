#pragma once

#include <array>
#include <chrono>
#include <cstddef>
#include <cstdint>

namespace vise::core {

inline constexpr std::array<uint64_t, 3> script_task_type_hashes{
    0x50C400F33D4A0D55ull, 0x5A67CA801EB43EC7ull, 0xB160382E3F59FF92ull,
};
inline constexpr uint8_t script_task_all_flags = 0x07u;

enum class TaskReadResult { ready, unavailable, deferred };

struct ScriptTaskRange {
    uintptr_t records = 0u;
    uint32_t base_token = 0u;
    uint32_t end_token = 0u;
};

struct ScriptTaskMatch {
    uint32_t token = 0u;
    uint32_t range = 0u;
};

// A scan is shared by the rich-script scheduler and native token lookup. The
// table identity is checked on every visit, and a token is checked against its
// live range and type record before it can be passed to the game.
struct ScriptTaskScan {
    uintptr_t program = 0u;
    uintptr_t table = 0u;
    uint32_t range_count = 0u;
    uint32_t range_index = 0u;
    uint32_t next_record = 0u;
    std::array<ScriptTaskMatch, script_task_type_hashes.size()> matches{};
    uint8_t flags = 0u;
    std::chrono::steady_clock::time_point retry_at{};

    bool complete() const noexcept
    {
        return range_index >= range_count || flags == script_task_all_flags;
    }

    void restart() noexcept
    {
        *this = {program, table, range_count};
    }

    // A reader may defer a cold memory query when this visit has spent its
    // query budget. Keep the cursor at that record so the next visit resumes.
    template <typename ReadRange, typename ReadHash>
    void advance(ReadRange&& read_range, ReadHash&& read_hash,
                 uint32_t record_budget = 4096u, uint32_t range_budget = 4u) noexcept
    {
        while (!complete() && record_budget != 0u && range_budget != 0u) {
            --range_budget;
            ScriptTaskRange range{};
            const auto range_result = read_range(range_index, range);
            if (range_result == TaskReadResult::deferred)
                return;
            const uint32_t total = range.end_token > range.base_token
                ? range.end_token - range.base_token : 0u;
            if (range_result == TaskReadResult::ready && total <= 200000u) {
                while (next_record < total && record_budget != 0u && !complete()) {
                    uint64_t hash = 0u;
                    const auto result = read_hash(range, next_record, hash);
                    if (result == TaskReadResult::deferred)
                        return;
                    if (result != TaskReadResult::ready)
                        break;
                    const uint32_t token = range.base_token + next_record;
                    for (std::size_t type = 0u; type < matches.size(); ++type) {
                        if (token != 0u && matches[type].token == 0u &&
                            hash == script_task_type_hashes[type]) {
                            matches[type] = {token, range_index};
                            flags |= static_cast<uint8_t>(1u << type);
                        }
                    }
                    ++next_record;
                    --record_budget;
                }
                if (record_budget == 0u && next_record < total)
                    return;
            }
            ++range_index;
            next_record = 0u;
        }
    }

    template <typename ReadRange, typename ReadHash>
    TaskReadResult validate(std::size_t type, ReadRange&& read_range, ReadHash&& read_hash) noexcept
    {
        const auto match = matches[type];
        if (match.token == 0u)
            return TaskReadResult::unavailable;
        ScriptTaskRange range{};
        const auto range_result = read_range(match.range, range);
        if (range_result == TaskReadResult::deferred)
            return range_result;
        if (range_result == TaskReadResult::ready && match.token >= range.base_token &&
            match.token < range.end_token) {
            uint64_t hash = 0u;
            const auto result = read_hash(range, match.token - range.base_token, hash);
            if (result == TaskReadResult::deferred)
                return result;
            if (result == TaskReadResult::ready && hash == script_task_type_hashes[type])
                return result;
        }
        restart();
        return TaskReadResult::unavailable;
    }
};

template <std::size_t Capacity = 256u>
struct ScriptTaskTokenCache {
    static_assert(Capacity > 0u);
    std::array<ScriptTaskScan, Capacity> entries{};
    std::size_t cursor = 0u;
    std::size_t last_index = 0u;

    void clear() noexcept
    {
        entries.fill({});
        cursor = 0u;
        last_index = 0u;
    }

    ScriptTaskScan& lookup(uintptr_t program, uintptr_t table, uint32_t count) noexcept
    {
        if (entries[last_index].program == program && program != 0u) {
            auto& entry = entries[last_index];
            if (entry.table != table || entry.range_count != count)
                entry = {program, table, count};
            return entry;
        }
        for (std::size_t i = 0u; i < Capacity; ++i) {
            if (entries[i].program == program) {
                auto& entry = entries[i];
                if (entry.table != table || entry.range_count != count)
                    entry = {program, table, count};
                last_index = i;
                return entry;
            }
        }
        const std::size_t slot = cursor;
        cursor = (cursor + 1u) % Capacity;
        last_index = slot;
        entries[slot] = {program, table, count};
        return entries[slot];
    }
};

} // namespace vise::core
