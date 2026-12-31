#include <vise/vehicle_cosmetics_natives.hpp>

#include <array>
#include <cstring>
#include <limits>

namespace vise::core {
namespace {

constexpr uintptr_t kMinValidPtr = 0x10000u;

template <typename T>
bool read_val(VehicleHandlingMemoryReadFn fn, uintptr_t addr, T& out) noexcept
{
    return fn && fn(addr, &out, sizeof(T));
}

template <typename T>
bool write_val(VehicleHandlingMemoryWriteFn fn, uintptr_t addr, const T& val) noexcept
{
    return fn && fn(addr, &val, sizeof(T));
}

VehicleHandlingMemoryReadFn effective_read(const VehicleCosmeticsNativesState& state) noexcept
{
    return state.read_bytes ? state.read_bytes : &default_vehicle_handling_read;
}

VehicleHandlingMemoryWriteFn effective_write(const VehicleCosmeticsNativesState& state) noexcept
{
    return state.write_bytes ? state.write_bytes : &default_vehicle_handling_write;
}

bool ready_for_call(const VehicleCosmeticsNativesState* state) noexcept
{
    if (!state || state->disabled.load(std::memory_order_acquire))
        return false;
    if (state->thread_ready && !state->thread_ready())
        return false;
    return true;
}

bool valid_handle_args(const NativeCallContext& ctx, uint64_t& lo, uint64_t& hi) noexcept
{
    if (ctx.arg_count < 2u)
        return false;
    lo = ctx.args[0];
    hi = ctx.args[1];
    return lo != 0u || hi != 0u;
}

void report_fault(VehicleCosmeticsNativesState& state,
                  const char* stage,
                  const void* target,
                  const FaultReport& report) noexcept
{
    if (state.on_fault)
        state.on_fault(stage, target, report);
    state.disabled.store(true, std::memory_order_release);
}

bool is_printable_ascii(char ch) noexcept
{
    const auto u = static_cast<unsigned char>(ch);
    return u >= 0x20u && u <= 0x7Eu;
}

// Safely reads a NUL-terminated 1..8 printable ASCII plate string via `reader`.
bool read_plate_input_text(uintptr_t addr,
                           VehicleHandlingMemoryReadFn reader,
                           char (&out)[vehicle_plate_max_chars + 1u],
                           std::size_t& out_len) noexcept
{
    out[0] = '\0';
    out_len = 0u;
    if (!reader || addr < kMinValidPtr)
        return false;

    for (std::size_t i = 0u; i <= vehicle_plate_max_chars; ++i) {
        if (addr > std::numeric_limits<uintptr_t>::max() - i)
            return false;
        char ch = '\0';
        if (!reader(addr + i, &ch, 1u))
            return false;
        if (ch == '\0') {
            if (i == 0u)
                return false;
            out[i] = '\0';
            out_len = i;
            return true;
        }
        if (i == vehicle_plate_max_chars || !is_printable_ascii(ch))
            return false;
        out[i] = ch;
    }
    return false;
}

// Reads up to 8 printable ASCII bytes from a decoded TLS/mirror plate string.
bool read_plate_mirror_bytes(uintptr_t addr,
                             VehicleHandlingMemoryReadFn reader,
                             char (&out)[vehicle_plate_max_chars]) noexcept
{
    std::memset(out, 0, sizeof(out));
    if (!reader || addr < kMinValidPtr)
        return false;

    std::size_t len = 0u;
    for (std::size_t i = 0u; i < vehicle_plate_max_chars; ++i) {
        if (addr > std::numeric_limits<uintptr_t>::max() - i)
            return false;
        char ch = '\0';
        if (!reader(addr + i, &ch, 1u))
            return false;
        if (ch == '\0')
            break;
        if (!is_printable_ascii(ch))
            return false;
        out[i] = ch;
        ++len;
    }
    return len > 0u;
}

struct ResolveVehicleCall {
    uintptr_t (VISE_GAME_CALL *fn)(const uint64_t*) = nullptr;
    const uint64_t* handle = nullptr;
    uintptr_t result = 0u;
};

void resolve_vehicle_thunk(void* user)
{
    auto& call = *static_cast<ResolveVehicleCall*>(user);
    call.result = call.fn(call.handle);
}

uintptr_t resolve_vehicle_ptr(VehicleCosmeticsNativesState& state,
                              uint64_t veh_lo,
                              uint64_t veh_hi) noexcept
{
    if (!state.resolve_vehicle)
        return 0u;
    alignas(16) const uint64_t handle[2]{veh_lo, veh_hi};
    ResolveVehicleCall call{state.resolve_vehicle, handle, 0u};
    const FaultReport report = invoke_guarded(resolve_vehicle_thunk, &call);
    if (report.faulted) {
        report_fault(state, "resolve_vehicle",
                     reinterpret_cast<const void*>(state.resolve_vehicle), report);
        return 0u;
    }
    return call.result >= kMinValidPtr ? call.result : 0u;
}

struct GetCompC16Call {
    uintptr_t (VISE_GAME_CALL *fn)(uint32_t) = nullptr;
    uint32_t ecs_handle = 0u;
    uintptr_t result = 0u;
};

void get_comp_c16_thunk(void* user)
{
    auto& call = *static_cast<GetCompC16Call*>(user);
    call.result = call.fn(call.ecs_handle);
}

uintptr_t resolve_visual_comp_c16(VehicleCosmeticsNativesState& state,
                                  uintptr_t veh_ptr,
                                  VehicleHandlingMemoryReadFn reader) noexcept
{
    if (state.get_visual_comp_c16) {
        uint8_t entity_type = 0u;
        uint32_t ecs_handle = 0u;
        if (!read_val(reader, veh_ptr + vehicle_entity_type_offset, entity_type) ||
            entity_type != vehicle_entity_type_expected ||
            !read_val(reader, veh_ptr + vehicle_ecs_handle_offset, ecs_handle) ||
            (ecs_handle & vehicle_ecs_domain_mask) != vehicle_ecs_domain_tag) {
            return 0u;
        }
        GetCompC16Call call{state.get_visual_comp_c16, ecs_handle, 0u};
        const FaultReport report = invoke_guarded(get_comp_c16_thunk, &call);
        if (report.faulted) {
            report_fault(state, "get_visual_comp_c16",
                         reinterpret_cast<const void*>(state.get_visual_comp_c16), report);
            return 0u;
        }
        return call.result >= kMinValidPtr ? call.result : 0u;
    }

    return resolve_vehicle_ecs_component(
        veh_ptr, vehicle_ecs_comp_c16, state.ecs_components_per_entity_addr,
        state.ecs_index_table_addr, state.ecs_pools_addr, reader);
}

struct GetPlateDataCall {
    uintptr_t (VISE_GAME_CALL *fn)(void*) = nullptr;
    void* tagged_owner = nullptr;
    uintptr_t result = 0u;
};

void get_plate_data_thunk(void* user)
{
    auto& call = *static_cast<GetPlateDataCall*>(user);
    call.result = call.fn(call.tagged_owner);
}

struct SetPlateTextCall {
    int (VISE_GAME_CALL *fn)(void*, const char*, int, int) = nullptr;
    void* plate_data = nullptr;
    const char* text = nullptr;
    int start_idx = 0;
    int max_len = static_cast<int>(vehicle_plate_max_chars);
    int result = 0;
};

void set_plate_text_thunk(void* user)
{
    auto& call = *static_cast<SetPlateTextCall*>(user);
    call.result = call.fn(call.plate_data, call.text, call.start_idx, call.max_len);
}

struct ApplyPlateShaderCall {
    void (VISE_GAME_CALL *fn)(void*, void*) = nullptr;
    void* tagged_owner = nullptr;
    void* plate_data = nullptr;
};

void apply_plate_shader_thunk(void* user)
{
    auto& call = *static_cast<ApplyPlateShaderCall*>(user);
    call.fn(call.tagged_owner, call.plate_data);
}

struct GetPlateTextCall {
    const char* (VISE_GAME_CALL *fn)(void*) = nullptr;
    void* plate_data = nullptr;
    const char* result = nullptr;
};

void get_plate_text_thunk(void* user)
{
    auto& call = *static_cast<GetPlateTextCall*>(user);
    call.result = call.fn(call.plate_data);
}

// ---------------------------------------------------------------------------
// Offset-Heap CItemCatalogIndex Helpers (g_PaintCatalog, g_VehiclePresetCatalog)
// ---------------------------------------------------------------------------

struct OffsetCatalogHeader {
    uintptr_t db_base = 0u;
    uintptr_t offsets_ptr = 0u;
    uint32_t count = 0u;
    uint8_t sorted = 0u;
    uint8_t dirty = 0u;
};

bool read_offset_catalog_header(const VehicleCosmeticsNativesState& state,
                                uintptr_t catalog_ptr_addr,
                                VehicleHandlingMemoryReadFn reader,
                                OffsetCatalogHeader& out) noexcept
{
    out = {};
    if (state.item_database_base_addr < kMinValidPtr || catalog_ptr_addr < kMinValidPtr)
        return false;

    uintptr_t db_base = 0u;
    uintptr_t catalog_ptr = 0u;
    if (!read_val(reader, state.item_database_base_addr, db_base) || db_base < kMinValidPtr ||
        !read_val(reader, catalog_ptr_addr, catalog_ptr) || catalog_ptr < kMinValidPtr) {
        return false;
    }

    uint32_t count = 0u;
    uintptr_t offsets_ptr = 0u;
    uint8_t sorted = 0u;
    uint8_t dirty = 0u;
    if (!read_val(reader, catalog_ptr + kCatalogCountOffset, count) ||
        count > vehicle_cosmetics_max_catalog_entries ||
        !read_val(reader, catalog_ptr + kCatalogOffsetsOffset, offsets_ptr) ||
        !read_val(reader, catalog_ptr + kCatalogSortedOffset, sorted) ||
        !read_val(reader, catalog_ptr + kCatalogDirtyOffset, dirty)) {
        return false;
    }
    if (count > 0u && offsets_ptr < kMinValidPtr)
        return false;

    out.db_base = db_base;
    out.offsets_ptr = offsets_ptr;
    out.count = count;
    out.sorted = sorted;
    out.dirty = dirty;
    return true;
}

// Reads raw slot `index` from an offset catalog. Returns false on unreadable memory
// or arithmetic overflow; sets `present=false` when slot delta is 0.
bool read_catalog_slot(const OffsetCatalogHeader& cat,
                       uint32_t index,
                       VehicleHandlingMemoryReadFn reader,
                       uintptr_t& out_entry,
                       uint32_t& out_key,
                       uint8_t& out_valid,
                       bool& out_present) noexcept
{
    out_entry = 0u;
    out_key = 0u;
    out_valid = 0u;
    out_present = false;

    const uintptr_t byte_off = static_cast<uintptr_t>(index) * sizeof(uint32_t);
    if (byte_off > std::numeric_limits<uintptr_t>::max() - cat.offsets_ptr)
        return false;

    uint32_t delta = 0u;
    if (!read_val(reader, cat.offsets_ptr + byte_off, delta))
        return false;
    if (delta == 0u)
        return true;

    if (delta > std::numeric_limits<uintptr_t>::max() - cat.db_base)
        return false;
    const uintptr_t entry = cat.db_base + delta;

    uint8_t valid = 0u;
    uint32_t key = 0u;
    if (!read_val(reader, entry + kCatalogEntryValidOffset, valid) ||
        !read_val(reader, entry + kCatalogEntryKeyOffset, key)) {
        return false;
    }

    out_entry = entry;
    out_key = key;
    out_valid = valid;
    out_present = true;
    return true;
}

uint32_t read_paint_entry_rgba(uintptr_t entry_addr,
                               VehicleHandlingMemoryReadFn reader) noexcept
{
    uint32_t cached_rgba = 0u;
    (void)read_val(reader, entry_addr + paint_entry_cached_rgba_offset, cached_rgba);

    uintptr_t meta_addr = 0u;
    if (!read_val(reader, entry_addr + paint_entry_meta_offset, meta_addr) ||
        meta_addr < kMinValidPtr) {
        return cached_rgba;
    }

    int32_t static_palette_idx = -1;
    uint32_t meta_rgba = 0u;
    const bool have_palette_idx =
        read_val(reader, meta_addr + paint_meta_static_palette_idx_offset, static_palette_idx);
    const bool have_meta_rgba =
        read_val(reader, meta_addr + paint_meta_packed_rgba_offset, meta_rgba);

    if (have_palette_idx && static_palette_idx < 0) {
        // Direct RGBA in CPaintMeta + 0x14 (0x035E1E50: staticPaletteIdx < 0 -> +0x14).
        return (have_meta_rgba && meta_rgba != 0u) ? meta_rgba : cached_rgba;
    }

    // staticPaletteIdx >= 0: runtime color comes from the static palette table (cached in
    // CPaintEntry + 0x2C once populated; default sentinel is 0xFF000000). Fall back to
    // CPaintMeta + 0x14 (read directly by _GET_PURCHASABLE_PAINT_RGB at 0x04AADD5A) when
    // cachedRGBA is still at its default/zero sentinel, then cachedRGBA otherwise.
    if (cached_rgba != 0u && cached_rgba != paint_entry_default_cached_rgba)
        return cached_rgba;
    if (have_meta_rgba && meta_rgba != 0u)
        return meta_rgba;
    return cached_rgba;
}

// ---------------------------------------------------------------------------
// Native Handlers
// ---------------------------------------------------------------------------

vise_status_t set_vehicle_plate_text_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<VehicleCosmeticsNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    if (!state->resolve_vehicle || !state->get_plate_data ||
        !state->set_plate_text || !state->apply_plate_shader) {
        return VISE_OK;
    }

