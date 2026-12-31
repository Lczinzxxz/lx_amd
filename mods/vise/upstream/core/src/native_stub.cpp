#include <vise/native_stub.hpp>

#include <algorithm>
#include <cstring>

namespace vise::core {

NativeStubResult read_native_stub_hash(const std::uint8_t* entry,
                                       const std::uint8_t* image_begin,
                                       const std::uint8_t* image_end,
                                       std::uint64_t expected_hash,
                                       const std::uint8_t* function_end) noexcept
{
    NativeStubResult result{};
    const auto entry_addr = reinterpret_cast<std::uintptr_t>(entry);
    const auto img_lo = reinterpret_cast<std::uintptr_t>(image_begin);
    const auto img_hi = reinterpret_cast<std::uintptr_t>(image_end);
    if (!entry || !image_begin || entry_addr < img_lo || entry_addr >= img_hi)
        return result;

    // The compare and the jump must sit inside the handler itself. A caller that knows
    // the function's end (a .pdata entry) passes it, so a short function just before a
    // native handler cannot borrow that handler's compare and hash. The jump target may
    // still lie anywhere in the image.
    auto code_end = img_hi;
    if (function_end) {
        const auto function_end_addr = reinterpret_cast<std::uintptr_t>(function_end);
        if (function_end_addr <= entry_addr)
            return result;
        code_end = std::min(function_end_addr, img_hi);
    }
    const auto avail = static_cast<std::size_t>(code_end - entry_addr);

    // Locate `cmp dword ptr [rcx+10h], 0` (83 79 10 00) within the handler prologue.
    const std::size_t cmp_limit = std::min(avail, native_stub_compare_window);
    std::size_t cmp_pos = 0u;
    bool found_cmp = false;
    for (std::size_t i = 0u; i + 4u <= cmp_limit; ++i) {
        if (entry[i] == 0x83u && entry[i + 1u] == 0x79u &&
            entry[i + 2u] == 0x10u && entry[i + 3u] == 0x00u) {
            cmp_pos = i + 4u;
            found_cmp = true;
            break;
        }
    }
    if (!found_cmp)
        return result;

    // Follow `js short` (78 rel8) or `js near` (0F 88 rel32) to the embedded hash block.
    result.check = NativeStubCheck::no_jump;
    std::size_t jump_end = 0u;
    std::int32_t displacement = 0;
    for (std::size_t i = cmp_pos; i < cmp_pos + 12u && i + 2u <= avail; ++i) {
        if (entry[i] == 0x78u) {
            displacement = static_cast<std::int8_t>(entry[i + 1u]);
            jump_end = i + 2u;
            break;
        }
        if (i + 6u <= avail && entry[i] == 0x0Fu && entry[i + 1u] == 0x88u) {
            std::memcpy(&displacement, entry + i + 2u, sizeof(displacement));
            jump_end = i + 6u;
            break;
        }
    }
    if (jump_end == 0u)
        return result;

    const auto jump_base = entry_addr + jump_end;
    const auto distance = static_cast<std::uint64_t>(
        displacement < 0 ? -static_cast<std::int64_t>(displacement) : displacement);
    if (displacement < 0 ? distance > jump_base - img_lo : distance >= img_hi - jump_base)
        return result;
    const auto target_addr = displacement < 0 ? jump_base - distance : jump_base + distance;

    result.check = NativeStubCheck::no_hash;
    const std::size_t hash_block_avail =
        std::min<std::size_t>(static_cast<std::size_t>(img_hi - target_addr), 24u);
    if (hash_block_avail < 10u)
        return result;

    const auto* hash_block =
        reinterpret_cast<const std::uint8_t*>(static_cast<std::uintptr_t>(target_addr));

    // Match `mov r64, imm64` (48 B8..BF <u64> or 49 B8..BF <u64>).
    for (std::size_t i = 0u; i + 10u <= hash_block_avail; ++i) {
        if ((hash_block[i] == 0x48u || hash_block[i] == 0x49u) &&
            hash_block[i + 1u] >= 0xB8u && hash_block[i + 1u] <= 0xBFu) {
            std::uint64_t imm = 0u;
            std::memcpy(&imm, hash_block + i + 2u, sizeof(imm));
            if (imm == 0u)
                continue;
            if (expected_hash == 0u || imm == expected_hash) {
                result.check = NativeStubCheck::matched;
                result.hash = imm;
                return result;
            }
            if (result.check != NativeStubCheck::other_hash) {
                result.check = NativeStubCheck::other_hash;
                result.hash = imm;
            }
        }
    }
    return result;
}

NativeStubResult read_catalog_native_stub(const std::uint8_t* image_begin,
                                          std::uint32_t image_size,
                                          std::uint32_t rva,
                                          std::uint64_t expected_hash,
                                          const void* pdata,
                                          std::size_t pdata_count) noexcept
{
    if (!image_begin || rva >= image_size)
        return NativeStubResult{};
    const std::uint8_t* image_end = image_begin + image_size;
    const std::uint8_t* entry = image_begin + rva;
    if (!pdata || pdata_count == 0u)
        return read_native_stub_hash(entry, image_begin, image_end, expected_hash);

    // IMAGE_RUNTIME_FUNCTION_ENTRY: BeginAddress, EndAddress, UnwindInfoAddress.
    const auto* table = static_cast<const std::uint8_t*>(pdata);
    constexpr std::size_t entry_size = 12u;
    const auto begin_at = [table](std::size_t index) noexcept {
        std::uint32_t value = 0u;
        std::memcpy(&value, table + index * entry_size, sizeof(value));
        return value;
    };
    const auto end_at = [table](std::size_t index) noexcept {
        std::uint32_t value = 0u;
        std::memcpy(&value, table + index * entry_size + 4u, sizeof(value));
        return value;
    };

    // First entry that begins after rva; the one before it is the candidate.
    std::size_t lo = 0u;
    std::size_t hi = pdata_count;
    while (lo < hi) {
        const std::size_t mid = lo + (hi - lo) / 2u;
        if (begin_at(mid) <= rva)
            lo = mid + 1u;
        else
            hi = mid;
    }

    std::uint32_t end_rva = (lo < pdata_count) ? std::min(begin_at(lo), image_size) : image_size;
    if (lo > 0u) {
        const std::uint32_t prev_begin = begin_at(lo - 1u);
        const std::uint32_t prev_end = end_at(lo - 1u);
        if (prev_begin == rva) {
            if (prev_end <= rva || prev_end > image_size)
                return {NativeStubCheck::invalid_function_range, 0u};
            end_rva = std::min(end_rva, prev_end);
        } else if (rva < prev_end) {
            NativeStubResult inside{};
            inside.check = NativeStubCheck::not_function_start;
            return inside;
        }
    }
    return read_native_stub_hash(entry, image_begin, image_end, expected_hash,
                                 image_begin + end_rva);
}

static_assert(native_stub_compare_window == 80u, "native_stub_check_reason names the window size");

const char* native_stub_check_reason(NativeStubCheck check) noexcept
{
    switch (check) {
    case NativeStubCheck::matched:    return "stub hash matched";
    case NativeStubCheck::no_compare: return "no handler compare in the first 80 bytes";
    case NativeStubCheck::no_jump:    return "no jump to a hash block after the handler compare";
    case NativeStubCheck::no_hash:    return "no hash in the handler's hash block";
    case NativeStubCheck::other_hash: return "stub hash mismatch";
    case NativeStubCheck::not_function_start: return "rva is inside another function";
    case NativeStubCheck::invalid_function_range: return "invalid .pdata function range";
    }
    return "unknown";
}

} // namespace vise::core
