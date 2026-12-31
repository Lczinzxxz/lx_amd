#include "vicehook_keys.hpp"

#include <vicehook/main.h>
#include <vise/compat/vicehook_v010.h>

#ifndef WIN32_LEAN_AND_MEAN
#  define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#  define NOMINMAX
#endif
#include <windows.h>

#include <array>
#include <atomic>
#include <cstddef>
#include <cstring>
#include <mutex>

namespace vise::compat {
namespace {

enum class Api : int {
    Async = 0,
    Key,
    State,
    RawData,
    RawBuffer,
    Sdl,
    Count
};

struct Slot {
    void** place = nullptr;
    void* original = nullptr;
    void* hook = nullptr;
};

constexpr int kSlotCap = 48;
constexpr int kThunkCap = 4096;
constexpr unsigned kSdlKeys = 512;
constexpr uint32_t kRawWalkCap = 1024u * 1024u;

using AsyncFn = SHORT(WINAPI*)(int);
using StateFn = BOOL(WINAPI*)(PBYTE);
using RawDataFn = UINT(WINAPI*)(HRAWINPUT, UINT, LPVOID, PUINT, UINT);
using RawBufFn = UINT(WINAPI*)(PRAWINPUT, PUINT, UINT);
using SdlFn = const uint8_t* (*)(int*);

std::mutex g_mu;
std::atomic<VhGameKeyHideFn> g_hide{nullptr};
std::atomic<VhGameKeyboardBlankFn> g_blank{nullptr};
std::array<std::atomic<void*>, static_cast<int>(Api::Count)> g_orig{};
std::array<bool, static_cast<int>(Api::Count)> g_orig_from_exe{};
std::array<Slot, kSlotCap> g_slots{};
int g_slot_count = 0;
int g_passes = 0;
bool g_async_hooked = false;
HMODULE g_self = nullptr;
uint8_t g_sdl_blank[kSdlKeys]{};

void* orig_of(Api api) noexcept
{
    return g_orig[static_cast<int>(api)].load(std::memory_order_acquire);
}

void remember_orig(Api api, void* original, bool from_exe) noexcept
{
    if (original == nullptr)
        return;
    const int index = static_cast<int>(api);
    if (g_orig_from_exe[static_cast<size_t>(index)] && !from_exe)
        return;
    g_orig[index].store(original, std::memory_order_release);
    if (from_exe)
        g_orig_from_exe[static_cast<size_t>(index)] = true;
}

bool hides(int vk) noexcept
{
    const auto hide = g_hide.load(std::memory_order_acquire);
    return hide != nullptr && hide(vk);
}

bool keyboard_packet_fits(const RAWINPUT* raw, UINT bytes) noexcept
{
    const auto need = static_cast<UINT>(offsetof(RAWINPUT, data) + sizeof(RAWKEYBOARD));
    return raw != nullptr && bytes >= need && raw->header.dwType == RIM_TYPEKEYBOARD &&
           raw->header.dwSize >= need && raw->header.dwSize <= 65536u;
}

void mask_keyboard_packet(RAWINPUT* raw) noexcept
{
    if (!keyboard_packet_fits(raw, raw != nullptr ? raw->header.dwSize : 0u))
        return;
    const int vk = static_cast<int>(raw->data.keyboard.VKey);
    if (!hides(vk))
        return;
    const bool force_up = vh_keyboard_force_raw_up(true, true);
    raw->data.keyboard.Flags = static_cast<USHORT>(
        vh_keyboard_raw_flags(raw->data.keyboard.Flags, force_up));
    raw->data.keyboard.Message = vh_keyboard_raw_message(raw->data.keyboard.Message, force_up);
}

SHORT WINAPI hk_async(int vk)
{
    if (hides(vk))
        return 0;
    const auto orig = reinterpret_cast<AsyncFn>(orig_of(Api::Async));
    return orig != nullptr ? orig(vk) : static_cast<SHORT>(0);
}

SHORT WINAPI hk_key(int vk)
{
    if (hides(vk))
        return 0;
    const auto orig = reinterpret_cast<AsyncFn>(orig_of(Api::Key));
    return orig != nullptr ? orig(vk) : static_cast<SHORT>(0);
}

BOOL WINAPI hk_state(PBYTE state)
{
    const auto orig = reinterpret_cast<StateFn>(orig_of(Api::State));
    const BOOL ok = orig != nullptr ? orig(state) : FALSE;
    if (ok == FALSE || state == nullptr)
        return ok;
    for (int vk = 0; vk < 256; ++vk)
        state[vk] = vh_keyboard_clear_down_bit(state[vk], hides(vk));
    return ok;
}

UINT WINAPI hk_raw_data(HRAWINPUT handle, UINT command, LPVOID data, PUINT size, UINT header)
{
    const auto orig = reinterpret_cast<RawDataFn>(orig_of(Api::RawData));
    if (orig == nullptr)
        return static_cast<UINT>(-1);
    const UINT result = orig(handle, command, data, size, header);
    if (result == static_cast<UINT>(-1) || data == nullptr || command != RID_INPUT)
        return result;
    auto* raw = static_cast<RAWINPUT*>(data);
    if (keyboard_packet_fits(raw, result))
        mask_keyboard_packet(raw);
    return result;
}

UINT WINAPI hk_raw_buffer(PRAWINPUT data, PUINT size, UINT header)
{
    const auto orig = reinterpret_cast<RawBufFn>(orig_of(Api::RawBuffer));
    if (orig == nullptr)
        return static_cast<UINT>(-1);
    const UINT count = orig(data, size, header);
    if (count == static_cast<UINT>(-1) || data == nullptr || count == 0u)
        return count;
    auto* bytes = reinterpret_cast<uint8_t*>(data);
    uint32_t walked = 0;
    for (UINT i = 0; i < count; ++i) {
        if (walked > kRawWalkCap - sizeof(RAWINPUTHEADER))
            break;
        auto* raw = reinterpret_cast<RAWINPUT*>(bytes + walked);
        if (raw->header.dwSize < sizeof(RAWINPUTHEADER) || raw->header.dwSize > 65536u)
            break;
        const uint32_t stride = vh_keyboard_raw_stride(raw->header.dwSize);
        if (stride > kRawWalkCap - walked)
            break;
        if (keyboard_packet_fits(raw, raw->header.dwSize))
            mask_keyboard_packet(raw);
        walked += stride;
    }
    return count;
}

const uint8_t* hk_sdl(int* numkeys)
{
    const auto blank = g_blank.load(std::memory_order_acquire);
    if (blank != nullptr && blank()) {
        if (numkeys != nullptr)
            *numkeys = static_cast<int>(kSdlKeys);
        return g_sdl_blank;
    }
    const auto orig = reinterpret_cast<SdlFn>(orig_of(Api::Sdl));
    return orig != nullptr ? orig(numkeys) : nullptr;
}

void* hook_for(Api api) noexcept
{
    switch (api) {
    case Api::Async:
        return reinterpret_cast<void*>(&hk_async);
    case Api::Key:
        return reinterpret_cast<void*>(&hk_key);
    case Api::State:
        return reinterpret_cast<void*>(&hk_state);
    case Api::RawData:
        return reinterpret_cast<void*>(&hk_raw_data);
    case Api::RawBuffer:
        return reinterpret_cast<void*>(&hk_raw_buffer);
    case Api::Sdl:
        return reinterpret_cast<void*>(&hk_sdl);
    case Api::Count:
        break;
    }
    return nullptr;
}

Api api_of(const char* name) noexcept
{
    if (std::strcmp(name, "GetAsyncKeyState") == 0)
        return Api::Async;
    if (std::strcmp(name, "GetKeyState") == 0)
        return Api::Key;
    if (std::strcmp(name, "GetKeyboardState") == 0)
        return Api::State;
    if (std::strcmp(name, "GetRawInputData") == 0)
        return Api::RawData;
    if (std::strcmp(name, "GetRawInputBuffer") == 0)
        return Api::RawBuffer;
    if (std::strcmp(name, "SDL_GetKeyboardState") == 0)
        return Api::Sdl;
    return Api::Count;
}

bool write_slot(void** place, void* hook, void* original) noexcept
{
    DWORD old = 0;
    if (place == nullptr || hook == nullptr || original == nullptr || original == hook)
        return false;
    if (!VirtualProtect(place, sizeof(void*), PAGE_READWRITE, &old))
        return false;
    *place = hook;
    DWORD ignored = 0;
    (void)VirtualProtect(place, sizeof(void*), old, &ignored);
    return true;
}

bool bounded_name(const uint8_t* base, size_t image, DWORD rva, const char*& out) noexcept
{
    constexpr DWORD kHint = 2;
    if (rva < kHint || static_cast<size_t>(rva) + kHint >= image)
        return false;
    const char* name = reinterpret_cast<const char*>(base + rva + kHint);
    const size_t avail = image - (static_cast<size_t>(rva) + kHint);
    size_t length = 0;
    while (length < avail && length < 64u && name[length] != '\0')
        ++length;
    if (length >= avail || name[length] != '\0')
        return false;
    out = name;
    return true;
}

void patch_thunks(uint8_t* base, size_t image, const IMAGE_THUNK_DATA* names, IMAGE_THUNK_DATA* iat,
                  bool from_exe) noexcept
{
    if (names == nullptr || iat == nullptr)
        return;
    for (int n = 0; n < kThunkCap && names->u1.AddressOfData != 0; ++n, ++names, ++iat) {
        if (IMAGE_SNAP_BY_ORDINAL(names->u1.Ordinal))
            continue;
        const char* import_name = nullptr;
        if (!bounded_name(base, image, static_cast<DWORD>(names->u1.AddressOfData), import_name))
            continue;
        const Api api = api_of(import_name);
        if (api == Api::Count || g_slot_count >= kSlotCap)
            continue;
        void* hook = hook_for(api);
        void** place = reinterpret_cast<void**>(&iat->u1.Function);
        void* current = *place;
        if (current == nullptr || current == hook)
            continue;
        bool known = false;
        for (int i = 0; i < g_slot_count; ++i) {
            if (g_slots[static_cast<size_t>(i)].place == place) {
                known = true;
                break;
            }
        }
        if (known)
            continue;
        const int index = static_cast<int>(api);
        const bool marked_exe = g_orig_from_exe[static_cast<size_t>(index)];
        remember_orig(api, current, from_exe);
        if (!write_slot(place, hook, current)) {
            if (from_exe && !marked_exe)
                g_orig_from_exe[static_cast<size_t>(index)] = false;
            continue;
        }
        g_slots[static_cast<size_t>(g_slot_count++)] = Slot{place, current, hook};
        if (api == Api::Async)
            g_async_hooked = true;
    }
}

bool rva_in_image(const IMAGE_NT_HEADERS* nt, DWORD rva) noexcept
{
    return rva != 0u && rva < nt->OptionalHeader.SizeOfImage;
}

void patch_imports(uint8_t* base, const IMAGE_NT_HEADERS* nt, bool from_exe) noexcept
{
    const auto& dir = nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];
    if (!rva_in_image(nt, dir.VirtualAddress))
        return;
    auto* desc = reinterpret_cast<IMAGE_IMPORT_DESCRIPTOR*>(base + dir.VirtualAddress);
    for (int n = 0; n < kThunkCap && desc->Name != 0u; ++n, ++desc) {
        if (!rva_in_image(nt, desc->OriginalFirstThunk) || !rva_in_image(nt, desc->FirstThunk))
            continue;
        auto* names = reinterpret_cast<const IMAGE_THUNK_DATA*>(base + desc->OriginalFirstThunk);
        auto* iat = reinterpret_cast<IMAGE_THUNK_DATA*>(base + desc->FirstThunk);
        patch_thunks(base, nt->OptionalHeader.SizeOfImage, names, iat, from_exe);
    }
}

void patch_delay(uint8_t* base, const IMAGE_NT_HEADERS* nt, bool from_exe) noexcept
{
    const auto& dir = nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT];
    if (!rva_in_image(nt, dir.VirtualAddress))
        return;
    auto* desc = reinterpret_cast<IMAGE_DELAYLOAD_DESCRIPTOR*>(base + dir.VirtualAddress);
    for (int n = 0; n < kThunkCap; ++n, ++desc) {
        if (desc->DllNameRVA == 0u && desc->ImportAddressTableRVA == 0u && desc->ImportNameTableRVA == 0u)
            break;
        if ((desc->Attributes.AllAttributes & 1u) == 0u)
            continue;
        if (!rva_in_image(nt, desc->ImportNameTableRVA) || !rva_in_image(nt, desc->ImportAddressTableRVA))
            continue;
        auto* names = reinterpret_cast<const IMAGE_THUNK_DATA*>(base + desc->ImportNameTableRVA);
        auto* iat = reinterpret_cast<IMAGE_THUNK_DATA*>(base + desc->ImportAddressTableRVA);
        patch_thunks(base, nt->OptionalHeader.SizeOfImage, names, iat, from_exe);
    }
}

