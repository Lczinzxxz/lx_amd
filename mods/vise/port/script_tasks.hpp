#pragma once

// PengVIn port: core_dll.cpp's (0.9.7) async spawn task tokens and ped collector, on the host's memory calls.
//
// Upstream checks each address against a cached VirtualQuery (ScriptMemoryCache) and then copies it inside
// invoke_guarded; a fault clears the cache. Here the cache is filled from the host's regions.query (PengVIn's
// VirtualQuery, ABI 1.6) and the copy is the host's guarded memory.read, which returns false instead of
// faulting: a read that fails where the cache said the memory was readable is upstream's fault, and is
// handled the same way. A host without regions.query answers each check with memory.is_readable.
//
// The scans themselves are upstream's ScriptTaskScan / ScriptTaskTokenCache, with the same budgets: a
// native's lookup reads at most 1024 records and makes at most 2 cold region queries a visit, and the
// dispatching thread's program is scanned 4096 records a due tick, 1 ms apart, before VISE's tick runs.
//
// The title thread's TLS block comes from the host (memory.title_tls_block), which knows its slot, so
// upstream's TLS slot discovery (title_tls_slot, the redirected-load decode and the 128-slot walk) has no
// counterpart: the host's block is upstream's "authoritative" slot.

#include <vise/script_memory_cache.hpp>
#include <vise/script_task_tokens.hpp>

#include <atomic>
#include <chrono>
#include <cstddef>
#include <cstdint>

namespace vise::port::script_tasks {

using vise::core::ScriptMemoryRegion;
using vise::core::ScriptTaskRange;
using vise::core::ScriptTaskScan;
using vise::core::TaskReadResult;
using Clock = std::chrono::steady_clock;

// The host's memory calls.
struct Memory {
    // A guarded copy (memory.read): false when any of the bytes cannot be read.
    bool (*read)(uintptr_t address, void* out, std::size_t size) noexcept = nullptr;
    // VirtualQuery (regions.query) as upstream's query_spawn_region gives it; null on hosts without one.
    bool (*query)(uintptr_t address, ScriptMemoryRegion& out) noexcept = nullptr;
    // Whether every byte of the range can be read (memory.is_readable), for hosts without `query`.
    bool (*readable)(uintptr_t address, std::size_t size) noexcept = nullptr;
};

// Upstream's LiveScriptBridge fields the spawn natives use.
struct Bridge {
    uint64_t image_base = 0u;
    uint32_t image_size = 0u;
    // Bumped when the natives are (re)offered: every thread's SpawnMemoryState starts over.
    std::atomic<uint64_t> memory_epoch{0u};
    // Scans of the programs the dispatching thread ran. Only that thread touches it.
    vise::core::ScriptTaskTokenCache<> program_cache{};
    Clock::time_point next_program_scan_at{};

