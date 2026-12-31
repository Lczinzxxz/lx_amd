#include "native_probe_1021.hpp"
#include "../../scarlett_image.hpp"
#include <windows.h>
#include <algorithm>
#include <cstring>
#include <limits>

namespace vise_vfs {
namespace {
#if defined(_MSC_VER)
__declspec(noinline) bool seh_copy_bytes(void* dst, const void* src, std::size_t count) noexcept {
    __try {
        std::memcpy(dst, src, count);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}
#else
bool seh_copy_bytes(void* dst, const void* src, std::size_t count) noexcept {
    std::memcpy(dst, src, count);
    return true;
}
#endif

// Guarded in-process read using VirtualQuery + SEH instead of ReadProcessMemory
// so vise-vfs.asi avoids cross-process memory API imports (#480).
bool read_process_local(std::uintptr_t address, void* dst, std::size_t size) noexcept {
    constexpr std::uintptr_t kMinUserAddr = 0x10000u;
    constexpr std::uintptr_t kMaxUserAddr = 0x00007FFFFFFEFFFFull;
    constexpr DWORD kReadable = PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY |
                                PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE |
                                PAGE_EXECUTE_WRITECOPY;
    if (!dst || size == 0u || address < kMinUserAddr ||
        address > std::numeric_limits<std::uintptr_t>::max() - size ||
        (address + size) > (kMaxUserAddr + 1u)) {
        return false;
    }
    std::uintptr_t cursor = address;
    auto* out = static_cast<unsigned char*>(dst);
    std::size_t remaining = size;
    while (remaining > 0u) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (VirtualQuery(reinterpret_cast<const void*>(cursor), &mbi, sizeof(mbi)) == 0u)
            return false;
        if (mbi.State != MEM_COMMIT || (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u ||
            (mbi.Protect & kReadable) == 0u) {
            return false;
        }
        const std::uintptr_t region_end =
            reinterpret_cast<std::uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
        if (region_end <= cursor)
            return false;
        const std::size_t chunk =
            std::min(remaining, static_cast<std::size_t>(region_end - cursor));
        if (chunk == 0u || !seh_copy_bytes(out, reinterpret_cast<const void*>(cursor), chunk))
            return false;
        cursor += chunk;
        out += chunk;
        remaining -= chunk;
    }
    return true;
}

std::uintptr_t word(const void* ptr, size_t offset = 0) noexcept {
    std::uintptr_t value = 0;
    std::memcpy(&value, static_cast<const char*>(ptr) + offset, sizeof value);
    return value;
}
bool matches(void* device, std::uintptr_t table, std::uintptr_t image,
             std::array<unsigned,4> functions) noexcept {
    if (!device || word(device) != table) return false;
    constexpr unsigned offsets[] = {0x20,0x50,0x88,0x168};
    for (unsigned i = 0; i < 4; ++i)
        if (word(reinterpret_cast<void*>(table), offsets[i]) != image + functions[i])
            return false;
    return true;
}
}
void* NativeProbe1021::select(const char* path) const noexcept {
    if (!device_ || !image_ || !path ||
        (std::strcmp(path, Phase2Probe<NativeProbe1021>::xml_path) &&
         std::strcmp(path, Phase2Probe<NativeProbe1021>::path) &&
         std::strcmp(path, Phase2Probe<NativeProbe1021>::control_path))) return nullptr;
    // The title can be a separate loaded module. Its owner retains it for
    // this session. Never substitute the host executable for the title.
    HMODULE title = nullptr;
    if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                            GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                            reinterpret_cast<LPCWSTR>(image_), &title) ||
        reinterpret_cast<std::uintptr_t>(title) != image_) return nullptr;
    IMAGE_DOS_HEADER dos{};
    IMAGE_NT_HEADERS64 nt{};
    if (!read_process_local(reinterpret_cast<std::uintptr_t>(title), &dos, sizeof dos) ||
        dos.e_magic != IMAGE_DOS_SIGNATURE || dos.e_lfanew < 0 ||
        dos.e_lfanew > 0x4000 ||
        !read_process_local(image_ + static_cast<std::uintptr_t>(dos.e_lfanew), &nt, sizeof nt) ||
        nt.Signature != IMAGE_NT_SIGNATURE || nt.FileHeader.Machine != IMAGE_FILE_MACHINE_AMD64 ||
        nt.OptionalHeader.Magic != IMAGE_NT_OPTIONAL_HDR64_MAGIC ||
        !vise::scarlett::checked_image(image_, nt.OptionalHeader.SizeOfImage, nt.FileHeader.TimeDateStamp).base)
        return nullptr;
    if (!std::strcmp(path, Phase2Probe<NativeProbe1021>::control_path) &&
        (reinterpret_cast<std::uintptr_t>(device_) != image_ + 0x74533e0 ||
         word(device_,8) != image_ + 0x78f5eb0 ||
         std::memcmp(static_cast<char*>(device_) + 16, "Z:/settings", 12))) return nullptr;
    if (!matches(device_, image_ + 0x62fc810, image_, {0x175b840,0x313ef0,0x48c30,0x56f0e0}) ||
        !matches(reinterpret_cast<void*>(word(device_,8)), image_ + 0x62fdae0, image_,
                 {0x588c430,0x3142e0,0x28c8400,0x573d7f0})) return nullptr;
    using Resolve = void* (*)(const char*, std::uint8_t);
    return reinterpret_cast<Resolve>(image_ + 0x968480)(path, 1);
}
// Private, opt-in, one-title-per-process control. Call from a live title
// script tick, never from DllMain, the clock service or a plugin worker.
const char* NativeProbe1021::publish_control(bool shared) noexcept {
    if (device_ || !image_) return "invalid context";
    auto* base = reinterpret_cast<void*>(image_ + 0x78f5eb0);
    if (!matches(base,image_ + 0x62fdae0,image_,
                 {0x588c430,0x3142e0,0x28c8400,0x573d7f0})) return "base mismatch";
    auto code = [&](unsigned rva, const char* bytes) {
        return !std::memcmp(reinterpret_cast<void*>(image_ + rva),bytes,8);
    };
    if (!code(0x165fa50,"\x56\x48\x83\xec\x20\x48\x89\xce") ||
        !code(0x28cb210,"\x41\x56\x56\x57\x53\x48\x81\xec") ||
        !code(0x1fb2210,"\x56\x57\x53\x48\x83\xec\x20\x44") ||
        !code(0x12c5670,"\x41\x57\x41\x56\x41\x55\x41\x54") ||
        !code(0x4b40,"\x41\x57\x41\x56\x56\x57\x55\x53") ||
        !code(0x4d9dab0,"\x48\x8b\x01\xff\x49\x10\x75\x2a") ||
        !code(0x57f6c30,"\x48\x8d\x05\xd9\x5b\xb0\x00\x48")) return "profile mismatch";

    // Match the static relative devices, using zeroed process heap storage
    // independent of plugin unloading. No VISE callbacks in the object.
    HANDLE heap = GetProcessHeap();
    auto* storage = heap ? static_cast<char*>(HeapAlloc(heap, HEAP_ZERO_MEMORY, 0x118)) : nullptr;
    if (!storage) return "allocation failed";
    using DeviceOp = void (*)(void*);
    using Configure = void (*)(void*,const char*,bool,void*);
    using Mount = bool (*)(void*,const char*);
    reinterpret_cast<DeviceOp>(image_ + 0x165fa50)(storage);
    auto discard = [&] {
        reinterpret_cast<DeviceOp>(image_ + 0x57f6c30)(storage);
        HeapFree(heap, 0, storage);
    };
    const bool packages = GetEnvironmentVariableW(L"VISE_STARTUP_RESOURCES",nullptr,0)!=0;
    const char* root = shared ? (packages ? "Z:/settings/vise_addons" : "Z:/settings/vise_example") : "Z:/settings/visetest";
    const char* prefix = shared ? "common:/" : "visetest:/";
    const auto skip_expected = std::strlen(prefix)-1;
    using Resolve = void* (*)(const char*,std::uint8_t);
    auto resolve = reinterpret_cast<Resolve>(image_ + 0x968480);
    constexpr char fallback[] = "common:/changesets/ccs_core_vehicle.meta";
    void* original = shared ? resolve(fallback,1) : nullptr;
    if (shared && !original) { discard(); return "no fallback"; }
    reinterpret_cast<Configure>(image_ + 0x28cb210)(storage,root,true,nullptr);
    if (word(storage) != image_ + 0x62fc810 || word(storage,8) != image_ + 0x78f5eb0 ||
        std::memcmp(storage+16,root,std::strlen(root)+1) || storage[0x114]!=1) {
        discard();
        return "configuration mismatch";
    }
    auto* lock = reinterpret_cast<void*>(image_ + 0x78f5ed0);
    // Construct and configure outside the lock. The inner mount already
    // holds this same lock for allocation. The suffix after inner release
    // is strlen(literal) and a store at +110, with no second lock.
    reinterpret_cast<DeviceOp>(image_ + 0x4b40)(lock);
    const bool slot = slot_available_locked(shared);
    const bool mounted = slot && reinterpret_cast<Mount>(image_ + 0x1fb2210)(storage,prefix);
    std::uint32_t skip{};
    std::memcpy(&skip,storage+0x110,sizeof skip);
    reinterpret_cast<DeviceOp>(image_ + 0x4d9dab0)(lock);
    if (!mounted) {
        discard();
        return slot ? "mount rejected" : "slot unavailable";
    }
    // Never reclaim a published device on probe failure or adapter drain.
    // 028C33E0 releases the table, not individual device storage. Native
    // static teardown 057F6C30 only resets a vptr, it does not drain users.
    // Keep this one page until OS process teardown, including on timeout.
    if (shared && resolve(fallback,1) != original) return "fallback changed";
    if (skip != skip_expected) return "prefix mismatch";
    device_ = storage;
    return nullptr;
}
bool NativeProbe1021::slot_available_locked(bool shared) const noexcept {
    // 004B40 compares the high word with the title TLS thread ID, seeded
    // by GetCurrentThreadId. Decline hosts with a different owner identity.
    if (!image_) return false;
    auto read = [](std::uintptr_t address, void* dst, size_t size) noexcept {
        return read_process_local(address, dst, size);
    };
    const auto lock = image_ + 0x78f5ed0;
    std::uint64_t state{};
    std::uint32_t depth{};
    if (!read(lock, &state, sizeof state) || (state >> 32) != GetCurrentThreadId() ||
        !read(lock + 0x10, &depth, sizeof depth) || depth != 1) return false;

    // 012C577A traps at capacity. The initialized table is required even
    // though native startup also has a separate lazy allocation path.
    std::uint32_t capacity{}, count{};
    std::uintptr_t entries{};
    if (!read(lock - 16, &capacity, 4) || !read(lock - 12, &count, 4) ||
        !read(lock - 8, &entries, sizeof entries) || !entries ||
        capacity != 256 || !count || count >= capacity) return false;

    // 012C574B compares the shorter length. 055B2370 folds ASCII case
    // and treats both directory separators alike. Only common may share.
    std::string_view prefix = shared ? "common:/" : "visetest:/";
    bool found = false;
    for (unsigned i = 0; i < count; ++i) {
        const auto entry = entries + 0x20ull * i;
        std::uintptr_t name{};
        std::uint16_t length{};
        if (!read(entry, &name, sizeof name) || !name ||
            !read(entry + 10, &length, 2) || !length) return false;
        char value[10]{};
        const auto n = length < prefix.size() ? length : prefix.size();
        if (!read(name, value, n)) return false;
        for (size_t j = 0; j < n; ++j) {
            if (!value[j]) return false;
            if (value[j] >= 'A' && value[j] <= 'Z') value[j] += 'a' - 'A';
            if (value[j] == '\\') value[j] = '/';
        }
        if (std::memcmp(value, prefix.data(), n)) continue;
        if (!shared || found || length != prefix.size()) return false;
        // Only append to the two verified read-only common providers.
        std::uint16_t mode{};
        std::uint32_t slots{}, used{};
        std::uintptr_t list{};
        if (!read(entry+8,&mode,2) || mode != 1 ||
            !read(entry+16,&slots,4) || slots != 2 ||
            !read(entry+20,&used,4) || used != 2 ||
            !read(entry+24,&list,8) || !list) return false;
        found = true;
    }
    return shared == found;
}
bool NativeProbe1021::settings_resource(const char* header, std::uint64_t size) const noexcept {
    return device_ && select(Phase2Probe<NativeProbe1021>::control_path) == device_ &&
        resource_matches("settings:/visetest/forge_kestrel.zft",header,size);
}
bool NativeProbe1021::resource_matches(const char* path, const char* header, std::uint64_t size) const noexcept {
    if (!header || size < 16 || std::memcmp(header,"RSC8",4) ||
        !path || !device_ || !image_ ||
        word(reinterpret_cast<void*>(image_ + 0x62fc810),0x1a8) != image_ + 0x28c8040 ||
        word(reinterpret_cast<void*>(image_ + 0x62fdae0),0x1a8) != image_ + 0x28c6a60)
        return false;
    using Resolve = void* (*)(const char*, std::uint8_t);
    if (reinterpret_cast<Resolve>(image_ + 0x968480)(path, 1) != device_) return false;
    // Relative +1A8 forwards to the base, which writes the RSC8 header,
    // a 64-bit length and a 64-bit file attribute at +0x18.
    alignas(16) std::array<unsigned char,32> info{};
    using Info = unsigned (*)(void*,const char*,void*);
    auto version = reinterpret_cast<Info>(image_ + 0x28c8040)(device_,path,info.data());
    return version == 0x62u && !std::memcmp(info.data(), header, 16) && word(info.data(), 16) == size;
}
bool NativeProbe1021::regular(void* d, const char* path) const noexcept {
    using Attributes = DWORD (*)(void*, const char*);
    auto a = reinterpret_cast<Attributes>(image_ + 0x56f0e0)(d,path);
    return a != INVALID_FILE_ATTRIBUTES && !(a & FILE_ATTRIBUTE_DIRECTORY);
}
std::optional<NativeProbe1021::Handle> NativeProbe1021::open(void* d, const char* path) const noexcept {
    using Open = Handle (*)(void*, const char*, unsigned);
    auto h = reinterpret_cast<Open>(image_ + 0x175b840)(d,path,1);
    if (h == UINT64_MAX) return {};
    return h;
}
std::int64_t NativeProbe1021::read(void* d, Handle h, char* dst, std::size_t size) const noexcept {
    // 028C64B3 uses sequential +50. Offset-based +60 has a fifth argument.
    if (size > UINT32_MAX) return -1;
    using Read = unsigned (*)(void*, Handle, char*, unsigned);
    auto n = reinterpret_cast<Read>(image_ + 0x313ef0)(d,h,dst,static_cast<unsigned>(size));
    if (n == UINT32_MAX || n > size) return -1;
    return n;
}
bool NativeProbe1021::close(void* d, Handle h) const noexcept {
    using Close = int (*)(void*, Handle);
    return reinterpret_cast<Close>(image_ + 0x48c30)(d,h) == 0;
}
template struct Phase2Probe<NativeProbe1021>;
}
