#include "stream_hook.hpp"
#include "../../scarlett_image.hpp"
#include "../../vise-textures/src/residency.hpp"

#include "readable_regions.hpp"
#include <vector>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE) && (defined(_M_X64) || defined(__x86_64__))
#  define VISE_VFS_STREAM_WIN64 1
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <Windows.h>
#  include <vise/call_hook.hpp>
#  include "hook_memory.hpp"
#elif (defined(__linux__) || defined(PENGVIN_NATIVE)) && (defined(__x86_64__) || defined(_M_X64))
// PengVIn port: the same live hook, with the Windows calls in vfs_platform.hpp.
#  define VISE_VFS_STREAM_WIN64 1
#  include "vfs_platform.hpp"
#else
#  define VISE_VFS_STREAM_WIN64 0
#endif

#include <array>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <limits>
#include <new>
#include <thread>

namespace vise_vfs {

const char* stream_hook_result_name(StreamHookInstallResult r) noexcept {
    switch (r) {
        case StreamHookInstallResult::Installed:             return "installed";
        case StreamHookInstallResult::AlreadyInstalled:      return "already_installed";
        case StreamHookInstallResult::GameImageNotFound:     return "game_image_not_found";
        case StreamHookInstallResult::RawStreamerNotReady:   return "raw_streamer_not_ready";
        case StreamHookInstallResult::PrologueMismatch:      return "prologue_mismatch";
        case StreamHookInstallResult::TrampolineAllocFailed: return "trampoline_alloc_failed";
        case StreamHookInstallResult::ProtectFailed:         return "protect_failed";
        case StreamHookInstallResult::PatchBusy:            return "patch_busy";
        case StreamHookInstallResult::UnsupportedPlatform:   return "unsupported_platform";
        default:                                             return "unknown";
    }
}

namespace {

void set_detail_msg(std::string* out_detail, const char* msg) noexcept {
    if (out_detail == nullptr || msg == nullptr) {
        return;
    }
    try {
        *out_detail = msg;
    } catch (...) {
    }
}

#if VISE_VFS_STREAM_WIN64

constexpr uintptr_t kRvaRawStreamerInstancePtr      = 0x07BC7FC0u; // RawStreamer* global
constexpr uintptr_t kRvaRawStreamerVtable           = 0x0631CDD0u; // RawStreamer primary vtable
constexpr uintptr_t kRvaRawIsResource               = 0x000F63B0u;
constexpr uintptr_t kRvaRawGetHash64                = 0x01FBF160u; // RawStreamer GetHash64 (vtable +0x2B8)
constexpr uintptr_t kRvaRawGetResourceInfo          = 0x02A89A40u;
constexpr uintptr_t kRvaPackIsResource              = 0x05523DB0u;
constexpr uintptr_t kRvaPackGetResourceInfo         = 0x04EFCA60u;
constexpr uintptr_t kRvaFiCollectionRegistryPtr     = 0x098D4B30u; // fiCollection registry global ptr
constexpr uintptr_t kRvaGetCollection               = 0x04EFC9F0u; // fiCollection::GetCollection
constexpr uintptr_t kRvaRegisterStreamingFile       = 0x0258E220u; // strPackfileManager::RegisterStreamingFile
constexpr uintptr_t kRvaGetStreamingModuleByTypeId  = 0x055AEC90u;
constexpr uintptr_t kRvaMakeStrIndex                = 0x04D9EDB0u;
constexpr uintptr_t kRvaIsLoaded                    = 0x04E51F40u;
constexpr uintptr_t kRvaSetObjectHandle             = 0x05561790u;
constexpr uintptr_t kRvaSetResourceFlag             = 0x055AEC40u;
constexpr uintptr_t kRvaResourceFlagsPtr            = 0x0ABCC5B0u; // uint32_t*: one bit per str_index, written by SetResourceFlag
constexpr uintptr_t kRvaMapTypesStore               = 0x07C21AC8u;
constexpr uintptr_t kRvaMapTypesVtable              = 0x061D0ED0u;
// The static initializer at 0x05BB1EA0 runs the constructor (0x05BB1EE0, which
// stores the base vtable 0x061D0ED0) and then stores the final MapTypesStore
// vtable 0x061CEEA0 over it, so the live store carries the latter.
constexpr uintptr_t kRvaMapTypesVtableFinal         = 0x061CEEA0u;
constexpr uintptr_t kRvaStreamingManagerPtr         = 0x0764B240u;
constexpr uintptr_t kRvaGetModuleSlot               = 0x04DA24A0u;
constexpr uintptr_t kRvaRequestPermanentMapTypes    = 0x01A24810u;

// RawStreamer / fiCollection shared virtual table byte offsets.
constexpr std::size_t kVtableOffGetEntryIndex   = 0x2A8u;
constexpr std::size_t kVtableOffGetHash32       = 0x2B0u;
constexpr std::size_t kVtableOffGetHash64       = 0x2B8u;
constexpr std::size_t kVtableOffGetFileTypeId   = 0x2C0u;
constexpr std::size_t kVtableOffIsResource      = 0x308u;
constexpr std::size_t kVtableOffGetResourceInfo = 0x318u;
constexpr std::size_t kRawStreamerProbeSlots    = 100u; // 0x320 bytes (covers through +0x318)

// strStreamingModule field & vtable byte offsets.
constexpr std::size_t kModOffBaseIndex          = 0x08u;
constexpr std::size_t kModOffPoolId             = 0x0Cu;
constexpr std::size_t kModVtableOffFindSlot     = 0x10u;
constexpr std::size_t kModVtableOffUsesHash64   = 0xC8u;
constexpr uint32_t kLookupKindHash32            = 3u;
constexpr uint32_t kLookupKindHash64            = 4u;

// Exact 16-byte position-independent prologue at RVA 0x0258E220 (zero RIP-relative ops):
//   push r15; push r14; push r13; push r12; push rsi; push rdi; push rbp; push rbx; sub rsp, 0x48
constexpr std::array<uint8_t, 16u> kExpectedRegisterPrologue = {
    0x41u, 0x57u, 0x41u, 0x56u, 0x41u, 0x55u, 0x41u, 0x54u,
    0x56u, 0x57u, 0x55u, 0x53u, 0x48u, 0x83u, 0xECu, 0x48u
};

struct StreamingLookupKey {
    uint32_t kind; // 3 = hash32, 4 = hash64
    uint32_t pad;
    uint64_t hash;
};
static_assert(sizeof(StreamingLookupKey) == 16u, "StreamingLookupKey must be 16 bytes");

using GetEntryIndexFn         = uint16_t (VISE_GAME_CALL *)(void* self, const char* filename);
using GetHash32Fn             = uint32_t (VISE_GAME_CALL *)(void* self, uint32_t handle);
using GetHash64Fn             = uint64_t (VISE_GAME_CALL *)(void* self, uint32_t handle);
using GetFileTypeIdFn         = uint32_t (VISE_GAME_CALL *)(void* self, uint32_t handle);
using IsResourceFn            = uint8_t  (VISE_GAME_CALL *)(void* self, uint32_t handle);
using GetResourceInfoFn       = void*    (VISE_GAME_CALL *)(void* self, uint32_t* out_info, uint32_t handle);
using GetCollectionFn         = void*    (VISE_GAME_CALL *)(void* registry, uint32_t handle);
using RegisterStreamingFileFn = uint32_t* (VISE_GAME_CALL *)(uint32_t* out_str_index, uint32_t handle);
using GetStreamingModuleFn    = void*    (VISE_GAME_CALL *)(uint32_t type_id);
using ModUsesHash64Fn         = uint8_t  (VISE_GAME_CALL *)(void* mod);
using ModFindSlotFn           = void     (VISE_GAME_CALL *)(void* mod, uint32_t* out_local_idx, const StreamingLookupKey* key);
using MakeStrIndexFn          = uint32_t* (VISE_GAME_CALL *)(uint32_t base_index, uint32_t* out_str_index, uint32_t local_idx);
using IsLoadedFn              = uint8_t  (VISE_GAME_CALL *)(uint32_t str_index);
using SetObjectHandleFn       = void     (VISE_GAME_CALL *)(uint32_t* str_index, uint32_t handle);
using SetResourceFlagFn       = void     (VISE_GAME_CALL *)(uint32_t str_index, uint8_t is_resource);

struct MapTypesRequestLookup {
    uintptr_t table = 0u;
    uint32_t capacity = 0u;
    uint32_t slot = 0u;
    uint8_t inserted = 0xFFu;
};
static_assert(offsetof(MapTypesRequestLookup, inserted) == 0x10u);
using GetModuleSlotFn = uint8_t* (VISE_GAME_CALL *)(void* mod, uint32_t local_index);
using RequestPermanentMapTypesFn = void (VISE_GAME_CALL *)(MapTypesRequestLookup*,
                                             const uint32_t* store_index,
                                             const uint32_t* stream_index,
                                             const uint16_t* request_flags);

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
namespace hook_memory = vise::core::hook_memory;
#endif
constexpr std::size_t kStreamJumpSize = 5u;
constexpr std::size_t kMovedPrologueSize = 6u; // Three complete push instructions.

struct StreamHookState {
    SRWLOCK admission = SRWLOCK_INIT;
    std::atomic<bool> installed{false};
    std::atomic<uint32_t> in_flight{0u};
    uintptr_t game_base = 0u;
    uint8_t* patch_addr = nullptr;
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    uint64_t detour_handle = 0u; // PengVIn: the detour chain link
#endif
    std::array<uint8_t, kStreamJumpSize> jump{};
    std::atomic<void*> trampoline{nullptr};
    GetCollectionFn fn_get_collection = nullptr;
    GetStreamingModuleFn fn_get_module = nullptr;
    MakeStrIndexFn fn_make_str_index = nullptr;
    IsLoadedFn fn_is_loaded = nullptr;
    SetObjectHandleFn fn_set_object_handle = nullptr;
    SetResourceFlagFn fn_set_resource_flag = nullptr;

    StreamIndex* index = nullptr;
    StreamLogFn log_fn = nullptr;
    void* log_user = nullptr;
    StreamHook* owner = nullptr;
    bool bind_at_mount = true;
    bool early_addons = false;
    EarlyAddonRetry early_retry{};
};

StreamHookState g_stream_hook{};

// Admission closes before restoring the entry point. A call that already
// branched to the detour can always use the retained original trampoline.
class StreamCall {
public:
    explicit StreamCall(const StreamHook* expected_owner = nullptr) noexcept {
        AcquireSRWLockShared(&g_stream_hook.admission);
        original_ = g_stream_hook.trampoline.load(std::memory_order_acquire);
        admitted_ = g_stream_hook.installed.load(std::memory_order_relaxed) &&
                    (expected_owner == nullptr || expected_owner == g_stream_hook.owner);
        if (admitted_) {
            g_stream_hook.in_flight.fetch_add(1u, std::memory_order_relaxed);
        }
        ReleaseSRWLockShared(&g_stream_hook.admission);
    }

    ~StreamCall() noexcept {
        if (admitted_) {
            g_stream_hook.in_flight.fetch_sub(1u, std::memory_order_acq_rel);
        }
    }