    uint64_t veh_lo = 0u;
    uint64_t veh_hi = 0u;
    if (!valid_handle_args(ctx, veh_lo, veh_hi) || ctx.arg_count < 3u)
        return VISE_OK;

    const auto reader = effective_read(*state);
    const auto writer = effective_write(*state);

    char text_buf[vehicle_plate_max_chars + 1u]{};
    std::size_t text_len = 0u;
    if (!read_plate_input_text(static_cast<uintptr_t>(ctx.args[2]), reader, text_buf, text_len))
        return VISE_OK;

    const uintptr_t veh_ptr = resolve_vehicle_ptr(*state, veh_lo, veh_hi);
    if (veh_ptr == 0u)
        return VISE_OK;

    const uintptr_t c16_addr = resolve_visual_comp_c16(*state, veh_ptr, reader);
    if (c16_addr < kMinValidPtr)
        return VISE_OK;

    uintptr_t tagged_owner = 0u;
    if (!read_val(reader, c16_addr + vehicle_c16_shader_owner_offset, tagged_owner) ||
        (tagged_owner & ~uintptr_t{0xFu}) < kMinValidPtr) {
        return VISE_OK;
    }

    GetPlateDataCall plate_call{
        state->get_plate_data,
        reinterpret_cast<void*>(tagged_owner),
        0u,
    };
    {
        const FaultReport report = invoke_guarded(get_plate_data_thunk, &plate_call);
        if (report.faulted) {
            report_fault(*state, "get_plate_data",
                         reinterpret_cast<const void*>(state->get_plate_data), report);
            return VISE_OK;
        }
    }

