#include "sandbox_toys.hpp"
#include "training_levels.hpp"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <new>
#include <cstring>
#include <limits>
#include <string>
#include <string_view>
#include <vector>

namespace {

int g_failures = 0;

void check_impl(bool cond, const char* expr, int line) {
    if (!cond) {
        std::fprintf(stderr, "[FAIL] kerosene_ports_tests.cpp:%d: %s\n", line, expr);
        ++g_failures;
    }
}

#define CHECK(expr) check_impl(static_cast<bool>(expr), #expr, __LINE__)

bool approx(float a, float b, float eps = 1e-3f) noexcept {
    return std::isfinite(a) && std::isfinite(b) && std::fabs(a - b) <= eps;
}

// ---------------------------------------------------------------------------
// Training Levels unit tests (bounds, rewards, appearance, and VM ArenaScanner)
// ---------------------------------------------------------------------------

struct FakeArena {
    std::vector<uint8_t> mem;
    std::uintptr_t map_type = 0x000056789ABCDEF0ull;
    bool split = false;
    bool fail_body_write = false;
    std::uintptr_t body_addr_to_fail = 0u;

    explicit FakeArena(std::size_t size = 65536u) : mem(size, 0u) {}

    [[nodiscard]] std::uintptr_t base() const noexcept {
        return reinterpret_cast<std::uintptr_t>(mem.data());
    }

    [[nodiscard]] uint8_t* ptr_at(std::uintptr_t addr) noexcept {
        return mem.data() + (addr - base());
    }

    [[nodiscard]] const uint8_t* ptr_at(std::uintptr_t addr) const noexcept {
        return mem.data() + (addr - base());
    }

    [[nodiscard]] vise_menu::training::ArenaBounds bounds() const noexcept {
        if (split) {
            return vise_menu::training::heap_bounds({base() + 0x3000u, mem.size() - 0x3000u, map_type},
                                                    {base(), 0x1000u, map_type});
        }
        return {base(), mem.size(), map_type};
    }

    static vise_menu::training::ArenaBounds query_cb(void* ctx) noexcept {
        return static_cast<const FakeArena*>(ctx)->bounds();
    }

    static bool read_cb(void* ctx, std::uintptr_t addr, void* out, std::size_t n) noexcept {
        const auto* self = static_cast<const FakeArena*>(ctx);
        if (!self->bounds().contains(addr, n)) {
            return false;
        }
        std::memcpy(out, self->ptr_at(addr), n);
        return true;
    }

    static bool replace_cb(void* ctx, std::uintptr_t addr, const void* before, const void* after, std::size_t n) noexcept {
        auto* self = static_cast<FakeArena*>(ctx);
        if (!self->bounds().contains(addr, n)) {
            return false;
        }
        if (self->fail_body_write && addr == self->body_addr_to_fail) {
            return false;
        }
        if (std::memcmp(self->ptr_at(addr), before, n) != 0) {
            return false;
        }
        std::memcpy(self->ptr_at(addr), after, n);
        return true;
    }

