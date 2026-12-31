--!strict
-- VISE UI kit: the game's measured look (`scripts/lib/ui_kit_look.luau`)
--
-- Every size, place and colour of the kit's screens, measured on the game's own
-- screens (VI 1.0.2.1, a 1904x1041 window, 2026-12-10). Values are given in
-- those reference pixels, each with the pixel it came from, and turned into the
-- kit's UI units (1080 high) by u(). Left-hand parts are placed from the left
-- edge, the button hints from the right edge.

local Look = {}

local REF_H = 1041
local K = 1080 / REF_H
local function u(v: number): number
    return v * K
end
Look.u = u

-- Colours as the kit takes them: r, g, b in 0..255, a in 0..1.
local function rgb(r: number, g: number, b: number, a: number?): { number }
    return { r, g, b, a or 1 }
end

Look.colors = {
    text = rgb(249, 249, 249), -- row words, hint words (pause-main 1790,999)
    ink = rgb(32, 32, 44), -- words on the highlight (as the panel)
    panel = rgb(32, 32, 44, 0.96), -- pause side panel (pause-main 5,100: 32,32,44)
    divider = rgb(255, 255, 255, 0.13), -- sub-page row lines (game-subpage 300,332: 72,70,80 over 38,37,48)
    footer = rgb(134, 134, 140), -- "Build ..." (game-subpage 200,996)
    footer_rule = rgb(255, 255, 255, 0.16), -- game-subpage 200,956: 68,68,77
    hint_off = rgb(103, 103, 103), -- a hint that does nothing now (settings 1430,999)
    outline = rgb(2, 2, 4), -- the dark edge round hint words (pause-main 1500,1000)
    logo = rgb(255, 134, 174), -- VI logo pink (index_options_main)
    pink = rgb(253, 138, 180), -- sliders, switches, the detail rule (settings 700,328)
    part_edge = rgb(37, 34, 47), -- the dark edge round sliders and switches (settings 927,394)
    tab_fill = rgb(255, 255, 255, 0.09), -- a tab's box (settings 226,78: 116,81,121 over 102,64,107)
    tab_edge = rgb(255, 255, 255, 0.2), -- its outline (settings 224,78 / 300,74)
    list_line = rgb(255, 255, 255, 0.2), -- line under a page row (settings 500,294: 124,94,130)
    list_line2 = rgb(255, 255, 255, 0.07), -- and its softer second pixel (500,295)
    off = rgb(165, 163, 166), -- a locked row's words (settings-account 300,330)
    counter_off = rgb(255, 255, 255, 0.45), -- "/ 25" under a list
    thumb = rgb(255, 255, 255, 0.22), -- the scroll bar (settings 972,300: 148,108,147 over 124,72,122)
    switch_off = rgb(255, 255, 255, 0.3), -- a switch that is off (settings-audio)
    box = rgb(32, 32, 44), -- the info box under a detail (settings-account 1200,700)
}

