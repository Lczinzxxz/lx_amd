// PengVIn port: the Windows calls of upstream's ViceHook bridge (compat/vicehook), answered on
// PengVIn. The bridge sources include this header off Windows. The plain Win32 calls they make
// (GetTickCount64, GetAsyncKeyState, GetCurrentFiber, ...) keep their names here; the parts that
// are Windows machinery upstream (module handles, ViceHook.ini, the window, VirtualQuery,
// structured exceptions, ToUnicodeEx) are the functions in vise::compat::vh_platform.
#pragma once

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)

#ifdef _WIN32
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <windows.h>
#  include <intrin.h>
#endif

#include <vicehook/main.h>
#include <vise/compat/vicehook_v020.h>
#include <vise.h>
#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>

#include <chrono>
#include <climits>
#include <cstring>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <string_view>
#include <thread>
#include <type_traits>

#define VISE_VH_PENGVIN 1

#ifndef _WIN32
using HANDLE = void*;
using HWND = void*;
using UINT = unsigned int;
using LONG = int32_t;
using ULONGLONG = uint64_t;
using SIZE_T = std::size_t;
using LPCWSTR = const wchar_t*;

inline const HANDLE INVALID_HANDLE_VALUE = reinterpret_cast<HANDLE>(static_cast<intptr_t>(-1));
inline constexpr DWORD MAX_PATH = 260u;
inline constexpr UINT CP_UTF8 = 65001u;
inline constexpr DWORD MB_ERR_INVALID_CHARS = 0x00000008u;
inline constexpr int CSTR_LESS_THAN = 1;
inline constexpr int CSTR_EQUAL = 2;
inline constexpr int CSTR_GREATER_THAN = 3;
inline constexpr DWORD GENERIC_READ = 0x80000000u;
inline constexpr DWORD GENERIC_WRITE = 0x40000000u;
inline constexpr DWORD FILE_APPEND_DATA = 0x00000004u;
inline constexpr DWORD FILE_SHARE_READ = 0x00000001u;
inline constexpr DWORD FILE_SHARE_WRITE = 0x00000002u;
inline constexpr DWORD FILE_SHARE_DELETE = 0x00000004u;
inline constexpr DWORD CREATE_ALWAYS = 2u;
inline constexpr DWORD OPEN_EXISTING = 3u;
inline constexpr DWORD OPEN_ALWAYS = 4u;
inline constexpr DWORD FILE_ATTRIBUTE_DIRECTORY = 0x00000010u;
inline constexpr DWORD FILE_ATTRIBUTE_NORMAL = 0x00000080u;
inline constexpr DWORD MOVEFILE_REPLACE_EXISTING = 0x00000001u;
inline constexpr DWORD MOVEFILE_WRITE_THROUGH = 0x00000008u;
inline constexpr DWORD GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS = 0x00000004u;
inline constexpr DWORD GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT = 0x00000002u;

enum GET_FILEEX_INFO_LEVELS { GetFileExInfoStandard = 0 };

struct FILETIME {
    DWORD dwLowDateTime = 0u;
    DWORD dwHighDateTime = 0u;
};

struct SYSTEMTIME {
    WORD wYear = 0u;
    WORD wMonth = 0u;
    WORD wDayOfWeek = 0u;
    WORD wDay = 0u;
    WORD wHour = 0u;
    WORD wMinute = 0u;
    WORD wSecond = 0u;
    WORD wMilliseconds = 0u;
};

struct WIN32_FILE_ATTRIBUTE_DATA {
    DWORD dwFileAttributes = 0u;
    FILETIME ftCreationTime{};
    FILETIME ftLastAccessTime{};
    FILETIME ftLastWriteTime{};
    DWORD nFileSizeHigh = 0u;
    DWORD nFileSizeLow = 0u;
};

#define _ReturnAddress() __builtin_return_address(0)

