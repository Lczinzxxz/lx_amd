#pragma once

#include <array>
#include <cstdint>
#include <span>
#include <string>
#include <vector>

namespace vise_textures {

// One texture change read from a .dgtex file (DGTX v2, 512-byte header + data).
enum class DgtexAction : std::uint32_t {
    Replace = 1,  // change the bytes of an existing pool texture
    Add = 2,      // append a new texture to a pool (key must sort after the pool's last key)
};

struct DgtexItem {
    DgtexAction action{};
    std::uint32_t align{4096};
    std::uint64_t key{};
    std::array<std::uint8_t, 16> record{};
    std::vector<std::uint32_t> pieces;  // 4 KiB page counts of the data, in order
    std::vector<std::uint8_t> data;
    std::string pool_rel;  // e.g. "data\\ttdb\\weapons\\ttdb_weapons.ttpf"
    std::string file_name;  // for log lines only
};

// Parses and validates a .dgtex file's bytes. Returns an empty string on success,
// or a short reason why the file must be skipped.
std::string parse_dgtex(std::span<const std::uint8_t> bytes, const std::string& file_name,
                        DgtexItem& out);

// ASCII-only lowercasing used for case-insensitive pool/file comparisons.
std::string lower_ascii(std::string text);

// Relative pool paths joined onto the game folder. Rejects absolute paths, `..`,
// drive prefixes, and anything that is not plain ASCII.
bool valid_pool_rel(const std::string& rel);

}  // namespace vise_textures
