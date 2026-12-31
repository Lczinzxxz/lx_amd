#pragma once

#include "natives.hpp"
#include "vehicle_factory_read.hpp"
#include "object_ped_catalog.hpp"

#include <algorithm>
#include <array>
#include <cstdint>
#include <cstring>
#include <string>
#include <string_view>
#include <vector>

namespace vise_menu::scarlett {

// Prefer Core's matched 1.0.2.1 image. Without a host base, search once per
// session for an executable PE64 mapping with the expected timestamp and RVAs.
[[nodiscard]] uintptr_t game_image_base() noexcept;

// Seeds or clears the cached 1.0.2.1 image base from the ABI 1.2 host target_image
// descriptor so runtime helpers never need to walk the process VAD tree repeatedly.
void set_host_target_image(uintptr_t base, uint64_t image_size, uint32_t coff_timestamp) noexcept;
void clear_host_target_image() noexcept;

// Checks whether (game_image_base() + rva) lies in committed executable memory
// belonging to the mapped game image.
[[nodiscard]] bool is_exec_rva(uintptr_t rva) noexcept;

// ---------------------------------------------------------------------------
// Player Currency Buckets (VI 1.0.2.1 local player CInventory CURRENCY_CASH)
// ---------------------------------------------------------------------------
inline constexpr uint32_t kCurrencyCashHash           = 0x7C407083u; // joaat32("CURRENCY_CASH")
inline constexpr uint32_t kPathsetPlayerCurrency      = 0x96F2DE61u; // joaat32("PATHSET_PLAYER_CURRENCY") - Wallet
inline constexpr uint32_t kPathsetPlayerCurrencyBank  = 0x545AA73Au; // joaat32("PATHSET_PLAYER_CURRENCY_BANK") - Bank
inline constexpr uint32_t kPathsetPlayerCurrencyStash = 0xA1768710u; // joaat32("PATHSET_PLAYER_CURRENCY_STASH") - Stash

enum class CashBucket : int {
    Wallet = 0,
    Bank   = 1,
    Stash  = 2,
    Count  = 3,
};

// Keep wallet totals well below BuckMe's overcap behavior. Bank and stash use the inventory ceiling.
inline constexpr int64_t kSafeWalletBalance = 1'000'000;
inline constexpr int64_t kMaxCashBalance = 999'999'999;

struct CashAdjustment {
    int64_t target;
    int64_t native_delta;
    bool limited;
};

[[nodiscard]] constexpr CashAdjustment plan_cash_adjustment(
    CashBucket bucket, int64_t balance, int64_t amount, bool set_balance) noexcept {
    const int64_t ceiling = bucket == CashBucket::Wallet ? kSafeWalletBalance : kMaxCashBalance;
    const int64_t native_balance = std::clamp(balance, int64_t{0}, kMaxCashBalance);
    if (set_balance) {
        const int64_t target = std::clamp(amount, int64_t{0}, ceiling);
        return {target, target - native_balance, target != amount};
    }
    const int64_t safe_balance = std::min(native_balance, ceiling);
    const int64_t delta = std::clamp(amount, -safe_balance, ceiling - safe_balance);
    const int64_t target = safe_balance + delta;
    return {target, target - native_balance, delta != amount || safe_balance != balance};
}

[[nodiscard]] constexpr uint32_t cash_bucket_pathset_hash(CashBucket bucket) noexcept {
    switch (bucket) {
        case CashBucket::Bank:  return kPathsetPlayerCurrencyBank;
        case CashBucket::Stash: return kPathsetPlayerCurrencyStash;
        case CashBucket::Wallet:
        default:                return kPathsetPlayerCurrency;
    }
}

[[nodiscard]] constexpr const char* cash_bucket_name(CashBucket bucket) noexcept {
    switch (bucket) {
        case CashBucket::Bank:  return "Bank";
        case CashBucket::Stash: return "Stash";
        case CashBucket::Wallet:
        default:                return "Wallet";
    }
}

[[nodiscard]] bool read_cash_bucket(CashBucket bucket, int64_t& out_amount) noexcept;
[[nodiscard]] bool read_cash_bucket_native(const natives::Invoker& inv,
                                           vise::NativeHandle ped,
                                           CashBucket bucket,
                                           int64_t& out_amount) noexcept;
[[nodiscard]] bool set_cash_bucket(CashBucket bucket, int64_t new_amount, int64_t& out_actual) noexcept;
[[nodiscard]] bool add_cash_bucket(CashBucket bucket, int64_t delta, int64_t& out_actual) noexcept;

[[nodiscard]] bool read_wallet_cash(int64_t& out_amount) noexcept;
[[nodiscard]] bool set_wallet_cash(int64_t new_amount, int64_t& out_actual) noexcept;
[[nodiscard]] bool add_wallet_cash(int64_t delta, int64_t& out_actual) noexcept;

// Spendable BuckMe bank deposit transaction (1.0.2.1 inventory transaction pipeline).
// Mutating PATHSET_PLAYER_CURRENCY_BANK's item quantity directly desynchronizes the
// BuckMe ledger and causes the game to refuse bank transactions until reload; booking
// deposits through the game's slot-search + transaction commit keeps funds spendable,
// withdrawable, and transferable to family savings.
enum class BankCreditStatus : int {
    Submitted = 0,
    Unsupported,
    NotReady,
    InvalidAmount,
    AccountFull,
    Refused,
    Faulted,
};

[[nodiscard]] constexpr const char* bank_credit_status_text(BankCreditStatus st) noexcept {
    switch (st) {
        case BankCreditStatus::Submitted:     return "BuckMe deposit submitted";
        case BankCreditStatus::Unsupported:   return "BuckMe transaction unavailable on this build";
        case BankCreditStatus::NotReady:      return "Bank inventory not ready";
        case BankCreditStatus::InvalidAmount: return "Invalid BuckMe deposit amount";
        case BankCreditStatus::AccountFull:   return "BuckMe account is full (limit grows with story)";
        case BankCreditStatus::Refused:       return "Game refused BuckMe deposit";
        case BankCreditStatus::Faulted:       return "BuckMe transaction faulted (disabled for session)";
    }
    return "Unknown";
}

[[nodiscard]] BankCreditStatus credit_bank_transaction(int64_t amount, int64_t& out_fits) noexcept;

// ---------------------------------------------------------------------------
// Vehicle Spawner & Pool Inspection (VI 1.0.2.1 async Scarlett spawner)
// ---------------------------------------------------------------------------
struct VehiclePoolSnapshot {
    uintptr_t storage = 0;
    uint32_t stride = 0;
    uint32_t capacity = 0;
    uintptr_t slots = 0;
    uint32_t mask = 0;
    std::vector<uint32_t> states;
};

// Counts raw vehicle-pool walks (snapshot, spawned-vehicle diff, nearby scan).
// Vehicle Cannon must not touch this. Tests reset it to catch a regression.
[[nodiscard]] inline std::uint64_t& vehicle_pool_scan_count() noexcept {
    static std::uint64_t count = 0u;
    return count;
}

inline void note_vehicle_pool_scan() noexcept {
    ++vehicle_pool_scan_count();
}

[[nodiscard]] bool vehicle_spawner_ready() noexcept;
[[nodiscard]] bool snapshot_vehicle_pool(VehiclePoolSnapshot& out) noexcept;

// Submits a Scarlett 0xC0-byte vehicle creation request (heading in radians).
// Returns true if the game accepted the request (out_status == 5).
[[nodiscard]] bool submit_vehicle_create(uint64_t model_hash,
                                         vise::Vec3 pos,
                                         float heading_rad,
                                         uint32_t& out_request_id,
                                         int& out_status) noexcept;

// Compares current vehicle pool against `before` and returns:
//   -1 if pool moved/invalid, 0 if still pending, 1 if unique match found, 2 if ambiguous.
[[nodiscard]] int find_spawned_vehicle(const natives::Invoker& inv,
                                       const VehiclePoolSnapshot& before,
                                       uint64_t model_hash,
                                       vise::Vec3 target_pos,
                                       vise::NativeHandle& out_vehicle) noexcept;

// Finds the closest empty vehicle within max_distance meters of player_pos.
// The raw pool can omit a Vehicle Forge add-on, so `tracked` (the last add-on
// spawn, model `tracked_model`) is considered before the pool walk. Pass a
// default handle and 0 to ignore it. The pool walk itself is unchanged.
[[nodiscard]] bool find_nearest_empty_vehicle(const natives::Invoker& inv,
                                              vise::Vec3 player_pos,
                                              float max_distance,
                                              vise::NativeHandle& out_vehicle,
                                              vise::NativeHandle tracked = {},
                                              uint64_t tracked_model = 0u) noexcept;

// SEH-guarded walk of g_RawVehiclePool (0x0ABBE8C8) returning vehicles within max_distance
// meters of center (excluding exclude_vehicle). Offline-safe (returns empty when image not mapped).
[[nodiscard]] std::vector<vise::NativeHandle> find_nearby_vehicles(const natives::Invoker& inv,
                                                                   vise::Vec3 center,
                                                                   float max_distance,
                                                                   vise::NativeHandle exclude_vehicle = {},
                                                                   size_t max_results = 256u) noexcept;

// Safely unpacks a RAGE 9 managed scrArray* written into raw_buf[0] by
// PED::GET_PED_NEARBY_PEDS / PED::GET_PED_NEARBY_VEHICLES (MIT credit: ACDevkit/Kerosene).
// Returns true if a valid managed array header was decoded (even if count == 0).
[[nodiscard]] bool scan_managed_entity_array(const uint64_t* raw_buf,
                                             std::vector<vise::NativeHandle>& out,
                                             size_t cap = 256u) noexcept;

// Unlocks doors (lock state = 1) and clears hotwire state flags on a vehicle.
void unlock_and_clear_hotwire(const natives::Invoker& inv,
                              vise::NativeHandle vehicle) noexcept;

// Probes TRACKER slot (native + CVehicleModComponent) and installed mod list, then strips
// any detected tracker items, all 5 verified tracker tier hashes, and the TRACKER slot hash
// via VEHICLE::_REMOVE_MOD_ITEM_FROM_VEHICLE (0xBAF45734DD937C4E).
// Returns the count of distinct tracker hashes detected before removal (0 if none detected).
int remove_vehicle_trackers(const natives::Invoker& inv,
                            vise::NativeHandle vehicle,
                            uint32_t* out_detected_hash = nullptr) noexcept;

// Clears vehicle theft/wanted/alarm flags and marks the vehicle as player-owned using the
// gentle 1.0.2.1 ownership & alarm natives (without disabling global law/crime response).
void clear_vehicle_theft_and_alarm_state(const natives::Invoker& inv,
                                         vise::NativeHandle vehicle) noexcept;

// ---------------------------------------------------------------------------
// Single-Weapon Inventory Acquisition (VI 1.0.2.1 inventory transaction)
// ---------------------------------------------------------------------------
[[nodiscard]] bool weapon_acquire_ready() noexcept;
[[nodiscard]] bool submit_weapon_acquire(vise::NativeHandle ped,
                                         uint32_t weapon_key,
                                         uint32_t ammo_quantity) noexcept;

// ---------------------------------------------------------------------------
// Entity Visibility (SET_ENTITY_ALPHA + visibility component safe wrapper)
// ---------------------------------------------------------------------------
[[nodiscard]] bool set_entity_visibility_safe(const natives::Invoker& inv,
                                              vise::NativeHandle entity,
                                              bool visible) noexcept;

// ---------------------------------------------------------------------------
// Per-Frame CPlayerInfo+0x14 Reset Flags (VI 1.0.2.1)
// Bits documented via joeplenty/menyoo-dx12 (MIT) & verified in 1.0.2.1 binary:
//   0x01 = Explosive Ammo, 0x02 = Fire Ammo, 0x04 = Explosive Melee, 0x08 = Super Jump.
// ---------------------------------------------------------------------------
inline constexpr uint8_t kPlayerResetExplosiveAmmo  = 0x01u;
inline constexpr uint8_t kPlayerResetFireAmmo       = 0x02u;
inline constexpr uint8_t kPlayerResetExplosiveMelee = 0x04u;
inline constexpr uint8_t kPlayerResetSuperJump      = 0x08u;

[[nodiscard]] bool apply_player_reset_flags(vise::NativeHandle ped, uint8_t flag_mask) noexcept;

// Writes ped animation/root-motion move rate directly into CPed move component (+0x1D1C float, +0x1D20 latch)
// via CPedECS getter 0x04D9F7C0, bypassing SET_PED_MOVE_RATE_OVERRIDE's 1.15f reject guard in 1.0.2.1.
// Passing active=false clears +0x1D20 and resets +0x1D1C to 1.0f.
[[nodiscard]] bool set_ped_move_rate_unclamped(vise::NativeHandle ped,
                                               float rate,
                                               bool active) noexcept;

// ---------------------------------------------------------------------------
// Protagonist Switcher (VI 1.0.2.1 Jason <-> Lucia PersChar constants)
// ---------------------------------------------------------------------------
inline constexpr uint32_t kPersCharJason = 0x072B3FF4u; // joaat32("player_jason")
inline constexpr uint32_t kPersCharLucia = 0xD058819Fu; // joaat32("player_lucia")

[[nodiscard]] constexpr const char* protagonist_name_from_hash(uint32_t perschar_hash) noexcept {
    if (perschar_hash == kPersCharJason) {
        return "Jason";
    }
    if (perschar_hash == kPersCharLucia) {
        return "Lucia";
    }
    return "";
}

// SEH-guarded read of g_bPlayerSwitchInProgress (game_scarlett_master.exe + 0x0A9515A0).
// Returns false if the game image is not mapped or address is unreadable.
[[nodiscard]] bool read_player_switch_in_progress(uint8_t& out_in_progress) noexcept;

// Clears the protagonist relationship level lock byte directly on VI 1.0.2.1.
// Verifies the IS_PROTAGONIST_RELATIONSHIP_LEVEL_LOCKED inner accessor prologue
// (0x045156F0), decodes the manager global RVA and flag offset, validates the
// current byte is a boolean (0 or 1), and writes 0 under SEH.
[[nodiscard]] bool unlock_protagonist_relationship_level() noexcept;

// Own only the world timer pause requested by this menu. Trainer serializes
// changes with its state mutex. No script dispatch is needed for either edge.
class GamePause {
public:
    GamePause() = default;
    GamePause(const GamePause&) = delete;
    GamePause& operator=(const GamePause&) = delete;
    ~GamePause() { (void)set(false); }

