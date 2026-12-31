--!strict
-- VISE UI kit: the game's purple pages (`scripts/lib/ui_kit_page.luau`)
--
-- Settings and Help as the game draws them: the page title, a tab bar (LB / RB
-- or Q / E change tab), a list with headings on the left and the highlighted
-- row's detail on the right, over the purple palm backdrop. Each tab's rows are
-- the same rows as a pause page (UI.action, UI.toggle, UI.choice, UI.slider,
-- UI.header, UI.info); a row's `detail = { title?, icon?, body?, box? }` (or
-- its `desc`) fills the right side.
-- bar = "top" draws the map section's look instead (no title, the names in a
-- dark bar), whose tabs may also be cards, a sheet or a log (ui_kit_cards).

local Cards = require("ui_kit_cards")
local Draw = require("ui_kit_draw")
local Input = require("ui_kit_input")
local Look = require("ui_kit_look")
local Parts = require("ui_kit_parts")
local Pause = require("ui_kit_pause")

local Page = {}
Page.__index = Page
Page.kit = nil :: any

local function log_error(where: string, err: any)
    if vise and vise.log then
        vise.log("ui_kit: " .. where .. " failed: " .. tostring(err))
    end
end

-- Page.new{ title, tabs = { { name, rows, list_w?, detail_x? } }, bar = "boxed"
-- or "top", hints?, save?, list_w?, detail_x?, backdrop?, on_open?, on_close?,
-- on_key? }
function Page.new(o: { [string]: any })
    local self = setmetatable({}, Page) :: any
    self.title = tostring(o.title or "")
    self.bar = o.bar or "boxed"
    self.save = o.save
    self.extra_hints = o.hints
    self.on_open = o.on_open
    self.on_close = o.on_close
    self.on_key = o.on_key
    self.list_w = o.list_w
    self.detail_x = o.detail_x
    self.show_backdrop = o.backdrop ~= false
    self.tabs = {}
    self.tab = 1
    self.tab_scroll = 0
    self.is_open = false
    self.open_t = 0
    self.parent = nil
    self.kit = nil
    self.drawn = { tab = nil :: number?, counter = nil :: string?, thumb_y = nil :: number?,
        label_end = nil :: number?, value_left = nil :: number?, card_x = nil :: number?,
        card_w = nil :: number?, sheet_first = nil :: number?, entries = nil :: number? }
    for _, t in ipairs(o.tabs or {}) do
        self:add_tab(t)
    end
    return self
end

-- Adds a tab and returns its list (nil for cards and a sheet): { name, rows,
-- list_w?, detail_x? }, or { name, cards }, { name, sheet, image? },
-- { name, filters, rows, empty? } (see ui_kit_cards).
function Page:add_tab(t: { [string]: any }): any
    local kind = Cards.kind(t)
    local tab: { [string]: any } = { name = tostring(t.name or ""), kind = kind, list_w = t.list_w,
        detail_x = t.detail_x }
    if kind == "cards" then
        tab.cards, tab.at, tab.scroll = t.cards, 1, 0
    elseif kind == "sheet" then
        tab.sheet, tab.image, tab.first = t.sheet, t.image, 1
    else
        local rows = if kind == "filters" then Cards.filter_rows(t) else (t.rows or {})
        local list = Pause.new({ title = tab.name, rows = rows, save = t.save or self.save })
        list.host = self
        if self.on_key ~= nil then
            list.on_key = function(_, action: string, r: any)
                self.on_key(self, action, r)
            end
        end
        tab.list = list
        if kind == "filters" then
            tab.filters, tab.rows, tab.empty = t.filters, t.rows or {}, t.empty
        end
    end
    table.insert(self.tabs, tab)
    return tab.list
end

-- The shown tab's list (its rows, selection and values: list:value(id) ...).
function Page:list(): any
    local t = self.tabs[self.tab]
    return t and t.list
end

-- Shows tab i (wrapping round), highlight on its first row (a sheet at its top;
-- cards keep the one picked).
function Page:set_tab(i: number)
    local n = #self.tabs
    if n == 0 then
        return
    end
    self.tab = (i - 1) % n + 1
    local tab = self.tabs[self.tab]
    local list = tab.list
    if list ~= nil then
        list.selected = 1
        list.first = 1
        list:_fix_selection(1)
    elseif tab.kind == "sheet" then
        tab.first = 1
    end
end

function Page:open()
    local kit = self.kit or Page.kit
    if kit ~= nil then
        kit.focus(self)
    end
end

function Page:close()
    local kit = self.kit or Page.kit
    if kit ~= nil then
        kit.unfocus(self)
    end
end

function Page:_opened()
    self.is_open = true
    self.open_t = 0
    if self.on_open then
        local ok, err = pcall(self.on_open, self)
        if not ok then
            log_error("on_open", err)
        end
    end
    -- after on_open (as Pause:_opened): it may hide or show rows, or change tab
    local list = self:list()
    if list ~= nil then
        list:_fix_selection(1)
    end
end

function Page:_closed()
    self.is_open = false
    if self.on_close then
        local ok, err = pcall(self.on_close, self)
        if not ok then
            log_error("on_close", err)
        end
    end
end

