// Standalone weapon registration on PengVIn: core_dll.cpp's weapon_register_bridge wiring
// (VISE 0.9.7). See weapon_register_platform.hpp.
#include "weapon_register_platform.hpp"

#include "pengvin_host.hpp"
#include "weapon_register_bridge.hpp"

#include <vise/game_ui_runtime.hpp>
#include <vise/native_items.hpp>
#include <vise/weapon_register.hpp>

#include <atomic>
#include <string>

extern "C" vise_status_t vise_luau_set_weapon_bridge(const vise_weapon_api_v1* bridge);

namespace vise::port {
namespace {

std::atomic<WeaponRegisterBridge*> g_weapon_register_bridge{nullptr};
WeaponPlatformLogFn g_log = nullptr;
bool g_luau_weapon_bound = false;

void log(vise_log_level_t level, std::string_view message) noexcept
{
    if (g_log)
        g_log(level, message);
}

// Upstream: vise::core::game_ui_text_override(g_game_ui, hash, text).
vise_status_t text_override(void* ctx, uint32_t hash, const char* text) noexcept
{
    if (!ctx)
        return VISE_ERR_UNAVAILABLE;
    return vise::core::game_ui_text_override(*static_cast<vise::core::GameUiRuntime*>(ctx), hash,
                                             text);
}

bool host_readable(uintptr_t address, size_t size) noexcept
{
    const pengvin_host_api_t* host = pengvin_vise_host();
    return host && host->memory.is_readable && host->memory.is_readable(address, size);
}

int32_t register_labeled_bridge(uint32_t hash, uint32_t template_hash, const char* label,
                                uint64_t template_icon_key, uint64_t icon_key,
                                uint32_t* out_label_text, uint32_t* out_icon_swapped) noexcept
{
    return vise::core::native_item_register_labeled(hash, template_hash, label, template_icon_key,
                                                    icon_key, out_label_text, out_icon_swapped,
                                                    nullptr);
}

} // namespace

void weapon_register_platform_init(uint64_t image_base, uint32_t image_size, bool locate_1021,
                                   vise::core::GameUiRuntime* game_ui,
                                   WeaponPlatformLogFn log_fn) noexcept
{
    weapon_register_platform_shutdown();
    g_log = log_fn;
    WeaponBridgeServices services{};
    services.register_labeled = &register_labeled_bridge;
    services.text_override = &text_override;
    services.text_ctx = game_ui;
    services.readable = &host_readable;
    services.log = log_fn;
    auto* bridge = new (std::nothrow) WeaponRegisterBridge(services);
    if (!bridge) {
        log(VISE_LOG_WARN, "weapon catalog: out of memory; vise.weapon.register is unavailable");
        return;
    }
    // core_dll.cpp: weapon_register_bridge.locate(matched_base, image_size) on build 1.0.2.1.
    if (locate_1021)
        bridge->locate(image_base, image_size);
    g_weapon_register_bridge.store(bridge, std::memory_order_release);
}

void weapon_register_platform_bind_luau() noexcept
{
    WeaponRegisterBridge* bridge = g_weapon_register_bridge.load(std::memory_order_acquire);
    if (!bridge)
        return;
    try {
        const vise_status_t bound = vise_luau_set_weapon_bridge(bridge->api());
        if (bound == VISE_OK) {
            g_luau_weapon_bound = true;
            const auto* weapon_api = bridge->api();
            const bool weapon_ready =
                weapon_api->is_available && weapon_api->is_available(weapon_api->ctx) != 0;
            log(VISE_LOG_INFO, std::string("Luau weapon catalog bridge bound (ready=") +
                                   (weapon_ready ? "yes" : "no") + ")");
        } else {
            log(VISE_LOG_WARN, std::string("Luau weapon catalog bridge refused (status=") +
                                   vise_status_name(bound) + ")");
        }
    } catch (...) {
    }
}

void weapon_register_platform_tick() noexcept
{
    if (WeaponRegisterBridge* bridge = g_weapon_register_bridge.load(std::memory_order_acquire))
        bridge->tick();
}

void weapon_register_platform_shutdown() noexcept
{
    if (g_luau_weapon_bound) {
        (void)vise_luau_set_weapon_bridge(nullptr);
        g_luau_weapon_bound = false;
    }
    // core_dll.cpp: g_weapon_register_bridge = nullptr; weapon_register_bridge.shutdown(); and
    // the bridge goes out of scope with the session.
    WeaponRegisterBridge* bridge =
        g_weapon_register_bridge.exchange(nullptr, std::memory_order_acq_rel);
    if (bridge) {
        bridge->shutdown();
        delete bridge;
    }
}

} // namespace vise::port
