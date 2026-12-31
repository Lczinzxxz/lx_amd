#pragma once

// Weapon / equipment wheel item registration (VI 1.0.2.1).
//
// stinkysmegma's verified layout: four sorted catalogs, each an ArrayHeader
// { uint8_t* data; uint16_t count; uint16_t capacity; } (16 bytes, count at +8,
// capacity at +10).
//
//   items   singleton RVA 0x0ABB9AA8 + 0x18   stride 0x40
//   extras  singleton RVA 0x0ABB9AA8 + 0x30   stride 0x28
//   records singleton RVA 0x0ABB75A0 + 0x58   stride 0x68
//   looks   singleton RVA 0x0ABB75A0 + 0x110  stride 0x30
//
// Registration clones one template row (default camera 0xA6023444) into a
// VISE-owned buffer for every table, inserts it on the uint32 key at +0x00,
// and publishes the new header only after all four copies exist. Stock rows
// and their nested presentation bytes are never written. Rows VISE already
// published stay allocated for the life of this object; shutdown copies the
// original header back when it still points at one of those buffers.
//
// Extras' nested variant array (ptr +0x18, u16 count +0x20, stride 0x30) is
// the verified nest. Records/looks presentation fields below are the clone-only
// contract shared with the unit tests: a wrong offset can affect only the
// clone. Identity slots are rewritten only when they still hold the template
// id. Icon, model, and name slots are not swept as ids.

#include <vise.h>

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define VISE_ITEM_CATALOG_API_VERSION 1u

typedef struct vise_wheel_item_v1 {
    uint32_t size;             /* sizeof(vise_wheel_item_v1) from this caller */
    uint32_t item_id;          /* required, non-zero */
    uint32_t template_id;      /* 0 = camera 0xA6023444 */
    uint32_t icon_hash;        /* 0 = keep the template icon */
    uint32_t model_hash;       /* 0 = keep the template model */
    const char* name;          /* optional UTF-8, nullable; empty keeps the template name */
} vise_wheel_item_v1;

typedef struct vise_wheel_item_info_v1 {
    uint32_t size;
    uint32_t item_id;
    uint32_t template_id;
    uint32_t icon_hash;
    uint32_t model_hash;
    uint32_t name_label;       /* 0 when no custom name was stored */
    const char* name;          /* catalog-owned, stable until the catalog is destroyed; nullable */
} vise_wheel_item_info_v1;

typedef struct vise_item_catalog_api_v1 {
    uint32_t size;
    uint32_t version; /* VISE_ITEM_CATALOG_API_VERSION */
    void* ctx;

    vise_status_t (VISE_CALL* register_item)(
        void* ctx,
        const vise_wheel_item_v1* item,
        uint32_t* out_id);

    int32_t (VISE_CALL* is_registered)(void* ctx, uint32_t item_id);

    uint32_t (VISE_CALL* registered_count)(void* ctx);

    /* Writes min(cap, registered) records. cap 0 sets *out_count = 0 and does not read out.
       Each out[i].size must be >= sizeof(vise_wheel_item_info_v1) for i in [0, cap). */
    vise_status_t (VISE_CALL* list_registered)(
        void* ctx,
        vise_wheel_item_info_v1* out,
        uint32_t cap,
        uint32_t* out_count);

    int32_t (VISE_CALL* is_available)(void* ctx);
} vise_item_catalog_api_v1;

#ifdef __cplusplus
}
#endif

#ifdef __cplusplus

#include <array>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <mutex>
#include <vector>