// winuser.h virtual-key codes the bridge uses.
inline constexpr int VK_LBUTTON = 0x01;
inline constexpr int VK_RBUTTON = 0x02;
inline constexpr int VK_CANCEL = 0x03;
inline constexpr int VK_MBUTTON = 0x04;
inline constexpr int VK_XBUTTON2 = 0x06;
inline constexpr int VK_BACK = 0x08;
inline constexpr int VK_SHIFT = 0x10;
inline constexpr int VK_CONTROL = 0x11;
inline constexpr int VK_MENU = 0x12;
inline constexpr int VK_ESCAPE = 0x1B;
inline constexpr int VK_PRIOR = 0x21;
inline constexpr int VK_NEXT = 0x22;
inline constexpr int VK_END = 0x23;
inline constexpr int VK_HOME = 0x24;
inline constexpr int VK_LEFT = 0x25;
inline constexpr int VK_UP = 0x26;
inline constexpr int VK_RIGHT = 0x27;
inline constexpr int VK_DOWN = 0x28;
inline constexpr int VK_INSERT = 0x2D;
inline constexpr int VK_DELETE = 0x2E;
inline constexpr int VK_DIVIDE = 0x6F;
inline constexpr int VK_NUMLOCK = 0x90;
inline constexpr int VK_SCROLL = 0x91;
inline constexpr int VK_LSHIFT = 0xA0;
inline constexpr int VK_RSHIFT = 0xA1;
inline constexpr int VK_LCONTROL = 0xA2;
inline constexpr int VK_RCONTROL = 0xA3;
inline constexpr int VK_LMENU = 0xA4;
inline constexpr int VK_RMENU = 0xA5;
inline constexpr int VK_OEM_3 = 0xC0;
inline constexpr int VK_GAMEPAD_A = 0xC3;
inline constexpr int VK_GAMEPAD_B = 0xC4;
inline constexpr int VK_GAMEPAD_X = 0xC5;
inline constexpr int VK_GAMEPAD_Y = 0xC6;
inline constexpr int VK_GAMEPAD_RIGHT_SHOULDER = 0xC7;
inline constexpr int VK_GAMEPAD_LEFT_SHOULDER = 0xC8;
inline constexpr int VK_GAMEPAD_LEFT_TRIGGER = 0xC9;
inline constexpr int VK_GAMEPAD_RIGHT_TRIGGER = 0xCA;
inline constexpr int VK_GAMEPAD_DPAD_UP = 0xCB;
inline constexpr int VK_GAMEPAD_DPAD_DOWN = 0xCC;
inline constexpr int VK_GAMEPAD_DPAD_LEFT = 0xCD;
inline constexpr int VK_GAMEPAD_DPAD_RIGHT = 0xCE;
inline constexpr int VK_GAMEPAD_MENU = 0xCF;
inline constexpr int VK_GAMEPAD_VIEW = 0xD0;
inline constexpr int VK_GAMEPAD_LEFT_THUMBSTICK_BUTTON = 0xD1;
inline constexpr int VK_GAMEPAD_RIGHT_THUMBSTICK_BUTTON = 0xD2;
inline constexpr int VK_GAMEPAD_RIGHT_THUMBSTICK_LEFT = 0xDA;

// winnt.h memory and image definitions.
inline constexpr uint32_t MEM_COMMIT = 0x1000u;
inline constexpr uint32_t PAGE_NOACCESS = 0x01u;
inline constexpr uint32_t PAGE_READWRITE = 0x04u;
inline constexpr uint32_t PAGE_WRITECOPY = 0x08u;
inline constexpr uint32_t PAGE_GUARD = 0x100u;

inline constexpr uint16_t IMAGE_DOS_SIGNATURE = 0x5A4Du;
inline constexpr uint32_t IMAGE_NT_SIGNATURE = 0x00004550u;
inline constexpr uint16_t IMAGE_FILE_MACHINE_AMD64 = 0x8664u;
inline constexpr uint16_t IMAGE_NT_OPTIONAL_HDR64_MAGIC = 0x20Bu;
inline constexpr uint32_t IMAGE_SCN_CNT_CODE = 0x00000020u;

