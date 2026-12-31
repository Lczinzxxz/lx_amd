--!strict
-- VISE UI kit: the game's own in-world pieces (`scripts/lib/ui_kit_world.luau`)
--
-- Notices, the alert band and the list menu are the game's own, shown with
-- VISE's game UI (vise.gameui, docs/ui/radio.md) and the list-menu natives
-- (list_menu_helpers): the kit draws none of them, so they look and sound as
-- the game's. Without the game (no bridge, no natives) each says why.
--
--   UI.notify(text, { title?, kind?, picture?, seconds? }) -> id | false, why
--       kind: "tip" (one line, the default), "card" (the default with a
--       title: title + line + picture?), "toast", "banner", "big".
--   UI.band{ title, body, answers?, seconds?, on_answer? } -> id | false, why
--       the game's band across the screen; answers (up to 4) become its
--       prompts, on_answer(i, text) once one is picked.
--   UI.list{ rows, on_select, on_back?, highlight?, stay_open? } -> handle | false, why
--       the game's list menu (rows: words, { text, enabled = false }); one at a
--       time; handle:close(), handle:set_enabled(row, on).

local World = {}
World.hooks = nil :: any -- UI.hooks: notice / hud_poll stand in for the game's (tests)

local function gameui(): any
    return if vise ~= nil then (vise :: any).gameui else nil
end

local function call(name: string, ...: any): (any, any)
    local hook = World.hooks and World.hooks[name]
    if hook ~= nil then
        return hook(...)
    end
    local g = gameui()
    if g == nil or g[name] == nil then
        return false, "game ui bridge unavailable"
    end
    local ok, a, b = pcall(g[name], ...)
    if not ok then
        return false, tostring(a)
    end
    return a, b
end

local said: { [string]: boolean } = {}
local function report(why: any)
    local s = tostring(why)
    if not said[s] and vise and vise.log then
        said[s] = true
        vise.log("ui_kit: the game's notice refused: " .. s)
    end
end

function World.notify(text: string, opts: { [string]: any }?): (any, any)
    local o = opts or {}
    local kind = o.kind or (if o.title ~= nil then "card" else "tip")
    local id, why = call("notice", kind, tostring(o.title or ""), tostring(text), o.picture, o.seconds)
    if not id then
        report(why)
    end
    return id, why
end

local bands: { { id: any, fn: (number, string?) -> (), answers: { string } } } = {}

function World.band(o: { [string]: any }): (any, any)
    local answers = o.answers or {}
    assert(#answers <= 4, "the game's band has up to four answers")
    local id, why = call("notice", "choice", tostring(o.title or ""), tostring(o.body or ""), nil, o.seconds,
        if #answers > 0 then answers else nil)
    if not id then
        report(why)
    elseif o.on_answer ~= nil and #answers > 0 then
        table.insert(bands, { id = id, fn = o.on_answer, answers = answers })
    end
    return id, why
end

local list: { [string]: any }? = nil
local list_token: { [string]: any }? = nil -- which World.list opening shows now
local menu: any = nil

local function natives(): boolean
    local n = vise and (vise :: any).native
    return n ~= nil and n.available ~= nil and n.available() == true
end

function World.list(o: { [string]: any }): (any, any)
    if not natives() then
        return false, "the game's list menu needs the game's natives"
    end
    if menu == nil then
        local ok, m = pcall(require, "list_menu_helpers")
        if not ok then
            return false, tostring(m)
        end
        menu = m
    end
    local ok, why = menu.open(o.rows or {}, { highlight = o.highlight, stay_open = o.stay_open })
    if not ok then
        return false, why
    end
    -- One list shows at a time: a handle acts only while its own opening shows,
    -- so a stale one can't close or change a newer list.
    local token = {}
    list, list_token = o, token
    return {
        close = function()
            if list_token ~= token then
                return
            end
            menu.close()
            list, list_token = nil, nil
        end,
        set_enabled = function(_self: any, row: number, on: boolean)
            if list_token ~= token then
                return false
            end
            return menu.set_enabled(row, on)
        end,
    }
end

local function fire(fn: any, ...: any)
    if fn ~= nil then
        local ok, err = pcall(fn, ...)
        if not ok and vise and vise.log then
            vise.log("ui_kit: list/band callback failed: " .. tostring(err))
        end
    end
end

-- Every tick (UI.tick calls it): the list menu's buttons, the bands' answers.
function World.tick()
    if menu ~= nil then
        local event, row = menu.update()
        local o = list
        if o ~= nil and event == "picked" then
            if not o.stay_open then
                list, list_token = nil, nil
            end
            fire(o.on_select, row, (o.rows or {})[row or 0])
        elseif o ~= nil and event == "back" then
            list, list_token = nil, nil
            fire(o.on_back)
        elseif o ~= nil and event == "blocked" then
            fire(o.on_blocked, row)
        end
    end
    for i = #bands, 1, -1 do
        local b = bands[i]
        local got = call("hud_poll", b.id)
        if got == false then
            table.remove(bands, i)
        elseif type(got) == "number" and got > 0 then
            table.remove(bands, i)
            fire(b.fn, got, b.answers[got])
        end
    end
end

return World