static_assert(sizeof(void*) == 8u, "vise_item_catalog_api_v1 is a 64-bit table");
static_assert(offsetof(vise_wheel_item_v1, item_id) == 4u);
static_assert(offsetof(vise_wheel_item_v1, template_id) == 8u);
static_assert(offsetof(vise_wheel_item_v1, icon_hash) == 12u);
static_assert(offsetof(vise_wheel_item_v1, model_hash) == 16u);
static_assert(offsetof(vise_wheel_item_v1, name) == 24u);
static_assert(sizeof(vise_wheel_item_v1) == 32u);
static_assert(offsetof(vise_wheel_item_info_v1, name_label) == 20u);
static_assert(offsetof(vise_wheel_item_info_v1, name) == 24u);
static_assert(sizeof(vise_wheel_item_info_v1) == 32u);
static_assert(offsetof(vise_item_catalog_api_v1, register_item) == 16u);
static_assert(offsetof(vise_item_catalog_api_v1, is_registered) == 24u);
static_assert(offsetof(vise_item_catalog_api_v1, registered_count) == 32u);
static_assert(offsetof(vise_item_catalog_api_v1, list_registered) == 40u);
static_assert(offsetof(vise_item_catalog_api_v1, is_available) == 48u);
static_assert(sizeof(vise_item_catalog_api_v1) == 56u);

namespace vise::core {

// Natural 16-byte array header. Not packed: the pointer forces count to +8.
struct WheelArrayHeader {
    uint8_t* data;
    uint16_t count;
    uint16_t capacity;
};

static_assert(sizeof(WheelArrayHeader) == 16u, "ArrayHeader is 8 + 2 + 2 + pad");
static_assert(offsetof(WheelArrayHeader, count) == 8u);
static_assert(offsetof(WheelArrayHeader, capacity) == 10u);
static_assert(alignof(WheelArrayHeader) >= 8u);

inline constexpr uint32_t kWheelItemsSingletonRva = 0x0ABB9AA8u;
inline constexpr uint32_t kWheelRecordsSingletonRva = 0x0ABB75A0u;
inline constexpr uint32_t kWheelItemsHeaderOffset = 0x18u;
inline constexpr uint32_t kWheelExtrasHeaderOffset = 0x30u;
inline constexpr uint32_t kWheelRecordsHeaderOffset = 0x58u;
inline constexpr uint32_t kWheelLooksHeaderOffset = 0x110u;

inline constexpr uint16_t kWheelItemsStride = 0x40u;
inline constexpr uint16_t kWheelExtrasStride = 0x28u;
inline constexpr uint16_t kWheelRecordsStride = 0x68u;
inline constexpr uint16_t kWheelLooksStride = 0x30u;

inline constexpr uint32_t kWheelDefaultTemplate = 0xA6023444u; // weaponspec_tool_camera_default
// The live catalog contains more than 26,000 rows. Its header uses uint16_t counts.
inline constexpr uint16_t kWheelMaxRows = 65535u;
inline constexpr uint32_t kWheelMaxCustom = 64u;
inline constexpr uint16_t kWheelMaxNestElements = 128u;
inline constexpr std::size_t kWheelMaxNestBytes = static_cast<std::size_t>(kWheelMaxNestElements) * 0x30u;

// Extra identity u32s on the clone, rewritten only when they still equal the template id.
inline constexpr uint16_t kWheelItemsExtraId = 0x10u;
inline constexpr uint16_t kWheelRecordsExtraId = 0x08u;
inline constexpr uint16_t kWheelLooksExtraId = 0x0Cu;

// Extras variant nest (verified).
inline constexpr uint16_t kWheelExtrasNestPtr = 0x18u;
inline constexpr uint16_t kWheelExtrasNestCount = 0x20u;
inline constexpr uint16_t kWheelExtrasNestStride = 0x30u;

// Records presentation nest and the inline copies on the clone row.
inline constexpr uint16_t kWheelRecordsNestPtr = 0x28u;
inline constexpr uint16_t kWheelRecordsNestSize = 0x30u;
inline constexpr uint16_t kWheelRecordsNestNameLabel = 0x00u;
inline constexpr uint16_t kWheelRecordsNestIcon = 0x04u;
inline constexpr uint16_t kWheelRecordsNestNamePtr = 0x08u;
inline constexpr uint16_t kWheelRecordsInlineName = 0x40u;
inline constexpr uint16_t kWheelRecordsInlineIcon = 0x44u;

// Looks model nest and the inline copy on the clone row.
inline constexpr uint16_t kWheelLooksNestPtr = 0x10u;
inline constexpr uint16_t kWheelLooksNestSize = 0x18u;
inline constexpr uint16_t kWheelLooksNestModel = 0x00u;
inline constexpr uint16_t kWheelLooksInlineModel = 0x20u;

// JOAAT of "VISE_WHEEL_" plus eight uppercase hex digits. Zero becomes 1.
uint32_t wheel_item_name_label(uint32_t item_id) noexcept;

struct WheelItemRequest {
    uint32_t item_id = 0;
    uint32_t template_id = 0;
    uint32_t icon_hash = 0;
    uint32_t model_hash = 0;
    const char* name = nullptr;
};

struct WheelItemRecord {
    uint32_t item_id = 0;
    uint32_t template_id = 0;
    uint32_t icon_hash = 0;
    uint32_t model_hash = 0;
    uint32_t name_label = 0;
    const char* name = nullptr;
};

struct WheelTableRef {
    WheelArrayHeader* header = nullptr;
    uint16_t stride = 0;
};

// Null means the bytes are trusted (unit tests). A false result rejects a table
// body and skips a nest instead of writing through it.
using WheelReadableFn = bool (*)(const void* bytes, std::size_t size, void* user) noexcept;

struct WheelCatalogView {
    WheelTableRef items{};
    WheelTableRef extras{};
    WheelTableRef records{};
    WheelTableRef looks{};
    WheelReadableFn readable = nullptr;
    void* readable_user = nullptr;
};

// Offline cloner. Live pointers stay in the host; this type only sees the
// headers the caller passes in. register_item locks. The host fault boundary
// calls enter / register_entered / leave so a fault cannot leave the mutex taken.
class ItemCatalog {
public:
    ItemCatalog() = default;
    ~ItemCatalog();

