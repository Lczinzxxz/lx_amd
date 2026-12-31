// port/script_tasks.hpp (core_dll.cpp's spawn task tokens and ped collector) against fake title memory:
// spans of this process's own heap, read and queried the way the host's memory.read / regions.query do.

#include "script_tasks.hpp"

#include <cstdint>
#include <cstring>
#include <memory>
#include <string>
#include <vector>

namespace {

namespace st = vise::port::script_tasks;
using vise::core::ScriptMemoryRegion;
using vise::core::script_task_type_hashes;
using namespace std::chrono_literals;

struct Span {
    uintptr_t base;
    std::size_t size;
    bool exec = false;
    bool copy_ok = true; // false: the region query says readable, the guarded copy refuses (a fault)
    bool paged = false;  // queries answer one 4 KiB page at a time
};

// Per test thread: cargo runs the cases in parallel.
thread_local std::vector<Span> g_spans;
thread_local unsigned g_queries = 0u;

const Span* span_of(uintptr_t at) noexcept
{
    for (const auto& s : g_spans) {
        if (at >= s.base && at - s.base < s.size)
            return &s;
    }
    return nullptr;
}

bool fake_read(uintptr_t at, void* out, std::size_t n) noexcept
{
    const Span* s = span_of(at);
    if (!s || !s->copy_ok || n > s->base + s->size - at)
        return false;
    std::memcpy(out, reinterpret_cast<const void*>(at), n);
    return true;
}

bool fake_query(uintptr_t at, ScriptMemoryRegion& region) noexcept
{
    ++g_queries;
    const Span* s = span_of(at);
    if (!s)
        return false;
    uintptr_t base = s->base;
    uintptr_t end = s->base + s->size;
    if (s->paged) {
        constexpr uintptr_t page_size = 4096u;
        const uintptr_t page = at & ~(page_size - 1u);
        base = page > base ? page : base;
        end = page + page_size < end ? page + page_size : end;
    }
    region = {base, end, true, s->exec, s->base};
    return true;
}

bool fake_readable(uintptr_t at, std::size_t n) noexcept
{
    const Span* s = span_of(at);
    return s && n <= s->base + s->size - at;
}

const st::Memory k_plain{&fake_read, nullptr, &fake_readable};
const st::Memory k_regions{&fake_read, &fake_query, nullptr};

// One block of fake title memory.
struct Block {
    std::unique_ptr<uint8_t[]> bytes;
    std::size_t size;
    explicit Block(std::size_t n, bool exec = false) : bytes(new uint8_t[n]()), size(n)
    {
        g_spans.push_back({addr(), n, exec});
    }
    uintptr_t addr() const noexcept { return reinterpret_cast<uintptr_t>(bytes.get()); }
    template <typename T>
    void put(std::size_t offset, T value) noexcept
    {
        std::memcpy(bytes.get() + offset, &value, sizeof(value));
    }
    Span& span() noexcept
    {
        for (auto& s : g_spans) {
            if (s.base == addr())
                return s;
        }
        return g_spans.front();
    }
};

void reset_memory() noexcept
{
    g_spans.clear();
    g_queries = 0u;
}

constexpr std::size_t kStride = 136u;

// A script program with one task-type range: `records` records from token `base_token` on.
struct Program {
    Block program{0x150};
    Block table{24};
    Block mod{0x38};
    Block records;
    Program(uint32_t base_token, uint32_t count) : records(static_cast<std::size_t>(count) * kStride)
    {
        program.put<uint32_t>(0x144, 1u);
        program.put<uintptr_t>(0x148, table.addr());
        table.put<uintptr_t>(0, mod.addr());
        table.put<uint32_t>(16, base_token);
        table.put<uint32_t>(20, base_token + count);
        mod.put<uintptr_t>(0x30, records.addr());
    }
    void set_hash(uint32_t record, uint64_t hash) { records.put<uint64_t>(record * kStride + 0x10u, hash); }
};

struct Fixture {
    st::Bridge bridge;
    st::SpawnMemoryState state;
    Fixture(uint64_t base = 0x140000000ull, uint32_t size = 0x10000000u)
    {
        reset_memory();
        bridge.reset(base, size);
        st::sync(state, bridge);
    }
    uint32_t token(const st::Memory& mem, Program& p, std::size_t type, bool dispatching,
                   st::Clock::time_point now = st::Clock::now())
    {
        bool faulted = false;
        uintptr_t table = 0u;
        uint32_t count = 0u;
        if (!st::program_task_table(state, mem, p.program.addr(), table, count, faulted))
            return 0xFFFFFFFFu;
        return st::task_token(bridge, state, mem, p.program.addr(), table, count, type, dispatching, now);
    }
};

#define CHECK(cond)                                                                              \
    do {                                                                                         \
        if (!(cond))                                                                             \
            return std::string(__func__) + ":" + std::to_string(__LINE__) + ": " #cond;          \
    } while (false)

// A native's lookup reads 1024 records a visit: a token 2500 records in takes three visits, then stays.
std::string token_found_across_visits()
{
    Fixture f;
    Program p(100u, 3000u);
    p.set_hash(2500u, script_task_type_hashes[0]);
    CHECK(f.token(k_plain, p, 0, true) == 0u);
    CHECK(f.token(k_plain, p, 0, true) == 0u);
    CHECK(f.token(k_plain, p, 0, true) == 2600u);
    CHECK(f.token(k_plain, p, 0, true) == 2600u);
    // The vehicle type is not in this program.
    CHECK(f.token(k_plain, p, 2, true) == 0u);
    return {};
}

// A found token is checked against its live record on every lookup; a changed record starts the scan again.
std::string token_rechecked_against_its_record()
{
    Fixture f;
    Program p(1u, 40u);
    p.set_hash(30u, script_task_type_hashes[1]);
    CHECK(f.token(k_plain, p, 1, true) == 31u);
    p.set_hash(30u, 0u);
    p.set_hash(4u, script_task_type_hashes[1]);
    CHECK(f.token(k_plain, p, 1, true) == 0u);
    CHECK(f.token(k_plain, p, 1, true) == 5u);
    return {};
}

// A scan that found nothing is tried again only a second later.
std::string miss_retried_after_a_second()
{
    Fixture f;
    Program p(10u, 50u);
    const auto t0 = st::Clock::now();
    CHECK(f.token(k_plain, p, 0, true, t0) == 0u);
    p.set_hash(5u, script_task_type_hashes[0]);
    CHECK(f.token(k_plain, p, 0, true, t0 + 500ms) == 0u);
    CHECK(f.token(k_plain, p, 0, true, t0 + 1001ms) == 15u);
    return {};
}

// With region queries, a visit makes at most two cold ones; the scan resumes where it was left.
std::string cold_region_queries_are_budgeted()
{
    Fixture f;
    Program p(1u, 3000u);
    p.set_hash(2900u, script_task_type_hashes[2]);
    p.records.span().paged = true;
    uint32_t got = 0u;
    unsigned visits = 0u;
    while (got == 0u && visits < 1000u) {
        g_queries = 0u;
        bool faulted = false;
        // The table read is the caller's (upstream read_program_task_table), outside the reader's budget.
        uintptr_t table = 0u;
        uint32_t count = 0u;
        CHECK(st::program_task_table(f.state, k_regions, p.program.addr(), table, count, faulted));
        g_queries = 0u;
        got = st::task_token(f.bridge, f.state, k_regions, p.program.addr(), table, count, 2, true,
                             st::Clock::now());
        CHECK(g_queries <= 2u);
        ++visits;
    }
    CHECK(got == 2901u);
    // 3000 records span ~100 pages: two new pages a visit, not one visit.
    CHECK(visits > 40u);
    return {};
}

// Threads other than the dispatching one keep their own scans; the bridge's are the dispatching thread's.
std::string other_threads_keep_their_own_scans()
{
    Fixture f;
    Program p(1u, 20u);
    p.set_hash(3u, script_task_type_hashes[0]);
    CHECK(f.token(k_plain, p, 0, false) == 4u);
    for (const auto& scan : f.bridge.program_cache.entries)
        CHECK(scan.program == 0u);
    CHECK(f.token(k_plain, p, 0, true) == 4u);
    bool shared = false;
    for (const auto& scan : f.bridge.program_cache.entries)
        shared = shared || scan.program == p.program.addr();
    CHECK(shared);
    return {};
}

// A copy refused where the region cache said readable is upstream's fault: no token, the cache and the scan
// start over.
std::string refused_read_clears_the_cache()
{
    Fixture f;
    Program p(1u, 20u);
    p.set_hash(3u, script_task_type_hashes[0]);
    p.records.span().copy_ok = false;
    CHECK(f.token(k_regions, p, 0, true) == 0u);
    for (const auto& region : f.state.regions.regions)
        CHECK(region.end == 0u);
    p.records.span().copy_ok = true;
    CHECK(f.token(k_regions, p, 0, true) == 4u);
    return {};
}

// The dispatching thread's program is scanned 4096 records a due tick, 1 ms apart; its natives then find
// their token at once.
std::string warm_scan_slices_the_program()
{
    Fixture f;
    Program p(1u, 10000u);
    p.set_hash(9000u, script_task_type_hashes[0]);
    bool faulted = false;
    uintptr_t table = 0u;
    uint32_t count = 0u;
    CHECK(st::program_task_table(f.state, k_plain, p.program.addr(), table, count, faulted));
    const auto t0 = st::Clock::now();
    CHECK(st::warm_program(f.bridge, f.state, k_plain, p.program.addr(), table, count, t0) == 0u);
    const auto& scan = f.bridge.program_cache.lookup(p.program.addr(), table, count);
    CHECK(scan.next_record == 4096u);
    CHECK(st::warm_program(f.bridge, f.state, k_plain, p.program.addr(), table, count, t0 + 500us) == 0u);
    CHECK(scan.next_record == 4096u);
    (void)st::warm_program(f.bridge, f.state, k_plain, p.program.addr(), table, count, t0 + 1ms);
    CHECK(scan.next_record == 8192u);
    (void)st::warm_program(f.bridge, f.state, k_plain, p.program.addr(), table, count, t0 + 2ms);
    CHECK((scan.flags & 1u) != 0u);
    CHECK(scan.matches[0].token == 9001u);
    // The native's lookup: validated, no new scan.
    CHECK(st::task_token(f.bridge, f.state, k_plain, p.program.addr(), table, count, 0, true, t0 + 2ms) == 9001u);
    return {};
}

// The title thread's block, its task-holder state slot and the owner, laid out as the collector reads them.
struct Collector {
    static constexpr uintptr_t states = 0x0ABC3B80u + 0xB8u;
    static constexpr uint32_t index = 7u;
    Block block{0x1480};
    Block slot{8};
    Block holder{0xA0};
    Block owner{0x17D4};
    Block thread{16};
    Collector()
    {
        block.put<uintptr_t>(0x1470, owner.addr());
        block.put<uintptr_t>(0x1478, thread.addr());
        block.put<uint32_t>(0x1458, index);
        slot.put<uintptr_t>(0, holder.addr());
    }
    // An image whose states array has its slot `index` at `slot`.
    uint64_t image_base() const { return slot.addr() - (states + index * 8u); }
    uint32_t image_size() const { return static_cast<uint32_t>(states + (index + 1u) * 8u); }
};

std::string collector_reads_the_owner()
{
    reset_memory();
    Collector c;
    st::Bridge bridge;
    bridge.reset(c.image_base(), c.image_size());
    st::SpawnMemoryState state;
    st::sync(state, bridge);
    for (const st::Memory* mem : {&k_plain, &k_regions}) {
        state.regions.clear();
        CHECK(st::collector(state, *mem, c.block.addr(), c.thread.addr()) == c.owner.addr());
        CHECK(st::collector(state, *mem, c.block.addr(), 0u) == c.owner.addr());
        // Another script's context is current: no owner while VISE dispatches on this one.
        CHECK(st::collector(state, *mem, c.block.addr(), c.thread.addr() + 0x100u) == 0u);
    }
    return {};
}

std::string collector_needs_a_live_holder_and_owner()
{
    reset_memory();
    Collector c;
    st::Bridge bridge;
    bridge.reset(c.image_base(), c.image_size());
    st::SpawnMemoryState state;
    st::sync(state, bridge);
    c.slot.put<uintptr_t>(0, 0u);
    CHECK(st::collector(state, k_plain, c.block.addr(), c.thread.addr()) == 0u);
    c.slot.put<uintptr_t>(0, c.holder.addr());
    CHECK(st::collector(state, k_plain, c.block.addr(), c.thread.addr()) == c.owner.addr());
    // The owner must be readable through 0x17D4 bytes.
    c.owner.span().size = 0x1000u;
    CHECK(st::collector(state, k_plain, c.block.addr(), c.thread.addr()) == 0u);
    c.owner.span().size = 0x17D4u;
    c.block.put<uint32_t>(0x1458, 1024u);
    CHECK(st::collector(state, k_plain, c.block.addr(), c.thread.addr()) == 0u);
    return {};
}

std::string task_finished_reads_the_status()
{
    reset_memory();
    Block owner{0x1620};
    Block records{4 * 16};
    Block task{0x20};
    owner.put<uintptr_t>(0x1610, records.addr());
    owner.put<uint32_t>(0x1618, 4u);
    owner.put<uint32_t>(0x161C, 16u);
    records.put<uint64_t>(2 * 16, (1ull << 56u) | task.addr());
    st::SpawnMemoryState state;
    const uint32_t handle = 0x80000002u | (2u << 4u);
    task.put<uint8_t>(0x12, 5u);
    CHECK(st::task_finished(state, k_plain, owner.addr(), handle));
    task.put<uint8_t>(0x12, 4u);
    CHECK(!st::task_finished(state, k_plain, owner.addr(), handle));
    task.put<uint8_t>(0x12, 9u);
    CHECK(!st::task_finished(state, k_plain, owner.addr(), handle & ~0x80000000u));
    CHECK(!st::task_finished(state, k_plain, owner.addr(), 0x80000002u | (4u << 4u)));
    return {};
}

// GetProgram is called only for the dispatching thread's context, through a vtable in the image, on
// executable code, with a sound frame stack.
std::string program_getter_checks_the_context()
{
    reset_memory();
    Block image{0x1000, true};
    Block block{0x1480};
    Block ctx{0x58};
    Block frames{0x38 * 4};
    image.put<uintptr_t>(0x120, image.addr() + 0x800u); // vtable at +0x100, slot 4
    ctx.put<uintptr_t>(0, image.addr() + 0x100u);
    ctx.put<uintptr_t>(0x40, frames.addr());
    ctx.put<uintptr_t>(0x48, frames.addr() + 0x38u * 2u);
    block.put<uintptr_t>(0x1478, ctx.addr());
    st::Bridge bridge;
    bridge.reset(image.addr(), 0x1000u);
    st::SpawnMemoryState state;
    st::sync(state, bridge);
    uintptr_t got_ctx = 0u;
    uintptr_t getter = 0u;
    bool faulted = false;
    CHECK(st::program_getter(state, k_regions, block.addr(), ctx.addr(), got_ctx, getter, faulted));
    CHECK(got_ctx == ctx.addr() && getter == image.addr() + 0x800u);
    CHECK(!st::program_getter(state, k_regions, block.addr(), ctx.addr() + 8u, got_ctx, getter, faulted));
    // A frame pointer between frames.
    ctx.put<uintptr_t>(0x48, frames.addr() + 0x40u);
    CHECK(!st::program_getter(state, k_regions, block.addr(), ctx.addr(), got_ctx, getter, faulted));
    ctx.put<uintptr_t>(0x48, frames.addr() + 0x38u);
    // GetProgram outside executable memory.
    image.span().exec = false;
    state.regions.clear();
    CHECK(!st::program_getter(state, k_regions, block.addr(), ctx.addr(), got_ctx, getter, faulted));
    return {};
}

thread_local std::string g_failure;

} // namespace

