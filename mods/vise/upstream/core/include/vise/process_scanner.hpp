#pragma once

#include <vise/profile.hpp>

#include <cstdint>
#include <optional>
#include <string>

namespace vise::core {

struct MappedImageMatch {
    std::uintptr_t base_address = 0;
    PeIdentity identity{};
};

// Validates an explicit mapped-image hint without trusting its PE header or size.
std::optional<MappedImageMatch> match_mapped_pe_for_profile(
    const void* base, uint64_t size, const Profile& profile) noexcept;

// Scans committed, readable virtual memory regions of the current process for
// a mapped PE image header whose SizeOfImage and COFF TimeDateStamp match
// the given profile. Returns std::nullopt on non-Windows platforms or when no
// matching image is currently mapped.
std::optional<MappedImageMatch> find_mapped_pe_for_profile(const Profile& profile) noexcept;

std::string describe_pe_candidates(const Profile& profile);

} // namespace vise::core
