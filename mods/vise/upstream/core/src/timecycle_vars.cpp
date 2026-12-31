#include <vise/timecycle_vars.hpp>

#include <vise/near_hook.hpp>
#include <vise/pattern_scanner.hpp>

#include <bit>
#include <cmath>
#include <limits>
#include <utility>

namespace vise::core {
namespace {

constexpr uint32_t no_index = 0xFFFFFFFFu;
// Maximum variable index representable in the low 31 bits of a packed slot
// (index + 1 must stay in [1, 0x7FFFFFFF] so bit 31 remains releasing_bit
// and 0 remains empty).
constexpr uint32_t max_slot_index = 0x7FFFFFFEu;
// Set in a slot whose override was cleared: the slot stays until the frame
// hook has saved the game's own value of the next frame (see slots).
constexpr uint64_t releasing_bit = 1ull << 31u;

uint64_t pack_slot(uint32_t index, float value) noexcept
{
    return (static_cast<uint64_t>(std::bit_cast<uint32_t>(value)) << 32u) |
           static_cast<uint64_t>(index + 1u);
}

uint32_t slot_index(uint64_t packed) noexcept
{
    return (static_cast<uint32_t>(packed) & 0x7FFFFFFFu) - 1u;
}

bool is_releasing(uint64_t packed) noexcept
{
    return (packed & releasing_bit) != 0u;
}

uint32_t read_cell(const TimecycleVarsGame& game, uint32_t index) noexcept
{
    return *(reinterpret_cast<const volatile uint32_t*>(game.frame) + index);
}

struct FindCall {
    const TimecycleVarsGame* game = nullptr;
    uint32_t hash = 0u;
    uint32_t index = no_index;
};

// Looks the hash up in the game's name table. Runs under the fault guard: the
// table is the game's, read where the game left it.
void find_thunk(void* user)
{
    auto& call = *static_cast<FindCall*>(user);
    call.index = no_index;
    const TimecycleVarName* names = *call.game->names;
    const uint32_t count = *call.game->name_count;
    if (names == nullptr || count > timecycle_max_vars)
        return;
    for (uint32_t i = 0u; i < count; ++i) {
        if (names[i].hash == call.hash) {
            if (names[i].index < call.game->frame_capacity &&
                names[i].index <= max_slot_index)
                call.index = names[i].index;
            return;
        }
    }
}

// The variable's index, no_index when it does not exist; false after a fault
// (the natives are then off).
bool find_index(TimecycleVarsNative& native, uint32_t hash, uint32_t& index) noexcept
{
    FindCall call{&native.game, hash, no_index};
    const FaultReport report = invoke_guarded(find_thunk, &call);
    if (report.faulted) {
        native.disabled.store(true, std::memory_order_release);
        if (native.fault_latch)
            native.fault_latch->store(true, std::memory_order_release);
        if (native.on_fault)
            native.on_fault(static_cast<const void*>(native.game.names), report);
        return false;
    }
    index = call.index;
    return true;
}

// Shared checks of the three natives; VISE_OK when the call may go on.
vise_status_t check_call(const TimecycleVarsNative* native, const NativeCallContext& ctx,
                         uint32_t args) noexcept
{
    if (!native || !native->thread_ready || !native->game.frame || !native->game.names ||
        !native->game.name_count)
        return VISE_ERR_INTERNAL;
    if (native->disabled.load(std::memory_order_acquire) ||
        (native->fault_latch && native->fault_latch->load(std::memory_order_acquire)))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count != args)
        return VISE_ERR_INVALID_ARG;
    return VISE_OK;
}

} // namespace

