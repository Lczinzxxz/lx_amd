--!strict
-- VISE UI kit: parts of the game's screens (`scripts/lib/ui_kit_parts.luau`)
--
-- The pieces every screen is built from, drawn to the measured look
-- (ui_kit_look): button hints, the row highlight, rows and their values,
-- section headings, scroll bar, counter and detail text.

local Draw = require("ui_kit_draw")
local Look = require("ui_kit_look")

local Parts = {}
local C = Look.colors

-- Kept for scripts that call it: the kit's draw module says, once, when the
-- game's look is not there.
function Parts.check_look() end

-- Which button each kit action is on the pad.
local BUTTON: { [string]: string } = {
    accept = "btn_a", back = "btn_b", alt = "btn_x", extra = "btn_y",
    tab_left = "btn_lb", tab_right = "btn_rb", up = "btn_dpad", down = "btn_dpad",
    left = "btn_dpad", right = "btn_dpad", menu = "btn_menu", view = "btn_view",
}
Parts.BUTTON = BUTTON

local function button_name(action: string): string
    return BUTTON[action] or action
end

-- Words with the game's dark edge round them (hints).
local function outlined(text: string, x: number, y: number, size: number, color: { number }, align: string?)
    local o, t = Look.hints.outline, Look.hints.tracking
    for _, d in ipairs({ { -o, -o }, { o, -o }, { -o, o }, { o, o } }) do
        Draw.text(text, x + d[1], y + d[2], { size = size, face = "heavy", color = C.outline, align = align,
            capline = true, tracking = t })
    end
    Draw.text(text, x, y, { size = size, face = "heavy", color = color, align = align, capline = true, tracking = t })
end

-- Button hints, bottom right, as the game shows them: WORD (button) pairs.
-- list: { { action, label, disabled? } } (action: accept, back, alt, extra,
-- tab_left, tab_right... or a button name such as "btn_lt"). right_x: the last
-- button's right edge; cap_top: the words' cap line. Returns the left edge used.
function Parts.hints(list: { { any } }, right_x: number?, cap_top: number?): number
    local H = Look.hints
    local x = right_x or (Draw.width() - H.right)
    local cap_y = cap_top or H.cap_top
    local button_y = cap_y - (H.cap_top - H.button_top)
    local size = Draw.cap_size(H.cap, "heavy")
    for i = #list, 1, -1 do
        local h = list[i]
        local off = h.disabled == true or h[3] == true
        local word = string.upper(tostring(h[2] or ""))
        local color = if off then C.hint_off else C.text
        local name = button_name(tostring(h[1]))
        local bw, bh = Draw.button_size(name, H.button)
        Draw.icon(name, x - bw, button_y + (H.button - bh) / 2, bw, bh, if off then C.hint_off else nil)
        local right = x - bw - H.word_gap
        outlined(word, right, cap_y, size, color, "right")
        x = right - Draw.measure(word, size, "heavy", H.tracking) - H.pair_gap
    end
    return x
end

-- The game's row highlight: white, sweeping to grey on the right.
-- The game's own bar image has a word on its left: its white left part is drawn
-- plain and the image's sweep stretched over the rest (as wide as the game's).
function Parts.highlight(x: number, y: number, w: number, h: number)
    local half = w * 0.42
    Draw.rect(x, y, half + 1, h, C.text)
    if not Draw.icon("row_selected", x + half, y, w - half, h, nil, { 0.45, 0, 0.95, 1 }) then
        Draw.rect(x + half, y, w - half, h, { 110, 107, 114, 1 })
        Draw.shape("fade_right", x + half, y, w - half, h, C.text)
    end
end

-- A row's value on the right: "On"/"Off", a choice "Medium  2 / 3", a slider's
-- number, an info text. Returns the left edge it used.
function Parts.value(row: { [string]: any }, right_x: number, mid: number, color: { number }): number
    local P = Look.pause
    local size = Draw.cap_size(P.text_cap, "plain")
    local text: string? = nil
    if row.kind == "toggle" then
        text = if row.value then "On" else "Off"
    elseif row.kind == "choice" then
        local n = #(row.options or {})
        text = tostring((row.options or {})[row.index or 1] or "") .. "   " .. tostring(row.index or 1) .. " / " .. tostring(n)
    elseif row.kind == "slider" then
        local fmt = row.format or (if (row.step or 1) % 1 == 0 then "%d" else "%.1f")
        text = string.format(fmt, row.value or 0)
    elseif row.kind == "info" then
        text = if row.text ~= nil then tostring(row.text) else nil
    elseif row.badge ~= nil then
        text = tostring(row.badge)
    end
    if text == nil then
        return right_x
    end
    Draw.text(text, right_x, mid - P.text_cap / 2, { size = size, face = "plain", color = color, align = "right",
        capline = true, tracking = P.text_tracking })
    return right_x - Draw.measure(text, size, "plain", P.text_tracking)
