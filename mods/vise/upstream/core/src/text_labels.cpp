#include <vise/text_labels.hpp>

#include <algorithm>
#include <array>
#include <cstring>
#include <limits>
#include <new>
#include <utility>

#if defined(_WIN32)
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <windows.h>
#else
#  include <cstdlib>
#endif

namespace vise::core {
namespace {

using Override = TextLabelsNative::Override;

struct TextRead {
    const char* source = nullptr;
    std::array<char, text_label_max + 1u> bytes{};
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

// Reads NUL-terminated UTF-8 words of 1 to text_label_max bytes into read.bytes
// (NUL included). False for a null pointer, a fault, a missing NUL, no words,
// invalid UTF-8, or a control character (C0/DEL/C1 included).
bool read_words(const void* source, TextRead& read) noexcept
{
    if (!source)
        return false;
    read.source = static_cast<const char*>(source);
    if (invoke_guarded(read_text_thunk, &read).faulted || !read.terminated || read.length == 0u)
        return false;
    return is_valid_utf8_printable(read.bytes.data(), read.length);
}

char* allocate_store(std::size_t capacity) noexcept
{
#if defined(_WIN32)
    return static_cast<char*>(
        VirtualAlloc(nullptr, capacity, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE));
#else
    return static_cast<char*>(std::calloc(capacity, 1u));
#endif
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

enum class Op { set, clear, keep, get, exists };

struct Work {
    TextLabelsNative* native = nullptr;
    Op op = Op::set;
    uint32_t label = 0u;
    const char* ours = nullptr;
    bool result = false;
    TextRead* read = nullptr; // Op::get: the game's words
};

Override* slot_of(TextLabelsNative& native, uint32_t label) noexcept
{
    for (auto& slot : native.overrides()) {
        if (slot.used && slot.label == label)
            return &slot;
    }
    return nullptr;
}

Override* free_slot(TextLabelsNative& native) noexcept
{
    for (auto& slot : native.overrides()) {
        if (!slot.used)
            return &slot;
    }
    return nullptr;
}

// The label's entry in the loaded tables, looked up now; null when there is
// none or it is not a plain text entry. Called with the game's lock held.
TextEntry* find(const TextLabelsGame& game, uint32_t label)
{
    uint64_t selector = text_label_any_table;
    TextEntry* const entry = game.find_entry(&selector, label, true, nullptr);
    if (!entry || !entry->vtable || entry->vtable[1] != game.get_words)
        return nullptr;
    return entry;
}

// One aligned 8-byte store: a reader on another thread sees the old words or
// the new ones.
void write_words(TextEntry* entry, const char* words)
{
    const char* volatile* const slot = &entry->words;
    *slot = words;
}

// The work done with the game's lock held; it reads and writes game memory
// only through entries it has just looked up.
void work_thunk(void* user)
{
    auto& work = *static_cast<Work*>(user);
    TextLabelsNative& native = *work.native;
    const TextLabelsGame& game = native.game;
    switch (work.op) {
    case Op::set: {
        Override* slot = slot_of(native, work.label);
        TextEntry* const entry = find(game, work.label);
        if (!entry) {
            if (slot)
                slot->used = false; // gone: nothing left to keep
            return;
        }
        if (!slot)
            slot = free_slot(native);
        if (!slot)
            return;
        const char* const current = entry->words;
        // Words set before and still there: the game's own are still the
        // ones remembered. Anything else is the game's own now.
        const char* const original = (slot->used && current == slot->ours) ? slot->original
                                                                             : current;
        write_words(entry, work.ours);
        *slot = Override{work.label, work.ours, original, true};
        work.result = true;
        return;
    }
    case Op::clear: {
        Override* const slot = slot_of(native, work.label);
        if (!slot)
            return;
        TextEntry* const entry = find(game, work.label);
        // Only words that are still ours are given back; words someone else
        // put there since stay.
        if (entry && entry->words == slot->ours)
            write_words(entry, slot->original);
        slot->used = false;
        work.result = true;
        return;
    }
    case Op::get: {
        TextEntry* const entry = find(game, work.label);
        if (!entry || !entry->words)
            return;
        const Override* const slot = slot_of(native, work.label);
        work.read->source = (slot && entry->words == slot->ours) ? slot->original : entry->words;
        read_text_thunk(work.read);
        work.result = work.read->terminated;
        return;
    }
    case Op::keep:
        for (auto& slot : native.overrides()) {
            if (!slot.used)
                continue;
            TextEntry* const entry = find(game, slot.label);
            if (!entry) {
                slot.used = false;
                continue;
            }
            if (entry->words != slot.ours) {
                slot.original = entry->words; // a reload: the game's words again
                write_words(entry, slot.ours);
            }
        }
        return;
    case Op::exists:
        work.result = find(game, work.label) != nullptr;
        return;
    }
}

void disable(TextLabelsNative& native, const char* step, const void* target,
             const FaultReport& report) noexcept
{
    native.disabled.store(true, std::memory_order_release);
    if (native.on_fault)
        native.on_fault(step, target, report);
}

// Runs `work` between the game's lock and unlock; the lock is given back
// whatever the work did. A fault turns the natives off.
vise_status_t run_locked(TextLabelsNative& native, Work& work) noexcept
{
    const TextLabelsGame& game = native.game;
    LockCall lock_call{game.lock, game.text_lock};
    const FaultReport lock_report = invoke_guarded(lock_thunk, &lock_call);
    if (lock_report.faulted) {
        disable(native, "lock", reinterpret_cast<const void*>(game.lock), lock_report);
        return VISE_ERR_INTERNAL;
    }

    const FaultReport work_report = invoke_guarded(work_thunk, &work);

    LockCall unlock_call{game.unlock, game.text_lock};
    const FaultReport unlock_report = invoke_guarded(lock_thunk, &unlock_call);

    if (work_report.faulted)
        disable(native, "find_entry", reinterpret_cast<const void*>(game.find_entry), work_report);
    if (unlock_report.faulted)
        disable(native, "unlock", reinterpret_cast<const void*>(game.unlock), unlock_report);
    if (work_report.faulted || unlock_report.faulted)
        return VISE_ERR_INTERNAL;
    return VISE_OK;
}

bool is_set_up(const TextLabelsNative* native) noexcept
{
    return native && native->thread_ready && native->game.text_lock && native->game.lock &&
           native->game.unlock && native->game.find_entry && native->game.get_words;
}

} // namespace

TextLabelWords::TextLabelWords(uint32_t store_kib) noexcept
    : capacity_(std::clamp(store_kib, text_label_min_store_kib, text_label_max_store_kib) * 1024u)
{
}

TextLabelsNative::TextLabelsNative(uint32_t max_overrides, uint32_t store_kib) noexcept
    : words(store_kib)
{
    const uint32_t clamped =
        std::clamp(max_overrides, text_label_min_overrides, text_label_max_overrides_upper);
    slots_.reset(new (std::nothrow) Override[clamped]{});
    if (slots_)
        slot_count_ = clamped;
}

TextLabelWords::~TextLabelWords() noexcept
{
#if !defined(_WIN32)
    std::free(store_);
    store_ = nullptr;
    used_ = 0u;
#endif
}

const char* TextLabelWords::keep(std::string_view words) noexcept
{
    if (words.empty() || words.size() > text_label_max ||
        words.find('\0') != std::string_view::npos)
        return nullptr;
    for (std::size_t at = 0; at < used_;) {
        const char* const kept = store_ + at;
        const std::size_t length = std::strlen(kept);
        if (std::string_view(kept, length) == words)
            return kept;
        at += length + 1u;
    }
    const std::size_t need = words.size() + 1u;
    if (need > capacity_ - used_)
        return nullptr;
    if (!store_) {
        store_ = allocate_store(capacity_); // never freed (see the class comment)
        if (!store_)
            return nullptr;
    }
    char* const copy = store_ + used_;
    std::memcpy(copy, words.data(), words.size());
    copy[words.size()] = '\0';
    used_ += need;
    return copy;
}

bool resolve_text_labels(const TextLabelsHook& hook, uint64_t image_base, uint32_t image_size,
                         TextLabelsGame& out) noexcept
{
    if (image_base == 0u || image_size == 0u ||
        image_base > std::numeric_limits<uint64_t>::max() - image_size)
        return false;
    for (const uint32_t rva :
         {hook.text_lock, hook.lock, hook.unlock, hook.find_entry, hook.get_words}) {
        if (rva == 0u || rva >= image_size)
            return false;
    }
    const auto at = [image_base](uint32_t rva) {
        return reinterpret_cast<void*>(static_cast<uintptr_t>(image_base + rva));
    };
    TextLabelsGame game{};
    game.text_lock = at(hook.text_lock);
    game.lock = reinterpret_cast<void (VISE_GAME_CALL *)(void*)>(at(hook.lock));
    game.unlock = reinterpret_cast<void (VISE_GAME_CALL *)(void*)>(at(hook.unlock));
    game.find_entry =
        reinterpret_cast<TextEntry* (VISE_GAME_CALL *)(uint64_t*, uint32_t, bool, void*)>(at(hook.find_entry));
    game.get_words = at(hook.get_words);
    out = game;
    return true;
}

vise_status_t text_label_set_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<TextLabelsNative*>(user);
    if (!is_set_up(native))
        return VISE_ERR_INTERNAL;
    if (native->disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count != text_label_set_native_args)
        return VISE_ERR_INVALID_ARG;