struct IMAGE_DOS_HEADER {
    uint16_t e_magic, e_cblp, e_cp, e_crlc, e_cparhdr, e_minalloc, e_maxalloc, e_ss, e_sp, e_csum, e_ip,
        e_cs, e_lfarlc, e_ovno, e_res[4], e_oemid, e_oeminfo, e_res2[10];
    int32_t e_lfanew;
};
struct IMAGE_FILE_HEADER {
    uint16_t Machine;
    uint16_t NumberOfSections;
    uint32_t TimeDateStamp;
    uint32_t PointerToSymbolTable;
    uint32_t NumberOfSymbols;
    uint16_t SizeOfOptionalHeader;
    uint16_t Characteristics;
};
struct IMAGE_DATA_DIRECTORY {
    uint32_t VirtualAddress;
    uint32_t Size;
};
struct IMAGE_OPTIONAL_HEADER64 {
    uint16_t Magic;
    uint8_t MajorLinkerVersion, MinorLinkerVersion;
    uint32_t SizeOfCode, SizeOfInitializedData, SizeOfUninitializedData, AddressOfEntryPoint, BaseOfCode;
    uint64_t ImageBase;
    uint32_t SectionAlignment, FileAlignment;
    uint16_t MajorOperatingSystemVersion, MinorOperatingSystemVersion, MajorImageVersion, MinorImageVersion,
        MajorSubsystemVersion, MinorSubsystemVersion;
    uint32_t Win32VersionValue, SizeOfImage, SizeOfHeaders, CheckSum;
    uint16_t Subsystem, DllCharacteristics;
    uint64_t SizeOfStackReserve, SizeOfStackCommit, SizeOfHeapReserve, SizeOfHeapCommit;
    uint32_t LoaderFlags, NumberOfRvaAndSizes;
    IMAGE_DATA_DIRECTORY DataDirectory[16];
};
struct IMAGE_NT_HEADERS64 {
    uint32_t Signature;
    IMAGE_FILE_HEADER FileHeader;
    IMAGE_OPTIONAL_HEADER64 OptionalHeader;
};
struct IMAGE_SECTION_HEADER {
    uint8_t Name[8];
    union {
        uint32_t PhysicalAddress;
        uint32_t VirtualSize;
    } Misc;
    uint32_t VirtualAddress, SizeOfRawData, PointerToRawData, PointerToRelocations, PointerToLinenumbers;
    uint16_t NumberOfRelocations, NumberOfLinenumbers;
    uint32_t Characteristics;
};
static_assert(sizeof(IMAGE_DOS_HEADER) == 64 && sizeof(IMAGE_NT_HEADERS64) == 264 &&
              sizeof(IMAGE_SECTION_HEADER) == 40, "winnt.h image layouts");
#endif // !_WIN32

