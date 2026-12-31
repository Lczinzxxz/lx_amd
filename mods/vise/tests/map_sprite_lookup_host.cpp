// Tests that VISE's map-sprite lookup detour forwards stock keys to the title's lookup
// using the title's Windows x64 ABI (VISE_GAME_CALL / ms_abi), not System V ABI.

#include "vise/game_ui_runtime.hpp"
#include "vise/native_registry.hpp"
#include "vise/sprite_budget.hpp"

#include <atomic>
#include <cstdint>
#include <cstring>
#include <string>

namespace {

std::atomic<uint32_t> g_seen_key{0u};
std::atomic<uint32_t> g_call_count{0u};
std::atomic<uint32_t> g_to_text_return{0u};
std::atomic<uint32_t> g_to_text_calls{0u};
std::atomic<uint32_t> g_to_text_seen_other{0u};
std::atomic<uint8_t> g_to_text_seen_has_other{0u};
std::atomic<const void*> g_to_text_seen_list{nullptr};
int g_fake_record = 42;
std::string g_failure;

const void* VISE_GAME_CALL fake_title_sprite_lookup(uint32_t key) noexcept {
    g_seen_key.store(key, std::memory_order_release);
    g_call_count.fetch_add(1u, std::memory_order_acq_rel);
    return &g_fake_record;
}

uint32_t VISE_GAME_CALL fake_title_settings_to_text(
    void* list, void* /*to*/, uint64_t /*size*/, uint32_t /*type*/, void* /*rule*/,
    const void* /*from*/, uint64_t /*from_size*/, uint8_t /*from_type*/, void* /*from_rule*/) noexcept {
    g_to_text_calls.fetch_add(1u, std::memory_order_acq_rel);
    g_to_text_seen_list.store(list, std::memory_order_release);
    if (list) {
        const auto* bytes = static_cast<const uint8_t*>(list);
        uint32_t other = 0u;
        std::memcpy(&other, bytes + 20u, sizeof(other));
        g_to_text_seen_has_other.store(bytes[16u], std::memory_order_release);
        g_to_text_seen_other.store(other, std::memory_order_release);
    }
    return g_to_text_return.load(std::memory_order_acquire);
}

// Fourth SysV integer parameter lands in ECX so the register holds a known poison value
// if game_ui_map_sprite_lookup_from erroneously calls original() with SysV ABI instead of ms_abi.
__attribute__((noinline)) const void* call_lookup_from_with_poison_ecx(
    uint32_t key, uintptr_t caller_ret, uint32_t /*edx*/, uint32_t /*ecx_poison*/) noexcept {
    return vise::core::game_ui_map_sprite_lookup_from(key, caller_ret);
}

const char* fail(const std::string& msg) {
    g_failure = msg;
    return g_failure.c_str();
}

}  // namespace

// Stubs for pengvin_vise_* hooks referenced by other code paths in game_ui.cpp.
extern "C" {
__attribute__((weak)) bool pengvin_vise_decode_image(
    const char*, uint8_t**, uint32_t*, uint32_t*) noexcept {
    return false;
}
__attribute__((weak)) void pengvin_vise_free_image(uint8_t*) noexcept {}
__attribute__((weak)) uint64_t pengvin_vise_title_tls_block() noexcept { return 0u; }
__attribute__((weak)) const void* pengvin_vise_trampoline_for(const void*) noexcept { return nullptr; }
__attribute__((weak)) size_t pengvin_vise_readable_span(uint64_t, size_t) noexcept { return 0u; }
__attribute__((weak)) int pengvin_vise_pause_row_take(void*) noexcept { return 0; }
__attribute__((weak)) bool pengvin_vise_phone_window_in_front() noexcept { return false; }
__attribute__((weak)) bool pengvin_vise_phone_key_down(int) noexcept { return false; }
__attribute__((weak)) bool pengvin_vise_phone_pad(vise::core::GameUiPhonePad*) noexcept {
    return false;
}
__attribute__((weak)) const void* pengvin_vise_host() noexcept { return nullptr; }
}

