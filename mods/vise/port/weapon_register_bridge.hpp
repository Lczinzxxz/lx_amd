// Upstream's WeaponRegisterBridge (core/src/core_dll.cpp, VISE 0.9.7) on PengVIn: standalone
// weapons and weaponspecs for vise.weapon.register. It clones the stock template's CWeaponInfo
// and weaponspec rows into blocks from the title's own allocator, publishes sorted offset tables
// (vise::core::WeaponRegistry), then has the native item store clone the template item record and
// UI data, swap the icon key and serve the label through the title's text paths.
//
// The bridge is upstream's, member for member. What core_dll.cpp reaches through its own globals
// (g_game_ui's text overrides, native_item_register_labeled, the runtime log) comes in through
// WeaponBridgeServices, so the bridge links on its own (tests/weapon_register_host.cpp);
// weapon_register_platform.cpp fills them in for the game. Image reads stay upstream's guarded
// reads, after the host's memory.is_readable has passed the address.
#pragma once

#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/weapon_register.hpp>

#include <array>
#include <cstddef>
#include <cstdint>
#include <string_view>

namespace vise::port {

struct WeaponBridgeServices {
    // vise::core::native_item_register_labeled (native_items.hpp).
    using RegisterLabeledFn = int32_t (*)(uint32_t hash, uint32_t template_hash, const char* label,
                                          uint64_t template_icon_key, uint64_t icon_key,
                                          uint32_t* out_label_text,
                                          uint32_t* out_icon_swapped) noexcept;
    // vise::core::game_ui_text_override on upstream's g_game_ui.
    using TextOverrideFn = vise_status_t (*)(void* ctx, uint32_t hash, const char* text) noexcept;
    // The host's memory.is_readable.
    using ReadableFn = bool (*)(uintptr_t address, size_t size) noexcept;
    using LogFn = void (*)(vise_log_level_t level, std::string_view message) noexcept;

    RegisterLabeledFn register_labeled = nullptr;
    TextOverrideFn text_override = nullptr;
    void* text_ctx = nullptr;
    ReadableFn readable = nullptr;
    LogFn log = nullptr;
};

struct WeaponRegisterBridge {
    static constexpr uint32_t kGameAllocRva = 0x4D9C140u; // 0x04D9C140, (align, size) -> ptr
    static constexpr std::array<uint8_t, 10> kGameAllocBytes{
        0x48, 0x89, 0xC8, 0x48, 0x89, 0xD1, 0x48, 0x89, 0xC2, 0xE9};
    // The title's code: Microsoft x64 calling convention.
    using GameAllocFn = void* (VISE_GAME_CALL*)(uint64_t align, uint64_t size);

    struct ReadyWork {
        const WeaponRegisterBridge* self = nullptr;
        bool ready = false;
    };
    struct RegisterWork {
        WeaponRegisterBridge* self = nullptr;
        vise::core::WeaponRegisterRequest request{};
        vise::core::WeaponInfoRecord record{};
        vise_status_t status = VISE_ERR_INTERNAL;
    };
    struct RestoreWork {
        WeaponRegisterBridge* self = nullptr;
    };

    WeaponBridgeServices services{};
    uint64_t image_base = 0u;
    uint32_t image_size = 0u;
    bool alloc_ok = false;
    GameAllocFn alloc_fn = nullptr;
    vise::core::WeaponRegistry registry{};
    vise_weapon_api_v1 api_table{};
    uint64_t last_label_tick_ms = 0u;

    explicit WeaponRegisterBridge(const WeaponBridgeServices& with) noexcept;
    ~WeaponRegisterBridge() noexcept { shutdown(); }

    WeaponRegisterBridge(const WeaponRegisterBridge&) = delete;
    WeaponRegisterBridge& operator=(const WeaponRegisterBridge&) = delete;

    void locate(uint64_t base, uint32_t size) noexcept;
    void shutdown() noexcept;
    // Script thread, at most once a second: gives registered labels their words again.
    void tick() noexcept;
    const vise_weapon_api_v1* api() noexcept { return &api_table; }

    // Must run under invoke_guarded. Reads the catalog globals and checks the two headers; fills
    // the view with the live allocator and item hook.
    bool resolve_live(vise::core::WeaponTablesView& view) const noexcept;
    static bool sane(const void* pointer) noexcept;
    static bool header_usable(const vise::core::WeaponCatalogHeader* header) noexcept;

private:
    void log(vise_log_level_t level, std::string_view message) const noexcept;
    void log_fault(std::string_view prefix, const void* target,
                   const vise::core::FaultReport& report) const noexcept;
    vise_status_t text_override(uint32_t hash, const char* text) const noexcept;
    bool code_bytes_match(uintptr_t address) const noexcept;
    bool image_slot_readable(uint32_t rva) const noexcept;

    static void* live_alloc(void* user, size_t size) noexcept;
    static vise_status_t live_item_hook(void* user, const vise::core::WeaponItemHookRequest& request,
                                        vise::core::WeaponItemHookResult& result) noexcept;
    static void ready_thunk(void* user);
    static void register_thunk(void* user);
    static void restore_thunk(void* user);

    vise_status_t register_live(const vise_weapon_register_v1& item,
                                vise_weapon_info_v1& out) noexcept;

    static vise_status_t VISE_CALL c_register_weapon(void* ctx,
                                                     const vise_weapon_register_v1* request,
                                                     vise_weapon_info_v1* out) noexcept;
    static int32_t VISE_CALL c_is_registered(void* ctx, uint32_t weapon_or_spec_hash) noexcept;
    static uint32_t VISE_CALL c_registered_count(void* ctx) noexcept;
    static vise_status_t VISE_CALL c_list_registered(void* ctx, vise_weapon_info_v1* out,
                                                     uint32_t cap, uint32_t* out_count) noexcept;
    static int32_t VISE_CALL c_is_available(void* ctx) noexcept;
};

} // namespace vise::port