-- One tick of input. Returns false when the page wants to close.
function Page:update(dt: number): boolean
    self.open_t = math.min(1, self.open_t + dt / math.max(0.01, Look.motion.open_fade))
    local tab = self.tabs[self.tab]
    if tab ~= nil and tab.list ~= nil then
        tab.list:update_rows()
    elseif tab ~= nil and tab.kind == "cards" then
        Cards.update_cards(self, tab)
    elseif tab ~= nil and tab.kind == "sheet" then
        Cards.update_sheet(self, tab)
    end
    if Input.pressed("tab_left") then
        self:set_tab(self.tab - 1)
    end
    if Input.pressed("tab_right") then
        self:set_tab(self.tab + 1)
    end
    if Input.pressed("back") then
        local kit = self.kit or Page.kit
        if self.parent ~= nil and kit ~= nil then
            kit.replace(self, self.parent)
            return true
        end
        return false
    end
    return true
end

local function selectable(r: any): boolean
    return r ~= nil and not r.hidden and r.kind ~= "header" and r.kind ~= "info"
end

local function row_h(r: any): number
    return if r.kind == "header" then Look.page.head_h else Look.page.pitch
end

-- What the right side shows for a row.
local function detail_of(r: any): { [string]: any }?
    if r == nil then
        return nil
    end
    if type(r.detail) == "table" then
        local d = table.clone(r.detail)
        if d.title == nil then
            d.title = r.label
        end
        return d
    end
    if r.desc ~= nil then
        return { title = r.label, body = tostring(r.desc) }
    end
    return nil
end

-- Draws the page. on_top: it has the controls (only then its button hints).
function Page:draw(on_top: boolean?)
    Parts.check_look()
    local G = Look.page
    local tab = self.tabs[self.tab]
    local list = self:list()
    local top = self.bar == "top"
    if self.show_backdrop then
        Parts.backdrop(not top)
    end
    local names = {}
    for _, t in ipairs(self.tabs) do
        table.insert(names, t.name)
    end
    if top then
        Cards.bar(names, self.tab)
    else
        Draw.text(string.upper(self.title), G.title_x, G.title_cap_top, { size = Draw.cap_size(G.title_cap,
            "condensed"), face = "condensed", color = Look.colors.text, capline = true, tracking = G.title_tracking })
        self.tab_scroll = Parts.tabs(names, self.tab, self.tab_scroll)
    end
    local drawn = self.drawn
    drawn.tab = self.tab
    drawn.counter, drawn.thumb_y, drawn.label_end, drawn.value_left = nil, nil, nil, nil
    drawn.card_x, drawn.card_w, drawn.sheet_first, drawn.entries = nil, nil, nil, nil
    local kind = if tab then tab.kind else "rows"
    if kind == "cards" then
        Cards.draw_cards(self, tab)
    elseif kind == "sheet" then
        Cards.draw_sheet(self, tab)
    elseif kind == "filters" then
        Cards.draw_filters(self, tab)
    elseif list ~= nil then
        local x = G.list_x
        local w = (tab and tab.list_w) or self.list_w or G.list_w
        -- the rows shown: from list.first (an index into the rows not hidden),
        -- moved so the highlight (and a heading just over it) is in view
        local shown: { number } = {}
        local at = 1
        for i, r in ipairs(list.rows) do
            if not r.hidden then
                table.insert(shown, i)
                if i == list.selected then
                    at = #shown
                end
            end
        end
        local room = G.list_bottom - G.list_top
        local first = math.clamp(list.first, 1, math.max(1, #shown))
        if at < first then
            first = at
        end
        if first == at and at > 1 and list.rows[shown[at - 1]].kind == "header" then
            first = at - 1
        end
        local function height(a: number, b: number): number
            local h = 0
            for n = a, b do
                h += row_h(list.rows[shown[n]])
            end
            return h
        end
        while first < at and height(first, at) > room do
            first += 1
        end
        list.first = first
        -- lines first, then the highlight over its own, then the words
        local y = G.list_top
        local last = first - 1
        for n = first, #shown do
            local r = list.rows[shown[n]]
            if y + row_h(r) > G.list_bottom + 0.5 then
                break
            end
            if r.kind ~= "header" then
                Parts.page_line(x, w, y)
            end
            y += row_h(r)
            last = n
        end
        y = G.list_top
        for n = first, last do
            local i = shown[n]
            local r = list.rows[i]
            if r.kind == "header" then
                Parts.page_heading(r.label or "", x, y)
            else
                local on = i == list.selected and selectable(r)
                local label_end, value_left = Parts.page_row(r, x, w, y, on)
                if on then
                    self.drawn.label_end, self.drawn.value_left = label_end, value_left
                end
            end
            y += row_h(r)
        end
        -- the scroll bar (by height) and the "i / n" counter (by rows)
        local total = height(1, #shown)
        local before = if first > 1 then height(1, first - 1) else 0
        self.drawn.thumb_y = Parts.thumb(x + w + G.thumb_gap, G.thumb_top, G.thumb_bottom, before, room, total)
        local count, index = 0, 0
        for _, i in ipairs(shown) do
            if selectable(list.rows[i]) then
                count += 1
                if i == list.selected then
                    index = count
                end
            end
        end
        if count > 0 then
            self.drawn.counter = Parts.page_counter(index, count)
        end
        local d = detail_of(list.rows[list.selected])
        if d ~= nil then
            local dx = (tab and tab.detail_x) or self.detail_x or (x + w + G.detail_gap)
            Parts.page_detail(d, dx)
        end
    end
    if on_top then
        local hints = {}
        if kind == "cards" then
            table.insert(hints, { "accept", "Select" })
        end
        for _, h in ipairs(self.extra_hints or {}) do
            table.insert(hints, h)
        end
        table.insert(hints, { "back", if top then "Exit" else "Back" })
        Parts.hints(hints, nil, G.hints_cap_top)
    end
end

return Page
