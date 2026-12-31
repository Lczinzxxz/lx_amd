#include <vise/vehicle_kits.hpp>

#include <vise/vehicle_mod_shop.hpp>

#include <algorithm>
#include <array>
#include <atomic>
#include <cstring>
#include <limits>

namespace vise::core {
namespace {

constexpr uint32_t component_children = 0x1Bu; // lists a kit's parts

constexpr std::size_t item_size = 0x80u;
constexpr std::size_t record_size = 0x48u;
constexpr std::size_t component_size = 0x40u;
constexpr std::size_t children_size = 0x20u;

constexpr std::size_t item_component_count = 0x2Cu;
constexpr std::size_t item_components = 0x30u;
constexpr std::size_t item_component_types = 0x50u;
constexpr std::size_t item_first_component = 0x70u; // u8, and the types' at +0x71

constexpr std::size_t record_key = 0x08u;
constexpr std::size_t record_purchase = 0x10u;
constexpr std::size_t record_shops = 0x40u;

constexpr std::size_t component_object = 0x10u;
constexpr std::size_t children_capacity = 0x10u;
constexpr std::size_t children_count = 0x14u;
constexpr std::size_t children_keys = 0x18u;

constexpr std::size_t vehicle_item_capacity = 0x68u;
constexpr std::size_t vehicle_item_count = 0x6Cu;
constexpr std::size_t vehicle_items = 0x70u;
constexpr uint32_t max_vehicle_items = 4096u;

template <typename T>
T rd(const uint8_t* p) noexcept
{
    T value{};
    std::memcpy(&value, p, sizeof(T));
    return value;
}

template <typename T>
void wr(uint8_t* p, T value) noexcept
{
    std::memcpy(p, &value, sizeof(T));
}

// Other threads read the tables: each field changes at once, in this order.
template <typename T>
void publish(uint8_t* p, T value) noexcept
{
    std::atomic_ref<T>(*reinterpret_cast<T*>(p)).store(value, std::memory_order_release);
}

bool sane(const void* p, std::size_t align = 8u) noexcept
{
    const auto address = reinterpret_cast<uintptr_t>(p);
    return address >= 0x10000u && address < 0x00007FFFFFFF0000ull && address % align == 0u;
}

// A catalog that can be searched and added to: sorted, with nothing waiting to
// be sorted in.
bool usable(const uint8_t* catalog) noexcept
{
    if (!sane(catalog) || catalog[kCatalogSortedOffset] != 1u || catalog[kCatalogDirtyOffset] == 1u)
        return false;
    const auto count = rd<uint32_t>(catalog + kCatalogCountOffset);
    return count != 0u && count <= rd<uint32_t>(catalog + kCatalogCapacityOffset) &&
           count < kModKitMaxCatalogEntries && sane(rd<uint8_t*>(catalog + kCatalogOffsetsOffset), 4u);
}

bool usable(const VehicleKitTables& tables) noexcept
{
    return sane(tables.database) && usable(tables.items) && usable(tables.vehicles);
}

uint32_t key_of(const VehicleKitTables& tables, const uint8_t* offsets, uint32_t index) noexcept
{
    return rd<uint32_t>(tables.database + rd<uint32_t>(offsets + index * 4u) + kCatalogEntryKeyOffset);
}

// Where `key` is in the catalog, or belongs.
uint32_t position(const VehicleKitTables& tables, const uint8_t* catalog, uint32_t key) noexcept
{
    const auto* offsets = rd<uint8_t*>(catalog + kCatalogOffsetsOffset);
    uint32_t low = 0u;
    uint32_t high = rd<uint32_t>(catalog + kCatalogCountOffset);
    while (low < high) {
        const uint32_t middle = low + (high - low) / 2u;
        if (key_of(tables, offsets, middle) < key)
            low = middle + 1u;
        else
            high = middle;
    }
    return low;
}

uint8_t* find(const VehicleKitTables& tables, const uint8_t* catalog, uint32_t key) noexcept
{
    const uint32_t at = position(tables, catalog, key);
    const auto* offsets = rd<uint8_t*>(catalog + kCatalogOffsetsOffset);
    if (at >= rd<uint32_t>(catalog + kCatalogCountOffset) || key_of(tables, offsets, at) != key)
        return nullptr;
    uint8_t* entry = tables.database + rd<uint32_t>(offsets + at * 4u);
    return entry[kCatalogEntryValidOffset] == 1u ? entry : nullptr;
}

struct ItemList {
    uint8_t* items = nullptr;
    uint32_t count = 0;
    bool valid = false;
};

ItemList items_of(const uint8_t* vehicle) noexcept
{
    ItemList list{rd<uint8_t*>(vehicle + vehicle_items), rd<uint32_t>(vehicle + vehicle_item_count)};
    list.valid = list.count <= rd<uint32_t>(vehicle + vehicle_item_capacity) &&
                 list.count < max_vehicle_items && (list.count == 0u || sane(list.items));
    return list;
}

// The object that lists an item's parts, if the item has that component only.
const uint8_t* children_of(const uint8_t* item) noexcept
{
    if (rd<uint32_t>(item + item_component_count) != 1u || rd<uint16_t>(item + item_first_component) != 0u)
        return nullptr;
    const auto* components = rd<uint8_t*>(item + item_components);
    const auto* types = rd<uint8_t*>(item + item_component_types);
    if (!sane(components) || !sane(types, 4u) || rd<uint32_t>(types) != component_children)
        return nullptr;
    const auto* component = rd<uint8_t*>(components);
    if (!sane(component))
        return nullptr;
    const auto* object = rd<uint8_t*>(component + component_object);
    return sane(object) ? object : nullptr;
}

const uint8_t* find_template_at(const uint8_t* vehicle, uint32_t shop, uint32_t not_this) noexcept
{
    const ItemList list = items_of(vehicle);
    for (uint32_t i = 0u; list.valid && i < list.count; ++i) {
        const auto* item = rd<uint8_t*>(list.items + i * 8u);
        if (!sane(item) || item[kModItemValidOffset] != 1u || rd<uint32_t>(item + kModItemHashOffset) == not_this)
            continue;
        const auto* record = rd<uint8_t*>(item + kModItemMetaOffset);
        if (sane(record) && rd<uint32_t>(record + kModItemMetaSlotOffset) == kVehicleKitSlot &&
            (record[record_shops + shop / 8u] >> (shop % 8u) & 1u) != 0u &&
            rd<uint32_t>(record + record_purchase) != 0u && children_of(item))
            return item;
    }
    return nullptr;
}

// The first shop's, if all of the shops have one.
const uint8_t* find_template(const uint8_t* vehicle, const VehicleKit& kit) noexcept
{
    const uint8_t* first = nullptr;
    for (const uint32_t shop : kit.shops) {
        const uint8_t* item = find_template_at(vehicle, shop, kit.key);
        if (!item)
            return nullptr;
        first = first ? first : item;
    }
    return first;
}

using ShopBits = std::array<uint8_t, kVehicleKitMaxShopType / 8u>;
ShopBits shop_bits(const VehicleKit& kit) noexcept
{
    ShopBits bits{};
    for (const uint32_t shop : kit.shops)
        bits[shop / 8u] |= static_cast<uint8_t>(1u << (shop % 8u));
    return bits;
}

// Whether the catalog's offsets can point at all of the block.
bool in_reach(const uint8_t* database, const uint8_t* block, std::size_t size) noexcept
{
    return sane(block) && block > database &&
           static_cast<uint64_t>(block - database) + size <= std::numeric_limits<uint32_t>::max();
}

// Writes the kit's item and all it points to into one block. Null when there
// is no memory within reach of the catalog's offsets.
uint8_t* build(const VehicleKitTables& tables, const VehicleKitMemory& memory, const VehicleKit& kit,
               const uint8_t* model) noexcept
{
    constexpr std::size_t record_at = item_size;
    constexpr std::size_t component_at = record_at + record_size;
    constexpr std::size_t object_at = component_at + component_size;
    constexpr std::size_t components_at = object_at + children_size;
    constexpr std::size_t types_at = components_at + 8u;
    constexpr std::size_t parts_at = types_at + 8u;
    const std::size_t size = parts_at + kit.parts.size() * 4u;

    auto* block = static_cast<uint8_t*>(memory.kits(memory.user, size));
    if (!in_reach(tables.database, block, size))
        return nullptr;

    const uint8_t* object = children_of(model);
    std::memcpy(block, model, item_size);
    std::memcpy(block + record_at, rd<uint8_t*>(model + kModItemMetaOffset), record_size);
    std::memcpy(block + component_at, rd<uint8_t*>(rd<uint8_t*>(model + item_components)), component_size);
    std::memcpy(block + object_at, object, children_size);

    wr(block + kModItemMetaOffset, block + record_at);
    wr(block + kModItemHashOffset, kit.key);
    wr(block + item_components, block + components_at);
    wr(block + item_component_types, block + types_at);

    wr(block + record_at + record_key, kit.key);
    wr(block + record_at + record_purchase, kit.purchase);
    wr(block + record_at + record_shops, shop_bits(kit));

    wr(block + component_at + component_object, block + object_at);
    const auto count = static_cast<uint32_t>(kit.parts.size());
    wr(block + object_at + children_capacity, count);
    wr(block + object_at + children_count, count);
    wr(block + object_at + children_keys, block + parts_at);

    wr(block + components_at, block + component_at);
    wr(block + types_at, static_cast<uint64_t>(component_children));
    std::memcpy(block + parts_at, kit.parts.data(), kit.parts.size() * 4u);
    return block;
}

// Gives a {u32 capacity, u32 count, pointer} header a longer array. The old one
// is not freed: the game may be reading it.
void replace_array(uint8_t* header, uint8_t* array, uint32_t count) noexcept
{
    // Readers take the count first, then the pointer: they never see more
    // elements than the array has.
    publish(header + 8u, array);
    publish(header, count);
    publish(header + 4u, count);
}

// Puts the items of kits that had none in the catalog.
bool insert_items(const VehicleKitTables& tables, const VehicleKitMemory& memory,
                  std::span<const VehicleKitPut> puts, uint32_t added) noexcept
{
    uint8_t* header = tables.items + kCatalogCapacityOffset;
    const auto* old = rd<uint8_t*>(header + 8u);
    const auto count = rd<uint32_t>(header + 4u);
    auto* fresh = static_cast<uint8_t*>(memory.arrays(memory.user, (count + added) * std::size_t{4u}));
    if (!sane(fresh, 4u))
        return false;
    uint32_t from = 0u;
    uint8_t* to = fresh;
    const auto copy_up_to = [&](uint32_t end) {
        const std::size_t size = (end - from) * std::size_t{4u};
        std::memcpy(to, old + from * std::size_t{4u}, size);
        to += size;
        from = end;
    };
    for (const VehicleKitPut& put : puts) {
        if (put.status != VehicleKitStatus::ok || put.old)
            continue;
        copy_up_to(position(tables, tables.items, put.kit->key));
        wr(to, static_cast<uint32_t>(put.item - tables.database));
        to += 4u;
    }
    copy_up_to(count);
    replace_array(header, fresh, count + added);
    return true;
}

// Takes the T at `at` out of the array itself, whoever made it. A reader sees
// only whole elements, but one lookup may miss an element as it moves.
template <typename T>
void erase(uint8_t* header, uint32_t at) noexcept
{
    auto* array = rd<uint8_t*>(header + 8u);
    const auto count = rd<uint32_t>(header + 4u);
    for (std::size_t i = at; i + 1u < count; ++i)
        publish(array + i * sizeof(T), rd<T>(array + (i + 1u) * sizeof(T)));
    publish(header + 4u, count - 1u);
}

bool has_parts_and_shops(const uint8_t* item, const VehicleKit& kit) noexcept
{
    const uint8_t* object = children_of(item);
    return object && rd<uint32_t>(object + children_count) == kit.parts.size() &&
           std::memcmp(rd<uint8_t*>(object + children_keys), kit.parts.data(), kit.parts.size() * 4u) == 0 &&
           rd<ShopBits>(rd<uint8_t*>(item + kModItemMetaOffset) + record_shops) == shop_bits(kit);
}

// The index of `item` in the vehicle's list, or the list's length.
uint32_t index_in(const ItemList& list, const uint8_t* item) noexcept
{
    uint32_t i = 0u;
    while (i < list.count && rd<uint8_t*>(list.items + i * 8u) != item)
        ++i;
    return i;
}

// Takes the item off the vehicle's list.
void unlist(const VehicleKitTables& tables, uint32_t vehicle_key, const uint8_t* item) noexcept
{
    uint8_t* vehicle = find(tables, tables.vehicles, vehicle_key);
    if (!vehicle)
        return;
    const ItemList list = items_of(vehicle);
    const uint32_t at = list.valid ? index_in(list, item) : list.count;
    if (at != list.count)
        erase<uint64_t>(vehicle + vehicle_item_capacity, at);
}

// Has the catalog give `item` for a key it has already.
void set_item(const VehicleKitTables& tables, uint32_t key, const uint8_t* item) noexcept
{
    publish(rd<uint8_t*>(tables.items + kCatalogOffsetsOffset) + position(tables, tables.items, key) * 4u,
            static_cast<uint32_t>(item - tables.database));
}

// Makes the kit's item if it is missing, has other parts or shops, or moves. A
// new one is not in the catalog yet.
VehicleKitStatus make_item(const VehicleKitTables& tables, const VehicleKitMemory& memory,
                           VehicleKitPut& put) noexcept
{
    const VehicleKit& kit = *put.kit;
    if (kit.parts.empty())
        return VehicleKitStatus::no_parts;
    const uint8_t* vehicle = find(tables, tables.vehicles, kit.vehicle);
    if (!vehicle || !items_of(vehicle).valid)
        return VehicleKitStatus::no_vehicle;
    put.item = put.old = find(tables, tables.items, kit.key);
    if (put.old) {
        const uint32_t purchase = vehicle_kit_item_purchase(tables, kit.key);
        if (purchase != kit.purchase && (!put.from || purchase != put.from->purchase))
            return VehicleKitStatus::taken;
        if (purchase == kit.purchase && has_parts_and_shops(put.old, kit))
            return VehicleKitStatus::ok;
    }
    const uint8_t* model = find_template(vehicle, kit);
    if (!model)
        return VehicleKitStatus::no_template;
    put.item = build(tables, memory, kit, model);
    if (!put.item)
        return VehicleKitStatus::no_memory;
    if (put.old)
        set_item(tables, kit.key, put.item);
    return VehicleKitStatus::ok;
}

// Puts the item in the vehicle's list, in place of the old one if that is there.
VehicleKitStatus list_item(const VehicleKitTables& tables, const VehicleKitMemory& memory,
                           const VehicleKitPut& put) noexcept
{
    uint8_t* vehicle = find(tables, tables.vehicles, put.kit->vehicle);
    const ItemList list = items_of(vehicle);
    if (index_in(list, put.item) != list.count)
        return VehicleKitStatus::ok;
    const uint32_t at = put.old ? index_in(list, put.old) : list.count;
    if (at != list.count) {
        publish(list.items + at * 8u, put.item);
        return VehicleKitStatus::ok;
    }
    auto* fresh = static_cast<uint8_t*>(memory.arrays(memory.user, (list.count + 1u) * std::size_t{8u}));
    if (!sane(fresh))
        return VehicleKitStatus::no_memory;
    if (list.count != 0u)
        std::memcpy(fresh, list.items, list.count * std::size_t{8u});
    wr(fresh + list.count * std::size_t{8u}, put.item);
    replace_array(vehicle + vehicle_item_capacity, fresh, list.count + 1u);
    return VehicleKitStatus::ok;
}

} // namespace

VehicleKitStatus vehicle_kit_template(const VehicleKitTables& tables, const VehicleKit& kit,
                                      uint32_t& purchase) noexcept
{
    if (!usable(tables))
        return VehicleKitStatus::not_ready;
    const uint8_t* vehicle = find(tables, tables.vehicles, kit.vehicle);
    if (!vehicle)
        return VehicleKitStatus::no_vehicle;
    const uint8_t* model = find_template(vehicle, kit);
    if (!model)
        return VehicleKitStatus::no_template;
    purchase = rd<uint32_t>(rd<uint8_t*>(model + kModItemMetaOffset) + record_purchase);
    return VehicleKitStatus::ok;
}

bool vehicle_kit_item_exists(const VehicleKitTables& tables, uint32_t key) noexcept
{
    return usable(tables) && find(tables, tables.items, key) != nullptr;
}

uint32_t vehicle_kit_item_purchase(const VehicleKitTables& tables, uint32_t key) noexcept
{
    const uint8_t* item = usable(tables) ? find(tables, tables.items, key) : nullptr;
    const auto* record = item ? rd<uint8_t*>(item + kModItemMetaOffset) : nullptr;
    return sane(record) ? rd<uint32_t>(record + record_purchase) : 0u;
}

void check_vehicle_kit_parts(const VehicleKitTables& tables, VehicleKit& kit, std::span<const uint32_t> kits,
                             std::vector<uint32_t>& left_out) noexcept
{
    std::size_t kept = 0u;
    for (const uint32_t part : kit.parts) {
        if (vehicle_kit_item_exists(tables, part) && std::find(kits.begin(), kits.end(), part) == kits.end())
            kit.parts[kept++] = part;
        else
            left_out.push_back(part);
    }
    kit.parts.resize(kept);
}

VehicleKitStatus put_vehicle_kit(const VehicleKitTables& tables, const VehicleKitMemory& memory,
                                 const VehicleKit& kit) noexcept
{
    VehicleKitPut put{&kit};
    put_vehicle_kits(tables, memory, {&put, 1u});
    return put.status;
}

void put_vehicle_kits(const VehicleKitTables& tables, const VehicleKitMemory& memory,
                      std::span<VehicleKitPut> puts) noexcept
{
    const bool can_put = usable(tables);
    uint32_t added = 0u;
    for (VehicleKitPut& put : puts) {
        put.status = can_put ? make_item(tables, memory, put) : VehicleKitStatus::not_ready;
        added += put.status == VehicleKitStatus::ok && !put.old ? 1u : 0u;
    }
    const bool inserted = added == 0u || insert_items(tables, memory, puts, added);
    for (VehicleKitPut& put : puts) {
        if (put.status != VehicleKitStatus::ok)
            continue;
        put.status = inserted || put.old ? list_item(tables, memory, put) : VehicleKitStatus::no_memory;
        if (put.status == VehicleKitStatus::ok) {
            if (put.old && put.from && put.from->vehicle != put.kit->vehicle)
                unlist(tables, put.from->vehicle, put.old);
        } else if (put.old) {
            set_item(tables, put.kit->key, put.old);
        } else if (inserted) {
            erase<uint32_t>(tables.items + kCatalogCapacityOffset, position(tables, tables.items, put.kit->key));
        }
    }
}

void remove_vehicle_kit(const VehicleKitTables& tables, const VehicleKit& kit) noexcept
{
    if (!usable(tables))
        return;
    const uint8_t* item = find(tables, tables.items, kit.key);
    if (!item || vehicle_kit_item_purchase(tables, kit.key) != kit.purchase)
        return;
    unlist(tables, kit.vehicle, item);
    erase<uint32_t>(tables.items + kCatalogCapacityOffset, position(tables, tables.items, kit.key));
}

} // namespace vise::core