extern "C" const char* vise_map_sprite_lookup_test(const char* name) {
    if (!name) return fail("null test name");

    vise::core::game_ui_map_sprites_stop();
    vise::core::game_ui_map_sprite_lookup_original().store(
        reinterpret_cast<void*>(&fake_title_sprite_lookup), std::memory_order_release);
    g_seen_key.store(0u, std::memory_order_release);
    g_call_count.store(0u, std::memory_order_release);

    if (std::strcmp(name, "forwards_stock_key_under_ms_abi_when_idle") == 0) {
        constexpr uint32_t kStockKey = 0xA1B2C3D4u;
        const void* got = call_lookup_from_with_poison_ecx(kStockKey, 0u, 0x11111111u, 0xDEADBEEFu);
        const uint32_t seen = g_seen_key.load(std::memory_order_acquire);
        const uint32_t calls = g_call_count.load(std::memory_order_acquire);
        vise::core::game_ui_map_sprite_lookup_original().store(nullptr, std::memory_order_release);
        if (calls != 1u) return fail("expected 1 original call, got " + std::to_string(calls));
        if (got != &g_fake_record) return fail("unexpected return pointer from original lookup");
        if (seen != kStockKey) {
            char buf[128];
            std::snprintf(buf, sizeof(buf),
                          "original lookup saw key 0x%08X instead of 0x%08X (wrong calling convention)",
                          seen, kStockKey);
            return fail(buf);
        }
        return nullptr;
    }

    if (std::strcmp(name, "forwards_unswapped_stock_key_when_swaps_are_live") == 0) {
        auto rt = std::make_unique<vise::core::GameUiRuntime>();
        rt->map_sprites_symbols_ok = true;
        rt->thread_ready = []() noexcept { return true; };
        vise::core::game_ui_set_map_sprites_ready(*rt, true, false, false);
        // Simulate an active swap on one stock blip (e.g. a nightclub blip) while looking up a
        // different stock blip through the ms_abi detour entry.
        const vise_gameui_api_v1* api = vise::core::make_game_ui_api(*rt);
        // Directly trigger the live swap check by swapping a different stock key onto a valid slot key.
        // Slot 0 key is 0x4D535052 ("MSPR"); map_sprite_swap checks entry.holds > 0, so populate
        // a dummy hold and publish map_sprites_made so g_map_sprite_records_live becomes true.
        constexpr uint32_t kSwappedStock = 0x11223344u;
        constexpr uint32_t kOtherStock = 0x55667788u;
        constexpr uint32_t kSlot0Key = 0x4D535052u;
        rt->map_sprites[0].holds = 1u;
        rt->map_sprites_made_published.store(1u, std::memory_order_release);
        vise::core::game_ui_set_map_sprites_ready(*rt, true, false, false);
        rt->map_sprites[0].holds = 1u;
        const vise_status_t st = api->map_sprite_swap(api->ctx, kSwappedStock, kSlot0Key);
        if (st != VISE_OK) {
            vise::core::game_ui_map_sprites_stop();
            vise::core::game_ui_map_sprite_lookup_original().store(nullptr, std::memory_order_release);
            return fail("map_sprite_swap failed with status " + std::to_string(st));
        }

        const auto entry = &vise::core::game_ui_map_sprite_lookup;
        const void* got = entry(kOtherStock);
        const uint32_t seen = g_seen_key.load(std::memory_order_acquire);
        const uint32_t calls = g_call_count.load(std::memory_order_acquire);
        vise::core::game_ui_map_sprites_stop();
        vise::core::game_ui_map_sprite_lookup_original().store(nullptr, std::memory_order_release);
        if (calls != 1u) return fail("expected 1 original call, got " + std::to_string(calls));
        if (got != &g_fake_record) return fail("unexpected return pointer from original lookup");
        if (seen != kOtherStock) {
            char buf[128];
            std::snprintf(buf, sizeof(buf),
                          "original lookup saw key 0x%08X instead of 0x%08X while swaps were live",
                          seen, kOtherStock);
            return fail(buf);
        }
        return nullptr;
    }

    if (std::strcmp(name, "settings_to_text_preserves_original_return_value") == 0) {
        auto& tr = vise::core::game_ui_settings_pages_trampolines();
        tr.to_text.store(nullptr, std::memory_order_release);
        g_to_text_calls.store(0u, std::memory_order_release);
        g_to_text_seen_list.store(nullptr, std::memory_order_release);
        g_to_text_seen_has_other.store(0u, std::memory_order_release);
        g_to_text_seen_other.store(0u, std::memory_order_release);

        int32_t value = 42;
        uint8_t fake_list[32]{};
        // 1. Null trampoline must return 0 cleanly.
        const uint32_t null_rc = vise::core::game_ui_settings_to_text(
            fake_list, nullptr, 0u, 0u, nullptr, &value, sizeof(value), 0u, nullptr);
        if (null_rc != 0u) return fail("expected 0 when to_text trampoline is null");

        tr.to_text.store(reinterpret_cast<void*>(&fake_title_settings_to_text),
                         std::memory_order_release);

        // 2. Normal pass-through path must preserve original()'s non-zero uint32_t return value.
        g_to_text_return.store(1u, std::memory_order_release);
        const uint32_t pass_rc = vise::core::game_ui_settings_to_text(
            fake_list, nullptr, 0u, 0u, nullptr, &value, sizeof(value), 0u, nullptr);
        if (pass_rc != 1u || g_to_text_calls.load(std::memory_order_acquire) != 1u ||
            g_to_text_seen_list.load(std::memory_order_acquire) != fake_list) {
            tr.to_text.store(nullptr, std::memory_order_release);
            return fail("pass-through path did not preserve original return value or list pointer");
        }

        // 3. SyntheticWords path must also preserve original()'s return value and pass the text hash.
        auto rt = std::make_unique<vise::core::GameUiRuntime>();
        (void)vise::core::make_game_ui_api(*rt);
        constexpr int32_t kTokenBase = 6200000;
        constexpr uint32_t kTextHash = 0xCAFEBABEu;
        rt->settings_page_rows[0].active = true;
        rt->settings_page_rows[0].kind = VISE_SETTINGS_ROW_LIST;
        rt->settings_page_rows[0].list_base = kTokenBase;
        rt->settings_page_rows[0].option_hashes.push_back(kTextHash);
        int32_t synthetic_val = kTokenBase;
        g_to_text_return.store(0x13572468u, std::memory_order_release);
        const uint32_t synth_rc = vise::core::game_ui_settings_to_text(
            fake_list, nullptr, 0u, 0u, nullptr, &synthetic_val, sizeof(synthetic_val), 0u, nullptr);
        tr.to_text.store(nullptr, std::memory_order_release);
        if (synth_rc != 0x13572468u || g_to_text_calls.load(std::memory_order_acquire) != 2u ||
            g_to_text_seen_list.load(std::memory_order_acquire) == fake_list ||
            g_to_text_seen_has_other.load(std::memory_order_acquire) != 1u ||
            g_to_text_seen_other.load(std::memory_order_acquire) != kTextHash) {
            return fail("SyntheticWords path did not preserve return value or synthesized hash");
        }
        return nullptr;
    }

    return fail(std::string("unknown test: ") + name);
}

extern "C" bool vise_host_sprite_budget_test() {
    using namespace vise::core;
    sprite_budget_reset_for_tests();
    NativeRegistry registry;
    NativeRegistry::HostFallback fallback{};
    fallback.invoke = [](void*, uint64_t hash, NativeCallContext&) noexcept -> vise_status_t {
        return hash == kDrawSpriteArxUvHash ? VISE_ERR_NOT_FOUND : VISE_OK;
    };
    registry.set_host_fallback(fallback);
    NativeCallContext ctx{};
    if (registry.invoke(kScriptSpriteUvHash, ctx) != VISE_OK ||
        registry.invoke(kDrawSpriteUvHash, ctx) != VISE_OK ||
        registry.invoke(kDrawSpriteArxUvHash, ctx) != VISE_ERR_NOT_FOUND)
        return false;
    const auto view = sprite_budget_view();
    sprite_budget_roll(1u);
    return view.current == 1u && view.other == 1u && sprite_budget_view().peak == 1u;
}