extern "C" const char* vise_script_tasks_test(const char* name)
{
    using Case = std::string (*)();
    static const std::pair<const char*, Case> cases[] = {
        {"token_found_across_visits", &token_found_across_visits},
        {"token_rechecked_against_its_record", &token_rechecked_against_its_record},
        {"miss_retried_after_a_second", &miss_retried_after_a_second},
        {"cold_region_queries_are_budgeted", &cold_region_queries_are_budgeted},
        {"other_threads_keep_their_own_scans", &other_threads_keep_their_own_scans},
        {"refused_read_clears_the_cache", &refused_read_clears_the_cache},
        {"warm_scan_slices_the_program", &warm_scan_slices_the_program},
        {"collector_reads_the_owner", &collector_reads_the_owner},
        {"collector_needs_a_live_holder_and_owner", &collector_needs_a_live_holder_and_owner},
        {"task_finished_reads_the_status", &task_finished_reads_the_status},
        {"program_getter_checks_the_context", &program_getter_checks_the_context},
    };
    for (const auto& [case_name, run] : cases) {
        if (std::strcmp(case_name, name) == 0) {
            g_failure = run();
            reset_memory();
            return g_failure.empty() ? nullptr : g_failure.c_str();
        }
    }
    g_failure = std::string("no case ") + name;
    return g_failure.c_str();
}
