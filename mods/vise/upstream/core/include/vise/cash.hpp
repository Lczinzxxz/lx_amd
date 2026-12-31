#pragma once

// VISE::_ADD_CASH: adds to (or takes from) one of the local player's money
// buckets and returns the new balance.
//
// Lua:
//   local balance = vise.native.call("VISE::_ADD_CASH", "u32,i64->i64", pathset, delta)
//   pathset  the bucket: 0x96F2DE61 wallet (PATHSET_PLAYER_CURRENCY),
//            0x545AA73A bank (PATHSET_PLAYER_CURRENCY_BANK),
//            0xA1768710 stash (PATHSET_PLAYER_CURRENCY_STASH)
//   delta    the amount to add; negative takes money, 0 only reads
//   returns  the new balance (clamped to 0..999,999,999), or -1 when the
//            bucket or the player's inventory is not there
//
// 1.0.2.1 has no MONEY:: natives: money is the inventory item CURRENCY_CASH
// (0x7C407083) with an int64 quantity at +0x18, one per bucket. The item is
// found through the local player's inventory, the item definition of the
// bucket and the inventory's for-each with its find-first callback, and its
// quantity is written.
//
// The money display (HUD, map, wheel menu) shows the HUD script's own copy of
// the wallet and bank totals: two int32 fields of one script object (class
// type 0x8DEBFB98 at +0x18 of its class), bank right after wallet, which the
// script moves only by the game's own bookings. After a booking VISE finds
// that object in script memory by the totals from before the booking, writes
// the new totals and notifies the UI of each changed field, as the script
// does. When no object holds the old totals nothing is written.

#include <vise.h>
#include <vise/game_call.hpp>
#include <vise/native_registry.hpp>

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>

namespace vise::core {

inline constexpr uint64_t cash_native_hash = 0x5649534543415331ull; // "VISECAS1"
inline constexpr const char* cash_native_name = "VISE::_ADD_CASH";
inline constexpr uint32_t cash_native_args = 2u; // pathset, delta
inline constexpr uint64_t bank_balance_native_hash = 0x5649534542414E4Bull; // "VISEBANK"
inline constexpr const char* bank_balance_native_name = "VISE::_GET_BANK_BALANCE";
inline constexpr uint64_t lx_bank_native_hash = 0x4C5842414E4B3031ull; // "LXBANK01"
inline constexpr const char* lx_bank_native_name = "VISE::_LX_BANK";
inline constexpr uint64_t bank_credit_native_hash = 0x56495345424B4352ull; // "VISEBKCR"
inline constexpr const char* bank_credit_native_name = "VISE::_BANK_CREDIT";
inline constexpr uint64_t bank_room_native_hash = 0x56495345424B524Dull; // "VISEBKRM"
inline constexpr const char* bank_room_native_name = "VISE::_BANK_ROOM";
inline constexpr uint64_t bank_debit_native_hash = 0x56495345424B4442ull; // "VISEBKDB"
inline constexpr const char* bank_debit_native_name = "VISE::_BANK_DEBIT";
inline constexpr int64_t cash_max_balance = 999999999;

#define VISE_CASH_GAME_CALL VISE_GAME_CALL

inline constexpr uint32_t bank_slot_entry_size = 0x38u;

struct alignas(16) BankSlotList {
    uint32_t capacity = 4u;
    uint32_t count = 0u;
    uint8_t* data = nullptr;
    uint8_t own[4u * bank_slot_entry_size]{};
};
static_assert(offsetof(BankSlotList, data) == 0x08u && offsetof(BankSlotList, own) == 0x10u,
              "BankSlotList layout mismatch");

// One removal from a stack, laid out as the game's own remove-items transaction
// (1.0.2.1 +0x2EC1E50) builds it; the game copies it into a record of its own.
struct BankRemoval {
    const void* vtable = nullptr; // unused: the game's add sets its own
    uint64_t zero = 0u;
    uint32_t reason = 0u;
    uint8_t flag = 0u;
    uint8_t pad[3]{};
    uint8_t instance[16]{}; // the stack's instance id (slot entry +0x10)
    int64_t amount = 0;     // what to take from that stack (slot entry +0x20)
    uint32_t item = 0u;
    uint32_t pad2 = 0u;
};
static_assert(offsetof(BankRemoval, reason) == 0x10u && offsetof(BankRemoval, instance) == 0x18u &&
                  offsetof(BankRemoval, amount) == 0x28u && offsetof(BankRemoval, item) == 0x30u,
              "BankRemoval layout mismatch");

// The game code the native calls. `for_each` hands every item of a
// definition to the callback stored in `context` (`find_first` or our
// multi-stack collector); the context's first field is where the first
// matching item is stored on the `find_first` path.
struct CashGame {
    void* (VISE_CASH_GAME_CALL *local_inventory)() = nullptr;
    const void* (VISE_CASH_GAME_CALL *item_definition)(uint32_t pathset) = nullptr;
    void (VISE_CASH_GAME_CALL *for_each)(void* inventory, const void* definition, void* context) = nullptr;
    void* find_first = nullptr;
    int64_t (VISE_CASH_GAME_CALL *quantity_sum)(void* inventory, uint32_t item, uint32_t pathset) = nullptr;
    // Where the game keeps its script memory's base, and the memory's size.
    const uintptr_t* script_memory = nullptr;
    std::size_t script_memory_size = 0u;

