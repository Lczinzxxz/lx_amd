--!strict
-- VISE GameUI native adapter (`scripts/lib/game_ui_native.luau`)
-- Turns the native `vise.gameui` table into the facade's provider shape
-- (`scripts/lib/game_ui.luau`, "Native bridge contract"). The native table is
-- player-facing and takes flat arguments; the facade passes option tables, so
-- every function here is a mapping, not a pass-through.
--
-- `provider_from(g)` rebuilds on every call. It returns nil unless the bridge
-- reports `available()` and every mapped native function is present, so the
-- facade keeps its Luau fallbacks when the bridge is missing, offline or partial.
--
-- Routed to native: notice kinds, HUD types/cards, interaction groups, pages,
-- phone entries, pause rows, Settings sections/rows, radio stations/tiles and
-- free-text keys and map blip styles.
-- Stays Luau: the hint box (the native table has no hint kind), interaction
-- prompts with at/entity (the native prompt is at the player only), the list
-- menu / ask page, text labels, blips, image and sound.

type NativeTable = { [string]: any }

local M = {}

local NOTICE_KINDS: { [string]: boolean } = {
    tip = true,
    toast = true,
    banner = true,
    big = true,
    card = true,
    choice = true,
}

-- The facade names the HUD kinds; the native `hud` takes the title's raw type.
local HUD_TYPES: { [string]: number } = {
    tip = 4,
    toast = 11,
    banner = 0,
    big = 1,
    card = 12,
    choice = 7,
}

-- One shared adapter state per native table, so a provider rebuilt on the next
-- `provider()` call still sees the groups the previous one made.
local states: any = setmetatable({}, { __mode = "k" })

local function state_for(g: NativeTable): any
    local state = states[g]
    local generation = if type(g.generation) == "function" then g.generation() else 0
    if state == nil or state.generation ~= generation then
        -- A fresh host can reuse native IDs. Never close or poll its objects
        -- through handles from the previous host, even after a quick rebind.
        local next_id = 0
        if state ~= nil then
            next_id = state.next_id
            for _, choice in pairs(state.choices) do
                if choice.timer then
                    vise.timer.cancel(choice.timer)
                end
            end
            for _, entry in ipairs(state.groups) do
                entry.closed = true
            end
        end
        state = {
            groups = {}, pages = {}, choices = {}, next_id = next_id, generation = generation, apps = {}, contacts = {},
            pause_rows = {}, stations = {}, settings_rows = {}, settings_sections = {}, active_call_id = nil,
        }
        states[g] = state
    end
    return state
end

local function call(f: any, ...: any): (any, any)
    local ok, a, b = pcall(f, ...)
    if not ok then
        return false, tostring(a)
    end
    return a, b
end

local function is_zero_key(key: any): boolean
    if key == nil or key == 0 then
        return true
    end
    if type(key) == "string" then
        local n = tonumber(key)
        return n ~= nil and n == 0
    end
    return false
end

local function valid_seconds(value: any): (boolean, string?)
    if value == nil then
        return true, nil
    end
    if type(value) ~= "number" or value ~= value or value < 0 or value > 60 then
        return false, "seconds must be a number between 0 and 60"
    end
    return true, nil
end

local function is_key(text: string): boolean
    return string.match(text, "^%d+$") ~= nil or string.match(text, "^0[xX]%x+$") ~= nil
end

-- A picture option is an asset path or an already loaded key. Paths go through
-- `picture_load` when the native pictures phase is installed; otherwise the
-- caller gets a reason instead of a path being read as a number.
local function picture_key(g: NativeTable, value: any, name: string?): (any, string?)
    if value == nil then
        return nil, nil
    end
    if type(value) == "number" then
        return tostring(value), nil
    end
    if type(value) ~= "string" then
        return nil, "picture is not an image path or a picture key"
    end
    local text = value :: string
    if is_key(text) then
        return text, nil
    end
    local load = g.picture_load
    if type(load) ~= "function" then
        return nil, "native pictures are not installed; pass a picture key instead of a path"
    end
    local key, err = call(load, text, name)
    if key == false or key == nil then
        return nil, err or "the native bridge could not load the picture"
    end
    if type(key) ~= "string" and type(key) ~= "number" then
        return nil, "the native bridge returned no picture key"
    end
    return tostring(key), nil
end

-- `answers` rows may be strings or `{ text, enabled?, hold_ms? }`. The native
-- table takes plain strings; a disabled answer would become pressable, so it is
-- refused. `hold_ms` has no native counterpart and is ignored.
local function answer_texts(answers: any): (any, string?)
    if answers == nil then
        return nil, nil
    end
    if type(answers) ~= "table" then
        return nil, "answers is not a table"
    end
    local rows = answers :: { any }
    local count = #rows
    if count > 4 then
        return nil, "answers takes at most 4 rows"
    end
    local out: { string } = {}
    for i = 1, count do
        local row = rows[i]
        local text = if type(row) == "table" then row.text else row
        if type(text) ~= "string" then
            return nil, string.format("answer %d has no text", i)
        end
        if type(row) == "table" and row.enabled == false then
            return nil, string.format("answer %d is disabled; native choice answers cannot be disabled", i)
        end
        out[i] = text
    end
    return out, nil
