#pragma once

#include <memory>

namespace vise_vfs {

// Runs `uninstall_hooks(*rt)` and frees `rt` only if it reports every hook drained.
// A game thread still inside a detour or wrapper slot after the bounded drain holds raw
// pointers into the runtime (its indexes, and the runtime itself as log user), so on
// timeout or exception the runtime is deliberately leaked instead (the plugin DLL is never
// unloaded, matching core's NativeWatchState). Returns whether `rt` was freed.
template <typename Runtime, typename UninstallHooks>
bool shutdown_runtime(std::unique_ptr<Runtime> rt, UninstallHooks&& uninstall_hooks) noexcept {
    if (rt == nullptr) {
        return true;
    }
    bool drained = false;
    try {
        drained = uninstall_hooks(*rt);
    } catch (...) {
    }
    if (drained) {
        rt.reset();
    } else {
        (void)rt.release();
    }
    return drained;
}

} // namespace vise_vfs
