// Story Training Levels & Health/Fitness (Jason & Lucia) for VI 1.0.2.1.
// Attribution (MIT License): ACDevkit/Kerosene (src/training_data.cpp,
// src/training_menu.cpp; Daniel210191 PR #134, codeApe-7 PR #160, Syarx PR #100).

#include "trainer.hpp"

#include "menu_rows.hpp"
#include "scarlett_runtime.hpp"

#ifdef _WIN32
#include <windows.h>
#else
#include "vise_menu_platform.hpp"
#include "vise_menu_win32.hpp"
using namespace vise_menu::win32;
#endif
#include <vise/text_messages.hpp>

#include <algorithm>
#include <array>
#include <cstdio>
#include <cstring>
#include <string>

namespace vise_menu {
namespace {

using namespace training;

constexpr std::array<Skill, kSkillCount> kAllSkills = {{
    Skill::Strength, Skill::Cardio, Skill::Focus,
}};

constexpr std::array<const char*, kSkillCount> kLevelLabels = {{
    "Strength Level", "Cardio Level", "Focus Level",
}};

constexpr std::array<const char*, kSkillCount> kPointsLabels = {{
    "Strength Points", "Cardio Points", "Focus Points",
}};

constexpr std::array<const char*, kSkillCount> kLockLabels = {{
    "Lock Strength", "Lock Cardio", "Lock Focus",
}};

#ifdef _WIN32
ArenaQueryCache& live_arena_query_cache() noexcept {
    static ArenaQueryCache cache;
    return cache;
}

bool win32_read_bytes(void* /*ctx*/, std::uintptr_t addr, void* out, std::size_t n) noexcept {
    if (addr < 0x10000u || out == nullptr || n == 0u) {
        return false;
    }
    SIZE_T got = 0;
    const bool ok = ReadProcessMemory(GetCurrentProcess(), reinterpret_cast<const void*>(addr), out, n, &got) != 0 &&
                    got == n;
    if (!ok) {
        // A failed read inside the arena means the cached region cover is stale.
        live_arena_query_cache().note_read_fault(addr, n);
    }
    return ok;
}

bool win32_replace_bytes(void* /*ctx*/, std::uintptr_t addr, const void* before, const void* after, std::size_t n) noexcept {
    if (addr < 0x10000u || before == nullptr || after == nullptr || n == 0u || n > sizeof(SkillValue)) {
        return false;
    }
    unsigned char current[sizeof(SkillValue)]{};
    SIZE_T got = 0;
    auto* dest = reinterpret_cast<void*>(addr);
    if (ReadProcessMemory(GetCurrentProcess(), dest, current, n, &got) == 0 || got != n) {
        live_arena_query_cache().note_read_fault(addr, n);
        return false;
    }
    return std::memcmp(before, current, n) == 0 &&
           WriteProcessMemory(GetCurrentProcess(), dest, after, n, &got) != 0 && got == n;
}

// A scan may straddle a reserved run. Zero just that part of the search
// buffer. A real read failure still invalidates the entire pass.
bool win32_scan_bytes(void*, std::uintptr_t addr, void* out, std::size_t n) noexcept {
    auto* dest = static_cast<unsigned char*>(out);
    while (n != 0u) {
        bool writable = false;
        const auto step = live_arena_query_cache().run_length(addr, n, writable);
        if (!step) return false;
        if (writable) {
            if (!win32_read_bytes(nullptr, addr, dest, step)) return false;
        } else {
            std::memset(dest, 0, step);
        }
        addr += step;
        dest += step;
        n -= step;
    }
    return true;
}

bool win32_read_record(void*, std::uintptr_t addr, void* out, std::size_t n) noexcept {
    std::size_t checked = 0u;
    while (checked < n) {
        bool writable = false;
        const auto step = live_arena_query_cache().run_length(addr + checked, n - checked, writable);
        if (!step || !writable) return false;
        checked += step;
    }
    return win32_read_bytes(nullptr, addr, out, n);
}

ArenaBounds win32_query_arena(void*) noexcept {
    namespace heap = vise::core::script_heap;
    const auto image = scarlett::game_image_base();
    std::uintptr_t young = 0u, old = 0u;
    ArenaBounds candidate{};
    if (image &&
        win32_read_bytes(nullptr, image + kYoungHeapRva, &young, sizeof(young)) &&
        win32_read_bytes(nullptr, image + kOldHeapRva, &old, sizeof(old)) &&
        young >= 0x10000u && old >= 0x10000u && ((young | old) & 7u) == 0u) {
        candidate = heap_bounds({young, heap::young_last + 1u, image + kMapTypeRva},
                                {old, heap::span, image + kMapTypeRva});
    }
    try {
        return live_arena_query_cache().poll(
            candidate, GetTickCount64(), [=](std::uintptr_t cursor) noexcept {
                MEMORY_BASIC_INFORMATION region{};
                if (!VirtualQuery(reinterpret_cast<const void*>(cursor), &region, sizeof(region)))
                    return ArenaRegionProbe{};
                const auto begin = reinterpret_cast<std::uintptr_t>(region.BaseAddress);
                const auto allocation = reinterpret_cast<std::uintptr_t>(region.AllocationBase);
                // Never follow the fixed GC window into an unrelated allocation.
                const bool belongs = (allocation <= young && young <= cursor && cursor - young <= heap::young_last) ||
                                     (allocation <= old && old <= cursor && cursor - old < heap::span);
                const bool writable = belongs && region.State == MEM_COMMIT &&
                    (region.Type == MEM_PRIVATE || region.Type == MEM_MAPPED) &&
                    !(region.Protect & (PAGE_GUARD | PAGE_NOACCESS)) &&
                    (region.Protect & (PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE)) != 0u;
                return ArenaRegionProbe{true, begin, begin + region.RegionSize, writable};
            });
    } catch (...) {
        live_arena_query_cache().invalidate();
        return {};
    }
}

ArenaOps make_live_arena_ops() noexcept {
    ArenaOps ops{};
    ops.query_arena = &win32_query_arena;
    ops.read_bytes = &win32_read_record;
    ops.scan_bytes = &win32_scan_bytes;
    ops.replace_bytes = &win32_replace_bytes;
    return ops;
}
#else
// PengVIn: game memory goes through the host's guarded read/write, which fail cleanly on
// unmapped or protected pages as ReadProcessMemory/WriteProcessMemory do.
ArenaQueryCache& live_arena_query_cache() noexcept {
    static ArenaQueryCache cache;
    return cache;
}

bool pengvin_read_bytes(void* /*ctx*/, std::uintptr_t addr, void* out, std::size_t n) noexcept {
    if (addr < 0x10000u || out == nullptr || n == 0u) {
        return false;
    }
    const bool ok = platform::read(addr, out, n);
    if (!ok) {
        // A failed read inside the arena means the cached region cover is stale.
        live_arena_query_cache().note_read_fault(addr, n);
    }
    return ok;
}

bool pengvin_replace_bytes(void* /*ctx*/, std::uintptr_t addr, const void* before, const void* after, std::size_t n) noexcept {
    if (addr < 0x10000u || before == nullptr || after == nullptr || n == 0u || n > sizeof(SkillValue)) {
        return false;
    }
    unsigned char current[sizeof(SkillValue)]{};
    if (!platform::read(addr, current, n)) {
        live_arena_query_cache().note_read_fault(addr, n);
        return false;
    }
    return std::memcmp(before, current, n) == 0 && platform::write(addr, after, n);
}

// A scan may straddle a reserved run. Zero just that part of the search
// buffer. A real read failure still invalidates the entire pass.
bool pengvin_scan_bytes(void*, std::uintptr_t addr, void* out, std::size_t n) noexcept {
    auto* dest = static_cast<unsigned char*>(out);
    while (n != 0u) {
        bool writable = false;
        const auto step = live_arena_query_cache().run_length(addr, n, writable);
        if (!step) return false;
        if (writable) {
            if (!pengvin_read_bytes(nullptr, addr, dest, step)) return false;
        } else {
            std::memset(dest, 0, step);
        }
        addr += step;
        dest += step;
        n -= step;
    }
    return true;
}

bool pengvin_read_record(void*, std::uintptr_t addr, void* out, std::size_t n) noexcept {
    std::size_t checked = 0u;
    while (checked < n) {
        bool writable = false;
        const auto step = live_arena_query_cache().run_length(addr + checked, n - checked, writable);
        if (!step || !writable) return false;
        checked += step;
    }
    return pengvin_read_bytes(nullptr, addr, out, n);
}

ArenaBounds pengvin_query_arena(void* /*ctx*/) noexcept {
    namespace heap = vise::core::script_heap;
    const std::uintptr_t image = scarlett::game_image_base();
    std::uintptr_t young = 0u, old = 0u;
    ArenaBounds candidate{};
    if (image != 0u &&
        pengvin_read_bytes(nullptr, image + kYoungHeapRva, &young, sizeof(young)) &&
        pengvin_read_bytes(nullptr, image + kOldHeapRva, &old, sizeof(old)) &&
        young >= 0x10000u && old >= 0x10000u && ((young | old) & 7u) == 0u) {
        candidate = heap_bounds({young, heap::young_last + 1u, image + kMapTypeRva},
                                {old, heap::span, image + kMapTypeRva});
    }
    try {
        return live_arena_query_cache().poll(
            candidate, platform::tick_ms(), [young, old](std::uintptr_t cursor) noexcept {
                if (platform::has_virtual_query()) {
                    MEMORY_BASIC_INFORMATION region{};
                    if (VirtualQuery(reinterpret_cast<const void*>(cursor), &region, sizeof(region)) == 0)
                        return ArenaRegionProbe{};
                    const auto begin = reinterpret_cast<std::uintptr_t>(region.BaseAddress);
                    const auto allocation = reinterpret_cast<std::uintptr_t>(region.AllocationBase);
                    const bool belongs =
                        (allocation <= young && young <= cursor && cursor - young <= heap::young_last) ||
                        (allocation <= old && old <= cursor && cursor - old < heap::span);
                    const bool writable = belongs && region.State == MEM_COMMIT &&
                        (region.Type == MEM_PRIVATE || region.Type == MEM_MAPPED) &&
                        !(region.Protect & (PAGE_GUARD | PAGE_NOACCESS)) &&
                        (region.Protect & (PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE)) != 0u;
                    return ArenaRegionProbe{true, begin, begin + static_cast<std::uintptr_t>(region.RegionSize),
                                            writable};
                }
                constexpr std::uintptr_t kStep = 64u * 1024u;
                std::uintptr_t end_limit = 0u;
                if (cursor >= young && cursor - young <= heap::young_last) {
                    end_limit = young + heap::young_last + 1u;
                } else if (cursor >= old && cursor - old < heap::span) {
                    end_limit = old + heap::span;
                } else {
                    return ArenaRegionProbe{};
                }
                const std::uintptr_t aligned_next = (cursor & ~(kStep - 1u)) + kStep;
                const std::uintptr_t end = aligned_next < end_limit ? aligned_next : end_limit;
                const bool readable = platform::readable(cursor, static_cast<std::size_t>(end - cursor));
                return ArenaRegionProbe{true, cursor, end, readable};
            });
    } catch (...) {
        live_arena_query_cache().invalidate();
        return {};
    }
}

ArenaOps make_live_arena_ops() noexcept {
    ArenaOps ops{};
    ops.query_arena = &pengvin_query_arena;
    ops.read_bytes = &pengvin_read_record;
    ops.scan_bytes = &pengvin_scan_bytes;
    ops.replace_bytes = &pengvin_replace_bytes;
    return ops;
}
#endif

int32_t query_character_id(const natives::Invoker& inv, int who) noexcept {
    if (!inv.ready() || !is_valid_character(who)) {
        return -1;
    }
    const int32_t id = inv.call<int32_t>(
        natives::hash::GET_PLAYER_ID_FROM_PLAYER_CHARACTER_HASH,
        kCharacterHashes[static_cast<std::size_t>(who)]);
    return id < 0 ? -1 : id;
}

int32_t query_character_attr(const natives::Invoker& inv, int32_t char_id, int32_t attr_idx) noexcept {
    if (!inv.ready() || char_id < 0 || !attributes::find_attribute(attr_idx)) {
        return -1;
    }
    return inv.call<int32_t>(natives::hash::GET_CHARACTER_STAT_VALUE, char_id, attr_idx);
}

bool is_playing_character(const natives::Invoker& inv, int who) noexcept {
    if (!inv.ready() || !is_valid_character(who)) {
        return false;
    }
    const uint32_t cur = inv.call<uint32_t>(natives::hash::GET_PLAYER_CHARACTER_HASH, static_cast<int32_t>(0));
    return cur == kCharacterHashes[static_cast<std::size_t>(who)];
}

void write_character_and_ped_attr(const natives::Invoker& inv,
                                  vise::NativeHandle ped,
                                  int who,
                                  int32_t char_id,
                                  int32_t attr_idx,
                                  int32_t rank) noexcept {
    if (!inv.ready() || char_id < 0 || !attributes::find_attribute(attr_idx)) {
        return;
    }
    rank = clamp_fitness_attr(attr_idx, rank);
    if (query_character_attr(inv, char_id, attr_idx) != rank) {
        inv.call<void>(natives::hash::SET_CHARACTER_STAT_VALUE, char_id, attr_idx, rank);
    }
    if (is_playing_character(inv, who) && ped.valid()) {
        if (inv.call<int32_t>(natives::hash::GET_ATTRIBUTE_RANK, ped, attr_idx) != rank) {
            inv.call<void>(natives::hash::SET_ATTRIBUTE_BASE_RANK, ped, attr_idx, rank);
        }
    }
}

void sync_training_stat(const natives::Invoker& inv, int who, Skill skill, int32_t level) noexcept {
    if (!inv.ready() || !is_valid_character(who)) {
        return;
    }
    alignas(16) uint32_t stat_id[4] = {
        kStatPrefixHash,
        kStatSkillHashes[static_cast<std::size_t>(skill_index(skill))],
        kScopeHashes[static_cast<std::size_t>(who)],
        ~0u,
    };
    alignas(16) int64_t current = -1;
    if (inv.call<bool>(natives::hash::STAT_ID_IS_VALID, static_cast<const void*>(stat_id)) &&
        inv.call<bool>(natives::hash::STAT_ID_GET_INT, static_cast<const void*>(stat_id), &current) &&
        static_cast<int32_t>(current) != level) {
        inv.call<void>(natives::hash::STAT_ID_SET_INT, static_cast<const void*>(stat_id), level);
    }
}

void sync_strength_appearance(const natives::Invoker& inv,
                              vise::NativeHandle ped,
                              int who,
                              int32_t strength_level) noexcept {
    const int32_t char_id = query_character_id(inv, who);
    if (char_id < 0 || strength_level < 0 || strength_level > highest_level_index(who, Skill::Strength)) {
        return;
    }
    const int32_t old = query_character_attr(inv, char_id, kAttrMuscle);
    if (old < 0 || old > 100) {
        return;
    }
    const int32_t target = muscle_rank_for_strength(who, strength_level);
    write_character_and_ped_attr(inv, ped, who, char_id, kAttrMuscle, target);
}

void sync_training_rewards(const natives::Invoker& inv,
                           vise::NativeHandle ped,
                           int who,
                           Skill skill,
                           int32_t from_level,
                           int32_t to_level) noexcept {
    if (reward_steps_delta(skill, from_level, to_level) == 0) {
        return;
    }
    const int32_t char_id = query_character_id(inv, who);
    if (char_id < 0) {
        return;
    }
    const int32_t attr = (skill == Skill::Strength) ? kAttrMaxHealth : kAttrMaxStamina;
    const int32_t old = query_character_attr(inv, char_id, attr);
    const int32_t target = compute_reward_target(old, skill, from_level, to_level);
    if (target < 0) {
        return;
    }
    write_character_and_ped_attr(inv, ped, who, char_id, attr, target);
}

FitnessAttributes read_character_fitness(const natives::Invoker& inv, int who) noexcept {
    FitnessAttributes out{};
    const int32_t char_id = query_character_id(inv, who);
    if (char_id < 0) {
        return out;
    }
    auto get_sane = [&](int32_t attr_idx) -> int32_t {
        const int32_t v = query_character_attr(inv, char_id, attr_idx);
        return is_sane_attr_rank(v) ? v : -1;
    };
    out.max_health = get_sane(kAttrMaxHealth);
    out.max_stamina = get_sane(kAttrMaxStamina);
    out.muscle = get_sane(kAttrMuscle);
    out.weight = get_sane(kAttrWeight);
    return out;
}

bool write_skill_and_sync(const natives::Invoker& inv,
                          vise::NativeHandle ped,
                          ArenaScanner& scanner,
                          const ArenaOps& ops,
                          int who,
                          Skill skill,
                          SkillValue desired) noexcept {
    const WriteResult wr = scanner.write_skill(who, skill, desired, ops);
    if (!wr.ok) {
        return false;
    }
    if (wr.level_changed) {
        sync_training_stat(inv, who, skill, desired.level);
        if (skill == Skill::Strength) {
            sync_strength_appearance(inv, ped, who, desired.level);
        }
        sync_training_rewards(inv, ped, who, skill, wr.old_value.level, desired.level);
    }
    return true;
}

} // namespace

void Trainer::apply_training_levels_tick(vise::NativeHandle ped, double dt) {
    training_rt_.clock_sec += dt;

    unsigned watch_mask = 0u;
    unsigned lock_mask = 0u;
    std::array<std::array<SkillLock, kSkillCount>, kCharacterCount> locks{};
    {
        std::lock_guard<std::mutex> lk(state_mutex_);
        if (training_state_.page_watch_ttl_sec > 0.0) {
            training_state_.page_watch_ttl_sec = std::max(0.0, training_state_.page_watch_ttl_sec - dt);
            if (training_state_.page_watch_ttl_sec > 0.0) {
                watch_mask = training_state_.page_watch_mask;
            } else {
                training_state_.page_watch_mask = 0u;
            }
        }
        // A cached page can stay open beyond the snapshot request's TTL.
        if (open_menu_page_ == "self_training") watch_mask |= 3u;
        if (open_menu_page_ == "self_training_jason") watch_mask |= 1u;
        if (open_menu_page_ == "self_training_lucia") watch_mask |= 2u;
        locks = training_state_.locks;
        lock_mask = locked_character_mask(training_state_);
    }

    const unsigned wanted_mask = watch_mask | lock_mask;
    if (wanted_mask == 0u) {
        return;
    }

    const double now = training_rt_.clock_sec;
    if (now < training_rt_.next_poll_sec) {
        return;
    }

    const bool game_ready =
        inv_.ready() &&
        ped.valid() &&
        !inv_.call<bool>(natives::hash::IS_PLAYER_SWITCH_IN_PROGRESS) &&
        !inv_.call<bool>(natives::hash::IS_SCREEN_FADED_OUT);

    const ArenaOps ops = make_live_arena_ops();
    const unsigned located = training_rt_.scanner.poll(now, wanted_mask, game_ready, ops);
    training_rt_.located_mask = located;
    training_rt_.next_poll_sec = now + (((wanted_mask & ~located) != 0u) ? 0.03 : 0.5);

    const bool refresh_fitness = (watch_mask != 0u) && (now >= training_rt_.next_fitness_sec);
    if (refresh_fitness) {
        training_rt_.next_fitness_sec = now + 0.5;
    }

    std::array<CharacterSnapshot, kCharacterCount> next_snaps{};
    {
        std::lock_guard<std::mutex> lk(state_mutex_);
        next_snaps = training_state_.snapshots;
    }

    for (int who = 0; who < kCharacterCount; ++who) {
        const std::size_t wi = static_cast<std::size_t>(who);
        const bool is_located = (located & (1u << wi)) != 0u;
        next_snaps[wi].vm_ready = is_located;

        if (is_located) {
            for (Skill skill : kAllSkills) {
                const std::size_t si = static_cast<std::size_t>(skill_index(skill));
                SkillValue cur{};
                if (!training_rt_.scanner.read_skill(who, skill, cur, ops)) {
                    next_snaps[wi].vm_ready = false;
                    break;
                }
                if (locks[wi][si].locked && !(cur == locks[wi][si].target)) {
                    if (write_skill_and_sync(inv_, ped, training_rt_.scanner, ops, who, skill, locks[wi][si].target)) {
                        cur = locks[wi][si].target;
                    }
                }
                next_snaps[wi].skills[si] = cur;
            }
        }

        if (refresh_fitness && ((watch_mask & (1u << wi)) != 0u)) {
            next_snaps[wi].fitness = read_character_fitness(inv_, who);
            const bool playing = is_playing_character(inv_, who);
            next_snaps[wi].playing_this_lead = playing;
            if (playing && ped.valid() && inv_.call<bool>(natives::hash::DOES_ENTITY_EXIST, ped)) {
                next_snaps[wi].live_health = inv_.call<int32_t>(natives::hash::GET_ENTITY_HEALTH, ped);
                next_snaps[wi].live_max_health = inv_.call<int32_t>(natives::hash::GET_ENTITY_MAX_HEALTH, ped, false);
            } else {
                next_snaps[wi].live_health = -1;
                next_snaps[wi].live_max_health = -1;
            }
        }
    }

    {
        std::lock_guard<std::mutex> lk(state_mutex_);
        training_state_.snapshots = next_snaps;
    }
}

void Trainer::shutdown_training_levels() {
    training_rt_.scanner.forget();
    training_rt_.located_mask = 0u;
    training_rt_.next_poll_sec = 0.0;
    training_rt_.next_fitness_sec = 0.0;
    std::lock_guard<std::mutex> lk(state_mutex_);
    training_state_.page_watch_mask = 0u;
    training_state_.page_watch_ttl_sec = 0.0;
    for (auto& ch : training_state_.locks) {
        for (auto& sk : ch) {
            sk.locked = false;
        }
    }
}

MenuPage Trainer::build_training_page(const std::string& menu_id) {
    const int who_page = (menu_id == "self_training_jason") ? 0
                       : (menu_id == "self_training_lucia") ? 1
                                                            : -1;
    TrainingState st{};
    {
        std::lock_guard<std::mutex> lk(state_mutex_);
        training_state_.page_watch_mask |= (who_page >= 0) ? (1u << static_cast<unsigned>(who_page)) : 0x3u;
        training_state_.page_watch_ttl_sec = 2.0;
        st = training_state_;
    }

    if (who_page < 0) {
        MenuPage p{};
        p.id = "self_training";
        p.subtitle = "TRAINING & FITNESS";

        for (int who = 0; who < kCharacterCount; ++who) {
            const std::size_t wi = static_cast<std::size_t>(who);
            MenuRow row = make_submenu(
                kCharacterNames[wi],
                "Strength, Cardio, and Focus levels, workout sessions, points, locks, and Health/Fitness attributes.",
                who == 0 ? "self_training_jason" : "self_training_lucia");
            const std::string summary = format_levels_summary(st.snapshots[wi]);
            if (!summary.empty()) {
                row.right_text = summary;
            }
            p.rows.push_back(std::move(row));
        }

        p.rows.push_back(make_section("NOTES"));
        p.rows.push_back(make_action(
            "Story VM Sync (1.0.2.1)",
            "Updates ScriptCharacterPhysique (Fitness app), CurrentLevel stats, muscle look, and +10 max health/stamina rewards. Focus duration and depletion controls are unverified in 1.0.2.1. Save and reload after changing Strength to refresh body geometry.",
            {},
            "1.0.2.1"));
        return p;
    }

    const std::size_t wi = static_cast<std::size_t>(who_page);
    const CharacterSnapshot& snap = st.snapshots[wi];
    const char* char_name = kCharacterNames[wi];

    MenuPage p{};
    p.id = menu_id;
    p.subtitle = (who_page == 0) ? "TRAINING: JASON" : "TRAINING: LUCIA";

    auto enqueue_skill_change = [this, who_page](Skill skill, bool level_changed, int32_t new_val) {
        enqueue([this, who_page, skill, level_changed, new_val]() {
            const auto ped = get_player_ped();
            const ArenaOps ops = make_live_arena_ops();
            SkillValue v{};
            if (!training_rt_.scanner.read_skill(who_page, skill, v, ops)) {
                notify("Training data is not ready yet (1.0.2.1 story VM)");
                return;
            }
            if (level_changed) {
                const int32_t zero_based = std::clamp(new_val - 1, 0, highest_level_index(who_page, skill));
                if (v.level != zero_based) {
                    v = SkillValue{zero_based, 0, 0};
                }
            } else {
                v.sessions = std::clamp(new_val, 0, max_sessions(skill));
            }
            if (!write_skill_and_sync(inv_, ped, training_rt_.scanner, ops, who_page, skill, v)) {
                notify("Could not update training record");
                return;
            }
            training_rt_.next_fitness_sec = 0.0;
            {
                std::lock_guard<std::mutex> lk(state_mutex_);
                const std::size_t cwi = static_cast<std::size_t>(who_page);
                const std::size_t si = static_cast<std::size_t>(skill_index(skill));
                training_state_.snapshots[cwi].skills[si] = v;
                if (training_state_.locks[cwi][si].locked) {
                    training_state_.locks[cwi][si].target = v;
                }
            }
        });
    };

    auto enqueue_attr_change = [this, who_page](int32_t attr_idx, int32_t requested, const char* label) {
        const int32_t clamped = clamp_fitness_attr(attr_idx, requested);
        enqueue([this, who_page, attr_idx, clamped, label]() {
            const auto ped = get_player_ped();
            const int32_t char_id = query_character_id(inv_, who_page);
            if (char_id < 0) {
                notify("Character attributes are not available right now");
                return;
            }
            write_character_and_ped_attr(inv_, ped, who_page, char_id, attr_idx, clamped);
            training_rt_.next_fitness_sec = 0.0;
            {
                std::lock_guard<std::mutex> lk(state_mutex_);
                auto& fit = training_state_.snapshots[static_cast<std::size_t>(who_page)].fitness;
                if (attr_idx == kAttrMaxHealth) fit.max_health = clamped;
                else if (attr_idx == kAttrMaxStamina) fit.max_stamina = clamped;
                else if (attr_idx == kAttrMuscle) fit.muscle = clamped;
                else if (attr_idx == kAttrWeight) fit.weight = clamped;
            }
            char buf[96]{};
            std::snprintf(buf, sizeof(buf), "%s %s: %d",
                          kCharacterNames[static_cast<std::size_t>(who_page)], label, clamped);
            notify(buf);
        });
    };

    p.rows.push_back(make_section("TRAINING SKILLS (FITNESS APP)"));

    if (snap.vm_ready) {
        p.rows.push_back(make_action(
            "Max Out Training",
            "Sets Strength, Cardio, and Focus to level 4 (progress 0), updating stats, muscle, and +10 health/stamina rewards. Preserves Lucia's special level 5.",
            [this, who_page]() {
                enqueue([this, who_page]() {
                    const auto ped = get_player_ped();
                    const ArenaOps ops = make_live_arena_ops();
                    int changed = 0;
                    for (Skill skill : kAllSkills) {
                        SkillValue v{};
                        if (!training_rt_.scanner.read_skill(who_page, skill, v, ops)) {
                            notify("Training data is not ready");
                            return;
                        }
                        if (v.level >= kTopRegularLevel) {
                            continue;
                        }
                        const SkillValue desired{kTopRegularLevel, 0, 0};
                        if (!write_skill_and_sync(inv_, ped, training_rt_.scanner, ops, who_page, skill, desired)) {
                            notify("Could not max out training record");
                            return;
                        }
                        ++changed;
                        std::lock_guard<std::mutex> lk(state_mutex_);
                        const std::size_t cwi = static_cast<std::size_t>(who_page);
                        const std::size_t si = static_cast<std::size_t>(skill_index(skill));
                        training_state_.snapshots[cwi].skills[si] = desired;
                        if (training_state_.locks[cwi][si].locked) {
                            training_state_.locks[cwi][si].target = desired;
                        }
                    }
                    training_rt_.next_fitness_sec = 0.0;
                    const char* name = kCharacterNames[static_cast<std::size_t>(who_page)];
                    notify(changed > 0
                               ? std::string(name) + ": Strength, Cardio, and Focus set to level 4"
                               : std::string(name) + ": training is already maxed out");
                });
            },
            "MAX"));

        for (Skill skill : kAllSkills) {
            const std::size_t si = static_cast<std::size_t>(skill_index(skill));
            const SkillValue cur = snap.skills[si];
            const int max_lvl = highest_level_index(who_page, skill) + 1;

            p.rows.push_back(make_int_slider(
                kLevelLabels[si],
                (who_page == 1 && skill == Skill::Strength)
                    ? "1-4 regular levels (+10 max health each); level 5 is Lucia's special physique (body type 16)."
                    : (skill == Skill::Focus)
                        ? "Sets the Fitness app Focus level and resets its progress to 0. The level has no verified effect on Focus duration or depletion in 1.0.2.1."
                        : "Set Fitness app training level (resets current workout progress to 0).",
                cur.level + 1, 1, max_lvl, 1,
                [enqueue_skill_change, skill](int v) {
                    enqueue_skill_change(skill, true, v);
                }));

            if (skill != Skill::Focus) {
                p.rows.push_back(make_int_slider(
                    skill == Skill::Strength ? "Strength Workouts" : "Cardio Workouts",
                    "Completed workout sessions within the current level (0-3).",
                    cur.sessions, 0, 3, 1,
                    [enqueue_skill_change, skill](int v) {
                        enqueue_skill_change(skill, false, v);
                    }));
            }

            p.rows.push_back(make_text_input(
                kPointsLabels[si],
                "Enter non-negative points earned in this level.",
                std::string(kPointsLabels[si]) + " (whole number):",
                [this, who_page, skill](const std::string& raw) {
                    int32_t pts = 0;
                    if (!parse_non_negative_int(raw, pts)) {
                        notify("Enter a non-negative whole number");
                        return;
                    }
                    enqueue([this, who_page, skill, pts]() {
                        const auto ped = get_player_ped();
                        const ArenaOps ops = make_live_arena_ops();
                        SkillValue v{};
                        if (!training_rt_.scanner.read_skill(who_page, skill, v, ops)) {
                            notify("Training data is not ready");
                            return;
                        }
                        v.points = pts;
                        if (!write_skill_and_sync(inv_, ped, training_rt_.scanner, ops, who_page, skill, v)) {
                            notify("Could not update training points");
                            return;
                        }
                        std::lock_guard<std::mutex> lk(state_mutex_);
                        const std::size_t cwi = static_cast<std::size_t>(who_page);
                        const std::size_t idx = static_cast<std::size_t>(skill_index(skill));
                        training_state_.snapshots[cwi].skills[idx] = v;
                        if (training_state_.locks[cwi][idx].locked) {
                            training_state_.locks[cwi][idx].target = v;
                        }
                    });
                },
                std::to_string(cur.points)));

            p.rows.push_back(make_toggle(
                kLockLabels[si],
                "Hold this character's current level, points, and workouts for the session.",
                st.locks[wi][si].locked,
                [this, who_page, skill](bool enabled) {
                    if (!enabled) {
                        std::lock_guard<std::mutex> lk(state_mutex_);
                        training_state_.locks[static_cast<std::size_t>(who_page)]
                                             [static_cast<std::size_t>(skill_index(skill))].locked = false;
                        return;
                    }
                    enqueue([this, who_page, skill]() {
                        const ArenaOps ops = make_live_arena_ops();
                        SkillValue cur_val{};
                        if (!training_rt_.scanner.read_skill(who_page, skill, cur_val, ops)) {
                            notify("Training data is not ready to lock");
                            return;
                        }
                        std::lock_guard<std::mutex> lk(state_mutex_);
                        auto& slot = training_state_.locks[static_cast<std::size_t>(who_page)]
                                                          [static_cast<std::size_t>(skill_index(skill))];
                        slot.locked = true;
                        slot.target = cur_val;
                    });
                }));
        }
    } else {
        p.rows.push_back(make_action(
            "Story VM Training Record",
            "Scanning 1.0.2.1 story VM arena for this character's physique record. Controls appear automatically once located in-game.",
            {},
            "PENDING"));
        for (Skill skill : kAllSkills) {
            const std::size_t si = static_cast<std::size_t>(skill_index(skill));
            if (st.locks[wi][si].locked) {
                p.rows.push_back(make_toggle(
                    kLockLabels[si],
                    "Turn off active session lock.",
                    true,
                    [this, who_page, si](bool enabled) {
                        std::lock_guard<std::mutex> lk(state_mutex_);
                        training_state_.locks[static_cast<std::size_t>(who_page)][si].locked = enabled;
                    }));
            }
        }
    }

    p.rows.push_back(make_section("HEALTH & FITNESS ATTRIBUTES"));

    const int32_t cur_max_hp = snap.fitness.max_health >= 1 ? snap.fitness.max_health : 100;
    const int32_t cur_max_stam = snap.fitness.max_stamina >= 1 ? snap.fitness.max_stamina : 100;
    const int32_t cur_muscle = snap.fitness.muscle >= 0 ? snap.fitness.muscle : 40;
    const int32_t cur_weight = snap.fitness.weight >= 0 ? snap.fitness.weight : 40;

    p.rows.push_back(make_int_slider(
        "Max Health Rank (Attr 30)",
        "Character maximum health attribute (each Strength level adds +10). Writes character stat and live ped attribute.",
        clamp_fitness_attr(kAttrMaxHealth, cur_max_hp), attributes::find_attribute(kAttrMaxHealth)->min_rank, kAttrMaxRank, 10,
        [enqueue_attr_change](int v) {
            enqueue_attr_change(kAttrMaxHealth, v, "Max Health");
        },
        {},
        format_attr_number(snap.fitness.max_health)));

    p.rows.push_back(make_int_slider(
        "Max Stamina Rank (Attr 31)",
        "Character maximum stamina attribute (each Cardio level adds +10). Writes character stat and live ped attribute.",
        clamp_fitness_attr(kAttrMaxStamina, cur_max_stam), attributes::find_attribute(kAttrMaxStamina)->min_rank, kAttrMaxRank, 10,
        [enqueue_attr_change](int v) {
            enqueue_attr_change(kAttrMaxStamina, v, "Max Stamina");
        },
        {},
        format_attr_number(snap.fitness.max_stamina)));

    p.rows.push_back(make_int_slider(
        "Muscle Rank (Attr 29)",
        "Character muscle presentation rank (0-100; regular tiers map to 40/60/80/90/100).",
        clamp_fitness_attr(kAttrMuscle, cur_muscle), attributes::find_attribute(kAttrMuscle)->min_rank, attributes::find_attribute(kAttrMuscle)->max_rank, 10,
        [enqueue_attr_change](int v) {
            enqueue_attr_change(kAttrMuscle, v, "Muscle");
        },
        {},
        format_attr_number(snap.fitness.muscle)));

    p.rows.push_back(make_int_slider(
        "Weight Rank (Attr 14)",
        "Character weight presentation rank (0-100; regular tiers map to 40/60/80/100).",
        clamp_fitness_attr(kAttrWeight, cur_weight), attributes::find_attribute(kAttrWeight)->min_rank, attributes::find_attribute(kAttrWeight)->max_rank, 10,
        [enqueue_attr_change](int v) {
            enqueue_attr_change(kAttrWeight, v, "Weight");
        },
        {},
        format_attr_number(snap.fitness.weight)));

    if (snap.playing_this_lead) {
        char hp_buf[48]{};
        if (snap.live_health >= 0 && snap.live_max_health > 0) {
            std::snprintf(hp_buf, sizeof(hp_buf), "%d / %d", snap.live_health, snap.live_max_health);
        } else {
            std::snprintf(hp_buf, sizeof(hp_buf), "-");
        }
        p.rows.push_back(make_action(
            std::string(char_name) + " Live Ped Health",
            "Current and maximum entity health on the live protagonist ped.",
            {},
            hp_buf));
    }

    p.rows.push_back(make_action(
        "Refresh Body Appearance Tip",
        "After changing Strength or Muscle/Weight, save once and reload that save to refresh the visible body mesh.",
        {},
        "INFO"));

    return p;
}

} // namespace vise_menu