    // Optional 1.0.2.1 helpers resolved when their bytes match:
    // ABI-complete rage::function copy/destroy thunks, multi-stack lookup,
    // inventory-ready check, InventoryManager lookup fallback, $0 wallet credit
    // transaction, and native HUD wallet-updated broadcast.
    void* callback_copy = nullptr;
    void* callback_destroy = nullptr;
    void* (VISE_CASH_GAME_CALL *item_lookup)(const void* items, uint16_t count, uint32_t name_hash,
                                             uint32_t variant) = nullptr;
    uint32_t (VISE_CASH_GAME_CALL *inventory_ready)(uint32_t inv_id, uint64_t storage) = nullptr;
    void* const* inventory_manager = nullptr;
    void* (VISE_CASH_GAME_CALL *inventory_by_id)(void* manager, uint32_t inv_id) = nullptr;
    void (VISE_CASH_GAME_CALL *pay_credit)(uint64_t query, uint32_t* tx_id, uint32_t item, int64_t amount,
                                           uint32_t reason, const uint8_t* flags) = nullptr;
    const uint32_t* no_transaction_id = nullptr;
    int64_t (VISE_CASH_GAME_CALL *get_cash_total)() = nullptr;
    int64_t (VISE_CASH_GAME_CALL *get_bank_total)() = nullptr;
    int64_t (VISE_CASH_GAME_CALL *get_stash_total)() = nullptr;
    int64_t (VISE_CASH_GAME_CALL *get_all_total)() = nullptr;
    void (VISE_CASH_GAME_CALL *hud_wallet_updated)(int64_t total, int64_t cash, int64_t stash, int64_t bank) = nullptr;

