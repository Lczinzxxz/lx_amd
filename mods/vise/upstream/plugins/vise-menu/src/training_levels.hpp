#pragma once

#include "ped_attributes.hpp"

#include <algorithm>
#include <array>
#include <charconv>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>

namespace vise_menu::training {

// ---------------------------------------------------------------------------
// Story Training Levels & Health/Fitness (Jason & Lucia) for VI 1.0.2.1.
// Attribution (MIT License): ACDevkit/Kerosene (src/training_data.h,
// src/training_data.cpp, src/training_menu.cpp; Daniel210191 PR #134,
// codeApe-7 PR #160, Syarx PR #100).
//
// Portable, Win32-free data model, reward/appearance math, and story VM arena
// scanner state machine. Platform memory reads/writes are injected via
// ArenaOps (Win32 implementation in training_levels.cpp; offline unit tests
// inject an in-memory arena).
// ---------------------------------------------------------------------------

enum class Skill : int {
    Strength = 0,
    Cardio   = 1,
    Focus    = 2,
};

inline constexpr int kCharacterCount = 2; // 0 = Jason, 1 = Lucia
inline constexpr int kSkillCount     = 3;

inline constexpr std::array<uint32_t, kCharacterCount> kCharacterHashes = {{
    0x072B3FF4u, // joaat32("player_jason")
    0xD058819Fu, // joaat32("player_lucia")
}};

inline constexpr std::array<uint32_t, kCharacterCount> kScopeHashes = {{
    0x25350E5Cu, // Jason story scope
    0xB3634B85u, // Lucia story scope
}};

inline constexpr std::array<const char*, kCharacterCount> kCharacterNames = {{
    "Jason",
    "Lucia",
}};

inline constexpr uint32_t kStatPrefixHash = 0x29BF0DEEu;
inline constexpr std::array<uint32_t, kSkillCount> kStatSkillHashes = {{
    0xBA36579Au, // Strength CurrentLevel
    0x151FA137u, // Cardio CurrentLevel
    0xE391E9E5u, // Focus CurrentLevel
}};

// Story VM arena globals on VI Xbox Series 1.0.2.1.
inline constexpr std::uintptr_t kYoungHeapRva = 0x0ABCE178u;
inline constexpr std::uintptr_t kOldHeapRva   = 0x0ABCE1E8u;
inline constexpr std::uintptr_t kMapTypeRva   = 0x0ABC4750u;
// Same high-byte GC tag as Core's story_flow.cpp.
inline constexpr std::uintptr_t kHeaderMask = 0x00FFFFFFFFFFFFFFull;
inline constexpr std::size_t    kMinArenaSize = 4096u;
inline constexpr std::size_t    kMaxArenaSize = 64u * 1024u * 1024u;

// Story-VM scans and the Win32 region walk share one budget: 16 x 64 KiB.
// A poll that asked VirtualQuery about the whole arena (up to 64 MiB) every
// 30 ms / 500 ms ignored this cap.
inline constexpr std::size_t kArenaChunkBytes = 64u * 1024u;
inline constexpr std::size_t kArenaScanBudgetBytes = 1024u * 1024u;
static_assert(kArenaScanBudgetBytes % kArenaChunkBytes == 0u,
              "arena scan budget must be a whole number of chunks");

// Levels count from 0 in the VM record (the in-game Fitness app displays 1-based).
// Regular skills cap at index 3 (level 4); Lucia's strength has a special index 4 (level 5, body type 16).
inline constexpr int kTopRegularLevel = 3;
inline constexpr int kRewardPerLevel  = 10; // +10 max health per regular strength level, +10 max stamina per cardio level

using attributes::kAttrWeight;
using attributes::kAttrMuscle;
using attributes::kAttrMaxHealth;
using attributes::kAttrMaxStamina;
using attributes::kAttrMaxRank;

struct SkillValue {
    int32_t level = 0;    // 0-based in the VM record
    int32_t points = 0;
    int32_t sessions = 0; // Completed workouts in current level (0..3 for Strength/Cardio, 0 for Focus)

