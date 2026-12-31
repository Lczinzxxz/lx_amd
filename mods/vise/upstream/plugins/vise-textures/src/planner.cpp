#include "planner.hpp"

#include <algorithm>
#include <cstdarg>
#include <cstdio>
#include <cstring>
#include <limits>
#include <unordered_map>

namespace vise_textures {

namespace {

std::string format(const char* fmt, ...) {
    char buf[1024];
    va_list ap;
    va_start(ap, fmt);
    std::vsnprintf(buf, sizeof(buf), fmt, ap);
    va_end(ap);
    return buf;
}

std::uint64_t chunk_word(std::uint64_t file_at, std::uint64_t virtual_at) {
    return (file_at / 256u) | ((virtual_at / 4096u) << 30u);
}

std::string normalize_pool_rel(std::string rel) {
    for (char& c : rel) {
        if (c == '/') {
            c = '\\';
        }
    }
    return rel;
}

bool fits_pool_extent(std::uint64_t file_size, std::uint64_t virtual_size, std::uint64_t next_virtual) {
    if (next_virtual < virtual_size || next_virtual / 4096u > 0x1FFFFFu) {
        return false;
    }
    const std::uint64_t delta = next_virtual - virtual_size;
    if (delta > std::numeric_limits<std::uint64_t>::max() - file_size) {
        return false;
    }
    return (file_size + delta) / 256u <= 0x3FFFFFFu;
}

bool is_added_key(const PoolPlan& plan, std::uint64_t key) noexcept {
    for (const std::uint64_t one : plan.added_keys()) {
        if (one == key) {
            return true;
        }
    }
    return false;
}

// `span` lies entirely inside `plan.region` and its size fits in size_t.
bool span_in_region(const PoolPlan& plan, const PoolPlan::Span& span) noexcept {
    return span.size <= plan.region.size() && span.at <= plan.region.size() - span.size &&
           span.size <= static_cast<std::uint64_t>(std::numeric_limits<std::size_t>::max());
}

}  // namespace

bool image_payload_is_blank(std::span<const std::uint8_t> payload) noexcept {
    for (const std::uint8_t byte : payload) {
        if (byte != 0u) {
            return false;
        }
    }
    return true;
}

bool added_key_payload_is_blank(const PoolPlan& plan, std::uint64_t key) noexcept {
    if (!is_added_key(plan, key)) {
        return false;
    }
    for (const PoolPlan::Span& span : plan.spans) {
        if (span.key != key || span.size == 0u) {
            continue;
        }
        if (!span_in_region(plan, span)) {
            return true;
        }
        const auto bytes = std::span<const std::uint8_t>(plan.region.data() + static_cast<std::size_t>(span.at),
                                                          static_cast<std::size_t>(span.size));
        if (!image_payload_is_blank(bytes)) {
            return false;
        }
    }
    return true;
}

std::uint64_t added_payload_bytes(const PoolPlan& plan, std::uint64_t key) noexcept {
    if (!is_added_key(plan, key)) {
        return 0u;
    }
    std::uint64_t bytes = 0;
    for (const PoolPlan::Span& span : plan.spans) {
        if (span.key != key) {
            continue;
        }
        if (bytes > std::numeric_limits<std::uint64_t>::max() - span.size) {
            return 0u;
        }
        bytes += span.size;
    }
    return bytes;
}

std::vector<std::uint64_t> pinnable_added_keys(const PoolPlan& plan) {
    std::vector<std::uint64_t> keys;
    for (const std::uint64_t key : plan.added_keys()) {
        if (!added_key_payload_is_blank(plan, key)) {
            keys.push_back(key);
        }
    }
    return keys;
}

bool write_added_payload(PoolPlan& plan, std::uint64_t key, std::span<const std::uint8_t> bytes) noexcept {
    if (!is_added_key(plan, key)) {
        return false;
    }
    struct Piece {
        std::size_t at = 0;
        std::size_t size = 0;
    };
    Piece pieces[32]{};
    std::size_t count = 0;
    std::uint64_t need = 0;
    for (const PoolPlan::Span& span : plan.spans) {
        if (span.key != key) {
            continue;
        }
        if (count == 32u || !span_in_region(plan, span) ||
            need > std::numeric_limits<std::uint64_t>::max() - span.size) {
            return false;
        }
        need += span.size;
        pieces[count++] = Piece{static_cast<std::size_t>(span.at), static_cast<std::size_t>(span.size)};
    }
    if (need == 0u || need != static_cast<std::uint64_t>(bytes.size())) {
        return false;
    }
    std::size_t cursor = 0;
    for (std::size_t i = 0; i < count; ++i) {
        if (pieces[i].size != 0u) {
            std::memcpy(plan.region.data() + pieces[i].at, bytes.data() + cursor, pieces[i].size);
        }
        cursor += pieces[i].size;
    }
    return true;
}

std::string plan_pool(const StockPool& stock, const std::string& rel, bool in_pack,
                      const std::vector<const DgtexItem*>& items, PoolPlan& out,
                      std::vector<std::string>& log) {
    const std::uint32_t n = stock.textures;
    if (stock.chunk_count < 3u || stock.chunk_count > 4000000u) {
        return "impossible chunk count";
    }
    if (n == 0u || n > 1000000u) {
        return "impossible texture count";
    }
    if (stock.records.size() != static_cast<std::size_t>(n) * 16u ||
        stock.keys.size() != static_cast<std::size_t>(n) ||
        stock.chunks.size() != static_cast<std::size_t>(stock.chunk_count)) {
        return "the stock directory sizes do not match its header";
    }
    for (std::uint32_t i = 1; i < n; ++i) {
        if (stock.keys[i] <= stock.keys[i - 1]) {
            return "the pool's keys are not sorted";
        }
    }

    out = PoolPlan{};
    out.rel = rel;
    out.in_pack = in_pack;
    out.file_size = stock.file_size;
    out.virtual_size = stock.virtual_size;
    out.etpf = stock.etpf;
    out.size_word = stock.size_word;
    out.after_chunks = stock.after_chunks;
    out.chunk_count = stock.chunk_count;
    out.header = stock.header;
    out.records = stock.records;
    out.keys = stock.keys;
    out.stock_chunks = stock.chunks;

    // Replaced textures keep their index places; added ones are appended in key order.
    std::vector<const DgtexItem*> ordered;
    ordered.reserve(items.size());
    for (const DgtexItem* item : items) {
        if (item != nullptr) {
            ordered.push_back(item);
        }
    }
    std::stable_sort(ordered.begin(), ordered.end(), [](const DgtexItem* a, const DgtexItem* b) {
        if (a->action != b->action) {
            return static_cast<std::uint32_t>(a->action) < static_cast<std::uint32_t>(b->action);
        }
        return a->key < b->key;
    });

    out.new_chunks.assign(stock.chunks.begin(), stock.chunks.end() - 1);
    std::uint64_t va = stock.virtual_size;
    const auto file_of = [&](std::uint64_t v) { return out.file_size + (v - out.virtual_size); };

    for (const DgtexItem* item : ordered) {
        if (item->pieces.empty() || item->pieces.size() > 32u) {
            return "a texture item has a bad piece list";
        }
        std::uint64_t piece_sum = 0;
        for (std::uint32_t piece : item->pieces) {
            if (piece == 0u || (piece % 4096u) != 0u) {
                return "a texture item piece is not a whole number of 4 KiB pages";
            }
            piece_sum += piece;
        }
        if (piece_sum != item->data.size()) {
            return "a texture item's pieces do not add up to its data";
        }
        if (item->align != 4096u && item->align != 65536u) {
            return "a texture item has a bad alignment";
        }

        std::size_t idx = 0;
        if (item->action == DgtexAction::Replace) {
            const auto at = std::lower_bound(out.keys.begin(), out.keys.begin() + n, item->key);
            if (at == out.keys.begin() + n || *at != item->key) {
                log.push_back(format("  %s: the key %016llX is not in this pool; skipped",
                                     item->file_name.c_str(), static_cast<unsigned long long>(item->key)));
                continue;
            }
            idx = static_cast<std::size_t>(at - out.keys.begin());
            if (std::memcmp(out.records.data() + idx * 16u, item->record.data(), 8) != 0) {
                log.push_back(format("  %s: note: its size or format differs from the game's texture; using the file's",
                                     item->file_name.c_str()));
            }
            ++out.replaced;
        } else {
            if (item->key <= out.keys.back()) {
                log.push_back(format("  %s: the new key %016llX does not sort after the pool's last key; skipped "
                                     "(remake it with scripts/stream-texture)",
                                     item->file_name.c_str(), static_cast<unsigned long long>(item->key)));
                continue;
            }
            idx = out.keys.size();
            out.keys.push_back(item->key);
            out.records.resize(out.records.size() + 16u, 0u);
            ++out.added;
        }

        if (va > std::numeric_limits<std::uint64_t>::max() - (static_cast<std::uint64_t>(item->align) - 1u)) {
            return "the new data does not fit in the pool's address space";
        }
        const std::uint64_t aligned = (va + static_cast<std::uint64_t>(item->align) - 1u) / item->align * item->align;
        if (piece_sum > std::numeric_limits<std::uint64_t>::max() - aligned ||
            !fits_pool_extent(out.file_size, out.virtual_size, aligned + piece_sum)) {
            return "the new data does not fit in the pool's address space";
        }
        if (aligned != va) {  // zero gap so the texture starts on its tile size
            out.new_chunks.push_back(chunk_word(file_of(va), va));
            va = aligned;
        }

        std::array<std::uint8_t, 16> rec = item->record;
        std::uint32_t address_word = 0;
        std::memcpy(&address_word, rec.data() + 8, 4);
        address_word = (address_word & ~0x1FFFFFu) | static_cast<std::uint32_t>(va / 4096u);
        std::memcpy(rec.data() + 8, &address_word, 4);
        std::memcpy(out.records.data() + idx * 16u, rec.data(), rec.size());

        const std::size_t offset = static_cast<std::size_t>(va - out.virtual_size);
        if (out.region.size() < offset) {
            out.region.resize(offset, 0u);
        }
        out.spans.push_back(PoolPlan::Span{static_cast<std::uint64_t>(out.region.size()),
                                            static_cast<std::uint64_t>(item->data.size()),
                                            item->key});
        out.region.insert(out.region.end(), item->data.begin(), item->data.end());
        log.push_back(format("  %s %016llX (texture %zu) from %s: %zu bytes at address 0x%llX",
                             item->action == DgtexAction::Replace ? "replacing" : "adding",
                             static_cast<unsigned long long>(item->key), idx, item->file_name.c_str(),
                             item->data.size(), static_cast<unsigned long long>(va)));
        for (std::uint32_t piece : item->pieces) {
            out.new_chunks.push_back(chunk_word(file_of(va), va));
            va += piece;
        }
    }

    if (out.replaced + out.added == 0u) {
        return "nothing to do";
    }
    if (va / 4096u > 0x1FFFFFu || file_of(va) / 256u > 0x3FFFFFFu) {
        return "the new data does not fit in the pool's address space";
    }
    out.new_virtual_size = va;
    out.region.resize(static_cast<std::size_t>(va - out.virtual_size), 0u);
    const std::uint64_t end = stock.chunks.back();
    out.new_chunks.push_back(chunk_word(file_of(va), va) | (end & ~((1ull << 52) - 1u)) | (end & (15ull << 26)));

    // The texture-set resolver packs the pool index above a 15-bit slot
    // (1.0.2.1 RVA 0x513FF10). Never let an append alias a different slot.
    if (out.added != 0 && out.keys.size() > 0x8000u) {
        return "the added texture index does not fit in a texture-set reference";
    }
    const std::uint32_t count = n + out.added;
    // +12 is a skip after the keys (0x3BDD5F4), independent of the 16-byte
    // records. No extra metadata is served there for added textures.
    std::memcpy(out.header.data() + 8, &count, 4);
    out.textures = count;
    log.push_back(format("  pool ready: %u replaced, %u added, %zu bytes of new data, chunk table %u -> %zu words",
                         out.replaced, out.added, out.region.size(), stock.chunk_count, out.new_chunks.size()));
    return {};
}

std::string plan_all(const std::vector<NamedDgtex>& files, const StockPoolReader& reader,
                     std::vector<PoolPlan>& plans, std::vector<std::string>& log) {
    plans.clear();
    if (files.empty()) {
        return "no texture files";
    }

    struct Entry {
        const NamedDgtex* file = nullptr;
        std::string rel;
        std::string pool_low;
        bool active = true;
    };
    struct PoolKey {
        std::string pool_low;
        std::uint64_t key = 0;
        bool operator==(const PoolKey& other) const noexcept {
            return key == other.key && pool_low == other.pool_low;
        }
    };
    struct PoolKeyHash {
        std::size_t operator()(const PoolKey& pk) const noexcept {
            const std::size_t h1 = std::hash<std::string>{}(pk.pool_low);
            const std::size_t h2 = std::hash<std::uint64_t>{}(pk.key);
            return h1 ^ (h2 + 0x9E3779B97F4A7C15ull + (h1 << 6u) + (h1 >> 2u));
        }
    };
    std::vector<Entry> entries;
    entries.reserve(files.size());
    std::unordered_map<PoolKey, std::size_t, PoolKeyHash> active_by_key;
    active_by_key.reserve(files.size());
    for (const NamedDgtex& file : files) {
        std::string rel = normalize_pool_rel(file.item.pool_rel);
        std::string pool_low = lower_ascii(rel);
        PoolKey lookup{pool_low, file.item.key};
        const auto it = active_by_key.find(lookup);
        if (it != active_by_key.end()) {
            Entry& previous = entries[it->second];
            log.push_back(format("%s and %s both change %016llX; using %s", previous.file->file.c_str(),
                                 file.file.c_str(), static_cast<unsigned long long>(file.item.key),
                                 file.file.c_str()));
            previous.active = false;
            it->second = entries.size();
        } else {
            active_by_key.emplace(std::move(lookup), entries.size());
        }
        entries.push_back(Entry{&file, std::move(rel), std::move(pool_low), true});
    }

    struct Group {
        std::string rel;
        std::string rel_low;
        std::vector<const DgtexItem*> items;
    };
    std::vector<Group> groups;
    std::unordered_map<std::string, std::size_t> group_index;
    for (const Entry& entry : entries) {
        if (!entry.active) {
            continue;
        }
        auto it = group_index.find(entry.pool_low);
        if (it == group_index.end()) {
            const std::size_t idx = groups.size();
            group_index.emplace(entry.pool_low, idx);
            groups.push_back(Group{entry.rel, entry.pool_low, {}});
            groups[idx].items.push_back(&entry.file->item);
        } else {
            groups[it->second].items.push_back(&entry.file->item);
        }
    }

    for (const Group& group : groups) {
        log.push_back(group.rel + ":");
        StockPool stock;
        const std::string why = reader(group.rel, stock);
        if (!why.empty()) {
            log.push_back("  NOT changing this pool: " + why);
            continue;
        }
        PoolPlan plan;
        const bool in_pack = group.rel_low.rfind("pack\\", 0) == 0;
        const std::string err = plan_pool(stock, group.rel, in_pack, group.items, plan, log);
        if (!err.empty()) {
            log.push_back("  NOT changing this pool: " + err);
            continue;
        }
        plans.push_back(std::move(plan));
    }
    return plans.empty() ? std::string("no pool could be changed") : std::string();
}

}  // namespace vise_textures