    void reset(uint64_t base, uint32_t size) noexcept
    {
        image_base = base;
        image_size = size;
        program_cache.clear();
        next_program_scan_at = {};
        memory_epoch.fetch_add(1u, std::memory_order_release);
    }
};

// Upstream's SpawnMemoryState: one per thread, without collector_slot (see above).
struct SpawnMemoryState {
    uint64_t image_base = 0u;
    uint32_t image_size = 0u;
    uint64_t epoch = 0u;
    vise::core::ScriptMemoryCache<> regions{};
    vise::core::ScriptTaskTokenCache<8u> fallback_tokens{};
};

// upstream spawn_memory(): `state` as it is for the bridge's current image and epoch.
inline SpawnMemoryState& sync(SpawnMemoryState& state, const Bridge& bridge) noexcept
{
    const auto epoch = bridge.memory_epoch.load(std::memory_order_acquire);
    if (state.epoch != epoch || state.image_base != bridge.image_base || state.image_size != bridge.image_size) {
        state = {};
        state.image_base = bridge.image_base;
        state.image_size = bridge.image_size;
        state.epoch = epoch;
    }
    return state;
}

// upstream spawn_readable.
inline bool readable(SpawnMemoryState& state, const Memory& mem, uintptr_t address, std::size_t size) noexcept
{
    if (mem.query)
        return state.regions.contains(address, size, false, mem.query);
    return address >= 0x10000u && mem.readable && mem.readable(address, size);
}

// regions.contains(address, 1, true, ...): executable memory. Without regions.query the caller's in-image
// check is all there is, as the port did before ABI 1.6.
inline bool executable(SpawnMemoryState& state, const Memory& mem, uintptr_t address) noexcept
{
    return !mem.query || state.regions.contains(address, 1u, true, mem.query);
}

// A checked read: upstream's spawn_readable + memcpy. A refused copy of memory the cache called readable is
// upstream's fault: the cache is cleared and `faulted` set.
template <typename T>
bool read_field(SpawnMemoryState& state, const Memory& mem, uintptr_t base, uintptr_t offset, T& out,
                bool& faulted) noexcept
{
    if (base < 0x10000u || offset > UINTPTR_MAX - sizeof(T) || base > UINTPTR_MAX - offset - sizeof(T) ||
        !readable(state, mem, base + offset, sizeof(T)))
        return false;
    if (mem.read(base + offset, &out, sizeof(T)))
        return true;
    state.regions.clear();
    faulted = true;
    return false;
}

// upstream has_readable_script_frame_stack: GetProgram walks back from m_pCurrentFrame (+0x48) to
// m_pFrameStackBase (+0x40) in 0x38-byte frames.
inline bool readable_frame_stack(SpawnMemoryState& state, const Memory& mem, uintptr_t thread, bool& faulted) noexcept
{
    constexpr uintptr_t frame_stride = 0x38u;
    constexpr uintptr_t max_frame_stack_span = 64u * 0x1000u;
    uintptr_t frame_base = 0u;
    uintptr_t cur_frame = 0u;
    if (!read_field(state, mem, thread, 0x40u, frame_base, faulted) ||
        !read_field(state, mem, thread, 0x48u, cur_frame, faulted) || cur_frame < frame_base)
        return false;
    const uintptr_t span = cur_frame - frame_base;
    return frame_base % alignof(uintptr_t) == 0u && span <= max_frame_stack_span && span % frame_stride == 0u &&
           readable(state, mem, frame_base, span + frame_stride);
}

// The script context and its GetProgram (vtable slot 4) when it may be called: upstream program_via_tls_slot
// up to the call, which the caller makes (a title function, under invoke_guarded). `active_thread` is the
// thread VISE's dispatch runs on, 0 outside it.
inline bool program_getter(SpawnMemoryState& state, const Memory& mem, uintptr_t block, uintptr_t active_thread,
                           uintptr_t& ctx, uintptr_t& get_program, bool& faulted) noexcept
{
    ctx = 0u;
    get_program = 0u;
    if (block < 0x10000u || block > vise::core::script_max_user_address - 0x1480u)
        return false;
    uintptr_t context = 0u;
    if (!read_field(state, mem, block, 0x1478u, context, faulted) ||
        (active_thread != 0u && context != active_thread) ||
        !readable(state, mem, context, 0x40u + 2u * sizeof(uintptr_t)))
        return false;
    uintptr_t vtbl = 0u;
    uintptr_t getter = 0u;
    constexpr uintptr_t getter_end = 0x20u + sizeof(uintptr_t);
    if (!read_field(state, mem, context, 0u, vtbl, faulted) || state.image_base == 0u ||
        state.image_size < getter_end || vtbl < state.image_base ||
        vtbl - state.image_base > state.image_size - getter_end ||
        !read_field(state, mem, vtbl, 0x20u, getter, faulted) || getter < state.image_base ||
        getter - state.image_base >= state.image_size || !executable(state, mem, getter) ||
        !readable_frame_stack(state, mem, context, faulted))
        return false;
    ctx = context;
    get_program = getter;
    return true;
}

// upstream read_program_task_table.
inline bool program_task_table(SpawnMemoryState& state, const Memory& mem, uintptr_t program, uintptr_t& table,
                               uint32_t& count, bool& faulted) noexcept
{
    if (program < 0x10000u || program > UINTPTR_MAX - 0x150u)
        return false;
    if (!read_field(state, mem, program, 0x144u, count, faulted) ||
        !read_field(state, mem, program, 0x148u, table, faulted))
        return false;
    return count != 0u && count <= 64u && readable(state, mem, table, static_cast<std::size_t>(count) * 24u);
}

// upstream TaskScanReader: at most two cold region queries a visit; a record behind a third is left for the
// next visit (deferred).
struct TaskScanReader {
    SpawnMemoryState& state;
    const Memory& mem;
    uintptr_t table;
    uint32_t count;
    unsigned queries_left = 2u;
    bool faulted = false;