    const uintptr_t plate_data = plate_call.result;
    if (plate_data < kMinValidPtr)
        return VISE_OK;

    // Probe CPlateData header + glyph/font region (0x90 bytes) before writing.
    std::array<uint8_t, vehicle_plate_data_min_readable_bytes> plate_probe{};
    if (!reader(plate_data, plate_probe.data(), plate_probe.size()))
        return VISE_OK;

    SetPlateTextCall set_call{
        state->set_plate_text,
        reinterpret_cast<void*>(plate_data),
        text_buf,
        0,
        static_cast<int>(vehicle_plate_max_chars),
        0,
    };
    {
        const FaultReport report = invoke_guarded(set_plate_text_thunk, &set_call);
        if (report.faulted) {
            report_fault(*state, "set_plate_text",
                         reinterpret_cast<const void*>(state->set_plate_text), report);
            return VISE_OK;
        }
    }

    ApplyPlateShaderCall apply_call{
        state->apply_plate_shader,
        reinterpret_cast<void*>(tagged_owner),
        reinterpret_cast<void*>(plate_data),
    };
    {
        const FaultReport report = invoke_guarded(apply_plate_shader_thunk, &apply_call);
        if (report.faulted) {
            report_fault(*state, "apply_plate_shader",
                         reinterpret_cast<const void*>(state->apply_plate_shader), report);
            return VISE_OK;
        }
    }

