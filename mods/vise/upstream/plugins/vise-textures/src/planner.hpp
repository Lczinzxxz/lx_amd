#pragma once

#include "dgtex.hpp"

#include <array>
#include <cstdint>
#include <functional>
#include <span>
#include <string>
#include <vector>

namespace vise_textures {

// The parts of a stock .ttpf pool that planning needs (directory only, not texture pixels).
struct StockPool {
    std::uint64_t file_size{};
    std::uint64_t virtual_size{};
    std::uint64_t etpf{};
    std::uint32_t chunk_count{};
    std::uint32_t textures{};
    std::uint32_t record_bytes{};
    std::array<std::uint8_t, 16> header{};  // ETPF header as stored
    std::vector<std::uint8_t> records;      // textures * 16 bytes
    std::vector<std::uint64_t> keys;        // textures, ascending
    std::vector<std::uint64_t> chunks;      // chunk_count words; the last is the end/sentinel word
    std::uint64_t size_word{};              // virtual_size with the byte above it, as stored
    std::array<std::uint8_t, 16> after_chunks{};  // the 16 bytes behind the chunk table
};

struct NamedDgtex {
    std::string file;
    DgtexItem item;
};

// Everything the DirectStorage layer serves for one pool after applying its .dgtex files.
struct PoolPlan {
    std::string rel;
    bool in_pack = false;
    std::uint64_t file_size{};
    std::uint64_t virtual_size{};
    std::uint64_t etpf{};
    std::uint64_t size_word{};
    std::array<std::uint8_t, 16> after_chunks{};
    std::uint64_t new_virtual_size{};
    std::uint32_t textures{};     // texture count after adding
    std::uint32_t chunk_count{};  // original stock chunk table length
    std::uint32_t replaced{};
    std::uint32_t added{};
    std::array<std::uint8_t, 16> header{};
    std::vector<std::uint8_t> records;
    std::vector<std::uint64_t> keys;
    std::vector<std::uint64_t> stock_chunks;  // the stock chunk table (used to confirm the game's pool record)
    std::vector<std::uint64_t> new_chunks;  // stock table without its end word + new entries + new end word
    std::vector<std::uint8_t> region;       // bytes served for file offsets [file_size, file_size + region.size())
    struct Span {
        std::uint64_t at;
        std::uint64_t size;
        std::uint64_t key;
    };
    std::vector<Span> spans;

    std::span<const std::uint64_t> added_keys() const {
        return std::span<const std::uint64_t>(keys).last(added);
    }
};

// True when every byte of a .dgtex image payload is zero. BC-compressed and
// uncompressed pixels both live in that payload; a placeholder slot is all zeros.
[[nodiscard]] bool image_payload_is_blank(std::span<const std::uint8_t> payload) noexcept;

// True when `key` was added and every byte of its served image is zero (or it has none).
[[nodiscard]] bool added_key_payload_is_blank(const PoolPlan& plan, std::uint64_t key) noexcept;

// Byte count of an added key's image spans. 0 when `key` was not added.
[[nodiscard]] std::uint64_t added_payload_bytes(const PoolPlan& plan, std::uint64_t key) noexcept;

// Added keys that should be pinned, in pool order. Blank placeholders are omitted
// until a later plan or payload write carries non-zero image bytes for that key.
[[nodiscard]] std::vector<std::uint64_t> pinnable_added_keys(const PoolPlan& plan);

// Copies `bytes` over an added key's image spans. The size must match those spans.
[[nodiscard]] bool write_added_payload(PoolPlan& plan, std::uint64_t key,
                                      std::span<const std::uint8_t> bytes) noexcept;

// Reads a stock pool's directory from disk. Returns an empty string on success.
using StockPoolReader = std::function<std::string(const std::string& rel, StockPool& out)>;

// Plans one pool against its stock directory. `items` may contain Replace and Add entries.
// Returns an empty string on success (detail lines are appended to `log`).
std::string plan_pool(const StockPool& stock, const std::string& rel, bool in_pack,
                      const std::vector<const DgtexItem*>& items, PoolPlan& out,
                      std::vector<std::string>& log);

// Groups .dgtex items by pool, resolves duplicate keys (later file name wins), reads each
// pool through `reader`, and fills `plans`. Returns an empty string when at least one pool
// was planned, otherwise why nothing will be applied.
std::string plan_all(const std::vector<NamedDgtex>& files, const StockPoolReader& reader,
                     std::vector<PoolPlan>& plans, std::vector<std::string>& log);

}  // namespace vise_textures
