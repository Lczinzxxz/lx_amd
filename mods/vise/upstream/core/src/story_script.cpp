#include <vise/story_script.hpp>
#include <vise/fault_guard.hpp>
#include <vise/native_registry.hpp>
#include <vise_natives.hpp>

#include "story_flow_layout.hpp"

#if defined(PENGVIN_NATIVE)
extern "C" bool pengvin_vise_memory_executable(std::uintptr_t at, std::size_t size) noexcept;
#endif

namespace vise::core {
namespace {

constexpr uint32_t max_records = 200000;
constexpr uintptr_t stride = 0x88;
using View = ScriptProgramView;

struct Range {
    uintptr_t program;
    uint32_t hash, reserved, first, end;
};
static_assert(sizeof(Range) == 24);

struct Types {
    View view;
    uintptr_t records{};
    uint32_t count{};
    bool bounded{};
};

bool program_valid(View view) noexcept
{
    return !(view.program & 7u) && view.valid(view.program, 0x150u) &&
           View::field<uint32_t>(view.program + 0x10u);
}

struct Imports {
    uintptr_t table{};
    uint32_t count{};

    Range at(uint32_t i) const noexcept { return View::field<Range>(table + i * sizeof(Range)); }
};

Imports imports(View view) noexcept
{
    if (!program_valid(view))
        return {};
    const auto count = View::field<uint32_t>(view.program + 0x144u);
    const auto table = View::field<uintptr_t>(view.program + 0x148u);
    if (count > 512 || !view.valid(table, count * sizeof(Range)))
        return {};
    return {table, count};
}

Types types_for(View view, const Range* range) noexcept
{
    Types types{view};
    if (!program_valid(view))
        return types;
    types.records = View::field<uintptr_t>(view.program + 0x30u);
    if (!types.records || (types.records & 7u))
        return types;
    if (range && (range->program != view.program ||
                  range->hash != View::field<uint32_t>(view.program + 0x10u)))
        return types;
    if (range && (range->first || range->end)) {
        if (range->end <= range->first || range->end - range->first > max_records)
            return types;
        types.count = range->end - range->first;
        types.bounded = true;
    } else {
        // Some modules have no self range. Never infer a count from an
        // adjacent program field. Stop discovery at the first invalid record.
        types.count = max_records;
    }
    return types;
}

Types local_types(View view, Imports ranges) noexcept
{
    for (uint32_t i = 0; i < ranges.count; ++i) {
        const auto range = ranges.at(i);
        if (range.program == view.program)
            return types_for(view, &range);
    }
    return types_for(view, nullptr);
}

StoryTypeRecord decode(const Types& types, uint32_t index, uintptr_t at) noexcept
{
    if (View::field<uint32_t>(at + 0x1Cu) != index ||
        View::field<uintptr_t>(at + 0x50u) != types.view.program)
        return {};
    vise_story_type_v1 info{};
    info.type_hash = View::field<uint64_t>(at + 0x10u);
    info.program_hash = View::field<uint32_t>(types.view.program + 0x10u);
    info.kind = View::field<uint32_t>(at + 0x18u);
    info.local_index = index;
    info.flags = View::field<uint32_t>(at + 0x6Cu);
    info.payload_size = View::field<uint16_t>(at + 0x70u);
    info.has_ctor = (info.flags & 0x4000u) != 0;
    const auto kind = story_arg_kind(info.flags);
    info.is_value = kind == StoryArgKind::value;
    return {at, info, kind};
}

template<class Visit>
bool scan(const Types& types, uint32_t& budget, Visit visit) noexcept
{
    // Amortize VirtualQuery across consecutive records. A partial final
    // chunk is checked record by record, including for synthetic readers.
    uint32_t checked = 0;
    for (uint32_t i = 0; i < types.count && budget; ++i) {
        --budget;
        if (types.records > UINTPTR_MAX - stride * i)
            break;
        const auto at = types.records + stride * i;
        if (i >= checked) {
            const auto chunk = (std::min)(types.count - i, 512u);
            if (types.view.valid(at, stride * chunk))
                checked = i + chunk;
            else if (!types.view.valid(at, stride))
                break;
        }
        const auto record = decode(types, i, at);
        if (!record.address) {
            if (!types.bounded && i)
                break;
            continue;
        }
        if (visit(record))
            return true;
    }
    return false;
}

} // namespace

StoryTypeRecord story_type_at(View view, uint32_t index) noexcept
{
    const auto types = local_types(view, imports(view));
    if (index >= types.count || types.records > UINTPTR_MAX - stride * index)
        return {};
    const auto at = types.records + stride * index;
    if (!view.valid(at, stride))
        return {};
    return decode(types, index, at);
}

StoryTypeRecord find_type_by_hash(View view, uint64_t hash) noexcept
{
    StoryTypeRecord found{};
    if (!hash)
        return found;
    uint32_t budget = max_records;
    const auto match = [&](const StoryTypeRecord& record) {
        if (record.info.type_hash != hash)
            return false;
        found = record;
        return true;
    };
    const auto ranges = imports(view);
    if (scan(local_types(view, ranges), budget, match))
        return found;
    for (uint32_t i = 0; i < ranges.count && budget; ++i) {
        const auto range = ranges.at(i);
        if (range.program != view.program &&
            scan(types_for({range.program, view.readable}, &range), budget, match))
            break;
    }
    return found;
}

uint32_t list_story_types(View view, std::span<vise_story_type_v1> out) noexcept
{
    if (out.empty())
        return 0;
    uint32_t count = 0, budget = max_records;
    scan(local_types(view, imports(view)), budget, [&](const StoryTypeRecord& record) {
        out[count++] = record.info;
        return count == out.size() || count == VISE_STORY_MAX_TYPES;
    });
    return count;
}

bool story_plain_slots(std::span<const uint8_t> fields, size_t length) noexcept
{
    if (length > fields.size())
        return false;
    for (size_t i = 0; i < length; i += 8) {
        uint64_t slot{};
        std::memcpy(&slot, fields.data() + i, (std::min)(sizeof(slot), fields.size() - i));
        if (slot > UINT32_MAX)
            return false;
    }
    return true;
}

bool story_heap_contains(uintptr_t object, size_t size, uintptr_t young, uintptr_t old) noexcept
{
    const auto inside = [=](uintptr_t base, size_t span) {
        return base && base <= UINTPTR_MAX - span && object >= base && size <= span &&
               object - base <= span - size;
    };
    return !(object & 7u) && size >= 8 && (inside(young, 0x200000u) || inside(old, 0x1000000u));
}

namespace {

template<class Callback>
bool guarded(Callback& callback) noexcept
{
    return !invoke_guarded([](void* data) { (*static_cast<Callback*>(data))(); }, &callback).faulted;
}

View loaded(uintptr_t image, uint32_t hash) noexcept
{
    return {loaded_program_1021(image, hash)};
}

struct Selection {
    ProgramEntryRecord entry{};
    StoryTypeRecord type{};
};

vise_story_result select_launch(View view, const vise_story_launch_v1& opts,
                                uint32_t length, Selection& selected) noexcept
{
    ScriptProgramInfo info{};
    if (!view.entries(opts.script_hash, info))
        return VISE_STORY_NOT_LOADED;
    if (!info.entry_count)
        return VISE_STORY_NO_ENTRY;
    const auto table = View::field<uintptr_t>(view.program + 0x100u);
    if (!view.valid(table, info.entry_count * sizeof(ProgramEntryRecord)))
        return VISE_STORY_NO_ENTRY;
    uint32_t i = 0;
    for (; i < info.entry_count; ++i) {
        selected.entry = View::field<ProgramEntryRecord>(table + i * sizeof(ProgramEntryRecord));
        if ((!opts.use_entry && !opts.entry_hash) || selected.entry.hash == opts.entry_hash)
            break;
    }
    if (i == info.entry_count)
        return VISE_STORY_NO_ENTRY;
    if (opts.use_index && opts.type_hash)
        return VISE_STORY_INVALID_TYPE;
    if (opts.use_index || opts.type_hash) {
        selected.type = opts.use_index ? story_type_at(view, opts.type_index)
                                       : find_type_by_hash(view, opts.type_hash);
        if (!selected.type.address || !selected.type.info.type_hash)
            return VISE_STORY_INVALID_TYPE;
    }
    const auto& type = selected.type.info;
    switch (story_launch_allowed(selected.entry.arg_count, selected.type.address != 0,
                                 type.flags, length, type.payload_size)) {
    case StoryLaunchDecision::need_descriptor: return VISE_STORY_NEED_DESCRIPTOR;
    case StoryLaunchDecision::size_mismatch: return VISE_STORY_SIZE_MISMATCH;
    case StoryLaunchDecision::invalid_type: return VISE_STORY_INVALID_TYPE;
    case StoryLaunchDecision::allow: return VISE_STORY_QUEUED;
    }
    return VISE_STORY_INVALID_TYPE;
}

} // namespace

void StoryScriptLauncher::install(uintptr_t image, NativeRegistry& natives, NewObject allocator) noexcept
{
    image_ = image;
    natives_ = &natives;
    allocator_ = allocator;
}

int StoryScriptLauncher::copy_api(void* out, uint32_t size) noexcept
{
    if (!image_ || !allocator_ || !out || size < offsetof(vise_story_script_api_v1, ctx) + sizeof(void*))
        return 0;
    const vise_story_script_api_v1 api{sizeof(api), VISE_STORY_SCRIPT_API_VERSION, this,
                                       inspect, inspect_type, list_types, launch, status};
    const auto copied = (std::min)(size, api.size);
    std::memcpy(out, &api, copied);
    std::memcpy(out, &copied, sizeof(copied));
    return 1;
}

int VISE_CALL StoryScriptLauncher::inspect(void* ctx, uint32_t script, vise_story_entry_v1* out,
                                          uint32_t capacity, uint32_t* count)
{
    if (!count || (capacity && !out))
        return 0;
    ScriptProgramInfo info{};
    const auto image = static_cast<StoryScriptLauncher*>(ctx)->image_;
    const bool ok = inspect_loaded_program_1021(image, script, info, out, capacity);
    *count = info.entry_count;
    return ok;
}

int VISE_CALL StoryScriptLauncher::inspect_type(void* ctx, uint32_t script, uint64_t hash,
                                               uint32_t index, vise_story_type_v1* out)
{
    if (!out)
        return 0;
    StoryTypeRecord type{};
    auto read = [&] {
        const auto view = loaded(static_cast<StoryScriptLauncher*>(ctx)->image_, script);
        type = hash ? find_type_by_hash(view, hash) : story_type_at(view, index);
    };
    if (!guarded(read) || !type.address)
        return 0;
    *out = type.info;
    return 1;
}

uint32_t VISE_CALL StoryScriptLauncher::list_types(void* ctx, uint32_t script, vise_story_type_v1* out,
                                                   uint32_t capacity)
{
    if (!out || !capacity)
        return 0;
    uint32_t count{};
    auto read = [&] {
        const auto view = loaded(static_cast<StoryScriptLauncher*>(ctx)->image_, script);
        count = list_story_types(view, {out, (std::min)(capacity, VISE_STORY_MAX_TYPES)});
    };
    return guarded(read) ? count : 0;
}

vise_story_result VISE_CALL StoryScriptLauncher::launch(void* ctx, const vise_story_launch_v1* options,
    const void* bytes, uint32_t length, uint32_t* id)
{
    if (!id || !options || !options->script_hash)
        return VISE_STORY_UNAVAILABLE;
    *id = 0;
    if (length > UINT16_MAX || (length && !bytes))
        return VISE_STORY_SIZE_MISMATCH;
    auto& self = *static_cast<StoryScriptLauncher*>(ctx);
    std::unique_lock lock(self.mutex_, std::try_to_lock);
    if (!lock)
        return VISE_STORY_BUSY;
    self.expire_locked();
    if (self.pending())
        return VISE_STORY_BUSY;

    auto& request = self.request_;
    request.options = *options;
    auto& opts = request.options;
    Selection selected{};
    auto decision = VISE_STORY_UNAVAILABLE;
    auto preflight = [&] {
        decision = select_launch(loaded(self.image_, opts.script_hash), opts, length, selected);
        if (decision == VISE_STORY_QUEUED && length)
            std::memcpy(request.bytes.data(), bytes, length);
    };
    if (!guarded(preflight))
        return VISE_STORY_UNAVAILABLE;
    if (decision != VISE_STORY_QUEUED)
        return decision;

    // Pin identifiers only. Resolve all addresses afresh on the interpreter.
    opts.entry_hash = selected.entry.hash;
    opts.use_entry = 1;
    request.type = selected.type.info;
    request.length = length;
    request.deadline = Clock::now() + std::chrono::seconds(5);
    if (!++self.sequence_)
        ++self.sequence_;
    *id = self.sequence_;
    self.current() = {*id, 0, VISE_STORY_QUEUED};
    self.pending_.store(true, std::memory_order_release);
    return VISE_STORY_QUEUED;
}

void StoryScriptLauncher::expire_locked() noexcept
{
    if (pending() && Clock::now() >= request_.deadline) {
        current().state = VISE_STORY_TIMEOUT;
        pending_.store(false, std::memory_order_release);
    }
}

void StoryScriptLauncher::expire() noexcept
{
    if (!pending())
        return;
    std::unique_lock lock(mutex_, std::try_to_lock);
    if (lock)
        expire_locked();
}

vise_story_result VISE_CALL StoryScriptLauncher::status(void* ctx, uint32_t id, uint32_t* thread)
{
    if (!thread)
        return VISE_STORY_UNAVAILABLE;
    *thread = 0;
    auto& self = *static_cast<StoryScriptLauncher*>(ctx);
    std::unique_lock lock(self.mutex_, std::try_to_lock);
    if (!lock)
        return VISE_STORY_BUSY;
    self.expire_locked();
    if (!id)
        return VISE_STORY_IDLE;
    const auto& result = self.results_[id % self.results_.size()];
    if (result.id != id)
        return VISE_STORY_EXPIRED;
    *thread = result.thread;
    return result.state;
}

struct StoryScriptLauncher::Tick {
    StoryScriptLauncher& self;
    uintptr_t thread, tls;
};

void StoryScriptLauncher::tick(uintptr_t thread, uintptr_t tls) noexcept
{
    std::unique_lock lock(mutex_, std::try_to_lock);
    if (!lock)
        return;
    expire_locked();
    if (!pending())
        return;
    Tick tick{*this, thread, tls};
    current().state = VISE_STORY_UNAVAILABLE;
    if (invoke_guarded(execute, &tick).faulted)
        current().state = VISE_STORY_UNAVAILABLE;
    pending_.store(false, std::memory_order_release);
}

void StoryScriptLauncher::execute(void* user)
{
#if (defined(_WIN32) && defined(_MSC_VER)) || defined(PENGVIN_NATIVE)
    using namespace story_flow_layout;
    constexpr auto start = natives::BUILTIN::START_NEW_SCRIPT_WITH_NAME_HASH;
    constexpr auto guid = natives::SCRIPT::_SET_PROGRAM_GUID_FOR_THREAD;
    constexpr auto pause = natives::SCRIPT::_SETUP_SCRIPT_THREAD_GUID_ACTIVE; // 0x16D61BD21189FA24
    const auto& tick = *static_cast<Tick*>(user);
    auto& self = tick.self;
    auto& result = self.current();
    const auto& request = self.request_;
    const auto& opts = request.options;
    const auto& registry = *self.natives_;
    const auto image = self.image_;
    if (!registry.contains(start) || (!opts.skip_guid && !registry.contains(guid)) ||
        (!opts.skip_unpause && !registry.contains(pause)))
        return;

    Selection selected{};
    const auto decision = select_launch(loaded(image, opts.script_hash), opts, request.length, selected);
    if (decision != VISE_STORY_QUEUED) {
        result.state = decision;
        return;
    }
    const auto& type = selected.type.info;
    if (type.type_hash != request.type.type_hash || type.program_hash != request.type.program_hash ||
        type.local_index != request.type.local_index || type.flags != request.type.flags ||
        type.kind != request.type.kind || type.payload_size != request.type.payload_size) {
        result.state = VISE_STORY_INVALID_TYPE;
        return;
    }

    // StoryFlow matched the active Story root and the title TLS block on this thread.
    if (!tick.tls || !tick.thread || View::field<uintptr_t>(tick.tls + 0x1478u) != tick.thread ||
        View::field<uint8_t>(tick.thread + 0x10u) != 1)
        return;
    const auto heap = View::field<uintptr_t>(tick.tls + 0x1470u);
    if (!heap || heap > UINTPTR_MAX - 0x3980u || !script_program_readable(heap + 0x3978u, 8))
        return;
    const auto* gc = reinterpret_cast<const volatile uint64_t*>(heap + 0x3978u);
    uintptr_t object = 0;
    uint64_t generation = 0;
    const auto record = selected.type.address;
    const size_t extent = 8u + 8u * story_payload_qwords(type.payload_size);
    const auto valid_object = [&] {
        const auto young = View::field<uintptr_t>(image + young_heap_rva);
        const auto old = View::field<uintptr_t>(image + old_heap_rva);
        if (!story_heap_contains(object, extent, young, old) || !script_program_readable(object, extent))
            return false;
        // The native dereferences the unmasked header, so reject tagged headers too.
        return View::field<uintptr_t>(object) == record;
    };
    if (record) {
        if (type.has_ctor) {
#if defined(_WIN32)
            MEMORY_BASIC_INFORMATION region{};
            if (!script_program_readable(record + 0x90u, 8) ||
                !VirtualQuery(View::field<void*>(record + 0x90u), &region, sizeof(region)) ||
                region.State != MEM_COMMIT || (region.Protect & PAGE_GUARD) ||
                !(region.Protect & 0xF0u)) {
                result.state = VISE_STORY_INVALID_TYPE;
                return;
            }
#elif defined(PENGVIN_NATIVE)
            if (!script_program_readable(record + 0x90u, 8) ||
                !pengvin_vise_memory_executable(View::field<uintptr_t>(record + 0x90u), 1u)) {
                result.state = VISE_STORY_INVALID_TYPE;
                return;
            }
#endif
        }
        self.allocator_(&object, record);
        generation = *gc;
        if (!valid_object())
            return;
        if (*gc != generation) {
            result.state = VISE_STORY_GC_CHANGED;
            return;
        }
        if (request.length) {
            auto* fields = reinterpret_cast<uint8_t*>(object + 8);
            if (!type.is_value && !story_plain_slots({fields, extent - 8}, request.length)) {
                result.state = VISE_STORY_POINTER_SLOT;
                return;
            }
            if (*gc != generation) {
                result.state = VISE_STORY_GC_CHANGED;
                return;
            }
            std::memcpy(fields, request.bytes.data(), request.length);
        }
    }
    NativeCallContext call{};
    call.push_u64(opts.script_hash);
    call.push_u64(object);
    call.push_u64(selected.entry.hash);
    if (record && (*gc != generation || !valid_object() || *gc != generation)) {
        result.state = VISE_STORY_GC_CHANGED;
        return;
    }
    const auto status = registry.invoke(start, call);
    result.thread = static_cast<uint32_t>(call.return_u64());
    // Never dereference the unrooted local again after a collection.
    const bool changed = record && (*gc != generation || !valid_object() || *gc != generation);
    if (status != VISE_OK || !result.thread) {
        result.state = changed ? VISE_STORY_GC_CHANGED : VISE_STORY_START_FAILED;
        return;
    }
    result.state = VISE_STORY_SETUP_FAILED;
    if (!opts.skip_guid) {
        call.reset();
        call.push_u64(result.thread);
        call.push_u64(opts.script_hash);
        call.push_u64(opts.stage_hash);
        call.push_u64(opts.script_hash);
        if (registry.invoke(guid, call) != VISE_OK)
            return;
    }
    if (!opts.skip_unpause) {
        call.reset();
        call.push_u64(result.thread);
        call.push_u64(0);
        if (registry.invoke(pause, call) != VISE_OK)
            return;
    }
    result.state = changed ? VISE_STORY_GC_CHANGED : VISE_STORY_STARTED;
#else
    (void)user;
#endif
}

} // namespace vise::core
