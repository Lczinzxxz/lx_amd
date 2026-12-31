--!strict
-- UI kit: ready-made HUD pieces in the game's look, for things the game has no
-- screen of its own for. None takes the controls, and each hides while one of
-- the kit's screens is open (the game hides its HUD under its menus too).
--
--   UI.panel({ title, value?, lines?, meter?, anchor?, width?, accent? })   an info box
--   UI.bar(x, y, w, fraction, { label?, value?, color?, height? })   a meter, drawn now
--   UI.timer(seconds, { label?, anchor?, warn?, on_done? })           a countdown
--   UI.objective(text, { time? })                                     a line; **words** in pink
--   UI.hold(action, label, { time?, on_done?, block? })               hold a button to confirm
--   UI.label(entity or { x, y, z }, text, { distance?, max_distance? }) a label over it
--   UI.subtitles()  then  :say(speaker?, text, time?)                    lines in turn
--   UI.spinner(text)                                                      "Saving ..." with a ring
--   UI.checklist({ title, items })  then  :check(i, ok?), :add(text)     a list to tick off
--
-- Each piece but the bar returns a handle with :hide(), :show() and :remove().
-- See docs/ui/kit.md.

local Draw = require("ui_kit_draw")
local Input = require("ui_kit_input")
local Look = require("ui_kit_look")
local Parts = require("ui_kit_parts")

local C = Look.colors
local H = Look.hud
local Pieces = {}

local BOX = { 32, 32, 44, 0.85 } -- the pause panel's colour, a little see-through
local FADE = 0.3

local function call(what: string, fn: any)
    if fn == nil then
        return
    end
    local ok, err = pcall(fn)
    if not ok then
        vise.log("ui_kit: " .. what .. " failed: " .. tostring(err))
    end
end

