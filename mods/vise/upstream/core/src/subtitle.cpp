#include <vise/subtitle.hpp>

#include <cstring>
#include <limits>

namespace vise::core {
namespace {

struct PrologueCheck {
    const uint8_t* get_data_code = nullptr;
    const uint8_t* add_code = nullptr;
    const uint8_t* remove_code = nullptr;
    uintptr_t get_data_rva = 0u;
    uintptr_t expected_singleton_rva = 0u;
    bool matched = false;
};

void prologue_check_thunk(void* user)
{
    auto& check = *static_cast<PrologueCheck*>(user);
    if (std::memcmp(check.get_data_code, subtitle_get_data_prologue.data(),
                    subtitle_get_data_prologue.size()) != 0) {
        return;
    }
    int32_t disp = 0;
    std::memcpy(&disp, check.get_data_code + 3u, sizeof(disp));
    const int64_t target =
        static_cast<int64_t>(check.get_data_rva) + 7 + static_cast<int64_t>(disp);
    if (target < 0 || static_cast<uintptr_t>(target) != check.expected_singleton_rva)
        return;

    if (std::memcmp(check.add_code, subtitle_add_prologue.data(),
                    subtitle_add_prologue.size()) != 0) {
        return;
    }
    if (std::memcmp(check.remove_code, subtitle_remove_prologue.data(),
                    subtitle_remove_prologue.size()) != 0) {
        return;
    }
    check.matched = true;
}

struct SpeakerCheck {
    const uint8_t* add_speaker_code = nullptr;
    bool matched = false;
};

void speaker_check_thunk(void* user)
{
    auto& check = *static_cast<SpeakerCheck*>(user);
    check.matched = std::memcmp(check.add_speaker_code, subtitle_add_speaker_prologue.data(),
                                subtitle_add_speaker_prologue.size()) == 0;
}

struct SubtitleText {
    std::array<char, subtitle_max_text + 1u> bytes{};
    std::size_t length = 0u;
    bool capped = false;
};

struct TextRead {
    const char* source = nullptr;
    SubtitleText* out = nullptr;
};

void read_text_thunk(void* user)
{
    auto& read = *static_cast<TextRead*>(user);
    auto& dst = read.out->bytes;
    for (std::size_t i = 0u; i < subtitle_max_text; ++i) {
        const char c = read.source[i];
        if (c == '\0') {
            dst[i] = '\0';
            read.out->length = i;
            read.out->capped = false;
            return;
        }
        dst[i] = c;
    }
    dst[subtitle_max_text] = '\0';
    read.out->length = subtitle_max_text;
    read.out->capped = (read.source[subtitle_max_text] != '\0');
}

// Strict RFC 3629 UTF-8 printable validation. When `capped` is true, an
// incomplete multi-byte codepoint straddling the end of `data` is trimmed back
// cleanly to the preceding codepoint boundary; all bytes before that point must
// still be valid printable UTF-8 with no C0/DEL/C1 control characters.
bool validate_and_trim_utf8_printable(char* data, std::size_t& length, bool capped) noexcept
{
    std::size_t i = 0u;
    bool has_non_space = false;

    while (i < length) {
        const auto b0 = static_cast<unsigned char>(data[i]);
        if (b0 < 0x80u) {
            if (b0 < 0x20u || b0 == 0x7Fu)
                return false;
            if (b0 != 0x20u)
                has_non_space = true;
            ++i;
            continue;
        }
        if (b0 >= 0xC2u && b0 <= 0xDFu) {
            if (i + 1u >= length) {
                if (!capped)
                    return false;
                length = i;
                data[length] = '\0';
                break;
            }
            const auto b1 = static_cast<unsigned char>(data[i + 1u]);
            if ((b1 & 0xC0u) != 0x80u || (b0 == 0xC2u && b1 < 0xA0u))
                return false;
            has_non_space = true;
            i += 2u;
            continue;
        }
        if (b0 >= 0xE0u && b0 <= 0xEFu) {
            if (i + 2u >= length) {
                if (!capped)
                    return false;
                if (i + 1u < length) {
                    const auto b1 = static_cast<unsigned char>(data[i + 1u]);
                    if ((b1 & 0xC0u) != 0x80u || (b0 == 0xE0u && b1 < 0xA0u) ||
                        (b0 == 0xEDu && b1 >= 0xA0u)) {
                        return false;
                    }
                }
                length = i;
                data[length] = '\0';
                break;
            }
            const auto b1 = static_cast<unsigned char>(data[i + 1u]);
            const auto b2 = static_cast<unsigned char>(data[i + 2u]);
            if ((b1 & 0xC0u) != 0x80u || (b2 & 0xC0u) != 0x80u)
                return false;
            if ((b0 == 0xE0u && b1 < 0xA0u) || (b0 == 0xEDu && b1 >= 0xA0u))
                return false;
            has_non_space = true;
            i += 3u;
            continue;
        }
        if (b0 >= 0xF0u && b0 <= 0xF4u) {
            if (i + 3u >= length) {
                if (!capped)
                    return false;
                if (i + 1u < length) {
                    const auto b1 = static_cast<unsigned char>(data[i + 1u]);
                    if ((b1 & 0xC0u) != 0x80u || (b0 == 0xF0u && b1 < 0x90u) ||
                        (b0 == 0xF4u && b1 > 0x8Fu)) {
                        return false;
                    }
                }
                if (i + 2u < length) {
                    const auto b2 = static_cast<unsigned char>(data[i + 2u]);
                    if ((b2 & 0xC0u) != 0x80u)
                        return false;
                }
                length = i;
                data[length] = '\0';
                break;
            }
            const auto b1 = static_cast<unsigned char>(data[i + 1u]);
            const auto b2 = static_cast<unsigned char>(data[i + 2u]);
            const auto b3 = static_cast<unsigned char>(data[i + 3u]);
            if ((b1 & 0xC0u) != 0x80u || (b2 & 0xC0u) != 0x80u || (b3 & 0xC0u) != 0x80u)
                return false;
            if ((b0 == 0xF0u && b1 < 0x90u) || (b0 == 0xF4u && b1 > 0x8Fu))
                return false;
            has_non_space = true;
            i += 4u;
            continue;
        }
        return false;
    }

    return length > 0u && has_non_space;
}

bool read_subtitle_text(const char* source, SubtitleText& out) noexcept
{
    if (!source)
        return false;
    TextRead read{source, &out};
    if (invoke_guarded(read_text_thunk, &read).faulted)
        return false;
    return validate_and_trim_utf8_printable(out.bytes.data(), out.length, out.capped);
}

bool is_set_up(const SubtitleNative* native) noexcept
{
    return native && native->game.get_data && native->game.add && native->game.remove;
}

bool subtitle_handle_known(const SubtitleNative& native, uint32_t handle) noexcept
{
    if (handle == 0u)
        return false;
    for (const uint32_t slot : native.active_handles) {
        if (slot == handle)
            return true;
    }
    return false;
}

void remember_subtitle_handle(SubtitleNative& native, uint32_t handle) noexcept
{
    if (handle == 0u || subtitle_handle_known(native, handle))
        return;
    for (uint32_t& slot : native.active_handles) {
        if (slot == 0u) {
            slot = handle;
            return;
        }
    }
    for (uint32_t n = 0u; n < subtitle_tracked_handle_cap; ++n) {
        const uint32_t idx = (native.active_handle_ring + n) % subtitle_tracked_handle_cap;
        if (native.active_handles[idx] == native.last_handle)
            continue;
        native.active_handles[idx] = handle;
        native.active_handle_ring = (idx + 1u) % subtitle_tracked_handle_cap;
        return;
    }
    native.active_handles[native.active_handle_ring] = handle;
    native.active_handle_ring = (native.active_handle_ring + 1u) % subtitle_tracked_handle_cap;
}

void forget_subtitle_handle(SubtitleNative& native, uint32_t handle) noexcept
{
    if (handle == 0u)
        return;
    for (uint32_t& slot : native.active_handles) {
        if (slot == handle)
            slot = 0u;
    }
}

void turn_off(SubtitleNative& native,
              const char* step,
              const void* target,
              const FaultReport& report) noexcept
{
    native.disabled.store(true, std::memory_order_release);
    if (native.on_fault)
        native.on_fault(step, target, report);
}

struct GetDataCall {
    void* (VISE_SUBTITLE_GAME_CALL *fn)() = nullptr;
    void* subtitle_data = nullptr;
};

void get_data_thunk(void* user)
{
    auto& call = *static_cast<GetDataCall*>(user);
    call.subtitle_data = call.fn();
}

struct AddCall {
    uint32_t (VISE_SUBTITLE_GAME_CALL *fn)(void*, uint32_t, const char*) = nullptr;
    void* subtitle_data = nullptr;
    uint32_t duration_ms = 0u;
    const char* text = nullptr;
    uint32_t handle = 0u;
};

void add_thunk(void* user)
{
    auto& call = *static_cast<AddCall*>(user);
    call.handle = call.fn(call.subtitle_data, call.duration_ms, call.text);
}

struct RemoveCall {
    void (VISE_SUBTITLE_GAME_CALL *fn)(void*, uint32_t*) = nullptr;
    void* subtitle_data = nullptr;
    uint32_t handle = 0u;
};

void remove_thunk(void* user)
{
    auto& call = *static_cast<RemoveCall*>(user);
    call.fn(call.subtitle_data, &call.handle);
}

bool show_subtitle_impl(SubtitleNative& native,
                        const char* text,
                        int32_t duration_ms,
                        uint32_t& out_handle,
                        bool& out_faulted) noexcept
{
    out_handle = 0u;
    out_faulted = false;

    if (!is_set_up(&native) || native.disabled.load(std::memory_order_acquire))
        return false;
    if (native.thread_ready && !native.thread_ready())
        return false;

    SubtitleText validated{};
    if (!read_subtitle_text(text, validated))
        return false;

    const uint32_t clamped_ms = clamp_subtitle_duration_ms(duration_ms);

    std::lock_guard<std::mutex> guard(native.mutex);
    if (native.disabled.load(std::memory_order_acquire))
        return false;

    GetDataCall get_call{native.game.get_data, nullptr};
    const FaultReport get_report = invoke_guarded(get_data_thunk, &get_call);
    if (get_report.faulted) {
        out_faulted = true;
        turn_off(native, "get_data", reinterpret_cast<const void*>(native.game.get_data),
                 get_report);
        return false;
    }
    if (!get_call.subtitle_data)
        return false;

    AddCall add_call{native.game.add, get_call.subtitle_data, clamped_ms, validated.bytes.data(),
                     0u};
    const FaultReport add_report = invoke_guarded(add_thunk, &add_call);
    if (add_report.faulted) {
        out_faulted = true;
        turn_off(native, "add", reinterpret_cast<const void*>(native.game.add), add_report);
        return false;
    }

    if (add_call.handle != 0u) {
        native.last_handle = add_call.handle;
        remember_subtitle_handle(native, add_call.handle);
    }
    out_handle = add_call.handle;
    return add_call.handle != 0u;
}

bool clear_subtitle_impl(SubtitleNative& native,
                         uint32_t handle,
                         bool& out_cleared,
                         bool& out_faulted) noexcept
{
    out_cleared = false;
    out_faulted = false;

    if (!is_set_up(&native) || native.disabled.load(std::memory_order_acquire))
        return false;
    if (native.thread_ready && !native.thread_ready())
        return false;

    std::lock_guard<std::mutex> guard(native.mutex);
    if (native.disabled.load(std::memory_order_acquire))
        return false;

    const uint32_t requested = (handle == 0u) ? native.last_handle : handle;
    if (requested == 0u || !subtitle_handle_known(native, requested))
        return false;

    GetDataCall get_call{native.game.get_data, nullptr};
    const FaultReport get_report = invoke_guarded(get_data_thunk, &get_call);
    if (get_report.faulted) {
        out_faulted = true;
        turn_off(native, "get_data", reinterpret_cast<const void*>(native.game.get_data),
                 get_report);
        return false;
    }
    if (!get_call.subtitle_data)
        return false;

    RemoveCall remove_call{native.game.remove, get_call.subtitle_data, requested};
    const FaultReport remove_report = invoke_guarded(remove_thunk, &remove_call);
    if (remove_report.faulted) {
        out_faulted = true;
        turn_off(native, "remove", reinterpret_cast<const void*>(native.game.remove),
                 remove_report);
        return false;
    }

    forget_subtitle_handle(native, requested);
    if (requested == native.last_handle)
        native.last_handle = 0u;
    out_cleared = true;
    return true;
}

} // namespace

uint32_t clamp_subtitle_duration_ms(int32_t duration_ms) noexcept
{
    if (duration_ms <= 0)
        return static_cast<uint32_t>(subtitle_default_duration_ms);
    if (duration_ms > subtitle_max_duration_ms)
        return static_cast<uint32_t>(subtitle_max_duration_ms);
    return static_cast<uint32_t>(duration_ms);
}

bool verify_subtitle_prologues(const uint8_t* get_data_code,
                               const uint8_t* add_code,
                               const uint8_t* remove_code,
                               uintptr_t get_data_rva,
                               uintptr_t expected_singleton_rva) noexcept
{
    if (!get_data_code || !add_code || !remove_code)
        return false;
    PrologueCheck check{get_data_code, add_code, remove_code, get_data_rva, expected_singleton_rva,
                        false};
    const FaultReport report = invoke_guarded(prologue_check_thunk, &check);
    return !report.faulted && check.matched;
}

const char* resolve_subtitle(uintptr_t image_base, uint32_t image_size, SubtitleGame& out) noexcept
{
    if (image_base == 0u || image_size == 0u)
        return "no image base";
    if (image_base > std::numeric_limits<uintptr_t>::max() - static_cast<uintptr_t>(image_size))
        return "image range overflows address space";

    const auto in_bounds = [image_size](uintptr_t rva, std::size_t bytes) noexcept {
        return rva <= static_cast<uintptr_t>(image_size) &&
               bytes <= static_cast<uintptr_t>(image_size) - rva;
    };
    if (!in_bounds(subtitle_get_data_rva, subtitle_get_data_prologue.size()) ||
        !in_bounds(subtitle_add_rva, subtitle_add_prologue.size()) ||
        !in_bounds(subtitle_remove_rva, subtitle_remove_prologue.size()) ||
        !in_bounds(subtitle_singleton_rva, sizeof(void*))) {
        return "subtitle addresses lie outside the game image";
    }

    const auto* const get_data_code =
        reinterpret_cast<const uint8_t*>(image_base + subtitle_get_data_rva);
    const auto* const add_code = reinterpret_cast<const uint8_t*>(image_base + subtitle_add_rva);
    const auto* const remove_code =
        reinterpret_cast<const uint8_t*>(image_base + subtitle_remove_rva);

    if (!verify_subtitle_prologues(get_data_code, add_code, remove_code))
        return "subtitle code bytes differ from 1.0.2.1";

    SubtitleGame game{};
    game.get_data = reinterpret_cast<void* (VISE_SUBTITLE_GAME_CALL *)()>(image_base + subtitle_get_data_rva);
    game.add = reinterpret_cast<uint32_t (VISE_SUBTITLE_GAME_CALL *)(void*, uint32_t, const char*)>(image_base +
                                                                            subtitle_add_rva);
    game.remove = reinterpret_cast<void (VISE_SUBTITLE_GAME_CALL *)(void*, uint32_t*)>(image_base + subtitle_remove_rva);

    if (in_bounds(subtitle_add_speaker_rva, subtitle_add_speaker_prologue.size())) {
        SpeakerCheck speaker{
            reinterpret_cast<const uint8_t*>(image_base + subtitle_add_speaker_rva), false};
        if (!invoke_guarded(speaker_check_thunk, &speaker).faulted && speaker.matched) {
            game.add_speaker =
                reinterpret_cast<uint32_t (VISE_SUBTITLE_GAME_CALL *)(void*, uint32_t, const char*, uint32_t, uint32_t)>(
                    image_base + subtitle_add_speaker_rva);
        }
    }

    out = game;
    return nullptr;
}

uint32_t show_subtitle(SubtitleNative& native, const char* text, int32_t duration_ms) noexcept
{
    uint32_t handle = 0u;
    bool faulted = false;
    (void)show_subtitle_impl(native, text, duration_ms, handle, faulted);
    return handle;
}

bool clear_subtitle(SubtitleNative& native, uint32_t handle) noexcept
{
    bool cleared = false;
    bool faulted = false;
    (void)clear_subtitle_impl(native, handle, cleared, faulted);
    return cleared;
}

vise_status_t subtitle_show_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<SubtitleNative*>(user);
    if (!is_set_up(native))
        return VISE_ERR_INTERNAL;
    if (native->disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count != subtitle_show_native_args)
        return VISE_ERR_INVALID_ARG;
    if (native->thread_ready && !native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    uint32_t handle = 0u;
    bool faulted = false;
    (void)show_subtitle_impl(*native, static_cast<const char*>(ctx.arg_ptr(0)), ctx.arg_i32(1),
                             handle, faulted);
    if (faulted) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INTERNAL;
    }
    ctx.set_return_u64(handle);
    return VISE_OK;
}

vise_status_t subtitle_clear_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<SubtitleNative*>(user);
    if (!is_set_up(native))
        return VISE_ERR_INTERNAL;
    if (native->disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count != subtitle_clear_native_args)
        return VISE_ERR_INVALID_ARG;
    if (ctx.arg_u64(0) > UINT32_MAX)
        return VISE_ERR_INVALID_ARG;
    if (native->thread_ready && !native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    bool cleared = false;
    bool faulted = false;
    (void)clear_subtitle_impl(*native, static_cast<uint32_t>(ctx.arg_u64(0)), cleared, faulted);
    if (faulted) {
        ctx.set_return_u64(0u);
        return VISE_ERR_INTERNAL;
    }
    ctx.set_return_u64(cleared ? 1u : 0u);
    return VISE_OK;
}

} // namespace vise::core
