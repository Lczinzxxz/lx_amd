#pragma once

// Reads the title's own GameInput device snapshot.
//
// The title imports `GameInput.dll` ordinal 1 (`GameInputCreate`). A runner that
// rebuilds the title's import table (such as Larp More Better 0.9.1) can bind the
// same slot to `GameInputCreate` on its own `larp_hal.dll` instead. VODKA's
// larp-hle binds that slot to its in-process bridge, which joins every pad the
// runner feeds the title: XInput, SDL, and the native PlayStation HID path that
// owns DualSense adaptive triggers. Reading this snapshot therefore works for
// controllers no XInput/SDL query can see, without taking the pad away from the
// runner.
//
// `read_game_input_pad()` is non-blocking (< 1 us): a lazy background worker
// thread owns COM initialization, `GameInputCreate`, `GetCurrentReading()`,
// and interface release, publishing the latest pad state via a lock-free
// double-buffered snapshot. The worker auto-pauses when idle and stops cleanly
// on `release_game_input_runtime()`.

#include <atomic>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <string_view>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#  define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#  define NOMINMAX
#endif
#include <windows.h>
#endif

namespace vise::core {

// vise.ini `game_input_fallback`.
//   automatic: read the title GameInput snapshot when SDL3 and XInput have no
//     pad, unless native_input.dll (JF Native Keyboard and Mouse) is loaded or
//     owns GameInputCreate. That module delivers a virtual pad through
//     GameInput; a second GetCurrentReading steals those presses.
//   on: always read, even when native_input.dll is loaded.
//   off: never call GameInputCreate or GetCurrentReading.
enum class GameInputFallbackMode : std::uint8_t {
    automatic = 0,
    on = 1,
    off = 2,
};

// One slot per module. vise_core.dll and vise-luau.asi each compile this
// header, so the atomic is not process-wide. core pins the vise.ini value.
// A module that has not pinned adopts core's export on each read.
struct GameInputFallbackSlot {
    std::atomic<std::uint8_t> mode{static_cast<std::uint8_t>(GameInputFallbackMode::automatic)};
    std::atomic<std::uint8_t> pinned{0};
};

inline GameInputFallbackSlot& game_input_fallback_slot() noexcept
{
    static GameInputFallbackSlot slot;
    return slot;
}

inline void set_game_input_fallback_mode(GameInputFallbackMode mode) noexcept
{
    auto& slot = game_input_fallback_slot();
    slot.mode.store(static_cast<std::uint8_t>(mode), std::memory_order_release);
    slot.pinned.store(1u, std::memory_order_release);
}

[[nodiscard]] inline GameInputFallbackMode game_input_fallback_mode() noexcept
{
    return static_cast<GameInputFallbackMode>(
        game_input_fallback_slot().mode.load(std::memory_order_acquire));
}

using GameInputNativeInputProbe = bool (*)() noexcept;

inline std::atomic<GameInputNativeInputProbe>& game_input_native_input_probe() noexcept
{
    static std::atomic<GameInputNativeInputProbe> probe{nullptr};
    return probe;
}

inline void set_game_input_native_input_probe_for_tests(GameInputNativeInputProbe probe) noexcept
{
    game_input_native_input_probe().store(probe, std::memory_order_release);
}

inline constexpr uint64_t kGameInputRetryBackoffMs = 500u;
inline constexpr uint64_t kGameInputPollIntervalMs = 4u;
inline constexpr uint64_t kGameInputSnapshotStaleMs = 250u;
inline constexpr uint64_t kGameInputIdlePauseMs = 2000u;

// Documented GameInputGamepadState (28 bytes).
struct GameInputPadState {
    bool connected = false;
    uint32_t buttons = 0u; // GameInputGamepadButtons bits (A=0x4, B=0x8, DPadUp=0x40, ...)
    float left_trigger = 0.0f;  // 0..1
    float right_trigger = 0.0f; // 0..1
    float left_x = 0.0f;        // -1..1, right positive
    float left_y = 0.0f;        // -1..1, up positive
    float right_x = 0.0f;       // -1..1, right positive
    float right_y = 0.0f;       // -1..1, up positive
};

using GameInputClockFn = uint64_t (*)() noexcept;

inline std::atomic<GameInputClockFn>& game_input_clock_override() noexcept
{
    static std::atomic<GameInputClockFn> clock_fn{nullptr};
    return clock_fn;
}

inline void set_game_input_clock_for_tests(GameInputClockFn fn) noexcept
{
    game_input_clock_override().store(fn, std::memory_order_release);
}

[[nodiscard]] constexpr bool game_input_fallback_should_query(GameInputFallbackMode mode,
                                                             bool native_input_blocks) noexcept
{
    if (mode == GameInputFallbackMode::off)
        return false;
    if (mode == GameInputFallbackMode::on)
        return true;
    return !native_input_blocks;
}

[[nodiscard]] constexpr const char* game_input_fallback_mode_name(GameInputFallbackMode mode) noexcept
{
    if (mode == GameInputFallbackMode::on)
        return "on";
    if (mode == GameInputFallbackMode::off)
        return "off";
    return "auto";
}

[[nodiscard]] constexpr const char* game_input_fallback_native_input_notice() noexcept
{
    return "GameInput fallback skipped: native_input.dll (JF Native Keyboard and Mouse) is loaded. "
           "An extra GetCurrentReading steals its virtual pad (prompt presses, safe cracking, bag "
           "stowing) and can page the phone with Ctrl/Shift. Set game_input_fallback = on in "
           "vise.ini to force the fallback.";
}

[[nodiscard]] constexpr unsigned char game_input_ascii_lower(unsigned char c) noexcept
{
    if (c >= static_cast<unsigned char>('A') && c <= static_cast<unsigned char>('Z'))
        return static_cast<unsigned char>(c - static_cast<unsigned char>('A') +
                                           static_cast<unsigned char>('a'));
    return c;
}

[[nodiscard]] constexpr bool game_input_ascii_ieq(std::string_view a, std::string_view b) noexcept
{
    if (a.size() != b.size())
        return false;
    for (std::size_t i = 0u; i < a.size(); ++i) {
        if (game_input_ascii_lower(static_cast<unsigned char>(a[i])) !=
            game_input_ascii_lower(static_cast<unsigned char>(b[i])))
            return false;
    }
    return true;
}

// Accepts auto/automatic, on/true/yes/1, off/false/no/0. On failure `out` is unchanged.
[[nodiscard]] constexpr bool game_input_fallback_from_text(std::string_view text,
                                                          GameInputFallbackMode& out) noexcept
{
    while (!text.empty() && (text.front() == ' ' || text.front() == '\t'))
        text.remove_prefix(1u);
    while (!text.empty() &&
           (text.back() == ' ' || text.back() == '\t' || text.back() == '\r'))
        text.remove_suffix(1u);
    if (game_input_ascii_ieq(text, "auto") || game_input_ascii_ieq(text, "automatic")) {
        out = GameInputFallbackMode::automatic;
        return true;
    }
    if (game_input_ascii_ieq(text, "on") || game_input_ascii_ieq(text, "true") ||
        game_input_ascii_ieq(text, "yes") || game_input_ascii_ieq(text, "1")) {
        out = GameInputFallbackMode::on;
        return true;
    }
    if (game_input_ascii_ieq(text, "off") || game_input_ascii_ieq(text, "false") ||
        game_input_ascii_ieq(text, "no") || game_input_ascii_ieq(text, "0")) {
        out = GameInputFallbackMode::off;
        return true;
    }
    return false;
}

inline void adopt_game_input_fallback_from_core() noexcept
{
    if (game_input_fallback_slot().pinned.load(std::memory_order_acquire) != 0u)
        return;
#ifdef _WIN32
    using ModeFn = int(__cdecl*)();
    static std::atomic<ModeFn> cached{nullptr};
    ModeFn fn = cached.load(std::memory_order_acquire);
    if (fn == nullptr) {
        if (HMODULE core = ::GetModuleHandleW(L"vise_core.dll"))
            fn = reinterpret_cast<ModeFn>(::GetProcAddress(core, "vise_core_game_input_fallback_mode"));
        if (fn != nullptr)
            cached.store(fn, std::memory_order_release);
    }
    if (fn != nullptr) {
        const int mode = fn();
        if (mode >= 0 && mode <= 2)
            game_input_fallback_slot().mode.store(static_cast<std::uint8_t>(mode),
                                                  std::memory_order_release);
    }
#endif
}

inline void note_game_input_fallback_suppressed() noexcept
{
#ifdef _WIN32
    using NoteFn = void(__cdecl*)();
    static std::atomic<NoteFn> cached{nullptr};
    NoteFn fn = cached.load(std::memory_order_acquire);
    if (fn == nullptr) {
        if (HMODULE core = ::GetModuleHandleW(L"vise_core.dll"))
            fn = reinterpret_cast<NoteFn>(
                ::GetProcAddress(core, "vise_core_note_game_input_fallback_suppressed"));
        if (fn != nullptr)
            cached.store(fn, std::memory_order_release);
    }
    if (fn != nullptr) {
        fn();
        return;
    }
#endif
    static std::atomic<std::uint8_t> once{0};
    if (once.exchange(1u, std::memory_order_acq_rel) != 0u)
        return;
}

#ifdef _WIN32

namespace game_input_detail {

inline std::atomic<uint64_t>& virtual_query_counter() noexcept
{
    static std::atomic<uint64_t> count{0u};
    return count;
}

inline std::atomic<void*>& test_create_fn_slot() noexcept
{
    static std::atomic<void*> fn{nullptr};
    return fn;
}

inline std::atomic<void*>& cached_create_fn_slot() noexcept
{
    static std::atomic<void*> fn{nullptr};
    return fn;
}

inline std::atomic<void*>& cached_input_object_slot() noexcept
{
    static std::atomic<void*> obj{nullptr};
    return obj;
}

inline uint64_t monotonic_ms() noexcept
{
    if (const GameInputClockFn override_fn =
            game_input_clock_override().load(std::memory_order_acquire))
        return override_fn();
    return ::GetTickCount64();
}

inline bool rva_in_image(uint32_t rva, uint64_t size) noexcept
{
    return rva != 0u && static_cast<uint64_t>(rva) < size;
}

inline bool readable_memory(const void* address, size_t bytes) noexcept
{
    if (address == nullptr || bytes == 0u)
        return false;
    virtual_query_counter().fetch_add(1u, std::memory_order_relaxed);
    MEMORY_BASIC_INFORMATION info{};
    if (VirtualQuery(address, &info, sizeof(info)) == 0u)
        return false;
    if (info.State != MEM_COMMIT || (info.Protect & (PAGE_NOACCESS | PAGE_GUARD)) != 0u)
        return false;
    const uintptr_t start = reinterpret_cast<uintptr_t>(info.BaseAddress);
    const uintptr_t end = start + info.RegionSize;
    const uintptr_t at = reinterpret_cast<uintptr_t>(address);
    return at >= start && at < end && end - at >= bytes;
}

inline void* read_pointer(const void* address) noexcept
{
    if (!readable_memory(address, sizeof(void*)))
        return nullptr;
    void* value = nullptr;
    std::memcpy(&value, address, sizeof(value));
    return value;
}

inline void* read_vtable_slot(void** vtable, size_t slot) noexcept
{
    if (vtable == nullptr || slot > 0x1000u)
        return nullptr;
    return read_pointer(reinterpret_cast<const uint8_t*>(vtable) + slot * sizeof(void*));
}

inline bool executable_memory(const void* address) noexcept
{
    if (address == nullptr)
        return false;
    virtual_query_counter().fetch_add(1u, std::memory_order_relaxed);
    MEMORY_BASIC_INFORMATION info{};
    if (VirtualQuery(address, &info, sizeof(info)) == 0u)
        return false;
    if (info.State != MEM_COMMIT || (info.Protect & (PAGE_NOACCESS | PAGE_GUARD)) != 0u)
        return false;
    constexpr DWORD execute =
        PAGE_EXECUTE | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    return (info.Protect & execute) != 0u;
}

inline bool region_readable(const uint8_t* base, uint64_t size, uint64_t offset,
                            uint64_t bytes) noexcept
{
    return base != nullptr && offset <= size && bytes <= size - offset &&
           readable_memory(base + offset, static_cast<size_t>(bytes));
}

inline bool ascii_name_equals(const uint8_t* base, uint64_t size, uint32_t rva,
                              const char* expected) noexcept
{
    if (!rva_in_image(rva, size) || expected == nullptr)
        return false;
    const uint8_t* text = base + rva;
    const size_t limit = static_cast<size_t>(
        (size - static_cast<uint64_t>(rva)) < 128u ? (size - static_cast<uint64_t>(rva)) : 128u);
    size_t i = 0u;
    for (; i < limit; ++i) {
        unsigned char a = text[i];
        unsigned char b = static_cast<unsigned char>(expected[i]);
        if (b == 0u)
            return a == 0u;
        if (a >= 'A' && a <= 'Z')
            a = static_cast<unsigned char>(a - 'A' + 'a');
        if (b >= 'A' && b <= 'Z')
            b = static_cast<unsigned char>(b - 'A' + 'a');
        if (a != b)
            return false;
    }
    return false;
}

inline bool plausible_descriptor(const uint8_t* base, uint64_t size,
                                 const IMAGE_IMPORT_DESCRIPTOR& desc) noexcept
{
    return rva_in_image(desc.Name, size) && rva_in_image(desc.OriginalFirstThunk, size) &&
           rva_in_image(desc.FirstThunk, size) &&
           region_readable(base, size, desc.OriginalFirstThunk, sizeof(IMAGE_THUNK_DATA64)) &&
           region_readable(base, size, desc.FirstThunk, sizeof(IMAGE_THUNK_DATA64));
}

inline bool descriptor_is_game_input(const uint8_t* base, uint64_t size,
                                     const IMAGE_IMPORT_DESCRIPTOR& desc) noexcept
{
    return ascii_name_equals(base, size, desc.Name, "GameInput.dll");
}

inline bool descriptor_is_larp_hal(const uint8_t* base, uint64_t size,
                                   const IMAGE_IMPORT_DESCRIPTOR& desc) noexcept
{
    return ascii_name_equals(base, size, desc.Name, "larp_hal.dll");
}

inline void* bound_game_input_create(const uint8_t* base, uint64_t size,
                                     const IMAGE_IMPORT_DESCRIPTOR& desc,
                                     bool by_ordinal) noexcept
{
    const uint64_t names_rva = desc.OriginalFirstThunk;
    const uint64_t iat_rva = desc.FirstThunk;
    constexpr uint32_t max_thunks = 4096u;
    for (uint32_t i = 0u; i < max_thunks; ++i) {
        const uint64_t names_off = names_rva + static_cast<uint64_t>(i) * sizeof(IMAGE_THUNK_DATA64);
        const uint64_t iat_off = iat_rva + static_cast<uint64_t>(i) * sizeof(IMAGE_THUNK_DATA64);
        if (names_off > size || sizeof(IMAGE_THUNK_DATA64) > size - names_off ||
            iat_off > size || sizeof(IMAGE_THUNK_DATA64) > size - iat_off)
            return nullptr;
        IMAGE_THUNK_DATA64 thunk{};
        IMAGE_THUNK_DATA64 slot{};
        std::memcpy(&thunk, base + names_off, sizeof(thunk));
        std::memcpy(&slot, base + iat_off, sizeof(slot));
        if (thunk.u1.AddressOfData == 0u)
            return nullptr;
        const uint64_t address = thunk.u1.AddressOfData;
        bool matches = false;
        if (IMAGE_SNAP_BY_ORDINAL64(address)) {
            matches = by_ordinal && IMAGE_ORDINAL64(address) == 1u;
        } else {
            const uint64_t name_rva = address & 0x7FFFFFFFFFFFFFFFull;
            constexpr uint64_t hint = 2u;
            if (name_rva != 0u && name_rva < size && size - name_rva > hint)
                matches = ascii_name_equals(base, size, static_cast<uint32_t>(name_rva + hint),
                                            "GameInputCreate");
        }
        if (!matches)
            continue;
        void* const bound = reinterpret_cast<void*>(static_cast<uintptr_t>(slot.u1.Function));
        return executable_memory(bound) ? bound : nullptr;
    }
    return nullptr;
}

inline void* find_game_input_create(uint64_t image_base) noexcept
{
    if (image_base == 0u)
        return nullptr;
    const auto* base = reinterpret_cast<const uint8_t*>(static_cast<uintptr_t>(image_base));
    if (!readable_memory(base, sizeof(IMAGE_DOS_HEADER)))
        return nullptr;
    IMAGE_DOS_HEADER dos{};
    std::memcpy(&dos, base, sizeof(dos));
    if (dos.e_magic != IMAGE_DOS_SIGNATURE || dos.e_lfanew < static_cast<LONG>(sizeof(dos)) ||
        dos.e_lfanew > 0x1000000)
        return nullptr;
    const uint64_t pe_off = static_cast<uint64_t>(static_cast<uint32_t>(dos.e_lfanew));
    if (!region_readable(base, pe_off + sizeof(IMAGE_NT_HEADERS64), pe_off,
                         sizeof(IMAGE_NT_HEADERS64)))
        return nullptr;
    IMAGE_NT_HEADERS64 nt{};
    std::memcpy(&nt, base + pe_off, sizeof(nt));
    if (nt.Signature != IMAGE_NT_SIGNATURE ||
        nt.OptionalHeader.Magic != IMAGE_NT_OPTIONAL_HDR64_MAGIC)
        return nullptr;
    const uint64_t size = nt.OptionalHeader.SizeOfImage;
    if (size < pe_off + sizeof(IMAGE_NT_HEADERS64))
        return nullptr;
    const auto& dir = nt.OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];
    if (!rva_in_image(dir.VirtualAddress, size))
        return nullptr;
    const auto* first = reinterpret_cast<const IMAGE_IMPORT_DESCRIPTOR*>(
        base + static_cast<uint64_t>(dir.VirtualAddress));
    if (!readable_memory(first, sizeof(IMAGE_IMPORT_DESCRIPTOR)))
        return nullptr;
    IMAGE_IMPORT_DESCRIPTOR head{};
    std::memcpy(&head, first, sizeof(head));
    constexpr int max_descriptors = 1024;
    // A converted title can have multiple larp_hal.dll descriptors; GameInput.dll wins over them.
    void* from_hal = nullptr;
    if (head.Name != 0u) {
        for (int i = 0; i < max_descriptors; ++i) {
            const uint64_t off = static_cast<uint64_t>(dir.VirtualAddress) +
                                 static_cast<uint64_t>(i) * sizeof(IMAGE_IMPORT_DESCRIPTOR);
            if (!region_readable(base, size, off, sizeof(IMAGE_IMPORT_DESCRIPTOR)))
                break;
            IMAGE_IMPORT_DESCRIPTOR desc{};
            std::memcpy(&desc, base + off, sizeof(desc));
            if (!plausible_descriptor(base, size, desc))
                break;
            if (descriptor_is_game_input(base, size, desc))
                return bound_game_input_create(base, size, desc, true);
            if (from_hal == nullptr && descriptor_is_larp_hal(base, size, desc))
                from_hal = bound_game_input_create(base, size, desc, false);
        }
        return from_hal;
    }
    // A runtimes that maps the title itself moves the import directory to the
    // table's empty terminator (larp-loader): walk the descriptors before it.
    for (int i = 1; i <= max_descriptors; ++i) {
        const uint64_t offset = static_cast<uint64_t>(dir.VirtualAddress);
        const uint64_t step = static_cast<uint64_t>(i) * sizeof(IMAGE_IMPORT_DESCRIPTOR);
        if (step > offset)
            break;
        const uint64_t off = offset - step;
        if (!region_readable(base, size, off, sizeof(IMAGE_IMPORT_DESCRIPTOR)))
            break;
        IMAGE_IMPORT_DESCRIPTOR desc{};
        std::memcpy(&desc, base + off, sizeof(desc));
        if (!plausible_descriptor(base, size, desc))
            break;
        if (descriptor_is_game_input(base, size, desc))
            return bound_game_input_create(base, size, desc, true);
        if (from_hal == nullptr && descriptor_is_larp_hal(base, size, desc))
            from_hal = bound_game_input_create(base, size, desc, false);
    }
    return from_hal;
}

inline void* game_input_create_fn(uint64_t image_base) noexcept
{
    if (void* const injected = test_create_fn_slot().load(std::memory_order_acquire))
        return injected;
    auto& cached = cached_create_fn_slot();
    void* fn = cached.load(std::memory_order_acquire);
    if (fn != nullptr)
        return fn;
    void* const found = find_game_input_create(image_base);
    if (found != nullptr)
        cached.store(found, std::memory_order_release);
    return found;
}

inline void release_unknown(void* object) noexcept
{
    if (object == nullptr)
        return;
    void** const vtable = static_cast<void**>(read_pointer(object));
    void* const release_slot = read_vtable_slot(vtable, 2u);
    if (release_slot == nullptr || !executable_memory(release_slot))
        return;
    using ReleaseFn = uint32_t(WINAPI*)(void*);
    reinterpret_cast<ReleaseFn>(release_slot)(object);
}

inline bool path_basename_is_native_input(const wchar_t* path) noexcept
{
    if (path == nullptr || path[0] == L'\0')
        return false;
    const wchar_t* base = path;
    for (const wchar_t* cursor = path; *cursor != L'\0'; ++cursor) {
        if (*cursor == L'\\' || *cursor == L'/')
            base = cursor + 1;
    }
    return ::_wcsicmp(base, L"native_input.dll") == 0;
}

inline bool create_fn_owned_by_native_input(void* create_fn) noexcept
{
    if (create_fn == nullptr)
        return false;
    HMODULE owner = nullptr;
    if (::GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                                 GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                             reinterpret_cast<LPCWSTR>(create_fn), &owner) == 0 ||
        owner == nullptr)
        return false;
    wchar_t path[4096]{};
    const DWORD copied = ::GetModuleFileNameW(owner, path, 4096u);
    if (copied == 0u || copied >= 4096u)
        return false;
    return path_basename_is_native_input(path);
}

