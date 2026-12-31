#pragma once
// Training records adapted from Daniel210191's Kerosene PR #134 (MIT).
// License and attribution are in lif/LICENSE-KEROSENE.txt and CREDITS-LIF.md.
#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <cstring>

namespace training {
enum Skill { Strength, Cardio, Focus };
struct Value {
    int level = 0; // The game counts from zero.
    int points = 0;
    int sessions = 0;
    bool operator==(const Value &v) const { return level == v.level && points == v.points && sessions == v.sessions; }
};
constexpr uint32_t characters[] = {0x072b3ff4u, 0xd058819fu}; // Jason, Lucia
constexpr int highest(int who, Skill skill) { return who == 1 && skill == Strength ? 4 : 3; }
inline bool allowed(int who, Skill skill, Value v) {
    return who >= 0 && who < 2 && skill >= Strength && skill <= Focus
        && v.level >= 0 && v.level <= highest(who, skill)
        && v.points >= 0 && v.sessions >= 0 && v.sessions <= (skill == Focus ? 0 : 3);
}
unsigned ready(double now, unsigned wanted);
bool read(int who, Skill skill, Value &result);
bool write(int who, Skill skill, Value desired);
void forgetLocation();
} // namespace training

namespace training {
namespace {
struct Record {
    uint32_t character;
    int body, weight, weightPoints;
    float weightChange;
    Value strength, cardio;
    int focusLevel, focusPoints, updateStamp;
};
static_assert(sizeof(Value) == 12 && offsetof(Record, strength) == 20 && offsetof(Record, cardio) == 32);
// On Xbox game build 1.0.2.1 the mapped game image owns the story VM arena. Its character
// map links each key to a scoped character object and that object's physique.
// A saved copy of the physique alone cannot satisfy this chain.
struct Arena {
    uintptr_t base, size, mapType;
    bool contains(uintptr_t p, size_t n) const { return p >= base && n <= size && p - base <= size - n; }
};
struct MapHeader {
    uintptr_t type;
    uint32_t count, capacity;
    uintptr_t stride, flags, descriptor;
};
struct Entry {
    uint64_t bucket, key;
    uintptr_t owner;
};
struct Owner {
    uint8_t prefix[12];
    uint32_t character, index, scope;
    uint8_t otherFields[56];
    uintptr_t physique;
};
static_assert(sizeof(MapHeader) == 40 && sizeof(Entry) == 24 && offsetof(Owner, physique) == 0x50);
constexpr unsigned scopes[] = {0x25350e5cu, 0xb3634b85u};
struct Binding {
    uintptr_t map = 0;
    unsigned slot = 0;
};
Arena arena{};
Binding bound[2]{}, found[2]{};
bool ambiguous[2]{};
uintptr_t scanOffset = 0;
double retryAt = 0;
#ifndef LX_TRAINING_TEST
bool copyBytes(uintptr_t p, void *dest, size_t n) {
    SIZE_T got = 0;
    return ReadProcessMemory(GetCurrentProcess(), reinterpret_cast<const void *>(p), dest, n, &got) && got == n;
}
Arena currentArena() {
    const uintptr_t image = reinterpret_cast<uintptr_t>(getGameBase());
    uintptr_t base = 0, size = 0;
    if (!game::vspawn::ready() || image != game::vspawn::g_imgLo
        || game::vspawn::g_imgHi - image < 0xabce1b0 + sizeof(size)
        || !copyBytes(image + 0xabce178, &base, sizeof(base))
        || !copyBytes(image + 0xabce1b0, &size, sizeof(size))
        || !base || size < 4096 || size > 64 * 1024 * 1024 || base > UINTPTR_MAX - size)
        return {};
    // A runtime can suballocate the game heap or split it across multiple mappings.
    // Validate the entire guest-owned range before scanning or writing to it.
    const uintptr_t end = base + size;
    for (uintptr_t cursor = base; cursor < end;) {
        MEMORY_BASIC_INFORMATION region{};
        if (!VirtualQuery(reinterpret_cast<const void *>(cursor), &region, sizeof(region)) || region.State != MEM_COMMIT ||
            (region.Type != MEM_PRIVATE && region.Type != MEM_MAPPED) ||
            (region.Protect != PAGE_READWRITE && region.Protect != PAGE_WRITECOPY))
            return {};
        const uintptr_t next = uintptr_t(region.BaseAddress) + region.RegionSize;
        if (next <= cursor)
            return {};
        cursor = next;
    }
    return {base, size, image + 0xabc4750};
}
#else
Arena testArena{};
Arena currentArena() { return testArena; }
bool copyBytes(uintptr_t p, void *dest, size_t n) {
    if (!testArena.contains(p, n))
        return false;
    std::memcpy(dest, reinterpret_cast<const void *>(p), n);
    return true;
}
#endif
template <class T> bool loadAt(uintptr_t p, T &out) { return arena.contains(p, sizeof(out)) && copyBytes(p, &out, sizeof(out)); }
bool headerAt(uintptr_t p, MapHeader &h) {
    return loadAt(p, h) && h.type == arena.mapType && h.stride == sizeof(Entry) && h.count && h.count <= h.capacity &&
           h.capacity <= 256 && arena.contains(p, sizeof(h) + h.capacity * sizeof(Entry));
}
bool resolve(Binding b, int who, Record &r, uintptr_t &field) {
    MapHeader h;
    Entry e;
    Owner owner;
    if (!b.map || !headerAt(b.map, h) || b.slot >= h.capacity || !loadAt(b.map + sizeof(h) + b.slot * sizeof(e), e) ||
        e.key != characters[who] || !loadAt(e.owner, owner) || owner.character != characters[who] || owner.index != unsigned(who) ||
        owner.scope != scopes[who] || !arena.contains(owner.physique, sizeof(uintptr_t) + sizeof(Record)))
        return false;
    field = owner.physique + sizeof(uintptr_t);
    return loadAt(field, r) && r.character == characters[who] && allowed(who, Strength, r.strength) &&
           allowed(who, Cardio, r.cardio) && r.weight >= 0 && r.weight <= 3 && r.body >= 0 &&
           r.body <= 4 * highest(who, Strength) + 3 && r.focusLevel >= 0 && r.focusLevel <= 3 && r.focusPoints >= 0;
}
void inspectMap(uintptr_t p) {
    MapHeader h;
    if (!headerAt(p, h))
        return;
    Entry entries[256];
    if (!copyBytes(p + sizeof(h), entries, h.capacity * sizeof(Entry)))
        return;
    for (unsigned i = 0; i < h.capacity; ++i) {
        const int who = entries[i].key == characters[0] ? 0 : entries[i].key == characters[1] ? 1 : -1;
        if (who < 0)
            continue;
        Binding candidate{p, i};
        Record r;
        uintptr_t address, previous;
        if (!resolve(candidate, who, r, address))
            continue;
        if (found[who].map && (!resolve(found[who], who, r, previous) || previous != address))
            ambiguous[who] = true;
        found[who] = candidate;
    }
}
#ifndef LX_TRAINING_TEST
bool inStory() {
    if (getGameVersion() != game::vspawn::kBuild || !game::me().valid()
        || STREAMING::IS_PLAYER_SWITCH_IN_PROGRESS() || CAM::IS_SCREEN_FADED_OUT()) {
        return false;
    }
    const auto character = uint32_t(PLAYER::VI_GET_PLAYER_CHARACTER_HASH(PLAYER::GET_PLAYER_INDEX()));
    return character == characters[0] || character == characters[1];
}

void syncStat(int who, Skill skill, int level) {
    if (!nativeExists(0xE368BC003B701E68ull)
        || !nativeExists(0x37FD10C1898043D5ull)
        || !nativeExists(0x6A19A1115B220A20ull)) {
        return;
    }
    unsigned id[4] = {0x29bf0dee,
                      skill == Strength ? 0xba36579au
                      : skill == Cardio ? 0x151fa137u
                                        : 0xe391e9e5u,
                      who == 0 ? 0x25350e5cu : 0xb3634b85u, ~0u};
    const Any key = reinterpret_cast<Any>(id);
    alignas(16) int64_t old = -1;
    if (STATS::STAT_ID_IS_VALID(key) && STATS::STAT_ID_GET_INT(key, reinterpret_cast<Any>(&old)) && int(old) != level)
        STATS::STAT_ID_SET_INT(key, level);
}
void syncAppearance(int who, int level) {
    constexpr int muscleLook[] = {40, 60, 80, 90, 100};
    constexpr uint64_t charId = 0x0cde8acb5d22736dull, get = 0x5bea2e0b99571f5aull, set = 0xc9441974e6fa0bd7ull;
    if (!nativeExists(charId) || !nativeExists(get) || !nativeExists(set))
        return;
    const int id = vh::invoke<int>(charId, characters[who]);
    if (id < 0)
        return;
    const int old = vh::invoke<int>(get, id, 29);
    const int target = who == 0 && level == 3 ? 100 : muscleLook[level];
    if (old < 0 || old > 100)
        return;
    if (old != target)
        vh::invoke<void>(set, id, 29, target);
    if (uint32_t(PLAYER::VI_GET_PLAYER_CHARACTER_HASH(PLAYER::GET_PLAYER_INDEX())) == characters[who]) {
        const auto ped = PLAYER::PLAYER_PED_ID();
        if (ped.valid() && ATTRIBUTE::GET_ATTRIBUTE_RANK(ped, 29) != target)
            ATTRIBUTE::SET_ATTRIBUTE_BASE_RANK(ped, 29, target);
    }
}
#endif

bool replaceBytes(uintptr_t field, const void *before, const void *after, size_t size) {
    if (!arena.contains(field, size)) return false;
#ifndef LX_TRAINING_TEST
    unsigned char current[sizeof(Value)];
    SIZE_T n = 0;
    auto *dest = reinterpret_cast<void *>(field);
    return size <= sizeof(current) && ReadProcessMemory(GetCurrentProcess(), dest, current, size, &n) && n == size &&
           !std::memcmp(before, current, size) && WriteProcessMemory(GetCurrentProcess(), dest, after, size, &n) && n == size;
#else
    if (!testArena.contains(field, size) || std::memcmp(reinterpret_cast<void *>(field), before, size))
        return false;
    std::memcpy(reinterpret_cast<void *>(field), after, size);
    return true;
#endif
}
} // namespace

void forgetLocation() {
    arena = {};
    bound[0] = bound[1] = found[0] = found[1] = {};
    ambiguous[0] = ambiguous[1] = false;
    scanOffset = 0;
    retryAt = 0;
}
unsigned ready(double now, unsigned wanted) {
#ifndef LX_TRAINING_TEST
    if (!inStory()) {
        forgetLocation();
        return 0;
    }
#endif
    const Arena live = currentArena();
    if (live.base != arena.base || live.size != arena.size || live.mapType != arena.mapType) {
        forgetLocation();
        arena = live;
    }
    if (!arena.base)
        return 0;
    unsigned mask = 0;
    Record r;
    uintptr_t addr;
    for (int who = 0; who < 2; ++who) {
        if (resolve(bound[who], who, r, addr))
            mask |= 1u << who;
        else
            bound[who] = {};
    }
    if ((!scanOffset && !(wanted & ~mask)) || now < retryAt)
        return mask;
    // Search only the current arena, with a bounded amount of work per frame.
    static uintptr_t chunk[0x10000 / sizeof(uintptr_t)];
    for (int batch = 0; batch < 8 && scanOffset < arena.size; ++batch) {
        const size_t bytes = std::min<size_t>(sizeof(chunk), arena.size - scanOffset);
        const uintptr_t start = arena.base + scanOffset;
        if (!copyBytes(start, chunk, bytes)) {
            forgetLocation();
            return 0;
        }
        for (size_t i = 0; i < bytes / sizeof(uintptr_t); ++i)
            if (chunk[i] == arena.mapType)
                inspectMap(start + i * sizeof(uintptr_t));
        scanOffset += bytes;
    }
    if (scanOffset < arena.size)
        return mask;
    mask = 0;
    for (int who = 0; who < 2; ++who) {
        bound[who] = ambiguous[who] ? Binding{} : found[who];
        if (resolve(bound[who], who, r, addr))
            mask |= 1u << who;
        found[who] = {};
        ambiguous[who] = false;
    }
    scanOffset = 0;
    retryAt = now + 2;
    return mask;
}
Value skillValue(const Record &r, Skill skill) {
    return skill == Strength ? r.strength : skill == Cardio ? r.cardio : Value{r.focusLevel, r.focusPoints, 0};
}
bool read(int who, Skill skill, Value &result) {
    Record r;
    uintptr_t address;
    if (who < 0 || who > 1 || skill < Strength || skill > Focus
        || !resolve(bound[who], who, r, address)) {
        return false;
    }
    result = skillValue(r, skill);
    return true;
}
bool write(int who, Skill skill, Value desired) {
#ifndef LX_TRAINING_TEST
    if (!inStory()) return false;
#endif
    Record r;
    uintptr_t base;
    const auto live = currentArena();
    if (!arena.base || live.base != arena.base || live.size != arena.size || live.mapType != arena.mapType || who < 0 || who > 1 ||
        !allowed(who, skill, desired) || !resolve(bound[who], who, r, base))
        return false;
    const auto old = skillValue(r, skill);
    const size_t bytes = skill == Focus ? 2 * sizeof(int) : sizeof(Value);
    const uintptr_t field = base + (skill == Strength ? offsetof(Record, strength)
                                    : skill == Cardio ? offsetof(Record, cardio)
                                                      : offsetof(Record, focusLevel));
    if (!(old == desired) && !replaceBytes(field, &old, &desired, bytes))
        return false;
    if (skill == Strength) {
        // Types 0..15 cover four strength and four weight grades. Lucia's
        // fifth strength grade has just one presentation, type 16, at any weight.
        const int shape = std::min(16, 4 * desired.level + r.weight);
        if (shape != r.body && !replaceBytes(base + offsetof(Record, body), &r.body, &shape, sizeof(shape))) {
            if (!(old == desired))
                replaceBytes(field, &desired, &old, bytes);
            return false;
        }
    }
#ifndef LX_TRAINING_TEST
    if (old.level != desired.level) {
        syncStat(who, skill, desired.level);
        if (skill == Strength)
            syncAppearance(who, desired.level);
    }
#endif
    Value verify;
    return read(who, skill, verify) && verify == desired;
}
#ifdef LX_TRAINING_TEST
void setTestArena(void *data, size_t length, uintptr_t mapType) {
    forgetLocation();
    testArena = {reinterpret_cast<uintptr_t>(data), length, mapType};
}
#endif
} // namespace training
