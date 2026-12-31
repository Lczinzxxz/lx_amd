#pragma once

// VISE Startup PSO Table Editor and Declarative ModShop Engine (VI 1.0.2.1).
//
// Clean-room implementation providing:
// 1. Portable PsoTableEditor for staging and transactionally publishing PSO
//    table edits (list types 82, 92, 113; ref codec (offset<<20)|(block+1);
//    append, insert, clone_row, replace_row; strict std::memcpy access with
//    zero strict-aliasing or unaligned UBSan UB; full rollback on failure).
// 2. ModShopRegistry for parsing declarative *.modshop.json files from
//    mods/modshop/ and packages/<id>/vise.mod.json, installing verified
//    1.0.2.1 startup hooks on FIX_RVA (0x4E95360) and COPY_RVA (0x1B164C0)
//    with 64-byte prologue verification and 16-byte safe steal via InlineHook,
//    and publishing shop tabs, offer pairs, items, prices, unlocks, parts,
//    metal deformation boxes, and vehicle kit compatibility rows.
// 3. Internal C-ABI bridge table vise_modshop_api_v1 for core_dll and Luau.

#include <vise.h>
#ifdef __cplusplus
#include <vise/game_call.hpp>
#endif

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define VISE_MODSHOP_API_VERSION 1u

#define VISE_MODSHOP_PART_FLAG_STOCK_PART      (1u << 0u)
#define VISE_MODSHOP_PART_FLAG_GLASS_LIST_COPY (1u << 1u)
#define VISE_MODSHOP_PART_FLAG_REPLACE_PRICE   (1u << 2u)

#define VISE_MODSHOP_EDIT_BIT_PRICES  (1u << 0u)
#define VISE_MODSHOP_EDIT_BIT_UNLOCKS (1u << 1u)
#define VISE_MODSHOP_EDIT_BIT_ITEMS   (1u << 2u)
#define VISE_MODSHOP_EDIT_BIT_SHOP    (1u << 3u)
#define VISE_MODSHOP_EDIT_BIT_PARTS   (1u << 4u)
#define VISE_MODSHOP_EDIT_BIT_CARS    (1u << 5u)

typedef struct vise_modshop_part_status_v1 {
    uint32_t size;          /* sizeof(vise_modshop_part_status_v1) */
    uint32_t item_hash;
    uint32_t part_hash;
    uint32_t slot_hash;
    uint32_t shop_hash;
    uint32_t list_hash;
    uint32_t price;
    int32_t  has_price;
    float    strength;
    int32_t  has_strength;
    float    dent_scale;
    float    coverage;
    int32_t  installed;     /* non-zero when startup PSO row injection succeeded */
    int32_t  available;     /* non-zero when startup PSO hooks verified */
    int32_t  is_runtime;    /* 0 = declarative (owner 0), 1 = runtime script */
    uint32_t reserved0;
    uint64_t owner_tag;
    char     id[68];
    char     mod_id[68];
    char     reason[64];
} vise_modshop_part_status_v1;

typedef struct vise_modshop_part_register_v1 {
    uint32_t size;          /* sizeof(vise_modshop_part_register_v1) */
    uint32_t item_hash;
    uint32_t part_hash;
    uint32_t slot_hash;
    uint32_t shop_hash;
    uint32_t list_hash;
    uint32_t category_hash;
    uint32_t fits_hash;
    uint32_t name_label_hash;
    uint32_t about_label_hash;
    uint32_t price;
    int32_t  has_price;
    float    strength;
    int32_t  has_strength;
    float    coverage;
    float    dent_scale;
    uint32_t flags;         /* VISE_MODSHOP_PART_FLAG_* */
    uint32_t reserved0;
    const char* id;
    const char* mod_id;
    const char* label;
} vise_modshop_part_register_v1;

typedef struct vise_modshop_stats_v1 {
    uint32_t size;          /* sizeof(vise_modshop_stats_v1) */
    uint32_t mods_queued;
    uint32_t parts_registered;
    uint32_t files_edited;
    uint32_t files_skipped;
    uint32_t files_rejected;
    uint32_t duplicate_rows;
    uint32_t live_price_sites;
    uint32_t reader_calls;
    uint32_t edited_mask;   /* VISE_MODSHOP_EDIT_BIT_* */
} vise_modshop_stats_v1;

typedef struct vise_modshop_api_v1 {
    uint32_t size;          /* sizeof(vise_modshop_api_v1) */
    uint32_t version;       /* VISE_MODSHOP_API_VERSION */
    void*    ctx;

    int32_t (VISE_CALL* is_available)(void* ctx);

    /* Writes a short stable NUL-terminated status string ("ready", "offline",
       "prologue_mismatch", "unbound", "idle"). */
    vise_status_t (VISE_CALL* status)(void* ctx, char* out_buf, uint32_t buf_cap);

    /* Copies up to cap registered parts into out[0 .. *out_count).
       Each out[i].size must be >= sizeof(vise_modshop_part_status_v1).
       cap == 0 writes *out_count = 0 and does not read out. */
    vise_status_t (VISE_CALL* list_registered)(
        void* ctx,
        vise_modshop_part_status_v1* out,
        uint32_t cap,
        uint32_t* out_count);

    /* Copies registered parts matching shop_hash (0 matches all shops). */
    vise_status_t (VISE_CALL* list_shop_items)(
        void* ctx,
        uint32_t shop_hash,
        vise_modshop_part_status_v1* out,
        uint32_t cap,
        uint32_t* out_count);

    /* Looks up a part by string id. Writes installed=0, reason="missing"
       and returns VISE_ERR_NOT_FOUND when absent. */
    vise_status_t (VISE_CALL* get_part_status)(
        void* ctx,
        const char* id,
        vise_modshop_part_status_v1* out);

    /* Parses and queues a declarative *.modshop.json buffer (owner 0).
       Refused with VISE_ERR_UNAVAILABLE once startup hooks have executed
       or when duplicate mod id is present. */
    vise_status_t (VISE_CALL* apply_declarative)(
        void* ctx,
        const char* json_utf8,
        uint32_t json_len,
        char* out_error,
        uint32_t error_cap);

    /* Registers a runtime-tracked part entry for owner_tag (non-zero). */
    vise_status_t (VISE_CALL* register_part)(
        void* ctx,
        uint64_t owner_tag,
        const vise_modshop_part_register_v1* part);

    /* Removes one runtime part owned by owner_tag. */
    vise_status_t (VISE_CALL* remove_part)(
        void* ctx,
        uint64_t owner_tag,
        const char* id);

    /* Removes all runtime parts owned by owner_tag. Declarative owner 0
       entries are never cleared by script unload. */
    uint32_t (VISE_CALL* clear_owner)(void* ctx, uint64_t owner_tag);

    /* Copies current ModShop telemetry into out (out->size >= sizeof). */
    vise_status_t (VISE_CALL* stats)(void* ctx, vise_modshop_stats_v1* out);

    /* Appended runtime helpers (check size before reading): */
    int32_t (VISE_CALL* set_price)(void* ctx, uint32_t item_hash, uint32_t price);
    int32_t (VISE_CALL* get_price)(void* ctx, uint32_t item_hash, uint32_t* out_price);
    int32_t (VISE_CALL* has_part)(void* ctx, uint32_t part_hash);
} vise_modshop_api_v1;