inline void* input_object(uint64_t image_base) noexcept
{
    auto& cached = cached_input_object_slot();
    void* object = cached.load(std::memory_order_acquire);
    if (object != nullptr)
        return object;
    void* const create_addr = game_input_create_fn(image_base);
    if (create_addr == nullptr)
        return nullptr;
    using CreateFn = int32_t(WINAPI*)(void**);
    const auto create = reinterpret_cast<CreateFn>(create_addr);
    void* made = nullptr;
    const int32_t created = create(&made);
    if (created < 0 || made == nullptr) {
        if (made != nullptr)
            release_unknown(made);
        return nullptr;
    }
    if (!readable_memory(made, sizeof(void*)))
        return nullptr;
    void* expected = nullptr;
    if (!cached.compare_exchange_strong(expected, made, std::memory_order_acq_rel)) {
        release_unknown(made);
        return expected;
    }
    return made;
}

inline uint32_t float_to_bits(float value) noexcept
{
    uint32_t bits = 0u;
    std::memcpy(&bits, &value, sizeof(bits));
    return bits;
}

inline float bits_to_float(uint32_t bits) noexcept
{
    float value = 0.0f;
    std::memcpy(&value, &bits, sizeof(value));
    return value;
}

inline bool dll_shutdown_in_progress() noexcept
{
    using RtlShutdownFn = unsigned char(WINAPI*)();
    static std::atomic<uintptr_t> cached{0u}; // 0 unknown, 1 unavailable, else fn ptr
    uintptr_t raw = cached.load(std::memory_order_acquire);
    if (raw == 0u) {
        uintptr_t found = 1u;
        if (const HMODULE ntdll = ::GetModuleHandleW(L"ntdll.dll")) {
            if (void* const proc = reinterpret_cast<void*>(
                    ::GetProcAddress(ntdll, "RtlDllShutdownInProgress")))
                found = reinterpret_cast<uintptr_t>(proc);
        }
        cached.store(found, std::memory_order_release);
        raw = found;
    }
    if (raw <= 1u)
        return false;
    return reinterpret_cast<RtlShutdownFn>(raw)() != 0u;
}

