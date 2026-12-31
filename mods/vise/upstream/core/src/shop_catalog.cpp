#include <vise/shop_catalog.hpp>

#include <algorithm>
#include <cstring>
#include <limits>

namespace vise::core {

namespace {

bool item_matches_filter(uint32_t filter_mask_match, uint32_t filter_tag_mask) noexcept
{
    if (filter_mask_match == 0u) {
        return true;
    }
    return (filter_tag_mask & filter_mask_match) == filter_mask_match;
}

bool hash_present_in(const uint32_t* hashes, std::size_t count, uint32_t target) noexcept
{
    if (hashes == nullptr || count == 0u)
        return false;
    for (std::size_t i = 0u; i < count; ++i) {
        if (hashes[i] == target) {
            return true;
        }
    }
    return false;
}

uint32_t* read_slot_ptr(const void* slot_base) noexcept
{
    const auto* bytes = static_cast<const uint8_t*>(slot_base);
    uint32_t* ptr = nullptr;
    std::memcpy(&ptr, bytes + kItemDbCollectionSlotHashesOffset, sizeof(ptr));
    return ptr;
}

uint16_t read_slot_count(const void* slot_base) noexcept
{
    const auto* bytes = static_cast<const uint8_t*>(slot_base);
    uint16_t count = 0u;
    std::memcpy(&count, bytes + kItemDbCollectionSlotCountOffset, sizeof(count));
    return count;
}

void write_slot_ptr(void* slot_base, uint32_t* ptr) noexcept
{
    auto* bytes = static_cast<uint8_t*>(slot_base);
    std::memcpy(bytes + kItemDbCollectionSlotHashesOffset, &ptr, sizeof(ptr));
}

void write_slot_count(void* slot_base, uint16_t count) noexcept
{
    auto* bytes = static_cast<uint8_t*>(slot_base);
    std::memcpy(bytes + kItemDbCollectionSlotCountOffset, &count, sizeof(count));
}

} // namespace

bool shop_catalog_prologue_matches(const void* code,
                                   std::size_t code_size,
                                   const std::array<uint8_t, 16>& expected) noexcept
{
    if (code == nullptr || code_size < expected.size()) {
        return false;
    }
    return std::memcmp(code, expected.data(), expected.size()) == 0;
}

bool shop_catalog_prologue_matches(const void* code,
                                   const std::array<uint8_t, 16>& expected) noexcept
{
    return shop_catalog_prologue_matches(code, expected.size(), expected);
}

ShopCatalogManager::ShopCatalogManager() noexcept
{
    api_table_.size = static_cast<uint32_t>(sizeof(vise_shop_catalog_api_v1));
    api_table_.version = VISE_SHOP_CATALOG_API_VERSION;
    api_table_.ctx = this;
    api_table_.add_item = &ShopCatalogManager::api_add_item;
    api_table_.remove_item = &ShopCatalogManager::api_remove_item;
    api_table_.clear_owner = &ShopCatalogManager::api_clear_owner;
    api_table_.is_available = &ShopCatalogManager::api_is_available;
    api_table_.get_observed_count = &ShopCatalogManager::api_get_observed_count;
    api_table_.observed_collections = &ShopCatalogManager::api_observed_collections;
}

static_assert(VISE_SHOP_OBSERVED_FILTER_BYTES == kItemDbFilterBytesSize);
static_assert(VISE_SHOP_OBSERVED_MAX == ShopCatalogManager::max_observed_collections);
static_assert(VISE_SHOP_OBSERVED_SAMPLE_MAX == ShopCatalogManager::max_sample_hashes);

ShopCatalogManager::~ShopCatalogManager() noexcept = default;

vise_status_t ShopCatalogManager::add_item(const ShopItemRegistration& registration) noexcept
{
    if (registration.item_hash == 0u) {
        return VISE_ERR_INVALID_ARG;
    }

    std::lock_guard<std::mutex> lock(mutex_);

    for (auto& existing : items_) {
        if (existing.owner_tag == registration.owner_tag &&
            existing.item_hash == registration.item_hash) {
            existing = registration;
            return VISE_OK;
        }
    }

    if (items_.size() >= max_custom_items) {
        return VISE_ERR_OUT_OF_MEMORY;
    }

    try {
        items_.push_back(registration);
    } catch (...) {
        return VISE_ERR_OUT_OF_MEMORY;
    }

    return VISE_OK;
}

vise_status_t ShopCatalogManager::remove_item(uint64_t owner_tag, uint32_t item_hash) noexcept
{
    if (item_hash == 0u) {
        return VISE_ERR_INVALID_ARG;
    }

    std::lock_guard<std::mutex> lock(mutex_);
    const auto it = std::find_if(items_.begin(), items_.end(),
                                 [owner_tag, item_hash](const ShopItemRegistration& item) {
                                     return item.owner_tag == owner_tag &&
                                            item.item_hash == item_hash;
                                 });
    if (it == items_.end()) {
        return VISE_ERR_NOT_FOUND;
    }
    items_.erase(it);
    return VISE_OK;
}

uint32_t ShopCatalogManager::clear_owner(uint64_t owner_tag) noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    const std::size_t before = items_.size();
    items_.erase(std::remove_if(items_.begin(), items_.end(),
                                [owner_tag](const ShopItemRegistration& item) {
                                    return item.owner_tag == owner_tag;
                                }),
                 items_.end());
    return static_cast<uint32_t>(before - items_.size());
}