#ifdef __cplusplus
}
#endif

#ifdef __cplusplus

#include <vise/inline_hook.hpp>

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <mutex>
#include <span>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

static_assert(sizeof(void*) == 8u, "vise_modshop_api_v1 is a 64-bit table");
static_assert(offsetof(vise_modshop_part_status_v1, item_hash) == 4u);
static_assert(offsetof(vise_modshop_part_status_v1, part_hash) == 8u);
static_assert(offsetof(vise_modshop_part_status_v1, slot_hash) == 12u);
static_assert(offsetof(vise_modshop_part_status_v1, shop_hash) == 16u);
static_assert(offsetof(vise_modshop_part_status_v1, list_hash) == 20u);
static_assert(offsetof(vise_modshop_part_status_v1, price) == 24u);
static_assert(offsetof(vise_modshop_part_status_v1, has_price) == 28u);
static_assert(offsetof(vise_modshop_part_status_v1, strength) == 32u);
static_assert(offsetof(vise_modshop_part_status_v1, has_strength) == 36u);
static_assert(offsetof(vise_modshop_part_status_v1, dent_scale) == 40u);
static_assert(offsetof(vise_modshop_part_status_v1, coverage) == 44u);
static_assert(offsetof(vise_modshop_part_status_v1, installed) == 48u);
static_assert(offsetof(vise_modshop_part_status_v1, available) == 52u);
static_assert(offsetof(vise_modshop_part_status_v1, is_runtime) == 56u);
static_assert(offsetof(vise_modshop_part_status_v1, owner_tag) == 64u);
static_assert(offsetof(vise_modshop_part_status_v1, id) == 72u);
static_assert(offsetof(vise_modshop_part_status_v1, mod_id) == 140u);
static_assert(offsetof(vise_modshop_part_status_v1, reason) == 208u);
static_assert(sizeof(vise_modshop_part_status_v1) == 272u);

static_assert(offsetof(vise_modshop_part_register_v1, id) == 72u);
static_assert(offsetof(vise_modshop_part_register_v1, mod_id) == 80u);
static_assert(offsetof(vise_modshop_part_register_v1, label) == 88u);
static_assert(sizeof(vise_modshop_part_register_v1) == 96u);

static_assert(offsetof(vise_modshop_stats_v1, edited_mask) == 36u);
static_assert(sizeof(vise_modshop_stats_v1) == 40u);

static_assert(offsetof(vise_modshop_api_v1, is_available) == 16u);
static_assert(offsetof(vise_modshop_api_v1, status) == 24u);
static_assert(offsetof(vise_modshop_api_v1, list_registered) == 32u);
static_assert(offsetof(vise_modshop_api_v1, list_shop_items) == 40u);
static_assert(offsetof(vise_modshop_api_v1, get_part_status) == 48u);
static_assert(offsetof(vise_modshop_api_v1, apply_declarative) == 56u);
static_assert(offsetof(vise_modshop_api_v1, register_part) == 64u);
static_assert(offsetof(vise_modshop_api_v1, remove_part) == 72u);
static_assert(offsetof(vise_modshop_api_v1, clear_owner) == 80u);
static_assert(offsetof(vise_modshop_api_v1, stats) == 88u);
static_assert(offsetof(vise_modshop_api_v1, set_price) == 96u);
static_assert(offsetof(vise_modshop_api_v1, get_price) == 104u);
static_assert(offsetof(vise_modshop_api_v1, has_part) == 112u);
static_assert(sizeof(vise_modshop_api_v1) == 120u);

