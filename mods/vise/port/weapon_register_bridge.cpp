// Upstream's WeaponRegisterBridge (core/src/core_dll.cpp, VISE 0.9.7). See
// weapon_register_bridge.hpp for what differs: only where its services come from.
#include "weapon_register_bridge.hpp"

#include <algorithm>
#include <chrono>
#include <cstring>
#include <new>
#include <string>

namespace vise::port {
namespace {

std::string format_hex_u32(uint32_t value)
{
    static constexpr char digits[] = "0123456789ABCDEF";
    std::string out = "0x00000000";
    for (std::size_t i = 0; i < 8u; ++i) {
        const unsigned shift = static_cast<unsigned>((7u - i) * 4u);
        out[2u + i] = digits[(value >> shift) & 0x0Fu];
    }
    return out;
}

std::string format_hex_u64(uint64_t value)
{
    static constexpr char digits[] = "0123456789ABCDEF";
    std::string out = "0x0000000000000000";
    for (std::size_t i = 0; i < 16u; ++i) {
        const unsigned shift = static_cast<unsigned>((15u - i) * 4u);
        out[2u + i] = digits[(value >> shift) & 0x0Fu];
    }
    return out;
}

// GetTickCount64 on Windows: milliseconds of a monotonic clock.
uint64_t tick_count_ms() noexcept
{
    return static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                                     std::chrono::steady_clock::now().time_since_epoch())
                                     .count());
}

struct GuardedCompare {
    const void* address = nullptr;
    const uint8_t* expected = nullptr;
    std::size_t length = 0u;
    bool equal = false;
};

void guarded_compare_thunk(void* user)
{
    auto& cmp = *static_cast<GuardedCompare*>(user);
    cmp.equal = std::memcmp(cmp.address, cmp.expected, cmp.length) == 0;
}

} // namespace

WeaponRegisterBridge::WeaponRegisterBridge(const WeaponBridgeServices& with) noexcept : services(with)
{
    api_table.size = static_cast<uint32_t>(sizeof(vise_weapon_api_v1));
    api_table.version = VISE_WEAPON_API_VERSION;
    api_table.ctx = this;
    api_table.register_weapon = &WeaponRegisterBridge::c_register_weapon;
    api_table.is_registered = &WeaponRegisterBridge::c_is_registered;
    api_table.registered_count = &WeaponRegisterBridge::c_registered_count;
    api_table.list_registered = &WeaponRegisterBridge::c_list_registered;
    api_table.is_available = &WeaponRegisterBridge::c_is_available;
}

void WeaponRegisterBridge::log(vise_log_level_t level, std::string_view message) const noexcept
{
    if (services.log)
        services.log(level, message);
}

// core_dll.cpp's log_runtime_fault: runtime().log_error with the handler and the fault.
void WeaponRegisterBridge::log_fault(std::string_view prefix, const void* target,
                                     const vise::core::FaultReport& report) const noexcept
{
    try {
        std::string message(prefix);
        if (target != nullptr) {
            message += " (handler=";
            message += format_hex_u64(static_cast<uint64_t>(reinterpret_cast<uintptr_t>(target)));
            message += ")";
        }
        message += ": ";
        message += vise::core::format_fault_report(report);
        log(VISE_LOG_ERROR, message);
    } catch (...) {
    }
}

vise_status_t WeaponRegisterBridge::text_override(uint32_t hash, const char* text) const noexcept
{
    if (!services.text_override)
        return VISE_ERR_UNAVAILABLE;
    return services.text_override(services.text_ctx, hash, text);
}

// core_dll.cpp's code_bytes_match, with the host's word on readability first: a fault or an
// unreadable page reads as "no match".
bool WeaponRegisterBridge::code_bytes_match(uintptr_t address) const noexcept
{
    if (address == 0u || !services.readable || !services.readable(address, kGameAllocBytes.size()))
        return false;
    GuardedCompare cmp{reinterpret_cast<const void*>(address), kGameAllocBytes.data(),
                       kGameAllocBytes.size(), false};
    const auto report = vise::core::invoke_guarded(guarded_compare_thunk, &cmp);
    return !report.faulted && cmp.equal;
}

