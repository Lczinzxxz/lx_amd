--!strict
-- VISE UI kit: pause screens (`scripts/lib/ui_kit_pause.luau`)
--
-- The game's pause menu look: a dark panel on the left with the VI logo and
-- rows with icons (the home), or a title and rows with lines under them (a
-- sub-page). Rows are plain tables:
--   { "Label", function(screen, row) ... end }        an action
--   { "Label", other_screen }                          opens a sub-page
--   { kind = "toggle", label = "God mode", value = false, on_change = fn }
--   { kind = "slider", label = "Volume", min = 0, max = 10, step = 1, value = 5 }
--   { kind = "choice", label = "Weather", options = { "Clear", "Rain" }, index = 1 }
--   { kind = "header", label = "Section" }             a section heading, not selectable
--   { kind = "info", label = "Speed", text = "88 km/h" } a line with a value
-- Every row may have: id, icon (a kit image name: menu_map, menu_game...),
-- disabled, locked, hidden, badge (text on the right), on_select.
-- The ui_kit module has short constructors (UI.action, UI.toggle...).
--
-- opts: save (toggle/slider/choice rows with an id keep their value between
-- sessions), footer (a line at the bottom), hints (extra button hints:
-- { { "alt", "Favourite" } }), on_open, on_close, on_key(screen, action, row).

local Draw = require("ui_kit_draw")
local Input = require("ui_kit_input")
local Look = require("ui_kit_look")
local Parts = require("ui_kit_parts")

local Pause = {}
Pause.__index = Pause

export type Row = { [string]: any }

local function storage_get(key: string): any
    if vise and vise.storage and vise.storage.get then
        local ok, v = pcall(vise.storage.get, key)
        if ok then
            return v
        end
    end
    return nil
end

local function storage_set(key: string, v: any)
    if vise and vise.storage and vise.storage.set then
        pcall(vise.storage.set, key, v)
    end
end

local function log_error(where: string, err: any)
    if vise and vise.log then
        vise.log("ui_kit: " .. where .. " failed: " .. tostring(err))
    end
end