    explicit operator bool() const noexcept { return admitted_; }
    void* original() const noexcept { return original_; }
    StreamCall(const StreamCall&) = delete;
    StreamCall& operator=(const StreamCall&) = delete;

private:
    void* original_ = nullptr;
    bool admitted_ = false;
};

template <typename Fn>
Fn addr_to_fn(uintptr_t addr) noexcept {
    Fn fn = nullptr;
    static_assert(sizeof(Fn) == sizeof(uintptr_t), "Function pointer size mismatch");
    std::memcpy(&fn, &addr, sizeof(fn));
    return fn;
}

// Preserve packfile external texture dependency metadata for loose .zdr / .zft / .zdd
// overrides (1.0.2.1): RawStreamer returns -1 for collection virtual +0x1D8 (type 9),
// so RegisterStreamingFile skips marking dependency bits and later dependency lookup
// at 0x0528F310 reads the RawStreamer handle instead of the stock RPF handle.
constexpr uintptr_t kRvaDependencyReadCall = 0x0528F310u;
constexpr uintptr_t kRvaRegisterDependencies = 0x0518C3E0u;

using GetHandleFn = void (VISE_GAME_CALL *)(uint32_t*, uint32_t);
using RegisterDependenciesFn = void (VISE_GAME_CALL *)(uint32_t, uint32_t, void*);

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
vise::core::CallHook g_dependency_hook;
#else
platform::CallHook g_dependency_hook; // PengVIn: the same hook through the host's code patches
#endif
std::atomic<void*> g_original_get_handle{nullptr};

// Indexed by matched_raw_idx (< 0xFFFF): high 32 bits = assigned_str_idx, low 32 bits = stock RPF handle.
std::array<std::atomic<uint64_t>, 0xFFFFu> g_stock_handles{};

void VISE_GAME_CALL dependency_get_handle_detour(uint32_t* out, uint32_t slot) noexcept {
    auto original = addr_to_fn<GetHandleFn>(
        reinterpret_cast<uintptr_t>(g_original_get_handle.load(std::memory_order_acquire)));
    if (original == nullptr) {
        return;
    }
    original(out, slot);
    const StreamCall call;
    if (!call || out == nullptr || *out >= g_stock_handles.size()) {
        return;
    }
    const uint64_t saved = g_stock_handles[*out].load(std::memory_order_acquire);
    if (static_cast<uint32_t>(saved >> 32u) == slot && (static_cast<uint32_t>(saved) >> 16u) != 0u) {
        *out = static_cast<uint32_t>(saved);
    }
}

bool seh_read_object_handle(uint32_t str_index, uint32_t* out_handle) noexcept {
    if (out_handle == nullptr) {
        return false;
    }
    *out_handle = 0u;
    auto original = addr_to_fn<GetHandleFn>(
        reinterpret_cast<uintptr_t>(g_original_get_handle.load(std::memory_order_acquire)));
    if (original == nullptr) {
        return false;
    }
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        uint32_t handle = 0u;
        original(&handle, str_index);
        *out_handle = handle;
        return (handle >> 16u) != 0u;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        *out_handle = 0u;
        return false;
    }
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    }, [&]() noexcept {
        *out_handle = 0u;
        return false;
    });
#endif
}

void seh_register_stock_dependencies(uintptr_t game_base,
                                     uint32_t assigned_str_idx,
                                     uint32_t stock_handle,
                                     void* stock_collection) noexcept {
    if (game_base == 0u || stock_collection == nullptr) {
        return;
    }
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    (void)platform::guarded<bool>([&]() noexcept -> bool {
#endif
        const auto register_deps = addr_to_fn<RegisterDependenciesFn>(game_base + kRvaRegisterDependencies);
        register_deps(assigned_str_idx, stock_handle, stock_collection);
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
    }
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
        return true;
    }, []() noexcept { return false; });
#endif
}

// The detour reads from the same few game structures for every file the game
// registers; see ReadableRegions for why their regions are remembered.
ReadableRegions g_readable_regions;

RegionAnswer query_region(uintptr_t addr) noexcept {
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    return platform::query_region(addr);
#else
    MEMORY_BASIC_INFORMATION mbi{};
    if (!VirtualQuery(reinterpret_cast<const void*>(addr), &mbi, sizeof(mbi))) {
        return {};
    }
    const auto base = reinterpret_cast<uintptr_t>(mbi.BaseAddress);
    return {mbi.State == MEM_COMMIT && (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) == 0u, base,
            base + mbi.RegionSize};
#endif
}

bool is_readable_region(uintptr_t addr, size_t bytes) noexcept {
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    return g_readable_regions.check(addr, bytes, platform::tick_ms(), query_region);
#else
    return g_readable_regions.check(addr, bytes, GetTickCount64(), query_region);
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
        g_readable_regions.forget();
        return false;
    }
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    if (platform::read(addr, dst, len)) {
        return true;
    }
    g_readable_regions.forget();
    return false;
#else
    std::memcpy(dst, reinterpret_cast<const void*>(addr), len);
    return true;
#endif
}

bool safe_read_ptr(uintptr_t addr, uintptr_t& out) noexcept {
    out = 0u;
    return safe_read_bytes(addr, &out, sizeof(out));
}

template <typename Fn>
Fn vtable_slot_fn(uintptr_t vtable_addr, std::size_t byte_offset) noexcept {
    uintptr_t slot_addr = 0u;
    if (vtable_addr > std::numeric_limits<uintptr_t>::max() - byte_offset ||
        !safe_read_ptr(vtable_addr + byte_offset, slot_addr)) {
        return nullptr;
    }
    return addr_to_fn<Fn>(slot_addr);
}

bool safe_read_u32(uintptr_t addr, uint32_t& out) noexcept {
    out = 0u;
    return safe_read_bytes(addr, &out, sizeof(out));
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
// The trampoline pushes nonvolatile registers before resuming the original
// prologue. Register unwind codes for the instructions executed in this block.
struct StreamTrampoline {
    RUNTIME_FUNCTION function;
    std::array<uint8_t, 12u> unwind;
    std::array<uint8_t, 32u> original;
    std::array<uint8_t, 16u> relay;
};
static_assert(offsetof(StreamTrampoline, unwind) % 4u == 0u);

bool prepare_trampoline(StreamTrampoline& code, uintptr_t target, uintptr_t detour) noexcept {
    code.function.BeginAddress = offsetof(StreamTrampoline, original);
    constexpr std::array<uint8_t, 3u> jump_r11{0x41u, 0xFFu, 0xE3u};
    constexpr std::array<uint8_t, 2u> move_r11{0x49u, 0xBBu};
    constexpr std::size_t resume_size = move_r11.size() + sizeof(uintptr_t) + jump_r11.size();
    code.function.EndAddress = code.function.BeginAddress + kMovedPrologueSize + resume_size;
    code.function.UnwindData = offsetof(StreamTrampoline, unwind);
    // UNWIND_INFO v1, three UWOP_PUSH_NONVOL slots ordered by descending offset.
    code.unwind = {1u, 6u, 3u, 0u, 6u, 0xD0u, 4u, 0xE0u, 2u, 0xF0u, 0u, 0u};
    std::memcpy(code.original.data(), kExpectedRegisterPrologue.data(), kMovedPrologueSize);
    // A register jump avoids being interpreted as an epilogue with an already
    // restored stack. R11 is volatile and unused by the overwritten pushes.
    auto* const resume = code.original.data() + kMovedPrologueSize;
    const uintptr_t resume_addr = target + kMovedPrologueSize;
    std::memcpy(resume, move_r11.data(), move_r11.size());
    std::memcpy(resume + move_r11.size(), &resume_addr, sizeof(resume_addr));
    std::memcpy(resume + move_r11.size() + sizeof(resume_addr), jump_r11.data(), jump_r11.size());
    hook_memory::write_abs_jmp64(code.relay.data(), detour);
    return RtlAddFunctionTable(&code.function, 1u, reinterpret_cast<DWORD64>(&code)) != 0;
}
#endif // _WIN32

bool read_verified_raw_streamer(uintptr_t game_base,
                                void*& out_instance,
                                uintptr_t& out_vtable) noexcept {
    out_instance = nullptr;
    out_vtable = 0u;
    if (game_base == 0u) {
        return false;
    }

    uintptr_t inst_addr = 0u;
    if (!safe_read_ptr(game_base + kRvaRawStreamerInstancePtr, inst_addr) || inst_addr == 0u) {
        return false;
    }

    uintptr_t observed_vt = 0u;
    const uintptr_t expected_vt = game_base + kRvaRawStreamerVtable;
    if (!safe_read_ptr(inst_addr, observed_vt) || observed_vt != expected_vt) {
        return false;
    }

    std::array<uintptr_t, kRawStreamerProbeSlots> vt_probe{};
    if (!safe_read_bytes(expected_vt, vt_probe.data(), sizeof(vt_probe))) {
        return false;
    }

    out_instance = reinterpret_cast<void*>(inst_addr);
    out_vtable = expected_vt;
    return true;
}

// Pure-POD SEH helpers (no C++ objects with destructors so MSVC __try compiles cleanly).

bool seh_bind_raw_file(void* raw_streamer,
                       uintptr_t raw_vtable,
                       const char* local_utf8_path,
                       uint16_t* out_raw_idx,
                       StreamAssetMeta* out_meta) noexcept {
    *out_raw_idx = kInvalidRawEntryIndex;
    *out_meta = StreamAssetMeta{};
    if (raw_streamer == nullptr || raw_vtable == 0u || local_utf8_path == nullptr) {
        return false;
    }

    auto fn_get_entry_idx = vtable_slot_fn<GetEntryIndexFn>(raw_vtable, kVtableOffGetEntryIndex);
    auto fn_get_hash32    = vtable_slot_fn<GetHash32Fn>(raw_vtable, kVtableOffGetHash32);
    auto fn_get_hash64    = vtable_slot_fn<GetHash64Fn>(raw_vtable, kVtableOffGetHash64);
    auto fn_get_type_id   = vtable_slot_fn<GetFileTypeIdFn>(raw_vtable, kVtableOffGetFileTypeId);
    auto fn_is_resource   = vtable_slot_fn<IsResourceFn>(raw_vtable, kVtableOffIsResource);

    if (fn_get_entry_idx == nullptr || fn_get_hash32 == nullptr ||
        fn_get_hash64 == nullptr || fn_get_type_id == nullptr || fn_is_resource == nullptr) {
        return false;
    }

#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        const uint16_t raw_idx = fn_get_entry_idx(raw_streamer, local_utf8_path);
        *out_raw_idx = raw_idx;
        if (raw_idx == kInvalidRawEntryIndex) {
            return true;
        }
        const uint32_t raw_handle = static_cast<uint32_t>(raw_idx);
        out_meta->file_type_id = fn_get_type_id(raw_streamer, raw_handle);
        if (out_meta->file_type_id >= kInvalidFileTypeId) {
            return true;
        }
        out_meta->hash32 = fn_get_hash32(raw_streamer, raw_handle);
        out_meta->hash64 = fn_get_hash64(raw_streamer, raw_handle);
        out_meta->is_resource = (fn_is_resource(raw_streamer, raw_handle) != 0u);
        return true;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        *out_raw_idx = kInvalidRawEntryIndex;
        *out_meta = StreamAssetMeta{};
        return false;
    }
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    }, [&]() noexcept {
        *out_raw_idx = kInvalidRawEntryIndex;
        *out_meta = StreamAssetMeta{};
        return false;
    });