    ItemCatalog(const ItemCatalog&) = delete;
    ItemCatalog& operator=(const ItemCatalog&) = delete;

    [[nodiscard]] vise_status_t register_item(WheelCatalogView& tables,
                                              const WheelItemRequest& request,
                                              uint32_t& out_id) noexcept;

    [[nodiscard]] bool enter() noexcept;
    void leave() noexcept;
    [[nodiscard]] vise_status_t register_entered(WheelCatalogView& tables,
                                                 const WheelItemRequest& request,
                                                 uint32_t& out_id) noexcept;
    void restore_entered(WheelCatalogView& tables) noexcept;
    // Every captured header, including ones the view no longer names. Caller holds enter().
    void restore_all_entered() noexcept;

    // Puts back every header that still points at a buffer from register_item.
    void release() noexcept;

    [[nodiscard]] bool is_registered(uint32_t item_id) const noexcept;
    [[nodiscard]] uint32_t registered_count() const noexcept;
    [[nodiscard]] vise_status_t list_registered(WheelItemRecord* out,
                                                uint32_t cap,
                                                uint32_t* out_count) const noexcept;
    // Stable for the life of this catalog. Null when this id has no custom name.
    [[nodiscard]] const char* name_of(uint32_t item_id) const noexcept;
    [[nodiscard]] uint32_t label_of(uint32_t item_id) const noexcept;

private:
    struct Entry {
        uint32_t item_id = 0;
        uint32_t template_id = 0;
        uint32_t icon_hash = 0;
        uint32_t model_hash = 0;
        uint32_t name_label = 0;
        std::unique_ptr<char[]> name;
    };

    struct TableMemory {
        WheelArrayHeader* header = nullptr;
        uint8_t* original_data = nullptr;
        uint16_t original_count = 0;
        uint16_t original_capacity = 0;
        bool captured = false;
        std::vector<std::unique_ptr<uint8_t[]>> rows;
        std::vector<std::unique_ptr<uint8_t[]>> nests;
    };

    [[nodiscard]] vise_status_t register_work(WheelCatalogView& tables,
                                              const WheelItemRequest& request,
                                              uint32_t& out_id);
    void restore_unlocked(WheelCatalogView* tables) noexcept;
    [[nodiscard]] const Entry* find_entry(uint32_t item_id) const noexcept;
    [[nodiscard]] bool owns_buffer(const TableMemory& table, const uint8_t* data) const noexcept;

    mutable std::mutex mutex_{};
    std::vector<Entry> entries_{};
    std::array<TableMemory, 4> tables_{};
};

} // namespace vise::core

#endif