-- Turns a short row table into a full one.
-- A choice row's index as a whole number from 1 to the option count: rounded down, and the first
-- option for anything that is not a number (or is NaN), so the row always shows an option.
local function choice_index(r: Row, v: any): number
    if type(v) ~= "number" or v ~= v then
        return 1
    end
    return math.clamp(math.floor(v), 1, math.max(1, #r.options))
end

function Pause.row(spec: any): Row
    if type(spec) ~= "table" then
        return { kind = "info", label = tostring(spec) }
    end
    local r: Row = {}
    for k, v in pairs(spec) do
        if type(k) ~= "number" then
            r[k] = v
        end
    end
    if r.label == nil and type(spec[1]) == "string" then
        r.label = spec[1]
    end
    local second = spec[2]
    if r.kind == nil then
        if type(second) == "function" then
            r.kind, r.on_select = "action", second
        elseif type(second) == "table" and (getmetatable(second) == Pause or type(second._opened) == "function") then
            -- a menu, or any other kit screen (a page, an alert)
            r.kind, r.menu = "submenu", second
        elseif r.menu ~= nil then
            r.kind = "submenu"
        else
            r.kind = "action"
        end
    end
    r.label = tostring(r.label or "")
    if r.kind == "choice" then
        r.options = r.options or {}
        r.index = choice_index(r, r.index)
    elseif r.kind == "slider" then
        r.min = r.min or 0
        r.max = r.max or 1
        if not (type(r.step) == "number" and r.step > 0) then
            r.step = (r.max - r.min) / 10 -- 0 for a fixed range: such a slider never moves
        end
        r.value = math.clamp(r.value or r.min, r.min, r.max)
    elseif r.kind == "toggle" then
        r.value = r.value == true
    end
    return r
end

-- Pause.new{ rows, title?, footer?, hints?, save?, on_open?, on_close?, on_key? }
-- No title: the pause home (the VI logo and rows with icons).
function Pause.new(o: { [string]: any })
    local self = setmetatable({}, Pause) :: any
    self.title = o.title
    self.blur = o.blur ~= false -- the world shows beside it: the game's pause look blurs and darkens it
    self.footer = o.footer
    self.save = o.save
    self.on_open = o.on_open
    self.on_close = o.on_close
    self.on_key = o.on_key
    self.extra_hints = o.hints
    self.rows = {}
    self.selected = 1
    self.first = 1
    self.open_t = 0
    self.is_open = false
    self.parent = nil
    self.kit = nil
    self.drawn = { logo = false, title = false, bar_y = nil :: number? }
    for _, spec in ipairs(o.rows or {}) do
        self:add(spec)
    end
    return self
end

-- The home has no title.
function Pause:is_home(): boolean
    return self.title == nil
end

local function selectable(r: Row): boolean
    return r.kind ~= "header" and r.kind ~= "info" and not r.hidden
end

local function visible(rows: { Row }): { number }
    local out = {}
    for i, r in ipairs(rows) do
        if not r.hidden then
            table.insert(out, i)
        end
    end
    return out
end

-- Where a row's value is saved: its own key, or "ui_kit:<save>:<id>".
local function store_key(menu: any, r: Row): string?
    if type(r.key) == "string" then
        return r.key
    end
    if menu.save == nil or r.id == nil then
        return nil
    end
    return "ui_kit:" .. menu.save .. ":" .. tostring(r.id)
end

function Pause:_load(r: Row)
    local key = store_key(self, r)
    if key == nil then
        return
    end
    local v = storage_get(key)
    if v == nil then
        return
    end
    if r.kind == "toggle" and type(v) == "boolean" then
        r.value = v
    elseif r.kind == "slider" and type(v) == "number" then
        r.value = math.clamp(v, r.min, r.max)
    elseif r.kind == "choice" and type(v) == "number" then
        r.index = choice_index(r, v)
    end
end

function Pause:_store(r: Row)
    local key = store_key(self, r)
    if key == nil then
        return
    end
    local v = if r.kind == "choice" then r.index else r.value
    storage_set(key, v)
end

-- Adds a row (at the end, or at position `at`) and returns it.
function Pause:add(spec: any, at: number?): Row
    local r = Pause.row(spec)
    if r.kind == "submenu" and r.menu ~= nil then
        r.menu.parent = self
    end
    self:_load(r)
    if at ~= nil then
        table.insert(self.rows, at, r)
    else
        table.insert(self.rows, r)
    end
    self:_fix_selection(1)
    return r
end

-- Replaces every row (keeps the selection on the same id when it can).
function Pause:set_rows(rows: { any })
    local keep = self.rows[self.selected]
    local keep_id = keep and keep.id
    self.rows = {}
    for _, spec in ipairs(rows) do
        self:add(spec)
    end
    self.selected = 1
    if keep_id ~= nil then
        for i, r in ipairs(self.rows) do
            if r.id == keep_id then
                self.selected = i
            end
        end
    end
    self:_fix_selection(1)
end

function Pause:clear()
    self.rows = {}
    self.selected = 1
    self.first = 1
end

-- The row with an id (or at an index).
function Pause:get(id: any): Row?
    if type(id) == "number" then
        return self.rows[id]
    end
    for _, r in ipairs(self.rows) do
        if r.id == id then
            return r
        end
    end
    return nil
end

-- The value of a toggle/slider (or the chosen option's text for a choice).
function Pause:value(id: any): any
    local r = self:get(id)
    if r == nil then
        return nil
    end
    if r.kind == "choice" then
        return r.options[r.index], r.index
    end
    return r.value
end

function Pause:set_value(id: any, v: any)
    local r = self:get(id)
    if r == nil then
        return
    end
    if r.kind == "choice" then
        if type(v) == "number" then
            r.index = choice_index(r, v)
        else
            r.index = table.find(r.options, v) or r.index
        end
    elseif r.kind == "slider" then
        r.value = math.clamp(v, r.min, r.max)
    else
        r.value = v
    end
    self:_store(r)
end

function Pause:_fix_selection(dir: number)
    local n = #self.rows
    if n == 0 then
        self.selected = 1
        return
    end
    self.selected = math.clamp(self.selected, 1, n)
    for _ = 1, n do
        if selectable(self.rows[self.selected]) then
            return
        end
        self.selected += dir
        if self.selected > n then
            self.selected = 1
        elseif self.selected < 1 then
            self.selected = n
        end
    end
end

-- The selected row.
function Pause:current(): Row?
    return self.rows[self.selected]
end

function Pause:select(i: any)
    if type(i) ~= "number" then
        for n, r in ipairs(self.rows) do
            if r.id == i then
                i = n
            end
        end
    end
    if type(i) == "number" then
        self.selected = i
        self:_fix_selection(1)
    end
end

function Pause:open()
    local kit = self.kit or Pause.kit
    if kit ~= nil then
        kit.focus(self)
    end
end

function Pause:close()
    local kit = self.kit or Pause.kit
    if kit ~= nil then
        kit.unfocus(self)
    end
end

-- Called by the kit when the menu becomes the focused UI.
function Pause:_opened()
    self.is_open = true
    self.open_t = 0
    if self.on_open then
        local ok, err = pcall(self.on_open, self)
        if not ok then
            log_error("on_open", err)
        end
    end
    -- after on_open: it may hide or show rows
    self:_fix_selection(1)
end

function Pause:_closed()
    self.is_open = false
    if self.on_close then
        local ok, err = pcall(self.on_close, self)
        if not ok then
            log_error("on_close", err)
        end
    end
end

local function call_row(menu: any, r: Row, fn: any, ...)
    if type(fn) ~= "function" then
        return
    end
    local ok, err = pcall(fn, ...)
    if not ok then
        log_error("row '" .. r.label .. "'", err)
    end
end

function Pause:_change(r: Row, dir: number)
    if r.disabled then
        return
    end
    if r.kind == "slider" then
        local step = r.step
        if not (step > 0) then
            return -- a fixed range (or no step): nothing to change, and no 0 / 0
        end
        local v = math.clamp(r.value + step * dir, r.min, r.max)
        v = math.floor((v - r.min) / step + 0.5) * step + r.min
        v = math.clamp(v, r.min, r.max)
        if v ~= r.value then
            r.value = v
            self:_store(r)
            call_row(self, r, r.on_change, v, self, r)
        end
    elseif r.kind == "choice" then
        local n = #r.options
        if n > 0 then
            r.index = (r.index - 1 + dir) % n + 1
            self:_store(r)
            call_row(self, r, r.on_change, r.options[r.index], r.index, self, r)
        end
    elseif r.kind == "toggle" then
        r.value = not r.value
        self:_store(r)
        call_row(self, r, r.on_change, r.value, self, r)
    end
end

function Pause:_activate(r: Row)
    if r.disabled or r.hidden then
        return
    end
    if r.kind == "toggle" then
        self:_change(r, 1)
    elseif r.kind == "choice" then
        self:_change(r, 1)
    elseif r.kind == "submenu" and r.menu ~= nil then
        -- a page's tab list is not on the kit's stack: its page is
        local host = self.host or self
        r.menu.parent = host
        local kit = self.kit or Pause.kit
        if kit ~= nil then
            kit.replace(host, r.menu)
        end
    end
    call_row(self, r, r.on_select, self, r)
end

function Pause:_move(dir: number)
    local n = #self.rows
    if n == 0 then
        return
    end
    local i = self.selected
    for _ = 1, n do
        i += dir
        if i > n then
            i = 1
        elseif i < 1 then
            i = n
        end
        if selectable(self.rows[i]) then
            self.selected = i
            return
        end
    end
end

-- One tick of the list's own input: up/down, left/right on values, accept and
-- the extra keys. Pages run it for their shown tab.
function Pause:update_rows()
    if Input.pressed("up") then
        self:_move(-1)
    end
    if Input.pressed("down") then
        self:_move(1)
    end
    local r = self.rows[self.selected]
    if r ~= nil then
        if Input.pressed("left") then
            self:_change(r, -1)
        end
        if Input.pressed("right") then
            if r.kind == "submenu" then
                self:_activate(r)
            elseif r.kind == "slider" or r.kind == "choice" then
                self:_change(r, 1)
            end
        end
        if Input.pressed("accept") then
            self:_activate(r)
        end
        if self.on_key ~= nil then
            for _, action in ipairs({ "alt", "extra" }) do
                if Input.pressed(action) then
                    call_row(self, r, self.on_key, self, action, r)
                end
            end
        end
    end
end

-- One tick of input. Returns false when the menu wants to close.
function Pause:update(dt: number): boolean
    self.open_t = math.min(1, self.open_t + dt / math.max(0.01, Look.motion.open_fade))
    self:update_rows()
    if Input.pressed("tab_left") then
        for _ = 1, Look.pause.max_rows(self:is_home()) do
            self:_move(-1)
        end
    end
    if Input.pressed("tab_right") then
        for _ = 1, Look.pause.max_rows(self:is_home()) do
            self:_move(1)
        end
    end
    if Input.pressed("back") then
        local kit = self.kit or Pause.kit
        if self.parent ~= nil and kit ~= nil then
            kit.replace(self, self.parent)
            return true
        end
        return false
    end
    return true
end

local function selectable_row(r: Row?): boolean
    return r ~= nil and not r.hidden and r.kind ~= "header" and r.kind ~= "info"
end

local DEFAULT_HINTS = { { "accept", "Select" }, { "back", "Back" } }

-- Draws the screen. on_top: it has the controls (only then its button hints).
function Pause:draw(on_top: boolean?)
    local P = Look.pause
    local home = self:is_home()
    Draw.set_alpha(if Look.motion.open_fade > 0 then math.min(1, 0.35 + self.open_t * 0.65) else 1)
    local kit = self.kit or Pause.kit
    if kit ~= nil and kit.world_dim ~= nil and kit.world_dim() then
        Draw.rect(0, 0, Draw.width(), Draw.height(), P.dim)
    end
    Draw.rect(0, 0, P.panel_w, Draw.height(), Look.colors.panel)
    self.drawn.logo, self.drawn.title = false, false
    if home then
        local L = P.logo
        if not Draw.icon("vi_logo", L.x, L.y, L.w, L.h) then
            Draw.text("VI", L.x + L.w * 0.08, L.y + L.h * 0.14, { size = Draw.cap_size(L.h * 0.72, "condensed"),
                face = "condensed", color = Look.colors.logo, capline = true })
        end
        self.drawn.logo = true
    else
        Draw.text(string.upper(tostring(self.title)), P.title_x, P.title_cap_top, {
            size = Draw.cap_size(P.title_cap, "condensed"), face = "condensed", color = Look.colors.text,
            capline = true, tracking = P.title_tracking, max_width = P.panel_w - P.title_x * 2 })
        self.drawn.title = true
    end
    -- the shown rows: hidden ones left out, the selected one kept in view
    local shown: { number } = {}
    for i, r in ipairs(self.rows) do
        if not r.hidden then
            table.insert(shown, i)
        end
    end
    local max_rows = P.max_rows(home)
    local at = 1
    for n, i in ipairs(shown) do
        if i == self.selected then
            at = n
        end
    end
    if at < self.first then
        self.first = at
    elseif at > self.first + max_rows - 1 then
        self.first = at - max_rows + 1
    end
    self.first = math.clamp(self.first, 1, math.max(1, #shown - max_rows + 1))
    self.drawn.bar_y = nil
    for n = self.first, math.min(#shown, self.first + max_rows - 1) do
        local i = shown[n]
        local r = self.rows[i]
        local slot = n - self.first + 1
        local mid = P.row_mid(slot, home)
        local selected = i == self.selected and selectable_row(r)
        if selected then
            local y = P.bar_y(slot, home)
            Parts.highlight(P.bar_x, y, P.bar_w, P.bar_h)
            self.drawn.bar_y = y
        end
        Parts.pause_row(r, mid, selected, home)
    end
    if #shown > max_rows then
        local top = P.bar_y(1, home)
        Parts.scrollbar(P.bar_x + P.bar_w + Look.u(10), top, P.row_mid(max_rows, home) + P.bar_h / 2 - top,
            self.first, max_rows, #shown)
    end
    if self.footer ~= nil then
        Draw.rect(P.line_x1, P.footer_rule_y, P.line_x2 - P.line_x1, P.line_h, Look.colors.footer_rule)
        Draw.text(tostring(self.footer), P.footer_x, P.footer_cap_top, {
            size = Draw.cap_size(P.footer_cap, "plain"), face = "plain", color = Look.colors.footer,
            capline = true, tracking = P.text_tracking, max_width = P.panel_w - P.footer_x * 2 })
    end
    Draw.set_alpha(1)
    if on_top then
        local list = {}
        for _, h in ipairs(self.extra_hints or {}) do
            table.insert(list, h)
        end
        for _, h in ipairs(DEFAULT_HINTS) do
            table.insert(list, h)
        end
        Parts.hints(list)
    end
end

return Pause