inline bool current_module_is_exe() noexcept
{
    static const int module_anchor = 0;
    HMODULE self_mod = nullptr;
    if (::GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                                 GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                             reinterpret_cast<LPCWSTR>(&module_anchor), &self_mod) == 0 ||
        self_mod == nullptr)
        return false;
    return self_mod == ::GetModuleHandleW(nullptr);
}

struct WorkerComGuard {
    using CoInitExFn = int32_t(WINAPI*)(void*, uint32_t);
    using CoUninitFn = void(WINAPI*)();

    HMODULE ole32 = nullptr;
    CoUninitFn uninit = nullptr;
    bool initialized = false;

    WorkerComGuard() noexcept
    {
        ole32 = ::LoadLibraryExW(L"ole32.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (ole32 == nullptr)
            return;
        const auto init_fn = reinterpret_cast<CoInitExFn>(
            reinterpret_cast<void*>(::GetProcAddress(ole32, "CoInitializeEx")));
        uninit = reinterpret_cast<CoUninitFn>(
            reinterpret_cast<void*>(::GetProcAddress(ole32, "CoUninitialize")));
        if (init_fn != nullptr) {
            constexpr uint32_t coinit_multithreaded = 0x0u; // COINIT_MULTITHREADED
            const int32_t hr = init_fn(nullptr, coinit_multithreaded);
            if (hr == 0 || hr == 1) // S_OK or S_FALSE both require CoUninitialize
                initialized = true;
        }
    }

    ~WorkerComGuard() noexcept
    {
        if (initialized && uninit != nullptr)
            uninit();
        if (ole32 != nullptr)
            ::FreeLibrary(ole32);
    }
};

struct AtomicPadSnapshotSlot {
    std::atomic<uint64_t> seq{0u}; // even = stable, odd = write in progress
    std::atomic<uint64_t> epoch{0u};
    std::atomic<uint64_t> updated_ms{0u};
    std::atomic<uint8_t> connected{0u};
    std::atomic<uint32_t> buttons{0u};
    std::atomic<uint32_t> left_trigger_bits{0u};
    std::atomic<uint32_t> right_trigger_bits{0u};
    std::atomic<uint32_t> left_x_bits{0u};
    std::atomic<uint32_t> left_y_bits{0u};
    std::atomic<uint32_t> right_x_bits{0u};
    std::atomic<uint32_t> right_y_bits{0u};
};

struct DoubleBufferedPadSnapshot {
    AtomicPadSnapshotSlot slots[2]{};
    std::atomic<uint32_t> active_index{0u};
    std::atomic<uint64_t> latest_epoch{0u};