    const uint64_t raw_label = ctx.arg_u64(0);
    if (raw_label > std::numeric_limits<uint32_t>::max())
        return VISE_ERR_INVALID_ARG;
    const auto label = static_cast<uint32_t>(raw_label);
    TextRead text{};
    if (!read_words(ctx.arg_ptr(1), text))
        return VISE_ERR_INVALID_ARG;

    if (!native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    const char* notice = nullptr;
    vise_status_t status = VISE_OK;
    {
        std::lock_guard<std::mutex> guard(native->mutex);
        if (native->disabled.load(std::memory_order_acquire))
            return VISE_ERR_UNAVAILABLE;
        if (native->overrides().empty()) {
            ctx.set_return_u64(0u);
            return VISE_OK;
        }

        const bool overrides_full = !slot_of(*native, label) && !free_slot(*native);
        const std::size_t used_before = native->words.used();
        Work work{native, Op::set, label, nullptr, false};
        bool store_full = false;
        if (!overrides_full) {
            work.ours = native->words.keep(std::string_view(text.bytes.data(), text.length));
            if (!work.ours) {
                // Valid words fail keep() either because the store is full or
                // because its first allocation failed; only the former is full.
                store_full = text.length + 1u > native->words.capacity() - native->words.used();
            }
        }
        if (overrides_full || store_full) {
            // Only a label that is really loaded warns, and only once per run.
            Work lookup{native, Op::exists, label, nullptr, false};
            status = run_locked(*native, lookup);
            if (status == VISE_OK) {
                if (lookup.result) {
                    if (overrides_full) {
                        if (native->log && !native->logged_overrides_full) {
                            native->logged_overrides_full = true;
                            notice = native->overrides().size() >= text_label_max_overrides_upper
                                         ? "VISE::_SET_TEXT_LABEL: text_label_max_overrides is at "
                                           "its maximum; use fewer overrides"
                                         : "VISE::_SET_TEXT_LABEL: override slots are full; "
                                           "raise text_label_max_overrides in vise.ini";
                        }
                    } else if (native->log && !native->logged_store_full) {
                        native->logged_store_full = true;
                        notice = native->words.capacity() / 1024u >= text_label_max_store_kib
                                     ? "VISE::_SET_TEXT_LABEL: text_label_store_kib is at its "
                                       "maximum; use fewer words"
                                     : "VISE::_SET_TEXT_LABEL: word store is full; "
                                       "raise text_label_store_kib in vise.ini";
                    }
                }
                ctx.set_return_u64(0u);
            }
        } else if (!work.ours) {
            ctx.set_return_u64(0u); // first allocation failed: not a full store
        } else {
            status = run_locked(*native, work);
            if (status == VISE_OK) {
                if (!work.result)
                    native->words.rewind(used_before);
                ctx.set_return_u64(work.result ? 1u : 0u);
            }
        }
    }
    if (notice)
        native->log(true, notice);
    return status;
}

vise_status_t text_label_clear_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<TextLabelsNative*>(user);
    if (!is_set_up(native))
        return VISE_ERR_INTERNAL;
    if (native->disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count != text_label_clear_native_args)
        return VISE_ERR_INVALID_ARG;

