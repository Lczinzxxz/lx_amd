#include <vise/hud_hint.hpp>

#include <array>
#include <cmath>
#include <cstring>
#include <limits>
#include <utility>

namespace vise::core {
namespace {

// Message layout (game 1.0.2.1; the profile's hooks.hud_hint code checks or
// code patterns pin the game code that fills it in).
constexpr std::size_t off_vtable = 0x00u;
constexpr std::size_t off_vtable2 = 0x10u;
constexpr std::size_t off_field_34 = 0x34u;
constexpr std::size_t off_field_38 = 0x38u;
constexpr std::size_t off_field_3c = 0x3Cu;
constexpr std::size_t off_field_40 = 0x40u;
constexpr std::size_t off_type = 0x48u;
constexpr std::size_t off_seconds = 0x4Cu;
constexpr std::size_t off_title_label = 0x58u;
constexpr std::size_t off_title_text = 0x60u;
constexpr std::size_t off_body_label = 0x68u;
constexpr std::size_t off_body_text = 0x70u;
constexpr std::size_t off_parts = 0x78u;
constexpr std::size_t part_size = 0x10u;

template <typename T>
void put(uint8_t* message, std::size_t offset, T value) noexcept
{
    std::memcpy(message + offset, &value, sizeof(value));
}

struct TextRead {
    const char* source = nullptr;
    std::array<char, hud_hint_max_text + 1u> bytes{};
    std::size_t length = 0u;
    bool terminated = false;
};

void read_text_thunk(void* user)
{
    auto& read = *static_cast<TextRead*>(user);
    for (std::size_t i = 0; i < read.bytes.size(); ++i) {
        const char c = read.source[i];
        if (c == '\0') {
            read.length = i;
            read.terminated = true;
            return;
        }
        read.bytes[i] = c;
    }
}

// Strict RFC 3629 UTF-8 validation; rejects C0/DEL/C1 control characters,
// lone continuations, overlongs, UTF-16 surrogates, and code points > U+10FFFF.
bool is_valid_utf8_printable(const char* data, std::size_t length) noexcept
{
    std::size_t i = 0u;
    while (i < length) {
        const auto b0 = static_cast<unsigned char>(data[i]);
        if (b0 < 0x80u) {
            if (b0 < 0x20u || b0 == 0x7Fu)
                return false;
            ++i;
            continue;
        }
        if (b0 >= 0xC2u && b0 <= 0xDFu) {
            if (i + 1u >= length)
                return false;
            const auto b1 = static_cast<unsigned char>(data[i + 1u]);
            if ((b1 & 0xC0u) != 0x80u || (b0 == 0xC2u && b1 < 0xA0u))
                return false;
            i += 2u;
            continue;
        }
        if (b0 >= 0xE0u && b0 <= 0xEFu) {
            if (i + 2u >= length)
                return false;
            const auto b1 = static_cast<unsigned char>(data[i + 1u]);
            const auto b2 = static_cast<unsigned char>(data[i + 2u]);
            if ((b1 & 0xC0u) != 0x80u || (b2 & 0xC0u) != 0x80u)
                return false;
            if ((b0 == 0xE0u && b1 < 0xA0u) || (b0 == 0xEDu && b1 >= 0xA0u))
                return false;
            i += 3u;
            continue;
        }
        if (b0 >= 0xF0u && b0 <= 0xF4u) {
            if (i + 3u >= length)
                return false;
            const auto b1 = static_cast<unsigned char>(data[i + 1u]);
            const auto b2 = static_cast<unsigned char>(data[i + 2u]);
            const auto b3 = static_cast<unsigned char>(data[i + 3u]);
            if ((b1 & 0xC0u) != 0x80u || (b2 & 0xC0u) != 0x80u || (b3 & 0xC0u) != 0x80u)
                return false;
            if ((b0 == 0xF0u && b1 < 0x90u) || (b0 == 0xF4u && b1 > 0x8Fu))
                return false;
            i += 4u;
            continue;
        }
        return false;
    }
    return true;
}

// Reads NUL-terminated UTF-8 text of at most hud_hint_max_text bytes. False for
// a null pointer, a fault, a missing NUL, invalid UTF-8, or a control character.
bool read_text(const void* source, std::string& out) noexcept
{
    if (!source)
        return false;
    TextRead read{};
    read.source = static_cast<const char*>(source);
    if (invoke_guarded(read_text_thunk, &read).faulted || !read.terminated)
        return false;
    if (!is_valid_utf8_printable(read.bytes.data(), read.length))
        return false;
    try {
        out.assign(read.bytes.data(), read.length);
    } catch (...) {
        return false;
    }
    return true;
}

struct LockCall {
    void (VISE_GAME_CALL *fn)(void*) = nullptr;
    void* lock = nullptr;
};

void lock_thunk(void* user)
{
    const auto& call = *static_cast<const LockCall*>(user);
    call.fn(call.lock);
}

struct BuildCall {
    const HudHintGame* game = nullptr;
    const HudHint* hint = nullptr;
    uint32_t id = 0u;
    bool threw = false;
};

void build_thunk(void* user)
{
    auto& call = *static_cast<BuildCall*>(user);
    try {
        call.id = build_and_post_hud_hint(*call.game, *call.hint);
    } catch (...) {
        call.threw = true;
    }
}

void report_fault(const HudHintNative& native, const char* step, const void* target,
                  const FaultReport& report) noexcept
{
    if (native.on_fault)
        native.on_fault(step, target, report);
}

bool is_set_up(const HudHintNative* native) noexcept
{
    return native && native->thread_ready && native->game.native_lock && native->game.lock &&
           native->game.unlock && native->game.message_manager && native->game.allocate &&
           native->game.base_init && native->game.part_init && native->game.set_string &&
           native->game.post && native->game.vtable && native->game.vtable2;
}

} // namespace

bool resolve_hud_hint(const HudHintHook& hook, uint64_t image_base, uint32_t image_size,
                      HudHintGame& out) noexcept
{
    if (image_base == 0u || image_size == 0u ||
        image_base > std::numeric_limits<uint64_t>::max() - image_size)
        return false;
    const uint32_t rvas[] = {
        hook.native_lock, hook.lock,      hook.unlock,     hook.message_manager,
        hook.allocate,    hook.base_init, hook.part_init,  hook.set_string,
        hook.post,        hook.vtable,    hook.vtable2,
    };
    for (const uint32_t rva : rvas) {
        if (rva == 0u || rva >= image_size)
            return false;
    }
    const auto at = [image_base](uint32_t rva) {
        return reinterpret_cast<void*>(static_cast<uintptr_t>(image_base + rva));
    };
    HudHintGame game{};
    game.native_lock = at(hook.native_lock);
    game.lock = reinterpret_cast<decltype(game.lock)>(at(hook.lock));
    game.unlock = reinterpret_cast<decltype(game.unlock)>(at(hook.unlock));
    game.message_manager =
        reinterpret_cast<decltype(game.message_manager)>(at(hook.message_manager));
    game.allocate = reinterpret_cast<decltype(game.allocate)>(at(hook.allocate));
    game.base_init = reinterpret_cast<decltype(game.base_init)>(at(hook.base_init));
    game.part_init = reinterpret_cast<decltype(game.part_init)>(at(hook.part_init));
    game.set_string = reinterpret_cast<decltype(game.set_string)>(at(hook.set_string));
    game.post = reinterpret_cast<decltype(game.post)>(at(hook.post));
    game.vtable = at(hook.vtable);
    game.vtable2 = at(hook.vtable2);
    out = game;
    return true;
}

uint32_t build_and_post_hud_hint(const HudHintGame& game, const HudHint& hint)
{
    void* const manager = game.message_manager();
    if (!manager)
        return 0u;
    auto* const message = static_cast<uint8_t*>(game.allocate(hud_hint_message_size));
    if (!message)
        return 0u;

    // As the game's constructor: the shared part first. With no script data
    // (source null) it finds none of its fields and leaves them 0; it still
    // reads *source_ref, so that points at a pointer.
    void* no_source_data = nullptr;
    game.base_init(message, hud_hint_message_type, &no_source_data, nullptr);

    put(message, off_vtable, game.vtable);
    put(message, off_vtable2, game.vtable2);
    put<uint32_t>(message, off_title_label, 0u);
    put<uint64_t>(message, off_title_text, 0u);
    put<uint32_t>(message, off_body_label, 0u);
    put<uint64_t>(message, off_body_text, 0u);
    for (std::size_t offset = off_parts; offset < hud_hint_message_size; offset += part_size)
        game.part_init(message + offset);

    // Literal text instead of label hashes (the labels stay 0). The game
    // copies the text.
    if (!hint.title.empty())
        game.set_string(message + off_title_text, hint.title.c_str());
    game.set_string(message + off_body_text, hint.body.c_str());

    put(message, off_field_34, hint.field_34);
    put(message, off_field_38, hint.field_38);
    put(message, off_field_3c, hint.field_3c);
    put(message, off_field_40, hint.field_40);
    put(message, off_seconds, hint.seconds);
    put(message, off_type, hud_hint_message_type);

    return game.post(manager, hud_hint_message_type, message);
}

vise_status_t hud_hint_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<HudHintNative*>(user);
    if (!is_set_up(native))
        return VISE_ERR_INTERNAL;
    if (native->disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count != hud_hint_native_args)
        return VISE_ERR_INVALID_ARG;

