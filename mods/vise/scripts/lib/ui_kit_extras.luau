--!strict
-- UI kit: screens of the kit's own, in the game's look, for things the game
-- has no screen of its own for. Each opens like any screen (UI.open_with,
-- UI.focus, :open()) and takes the controls while open.
--
--   UI.wheel(items, on_pick, { title? })     a ring of choices: point with the stick or D-pad, A picks
--   UI.keyboard({ title?, value?, max?, numeric?, on_done?, on_cancel? })   text entry
--
-- See docs/ui/kit.md.

local Draw = require("ui_kit_draw")
local Input = require("ui_kit_input")
local Look = require("ui_kit_look")
local Parts = require("ui_kit_parts")

local C = Look.colors
local Extras = {}

local DIM = { 0, 0, 0, 0.6 }
local BOX = { 32, 32, 44, 0.92 }
local KEY = { 255, 255, 255, 0.09 } -- a key's box (as a tab's)

local function call(what: string, fn: any, ...: any)
    if fn == nil then
        return
    end
    local ok, err = pcall(fn, ...)
    if not ok then
        vise.log("ui_kit: " .. what .. " failed: " .. tostring(err))
    end
end

function Extras.install(UI: any)
    local function screen(s: any): any
        function s.open(self: any)
            UI.focus(self)
        end
        function s.close(self: any)
            UI.unfocus(self)
        end
        return s
    end

    -- A ring of choices (8 at most read well), the first at the top and the
    -- rest clockwise. Point with the left stick or the D-pad / arrows; A picks
    -- (on_pick(index, item)), B closes. Items are text or { label = text }.
    -- .selected is the one pointed at.
    function UI.wheel(items: { any }, on_pick: ((number, any) -> ())?, opts: { [string]: any }?): any
        local o = opts or {}
        local w = screen({ items = items, on_pick = on_pick, title = o.title, selected = nil :: number? })
        local function label(i: number): string
            local it = w.items[i]
            return tostring(if type(it) == "table" then (it.label or it[1]) else it)
        end
        function w.update(self: any, _dt: number): boolean
            local n = #self.items
            local dx, dy = 0, 0
            -- the stick's own angle first: as a held direction it would only be one of four
            local stick = false
            if Input.state.test == nil and vise.input and vise.input.pad_axis then
                local okx, lx = pcall(vise.input.pad_axis, "LX")
                local oky, ly = pcall(vise.input.pad_axis, "LY")
                if okx and oky and type(lx) == "number" and type(ly) == "number" and lx * lx + ly * ly > 0.25 then
                    dx, dy = lx, -ly
                    stick = true
                end
            end
            if not stick then -- the D-pad and arrow keys
                if Input.held("right") then
                    dx += 1
                end
                if Input.held("left") then
                    dx -= 1
                end
                if Input.held("down") then
                    dy += 1
                end
                if Input.held("up") then
                    dy -= 1
                end
            end
            if n > 0 and (dx ~= 0 or dy ~= 0) then
                local step = 360 / n
                local deg = math.deg(math.atan2(dy, dx)) + 90
                self.selected = math.floor(deg / step + 0.5) % n + 1
            end
            if Input.pressed("accept") and self.selected ~= nil then
                call("a wheel's on_pick", self.on_pick, self.selected, self.items[self.selected])
                return false
            end
            return not Input.pressed("back")
        end
        function w.draw(self: any, on_top: boolean)
            local n = #self.items
            local W, H = Draw.width(), Draw.height()
            local cx, cy, r = W / 2, H / 2, 260
            Draw.rect(0, 0, W, H, DIM)
            local size = Draw.cap_size(19, "plain")
            for i = 1, n do
                local a = math.rad(-90 + (i - 1) * 360 / n)
                local bw, bh = 250, 64
                local x, y = cx + math.cos(a) * r - bw / 2, cy + math.sin(a) * r - bh / 2
                local sel = i == self.selected
                Draw.rect(x, y, bw, bh, if sel then C.text else BOX)
                UI.text(label(i), x + bw / 2, y + (bh - 19) / 2,
                    { size = size, capline = true, align = "center", color = if sel then C.ink else nil, max_width = bw - 20 })
            end
            -- the middle: what is pointed at, and a pink line to it
            Draw.rect(cx - 130, cy - 56, 260, 112, BOX)
            local big = Draw.cap_size(30, "condensed")
            local small = Draw.cap_size(15, "condensed")
            if self.title ~= nil then
                UI.text(string.upper(self.title), cx, cy - 36, { size = small, face = "condensed", capline = true,
                    align = "center", color = C.footer, tracking = 0.8 })
            end
            if self.selected ~= nil then
                UI.text(string.upper(label(self.selected)), cx, cy - 8, { size = big, face = "condensed",
                    capline = true, align = "center", max_width = 240 })
                local a = math.rad(-90 + (self.selected - 1) * 360 / n)
                Draw.line(cx + math.cos(a) * 120, cy + math.sin(a) * 66, cx + math.cos(a) * (r - 110),
                    cy + math.sin(a) * (r - 40), 4, C.pink)
            end
            if on_top then
                Parts.hints({ { "accept", "Select", self.selected == nil }, { "back", "Back" } })
            end
        end
        return w
    end

    -- Text entry: a field and a keyboard of keys in the game's look. D-pad /
    -- arrows and A type, X deletes, Y is done (on_done(text)), B cancels
    -- (on_cancel()). Typing on a real keyboard works too: letters, digits,
    -- space, Backspace, Enter (done), Esc (cancel). `numeric` takes digits
    -- only; `max` (24) caps the length. :type(text) adds text as typed.
    local LETTER_ROWS = {
        { "1", "2", "3", "4", "5", "6", "7", "8", "9", "0" },
        { "q", "w", "e", "r", "t", "y", "u", "i", "o", "p" },
        { "a", "s", "d", "f", "g", "h", "j", "k", "l", "'" },
        { "z", "x", "c", "v", "b", "n", "m", ",", ".", "-" },
    }
    local SPECIAL = { { "shift", "Shift", 2 }, { "space", "Space", 4 }, { "delete", "Delete", 2 }, { "done", "Done", 2 } }
    local TYPE_KEYS = { "SPACE", "BACK", "RETURN", "ESCAPE", "MINUS", "PERIOD", "COMMA", "APOSTROPHE" }
    for c = string.byte("A"), string.byte("Z") do
        table.insert(TYPE_KEYS, string.char(c))
    end
    for d = 0, 9 do
        table.insert(TYPE_KEYS, tostring(d))
    end
    local PUNCT = { MINUS = "-", PERIOD = ".", COMMA = ",", APOSTROPHE = "'" }

    function UI.keyboard(opts: { [string]: any }?): any
        local o = opts or {}
        local kb = screen({ title = o.title or "Enter Text", value = tostring(o.value or ""), max = o.max or 24, numeric = o.numeric == true,
            on_done = o.on_done, on_cancel = o.on_cancel, shift = false, quiet = 0, t = 0 })
        -- the keys: rows of { id, text, width in key units, first unit }
        kb.rows = {}
        local letters = if kb.numeric then { LETTER_ROWS[1] } else LETTER_ROWS
        for _, row in ipairs(letters) do
            local r = {}
            for i, ch in ipairs(row) do
                table.insert(r, { id = ch, text = ch, u = 1, u0 = i - 1 })
            end
            table.insert(kb.rows, r)
        end
        local last = {}
        local u0 = 0
        for _, sp in ipairs(SPECIAL) do
            if not (kb.numeric and (sp[1] == "shift" or sp[1] == "space")) then
                table.insert(last, { id = sp[1], text = sp[2], u = sp[3], u0 = u0 })
                u0 += sp[3]
            end
        end
        table.insert(kb.rows, last)
        kb.row, kb.col = if kb.numeric then 1 else 2, 1

        function kb.type(self: any, text: string)
            for ch in string.gmatch(text, ".") do
                if #self.value >= self.max then
                    return
                end
                if self.numeric and not string.match(ch, "%d") then
                    continue
                end
                if string.match(ch, "%a") then
                    local cap = self.shift or self.value == "" or string.sub(self.value, -1) == " "
                    ch = if cap then string.upper(ch) else ch
                    self.shift = false
                end
                self.value ..= ch
            end
        end
        function kb.delete(self: any)
            self.value = string.sub(self.value, 1, -2)
        end
        local function finish(self: any): boolean
            call("a keyboard's on_done", self.on_done, self.value)
            return false
        end
        local function press(self: any, key: any): boolean
            if key.id == "shift" then
                self.shift = not self.shift
            elseif key.id == "space" then
                self:type(" ")
            elseif key.id == "delete" then
                self:delete()
            elseif key.id == "done" then
                return finish(self)
            else
                self:type(key.id)
            end
            return true
        end
        local function move_row(self: any, d: number)
            local key = self.rows[self.row][self.col]
            local mid = key.u0 + key.u / 2
            self.row = (self.row - 1 + d) % #self.rows + 1
            local row = self.rows[self.row]
            self.col = #row
            for i, k in ipairs(row) do
                if mid < k.u0 + k.u then
                    self.col = i
                    break
                end
            end
        end
        -- keys held as it opens (the Enter that opened it) count only once let go
        function kb._opened(self: any)
            self.held_at_open = nil
        end
        function kb.update(self: any, dt: number): boolean
            self.t += dt
            -- a real keyboard: its keys type, and the menu buttons rest a moment
            -- (Enter, Backspace, Space and F are menu buttons too)
            local inp = vise.input
            if inp ~= nil and inp.just_pressed ~= nil and inp.is_down ~= nil then
                if self.held_at_open == nil then
                    local held = {}
                    for _, k in ipairs(TYPE_KEYS) do
                        local okd, down = pcall(inp.is_down, k)
                        if okd and down == true then
                            held[k] = true
                        end
                    end
                    self.held_at_open = held
                end
                for _, k in ipairs(TYPE_KEYS) do
                    local okd, down = pcall(inp.is_down, k)
                    if okd and down == true then
                        self.quiet = 0.3
                    end
                    if self.held_at_open[k] then
                        if not (okd and down == true) then
                            self.held_at_open[k] = nil -- let go: its next press counts
                        end
                        continue
                    end
                    local okp, hit = pcall(inp.just_pressed, k)
                    if okp and hit == true then
                        if k == "RETURN" then
                            return finish(self)
                        elseif k == "ESCAPE" then
                            call("a keyboard's on_cancel", self.on_cancel)
                            return false
                        elseif k == "BACK" then
                            self:delete()
                        elseif k == "SPACE" then
                            self:type(" ")
                        elseif PUNCT[k] ~= nil then
                            self:type(PUNCT[k])
                        else
                            local okS, shifted = pcall(inp.is_down, "SHIFT")
                            if okS and shifted == true then
                                self.shift = true
                            end
                            self:type(string.lower(k))
                        end
                    end
                end
            end
            if self.quiet > 0 then
                self.quiet -= dt
                return true
            end
            local row = self.rows[self.row]
            if Input.pressed("left") then
                self.col = (self.col - 2) % #row + 1
            elseif Input.pressed("right") then
                self.col = self.col % #row + 1
            elseif Input.pressed("up") then
                move_row(self, -1)
            elseif Input.pressed("down") then
                move_row(self, 1)
            elseif Input.pressed("accept") then
                return press(self, self.rows[self.row][self.col])
            elseif Input.pressed("alt") then
                self:delete()
            elseif Input.pressed("extra") then
                return finish(self)
            elseif Input.pressed("back") then
                call("a keyboard's on_cancel", self.on_cancel)
                return false
            end
            return true
        end
        function kb.draw(self: any, on_top: boolean)
            local W, H = Draw.width(), Draw.height()
            local unit, gap = 88, 10
            local inner = 10 * unit + 9 * gap
            local pw = inner + 80
            local ph = 210 + #self.rows * (60 + gap)
            local x, y = (W - pw) / 2, (H - ph) / 2
            Draw.rect(0, 0, W, H, DIM)
            Draw.rect(x, y, pw, ph, BOX)
            Draw.rect(x, y, pw, 6, C.pink)
            local cap = Draw.cap_size(30, "condensed")
            UI.text(string.upper(self.title), x + 40, y + 34, { size = cap, face = "condensed", capline = true, tracking = 0.8 })
            local small = Draw.cap_size(15, "condensed")
            UI.text(#self.value .. " / " .. self.max, x + pw - 40, y + 42,
                { size = small, face = "condensed", capline = true, align = "right", color = C.footer })
            -- the field, with a blinking pink caret
            local fy = y + 86
            Draw.rect(x + 40, fy, inner, 64, KEY)
            Draw.rect(x + 40, fy + 62, inner, 2, C.text)
            local size = Draw.cap_size(24, "plain")
            local tw = Draw.measure(self.value, size, "plain")
            UI.text(self.value, x + 60, fy + 20, { size = size, capline = true })
            if self.t % 1 < 0.6 then
                Draw.rect(x + 62 + tw, fy + 14, 3, 36, C.pink)
            end
            -- the keys
            local ky = fy + 64 + 30
            local key_size = Draw.cap_size(20, "plain")
            for r, row in ipairs(self.rows) do
                for c, k in ipairs(row) do
                    local kx = x + 40 + k.u0 * (unit + gap)
                    local kw = k.u * unit + (k.u - 1) * gap
                    local sel = r == self.row and c == self.col
                    local on = k.id == "shift" and self.shift
                    Draw.rect(kx, ky, kw, 60, if sel then C.text elseif on then C.pink else KEY)
                    local text = k.text
                    if #text == 1 and (self.shift or self.value == "" or string.sub(self.value, -1) == " ") then
                        text = string.upper(text)
                    end
                    UI.text(text, kx + kw / 2, ky + 20, { size = key_size, capline = true, align = "center",
                        color = if sel or on then C.ink else nil })
                end
                ky += 60 + gap
            end
            if on_top then
                Parts.hints({ { "accept", "Type" }, { "alt", "Delete" }, { "extra", "Done" }, { "back", "Cancel" } })
            end
        end
        return kb
    end
end

return Extras