    // Optional verified 1.0.2.1 BuckMe bank transaction pipeline (respects story limit).
    uint64_t (VISE_CASH_GAME_CALL *bank_new_transaction)(uint64_t query, uint32_t reason, uint8_t flags,
                                                         uint32_t zero) = nullptr;
    uint8_t (VISE_CASH_GAME_CALL *bank_find_slots)(uint64_t query, uint32_t item, int64_t amount,
                                                   BankSlotList* out, const void* def,
                                                   void* snapshot) = nullptr;
    void (VISE_CASH_GAME_CALL *bank_make_change)(void* change, uint32_t item, int64_t amount,
                                                 const uint8_t* slot, uint32_t slot_id, uint8_t p5,
                                                 uint32_t reason, const uint8_t* id, uint64_t p8,
                                                 uint8_t p9) = nullptr;
    void (VISE_CASH_GAME_CALL *bank_add_change)(uint64_t tx, void* change, uint8_t flags) = nullptr;
    void (VISE_CASH_GAME_CALL *bank_free_change)(void* change) = nullptr;
    void (VISE_CASH_GAME_CALL *bank_commit)(uint64_t query, uint32_t* tx_id, uint64_t* tx) = nullptr;
    void (VISE_CASH_GAME_CALL *bank_free)(void* ptr) = nullptr;
    const uint8_t* bank_no_item_id = nullptr;
    // The stacks holding an item, and how much of `amount` each one gives (slot list as
    // bank_find_slots), and the add for one removal (BankRemoval). The add answers 0 when it
    // took nothing (its record pool was full or the transaction refused it).
    uint8_t (VISE_CASH_GAME_CALL *bank_find_held)(uint64_t query, uint32_t item, int64_t amount, BankSlotList* out,
                              const void* def, void* snapshot) = nullptr;
    uint8_t (VISE_CASH_GAME_CALL *bank_add_removal)(uint64_t tx, BankRemoval* removal, uint8_t flags) = nullptr;

    [[nodiscard]] bool has_bank_room() const noexcept
    {
        return local_inventory && item_definition && inventory_ready && bank_find_slots &&
               bank_free;
    }

    [[nodiscard]] bool has_bank_credit() const noexcept
    {
        return has_bank_room() && no_transaction_id && bank_no_item_id && bank_new_transaction &&
               bank_make_change && bank_add_change && bank_free_change && bank_commit;
    }

    [[nodiscard]] bool has_bank_debit() const noexcept
    {
        return local_inventory && item_definition && inventory_ready && no_transaction_id &&
               bank_new_transaction && bank_find_held && bank_add_removal && bank_commit &&
               bank_free;
    }
};

// Null when the game's code at the functions used is what 1.0.2.1 has
// there (and `out` is filled in); else why the native is not offered.
const char* resolve_cash(uintptr_t image_base, CashGame& out) noexcept;

using CashLog = void (*)(bool warn, const char* line);
using CashNotifyField = bool (*)(uint64_t field) noexcept;

struct CashNative {
    CashGame game{};
    CashNotifyField notify_field = nullptr;
    CashLog log = nullptr;
    std::atomic<uint64_t> money_field{0u}; // the display's bank field, once found
    std::atomic<bool> bank_tx_faulted{false};

    // The game books a committed debit a moment later. Until BuckMe's total shows it booked
    // (at or below debit_booked_at) or debit_hold_ms have passed, a second debit could pick
    // the same money, so it is refused (-1, try again).
    std::mutex debit_mx;
    bool debit_pending = false;
    int64_t debit_booked_at = 0;
    int64_t debit_until_ms = 0;
    int64_t debit_hold_ms = 2000;
    int64_t (*clock_ms)() = nullptr; // tests set it; else the steady clock
};

vise_status_t cash_native(void* user, NativeCallContext& ctx) noexcept;
// u32 sync -> i64 combined bank balance, or -1 without a readable inventory.
vise_status_t bank_balance_native(void* user, NativeCallContext& ctx) noexcept;
// i64 amount -> i64 credited amount (0 when full, -1 when unavailable/not ready/invalid/faulted).
vise_status_t bank_credit_native(void* user, NativeCallContext& ctx) noexcept;
// () -> i64 remaining BuckMe room (0 when full, -1 when unavailable/not ready/faulted).
vise_status_t bank_room_native(void* user, NativeCallContext& ctx) noexcept;
// i64 amount -> i64 taken: all of it, 0 when BuckMe holds less (nothing taken), -1 when
// unavailable/not ready/invalid/faulted, or while the previous debit is not booked yet.
vise_status_t bank_debit_native(void* user, NativeCallContext& ctx) noexcept;

} // namespace vise::core