namespace vise::core {

struct TextLabelsNative;

// Verified VI 1.0.2.1 profile gate and startup PSO reader hook sites.
inline constexpr uint32_t kPsoModShopImageSize     = 0x0B06D000u;
inline constexpr uint32_t kPsoModShopCoffTimestamp = 0x6AF783D4u;
inline constexpr uint32_t kPsoFixRva               = 0x4E95360u;
inline constexpr uint32_t kPsoCopyRva              = 0x1B164C0u;
inline constexpr std::size_t kPsoPrologueBytes     = 64u;
inline constexpr std::size_t kPsoPatchLen          = 16u;

inline constexpr std::array<uint8_t, kPsoPrologueBytes> kPsoFixPrologue = {
    0x41u, 0x57u, 0x41u, 0x56u, 0x41u, 0x55u, 0x41u, 0x54u,
    0x56u, 0x57u, 0x55u, 0x53u, 0x48u, 0x83u, 0xECu, 0x58u,
    0x48u, 0x89u, 0xCEu, 0x48u, 0x8Bu, 0x09u, 0x48u, 0x89u,
    0x54u, 0x24u, 0x38u, 0x44u, 0x88u, 0x44u, 0x24u, 0x2Fu,
    0x66u, 0x83u, 0x79u, 0x4Cu, 0x00u, 0x0Fu, 0x84u, 0xB1u,
    0x00u, 0x00u, 0x00u, 0x31u, 0xEDu, 0x4Cu, 0x8Du, 0x74u,
    0x24u, 0x30u, 0x4Cu, 0x8Du, 0x7Cu, 0x24u, 0x40u, 0x48u,
    0x8Bu, 0x41u, 0x38u, 0x48u, 0x89u, 0xEAu, 0x48u, 0xC1u,
};

inline constexpr std::array<uint8_t, kPsoPrologueBytes> kPsoCopyPrologue = {
    0x41u, 0x57u, 0x41u, 0x56u, 0x41u, 0x54u, 0x56u, 0x57u,
    0x53u, 0x48u, 0x83u, 0xECu, 0x48u, 0x48u, 0x89u, 0xC8u,
    0x48u, 0x8Bu, 0x09u, 0x4Cu, 0x8Du, 0x0Du, 0xAEu, 0x06u,
    0xE9u, 0x07u, 0x48u, 0x8Bu, 0x79u, 0x20u, 0x4Cu, 0x89u,
    0x4Cu, 0x24u, 0x28u, 0x48u, 0xC7u, 0x44u, 0x24u, 0x30u,
    0x00u, 0x00u, 0x00u, 0x00u, 0x48u, 0x89u, 0x44u, 0x24u,
    0x38u, 0x48u, 0x89u, 0xF8u, 0x48u, 0xC1u, 0xE0u, 0x08u,
    0x74u, 0x6Cu, 0x4Cu, 0x8Bu, 0x61u, 0x38u, 0x41u, 0x89u,
};

// Startup PSO root record block kinds.
inline constexpr uint32_t kPsoRootPrices  = 0x42162344u;
inline constexpr uint32_t kPsoRootUnlocks = 0x9D64044Eu;
inline constexpr uint32_t kPsoRootItems   = 0x756E62E7u;
inline constexpr uint32_t kPsoRootShop    = 0xCBAF3E8Bu;
inline constexpr uint32_t kPsoRootVehicle = 0xD25FFB01u;

// ModShop (CAR_SHOP) schema constants for 1.0.2.1.
inline constexpr uint32_t kModShopCarShop             = 0x497F3BBEu;
inline constexpr uint32_t kModShopGlassItem           = 0x8E14171Fu;
inline constexpr uint32_t kModShopGlassPart           = 0xB8F23806u;
inline constexpr uint32_t kModShopGlassCategory       = 0x91C55B9Eu;
inline constexpr uint32_t kModShopGlassList           = 0x40710D59u;
inline constexpr uint32_t kModShopNamedItem           = 0xBF598121u;
inline constexpr uint32_t kModShopBullPart            = 0xF3877FD2u;
inline constexpr uint32_t kModShopBullSlot            = 0x7057084Cu;
inline constexpr uint32_t kModShopBullList            = 0x017D9A0Au;
inline constexpr uint32_t kModShopRearList            = 0x09392BE4u;
inline constexpr uint32_t kModShopMetalPattern        = 0x59B1883Au;
inline constexpr uint32_t kModShopWindowSlot          = 0xBF7DCC43u;
inline constexpr uint32_t kModShopTyrePart            = 0x814A5969u;
inline constexpr uint32_t kModShopTyreSlot            = 0xC496B855u;
inline constexpr uint32_t kModShopChassisPart         = 0x06F8B9A9u;
inline constexpr uint32_t kModShopChassisSlot         = 0x76694229u;
inline constexpr uint32_t kModShopCashShape           = 0x005E3366u;
inline constexpr uint32_t kModShopCashCurrency        = 0x7C407083u;
inline constexpr uint32_t kModShopCashAmountMember    = 0x9EA8B8F4u;
inline constexpr uint32_t kModShopGlassStockPrice     = 2500u;
inline constexpr uint32_t kModShopUnlockOwner         = 0x36A33199u;
inline constexpr uint32_t kModShopUnlockList          = 0xD7010B19u;
inline constexpr uint32_t kModShopItemContainer       = 0xEEE7C663u;
inline constexpr uint32_t kModShopItemRows            = 0xC53812FFu;
inline constexpr uint32_t kModShopKindShape           = 0x0C33237Du;
inline constexpr uint32_t kModShopKindsList           = 0x2DE9C089u;
inline constexpr uint32_t kModShopHasList             = 0xE1B6DAA6u;
inline constexpr uint32_t kModShopGoesList            = 0x8EA5D8A6u;
inline constexpr uint32_t kModShopNameList            = 0x50B297C8u;
inline constexpr uint32_t kModShopNameLabel           = 0xC0523BFAu;
inline constexpr uint32_t kModShopAboutLabel          = 0xDE12FD1Cu;
inline constexpr uint32_t kModShopPageShape           = 0x89140876u;
inline constexpr uint32_t kModShopPagesList           = 0x60744126u;
inline constexpr uint32_t kModShopMenuRootShape       = 0xA0FDCBA2u;
inline constexpr uint32_t kModShopRootPage            = 0x3CCEB8F5u;
inline constexpr uint32_t kModShopBodyworkPage        = 0xBB56EFE1u;
inline constexpr uint32_t kModShopBullParentPage      = 0xC7C5551Fu;
inline constexpr uint32_t kModShopGlassParentPage     = 0x264BBAB3u;
inline constexpr uint32_t kModShopOffersShape         = 0xBE8EEB8Du;
inline constexpr uint32_t kModShopOffersList          = 0xA8A86A60u;
inline constexpr uint32_t kModShopBesideBumperGroup   = 0x8B16FF0Du;
inline constexpr uint32_t kModShopBesideGlassGroup    = 0xBE23CEA5u;
inline constexpr uint32_t kModShopMemberSkipName      = 0x100u;
inline constexpr uint32_t kModShopPartKind            = 0x0CAEF606u;
inline constexpr uint32_t kModShopSlotKind            = 0x000639E9u;
inline constexpr uint32_t kModShopMetalKind           = 0x910018D2u;
inline constexpr uint32_t kModShopKitKind             = 0x78814510u;
inline constexpr uint32_t kModShopRecordIdMember      = 0xE6E17F14u;
inline constexpr uint32_t kModShopSoldInMember        = 0x5F648F4Fu;
inline constexpr uint32_t kModShopSoldAsMember        = 0x73B59518u;
inline constexpr uint32_t kModShopPartSlotMember      = 0x37A6F9EFu;
inline constexpr uint32_t kModShopFeatureListMember   = 0x61E1E572u;
inline constexpr uint32_t kModShopMetalPlaceMember    = 0xFBC129D2u;
inline constexpr uint32_t kModShopMetalShareMember    = 0x22C84101u;
inline constexpr uint32_t kModShopMetalStrengthMember = 0xCAFB95BBu;
inline constexpr uint32_t kModShopBoxLowMember        = 0xEC9CE049u;
inline constexpr uint32_t kModShopBoxHighMember       = 0x7B92C347u;
inline constexpr uint32_t kModShopEverythingList      = 0xB411FA7Eu;
inline constexpr uint64_t kModShopSoldInBit           = 0x800ull;
inline constexpr uint32_t kModShopKitModelMember      = 0x9629979Au;
inline constexpr uint32_t kModShopKitPartsList        = 0x381BAF1Bu;
inline constexpr uint32_t kModShopKitSlotsList        = 0xB6BDF2C1u;

inline constexpr std::array<uint32_t, 4> kModShopPriceLists = {
    0x77378909u, 0x11F28028u, 0x6778ED8Bu, 0x83866ADBu,
};

inline constexpr std::size_t kPsoMaxGrownKinds      = 64u;
inline constexpr std::size_t kPsoMaxBlockCount      = 65535u;
inline constexpr int         kPsoMaxCopyDepth       = 20;
inline constexpr std::size_t kModShopMaxJsonBytes   = 64u * 1024u;
inline constexpr std::size_t kModShopMaxPartsPerMod = 64u;
inline constexpr std::size_t kModShopMaxTabsPerMod  = 32u;
inline constexpr std::size_t kModShopMaxModelsPerPart = 32u;
inline constexpr std::size_t kModShopMaxJsonDepth   = 8u;
inline constexpr uint32_t    kModShopMaxPrice       = 100000000u;

// ASCII case-folded JOAAT32 matching vise::core::joaat.
[[nodiscard]] constexpr uint32_t modshop_joaat(std::string_view text) noexcept
{
    uint32_t h = 0u;
    for (const char ch : text) {
        auto c = static_cast<unsigned char>(ch);
        if (c >= 'A' && c <= 'Z')
            c = static_cast<unsigned char>(c + 32u);
        h += c;
        h += (h << 10u);
        h ^= (h >> 6u);
    }
    h += (h << 3u);
    h ^= (h >> 11u);
    h += (h << 15u);
    return h;
}

// PSO reference codec: 20-bit (block + 1) in low bits, 36-bit byte offset in bits 20..55.
[[nodiscard]] constexpr bool pso_ref_valid(int block, uint64_t offset) noexcept
{
    return block >= 0 &&
           static_cast<uint64_t>(block) + 1ull <= 0xFFFFFull &&
           offset <= 0xFFFFFFFFFull;
}

[[nodiscard]] constexpr uint64_t pso_ref_encode(int block, uint64_t offset) noexcept
{
    return (offset << 20u) | static_cast<uint32_t>(block + 1);
}

constexpr void pso_ref_decode(uint64_t ref, int& block, uint64_t& offset) noexcept
{
    block = static_cast<int>(ref & 0xFFFFFull) - 1;
    offset = (ref >> 20u) & 0xFFFFFFFFFull;
}

[[nodiscard]] constexpr bool pso_is_ref(uint64_t ref) noexcept
{
    return (ref & 0x00FFFFFFFFFFFFFFull) != 0ull;
}

[[nodiscard]] constexpr bool pso_is_list_type(uint8_t type) noexcept
{
    return type == 82u || type == 92u || type == 113u;
}

[[nodiscard]] constexpr uint32_t pso_plain_size(uint8_t type) noexcept
{
    switch (type) {
    case 48u: case 7u: case 66u: case 8u: case 79u: case 12u: case 22u: case 23u:
        return 8u;
    case 49u: case 51u: case 52u:
        return 16u;
    case 50u:
        return 12u;
    case 53u:
        return 48u;
    case 54u:
        return 64u;
    case 1u: case 16u: case 17u: case 98u:
        return 1u;
    case 18u: case 19u: case 32u: case 97u:
        return 2u;
    case 20u: case 21u: case 33u: case 74u: case 75u: case 77u: case 96u:
        return 4u;
    default:
        return 0u;
    }
}

[[nodiscard]] bool modshop_prologue_matches(const void* code,
                                            std::size_t code_size,
                                            std::span<const uint8_t> expected) noexcept;

// Binary layout structs matching VI 1.0.2.1 PSO table metadata.
struct PsoMember {
    uint32_t name = 0u;
    uint32_t offset = 0u;
    uint8_t  type = 0u;
    uint8_t  sub = 0u;
    uint16_t element = 0u;
    uint32_t extra = 0u;
};
static_assert(sizeof(PsoMember) == 16u);
static_assert(offsetof(PsoMember, name) == 0u);
static_assert(offsetof(PsoMember, offset) == 4u);
static_assert(offsetof(PsoMember, type) == 8u);
static_assert(offsetof(PsoMember, sub) == 9u);
static_assert(offsetof(PsoMember, element) == 10u);
static_assert(offsetof(PsoMember, extra) == 12u);

struct PsoShape {
    uint32_t name = 0u;
    uint32_t reserved0 = 0u;
    uint64_t reserved1 = 0u;
    const PsoMember* members = nullptr;
    uint32_t size = 0u;
    uint16_t reserved2 = 0u;
    uint16_t count = 0u;
};
static_assert(sizeof(PsoShape) == 32u);
static_assert(offsetof(PsoShape, name) == 0u);
static_assert(offsetof(PsoShape, members) == 16u);
static_assert(offsetof(PsoShape, size) == 24u);
static_assert(offsetof(PsoShape, count) == 30u);

struct PsoBlock {
    uint32_t kind = 0u;
    uint32_t size = 0u;
    uint8_t* at = nullptr;
};
static_assert(sizeof(PsoBlock) == 16u);
static_assert(offsetof(PsoBlock, kind) == 0u);
static_assert(offsetof(PsoBlock, size) == 4u);
static_assert(offsetof(PsoBlock, at) == 8u);

// Raw game Tables header offsets (0x50 bytes observed in 1.0.2.1 fix/copy prologues).
inline constexpr std::size_t kPsoGameTablesMinSize      = 0x50u;
inline constexpr std::size_t kPsoGameTablesRootOff      = 0x20u;
inline constexpr std::size_t kPsoGameTablesShapesOff    = 0x28u;
inline constexpr std::size_t kPsoGameTablesEnumsOff     = 0x30u;
inline constexpr std::size_t kPsoGameTablesBlocksOff    = 0x38u;
inline constexpr std::size_t kPsoGameTablesShapeCntOff  = 0x48u;
inline constexpr std::size_t kPsoGameTablesEnumCntOff   = 0x4Au;
inline constexpr std::size_t kPsoGameTablesBlockCntOff  = 0x4Cu;

struct PsoTables {
    uint64_t root = 0u;
    const PsoShape* shapes = nullptr;
    uint16_t shape_count = 0u;
    PsoBlock* blocks = nullptr;
    uint16_t block_count = 0u;
    void* game_tables = nullptr; // optional raw 0x50+ game header updated on commit/put_back
};

// Maps a live raw game Tables* buffer (at least 0x50 bytes) into a PsoTables view.
// Uses std::memcpy for all header reads. Returns false if malformed or root is not a ref.
[[nodiscard]] bool pso_view_game_table(void* game_tables, PsoTables& view) noexcept;

enum class PsoStatus : uint8_t {
    committed = 0u, // rows published into lifetime allocation
    skipped   = 1u, // duplicate keys only, nothing new added
    rejected  = 2u, // schema/bounds failure, table untouched
    nomemory  = 3u, // allocator returned null, table untouched
};

struct PsoFailure {
    PsoStatus status = PsoStatus::rejected;
    char reason[160]{};
};

struct PsoSwap {
    uint32_t from = 0u;
    uint32_t to = 0u;
};

class PsoTableEditor;

using PsoEachFn = void (*)(PsoTableEditor& editor,
                           uint32_t shape,
                           uint8_t* bytes,
                           uint32_t size,
                           void* user);

struct PsoEditRules {
    const PsoSwap* swaps = nullptr;
    int swap_count = 0;
    PsoEachFn each = nullptr;
    void* user = nullptr;
};

struct PsoListView {
    uint8_t  list_type = 0u;
    uint8_t  header_size = 0u;
    uint64_t header_off = 0u;  // byte offset inside parent block
    uint64_t ref = 0u;
    int      elem_block = -1;
    uint64_t elem_off = 0u;
    uint32_t count = 0u;
    uint32_t stride = 0u;
    uint32_t elem_shape = 0u;  // 0 for plain values or ref lists
    uint32_t elem_kind = 0u;   // block kind for grown appends
    bool     is_refs = false;
    bool     empty = true;
};

struct PsoPricePatchSite {
    uint32_t item_hash = 0u;
    int      grown_index = -1;
    uint64_t grown_offset = 0u;
    uint8_t* published_addr = nullptr; // populated on commit
};

struct PsoCommit {
    struct Undo {
        uint8_t* where = nullptr;
        uint8_t  size = 0u;
        uint8_t  bytes[16]{};
    };