#endif
}

bool seh_query_collection_asset(GetCollectionFn fn_get_collection,
                                uintptr_t game_base,
                                uint32_t handle,
                                StreamAssetMeta* out_meta,
                                bool read_resource_version = false,
                                void** out_collection = nullptr) noexcept {
    *out_meta = StreamAssetMeta{};
    if (out_collection != nullptr) {
        *out_collection = nullptr;
    }
    if (fn_get_collection == nullptr || game_base == 0u) {
        return false;
    }

    uintptr_t reg_addr = 0u;
    if (!safe_read_ptr(game_base + kRvaFiCollectionRegistryPtr, reg_addr) || reg_addr == 0u) {
        return false;
    }

#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        void* col = fn_get_collection(reinterpret_cast<void*>(reg_addr), handle);
        if (col == nullptr) {
            return false;
        }
        uintptr_t col_vt = 0u;
        if (!safe_read_ptr(reinterpret_cast<uintptr_t>(col), col_vt) || col_vt == 0u) {
            return false;
        }
        auto fn_get_type_id = vtable_slot_fn<GetFileTypeIdFn>(col_vt, kVtableOffGetFileTypeId);
        auto fn_get_hash32  = vtable_slot_fn<GetHash32Fn>(col_vt, kVtableOffGetHash32);
        auto fn_get_hash64  = vtable_slot_fn<GetHash64Fn>(col_vt, kVtableOffGetHash64);
        if (fn_get_type_id == nullptr || fn_get_hash32 == nullptr || fn_get_hash64 == nullptr) {
            return false;
        }

        const uint32_t type_id = fn_get_type_id(col, handle);
        if (type_id >= kInvalidFileTypeId) {
            return false;
        }
        out_meta->file_type_id = type_id;
        out_meta->hash32 = fn_get_hash32(col, handle);
        out_meta->hash64 = fn_get_hash64(col, handle);
        if (read_resource_version) {
            const bool packfile = (handle >> 16u) != 0u;
            const auto fn_is_resource = vtable_slot_fn<IsResourceFn>(col_vt, kVtableOffIsResource);
            const auto fn_resource_info = vtable_slot_fn<GetResourceInfoFn>(
                col_vt, kVtableOffGetResourceInfo);
            const auto expected_is_resource = addr_to_fn<IsResourceFn>(
                game_base + (packfile ? kRvaPackIsResource : kRvaRawIsResource));
            const auto expected_resource_info = addr_to_fn<GetResourceInfoFn>(
                game_base + (packfile ? kRvaPackGetResourceInfo : kRvaRawGetResourceInfo));
            if (fn_is_resource != expected_is_resource || fn_resource_info != expected_resource_info) {
                return false;
            }
            if (fn_is_resource(col, handle) != 0u) {
                uint32_t info[2]{};
                fn_resource_info(col, info, handle);
                // RegisterStreamingFile takes the high and low version nibbles
                // from the virtual and physical size words respectively.
                out_meta->is_resource = (info[0] & 0x7FFFFFF0u) != 0u;
                out_meta->resource_version = ((info[0] & 0xFu) << 4u) | (info[1] & 0xFu);
            }
        }
        if (out_collection != nullptr) {
            *out_collection = col;
        }
        return true;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        *out_meta = StreamAssetMeta{};
        return false;
    }
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    }, [&]() noexcept {
        *out_meta = StreamAssetMeta{};
        return false;
    });
#endif
}

bool seh_find_existing_slot(GetStreamingModuleFn fn_get_module,
                            MakeStrIndexFn fn_make_str_index,
                            uint32_t file_type_id,
                            uint32_t hash32,
                            uint64_t hash64,
                            uint32_t* out_local_idx,
                            uint32_t* out_str_index) noexcept {
    *out_local_idx = kInvalidLocalSlot;
    *out_str_index = kInvalidStrIndex;
    if (fn_get_module == nullptr || fn_make_str_index == nullptr) {
        return false;
    }

#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        void* mod = fn_get_module(file_type_id);
        if (mod == nullptr) {
            return false;
        }
        const uintptr_t mod_addr = reinterpret_cast<uintptr_t>(mod);
        uintptr_t mod_vt = 0u;
        uint32_t base_index = 0u;
        if (!safe_read_ptr(mod_addr, mod_vt) || mod_vt == 0u ||
            !safe_read_u32(mod_addr + kModOffBaseIndex, base_index)) {
            return false;
        }

        auto fn_uses_hash64 = vtable_slot_fn<ModUsesHash64Fn>(mod_vt, kModVtableOffUsesHash64);
        auto fn_find_slot   = vtable_slot_fn<ModFindSlotFn>(mod_vt, kModVtableOffFindSlot);
        if (fn_uses_hash64 == nullptr || fn_find_slot == nullptr) {
            return false;
        }

        const uint8_t uses_hash64 = fn_uses_hash64(mod);
        StreamingLookupKey key{};
        if (uses_hash64 != 0u) {
            key.kind = kLookupKindHash64;
            key.pad = 0u;
            key.hash = hash64;
        } else {
            key.kind = kLookupKindHash32;
            key.pad = 0u;
            key.hash = static_cast<uint64_t>(hash32);
        }

        uint32_t local_idx = kInvalidLocalSlot;
        fn_find_slot(mod, &local_idx, &key);
        *out_local_idx = local_idx;

        if (local_idx != kInvalidLocalSlot) {
            uint32_t str_index = kInvalidStrIndex;
            (void)fn_make_str_index(base_index, &str_index, local_idx);
            *out_str_index = str_index;
        }
        return true;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        *out_local_idx = kInvalidLocalSlot;
        *out_str_index = kInvalidStrIndex;
        return false;
    }
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    }, [&]() noexcept {
        *out_local_idx = kInvalidLocalSlot;
        *out_str_index = kInvalidStrIndex;
        return false;
    });
#endif
}

bool seh_check_is_loaded(IsLoadedFn fn_is_loaded,
                         uint32_t str_index,
                         bool* out_loaded) noexcept {
    *out_loaded = true; // Fail closed: never risk mutating an asset if check fails
    if (fn_is_loaded == nullptr) {
        return false;
    }
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        *out_loaded = (fn_is_loaded(str_index) != 0u);
        return true;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        *out_loaded = true;
        return false;
    }
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    }, [&]() noexcept {
        *out_loaded = true;
        return false;
    });
#endif
}

bool seh_register_addon(RegisterStreamingFileFn fn_original_register,
                        uint32_t raw_handle,
                        uint32_t* out_str_index) noexcept {
    *out_str_index = kInvalidStrIndex;
    if (fn_original_register == nullptr) {
        return false;
    }
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        uint32_t str_idx = kInvalidStrIndex;
        (void)fn_original_register(&str_idx, raw_handle);
        *out_str_index = str_idx;
        return true;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        *out_str_index = kInvalidStrIndex;
        return false;
    }
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    }, [&]() noexcept {
        *out_str_index = kInvalidStrIndex;
        return false;
    });
#endif
}

MapTypesRequestDetail seh_request_map_types(uintptr_t base, GetStreamingModuleFn get_module,
                                            uint32_t str_index) noexcept {
    MapTypesRequestDetail out{};
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    return platform::guarded<MapTypesRequestDetail>([&]() noexcept -> MapTypesRequestDetail {
#endif
        uintptr_t manager = 0u;
        if (!safe_read_ptr(base + kRvaStreamingManagerPtr, manager) || manager == 0u) {
            out.result = MapTypesRequestResult::NotReady;
            out.reason = "CStreaming manager pointer (0x0764B240) not initialized yet";
            return out;
        }
        void* const mod = get_module(kMapTypesFileTypeId);
        if (mod == nullptr) {
            out.result = MapTypesRequestResult::NotReady;
            out.reason = "MapTypesStore streaming module (typeId=74) not registered yet";
            return out;
        }
        const auto mod_addr = reinterpret_cast<uintptr_t>(mod);
        uintptr_t vtable = 0u;
        uint32_t base_index = 0u;
        uint32_t pool_id = 0u;
        if (mod_addr != base + kRvaMapTypesStore) {
            out.result = MapTypesRequestResult::Failed;
            std::snprintf(out.detail, sizeof(out.detail),
                          "failed to request the registered MapTypesStore resource: store address mismatch (got=0x%llX expected=0x%llX)",
                          static_cast<unsigned long long>(mod_addr),
                          static_cast<unsigned long long>(base + kRvaMapTypesStore));
            return out;
        }
        if (!safe_read_ptr(mod_addr, vtable) ||
            (vtable != base + kRvaMapTypesVtableFinal && vtable != base + kRvaMapTypesVtable)) {
            out.result = MapTypesRequestResult::Failed;
            std::snprintf(out.detail, sizeof(out.detail),
                          "failed to request the registered MapTypesStore resource: unexpected vtable 0x%llX",
                          static_cast<unsigned long long>(vtable));
            return out;
        }
        if (!safe_read_u32(mod_addr + kModOffBaseIndex, base_index) ||
            !safe_read_u32(mod_addr + kModOffPoolId, pool_id) || str_index < base_index) {
            out.result = MapTypesRequestResult::Failed;
            std::snprintf(out.detail, sizeof(out.detail),
                          "failed to request the registered MapTypesStore resource: strIdx=%u < baseIdx=%u or unreadable header",
                          static_cast<unsigned>(str_index), static_cast<unsigned>(base_index));
            return out;
        }
        const uint32_t local_index = str_index - base_index;
        if (local_index >= kInvalidLocalSlot) {
            out.result = MapTypesRequestResult::Failed;
            std::snprintf(out.detail, sizeof(out.detail),
                          "failed to request the registered MapTypesStore resource: localIdx=%u out of range",
                          static_cast<unsigned>(local_index));
            return out;
        }
        const auto get_slot = addr_to_fn<GetModuleSlotFn>(base + kRvaGetModuleSlot);
        const uint32_t store_index = (pool_id & 0x3Fu) << 22u | local_index;
        uint8_t* const slot = get_slot(mod, store_index);
        if (slot == nullptr) {
            out.result = MapTypesRequestResult::Failed;
            std::snprintf(out.detail, sizeof(out.detail),
                          "failed to request the registered MapTypesStore resource: GetModuleSlot returned null (localIdx=%u)",
                          static_cast<unsigned>(local_index));
            return out;
        }

        // Stock data-file loader at +0x05807E81 marks the MapTypesStore slot and
        // acquires a permanent request keyed by its local index. The engine
        // deduplicates this reference in the same table used by stock mounts.
        slot[0xCu] |= 1u;
        constexpr uint16_t request_flags = 2u;
        MapTypesRequestLookup lookup{};
        const auto request = addr_to_fn<RequestPermanentMapTypesFn>(base + kRvaRequestPermanentMapTypes);
        request(&lookup, &store_index, &str_index, &request_flags);
        if (lookup.inserted <= 1u) {
            out.result = MapTypesRequestResult::Requested;
            std::snprintf(out.detail, sizeof(out.detail),
                          "requested a permanent MapTypesStore reference (strIdx=%u localIdx=%u %s)",
                          static_cast<unsigned>(str_index), static_cast<unsigned>(local_index),
                          lookup.inserted == 1u ? "inserted" : "existing");
            return out;
        }
        out.result = MapTypesRequestResult::Failed;
        std::snprintf(out.detail, sizeof(out.detail),
                      "failed to request the registered MapTypesStore resource: unexpected insert state %u",
                      static_cast<unsigned>(lookup.inserted));
        return out;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        out.result = MapTypesRequestResult::Failed;
        std::snprintf(out.detail, sizeof(out.detail),
                      "failed to request the registered MapTypesStore resource: SEH exception (strIdx=%u)",
                      static_cast<unsigned>(str_index));
        return out;
    }
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    }, [str_index]() noexcept {
        MapTypesRequestDetail failed{};
        failed.result = MapTypesRequestResult::Failed;
        std::snprintf(failed.detail, sizeof(failed.detail),
                      "failed to request the registered MapTypesStore resource: fault (strIdx=%u)",
                      static_cast<unsigned>(str_index));
        return failed;
    });
