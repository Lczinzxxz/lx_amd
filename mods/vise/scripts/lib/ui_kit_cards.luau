--!strict
-- VISE UI kit: the map section's pages (`scripts/lib/ui_kit_cards.luau`)
--
-- UI.page{ bar = "top", tabs = ... } as the game's pause map section draws it:
-- no title, the tab names in a dark bar at the top (LB / RB or Q / E), and
-- besides a page's rows three more kinds of tab:
--   { name, cards = { { label, image, crop?, on_select? } } }  picture cards;
--       Left / Right pick one, A calls its on_select(card, page)
--   { name, sheet = { title?, rows = { { label, value, icon? } } }, image? }
--       a stats sheet (Up / Down scroll it), a picture on its left
--   { name, filters = { names }, rows = { { text, filter? } }, empty? }
--       a log: the filters as a list on the left, their entries on the right
-- A card's image (and a sheet's) is a kit image name or a picture file under
-- the scripts folder; crop = { u1, v1, u2, v2 } shows part of a picture.

local Draw = require("ui_kit_draw")
local Input = require("ui_kit_input")
local Look = require("ui_kit_look")
local Parts = require("ui_kit_parts")

local Cards = {}
local M = Look.map
local G = Look.page
local C = Look.colors

local function log_error(where: string, err: any)
    if vise and vise.log then
        vise.log("ui_kit: " .. where .. " failed: " .. tostring(err))
    end
end

-- The tab kind of a tab spec: "cards", "sheet", "filters" or "rows".
function Cards.kind(t: { [string]: any }): string
    if t.cards ~= nil then
        return "cards"
    elseif t.sheet ~= nil then
        return "sheet"
    elseif t.filters ~= nil then
        return "filters"
    end
    return "rows"
end

-- An image in x, y, w, h: a kit image (cut to fill the box, keeping its shape)
-- or a picture file (stretched, or the crop given). fit = "contain" keeps all of
-- a kit image inside the box instead, standing on its foot.
local function picture(image: any, x: number, y: number, w: number, h: number, crop: { number }?, fit: string?)
    if image == nil then
        return
    end
    local name = tostring(image)
    if Draw.has_icon(name) then
        local iw, ih = Draw.icon_size(name)
        if crop == nil and iw ~= nil and ih ~= nil and iw > 0 and ih > 0 then
            if fit == "contain" then
                local s = math.min(w / iw, h / ih)
                local dw, dh = iw * s, ih * s
                Draw.icon(name, x + (w - dw) / 2, y + h - dh, dw, dh)
                return
            end
            local want = w / h
            local have = iw / ih
            if have > want then
                local f = want / have
                crop = { (1 - f) / 2, 0, (1 + f) / 2, 1 }
            else
                local f = have / want
                crop = { 0, (1 - f) / 2, 1, (1 + f) / 2 }
            end
        end
        Draw.icon(name, x, y, w, h, nil, crop)
        return
    end
    local p = Draw.picture(name)
    if p ~= nil then
        Draw.image(p, x, y, w, h, nil, crop)
    end
end

