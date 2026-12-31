// What vise-textures (upstream plugins/vise-textures) needs from Windows, from the PengVIn host.
// The runtime's own code keeps its Windows names: VirtualQuery here is the host's regions.query
// (mod ABI 1.6), which answers as Windows' VirtualQuery does, in the same values.
#pragma once

#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <vector>

#include <pengvin_mod.h>

namespace vise_textures {

using DWORD = std::uint32_t;
using ULONGLONG = std::uint64_t;
using LPCVOID = const void*;

// Milliseconds since an arbitrary start that never goes back, as GetTickCount64.
ULONGLONG GetTickCount64() noexcept;

inline constexpr DWORD MEM_COMMIT = PENGVIN_MEM_COMMIT;
inline constexpr DWORD MEM_PRIVATE = PENGVIN_MEM_PRIVATE;
inline constexpr DWORD PAGE_NOACCESS = 0x01u;
inline constexpr DWORD PAGE_READWRITE = 0x04u;
inline constexpr DWORD PAGE_EXECUTE = 0x10u;
inline constexpr DWORD PAGE_EXECUTE_READ = 0x20u;
inline constexpr DWORD PAGE_EXECUTE_READWRITE = 0x40u;
inline constexpr DWORD PAGE_EXECUTE_WRITECOPY = 0x80u;
inline constexpr DWORD PAGE_GUARD = 0x100u;
inline constexpr DWORD PAGE_NOCACHE = 0x200u;
inline constexpr DWORD PAGE_WRITECOMBINE = 0x400u;

struct MEMORY_BASIC_INFORMATION {
    void* BaseAddress = nullptr;
    void* AllocationBase = nullptr;
    std::size_t RegionSize = 0u;
    DWORD State = 0u;
    DWORD Protect = 0u;
    DWORD Type = 0u;
    DWORD Owner = 0u;  // PengVIn's own: PENGVIN_REGION_OWNER_*, 0 when free
};

// sizeof(*out) with *out filled, or 0 when the host has no regions call or refuses the address.
std::size_t VirtualQuery(const void* address, MEMORY_BASIC_INFORMATION* out, std::size_t size) noexcept;

namespace platform {

// VirtualQuery for a walk over the whole process: above the title's memory this host asks Windows once.
inline std::size_t walk_query(std::uintptr_t at, MEMORY_BASIC_INFORMATION* out) noexcept
{
    return VirtualQuery(reinterpret_cast<const void*>(at), out, sizeof(*out));
}

// Null when the host has what the texture runtime needs: memory regions, and the file object
// the title gets back from a DirectStorage open of a watched file (both mod ABI 1.6). Else why not.
const char* missing() noexcept;

// The folder of VISE's mod: where the plugin's files are, as the plugin DLL's folder on Windows.
// The current directory when the host gave none, as upstream when it cannot name the DLL.
std::filesystem::path module_dir();

// Unified packages/ folder (.pengvin/data/vise/packages) so one-folder mod packages match Luau
// and VFS and survive VISE updates; falls back to base_dir / "packages" in offline tests.
std::filesystem::path packages_dir(const std::filesystem::path& base_dir);

// The folder holding the title's executable; empty when the host does not say.
std::filesystem::path exe_dir();

// The host's world.watch_files and world.unwatch_files.
std::uint64_t watch_files(const pengvin_file_watcher_t& watcher, std::uintptr_t user) noexcept;
bool unwatch_files(std::uint64_t handle) noexcept;

// Pages that may hold something, found without reading or faulting in any.
struct PageRun {
    std::uintptr_t begin = 0u;
    std::uintptr_t end = 0u;
    // The card driver's mapping, not ordinary memory. What the CPU reads there can be write-combined, a
    // thousand times slower than RAM.
    bool driver = false;
};

// Adds the runs of [begin, end), page aligned, that are in RAM to `out`, and the ordinary pages that are not to
// `absent`: nothing ever wrote those, or they are swapped out (PageMap tells). Pages that are not mapped are in
// neither. The kernel does not say which of a driver mapping's pages are in use (mincore calls all of them absent
// up to at least Linux 6.17), so those are always in `out`.
void page_runs(std::uintptr_t begin, std::uintptr_t end, std::vector<PageRun>& out, std::vector<PageRun>& absent);

// /proc/self/pagemap: which pages hold something, in RAM or swapped out. It does not show pages of shared memory
// (memfd, tmpfs) that are swapped out.
class PageMap {
public:
    PageMap() noexcept;
    ~PageMap();
    PageMap(const PageMap&) = delete;
    PageMap& operator=(const PageMap&) = delete;

    // Adds the runs of [begin, end), page aligned, that hold something. Reads and faults in none of them. False
    // when the kernel does not say (no /proc, or not allowed), with only part of the range or none of it added.
    bool written_runs(std::uintptr_t begin, std::uintptr_t end, std::vector<PageRun>& out);

private:
    int file_ = -1;
    std::vector<std::uint64_t> entries_;
};

// Whether the CPU reads the page at `at` without its caches (write-combined card memory). `scratch` takes 4 KiB.
// Reads the page: call it inside a fault guard.
bool reads_uncached(std::uintptr_t at, void* scratch) noexcept;

// memcpy from 16-byte aligned memory with streaming loads, several times faster from write-combined memory.
void copy_streaming(void* dst, const void* src, std::size_t n) noexcept;

// Allocates read-write pages for a swapped texture chunk table (never freed).
void* alloc_table(std::size_t bytes) noexcept;

} // namespace platform

} // namespace vise_textures