#endif
}

// The bit SetResourceFlag writes. An unreadable one counts as set, so a raw file
// never takes the place of what may be a resource.
bool slot_is_resource(uintptr_t game_base, uint32_t str_index) noexcept {
    const uint32_t bit = str_index & 0x0FFFFFFFu;
    uintptr_t flags = 0u;
    uint32_t word = 0u;
    if (!safe_read_bytes(game_base + kRvaResourceFlagsPtr, &flags, sizeof(flags)) || flags == 0u ||
        !safe_read_bytes(flags + static_cast<uintptr_t>(bit >> 5u) * sizeof(word), &word, sizeof(word))) {
        return true;
    }
    return ((word >> (bit & 31u)) & 1u) != 0u;
}

bool seh_replace_object_handle(SetObjectHandleFn fn_set_handle,
                               SetResourceFlagFn fn_set_resource,
                               uint32_t str_index,
                               uint32_t raw_handle,
                               uint8_t is_resource) noexcept {
    if (fn_set_handle == nullptr || fn_set_resource == nullptr) {
        return false;
    }
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        uint32_t idx_copy = str_index;
        fn_set_handle(&idx_copy, raw_handle);
        fn_set_resource(str_index, is_resource);
        return true;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#elif !defined(_WIN32) || defined(PENGVIN_NATIVE)
    }, []() noexcept { return false; });
#endif
}

bool seh_module_uses_hash64(GetStreamingModuleFn fn_get_module,
                            uint32_t file_type_id,
                            bool* out_uses_hash64) noexcept {
    *out_uses_hash64 = false;
    if (fn_get_module == nullptr) {
        return false;
    }
#if defined(VISE_OS_WINDOWS)
    __try {
#else // PengVIn: its own guard, as in seh_check_is_loaded
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        void* mod = fn_get_module(file_type_id);
        uintptr_t mod_vt = 0u;
        if (mod == nullptr || !safe_read_ptr(reinterpret_cast<uintptr_t>(mod), mod_vt) || mod_vt == 0u) {
            return false;
        }
        const auto fn_uses_hash64 = vtable_slot_fn<ModUsesHash64Fn>(mod_vt, kModVtableOffUsesHash64);
        if (fn_uses_hash64 == nullptr) {
            return false;
        }
        *out_uses_hash64 = fn_uses_hash64(mod) != 0u;
        return true;
#if defined(VISE_OS_WINDOWS)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        *out_uses_hash64 = false;
        return false;
    }
#else
    }, [&]() noexcept {
        *out_uses_hash64 = false;
        return false;
    });
#endif
}

// New assets named by their number (`addon/0x<16 hex>.<ext>`). RegisterStreamingFile
// registers a loose file under the hash RawStreamer gives it, that of its file name.
// RawStreamer's GetHash64 slot (+0x2B8) is led through raw_hash64_detour, which
// answers the number for these files' handles and asks the original for every other
// one; register_numbered_addon checks that the slot is then found under the number. The slot is patched only once such a file is
// registered, and only while it still holds the 1.0.2.1 function. The module is
// pinned at install, so a caller still inside the detour after uninstall is safe.
std::array<std::atomic<uint64_t>, 0xFFFFu> g_raw_keys{};
std::atomic<GetHash64Fn> g_original_raw_hash64{nullptr};
void** g_raw_hash64_slot = nullptr;

uint64_t VISE_GAME_CALL raw_hash64_detour(void* self, uint32_t handle) noexcept {
    if (handle < g_raw_keys.size()) {
        const uint64_t key = g_raw_keys[handle].load(std::memory_order_acquire);
        if (key != 0u) {
            return key;
        }
    }
    const auto original = g_original_raw_hash64.load(std::memory_order_acquire);
    return original != nullptr ? original(self, handle) : 0u;
}