void ShopCatalogManager::clear_all() noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    items_.clear();
    for (auto& slot : slots_) {
        slot.buffer.clear();
        slot.last_slot_base = nullptr;
        slot.original_ptr = nullptr;
        slot.original_count = 0u;
        slot.patched = false;
    }
    for (auto& obs : observed_) {
        obs = ObservedShopCollection{};
    }
    observed_head_ = 0u;
    observed_count_ = 0u;
    observed_sequence_ = 0u;
}

ShopSlotApplyResult ShopCatalogManager::apply_to_collection_slot(
    void* slot_base,
    std::size_t slot_index,
    uint32_t filter_tag_mask) noexcept
{
    ShopSlotApplyResult result{};
    if (slot_base == nullptr || slot_index >= collection_slot_count) {
        return result;
    }

    std::lock_guard<std::mutex> lock(mutex_);

    auto& slot = slots_[slot_index];
    uint32_t* current_ptr = read_slot_ptr(slot_base);
    uint16_t current_count = read_slot_count(slot_base);

    // Determine the stock baseline without mutating or losing the game's original pointer.
    uint32_t* stock_ptr = current_ptr;
    uint16_t stock_count = current_count;
    if (slot.patched && slot.last_slot_base == slot_base &&
        !slot.buffer.empty() && current_ptr == slot.buffer.data()) {
        stock_ptr = slot.original_ptr;
        stock_count = slot.original_count;
    }

    if (stock_ptr == nullptr || stock_count == 0u) {
        return result;
    }

    result.stock_count = stock_count;
    result.final_count = stock_count;

    if (items_.empty()) {
        return result;
    }

    // Collect matching custom hashes not already present in the stock slot or queued list.
    std::vector<uint32_t> to_append;
    try {
        for (const auto& item : items_) {
            if (item.item_hash == 0u || !item_matches_filter(item.filter_mask_match, filter_tag_mask)) {
                continue;
            }
            if (hash_present_in(stock_ptr, stock_count, item.item_hash)) {
                continue;
            }
            if (hash_present_in(to_append.data(), to_append.size(), item.item_hash)) {
                continue;
            }
            const std::size_t projected = static_cast<std::size_t>(stock_count) + to_append.size() + 1u;
            if (projected > static_cast<std::size_t>(std::numeric_limits<uint16_t>::max())) {
                break;
            }
            to_append.push_back(item.item_hash);
        }

        if (to_append.empty()) {
            return result;
        }

        std::vector<uint32_t> next_buffer;
        next_buffer.reserve(static_cast<std::size_t>(stock_count) + to_append.size());
        next_buffer.insert(next_buffer.end(), stock_ptr, stock_ptr + stock_count);
        next_buffer.insert(next_buffer.end(), to_append.begin(), to_append.end());

        slot.buffer = std::move(next_buffer);
        slot.last_slot_base = slot_base;
        slot.original_ptr = stock_ptr;
        slot.original_count = stock_count;
        slot.patched = true;
    } catch (...) {
        return result;
    }

    const auto new_count = static_cast<uint16_t>(slot.buffer.size());
    write_slot_ptr(slot_base, slot.buffer.data());
    write_slot_count(slot_base, new_count);

    result.applied = true;
    result.injected_count = static_cast<uint16_t>(to_append.size());
    result.final_count = new_count;
    return result;
}

