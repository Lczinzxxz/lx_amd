#pragma once

#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

namespace vise_vfs {

// One standard strStreamingModule row from the 1.0.2.1 module table.
// `free_slots` is `capacity - used`. Post-startup pops do not grow `capacity`.
struct StreamingPoolEntry {
    uint32_t type_id = 0u;
    uint32_t base_index = 0u;
    uint32_t pool_id = 0u;
    uint32_t capacity = 0u;
    uint32_t used = 0u;
    uint32_t free_slots = 0u;
    uint32_t stride = 0u;
    std::string name;
    std::string ext;
};

// Bytes required to read every field the standard-layout check uses.
inline constexpr std::size_t kStreamingModuleHeaderSize = 0x80u;
// `g_StreamingModuleTable` indices are 0..254. Type id 0xFF does not index it.
inline constexpr std::size_t kStreamingModuleTableCount = 255u;
// Image RVA of `g_StreamingModuleTable` on verified VI 1.0.2.1.
inline constexpr uintptr_t kRvaStreamingModuleTable1021 = 0x0764AA10u;

// Accept a standard module header. `+0x10 == +0x44` drops Archive, NavMeshes,
// and SpatialNav, whose capacity fields are not slot counts.
[[nodiscard]] inline std::optional<StreamingPoolEntry> parse_streaming_module_header(
    const uint8_t* raw,
    std::size_t size,
    uint32_t expected_type_id) {
    if (raw == nullptr || size < kStreamingModuleHeaderSize) {
        return std::nullopt;
    }

    const auto load_u32 = [raw](std::size_t offset) noexcept -> uint32_t {
        const uint8_t* p = raw + offset;
        return static_cast<uint32_t>(p[0]) |
               (static_cast<uint32_t>(p[1]) << 8) |
               (static_cast<uint32_t>(p[2]) << 16) |
               (static_cast<uint32_t>(p[3]) << 24);
    };

    const uint32_t base_index = load_u32(0x08u);
    const uint32_t pool_id = load_u32(0x0Cu);
    const uint32_t capacity = load_u32(0x10u);
    const uint32_t type_id = load_u32(0x30u);
    const uint32_t stride = load_u32(0x40u);
    const uint32_t capacity_copy = load_u32(0x44u);
    const uint32_t used = load_u32(0x48u);

    constexpr uint32_t kMaxCapacity = 2000000u;
    constexpr uint32_t kMaxStride = 4096u;
    if (capacity != capacity_copy || capacity == 0u || capacity > kMaxCapacity ||
        used > capacity || stride == 0u || stride > kMaxStride || type_id != expected_type_id) {
        return std::nullopt;
    }

    const auto printable_ascii = [](unsigned char c) noexcept {
        return c >= 0x20u && c <= 0x7Eu;
    };
    const auto ext_char = [](unsigned char c) noexcept {
        return (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '_';
    };

    std::string name;
    if (printable_ascii(raw[0x18u])) {
        std::string inline_name;
        inline_name.reserve(20u);
        bool terminated = false;
        for (std::size_t i = 0u; i < 20u; ++i) {
            const unsigned char c = raw[0x18u + i];
            if (c == 0u) {
                terminated = true;
                break;
            }
            if (!printable_ascii(c)) {
                inline_name.clear();
                terminated = false;
                break;
            }
            inline_name.push_back(static_cast<char>(c));
        }
        if (terminated) {
            name = std::move(inline_name);
        }
    }

    std::string ext;
    bool ext_ok = false;
    for (std::size_t i = 0u; i < 16u; ++i) {
        const unsigned char c = raw[0x70u + i];
        if (c == 0u) {
            ext_ok = !ext.empty();
            break;
        }
        if (!ext_char(c) || ext.size() >= 15u) {
            break;
        }
        ext.push_back(static_cast<char>(c));
    }
    if (!ext_ok) {
        return std::nullopt;
    }

    StreamingPoolEntry entry;
    entry.type_id = type_id;
    entry.base_index = base_index;
    entry.pool_id = pool_id;
    entry.capacity = capacity;
    entry.used = used;
    entry.free_slots = capacity - used;
    entry.stride = stride;
    entry.name = std::move(name);
    entry.ext = std::move(ext);
    return entry;
}

// Addon-critical pools, in the order pack authors scan them.
// A pool with `free_slots <= 64` is tagged `[LOW]` on its own clause.
[[nodiscard]] inline std::string format_addon_pool_headroom_summary(
    const std::vector<StreamingPoolEntry>& pools) {
    constexpr std::string_view kExts[] = {
        "ztyp", "zft", "zdr", "zdd", "ztd", "zcd", "mrf", "zmap", "zmt", "awc", "dat151",
    };
    std::string line;
    for (const std::string_view ext : kExts) {
        const StreamingPoolEntry* match = nullptr;
        for (const StreamingPoolEntry& pool : pools) {
            if (pool.ext == ext) {
                match = &pool;
                break;
            }
        }
        if (match == nullptr) {
            continue;
        }
        if (!line.empty()) {
            line.append(", ");
        }
        line.append(match->ext);
        line.push_back('=');
        line.append(std::to_string(match->free_slots));
        line.push_back('/');
        line.append(std::to_string(match->capacity));
        line.append(" free");
        if (match->free_slots <= 64u) {
            line.append(" [LOW]");
        }
    }
    return line;
}

} // namespace vise_vfs