    // Single writer (worker thread).
    void publish(const GameInputPadState& state, uint64_t updated_ms) noexcept
    {
        const uint32_t current = active_index.load(std::memory_order_relaxed);
        const uint32_t next = current ^ 1u;
        auto& slot = slots[next];

        const uint64_t s = slot.seq.load(std::memory_order_relaxed);
        slot.seq.store(s + 1u, std::memory_order_relaxed);
        std::atomic_thread_fence(std::memory_order_release);

        const uint64_t next_epoch = latest_epoch.load(std::memory_order_relaxed) + 1u;
        slot.epoch.store(next_epoch, std::memory_order_relaxed);
        slot.updated_ms.store(updated_ms, std::memory_order_relaxed);
        slot.connected.store(state.connected ? 1u : 0u, std::memory_order_relaxed);
        slot.buttons.store(state.buttons, std::memory_order_relaxed);
        slot.left_trigger_bits.store(float_to_bits(state.left_trigger), std::memory_order_relaxed);
        slot.right_trigger_bits.store(float_to_bits(state.right_trigger),
                                      std::memory_order_relaxed);
        slot.left_x_bits.store(float_to_bits(state.left_x), std::memory_order_relaxed);
        slot.left_y_bits.store(float_to_bits(state.left_y), std::memory_order_relaxed);
        slot.right_x_bits.store(float_to_bits(state.right_x), std::memory_order_relaxed);
        slot.right_y_bits.store(float_to_bits(state.right_y), std::memory_order_relaxed);

        slot.seq.store(s + 2u, std::memory_order_release);
        latest_epoch.store(next_epoch, std::memory_order_release);
        active_index.store(next, std::memory_order_release);
    }