#if defined(VISE_OS_WINDOWS)
bool seh_exchange_slot(void** slot, void* expected, void* replacement) noexcept {
#if defined(_MSC_VER)
    __try {
#endif
        return InterlockedCompareExchangePointer(slot, replacement, expected) == expected;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#endif
}

bool swap_vtable_slot(void** slot, void* expected, void* replacement) noexcept {
    DWORD old_protect = 0u;
    if (VirtualProtect(slot, sizeof(void*), PAGE_READWRITE, &old_protect) == 0) {
        return false;
    }
    const bool swapped = seh_exchange_slot(slot, expected, replacement);
    DWORD ignored = 0u;
    (void)VirtualProtect(slot, sizeof(void*), old_protect, &ignored);
    return swapped;
}
#else
// PengVIn: through the host, which keeps the title's page protections itself.
bool swap_vtable_slot(void** slot, void* expected, void* replacement) noexcept {
    return platform::swap_slot(slot, expected, replacement);
}
#endif

// Called on the title thread during sync only.
bool set_raw_key(uintptr_t game_base, uint32_t raw_handle, uint64_t key) noexcept {
    if (raw_handle >= g_raw_keys.size()) {
        return false;
    }
    if (key != 0u && g_raw_hash64_slot == nullptr) {
        auto* const slot = reinterpret_cast<void**>(game_base + kRvaRawStreamerVtable + kVtableOffGetHash64);
        auto* const original = reinterpret_cast<void*>(game_base + kRvaRawGetHash64);
        uintptr_t current = 0u;
        if (!safe_read_ptr(reinterpret_cast<uintptr_t>(slot), current) ||
            current != reinterpret_cast<uintptr_t>(original)) {
            return false; // Another build, or someone else's hook: leave it alone.
        }
        g_original_raw_hash64.store(addr_to_fn<GetHash64Fn>(current), std::memory_order_release);
        if (!swap_vtable_slot(slot, original, reinterpret_cast<void*>(&raw_hash64_detour))) {
            return false;
        }
        g_raw_hash64_slot = slot;
    }
    g_raw_keys[raw_handle].store(key, std::memory_order_release);
    return key == 0u || g_raw_hash64_slot != nullptr;
}

// False while the slot still holds the detour (the swap failed, or another hook went
// in front of it, which is left alone); the cleared keys make the detour pass through.
bool restore_raw_hash64_slot() noexcept {
    for (auto& key : g_raw_keys) {
        key.store(0u, std::memory_order_release);
    }
    if (g_raw_hash64_slot != nullptr) {
        const auto original = g_original_raw_hash64.load(std::memory_order_acquire);
        if (swap_vtable_slot(g_raw_hash64_slot, reinterpret_cast<void*>(&raw_hash64_detour),
                             reinterpret_cast<void*>(original))) {
            g_raw_hash64_slot = nullptr;
        }
    }
    return g_raw_hash64_slot == nullptr;
}

void emit_stream_log(StreamLogFn log_fn,
                     void* log_user,
                     StreamEventKind kind,
                     const char* asset_path,
                     const char* detail) noexcept {
    if (log_fn == nullptr) {
        return;
    }
    try {
        log_fn(kind, asset_path, detail, log_user);
    } catch (...) {
    }
}

std::size_t bind_pending_entries_live(StreamIndex* index,
                                      uintptr_t game_base,
                                      StreamLogFn log_fn,
                                      void* log_user,
                                      std::size_t* out_failures = nullptr) noexcept {
    if (out_failures != nullptr) {
        *out_failures = 0u;
    }
    if (index == nullptr || game_base == 0u) {
        return 0u;
    }

    void* raw_streamer = nullptr;
    uintptr_t raw_vtable = 0u;
    if (!read_verified_raw_streamer(game_base, raw_streamer, raw_vtable)) {
        return 0u;
    }

    try {
        uint64_t gen = 0u;
        const auto snapshot = index->snapshot_entries(&gen);
        std::size_t bound_count = 0u;
        std::size_t fail_count = 0u;

        for (std::size_t i = 0u; i < snapshot.size(); ++i) {
            const auto& entry = snapshot[i];
            if (entry.state != StreamEntryState::Pending) {
                continue;
            }

            if (const char* rejected = preflight_stream_file(entry.local_utf8_path, entry.ext)) {
                index->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                index->record_bind_failure();
                ++fail_count;
                emit_stream_log(log_fn, log_user, StreamEventKind::BindFailed,
                                entry.local_utf8_path.c_str(), rejected);
                continue;
            }

            uint16_t raw_idx = kInvalidRawEntryIndex;
            StreamAssetMeta meta{};
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
            const std::string raw_path = raw_streamer_path_for_local_file(entry.local_utf8_path);
            const bool via_xg = (raw_path != entry.local_utf8_path);
#else
            // PengVIn: RawStreamer opens the file itself, by the path the title sees it at.
            std::string raw_path = entry.local_utf8_path;
            (void)platform::to_title_path(raw_path);
            const bool via_xg = false;
#endif
            const bool call_ok = seh_bind_raw_file(
                raw_streamer, raw_vtable, raw_path.c_str(), &raw_idx, &meta);

            if (!call_ok || raw_idx == kInvalidRawEntryIndex ||
                meta.file_type_id >= kInvalidFileTypeId ||
                (meta.hash32 == 0u && meta.hash64 == 0u)) {
                index->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                index->record_bind_failure();
                ++fail_count;
                const char* reason = !call_ok
                                         ? "exception while querying RawStreamer"
                                         : (raw_idx == kInvalidRawEntryIndex
                                                ? "RawStreamer::GetEntryIndex returned 0xFFFF"
                                                : (meta.file_type_id >= kInvalidFileTypeId
                                                       ? "unknown RAGE streaming file type ID (0xFF)"
                                                       : "RawStreamer asset has zero hash32 and hash64"));
                emit_stream_log(log_fn, log_user, StreamEventKind::BindFailed,
                                entry.local_utf8_path.c_str(), reason);
                continue;
            }

            if (const char* rejected = resource_bind_error(entry, meta)) {
                index->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                index->record_bind_failure();
                ++fail_count;
                emit_stream_log(log_fn, log_user, StreamEventKind::BindFailed,
                                entry.local_utf8_path.c_str(), rejected);
                continue;
            }

            if (uint64_t number = 0u;
                parse_entry_number_stem(entry.stem, number) && is_mount_only_stream_type(meta.file_type_id)) {
                index->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                index->record_bind_failure();
                ++fail_count;
                emit_stream_log(log_fn, log_user, StreamEventKind::BindFailed,
                                entry.local_utf8_path.c_str(),
                                "maps and bounds are replaced by name only, not by number");
                continue;
            }
            apply_entry_number(entry.stem, meta);
            if (index->bind_entry_if_generation(
                    gen, i, raw_idx, meta.file_type_id, meta.hash32, meta.hash64, meta.is_resource)) {
                ++bound_count;
                char detail[128];
                std::snprintf(detail, sizeof(detail),
                              "rawIdx=%u typeId=%u rsc=%u%s",
                              static_cast<unsigned>(raw_idx),
                              static_cast<unsigned>(meta.file_type_id),
                              meta.is_resource ? 1u : 0u,
                              via_xg ? " via=xg:" : "");
                emit_stream_log(log_fn, log_user, StreamEventKind::Bound,
                                entry.local_utf8_path.c_str(), detail);
            }
        }

        if (out_failures != nullptr) {
            *out_failures = fail_count;
        }
        return bound_count;
    } catch (...) {
        return 0u;
    }
}

StreamSyncSummary sync_stream_entries(StreamIndex& index, RegisterStreamingFileFn original,
                                      EarlyAddonRetry* early_retry) noexcept;

uint32_t* VISE_GAME_CALL register_streaming_file_detour(uint32_t* out_str_index, uint32_t handle) {
    const StreamCall call;
    const auto original = addr_to_fn<RegisterStreamingFileFn>(reinterpret_cast<uintptr_t>(
        call.original()));
    // Admission can fail while the jmp is still the first instruction (uninstall
    // publishes installed=false before the prologue bytes are restored). A null
    // trampoline must not be called: that is an instant CTD on the streaming thread.
    if (original == nullptr) {
        return out_str_index;
    }
    if (!call) {
        return original(out_str_index, handle);
    }

    StreamIndex* const index = g_stream_hook.index;
    if (index == nullptr) {
        return original(out_str_index, handle);
    }
    const StreamLogFn log_fn = g_stream_hook.log_fn;
    void* const log_user = g_stream_hook.log_user;
    const GetCollectionFn fn_get_collection = g_stream_hook.fn_get_collection;
    const uintptr_t game_base = g_stream_hook.game_base;
    const bool packfile = (handle >> 16u) != 0u;

    // RawStreamer mutations belong on the mount or title thread. In particular,
    // a watcher that detects the singleton must never bind loose files itself.
    if (packfile && index->enabled()) {
        const auto sync = index->try_sync();
        if (sync) {
            if (g_stream_hook.early_addons) {
                const auto summary = sync_stream_entries(*index, original, &g_stream_hook.early_retry);
                g_stream_hook.early_addons = summary.not_ready != 0u;
            } else if (g_stream_hook.bind_at_mount) {
                (void)bind_pending_entries_live(index, game_base, log_fn, log_user);
                g_stream_hook.bind_at_mount = false;
            }
        }
    }

    uint32_t effective_handle = handle;
    bool intercepted = false;
    std::size_t matched_entry_idx = 0u;
    uint64_t matched_gen = 0u;
    uint16_t matched_raw_idx = kInvalidRawEntryIndex;
    uint32_t matched_type_id = kInvalidFileTypeId;
    void* stock_collection = nullptr;
    std::string matched_path;

    if (index->enabled() && index->has_bound_entries()) {
        index->record_register_call();

        // Only intercept packfile handles (collectionId = handle >> 16 != 0).
        if (packfile) {
            try {
                StreamAssetMeta meta{};
                if (seh_query_collection_asset(fn_get_collection, game_base, handle, &meta)) {
                    bool raw_resource = false;
                    if (index->lookup_override(
                            meta.file_type_id,
                            meta.hash32,
                            meta.hash64,
                            &matched_raw_idx,
                            &matched_entry_idx,
                            &matched_path,
                            &matched_gen, &raw_resource) &&
                        matched_raw_idx != kInvalidRawEntryIndex) {
                        StreamAssetMeta stock{}, loose{};
                        // A stock asset that does not say what it is may be a resource.
                        if (!raw_resource &&
                            (!seh_query_collection_asset(fn_get_collection, game_base, handle, &stock, true) ||
                             stock.is_resource)) {
                            index->mark_entry_state_if_generation(matched_gen, matched_entry_idx, StreamEntryState::Failed);
                            index->record_bind_failure();
                            emit_stream_log(log_fn, log_user, StreamEventKind::BindFailed,
                                            matched_path.c_str(), unreadable_resource_error(matched_path));
                        } else if ((meta.file_type_id != kDrawableType && !is_mount_only_stream_type(meta.file_type_id)) ||
                            (seh_query_collection_asset(fn_get_collection, game_base, handle, &stock, true,
                                                        &stock_collection) &&
                             seh_query_collection_asset(fn_get_collection, game_base, matched_raw_idx, &loose, true) &&
                             matches_map_override(stock, loose))) {
                            effective_handle = matched_raw_idx;
                            matched_type_id = meta.file_type_id;
                            intercepted = true;
                            if (stock_collection == nullptr && has_stock_texture_list(matched_type_id)) {
                                StreamAssetMeta unused{};
                                (void)seh_query_collection_asset(fn_get_collection, game_base, handle, &unused, false,
                                                                 &stock_collection);
                            }
                            index->mark_entry_state_if_generation(
                                matched_gen, matched_entry_idx, StreamEntryState::InterceptedAtMount);
                        } else {
                            index->mark_entry_state_if_generation(
                                matched_gen, matched_entry_idx, StreamEntryState::Failed);
                            emit_stream_log(log_fn, log_user, StreamEventKind::SyncError,
                                            matched_path.c_str(),
                                            "map/drawable override requires matching stock hash64 and RSC8 version");
                        }
                    }
                }
            } catch (...) {
                effective_handle = handle;
                intercepted = false;
            }
        }
    }

    uint32_t* result = original(out_str_index, effective_handle);

    if (intercepted && index != nullptr) {
        try {
            const uint32_t* idx_ptr = (out_str_index != nullptr) ? out_str_index : result;
            uint32_t assigned_str_idx = kInvalidStrIndex;
            // C++ catch below does not stop an access violation. A bad out-pointer
            // during an MLO mount burst has to miss, not kill the streaming thread.
            if (idx_ptr != nullptr &&
                !safe_read_u32(reinterpret_cast<uintptr_t>(idx_ptr), assigned_str_idx)) {
                assigned_str_idx = kInvalidStrIndex;
            }
            if (!valid_stream_index(assigned_str_idx)) {
                index->mark_entry_state_if_generation(
                    matched_gen, matched_entry_idx, StreamEntryState::Failed);
                emit_stream_log(log_fn, log_user, StreamEventKind::SyncError,
                                matched_path.c_str(), "mount override returned an invalid streaming index");
                return result;
            }
            if (has_stock_texture_list(matched_type_id) && stock_collection != nullptr &&
                matched_raw_idx < g_stock_handles.size()) {
                const uint64_t saved = (uint64_t{assigned_str_idx} << 32u) | uint64_t{handle};
                g_stock_handles[matched_raw_idx].store(saved, std::memory_order_release);
                seh_register_stock_dependencies(game_base, assigned_str_idx, handle, stock_collection);
            }
            index->mark_entry_state_if_generation(
                matched_gen, matched_entry_idx, StreamEntryState::InterceptedAtMount, assigned_str_idx);
            index->record_mount_intercept();

            char detail[160];
            std::snprintf(detail, sizeof(detail),
                          "mount intercept: rpfHandle=0x%08X -> rawIdx=%u (typeId=%u strIdx=%u)",
                          handle,
                          static_cast<unsigned>(matched_raw_idx),
                          static_cast<unsigned>(matched_type_id),
                          static_cast<unsigned>(assigned_str_idx));
            emit_stream_log(log_fn, log_user,
                            StreamEventKind::InterceptedAtMount,
                            matched_path.c_str(), detail);
        } catch (...) {
        }
    }

    return result;
}

#endif // VISE_VFS_STREAM_WIN64

} // namespace

bool register_startup_fragments_1021(uintptr_t image, void* provider) noexcept {
#if VISE_VFS_STREAM_WIN64 && (defined(_WIN32) && !defined(PENGVIN_NATIVE)) // PengVIn: private Windows startup probe
    // Owner-thread only, after the provider's outer mount lock has been released.
    void* raw = nullptr;
    uintptr_t table = 0;
    if (provider == nullptr || !read_verified_raw_streamer(image, raw, table)) return false;
    auto reg = reinterpret_cast<RegisterStreamingFileFn>(image + kRvaRegisterStreamingFile);
    if (std::memcmp(reinterpret_cast<void*>(reg), kExpectedRegisterPrologue.data(),
                    kExpectedRegisterPrologue.size()) != 0) {
        return false;
    }
    auto module = reinterpret_cast<GetStreamingModuleFn>(image + kRvaGetStreamingModuleByTypeId);
    auto make = reinterpret_cast<MakeStrIndexFn>(image + kRvaMakeStrIndex);
    using Resolve = void* (*)(const char*, uint8_t);
    auto resolve = reinterpret_cast<Resolve>(image + 0x968480u);
    struct File {
        std::string path;
        uint64_t expected = 0;
        uint32_t type = 0;
        uint16_t entry = 0;
        StreamAssetMeta meta{};
    };
    try {
        wchar_t path[32768]{};
        const DWORD length = GetEnvironmentVariableW(L"VISE_STARTUP_RESOURCES", path, 32768);
        if (length == 0u || length >= 32768u) return false;
        const StartupManifest manifest = load_startup_resource_manifest(std::filesystem::path(path));
        if (manifest.status != StartupManifestStatus::Ok) return false;
        std::vector<File> files;
        files.reserve(manifest.files.size());
        for (const auto& spec : manifest.files) {
            File file;
            file.path = spec.vfs_path;
            file.expected = spec.expected;
            file.type = spec.type;
            files.push_back(std::move(file));
        }
        if (files.empty()) return false;
        uint32_t local = 0;
        uint32_t index = 0;
        for (auto& fragment : files) {
            if (resolve(fragment.path.c_str(), 1) != provider ||
                !seh_bind_raw_file(raw, table, fragment.path.c_str(), &fragment.entry, &fragment.meta)) {
                return false;
            }
            std::fprintf(stderr, "VISE_PREPARE %s entry=%u type=%u resource=%d hash=%llx\n",
                         fragment.path.c_str(), static_cast<unsigned>(fragment.entry),
                         static_cast<unsigned>(fragment.meta.file_type_id),
                         fragment.meta.is_resource ? 1 : 0,
                         static_cast<unsigned long long>(fragment.meta.hash64));
            const uint64_t observed = fragment.type == 11u
                ? static_cast<uint64_t>(fragment.meta.hash32)
                : fragment.meta.hash64;
            if (fragment.entry == kInvalidRawEntryIndex || fragment.meta.file_type_id != fragment.type ||
                !fragment.meta.is_resource || observed != fragment.expected ||
                !seh_find_existing_slot(module, make, fragment.type, fragment.meta.hash32,
                                        fragment.meta.hash64, &local, &index) ||
                local != kInvalidLocalSlot) {
                return false;
            }
        }
        for (auto& fragment : files) {
            uint32_t assigned = kInvalidStrIndex;
            if (!seh_register_addon(reg, fragment.entry, &assigned) ||
                !seh_find_existing_slot(module, make, fragment.type, fragment.meta.hash32,
                                        fragment.meta.hash64, &local, &index)) {
                return false;
            }
            std::fprintf(stderr, "VISE_FRAGMENT %s assigned=%u local=%u lookup=%u\n",
                         fragment.path.c_str(), assigned, local, index);
            if (assigned == kInvalidStrIndex || local == kInvalidLocalSlot || index != assigned) return false;
        }
        return true;
    } catch (...) {
        return false;
    }
#else
    (void)image;
    (void)provider;
    return false;
#endif
}