    bool operator==(const SkillValue&) const noexcept = default;
};
static_assert(sizeof(SkillValue) == 12, "SkillValue must match 1.0.2.1 ScriptCharacterPhysique layout");

struct Record {
    uint32_t character = 0u;
    int32_t body = 0;
    int32_t weight = 0;
    int32_t weight_points = 0;
    float weight_change = 0.0f;
    SkillValue strength{};
    SkillValue cardio{};
    int32_t focus_level = 0;
    int32_t focus_points = 0;
    int32_t update_stamp = 0;
};
static_assert(offsetof(Record, strength) == 20 &&
              offsetof(Record, cardio) == 32 &&
              offsetof(Record, focus_level) == 44,
              "Record field offsets must match 1.0.2.1 ScriptCharacterPhysique");

struct MapHeader {
    std::uintptr_t type = 0u;
    uint32_t count = 0u;
    uint32_t capacity = 0u;
    std::uintptr_t stride = 0u;
    std::uintptr_t flags = 0u;
    std::uintptr_t descriptor = 0u;
};

struct MapEntry {
    uint64_t bucket = 0u;
    uint32_t key = 0u;
    uint32_t padding = 0u;
    std::uintptr_t owner = 0u;
};

struct Owner {
    uint8_t prefix[12]{};
    uint32_t character = 0u;
    uint32_t index = 0u;
    uint32_t scope = 0u;
    uint8_t other_fields[56]{};
    std::uintptr_t physique = 0u;
};
static_assert(sizeof(MapHeader) == 40 && sizeof(MapEntry) == 24 && offsetof(Owner, physique) == 0x50,
              "Story VM map structs must match 1.0.2.1 layout");

struct ArenaBounds {
    std::uintptr_t base = 0u;
    std::size_t size = 0u;
    std::uintptr_t map_type = 0u;

    // Sorted, non-overlapping ranges. Never read the gap between generations.
    std::uintptr_t second = 0u;
    std::size_t second_size = 0u;

    [[nodiscard]] constexpr bool valid() const noexcept {
        return base != 0u && size >= kMinArenaSize && size <= kMaxArenaSize &&
               base <= (~std::uintptr_t{0} - size) &&
               (second_size == 0u || (second >= base + size && second_size <= kMaxArenaSize - size &&
                                      second <= (~std::uintptr_t{0} - second_size)));
    }

    [[nodiscard]] constexpr bool contains(std::uintptr_t p, std::size_t n) const noexcept {
        return (p >= base && n <= size && (p - base) <= (size - n)) ||
               (p >= second && n <= second_size && (p - second) <= (second_size - n));
    }

    bool operator==(const ArenaBounds&) const noexcept = default;
};

// The write barrier supplies two independent bases. Some runners place the
// young range inside the old allocation. Visit overlapping bytes only once.
[[nodiscard]] inline ArenaBounds heap_bounds(ArenaBounds a, ArenaBounds b) noexcept {
    if (!a.valid() || !b.valid() || a.map_type != b.map_type) return {};
    if (a.base > b.base) std::swap(a, b);
    if (b.base <= a.base + a.size) {
        a.size = std::max(a.size, b.base + b.size - a.base);
    } else {
        a.second = b.base;
        a.second_size = b.size;
    }
    return a;
}

// One run VirtualQuery (or a test probe) already described.
struct ArenaRegionSpan {
    std::uintptr_t begin = 0u;
    std::uintptr_t end = 0u; // exclusive
    bool writable = true;
};

// `acceptable` is the platform's commit / protect check. `begin` must cover
// the cursor (`begin <= cursor < end`); the walker does not skip a hole.
struct ArenaRegionProbe {
    bool acceptable = false;
    std::uintptr_t begin = 0u;
    std::uintptr_t end = 0u;
    bool writable = true; // A known reserved/guard run is skipped, never dereferenced.
};

// Remembers arena region boundaries so a later poll does not VirtualQuery
// them again until kRecheckMs. A pass probes at most kQueryBudgetBytes of
// newly examined address space (the last probe may finish a larger region,
// because one query already described it). While a refresh is unfinished the
// last complete cover of the same bounds is still returned. A failed probe,
// a different base/size/map, or note_read_fault() drops the cache.
class ArenaQueryCache {
public:
    static constexpr std::size_t kQueryBudgetBytes = kArenaScanBudgetBytes;
    static constexpr std::uint64_t kRecheckMs = 1000u;