local function clock(seconds: number): string
    local t = math.max(0, math.ceil(seconds - 1e-9))
    if t >= 3600 then
        return string.format("%d:%02d:%02d", t // 3600, (t // 60) % 60, t % 60)
    end
    return string.format("%d:%02d", t // 60, t % 60)
end

function Pieces.install(UI: any)
    -- A HUD piece: `step(self, dt)` runs every tick, shown or not.
    local function piece(step: (any, number) -> ()): any
        local self: any = { visible = true }
        self.hud = UI.hud(function(dt: number)
            step(self, dt)
        end)
        function self.hide(s: any)
            s.visible = false
        end
        function self.show(s: any)
            s.visible = true
        end
        function self.remove(s: any)
            s.hud:remove()
        end
        return self
    end

    local function shown(self: any): boolean
        return self.visible and not UI.busy()
    end

    -- An info box at a screen corner: a title (and a value on its right), lines
    -- under it, an accent bar on its left (pink; `accent = false` greys it, or
    -- give a colour). Lines are text or { text, colour }; `meter = { fraction,
    -- label?, value? }` (in that order, or named) adds a bar under them. At the top right it sits 64
    -- units lower, under the game's money (`below` sets how far).
    function UI.panel(opts: { [string]: any }?): any
        local p = piece(function(self: any, _dt: number)
            if not shown(self) then
                return
            end
            local w, h = self:size()
            local pad, title_cap, line_cap, line_step = H.pad, H.title_cap, H.line_cap, H.line_step
            local top_pad = math.floor(pad * 0.73 + 0.5)
            local body_y = top_pad + title_cap + math.floor(pad * 0.53 + 0.5)
            local x, y = UI.anchor(self.anchor, w, h, self.margin or H.margin)
            -- the game shows the player's money at the top right: sit under it
            y += if self.below ~= nil then self.below elseif self.anchor == "top_right" then H.panel_below else 0
            Draw.rect(x, y, w, h, BOX)
            local accent = self.accent
            Draw.rect(x, y, 6, h, if accent == false then C.hint_off elseif type(accent) == "table" then accent else C.pink)
            local cap = Draw.cap_size(title_cap, "condensed")
            UI.text(string.upper(tostring(self.title or "")), x + pad, y + top_pad,
                { size = cap, face = "condensed", capline = true, tracking = 0.8 })
            if self.value ~= nil then
                UI.text(tostring(self.value), x + w - (pad - 4), y + top_pad,
                    { size = cap, face = "condensed", capline = true, align = "right" })
            end
            local small = Draw.cap_size(line_cap, "plain")
            for i, line in ipairs(self.lines) do
                local text, color = line, nil
                if type(line) == "table" then
                    text, color = line[1], line[2]
                end
                UI.text(tostring(text), x + pad, y + body_y + (i - 1) * line_step,
                    { size = small, capline = true, color = color, max_width = w - pad * 2 })
            end
            local m = self.meter
            if m ~= nil then
                UI.bar(x + pad, y + (body_y - 4) + line_step * #self.lines, w - pad * 2, tonumber(m[1] or m.fraction) or 0,
                    { label = m[2] or m.label or "", value = m[3] or m.value })
            end
        end)
        p.anchor, p.lines = "top_right", {}
        function p.set(s: any, o: { [string]: any })
            for k, v in pairs(o) do
                s[k] = v
            end
            s.lines = s.lines or {}
        end
        function p.size(s: any): (number, number)
            local n = #s.lines
            local w = s.width or H.panel_w
            local pad, title_cap, line_cap, line_step = H.pad, H.title_cap, H.line_cap, H.line_step
            local top_pad = math.floor(pad * 0.73 + 0.5)
            local body_y = top_pad + title_cap + math.floor(pad * 0.53 + 0.5)
            if s.meter ~= nil then
                return w, (body_y - 4) + line_step * n + line_cap + 14 + H.bar_h + 24
            end
            return w, if n == 0 then (top_pad * 2 + title_cap) else (body_y - 2) + line_step * n
        end
        p:set(opts or {})
        return p
    end

    -- A meter as the game draws its sliders: a pink fill on a pale track, with
    -- an optional label (left) and value (right) above it. Draws now: call it
    -- from a UI.hud function or your own piece's draw. Returns its height.
    function UI.bar(x: number, y: number, w: number, fraction: number, opts: { [string]: any }?): number
        local o = opts or {}
        local h = o.height or H.bar_h
        local top = y
        if o.label ~= nil or o.value ~= nil then
            local small = Draw.cap_size(H.line_cap, "plain")
            if o.label ~= nil then
                UI.text(tostring(o.label), x, y, { size = small, capline = true })
            end
            if o.value ~= nil then
                UI.text(tostring(o.value), x + w, y, { size = small, capline = true, align = "right" })
            end
            top = y + H.line_cap + 14
        end
        local f = math.clamp(if fraction == fraction then fraction else 0, 0, 1)
        Draw.rect(x, top, w, h, C.thumb)
        if f > 0 then
            Draw.rect(x, top, w * f, h, o.color or C.pink)
        end
        return top + h - y
    end

    -- A countdown in a small box (top centre by default). The time turns pink
    -- in its last `warn` seconds (10); `on_done` runs once when it reaches 0.
    -- :set(seconds) restarts it, :pause(), :resume(); .left is the time left.
    function UI.timer(seconds: number, opts: { [string]: any }?): any
        local o = opts or {}
        local t = piece(function(self: any, dt: number)
            if self.running and self.left > 0 then
                self.left = math.max(0, self.left - dt)
                if self.left == 0 then
                    self.running = false
                    call("a timer's on_done", self.on_done)
                end
            end
            if not shown(self) then
                return
            end
            local label = string.upper(self.label)
            local small = Draw.cap_size(H.line_cap, "condensed")
            local big = Draw.cap_size(H.title_cap, "condensed")
            local text = self:text()
            local pad = math.max(16, H.pad - 6)
            local w = math.max(180, pad + Draw.measure(label, small, "condensed", 0.8) + 32
                + Draw.measure(text, big, "condensed") + pad)
            local h = H.timer_h
            local x, y = UI.anchor(self.anchor, w, h, self.margin or H.anchor_margin)
            Draw.rect(x, y, w, h, BOX)
            UI.text(label, x + pad, y + (h - H.line_cap) / 2,
                { size = small, face = "condensed", capline = true, tracking = 0.8 })
            local warn = self.left > 0 and self.left <= self.warn
            UI.text(text, x + w - pad, y + (h - H.title_cap) / 2,
                { size = big, face = "condensed", capline = true, align = "right", color = if warn then C.pink else nil })
        end)
        t.label, t.anchor, t.margin = o.label or "Time", o.anchor or "top", o.margin
        t.warn, t.on_done = o.warn or 10, o.on_done
        t.left, t.running = math.max(0, seconds), seconds > 0
        function t.set(s: any, secs: number)
            s.left, s.running = math.max(0, secs), secs > 0
        end
        function t.pause(s: any)
            s.running = false
        end
        function t.resume(s: any)
            s.running = s.left > 0
        end
        function t.text(s: any): string
            return clock(s.left)
        end
        return t
    end

    -- An objective line near the bottom of the screen, on a dark band, for
    -- `time` seconds (8; math.huge keeps it). **Words** show in pink.
    -- :set(text, time?) shows a new one.
    function UI.objective(text: string, opts: { [string]: any }?): any
        local o = opts or {}
        local ob = piece(function(self: any, dt: number)
            if self.left > 0 then
                self.left = math.max(0, self.left - dt)
                self.alpha = math.min(1, self.alpha + dt / FADE)
            else
                self.alpha = math.max(0, self.alpha - dt / FADE)
            end
            if not shown(self) or self.alpha <= 0 then
                return
            end
            local size = Draw.cap_size(H.objective_cap, "plain")
            local parts = string.split(self.text, "**")
            local total = 0
            for _, s in ipairs(parts) do
                total += Draw.measure(s, size, "plain")
            end
            local bh = H.objective_cap + H.objective_pad
            local x = (Draw.width() - total) / 2
            local y = Draw.height() - self.bottom - bh
            Draw.set_alpha(self.alpha)
            Draw.rect(x - 28, y, total + 56, bh, BOX)
            for i, s in ipairs(parts) do
                if s ~= "" then
                    UI.text(s, x, y + H.objective_pad / 2, { size = size, capline = true, color = if i % 2 == 0 then C.pink else nil })
                end
                x += Draw.measure(s, size, "plain")
            end
            Draw.set_alpha(1)
        end)
        ob.time, ob.bottom = o.time or 8, o.bottom or 150
        ob.text, ob.left, ob.alpha = text, ob.time, 0
        function ob.set(s: any, new_text: string, time: number?)
            s.text, s.left = new_text, time or s.time
        end
        function ob.showing(s: any): boolean
            return s.alpha > 0
        end
        return ob
    end

    -- Menu buttons are read only while a screen is open; a hold prompt reads
    -- them itself when none is (once a frame, however many prompts there are).
    local polled = -1
    local function poll(dt: number)
        if Draw.state.frames ~= polled then
            polled = Draw.state.frames
            Input.poll(dt)
        end
    end

    -- "Hold [button] to ..." as the game's button hints draw it (bottom right),
    -- a pink bar under it filling while the button is held. `on_done` runs when
    -- it is full, once a hold. `block = true` keeps the game from acting on the
    -- kit's menu buttons while the prompt shows. .progress is 0 to 1.
    function UI.hold(action: string, label: string, opts: { [string]: any }?): any
        local o = opts or {}
        local hp = piece(function(self: any, dt: number)
            if not shown(self) then
                self.progress, self.armed = 0, false
                return
            end
            poll(dt)
            local held = Input.held(self.action)
            if not held then
                self.progress, self.armed = 0, true
            elseif self.armed then
                self.progress = math.min(1, self.progress + dt / self.time)
                if self.progress >= 1 then
                    self.armed = false
                    call("a hold prompt's on_done", self.on_done)
                end
            end
            if held and self.block then
                Input.block_game()
            end
            local H = Look.hints
            local right = self.right_x or (Draw.width() - H.right)
            local cap_top = self.cap_top or H.cap_top
            local left = Parts.hints({ { self.action, self.label } }, right, cap_top) + H.pair_gap
            local y = cap_top + H.cap + 14
            Draw.rect(left, y, right - left, 4, C.thumb)
            if self.progress > 0 then
                Draw.rect(left, y, (right - left) * self.progress, 4, C.pink)
            end
        end)
        hp.action, hp.label, hp.time = action, label, math.max(0.05, o.time or 1)
        hp.on_done, hp.block, hp.right_x, hp.cap_top = o.on_done, o.block == true, o.right_x, o.cap_top
        hp.progress, hp.armed = 0, true
        return hp
    end

    -- A label over a person, a car (a handle) or a place ({ x, y, z }): a
    -- dark box with the words, a pink diamond at the point. `distance = true`
    -- adds the player's distance under the words (.detail); past
    -- `max_distance` metres, off screen or behind the camera it isn't drawn.
    -- `height` lifts the point (1.1 m for a handle: over the head).
    function UI.label(target: any, text: string, opts: { [string]: any }?): any
        local lb = piece(function(self: any, _dt: number)
            self.detail = nil
            if not shown(self) then
                return
            end
            local hk = UI.hooks
            local tx, ty, tz
            if type(self.target) == "table" then
                tx, ty, tz = self.target[1], self.target[2], self.target[3]
            elseif hk.entity_pos ~= nil then
                tx, ty, tz = hk.entity_pos(self.target)
            end
            if tx == nil or hk.world_to_screen == nil then
                return
            end
            local dist: number? = nil
            if (self.distance or self.max_distance ~= nil) and hk.player_pos ~= nil then
                local px, py, pz = hk.player_pos()
                if px ~= nil then
                    dist = math.sqrt((tx - px) ^ 2 + (ty - py) ^ 2 + (tz - pz) ^ 2)
                end
            end
            if self.max_distance ~= nil and dist ~= nil and dist > self.max_distance then
                return
            end
            local sx, sy = hk.world_to_screen(tx, ty, tz + self.height)
            if sx == nil or sy == nil then
                return
            end
            if self.distance and dist ~= nil then
                self.detail = string.format("%d m", math.floor(dist + 0.5))
            end
            local x, y = sx * Draw.width(), sy * Draw.height()
            local size = Draw.cap_size(H.line_cap, "plain")
            local small = Draw.cap_size(15, "condensed")
            local w = Draw.measure(self.text, size, "plain")
            if self.detail ~= nil then
                w = math.max(w, Draw.measure(self.detail, small, "condensed", 0.8))
            end
            w += 28
            local h = if self.detail ~= nil then 72 else 46
            local top = y - 14 - h
            Draw.rect(x - w / 2, top, w, h, BOX)
            UI.text(self.text, x, top + 14, { size = size, capline = true, align = "center" })
            if self.detail ~= nil then
                UI.text(self.detail, x, top + 45, { size = small, face = "condensed", capline = true,
                    align = "center", color = C.pink, tracking = 0.8 })
            end
            Draw.rect(x - 5, y - 5, 10, 10, self.color or C.pink, 45)
        end)
        local o = opts or {}
        lb.target, lb.text, lb.distance, lb.max_distance = target, text, o.distance == true, o.max_distance
        lb.height = o.height or (if type(target) == "table" then 0 else 1.1)
        lb.color = o.color
        function lb.set(s: any, fields: { [string]: any })
            for k, v in pairs(fields) do
                s[k] = v
            end
        end
        return lb
    end

    -- Subtitles: :say(speaker?, text, time?) queues a line (the speaker's name
    -- in pink); each shows for its time (by default as long as it takes to
    -- read), then the next. :current() is the line showing, :clear() drops all.
    function UI.subtitles(opts: { [string]: any }?): any
        local o = opts or {}
        local sb = piece(function(self: any, dt: number)
            if self.cur == nil and #self.queue > 0 then
                self.cur = table.remove(self.queue, 1)
            end
            local cur = self.cur
            if cur == nil then
                return
            end
            cur.left -= dt
            if cur.left <= 0 then
                self.cur = nil
                return
            end
            if not shown(self) then
                return
            end
            local size = Draw.cap_size(22, "plain")
            local space = Draw.measure(" ", size, "plain")
            -- words in lines no wider than max_width; the speaker's in pink
            local lines: { any } = { { w = 0 } }
            local function word(t: string, pink: boolean)
                local ww = Draw.measure(t, size, "plain")
                local line = lines[#lines]
                if line.w > 0 and line.w + space + ww > self.max_width then
                    line = { w = 0 }
                    table.insert(lines, line)
                end
                if line.w > 0 then
                    line.w += space
                end
                table.insert(line, { t, pink, line.w })
                line.w += ww
            end
            if cur.speaker ~= nil then
                for _, t in ipairs(string.split(cur.speaker .. ":", " ")) do
                    if t ~= "" then
                        word(t, true)
                    end
                end
            end
            for _, t in ipairs(string.split(cur.text, " ")) do
                if t ~= "" then
                    word(t, false)
                end
            end
            self.nlines = #lines
            local step = 34
            local widest = 0
            for _, line in ipairs(lines) do
                widest = math.max(widest, line.w)
            end
            local bh = #lines * step + 22
            local top = Draw.height() - self.bottom - bh
            Draw.rect((Draw.width() - widest) / 2 - 28, top, widest + 56, bh, BOX)
            for i, line in ipairs(lines) do
                local x0 = (Draw.width() - line.w) / 2
                for _, wd in ipairs(line) do
                    UI.text(wd[1], x0 + wd[3], top + 14 + (i - 1) * step,
                        { size = size, capline = true, color = if wd[2] then C.pink else nil })
                end
            end
        end)
        sb.queue, sb.cur, sb.nlines = {}, nil, 0
        sb.bottom, sb.max_width = o.bottom or 60, o.max_width or 1000
        function sb.say(s: any, speaker: string?, text: string, time: number?)
            table.insert(s.queue, { speaker = speaker, text = text, left = time or (1.5 + #text * 0.06) })
        end
        function sb.current(s: any): string?
            return if s.cur ~= nil then s.cur.text else nil
        end
        function sb.lines(s: any): number
            return if s.cur ~= nil then s.nlines else 0
        end
        function sb.clear(s: any)
            table.clear(s.queue)
            s.cur = nil
        end
        return sb
    end

    -- "SAVING" with a turning ring beside it, where the game's button hints
    -- go (bottom right). :set(text) changes the words.
    function UI.spinner(text: string, opts: { [string]: any }?): any
        local o = opts or {}
        local sp = piece(function(self: any, dt: number)
            self.t += dt
            if not shown(self) then
                return
            end
            local H = Look.hints
            local right = self.right_x or (Draw.width() - H.right)
            local cap_top = self.cap_top or H.cap_top
            local size = Draw.cap_size(H.cap, "heavy")
            local word = string.upper(self.text)
            local ww = Draw.measure(word, size, "heavy", H.tracking)
            UI.text(word, right + 1.5, cap_top + 1.5,
                { size = size, face = "heavy", capline = true, align = "right", color = C.outline, tracking = H.tracking })
            UI.text(word, right, cap_top,
                { size = size, face = "heavy", capline = true, align = "right", tracking = H.tracking })
            local r = 10
            local cx, cy = right - ww - 16 - r, cap_top + H.cap / 2
            local head = math.floor(self.t * 12) % 8
            for i = 0, 7 do
                local deg = i * 45
                local age = (head - i) % 8
                local a = 1 - age / 8 * 0.85
                local rad = math.rad(deg)
                Draw.rect(cx + math.cos(rad) * r - 1.5, cy + math.sin(rad) * r - 4, 3, 8,
                    { C.text[1], C.text[2], C.text[3], a }, deg + 90)
            end
        end)
        sp.text, sp.t, sp.right_x, sp.cap_top = text, 0, o.right_x, o.cap_top
        function sp.set(s: any, new_text: string)
            s.text = new_text
        end
        return sp
    end

    -- A list to tick off, in a box like the panel (left middle by default).
    -- Items are text or { text, state }: nil to do, true done (a pink tick),
    -- false failed (a cross). :check(i, state?) (true when left out), :add(text).
    function UI.checklist(opts: { [string]: any }?): any
        local o = opts or {}
        local cl = piece(function(self: any, _dt: number)
            if not shown(self) then
                return
            end
            local w, h = self:size()
            local pad, title_cap, line_cap, line_step = H.pad, H.title_cap, H.line_cap, H.line_step
            local top_pad = math.floor(pad * 0.73 + 0.5)
            local body_y = top_pad + title_cap + math.floor(pad * 0.53 + 0.5)
            local x, y = UI.anchor(self.anchor, w, h, self.margin or H.margin)
            Draw.rect(x, y, w, h, BOX)
            local cap = Draw.cap_size(title_cap, "condensed")
            UI.text(string.upper(tostring(self.title or "")), x + pad, y + top_pad,
                { size = cap, face = "condensed", capline = true, tracking = 0.8 })
            local small = Draw.cap_size(line_cap, "plain")
            local bs = H.checkbox
            for i, it in ipairs(self.items) do
                local ry = y + body_y + (i - 1) * line_step
                local bx, by = x + pad, ry - (bs - line_cap) / 2
                if it.state == true then
                    Draw.rect(bx, by, bs, bs, C.pink)
                    Draw.icon("tick", bx + 3, by + 3, bs - 6, bs - 6, C.ink)
                elseif it.state == false then
                    Draw.frame(bx, by, bs, bs, 2, C.hint_off)
                    Draw.line(bx + 7, by + 7, bx + bs - 7, by + bs - 7, 2.5, C.hint_off)
                    Draw.line(bx + bs - 7, by + 7, bx + 7, by + bs - 7, 2.5, C.hint_off)
                else
                    Draw.frame(bx, by, bs, bs, 2, C.text)
                end
                UI.text(it.text, bx + bs + 14, ry, { size = small, capline = true,
                    color = if it.state == nil then nil else C.off, max_width = w - pad * 2 - bs - 14 })
            end
        end)
        cl.title, cl.anchor, cl.margin, cl.width = o.title or "", o.anchor or "left", o.margin, o.width
        cl.items = {}
        function cl.add(s: any, text: string, state: boolean?)
            table.insert(s.items, { text = text, state = state })
        end
        function cl.check(s: any, i: number, state: boolean?)
            local it = s.items[i]
            if it ~= nil then
                it.state = if state == nil then true else state
            end
        end
        function cl.uncheck(s: any, i: number)
            local it = s.items[i]
            if it ~= nil then
                it.state = nil
            end
        end
        function cl.size(s: any): (number, number)
            local n = #s.items
            local pad, title_cap, line_step = H.pad, H.title_cap, H.line_step
            local top_pad = math.floor(pad * 0.73 + 0.5)
            local body_y = top_pad + title_cap + math.floor(pad * 0.53 + 0.5)
            return s.width or H.checklist_w, if n == 0 then (top_pad * 2 + title_cap) else (body_y - 2) + line_step * n
        end
        for _, it in ipairs(o.items or {}) do
            if type(it) == "table" then
                local state = it[2]
                if state == nil then
                    state = it.state
                end
                cl:add(tostring(it[1] or it.text), state)
            else
                cl:add(tostring(it))
            end
        end
        return cl
    end
end

return Pieces
