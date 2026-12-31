#pragma once

#include "vfs_device_wrapper.hpp"
#include "vfs_index.hpp"

#include <cstdint>
#include <string>

namespace vise_vfs {

class XmlPatchStore;

enum class HookInstallResult : uint8_t {
    Installed = 0,
    AlreadyInstalled = 1,
    GameImageNotFound = 2,
    LocalDeviceNotReady = 3,
    PrologueMismatch = 4,
    ProtectFailed = 5,
    UnsupportedPlatform = 6,
    PatchBusy = 7,
};

[[nodiscard]] const char* hook_result_name(HookInstallResult r) noexcept;

// Runtime inline hook on VI 1.0.2.1 `rage::fiDevice::GetDevice` thunk
// (RVA 0x00968480, 16-byte jump thunk to real body 0x00968490).
//
// Zero static executable patching: installs purely in memory, verifies the
// thunk bytes and fiDeviceLocal vtable at the resolved 1.0.2.1 base,
// and restores the original thunk jump on uninstall().
class FiDeviceHook {
public:
    FiDeviceHook() = default;
    ~FiDeviceHook() noexcept;

    FiDeviceHook(const FiDeviceHook&) = delete;
    FiDeviceHook& operator=(const FiDeviceHook&) = delete;

    [[nodiscard]] HookInstallResult install(uintptr_t base,
                                            VfsIndex* index,
                                            RedirectLogFn log_fn,
                                            void* log_user,
                                            std::string* out_detail = nullptr) noexcept;

    // Returns false if a detour or wrapper call was still in flight after the bounded
    // drain; the caller must then keep alive whatever it passed to install().
    [[nodiscard]] bool uninstall() noexcept;

    // Published under the admission lock. Cleared on uninstall before the in-flight drain.
    void set_patch_store(XmlPatchStore* store) noexcept;

    // Opt-in GetDevice tracer. The callback runs on the game thread inside the
    // detour, after admission is released and while the in-flight count is held.
    // It must not take the hook admission lock and must not do VFS I/O.
    // When `enabled` is false the detour performs one relaxed atomic load.
    using MetaPathObserveFn = void (*)(const char* filename, void* user) noexcept;
    void set_meta_path_observer(bool enabled, MetaPathObserveFn fn, void* user) noexcept;

    [[nodiscard]] bool installed() const noexcept;
};

} // namespace vise_vfs