bool WeaponRegisterBridge::image_slot_readable(uint32_t rva) const noexcept
{
    return services.readable &&
           services.readable(static_cast<uintptr_t>(image_base + rva), sizeof(uint64_t));
}

void WeaponRegisterBridge::locate(uint64_t base, uint32_t size) noexcept
{
    image_base = base;
    image_size = size;
    alloc_ok = false;
    alloc_fn = nullptr;
    const bool fits = size > 0x0AB83EC8u && 0x0AB83EC8u <= size && 0x04D9C140u + 10u <= size;
    if (fits && base != 0u) {
        const auto address = static_cast<uintptr_t>(base + kGameAllocRva);
        // Faulted prologue reads as "no match" so a hole in the image cannot take down init.
        alloc_ok = code_bytes_match(address);
        if (alloc_ok)
            alloc_fn = reinterpret_cast<GameAllocFn>(address);
    }
    log(fits ? VISE_LOG_INFO : VISE_LOG_WARN,
        fits ? "weapon catalog: watching 1.0.2.1 weapon and weaponspec singletons"
             : "weapon catalog: weapon singleton RVAs are outside the image");
    if (fits && !alloc_ok)
        log(VISE_LOG_WARN,
            "weapon catalog: game allocator does not match 1.0.2.1; entries stay unavailable");
}

void WeaponRegisterBridge::shutdown() noexcept
{
    if (!registry.enter())
        return;
    RestoreWork work{this};
    const auto fault = vise::core::invoke_guarded(&WeaponRegisterBridge::restore_thunk, &work);
    if (fault.faulted)
        log_fault("weapon catalog restore faulted: ", nullptr, fault);
    registry.leave();
}

void WeaponRegisterBridge::tick() noexcept
{
    if (image_base == 0u)
        return;
    const uint64_t now = tick_count_ms();
    if (last_label_tick_ms != 0u && now - last_label_tick_ms < 1000u)
        return;
    last_label_tick_ms = now;
    if (!registry.enter())
        return;
    std::array<vise::core::WeaponInfoRecord, vise::core::kWeaponMaxCustom> rows{};
    uint32_t count = 0u;
    const auto listed =
        registry.list_registered(rows.data(), static_cast<uint32_t>(rows.size()), &count);
    if (listed == VISE_OK) {
        for (uint32_t i = 0u; i < count; ++i) {
            const auto& row = rows[i];
            if (!row.label || row.label[0] == '\0')
                continue;
            (void)text_override(row.spec_hash, row.label);
            if (row.label_text != 0u && row.label_text != row.spec_hash)
                (void)text_override(row.label_text, row.label);
        }
    }
    registry.leave();
}

bool WeaponRegisterBridge::resolve_live(vise::core::WeaponTablesView& view) const noexcept
{
    if (image_base == 0u || image_size == 0u || !alloc_ok || !alloc_fn)
        return false;
    if (image_size < sizeof(uint64_t) || 0x0AB83EC0u + 8u > image_size ||
        0x0A922FC0u + 8u > image_size || 0x0AAE38B8u + 8u > image_size)
        return false;
    if (!image_slot_readable(0x0AB83EC0u) || !image_slot_readable(0x0A922FC0u) ||
        !image_slot_readable(0x0AAE38B8u))
        return false;
    const auto* image = reinterpret_cast<const uint8_t*>(static_cast<uintptr_t>(image_base));
    uint8_t* db = nullptr;
    auto* weapon_header = static_cast<vise::core::WeaponCatalogHeader*>(nullptr);
    auto* spec_header = static_cast<vise::core::WeaponCatalogHeader*>(nullptr);
    uint64_t weapon = 0u;
    uint64_t spec = 0u;
    std::memcpy(&db, image + 0x0AB83EC0u, sizeof(db));
    std::memcpy(&weapon, image + 0x0A922FC0u, sizeof(weapon));
    std::memcpy(&spec, image + 0x0AAE38B8u, sizeof(spec));
    weapon_header =
        reinterpret_cast<vise::core::WeaponCatalogHeader*>(static_cast<uintptr_t>(weapon));
    spec_header = reinterpret_cast<vise::core::WeaponCatalogHeader*>(static_cast<uintptr_t>(spec));
    if (!sane(db) || !sane(weapon_header) || !sane(spec_header))
        return false;
    if (!header_usable(weapon_header) || !header_usable(spec_header))
        return false;
    view.db_base = db;
    view.weapon_header = weapon_header;
    view.spec_header = spec_header;
    view.alloc = &WeaponRegisterBridge::live_alloc;
    view.alloc_user = const_cast<WeaponRegisterBridge*>(this);
    view.item_hook = &WeaponRegisterBridge::live_item_hook;
    view.item_user = const_cast<WeaponRegisterBridge*>(this);
    return true;
}

