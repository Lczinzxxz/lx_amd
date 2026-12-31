#include <vise/cash.hpp>

#include <vise/fault_guard.hpp>

#include <algorithm>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <limits>

#ifdef _WIN32
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <windows.h>
#endif

namespace vise::core {
namespace {

constexpr uintptr_t local_inventory_rva = 0x02EDE700u;
constexpr uintptr_t item_definition_rva = 0x03338D40u;
constexpr uintptr_t for_each_rva = 0x02EB7360u;
constexpr uintptr_t find_first_rva = 0x02EB7310u;
// (inventory, item name, pathset) -> the summed quantity of the matching items
constexpr uintptr_t quantity_sum_rva = 0x00B1EF00u;
// The natives' pointer checks read the script memory's base from the
// displacement of `sub rcx, [rip + d]` here.
constexpr uintptr_t script_memory_check_rva = 0x03E89870u;
constexpr std::size_t script_memory_size = 0x1000000u;

// Optional verified 1.0.2.1 helpers for ABI-complete rage::function thunks,
// multi-stack collection, InventoryManager fallback, $0 wallet credit, and
// native HUD wallet-updated broadcast.
constexpr uintptr_t callback_copy_rva = 0x008D04C0u;
constexpr uintptr_t callback_destroy_rva = 0x00004380u;
constexpr uintptr_t item_lookup_rva = 0x02EB6CA0u;
constexpr uintptr_t inventory_ready_rva = 0x00129270u;
constexpr uintptr_t inventory_manager_rva = 0x0A922BD8u;
constexpr uintptr_t inventory_by_id_rva = 0x00B44D50u;
constexpr uintptr_t pay_credit_rva = 0x011FC930u;
constexpr uintptr_t no_transaction_id_rva = 0x0AB3CD80u;
constexpr uintptr_t bank_total_rva = 0x00B7C910u;
constexpr uintptr_t bank_sum_rva = 0x00B7C940u;
constexpr uintptr_t stash_total_rva = 0x00B7C990u;
constexpr uintptr_t cash_total_rva = 0x00B7C9E0u;
constexpr uintptr_t all_total_rva = 0x00B7CA30u;
constexpr uintptr_t hud_wallet_updated_rva = 0x00B7CA60u;

// Verified 1.0.2.1 BuckMe bank transaction pipeline (MIT attribution: ACDevkit/Kerosene src/wallet.cpp).
constexpr uintptr_t bank_new_transaction_rva = 0x02EC2410u;
constexpr uintptr_t bank_find_slots_rva = 0x008F8C70u;
constexpr uintptr_t bank_make_change_rva = 0x02EBA520u;
constexpr uintptr_t bank_add_change_rva = 0x015A4F20u;
constexpr uintptr_t bank_free_change_rva = 0x00BFE920u;
constexpr uintptr_t bank_commit_rva = 0x00DAABA0u;
constexpr uintptr_t bank_free_rva = 0x04D9C130u;
constexpr uintptr_t bank_no_item_id_rva = 0x0ABB6900u;
// BuckMe withdrawals, built like the game's own remove-items transaction (+0x2EC1E50):
// the stacks that hold the item and how much each gives, then one removal per stack.
constexpr uintptr_t bank_find_held_rva = 0x02EC22C0u;
constexpr uintptr_t bank_add_removal_rva = 0x05B66D00u;
// The reason the game's own removals give (+0x30C33BC, +0x5A1C080).
constexpr uint32_t remove_reason = 0x3B8F078Au;

constexpr std::size_t inventory_id_offset = 0x0Cu;
constexpr std::size_t inventory_storage_offset = 0x10u;
constexpr std::size_t inventory_query_offset = 0x198u;
constexpr std::size_t bank_tx_changes_offset = 0x16Cu;
constexpr uint32_t pay_credit_reason = 0xBC9403C8u;
constexpr std::size_t max_cash_stacks = 8u;

constexpr uint32_t currency_cash = 0x7C407083u;
constexpr uint32_t pathset_wallet = 0x96F2DE61u;
constexpr uint32_t pathset_bank = 0x545AA73Au;
constexpr uint32_t pathset_bank_secondary = 0x3CC9BCDCu;
constexpr uint32_t money_class_type = 0x8DEBFB98u;
constexpr std::size_t class_type_offset = 0x18u;

struct CodeCheck {
    uintptr_t rva;
    std::size_t size;
    unsigned char bytes[12];
};

constexpr CodeCheck code_checks[] = {
    {local_inventory_rva, 8, {0x48, 0x8B, 0x05, 0x31, 0x87, 0xC7, 0x07, 0x48}},
    {item_definition_rva, 8, {0x56, 0x48, 0x8B, 0x05, 0x58, 0xE8, 0x87, 0x07}},
    {for_each_rva, 8, {0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xEC}},
    {find_first_rva, 8, {0x56, 0x48, 0x83, 0xEC, 0x20, 0x8B, 0x41, 0x08}},
    {quantity_sum_rva, 7, {0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0xA0}},
    {script_memory_check_rva, 3, {0x48, 0x2B, 0x0D}},
};

constexpr CodeCheck check_callback_copy = {
    callback_copy_rva, 8, {0x48, 0x85, 0xC9, 0x74, 0x08, 0xC5, 0xF8, 0x10}};
constexpr CodeCheck check_callback_destroy = {
    callback_destroy_rva, 4, {0xC3, 0xCC, 0xCC, 0xCC}};
constexpr CodeCheck check_item_lookup = {
    item_lookup_rva, 8, {0x56, 0x57, 0x66, 0x85, 0xD2, 0x74, 0x6D, 0x0F}};
constexpr CodeCheck check_inventory_ready = {
    inventory_ready_rva, 8, {0x48, 0x89, 0xD0, 0x48, 0x85, 0xD2, 0x74, 0x0A}};
constexpr CodeCheck check_inventory_by_id = {
    inventory_by_id_rva, 8, {0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48}};
constexpr CodeCheck check_pay_credit = {
    pay_credit_rva, 8, {0x4D, 0x85, 0xC9, 0x0F, 0x8F, 0xA7, 0x7E, 0xCC}};
constexpr CodeCheck check_bank_total = {
    bank_total_rva, 8, {0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x05, 0x1D}};
// Both CURRENCY_CASH pathsets, both calls to quantity_sum, and the 64-bit add.
constexpr char bank_sum_code[] =
    "\xBA\x83\x70\x40\x7C\x41\xB8\x3A\xA7\x5A\x54\x48\x89\xCE\xE8\xA2\x25\xFA\xFF"
    "\x48\x89\xF1\xBA\x83\x70\x40\x7C\x41\xB8\xDC\xBC\xC9\x3C\x48\x89\xC7"
    "\xE8\x8C\x25\xFA\xFF\x48\x01\xF8";
constexpr CodeCheck check_stash_total = {
    stash_total_rva, 8, {0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x05, 0x9D}};
constexpr CodeCheck check_cash_total = {
    cash_total_rva, 8, {0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x05, 0x4D}};
constexpr CodeCheck check_all_total = {
    all_total_rva, 8, {0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x05, 0xFD}};
constexpr CodeCheck check_hud_wallet_updated = {
    hud_wallet_updated_rva, 8, {0x48, 0x83, 0xEC, 0x48, 0x48, 0x8D, 0x44, 0x24}};
constexpr CodeCheck bank_tx_code_checks[] = {
    {inventory_ready_rva, 12, {0x48, 0x89, 0xD0, 0x48, 0x85, 0xD2, 0x74, 0x0A, 0x89, 0xCA, 0x48, 0x89}},
    {item_definition_rva, 12, {0x56, 0x48, 0x8B, 0x05, 0x58, 0xE8, 0x87, 0x07, 0x48, 0x85, 0xC0, 0x74}},
    {bank_new_transaction_rva, 12, {0x48, 0x83, 0xEC, 0x28, 0x89, 0xD0, 0x48, 0x8D, 0x54, 0x24, 0x27, 0x44}},
    {bank_find_slots_rva, 12, {0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81}},
    {bank_make_change_rva, 12, {0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x48}},
    {bank_add_change_rva, 12, {0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0x18, 0x02, 0x00, 0x00}},
    {bank_free_change_rva, 12, {0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48}},
    {bank_commit_rva, 12, {0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xD6, 0x49, 0x8B}},
    {bank_free_rva, 12, {0xE9, 0x1B, 0x00, 0x00, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC}},
};
constexpr CodeCheck bank_debit_code_checks[] = {
    {bank_find_held_rva, 12, {0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x81, 0xEC}},
    {bank_add_removal_rva, 12, {0xE9, 0x8B, 0xBC, 0x21, 0xFC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC}},
};

bool check_code_at(uintptr_t base, const CodeCheck& check) noexcept
{
    return std::memcmp(reinterpret_cast<const void*>(base + check.rva), check.bytes,
                       check.size) == 0;
}

struct InventoryItem {
    uint8_t pad[0x18];
    int64_t quantity;
};
static_assert(offsetof(InventoryItem, quantity) == 0x18);

// Full 0x70-byte rage::function closure layout expected by for_each:
// +0x00..0x4F payload (aligned on 16-byte boundary), +0x50 invoke,
// +0x58 copy, +0x60 destroy.
struct alignas(16) FindContext {
    InventoryItem** out_item;
    uint32_t key_filter;
    uint32_t name_hash;
    uint8_t pad[0x40];
    void* callback;
    void* copy;
    void* destroy;
    uint64_t pad_tail;
};
static_assert(offsetof(FindContext, name_hash) == 0x0C);
static_assert(offsetof(FindContext, callback) == 0x50);
static_assert(offsetof(FindContext, copy) == 0x58);
static_assert(offsetof(FindContext, destroy) == 0x60);
static_assert(sizeof(FindContext) == 0x70);

struct StackCollector {
    void* (VISE_CASH_GAME_CALL *item_lookup)(const void*, uint16_t, uint32_t, uint32_t) = nullptr;
    InventoryItem* items[max_cash_stacks]{};
    uint32_t count = 0u;
};

struct alignas(16) CollectContext {
    StackCollector* collector;
    uint8_t pad[0x48];
    void* callback;
    void* copy;
    void* destroy;
    uint64_t pad_tail;
};
static_assert(offsetof(CollectContext, callback) == 0x50);
static_assert(offsetof(CollectContext, copy) == 0x58);
static_assert(offsetof(CollectContext, destroy) == 0x60);
static_assert(sizeof(CollectContext) == 0x70);

uint32_t VISE_CASH_GAME_CALL collect_cash_callback(void* payload, const void* element, uint32_t variant) noexcept
{
    if (!payload || !element)
        return 1u;
    StackCollector* collector = nullptr;
    std::memcpy(&collector, payload, sizeof(collector));
    if (!collector || !collector->item_lookup)
        return 1u;
    const void* list = nullptr;
    uint16_t count = 0u;
    std::memcpy(&list, static_cast<const uint8_t*>(element) + 0x08u, sizeof(list));
    std::memcpy(&count, static_cast<const uint8_t*>(element) + 0x10u, sizeof(count));
    void* const found = collector->item_lookup(list, count, currency_cash, variant);
    if (found && collector->count < max_cash_stacks) {
        auto* const item = static_cast<InventoryItem*>(found);
        bool seen = false;
        for (uint32_t i = 0u; i < collector->count; ++i) {
            if (collector->items[i] == item) {
                seen = true;
                break;
            }
        }
        if (!seen)
            collector->items[collector->count++] = item;
    }
    return 1u;
}

struct ResolveCall {
    uintptr_t base = 0u;
    bool matches = false;
    int32_t script_memory_disp = 0;
    bool has_callback_thunks = false;
    bool has_item_lookup = false;
    bool has_inventory_ready = false;
    bool has_inventory_by_id = false;
    bool has_pay_credit = false;
    bool has_bank_total = false;
    bool has_hud_notify = false;
    bool has_bank_tx = false;
    bool has_bank_debit = false;
};

void resolve_thunk(void* user)
{
    auto& call = *static_cast<ResolveCall*>(user);
    for (const auto& check : code_checks) {
        if (!check_code_at(call.base, check))
            return;
    }
    std::memcpy(&call.script_memory_disp,
                reinterpret_cast<const void*>(call.base + script_memory_check_rva + 3u),
                sizeof(call.script_memory_disp));
    call.has_callback_thunks =
        check_code_at(call.base, check_callback_copy) &&
        check_code_at(call.base, check_callback_destroy);
    call.has_item_lookup = check_code_at(call.base, check_item_lookup);
    call.has_inventory_ready = check_code_at(call.base, check_inventory_ready);
    call.has_inventory_by_id = check_code_at(call.base, check_inventory_by_id);
    call.has_pay_credit = check_code_at(call.base, check_pay_credit);
    call.has_bank_total =
        check_code_at(call.base, check_bank_total) &&
        std::memcmp(reinterpret_cast<const void*>(call.base + bank_sum_rva + 0xBu),
                    bank_sum_code, sizeof(bank_sum_code) - 1u) == 0;
    call.has_hud_notify =
        call.has_bank_total &&
        check_code_at(call.base, check_stash_total) &&
        check_code_at(call.base, check_cash_total) &&
        check_code_at(call.base, check_all_total) &&
        check_code_at(call.base, check_hud_wallet_updated);
    bool bank_tx_ok = true;
    for (const auto& check : bank_tx_code_checks) {
        if (!check_code_at(call.base, check)) {
            bank_tx_ok = false;
            break;
        }
    }
    if (bank_tx_ok) {
        uint32_t probe_tx = 0u;
        uint8_t probe_id[16]{};
        std::memcpy(&probe_tx, reinterpret_cast<const void*>(call.base + no_transaction_id_rva),
                    sizeof(probe_tx));
        std::memcpy(probe_id, reinterpret_cast<const void*>(call.base + bank_no_item_id_rva),
                    sizeof(probe_id));
        call.has_bank_tx = true;
        call.has_bank_debit = true;
        for (const auto& check : bank_debit_code_checks) {
            if (!check_code_at(call.base, check)) {
                call.has_bank_debit = false;
                break;
            }
        }
    }
    call.matches = true;
}

struct FindCall {
    const CashGame* game = nullptr;
    uint32_t pathset = 0u;
    void* inventory = nullptr;
    InventoryItem* items[max_cash_stacks]{};
    uint32_t item_count = 0u;
    bool no_inventory = false;
    bool not_ready = false;
    bool no_definition = false;
};

void walk_inventory_for_cash(const CashGame& game,
                             void* inventory,
                             const void* definition,
                             FindCall& call)
{
    if (game.item_lookup) {
        StackCollector collector{};
        collector.item_lookup = game.item_lookup;
        CollectContext ctx{};
        ctx.collector = &collector;
        ctx.callback = reinterpret_cast<void*>(&collect_cash_callback);
        ctx.copy = game.callback_copy;
        ctx.destroy = game.callback_destroy;
        game.for_each(inventory, definition, &ctx);
        for (uint32_t i = 0u; i < collector.count; ++i)
            call.items[i] = collector.items[i];
        call.item_count = collector.count;
        return;
    }

    InventoryItem* first = nullptr;
    FindContext context{};
    context.out_item = &first;
    context.name_hash = currency_cash;
    context.callback = game.find_first;
    context.copy = game.callback_copy;
    context.destroy = game.callback_destroy;
    game.for_each(inventory, definition, &context);
    if (first) {
        call.items[0] = first;
        call.item_count = 1u;
    }
}

void find_thunk(void* user)
{
    auto& call = *static_cast<FindCall*>(user);
    void* const inventory = call.game->local_inventory();
    if (!inventory) {
        call.no_inventory = true;
        return;
    }
    call.inventory = inventory;
    if (call.game->inventory_ready) {
        uint32_t inv_id = 0u;
        uint64_t storage = 0u;
        std::memcpy(&inv_id, static_cast<const uint8_t*>(inventory) + inventory_id_offset,
                    sizeof(inv_id));
        std::memcpy(&storage, static_cast<const uint8_t*>(inventory) + inventory_storage_offset,
                    sizeof(storage));
        if (!call.game->inventory_ready(inv_id, storage)) {
            call.not_ready = true;
            return;
        }
    }
    const void* const definition = call.game->item_definition(call.pathset);
    if (!definition) {
        call.no_definition = true;
        return;
    }
    walk_inventory_for_cash(*call.game, inventory, definition, call);

    // Fallback: if the direct ped component pointer found 0 stacks, resolve
    // through InventoryManager::GetInventory(inv->vtable[1]()) just like the
    // game's INVENTORY_GET_ITEM_QUANTITY_IN_PATHSET native does.
    if (call.item_count == 0u && call.game->inventory_manager && call.game->inventory_by_id) {
        void* const mgr = *call.game->inventory_manager;
        if (mgr) {
            void* const* vtable = nullptr;
            std::memcpy(&vtable, inventory, sizeof(vtable));
            if (vtable && vtable[1]) {
                using GetInvIdFn = uint32_t (VISE_CASH_GAME_CALL *)(void*);
                const uint32_t inv_id = reinterpret_cast<GetInvIdFn>(vtable[1])(inventory);
                void* const mgr_inv = call.game->inventory_by_id(mgr, inv_id);
                if (mgr_inv && mgr_inv != inventory) {
                    call.inventory = mgr_inv;
                    walk_inventory_for_cash(*call.game, mgr_inv, definition, call);
                }
            }
        }
    }
}

struct AddCall {
    InventoryItem* const* items = nullptr;
    uint32_t item_count = 0u;
    uint32_t pathset = 0u;
    int64_t delta = 0;
    int64_t balance = -1;
};

void add_thunk(void* user)
{
    auto& call = *static_cast<AddCall*>(user);
    if (!call.items || call.item_count == 0u)
        return;

    int64_t quantities[max_cash_stacks]{};
    int64_t total = 0;
    for (uint32_t i = 0u; i < call.item_count; ++i) {
        const int64_t q = std::clamp<int64_t>(call.items[i]->quantity, 0, cash_max_balance);
        quantities[i] = q;
        total = (total > cash_max_balance - q) ? cash_max_balance : (total + q);
    }

    int64_t target = total;
    if (call.delta > 0)
        target = total > cash_max_balance - call.delta ? cash_max_balance : total + call.delta;
    else if (call.delta < 0)
        target = call.delta < -total ? 0 : total + call.delta;

    const int64_t applied = target - total;
    if (applied > 0) {
        // Bank uses tiered stacks (Tier 1 capped at $15k, etc.); add into the
        // highest unlocked stack so BuckMe deposits/transfers never stall.
        const uint32_t dst =
            (call.pathset == pathset_bank) ? (call.item_count - 1u) : 0u;
        const int64_t q = quantities[dst];
        const int64_t updated = (q > cash_max_balance - applied) ? cash_max_balance : (q + applied);
        call.items[dst]->quantity = updated;
        quantities[dst] = updated;
    } else if (applied < 0) {
        int64_t remaining = -applied;
        for (int i = static_cast<int>(call.item_count) - 1; i >= 0 && remaining > 0; --i) {
            const int64_t take = std::min<int64_t>(quantities[i], remaining);
            quantities[i] -= take;
            call.items[i]->quantity = quantities[i];
            remaining -= take;
        }
    }

    int64_t after = 0;
    for (uint32_t i = 0u; i < call.item_count; ++i) {
        const int64_t q = std::clamp<int64_t>(call.items[i]->quantity, 0, cash_max_balance);
        after = (after > cash_max_balance - q) ? cash_max_balance : (after + q);
    }
    call.balance = after;
}

struct PayCreditCall {
    const CashGame* game = nullptr;
    void* inventory = nullptr;
    int64_t amount = 0;
    bool accepted = false;
};

void pay_credit_thunk(void* user)
{
    auto& call = *static_cast<PayCreditCall*>(user);
    if (!call.game->pay_credit || !call.game->no_transaction_id || !call.inventory ||
        call.amount <= 0)
        return;
    uint64_t query = 0u;
    std::memcpy(&query, static_cast<const uint8_t*>(call.inventory) + inventory_query_offset,
                sizeof(query));
    if (query < 0x10000u)
        return;
    const uint32_t none = *call.game->no_transaction_id;
    uint32_t tx_id = none;
    const uint8_t flags = 0u;
    call.game->pay_credit(query, &tx_id, currency_cash, call.amount, pay_credit_reason, &flags);
    call.accepted = (tx_id != none);
}

struct NativeHudCall {
    const CashGame* game = nullptr;
    bool ok = false;
};

void native_hud_thunk(void* user)
{
    auto& call = *static_cast<NativeHudCall*>(user);
    if (!call.game->hud_wallet_updated || !call.game->get_cash_total ||
        !call.game->get_bank_total || !call.game->get_stash_total || !call.game->get_all_total)
        return;
    const int64_t cash = call.game->get_cash_total();
    const int64_t bank = call.game->get_bank_total();
    const int64_t stash = call.game->get_stash_total();
    const int64_t total = call.game->get_all_total();
    call.game->hud_wallet_updated(total, cash, stash, bank);
    call.ok = true;
}

struct TotalsCall {
    const CashGame* game = nullptr;
    int64_t wallet = 0;
    int64_t bank = 0;
    bool ok = false;
    bool read_wallet = true;
};

void totals_thunk(void* user)
{
    auto& call = *static_cast<TotalsCall*>(user);
    void* const inventory = call.game->local_inventory();
    if (!inventory)
        return;
    if (call.read_wallet)
        call.wallet = call.game->quantity_sum(inventory, currency_cash, pathset_wallet);
    const int64_t primary = call.game->quantity_sum(inventory, currency_cash, pathset_bank);
    const int64_t secondary = call.game->quantity_sum(inventory, currency_cash, pathset_bank_secondary);
    if (primary < 0 || secondary < 0 || primary > std::numeric_limits<int64_t>::max() - secondary)
        return;
    call.bank = primary + secondary;
    call.ok = true;
}

bool money_totals(const CashGame& game, int64_t& wallet, int64_t& bank) noexcept
{
    TotalsCall call{&game};
    if (invoke_guarded(totals_thunk, &call).faulted || !call.ok)
        return false;
    wallet = call.wallet;
    bank = call.bank;
    return true;
}

#ifdef _WIN32
bool readable(const void* address, std::size_t size, uintptr_t* region_end) noexcept
{
    MEMORY_BASIC_INFORMATION info{};
    if (VirtualQuery(address, &info, sizeof(info)) == 0)
        return false;
    const uintptr_t end = reinterpret_cast<uintptr_t>(info.BaseAddress) + info.RegionSize;
    if (region_end)
        *region_end = end;
    constexpr DWORD readable_pages =
        PAGE_READONLY | PAGE_READWRITE | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE;
    return info.State == MEM_COMMIT && (info.Protect & readable_pages) != 0 &&
           (info.Protect & PAGE_GUARD) == 0 && reinterpret_cast<uintptr_t>(address) + size <= end;
}
#else
// Off Windows (the test host) the script memory is one readable range.
bool readable(const void*, std::size_t, uintptr_t* region_end) noexcept
{
    if (region_end)
        *region_end = UINTPTR_MAX;
    return true;
}
#endif

// The wallet cell sits right after the object's class pointer.
bool money_object(const int32_t* wallet_cell) noexcept
{
    const uint8_t* klass = nullptr;
    std::memcpy(&klass, reinterpret_cast<const uint8_t*>(wallet_cell) - sizeof(klass), sizeof(klass));
    if (reinterpret_cast<uintptr_t>(klass) < 0x10000u ||
        !readable(klass + class_type_offset, sizeof(uint32_t), nullptr))
        return false;
    uint32_t type = 0u;
    std::memcpy(&type, klass + class_type_offset, sizeof(type));
    return type == money_class_type;
}

struct SearchCall {
    const CashGame* game = nullptr;
    int32_t wallet = 0;
    int32_t bank = 0;
    uint64_t field = 0u;
    bool match_wallet_only = false;
};

// Walks the script memory for the money object holding these totals.
void search_thunk(void* user)
{
    auto& call = *static_cast<SearchCall*>(user);
    const uintptr_t start = *call.game->script_memory;
    if (start == 0u)
        return;
    const uintptr_t stop = start + call.game->script_memory_size;
    uintptr_t at = start;
    while (at < stop) {
        uintptr_t region_end = 0u;
        const bool ok = readable(reinterpret_cast<const void*>(at), sizeof(int32_t), &region_end);
        if (region_end <= at)
            return;
        const uintptr_t end = std::min(region_end, stop);
        if (ok) {
            const auto* cells = reinterpret_cast<const int32_t*>(at);
            const std::size_t count = (end - at) / sizeof(int32_t);
            // The wallet is 8-byte aligned, after the 8-byte class pointer.
            for (std::size_t i = 2u; i + 1u < count; i += 2u) {
                if (cells[i] != call.wallet ||
                    (call.match_wallet_only ? (cells[i + 1u] < 0 || cells[i + 1u] > cash_max_balance)
                                            : cells[i + 1u] != call.bank) ||
                    !money_object(cells + i))
                    continue;
                if (call.field != 0u) {
                    call.field = 0u; // ambiguous HUD object
                    return;
                }
                call.field = reinterpret_cast<uintptr_t>(cells + i + 1u);
                if (!call.match_wallet_only)
                    return;
                call.bank = cells[i + 1u];
            }
        }
        at = end;
    }
}

struct DisplayCall {
    const CashGame* game = nullptr;
    uint64_t field = 0u;
    int32_t wallet_before = 0;
    int32_t bank_before = 0;
    int32_t wallet_after = 0;
    int32_t bank_after = 0;
    bool matched = false;
};

bool matches_display(const DisplayCall& call) noexcept
{
    const uintptr_t start = *call.game->script_memory;
    constexpr auto header_size = sizeof(uintptr_t) + sizeof(int32_t);
    const auto size = call.game->script_memory_size;
    if (start == 0u || call.field < start || size < header_size + sizeof(int32_t) ||
        call.field - start < header_size || call.field - start > size - sizeof(int32_t))
        return false;
    const auto* const bank = reinterpret_cast<const int32_t*>(call.field);
    const auto* const wallet = bank - 1;
    return *wallet == call.wallet_before && *bank == call.bank_before && money_object(wallet);
}

void check_display_thunk(void* user)
{
    auto& call = *static_cast<DisplayCall*>(user);
    call.matched = matches_display(call);
}

void write_display_thunk(void* user)
{
    auto& call = *static_cast<DisplayCall*>(user);
    if (!matches_display(call))
        return;
    const int32_t totals[] = {call.wallet_after, call.bank_after};
    std::memcpy(reinterpret_cast<void*>(call.field - sizeof(int32_t)), totals, sizeof(totals));
    call.matched = true;
}

// The display's bank field while it holds both totals; 0 when none does.
uint64_t find_money_field(CashNative& native, int64_t wallet, int64_t bank) noexcept
{
    if (!native.game.script_memory || wallet < 0 || bank < 0 || wallet > cash_max_balance ||
        bank > cash_max_balance)
        return 0u;
    const uint64_t last = native.money_field.load(std::memory_order_acquire);
    if (last != 0u) {
        DisplayCall display{&native.game, last, static_cast<int32_t>(wallet),
                            static_cast<int32_t>(bank)};
        if (!invoke_guarded(check_display_thunk, &display).faulted && display.matched)
            return last;
        native.money_field.store(0u, std::memory_order_release);
    }
    SearchCall search{&native.game, static_cast<int32_t>(wallet), static_cast<int32_t>(bank)};
    if (invoke_guarded(search_thunk, &search).faulted)
        return 0u;
    native.money_field.store(search.field, std::memory_order_release);
    return search.field;
}

void log_line(const CashNative& native, bool warn, const char* format, long long a, long long b) noexcept
{
    if (!native.log)
        return;
    char line[160] = {};
    std::snprintf(line, sizeof(line), format, a, b);
    native.log(warn, line);
}

// After a booking: the new totals into the money display, when it held the old ones.
void refresh_money_display(CashNative& native, int64_t wallet_before, int64_t bank_before) noexcept
{
    int64_t wallet = 0;
    int64_t bank = 0;
    if (!money_totals(native.game, wallet, bank) || (wallet == wallet_before && bank == bank_before))
        return;
    const uint64_t field = find_money_field(native, wallet_before, bank_before);
    if (field == 0u) {
        log_line(native, false, "VISE::_ADD_CASH: money display not refreshed (none held %lld / %lld)",
                 wallet_before, bank_before);
        return;
    }
    DisplayCall display{&native.game,
                        field,
                        static_cast<int32_t>(wallet_before),
                        static_cast<int32_t>(bank_before),
                        static_cast<int32_t>(std::clamp<int64_t>(wallet, 0, cash_max_balance)),
                        static_cast<int32_t>(std::clamp<int64_t>(bank, 0, cash_max_balance))};
    const bool written = !invoke_guarded(write_display_thunk, &display).faulted && display.matched;
    if (!written)
        native.money_field.store(0u, std::memory_order_release);
    bool ok = written && native.notify_field;
    if (ok && wallet != wallet_before)
        ok = native.notify_field(field - 4u);
    if (ok && bank != bank_before)
        ok = native.notify_field(field);
    if (!ok)
        log_line(native, true, "VISE::_ADD_CASH: money display refresh failed (%lld / %lld)", wallet, bank);
}

void sync_bank_display(CashNative& native, int64_t wallet, int64_t bank) noexcept
{
    NativeHudCall hud{&native.game};
    (void)invoke_guarded(native_hud_thunk, &hud);
    if (!native.game.script_memory || wallet < 0 || wallet > cash_max_balance ||
        bank < 0 || bank > cash_max_balance)
        return;

    // HUD values can lag an inventory change. Find the unique money object
    // whose wallet already agrees with the inventory and recheck before writing.
    SearchCall search{&native.game, static_cast<int32_t>(wallet), 0, 0u, true};
    if (invoke_guarded(search_thunk, &search).faulted || search.field == 0u ||
        search.bank == bank)
        return;
    DisplayCall display{&native.game, search.field, search.wallet, search.bank,
                        search.wallet, static_cast<int32_t>(bank)};
    if (!invoke_guarded(write_display_thunk, &display).faulted && display.matched &&
        native.notify_field)
        (void)native.notify_field(search.field);
}

} // namespace

const char* resolve_cash(uintptr_t image_base, CashGame& out) noexcept
{
    if (image_base == 0u)
        return "no image base";
    ResolveCall call{image_base};
    if (invoke_guarded(resolve_thunk, &call).faulted)
        return "the inventory code could not be read";
    if (!call.matches)
        return "the inventory code's bytes differ from 1.0.2.1";
    out = {};
    out.local_inventory = reinterpret_cast<void* (VISE_CASH_GAME_CALL *)()>(image_base + local_inventory_rva);
    out.item_definition = reinterpret_cast<const void* (VISE_CASH_GAME_CALL *)(uint32_t)>(image_base + item_definition_rva);
    out.for_each = reinterpret_cast<void (VISE_CASH_GAME_CALL *)(void*, const void*, void*)>(image_base + for_each_rva);
    out.find_first = reinterpret_cast<void*>(image_base + find_first_rva);
    out.quantity_sum =
        reinterpret_cast<int64_t (VISE_CASH_GAME_CALL *)(void*, uint32_t, uint32_t)>(image_base + quantity_sum_rva);
    out.script_memory = reinterpret_cast<const uintptr_t*>(
        image_base + script_memory_check_rva + 7u + static_cast<int64_t>(call.script_memory_disp));
    out.script_memory_size = script_memory_size;
    if (call.has_callback_thunks) {
        out.callback_copy = reinterpret_cast<void*>(image_base + callback_copy_rva);
        out.callback_destroy = reinterpret_cast<void*>(image_base + callback_destroy_rva);
    }
    if (call.has_item_lookup) {
        out.item_lookup = reinterpret_cast<void* (VISE_CASH_GAME_CALL *)(const void*, uint16_t, uint32_t, uint32_t)>(
            image_base + item_lookup_rva);
    }
    if (call.has_inventory_ready) {
        out.inventory_ready =
            reinterpret_cast<uint32_t (VISE_CASH_GAME_CALL *)(uint32_t, uint64_t)>(image_base + inventory_ready_rva);
    }
    if (call.has_inventory_by_id) {
        out.inventory_manager =
            reinterpret_cast<void* const*>(image_base + inventory_manager_rva);
        out.inventory_by_id =
            reinterpret_cast<void* (VISE_CASH_GAME_CALL *)(void*, uint32_t)>(image_base + inventory_by_id_rva);
    }
    if (call.has_pay_credit) {
        out.pay_credit = reinterpret_cast<void (VISE_CASH_GAME_CALL *)(uint64_t, uint32_t*, uint32_t, int64_t, uint32_t,
                                                   const uint8_t*)>(image_base + pay_credit_rva);
        out.no_transaction_id = reinterpret_cast<const uint32_t*>(image_base + no_transaction_id_rva);
    }
    if (call.has_bank_total)
        out.get_bank_total = reinterpret_cast<int64_t (VISE_CASH_GAME_CALL *)()>(image_base + bank_total_rva);
    if (call.has_hud_notify) {
        out.get_stash_total = reinterpret_cast<int64_t (VISE_CASH_GAME_CALL *)()>(image_base + stash_total_rva);
        out.get_cash_total = reinterpret_cast<int64_t (VISE_CASH_GAME_CALL *)()>(image_base + cash_total_rva);
        out.get_all_total = reinterpret_cast<int64_t (VISE_CASH_GAME_CALL *)()>(image_base + all_total_rva);
        out.hud_wallet_updated =
            reinterpret_cast<void (VISE_CASH_GAME_CALL *)(int64_t, int64_t, int64_t, int64_t)>(
                image_base + hud_wallet_updated_rva);
    }
    if (call.has_bank_tx) {
        out.no_transaction_id = reinterpret_cast<const uint32_t*>(image_base + no_transaction_id_rva);
        out.bank_no_item_id = reinterpret_cast<const uint8_t*>(image_base + bank_no_item_id_rva);
        out.bank_new_transaction = reinterpret_cast<decltype(out.bank_new_transaction)>(
            image_base + bank_new_transaction_rva);
        out.bank_find_slots =
            reinterpret_cast<decltype(out.bank_find_slots)>(image_base + bank_find_slots_rva);
        out.bank_make_change =
            reinterpret_cast<decltype(out.bank_make_change)>(image_base + bank_make_change_rva);
        out.bank_add_change =
            reinterpret_cast<decltype(out.bank_add_change)>(image_base + bank_add_change_rva);
        out.bank_free_change =
            reinterpret_cast<decltype(out.bank_free_change)>(image_base + bank_free_change_rva);
        out.bank_commit = reinterpret_cast<decltype(out.bank_commit)>(image_base + bank_commit_rva);
        out.bank_free = reinterpret_cast<decltype(out.bank_free)>(image_base + bank_free_rva);
    }
    if (call.has_bank_debit) {
        out.bank_find_held =
            reinterpret_cast<uint8_t (VISE_CASH_GAME_CALL *)(uint64_t, uint32_t, int64_t, BankSlotList*, const void*,
                                         void*)>(image_base + bank_find_held_rva);
        out.bank_add_removal = reinterpret_cast<uint8_t (VISE_CASH_GAME_CALL *)(uint64_t, BankRemoval*, uint8_t)>(
            image_base + bank_add_removal_rva);
    }
    return nullptr;
}

vise_status_t cash_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<CashNative*>(user);
    if (!native || !native->game.local_inventory || !native->game.item_definition ||
        !native->game.for_each || !native->game.quantity_sum)
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count != cash_native_args || ctx.arg_u64(0) > UINT32_MAX)
        return VISE_ERR_INVALID_ARG;
    const auto pathset = static_cast<uint32_t>(ctx.arg_u64(0));
    const int64_t delta = ctx.arg_i64(1);
    int64_t wallet_before = 0;
    int64_t bank_before = 0;
    const bool shown = delta != 0 && (pathset == pathset_wallet || pathset == pathset_bank) &&
                       money_totals(native->game, wallet_before, bank_before);
    FindCall find{&native->game, pathset};
    int64_t balance = -1;
    const FaultReport find_fault = invoke_guarded(find_thunk, &find);
    if (!find_fault.faulted && find.item_count > 0u) {
        AddCall add{find.items, find.item_count, pathset, delta};
        if (!invoke_guarded(add_thunk, &add).faulted) {
            balance = add.balance;
            if (shown)
                refresh_money_display(*native, wallet_before, bank_before);
            if (delta != 0 && pathset == pathset_wallet && native->game.hud_wallet_updated) {
                NativeHudCall hud{&native->game};
                (void)invoke_guarded(native_hud_thunk, &hud);
            }
        } else if (delta != 0) {
            log_line(*native, true, "VISE::_ADD_CASH: item write faulted (pathset 0x%llX, delta %lld)",
                     static_cast<long long>(pathset), static_cast<long long>(delta));
        }
    } else if (!find_fault.faulted && find.inventory && !find.no_definition && !find.not_ready &&
               delta <= 0) {
        // The walk ran and found no CURRENCY_CASH stack: the game drops the
        // item when a bucket reaches $0, so the balance is $0, not unknown.
        // A read (or a take, which clamps at $0) has nothing to write.
        balance = 0;
    } else if (!find_fault.faulted && find.inventory && !find.no_definition && !find.not_ready &&
               delta > 0 && pathset == pathset_wallet && native->game.pay_credit &&
               native->game.no_transaction_id) {
        // An empty ($0) wallet has no CURRENCY_CASH item yet; submit the game's
        // own credit transaction so Add Cash works even from $0.
        const int64_t credit_amount = std::clamp<int64_t>(delta, 1, cash_max_balance);
        PayCreditCall pay{&native->game, find.inventory, credit_amount};
        if (!invoke_guarded(pay_credit_thunk, &pay).faulted && pay.accepted) {
            balance = credit_amount;
            if (shown)
                refresh_money_display(*native, wallet_before, bank_before);
            if (native->game.hud_wallet_updated) {
                NativeHudCall hud{&native->game};
                (void)invoke_guarded(native_hud_thunk, &hud);
            }
        } else {
            log_line(*native, true, "VISE::_ADD_CASH: empty wallet credit failed (pathset 0x%llX, delta %lld)",
                     static_cast<long long>(pathset), static_cast<long long>(delta));
        }
    } else if (delta != 0) {
        const char* why = find_fault.faulted ? "inventory walk faulted"
                        : find.no_inventory  ? "local player inventory null"
                        : find.not_ready     ? "inventory not ready"
                        : find.no_definition ? "pathset definition not found"
                                             : "no cash item in bucket";
        if (native->log) {
            char line[160] = {};
            std::snprintf(line, sizeof(line), "VISE::_ADD_CASH: %s (pathset 0x%08X, delta %lld)",
                          why, pathset, static_cast<long long>(delta));
            native->log(true, line);
        }
    }
    ctx.set_return_i64(balance);
    return VISE_OK;
}

