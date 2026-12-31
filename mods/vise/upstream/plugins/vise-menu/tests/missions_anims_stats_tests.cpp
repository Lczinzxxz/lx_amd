#include "anim_player.hpp"
#include "custom_anim_catalog.hpp"
#include "../../../core/src/story_flow_layout.hpp"
#include "mission_replay.hpp"
#include "protagonist_stats.hpp"
#include "scenario_catalog.hpp"

#include <vise_story.hpp>

#if defined(VISE_TEST_STORY_CORE)
#include <vise/story_flow.hpp>
#include <windows.h>
#include <intrin.h>
#include <cstring>
#include <span>
#include <vector>
#endif

#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <limits>
#include <string>
#include <unordered_set>

namespace {

int g_failures = 0;

void check(bool cond, const char* expr, int line) {
    if (!cond) {
        std::fprintf(stderr, "[FAIL] missions_anims_stats_tests.cpp:%d: %s\n", line, expr);
        ++g_failures;
    }
}

#define CHECK(expr) check(static_cast<bool>(expr), #expr, __LINE__)

void test_story_flow_layout() {
    using namespace vise::core::story_flow_layout;
    static_assert(flag_setter_rva == 0x03E95DE0u && script_call_rva == 0x03DE1F10u);
    static_assert(new_object_rva == 0x007CD470u && tls_index_rva == 0x06E08B2Cu);
    const uint8_t setter[]{0x38,0x0D,0x52,0xB0,0xFA,0x05,0x74,0x06,0x88,0x0D,0x4A,0xB0,0xFA,0x05,0xC3};
    CHECK(mission_setter_matches(setter));
    CHECK(flag_setter_rva + 6u + 0x05FAB052u == 0x09E40E38u);
    std::array<uint8_t, 46> vm{
        0x41,0x57,0x41,0x56,0x41,0x54,0x56,0x57,0x55,0x53,0x48,0x83,0xEC,0x30,
        0x48,0x8B,0x41,0x08,0x48,0x89,0xCE,0x65,0x48,0x8B,0x0C,0x25,0x58,0x00,0x00,0x00,
        0x4C,0x89,0xCB,0x44,0x89,0xC5,0x49,0x89,0xD6,0x44,0x8B,0xB8,0x48,0x03,0x00,0x00};
    CHECK(vm_call_matches(vm.data()));
    const uint8_t loader_thunk[]{0xE8,0x11,0x22,0x33,0x44,0x0F,0x1F,0x40,0x00};
    std::copy(std::begin(loader_thunk), std::end(loader_thunk), vm.begin() + 21);
    CHECK(vm_call_matches(vm.data()));
    vm[30] = 0x90;
    CHECK(!vm_call_matches(vm.data()));

    const uint8_t allocator[]{0x56,0x57,0x53,0x48,0x83,0xEC,0x30,0x48,0x8D,0x5C,0x24,0x28,
        0x48,0x89,0xCE,0x48,0x89,0xD7,0x48,0x89,0xD1,0x4C,0x8D,0x44,0x24,0x20};
    const uint8_t gc[]{0x48,0x8B,0x05,0xC1,0x0C,0x40,0x0A,0x48,0x89,0x1E,0x48,0x8D,0x88,
        0xFF,0xFF,0x1F,0x00,0x48,0x39,0xD8,0x0F,0x96,0xC0,0x48,0x39,0xD9,0x0F,0x93,0xC1,
        0x20,0xC1,0x80,0xF9,0x01,0x75,0x27,0x48,0x2B,0x35,0x0D,0x0D,0x40,0x0A};
    CHECK(allocator_matches(allocator) && gc_check_matches(gc));
    CHECK(new_object_rva + gc_check_offset + 7u + 0x0A400CC1u == young_heap_rva);
    CHECK(new_object_rva + gc_check_offset + 43u + 0x0A400D0Du == old_heap_rva);

    // SDL and the runner can occupy earlier TLS slots. Only a block whose
    // current interpreter matches the detour argument may dispatch the jump.
    constexpr uintptr_t story_thread = 0x1234u;
    std::array<uintptr_t, 128> current{};
    current[0] = 0x5678u;
    current[31] = story_thread;
    const auto match = [&](uint32_t slot) { return current[slot] == story_thread ? slot + 1u : 0u; };
    CHECK(find_story_tls(31, match) == 32u);
    CHECK(find_story_tls(4, match) == 32u);
    CHECK(find_story_tls(128, match) == 32u);
    current[31] = 0;
    CHECK(find_story_tls(4, match) == 0u);

    using Decision = JumpCompletionDecision;
    const auto decide = [](bool busy, bool saw_busy, bool running, bool arrived, bool grace) {
        return evaluate_jump_completion(
            {busy, saw_busy, running, arrived, grace});
    };
    CHECK(decide(true, false, false, false, false) == Decision::wait);
    CHECK(decide(true, true, true, true, true) == Decision::wait);
    CHECK(decide(false, false, false, false, false) == Decision::wait);
    CHECK(decide(false, false, false, false, true) == Decision::restart_and_block);
    CHECK(decide(false, true, false, false, false) == Decision::restart_and_block);
    CHECK(decide(false, false, true, true, false) == Decision::completed);
    CHECK(decide(false, true, true, true, true) == Decision::completed);
    CHECK(decide(false, false, true, false, true) == Decision::not_arrived_block);
    CHECK(decide(false, true, true, false, false) == Decision::not_arrived_block);

#if defined(VISE_TEST_STORY_CORE)
    // An image with the verified bytes can queue, but only when the script
    // hook exists. An unrelated interpreter visit must leave the request queued.
    auto* image = static_cast<uint8_t*>(VirtualAlloc(nullptr, 0x0B06D000u, MEM_RESERVE, PAGE_NOACCESS));
    CHECK(image != nullptr);
    if (!image) return;
    const auto seed = [&](uintptr_t offset, std::span<const uint8_t> bytes) {
        if (!VirtualAlloc(image + offset, bytes.size(), MEM_COMMIT, PAGE_READWRITE)) return false;
        std::memcpy(image + offset, bytes.data(), bytes.size());
        return true;
    };
    vm[30] = 0x4C;
    constexpr uint8_t zeroes[8]{};
    constexpr auto flag_rva = 0x09E40E38u;
    const bool ready = seed(flag_setter_rva, setter) && seed(script_call_rva, vm) &&
        seed(new_object_rva, allocator) && seed(new_object_rva + gc_check_offset, gc) &&
        seed(young_heap_rva, zeroes) && seed(old_heap_rva, zeroes) && seed(flag_rva, zeroes);
    CHECK(ready);
    if (ready) {
        vise::core::NativeRegistry worker;
        vise::core::StoryFlow worker_flow;
        worker_flow.install(reinterpret_cast<uintptr_t>(image), worker, false, nullptr);
        vise::core::NativeCallContext run{};
        run.push_i32(0x10BB0C98);
        CHECK(worker.invoke(vise::story::flow_run_hash, run) == VISE_ERR_UNAVAILABLE);
        CHECK(worker.contains(vise::story::save_write_count_hash));
        CHECK(worker.contains(vise::story::flow_is_running_hash));
        CHECK(worker.contains(vise::story::flow_active_count_hash));
        CHECK(worker.contains(vise::story::flow_active_node_hash));
        CHECK(worker.contains(vise::story::flow_refresh_hash));
        CHECK(worker.contains(vise::story::flow_pass_node_hash));
        {
            vise::core::NativeCallContext empty_ctx{};
            CHECK(worker.invoke(vise::story::flow_is_running_hash, empty_ctx) == VISE_ERR_UNAVAILABLE);
            CHECK(worker.invoke(vise::story::flow_active_count_hash, empty_ctx) == VISE_ERR_UNAVAILABLE);
            CHECK(worker.invoke(vise::story::flow_refresh_hash, empty_ctx) == VISE_ERR_UNAVAILABLE);
            vise::core::NativeCallContext idx_ctx{};
            idx_ctx.push_u64(0u);
            CHECK(worker.invoke(vise::story::flow_active_node_hash, idx_ctx) == VISE_ERR_UNAVAILABLE);
            vise::core::NativeCallContext pass_ctx{};
            pass_ctx.push_u64(0x8584206Eu);
            pass_ctx.push_i32(0);
            CHECK(worker.invoke(vise::story::flow_pass_node_hash, pass_ctx) == VISE_ERR_UNAVAILABLE);
        }

        vise::core::NativeRegistry registry;
        vise::core::StoryFlow flow;
        flow.install(reinterpret_cast<uintptr_t>(image), registry, true, nullptr);
        vise::core::NativeCallContext active{};
        CHECK(registry.invoke(vise::story::mission_active_hash, active) == VISE_OK && active.returns[0] == 0u);
        image[flag_rva] = 1u;
        CHECK(registry.invoke(vise::story::mission_active_hash, active) == VISE_OK && active.returns[0] == 1u);
        // Start a new service to test a clean free-roam session.
        image[flag_rva] = 0u;
        vise::core::StoryFlow queued_flow;
        vise::core::NativeRegistry queued_registry;
        queued_flow.install(reinterpret_cast<uintptr_t>(image), queued_registry, true, nullptr);
        CHECK(queued_registry.invoke(vise::story::flow_run_hash, run) == VISE_OK && run.returns[0] == 1u);
        alignas(uintptr_t) uint8_t unrelated_vm[0x98]{};
        unrelated_vm[0x10] = 1u;
        queued_flow.tick(reinterpret_cast<uintptr_t>(unrelated_vm));
        vise::core::NativeCallContext status{};
        CHECK(queued_registry.invoke(vise::story::flow_status_hash, status) == VISE_OK);
        CHECK(status.returns[0] == 0x10BB0C98u && status.returns[1] ==
              static_cast<uint64_t>(vise::story::FlowStatus::queued));

        // Verify Story Flow preflight passes player index 0 (not PLAYER::PLAYER_ID's
        // 64-bit pointer) to PLAYER::_GET_PLAYER_CHARACTER_HASH, and logs clear reasons
        // whenever preflight blocks.
        struct FakeProg {
            alignas(16) uint8_t bytes[0x160]{};
        };
        struct ImportEntry {
            uintptr_t program;
            uint32_t hash;
            uint32_t pad;
            uint64_t extra;
        };
        FakeProg root_prog{}, story_prog{}, shared_prog{}, modes_prog{};
        auto write_u32 = [](uint8_t* p, std::size_t off, uint32_t v) { std::memcpy(p + off, &v, sizeof(v)); };
        auto write_ptr = [](uint8_t* p, std::size_t off, uintptr_t v) { std::memcpy(p + off, &v, sizeof(v)); };
        write_u32(story_prog.bytes, 0x10u, 0x17CA1D94u);
        write_u32(shared_prog.bytes, 0x10u, 0x08D17348u);
        write_u32(modes_prog.bytes, 0x10u, 0x0E8E47D1u);
        ImportEntry imports[3]{
            {reinterpret_cast<uintptr_t>(story_prog.bytes), 0x17CA1D94u, 0u, 0u},
            {reinterpret_cast<uintptr_t>(shared_prog.bytes), 0x08D17348u, 0u, 0u},
            {reinterpret_cast<uintptr_t>(modes_prog.bytes), 0x0E8E47D1u, 0u, 0u},
        };
        write_u32(root_prog.bytes, 0x144u, 3u);
        write_ptr(root_prog.bytes, 0x148u, reinterpret_cast<uintptr_t>(imports));

        alignas(16) uint8_t story_vm[0x98]{};
        story_vm[0x10] = 1u;
        write_ptr(story_vm, 0x20u, reinterpret_cast<uintptr_t>(root_prog.bytes));

        // Place a large unused thread_local buffer so the test binary's static PE TLS
        // block (gs:[0x58][0]) safely covers offset +0x1478 without touching CRT TLS.
        alignas(16) static thread_local uint8_t g_story_tls_pad[0x4000]{};
        volatile uint8_t touch_tls = g_story_tls_pad[0];
        (void)touch_tls;
        const auto tls_slots = reinterpret_cast<const uintptr_t*>(__readgsqword(0x58));
        const uintptr_t slot0 = tls_slots ? tls_slots[0] : 0u;
        const uintptr_t pad_lo = reinterpret_cast<uintptr_t>(g_story_tls_pad);
        const uintptr_t pad_hi = pad_lo + sizeof(g_story_tls_pad);
        const bool tls_slot_safe = slot0 != 0u && (slot0 + 0x1470u >= pad_lo) && (slot0 + 0x1480u <= pad_hi);
        CHECK(tls_slot_safe);
        if (tls_slot_safe) {
            uint8_t saved_tls_bytes[16]{};
            std::memcpy(saved_tls_bytes, reinterpret_cast<const void*>(slot0 + 0x1470u), sizeof(saved_tls_bytes));
            write_ptr(reinterpret_cast<uint8_t*>(slot0), 0x1478u, reinterpret_cast<uintptr_t>(story_vm));
            const uint8_t tls_idx_bytes[4]{0u, 0u, 0u, 0u};
            CHECK(seed(tls_index_rva, tls_idx_bytes));

            static std::vector<std::string> flow_logs;
            auto capture_log = [](bool warn, const char* msg) {
                flow_logs.push_back(std::string(warn ? "W:" : "I:") + (msg ? msg : ""));
            };

            struct PreflightMock {
                uint32_t char_hash = 0x072B3FF4u;
                uint64_t saving = 0u;
                int32_t seen_player_idx = -1;
                int char_calls = 0;
                int player_id_calls = 0;
            } mock{};

            auto register_mocks = [&](vise::core::NativeRegistry& reg) {
                // Register a bogus pointer-like PLAYER::PLAYER_ID to prove StoryFlow does NOT use it.
                CHECK(reg.register_native(
                    0xBE0F39BFDF49C015ULL,
                    [](void* u, vise::core::NativeCallContext& ctx) noexcept -> vise_status_t {
                        auto& m = *static_cast<PreflightMock*>(u);
                        ++m.player_id_calls;
                        ctx.set_return_u64(0x00007FF812345678ULL);
                        return VISE_OK;
                    },
                    &mock, "PLAYER::PLAYER_ID") == VISE_OK);
                CHECK(reg.register_native(
                    0x6BB683FC651CCE47ULL,
                    [](void* u, vise::core::NativeCallContext& ctx) noexcept -> vise_status_t {
                        auto& m = *static_cast<PreflightMock*>(u);
                        ++m.char_calls;
                        m.seen_player_idx = ctx.arg_count > 0 ? static_cast<int32_t>(ctx.args[0]) : -99;
                        ctx.set_return_u64(m.seen_player_idx == 0 ? m.char_hash : 0u);
                        return VISE_OK;
                    },
                    &mock, "PLAYER::_GET_PLAYER_CHARACTER_HASH") == VISE_OK);
                CHECK(reg.register_native(
                    0xF5B05E48C919637EULL,
                    [](void* u, vise::core::NativeCallContext& ctx) noexcept -> vise_status_t {
                        auto& m = *static_cast<PreflightMock*>(u);
                        ctx.set_return_u64(m.saving);
                        return VISE_OK;
                    },
                    &mock, "MISC::_IS_SAVE_IN_PROGRESS") == VISE_OK);
            };

            // Case 1: Jason (slot 0) passes preflight and moves on to the collections check (stays queued).
            flow_logs.clear();
            mock = PreflightMock{0x072B3FF4u, 0u, -1, 0, 0};
            {
                vise::core::NativeRegistry reg;
                register_mocks(reg);
                vise::core::StoryFlow sf;
                sf.install(reinterpret_cast<uintptr_t>(image), reg, true, capture_log);
                vise::core::NativeCallContext r{};
                r.push_i32(0x10BB0C98);
                CHECK(reg.invoke(vise::story::flow_run_hash, r) == VISE_OK && r.returns[0] == 1u);
                sf.tick(reinterpret_cast<uintptr_t>(story_vm));
                CHECK(mock.player_id_calls == 0);
                CHECK(mock.char_calls == 1 && mock.seen_player_idx == 0);
                vise::core::NativeCallContext st{};
                CHECK(reg.invoke(vise::story::flow_status_hash, st) == VISE_OK);
                CHECK(st.returns[1] == static_cast<uint64_t>(vise::story::FlowStatus::queued));
            }

            // Case 2: Non-protagonist hash blocks and logs the exact character hash reason.
            flow_logs.clear();
            mock = PreflightMock{0x12345678u, 0u, -1, 0, 0};
            {
                vise::core::NativeRegistry reg;
                register_mocks(reg);
                vise::core::StoryFlow sf;
                sf.install(reinterpret_cast<uintptr_t>(image), reg, true, capture_log);
                vise::core::NativeCallContext r{};
                r.push_i32(0x10BB0C98);
                CHECK(reg.invoke(vise::story::flow_run_hash, r) == VISE_OK && r.returns[0] == 1u);
                sf.tick(reinterpret_cast<uintptr_t>(story_vm));
                vise::core::NativeCallContext st{};
                CHECK(reg.invoke(vise::story::flow_status_hash, st) == VISE_OK);
                CHECK(st.returns[1] == static_cast<uint64_t>(vise::story::FlowStatus::blocked));
                bool saw_hash_log = false;
                for (const auto& l : flow_logs) {
                    if (l.find("Story Flow blocked (preflight):") != std::string::npos &&
                        l.find("0x12345678") != std::string::npos)
                        saw_hash_log = true;
                }
                CHECK(saw_hash_log);
            }

            // Case 3: Save in progress blocks and logs the save reason.
            flow_logs.clear();
            mock = PreflightMock{0xD058819Fu, 1u, -1, 0, 0};
            {
                vise::core::NativeRegistry reg;
                register_mocks(reg);
                vise::core::StoryFlow sf;
                sf.install(reinterpret_cast<uintptr_t>(image), reg, true, capture_log);
                vise::core::NativeCallContext r{};
                r.push_i32(0x10BB0C98);
                CHECK(reg.invoke(vise::story::flow_run_hash, r) == VISE_OK && r.returns[0] == 1u);
                sf.tick(reinterpret_cast<uintptr_t>(story_vm));
                vise::core::NativeCallContext st{};
                CHECK(reg.invoke(vise::story::flow_status_hash, st) == VISE_OK);
                CHECK(st.returns[1] == static_cast<uint64_t>(vise::story::FlowStatus::blocked));
                bool saw_save_log = false;
                for (const auto& l : flow_logs) {
                    if (l.find("Story Flow blocked (preflight): save is in progress") != std::string::npos)
                        saw_save_log = true;
                }
                CHECK(saw_save_log);
            }

            // Case 4: Verify new inspection & pass-node natives, C++ SDK wrappers, active-node
            // snapshot reading, and full 1.0.2.1 binder/executor/behaviour validation transitions.
            {
                static_assert(vise::story::flow_run_hash == 0x5649534553544F01ull);
                static_assert(vise::story::mission_active_hash == 0x5649534553544F02ull);
                static_assert(vise::story::flow_status_hash == 0x5649534553544F03ull);
                static_assert(vise::story::save_write_count_hash == 0x5649534553544F04ull);
                static_assert(vise::story::flow_is_running_hash == 0x5649534553544F05ull);
                static_assert(vise::story::flow_active_count_hash == 0x5649534553544F06ull);
                static_assert(vise::story::flow_active_node_hash == 0x5649534553544F07ull);
                static_assert(vise::story::flow_refresh_hash == 0x5649534553544F08ull);
                static_assert(vise::story::flow_pass_node_hash == 0x5649534553544F09ull);
                static_assert(vise::story::kDefaultPassCode == 0 && vise::story::kMaxPassCode == 4);

                auto* shared_types = static_cast<uint8_t*>(
                    VirtualAlloc(nullptr, 23000u * 0x88u, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE));
                auto* story_types = static_cast<uint8_t*>(
                    VirtualAlloc(nullptr, 5200u * 0x88u, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE));
                auto* fake_heap = static_cast<uint8_t*>(
                    VirtualAlloc(nullptr, 0x10000u, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE));
                CHECK(shared_types != nullptr && story_types != nullptr && fake_heap != nullptr);
                if (shared_types && story_types && fake_heap) {
                    auto init_rec = [&](uint8_t* table, uintptr_t prog_addr, uint32_t idx,
                                        uint32_t generic_tok = 0u, uint64_t identity_hash = 0ull) -> uintptr_t {
                        uint8_t* rec = table + static_cast<std::size_t>(idx) * 0x88u;
                        if (identity_hash)
                            std::memcpy(rec + 0x10u, &identity_hash, sizeof(identity_hash));
                        write_u32(rec, 0x1Cu, idx);
                        if (generic_tok)
                            write_u32(rec, 0x34u, generic_tok);
                        write_ptr(rec, 0x50u, prog_addr);
                        return reinterpret_cast<uintptr_t>(rec);
                    };

                    const auto shared_addr = reinterpret_cast<uintptr_t>(shared_prog.bytes);
                    const auto story_addr = reinterpret_cast<uintptr_t>(story_prog.bytes);
                    write_ptr(shared_prog.bytes, 0x30u, reinterpret_cast<uintptr_t>(shared_types));
                    write_ptr(story_prog.bytes, 0x30u, reinterpret_cast<uintptr_t>(story_types));
                    write_u32(shared_prog.bytes, 0xF8u, 0u);
                    write_u32(story_prog.bytes, 0xF8u, 0u);

                    const auto rec_ctl = init_rec(shared_types, shared_addr, 17881u);
                    const auto rec_runner = init_rec(shared_types, shared_addr, 15749u);
                    const auto rec_api = init_rec(shared_types, shared_addr, 3830u);
                    const auto rec_ctx = init_rec(shared_types, shared_addr, 19552u);
                    const auto rec_prov = init_rec(shared_types, shared_addr, 14843u);
                    const auto rec_dict = init_rec(shared_types, shared_addr, 100u, 0x8000004Au);
                    const auto rec_binder = init_rec(shared_types, shared_addr, 20563u);
                    const auto rec_exec = init_rec(shared_types, shared_addr, 12027u);
                    const auto rec_desc = init_rec(shared_types, shared_addr, 15850u);
                    const auto rec_def = init_rec(shared_types, shared_addr, 22700u);

                    const auto rec_store = init_rec(story_types, story_addr, 3869u);
                    const auto rec_beh = init_rec(story_types, story_addr, 4883u, 0u, 0xC9B96DA99E566EC4ull);
                    const auto rec_data_completed = init_rec(story_types, story_addr, 1316u);

                    // Layout objects inside fake_heap (8-byte aligned).
                    auto* obj_ctl = fake_heap + 0x0100u;
                    auto* obj_api = fake_heap + 0x0200u;
                    auto* obj_runner = fake_heap + 0x0300u;
                    auto* obj_store = fake_heap + 0x0400u;
                    auto* obj_ctx = fake_heap + 0x0500u;
                    auto* obj_prov = fake_heap + 0x0600u;
                    auto* obj_active_dict = fake_heap + 0x0700u;
                    auto* obj_active_arr = fake_heap + 0x0800u;
                    auto* obj_binder = fake_heap + 0x0900u;
                    auto* obj_exec = fake_heap + 0x0A00u;
                    auto* obj_beh_dict = fake_heap + 0x0B00u;
                    auto* obj_beh_arr = fake_heap + 0x0C00u;
                    auto* obj_desc = fake_heap + 0x0D00u;
                    auto* obj_beh = fake_heap + 0x0E00u;
                    auto* obj_data = fake_heap + 0x0F00u;
                    auto* obj_def = fake_heap + 0x1000u;

                    write_ptr(obj_ctl, 0x00u, rec_ctl);
                    write_ptr(obj_ctl, 0x08u, reinterpret_cast<uintptr_t>(obj_api));
                    write_ptr(obj_ctl, 0x10u, reinterpret_cast<uintptr_t>(obj_runner));
                    write_ptr(obj_ctl, 0x20u, reinterpret_cast<uintptr_t>(obj_store));
                    obj_ctl[56u] = 0u;

                    write_ptr(obj_api, 0x00u, rec_api);
                    write_ptr(obj_store, 0x00u, rec_store);
                    write_ptr(obj_prov, 0x00u, rec_prov);

                    write_ptr(obj_runner, 0x00u, rec_runner);
                    write_ptr(obj_runner, 0x08u, reinterpret_cast<uintptr_t>(obj_ctx));
                    obj_runner[0x20u] = 1u;

                    write_ptr(obj_ctx, 0x00u, rec_ctx);
                    write_ptr(obj_ctx, 0x10u, reinterpret_cast<uintptr_t>(obj_prov));
                    write_ptr(obj_ctx, 0x18u, reinterpret_cast<uintptr_t>(obj_active_dict));

                    // Active dictionary: 3 slots (2 live: 0x8584206E, 0xBE16EF50; 1 free slot hash=-1).
                    write_ptr(obj_active_dict, 0x00u, rec_dict);
                    write_ptr(obj_active_dict, 0x10u, reinterpret_cast<uintptr_t>(obj_active_arr));
                    write_u32(obj_active_dict, 0x18u, 3u);
                    write_u32(obj_active_dict, 0x24u, 1u);
                    obj_active_dict[0x29u] = 8u;
                    write_u32(obj_active_arr, 0x10u, 24u);
                    auto set_active_slot = [&](uint32_t slot, int32_t hash_code, uint32_t node_id) {
                        auto* e = obj_active_arr + 0x28u + static_cast<std::size_t>(slot) * 24u;
                        std::memcpy(e, &hash_code, sizeof(hash_code));
                        write_u32(e, 8u, node_id);
                    };
                    set_active_slot(0u, 1, 0x8584206Eu);
                    set_active_slot(1u, -1, 0xDEADBEEFu);
                    set_active_slot(2u, 2, 0xBE16EF50u);

                    // Point old_heap_rva and young_heap_rva to fake_heap.
                    const uintptr_t heap_addr = reinterpret_cast<uintptr_t>(fake_heap);
                    std::memcpy(image + old_heap_rva, &heap_addr, sizeof(heap_addr));
                    std::memcpy(image + young_heap_rva, &heap_addr, sizeof(heap_addr));
                    image[flag_rva] = 0u;

                    flow_logs.clear();
                    mock = PreflightMock{0x072B3FF4u, 0u, -1, 0, 0};
                    vise::core::NativeRegistry reg;
                    register_mocks(reg);
                    vise::core::StoryFlow sf;
                    sf.install(reinterpret_cast<uintptr_t>(image), reg, true, capture_log);

                    // Build a thin vise_host_api_v1 wrapper around NativeRegistry to test vise::story C++ SDK helpers.
                    vise_host_api_v1 host_api{};
                    host_api.size = sizeof(host_api);
                    host_api.abi_major = VISE_ABI_MAJOR;
                    host_api.abi_minor = VISE_ABI_MINOR;
                    host_api.ctx = &reg;
                    host_api.invoke_native = [](void* ctx_ptr, uint64_t hash, vise_native_ctx_v1* raw) noexcept -> vise_status_t {
                        auto& r = *static_cast<vise::core::NativeRegistry*>(ctx_ptr);
                        vise::core::NativeCallContext call{};
                        call.arg_count = raw->arg_count;
                        std::memcpy(call.args.data(), raw->args, sizeof(raw->args));
                        const auto st = r.invoke(hash, call);
                        raw->return_count = call.return_count;
                        std::memcpy(raw->returns, call.returns.data(), sizeof(raw->returns));
                        return st;
                    };
                    const vise::Host host(&host_api);

                    // Argument validation checks.
                    {
                        vise::core::NativeCallContext bad{};
                        bad.push_u64(1u);
                        CHECK(reg.invoke(vise::story::flow_is_running_hash, bad) == VISE_ERR_INVALID_ARG);
                        CHECK(reg.invoke(vise::story::flow_active_count_hash, bad) == VISE_ERR_INVALID_ARG);
                        CHECK(reg.invoke(vise::story::flow_refresh_hash, bad) == VISE_ERR_INVALID_ARG);

                        vise::core::NativeCallContext bad_node{};
                        CHECK(reg.invoke(vise::story::flow_active_node_hash, bad_node) == VISE_ERR_INVALID_ARG);
                        bad_node.push_u64(0x100000000ull);
                        CHECK(reg.invoke(vise::story::flow_active_node_hash, bad_node) == VISE_ERR_INVALID_ARG);

                        vise::core::NativeCallContext bad_pass{};
                        bad_pass.push_u64(0u);
                        bad_pass.push_i32(0);
                        CHECK(reg.invoke(vise::story::flow_pass_node_hash, bad_pass) == VISE_ERR_INVALID_ARG);

                        vise::core::NativeCallContext bad_code_neg{};
                        bad_code_neg.push_u64(0x8584206Eu);
                        bad_code_neg.push_i32(-1);
                        CHECK(reg.invoke(vise::story::flow_pass_node_hash, bad_code_neg) == VISE_ERR_INVALID_ARG);

                        vise::core::NativeCallContext bad_code_hi{};
                        bad_code_hi.push_u64(0x8584206Eu);
                        bad_code_hi.push_i32(5);
                        CHECK(reg.invoke(vise::story::flow_pass_node_hash, bad_code_hi) == VISE_ERR_INVALID_ARG);
                    }

                    // Active-node snapshot refresh + C++ SDK helpers.
                    const auto refreshed = vise::story::refresh_flow(host);
                    CHECK(refreshed.has_value() && *refreshed);
                    CHECK(sf.pending());
                    sf.tick(reinterpret_cast<uintptr_t>(story_vm));
                    CHECK(!sf.pending());

                    const auto is_run = vise::story::is_flow_running(host);
                    CHECK(is_run.has_value() && *is_run);
                    const auto cnt = vise::story::active_node_count(host);
                    CHECK(cnt.has_value() && *cnt == 2u);
                    const auto n0 = vise::story::active_node_at(host, 0u);
                    const auto n1 = vise::story::active_node_at(host, 1u);
                    const auto n2 = vise::story::active_node_at(host, 2u);
                    CHECK(n0.has_value() && *n0 == 0x8584206Eu);
                    CHECK(n1.has_value() && *n1 == 0xBE16EF50u);
                    CHECK(n2.has_value() && *n2 == 0u);
                    const auto all_nodes = vise::story::active_nodes(host);
                    CHECK(all_nodes.has_value() && all_nodes->size() == 2u &&
                          (*all_nodes)[0] == 0x8584206Eu && (*all_nodes)[1] == 0xBE16EF50u);

                    // Pause runner and free one active slot; cached controller fast-path still refreshes cleanly.
                    obj_runner[0x20u] = 0u;
                    set_active_slot(2u, -1, 0xBE16EF50u);
                    write_u32(obj_active_dict, 0x24u, 2u);
                    CHECK(vise::story::refresh_flow(host).value_or(false));
                    sf.tick(reinterpret_cast<uintptr_t>(story_vm));
                    CHECK(!sf.pending());
                    CHECK(vise::story::is_flow_running(host) == std::optional<bool>{false});
                    CHECK(vise::story::active_node_count(host) == std::optional<uint32_t>{1u});

                    auto has_log = [&](const char* needle) {
                        for (const auto& l : flow_logs) {
                            if (l.find(needle) != std::string::npos)
                                return true;
                        }
                        return false;
                    };

                    // Pass-node check A: mission active refuses in preflight immediately.
                    flow_logs.clear();
                    image[flag_rva] = 1u;
                    const auto pass_active = vise::story::pass_node(host, 0x8584206Eu, 0);
                    CHECK(pass_active.has_value() && !*pass_active);
                    CHECK(has_log("Story Flow pass blocked (preflight): mission is active"));
                    image[flag_rva] = 0u;

                    // Pass-node check B: save in progress blocks on story thread.
                    flow_logs.clear();
                    mock.saving = 1u;
                    CHECK(vise::story::pass_node(host, 0x8584206Eu, 0) == std::optional<bool>{true});
                    CHECK(vise::story::flow_status(host)->status == vise::story::FlowStatus::queued);
                    sf.tick(reinterpret_cast<uintptr_t>(story_vm));
                    CHECK(vise::story::flow_status(host)->status == vise::story::FlowStatus::blocked);
                    CHECK(has_log("Story Flow pass blocked (preflight): save is in progress"));
                    mock.saving = 0u;

                    // Pass-node check C: paused runner blocks on story thread.
                    flow_logs.clear();
                    obj_runner[0x20u] = 0u;
                    CHECK(vise::story::pass_node(host, 0x8584206Eu, 0) == std::optional<bool>{true});
                    sf.tick(reinterpret_cast<uintptr_t>(story_vm));
                    CHECK(vise::story::flow_status(host)->status == vise::story::FlowStatus::blocked);
                    CHECK(has_log("story runner is paused"));
                    obj_runner[0x20u] = 1u;

                    // Pass-node check D: non-active node blocks cleanly.
                    flow_logs.clear();
                    CHECK(vise::story::pass_node(host, 0x11223344u, 0) == std::optional<bool>{true});
                    sf.tick(reinterpret_cast<uintptr_t>(story_vm));
                    CHECK(vise::story::flow_status(host)->status == vise::story::FlowStatus::blocked);
                    CHECK(has_log("node 0x11223344 is not active"));

                    // Pass-node check E: missing binder blocks cleanly.
                    flow_logs.clear();
                    CHECK(vise::story::pass_node(host, 0x8584206Eu, 0) == std::optional<bool>{true});
                    sf.tick(reinterpret_cast<uintptr_t>(story_vm));
                    CHECK(vise::story::flow_status(host)->status == vise::story::FlowStatus::blocked);
                    CHECK(has_log("expected 1 binder for story runner, found 0"));

                    // Populate valid binder -> executor -> behaviour dict -> T4883 behaviour -> T1316 data -> T22700 Deferred.
                    write_ptr(obj_binder, 0x00u, rec_binder);
                    write_ptr(obj_binder, 0x08u, reinterpret_cast<uintptr_t>(obj_runner));
                    write_ptr(obj_binder, 0x10u, reinterpret_cast<uintptr_t>(obj_exec));

                    write_ptr(obj_exec, 0x00u, rec_exec);
                    write_ptr(obj_exec, 0x28u, reinterpret_cast<uintptr_t>(obj_beh_dict));

                    write_ptr(obj_beh_dict, 0x00u, rec_dict);
                    write_ptr(obj_beh_dict, 0x10u, reinterpret_cast<uintptr_t>(obj_beh_arr));
                    write_u32(obj_beh_dict, 0x18u, 1u);
                    obj_beh_dict[0x29u] = 8u;
                    const uint16_t val_off = 16u;
                    std::memcpy(obj_beh_dict + 0x2Cu, &val_off, sizeof(val_off));

                    write_u32(obj_beh_arr, 0x10u, 32u);
                    {
                        auto* e = obj_beh_arr + 0x28u;
                        const int32_t hc = 7;
                        std::memcpy(e, &hc, sizeof(hc));
                        write_u32(e, 8u, 0x8584206Eu);
                        write_ptr(e, 16u, reinterpret_cast<uintptr_t>(obj_desc));
                        write_ptr(e, 24u, reinterpret_cast<uintptr_t>(obj_beh));
                    }

                    write_ptr(obj_desc, 0x00u, rec_desc);
                    write_u32(obj_desc, 0x08u, 0x8584206Eu);

                    write_ptr(obj_data, 0x00u, rec_data_completed);

                    write_ptr(obj_def, 0x00u, rec_def);
                    write_ptr(obj_def, 0x10u, 0x12345678u);

                    write_ptr(obj_beh, 0x00u, rec_beh);
                    write_u32(obj_beh, 0x08u, 0x8584206Eu);
                    write_ptr(obj_beh, 0x10u, reinterpret_cast<uintptr_t>(obj_def));
                    const uint64_t guid_lo = 0x1122334455667788ull;
                    std::memcpy(obj_beh + 0x58u, &guid_lo, sizeof(guid_lo));
                    write_ptr(obj_beh, 0x70u, reinterpret_cast<uintptr_t>(obj_data));
                    write_u32(obj_beh, 0x78u, 0u);
                    obj_beh[0x7Eu] = 1u;

                    // Pass-node check F: result code exceeding T1316 max (0) blocks cleanly.
                    flow_logs.clear();
                    CHECK(vise::story::pass_node(host, 0x8584206Eu, 2) == std::optional<bool>{true});
                    sf.tick(reinterpret_cast<uintptr_t>(story_vm));
                    CHECK(vise::story::flow_status(host)->status == vise::story::FlowStatus::blocked);
                    CHECK(has_log("result code 2 exceeds max 0"));

                    // Pass-node check G: behaviour not listening blocks cleanly.
                    flow_logs.clear();
                    obj_beh[0x7Eu] = 0u;
                    CHECK(vise::story::pass_node(host, 0x8584206Eu, 0) == std::optional<bool>{true});
                    sf.tick(reinterpret_cast<uintptr_t>(story_vm));
                    CHECK(vise::story::flow_status(host)->status == vise::story::FlowStatus::blocked);
                    CHECK(has_log("not waiting for a result"));
                    obj_beh[0x7Eu] = 1u;

                    // Pass-node check H: unsubscribed Deferred sink blocks cleanly.
                    flow_logs.clear();
                    write_ptr(obj_def, 0x10u, 0u);
                    CHECK(vise::story::pass_node(host, 0x8584206Eu, 0) == std::optional<bool>{true});
                    sf.tick(reinterpret_cast<uintptr_t>(story_vm));
                    CHECK(vise::story::flow_status(host)->status == vise::story::FlowStatus::blocked);
                    CHECK(has_log("no subscribed Deferred sink"));
                    write_ptr(obj_def, 0x10u, 0x12345678u);

                    // Pass-node check I: all structural validations pass; stops safely at result_handler
                    // bytecode bounds check (stays queued without invoking fake script_call), and rejects
                    // concurrent pass/jump requests while queued.
                    flow_logs.clear();
                    CHECK(vise::story::pass_node(host, 0x8584206Eu, 0) == std::optional<bool>{true});
                    sf.tick(reinterpret_cast<uintptr_t>(story_vm));
                    const auto final_st = vise::story::flow_status(host);
                    CHECK(final_st.has_value() && final_st->node == 0x8584206Eu &&
                          final_st->status == vise::story::FlowStatus::queued);
                    CHECK(vise::story::pass_node(host, 0x8584206Eu, 0) == std::optional<bool>{false});
                    CHECK(vise::story::run_flow(host, 0x8584206Eu) == std::optional<bool>{false});

                    // Clean up heap pointers in fake image.
                    std::memset(image + old_heap_rva, 0, sizeof(uintptr_t));
                    std::memset(image + young_heap_rva, 0, sizeof(uintptr_t));
                }
                if (shared_types) VirtualFree(shared_types, 0, MEM_RELEASE);
                if (story_types) VirtualFree(story_types, 0, MEM_RELEASE);
                if (fake_heap) VirtualFree(fake_heap, 0, MEM_RELEASE);
            }

            // Blocked preflight must not arm the 30s teardown cooldown.
            flow_logs.clear();
            mock = PreflightMock{0x12345678u, 0u, -1, 0, 0};
            {
                vise::core::NativeRegistry reg;
                register_mocks(reg);
                vise::core::StoryFlow sf;
                sf.install(reinterpret_cast<uintptr_t>(image), reg, true, capture_log);
                image[flag_rva] = 0u;
                vise::core::NativeCallContext first{};
                first.push_i32(0x10BB0C98);
                CHECK(reg.invoke(vise::story::flow_run_hash, first) == VISE_OK && first.returns[0] == 1u);
                sf.tick(reinterpret_cast<uintptr_t>(story_vm));
                vise::core::NativeCallContext st{};
                CHECK(reg.invoke(vise::story::flow_status_hash, st) == VISE_OK);
                CHECK(st.returns[1] == static_cast<uint64_t>(vise::story::FlowStatus::blocked));
                vise::core::NativeCallContext second{};
                second.push_i32(0x10BB0C98);
                CHECK(reg.invoke(vise::story::flow_run_hash, second) == VISE_OK && second.returns[0] == 1u);
            }

            // A real mission-flag falling edge still arms the 30s cooldown.
            {
                vise::core::NativeRegistry reg;
                register_mocks(reg);
                vise::core::StoryFlow sf;
                sf.install(reinterpret_cast<uintptr_t>(image), reg, true, nullptr);
                image[flag_rva] = 1u;
                vise::core::NativeCallContext mission{};
                CHECK(reg.invoke(vise::story::mission_active_hash, mission) == VISE_OK &&
                      mission.returns[0] == 1u);
                image[flag_rva] = 0u;
                vise::core::NativeCallContext blocked_run{};
                blocked_run.push_i32(0x10BB0C98);
                CHECK(reg.invoke(vise::story::flow_run_hash, blocked_run) == VISE_OK &&
                      blocked_run.returns[0] == 0u);
                image[flag_rva] = 0u;
            }

            // Jump refusal (controller latched, Jump returns no task) is a blocked
            // completion and must not arm the cooldown either.
            {
                struct VmFn {
                    uint32_t offset;
                    uint32_t padding;
                    uintptr_t program;
                };
                struct StubState {
                    uintptr_t set = 0;
                };
                static StubState stub_state{};
                auto script_stub = [](uintptr_t thread, VmFn* fn, uint32_t, const uint64_t*,
                                      uint64_t* result, uint32_t) {
                    if (thread)
                        *reinterpret_cast<volatile uint8_t*>(thread + 0x10u) = 2u;
                    if (!result)
                        return;
                    const uint32_t offset = fn ? fn->offset : 0u;
                    if (offset == 0x3426Cu || offset == 0x1EFC10u)
                        *result = 1u;
                    else
                        *result = 0u;
                };
                auto new_object_stub = [](uintptr_t* out, uintptr_t type) {
                    if (!out || !stub_state.set)
                        return;
                    std::memcpy(reinterpret_cast<void*>(stub_state.set), &type, sizeof(type));
                    *out = stub_state.set;
                };
                auto plant_jmp = [](uint8_t* site, const void* target) {
                    // mov rax, imm64; jmp rax
                    site[0] = 0x48;
                    site[1] = 0xB8;
                    const auto addr = reinterpret_cast<uintptr_t>(target);
                    std::memcpy(site + 2, &addr, sizeof(addr));
                    site[10] = 0xFF;
                    site[11] = 0xE0;
                };

                uint8_t saved_script[46]{};
                uint8_t saved_alloc[27]{};
                std::memcpy(saved_script, image + script_call_rva, sizeof(saved_script));
                std::memcpy(saved_alloc, image + new_object_rva, sizeof(saved_alloc));
                DWORD script_old = 0;
                DWORD alloc_old = 0;
                CHECK(VirtualProtect(image + script_call_rva, 64u, PAGE_EXECUTE_READWRITE, &script_old));
                CHECK(VirtualProtect(image + new_object_rva, 64u, PAGE_EXECUTE_READWRITE, &alloc_old));

                auto* jump_heap = static_cast<uint8_t*>(
                    VirtualAlloc(nullptr, 0x10000u, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE));
                auto* shared_types = static_cast<uint8_t*>(
                    VirtualAlloc(nullptr, 8000u * 0x88u, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE));
                auto* story_types = static_cast<uint8_t*>(
                    VirtualAlloc(nullptr, 4000u * 0x88u, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE));
                auto* coll_types = static_cast<uint8_t*>(
                    VirtualAlloc(nullptr, 8700u * 0x88u, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE));
                auto* gc_heap = static_cast<uint8_t*>(
                    VirtualAlloc(nullptr, 0x4000u, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE));
                FakeProg collections{};
                CHECK(jump_heap && shared_types && story_types && coll_types && gc_heap);
                if (jump_heap && shared_types && story_types && coll_types && gc_heap) {
                    const auto shared_addr = reinterpret_cast<uintptr_t>(shared_prog.bytes);
                    const auto story_addr = reinterpret_cast<uintptr_t>(story_prog.bytes);
                    const auto coll_addr = reinterpret_cast<uintptr_t>(collections.bytes);
                    write_u32(collections.bytes, 0x10u, 0xB6CB0CEBu);
                    write_ptr(collections.bytes, 0x30u, reinterpret_cast<uintptr_t>(coll_types));
                    write_u32(collections.bytes, 0xF8u, 0x7FFFFFFFu);
                    write_ptr(shared_prog.bytes, 0x30u, reinterpret_cast<uintptr_t>(shared_types));
                    write_ptr(story_prog.bytes, 0x30u, reinterpret_cast<uintptr_t>(story_types));
                    write_u32(shared_prog.bytes, 0xF8u, 0x7FFFFFFFu);

                    ImportEntry shared_imports[1]{
                        {coll_addr, 0xB6CB0CEBu, 0u, 0u},
                    };
                    write_u32(shared_prog.bytes, 0x144u, 1u);
                    write_ptr(shared_prog.bytes, 0x148u, reinterpret_cast<uintptr_t>(shared_imports));
                    ImportEntry root_imports[4]{
                        {story_addr, 0x17CA1D94u, 0u, 0u},
                        {shared_addr, 0x08D17348u, 0u, 0u},
                        {reinterpret_cast<uintptr_t>(modes_prog.bytes), 0x0E8E47D1u, 0u, 0u},
                        {coll_addr, 0xB6CB0CEBu, 0u, 0u},
                    };
                    write_u32(root_prog.bytes, 0x144u, 4u);
                    write_ptr(root_prog.bytes, 0x148u, reinterpret_cast<uintptr_t>(root_imports));

                    auto init_rec = [&](uint8_t* table, uintptr_t prog_addr, uint32_t idx,
                                        uint64_t identity = 0ull) -> uintptr_t {
                        uint8_t* rec = table + static_cast<std::size_t>(idx) * 0x88u;
                        if (identity)
                            std::memcpy(rec + 0x10u, &identity, sizeof(identity));
                        write_u32(rec, 0x1Cu, idx);
                        write_ptr(rec, 0x50u, prog_addr);
                        return reinterpret_cast<uintptr_t>(rec);
                    };
                    const auto rec_ctl = init_rec(shared_types, shared_addr, 17881u);
                    const auto rec_runner = init_rec(shared_types, shared_addr, 15749u);
                    const auto rec_api = init_rec(shared_types, shared_addr, 3830u);
                    const auto rec_ctx = init_rec(shared_types, shared_addr, 19552u);
                    const auto rec_prov = init_rec(shared_types, shared_addr, 14843u);
                    const auto rec_service = init_rec(shared_types, shared_addr, 7817u);
                    const auto rec_content = init_rec(shared_types, shared_addr, 11823u);
                    const auto rec_store = init_rec(story_types, story_addr, 3869u);
                    const auto rec_set = init_rec(coll_types, coll_addr, 8699u, 0xCA428A12394DDACCull);

                    auto* obj_ctl = jump_heap + 0x100u;
                    auto* obj_api = jump_heap + 0x200u;
                    auto* obj_runner = jump_heap + 0x300u;
                    auto* obj_store = jump_heap + 0x400u;
                    auto* obj_ctx = jump_heap + 0x500u;
                    auto* obj_prov = jump_heap + 0x600u;
                    auto* obj_service = jump_heap + 0x700u;
                    auto* obj_content = jump_heap + 0x800u;
                    auto* obj_set = jump_heap + 0x900u;
                    stub_state.set = reinterpret_cast<uintptr_t>(obj_set);
                    (void)rec_set;

                    write_ptr(obj_ctl, 0x00u, rec_ctl);
                    write_ptr(obj_ctl, 0x08u, reinterpret_cast<uintptr_t>(obj_api));
                    write_ptr(obj_ctl, 0x10u, reinterpret_cast<uintptr_t>(obj_runner));
                    write_ptr(obj_ctl, 0x20u, reinterpret_cast<uintptr_t>(obj_store));
                    write_ptr(obj_api, 0x00u, rec_api);
                    write_ptr(obj_store, 0x00u, rec_store);
                    write_ptr(obj_prov, 0x00u, rec_prov);
                    write_ptr(obj_runner, 0x00u, rec_runner);
                    write_ptr(obj_runner, 0x08u, reinterpret_cast<uintptr_t>(obj_ctx));
                    obj_runner[0x20u] = 1u;
                    write_ptr(obj_ctx, 0x00u, rec_ctx);
                    write_ptr(obj_ctx, 0x10u, reinterpret_cast<uintptr_t>(obj_prov));
                    write_ptr(obj_service, 0x00u, rec_service);
                    write_ptr(obj_service, 24u, reinterpret_cast<uintptr_t>(obj_content));
                    write_ptr(obj_content, 0x00u, rec_content);
                    obj_content[36u] = 1u;

                    const uintptr_t heap_addr = reinterpret_cast<uintptr_t>(jump_heap);
                    std::memcpy(image + old_heap_rva, &heap_addr, sizeof(heap_addr));
                    std::memcpy(image + young_heap_rva, &heap_addr, sizeof(heap_addr));
                    write_ptr(reinterpret_cast<uint8_t*>(slot0), 0x1470u,
                              reinterpret_cast<uintptr_t>(gc_heap));
                    image[flag_rva] = 0u;

                    mock = PreflightMock{0x072B3FF4u, 0u, -1, 0, 0};
                    flow_logs.clear();
                    vise::core::NativeRegistry reg;
                    register_mocks(reg);
                    vise::core::StoryFlow sf;
                    sf.install(reinterpret_cast<uintptr_t>(image), reg, true, capture_log);
                    // install() re-reads the pattern bytes. Restore the call stubs after it.
                    plant_jmp(image + script_call_rva,
                              reinterpret_cast<const void*>(
                                  static_cast<void (*)(uintptr_t, VmFn*, uint32_t, const uint64_t*, uint64_t*,
                                                       uint32_t)>(script_stub)));
                    plant_jmp(image + new_object_rva,
                              reinterpret_cast<const void*>(
                                  static_cast<void (*)(uintptr_t*, uintptr_t)>(new_object_stub)));

                    vise::core::NativeCallContext first{};
                    first.push_i32(0x10BB0C98);
                    CHECK(reg.invoke(vise::story::flow_run_hash, first) == VISE_OK && first.returns[0] == 1u);
                    sf.tick(reinterpret_cast<uintptr_t>(story_vm));
                    vise::core::NativeCallContext st{};
                    CHECK(reg.invoke(vise::story::flow_status_hash, st) == VISE_OK);
                    CHECK(st.returns[1] == static_cast<uint64_t>(vise::story::FlowStatus::blocked));
                    bool saw_jump_block = false;
                    for (const auto& l : flow_logs) {
                        if (l.find("Story Flow blocked (jump):") != std::string::npos)
                            saw_jump_block = true;
                    }
                    CHECK(saw_jump_block);
                    vise::core::NativeCallContext second{};
                    second.push_i32(0x10BB0C98);
                    CHECK(reg.invoke(vise::story::flow_run_hash, second) == VISE_OK && second.returns[0] == 1u);

                    std::memset(image + old_heap_rva, 0, sizeof(uintptr_t));
                    std::memset(image + young_heap_rva, 0, sizeof(uintptr_t));
                    write_u32(root_prog.bytes, 0x144u, 3u);
                    write_ptr(root_prog.bytes, 0x148u, reinterpret_cast<uintptr_t>(imports));
                }
                std::memcpy(image + script_call_rva, saved_script, sizeof(saved_script));
                std::memcpy(image + new_object_rva, saved_alloc, sizeof(saved_alloc));
                DWORD ignored = 0;
                if (script_old)
                    VirtualProtect(image + script_call_rva, 64u, script_old, &ignored);
                if (alloc_old)
                    VirtualProtect(image + new_object_rva, 64u, alloc_old, &ignored);
                if (jump_heap) VirtualFree(jump_heap, 0, MEM_RELEASE);
                if (shared_types) VirtualFree(shared_types, 0, MEM_RELEASE);
                if (story_types) VirtualFree(story_types, 0, MEM_RELEASE);
                if (coll_types) VirtualFree(coll_types, 0, MEM_RELEASE);
                if (gc_heap) VirtualFree(gc_heap, 0, MEM_RELEASE);
                stub_state.set = 0;
            }

            std::memcpy(reinterpret_cast<void*>(slot0 + 0x1470u), saved_tls_bytes, sizeof(saved_tls_bytes));
        }
    }
    CHECK(VirtualFree(image, 0, MEM_RELEASE));
#endif
}

void test_mission_catalog_and_stage_parsing() {
    using namespace vise_menu::missions;

    CHECK(kMissionCatalog.size() == 105u);

    std::size_t with_stage1 = 0u;
    std::size_t without_stage1 = 0u;
    std::unordered_set<uint32_t> seen_hashes;
    for (const auto& m : kMissionCatalog) {
        CHECK(m.script_name != nullptr && m.script_name[0] != '\0');
        CHECK(m.mission_name != nullptr && m.mission_name[0] != '\0');
        const uint32_t h = m.script_hash();
        CHECK(h != 0u);
        CHECK(seen_hashes.insert(h).second);
        if (m.has_stage1) {
            CHECK(m.stage1_hash != 0u);
            ++with_stage1;
        } else {
            CHECK(m.stage1_hash == 0u);
            ++without_stage1;
        }
    }
    CHECK(with_stage1 == 99u);
    CHECK(without_stage1 == 6u);
    CHECK(count_missions_by_tier(MissionTestTier::VerifiedWorking) == 17u);
    CHECK(count_missions_by_tier(MissionTestTier::KnownCrash) == 4u);
    CHECK(count_missions_by_tier(MissionTestTier::NoThread) == 7u);
    CHECK(count_missions_by_tier(MissionTestTier::NeedsLauncher) == 1u);

    // Spot-check verified 1.0.2.1 stage 1 hashes from stage-tables-1.0.2.1.md.
    const auto* slam = find_mission_by_script_hash(vise_menu::natives::joaat32("slam_dunk"));
    CHECK(slam != nullptr && slam->stage1_hash == 0xDF503D08u && slam->tier == MissionTestTier::VerifiedWorking);
    const auto* credit = find_mission_by_script_hash(vise_menu::natives::joaat32("credit_check"));
    CHECK(credit != nullptr && credit->stage1_hash == 0x527EB29Cu && credit->tier == MissionTestTier::VerifiedWorking);
    const auto* company = find_mission_by_script_hash(vise_menu::natives::joaat32("mny_car_live"));
    CHECK(company != nullptr && company->stage1_hash == 0x288DA332u && company->has_warp_coords);
    const auto* pipework = find_mission_by_script_hash(vise_menu::natives::joaat32("keysbossneighborrent"));
    CHECK(pipework != nullptr && pipework->tier == MissionTestTier::KnownCrash);

    // Stage hash parser (0xHEX, trimmed, plaintext JOAAT32, invalid/overflow).
    uint32_t parsed = 0u;
    CHECK(parse_stage_hash_input("0xDF503D08", parsed) && parsed == 0xDF503D08u);
    CHECK(parse_stage_hash_input("  0x527eb29c  ", parsed) && parsed == 0x527EB29Cu);
    CHECK(parse_stage_hash_input("stage_one", parsed) && parsed == vise_menu::natives::joaat32("stage_one"));
    CHECK(!parse_stage_hash_input("", parsed) && parsed == 0u);
    CHECK(!parse_stage_hash_input("   ", parsed) && parsed == 0u);
    CHECK(!parse_stage_hash_input("0x100000000", parsed) && parsed == 0u);
    CHECK(!parse_stage_hash_input("0xZZZZ", parsed) && parsed == 0u);
    CHECK(!parse_stage_hash_input("0x0", parsed) && parsed == 0u);

    // Stage selection resolution.
    CHECK(resolve_selected_stage_hash(*slam, StageSelectionMode::Stage1, 0x11223344u) == 0xDF503D08u);
    CHECK(resolve_selected_stage_hash(*slam, StageSelectionMode::Stage0, 0x11223344u) == 0u);
    CHECK(resolve_selected_stage_hash(*slam, StageSelectionMode::CustomHash, 0x11223344u) == 0x11223344u);
    const auto* donnie = find_mission_by_script_hash(vise_menu::natives::joaat32("pilotrecoverstash"));
    CHECK(donnie != nullptr && !donnie->has_stage1);
    CHECK(resolve_selected_stage_hash(*donnie, StageSelectionMode::Stage1, 0u) == 0u);
}

void test_story_flow_catalog() {
    using namespace vise::story;
    std::unordered_set<uint32_t> seen;
    std::size_t titles = 0;
    uint8_t chapter = 1;
    for (const auto& mission : vise::story::missions) {
        CHECK(mission.node != 0u && seen.insert(mission.node).second);
        CHECK(find(mission.node) == &mission);
        CHECK(mission.chapter >= chapter && mission.chapter <= 5u);
        chapter = mission.chapter;
        if (mission.title[0] != '\0')
            ++titles;
    }
    CHECK(seen.size() == 266u && titles == 220u && chapter == 5u);

    bool ambiguous = false;
    const auto* gone_fishing = find("Gone Fishing", ambiguous);
    CHECK(gone_fishing && gone_fishing->node == 0x8584206Eu && !ambiguous);
    CHECK(find("INT_CHASE", ambiguous) == gone_fishing && !ambiguous);
    CHECK(find("0x8584206e", ambiguous) == gone_fishing && !ambiguous);
    CHECK(find("Prologue", ambiguous) == nullptr && ambiguous);
    CHECK(find("0x100000000", ambiguous) == nullptr && !ambiguous);
}

void test_mission_launch_guards_and_streamer() {
    using namespace vise_menu::missions;

    // 1. Active mission flag blocks launch.
    {
        MissionGuardInput in{};
        in.mission_flag_active = true;
        const auto res = evaluate_mission_launch_guard(in);
        CHECK(!res.allowed() && res.reason == MissionLaunchBlockReason::MissionFlagActive);
    }
    // 2. Active mission thread blocks launch.
    {
        MissionGuardInput in{};
        in.active_mission_thread_present = true;
        const auto res = evaluate_mission_launch_guard(in);
        CHECK(!res.allowed() && res.reason == MissionLaunchBlockReason::MissionThreadRunning);
    }
    // 3. 30-second streaming teardown cooldown blocks launch.
    {
        MissionGuardInput in{};
        in.teardown_cooldown_remaining_sec = 12.4;
        const auto res = evaluate_mission_launch_guard(in);
        CHECK(!res.allowed() && res.reason == MissionLaunchBlockReason::TeardownCooldownActive);
        CHECK(res.message.find("13s") != std::string::npos);
    }
    // 4. Known-crash missions blocked by default, allowed when explicitly unlocked.
    {
        MissionGuardInput in{};
        in.tier = MissionTestTier::KnownCrash;
        in.allow_risky_missions = false;
        CHECK(evaluate_mission_launch_guard(in).reason == MissionLaunchBlockReason::KnownCrashBlocked);
        in.allow_risky_missions = true;
        CHECK(evaluate_mission_launch_guard(in).allowed());
    }
    // 5. Missing script blocks launch.
    {
        MissionGuardInput in{};
        in.script_exists_in_store = false;
        CHECK(evaluate_mission_launch_guard(in).reason == MissionLaunchBlockReason::ScriptNotInStore);
    }
    // 6. 1-arg entry without managed GC descriptor blocks launch to prevent VM crash.
    {
        MissionGuardInput in{};
        in.entry_arg_count = 1u;
        in.has_managed_launch_descriptor = false;
        CHECK(evaluate_mission_launch_guard(in).reason == MissionLaunchBlockReason::RequiresManagedLaunchDescriptor);
        in.has_managed_launch_descriptor = true;
        CHECK(evaluate_mission_launch_guard(in).allowed());
        in.entry_flags = 4u;
        in.payload_bytes = 6u;
        in.type_size = 7u;
        CHECK(evaluate_mission_launch_guard(in).reason == MissionLaunchBlockReason::PayloadSizeMismatch);
        in.entry_arg_count = 2u;
        CHECK(evaluate_mission_launch_guard(in).reason == MissionLaunchBlockReason::InvalidLaunchType);
    }

    // Single-script async streaming state machine.
    MissionStreamState st{};
    uint32_t requested = 0u;
    uint32_t released = 0u;
    bool loaded_flag = false;

    // Missing script returns NotFound without requesting.
    CHECK(begin_mission_script_stream(
        st, 0u, StageSelectionMode::Stage1, 0x1111u, true,
        [](uint32_t) { return false; },
        [](uint32_t) { return false; },
        [&](uint32_t h) { requested = h; },
        [&](uint32_t h) { released = h; }) == MissionStreamOutcome::NotFound);
    CHECK(requested == 0u && st.phase == MissionStreamPhase::NotFound);

    // Valid script streams and becomes Ready once loaded.
    CHECK(begin_mission_script_stream(
        st, 0u, StageSelectionMode::Stage1, 0x1111u, true,
        [](uint32_t) { return true; },
        [&](uint32_t) { return loaded_flag; },
        [&](uint32_t h) { requested = h; },
        [&](uint32_t h) { released = h; }) == MissionStreamOutcome::NoChange);
    CHECK(requested == kMissionCatalog[0].script_hash() && st.phase == MissionStreamPhase::StreamingScript);
    CHECK(advance_mission_stream_tick(
        st, 1.0, [&](uint32_t) { return loaded_flag; }, [&](uint32_t h) { released = h; }) == MissionStreamOutcome::NoChange);
    loaded_flag = true;
    CHECK(advance_mission_stream_tick(
        st, 0.5, [&](uint32_t) { return loaded_flag; }, [&](uint32_t h) { released = h; }) == MissionStreamOutcome::Ready);
    CHECK(st.phase == MissionStreamPhase::Ready);

    // Starting a second script releases the first script (single-script guarantee).
    const uint32_t first_hash = kMissionCatalog[0].script_hash();
    loaded_flag = false;
    CHECK(begin_mission_script_stream(
        st, 1u, StageSelectionMode::Stage1, 0x2222u, false,
        [](uint32_t) { return true; },
        [&](uint32_t) { return loaded_flag; },
        [&](uint32_t h) { requested = h; },
        [&](uint32_t h) { released = h; }) == MissionStreamOutcome::NoChange);
    CHECK(released == first_hash);
    CHECK(requested == kMissionCatalog[1].script_hash());

    // Timeout releases the pending script cleanly.
    released = 0u;
    CHECK(advance_mission_stream_tick(
        st, kMissionStreamTimeoutSec + 0.5,
        [](uint32_t) { return false; },
        [&](uint32_t h) { released = h; }) == MissionStreamOutcome::TimedOut);
    CHECK(released == kMissionCatalog[1].script_hash());
    CHECK(!st.script_requested && st.phase == MissionStreamPhase::TimedOut);
}

void test_anim_player_state_machine_and_catalog() {
    using namespace vise_menu::anims;

    // Curated catalog integrity + cross-verification against scenario_catalog.hpp.
    std::unordered_set<uint32_t> scenario_hashes;
    for (const auto& s : vise_menu::kScenarioCatalog) {
        scenario_hashes.insert(s.hash);
    }
    std::unordered_set<std::string> seen_ids;
    CHECK(kCuratedAnimPresets.size() == 48u);
    CHECK(kCuratedAnimCategories.size() == 7u);
    for (const auto& p : kCuratedAnimPresets) {
        CHECK(p.id != nullptr && p.id[0] != '\0');
        CHECK(seen_ids.insert(p.id).second);
        CHECK(p.scenario_hash != 0u);
        CHECK(scenario_hashes.count(p.scenario_hash) == 1u);
    }

    // Verified 1.0.2.1 ScriptedAnimParams layout offsets & defaults.
    static_assert(sizeof(ScriptedAnimParams) == 0x90u);
    static_assert(alignof(ScriptedAnimParams) == 16u);
    static_assert(offsetof(ScriptedAnimParams, anim_dict_hash) == 0x08u);
    static_assert(offsetof(ScriptedAnimParams, anim_clip_hash) == 0x0Cu);
    static_assert(offsetof(ScriptedAnimParams, start_phase) == 0x10u);
    static_assert(offsetof(ScriptedAnimParams, playback_rate) == 0x14u);
    static_assert(offsetof(ScriptedAnimParams, weight) == 0x18u);
    static_assert(offsetof(ScriptedAnimParams, filter_hash) == 0x1Cu);
    static_assert(offsetof(ScriptedAnimParams, blend_in_duration) == 0x20u);
    static_assert(offsetof(ScriptedAnimParams, blend_out_duration) == 0x24u);
    static_assert(offsetof(ScriptedAnimParams, duration_ms) == 0x28u);
    static_assert(offsetof(ScriptedAnimParams, anim_flags) == 0x38u);
    static_assert(offsetof(ScriptedAnimParams, secondary_flags) == 0x40u);
    static_assert(offsetof(ScriptedAnimParams, ik_control_flags) == 0x48u);
    static_assert(offsetof(ScriptedAnimParams, blend_in_override) == 0x50u);
    static_assert(offsetof(ScriptedAnimParams, initial_pos) == 0x58u);
    static_assert(offsetof(ScriptedAnimParams, initial_rot) == 0x68u);
    static_assert(offsetof(ScriptedAnimParams, facial_clip_hash) == 0x78u);
    static_assert(offsetof(ScriptedAnimParams, b_flag) == 0x88u);

    // Blend seconds conversion (direct [0..1] seconds and legacy >1.0 rate -> 1/rate).
    CHECK(sanitize_blend_duration_sec(std::numeric_limits<float>::quiet_NaN()) == 0.25f);
    CHECK(sanitize_blend_duration_sec(4.0f) == 0.25f);
    CHECK(sanitize_blend_duration_sec(-4.0f) == 0.25f);
    CHECK(sanitize_blend_duration_sec(8.0f) == 0.125f);
    CHECK(sanitize_blend_duration_sec(0.5f) == 0.5f);
    CHECK(sanitize_blend_duration_sec(0.0f) == 0.0f);
    CHECK(sanitize_blend_duration_sec(100.0f) == (1.0f / kMaxLegacyBlendRate));

    // Flags & ScriptedAnimParams builder.
    AnimPlaybackOptions opts{};
    opts.loop = true;
    opts.hold_last_frame = false;
    opts.upper_body = true;
    opts.movable = true;
    opts.playback_rate = 5.0f; // clamps to 2.50f
    CHECK(compute_anim_flags(opts) == (kAnimFlagLoop | kAnimFlagUpperBody | kAnimFlagSecondary));
    CHECK(sanitize_playback_rate(std::numeric_limits<float>::quiet_NaN()) == 1.0f);
    CHECK(sanitize_playback_rate(0.01f) == kMinPlaybackRate);
    CHECK(sanitize_playback_rate(9.0f) == kMaxPlaybackRate);

    const auto params = build_scripted_anim_params(
        0xAABBCCDDu, 0x11223344u, opts, {1.0f, 2.0f, 3.0f}, {0.1f, 0.2f, 0.3f});
    CHECK(params.anim_dict_hash == 0xAABBCCDDu);
    CHECK(params.anim_clip_hash == 0x11223344u);
    CHECK(params.start_phase == 0.0f);
    CHECK(params.playback_rate == kMaxPlaybackRate);
    CHECK(params.weight == 1.0f);
    CHECK(params.filter_hash == 0u);
    CHECK(params.blend_in_duration == 0.25f);
    CHECK(params.blend_out_duration == 0.25f);
    CHECK(params.duration_ms == -1);
    CHECK(params.blend_in_override == -1.0f);
    CHECK(params.anim_flags == (kAnimFlagLoop | kAnimFlagUpperBody | kAnimFlagSecondary));
    CHECK(params.secondary_flags == 1ULL);
    CHECK(params.initial_pos[0] == 1.0f && params.initial_pos[2] == 3.0f);

    // Hash/name parser & search filter & favorites.
    uint32_t h = 0u;
    CHECK(parse_hash_or_name_u32("0xDEADBEEF", h) && h == 0xDEADBEEFu);
    CHECK(parse_hash_or_name_u32("amb@world_human_smoking", h) &&
          h == vise_menu::natives::joaat32("amb@world_human_smoking"));
    CHECK(!parse_hash_or_name_u32("", h));
    CHECK(!parse_hash_or_name_u32("0x100000000", h));

    CHECK(matches_anim_filter(kCuratedAnimPresets[0], "HIP-HOP"));
    CHECK(matches_anim_filter(kCuratedAnimPresets[0], "dance"));
    CHECK(!matches_anim_filter(kCuratedAnimPresets[0], "pushups"));

    AnimFavorites favs;
    CHECK(favs.count() == 0u);
    CHECK(favs.toggle("dance_hiphop_high"));
    CHECK(favs.contains("dance_hiphop_high") && favs.count() == 1u);
    CHECK(!favs.toggle("dance_hiphop_high"));
    CHECK(!favs.contains("dance_hiphop_high") && favs.count() == 0u);

    AnimRequestState req{};
    uint32_t req_dict = 0u;
    uint32_t rem_dict = 0u;
    unsigned launches = 0;
    bool dict_loaded = false;
    bool playing = false;
    const auto request = [&](uint32_t dh) { req_dict = dh; };
    const auto remove = [&](uint32_t dh) { rem_dict = dh; };
    const auto exists = [](uint32_t) { return true; };
    const auto tick = [&](double dt) {
        return advance_anim_request_tick(req, dt, [&](uint32_t) { return dict_loaded; },
            [&](uint32_t dh, uint32_t ch, const AnimPlaybackOptions&) {
                CHECK(dh == req.dict_hash && ch == req.clip_hash);
                ++launches;
                return true;
            },
            [&](uint32_t, uint32_t) { return playing; }, remove);
    };

    CHECK(begin_anim_dict_request(req, 0x11111111u, 0x22222222u, "bad_dict", "clip", opts,
        [](uint32_t) { return false; }, request, remove) == AnimTickOutcome::DictMissing);
    CHECK(req_dict == 0u && req.phase == AnimRequestPhase::Idle);

    constexpr auto dict = "gameplay@locomotion@male_character@jason@special@dance@edm@relationship@with_lucia@style_a@loop";
    constexpr auto clip = "jason_0_loop_lf";
    uint32_t dance_dict = 0;
    uint32_t dance_clip = 0;
    CHECK(parse_hash_or_name_u32(dict, dance_dict) && dance_dict == 0x107952FEu);
    CHECK(parse_hash_or_name_u32(clip, dance_clip) && dance_clip == 0x99B3CDAEu);
    CHECK(begin_anim_dict_request(req, dance_dict, dance_clip, dict, clip, opts, exists, request, remove)
          == AnimTickOutcome::NoChange);
    CHECK(req_dict == dance_dict && req.phase == AnimRequestPhase::WaitingDict);
    CHECK(tick(1.0) == AnimTickOutcome::NoChange && launches == 0u);

    dict_loaded = true;
    CHECK(tick(0.25) == AnimTickOutcome::NoChange);
    CHECK(req.phase == AnimRequestPhase::WaitingPlayback && launches == 1u);
    CHECK(tick(0.25) == AnimTickOutcome::NoChange && launches == 1u);
    playing = true;
    CHECK(tick(0.25) == AnimTickOutcome::StartedPlaying && req.phase == AnimRequestPhase::Playing);

    CHECK(begin_anim_dict_request(req, dance_dict, 0x11111111u, dict, "bad_clip", opts,
          exists, request, remove) == AnimTickOutcome::NoChange);
    playing = false;
    CHECK(tick(0.25) == AnimTickOutcome::NoChange);
    CHECK(tick(kAnimStartTimeoutSec) == AnimTickOutcome::PlaybackFailed);
    CHECK(rem_dict == dance_dict && !req.dict_requested);

    dict_loaded = false;
    CHECK(begin_anim_dict_request(req, 0x55555555u, 0x66666666u, "slow_dict", "slow_clip", opts,
          exists, request, remove) == AnimTickOutcome::NoChange);
    CHECK(tick(kAnimDictLoadTimeoutSec) == AnimTickOutcome::TimedOut);
    CHECK(rem_dict == 0x55555555u && !req.dict_requested);

}

void test_protagonist_core_stats_clamping() {
    using namespace vise_menu::stats;

    const float nan_f = std::numeric_limits<float>::quiet_NaN();
    const float inf_f = std::numeric_limits<float>::infinity();

    CHECK(sanitize_max_health(-50) == kMinMaxHealth);
    CHECK(sanitize_max_health(500) == 500);
    CHECK(sanitize_max_health(99999) == kMaxMaxHealth);

    CHECK(sanitize_health_recharge_mult(nan_f) == 1.0f);
    CHECK(sanitize_health_recharge_mult(-2.0f) == kMinHealthRechargeMult);
    CHECK(sanitize_health_recharge_mult(25.0f) == kMaxHealthRechargeMult);

    CHECK(sanitize_health_recharge_pct(inf_f) == 1.0f);
    CHECK(sanitize_health_recharge_pct(-0.5f) == 0.0f);
    CHECK(sanitize_health_recharge_pct(2.5f) == 1.0f);

    CHECK(sanitize_stamina_depletion_mult(nan_f) == 1.0f);
    CHECK(sanitize_stamina_depletion_mult(-1.0f) == 0.0f);
    CHECK(sanitize_stamina_depletion_mult(8.0f) == kMaxStaminaDepletionMult);

    CHECK(sanitize_stamina_recharge_mult(nan_f) == 1.0f);
    CHECK(sanitize_stamina_recharge_mult(0.1f) == kMinStaminaRechargeMult);
    CHECK(sanitize_stamina_recharge_mult(42.0f) == kMaxStaminaRechargeMult);

    CHECK(vise_menu::attributes::clamp_rank(14, -3) == 0);
    CHECK(vise_menu::attributes::clamp_rank(29, 70) == 70);
    CHECK(vise_menu::attributes::clamp_rank(30, 9999) == 1000);

    CHECK(sanitize_focus_meter(nan_f) == 0.0f);
    CHECK(sanitize_focus_meter(-10.0f) == 0.0f);
    CHECK(sanitize_focus_meter(150.0f) == 100.0f);

    CHECK(kCoreAttributes.size() == 4u);
    constexpr std::array<int32_t, 4> expected_indices = {30, 31, 29, 14};
    for (std::size_t i = 0u; i < kCoreAttributes.size(); ++i) {
        CHECK(kCoreAttributes[i].index == expected_indices[i]);
        CHECK(kCoreAttributes[i].name != nullptr && kCoreAttributes[i].name[0] != '\0');
    }

    // Offline safety: unbound Invoker never faults and produces clean defaults.
    vise_menu::natives::Invoker empty_inv{};
    const auto snap = sample_core_stats(empty_inv, vise::NativeHandle{});
    CHECK(!snap.valid);
    CHECK(format_core_summary(snap) == "Waiting for ped");

    CoreStatsSnapshot fake_snap{};
    fake_snap.valid = true;
    fake_snap.health = 250;
    fake_snap.max_health = 500;
    fake_snap.total_armour = 150.0f;
    CHECK(format_core_summary(fake_snap) == "HP 250/500 | ARM 150");

    CoreStatsState cs{};
    cs.max_health = 500;
    cs.health_boost_active = true;
    cs.modified_any = true;
    restore_core_stats_defaults(empty_inv, vise::NativeHandle{}, cs);
    CHECK(cs.max_health == kDefaultMaxHealth && !cs.health_boost_active && !cs.modified_any);
}

void test_custom_anim_catalog() {
    using namespace vise_menu::custom_anims;

    CustomAnimCatalog cat;
    CHECK(cat.clip_dict_count() == 0u && cat.network_def_count() == 0u && cat.frame_filter_count() == 0u);

    const char* clip_event =
        "{\"kind\":\"clip_dict\",\"name\":\"custom@wave\",\"hash32\":1982667354,\"str_index\":420,"
        "\"addon\":true,\"path\":\"C:\\\\Games\\\\mods\\\\stream\\\\addon\\\\custom@wave.zcd\","
        "\"clips\":[{\"name\":\"wave_hi\",\"hash32\":1908544294,\"duration\":1.25},"
        "{\"name\":\"wave_bye\",\"hash32\":1908544295,\"duration\":-2.0}]}";
    CHECK(cat.apply_registered_json(clip_event));
    CHECK(cat.clip_dict_count() == 1u);

    const char* mrf_event =
        "{\"kind\":\"network_def\",\"name\":\"custom_graph\",\"hash32\":305419896,\"str_index\":77,"
        "\"addon\":true,\"path\":\"C:\\\\Games\\\\mods\\\\stream\\\\addon\\\\custom_graph.mrf\",\"clips\":[]}";
    CHECK(cat.apply_registered_json(mrf_event));
    CHECK(cat.network_def_count() == 1u);

    // Malformed payloads must leave existing state intact.
    CHECK(!cat.apply_registered_json("{truncated"));
    CHECK(!cat.apply_registered_json("{\"kind\":\"clip_dict\"}"));
    CHECK(!cat.apply_snapshot_json("[{\"kind\":\"clip_dict\",}]"));
    CHECK(cat.clip_dict_count() == 1u && cat.network_def_count() == 1u);

    const auto items = cat.assets();
    CHECK(items.size() == 2u);
    CHECK(items[0].kind == kKindClipDict && items[0].name == "custom@wave");
    CHECK(items[0].path == "C:\\Games\\mods\\stream\\addon\\custom@wave.zcd");
    CHECK(items[0].clips.size() == 2u);
    CHECK(items[0].clips[0].name == "wave_hi" && items[0].clips[0].duration == 1.25f);
    CHECK(items[0].clips[1].duration == 0.0f);

    // Snapshot array replaces and deduplicates by (kind, hash32).
    const char* snap =
        "[{\"kind\":\"clip_dict\",\"name\":\"custom@wave\",\"hash32\":1982667354,\"str_index\":420,"
        "\"addon\":true,\"path\":\"a.zcd\",\"clips\":[{\"name\":\"old\",\"hash32\":1,\"duration\":0.5}]},"
        "{\"kind\":\"clip_dict\",\"name\":\"custom@wave\",\"hash32\":1982667354,\"str_index\":421,"
        "\"addon\":true,\"path\":\"b.zcd\",\"clips\":[{\"name\":\"new\",\"hash32\":2,\"duration\":2.0}]},"
        "{\"kind\":\"frame_filter\",\"name\":\"upper\",\"hash32\":1982667354,\"str_index\":99,"
        "\"addon\":true,\"path\":\"upper.zfd\",\"clips\":[]}]";
    CHECK(cat.apply_snapshot_json(snap));
    CHECK(cat.clip_dict_count() == 1u && cat.frame_filter_count() == 1u && cat.network_def_count() == 0u);
    const auto updated = cat.assets();
    CHECK(updated.size() == 2u);
    CHECK(updated[0].kind == kKindClipDict && updated[0].str_index == 421u &&
          updated[0].clips.size() == 1u && updated[0].clips[0].name == "new");
}

} // namespace

int main() {
    test_mission_catalog_and_stage_parsing();
    test_story_flow_catalog();
    test_story_flow_layout();
    test_mission_launch_guards_and_streamer();
    test_anim_player_state_machine_and_catalog();
    test_protagonist_core_stats_clamping();
    test_custom_anim_catalog();

    if (g_failures != 0) {
        std::fprintf(stderr, "missions_anims_stats_tests FAILED (%d failures)\n", g_failures);
        return 1;
    }
    std::printf("missions_anims_stats_tests PASSED (all assertions green)\n");
    return 0;
}
