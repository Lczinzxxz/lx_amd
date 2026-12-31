#include "textures_platform.hpp"

#include "pengvin_host.hpp"

#include <vise/mod_package.hpp>

#ifdef _WIN32
#  include <windows.h>
#  include <intrin.h>
#  include <psapi.h>
#  include <smmintrin.h>
#else
#  include <fcntl.h>
#  include <smmintrin.h>
#  include <sys/mman.h>
#  include <sys/uio.h>
#  include <unistd.h>
#endif

#include <algorithm>
#include <array>
#include <cerrno>
#include <chrono>
#include <cstddef>
#include <cstring>
#include <string>

extern "C" const char* pengvin_vise_mod_dir() noexcept;
extern "C" const char* pengvin_vise_data_dir() noexcept;

namespace vise_textures {

ULONGLONG GetTickCount64() noexcept
{
    return static_cast<ULONGLONG>(std::chrono::duration_cast<std::chrono::milliseconds>(
                                      std::chrono::steady_clock::now().time_since_epoch())
                                      .count());
}

std::size_t VirtualQuery(const void* address, MEMORY_BASIC_INFORMATION* out, std::size_t size) noexcept
{
    const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(regions);
    if (!host || !host->regions.query || !out || size < sizeof(*out))
        return 0u;
    pengvin_memory_region_t region{};
    region.size = sizeof(region);
    if (!host->regions.query(host->regions.ctx, reinterpret_cast<std::uintptr_t>(address), &region))
        return 0u;
    out->BaseAddress = reinterpret_cast<void*>(region.base);
    out->AllocationBase = reinterpret_cast<void*>(region.allocation_base);
    out->RegionSize = static_cast<std::size_t>(region.region_size);
    out->State = region.state;
    out->Protect = region.protect;
    out->Type = region.kind;
    out->Owner = region.owner;
    return sizeof(*out);
}

namespace platform {

const char* missing() noexcept
{
    // The file watcher's on_object and the regions table both came with mod ABI 1.6.
    const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(regions);
    if (!host || !host->regions.query || !host->world.watch_files)
        return "this PengVIn has no memory regions or DirectStorage file objects for mods (mod ABI 1.6)";
    return nullptr;
}

std::filesystem::path module_dir()
{
#ifdef _WIN32
    if (const char* data = pengvin_vise_data_dir(); data && *data)
        return std::filesystem::path(data);
#endif
    const char* dir = pengvin_vise_mod_dir();
    return dir ? std::filesystem::path(dir) : std::filesystem::current_path();
}

std::filesystem::path packages_dir(const std::filesystem::path& base_dir)
{
    const pengvin_host_api_t* host = pengvin_vise_host();
    if (host && host->data_dir.data && host->data_dir.len != 0u) {
        return vise::mod_package::packages_in(
            std::string(reinterpret_cast<const char*>(host->data_dir.data), host->data_dir.len));
    }
    return base_dir / "packages";
}

std::filesystem::path exe_dir()
{
    const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(title_dir);
    if (!host || !host->title_dir.data || host->title_dir.len == 0u)
        return {};
    return std::filesystem::path(std::string(reinterpret_cast<const char*>(host->title_dir.data),
                                             host->title_dir.len));
}

std::uint64_t watch_files(const pengvin_file_watcher_t& watcher, std::uintptr_t user) noexcept
{
    const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(regions);
    if (!host || !host->world.watch_files)
        return 0u;
    return host->world.watch_files(host->world.ctx, &watcher, user);
}

bool unwatch_files(std::uint64_t handle) noexcept
{
    const pengvin_host_api_t* host = pengvin_vise_host();
    if (!host || !host->world.unwatch_files || handle == 0u)
        return false;
    return host->world.unwatch_files(host->world.ctx, handle);
}

namespace {

constexpr std::uintptr_t kPage = 4096u;
constexpr std::uintptr_t kChunk = 2u << 20u;  // asked of the kernel at once, on its own boundaries

void add_run(std::vector<PageRun>& out, std::uintptr_t begin, std::uintptr_t end, bool driver)
{
    if (!out.empty() && out.back().end == begin && out.back().driver == driver)
        out.back().end = end;
    else
        out.push_back({begin, end, driver});
}

#ifndef _WIN32
// The kernel's copy refuses a driver's mapping (VM_PFNMAP, VM_IO) with EFAULT. Only for a page in RAM: another
// would be faulted in.
bool present_page_is_driver(std::uintptr_t at) noexcept
{
    std::uint64_t word = 0u;
    const iovec into{&word, sizeof(word)};
    const iovec from{reinterpret_cast<void*>(at), sizeof(word)};
    return process_vm_readv(getpid(), &into, 1u, &from, 1u, 0u) < 0 && errno == EFAULT;
}

// MADV_COLD does nothing to pages that are not in RAM, and refuses a driver's mapping, as locked and hugetlb
// memory, with EINVAL. Any refusal means that mincore's "absent" is not to be trusted.
bool absent_pages_are_ordinary(std::uintptr_t begin, std::uintptr_t end) noexcept
{
    return madvise(reinterpret_cast<void*>(begin), end - begin, MADV_COLD) == 0;
}

void chunk_runs(std::uintptr_t begin, std::uintptr_t end, std::vector<PageRun>& out, std::vector<PageRun>& absent)
{
    std::array<unsigned char, kChunk / kPage> resident;
    if (mincore(reinterpret_cast<void*>(begin), end - begin, resident.data()) != 0) {
        if (errno != ENOMEM) {
            add_run(out, begin, end, false);  // the kernel does not say: read it
        } else if (end - begin > kPage) {
            // Part of it is not mapped (any more).
            const std::uintptr_t middle = begin + (end - begin) / kPage / 2u * kPage;
            chunk_runs(begin, middle, out, absent);
            chunk_runs(middle, end, out, absent);
        }
        return;
    }
    const std::size_t pages = (end - begin) / kPage;
    for (std::size_t first = 0u; first < pages;) {
        const bool present = (resident[first] & 1u) != 0u;
        std::size_t last = first + 1u;
        while (last < pages && ((resident[last] & 1u) != 0u) == present)
            ++last;
        const std::uintptr_t from = begin + first * kPage;
        const std::uintptr_t to = begin + last * kPage;
        if (present)
            add_run(out, from, to, present_page_is_driver(from));
        else if (!absent_pages_are_ordinary(from, to))
            add_run(out, from, to, true);
        else
            add_run(absent, from, to, false);
        first = last;
    }
}

__attribute__((target("sse4.1"))) std::size_t copy_blocks_streaming(void* dst, const void* src, std::size_t n) noexcept
{
    auto* const to = static_cast<__m128i*>(dst);
    // The intrinsic takes a pointer to non-const in older compilers' headers.
    auto* const from = const_cast<__m128i*>(static_cast<const __m128i*>(src));
    const std::size_t blocks = n / 64u;
    for (std::size_t i = 0u; i < blocks * 4u; i += 4u) {
        const __m128i a = _mm_stream_load_si128(from + i);
        const __m128i b = _mm_stream_load_si128(from + i + 1u);
        const __m128i c = _mm_stream_load_si128(from + i + 2u);
        const __m128i d = _mm_stream_load_si128(from + i + 3u);
        _mm_storeu_si128(to + i, a);
        _mm_storeu_si128(to + i + 1u, b);
        _mm_storeu_si128(to + i + 2u, c);
        _mm_storeu_si128(to + i + 3u, d);
    }
    return blocks * 64u;
}
#else
void chunk_runs_win32(std::uintptr_t begin, std::uintptr_t end, std::vector<PageRun>& out, std::vector<PageRun>& absent)
{
    const std::size_t pages = (end - begin) / kPage;
    std::vector<PSAPI_WORKING_SET_EX_INFORMATION> info(pages);
    for (std::size_t i = 0u; i < pages; ++i)
        info[i].VirtualAddress = reinterpret_cast<PVOID>(begin + i * kPage);
    if (!::QueryWorkingSetEx(::GetCurrentProcess(), info.data(),
                             static_cast<DWORD>(info.size() * sizeof(PSAPI_WORKING_SET_EX_INFORMATION)))) {
        add_run(out, begin, end, false);
        return;
    }
    for (std::size_t first = 0u; first < pages;) {
        const bool present = info[first].VirtualAttributes.Valid != 0u;
        std::size_t last = first + 1u;
        while (last < pages && (info[last].VirtualAttributes.Valid != 0u) == present)
            ++last;
        const std::uintptr_t from = begin + first * kPage;
        const std::uintptr_t to = begin + last * kPage;
        if (present)
            add_run(out, from, to, false);
        else
            add_run(absent, from, to, false);
        first = last;
    }
}

bool cpu_has_sse41() noexcept
{
    static const bool supported = []() noexcept {
        int regs[4]{};
        __cpuid(regs, 1);
        return (regs[2] & (1 << 19)) != 0;
    }();
    return supported;
}

#if defined(__clang__)
__attribute__((target("sse4.1")))
#endif
std::size_t copy_blocks_streaming(void* dst, const void* src, std::size_t n) noexcept
{
    auto* const to = static_cast<__m128i*>(dst);
    auto* const from = const_cast<__m128i*>(static_cast<const __m128i*>(src));
    const std::size_t blocks = n / 64u;
    for (std::size_t i = 0u; i < blocks * 4u; i += 4u) {
        const __m128i a = _mm_stream_load_si128(from + i);
        const __m128i b = _mm_stream_load_si128(from + i + 1u);
        const __m128i c = _mm_stream_load_si128(from + i + 2u);
        const __m128i d = _mm_stream_load_si128(from + i + 3u);
        _mm_storeu_si128(to + i, a);
        _mm_storeu_si128(to + i + 1u, b);
        _mm_storeu_si128(to + i + 2u, c);
        _mm_storeu_si128(to + i + 3u, d);
    }
    return blocks * 64u;
}
#endif

} // namespace

void page_runs(std::uintptr_t begin, std::uintptr_t end, std::vector<PageRun>& out, std::vector<PageRun>& absent)
{
    while (begin < end) {
        const std::uintptr_t next = std::min(end, (begin / kChunk + 1u) * kChunk);
#ifdef _WIN32
        chunk_runs_win32(begin, next, out, absent);
#else
        chunk_runs(begin, next, out, absent);
#endif
        begin = next;
    }
}

PageMap::PageMap() noexcept
#ifdef _WIN32
    : file_(-1)
#else
    : file_(open("/proc/self/pagemap", O_RDONLY | O_CLOEXEC))
#endif
{}

PageMap::~PageMap()
{
#ifndef _WIN32
    if (file_ >= 0)
        close(file_);
#endif
}

bool PageMap::written_runs(std::uintptr_t begin, std::uintptr_t end, std::vector<PageRun>& out)
{
#ifdef _WIN32
    (void)begin;
    (void)end;
    (void)out;
    return false;
#else
    constexpr std::uint64_t kInRam = 1ull << 63u;
    constexpr std::uint64_t kSwappedOut = 1ull << 62u;
    constexpr std::size_t kEntries = 8192u;  // 64 KiB, for 32 MiB of memory
    if (file_ < 0)
        return false;
    entries_.resize(kEntries);
    while (begin < end) {
        const std::size_t want = std::min<std::size_t>(kEntries, (end - begin) / kPage) * sizeof(std::uint64_t);
        const ssize_t got = pread(file_, entries_.data(), want, static_cast<off_t>(begin / kPage * sizeof(std::uint64_t)));
        if (got < 0 && errno == EINTR)
            continue;
        if (got < static_cast<ssize_t>(sizeof(std::uint64_t)))
            return false;
        const std::size_t pages = static_cast<std::size_t>(got) / sizeof(std::uint64_t);
        for (std::size_t i = 0u; i < pages; ++i) {
            if ((entries_[i] & (kInRam | kSwappedOut)) != 0u)
                add_run(out, begin + i * kPage, begin + (i + 1u) * kPage, false);
        }
        begin += pages * kPage;
    }
    return true;
#endif
}

bool reads_uncached(std::uintptr_t at, void* scratch) noexcept
{
    // A page's second read comes from the cache in 0.1 us; write-combined memory takes 10 us (RAM) to 90 us (the
    // card's own) every time. The best of three leaves out page faults and a lost time slice.
    auto best = std::chrono::steady_clock::duration::max();
    for (int i = 0; i < 3; ++i) {
        const auto start = std::chrono::steady_clock::now();
        std::memcpy(scratch, reinterpret_cast<const void*>(at), kPage);
#ifdef _WIN32
        _ReadWriteBarrier();
#else
        __asm__ volatile("" : : "r"(scratch) : "memory");
#endif
        best = std::min(best, std::chrono::steady_clock::now() - start);
    }
    return best > std::chrono::microseconds(3);
}

void copy_streaming(void* dst, const void* src, std::size_t n) noexcept
{
#ifdef _WIN32
    const std::size_t done = cpu_has_sse41() ? copy_blocks_streaming(dst, src, n) : 0u;
#else
    const std::size_t done = __builtin_cpu_supports("sse4.1") ? copy_blocks_streaming(dst, src, n) : 0u;
#endif
    std::memcpy(static_cast<char*>(dst) + done, static_cast<const char*>(src) + done, n - done);
}

void* alloc_table(std::size_t bytes) noexcept
{
    if (bytes == 0u)
        return nullptr;
#ifdef _WIN32
    return ::VirtualAlloc(nullptr, bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
#else
    void* const mapped = ::mmap(nullptr, bytes, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    return mapped == MAP_FAILED ? nullptr : mapped;
#endif
}

} // namespace platform

} // namespace vise_textures