    TaskReadResult read(uintptr_t addr, void* out, std::size_t size) noexcept
    {
        if (mem.query) {
            bool deferred = false;
            const bool known = state.regions.contains(addr, size, false,
                [&](uintptr_t address, ScriptMemoryRegion& region) noexcept {
                    if (queries_left == 0u) {
                        deferred = true;
                        return false;
                    }
                    --queries_left;
                    return mem.query(address, region);
                });
            if (!known)
                return deferred ? TaskReadResult::deferred : TaskReadResult::unavailable;
        } else if (!readable(state, mem, addr, size)) {
            return TaskReadResult::unavailable;
        }
        if (mem.read(addr, out, size))
            return TaskReadResult::ready;
        state.regions.clear();
        faulted = true;
        return TaskReadResult::unavailable;
    }

    TaskReadResult range(uint32_t index, ScriptTaskRange& out) noexcept
    {
        struct TypeRangeEntry {
            uintptr_t mod;
            uint64_t reserved;
            uint32_t base_token;
            uint32_t end_token;
        };
        static_assert(sizeof(TypeRangeEntry) == 24u);
        if (index >= count)
            return TaskReadResult::unavailable;
        TypeRangeEntry entry{};
        const auto result = read(table + static_cast<uintptr_t>(index) * sizeof(entry), &entry, sizeof(entry));
        if (result != TaskReadResult::ready)
            return result;
        if (entry.mod < 0x10000u || entry.mod > UINTPTR_MAX - 0x38u || entry.end_token <= entry.base_token ||
            entry.end_token - entry.base_token > 200000u)
            return TaskReadResult::unavailable;
        out.base_token = entry.base_token;
        out.end_token = entry.end_token;
        return read(entry.mod + 0x30u, &out.records, sizeof(out.records));
    }

    TaskReadResult hash(const ScriptTaskRange& range, uint32_t record, uint64_t& out) noexcept
    {
        constexpr uintptr_t stride = 136u;
        const uintptr_t offset = static_cast<uintptr_t>(record) * stride + 0x10u;
        if (range.records < 0x10000u || range.records > UINTPTR_MAX - offset - sizeof(out))
            return TaskReadResult::unavailable;
        return read(range.records + offset, &out, sizeof(out));
    }

    void advance(ScriptTaskScan& scan, Clock::time_point now, uint32_t budget = 4096u) noexcept
    {
        scan.advance([this](uint32_t index, auto& out) { return range(index, out); },
                     [this](const auto& entry, uint32_t index, auto& out) { return hash(entry, index, out); },
                     budget);
        if (scan.complete())
            scan.retry_at = now + std::chrono::seconds(1);
    }

