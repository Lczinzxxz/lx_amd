#include <vise/phone_comms.hpp>

#include <new>

#include <cstring>
#include <string_view>

namespace vise::core {
namespace {

struct SmsMessage {
    uint32_t id = 0u;
    uint32_t direction = phone_sms_incoming;
    uint32_t stock_hash = 0u;
    uint32_t label_hash = 0u;
    uint8_t stock_staged = 0u;
    uint8_t label_published = 0u;
    char body[phone_comms_body_cap + 1u] = {};
};

struct SmsReply {
    char text[phone_comms_reply_cap + 1u] = {};
};

struct SmsThread {
    uint32_t contact = 0u;
    uint32_t unread = 0u;
    uint32_t message_count = 0u;
    uint32_t reply_count = 0u;
    uint32_t pending_count = 0u;
    uint8_t used = 0u;
    SmsMessage messages[phone_comms_max_messages] = {};
    SmsReply replies[phone_comms_max_replies] = {};
    uint8_t pending[phone_comms_max_replies] = {};
};

struct Notice {
    uint32_t id = 0u;
    uint32_t contact = 0u;
    uint32_t flags = 0u;
    uint32_t hint_id = 0u;
    uint32_t feed_id = 0u;
    uint32_t label_hash = 0u;
    char sender[phone_comms_sender_cap + 1u] = {};
    char title[phone_comms_title_cap + 1u] = {};
    char body[phone_comms_body_cap + 1u] = {};
};

struct CallRecord {
    uint32_t phase = phone_call_idle;
    uint32_t id = 0u;
    uint32_t contact = 0u;
    uint32_t screen_id = 0u;
    char caller[phone_comms_caller_cap + 1u] = {};
    char status[phone_comms_status_cap + 1u] = {};
};

} // namespace

// Completes the header's forward declaration. The record types above stay
// private; this type has to be vise::core::PhoneCommsStore, not a second
// type hiding in the private namespace.
struct PhoneCommsStore {
    uint32_t next_id = 1u;
    uint32_t notice_count = 0u;
    uint32_t thread_count = 0u;
    uint32_t staged_saves = 0u;
    Notice notices[phone_comms_max_notifications] = {};
    SmsThread threads[phone_comms_max_threads] = {};
    CallRecord call{};
};

namespace {

struct ReadJob {
    const char* src = nullptr;
    char* dst = nullptr;
    std::size_t max_chars = 0u;
    std::size_t length = 0u;
    bool terminated = false;
};

void read_thunk(void* user)
{
    auto& job = *static_cast<ReadJob*>(user);
    for (std::size_t i = 0u; i < job.max_chars; ++i) {
        const char c = job.src[i];
        if (c == '\0') {
            job.dst[i] = '\0';
            job.length = i;
            job.terminated = true;
            return;
        }
        job.dst[i] = c;
    }
    if (job.src[job.max_chars] == '\0') {
        job.dst[job.max_chars] = '\0';
        job.length = job.max_chars;
        job.terminated = true;
    }
}

bool utf8_printable(const char* data, std::size_t length, bool allow_empty,
                     bool allow_newline) noexcept
{
    if (length == 0u)
        return allow_empty;
    bool graphic = false;
    std::size_t i = 0u;
    while (i < length) {
        const auto b0 = static_cast<unsigned char>(data[i]);
        if (b0 < 0x80u) {
            if (allow_newline && b0 == static_cast<unsigned char>('\n')) {
                ++i;
                continue;
            }
            if (b0 < 0x20u || b0 == 0x7Fu)
                return false;
            if (b0 != static_cast<unsigned char>(' '))
                graphic = true;
            ++i;
            continue;
        }
        if (b0 >= 0xC2u && b0 <= 0xDFu) {
            if (i + 1u >= length)
                return false;
            const auto b1 = static_cast<unsigned char>(data[i + 1u]);
            if ((b1 & 0xC0u) != 0x80u)
                return false;
            graphic = true;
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
            if (b0 == 0xE0u && b1 < 0xA0u)
                return false;
            if (b0 == 0xEDu && b1 >= 0xA0u)
                return false;
            graphic = true;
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
            if (b0 == 0xF0u && b1 < 0x90u)
                return false;
            if (b0 == 0xF4u && b1 >= 0x90u)
                return false;
            graphic = true;
            i += 4u;
            continue;
        }
        return false;
    }
    return graphic;
}

vise_status_t read_utf8(const char* src, char* dst, std::size_t max_chars, std::size_t& out_len,
                        bool allow_empty, bool allow_newline) noexcept
{
    out_len = 0u;
    dst[0] = '\0';
    if (!src)
        return allow_empty ? VISE_OK : VISE_ERR_INVALID_ARG;
    ReadJob job{src, dst, max_chars, 0u, false};
    const FaultReport report = invoke_guarded(&read_thunk, &job);
    if (report.faulted || !job.terminated)
        return VISE_ERR_INVALID_ARG;
    if (!utf8_printable(dst, job.length, allow_empty, allow_newline))
        return VISE_ERR_INVALID_ARG;
    out_len = job.length;
    return VISE_OK;
}

void copy_text(char* dst, std::size_t cap, const char* src, std::size_t length) noexcept
{
    if (length > cap)
        length = cap;
    if (length != 0u)
        std::memcpy(dst, src, length);
    dst[length] = '\0';
}

bool u32_arg(uint64_t raw, uint32_t& out) noexcept
{
    if (raw > 0xffffffffull)
        return false;
    out = static_cast<uint32_t>(raw);
    return true;
}

uint32_t take_id(PhoneCommsStore& store) noexcept
{
    uint32_t id = store.next_id == 0u ? 1u : store.next_id;
    uint32_t next = id + 1u;
    store.next_id = next == 0u ? 1u : next;
    return id;
}

SmsThread* find_thread(PhoneCommsStore& store, uint32_t contact) noexcept
{
    for (auto& thread : store.threads) {
        if (thread.used != 0u && thread.contact == contact)
            return &thread;
    }
    return nullptr;
}

// Field by field. Avoids a large stack temporary and the GCC 13/14
// gimple_add_tmp_var ICE on `thread = SmsThread{}`.
void reset_thread(SmsThread& thread) noexcept
{
    thread.contact = 0u;
    thread.unread = 0u;
    thread.message_count = 0u;
    thread.reply_count = 0u;
    thread.pending_count = 0u;
    thread.used = 0u;
    for (auto& message : thread.messages)
        message = SmsMessage{};
    for (auto& reply : thread.replies)
        reply = SmsReply{};
    for (auto& pending : thread.pending)
        pending = 0u;
}

SmsThread* alloc_thread(PhoneCommsStore& store, uint32_t contact) noexcept
{
    if (store.thread_count >= phone_comms_max_threads)
        return nullptr;
    for (auto& thread : store.threads) {
        if (thread.used != 0u)
            continue;
        reset_thread(thread);
        thread.used = 1u;
        thread.contact = contact;
        ++store.thread_count;
        return &thread;
    }
    return nullptr;
}

SmsMessage* find_message(PhoneCommsStore& store, uint32_t message_id) noexcept
{
    for (auto& thread : store.threads) {
        if (thread.used == 0u)
            continue;
        for (uint32_t i = 0u; i < thread.message_count; ++i) {
            if (thread.messages[i].id == message_id)
                return &thread.messages[i];
        }
    }
    return nullptr;
}

enum class HookKind {
    hint,
    feed,
    label,
    stock,
    call_show,
    call_update,
    call_end,
};

struct FaultNote {
    void (*fn)(const char* step, const void* target, const FaultReport& report) noexcept = nullptr;
    const char* step = nullptr;
    const void* target = nullptr;
    const FaultReport* report = nullptr;
};

void fault_note_thunk(void* user)
{
    auto& note = *static_cast<FaultNote*>(user);
    note.fn(note.step, note.target, *note.report);
}

void disable_hook(PhoneCommsNative& native, HookKind kind, const char* step, const void* target,
                  const FaultReport& report) noexcept
{
    void (*callback)(const char* step, const void* target, const FaultReport& report) noexcept =
        nullptr;
    {
        std::lock_guard<std::mutex> lock(native.mutex);
        switch (kind) {
        case HookKind::hint:
            native.hooks.post_hint = nullptr;
            break;
        case HookKind::feed:
            native.hooks.post_feed = nullptr;
            break;
        case HookKind::label:
            native.hooks.set_label = nullptr;
            native.hooks.clear_label = nullptr;
            break;
        case HookKind::stock:
            native.hooks.add_stock_message = nullptr;
            native.hooks.undo_stock_message = nullptr;
            break;
        case HookKind::call_show:
            native.hooks.call_show = nullptr;
            break;
        case HookKind::call_update:
            native.hooks.call_update = nullptr;
            break;
        case HookKind::call_end:
            native.hooks.call_end = nullptr;
            break;
        }
        callback = native.hooks.on_fault;
    }
    if (!callback)
        return;
    FaultNote note{callback, step, target, &report};
    (void)invoke_guarded(&fault_note_thunk, &note);
}

struct HintCall {
    decltype(PhoneCommsHooks::post_hint) fn = nullptr;
    void* user = nullptr;
    uint32_t contact = 0u;
    const char* title = nullptr;
    const char* body = nullptr;
    uint32_t style = 0u;
    uint64_t picture = 0;
    uint32_t duration_ms = 4000;
    uint32_t id = 0u;
};

void hint_thunk(void* user)
{
    auto& call = *static_cast<HintCall*>(user);
    call.id = call.fn(call.user, call.contact, call.title, call.body, call.style, call.picture,
                      call.duration_ms);
}

uint32_t guard_post(PhoneCommsNative& native, HookKind kind, HintCall& call,
                    const char* step) noexcept
{
    if (!call.fn)
        return 0u;
    const FaultReport report = invoke_guarded(&hint_thunk, &call);
    if (!report.faulted)
        return call.id;
    disable_hook(native, kind, step, reinterpret_cast<const void*>(call.fn), report);
    return 0u;
}

struct LabelCall {
    bool (*fn)(void*, uint32_t, const char*) = nullptr;
    void* user = nullptr;
    uint32_t hash = 0u;
    const char* text = nullptr;
    bool ok = false;
};

void label_thunk(void* user)
{
    auto& call = *static_cast<LabelCall*>(user);
    call.ok = call.fn(call.user, call.hash, call.text);
}

bool guard_label(PhoneCommsNative& native, LabelCall& call) noexcept
{
    if (!call.fn)
        return false;
    const FaultReport report = invoke_guarded(&label_thunk, &call);
    if (!report.faulted)
        return call.ok;
    disable_hook(native, HookKind::label, "set_label", reinterpret_cast<const void*>(call.fn),
                 report);
    return false;
}

struct LabelClearCall {
    bool (*fn)(void*, uint32_t) = nullptr;
    void* user = nullptr;
    uint32_t hash = 0u;
    bool ok = false;
};

void label_clear_thunk(void* user)
{
    auto& call = *static_cast<LabelClearCall*>(user);
    call.ok = call.fn(call.user, call.hash);
}

bool guard_label_clear(PhoneCommsNative& native, LabelClearCall& call) noexcept
{
    if (!call.fn)
        return true;
    const FaultReport report = invoke_guarded(&label_clear_thunk, &call);
    if (!report.faulted)
        return true;
    disable_hook(native, HookKind::label, "clear_label", reinterpret_cast<const void*>(call.fn),
                 report);
    return true;
}

struct StockCall {
    bool (*fn)(void*, uint32_t) = nullptr;
    void* user = nullptr;
    uint32_t hash = 0u;
    bool ok = false;
};

void stock_thunk(void* user)
{
    auto& call = *static_cast<StockCall*>(user);
    call.ok = call.fn(call.user, call.hash);
}

bool guard_stock(PhoneCommsNative& native, StockCall& call, bool undo) noexcept
{
    if (!call.fn)
        return false;
    const FaultReport report = invoke_guarded(&stock_thunk, &call);
    if (!report.faulted)
        return call.ok;
    disable_hook(native, HookKind::stock, undo ? "undo_stock" : "add_stock",
                 reinterpret_cast<const void*>(call.fn), report);
    return false;
}

struct ShowCall {
    uint32_t (*fn)(void*, const char*, const char*, uint64_t) = nullptr;
    void* user = nullptr;
    const char* caller = nullptr;
    const char* status = nullptr;
    uint32_t id = 0u;
};

void show_thunk(void* user)
{
    auto& call = *static_cast<ShowCall*>(user);
    call.id = call.fn(call.user, call.caller, call.status, 0u);
}

struct UpdateCall {
    bool (*fn)(void*, uint32_t, const char*, const char*, int32_t) = nullptr;
    void* user = nullptr;
    uint32_t screen_id = 0u;
    const char* caller = nullptr;
    const char* status = nullptr;
    int32_t state = 0;
    bool ok = false;
};

void update_thunk(void* user)
{
    auto& call = *static_cast<UpdateCall*>(user);
    call.ok = call.fn(call.user, call.screen_id, call.caller, call.status, call.state);
}

struct EndCall {
    bool (*fn)(void*, uint32_t) = nullptr;
    void* user = nullptr;
    uint32_t screen_id = 0u;
    bool ok = false;
};

void end_thunk(void* user)
{
    auto& call = *static_cast<EndCall*>(user);
    call.ok = call.fn(call.user, call.screen_id);
}

bool parse_replies(const char* blob, std::size_t length, SmsReply* out, uint32_t& out_count) noexcept
{
    out_count = 0u;
    if (length == 0u)
        return true;
    std::size_t start = 0u;
    for (std::size_t i = 0u; i <= length; ++i) {
        const bool split = i == length || blob[i] == '\n';
        if (!split) {
            if (blob[i] == '\r')
                return false;
            continue;
        }
        const std::size_t line = i - start;
        if (line == 0u || line > phone_comms_reply_cap || out_count >= phone_comms_max_replies)
            return false;
        if (!utf8_printable(blob + start, line, false, false))
            return false;
        copy_text(out[out_count].text, phone_comms_reply_cap, blob + start, line);
        ++out_count;
        start = i + 1u;
    }
    return out_count != 0u || length == 0u;
}

bool queue_reply(PhoneCommsStore& store, SmsThread& thread, uint32_t index) noexcept
{
    if (index >= thread.reply_count)
        return false;
    if (thread.message_count >= phone_comms_max_messages)
        return false;
    if (thread.pending_count >= phone_comms_max_replies)
        return false;
    SmsMessage& message = thread.messages[thread.message_count];
    message = SmsMessage{};
    message.id = take_id(store);
    message.direction = phone_sms_outgoing;
    copy_text(message.body, phone_comms_body_cap, thread.replies[index].text,
              std::strlen(thread.replies[index].text));
    ++thread.message_count;
    thread.pending[thread.pending_count] = static_cast<uint8_t>(index);
    ++thread.pending_count;
    return true;
}

int32_t consume_reply(SmsThread& thread) noexcept
{
    if (thread.pending_count == 0u)
        return -1;
    const int32_t index = static_cast<int32_t>(thread.pending[0]);
    for (uint32_t i = 1u; i < thread.pending_count; ++i)
        thread.pending[i - 1u] = thread.pending[i];
    --thread.pending_count;
    return index;
}

bool undo_staged(PhoneCommsNative& native, uint32_t contact_filter) noexcept
{
    for (;;) {
        uint32_t hash = 0u;
        uint32_t message_id = 0u;
        bool (*undo)(void*, uint32_t) = nullptr;
        void* user = nullptr;
        {
            std::lock_guard<std::mutex> lock(native.mutex);
            if (!native.store)
                return false;
            SmsMessage* found = nullptr;
            for (auto& thread : native.store->threads) {
                if (thread.used == 0u)
                    continue;
                if (contact_filter != 0u && thread.contact != contact_filter)
                    continue;
                for (uint32_t i = 0u; i < thread.message_count; ++i) {
                    if (thread.messages[i].stock_staged == 0u)
                        continue;
                    found = &thread.messages[i];
                    break;
                }
                if (found)
                    break;
            }
            if (!found)
                return true;
            hash = found->stock_hash;
            message_id = found->id;
            undo = native.hooks.undo_stock_message;
            user = native.hooks.user;
            if (!undo)
                return false;
        }
        StockCall call{undo, user, hash, false};
        const bool ok = guard_stock(native, call, true);
        if (!ok)
            return false;
        std::lock_guard<std::mutex> lock(native.mutex);
        if (!native.store)
            return false;
        SmsMessage* message = find_message(*native.store, message_id);
        if (message && message->stock_staged != 0u) {
            message->stock_staged = 0u;
            if (native.store->staged_saves != 0u)
                --native.store->staged_saves;
        }
    }
}

void withdraw_labels(PhoneCommsNative& native, uint32_t contact_filter) noexcept
{
    for (;;) {
        uint32_t hash = 0u;
        uint32_t message_id = 0u;
        uint32_t notice_id = 0u;
        bool (*clear_fn)(void*, uint32_t) = nullptr;
        void* user = nullptr;
        {
            std::lock_guard<std::mutex> lock(native.mutex);
            if (!native.store)
                return;
            bool found = false;
            if (contact_filter == 0u) {
                for (auto& notice : native.store->notices) {
                    if (notice.id == 0u || notice.label_hash == 0u)
                        continue;
                    hash = notice.label_hash;
                    notice_id = notice.id;
                    found = true;
                    break;
                }
            }
            if (!found) {
                for (auto& thread : native.store->threads) {
                    if (thread.used == 0u)
                        continue;
                    if (contact_filter != 0u && thread.contact != contact_filter)
                        continue;
                    for (uint32_t i = 0u; i < thread.message_count; ++i) {
                        if (thread.messages[i].label_published == 0u)
                            continue;
                        hash = thread.messages[i].label_hash;
                        message_id = thread.messages[i].id;
                        found = true;
                        break;
                    }
                    if (found)
                        break;
                }
            }
            if (!found)
                return;
            clear_fn = native.hooks.clear_label;
            user = native.hooks.user;
        }
        if (clear_fn) {
            LabelClearCall call{clear_fn, user, hash, false};
            (void)guard_label_clear(native, call);
        }
        std::lock_guard<std::mutex> lock(native.mutex);
        if (!native.store)
            return;
        if (notice_id != 0u) {
            for (uint32_t i = 0u; i < native.store->notice_count; ++i) {
                if (native.store->notices[i].id == notice_id)
                    native.store->notices[i].label_hash = 0u;
            }
        } else if (message_id != 0u) {
            SmsMessage* message = find_message(*native.store, message_id);
            if (message)
                message->label_published = 0u;
        }
    }
}

void end_screen(PhoneCommsNative& native, uint32_t screen_id) noexcept
{
    if (screen_id == 0u)
        return;
    bool (*fn)(void*, uint32_t) = nullptr;
    void* user = nullptr;
    {
        std::lock_guard<std::mutex> lock(native.mutex);
        fn = native.hooks.call_end;
        user = native.hooks.user;
    }
    if (!fn)
        return;
    EndCall call{fn, user, screen_id, false};
    const FaultReport report = invoke_guarded(&end_thunk, &call);
    if (report.faulted)
        disable_hook(native, HookKind::call_end, "call_end", reinterpret_cast<const void*>(fn),
                     report);
}

bool ensure_open(PhoneCommsNative& native) noexcept
{
    return native.store != nullptr && !native.closed;
}

// Field by field. A full temporary is hundreds of kilobytes and would sit on
// the caller's stack.
void blank_store(PhoneCommsStore& store) noexcept
{
    store.next_id = 1u;
    store.notice_count = 0u;
    store.thread_count = 0u;
    store.staged_saves = 0u;
    store.call = CallRecord{};
    for (auto& notice : store.notices)
        notice = Notice{};
    for (auto& thread : store.threads)
        reset_thread(thread);
}

} // namespace

PhoneCommsNative::PhoneCommsNative() noexcept : store(new (std::nothrow) PhoneCommsStore()) {}

PhoneCommsNative::~PhoneCommsNative()
{
    phone_comms_shutdown(*this);
}

vise_status_t register_phone_comms(NativeRegistry& registry, PhoneCommsNative& native) noexcept
{
    const struct Item {
        uint64_t hash;
        NativeHandler handler;
        const char* name;
    } items[] = {
        {phone_notify_native_hash, &phone_notify_native, phone_notify_native_name},
        {sms_send_native_hash, &sms_send_native, sms_send_native_name},
        {sms_set_replies_native_hash, &sms_set_replies_native, sms_set_replies_native_name},
        {sms_poll_reply_native_hash, &sms_poll_reply_native, sms_poll_reply_native_name},
        {sms_clear_thread_native_hash, &sms_clear_thread_native, sms_clear_thread_native_name},
        {phone_incoming_call_native_hash, &phone_incoming_call_native, phone_incoming_call_native_name},
        {phone_call_state_native_hash, &phone_call_state_native, phone_call_state_native_name},
        {phone_end_call_native_hash, &phone_end_call_native, phone_end_call_native_name},
    };
    uint64_t added[8] = {};
    uint32_t added_count = 0u;
    for (const auto& item : items) {
        if (registry.contains(item.hash)) {
            for (uint32_t i = 0u; i < added_count; ++i)
                (void)registry.unregister_native(added[i]);
            return VISE_ERR_ALREADY_REGISTERED;
        }
        const vise_status_t status =
            registry.register_native(item.hash, item.handler, &native, item.name);
        if (status != VISE_OK) {
            for (uint32_t i = 0u; i < added_count; ++i)
                (void)registry.unregister_native(added[i]);
            return status;
        }
        added[added_count] = item.hash;
        ++added_count;
    }
    return VISE_OK;
}

void phone_comms_set_hooks(PhoneCommsNative& native, const PhoneCommsHooks& hooks) noexcept
{
    std::lock_guard<std::mutex> lock(native.mutex);
    if (native.closed)
        return;
    native.hooks = hooks;
}

void phone_comms_shutdown(PhoneCommsNative& native) noexcept
{
    uint32_t screen_id = 0u;
    bool end_live = false;
    {
        std::lock_guard<std::mutex> lock(native.mutex);
        if (!native.store || native.closed)
            return;
        native.closed = true;
        end_live = native.store->call.phase == phone_call_ringing ||
                   native.store->call.phase == phone_call_active;
        screen_id = native.store->call.screen_id;
    }
    (void)undo_staged(native, 0u);
    withdraw_labels(native, 0u);
    if (end_live)
        end_screen(native, screen_id);
    std::lock_guard<std::mutex> lock(native.mutex);
    if (native.store)
        blank_store(*native.store);
    native.hooks = {};
    native.closed = true;
}

static vise_status_t post_phone_notification(
    PhoneCommsNative& native, uint32_t contact, const char* sender, const char* title,
    const char* body, uint32_t flags, uint32_t& out_id, uint64_t picture,
    uint32_t duration_ms, bool transient) noexcept
{
    out_id = 0u;
    if (duration_ms > 60000 || (flags & ~phone_notify_flag_mask) != 0u)
        return VISE_ERR_INVALID_ARG;
    char sender_buf[phone_comms_sender_cap + 1u] = {};
    char title_buf[phone_comms_title_cap + 1u] = {};
    char body_buf[phone_comms_body_cap + 1u] = {};
    std::size_t sender_len = 0u;
    std::size_t title_len = 0u;
    std::size_t body_len = 0u;
    const vise_status_t sender_status =
        read_utf8(sender, sender_buf, phone_comms_sender_cap, sender_len, true, false);
    if (sender_status != VISE_OK)
        return sender_status;
    const vise_status_t title_status =
        read_utf8(title, title_buf, phone_comms_title_cap, title_len, true, false);
    if (title_status != VISE_OK)
        return title_status;
    const vise_status_t body_status =
        read_utf8(body, body_buf, phone_comms_body_cap, body_len, false, false);
    if (body_status != VISE_OK)
        return body_status;
    if (contact == 0u) {
        if (sender_len == 0u)
            return VISE_ERR_INVALID_ARG;
        contact = joaat(std::string_view(sender_buf, sender_len));
        if (contact == 0u)
            return VISE_ERR_INVALID_ARG;
    }

    char shown_title[phone_comms_title_cap + 1u] = {};
    if (title_len != 0u)
        copy_text(shown_title, phone_comms_title_cap, title_buf, title_len);
    else if (sender_len != 0u)
        copy_text(shown_title, phone_comms_title_cap, sender_buf, sender_len);
    else
        copy_text(shown_title, phone_comms_title_cap, "Phone", 5u);

    PhoneCommsHooks hooks{};
    {
        std::lock_guard<std::mutex> lock(native.mutex);
        if (!ensure_open(native))
            return native.store ? VISE_ERR_UNAVAILABLE : VISE_ERR_OUT_OF_MEMORY;
        if (!transient && native.store->notice_count >= phone_comms_max_notifications)
            return VISE_ERR_OUT_OF_MEMORY;
        hooks = native.hooks;
    }

    uint32_t hint_id = 0u;
    uint32_t feed_id = 0u;
    uint32_t label_hash = 0u;
    const bool silent = (flags & phone_notify_silent) != 0u;
    if (!silent) {
        HintCall hint{hooks.post_hint, hooks.user, contact, shown_title, body_buf, flags, picture, duration_ms};
        hint_id = guard_post(native, HookKind::hint, hint, "post_hint");
        HintCall feed{hooks.post_feed, hooks.user, contact, shown_title, body_buf, flags, picture, duration_ms};
        feed_id = guard_post(native, HookKind::feed, feed, "post_feed");
    }
    // The timed Luau path has no label to withdraw or record to query.
    // Its own VM queue bounds live rows, so expired SMS do not exhaust the store.
    if (transient) {
        out_id = hint_id ? hint_id : feed_id;
        return out_id ? VISE_OK : VISE_ERR_UNAVAILABLE;
    }
    if ((flags & phone_notify_label) != 0u && hooks.set_label) {
        LabelCall label{hooks.set_label, hooks.user, contact, body_buf, false};
        if (guard_label(native, label))
            label_hash = contact;
    }

    std::lock_guard<std::mutex> lock(native.mutex);
    if (!ensure_open(native))
        return VISE_ERR_UNAVAILABLE;
    if (native.store->notice_count >= phone_comms_max_notifications)
        return VISE_ERR_OUT_OF_MEMORY;
    Notice& notice = native.store->notices[native.store->notice_count];
    notice = Notice{};
    notice.id = take_id(*native.store);
    notice.contact = contact;
    notice.flags = flags;
    notice.hint_id = hint_id;
    notice.feed_id = feed_id;
    notice.label_hash = label_hash;
    copy_text(notice.sender, phone_comms_sender_cap, sender_buf, sender_len);
    copy_text(notice.title, phone_comms_title_cap, title_buf, title_len);
    copy_text(notice.body, phone_comms_body_cap, body_buf, body_len);
    ++native.store->notice_count;
    out_id = notice.id;
    return VISE_OK;
}

vise_status_t phone_notify(PhoneCommsNative& native, uint32_t contact, const char* sender,
                           const char* title, const char* body, uint32_t flags,
                           uint32_t& out_id) noexcept
{
    return post_phone_notification(native, contact, sender, title, body, flags, out_id, 0, 4000, false);
}

vise_status_t phone_sms_send(PhoneCommsNative& native, uint32_t contact, const char* body,
                             int32_t direction, uint32_t stock_hash, uint32_t& out_id) noexcept
{
    out_id = 0u;
    if (contact == 0u || (direction != static_cast<int32_t>(phone_sms_incoming) &&
                          direction != static_cast<int32_t>(phone_sms_outgoing)))
        return VISE_ERR_INVALID_ARG;
    char body_buf[phone_comms_body_cap + 1u] = {};
    std::size_t body_len = 0u;
    const vise_status_t body_status =
        read_utf8(body, body_buf, phone_comms_body_cap, body_len, false, false);
    if (body_status != VISE_OK)
        return body_status;

    PhoneCommsHooks hooks{};
    {
        std::lock_guard<std::mutex> lock(native.mutex);
        if (!ensure_open(native))
            return native.store ? VISE_ERR_UNAVAILABLE : VISE_ERR_OUT_OF_MEMORY;
        SmsThread* thread = find_thread(*native.store, contact);
        if (!thread && native.store->thread_count >= phone_comms_max_threads)
            return VISE_ERR_OUT_OF_MEMORY;
        if (thread && thread->message_count >= phone_comms_max_messages)
            return VISE_ERR_OUT_OF_MEMORY;
        hooks = native.hooks;
    }

    // Words go out through the text-label hook a mod would use before
    // VISE::_ADD_TEXT_MESSAGE. The save-slot writer runs only when the host
    // also installed an undo, and clear/shutdown always runs that undo.
    uint32_t label_hash = 0u;
    bool staged = false;
    if (stock_hash != 0u && hooks.set_label) {
        LabelCall label{hooks.set_label, hooks.user, stock_hash, body_buf, false};
        if (guard_label(native, label))
            label_hash = stock_hash;
    }
    if (stock_hash != 0u && hooks.add_stock_message && hooks.undo_stock_message) {
        StockCall add{hooks.add_stock_message, hooks.user, stock_hash, false};
        staged = guard_stock(native, add, false);
    }

    bool committed = false;
    bool closed_now = false;
    bool (*undo)(void*, uint32_t) = nullptr;
    bool (*clear_fn)(void*, uint32_t) = nullptr;
    void* hook_user = nullptr;
    {
        std::lock_guard<std::mutex> lock(native.mutex);
        if (!ensure_open(native)) {
            closed_now = native.store != nullptr;
        } else {
            SmsThread* thread = find_thread(*native.store, contact);
            if (!thread)
                thread = alloc_thread(*native.store, contact);
            if (thread && thread->message_count < phone_comms_max_messages) {
                SmsMessage& message = thread->messages[thread->message_count];
                message = SmsMessage{};
                message.id = take_id(*native.store);
                message.direction = static_cast<uint32_t>(direction);
                message.stock_hash = stock_hash;
                message.label_hash = label_hash;
                message.label_published = label_hash != 0u ? 1u : 0u;
                message.stock_staged = staged ? 1u : 0u;
                copy_text(message.body, phone_comms_body_cap, body_buf, body_len);
                ++thread->message_count;
                if (direction == static_cast<int32_t>(phone_sms_incoming) &&
                    thread->unread != 0xffffffffu)
                    ++thread->unread;
                if (staged)
                    ++native.store->staged_saves;
                out_id = message.id;
                committed = true;
            }
        }
        if (!committed) {
            undo = native.hooks.undo_stock_message;
            clear_fn = native.hooks.clear_label;
            hook_user = native.hooks.user;
        }
    }
    if (committed) {
        if (hooks.messenger_upsert) {
            try {
                (void)hooks.messenger_upsert(hooks.user, contact, body_buf,
                                             direction == static_cast<int32_t>(phone_sms_incoming));
            } catch (...) {
            }
        }
        return VISE_OK;
    }
    if (staged && undo) {
        StockCall call{undo, hook_user, stock_hash, false};
        (void)guard_stock(native, call, true);
    }
    if (label_hash != 0u && clear_fn) {
        LabelClearCall clear{clear_fn, hook_user, label_hash, false};
        (void)guard_label_clear(native, clear);
    }
    return closed_now ? VISE_ERR_UNAVAILABLE : VISE_ERR_OUT_OF_MEMORY;
}

vise_status_t phone_sms_set_replies(PhoneCommsNative& native, uint32_t contact, const char* replies,
                                    int32_t& out_count) noexcept
{
    out_count = -1;
    if (contact == 0u)
        return VISE_ERR_INVALID_ARG;
    char blob[phone_comms_reply_blob_cap + 1u] = {};
    std::size_t length = 0u;
    const vise_status_t status =
        read_utf8(replies, blob, phone_comms_reply_blob_cap, length, true, true);
    if (status != VISE_OK)
        return status;
    SmsReply parsed[phone_comms_max_replies] = {};
    uint32_t parsed_count = 0u;
    if (!parse_replies(blob, length, parsed, parsed_count))
        return VISE_ERR_INVALID_ARG;

    bool (*set_replies_hook)(void*, uint32_t, const char* const*, uint32_t) = nullptr;
    void* hook_user = nullptr;
    {
        std::lock_guard<std::mutex> lock(native.mutex);
        if (!ensure_open(native))
            return native.store ? VISE_ERR_UNAVAILABLE : VISE_ERR_OUT_OF_MEMORY;
        SmsThread* thread = find_thread(*native.store, contact);
        if (!thread) {
            if (parsed_count == 0u) {
                out_count = 0;
                return VISE_OK;
            }
            thread = alloc_thread(*native.store, contact);
            if (!thread)
                return VISE_ERR_OUT_OF_MEMORY;
        }
        thread->reply_count = parsed_count;
        thread->pending_count = 0u;
        for (uint32_t i = 0u; i < phone_comms_max_replies; ++i)
            thread->replies[i] = i < parsed_count ? parsed[i] : SmsReply{};
        out_count = static_cast<int32_t>(parsed_count);
        set_replies_hook = native.hooks.messenger_set_replies;
        hook_user = native.hooks.user;
    }
    if (set_replies_hook) {
        const char* ptrs[phone_comms_max_replies]{};
        for (uint32_t i = 0u; i < parsed_count; ++i)
            ptrs[i] = parsed[i].text;
        try {
            (void)set_replies_hook(hook_user, contact, ptrs, parsed_count);
        } catch (...) {
        }
    }
    return VISE_OK;
}

vise_status_t phone_sms_poll_reply(PhoneCommsNative& native, uint32_t contact, int32_t choice,
                                   int32_t& out_reply, uint32_t& out_unread) noexcept
{
    out_reply = -1;
    out_unread = 0u;
    if (contact == 0u)
        return VISE_ERR_INVALID_ARG;
    if (choice == -2) {
        bool (*poll_open)(void*, uint32_t) = nullptr;
        void* hook_user = nullptr;
        uint32_t first_message = 0u;
        {
            std::lock_guard<std::mutex> lock(native.mutex);
            if (!ensure_open(native))
                return native.store ? VISE_ERR_UNAVAILABLE : VISE_ERR_OUT_OF_MEMORY;
            poll_open = native.hooks.messenger_poll_open;
            hook_user = native.hooks.user;
            if (SmsThread* t = find_thread(*native.store, contact)) {
                out_unread = t->unread;
                first_message = t->messages[0].id;
            }
        }
        if (poll_open) {
            try {
                out_reply = poll_open(hook_user, contact) ? 1 : 0;
            } catch (...) {
                out_reply = 0;
            }
        } else {
            out_reply = 0;
        }
        if (out_reply == 1 && out_unread) {
            // Keep the pre-poll count as the second result. Preserve arrivals
            // and replacement threads created while the UI hook ran.
            std::lock_guard<std::mutex> lock(native.mutex);
            auto* t = native.store ? find_thread(*native.store, contact) : nullptr;
            if (t && t->messages[0].id == first_message && t->unread >= out_unread)
                t->unread -= out_unread;
        }
        return VISE_OK;
    }
    if (choice == -3) {
        int32_t (*poll_reply)(void*, uint32_t) = nullptr;
        void* hook_user = nullptr;
        {
            std::lock_guard<std::mutex> lock(native.mutex);
            if (!ensure_open(native))
                return native.store ? VISE_ERR_UNAVAILABLE : VISE_ERR_OUT_OF_MEMORY;
            poll_reply = native.hooks.messenger_poll_reply;
            hook_user = native.hooks.user;
            if (SmsThread* t = find_thread(*native.store, contact))
                out_unread = t->unread;
        }
        if (poll_reply) {
            try {
                out_reply = poll_reply(hook_user, contact);
            } catch (...) {
                out_reply = -1;
            }
        } else {
            out_reply = -1;
        }
        return VISE_OK;
    }
    std::lock_guard<std::mutex> lock(native.mutex);
    if (!ensure_open(native))
        return native.store ? VISE_ERR_UNAVAILABLE : VISE_ERR_OUT_OF_MEMORY;
    SmsThread* thread = find_thread(*native.store, contact);
    if (!thread)
        return VISE_OK;
    if (choice >= 0) {
        if (!queue_reply(*native.store, *thread, static_cast<uint32_t>(choice)))
            out_reply = -1;
        else
            out_reply = choice;
        out_unread = thread->unread;
        return VISE_OK;
    }
    out_unread = thread->unread;
    thread->unread = 0u;
    out_reply = consume_reply(*thread);
    return VISE_OK;
}

vise_status_t phone_sms_clear(PhoneCommsNative& native, uint32_t contact, bool& out_ok) noexcept
{
    out_ok = false;
    if (!native.store)
        return VISE_ERR_OUT_OF_MEMORY;
    if (contact == 0u) {
        for (;;) {
            uint32_t next = 0u;
            {
                std::lock_guard<std::mutex> lock(native.mutex);
                if (native.closed)
                    return VISE_ERR_UNAVAILABLE;
                for (const auto& thread : native.store->threads) {
                    if (thread.used != 0u) {
                        next = thread.contact;
                        break;
                    }
                }
            }
            if (next == 0u) {
                out_ok = true;
                return VISE_OK;
            }
            bool one = false;
            const vise_status_t status = phone_sms_clear(native, next, one);
            if (status != VISE_OK)
                return status;
            if (!one)
                return VISE_OK;
        }
    }

    if (!undo_staged(native, contact))
        return VISE_OK;
    withdraw_labels(native, contact);
    bool (*remove_fn)(void*, uint32_t) = nullptr;
    void* hook_user = nullptr;
    {
        std::lock_guard<std::mutex> lock(native.mutex);
        if (!ensure_open(native))
            return native.closed ? VISE_ERR_UNAVAILABLE : VISE_ERR_OUT_OF_MEMORY;
        remove_fn = native.hooks.messenger_remove;
        hook_user = native.hooks.user;
        SmsThread* thread = find_thread(*native.store, contact);
        if (!thread)
            return VISE_OK;
        reset_thread(*thread);
        if (native.store->thread_count != 0u)
            --native.store->thread_count;
        out_ok = true;
    }
    if (remove_fn) {
        try {
            (void)remove_fn(hook_user, contact);
        } catch (...) {
        }
    }
    return VISE_OK;
}

vise_status_t phone_incoming_call(PhoneCommsNative& native, uint32_t contact, const char* caller,
                                  const char* status, uint32_t flags, uint32_t& out_id) noexcept
{
    out_id = 0u;
    if (flags != 0u)
        return VISE_ERR_INVALID_ARG;
    char caller_buf[phone_comms_caller_cap + 1u] = {};
    char status_buf[phone_comms_status_cap + 1u] = {};
    std::size_t caller_len = 0u;
    std::size_t status_len = 0u;
    const vise_status_t caller_status =
        read_utf8(caller, caller_buf, phone_comms_caller_cap, caller_len, false, false);
    if (caller_status != VISE_OK)
        return caller_status;
    const vise_status_t status_status =
        read_utf8(status, status_buf, phone_comms_status_cap, status_len, true, false);
    if (status_status != VISE_OK)
        return status_status;
    if (status_len == 0u) {
        copy_text(status_buf, phone_comms_status_cap, "Incoming", 8u);
        status_len = 8u;
    }
    if (contact == 0u) {
        contact = joaat(std::string_view(caller_buf, caller_len));
        if (contact == 0u)
            return VISE_ERR_INVALID_ARG;
    }

    PhoneCommsHooks hooks{};
    {
        std::lock_guard<std::mutex> lock(native.mutex);
        if (!ensure_open(native))
            return native.store ? VISE_ERR_UNAVAILABLE : VISE_ERR_OUT_OF_MEMORY;
        const uint32_t phase = native.store->call.phase;
        if (phase == phone_call_ringing || phase == phone_call_active)
            return VISE_OK;
        hooks = native.hooks;
    }

    uint32_t screen_id = 0u;
    if (hooks.call_show) {
        ShowCall call{hooks.call_show, hooks.user, caller_buf, status_buf, 0u};
        const FaultReport report = invoke_guarded(&show_thunk, &call);
        if (report.faulted) {
            disable_hook(native, HookKind::call_show, "call_show",
                         reinterpret_cast<const void*>(hooks.call_show), report);
        } else {
            screen_id = call.id;
        }
    }

    std::lock_guard<std::mutex> lock(native.mutex);
    if (!ensure_open(native))
        return VISE_ERR_UNAVAILABLE;
    const uint32_t phase = native.store->call.phase;
    if (phase == phone_call_ringing || phase == phone_call_active)
        return VISE_OK;
    CallRecord& slot = native.store->call;
    slot = CallRecord{};
    slot.phase = phone_call_ringing;
    slot.id = take_id(*native.store);
    slot.contact = contact;
    slot.screen_id = screen_id;
    copy_text(slot.caller, phone_comms_caller_cap, caller_buf, caller_len);
    copy_text(slot.status, phone_comms_status_cap, status_buf, status_len);
    out_id = slot.id;
    return VISE_OK;
}

vise_status_t phone_call_state(PhoneCommsNative& native, int32_t action, uint32_t& out_phase,
                               uint32_t& out_id, uint32_t& out_contact) noexcept
{
    out_phase = phone_call_idle;
    out_id = 0u;
    out_contact = 0u;
    if (action != phone_call_poll && action != phone_call_answer)
        return VISE_ERR_INVALID_ARG;

    char caller[phone_comms_caller_cap + 1u] = {};
    char status[phone_comms_status_cap + 1u] = {};
    uint32_t screen_id = 0u;
    bool (*update)(void*, uint32_t, const char*, const char*, int32_t) = nullptr;
    void* user = nullptr;
    bool do_update = false;
    {
        std::lock_guard<std::mutex> lock(native.mutex);
        if (!ensure_open(native))
            return native.store ? VISE_ERR_UNAVAILABLE : VISE_ERR_OUT_OF_MEMORY;
        CallRecord& slot = native.store->call;
        if (action == phone_call_answer && slot.phase == phone_call_ringing) {
            slot.phase = phone_call_active;
            copy_text(slot.status, phone_comms_status_cap, "Connected", 9u);
            do_update = slot.screen_id != 0u && native.hooks.call_update != nullptr;
            screen_id = slot.screen_id;
            update = native.hooks.call_update;
            user = native.hooks.user;
            copy_text(caller, phone_comms_caller_cap, slot.caller, std::strlen(slot.caller));
            copy_text(status, phone_comms_status_cap, slot.status, std::strlen(slot.status));
        }
        out_phase = slot.phase;
        out_id = slot.id;
        out_contact = slot.contact;
    }
    if (!do_update)
        return VISE_OK;
    UpdateCall call{update, user, screen_id, caller, status, static_cast<int32_t>(phone_call_active),
                    false};
    const FaultReport report = invoke_guarded(&update_thunk, &call);
    if (report.faulted)
        disable_hook(native, HookKind::call_update, "call_update",
                     reinterpret_cast<const void*>(update), report);
    return VISE_OK;
}

vise_status_t phone_end_call(PhoneCommsNative& native, uint32_t reason, bool& out_ok) noexcept
{
    out_ok = false;
    if (reason != phone_end_hangup && reason != phone_end_decline && reason != phone_end_dismiss)
        return VISE_ERR_INVALID_ARG;
    uint32_t screen_id = 0u;
    bool end_screen_now = false;
    {
        std::lock_guard<std::mutex> lock(native.mutex);
        if (!ensure_open(native))
            return native.store ? VISE_ERR_UNAVAILABLE : VISE_ERR_OUT_OF_MEMORY;
        CallRecord& slot = native.store->call;
        const uint32_t phase = slot.phase;
        uint32_t applied = reason;
        if (applied == phone_end_dismiss) {
            if (phase == phone_call_ringing)
                applied = phone_end_decline;
            else if (phase == phone_call_active)
                applied = phone_end_hangup;
            else if (phase == phone_call_ended) {
                slot = CallRecord{};
                out_ok = true;
                return VISE_OK;
            } else {
                return VISE_OK;
            }
        }
        const bool hangup_ok = applied == phone_end_hangup && phase == phone_call_active;
        const bool decline_ok = applied == phone_end_decline && phase == phone_call_ringing;
        if (!hangup_ok && !decline_ok)
            return VISE_OK;
        end_screen_now = slot.screen_id != 0u;
        screen_id = slot.screen_id;
        slot.phase = phone_call_ended;
        slot.screen_id = 0u;
        out_ok = true;
    }
    if (end_screen_now)
        end_screen(native, screen_id);
    return VISE_OK;
}

uint32_t phone_comms_notification_count(PhoneCommsNative& native) noexcept
{
    std::lock_guard<std::mutex> lock(native.mutex);
    if (!native.store)
        return 0u;
    return native.store->notice_count;
}

bool phone_comms_notification_at(PhoneCommsNative& native, uint32_t index,
                                 PhoneNoticeInfo& out) noexcept
{
    std::lock_guard<std::mutex> lock(native.mutex);
    out = PhoneNoticeInfo{};
    if (!native.store || index >= native.store->notice_count)
        return false;
    const Notice& notice = native.store->notices[index];
    out.id = notice.id;
    out.contact = notice.contact;
    out.flags = notice.flags;
    out.hint_id = notice.hint_id;
    out.feed_id = notice.feed_id;
    out.label_hash = notice.label_hash;
    copy_text(out.sender, phone_comms_sender_cap, notice.sender, std::strlen(notice.sender));
    copy_text(out.title, phone_comms_title_cap, notice.title, std::strlen(notice.title));
    copy_text(out.body, phone_comms_body_cap, notice.body, std::strlen(notice.body));
    return true;
}

uint32_t phone_comms_thread_count(PhoneCommsNative& native) noexcept
{
    std::lock_guard<std::mutex> lock(native.mutex);
    if (!native.store)
        return 0u;
    return native.store->thread_count;
}

uint32_t phone_comms_message_count(PhoneCommsNative& native, uint32_t contact) noexcept
{
    std::lock_guard<std::mutex> lock(native.mutex);
    if (!native.store)
        return 0u;
    const SmsThread* thread = find_thread(*native.store, contact);
    return thread ? thread->message_count : 0u;
}

bool phone_comms_message_at(PhoneCommsNative& native, uint32_t contact, uint32_t index,
                            PhoneSmsInfo& out) noexcept
{
    std::lock_guard<std::mutex> lock(native.mutex);
    out = PhoneSmsInfo{};
    if (!native.store)
        return false;
    const SmsThread* thread = find_thread(*native.store, contact);
    if (!thread || index >= thread->message_count)
        return false;
    const SmsMessage& message = thread->messages[index];
    out.id = message.id;
    out.direction = message.direction;
    out.stock_hash = message.stock_hash;
    out.label_hash = message.label_hash;
    out.stock_staged = message.stock_staged;
    copy_text(out.body, phone_comms_body_cap, message.body, std::strlen(message.body));
    return true;
}

uint32_t phone_comms_unread(PhoneCommsNative& native, uint32_t contact) noexcept
{
    std::lock_guard<std::mutex> lock(native.mutex);
    if (!native.store)
        return 0u;
    const SmsThread* thread = find_thread(*native.store, contact);
    return thread ? thread->unread : 0u;
}

uint32_t phone_comms_reply_count(PhoneCommsNative& native, uint32_t contact) noexcept
{
    std::lock_guard<std::mutex> lock(native.mutex);
    if (!native.store)
        return 0u;
    const SmsThread* thread = find_thread(*native.store, contact);
    return thread ? thread->reply_count : 0u;
}

bool phone_comms_reply_at(PhoneCommsNative& native, uint32_t contact, uint32_t index, char* out,
                          std::size_t out_cap) noexcept
{
    if (!out || out_cap == 0u)
        return false;
    out[0] = '\0';
    std::lock_guard<std::mutex> lock(native.mutex);
    if (!native.store)
        return false;
    const SmsThread* thread = find_thread(*native.store, contact);
    if (!thread || index >= thread->reply_count)
        return false;
    copy_text(out, out_cap - 1u, thread->replies[index].text, std::strlen(thread->replies[index].text));
    return true;
}

bool phone_comms_select_reply(PhoneCommsNative& native, uint32_t contact, uint32_t index) noexcept
{
    std::lock_guard<std::mutex> lock(native.mutex);
    if (!ensure_open(native))
        return false;
    SmsThread* thread = find_thread(*native.store, contact);
    if (!thread)
        return false;
    return queue_reply(*native.store, *thread, index);
}

uint32_t phone_comms_staged_saves(PhoneCommsNative& native) noexcept
{
    std::lock_guard<std::mutex> lock(native.mutex);
    if (!native.store)
        return 0u;
    return native.store->staged_saves;
}

bool phone_comms_call_info(PhoneCommsNative& native, PhoneCallInfo& out) noexcept
{
    std::lock_guard<std::mutex> lock(native.mutex);
    out = PhoneCallInfo{};
    if (!native.store)
        return false;
    const CallRecord& slot = native.store->call;
    out.phase = slot.phase;
    out.id = slot.id;
    out.contact = slot.contact;
    out.screen_id = slot.screen_id;
    copy_text(out.caller, phone_comms_caller_cap, slot.caller, std::strlen(slot.caller));
    copy_text(out.status, phone_comms_status_cap, slot.status, std::strlen(slot.status));
    return true;
}

vise_status_t phone_notify_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* native = static_cast<PhoneCommsNative*>(user);
    const bool extended = ctx.arg_count == phone_notify_native_args + 2u;
    if (!native || (!extended && ctx.arg_count != phone_notify_native_args))
        return VISE_ERR_INVALID_ARG;
    uint32_t contact = 0u;
    uint32_t flags = 0u;
    if (!u32_arg(ctx.arg_u64(0), contact) || !u32_arg(ctx.arg_u64(4), flags))
        return VISE_ERR_INVALID_ARG;
    uint32_t id = 0u;
    uint32_t duration = 4000;
    if (extended && !u32_arg(ctx.arg_u64(6), duration))
        return VISE_ERR_INVALID_ARG;
    const vise_status_t status = post_phone_notification(
        *native, contact, static_cast<const char*>(ctx.arg_ptr(1)), static_cast<const char*>(ctx.arg_ptr(2)),
        static_cast<const char*>(ctx.arg_ptr(3)), flags, id, extended ? ctx.arg_u64(5) : 0, duration,
        extended && !(flags & (phone_notify_label | phone_notify_silent)));
    ctx.set_return_u64(id);
    return status;
}