    PsoTables* table = nullptr;
    void*      game_tables = nullptr;
    PsoBlock*  old_blocks = nullptr;
    uint16_t   old_count = 0u;
    PsoBlock*  published = nullptr;
    uint8_t*   keep = nullptr;
    std::size_t keep_bytes = 0u;
    Undo*      undo = nullptr;
    int        undo_count = 0;
    int        new_blocks = 0;
    std::vector<PsoPricePatchSite> price_sites;

    void put_back(bool restore_headers) noexcept;
};

using PsoAlloc = void* (*)(std::size_t bytes, void* user) noexcept;

class PsoTableEditor {
public:
    explicit PsoTableEditor(PsoTables& table) noexcept;
    ~PsoTableEditor() noexcept = default;

    PsoTableEditor(const PsoTableEditor&) = delete;
    PsoTableEditor& operator=(const PsoTableEditor&) = delete;

    [[nodiscard]] bool failed() const noexcept { return failed_; }
    [[nodiscard]] const char* failure_reason() const noexcept { return failure_reason_; }
    [[nodiscard]] uint32_t duplicate_skips() const noexcept { return skipped_duplicates_; }
    [[nodiscard]] const PsoTables& table() const noexcept { return table_; }

    void fail(const char* reason) noexcept;

    [[nodiscard]] const PsoShape* find_shape(uint32_t shape_hash) const noexcept;
    [[nodiscard]] const PsoMember* find_member(const PsoShape& shape,
                                               uint32_t member_hash) const noexcept;
    [[nodiscard]] const PsoMember* first_field(const PsoShape& shape) const noexcept;