end

-- One pause row. home: icon + words (the home list); else words with a line
-- under them (a sub-page). Returns nothing.
function Parts.pause_row(row: { [string]: any }, mid: number, selected: boolean, home: boolean)
    local P = Look.pause
    local color = if selected then C.ink else C.text
    if row.disabled then
        color = { color[1], color[2], color[3], 0.45 }
    end
    local size = Draw.cap_size(P.text_cap, "plain")
    if row.kind == "header" then
        Parts.heading(row.label, if home then P.home_text_x else P.sub_text_x, mid - P.text_cap / 2)
        return
    end
    local x = if home then P.home_text_x else P.sub_text_x
    if home and row.icon ~= nil then
        local name = tostring(row.icon)
        if selected and Draw.has_icon(name .. "_focus") then
            name ..= "_focus"
        end
        Draw.icon(name, P.icon_cx - P.icon_size / 2, mid - P.icon_size / 2, P.icon_size, P.icon_size, color)
    end
    local right = P.bar_x + P.bar_w - (P.sub_text_x - P.bar_x)
    if row.locked or (row.disabled and Draw.has_icon("lock")) then
        Draw.icon("lock", right - P.icon_size * 0.8, mid - P.icon_size * 0.4, P.icon_size * 0.8, P.icon_size * 0.8, color)
        right -= P.icon_size
    end
    local left = Parts.value(row, right, mid, color)
    Draw.text(row.label or "", x, mid - P.text_cap / 2, { size = size, face = "plain", color = color, capline = true,
        tracking = P.text_tracking, max_width = math.max(20, left - x - 12) })
    if not home and not selected then
        Draw.rect(P.line_x1, mid + P.line_dy, P.line_x2 - P.line_x1, P.line_h, C.divider)
    end
end

-- A section heading in the condensed capitals (cap line at y).
function Parts.heading(text: string, x: number, y: number, cap: number?, tracking: number?)
    local c = cap or Look.pause.text_cap
    Draw.text(string.upper(text), x, y, { size = Draw.cap_size(c, "condensed"), face = "condensed", color = C.text,
        capline = true, tracking = tracking })
end

-- A thin scroll bar: the shown part of a list (first..first+shown-1 of total).
function Parts.scrollbar(x: number, y: number, h: number, first: number, shown: number, total: number)
    if total <= shown or total <= 0 then
        return
    end
    local w = Look.u(3)
    Draw.rect(x, y, w, h, { 255, 255, 255, 0.12 })
    local bar_h = math.max(w * 4, h * shown / total)
    local at = y + (h - bar_h) * (first - 1) / math.max(1, total - shown)
    Draw.rect(x, at, w, bar_h, { 255, 255, 255, 0.55 })
end

-- "i / n" as the game writes it under a list.
function Parts.counter(i: number, n: number, x: number, y: number)
    local cap = Look.pause.text_cap * 0.8
    local size = Draw.cap_size(cap, "plain")
    local a = tostring(i)
    Draw.text(a, x, y, { size = size, face = "plain", color = C.text, capline = true })
    local w = Draw.measure(a .. "  ", size, "plain")
    Draw.text("/  " .. tostring(n), x + w, y, { size = size, face = "plain", color = { 255, 255, 255, 0.45 }, capline = true })
end