    struct Stats {
        std::size_t probes = 0u;
        std::size_t bytes_probed = 0u;
    };

    void invalidate() noexcept {
        bounds_ = {};
        cover_.clear();
        regions_.clear();
        cursor_ = 0u;
        pass_open_ = false;
        published_ = false;
        verified_ms_ = 0u;
    }

    void note_read_fault(std::uintptr_t addr, std::size_t n) noexcept {
        if (bounds_.valid() && bounds_.contains(addr, n)) {
            invalidate();
        }
    }

    [[nodiscard]] bool published() const noexcept { return published_; }

    [[nodiscard]] std::size_t cached_region_count() const noexcept { return regions_.size(); }

    // End of the contiguous cached prefix that starts at bounds.base.
    [[nodiscard]] std::uintptr_t cached_prefix_end() const noexcept {
        std::uintptr_t end = bounds_.base;
        for (const ArenaRegionSpan& span : regions_) {
            if (span.begin != end) {
                break;
            }
            end = span.end;
        }
        return end;
    }

    // Return the part of a scan chunk covered by one run. A hole is
    // distinct from an unknown address or a failed VirtualQuery.
    [[nodiscard]] std::size_t run_length(std::uintptr_t at, std::size_t limit, bool& writable) const noexcept {
        const auto it = std::lower_bound(cover_.begin(), cover_.end(), at,
            [](const ArenaRegionSpan& span, std::uintptr_t p) { return span.end <= p; });
        if (it == cover_.end() || at < it->begin) return 0u;
        writable = it->writable;
        return std::min(limit, it->end - at);
    }

    template <class ProbeFn>
    [[nodiscard]] ArenaBounds poll(const ArenaBounds& candidate,
                                   std::uint64_t now_ms,
                                   ProbeFn&& probe,
                                   Stats* stats = nullptr) {
        if (stats != nullptr) {
            *stats = {};
        }
        if (!candidate.valid()) {
            invalidate();
            return {};
        }
        if (!(candidate == bounds_)) {
            invalidate();
            bounds_ = candidate;
            cursor_ = candidate.base;
            pass_open_ = true;
        }

        const bool fresh = published_ && !pass_open_ && now_ms >= verified_ms_ &&
                           (now_ms - verified_ms_) < kRecheckMs;
        if (fresh) {
            return bounds_;
        }
        if (!pass_open_) {
            // Same bounds, cover expired: walk again, but keep serving it
            // until a probe fails or the new pass finishes.
            pass_open_ = true;
            cursor_ = bounds_.base;
            regions_.clear();
        }

        const std::uintptr_t first_end = bounds_.base + bounds_.size;
        const std::uintptr_t arena_end = bounds_.second_size ? bounds_.second + bounds_.second_size : first_end;
        std::size_t budget = kQueryBudgetBytes;
        try {
            while (cursor_ < arena_end && budget > 0u) {
                if (cursor_ == first_end) cursor_ = bounds_.second;
                const ArenaRegionProbe got = probe(cursor_);
                if (stats != nullptr) {
                    ++stats->probes;
                }
                if (!got.acceptable || got.begin > cursor_ || got.end <= cursor_) {
                    invalidate();
                    return {};
                }
                const auto step_end = std::min(got.end, cursor_ < first_end ? first_end : arena_end);
                if (step_end <= cursor_) {
                    invalidate();
                    return {};
                }
                const std::size_t step = static_cast<std::size_t>(step_end - cursor_);
                regions_.push_back(ArenaRegionSpan{cursor_, step_end, got.writable});
                cursor_ = step_end;
                if (stats != nullptr) {
                    stats->bytes_probed += step;
                }
                if (step >= budget) {
                    budget = 0u;
                } else {
                    budget -= step;
                }
            }
        } catch (...) {
            invalidate();
            return {};
        }

        if (cursor_ >= arena_end) {
            cover_ = regions_;
            pass_open_ = false;
            published_ = true;
            verified_ms_ = now_ms;
            cursor_ = bounds_.base;
            return bounds_;
        }
        return published_ ? bounds_ : ArenaBounds{};
    }

private:
    ArenaBounds bounds_{};
    std::vector<ArenaRegionSpan> regions_{};
    std::vector<ArenaRegionSpan> cover_{};
    std::uintptr_t cursor_ = 0u;
    bool pass_open_ = false;
    bool published_ = false;
    std::uint64_t verified_ms_ = 0u;
};

struct Binding {
    std::uintptr_t map = 0u;
    uint32_t slot = 0u;
};

struct FitnessAttributes {
    int32_t max_health  = -1; // -1 = unknown / unavailable
    int32_t max_stamina = -1;
    int32_t muscle      = -1;
    int32_t weight      = -1;