    // Bounded wait-free reader (script thread).
    bool read(GameInputPadState& out, uint64_t& out_updated_ms, uint64_t& out_epoch) const noexcept
    {
        for (int attempt = 0; attempt < 4; ++attempt) {
            const uint32_t idx = active_index.load(std::memory_order_acquire);
            const auto& slot = slots[idx & 1u];
            const uint64_t s1 = slot.seq.load(std::memory_order_acquire);
            if ((s1 & 1u) != 0u)
                continue;

            const uint64_t ep = slot.epoch.load(std::memory_order_relaxed);
            const uint64_t ts = slot.updated_ms.load(std::memory_order_relaxed);
            const uint8_t conn = slot.connected.load(std::memory_order_relaxed);
            const uint32_t btns = slot.buttons.load(std::memory_order_relaxed);
            const uint32_t lt = slot.left_trigger_bits.load(std::memory_order_relaxed);
            const uint32_t rt = slot.right_trigger_bits.load(std::memory_order_relaxed);
            const uint32_t lx = slot.left_x_bits.load(std::memory_order_relaxed);
            const uint32_t ly = slot.left_y_bits.load(std::memory_order_relaxed);
            const uint32_t rx = slot.right_x_bits.load(std::memory_order_relaxed);
            const uint32_t ry = slot.right_y_bits.load(std::memory_order_relaxed);

            std::atomic_thread_fence(std::memory_order_acquire);
            const uint64_t s2 = slot.seq.load(std::memory_order_relaxed);
            if (s1 == s2) {
                out.connected = (conn != 0u);
                out.buttons = btns;
                out.left_trigger = bits_to_float(lt);
                out.right_trigger = bits_to_float(rt);
                out.left_x = bits_to_float(lx);
                out.left_y = bits_to_float(ly);
                out.right_x = bits_to_float(rx);
                out.right_y = bits_to_float(ry);
                out_updated_ms = ts;
                out_epoch = ep;
                return true;
            }
        }
        return false;
    }

    void clear_when_stopped() noexcept
    {
        for (auto& slot : slots) {
            slot.seq.store(0u, std::memory_order_relaxed);
            slot.epoch.store(0u, std::memory_order_relaxed);
            slot.updated_ms.store(0u, std::memory_order_relaxed);
            slot.connected.store(0u, std::memory_order_relaxed);
            slot.buttons.store(0u, std::memory_order_relaxed);
            slot.left_trigger_bits.store(0u, std::memory_order_relaxed);
            slot.right_trigger_bits.store(0u, std::memory_order_relaxed);
            slot.left_x_bits.store(0u, std::memory_order_relaxed);
            slot.left_y_bits.store(0u, std::memory_order_relaxed);
            slot.right_x_bits.store(0u, std::memory_order_relaxed);
            slot.right_y_bits.store(0u, std::memory_order_relaxed);
        }
        active_index.store(0u, std::memory_order_release);
        latest_epoch.store(0u, std::memory_order_release);
    }
};

struct ValidatedInputVtable {
    void* object = nullptr;
    void** vtable = nullptr;
    void* current_slot = nullptr;
};

struct ValidatedReadingVtable {
    void** vtable = nullptr;
    void* release_slot = nullptr;
    void* get_device_slot = nullptr;
    void* gamepad_slot = nullptr;
};

struct WorkerOnlyState {
    uint64_t image_base = 0u;
    void* device = nullptr;
    ValidatedInputVtable input_vt{};
    ValidatedReadingVtable reading_vt{};
    uint64_t next_retry_ms = 0u;
    bool backoff_active = false;
};

struct GameInputRuntime {
    SRWLOCK lifecycle_lock = SRWLOCK_INIT;
    HANDLE wake_event = nullptr;
    HANDLE worker_thread = nullptr;

    std::atomic<DWORD> worker_tid{0u};
    std::atomic<uint8_t> worker_started{0u};
    std::atomic<uint8_t> worker_running{0u};
    std::atomic<uint8_t> worker_paused{0u};
    std::atomic<uint8_t> stop_requested{0u};

    std::atomic<uint64_t> active_image_base{0u};
    std::atomic<uint64_t> last_caller_ms{0u};
    std::atomic<uint8_t> demand_active{0u};
    std::atomic<uint64_t> next_retry_ms_atomic{0u};
    std::atomic<uint64_t> min_valid_epoch{0u};
    std::atomic<uint64_t> poll_count{0u};

    // native_input.dll detection state: 0 unknown, 1 absent, 2 present.
    std::atomic<uint8_t> native_input_state{0u};
    std::atomic<uint32_t> native_input_absent_polls{0u};

    DoubleBufferedPadSnapshot snapshot{};
    WorkerOnlyState worker_state{};

    ~GameInputRuntime() noexcept
    {
        if (worker_started.load(std::memory_order_acquire) == 0u && worker_thread == nullptr &&
            wake_event == nullptr)
            return;
        stop_and_release(/*from_destructor=*/true);
    }

    // Fast caller-thread check that never walks PE headers or calls VirtualQuery.
    bool fast_native_input_blocks_on_caller() noexcept
    {
        if (const GameInputNativeInputProbe probe =
                game_input_native_input_probe().load(std::memory_order_acquire))
            return probe();
        const uint8_t known = native_input_state.load(std::memory_order_acquire);
        if (known == 2u)
            return true;
        if (known == 1u)
            return false;
        if (::GetModuleHandleW(L"native_input.dll") != nullptr) {
            native_input_state.store(2u, std::memory_order_release);
            return true;
        }
        return false;
    }

    // Full check on the worker thread before GameInputCreate / GetCurrentReading.
    // Present stays cached. Absent is rechecked every 64 polls so a late load is noticed.
    bool worker_native_input_blocks(uint64_t image_base) noexcept
    {
        if (const GameInputNativeInputProbe probe =
                game_input_native_input_probe().load(std::memory_order_acquire))
            return probe();
        const uint8_t known = native_input_state.load(std::memory_order_acquire);
        if (known == 2u)
            return true;
        if (known == 1u) {
            const uint32_t poll =
                native_input_absent_polls.fetch_add(1u, std::memory_order_relaxed);
            if ((poll % 64u) != 0u)
                return false;
        }
        bool present = ::GetModuleHandleW(L"native_input.dll") != nullptr;
        if (!present) {
            if (void* const create_fn = game_input_create_fn(image_base))
                present = create_fn_owned_by_native_input(create_fn);
        }
        native_input_state.store(present ? 2u : 1u, std::memory_order_release);
        return present;
    }

    void signal_wake_event() noexcept
    {
        if (TryAcquireSRWLockShared(&lifecycle_lock) == 0)
            return;
        if (wake_event != nullptr)
            ::SetEvent(wake_event);
        ReleaseSRWLockShared(&lifecycle_lock);
    }

    void note_caller_demand(uint64_t image_base, uint64_t now_ms) noexcept
    {
        active_image_base.store(image_base, std::memory_order_release);
        last_caller_ms.store(now_ms, std::memory_order_seq_cst);
        demand_active.store(1u, std::memory_order_seq_cst);
    }