    [[nodiscard]] vise_menu::training::ArenaOps ops() noexcept {
        return {this, &query_cb, &read_cb, &replace_cb};
    }
};

void test_training_bounds_and_math() {
    using namespace vise_menu::training;

    CHECK(is_valid_character(0));
    CHECK(is_valid_character(1));
    CHECK(!is_valid_character(-1));
    CHECK(!is_valid_character(2));

    CHECK(character_index_from_perschar(kCharacterHashes[0]) == 0);
    CHECK(character_index_from_perschar(kCharacterHashes[1]) == 1);
    CHECK(character_index_from_perschar(0xDEADBEEFu) == -1);

    // Jason caps at index 3 (level 4) for all skills; Lucia Strength reaches index 4 (level 5).
    CHECK(highest_level_index(0, Skill::Strength) == 3);
    CHECK(highest_level_index(0, Skill::Cardio) == 3);
    CHECK(highest_level_index(0, Skill::Focus) == 3);
    CHECK(highest_level_index(1, Skill::Strength) == 4);
    CHECK(highest_level_index(1, Skill::Cardio) == 3);
    CHECK(highest_level_index(1, Skill::Focus) == 3);

    CHECK(max_sessions(Skill::Strength) == 3);
    CHECK(max_sessions(Skill::Cardio) == 3);
    CHECK(max_sessions(Skill::Focus) == 0);

    CHECK(is_allowed_value(1, Skill::Strength, {4, 0, 0}));
    CHECK(!is_allowed_value(0, Skill::Strength, {4, 0, 0}));
    CHECK(!is_allowed_value(0, Skill::Focus, {2, 10, 1}));
    CHECK(!is_allowed_value(0, Skill::Cardio, {1, -5, 0}));
    CHECK(!is_allowed_value(0, Skill::Cardio, {1, 0, 4}));

    const SkillValue clamped = clamp_skill_value(0, Skill::Strength, {9, -10, 99});
    CHECK(clamped.level == 3 && clamped.points == 0 && clamped.sessions == 3);

    // Body type presentation: 4 * strength + weight, capped at 16 for Lucia's level 5.
    CHECK(body_type_for_strength_weight(0, 0) == 0);
    CHECK(body_type_for_strength_weight(3, 3) == 15);
    CHECK(body_type_for_strength_weight(4, 0) == 16);
    CHECK(body_type_for_strength_weight(4, 3) == 16);

    // Muscle ranks: Jason 40/60/80/100; Lucia 40/60/80/90/100.
    CHECK(muscle_rank_for_strength(0, 0) == 40);
    CHECK(muscle_rank_for_strength(0, 1) == 60);
    CHECK(muscle_rank_for_strength(0, 2) == 80);
    CHECK(muscle_rank_for_strength(0, 3) == 100);
    CHECK(muscle_rank_for_strength(1, 3) == 90);
    CHECK(muscle_rank_for_strength(1, 4) == 100);
    CHECK(weight_rank_for_tier(0) == 40);
    CHECK(weight_rank_for_tier(3) == 100);

    // Rewards: +10 per regular Strength/Cardio level, 0 for Focus, 0 for Lucia special 3 <-> 4.
    CHECK(reward_steps_delta(Skill::Strength, 0, 3) == 3);
    CHECK(reward_steps_delta(Skill::Strength, 3, 4) == 0);
    CHECK(reward_steps_delta(Skill::Strength, 4, 2) == -1);
    CHECK(reward_steps_delta(Skill::Cardio, 1, 3) == 2);
    CHECK(reward_steps_delta(Skill::Focus, 0, 3) == 0);

    CHECK(compute_reward_target(100, Skill::Strength, 0, 3) == 130);
    CHECK(compute_reward_target(100, Skill::Strength, 3, 4) == -1);
    CHECK(compute_reward_target(15, Skill::Cardio, 3, 0) == 1); // clamped at 1
    CHECK(compute_reward_target(995, Skill::Strength, 0, 3) == kAttrMaxRank);
    CHECK(compute_reward_target(-1, Skill::Strength, 0, 3) == -1);
    CHECK(compute_reward_target(1001, Skill::Strength, 0, 3) == -1);

    CHECK(clamp_fitness_attr(kAttrMuscle, 150) == 100);
    CHECK(clamp_fitness_attr(kAttrWeight, -10) == 0);
    CHECK(clamp_fitness_attr(kAttrMaxHealth, 0) == 1);
    CHECK(clamp_fitness_attr(kAttrMaxStamina, 2000) == kAttrMaxRank);

    // Whole-number text parser.
    int32_t parsed = -1;
    CHECK(parse_non_negative_int("  420  ", parsed) && parsed == 420);
    CHECK(parse_non_negative_int("0", parsed) && parsed == 0);
    CHECK(!parse_non_negative_int("-1", parsed));
    CHECK(!parse_non_negative_int("12abc", parsed));
    CHECK(!parse_non_negative_int("   ", parsed));

    CharacterSnapshot snap{};
    CHECK(format_levels_summary(snap).empty());
    snap.vm_ready = true;
    snap.skills[0].level = 3;
    snap.skills[1].level = 2;
    snap.skills[2].level = 1;
    CHECK(format_levels_summary(snap) == "4 / 3 / 2");
}

void test_training_arena_scanner() {
    using namespace vise_menu::training;

    FakeArena arena(65536u);
    const std::uintptr_t base = arena.base();

    // Place a MapHeader + 4 MapEntry slots at +0x100, Owners at +0x400 / +0x500, Physiques at +0x800 / +0x900.
    const std::uintptr_t map_addr = base + 0x100u;
    const std::uintptr_t jason_owner_addr = base + 0x400u;
    const std::uintptr_t lucia_owner_addr = base + 0x500u;
    const std::uintptr_t jason_phys_addr = base + 0x800u;
    const std::uintptr_t lucia_phys_addr = base + 0x900u;

    MapHeader hdr{};
    hdr.type = arena.map_type;
    hdr.count = 2u;
    hdr.capacity = 4u;
    hdr.stride = sizeof(MapEntry);
    std::memcpy(arena.ptr_at(map_addr), &hdr, sizeof(hdr));

    MapEntry e0{1u, kCharacterHashes[0], 0u, jason_owner_addr};
    MapEntry e1{2u, kCharacterHashes[1], 0u, lucia_owner_addr};
    std::memcpy(arena.ptr_at(map_addr + sizeof(MapHeader) + 0u * sizeof(MapEntry)), &e0, sizeof(e0));
    std::memcpy(arena.ptr_at(map_addr + sizeof(MapHeader) + 1u * sizeof(MapEntry)), &e1, sizeof(e1));

    Owner jason_owner{};
    jason_owner.character = kCharacterHashes[0];
    jason_owner.index = 0u;
    jason_owner.scope = kScopeHashes[0];
    jason_owner.physique = jason_phys_addr;
    std::memcpy(arena.ptr_at(jason_owner_addr), &jason_owner, sizeof(jason_owner));

    Owner lucia_owner{};
    lucia_owner.character = kCharacterHashes[1];
    lucia_owner.index = 1u;
    lucia_owner.scope = kScopeHashes[1];
    lucia_owner.physique = lucia_phys_addr;
    std::memcpy(arena.ptr_at(lucia_owner_addr), &lucia_owner, sizeof(lucia_owner));

    Record jason_rec{};
    jason_rec.character = kCharacterHashes[0];
    jason_rec.weight = 1;
    jason_rec.strength = {1, 50, 2};
    jason_rec.cardio = {0, 10, 1};
    jason_rec.focus_level = 2;
    jason_rec.focus_points = 75;
    jason_rec.body = body_type_for_strength_weight(1, 1);
    std::memcpy(arena.ptr_at(jason_phys_addr + sizeof(std::uintptr_t)), &jason_rec, sizeof(jason_rec));

    Record lucia_rec{};
    lucia_rec.character = kCharacterHashes[1];
    lucia_rec.weight = 2;
    lucia_rec.strength = {3, 0, 0};
    lucia_rec.cardio = {2, 30, 1};
    lucia_rec.focus_level = 1;
    lucia_rec.focus_points = 20;
    lucia_rec.body = body_type_for_strength_weight(3, 2);
    std::memcpy(arena.ptr_at(lucia_phys_addr + sizeof(std::uintptr_t)), &lucia_rec, sizeof(lucia_rec));

    ArenaScanner scanner;
    const ArenaOps ops = arena.ops();

    // Idle check: wanted_mask == 0 scans 0 bytes!
    CHECK(scanner.poll(1.0, 0u, true, ops) == 0u);
    CHECK(scanner.total_scanned_bytes() == 0u);

    // Locate both characters.
    const unsigned mask = scanner.poll(1.0, 0x3u, true, ops);
    CHECK(mask == 0x3u);
    CHECK(scanner.total_scanned_bytes() == 65536u);

    // Subsequent poll when both are already bound scans 0 additional bytes!
    scanner.reset_scanned_bytes();
    CHECK(scanner.poll(2.0, 0x3u, true, ops) == 0x3u);
    CHECK(scanner.total_scanned_bytes() == 0u);

    // Read skills back accurately.
    SkillValue sv{};
    CHECK(scanner.read_skill(0, Skill::Strength, sv, ops) && (sv == SkillValue{1, 50, 2}));
    CHECK(scanner.read_skill(0, Skill::Focus, sv, ops) && (sv == SkillValue{2, 75, 0}));
    CHECK(scanner.read_skill(1, Skill::Strength, sv, ops) && (sv == SkillValue{3, 0, 0}));

    // Write Lucia special strength index 4 -> updates body type to 16!
    const WriteResult w1 = scanner.write_skill(1, Skill::Strength, {4, 0, 0}, ops);
    CHECK(w1.ok && w1.level_changed && w1.old_value.level == 3 && w1.new_value.level == 4);
    Record after_lucia{};
    std::memcpy(&after_lucia, arena.ptr_at(lucia_phys_addr + sizeof(std::uintptr_t)), sizeof(after_lucia));
    CHECK(after_lucia.strength.level == 4);
    CHECK(after_lucia.body == 16);

    // Write rollback test: if body write fails, strength field must roll back cleanly.
    arena.fail_body_write = true;
    arena.body_addr_to_fail = jason_phys_addr + sizeof(std::uintptr_t) + offsetof(Record, body);
    const WriteResult w_fail = scanner.write_skill(0, Skill::Strength, {3, 0, 0}, ops);
    CHECK(!w_fail.ok);
    CHECK(scanner.read_skill(0, Skill::Strength, sv, ops) && (sv == SkillValue{1, 50, 2}));
    arena.fail_body_write = false;

    // The entries array can be promoted separately from its owners. Its
    // class carries GC bits and the four bytes after the key are padding.
    arena.split = true;
    hdr.type |= 0xA500000000000000ull;
    e0.padding = 0xFFFFFFFFu;
    e1.padding = 0xCCCCCCCCu;
    const auto promoted = base + 0x3100u;
    std::memset(arena.ptr_at(map_addr), 0, sizeof(hdr));
    std::memcpy(arena.ptr_at(promoted), &hdr, sizeof(hdr));
    std::memcpy(arena.ptr_at(promoted + sizeof(hdr)), &e0, sizeof(e0));
    std::memcpy(arena.ptr_at(promoted + sizeof(hdr) + sizeof(e0)), &e1, sizeof(e1));
    CHECK(!scanner.write_skill(0, Skill::Strength, {2, 0, 0}, ops).ok); // stale bounds
    scanner.reset_scanned_bytes();
    CHECK(scanner.poll(2.1, 3u, true, ops) == 3u);
    CHECK(scanner.total_scanned_bytes() == arena.mem.size() - 0x2000u);
    CHECK(scanner.write_skill(0, Skill::Strength, {2, 0, 0}, ops).ok);
    CHECK(scanner.write_skill(1, Skill::Cardio, {3, 0, 0}, ops).ok);
    CHECK(scanner.read_skill(0, Skill::Strength, sv, ops) && sv.level == 2);
    CHECK(scanner.read_skill(1, Skill::Cardio, sv, ops) && sv.level == 3);
    CHECK(scanner.poll(2.2, 3u, false, ops) == 0u);
    CHECK(!scanner.write_skill(1, Skill::Focus, {1, 0, 0}, ops).ok);
    CHECK(scanner.poll(2.3, 3u, true, ops) == 3u);

    // Ambiguity rejection: add a second distinct Owner/Physique for Jason in slot 2 and rescan.
    const std::uintptr_t jason_owner2_addr = base + 0x600u;
    const std::uintptr_t jason_phys2_addr = base + 0xA00u;
    Owner jason_owner2 = jason_owner;
    jason_owner2.physique = jason_phys2_addr;
    std::memcpy(arena.ptr_at(jason_owner2_addr), &jason_owner2, sizeof(jason_owner2));
    std::memcpy(arena.ptr_at(jason_phys2_addr + sizeof(std::uintptr_t)), &jason_rec, sizeof(jason_rec));
    MapEntry e2{3u, kCharacterHashes[0], 0u, jason_owner2_addr};
    std::memcpy(arena.ptr_at(promoted + sizeof(MapHeader) + 2u * sizeof(MapEntry)), &e2, sizeof(e2));

    scanner.forget();
    const unsigned mask_ambig = scanner.poll(5.0, 0x3u, true, ops);
    CHECK((mask_ambig & 1u) == 0u); // Jason rejected as ambiguous
    CHECK((mask_ambig & 2u) != 0u); // Lucia still cleanly bound
}

void test_training_query_budget_and_scan_cap() {
    using namespace vise_menu::training;

    constexpr std::uintptr_t kBase = 0x200000000ull;
    constexpr std::size_t kRegion = 512u * 1024u;
    constexpr int kRegionCount = 8; // 4 MiB, four budget-sized steps
    constexpr std::size_t kSize = kRegion * static_cast<std::size_t>(kRegionCount);
    const ArenaBounds full{kBase, kSize, 0x1111u};

    ArenaQueryCache cache;
    std::size_t probes = 0u;
    auto run = [&](std::uint64_t now, const ArenaBounds& candidate, std::uintptr_t region_base) {
        probes = 0u;
        ArenaQueryCache::Stats stats{};
        const ArenaBounds got = cache.poll(
            candidate, now,
            [&](std::uintptr_t cursor) {
                ++probes;
                ArenaRegionProbe probe{};
                if (cursor < region_base || cursor >= region_base + kSize) {
                    return probe;
                }
                const std::size_t off = static_cast<std::size_t>(cursor - region_base);
                const std::size_t index = off / kRegion;
                probe.acceptable = true;
                probe.begin = region_base + index * kRegion;
                probe.end = probe.begin + kRegion;
                return probe;
            },
            &stats);
        CHECK(stats.probes == probes);
        CHECK(stats.bytes_probed <= kArenaScanBudgetBytes);
        CHECK(probes <= kArenaScanBudgetBytes / kRegion);
        return got;
    };

    // 1 MiB per poll, nothing published until the 4 MiB cover is finished.
    CHECK(!run(0u, full, kBase).valid());
    CHECK(probes == 2u);
    CHECK(cache.cached_region_count() == 2u);
    CHECK(cache.cached_prefix_end() == kBase + kArenaScanBudgetBytes);
    CHECK(!cache.published());
    CHECK(!run(30u, full, kBase).valid());
    CHECK(probes == 2u);
    CHECK(!run(60u, full, kBase).valid());
    CHECK(probes == 2u);
    CHECK(run(90u, full, kBase) == full);
    CHECK(probes == 2u);
    CHECK(cache.published());
    CHECK(cache.cached_region_count() == static_cast<std::size_t>(kRegionCount));

    // Skill watch / lock polls (30 ms, then 500 ms) must not probe again inside the TTL.
    for (int i = 1; i <= 30; ++i) {
        CHECK(run(90u + static_cast<std::uint64_t>(i) * 30u, full, kBase) == full);
        CHECK(probes == 0u);
    }
    CHECK(run(90u + 999u, full, kBase) == full);
    CHECK(probes == 0u);

    // TTL expiry rechecks at most one budget, and still serves the last cover.
    CHECK(run(90u + 1000u, full, kBase) == full);
    CHECK(probes == 2u);
    CHECK(cache.cached_prefix_end() == kBase + kArenaScanBudgetBytes);
    CHECK(run(90u + 1030u, full, kBase) == full);
    CHECK(probes == 2u);
    CHECK(run(90u + 1060u, full, kBase) == full);
    CHECK(probes == 2u);
    CHECK(run(90u + 1090u, full, kBase) == full);
    CHECK(probes == 2u);
    CHECK(run(90u + 1120u, full, kBase) == full);
    CHECK(probes == 0u);

    // A different arena drops the cover and starts a budgeted walk.
    constexpr std::uintptr_t kMoved = kBase + 0x10000000ull;
    const ArenaBounds moved{kMoved, kSize, full.map_type};
    CHECK(!run(5000u, moved, kMoved).valid());
    CHECK(probes == 2u);
    CHECK(!cache.published());
    CHECK(cache.cached_prefix_end() == kMoved + kArenaScanBudgetBytes);

    // Finish it, then a read fault inside the arena throws the cache away.
    CHECK(!run(5030u, moved, kMoved).valid());
    CHECK(!run(5060u, moved, kMoved).valid());
    CHECK(run(5090u, moved, kMoved) == moved);
    CHECK(run(5100u, moved, kMoved) == moved);
    CHECK(probes == 0u);
    cache.note_read_fault(kMoved + 32u, 4u);
    CHECK(!cache.published());
    CHECK(!run(5101u, moved, kMoved).valid());
    CHECK(probes == 2u);

    // A fault outside the arena leaves a fresh cover alone.
    CHECK(!run(5200u, moved, kMoved).valid());
    CHECK(!run(5230u, moved, kMoved).valid());
    CHECK(run(5260u, moved, kMoved) == moved);
    cache.note_read_fault(kMoved + kSize, 4u);
    cache.note_read_fault(0x1000u, 4u);
    CHECK(run(5261u, moved, kMoved) == moved);
    CHECK(probes == 0u);

    // One query that already describes more than the budget is kept, and the
    // following region waits for the next poll.
    ArenaQueryCache wide;
    constexpr std::size_t kWide = kArenaScanBudgetBytes + (kArenaScanBudgetBytes / 2u);
    constexpr std::size_t kTail = kArenaScanBudgetBytes / 2u;
    const ArenaBounds wide_bounds{kBase, kWide + kTail, 0x2222u};
    probes = 0u;
    ArenaQueryCache::Stats wide_stats{};
    const ArenaBounds wide_first = wide.poll(
        wide_bounds, 1u,
        [&](std::uintptr_t cursor) {
            ++probes;
            ArenaRegionProbe probe{};
            probe.acceptable = true;
            probe.begin = cursor;
            probe.end = cursor < kBase + kWide ? (kBase + kWide) : (kBase + kWide + kTail);
            return probe;
        },
        &wide_stats);
    CHECK(!wide_first.valid());
    CHECK(probes == 1u);
    CHECK(wide_stats.bytes_probed == kWide);
    CHECK(wide.cached_prefix_end() == kBase + kWide);
    const ArenaBounds wide_done = wide.poll(
        wide_bounds, 2u,
        [&](std::uintptr_t cursor) {
            ++probes;
            ArenaRegionProbe probe{};
            probe.acceptable = true;
            probe.begin = cursor;
            probe.end = kBase + kWide + kTail;
            return probe;
        },
        &wide_stats);
    CHECK(wide_done == wide_bounds);
    CHECK(probes == 2u);
    CHECK(wide_stats.probes == 1u);
    CHECK(wide_stats.bytes_probed == kTail);

    // A hole, or a probe that throws, drops whatever was cached.
    ArenaQueryCache broken;
    const ArenaBounds hole_bounds{kBase, kArenaScanBudgetBytes, 0x3333u};
    const ArenaBounds hole = broken.poll(hole_bounds, 1u, [](std::uintptr_t cursor) {
        ArenaRegionProbe probe{};
        probe.acceptable = true;
        probe.begin = cursor + 1u;
        probe.end = cursor + 4096u;
        return probe;
    });
    CHECK(!hole.valid());
    CHECK(!broken.published());
    CHECK(broken.cached_region_count() == 0u);
    const ArenaBounds threw = broken.poll(hole_bounds, 2u, [](std::uintptr_t) -> ArenaRegionProbe {
        throw std::bad_alloc();
    });
    CHECK(!threw.valid());
    CHECK(!broken.published());

    // Reserved pages between writable blocks and a separate generation
    // must never be probed as records or treated as a failed heap query.
    ArenaQueryCache split_cache;
    const auto split = heap_bounds({kBase + 0x9000u, 0x1000u, 9u}, {kBase, 0x3000u, 9u});
    CHECK(heap_bounds({kBase, 0x3000u, 9u}, {kBase + 0x1000u, 0x1000u, 9u}).size == 0x3000u);
    CHECK(split_cache.poll(split, 0u, [](std::uintptr_t p) {
        return ArenaRegionProbe{true, p, p + 0x1000u, p != kBase + 0x1000u};
    }) == split);
    bool writable = false;
    CHECK(split_cache.run_length(kBase, 8192u, writable) == 4096u && writable);
    CHECK(split_cache.run_length(kBase + 0x1000u, 8192u, writable) == 4096u && !writable);
    CHECK(split_cache.run_length(kBase + 0x4000u, 8u, writable) == 0u);
    CHECK(split_cache.run_length(kBase + 0x9000u, 8u, writable) == 8u && writable);

    // Byte scan stays inside the same 1 MiB budget on an arena larger than one poll.
    FakeArena arena(kArenaScanBudgetBytes * 2u);
    ArenaScanner scanner;
    const ArenaOps ops = arena.ops();
    CHECK(scanner.poll(1.0, 0x3u, true, ops) == 0u);
    CHECK(scanner.total_scanned_bytes() == kArenaScanBudgetBytes);
    scanner.reset_scanned_bytes();
    CHECK(scanner.poll(1.1, 0x3u, true, ops) == 0u);
    CHECK(scanner.total_scanned_bytes() == kArenaScanBudgetBytes);
    scanner.reset_scanned_bytes();
    CHECK(scanner.poll(1.2, 0x3u, true, ops) == 0u);
    CHECK(scanner.total_scanned_bytes() == 0u);
}

// ---------------------------------------------------------------------------
// Sandbox Toys unit tests (physics impulses, tornado, black hole, dash, clamps)
// ---------------------------------------------------------------------------

void test_sandbox_physics_and_clamps() {
    using namespace vise_menu::sandbox;

    // 1. Push-away impulse attenuation & zero-distance safety.
    const vise::Vec3 imp_near = compute_push_away_impulse({1.0f, 0.0f, 0.0f}, {0.0f, 0.0f, 0.0f}, 10.0f, 40.0f, 0.5f);
    CHECK(approx(imp_near.x, 38.0f, 0.1f));
    CHECK(approx(imp_near.y, 0.0f, 0.01f));
    CHECK(approx(imp_near.z, 19.0f, 0.1f));

    const vise::Vec3 imp_edge = compute_push_away_impulse({10.0f, 0.0f, 0.0f}, {0.0f, 0.0f, 0.0f}, 10.0f, 40.0f, 0.25f);
    CHECK(approx(imp_edge.x, 20.0f, 0.1f)); // 50% attenuation at radius edge
    CHECK(approx(imp_edge.z, 5.0f, 0.1f));

    const vise::Vec3 imp_same = compute_push_away_impulse({5.0f, 5.0f, 0.0f}, {5.0f, 5.0f, 0.0f}, 10.0f, 20.0f, 0.5f);
    CHECK(approx(imp_same.x, 0.0f) && approx(imp_same.y, 20.0f) && approx(imp_same.z, 10.0f));

    const float nan_val = std::numeric_limits<float>::quiet_NaN();
    const vise::Vec3 imp_nan = compute_push_away_impulse({nan_val, 0.0f, 0.0f}, {0.0f, 0.0f, 0.0f}, 10.0f, 20.0f, 0.5f);
    CHECK(approx(imp_nan.x, 0.0f) && approx(imp_nan.y, 0.0f) && approx(imp_nan.z, 0.0f));

    // 2. Tornado steering, top fling, and PTFX arm scaling.
    CHECK(compute_tornado_arm_count(5.0f) == 5);
    CHECK(compute_tornado_arm_count(10.0f) == 15);
    CHECK(compute_tornado_arm_count(50.0f) == kMaxTornadoArms);
    CHECK(compute_tornado_arm_count(1.0f) >= kMinTornadoArms);
    CHECK(approx(compute_tornado_level_share(0), 0.04f));
    CHECK(approx(compute_tornado_level_share(3), 0.90f));

    const TornadoSteerResult ts_mid = compute_tornado_velocity(
        {10.0f, 0.0f, 10.0f}, {0.0f, 0.0f, 0.0f}, 20.0f, 40.0f, 25.0f, 12.0f, {2.0f, 0.0f, 0.0f});
    CHECK(!ts_mid.escaped && !ts_mid.flung_out_top);
    CHECK(approx(ts_mid.velocity.y, 25.0f, 0.5f)); // tangential spin (+Y at +X)
    CHECK(approx(ts_mid.velocity.z, 12.0f, 0.01f));

    const TornadoSteerResult ts_top = compute_tornado_velocity(
        {5.0f, 0.0f, 50.0f}, {0.0f, 0.0f, 0.0f}, 20.0f, 40.0f, 25.0f, 12.0f, {});
    CHECK(ts_top.escaped && ts_top.flung_out_top);
    CHECK(approx(ts_top.velocity.x, 20.0f, 0.1f));
    CHECK(approx(ts_top.velocity.z, 4.0f, 0.01f));

    const TornadoSteerResult ts_far = compute_tornado_velocity(
        {100.0f, 0.0f, 5.0f}, {0.0f, 0.0f, 0.0f}, 20.0f, 40.0f, 25.0f, 12.0f, {});
    CHECK(ts_far.escaped && !ts_far.flung_out_top);

    // 3. Black hole pull, swirl, core capture, and escape.
    const BlackHoleSteerResult bh_pull = compute_black_hole_velocity(
        {20.0f, 0.0f, 10.0f}, {0.0f, 0.0f, 10.0f}, 40.0f, 20.0f, 0.3f, 3.0f);
    CHECK(!bh_pull.in_core && !bh_pull.escaped);
    CHECK(bh_pull.velocity.x < -10.0f); // pulls toward -X
    CHECK(bh_pull.velocity.y < -2.0f);  // swirl perpendicular component

    const BlackHoleSteerResult bh_core = compute_black_hole_velocity(
        {1.0f, 0.0f, 10.0f}, {0.0f, 0.0f, 10.0f}, 40.0f, 20.0f, 0.3f, 3.0f);
    CHECK(bh_core.in_core && !bh_core.escaped);

    const BlackHoleSteerResult bh_esc = compute_black_hole_velocity(
        {60.0f, 0.0f, 10.0f}, {0.0f, 0.0f, 10.0f}, 40.0f, 20.0f, 0.3f, 3.0f);
    CHECK(bh_esc.escaped && !bh_esc.in_core);

    // 4. Low-gravity downward impulse calibration.
    CHECK(approx(compute_low_grav_down_impulse(25, 0.04), 9.8f * 0.25f * 0.04f, 1e-4f));
    CHECK(approx(compute_low_grav_down_impulse(0, 0.05), 0.0f));
    CHECK(approx(compute_low_grav_down_impulse(200, 1.0), 9.8f * 0.1f, 1e-3f)); // clamped pct=100, dt=0.1

    // 5. Ejector speed ramp.
    CHECK(approx(compute_eject_speed_ramp(0.0, 40.0f), 16.0f, 0.05f));
    CHECK(approx(compute_eject_speed_ramp(0.05, 40.0f), 28.0f, 0.05f));
    CHECK(approx(compute_eject_speed_ramp(0.20, 40.0f), 40.0f, 0.05f));

    // 6. Dash wall stop & min-distance guard.
    const DashPlan d_clear = compute_dash_target({0.0f, 0.0f, 5.0f}, {0.0f, 2.0f, 0.0f}, 12.0f, false, 0.0f);
    CHECK(d_clear.valid && !d_clear.stopped_by_wall && approx(d_clear.distance, 12.0f) && approx(d_clear.target.y, 12.0f));

    const DashPlan d_wall = compute_dash_target({0.0f, 0.0f, 5.0f}, {1.0f, 0.0f, 0.0f}, 12.0f, true, 5.0f);
    CHECK(d_wall.valid && d_wall.stopped_by_wall && approx(d_wall.distance, 4.4f) && approx(d_wall.target.x, 4.4f));

    const DashPlan d_blocked = compute_dash_target({0.0f, 0.0f, 5.0f}, {1.0f, 0.0f, 0.0f}, 12.0f, true, 0.8f);
    CHECK(!d_blocked.valid);

    // 7. Ring spawn offset (safe inner radius respected).
    const vise::Vec3 off_min = compute_ring_spawn_offset(0.0f, 0.0f, 12.0f, 60.0f);
    const vise::Vec3 off_max = compute_ring_spawn_offset(0.0f, 1.0f, 12.0f, 60.0f);
    CHECK(approx(off_min.x, 12.0f, 0.05f) && approx(off_max.x, 60.0f, 0.05f));

    // 8. Config sanitizer & active toggle counter.
    SandboxConfig bad{};
    bad.wave_radius = nan_val;
    bad.hole_swirl = 999.0f;
    bad.meteor_radius = 20.0f;
    bad.meteor_safe_radius = 50.0f;
    bad.freeze_gun = true;
    bad.gravity_gun = true;
    bad.tornado = true;
    bad.black_hole = true;
    const SandboxConfig clean = sanitize_sandbox_config(bad);
    CHECK(approx(clean.wave_radius, 15.0f));
    CHECK(approx(clean.hole_swirl, 1.5f));
    CHECK(clean.meteor_safe_radius <= clean.meteor_radius - 5.0f);
    CHECK(clean.freeze_gun && !clean.gravity_gun); // mutually exclusive
    CHECK(count_active_toggles(clean) == 3);
}

void test_vehicle_cannon_wake_ring_and_cooldown() {
    using namespace vise_menu::sandbox;

    CHECK(kVehicleCannonMaxActive >= 6 && kVehicleCannonMaxActive <= 8);
    CHECK(kVehicleCannonShotCooldownSec == 0.350);
    CHECK(!kVehicleCannonScansVehiclePool);
    CHECK(!vehicle_cannon_pool_scan_per_tick());

    CHECK(cannon_slots_to_free(0u) == 0);
    CHECK(cannon_slots_to_free(static_cast<std::size_t>(kVehicleCannonMaxActive) - 1u) == 0);
    CHECK(cannon_slots_to_free(static_cast<std::size_t>(kVehicleCannonMaxActive)) == 1);
    CHECK(cannon_slots_to_free(static_cast<std::size_t>(kVehicleCannonMaxActive) + 1u) == 2);

    CHECK(cannon_shot_allowed(0.0));
    CHECK(cannon_shot_allowed(-0.01));
    CHECK(!cannon_shot_allowed(kVehicleCannonShotCooldownSec));
    CHECK(cannon_cooldown_remaining(kVehicleCannonShotCooldownSec, 0.0) == kVehicleCannonShotCooldownSec);
    CHECK(cannon_cooldown_remaining(kVehicleCannonShotCooldownSec, -1.0) == kVehicleCannonShotCooldownSec);
    CHECK(cannon_cooldown_remaining(0.10, 0.10) == 0.0);
    CHECK(cannon_cooldown_remaining(kVehicleCannonShotCooldownSec, 0.100) ==
          kVehicleCannonShotCooldownSec - 0.100);

    const vise::Vec3 flat = compute_vehicle_cannon_velocity({0.0f, 1.0f, 0.0f});
    CHECK(approx(flat.x, 0.0f) && approx(flat.y, kVehicleCannonLaunchSpeedMps));
    CHECK(approx(flat.z, kVehicleCannonUpArcMps));
    const vise::Vec3 down = compute_vehicle_cannon_velocity({0.0f, 1.0f, -4.0f});
    CHECK(approx(down.y, kVehicleCannonLaunchSpeedMps));
    CHECK(approx(down.z, kVehicleCannonUpArcMps));
    const float missing = std::numeric_limits<float>::quiet_NaN();
    const vise::Vec3 bad = compute_vehicle_cannon_velocity({missing, 0.0f, 0.0f});
    CHECK(approx(bad.y, kVehicleCannonLaunchSpeedMps));
    CHECK(approx(bad.z, kVehicleCannonUpArcMps));

    // Controllable launch speed + pitch lift + sanitizer bounds.
    CHECK(approx(sanitize_vehicle_cannon_speed(10.0f), kVehicleCannonMinLaunchSpeedMps));
    CHECK(approx(sanitize_vehicle_cannon_speed(500.0f), kVehicleCannonMaxLaunchSpeedMps));
    CHECK(approx(sanitize_vehicle_cannon_speed(missing), kVehicleCannonLaunchSpeedMps));
    CHECK(approx(sanitize_vehicle_cannon_pitch_lift(-5.0f), kVehicleCannonMinPitchLiftMps));
    CHECK(approx(sanitize_vehicle_cannon_pitch_lift(99.0f), kVehicleCannonMaxPitchLiftMps));
    CHECK(approx(sanitize_vehicle_cannon_pitch_lift(missing), kVehicleCannonUpArcMps));

    const vise::Vec3 custom = compute_vehicle_cannon_velocity({0.0f, 0.8f, 0.6f}, 120.0f, 18.0f);
    CHECK(approx(custom.x, 0.0f));
    CHECK(approx(custom.y, 96.0f));
    CHECK(approx(custom.z, 90.0f));
    const vise::Vec3 zero_lift = compute_vehicle_cannon_velocity({0.0f, 1.0f, 0.0f}, 45.0f, 0.0f);
    CHECK(approx(zero_lift.y, 45.0f) && approx(zero_lift.z, 0.0f));

    // Model hash lookup clamping.
    CHECK(vehicle_cannon_model_hash(-3) == kVehicleCannonModelHashes[0]);
    CHECK(vehicle_cannon_model_hash(0) == kVehicleCannonModelHashes[0]);
    CHECK(vehicle_cannon_model_hash(2) == kVehicleCannonModelHashes[2]);
    CHECK(vehicle_cannon_model_hash(99) == kVehicleCannonModelHashes.back());

    // Active sandbox toggle names stay 1-to-1 with count_active_toggles.
    SandboxConfig sbx{};
    CHECK(active_toggle_names(sbx).empty());
    sbx.force_field = true;
    sbx.tornado = true;
    sbx.black_hole = true;
    sbx.freeze_gun = true;
    const auto names = active_toggle_names(sbx);
    CHECK(names.size() == static_cast<std::size_t>(count_active_toggles(sbx)));
    CHECK(names.size() == 4u);
    CHECK(std::string_view(names[0]) == "force_field");
    CHECK(std::string_view(names[1]) == "tornado");
    CHECK(std::string_view(names[2]) == "black_hole");
    CHECK(std::string_view(names[3]) == "freeze_gun");

    struct Ops {
        std::vector<std::string> calls;
        void set_mission_entity(bool, bool) { calls.emplace_back("mission"); }
        void load_collision(bool) { calls.emplace_back("load_collision"); }
        void clear_freeze_waiting_on_collision(bool on) {
            calls.emplace_back(on ? "freeze_wait_on" : "freeze_wait_off");
        }
        void enable_collision(bool on, bool, bool) { calls.emplace_back(on ? "collision_on" : "collision_off"); }
        void unfreeze(bool frozen) { calls.emplace_back(frozen ? "frozen" : "unfrozen"); }
        void set_dynamic(bool on) { calls.emplace_back(on ? "dynamic" : "kinematic"); }
        void set_entity_gravity(bool) { calls.emplace_back("entity_gravity"); }
        void set_vehicle_gravity(bool) { calls.emplace_back("vehicle_gravity"); }
        void activate_physics() { calls.emplace_back("activate_physics"); }
        void set_engine_on(bool, bool, bool) { calls.emplace_back("engine"); }
        void set_forward_speed(float, bool) { calls.emplace_back("forward_speed"); }
        void set_velocity(vise::Vec3 vel) {
            calls.emplace_back("velocity");
            CHECK(approx(vel.y, kVehicleCannonLaunchSpeedMps));
            CHECK(approx(vel.z, kVehicleCannonUpArcMps));
        }
        void apply_launch_impulse(vise::Vec3) { calls.emplace_back("impulse"); }
    };

    const char* kOrder[] = {
        "mission", "load_collision", "freeze_wait_off", "collision_on", "unfrozen",
        "dynamic", "entity_gravity", "vehicle_gravity", "activate_physics", "engine",
        "forward_speed", "velocity", "impulse",
    };
    Ops wake;
    run_vehicle_cannon_wake(wake, flat, true);
    CHECK(wake.calls.size() == sizeof(kOrder) / sizeof(kOrder[0]));
    for (std::size_t i = 0; i < wake.calls.size() && i < sizeof(kOrder) / sizeof(kOrder[0]); ++i) {
        CHECK(wake.calls[i] == kOrder[i]);
    }
    CHECK(std::find(wake.calls.begin(), wake.calls.end(), "heading") == wake.calls.end());
    const auto speed_at = std::find(wake.calls.begin(), wake.calls.end(), "forward_speed");
    const auto vel_at = std::find(wake.calls.begin(), wake.calls.end(), "velocity");
    CHECK(speed_at != wake.calls.end() && vel_at != wake.calls.end() && speed_at < vel_at);

    Ops again;
    run_vehicle_cannon_wake(again, flat, false);
    CHECK(std::find(again.calls.begin(), again.calls.end(), "impulse") == again.calls.end());
    CHECK(std::find(again.calls.begin(), again.calls.end(), "velocity") != again.calls.end());
    CHECK(std::find(again.calls.begin(), again.calls.end(), "heading") == again.calls.end());
}

} // namespace

int main(int argc, char** argv) {
    const std::string_view suite = (argc >= 2 && argv[1] != nullptr) ? std::string_view(argv[1]) : std::string_view("all");
    if (suite == "all" || suite == "training") {
        test_training_bounds_and_math();
        test_training_arena_scanner();
        test_training_query_budget_and_scan_cap();
    }
    if (suite == "all" || suite == "sandbox") {
        test_sandbox_physics_and_clamps();
        test_vehicle_cannon_wake_ring_and_cooldown();
    }
    if (g_failures != 0) {
        std::fprintf(stderr, "vise_menu_kerosene_ports_tests FAILED (%d failure(s))\n", g_failures);
        return 1;
    }
    std::printf("vise_menu_kerosene_ports_tests (%.*s) PASS\n",
                static_cast<int>(suite.size()), suite.data());
    return 0;
}