    [[nodiscard]] bool active() const noexcept { return base_ != 0; }
    [[nodiscard]] bool resume_pending() const noexcept { return resume_pending_; }
    [[nodiscard]] bool set(bool paused) noexcept;

private:
    uintptr_t base_ = 0;
    bool resume_pending_ = false;
};

// ---------------------------------------------------------------------------
// Clock Pause Safety Wrapper (VI 1.0.2.1 CLOCK::PAUSE_CLOCK guard)
// CLOCK::PAUSE_CLOCK (0x03CD53C0 -> 0x03CE0480 -> 0x029974E0) acquires the
// global native mutex (0x14AAD44E0), calls GetCurrentGtaScriptHandler
// (0x00A54D90), and dereferences [handler + 0x123] at +0x29974E8 WITHOUT a
// null check. Calling it when 0x00A54D90 returns nullptr faults (0xC0000005
// reading 0x123) and leaks the native lock.
// ---------------------------------------------------------------------------
enum class ClockPauseRoute : uint8_t {
    Native = 0,           // Valid script handler present (or offline/non-1.0.2.1 host)
    DirectGlobalFlag = 1, // 1.0.2.1 mapped, but script handler is null/unavailable: write g_clockPaused (0x092E0031)
};

[[nodiscard]] constexpr ClockPauseRoute select_clock_pause_route(
    bool game_image_mapped,
    bool script_handler_probe_ready,
    bool has_script_handler) noexcept {
    if (!game_image_mapped) {
        return ClockPauseRoute::Native;
    }
    if (script_handler_probe_ready && has_script_handler) {
        return ClockPauseRoute::Native;
    }
    return ClockPauseRoute::DirectGlobalFlag;
}

// Safely pauses or resumes the in-game clock. Calls CLOCK::PAUSE_CLOCK when a
// valid GtaScriptHandler is active (or on offline/non-1.0.2.1 hosts); otherwise
// writes g_clockPaused (game_scarlett_master.exe + 0x092E0031) directly under SEH.
[[nodiscard]] bool set_clock_paused_safe(const natives::Invoker& inv, bool paused) noexcept;

// ---------------------------------------------------------------------------
// Ped Script Lock Table Direct Unlock (VI 1.0.2.1 CPed lock component)
// On 1.0.2.1, FREEZE_ENTITY_POSITION (kind 0) and SET_ENTITY_COLLISION (kind 2)
// on CPeds insert per-script-thread tokens (tid, 0x48391B87) into a SwissTable
// at (0x051CCAF0(cped) + 0x10). Calling the native unlock from a different
// script thread (or when tid == 0 vs non-zero) misses the key and leaves the
// ped frozen or collision-disabled permanently. Calling LockTable::Remove
// (0x019D0A70) directly with the exact packed key removes the entry safely
// under the game's internal mutex regardless of current script thread.
// ---------------------------------------------------------------------------
inline constexpr uint32_t kPedScriptLockSourceHash = 0x48391B87u;

enum class PedLockKind : int32_t {
    Freeze = 0,
    Collision = 2,
};

[[nodiscard]] constexpr uint64_t pack_ped_lock_key(
    uint32_t thread_id,
    uint32_t source_hash = kPedScriptLockSourceHash) noexcept {
    return (static_cast<uint64_t>(source_hash) << 32u) | static_cast<uint64_t>(thread_id);
}

// Removes script-sourced locks (source_hash = 0x48391B87) for `kind` on `ped`:
// always tries `owner_tid` (if `has_owner_tid`), `cur_tid`, and `0`, and when
// `drain_all_script_locks` is true also scans the bucket read-only under SEH
// and removes every remaining (tid, 0x48391B87) entry via LockTable::Remove.
// Returns true when the 1.0.2.1 ped lock table was resolved and processed.
[[nodiscard]] bool clear_ped_script_lock(vise::NativeHandle ped,
                                         PedLockKind kind,
                                         bool has_owner_tid,
                                         int32_t owner_tid,
                                         int32_t cur_tid,
                                         bool drain_all_script_locks = true) noexcept;

// ---------------------------------------------------------------------------
// Vehicle Mod Parts (VI 1.0.2.1 binary-verified slot & item JOAAT32 hashes)
// ---------------------------------------------------------------------------
inline constexpr uint32_t kNitrousCategoryHash = 0xCF237743u; // joaat32("BOOST")
inline constexpr uint32_t kNitrousPartHash     = 0x587B20F4u; // joaat32("NITROUS_BOOST_BASIC")
inline constexpr uint32_t kTrackerSlotHash     = 0x8C570222u; // joaat32("TRACKER")
inline constexpr uint32_t kBasicTrackerHash    = 0x8BC8BE8Du; // joaat32("BASIC_TRACKER")
inline constexpr uint32_t kTrackerTier2Hash    = 0x3A402C7Eu; // binary-verified TRACKER tier 2
inline constexpr uint32_t kAdvancedTrackerHash = 0xBCD8A25Fu; // joaat32("ADVANCED_TRACKER")
inline constexpr uint32_t kTrackerTier4Hash    = 0x2147F71Cu; // binary-verified TRACKER tier 4
inline constexpr uint32_t kMilitaryTrackerHash = 0x6CFDDD3Eu; // joaat32("MILITARY_TRACKER")

inline constexpr std::array<uint32_t, 5> kTrackerModHashes = {
    kBasicTrackerHash,
    kTrackerTier2Hash,
    kAdvancedTrackerHash,
    kTrackerTier4Hash,
    kMilitaryTrackerHash,
};

[[nodiscard]] constexpr bool is_tracker_mod_hash(uint32_t hash) noexcept {
    for (const uint32_t tracker : kTrackerModHashes) {
        if (hash == tracker) {
            return true;
        }
    }
    return false;
}

struct VerifiedModPart {
    uint32_t hash;
    uint32_t slot_hash;
    const char* internal_name;
    const char* display_name;
    const char* description;
};

inline constexpr std::array<VerifiedModPart, 6> kVerifiedModParts = {{
    {kNitrousPartHash,     kNitrousCategoryHash, "NITROUS_BOOST_BASIC", "Nitrous Boost (Basic)", "Installs binary-verified 1.0.2.1 nitrous boost part in BOOST slot."},
    {kBasicTrackerHash,    kTrackerSlotHash,     "BASIC_TRACKER",       "Basic Tracker (Tier 1)", "Installs binary-verified 1.0.2.1 Tier 1 tracker (flag 0x2000)."},
    {kTrackerTier2Hash,    kTrackerSlotHash,     "TRACKER_TIER_2",      "Tracker Tier 2 (0x3A402C7E)", "Installs binary-verified 1.0.2.1 Tier 2 tracker (flag 0x4000)."},
    {kAdvancedTrackerHash, kTrackerSlotHash,     "ADVANCED_TRACKER",    "Advanced Tracker (Tier 3)", "Installs binary-verified 1.0.2.1 Tier 3 tracker (flag 0x8000)."},
    {kTrackerTier4Hash,    kTrackerSlotHash,     "TRACKER_TIER_4",      "Tracker Tier 4 (0x2147F71C)", "Installs binary-verified 1.0.2.1 Tier 4 tracker (flag 0x10000)."},
    {kMilitaryTrackerHash, kTrackerSlotHash,     "MILITARY_TRACKER",    "Military Tracker (Tier 5)", "Installs binary-verified 1.0.2.1 Tier 5 tracker (flag 0x20000)."},
}};

[[nodiscard]] constexpr const char* mod_part_name_from_hash(uint32_t part_hash) noexcept {
    for (const auto& part : kVerifiedModParts) {
        if (part.hash == part_hash) {
            return part.display_name;
        }
    }
    return "";
}

[[nodiscard]] bool read_vehicle_mod_part(vise::NativeHandle vehicle,
                                         uint32_t category_hash,
                                         uint32_t& out_part_hash) noexcept;

[[nodiscard]] bool read_vehicle_mods(vise::NativeHandle vehicle, std::vector<uint32_t>& installed,
                                    uint32_t& plate_style, VehicleFactoryState* factory_state = nullptr);
[[nodiscard]] std::vector<uint32_t> read_vehicle_light_groups();

// ---------------------------------------------------------------------------
// Verified 1.0.2.1 Vehicle Paints, Window Tints & Cosmetic Trait Catalogs
// ---------------------------------------------------------------------------
inline constexpr uint32_t kSlotPaint1         = 0xFDB508CBu; // PAINT1_COLOUR
inline constexpr uint32_t kSlotPaint2         = 0x96853611u; // PAINT2_COLOUR
inline constexpr uint32_t kSlotPaint3         = 0x5A3D8325u; // PAINT3_COLOUR
inline constexpr uint32_t kSlotPaintSecondary = 0x32A87BF6u; // Paired secondary/accent paint slot

inline constexpr uint32_t kTraitPaint         = 0x03u; // 0xC679DB7E
inline constexpr uint32_t kTraitPlateText     = 0x48u; // 0xEE1C7E33
inline constexpr uint32_t kTraitPlateStyle    = 0x49u; // 0xB967E648
inline constexpr uint32_t kTraitWindowTint    = 0x86u; // 0xF67067EF

struct VehiclePaintPreset {
    const char* name;
    const char* description;
    uint8_t primary_r;
    uint8_t primary_g;
    uint8_t primary_b;
    uint8_t secondary_r;
    uint8_t secondary_g;
    uint8_t secondary_b;
};

inline constexpr std::array<VehiclePaintPreset, 13> kVehiclePaintPresets = {{
    {"Vice Sunset",      "Leonida magenta-pink primary with warm sunset orange accent.", 255, 62, 142, 255, 158, 44},
    {"Midnight Chrome",  "Deep midnight steel primary with crisp silver-chrome accent.", 26, 34, 51, 200, 214, 232},
    {"Matte Stealth",    "Low-sheen charcoal primary with dark graphite secondary.",     22, 24, 29, 36, 40, 48},
    {"Pearlescent Cyan", "Oceanic indigo primary with electric Vice cyan secondary.",    13, 76, 115, 46, 232, 255},
    {"Neon Blue",        "Vibrant neon cobalt primary with bright aqua accent.",         10, 102, 255, 0, 229, 255},
    {"Classic Red",      "Iconic Rosso Corsa red primary with jet black secondary.",     200, 29, 37, 30, 30, 36},
    {"Leonida Emerald",  "Rich tropical emerald primary with champagne gold accent.",    20, 138, 82, 212, 175, 55},
    {"Sunset Gold",      "Metallic gold primary with deep espresso-bronze secondary.",   230, 168, 23, 32, 26, 20},
    {"Matte Black",      "Black body and charcoal accent, matched to available shop paints.", 12, 12, 13, 30, 30, 31},
    {"Candy Red",        "Deep cherry red with a brighter red accent.", 154, 9, 29, 224, 29, 58},
    {"Vice Pink",        "Hot pink body with a pastel pink accent.", 255, 35, 136, 255, 149, 207},
    {"Gold Chrome",      "Bright gold body with a warm silver accent.", 220, 178, 69, 220, 208, 168},
    {"White Pearl",      "Warm white body with a cool pearl accent.", 244, 240, 233, 220, 231, 245},
}};

struct PaintModItem {
    uint32_t mod_item_hash = 0u;
    uint32_t slot_hash = 0u;
    uint8_t r = 0u;
    uint8_t g = 0u;
    uint8_t b = 0u;
};

// Managed script arrays store count, capacity, and element stride at +0x08.
// Inline elements begin at +0x28. Paint and preset slots are packed u32 (stride 4)
// or wide u64 (stride 8, hash in the low 32 bits). Emergency and service vehicles
// use the wide layout.
enum class ManagedHashStride : uint8_t {
    Reject = 0,
    PackedU32,
    WideU64,
};

[[nodiscard]] inline ManagedHashStride classify_managed_hash_stride(uint32_t count,
                                                                    uint32_t capacity,
                                                                    uint32_t stride) noexcept {
    if (count == 0u || count > capacity || count > 4096u) {
        return ManagedHashStride::Reject;
    }
    if (stride == sizeof(uint32_t)) {
        return ManagedHashStride::PackedU32;
    }
    if (stride == sizeof(uint64_t)) {
        return ManagedHashStride::WideU64;
    }
    return ManagedHashStride::Reject;
}

// `image` is a local copy of the managed array (header at +0x08, elements at +0x28).
// Returns false when the header is unusable or the buffer is shorter than the payload.
[[nodiscard]] inline bool collect_managed_slot_hashes(const uint8_t* image,
                                                      std::size_t image_bytes,
                                                      std::vector<uint32_t>& out) {
    out.clear();
    if (image == nullptr || image_bytes < 0x28u) {
        return false;
    }
    uint32_t count = 0u;
    uint32_t capacity = 0u;
    uint32_t stride = 0u;
    std::memcpy(&count, image + 0x08u, sizeof(count));
    std::memcpy(&capacity, image + 0x0Cu, sizeof(capacity));
    std::memcpy(&stride, image + 0x10u, sizeof(stride));
    const ManagedHashStride kind = classify_managed_hash_stride(count, capacity, stride);
    if (kind == ManagedHashStride::Reject) {
        return false;
    }
    const std::size_t elem = kind == ManagedHashStride::WideU64 ? sizeof(uint64_t) : sizeof(uint32_t);
    const std::size_t payload_bytes = static_cast<std::size_t>(count) * elem;
    if (image_bytes < 0x28u + payload_bytes) {
        return false;
    }
    const uint8_t* payload = image + 0x28u;
    if (kind == ManagedHashStride::PackedU32) {
        out.resize(count);
        std::memcpy(out.data(), payload, payload_bytes);
        return true;
    }
    out.reserve(count);
    for (uint32_t i = 0u; i < count; ++i) {
        uint64_t wide = 0u;
        std::memcpy(&wide, payload + static_cast<std::size_t>(i) * sizeof(uint64_t), sizeof(wide));
        out.push_back(static_cast<uint32_t>(wide));
    }
    return true;
}

// Pure helper: selects the PaintModItem closest to (r, g, b) in Euclidean RGB space,
// preferring items matching preferred_slot_hash when non-zero.
[[nodiscard]] bool find_closest_paint_mod_item(const std::vector<PaintModItem>& items,
                                               uint8_t target_r,
                                               uint8_t target_g,
                                               uint8_t target_b,
                                               uint32_t preferred_slot_hash,
                                               uint32_t& out_mod_item_hash) noexcept;

// SEH-guarded runtime enumerator walking g_ModItemCatalog (0x0AB83EB8) for body
// paint items and resolving their RGB via VEHICLE::_GET_PURCHASABLE_PAINT_RGB (0xCC9674C536710C5C).
[[nodiscard]] std::vector<PaintModItem> enumerate_paint_mod_items(const natives::Invoker& inv) noexcept;
// Script-thread fallback using the vehicle's fitted mod kit and the native paint RGB lookup.
[[nodiscard]] std::vector<PaintModItem> enumerate_vehicle_paint_items(
    const natives::Invoker& inv, vise::NativeHandle vehicle) noexcept;


// SEH-guarded runtime enumerator walking g_ModItemCatalog (0x0AB83EB8) for any CModItemInfo
// carrying `trait_id` (e.g. kTraitWindowTint = 0x86, kTraitPlateStyle = 0x49).
[[nodiscard]] std::vector<uint32_t> enumerate_trait_mod_items(uint32_t trait_id) noexcept;

struct LiveVehiclePreset {
    uint32_t preset_hash = 0u;
    uint32_t make_item_hash = 0u;
};

// Pure helper: drops zero hashes, deduplicates by preset_hash (keeping first non-zero
// make_item_hash), and sorts ascending by preset_hash for deterministic UI display.
[[nodiscard]] inline std::vector<LiveVehiclePreset> normalize_live_vehicle_presets(
    std::vector<LiveVehiclePreset> items) {
    items.erase(std::remove_if(items.begin(), items.end(),
                               [](const LiveVehiclePreset& e) { return e.preset_hash == 0u; }),
                items.end());
    std::sort(items.begin(), items.end(), [](const LiveVehiclePreset& a, const LiveVehiclePreset& b) {
        if (a.preset_hash != b.preset_hash) {
            return a.preset_hash < b.preset_hash;
        }
        return a.make_item_hash > b.make_item_hash;
    });
    std::vector<LiveVehiclePreset> out;
    out.reserve(items.size());
    for (const auto& entry : items) {
        if (!out.empty() && out.back().preset_hash == entry.preset_hash) {
            if (out.back().make_item_hash == 0u && entry.make_item_hash != 0u) {
                out.back().make_item_hash = entry.make_item_hash;
            }
            continue;
        }
        out.push_back(entry);
    }
    return out;
}

// SEH-guarded runtime enumerator walking g_VehiclePresetCatalog (0x0A922F18) relative to
// g_ItemDatabaseBase (0x0AB83EC0), discovering all loaded vehicle presets (including story /
// standout / uncatalogued variants not listed in factory_versions.hpp). Offline-safe.
[[nodiscard]] std::vector<LiveVehiclePreset> enumerate_live_vehicle_presets(
    const natives::Invoker& inv,
    size_t max_entries = 8192u) noexcept;

// Queries VEHICLE::_GET_POSSIBLE_PRESETS_FOR_VEHICLE (0xC16C62D9131B10A7) for a live
// vehicle handle, returning normalized presets valid for that model (including any
// unlisted/story presets in g_VehiclePresetCatalog). Offline-safe.
[[nodiscard]] std::vector<LiveVehiclePreset> enumerate_vehicle_presets(
    const natives::Invoker& inv,
    vise::NativeHandle vehicle) noexcept;

// ---------------------------------------------------------------------------
// Verified 1.0.2.1 Radio & AnimPostFX Hashes
// ---------------------------------------------------------------------------
inline constexpr uint32_t kRadioStationOffHash     = 0x077E9145u; // joaat32("OFF")
inline constexpr uint32_t kPostFxNightVision       = 0xBA6F5E18u; // NightVision stack hash
inline constexpr uint32_t kPostFxThermalVision     = 0x26B87DACu; // ThermalVision stack hash
inline constexpr uint32_t kPostFxCamPushInNeutral  = 0x15B714F1u; // joaat32("CamPushInNeutral")
inline constexpr uint32_t kPostFxPlayerImpactFall  = 0x4C70DCAAu; // joaat32("PlayerImpactFall")
inline constexpr uint32_t kPostFxSwitchHudIn       = 0xB2895E1Bu; // joaat32("SwitchHUDIn")

struct VerifiedPostFxEntry {
    uint32_t stack_hash;
    const char* name;
    const char* display_name;
    const char* description;
};

inline constexpr std::array<VerifiedPostFxEntry, 5> kVerifiedPostFxPresets = {{
    {kPostFxNightVision,      "NightVision",      "NightVision",      "Binary-verified 1.0.2.1 NightVision AnimPostFX stack (0xBA6F5E18)."},
    {kPostFxThermalVision,    "ThermalVision",    "ThermalVision",    "Binary-verified 1.0.2.1 ThermalVision AnimPostFX stack (0x26B87DAC)."},
    {kPostFxCamPushInNeutral, "CamPushInNeutral", "CamPushInNeutral", "Binary-verified 1.0.2.1 camera push-in AnimPostFX stack (0x15B714F1)."},
    {kPostFxPlayerImpactFall, "PlayerImpactFall", "PlayerImpactFall", "Binary-verified 1.0.2.1 fall impact AnimPostFX stack (0x4C70DCAA)."},
    {kPostFxSwitchHudIn,      "SwitchHUDIn",      "SwitchHUDIn",      "Binary-verified 1.0.2.1 character-switch HUD AnimPostFX stack (0xB2895E1B)."},
}};

// ---------------------------------------------------------------------------
// Verified 1.0.2.1 Vehicle Light-Group Hashes (CVehicleECS_C1C / _SET_LIGHTS_STATE)
// ---------------------------------------------------------------------------
inline constexpr uint32_t kLightGroupHeadlights     = 0xC6A2C4F2u; // .rdata:0x06700B88 Headlights / low beams
inline constexpr uint32_t kLightGroupFullbeam       = 0xE3A0BAC9u; // .rdata:0x06700B8C Fullbeam / high beams
inline constexpr uint32_t kLightGroupAuxDrl         = 0x3EDD8F5Cu; // .rdata:0x066CEA34 Aux / DRL / parking lights
inline constexpr uint32_t kLightGroupBrake          = 0x6D5BC0DCu; // .rdata:0x06700B7C Brake lights
inline constexpr uint32_t kLightGroupIndicatorLeft  = 0xE91D4563u; // .rdata:0x06700B84 Left turn indicator
inline constexpr uint32_t kLightGroupIndicatorRight = 0xF9C8D7FCu; // .rdata:0x066CEA30 Right turn indicator
inline constexpr uint32_t kLightGroupInterior       = 0xBD3F844Bu; // .rdata:0x06700B78 Interior cabin light
inline constexpr uint32_t kLightGroupTaxi           = 0x5D24F2B3u; // .rdata:0x066CEA00 Taxi roof light

struct VerifiedLightGroup {
    uint32_t hash;
    const char* display_name;
    const char* description;
};

inline constexpr std::array<VerifiedLightGroup, 8> kVerifiedLightGroups = {{
    {kLightGroupHeadlights,     "Light Group: Headlights",      "Overrides verified Headlights / Low Beams group (0xC6A2C4F2) via _SET_LIGHTS_STATE."},
    {kLightGroupFullbeam,       "Light Group: High Beams",      "Overrides verified Fullbeam / High Beams group (0xE3A0BAC9) via _SET_LIGHTS_STATE."},
    {kLightGroupAuxDrl,         "Light Group: DRL / Parking",   "Overrides verified DRL / Parking Lights group (0x3EDD8F5C) via _SET_LIGHTS_STATE."},
    {kLightGroupBrake,          "Light Group: Brake Lights",    "Overrides verified Brake Lights group (0x6D5BC0DC) via _SET_LIGHTS_STATE."},
    {kLightGroupIndicatorLeft,  "Light Group: Left Indicator",  "Overrides verified Left Turn Indicator group (0xE91D4563) via _SET_LIGHTS_STATE."},
    {kLightGroupIndicatorRight, "Light Group: Right Indicator", "Overrides verified Right Turn Indicator group (0xF9C8D7FC) via _SET_LIGHTS_STATE."},
    {kLightGroupInterior,       "Light Group: Interior Cabin",  "Overrides verified Interior Cabin Light group (0xBD3F844B) via _SET_LIGHTS_STATE."},
    {kLightGroupTaxi,           "Light Group: Taxi Roof Light", "Overrides verified Taxi Roof Light group (0x5D24F2B3) via _SET_LIGHTS_STATE."},
}};

// ---------------------------------------------------------------------------
// Custom License Plate Text Pipeline (VI 1.0.2.1 CPlateData, max 8 chars)
// ---------------------------------------------------------------------------
inline constexpr std::size_t kMaxPlateTextLen = 8u;

inline constexpr std::array<const char*, 6> kPlatePresets = {{
    "VISE",
    "LEONIDA",
    "VICE6",
    "JASON",
    "LUCIA",
    "OUTLAW",
}};

// Sanitizes arbitrary text into valid 1.0.2.1 CPlateData uppercase ASCII
// ('A'-'Z', '0'-'9', internal spaces trimmed at edges), capped at 8 characters.
[[nodiscard]] std::string sanitize_plate_text(std::string_view raw);

// Returns true iff the mapped VI 1.0.2.1 image exposes the verified
// CPlateData pipeline (0x00D35050, 0x04EC8C40, 0x0037D880, 0x038A34C0, 0x03D3B2B0, 0x012941F0).
[[nodiscard]] bool plate_writer_ready() noexcept;

// SEH + VirtualQuery guarded reader for live CPlateData text via 0x012941F0.
// Safely returns false when offline or on non-matching binaries.
[[nodiscard]] bool read_vehicle_plate_text(vise::NativeHandle vehicle,
                                           std::string& out_text) noexcept;

// SEH + VirtualQuery guarded writer for custom 1..8 char license plate text
// via CPlateData::SetPlateText (0x038A34C0) + ApplyPlateShader (0x03D3B2B0)
// + CVehicleModComponent+0x508 mirror. Safely no-ops when offline.
[[nodiscard]] bool set_vehicle_plate_text(vise::NativeHandle vehicle,
                                          std::string_view raw_text,
                                          std::string* out_applied = nullptr) noexcept;

// ---------------------------------------------------------------------------
// Loaded Weather Table (reads currently loaded 1.0.2.1 weather hash table)
// ---------------------------------------------------------------------------
[[nodiscard]] std::vector<uint32_t> read_loaded_weather_hashes() noexcept;
[[nodiscard]] bool read_weather_frozen_flag(uint8_t& out_frozen) noexcept;

// ---------------------------------------------------------------------------
// Ped ModelInfo Lookup & Live CModelInfo / PedPool / COutfitManager Enumerators
// ---------------------------------------------------------------------------
[[nodiscard]] uint64_t pick_loaded_ped_model_hash64(size_t pick_index = 0u) noexcept;

// SEH-guarded walk of CModelInfo (0x076D5C98..0x076D5CC0, MI_TYPE_PED == 6).
[[nodiscard]] std::vector<LiveModelEntry> enumerate_loaded_ped_models(size_t max_entries = 512u) noexcept;

// SEH-guarded walk of CModelInfo (0x076D5C98..0x076D5CC0, (info+0x52 & 2) != 0 and not ped/veh).
[[nodiscard]] std::vector<LiveModelEntry> enumerate_loaded_object_models(size_t max_entries = 512u) noexcept;

// Re-export pure AABB human-scale prop evaluator from object_ped_catalog.hpp.
using ::vise_menu::evaluate_human_scale_prop_aabb;

// SEH-guarded human-scale prop enumerator (credit: MIT joeplenty/menyoo-dx12).
// Scans live world CObject instances in g_ObjectPool (0x0ABBE2E8, active draw_handler != 0,
// (mi+0x99 & 7) == 1, readable AABB [mi+0x30]/[mi+0x40]) first, rejecting all >14m shells and
// <0.08m markers and prioritizing 0.55..4.5m solid human-scale props, then fills remaining slots
// from CModelInfo (0.25..12.0m). Offline-safe (returns empty vector when game image is not mapped).
[[nodiscard]] std::vector<LiveModelEntry> enumerate_human_scale_props(size_t max_results = 256u) noexcept;

// ---------------------------------------------------------------------------
// 1.0.2.1 TLS Script-Program Task-Token Async Spawner
// Attribution (MIT License): ACDevkit/Kerosene (src/spawn.cpp) & ACDevkit/ViceHook (src/spawn.cpp).
// Non-blocking frame-polled design for VISE on_tick (never blocks with Sleep/WAIT).
// ---------------------------------------------------------------------------
inline constexpr uint64_t kPedTaskTypeHash     = 0x50C400F33D4A0D55ULL;
inline constexpr uint64_t kVehicleTaskTypeHash = 0xB160382E3F59FF92ULL;
inline constexpr uint64_t kObjectTaskTypeHash  = 0x5A67CA801EB43EC7ULL;

struct AsyncEntityTask {
    bool active = false;
    bool is_item_task = false;
    uint64_t holder[4]{};
    uint32_t strong_handle = 0u;
    int32_t tls_slot = -1;
    int32_t frames_polled = 0;
    int32_t max_frames = 300; // Zero keeps polling until the task completes.
    int32_t submit_retries = 0;
};

// True while holder[4] is still pinned. Do not clear, assign, or pin over it.
[[nodiscard]] inline bool async_entity_task_pinned(const AsyncEntityTask& task) noexcept {
    return task.active && task.strong_handle != 0u;
}

[[nodiscard]] bool async_task_spawner_ready() noexcept;
[[nodiscard]] int32_t current_game_tls_slot() noexcept;
[[nodiscard]] uint32_t find_script_task_token(uint64_t type_hash) noexcept;
[[nodiscard]] bool is_transient_task_token_reason(std::string_view reason) noexcept;

[[nodiscard]] inline vise::NativeCall make_vehicle_create_task_call(uint64_t model,
                                                                     vise::Vec3 pos,
                                                                     float heading_rad,
                                                                     uint32_t token,
                                                                     bool preset_hash_mode = false) noexcept {
    vise::NativeCall call{};
    call.push_u64(model);
    call.push_u64(0u);
    call.push_u64(0u);
    call.push_u64(0xFFFFFFFF00000000ull); // region -1.
    call.push_vec3(pos);
    call.push_f32(heading_rad);
    call.push_u64(0x10100u);
    call.push_u64(preset_hash_mode ? 0x0001000000000000ull : 0u);
    call.push_u64(0u);
    call.push_u64(0xBF80000000000000ull);
    call.push_u64(0u);
    call.push_u64(0u);
    call.push_u64(token);
    return call;
}

[[nodiscard]] bool submit_vehicle_create_task(const natives::Invoker& inv,
                                              uint64_t model,
                                              vise::Vec3 pos,
                                              float heading_rad,
                                              AsyncEntityTask& out_task,
                                              std::string* out_reason = nullptr,
                                              bool preset_hash_mode = false) noexcept;

// WEAPON::_CREATE_WEAPON_OBJECT_ASYNC copies a 0x90-byte setup block, then
// reads the cancellation token and script result type from cells 18 and 19.
[[nodiscard]] inline vise::NativeCall make_weapon_object_task_call(uint32_t key, vise::Vec3 pos,
                                                                   float heading_rad,
                                                                   uint32_t token) noexcept {
    vise::NativeCall call{};
    call.push_handle({});             // No owning ped or inventory transaction.
    call.push_u32(key);                // +0x10 weapon key, +0x14 item-spec key (zero).
    for (int i = 3; i < 8; ++i) {
        call.push_u64(0u);
    }
    call.push_vec3(pos);               // +0x40
    call.push_vec3({0.0f, 0.0f, heading_rad}); // +0x50
    call.push_i32(2);                  // +0x60 rotation order.
    call.push_u64(0u);
    call.push_u64(0u);
    call.push_bool(true);              // +0x78 enables standalone object creation.
    call.push_u64(0u);
    call.push_u64(0u);
    call.push_u64(0u);                 // No script cancellation token.
    call.push_u32(token);
    return call;
}

[[nodiscard]] bool submit_weapon_object_task(const natives::Invoker& inv, uint32_t key,
                                              vise::Vec3 pos, float heading_rad,
                                              AsyncEntityTask& out_task) noexcept;

// Submits PED::_CREATE_PED_OUTFIT_VARIANT (0x84FAC91ED5FE7B56, 14 cells) with the active script
// program's kPedTaskTypeHash token and pins the returned task handle. Never blocks.
[[nodiscard]] bool submit_ped_create_task(const natives::Invoker& inv,
                                          uint64_t model64,
                                          vise::Vec3 pos,
                                          float heading_rad,
                                          AsyncEntityTask& out_task,
                                          std::string* out_reason = nullptr) noexcept;

// Submits OBJECT::CREATE_OBJECT_NO_OFFSET (0xB5D931480F975EE7, 11 cells) with the active script
// program's kObjectTaskTypeHash token and pins the returned task handle. Never blocks.
[[nodiscard]] bool submit_object_create_task(const natives::Invoker& inv,
                                             uint64_t model64,
                                             vise::Vec3 pos,
                                             bool dynamic,
                                             bool force_object,
                                             uint32_t flags,
                                             AsyncEntityTask& out_task,
                                             std::string* out_reason = nullptr) noexcept;

// Fit selector passed in cell 7 of VI_GIVE_ITEM_TO_PED_ASYNC (0xF6B90B9A3B4F8493).
// Attribution (MIT License): ACDevkit/Kerosene (src/weapons.cpp, RVA 0x192DE36 / 0x5D193E1).
enum class GiveItemFit : uint64_t {
    Keep       = 0ULL,                        // Equip only if there is room in that carry class
    SwapDrop   = 1ULL | (1ULL << 32u),        // Pickup swap: drops replaced weapon on ground
    SwapRemove = 1ULL | (2ULL << 32u),        // Clean swap: removes replaced weapon instead of dropping
    Store      = 2ULL,                        // Store in inventory without equipping
};

// Submits VI_GIVE_ITEM_TO_PED_ASYNC (0xF6B90B9A3B4F8493, 10 cells) with kVehicleTaskTypeHash token
// and pins the returned task handle. Never blocks.
[[nodiscard]] bool submit_give_item_task(const natives::Invoker& inv,
                                         vise::NativeHandle ped,
                                         uint32_t item_hash,
                                         int count,
                                         AsyncEntityTask& out_task,
                                         std::string* out_reason = nullptr) noexcept;

[[nodiscard]] bool submit_give_item_task_ex(const natives::Invoker& inv,
                                            vise::NativeHandle ped,
                                            uint32_t item_hash,
                                            int count,
                                            GiveItemFit fit_mode,
                                            AsyncEntityTask& out_task,
                                            std::string* out_reason = nullptr) noexcept;

// Non-blocking per-tick poller for an active AsyncEntityTask.
// Returns:
//   0  -> still running, including a saturated task whose pin is still live
//   1  -> finished cleanly (task unpinned; out_handle populated for entity tasks)
//  -1  -> failed or refused after unpin (out_refused = true when the task reached a terminal error)
// A running task is never deactivated and its holder is never cleared until status >= 5 and unpin succeeds.
[[nodiscard]] int poll_async_entity_task(AsyncEntityTask& task,
                                         vise::NativeHandle& out_handle,
                                         bool& out_refused) noexcept;

// Moves a still-pinned task into a process-lifetime drain so its holder is not reused or freed.
// Unpinned tasks are cleared. Returns false only when the drain is full and the pin must stay put.
[[nodiscard]] bool retire_async_entity_task(AsyncEntityTask& task) noexcept;

// Polls retired tasks. Deletes an entity that resolves after cancel or timeout.
void poll_retired_async_tasks(const natives::Invoker& inv) noexcept;
[[nodiscard]] bool has_retired_async_tasks() noexcept;

// ---------------------------------------------------------------------------
// Story Character Inventory Wardrobe (Jason / Lucia)
// Attribution (MIT License): ACDevkit/Kerosene (src/wardrobe.cpp).
// ---------------------------------------------------------------------------
struct WardrobeOwnedItem {
    uint32_t item_hash = 0u;
    uint32_t slot_hash = 0u;
    bool worn = false;
    uint64_t guid[2]{};
};

struct PlayerWardrobeState {
    int32_t inventory_id = -1;
    uint32_t character_slot = 0u;
    uint64_t wardrobe_guid[2]{};
    bool is_male = true; // true = Jason, false = Lucia
    std::vector<WardrobeOwnedItem> items;