bool WeaponRegisterBridge::sane(const void* pointer) noexcept
{
    const auto address = reinterpret_cast<uintptr_t>(pointer);
    return pointer != nullptr && address >= 0x10000u && address <= 0x00007FFFFFFEFFFFull;
}

bool WeaponRegisterBridge::header_usable(const vise::core::WeaponCatalogHeader* header) noexcept
{
    if (!header || !sane(header) || (reinterpret_cast<uintptr_t>(header) & 7u) != 0u)
        return false;
    if (header->capacity > vise::core::kWeaponMaxCatalogRows || header->count > header->capacity)
        return false;
    if (header->count > 0u && (header->offsets == 0u || (header->offsets & 3u) != 0u))
        return false;
    return true;
}

void* WeaponRegisterBridge::live_alloc(void* user, size_t size) noexcept
{
    auto* self = static_cast<WeaponRegisterBridge*>(user);
    if (!self || !self->alloc_fn || size == 0u)
        return nullptr;
    return self->alloc_fn(16u, static_cast<uint64_t>(size));
}

vise_status_t WeaponRegisterBridge::live_item_hook(void* user,
                                                   const vise::core::WeaponItemHookRequest& request,
                                                   vise::core::WeaponItemHookResult& result) noexcept
{
    // Upstream ignores `user` and reaches its globals; here they are this bridge's services.
    const auto* self = static_cast<const WeaponRegisterBridge*>(user);
    if (!self || !self->services.register_labeled)
        return VISE_ERR_UNAVAILABLE;
    const auto register_labeled = self->services.register_labeled;
    uint32_t label_text = 0u;
    uint32_t icon_swapped = 0u;
    uint32_t effective_template = request.template_item_hash;
    int32_t status = register_labeled(request.item_hash, effective_template, request.label,
                                      request.template_icon_key, request.icon_key, &label_text,
                                      &icon_swapped);
    if (status == -2 && request.template_weapon_hash != 0u &&
        request.template_weapon_hash != effective_template) {
        // In the 1.0.2.1 build, catalog A (0x0A922FC0) holds the ITEMDATABASE
        // weaponspec_*_default keys while catalog B (0x0AAE38B8) holds
        // child spec keys absent from ITEMDATABASE. Fall back cleanly.
        effective_template = request.template_weapon_hash;
        status = register_labeled(request.item_hash, effective_template, request.label,
                                  request.template_icon_key, request.icon_key, &label_text,
                                  &icon_swapped);
    }
    result.label_text = label_text;
    result.icon_swapped = icon_swapped;
    if (status != 1) {
        try {
            self->log(VISE_LOG_WARN, "weapon catalog: item clone for " +
                                         format_hex_u32(request.item_hash) + " (template " +
                                         format_hex_u32(effective_template) + ") failed (" +
                                         std::to_string(status) + ")");
        } catch (...) {
        }
        if (status == -2)
            return VISE_ERR_NOT_FOUND;
        if (status == -4)
            return VISE_ERR_INVALID_ARG;
        return VISE_ERR_UNAVAILABLE;
    }
    if (request.weapon_hash != 0u && request.weapon_hash != request.item_hash) {
        uint32_t w_label_text = 0u;
        uint32_t w_icon_swapped = 0u;
        (void)register_labeled(request.weapon_hash, effective_template, request.label,
                               request.template_icon_key, request.icon_key, &w_label_text,
                               &w_icon_swapped);
        if (request.label && request.label[0] != '\0') {
            (void)self->text_override(request.weapon_hash, request.label);
            if (w_label_text != 0u && w_label_text != request.weapon_hash)
                (void)self->text_override(w_label_text, request.label);
        }
    }
    if (request.label && request.label[0] != '\0') {
        const vise_status_t label_status = self->text_override(request.item_hash, request.label);
        if (label_status == VISE_OK) {
            if (label_text != 0u && label_text != request.item_hash)
                (void)self->text_override(label_text, request.label);
            result.label_served = 1u;
        }
    }
    return VISE_OK;
}

