// The port's WeaponRegisterBridge (port/weapon_register_bridge.cpp) against a fake title image:
// a sparse mapping as large as the 1.0.2.1 image, holding the allocator prologue (which really
// runs: it swaps the arguments and jumps to an ms_abi test allocator), the three catalog
// singletons, and catalogs laid out as upstream's core/tests/weapon_register_tests.cpp lays them
// out. Driven from tests/weapon_register.rs.
#include "weapon_register_bridge.hpp"

#include <sys/mman.h>
#include <unistd.h>

#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <string>
#include <vector>

namespace {

using vise::core::WeaponCatalogHeader;
using vise::port::WeaponBridgeServices;
using vise::port::WeaponRegisterBridge;

constexpr uint32_t kImageSize = 0x0AB84000u;
constexpr uint32_t kStubRva = WeaponRegisterBridge::kGameAllocRva + 0x10u;

constexpr uint32_t kTemplateWeapon = 0x28950C71u;
constexpr uint32_t kTemplateSpec = 0xED6E6008u;
constexpr uint32_t kOtherWeapon = 0x10000001u;
constexpr uint32_t kOtherSpec = 0x10000002u;
constexpr uint32_t kNewWeapon = 0x50000001u;
constexpr uint32_t kNewSpec = 0x60000001u;

std::string g_failure;

#define REQUIRE(expr)                                                                              \
    do {                                                                                           \
        if (!(expr)) {                                                                             \
            g_failure = std::string("line ") + std::to_string(__LINE__) + ": " #expr;              \
            return;                                                                                \
        }                                                                                          \
    } while (0)

void write_u32(void* p, size_t off, uint32_t v) { std::memcpy(static_cast<uint8_t*>(p) + off, &v, 4); }
void write_u64(void* p, size_t off, uint64_t v) { std::memcpy(static_cast<uint8_t*>(p) + off, &v, 8); }
uint32_t read_u32(const void* p, size_t off)
{
    uint32_t v = 0;
    std::memcpy(&v, static_cast<const uint8_t*>(p) + off, 4);
    return v;
}

// The catalogs and the memory the title's allocator hands out.
struct World {
    static constexpr size_t kArenaSize = 1u << 20;
    uint8_t* arena = static_cast<uint8_t*>(std::malloc(kArenaSize));
    size_t cursor = 0x100;
    alignas(8) WeaponCatalogHeader weapon_header{};
    alignas(8) WeaponCatalogHeader spec_header{};
    uint64_t stock_weapon_offsets = 0;
    uint64_t stock_spec_offsets = 0;

    void* take(size_t size, size_t align)
    {
        const size_t aligned = (cursor + align - 1u) & ~(align - 1u);
        if (aligned + size > kArenaSize)
            return nullptr;
        cursor = aligned + size;
        std::memset(arena + aligned, 0, size);
        return arena + aligned;
    }

    void build()
    {
        std::memset(arena, 0, kArenaSize);
        cursor = 0x100;
        auto* template_info = static_cast<uint8_t*>(take(0x200, 16));
        auto* other_info = static_cast<uint8_t*>(take(0x200, 16));
        auto* template_weapon = static_cast<uint8_t*>(take(vise::core::kWeaponEntrySize, 16));
        auto* other_weapon = static_cast<uint8_t*>(take(vise::core::kWeaponEntrySize, 16));
        auto* template_spec = static_cast<uint8_t*>(take(vise::core::kWeaponSpecEntrySize, 16));
        auto* other_spec = static_cast<uint8_t*>(take(vise::core::kWeaponSpecEntrySize, 16));
        auto entry = [](uint8_t* at, size_t size, uint32_t key, const void* info) {
            std::memset(at, 0x5A, size);
            write_u32(at, vise::core::kWeaponEntryKey, key);
            at[vise::core::kWeaponEntryValid] = 1u;
            at[vise::core::kWeaponEntryNeedsBuild] = 0u;
            write_u64(at, vise::core::kWeaponEntryInfo, reinterpret_cast<uintptr_t>(info));
        };
        entry(other_weapon, vise::core::kWeaponEntrySize, kOtherWeapon, other_info);
        entry(template_weapon, vise::core::kWeaponEntrySize, kTemplateWeapon, template_info);
        entry(other_spec, vise::core::kWeaponSpecEntrySize, kOtherSpec, other_weapon);
        entry(template_spec, vise::core::kWeaponSpecEntrySize, kTemplateSpec, template_weapon);
        write_u64(other_spec, 0x10u, reinterpret_cast<uintptr_t>(template_info));
        write_u64(template_spec, 0x10u, reinterpret_cast<uintptr_t>(template_info));

        auto* weapon_offsets = static_cast<uint8_t*>(take(8, 16));
        auto* spec_offsets = static_cast<uint8_t*>(take(8, 16));
        write_u32(weapon_offsets, 0, static_cast<uint32_t>(other_weapon - arena));
        write_u32(weapon_offsets, 4, static_cast<uint32_t>(template_weapon - arena));
        write_u32(spec_offsets, 0, static_cast<uint32_t>(other_spec - arena));
        write_u32(spec_offsets, 4, static_cast<uint32_t>(template_spec - arena));

        weapon_header = WeaponCatalogHeader{};
        weapon_header.vtable = 0x1111u;
        weapon_header.capacity = 8u;
        weapon_header.count = 2u;
        weapon_header.offsets = reinterpret_cast<uintptr_t>(weapon_offsets);
        weapon_header.sorted = 1u;
        spec_header = WeaponCatalogHeader{};
        spec_header.vtable = 0x2222u;
        spec_header.capacity = 8u;
        spec_header.count = 2u;
        spec_header.offsets = reinterpret_cast<uintptr_t>(spec_offsets);
        spec_header.sorted = 1u;
        stock_weapon_offsets = weapon_header.offsets;
        stock_spec_offsets = spec_header.offsets;
    }