    HudHint hint{};
    if (!read_text(ctx.arg_ptr(0), hint.title) || !read_text(ctx.arg_ptr(1), hint.body) ||
        hint.body.empty()) {
        return VISE_ERR_INVALID_ARG;
    }
    hint.seconds = ctx.arg_f32(2);
    if (!std::isfinite(hint.seconds) || hint.seconds < 0.0f ||
        hint.seconds > hud_hint_max_seconds) {
        return VISE_ERR_INVALID_ARG;
    }
    if (hint.seconds == 0.0f)
        hint.seconds = hud_hint_until_cleared_seconds;
    hint.field_34 = static_cast<uint32_t>(ctx.arg_u64(3));
    hint.field_38 = static_cast<uint32_t>(ctx.arg_u64(4));
    hint.field_3c = static_cast<uint32_t>(ctx.arg_u64(5));
    hint.field_40 = static_cast<uint32_t>(ctx.arg_u64(6));

    if (!native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    const HudHintGame& game = native->game;
    LockCall lock_call{game.lock, game.native_lock};
    const FaultReport lock_report = invoke_guarded(lock_thunk, &lock_call);
    if (lock_report.faulted) {
        native->disabled.store(true, std::memory_order_release);
        report_fault(*native, "lock", reinterpret_cast<const void*>(game.lock), lock_report);
        return VISE_ERR_INTERNAL;
    }

    BuildCall build{&game, &hint, 0u, false};
    const FaultReport build_report = invoke_guarded(build_thunk, &build);

    // The lock is given back whatever the build did.
    LockCall unlock_call{game.unlock, game.native_lock};
    const FaultReport unlock_report = invoke_guarded(lock_thunk, &unlock_call);

    if (build_report.faulted) {
        native->disabled.store(true, std::memory_order_release);
        report_fault(*native, "build", reinterpret_cast<const void*>(game.post), build_report);
    }
    if (unlock_report.faulted) {
        native->disabled.store(true, std::memory_order_release);
        report_fault(*native, "unlock", reinterpret_cast<const void*>(game.unlock),
                     unlock_report);
    }
    if (build_report.faulted || unlock_report.faulted || build.threw)
        return VISE_ERR_INTERNAL;

    ctx.set_return_i32(static_cast<int32_t>(build.id));
    return VISE_OK;
}

bool hud_hint_from_located(const LocatorResult& located, HudHintHook& out)
{
    if (!located.ok)
        return false;
    struct Field {
        std::string_view name;
        uint32_t HudHintHook::*member;
    };
    static constexpr Field fields[] = {
        {"native_lock", &HudHintHook::native_lock},
        {"lock", &HudHintHook::lock},
        {"unlock", &HudHintHook::unlock},
        {"message_manager", &HudHintHook::message_manager},
        {"allocate", &HudHintHook::allocate},
        {"base_init", &HudHintHook::base_init},
        {"part_init", &HudHintHook::part_init},
        {"set_string", &HudHintHook::set_string},
        {"post", &HudHintHook::post},
        {"vtable", &HudHintHook::vtable},
        {"vtable2", &HudHintHook::vtable2},
    };
    HudHintHook hook{};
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