    [[nodiscard]] constexpr bool any_known() const noexcept {
        return max_health >= 0 || max_stamina >= 0 || muscle >= 0 || weight >= 0;
    }
};

// ---------------------------------------------------------------------------
// Pure bounds, appearance, reward, and formatting helpers
// ---------------------------------------------------------------------------

[[nodiscard]] constexpr bool is_valid_character(int who) noexcept {
    return who == 0 || who == 1;
}

[[nodiscard]] constexpr int skill_index(Skill skill) noexcept {
    return static_cast<int>(skill);
}

[[nodiscard]] constexpr int character_index_from_perschar(uint32_t perschar_hash) noexcept {
    if (perschar_hash == kCharacterHashes[0]) return 0;
    if (perschar_hash == kCharacterHashes[1]) return 1;
    return -1;
}

[[nodiscard]] constexpr int highest_level_index(int who, Skill skill) noexcept {
    return (who == 1 && skill == Skill::Strength) ? 4 : kTopRegularLevel;
}

[[nodiscard]] constexpr int max_sessions(Skill skill) noexcept {
    return skill == Skill::Focus ? 0 : 3;
}

[[nodiscard]] constexpr bool is_allowed_value(int who, Skill skill, SkillValue v) noexcept {
    return is_valid_character(who) &&
           v.level >= 0 && v.level <= highest_level_index(who, skill) &&
           v.points >= 0 &&
           v.sessions >= 0 && v.sessions <= max_sessions(skill);
}

[[nodiscard]] constexpr SkillValue clamp_skill_value(int who, Skill skill, SkillValue v) noexcept {
    const int safe_who = is_valid_character(who) ? who : 0;
    SkillValue out{};
    out.level = std::clamp(v.level, 0, highest_level_index(safe_who, skill));
    out.points = std::max(0, v.points);
    out.sessions = std::clamp(v.sessions, 0, max_sessions(skill));
    return out;
}

// Body presentation index: types 0..15 cover 4 strength x 4 weight tiers;
// Lucia's 5th strength tier (index 4) maps to type 16 at any weight.
[[nodiscard]] constexpr int32_t body_type_for_strength_weight(int32_t strength_level, int32_t weight_tier) noexcept {
    const int32_t s = std::clamp(strength_level, 0, 4);
    const int32_t w = std::clamp(weight_tier, 0, 3);
    return std::min<int32_t>(16, 4 * s + w);
}

// Muscle visual attribute rank (attribute 29):
// Jason: 40 / 60 / 80 / 100; Lucia: 40 / 60 / 80 / 90, and 100 at her special index 4.
[[nodiscard]] constexpr int32_t muscle_rank_for_strength(int who, int32_t strength_level) noexcept {
    constexpr std::array<int32_t, 5> kLuciaMuscle = {{40, 60, 80, 90, 100}};
    const int safe_who = is_valid_character(who) ? who : 0;
    const int32_t s = std::clamp(strength_level, 0, highest_level_index(safe_who, Skill::Strength));
    if (safe_who == 0 && s == kTopRegularLevel) {
        return 100;
    }
    return kLuciaMuscle[static_cast<std::size_t>(s)];
}

// Weight attribute rank (attribute 14): 40 / 60 / 80 / 100 across tiers 0..3.
[[nodiscard]] constexpr int32_t weight_rank_for_tier(int32_t weight_tier) noexcept {
    constexpr std::array<int32_t, 4> kWeightRanks = {{40, 60, 80, 100}};
    const int32_t w = std::clamp(weight_tier, 0, 3);
    return kWeightRanks[static_cast<std::size_t>(w)];
}

// Number of regular level steps changed (+10 per regular strength/cardio level).
// Focus awards no attribute delta; Lucia's special strength index 4 awards no extra health step.
[[nodiscard]] constexpr int32_t reward_steps_delta(Skill skill, int32_t from_level, int32_t to_level) noexcept {
    if (skill == Skill::Focus) {
        return 0;
    }
    const int32_t f = std::clamp(from_level, 0, kTopRegularLevel);
    const int32_t t = std::clamp(to_level, 0, kTopRegularLevel);
    return t - f;
}

[[nodiscard]] constexpr bool is_sane_attr_rank(int32_t rank) noexcept {
    return rank >= 0 && rank <= kAttrMaxRank;
}

// Computes the updated attribute rank after a regular skill level change, or -1 if invalid/no change.
[[nodiscard]] constexpr int32_t compute_reward_target(int32_t current_rank,
                                                      Skill skill,
                                                      int32_t from_level,
                                                      int32_t to_level) noexcept {
    const int32_t steps = reward_steps_delta(skill, from_level, to_level);
    if (steps == 0 || current_rank < 1 || !is_sane_attr_rank(current_rank)) {
        return -1;
    }
    const int32_t raw = current_rank + steps * kRewardPerLevel;
    return std::clamp(raw, 1, kAttrMaxRank);
}

[[nodiscard]] constexpr int32_t clamp_fitness_attr(int32_t attr_idx, int32_t rank) noexcept {
    return attributes::clamp_rank(attr_idx, rank);
}

[[nodiscard]] constexpr SkillValue extract_skill_value(const Record& r, Skill skill) noexcept {
    if (skill == Skill::Strength) return r.strength;
    if (skill == Skill::Cardio) return r.cardio;
    return SkillValue{r.focus_level, r.focus_points, 0};
}

[[nodiscard]] inline bool parse_non_negative_int(std::string_view raw, int32_t& out) noexcept {
    while (!raw.empty() && (raw.front() == ' ' || raw.front() == '\t' || raw.front() == '\r' || raw.front() == '\n')) {
        raw.remove_prefix(1u);
    }
    while (!raw.empty() && (raw.back() == ' ' || raw.back() == '\t' || raw.back() == '\r' || raw.back() == '\n')) {
        raw.remove_suffix(1u);
    }
    if (raw.empty()) {
        return false;
    }
    int32_t value = 0;
    const auto res = std::from_chars(raw.data(), raw.data() + raw.size(), value, 10);
    if (res.ec != std::errc{} || res.ptr != raw.data() + raw.size() || value < 0) {
        return false;
    }
    out = value;
    return true;
}

// ---------------------------------------------------------------------------
// Portable Story VM Arena Scanner (injected memory operations for Win32 & tests)
// ---------------------------------------------------------------------------

struct ArenaOps {
    void* ctx = nullptr;
    ArenaBounds (*query_arena)(void* ctx) noexcept = nullptr;
    bool (*read_bytes)(void* ctx, std::uintptr_t addr, void* out, std::size_t n) noexcept = nullptr;
    bool (*replace_bytes)(void* ctx, std::uintptr_t addr, const void* before, const void* after, std::size_t n) noexcept = nullptr;
    bool (*scan_bytes)(void*, std::uintptr_t, void*, std::size_t) noexcept = nullptr;
};

struct WriteResult {
    bool ok = false;
    SkillValue old_value{};
    SkillValue new_value{};
    bool level_changed = false;
};

class ArenaScanner {
public:
    void forget() noexcept {
        arena_ = {};
        bound_ = {};
        found_ = {};
        ambiguous_ = {};
        scan_offset_ = 0u;
        retry_at_ = 0.0;
        missed_passes_ = 0;
    }