bool timecycle_vars_from_located(const LocatorResult& located, const TimecycleVarsHook& hook,
                                 TimecycleVarsHook& out)
{
    if (!located.ok)
        return false;
    if (hook.update_move_len < NearHook::min_move_len ||
        hook.update_move_len > NearHook::max_move_len)
        return false;
    TimecycleVarsHook found{};
    const std::pair<const char*, uint32_t*> fields[] = {
        {"update", &found.update},
        {"frame", &found.frame},
        {"names", &found.names},
        {"name_count", &found.name_count},
    };
    for (const auto& [name, field] : fields) {
        const auto rva = located.rva(name);
        if (!rva.has_value() || *rva == 0u)
            return false;
        *field = *rva;
    }
    // The bytes the hook moves are the literal bytes the "update" pattern
    // starts with, so the locator has already checked them.
    const LocatorStep* update_step = nullptr;
    for (const auto& step : hook.locate) {
        if (step.name == "update")
            update_step = &step;
    }
    if (update_step == nullptr || update_step->scan.empty())
        return false;
    const auto parsed = parse_pattern(update_step->scan);
    if (parsed.error != PatternError::none || parsed.pattern.length < hook.update_move_len)
        return false;
    for (std::size_t i = 0u; i < hook.update_move_len; ++i) {
        if (parsed.pattern.bytes[i].wildcard)
            return false;
        found.update_prologue.push_back(parsed.pattern.bytes[i].value);
    }
    found.update_move_len = hook.update_move_len;
    out = std::move(found);
    return true;
}

bool resolve_timecycle_vars(const TimecycleVarsHook& hook, uint64_t image_base,
                            uint32_t image_size, TimecycleVarsGame& out) noexcept
{
    static_assert(sizeof(void*) >= sizeof(float) && sizeof(float) >= sizeof(uint16_t));
    if (image_base == 0u || image_size < sizeof(void*) ||
        image_base > std::numeric_limits<uint64_t>::max() - image_size)
        return false;
    if (hook.frame == 0u || hook.frame > image_size - sizeof(float) ||
        ((image_base + hook.frame) & 3u) != 0u)
        return false;
    if (hook.names == 0u || hook.names > image_size - sizeof(void*))
        return false;
    if (hook.name_count == 0u || hook.name_count > image_size - sizeof(uint16_t))
        return false;
    TimecycleVarsGame game{};
    game.frame = reinterpret_cast<float*>(static_cast<uintptr_t>(image_base + hook.frame));
    game.frame_capacity = (image_size - hook.frame) / static_cast<uint32_t>(sizeof(float));
    game.names = reinterpret_cast<TimecycleVarName* const*>(
        static_cast<uintptr_t>(image_base + hook.names));
    game.name_count =
        reinterpret_cast<const uint16_t*>(static_cast<uintptr_t>(image_base + hook.name_count));
    out = game;
    return true;
}

vise_status_t timecycle_var_set_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<TimecycleVarsNative*>(user);
    if (const vise_status_t status = check_call(native, ctx, timecycle_var_set_native_args);
        status != VISE_OK)
        return status;
    const auto hash = static_cast<uint32_t>(ctx.arg_u64(0));
    const float value = ctx.arg_f32(1);
    if (!std::isfinite(value))
        return VISE_ERR_INVALID_ARG;
    if (!native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    uint32_t index = no_index;
    if (!find_index(*native, hash, index))
        return VISE_ERR_INTERNAL;
    if (index == no_index) {
        ctx.set_return_u64(0u);
        return VISE_OK;
    }

    const uint64_t packed = pack_slot(index, value);
    std::lock_guard<std::mutex> lock(native->mutex);
    // The variable's own slot, a cleared one too until the frame hook frees it
    // (it may do so at any moment, hence the compare-exchange; when it has,
    // the variable takes a free slot below).
    for (auto& slot : native->slots) {
        uint64_t held = slot.load(std::memory_order_acquire);
        if (held != 0u && slot_index(held) == index &&
            slot.compare_exchange_strong(held, packed, std::memory_order_acq_rel)) {
            ctx.set_return_u64(1u);
            return VISE_OK;
        }
    }
    for (std::size_t i = 0u; i < native->slots.size(); ++i) {
        if (native->slots[i].load(std::memory_order_relaxed) != 0u)
            continue;
        // Until the next frame, the game's value is the one in the array now.
        native->game_bits[i].store(read_cell(native->game, index), std::memory_order_relaxed);
        native->slots[i].store(packed, std::memory_order_release);
        native->used.fetch_add(1u, std::memory_order_acq_rel);
        ctx.set_return_u64(1u);
        return VISE_OK;
    }
    ctx.set_return_u64(0u); // every slot is taken (a cleared one is free from the next frame)
    return VISE_OK;
}

