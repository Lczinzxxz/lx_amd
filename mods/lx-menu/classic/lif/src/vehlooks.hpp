#pragma once
// Vehicle customisation. In GTA VI 1.0.2.1 a car's paint, tint, neon and wheels are mod items ("recipes"), fitted with
// 0xF8D9720AB9633C40(vehicle, item, 0), the call the game's own scripts and mod shop use.
//
// - The ready looks (5 paint slots of 11 colours, 20 window tints, 4 neons, 14 wheel sets) are ViceMenu's table, from
//   ViceHook 0.6.0 by Ethan Aldrich (github.com/0x000NULL/vicehook, MIT): menu/spawnlist.h kLooks, ids from the save
//   editor's vehparts.json, names from the game's story item catalogue. Tested there in game (VIctory, 2026-12-10).
// - Custom paint is Kerosene 0.10.2's Vehicle Mods (ACDevkit and the Kerosene contributors, MIT; pull request #23 by
//   Marek-Codex, catalogue offsets from letilav0's VISE, MIT): the game's paint items are read from its mod-item
//   catalogue with their colour, and the one nearest to the colour you pick is fitted. Same build only (PE timestamp
//   1794606036), every read under SEH.
#include <windows.h>

#include <climits>
#include <cstdint>
#include <cstring>
#include <vector>

#include "game.hpp"