vise_status_t bank_balance_native(void* user, NativeCallContext& ctx) noexcept
{
    if (ctx.arg_count != 1u)
        return VISE_ERR_INVALID_ARG;
    auto* const native = static_cast<CashNative*>(user);
    if (!native || !native->game.local_inventory || !native->game.quantity_sum)
        return VISE_ERR_UNAVAILABLE;

    TotalsCall totals{&native->game};
    totals.read_wallet = ctx.arg_u64(0) != 0u;
    int64_t balance = -1;
    if (!invoke_guarded(totals_thunk, &totals).faulted && totals.ok) {
        balance = totals.bank;
        if (totals.read_wallet)
            sync_bank_display(*native, totals.wallet, balance);
    }
    ctx.set_return_i64(balance);
    return VISE_OK;
}

namespace {

struct BankTxCall {
    const CashGame* game = nullptr;
    int64_t amount = 0;
    bool commit = false;
    int64_t result = -1;
};

void bank_tx_thunk(void* user)
{
    auto& call = *static_cast<BankTxCall*>(user);
    const auto& game = *call.game;

    void* const inv = game.local_inventory();
    if (!inv)
        return;

    uint32_t inv_id = 0u;
    uint64_t storage = 0u;
    uint64_t query = 0u;
    std::memcpy(&inv_id, static_cast<const uint8_t*>(inv) + inventory_id_offset, sizeof(inv_id));
    std::memcpy(&storage, static_cast<const uint8_t*>(inv) + inventory_storage_offset,
                sizeof(storage));
    std::memcpy(&query, static_cast<const uint8_t*>(inv) + inventory_query_offset, sizeof(query));
    if (query < 0x10000u)
        return;
    if (game.inventory_ready(inv_id, storage) == 0u)
        return;

    const void* const bank_def = game.item_definition(pathset_bank);
    if (!bank_def)
        return;

    if (!call.commit) {
        BankSlotList slots{};
        slots.capacity = 4u;
        slots.count = 0u;
        slots.data = slots.own;
        const bool found =
            game.bank_find_slots(query, currency_cash, call.amount, &slots, bank_def, nullptr) !=
            0u;
        int64_t room = 0;
        for (uint32_t k = 0u; found && slots.data != nullptr && k < slots.count && k < 64u; ++k) {
            const uint8_t* const slot = slots.data + static_cast<std::size_t>(k) * bank_slot_entry_size;
            uint32_t slot_id = 0u;
            int64_t part = 0;
            uint64_t key0 = 0u;
            uint64_t key1 = 0u;
            std::memcpy(&key0, slot + 0x00u, sizeof(key0));
            std::memcpy(&key1, slot + 0x08u, sizeof(key1));
            std::memcpy(&part, slot + 0x20u, sizeof(part));
            std::memcpy(&slot_id, slot + 0x30u, sizeof(slot_id));
            if (slot_id == 0u || key0 == 0u || key1 == 0u || part <= 0)
                continue;
            room = (room > cash_max_balance - part) ? cash_max_balance : (room + part);
        }
        if (slots.data != nullptr && slots.data != slots.own)
            game.bank_free(slots.data);
        if (found && slots.count > 0u)
            call.result = room;
        return;
    }

    const uint32_t none_tx = *game.no_transaction_id;
    uint32_t tx_id = none_tx;
    uint64_t tx = game.bank_new_transaction(query, pay_credit_reason, 0u, 0u);
    if (tx < 0x10000u)
        return;

    BankSlotList slots{};
    slots.capacity = 4u;
    slots.count = 0u;
    slots.data = slots.own;
    const bool found =
        game.bank_find_slots(query, currency_cash, call.amount, &slots, bank_def, nullptr) != 0u;

    int64_t fits = 0;
    for (uint32_t k = 0u; found && slots.data != nullptr && k < slots.count && k < 64u; ++k) {
        const uint8_t* const slot = slots.data + static_cast<std::size_t>(k) * bank_slot_entry_size;
        uint32_t slot_id = 0u;
        int64_t part = 0;
        uint64_t key0 = 0u;
        uint64_t key1 = 0u;
        std::memcpy(&key0, slot + 0x00u, sizeof(key0));
        std::memcpy(&key1, slot + 0x08u, sizeof(key1));
        std::memcpy(&part, slot + 0x20u, sizeof(part));
        std::memcpy(&slot_id, slot + 0x30u, sizeof(slot_id));
        if (slot_id == 0u || key0 == 0u || key1 == 0u || part <= 0)
            continue;
        alignas(16) uint8_t change[0x200]{};
        alignas(16) uint8_t inst_id[16]{};
        std::memcpy(inst_id, game.bank_no_item_id, sizeof(inst_id));
        game.bank_make_change(change, currency_cash, part, slot, slot_id, 0u, pay_credit_reason,
                              inst_id, 0u, 1u);
        game.bank_add_change(tx, change, 0u);
        game.bank_free_change(change);
        fits = (fits > cash_max_balance - part) ? cash_max_balance : (fits + part);
    }

    uint32_t change_count = 0u;
    std::memcpy(&change_count,
                reinterpret_cast<const uint8_t*>(static_cast<uintptr_t>(tx)) + bank_tx_changes_offset,
                sizeof(change_count));
    if (change_count != 0u) {
        game.bank_commit(query, &tx_id, &tx);
    } else {
        using DeleteTxFn = void (VISE_CASH_GAME_CALL *)(uint64_t, uint32_t);
        const DeleteTxFn* vtable = nullptr;
        std::memcpy(&vtable, reinterpret_cast<const void*>(static_cast<uintptr_t>(tx)),
                    sizeof(vtable));
        if (vtable && vtable[3])
            vtable[3](tx, 1u);
    }

    if (slots.data != nullptr && slots.data != slots.own)
        game.bank_free(slots.data);

    if (tx_id != none_tx) {
        call.result = fits;
    } else if (found && slots.count > 0u && fits == 0) {
        call.result = 0;
    }
}

struct BankDebitCall {
    const CashGame* game = nullptr;
    int64_t amount = 0;
    int64_t result = -1;
    bool pending = false;       // a debit before this one may not be booked yet
    int64_t booked_at = 0;      // BuckMe's total once it is
    bool busy = false;          // it is not: this one was refused
    bool have_total = false;
    int64_t total_before = 0;   // BuckMe's total before this debit
};

int64_t now_ms(const CashNative& native)
{
    if (native.clock_ms)
        return native.clock_ms();
    return std::chrono::duration_cast<std::chrono::milliseconds>(
               std::chrono::steady_clock::now().time_since_epoch())
        .count();
}

// Drops a transaction that is not going to be committed, the way the game drops one whose
// commit it refused: its abort (vtable slot 9), then its deleting destructor (slot 3).
void discard_transaction(uint64_t tx)
{
    using AbortTxFn = void (VISE_CASH_GAME_CALL *)(uint64_t);
    using DeleteTxFn = void (VISE_CASH_GAME_CALL *)(uint64_t, uint32_t);
    const void* const* vtable = nullptr;
    std::memcpy(&vtable, reinterpret_cast<const void*>(static_cast<uintptr_t>(tx)), sizeof(vtable));
    if (!vtable)
        return;
    if (vtable[9])
        reinterpret_cast<AbortTxFn>(const_cast<void*>(vtable[9]))(tx);
    if (vtable[3])
        reinterpret_cast<DeleteTxFn>(const_cast<void*>(vtable[3]))(tx, 1u);
}

// All or nothing: the stacks are asked for the whole amount first, and nothing is booked
// unless together they give all of it, and every removal was taken.
void bank_debit_thunk(void* user)
{
    auto& call = *static_cast<BankDebitCall*>(user);
    const auto& game = *call.game;

    if (game.get_bank_total) {
        call.total_before = game.get_bank_total();
        call.have_total = true;
    }
    // Without the total, a pending debit holds until its time runs out.
    if (call.pending && (!call.have_total || call.total_before > call.booked_at)) {
        call.busy = true;
        return;
    }

    void* const inv = game.local_inventory();
    if (!inv)
        return;
    uint32_t inv_id = 0u;
    uint64_t storage = 0u;
    uint64_t query = 0u;
    std::memcpy(&inv_id, static_cast<const uint8_t*>(inv) + inventory_id_offset, sizeof(inv_id));
    std::memcpy(&storage, static_cast<const uint8_t*>(inv) + inventory_storage_offset,
                sizeof(storage));
    std::memcpy(&query, static_cast<const uint8_t*>(inv) + inventory_query_offset, sizeof(query));
    if (query < 0x10000u || game.inventory_ready(inv_id, storage) == 0u)
        return;
    // Reason: given BuckMe's definition the search sees only BuckMe's stacks, never cash in
    // hand or other accounts (the game's own removal passes none and takes from any).
    const void* const bank_def = game.item_definition(pathset_bank);
    if (!bank_def)
        return;

    BankSlotList slots{};
    slots.data = slots.own;
    const bool found =
        game.bank_find_held(query, currency_cash, call.amount, &slots, bank_def, nullptr) != 0u;
    int64_t held = 0;
    for (uint32_t k = 0u; found && slots.data != nullptr && k < slots.count && k < 64u; ++k) {
        int64_t part = 0;
        std::memcpy(&part, slots.data + static_cast<std::size_t>(k) * bank_slot_entry_size + 0x20u,
                    sizeof(part));
        if (part > 0)
            held = (held > cash_max_balance - part) ? cash_max_balance : (held + part);
    }
    if (held < call.amount) {
        call.result = 0;
    } else {
        const uint32_t none_tx = *game.no_transaction_id;
        uint32_t tx_id = none_tx;
        uint64_t tx = game.bank_new_transaction(query, remove_reason, 0u, 0u);
        if (tx >= 0x10000u) {
            uint32_t added = 0u;
            bool refused = false;
            for (uint32_t k = 0u; !refused && k < slots.count && k < 64u; ++k) {
                const uint8_t* const slot =
                    slots.data + static_cast<std::size_t>(k) * bank_slot_entry_size;
                BankRemoval removal{};
                removal.reason = remove_reason;
                removal.item = currency_cash;
                std::memcpy(removal.instance, slot + 0x10u, sizeof(removal.instance));
                std::memcpy(&removal.amount, slot + 0x20u, sizeof(removal.amount));
                if (removal.amount <= 0)
                    continue;
                if (game.bank_add_removal(tx, &removal, 0u) == 0u)
                    refused = true;
                else
                    ++added;
            }
            if (!refused && added != 0u)
                game.bank_commit(query, &tx_id, &tx);
            else
                discard_transaction(tx);
        }
        if (tx_id != none_tx)
            call.result = call.amount;
    }
    if (slots.data != nullptr && slots.data != slots.own)
        game.bank_free(slots.data);
}

} // namespace