bool ShopCatalogManager::restore_collection_slot(void* slot_base, std::size_t slot_index) noexcept
{
    if (slot_base == nullptr || slot_index >= collection_slot_count) {
        return false;
    }

    std::lock_guard<std::mutex> lock(mutex_);
    auto& slot = slots_[slot_index];
    if (!slot.patched) {
        return false;
    }

    const uint32_t* current_ptr = read_slot_ptr(slot_base);
    bool restored = false;
    if (!slot.buffer.empty() && current_ptr == slot.buffer.data()) {
        write_slot_ptr(slot_base, slot.original_ptr);
        write_slot_count(slot_base, slot.original_count);
        restored = true;
    }

    slot.patched = false;
    slot.last_slot_base = nullptr;
    slot.original_ptr = nullptr;
    slot.original_count = 0u;
    slot.buffer.clear();
    return restored;
}

uint32_t ShopCatalogManager::restore_pool(void* pool_base) noexcept
{
    if (pool_base == nullptr) {
        return 0u;
    }

    auto* base = static_cast<uint8_t*>(pool_base);
    uint32_t restored_count = 0u;
    for (std::size_t i = 0u; i < collection_slot_count; ++i) {
        if (restore_collection_slot(base + i * kItemDbCollectionSlotStride, i)) {
            ++restored_count;
        }
    }
    return restored_count;
}

bool ShopCatalogManager::is_force_unlocked(uint32_t item_hash) const noexcept
{
    if (item_hash == 0u) {
        return false;
    }

    std::lock_guard<std::mutex> lock(mutex_);
    for (const auto& item : items_) {
        if (item.item_hash == item_hash && item.force_unlock) {
            return true;
        }
    }
    return false;
}

bool ShopCatalogManager::lookup_price_override(uint32_t item_hash, int32_t& out_price) const noexcept
{
    if (item_hash == 0u) {
        return false;
    }

    std::lock_guard<std::mutex> lock(mutex_);
    for (auto it = items_.rbegin(); it != items_.rend(); ++it) {
        if (it->item_hash == item_hash && it->price_override >= 0) {
            out_price = it->price_override;
            return true;
        }
    }
    return false;
}

int32_t ShopCatalogManager::get_price_override(uint32_t item_hash) const noexcept
{
    int32_t price = -1;
    if (!lookup_price_override(item_hash, price)) {
        return -1;
    }
    return price;
}

namespace {

void write_observed_record(vise_shop_observed_collection_v1& dst,
                           const ObservedShopCollection& src) noexcept
{
    dst.collection_id = src.slot_index;
    dst.filter_hash = src.filter_tag_mask;
    dst.item_count = src.stock_count;
    dst.sample_count = src.sample_count;
    dst.reserved0 = 0u;
    dst.sequence = src.sequence;
    std::memcpy(dst.filter_bytes, src.filter_bytes.data(), sizeof(dst.filter_bytes));
    std::memcpy(dst.sample_hashes, src.sample_hashes.data(), sizeof(dst.sample_hashes));
}

} // namespace

