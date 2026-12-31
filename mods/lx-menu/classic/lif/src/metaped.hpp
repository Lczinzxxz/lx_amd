#pragma once
// Clothes off the ped you control, through the game's own MetaPed code. Port of Kerosene's src/metaped.cpp (MIT,
// CREDITS-AND-LICENSES.md; arcalone's approach in Kerosene issue #13), checked there against game 1.0.2.1:
//   0x027AB720  void (CPed*, const {u32* categories; u32 count; u32 pad}*, removedOut* or null, u8 flags)
//               removes every component in those categories from the live ped and queues its rebuild
//   0x0526E340  CPed* from the 16-byte entity reference; 0x00FE83B0 MetaPed object from the ped's ECS handle (+0x9C)
//   MetaPed component list: count +0x160, blocks of 3 at +0x168 + (i/3)*8, entry (i%3)*0x28, definition +0x54 category
//   Dressing again (story characters, from the game's own record of the look): 0x0384FA70's sequence, see dress().
// Hair, face, eyes, teeth, nails and the two body layers (basetops, basebottoms) are never removed.
#include <windows.h>

#include <algorithm>
#include <cstring>
#include <string>
#include <vector>

#include "../sdk/vicehook/main.h"

namespace metaped {
namespace detail {
struct Named { uint32_t hash; const char* name; };
// Clothing that covers the body: only taken off a ped that has both base layers under it.
const Named kCovering[] = {
    // underwear and swimwear (0.9.2: off too, as before; the two body layers stay)
    {0x768BC00Au, "undies"}, {0x3E3E663Eu, "altundies"}, {0xC78A7E1Bu, "proxyundies"}, {0xA997270Cu, "bras"}, {0x05028601u, "altbras"}, {0xF8B760F6u, "proxybras"}, {0xB26E035Du, "lingerie"}, {0x156C4292u, "altlingerie"}, {0x8BE5B104u, "proxylingerie"}, {0x1FA32872u, "swimsuit"}, {0x12E116B2u, "altswimsuit"}, {0xDBF778A1u, "proxyswimsuit"},
    {0x1B3E549Cu, "shirts"}, {0xD0C4E8D3u, "altshirts"}, {0xC4F25EB5u, "proxyshirts"}, {0xB7174333u, "tshirts"},
    {0x2530336Du, "alttshirts"}, {0x1D36A415u, "proxytshirts"}, {0x3F50F104u, "tanktops"},
    {0xCDC8E407u, "alttanktops"}, {0xC18815D6u, "proxytanktops"}, {0x690FFEE0u, "sweatshirts"},
    {0x2CAA4535u, "altsweatshirts"}, {0x332E92D8u, "proxysweatshirts"}, {0x70D4BE6Au, "hoodies"},
    {0x0818A780u, "althoodies"}, {0x7C3C43E7u, "proxyhoodies"}, {0xB82D0DBAu, "jackets"}, {0xAD664D61u, "altjackets"},
    {0x53D302D9u, "proxyjackets"}, {0xE06D30CEu, "coats"}, {0xECE2D351u, "altcoats"}, {0x9DEBFCC2u, "proxycoats"},
    {0x485EE834u, "vests"}, {0x52B16A2Eu, "altvests"}, {0x995B4F19u, "proxyvests"}, {0xAC641C9Au, "gilets"},
    {0x69BE105Fu, "altgilets"}, {0x58FED40Cu, "proxygilets"}, {0xE067789Fu, "dress"}, {0xF6DA9DB6u, "altdress"},
    {0x98647411u, "proxydress"}, {0x596DBAB8u, "costume"}, {0xF6D4976Du, "cycling"}, {0x1D4C528Au, "pants"},
    {0xC9A23663u, "altpants"}, {0xAED56539u, "proxypants"}, {0x917311A8u, "shorts"}, {0x49C12CE0u, "altshorts"},
    {0xF5D208E9u, "proxyshorts"}, {0xA0E3AB7Fu, "skirts"}, {0xDAB87ACEu, "altskirts"}, {0xFC364CF7u, "proxyskirts"},
    {0xD7C6BADDu, "shoes"}, {0xC694E875u, "altshoes"}, {0xF861E7CAu, "proxyshoes"}, {0x777EC6EFu, "boots"},
    {0x2393DFC8u, "altboots"}, {0xABDEF141u, "proxyboots"}, {0x7B420F92u, "socks"}, {0x0F8C1911u, "altsocks"},
    {0x6034E61Eu, "proxysocks"}, {0xEABE0032u, "gloves"}, {0xBF41715Du, "altgloves"}, {0x8947A41Cu, "proxygloves"},
    {0xF8BB65BEu, "armortorso"}, {0xD61925EEu, "altarmortorso"}, {0x67C09EC8u, "proxyarmortorso"},
    {0x23858DCEu, "armorarm"}, {0xDF42DDF8u, "altarmorarm"}, {0x12805080u, "proxyarmorarm"},
    {0x8E88BCDEu, "armorleg"}, {0xF31023B4u, "altarmorleg"}, {0xD8814344u, "proxyarmorleg"},
};
// Accessories: on and over the clothes (hats, glasses, jewellery, bags, holsters...); safe on any ped.
const Named kAccessories[] = {
    {0x9925C067u, "hats"}, {0x1D79B81Cu, "althats"}, {0xF9C3EB12u, "proxyhats"}, {0x119F1244u, "helmets"},
    {0xFC12C26Eu, "althelmets"}, {0x6AA98185u, "proxyhelmets"}, {0x7505EF42u, "masks"}, {0xAD29236Eu, "altmasks"},
    {0xD06BD5B2u, "proxymasks"}, {0xD49A5421u, "shades"}, {0xBE054C73u, "altshades"}, {0x1C1DD8CEu, "proxyshades"},
    {0x7A4CDFC3u, "goggles"}, {0xBD36AE49u, "altgoggles"}, {0x3599A872u, "proxygoggles"}, {0xBCC9A791u, "headphones"},
    {0xC721C2ABu, "altheadphones"}, {0x29972BF5u, "proxyheadphones"}, {0xCDD4AEB5u, "haircaps"},
    {0x1B59D99Eu, "althaircaps"}, {0x589AD0AEu, "proxyhaircaps"}, {0x83258230u, "hairaccessories"},
    {0x515C25F5u, "althairaccessories"}, {0xD252B18Fu, "proxyhairaccessories"}, {0xB8F8D0AEu, "bandanas"},
    {0x2406AF37u, "altbandanas"}, {0x5519B61Au, "proxybandanas"}, {0x5FC29285u, "neckwear"},
    {0xFE75E818u, "altneckwear"}, {0xE55253E8u, "proxyneckwear"}, {0x284F1925u, "necklaces"},
    {0xC9789984u, "altnecklaces"}, {0x357638EAu, "proxynecklaces"}, {0x7939AA29u, "rings"}, {0x804BC50Du, "altrings"},
    {0x7B434C9Au, "proxyrings"}, {0xE42FA6F7u, "bracelets"}, {0x7FE84E9Eu, "watches"}, {0xFA35111Fu, "altwatches"},
    {0x5B72184Au, "proxywatches"}, {0x1B2AE76Cu, "piercings"}, {0x0F334493u, "altpiercings"},
    {0x4835F342u, "proxypiercings"}, {0x3F7F3587u, "badges"}, {0x35BC0933u, "altbadges"},
    {0x3ABFC3EEu, "proxybadges"}, {0xF833735Au, "pins"}, {0xF463F569u, "altpins"}, {0x3620668Eu, "proxypins"},
    {0x5374A87Eu, "patches"}, {0x98C1C4CEu, "altpatches"}, {0xAE0CADF3u, "proxypatches"},
    {0x2BBA24D3u, "beltbuckles"}, {0x71C2EC23u, "altbeltbuckles"}, {0x041E206Du, "proxybeltbuckles"},
    {0x877A2CF7u, "suspenders"}, {0x81332D8Cu, "altsuspenders"}, {0x507C807Du, "proxysuspenders"},
    {0x76F0E272u, "aprons"}, {0x35C97FE3u, "altaprons"}, {0x1D59E7C9u, "proxyaprons"},
    {0x9BD332FBu, "holstersshoulder"}, {0x2BEF17A5u, "altholstersshoulder"}, {0x3EFBF17Au, "proxyholstersshoulder"},
    {0xE193801Eu, "holstersleg"}, {0xF6C29CF8u, "altholstersleg"}, {0x423D8367u, "proxyholstersleg"},
    {0xECA1A362u, "holstersarm"}, {0x95C392B3u, "altholstersarm"}, {0x813B3D06u, "proxyholstersarm"},
    {0xA0D27180u, "backpacks"}, {0x874E227Fu, "altbackpacks"}, {0x1C25FCFFu, "proxybackpacks"},
    {0x8D150D40u, "handbags"}, {0xB699A081u, "althandbags"}, {0x5FA93914u, "proxyhandbags"},
    {0xB57E3AA1u, "dufflebags"}, {0x9B20585Au, "altdufflebags"}, {0x6A3525F3u, "proxydufflebags"},
    {0xBC87A0F7u, "slings"}, {0xF8F6EA7Du, "altslings"}, {0xB6AA477Fu, "proxyslings"}, {0x36F78B53u, "bagstraps"},
    {0x198C9A6Eu, "altbagstraps"}, {0xBB96160Du, "proxybagstraps"}, {0x1ED4D745u, "parachutes"},
    {0x75060BEDu, "altparachutes"}, {0x9899D996u, "proxyparachutes"}, {0xA478703Eu, "lights"},
    {0x6D7004FEu, "altlights"}, {0x3E433B5Fu, "proxylights"}, {0xEF9F3DC2u, "wings"}, {0x46B0D46Fu, "altwings"},
    {0x25EDE02Au, "proxywings"}, {0xBF718B3Au, "wraps"}, {0xD2F55047u, "altwraps"}, {0x398A31B5u, "proxywraps"},
};
constexpr uint32_t kBaseTops = 0x34596CE1u, kBaseBottoms = 0x4E347DC1u;  // joaat("basetops"), joaat("basebottoms")
// Story and cutscene models (cs_mandy...) have bodyuppers / bodylowers as their body (Kerosene 0.10.0).
constexpr uint32_t kBodyUppers = 0x3817131Du, kBodyLowers = 0x44925BFDu;
const Named kKept[] = {  // named for the log and lab mped; never removed
    {kBaseTops, "basetops"}, {kBaseBottoms, "basebottoms"}, {kBodyUppers, "bodyuppers"}, {kBodyLowers, "bodylowers"}, {0xAC82AD6Bu, "fullbody"}, {0x378AD10Cu, "heads"},
    {0xEA24B45Eu, "eyes"}, {0x96EDAE5Cu, "teeth"}, {0xDE72533Bu, "eyelashes"}, {0x864B03AEu, "hair"},
    {0x44D2709Fu, "beard"},
};


inline bool in(const Named* b, const Named* e, uint32_t h) {
    for (const Named* p = b; p != e; ++p)
        if (p->hash == h) return true;
    return false;
}
inline bool covering(uint32_t h) { return in(std::begin(kCovering), std::end(kCovering), h); }
inline bool accessory(uint32_t h) { return in(std::begin(kAccessories), std::end(kAccessories), h); }
inline bool has(const std::vector<uint32_t>& v, uint32_t h) { return std::find(v.begin(), v.end(), h) != v.end(); }

constexpr uint32_t kImageSize = 0x0B06D000u, kStamp = 1794606036u;
constexpr uint64_t kResolveRva = 0x0526E340, kMetaRva = 0x00FE83B0, kRemoveRva = 0x027AB720;
constexpr uint64_t kNewInvRva = 0x01AD8D40, kAttachRva = 0x01AD8A60, kFillRva = 0x02772770, kBuildRva = 0x027993D0,
                   kBuiltRva = 0x0384FD20, kCopy20Rva = 0x02FA9450, kFailedRva = 0x02799220, kCopy4Rva = 0x013B41F0,
                   kNopRva = 0x00004380, kPedPoolRva = 0x0ABB6918;
inline const uint8_t kResolveSig[] = {0x56, 0x48, 0x83, 0xEC, 0x20, 0xE8};
inline const uint8_t kMetaSig[] = {0x89, 0xC8, 0x25, 0x00, 0x00, 0x3E, 0x00, 0x3D, 0x00, 0x00, 0x06, 0x00};
inline const uint8_t kRemoveSig[] = {0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x85, 0xC9,
                                     0x74, 0x48, 0x83, 0x7A, 0x08, 0x00, 0x48, 0x89, 0xD7, 0x74, 0x3F, 0x8B, 0xA9, 0x9C, 0x00, 0x00, 0x00};
inline const uint8_t kNewInvSig[] = {0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xCE};
inline const uint8_t kAttachSig[] = {0x41, 0xB0, 0x02, 0xE9, 0xA8, 0x03, 0x00, 0x00};
inline const uint8_t kFillSig[] = {0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0xA8};
inline const uint8_t kBuildSig[] = {0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0x98, 0x00, 0x00, 0x00, 0x89, 0xCE};
inline const uint8_t kBuiltSig[] = {0x56, 0x57, 0x48, 0x83, 0xEC, 0x78, 0x44, 0x8B, 0x01, 0x49, 0x81, 0xF8, 0xFF, 0xFF, 0x01, 0x00,
                                    0x0F, 0x84, 0xDA, 0x00, 0x00, 0x00, 0x48, 0x8B, 0x15, 0xDB, 0x6B, 0x36, 0x07};
inline const uint8_t kCopy20Sig[] = {0x48, 0x85, 0xC9, 0x74, 0x0E, 0x8B, 0x02, 0x89, 0x01};
inline const uint8_t kFailedSig[] = {0x8B, 0x09, 0xE9, 0x99, 0x92, 0xFD, 0xFF};
inline const uint8_t kCopy4Sig[] = {0x48, 0x85, 0xC9, 0x74, 0x04, 0x8B, 0x02, 0x89, 0x01, 0xC3};
inline const uint8_t kNopSig[] = {0xC3};
constexpr uint32_t kEcsOff = 0x9C, kCountOff = 0x160, kBlocksOff = 0x168, kEntrySize = 0x28, kCatOff = 0x54;
constexpr uint32_t kMax = 512;
constexpr uint8_t kFlags = 0x1D;

struct Slice { const uint32_t* categories; uint32_t count; uint32_t reserved; };
struct Delegate { const void* ctx; uint64_t invoke, copy, destroy; };
#pragma pack(push, 4)
struct BuiltCtx { uint32_t pedHandle, inv; uint8_t flag, pad[3]; uint32_t ref[2]; };
#pragma pack(pop)
static_assert(sizeof(Slice) == 16 && sizeof(Delegate) == 32 && sizeof(BuiltCtx) == 0x14, "layouts");

inline uint64_t g_base;
inline int g_state;      // 0 unchecked, 1 ready, -1 not this build
inline int g_dressOk;    // same for the dressing routines
inline bool g_faulted;   // a fault switches it off for the session

inline bool readable(uint64_t p, size_t n) {
    if (p < 0x10000 || p + n < p) return false;
    MEMORY_BASIC_INFORMATION mi;
    for (uint64_t q = p & ~0xFFFull; q < p + n; q += 0x1000)
        if (!VirtualQuery(reinterpret_cast<void*>(q), &mi, sizeof(mi)) || mi.State != MEM_COMMIT ||
            (mi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) || !(mi.Protect & 0xEE))
            return false;
    return true;
}
inline bool same(uint64_t rva, const uint8_t* sig, size_t n) {
    return readable(g_base + rva, n) && memcmp(reinterpret_cast<const void*>(g_base + rva), sig, n) == 0;
}

inline bool check() {
    if (g_faulted) return false;
    if (g_state) return g_state > 0;
    g_state = -1;
    g_base = reinterpret_cast<uint64_t>(getGameBase());
    uint32_t pe = 0, stamp = 0, size = 0;
    if (!g_base || !readable(g_base, 0x400)) return false;
    memcpy(&pe, reinterpret_cast<const void*>(g_base + 0x3C), 4);
    if (pe < 0x40 || pe > 0x1000 || !readable(g_base + pe, 0x60)) return false;
    memcpy(&stamp, reinterpret_cast<const void*>(g_base + pe + 8), 4);
    memcpy(&size, reinterpret_cast<const void*>(g_base + pe + 0x18 + 0x38), 4);
    if (stamp != kStamp || size != kImageSize) return false;
    if (!same(kResolveRva, kResolveSig, sizeof kResolveSig) || !same(kMetaRva, kMetaSig, sizeof kMetaSig) ||
        !same(kRemoveRva, kRemoveSig, sizeof kRemoveSig))
        return false;
    g_state = 1;
    return true;
}

inline uint64_t guardedResolve(uint64_t a, uint64_t b) {
    alignas(16) uint64_t ref[2] = {a, b};
    __try {
        return reinterpret_cast<uint64_t(__fastcall*)(const void*)>(g_base + kResolveRva)(ref);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        g_faulted = true;
        return 0;
    }
}
inline uint64_t guardedMeta(uint32_t ecs) {
    __try {
        return reinterpret_cast<uint64_t(__fastcall*)(uint32_t)>(g_base + kMetaRva)(ecs);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        g_faulted = true;
        return 0;
    }
}
inline bool guardedRemove(uint64_t ped, const Slice* s) {
    __try {
        reinterpret_cast<void(__fastcall*)(uint64_t, const Slice*, void*, uint8_t)>(g_base + kRemoveRva)(ped, s, nullptr, kFlags);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        g_faulted = true;
        return false;
    }
}
inline int guardedList(uint64_t meta, uint32_t* out) {
    __try {
        if (!readable(meta + kCountOff, 8)) return -1;
        const uint32_t count = *reinterpret_cast<const uint32_t*>(meta + kCountOff);
        if (count > kMax) return -1;
        for (uint32_t i = 0; i < count; ++i) {
            const uint64_t blockAt = meta + kBlocksOff + uint64_t(i / 3) * 8;
            if (!readable(blockAt, 8)) return -1;
            const uint64_t entry = *reinterpret_cast<const uint64_t*>(blockAt) + uint64_t(i % 3) * kEntrySize;
            if (!readable(entry, 8)) return -1;
            const uint64_t def = *reinterpret_cast<const uint64_t*>(entry);
            if (!readable(def + kCatOff, 4)) return -1;
            out[i] = *reinterpret_cast<const uint32_t*>(def + kCatOff);
        }
        return int(count);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return -1;
    }
}
// Dress the ped (0x0384FA70's sequence). refs: count {item, style} pairs put in one look inventory; count 0: the game's
// own record of its look (in game that brings the old clothes back, Kerosene 2026-12-07). 1 started, 0 no, -1 fault.
inline int guardedDress(uint64_t ped, const uint32_t* refs, uint32_t count) {
    __try {
        const uint64_t pool = *reinterpret_cast<const uint64_t*>(g_base + kPedPoolRva);
        if (!pool) return 0;
        const uint64_t base = *reinterpret_cast<const uint64_t*>(pool);
        const uint32_t size = *reinterpret_cast<const uint32_t*>(pool + 8);
        const uint64_t flags = *reinterpret_cast<const uint64_t*>(pool + 0x28);
        if (!base || !size || !flags || ped < base) return 0;
        const uint32_t idx = uint32_t((ped - base) / size) & 0x1FFFF;
        const uint32_t handle = (*reinterpret_cast<const uint32_t*>(flags + uint64_t(idx) * 4) & 0xFFFE0000u) | idx;
        uint32_t inv = 0xFFFFFFFFu;
        uint8_t created = 0;
        reinterpret_cast<uint64_t(__fastcall*)(uint32_t*, uint8_t*, uint8_t)>(g_base + kNewInvRva)(&inv, &created, 2);
        if ((inv & 0xFFFF) == 0xFFFF) return 0;
        if (!reinterpret_cast<uint8_t(__fastcall*)(uint64_t, uint32_t)>(g_base + kAttachRva)(ped, inv)) return 0;
        using FillFn = uint64_t(__fastcall*)(uint32_t, uint64_t, const uint32_t*, uint64_t, uint64_t, uint32_t);
        if (!count) reinterpret_cast<FillFn>(g_base + kFillRva)(inv, ped, nullptr, 0, 0, 0);
        for (uint32_t i = 0; i < count; ++i) reinterpret_cast<FillFn>(g_base + kFillRva)(inv, ped, refs + 2 * i, 0, 0, 0);
        BuiltCtx built{handle, inv, 0, {0, 0, 0}, {0u, 0u}};
        const uint32_t failedCtx = inv;
        const Delegate onBuilt{&built, g_base + kBuiltRva, g_base + kCopy20Rva, g_base + kNopRva};
        const Delegate onFailed{&failedCtx, g_base + kFailedRva, g_base + kCopy4Rva, g_base + kNopRva};
        if (!reinterpret_cast<uint8_t(__fastcall*)(uint32_t, uint8_t, const Delegate*, const Delegate*)>(g_base + kBuildRva)(
                inv, 1, &onBuilt, &onFailed))
            return 0;
        return 1;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        g_faulted = true;
        return -1;
    }
}

template <typename E>
inline bool objects(const E& p, uint64_t* ped, uint64_t* meta) {
    *ped = *meta = 0;
    if (!check()) return false;
    *ped = guardedResolve(p.a, p.b);
    uint32_t ecs = 0;
    if (*ped && readable(*ped + kEcsOff, 4)) memcpy(&ecs, reinterpret_cast<const void*>(*ped + kEcsOff), 4);
    if (ecs) *meta = guardedMeta(ecs);
    return *ped && *meta;
}
}  // namespace detail

inline bool supported() { return detail::check(); }

template <typename E>
inline bool read(const E& p, std::vector<uint32_t>* out) {
    out->clear();
    uint64_t ped, meta;
    if (!detail::objects(p, &ped, &meta)) return false;
    std::vector<uint32_t> buf(detail::kMax);  // heap: the script fibers' stacks are small
    const int n = detail::guardedList(meta, buf.data());
    if (n < 0) return false;
    out->assign(buf.begin(), buf.begin() + n);
    return true;
}

// What comes off: every accessory; the clothing (underwear included) when the body is under it: both body layers
// listed, or body known (a story character, whose body comes from its wardrobe), or forced (may show holes).
inline std::vector<uint32_t> plan(const std::vector<uint32_t>& cats, bool bodyKnown, bool force, bool* bodyless = nullptr) {
    const bool base = (detail::has(cats, detail::kBaseTops) && detail::has(cats, detail::kBaseBottoms)) ||
                      (detail::has(cats, detail::kBodyUppers) && detail::has(cats, detail::kBodyLowers));
    const bool strip = base || bodyKnown || force;
    if (bodyless) *bodyless = !base && !bodyKnown;
    std::vector<uint32_t> out;
    for (uint32_t c : cats)
        if ((detail::accessory(c) || (strip && detail::covering(c))) && !detail::has(out, c)) out.push_back(c);
    return out;
}

template <typename E>
inline bool remove(const E& p, const std::vector<uint32_t>& cats) {
    if (cats.empty()) return true;
    uint64_t ped, meta;
    if (!detail::objects(p, &ped, &meta)) return false;
    const detail::Slice s{cats.data(), uint32_t(cats.size()), 0};
    return detail::guardedRemove(ped, &s);
}

// items: the pieces to dress the ped in (style 0, the item's own); empty: the game's own record of the look.
template <typename E>
inline bool dress(const E& p, const std::vector<uint32_t>& items = {}) {
    if (!detail::check()) return false;
    using namespace detail;
    if (!g_dressOk)
        g_dressOk = same(kNewInvRva, kNewInvSig, sizeof kNewInvSig) && same(kAttachRva, kAttachSig, sizeof kAttachSig) &&
                            same(kFillRva, kFillSig, sizeof kFillSig) && same(kBuildRva, kBuildSig, sizeof kBuildSig) &&
                            same(kBuiltRva, kBuiltSig, sizeof kBuiltSig) && same(kCopy20Rva, kCopy20Sig, sizeof kCopy20Sig) &&
                            same(kFailedRva, kFailedSig, sizeof kFailedSig) && same(kCopy4Rva, kCopy4Sig, sizeof kCopy4Sig) &&
                            same(kNopRva, kNopSig, sizeof kNopSig) && readable(g_base + kPedPoolRva, 8)
                        ? 1 : -1;
    if (g_dressOk < 0) return false;
    uint64_t ped, meta;
    if (!objects(p, &ped, &meta)) return false;
    std::vector<uint32_t> refs;
    for (uint32_t it : items) refs.insert(refs.end(), {it, 0u});
    return guardedDress(ped, refs.data(), uint32_t(items.size())) == 1;
}
// ---- One piece onto any ped (Kerosene 0.10.0, GitHub issue #1: nvianin's path, checked against 1.0.2.1; MIT) ----
//   0x01A67930  BuildItemKey(u8 key[12], u32 item, u32 gender, u32 pack 0 = the item's default pack); key[10] = 0x0F
//               (every LOD). gender: the model's +0x264 field is neither 0 nor 0xF6A70676.
//   0x019E4DD0  IsMetaPedAssetResident(const key*) -> bool
//   0x007A0E80  RequestMetaPedAsset(key* out, const key*, 0, const float pos[4] aligned, Delegate*, Delegate*), both
//               delegates empty; out is the key when the game took the request.
//   then the script command _0x33E80177B03DA5B6 (Ped, key lo, key hi, TRUE) puts the loaded piece on (menu.cpp), and
//   RemoveMetaPedItem 0x019E50C0 (ecs handle, item, 0) takes one off by its item.
// What a ped wears: each component's definition holds its item at +0x50 (category +0x54).
namespace detail {
constexpr uint64_t kKeyRva = 0x01A67930, kResidentRva = 0x019E4DD0, kRequestRva = 0x007A0E80, kRemoveItemRva = 0x019E50C0;
constexpr uint32_t kModelInfoOff = 0x20, kGenderOff = 0x264, kGenderOther = 0xF6A70676u, kItemOff = 0x50;
inline const uint8_t kRemoveItemSig[] = {0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x44, 0x89, 0xC3, 0x89, 0xD6, 0x89, 0xCD, 0xE8};
inline const uint8_t kKeySig[] = {0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x44, 0x89, 0xC0, 0x44, 0x89, 0xC5,
                                  0x89, 0x11, 0x44, 0x89, 0x49, 0x04, 0x66, 0xC7, 0x41, 0x09};
inline const uint8_t kResidentSig[] = {0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCE, 0x48, 0x8D, 0x7C, 0x24, 0x20,
                                       0x48, 0x89, 0xF9, 0x48, 0x89, 0xF2, 0xE8};
inline const uint8_t kRequestSig[] = {0x56, 0x57, 0x48, 0x83, 0xEC, 0x78, 0x4C, 0x89, 0xC8, 0x4C, 0x8B, 0x8C, 0x24, 0xB8, 0x00,
                                      0x00, 0x00, 0x48, 0x89, 0xCF, 0x48, 0x8B, 0x8C, 0x24, 0xB0, 0x00, 0x00, 0x00};
inline constexpr uint32_t kHairColor = 0x83BC550Au;

// The person (never listed, never taken off) and hair (listed, replaced by a catalog hairstyle).
const Named kBody[] = {
    {kBaseTops, "basetops"}, {kBaseBottoms, "basebottoms"}, {0xB094E700u, "altbasetops"}, {0x6EDE472Eu, "altbasebottoms"},
    {0x05DCC7A8u, "proxybasetops"}, {0x121D2B2Bu, "proxybasebottoms"},
    {kBodyUppers, "bodyuppers"}, {kBodyLowers, "bodylowers"}, {0xCFDFF07Du, "altbodyuppers"}, {0x4B894C48u, "altbodylowers"},
    {0x71D870ADu, "proxybodyuppers"}, {0xA684DF51u, "proxybodylowers"},
    {0xAC82AD6Bu, "fullbody"}, {0x20AAFA4Du, "altfullbody"}, {0x5E03C64Bu, "proxyfullbody"},
    {0x378AD10Cu, "heads"}, {0xC43CD230u, "altheads"}, {0x61326BC9u, "proxyheads"},
    {0xEA24B45Eu, "eyes"}, {0x87BBF6B1u, "alteyes"}, {0x53A7715Fu, "proxyeyes"},
    {0x96EDAE5Cu, "teeth"}, {0x5CA211D2u, "altteeth"}, {0xC348277Eu, "proxyteeth"},
    {0xDE72533Bu, "eyelashes"}, {0x9FA9B61Du, "alteyelashes"}, {0xDD786BF7u, "proxyeyelashes"},
    {0xF87BA513u, "eyecaps"}, {0xEE602204u, "alteyecaps"}, {0x123AA1ABu, "proxyeyecaps"},
    {0xB7F3ECA1u, "fingernails"}, {0xC97C0C01u, "altfingernails"}, {0x2F8556CDu, "proxyfingernails"},
    {0x38B84C7Du, "hairstrands"}, {0xCDECC238u, "althairstrands"}, {0x3C31D8BFu, "proxyhairstrands"},
    {0x2B7F9BC8u, "skintone"}, {0x7C50AD43u, "brows"}, {0xBC5D1108u, "browscolor"}, {0x83A664E7u, "lashes"},
    {0xBB5A1E47u, "lashescolor"}, {kHairColor, "haircolor"}, {0x9F7CE58Fu, "makeuplipstick"}, {0x8CBFFD53u, "makeupeyeshadow"},
    {0x424F80A0u, "makeupeyeliner"},
};
const Named kHair[] = {
    {0x864B03AEu, "hair"}, {0x7C3689DCu, "althair"}, {0xDCEE8C18u, "proxyhair"},
    {0x44D2709Fu, "beard"}, {0xB84DB493u, "altbeard"}, {0x85DC8364u, "proxybeard"},
};
inline int g_wearOk;  // 0 unchecked, 1 ready, -1 not here

struct Worn { uint32_t item, cat; };
inline int guardedWorn(uint64_t meta, Worn* out, uint32_t max) {
    __try {
        if (!readable(meta + kCountOff, 8)) return -1;
        const uint32_t count = *reinterpret_cast<const uint32_t*>(meta + kCountOff);
        if (count > kMax || count > max) return -1;
        for (uint32_t i = 0; i < count; ++i) {
            const uint64_t blockAt = meta + kBlocksOff + uint64_t(i / 3) * 8;
            if (!readable(blockAt, 8)) return -1;
            const uint64_t entry = *reinterpret_cast<const uint64_t*>(blockAt) + uint64_t(i % 3) * kEntrySize;
            if (!readable(entry, 8)) return -1;
            const uint64_t def = *reinterpret_cast<const uint64_t*>(entry);
            if (!readable(def + kItemOff, 8)) return -1;
            out[i].item = *reinterpret_cast<const uint32_t*>(def + kItemOff);
            out[i].cat = *reinterpret_cast<const uint32_t*>(def + kCatOff);
        }
        return int(count);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return -1;
    }
}
inline bool guardedRemoveItem(uint32_t ecs, uint32_t item) {
    __try {
        reinterpret_cast<void(__fastcall*)(uint32_t, uint32_t, uint32_t)>(g_base + kRemoveItemRva)(ecs, item, 0);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        g_faulted = true;
        return false;
    }
}
inline int guardedBuild(uint32_t item, uint32_t gender, uint8_t* key) {
    __try {
        reinterpret_cast<uint8_t*(__fastcall*)(uint8_t*, uint32_t, uint32_t, uint32_t)>(g_base + kKeyRva)(key, item, gender, 0);
        return 1;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        g_faulted = true;
        return -1;
    }
}
inline int guardedGender(uint64_t ped, uint32_t* gender) {
    __try {
        if (!readable(ped + kModelInfoOff, 8)) return 0;
        const uint64_t mi = *reinterpret_cast<const uint64_t*>(ped + kModelInfoOff);
        if (!readable(mi + kGenderOff, 4)) return 0;
        const uint32_t h = *reinterpret_cast<const uint32_t*>(mi + kGenderOff);
        *gender = h != 0 && h != kGenderOther ? 1u : 0u;
        return 1;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        g_faulted = true;
        return -1;
    }
}
inline int guardedResident(const uint8_t* key) {
    __try {
        return reinterpret_cast<uint8_t(__fastcall*)(const uint8_t*)>(g_base + kResidentRva)(key) ? 1 : 0;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        g_faulted = true;
        return -1;
    }
}
inline int guardedRequest(const uint8_t* key) {
    alignas(16) uint8_t out[16] = {};
    alignas(16) float pos[4] = {};
    alignas(16) Delegate none[2] = {};
    __try {
        reinterpret_cast<void*(__fastcall*)(uint8_t*, const uint8_t*, uint32_t, const float*, const Delegate*, const Delegate*)>(
            g_base + kRequestRva)(out, key, 0, pos, &none[0], &none[1]);
        return memcmp(out, key, 12) == 0 ? 1 : 0;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        g_faulted = true;
        return -1;
    }
}
}  // namespace detail

struct PieceKey { uint64_t lo = 0; uint32_t hi = 0; };
using Worn = detail::Worn;

inline bool canWear() {
    if (!detail::check()) return false;
    using namespace detail;
    if (!g_wearOk)
        g_wearOk = same(kKeyRva, kKeySig, sizeof kKeySig) && same(kResidentRva, kResidentSig, sizeof kResidentSig) &&
                           same(kRequestRva, kRequestSig, sizeof kRequestSig) && same(kRemoveItemRva, kRemoveItemSig, sizeof kRemoveItemSig)
                       ? 1 : -1;
    return g_wearOk > 0 && !g_faulted;
}
inline bool bodyPart(uint32_t c) { return detail::in(std::begin(detail::kBody), std::end(detail::kBody), c); }
inline bool hair(uint32_t c) { return detail::in(std::begin(detail::kHair), std::end(detail::kHair), c); }
inline bool covers(uint32_t c) { return detail::covering(c); }
inline bool listable(uint32_t c) { return detail::covering(c) || detail::accessory(c) || hair(c); }

// The gender value this ped's item keys are built with, -1 unknown.
template <typename E>
inline int bodyGender(const E& p) {
    if (!canWear()) return -1;
    uint64_t ped, meta;
    if (!detail::objects(p, &ped, &meta)) return -1;
    uint32_t g = 0;
    return detail::guardedGender(ped, &g) == 1 ? int(g) : -1;
}
// 1: the item has a version for that body, 0 no, -1 unknown.
inline int itemFits(uint32_t item, int gender) {
    if (!canWear() || gender < 0 || gender > 1) return -1;
    alignas(16) uint8_t key[16] = {};
    if (detail::guardedBuild(item, uint32_t(gender), key) < 0) return -1;
    uint32_t got = 0;
    memcpy(&got, key, 4);
    return got == item ? 1 : 0;
}
template <typename E>
inline bool pieceKey(const E& p, uint32_t item, PieceKey* out) {
    *out = PieceKey{};
    const int g = bodyGender(p);
    if (g < 0) return false;
    alignas(16) uint8_t key[16] = {};
    if (detail::guardedBuild(item, uint32_t(g), key) < 0) return false;
    uint32_t got = 0;
    memcpy(&got, key, 4);
    if (got != item) return false;
    key[10] = 0x0F;  // every LOD
    memcpy(&out->lo, key, 8);
    memcpy(&out->hi, key + 8, 4);
    return true;
}
inline int pieceLoaded(const PieceKey& k) {
    if (!canWear() || !k.lo) return -1;
    alignas(16) uint8_t key[16] = {};
    memcpy(key, &k.lo, 8);
    memcpy(key + 8, &k.hi, 4);
    return detail::guardedResident(key);
}
inline bool requestPiece(const PieceKey& k) {
    if (!canWear()) return false;
    alignas(16) uint8_t key[16] = {};
    memcpy(key, &k.lo, 8);
    memcpy(key + 8, &k.hi, 4);
    return detail::guardedRequest(key) == 1;
}
template <typename E>
inline bool worn(const E& p, std::vector<Worn>* out) {
    out->clear();
    uint64_t ped, meta;
    if (!detail::objects(p, &ped, &meta)) return false;
    std::vector<Worn> buf(detail::kMax);
    const int n = detail::guardedWorn(meta, buf.data(), detail::kMax);
    if (n < 0) return false;
    out->assign(buf.begin(), buf.begin() + n);
    return true;
}
template <typename E>
inline bool removeItem(const E& p, uint32_t item) {
    if (!canWear()) return false;
    uint64_t ped, meta;
    if (!detail::objects(p, &ped, &meta)) return false;
    uint32_t ecs = 0;
    memcpy(&ecs, reinterpret_cast<const void*>(ped + detail::kEcsOff), 4);
    return detail::guardedRemoveItem(ecs, item);
}
}  // namespace metaped