-- Detail text: a condensed title, then body text that wraps at w. Body markup:
-- **bold words** and {A} / {B} / {X} / {Y} / {LB} / {RB} button tokens.
-- Returns the height used.
function Parts.detail(title: string?, body: string?, x: number, y: number, w: number): number
    local P = Look.pause
    local yy = y
    if title ~= nil and title ~= "" then
        Parts.heading(title, x, yy, P.text_cap * 1.1)
        yy += P.text_cap * 2.6
    end
    if body == nil or body == "" then
        return yy - y
    end
    local size = Draw.cap_size(P.text_cap * 0.85, "plain")
    local line_h = Draw.line_height(size, "plain") * 1.15
    local space = Draw.measure(" ", size, "plain")
    local pen, line_y = x, yy
    for para in string.gmatch(body .. "\n", "(.-)\n") do
        local bold = false
        for word in string.gmatch(para, "%S+") do
            if Draw.full() then
                break
            end
            local token = string.match(word, "^{([%w_]+)}$")
            local text = word
            local starts = string.sub(text, 1, 2) == "**"
            if starts then
                bold = true
                text = string.sub(text, 3)
            end
            local ends = string.sub(text, -2) == "**"
            if ends then
                text = string.sub(text, 1, -3)
            end
            local face = if bold then "bold" else "plain"
            local b = if token ~= nil then "btn_" .. string.lower(token) else ""
            local bw, bh = Draw.button_size(b, line_h * 0.85)
            local ww = if token ~= nil then bw + line_h * 0.05 else Draw.measure(text, size, face)
            if pen > x and pen + ww > x + w then
                pen, line_y = x, line_y + line_h
            end
            if token ~= nil then
                Draw.icon(b, pen, line_y - line_h * 0.05 + (line_h * 0.85 - bh) / 2, bw, bh)
            else
                Draw.text(text, pen, line_y, { size = size, face = face, color = C.text })
            end
            pen += ww + space
            if ends then
                bold = false
            end
        end
        pen, line_y = x, line_y + line_h
    end
    return line_y - y
end

-- Purple pages ----------------------------------------------------------------

local G = Look.page

-- The page backdrop: the game's gradient and (unless palms is false) palm trees
-- (its own image when the game look is installed).
function Parts.backdrop(palms: boolean?)
    Draw.backdrop(0, 0, Draw.width(), Draw.height())
    if palms ~= false then
        local u = Look.u
        Draw.icon("page_background", Draw.width() - u(1904 - 600), u(560), u(1024), u(512), { 255, 255, 255, 0.85 })
    end
end