namespace vise::compat::vh_platform {

// The script fiber running on this thread (FiberScheduler's), or null off a fiber.
void* current_fiber() noexcept;
// The player holds vk (input.is_key_down).
bool key_down(int vk) noexcept;

// A module's token is the load base of its .so (dladdr's dli_fbase), as an HMODULE is its PE base.
HMODULE module_from_address(const void* address) noexcept;
// The module's file, or empty.
std::filesystem::path module_path(HMODULE module);

// GetPrivateProfileIntW / WritePrivateProfileStringW: the same ini rules, over a UTF-8 file.
UINT ini_get_int(const std::filesystem::path& file, const wchar_t* section, const wchar_t* key, int fallback);
bool ini_set(const std::filesystem::path& file, const wchar_t* section, const wchar_t* key, const wchar_t* value);

// The title's window is in front, or shown with nothing known to cover it.
bool game_in_view() noexcept;
// The title's window size in pixels.
bool window_client_size(float& w, float& h) noexcept;
// The pointer over the title's window as fractions of its size; false while the window is not
// the focused one or the pointer is unknown.
bool pointer_in_window(float& x, float& y, bool& inside) noexcept;
// PENGVIN_MOUSE_* held now, when the host says (input_more.mouse_buttons); else false.
bool mouse_buttons(uint32_t& out) noexcept;

// MapVirtualKey(vk, MAPVK_VK_TO_VSC) & 0xFF, or 0.
uint8_t scan_code(uint32_t vk) noexcept;
// UTF-8 the player's layout types for vk with the held modifiers: its length (0 for none or a
// dead key); writes at most cap bytes.
std::size_t key_text(uint32_t vk, char* out, std::size_t cap) noexcept;
// MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS) accepts the bytes.
bool utf8_valid(const char* text, std::size_t length) noexcept;

// ReadProcessMemory on the own process.
bool read_memory(const void* address, void* out, std::size_t size) noexcept;
// VirtualQuery (regions.query). False when the host cannot answer.
struct Region {
    uintptr_t base = 0u;
    uint64_t size = 0u;
    uint32_t state = 0u;
    uint32_t protect = 0u;
};
bool query_region(uintptr_t address, Region& out) noexcept;

// Runs fn(user) inside VISE's fault guard: false when it faulted (SEH's __except).
bool guarded(void (*fn)(void* user), void* user) noexcept;
template <typename F>
bool guarded_call(F&& body) noexcept
{
    using Body = std::remove_reference_t<F>;
    return guarded([](void* user) { (*static_cast<Body*>(user))(); }, &body);
}

// The bridge's one-per-process token (upstream: a named mutex). Null when it is already held.
HANDLE acquire_process_token() noexcept;
void release_process_token(HANDLE token) noexcept;

// Linux/PengVIn file, UTF-8, time, and module shims for ViceHook 0.30/0.34 helpers.
DWORD current_process_id() noexcept;
DWORD current_thread_id() noexcept;
int compare_string_ordinal(const wchar_t* a, int alen, const wchar_t* b, int blen, BOOL ignore_case) noexcept;
DWORD get_env_wide(const wchar_t* name, wchar_t* out, DWORD cap) noexcept;
DWORD ini_get_string(const std::filesystem::path& file, const wchar_t* section, const wchar_t* key,
                     const wchar_t* fallback, wchar_t* out, DWORD cap) noexcept;
int utf8_to_wide(DWORD flags, const char* src, int src_len, wchar_t* dst, int dst_len) noexcept;
int wide_to_utf8(const wchar_t* src, int src_len, char* dst, int dst_len) noexcept;
void get_local_time(SYSTEMTIME* out) noexcept;
BOOL filetime_to_local_filetime(const FILETIME* in, FILETIME* out) noexcept;
BOOL filetime_to_systemtime(const FILETIME* in, SYSTEMTIME* out) noexcept;
BOOL get_file_attributes_ex(const wchar_t* path, WIN32_FILE_ATTRIBUTE_DATA* out) noexcept;
BOOL get_file_attributes_ex(const char* path, WIN32_FILE_ATTRIBUTE_DATA* out) noexcept;
HANDLE open_file(const wchar_t* path, DWORD access, DWORD creation) noexcept;
HANDLE open_file(const char* path, DWORD access, DWORD creation) noexcept;
BOOL read_file(HANDLE h, void* buf, DWORD bytes, DWORD* read_out) noexcept;
BOOL write_file(HANDLE h, const void* buf, DWORD bytes, DWORD* written_out) noexcept;
BOOL flush_file(HANDLE h) noexcept;
BOOL close_handle(HANDLE h) noexcept;
BOOL delete_file(const wchar_t* path) noexcept;
BOOL delete_file(const char* path) noexcept;
BOOL move_file_ex(const std::filesystem::path& from, const std::filesystem::path& to, DWORD flags) noexcept;
DWORD get_module_file_name(HMODULE mod, wchar_t* out, DWORD cap) noexcept;
bool has_exported_symbol(const char* name) noexcept;

// From bridge_hud, in the overlay pass: measures the glyph advances measure_text_width asked
// for, in the font CompatOverlayState::render draws with (vicehook_raster_platform.cpp).
void note_hud_text_metrics(const vise_draw_api_v1* draw) noexcept;

} // namespace vise::compat::vh_platform