    [[nodiscard]] bool valid_block(int block) const noexcept;
    [[nodiscard]] uint32_t block_kind(int block) const noexcept;
    [[nodiscard]] uint32_t block_size(int block) const noexcept;

    [[nodiscard]] bool read_now(int block, uint64_t offset, void* out, std::size_t size);
    [[nodiscard]] bool list_view(uint32_t shape_hash, int block, uint64_t record_off,
                                 uint32_t list_name, PsoListView& out);
    [[nodiscard]] bool find_key(uint32_t shape_hash, int block, uint64_t record_off,
                                uint32_t list_name, uint64_t key, uint32_t* out_index = nullptr);

    // Walks embedded structs (type 5, depth < max_depth, skipping member 0x100)
    // to locate all instances of target_shape inside (shape_hash, block, record_off).
    struct RecordPlace {
        uint32_t shape = 0u;
        int      block = -1;
        uint64_t offset = 0u;
    };
    void find_places(uint32_t shape_hash, int block, uint64_t record_off,
                     uint32_t target_shape, std::vector<RecordPlace>& out,
                     int max_depth = 6);

    uint64_t append(uint32_t kind, const void* data, std::size_t size);
    void change(int block, uint64_t offset, const void* bytes, uint8_t size);
    void insert(uint32_t shape_hash, int block, uint64_t record_off,
                uint32_t list_name, uint32_t index,
                const void* elements, uint32_t count);

