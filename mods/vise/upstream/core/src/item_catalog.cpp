#include <vise/item_catalog.hpp>

#include <vise/native_registry.hpp>

#include <atomic>
#include <cstdio>
#include <cstring>
#include <limits>
#include <new>
#include <utility>

namespace vise::core {
namespace {

struct TableSpec {
    uint16_t stride;
    uint16_t extra_id;     // 0xFFFF = none
    uint16_t nest_ptr;     // 0xFFFF = none
    uint16_t nest_meta;
    bool nest_is_count;
    uint16_t nest_stride;
    int16_t inline_name;
    int16_t inline_icon;
    int16_t inline_model;
    bool presentation;     // records name / icon / string inside the nest
    bool model_nest;       // looks model hash inside the nest
};

constexpr uint16_t kNoOff = 0xFFFFu;

constexpr TableSpec kSpecs[4] = {
    {kWheelItemsStride, kWheelItemsExtraId, kNoOff, kNoOff, false, 0, -1, -1, -1, false, false},
    {kWheelExtrasStride, kNoOff, kWheelExtrasNestPtr, kWheelExtrasNestCount, true,
     kWheelExtrasNestStride, -1, -1, -1, false, false},
    {kWheelRecordsStride, kWheelRecordsExtraId, kWheelRecordsNestPtr, kWheelRecordsNestSize, false,
     0, static_cast<int16_t>(kWheelRecordsInlineName), static_cast<int16_t>(kWheelRecordsInlineIcon),
     -1, true, false},
    {kWheelLooksStride, kWheelLooksExtraId, kWheelLooksNestPtr, kWheelLooksNestSize, false, 0, -1,
     -1, static_cast<int16_t>(kWheelLooksInlineModel), false, true},
};

static_assert(kWheelItemsExtraId + 4u <= kWheelItemsStride);
static_assert(kWheelRecordsExtraId + 4u <= kWheelRecordsStride);
static_assert(kWheelRecordsInlineIcon + 4u <= kWheelRecordsStride);
static_assert(kWheelLooksExtraId + 4u <= kWheelLooksStride);
static_assert(kWheelLooksInlineModel + 4u <= kWheelLooksStride);
static_assert(kWheelExtrasNestCount + 2u <= kWheelExtrasStride);
static_assert(kWheelRecordsNestSize + 4u <= kWheelRecordsStride);
static_assert(kWheelLooksNestSize + 4u <= kWheelLooksStride);

struct Snap {
    WheelArrayHeader* header = nullptr;
    uint8_t* data = nullptr;
    uint16_t count = 0;
    uint16_t capacity = 0;
    std::size_t template_at = 0;
    std::size_t insert_at = 0;
};

struct Built {
    std::unique_ptr<uint8_t[]> rows;
    std::vector<std::unique_ptr<uint8_t[]>> nests;
    uint16_t count = 0;
    uint16_t capacity = 0;
};

[[nodiscard]] uint32_t read_u32(const uint8_t* data) noexcept
{
    uint32_t value = 0;
    std::memcpy(&value, data, sizeof(value));
    return value;
}

void write_u32(uint8_t* data, uint32_t value) noexcept
{
    std::memcpy(data, &value, sizeof(value));
}

[[nodiscard]] uint16_t read_u16(const uint8_t* data) noexcept
{
    uint16_t value = 0;
    std::memcpy(&value, data, sizeof(value));
    return value;
}

[[nodiscard]] uint64_t read_u64(const uint8_t* data) noexcept
{
    uint64_t value = 0;
    std::memcpy(&value, data, sizeof(value));
    return value;
}

void write_u64(uint8_t* data, uint64_t value) noexcept
{
    std::memcpy(data, &value, sizeof(value));
}

[[nodiscard]] const void* read_ptr(const uint8_t* data) noexcept
{
    return reinterpret_cast<const void*>(static_cast<uintptr_t>(read_u64(data)));
}

void write_ptr(uint8_t* data, const void* pointer) noexcept
{
    write_u64(data, static_cast<uint64_t>(reinterpret_cast<uintptr_t>(pointer)));
}

[[nodiscard]] bool header_aligned(const WheelArrayHeader* header) noexcept
{
    const auto address = reinterpret_cast<uintptr_t>(header);
    return header != nullptr && (address % alignof(WheelArrayHeader)) == 0u;
}

struct HeaderFields {
    uint8_t* data = nullptr;
    uint16_t count = 0;
    uint16_t capacity = 0;
};

[[nodiscard]] HeaderFields load_header(WheelArrayHeader& header) noexcept
{
    HeaderFields out{};
    const auto count_at = reinterpret_cast<uintptr_t>(&header.count);
    if (count_at % std::atomic_ref<uint16_t>::required_alignment == 0u)
        out.count = std::atomic_ref<uint16_t>(header.count).load(std::memory_order_acquire);
    else
        out.count = header.count;

    const auto data_at = reinterpret_cast<uintptr_t>(&header.data);
    if (data_at % std::atomic_ref<uint8_t*>::required_alignment == 0u)
        out.data = std::atomic_ref<uint8_t*>(header.data).load(std::memory_order_acquire);
    else
        out.data = header.data;

    out.capacity = header.capacity;
    return out;
}

void publish_header(WheelArrayHeader& header, uint8_t* data, uint16_t count, uint16_t capacity) noexcept
{
    // Capacity, then the new pointer, then count. A reader that still has the
    // old count never walks off the end of the previous buffer.
    header.capacity = capacity;
    std::atomic_thread_fence(std::memory_order_release);

    const auto data_at = reinterpret_cast<uintptr_t>(&header.data);
    if (data_at % std::atomic_ref<uint8_t*>::required_alignment == 0u)
        std::atomic_ref<uint8_t*>(header.data).store(data, std::memory_order_release);
    else
        header.data = data;
    std::atomic_thread_fence(std::memory_order_release);

    const auto count_at = reinterpret_cast<uintptr_t>(&header.count);
    if (count_at % std::atomic_ref<uint16_t>::required_alignment == 0u)
        std::atomic_ref<uint16_t>(header.count).store(count, std::memory_order_release);
    else
        header.count = count;
}

void publish_restore(WheelArrayHeader& header, uint8_t* data, uint16_t count, uint16_t capacity) noexcept
{
    // Count first so the smaller original buffer is never walked with the grown count.
    const auto count_at = reinterpret_cast<uintptr_t>(&header.count);
    if (count_at % std::atomic_ref<uint16_t>::required_alignment == 0u)
        std::atomic_ref<uint16_t>(header.count).store(count, std::memory_order_release);
    else
        header.count = count;
    std::atomic_thread_fence(std::memory_order_release);

    const auto data_at = reinterpret_cast<uintptr_t>(&header.data);
    if (data_at % std::atomic_ref<uint8_t*>::required_alignment == 0u)
        std::atomic_ref<uint8_t*>(header.data).store(data, std::memory_order_release);
    else
        header.data = data;
    std::atomic_thread_fence(std::memory_order_release);
    header.capacity = capacity;
}

[[nodiscard]] bool range_trusted(const WheelCatalogView& view, const void* bytes, std::size_t size) noexcept
{
    if (size == 0u)
        return true;
    if (bytes == nullptr)
        return false;
    if (view.readable == nullptr)
        return true;
    return view.readable(bytes, size, view.readable_user);
}

[[nodiscard]] std::size_t lower_bound_key(const uint8_t* data,
                                          uint16_t count,
                                          uint16_t stride,
                                          uint32_t key) noexcept
{
    std::size_t lo = 0;
    std::size_t hi = count;
    while (lo < hi) {
        const std::size_t mid = lo + (hi - lo) / 2u;
        const uint32_t mid_key = read_u32(data + mid * stride);
        if (mid_key < key)
            lo = mid + 1u;
        else
            hi = mid;
    }
    return lo;
}

[[nodiscard]] bool keys_sorted(const uint8_t* data, uint16_t count, uint16_t stride) noexcept
{
    uint32_t previous = 0;
    for (std::size_t i = 0u; i < count; ++i) {
        const uint32_t key = read_u32(data + i * stride);
        if (i > 0u && key < previous)
            return false;
        previous = key;
    }
    return true;
}

[[nodiscard]] vise_status_t check_name(const char* name) noexcept
{
    if (name == nullptr || name[0] == '\0')
        return VISE_OK;
    std::size_t length = 0;
    while (length < 256u && name[length] != '\0') {
        const auto byte = static_cast<unsigned char>(name[length]);
        if (byte < 0x20u || byte == 0x7Fu)
            return VISE_ERR_INVALID_ARG;
        ++length;
    }
    if (length == 0u || length > 255u)
        return VISE_ERR_INVALID_ARG;
    return VISE_OK;
}

[[nodiscard]] std::unique_ptr<char[]> copy_name(const char* name)
{
    if (name == nullptr || name[0] == '\0')
        return nullptr;
    const std::size_t length = std::strlen(name);
    auto buffer = std::make_unique<char[]>(length + 1u);
    std::memcpy(buffer.get(), name, length + 1u);
    return buffer;
}

[[nodiscard]] uint16_t next_capacity(uint16_t count, uint16_t capacity) noexcept
{
    const uint32_t max_rows = kWheelMaxRows;
    const uint32_t need = static_cast<uint32_t>(count) + 1u;
    const uint32_t cap = capacity;
    if (cap >= need && cap <= max_rows)
        return capacity;
    uint32_t grown = 1u;
    if (cap > 0u) {
        if (cap > max_rows / 2u)
            grown = max_rows;
        else
            grown = cap * 2u;
    }
    if (grown < need)
        grown = need;
    if (grown > max_rows)
        grown = max_rows;
    return static_cast<uint16_t>(grown);
}

[[nodiscard]] vise_status_t validate_table(const WheelCatalogView& view,
                                           const WheelTableRef& ref,
                                           const TableSpec& spec,
                                           Snap& snap) noexcept
{
    if (!header_aligned(ref.header) || ref.stride != spec.stride)
        return VISE_ERR_INVALID_ARG;

    const HeaderFields fields = load_header(*ref.header);
    if (static_cast<uint32_t>(fields.capacity) > static_cast<uint32_t>(kWheelMaxRows) ||
        fields.count > fields.capacity)
        return VISE_ERR_INVALID_ARG;
    if (fields.count > 0u && fields.data == nullptr)
        return VISE_ERR_INVALID_ARG;

    const std::size_t bytes = static_cast<std::size_t>(fields.count) * spec.stride;
    if (fields.count > 0u && spec.stride != 0u &&
        static_cast<std::size_t>(fields.count) > (std::numeric_limits<std::size_t>::max)() / spec.stride)
        return VISE_ERR_INVALID_ARG;
    if (fields.count > 0u && !range_trusted(view, fields.data, bytes))
        return VISE_ERR_UNAVAILABLE;
    if (fields.count > 0u && !keys_sorted(fields.data, fields.count, spec.stride))
        return VISE_ERR_INVALID_ARG;

    snap.header = ref.header;
    snap.data = fields.data;
    snap.count = fields.count;
    snap.capacity = fields.capacity;
    return VISE_OK;
}

void rewrite_ids(uint8_t* row, const TableSpec& spec, uint32_t from, uint32_t to) noexcept
{
    write_u32(row, to);
    if (spec.extra_id == kNoOff || static_cast<std::size_t>(spec.extra_id) + 4u > spec.stride)
        return;
    if (read_u32(row + spec.extra_id) == from)
        write_u32(row + spec.extra_id, to);
}

struct CloneArgs {
    uint32_t item_id = 0;
    uint32_t template_id = 0;
    uint32_t icon_hash = 0;
    uint32_t model_hash = 0;
    uint32_t name_label = 0;
    const char* name = nullptr;
};

void patch_extras_nest(uint8_t* nest, uint16_t count, uint32_t from, uint32_t to) noexcept
{
    for (uint16_t i = 0; i < count; ++i) {
        uint8_t* element = nest + static_cast<std::size_t>(i) * kWheelExtrasNestStride;
        if (read_u32(element) == from)
            write_u32(element, to);
    }
}

void patch_presentation(uint8_t* nest, uint32_t size, const CloneArgs& args) noexcept
{
    if (args.name != nullptr && size >= kWheelRecordsNestNameLabel + 4u)
        write_u32(nest + kWheelRecordsNestNameLabel, args.name_label);
    if (args.icon_hash != 0u && size >= kWheelRecordsNestIcon + 4u)
        write_u32(nest + kWheelRecordsNestIcon, args.icon_hash);
    if (args.name != nullptr && size >= kWheelRecordsNestNamePtr + 8u)
        write_ptr(nest + kWheelRecordsNestNamePtr, args.name);
}

void patch_model_nest(uint8_t* nest, uint32_t size, uint32_t model) noexcept
{
    if (model != 0u && size >= kWheelLooksNestModel + 4u)
        write_u32(nest + kWheelLooksNestModel, model);
}

// Copies a nest the clone is allowed to own. An oversized or unreadable nest
// stays as the byte-copied pointer and is not written.
void clone_nest(const WheelCatalogView& view,
                uint8_t* row,
                const TableSpec& spec,
                const CloneArgs& args,
                std::vector<std::unique_ptr<uint8_t[]>>& nests)
{
    if (spec.nest_ptr == kNoOff)
        return;
    const void* source = read_ptr(row + spec.nest_ptr);
    if (source == nullptr)
        return;

    std::size_t bytes = 0;
    uint16_t element_count = 0;
    if (spec.nest_is_count) {
        element_count = read_u16(row + spec.nest_meta);
        if (element_count == 0u || element_count > kWheelMaxNestElements)
            return;
        if (static_cast<std::size_t>(element_count) >
            (std::numeric_limits<std::size_t>::max)() / spec.nest_stride)
            return;
        bytes = static_cast<std::size_t>(element_count) * spec.nest_stride;
    } else {
        const uint32_t size = read_u32(row + spec.nest_meta);
        if (size == 0u || static_cast<std::size_t>(size) > kWheelMaxNestBytes)
            return;
        bytes = size;
    }
    if (!range_trusted(view, source, bytes))
        return;

    auto copy = std::make_unique<uint8_t[]>(bytes);
    std::memcpy(copy.get(), source, bytes);
    if (spec.nest_is_count)
        patch_extras_nest(copy.get(), element_count, args.template_id, args.item_id);
    else if (spec.presentation)
        patch_presentation(copy.get(), static_cast<uint32_t>(bytes), args);
    else if (spec.model_nest)
        patch_model_nest(copy.get(), static_cast<uint32_t>(bytes), args.model_hash);

    write_ptr(row + spec.nest_ptr, copy.get());
    nests.push_back(std::move(copy));
}

void apply_inline(uint8_t* row, const TableSpec& spec, const CloneArgs& args) noexcept
{
    if (args.name != nullptr && spec.inline_name >= 0 &&
        static_cast<std::size_t>(spec.inline_name) + 4u <= spec.stride)
        write_u32(row + spec.inline_name, args.name_label);
    if (args.icon_hash != 0u && spec.inline_icon >= 0 &&
        static_cast<std::size_t>(spec.inline_icon) + 4u <= spec.stride)
        write_u32(row + spec.inline_icon, args.icon_hash);
    if (args.model_hash != 0u && spec.inline_model >= 0 &&
        static_cast<std::size_t>(spec.inline_model) + 4u <= spec.stride)
        write_u32(row + spec.inline_model, args.model_hash);
}

[[nodiscard]] Built build_table(const WheelCatalogView& view,
                                const Snap& snap,
                                const TableSpec& spec,
                                const CloneArgs& args)
{
    Built built{};
    built.count = static_cast<uint16_t>(static_cast<uint32_t>(snap.count) + 1u);
    built.capacity = next_capacity(snap.count, snap.capacity);
    const std::size_t bytes = static_cast<std::size_t>(built.capacity) * spec.stride;
    built.rows = std::make_unique<uint8_t[]>(bytes);

    const std::size_t stride = spec.stride;
    const std::size_t insert = snap.insert_at;
    if (insert > 0u)
        std::memcpy(built.rows.get(), snap.data, insert * stride);
    std::memcpy(built.rows.get() + insert * stride,
                snap.data + snap.template_at * stride,
                stride);
    if (insert < snap.count) {
        std::memcpy(built.rows.get() + (insert + 1u) * stride,
                    snap.data + insert * stride,
                    (static_cast<std::size_t>(snap.count) - insert) * stride);
    }

    uint8_t* row = built.rows.get() + insert * stride;
    rewrite_ids(row, spec, args.template_id, args.item_id);
    clone_nest(view, row, spec, args, built.nests);
    apply_inline(row, spec, args);
    return built;
}

} // namespace

uint32_t wheel_item_name_label(uint32_t item_id) noexcept
{
    char text[24]{};
    const int wrote = std::snprintf(text, sizeof text, "VISE_WHEEL_%08X", static_cast<unsigned>(item_id));
    if (wrote <= 0 || static_cast<std::size_t>(wrote) >= sizeof text)
        return 1u;
    const uint32_t hash = joaat(text);
    return hash == 0u ? 1u : hash;
}

ItemCatalog::~ItemCatalog()
{
    release();
}

bool ItemCatalog::enter() noexcept
{
    try {
        mutex_.lock();
        return true;
    } catch (...) {
        return false;
    }
}

void ItemCatalog::leave() noexcept
{
    mutex_.unlock();
}

vise_status_t ItemCatalog::register_item(WheelCatalogView& tables,
                                         const WheelItemRequest& request,
                                         uint32_t& out_id) noexcept
{
    if (!enter())
        return VISE_ERR_INTERNAL;
    const vise_status_t status = register_entered(tables, request, out_id);
    leave();
    return status;
}

vise_status_t ItemCatalog::register_entered(WheelCatalogView& tables,
                                            const WheelItemRequest& request,
                                            uint32_t& out_id) noexcept
{
    try {
        return register_work(tables, request, out_id);
    } catch (const std::bad_alloc&) {
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

void ItemCatalog::restore_entered(WheelCatalogView& tables) noexcept
{
    restore_unlocked(&tables);
}

void ItemCatalog::restore_all_entered() noexcept
{
    restore_unlocked(nullptr);
}

void ItemCatalog::release() noexcept
{
    if (!enter())
        return;
    restore_unlocked(nullptr);
    leave();
}

bool ItemCatalog::is_registered(uint32_t item_id) const noexcept
{
    if (item_id == 0u)
        return false;
    try {
        std::lock_guard<std::mutex> lock(mutex_);
        return find_entry(item_id) != nullptr;
    } catch (...) {
        return false;
    }
}

uint32_t ItemCatalog::registered_count() const noexcept
{
    try {
        std::lock_guard<std::mutex> lock(mutex_);
        const auto count = entries_.size();
        if (count > (std::numeric_limits<uint32_t>::max)())
            return (std::numeric_limits<uint32_t>::max)();
        return static_cast<uint32_t>(count);
    } catch (...) {
        return 0u;
    }
}

vise_status_t ItemCatalog::list_registered(WheelItemRecord* out,
                                           uint32_t cap,
                                           uint32_t* out_count) const noexcept
{
    if (out_count == nullptr)
        return VISE_ERR_INVALID_ARG;
    if (cap == 0u) {
        *out_count = 0u;
        return VISE_OK;
    }
    if (out == nullptr)
        return VISE_ERR_INVALID_ARG;
    try {
        std::lock_guard<std::mutex> lock(mutex_);
        const uint32_t total = static_cast<uint32_t>(entries_.size() > cap ? cap : entries_.size());
        for (uint32_t i = 0; i < total; ++i) {
            const Entry& entry = entries_[i];
            WheelItemRecord record{};
            record.item_id = entry.item_id;
            record.template_id = entry.template_id;
            record.icon_hash = entry.icon_hash;
            record.model_hash = entry.model_hash;
            record.name_label = entry.name_label;
            record.name = entry.name.get();
            out[i] = record;
        }
        *out_count = total;
        return VISE_OK;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

const char* ItemCatalog::name_of(uint32_t item_id) const noexcept
{
    try {
        std::lock_guard<std::mutex> lock(mutex_);
        const Entry* entry = find_entry(item_id);
        return entry != nullptr ? entry->name.get() : nullptr;
    } catch (...) {
        return nullptr;
    }
}

uint32_t ItemCatalog::label_of(uint32_t item_id) const noexcept
{
    try {
        std::lock_guard<std::mutex> lock(mutex_);
        const Entry* entry = find_entry(item_id);
        return entry != nullptr ? entry->name_label : 0u;
    } catch (...) {
        return 0u;
    }
}

vise_status_t ItemCatalog::register_work(WheelCatalogView& view,
                                         const WheelItemRequest& request,
                                         uint32_t& out_id)
{
    if (request.item_id == 0u)
        return VISE_ERR_INVALID_ARG;
    const vise_status_t name_status = check_name(request.name);
    if (name_status != VISE_OK)
        return name_status;
    if (const Entry* existing = find_entry(request.item_id)) {
        out_id = existing->item_id;
        return VISE_OK;
    }
    if (entries_.size() >= kWheelMaxCustom)
        return VISE_ERR_OUT_OF_MEMORY;

    const WheelTableRef refs[4] = {view.items, view.extras, view.records, view.looks};
    Snap snaps[4]{};
    for (std::size_t i = 0; i < 4u; ++i) {
        const vise_status_t status = validate_table(view, refs[i], kSpecs[i], snaps[i]);
        if (status != VISE_OK)
            return status;
    }

    for (std::size_t i = 0; i < 4u; ++i) {
        if (snaps[i].count == 0u)
            continue;
        const std::size_t at = lower_bound_key(snaps[i].data, snaps[i].count, kSpecs[i].stride, request.item_id);
        if (at < snaps[i].count && read_u32(snaps[i].data + at * kSpecs[i].stride) == request.item_id)
            return VISE_ERR_ALREADY_REGISTERED;
    }

    const uint32_t template_id = request.template_id == 0u ? kWheelDefaultTemplate : request.template_id;
    for (std::size_t i = 0; i < 4u; ++i) {
        if (snaps[i].count >= kWheelMaxRows)
            return VISE_ERR_OUT_OF_MEMORY;
        const std::size_t at = lower_bound_key(snaps[i].data, snaps[i].count, kSpecs[i].stride, template_id);
        if (at >= snaps[i].count || read_u32(snaps[i].data + at * kSpecs[i].stride) != template_id)
            return VISE_ERR_NOT_FOUND;
        snaps[i].template_at = at;
        snaps[i].insert_at = lower_bound_key(snaps[i].data, snaps[i].count, kSpecs[i].stride, request.item_id);
    }

    const bool named = request.name != nullptr && request.name[0] != '\0';
    auto name_buf = copy_name(named ? request.name : nullptr);
    CloneArgs args{};
    args.item_id = request.item_id;
    args.template_id = template_id;
    args.icon_hash = request.icon_hash;
    args.model_hash = request.model_hash;
    args.name = name_buf.get();
    args.name_label = named ? wheel_item_name_label(request.item_id) : 0u;

    std::array<Built, 4> built{};
    for (std::size_t i = 0; i < 4u; ++i)
        built[i] = build_table(view, snaps[i], kSpecs[i], args);

    for (std::size_t i = 0; i < 4u; ++i) {
        TableMemory& memory = tables_[i];
        memory.nests.reserve(memory.nests.size() + built[i].nests.size());
        for (auto& nest : built[i].nests)
            memory.nests.push_back(std::move(nest));
        memory.rows.push_back(std::move(built[i].rows));
    }

    Entry entry{};
    entry.item_id = request.item_id;
    entry.template_id = template_id;
    entry.icon_hash = request.icon_hash;
    entry.model_hash = request.model_hash;
    entry.name_label = args.name_label;
    entry.name = std::move(name_buf);
    entries_.push_back(std::move(entry));

    // Captured here, where nothing can fail anymore.
    for (std::size_t i = 0; i < 4u; ++i) {
        TableMemory& memory = tables_[i];
        if (!memory.captured) {
            memory.header = snaps[i].header;
            memory.original_data = snaps[i].data;
            memory.original_count = snaps[i].count;
            memory.original_capacity = snaps[i].capacity;
            memory.captured = true;
        }
        publish_header(*snaps[i].header,
                       memory.rows.back().get(),
                       built[i].count,
                       built[i].capacity);
    }
    out_id = request.item_id;
    return VISE_OK;
}

void ItemCatalog::restore_unlocked(WheelCatalogView* view) noexcept
{
    WheelArrayHeader* allowed[4] = {nullptr, nullptr, nullptr, nullptr};
    if (view != nullptr) {
        allowed[0] = view->items.header;
        allowed[1] = view->extras.header;
        allowed[2] = view->records.header;
        allowed[3] = view->looks.header;
    }
    for (std::size_t i = 0; i < tables_.size(); ++i) {
        TableMemory& memory = tables_[i];
        if (!memory.captured || memory.header == nullptr)
            continue;
        if (view != nullptr && memory.header != allowed[i])
            continue;
        if (!header_aligned(memory.header))
            continue;
        const HeaderFields fields = load_header(*memory.header);
        if (!owns_buffer(memory, fields.data))
            continue;
        publish_restore(*memory.header, memory.original_data, memory.original_count, memory.original_capacity);
        memory.captured = false; // a later row starts from the table there then
    }
}

const ItemCatalog::Entry* ItemCatalog::find_entry(uint32_t item_id) const noexcept
{
    for (const Entry& entry : entries_) {
        if (entry.item_id == item_id)
            return &entry;
    }
    return nullptr;
}

bool ItemCatalog::owns_buffer(const TableMemory& table, const uint8_t* data) const noexcept
{
    if (data == nullptr)
        return false;
    for (const auto& buffer : table.rows) {
        if (buffer.get() == data)
            return true;
    }
    return false;
}

} // namespace vise::core