vise_status_t sms_send_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* native = static_cast<PhoneCommsNative*>(user);
    if (!native || ctx.arg_count != sms_send_native_args)
        return VISE_ERR_INVALID_ARG;
    uint32_t contact = 0u;
    uint32_t stock_hash = 0u;
    if (!u32_arg(ctx.arg_u64(0), contact) || !u32_arg(ctx.arg_u64(3), stock_hash))
        return VISE_ERR_INVALID_ARG;
    uint32_t id = 0u;
    const vise_status_t status =
        phone_sms_send(*native, contact, static_cast<const char*>(ctx.arg_ptr(1)), ctx.arg_i32(2),
                       stock_hash, id);
    ctx.set_return_u64(id);
    return status;
}

vise_status_t sms_set_replies_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(-1);
    auto* native = static_cast<PhoneCommsNative*>(user);
    if (!native || ctx.arg_count != sms_set_replies_native_args)
        return VISE_ERR_INVALID_ARG;
    uint32_t contact = 0u;
    if (!u32_arg(ctx.arg_u64(0), contact))
        return VISE_ERR_INVALID_ARG;
    int32_t count = -1;
    const vise_status_t status =
        phone_sms_set_replies(*native, contact, static_cast<const char*>(ctx.arg_ptr(1)), count);
    ctx.set_return_i32(count);
    return status;
}