#ifndef _WIN32
inline uint64_t GetTickCount64() noexcept
{
    return static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                                     std::chrono::steady_clock::now().time_since_epoch())
                                     .count());
}
inline std::size_t strnlen_s(const char* text, std::size_t max) noexcept
{
    return text ? ::strnlen(text, max) : 0u;
}
inline void Sleep(DWORD ms) noexcept
{
    std::this_thread::sleep_for(std::chrono::milliseconds(ms));
}
inline SHORT GetAsyncKeyState(int vk) noexcept
{
    return vise::compat::vh_platform::key_down(vk) ? static_cast<SHORT>(0x8000u) : SHORT{0};
}
inline void* GetCurrentFiber() noexcept
{
    return vise::compat::vh_platform::current_fiber();
}
inline BOOL IsThreadAFiber() noexcept
{
    return GetCurrentFiber() != nullptr ? TRUE : FALSE;
}
inline UINT GetPrivateProfileIntW(const wchar_t* section, const wchar_t* key, int fallback, const char* file)
{
    return vise::compat::vh_platform::ini_get_int(file ? std::filesystem::path(file) : std::filesystem::path{},
                                                  section, key, fallback);
}
inline BOOL WritePrivateProfileStringW(const wchar_t* section, const wchar_t* key, const wchar_t* value,
                                       const char* file)
{
    return file && vise::compat::vh_platform::ini_set(file, section, key, value) ? TRUE : FALSE;
}
inline BOOL CloseHandle(HANDLE token) noexcept
{
    return vise::compat::vh_platform::close_handle(token);
}
inline HWND GetForegroundWindow() noexcept
{
    return nullptr;
}
inline DWORD GetCurrentProcessId() noexcept
{
    return vise::compat::vh_platform::current_process_id();
}
inline DWORD GetCurrentThreadId() noexcept
{
    return vise::compat::vh_platform::current_thread_id();
}
inline HANDLE GetCurrentProcess() noexcept
{
    return nullptr;
}
inline BOOL FlushInstructionCache(HANDLE, const void*, SIZE_T) noexcept
{
    return TRUE;
}
inline int CompareStringOrdinal(const wchar_t* a, int alen, const wchar_t* b, int blen, BOOL ignore_case) noexcept
{
    return vise::compat::vh_platform::compare_string_ordinal(a, alen, b, blen, ignore_case);
}
inline int _wtoi(const wchar_t* s) noexcept
{
    if (!s)
        return 0;
    return static_cast<int>(std::wcstol(s, nullptr, 10));
}

