--!strict
-- VISE UI kit (`scripts/lib/ui_kit.luau`)
--
-- Custom menus and screens in the game's own look, drawn by the game itself
-- (its script sprite call) with the game's fonts and images when the player
-- built them from their install, and the game's own notices, band and list
-- menu where VISE shows them. Controller and keyboard both work.
--
--   local UI = require("ui_kit")
--   local menu = UI.menu("Hello", {
--       UI.action("Say hello", function() UI.notify("Hello there") end),
--       UI.toggle("Night mode", false, function(on) vise.log(tostring(on)) end),
--   })
--   UI.open_with(menu, { key = "F5", pad = { "LB", "DPAD_RIGHT" } })
--   vise.on_tick(UI.tick)
--
-- Everything else:
--   UI.action / UI.toggle / UI.slider / UI.choice / UI.submenu / UI.header / UI.info  rows
--   UI.pause{ rows, title?, ... }    the game's pause screens (see ui_kit_pause)
--   UI.menu(title, rows, opts)       a pause sub-page with a title
--   UI.page{ title, tabs, ... }      the purple pages and the map section (see ui_kit_page)
--   UI.alert{ title, body, hints?, background?, on_close? }  the full-screen alert
--   UI.confirm(title, body, fn(yes)) and UI.choose(title, body, options, fn(i, text))  as alerts
--   UI.notify(text, opts)            the game's notices (see ui_kit_world)
--   UI.band{ title, body, ... }      the game's band across the screen
--   UI.list{ rows, on_select, ... }  the game's list menu
--   UI.hud(fn(dt))                   draw something every tick (returns a handle; :remove())
--   UI.text / UI.image / UI.hints / UI.anchor   pieces for your own layouts
--   UI.draw, UI.input, UI.parts, UI.look   the layers below, for anything else
-- Call UI.tick once per vise.on_tick (pass it straight in, or call it in yours).

local Alert = require("ui_kit_alert")
local Draw = require("ui_kit_draw")
local Input = require("ui_kit_input")
local Look = require("ui_kit_look")
local Page = require("ui_kit_page")
local Parts = require("ui_kit_parts")
local Pause = require("ui_kit_pause")
local World = require("ui_kit_world")

local UI = {}
UI.draw = Draw

function UI.phone_surface(on: boolean)
    Draw.phone_mode(on)
end
UI.input = Input
UI.parts = Parts
UI.look = Look
UI.version = "0.2"

local stack: { any } = {}
local huds: { { fn: (number) -> (), on: boolean } } = {}
local bindings: { { [string]: any } } = {}
local hooks = {
    screen = nil :: (() -> (number, number))?,
    world_to_screen = nil :: ((number, number, number) -> (number?, number?))?,
    entity_pos = nil :: ((any) -> (number?, number?, number?))?,
    player_pos = nil :: (() -> (number?, number?, number?))?,
    -- stand-ins for vise.gameui's notice / hud_poll (tests, other bridges)
    notice = nil :: ((...any) -> (any, any))?,
    hud_poll = nil :: ((any) -> (any, any))?,
    -- the game's pause look over the world (true when it played) and the menu
    -- sounds ("nav", "select", "back", "tab"); ui_kit_game sets what the game has
    blur = nil :: ((boolean) -> boolean)?,
    -- another kit took the controls and keeps the pause look: this one must not
    -- stop it later (when it unloads)
    blur_handoff = nil :: (() -> ())?,
    sound = nil :: ((string) -> ())?,
}
UI.hooks = hooks
World.hooks = hooks

local function log_error(where: string, err: any)
    if vise and vise.log then
        vise.log("ui_kit: " .. where .. " failed: " .. tostring(err))
    end
end

-- Focus stack ---------------------------------------------------------------

-- Every script has its own copy of the kit. When one opens a menu it says so
-- on the event bus, and the kit in every other script closes what it has open
-- on its next tick: the newest menu has the controls, as in the game.
local FOCUS_EVENT = "vise.ui_kit.focus"
local owner_token = {}
local OWNER = tostring(owner_token)
local yield_focus = false
-- The pause look is one effect for the whole game: the kit that has just taken
-- the controls sets it as it wants it; one giving them away leaves it alone.
local blur_fresh, blur_handed_off = false, false

local function announce_focus()
    if vise and vise.events and vise.events.emit then
        local ok, err = pcall(vise.events.emit, FOCUS_EVENT, { owner = OWNER })
        if not ok then
            vise.log("ui_kit: focus event failed: " .. tostring(err))
        end
    end