vise_status_t sms_poll_reply_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(-1, 0u);
    ctx.set_return_u64(0u, 1u);
    auto* native = static_cast<PhoneCommsNative*>(user);
    if (!native || ctx.arg_count != sms_poll_reply_native_args)
        return VISE_ERR_INVALID_ARG;
    uint32_t contact = 0u;
    if (!u32_arg(ctx.arg_u64(0), contact) || ctx.arg_u64(1) > 0xffffffffull)
        return VISE_ERR_INVALID_ARG;
    int32_t reply = -1;
    uint32_t unread = 0u;
    const vise_status_t status =
        phone_sms_poll_reply(*native, contact, ctx.arg_i32(1), reply, unread);
    ctx.set_return_i32(reply, 0u);
    ctx.set_return_u64(unread, 1u);
    return status;
}

vise_status_t sms_clear_thread_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* native = static_cast<PhoneCommsNative*>(user);
    if (!native || ctx.arg_count != sms_clear_thread_native_args)
        return VISE_ERR_INVALID_ARG;
    uint32_t contact = 0u;
    if (!u32_arg(ctx.arg_u64(0), contact))
        return VISE_ERR_INVALID_ARG;
    bool ok = false;
    const vise_status_t status = phone_sms_clear(*native, contact, ok);
    ctx.set_return_u64(ok ? 1u : 0u);
    return status;
}

