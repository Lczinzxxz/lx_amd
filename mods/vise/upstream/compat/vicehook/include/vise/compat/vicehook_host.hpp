#pragma once

/*
 * RAII helper for VISE hosts (vise_core.dll and offline test hosts) to preload
 * and bind VISE's clean-room ViceHook.dll before loading plugins.
 */

#include <vise/compat/vicehook_bridge.h>
#include <vise/fault_guard.hpp>
#include <vise/native_registry.hpp>
#include <vise/offline_core.hpp>
#include <vise/offline_module.hpp>
#include <vise/offline_plugin_manager.hpp>

#include <filesystem>
#include <memory>
#include <utility>
#include <vector>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#  include <tlhelp32.h>
#endif

namespace vise::compat {

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
// Keep a reference through plugin loading, including delayed imports. Never
// initialize or shut down a provider owned by another loader.
class LoadedViceHook {
public:
    enum class Kind { none, bridge, upstream, incompatible };

    LoadedViceHook() = default;
    LoadedViceHook(const LoadedViceHook&) = delete;
    LoadedViceHook& operator=(const LoadedViceHook&) = delete;

    ~LoadedViceHook()
    {
        if (module_)
            FreeLibrary(module_);
    }

    template<class Attach>
    vise::offline::PluginManager::ViceHookProvider prepare(vise::offline::Core& core, Attach attach)
    {
        using Provider = vise::offline::PluginManager::ViceHookProvider;
        const bool first = !module_;
        const auto kind = probe();
        if (kind == Kind::upstream) {
            if (first)
                core.log(VISE_LOG_INFO, "upstream ViceHook.dll is active; delegating ViceHook mod imports to it");
            return Provider::upstream;
        }
        if (kind == Kind::incompatible) {
            core.log(VISE_LOG_WARN, "cannot use loaded ViceHook.dll: ambiguous DLL name, missing "
                                    "core exports or invalid getHookVersion");
            return Provider::unavailable;
        }
        return attach() ? Provider::bridge : Provider::unavailable;
    }

    Kind probe() noexcept
    {
        if (module_)
            return unique_basename(module_) ? Kind::upstream : Kind::incompatible;
        if (!GetModuleHandleW(L"ViceHook.dll"))
            return Kind::none;

        HMODULE existing = nullptr;
        if (!GetModuleHandleExW(0, L"ViceHook.dll", &existing))
            return Kind::incompatible;
        Kind kind = Kind::incompatible;
        if (unique_basename(existing)) {
            if (GetProcAddress(existing, "vise_compat_vicehook_init") ||
                GetProcAddress(existing, "vise_compat_vicehook_bind_host")) {
                kind = Kind::bridge;
            } else if (compatible(existing)) {
                module_ = existing;
                return Kind::upstream;
            }
        }
        FreeLibrary(existing);
        return kind;
    }

private:
    static bool unique_basename(HMODULE existing) noexcept
    {
        // With two full-path loads Windows can resolve imports to either DLL.
        const HANDLE snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, GetCurrentProcessId());
        if (snapshot == INVALID_HANDLE_VALUE)
            return false;
        MODULEENTRY32W module{};
        module.dwSize = sizeof(module);
        bool found = false;
        for (BOOL more = Module32FirstW(snapshot, &module); more;
             more = Module32NextW(snapshot, &module)) {
            if (CompareStringOrdinal(module.szModule, -1, L"ViceHook.dll", -1, TRUE) != CSTR_EQUAL)
                continue;
            found = module.hModule == existing;
            if (!found)
                break;
        }
        const bool unique = found && GetLastError() == ERROR_NO_MORE_FILES;
        CloseHandle(snapshot);
        return unique;
    }

    static bool compatible(HMODULE module) noexcept
    {
        for (const char* name : {"scriptRegister", "scriptUnregister", "scriptWait",
                                 "nativeInit", "nativePush64", "nativeCall"}) {
            if (!GetProcAddress(module, name))
                return false;
        }
        struct Version {
            uint32_t (*get)();
            uint32_t value;
        } version{reinterpret_cast<uint32_t (*)()>(GetProcAddress(module, "getHookVersion")), 0};
        if (!version.get)
            return true;
        const auto report = vise::core::invoke_guarded([](void* user) {
            auto& v = *static_cast<Version*>(user);
            v.value = v.get();
        }, &version);
        // Core functions date to 0.1.0. Check additional imports per plugin
        // so older releases can still serve mods that use only their API.
        return !report.faulted && version.value >= 0x000100u && version.value <= 0xffffffu;
    }

    HMODULE module_ = nullptr;
};
#endif

inline bool is_external_vicehook_loaded_in_process() noexcept
{
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    const auto kind = LoadedViceHook{}.probe();
    return kind == LoadedViceHook::Kind::upstream || kind == LoadedViceHook::Kind::incompatible;
#else
    return false;
#endif
}

class ViceHookHostAttachment {
public:
    explicit ViceHookHostAttachment(vise::offline::Core& core) noexcept : core_(core) {}

    ~ViceHookHostAttachment() noexcept
    {
        detach();
    }