StreamHook::~StreamHook() noexcept {
    (void)uninstall();
}

StreamHookInstallResult StreamHook::install(uintptr_t base,
                                            StreamIndex* index,
                                            StreamLogFn log_fn,
                                            void* log_user,
                                            std::string* out_detail) noexcept {
#if !VISE_VFS_STREAM_WIN64
    (void)base;
    (void)index;
    (void)log_fn;
    (void)log_user;
    set_detail_msg(out_detail, "Win64 host required for live RAGE9 RawStreamer/RegisterStreamingFile hook");
    return StreamHookInstallResult::UnsupportedPlatform;
#else
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    if (!platform::live()) {
        set_detail_msg(out_detail, platform::missing_reason());
        return StreamHookInstallResult::UnsupportedPlatform;
    }
#endif
    if (index == nullptr) {
        set_detail_msg(out_detail, "StreamIndex pointer is null");
        return StreamHookInstallResult::RawStreamerNotReady;
    }

    if (base == 0u) {
        set_detail_msg(out_detail, "VI 1.0.2.1 (game_scarlett_master.exe) image not mapped yet");
        return StreamHookInstallResult::GameImageNotFound;
    }

    // Verify RawStreamer::sm_Instance singleton and vtable == base + 0x0631CDD0
    void* raw_streamer = nullptr;
    uintptr_t raw_vtable = 0u;
    if (!read_verified_raw_streamer(base, raw_streamer, raw_vtable)) {
        set_detail_msg(out_detail, "RawStreamer::sm_Instance not initialized yet (vtable 0x0631CDD0 check)");
        return StreamHookInstallResult::RawStreamerNotReady;
    }
    (void)raw_streamer;
    (void)raw_vtable;

    // Verify exact 16-byte position-independent prologue at RVA 0x0258E220
    const uintptr_t target_addr = base + kRvaRegisterStreamingFile;
    std::array<uint8_t, 16u> observed_prologue{};
    if (!vise::scarlett::executable_code_at(target_addr) ||
        !safe_read_bytes(target_addr, observed_prologue.data(), observed_prologue.size()) ||
        observed_prologue != kExpectedRegisterPrologue) {
        set_detail_msg(out_detail, "strPackfileManager::RegisterStreamingFile prologue mismatch at RVA 0x0258E220");
        return StreamHookInstallResult::PrologueMismatch;
    }

    struct AdmissionLock {
        AdmissionLock() noexcept { AcquireSRWLockExclusive(&g_stream_hook.admission); }
        ~AdmissionLock() noexcept { ReleaseSRWLockExclusive(&g_stream_hook.admission); }
    } admission;
    if (g_stream_hook.installed.load(std::memory_order_relaxed)) {
        return StreamHookInstallResult::AlreadyInstalled;
    }
    if (g_stream_hook.patch_addr != nullptr ||
        g_stream_hook.in_flight.load(std::memory_order_acquire) != 0u) {
        set_detail_msg(out_detail, "previous stream hook has not retired");
        return StreamHookInstallResult::PatchBusy;
    }

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    // PengVIn: the function joins PengVIn's detour chain, checked against the same 16 bytes.
    // PengVIn builds the trampoline and its unwind data. Callers that reach the detour wait on
    // admission, which this holds until the original below is published.
    uintptr_t original = 0u;
    const uint32_t status = platform::install_detour(
        target_addr, kExpectedRegisterPrologue.data(), kExpectedRegisterPrologue.size(),
        reinterpret_cast<uintptr_t>(&register_streaming_file_detour), &original,
        &g_stream_hook.detour_handle);
    if (status != PENGVIN_HOOK_OK || original == 0u) {
        set_detail_msg(out_detail, platform::detour_status_name(status));
        // Near memory can be refused for a moment while the title starts, so that is tried again as well.
        return platform::detour_busy(status) || status == PENGVIN_HOOK_NO_MEMORY
                   ? StreamHookInstallResult::PatchBusy
               : platform::detour_bytes_differ(status)     ? StreamHookInstallResult::PrologueMismatch
                                                           : StreamHookInstallResult::ProtectFailed;
    }
    g_stream_hook.trampoline.store(reinterpret_cast<void*>(original), std::memory_order_release);
    auto* const target = reinterpret_cast<uint8_t*>(target_addr);
    const std::array<uint8_t, kStreamJumpSize> jump{};
    struct { const char* error; } patch{nullptr};
    // After the register detour, which upstream takes the call hook out again without. Drawables
    // still load when this one is refused, but without the stock textures they depend on.
    constexpr std::array<uint8_t, 5> kExpectedDependencyReadCall{0xE8u, 0xDBu, 0x0Eu, 0xBEu, 0xFFu};
    if (!g_dependency_hook.install(base + kRvaDependencyReadCall,
                                   reinterpret_cast<uintptr_t>(&dependency_get_handle_detour),
                                   kExpectedDependencyReadCall, g_original_get_handle)) {
        patch.error = "hooked strPackfileManager::RegisterStreamingFile (RVA 0x0258E220); .zdr/.zft/.zdd "
                      "dependency call (RVA 0x0528F310) not hooked";
    }
#else
    hook_memory::ExecutableBlock block(target_addr);
    if (block.data() == nullptr) {
        set_detail_msg(out_detail, "could not allocate a near RegisterStreamingFile trampoline");
        return StreamHookInstallResult::TrampolineAllocFailed;
    }

    auto* const code = ::new (block.data()) StreamTrampoline{};
    const auto detour = reinterpret_cast<uintptr_t>(&register_streaming_file_detour);
    int32_t displacement = 0;
    if (!hook_memory::rel32(target_addr + kStreamJumpSize,
                            reinterpret_cast<uintptr_t>(code->relay.data()), displacement) ||
        !prepare_trampoline(*code, target_addr, detour)) {
        set_detail_msg(out_detail, "could not prepare RegisterStreamingFile trampoline");
        return StreamHookInstallResult::TrampolineAllocFailed;
    }
    if (!block.make_executable()) {
        (void)RtlDeleteFunctionTable(&code->function);
        set_detail_msg(out_detail, "could not make RegisterStreamingFile trampoline executable");
        return StreamHookInstallResult::ProtectFailed;
    }

    // A caller can have branched to the detour before admission closes. Keep
    // both the ASI and published trampoline mapped for that caller.
    HMODULE module = nullptr;
    if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
                            reinterpret_cast<LPCWSTR>(detour), &module)) {
        (void)RtlDeleteFunctionTable(&code->function);
        set_detail_msg(out_detail, "could not pin the streaming detour module");
        return StreamHookInstallResult::ProtectFailed;
    }

    constexpr std::array<uint8_t, 5> kExpectedDependencyReadCall{0xE8u, 0xDBu, 0x0Eu, 0xBEu, 0xFFu};
    std::string dep_error;
    const bool dep_hook_installed = g_dependency_hook.install(
        reinterpret_cast<void*>(base + kRvaDependencyReadCall),
        reinterpret_cast<void*>(&dependency_get_handle_detour),
        kExpectedDependencyReadCall,
        g_original_get_handle,
        &dep_error);

    std::array<uint8_t, kStreamJumpSize> jump{0xE9u};
    std::memcpy(jump.data() + 1u, &displacement, sizeof(displacement));
    auto* const target = reinterpret_cast<uint8_t*>(target_addr);
    const auto patch = hook_memory::patch_code(
        target, kExpectedRegisterPrologue, 0u, jump, &g_stream_hook.trampoline, code->original.data());
    if (!patch.committed) {
        if (dep_hook_installed) {
            (void)g_dependency_hook.uninstall();
        }
        (void)RtlDeleteFunctionTable(&code->function);
        set_detail_msg(out_detail, patch.error);
        return patch.differs_at == hook_memory::no_difference
                   ? StreamHookInstallResult::PatchBusy
                   : StreamHookInstallResult::PrologueMismatch;
    }

    block.retain();
#endif
    g_stream_hook.game_base = base;
    g_stream_hook.patch_addr = target;
    g_stream_hook.jump = jump;
    g_stream_hook.fn_get_collection    = addr_to_fn<GetCollectionFn>(base + kRvaGetCollection);
    g_stream_hook.fn_get_module         = addr_to_fn<GetStreamingModuleFn>(base + kRvaGetStreamingModuleByTypeId);
    g_stream_hook.fn_make_str_index     = addr_to_fn<MakeStrIndexFn>(base + kRvaMakeStrIndex);
    g_stream_hook.fn_is_loaded          = addr_to_fn<IsLoadedFn>(base + kRvaIsLoaded);
    g_stream_hook.fn_set_object_handle  = addr_to_fn<SetObjectHandleFn>(base + kRvaSetObjectHandle);
    g_stream_hook.fn_set_resource_flag  = addr_to_fn<SetResourceFlagFn>(base + kRvaSetResourceFlag);
    g_stream_hook.index = index;
    g_stream_hook.log_fn = log_fn;
    g_stream_hook.log_user = log_user;
    g_stream_hook.owner = this;
    g_stream_hook.bind_at_mount = true;
    g_stream_hook.early_addons = early_addons_requested_;
    g_stream_hook.early_retry = {};
    g_stream_hook.installed.store(true, std::memory_order_release);

    set_detail_msg(out_detail, patch.error != nullptr ? patch.error :
                   "hooked strPackfileManager::RegisterStreamingFile (RVA 0x0258E220)");
    return StreamHookInstallResult::Installed;
#endif
}