vise_status_t bank_credit_native(void* user, NativeCallContext& ctx) noexcept
{
    if (ctx.arg_count != 1u)
        return VISE_ERR_INVALID_ARG;
    auto* const native = static_cast<CashNative*>(user);
    if (!native || !native->game.has_bank_credit())
        return VISE_ERR_UNAVAILABLE;
    if (native->bank_tx_faulted.load(std::memory_order_acquire)) {
        ctx.set_return_i64(-1);
        return VISE_OK;
    }
    const int64_t amount = ctx.arg_i64(0);
    if (amount < 1 || amount > cash_max_balance) {
        ctx.set_return_i64(-1);
        return VISE_OK;
    }
    // Reason: held across the credit too, so a debit never reads a total that already has this
    // credit in it before the pending debit's mark is moved up for it.
    std::lock_guard<std::mutex> lock(native->debit_mx);
    BankTxCall call{&native->game, amount, true, -1};
    if (invoke_guarded(bank_tx_thunk, &call).faulted) {
        native->bank_tx_faulted.store(true, std::memory_order_release);
        if (native->log)
            native->log(true, "VISE::_BANK_CREDIT: transaction faulted; disabled for session");
        ctx.set_return_i64(-1);
        return VISE_OK;
    }
    // Paid in while a debit waits to be booked: the total it is booked at is that much higher.
    if (call.result > 0 && native->debit_pending)
        native->debit_booked_at += call.result;
    ctx.set_return_i64(call.result);
    return VISE_OK;
}