vise_status_t timecycle_var_clear_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<TimecycleVarsNative*>(user);
    if (const vise_status_t status = check_call(native, ctx, timecycle_var_clear_native_args);
        status != VISE_OK)
        return status;
    const auto hash = static_cast<uint32_t>(ctx.arg_u64(0));
    if (!native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    uint32_t index = no_index;
    if (!find_index(*native, hash, index))
        return VISE_ERR_INTERNAL;
    if (index != no_index) {
        std::lock_guard<std::mutex> lock(native->mutex);
        for (auto& slot : native->slots) {
            const uint64_t held = slot.load(std::memory_order_acquire);
            if (held != 0u && !is_releasing(held) && slot_index(held) == index) {
                // The frame still has the override; the frame hook frees the
                // slot once the game has given the variable its own value.
                slot.store(held | releasing_bit, std::memory_order_release);
                ctx.set_return_u64(1u);
                return VISE_OK;
            }
        }
    }
    ctx.set_return_u64(0u);
    return VISE_OK;
}

vise_status_t timecycle_var_get_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<TimecycleVarsNative*>(user);
    if (const vise_status_t status = check_call(native, ctx, timecycle_var_get_native_args);
        status != VISE_OK)
        return status;
    const auto hash = static_cast<uint32_t>(ctx.arg_u64(0));
    if (!native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    uint32_t index = no_index;
    if (!find_index(*native, hash, index))
        return VISE_ERR_INTERNAL;
    if (index == no_index) {
        ctx.set_return_f32(std::numeric_limits<float>::quiet_NaN());
        return VISE_OK;
    }
    std::lock_guard<std::mutex> lock(native->mutex);
    for (std::size_t i = 0u; i < native->slots.size(); ++i) {
        const uint64_t held = native->slots[i].load(std::memory_order_acquire);
        if (held != 0u && slot_index(held) == index) {
            // Held, or cleared with the override still in the frame: the
            // game's own value is the one the frame hook saved.
            ctx.set_return_f32(
                std::bit_cast<float>(native->game_bits[i].load(std::memory_order_relaxed)));
            return VISE_OK;
        }
    }
    ctx.set_return_f32(std::bit_cast<float>(read_cell(native->game, index)));
    return VISE_OK;
}

void apply_timecycle_overrides(TimecycleVarsNative& native) noexcept
{
    if (native.disabled.load(std::memory_order_acquire) ||
        (native.fault_latch && native.fault_latch->load(std::memory_order_acquire)))
        return;
    if (native.used.load(std::memory_order_acquire) == 0u || native.game.frame == nullptr)
        return;
    auto* const cells = reinterpret_cast<volatile uint32_t*>(native.game.frame);
    bool wrote = false;
    for (std::size_t i = 0u; i < native.slots.size(); ++i) {
        uint64_t held = native.slots[i].load(std::memory_order_acquire);
        if (held == 0u || (static_cast<uint32_t>(held) & 0x7FFFFFFFu) == 0u)
            continue;
        const uint32_t index = slot_index(held);
        if (index >= native.game.frame_capacity)
            continue;
        native.game_bits[i].store(cells[index], std::memory_order_relaxed);
        if (is_releasing(held)) {
            // Cleared: the game's own value stays in the array, and the slot
            // is free. If the variable was set again meanwhile, it is written.
            if (native.slots[i].compare_exchange_strong(held, 0u, std::memory_order_acq_rel)) {
                native.used.fetch_sub(1u, std::memory_order_acq_rel);
                continue;
            }
            if (held == 0u || is_releasing(held) ||
                (static_cast<uint32_t>(held) & 0x7FFFFFFFu) == 0u || slot_index(held) != index)
                continue;
        }
        cells[index] = static_cast<uint32_t>(held >> 32u);
        wrote = true;
    }
    if (wrote)
        native.frames.fetch_add(1u, std::memory_order_relaxed);
}

} // namespace vise::core