    void suppress_from_caller() noexcept
    {
        demand_active.store(0u, std::memory_order_seq_cst);
        const uint64_t cur_epoch = snapshot.latest_epoch.load(std::memory_order_acquire);
        uint64_t prev = min_valid_epoch.load(std::memory_order_relaxed);
        while (prev < cur_epoch &&
               !min_valid_epoch.compare_exchange_weak(
                   prev, cur_epoch, std::memory_order_release, std::memory_order_relaxed)) {
        }
        if (worker_started.load(std::memory_order_acquire) != 0u &&
            worker_paused.load(std::memory_order_seq_cst) == 0u) {
            signal_wake_event();
        }
    }

    [[nodiscard]] bool should_wake_worker(uint64_t now_ms) const noexcept
    {
        if (worker_paused.load(std::memory_order_seq_cst) != 0u)
            return true;
        const uint64_t retry_at = next_retry_ms_atomic.load(std::memory_order_acquire);
        return retry_at != 0u && now_ms >= retry_at;
    }

    void ensure_worker_started() noexcept
    {
        if (dll_shutdown_in_progress())
            return;
        if (TryAcquireSRWLockExclusive(&lifecycle_lock) == 0)
            return;
        if (worker_started.load(std::memory_order_acquire) == 0u && worker_thread == nullptr) {
            if (wake_event == nullptr)
                wake_event = ::CreateEventW(nullptr, FALSE, FALSE, nullptr);
            if (wake_event != nullptr) {
                stop_requested.store(0u, std::memory_order_release);
                worker_paused.store(0u, std::memory_order_release);
                next_retry_ms_atomic.store(0u, std::memory_order_release);
                worker_running.store(1u, std::memory_order_release);
                DWORD tid = 0u;
                HANDLE th = ::CreateThread(nullptr, 0u, &worker_thread_proc, this, 0u, &tid);
                if (th != nullptr) {
                    worker_tid.store(tid, std::memory_order_release);
                    worker_thread = th;
                    worker_started.store(1u, std::memory_order_release);
                } else {
                    worker_running.store(0u, std::memory_order_release);
                    ::CloseHandle(wake_event);
                    wake_event = nullptr;
                }
            }
        }
        ReleaseSRWLockExclusive(&lifecycle_lock);
    }

    [[nodiscard]] bool read_fresh_snapshot(GameInputPadState& out) const noexcept
    {
        GameInputPadState snap{};
        uint64_t updated_ms = 0u;
        uint64_t epoch = 0u;
        if (!snapshot.read(snap, updated_ms, epoch))
            return false;
        if (!snap.connected || epoch == 0u)
            return false;
        if (epoch <= min_valid_epoch.load(std::memory_order_acquire))
            return false;
        const uint64_t now_ms = monotonic_ms();
        if (now_ms > updated_ms && (now_ms - updated_ms) > kGameInputSnapshotStaleMs)
            return false;
        out = snap;
        return true;
    }

    void publish_disconnected(uint64_t now_ms) noexcept
    {
        GameInputPadState empty{};
        snapshot.publish(empty, now_ms);
    }

    void release_worker_device() noexcept
    {
        void* const held = worker_state.device;
        worker_state.device = nullptr;
        release_unknown(held);
    }

    void release_worker_com_objects() noexcept
    {
        release_worker_device();
        worker_state.input_vt = {};
        worker_state.reading_vt = {};
        void* const obj = cached_input_object_slot().exchange(nullptr, std::memory_order_acq_rel);
        release_unknown(obj);
    }

    [[nodiscard]] static bool is_idle(uint64_t now_ms, uint64_t caller_ms) noexcept
    {
        return now_ms >= caller_ms && (now_ms - caller_ms) >= kGameInputIdlePauseMs;
    }

    void worker_pause_until_woken(uint64_t now_ms) noexcept
    {
        publish_disconnected(now_ms);
        worker_state.backoff_active = false;
        worker_state.next_retry_ms = 0u;
        next_retry_ms_atomic.store(0u, std::memory_order_release);
        release_worker_device();

        // Dekker handshake: publish paused=1 before re-checking stop and caller demand
        // so no SetEvent from read_game_input_pad() or stop_and_release() can be lost.
        worker_paused.store(1u, std::memory_order_seq_cst);
        if (stop_requested.load(std::memory_order_seq_cst) != 0u) {
            worker_paused.store(0u, std::memory_order_release);
            return;
        }
        const uint8_t demand = demand_active.load(std::memory_order_seq_cst);
        const uint64_t caller_ms = last_caller_ms.load(std::memory_order_seq_cst);
        const GameInputFallbackMode mode = game_input_fallback_mode();
        if (demand != 0u && mode != GameInputFallbackMode::off &&
            !is_idle(monotonic_ms(), caller_ms)) {
            worker_paused.store(0u, std::memory_order_release);
            return;
        }

        if (wake_event != nullptr)
            ::WaitForSingleObject(wake_event, INFINITE);
        worker_paused.store(0u, std::memory_order_release);
    }

