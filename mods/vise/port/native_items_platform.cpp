// PengVIn port: what upstream core_dll.cpp does for the clothing natives (register, keep each
// tick, tear down), and the host calls they use in place of Windows: their hooks as links in
// PengVIn's detour chains, and their preload list in VISE's data folder.
#include "native_items_platform.hpp"

#include "native_clothing_hooks.hpp"
#include "native_clothing_win32.hpp"
#include "pengvin_host.hpp"

#include <vise/native_counter.hpp>
#include <vise/native_items.hpp>
#include <vise/native_store.hpp>
#include <vise/vehicle_kits.hpp>
#include <vise/vehicle_shop_event.hpp>

#include <atomic>
#include <cstdint>
#include <string>
#include <type_traits>

extern "C" const char* pengvin_vise_data_dir() noexcept;

namespace vise::port {
namespace native_clothing {
namespace {

HookLinks g_links;

} // namespace

bool hook_install(const void* key, void* target, void* detour, std::span<const uint8_t> expected,
                  std::atomic<void*>& original, std::string& error)
{
    // The chain writes the original as a plain pointer-sized word, as upstream's JumpHook
    // publishes its trampoline into the same atomic.
    static_assert(sizeof(std::atomic<void*>) == sizeof(uintptr_t) && std::atomic<void*>::is_always_lock_free);
    const pengvin_host_api_t* const host = PENGVIN_VISE_HOST_WITH(detours);
    if (host == nullptr) {
        error = "this PengVIn has no detour chains (mod ABI 1.6)";
        return false;
    }
    const uint32_t code = g_links.install(host->detours, key, reinterpret_cast<uintptr_t>(target), expected,
                                          reinterpret_cast<uintptr_t>(detour), reinterpret_cast<uintptr_t*>(&original));
    if (code != PENGVIN_HOOK_OK) {
        error = refusal_text(code);
        return false;
    }
    return true;
}

bool hook_remove(const void* key) noexcept
{
    if (!g_links.installed(key))
        return true;
    const pengvin_host_api_t* const host = PENGVIN_VISE_HOST_WITH(detours);
    return host != nullptr && g_links.remove(host->detours, key);
}

bool hook_installed(const void* key) noexcept
{
    return g_links.installed(key);
}

std::wstring preload_file_path()
{
    const char* const dir = pengvin_vise_data_dir();
#ifdef _WIN32
    if (dir == nullptr || *dir == '\0')
        return {};
    std::string path(dir);
    if (path.back() != '/' && path.back() != '\\')
        path += '\\';
    path += "vise_item_preload.txt";
    return wide_from_utf8(path);
#else
    if (dir == nullptr || *dir != '/')
        return {};
    std::string path(dir);
    if (path.back() != '/' && path.back() != '\\')
        path += '/';
    path += "vise_item_preload.txt";
    return wide_from_utf8(path);
#endif
}

} // namespace native_clothing

void native_clothing_init(vise::core::NativeRegistry& registry, uint64_t image_base, uint32_t image_size,
                          bool wardrobe_resolved, NativeClothingThreadReady thread_ready,
                          NativeClothingLog log) noexcept
{
    if (!wardrobe_resolved || image_base == 0u || image_size == 0u)
        return;
    const auto base = static_cast<uintptr_t>(image_base);
    if (vise::core::register_native_items(registry, base, image_size, thread_ready, log) == VISE_OK && log)
        log(false, "VISE::_ITEM_INFO_ADD / _WARDROBE_GRANT / _WARDROBE_SLOT_OF / _ITEM_SET_ADD_LIKE / "
                   "_ITEM_SET_ADD_SECTION / _TEXT_SET / _ITEM_SET_NAME / _GAME_MEMORY / _ITEM_OWN_KIT ready");
    if (vise::core::register_native_store(registry, base, image_size, thread_ready, log) == VISE_OK && log)
        log(false, "VISE::_ITEM_COST_SET / _ITEM_COST_CLEAR / _STORE_ITEM_ADD / _ITEM_SET_ADD_TO_NODE / "
                   "_STORE_ITEM_INFO / _STORE_ITEM_SHOW ready");
    if (vise::core::register_vehicle_kits(registry, base, image_size, thread_ready, log) == VISE_OK && log)
        log(false, "VISE::_VEHICLE_KIT_ADD ready");
    if (vise::core::register_native_counter(registry, base, image_size, thread_ready, log) == VISE_OK && log)
        log(false, "VISE::_STORE_RACKS_WATCH / _STORE_COUNTER_OPEN ready");
}

void native_items_keep() noexcept
{
    vise::core::keep_native_items();
}

void native_store_keep() noexcept
{
    vise::core::keep_native_store();
    vise::core::keep_vehicle_kits();
    vise::core::free_replaced_item_tables();
}

void native_clothing_shutdown() noexcept
{
    // core_dll.cpp: NativeClothingTeardown::stop(false) once the script hook is out, then, after
    // the bridges, restore_native_clothing_arrays() again, which also forgets what it could not put back.
    vise::core::shutdown_vehicle_kits();
    vise::core::shutdown_native_counter();
    vise::core::shutdown_native_store();
    vise::core::shutdown_native_items();
    vise::core::shutdown_vehicle_shop_event();
    vise::core::restore_native_clothing_arrays(false);
    vise::core::restore_native_clothing_arrays();
}

} // namespace vise::port