    std::vector<uint32_t> keys(const WeaponCatalogHeader& header) const
    {
        std::vector<uint32_t> out;
        const auto* offsets = reinterpret_cast<const uint8_t*>(static_cast<uintptr_t>(header.offsets));
        for (uint32_t i = 0; i < header.count; ++i)
            out.push_back(read_u32(arena + read_u32(offsets, i * 4u), vise::core::kWeaponEntryKey));
        return out;
    }
};

World g_world;

struct AllocCall {
    uint64_t size;
    uint64_t align;
};
std::vector<AllocCall> g_alloc_calls;

// Where the title allocator's prologue jumps: (size, align) in rcx/rdx after its swap.
void* VISE_GAME_CALL test_game_alloc(uint64_t size, uint64_t align)
{
    g_alloc_calls.push_back({size, align});
    if (align != 16u || size == 0u || size > World::kArenaSize)
        return nullptr;
    return g_world.take(static_cast<size_t>(size), 16u);
}

uint8_t* g_image = nullptr;

void set_code_page(bool writable)
{
    const auto page = uintptr_t{4096};
    const auto at = reinterpret_cast<uintptr_t>(g_image) + WeaponRegisterBridge::kGameAllocRva;
    (void)mprotect(reinterpret_cast<void*>(at & ~(page - 1u)), page,
                   writable ? (PROT_READ | PROT_WRITE) : (PROT_READ | PROT_EXEC));
}

void write_prologue(bool matching)
{
    set_code_page(true);
    uint8_t* code = g_image + WeaponRegisterBridge::kGameAllocRva;
    std::memcpy(code, WeaponRegisterBridge::kGameAllocBytes.data(),
                WeaponRegisterBridge::kGameAllocBytes.size());
    if (!matching)
        code[1] = 0x8B;
    const int32_t rel = static_cast<int32_t>(kStubRva - (WeaponRegisterBridge::kGameAllocRva + 14u));
    std::memcpy(code + 10, &rel, 4);
    uint8_t* stub = g_image + kStubRva;
    stub[0] = 0x48; // movabs rax, test_game_alloc
    stub[1] = 0xB8;
    write_u64(stub, 2, reinterpret_cast<uintptr_t>(&test_game_alloc));
    stub[10] = 0xFF; // jmp rax
    stub[11] = 0xE0;
    set_code_page(false);
}

bool map_image()
{
    if (g_image)
        return true;
    void* at = mmap(nullptr, kImageSize, PROT_READ | PROT_WRITE,
                    MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (at == MAP_FAILED)
        return false;
    g_image = static_cast<uint8_t*>(at);
    return true;
}

void publish_singletons()
{
    write_u64(g_image, vise::core::kWeaponDbBaseRva, reinterpret_cast<uintptr_t>(g_world.arena));
    write_u64(g_image, vise::core::kWeaponCatalogRva, reinterpret_cast<uintptr_t>(&g_world.weapon_header));
    write_u64(g_image, vise::core::kWeaponSpecCatalogRva, reinterpret_cast<uintptr_t>(&g_world.spec_header));
}

// Fake native items / game UI / host, recording what the bridge asks of them.
struct LabeledCall {
    uint32_t hash;
    uint32_t template_hash;
    std::string label;
};
std::vector<LabeledCall> g_labeled_calls;
int32_t (*g_labeled_answer)(uint32_t hash, uint32_t template_hash) = nullptr;

struct OverrideCall {
    uint32_t hash;
    std::string text;
};
std::vector<OverrideCall> g_overrides;
uintptr_t g_unreadable = 0u;
int g_text_ctx = 0;

uint32_t label_text_of(uint32_t hash) { return 0xA0000000u | (hash & 0xFFFFu); }

int32_t fake_register_labeled(uint32_t hash, uint32_t template_hash, const char* label, uint64_t,
                              uint64_t, uint32_t* out_label_text, uint32_t* out_icon_swapped) noexcept
{
    g_labeled_calls.push_back({hash, template_hash, label ? label : ""});
    const int32_t status = g_labeled_answer ? g_labeled_answer(hash, template_hash) : 1;
    if (status == 1) {
        if (out_label_text)
            *out_label_text = label_text_of(hash);
        if (out_icon_swapped)
            *out_icon_swapped = 2u;
    }
    return status;
}

vise_status_t fake_text_override(void* ctx, uint32_t hash, const char* text) noexcept
{
    if (ctx != &g_text_ctx)
        return VISE_ERR_INTERNAL;
    g_overrides.push_back({hash, text ? text : ""});
    return VISE_OK;
}

bool fake_readable(uintptr_t address, size_t size) noexcept
{
    return !(g_unreadable != 0u && g_unreadable >= address && g_unreadable < address + size);
}

void quiet_log(vise_log_level_t, std::string_view) noexcept {}

WeaponBridgeServices services()
{
    WeaponBridgeServices s{};
    s.register_labeled = &fake_register_labeled;
    s.text_override = &fake_text_override;
    s.text_ctx = &g_text_ctx;
    s.readable = &fake_readable;
    s.log = &quiet_log;
    return s;
}

void reset(bool matching_prologue = true)
{
    g_world.build();
    write_prologue(matching_prologue);
    publish_singletons();
    g_alloc_calls.clear();
    g_labeled_calls.clear();
    g_labeled_answer = nullptr;
    g_overrides.clear();
    g_unreadable = 0u;
}

vise_weapon_register_v1 katana()
{
    vise_weapon_register_v1 r{};
    r.size = sizeof(r);
    r.weapon_hash = kNewWeapon;
    r.spec_hash = kNewSpec;
    r.template_hash = kTemplateSpec;
    r.label = "Katana";
    r.icon_name = "weaponspec_melee_katana_default";
    r.template_icon_name = "weaponspec_melee_machete_default";
    return r;
}

vise_status_t register_katana(WeaponRegisterBridge& bridge, vise_weapon_info_v1& out)
{
    const auto* api = bridge.api();
    const vise_weapon_register_v1 request = katana();
    out = vise_weapon_info_v1{};
    out.size = sizeof(out);
    return api->register_weapon(api->ctx, &request, &out);
}

bool has_override(uint32_t hash, const char* text)
{
    for (const auto& o : g_overrides)
        if (o.hash == hash && o.text == text)
            return true;
    return false;
}

void registers_through_the_title_allocator()
{
    reset();
    WeaponRegisterBridge bridge(services());
    bridge.locate(reinterpret_cast<uintptr_t>(g_image), kImageSize);
    REQUIRE(bridge.alloc_ok);
    const auto* api = bridge.api();
    REQUIRE(api->is_available(api->ctx) == 1);

    vise_weapon_info_v1 out{};
    REQUIRE(register_katana(bridge, out) == VISE_OK);
    // Every block came from the title's allocator, called (align 16, size) in its own ABI.
    REQUIRE(!g_alloc_calls.empty());
    bool saw_weapon = false;
    bool saw_spec = false;
    for (const auto& call : g_alloc_calls) {
        REQUIRE(call.align == 16u);
        saw_weapon |= call.size == vise::core::kWeaponEntrySize;
        saw_spec |= call.size == vise::core::kWeaponSpecEntrySize;
    }
    REQUIRE(saw_weapon && saw_spec);
    REQUIRE(g_world.weapon_header.count == 3u);
    REQUIRE(g_world.spec_header.count == 3u);
    const auto weapon_keys = g_world.keys(g_world.weapon_header);
    REQUIRE((weapon_keys == std::vector<uint32_t>{kOtherWeapon, kTemplateWeapon, kNewWeapon}));

    // The spec item, then the weapon item, both cloned from the template spec.
    REQUIRE(g_labeled_calls.size() == 2u);
    REQUIRE(g_labeled_calls[0].hash == kNewSpec && g_labeled_calls[0].template_hash == kTemplateSpec);
    REQUIRE(g_labeled_calls[0].label == "Katana");
    REQUIRE(g_labeled_calls[1].hash == kNewWeapon && g_labeled_calls[1].template_hash == kTemplateSpec);
    // Labels served for both hashes and both text hashes.
    REQUIRE(g_overrides.size() == 4u);
    REQUIRE(has_override(kNewWeapon, "Katana"));
    REQUIRE(has_override(label_text_of(kNewWeapon), "Katana"));
    REQUIRE(has_override(kNewSpec, "Katana"));
    REQUIRE(has_override(label_text_of(kNewSpec), "Katana"));

    REQUIRE(out.size == sizeof(out));
    REQUIRE(out.weapon_hash == kNewWeapon && out.spec_hash == kNewSpec);
    REQUIRE(out.template_weapon_hash == kTemplateWeapon && out.template_spec_hash == kTemplateSpec);
    REQUIRE(out.label_text == label_text_of(kNewSpec));
    REQUIRE(out.icon_swapped == 2u);
    REQUIRE(out.label && std::strcmp(out.label, "Katana") == 0);
    REQUIRE(api->is_registered(api->ctx, kNewSpec) == 1);
    REQUIRE(api->is_registered(api->ctx, kNewWeapon) == 1);
    REQUIRE(api->registered_count(api->ctx) == 1u);
    vise_weapon_info_v1 listed[2]{};
    listed[0].size = sizeof(listed[0]);
    listed[1].size = sizeof(listed[1]);
    uint32_t count = 0;
    REQUIRE(api->list_registered(api->ctx, listed, 2u, &count) == VISE_OK);
    REQUIRE(count == 1u && listed[0].spec_hash == kNewSpec && listed[0].size == sizeof(listed[0]));
}

void tick_serves_the_labels_again_once_a_second()
{
    reset();
    WeaponRegisterBridge bridge(services());
    bridge.locate(reinterpret_cast<uintptr_t>(g_image), kImageSize);
    vise_weapon_info_v1 out{};
    REQUIRE(register_katana(bridge, out) == VISE_OK);
    g_overrides.clear();
    bridge.tick();
    REQUIRE(g_overrides.size() == 2u);
    REQUIRE(has_override(kNewSpec, "Katana"));
    REQUIRE(has_override(label_text_of(kNewSpec), "Katana"));
    g_overrides.clear();
    bridge.tick();
    REQUIRE(g_overrides.empty());
}

void falls_back_to_the_weapon_template()
{
    reset();
    g_labeled_answer = [](uint32_t, uint32_t template_hash) -> int32_t {
        return template_hash == kTemplateSpec ? -2 : 1;
    };
    WeaponRegisterBridge bridge(services());
    bridge.locate(reinterpret_cast<uintptr_t>(g_image), kImageSize);
    vise_weapon_info_v1 out{};
    REQUIRE(register_katana(bridge, out) == VISE_OK);
    REQUIRE(g_labeled_calls.size() == 3u);
    REQUIRE(g_labeled_calls[0].hash == kNewSpec && g_labeled_calls[0].template_hash == kTemplateSpec);
    REQUIRE(g_labeled_calls[1].hash == kNewSpec && g_labeled_calls[1].template_hash == kTemplateWeapon);
    REQUIRE(g_labeled_calls[2].hash == kNewWeapon && g_labeled_calls[2].template_hash == kTemplateWeapon);
}

void refused_item_clone_rolls_the_catalogs_back()
{
    reset();
    g_labeled_answer = [](uint32_t, uint32_t) -> int32_t { return -4; };
    WeaponRegisterBridge bridge(services());
    bridge.locate(reinterpret_cast<uintptr_t>(g_image), kImageSize);
    vise_weapon_info_v1 out{};
    REQUIRE(register_katana(bridge, out) == VISE_ERR_INVALID_ARG);
    REQUIRE(g_world.weapon_header.count == 2u && g_world.spec_header.count == 2u);
    REQUIRE(g_world.weapon_header.offsets == g_world.stock_weapon_offsets);
    REQUIRE(g_world.spec_header.offsets == g_world.stock_spec_offsets);
    REQUIRE(bridge.api()->registered_count(bridge.api()->ctx) == 0u);

    reset();
    g_labeled_answer = [](uint32_t, uint32_t) -> int32_t { return 0; }; // native items not ready
    vise_weapon_info_v1 out2{};
    REQUIRE(register_katana(bridge, out2) == VISE_ERR_UNAVAILABLE);
    REQUIRE(g_world.weapon_header.count == 2u);
}

void shutdown_puts_the_catalogs_back()
{
    reset();
    WeaponRegisterBridge bridge(services());
    bridge.locate(reinterpret_cast<uintptr_t>(g_image), kImageSize);
    vise_weapon_info_v1 out{};
    REQUIRE(register_katana(bridge, out) == VISE_OK);
    REQUIRE(g_world.weapon_header.count == 3u);
    bridge.shutdown();
    REQUIRE(g_world.weapon_header.count == 2u && g_world.spec_header.count == 2u);
    REQUIRE(g_world.weapon_header.offsets == g_world.stock_weapon_offsets);
    REQUIRE(g_world.spec_header.offsets == g_world.stock_spec_offsets);
    REQUIRE(bridge.api()->registered_count(bridge.api()->ctx) == 0u);
}

void a_different_allocator_leaves_it_unavailable()
{
    reset(false);
    WeaponRegisterBridge bridge(services());
    bridge.locate(reinterpret_cast<uintptr_t>(g_image), kImageSize);
    REQUIRE(!bridge.alloc_ok);
    REQUIRE(bridge.api()->is_available(bridge.api()->ctx) == 0);
    vise_weapon_info_v1 out{};
    REQUIRE(register_katana(bridge, out) == VISE_ERR_UNAVAILABLE);
    REQUIRE(g_alloc_calls.empty());
    REQUIRE(g_world.weapon_header.count == 2u);
}

void unusable_catalogs_leave_it_unavailable()
{
    reset();
    WeaponRegisterBridge bridge(services());
    bridge.locate(reinterpret_cast<uintptr_t>(g_image), kImageSize);
    REQUIRE(bridge.api()->is_available(bridge.api()->ctx) == 1);
    g_world.spec_header.count = g_world.spec_header.capacity + 1u;
    REQUIRE(bridge.api()->is_available(bridge.api()->ctx) == 0);
    vise_weapon_info_v1 out{};
    REQUIRE(register_katana(bridge, out) == VISE_ERR_UNAVAILABLE);
    REQUIRE(g_alloc_calls.empty());

    reset();
    // A singleton slot the host calls unreadable.
    g_unreadable = reinterpret_cast<uintptr_t>(g_image) + vise::core::kWeaponCatalogRva;
    REQUIRE(bridge.api()->is_available(bridge.api()->ctx) == 0);
    g_unreadable = 0u;
    REQUIRE(bridge.api()->is_available(bridge.api()->ctx) == 1);

    // An image too small for the singletons is never located.
    WeaponRegisterBridge small(services());
    small.locate(reinterpret_cast<uintptr_t>(g_image), 0x0A000000u);
    REQUIRE(!small.alloc_ok);
    REQUIRE(small.api()->is_available(small.api()->ctx) == 0);
}

std::mutex g_serial;

} // namespace

extern "C" const char* vise_weapon_register_test(const char* name)
{
    std::lock_guard<std::mutex> lock(g_serial);
    g_failure.clear();
    if (!map_image())
        return "could not map the fake image";
    const std::string which = name ? name : "";
    if (which == "registers_through_the_title_allocator")
        registers_through_the_title_allocator();
    else if (which == "tick_serves_the_labels_again_once_a_second")
        tick_serves_the_labels_again_once_a_second();
    else if (which == "falls_back_to_the_weapon_template")
        falls_back_to_the_weapon_template();
    else if (which == "refused_item_clone_rolls_the_catalogs_back")
        refused_item_clone_rolls_the_catalogs_back();
    else if (which == "shutdown_puts_the_catalogs_back")
        shutdown_puts_the_catalogs_back();
    else if (which == "a_different_allocator_leaves_it_unavailable")
        a_different_allocator_leaves_it_unavailable();
    else if (which == "unusable_catalogs_leave_it_unavailable")
        unusable_catalogs_leave_it_unavailable();
    else
        g_failure = "no such case";
    return g_failure.empty() ? nullptr : g_failure.c_str();
}
