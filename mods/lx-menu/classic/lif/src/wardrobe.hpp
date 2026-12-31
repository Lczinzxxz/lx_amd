#pragma once
// Jason's and Lucia's clothes, hair and cosmetics through the game's own inventory. Port of LeonidaTools
// src/wardrobe.cpp (MIT; LeonidaTools is a Kerosene fork, CREDITS-AND-LICENSES.md) with its generated catalog.
//
// GTA VI keeps the story characters' clothes as inventory items:
//   root - character (item 0x4F31C2D3, one per story character) - wardrobe (0x350BCC77 in slot 0x3DABBFA7)
//        - every clothing / cosmetic item the character owns, flag byte +0x28 = worn.
// _INVENTORY_EQUIP_ITEM_WITH_GUID flips an owned item's worn flag. If the game won't add a catalogue piece,
// the menu can still apply it to the live look. The worn flags alone don't change the look: finishLook dresses the character in place (Kerosene
// 0.9.2's way, VISE licence: MetaPed removal, then the game's own dressing with every worn piece), and only falls back
// to spawning the character again (game::rebuildStoryCharacter) when that can't run.
#include <algorithm>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

#include "game.hpp"
#include "metaped.hpp"

namespace wardrobe {
using namespace game;
struct CatCategory { const char* name; int group; };  // group 0 clothing, 1 hair & body
struct CatItem { uint32_t id; uint16_t cat; uint16_t name, variant; uint8_t gender; };  // gender 0 any, 1 male, 2 female
#include "data/wardrobe.inc"
constexpr int kCatCount = int(sizeof(kCats) / sizeof(kCats[0]));
constexpr int kItemCount = int(sizeof(kItems) / sizeof(kItems[0]));

// The catalog's categories in Portuguese (same order as kCats).
inline const char* const kCatsPt[] = {
    "Camisetas e regatas", "Camisas", "Moletons", "Moletons com capuz", "Jaquetas e casacos", "Coletes",
    "Sutiãs e tops de biquíni", "Bodies e maiôs", "Vestidos e macacões", "Macacões e collants", "Calças", "Shorts",
    "Saias", "Calcinhas de biquíni e leggings", "Leggings", "Calçados", "Meias", "Chapéus e bonés", "Capacetes",
    "Máscaras", "Óculos", "Fones de ouvido", "Colares e correntes", "Relógios", "Pulseiras", "Anéis", "Luvas",
    "Bolsas e mochilas", "Coletes à prova de bala", "Conjuntos e uniformes", "Outros", "Penteados", "Cor do cabelo",
    "Barba e bigode", "Cor da barba e sobrancelha", "Sobrancelhas", "Maquiagem", "Unhas", "Tatuagens",
    "Piercings e brincos", "Grills (dentes)", "Pelos do peito", "Outros (corpo)"};
static_assert(sizeof(kCatsPt) / sizeof(kCatsPt[0]) == sizeof(kCats) / sizeof(kCats[0]), "wardrobe categories");

constexpr uint64_t kGetInventoryId = 0x5C09919CEC2DCB5Dull;  // (Ped) -> int
constexpr uint64_t kGuidFromItem = 0xE7A37576779202C1ull;    // (inv, parent*, item, slot, out*) -> BOOL
constexpr uint64_t kGetItem = 0x3B546F7668FF1710ull;         // (inv, guid*, out*) -> BOOL
constexpr uint64_t kGetChild = 0xD4C7C4BB3265B7A0ull;        // (inv, guid*, index, out*) -> BOOL
constexpr uint64_t kEquip = 0x7AD89F2F8CBCEE1Dull;           // (inv, guid*, BOOL on, Hash reason) -> int
constexpr uint64_t kGetOutfit = 0x8213FCAC2369AA2Bull, kSetOutfit = 0x12E2F421D207632Dull;  // story outfit override
constexpr uint32_t kCharacterItem = 0x4F31C2D3u, kWardrobeItem = 0x350BCC77u, kWardrobeSlot = 0x3DABBFA7u;
constexpr uint32_t kMale = 0x28B9713Fu, kFemale = 0xF31883A7u;  // the body item every wardrobe holds
constexpr uint32_t kJason = kJasonStory, kLucia = kLuciaStory;

// INVENTORY_GET_INVENTORY_ITEM's record: +0x00 GUID, +0x10 item, +0x14 parent GUID, +0x24 slot, +0x28 worn, +0x38 children.
struct Rec {
    alignas(16) uint8_t b[128] = {};
    const uint64_t* guid() const { return reinterpret_cast<const uint64_t*>(b); }
    uint32_t u32(int o) const { uint32_t v; memcpy(&v, b + o, 4); return v; }
    uint32_t item() const { return u32(0x10); }
    uint32_t slot() const { return u32(0x24); }
    bool worn() const { return b[0x28] != 0; }
    uint32_t kids() const { return u32(0x38); }
    bool hasParent() const { return u32(0x14) | u32(0x18) | u32(0x1C) | u32(0x20); }
};
struct Owned { uint32_t item, slot; bool worn; uint64_t guid[2]; };
struct Contents { int inv = -1; int male = -1; std::vector<Owned> items; };

inline bool get(int inv, const uint64_t* guid, Rec* r) {
    *r = Rec{};
    return vh::invoke<BOOL>(kGetItem, inv, guid, r->b, FALSE) != FALSE;
}
inline bool child(int inv, const uint64_t* guid, int i, Rec* r) {
    *r = Rec{};
    return vh::invoke<BOOL>(kGetChild, inv, guid, i, r->b) != FALSE;
}

inline bool load(const Ped& p, Contents* out, int male) {
    *out = Contents{};
    const int inv = exists(p) ? vh::invoke<int>(kGetInventoryId, p) : -1;
    if (inv == -1) return false;
    alignas(16) uint64_t zero[4] = {}, g[4] = {};
    if (!vh::invoke<BOOL>(kGuidFromItem, inv, zero, kWardrobeItem, kWardrobeSlot, g)) return false;
    Rec r;
    for (int up = 0; up < 8 && get(inv, g, &r) && r.hasParent(); ++up) memcpy(g, r.b + 0x14, 16);
    Rec root;
    if (!get(inv, g, &root)) return false;
    for (uint32_t i = 0; i < root.kids() && i < 64; ++i) {
        Rec c;
        if (!child(inv, g, int(i), &c) || c.item() != kCharacterItem) continue;
        for (uint32_t j = 0; j < c.kids() && j < 256; ++j) {
            Rec w;
            if (!child(inv, c.guid(), int(j), &w) || w.item() != kWardrobeItem) continue;
            Contents k;
            k.inv = inv;
            for (uint32_t n = 0; n < w.kids() && n < 8192; ++n) {
                Rec e;
                if (!child(inv, w.guid(), int(n), &e)) continue;
                if (e.item() == kMale) k.male = 1;
                if (e.item() == kFemale) k.male = 0;
                Owned o{e.item(), e.slot(), e.worn(), {}};
                memcpy(o.guid, e.b, 16);
                k.items.push_back(o);
            }
            if (k.male == male) {
                *out = std::move(k);
                return true;
            }
        }
    }
    return false;
}

inline int equip(int inv, const uint64_t guid[2], bool on) {
    alignas(16) uint64_t g[4] = {guid[0], guid[1], 0, 0};
    return vh::invoke<int>(kEquip, inv, g, on ? TRUE : FALSE, 0u);
}

// ---- state ----
inline int g_who;           // 0 automatic, 1 Jason, 2 Lucia
inline int g_jobTarget = -2;  // -2 outside a wardrobe job, -1 for an unavailable target
inline bool g_ownedOnly = true;
inline Contents g_c;
inline bool g_ok;
inline int g_male = 1;
inline std::wstring g_file;  // roupas.ini (saved outfits), set by the menu

inline const CatItem* catalog(uint32_t id) {
    static std::vector<std::pair<uint32_t, int>> idx;
    if (idx.empty()) {
        idx.reserve(size_t(kItemCount));
        for (int i = 0; i < kItemCount; ++i) idx.emplace_back(kItems[i].id, i);
        std::sort(idx.begin(), idx.end());
    }
    auto it = std::lower_bound(idx.begin(), idx.end(), std::make_pair(id, -1));
    return it != idx.end() && it->first == id ? &kItems[it->second] : nullptr;
}

inline std::string label(const CatItem& c) {
    std::string n = kStr[c.name];
    if (n.empty()) {
        char b[32];
        snprintf(b, sizeof b, "Peça %08X", c.id);
        n = b;
    }
    if (c.variant && kStr[c.variant][0]) n += " (" + std::string(kStr[c.variant]) + ")";
    for (const char* tag : {"~case_lower~", "~case_upper~", "~case_end~"}) {
        for (size_t pos; (pos = n.find(tag)) != std::string::npos;) n.erase(pos, strlen(tag));
    }
    return n;
}

inline int activeStoryMale() {
    const uint32_t hash = storyCharOf(basePed());
    if (hash == kJason) return 1;
    if (hash == kLucia) return 0;
    return -1;
}

// Keep a wardrobe operation on the same character while waiting for the game between frames.
struct JobTarget {
    explicit JobTarget(int male) : previous(g_jobTarget) { g_jobTarget = male; }
    ~JobTarget() { g_jobTarget = previous; }
    int previous;
};

// 1 Jason, 0 Lucia, -1 when no story character can be identified.
inline int whoMale() {
    if (g_jobTarget != -2) return g_jobTarget;
    if (g_who == 1) return 1;
    if (g_who == 2) return 0;
    return activeStoryMale();
}
inline const char* whoName() { return whoMale() == 1 ? "Jason" : "Lucia"; }
inline uint32_t charHash() {
    const int male = whoMale();
    if (male < 0) return 0;
    return male ? kJason : kLucia;
}
// The ped you play is Jason or Lucia (not a borrowed model).
inline bool playingStory() {
    return me() == basePed() && activeStoryMale() >= 0;
}

inline Ped storyPedNow() {
    const uint32_t hash = charHash();
    if (!hash) return Ped{};
    const Ped ped = loadedStoryPed(hash);
    if (ped.valid()) return ped;
    const Ped base = basePed();
    return storyCharOf(base) == hash ? base : Ped{};
}

inline bool reload() {
    g_male = whoMale();
    g_ok = load(storyPedNow(), &g_c, g_male);
    return g_ok;
}

inline const Owned* owned(uint32_t id) {
    for (const Owned& o : g_c.items)
        if (o.item == id) return &o;
    return nullptr;
}

inline bool fits(const CatItem& c) { return c.gender == 0 || (c.gender == 1) == (g_male == 1); }

// ---- saved outfits (roupas.ini: jason_original, jason_1..3, lucia_...) ----
inline std::string iniGet(const std::string& k) {
    wchar_t buf[8192] = {};
    GetPrivateProfileStringW(L"roupas", std::wstring(k.begin(), k.end()).c_str(), L"", buf, 8192, g_file.c_str());
    std::string s;
    for (wchar_t* c = buf; *c; ++c) s += char(*c);
    return s;
}
inline bool iniSet(const std::string& k, const std::string& v) {
    return WritePrivateProfileStringW(L"roupas", std::wstring(k.begin(), k.end()).c_str(),
                                      std::wstring(v.begin(), v.end()).c_str(), g_file.c_str()) != FALSE;
}
inline std::string who() { return whoMale() == 1 ? "jason" : "lucia"; }
inline std::string wornList() {
    std::string s;
    char b[16];
    for (const Owned& o : g_c.items)
        if (o.worn) {
            snprintf(b, sizeof b, "%s%08X", s.empty() ? "" : ",", o.item);
            s += b;
        }
    return s;
}
inline void rememberOriginal() {
    if (g_ok && iniGet(who() + "_original").empty()) iniSet(who() + "_original", wornList());
}

// A mission outfit (the prison jumpsuit) hides wardrobe changes: drop it, keeping it for "Roupa da história".
inline void clearStoryOutfit() {
    const uint32_t cur = uint32_t(vh::invoke<int>(kGetOutfit, charHash()));
    if (!cur) return;
    if (iniGet(who() + "_story").empty()) {
        char b[16];
        snprintf(b, sizeof b, "%08X", cur);
        iniSet(who() + "_story", b);
    }
    vh::invoke<void>(kSetOutfit, charHash(), 0u);
}

inline bool isBody(uint32_t item) { return item == kMale || item == kFemale; }

// The clothing categories (MetaPed) in a look.
inline int clothingIn(const std::vector<uint32_t>& cats) {
    int n = 0;
    for (uint32_t c : cats) n += metaped::covers(c);
    return n;
}

// Three in-place failures in a row: the session goes straight to the respawn.
inline int g_liveFails;

// Worker fiber: make the character look like the wardrobe. 1 in place, 2 spawned again, 0 failed.
// In place: the clothes and accessories come off (MetaPed), then the game dresses the character in every worn piece,
// all in one look, so the result is the wardrobe whether the game adds to the look or replaces it.
inline int finishLook() {
    if (!reload()) return 0;
    clearStoryOutfit();
    const Ped p = storyPedNow();
    if (exists(p) && g_liveFails < 3 && metaped::supported()) {
        std::vector<uint32_t> pieces, before, now;
        bool clothes = false;
        for (const Owned& o : g_c.items)
            if (o.worn && !isBody(o.item)) {
                pieces.push_back(o.item);
                const CatItem* c = catalog(o.item);
                clothes |= c && kCats[c->cat].group == 0;
            }
        if (metaped::read(p, &before) && metaped::remove(p, metaped::plan(before, true, false))) {
            for (int i = 0; i < 10; ++i) {  // the removal is queued: wait for the clothes to go
                WAIT(100);
                if (!metaped::read(p, &now) || !clothingIn(now)) break;
            }
            if (pieces.empty() || metaped::dress(p, pieces)) {
                // Wait for the new look to land and hold still (at most ~3 s).
                std::vector<uint32_t> last;
                int still = 0;
                bool on = false;
                for (int i = 0; i < 15 && still < 2; ++i) {
                    WAIT(200);
                    if (!exists(p) || !metaped::read(p, &now)) break;
                    on = !clothes || clothingIn(now) > 0;
                    still = on && now == last ? still + 1 : 0;
                    last = now;
                }
                if (still >= 2) {
                    g_liveFails = 0;
                    reload();
                    return 1;
                }
            }
        }
        ++g_liveFails;
    }
    const bool built = rebuildStoryCharacter(charHash());
    reload();
    return built ? 2 : 0;
}

// Where a piece sits on the body (Kerosene wardrobe.cpp placesOf). A new piece replaces every worn piece that shares a
// place with it (a dress the top and the pants, a hoodie the T-shirt); a bra replaces the top, a top doesn't replace
// the bra; layers (jacket, vest, socks) keep their own place.
enum : uint32_t { kTop = 1, kLegs = 2, kOuter = 4, kVest = 8, kBra = 16, kFeet = 32, kSocks = 64, kHead = 128 };
struct Places { uint32_t places, replaces; };
inline Places placesOf(uint32_t item) {
    const CatItem* c = catalog(item);
    if (!c) return {0, 0};
    static const struct { const char* cat; uint32_t places, replaces; } kPlaces[] = {
        {"T-Shirts & Tops", kTop, kTop}, {"Shirts", kTop, kTop}, {"Sweatshirts", kTop, kTop}, {"Hoodies", kTop, kTop},
        {"Jackets & Coats", kOuter, kOuter}, {"Vests & Gilets", kVest, kVest}, {"Bras & Bikini Tops", kBra, kBra | kTop},
        {"Bodysuits & Swimsuits", kTop | kLegs | kBra, kTop | kLegs | kBra}, {"Dresses & Jumpsuits", kTop | kLegs, kTop | kLegs},
        {"Coveralls & Unitards", kTop | kLegs, kTop | kLegs},
        {"Outfits & Uniforms", kTop | kLegs | kOuter | kVest, kTop | kLegs | kOuter | kVest},
        {"Pants", kLegs, kLegs}, {"Shorts", kLegs, kLegs}, {"Skirts", kLegs, kLegs}, {"Bikini Bottoms & Leggings", kLegs, kLegs},
        {"Leggings", kLegs, kLegs}, {"Shoes", kFeet, kFeet}, {"Socks", kSocks, kSocks}, {"Hats & Caps", kHead, kHead},
        {"Helmets", kHead, kHead},
    };
    for (const auto& k : kPlaces)
        if (strcmp(k.cat, kCats[c->cat].name) == 0) return {k.places, k.replaces};
    return {0, 0};
}

inline bool ensureOwned(uint32_t id) {
    if (owned(id)) return true;
    const Ped ped = storyPedNow();
    const bool queued = nativeExists(vspawn::kGiveInventoryItem)
        ? vspawn::giveInventoryItem(ped, id, vspawn::kFitStore)
        : vspawn::giveItemRaw(ped, id, 1ull | (0xFFFFFFFFull << 32), 0xE4DF46D5ull << 32, 1);
    if (!queued)
        return reload() && owned(id);
    for (int i = 0; i < 20; ++i) {
        if (reload() && owned(id)) return true;
        WAIT(50);
    }
    return false;
}

inline bool waitWorn(uint32_t id, bool on) {
    for (int i = 0; i < 30; ++i) {
        if (reload()) {
            const Owned* n = owned(id);
            if (on == (n && n->worn)) return true;
        }
        WAIT(50);
    }
    return false;
}

// Worker fiber. Put on or take off an owned wardrobe item and return a status message.
inline std::string setPiece(uint32_t id, const std::string& name, bool on,
                            bool (*dressPiece)(const Ped&, uint32_t, const std::string&) = nullptr) {
    if (!reload()) return "Guarda-roupa indisponível (só Jason e Lucia têm)";
    rememberOriginal();
    if (on) {
        if (!owned(id)) return name + " não está no guarda-roupa do personagem";
        const CatItem* c = catalog(id);
        const uint32_t replaces = placesOf(id).replaces;
        const std::vector<Owned> before = g_c.items;
        const int inv = g_c.inv;
        std::vector<Owned> removed;
        for (const Owned& o : before) {  // what it replaces comes off: its category, and what shares its place
            const CatItem* oc = catalog(o.item);
            if (!o.worn || o.item == id || isBody(o.item) || !oc || !c) continue;
            if (oc->cat != c->cat && !(replaces & placesOf(o.item).places)) continue;
            equip(inv, o.guid, false);
            removed.push_back(o);
            WAIT(0);
        }
        reload();
        const Owned* o = owned(id);
        if (o && !o->worn) equip(inv, o->guid, true);
        if (!waitWorn(id, true)) {
            for (const Owned& item : removed) equip(inv, item.guid, true);
            reload();
            return "O jogo não vestiu " + name;
        }
    } else {
        const Owned* o = owned(id);
        if (!o || !o->worn) return std::string(whoName()) + " não está usando " + name;
        equip(g_c.inv, o->guid, false);
        if (!waitWorn(id, false)) return name + " não pôde ser retirado";
    }
    const bool appliedInPlace = on && dressPiece && dressPiece(storyPedNow(), id, name);
    const bool built = appliedInPlace || finishLook() != 0;
    const Owned* n = owned(id);
    const bool now = n && n->worn;
    if (!built) return "Guarda-roupa mudou, mas o personagem não foi recriado";
    if (on) return now ? std::string(whoName()) + ": " + name : "O jogo não vestiu " + name;
    return now ? name + " não pode sair (o espaço volta preenchido)" : std::string(whoName()) + " tirou " + name;
}

// Worker fiber: every worn catalog piece off (the body item stays), then the character is recreated without them.
inline std::string takeAll() {
    if (!reload()) return "Guarda-roupa indisponível (só Jason e Lucia têm)";
    rememberOriginal();
    int n = 0;
    const std::vector<Owned> before = g_c.items;
    for (const Owned& o : before) {
        if (!o.worn || isBody(o.item) || !catalog(o.item)) continue;
        equip(g_c.inv, o.guid, false);
        ++n;
        WAIT(0);
    }
    const bool built = finishLook() != 0;
    int still = 0;
    for (const Owned& o : g_c.items) still += o.worn && catalog(o.item);
    char b[160];
    snprintf(b, sizeof b, built ? "%s: %d peças tiradas, %d continuam" : "%s: %d tiradas no guarda-roupa, mas não foi recriado",
             whoName(), n, still);
    return b;
}

// Worker fiber: wear exactly this list of item ids (hex, comma separated).
inline std::string applyList(const std::string& list, bool* applied = nullptr) {
    if (applied) *applied = false;
    if (!reload()) return "Guarda-roupa indisponível";
    std::vector<uint32_t> want;
    for (size_t i = 0; i < list.size();) {
        size_t j = list.find(',', i);
        if (j == std::string::npos) j = list.size();
        if (uint32_t id = uint32_t(strtoul(list.substr(i, j - i).c_str(), nullptr, 16))) want.push_back(id);
        i = j + 1;
    }
    if (want.empty() || std::any_of(want.begin(), want.end(), [](uint32_t id) { return owned(id) == nullptr; }))
        return "O conjunto tem peças indisponíveis neste guarda-roupa";
    const std::vector<Owned> before = g_c.items;
    for (const Owned& o : before) {
        if (!o.worn || std::find(want.begin(), want.end(), o.item) != want.end() || !catalog(o.item)) continue;
        equip(g_c.inv, o.guid, false);
        WAIT(0);
    }
    for (uint32_t id : want) {
        const Owned* o = owned(id);
        if (!o || o->worn) continue;
        equip(g_c.inv, o->guid, true);
        WAIT(0);
    }
    if (!finishLook()) return "Salvo no guarda-roupa, mas o personagem não foi recriado";
    const bool allWorn = std::all_of(want.begin(), want.end(), [](uint32_t id) {
        const Owned* item = owned(id);
        return isBody(id) || (item && item->worn);
    });
    if (applied) *applied = allWorn;
    return allWorn ? std::string(whoName()) + " trocou de roupa" : "O jogo só vestiu parte do conjunto";
}

inline std::string restoreStoryOutfit() {
    if (!reload()) return "Guarda-roupa indisponível";
    const std::string saved = iniGet(who() + "_story");
    if (saved.empty()) return "Nenhuma roupa da história foi trocada ainda";
    vh::invoke<void>(kSetOutfit, charHash(), uint32_t(strtoul(saved.c_str(), nullptr, 16)));
    return rebuildStoryCharacter(charHash()) ? std::string(whoName()) + " voltou à roupa da história" : "O personagem não foi recriado";
}
}  // namespace wardrobe