vise_status_t phone_incoming_call_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* native = static_cast<PhoneCommsNative*>(user);
    if (!native || ctx.arg_count != phone_incoming_call_native_args)
        return VISE_ERR_INVALID_ARG;
    uint32_t contact = 0u;
    uint32_t flags = 0u;
    if (!u32_arg(ctx.arg_u64(0), contact) || !u32_arg(ctx.arg_u64(3), flags))
        return VISE_ERR_INVALID_ARG;
    uint32_t id = 0u;
    const vise_status_t status =
        phone_incoming_call(*native, contact, static_cast<const char*>(ctx.arg_ptr(1)),
                            static_cast<const char*>(ctx.arg_ptr(2)), flags, id);
    ctx.set_return_u64(id);
    return status;
}

vise_status_t phone_call_state_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    ctx.set_return_u64(0u, 1u);
    ctx.set_return_u64(0u, 2u);
    auto* native = static_cast<PhoneCommsNative*>(user);
    if (!native || ctx.arg_count != phone_call_state_native_args)
        return VISE_ERR_INVALID_ARG;
    if (ctx.arg_u64(0) > 0xffffffffull)
        return VISE_ERR_INVALID_ARG;
    uint32_t phase = 0u;
    uint32_t id = 0u;
    uint32_t contact = 0u;
    const vise_status_t status = phone_call_state(*native, ctx.arg_i32(0), phase, id, contact);
    ctx.set_return_u64(phase, 0u);
    ctx.set_return_u64(id, 1u);
    ctx.set_return_u64(contact, 2u);
    return status;
}

vise_status_t phone_end_call_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* native = static_cast<PhoneCommsNative*>(user);
    if (!native || ctx.arg_count != phone_end_call_native_args)
        return VISE_ERR_INVALID_ARG;
    uint32_t reason = 0u;
    if (!u32_arg(ctx.arg_u64(0), reason))
        return VISE_ERR_INVALID_ARG;
    bool ok = false;
    const vise_status_t status = phone_end_call(*native, reason, ok);
    ctx.set_return_u64(ok ? 1u : 0u);
    return status;
}

} // namespace vise::core