void WeaponRegisterBridge::ready_thunk(void* user)
{
    auto& work = *static_cast<ReadyWork*>(user);
    vise::core::WeaponTablesView view{};
    work.ready = work.self && work.self->resolve_live(view);
}

void WeaponRegisterBridge::register_thunk(void* user)
{
    auto& work = *static_cast<RegisterWork*>(user);
    vise::core::WeaponTablesView view{};
    if (!work.self || !work.self->resolve_live(view)) {
        work.status = VISE_ERR_UNAVAILABLE;
        return;
    }
    work.status = work.self->registry.register_entered(view, work.request, work.record);
}

void WeaponRegisterBridge::restore_thunk(void* user)
{
    auto& work = *static_cast<RestoreWork*>(user);
    if (!work.self)
        return;
    vise::core::WeaponTablesView view{};
    work.self->registry.restore_entered(view);
}

vise_status_t WeaponRegisterBridge::register_live(const vise_weapon_register_v1& item,
                                                  vise_weapon_info_v1& out) noexcept
{
    if (!alloc_ok || image_base == 0u)
        return VISE_ERR_UNAVAILABLE;
    RegisterWork work{};
    work.self = this;
    work.request.weapon_hash = item.weapon_hash;
    work.request.spec_hash = item.spec_hash;
    work.request.template_hash = item.template_hash;
    work.request.template_spec_hash = item.template_spec_hash;
    work.request.flags = item.flags;
    work.request.label = item.label;
    work.request.icon_name = item.icon_name;
    work.request.template_icon_name = item.template_icon_name;
    work.request.icon_key = item.icon_key;
    work.request.template_icon_key = item.template_icon_key;
    if (!registry.enter())
        return VISE_ERR_INTERNAL;
    const auto fault = vise::core::invoke_guarded(&WeaponRegisterBridge::register_thunk, &work);
    if (fault.faulted) {
        RestoreWork restore{this};
        const auto restore_fault =
            vise::core::invoke_guarded(&WeaponRegisterBridge::restore_thunk, &restore);
        registry.leave();
        if (restore_fault.faulted)
            log_fault("weapon catalog restore after register faulted: ", nullptr, restore_fault);
        log_fault("weapon catalog register faulted; rows rolled back: ", item.label, fault);
        return VISE_ERR_INTERNAL;
    }
    registry.leave();
    if (work.status != VISE_OK)
        return work.status;
    const uint32_t size = out.size;
    out.weapon_hash = work.record.weapon_hash;
    out.spec_hash = work.record.spec_hash;
    out.template_weapon_hash = work.record.template_weapon_hash;
    out.template_spec_hash = work.record.template_spec_hash;
    out.label_text = work.record.label_text;
    out.icon_key = work.record.icon_key;
    out.template_icon_key = work.record.template_icon_key;
    out.icon_swapped = work.record.icon_swapped;
    out.droppable = work.record.droppable;
    out.label = work.record.label;
    out.icon_name = work.record.icon_name;
    out.size = size;
    try {
        log(VISE_LOG_INFO, "weapon catalog: registered " + format_hex_u32(out.weapon_hash) +
                               " / spec " + format_hex_u32(out.spec_hash) + " from " +
                               format_hex_u32(out.template_weapon_hash) + " / " +
                               format_hex_u32(out.template_spec_hash));
    } catch (...) {
    }
    return VISE_OK;
}