    [[nodiscard]] std::size_t total_scanned_bytes() const noexcept { return total_scanned_bytes_; }
    void reset_scanned_bytes() noexcept { total_scanned_bytes_ = 0u; }

    // Advances arena scanning (at most 1 MiB per call) only when `wanted_mask` requests a character
    // that isn't bound yet. Returns bitmask of ready characters (bit 0 = Jason, bit 1 = Lucia).
    [[nodiscard]] unsigned poll(double now_sec, unsigned wanted_mask, bool game_ready, const ArenaOps& ops) noexcept {
        if (!game_ready || ops.query_arena == nullptr || ops.read_bytes == nullptr) {
            forget();
            return 0u;
        }
        const ArenaBounds live = ops.query_arena(ops.ctx);
        if (!(live == arena_)) {
            forget();
            arena_ = live;
        }
        if (!arena_.valid()) {
            return 0u;
        }

        unsigned mask = 0u;
        Record r{};
        std::uintptr_t addr = 0u;
        for (int who = 0; who < kCharacterCount; ++who) {
            const std::size_t wi = static_cast<std::size_t>(who);
            if (resolve(bound_[wi], who, r, addr, ops)) {
                mask |= (1u << wi);
            } else {
                bound_[wi] = {};
            }
        }

        if ((scan_offset_ == 0u && (wanted_mask & ~mask) == 0u) || now_sec < retry_at_) {
            return mask;
        }

        // Bounded scan: kArenaScanBudgetBytes per tick so frame pacing stays smooth.
        constexpr int kScanBatches = static_cast<int>(kArenaScanBudgetBytes / kArenaChunkBytes);
        std::array<std::uintptr_t, kArenaChunkBytes / sizeof(std::uintptr_t)> chunk{};
        const auto total = arena_.size + arena_.second_size;
        const auto scan = ops.scan_bytes ? ops.scan_bytes : ops.read_bytes;
        for (int batch = 0; batch < kScanBatches && scan_offset_ < total; ++batch) {
            const bool first = scan_offset_ < arena_.size;
            const auto bytes = std::min(sizeof(chunk), (first ? arena_.size : total) - scan_offset_);
            const auto start = first ? arena_.base + scan_offset_ : arena_.second + (scan_offset_ - arena_.size);
            if (!scan(ops.ctx, start, chunk.data(), bytes)) {
                forget();
                return 0u;
            }
            total_scanned_bytes_ += bytes;
            const std::size_t words = bytes / sizeof(std::uintptr_t);
            for (std::size_t i = 0u; i < words; ++i) {
                if ((chunk[i] & kHeaderMask) == arena_.map_type) {
                    inspect_map(start + i * sizeof(std::uintptr_t), ops);
                }
            }
            scan_offset_ += bytes;
        }

        if (scan_offset_ < total) {
            return mask;
        }

        mask = 0u;
        for (int who = 0; who < kCharacterCount; ++who) {
            const std::size_t wi = static_cast<std::size_t>(who);
            bound_[wi] = ambiguous_[wi] ? Binding{} : found_[wi];
            if (resolve(bound_[wi], who, r, addr, ops)) {
                mask |= (1u << wi);
            }
            found_[wi] = {};
            ambiguous_[wi] = false;
        }
        scan_offset_ = 0u;
        missed_passes_ = ((wanted_mask & ~mask) != 0u) ? std::min(missed_passes_ + 1, 5) : 0;
        const double backoff = std::min(30.0, 2.0 * static_cast<double>(1 << std::max(0, missed_passes_ - 1)));
        retry_at_ = std::isfinite(now_sec) ? (now_sec + backoff) : 0.0;
        return mask;
    }