// ---- the live game ----------------------------------------------------------

#if (defined(_WIN32) && defined(_MSC_VER) && defined(_M_X64)) || defined(PENGVIN_NATIVE)
#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/native_items.hpp>
#include <vise/native_store.hpp>
#include "hook_memory.hpp"
#include "native_clothing_memory.hpp"

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#undef exception_code
#else
#include <chrono>
#include <sys/mman.h>
#endif

#include <cstdarg>
#include <cstdio>
#include <string>
#include <utility>

namespace vise::core {
namespace {

inline uint64_t kits_now_ms() noexcept
{
#ifdef _WIN32
    return ::GetTickCount64();
#else
    return static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
        std::chrono::steady_clock::now().time_since_epoch()).count());
#endif
}

// The code whose reading of the tables this file relies on.
constexpr uintptr_t children_rva = 0x04AAC270u; // _GET_VEHICLE_CHILD_MOD_ITEMS: finds an item and lists its parts
constexpr std::array<uint8_t, 11> children_bytes{0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x60};
constexpr uintptr_t game_alloc_rva = 0x04D9C140u; // (align, size)
constexpr std::array<uint8_t, 10> game_alloc_bytes{0x48, 0x89, 0xC8, 0x48, 0x89, 0xD1, 0x48, 0x89, 0xC2, 0xE9};
using GameAllocFn = void* (VISE_GAME_CALL *)(uint64_t align, uint64_t size);