    [[nodiscard]] const WardrobeOwnedItem* find_owned(uint32_t item_hash) const noexcept {
        for (const auto& entry : items) {
            if (entry.item_hash == item_hash) {
                return &entry;
            }
        }
        return nullptr;
    }
};

enum class WardrobeEquipStatus : int {
    Failed = 0,
    EquippedImmediately = 1, // Owned -> _INVENTORY_EQUIP_ITEM_WITH_GUID executed immediately
    EnqueuedGiveItem = 2,    // Unowned -> out_give_task submitted; poll until done, then reload & equip
    NotWorn = 3,             // Unequip requested for an item not currently worn
};

// Resolves a Ped's PersChar info hash (kPersCharJason / kPersCharLucia / 0).
// A ped is a story protagonist only when PERSCHAR_GET_INDEX_FROM_PED yields Jason/Lucia
// or GET_ENTITY_MODEL is player_lucia / player_jason. Never falls back to the player slot.
[[nodiscard]] uint32_t resolve_ped_perschar_hash(const natives::Invoker& inv,
                                                 vise::NativeHandle ped) noexcept;

// Reads Jason's (want_male == 1), Lucia's (want_male == 0), or the active protagonist's (want_male < 0)
// live inventory wardrobe tree (owned items, worn flags, and 16-byte GUIDs). Offline-safe.
[[nodiscard]] bool load_player_wardrobe(const natives::Invoker& inv,
                                        vise::NativeHandle ped,
                                        PlayerWardrobeState& out_state,
                                        int want_male = -1) noexcept;

// Low-level wrapper around _INVENTORY_EQUIP_ITEM_WITH_GUID (0x7AD89F2F8CBCEE1D).
[[nodiscard]] int32_t set_wardrobe_guid_equipped(const natives::Invoker& inv,
                                                 int32_t inventory_id,
                                                 const uint64_t guid[2],
                                                 bool equip_on,
                                                 uint32_t reason = 0u) noexcept;

// Unequips worn inventory rows whose catalog category matches `tag_hash`.
// When clear_story_overrides is true, also clears PERSCHAR / preset outfit overrides.
// Returns true iff at least one item was unequipped or a story preset override was cleared.
[[nodiscard]] bool strip_wardrobe_inventory_slot(const natives::Invoker& inv,
                                                 vise::NativeHandle ped,
                                                 const PlayerWardrobeState& state,
                                                 uint32_t tag_hash,
                                                 size_t* out_unequipped = nullptr,
                                                 bool* out_cleared_preset = nullptr,
                                                 bool clear_story_overrides = true) noexcept;

// Live outfit-collection strip (Lucia, Jason, and morphed NPCs). Copies the ped into a
// collection, removes matching MetaPed items, then commits an outfit request
// (FILL_OUTFIT_COLLECTION_WITH_FILTER -> collection+0x7C/+0x7D). The collection is
// LEFT LIVE when `request_pending` is set. Caller must poll HAS_OUTFIT_REQUEST_LOADED,
// APPLY_OUTFIT_REQUEST_TO_PED, then RELEASE_OUTFIT_COLLECTION. Releasing on the same
// tick as the commit cancels the request (0x027724C0 zeroes +0x7C).
struct OutfitSlotStripResult {
    bool ped_is_protag = false;
    bool collection_ready = false;
    bool applied = false;
    bool request_pending = false;
    bool knocked_props = false;
    uint32_t inspected = 0u;
    uint32_t removed = 0u;
    uint32_t collection = 0xFFFFFFFFu;
    uint64_t request_lo = 0u;
    uint32_t request_hi = 0u;
    uint32_t distinct_slot_count = 0u;
    uint32_t distinct_slots[8]{};
};

[[nodiscard]] OutfitSlotStripResult strip_ped_outfit_slot(const natives::Invoker& inv,
                                                         vise::NativeHandle ped,
                                                         uint32_t menu_tag_hash) noexcept;

// Reads the live outfit item hashes currently worn by `ped` from g_OutfitCollectionPool
// via COPY_PED_OUTFIT_TO_COLLECTION without mutating the ped. Returns false offline or if
// the collection pool cannot be inspected.
[[nodiscard]] bool read_live_ped_outfit_items(const natives::Invoker& inv,
                                              vise::NativeHandle ped,
                                              std::vector<uint32_t>& out_items);

// Clears PERSCHAR / preset outfit overrides for a story protagonist so live wardrobe
// changes are not overwritten by story mission outfits.
[[nodiscard]] bool clear_story_outfit_overrides(const natives::Invoker& inv,
                                                vise::NativeHandle ped,
                                                uint32_t char_hash) noexcept;

// Removes the given 1.0.2.1 MetaPed category hashes directly from a live ped via
// 0x027AB720 (flags=0x1D), prologue-verified and SEH-guarded (MIT credit: ACDevkit/Kerosene).
[[nodiscard]] bool remove_ped_metaped_categories(const natives::Invoker& inv,
                                                 vise::NativeHandle ped,
                                                 const uint32_t* categories,
                                                 size_t count,
                                                 std::string* out_reason = nullptr) noexcept;

// Dresses a live ped in place using the game's 1.0.2.1 look-inventory pipeline
// (0x01AD8D40 -> 0x01AD8A60 -> 0x02772770 -> 0x027993D0 with game completion 0x0384FD20),
// prologue-verified and SEH-guarded (MIT credit: ACDevkit/Kerosene).
// Works for clothing, outfits, hair, hair colors, and cosmetics without despawning the ped
// or waiting on inventory item grants.
[[nodiscard]] bool dress_ped_live_items(const natives::Invoker& inv,
                                        vise::NativeHandle ped,
                                        const uint32_t* item_hashes,
                                        size_t count,
                                        std::string* out_reason = nullptr,
                                        uint32_t* out_last_fill_rc = nullptr) noexcept;

// Equips or unequips a wardrobe item by hash for the character represented by `state`.
// - equip_on == true & owned  -> unequips worn items in the same catalog category, equips item immediately.
// - equip_on == true & !owned -> calls submit_give_item_task(..., out_give_task) and returns EnqueuedGiveItem.
// - equip_on == false         -> unequips item if currently worn (else returns NotWorn).
[[nodiscard]] WardrobeEquipStatus equip_wardrobe_inventory_item(
    const natives::Invoker& inv,
    vise::NativeHandle ped,
    const PlayerWardrobeState& state,
    uint32_t item_hash,
    bool equip_on,
    AsyncEntityTask& out_give_task,
    std::string* out_reason = nullptr) noexcept;

// Live g_RawPedPool (0x0ABB6918) snapshot/diff for PED::_CREATE_PED_OUTFIT -> PLAYER::_CHANGE_PLAYER_TO_PED.
struct PedPoolSnapshot {
    uintptr_t storage = 0;
    uint32_t stride = 0;
    uint32_t capacity = 0;
    uintptr_t slots = 0;
    uint32_t mask = 0;
    std::vector<uint32_t> states;
};

[[nodiscard]] bool snapshot_ped_pool(PedPoolSnapshot& out) noexcept;

// Compares current ped pool against `before` and returns:
//   -1 if pool moved/invalid, 0 if still pending, 1 if unique match found, 2 if ambiguous.
[[nodiscard]] int find_spawned_ped(const natives::Invoker& inv,
                                   const PedPoolSnapshot& before,
                                   uint64_t model_hash,
                                   vise::Vec3 target_pos,
                                   vise::NativeHandle& out_ped) noexcept;

// SEH-guarded walk of g_RawPedPool (0x0ABB6918) returning nearby NPCs (excluding player_ped) sorted by distance.
[[nodiscard]] std::vector<NearbyPedEntry> find_nearby_peds(const natives::Invoker& inv,
                                                           vise::NativeHandle player_ped,
                                                           vise::Vec3 player_pos,
                                                           float max_distance = 120.0f,
                                                           size_t max_results = 32u) noexcept;

// Resolves ped bodyType (0 if *(u32*)(modelInfo+0x264) == 0xF6A70676 else 1).
[[nodiscard]] bool read_ped_body_type(vise::NativeHandle ped, uint32_t& out_body_type) noexcept;

// SEH-guarded walk of COutfitManager::g_PresetOutfitCatalog (0x0AB567B8 / 0x0AB567C0).
[[nodiscard]] std::vector<LiveOutfitPresetEntry> enumerate_loaded_outfit_presets(size_t max_entries = 256u) noexcept;

// SEH-guarded walk of COutfitManager::g_OutfitItemCatalogs (0x0AB566C0) & g_OutfitKitCatalogs (0x0AB56730).
[[nodiscard]] std::vector<LiveWardrobeItemEntry> enumerate_loaded_outfit_items(uint32_t body_type,
                                                                               bool include_kits = true,
                                                                               size_t max_entries = 512u) noexcept;

// ---------------------------------------------------------------------------
// 1.0.2.1 Engine-Native First-Person Camera View Mode Controller
// Attribution (MIT License): ACDevkit/Kerosene (src/firstperson.cpp) &
// ChuangHoward902/first-person-native.
// Verifies PE64 build stamp, image size, 3 byte signatures, and camera vtable
// slot 5 before touching any code; all memory access is SEH-guarded and
// restores both the view-mode request (+0xA8) and call site on OFF / unload.
// ---------------------------------------------------------------------------
[[nodiscard]] bool firstperson_native_supported(std::string* out_why = nullptr) noexcept;
void firstperson_native_tick(bool want_on, bool paused, double now_seconds) noexcept;
// True while an off-tick still has a hook, an applied mode, or a restore to finish.
// A leftover component pointer is not work.
[[nodiscard]] bool firstperson_native_busy() noexcept;
void firstperson_native_shutdown() noexcept;
[[nodiscard]] int firstperson_native_mode() noexcept;
[[nodiscard]] const char* firstperson_native_status(bool want_on,
                                                    bool paused_freecam,
                                                    bool paused_vehicle) noexcept;

} // namespace vise_menu::scarlett