    void poll_once_on_worker(uint64_t image_base) noexcept
    {
        auto& ws = worker_state;
        if (ws.image_base != 0u && ws.image_base != image_base) {
            release_worker_com_objects();
            ws.backoff_active = false;
            ws.next_retry_ms = 0u;
            next_retry_ms_atomic.store(0u, std::memory_order_release);
            cached_create_fn_slot().store(nullptr, std::memory_order_release);
        }
        ws.image_base = image_base;

        void* const object = input_object(image_base);
        if (object == nullptr) {
            release_worker_device();
            const uint64_t after_ms = monotonic_ms();
            ws.backoff_active = true;
            ws.next_retry_ms = after_ms + kGameInputRetryBackoffMs;
            next_retry_ms_atomic.store(ws.next_retry_ms, std::memory_order_release);
            publish_disconnected(after_ms);
            return;
        }

        void** vtable = nullptr;
        if (ws.input_vt.object == object && ws.input_vt.vtable != nullptr &&
            ws.input_vt.current_slot != nullptr) {
            // Object was validated readable when cached; re-validate only if pointer or vtable changed.
            std::memcpy(&vtable, object, sizeof(vtable));
        }
        if (ws.input_vt.object != object || ws.input_vt.vtable != vtable ||
            ws.input_vt.current_slot == nullptr) {
            vtable = static_cast<void**>(read_pointer(object));
            void* const slot = read_vtable_slot(vtable, 4u);
            if (slot == nullptr || !executable_memory(slot)) {
                ws.input_vt = {};
                const uint64_t after_ms = monotonic_ms();
                ws.backoff_active = true;
                ws.next_retry_ms = after_ms + kGameInputRetryBackoffMs;
                next_retry_ms_atomic.store(ws.next_retry_ms, std::memory_order_release);
                publish_disconnected(after_ms);
                return;
            }
            ws.input_vt = {object, vtable, slot};
        }

        // First answering gamepad. A null device filter returns whichever device
        // wrote last, so a later poll can see a different pad's release.
        using CurrentReadingFn = int32_t(WINAPI*)(void*, uint32_t, const void*, void**);
        const auto current = reinterpret_cast<CurrentReadingFn>(ws.input_vt.current_slot);
        constexpr uint32_t game_input_kind_gamepad = 0x00040000u;
        void* reading = nullptr;
        const int32_t hr = current(object, game_input_kind_gamepad, ws.device, &reading);
        if (hr < 0 || reading == nullptr) {
            void* const disconnected = ws.device;
            ws.device = nullptr;
            const uint64_t after_ms = monotonic_ms();
            ws.backoff_active = true;
            ws.next_retry_ms = after_ms + kGameInputRetryBackoffMs;
            next_retry_ms_atomic.store(ws.next_retry_ms, std::memory_order_release);
            publish_disconnected(after_ms);
            if (reading != nullptr)
                release_unknown(reading);
            release_unknown(disconnected);
            return;
        }

        void** reading_vtable = nullptr;
        if (reinterpret_cast<uintptr_t>(reading) >= 0x10000u)
            std::memcpy(&reading_vtable, reading, sizeof(reading_vtable));

        if (reading_vtable == nullptr || ws.reading_vt.vtable != reading_vtable) {
            void** const verified_vt = static_cast<void**>(read_pointer(reading));
            if (verified_vt != nullptr) {
                void* const rel = read_vtable_slot(verified_vt, 2u);
                void* const dev = read_vtable_slot(verified_vt, 6u);
                void* const pad = read_vtable_slot(verified_vt, 22u);
                ws.reading_vt.vtable = verified_vt;
                ws.reading_vt.release_slot =
                    (rel != nullptr && executable_memory(rel)) ? rel : nullptr;
                ws.reading_vt.get_device_slot =
                    (dev != nullptr && executable_memory(dev)) ? dev : nullptr;
                ws.reading_vt.gamepad_slot =
                    (pad != nullptr && executable_memory(pad)) ? pad : nullptr;
                reading_vtable = verified_vt;
            } else {
                reading_vtable = nullptr;
            }
        }

        if (ws.device == nullptr && reading_vtable != nullptr &&
            ws.reading_vt.get_device_slot != nullptr) {
            using GetDeviceFn = void(WINAPI*)(void*, void**);
            void* found = nullptr;
            reinterpret_cast<GetDeviceFn>(ws.reading_vt.get_device_slot)(reading, &found);
            if (found != nullptr)
                ws.device = found;
        }

        GameInputPadState next_state{};
        bool ok = false;
        if (reading_vtable != nullptr && ws.reading_vt.gamepad_slot != nullptr) {
            struct RawGamepad {
                uint32_t buttons;
                float left_trigger;
                float right_trigger;
                float left_x;
                float left_y;
                float right_x;
                float right_y;
            };
            static_assert(sizeof(RawGamepad) == 28u);
            RawGamepad raw{};
            using GamepadStateFn = bool(WINAPI*)(void*, RawGamepad*);
            const auto get_gamepad = reinterpret_cast<GamepadStateFn>(ws.reading_vt.gamepad_slot);
            if (get_gamepad(reading, &raw)) {
                next_state.connected = true;
                next_state.buttons = raw.buttons;
                next_state.left_trigger = raw.left_trigger;
                next_state.right_trigger = raw.right_trigger;
                next_state.left_x = raw.left_x;
                next_state.left_y = raw.left_y;
                next_state.right_x = raw.right_x;
                next_state.right_y = raw.right_y;
                ok = true;
            }
        }

        if (reading_vtable != nullptr && ws.reading_vt.release_slot != nullptr) {
            using ReleaseFn = uint32_t(WINAPI*)(void*);
            reinterpret_cast<ReleaseFn>(ws.reading_vt.release_slot)(reading);
        } else {
            release_unknown(reading);
        }

        const uint64_t after_ms = monotonic_ms();
        if (ok) {
            ws.backoff_active = false;
            ws.next_retry_ms = 0u;
            next_retry_ms_atomic.store(0u, std::memory_order_release);
            snapshot.publish(next_state, after_ms);
        } else {
            ws.backoff_active = true;
            ws.next_retry_ms = after_ms + kGameInputRetryBackoffMs;
            next_retry_ms_atomic.store(ws.next_retry_ms, std::memory_order_release);
            publish_disconnected(after_ms);
        }
    }

    void worker_loop() noexcept
    {
        while (stop_requested.load(std::memory_order_acquire) == 0u) {
            const uint64_t now_ms = monotonic_ms();
            const GameInputFallbackMode mode = game_input_fallback_mode();
            const uint8_t demand = demand_active.load(std::memory_order_seq_cst);
            const uint64_t caller_ms = last_caller_ms.load(std::memory_order_seq_cst);
            const uint64_t image_base = active_image_base.load(std::memory_order_acquire);

            if (mode == GameInputFallbackMode::off || demand == 0u || image_base == 0u ||
                is_idle(now_ms, caller_ms)) {
                worker_pause_until_woken(now_ms);
                continue;
            }

            if (mode == GameInputFallbackMode::automatic &&
                worker_native_input_blocks(image_base)) {
                note_game_input_fallback_suppressed();
                demand_active.store(0u, std::memory_order_seq_cst);
                worker_pause_until_woken(now_ms);
                continue;
            }

            const bool has_clock_override =
                game_input_clock_override().load(std::memory_order_acquire) != nullptr;

            if (worker_state.backoff_active && now_ms < worker_state.next_retry_ms) {
                const uint64_t retry_rem = worker_state.next_retry_ms - now_ms;
                const uint64_t idle_at = caller_ms + kGameInputIdlePauseMs;
                const uint64_t idle_rem = (idle_at > now_ms) ? (idle_at - now_ms) : 0u;
                uint64_t wait_ms = (retry_rem < idle_rem) ? retry_rem : idle_rem;
                if (wait_ms > kGameInputRetryBackoffMs)
                    wait_ms = kGameInputRetryBackoffMs;
                if (has_clock_override && wait_ms > kGameInputPollIntervalMs)
                    wait_ms = kGameInputPollIntervalMs;
                if (wait_ms == 0u)
                    wait_ms = 1u;
                if (wake_event != nullptr)
                    ::WaitForSingleObject(wake_event, static_cast<DWORD>(wait_ms));
                continue;
            }

            poll_once_on_worker(image_base);
            poll_count.fetch_add(1u, std::memory_order_release);

            if (stop_requested.load(std::memory_order_acquire) != 0u)
                break;

            if (!worker_state.backoff_active) {
                if (wake_event != nullptr)
                    ::WaitForSingleObject(wake_event, static_cast<DWORD>(kGameInputPollIntervalMs));
            }
        }
    }

    static DWORD WINAPI worker_thread_proc(LPVOID param) noexcept
    {
        auto* rt = static_cast<GameInputRuntime*>(param);
        {
            WorkerComGuard com_guard{};
            rt->worker_loop();
            rt->release_worker_com_objects();
        }
        rt->worker_paused.store(0u, std::memory_order_release);
        rt->worker_running.store(0u, std::memory_order_release);
        return 0u;
    }