-- A slanted box (the game's tabs): top edge from x to x + w, the bottom edge
-- G.tab_skew to the left. Drawn as four bands, each a little further left.
local BANDS = 4
local function slanted(x: number, y: number, w: number, h: number, c: { number })
    local k = G.tab_skew
    for i = 0, BANDS - 1 do
        Draw.rect(x - k * (i + 0.5) / BANDS, y + h * i / BANDS, w, h / BANDS, c)
    end
end

-- Its outline: top and bottom lines and the two leaning ends.
local function slanted_edge(x: number, y: number, w: number, h: number, c: { number })
    local k = G.tab_skew
    local t = G.line_h
    local lean = math.deg(math.asin(k / h))
    Draw.rect(x, y, w, t, c)
    Draw.rect(x - k, y + h - t, w, t, c)
    Draw.rect(x - k / 2 - t / 2, y + t, t, h - t * 2, c, lean)
    Draw.rect(x + w - k / 2 - t / 2, y + t, t, h - t * 2, c, lean)
end

-- The tab bar: LB, the tab names in slanted boxes (the chosen one white), RB.
-- scroll keeps its place until the chosen tab would leave the bar. Returns the
-- new scroll. With one tab there is nothing to switch to: no LB or RB.
function Parts.tabs(names: { string }, chosen: number, scroll: number): number
    if #names > 1 then
        Draw.icon("btn_lb", G.lb_x, G.pill_y, G.pill_w, G.pill_h)
        Draw.icon("btn_rb", G.rb_x, G.pill_y, G.pill_w, G.pill_h)
    end
    local size = Draw.cap_size(G.tab_cap, "condensed")
    local xs, ws = {}, {}
    local x = 0
    for i, name in ipairs(names) do
        local w = Draw.measure(string.upper(name), size, "condensed", G.tab_tracking) + G.tab_pad
        xs[i], ws[i] = x, w
        x += w + G.tab_gap
    end
    local room = G.tabs_right - G.tabs_left
    local total = x - G.tab_gap
    if xs[chosen] ~= nil then
        if xs[chosen] - scroll < 0 then
            scroll = xs[chosen]
        elseif xs[chosen] + ws[chosen] - scroll > room then
            scroll = xs[chosen] + ws[chosen] - room
        end
    end
    scroll = math.clamp(scroll, 0, math.max(0, total - room))
    Draw.clip({ G.tabs_left - G.tab_skew, G.tab_y, room + G.tab_skew, G.tab_h })
    -- fade only the end that has more tabs past it
    local far = Draw.width() * 4
    local fl = if scroll > 0.5 then G.tabs_left - G.tab_skew else -far
    local fr = if total - scroll > room + 0.5 then G.tabs_right + 1 else far
    Draw.fade_x(fl, fr, G.tabs_fade)
    for i, name in ipairs(names) do
        local bx = G.tabs_left + xs[i] - scroll
        local on = i == chosen
        if on then
            slanted(bx, G.tab_y + G.line_h, ws[i], G.tab_h - G.line_h * 2, C.text)
        else
            slanted(bx, G.tab_y, ws[i], G.tab_h, C.tab_fill)
            slanted_edge(bx, G.tab_y, ws[i], G.tab_h, C.tab_edge)
        end
        Draw.text(string.upper(name), bx + G.tab_text_x, G.tab_cap_top, { size = size, face = "condensed",
            color = if on then C.ink else C.text, capline = true, tracking = G.tab_tracking })
    end
    Draw.fade_x(nil)
    Draw.clip(nil)
    return scroll
end

-- A heading in a page list (block top y).
function Parts.page_heading(text: string, x: number, y: number)
    Parts.heading(text, x + G.title_x - G.list_x, y + G.head_cap_top, G.head_cap, G.head_tracking)
end

local function plain(text: string, x: number, mid: number, color: { number }, align: string?): number
    local size = Draw.cap_size(G.text_cap, "plain")
    Draw.text(text, x, mid - G.text_cap / 2, { size = size, face = "plain", color = color, align = align,
        capline = true, tracking = G.text_tracking })
    return Draw.measure(text, size, "plain", G.text_tracking)
end

-- A page row's value, right-aligned to right (the switch's right edge).
-- Returns the left edge it used.
function Parts.page_value(row: { [string]: any }, right: number, mid: number, color: { number }): number
    if row.kind == "toggle" then
        local x = right - G.switch_w
        local y = mid - G.switch_h / 2
        Draw.round_rect(x, y, G.switch_w, G.switch_h, G.switch_h / 2, C.part_edge)
        local inset = Look.u(1.5)
        Draw.round_rect(x + inset, y + inset, G.switch_w - inset * 2, G.switch_h - inset * 2, G.switch_h / 2 - inset,
            if row.value then C.pink else C.part_edge)
        if not row.value then
            Draw.round_rect(x + inset, y + inset, G.switch_w - inset * 2, G.switch_h - inset * 2,
                G.switch_h / 2 - inset, C.switch_off)
            Draw.round_rect(x + inset * 2, y + inset * 2, G.switch_w - inset * 4, G.switch_h - inset * 4,
                G.switch_h / 2 - inset * 2, C.part_edge)
        end
        local ring = G.knob + Look.u(2)
        local kx = if row.value then right - G.switch_knob_on else x + G.switch_knob_off
        Draw.shape("circle", kx - ring / 2, mid - ring / 2, ring, ring, C.part_edge)
        Draw.shape("circle", kx - G.knob / 2, mid - G.knob / 2, G.knob, G.knob, C.text)
        local word = if row.value then "On" else "Off"
        local wx = x - G.switch_gap
        return wx - plain(word, wx, mid, color, "right")
    elseif row.kind == "choice" then
        local n = #(row.options or {})
        local a = G.arrow
        Draw.icon("arrow_right", right - G.arrow_right, mid - a / 2, a, a, color)
        Draw.icon("arrow_left", right - G.arrow_left, mid - a / 2, a, a, color)
        plain(tostring(n), right - G.choice_total_right, mid, color, "right")
        plain("/", right - G.choice_slash_right, mid, color, "center")
        local iw = plain(tostring(row.index or 1), right - G.choice_index_right, mid, color, "right")
        local wx = right - G.choice_index_right - iw - G.choice_gap
        local word = tostring((row.options or {})[row.index or 1] or "")
        return wx - plain(word, wx, mid, color, "right")
    elseif row.kind == "slider" then
        local x = right - G.slider_x_right
        local y = mid - G.slider_h / 2
        local lo, hi = row.min or 0, row.max or 1
        local f = if hi > lo then math.clamp(((row.value or lo) - lo) / (hi - lo), 0, 1) else 0
        local w = G.slider_w
        Draw.rect(x, y, w, G.slider_h, C.part_edge)
        local e = G.line_h
        local fill = (w - e * 2) * f
        Draw.rect(x + e, y + e, fill, G.slider_h - e * 2, C.pink)
        local nx = math.clamp(x + e + fill - G.nub_w + e, x, x + w - G.nub_w)
        Draw.rect(nx, mid - G.nub_h / 2 - e, G.nub_w, G.nub_h + e * 2, C.part_edge)
        Draw.rect(nx + e, mid - G.nub_h / 2, G.nub_w - e * 2, G.nub_h, C.pink)
        local fmt = row.format or (if (row.step or 1) % 1 == 0 then "%d" else "%.1f")
        plain(string.format(fmt, row.value or 0), right - G.slider_val_right, mid, color, "right")
        return x
    elseif row.kind == "info" and row.text ~= nil then
        local t = tostring(row.text)
        return right - plain(t, right, mid, color, "right")
    elseif row.badge ~= nil then
        local t = tostring(row.badge)
        return right - plain(t, right, mid, color, "right")
    end
    return right