-- The bar at the top: LB, the tab names (the chosen one pink, underlined), RB,
-- all centred.
function Cards.bar(names: { string }, chosen: number)
    local W = Draw.width()
    Draw.rect(0, 0, W, M.bar_h, M.bar_fill)
    Draw.shape("fade_down", 0, 0, W, M.bar_h, M.bar_shade)
    Draw.rect(0, M.bar_h, W, M.bar_line_h, M.bar_line)
    local size = Draw.cap_size(M.tab_cap, "condensed")
    local widths: { number } = {}
    local total = 0
    for i, n in ipairs(names) do
        widths[i] = Draw.measure(string.upper(n), size, "condensed", M.tab_tracking)
        total += widths[i]
    end
    total += M.tab_gap * math.max(0, #names - 1)
    local x = (W - (M.pill_w * 2 + M.pill_gap + M.pill_gap_r + total)) / 2
    Draw.icon("btn_lb", x, M.pill_y, M.pill_w, M.pill_h)
    x += M.pill_w + M.pill_gap
    for i, n in ipairs(names) do
        local on = i == chosen
        Draw.text(string.upper(n), x, M.tab_cap_top, { size = size, face = "condensed",
            color = if on then C.pink else M.text, capline = true, tracking = M.tab_tracking })
        if on then
            Draw.shape("fade_mid", x - M.underline_out, M.underline_y, widths[i] + M.underline_out * 2,
                M.underline_h, M.underline)
        end
        x += widths[i] + M.tab_gap
    end
    Draw.icon("btn_rb", x - M.tab_gap + M.pill_gap_r, M.pill_y, M.pill_w, M.pill_h)
end

-- Cards ------------------------------------------------------------------------

function Cards.update_cards(page: any, tab: any)
    local n = #tab.cards
    if n == 0 then
        return
    end
    if Input.pressed("left") then
        tab.at = math.max(1, tab.at - 1)
    end
    if Input.pressed("right") then
        tab.at = math.min(n, tab.at + 1)
    end
    if Input.pressed("accept") then
        local c = tab.cards[tab.at]
        if c ~= nil and c.on_select ~= nil then
            local ok, err = pcall(c.on_select, c, page)
            if not ok then
                log_error("card on_select", err)
            end
        end
    end
end

local function card(c: { [string]: any }, x: number, y: number, chosen: boolean)
    local w, h = M.card_w, M.card_h
    picture(c.image, x, y, w, h, c.crop)
    -- the name strip: solid on its left, the picture showing through on its right
    local sy = y + M.strip_top
    local sh = h - M.strip_top
    local solid = w * M.strip_solid
    Draw.rect(x, sy, solid, sh, M.strip)
    Draw.rect(x + solid, sy, w - solid, sh, M.strip_far)
    Draw.shape("fade_right", x + solid, sy, w - solid, sh, M.strip)
    Draw.text(string.upper(tostring(c.label or "")), x + M.label_x, sy + M.label_cap_top, {
        size = Draw.cap_size(M.label_cap, "condensed"), face = "condensed", color = C.text, capline = true,
        tracking = M.label_tracking, max_width = w - M.label_x * 2 })
    if chosen then
        local b = M.border
        Draw.frame(x - b, y - b, w + b * 2, h + b * 2, b, M.border_color)
    end
end

function Cards.draw_cards(page: any, tab: any)
    local W = Draw.width()
    local n = #tab.cards
    if n == 0 then
        return
    end
    tab.at = math.clamp(tab.at, 1, n)
    -- the row moves only to keep the chosen card on the screen
    local left = M.card_x + (tab.at - 1) * M.card_pitch - tab.scroll
    if left + M.card_w > W - M.card_x then
        tab.scroll += left + M.card_w - (W - M.card_x)
    elseif left < M.card_x then
        tab.scroll -= M.card_x - left
    end
    tab.scroll = math.max(0, tab.scroll)
    for i, c in ipairs(tab.cards) do
        local x = M.card_x + (i - 1) * M.card_pitch - tab.scroll
        if x + M.card_w + M.border >= 0 and x - M.border <= W then
            card(c, x, M.card_y, i == tab.at)
        end
        if i == tab.at then
            page.drawn.card_x, page.drawn.card_w = x, M.card_w
        end
    end
    page.drawn.counter = Parts.page_counter(tab.at, n, M.counter_x, M.counter_cap_top, M.counter_gap)
end

-- The sheet ----------------------------------------------------------------------

local function sheet_rows(tab: any): { any }
    return (tab.sheet and tab.sheet.rows) or {}
end

-- How many whole rows fit under the rule.
local function sheet_room(): number
    return math.max(1, math.floor((M.sheet_bottom - M.sheet_top) / M.sheet_pitch + 0.01))
end

function Cards.update_sheet(_page: any, tab: any)
    local n = #sheet_rows(tab)
    local most = math.max(1, n - sheet_room() + 1)
    if Input.pressed("up") then
        tab.first = math.max(1, tab.first - 1)
    end
    if Input.pressed("down") then
        tab.first = math.min(most, tab.first + 1)
    end
end

local function sheet_row(r: { [string]: any }, y: number, alpha: number)
    local size = Draw.cap_size(M.row_cap, "condensed")
    local color = { M.text[1], M.text[2], M.text[3], alpha }
    local cap_y = y + M.row_cap_top
    local right = M.sheet_right - M.value_right
    if r.icon ~= nil then
        local s = M.icon
        Draw.icon(tostring(r.icon), right - s + Look.u(2), cap_y + M.row_cap / 2 - s / 2, s, s,
            { 255, 255, 255, alpha })
        right -= s + M.icon_gap
    end
    local vw = 0
    if r.value ~= nil then
        vw = Draw.measure(string.upper(tostring(r.value)), size, "condensed", M.row_tracking)
        Draw.text(string.upper(tostring(r.value)), right, cap_y, { size = size, face = "condensed", color = color,
            capline = true, tracking = M.row_tracking, align = "right" })
    end
    Draw.text(string.upper(tostring(r.label or "")), M.sheet_x + Look.u(1), cap_y, { size = size,
        face = "condensed", color = color, capline = true, tracking = M.row_tracking,
        max_width = math.max(Look.u(20), right - vw - M.sheet_x - G.choice_gap) })
end

function Cards.draw_sheet(page: any, tab: any)
    local s = tab.sheet or {}
    picture(tab.image or s.image, M.image_x, M.image_y, M.image_w, M.image_h, nil, "contain")
    if s.title ~= nil then
        Parts.heading(tostring(s.title), M.sheet_x, M.title_cap_top, M.title_cap, M.title_tracking)
    end
    Draw.rect(M.sheet_x, M.rule_y, M.rule_solid, M.rule_h, M.rule)
    Draw.shape("fade_right", M.sheet_x + M.rule_solid, M.rule_y, M.rule_w - M.rule_solid, M.rule_h, M.rule)
    local rows = sheet_rows(tab)
    local room = sheet_room()
    tab.first = math.clamp(tab.first, 1, math.max(1, #rows - room + 1))
    local y = M.sheet_top
    local last = math.min(#rows, tab.first + room)
    for i = tab.first, last do
        -- the row past the bottom shows faded when there are more
        local extra = i == tab.first + room
        if extra and y + M.sheet_pitch > Draw.height() then
            break
        end
        if not extra then
            Draw.rect(M.sheet_x, y + M.sheet_pitch, M.sheet_right - M.sheet_x, Look.u(1), M.line)
        end
        sheet_row(rows[i], y, if extra then M.faded else 1)
        y += M.sheet_pitch
    end
    Parts.thumb(M.thumb_x, M.thumb_top, M.thumb_bottom, tab.first - 1, room, #rows, M.thumb)
    page.drawn.sheet_first = tab.first
end

-- The log ------------------------------------------------------------------------

-- The log's entries under the chosen filter (the first filter shows them all).
local function entries(tab: any): { any }
    local list = tab.list
    local chosen = if list ~= nil then list.selected else 1
    local out = {}
    local name = tab.filters[chosen]
    for _, e in ipairs(tab.rows or {}) do
        if chosen == 1 or e.filter == name then
            table.insert(out, e)
        end
    end
    return out
end

function Cards.filter_rows(t: { [string]: any }): { any }
    local rows = {}
    for _, name in ipairs(t.filters) do
        table.insert(rows, { kind = "action", label = tostring(name) })
    end
    return rows
end

function Cards.draw_filters(page: any, tab: any)
    local list = tab.list
    -- as many filters as fit; scrolled so the chosen one is among them
    local room = math.max(1, math.floor((G.list_bottom - M.filter_top) / G.pitch) + 1)
    local first = math.clamp(list.first or 1, 1, math.max(1, #list.rows - room + 1))
    if list.selected < first then
        first = list.selected
    elseif list.selected > first + room - 1 then
        first = list.selected - room + 1
    end
    first = math.max(1, first)
    list.first = first
    local last = math.min(#list.rows, first + room - 1)
    local y = M.filter_top
    for _ = first, last do
        Parts.page_line(M.filter_x, M.filter_w, y, M.filter_fade)
        y += G.pitch
    end
    y = M.filter_top
    for i = first, last do
        Parts.page_row(list.rows[i], M.filter_x, M.filter_w, y, i == list.selected)
        y += G.pitch
    end
    local x = M.log_x
    Draw.rect(x, M.log_line_y, M.log_line_solid, M.log_line_h, M.log_line)
    Draw.shape("fade_right", x + M.log_line_solid, M.log_line_y, M.log_line_w - M.log_line_solid, M.log_line_h,
        M.log_line)
    local shown = entries(tab)
    local w = Draw.width() - G.body_right - x
    local cap = M.log_cap_top
    if #shown == 0 then
        Draw.text(tostring(tab.empty or "No recent entries to display here"), x + Look.u(1), cap, {
            size = Draw.cap_size(M.empty_cap, "plain"), face = "plain", color = C.text, capline = true, max_width = w })
    end
    for _, e in ipairs(shown) do
        if cap > Draw.height() - G.body_pitch * 3 then
            break
        end
        cap += Parts.body(tostring(e.text or ""), x + Look.u(1), cap, w, 0) - G.body_cap + G.body_pitch * 2
    end
    page.drawn.entries = #shown
end

return Cards