void patch_module(HMODULE module, bool from_exe) noexcept
{
    if (module == nullptr)
        return;
    auto* base = reinterpret_cast<uint8_t*>(module);
    const auto* dos = reinterpret_cast<const IMAGE_DOS_HEADER*>(base);
    if (dos->e_magic != IMAGE_DOS_SIGNATURE)
        return;
    if (dos->e_lfanew < static_cast<LONG>(sizeof(IMAGE_DOS_HEADER)) || dos->e_lfanew > 0x1000000)
        return;
    const auto* nt = reinterpret_cast<const IMAGE_NT_HEADERS*>(base + dos->e_lfanew);
    if (nt->Signature != IMAGE_NT_SIGNATURE)
        return;
    patch_imports(base, nt, from_exe);
    patch_delay(base, nt, from_exe);
}

void scan_runners() noexcept
{
    // Only the host executable polls keyboard input for the title (VODKA's
    // larp-hle GameInput/MnK paths, and the equivalents in the other runners).
    // Every other loaded non-system DLL can be a native mod (VODKA loads
    // mods/ .dll files with LoadLibrary beside mods/ .asi files), an input proxy, or a
    // graphics wrapper; patching their imports would replace their own key
    // reads and can chain their "hide from the game" hooks back into the mod
    // itself. Leave all other modules on user32.dll.
    const HMODULE main = GetModuleHandleW(nullptr);
    if (main != nullptr && main != g_self)
        patch_module(main, true);
}

