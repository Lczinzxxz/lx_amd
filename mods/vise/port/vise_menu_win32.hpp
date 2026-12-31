// The Win32 memory names VISE Menu's upstream code uses, answered by PengVIn: VirtualQuery goes
// to the host's region query (ABI 1.6), so the upstream checks run unchanged on Linux. Files
// include this in their non-Windows branch and pull the names in with
// `using namespace vise_menu::win32;`.
#pragma once

#ifndef _WIN32

#include <cstddef>
#include <cstdint>

namespace vise_menu::win32 {

using DWORD = std::uint32_t;
using DWORD64 = std::uint64_t;
using SIZE_T = std::size_t;

inline constexpr DWORD PAGE_NOACCESS = 0x01u;
inline constexpr DWORD PAGE_READONLY = 0x02u;
inline constexpr DWORD PAGE_READWRITE = 0x04u;
inline constexpr DWORD PAGE_WRITECOPY = 0x08u;
inline constexpr DWORD PAGE_EXECUTE = 0x10u;
inline constexpr DWORD PAGE_EXECUTE_READ = 0x20u;
inline constexpr DWORD PAGE_EXECUTE_READWRITE = 0x40u;
inline constexpr DWORD PAGE_EXECUTE_WRITECOPY = 0x80u;
inline constexpr DWORD PAGE_GUARD = 0x100u;

inline constexpr DWORD MEM_COMMIT = 0x1000u;
inline constexpr DWORD MEM_RESERVE = 0x2000u;
inline constexpr DWORD MEM_FREE = 0x10000u;
inline constexpr DWORD MEM_PRIVATE = 0x20000u;
inline constexpr DWORD MEM_MAPPED = 0x40000u;
inline constexpr DWORD MEM_IMAGE = 0x1000000u;

// winnt.h's layout.
struct MEMORY_BASIC_INFORMATION {
    void* BaseAddress;
    void* AllocationBase;
    DWORD AllocationProtect;
    std::uint16_t PartitionId;
    SIZE_T RegionSize;
    DWORD State;
    DWORD Protect;
    DWORD Type;
};

// winnt.h's x64 unwind entry, RVAs from the table's base.
struct RUNTIME_FUNCTION {
    DWORD BeginAddress;
    DWORD EndAddress;
    DWORD UnwindData;
};
static_assert(sizeof(RUNTIME_FUNCTION) == 12u);

// x86-64 keeps instruction fetch coherent with stores, and PengVIn's patch calls handle code
// other threads run, so flushing has nothing to do.
inline void* GetCurrentProcess() noexcept { return nullptr; }
inline int FlushInstructionCache(void*, const void*, SIZE_T) noexcept { return 1; }

// VirtualQuery: sizeof(MEMORY_BASIC_INFORMATION) on an answer, 0 when the host has no region
// query (before ABI 1.6), len is too small, or addr is past user space.
SIZE_T VirtualQuery(const void* addr, MEMORY_BASIC_INFORMATION* out, SIZE_T len) noexcept;

// LONG is 32 bits on Windows.
// dlsym on a handle from platform::core_module().
void* GetProcAddress(void* module, const char* name) noexcept;

// winuser.h's virtual-key codes the menu names (the host's key state uses the same codes).
inline constexpr int VK_RBUTTON = 0x02;
inline constexpr int VK_SHIFT = 0x10;
inline constexpr int VK_CONTROL = 0x11;
inline constexpr int VK_MENU = 0x12;
inline constexpr int VK_SPACE = 0x20;
inline constexpr int VK_LEFT = 0x25;
inline constexpr int VK_UP = 0x26;
inline constexpr int VK_RIGHT = 0x27;
inline constexpr int VK_DOWN = 0x28;
inline constexpr int VK_LSHIFT = 0xA0;
inline constexpr int VK_LCONTROL = 0xA2;

struct POINT {
    std::int32_t x;
    std::int32_t y;
};

// GetCursorPos for the deltas between two calls: the summed mouse movement PengVIn reported.
// False on hosts that do not report mouse buttons (before ABI 1.6), where nothing reads it.
bool GetCursorPos(POINT* out) noexcept;

} // namespace vise_menu::win32

#endif