-- Pause screens: the home (logo, icon rows) and sub-pages (title, rows with lines).
local P = {
    panel_w = u(540), -- panel edge 539/540 (pause-main y=500)
    dim = rgb(0, 0, 0, 0.5), -- the world when the game's pause look (HUD_PauseMenu: exposure -1) can't play
    -- the VI logo image (260x256, ink 1..250 x 34..221) drawn over 33..153 x 45..132
    logo = { x = u(32.5), y = u(28.8), w = u(123.8), h = u(121.9) },
    bar_x = u(33), -- highlight 33..507 x 209..268 (pause-main)
    bar_w = u(475),
    bar_h = u(60),
    text_cap = u(17), -- row capitals ("Game" G: 300..316)
    text_tracking = u(0.9), -- rows' letter spacing ("Photo Studio" 155 px wide)
    title_tracking = u(1.6), -- titles' letter spacing ("GAME" 82 px wide)
    -- home: rows of icon + words, 69.5 apart; the first row's middle at 238.5
    home_mid1 = u(238.5),
    home_pitch = u(69.5),
    home_text_x = u(88), -- "Map" ink from 90, "Game" 90 (less the letters' side bearing)
    icon_cx = u(63), -- icons 50..76 (64x64 images, ink 6..57: drawn 32 high)
    icon_size = u(32),
    -- sub-page: a title, rows of words 61.5 apart with a line under each
    sub_mid1 = u(240.5), -- highlight 211..270 (pause-game-subpage)
    sub_pitch = u(61.5), -- "Load Game" 294, "New Game" 355
    sub_text_x = u(49), -- "Load Game" ink from 51
    line_x1 = u(32), -- lines 32..539 at 332 and 394
    line_x2 = u(539),
    line_dy = u(31), -- a row's line below its middle (301.5 -> 332)
    line_h = u(1.5),
    title_x = u(33), -- "GAME" ink 35..117 x 43..74
    title_cap_top = u(43),
    title_cap = u(32),
    footer_rule_y = u(956), -- game-subpage 956
    footer_x = u(33), -- "Build 930.048.020" 35..247 x 980..997
    footer_cap_top = u(980),
    footer_cap = u(17),
    rows_bottom = u(930), -- rows end above the footer
}
Look.pause = P

-- The top of the highlight for the n-th shown row.
function P.bar_y(n: number, home: boolean): number
    return P.row_mid(n, home) - P.bar_h / 2
end

function P.row_mid(n: number, home: boolean): number
    if home then
        return P.home_mid1 + (n - 1) * P.home_pitch
    end
    return P.sub_mid1 + (n - 1) * P.sub_pitch
end

-- How many rows fit above the footer.
function P.max_rows(home: boolean): number
    local first = if home then P.home_mid1 else P.sub_mid1
    local pitch = if home then P.home_pitch else P.sub_pitch
    return math.max(1, math.floor((P.rows_bottom - first) / pitch) + 1)
end

-- Button hints, bottom right: WORD (button) pairs from the right edge.
-- Purple pages (Settings, Help): a title, a tab bar, a list with headings on the
-- left, the detail of the highlighted row on the right. Measured on
-- settings-gameplay-choice-row.png and help-list-detail.png (1904x1041).
local G = {
    title_x = u(33), -- "SETTINGS" ink 34..144 x 32..56
    title_cap_top = u(32),
    title_cap = u(25),
    title_tracking = u(0.35), -- "SETTINGS" 111 px wide
    -- LB / RB pills either side of the tabs (ink 34..61 / 997..1024 x 83..97)
    lb_x = u(33), rb_x = u(996), pill_y = u(82), pill_w = u(30), pill_h = u(17),
    -- the tabs: slanted boxes 74..107, words in condensed capitals 82..99
    tab_y = u(74), tab_h = u(34), tab_cap_top = u(82), tab_cap = u(18),
    -- words in a box (at its top edge): ink 14 in, the box 20 past the ink; the
    -- condensed letters' own side room taken off
    tab_text_x = u(11.4), tab_pad = u(30),
    tab_gap = u(5), tab_skew = u(3), -- boxes 219 | 224; the bottom edge 3 px left of the top
    tab_tracking = u(0.5), -- "GAMEPLAY" 89 px wide
    tabs_left = u(80), tabs_right = u(978), tabs_fade = u(60), -- where tabs show; faded near the ends
    -- the list: rows 66 apart with a line under each, headings in 90
    list_x = u(32), list_w = u(929), -- highlight 32..960 (settings), 32..729 (help)
    list_top = u(138), list_bottom = u(800),
    pitch = u(66), bar_h = u(65), -- lines at 294, 360 ..; highlight 559..623 above the line at 624
    text_x = u(49), -- "Targeting" ink from 50
    icon_cx = u(66), icon_size = u(24), icon_text_x = u(92), -- help rows with an icon (56..76, words from 95)
    text_cap = u(17),
    text_tracking = u(0.9),
    head_h = u(91), head_cap_top = u(49), head_cap = u(24), -- "COMBAT" 187..210, block 138..228
    head_tracking = u(1.1), -- "COMBAT" 95, "MOVEMENT" 126, "COVER SELECTION" 209 px wide
    line_h = u(1),
    -- values, right-aligned to 926 (switch 866..927, ">" 917..925)
    value_right = u(33), -- from the list's right edge (the switch ends 927)
    switch_w = u(62), switch_h = u(28), knob = u(19), switch_gap = u(26), -- "On" 807..837
    switch_knob_on = u(16), switch_knob_off = u(17),
    -- the game's arrow images (64 square, ink 20..43 x 12..51) drawn 27.2 square:
    -- ">" ink 917..925 x 584..600, "<" 880..889
    arrow = u(27.2), arrow_right = u(19.5), arrow_left = u(56.1),
    choice_gap = u(22), -- from 926: 840, 805.5, 779; words 26 before the index
    choice_total_right = u(88), choice_slash_right = u(122), choice_index_right = u(148),
    slider_w = u(181), slider_h = u(13), slider_right = u(81), nub_w = u(5), nub_h = u(17), -- 665..845, nub 841..845
    slider_num_right = u(22), -- "4" ends at 904
    slider_x_right = u(263), slider_val_right = u(23),
    lock = u(30.6), lock_x = u(16.3), lock_text_x = u(82), -- the lock image (ink 14..49 x 8..53) as 55..71 x 317..338
    -- scroll bar 8 px right of the list (969..976), the thumb from 168
    thumb_gap = u(8), thumb_w = u(8), thumb_top = u(168), thumb_bottom = u(790),
    -- "6 / 25" under the list: 36..48, "/" 69..75, "25" 97..121; caps 839..856
    counter_x = u(35), counter_cap_top = u(839), counter_cap = u(17), counter_gap = u(18.5),
    -- the detail of the highlighted row
    detail_gap = u(209), -- 961 -> 1170 (settings)
    detail_w = u(690), -- to 1860
    detail_cap_top = u(187), detail_cap = u(24),
    detail_icon = u(30), detail_icon_gap = u(60), -- help: pin 1205..1234, title from 1254
    rule_y = u(228), rule_h = u(2), rule_solid = u(227), rule_w = u(710), -- pink to 1397, gone by 1880
    body_cap_top = u(262), body_cap = u(17), body_pitch = u(37),
    body_right = u(54), -- body lines end before 1850 (settings and help)
    body_button = u(29), -- a button in body text (help: 1272..1300)
    -- the info box under a detail (settings-account: 984..1878 x 608..787)
    box_pad = u(25), box_image = u(130), box_text_gap = u(32),
    hints_cap_top = u(991),
}
Look.page = G

-- The map section's pages (map-section-cards, -stats-sheet, -filter-list):
-- the tab names in a dark bar at the top, picture cards, a stats sheet, a log.
local M = {
    -- the bar: 0..88, (31,32,44) at 0.9 at the top to 0.8 at its foot, a darker
    -- line at 88
    bar_h = u(88), bar_fill = rgb(31, 32, 44, 0.8), bar_shade = rgb(31, 32, 44, 0.5),
    bar_line_h = u(1), bar_line = rgb(31, 32, 44, 0.91),
    text = rgb(230, 230, 230), -- the bar's names, sheet rows (cards 1000,48; sheet 1205,288)
    -- names: "MAP" 904..945 x 38..58, 49 apart; LB 619..646 x 41..55, RB 1257..1284
    tab_cap = u(21), tab_cap_top = u(38), tab_gap = u(45), tab_tracking = u(1.1),
    pill_w = u(30), pill_h = u(17), pill_y = u(40), pill_gap = u(49), pill_gap_r = u(50),
    -- under the chosen name: pink, 2 px at 68, fading to both ends (1096..1214)
    underline_y = u(68), underline_h = u(2), underline_out = u(6), underline = rgb(253, 138, 180, 0.62),
    -- cards: pictures 35.5..511.5 x 172.5..868.5, 492 apart; the chosen one in a
    -- 3 px white frame outside it; the name strip from 797 (opaque on its left,
    -- the picture showing through on its right); "STATS" 54..123 x 819..843
    card_x = u(35.5), card_y = u(172.5), card_w = u(476), card_h = u(696), card_pitch = u(492),
    border = u(3), border_color = rgb(249, 249, 249),
    strip_top = u(624.5), strip = rgb(32, 32, 44), strip_solid = 0.35, strip_far = rgb(32, 32, 44, 0.65),
    label_cap = u(25), label_cap_top = u(22), label_x = u(17), label_tracking = u(0.2),
    -- "1 / 12" 36..99 x 881..897: tighter than the Settings counter
    counter_x = u(35), counter_cap_top = u(881), counter_gap = u(13.5),
    -- the sheet (1194..1855): "JASON DUVAL" 1195 x 206..230, pink rule at 247
    -- (solid to 1558, gone by 1860), rows 54 apart with lines at 309, 363...,
    -- "CRIMINAL PROFILE" 1196 x 277..294, values right at 1849 (1816 before an
    -- icon 1821..1851); the last row shown fades when more follow
    sheet_x = u(1194), sheet_right = u(1855), title_cap_top = u(206), title_cap = u(25), title_tracking = u(0.3),
    rule_y = u(247), rule_h = u(2), rule_solid = u(250), rule_w = u(666),
    rule = rgb(253, 138, 180, 0.85),
    sheet_top = u(255), sheet_bottom = u(795), sheet_pitch = u(54), row_cap = u(18), row_cap_top = u(22),
    row_tracking = u(0.3), value_right = u(4), icon = u(30), icon_gap = u(5),
    line = rgb(255, 255, 255, 0.14), faded = 0.42,
    thumb_x = u(1864), thumb_top = u(265), thumb_bottom = u(849), thumb = rgb(255, 255, 255, 0.16),
    image_x = u(40), image_y = u(100), image_w = u(1060), image_h = u(941), -- the sheet's picture
    -- the log: filters as a page list (32..503, rows from 170, lines fading out
    -- on the right); the entries from 910 under a line at 171 (fading out by
    -- 1880), no letter spacing: "No recent entries..." 912..1275 x 205..221
    filter_x = u(32), filter_w = u(471), filter_top = u(169), filter_fade = 0.55, -- lines at 366..., fading from 290
    log_x = u(910), log_line_y = u(171), log_line_h = u(2), log_line_solid = u(590), log_line_w = u(970),
    log_line = rgb(255, 255, 255, 0.12), log_cap_top = u(205), empty_cap = u(16.4),
}
Look.map = M

-- The full-screen alert (No network connection, 1904 x 1041): the navy
-- gradient (alert_backdrop) and the game's pool picture over the whole screen;
-- the title in capitals, cap 446..498 from x 481; a rule at 523 (white 0.14,
-- solid to ~780, gone by ~1150); the body (plain, cap 17, lines 37 apart)
-- from 558, wrapped under 704; the hints as on every page.
Look.alert = {
    x = u(477), text = rgb(249, 249, 249),
    title_cap_top = u(446), title_cap = u(53), title_face = "condensed", title_tracking = u(2.15), title_w = u(950),
    rule_y = u(523.25), rule_h = u(2), rule = rgb(255, 255, 255, 0.14), rule_solid = u(300), rule_w = u(670),
    body_cap_top = u(558), body_w = u(696), body_tracking = nil :: number?,
}

Look.hints = {
    right = u(1904 - 1865), -- the last button's dark ring ends at 1865 (white 1837..1863)
    cap_top = u(991), -- "SELECT" 991..1007
    cap = u(17),
    button = u(30), -- a 26 px white disc in a 2 px dark ring: 1726..1755 x 985..1013
    button_top = u(985),
    word_gap = u(10.5), -- word to its button's ring: 14 px of ink gap less the letters' side bearing
    pair_gap = u(17), -- a ring to the next word (1629 -> 1648 ink, less side bearing)
    outline = u(1.5),
    tracking = u(1.3), -- the hints' letter spacing ("BACK" 49 px wide at 17 px capitals)
}

-- Motion (pause-and-settings-motion.mp4, 60 fps): the highlight jumps to the
-- next row in one frame; screens open without a slide.
Look.motion = {
    highlight_slide = 0,
    open_fade = 0.1,
}

-- HUD piece metrics (panels, meters, timers, objectives, checklists).
Look.hud = {
    pad = 30,
    title_cap = 30,
    line_cap = 19,
    line_step = 40,
    panel_w = 520,
    margin = 56,
    anchor_margin = 48,
    panel_below = 64,
    bar_h = 8,
    timer_h = 64,
    objective_cap = 22,
    objective_pad = 30,
    checklist_w = 440,
    checkbox = 24,
}

-- Density modes: "normal" (1:1 game-measured layout) and "compact" (tighter
-- row, button, panel and HUD spacing tailored for 1440p/4K displays).
Look.AUTO_COMPACT_HEIGHT = 1440

local function snapshot_numbers(tbl: { [string]: any }): { [string]: any }
    local out: { [string]: any } = {}
    for k, v in pairs(tbl) do
        if type(v) == "number" then
            out[k] = v
        elseif k == "logo" and type(v) == "table" then
            out[k] = { x = v.x, y = v.y, w = v.w, h = v.h }
        end
    end
    return out
end

local function apply_patch(target: { [string]: any }, patch: { [string]: any })
    for k, v in pairs(patch) do
        if k == "logo" and type(v) == "table" and type(target[k]) == "table" then
            target[k].x = v.x
            target[k].y = v.y
            target[k].w = v.w
            target[k].h = v.h
        else
            target[k] = v
        end
    end
end

local NORMAL = {
    pause = snapshot_numbers(P),
    page = snapshot_numbers(G),
    map = snapshot_numbers(M),
    hints = snapshot_numbers(Look.hints),
    hud = snapshot_numbers(Look.hud),
}

local COMPACT = {
    pause = {
        panel_w = u(456),
        logo = { x = u(26), y = u(24), w = u(104), h = u(102) },
        bar_x = u(26),
        bar_w = u(404),
        bar_h = u(46),
        text_cap = u(14.5),
        text_tracking = u(0.7),
        title_tracking = u(1.3),
        home_mid1 = u(198),
        home_pitch = u(54),
        home_text_x = u(74),
        icon_cx = u(52),
        icon_size = u(26),
        sub_mid1 = u(196),
        sub_pitch = u(47),
        sub_text_x = u(40),
        line_x1 = u(26),
        line_x2 = u(455),
        line_dy = u(23.5),
        title_x = u(26),
        title_cap_top = u(36),
        title_cap = u(27),
        footer_rule_y = u(966),
        footer_x = u(26),
        footer_cap_top = u(986),
        footer_cap = u(14.5),
        rows_bottom = u(944),
    },
    page = {
        title_x = u(26),
        title_cap_top = u(26),
        title_cap = u(21),
        lb_x = u(26),
        rb_x = u(860),
        pill_y = u(68),
        pill_w = u(26),
        pill_h = u(15),
        tab_y = u(60),
        tab_h = u(29),
        tab_cap_top = u(67),
        tab_cap = u(15.5),
        tab_text_x = u(9.5),
        tab_pad = u(24),
        tab_gap = u(4),
        tabs_left = u(66),
        tabs_right = u(844),
        list_x = u(26),
        list_w = u(800),
        list_top = u(116),
        list_bottom = u(852),
        pitch = u(50),
        bar_h = u(49),
        text_x = u(40),
        icon_cx = u(54),
        icon_size = u(20),
        icon_text_x = u(76),
        text_cap = u(14.5),
        text_tracking = u(0.7),
        head_h = u(66),
        head_cap_top = u(34),
        head_cap = u(20),
        value_right = u(26),
        switch_w = u(52),
        switch_h = u(23),
        knob = u(16),
        switch_gap = u(20),
        switch_knob_on = u(13.5),
        switch_knob_off = u(14.5),
        arrow = u(23),
        arrow_right = u(16.5),
        arrow_left = u(47.5),
        choice_gap = u(18),
        choice_total_right = u(74),
        choice_slash_right = u(102),
        choice_index_right = u(124),
        slider_w = u(154),
        slider_h = u(11),
        slider_right = u(68),
        nub_w = u(4.5),
        nub_h = u(15),
        slider_num_right = u(19),
        slider_x_right = u(224),
        slider_val_right = u(20),
        lock = u(25),
        lock_x = u(13),
        lock_text_x = u(68),
        thumb_gap = u(7),
        thumb_w = u(6),
        thumb_top = u(134),
        thumb_bottom = u(844),
        counter_x = u(28),
        counter_cap_top = u(880),
        counter_cap = u(14.5),
        counter_gap = u(15),
        detail_gap = u(130),
        detail_w = u(820),
        detail_cap_top = u(152),
        detail_cap = u(20),
        detail_icon = u(25),
        detail_icon_gap = u(50),
        rule_y = u(188),
        body_cap_top = u(216),
        body_cap = u(14.8),
        body_pitch = u(30),
        body_button = u(24),
        box_pad = u(20),
        box_image = u(108),
        box_text_gap = u(26),
        hints_cap_top = u(1002),
    },
    map = {
        bar_h = u(72),
        tab_cap = u(18),
        tab_cap_top = u(30),
        tab_gap = u(36),
        pill_y = u(32),
        underline_y = u(56),
        sheet_pitch = u(43),
        row_cap = u(15.5),
        row_cap_top = u(17),
        icon = u(24),
    },
    hints = {
        right = u(32),
        cap_top = u(1002),
        cap = u(14.5),
        button = u(25),
        button_top = u(997),
        word_gap = u(8.5),
        pair_gap = u(13.5),
        outline = u(1.25),
        tracking = u(1.0),
    },
    hud = {
        pad = 22,
        title_cap = 24,
        line_cap = 15.5,
        line_step = 30,
        panel_w = 430,
        margin = 40,
        anchor_margin = 36,
        panel_below = 52,
        bar_h = 6,
        timer_h = 52,
        objective_cap = 18.5,
        objective_pad = 22,
        checklist_w = 370,
        checkbox = 20,
    },
}

local current_density = "normal"

function Look.density(): string
    return current_density
end

function Look.is_compact(): boolean
    return current_density == "compact"
end

function Look.set_density(mode: string): string
    local target = if mode == "compact" then "compact" else "normal"
    if target == current_density then
        return current_density
    end
    -- Restore baseline first so switching compact -> normal is exact and lossless.
    apply_patch(P, NORMAL.pause)
    apply_patch(G, NORMAL.page)
    apply_patch(M, NORMAL.map)
    apply_patch(Look.hints, NORMAL.hints)
    apply_patch(Look.hud, NORMAL.hud)
    if target == "compact" then
        apply_patch(P, COMPACT.pause)
        apply_patch(G, COMPACT.page)
        apply_patch(M, COMPACT.map)
        apply_patch(Look.hints, COMPACT.hints)
        apply_patch(Look.hud, COMPACT.hud)
    end
    current_density = target
    return current_density
end

return Look
