#include <vise/inline_hook.hpp>

#include <vise/fault_guard.hpp>

#include "hook_memory.hpp"

#include <algorithm>
#include <cstring>
#include <limits>
#include <mutex>
#include <string_view>
#include <utility>

namespace vise::core {
namespace {

constexpr std::array<uint8_t, 6> abs_jump = {0xFFu, 0x25u, 0u, 0u, 0u, 0u};

void set_error(std::string* out_error, std::string_view message)
{
    if (out_error != nullptr)
        out_error->assign(message);
}

void write_abs_jmp64(uint8_t* dst, std::uintptr_t address) noexcept
{
    std::copy(abs_jump.begin(), abs_jump.end(), dst);
    const uint64_t addr64 = static_cast<uint64_t>(address);
    std::memcpy(dst + 6u, &addr64, sizeof(addr64));
}

bool code_range(std::uintptr_t address, std::size_t length) noexcept
{
    // x64 user code must be in the lower canonical half of the address space.
    constexpr uint64_t user_max = 0x00007FFFFFFFFFFFull;
    return address != 0u && address <= user_max && length != 0u &&
           length - 1u <= user_max - address;
}

struct CodeRead {
    std::uintptr_t address;
    std::span<uint8_t> bytes;
};

#if !VISE_NEAR_HOOK_WIN64
void read_thunk(void* user)
{
    const auto& request = *static_cast<CodeRead*>(user);
    std::memcpy(request.bytes.data(), reinterpret_cast<const void*>(request.address),
                request.bytes.size());
}
#endif

bool read_process_code(std::uintptr_t address, std::span<uint8_t> bytes, void*) noexcept
{
    if (!code_range(address, bytes.size()))
        return false;
#if VISE_NEAR_HOOK_WIN64
    const auto end = address + bytes.size();
    for (auto cursor = address; cursor < end;) {
        MEMORY_BASIC_INFORMATION info{};
        if (VirtualQuery(reinterpret_cast<const void*>(cursor), &info, sizeof(info)) == 0u ||
            info.State != MEM_COMMIT || (info.Protect & PAGE_GUARD) != 0u)
            return false;
        const DWORD protection = info.Protect & 0xFFu;
        if (protection != PAGE_EXECUTE && protection != PAGE_EXECUTE_READ &&
            protection != PAGE_EXECUTE_READWRITE && protection != PAGE_EXECUTE_WRITECOPY)
            return false;
        const auto base = reinterpret_cast<std::uintptr_t>(info.BaseAddress);
        if (info.RegionSize > std::numeric_limits<std::uintptr_t>::max() - base ||
            base + info.RegionSize <= cursor)
            return false;
        cursor = std::min(end, base + info.RegionSize);
    }
    SIZE_T copied = 0u;
    return ReadProcessMemory(GetCurrentProcess(), reinterpret_cast<const void*>(address),
                             bytes.data(), bytes.size(), &copied) != 0 && copied == bytes.size();
#else
    CodeRead request{address, bytes};
    return !invoke_guarded(read_thunk, &request).faulted;
#endif
}

bool read_process_data(std::uintptr_t address, std::span<uint8_t> bytes, void*) noexcept
{
    if (!code_range(address, bytes.size()))
        return false;
#if VISE_NEAR_HOOK_WIN64
    SIZE_T copied = 0u;
    return ReadProcessMemory(GetCurrentProcess(), reinterpret_cast<const void*>(address),
                             bytes.data(), bytes.size(), &copied) != 0 && copied == bytes.size();
#else
    CodeRead request{address, bytes};
    return !invoke_guarded(read_thunk, &request).faulted;
#endif
}

#if VISE_NEAR_HOOK_WIN64
class RelayBlock {
public:
    static constexpr std::size_t code_bytes = hook_memory::block_size;
    static constexpr std::size_t total_bytes = 2u * hook_memory::block_size;

    RelayBlock() noexcept
        : data_(VirtualAlloc(nullptr, total_bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE))
    {
    }
    ~RelayBlock() noexcept
    {
        if (data_ != nullptr)
            (void)VirtualFree(data_, 0u, MEM_RELEASE);
    }
    RelayBlock(const RelayBlock&) = delete;
    RelayBlock& operator=(const RelayBlock&) = delete;