#if VISE_VFS_STREAM_WIN64
namespace {

StreamSyncSummary sync_stream_entries(StreamIndex& stream_index, RegisterStreamingFileFn original,
                                      EarlyAddonRetry* early_retry) noexcept {
    StreamSyncSummary summary{};
    auto* const index = &stream_index;
    const bool early_addons_only = early_retry != nullptr;
    const auto active_log_fn = g_stream_hook.log_fn;
    void* const active_log_user = g_stream_hook.log_user;
    if (!early_addons_only || !early_retry->prepared(stream_index)) {
        summary.bound_now = bind_pending_entries_live(
            index, g_stream_hook.game_base, active_log_fn, active_log_user, &summary.failures);
        g_stream_hook.bind_at_mount = false;
    }

    // Step 2: reconcile BoundToRaw entries safely on the title/mount thread
    try {
        const auto reconcile = [&](uint64_t gen, std::size_t i, const StreamEntry& entry) {
            if (entry.state != StreamEntryState::BoundToRaw ||
                entry.raw_entry_idx == kInvalidRawEntryIndex ||
                entry.file_type_id >= kInvalidFileTypeId ||
                is_mount_only_stream_type(entry.file_type_id)) {
                return false;
            }
            uint32_t local_idx = kInvalidLocalSlot;
            uint32_t str_index = kInvalidStrIndex;
            if (!seh_find_existing_slot(
                    g_stream_hook.fn_get_module,
                    g_stream_hook.fn_make_str_index,
                    entry.file_type_id,
                    entry.hash32,
                    entry.hash64,
                    &local_idx,
                    &str_index)) {
                // Streaming module not initialized yet; keep BoundToRaw to retry on a later call
                ++summary.not_ready;
                return true;
            }

            bool loaded = false;
            if (local_idx != kInvalidLocalSlot && str_index != kInvalidStrIndex) {
                if (!seh_check_is_loaded(g_stream_hook.fn_is_loaded, str_index, &loaded)) {
                    // Fail closed if IsLoaded check faulted
                    loaded = true;
                }
            }

            const StreamSyncPlan plan = plan_stream_sync(local_idx, str_index, loaded);
            if (early_addons_only && plan.action != StreamSyncAction::RegisterAddon) {
                return false; // An addon/ file matching a stock slot is left to tick sync
            }

            if (uint64_t number = 0u; plan.action == StreamSyncAction::RegisterAddon &&
                                      parse_entry_number_stem(entry.stem, number)) {
                if (early_addons_only) {
                    return false; // The archive with the asset may not be mounted yet
                }
                if (!is_early_addon_path(entry.local_utf8_path)) {
                    index->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                    ++summary.failures;
                    emit_stream_log(active_log_fn, active_log_user, StreamEventKind::SyncError,
                                    entry.local_utf8_path.c_str(), kNoStockNumberReason);
                    return true;
                }
                const uintptr_t game_base = g_stream_hook.game_base;
                uint32_t new_str_index = kInvalidStrIndex;
                const char* reason = nullptr;
                const auto result = register_numbered_addon(
                    entry.file_type_id, static_cast<uint32_t>(entry.raw_entry_idx), number,
                    new_str_index, reason,
                    [&](uint32_t type, bool& wide) {
                        return seh_module_uses_hash64(g_stream_hook.fn_get_module, type, &wide);
                    },
                    [&](uint32_t raw, uint64_t key) { return set_raw_key(game_base, raw, key); },
                    [&](uint32_t raw, uint32_t& out) { return seh_register_addon(original, raw, &out); },
                    [&](uint32_t type, uint64_t key, uint32_t& local, uint32_t& found) {
                        return seh_find_existing_slot(g_stream_hook.fn_get_module, g_stream_hook.fn_make_str_index,
                                                      type, 0u, key, &local, &found);
                    });
                if (result == NumberedAddonResult::NotReady) {
                    ++summary.not_ready;
                    return true;
                }
                char detail[200];
                if (result == NumberedAddonResult::Failed) {
                    index->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                    ++summary.failures;
                    std::snprintf(detail, sizeof(detail), "%s (number 0x%016llx, typeId=%u, strIdx=%u)",
                                  reason != nullptr ? reason : "registration by number failed",
                                  static_cast<unsigned long long>(number),
                                  static_cast<unsigned>(entry.file_type_id),
                                  static_cast<unsigned>(new_str_index));
                    emit_stream_log(active_log_fn, active_log_user, StreamEventKind::SyncError,
                                    entry.local_utf8_path.c_str(), detail);
                    return false;
                }
                index->mark_entry_state_if_generation(gen, i, StreamEntryState::RegisteredAddon, new_str_index);
                index->record_addon_registered();
                ++summary.addons_registered;
                std::snprintf(detail, sizeof(detail),
                              "registered add-on under its number: 0x%016llx rawIdx=%u typeId=%u strIdx=%u rsc=%u",
                              static_cast<unsigned long long>(number),
                              static_cast<unsigned>(entry.raw_entry_idx),
                              static_cast<unsigned>(entry.file_type_id),
                              static_cast<unsigned>(new_str_index),
                              entry.is_resource ? 1u : 0u);
                emit_stream_log(active_log_fn, active_log_user, StreamEventKind::RegisteredAddon,
                                entry.local_utf8_path.c_str(), detail);
                return false;
            }

            if (plan.action == StreamSyncAction::RegisterAddon) {
                uint32_t new_str_index = kInvalidStrIndex;
                if (seh_register_addon(original,
                                       static_cast<uint32_t>(entry.raw_entry_idx),
                                       &new_str_index) && valid_stream_index(new_str_index)) {
                    index->mark_entry_state_if_generation(
                        gen, i, StreamEntryState::RegisteredAddon, new_str_index);
                    index->record_addon_registered();
                    ++summary.addons_registered;

                    char detail[160];
                    std::snprintf(detail, sizeof(detail),
                                  "registered add-on: rawIdx=%u typeId=%u strIdx=%u rsc=%u",
                                  static_cast<unsigned>(entry.raw_entry_idx),
                                  static_cast<unsigned>(entry.file_type_id),
                                  static_cast<unsigned>(new_str_index),
                                  entry.is_resource ? 1u : 0u);
                    emit_stream_log(active_log_fn, active_log_user,
                                    StreamEventKind::RegisteredAddon,
                                    entry.local_utf8_path.c_str(), detail);
                } else {
                    index->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                    ++summary.failures;
                    emit_stream_log(active_log_fn, active_log_user,
                                    StreamEventKind::SyncError,
                                    entry.local_utf8_path.c_str(),
                                    "RegisterStreamingFile failed or returned an invalid streaming index");
                }
            } else if (plan.action == StreamSyncAction::ReplaceLate && !entry.is_resource &&
                       slot_is_resource(g_stream_hook.game_base, plan.str_index)) {
                index->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                index->record_bind_failure();
                ++summary.failures;
                emit_stream_log(active_log_fn, active_log_user, StreamEventKind::BindFailed,
                                entry.local_utf8_path.c_str(), unreadable_resource_error(entry.local_utf8_path));
            } else if (plan.action == StreamSyncAction::ReplaceLate) {
                void* stock_collection = nullptr;
                uint32_t stock_handle = 0u;
                if (has_stock_texture_list(entry.file_type_id) &&
                    entry.raw_entry_idx < g_stock_handles.size() &&
                    seh_read_object_handle(plan.str_index, &stock_handle)) {
                    StreamAssetMeta unused{};
                    (void)seh_query_collection_asset(g_stream_hook.fn_get_collection, g_stream_hook.game_base,
                                                     stock_handle, &unused, false, &stock_collection);
                }
                if (seh_replace_object_handle(g_stream_hook.fn_set_object_handle,
                                              g_stream_hook.fn_set_resource_flag,
                                              plan.str_index,
                                              static_cast<uint32_t>(entry.raw_entry_idx),
                                              entry.is_resource ? 1u : 0u)) {
                    if (stock_collection != nullptr && entry.raw_entry_idx < g_stock_handles.size()) {
                        const uint64_t saved = (uint64_t{plan.str_index} << 32u) | uint64_t{stock_handle};
                        g_stock_handles[entry.raw_entry_idx].store(saved, std::memory_order_release);
                        seh_register_stock_dependencies(g_stream_hook.game_base, plan.str_index, stock_handle,
                                                        stock_collection);
                    }
                    index->mark_entry_state_if_generation(
                        gen, i, StreamEntryState::ReplacedLate, plan.str_index);
                    index->record_late_replacement();
                    ++summary.late_replacements;

                    char detail[160];
                    std::snprintf(detail, sizeof(detail),
                                  "late replacement: strIdx=%u -> rawIdx=%u (typeId=%u rsc=%u)",
                                  static_cast<unsigned>(plan.str_index),
                                  static_cast<unsigned>(entry.raw_entry_idx),
                                  static_cast<unsigned>(entry.file_type_id),
                                  entry.is_resource ? 1u : 0u);
                    emit_stream_log(active_log_fn, active_log_user,
                                    StreamEventKind::ReplacedLate,
                                    entry.local_utf8_path.c_str(), detail);
                } else {
                    index->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                    ++summary.failures;
                    emit_stream_log(active_log_fn, active_log_user,
                                    StreamEventKind::SyncError,
                                    entry.local_utf8_path.c_str(),
                                    "exception during SetObjectHandle/SetResourceFlag");
                }
            } else if (plan.action == StreamSyncAction::SkipLoaded) {
                index->mark_entry_state_if_generation(
                    gen, i, StreamEntryState::SkippedLoaded, plan.str_index);
                index->record_skipped_loaded();
                ++summary.skipped_loaded;

                char detail[160];
                std::snprintf(detail, sizeof(detail),
                              "already loaded in memory (strIdx=%u typeId=%u); skipped safely",
                              static_cast<unsigned>(plan.str_index),
                              static_cast<unsigned>(entry.file_type_id));
                emit_stream_log(active_log_fn, active_log_user,
                                StreamEventKind::SkippedLoaded,
                                entry.local_utf8_path.c_str(), detail);
            }
            return false;
        };
        if (early_addons_only) {
            early_retry->reconcile(*index, reconcile);
        } else {
            uint64_t gen = 0u;
            const auto snapshot = index->snapshot_entries(&gen);
            for (std::size_t i = 0u; i < snapshot.size(); ++i) {
                reconcile(gen, i, snapshot[i]);
            }
            request_registered_map_types(*index, summary,
                [&](uint32_t str_index) {
                    return seh_request_map_types(g_stream_hook.game_base, g_stream_hook.fn_get_module, str_index);
                },
                [&](StreamEventKind kind, const char* path, const char* detail) {
                    emit_stream_log(active_log_fn, active_log_user, kind, path, detail);
                });
        }
    } catch (...) {
    }

    return summary;
}

} // namespace
#endif

StreamSyncSummary StreamHook::sync_pending_on_main_thread() noexcept {
#if VISE_VFS_STREAM_WIN64
    const StreamCall call(this);
    if (call && g_stream_hook.index != nullptr && g_stream_hook.index->enabled()) {
        const auto sync = g_stream_hook.index->try_sync();
        if (sync) {
            const auto original = addr_to_fn<RegisterStreamingFileFn>(reinterpret_cast<uintptr_t>(
                call.original()));
            return sync_stream_entries(*g_stream_hook.index, original, nullptr);
        }
        StreamSyncSummary busy{};
        busy.contended = true;
        return busy;
    }
#endif
    return {};
}

