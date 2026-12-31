--!strict
-- VISE phone contacts, two-way texts, calls, and notifications (`scripts/lib/phone_comms.luau`).
--
-- One Contact owns a native Contacts row (when the phone bridge can take it),
-- an in-memory message thread, text-back replies, incoming and outgoing calls,
-- and the notification banner. Load it with `local PhoneComms = require("phone_comms")`.
--
-- The module registers its own tick and unload handlers. Do not also call
-- `PhoneComms.tick` from your tick or time moves twice. Threads live in memory
-- for this script only. `VISE::_ADD_TEXT_MESSAGE` is off unless notify is asked
-- to deliver a real message hash, because that native writes the game save.
--
-- Native rows, the Messages tile, and any text label this module set are removed
-- on reload and on removal. Shutdown does not run natives.

local PhoneComms = {}

local MAX_CONTACTS = 32
local MAX_MESSAGES = 48
local MAX_REPLIES = 8
local OVERLAY_TOKEN = 91021
local RING_EVERY_MS = 2800
local DEFAULT_TIMEOUT_MS = 20000
local DEFAULT_CONNECT_MS = 700
local PHONE_NOTIFY = "VISE::" .. "_PHONE_NOTIFY"
local PHONE_PLAY_SOUND = "VISE::" .. "_PHONE_PLAY_SOUND"

export type Reply = {
    id: string,
    label: string,
    response: string?,
    delay_ms: number?,
}

export type Message = {
    id: number,
    from: string,
    text: string,
    at_ms: number,
    reply_id: string?,
}

export type ContactSpec = {
    id: string?,
    name: string,
    subtitle: string?,
    avatar: any?,
    color: { number }?,
    callable: boolean?,
    textable: boolean?,
    on_call: ((any) -> ())?,
    on_text_open: ((any) -> ())?,
    on_reply: ((string, any, { Message }) -> ())?,
}

type Msg = Message
type ReplySpec = Reply

type ContactRec = {
    id: string,
    name: string,
    subtitle: string,
    avatar: any,
    color: { number },
    callable: boolean,
    textable: boolean,
    on_call: ((any) -> ())?,
    on_text_open: ((any) -> ())?,
    on_reply: ((string, any, { Message }) -> ())?,
    native_id: number?,
    native_refused: boolean,
    native_dirty: boolean,
    messages: { Msg },
    unread: number,
    replies: { ReplySpec },
    next_msg: number,
    activity_ms: number,
    removed: boolean,
    handle: any,
}

type Line = {
    text: string,
    delay_ms: number?,
    audio: string?,
    duration_ms: number?,
}

type CallState = {
    contact_id: string,
    name: string,
    direction: string,
    phase: string,
    status: string,
    elapsed_ms: number,
    age_ms: number,
    timeout_ms: number,
    connect_ms: number,
    ringtone: string?,
    ring_left: number,
    missed_text: string?,
    lines: { Line },
    line_i: number,
    line_wait: number,
    on_answer: ((any) -> ())?,
    on_decline: ((any) -> ())?,
    on_hangup: ((any, string) -> ())?,
    native_call: number?,
    restore: string,
    restore_focus: string?,
}

type Job = { at: number, run: () -> () }

local contacts: { [string]: ContactRec } = {}
local order: { string } = {}
local jobs: { Job } = {}
local now_ms = 0
local activity_seq = 0
local screen = "none"
local focus: string? = nil
local selection = 1
local came_from_hub = false
local live_call: CallState? = nil
local reply_depth = 0
local labels: { number } = {}
local overlay_on = false
local list_owned = false
local list_key = ""
local list_fail_key = ""
local list_mod: any = nil
local app_state = "off"
local app_numeric: number? = nil
local app_name = "phone_comms_messages"
local app_label = "Messages"
local app_icon: any = nil
local app_icon_path: string? = nil
local native_sms_sync: (ContactRec, string, boolean) -> ()
local native_sms_clear_all: () -> ()
local open_native_reply_picker: (ContactRec) -> ()

local Handle = {}
Handle.__index = Handle

local function trim(text: string): string
    return (string.gsub(text, "^%s*(.-)%s*$", "%1"))
end

local function utf8_len(lead: number): number
    if lead >= 0xF0 then
        return 4
    end
    if lead >= 0xE0 then
        return 3
    end
    if lead >= 0xC0 then
        return 2
    end
    return 1
end

-- Drops controls (and DEL) and keeps whole UTF-8 sequences inside max_bytes.
-- The script sandbox has no utf8 library, so this walks bytes.
local function sanitize(text: string, max_bytes: number): string
    if max_bytes < 1 or text == "" then
        return ""
    end
    local parts = {}
    local n = 0
    local i = 1
    local size = #text
    while i <= size and n < max_bytes do
        local lead = string.byte(text, i)
        if lead < 32 or lead == 127 then
            i += 1
        else
            local len = utf8_len(lead)
            if i + len - 1 > size or n + len > max_bytes then
                break
            end
            local ok = true
            for j = 1, len - 1 do
                local cont = string.byte(text, i + j)
                if cont < 0x80 or cont >= 0xC0 then
                    ok = false
                    break
                end
            end
            if ok then
                table.insert(parts, string.sub(text, i, i + len - 1))
                n += len
                i += len
            else
                i += 1
            end
        end
    end
    return trim(table.concat(parts))
end

local function finite(n: any, fallback: number, lo: number, hi: number): number
    if type(n) ~= "number" or n ~= n or n == math.huge or n == -math.huge then
        return fallback
    end
    return math.clamp(n, lo, hi)
end

local function u32_hash(n: any): number?
    if type(n) ~= "number" or n ~= n or n < 0 or n > 4294967295 or n ~= math.floor(n) then
        return nil
    end
    return n
end

local function color_of(value: any): { number }
    local fallback = { 0.18, 0.77, 0.47, 1 }
    if type(value) ~= "table" then
        return fallback
    end
    local r = tonumber(value[1])
    local g = tonumber(value[2])
    local b = tonumber(value[3])
    local a = tonumber(value[4])
    if r == nil or g == nil or b == nil then
        return fallback
    end
    a = a or 1
    if r > 1 or g > 1 or b > 1 or a > 1 then
        r /= 255
        g /= 255
        b /= 255
        if a > 1 then
            a /= 255
        end
    end
    return {
        math.clamp(r, 0, 1),
        math.clamp(g, 0, 1),
        math.clamp(b, 0, 1),
        math.clamp(a, 0, 1),
    }
end

local function slug(name: string): string
    local lower = string.lower(name)
    local s = string.gsub(lower, "[^%w]+", "_")
    s = string.gsub(s, "^_+", "")
    s = string.gsub(s, "_+$", "")
    if s == "" then
        s = "contact"
    end
    if #s > 48 then
        s = string.sub(s, 1, 48)
    end
    return s
end

local function clean_id(raw: string): string
    local s = string.lower(sanitize(raw, 64))
    s = string.gsub(s, "[^%w_%-]", "_")
    s = string.gsub(s, "_+", "_")
    s = string.gsub(s, "^[_%-]+", "")
    s = string.gsub(s, "[_%-]+$", "")
    if #s > 64 then
        s = string.sub(s, 1, 64)
    end
    return s
end

local function icon_key(avatar: any): any
    if type(avatar) == "number" and avatar > 0 and avatar == math.floor(avatar) then
        return avatar
    end
    if type(avatar) == "string" and string.match(avatar, "^0[xX]%x+$") ~= nil then
        return avatar
    end
    return nil