end

local function fn(t: any, name: string): boolean
    return type(t) == "table" and type(t[name]) == "function"
end

-- The native table always covers every surface, including stubs. Require the
-- functions this adapter actually maps so a partial table falls back whole.
local function ready(g: NativeTable): boolean
    if not (fn(g, "notice") and fn(g, "cancel") and fn(g, "hud")
        and fn(g, "group") and fn(g, "group_poll") and fn(g, "group_close")
        and fn(g, "page") and fn(g, "page_poll") and fn(g, "page_close")) then
        return false
    end
    local phone = g.phone
    if not (fn(phone, "app_add") and fn(phone, "app_remove")
        and fn(phone, "reminder_add") and fn(phone, "message_send")
        and fn(phone, "feed_post") and fn(phone, "wallpaper_set")
        and fn(phone, "picture_set")) then
        return false
    end
    local pause = g.pause
    if not (fn(pause, "row_add") and fn(pause, "row_remove")) then
        return false
    end
    local settings = g.settings
    if not (fn(settings, "section_add") and fn(settings, "section_remove")
        and fn(settings, "row_add") and fn(settings, "row_remove")) then
        return false
    end
    local radio = g.radio
    if not (fn(radio, "station_add") and fn(radio, "station_remove")
        and fn(radio, "tile_set")) then
        return false
    end
    return true
end