bool StreamHook::uninstall() noexcept {
#if VISE_VFS_STREAM_WIN64
    AcquireSRWLockExclusive(&g_stream_hook.admission);
    if (g_stream_hook.owner != this) {
        ReleaseSRWLockExclusive(&g_stream_hook.admission);
        return true;
    }
    g_stream_hook.installed.store(false, std::memory_order_release);
    if (g_dependency_hook.installed()) {
        (void)g_dependency_hook.uninstall();
    }
    for (auto& slot : g_stock_handles) {
        slot.store(0u, std::memory_order_release);
    }
    const bool raw_restored = restore_raw_hash64_slot();
    if (g_stream_hook.patch_addr != nullptr) {
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
        // PengVIn: unlinking never fails for a live link, and the original stays callable.
        if (platform::remove_detour(g_stream_hook.detour_handle)) {
            g_stream_hook.patch_addr = nullptr;
        }
#else
        const auto result = hook_memory::patch_code(
            g_stream_hook.patch_addr, g_stream_hook.jump, 0u,
            std::span(kExpectedRegisterPrologue).first<kStreamJumpSize>());
        if (result.committed) {
            g_stream_hook.patch_addr = nullptr;
        }
#endif
    }
    const bool restored = g_stream_hook.patch_addr == nullptr;
    if (restored) {
        g_stream_hook.owner = nullptr;
    }
    ReleaseSRWLockExclusive(&g_stream_hook.admission);

    for (int i = 0; i < 200 && g_stream_hook.in_flight.load(std::memory_order_acquire) != 0u; ++i) {
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
    return restored && raw_restored && g_stream_hook.in_flight.load(std::memory_order_acquire) == 0u;
#else
    return true;
#endif
}

#if VISE_VFS_STREAM_WIN64
namespace {

// The texture-set calls of vise-textures (residency.hpp), bound once with the same
// checks: the find entry's bytes and the first eight bytes of the three others.
struct NeededTextureCalls {
    vise_textures::TextureSetApi api{};
    bool bound = false;
    bool faulted = false;  // a call faulted or the entry points differ: never call again
    bool fault_reported = false;
};
NeededTextureCalls g_needed_textures{};

uint64_t needs_word(uintptr_t address) noexcept {
    uint64_t value = 0u;
    return safe_read_bytes(address, &value, sizeof(value)) ? value : 0u;
}

bool bind_needed_texture_calls(uintptr_t game_base) noexcept {
    namespace ts = vise_textures::texture_sets_1021;
    if (g_needed_textures.bound || g_needed_textures.faulted) {
        return g_needed_textures.bound;
    }
    std::array<uint8_t, vise_textures::kFindEntryBytes> find_bytes{};
    const uintptr_t find = game_base + ts::kFind;
    const auto entry = [&](uintptr_t rva, uint64_t first) {
        return vise::scarlett::executable_code_at(game_base + rva) && needs_word(game_base + rva) == first;
    };
    if (!vise::scarlett::executable_code_at(find) ||
        !safe_read_bytes(find, find_bytes.data(), find_bytes.size()) ||
        !vise_textures::is_find_entry(find_bytes.data()) ||
        !entry(ts::kRequest, ts::kRequestFirst) || !entry(ts::kLoaded, ts::kLoadedFirst) ||
        !entry(ts::kRelease, ts::kReleaseFirst)) {
        g_needed_textures.faulted = true;
        return false;
    }
    auto& api = g_needed_textures.api;
    api.find = addr_to_fn<decltype(api.find)>(find);
    api.request = addr_to_fn<decltype(api.request)>(game_base + ts::kRequest);
    api.loaded = addr_to_fn<decltype(api.loaded)>(game_base + ts::kLoaded);
    api.release = addr_to_fn<decltype(api.release)>(game_base + ts::kRelease);
    g_needed_textures.bound = true;
    return true;
}

bool seh_texture_known(const vise_textures::TextureSetApi& api, uint64_t key, bool* out_known) noexcept {
    *out_known = false;
#if defined(VISE_OS_WINDOWS)
    __try {
#else // PengVIn: its own guard, as in seh_check_is_loaded
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        *out_known = api.find(key) != nullptr;
        return true;
#if defined(VISE_OS_WINDOWS)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#else
    }, [&]() noexcept { return false; });
#endif
}

bool seh_texture_request(const vise_textures::TextureSetApi& api, const uint64_t* keys, uint32_t count,
                         uint32_t* out_handle) noexcept {
    *out_handle = kNeedsNoHandle;
#if defined(VISE_OS_WINDOWS)
    __try {
#else // PengVIn: its own guard, as in seh_check_is_loaded
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        // Tier zero, as vise-textures requests added textures: the base mip group.
        const vise_textures::TextureKeys range{keys, count};
        uint32_t handle = kNeedsNoHandle;
        api.request(&handle, &range, 0u, 0u, 0u);
        *out_handle = (handle & 0x1FFFFFFFu) != 0u ? handle : kNeedsNoHandle;
        return true;
#if defined(VISE_OS_WINDOWS)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#else
    }, [&]() noexcept { return false; });
#endif
}

bool seh_texture_release(const vise_textures::TextureSetApi& api, uint32_t handle) noexcept {
#if defined(VISE_OS_WINDOWS)
    __try {
#else // PengVIn: its own guard, as in seh_check_is_loaded
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        uint32_t copy = handle;
        api.release(&copy);
        return true;
#if defined(VISE_OS_WINDOWS)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#else
    }, [&]() noexcept { return false; });
#endif
}

struct LiveNeedsOps {
    uintptr_t game_base = 0u;
    IsLoadedFn fn_is_loaded = nullptr;

    [[nodiscard]] bool faulted() const noexcept { return g_needed_textures.faulted; }

    uint64_t owner() const noexcept {
        return needs_word(game_base + vise_textures::texture_sets_1021::kSetPool);
    }

    // False when the query faulted: the caller keeps what it holds and asks again.
    bool is_loaded(uint32_t str_index, bool& loaded) noexcept {
        return seh_check_is_loaded(fn_is_loaded, str_index, &loaded);
    }

    bool known(uint64_t key) noexcept {
        bool found = false;
        if (!bind_needed_texture_calls(game_base) ||
            !seh_texture_known(g_needed_textures.api, key, &found)) {
            g_needed_textures.faulted = true;
            return false;
        }
        return found;
    }

    bool has_room(std::size_t count) noexcept {
        return vise_textures::texture_sets_1021::has_room(game_base, count, needs_word);
    }

    uint32_t request(std::span<const uint64_t> keys) noexcept {
        uint32_t handle = kNeedsNoHandle;
        if (!bind_needed_texture_calls(game_base) ||
            !seh_texture_request(g_needed_textures.api, keys.data(), static_cast<uint32_t>(keys.size()), &handle)) {
            g_needed_textures.faulted = true;
            return kNeedsNoHandle;
        }
        return handle;
    }

    void release(uint32_t handle) noexcept {
        if (!bind_needed_texture_calls(game_base) || !seh_texture_release(g_needed_textures.api, handle)) {
            g_needed_textures.faulted = true;
        }
    }
};

// The fault, once, wherever it first happened (a lookup, request or release), and the
// sets granted before it that are now forgotten without being let go.
void report_needs_fault(NeedsResidency& needs, std::vector<std::string>& log) noexcept {
    try {
        if (g_needed_textures.faulted && !g_needed_textures.fault_reported) {
            g_needed_textures.fault_reported = true;
            log.push_back("texture-set entry points differ or a call faulted; .needs lists are not held");
        }
        if (const std::size_t abandoned = needs.take_abandoned(); abandoned != 0u) {
            log.push_back(std::to_string(abandoned) +
                          " texture set(s) granted before the fault may not have been let go; the title "
                          "keeps those until it rebuilds its texture-set manager or exits");
        }
    } catch (...) {
    }
}

} // namespace
#endif

void StreamHook::update_needed_textures(NeedsResidency& needs, std::vector<std::string>& log) noexcept {
#if VISE_VFS_STREAM_WIN64
    const StreamCall call(this);
    if (!call || g_stream_hook.index == nullptr || needs.lists() == 0u) {
        return;
    }
    try {
        LiveNeedsOps ops{g_stream_hook.game_base, g_stream_hook.fn_is_loaded};
        needs.update(*g_stream_hook.index, ops, log);
    } catch (...) {
    }
    report_needs_fault(needs, log);
#else
    (void)needs;
    (void)log;
#endif
}

void StreamHook::replace_needed_textures(NeedsResidency& needs, std::vector<NeedsList> lists,
                                         std::vector<std::string>& log) noexcept {
#if VISE_VFS_STREAM_WIN64
    try {
        LiveNeedsOps ops{g_stream_hook.game_base, g_stream_hook.fn_is_loaded};
        needs.replace(std::move(lists), ops);
    } catch (...) {
    }
    report_needs_fault(needs, log);
#else
    try {
        needs.reset(std::move(lists));
    } catch (...) {
    }
    (void)log;
#endif
}

void StreamHook::release_needed_textures(NeedsResidency& needs, std::vector<std::string>& log) noexcept {
#if VISE_VFS_STREAM_WIN64
    try {
        LiveNeedsOps ops{g_stream_hook.game_base, g_stream_hook.fn_is_loaded};
        needs.release_all(ops);
    } catch (...) {
    }
    report_needs_fault(needs, log);
#else
    (void)needs;
    (void)log;
#endif
}

bool StreamHook::installed() const noexcept {
#if VISE_VFS_STREAM_WIN64
    return g_stream_hook.installed.load(std::memory_order_acquire);
#else
    return false;
#endif
}

std::vector<StreamingPoolEntry> snapshot_streaming_pools_1021(uintptr_t base) noexcept {
#if !VISE_VFS_STREAM_WIN64
    (void)base;
    return {};
#else
    try {
        constexpr uintptr_t kTableBytes = kStreamingModuleTableCount * sizeof(uintptr_t);
        if (base == 0u ||
            base > std::numeric_limits<uintptr_t>::max() - kRvaStreamingModuleTable1021 ||
            base + kRvaStreamingModuleTable1021 >
                std::numeric_limits<uintptr_t>::max() - (kTableBytes - 1u)) {
            return {};
        }
        const uintptr_t table = base + kRvaStreamingModuleTable1021;
        std::vector<StreamingPoolEntry> pools;
        pools.reserve(48u);
        for (std::size_t index = 0u; index < kStreamingModuleTableCount; ++index) {
            const uintptr_t slot = table + index * sizeof(uintptr_t);
            uintptr_t mod = 0u;
            if (!safe_read_ptr(slot, mod) || mod == 0u ||
                mod > std::numeric_limits<uintptr_t>::max() - (kStreamingModuleHeaderSize - 1u)) {
                continue;
            }
            std::array<uint8_t, kStreamingModuleHeaderSize> raw{};
            if (!safe_read_bytes(mod, raw.data(), raw.size())) {
                continue;
            }
            std::optional<StreamingPoolEntry> parsed = parse_streaming_module_header(
                raw.data(), raw.size(), static_cast<uint32_t>(index));
            if (parsed.has_value()) {
                pools.push_back(std::move(*parsed));
            }
        }
        return pools;
    } catch (...) {
        return {};
    }
#endif
}

} // namespace vise_vfs