constexpr std::size_t max_kits = 1024u;
constexpr std::size_t pool_size = 1u << 20u;

struct Listed {
    VehicleKit kit;
    std::string name;
    std::string description; // empty = that of the kit it is a copy of
    uint32_t template_purchase = 0u;
    bool reported = false; // that it could not be put back
    bool retell = false;   // the shop may show the texts of a change that failed
};

struct State {
    uintptr_t base = 0u;
    VehicleKitsThreadReady thread_ready = nullptr;
    VehicleKitsLog log = nullptr;
    bool disabled = false;
    bool stopping = false;
    std::vector<Listed> kits; // sorted by key
    uint64_t last_keep_ms = 0u;
    const char* waiting_for = nullptr;
    // Memory within reach of the catalog's offsets. Never freed: the game may
    // still be reading a kit after it was taken out.
    uint8_t* pool = nullptr;
    std::size_t pool_used = 0u;
    bool pool_tried = false;
    uint8_t* catalog_copy = nullptr; // our latest array of the item catalog
};

State* g_state = nullptr; // script thread only

void logf(bool warn, const char* fmt, ...) noexcept
{
    if (!g_state || !g_state->log)
        return;
    char line[320];
    va_list ap;
    va_start(ap, fmt);
    std::vsnprintf(line, sizeof(line), fmt, ap);
    va_end(ap);
    try { g_state->log(warn, line); } catch (...) {}
}