end

-- One page row in the box x..x+w with its top at y (the line under it at the
-- bottom). Returns where its words end and where its value starts.
function Parts.page_row(row: { [string]: any }, x: number, w: number, y: number, selected: boolean): (number, number)
    local mid = y + G.pitch / 2
    if selected then
        Parts.highlight(x, y, w, G.bar_h)
    end
    local off = row.locked == true or row.disabled == true
    local color = if selected then C.ink elseif off then C.off else C.text
    local right = x + w - G.value_right
    local left = Parts.page_value(row, right, mid, color)
    local tx = G.text_x - G.list_x + x
    if row.locked == true then
        Draw.icon("lock", x + G.lock_x, mid - G.lock / 2, G.lock, G.lock, color)
        tx = G.lock_text_x - G.list_x + x
    elseif row.icon ~= nil then
        local s = G.icon_size
        Draw.icon(tostring(row.icon), G.icon_cx - G.list_x + x - s / 2, mid - s / 2, s, s)
        tx = G.icon_text_x - G.list_x + x
    end
    local size = Draw.cap_size(G.text_cap, "plain")
    local room = math.max(Look.u(20), left - tx - G.choice_gap)
    local lw = Draw.text(row.label or "", tx, mid - G.text_cap / 2, { size = size, face = "plain", color = color,
        capline = true, tracking = G.text_tracking, max_width = room })
    return tx + lw, left
end

-- The lines under page rows (drawn before the highlight covers one).
function Parts.page_line(x: number, w: number, y: number, fade: number?)
    -- fade: the part of the width (0..1) after which the lines fade out
    local solid = w * (fade or 1)
    for i, c in ipairs({ C.list_line, C.list_line2 }) do
        local ly = y + G.bar_h + G.line_h * (i - 1)
        Draw.rect(x, ly, solid, G.line_h, c)
        if solid < w then
            Draw.shape("fade_right", x + solid, ly, w - solid, G.line_h, c)
        end
    end
end

-- The detail of a row on the right: a condensed title (with an icon), the pink
-- rule fading out, the body (**bold**, {A} buttons) and an info box.
function Parts.page_detail(d: { [string]: any }, x: number)
    local tx = x
    if d.icon ~= nil then
        Draw.icon(tostring(d.icon), x + Look.u(11), G.detail_cap_top - Look.u(5), G.detail_icon, G.detail_icon * 1.1)
        tx = x + G.detail_icon_gap
    end
    if d.title ~= nil then
        Parts.heading(tostring(d.title), tx, G.detail_cap_top, G.detail_cap, G.head_tracking)
    end
    Draw.rect(x, G.rule_y, G.rule_solid, G.rule_h, C.pink)
    Draw.shape("fade_right", x + G.rule_solid, G.rule_y, G.rule_w - G.rule_solid, G.rule_h, C.pink)
    local bottom = G.rule_y
    if d.body ~= nil then
        bottom = G.body_cap_top + Parts.body(tostring(d.body), x, G.body_cap_top, Draw.width() - G.body_right - x)
    end
    if d.box ~= nil then
        Parts.info_box(d.box, x, math.max(Look.u(608), bottom + G.body_pitch), G.detail_w + Look.u(18))
    end
end