    // Mirror 8-byte ASCII plate text into CVehicleModComponent + 0x508 and set dirty bit.
    const uintptr_t mod_comp = resolve_vehicle_ecs_component(
        veh_ptr, vehicle_ecs_comp_c1e, state->ecs_components_per_entity_addr,
        state->ecs_index_table_addr, state->ecs_pools_addr, reader);
    if (mod_comp >= kMinValidPtr) {
        char mirror[vehicle_plate_max_chars]{};
        bool have_mirror = false;

        if (state->get_plate_text) {
            GetPlateTextCall get_call{
                state->get_plate_text,
                reinterpret_cast<void*>(plate_data),
                nullptr,
            };
            const FaultReport report = invoke_guarded(get_plate_text_thunk, &get_call);
            if (report.faulted) {
                report_fault(*state, "get_plate_text",
                             reinterpret_cast<const void*>(state->get_plate_text), report);
                return VISE_OK;
            }
            if (get_call.result != nullptr) {
                have_mirror = read_plate_mirror_bytes(
                    reinterpret_cast<uintptr_t>(get_call.result), reader, mirror);
            }
        }

        if (!have_mirror) {
            std::memset(mirror, 0, sizeof(mirror));
            std::memcpy(mirror, text_buf, text_len);
        }

        if (writer && writer(mod_comp + vehicle_mod_cached_plate_text_offset, mirror, sizeof(mirror))) {
            uint8_t dirty_flags = 0u;
            if (read_val(reader, mod_comp + vehicle_mod_plate_dirty_flags_offset, dirty_flags)) {
                const auto next_flags = static_cast<uint8_t>(dirty_flags | vehicle_mod_plate_dirty_bit);
                (void)write_val(writer, mod_comp + vehicle_mod_plate_dirty_flags_offset, next_flags);
            }
        }
    }