end

if vise and vise.events and vise.events.on then
    pcall(vise.events.on, FOCUS_EVENT, function(p: any)
        if type(p) == "table" and p.owner ~= OWNER then
            yield_focus = true
        end
    end)
end

local closing_all = false -- set by UI.close_all below

function UI.focus(f: any)
    -- a screen that opens (over another too) must not see the press, or a held
    -- direction's repeats, that opened it
    Input.settle()
    if #stack == 0 then
        yield_focus = false -- this one is the newest now
        blur_fresh = true
        -- a screen reopened from an on_close closes with the rest: announcing
        -- it would shut the menu of the script we are giving the controls to
        if not closing_all then
            announce_focus()
        end
    end
    for i, g in ipairs(stack) do
        if g == f then
            table.remove(stack, i)
            break
        end
    end
    table.insert(stack, f)
    if f._opened then
        f:_opened()
    end
end

local on_all_closed: (() -> ())? = nil -- set by the Mods list below

function UI.unfocus(f: any)
    for i, g in ipairs(stack) do
        if g == f then
            table.remove(stack, i)
            if f._closed then
                f:_closed()
            end
            if #stack == 0 and on_all_closed ~= nil then
                on_all_closed()
            end
            return
        end
    end
end

-- Swaps one open UI for another in place (a menu and its submenu).
function UI.replace(old: any, new: any)
    for i, g in ipairs(stack) do
        if g == old then
            -- as UI.focus: the new screen must not see the press, or a held
            -- direction's repeats, that opened it
            Input.settle()
            stack[i] = new
            if new._opened then
                new:_opened()
            end
            old.is_open = false
            return
        end
    end
    UI.focus(new)
end

-- True while any menu, page or alert has the controls.
function UI.busy(): boolean
    return #stack > 0
end

-- The world beside a pause screen: blurred by the game's own pause look, or
-- dimmed when the game could not play it.
local blur_on, blur_failed = false, false
local function update_blur()
    local want = false
    for _, f in ipairs(stack) do
        if f.blur == true then
            want = true
            break
        end
    end
    if want == blur_on and not blur_fresh then
        return
    end
    blur_on = want
    blur_failed = false
    blur_fresh = false
    if not want and blur_handed_off then
        blur_handed_off = false
        if hooks.blur_handoff ~= nil then
            pcall(hooks.blur_handoff)
        end
        return
    end
    if hooks.blur ~= nil then
        local ok, played = pcall(hooks.blur, want)
        blur_failed = want and not (ok and played == true)
    else
        blur_failed = want -- nothing can blur: dim the world instead
    end
end

function UI.world_dim(): boolean
    return blur_on and blur_failed
end

local SOUNDS = { { "up", "nav" }, { "down", "nav" }, { "left", "nav" }, { "right", "nav" },
    { "accept", "select" }, { "back", "back" }, { "tab_left", "tab" }, { "tab_right", "tab" } }
local function play_sounds()
    if hooks.sound == nil then
        return
    end
    for _, s in ipairs(SOUNDS) do
        if Input.pressed(s[1]) then
            pcall(hooks.sound, s[2])
            return
        end
    end
end

-- Closes everything that is open.