vise_status_t ShopCatalogManager::copy_observed_collections(
    vise_shop_observed_collection_v1* out,
    uint32_t cap,
    uint32_t* out_count) const noexcept
{
    if (out_count == nullptr) {
        return VISE_ERR_INVALID_ARG;
    }
    if (cap > 0u && out == nullptr) {
        return VISE_ERR_INVALID_ARG;
    }
    if (cap == 0u) {
        *out_count = 0u;
        return VISE_OK;
    }

    const uint32_t limit = cap < static_cast<uint32_t>(max_observed_collections)
                               ? cap
                               : static_cast<uint32_t>(max_observed_collections);
    std::array<ObservedShopCollection, max_observed_collections> local{};
    std::size_t copied = 0u;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        if (observed_count_ == 0u) {
            *out_count = 0u;
            return VISE_OK;
        }
        const std::size_t available = observed_count_;
        copied = static_cast<std::size_t>(limit) < available ? static_cast<std::size_t>(limit)
                                                             : available;
        const std::size_t skip = available - copied;
        const std::size_t oldest =
            (observed_count_ == max_observed_collections) ? observed_head_ : 0u;
        for (std::size_t i = 0u; i < copied; ++i) {
            const std::size_t pos = (oldest + skip + i) % max_observed_collections;
            local[i] = observed_[pos];
        }
    }

    const auto record_size = static_cast<uint32_t>(sizeof(vise_shop_observed_collection_v1));
    for (std::size_t i = 0u; i < copied; ++i) {
        if (out[i].size < record_size) {
            return VISE_ERR_ABI_MISMATCH;
        }
    }
    for (std::size_t i = 0u; i < copied; ++i) {
        write_observed_record(out[i], local[i]);
    }
    *out_count = static_cast<uint32_t>(copied);
    return VISE_OK;
}

void ShopCatalogManager::record_observed_collection(std::size_t slot_index,
                                                    const uint8_t* filter_bytes_48,
                                                    std::size_t filter_bytes_len,
                                                    uint16_t stock_count,
                                                    const uint32_t* sample_hashes,
                                                    std::size_t sample_count,
                                                    uint32_t filter_tag_mask) noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);

    ObservedShopCollection entry{};
    entry.sequence = ++observed_sequence_;
    entry.slot_index = static_cast<uint32_t>(slot_index);
    entry.filter_tag_mask = filter_tag_mask;
    entry.stock_count = stock_count;

    if (filter_bytes_48 != nullptr && filter_bytes_len > 0u) {
        const std::size_t copy_len = std::min(filter_bytes_len, entry.filter_bytes.size());
        std::memcpy(entry.filter_bytes.data(), filter_bytes_48, copy_len);
    }

    if (sample_hashes != nullptr && sample_count > 0u) {
        const std::size_t copy_samples = std::min(sample_count, entry.sample_hashes.size());
        std::memcpy(entry.sample_hashes.data(), sample_hashes, copy_samples * sizeof(uint32_t));
        entry.sample_count = static_cast<uint16_t>(copy_samples);
    }

    observed_[observed_head_] = entry;
    observed_head_ = (observed_head_ + 1u) % max_observed_collections;
    if (observed_count_ < max_observed_collections) {
        ++observed_count_;
    }
}

void ShopCatalogManager::record_observed_collection(std::size_t slot_index,
                                                    const uint8_t* filter_bytes_48,
                                                    uint16_t stock_count,
                                                    const uint32_t* sample_hashes,
                                                    std::size_t sample_count,
                                                    uint32_t filter_tag_mask) noexcept
{
    record_observed_collection(slot_index,
                               filter_bytes_48,
                               filter_bytes_48 != nullptr ? kItemDbFilterBytesSize : 0u,
                               stock_count,
                               sample_hashes,
                               sample_count,
                               filter_tag_mask);
}

std::size_t ShopCatalogManager::observed_count() const noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    return observed_count_;
}

