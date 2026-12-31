#include <vise/interaction_text.hpp>

#include <array>
#include <cstring>
#include <limits>
#include <string_view>
#include <utility>

namespace vise::core {
namespace {

struct TextRead {
    const char* source = nullptr;
    std::array<char, interaction_text_max + 1u> bytes{};
    std::size_t length = 0u;
    bool terminated = false;
};

void read_text_thunk(void* user)
{
    auto& read = *static_cast<TextRead*>(user);
    for (std::size_t i = 0; i < read.bytes.size(); ++i) {
        const char c = read.source[i];
        read.bytes[i] = c;
        if (c == '\0') {
            read.length = i;
            read.terminated = true;
            return;
        }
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

// Reads NUL-terminated UTF-8 text of at most interaction_text_max bytes into
// read.bytes (NUL included). False for a null pointer, a fault, a missing NUL,
// invalid UTF-8, or a control character (C0/DEL/C1 included).
bool read_text(const void* source, TextRead& read) noexcept
{
    if (!source)
        return false;
    read.source = static_cast<const char*>(source);
    if (invoke_guarded(read_text_thunk, &read).faulted || !read.terminated)
        return false;
    return is_valid_utf8_printable(read.bytes.data(), read.length);
}

struct LockCall {
    void (VISE_ITEXT_GAME_CALL *fn)(void*) = nullptr;
    void* lock = nullptr;
};

void lock_thunk(void* user)
{
    const auto& call = *static_cast<const LockCall*>(user);
    call.fn(call.lock);
}

struct SetTextCall {
    void (VISE_ITEXT_GAME_CALL *fn)(int32_t, const char*) = nullptr;
    int32_t id = 0;
    const char* text = nullptr;
};

void set_text_thunk(void* user)
{
    const auto& call = *static_cast<const SetTextCall*>(user);
    call.fn(call.id, call.text);
}

void report_fault(const InteractionTextNative& native, const char* step, const void* target,
                  const FaultReport& report) noexcept
{
    if (native.on_fault)
        native.on_fault(step, target, report);
}

} // namespace

bool resolve_interaction_text(const InteractionTextHook& hook, uint64_t image_base,
                              uint32_t image_size, InteractionTextGame& out) noexcept
{
    if (image_base == 0u || image_size == 0u ||
        image_base > std::numeric_limits<uint64_t>::max() - image_size)
        return false;
    for (const uint32_t rva : {hook.native_lock, hook.lock, hook.unlock, hook.set_text}) {
        if (rva == 0u || rva >= image_size)
            return false;
    }
    const auto at = [image_base](uint32_t rva) {
        return reinterpret_cast<void*>(static_cast<uintptr_t>(image_base + rva));
    };
    InteractionTextGame game{};
    game.native_lock = at(hook.native_lock);
    game.lock = reinterpret_cast<void (VISE_ITEXT_GAME_CALL *)(void*)>(at(hook.lock));
    game.unlock = reinterpret_cast<void (VISE_ITEXT_GAME_CALL *)(void*)>(at(hook.unlock));
    game.set_text = reinterpret_cast<void (VISE_ITEXT_GAME_CALL *)(int32_t, const char*)>(at(hook.set_text));
    out = game;
    return true;
}

vise_status_t interaction_text_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<InteractionTextNative*>(user);
    if (!native || !native->thread_ready || !native->game.native_lock || !native->game.lock ||
        !native->game.unlock || !native->game.set_text) {
        return VISE_ERR_INTERNAL;
    }
    if (native->disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count != interaction_text_native_args)
        return VISE_ERR_INVALID_ARG;

    const auto id = ctx.arg_i32(0);
    TextRead text{};
    if (!read_text(ctx.arg_ptr(1), text))
        return VISE_ERR_INVALID_ARG;

    if (!native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    const InteractionTextGame& game = native->game;
    LockCall lock_call{game.lock, game.native_lock};
    const FaultReport lock_report = invoke_guarded(lock_thunk, &lock_call);
    if (lock_report.faulted) {
        native->disabled.store(true, std::memory_order_release);
        report_fault(*native, "lock", reinterpret_cast<const void*>(game.lock), lock_report);
        return VISE_ERR_INTERNAL;
    }

    SetTextCall set_call{game.set_text, id, text.bytes.data()};
    const FaultReport set_report = invoke_guarded(set_text_thunk, &set_call);

    // The lock is given back whatever set_text did.
    LockCall unlock_call{game.unlock, game.native_lock};
    const FaultReport unlock_report = invoke_guarded(lock_thunk, &unlock_call);

    if (set_report.faulted) {
        native->disabled.store(true, std::memory_order_release);
        report_fault(*native, "set_text", reinterpret_cast<const void*>(game.set_text),
                     set_report);
    }
    if (unlock_report.faulted) {
        native->disabled.store(true, std::memory_order_release);
        report_fault(*native, "unlock", reinterpret_cast<const void*>(game.unlock),
                     unlock_report);
    }
    if (set_report.faulted || unlock_report.faulted)
        return VISE_ERR_INTERNAL;
    return VISE_OK;
}

bool interaction_text_from_located(const LocatorResult& located, InteractionTextHook& out)
{
    if (!located.ok)
        return false;
    struct Field {
        std::string_view name;
        uint32_t InteractionTextHook::*member;
    };
    static constexpr Field fields[] = {
        {"native_lock", &InteractionTextHook::native_lock},
        {"lock", &InteractionTextHook::lock},
        {"unlock", &InteractionTextHook::unlock},
        {"set_text", &InteractionTextHook::set_text},
    };
    InteractionTextHook hook{};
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