function UI.close_all()
    closing_all = true
    while #stack > 0 do
        UI.unfocus(stack[#stack])
    end
    closing_all = false
end

Pause.kit = UI
Page.kit = UI
Alert.kit = UI

-- Rows -----------------------------------------------------------------------

function UI.toggle(label: string, value: boolean?, on_change: ((boolean) -> ())?, opts: { [string]: any }?): { [string]: any }
    local r: { [string]: any } = table.clone(opts or {})
    r.kind, r.label, r.value, r.on_change = "toggle", label, value == true, on_change
    return r
end

-- UI.slider("Volume", { min = 0, max = 10, step = 1, value = 5, format = "%d" }, fn)
function UI.slider(label: string, o: { [string]: any }?, on_change: ((number) -> ())?): { [string]: any }
    local r: { [string]: any } = table.clone(o or {})
    r.kind, r.label, r.on_change = "slider", label, on_change or r.on_change
    return r
end

function UI.choice(label: string, options: { string }, index: number?, on_change: ((string, number) -> ())?, opts: { [string]: any }?): { [string]: any }
    local r: { [string]: any } = table.clone(opts or {})
    r.kind, r.label, r.options, r.index, r.on_change = "choice", label, options, index or 1, on_change
    return r
end

function UI.submenu(label: string, menu: any, opts: { [string]: any }?): { [string]: any }
    local r: { [string]: any } = table.clone(opts or {})
    r.kind, r.label, r.menu = "submenu", label, menu
    return r
end

function UI.header(label: string): { [string]: any }
    return { kind = "header", label = label }
end

function UI.info(label: string, text: string?, opts: { [string]: any }?): { [string]: any }
    local r: { [string]: any } = table.clone(opts or {})
    r.kind, r.label, r.text = "info", label, text
    return r
end

function UI.action(label: string, fn: ((any, any) -> ())?, opts: { [string]: any }?): { [string]: any }
    local r: { [string]: any } = table.clone(opts or {})
    r.kind, r.label, r.on_select = "action", label, fn
    return r
end

-- Screens -----------------------------------------------------------------------

-- The game's pause screens: UI.pause{ rows, title?, footer?, hints?, save? }
-- (no title: the home, with the VI logo). See ui_kit_pause.
function UI.pause(o: { [string]: any }): any
    local m = Pause.new(o)
    m.kit = UI
    return m
end

-- A pause sub-page with a title: UI.menu(title, rows, opts) = UI.pause{ title = title, rows = rows, ... }.
function UI.menu(title: string, rows: { any }?, opts: { [string]: any }?): any
    local o: { [string]: any } = table.clone(opts or {})
    o.title, o.rows = title, rows or {}
    return UI.pause(o)
end

-- The game's purple page (Settings, Help): UI.page{ title, tabs = { { name,
-- rows } }, hints?, save?, list_w?, detail_x? }. LB / RB (Q / E) change tab;
-- a row's detail = { title?, icon?, body?, box? } fills the right side.
-- bar = "top": the map section (tabs of cards, a sheet or a log). See ui_kit_page.
function UI.page(o: { [string]: any }): any
    return Page.new(o)
end

-- The dark box under a row's detail (as Settings > Account's QR code box):
-- UI.info_box{ image? (a picture path or kit image name), text, link? }.
function UI.info_box(o: { [string]: any }): { [string]: any }
    return { image = o.image, text = o.text, link = o.link }
end

-- The game's full-screen alert, open at once: UI.alert{ title, body, hints?,
-- background?, on_close? }. See ui_kit_alert.
function UI.alert(o: { [string]: any }): any
    local a = Alert.new(o)
    a.kit = UI
    UI.focus(a)
    return a
end

-- An alert asking yes or no: A says yes, B no (fn(false) too when something
-- else closes it). opts: options = { yes word, no word }, background.
function UI.confirm(title: string, body: string, fn: (boolean) -> (), opts: { [string]: any }?): any
    local o = opts or {}
    local words = o.options or { "Yes", "No" }
    return UI.alert({
        title = title, body = body, background = o.background,
        hints = { { "A", words[1] or "Yes" }, { "B", words[2] or "No" } },
        on_close = function(action: string?)
            fn(action == "accept")
        end,
    })
end