    [[nodiscard]] bool read_skill(int who, Skill skill, SkillValue& out, const ArenaOps& ops) const noexcept {
        Record r{};
        std::uintptr_t addr = 0u;
        if (!is_valid_character(who) || !resolve(bound_[static_cast<std::size_t>(who)], who, r, addr, ops)) {
            return false;
        }
        out = extract_skill_value(r, skill);
        return true;
    }

    [[nodiscard]] WriteResult write_skill(int who, Skill skill, SkillValue desired, const ArenaOps& ops) const noexcept {
        WriteResult res{};
        if (!is_valid_character(who) || !is_allowed_value(who, skill, desired) ||
            ops.query_arena == nullptr || ops.read_bytes == nullptr || ops.replace_bytes == nullptr) {
            return res;
        }
        const ArenaBounds live = ops.query_arena(ops.ctx);
        Record r{};
        std::uintptr_t base = 0u;
        if (!arena_.valid() || !(live == arena_) ||
            !resolve(bound_[static_cast<std::size_t>(who)], who, r, base, ops)) {
            return res;
        }

        const SkillValue old = extract_skill_value(r, skill);
        const std::size_t bytes = (skill == Skill::Focus) ? (2u * sizeof(int32_t)) : sizeof(SkillValue);
        const std::uintptr_t field = base + (skill == Skill::Strength ? offsetof(Record, strength)
                                           : skill == Skill::Cardio   ? offsetof(Record, cardio)
                                                                      : offsetof(Record, focus_level));
        if (!(old == desired) && !ops.replace_bytes(ops.ctx, field, &old, &desired, bytes)) {
            return res;
        }

        if (skill == Skill::Strength) {
            const int32_t shape = body_type_for_strength_weight(desired.level, r.weight);
            if (shape != r.body &&
                !ops.replace_bytes(ops.ctx, base + offsetof(Record, body), &r.body, &shape, sizeof(shape))) {
                if (!(old == desired)) {
                    (void)ops.replace_bytes(ops.ctx, field, &desired, &old, bytes);
                }
                return res;
            }
        }

        SkillValue verify{};
        if (!read_skill(who, skill, verify, ops) || !(verify == desired)) {
            return res;
        }
        res.ok = true;
        res.old_value = old;
        res.new_value = desired;
        res.level_changed = (old.level != desired.level);
        return res;
    }

private:
    template <class T>
    [[nodiscard]] bool load_at(std::uintptr_t p, T& out, const ArenaOps& ops) const noexcept {
        return arena_.contains(p, sizeof(T)) && ops.read_bytes(ops.ctx, p, &out, sizeof(T));
    }