    ctx.set_return_u64(1u);
    return VISE_OK;
}

vise_status_t get_vehicle_plate_text_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(0);
    auto* const state = static_cast<VehicleCosmeticsNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    if (ctx.arg_count < 4u)
        return VISE_ERR_INVALID_ARG;

    auto* const out = static_cast<char*>(ctx.arg_ptr(2u));
    const int32_t size = ctx.arg_i32(3u);
    if (!out || size < 1)
        return VISE_ERR_INVALID_ARG;

    out[0] = '\0';
    uint64_t veh_lo = 0u;
    uint64_t veh_hi = 0u;
    if (!valid_handle_args(ctx, veh_lo, veh_hi))
        return VISE_OK;

    const uintptr_t veh_ptr = resolve_vehicle_ptr(*state, veh_lo, veh_hi);
    if (veh_ptr == 0u)
        return VISE_OK;

    const auto reader = effective_read(*state);
    const uintptr_t mod_comp = resolve_vehicle_ecs_component(
        veh_ptr, vehicle_ecs_comp_c1e, state->ecs_components_per_entity_addr,
        state->ecs_index_table_addr, state->ecs_pools_addr, reader);
    if (mod_comp < kMinValidPtr)
        return VISE_OK;

    char raw[vehicle_plate_max_chars]{};
    if (!reader(mod_comp + vehicle_mod_cached_plate_text_offset, raw, sizeof(raw)))
        return VISE_OK;