    // Clones a sorted row (keyed by little-endian u64 at offset 0).
    // Returns true when cloned, false when to_key is already present (duplicate skip)
    // or on error (check failed()).
    bool clone_row(uint32_t shape_hash, int block, uint64_t record_off,
                   uint32_t list_name, uint64_t from_key, uint64_t to_key,
                   const PsoEditRules& rules);
    bool clone_row(uint32_t shape_hash, int block, uint64_t record_off,
                   uint32_t list_name, uint64_t from_key, uint64_t to_key,
                   const PsoSwap* swaps, int swap_count);

    // Clones children of an existing sorted row so it owns unshared copies,
    // applies rules, and stages <= 16-byte updates back to the row.
    bool replace_row(uint32_t shape_hash, int block, uint64_t record_off,
                     uint32_t list_name, uint64_t key,
                     const PsoEditRules& rules);

    uint64_t copy_below(uint64_t ref, const PsoEditRules* rules = nullptr, int depth = 0);
    bool copy_inside(const PsoShape& shape, uint8_t* record_bytes,
                     const PsoEditRules* rules = nullptr, int depth = 0);

    // Inserts a u32 value into a sorted u32 list if not already present.
    // Returns true if inserted, false if already present or failed.
    bool insert_sorted_u32(uint32_t shape_hash, int block, uint64_t record_off,
                           uint32_t list_name, uint32_t value);

    // Inserts a record (sorted by leading u32 key) if not already present.
    bool insert_sorted_record_u32(uint32_t shape_hash, int block, uint64_t record_off,
                                  uint32_t list_name, uint32_t key,
                                  const void* record_bytes, uint32_t record_size);

    // Tracks a u32 price field inside a grown buffer (offset relative to record start
    // is converted on commit to the published lifetime pointer).
    void record_price_offset_in_current(uint32_t item_hash, uint32_t offset_in_record);

    // Commits staged changes and grown blocks into one lifetime allocation.
    // On failure or skip, frees temporary buffers and leaves table untouched.
    [[nodiscard]] PsoStatus commit(PsoAlloc alloc, void* user,
                                   PsoCommit& out, PsoFailure& fail);

private:
    struct GrownBlock {
        uint32_t kind = 0u;
        std::vector<uint8_t> data;
    };

    struct PendingChange {
        uint8_t* where = nullptr;
        int      block = -1;
        uint64_t offset = 0u;
        uint8_t  size = 0u;
        uint8_t  bytes[16]{};
    };

    struct PendingRecordPrice {
        uint32_t item_hash = 0u;
        uint32_t offset_in_record = 0u;
    };

    bool write_list_header(int block, uint64_t header_off, uint8_t list_type,
                           uint64_t ref, uint32_t count);
    bool read_list_from_bytes(const PsoShape& parent_shape, const uint8_t* record_bytes,
                              const PsoMember& member, PsoListView& out);
    void find_places_impl(const PsoShape& shape, int block, uint64_t offset,
                          uint32_t target_shape, std::vector<RecordPlace>& out,
                          int depth, int max_depth);
    void clear_scratch() noexcept;