    [[nodiscard]] bool header_at(std::uintptr_t p, MapHeader& h, const ArenaOps& ops) const noexcept {
        return load_at(p, h, ops) &&
               (h.type & kHeaderMask) == arena_.map_type &&
               h.stride == sizeof(MapEntry) &&
               h.count > 0u &&
               h.count <= h.capacity &&
               h.capacity <= 256u &&
               arena_.contains(p, sizeof(MapHeader) + static_cast<std::size_t>(h.capacity) * sizeof(MapEntry));
    }

    [[nodiscard]] bool resolve(Binding b, int who, Record& r, std::uintptr_t& out_field, const ArenaOps& ops) const noexcept {
        if (!is_valid_character(who) || b.map == 0u) {
            return false;
        }
        const std::size_t wi = static_cast<std::size_t>(who);
        MapHeader h{};
        MapEntry e{};
        Owner owner{};
        if (!header_at(b.map, h, ops) ||
            b.slot >= h.capacity ||
            !load_at(b.map + sizeof(MapHeader) + static_cast<std::size_t>(b.slot) * sizeof(MapEntry), e, ops) ||
            e.key != kCharacterHashes[wi] ||
            !load_at(e.owner, owner, ops) ||
            owner.character != kCharacterHashes[wi] ||
            owner.index != static_cast<uint32_t>(who) ||
            owner.scope != kScopeHashes[wi] ||
            !arena_.contains(owner.physique, sizeof(std::uintptr_t) + sizeof(Record))) {
            return false;
        }
        out_field = owner.physique + sizeof(std::uintptr_t);
        return load_at(out_field, r, ops) &&
               r.character == kCharacterHashes[wi] &&
               is_allowed_value(who, Skill::Strength, r.strength) &&
               is_allowed_value(who, Skill::Cardio, r.cardio) &&
               r.weight >= 0 && r.weight <= 3 &&
               r.body >= 0 && r.body <= 4 * highest_level_index(who, Skill::Strength) + 3 &&
               r.focus_level >= 0 && r.focus_level <= kTopRegularLevel &&
               r.focus_points >= 0;
    }

