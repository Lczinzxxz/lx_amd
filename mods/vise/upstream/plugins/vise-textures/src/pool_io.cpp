#include "pool_io.hpp"

#include "dgtex.hpp"

#include <cstring>
#include <fstream>

namespace vise_textures {

namespace {

std::uint32_t read_u32(const std::uint8_t* p) {
    std::uint32_t v = 0;
    std::memcpy(&v, p, sizeof(v));
    return v;
}

std::uint64_t read_u64(const std::uint8_t* p) {
    std::uint64_t v = 0;
    std::memcpy(&v, p, sizeof(v));
    return v;
}

bool read_at(std::ifstream& in, std::uint64_t at, void* dst, std::size_t bytes) {
    in.seekg(static_cast<std::streamoff>(at), std::ios::beg);
    if (!in) {
        return false;
    }
    in.read(reinterpret_cast<char*>(dst), static_cast<std::streamsize>(bytes));
    return in && static_cast<std::size_t>(in.gcount()) == bytes;
}

}  // namespace

std::filesystem::path ascii_path(const std::string& ascii) {
    std::string normalized = ascii;
    for (char& c : normalized) {
        if (c == '\\' || c == '/') {
            c = static_cast<char>(std::filesystem::path::preferred_separator);
        }
    }
    return std::filesystem::path(normalized);
}

std::string read_stock_pool_file(const std::filesystem::path& game_root, const std::string& rel,
                                  StockPool& out) {
    out = StockPool{};
    if (!valid_pool_rel(rel)) {
        return "bad pool path";
    }
    const std::filesystem::path path = game_root / ascii_path(rel);
    std::ifstream in(path, std::ios::binary);
    if (!in) {
        return "cannot open the pool";
    }
    in.seekg(0, std::ios::end);
    const std::streamoff end_pos = in.tellg();
    if (end_pos <= 0) {
        return "cannot read the pool size";
    }
    out.file_size = static_cast<std::uint64_t>(end_pos);

    std::uint8_t head[16]{};
    if (!read_at(in, 0, head, sizeof(head)) || std::memcmp(head, "RDS5", 4) != 0) {
        return "no RDS5 head";
    }
    out.chunk_count = read_u32(head + 4);
    const std::uint64_t size_word = read_u64(head + 8);
    out.virtual_size = size_word & 0x00FFFFFFFFFFFFFFull;
    out.size_word = size_word;
    if (out.chunk_count < 3u || out.chunk_count > 4000000u) {
        return "impossible chunk count";
    }
    out.chunks.resize(out.chunk_count);
    if (!read_at(in, 16u, out.chunks.data(), static_cast<std::size_t>(out.chunk_count) * 8u)) {
        return "cannot read the chunk table";
    }
    if (!read_at(in, 16u + static_cast<std::uint64_t>(out.chunk_count) * 8u, out.after_chunks.data(),
                 out.after_chunks.size())) {
        return "the file ends with its chunk table";
    }
    out.etpf = (24u + static_cast<std::uint64_t>(out.chunk_count - 1u) * 8u + 255u) / 256u * 256u;
    std::uint8_t etpf_head[16]{};
    if (!read_at(in, out.etpf, etpf_head, sizeof(etpf_head)) || std::memcmp(etpf_head, "ETPF", 4) != 0) {
        return "no ETPF header";
    }
    out.header = {};
    std::memcpy(out.header.data(), etpf_head, out.header.size());
    out.textures = read_u32(etpf_head + 8);
    out.record_bytes = read_u32(etpf_head + 12);
    const std::uint32_t n = out.textures;
    if (n == 0u || n > 1000000u) {
        return "impossible texture count";
    }
    out.records.resize(static_cast<std::size_t>(n) * 16u);
    out.keys.resize(n);
    const std::uint64_t records_at = out.etpf + 16u;
    const std::uint64_t keys_at = records_at + static_cast<std::uint64_t>(n) * 16u;
    if (!read_at(in, records_at, out.records.data(), out.records.size()) ||
        !read_at(in, keys_at, out.keys.data(), out.keys.size() * sizeof(std::uint64_t))) {
        return "cannot read the records or keys";
    }
    const std::uint64_t end = out.chunks.back();
    if ((end & 0x3FFFFFFull) * 256u != out.file_size ||
        ((end >> 30u) & 0x3FFFFFull) * 4096u != out.virtual_size || (out.virtual_size % 4096u) != 0u) {
        return "the chunk table's end word is not what this plugin expects";
    }
    for (std::uint32_t i = 1; i < n; ++i) {
        if (out.keys[i] <= out.keys[i - 1]) {
            return "the pool's keys are not sorted";
        }
    }
    return {};
}

}  // namespace vise_textures