void scan_if_due() noexcept
{
    if (g_hide.load(std::memory_order_acquire) == nullptr)
        return;
    // A runner may have no async-key import. Never rescan its entire import
    // table on every blockGameKey call in that case.
    if (g_passes >= 2)
        return;
    scan_runners();
    if (g_passes < 2)
        ++g_passes;
}

} // namespace

bool install_game_keyboard_block(VhGameKeyHideFn hide, VhGameKeyboardBlankFn blank) noexcept
{
    if (g_self == nullptr) {
        (void)GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                                     GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                                 reinterpret_cast<LPCWSTR>(&install_game_keyboard_block), &g_self);
    }
    std::scoped_lock lock(g_mu);
    g_hide.store(hide, std::memory_order_release);
    g_blank.store(blank, std::memory_order_release);
    scan_if_due();
    return g_async_hooked;
}

bool refresh_game_keyboard_block() noexcept
{
    std::scoped_lock lock(g_mu);
    scan_if_due();
    return g_async_hooked;
}

void uninstall_game_keyboard_block() noexcept
{
    std::scoped_lock lock(g_mu);
    g_hide.store(nullptr, std::memory_order_release);
    g_blank.store(nullptr, std::memory_order_release);
    for (int i = 0; i < g_slot_count; ++i) {
        Slot& slot = g_slots[static_cast<size_t>(i)];
        if (slot.place == nullptr || slot.original == nullptr)
            continue;
        DWORD old = 0;
        if (!VirtualProtect(slot.place, sizeof(void*), PAGE_READWRITE, &old))
            continue;
        if (*slot.place == slot.hook)
            *slot.place = slot.original;
        DWORD ignored = 0;
        (void)VirtualProtect(slot.place, sizeof(void*), old, &ignored);
        slot = {};
    }
    g_slot_count = 0;
    g_passes = 0;
    g_async_hooked = false;
    g_orig_from_exe.fill(false);
}

} // namespace vise::compat