    void inspect_map(std::uintptr_t p, const ArenaOps& ops) noexcept {
        MapHeader h{};
        if (!header_at(p, h, ops)) {
            return;
        }
        std::array<MapEntry, 256> entries{};
        if (!ops.read_bytes(ops.ctx, p + sizeof(MapHeader), entries.data(),
                            static_cast<std::size_t>(h.capacity) * sizeof(MapEntry))) {
            return;
        }
        for (uint32_t i = 0u; i < h.capacity; ++i) {
            const int who = (entries[i].key == kCharacterHashes[0]) ? 0
                          : (entries[i].key == kCharacterHashes[1]) ? 1
                                                                    : -1;
            if (who < 0) {
                continue;
            }
            const std::size_t wi = static_cast<std::size_t>(who);
            const Binding candidate{p, i};
            Record r{};
            std::uintptr_t address = 0u;
            std::uintptr_t previous = 0u;
            if (!resolve(candidate, who, r, address, ops)) {
                continue;
            }
            if (found_[wi].map != 0u && (!resolve(found_[wi], who, r, previous, ops) || previous != address)) {
                ambiguous_[wi] = true;
            }
            found_[wi] = candidate;
        }
    }

    ArenaBounds arena_{};
    std::array<Binding, kCharacterCount> bound_{};
    std::array<Binding, kCharacterCount> found_{};
    std::array<bool, kCharacterCount> ambiguous_{};
    std::size_t scan_offset_ = 0u;
    double retry_at_ = 0.0;
    int missed_passes_ = 0;
    std::size_t total_scanned_bytes_ = 0u;
};

// ---------------------------------------------------------------------------
// Shared UI <-> Script-thread state & snapshots
// ---------------------------------------------------------------------------

struct SkillLock {
    bool locked = false;
    SkillValue target{};
};

struct CharacterSnapshot {
    bool vm_ready = false;
    std::array<SkillValue, kSkillCount> skills{};
    FitnessAttributes fitness{};
    bool playing_this_lead = false;
    int32_t live_health = -1;
    int32_t live_max_health = -1;
};

struct TrainingState {
    std::array<std::array<SkillLock, kSkillCount>, kCharacterCount> locks{};
    std::array<CharacterSnapshot, kCharacterCount> snapshots{};
    unsigned page_watch_mask = 0u;      // bit 0 = Jason, bit 1 = Lucia (set while UI page is being built)
    double page_watch_ttl_sec = 0.0;    // counts down on script tick so scanning stops promptly after leaving page
};

struct TrainingRuntime {
    ArenaScanner scanner{};
    unsigned located_mask = 0u;
    double clock_sec = 0.0;
    double next_poll_sec = 0.0;
    double next_fitness_sec = 0.0;
};

[[nodiscard]] inline bool any_lock_enabled(const TrainingState& st) noexcept {
    for (const auto& ch : st.locks) {
        for (const auto& sk : ch) {
            if (sk.locked) {
                return true;
            }
        }
    }
    return false;
}

[[nodiscard]] inline unsigned locked_character_mask(const TrainingState& st) noexcept {
    unsigned mask = 0u;
    for (int who = 0; who < kCharacterCount; ++who) {
        for (int s = 0; s < kSkillCount; ++s) {
            if (st.locks[static_cast<std::size_t>(who)][static_cast<std::size_t>(s)].locked) {
                mask |= (1u << static_cast<unsigned>(who));
            }
        }
    }
    return mask;
}

[[nodiscard]] inline std::string format_levels_summary(const CharacterSnapshot& snap) {
    if (!snap.vm_ready) {
        return "";
    }
    char buf[64]{};
    std::snprintf(buf, sizeof(buf), "%d / %d / %d",
                  snap.skills[0].level + 1,
                  snap.skills[1].level + 1,
                  snap.skills[2].level + 1);
    return buf;
}

[[nodiscard]] inline std::string format_attr_number(int32_t value) {
    return value >= 0 ? std::to_string(value) : std::string("-");
}

} // namespace vise_menu::training