    std::size_t len = 0u;
    while (len < vehicle_plate_max_chars && raw[len] != '\0') {
        if (!is_printable_ascii(raw[len]))
            return VISE_OK;
        ++len;
    }

    if (len == 0u || len + 1u > static_cast<std::size_t>(size))
        return VISE_OK;

    std::memcpy(out, raw, len);
    out[len] = '\0';
    ctx.set_return_i32(static_cast<int32_t>(len));
    return VISE_OK;
}

vise_status_t get_paint_count_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(-1);
    auto* const state = static_cast<VehicleCosmeticsNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    const auto reader = effective_read(*state);
    OffsetCatalogHeader cat{};
    if (!read_offset_catalog_header(*state, state->paint_catalog_ptr_addr, reader, cat))
        return VISE_OK;

    uint32_t valid_count = 0u;
    for (uint32_t i = 0u; i < cat.count; ++i) {
        uintptr_t entry = 0u;
        uint32_t key = 0u;
        uint8_t valid = 0u;
        bool present = false;
        if (!read_catalog_slot(cat, i, reader, entry, key, valid, present))
            return VISE_OK;
        if (present && valid == 1u && key != 0u)
            ++valid_count;
    }

    ctx.set_return_i32(static_cast<int32_t>(valid_count));
    return VISE_OK;
}

vise_status_t get_paint_info_at_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    ctx.set_return_u64(0u, 1u);
    auto* const state = static_cast<VehicleCosmeticsNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    if (ctx.arg_count < 1u)
        return VISE_OK;
    const int32_t target_index = ctx.arg_i32(0u);
    if (target_index < 0)
        return VISE_OK;

    const auto reader = effective_read(*state);
    OffsetCatalogHeader cat{};
    if (!read_offset_catalog_header(*state, state->paint_catalog_ptr_addr, reader, cat))
        return VISE_OK;

    uint32_t valid_index = 0u;
    for (uint32_t i = 0u; i < cat.count; ++i) {
        uintptr_t entry = 0u;
        uint32_t key = 0u;
        uint8_t valid = 0u;
        bool present = false;
        if (!read_catalog_slot(cat, i, reader, entry, key, valid, present))
            return VISE_OK;
        if (!present || valid != 1u || key == 0u)
            continue;
        if (valid_index == static_cast<uint32_t>(target_index)) {
            const uint32_t rgba = read_paint_entry_rgba(entry, reader);
            ctx.set_return_u64(key, 0u);
            ctx.set_return_u64(rgba, 1u);
            return VISE_OK;
        }
        ++valid_index;
    }
    return VISE_OK;
}

