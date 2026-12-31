// What upstream core/src/story_flow.cpp needs from Windows, from the PengVIn host. Its Linux
// branches call these where Windows calls VirtualQuery and reads the TEB's TLS slots.
#pragma once

#include <cstddef>
#include <cstdint>

namespace vise::core {

// VirtualQuery's answer in its own field names and Win32 values, as scan_heap reads it.
struct StoryRegion {
    void* BaseAddress = nullptr;
    void* AllocationBase = nullptr;
    std::size_t RegionSize = 0u;
    std::uint32_t State = 0u;
    std::uint32_t Protect = 0u;
};

#ifndef MEM_COMMIT
inline constexpr std::uint32_t MEM_COMMIT = 0x1000u;
#endif
#ifndef PAGE_READWRITE
inline constexpr std::uint32_t PAGE_READWRITE = 0x04u;
#endif
#ifndef PAGE_EXECUTE_READWRITE
inline constexpr std::uint32_t PAGE_EXECUTE_READWRITE = 0x40u;
#endif
#ifndef PAGE_GUARD
inline constexpr std::uint32_t PAGE_GUARD = 0x100u;
#endif

// The host's regions.query (mod ABI 1.6); false when the host has none or refuses the address.
bool story_region(std::uintptr_t at, StoryRegion& out) noexcept;

// size bytes from at can be read (the host's memory.is_readable).
bool story_readable(std::uintptr_t at, std::size_t size) noexcept;

// The title's own code at `at`..`at + len` (port/title_code.hpp), whatever PengVIn's script hook or
// another mod wrote over it; false when it cannot be read. For port/story_flow_code.hpp.
bool story_title_code(std::uintptr_t at, std::uint8_t* out, std::size_t len) noexcept;

// The calling title thread's TLS block (the host's memory.title_tls_block), or 0. PengVIn gives
// the title's own block only, so this is the candidate for every TLS slot upstream looks at.
std::uintptr_t story_tls_block() noexcept;

} // namespace vise::core

extern "C" {
bool pengvin_vise_memory_readable(std::uintptr_t at, std::size_t size) noexcept;
bool pengvin_vise_memory_writable(std::uintptr_t at, std::size_t size) noexcept;
bool pengvin_vise_memory_executable(std::uintptr_t at, std::size_t size) noexcept;
}
