// PengVIn port: the Windows calls of the clothing natives (upstream core/src/native_items.cpp,
// native_store.cpp, native_counter.cpp), under their Win32 names so those files keep their own
// text. Included in place of <windows.h> by those three files only; everything here has internal
// linkage, so it cannot meet another port header's Win32 stand-ins in the link.
#pragma once

#include <chrono>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <shared_mutex>
#include <string>
#include <string_view>

namespace vise::port::native_clothing {

// Pages that read and write, zeroed, never given back: VirtualAlloc(MEM_COMMIT | MEM_RESERVE,
// PAGE_READWRITE). Null on failure.
void* commit_pages(std::size_t size) noexcept;

// UTF-8 to wchar_t (UTF-32 here) and back; empty when the input is not well formed.
std::wstring wide_from_utf8(std::string_view utf8);
std::string utf8_from_wide(std::wstring_view wide);

// _wfopen_s: 0 and the file in *out, or the errno of the failure (ENOENT when it is not there).
int open_file(std::FILE** out, const wchar_t* path, const wchar_t* mode) noexcept;
// MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH): replaces `to` with `from` in one
// step and returns once the rename is on disk.
bool replace_file(const wchar_t* from, const wchar_t* to) noexcept;
// DeleteFileW.
bool delete_file(const wchar_t* path) noexcept;

// Where _ITEM_INFO_PRELOAD keeps its list (upstream: vise_item_preload.txt next to vise_core.dll):
// the same name in VISE's data folder, which PengVIn keeps across game starts and mod updates.
// Empty when there is no data folder (port/native_items_platform.cpp).
std::wstring preload_file_path();

// GetTickCount64's clock: milliseconds that never go back.
inline uint64_t tick_ms() noexcept
{
    return static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                                     std::chrono::steady_clock::now().time_since_epoch())
                                     .count());
}

} // namespace vise::port::native_clothing

#ifdef _WIN32
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <windows.h>
#  ifdef exception_code
#    undef exception_code
#  endif
#else
// The Win32 slim reader/writer lock.
using SRWLOCK = std::shared_mutex;
#define SRWLOCK_INIT {}
static inline void AcquireSRWLockShared(SRWLOCK* lock) { lock->lock_shared(); }
static inline void ReleaseSRWLockShared(SRWLOCK* lock) { lock->unlock_shared(); }
static inline void AcquireSRWLockExclusive(SRWLOCK* lock) { lock->lock(); }
static inline void ReleaseSRWLockExclusive(SRWLOCK* lock) { lock->unlock(); }

static inline uint64_t GetTickCount64() noexcept
{
    return vise::port::native_clothing::tick_ms();
}

constexpr uint32_t MEM_COMMIT = 0x1000u;
constexpr uint32_t MEM_RESERVE = 0x2000u;
constexpr uint32_t PAGE_READWRITE = 0x04u;

// Only the one use the clothing natives make of it: fresh read-write pages anywhere.
static inline void* VirtualAlloc(void* address, std::size_t size, uint32_t type, uint32_t protect) noexcept
{
    if (address != nullptr || type != (MEM_COMMIT | MEM_RESERVE) || protect != PAGE_READWRITE)
        return nullptr;
    return vise::port::native_clothing::commit_pages(size);
}

constexpr uint32_t MOVEFILE_REPLACE_EXISTING = 0x1u;
constexpr uint32_t MOVEFILE_WRITE_THROUGH = 0x8u;

static inline int _wfopen_s(std::FILE** out, const wchar_t* path, const wchar_t* mode) noexcept
{
    return vise::port::native_clothing::open_file(out, path, mode);
}

// Only the one use the clothing natives make of it: replace the target, on disk before returning.
static inline bool MoveFileExW(const wchar_t* from, const wchar_t* to, uint32_t flags) noexcept
{
    if (flags != (MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH))
        return false;
    return vise::port::native_clothing::replace_file(from, to);
}

static inline bool DeleteFileW(const wchar_t* path) noexcept
{
    return vise::port::native_clothing::delete_file(path);
}
#endif