bool ready() noexcept
{
    return g_state && !g_state->disabled && !g_state->stopping && g_state->thread_ready &&
           g_state->thread_ready();
}

VehicleKitTables live_tables() noexcept
{
    const auto global = [](uint32_t rva) {
        return rd<uint8_t*>(reinterpret_cast<const uint8_t*>(g_state->base + rva));
    };
    return {global(kItemDatabaseBaseRva), global(kModItemCatalogRva), global(kModKitCatalogRva)};
}

void* game_memory(void*, std::size_t size) noexcept
{
    return reinterpret_cast<GameAllocFn>(g_state->base + game_alloc_rva)(16u, size);
}

void* kit_memory(void* user, std::size_t size) noexcept
{
    State& s = *g_state;
    if (!s.pool_tried) {
        s.pool_tried = true;
        // Offsets reach 4 GiB up from the database: 2 GiB either side of its middle.
        const auto database = reinterpret_cast<uintptr_t>(live_tables().database);
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
        s.pool = static_cast<uint8_t*>(hook_memory::alloc_near(database + 0x80000000u, pool_size));
#elif defined(_WIN32)
        if (database != 0u) {
            constexpr uintptr_t kStep = 0x01000000u; // 16 MiB steps inside [database, database + 4 GiB)
            for (uintptr_t off = kStep; off + pool_size < 0x100000000ull; off += kStep) {
                void* hint = reinterpret_cast<void*>((database + off) & ~uintptr_t{0xFFFFull});
                void* mapped = ::VirtualAlloc(hint, pool_size, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
                if (!mapped)
                    continue;
                if (in_reach(reinterpret_cast<const uint8_t*>(database), static_cast<const uint8_t*>(mapped), pool_size)) {
                    s.pool = static_cast<uint8_t*>(mapped);
                    break;
                }
                ::VirtualFree(mapped, 0u, MEM_RELEASE);
            }
        }
#else
        if (database != 0u) {
            constexpr uintptr_t kStep = 0x01000000u; // 16 MiB steps inside [database, database + 4 GiB)
            for (uintptr_t off = kStep; off + pool_size < 0x100000000ull; off += kStep) {
                void* hint = reinterpret_cast<void*>((database + off) & ~uintptr_t{0xFFFull});
                void* mapped = ::mmap(hint, pool_size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
                if (mapped == MAP_FAILED)
                    continue;
                if (in_reach(reinterpret_cast<const uint8_t*>(database), static_cast<const uint8_t*>(mapped), pool_size)) {
                    s.pool = static_cast<uint8_t*>(mapped);
                    break;
                }
                ::munmap(mapped, pool_size);
            }
        }
#endif
        logf(false, "VISE kits: memory at %p, database at %p", static_cast<void*>(s.pool),
             reinterpret_cast<void*>(database));
    }
    size = (size + 15u) & ~std::size_t{15u};
    if (!s.pool || pool_size - s.pool_used < size) {
        auto* other = static_cast<uint8_t*>(game_memory(user, size));
        if (in_reach(live_tables().database, other, size))
            return other;
        if (other)
            native_clothing::free_later(other);
        return nullptr;
    }
    void* block = s.pool + s.pool_used;
    s.pool_used += size;
    return block;
}

struct Call {
    Listed* listed;
    std::span<const uint32_t> kits;  // the keys of this one and all others
    std::vector<uint32_t>* left_out; // of its parts; has room for all
    bool again;                     // the kit was added before
    VehicleKitStatus status;
};

// What the kit needs to know before it is made: the purchase item to copy, and
// which of its parts it can have.
void prepare_thunk(void* user)
{
    auto& c = *static_cast<Call*>(user);
    VehicleKit& kit = c.listed->kit;
    const VehicleKitTables tables = live_tables();
    c.status = vehicle_kit_template(tables, kit, c.listed->template_purchase);
    if (c.status != VehicleKitStatus::ok)
        return;
    // One with this purchase item is ours, from before VISE was restarted.
    if (!c.again && vehicle_kit_item_exists(tables, kit.key) &&
        vehicle_kit_item_purchase(tables, kit.key) != kit.purchase) {
        c.status = VehicleKitStatus::taken;
        return;
    }
    check_vehicle_kit_parts(tables, kit, c.kits, *c.left_out);
    if (kit.parts.empty())
        c.status = VehicleKitStatus::no_parts;
}

void put_thunk(void* user)
{
    const auto puts = *static_cast<std::span<VehicleKitPut>*>(user);
    const VehicleKitTables tables = live_tables();
    if (!usable(tables))
        return;
    const auto catalog_array = [&] { return rd<uint8_t*>(tables.items + kCatalogOffsetsOffset); };
    uint8_t* const before = catalog_array();
    put_vehicle_kits(tables, {&game_memory, &kit_memory, nullptr}, puts);
    if (catalog_array() == before)
        return;
    // The game frees the array itself as soon as it has a larger one, so none
    // of its code keeps a pointer to it. About 200 KB.
    if (before == g_state->catalog_copy)
        native_clothing::free_later(before);
    g_state->catalog_copy = catalog_array();
}

void remove_thunk(void* user)
{
    remove_vehicle_kit(live_tables(), static_cast<Listed*>(user)->kit);
}

bool guarded(GuardedFn fn, void* user, const char* what, uint32_t key) noexcept
{
    const FaultReport r = invoke_guarded(fn, user);
    if (!r.faulted)
        return true;
    g_state->disabled = true;
    logf(true, "VISE::_VEHICLE_KIT_ADD %08X: %s faulted (code %08X rva %llX address %llX); kits are off", key, what,
         r.exception_code, static_cast<unsigned long long>(r.fault_ip - g_state->base),
         static_cast<unsigned long long>(r.fault_addr));
    return false;
}

// Reads up to 255 bytes of NUL-terminated text without control characters.
struct Words {
    const char* from;
    char text[256];
    bool ok;
};
bool read_words(const void* from, Words& words) noexcept
{
    words = {static_cast<const char*>(from), {}, false};
    return from && !invoke_guarded([](void* user) {
        auto& w = *static_cast<Words*>(user);
        for (std::size_t i = 0u; i < sizeof(w.text); ++i) {
            w.text[i] = w.from[i];
            if (w.text[i] == '\0') {
                w.ok = true;
                return;
            }
            if (static_cast<unsigned char>(w.text[i]) < 0x20u || w.text[i] == 0x7F)
                return;
        }
    }, &words).faulted && words.ok;
}

// Logged once for each thing waited for: mods ask again and again.
int32_t wait_for(const char* what, uint32_t key) noexcept
{
    if (g_state->waiting_for != what)
        logf(false, "VISE::_VEHICLE_KIT_ADD %08X: waiting for %s", key, what);
    g_state->waiting_for = what;
    return static_cast<int32_t>(VehicleKitStatus::not_ready);
}

// "2, 10"
std::string shop_list(const VehicleKit& kit)
{
    std::string list;
    for (const uint32_t shop : kit.shops)
        list += (list.empty() ? "" : ", ") + std::to_string(shop);
    return list;
}

int32_t add_kit(Listed listed, const char* model)
{
    State& s = *g_state;
    const uint32_t key = listed.kit.key;
    const char* name = listed.name.c_str();
    const auto known = std::find_if(s.kits.begin(), s.kits.end(), [&](const Listed& l) { return l.kit.key == key; });
    const bool again = known != s.kits.end();
    const bool moved = again && known->kit.purchase != listed.kit.purchase;
    if (!again && s.kits.size() >= max_kits)
        return static_cast<int32_t>(VehicleKitStatus::no_memory);
    if (!again) // `known` stays good otherwise
        s.kits.reserve(s.kits.size() + 1u);

    std::vector<uint32_t> kits{key};
    for (const Listed& l : s.kits)
        kits.push_back(l.kit.key);
    std::vector<uint32_t> left_out;
    left_out.reserve(listed.kit.parts.size());
    Call call{&listed, kits, &left_out, again, VehicleKitStatus::not_ready};
    if (!guarded(prepare_thunk, &call, "reading the tables", key))
        return -9;
    if (call.status == VehicleKitStatus::not_ready)
        return wait_for("the game's vehicle items", key);
    if (call.status != VehicleKitStatus::ok)
        return static_cast<int32_t>(call.status);

    const auto copy_price = [&](uint32_t purchase) -> int32_t {
        PriceCopy price{purchase, listed.template_purchase};
        native_store_copy_prices({&price, 1u});
        if (price.result == -1 || price.result == 2)
            return wait_for("the game's prices", key);
        return price.result == 1 ? 1 : -8;
    };
    // All mods share a limited number of items, so none is taken for a kit that
    // can't have a price: this only asks for the template's own. A kit added
    // before gets its price back here if the game loaded its tables again.
    if (const int32_t result = copy_price(!again || moved ? listed.template_purchase : listed.kit.purchase);
        result != 1)
        return result;
    const bool retold = again && (known->retell || known->name != listed.name ||
                                  known->description != listed.description);
    if (!again || moved || retold) {
        if (again && !moved)
            known->retell = true; // until the change is kept
        // The purchase item and its price come first, so that the kit is never
        // listed without them.
        const int32_t item = native_item_register_labeled(listed.kit.purchase, listed.template_purchase, name, 0u, 0u,
                                                          nullptr, nullptr, listed.description.c_str());
        if (item == -1 || item == -2)
            return wait_for("the game's item info", key);
        if (item != 1)
            return -7;
    }
    if (!again || moved) {
        if (const int32_t result = copy_price(listed.kit.purchase); result != 1)
            return result;
    }
    // For the log. Nothing may throw between listing the kit and keeping it.
    const std::string shops = shop_list(listed.kit);
    const std::string old = again && known->name != listed.name ? ", in place of \"" + known->name + "\"" : "";
    VehicleKitPut put{&listed.kit, moved ? &known->kit : nullptr};
    std::span<VehicleKitPut> puts{&put, 1u};
    if (!guarded(put_thunk, &puts, again ? "changing it" : "adding it", key))
        return -9;
    if (put.status != VehicleKitStatus::ok)
        return static_cast<int32_t>(put.status);
    if (again && !moved && !retold && known->kit.parts == listed.kit.parts && known->kit.shops == listed.kit.shops)
        return 1;
    for (const uint32_t part : left_out)
        logf(true, "VISE::_VEHICLE_KIT_ADD %08X: part %08X left out: the game has no such item, or it is an added kit",
             key, part);
    logf(false, "VISE::_VEHICLE_KIT_ADD: %s \"%s\" (%08X) for %s: %zu parts, shop types [%s]%s",
         again ? "changed" : "added", name, key, model, listed.kit.parts.size(), shops.c_str(), old.c_str());
    if (again)
        *known = std::move(listed);
    else
        s.kits.insert(std::find_if(s.kits.begin(), s.kits.end(), [&](const Listed& l) { return l.kit.key > key; }),
                      std::move(listed));
    return 1;
}

vise_status_t kit_add_native(void*, NativeCallContext& ctx) noexcept
{
    if (ctx.arg_count != 8u)
        return VISE_ERR_INVALID_ARG;
    ctx.set_return_i32(static_cast<int32_t>(VehicleKitStatus::not_ready));
    Listed listed;
    listed.kit.key = static_cast<uint32_t>(ctx.arg_u64(0));
    const void* shops = ctx.arg_ptr(2);
    const auto shop_count = static_cast<uint32_t>(ctx.arg_u64(3));
    const void* given = ctx.arg_ptr(5);
    const void* parts = ctx.arg_ptr(6);
    const auto count = static_cast<uint32_t>(ctx.arg_u64(7));
    Words model{};
    Words name{};
    Words description{};
    if (listed.kit.key == 0u || shop_count == 0u || shop_count > kVehicleKitMaxShopType || count == 0u ||
        count > kVehicleKitMaxParts || !read_words(ctx.arg_ptr(1), model) || model.text[0] == '\0' ||
        !read_words(ctx.arg_ptr(4), name) || name.text[0] == '\0' || (given && !read_words(given, description)))
        return VISE_ERR_INVALID_ARG;
    if (g_state && g_state->disabled) {
        ctx.set_return_i32(-9);
        return VISE_OK;
    }
    if (!ready())
        return VISE_OK;
    try {
        listed.name = name.text;
        listed.description = description.text;
        listed.kit.vehicle = joaat(std::string(model.text) + "_base_spec");
        listed.kit.shops.resize(shop_count);
        if (!native_clothing::read_bytes(shops, listed.kit.shops.data(), shop_count * sizeof(uint32_t)) ||
            std::any_of(listed.kit.shops.begin(), listed.kit.shops.end(),
                        [](uint32_t shop) { return shop >= kVehicleKitMaxShopType; }))
            return VISE_ERR_INVALID_ARG;
        // One for each vehicle and first shop, as it is a copy of what that shop sells.
        char purchase[40];
        std::snprintf(purchase, sizeof(purchase), "vise_kit_%08x_%08x_%u", listed.kit.key, listed.kit.vehicle,
                      listed.kit.shops.front());
        listed.kit.purchase = joaat(purchase);
        listed.kit.parts.resize(count);
        if (!native_clothing::read_bytes(parts, listed.kit.parts.data(), count * sizeof(uint32_t)))
            return VISE_ERR_INVALID_ARG;
        const uint32_t key = listed.kit.key;
        const std::string at = shop_list(listed.kit);
        const int32_t result = add_kit(std::move(listed), model.text);
        if (result < -1)
            logf(true, "VISE::_VEHICLE_KIT_ADD: refused \"%s\" (%08X) for %s: result %d, shop types [%s]", name.text,
                 key, model.text, result, at.c_str());
        ctx.set_return_i32(result);
    } catch (...) {
        ctx.set_return_i32(static_cast<int32_t>(VehicleKitStatus::no_memory));
    }
    return VISE_OK;
}

} // namespace

vise_status_t register_vehicle_kits(NativeRegistry& registry, uintptr_t image_base, uint32_t image_size,
                                    VehicleKitsThreadReady thread_ready, VehicleKitsLog log) noexcept
{
    using native_clothing::bytes_match;
    if (!bytes_match(image_base, image_size, children_rva, children_bytes.data(), children_bytes.size()) ||
        !bytes_match(image_base, image_size, game_alloc_rva, game_alloc_bytes.data(), game_alloc_bytes.size()) ||
        !native_clothing::image_range(image_base, image_size, kItemDatabaseBaseRva, 8u)) {
        if (log)
            log(true, "VISE kits not offered: game code does not match 1.0.2.1");
        return VISE_ERR_INVALID_ARG;
    }
    try {
        if (!g_state)
            g_state = new State();
        g_state->base = image_base;
        g_state->thread_ready = thread_ready;
        g_state->log = log;
        g_state->stopping = false;
        constexpr uint64_t hash = 0x56495345564B4144ull; // "VISEVKAD"
        return registry.contains(hash) ? VISE_OK
                                       : registry.register_native(hash, &kit_add_native, nullptr, "VISE::_VEHICLE_KIT_ADD");
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

void keep_vehicle_kits() noexcept
{
    if (!g_state || g_state->kits.empty() || !ready())
        return;
    const uint64_t now = kits_now_ms();
    if (now - g_state->last_keep_ms < 1000u)
        return;
    g_state->last_keep_ms = now;
    auto& kits = g_state->kits;
    std::vector<PriceCopy> prices;
    std::vector<VehicleKitPut> puts;
    try {
        prices.reserve(kits.size());
        puts.reserve(kits.size());
    } catch (...) {
        return;
    }
    // The purchase items' own records are kept by keep_native_items().
    for (const Listed& listed : kits)
        prices.push_back({listed.kit.purchase, listed.template_purchase});
    native_store_copy_prices(prices);
    // As in add_kit(), a kit isn't listed without its price.
    for (std::size_t i = 0u; i < kits.size(); ++i) {
        if (prices[i].result == 1)
            puts.push_back({&kits[i].kit});
    }
    std::span<VehicleKitPut> all{puts};
    if (!guarded(put_thunk, &all, "putting kits back", 0u))
        return;
    auto put = puts.begin();
    for (std::size_t i = 0u; i < kits.size(); ++i) {
        const int32_t price = prices[i].result;
        const auto status = price == 1 ? (put++)->status : VehicleKitStatus::not_ready;
        const bool ok = status == VehicleKitStatus::ok;
        if (!ok && !kits[i].reported)
            logf(true, "VISE kit %08X can't be put back yet (kit %d, price %d)", kits[i].kit.key,
                 static_cast<int32_t>(status), price);
        kits[i].reported = !ok;
    }
}

void shutdown_vehicle_kits() noexcept
{
    if (!g_state || g_state->stopping)
        return;
    g_state->stopping = true;
    for (Listed& listed : g_state->kits) {
        if (g_state->disabled || !guarded(remove_thunk, &listed, "taking it out", listed.kit.key))
            break;
    }
    g_state->kits.clear();
}

} // namespace vise::core
#else
namespace vise::core {
vise_status_t register_vehicle_kits(NativeRegistry&, uintptr_t, uint32_t, VehicleKitsThreadReady,
                                    VehicleKitsLog) noexcept { return VISE_ERR_UNAVAILABLE; }
void keep_vehicle_kits() noexcept {}
void shutdown_vehicle_kits() noexcept {}
} // namespace vise::core
#endif