    uint8_t* data() const noexcept { return static_cast<uint8_t*>(data_); }
    bool make_code_executable() const noexcept
    {
        DWORD old = 0u;
        return data_ != nullptr &&
               VirtualProtect(data_, code_bytes, PAGE_EXECUTE_READ, &old) != 0 &&
               FlushInstructionCache(GetCurrentProcess(), data_, code_bytes) != 0;
    }
    void retain() noexcept { data_ = nullptr; }

private:
    void* data_;
};

// Replaces an aligned pointer only while it still holds `from`.
bool swap_pointer(void** slot, void* from, void* to) noexcept
{
    MEMORY_BASIC_INFORMATION mbi{};
    if (slot == nullptr || VirtualQuery(slot, &mbi, sizeof(mbi)) == 0u ||
        mbi.State != MEM_COMMIT || (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u)
        return false;
    const DWORD protect = mbi.Protect & 0xFFu;
    const bool executable = protect >= PAGE_EXECUTE;
    const bool writable = protect == PAGE_READWRITE || protect == PAGE_WRITECOPY ||
                          protect == PAGE_EXECUTE_READWRITE || protect == PAGE_EXECUTE_WRITECOPY;
    DWORD old = 0u;
    if (!writable && !VirtualProtect(slot, sizeof(void*),
                                     executable ? PAGE_EXECUTE_READWRITE : PAGE_READWRITE, &old))
        return false;
    const bool swapped = InterlockedCompareExchangePointer(slot, to, from) == from;
    if (!writable) {
        DWORD ignored = 0u;
        (void)VirtualProtect(slot, sizeof(void*), old, &ignored);
    }
    return swapped;
}

struct WaitingRelay {
    void** slot = nullptr;
    void* from = nullptr;
    void* to = nullptr;
};

std::mutex g_relay_mutex;
std::array<WaitingRelay, 256> g_waiting_relays{};
std::size_t g_waiting_count = 0u;
std::atomic<bool> g_relays_armed{false};

// What `slot` will hold once every queued install on it has been applied. Lock held.
void* relay_after_waiting(void** slot, void* now) noexcept
{
    for (std::size_t i = 0u; i < g_waiting_count; ++i) {
        if (g_waiting_relays[i].slot == slot)
            now = g_waiting_relays[i].to;
    }
    return now;
}
#else
std::atomic<bool> g_relays_armed{false};
#endif

#if VISE_NEAR_HOOK_WIN64
class TrampolineBlock {
public:
    explicit TrampolineBlock(std::size_t size) noexcept : size_(size),
        data_(VirtualAlloc(nullptr, size, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE)) {}
    ~TrampolineBlock() noexcept
    {
        if (data_ != nullptr)
            (void)VirtualFree(data_, 0u, MEM_RELEASE);
    }
    TrampolineBlock(const TrampolineBlock&) = delete;
    TrampolineBlock& operator=(const TrampolineBlock&) = delete;
    uint8_t* data() const noexcept { return static_cast<uint8_t*>(data_); }
    bool make_executable() const noexcept
    {
        DWORD old = 0u;
        return VirtualProtect(data_, size_, PAGE_EXECUTE_READ, &old) != 0 &&
               FlushInstructionCache(GetCurrentProcess(), data_, size_) != 0;
    }
    void retain() noexcept { data_ = nullptr; }
private:
    std::size_t size_;
    void* data_;
};

// No allocation or C++ locks while other threads are suspended. The suspension
// helper holds the same process-wide mutex as the other code patchers.
hook_memory::PatchResult commit_patch(void* target, const InlineHookPatch& patch,
                                      bool restoring, const LmbRelay& relay,
                                      std::atomic<void*>* published = nullptr,
                                      void* trampoline = nullptr) noexcept
{
    const auto start = reinterpret_cast<std::uintptr_t>(target);
    hook_memory::OtherThreadsSuspended others;
    if (!others.suspend())
        return {"inline hook could not suspend process threads", false};
    // any_inside excludes its lower endpoint; include the entry instruction too.
    if (others.any_inside(start - 1u, start + patch.length) ||
        (relay.address != 0u &&
         others.any_inside(relay.address - 1u, relay.address + 28u + relay.patch_len)))
        return {"a thread is inside the inline hook window or LMB relay", false};

    std::array<uint8_t, InlineHookPatch::capacity> live{};
    const auto& expected = restoring ? patch.replacement : patch.original;
    if (!read_process_code(start, std::span(live).first(patch.length), nullptr) ||
        !std::equal(live.begin(), live.begin() + static_cast<std::ptrdiff_t>(patch.length),
                    expected.begin()))
        return {"inline hook target bytes changed before patching", false};
    if (relay.address != 0u) {
        std::array<uint8_t, 28u + LmbRelay::max_prologue> live_relay{};
        const auto length = 28u + relay.patch_len;
        if (!read_process_code(relay.address, std::span(live_relay).first(length), nullptr) ||
            !std::equal(live_relay.begin(),
                        live_relay.begin() + static_cast<std::ptrdiff_t>(length), relay.bytes.begin()))
            return {"LMB relay bytes changed before patching", false};
    }

    // At most two protection regions can intersect a <=64-byte patch. Preserve
    // each region separately, including a window straddling a page boundary.
    struct Protection {
        void* address = nullptr;
        std::size_t length = 0u;
        DWORD previous = 0u;
    };
    std::array<Protection, 2> protections{};
    std::size_t count = 0u;
    const auto restore_protection = [&]() noexcept {
        bool ok = true;
        while (count != 0u) {
            auto& item = protections[--count];
            DWORD ignored = 0u;
            if (!VirtualProtect(item.address, item.length, item.previous, &ignored))
                ok = false;
        }
        return ok;
    };
    for (auto cursor = start; cursor < start + patch.length;) {
        MEMORY_BASIC_INFORMATION info{};
        if (count == protections.size() ||
            VirtualQuery(reinterpret_cast<void*>(cursor), &info, sizeof(info)) == 0u) {
            (void)restore_protection();
            return {"inline hook target protection could not be queried", false};
        }
        const auto end = std::min(start + patch.length,
            reinterpret_cast<std::uintptr_t>(info.BaseAddress) + info.RegionSize);
        auto& item = protections[count];
        item.address = reinterpret_cast<void*>(cursor);
        item.length = end - cursor;
        if (!VirtualProtect(item.address, item.length, PAGE_EXECUTE_READWRITE, &item.previous) &&
            !VirtualProtect(item.address, item.length, PAGE_READWRITE, &item.previous)) {
            (void)restore_protection();
            return {"inline hook target could not be made writable", false};
        }
        ++count;
        cursor = end;
    }
    void* previous = nullptr;
    if (published != nullptr)
        previous = published->exchange(trampoline, std::memory_order_acq_rel);
    const auto code = std::span(static_cast<uint8_t*>(target), patch.length);
    const bool committed = restoring ? patch.restore(code) : patch.apply(code);
    if (!committed && published != nullptr)
        published->store(previous, std::memory_order_release);
    const bool protected_again = restore_protection();
    const bool flushed = FlushInstructionCache(GetCurrentProcess(), target, patch.length) != 0;
    if (!committed)
        return {"inline hook target bytes changed before patching", false};
    if (!protected_again)
        return {"inline hook committed, but page protection could not be restored", true};
    if (!flushed)
        return {"inline hook committed, but instruction cache flush failed", true};
    return {nullptr, true};
}
#endif

} // namespace

namespace {
#if VISE_NEAR_HOOK_WIN64
using UiCode = std::array<uint8_t, GameUiHook::signature_size>;
struct UiSite {
    uint32_t rva;
    std::size_t offset; // zero for an entry patch
    std::size_t resume; // whole instructions to replay, zero for verification only
    uint8_t frame;
    UiCode code;
};

// Pin the untouched body as well as the stock prefix. No scanning for a
// substitute target, and no relocation of instructions supplied by another mod.
constexpr UiSite ui_sites[] = {
    {0x037580D0u, 25u, 30u, 0x78u, { // text lookup
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53,
        0x48, 0x83, 0xEC, 0x78, 0xC5, 0xF9, 0x7F, 0x74, 0x24, 0x60, 0x4C, 0x89,
        0xCE, 0x44, 0x89, 0xC5, 0x89, 0xD3, 0x48, 0x89, 0xCF, 0x4D, 0x85, 0xC9,
        0x74, 0x08, 0x48, 0x89, 0xF1, 0xE8, 0xB2, 0xB0, 0x25, 0xFD}},
    {0x02358620u, 16u, 23u, 0x38u, { // alert button
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53,
        0x48, 0x83, 0xEC, 0x38, 0x48, 0x8D, 0x99, 0x08, 0x02, 0x00, 0x00, 0x48,
        0x89, 0xCE, 0x48, 0x89, 0xD7, 0x48, 0x89, 0xD9, 0xE8, 0xFB, 0xC4, 0xCA,
        0xFD, 0x8B, 0x46, 0x14, 0x48, 0x85, 0xC0, 0x74, 0x16, 0x48}},
    {0x00CAC2C0u, 0u, 17u, 0x00u, { // alert manager tick
        0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81,
        0xEC, 0xE0, 0x00, 0x00, 0x00, 0x80, 0xB9, 0x29, 0x02, 0x00, 0x00, 0x01,
        0x74, 0x12, 0x48, 0x81, 0xC4, 0xE0, 0x00, 0x00, 0x00, 0x5B, 0x5D, 0x5F,
        0x5E, 0x41, 0x5C, 0x41, 0x5E, 0x41, 0x5F, 0xC3, 0x48, 0x8D}},
    {0x04037A10u, 18u, 24u, 0x58u, { // picture asset
        0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x58, 0x48, 0x89, 0xCF,
        0x4C, 0x89, 0xC1, 0x4D, 0x89, 0xCE, 0x4C, 0x89, 0xC6, 0x48, 0x89, 0xD3,
        0xE8, 0x33, 0xEF, 0xF2, 0x00, 0x48, 0x85, 0xC0, 0x74, 0x60, 0x0F, 0xB7,
        0x40, 0x06, 0x48, 0x8B, 0x0D, 0xCB, 0x66, 0xC0, 0x05, 0xC1}},
    {0x013B8A20u, 25u, 38u, 0x30u, { // picture ready
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48,
        0x83, 0xEC, 0x30, 0x4C, 0x8B, 0x79, 0x08, 0x8B, 0x05, 0xAF, 0xC0, 0x51,
        0x08, 0x48, 0x89, 0xCE, 0x49, 0xBC, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF,
        0xFF, 0xFF, 0x49, 0xBD, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00}},
    {0x015BE960u, 17u, 23u, 0x20u, { // natural size
        0x56, 0x48, 0x83, 0xEC, 0x20, 0x48, 0xC7, 0x01, 0x00, 0x00, 0x00, 0x00,
        0x48, 0x85, 0xD2, 0x74, 0x55, 0x48, 0x89, 0xCE, 0x48, 0x89, 0xD1, 0xE8,
        0xE4, 0x7F, 0x9A, 0x03, 0x48, 0x85, 0xC0, 0x74, 0x45, 0x0F, 0xB7, 0x50,
        0x06, 0x48, 0x8B, 0x0D, 0x7C, 0xF7, 0x67, 0x08, 0xC1, 0xE2}},
    {0x01A2FED0u, 0u, 0u, 0x00u, { // store lookup
        0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x60, 0xC5, 0xF8,
        0x29, 0x74, 0x24, 0x50, 0x44, 0x8B, 0x1D, 0x39, 0x30, 0x11, 0x09, 0x89,
        0xD6, 0x4C, 0x89, 0xC0, 0x31, 0xD2, 0x4C, 0x8B, 0x15, 0x23, 0x30, 0x11,
        0x09, 0x49, 0xF7, 0xF3, 0x45, 0x8B, 0x14, 0x92, 0x31, 0xC0}},
    {0x04036F20u, 0u, 0u, 0x00u, { // picture wrap
        0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83,
        0xEC, 0x60, 0xC5, 0xF8, 0x29, 0x74, 0x24, 0x50, 0x48, 0x85, 0xC9, 0x0F,
        0x84, 0xA8, 0x01, 0x00, 0x00, 0x44, 0x89, 0xCE, 0x48, 0x89, 0xCB, 0x48,
        0xC7, 0x44, 0x24, 0x28, 0x00, 0x00, 0x00, 0x00, 0x81, 0xCE}},
    {0x023598B0u, 0u, 0u, 0x00u, { // page.push
        0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83,
        0xEC, 0x50, 0x40, 0x8A, 0xAC, 0x24, 0xB0, 0x00, 0x00, 0x00, 0x44, 0x8B,
        0xA4, 0x24, 0xB8, 0x00, 0x00, 0x00, 0x89, 0xD3, 0x49, 0x89, 0xCE, 0x31,
        0xC9, 0x4C, 0x89, 0xC2, 0x4C, 0x89, 0xCE, 0x4C, 0x89, 0xC7}},
    {0x02358900u, 0u, 0u, 0x00u, { // page.remove
        0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48,
        0x8D, 0xB1, 0x08, 0x02, 0x00, 0x00, 0x48, 0x89, 0xCF, 0x49, 0x89, 0xD6,
        0x48, 0x89, 0xF1, 0xE8, 0x20, 0xC2, 0xCA, 0xFD, 0x8B, 0x4F, 0x14, 0x48,
        0x85, 0xC9, 0x0F, 0x84, 0x12, 0x01, 0x00, 0x00, 0x48, 0x8B}},
    {0x02359A50u, 0u, 0u, 0x00u, { // page.update
        0x48, 0x83, 0xEC, 0x28, 0x4C, 0x89, 0x4C, 0x24, 0x20, 0x45, 0x31, 0xC9,
        0xE8, 0x5F, 0xFF, 0xFF, 0xFF, 0x90, 0x48, 0x83, 0xC4, 0x28, 0xC3, 0xCC,
        0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xE9, 0x8B, 0xEE, 0xFF,
        0xFF, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC}},
    {0x01CD5270u, 0u, 0u, 0x00u, { // text.exists
        0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x8D, 0x3D, 0x3A, 0xF2,
        0xE6, 0x08, 0x89, 0xCE, 0x48, 0x89, 0xF9, 0xE8, 0xB8, 0xF8, 0x32, 0xFE,
        0x48, 0xB8, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0x48, 0x8D,
        0x4C, 0x24, 0x28, 0x89, 0xF2, 0x41, 0xB0, 0x01, 0x48, 0x89}},
    {0x04062610u, 0u, 5u, 0x00u, { // pause.parse
        0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53,
        0x48, 0x81, 0xEC, 0xA8, 0x00, 0x00, 0x00, 0x48, 0x8D, 0xAC, 0x24, 0x80,
        0x00, 0x00, 0x00, 0x31, 0xC0, 0x48, 0x89, 0xCE, 0x48, 0x89, 0xD7, 0x48,
        0x89, 0x45, 0x08, 0x48, 0x89, 0x45, 0x20, 0x48, 0x8B, 0x41}},
    {0x057E5AB0u, 0u, 5u, 0x00u, { // pause.attach
        0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x50, 0x80,
        0xB9, 0x7E, 0x01, 0x00, 0x00, 0x00, 0x0F, 0x85, 0x98, 0x00, 0x00, 0x00,
        0x44, 0x89, 0xC3, 0x4C, 0x8B, 0x41, 0x10, 0x48, 0x89, 0xD7, 0x48, 0x89,
        0xCE, 0xE8, 0x16, 0x02, 0x00, 0x00, 0x48, 0x89, 0xF9, 0xC6}},
    {0x00591110u, 0u, 6u, 0x00u, { // pause.send
        0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x01, 0x48, 0x89, 0xD6,
        0x48, 0x89, 0xCF, 0xFF, 0x90, 0x80, 0x00, 0x00, 0x00, 0x48, 0x8B, 0x4F,
        0x78, 0x48, 0x89, 0xF2, 0x48, 0x83, 0xC4, 0x28, 0x5F, 0x5E, 0xE9, 0xD9,
        0xD0, 0xD7, 0x04, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC}},
    {0x022BEE30u, 0u, 7u, 0x00u, { // pause.route
        0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x89, 0xCF, 0x48, 0x89,
        0xD6, 0x8B, 0x49, 0x1C, 0x48, 0x8B, 0x57, 0x20, 0x49, 0x89, 0xF0, 0xE8,
        0x04, 0x03, 0x00, 0x00, 0xB3, 0x01, 0x85, 0xC0, 0x75, 0x44, 0x8B, 0x4F,
        0x0C, 0x48, 0x8B, 0x57, 0x10, 0x49, 0x89, 0xF0, 0xE8, 0xEF}},
    {0x0239E0A0u, 0u, 5u, 0x00u, { // settings.count
        0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCF,
        0x48, 0x8B, 0x89, 0x20, 0x02, 0x00, 0x00, 0x48, 0x89, 0xD6, 0x44, 0x8B,
        0x87, 0x1C, 0x02, 0x00, 0x00, 0x4C, 0x89, 0xC2, 0x48, 0xC1, 0xE2, 0x05,
        0x48, 0x01, 0xCA, 0xE8, 0x54, 0x1D, 0x00, 0x00, 0x44, 0x8B}},
    {0x023A7A20u, 0u, 6u, 0x00u, { // settings.change
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53,
        0x48, 0x81, 0xEC, 0x38, 0x07, 0x00, 0x00, 0x48, 0x8D, 0x59, 0x10, 0x48,
        0x89, 0xD7, 0x48, 0x89, 0xCE, 0x48, 0x8D, 0xA9, 0xE8, 0x02, 0x00, 0x00,
        0x48, 0x89, 0x5C, 0x24, 0x20, 0x48, 0x39, 0xD5, 0x0F, 0x84}},
    {0x023A5590u, 0u, 6u, 0x00u, { // settings_pages.fill_tabs
        0x56, 0x57, 0x48, 0x83, 0xEC, 0x58, 0x48, 0x89, 0xCE, 0x48, 0x81, 0xC1,
        0xD8, 0x0E, 0x00, 0x00, 0xE8, 0x1B, 0x4A, 0x5F, 0x03, 0xE8, 0x96, 0x24,
        0x3E, 0xFE, 0x48, 0x8D, 0x54, 0x24, 0x54, 0x4C, 0x8D, 0x8E, 0x00, 0x0E,
        0x00, 0x00, 0x48, 0x8D, 0x8E, 0x6C, 0x1B, 0x00, 0x00, 0x49}},
    {0x0239D470u, 0u, 6u, 0x00u, { // settings_pages.fill_rows
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53,
        0x48, 0x81, 0xEC, 0xB8, 0x01, 0x00, 0x00, 0x44, 0x8B, 0xA1, 0x1C, 0x02,
        0x00, 0x00, 0x48, 0x89, 0xD3, 0x48, 0x89, 0xCE, 0x4D, 0x85, 0xE4, 0x74,
        0x7E, 0x48, 0x8B, 0xBE, 0x20, 0x02, 0x00, 0x00, 0x49, 0xC1}},
    {0x023ACCD0u, 0u, 6u, 0x00u, { // settings_pages.press_a
        0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCE, 0x48, 0x8D, 0x7C,
        0x24, 0x24, 0x48, 0x81, 0xC1, 0x08, 0x10, 0x00, 0x00, 0x4C, 0x8D, 0x4C,
        0x24, 0x20, 0x8B, 0x96, 0x70, 0x1B, 0x00, 0x00, 0x49, 0x89, 0xF8, 0xE8,
        0x28, 0x00, 0x00, 0x00, 0x83, 0x3F, 0x01, 0x75, 0x19, 0x8B}},
    {0x023A3420u, 0u, 6u, 0x00u, { // settings_pages.value_changed
        0x56, 0x57, 0x48, 0x83, 0xEC, 0x48, 0x48, 0x8D, 0x7C, 0x24, 0x30, 0x48,
        0x89, 0xCE, 0x48, 0x8D, 0x54, 0x24, 0x2C, 0x48, 0x89, 0xF9, 0xC7, 0x02,
        0x17, 0x7E, 0x41, 0x72, 0xE8, 0xAF, 0xAB, 0xF5, 0xFF, 0x48, 0x8D, 0x05,
        0x98, 0x88, 0xE2, 0x03, 0x48, 0x89, 0x07, 0x48, 0x89, 0x77}},
    {0x023A6F10u, 0u, 5u, 0x00u, { // settings_pages.restore_all
        0x56, 0x48, 0x83, 0xEC, 0x50, 0x48, 0x89, 0xCE, 0x48, 0x8D, 0x4C, 0x24,
        0x28, 0x4C, 0x8D, 0x44, 0x24, 0x30, 0x48, 0x8D, 0x15, 0x67, 0x00, 0x00,
        0x00, 0x48, 0x8D, 0x44, 0x24, 0x27, 0x4C, 0x8D, 0x0D, 0x7B, 0xF8, 0xD6,
        0xFD, 0x49, 0x89, 0x08, 0x49, 0x89, 0x50, 0x08, 0x48, 0x8D}},
    {0x023A70B0u, 0u, 6u, 0x00u, { // settings_pages.restore_one
        0x56, 0x57, 0x48, 0x83, 0xEC, 0x58, 0x48, 0x8D, 0x44, 0x24, 0x28, 0x4C,
        0x8D, 0x44, 0x24, 0x38, 0x4C, 0x8D, 0x0D, 0x69, 0x00, 0x00, 0x00, 0x48,
        0x8D, 0x7C, 0x24, 0x30, 0x4C, 0x8D, 0x15, 0xDD, 0xF6, 0xD6, 0xFD, 0x48,
        0x89, 0xCE, 0x48, 0x81, 0xC1, 0x08, 0x10, 0x00, 0x00, 0x49}},
    {0x022EAF80u, 0u, 6u, 0x00u, { // settings_pages.to_text
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53,
        0x48, 0x81, 0xEC, 0x88, 0x00, 0x00, 0x00, 0x4C, 0x8B, 0xBC, 0x24, 0x10,
        0x01, 0x00, 0x00, 0x49, 0x89, 0xCE, 0x41, 0x0F, 0xB7, 0x4F, 0x04, 0x4C,
        0x89, 0xC6, 0x4C, 0x8B, 0x84, 0x24, 0xF8, 0x00, 0x00, 0x00}},
    {0x023A5BF0u, 0u, 5u, 0x00u, { // settings_pages.update
        0x56, 0x48, 0x83, 0xEC, 0x20, 0x80, 0xB9, 0x8C, 0x1B, 0x00, 0x00, 0x01,
        0x48, 0x89, 0xCE, 0x75, 0x10, 0x48, 0x89, 0xF1, 0xE8, 0x27, 0x50, 0xFF,
        0xFF, 0x48, 0x89, 0xF1, 0xE8, 0xCF, 0x80, 0xFF, 0xFF, 0x48, 0x8D, 0x8E,
        0xB0, 0x19, 0x00, 0x00, 0xE8, 0x23, 0x00, 0x00, 0x00, 0x84}},
    {0x044CCEE0u, 0u, 5u, 0x00u, { // phone.register
        0x56, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE,
        0x0F, 0x88, 0x89, 0x00, 0x00, 0x00, 0x48, 0x8D, 0x0D, 0xE7, 0x75, 0x60,
        0x06, 0xE8, 0x42, 0x7C, 0xB3, 0xFB, 0x48, 0x8B, 0x06, 0x48, 0x8B, 0x15,
        0x70, 0x12, 0x70, 0x06, 0x48, 0x8B, 0x48, 0x08, 0x4C, 0x8D}},
    {0x044CE460u, 0u, 5u, 0x00u, { // phone.unregister
        0x56, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE,
        0x78, 0x7F, 0x48, 0x8D, 0x0D, 0x6B, 0x60, 0x60, 0x06, 0xE8, 0xC6, 0x66,
        0xB3, 0xFB, 0x48, 0x8B, 0x06, 0x48, 0x8B, 0x0D, 0xF4, 0xFC, 0x6F, 0x06,
        0x48, 0x8B, 0x00, 0x48, 0x8D, 0x91, 0xFF, 0xFF, 0x1F, 0x00}},
    {0x044CC9A0u, 0u, 6u, 0x00u, { // phone.field
        0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89,
        0xCE, 0x78, 0x28, 0x48, 0x8D, 0x3D, 0x2A, 0x7B, 0x60, 0x06, 0x48, 0x89,
        0xF9, 0xE8, 0x82, 0x81, 0xB3, 0xFB, 0x48, 0x8B, 0x06, 0x48, 0x8B, 0x08,
        0xE8, 0x47, 0xB5, 0x04, 0xFD, 0x48, 0x89, 0xF9, 0x48, 0x83}},
    {0x044CC860u, 0u, 6u, 0x00u, { // phone.clear
        0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89,
        0xCE, 0x78, 0x28, 0x48, 0x8D, 0x3D, 0x6A, 0x7C, 0x60, 0x06, 0x48, 0x89,
        0xF9, 0xE8, 0xC2, 0x82, 0xB3, 0xFB, 0x48, 0x8B, 0x06, 0x48, 0x8B, 0x08,
        0xE8, 0x27, 0x83, 0x5A, 0x01, 0x48, 0x89, 0xF9, 0x48, 0x83}},
    {0x037589B0u, 0u, 7u, 0x00u, { // phone.text
        0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48,
        0x89, 0xCE, 0x78, 0x44, 0x48, 0x8D, 0x3D, 0x19, 0xBB, 0x37, 0x07, 0x48,
        0x89, 0xF9, 0xE8, 0x71, 0xC1, 0x8A, 0xFC, 0x48, 0x8B, 0x06, 0x48, 0x8D,
        0x5C, 0x24, 0x28, 0x48, 0x89, 0xD9, 0x4C, 0x8B, 0x48, 0x10}},
    {0x044CCBA0u, 0u, 6u, 0x00u, { // phone.peek
        0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89,
        0xCE, 0x78, 0x35, 0x48, 0x8D, 0x3D, 0x2A, 0x79, 0x60, 0x06, 0x48, 0x89,
        0xF9, 0xE8, 0x82, 0x7F, 0xB3, 0xFB, 0x48, 0x8B, 0x06, 0x48, 0x8B, 0x50,
        0x08, 0x8B, 0x08, 0xE8, 0x64, 0x45, 0x00, 0x00, 0x48, 0x8B}},
    {0x0402F120u, 0u, 7u, 0x00u, { // phone.flow
        0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x89, 0xD6, 0x48, 0x89, 0xCF,
        0xE8, 0x9F, 0xF4, 0x42, 0xFC, 0x84, 0xC0, 0x74, 0x04, 0x31, 0xDB, 0xEB,
        0x54, 0x8B, 0x4F, 0x3C, 0x48, 0x8B, 0x57, 0x40, 0x41, 0x89, 0xF0, 0xE8,
        0x78, 0x00, 0x00, 0x00, 0x48, 0x85, 0xC0, 0x75, 0x4A, 0x48}},
    {0x023039C0u, 0u, 11u, 0x00u, { // phone.item_source
        0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0xF8, 0x00, 0x00, 0x00, 0x83,
        0xB9, 0x38, 0x01, 0x00, 0x00, 0x00, 0x89, 0xD0, 0x8B, 0x91, 0x3C, 0x01,
        0x00, 0x00, 0x41, 0x0F, 0x95, 0xC1, 0x85, 0xD2, 0x41, 0x0F, 0x95, 0xC2,
        0x45, 0x20, 0xCA, 0x41, 0x80, 0xFA, 0x01, 0x0F, 0x85, 0xBC}},
    {0x044D1130u, 0u, 0u, 0x00u, { // phone.event_read
        0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x85, 0xD2, 0x74, 0x1D, 0x48,
        0x89, 0xD6, 0x89, 0xCF, 0xE8, 0xDB, 0xFF, 0xFF, 0xFF, 0x48, 0x89, 0xC1,
        0x89, 0xFA, 0x49, 0x89, 0xF0, 0x48, 0x83, 0xC4, 0x28, 0x5F, 0x5E, 0xE9,
        0x38, 0x4D, 0xB6, 0xFF, 0x31, 0xC0, 0x48, 0x83, 0xC4, 0x28}},
    {0x01586310u, 0u, 10u, 0x00u, { // map.category
        0x56, 0x57, 0x53, 0x4C, 0x8B, 0x0D, 0x3E, 0x1B, 0x64, 0x06, 0x45, 0x0F,
        0xB7, 0x81, 0xB0, 0x0B, 0x00, 0x00, 0xB0, 0xFF, 0x66, 0x45, 0x85, 0xC0,
        0x74, 0x26, 0x4D, 0x8B, 0x91, 0xA8, 0x0B, 0x00, 0x00, 0x45, 0x31, 0xC9,
        0x45, 0x0F, 0xB6, 0xD9, 0x43, 0x39, 0x14, 0x9A, 0x74, 0x0F}},
    {0x044CD140u, 0u, 5u, 0x00u, { // map.register
        0x56, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE,
        0x0F, 0x88, 0x8C, 0x00, 0x00, 0x00, 0x48, 0x8D, 0x0D, 0x87, 0x73, 0x60,
        0x06, 0xE8, 0xE2, 0x79, 0xB3, 0xFB, 0x48, 0x8B, 0x06, 0x48, 0x8B, 0x08,
        0x48, 0x8B, 0x05, 0x0D, 0x10, 0x70, 0x06, 0x48, 0x8D, 0x90}},
    {0x00B449B0u, 0u, 10u, 0x00u, { // map.event
        0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0xF0, 0x00, 0x00, 0x00, 0x48, 0x89,
        0xD7, 0x8B, 0x51, 0x04, 0x48, 0x8D, 0x5C, 0x24, 0x34, 0x48, 0x89, 0xCE,
        0x48, 0x89, 0xD9, 0xE8, 0x00, 0xB5, 0x97, 0x04, 0x8B, 0x0B, 0x85, 0xC9,
        0x0F, 0x84, 0x71, 0x01, 0x00, 0x00, 0xE8, 0x51, 0xD5, 0x41}},
};

const UiSite* inspect_ui_site(const void* entry, uint32_t rva, UiCode& bytes,
                              std::uintptr_t& to) noexcept
{
    const auto* site = std::find_if(std::begin(ui_sites), std::end(ui_sites),
                                    [rva](const auto& s) { return s.rva == rva; });
    const auto address = reinterpret_cast<std::uintptr_t>(entry);
    if (site == std::end(ui_sites) || !read_process_code(address, bytes, nullptr))
        return nullptr;
    if (bytes == site->code)
        return site;

    std::size_t used = 0u;
    if (bytes[0] == 0xE9) {
        used = 5u;
        to = hook_memory::rel32_target(address + used, bytes.data() + 1);
    } else if (bytes[0] == 0xFF && bytes[1] == 0x25) {
        const auto slot = hook_memory::rel32_target(address + 6u, bytes.data() + 2);
        SIZE_T copied = 0;
        if (!code_range(slot, sizeof(to)) ||
            (slot < address + bytes.size() && slot + sizeof(to) > address && slot != address + 6u) ||
            !ReadProcessMemory(GetCurrentProcess(), reinterpret_cast<const void*>(slot),
                               &to, sizeof(to), &copied) || copied != sizeof(to))
            return nullptr;
        used = slot == address + 6u ? 14u : 6u;
    } else {
        return nullptr;
    }
    // Beyond the jump allow only contiguous alignment fill, then exact stock code.
    const auto limit = site->offset ? std::min<std::size_t>(19u, site->offset) : 19u;
    while (used < limit && (bytes[used] == 0x90 || bytes[used] == 0xCC))
        ++used;
    std::array<uint8_t, 1> probe{};
    if ((to >= address && to < address + bytes.size()) ||
        !read_process_code(to, probe, nullptr) ||
        std::memcmp(bytes.data() + used, site->code.data() + used, bytes.size() - used) != 0)
        return nullptr;
    return site;
}
#endif
} // namespace

bool GameUiHook::matches(const void* entry, uint32_t rva) noexcept
{
#if VISE_NEAR_HOOK_WIN64
    UiCode bytes{};
    std::uintptr_t to = 0;
    return inspect_ui_site(entry, rva, bytes, to) != nullptr;
#else
    (void)entry;
    (void)rva;
    return false;
#endif
}

bool GameUiHook::install(void* entry, uint32_t rva, void* detour,
                         std::atomic<void*>& original, std::string& error)
{
    error.clear();
#if VISE_NEAR_HOOK_WIN64
    UiCode bytes{};
    std::uintptr_t to = 0;
    const auto* site = inspect_ui_site(entry, rva, bytes, to);
    const auto address = reinterpret_cast<std::uintptr_t>(entry);
    const auto handler = reinterpret_cast<std::uintptr_t>(detour);
    if (site_ || !site || !site->resume || !handler || to == handler ||
        (handler >= address && handler < address + bytes.size())) {
        error = "unverified UI entry or continuation";
        return false;
    }
    std::uintptr_t relay_dest = 0u;
    std::uintptr_t relay_slot = 0u;
    if (bytes[0] == 0xE9u &&
        std::memcmp(bytes.data() + 5u, site->code.data() + 5u, bytes.size() - 5u) == 0 &&
        inspect_native_relay(entry, relay_dest, &relay_slot)) {
        if (relay_dest == handler) {
            error = "UI hook detour is already the native relay target";
            return false;
        }
        RelayBlock block;
        auto* const stub = block.data();
        if (!stub) {
            error = "could not allocate memory for UI native relay hook";
            return false;
        }
        constexpr std::size_t detour_slot_offset = RelayBlock::code_bytes;
        constexpr std::size_t trampoline_offset = 32u;
        constexpr std::size_t adapter_offset = 64u;
        constexpr uint32_t slot_disp = static_cast<uint32_t>(detour_slot_offset - 6u);
        constexpr uint8_t stub_jump[] = {0xFFu, 0x25u,
                                         static_cast<uint8_t>(slot_disp),
                                         static_cast<uint8_t>(slot_disp >> 8u),
                                         static_cast<uint8_t>(slot_disp >> 16u),
                                         static_cast<uint8_t>(slot_disp >> 24u),
                                         0xCCu, 0xCCu};
        std::memcpy(stub, stub_jump, sizeof(stub_jump));
        uint64_t entry_target = static_cast<uint64_t>(handler);
        if (rva == 0x044CCBA0u) {
            // The one-argument phone peek handler uses RDX for its original slot.
            auto* adapter = stub + adapter_offset;
            *adapter++ = 0x48u;
            *adapter++ = 0xBAu;
            auto* orig_slot = &original;
            std::memcpy(adapter, &orig_slot, sizeof(orig_slot));
            adapter += sizeof(orig_slot);
            write_abs_jmp64(adapter, handler);
            entry_target = static_cast<uint64_t>(reinterpret_cast<std::uintptr_t>(stub + adapter_offset));
        }
        std::memcpy(stub + detour_slot_offset, &entry_target, sizeof(entry_target));
        auto* const tramp = stub + trampoline_offset;

        struct PrepareCtx {
            RelayBlock* block;
            uint8_t* tramp;
            std::atomic<void*>* original;
            void* before;
        } ctx{&block, tramp, &original, nullptr};
        const auto prepare = [](void* effective, void* user) noexcept -> bool {
            auto& c = *static_cast<PrepareCtx*>(user);
            write_abs_jmp64(c.tramp, reinterpret_cast<std::uintptr_t>(effective));
            if (!c.block->make_code_executable())
                return false;
            c.before = c.original->exchange(c.tramp, std::memory_order_acq_rel);
            return true;
        };
        const auto rollback = [](void* user) noexcept {
            auto& c = *static_cast<PrepareCtx*>(user);
            c.original->store(c.before, std::memory_order_release);
        };
        auto** const slot = reinterpret_cast<void**>(relay_slot);
        void* chained_target = nullptr;
        if (!hook_memory::install_native_relay_hook(
                slot, reinterpret_cast<void*>(relay_dest), stub, prepare, rollback, &ctx,
                &chained_target)) {
            error = "LMB native relay pointer could not be queued or replaced";
            return false;
        }
        block.retain();
        site_ = static_cast<uint8_t*>(entry);
        relay_slot_ = slot;
        relay_stub_ = stub;
        relay_original_ = chained_target;
        relay_trampoline_ = tramp;
        return true;
    }
    hook_memory::ExecutableBlock block(address);
    auto* const stub = block.data();
    int32_t displacement = 0;
    if (!stub || !hook_memory::rel32(address + site->offset + 5u,
                                     reinterpret_cast<std::uintptr_t>(stub), displacement)) {
        error = "no nearby memory for UI hook";
        return false;
    }
    auto* next = stub;
    if (site->offset) {
        // Undo the exact pushes/sub before tail-calling the C++ detour. No
        // nonvolatile SIMD register has changed. The asset path saved RCX in RDI.
        if (rva == 0x04037A10u) {
            *next++ = 0x48; *next++ = 0x89; *next++ = 0xF9; // mov rcx,rdi
        }
        *next++ = 0x48; *next++ = 0x83; *next++ = 0xC4; *next++ = site->frame;
        std::size_t pushes = 0;
        while (site->code[pushes] != 0x48)
            ++pushes;
        while (pushes) {
            const auto reg = site->code[--pushes];
            if (pushes && site->code[pushes - 1u] == 0x41) {
                --pushes;
                *next++ = 0x41;
            }
            *next++ = static_cast<uint8_t>(reg + 8u); // push r -> pop r
        }
    } else if (rva == 0x044CCBA0u) {
        // The one-argument phone peek handler uses RDX for its original slot.
        *next++ = 0x48;
        *next++ = 0xBA;
        auto* slot = &original;
        std::memcpy(next, &slot, sizeof(slot));
        next += sizeof(slot);
    }
    write_abs_jmp64(next, handler);

    // Recreate the stock frame without entering either hook a second time.
    auto* const tramp = stub + 64u;
    std::memcpy(tramp, site->code.data(), site->resume);
    next = tramp + site->resume;
    if (rva == 0x013B8A20u || rva == 0x01586310u) {
        // RIP-relative loads in picture.ready (+19) and map.category (+3).
        const std::size_t end = rva == 0x013B8A20u ? 25u : 10u;
        const auto source = hook_memory::rel32_target(address + end, site->code.data() + end - 4u);
        int32_t delta = 0;
        if (!hook_memory::rel32(reinterpret_cast<std::uintptr_t>(tramp + end), source, delta)) {
            error = "UI global outside trampoline range";
            return false;
        }
        std::memcpy(tramp + end - 4u, &delta, sizeof(delta));
    } else if (rva == 0x015BE960u) {
        // Relocate je +0x55 as jne over an absolute jump.
        tramp[15] = 0x75;
        tramp[16] = 14;
        write_abs_jmp64(tramp + 17, address + 0x66u);
        std::memcpy(tramp + 31, bytes.data() + 17, 6u);
        next += 14;
    }
    // A body hook is already downstream of the previous detour. An entry
    // hook must instead tail-call that detour, never copy its relative jump.
    if (!site->offset && to)
        write_abs_jmp64(tramp, to);
    else
        write_abs_jmp64(next, address + site->resume);
    if (!block.make_executable()) {
        error = "could not protect UI hook";
        return false;
    }
    original_ = patched_ = bytes;
    offset_ = site->offset;
    patched_[offset_] = 0xE9;
    std::memcpy(patched_.data() + offset_ + 1, &displacement, sizeof(displacement));
    auto* const code = static_cast<uint8_t*>(entry);
    const auto result = hook_memory::patch_code(
        code, bytes, offset_, std::span(patched_).subspan(offset_, 5u), &original, tramp);
    if (result.error)
        error = result.error;
    if (!result.committed)
        return false;
    site_ = code;
    block.retain();
    return true;
#else
    (void)entry;
    (void)rva;
    (void)detour;
    (void)original;
    error = "Game UI hooks require Windows x64";
    return false;
#endif
}

bool GameUiHook::uninstall() noexcept
{
#if VISE_NEAR_HOOK_WIN64
    if (!site_)
        return false;
    if (relay_slot_ != nullptr) {
        auto* const slot_ptr = reinterpret_cast<volatile LONG64*>(
            relay_stub_ + RelayBlock::code_bytes);
        const auto tramp_val = static_cast<LONG64>(
            reinterpret_cast<std::uintptr_t>(relay_trampoline_));
        const LONG64 armed = InterlockedExchange64(slot_ptr, tramp_val);
        if (!hook_memory::remove_native_relay_hook(relay_slot_, relay_stub_, relay_original_)) {
            (void)InterlockedExchange64(slot_ptr, armed);
            return false;
        }
        site_ = nullptr;
        relay_slot_ = nullptr;
        relay_stub_ = nullptr;
        relay_original_ = nullptr;
        relay_trampoline_ = nullptr;
        return true;
    }
    // A later entry hook may coexist with our body patch. Do not require
    // ownership of its prefix, or restore it over the later mod.
    if (hook_memory::patch_code(site_ + offset_, std::span(patched_).subspan(offset_), 0u,
                                std::span(original_).subspan(offset_, 5u)).committed) {
        site_ = nullptr;
        return true;
    }
#endif
    return false;
}

bool decode_lmb_relay(std::uintptr_t entry, std::span<const uint8_t> expected,
                      HookCodeReader read, void* user, LmbRelay& out) noexcept
{
    out = {};
    const auto length = expected.size();
    if (read == nullptr || (length != 16u && length != 19u) || !code_range(entry, length + 1u))
        return false;
    LmbRelay candidate{};
    candidate.patch_len = length;
    if (!read(entry, std::span(candidate.entry).first(length), user) ||
        candidate.entry[0] != 0xE9u ||
        !std::all_of(candidate.entry.begin() + 5,
                     candidate.entry.begin() + static_cast<std::ptrdiff_t>(length),
                     [](uint8_t byte) { return byte == 0xCCu; }))
        return false;
    int32_t displacement = 0;
    std::memcpy(&displacement, candidate.entry.data() + 1u, sizeof(displacement));
    // entry is a canonical user address, so signed addition cannot overflow int64.
    const auto relay_signed = static_cast<int64_t>(entry) + 5 + displacement;
    if (relay_signed <= 0)
        return false;
    candidate.address = static_cast<std::uintptr_t>(relay_signed);
    const auto relay_length = 28u + length;
    if (!code_range(candidate.address, relay_length) ||
        (candidate.address < entry + length && candidate.address + relay_length > entry) ||
        !read(candidate.address, std::span(candidate.bytes).first(relay_length), user) ||
        !std::equal(abs_jump.begin(), abs_jump.end(), candidate.bytes.begin()) ||
        !std::equal(expected.begin(), expected.end(), candidate.bytes.begin() + 14) ||
        !std::equal(abs_jump.begin(), abs_jump.end(), candidate.bytes.begin() + 14 +
                    static_cast<std::ptrdiff_t>(length)))
        return false;
    uint64_t detour = 0u;
    uint64_t resume = 0u;
    std::memcpy(&detour, candidate.bytes.data() + 6u, sizeof(detour));
    std::memcpy(&resume, candidate.bytes.data() + 20u + length, sizeof(resume));
    if (resume != entry + length || !code_range(static_cast<std::uintptr_t>(detour), 1u) ||
        (detour >= entry && detour < entry + length) ||
        (detour >= candidate.address && detour < candidate.address + relay_length))
        return false;
    candidate.detour = static_cast<std::uintptr_t>(detour);
    std::array<uint8_t, 1> probe{};
    if (!read(candidate.detour, probe, user))
        return false;
    out = candidate;
    return true;
}

bool inspect_lmb_relay(const void* entry, std::span<const uint8_t> expected,
                       LmbRelay& out) noexcept
{
    return decode_lmb_relay(reinterpret_cast<std::uintptr_t>(entry), expected,
                            &read_process_code, nullptr, out);
}

bool decode_native_relay(std::uintptr_t entry, HookCodeReader read_code,
                         HookCodeReader read_data, void* user,
                         std::uintptr_t& destination, std::uintptr_t* out_slot) noexcept
{
    destination = 0u;
    if (out_slot != nullptr)
        *out_slot = 0u;
    if (read_code == nullptr || read_data == nullptr || !code_range(entry, 5u))
        return false;
    std::array<uint8_t, 5> jump{};
    if (!read_code(entry, jump, user) || jump[0] != 0xE9u)
        return false;
    int32_t displacement = 0;
    std::memcpy(&displacement, jump.data() + 1u, sizeof(displacement));
    const int64_t stub_signed = static_cast<int64_t>(entry) + 5 + displacement;
    if (stub_signed <= 0)
        return false;
    const auto stub = static_cast<std::uintptr_t>(stub_signed);
    if (!code_range(stub, 16u) || (stub < entry + 5u && stub + 16u > entry))
        return false;
    std::array<uint8_t, 16> code{};
    if (!read_code(stub, code, user) || code[0] != 0xFFu || code[1] != 0x25u ||
        !std::all_of(code.begin() + 6, code.end(), [](uint8_t b) { return b == 0xCCu; }))
        return false;
    std::memcpy(&displacement, code.data() + 2u, sizeof(displacement));
    const int64_t slot_signed = static_cast<int64_t>(stub) + 6 + displacement;
    if (slot_signed <= 0)
        return false;
    const auto slot = static_cast<std::uintptr_t>(slot_signed);
    if (!code_range(slot, sizeof(uint64_t)) || (slot % sizeof(uint64_t)) != 0u ||
        (slot < stub + 16u && slot + sizeof(uint64_t) > stub) ||
        (slot < entry + 5u && slot + sizeof(uint64_t) > entry))
        return false;
    std::array<uint8_t, sizeof(uint64_t)> raw_ptr{};
    if (!read_data(slot, raw_ptr, user))
        return false;
    uint64_t pointer = 0u;
    std::memcpy(&pointer, raw_ptr.data(), sizeof(pointer));
    constexpr uint64_t user_max = 0x00007FFFFFFFFFFFull;
    if (pointer == 0u || pointer > user_max)
        return false;
    const auto target = static_cast<std::uintptr_t>(pointer);
    std::array<uint8_t, 1> probe{};
    if (target == entry || target == stub || !code_range(target, 1u) ||
        !read_code(target, probe, user))
        return false;
    destination = target;
    if (out_slot != nullptr)
        *out_slot = slot;
    return true;
}

bool inspect_native_relay(const void* entry, std::uintptr_t& destination,
                          std::uintptr_t* out_slot) noexcept
{
    if (entry == nullptr) {
        destination = 0u;
        if (out_slot != nullptr)
            *out_slot = 0u;
        return false;
    }
    return decode_native_relay(reinterpret_cast<std::uintptr_t>(entry),
                               &read_process_code, &read_process_data, nullptr,
                               destination, out_slot);
}

#if VISE_NEAR_HOOK_WIN64
namespace hook_memory {

bool install_native_relay_hook(void** slot, void* current_target, void* stub,
                               NativeRelayPrepareFn prepare,
                               NativeRelayRollbackFn rollback,
                               void* user, void** out_chained_target) noexcept
{
    if (slot == nullptr || current_target == nullptr || stub == nullptr || prepare == nullptr)
        return false;
    const std::lock_guard<std::mutex> lock(g_relay_mutex);
    const bool armed = g_relays_armed.load(std::memory_order_acquire);
    void* effective = current_target;
    if (armed) {
        uint64_t live = 0u;
        SIZE_T copied = 0u;
        std::array<uint8_t, 1> probe{};
        if (ReadProcessMemory(GetCurrentProcess(), slot, &live, sizeof(live), &copied) != 0 &&
            copied == sizeof(live) && live != 0u &&
            read_process_code(static_cast<std::uintptr_t>(live), probe, nullptr)) {
            effective = reinterpret_cast<void*>(static_cast<std::uintptr_t>(live));
        }
    } else {
        effective = relay_after_waiting(slot, current_target);
    }
    if (effective == nullptr || effective == stub)
        return false;
    if (!prepare(effective, user))
        return false;
    bool ok = false;
    if (armed) {
        ok = swap_pointer(slot, effective, stub);
    } else if (g_waiting_count < g_waiting_relays.size()) {
        g_waiting_relays[g_waiting_count++] = {slot, effective, stub};
        ok = true;
    }
    if (!ok) {
        if (rollback != nullptr)
            rollback(user);
        return false;
    }
    if (out_chained_target != nullptr)
        *out_chained_target = effective;
    return true;
}

bool remove_native_relay_hook(void** slot, void* stub, void* chained_target) noexcept
{
    if (slot == nullptr || stub == nullptr || chained_target == nullptr)
        return false;
    const std::lock_guard<std::mutex> lock(g_relay_mutex);
    for (std::size_t i = g_waiting_count; i-- > 0u;) {
        if (g_waiting_relays[i].slot != slot)
            continue;
        if (g_waiting_relays[i].to != stub)
            return false;
        for (; i + 1u < g_waiting_count; ++i)
            g_waiting_relays[i] = g_waiting_relays[i + 1u];
        --g_waiting_count;
        return true;
    }
    if (!g_relays_armed.load(std::memory_order_acquire))
        return false;
    return swap_pointer(slot, stub, chained_target);
}

} // namespace hook_memory

std::size_t arm_native_relays(std::size_t* out_armed) noexcept
{
    if (out_armed != nullptr)
        *out_armed = 0u;
    if (g_relays_armed.load(std::memory_order_acquire))
        return 0u;
    const std::lock_guard<std::mutex> lock(g_relay_mutex);
    if (g_relays_armed.load(std::memory_order_acquire))
        return 0u;
    std::size_t armed = 0u;
    std::size_t failed = 0u;
    for (std::size_t i = 0u; i < g_waiting_count; ++i) {
        if (swap_pointer(g_waiting_relays[i].slot, g_waiting_relays[i].from, g_waiting_relays[i].to))
            ++armed;
        else
            ++failed;
    }
    g_waiting_count = 0u;
    g_relays_armed.store(true, std::memory_order_release);
    if (out_armed != nullptr)
        *out_armed = armed;
    return failed;
}

bool native_relays_armed() noexcept
{
    return g_relays_armed.load(std::memory_order_acquire);
}

void reset_native_relays_for_test() noexcept
{
    const std::lock_guard<std::mutex> lock(g_relay_mutex);
    g_waiting_count = 0u;
    g_relays_armed.store(false, std::memory_order_release);
}
#else
std::size_t arm_native_relays(std::size_t* out_armed) noexcept
{
    if (out_armed != nullptr)
        *out_armed = 0u;
    g_relays_armed.store(true, std::memory_order_release);
    return 0u;
}

bool native_relays_armed() noexcept
{
    return g_relays_armed.load(std::memory_order_acquire);
}

void reset_native_relays_for_test() noexcept
{
    g_relays_armed.store(false, std::memory_order_release);
}
#endif

bool InlineHookPatch::prepare(std::span<const uint8_t> snapshot, std::uintptr_t detour,
                              bool preserve_tail) noexcept
{
    *this = {};
    if (snapshot.size() < InlineHook::min_patch_len || snapshot.size() > capacity || detour == 0u)
        return false;
    length = snapshot.size();
    std::copy(snapshot.begin(), snapshot.end(), original.begin());
    replacement = original;
    write_abs_jmp64(replacement.data(), detour);
    if (!preserve_tail)
        std::fill(replacement.begin() + 14,
                  replacement.begin() + static_cast<std::ptrdiff_t>(length), uint8_t{0x90u});
    return true;
}

bool InlineHookPatch::apply(std::span<uint8_t> code) const noexcept
{
    if (length < InlineHook::min_patch_len || length > capacity || code.size() < length ||
        !std::equal(original.begin(), original.begin() + static_cast<std::ptrdiff_t>(length),
                    code.begin()))
        return false;
    std::memcpy(code.data(), replacement.data(), length);
    return true;
}

bool InlineHookPatch::restore(std::span<uint8_t> code) const noexcept
{
    if (length < InlineHook::min_patch_len || length > capacity || code.size() < length ||
        !std::equal(replacement.begin(), replacement.begin() + static_cast<std::ptrdiff_t>(length),
                    code.begin()))
        return false;
    std::memcpy(code.data(), original.data(), length);
    return true;
}

InlineHook::~InlineHook() noexcept
{
    (void)uninstall();
}

InlineHook::InlineHook(InlineHook&& other) noexcept
    : target_(std::exchange(other.target_, nullptr)),
      trampoline_(std::exchange(other.trampoline_, nullptr)),
      patch_(std::exchange(other.patch_, {})),
      relay_(std::exchange(other.relay_, {})),
      patch_len_(std::exchange(other.patch_len_, 0u)),
      installed_(std::exchange(other.installed_, false))
{
}

InlineHook& InlineHook::operator=(InlineHook&& other) noexcept
{
    if (this != &other && (!installed_ || uninstall())) {
        target_ = std::exchange(other.target_, nullptr);
        trampoline_ = std::exchange(other.trampoline_, nullptr);
        patch_ = std::exchange(other.patch_, {});
        relay_ = std::exchange(other.relay_, {});
        patch_len_ = std::exchange(other.patch_len_, 0u);
        installed_ = std::exchange(other.installed_, false);
    }
    return *this;
}

bool InlineHook::install(void* target, void* detour, std::span<const uint8_t> expected_prologue,
                         std::size_t patch_len, std::string* out_error,
                         std::atomic<void*>* out_trampoline)
{
    return install_impl(target, detour, expected_prologue, patch_len, false,
                         out_error, out_trampoline);
}

bool InlineHook::install_lmb_relay(void* target, void* detour,
                                   std::span<const uint8_t> expected_prologue,
                                   std::string* out_error, std::atomic<void*>* out_trampoline)
{
    return install_impl(target, detour, expected_prologue, expected_prologue.size(), true,
                         out_error, out_trampoline);
}

bool InlineHook::install_impl(void* target, void* detour,
                              std::span<const uint8_t> expected_prologue,
                              std::size_t patch_len, bool chain_lmb,
                              std::string* out_error, std::atomic<void*>* out_trampoline)
{
    if (out_error != nullptr)
        out_error->clear();

    if (installed_) {
        set_error(out_error, "inline hook is already installed");
        return false;
    }

    if (target == nullptr) {
        set_error(out_error, "inline hook target must not be null");
        return false;
    }

    if (detour == nullptr) {
        set_error(out_error, "inline hook detour must not be null");
        return false;
    }

    if (patch_len < min_patch_len || patch_len > max_patch_len) {
        set_error(out_error, "inline hook patch_len must be between 14 and 64 bytes");
        return false;
    }

    if (expected_prologue.empty() || expected_prologue.size() != patch_len) {
        set_error(out_error, "inline hook expected_prologue size must equal patch_len");
        return false;
    }

    const auto target_addr = reinterpret_cast<std::uintptr_t>(target);
    const auto detour_addr = reinterpret_cast<std::uintptr_t>(detour);
    if (target_addr > std::numeric_limits<std::uintptr_t>::max() - patch_len) {
        set_error(out_error, "inline hook target patch range overflows address space");
        return false;
    }

    if (detour_addr >= target_addr && detour_addr < target_addr + patch_len) {
        set_error(out_error, "inline hook detour must not overlap target patch range");
        return false;
    }

#if VISE_NEAR_HOOK_WIN64
    if (chain_lmb && out_trampoline != nullptr &&
        out_trampoline->load(std::memory_order_acquire) != nullptr) {
        set_error(out_error, "LMB chain already has a published original");
        return false;
    }
    LmbRelay relay{};
    std::array<uint8_t, max_patch_len> snapshot{};
    if (chain_lmb) {
        if (!inspect_lmb_relay(target, expected_prologue, relay) || relay.detour == detour_addr) {
            set_error(out_error, "inline hook target is not a validated LMB relay");
            return false;
        }
        std::copy_n(relay.entry.begin(), patch_len, snapshot.begin());
    } else if (!read_process_code(target_addr, std::span(snapshot).first(patch_len), nullptr) ||
               !std::equal(expected_prologue.begin(), expected_prologue.end(), snapshot.begin())) {
        set_error(out_error, "inline hook target prologue does not match expected bytes");
        return false;
    }
    InlineHookPatch patch{};
    if (!patch.prepare(std::span(snapshot).first(patch_len), detour_addr, chain_lmb))
        return false;
    const auto trampoline_size = chain_lmb ? min_patch_len : patch_len + min_patch_len;
    TrampolineBlock block(trampoline_size);
    auto* const tramp = block.data();
    if (tramp == nullptr) {
        set_error(out_error, "could not allocate inline hook trampoline");
        return false;
    }
    if (chain_lmb) {
        write_abs_jmp64(tramp, relay.address);
    } else {
        std::copy_n(snapshot.begin(), patch_len, tramp);
        write_abs_jmp64(tramp + patch_len, target_addr + patch_len);
    }
    if (!block.make_executable()) {
        set_error(out_error, "could not make inline hook trampoline executable");
        return false;
    }
    const auto result = commit_patch(target, patch, false, relay, out_trampoline, tramp);
    if (!result.committed) {
        set_error(out_error, result.error);
        return false;
    }
    block.retain();
    target_ = target;
    trampoline_ = tramp;
    patch_ = patch;
    relay_ = relay;
    patch_len_ = patch_len;
    installed_ = true;
    if (!result.ok())
        set_error(out_error, result.error);
    return true;
#else
    (void)chain_lmb;
    (void)out_trampoline;
    set_error(out_error, "inline hook is only supported on Windows x64");
    return false;
#endif
}

bool InlineHook::uninstall_keep_trampoline() noexcept
{
    return uninstall();
}

bool InlineHook::uninstall() noexcept
{
    if (!installed_ || target_ == nullptr || patch_len_ == 0u)
        return false;
#if VISE_NEAR_HOOK_WIN64
    const auto result = commit_patch(target_, patch_, true, relay_);
    if (!result.committed)
        return false;
    // Published originals and executable blocks survive both clean reclamation
    // and a refused uninstall: a caller may already be inside the old detour.
    target_ = nullptr;
    trampoline_ = nullptr;
    patch_ = {};
    relay_ = {};
    patch_len_ = 0u;
    installed_ = false;
    return true;
#else
    return false;
#endif
}

void* InlineHook::trampoline() const noexcept
{
    return trampoline_;
}

bool InlineHook::installed() const noexcept
{
    return installed_;
}

} // namespace vise::core