    const uint64_t raw_label = ctx.arg_u64(0);
    if (raw_label > std::numeric_limits<uint32_t>::max())
        return VISE_ERR_INVALID_ARG;
    const auto label = static_cast<uint32_t>(raw_label);
    if (!native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    std::lock_guard<std::mutex> guard(native->mutex);
    if (native->disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (!slot_of(*native, label)) {
        ctx.set_return_u64(0u);
        return VISE_OK;
    }
    Work work{native, Op::clear, label, nullptr, false};
    const vise_status_t status = run_locked(*native, work);
    if (status == VISE_OK)
        ctx.set_return_u64(work.result ? 1u : 0u);
    return status;
}

vise_status_t text_label_get_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<TextLabelsNative*>(user);
    if (!is_set_up(native))
        return VISE_ERR_INTERNAL;
    if (native->disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count != text_label_get_native_args)
        return VISE_ERR_INVALID_ARG;

    const auto label = static_cast<uint32_t>(ctx.arg_u64(0));
    auto* const out = static_cast<char*>(ctx.arg_ptr(1));
    const auto size = static_cast<int32_t>(static_cast<uint32_t>(ctx.arg_u64(2)));
    if (!out || size < 1)
        return VISE_ERR_INVALID_ARG;
    if (!native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    std::lock_guard<std::mutex> guard(native->mutex);
    if (native->disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    TextRead read{};
    Work work{native, Op::get, label, nullptr, false, &read};
    const vise_status_t status = run_locked(*native, work);
    if (status != VISE_OK)
        return status;
    if (!work.result || read.length + 1u > static_cast<std::size_t>(size)) {
        out[0] = '\0';
        ctx.set_return_u64(0u);
        return VISE_OK;
    }
    std::memcpy(out, read.bytes.data(), read.length + 1u);
    ctx.set_return_u64(static_cast<uint64_t>(read.length));
    return VISE_OK;
}

void keep_text_labels(TextLabelsNative& native, std::chrono::steady_clock::time_point now) noexcept
{
    if (!is_set_up(&native) || native.disabled.load(std::memory_order_acquire))
        return;
    std::lock_guard<std::mutex> guard(native.mutex);
    if (native.disabled.load(std::memory_order_acquire))
        return;
    if (native.kept_once && now - native.last_keep < text_label_keep_every)
        return;
    bool any = false;
    for (const auto& slot : native.overrides())
        any = any || slot.used;
    if (!any || !native.thread_ready())
        return;
    native.kept_once = true;
    native.last_keep = now;
    Work work{&native, Op::keep, 0u, nullptr, false};
    (void)run_locked(native, work);
}

bool text_labels_from_located(const LocatorResult& located, TextLabelsHook& out)
{
    if (!located.ok)
        return false;
    struct Field {
        std::string_view name;
        uint32_t TextLabelsHook::*member;
    };
    static constexpr Field fields[] = {
        {"text_lock", &TextLabelsHook::text_lock},
        {"lock", &TextLabelsHook::lock},
        {"unlock", &TextLabelsHook::unlock},
        {"find_entry", &TextLabelsHook::find_entry},
        {"get_words", &TextLabelsHook::get_words},
    };
    TextLabelsHook hook{};
    for (const auto& field : fields) {
        const auto rva = located.rva(field.name);
        if (!rva.has_value())
            return false;
        hook.*field.member = *rva;
    }
    out = std::move(hook);
    return true;
}

bool text_labels_from_partial_located(const LocatorResult& located, uint32_t find_entry_rva,
                                      TextLabelsHook& out)
{
    if (find_entry_rva == 0u)
        return false;
    struct Field {
        std::string_view name;
        uint32_t TextLabelsHook::*member;
    };
    static constexpr Field fields[] = {
        {"text_lock", &TextLabelsHook::text_lock},
        {"lock", &TextLabelsHook::lock},
        {"unlock", &TextLabelsHook::unlock},
        {"get_words", &TextLabelsHook::get_words},
    };
    TextLabelsHook hook{};
    for (const auto& field : fields) {
        const auto rva = located.rva(field.name);
        if (!rva.has_value())
            return false;
        hook.*field.member = *rva;
    }
    hook.find_entry = find_entry_rva;
    out = std::move(hook);
    return true;
}

} // namespace vise::core