uint64_t ShopCatalogManager::total_observed() const noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    return observed_sequence_;
}

bool ShopCatalogManager::get_observed(std::size_t index, ObservedShopCollection& out) const noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    if (index >= observed_count_) {
        return false;
    }
    const std::size_t oldest = (observed_count_ == max_observed_collections) ? observed_head_ : 0u;
    const std::size_t pos = (oldest + index) % max_observed_collections;
    out = observed_[pos];
    return true;
}

bool ShopCatalogManager::get_latest_observed(ObservedShopCollection& out) const noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    if (observed_count_ == 0u) {
        return false;
    }
    const std::size_t latest = (observed_head_ + max_observed_collections - 1u) % max_observed_collections;
    out = observed_[latest];
    return true;
}

std::size_t ShopCatalogManager::item_count() const noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    return items_.size();
}

std::size_t ShopCatalogManager::owner_item_count(uint64_t owner_tag) const noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    std::size_t count = 0u;
    for (const auto& item : items_) {
        if (item.owner_tag == owner_tag) {
            ++count;
        }
    }
    return count;
}

void ShopCatalogManager::set_available(bool available) noexcept
{
    available_.store(available, std::memory_order_release);
}

bool ShopCatalogManager::is_available() const noexcept
{
    return available_.load(std::memory_order_acquire);
}

const vise_shop_catalog_api_v1* ShopCatalogManager::api() noexcept
{
    return &api_table_;
}

vise_status_t VISE_CALL ShopCatalogManager::api_add_item(void* ctx,
                                                         uint64_t owner_tag,
                                                         const vise_shop_item_v1* item) noexcept
{
    if (ctx == nullptr || item == nullptr) {
        return VISE_ERR_INVALID_ARG;
    }
    if (item->size < sizeof(vise_shop_item_v1)) {
        return VISE_ERR_ABI_MISMATCH;
    }

    ShopItemRegistration reg{};
    reg.item_hash = item->item_hash;
    reg.owner_tag = owner_tag;
    reg.filter_mask_match = item->filter_mask_match;
    reg.price_override = item->price_override;
    reg.force_unlock = (item->force_unlock != 0u);
    reg.category_hash = item->category_hash;
    return static_cast<ShopCatalogManager*>(ctx)->add_item(reg);
}

vise_status_t VISE_CALL ShopCatalogManager::api_remove_item(void* ctx,
                                                            uint64_t owner_tag,
                                                            uint32_t item_hash) noexcept
{
    if (ctx == nullptr) {
        return VISE_ERR_INVALID_ARG;
    }
    return static_cast<ShopCatalogManager*>(ctx)->remove_item(owner_tag, item_hash);
}

uint32_t VISE_CALL ShopCatalogManager::api_clear_owner(void* ctx, uint64_t owner_tag) noexcept
{
    if (ctx == nullptr) {
        return 0u;
    }
    return static_cast<ShopCatalogManager*>(ctx)->clear_owner(owner_tag);
}

int32_t VISE_CALL ShopCatalogManager::api_is_available(void* ctx) noexcept
{
    if (ctx == nullptr) {
        return 0;
    }
    return static_cast<ShopCatalogManager*>(ctx)->is_available() ? 1 : 0;
}

uint32_t VISE_CALL ShopCatalogManager::api_get_observed_count(void* ctx) noexcept
{
    if (ctx == nullptr) {
        return 0u;
    }
    return static_cast<uint32_t>(static_cast<ShopCatalogManager*>(ctx)->observed_count());
}

vise_status_t VISE_CALL ShopCatalogManager::api_observed_collections(
    void* ctx,
    vise_shop_observed_collection_v1* out,
    uint32_t cap,
    uint32_t* out_count) noexcept
{
    if (ctx == nullptr) {
        return VISE_ERR_INVALID_ARG;
    }
    return static_cast<const ShopCatalogManager*>(ctx)->copy_observed_collections(out, cap, out_count);
}

} // namespace vise::core