    PsoTables& table_;
    std::vector<GrownBlock> grown_;
    std::vector<PendingChange> changes_;
    std::vector<PsoPricePatchSite> staged_price_sites_;
    std::vector<PendingRecordPrice> current_record_prices_;
    uint32_t skipped_duplicates_ = 0u;
    bool failed_ = false;
    char failure_reason_[160]{};
};

// Declarative ModShop data model.
struct ModShopTab {
    std::string id;
    std::string label;
    uint32_t tab_hash = 0u;
    uint32_t parent_hash = kModShopBodyworkPage;
    uint32_t shop_hash = kModShopCarShop;
    uint32_t list_hash = 0u;
    std::vector<uint32_t> allow_models;
    std::vector<uint32_t> deny_models;
};

struct ModShopMetalBox {
    uint32_t id = 0u;
    uint32_t part = 0u;
    uint8_t  place = 0u; // 0 = custom AABB, 1 = front third, 2 = rear third
    float    share = 0.33f;
    float    strength = 8.0f;
    float    low[3]{};
    float    high[3]{};
};

struct ModShopPart {
    std::string id;
    std::string grade;
    std::string tab_id;
    std::string label;
    uint32_t item = 0u;
    uint32_t part = 0u;
    uint32_t slot = 0u;
    uint32_t list = 0u;
    uint32_t category = 0u;
    uint32_t fits = 0u;
    uint32_t name_label = 0u;
    uint32_t about_label = 0u;
    uint32_t price = 0u;
    bool     has_price = false;
    float    strength = 0.0f;
    bool     has_strength = false;
    float    share = 0.0f;
    bool     has_share = false;
    float    coverage = 1.0f;
    float    dent_scale = 1.0f;
    bool     stock_part = false;
    bool     clone_from_glass_list = false;
    bool     replace_existing = false;
    uint32_t offer_group = 0u;
    uint32_t offer_anchor = 0u;
    uint32_t offer_after = 0u;
    std::vector<uint32_t> allow_models;
    std::vector<uint32_t> deny_models;
};

struct ModShopMod {
    std::string id;
    std::string source_path;
    std::int64_t load_order = 0;
    uint32_t shop = kModShopCarShop;
    uint32_t tab = 0u;
    uint32_t tab_parent = kModShopBodyworkPage;
    std::string tab_label;
    std::vector<ModShopTab> tabs;
    std::vector<ModShopPart> parts;
    std::vector<ModShopMetalBox> boxes;
    std::vector<uint32_t> categories_with_glass;
    std::vector<uint32_t> categories_without_glass;
    std::vector<uint64_t> models;
    std::vector<std::pair<std::string, std::string>> labels;
};

struct ModShopScanIssue {
    std::string source;
    std::string reason;
};

struct ModShopScanReport {
    std::size_t loaded_mods = 0u;
    std::size_t skipped_duplicates = 0u;
    std::vector<ModShopScanIssue> issues;
};

// Strict declarative .modshop.json parser (64 KiB cap, max nesting depth 8,
// rejects BOM, overlong UTF-8, raw U+0000 in keys, __proto__, duplicate keys,
// non-finite floats, invalid ranges). Supports both `schema: "vise.modshop.v1"`
// and compact `version: 1` manifests.
[[nodiscard]] bool parse_modshop_json(std::string_view json,
                                      ModShopMod& out,
                                      std::string& error,
                                      std::string_view fallback_id = {});

// Validates a relative .modshop.json path (no .., no absolute path, ends with
// .modshop.json).
[[nodiscard]] bool validate_modshop_relative_path(std::string_view rel_path,
                                                  std::string* error = nullptr);

class ModShopRegistry {
public:
    ModShopRegistry() noexcept;
    ~ModShopRegistry() noexcept;

    ModShopRegistry(const ModShopRegistry&) = delete;
    ModShopRegistry& operator=(const ModShopRegistry&) = delete;

    // Adds a declarative mod (owner 0). Returns false if hooks already ran,
    // id already queued, or a part key repeats inside mod.
    bool add(ModShopMod mod, std::string& error);

    // Parses JSON and adds it as a declarative mod.
    bool add_json(std::string_view json,
                  std::string& error,
                  std::string_view fallback_id = {},
                  std::int64_t load_order = 0);

    // Scans active packages under `packages_dir` (both declared `modshop` lists
    // in vise.mod.json and fallback `packages/<id>/modshop/*.modshop.json`) and
    // loose `mods/modshop/*.modshop.json` under `root_dir`, sorted stably by
    // (load_order, id, source_path).
    ModShopScanReport scan_and_load(const std::filesystem::path& root_dir,
                                    const std::filesystem::path& packages_dir);

    void clear_owner(std::string_view mod_id);
    uint32_t clear_owner(uint64_t owner_tag) noexcept;
    void clear_all() noexcept;

    // Fast check called from the startup reader detours.
    [[nodiscard]] bool has_work(const PsoTables& table,
                                uint32_t* out_root_kind = nullptr) const noexcept;

    // Applies all queued mods to `table`, one transaction per mod.
    // Returns successful commits so the detour can call put_back in reverse order.
    std::vector<PsoCommit> apply(PsoTables& table,
                                 uint32_t root_kind,
                                 PsoAlloc alloc,
                                 void* user,
                                 bool in_place = true);

    // Applies declared text labels once the game text-label native is active.
    void apply_labels(TextLabelsNative& labels);

    // Live runtime price update for in-place published price sites.
    bool set_price(uint32_t item_hash, uint32_t price) noexcept;
    bool get_price(uint32_t item_hash, uint32_t& out_price) const noexcept;
    bool has_part(uint32_t part_hash) const noexcept;

    // Installs 1.0.2.1 startup PSO reader hooks (copy first, then fix) with
    // 64-byte prologue verification and 16-byte safe steal via InlineHook.
    // Off Windows x64, sets status to "offline" and returns false.
    bool install_hooks(void* image_base,
                       uint32_t image_size,
                       uint32_t coff_timestamp,
                       std::string* out_error = nullptr,
                       bool install_even_if_empty = false);
    void uninstall_hooks_keep_trampoline() noexcept;

    [[nodiscard]] bool hooks_installed() const noexcept;
    [[nodiscard]] bool is_available() const noexcept;
    [[nodiscard]] const char* status_string() const noexcept;
    [[nodiscard]] vise_modshop_stats_v1 get_stats() const noexcept;

    // Default is 100 (spec §2.9). Tests may lower this for small synthetic vehicle fixtures.
    void set_min_vehicle_block_count(uint16_t min_blocks) noexcept;

