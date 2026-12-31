#include <vise/process_scanner.hpp>

#ifdef _WIN32

#ifndef WIN32_LEAN_AND_MEAN
#  define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#  define NOMINMAX
#endif
#include <windows.h>

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdio>
#include <cstring>
#include <limits>
#include <span>

namespace vise::core {
namespace {

constexpr std::size_t pe_header_scan_bytes = 4096u;
constexpr std::size_t hustler2_kept_min_bytes = 52u;
constexpr std::size_t hustler2_kept_size_of_image_offset = 48u;

bool is_readable_protection(DWORD protect) noexcept
{
    if ((protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u)
        return false;

    const DWORD base_protect = protect & 0xFFu;
    switch (base_protect) {
    case PAGE_READONLY:
    case PAGE_READWRITE:
    case PAGE_WRITECOPY:
    case PAGE_EXECUTE_READ:
    case PAGE_EXECUTE_READWRITE:
    case PAGE_EXECUTE_WRITECOPY:
        return true;
    default:
        return false;
    }
}

bool is_executable_protection(DWORD protect) noexcept
{
    if ((protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u)
        return false;

    const DWORD base_protect = protect & 0xFFu;
    switch (base_protect) {
    case PAGE_EXECUTE:
    case PAGE_EXECUTE_READ:
    case PAGE_EXECUTE_READWRITE:
    case PAGE_EXECUTE_WRITECOPY:
        return true;
    default:
        return false;
    }
}

// Isolated SEH helper with no C++ objects requiring unwinding so another
// thread unmapping or changing protection on a region mid-scan cannot fault.
bool try_copy_pe_header_bytes(const void* base_address,
                              std::size_t copy_size,
                              std::byte* out_buffer) noexcept
{
    if (!base_address || !out_buffer || copy_size < 2u)
        return false;

    __try {
        const auto* probe = static_cast<const unsigned char*>(base_address);
        if (probe[0] != 'M' || probe[1] != 'Z')
            return false;
        std::memcpy(out_buffer, base_address, copy_size);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

bool try_copy_bytes_guarded(const void* address,
                            std::size_t length,
                            void* out_buffer) noexcept
{
    if (!address || !out_buffer || length == 0u)
        return false;

    __try {
        std::memcpy(out_buffer, address, length);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

bool try_match_bytes_guarded(const void* address,
                             const uint8_t* expected,
                             std::size_t length) noexcept
{
    if (!address || !expected || length == 0u)
        return false;

    __try {
        return std::memcmp(address, expected, length) == 0;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

// Native-mode wrappers (HUSTLER2: Darner Native, LarpSandwich_Native, Fidelity-Hustler)
// append `.pcdata` and `.pctext` sections to the unmodified title PE. `.pcdata` begins
// with the `Kept` header ("HUSTLER2", 32-byte hash, u64 image_base, u32 size_of_image).
bool try_read_hustler2_original_image_size(std::uintptr_t image_base,
                                           std::span<const std::byte> header,
                                           uint32_t mapped_image_size,
                                           uint32_t& out_original_size) noexcept
{
    out_original_size = 0u;
    if (header.size() < sizeof(IMAGE_DOS_HEADER))
        return false;

    IMAGE_DOS_HEADER dos{};
    std::memcpy(&dos, header.data(), sizeof(dos));
    if (dos.e_magic != IMAGE_DOS_SIGNATURE || dos.e_lfanew < 0)
        return false;

    const auto nt_off = static_cast<std::size_t>(dos.e_lfanew);
    if (nt_off > header.size() || header.size() - nt_off < sizeof(IMAGE_NT_HEADERS64))
        return false;

    IMAGE_NT_HEADERS64 nt{};
    std::memcpy(&nt, header.data() + nt_off, sizeof(nt));
    if (nt.Signature != IMAGE_NT_SIGNATURE ||
        nt.FileHeader.Machine != IMAGE_FILE_MACHINE_AMD64 ||
        nt.OptionalHeader.Magic != IMAGE_NT_OPTIONAL_HDR64_MAGIC) {
        return false;
    }

    const std::size_t section_table_off =
        nt_off + offsetof(IMAGE_NT_HEADERS64, OptionalHeader) +
        static_cast<std::size_t>(nt.FileHeader.SizeOfOptionalHeader);
    if (section_table_off > header.size())
        return false;

    const std::size_t max_sections = (header.size() - section_table_off) / sizeof(IMAGE_SECTION_HEADER);
    const std::size_t section_count =
        std::min<std::size_t>(nt.FileHeader.NumberOfSections, max_sections);

    for (std::size_t i = 0; i < section_count; ++i) {
        IMAGE_SECTION_HEADER sec{};
        std::memcpy(&sec,
                    header.data() + section_table_off + i * sizeof(IMAGE_SECTION_HEADER),
                    sizeof(sec));
        if (std::memcmp(sec.Name, ".pcdata\0", 8) != 0)
            continue;
        if (sec.VirtualAddress == 0u || sec.VirtualAddress >= mapped_image_size ||
            mapped_image_size - sec.VirtualAddress < hustler2_kept_min_bytes) {
            return false;
        }
        if (image_base > std::numeric_limits<std::uintptr_t>::max() - sec.VirtualAddress)
            return false;

        const std::uintptr_t kept_uptr = image_base + sec.VirtualAddress;
        if (hustler2_kept_min_bytes > std::numeric_limits<std::uintptr_t>::max() - kept_uptr)
            return false;

        const auto kept_addr = reinterpret_cast<LPCVOID>(kept_uptr);
        MEMORY_BASIC_INFORMATION sec_mbi{};
        if (VirtualQuery(kept_addr, &sec_mbi, sizeof(sec_mbi)) != sizeof(sec_mbi) ||
            sec_mbi.State != MEM_COMMIT || !is_readable_protection(sec_mbi.Protect)) {
            return false;
        }
        const auto sec_region_base = reinterpret_cast<std::uintptr_t>(sec_mbi.BaseAddress);
        if (kept_uptr < sec_region_base ||
            kept_uptr - sec_region_base > sec_mbi.RegionSize ||
            sec_mbi.RegionSize - (kept_uptr - sec_region_base) < hustler2_kept_min_bytes) {
            return false;
        }

        std::array<unsigned char, hustler2_kept_min_bytes> kept{};
        if (!try_copy_bytes_guarded(kept_addr, kept.size(), kept.data()))
            return false;
        if (std::memcmp(kept.data(), "HUSTLER2", 8) != 0)
            return false;

        uint32_t original_size = 0u;
        std::memcpy(&original_size,
                    kept.data() + hustler2_kept_size_of_image_offset,
                    sizeof(original_size));
        if (original_size == 0u)
            return false;
        out_original_size = original_size;
        return true;
    }

    return false;
}

bool is_mapped_code_region_executable(std::uintptr_t image_base, const Profile& profile) noexcept
{
    if (!profile.script_tick.has_value())
        return true;

    const auto& hook = *profile.script_tick;
    if (hook.rva == 0u || hook.prologue.empty())
        return true;
    if (hook.rva >= profile.pe_image_size ||
        hook.prologue.size() > static_cast<std::size_t>(profile.pe_image_size - hook.rva)) {
        return false;
    }
    if (image_base > std::numeric_limits<std::uintptr_t>::max() - hook.rva)
        return false;

    const std::uintptr_t target_uptr = image_base + hook.rva;
    if (hook.prologue.size() > std::numeric_limits<std::uintptr_t>::max() - target_uptr)
        return false;

    MEMORY_BASIC_INFORMATION code_mbi{};
    if (VirtualQuery(reinterpret_cast<LPCVOID>(target_uptr), &code_mbi, sizeof(code_mbi)) != sizeof(code_mbi))
        return false;
    return code_mbi.State == MEM_COMMIT && is_executable_protection(code_mbi.Protect);
}

bool verify_mapped_code_region(std::uintptr_t image_base, const Profile& profile) noexcept
{
    if (!is_mapped_code_region_executable(image_base, profile))
        return false;
    if (!profile.script_tick.has_value())
        return true;

    const auto& hook = *profile.script_tick;
    if (hook.rva == 0u || hook.prologue.empty())
        return true;

    const auto target_addr = reinterpret_cast<LPCVOID>(image_base + hook.rva);
    return try_match_bytes_guarded(target_addr, hook.prologue.data(), hook.prologue.size());
}

bool matches_profile(std::uintptr_t image_base, std::span<const std::byte> header,
                     const PeIdentity& pe, const Profile& profile) noexcept
{
    if (pe.machine != IMAGE_FILE_MACHINE_AMD64 || pe.coff_timestamp != profile.coff_timestamp ||
        pe.image_size < profile.pe_image_size ||
        pe.image_size > std::numeric_limits<std::uintptr_t>::max() - image_base)
        return false;

    const bool code_matches = verify_mapped_code_region(image_base, profile);
    const auto growth = pe.image_size - profile.pe_image_size;
    if (growth == 0u)
        return code_matches;
    if (code_matches && profile.script_tick && profile.script_tick->rva != 0u &&
        !profile.script_tick->prologue.empty())
        return true;
    if (!is_mapped_code_region_executable(image_base, profile))
        return false;

    // A HUSTLER2 native-mode wrapper (Darner Native, LarpSandwich_Native, CoinTosser,
    // Fidelity-Hustler) retains its original SizeOfImage inside `.pcdata` even if its
    // host or another early hook modified the interpreter prologue. Hook installation
    // verifies the prologue bytes separately.
    uint32_t original_size = 0u;
    return try_read_hustler2_original_image_size(image_base, header, pe.image_size, original_size) &&
           original_size == profile.pe_image_size;
}

} // namespace

std::optional<MappedImageMatch> match_mapped_pe_for_profile(
    const void* base, uint64_t size, const Profile& profile) noexcept
{
    const auto address = reinterpret_cast<std::uintptr_t>(base);
    if (!base || size < pe_header_scan_bytes || size < profile.pe_image_size ||
        size > std::numeric_limits<std::uintptr_t>::max() - address)
        return std::nullopt;
    MEMORY_BASIC_INFORMATION mbi{};
    if (VirtualQuery(base, &mbi, sizeof(mbi)) != sizeof(mbi) ||
        mbi.State != MEM_COMMIT || !is_readable_protection(mbi.Protect))
        return std::nullopt;
    const auto region_base = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress);
    if (address < region_base || address - region_base > mbi.RegionSize ||
        mbi.RegionSize - (address - region_base) < pe_header_scan_bytes)
        return std::nullopt;
    std::array<std::byte, pe_header_scan_bytes> header{};
    if (!try_copy_pe_header_bytes(base, header.size(), header.data()))
        return std::nullopt;
    const auto pe = inspect_pe_header(header);
    if (!pe || pe->image_size != size || !matches_profile(address, header, *pe, profile))
        return std::nullopt;
    return MappedImageMatch{address, *pe};
}

static std::optional<MappedImageMatch> scan_candidates(const Profile& profile, std::string* diagnostics)
{
    if (profile.pe_image_size == 0u)
        return std::nullopt;

    std::array<std::byte, pe_header_scan_bytes> header_buffer{};

    unsigned count = 0;
    std::uintptr_t address = 0;
    MEMORY_BASIC_INFORMATION mbi{};
    while (VirtualQuery(reinterpret_cast<LPCVOID>(address), &mbi, sizeof(mbi)) == sizeof(mbi)) {
        const auto region_base = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress);
        const auto region_size = static_cast<std::size_t>(mbi.RegionSize);
        if (region_size == 0u)
            break;

        if (mbi.State == MEM_COMMIT &&
            region_size >= pe_header_scan_bytes &&
            is_readable_protection(mbi.Protect)) {
            // Native runners can prepend a small host stub to an anonymous mapping.
            const auto limit = is_executable_protection(mbi.Protect) && region_size >= profile.pe_image_size
                ? std::min<std::size_t>(65536u, region_size - pe_header_scan_bytes + 1u) : 1u;
            for (std::size_t offset = 0; offset < limit; offset += 16u) {
                const auto candidate = region_base + offset;
                const auto* ptr = reinterpret_cast<const void*>(candidate);
                if (!try_copy_pe_header_bytes(ptr, header_buffer.size(), header_buffer.data()))
                    continue;
                const auto pe = inspect_pe_header(header_buffer);
                if (!pe || pe->machine != IMAGE_FILE_MACHINE_AMD64)
                    continue;
                if (diagnostics) {
                    const bool verified = profile.script_tick && profile.script_tick->rva != 0u &&
                                          !profile.script_tick->prologue.empty() &&
                                          verify_mapped_code_region(candidate, profile);
                    char line[96]{};
                    std::snprintf(line, sizeof(line), " TimeDateStamp=0x%08lX SizeOfImage=%lu prologue=%s;",
                                  static_cast<unsigned long>(pe->coff_timestamp),
                                  static_cast<unsigned long>(pe->image_size), verified ? "yes" : "no");
                    *diagnostics += line;
                    if (++count == 8u) return std::nullopt;
                    break;
                }
                if (matches_profile(candidate, header_buffer, *pe, profile)) {
                    return MappedImageMatch{candidate, *pe};
                }
            }
        }

        if (region_base > std::numeric_limits<std::uintptr_t>::max() - region_size)
            break;
        const std::uintptr_t next_address = region_base + region_size;
        if (next_address <= address)
            break;
        address = next_address;
    }

    return std::nullopt;
}

std::optional<MappedImageMatch> find_mapped_pe_for_profile(const Profile& profile) noexcept
{
    if (profile.pe_image_size == 0u)
        return std::nullopt;

    // Fast path for native builds (Darner Native, LarpSandwich_Native, CoinTosser,
    // Fidelity-Hustler) where the title PE is the main process executable itself.
    if (const HMODULE main_module = GetModuleHandleW(nullptr)) {
        std::array<std::byte, pe_header_scan_bytes> header{};
        if (try_copy_pe_header_bytes(main_module, header.size(), header.data())) {
            const auto pe = inspect_pe_header(header);
            const auto base = reinterpret_cast<std::uintptr_t>(main_module);
            if (pe && matches_profile(base, header, *pe, profile)) {
                return MappedImageMatch{base, *pe};
            }
        }
    }

    return scan_candidates(profile, nullptr);
}

std::string describe_pe_candidates(const Profile& profile)
{
    std::string result;
    (void)scan_candidates(profile, &result);
    return result.empty() ? " none" : result;
}

} // namespace vise::core

#else

namespace vise::core {

std::optional<MappedImageMatch> match_mapped_pe_for_profile(
    const void*, uint64_t, const Profile&) noexcept
{
    return std::nullopt;
}

std::optional<MappedImageMatch> find_mapped_pe_for_profile(const Profile& profile) noexcept
{
    (void)profile;
    return std::nullopt;
}

std::string describe_pe_candidates(const Profile&) { return "none"; }

} // namespace vise::core

#endif