-- An alert with up to three answers on the game's buttons (A, X, Y) and B to
-- go back: fn(i, text), or fn(nil, nil) for B. opts: back (its word), background.
local CHOOSE = { "A", "X", "Y" }
local CHOSEN = { accept = 1, alt = 2, extra = 3 }
function UI.choose(title: string, body: string, options: { string }, fn: (number?, string?) -> (), opts: { [string]: any }?): any
    assert(#options >= 1 and #options <= #CHOOSE, "UI.choose takes one to three options (the game's A, X, Y); use UI.list or a page for more")
    local o = opts or {}
    local hints = {}
    for i, text in ipairs(options) do
        table.insert(hints, { CHOOSE[i], text })
    end
    table.insert(hints, { "B", o.back or "Back" })
    return UI.alert({
        title = title, body = body, background = o.background, hints = hints,
        on_close = function(action: string?)
            local i = if action ~= nil then CHOSEN[action] else nil
            fn(i, if i ~= nil then options[i] else nil)
        end,
    })
end

-- Opens or closes `target` (menu or page) when the key or the pad combo is pressed,
-- or calls it when it is a function (to open the game's own list, say).
-- opts: key ("F5"), pad ({ "LB", "DPAD_RIGHT" }: all held, the last one pressed).
function UI.open_with(target: any, opts: { [string]: any })
    table.insert(bindings, { target = target, key = opts.key, pad = opts.pad, id = "bind" .. tostring(#bindings + 1) })
end

function UI.is_open(target: any): boolean
    for _, g in ipairs(stack) do
        if g == target then
            return true
        end
    end
    -- a submenu of it may be open in its place
    for _, g in ipairs(stack) do
        local p = g.parent
        while p ~= nil do
            if p == target then
                return true
            end
            p = p.parent
        end
    end
    return false
end

function UI.toggle_open(target: any)
    if UI.is_open(target) then
        for i = #stack, 1, -1 do
            local g = stack[i]
            local p = g
            while p ~= nil and p ~= target do
                p = p.parent
            end
            if p == target then
                UI.unfocus(g)
            end
        end
    else
        UI.focus(target)
    end
end

-- The game's own pieces (ui_kit_world) -------------------------------------------

UI.notify = World.notify
UI.band = World.band
UI.list = World.list

-- HUD pieces --------------------------------------------------------------------

-- Calls fn(dt) every tick to draw something always on screen. Returns a handle
-- with :remove(), :show(), :hide().
function UI.hud(fn: (number) -> ()): any
    local h = { fn = fn, on = true }
    function h.remove(self_: any)
        local i = table.find(huds, self_)
        if i then
            table.remove(huds, i)
        end
    end
    function h.show(self_: any)
        self_.on = true
    end
    function h.hide(self_: any)
        self_.on = false
    end
    table.insert(huds, h)
    return h
end

-- Pieces for your own layouts ----------------------------------------------------

-- Text in the game's faces: opts as Draw.text (size, face "plain" / "bold" /
-- "condensed" / "heavy", color, align, capline, tracking, max_width, wrap).
function UI.text(text: string, x: number, y: number, opts: { [string]: any }?): (number, number)
    local o = table.clone(opts or {})
    o.size = o.size or Draw.cap_size(Look.pause.text_cap, o.face or "plain")
    o.color = o.color or Look.colors.text
    return Draw.text(text, x, y, o)
end

-- Registers non-Latin text (Chinese, Japanese, Korean, Cyrillic, etc.) for
-- ui_kit's supplemental Unicode glyph atlas; UI.text_ready checks readiness.
UI.need_text = Draw.need_text
UI.text_ready = Draw.text_ready

function UI.image(path: string, x: number, y: number, w: number, h: number, color: { number }?)
    local p = Draw.picture(path)
    if p ~= nil then
        Draw.image(p, x, y, w, h, color)
    end
end

-- The game's button hints: { { action or button, label, disabled? } }, the last
-- one ending at right_x (default: the screens' bottom right). Returns the left edge.
function UI.hints(list: { { any } }, right_x: number?, cap_top: number?): number
    return Parts.hints(list, right_x, cap_top)
end

-- The top-left corner for a box of w x h at a screen anchor: "top_left",
-- "top", "top_right", "left", "center", "right", "bottom_left", "bottom",
-- "bottom_right", `margin` units in from the edges.
function UI.anchor(where: string, w: number, h: number, margin: number?): (number, number)
    local m = margin or Look.hud.anchor_margin
    local sw, sh = Draw.width(), Draw.height()
    local x = if string.find(where, "left") then m elseif string.find(where, "right") then sw - m - w else (sw - w) / 2
    local y = if string.find(where, "top") then m elseif string.find(where, "bottom") then sh - m - h else (sh - h) / 2
    return x, y
end

-- Layout density: "normal" (1:1 game-measured spacing), "compact" (denser
-- rows, buttons and HUD spacing for 1440p/4K), or "auto" (switches to
-- "compact" automatically when physical screen height >= threshold_h, default 1440).
local density_mode = "normal"
local auto_compact_height = Look.AUTO_COMPACT_HEIGHT

local function sync_density(): string
    if density_mode == "auto" then
        local sh = Draw.state.screen_h or 1080
        return Look.set_density(if sh >= auto_compact_height then "compact" else "normal")
    end
    return Look.set_density(density_mode)
end

function UI.set_density(mode: string, threshold_h: number?): string
    if mode == "compact" or mode == "auto" or mode == "normal" then
        density_mode = mode
    else
        density_mode = "normal"
    end
    if type(threshold_h) == "number" and threshold_h > 0 then
        auto_compact_height = threshold_h
    end
    return sync_density()
end

function UI.density(): string
    return Look.density()
end

function UI.density_mode(): string
    return density_mode
end

function UI.width(): number
    return Draw.width()
end

function UI.height(): number
    return Draw.height()
end

-- The tick ------------------------------------------------------------------------

local last_screen = 0
local game: any = nil
local game_tried = false
local blocking = false

-- Hooks the game's controls, screen and world-to-screen in (ui_kit_game), once
-- the natives are there. Called by UI.tick; a test or a host without the game
-- never calls it.
local function hook_game()
    if game_tried or not (vise and vise.native and vise.native.available and vise.native.available()) then
        return
    end
    game_tried = true
    local ok, g = pcall(require, "ui_kit_game")
    if ok and type(g) == "table" then
        game = g
        g.install(UI)
    else
        log_error("ui_kit_game", g)
    end
end

local function any_menu_button_held(): boolean
    for _, a in ipairs({ "accept", "back", "alt", "extra", "up", "down", "left", "right", "tab_left", "tab_right" }) do
        if Input.held(a) then
            return true
        end
    end
    return false
end

function UI.tick(dt: number?)
    local d = math.clamp(dt or (1 / 30), 0, 0.25)
    hook_game()
    if game ~= nil then
        game.next_tick()
    end
    if hooks.screen ~= nil then
        last_screen -= d
        if last_screen <= 0 then
            last_screen = 2
            local ok, w, h = pcall(hooks.screen)
            if ok and type(w) == "number" and type(h) == "number" then
                Draw.set_screen(w, h)
            end
        end
    end
    if density_mode == "auto" then
        sync_density()
    end
    Draw.begin_frame(d)
    if yield_focus then
        yield_focus = false
        if #stack > 0 then
            blur_handed_off = true
            UI.close_all()
        end
    end
    -- Menu buttons are read while something has the controls, and until they
    -- are let go after it closes (so the closing press doesn't reach the game).
    if #stack > 0 or blocking then
        Input.poll(d)
    end
    for _, b in ipairs(bindings) do
        if Input.combo(b.id, b.key, b.pad) then
            if type(b.target) == "function" then
                local ok, err = pcall(b.target)
                if not ok then
                    vise.log("ui_kit: a key's function failed: " .. tostring(err))
                end
            else
                UI.toggle_open(b.target)
            end
        end
    end
    local ok_world, err_world = pcall(World.tick)
    if not ok_world then
        log_error("world", err_world)
    end
    -- By index, without a copy each frame: a HUD may remove itself (or another) while
    -- it draws, and the one that moves into its place still draws this frame.
    local i = 1
    while i <= #huds do
        local h = huds[i]
        if h.on then
            local ok, err = pcall(h.fn, d)
            if not ok then
                log_error("hud", err)
                h.on = false
            end
        end
        if huds[i] == h then
            i += 1
        end
    end
    local top = stack[#stack]
    if top ~= nil or blocking then
        Input.block_game()
    end
    if top ~= nil then
        play_sounds()
        local ok, keep = pcall(top.update, top, d)
        if not ok then
            log_error("update", keep)
            keep = false
        end
        if not keep then
            UI.unfocus(top)
        end
    end
    blocking = #stack > 0 or (blocking and any_menu_button_held())
    update_blur()
    for i, f in ipairs(stack) do
        -- only the one on top shows its button hints (and spends sprites on them)
        local ok, err = pcall(f.draw, f, i == #stack)
        if not ok then
            log_error("draw", err)
        end
        Draw.set_alpha(1)
        Draw.clip(nil)
    end
    Draw.end_frame()
end

-- One Mods menu for every mod -----------------------------------------------------
-- UI.register(name, screen or function, { desc? }) lists this mod on a Mods page
-- shared by every script that uses the kit (F7 or LB + RB opens it). The kits
-- tell each other their lists on an event; the one whose id sorts first shows
-- the page, and picking another script's row asks that script to open it.
-- Each script starts with the same [luau] mods_key from vise.ini (F7 by default).
-- If overriding UI.mods_key or UI.mods_pad, set the same values in every
-- script before its first UI.register. Only the host handles the shortcut.

local MODS_EVENT = "vise.ui_kit.mods"
local mods_key = vise and vise.input and vise.input.mods_key
UI.mods_key, UI.mods_pad = (mods_key and mods_key()) or "F7", { "LB", "RB" }
local own_mods: { [string]: { target: any, desc: string? } } = {}
local all_mods: { [string]: { owner: string, name: string, desc: string? } } = {}
local mods_bound = false
local from_list = false

local function mods_emit(p: { [string]: any })
    if vise and vise.events and vise.events.emit then
        local ok, err = pcall(vise.events.emit, MODS_EVENT, p)
        if not ok then
            vise.log("ui_kit: mods event failed: " .. tostring(err))
        end
    end
end

local function sorted_mods(): { { owner: string, name: string, desc: string? } }
    local list = {}
    for _, m in pairs(all_mods) do
        table.insert(list, m)
    end
    table.sort(list, function(a, b)
        if a.name == b.name then
            return a.owner < b.owner
        end
        return a.name < b.name
    end)
    return list
end

local function hosting(): boolean
    local first: string? = nil
    for _, m in pairs(all_mods) do
        if first == nil or m.owner < first then
            first = m.owner
        end
    end
    return first == OWNER
end

local function open_own(name: string)
    local m = own_mods[name]
    if m == nil then
        return
    end
    local t = m.target
    if type(t) == "function" then
        local ok, err = pcall(t)
        if not ok then
            vise.log("ui_kit: a mod's function failed: " .. tostring(err))
        end
    elseif type(t) == "table" then
        if t.open ~= nil then
            t:open()
        else
            UI.focus(t)
        end
    end
end

-- The names on the Mods page, sorted.
function UI.mods(): { string }
    local names = {}
    for _, m in ipairs(sorted_mods()) do
        table.insert(names, m.name)
    end
    return names
end

-- Opens the Mods page here (the key opens it in the script that hosts it).
function UI.open_mods(): any
    local rows = {}
    for _, m in ipairs(sorted_mods()) do
        table.insert(rows, UI.action(m.name, function()
            if m.owner == OWNER then
                open_own(m.name)
            else
                mods_emit({ kind = "open", owner = m.owner, name = m.name })
            end
        end, { desc = m.desc or "" }))
    end
    local page = UI.page({ title = "Mods", tabs = { { name = "Installed", rows = rows } } })
    page:open()
    return page
end

function UI.register(name: string, target: any, opts: { [string]: any }?)
    local desc = (opts or {}).desc
    own_mods[name] = { target = target, desc = desc }
    all_mods[OWNER .. "|" .. name] = { owner = OWNER, name = name, desc = desc }
    mods_emit({ kind = "add", owner = OWNER, name = name, desc = desc })
    if mods_bound then
        return
    end
    mods_bound = true
    mods_emit({ kind = "hello", owner = OWNER })
    table.insert(bindings, { id = "mods", key = UI.mods_key, pad = UI.mods_pad, target = function()
        if hosting() then
            if #stack > 0 then
                UI.close_all()
            else
                UI.open_mods()
            end
        end
    end })
    if vise.on_unload ~= nil then
        pcall(vise.on_unload, function()
            mods_emit({ kind = "bye", owner = OWNER })
        end)
    end
end

on_all_closed = function()
    if from_list and not closing_all then
        from_list = false
        mods_emit({ kind = "back", owner = OWNER })
    elseif closing_all then
        from_list = false
    end
end

if vise and vise.events and vise.events.on then
    pcall(vise.events.on, MODS_EVENT, function(p: any)
        if type(p) ~= "table" or type(p.owner) ~= "string" then
            return
        end
        if p.kind == "add" and type(p.name) == "string" then
            all_mods[p.owner .. "|" .. p.name] = { owner = p.owner, name = p.name, desc = p.desc }
        elseif p.kind == "bye" then
            for k, m in pairs(all_mods) do
                if m.owner == p.owner then
                    all_mods[k] = nil
                end
            end
        elseif p.kind == "hello" and p.owner ~= OWNER then
            for name, m in pairs(own_mods) do
                mods_emit({ kind = "add", owner = OWNER, name = name, desc = m.desc })
            end
        elseif p.kind == "open" and p.owner == OWNER and type(p.name) == "string" then
            open_own(p.name)
            from_list = #stack > 0
        elseif p.kind == "back" and p.owner ~= OWNER and #stack == 0 and hosting() then
            UI.open_mods()
        end
    end)
end

-- Ready-made HUD pieces: UI.panel, UI.bar, UI.timer, UI.objective, UI.hold.
require("ui_kit_pieces").install(UI)
-- Screens of the kit's own: UI.wheel (a quick-pick ring), UI.keyboard (text entry).
require("ui_kit_extras").install(UI)

return UI
