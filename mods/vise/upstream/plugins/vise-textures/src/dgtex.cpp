#include "dgtex.hpp"

#include <cstring>
#include <string_view>

namespace vise_textures {

namespace {

constexpr std::size_t kHeaderBytes = 512;
constexpr std::uint32_t kVersion = 2;
constexpr std::size_t kMaxPieces = 32;
constexpr std::size_t kMaxPoolPath = 300;

std::uint32_t read_u32(const std::uint8_t* p) {
    std::uint32_t v = 0;
    std::memcpy(&v, p, sizeof(v));
    return v;
}

std::uint16_t read_u16(const std::uint8_t* p) {
    std::uint16_t v = 0;
    std::memcpy(&v, p, sizeof(v));
    return v;
}

std::uint64_t read_u64(const std::uint8_t* p) {
    std::uint64_t v = 0;
    std::memcpy(&v, p, sizeof(v));
    return v;
}

std::string format_size(std::string_view what, std::size_t got) {
    return std::string(what) + " (" + std::to_string(got) + ")";
}

}  // namespace

std::string lower_ascii(std::string text) {
    for (char& c : text) {
        if (c >= 'A' && c <= 'Z') {
            c = static_cast<char>(c - 'A' + 'a');
        }
    }
    return text;
}

bool valid_pool_rel(const std::string& rel) {
    // Joined onto the game folder. Allow only plain relative ASCII paths such as
    // data\ttdb\props\ttdb_props_1_3.ttpf.
    if (rel.empty() || rel.size() > kMaxPoolPath) {
        return false;
    }
    if (rel.front() == '\\' || rel.front() == '/' || rel.back() == '\\' || rel.back() == '/') {
        return false;
    }
    std::size_t start = 0;
    for (std::size_t i = 0; i <= rel.size(); ++i) {
        if (i == rel.size() || rel[i] == '\\' || rel[i] == '/') {
            const std::size_t len = i - start;
            if (len == 0 || (len == 2 && rel[start] == '.' && rel[start + 1] == '.')) {
                return false;
            }
            start = i + 1;
            continue;
        }
        const unsigned char c = static_cast<unsigned char>(rel[i]);
        if (c < 0x20 || c >= 0x7F || c == ':') {
            return false;
        }
    }
    return true;
}

std::string parse_dgtex(std::span<const std::uint8_t> bytes, const std::string& file_name,
                        DgtexItem& out) {
    out = DgtexItem{};
    out.file_name = file_name;
    if (bytes.size() < kHeaderBytes || std::memcmp(bytes.data(), "DGTX", 4) != 0) {
        return "not a .dgtex file";
    }
    const std::uint32_t version = read_u32(bytes.data() + 4);
    if (version != kVersion) {
        return "unsupported .dgtex version " + std::to_string(version) +
               " (this plugin reads version 2; remake it with scripts/stream-texture)";
    }
    const std::uint32_t action = read_u32(bytes.data() + 8);
    if (action != static_cast<std::uint32_t>(DgtexAction::Replace) &&
        action != static_cast<std::uint32_t>(DgtexAction::Add)) {
        return "unknown texture action " + std::to_string(action);
    }
    out.action = static_cast<DgtexAction>(action);
    out.align = read_u32(bytes.data() + 12);
    if (out.align != 4096u && out.align != 65536u) {
        return "bad texture alignment " + std::to_string(out.align);
    }
    out.key = read_u64(bytes.data() + 16);
    std::memcpy(out.record.data(), bytes.data() + 24, out.record.size());

    const std::uint32_t data_size = read_u32(bytes.data() + 40);
    const std::uint32_t piece_count = read_u32(bytes.data() + 44);
    const std::uint16_t pool_len = read_u16(bytes.data() + 176);
    if (piece_count == 0u || piece_count > static_cast<std::uint32_t>(kMaxPieces) ||
        static_cast<std::size_t>(pool_len) == 0u || static_cast<std::size_t>(pool_len) > kMaxPoolPath) {
        return "damaged header";
    }
    if (bytes.size() != kHeaderBytes + static_cast<std::size_t>(data_size)) {
        return format_size("damaged header: file size does not match its data size", bytes.size());
    }
    std::uint64_t sum = 0;
    for (std::uint32_t i = 0; i < piece_count; ++i) {
        const std::uint32_t piece = read_u32(bytes.data() + 48 + static_cast<std::size_t>(i) * 4);
        if (piece == 0u || (piece % 4096u) != 0u) {
            return "a data piece is not a whole number of 4 KiB pages";
        }
        out.pieces.push_back(piece);
        sum += piece;
    }
    if (sum != data_size) {
        return "the data pieces do not add up to the texture data";
    }
    out.pool_rel.assign(reinterpret_cast<const char*>(bytes.data() + 178), pool_len);
    if (!valid_pool_rel(out.pool_rel)) {
        return "bad pool path '" + out.pool_rel + "'";
    }
    out.data.assign(bytes.begin() + static_cast<std::ptrdiff_t>(kHeaderBytes), bytes.end());
    return {};
}

}  // namespace vise_textures
