#include <vise/objective_text.hpp>

#include <cstring>
#include <limits>
#include <string_view>
#include <utility>

namespace vise::core {
namespace {

struct Words {
    std::array<char, objective_text_max + 1u> bytes{};
    std::size_t length = 0u;
};

struct WordsRead {
    const char* source = nullptr;
    Words* words = nullptr;
    bool terminated = false;
};

void read_words_thunk(void* user)
{
    auto& read = *static_cast<WordsRead*>(user);
    auto& bytes = read.words->bytes;
    for (std::size_t i = 0; i < bytes.size(); ++i) {
        bytes[i] = read.source[i];
        if (bytes[i] == '\0') {
            read.words->length = i;
            read.terminated = true;
            return;
        }
    }
}

bool read_words(const void* source, Words& words) noexcept
{
    if (!source)
        return false;
    WordsRead read{static_cast<const char*>(source), &words, false};
    if (invoke_guarded(read_words_thunk, &read).faulted || !read.terminated || words.length == 0u)
        return false;
    for (std::size_t i = 0; i < words.length; ++i) {
        const auto c = static_cast<unsigned char>(words.bytes[i]);
        if (c < 0x20u || c == 0x7Fu)
            return false;
    }
    return true;
}

bool slot_holds(const void* manager, const char* words) noexcept
{
    const char* const slot = static_cast<const char*>(manager) + objective_slot_offset;
    return std::strncmp(slot, words, objective_slot_size) == 0;
}

struct ShowCall {
    const ObjectiveTextGame* game = nullptr;
    const char* ours = nullptr;
    const char* words = nullptr;
    int32_t ms = 0;
    bool shown = false;
};

void show_thunk(void* user)
{
    auto& call = *static_cast<ShowCall*>(user);
    void* const manager = call.game->manager();
    if (!manager)
        return;
    if (!slot_holds(manager, "") && !(call.ours && slot_holds(manager, call.ours)))
        return;
    call.game->set_text(manager, call.words);
    call.game->print(manager, call.ms);
    call.shown = true;
}

struct ClearCall {
    const ObjectiveTextGame* game = nullptr;
    const char* ours = nullptr;
    bool cleared = false;
};

void clear_thunk(void* user)
{
    auto& call = *static_cast<ClearCall*>(user);
    void* const manager = call.game->manager();
    if (!manager || !slot_holds(manager, call.ours))
        return;
    call.game->clear(manager);
    call.cleared = true;
}

struct LockCall {
    void(VISE_GAME_CALL* fn)(void*) = nullptr;
    void* lock = nullptr;
};

void lock_thunk(void* user)
{
    const auto& call = *static_cast<const LockCall*>(user);
    call.fn(call.lock);
}

void turn_off(ObjectiveTextNative& native, const char* step, const void* target,
              const FaultReport& report) noexcept
{
    native.disabled.store(true, std::memory_order_release);
    if (native.on_fault)
        native.on_fault(step, target, report);
}

vise_status_t run_locked(ObjectiveTextNative& native, void (*work)(void*), void* data,
                         const char* step, const void* target) noexcept
{
    const ObjectiveTextGame& game = native.game;
    LockCall lock_call{game.lock, game.native_lock};
    const FaultReport lock_report = invoke_guarded(lock_thunk, &lock_call);
    if (lock_report.faulted) {
        turn_off(native, "lock", reinterpret_cast<const void*>(game.lock), lock_report);
        return VISE_ERR_INTERNAL;
    }

    const FaultReport work_report = invoke_guarded(work, data);

    LockCall unlock_call{game.unlock, game.native_lock};
    const FaultReport unlock_report = invoke_guarded(lock_thunk, &unlock_call);

    if (work_report.faulted)
        turn_off(native, step, target, work_report);
    if (unlock_report.faulted)
        turn_off(native, "unlock", reinterpret_cast<const void*>(game.unlock), unlock_report);
    return work_report.faulted || unlock_report.faulted ? VISE_ERR_INTERNAL : VISE_OK;
}

bool is_set_up(const ObjectiveTextNative* native) noexcept
{
    if (!native || !native->thread_ready)
        return false;
    const ObjectiveTextGame& game = native->game;
    return game.native_lock && game.lock && game.unlock && game.manager && game.set_text &&
           game.print && game.clear;
}

} // namespace

bool resolve_objective_text(const ObjectiveTextHook& hook, uint64_t image_base,
                            uint32_t image_size, ObjectiveTextGame& out) noexcept
{
    if (image_base == 0u || image_size == 0u ||
        image_base > std::numeric_limits<uint64_t>::max() - static_cast<uint64_t>(image_size)) {
        return false;
    }
    for (const uint32_t rva : {hook.native_lock, hook.lock, hook.unlock, hook.manager,
                               hook.set_text, hook.print, hook.clear}) {
        if (rva == 0u || rva >= image_size)
            return false;
    }
    const auto at = [image_base](uint32_t rva) {
        return reinterpret_cast<void*>(static_cast<uintptr_t>(image_base + rva));
    };
    ObjectiveTextGame game{};
    game.native_lock = at(hook.native_lock);
    game.lock = reinterpret_cast<decltype(game.lock)>(at(hook.lock));
    game.unlock = reinterpret_cast<decltype(game.unlock)>(at(hook.unlock));
    game.manager = reinterpret_cast<decltype(game.manager)>(at(hook.manager));
    game.set_text = reinterpret_cast<decltype(game.set_text)>(at(hook.set_text));
    game.print = reinterpret_cast<decltype(game.print)>(at(hook.print));
    game.clear = reinterpret_cast<decltype(game.clear)>(at(hook.clear));
    out = game;
    return true;
}

vise_status_t objective_show_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<ObjectiveTextNative*>(user);
    if (!is_set_up(native))
        return VISE_ERR_INTERNAL;
    if (native->disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count != objective_show_native_args)
        return VISE_ERR_INVALID_ARG;