local function build(g: NativeTable): any
    local state = state_for(g)
    -- Tells the facade this provider is the native map (no hint kind); a plain
    -- future provider table is not marked and keeps the whole notice contract.
    local provider: any = { __native_adapter = true }
    local function phone_app_events_ready(status: any): boolean
        return type(g.phone.app_poll) == "function" and type(status) == "string" and
            string.find(status, "phone_app_events=ready", 1, true) ~= nil
    end

    local function close_group(entry: any): (boolean, string?)
        if entry.closed then
            return false, "the group is gone"
        end
        entry.closing = true
        local ok, err = call(g.group_close, entry.id)
        entry.closed = ok == true or err == "not_found"
        if ok ~= true then
            return false, err or "the native bridge refused the close"
        end
        return true, nil
    end

    function provider.hud_clear(id: number): (boolean, string?)
        if type(id) ~= "number" then
            return false, "id is not a number"
        end
        local entry = state.choices[id]
        if entry then
            entry.closing = true
            entry.on_answer = nil
            if entry.timer then
                vise.timer.cancel(entry.timer)
                entry.timer = nil
            end
        end
        local ok, err = call(g.cancel, id)
        if ok == true or err == "not_found" then
            state.choices[id] = nil
        end
        if ok ~= true then
            return false, err or "the native bridge refused the cancel"
        end
        return true, nil
    end

    local function post(hud: boolean, kind: string, title: string?, body: string?, opts: any): (any, any)
        if not NOTICE_KINDS[kind] then
            return false, "unknown native notice kind " .. tostring(kind)
        end
        if opts ~= nil and type(opts) ~= "table" then
            return false, "opts is not a table"
        end
        opts = opts or {}
        local answers, awhy = answer_texts(opts.answers)
        if awhy ~= nil then
            return false, awhy
        end
        if answers and (kind ~= "choice" or #answers == 0) then
            return false, "only choice notices accept 1 to 4 answers"
        end
        if opts.on_answer ~= nil and (not answers or type(opts.on_answer) ~= "function"
            or type(g.hud_poll) ~= "function") then
            return false, "on_answer requires a callback, choice answers and native HUD polling"
        end
        local seconds = opts.seconds
        local sec_ok, sec_err = valid_seconds(seconds)
        if not sec_ok then
            return false, sec_err
        end
        local key, why = picture_key(g, opts.picture)
        if why ~= nil then
            return false, why
        end
        -- The title expires the message, but its answer prompts are separate.
        -- Reserve the timeout before posting so a full timer pool leaks nothing.
        local entry: any = nil
        if answers then
            entry = { on_answer = opts.on_answer, count = #answers }
            local duration = if seconds and seconds > 0 then seconds else 8
            local ok, timer = pcall(vise.timer.after, duration * 1000, function()
                entry.timer = nil
                entry.closing = true
            end)
            if not ok then
                return false, tostring(timer)
            end
            entry.timer = timer
        end
        local fn = if hud then g.hud else g.notice
        local token = if hud then HUD_TYPES[kind] else kind
        local id, err = call(fn, token, title or "", body or "", key, seconds, answers)
        if type(id) ~= "number" then
            if entry then
                vise.timer.cancel(entry.timer)
            end
            return false, err or "the native bridge returned no notice id"
        end
        if entry then
            state.choices[id] = entry
        end
        return id, nil
    end

    function provider.notice(kind: string, title: string?, body: string?, opts: any): (any, any)
        return post(false, kind, title, body, opts)
    end

    function provider.hud_show(kind: string, title: string?, body: string?, opts: any): (any, any)
        return post(true, kind, title, body, opts)
    end

    function provider.hud_status(_id: number): (string?, string?)
        return nil, "native HUD status not supported"
    end

    function provider.hud_empty(): (boolean, string?)
        return false, "native HUD status not supported"
    end

    -- Interaction groups are one native prompt per choice, at the player. The
    -- facade's at/entity position is ignored; the native prompt cannot move.
    function provider.group(opts: any): (any, any)
        if type(opts) ~= "table" then
            return nil, "opts is not a table"
        end
        local options = opts.options
        if type(options) ~= "table" then
            return nil, "options is not a table"
        end
        local rows = options :: { any }
        local count = #rows
        if count == 0 or count > 4 then
            return nil, string.format("%d choices; native groups take 1 to 4", count)
        end
        if opts.heading ~= nil and type(opts.heading) ~= "string" then
            return nil, "heading is not a string"
        end
        local choices: { string } = {}
        for i = 1, count do
            local row = rows[i]
            local text = if type(row) == "table" then row.text else row
            if type(text) ~= "string" then
                return nil, string.format("choice %d has no text", i)
            end
            if type(row) == "table" and row.enabled == false then
                return nil, string.format("choice %d is disabled; native groups cannot show disabled choices", i)
            end
            choices[i] = text
        end
        local id, err = call(g.group, opts.heading or "", choices)
        if id == false or id == nil then
            return nil, err or "the native bridge refused the group"
        end
        if type(id) ~= "number" then
            return nil, "the native bridge returned no group id"
        end
        local entry: any = { id = id, options = rows, closed = false }
        local handle: any = {}
        function handle.remove(_self: any): (boolean, string?)
            state_for(g)
            return close_group(entry)
        end
        function handle.set_text(_self: any, _text: string): (boolean, string?)
            return false, "native interaction group text cannot change; remove the group and make a new one"
        end
        function handle.exists(_self: any): boolean
            return state_for(g) == state and not entry.closed
        end
        entry.handle = handle
        table.insert(state.groups, entry)
        return handle, nil
    end

    function provider.update()
        if state_for(g) ~= state then
            return
        end
        -- Callbacks may close everything or open the next page/group. Take both
        -- snapshots before dispatch so one press cannot traverse multiple menus.
        local groups = if #state.groups > 0 then table.clone(state.groups) else nil
        local pages = if next(state.pages) ~= nil then table.clone(state.pages) else nil
        if next(state.choices) ~= nil then
            for id, entry in pairs(table.clone(state.choices)) do
                if state.choices[id] ~= entry then
                    continue
                end
                if entry.closing then
                    provider.hud_clear(id)
                elseif entry.on_answer then
                    local slot, why = call(g.hud_poll, id)
                    if type(slot) == "number" and slot >= 1 and slot <= entry.count then
                        local callback = entry.on_answer
                        provider.hud_clear(id)
                        pcall(callback, slot, id)
                    elseif why == "not_found" then
                        vise.timer.cancel(entry.timer)
                        state.choices[id] = nil
                    end
                end
            end
        end
        if groups then
            for _, entry in ipairs(groups) do
                if entry.closing and not entry.closed then
                    close_group(entry)
                elseif not entry.closed then
                    local pressed, why = call(g.group_poll, entry.id)
                    if type(pressed) == "number" and pressed >= 1 and pressed <= #entry.options then
                        entry.closed = true -- native poll consumes the group
                        local row = entry.options[pressed]
                        local on_select = if type(row) == "table" then row.on_select else nil
                        if type(on_select) == "function" then
                            pcall(on_select, pressed)
                        end
                    elseif why == "not_found" then
                        entry.closed = true
                    end
                end
            end
            for i = #state.groups, 1, -1 do
                if state.groups[i].closed then
                    table.remove(state.groups, i)
                end
            end
        end
        if pages then
            for id, entry in pairs(pages) do
                if state.pages[id] ~= entry then
                    continue
                end
                if entry.closing then
                    provider.page_close(id)
                    continue
                end
                local slot, why = call(g.page_poll, entry.handle)
                if type(slot) == "number" and slot >= 1 then
                    local callback = entry.on_button
                    provider.page_close(id)
                    if type(callback) == "function" then
                        pcall(callback, slot)
                    end
                elseif why == "not_found" then
                    -- The title can still own an alert after losing its poll record.
                    provider.page_close(id)
                end
            end
        end
        if next(state.apps) ~= nil then
            for id, entry in pairs(table.clone(state.apps)) do
                if state.apps[id] == entry and entry.on_open ~= nil then
                    local opened, err = call(g.phone.app_poll, id)
                    if opened == id then
                        pcall(entry.on_open, id)
                    elseif err == "not_found" then
                        state.apps[id] = nil
                    end
                end
            end
        end
        if next(state.contacts) ~= nil then
            for id, entry in pairs(table.clone(state.contacts)) do
                if state.contacts[id] == entry then
                    local called, err = call(g.phone_contact_poll, id)
                    if called == id and entry.on_call ~= nil then
                        pcall(entry.on_call, id)
                    elseif err == "not_found" then
                        state.contacts[id] = nil
                    end
                end
            end
        end
    end

    function provider.close_all()
        if state_for(g) ~= state then
            return
        end
        for id in pairs(state.choices) do
            provider.hud_clear(id)
        end
        for i = #state.groups, 1, -1 do
            local entry = state.groups[i]
            if not entry.closed then
                close_group(entry)
            end
            if entry.closed then
                table.remove(state.groups, i)
            end
        end
        for id in pairs(state.pages) do
            provider.page_close(id)
        end
        for id, entry in pairs(state.apps) do
            entry.on_open = nil
            provider.phone_remove("app", id)
        end
        for id, entry in pairs(state.contacts) do
            entry.on_call = nil
            provider.phone_remove("contact", id)
        end
        if state.active_call_id ~= nil then
            provider.phone_call_end(state.active_call_id)
        end
        -- Keep transient failures for a later close. A removed section also
        -- retires its rows, even if a separate row removal failed.
        for id in pairs(state.pause_rows) do
            provider.pause_remove(id)
        end
        for id in pairs(state.stations) do
            provider.radio_remove_station(id)
        end
        for id in pairs(state.settings_rows) do
            provider.settings_remove(id)
        end
        for id in pairs(state.settings_sections) do
            provider.settings_remove(id)
        end
    end

    function provider.page_show(opts: any): (any, any)
        if type(opts) ~= "table" then
            return nil, "opts is not a table"
        end
        if opts.title ~= nil and type(opts.title) ~= "string" then
            return nil, "title is not a string"
        end
        if opts.body ~= nil and type(opts.body) ~= "string" then
            return nil, "body is not a string"
        end
        local labels: { string } = {}
        if opts.buttons ~= nil then
            if type(opts.buttons) ~= "table" or #opts.buttons < 1 or #opts.buttons > 5 then
                return nil, "buttons must be an array of 1 to 5 labels"
            end
            for i = 1, #opts.buttons do
                local row = opts.buttons[i]
                local text = if type(row) == "table" then row.text else row
                if type(text) ~= "string" then
                    return nil, string.format("button %d has no text", i)
                end
                labels[i] = text
            end
        else
            labels = { "OK" }
        end
        local handle, err = call(
            g.page,
            opts.title or "",
            opts.body or "",
            labels,
            opts.priority or 0,
            opts.background or 0
        )
        if handle == false or handle == nil then
            return false, err or "the native bridge refused the page"
        end
        state.next_id += 1
        local id = state.next_id
        state.pages[id] = { handle = tostring(handle), on_button = opts.on_button }
        return id, nil
    end

    -- A page closes on its button press; `on_button(slot)` gets 1..5.
    function provider.page_close(id: number): (boolean, string?)
        if type(id) ~= "number" then
            return false, "id is not a number"
        end
        local entry = state.pages[id]
        if entry == nil then
            return false, "the page is gone"
        end
        entry.closing = true
        entry.on_button = nil
        local ok, err = call(g.page_close, entry.handle)
        if ok == true or err == "not_found" then
            state.pages[id] = nil
        end
        if ok ~= true then
            return false, err or "the native bridge refused the page close"
        end
        return true, nil
    end

    function provider.phone_app(opts: any): (any, any)
        if type(opts) ~= "table" then
            return nil, "opts is not a table"
        end
        local name = opts.id
        if type(name) ~= "string" and type(name) ~= "number" then
            return nil, "app needs a string id"
        end
        if opts.label ~= nil and type(opts.label) ~= "string" then
            return nil, "label is not a string"
        end
        if opts.on_select ~= nil then
            return nil, "use on_open for a phone app"
        end
        if opts.on_open ~= nil then
            if type(opts.on_open) ~= "function" then
                return nil, "on_open is not a function"
            end
            if not phone_app_events_ready(call(g.status)) then
                return nil, "not_supported"
            end
        end
        local source = opts.icon
        if opts.icon_path ~= nil then
            if source ~= nil or opts.icon_key ~= nil or type(opts.icon_path) ~= "string" or
                opts.icon_path == "" or is_key(opts.icon_path) then
                return nil, "icon_path requires one image path"
            end
            source = opts.icon_path
        elseif opts.icon_key ~= nil then
            local key_type = type(opts.icon_key)
            if source ~= nil or (key_type ~= "string" and key_type ~= "number") or
                (key_type == "string" and not is_key(opts.icon_key)) then
                return nil, "icon_key requires one 64-bit picture key"
            end
            source = opts.icon_key
        end
        local key, why = picture_key(g, source)
        if why ~= nil then
            return nil, why
        end
        if is_zero_key(key) then
            return nil, "app needs an icon_path or icon_key"
        end
        local id, err = call(g.phone.app_add, tostring(name), opts.label, key)
        if type(id) ~= "number" then
            return false, err or "the native bridge refused the app"
        end
        state.apps[id] = { on_open = opts.on_open }
        return id, nil
    end

    local contacts_present = type(g.phone_contact_add) == "function"
        and type(g.phone_contact_remove) == "function" and type(g.phone_contact_poll) == "function"

    function provider.phone_contact(opts: any): (any, any)
        if not contacts_present then
            return nil, "native phone contacts are unavailable"
        end
        if type(opts) ~= "table" or type(opts.name) ~= "string" then
            return nil, "contact needs a name"
        end
        if opts.subtitle ~= nil and type(opts.subtitle) ~= "string" then
            return nil, "subtitle is not a string"
        end
        if opts.on_call ~= nil and type(opts.on_call) ~= "function" then
            return nil, "on_call is not a function"
        end
        local id, err = call(g.phone_contact_add, opts.name, opts.subtitle, opts.picture, opts.id)
        if type(id) ~= "number" or id == 0 then
            return nil, err or "the native bridge refused the contact"
        end
        state.contacts[id] = { on_call = opts.on_call }
        return id, nil
    end

    local call_screen_present = fn(g.phone, "call_show") and fn(g.phone, "call_update")
        and fn(g.phone, "call_end") and fn(g.phone, "call_state")

    function provider.phone_call_show(opts: any): (any, any)
        if not call_screen_present then
            return nil, "native phone call screen is unavailable"
        end
        if type(opts) ~= "table" then
            return nil, "opts is not a table"
        end
        if type(opts.caller) ~= "string" or opts.caller == "" then
            return nil, "call needs a caller name"
        end
        if opts.status ~= nil and type(opts.status) ~= "string" then
            return nil, "status is not a string"
        end
        if opts.state ~= nil and opts.state ~= "ringing" and opts.state ~= "connected" then
            return nil, "state must be ringing or connected"
        end
        local icon_src = if opts.icon_path ~= nil then opts.icon_path
            elseif opts.icon_key ~= nil then opts.icon_key
            else opts.icon
        local icon_key, icon_err = picture_key(g, icon_src)
        if icon_err ~= nil then
            return nil, icon_err
        end
        local bg_key, bg_err = picture_key(g, opts.background)
        if bg_err ~= nil then
            return nil, bg_err
        end
        local id, err = call(g.phone.call_show, opts.caller, opts.status, icon_key, bg_key, opts.state)
        if type(id) ~= "number" or id == 0 then
            return false, err or "the native bridge refused the call"
        end
        state.active_call_id = id
        return id, err
    end

    function provider.phone_call_update(id: number, opts: any): (boolean, string?)
        if not call_screen_present then
            return false, "native phone call screen is unavailable"
        end
        if type(id) ~= "number" or id == 0 then
            return false, "id is not a number"
        end
        if type(opts) ~= "table" then
            return false, "opts is not a table"
        end
        if opts.caller ~= nil and type(opts.caller) ~= "string" then
            return false, "caller is not a string"
        end
        if opts.status ~= nil and type(opts.status) ~= "string" then
            return false, "status is not a string"
        end
        if opts.state ~= nil and opts.state ~= "ringing" and opts.state ~= "connected" then
            return false, "state must be ringing or connected"
        end
        local icon_src = if opts.icon_path ~= nil then opts.icon_path
            elseif opts.icon_key ~= nil then opts.icon_key
            else opts.icon
        local icon_key, icon_err = picture_key(g, icon_src)
        if icon_err ~= nil then
            return false, icon_err
        end
        local bg_key, bg_err = picture_key(g, opts.background)
        if bg_err ~= nil then
            return false, bg_err
        end
        local ok, err = call(g.phone.call_update, id, opts.caller, opts.status, icon_key, bg_key, opts.state)
        if ok ~= true then
            return false, err or "the native bridge refused the call update"
        end
        return true, nil
    end

    function provider.phone_call_end(id: number?): (boolean, string?)
        if not call_screen_present then
            return false, "native phone call screen is unavailable"
        end
        if id ~= nil and type(id) ~= "number" then
            return false, "id is not a number"
        end
        local ok, err = call(g.phone.call_end, id)
        if ok == true or err == "not_found" then
            if id == nil or state.active_call_id == id then
                state.active_call_id = nil
            end
        end
        if ok ~= true then
            return false, err or "the native bridge refused ending the call"
        end
        return true, nil
    end

    function provider.phone_call_state(): (any, string?)
        if not call_screen_present then
            return nil, "native phone call screen is unavailable"
        end
        local info, err = call(g.phone.call_state)
        if type(info) ~= "table" then
            return nil, err or "the native bridge returned no call state"
        end
        return info, nil
    end

    function provider.phone_open(_app: string): (boolean, string?)
        return false, "native phone apps cannot be opened; add an app entry instead"
    end

    function provider.phone_reminder(opts: any): (any, any)
        if type(opts) ~= "table" then
            return nil, "opts is not a table"
        end
        if type(opts.title) ~= "string" then
            return nil, "title is not a string"
        end
        if opts.body ~= nil and type(opts.body) ~= "string" then
            return nil, "body is not a string"
        end
        local id, err = call(g.phone.reminder_add, opts.title, opts.body)
        if id == false or id == nil then
            return false, err or "the native bridge refused the reminder"
        end
        return id, nil
    end

    function provider.phone_message(opts: any): (any, any)
        if type(opts) ~= "table" then
            return nil, "opts is not a table"
        end
        local thread = if opts.conversation ~= nil then opts.conversation else opts.sender
        if type(thread) ~= "string" then
            return nil, "message needs a conversation"
        end
        if type(opts.body) ~= "string" then
            return nil, "body is not a string"
        end
        local id, err = call(g.phone.message_send, thread, opts.body)
        if id == false or id == nil then
            return false, err or "the native bridge refused the message"
        end
        return id, nil
    end

    function provider.phone_post(opts: any): (any, any)
        if type(opts) ~= "table" then
            return nil, "opts is not a table"
        end
        if type(opts.author) ~= "string" then
            return nil, "author is not a string"
        end
        if opts.body ~= nil and type(opts.body) ~= "string" then
            return nil, "body is not a string"
        end
        local key, why = picture_key(g, opts.picture)
        if why ~= nil then
            return false, why
        end
        local id, err = call(g.phone.feed_post, opts.author, opts.body, key)
        if id == false or id == nil then
            return false, err or "the native bridge refused the post"
        end
        return id, nil
    end

    function provider.phone_wallpaper(opts: any): (boolean, string?)
        local value = if type(opts) == "table" then opts.path else opts
        local name = if type(opts) == "table" then opts.name else nil
        local key, why = picture_key(g, value, name)
        if why ~= nil then
            return false, why
        end
        if is_zero_key(key) then
            return false, "wallpaper needs a path or picture key"
        end
        local ok, err = call(g.phone.wallpaper_set, key)
        if ok == false then
            return false, err or "the native bridge refused the wallpaper"
        end
        return true, nil
    end

    -- The native picture set has no handle or remove call. The facade wants an
    -- id, so the adapter mints one; `phone.remove("picture", id)` says why it
    -- cannot be removed.
    function provider.phone_picture(opts: any): (any, any)
        if type(opts) ~= "table" then
            return nil, "opts is not a table"
        end
        local key, why = picture_key(g, opts.path)
        if why ~= nil then
            return false, why
        end
        if is_zero_key(key) then
            return false, "picture needs a path or picture key"
        end
        local ok, err = call(g.phone.picture_set, key)
        if ok == false then
            return false, err or "the native bridge refused the picture"
        end
        state.next_id += 1
        return state.next_id, nil
    end

    function provider.phone_remove(kind: string, id: number): (boolean, string?)
        if type(id) ~= "number" then
            return false, "id is not a number"
        end
        if kind == "app" then
            local ok, err = call(g.phone.app_remove, id)
            if ok == true or err == "not_found" then
                state.apps[id] = nil
            end
            if ok == false then
                return false, err or "the native bridge refused the app removal"
            end
            return true, nil
        end
        if kind == "contact" then
            if not contacts_present then
                return false, "native phone contacts are unavailable"
            end
            local ok, err = call(g.phone_contact_remove, id)
            if ok == true or err == "not_found" then
                state.contacts[id] = nil
            end
            if ok ~= true then
                return false, err or "the native bridge refused the contact removal"
            end
            return true, nil
        end
        return false, string.format("native phone %s removal is not supported", tostring(kind))
    end

    function provider.pause_row(opts: any): (any, any)
        if type(opts) ~= "table" then
            return nil, "opts is not a table"
        end
        if type(opts.text) ~= "string" then
            return nil, "text is not a string"
        end
        if opts.enabled == false then
            return false, "native pause rows cannot be disabled"
        end
        if opts.on_select ~= nil then
            -- The native row opens an alert page; it has no selection callback.
            return false, "native pause rows do not report selection"
        end
        local id, err = call(g.pause.row_add, opts.text)
        if id == false or id == nil then
            return false, err or "the native bridge refused the pause row"
        end
        state.pause_rows[id] = true
        return id, nil
    end

    function provider.pause_remove(id: number): (boolean, string?)
        if type(id) ~= "number" then
            return false, "id is not a number"
        end
        local ok, err = call(g.pause.row_remove, id)
        if ok == true or err == "not_found" then
            state.pause_rows[id] = nil
        end
        if ok ~= true then
            return false, err or "the native bridge refused the row removal"
        end
        return true, nil
    end

    function provider.settings_section(opts: any): (any, any)
        if type(opts) ~= "table" then
            return nil, "opts is not a table"
        end
        if type(opts.title) ~= "string" then
            return nil, "title is not a string"
        end
        local id, err = call(g.settings.section_add, opts.title)
        if id == false or id == nil then
            return false, err or "the native bridge refused the section"
        end
        state.settings_sections[id] = true
        return id, nil
    end

    function provider.settings_row(opts: any): (any, any)
        if type(opts) ~= "table" then
            return nil, "opts is not a table"
        end
        if type(opts.section) ~= "number" then
            return nil, "section is not a section id"
        end
        if type(opts.label) ~= "string" then
            return nil, "label is not a string"
        end
        local kind = opts.kind
        if kind ~= nil and kind ~= 0 and kind ~= "bool" and kind ~= "toggle" and kind ~= "label" then
            return false, string.format("native Settings rows support bool switches only; kind %q is not supported", tostring(kind))
        end
        if opts.value ~= nil and type(opts.value) ~= "boolean" and opts.value ~= 0 and opts.value ~= 1 then
            return false, "value must be a boolean or 0/1"
        end
        if opts.on_change ~= nil and type(opts.on_change) ~= "function" then
            return false, "on_change is not a function"
        end
        local native_kind = if kind == nil or kind == "label" then nil else "bool"
        local id, err = call(g.settings.row_add, opts.section, opts.label, native_kind, opts.value, opts.on_change)
        if id == false or id == nil then
            return false, err or "the native bridge refused the Settings row"
        end
        state.settings_rows[id] = opts.section
        return id, nil
    end

    -- The facade has one settings remove; remember which native kind each id was.
    function provider.settings_remove(id: number): (boolean, string?)
        if type(id) ~= "number" then
            return false, "id is not a number"
        end
        local ok: any, err: any
        if state.settings_sections[id] then
            ok, err = call(g.settings.section_remove, id)
            if ok == true or err == "not_found" then
                state.settings_sections[id] = nil
                for row, section in pairs(state.settings_rows) do
                    if section == id then
                        state.settings_rows[row] = nil
                    end
                end
            end
        elseif state.settings_rows[id] then
            ok, err = call(g.settings.row_remove, id)
            if ok == true or err == "not_found" then
                state.settings_rows[id] = nil
            end
        else
            return false, "unknown Settings row or section id"
        end
        if ok == false then
            return false, err or "the native bridge refused the removal"
        end
        return true, nil
    end

    function provider.radio_add_station(opts: any): (any, any)
        if type(opts) ~= "table" then
            return nil, "opts is not a table"
        end
        if type(opts.name) ~= "string" then
            return nil, "name is not a string"
        end
        local key, why = picture_key(g, opts.icon)
        if why ~= nil then
            -- No picture path in this build: still add the station, without an
            -- icon, so the entry is usable.
            key = nil
        end
        local id, err = call(g.radio.station_add, opts.name, key)
        if id == false or id == nil then
            return false, err or "the native bridge refused the station"
        end
        state.stations[id] = true
        return id, nil
    end

    function provider.radio_remove_station(id: number): (boolean, string?)
        if type(id) ~= "number" then
            return false, "id is not a number"
        end
        local ok, err = call(g.radio.station_remove, id)
        if ok == true or err == "not_found" then
            state.stations[id] = nil
        end
        if ok ~= true then
            return false, err or "the native bridge refused the station removal"
        end
        return true, nil
    end

    function provider.radio_set_tile(station: number, opts: any): (boolean, string?)
        if type(station) ~= "number" then
            return false, "station is not a station id"
        end
        if type(opts) ~= "table" then
            return false, "opts is not a table"
        end
        local key, why = picture_key(g, opts.picture)
        if why ~= nil then
            return false, why
        end
        if is_zero_key(key) then
            return false, "a radio tile needs a picture"
        end
        local ok, err = call(g.radio.tile_set, station, key)
        if ok == false then
            return false, err or "the native bridge refused the radio tile"
        end
        return true, nil
    end

    if fn(g, "text_key") and fn(g, "text_key_release") then
        function provider.text_key(text: string): (any, any)
            if state_for(g) ~= state then
                return false, "game ui bridge changed"
            end
            if type(text) ~= "string" then
                return false, "text is not a string"
            end
            local hash, err = call(g.text_key, text)
            if hash == false or hash == nil then
                return false, err or "the native bridge refused the text key"
            end
            if type(hash) ~= "number" or hash == 0 then
                return false, "the native bridge returned no text key"
            end
            return hash, nil
        end

        function provider.text_key_release(hash: number): (boolean, string?)
            if state_for(g) ~= state then
                return false, "game ui bridge changed"
            end
            local ok, err = call(g.text_key_release, hash)
            if ok ~= true then
                return false, err or "the native bridge refused the text key release"
            end
            return true, nil
        end
    end

    if fn(g.map, "style_add") and fn(g.map, "style_remove") then
        function provider.map_style_add(name: string, opts: any): (any, any)
            if state_for(g) ~= state then
                return false, "game ui bridge changed"
            end
            local style, err = call(g.map.style_add, name, opts)
            if style == false or style == nil then
                return false, err or "the native bridge refused the map style"
            end
            return style, nil
        end

        function provider.map_style_remove(style: number): (boolean, string?)
            if state_for(g) ~= state then
                return false, "game ui bridge changed"
            end
            local ok, err = call(g.map.style_remove, style)
            if ok ~= true then
                return false, err or "the native bridge refused the map style removal"
            end
            return true, nil
        end
    end

    if fn(g.map, "sprite_add") and fn(g.map, "sprite_remove") then
        function provider.map_sprite_add(name: string, opts: any): (any, any)
            if state_for(g) ~= state then
                return false, "game ui bridge changed"
            end
            local sprite, err = call(g.map.sprite_add, name, opts)
            if sprite == false or sprite == nil then
                return false, err or "the native bridge refused the map sprite"
            end
            return sprite, nil
        end

        function provider.map_sprite_remove(sprite: number): (boolean, string?)
            if state_for(g) ~= state then
                return false, "game ui bridge changed"
            end
            local ok, err = call(g.map.sprite_remove, sprite)
            if ok ~= true then
                return false, err or "the native bridge refused the map sprite removal"
            end
            return true, nil
        end

        if fn(g.map, "sprite_swap") then
            function provider.map_sprite_swap(stock: any, sprite: number): (boolean, string?)
                if state_for(g) ~= state then
                    return false, "game ui bridge changed"
                end
                local ok, err = call(g.map.sprite_swap, stock, sprite)
                if ok ~= true then
                    return false, err or "the native bridge refused the map sprite swap"
                end
                return true, nil
            end
        end
    end

    if fn(g.map, "row_add") and fn(g.map, "row_remove") then
        function provider.map_row_add(name: string, opts: any): (any, any)
            if state_for(g) ~= state then
                return false, "game ui bridge changed"
            end
            local id, err = call(g.map.row_add, name, opts)
            if id == false or id == nil then
                return false, err or "the native bridge refused the map row"
            end
            return id, nil
        end

        function provider.map_row_remove(id: number): (boolean, string?)
            if state_for(g) ~= state then
                return false, "game ui bridge changed"
            end
            local ok, err = call(g.map.row_remove, id)
            if ok ~= true then
                return false, err or "the native bridge refused the map row removal"
            end
            return true, nil
        end
    end

    -- Surface truth from the native status line, so the facade does not claim a
    -- surface the native bridge still refuses. The status format is the core's
    -- own; only the tokens below are read.
    function provider.capabilities(): any
        local status = call(g.status)
        if type(status) ~= "string" then
            return {
                phone_app_events = false,
                phone_contacts = false,
                phone_call = false,
                map_sprites = false,
                map_sprite_swaps = false,
                map_rows = false,
            }
        end
        local function has(token: string): boolean
            return string.find(status, token, 1, true) ~= nil
        end
        local c: any = {}
        c.phone_app_events = if phone_app_events_ready(status) then "native" else false
        c.phone_contacts = if contacts_present and has("phone_contacts=ready") then "native" else false
        c.phone_call = if call_screen_present and has("phone_call_screen=ready") then "native" else false
        if has("hud=ready") then
            c.notice = "native"
            c.notice_kinds = "native"
            c.hud = "native"
        end
        if has("groups=prompts") then
            c.group = "native"
        end
        if has("pages=ready") or has("pages=symbols_ok") then
            c.page = "native"
        end
        if fn(g, "text_key") and fn(g, "text_key_release") and has("text=ready") then
            c.text_keys = "native"
        else
            c.text_keys = false
        end
        if has("radio=ready") or has("radio=symbols_ok") then
            c.radio_stations = "native"
        end
        if fn(g.map, "style_add") and fn(g.map, "style_remove") and has("map=ready") then
            c.map_styles = "native"
        else
            c.map_styles = false
        end
        if fn(g.map, "sprite_add") and fn(g.map, "sprite_remove") and has("map_sprites=ready") then
            c.map_sprites = "native"
        else
            c.map_sprites = false
        end
        c.map_sprite_swaps = if c.map_sprites and fn(g.map, "sprite_swap") then "native" else false
        if fn(g.map, "row_add") and fn(g.map, "row_remove") and has("map_rows=ready") then
            c.map_rows = "native"
        else
            c.map_rows = false
        end
        if has("phone=not_supported") then
            c.phone = false
            c.phone_apps = false
            c.phone_reminders = false
            c.phone_messages = false
            c.phone_feed = false
            c.phone_wallpaper = false
            c.phone_pictures = false
            c.phone_call = false
        end
        if has("pause/settings=not_supported") or has("pause=not_supported") then
            c.pause = false
            c.pause_rows = false
        end
        if has("pause/settings=not_supported") or has("settings=not_supported") then
            c.settings = false
            c.settings_rows = false
        end
        return c
    end

    return provider
end

-- Builds a facade provider from a native `vise.gameui` table, or nil when the
-- bridge is unavailable or does not match the table this adapter maps.
function M.provider_from(g: any): any
    if type(g) ~= "table" then
        return nil
    end
    if type(g.available) ~= "function" then
        return nil
    end
    local ok, available = pcall(g.available)
    if not ok or available ~= true then
        return nil
    end
    if not ready(g) then
        return nil
    end
    return build(g)
end

return M
