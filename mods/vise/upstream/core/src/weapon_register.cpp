#include <vise/weapon_register.hpp>

#include <algorithm>
#include <atomic>
#include <cstring>
#include <limits>
#include <new>
#include <utility>

namespace vise::core {
namespace {

constexpr uintptr_t kLowestUserAddress = 0x10000u;
constexpr uintptr_t kHighestUserAddress = 0x00007FFFFFFEFFFFull;

struct OffsetPair {
    uint32_t key = 0;
    uint32_t offset = 0;
};

template <typename T>
T read_at(const void* pointer, size_t offset = 0) noexcept
{
    T value{};
    std::memcpy(&value, static_cast<const uint8_t*>(pointer) + offset, sizeof(T));
    return value;
}

template <typename T>
void write_at(void* pointer, size_t offset, T value) noexcept
{
    std::memcpy(static_cast<uint8_t*>(pointer) + offset, &value, sizeof(T));
}

bool sane_ptr(const void* pointer) noexcept
{
    const auto address = reinterpret_cast<uintptr_t>(pointer);
    return pointer != nullptr && address >= kLowestUserAddress && address <= kHighestUserAddress &&
           (address & 3u) == 0u;
}

bool valid_text(const char* text) noexcept
{
    if (text == nullptr || text[0] == '\0')
        return true;
    size_t length = 0;
    while (length < 256u && text[length] != '\0') {
        const auto byte = static_cast<unsigned char>(text[length]);
        if (byte < 0x20u || byte == 0x7Fu)
            return false;
        ++length;
    }
    return length != 0u && length <= 255u;
}

std::unique_ptr<char[]> copy_text(const char* text)
{
    if (text == nullptr || text[0] == '\0')
        return nullptr;
    const size_t length = std::strlen(text);
    auto buffer = std::make_unique<char[]>(length + 1u);
    std::memcpy(buffer.get(), text, length + 1u);
    return buffer;
}

bool header_ready(const WeaponCatalogHeader* header) noexcept
{
    if (!header || !sane_ptr(header))
        return false;
    // atomic_ref on the u64 offsets word needs 8-byte alignment.
    if ((reinterpret_cast<uintptr_t>(header) & 7u) != 0u)
        return false;
    if (header->capacity > kWeaponMaxCatalogRows || header->count > header->capacity)
        return false;
    if (header->count > 0u && header->offsets == 0u)
        return false;
    if (header->offsets != 0u && (header->offsets & 3u) != 0u)
        return false;
    return true;
}

uint8_t* entry_at(const WeaponTablesView& view, uint32_t offset) noexcept
{
    if (offset == 0u || view.db_base == nullptr)
        return nullptr;
    return view.db_base + static_cast<size_t>(offset);
}

uint8_t* find_entry(const WeaponTablesView& view, const WeaponCatalogHeader* header, uint32_t key) noexcept
{
    if (!header_ready(header) || key == 0u)
        return nullptr;
    const auto* offsets = reinterpret_cast<const uint32_t*>(static_cast<uintptr_t>(header->offsets));
    if (header->count > 0u && !sane_ptr(offsets))
        return nullptr;
    for (uint32_t i = 0; i < header->count; ++i) {
        uint8_t* entry = entry_at(view, read_at<uint32_t>(offsets + i));
        if (!entry || !sane_ptr(entry))
            continue;
        if (read_at<uint32_t>(entry, kWeaponEntryKey) == key &&
            read_at<uint8_t>(entry, kWeaponEntryValid) != 0u)
            return entry;
    }
    return nullptr;
}

bool catalog_contains_entry(const WeaponTablesView& view, const WeaponCatalogHeader* header,
                            const uint8_t* wanted) noexcept
{
    if (!header_ready(header) || !wanted)
        return false;
    const auto* offsets = reinterpret_cast<const uint32_t*>(static_cast<uintptr_t>(header->offsets));
    if (header->count > 0u && !sane_ptr(offsets))
        return false;
    for (uint32_t i = 0; i < header->count; ++i) {
        uint8_t* entry = entry_at(view, read_at<uint32_t>(offsets + i));
        if (entry == wanted)
            return true;
    }
    return false;
}

bool entry_offset(const WeaponTablesView& view, const uint8_t* entry, uint32_t& offset) noexcept
{
    if (!view.db_base || !entry)
        return false;
    const auto base = reinterpret_cast<uintptr_t>(view.db_base);
    const auto address = reinterpret_cast<uintptr_t>(entry);
    if (address <= base)
        return false;
    const auto delta = address - base;
    if (delta > std::numeric_limits<uint32_t>::max())
        return false;
    offset = static_cast<uint32_t>(delta);
    return offset != 0u;
}

// Builds the new sorted offset array for `header` with `new_entry` added at
// `new_key`. Caller publishes it after both catalogs are ready.
bool prepare_offsets(const WeaponTablesView& view, const WeaponCatalogHeader* header,
                     uint8_t* new_entry, uint32_t new_key, uint32_t& out_count,
                     uint32_t*& out_offsets)
{
    if (!header_ready(header) || !view.alloc || !new_entry)
        return false;
    if (header->count >= kWeaponMaxCatalogRows)
        return false;
    uint32_t new_offset = 0u;
    if (!entry_offset(view, new_entry, new_offset))
        return false;

    const size_t count = static_cast<size_t>(header->count) + 1u;
    std::vector<OffsetPair> rows;
    rows.reserve(count);
    const auto* offsets = reinterpret_cast<const uint32_t*>(static_cast<uintptr_t>(header->offsets));
    if (header->count > 0u && !sane_ptr(offsets))
        return false;
    for (uint32_t i = 0; i < header->count; ++i) {
        const uint32_t offset = read_at<uint32_t>(offsets + i);
        uint8_t* entry = entry_at(view, offset);
        // A hole or an unreadable row must not be dropped from the published table.
        if (!entry || !sane_ptr(entry))
            return false;
        OffsetPair row;
        row.key = read_at<uint32_t>(entry, kWeaponEntryKey);
        row.offset = offset;
        rows.push_back(row);
    }
    rows.push_back(OffsetPair{new_key, new_offset});
    std::stable_sort(rows.begin(), rows.end(),
                     [](const OffsetPair& a, const OffsetPair& b) { return a.key < b.key; });

    auto* fresh = static_cast<uint32_t*>(view.alloc(view.alloc_user, rows.size() * sizeof(uint32_t)));
    if (!fresh)
        return false;
    for (size_t i = 0; i < rows.size(); ++i)
        write_at<uint32_t>(fresh, i * sizeof(uint32_t), rows[i].offset);
    out_count = static_cast<uint32_t>(rows.size());
    out_offsets = fresh;
    return true;
}

void publish_header(WeaponCatalogHeader& header, uint64_t offsets, uint32_t count) noexcept
{
    std::atomic_ref<uint32_t>(header.capacity).store(count, std::memory_order_release);
    std::atomic_thread_fence(std::memory_order_release);
    std::atomic_ref<uint64_t>(header.offsets).store(offsets, std::memory_order_release);
    std::atomic_thread_fence(std::memory_order_release);
    std::atomic_ref<uint32_t>(header.count).store(count, std::memory_order_release);
    std::atomic_thread_fence(std::memory_order_release);
    header.dirty = 0u;
    header.needs_sort = 0u;
}

void publish_restore(WeaponCatalogHeader& header, uint64_t offsets, uint32_t count,
                     uint32_t capacity, uint8_t sorted, uint8_t dirty, uint8_t needs_sort) noexcept
{
    std::atomic_ref<uint32_t>(header.count).store(count, std::memory_order_release);
    std::atomic_thread_fence(std::memory_order_release);
    std::atomic_ref<uint64_t>(header.offsets).store(offsets, std::memory_order_release);
    std::atomic_thread_fence(std::memory_order_release);
    header.capacity = capacity;
    header.sorted = sorted;
    header.dirty = dirty;
    header.needs_sort = needs_sort;
}

struct HeaderSaved {
    uint64_t offsets = 0;
    uint32_t capacity = 0;
    uint32_t count = 0;
    uint8_t sorted = 0;
    uint8_t dirty = 0;
    uint8_t needs_sort = 0;
};

HeaderSaved save_header(const WeaponCatalogHeader& header) noexcept
{
    return HeaderSaved{header.offsets, header.capacity, header.count,
                       header.sorted, header.dirty, header.needs_sort};
}

void restore_header(WeaponCatalogHeader& header, const HeaderSaved& saved) noexcept
{
    publish_restore(header, saved.offsets, saved.count, saved.capacity, saved.sorted,
                    saved.dirty, saved.needs_sort);
}

bool snapshot_owns(const std::vector<uint64_t>& owned, uint64_t offsets) noexcept
{
    for (const uint64_t entry : owned) {
        if (entry == offsets)
            return true;
    }
    return false;
}

uint64_t rotl64(uint64_t value, int bits) noexcept
{
    return (value << bits) | (value >> (64 - bits));
}

uint64_t fmix64(uint64_t value) noexcept
{
    value ^= value >> 33;
    value *= 0xFF51AFD7ED558CCDu;
    value ^= value >> 33;
    value *= 0xC4CEB9FE1A85EC53u;
    value ^= value >> 33;
    return value;
}

uint64_t read_le64(const uint8_t* bytes, size_t count) noexcept
{
    uint64_t value = 0;
    for (size_t i = 0; i < count && i < 8u; ++i)
        value |= static_cast<uint64_t>(bytes[i]) << (8u * i);
    return value;
}

} // namespace

uint64_t weapon_mm3_64(const char* name) noexcept
{
    if (!name || name[0] == '\0')
        return 0u;
    const size_t raw_len = std::strlen(name);
    if (raw_len > 255u)
        return 0u;
    uint8_t data[256]{};
    for (size_t i = 0; i < raw_len; ++i) {
        unsigned char byte = static_cast<unsigned char>(name[i]);
        if (byte >= 'A' && byte <= 'Z')
            byte = static_cast<unsigned char>(byte - 'A' + 'a');
        else if (byte == '\\')
            byte = '/';
        data[i] = byte;
    }

    constexpr uint64_t c1 = 0x87C37B91114253D5ull;
    constexpr uint64_t c2 = 0x4CF5AD432745937Full;
    uint64_t h1 = 0u;
    uint64_t h2 = 0u;
    const size_t blocks = raw_len / 16u;
    for (size_t i = 0; i < blocks; ++i) {
        const uint8_t* block = data + i * 16u;
        uint64_t k1 = read_le64(block, 8u);
        uint64_t k2 = read_le64(block + 8u, 8u);
        k1 *= c1;
        k1 = rotl64(k1, 31);
        k1 *= c2;
        h1 ^= k1;
        h1 = rotl64(h1, 27);
        h1 += h2;
        h1 = h1 * 5u + 0x52DCE729u;
        k2 *= c2;
        k2 = rotl64(k2, 33);
        k2 *= c1;
        h2 ^= k2;
        h2 = rotl64(h2, 31);
        h2 += h1;
        h2 = h2 * 5u + 0x38495AB5u;
    }
    const size_t tail_len = raw_len - blocks * 16u;
    const uint8_t* tail = data + blocks * 16u;
    uint64_t k1 = tail_len > 0u ? read_le64(tail, std::min<size_t>(tail_len, 8u)) : 0u;
    uint64_t k2 = tail_len > 8u ? read_le64(tail + 8u, tail_len - 8u) : 0u;
    if (tail_len > 8u) {
        k2 *= c2;
        k2 = rotl64(k2, 33);
        k2 *= c1;
        h2 ^= k2;
    }
    if (tail_len > 0u) {
        k1 *= c1;
        k1 = rotl64(k1, 31);
        k1 *= c2;
        h1 ^= k1;
    }
    h1 ^= raw_len;
    h2 ^= raw_len;
    h1 += h2;
    h2 += h1;
    h1 = fmix64(h1);
    h2 = fmix64(h2);
    h1 += h2;
    return h1;
}

uint32_t weapon_replace_u64(uint8_t* data, size_t size, uint64_t from, uint64_t to) noexcept
{
    if (!data || from == 0u || to == 0u || from == to || size < 8u)
        return 0u;
    uint32_t replaced = 0u;
    for (size_t offset = 0; offset + 8u <= size; offset += 8u) {
        if (read_at<uint64_t>(data, offset) == from) {
            write_at<uint64_t>(data, offset, to);
            ++replaced;
        }
    }
    return replaced;
}

WeaponRegistry::~WeaponRegistry()
{
    release();
}

bool WeaponRegistry::enter() noexcept
{
    try {
        mutex_.lock();
        return true;
    } catch (...) {
        return false;
    }
}

void WeaponRegistry::leave() noexcept
{
    try {
        mutex_.unlock();
    } catch (...) {
    }
}

void WeaponRegistry::clear_registrations() noexcept
{
    for (uint32_t i = 0; i < count_; ++i)
        entries_[i] = Entry{};
    count_ = 0u;
}

void WeaponRegistry::restore_catalog(CatalogSnapshot& snapshot) noexcept
{
    if (!snapshot.captured || !snapshot.header)
        return;
    WeaponCatalogHeader& header = *snapshot.header;
    // Restore only when the live header still points at an array we made.
    if (snapshot_owns(snapshot.published_offsets, header.offsets)) {
        publish_restore(header, snapshot.original_offsets, snapshot.original_count,
                        snapshot.original_capacity, snapshot.original_sorted,
                        snapshot.original_dirty, snapshot.original_needs_sort);
    }
    snapshot.published_offsets.clear();
    snapshot.captured = false;
}

void WeaponRegistry::restore_entered(WeaponTablesView& view) noexcept
{
    (void)view;
    restore_catalog(weapon_catalog_);
    restore_catalog(spec_catalog_);
    clear_registrations();
}

void WeaponRegistry::release() noexcept
{
    if (!enter())
        return;
    restore_catalog(weapon_catalog_);
    restore_catalog(spec_catalog_);
    clear_registrations();
    leave();
}

bool WeaponRegistry::is_registered(uint32_t weapon_or_spec_hash) const noexcept
{
    try {
        std::lock_guard<std::recursive_mutex> lock(mutex_);
        if (weapon_or_spec_hash == 0u)
            return false;
        for (uint32_t i = 0; i < count_; ++i) {
            if (entries_[i].info.weapon_hash == weapon_or_spec_hash ||
                entries_[i].info.spec_hash == weapon_or_spec_hash)
                return true;
        }
        return false;
    } catch (...) {
        return false;
    }
}

uint32_t WeaponRegistry::registered_count() const noexcept
{
    try {
        std::lock_guard<std::recursive_mutex> lock(mutex_);
        return count_;
    } catch (...) {
        return 0u;
    }
}

vise_status_t WeaponRegistry::list_registered(WeaponInfoRecord* out, uint32_t cap,
                                              uint32_t* out_count) const noexcept
{
    try {
        std::lock_guard<std::recursive_mutex> lock(mutex_);
        if (!out_count)
            return VISE_ERR_INVALID_ARG;
        if (cap == 0u) {
            *out_count = 0u;
            return VISE_OK;
        }
        if (!out)
            return VISE_ERR_INVALID_ARG;
        const uint32_t limit = std::min(cap, kWeaponMaxCustom);
        const uint32_t n = std::min(count_, limit);
        for (uint32_t i = 0; i < n; ++i) {
            out[i] = entries_[i].info;
            out[i].label = entries_[i].label.get();
            out[i].icon_name = entries_[i].icon_name.get();
        }
        *out_count = n;
        return VISE_OK;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

vise_status_t WeaponRegistry::register_weapon(WeaponTablesView& view,
                                             const WeaponRegisterRequest& request,
                                             WeaponInfoRecord& out) noexcept
{
    if (!enter())
        return VISE_ERR_INTERNAL;
    struct Hold {
        WeaponRegistry* registry;
        ~Hold() { registry->leave(); }
    } hold{this};
    return register_entered(view, request, out);
}

vise_status_t WeaponRegistry::register_entered(WeaponTablesView& view,
                                              const WeaponRegisterRequest& request,
                                              WeaponInfoRecord& out) noexcept
{
    try {
        if (!view.db_base || !view.alloc || !header_ready(view.weapon_header) ||
            !header_ready(view.spec_header) || request.flags != 0u)
            return VISE_ERR_INVALID_ARG;
        const uint32_t weapon_hash = request.weapon_hash;
        const uint32_t spec_hash = request.spec_hash != 0u ? request.spec_hash : request.weapon_hash;
        if (weapon_hash == 0u || spec_hash == 0u || request.template_hash == 0u)
            return VISE_ERR_INVALID_ARG;
        if (!valid_text(request.label) || !valid_text(request.icon_name) ||
            !valid_text(request.template_icon_name))
            return VISE_ERR_INVALID_ARG;

        uint64_t icon_key = request.icon_key;
        if (icon_key == 0u && request.icon_name && request.icon_name[0] != '\0')
            icon_key = weapon_mm3_64(request.icon_name);
        uint64_t template_icon_key = request.template_icon_key;
        if (template_icon_key == 0u && request.template_icon_name &&
            request.template_icon_name[0] != '\0')
            template_icon_key = weapon_mm3_64(request.template_icon_name);
        if (template_icon_key == icon_key)
            icon_key = 0u; // identical key: nothing to swap

        // Resolve the stock template: a weaponspec hash or a weapon hash.
        uint8_t* template_spec = nullptr;
        uint8_t* template_weapon = nullptr;
        if (request.template_spec_hash != 0u) {
            template_spec = find_entry(view, view.spec_header, request.template_spec_hash);
            if (!template_spec)
                return VISE_ERR_NOT_FOUND;
            template_weapon = reinterpret_cast<uint8_t*>(
                static_cast<uintptr_t>(read_at<uint64_t>(template_spec, kWeaponEntryInfo)));
            if (!template_weapon || !catalog_contains_entry(view, view.weapon_header, template_weapon) ||
                read_at<uint8_t>(template_weapon, kWeaponEntryValid) == 0u)
                return VISE_ERR_NOT_FOUND;
        } else if ((template_spec = find_entry(view, view.spec_header, request.template_hash)) != nullptr) {
            template_weapon = reinterpret_cast<uint8_t*>(
                static_cast<uintptr_t>(read_at<uint64_t>(template_spec, kWeaponEntryInfo)));
            if (!template_weapon || !catalog_contains_entry(view, view.weapon_header, template_weapon) ||
                read_at<uint8_t>(template_weapon, kWeaponEntryValid) == 0u)
                return VISE_ERR_NOT_FOUND;
        } else if ((template_weapon = find_entry(view, view.weapon_header, request.template_hash)) != nullptr) {
            const auto* spec_offsets =
                reinterpret_cast<const uint32_t*>(static_cast<uintptr_t>(view.spec_header->offsets));
            if (view.spec_header->count > 0u && !sane_ptr(spec_offsets))
                return VISE_ERR_NOT_FOUND;
            for (uint32_t i = 0; i < view.spec_header->count && !template_spec; ++i) {
                uint8_t* entry = entry_at(view, read_at<uint32_t>(spec_offsets + i));
                if (!entry || !sane_ptr(entry))
                    continue;
                auto* base = reinterpret_cast<uint8_t*>(
                    static_cast<uintptr_t>(read_at<uint64_t>(entry, kWeaponEntryInfo)));
                if (base == template_weapon && read_at<uint8_t>(entry, kWeaponEntryValid) != 0u)
                    template_spec = entry;
            }
            if (!template_spec)
                return VISE_ERR_NOT_FOUND;
        } else {
            return VISE_ERR_NOT_FOUND;
        }
        if (!template_spec || !template_weapon || !sane_ptr(template_weapon) ||
            !sane_ptr(template_spec))
            return VISE_ERR_INVALID_ARG;

        const uint32_t template_weapon_hash = read_at<uint32_t>(template_weapon, kWeaponEntryKey);
        const uint32_t template_spec_hash = read_at<uint32_t>(template_spec, kWeaponEntryKey);
        if (template_weapon_hash == 0u || template_spec_hash == 0u)
            return VISE_ERR_INVALID_ARG;

        // Idempotent when the same triple was already registered.
        for (uint32_t i = 0; i < count_; ++i) {
            const WeaponInfoRecord& existing = entries_[i].info;
            if (existing.weapon_hash == weapon_hash) {
                if (existing.spec_hash != spec_hash ||
                    existing.template_weapon_hash != template_weapon_hash ||
                    existing.template_spec_hash != template_spec_hash)
                    return VISE_ERR_ALREADY_REGISTERED;
                out = existing;
                out.label = entries_[i].label.get();
                out.icon_name = entries_[i].icon_name.get();
                return VISE_OK;
            }
            if (existing.spec_hash == spec_hash)
                return VISE_ERR_ALREADY_REGISTERED;
        }
        if (find_entry(view, view.weapon_header, weapon_hash) != nullptr ||
            find_entry(view, view.spec_header, spec_hash) != nullptr)
            return VISE_ERR_ALREADY_REGISTERED;
        if (count_ >= kWeaponMaxCustom)
            return VISE_ERR_OUT_OF_MEMORY;

        // Clone the A (CWeaponInfo) and B (weaponspec) rows.
        auto* new_weapon = static_cast<uint8_t*>(view.alloc(view.alloc_user, kWeaponEntrySize));
        auto* new_spec = static_cast<uint8_t*>(view.alloc(view.alloc_user, kWeaponSpecEntrySize));
        if (!new_weapon || !new_spec)
            return VISE_ERR_OUT_OF_MEMORY;
        std::memset(new_weapon, 0, kWeaponEntrySize);
        std::memset(new_spec, 0, kWeaponSpecEntrySize);
        std::memcpy(new_weapon, template_weapon, kWeaponEntrySize);
        std::memcpy(new_spec, template_spec, kWeaponSpecEntrySize);
        write_at<uint32_t>(new_weapon, kWeaponEntryKey, weapon_hash);
        write_at<uint8_t>(new_weapon, kWeaponEntryValid, 1u);
        write_at<uint8_t>(new_weapon, kWeaponEntryNeedsBuild, 0u);
        write_at<uint32_t>(new_spec, kWeaponEntryKey, spec_hash);
        write_at<uint8_t>(new_spec, kWeaponEntryValid, 1u);
        write_at<uint8_t>(new_spec, kWeaponEntryNeedsBuild, 0u);
        write_at<uint64_t>(new_spec, kWeaponEntryInfo,
                           static_cast<uint64_t>(reinterpret_cast<uintptr_t>(new_weapon)));

        uint32_t weapon_count = 0u;
        uint32_t spec_count = 0u;
        uint32_t* weapon_offsets = nullptr;
        uint32_t* spec_offsets = nullptr;
        if (!prepare_offsets(view, view.weapon_header, new_weapon, weapon_hash, weapon_count,
                             weapon_offsets) ||
            !prepare_offsets(view, view.spec_header, new_spec, spec_hash, spec_count,
                             spec_offsets))
            return VISE_ERR_INTERNAL;

        const bool first_registration = count_ == 0u;
        if (!weapon_catalog_.captured) {
            weapon_catalog_.header = view.weapon_header;
            weapon_catalog_.original_offsets = view.weapon_header->offsets;
            weapon_catalog_.original_capacity = view.weapon_header->capacity;
            weapon_catalog_.original_count = view.weapon_header->count;
            weapon_catalog_.original_sorted = view.weapon_header->sorted;
            weapon_catalog_.original_dirty = view.weapon_header->dirty;
            weapon_catalog_.original_needs_sort = view.weapon_header->needs_sort;
            weapon_catalog_.captured = true;
            weapon_catalog_.published_offsets.clear();
        }
        if (!spec_catalog_.captured) {
            spec_catalog_.header = view.spec_header;
            spec_catalog_.original_offsets = view.spec_header->offsets;
            spec_catalog_.original_capacity = view.spec_header->capacity;
            spec_catalog_.original_count = view.spec_header->count;
            spec_catalog_.original_sorted = view.spec_header->sorted;
            spec_catalog_.original_dirty = view.spec_header->dirty;
            spec_catalog_.original_needs_sort = view.spec_header->needs_sort;
            spec_catalog_.captured = true;
            spec_catalog_.published_offsets.clear();
        }
        const HeaderSaved weapon_before = save_header(*view.weapon_header);
        const HeaderSaved spec_before = save_header(*view.spec_header);
        const uint64_t weapon_offsets_bits = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(weapon_offsets));
        const uint64_t spec_offsets_bits = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(spec_offsets));
        // Armed after the headers change. Unwind (hook refusal, allocation failure)
        // puts the captured headers back, including when push_back or copy_text throws.
        bool armed = false;
        auto rollback = [&]() noexcept {
            if (!armed)
                return;
            armed = false;
            restore_header(*view.weapon_header, weapon_before);
            restore_header(*view.spec_header, spec_before);
            if (!weapon_catalog_.published_offsets.empty() &&
                weapon_catalog_.published_offsets.back() == weapon_offsets_bits)
                weapon_catalog_.published_offsets.pop_back();
            if (!spec_catalog_.published_offsets.empty() &&
                spec_catalog_.published_offsets.back() == spec_offsets_bits)
                spec_catalog_.published_offsets.pop_back();
            if (first_registration) {
                weapon_catalog_.captured = false;
                spec_catalog_.captured = false;
                weapon_catalog_.published_offsets.clear();
                spec_catalog_.published_offsets.clear();
            }
        };
        struct PublishArm {
            decltype(rollback)* undo = nullptr;
            ~PublishArm() noexcept
            {
                if (undo)
                    (*undo)();
            }
        } publish_arm{&rollback};

        publish_header(*view.weapon_header, weapon_offsets_bits, weapon_count);
        publish_header(*view.spec_header, spec_offsets_bits, spec_count);
        armed = true;
        weapon_catalog_.published_offsets.push_back(weapon_offsets_bits);
        spec_catalog_.published_offsets.push_back(spec_offsets_bits);

        WeaponItemHookResult hook_result{};
        if (view.item_hook) {
            WeaponItemHookRequest hook_request{};
            hook_request.item_hash = spec_hash;
            hook_request.template_item_hash = template_spec_hash;
            hook_request.weapon_hash = weapon_hash;
            hook_request.template_weapon_hash = template_weapon_hash;
            hook_request.label = request.label;
            hook_request.icon_name = request.icon_name;
            hook_request.icon_key = icon_key;
            hook_request.template_icon_key = template_icon_key;
            const vise_status_t hook_status = view.item_hook(view.item_user, hook_request, hook_result);
            if (hook_status != VISE_OK)
                return hook_status;
        }

        Entry entry{};
        entry.info.weapon_hash = weapon_hash;
        entry.info.spec_hash = spec_hash;
        entry.info.template_weapon_hash = template_weapon_hash;
        entry.info.template_spec_hash = template_spec_hash;
        entry.info.label_text = hook_result.label_text;
        entry.info.icon_key = icon_key;
        entry.info.template_icon_key = template_icon_key;
        entry.info.icon_swapped = hook_result.icon_swapped;
        entry.info.droppable = 1u;
        entry.label = copy_text(request.label);
        entry.icon_name = copy_text(request.icon_name);
        if (request.label && request.label[0] != '\0' && !entry.label)
            return VISE_ERR_OUT_OF_MEMORY;
        if (request.icon_name && request.icon_name[0] != '\0' && !entry.icon_name)
            return VISE_ERR_OUT_OF_MEMORY;
        entries_[count_] = std::move(entry);
        ++count_;
        out = entries_[count_ - 1u].info;
        out.label = entries_[count_ - 1u].label.get();
        out.icon_name = entries_[count_ - 1u].icon_name.get();
        armed = false;
        return VISE_OK;
    } catch (const std::bad_alloc&) {
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

} // namespace vise::core
