#pragma once

#include <vise/fault_guard.hpp>
#include <vise/offline_core.hpp>

#include "offline_module.hpp"

#include <filesystem>
#include <string>
#include <string_view>

namespace vise::offline {

enum class PluginLoadError {
    none,
    source_busy,
    module_load_failed,
    missing_required_export,
    incompatible_abi,
    invalid_metadata,
    init_failed,
    already_resident,
};

struct PluginLoadDiagnostic {
    PluginLoadError error = PluginLoadError::none;
    vise_status_t status = VISE_OK;
    std::string plugin_name;
    std::string missing_export;
    unsigned long os_error = 0;
    Core::StartDiagnostic start{};
    std::string message;
    bool plain = false;
};

inline std::string plugin_display_name(const std::filesystem::path& path)
{
    const auto filename = path.filename();
    const auto utf8 = filename.empty() ? path.u8string() : filename.u8string();
    return std::string(reinterpret_cast<const char*>(utf8.data()), utf8.size());
}

inline std::string format_start_diagnostic(std::string_view plugin_name,
                                           const Core::StartDiagnostic& diagnostic)
{
    const std::string name(plugin_name);
    const std::string host_abi =
        std::to_string(diagnostic.host_abi_major) + "." +
        std::to_string(diagnostic.host_abi_minor);
    const std::string reported_abi =
        std::to_string(diagnostic.reported_abi_major) + "." +
        std::to_string(diagnostic.reported_abi_minor);

    switch (diagnostic.failure) {
    case Core::StartFailure::none:
        return {};
    case Core::StartFailure::missing_entry:
        return "plugin '" + name + "' cannot start without a vise_plugin_init entry point";
    case Core::StartFailure::already_started:
        return "plugin '" + name + "' is already started";
    case Core::StartFailure::host_busy:
        return "plugin '" + name + "' cannot start while the host is busy";
    case Core::StartFailure::init_failed:
        return "plugin '" + name + "' initialization failed (vise_plugin_init returned " +
               vise_status_name(diagnostic.status) + ")";
    case Core::StartFailure::plugin_rejected_host_abi:
        if (diagnostic.has_reported_abi) {
            return "plugin '" + name + "' rejected host ABI " + host_abi +
                   " (plugin declared ABI " + reported_abi +
                   "; vise_plugin_init returned abi_mismatch)";
        }
        return "plugin '" + name + "' rejected host ABI " + host_abi +
               " (vise_plugin_init returned abi_mismatch)";
    case Core::StartFailure::info_size_too_small:
        if (diagnostic.has_reported_abi) {
            return "plugin '" + name + "' declared incompatible vise_plugin_info_v1 size " +
                   std::to_string(diagnostic.reported_info_size) + " for ABI " + reported_abi +
                   " (host requires at least " + std::to_string(diagnostic.expected_info_size) +
                   " bytes for ABI " + host_abi + ")";
        }
        return "plugin '" + name + "' declared incompatible vise_plugin_info_v1 size " +
               std::to_string(diagnostic.reported_info_size) + " (host requires at least " +
               std::to_string(diagnostic.expected_info_size) + " bytes for ABI " + host_abi + ")";
    case Core::StartFailure::abi_major_mismatch:
        return "plugin '" + name + "' declared incompatible ABI " + reported_abi +
               " (host ABI is " + host_abi + "; ABI major version must match " +
               std::to_string(diagnostic.host_abi_major) + ")";
    case Core::StartFailure::abi_minor_too_new:
        return "plugin '" + name + "' declared incompatible ABI " + reported_abi +
               " (host ABI is " + host_abi + "; plugin requires host ABI minor >= " +
               std::to_string(diagnostic.reported_abi_minor) + ")";
    case Core::StartFailure::invalid_metadata_view:
        return "plugin '" + name +
               "' returned invalid metadata in vise_plugin_info_v1 (non-empty string view with null pointer)";
    case Core::StartFailure::plugin_faulted:
        return "plugin '" + name + "' faulted during vise_plugin_init: " +
               vise::core::format_fault_report(diagnostic.fault);
    }

    return "plugin '" + name + "' initialization failed (vise_plugin_init returned " +
           vise_status_name(diagnostic.status) + ")";
}

inline PluginLoadDiagnostic make_load_error(const OfflineModule& module,
                                             const std::filesystem::path& source = {})
{
    PluginLoadDiagnostic result{};
    result.error = PluginLoadError::module_load_failed;
    result.status = VISE_ERR_UNAVAILABLE;
    result.plugin_name = plugin_display_name(source.empty() ? module.path() : source);
    result.os_error = module.load_error_code();
#ifdef _WIN32
    result.message = "failed to load plugin module '" + result.plugin_name +
                     "' (Windows error " + std::to_string(result.os_error);
    if (!module.load_error_message().empty()) {
        result.message += ": ";
        result.message += module.load_error_message();
    }
    result.message += ")";
#else
    result.message = "failed to load plugin module '" + result.plugin_name + "'";
    if (!module.load_error_message().empty()) {
        result.message += ": ";
        result.message += module.load_error_message();
    }
#endif
    return result;
}

inline PluginLoadDiagnostic make_missing_export_error(const OfflineModule& module,
                                                      std::string_view export_name,
                                                      const std::filesystem::path& source = {})
{
    PluginLoadDiagnostic result{};
    result.error = PluginLoadError::missing_required_export;
    result.status = VISE_ERR_NOT_FOUND;
    result.plugin_name = plugin_display_name(source.empty() ? module.path() : source);
    result.missing_export = std::string(export_name);
    if (export_name == "vise_plugin_init") {
        result.message = "plugin '" + result.plugin_name +
                         "' is missing required export 'vise_plugin_init' (export it with VISE_PLUGIN_ENTRY and C linkage)";
    } else {
        result.message = "plugin '" + result.plugin_name +
                         "' is missing required export '" + result.missing_export + "'";
    }
    return result;
}

inline PluginLoadDiagnostic make_start_error(const OfflineModule& module,
                                             const Core::StartDiagnostic& diagnostic,
                                             const std::filesystem::path& source = {})
{
    PluginLoadDiagnostic result{};
    result.status = diagnostic.status;
    result.plugin_name = plugin_display_name(source.empty() ? module.path() : source);
    result.start = diagnostic;

    switch (diagnostic.failure) {
    case Core::StartFailure::none:
        result.error = diagnostic.status == VISE_OK ? PluginLoadError::none
                                                    : PluginLoadError::init_failed;
        break;
    case Core::StartFailure::info_size_too_small:
    case Core::StartFailure::abi_major_mismatch:
    case Core::StartFailure::abi_minor_too_new:
    case Core::StartFailure::plugin_rejected_host_abi:
        result.error = PluginLoadError::incompatible_abi;
        break;
    case Core::StartFailure::invalid_metadata_view:
        result.error = PluginLoadError::invalid_metadata;
        break;
    case Core::StartFailure::missing_entry:
    case Core::StartFailure::already_started:
    case Core::StartFailure::host_busy:
    case Core::StartFailure::init_failed:
    case Core::StartFailure::plugin_faulted:
        result.error = PluginLoadError::init_failed;
        break;
    }

    result.message = format_start_diagnostic(result.plugin_name, diagnostic);
    return result;
}

inline PluginLoadDiagnostic start_offline_plugin(const OfflineModule& module, Core::Plugin& session,
                                                  const std::filesystem::path& source = {})
{
    if (!module.loaded())
        return make_load_error(module, source);

    const auto init = module.symbol<vise_plugin_entry_fn>("vise_plugin_init");
    if (!init)
        return make_missing_export_error(module, "vise_plugin_init", source);

    const auto shutdown = module.symbol<vise_plugin_shutdown_fn>("vise_plugin_shutdown");
    if (session.start(init, shutdown) != VISE_OK)
        return make_start_error(module, session.start_diagnostic(), source);

    PluginLoadDiagnostic result{};
    result.plugin_name = plugin_display_name(source.empty() ? module.path() : source);
    result.start = session.start_diagnostic();
    return result;
}

} // namespace vise::offline