    void stop_and_release(bool from_destructor) noexcept
    {
        const bool process_exiting = dll_shutdown_in_progress();
        const bool loader_lock_risk =
            process_exiting || (from_destructor && !current_module_is_exe());

        if (loader_lock_risk) {
            stop_requested.store(1u, std::memory_order_seq_cst);
            demand_active.store(0u, std::memory_order_seq_cst);
            if (TryAcquireSRWLockExclusive(&lifecycle_lock) != 0) {
                if (wake_event != nullptr)
                    ::SetEvent(wake_event);
                if (worker_thread != nullptr &&
                    ::WaitForSingleObject(worker_thread, 0u) == WAIT_OBJECT_0) {
                    ::CloseHandle(worker_thread);
                    worker_thread = nullptr;
                    worker_tid.store(0u, std::memory_order_release);
                    worker_started.store(0u, std::memory_order_release);
                    worker_running.store(0u, std::memory_order_release);
                    worker_paused.store(0u, std::memory_order_release);
                    if (wake_event != nullptr) {
                        ::CloseHandle(wake_event);
                        wake_event = nullptr;
                    }
                }
                ReleaseSRWLockExclusive(&lifecycle_lock);
            }
            return;
        }

        if (worker_tid.load(std::memory_order_acquire) == ::GetCurrentThreadId()) {
            stop_requested.store(1u, std::memory_order_seq_cst);
            demand_active.store(0u, std::memory_order_seq_cst);
            return;
        }

        AcquireSRWLockExclusive(&lifecycle_lock);
        stop_requested.store(1u, std::memory_order_seq_cst);
        demand_active.store(0u, std::memory_order_seq_cst);
        if (wake_event != nullptr)
            ::SetEvent(wake_event);

        bool joined = true;
        if (worker_thread != nullptr) {
            constexpr DWORD kJoinTimeoutMs = 2000u;
            if (::WaitForSingleObject(worker_thread, kJoinTimeoutMs) == WAIT_OBJECT_0) {
                ::CloseHandle(worker_thread);
                worker_thread = nullptr;
                worker_tid.store(0u, std::memory_order_release);
                worker_started.store(0u, std::memory_order_release);
                worker_running.store(0u, std::memory_order_release);
                worker_paused.store(0u, std::memory_order_release);
                next_retry_ms_atomic.store(0u, std::memory_order_release);
                active_image_base.store(0u, std::memory_order_release);
                last_caller_ms.store(0u, std::memory_order_release);
            } else {
                joined = false;
            }
        }

        if (joined) {
            if (wake_event != nullptr) {
                ::CloseHandle(wake_event);
                wake_event = nullptr;
            }
            worker_state = WorkerOnlyState{};
            snapshot.clear_when_stopped();
            min_valid_epoch.store(0u, std::memory_order_release);
            stop_requested.store(0u, std::memory_order_release);
        }
        ReleaseSRWLockExclusive(&lifecycle_lock);
    }
};

inline GameInputRuntime& game_input_runtime() noexcept
{
    static GameInputRuntime runtime;
    return runtime;
}

} // namespace game_input_detail

inline void release_game_input_runtime() noexcept
{
    game_input_detail::game_input_runtime().stop_and_release(/*from_destructor=*/false);
}

[[nodiscard]] inline uint64_t game_input_virtual_query_count_for_tests() noexcept
{
    return game_input_detail::virtual_query_counter().load(std::memory_order_acquire);
}

[[nodiscard]] inline bool game_input_worker_running_for_tests() noexcept
{
    return game_input_detail::game_input_runtime().worker_running.load(std::memory_order_acquire) !=
           0u;
}

[[nodiscard]] inline bool game_input_worker_paused_for_tests() noexcept
{
    return game_input_detail::game_input_runtime().worker_paused.load(std::memory_order_acquire) !=
           0u;
}

[[nodiscard]] inline uint64_t game_input_poll_count_for_tests() noexcept
{
    return game_input_detail::game_input_runtime().poll_count.load(std::memory_order_acquire);
}

inline void reset_game_input_state_for_tests() noexcept
{
    release_game_input_runtime();
    auto& rt = game_input_detail::game_input_runtime();
    AcquireSRWLockExclusive(&rt.lifecycle_lock);
    rt.native_input_state.store(0u, std::memory_order_release);
    rt.native_input_absent_polls.store(0u, std::memory_order_release);
    rt.min_valid_epoch.store(0u, std::memory_order_release);
    rt.poll_count.store(0u, std::memory_order_release);
    rt.snapshot.clear_when_stopped();
    ReleaseSRWLockExclusive(&rt.lifecycle_lock);
    game_input_detail::cached_create_fn_slot().store(nullptr, std::memory_order_release);
    game_input_detail::virtual_query_counter().store(0u, std::memory_order_release);
}

inline void set_game_input_create_for_tests(void* create_fn) noexcept
{
    release_game_input_runtime();
    game_input_detail::test_create_fn_slot().store(create_fn, std::memory_order_release);
    reset_game_input_state_for_tests();
}

inline bool read_game_input_pad(uint64_t image_base, GameInputPadState& out) noexcept
{
    out = GameInputPadState{};
    adopt_game_input_fallback_from_core();
    auto& rt = game_input_detail::game_input_runtime();

    const GameInputFallbackMode mode = game_input_fallback_mode();
    if (mode == GameInputFallbackMode::off) {
        rt.suppress_from_caller();
        return false;
    }

    if (mode == GameInputFallbackMode::automatic && rt.fast_native_input_blocks_on_caller()) {
        note_game_input_fallback_suppressed();
        rt.suppress_from_caller();
        return false;
    }

    if (image_base == 0u)
        return false;

    const uint64_t now_ms = game_input_detail::monotonic_ms();
    rt.note_caller_demand(image_base, now_ms);

    if (rt.worker_started.load(std::memory_order_acquire) == 0u) {
        rt.ensure_worker_started();
        // Worker just spawned lazily; return false immediately without blocking.
        return false;
    }

    if (rt.should_wake_worker(now_ms))
        rt.signal_wake_event();

    return rt.read_fresh_snapshot(out);
}

#else // !_WIN32

inline void release_game_input_runtime() noexcept
{
}

[[nodiscard]] inline uint64_t game_input_virtual_query_count_for_tests() noexcept
{
    return 0u;
}

[[nodiscard]] inline bool game_input_worker_running_for_tests() noexcept
{
    return false;
}

[[nodiscard]] inline bool game_input_worker_paused_for_tests() noexcept
{
    return false;
}

[[nodiscard]] inline uint64_t game_input_poll_count_for_tests() noexcept
{
    return 0u;
}

inline void reset_game_input_state_for_tests() noexcept
{
}

inline void set_game_input_create_for_tests(void* create_fn) noexcept
{
    (void)create_fn;
}

inline bool read_game_input_pad(uint64_t image_base, GameInputPadState& out) noexcept
{
    (void)image_base;
    out = GameInputPadState{};
    adopt_game_input_fallback_from_core();
    const GameInputFallbackMode mode = game_input_fallback_mode();
    if (mode == GameInputFallbackMode::off)
        return false;
    if (mode == GameInputFallbackMode::automatic) {
        if (const GameInputNativeInputProbe probe =
                game_input_native_input_probe().load(std::memory_order_acquire)) {
            if (probe()) {
                note_game_input_fallback_suppressed();
                return false;
            }
        }
    }
    return false;
}

#endif

} // namespace vise::core