    TaskReadResult validate(ScriptTaskScan& scan, std::size_t type) noexcept
    {
        return scan.validate(type, [this](uint32_t index, auto& out) { return range(index, out); },
                             [this](const auto& entry, uint32_t index, auto& out) { return hash(entry, index, out); });
    }
};

// upstream scan_script_task_token from the program on: the token of task type `type` (0 ped, 1 object,
// 2 vehicle) in `program`'s task table, or 0 while it is not found yet. The dispatching thread
// (`dispatching`) shares the bridge's scans; any other thread keeps its own few.
inline uint32_t task_token(Bridge& bridge, SpawnMemoryState& state, const Memory& mem, uintptr_t program,
                           uintptr_t table, uint32_t count, std::size_t type, bool dispatching,
                           Clock::time_point now) noexcept
{
    if (type >= vise::core::script_task_type_hashes.size())
        return 0u;
    auto& scan = dispatching ? bridge.program_cache.lookup(program, table, count)
                             : state.fallback_tokens.lookup(program, table, count);
    TaskScanReader reader{state, mem, table, count};
    uint32_t token = 0u;
    if (scan.matches[type].token != 0u) {
        if (reader.validate(scan, type) == TaskReadResult::ready)
            token = scan.matches[type].token;
    } else if (!scan.complete() || now >= scan.retry_at) {
        // A program's ranges can be populated in place after a miss.
        if (scan.complete())
            scan.restart();
        reader.advance(scan, now, 1024u);
        if (reader.validate(scan, type) == TaskReadResult::ready)
            token = scan.matches[type].token;
    }
    if (reader.faulted) {
        state.regions.clear();
        scan.restart();
        return 0u;
    }
    return token;
}

// upstream lookup_program_task_flags_locked: the dispatching thread's program, scanned a slice each due tick
// (4096 records, 1 ms apart) so its natives find their tokens. The task types found so far (bit per type).
inline uint8_t warm_program(Bridge& bridge, SpawnMemoryState& state, const Memory& mem, uintptr_t program,
                            uintptr_t table, uint32_t count, Clock::time_point now) noexcept
{
    auto& scan = bridge.program_cache.lookup(program, table, count);
    if (scan.complete())
        return scan.flags;
    if (now < bridge.next_program_scan_at)
        return 0u;
    TaskScanReader reader{state, mem, table, count};
    reader.advance(scan, now);
    if (reader.faulted) {
        scan.restart();
        state.regions.clear();
        return 0u;
    }
    if (!scan.complete()) {
        bridge.next_program_scan_at = now + std::chrono::milliseconds(1);
        return 0u;
    }
    return scan.flags;
}

// upstream ped_collector_via_tls_slot on the host's block: the task holder's owner of the script running on
// this thread, or 0. A spawn native waits (returns 0) while this is 0.
inline uintptr_t collector(SpawnMemoryState& state, const Memory& mem, uintptr_t block, uintptr_t active_thread) noexcept
{
    if (block < 0x10000u || block > vise::core::script_max_user_address - 0x1480u)
        return 0u;
    struct CollectorContext {
        uintptr_t owner;
        uintptr_t thread;
    } context{};
    uint32_t index = 0u;
    uintptr_t holder_state = 0u;
    bool faulted = false;
    constexpr uintptr_t states = 0x0ABC3B80u + 0xB8u;
    if (!read_field(state, mem, block, 0x1470u, context, faulted) ||
        (active_thread != 0u && context.thread != active_thread) || !readable(state, mem, context.thread, 16u))
        return 0u;
    if (context.owner < 0x10000u || !read_field(state, mem, block, 0x1458u, index, faulted) || index >= 1024u ||
        states + (index + 1u) * sizeof(holder_state) > state.image_size ||
        !read_field(state, mem, static_cast<uintptr_t>(state.image_base), states + index * sizeof(holder_state),
                    holder_state, faulted) ||
        holder_state < 0x10000u || !readable(state, mem, holder_state, 0xA0u) ||
        !readable(state, mem, context.owner, 0x17D4u))
        return 0u;
    return context.owner;
}

// upstream strong_target: resolves a strong reference handle in the collector's table.
inline uintptr_t strong_target(SpawnMemoryState& state, const Memory& mem, uintptr_t owner, uint32_t handle) noexcept
{
    const auto index = (handle >> 4u) & 0xFFFFFFu;
    struct TaskTable {
        uintptr_t records;
        uint32_t count;
        uint32_t stride;
    } table{};
    uint64_t tagged = 0u;
    bool faulted = false;
    if ((handle & 0x8000000Fu) != 0x80000002u || !read_field(state, mem, owner, 0x1610u, table, faulted) ||
        index >= table.count || table.count > 65536u || table.stride < sizeof(tagged) || table.stride > 4096u ||
        !read_field(state, mem, table.records, static_cast<uintptr_t>(index) * table.stride, tagged, faulted) ||
        (tagged >> 56u) == 0u)
        return 0u;
    return static_cast<uintptr_t>(tagged & 0x00FFFFFFFFFFFFFFull);
}

// upstream ped_task_finished.
inline bool task_finished(SpawnMemoryState& state, const Memory& mem, uintptr_t owner, uint32_t handle) noexcept
{
    uint8_t status = 0u;
    bool faulted = false;
    const uintptr_t target = strong_target(state, mem, owner, handle);
    return target != 0u && read_field(state, mem, target, 0x12u, status, faulted) && status >= 5u;
}

} // namespace vise::port::script_tasks