namespace vehlooks {

// ---- ViceMenu's looks (ViceHook 0.6.0, MIT) ----
struct Slot { const char* title; const uint32_t* ids; int count; const char* const* names; };

inline const char* const kPaintNames[] = {"Cinza porto", "Mogno", "Amarelo", "Marrom", "Bege escuro", "Verde pistache",
                                          "Azul escuro", "Azul metálico", "Azul porto", "Violeta", "Rosa"};
inline const uint32_t kPaint1[] = {0x1E999670, 0xBD7415B9, 0x05F909B9, 0x635D3720, 0xAD4290F0, 0x61474F9A, 0xB0682DDC, 0xBFA83E59, 0xF2E0D1BB, 0x157F8FF3, 0xC2526BAE};
inline const uint32_t kPaint2[] = {0xB0A8AB70, 0xFA3E35A5, 0xA999392E, 0x6EB5B144, 0xEC6A476B, 0x72F3A38B, 0xCFB2612E, 0x1B03E709, 0x011C9F39, 0x41439184, 0xE775A937};
inline const uint32_t kPaint3[] = {0xA9188516, 0x4DD5EE06, 0x66016D1F, 0x59D6C304, 0xE6830D51, 0xDAA709C4, 0x313D5DB7, 0xB63945C4, 0x07126057, 0x55ADF132, 0x0062CA27};
inline const uint32_t kPaint4[] = {0xFD5A426B, 0xBC8E2B32, 0xDAB8BAD5, 0xC5C69856, 0xE0CE81B3, 0x218FEFFD, 0xBE9DF279, 0x9EFC21CF, 0x9E172411, 0xB48A278B, 0xA4179310};
inline const uint32_t kPaint5[] = {0xD8E938A4, 0xD94595DB, 0x9B40358B, 0x3C82EF4B, 0x359E4D06, 0xA401EC54, 0x581076E9, 0x93EBAD1D, 0xB4580CB4, 0x0BDB6117, 0xBF15F016};
inline const uint32_t kTint[] = {0x9C56C109, 0xB17667D3, 0x20B53B47, 0x7DB06B78, 0x3AE2AFEC, 0x65F5E3D7, 0x616A4F6A, 0x2CF4CAFC, 0x1B1B682D, 0xEECB8EEC,
                                 0xCA30C7B9, 0xD8194106, 0x77551085, 0x9BD02262, 0x72FB3F1D, 0x47183F59, 0x6180A605, 0x9DF037C6, 0x0B3D1D5A, 0x05778032};
// Tint: front / back.
inline const char* const kTintNames[] = {"10% / 40%", "20% / 50%", "20% / 70%", "40% / 70%", "50% / 70%", "Fumê claro", "Fumê médio", "Fumê escuro", "Fumê bem escuro", "Blackout",
                                         "Limusine", "Tudo preto", "Ciano", "Azul", "Verde", "Laranja", "Rosa", "Roxo", "Vermelho", "Amarelo"};
inline const uint32_t kNeon[] = {0x6B5C3311, 0x9A2FFC41, 0xCCB1EBDE, 0xDF912DC6};
inline const char* const kNeonNames[] = {"Azul", "Branco", "Rosa choque", "Verde"};
inline const uint32_t kWheels[] = {0x1A4F9A66, 0x342B04DA, 0x82B967D4, 0x628D0D5F, 0x1B76F49F, 0x160C18A8, 0xCF70D000,
                                   0xAF30ACC9, 0xF01C02BB, 0x1CE9C9CA, 0x3B2EEA52, 0xAC091E72, 0xF10AF009, 0x6AC1534C};

inline const Slot kSlots[] = {
    {"Pintura 1", kPaint1, 11, kPaintNames}, {"Pintura 2", kPaint2, 11, kPaintNames}, {"Pintura 3", kPaint3, 11, kPaintNames},
    {"Pintura 4", kPaint4, 11, kPaintNames}, {"Pintura 5", kPaint5, 11, kPaintNames}, {"Insulfilm", kTint, 20, kTintNames},
    {"Neon", kNeon, 4, kNeonNames},
};
// kWheels is ViceMenu's "wheels" slot: sets of wheel positions (all four, the front pair...), not rims. In game it
// took the wheels off, so it isn't offered; rims come from the game's catalogue (slotItems below).
constexpr int kSlotCount = int(sizeof(kSlots) / sizeof(kSlots[0]));
static_assert(sizeof(kPaintNames) / sizeof(kPaintNames[0]) == 11 && sizeof(kTintNames) / sizeof(kTintNames[0]) == 20 &&
                  sizeof(kNeonNames) / sizeof(kNeonNames[0]) == 4,
              "one name per look");

// Adding a look replaces the slot's current one (ViceMenu, in game).
inline void addItem(const Vehicle& v, uint32_t item) { vh::invoke<void>(0xF8D9720AB9633C40ull, v, item, FALSE); }
inline void apply(const Vehicle& v, int slot, int option) {
    if (slot >= 0 && slot < kSlotCount && option >= 0 && option < kSlots[slot].count) addItem(v, kSlots[slot].ids[option]);
}

// ---- Kerosene 0.10.2's custom paint (MIT) ----
struct PaintItem { uint32_t item, slot; uint8_t r, g, b; };

constexpr uint32_t kSlotPaint1 = 0xFDB508CBu, kSlotPaint2 = 0x96853611u, kSlotPaintSec = 0x32A87BF6u;

namespace detail {
constexpr uint32_t kImageSize = 0x0B06D000u, kStamp = 1794606036u;
constexpr uint64_t kItemDatabaseBaseRva = 0x0AB83EC0, kModItemCatalogRva = 0x0AB83EB8;
constexpr uint64_t kModItemSlotNative = 0xAC7E989CA0303B7Aull;  // (item) -> slot hash
constexpr uint64_t kPaintRgbNative = 0xCC9674C536710C5Cull;     // (item, int* r, int* g, int* b) -> bool
constexpr uint32_t kTraitPaint = 0x03u;
constexpr size_t kMaxCandidates = 65536;

inline uint64_t g_base;
inline int g_state;  // 0 unchecked, 1 this build, -1 not

inline bool readable(uint64_t p, size_t n) {
    if (p < 0x10000 || p + n < p) return false;
    MEMORY_BASIC_INFORMATION mi;
    for (uint64_t q = p & ~0xFFFull; q < p + n; q += 0x1000)
        if (!VirtualQuery(reinterpret_cast<void*>(q), &mi, sizeof(mi)) || mi.State != MEM_COMMIT ||
            (mi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) || !(mi.Protect & 0xEE))
            return false;
    return true;
}
inline bool peek(uint64_t p, void* out, size_t n) {
    if (!readable(p, n)) return false;
    memcpy(out, reinterpret_cast<const void*>(p), n);
    return true;
}
inline bool check() {
    if (g_state) return g_state > 0;
    g_state = -1;
    g_base = reinterpret_cast<uint64_t>(getGameBase());
    uint32_t pe = 0, stamp = 0, size = 0;
    if (!g_base || !peek(g_base + 0x3C, &pe, 4) || pe < 0x40 || pe > 0x1000 || !peek(g_base + pe + 8, &stamp, 4) ||
        !peek(g_base + pe + 0x18 + 0x38, &size, 4))
        return false;
    if (stamp != kStamp || size != kImageSize) return false;
    g_state = 1;
    return true;
}
inline bool pointerLike(uint64_t p) { return p >= 0x10000ull && (p >> 47) == 0; }
inline bool paintSlot(uint32_t s) { return s == kSlotPaint1 || s == kSlotPaint2 || s == 0x5A3D8325u || s == kSlotPaintSec; }
inline uint8_t toByte(int32_t v) { return uint8_t(v < 0 ? 0 : v > 255 ? 255 : v); }

// Walks the catalogue under SEH (no C++ objects here). The paint items' hashes go to out.
inline bool guardedPaintHashes(uint32_t* out, size_t cap, size_t* found, uint32_t* total) {
    *found = 0;
    *total = 0;
    __try {
        const uint64_t cat = *reinterpret_cast<const uint64_t*>(g_base + kModItemCatalogRva);
        const uint64_t db = *reinterpret_cast<const uint64_t*>(g_base + kItemDatabaseBaseRva);
        if (!pointerLike(cat) || !pointerLike(db)) return false;
        const uint32_t count = *reinterpret_cast<const uint32_t*>(cat + 0x14);
        const uint64_t offsetsAt = *reinterpret_cast<const uint64_t*>(cat + 0x18);
        *total = count;
        if (count == 0 || count > 262144 || !pointerLike(offsetsAt)) return false;
        const auto* offsets = reinterpret_cast<const uint32_t*>(offsetsAt);
        for (uint32_t i = 0; i < count && *found < cap; ++i) {
            const uint32_t off = offsets[i];
            if (!off) continue;
            const auto* e = reinterpret_cast<const uint8_t*>(db + off);
            if (e[0x19] != 1) continue;  // not a mod item
            const uint32_t hash = *reinterpret_cast<const uint32_t*>(e + 0x20);
            if (!hash) continue;
            bool paint = false;
            const uint64_t meta = *reinterpret_cast<const uint64_t*>(e + 0x10);
            if (pointerLike(meta)) paint = paintSlot(*reinterpret_cast<const uint32_t*>(meta + 0x0C));
            if (!paint) {
                const uint32_t all = *reinterpret_cast<const uint32_t*>(e + 0x2C);
                const uint32_t first = e[0x70];
                const uint64_t traits = *reinterpret_cast<const uint64_t*>(e + 0x50);
                if (pointerLike(traits) && all > first && all - first <= 64) {
                    const auto* ids = reinterpret_cast<const uint32_t*>(traits + uint32_t(e[0x71]) * 4u);
                    for (uint32_t j = 0; j < all - first && !paint; ++j) paint = ids[j] == kTraitPaint;
                }
            }
            if (paint) out[(*found)++] = hash;
        }
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}
}  // namespace detail

// Every mod item of one slot (its meta names the slot), read from the catalogue without native calls: rims, widebody.
// They belong to many cars' kits; one that isn't this car's kit does nothing when fitted.
constexpr uint32_t kSlotRims = 0x5FBD8E4Du, kSlotWidebody = 0x963C2DD1u;
namespace detail {
inline bool guardedSlotItems(uint32_t slot, uint32_t* out, size_t cap, size_t* found) {
    *found = 0;
    __try {
        const uint64_t cat = *reinterpret_cast<const uint64_t*>(g_base + kModItemCatalogRva);
        const uint64_t db = *reinterpret_cast<const uint64_t*>(g_base + kItemDatabaseBaseRva);
        if (!pointerLike(cat) || !pointerLike(db)) return false;
        const uint32_t count = *reinterpret_cast<const uint32_t*>(cat + 0x14);
        const uint64_t offsetsAt = *reinterpret_cast<const uint64_t*>(cat + 0x18);
        if (count == 0 || count > 262144 || !pointerLike(offsetsAt)) return false;
        const auto* offsets = reinterpret_cast<const uint32_t*>(offsetsAt);
        for (uint32_t i = 0; i < count && *found < cap; ++i) {
            if (!offsets[i]) continue;
            const auto* e = reinterpret_cast<const uint8_t*>(db + offsets[i]);
            if (e[0x19] != 1) continue;
            const uint32_t hash = *reinterpret_cast<const uint32_t*>(e + 0x20);
            const uint64_t meta = *reinterpret_cast<const uint64_t*>(e + 0x10);
            if (hash && pointerLike(meta) && *reinterpret_cast<const uint32_t*>(meta + 0x0C) == slot) out[(*found)++] = hash;
        }
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}
}  // namespace detail

inline std::vector<uint32_t> slotItems(uint32_t slot) {
    std::vector<uint32_t> out;
    if (!detail::check()) return out;
    std::vector<uint32_t> buf(4096);
    size_t n = 0;
    if (detail::guardedSlotItems(slot, buf.data(), buf.size(), &n)) out.assign(buf.begin(), buf.begin() + n);
    return out;
}

// Read once, the first time it's needed (about a second of native calls: ~4,000 paints in 1.0.2.1).
inline const std::vector<PaintItem>& paints() {
    using namespace detail;
    static std::vector<PaintItem> list;
    static int tries = 0;
    static bool done = false;
    if (done || tries >= 3 || !check()) return list;
    ++tries;
    std::vector<uint32_t> hashes(kMaxCandidates);
    size_t found = 0;
    uint32_t total = 0;
    if (!guardedPaintHashes(hashes.data(), hashes.size(), &found, &total) || total == 0) {
        logLine("LIF: vehicle paint catalogue couldn't be read");
        return list;
    }
    done = true;
    list.reserve(found);
    for (size_t i = 0; i < found; ++i) {
        const uint32_t h = hashes[i];
        alignas(16) int32_t r = 0, g = 0, b = 0;
        if (!(vh::invoke<uint64_t>(kPaintRgbNative, uint64_t(h), &r, &g, &b) & 0xFF)) continue;  // no colour
        const uint32_t slot = uint32_t(vh::invoke<uint64_t>(kModItemSlotNative, uint64_t(h)));
        if (!paintSlot(slot)) continue;
        list.push_back({h, slot, toByte(r), toByte(g), toByte(b)});
    }
    char m[120];
    snprintf(m, sizeof m, "LIF: vehicle paint catalogue: %u entries, %zu paints with a colour", total, list.size());
    logLine(m);
    return list;
}

inline const PaintItem* nearest(uint32_t slot, int r, int g, int b) {
    const PaintItem* best = nullptr;
    int64_t bestDist = INT64_MAX;
    for (const PaintItem& p : paints()) {
        if (p.slot != slot) continue;
        const int64_t dr = int64_t(p.r) - r, dg = int64_t(p.g) - g, db = int64_t(p.b) - b, d = dr * dr + dg * dg + db * db;
        if (d < bestDist) bestDist = d, best = &p;
        if (!d) break;
    }
    return best;
}

// The paint nearest to r, g, b on the primary (secondary: false) slot; false when the catalogue isn't there.
inline bool paint(const Vehicle& v, bool primary, int r, int g, int b) {
    const PaintItem* p = nearest(primary ? kSlotPaint1 : kSlotPaint2, r, g, b);
    if (!p && !primary) p = nearest(kSlotPaintSec, r, g, b);
    if (!p) return false;
    addItem(v, p->item);
    return true;
}

// Kerosene's quick colours.
struct Preset { const char* name; int r, g, b; };
inline const Preset kPresets[] = {
    {"Vermelho", 200, 20, 20},  {"Laranja", 245, 100, 15},       {"Amarelo", 245, 205, 25},  {"Verde-limão", 110, 225, 40},
    {"Verde escuro", 15, 95, 40}, {"Ciano", 25, 205, 235},       {"Azul", 20, 75, 225},      {"Roxo", 125, 35, 200},
    {"Rosa choque", 245, 55, 155}, {"Branco", 240, 240, 240},    {"Prata", 165, 170, 178},   {"Grafite", 48, 52, 58},
    {"Preto", 12, 12, 14},
};
constexpr int kPresetCount = int(sizeof(kPresets) / sizeof(kPresets[0]));

}  // namespace vehlooks
