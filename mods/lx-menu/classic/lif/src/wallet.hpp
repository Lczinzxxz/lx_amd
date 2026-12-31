// larping menu - cash: Kerosene's wallet.cpp (MIT, github.com/ACDevkit/Kerosene), trimmed to the wallet and
// BuckMe (bank). GTA VI has no money natives; the balance is an int64 on the player's cash inventory item, found
// by walking the inventory with the game's own functions (the walk from KillianG/gta6-mod-sdk and letilav0/VISE,
// both MIT). Build 1.0.2.1 only: nothing runs unless the image has that timestamp and size AND the first bytes of
// every game function used match; every call and read is under SEH, and a fault turns the feature off.
#pragma once

#include <cstddef>

namespace wallet {

enum class Result { Ok, Unsupported, NoPlayer, NotReady, NoCashItem, Invalid, AtLimit, Faulted, NoOwnWallet, Refused, Unconfirmed };
enum class Bucket { Wallet, Bank };

inline const char* text(Result r) {
    switch (r) {
        case Result::Ok: return "ok";
        case Result::Unsupported: return "só funciona na versão 1.0.2.1 do jogo";
        case Result::NoPlayer: return "sem personagem agora";
        case Result::NotReady: return "o inventário ainda não está pronto";
        case Result::NoCashItem: return "carteira zerada no jogo (use o BuckMe)";
        case Result::Invalid: return "esse valor não dá (precisa sobrar pelo menos $1)";
        case Result::AtLimit: return "já está no máximo";
        case Result::Faulted: return "o jogo deu erro; dinheiro desligado até reiniciar";
        case Result::NoOwnWallet: return "esse personagem não tem carteira própria";
        case Result::Refused: return "o jogo não aceitou o pagamento";
        case Result::Unconfirmed: return "o jogo aceitou, mas o saldo não subiu a tempo";
    }
    return "?";
}

constexpr int64_t kWalletCap = 20000;      // the game caps pocket cash at $20,000; above it, shops refuse
constexpr int64_t kBuckMeCap = 999999999;

namespace detail {
constexpr uint32_t kImageSize = 0x0B06D000u;
constexpr uint32_t kMoneyItem = 0x7C407083u;
constexpr uint32_t kBucketHash[2] = {0x96F2DE61u, 0x545AA73Au};  // wallet, bank
constexpr uint64_t kQtyOff = 0x18, kDefOff = 0x38, kDefHashOff = 0x08;
constexpr uint64_t kInfoRva = 0x0AB56E38, kPedHandleOff = 0x9C;
constexpr uint64_t kEntityFromHandleRva = 0x050AB0D0;
constexpr uint64_t kBankRva = 0x00B7C910, kStashRva = 0x00B7C990, kCashRva = 0x00B7C9E0, kTotalRva = 0x00B7CA30;
constexpr uint64_t kReadyRva = 0x00129270, kCurrencyDefRva = 0x03338D40, kForEachRva = 0x02EB7360;
constexpr uint64_t kItemLookupRva = 0x02EB6CA0, kCopy16Rva = 0x008D04C0, kNoopRva = 0x00004380, kHudRva = 0x00B7CA60;

struct Sig {
    uint32_t rva;
    uint8_t b[12];
};
inline const Sig kSigs[] = {
    {uint32_t(kHudRva), {0x48, 0x83, 0xEC, 0x48, 0x48, 0x8D, 0x44, 0x24, 0x40, 0x4C, 0x8D, 0x5C}},
    {uint32_t(kBankRva), {0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x05, 0x1D, 0xA5, 0xFD, 0x09, 0x48}},
    {uint32_t(kStashRva), {0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x05, 0x9D, 0xA4, 0xFD, 0x09, 0x48}},
    {uint32_t(kCashRva), {0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x05, 0x4D, 0xA4, 0xFD, 0x09, 0x48}},
    {uint32_t(kTotalRva), {0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x05, 0xFD, 0xA3, 0xFD, 0x09, 0x48}},
    {uint32_t(kReadyRva), {0x48, 0x89, 0xD0, 0x48, 0x85, 0xD2, 0x74, 0x0A, 0x89, 0xCA, 0x48, 0x89}},
    {uint32_t(kCurrencyDefRva), {0x56, 0x48, 0x8B, 0x05, 0x58, 0xE8, 0x87, 0x07, 0x48, 0x85, 0xC0, 0x74}},
    {uint32_t(kForEachRva), {0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0xF8, 0x00, 0x00, 0x00}},
    {uint32_t(kItemLookupRva), {0x56, 0x57, 0x66, 0x85, 0xD2, 0x74, 0x6D, 0x0F, 0xB7, 0xD2, 0xC1, 0xE2}},
    {uint32_t(kCopy16Rva), {0x48, 0x85, 0xC9, 0x74, 0x08, 0xC5, 0xF8, 0x10, 0x02, 0xC5, 0xF8, 0x11}},
    {uint32_t(kNoopRva), {0xC3, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC}},
    {uint32_t(kEntityFromHandleRva), {0x48, 0x83, 0xEC, 0x28, 0xE8, 0x17, 0x00, 0x00, 0x00, 0x48, 0x85, 0xC0}},
};

using BalanceFn = int64_t(__fastcall*)();
using ReadyFn = uint32_t(__fastcall*)(uint32_t id, uint64_t storage);
using CurrencyDefFn = void*(__fastcall*)(uint32_t hash);
using ForEachFn = void(__fastcall*)(uint64_t owner, void* definition, void* callback);
using ItemLookupFn = uint64_t(__fastcall*)(uint64_t items, uint16_t count, uint32_t type, uint32_t variant);
using HudFn = void(__fastcall*)(int64_t total, int64_t cash, int64_t stash, int64_t bank);
using EntityFn = uint64_t(__fastcall*)(uint32_t handle);

// The game's in-place callback object: payload, then invoke / copy / destroy.
struct alignas(16) Callback {
    void* payload[10];
    void* invoke;
    void* copy;
    void* destroy;
};
static_assert(offsetof(Callback, invoke) == 0x50, "callback layout");

struct Scan {
    ItemLookupFn lookup;
    uint32_t count;
    uint64_t items[8];
};

// ---- Paying a character (Kerosene 0.10.1, MIT): its own inventory, credited by the game's own transaction call, so it
// works from $0 (the game creates the cash item). The method is worldsmith's (worldsmithh and the worldsmith
// contributors); woxa99 (Kerosene pull request #20) found these 1.0.2.1 addresses. Checked on its own: off by itself if
// any of these bytes differ.
constexpr uint64_t kPedEntityRva = 0x0526E340;      // entity* (const 16-byte ped reference*)
constexpr uint64_t kInventoryCashRva = 0x00B7CA10;  // int64 (inventory*): its cash, 0 without a cash item
constexpr uint64_t kPayRva = 0x011FC930;            // void (query*, uint32* transaction, uint32 item, int64 amount, uint32 reason, const uint8* flags)
constexpr uint64_t kNoTransactionRva = 0x0AB3CD80;  // uint32: the game's "no transaction" id
constexpr uint64_t kQueryOff = 0x198;               // inventory -> its transaction query
constexpr uint32_t kPayReason = 0xBC9403C8u;
constexpr int64_t kMaxCash = 2000000000LL;
inline const Sig kPaySigs[] = {
    {uint32_t(kPedEntityRva), {0x56, 0x48, 0x83, 0xEC, 0x20, 0xE8, 0x86, 0x8F, 0x1C, 0xFB, 0x48, 0x85}},
    {uint32_t(kInventoryCashRva), {0x48, 0x85, 0xC9, 0x74, 0x10, 0xBA, 0x83, 0x70, 0x40, 0x7C, 0x41, 0xB8}},
    {uint32_t(kPayRva), {0x4D, 0x85, 0xC9, 0x0F, 0x8F, 0xA7, 0x7E, 0xCC, 0x01, 0x8B, 0x05, 0x41}},
};
using PedEntityFn = uint64_t(__fastcall*)(const Ped* ref);
using InventoryCashFn = int64_t(__fastcall*)(uint64_t inventory);
using PayFn = void(__fastcall*)(uint64_t query, uint32_t* transaction, uint32_t item, int64_t amount, uint32_t reason, const uint8_t* flags);
struct Purse {
    uint64_t inventory = 0, storage = 0, query = 0;
    uint32_t id = 0;
    bool same(const Purse& o) const { return inventory == o.inventory || (query && query == o.query) || (id == o.id && storage == o.storage); }
};

inline uint64_t g_base = 0;
inline int g_state = 0;
inline bool g_faulted = false;

inline bool writable(uint64_t p, size_t n) {
    if (p < 0x10000 || p + n < p) return false;
    MEMORY_BASIC_INFORMATION mi;
    for (uint64_t q = p & ~0xFFFull; q < p + n; q += 0x1000)
        if (!VirtualQuery(reinterpret_cast<void*>(q), &mi, sizeof(mi)) || mi.State != MEM_COMMIT ||
            (mi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) ||
            !(mi.Protect & (PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY)))
            return false;
    return true;
}
inline bool peek(uint64_t p, void* out, size_t n) {
    if (!game::vspawn::readable(p, n)) return false;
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
    if (stamp != game::vspawn::kBuild || size != kImageSize) return false;
    for (const Sig& s : kSigs) {
        uint8_t now[12] = {};
        if (!peek(g_base + s.rva, now, 12) || memcmp(now, s.b, 12) != 0) return false;
    }
    g_state = 1;
    return true;
}

// Guarded calls: no C++ objects with destructors in these (SEH rules).
inline bool guardedBalance(uint64_t rva, int64_t* out) {
    __try {
        *out = reinterpret_cast<BalanceFn>(g_base + rva)();
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}
inline bool guardedHud(int64_t total, int64_t cash, int64_t stash, int64_t bank) {
    __try {
        reinterpret_cast<HudFn>(g_base + kHudRva)(total, cash, stash, bank);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}
inline bool guardedPed(uint64_t* out) {
    *out = 0;
    __try {
        const uint64_t info = *reinterpret_cast<const uint64_t*>(g_base + kInfoRva);
        if (!info) return false;
        const uint32_t handle = *reinterpret_cast<const uint32_t*>(info + kPedHandleOff);
        if (!handle) return false;
        *out = reinterpret_cast<EntityFn>(g_base + kEntityFromHandleRva)(handle);
        return *out != 0;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        *out = 0;
        return false;
    }
}
inline uint32_t __fastcall collectItem(void* payload, uint64_t element, uint32_t variant) {
    Scan* scan = *static_cast<Scan**>(payload);
    const uint64_t list = *reinterpret_cast<const uint64_t*>(element + 0x08);
    const uint16_t count = *reinterpret_cast<const uint16_t*>(element + 0x10);
    const uint64_t item = scan->lookup(list, count, kMoneyItem, variant);
    if (item && scan->count < 8) scan->items[scan->count++] = item;
    return 1;
}
// 0 ok, 1 inventory not ready, 2 currency unknown, 3 fault.
inline int guardedCollect(uint64_t ped, uint32_t bucketHash, Scan* scan) {
    __try {
        const uint32_t id = *reinterpret_cast<const uint32_t*>(ped + 0x0C);
        const uint64_t storage = *reinterpret_cast<const uint64_t*>(ped + 0x10);
        if (!reinterpret_cast<ReadyFn>(g_base + kReadyRva)(id, storage)) return 1;
        void* def = reinterpret_cast<CurrencyDefFn>(g_base + kCurrencyDefRva)(bucketHash);
        if (!def) return 2;
        Callback cb{};
        cb.payload[0] = scan;
        cb.invoke = reinterpret_cast<void*>(&collectItem);
        cb.copy = reinterpret_cast<void*>(g_base + kCopy16Rva);
        cb.destroy = reinterpret_cast<void*>(g_base + kNoopRva);
        reinterpret_cast<ForEachFn>(g_base + kForEachRva)(ped, def, &cb);
        return 0;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return 3;
    }
}
inline bool guardedWrite64(uint64_t address, int64_t value) {
    __try {
        *reinterpret_cast<volatile int64_t*>(address) = value;
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}
inline bool guardedPurse(const Ped& who, Purse* out) {
    *out = Purse{};
    alignas(16) const Ped ref = who;
    __try {
        const uint64_t entity = reinterpret_cast<PedEntityFn>(g_base + kPedEntityRva)(&ref);
        if (!entity) return true;
        const uint32_t handle = *reinterpret_cast<const uint32_t*>(entity + kPedHandleOff);
        if (!handle) return true;
        const uint64_t inv = reinterpret_cast<EntityFn>(g_base + kEntityFromHandleRva)(handle);
        if (!inv) return true;
        out->inventory = inv;
        out->id = *reinterpret_cast<const uint32_t*>(inv + 0x0C);
        out->storage = *reinterpret_cast<const uint64_t*>(inv + 0x10);
        out->query = *reinterpret_cast<const uint64_t*>(inv + kQueryOff);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        *out = Purse{};
        return false;
    }
}
inline bool guardedInventoryCash(uint64_t inventory, int64_t* out) {
    __try {
        *out = reinterpret_cast<InventoryCashFn>(g_base + kInventoryCashRva)(inventory);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}
// 0 taken, 1 inventory not ready, 2 refused, 3 fault.
inline int guardedPay(const Purse& p, int64_t amount) {
    __try {
        if (!reinterpret_cast<ReadyFn>(g_base + kReadyRva)(p.id, p.storage)) return 1;
        const uint32_t none = *reinterpret_cast<const uint32_t*>(g_base + kNoTransactionRva);
        uint32_t transaction = none;
        const uint8_t flags = 0;
        reinterpret_cast<PayFn>(g_base + kPayRva)(p.query, &transaction, kMoneyItem, amount, kPayReason, &flags);
        return transaction != none ? 0 : 2;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return 3;
    }
}
inline int g_payState = 0;
// The purse of the ped you control, when it's a wallet of its own (not your hidden story character's).
inline Result ownPurse(const Ped& who, Purse* out) {
    if (!game::exists(who) || who != game::me()) return Result::NoPlayer;
    if (!guardedPurse(who, out)) return g_faulted = true, Result::Faulted;
    if (!out->inventory || !game::vspawn::readable(out->query, 8)) return Result::NoOwnWallet;
    const Ped story = game::basePed();
    if (story != who && game::exists(story)) {
        Purse theirs;
        if (!guardedPurse(story, &theirs)) return g_faulted = true, Result::Faulted;
        if (theirs.inventory && out->same(theirs)) return Result::NoOwnWallet;
    }
    return Result::Ok;
}
}  // namespace detail

inline bool creditSupported() {
    using namespace detail;
    if (g_faulted || !check()) return false;
    if (!g_payState) {
        g_payState = 1;
        for (const Sig& sg : kPaySigs) {
            uint8_t now[12] = {};
            if (!peek(g_base + sg.rva, now, 12) || memcmp(now, sg.b, 12) != 0) { g_payState = -1; break; }
        }
    }
    return g_payState > 0;
}

// The cash of the character you control ($0 when it has none yet).
inline Result cashOf(const Ped& who, int64_t* cash) {
    using namespace detail;
    if (g_faulted) return Result::Faulted;
    if (!creditSupported()) return Result::Unsupported;
    Purse p;
    const Result r = ownPurse(who, &p);
    if (r != Result::Ok) return r;
    int64_t v = 0;
    if (!guardedInventoryCash(p.inventory, &v)) return g_faulted = true, Result::Faulted;
    if (v < 0 || v > kMaxCash) return Result::Invalid;
    if (cash) *cash = v;
    return Result::Ok;
}

// Pays `amount` to the character you control, the way the game pays you: from $0 too. Waits (job fiber).
inline Result credit(const Ped& who, int64_t amount, int64_t* beforeOut, int64_t* afterOut) {
    using namespace detail;
    if (g_faulted) return Result::Faulted;
    if (!creditSupported()) return Result::Unsupported;
    if (amount < 1) return Result::Invalid;
    Purse p;
    const Result r = ownPurse(who, &p);
    if (r != Result::Ok) return r;
    int64_t before = 0;
    if (!guardedInventoryCash(p.inventory, &before)) return g_faulted = true, Result::Faulted;
    if (before < 0 || before > kMaxCash) return Result::Invalid;
    if (beforeOut) *beforeOut = before;
    if (afterOut) *afterOut = before;
    if (before >= kWalletCap) return Result::AtLimit;
    const int64_t pay = std::min(amount, kWalletCap - before);
    const int paid = guardedPay(p, pay);
    if (paid == 3) return g_faulted = true, Result::Faulted;
    if (paid == 1) return Result::NotReady;
    if (paid == 2) return Result::Refused;
    for (int i = 0; i < 15; ++i) {  // the game books it on its own time: up to 1.5 s
        WAIT(100);
        Purse now;
        int64_t v = 0;
        if (game::me() != who || !guardedPurse(who, &now) || now.inventory != p.inventory) return Result::Unconfirmed;
        if (!guardedInventoryCash(now.inventory, &v)) return g_faulted = true, Result::Faulted;
        if (v > before && v <= kMaxCash) {
            if (afterOut) *afterOut = v;
            int64_t cash = 0, bank = 0, stash = 0, total = 0;
            if (who == game::basePed() && guardedBalance(kCashRva, &cash) && guardedBalance(kBankRva, &bank) &&
                guardedBalance(kStashRva, &stash) && guardedBalance(kTotalRva, &total))
                guardedHud(total, cash, stash, bank);
            return Result::Ok;
        }
    }
    return Result::Unconfirmed;
}

// Add `v` (absolute = false) or make it exactly `v` (absolute = true).
inline Result apply(Bucket bucket, bool absolute, int64_t v, int64_t* afterOut) {
    using namespace detail;
    if (g_faulted) return Result::Faulted;
    if (!check()) return Result::Unsupported;
    if (v < 1) return Result::Invalid;  // never 0: the game may delete an emptied item
    const bool isWallet = bucket == Bucket::Wallet;
    const int64_t limit = isWallet ? kWalletCap : kBuckMeCap;
    if (v > limit && absolute) v = limit;

    uint64_t ped = 0;
    if (!guardedPed(&ped)) return Result::NoPlayer;
    Scan scan{};
    scan.lookup = reinterpret_cast<ItemLookupFn>(g_base + kItemLookupRva);
    const int walked = guardedCollect(ped, kBucketHash[int(bucket)], &scan);
    if (walked == 3) return g_faulted = true, Result::Faulted;
    if (walked != 0) return Result::NotReady;
    if (scan.count == 0) return Result::NoCashItem;

    int64_t q[8] = {};
    for (uint32_t k = 0; k < scan.count; ++k) {
        uint64_t def = 0;
        uint32_t type = 0;
        if (!peek(scan.items[k] + kDefOff, &def, 8) || !def || !peek(def + kDefHashOff, &type, 4) || type != kMoneyItem ||
            !peek(scan.items[k] + kQtyOff, &q[k], 8) || q[k] < 0 || q[k] > 1000000000000LL)
            return Result::Invalid;
    }
    int64_t sum = 0;
    for (uint32_t k = 0; k < scan.count; ++k) sum += q[k];
    int64_t now = q[0];
    if (isWallet && !guardedBalance(kCashRva, &now)) return g_faulted = true, Result::Faulted;
    if (!isWallet && !guardedBalance(kBankRva, &now)) return g_faulted = true, Result::Faulted;

    if (!absolute && now >= limit) return Result::AtLimit;
    int64_t target = absolute ? v : now + v;
    if (target > limit) target = limit;
    int64_t nq[8] = {};
    for (uint32_t k = 0; k < scan.count; ++k) nq[k] = q[k];
    const int64_t delta = target - now;
    if (delta >= 0 || isWallet) {
        nq[0] = q[0] + delta;
        if (nq[0] < 1) return Result::Invalid;
    } else {
        int64_t cut = -delta;
        for (int k = int(scan.count) - 1; k >= 0 && cut > 0; --k) {
            const int64_t take = std::min(nq[k] - 1, cut);
            if (take > 0) nq[k] -= take, cut -= take;
        }
        if (cut > 0) return Result::Invalid;
    }
    for (uint32_t k = 0; k < scan.count; ++k) {
        if (nq[k] == q[k]) continue;
        if (!writable(scan.items[k] + kQtyOff, 8) || !guardedWrite64(scan.items[k] + kQtyOff, nq[k]))
            return g_faulted = true, Result::Faulted;
    }
    int64_t cash = -1, bank = 0, stash = 0, total = 0, after = nq[0];
    if (guardedBalance(kCashRva, &cash) && guardedBalance(kBankRva, &bank) && guardedBalance(kStashRva, &stash) &&
        guardedBalance(kTotalRva, &total)) {
        after = isWallet ? cash : bank;
        if (isWallet) guardedHud(total, cash, stash, bank);  // the HUD's "wallet updated" (wallet only, see Kerosene)
    }
    if (afterOut) *afterOut = after;
    return Result::Ok;
}

inline bool balance(Bucket b, int64_t* out) {
    using namespace detail;
    if (g_faulted || !check()) return false;
    return guardedBalance(b == Bucket::Wallet ? kCashRva : kBankRva, out);
}

}  // namespace wallet