vise_status_t bank_room_native(void* user, NativeCallContext& ctx) noexcept
{
    if (ctx.arg_count != 0u)
        return VISE_ERR_INVALID_ARG;
    auto* const native = static_cast<CashNative*>(user);
    if (!native || !native->game.has_bank_room())
        return VISE_ERR_UNAVAILABLE;
    if (native->bank_tx_faulted.load(std::memory_order_acquire)) {
        ctx.set_return_i64(-1);
        return VISE_OK;
    }
    BankTxCall call{&native->game, cash_max_balance, false, -1};
    if (invoke_guarded(bank_tx_thunk, &call).faulted) {
        native->bank_tx_faulted.store(true, std::memory_order_release);
        if (native->log)
            native->log(true, "VISE::_BANK_ROOM: slot query faulted; disabled for session");
        ctx.set_return_i64(-1);
        return VISE_OK;
    }
    ctx.set_return_i64(call.result);
    return VISE_OK;
}

vise_status_t bank_debit_native(void* user, NativeCallContext& ctx) noexcept
{
    if (ctx.arg_count != 1u)
        return VISE_ERR_INVALID_ARG;
    auto* const native = static_cast<CashNative*>(user);
    if (!native || !native->game.has_bank_debit())
        return VISE_ERR_UNAVAILABLE;
    const int64_t amount = ctx.arg_i64(0);
    if (native->bank_tx_faulted.load(std::memory_order_acquire) || amount < 1 ||
        amount > cash_max_balance) {
        ctx.set_return_i64(-1);
        return VISE_OK;
    }
    std::lock_guard<std::mutex> lock(native->debit_mx);
    const int64_t now = now_ms(*native);
    if (native->debit_pending && now >= native->debit_until_ms)
        native->debit_pending = false;
    BankDebitCall call{&native->game, amount, -1};
    call.pending = native->debit_pending;
    call.booked_at = native->debit_booked_at;
    if (invoke_guarded(bank_debit_thunk, &call).faulted) {
        native->bank_tx_faulted.store(true, std::memory_order_release);
        if (native->log)
            native->log(true, "VISE::_BANK_DEBIT: transaction faulted; bank natives disabled for session");
        ctx.set_return_i64(-1);
        return VISE_OK;
    }
    if (!call.busy)
        native->debit_pending = false; // the one before is booked (or there was none)
    if (call.result == amount) {
        native->debit_pending = true;
        native->debit_booked_at = call.have_total ? call.total_before - amount : 0;
        native->debit_until_ms = now + native->debit_hold_ms;
    }
    ctx.set_return_i64(call.result);
    return VISE_OK;
}

} // namespace vise::core