    [[nodiscard]] const vise_modshop_api_v1* api() noexcept;

private:
    struct RegisteredPart {
        std::string id;
        std::string mod_id;
        std::string label;
        uint64_t owner_tag = 0u;
        uint32_t item_hash = 0u;
        uint32_t part_hash = 0u;
        uint32_t slot_hash = 0u;
        uint32_t shop_hash = 0u;
        uint32_t list_hash = 0u;
        uint32_t price = 0u;
        bool     has_price = false;
        float    strength = 0.0f;
        bool     has_strength = false;
        float    dent_scale = 1.0f;
        float    coverage = 1.0f;
        bool     installed = false;
        std::string reason;
    };

    struct LivePriceSite {
        uint32_t item_hash = 0u;
        uint8_t* addr = nullptr;
        uint32_t last_price = 0u;
    };

    struct ProvenanceEntry {
        std::string mod_id;
        uint32_t root_kind = 0u;
        uint64_t key = 0u;
        uint32_t record_kind = 0u;
    };

    bool apply_mod_to_table(const ModShopMod& mod,
                            PsoTables& table,
                            uint32_t root_kind,
                            PsoAlloc alloc,
                            void* user,
                            bool in_place,
                            PsoCommit& out_commit,
                            PsoStatus& out_status,
                            uint32_t& out_edit_bits,
                            uint32_t& out_duplicates);

    static bool build_prices(const ModShopMod& mod, PsoTableEditor& ed);
    static bool build_unlocks(const ModShopMod& mod, PsoTableEditor& ed);
    static bool build_items(const ModShopMod& mod, PsoTableEditor& ed);
    static bool build_shop(const ModShopMod& mod, PsoTableEditor& ed);
    static bool build_parts(const ModShopMod& mod, PsoTableEditor& ed);
    static bool build_cars(const ModShopMod& mod, PsoTableEditor& ed);

    static void fill_part_status(const RegisteredPart& part,
                                 bool available,
                                 vise_modshop_part_status_v1& out) noexcept;

    // C-ABI thunks.
    static int32_t VISE_CALL api_is_available(void* ctx) noexcept;
    static vise_status_t VISE_CALL api_status(void* ctx, char* out_buf, uint32_t buf_cap) noexcept;
    static vise_status_t VISE_CALL api_list_registered(void* ctx,
                                                       vise_modshop_part_status_v1* out,
                                                       uint32_t cap,
                                                       uint32_t* out_count) noexcept;
    static vise_status_t VISE_CALL api_list_shop_items(void* ctx,
                                                       uint32_t shop_hash,
                                                       vise_modshop_part_status_v1* out,
                                                       uint32_t cap,
                                                       uint32_t* out_count) noexcept;
    static vise_status_t VISE_CALL api_get_part_status(void* ctx,
                                                       const char* id,
                                                       vise_modshop_part_status_v1* out) noexcept;
    static vise_status_t VISE_CALL api_apply_declarative(void* ctx,
                                                         const char* json_utf8,
                                                         uint32_t json_len,
                                                         char* out_error,
                                                         uint32_t error_cap) noexcept;
    static vise_status_t VISE_CALL api_register_part(void* ctx,
                                                     uint64_t owner_tag,
                                                     const vise_modshop_part_register_v1* part) noexcept;
    static vise_status_t VISE_CALL api_remove_part(void* ctx,
                                                   uint64_t owner_tag,
                                                   const char* id) noexcept;
    static uint32_t VISE_CALL api_clear_owner(void* ctx, uint64_t owner_tag) noexcept;
    static vise_status_t VISE_CALL api_stats(void* ctx, vise_modshop_stats_v1* out) noexcept;
    static int32_t VISE_CALL api_set_price(void* ctx, uint32_t item_hash, uint32_t price) noexcept;
    static int32_t VISE_CALL api_get_price(void* ctx, uint32_t item_hash, uint32_t* out_price) noexcept;
    static int32_t VISE_CALL api_has_part(void* ctx, uint32_t part_hash) noexcept;

#if (defined(_WIN32) && (defined(_M_X64) || defined(__x86_64__))) || defined(PENGVIN_NATIVE)
    using PsoReaderFn = uint64_t(VISE_GAME_CALL*)(void** file, void* out, uint64_t flag);
    static uint64_t VISE_GAME_CALL copy_detour(void** file, void* out, uint64_t flag) noexcept;
    static uint64_t VISE_GAME_CALL fix_detour(void** file, void* out, uint64_t flag) noexcept;
    uint64_t handle_reader_detour(void** file, void* out, uint64_t flag,
                                  bool in_place, PsoReaderFn original) noexcept;
#endif

    mutable std::recursive_mutex mutex_;
    std::vector<ModShopMod> mods_;
    std::vector<RegisteredPart> parts_;
    std::vector<LivePriceSite> live_price_sites_;
    std::vector<ProvenanceEntry> provenance_;
    std::vector<uint32_t> replaced_keys_;

    uint16_t min_vehicle_blocks_ = 100u;
    uint32_t files_edited_ = 0u;
    uint32_t files_skipped_ = 0u;
    uint32_t files_rejected_ = 0u;
    uint32_t duplicate_rows_ = 0u;
    uint32_t reader_calls_ = 0u;
    uint32_t edited_mask_ = 0u;

    std::atomic<bool> hooks_installed_{false};
    std::atomic<bool> reader_seen_{false};
    std::string status_reason_ = "offline";

    InlineHook copy_hook_{};
    InlineHook fix_hook_{};
#if (defined(_WIN32) && (defined(_M_X64) || defined(__x86_64__))) || defined(PENGVIN_NATIVE)
    std::atomic<uint32_t> copy_entered_{0u};
    std::atomic<void*> copy_trampoline_{nullptr};
    std::atomic<void*> fix_trampoline_{nullptr};
#if defined(PENGVIN_NATIVE)
    void* copy_site_ = nullptr;
    void* fix_site_ = nullptr;
#endif
#endif

    vise_modshop_api_v1 api_table_{};
};

} // namespace vise::core

#endif