    Words words{};
    if (!read_words(ctx.arg_ptr(0), words))
        return VISE_ERR_INVALID_ARG;
    const int32_t ms = ctx.arg_i32(1);
    if (ms < 0 || ms > objective_max_ms)
        return VISE_ERR_INVALID_ARG;
    if (!native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    std::lock_guard guard(native->mutex);
    if (native->disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    ShowCall call{&native->game, native->shown != 0u ? native->words.data() : nullptr,
                  words.bytes.data(), ms, false};
    const vise_status_t status = run_locked(*native, show_thunk, &call, "show",
                                            reinterpret_cast<const void*>(native->game.set_text));
    if (status != VISE_OK || !call.shown) {
        native->shown = 0u;
        if (status == VISE_OK)
            ctx.set_return_u64(0u);
        return status;
    }

    native->words = words.bytes;
    native->last_id = native->last_id == UINT32_MAX ? 1u : native->last_id + 1u;
    native->shown = native->last_id;
    ctx.set_return_u64(native->shown);
    return VISE_OK;
}

vise_status_t objective_clear_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<ObjectiveTextNative*>(user);
    if (!is_set_up(native))
        return VISE_ERR_INTERNAL;
    if (native->disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count != objective_clear_native_args)
        return VISE_ERR_INVALID_ARG;

    const uint64_t id = ctx.arg_u64(0);
    if (!native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    std::lock_guard guard(native->mutex);
    if (native->disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (id == 0u || id != static_cast<uint64_t>(native->shown)) {
        ctx.set_return_u64(0u);
        return VISE_OK;
    }

    ClearCall call{&native->game, native->words.data(), false};
    const vise_status_t status = run_locked(*native, clear_thunk, &call, "clear",
                                            reinterpret_cast<const void*>(native->game.clear));
    native->shown = 0u;
    if (status != VISE_OK)
        return status;
    ctx.set_return_u64(call.cleared ? 1u : 0u);
    return VISE_OK;
}

bool objective_text_from_located(const LocatorResult& located, ObjectiveTextHook& out)
{
    if (!located.ok)
        return false;
    struct Field {
        std::string_view name;
        uint32_t ObjectiveTextHook::*member;
    };
    static constexpr Field fields[] = {
        {"native_lock", &ObjectiveTextHook::native_lock},
        {"lock", &ObjectiveTextHook::lock},
        {"unlock", &ObjectiveTextHook::unlock},
        {"manager", &ObjectiveTextHook::manager},
        {"set_text", &ObjectiveTextHook::set_text},
        {"print", &ObjectiveTextHook::print},
        {"clear", &ObjectiveTextHook::clear},
    };
    ObjectiveTextHook hook{};
    for (const auto& field : fields) {
        const auto rva = located.rva(field.name);
        if (!rva.has_value())
            return false;
        hook.*field.member = *rva;
    }
    out = std::move(hook);
    return true;
}

} // namespace vise::core
