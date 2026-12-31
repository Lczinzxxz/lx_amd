#pragma once
// Custom Full Kits for the game's vehicle mod shops.
//
// VISE::_VEHICLE_KIT_ADD(kit_hash, model words, shop_types u32*, shop_count,
//                        name words, description words, parts u32*,
//                        part_count) -> i32
//     Sells the kit `kit_hash` (a new hash, the mod's choice) for the vehicle
//     `model` ("emerus") at the shops of all `shop_types` (1 to 48 indices, as
//     in the filter of _GET_MOD_ITEMS_FOR_SLOT), under the name `name`, holding
//     `parts` (1 to 256 mod item hashes; ones the game doesn't have, and kits
//     added with this native, are left out and logged). `description` may be
//     null or empty: the kit then has the one of the kit it is a copy of.
//     The texts are up to 255 bytes. Adding a kit again replaces it.
//     1 = on sale, negative = refused: -1 not ready or the tables are not
//     loaded yet (try again later), -2 no such vehicle, -3 one of the shops has
//     no kit for that vehicle to take as a template, -4 none of the parts can
//     be used, -5 no memory, -6 the game has an item of that hash, -7 no
//     purchase item, -8 no price, -9 faulted (kits are off).
//
// A kit is a copy of one the first shop sells for the same vehicle, with its
// own key, shops, parts and purchase item. Stock entries are never changed; the
// item catalog and the vehicle's list are replaced by copies with one more
// entry.
//
#include <vise.h>
#include <vise/native_registry.hpp>

#include <cstddef>
#include <cstdint>
#include <span>
#include <vector>

namespace vise::core {

inline constexpr uint32_t kVehicleKitSlot = 0x9BBFB64Cu; // joaat("body_kit")
inline constexpr uint32_t kVehicleKitMaxParts = 256u;
inline constexpr uint32_t kVehicleKitMaxShopType = 48u;

struct VehicleKitTables {
    uint8_t* database = nullptr; // what catalog offsets are relative to
    uint8_t* items = nullptr;    // the item catalog
    uint8_t* vehicles = nullptr; // the vehicle catalog
};

using VehicleKitAllocFn = void* (*)(void* user, std::size_t size) noexcept;

struct VehicleKitMemory {
    VehicleKitAllocFn arrays = nullptr; // the game's allocator: it may grow and free these
    VehicleKitAllocFn kits = nullptr;   // must lie within 4 GiB above the database
    void* user = nullptr;
};

struct VehicleKit {
    uint32_t key = 0;
    uint32_t vehicle = 0;  // joaat("<model>_base_spec")
    uint32_t purchase = 0; // its purchase item
    std::vector<uint32_t> shops; // shop type indices; it is a copy of a kit of the first
    std::vector<uint32_t> parts;
};

enum class VehicleKitStatus : int32_t {
    ok = 1,
    not_ready = -1,
    no_vehicle = -2,
    no_template = -3,
    no_parts = -4,
    no_memory = -5,
    taken = -6,
};

// The functions below read and write game memory: call them on the script
// thread, inside a fault guard. None of them throws.

// The purchase item of the kit `kit` would be a copy of.
VehicleKitStatus vehicle_kit_template(const VehicleKitTables& tables, const VehicleKit& kit,
                                      uint32_t& purchase) noexcept;
// Whether the game's catalog has an item of this key.
bool vehicle_kit_item_exists(const VehicleKitTables& tables, uint32_t key) noexcept;
// What the game sells the mod item as, 0 if nothing.
uint32_t vehicle_kit_item_purchase(const VehicleKitTables& tables, uint32_t key) noexcept;
// Moves parts the game doesn't have, and those that are one of `kits`, to
// `left_out`, which has room for all. The game follows a kit's parts with no end
// if the kit is among them, or in one of them.
void check_vehicle_kit_parts(const VehicleKitTables& tables, VehicleKit& kit, std::span<const uint32_t> kits,
                             std::vector<uint32_t>& left_out) noexcept;
// Puts whichever is missing of the kit's item and its place in the vehicle's
// list, and a new item in place of one with other parts or shops; ok when there
// is nothing to do. Every part must exist. If it can't, all stays as it was.
VehicleKitStatus put_vehicle_kit(const VehicleKitTables& tables, const VehicleKitMemory& memory,
                                 const VehicleKit& kit) noexcept;
struct VehicleKitPut {
    const VehicleKit* kit = nullptr;
    const VehicleKit* from = nullptr; // what the kit was, if its purchase item changes
    VehicleKitStatus status = VehicleKitStatus::not_ready;
    const uint8_t* old = nullptr;  // for put_vehicle_kits() itself: the item there was
    const uint8_t* item = nullptr; // and the one there is
};
// The same for several (sorted by key, each key once), with one copy of the
// item catalog's array for all of them.
void put_vehicle_kits(const VehicleKitTables& tables, const VehicleKitMemory& memory,
                      std::span<VehicleKitPut> puts) noexcept;
// Takes both out again, unless the item is another's.
void remove_vehicle_kit(const VehicleKitTables& tables, const VehicleKit& kit) noexcept;

using VehicleKitsThreadReady = bool (*)() noexcept;
using VehicleKitsLog = void (*)(bool warn, const char* line);

// Needs the item natives (register_native_items, register_native_store).
vise_status_t register_vehicle_kits(NativeRegistry& registry, uintptr_t image_base, uint32_t image_size,
                                    VehicleKitsThreadReady thread_ready, VehicleKitsLog log) noexcept;
// Call on the game script thread each tick; at most once a second it puts back
// kits the game dropped by loading its tables again.
void keep_vehicle_kits() noexcept;
void shutdown_vehicle_kits() noexcept;

} // namespace vise::core