inline DWORD GetEnvironmentVariableW(const wchar_t* name, wchar_t* out, DWORD cap) noexcept
{
    return vise::compat::vh_platform::get_env_wide(name, out, cap);
}
inline DWORD SearchPathW(const wchar_t*, const wchar_t*, const wchar_t*, DWORD, wchar_t*, wchar_t**) noexcept
{
    return 0u;
}
template <typename PathChar>
inline DWORD GetPrivateProfileStringW(const wchar_t* section, const wchar_t* key, const wchar_t* fallback,
                                      wchar_t* out, DWORD cap, const PathChar* file) noexcept
{
    return vise::compat::vh_platform::ini_get_string(
        file ? std::filesystem::path(file) : std::filesystem::path{}, section, key, fallback, out, cap);
}
inline int MultiByteToWideChar(UINT /*cp*/, DWORD flags, const char* src, int src_len,
                               wchar_t* dst, int dst_len) noexcept
{
    return vise::compat::vh_platform::utf8_to_wide(flags, src, src_len, dst, dst_len);
}
inline int WideCharToMultiByte(UINT /*cp*/, DWORD /*flags*/, const wchar_t* src, int src_len,
                               char* dst, int dst_len, const char* /*def*/, BOOL* /*used*/) noexcept
{
    return vise::compat::vh_platform::wide_to_utf8(src, src_len, dst, dst_len);
}
inline void GetLocalTime(SYSTEMTIME* out) noexcept
{
    vise::compat::vh_platform::get_local_time(out);
}
inline BOOL FileTimeToLocalFileTime(const FILETIME* in, FILETIME* out) noexcept
{
    return vise::compat::vh_platform::filetime_to_local_filetime(in, out);
}
inline BOOL FileTimeToSystemTime(const FILETIME* in, SYSTEMTIME* out) noexcept
{
    return vise::compat::vh_platform::filetime_to_systemtime(in, out);
}
template <typename PathChar>
inline BOOL GetFileAttributesExW(const PathChar* path, GET_FILEEX_INFO_LEVELS /*level*/,
                                 WIN32_FILE_ATTRIBUTE_DATA* out) noexcept
{
    return vise::compat::vh_platform::get_file_attributes_ex(path, out);
}
template <typename PathChar>
inline HANDLE CreateFileW(const PathChar* path, DWORD access, DWORD /*share*/, void* /*sec*/,
                          DWORD creation, DWORD /*attrs*/, HANDLE /*tmpl*/) noexcept
{
    return vise::compat::vh_platform::open_file(path, access, creation);
}
inline BOOL ReadFile(HANDLE h, void* buf, DWORD bytes, DWORD* got, void* /*ov*/) noexcept
{
    return vise::compat::vh_platform::read_file(h, buf, bytes, got);
}
inline BOOL WriteFile(HANDLE h, const void* buf, DWORD bytes, DWORD* written, void* /*ov*/) noexcept
{
    return vise::compat::vh_platform::write_file(h, buf, bytes, written);
}
inline BOOL FlushFileBuffers(HANDLE h) noexcept
{
    return vise::compat::vh_platform::flush_file(h);
}
template <typename PathChar>
inline BOOL DeleteFileW(const PathChar* path) noexcept
{
    return vise::compat::vh_platform::delete_file(path);
}
template <typename PathCharA, typename PathCharB>
inline BOOL MoveFileExW(const PathCharA* from, const PathCharB* to, DWORD flags) noexcept
{
    if (!from || !to)
        return FALSE;
    try {
        return vise::compat::vh_platform::move_file_ex(std::filesystem::path(from), std::filesystem::path(to), flags);
    } catch (...) {
        return FALSE;
    }
}
inline BOOL GetModuleHandleExW(DWORD flags, LPCWSTR addr, HMODULE* out) noexcept
{
    if (!out)
        return FALSE;
    *out = nullptr;
    if ((flags & GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS) == 0u || !addr)
        return FALSE;
    *out = vise::compat::vh_platform::module_from_address(reinterpret_cast<const void*>(addr));
    return *out != nullptr ? TRUE : FALSE;
}
inline DWORD GetModuleFileNameW(HMODULE mod, wchar_t* out, DWORD cap) noexcept
{
    return vise::compat::vh_platform::get_module_file_name(mod, out, cap);
}
#endif // !_WIN32

extern "C" bool pengvin_vise_title_code(const void* site, uint8_t* out, size_t len) noexcept;

// Defined by the bridge (vicehook_dll.cpp), called by the port's glue.
namespace vise::compat {
// DllMain's DLL_PROCESS_ATTACH: the folder ViceHook.ini and relative textures are found in.
void vicehook_port_attach(const std::filesystem::path& self_dir) noexcept;
// One report from the host's on_mouse (buttons held, wheel delta): the WH_MOUSE_LL hook's work.
// True when the bridge eats it (VH_BLOCK_MOUSE).
bool vicehook_port_mouse(uint32_t buttons, int32_t wheel) noexcept;
// What the bridge keeps from the title now, as its import patches and mouse hook do on Windows:
// VH_BLOCK_KEYBOARD when the whole keyboard is hidden, VH_BLOCK_PAD_NAV, VH_BLOCK_MOUSE; keys[vk]
// for each key hidden on its own.
uint32_t vicehook_port_title_blocks(bool (&keys)[256]) noexcept;
} // namespace vise::compat

#endif // !_WIN32 || PENGVIN_NATIVE