-- Body text placed by cap line: wraps at w, **bold** words, {A} buttons.
-- Returns the height used.
function Parts.body(text: string, x: number, cap_top: number, w: number, tracking: number?): number
    local track = tracking or G.text_tracking
    local size = Draw.cap_size(G.body_cap, "plain")
    local pitch = G.body_pitch
    local space = Draw.measure(" ", size, "plain")
    local pen, line = x, 0
    local button = G.body_button
    for para in string.gmatch(text .. "\n", "(.-)\n") do
        local bold = false
        local words = 0
        for word in string.gmatch(para, "%S+") do
            if Draw.full() then
                break
            end
            words += 1
            local token = string.match(word, "^{([%w_]+)}$")
            local t = word
            local starts = string.sub(t, 1, 2) == "**"
            if starts then
                bold = true
                t = string.sub(t, 3)
            end
            local ends = string.sub(t, -2) == "**"
            if ends then
                t = string.sub(t, 1, -3)
            end
            local face = if bold then "bold" else "plain"
            local name = if token == nil then "" elseif Draw.has_icon(token) then token else "btn_" .. string.lower(token)
            local bw, bh = Draw.button_size(name, button)
            local ww = if token ~= nil then bw else Draw.measure(t, size, face, track)
            if pen > x and pen + ww > x + w then
                pen, line = x, line + 1
            end
            local y = cap_top + line * pitch
            if token ~= nil then
                Draw.icon(name, pen, y + G.body_cap / 2 - bh / 2, bw, bh)
            else
                Draw.text(t, pen, y, { size = size, face = face, color = C.text, capline = true, tracking = track })
            end
            pen += ww + space
            if ends then
                bold = false
            end
        end
        pen, line = x, line + (if words > 0 then 1 else 1)
    end
    return (line - 1) * pitch + G.body_cap
end

-- The game's dark info box (the QR code box on Settings > Account): a picture
-- on the left, words (and a pink link) beside it.
function Parts.info_box(b: { [string]: any }, x: number, y: number, w: number): number
    local pad, img = G.box_pad, G.box_image
    local h = img + pad * 2
    Draw.rect(x, y, w, h, C.box)
    local tx = x + pad
    if b.image ~= nil then
        local name = tostring(b.image)
        if Draw.has_icon(name) then
            Draw.icon(name, x + pad, y + pad, img, img)
        else
            local p = Draw.picture(name)
            if p ~= nil then
                Draw.image(p, x + pad, y + pad, img, img)
            end
        end
        tx = x + pad + img + G.box_text_gap
    end
    local size = Draw.cap_size(G.body_cap, "plain")
    local lines = 0
    local cap_y = y + pad + Look.u(37)
    if b.text ~= nil then
        local gap = G.body_pitch - Draw.line_height(size, "plain")
        local _, th = Draw.text(tostring(b.text), tx, cap_y, { size = size, face = "plain", color = C.text,
            capline = true, tracking = G.text_tracking, wrap = x + w - pad - tx, line_gap = gap })
        -- every line the text took (wrapped or on its own line), so a link goes below them all
        lines += math.max(1, math.floor((th + gap) / G.body_pitch + 0.5))
    end
    if b.link ~= nil then
        Draw.text(tostring(b.link), tx, cap_y + G.body_pitch * lines, { size = size, face = "plain", color = C.pink,
            capline = true, tracking = G.text_tracking })
    end
    return h
end

-- A scroll bar thumb (no track, as the game draws it) for a list whose shown
-- part runs from first to first + shown of total (in any unit). Returns the
-- thumb's top (c: its colour, default the Settings one).
function Parts.thumb(x: number, top: number, bottom: number, first: number, shown: number, total: number,
    c: { number }?): number?
    if total <= shown or total <= 0 then
        return nil
    end
    local h = bottom - top
    local len = math.max(G.thumb_w * 3, h * shown / total)
    local at = top + (h - len) * math.clamp(first / math.max(1, total - shown), 0, 1)
    Draw.round_rect(x, at, G.thumb_w, len, G.thumb_w / 2, c or C.thumb)
    return at
end

-- "6 / 25" under a page list (or at x, cap_top, gap). Returns the text it drew.
function Parts.page_counter(i: number, n: number, at_x: number?, cap_top: number?, gap: number?): string
    local size = Draw.cap_size(G.counter_cap, "plain")
    local a = tostring(i)
    local x = at_x or G.counter_x
    local y = cap_top or G.counter_cap_top
    Draw.text(a, x, y, { size = size, face = "plain", color = C.text, capline = true })
    local g = gap or G.counter_gap
    x += Draw.measure(a, size, "plain") + g
    Draw.text("/", x, y, { size = size, face = "plain", color = C.counter_off, capline = true })
    x += Draw.measure("/", size, "plain") + g
    Draw.text(tostring(n), x, y, { size = size, face = "plain", color = C.counter_off, capline = true })
    return a .. " / " .. tostring(n)
end

return Parts
