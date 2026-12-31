#include <vise/story_flow.hpp>

#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/readable_memory.hpp>
#include <vise/save_blob.hpp>
#include <vise_natives.hpp>

#include "story_flow_layout.hpp"

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <initializer_list>
#include <string>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <intrin.h>
#elif defined(__linux__) || defined(PENGVIN_NATIVE)
#include <story_flow_platform.hpp> // PengVIn: VirtualQuery and the TLS block from the host
#include <story_flow_code.hpp>     // PengVIn: resolve over the title's own code
#endif

namespace vise::core {

namespace {

using story::FlowStatus;
using namespace std::chrono_literals;

constexpr auto teardown = 30s;
constexpr auto request_timeout = 5s;
#if defined(_WIN32) || defined(__linux__)
constexpr auto jump_timeout = 5min;
constexpr auto auto_refresh_interval = 500ms;
constexpr auto jump_latch_grace = 250ms;
using namespace story_flow_layout;

// Story controller, VM, active-node dictionary, binder/executor, and content result handler
// layout from ViceHook v0.9.1 src/flow.cpp, src/patterns.cpp and the linked jumpcall /
// resultcall research (MIT). See docs/licenses/vicehook.txt.
constexpr uintptr_t young_heap_size = 0x200000u;
constexpr uintptr_t header_mask = 0x00FFFFFFFFFFFFFFull;
constexpr uint32_t jason = 0x072B3FF4u;
constexpr uint32_t lucia = 0xD058819Fu;
constexpr uint32_t shared_program = 0x08D17348u;
constexpr uint32_t story_program = 0x17CA1D94u;
constexpr uint32_t story_modes = 0x0E8E47D1u;
constexpr uint32_t collections_program = 0xB6CB0CEBu;
constexpr uint32_t start_flow = 0x38B381u;
constexpr uint32_t stop_flow = 0x38B3B8u;
constexpr uint32_t is_running = 0x38B3EDu;
constexpr uint32_t jump_flow = 0x7BC90Eu;
constexpr uint32_t make_comparer = 0x3426Cu;
constexpr uint32_t set_add = 0x1EFC10u;
constexpr uint32_t result_handler = 0x14823Cu;

constexpr uint32_t binder_type_index = 20563u;
constexpr uint32_t executor_type_index = 12027u;
constexpr uint32_t descriptor_type_index = 15850u;
constexpr uint32_t deferred_type_index = 22700u;
constexpr uint32_t behaviour_type_index = 4883u;
constexpr uint64_t behaviour_type_hash = 0xC9B96DA99E566EC4ull;

struct ContentTypeInfo {
    uint32_t type_index;
    uint32_t node_type;
    int32_t max_code;
};

constexpr ContentTypeInfo content_types[] = {
    {1316u, 0x35D4C724u, 0},
    {2293u, 0x5CCD7730u, 1},
    {537u,  0x16A2BA4Bu, 2},
    {1430u, 0x3A48571Fu, 3},
    {4424u, 0xB5DACFE6u, 4},
};

constexpr bool vm_bool(uint64_t cell) noexcept
{
    return static_cast<uint8_t>(cell) != 0u;
}

template <class T>
T read(uintptr_t at)
{
    T value{};
    std::memcpy(&value, reinterpret_cast<const void*>(at), sizeof(value));
    return value;
}

bool readable(uintptr_t at, size_t size) noexcept
{
    return memory_readable(at, size);
}

uintptr_t imported(uintptr_t program, uint32_t hash)
{
    if (!readable(program, 0x150u))
        return 0;
    const auto count = read<uint32_t>(program + 0x144u);
    const auto table = read<uintptr_t>(program + 0x148u);
    if (count > 512 || !readable(table, 24u * count))
        return 0;
    for (uint32_t i = 0; i < count; ++i) {
        const auto entry = table + 24u * i;
        if (read<uint32_t>(entry + 8u) == hash) {
            const auto imported_program = read<uintptr_t>(entry);
            if (readable(imported_program, 0x150u) &&
                read<uint32_t>(imported_program + 0x10u) == hash)
                return imported_program;
        }
    }
    return 0;
}

uintptr_t type_record(uintptr_t program, uint32_t index)
{
    const auto types = read<uintptr_t>(program + 0x30u);
    const auto record = types + 0x88ull * index;
    if (!types || !readable(record, 0x88u) ||
        read<uint32_t>(record + 0x1Cu) != index || read<uintptr_t>(record + 0x50u) != program)
        return 0;
    return record;
}

bool has_type(uintptr_t object, uintptr_t type)
{
    return type && readable(object, sizeof(uintptr_t)) &&
           (read<uintptr_t>(object) & header_mask) == type;
}

bool dictionary_header_ok(uintptr_t dictionary)
{
    if (!readable(dictionary, 0x30u))
        return false;
    const auto type = read<uintptr_t>(dictionary) & header_mask;
    return readable(type, 0x38u) && read<uint32_t>(type + 0x34u) == 0x8000004Au;
}

uint32_t dictionary_live_count(uintptr_t dictionary)
{
    if (!dictionary_header_ok(dictionary))
        return 0u;
    const auto count = read<uint32_t>(dictionary + 0x18u);
    const auto free_count = read<uint32_t>(dictionary + 0x24u);
    if (count > 100000u || free_count > count)
        return 0u;
    return count - free_count;
}

bool dictionary_has_node(uintptr_t dictionary, uint32_t node)
{
    if (!dictionary_header_ok(dictionary))
        return false;
    const auto entries = read<uintptr_t>(dictionary + 0x10u);
    const auto count = read<uint32_t>(dictionary + 0x18u);
    const auto key_offset = read<uint8_t>(dictionary + 0x29u);
    if (count == 0u || count > 100000u || !readable(entries, 0x28u))
        return false;
    const auto stride = read<uint32_t>(entries + 0x10u);
    if (key_offset < 8u || key_offset + 4u > stride || stride > 64u ||
        !readable(entries + 0x28u, static_cast<size_t>(stride) * count))
        return false;
    for (uint32_t i = 0; i < count; ++i) {
        const auto entry = entries + 0x28u + static_cast<uintptr_t>(stride) * i;
        if (read<int32_t>(entry) >= 0 && read<uint32_t>(entry + key_offset) == node)
            return true;
    }
    return false;
}

bool dictionary_collect_nodes(uintptr_t dictionary, std::vector<uint32_t>& out)
{
    out.clear();
    if (!dictionary_header_ok(dictionary))
        return false;
    const auto count = read<uint32_t>(dictionary + 0x18u);
    if (count > 100000u)
        return false;
    if (count == 0u)
        return true;
    const auto entries = read<uintptr_t>(dictionary + 0x10u);
    const auto key_offset = read<uint8_t>(dictionary + 0x29u);
    if (!readable(entries, 0x28u))
        return false;
    const auto stride = read<uint32_t>(entries + 0x10u);
    if (key_offset < 8u || key_offset + 4u > stride || stride > 64u ||
        !readable(entries + 0x28u, static_cast<size_t>(stride) * count))
        return false;
    out.reserve(std::min<uint32_t>(count, 4096u));
    for (uint32_t i = 0; i < count; ++i) {
        const auto entry = entries + 0x28u + static_cast<uintptr_t>(stride) * i;
        if (read<int32_t>(entry) >= 0) {
            const auto node = read<uint32_t>(entry + key_offset);
            if (node != 0u)
                out.push_back(node);
        }
    }
    return true;
}

struct RuntimeTypes {
    uintptr_t controller;
    uintptr_t runner;
    uintptr_t api;
    uintptr_t store;
    uintptr_t service;
    uintptr_t content_store;
    uintptr_t context;
    uintptr_t provider;
    uintptr_t binder;
    uintptr_t executor;
    uintptr_t descriptor;
    uintptr_t deferred;
    uintptr_t behaviour;
};

bool valid_controller(uintptr_t object, const RuntimeTypes& types)
{
    return has_type(object, types.controller) && readable(object, 57u) &&
           has_type(read<uintptr_t>(object + 8u), types.api) &&
           has_type(read<uintptr_t>(object + 16u), types.runner) &&
           has_type(read<uintptr_t>(object + 32u), types.store);
}

bool valid_controller_context(uintptr_t object, const RuntimeTypes& types,
                              uintptr_t& out_runner, uintptr_t& out_context)
{
    if (!valid_controller(object, types))
        return false;
    const auto runner = read<uintptr_t>(object + 16u);
    if (!readable(runner, 0x21u))
        return false;
    const auto context = read<uintptr_t>(runner + 8u);
    if (!has_type(context, types.context) || !readable(context, 0x28u) ||
        !has_type(read<uintptr_t>(context + 0x10u), types.provider))
        return false;
    out_runner = runner;
    out_context = context;
    return true;
}

struct HeapObjects {
    uintptr_t controller = 0;
    bool duplicate = false;
    uintptr_t any_controller = 0;
    uint32_t any_controller_nodes = 0;
    bool any_controller_ticking = false;
    size_t story_controller_count = 0;
    bool store_ready = false;
    uintptr_t binders[32]{};
    size_t binder_count = 0;
    bool binders_overflow = false;
};

void record_binder(HeapObjects& found, uintptr_t object)
{
    for (size_t i = 0; i < found.binder_count; ++i) {
        if (found.binders[i] == object)
            return;
    }
    if (found.binder_count < std::size(found.binders)) {
        found.binders[found.binder_count++] = object;
    } else {
        found.binders_overflow = true;
    }
}

void scan_heap(uintptr_t start, uintptr_t& budget, const RuntimeTypes& types, HeapObjects& found)
{
    if (!start || !types.controller)
        return;
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    MEMORY_BASIC_INFORMATION initial{};
    if (!VirtualQuery(reinterpret_cast<const void*>(start), &initial, sizeof(initial)))
#else
    StoryRegion initial{};
    if (!story_region(start, initial))
#endif
        return;
    for (auto at = reinterpret_cast<uintptr_t>(initial.AllocationBase); budget != 0;) {
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
        MEMORY_BASIC_INFORMATION region{};
        if (!VirtualQuery(reinterpret_cast<const void*>(at), &region, sizeof(region)) ||
#else
        StoryRegion region{};
        if (!story_region(at, region) ||
#endif
            region.AllocationBase != initial.AllocationBase)
            return;
        const auto region_end = reinterpret_cast<uintptr_t>(region.BaseAddress) + region.RegionSize;
        if (region.State == MEM_COMMIT && !(region.Protect & PAGE_GUARD) &&
            (region.Protect & (PAGE_READWRITE | PAGE_EXECUTE_READWRITE))) {
            const auto size = std::min(region_end - at, budget);
            budget -= size;
            const auto limit = at + size;
            for (auto object = at; object + 8u <= limit; object += 8u) {
                const auto type = read<uintptr_t>(object) & header_mask;
                if (type == types.controller) {
                    uintptr_t runner = 0;
                    uintptr_t context = 0;
                    if (!valid_controller_context(object, types, runner, context))
                        continue;
                    ++found.story_controller_count;
                    const bool ticking = read<uint8_t>(runner + 0x20u) != 0u;
                    const uint32_t nodes = dictionary_live_count(read<uintptr_t>(context + 0x18u));
                    if (!found.any_controller ||
                        (ticking && !found.any_controller_ticking) ||
                        (ticking == found.any_controller_ticking && nodes > found.any_controller_nodes)) {
                        found.any_controller = object;
                        found.any_controller_nodes = nodes;
                        found.any_controller_ticking = ticking;
                    }
                    if (!ticking)
                        continue;
                    found.duplicate |= found.controller != 0 && found.controller != object;
                    found.controller = object;
                } else if (types.binder && type == types.binder) {
                    record_binder(found, object);
                } else if (type == types.service && object + 69u <= limit &&
                           read<uint8_t>(object + 68u) == 0) {
                    const auto store = read<uintptr_t>(object + 24u);
                    found.store_ready |= has_type(store, types.content_store) &&
                                         readable(store, 37u) && read<uint8_t>(store + 36u) != 0;
                }
            }
        }
        at = region_end;
    }
}

void log_warn_fmt(StoryFlow::Log log, const char* text) noexcept
{
    if (log && text)
        log(true, text);
}

void log_info_fmt(StoryFlow::Log log, const char* text) noexcept
{
    if (log && text)
        log(false, text);
}

struct VmFunction {
    uint32_t offset;
    uint32_t padding;
    uintptr_t program;
};

using ScriptCall = void (VISE_GAME_CALL *)(uintptr_t, VmFunction*, uint32_t, const uint64_t*, uint64_t*, uint32_t);
using NewObject = void (VISE_GAME_CALL *)(uintptr_t*, uintptr_t);

struct VmCall {
    uintptr_t image;
    uintptr_t thread;
    bool entered = false;
    bool failed = false;

    bool call(uintptr_t program, uint32_t offset, std::initializer_list<uint64_t> args,
              uint64_t* result = nullptr)
    {
        if (offset >= read<uint32_t>(program + 0xF8u))
            return false;
        VmFunction function{offset, 0, program};
        uint64_t ignored = 0;
        const auto state = reinterpret_cast<volatile uint8_t*>(thread + 0x10u);
        const uint8_t before = *state;
        entered = true;
        *state = 1u;
        reinterpret_cast<ScriptCall>(image + script_call_rva)(
            thread, &function, static_cast<uint32_t>(args.size()), args.begin(),
            result ? result : &ignored, result ? 1u : 0u);
        failed = *state != 2u;
        *state = before;
        return !failed;
    }
};
#endif

} // namespace

#if defined(_WIN32) || defined(__linux__)
struct StoryFlow::Tick {
    StoryFlow& flow;
    uintptr_t thread;
    VmCall vm;
    uint32_t allocator_slot;
    uint8_t original_vm_state = 0;
    bool rejected_non_story = false;
    std::vector<uint32_t> active_nodes{};
};

struct StoryFlow::ToggleCall {
    StoryFlow& flow;
    uintptr_t thread;
    VmCall vm;
    uint8_t original_vm_state = 0;
    bool desired = false;
    bool succeeded = false;
    std::vector<uint32_t> active_nodes{};
};
#endif

void StoryFlow::resolve(void* user)
{
    auto& flow = *static_cast<StoryFlow*>(user);
#if defined(__linux__) || defined(PENGVIN_NATIVE)
    // PengVIn port: PengVIn's script hook may have written its jump over the script call's first
    // bytes, so the code is matched and its displacements decoded from the title's own bytes.
    const auto found = story_code_globals(flow.image_, &story_title_code, &readable);
    if (found.mission_flag)
        flow.mission_flag_ = found.mission_flag;
    if (found.young_heap && found.old_heap) {
        flow.young_heap_ = found.young_heap;
        flow.old_heap_ = found.old_heap;
    }
#elif defined(_WIN32)
    const auto resolve_rip = [&](uintptr_t address, std::size_t operand) {
        return address + operand + sizeof(int32_t) + read<int32_t>(address + operand);
    };
    const auto setter = flow.image_ + flag_setter_rva;
    if (mission_setter_matches(reinterpret_cast<const uint8_t*>(setter))) {
        const auto cmp = resolve_rip(setter, 2u);
        if (cmp == resolve_rip(setter, 10u) && readable(cmp, 1u))
            flow.mission_flag_ = cmp;
    }
    const auto* vm = reinterpret_cast<const uint8_t*>(flow.image_ + script_call_rva);
    const auto* allocator = reinterpret_cast<const uint8_t*>(flow.image_ + new_object_rva);
    const auto gc = flow.image_ + new_object_rva + gc_check_offset;
    if (vm_call_matches(vm) && allocator_matches(allocator) &&
        gc_check_matches(reinterpret_cast<const uint8_t*>(gc))) {
        const auto young = resolve_rip(gc, 3u);
        const auto old = resolve_rip(gc, 39u);
        if (young == flow.image_ + young_heap_rva && old == flow.image_ + old_heap_rva &&
            readable(young, sizeof(uintptr_t)) && readable(old, sizeof(uintptr_t))) {
            flow.young_heap_ = young;
            flow.old_heap_ = old;
        }
    }
#else
    (void)flow;
#endif
}

void StoryFlow::install(uintptr_t image, NativeRegistry& natives, bool script_dispatch, Log log)
{
    image_ = image;
    natives_ = &natives;
    log_ = log;
    const bool resolved = !invoke_guarded(resolve, this).faulted;
    if (!resolved)
        mission_flag_ = 0;
    if (script_dispatch && resolved && young_heap_ && old_heap_)
        scripts_.install(image, natives, reinterpret_cast<StoryScriptLauncher::NewObject>(
            image + story_flow_layout::new_object_rva));
    jump_supported_ = script_dispatch && mission_flag_ && young_heap_ && old_heap_ && resolved;

    const auto offer = [&](uint64_t hash, NativeHandler handler, const char* name,
                           const char* reason) {
        const bool registered = natives.register_native(hash, handler, this, name) == VISE_OK;
        if (log_) {
            const auto message = std::string(name) + (registered && !reason ? " ready" :
                std::string(" unavailable (") + (registered ? reason : "registration failed") + ")");
            log_(!registered || reason, message.c_str());
        }
    };
    const char* jump_reason = jump_supported_ ? nullptr :
        !script_dispatch ? "script-thread hook not installed" : "story VM or mission flag did not resolve";
    offer(story::mission_active_hash, active_native, "VISE::_IS_MISSION_ACTIVE",
          mission_flag_ ? nullptr : "mission flag did not resolve");
    offer(story::flow_run_hash, run_native, "VISE::_FLOW_RUN", jump_reason);
    offer(story::flow_status_hash, status_native, "VISE::_FLOW_STATUS", jump_reason);
    offer(story::save_write_count_hash, save_writes_native, "VISE::_STORY_SAVE_WRITE_COUNT",
          save_blob_installed() ? nullptr : "story save tracking is inactive");
    offer(story::flow_is_running_hash, is_running_native, "VISE::_FLOW_IS_RUNNING", jump_reason);
    offer(story::flow_active_count_hash, active_count_native, "VISE::_FLOW_ACTIVE_COUNT", jump_reason);
    offer(story::flow_active_node_hash, active_node_native, "VISE::_FLOW_ACTIVE_NODE", jump_reason);
    offer(story::flow_refresh_hash, refresh_native, "VISE::_FLOW_REFRESH", jump_reason);
    offer(story::flow_pass_node_hash, pass_node_native, "VISE::_FLOW_PASS_NODE", jump_reason);
}

bool StoryFlow::read_mission_flag(bool& active) noexcept
{
    struct Probe { uintptr_t flag; bool active; } probe{mission_flag_, false};
    if (!mission_flag_ || invoke_guarded([](void* user) {
            auto& data = *static_cast<Probe*>(user);
            data.active = *reinterpret_cast<const volatile uint8_t*>(data.flag) != 0u;
        }, &probe).faulted)
        return false;
    active = probe.active;
    return true;
}

bool StoryFlow::update_mission_flag(Clock::time_point now, bool& active) noexcept
{
    if (!read_mission_flag(active))
        return false;
    if (mission_was_active_ && !active)
        cooldown_until_ = now + teardown;
    mission_was_active_ = active;
    return true;
}

void StoryFlow::sample_mission_flag() noexcept
{
    scripts_.expire();
    if (!mission_flag_)
        return;
    std::unique_lock lock(mutex_, std::try_to_lock);
    if (!lock.owns_lock())
        return;
    bool active = false;
    (void)update_mission_flag(Clock::now(), active);
}

void StoryFlow::update_pending() noexcept
{
    pending_.store(op_ != Op::none || refresh_requested_, std::memory_order_release);
}

void StoryFlow::schedule_auto_refresh(Clock::time_point now) noexcept
{
    if (!jump_supported_ || vm_faulted_ || op_ != Op::none)
        return;
    if (!refresh_requested_ && (!snapshot_valid_ || now >= snapshot_next_auto_refresh_)) {
        refresh_requested_ = true;
        refresh_deadline_ = now + request_timeout;
        next_poll_ = {};
        update_pending();
    }
}

void StoryFlow::clear_jump_tracking() noexcept
{
#if defined(_WIN32) || defined(__linux__)
    jump_task_ = 0;
    jump_initial_context_ = 0;
    jump_initial_active_count_ = 0;
    jump_polls_ = 0;
    jump_saw_busy_ = false;
    jump_started_at_ = {};
#endif
}

void StoryFlow::finish(FlowStatus result) noexcept
{
    status_ = result;
    op_ = Op::none;
    // Teardown cooldown is for a jump or pass that actually completed. A blocked,
    // unavailable, or faulted attempt must not lock the next request for 30s.
    if (result == FlowStatus::completed)
        cooldown_until_ = Clock::now() + teardown;
    controller_ = 0;
    clear_jump_tracking();
    update_pending();
}

void StoryFlow::expire_request(Clock::time_point now) noexcept
{
    if (op_ != Op::none && now >= deadline_) {
        if (log_ && waiting_for_)
            log_(true, waiting_for_);
        finish(FlowStatus::unavailable);
    }
    if (refresh_requested_ && op_ == Op::none && now >= refresh_deadline_) {
        refresh_requested_ = false;
        update_pending();
    }
}

vise_status_t VISE_CALL StoryFlow::run_native(void* user, NativeCallContext& ctx) noexcept
{
    if (ctx.arg_count != 1 || ctx.arg_u64(0) > UINT32_MAX)
        return VISE_ERR_INVALID_ARG;
    const auto node = static_cast<uint32_t>(ctx.arg_u64(0));
    if (!story::find(node))
        return VISE_ERR_NOT_FOUND;

    auto& flow = *static_cast<StoryFlow*>(user);
    std::unique_lock lock(flow.mutex_, std::try_to_lock);
    if (!lock.owns_lock())
        return VISE_ERR_UNAVAILABLE;
    const auto now = Clock::now();
    flow.expire_request(now);
    bool active = false;
    if (!flow.jump_supported_ || flow.vm_faulted_ || !flow.update_mission_flag(now, active))
        return VISE_ERR_UNAVAILABLE;
    if (active || now < flow.cooldown_until_ || flow.op_ != Op::none) {
        ctx.set_return_i32(0);
        return VISE_OK;
    }
    flow.op_ = Op::jump;
    flow.node_ = node;
    flow.pass_code_ = 0;
    flow.status_ = FlowStatus::queued;
    flow.deadline_ = now + request_timeout;
    flow.next_poll_ = {};
    flow.clear_jump_tracking();
    flow.waiting_for_ = "Story Flow: no story interpreter visit before deadline";
    flow.update_pending();
    ctx.set_return_i32(1);
    return VISE_OK;
}

vise_status_t VISE_CALL StoryFlow::active_native(void* user, NativeCallContext& ctx) noexcept
{
    if (ctx.arg_count != 0)
        return VISE_ERR_INVALID_ARG;
    auto& flow = *static_cast<StoryFlow*>(user);
    std::unique_lock lock(flow.mutex_, std::try_to_lock);
    bool active = false;
    if (!lock.owns_lock() || !flow.update_mission_flag(Clock::now(), active))
        return VISE_ERR_UNAVAILABLE;
    ctx.set_return_i32(active || flow.status_ == FlowStatus::running ? 1 : 0);
    return VISE_OK;
}

vise_status_t VISE_CALL StoryFlow::status_native(void* user, NativeCallContext& ctx) noexcept
{
    if (ctx.arg_count != 0)
        return VISE_ERR_INVALID_ARG;
    auto& flow = *static_cast<StoryFlow*>(user);
    std::unique_lock lock(flow.mutex_, std::try_to_lock);
    if (!lock.owns_lock() || !flow.jump_supported_)
        return VISE_ERR_UNAVAILABLE;
    flow.expire_request(Clock::now());
    ctx.set_return_u64(flow.node_);
    ctx.set_return_i32(static_cast<int32_t>(flow.status_), 1);
    return VISE_OK;
}

vise_status_t VISE_CALL StoryFlow::save_writes_native(void*, NativeCallContext& ctx) noexcept
{
    if (ctx.arg_count != 0)
        return VISE_ERR_INVALID_ARG;
    if (!save_blob_installed())
        return VISE_ERR_UNAVAILABLE;
    ctx.set_return_u64(save_blob_story_write_count());
    return VISE_OK;
}

vise_status_t VISE_CALL StoryFlow::is_running_native(void* user, NativeCallContext& ctx) noexcept
{
    if (ctx.arg_count != 0)
        return VISE_ERR_INVALID_ARG;
    auto& flow = *static_cast<StoryFlow*>(user);
    std::unique_lock lock(flow.mutex_, std::try_to_lock);
    if (!lock.owns_lock() || !flow.jump_supported_)
        return VISE_ERR_UNAVAILABLE;
    const auto now = Clock::now();
    flow.expire_request(now);
    flow.schedule_auto_refresh(now);
    ctx.set_return_i32(flow.flow_running_ ? 1 : 0);
    return VISE_OK;
}

vise_status_t VISE_CALL StoryFlow::active_count_native(void* user, NativeCallContext& ctx) noexcept
{
    if (ctx.arg_count != 0)
        return VISE_ERR_INVALID_ARG;
    auto& flow = *static_cast<StoryFlow*>(user);
    std::unique_lock lock(flow.mutex_, std::try_to_lock);
    if (!lock.owns_lock() || !flow.jump_supported_)
        return VISE_ERR_UNAVAILABLE;
    const auto now = Clock::now();
    flow.expire_request(now);
    flow.schedule_auto_refresh(now);
    ctx.set_return_u64(static_cast<uint32_t>(flow.active_nodes_.size()));
    return VISE_OK;
}

vise_status_t VISE_CALL StoryFlow::active_node_native(void* user, NativeCallContext& ctx) noexcept
{
    if (ctx.arg_count != 1 || ctx.arg_u64(0) > UINT32_MAX)
        return VISE_ERR_INVALID_ARG;
    auto& flow = *static_cast<StoryFlow*>(user);
    std::unique_lock lock(flow.mutex_, std::try_to_lock);
    if (!lock.owns_lock() || !flow.jump_supported_)
        return VISE_ERR_UNAVAILABLE;
    const auto index = static_cast<uint32_t>(ctx.arg_u64(0));
    ctx.set_return_u64(index < flow.active_nodes_.size() ? flow.active_nodes_[index] : 0u);
    return VISE_OK;
}

vise_status_t VISE_CALL StoryFlow::refresh_native(void* user, NativeCallContext& ctx) noexcept
{
    if (ctx.arg_count != 0)
        return VISE_ERR_INVALID_ARG;
    auto& flow = *static_cast<StoryFlow*>(user);
    std::unique_lock lock(flow.mutex_, std::try_to_lock);
    if (!lock.owns_lock() || !flow.jump_supported_ || flow.vm_faulted_)
        return VISE_ERR_UNAVAILABLE;
    const auto now = Clock::now();
    flow.expire_request(now);
    flow.refresh_requested_ = true;
    flow.refresh_deadline_ = now + request_timeout;
    if (flow.op_ == Op::none)
        flow.next_poll_ = {};
    flow.update_pending();
    ctx.set_return_i32(1);
    return VISE_OK;
}

vise_status_t VISE_CALL StoryFlow::pass_node_native(void* user, NativeCallContext& ctx) noexcept
{
    if (ctx.arg_count != 2 || ctx.arg_u64(0) > UINT32_MAX ||
        ctx.arg_u64(1) > static_cast<uint64_t>(story::kMaxPassCode))
        return VISE_ERR_INVALID_ARG;
    const auto node = static_cast<uint32_t>(ctx.arg_u64(0));
    const auto code = static_cast<int32_t>(ctx.arg_u64(1));
    if (node == 0u)
        return VISE_ERR_INVALID_ARG;

    auto& flow = *static_cast<StoryFlow*>(user);
    std::unique_lock lock(flow.mutex_, std::try_to_lock);
    if (!lock.owns_lock())
        return VISE_ERR_UNAVAILABLE;
    const auto now = Clock::now();
    flow.expire_request(now);
    bool active = false;
    if (!flow.jump_supported_ || flow.vm_faulted_ || !flow.update_mission_flag(now, active))
        return VISE_ERR_UNAVAILABLE;
    if (flow.op_ != Op::none) {
        ctx.set_return_i32(0);
        return VISE_OK;
    }
    if (active) {
        if (flow.log_) {
            flow.log_(true, "Story Flow pass blocked (preflight): mission is active "
                            "(runner is paused while a mission script is running)");
        }
        ctx.set_return_i32(0);
        return VISE_OK;
    }
    flow.op_ = Op::pass;
    flow.node_ = node;
    flow.pass_code_ = code;
    flow.status_ = FlowStatus::queued;
    flow.deadline_ = now + request_timeout;
    flow.next_poll_ = {};
    flow.waiting_for_ = "Story Flow pass: no story interpreter visit before deadline";
    flow.update_pending();
    ctx.set_return_i32(1);
    return VISE_OK;
}

void StoryFlow::tick(uintptr_t thread, uint32_t allocator_slot) noexcept
{
    (void)tick_probe(thread, allocator_slot);
}

bool StoryFlow::tick_probe(uintptr_t thread, uint32_t allocator_slot) noexcept
{
#if defined(_WIN32) || defined(__linux__)
    if (!pending() || !thread)
        return false;
    std::unique_lock lock(mutex_, std::try_to_lock);
    if (!lock.owns_lock())
        return false;
    const auto now = Clock::now();
    expire_request(now);
    scripts_.expire();
    if (!scripts_.pending() && (!pending_.load(std::memory_order_relaxed) || now < next_poll_))
        return false;

    Tick call{*this, thread, {image_, thread, false, false}, allocator_slot, 0, false, {}};
    const auto report = invoke_guarded(run_on_story_thread, &call);
    if (report.faulted || call.vm.failed) {
        if (call.vm.entered) {
            (void)invoke_guarded([](void* user) {
                auto& tick = *static_cast<Tick*>(user);
                *reinterpret_cast<volatile uint8_t*>(tick.thread + 0x10u) = tick.original_vm_state;
            }, &call);
        }
        if (call.vm.entered)
            vm_faulted_ = true;
        if (log_)
            log_(true, call.vm.entered ? "Story Flow: VM call did not complete" :
                                       "Story Flow: fault while probing the script context");
        cached_controller_ = 0;
        refresh_requested_ = false;
        if (op_ != Op::none) {
            finish(FlowStatus::faulted);
        } else {
            update_pending();
        }
        return false;
    }
    return call.rejected_non_story;
#else
    (void)thread;
    (void)allocator_slot;
    return false;
#endif
}

void StoryFlow::run_on_story_thread(void* user)
{
#if defined(_WIN32) || defined(__linux__)
    auto& tick = *static_cast<Tick*>(user);
    auto& flow = tick.flow;
    if (!readable(tick.thread, 0x98u) || read<uint8_t>(tick.thread + 0x10u) != 1u)
        return;
    const auto root = read<uintptr_t>(tick.thread + 0x20u);
    const auto story = imported(root, story_program);
    const auto shared = imported(root, shared_program);
    if (!story || !shared || !imported(root, story_modes)) {
        tick.rejected_non_story = true;
        return;
    }

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    const auto slots = static_cast<uintptr_t>(__readgsqword(0x58));
    const auto block = [&](uint32_t slot) -> uintptr_t {
        const auto address = slots + slot * sizeof(uintptr_t);
        if (!readable(address, sizeof(uintptr_t)))
            return 0;
        const auto candidate = read<uintptr_t>(address);
        return readable(candidate + 0x1470u, 16u) &&
               read<uintptr_t>(candidate + 0x1478u) == tick.thread ? candidate : 0;
    };
    const auto tls = find_story_tls(read<uint32_t>(flow.image_ + tls_index_rva), block);
#else
    const auto candidate = story_tls_block();
    const auto tls = (candidate != 0u && readable(candidate + 0x1470u, 16u) &&
                      read<uintptr_t>(candidate + 0x1478u) == tick.thread)
                         ? candidate
                         : 0u;
#endif
    if (!tls) {
        flow.waiting_for_ = "Story Flow: story interpreter visited without its VM TLS block";
        return;
    }
    // A launch consumes this visit. Do not interleave it with a flow VM call.
    if (flow.scripts_.pending()) {
        // AllocObject uses slot zero unless the runner redirected title TLS.
        // A matching context in some other slot alone cannot establish its heap.
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
        const bool allocator_tls_matches = block(tick.allocator_slot) == tls;
#else
        // On PengVIn, story_tls_block() returns the title's single TLS block directly.
        const bool allocator_tls_matches = true;
#endif
        if (!flow.vm_faulted_ && flow.op_ == Op::none && allocator_tls_matches)
            flow.scripts_.tick(tick.thread, tls);
        if (flow.op_ == Op::none)
            return;
    }
    const auto now = Clock::now();
    if (!flow.pending_.load(std::memory_order_relaxed) || now < flow.next_poll_)
        return;
    flow.next_poll_ = now + 100ms;
    tick.original_vm_state = read<uint8_t>(tick.thread + 0x10u);

    uintptr_t behaviour_rec = type_record(story, behaviour_type_index);
    if (behaviour_rec && read<uint64_t>(behaviour_rec + 0x10u) != behaviour_type_hash)
        behaviour_rec = 0;

    const RuntimeTypes types{
        type_record(shared, 17881),
        type_record(shared, 15749),
        type_record(shared, 3830),
        type_record(story, 3869),
        type_record(shared, 7817),
        type_record(shared, 11823),
        type_record(shared, 19552),
        type_record(shared, 14843),
        type_record(shared, binder_type_index),
        type_record(shared, executor_type_index),
        type_record(shared, descriptor_type_index),
        type_record(shared, deferred_type_index),
        behaviour_rec,
    };

    const auto update_snapshot_from = [&](uintptr_t controller, uintptr_t runner, uintptr_t context,
                                          bool query_vm) {
        flow.cached_controller_ = controller;
        if (dictionary_collect_nodes(read<uintptr_t>(context + 0x18u), tick.active_nodes))
            flow.active_nodes_ = tick.active_nodes;
        const bool ticking = readable(runner, 0x21u) && read<uint8_t>(runner + 0x20u) != 0u;
        if (query_vm && !flow.vm_faulted_ && read<uint32_t>(shared + 0xF8u) > is_running) {
            uint64_t running = 0;
            if (!tick.vm.call(shared, is_running, {controller}, &running))
                return false;
            flow.flow_running_ = vm_bool(running);
        } else {
            flow.flow_running_ = ticking;
        }
        flow.snapshot_valid_ = true;
        flow.snapshot_next_auto_refresh_ = now + auto_refresh_interval;
        return true;
    };

    // 1. Background snapshot refresh (when no mutating flow op is active).
    if (flow.op_ == Op::none) {
        if (!flow.refresh_requested_)
            return;
        uintptr_t controller = flow.cached_controller_;
        uintptr_t runner = 0;
        uintptr_t context = 0;
        if (!valid_controller_context(controller, types, runner, context)) {
            controller = 0;
            const auto young = read<uintptr_t>(flow.young_heap_);
            const auto old = read<uintptr_t>(flow.old_heap_);
            HeapObjects objects{};
            uintptr_t budget = 1u << 30;
            scan_heap(old, budget, types, objects);
            if (young != old)
                scan_heap(young, budget, types, objects);
            if (objects.any_controller &&
                valid_controller_context(objects.any_controller, types, runner, context)) {
                controller = objects.any_controller;
            }
        }
        if (controller) {
            if (!update_snapshot_from(controller, runner, context, true))
                return;
        } else {
            flow.cached_controller_ = 0;
            flow.flow_running_ = false;
            flow.active_nodes_.clear();
            flow.snapshot_valid_ = true;
            flow.snapshot_next_auto_refresh_ = now + auto_refresh_interval;
        }
        flow.refresh_requested_ = false;
        flow.update_pending();
        return;
    }

    // 2. Pass an active content node (1.0.2.1 binder -> executor -> behaviour -> 0x14823C).
    if (flow.op_ == Op::pass) {
        bool active = false;
        NativeCallContext saving{};
        const auto save_status = flow.natives_->invoke(natives::MISC::_IS_SAVE_IN_PROGRESS, saving);
        const char* block_reason = nullptr;
        if (!flow.update_mission_flag(now, active)) {
            block_reason = "mission flag is unreadable";
        } else if (active) {
            block_reason = "mission is active (runner is paused during active mission)";
        } else if (save_status == VISE_OK && saving.returns[0] != 0) {
            block_reason = "save is in progress";
        }
        if (block_reason) {
            char msg[192]{};
            std::snprintf(msg, sizeof(msg), "Story Flow pass blocked (preflight): %s", block_reason);
            log_warn_fmt(flow.log_, msg);
            flow.finish(FlowStatus::blocked);
            return;
        }
        if (!types.binder || !types.executor || !types.descriptor ||
            !types.deferred || !types.behaviour) {
            flow.waiting_for_ = "Story Flow pass: required story VM types did not resolve";
            return;
        }
        const auto young = read<uintptr_t>(flow.young_heap_);
        const auto old = read<uintptr_t>(flow.old_heap_);
        HeapObjects objects{};
        uintptr_t budget = 1u << 30;
        scan_heap(old, budget, types, objects);
        if (young != old)
            scan_heap(young, budget, types, objects);

        if (objects.story_controller_count == 0u) {
            flow.waiting_for_ = "Story Flow pass: no active story controller found in script heaps";
            return;
        }
        if (objects.duplicate) {
            log_warn_fmt(flow.log_, "Story Flow pass blocked (controller): multiple active story controllers found");
            flow.finish(FlowStatus::blocked);
            return;
        }
        if (!objects.controller) {
            if (objects.any_controller) {
                uintptr_t r = 0, c = 0;
                if (valid_controller_context(objects.any_controller, types, r, c))
                    (void)update_snapshot_from(objects.any_controller, r, c, false);
            }
            log_warn_fmt(flow.log_, "Story Flow pass blocked (controller): story runner is paused "
                                    "(mission in progress or flow stopped)");
            flow.finish(FlowStatus::blocked);
            return;
        }

        const auto controller = objects.controller;
        uintptr_t runner = 0;
        uintptr_t context = 0;
        if (!valid_controller_context(controller, types, runner, context)) {
            flow.waiting_for_ = "Story Flow pass: story controller context did not validate";
            return;
        }
        (void)update_snapshot_from(controller, runner, context, false);

        if (read<uint8_t>(controller + 56u) != 0u) {
            log_warn_fmt(flow.log_, "Story Flow pass blocked (controller): flow controller is busy with an active jump");
            flow.finish(FlowStatus::blocked);
            return;
        }
        if (!dictionary_has_node(read<uintptr_t>(context + 0x18u), flow.node_)) {
            char msg[160]{};
            std::snprintf(msg, sizeof(msg), "Story Flow pass blocked: node 0x%08X is not active", flow.node_);
            log_warn_fmt(flow.log_, msg);
            flow.finish(FlowStatus::blocked);
            return;
        }
        if (objects.binders_overflow) {
            log_warn_fmt(flow.log_, "Story Flow pass blocked: too many binder objects in script heaps");
            flow.finish(FlowStatus::blocked);
            return;
        }
        uintptr_t exec = 0;
        size_t matched_binders = 0;
        for (size_t i = 0; i < objects.binder_count; ++i) {
            const auto b = objects.binders[i];
            if (!readable(b, 0x18u) || read<uintptr_t>(b + 8u) != runner)
                continue;
            const auto candidate_exec = read<uintptr_t>(b + 16u);
            if (has_type(candidate_exec, types.executor)) {
                exec = candidate_exec;
                ++matched_binders;
            }
        }
        if (matched_binders != 1u || !readable(exec, 0x30u)) {
            char msg[160]{};
            std::snprintf(msg, sizeof(msg),
                          "Story Flow pass blocked: expected 1 binder for story runner, found %zu",
                          matched_binders);
            log_warn_fmt(flow.log_, msg);
            flow.finish(FlowStatus::blocked);
            return;
        }

        const auto beh_dict = read<uintptr_t>(exec + 0x28u);
        if (!dictionary_header_ok(beh_dict)) {
            log_warn_fmt(flow.log_, "Story Flow pass blocked: executor behaviour dictionary is invalid");
            flow.finish(FlowStatus::blocked);
            return;
        }
        const auto dict_entries = read<uintptr_t>(beh_dict + 0x10u);
        const auto dict_count = read<int32_t>(beh_dict + 0x18u);
        const auto key_off = read<uint8_t>(beh_dict + 0x29u);
        const auto val_off = read<uint16_t>(beh_dict + 0x2Cu);
        if (dict_count <= 0 || dict_count > 100000 || !readable(dict_entries, 0x28u)) {
            log_warn_fmt(flow.log_, "Story Flow pass blocked: executor behaviour dictionary has no readable entries");
            flow.finish(FlowStatus::blocked);
            return;
        }
        const auto stride = read<uint32_t>(dict_entries + 0x10u);
        if (stride > 128u || key_off < 8u || val_off < key_off + 4u ||
            static_cast<uint32_t>(val_off) + 16u > stride ||
            !readable(dict_entries + 0x28u, static_cast<size_t>(stride) * static_cast<size_t>(dict_count))) {
            log_warn_fmt(flow.log_, "Story Flow pass blocked: executor behaviour dictionary layout mismatch");
            flow.finish(FlowStatus::blocked);
            return;
        }

        uintptr_t beh = 0;
        bool descriptor_mismatch = false;
        for (int32_t i = 0; i < dict_count; ++i) {
            const auto entry = dict_entries + 0x28u + static_cast<uintptr_t>(stride) * static_cast<size_t>(i);
            if (read<int32_t>(entry) < 0 || read<uint32_t>(entry + key_off) != flow.node_)
                continue;
            const auto desc = read<uintptr_t>(entry + val_off);
            if (!has_type(desc, types.descriptor) || !readable(desc, 0x0Cu) ||
                read<uint32_t>(desc + 8u) != flow.node_) {
                descriptor_mismatch = true;
                break;
            }
            beh = read<uintptr_t>(entry + val_off + 8u);
            break;
        }
        if (descriptor_mismatch || !beh) {
            char msg[160]{};
            std::snprintf(msg, sizeof(msg),
                          descriptor_mismatch
                              ? "Story Flow pass blocked: executor descriptor mismatch for node 0x%08X"
                              : "Story Flow pass blocked: executor has no behaviour for node 0x%08X",
                          flow.node_);
            log_warn_fmt(flow.log_, msg);
            flow.finish(FlowStatus::blocked);
            return;
        }
        if (!has_type(beh, types.behaviour) || !readable(beh, 0x80u)) {
            char msg[160]{};
            std::snprintf(msg, sizeof(msg),
                          "Story Flow pass blocked: node 0x%08X is not a content behaviour (17CA1D94:T4883)",
                          flow.node_);
            log_warn_fmt(flow.log_, msg);
            flow.finish(FlowStatus::blocked);
            return;
        }

        const auto beh_data = read<uintptr_t>(beh + 0x70u);
        const ContentTypeInfo* matched_ct = nullptr;
        for (const auto& ct : content_types) {
            if (has_type(beh_data, type_record(story, ct.type_index))) {
                matched_ct = &ct;
                break;
            }
        }
        if (!matched_ct) {
            char msg[160]{};
            std::snprintf(msg, sizeof(msg),
                          "Story Flow pass blocked: content node 0x%08X data type does not accept a result code",
                          flow.node_);
            log_warn_fmt(flow.log_, msg);
            flow.finish(FlowStatus::blocked);
            return;
        }
        if (flow.pass_code_ < 0 || flow.pass_code_ > matched_ct->max_code) {
            char msg[192]{};
            std::snprintf(msg, sizeof(msg),
                          "Story Flow pass blocked: result code %d exceeds max %d for node 0x%08X (type 0x%08X)",
                          flow.pass_code_, matched_ct->max_code, flow.node_, matched_ct->node_type);
            log_warn_fmt(flow.log_, msg);
            flow.finish(FlowStatus::blocked);
            return;
        }

        const bool waiting = read<uint32_t>(beh + 0x08u) == flow.node_ &&
                             read<uint32_t>(beh + 0x78u) == 0u &&
                             read<uint8_t>(beh + 0x7Eu) == 1u &&
                             (read<uint64_t>(beh + 0x58u) | read<uint64_t>(beh + 0x60u)) != 0ull;
        if (!waiting) {
            char msg[160]{};
            std::snprintf(msg, sizeof(msg),
                          "Story Flow pass blocked: behaviour for node 0x%08X is not waiting for a result",
                          flow.node_);
            log_warn_fmt(flow.log_, msg);
            flow.finish(FlowStatus::blocked);
            return;
        }

        const auto deferred = read<uintptr_t>(beh + 0x10u);
        if (!has_type(deferred, types.deferred) || !readable(deferred, 0x18u) ||
            read<uintptr_t>(deferred + 0x10u) == 0u) {
            char msg[160]{};
            std::snprintf(msg, sizeof(msg),
                          "Story Flow pass blocked: node 0x%08X has no subscribed Deferred sink",
                          flow.node_);
            log_warn_fmt(flow.log_, msg);
            flow.finish(FlowStatus::blocked);
            return;
        }

        if (read<uint32_t>(story + 0xF8u) <= result_handler) {
            flow.waiting_for_ = "Story Flow pass: story program lacks the expected result handler";
            return;
        }

        if (!tick.vm.call(story, result_handler,
                          {beh, static_cast<uint64_t>(flow.pass_code_), 1ull}))
            return;

        char msg[160]{};
        std::snprintf(msg, sizeof(msg),
                      "Story Flow pass: delivered result code %d to node 0x%08X",
                      flow.pass_code_, flow.node_);
        log_info_fmt(flow.log_, msg);
        flow.refresh_requested_ = true;
        flow.refresh_deadline_ = now + request_timeout;
        flow.finish(FlowStatus::completed);
        return;
    }

    // 3. Flow jump completion poll / initiation.
    if (flow.status_ == FlowStatus::running) {
        // Poll every story-thread visit. A 100ms gap can miss a fast busy pulse.
        flow.next_poll_ = {};
        if (!valid_controller(flow.controller_, types)) {
            flow.finish(FlowStatus::unavailable);
            return;
        }
        ++flow.jump_polls_;
        const uint8_t busy = read<uint8_t>(flow.controller_ + 56u);
        if (busy != 0u) {
            flow.jump_saw_busy_ = true;
            return;
        }
        uint64_t running_raw = 0;
        if (!tick.vm.call(shared, is_running, {flow.controller_}, &running_raw))
            return;
        const auto runner = read<uintptr_t>(flow.controller_ + 16u);
        uint8_t runner20 = 0;
        uintptr_t context = 0;
        uint32_t active_now = 0;
        if (readable(runner, 0x21u)) {
            runner20 = read<uint8_t>(runner + 0x20u);
            context = read<uintptr_t>(runner + 8u);
        }
        const bool context_ok = has_type(context, types.context) && readable(context, 0x28u);
        if (context_ok)
            active_now = dictionary_live_count(read<uintptr_t>(context + 0x18u));
        const bool is_flow_running = vm_bool(running_raw);
        flow.flow_running_ = is_flow_running;
        bool arrived = false;
        if (is_flow_running) {
            if (context_ok && dictionary_collect_nodes(read<uintptr_t>(context + 0x18u), tick.active_nodes)) {
                flow.active_nodes_ = tick.active_nodes;
                flow.snapshot_valid_ = true;
                flow.snapshot_next_auto_refresh_ = now + auto_refresh_interval;
            }
            arrived = context_ok &&
                (dictionary_has_node(read<uintptr_t>(context + 0x18u), flow.node_) ||
                 dictionary_has_node(read<uintptr_t>(context + 0x20u), flow.node_));
        }
        const bool grace_elapsed = now - flow.jump_started_at_ >= jump_latch_grace;
        const auto decision = story_flow_layout::evaluate_jump_completion(
            {busy != 0u, flow.jump_saw_busy_, is_flow_running, arrived, grace_elapsed});
        if (decision == story_flow_layout::JumpCompletionDecision::wait)
            return;
        const bool ctx_changed = context != flow.jump_initial_context_;
        char diag[320]{};
        const char* headline = "Story Flow jump completed:";
        if (decision == story_flow_layout::JumpCompletionDecision::restart_and_block) {
            (void)tick.vm.call(shared, start_flow, {flow.controller_});
            headline = "Story Flow blocked (completion): flow stopped after jump; restarted flow";
        } else if (decision == story_flow_layout::JumpCompletionDecision::not_arrived_block) {
            headline = "Story Flow blocked (completion): target node not present in active or finished flow sets";
        }
        std::snprintf(diag, sizeof(diag),
                      "%s node=0x%08X polls=%u saw_busy=%u busy=%u running_raw=0x%llX "
                      "runner20=%u active=%u->%u ctx_changed=%u",
                      headline, flow.node_, flow.jump_polls_,
                      flow.jump_saw_busy_ ? 1u : 0u, busy != 0u ? 1u : 0u,
                      static_cast<unsigned long long>(running_raw),
                      static_cast<unsigned>(runner20),
                      flow.jump_initial_active_count_, active_now,
                      ctx_changed ? 1u : 0u);
        if (decision == story_flow_layout::JumpCompletionDecision::completed)
            log_info_fmt(flow.log_, diag);
        else
            log_warn_fmt(flow.log_, diag);
        flow.finish(decision == story_flow_layout::JumpCompletionDecision::completed
                        ? FlowStatus::completed
                        : FlowStatus::blocked);
        return;
    }

    bool active = false;
    // PLAYER::_GET_PLAYER_CHARACTER_HASH (0x04500A90 -> 0x004B0330) expects the
    // single-player slot index 0 (PLAYER::PLAYER_ID returns a 64-bit object pointer).
    NativeCallContext player{};
    player.push_i32(0);
    NativeCallContext saving{};
    const auto player_status = flow.natives_->invoke(natives::PLAYER::_GET_PLAYER_CHARACTER_HASH, player);
    const auto save_status = flow.natives_->invoke(natives::MISC::_IS_SAVE_IN_PROGRESS, saving);
    const auto character = static_cast<uint32_t>(player.returns[0]);
    const char* block_reason = nullptr;
    char block_detail[128]{};
    if (!flow.update_mission_flag(now, active)) {
        block_reason = "mission flag is unreadable";
    } else if (active) {
        block_reason = "mission is active";
    } else if (now < flow.cooldown_until_) {
        block_reason = "mission teardown cooldown is active";
    } else if (player_status != VISE_OK) {
        std::snprintf(block_detail, sizeof(block_detail),
                      "PLAYER::_GET_PLAYER_CHARACTER_HASH failed (status=%d)",
                      static_cast<int>(player_status));
        block_reason = block_detail;
    } else if (character != jason && character != lucia) {
        std::snprintf(block_detail, sizeof(block_detail),
                      "unexpected player character hash 0x%08X (expected Jason or Lucia)", character);
        block_reason = block_detail;
    } else if (save_status == VISE_OK && saving.returns[0] != 0) {
        block_reason = "save is in progress";
    }
    if (block_reason) {
        char msg[192]{};
        std::snprintf(msg, sizeof(msg), "Story Flow blocked (preflight): %s", block_reason);
        log_warn_fmt(flow.log_, msg);
        flow.finish(FlowStatus::blocked);
        return;
    }
    const auto collections = imported(shared, collections_program);
    if (!collections || imported(root, collections_program) != collections) {
        flow.waiting_for_ = "Story Flow: collections program is not linked into the story VM";
        return;
    }
    if (read<uint32_t>(shared + 0xF8u) <= jump_flow ||
        read<uint32_t>(collections + 0xF8u) <= set_add) {
        flow.waiting_for_ = "Story Flow: the linked VM programs lack the expected flow functions";
        return;
    }
    const auto set_type = type_record(collections, 8699);
    const auto heap = read<uintptr_t>(tls + 0x1470u);
    const auto gc_count = heap + 0x3978u;
    if (!set_type || read<uint64_t>(set_type + 0x10u) != 0xCA428A12394DDACCull ||
        read<int32_t>(set_type + 0x6Cu) < 0 || !heap || !readable(gc_count, 8u)) {
        flow.waiting_for_ = "Story Flow: the VM heap or target set type is not ready";
        return;
    }

    const auto young = read<uintptr_t>(flow.young_heap_);
    const auto old = read<uintptr_t>(flow.old_heap_);
    HeapObjects objects{};
    uintptr_t budget = 1u << 30;
    scan_heap(old, budget, types, objects);
    if (young != old)
        scan_heap(young, budget, types, objects);
    if (!objects.controller || objects.duplicate) {
        flow.waiting_for_ = "Story Flow: could not identify a unique active story controller";
        return;
    }
    if (!objects.store_ready) {
        flow.waiting_for_ = "Story Flow: content store is not ready";
        return;
    }
    const auto controller = objects.controller;
    const auto runner = read<uintptr_t>(controller + 16u);
    if (!readable(runner, 0x21u) || read<uint8_t>(runner + 0x20u) == 0 ||
        read<uint8_t>(controller + 56u) != 0) {
        if (flow.log_) {
            const bool busy = read<uint8_t>(controller + 56u) != 0;
            flow.log_(true, busy ? "Story Flow blocked (controller): another flow jump is already in progress"
                                 : "Story Flow blocked (controller): story runner is not ticking");
        }
        flow.finish(FlowStatus::blocked);
        return;
    }

    // Build the target set before stopping the story. These temporary references
    // live in this call only and are discarded if the VM collector has run.
    uintptr_t set = 0;
    tick.vm.entered = true;
    reinterpret_cast<NewObject>(flow.image_ + new_object_rva)(&set, set_type);
    const auto gc_before = read<uint64_t>(gc_count);
    if (set < young || set - young >= young_heap_size || !has_type(set, set_type) || !readable(set, 32u)) {
        flow.finish(FlowStatus::unavailable);
        return;
    }
    uint64_t comparer = 0;
    uint64_t added = 0;
    if (!tick.vm.call(collections, make_comparer, {}, &comparer))
        return;
    if (!comparer || read<uint64_t>(gc_count) != gc_before || !has_type(set, set_type)) {
        flow.finish(FlowStatus::unavailable);
        return;
    }
    struct SetFields { int32_t count, used, free, version; uint64_t comparer; };
    const SetFields fields{0, 0, -1, 0, comparer};
    std::memcpy(reinterpret_cast<void*>(set + 8u), &fields, sizeof(fields));
    if (!tick.vm.call(collections, set_add, {set, flow.node_}, &added))
        return;
    if (!vm_bool(added) || read<uint64_t>(gc_count) != gc_before) {
        flow.finish(FlowStatus::unavailable);
        return;
    }

    flow.controller_ = controller;
    flow.cached_controller_ = controller;
    uint64_t running = 0;
    uint64_t task = 0;
    if (!tick.vm.call(shared, stop_flow, {controller}) ||
        !tick.vm.call(shared, is_running, {controller}, &running)) {
        if (!tick.vm.failed) {
            (void)tick.vm.call(shared, start_flow, {controller});
            flow.finish(FlowStatus::unavailable);
        }
        return;
    }
    const bool still_running = vm_bool(running);
    const bool gc_changed = read<uint64_t>(gc_count) != gc_before || !has_type(set, set_type) ||
                            read<uint64_t>(set + 24u) != comparer;
    const bool jump_refused = !still_running && !gc_changed &&
                              (!tick.vm.call(shared, jump_flow, {controller, set, 30, 0, 1}, &task) || !task);
    if (still_running || gc_changed || jump_refused) {
        if (!tick.vm.failed) {
            (void)tick.vm.call(shared, start_flow, {controller});
            if (flow.log_) {
                const char* why = still_running ? "StopFlow left story flow still running"
                                : gc_changed ? "VM GC invalidated target set before Jump"
                                             : "Jump returned no task";
                char msg[192]{};
                std::snprintf(msg, sizeof(msg), "Story Flow blocked (jump): %s (raw=0x%llX)",
                              why, static_cast<unsigned long long>(running));
                flow.log_(true, msg);
            }
            flow.finish(FlowStatus::blocked);
        }
        return;
    }
    flow.status_ = FlowStatus::running;
    flow.waiting_for_ = "Story Flow: the story controller did not finish the jump";
    flow.deadline_ = now + jump_timeout;
    flow.jump_task_ = task;
    flow.jump_started_at_ = now;
    flow.jump_polls_ = 0;
    flow.jump_initial_context_ = 0;
    flow.jump_initial_active_count_ = 0;
    const uint8_t initial_busy = read<uint8_t>(controller + 56u);
    flow.jump_saw_busy_ = initial_busy != 0u;
    uint8_t accepted_runner20 = 0;
    if (readable(runner, 0x21u)) {
        accepted_runner20 = read<uint8_t>(runner + 0x20u);
        flow.jump_initial_context_ = read<uintptr_t>(runner + 8u);
        if (has_type(flow.jump_initial_context_, types.context) &&
            readable(flow.jump_initial_context_, 0x28u)) {
            flow.jump_initial_active_count_ =
                dictionary_live_count(read<uintptr_t>(flow.jump_initial_context_ + 0x18u));
        }
    }
    flow.next_poll_ = {};
    {
        char accepted[192]{};
        std::snprintf(accepted, sizeof(accepted),
                      "Story Flow jump accepted: node=0x%08X task=0x%llX busy=%u runner20=%u active=%u",
                      flow.node_, static_cast<unsigned long long>(task),
                      static_cast<unsigned>(initial_busy),
                      static_cast<unsigned>(accepted_runner20),
                      flow.jump_initial_active_count_);
        log_info_fmt(flow.log_, accepted);
    }
#else
    (void)user;
#endif
}

bool StoryFlow::set_running_sync(uintptr_t thread, bool run) noexcept
{
#if defined(_WIN32) || defined(__linux__)
    if (!jump_supported_ || vm_faulted_ || !thread)
        return false;
    std::unique_lock lock(mutex_, std::try_to_lock);
    if (!lock.owns_lock())
        return false;
    const auto now = Clock::now();
    expire_request(now);
    if (op_ != Op::none)
        return false;

    ToggleCall call{*this, thread, {image_, thread, false, false}, 0, run, false, {}};
    const auto report = invoke_guarded(toggle_on_story_thread, &call);
    if (report.faulted || call.vm.failed) {
        if (call.vm.entered) {
            (void)invoke_guarded([](void* user) {
                auto& toggle = *static_cast<ToggleCall*>(user);
                *reinterpret_cast<volatile uint8_t*>(toggle.thread + 0x10u) =
                    toggle.original_vm_state;
            }, &call);
            vm_faulted_ = true;
        }
        if (log_) {
            log_(true, call.vm.entered
                           ? "Story Flow: VM call did not complete during set_running"
                           : "Story Flow: fault while probing script context during set_running");
        }
        cached_controller_ = 0;
        return false;
    }
    return call.succeeded;
#else
    (void)thread;
    (void)run;
    return false;
#endif
}

void StoryFlow::toggle_on_story_thread(void* user)
{
#if defined(_WIN32) || defined(__linux__)
    auto& toggle = *static_cast<ToggleCall*>(user);
    auto& flow = toggle.flow;
    if (!readable(toggle.thread, 0x98u) || read<uint8_t>(toggle.thread + 0x10u) != 1u)
        return;
    const auto root = read<uintptr_t>(toggle.thread + 0x20u);
    const auto story = imported(root, story_program);
    const auto shared = imported(root, shared_program);
    if (!story || !shared || !imported(root, story_modes))
        return;
    if (read<uint32_t>(shared + 0xF8u) <= is_running)
        return;

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    const auto slots = static_cast<uintptr_t>(__readgsqword(0x58));
    const auto block = [&](uint32_t slot) -> uintptr_t {
        const auto address = slots + slot * sizeof(uintptr_t);
        if (!readable(address, sizeof(uintptr_t)))
            return 0;
        const auto candidate = read<uintptr_t>(address);
        return readable(candidate + 0x1470u, 16u) &&
               read<uintptr_t>(candidate + 0x1478u) == toggle.thread ? candidate : 0;
    };
    if (!find_story_tls(read<uint32_t>(flow.image_ + tls_index_rva), block))
        return;
#else
    const auto candidate = story_tls_block();
    if (candidate == 0u || !readable(candidate + 0x1470u, 16u) ||
        read<uintptr_t>(candidate + 0x1478u) != toggle.thread)
        return;
#endif

    toggle.original_vm_state = read<uint8_t>(toggle.thread + 0x10u);

    const RuntimeTypes types{
        type_record(shared, 17881),
        type_record(shared, 15749),
        type_record(shared, 3830),
        type_record(story, 3869),
        type_record(shared, 7817),
        type_record(shared, 11823),
        type_record(shared, 19552),
        type_record(shared, 14843),
        0, 0, 0, 0, 0,
    };

    uintptr_t controller = flow.cached_controller_;
    uintptr_t runner = 0;
    uintptr_t context = 0;
    if (!valid_controller_context(controller, types, runner, context)) {
        controller = 0;
        const auto young = read<uintptr_t>(flow.young_heap_);
        const auto old = read<uintptr_t>(flow.old_heap_);
        HeapObjects objects{};
        uintptr_t budget = 1u << 30;
        scan_heap(old, budget, types, objects);
        if (young != old)
            scan_heap(young, budget, types, objects);
        if (objects.duplicate || objects.story_controller_count != 1u || !objects.any_controller ||
            !valid_controller_context(objects.any_controller, types, runner, context))
            return;
        controller = objects.any_controller;
    }

    if (read<uint8_t>(controller + 56u) != 0u)
        return;

    uint64_t running = 0;
    if (!toggle.vm.call(shared, is_running, {controller}, &running))
        return;

    const auto now = Clock::now();
    const bool was_running = vm_bool(running);
    flow.cached_controller_ = controller;
    flow.flow_running_ = was_running;
    if (dictionary_collect_nodes(read<uintptr_t>(context + 0x18u), toggle.active_nodes))
        flow.active_nodes_ = toggle.active_nodes;
    flow.snapshot_valid_ = true;
    flow.snapshot_next_auto_refresh_ = now + auto_refresh_interval;

    if (was_running == toggle.desired) {
        toggle.succeeded = true;
        return;
    }

    if (!toggle.vm.call(shared, toggle.desired ? start_flow : stop_flow, {controller}))
        return;

    running = 0;
    if (!toggle.vm.call(shared, is_running, {controller}, &running))
        return;

    const bool now_running = vm_bool(running);
    flow.flow_running_ = now_running;
    if (dictionary_collect_nodes(read<uintptr_t>(context + 0x18u), toggle.active_nodes))
        flow.active_nodes_ = toggle.active_nodes;
    flow.snapshot_valid_ = true;
    flow.snapshot_next_auto_refresh_ = now + auto_refresh_interval;
    toggle.succeeded = (now_running == toggle.desired);
#else
    (void)user;
#endif
}

} // namespace vise::core