vise_status_t get_paint_rgb_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    ctx.set_return_u64(0u, 1u);
    auto* const state = static_cast<VehicleCosmeticsNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    if (ctx.arg_count < 1u)
        return VISE_OK;
    const uint32_t paint_hash = static_cast<uint32_t>(ctx.args[0]);
    if (paint_hash == 0u)
        return VISE_OK;

    const auto reader = effective_read(*state);
    OffsetCatalogHeader cat{};
    if (!read_offset_catalog_header(*state, state->paint_catalog_ptr_addr, reader, cat) ||
        cat.count == 0u) {
        return VISE_OK;
    }

    if (cat.sorted == 1u && cat.dirty != 1u) {
        uint32_t lo = 0u;
        uint32_t hi = cat.count;
        while (lo < hi) {
            const uint32_t mid = lo + ((hi - lo) >> 1u);
            uintptr_t entry = 0u;
            uint32_t key = 0u;
            uint8_t valid = 0u;
            bool present = false;
            if (!read_catalog_slot(cat, mid, reader, entry, key, valid, present))
                return VISE_OK;
            if (!present || (valid != 1u && key == 0u))
                break;
            if (key == paint_hash) {
                if (valid == 1u) {
                    const uint32_t rgba = read_paint_entry_rgba(entry, reader);
                    ctx.set_return_u64(1u, 0u);
                    ctx.set_return_u64(rgba, 1u);
                    return VISE_OK;
                }
                break;
            }
            if (key < paint_hash)
                lo = mid + 1u;
            else
                hi = mid;
        }
    }

    for (uint32_t i = 0u; i < cat.count; ++i) {
        uintptr_t entry = 0u;
        uint32_t key = 0u;
        uint8_t valid = 0u;
        bool present = false;
        if (!read_catalog_slot(cat, i, reader, entry, key, valid, present))
            return VISE_OK;
        if (present && valid == 1u && key == paint_hash) {
            const uint32_t rgba = read_paint_entry_rgba(entry, reader);
            ctx.set_return_u64(1u, 0u);
            ctx.set_return_u64(rgba, 1u);
            return VISE_OK;
        }
    }
    return VISE_OK;
}

vise_status_t get_vehicle_preset_count_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(-1);
    auto* const state = static_cast<VehicleCosmeticsNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    const auto reader = effective_read(*state);
    OffsetCatalogHeader cat{};
    if (!read_offset_catalog_header(*state, state->vehicle_preset_catalog_ptr_addr, reader, cat))
        return VISE_OK;

    uint32_t valid_count = 0u;
    for (uint32_t i = 0u; i < cat.count; ++i) {
        uintptr_t entry = 0u;
        uint32_t key = 0u;
        uint8_t valid = 0u;
        bool present = false;
        if (!read_catalog_slot(cat, i, reader, entry, key, valid, present))
            return VISE_OK;
        if (present && valid == 1u && key != 0u)
            ++valid_count;
    }

    ctx.set_return_i32(static_cast<int32_t>(valid_count));
    return VISE_OK;
}

vise_status_t get_vehicle_preset_at_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<VehicleCosmeticsNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    if (ctx.arg_count < 1u)
        return VISE_OK;
    const int32_t target_index = ctx.arg_i32(0u);
    if (target_index < 0)
        return VISE_OK;

    const auto reader = effective_read(*state);
    OffsetCatalogHeader cat{};
    if (!read_offset_catalog_header(*state, state->vehicle_preset_catalog_ptr_addr, reader, cat))
        return VISE_OK;

    uint32_t valid_index = 0u;
    for (uint32_t i = 0u; i < cat.count; ++i) {
        uintptr_t entry = 0u;
        uint32_t key = 0u;
        uint8_t valid = 0u;
        bool present = false;
        if (!read_catalog_slot(cat, i, reader, entry, key, valid, present))
            return VISE_OK;
        if (!present || valid != 1u || key == 0u)
            continue;
        if (valid_index == static_cast<uint32_t>(target_index)) {
            ctx.set_return_u64(key);
            return VISE_OK;
        }
        ++valid_index;
    }
    return VISE_OK;
}