end

local function text_buffer(words: string): buffer
    local bytes = buffer.create(#words + 1)
    buffer.writestring(bytes, 0, words)
    return bytes
end

local function phone_api(): any
    local gameui = (vise :: any).gameui
    if type(gameui) ~= "table" then
        return nil
    end
    local phone = gameui.phone
    if type(phone) ~= "table" then
        return nil
    end
    return phone
end

local function game_ui(): any
    local gameui = (vise :: any).gameui
    if type(gameui) ~= "table" then
        return nil
    end
    return gameui
end

local function native_ready(): boolean
    local native = (vise :: any).native
    if type(native) ~= "table" or type(native.available) ~= "function" or type(native.call) ~= "function" then
        return false
    end
    local ok, on = pcall(native.available)
    return ok and on == true
end

local function emit(name: string, payload: { [string]: any })
    local events = (vise :: any).events
    if type(events) == "table" and type(events.emit) == "function" then
        pcall(events.emit, name, payload)
    end
end

local function play_sound(path: any)
    if type(path) ~= "string" or path == "" then
        return
    end
    local audio = (vise :: any).audio
    if type(audio) == "table" and type(audio.play) == "function" then
        pcall(audio.play, path)
    end
end

local function show_subtitle(text: string, duration_ms: number?)
    local subtitle = (vise :: any).subtitle
    if type(subtitle) == "table" and type(subtitle.show) == "function" then
        pcall(subtitle.show, text, duration_ms)
    end
end

local function list_api(): any
    if list_mod ~= nil then
        return list_mod
    end
    local ok, mod = pcall(require, "list_menu_helpers")
    if ok then
        list_mod = mod
        return mod
    end
    return nil
end

local function overlay_available(): boolean
    local ui = (vise :: any).ui
    if type(ui) ~= "table" or type(ui.available) ~= "function" then
        return false
    end
    local ok, on = pcall(ui.available)
    return ok and on == true
end

local function copy_thread(rec: ContactRec): { Message }
    local out: { Message } = {}
    for i, msg in rec.messages do
        local copy: Message = {
            id = msg.id,
            from = msg.from,
            text = msg.text,
            at_ms = msg.at_ms,
        }
        if msg.reply_id ~= nil then
            copy.reply_id = msg.reply_id
        end
        out[i] = copy
    end
    return out
end

local function publish(rec: ContactRec)
    rec.handle.id = rec.id
    rec.handle.name = rec.name
    rec.handle.subtitle = rec.subtitle
    rec.handle.native_id = rec.native_id
end

local function payload_id(rec: ContactRec): { [string]: any }
    local payload: { [string]: any } = { id = rec.id, name = rec.name }
    if rec.native_id ~= nil then
        payload.native_id = rec.native_id
    end
    return payload
end

local function reason_is_unavailable(reason: any): boolean
    return type(reason) == "string" and string.find(reason, "unavailable", 1, true) ~= nil
end

local function try_bind(rec: ContactRec)
    if rec.removed or not rec.callable or rec.native_refused or not rec.native_dirty then
        return
    end
    local phone = phone_api()
    if phone == nil or type(phone.contact_add) ~= "function" then
        return
    end
    local subtitle = if rec.subtitle ~= "" then rec.subtitle else nil
    local ok, id, why = pcall(phone.contact_add, rec.name, subtitle, icon_key(rec.avatar), nil, true, rec.native_id)
    if not ok then
        return
    end
    if type(id) == "number" and id > 0 then
        rec.native_id = id
        rec.native_dirty = false
        publish(rec)
        return
    end
    if reason_is_unavailable(why) then
        return
    end
    rec.native_refused = true
    rec.native_dirty = false
end

local function native_contact_remove(rec: ContactRec)
    if rec.native_id == nil then
        return
    end
    local phone = phone_api()
    if phone ~= nil and type(phone.contact_remove) == "function" then
        pcall(phone.contact_remove, rec.native_id)
    end
    rec.native_id = nil
    publish(rec)
end

local function push_message(rec: ContactRec, from: string, text: string, reply_id: string?): Msg
    local msg: Msg = {
        id = rec.next_msg,
        from = from,
        text = text,
        at_ms = now_ms,
    }
    if reply_id ~= nil then
        msg.reply_id = reply_id
    end
    rec.next_msg += 1
    table.insert(rec.messages, msg)
    while #rec.messages > MAX_MESSAGES do
        table.remove(rec.messages, 1)
    end
    activity_seq += 1
    rec.activity_ms = now_ms + activity_seq * 0.001
    native_sms_sync(rec, text, from ~= "player")
    return msg
end

local function note_unread(rec: ContactRec)
    if screen == "thread" and focus == rec.id then
        rec.unread = 0
    else
        rec.unread += 1
    end
end

local function normalize_replies(raw: any): { ReplySpec }
    local out: { ReplySpec } = {}
    if type(raw) ~= "table" then
        return out
    end
    for _, item in raw do
        if #out >= MAX_REPLIES then
            break
        end
        if type(item) == "table" then
            local label = sanitize(tostring(item.label or item.id or ""), 63)
            local id = sanitize(tostring(item.id or label), 63)
            if id ~= "" and label ~= "" then
                local response: string? = nil
                if type(item.response) == "string" then
                    local cleaned = sanitize(item.response, 240)
                    if cleaned ~= "" then
                        response = cleaned
                    end
                end
                local delay: number? = nil
                if type(item.delay_ms) == "number" then
                    delay = finite(item.delay_ms, 0, 0, 60000)
                end
                table.insert(out, { id = id, label = label, response = response, delay_ms = delay })
            end
        end
    end
    return out
end

local function normalize_lines(raw: any): { Line }
    local out: { Line } = {}
    if type(raw) ~= "table" then
        return out
    end
    for _, item in raw do
        if #out >= 12 then
            break
        end
        if type(item) == "table" and type(item.text) == "string" then
            local text = sanitize(item.text, 180)
            if text ~= "" then
                local line: Line = { text = text }
                if type(item.delay_ms) == "number" then
                    line.delay_ms = finite(item.delay_ms, 400, 0, 60000)
                end
                if type(item.duration_ms) == "number" then
                    line.duration_ms = finite(item.duration_ms, 1600, 0, 30000)
                end
                if type(item.audio) == "string" and item.audio ~= "" then
                    line.audio = item.audio
                end
                table.insert(out, line)
            end
        end
    end
    return out
end

local function vibrate()
    if not native_ready() then
        return
    end
    pcall((vise :: any).native.call, "PAD::SET_CONTROL_SHAKE", "i32,i32,i32->", 0, 180, 120)
end

local function remember_label(hash: number, words: string)
    if not native_ready() then
        return
    end
    pcall((vise :: any).native.call, "VISE::_SET_TEXT_LABEL", "u32,buf->b", hash, text_buffer(words))
    for _, have in labels do
        if have == hash then
            return
        end
    end
    table.insert(labels, hash)
end

local function clear_labels()
    if native_ready() then
        for _, hash in labels do
            pcall((vise :: any).native.call, "VISE::_CLEAR_TEXT_LABEL", "u32->b", hash)
        end
    end
    table.clear(labels)
end

local function show_hint(title: string, body: string, seconds: number)
    if not native_ready() then
        return
    end
    pcall(
        (vise :: any).native.call,
        "VISE::_SHOW_HINT",
        "buf,buf,f32,u32,u32,u32,u32->i32",
        text_buffer(title),
        text_buffer(body),
        seconds,
        0,
        0,
        0,
        0
    )
end

local function phone_sound(cue: number)
    if native_ready() then
        pcall((vise :: any).native.call, PHONE_PLAY_SOUND, "u32->b", cue)
    end
end

local function try_phone_notify(contact_hash: number, sender: string, title: string, body: string,
                                picture: any, seconds: number, flags: number): boolean
    local native = (vise :: any).native
    if not native_ready() or type(native.resolve) ~= "function" then
        return false
    end
    local ok_hash, hash = pcall(native.resolve, PHONE_NOTIFY)
    if not ok_hash or type(hash) ~= "string" or hash == "" then
        return false
    end
    local s_buf = buffer.create(#sender + 1)
    buffer.writestring(s_buf, 0, sender)
    local t_buf = buffer.create(#title + 1)
    buffer.writestring(t_buf, 0, title)
    local b_buf = buffer.create(#body + 1)
    buffer.writestring(b_buf, 0, body)
    -- Pass phone_notify_sms (1) for SMS speech bubbles; 0 for app notifications.
    local ok, result = pcall(native.call, PHONE_NOTIFY, "u32,buf,buf,buf,u32,u64,u32->u32",
        contact_hash, s_buf, t_buf, b_buf, flags, picture or 0, math.floor(seconds * 1000))
    return ok and type(result) == "number" and result > 0
end

local function show_notice(rec: ContactRec, body: string, opts: any?): boolean
    local o = if type(opts) == "table" then opts else {}
    local text = sanitize(body, 240)
    if text == "" then
        return false
    end
    local title = sanitize(if type(o.title) == "string" then o.title else rec.name, 48)
    if title == "" then
        title = rec.name
    end
    local seconds = finite(o.seconds, 4, 0, 60)
    local cid = rec.native_id or vise.joaat(rec.id)
    local is_sms = o.style == "sms"
    local flags = if is_sms then 1 else 0
    local shown = try_phone_notify(cid, rec.name, title, text, icon_key(rec.avatar), seconds, flags)
    if type(o.sound) == "string" then
        play_sound(o.sound)
    elseif shown and o.sound ~= false and not is_sms then
        phone_sound(0x175D347A) -- notification (flags=1 already plays it in core)
    end
    if o.vibrate ~= false then
        vibrate()
    end
    local hash = u32_hash(o.message_hash)
    if hash ~= nil and o.label == true then
        remember_label(hash, text)
    end
    if hash ~= nil and o.deliver == true and native_ready() then
        pcall((vise :: any).native.call, "VISE::_ADD_TEXT_MESSAGE", "u32->b", hash)
    end
    local payload = payload_id(rec)
    payload.body = text
    emit("vise.phone.notify", payload)
    return true
end

local function make_cstr(text: string): buffer
    local b = buffer.create(#text + 1)
    buffer.writestring(b, 0, text)
    return b
end

native_sms_sync = function(rec: ContactRec, text: string, incoming: boolean)
    if rec.native_id == nil or not native_ready() then
        return
    end
    local clean = sanitize(text, 240)
    if clean == "" then
        return
    end
    local dir = if incoming then 0 else 1
    pcall((vise :: any).native.call, "VISE::_SMS_SEND", "u32,buf,i32,u32->u32", rec.native_id, make_cstr(clean), dir, 0)
end

native_sms_clear_all = function()
    if not native_ready() then
        return
    end
    pcall((vise :: any).native.call, "VISE::_SMS_CLEAR_THREAD", "u32->b", 0)
end

local function native_sms_sync_replies(rec: ContactRec)
    if rec.native_id == nil or not native_ready() then
        return
    end
    local lines: { string } = {}
    for _, r in rec.replies do
        local lbl = sanitize(r.label, 63)
        if lbl ~= "" then
            table.insert(lines, lbl)
        end
    end
    local blob = table.concat(lines, "\n")
    pcall((vise :: any).native.call, "VISE::_SMS_SET_REPLIES", "u32,buf->i32", rec.native_id, make_cstr(blob))
end

open_native_reply_picker = function(rec: ContactRec)
    rec.unread = 0
    if rec.on_text_open ~= nil then
        pcall(rec.on_text_open, rec.handle)
    end
    native_sms_sync_replies(rec)
end

local function deliver_text(rec: ContactRec, text: string, silent: boolean, replies: { ReplySpec }?,
                            notice: any?)
    local clean = sanitize(text, 240)
    if clean == "" or rec.removed then
        return
    end
    push_message(rec, "contact", clean, nil)
    if replies ~= nil then
        rec.replies = replies
        native_sms_sync_replies(rec)
    end
    note_unread(rec)
    if not silent then
        local n = if type(notice) == "table" then table.clone(notice) else {}
        if type(n.style) ~= "string" then
            n.style = "sms"
        end
        show_notice(rec, clean, n)
    end
    local payload = payload_id(rec)
    payload.body = clean
    payload.unread = rec.unread
    emit("vise.phone.sms_received", payload)
end

local function schedule(delay_ms: number, run: () -> ())
    table.insert(jobs, { at = delay_ms, run = run })
end

local function follow_delay(text: string, override: number?): number
    if override ~= nil then
        return math.clamp(override, 0, 60000)
    end
    return math.clamp(800 + #text * 12, 400, 2400)
end

local function preview_of(rec: ContactRec): string
    local last = rec.messages[#rec.messages]
    if last == nil then
        return ""
    end
    if #last.text <= 42 then
        return last.text
    end
    -- Keep the existing byte budget. If the first omitted byte continues a
    -- UTF-8 character, omit the whole character before appending the ellipsis.
    local cut = 41
    while cut > 0 do
        local next_byte = string.byte(last.text, cut + 1)
        if next_byte < 0x80 or next_byte >= 0xC0 then
            break
        end
        cut -= 1
    end
    return string.sub(last.text, 1, cut) .. "…"
end

local function hub_list(): { { [string]: any } }
    local rows: { { [string]: any } } = {}
    for _, id in order do
        local rec = contacts[id]
        if rec ~= nil and not rec.removed then
            table.insert(rows, {
                id = rec.id,
                name = rec.name,
                subtitle = rec.subtitle,
                preview = preview_of(rec),
                unread = rec.unread,
                at_ms = rec.activity_ms,
            })
        end
    end
    table.sort(rows, function(a, b)
        if a.at_ms ~= b.at_ms then
            return a.at_ms > b.at_ms
        end
        return tostring(a.name) < tostring(b.name)
    end)
    return rows
end

local function close_list()
    if list_owned and list_mod ~= nil and type(list_mod.close) == "function" then
        pcall(list_mod.close)
    end
    list_owned = false
    list_key = ""
end

local function sync_overlay()
    local phone = phone_api()
    local want = screen ~= "none" and screen ~= "call"
    if want == overlay_on then
        return
    end
    if phone ~= nil and type(phone.overlay_set) == "function" then
        local label = "Messages"
        if focus ~= nil then
            local rec = contacts[focus]
            if rec ~= nil and screen == "thread" then
                label = sanitize(rec.name, 63)
            end
        end
        if want then
            pcall(phone.overlay_set, OVERLAY_TOKEN, true, label)
        else
            pcall(phone.overlay_set, OVERLAY_TOKEN, false)
        end
    end
    overlay_on = want
end

local function set_screen(mode: string, id: string?)
    screen = mode
    focus = id
    selection = 1
    list_fail_key = ""
end

local function find_reply(rec: ContactRec, key: string): ReplySpec?
    for _, reply in rec.replies do
        if reply.id == key or reply.label == key then
            return reply
        end
    end
    local lower = string.lower(key)
    for _, reply in rec.replies do
        if string.lower(reply.id) == lower or string.lower(reply.label) == lower then
            return reply
        end
    end
    return nil
end

local function fmt_clock(ms: number): string
    local total = math.max(0, math.floor(ms / 1000))
    return string.format("%02d:%02d", math.floor(total / 60), total % 60)
end

local function native_call_show(call: CallState, rec: ContactRec?)
    local phone = phone_api()
    if phone == nil or type(phone.call_show) ~= "function" then
        return
    end
    local icon = if rec ~= nil then icon_key(rec.avatar) else nil
    -- An armed override still owns a handle while the scene is unavailable.
    local ok, id = pcall(phone.call_show, call.name, call.status, icon, nil, call.phase)
    if ok and type(id) == "number" and id > 0 then
        call.native_call = id
    end
end

local function native_call_update(call: CallState, rec: ContactRec?)
    if call.native_call == nil then
        native_call_show(call, rec)
        return
    end
    local phone = phone_api()
    if phone == nil or type(phone.call_update) ~= "function" then
        return
    end
    local icon = if rec ~= nil then icon_key(rec.avatar) else nil
    pcall(phone.call_update, call.native_call, call.name, call.status, icon, nil, call.phase)
end

local function native_call_end(call: CallState)
    if call.native_call == nil then
        return
    end
    local phone = phone_api()
    if phone ~= nil and type(phone.call_end) == "function" then
        pcall(phone.call_end, call.native_call)
    end
    call.native_call = nil
end

local function connect_call(call: CallState)
    call.phase = "connected"
    call.status = fmt_clock(0)
    call.elapsed_ms = 0
    call.line_i = 1
    local first = call.lines[1]
    call.line_wait = if first ~= nil then (first.delay_ms or 400) else 0
    local rec = contacts[call.contact_id]
    native_call_update(call, rec)
    if call.direction == "in" and call.on_answer ~= nil and rec ~= nil then
        pcall(call.on_answer, rec.handle)
    end
end

local function end_call(reason: string)
    local call = live_call
    if call == nil then
        return
    end
    live_call = nil
    native_call_end(call)
    local rec = contacts[call.contact_id]
    if reason == "timeout" and rec ~= nil and not rec.removed then
        show_notice(rec, "Missed call", nil)
        if call.missed_text ~= nil then
            deliver_text(rec, call.missed_text, true, nil)
        end
    end
    if rec ~= nil and not rec.removed then
        if reason == "decline" and call.on_decline ~= nil then
            pcall(call.on_decline, rec.handle)
        end
        if call.on_hangup ~= nil then
            pcall(call.on_hangup, rec.handle, reason)
        end
    end
    emit("vise.phone.call_ended", {
        id = call.contact_id,
        name = call.name,
        direction = call.direction,
        reason = reason,
    })
    if screen == "call" then
        if call.restore == "thread" or call.restore == "hub" then
            set_screen(call.restore, call.restore_focus)
        else
            set_screen("none", nil)
        end
    end
    close_list()
end

local function missed_body(opts: any?): string?
    if type(opts) ~= "table" or opts.missed_text == nil then
        return "Missed your call."
    end
    if opts.missed_text == false then
        return nil
    end
    if type(opts.missed_text) ~= "string" then
        return nil
    end
    local text = sanitize(opts.missed_text, 240)
    if text == "" then
        return nil
    end
    return text
end

local function begin_call(rec: ContactRec, direction: string, opts: any?): (boolean, string?)
    if live_call ~= nil then
        return false, "busy"
    end
    local o = if type(opts) == "table" then opts else {}
    local incoming = direction == "in"
    local call: CallState = {
        contact_id = rec.id,
        name = rec.name,
        direction = direction,
        phase = "ringing",
        status = if incoming then "Incoming Call" else "Calling...",
        elapsed_ms = 0,
        age_ms = 0,
        timeout_ms = finite(o.timeout_ms, DEFAULT_TIMEOUT_MS, 0, 120000),
        connect_ms = finite(o.connect_ms, DEFAULT_CONNECT_MS, 0, 60000),
        ringtone = if type(o.ringtone) == "string" and o.ringtone ~= "" then o.ringtone else nil,
        ring_left = 0,
        missed_text = if incoming then missed_body(o) else nil,
        lines = normalize_lines(o.lines),
        line_i = 1,
        line_wait = 0,
        on_answer = if type(o.on_answer) == "function" then o.on_answer else nil,
        on_decline = if type(o.on_decline) == "function" then o.on_decline else nil,
        on_hangup = if type(o.on_hangup) == "function" then o.on_hangup else nil,
        native_call = nil,
        restore = screen,
        restore_focus = focus,
    }
    live_call = call
    set_screen("call", rec.id)
    -- Outgoing calls have no incoming notification. connect_call creates
    -- their native session directly in the connected state.
    if incoming then
        native_call_show(call, rec)
    end
    emit("vise.phone.call_started", {
        id = rec.id,
        name = rec.name,
        direction = direction,
    })
    return true, nil
end

local function pump_lines(call: CallState, ms: number)
    if call.line_i > #call.lines then
        return
    end
    call.line_wait -= ms
    if call.line_wait > 0 then
        return
    end
    local line = call.lines[call.line_i]
    call.line_i += 1
    if line == nil then
        return
    end
    show_subtitle(line.text, line.duration_ms)
    if line.audio ~= nil then
        play_sound(line.audio)
    end
    local nxt = call.lines[call.line_i]
    if nxt ~= nil then
        call.line_wait = nxt.delay_ms or line.duration_ms or 1600
    end
end

local function pump_call(ms: number)
    local call = live_call
    if call == nil then
        return
    end
    -- Read the physical edges in poll_keys even when the in-game phone is
    -- closed. Suppress the stock launcher before the answer edge arrives.
    if call.direction == "in" and call.phase == "ringing" and native_ready() then
        pcall((vise :: any).native.call, "PAD::DISABLE_CONTROL_ACTION", "i32,u32,b->", 0, 0x4CF871D0, true)
    end
    call.age_ms += ms
    if call.phase == "connected" then
        local before = math.floor(call.elapsed_ms / 1000)
        call.elapsed_ms += ms
        if before ~= math.floor(call.elapsed_ms / 1000) then
            call.status = fmt_clock(call.elapsed_ms)
            native_call_update(call, contacts[call.contact_id])
        end
    end
    if call.phase == "ringing" and call.direction == "in" and call.age_ms >= call.timeout_ms then
        end_call("timeout")
        return
    end
    if call.phase == "ringing" and call.direction == "out" and call.age_ms >= call.connect_ms then
        connect_call(call)
    end
    if live_call ~= call then
        return
    end
    if call.phase == "ringing" then
        if call.ringtone ~= nil or (call.direction == "in" and call.native_call ~= nil) then
            call.ring_left -= ms
            if call.ring_left <= 0 then
                if call.ringtone ~= nil then
                    play_sound(call.ringtone)
                else
                    phone_sound(0xE078DA14) -- phone_default_ring
                end
                call.ring_left = RING_EVERY_MS
            end
        end
    else
        pump_lines(call, ms)
    end
end

local function pump_jobs(ms: number)
    for _, job in jobs do
        job.at -= ms
    end
    for _ = 1, 8 do
        local due: { Job } = {}
        local keep: { Job } = {}
        for _, job in jobs do
            if job.at <= 0 then
                table.insert(due, job)
            else
                table.insert(keep, job)
            end
        end
        jobs = keep
        if #due == 0 then
            break
        end
        for _, job in due do
            pcall(job.run)
        end
    end
end

local function record_of(self: any): ContactRec?
    if type(self) ~= "table" or type(self.id) ~= "string" then
        return nil
    end
    local rec = contacts[self.id]
    if rec == nil or rec.removed then
        return nil
    end
    return rec
end

function Handle:notify(body: string, opts: any?): (boolean, string?)
    local rec = record_of(self)
    if rec == nil then
        return false, "removed"
    end
    if type(body) ~= "string" then
        return false, "empty"
    end
    if not show_notice(rec, body, opts) then
        return false, "empty"
    end
    return true, nil
end

function Handle:send_text(text: string, opts: any?): (boolean, string?)
    local rec = record_of(self)
    if rec == nil then
        return false, "removed"
    end
    if not rec.textable then
        return false, "not textable"
    end
    if type(text) ~= "string" then
        return false, "empty"
    end
    local clean = sanitize(text, 240)
    if clean == "" then
        return false, "empty"
    end
    local o = if type(opts) == "table" then opts else {}
    local silent = o.silent == true
    local replies = if o.replies ~= nil then normalize_replies(o.replies) else nil
    local delay = if type(o.delay_ms) == "number" then finite(o.delay_ms, 0, 0, 60000) else 0
    local function arrive()
        if rec.removed then
            return
        end
        deliver_text(rec, clean, silent, replies, {
            seconds = o.seconds, sound = o.sound, vibrate = o.vibrate, title = o.title,
            style = if type(o.style) == "string" then o.style else "sms",
        })
    end
    if delay > 0 then
        schedule(delay, arrive)
    else
        arrive()
    end
    return true, nil
end

function Handle:send_reply(reply_id_or_text: string): (boolean, string?)
    local rec = record_of(self)
    if rec == nil then
        return false, "removed"
    end
    if not rec.textable then
        return false, "not textable"
    end
    if type(reply_id_or_text) ~= "string" then
        return false, "empty"
    end
    if reply_depth >= 4 then
        return false, "busy"
    end
    local key = sanitize(reply_id_or_text, 240)
    if key == "" then
        return false, "empty"
    end
    local found = find_reply(rec, key)
    local said = if found ~= nil then found.label else key
    local reply_id = if found ~= nil then found.id else key
    push_message(rec, "player", said, reply_id)
    if found ~= nil then
        rec.replies = {}
    end
    reply_depth += 1
    if rec.on_reply ~= nil then
        pcall(rec.on_reply, reply_id, rec.handle, copy_thread(rec))
    end
    reply_depth -= 1
    if found ~= nil and found.response ~= nil then
        local response = found.response
        local wait_ms = follow_delay(response, found.delay_ms)
        schedule(wait_ms, function()
            if not rec.removed then
                deliver_text(rec, response, false, nil)
            end
        end)
    end
    local payload = payload_id(rec)
    payload.reply_id = reply_id
    payload.body = said
    emit("vise.phone.sms_replied", payload)
    return true, nil
end

function Handle:open_thread(): (boolean, string?)
    local rec = record_of(self)
    if rec == nil then
        return false, "removed"
    end
    if live_call ~= nil then
        return false, "on a call"
    end
    came_from_hub = false
    set_screen("thread", rec.id)
    rec.unread = 0
    if rec.on_text_open ~= nil then
        pcall(rec.on_text_open, rec.handle)
    end
    return true, nil
end

function Handle:call_incoming(opts: any?): (boolean, string?)
    local rec = record_of(self)
    if rec == nil then
        return false, "removed"
    end
    if live_call ~= nil then
        show_notice(rec, "Missed call", nil)
        local missed = missed_body(opts)
        if missed ~= nil then
            deliver_text(rec, missed, true, nil)
        end
        return false, "busy"
    end
    return begin_call(rec, "in", opts)
end

function Handle:start_call(opts: any?): (boolean, string?)
    local rec = record_of(self)
    if rec == nil then
        return false, "removed"
    end
    return begin_call(rec, "out", opts)
end

function Handle:answer(): (boolean, string?)
    local rec = record_of(self)
    local call = live_call
    if rec == nil or call == nil or call.contact_id ~= rec.id or call.direction ~= "in" or call.phase ~= "ringing" then
        return false, "not ringing"
    end
    connect_call(call)
    return true, nil
end

function Handle:decline(): (boolean, string?)
    local rec = record_of(self)
    local call = live_call
    if rec == nil or call == nil or call.contact_id ~= rec.id or call.direction ~= "in" or call.phase ~= "ringing" then
        return false, "not ringing"
    end
    end_call("decline")
    return true, nil
end

function Handle:hangup(): (boolean, string?)
    local rec = record_of(self)
    local call = live_call
    if rec == nil or call == nil or call.contact_id ~= rec.id then
        return false, "idle"
    end
    if call.phase == "ringing" and call.direction == "out" then
        end_call("cancel")
    elseif call.phase == "ringing" and call.direction == "in" then
        end_call("decline")
    else
        end_call("hangup")
    end
    return true, nil
end

function Handle:call_info(): any
    local call = live_call
    if type(self) ~= "table" or call == nil or call.contact_id ~= self.id then
        return nil
    end
    return {
        phase = call.phase,
        direction = call.direction,
        elapsed_ms = call.elapsed_ms,
        status = call.status,
    }
end

function Handle:get_thread(): { Message }
    local rec = record_of(self)
    if rec == nil then
        return {}
    end
    return copy_thread(rec)
end

function Handle:unread_count(): number
    local rec = record_of(self)
    if rec == nil then
        return 0
    end
    return rec.unread
end

function Handle:mark_read()
    local rec = record_of(self)
    if rec ~= nil then
        rec.unread = 0
    end
end

function Handle:remove(): (boolean, string?)
    if type(self) ~= "table" or type(self.id) ~= "string" then
        return false, "removed"
    end
    local rec = contacts[self.id]
    if rec == nil or rec.removed then
        return true, nil
    end
    if live_call ~= nil and live_call.contact_id == rec.id then
        end_call("removed")
    end
    if focus == rec.id then
        set_screen("none", nil)
    end
    rec.removed = true
    native_contact_remove(rec)
    contacts[rec.id] = nil
    for i = #order, 1, -1 do
        if order[i] == rec.id then
            table.remove(order, i)
        end
    end
    publish(rec)
    return true, nil
end

local function fresh_id(base: string): string?
    local id = base
    local n = 2
    while contacts[id] ~= nil do
        id = base .. "_" .. tostring(n)
        n += 1
        if n > 40 then
            return nil
        end
    end
    return id
end

function PhoneComms.contact(spec: ContactSpec): any
    if type(spec) ~= "table" or type(spec.name) ~= "string" then
        return nil
    end
    local name = sanitize(spec.name, 255)
    if name == "" then
        return nil
    end
    local subtitle = if type(spec.subtitle) == "string" then sanitize(spec.subtitle, 255) else ""
    local explicit = if type(spec.id) == "string" then clean_id(spec.id) else ""
    local id = explicit
    if id == "" then
        local allocated = fresh_id(slug(name))
        if allocated == nil then
            return nil
        end
        id = allocated
    end
    local existing = contacts[id]
    if existing ~= nil and not existing.removed then
        existing.name = name
        existing.subtitle = subtitle
        existing.avatar = spec.avatar
        existing.color = color_of(spec.color)
        existing.callable = spec.callable ~= false
        existing.textable = spec.textable ~= false
        existing.on_call = if type(spec.on_call) == "function" then spec.on_call else nil
        existing.on_text_open = if type(spec.on_text_open) == "function" then spec.on_text_open else nil
        existing.on_reply = if type(spec.on_reply) == "function" then spec.on_reply else nil
        if not existing.callable then
            native_contact_remove(existing)
            existing.native_refused = false
            existing.native_dirty = false
        else
            existing.native_refused = false
            existing.native_dirty = true
            try_bind(existing)
        end
        publish(existing)
        local added = payload_id(existing)
        added.subtitle = existing.subtitle
        emit("vise.phone.contact_added", added)
        return existing.handle
    end
    if #order >= MAX_CONTACTS then
        return nil
    end
    local handle = setmetatable({
        id = id,
        name = name,
        subtitle = subtitle,
        native_id = nil :: number?,
    }, Handle)
    local rec: ContactRec = {
        id = id,
        name = name,
        subtitle = subtitle,
        avatar = spec.avatar,
        color = color_of(spec.color),
        callable = spec.callable ~= false,
        textable = spec.textable ~= false,
        on_call = if type(spec.on_call) == "function" then spec.on_call else nil,
        on_text_open = if type(spec.on_text_open) == "function" then spec.on_text_open else nil,
        on_reply = if type(spec.on_reply) == "function" then spec.on_reply else nil,
        native_id = nil,
        native_refused = false,
        native_dirty = true,
        messages = {},
        unread = 0,
        replies = {},
        next_msg = 1,
        activity_ms = now_ms,
        removed = false,
        handle = handle,
    }
    contacts[id] = rec
    table.insert(order, id)
    if rec.callable then
        try_bind(rec)
    else
        rec.native_dirty = false
    end
    publish(rec)
    local added = payload_id(rec)
    added.subtitle = rec.subtitle
    emit("vise.phone.contact_added", added)
    return handle
end

function PhoneComms.find(id: string): any
    if type(id) ~= "string" then
        return nil
    end
    local rec = contacts[id]
    if rec == nil or rec.removed then
        return nil
    end
    return rec.handle
end

function PhoneComms.notify(contact: any, body: string, opts: any?): (boolean, string?)
    local handle = if type(contact) == "string" then PhoneComms.find(contact) else contact
    if record_of(handle) == nil then
        return false, "unknown contact"
    end
    return Handle.notify(handle, body, opts)
end

function PhoneComms.send_sms(contact: any, text: string, opts: any?): (boolean, string?)
    local handle = if type(contact) == "string" then PhoneComms.find(contact) else contact
    if record_of(handle) == nil then
        return false, "unknown contact"
    end
    return Handle.send_text(handle, text, opts)
end

function PhoneComms.incoming_call(contact: any, opts: any?): (boolean, string?)
    local handle = if type(contact) == "string" then PhoneComms.find(contact) else contact
    if record_of(handle) == nil then
        return false, "unknown contact"
    end
    return Handle.call_incoming(handle, opts)
end

function PhoneComms.hub_rows(): { any }
    return hub_list()
end

function PhoneComms.screen(): string
    return screen
end

local function open_hub(): (boolean, string?)
    if live_call ~= nil then
        return false, "on a call"
    end
    came_from_hub = true
    set_screen("hub", nil)
    return true, nil
end

function PhoneComms.open_messages(): (boolean, string?)
    return open_hub()
end

local function messages_icon(): buffer
    local pixels = buffer.create(8 * 8 * 4)
    for i = 0, 255, 4 do
        buffer.writeu8(pixels, i, 46)
        buffer.writeu8(pixels, i + 1, 196)
        buffer.writeu8(pixels, i + 2, 120)
        buffer.writeu8(pixels, i + 3, 255)
    end
    return pixels
end

function PhoneComms.mount_messages_app(opts: any?): (boolean, string?)
    local o = if type(opts) == "table" then opts else {}
    if type(o.id) == "string" then
        local cleaned = sanitize(o.id, 32)
        if cleaned ~= "" then
            app_name = cleaned
        end
    end
    if type(o.label) == "string" then
        local cleaned = sanitize(o.label, 24)
        if cleaned ~= "" then
            app_label = cleaned
        end
    end
    app_icon = icon_key(o.icon)
    app_icon_path = if type(o.icon_path) == "string" and o.icon_path ~= "" then o.icon_path else nil
    if app_state ~= "ready" then
        app_state = "pending"
    end
    return true, nil
end

local function mount_app()
    if app_state ~= "pending" then
        return
    end
    local gui = game_ui()
    local phone = phone_api()
    if gui == nil or phone == nil then
        return
    end
    local key = app_icon
    if key == nil and app_icon_path ~= nil and type(gui.picture_load) == "function" then
        local ok, pic, why = pcall(gui.picture_load, app_icon_path, "phone_comms_icon")
        if ok and type(pic) == "string" then
            key = pic
        elseif ok and not reason_is_unavailable(why) and pic == false then
            app_state = "refused"
            return
        else
            return
        end
    end
    if key == nil and type(gui.picture_rgba) == "function" then
        local ok, pic, why = pcall(gui.picture_rgba, "phone_comms_icon", 8, 8, messages_icon())
        if ok and type(pic) == "string" then
            key = pic
            app_icon = pic
        elseif ok and not reason_is_unavailable(why) then
            app_state = "refused"
            return
        else
            return
        end
    end
    if key == nil or type(phone.app_add) ~= "function" then
        return
    end
    local ok, id, why = pcall(phone.app_add, app_name, app_label, key)
    if ok and type(id) == "number" and id > 0 then
        app_numeric = id
        app_state = "ready"
        return
    end
    if ok and reason_is_unavailable(why) then
        return
    end
    app_state = "refused"
end

local function poll_app()
    if app_state ~= "ready" or app_numeric == nil then
        return
    end
    local phone = phone_api()
    if phone == nil or type(phone.app_poll) ~= "function" then
        return
    end
    local ok, opened = pcall(phone.app_poll, app_numeric)
    if ok and opened == app_numeric and live_call == nil then
        open_hub()
    end
end

local function poll_contacts()
    local phone = phone_api()
    if phone == nil or type(phone.contact_poll) ~= "function" then
        return
    end
    for _, id in order do
        local rec = contacts[id]
        if rec ~= nil and rec.native_id ~= nil and not rec.removed then
            local ok, ev = pcall(phone.contact_poll, rec.native_id)
            if ok and type(ev) == "table" then
                if ev.kind == "call" then
                    if live_call == nil then
                        if rec.on_call ~= nil then
                            pcall(rec.on_call, rec.handle)
                        else
                            rec.handle:start_call({})
                        end
                    end
                elseif ev.kind == "select" and live_call == nil and rec.textable then
                    rec.handle:open_thread()
                end
            end
        end
    end
end

local function bind_pending()
    for _, id in order do
        local rec = contacts[id]
        if rec ~= nil then
            local had_id = rec.native_id ~= nil
            try_bind(rec)
            if not had_id and rec.native_id ~= nil and #rec.messages > 0 then
                local last = rec.messages[#rec.messages]
                native_sms_sync(rec, last.text, last.from ~= "player")
                if #rec.replies > 0 then
                    native_sms_sync_replies(rec)
                end
            end
        end
    end
end

local function poll_native_messenger()
    if not native_ready() then
        return
    end
    for _, id in order do
        local rec = contacts[id]
        if rec ~= nil and rec.native_id ~= nil and not rec.removed then
            local ok, opened = pcall((vise :: any).native.call, "VISE::_SMS_POLL_REPLY", "u32,i32->i32,u32", rec.native_id, -2)
            if ok and opened == 1 then
                open_native_reply_picker(rec)
            end
            local ok_r, picked = pcall((vise :: any).native.call, "VISE::_SMS_POLL_REPLY", "u32,i32->i32,u32", rec.native_id, -3)
            if ok_r and type(picked) == "number" and picked >= 0 then
                local r = rec.replies[picked + 1]
                if r ~= nil then
                    rec.handle:send_reply(r.id)
                    native_sms_sync_replies(rec)
                end
            end
        end
    end
end

local function accept_selection()
    if screen == "hub" then
        local rows = hub_list()
        local row = rows[selection]
        if row == nil then
            return
        end
        local rec = contacts[row.id]
        if rec ~= nil then
            came_from_hub = true
            set_screen("thread", rec.id)
            rec.unread = 0
            if rec.on_text_open ~= nil then
                pcall(rec.on_text_open, rec.handle)
            end
        end
        return
    end
    if screen == "thread" and focus ~= nil then
        local rec = contacts[focus]
        if rec == nil then
            return
        end
        local reply = rec.replies[selection]
        if reply ~= nil then
            rec.handle:send_reply(reply.id)
        end
        return
    end
    if screen == "call" and live_call ~= nil and focus ~= nil then
        local rec = contacts[focus]
        if rec == nil then
            return
        end
        if live_call.phase == "ringing" and live_call.direction == "in" then
            if selection <= 1 then
                rec.handle:answer()
            else
                rec.handle:decline()
            end
        else
            rec.handle:hangup()
        end
    end
end

local function go_back()
    if screen == "call" and focus ~= nil then
        local rec = contacts[focus]
        if rec ~= nil then
            rec.handle:hangup()
        end
        return
    end
    if screen == "thread" and came_from_hub then
        set_screen("hub", nil)
        return
    end
    set_screen("none", nil)
    close_list()
end

local function move_selection(delta: number)
    local count = 1
    if screen == "hub" then
        count = math.max(1, #hub_list())
    elseif screen == "thread" and focus ~= nil then
        local rec = contacts[focus]
        count = if rec ~= nil then math.max(1, #rec.replies) else 1
    elseif screen == "call" and live_call ~= nil and live_call.phase == "ringing" and live_call.direction == "in" then
        count = 2
    end
    selection += delta
    if selection < 1 then
        selection = count
    elseif selection > count then
        selection = 1
    end
end

local function just_key(name: string): boolean
    local input = (vise :: any).input
    if type(input) ~= "table" or type(input.just_pressed) ~= "function" then
        return false
    end
    local ok, down = pcall(input.just_pressed, name)
    return ok and down == true
end

local function just_pad(name: string): boolean
    local input = (vise :: any).input
    if type(input) ~= "table" or type(input.pad_just_pressed) ~= "function" then
        return false
    end
    local ok, down = pcall(input.pad_just_pressed, name)
    return ok and down == true
end

local function phone_is_live_and_closed(): boolean
    local gui = game_ui()
    if gui == nil or type(gui.available) ~= "function" then
        return false
    end
    local ok_av, avail = pcall(gui.available)
    if not ok_av or avail ~= true then
        return false
    end
    local phone = phone_api()
    if phone == nil or type(phone.is_open) ~= "function" then
        return false
    end
    local ok_open, is_open = pcall(phone.is_open)
    return ok_open and is_open == false
end

local function poll_keys()
    local call = live_call
    if call ~= nil then
        local incoming = call.phase == "ringing" and call.direction == "in"
        if incoming and (just_key("UP") or just_pad("DPAD_UP")) then
            connect_call(call)
        elseif just_key("BACKSPACE") or just_key("BACK") or just_key("DOWN")
            or just_pad("B") or just_pad("DPAD_DOWN") then
            end_call(if incoming then "decline" elseif call.phase == "ringing" then "cancel" else "hangup")
        end
        return
    end
    if screen == "none" or phone_is_live_and_closed() then
        return
    end
    if just_key("UP") or just_key("LEFT") or just_pad("DPAD_UP") or just_pad("DPAD_LEFT") then
        move_selection(-1)
        return
    end
    if just_key("DOWN") or just_key("RIGHT") or just_pad("DPAD_DOWN") or just_pad("DPAD_RIGHT") then
        move_selection(1)
        return
    end
    if just_key("ENTER") or just_key("RETURN") or just_pad("A") then
        accept_selection()
        return
    end
    if just_key("BACKSPACE") or just_key("BACK") or just_pad("B") then
        go_back()
    end
end

local function list_rows(): ({ string }, string)
    if screen == "thread" and focus ~= nil then
        local rec = contacts[focus]
        local rows: { string } = {}
        if rec ~= nil then
            for _, reply in rec.replies do
                table.insert(rows, reply.label)
                if #rows >= 12 then
                    break
                end
            end
        end
        if #rows == 0 then
            return { "Close" }, "thread-close"
        end
        return rows, "thread-" .. table.concat(rows, "|")
    end
    if screen == "hub" then
        local rows: { string } = {}
        local parts: { string } = {}
        for _, row in hub_list() do
            local label = row.name
            if row.unread > 0 then
                label ..= " (" .. tostring(row.unread) .. ")"
            end
            table.insert(rows, label)
            table.insert(parts, tostring(row.id) .. ":" .. tostring(row.unread))
            if #rows >= 12 then
                break
            end
        end
        if #rows == 0 then
            return { "No messages" }, "hub-empty"
        end
        return rows, "hub-" .. table.concat(parts, ",")
    end
    return {}, ""
end

local function act_list_row(row: number)
    if screen == "hub" then
        selection = row
        local rows = hub_list()
        if rows[row] == nil then
            set_screen("none", nil)
            return
        end
        accept_selection()
        return
    end
    if screen == "thread" then
        local rec = if focus ~= nil then contacts[focus] else nil
        if rec == nil or #rec.replies == 0 then
            go_back()
            return
        end
        selection = row
        accept_selection()
        return
    end
end

local function poll_list()
    if not list_owned or list_mod == nil or type(list_mod.update) ~= "function" then
        return
    end
    local ok, ev, row = pcall(list_mod.update)
    if not ok or type(row) ~= "number" then
        return
    end
    if ev == "picked" then
        act_list_row(row)
    elseif ev == "back" then
        go_back()
    end
end

local function sync_list()
    if overlay_available() or screen == "none" or screen == "call" or live_call ~= nil then
        if list_owned then
            close_list()
        end
        return
    end
    local rows, key = list_rows()
    if #rows == 0 then
        if list_owned then
            close_list()
        end
        return
    end
    if list_owned and key == list_key then
        return
    end
    if list_fail_key == key then
        return
    end
    local menu = list_api()
    if menu == nil or type(menu.open) ~= "function" then
        list_fail_key = key
        return
    end
    local packed = {}
    for i, text in rows do
        packed[i] = { text = text }
    end
    local ok, opened = pcall(menu.open, packed, { stay_open = true, highlight = 1 })
    if ok and opened == true then
        list_owned = true
        list_key = key
        list_mod = menu
    else
        list_fail_key = key
    end
end

local function paint(rect: any)
    local ui = vise.ui
    local x, y, w, h = rect.x, rect.y, rect.w, rect.h
    local accent = { 0.18, 0.77, 0.47 }
    local title = "Messages"
    local sub = ""
    local rec = if focus ~= nil then contacts[focus] else nil
    if rec ~= nil then
        accent = rec.color
    end
    if screen == "thread" and rec ~= nil then
        title = rec.name
        sub = rec.subtitle
    elseif screen == "hub" then
        local unread = 0
        for _, row in hub_list() do
            unread += row.unread
        end
        if unread > 0 then
            sub = tostring(unread) .. " unread"
        end
    end
    ui.draw_rect(x, y, w, h, 0.04, 0.05, 0.08, 0.96, 12)
    ui.draw_rect(x, y, w, 40, 0.07, 0.08, 0.11, 1, 0)
    ui.draw_rect(x, y + 38, w, 2, accent[1], accent[2], accent[3], 1, 0)
    ui.draw_text(x + 12, y + 6, title, 0.95, 0.96, 0.98, 1)
    if sub ~= "" then
        ui.draw_text(x + 12, y + 22, sub, 0.68, 0.72, 0.76, 1)
    end
    local body_y = y + 48
    if screen == "hub" then
        local rows = hub_list()
        local start = 1
        if selection > 6 then
            start = selection - 5
        end
        local shown = 0
        for i = start, #rows do
            if shown >= 6 or body_y > y + h - 36 then
                break
            end
            local row = rows[i]
            local bg = if i == selection then 0.16 else 0.09
            ui.draw_rect(x + 8, body_y, w - 16, 36, bg, bg + 0.02, bg + 0.03, 1, 6)
            ui.draw_text(x + 16, body_y + 4, row.name, 0.95, 0.96, 0.98, 1)
            local snippet = row.preview
            if row.unread > 0 then
                snippet = "(" .. tostring(row.unread) .. ") " .. snippet
            end
            ui.draw_text(x + 16, body_y + 18, snippet, 0.62, 0.66, 0.7, 1)
            body_y += 40
            shown += 1
        end
    elseif screen == "thread" and rec ~= nil then
        local start = math.max(1, #rec.messages - 4)
        for i = start, #rec.messages do
            local msg = rec.messages[i]
            local mine = msg.from == "player"
            local bubble_w = math.max(48, w - 36)
            local bx = if mine then x + w - bubble_w - 10 else x + 10
            local cr, cg, cb = 0.16, 0.17, 0.2
            if mine then
                cr, cg, cb = accent[1], accent[2], accent[3]
            end
            ui.draw_rect(bx, body_y, bubble_w, 28, cr, cg, cb, 0.95, 8)
            local shown = msg.text
            if #shown > 28 then
                shown = string.sub(shown, 1, 27) .. "…"
            end
            ui.draw_text(bx + 8, body_y + 6, shown, 0.96, 0.97, 0.98, 1)
            body_y += 32
        end
        local reply_y = y + h - 28 - math.min(3, #rec.replies) * 24
        for i, reply in rec.replies do
            if i > 3 then
                break
            end
            local bg = if i == selection then accent[1] else 0.12
            local g = if i == selection then accent[2] else 0.13
            local b = if i == selection then accent[3] else 0.16
            ui.draw_rect(x + 8, reply_y, w - 16, 22, bg, g, b, 1, 6)
            ui.draw_text(x + 16, reply_y + 3, reply.label, 0.96, 0.97, 0.98, 1)
            reply_y += 24
        end
    end
    ui.draw_text(x + 12, y + h - 18, "ENTER select    BKSP back", 0.5, 0.54, 0.58, 1)
end

local function draw_screen()
    if screen == "none" or screen == "call" or live_call ~= nil or not overlay_available() or phone_is_live_and_closed() then
        return
    end
    local ok_app, phone_app = pcall(require, "phone_app")
    if not ok_app then
        return
    end
    local rect = phone_app.screen_pixels()
    if rect.w < 8 or rect.h < 8 then
        return
    end
    vise.ui.push_clip_rect(rect.x, rect.y, rect.w, rect.h)
    pcall(paint, rect)
    vise.ui.pop_clip_rect()
end

local function release_native()
    local phone = phone_api()
    if live_call ~= nil then
        native_call_end(live_call)
        live_call = nil
    end
    if phone ~= nil and type(phone.contact_clear) == "function" then
        pcall(phone.contact_clear)
    elseif phone ~= nil and type(phone.contact_remove) == "function" then
        for _, id in order do
            local rec = contacts[id]
            if rec ~= nil and rec.native_id ~= nil then
                pcall(phone.contact_remove, rec.native_id)
            end
        end
    end
    if app_numeric ~= nil and phone ~= nil and type(phone.app_remove) == "function" then
        pcall(phone.app_remove, app_numeric)
    end
    if overlay_on and phone ~= nil and type(phone.overlay_set) == "function" then
        pcall(phone.overlay_set, OVERLAY_TOKEN, false)
    end
    clear_labels()
    close_list()
    native_sms_clear_all()
end

function PhoneComms.clear()
    if live_call ~= nil then
        native_call_end(live_call)
    end
    live_call = nil
    jobs = {}
    native_sms_clear_all()
    local phone = phone_api()
    if phone ~= nil and type(phone.contact_clear) == "function" then
        pcall(phone.contact_clear)
    end
    for _, rec in contacts do
        rec.removed = true
        rec.native_id = nil
    end
    contacts = {}
    order = {}
    set_screen("none", nil)
    came_from_hub = false
    close_list()
    if overlay_on and phone ~= nil and type(phone.overlay_set) == "function" then
        pcall(phone.overlay_set, OVERLAY_TOKEN, false)
    end
    overlay_on = false
    clear_labels()
end

local function on_tick(dt: number)
    local step_s = dt
    if step_s ~= step_s or step_s < 0 then
        step_s = 0
    elseif step_s > 2 then
        step_s = 2
    end
    local ms = step_s * 1000
    now_ms += ms
    pump_jobs(ms)
    pump_call(ms)
    bind_pending()
    poll_contacts()
    poll_native_messenger()
    mount_app()
    poll_app()
    if (screen == "hub" or screen == "thread") and phone_is_live_and_closed() and overlay_on then
        set_screen("none", nil)
        close_list()
    end
    if list_owned then
        poll_list()
    else
        poll_keys()
    end
    sync_list()
    sync_overlay()
end

function PhoneComms.tick(dt: number)
    on_tick(dt)
end

vise.on_tick(on_tick)
vise.on_unload(function(_reason: string)
    release_native()
    app_numeric = nil
    app_state = "off"
    overlay_on = false
end)

if overlay_available() then
    vise.ui.on_hud(function()
        draw_screen()
    end)
end

return PhoneComms