    ViceHookHostAttachment(const ViceHookHostAttachment&) = delete;
    ViceHookHostAttachment& operator=(const ViceHookHostAttachment&) = delete;

    // Attempts to load ViceHook.dll from an explicit path and bind it to Core.
    bool attach_from_path(const std::filesystem::path& dll_path,
                          const vise_vh_compat_services_v1* supplied_services = nullptr) noexcept
    {
        detach();
        if (dll_path.empty() || is_external_vicehook_loaded_in_process())
            return false;

        try {
            auto module = std::make_unique<OfflineModule>(dll_path, false);
            if (!module->loaded())
                return false;

            const auto init_fn =
                module->symbol<vise_compat_vicehook_init_fn>("vise_compat_vicehook_init");
            const auto shutdown_fn =
                module->symbol<vise_compat_vicehook_shutdown_fn>("vise_compat_vicehook_shutdown");
            if (!init_fn)
                return false;

            auto session = std::make_unique<vise::offline::Core::Plugin>(core_);
            auto attached_path = dll_path;
            set_native_exists_fn_ = module->symbol<vise_compat_vicehook_set_native_exists_fn>(
                "vise_compat_vicehook_set_native_exists");
            get_stats_fn_ = module->symbol<vise_compat_vicehook_get_stats_fn>(
                "vise_compat_vicehook_get_stats");
            configure_fn_ = module->symbol<vise_compat_vicehook_configure_fn>(
                "vise_compat_vicehook_configure");

            module_ = std::move(module);
            session_ = std::move(session);
            if (session_->start(init_fn, shutdown_fn) != VISE_OK) {
                set_native_exists_fn_ = nullptr;
                configure_fn_ = nullptr;
                detach();
                return false;
            }
            if (set_native_exists_fn_)
                set_native_exists_fn_(&ViceHookHostAttachment::query_native_exists, &core_);
            if (configure_fn_) {
                constexpr char offline[] = "VISE offline host";
                vise_vh_compat_services_v1 services{};
                services.size = sizeof(services);
                services.ctx = &core_;
                services.layer = {offline, sizeof(offline) - 1};
                services.native_count = &ViceHookHostAttachment::query_native_count;
                control_.size = sizeof(control_);
                if (!configure_fn_(supplied_services ? supplied_services : &services, &control_)) {
                    detach();
                    return false;
                }
            }
            attached_path_ = std::move(attached_path);
            return true;
        } catch (...) {
            detach();
            return false;
        }
    }

    // Searches candidate directories in priority order for ViceHook.dll and
    // attaches the first valid one found.
    bool attach_from_search_dirs(const std::vector<std::filesystem::path>& dirs) noexcept
    {
        std::error_code ec;
        for (const auto& dir : dirs) {
            if (dir.empty())
                continue;
            const auto candidate = dir / "ViceHook.dll";
            ec.clear();
            if (std::filesystem::is_regular_file(candidate, ec) && !ec) {
                if (attach_from_path(candidate))
                    return true;
            }
        }
        return false;
    }

    void detach() noexcept
    {
        if (session_) {
            session_->stop();
            session_.reset();
        }
        if (set_native_exists_fn_) {
            set_native_exists_fn_(nullptr, nullptr);
            set_native_exists_fn_ = nullptr;
        }
        get_stats_fn_ = nullptr;
        if (configure_fn_) {
            (void)configure_fn_(nullptr, nullptr);
            configure_fn_ = nullptr;
        }
        control_ = {};
        module_.reset();
        attached_path_.clear();
    }

    bool attached() const noexcept { return session_ != nullptr && module_ != nullptr; }

    const std::filesystem::path& path() const noexcept { return attached_path_; }
    const vise_vh_compat_control_v1& control() const noexcept { return control_; }

    static int VISE_CALL query_native_count(void* ctx) noexcept
    {
        const auto* core = static_cast<const vise::offline::Core*>(ctx);
        const auto* registry = core ? core->native_registry() : nullptr;
        return registry ? static_cast<int>(registry->count()) : 0;
    }

    bool query_stats(vise_vh_compat_stats_v1& out) const noexcept
    {
        if (!get_stats_fn_)
            return false;
        out = {};
        out.size = sizeof(out);
        return get_stats_fn_(&out) != 0;
    }

private:
    static int VISE_CALL query_native_exists(void* ctx, uint64_t hash) noexcept
    {
        const auto* core = static_cast<const vise::offline::Core*>(ctx);
        if (!core)
            return 0;
        const auto* registry = core->native_registry();
        return (registry && registry->contains(hash)) ? 1 : 0;
    }

    vise::offline::Core& core_;
    std::unique_ptr<OfflineModule> module_;
    std::unique_ptr<vise::offline::Core::Plugin> session_;
    vise_compat_vicehook_set_native_exists_fn set_native_exists_fn_ = nullptr;
    vise_compat_vicehook_get_stats_fn get_stats_fn_ = nullptr;
    vise_compat_vicehook_configure_fn configure_fn_ = nullptr;
    vise_vh_compat_control_v1 control_{};
    std::filesystem::path attached_path_;
};

} // namespace vise::compat