vise_status_t VISE_CALL WeaponRegisterBridge::c_register_weapon(
    void* ctx, const vise_weapon_register_v1* request, vise_weapon_info_v1* out) noexcept
{
    if (!ctx || !request || !out)
        return VISE_ERR_INVALID_ARG;
    if (request->size < sizeof(vise_weapon_register_v1) || out->size < sizeof(vise_weapon_info_v1))
        return VISE_ERR_ABI_MISMATCH;
    try {
        return static_cast<WeaponRegisterBridge*>(ctx)->register_live(*request, *out);
    } catch (const std::bad_alloc&) {
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

int32_t VISE_CALL WeaponRegisterBridge::c_is_registered(void* ctx, uint32_t weapon_or_spec_hash) noexcept
{
    if (!ctx)
        return 0;
    try {
        return static_cast<WeaponRegisterBridge*>(ctx)->registry.is_registered(weapon_or_spec_hash)
                   ? 1
                   : 0;
    } catch (...) {
        return 0;
    }
}

uint32_t VISE_CALL WeaponRegisterBridge::c_registered_count(void* ctx) noexcept
{
    if (!ctx)
        return 0u;
    try {
        return static_cast<WeaponRegisterBridge*>(ctx)->registry.registered_count();
    } catch (...) {
        return 0u;
    }
}

vise_status_t VISE_CALL WeaponRegisterBridge::c_list_registered(void* ctx, vise_weapon_info_v1* out,
                                                                uint32_t cap,
                                                                uint32_t* out_count) noexcept
{
    if (!ctx || !out_count)
        return VISE_ERR_INVALID_ARG;
    if (cap == 0u) {
        *out_count = 0u;
        return VISE_OK;
    }
    if (!out)
        return VISE_ERR_INVALID_ARG;
    const uint32_t limit = std::min(cap, vise::core::kWeaponMaxCustom);
    for (uint32_t i = 0u; i < limit; ++i) {
        if (out[i].size < sizeof(vise_weapon_info_v1))
            return VISE_ERR_ABI_MISMATCH;
    }
    try {
        std::array<vise::core::WeaponInfoRecord, vise::core::kWeaponMaxCustom> rows{};
        uint32_t count = 0u;
        const auto status = static_cast<WeaponRegisterBridge*>(ctx)->registry.list_registered(
            rows.data(), limit, &count);
        if (status != VISE_OK)
            return status;
        if (count > limit)
            count = limit;
        for (uint32_t i = 0u; i < count; ++i) {
            const uint32_t size = out[i].size;
            out[i].weapon_hash = rows[i].weapon_hash;
            out[i].spec_hash = rows[i].spec_hash;
            out[i].template_weapon_hash = rows[i].template_weapon_hash;
            out[i].template_spec_hash = rows[i].template_spec_hash;
            out[i].label_text = rows[i].label_text;
            out[i].icon_key = rows[i].icon_key;
            out[i].template_icon_key = rows[i].template_icon_key;
            out[i].icon_swapped = rows[i].icon_swapped;
            out[i].droppable = rows[i].droppable;
            out[i].label = rows[i].label;
            out[i].icon_name = rows[i].icon_name;
            out[i].size = size;
        }
        *out_count = count;
        return VISE_OK;
    } catch (const std::bad_alloc&) {
        return VISE_ERR_OUT_OF_MEMORY;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

int32_t VISE_CALL WeaponRegisterBridge::c_is_available(void* ctx) noexcept
{
    if (!ctx)
        return 0;
    try {
        ReadyWork work{static_cast<const WeaponRegisterBridge*>(ctx), false};
        const auto fault = vise::core::invoke_guarded(&WeaponRegisterBridge::ready_thunk, &work);
        return !fault.faulted && work.ready ? 1 : 0;
    } catch (...) {
        return 0;
    }
}

} // namespace vise::port