vise_status_t get_vehicle_light_group_count_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(-1);
    auto* const state = static_cast<VehicleCosmeticsNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    if (state->light_group_count_addr < kMinValidPtr ||
        state->light_group_hashes_ptr_addr < kMinValidPtr) {
        return VISE_OK;
    }

    const auto reader = effective_read(*state);
    uint32_t count = 0u;
    if (!read_val(reader, state->light_group_count_addr, count) ||
        count > vehicle_light_group_max_count) {
        return VISE_OK;
    }
    if (count > 0u) {
        uintptr_t hashes_ptr = 0u;
        if (!read_val(reader, state->light_group_hashes_ptr_addr, hashes_ptr) ||
            hashes_ptr < kMinValidPtr) {
            return VISE_OK;
        }
    }

    ctx.set_return_i32(static_cast<int32_t>(count));
    return VISE_OK;
}

vise_status_t get_vehicle_light_group_at_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<VehicleCosmeticsNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    if (ctx.arg_count < 1u)
        return VISE_OK;
    const int32_t index = ctx.arg_i32(0u);
    if (index < 0 || state->light_group_count_addr < kMinValidPtr ||
        state->light_group_hashes_ptr_addr < kMinValidPtr) {
        return VISE_OK;
    }

    const auto reader = effective_read(*state);
    uint32_t count = 0u;
    uintptr_t hashes_ptr = 0u;
    if (!read_val(reader, state->light_group_count_addr, count) ||
        count > vehicle_light_group_max_count ||
        static_cast<uint32_t>(index) >= count ||
        !read_val(reader, state->light_group_hashes_ptr_addr, hashes_ptr) ||
        hashes_ptr < kMinValidPtr) {
        return VISE_OK;
    }

    const uintptr_t byte_off = static_cast<uintptr_t>(index) * sizeof(uint32_t);
    if (byte_off > std::numeric_limits<uintptr_t>::max() - hashes_ptr)
        return VISE_OK;

    uint32_t hash = 0u;
    if (!read_val(reader, hashes_ptr + byte_off, hash))
        return VISE_OK;

    ctx.set_return_u64(hash);
    return VISE_OK;
}

} // namespace

bool is_valid_vehicle_plate_text(const char* text) noexcept
{
    if (!text)
        return false;
    std::size_t len = 0u;
    while (text[len] != '\0') {
        if (len >= vehicle_plate_max_chars || !is_printable_ascii(text[len]))
            return false;
        ++len;
    }
    return len > 0u;
}

vise_status_t register_vehicle_cosmetics_natives(NativeRegistry& registry,
                                                 VehicleCosmeticsNativesState& state)
{
    struct Entry {
        uint64_t hash;
        NativeHandler fn;
        const char* name;
    };
    const std::array<Entry, 9> entries{{
        {set_vehicle_plate_text_hash, &set_vehicle_plate_text_native,
         set_vehicle_plate_text_name},
        {get_vehicle_plate_text_hash, &get_vehicle_plate_text_native,
         get_vehicle_plate_text_name},
        {get_paint_count_hash, &get_paint_count_native, get_paint_count_name},
        {get_paint_info_at_hash, &get_paint_info_at_native, get_paint_info_at_name},
        {get_paint_rgb_hash, &get_paint_rgb_native, get_paint_rgb_name},
        {get_vehicle_preset_count_hash, &get_vehicle_preset_count_native,
         get_vehicle_preset_count_name},
        {get_vehicle_preset_at_hash, &get_vehicle_preset_at_native, get_vehicle_preset_at_name},
        {get_vehicle_light_group_count_hash, &get_vehicle_light_group_count_native,
         get_vehicle_light_group_count_name},
        {get_vehicle_light_group_at_hash, &get_vehicle_light_group_at_native,
         get_vehicle_light_group_at_name},
    }};
    for (const auto& entry : entries) {
        const vise_status_t st = registry.register_native(entry.hash, entry.fn, &state, entry.name);
        if (st != VISE_OK)
            return st;
    }
    return VISE_OK;
}

} // namespace vise::core
