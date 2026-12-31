#include "fidevice_hook.hpp"
#include "xml_patch_store.hpp"
#include "stock_document.hpp"
#include "../../scarlett_image.hpp"

#if defined(_WIN32) && !defined(PENGVIN_NATIVE) && (defined(_M_X64) || defined(__x86_64__))
#  define VISE_VFS_WIN64 1
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <Windows.h>
#  include "hook_memory.hpp"
#elif (defined(__linux__) || defined(PENGVIN_NATIVE)) && (defined(__x86_64__) || defined(_M_X64))
// PengVIn port: the same live hook, with the Windows calls in vfs_platform.hpp.
#  define VISE_VFS_WIN64 1
#  include "vfs_platform.hpp"
#else
#  define VISE_VFS_WIN64 0
#endif

#include <array>
#include <atomic>
#include <chrono>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <limits>
#include <mutex>
#include <string_view>
#include <thread>
#include <vector>

namespace vise_vfs {

const char* hook_result_name(HookInstallResult r) noexcept {
    switch (r) {
        case HookInstallResult::Installed:           return "installed";
        case HookInstallResult::AlreadyInstalled:    return "already_installed";
        case HookInstallResult::GameImageNotFound:   return "game_image_not_found";
        case HookInstallResult::LocalDeviceNotReady: return "local_device_not_ready";
        case HookInstallResult::PrologueMismatch:    return "prologue_mismatch";
        case HookInstallResult::ProtectFailed:       return "protect_failed";
        case HookInstallResult::PatchBusy:           return "patch_busy";
        case HookInstallResult::UnsupportedPlatform: return "unsupported_platform";
        default:                                     return "unknown";
    }
}

namespace {

void set_detail(std::string* out, const char* message) noexcept {
    if (out != nullptr && message != nullptr) {
        try {
            *out = message;
        } catch (...) {
        }
    }
}

#if VISE_VFS_WIN64

constexpr uintptr_t kRvaGetDeviceThunk    = 0x00968480u; // 16-byte jmp thunk + int3 pad
constexpr uintptr_t kRvaGetDeviceBody     = 0x00968490u; // real GetDevice body
constexpr uintptr_t kRvaLocalDeviceInst   = 0x078F5EB0u; // rage::fiDeviceLocal::sm_Instance
constexpr uintptr_t kRvaLocalDeviceVtable = 0x062FDAE0u; // rage::fiDeviceLocal vtable (81 slots)

// Exact 16 bytes at 0x00968480: `jmp +0x0B` (to 0x00968490) followed by 11 x `int3`.
constexpr std::array<uint8_t, 16u> kExpectedGetDeviceThunk = {
    0xE9u, 0x0Bu, 0x00u, 0x00u, 0x00u,
    0xCCu, 0xCCu, 0xCCu, 0xCCu, 0xCCu, 0xCCu, 0xCCu, 0xCCu, 0xCCu, 0xCCu, 0xCCu
};

using GetDeviceFn = FiDeviceObject* (VISE_GAME_CALL *)(const char* filename, uint8_t read_only);

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
namespace hook_memory = vise::core::hook_memory;
#endif
constexpr std::size_t kDeviceJumpSize = 5u;

constexpr uint32_t kHookClosedBit = 0x80000000u;
constexpr uint32_t kHookCountMask = 0x7FFFFFFFu;

struct HookState {
    // Protects cold install()/uninstall() transitions only; get_device_detour()
    // uses lock-free atomic admission via `state` (kHookClosedBit + in_flight).
    std::mutex lifecycle_mutex{};
    std::atomic<uint32_t> state{kHookClosedBit};
    uint8_t* patch_addr = nullptr;
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    uint64_t detour_handle = 0u; // PengVIn: the detour chain link
#endif
    std::atomic<GetDeviceFn> original_body{nullptr};
    std::array<uint8_t, kDeviceJumpSize> jump{};
    FiDeviceHook* owner = nullptr;
    std::atomic<VfsIndex*> index{nullptr};
    std::atomic<XmlPatchStore*> patch_store{nullptr};
    LooseFileDevice loose_device{};
};

thread_local bool g_in_stock_read = false;

// Separate from HookState::admission. The detour loads `enabled` once and, only
// when it is true, invokes the observer outside the admission lock.
std::atomic<bool> g_meta_log_enabled{false};
std::atomic<FiDeviceHook::MetaPathObserveFn> g_meta_observe{nullptr};
std::atomic<void*> g_meta_observe_user{nullptr};

void note_meta_path(const char* filename) noexcept {
    if (filename == nullptr ||
        !g_meta_log_enabled.load(std::memory_order_relaxed)) {
        return;
    }
    const FiDeviceHook::MetaPathObserveFn fn =
        g_meta_observe.load(std::memory_order_acquire);
    void* const user = g_meta_observe_user.load(std::memory_order_acquire);
    if (fn == nullptr) {
        return;
    }
    try {
        fn(filename, user);
    } catch (...) {
    }
}

struct StockReadGuard {
    explicit StockReadGuard() noexcept { g_in_stock_read = true; }
    ~StockReadGuard() noexcept { g_in_stock_read = false; }
    StockReadGuard(const StockReadGuard&) = delete;
    StockReadGuard& operator=(const StockReadGuard&) = delete;
};

bool read_loose_base(const std::string& utf8_path, std::string& out) {
    out.clear();
    const std::filesystem::path path(std::u8string_view(
        reinterpret_cast<const char8_t*>(utf8_path.data()), utf8_path.size()));
    std::error_code ec;
    if (std::filesystem::is_symlink(path, ec) && !ec) {
        return false;
    }
    ec.clear();
    const auto fsize = std::filesystem::file_size(path, ec);
    if (ec || fsize > kMaxXmlBytes) {
        return false;
    }
    std::ifstream in(path, std::ios::binary);
    if (!in.is_open()) {
        return false;
    }
    out.assign(static_cast<std::size_t>(fsize), '\0');
    if (fsize > 0u) {
        in.read(out.data(), static_cast<std::streamsize>(fsize));
        if (in.gcount() != static_cast<std::streamsize>(fsize)) {
            out.clear();
            return false;
        }
    }
    return true;
}

bool read_stock_base(GetDeviceFn original, const char* filename, std::string& out,
                     const char*& failure) {
    failure = "device unavailable";
    out.clear();
    if (original == nullptr || filename == nullptr) {
        return false;
    }
    StockReadGuard guard;
    return read_open_file(original(filename, 1u), filename, kMaxXmlBytes, out, failure);
}

bool materialize_target(VfsIndex* index, XmlPatchStore* patches, GetDeviceFn original, const char* filename) {
    if (index == nullptr || patches == nullptr || filename == nullptr) {
        return false;
    }
    const std::shared_ptr<std::mutex> gate = patches->materialize_mutex(filename);
    std::lock_guard gate_lock(*gate);
    const auto action = patches->action_for(filename);
    if (action != PatchTargetAction::Materialize) {
        return action != PatchTargetAction::ForceStock && index->has_override(filename, false);
    }
    std::string base;
    const char* label = "stock";
    std::string loose_path;
    if (index->loose_override_path(filename, loose_path)) {
        label = "loose";
        if (!read_loose_base(loose_path, base)) {
            patches->note_give_up(filename, "[vise-vfs] xml patch skipped: loose base unreadable");
            return false;
        }
    } else {
        const char* failure = "device unavailable";
        bool complete = false;
        try {
            complete = read_stock_base(original, filename, base, failure);
        } catch (...) {
            // Preserve the current stage for ordinary C++ exceptions.
        }
        if (!complete) {
            patches->note_give_up(filename,
                std::string("[vise-vfs] xml patch skipped: stock base unreadable (") + failure + ")");
            return false;
        }
    }
    const PatchPublishResult published = patches->publish_merged(
        patches->mods_root(), *index, filename, base, label);
    return published.status == PatchPublishStatus::Published;
}

HookState g_hook{};

bool is_readable_region(uintptr_t addr, size_t bytes) noexcept {
    if (addr == 0u || bytes == 0u || addr > std::numeric_limits<uintptr_t>::max() - bytes) {
        return false;
    }
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    const RegionAnswer region = platform::query_region(addr);
    return region.readable && (addr + bytes) <= region.end;
#else
    MEMORY_BASIC_INFORMATION mbi{};
    if (!VirtualQuery(reinterpret_cast<const void*>(addr), &mbi, sizeof(mbi))) {
        return false;
    }
    if (mbi.State != MEM_COMMIT || (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u) {
        return false;
    }
    const uintptr_t region_end = reinterpret_cast<uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
    return (addr + bytes) <= region_end;
#endif
}

bool safe_read_bytes(uintptr_t addr, void* dst, size_t len) noexcept {
    if (!is_readable_region(addr, len)) {
        return false;
    }
#if defined(_MSC_VER)
    __try {
        std::memcpy(dst, reinterpret_cast<const void*>(addr), len);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    return platform::read(addr, dst, len);
#else
    std::memcpy(dst, reinterpret_cast<const void*>(addr), len);
    return true;
#endif
}

// PengVIn: keep the `thread_local g_in_stock_read` access in a noinline SysV helper so GCC's
// ms_abi shrink-wrapping never calls `__tls_get_addr@plt` before saving Win64 callee-saved `%rsi`.
#if defined(__GNUC__) || defined(__clang__)
__attribute__((noinline))
#endif
FiDeviceObject* get_device_detour_impl(const char* filename, uint8_t read_only) {
    if (g_in_stock_read) {
        const GetDeviceFn original = g_hook.original_body.load(std::memory_order_acquire);
        return original != nullptr ? original(filename, read_only) : nullptr;
    }
    if (filename != nullptr &&
        (g_hook.state.load(std::memory_order_relaxed) & kHookClosedBit) == 0u) {
        const uint32_t prev = g_hook.state.fetch_add(1u, std::memory_order_acquire);
        if ((prev & kHookClosedBit) == 0u) {
            struct InFlightGuard {
                ~InFlightGuard() noexcept {
                    g_hook.state.fetch_sub(1u, std::memory_order_release);
                }
            } guard;

            VfsIndex* const index = g_hook.index.load(std::memory_order_acquire);
            XmlPatchStore* const patches = g_hook.patch_store.load(std::memory_order_acquire);
            const GetDeviceFn original = g_hook.original_body.load(std::memory_order_acquire);
            if (index != nullptr) {
                note_meta_path(filename);
                try {
                    if (index->enabled()) {
                        const PatchTargetAction action =
                            patches != nullptr ? patches->action_for(filename) : PatchTargetAction::None;
                        const bool ready = action == PatchTargetAction::Materialize
                            ? materialize_target(index, patches, original, filename)
                            : action != PatchTargetAction::ForceStock && index->has_active_overrides();
                        if (ready && index->has_override(filename, true)) {
                            return g_hook.loose_device.as_device();
                        }
                    }
                } catch (...) {
                    // Fall through to the native device resolver.
                }
            }
            return original != nullptr ? original(filename, read_only) : nullptr;
        }
        g_hook.state.fetch_sub(1u, std::memory_order_release);
    }

    const GetDeviceFn original = g_hook.original_body.load(std::memory_order_acquire);
    return original != nullptr ? original(filename, read_only) : nullptr;
}

FiDeviceObject* VISE_GAME_CALL get_device_detour(const char* filename, uint8_t read_only) {
    return get_device_detour_impl(filename, read_only);
}

#endif // VISE_VFS_WIN64

} // namespace

FiDeviceHook::~FiDeviceHook() noexcept {
    (void)uninstall();
}

HookInstallResult FiDeviceHook::install(uintptr_t base,
                                        VfsIndex* index,
                                        RedirectLogFn log_fn,
                                        void* log_user,
                                        std::string* out_detail) noexcept {
#if !VISE_VFS_WIN64
    (void)base;
    (void)index;
    (void)log_fn;
    (void)log_user;
    set_detail(out_detail, "Win64 host required for live RAGE9 fiDevice hook");
    return HookInstallResult::UnsupportedPlatform;
#else
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    if (!platform::live()) {
        set_detail(out_detail, platform::missing_reason());
        return HookInstallResult::UnsupportedPlatform;
    }
#endif
    if ((g_hook.state.load(std::memory_order_acquire) & kHookClosedBit) == 0u) {
        return HookInstallResult::AlreadyInstalled;
    }
    if (index == nullptr) {
        return HookInstallResult::LocalDeviceNotReady;
    }

    if (base == 0u) {
        set_detail(out_detail, "VI 1.0.2.1 (game_scarlett_master.exe) image not mapped yet");
        return HookInstallResult::GameImageNotFound;
    }

    // Verify fiDeviceLocal::sm_Instance has completed static initialization
    const uintptr_t local_inst_addr = base + kRvaLocalDeviceInst;
    const uintptr_t expected_vt = base + kRvaLocalDeviceVtable;
    uintptr_t observed_vt = 0u;
    if (!safe_read_bytes(local_inst_addr, &observed_vt, sizeof(observed_vt)) ||
        observed_vt != expected_vt) {
        set_detail(out_detail, "fiDeviceLocal::sm_Instance vtable not initialized yet");
        return HookInstallResult::LocalDeviceNotReady;
    }

    // Verify all 81 vtable slots of fiDeviceLocal are readable
    std::array<void*, kFiDeviceVtableSlotCount> vt_probe{};
    if (!safe_read_bytes(expected_vt, vt_probe.data(), sizeof(vt_probe))) {
        set_detail(out_detail, "fiDeviceLocal vtable unreadable");
        return HookInstallResult::LocalDeviceNotReady;
    }

    // Verify exact 16-byte GetDevice thunk prologue before patching
    const uintptr_t thunk_addr = base + kRvaGetDeviceThunk;
    std::array<uint8_t, 16u> observed_thunk{};
    if (!vise::scarlett::executable_code_at(thunk_addr) ||
        !safe_read_bytes(thunk_addr, observed_thunk.data(), observed_thunk.size()) ||
        observed_thunk != kExpectedGetDeviceThunk) {
        set_detail(out_detail, "fiDevice::GetDevice thunk prologue mismatch at RVA 0x00968480");
        return HookInstallResult::PrologueMismatch;
    }

    std::lock_guard lock(g_hook.lifecycle_mutex);
    const uint32_t cur_state = g_hook.state.load(std::memory_order_acquire);
    if ((cur_state & kHookClosedBit) == 0u) {
        return HookInstallResult::AlreadyInstalled;
    }
    if (g_hook.owner != nullptr || (cur_state & kHookCountMask) != 0u) {
        return HookInstallResult::PatchBusy;
    }

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    hook_memory::ExecutableBlock relay(thunk_addr);
    int32_t displacement = 0;
    if (relay.data() == nullptr ||
        !hook_memory::rel32(thunk_addr + kDeviceJumpSize,
                            reinterpret_cast<uintptr_t>(relay.data()), displacement)) {
        set_detail(out_detail, "could not allocate a near GetDevice relay");
        return HookInstallResult::ProtectFailed;
    }
    const auto detour = reinterpret_cast<uintptr_t>(&get_device_detour);
    hook_memory::write_abs_jmp64(relay.data(), detour);
    HMODULE module = nullptr;
    if (!relay.make_executable() ||
        !GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
                            reinterpret_cast<LPCWSTR>(detour), &module)) {
        set_detail(out_detail, "could not prepare the GetDevice detour");
        return HookInstallResult::ProtectFailed;
    }
#endif

    auto* const local_dev = reinterpret_cast<FiDeviceObject*>(local_inst_addr);
    if (!g_hook.loose_device.bind(local_dev, index, log_fn, log_user)) {
        set_detail(out_detail, "failed to bind LooseFileDevice to fiDeviceLocal");
        return HookInstallResult::LocalDeviceNotReady;
    }

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    // PengVIn: the thunk joins PengVIn's detour chain. All 16 bytes (jmp + 11 int3 padding bytes)
    // were verified above; pass only the 5-byte `jmp rel32` instruction to PengVIn's prologue
    // relocator so it does not reject the trailing `0xCC` padding bytes as unmovable instructions.
    uintptr_t original = 0u;
    const uint32_t status = platform::install_detour(
        thunk_addr, kExpectedGetDeviceThunk.data(), kDeviceJumpSize,
        reinterpret_cast<uintptr_t>(&get_device_detour), &original, &g_hook.detour_handle);
    if (status != PENGVIN_HOOK_OK || original == 0u) {
        (void)g_hook.loose_device.unbind();
        set_detail(out_detail, platform::detour_status_name(status));
        return platform::detour_busy(status)          ? HookInstallResult::PatchBusy
               : platform::detour_bytes_differ(status) ? HookInstallResult::PrologueMismatch
                                                       : HookInstallResult::ProtectFailed;
    }
    g_hook.patch_addr = reinterpret_cast<uint8_t*>(thunk_addr);
    g_hook.original_body.store(reinterpret_cast<GetDeviceFn>(original), std::memory_order_release);
    g_hook.index.store(index, std::memory_order_release);
    g_hook.owner = this;
    g_hook.state.fetch_and(~kHookClosedBit, std::memory_order_acq_rel);
    set_detail(out_detail, "hooked rage::fiDevice::GetDevice (RVA 0x00968480 -> body 0x00968490)");
    return HookInstallResult::Installed;
#else
    g_hook.original_body.store(reinterpret_cast<GetDeviceFn>(base + kRvaGetDeviceBody),
                               std::memory_order_release);
    std::array<uint8_t, kDeviceJumpSize> jump{0xE9u};
    std::memcpy(jump.data() + 1u, &displacement, sizeof(displacement));
    auto* const target = reinterpret_cast<uint8_t*>(thunk_addr);
    const auto patch = hook_memory::patch_code(target, kExpectedGetDeviceThunk, 0u, jump);
    if (!patch.committed) {
        g_hook.original_body.store(nullptr, std::memory_order_release);
        (void)g_hook.loose_device.unbind();
        set_detail(out_detail, patch.error);
        return patch.differs_at == hook_memory::no_difference
                   ? HookInstallResult::PatchBusy
                   : HookInstallResult::PrologueMismatch;
    }

    // A caller can still be in the relay after entry restoration.
    relay.retain();
    g_hook.patch_addr = target;
    g_hook.jump = jump;
    g_hook.index.store(index, std::memory_order_release);
    g_hook.owner = this;
    g_hook.state.fetch_and(~kHookClosedBit, std::memory_order_acq_rel);
    set_detail(out_detail, patch.error != nullptr ? patch.error :
               "hooked rage::fiDevice::GetDevice (RVA 0x00968480 -> body 0x00968490)");
    return HookInstallResult::Installed;
#endif // _WIN32
#endif
}

bool FiDeviceHook::uninstall() noexcept {
#if VISE_VFS_WIN64
    std::lock_guard lock(g_hook.lifecycle_mutex);
    if (g_hook.owner != this) {
        return true;
    }
    g_hook.patch_store.store(nullptr, std::memory_order_release);
    g_hook.state.fetch_or(kHookClosedBit, std::memory_order_acq_rel);
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    // PengVIn: unlinking never fails for a live link, and the chain's original stays callable.
    const bool restored = platform::remove_detour(g_hook.detour_handle);
#else
    const auto result = hook_memory::patch_code(
        g_hook.patch_addr, g_hook.jump, 0u,
        std::span(kExpectedGetDeviceThunk).first<kDeviceJumpSize>());
    const bool restored = result.committed;
#endif

    for (int i = 0;
         i < 100 && (g_hook.state.load(std::memory_order_acquire) & kHookCountMask) != 0u;
         ++i) {
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }

    const bool wrapper_drained = g_hook.loose_device.unbind();
    if (restored) {
        g_hook.patch_addr = nullptr;
        g_hook.index.store(nullptr, std::memory_order_release);
        g_hook.owner = nullptr;
    }
    return restored && wrapper_drained &&
           (g_hook.state.load(std::memory_order_acquire) & kHookCountMask) == 0u;
#else
    return true;
#endif
}

void FiDeviceHook::set_meta_path_observer(bool enabled, MetaPathObserveFn fn, void* user) noexcept {
#if VISE_VFS_WIN64
    if (!enabled || fn == nullptr) {
        g_meta_log_enabled.store(false, std::memory_order_release);
        g_meta_observe.store(nullptr, std::memory_order_release);
        g_meta_observe_user.store(nullptr, std::memory_order_release);
        return;
    }
    g_meta_observe_user.store(user, std::memory_order_release);
    g_meta_observe.store(fn, std::memory_order_release);
    g_meta_log_enabled.store(true, std::memory_order_release);
#else
    (void)enabled;
    (void)fn;
    (void)user;
#endif
}

void FiDeviceHook::set_patch_store(XmlPatchStore* store) noexcept {
#if VISE_VFS_WIN64
    g_hook.patch_store.store(store, std::memory_order_release);
#else
    (void)store;
#endif
}

bool FiDeviceHook::installed() const noexcept {
#if VISE_VFS_WIN64
    return (g_hook.state.load(std::memory_order_acquire) & kHookClosedBit) == 0u;
#else
    return false;
#endif
}

} // namespace vise_vfs
