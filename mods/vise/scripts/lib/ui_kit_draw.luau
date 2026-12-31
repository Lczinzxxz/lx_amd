--!strict
-- VISE UI kit: drawing (`scripts/lib/ui_kit_draw.luau`)
--
-- Draws rectangles, shapes, pictures and text for one frame. Positions and sizes
-- are in UI units: the screen is 1080 units high and as wide as its aspect ratio
-- makes it (1920 on a 16:9 screen), with 0,0 at the top left. Colours are
-- { r, g, b, a } with r, g, b in 0..255 and a in 0..1.
--
-- Three backends share these calls:
--   "game"    the game's own script sprite call draws every piece, in the game's
--             frame (not an overlay).
--   "overlay" VISE's overlay (vise.ui draw calls), when the game backend is not
--             available. Text uses the overlay's own font.
--   "record"  keeps the pieces in a list (offline tests, previews).
--   "raster"  one software-raster picture for a phone surface (Draw.phone_mode).
-- Draw.begin_frame(dt) picks the backend once and logs which; call it at the start
-- of every tick before drawing (the UI kit does this for you).
--
-- The game's look comes from the game while it runs, nothing to install: text
-- and controller buttons from the atlas VISE builds from the game's own files
-- (vise.gameui.game_atlas), menu pictures from the game's own texture sets
-- (vise.gameui.texture_set). Until they are there, and wherever VISE can't
-- get them, the kit draws with its own atlas (Roboto and drawn stand-ins).
-- Shapes always come from the kit's own atlas.

local Kit = require("ui_kit_font")

local Draw = {}

export type Color = { number }
export type Rect = { number }
export type Picture = { key: string, name: string, w: number?, h: number? }
export type TextOpts = {
    size: number?,
    color: Color?,
    align: string?, -- "left" (default), "center", "right"
    max_width: number?, -- cut with "..." past this width
    wrap: number?, -- wrap at this width (returns the height used)
    line_gap: number?,
    shadow: boolean?, -- a soft drop shadow (overlay and previews; the game budget skips it)
    bold: boolean?, -- same as face = "bold"
    -- The game's faces: "plain" (rows, body text; the default), "bold" (bold words),
    -- "condensed" (titles, tabs, headings), "heavy" (button hints).
    face: string?,
    capline: boolean?, -- y is the top of the capitals (as measured on the game's screens)
    tracking: number?, -- extra space between letters (UI units; the game's hints have some)
    measure: boolean?, -- only measure: draw nothing
}
export type Face = string | boolean

-- The game's script sprite call (GRAPHICS::_DRAW_SCRIPT_SPRITE_WITH_UV): a picture
-- the VISE bridge loaded is a texture dictionary whose 64-bit key picture_load
-- returns, holding one texture named joaat(name).
local GAME = {
    native = "GRAPHICS::_DRAW_SCRIPT_SPRITE_WITH_UV",
    sig = "u64,u32,f32,f32,f32,f32,f32,i32,i32,i32,i32,f32,f32,f32,f32->",
    order = 4, -- SET_SCRIPT_GFX_DRAW_ORDER: 3-5 above the HUD (4 is the game's default)
    max_per_frame = 360, -- the game's list holds 400 script sprites a frame, shared by all scripts
}
Draw.GAME = GAME

local UI_H = 1080

local state = {
    backend = nil :: string?,
    forced = nil :: string?,
    why = "",
    screen_w = 1920,
    screen_h = 1080,
    aspect = 16 / 9,
    width = 1920, -- UI units across
    atlas_key = nil :: string?,
    atlas_hash = 0,
    atlas_failed = nil :: string?,
    count = 0,
    dropped = 0,
    dropped_peak = 0,
    faults = 0,
    frame = -1, -- the game's frame count at the last drawn frame
    skipped = false, -- this tick shares its game frame with the last one: draw nothing
    missed = 0, -- game frames without a tick (each shows no kit sprites)
    ticks = 0,
    peak = 0, -- most pieces in one frame
    record = {} :: { any },
    overlay = {} :: { any },
    overlay_hooked = false,
    alpha = 1.0,
    clip = nil :: { number }?,
    fade = nil :: { number }?, -- Draw.fade_x: x1, x2, len
    time = 0, -- seconds of frames (Draw.begin_frame's dt)
    frames = 0,
    look_asked = -math.huge, -- when the game's atlas was last asked for
    look_told = {} :: { [string]: boolean },
    extra_asked = -math.huge, -- when the supplemental Unicode glyph atlas was last asked for
    extra_told = {} :: { [string]: boolean },
    set_told = {} :: { [string]: boolean },
    phone = false,
    raster_buf = nil :: buffer?,
    raster_len = 0,
    raster_clip = false,
    budget_logged = false,
}
Draw.state = state

-- Natives by hash (1.0.2.1, profiles/natives.1.0.2.1.json): some names are
-- not in the game's name table at run time ("resolve failed: not_found"), the
-- hashes always work.
local HASH: { [string]: string } = {
    ["GRAPHICS::_DRAW_SCRIPT_SPRITE_WITH_UV"] = "0x9F47B86CD5A28148",
    ["GRAPHICS::_IS_TEXTURE_IN_DICT"] = "0x42128CC45D5AE796",
    ["GRAPHICS::SET_SCRIPT_GFX_DRAW_ORDER"] = "0xE374C7EB303387C6",
    ["GRAPHICS::GET_ACTUAL_SCREEN_RESOLUTION"] = "0xB7AE79EB148BBA50",
    ["GRAPHICS::GET_SCREEN_COORD_FROM_WORLD_COORD"] = "0x3374F13934AF2850",
    ["MISC::GET_FRAME_COUNT"] = "0x030EFF3E882056A7",
    ["PAD::IS_CONTROL_PRESSED"] = "0x6A8DA5B50C5DE432",
    ["PAD::DISABLE_CONTROL_ACTION"] = "0xF863094301664992",
    ["PLAYER::PLAYER_PED_ID"] = "0x6471F11FF69D8A77",
    ["ENTITY::GET_ENTITY_COORDS"] = "0x6C660BB25792A0F9",
    ["ENTITY::GET_ENTITY_FORWARD_VECTOR"] = "0xA44F6468DBED263F",
}

-- vise.native.call by name, sent by hash when the kit knows it.
local function ncall(name: string, sig: string, ...: any): ...any
    return vise.native.call(HASH[name] or name, sig, ...)
end

local function log(text: string)
    if vise and vise.log then
        vise.log("ui_kit: " .. text)
    end
end

local function native_ready(): boolean
    return vise ~= nil and vise.native ~= nil and vise.native.available ~= nil
        and vise.native.available()
end

-- The game's look -------------------------------------------------------------

-- Stand-ins for vise.gameui's game_atlas, texture_set and texture_set_release
-- (tests, other bridges); nil: the bridge's own.
Draw.hooks = {
    generation = nil :: (() -> number)?,
    game_atlas = nil :: (() -> (any, any))?,
    need_text = nil :: ((string) -> (any, any))?,
    glyph_atlas = nil :: (() -> (any, any))?,
    texture_set = nil :: ((string) -> (any, any))?,
    texture_set_release = nil :: ((string) -> (any, any))?,
    raster_frame = nil :: ((string, number, number, buffer) -> (any, any))?,
    sprite_budget = nil :: (() -> (any, any))?,
}
local hooks: any = Draw.hooks

local function gameui_call(name: string, ...: any): (any, any)
    local fn = hooks[name]
    if fn == nil then
        local g = vise and (vise :: any).gameui
        fn = if type(g) == "table" then g[name] else nil
    end
    if type(fn) ~= "function" then
        return nil, "game ui bridge unavailable"
    end
    local ok, a, b = pcall(fn, ...)
    if not ok then
        return nil, tostring(a)
    end
    return a, b
end

-- What text and icons are drawn with: the kit's own atlas, then the game's.
local Text: any = Kit
local TW, TH = Kit.width, Kit.height
local ICONS: { [string]: { number } } = Kit.icons or {}
local glyph_index: { { [number]: number } } = {}

local function index_glyphs()
    glyph_index = {}
    for f, font in ipairs(Text.fonts) do
        local map: { [number]: number } = {}
        local g = font.glyphs
        for i = 1, #g, 7 do
            map[g[i]] = i
        end
        glyph_index[f] = map
    end
end
index_glyphs()

-- UTF-8 by hand: the game's Luau has no utf8 library. A short or illegal
-- sequence stays its lead byte, so ASCII and Latin-1 still round-trip and a
-- cut CJK or Cyrillic tail cannot walk off the end of the string.
local function codes(text: string): { number }
    return Kit.decode_utf8(text)
end

local function utf8_char(code: number): string
    if code < 0x80 then
        return string.char(code)
    elseif code < 0x800 then
        return string.char(0xC0 + code // 64, 0x80 + code % 64)
    elseif code < 0x10000 then
        return string.char(0xE0 + code // 4096, 0x80 + (code // 64) % 64, 0x80 + code % 64)
    end
    return string.char(0xF0 + code // 262144, 0x80 + (code // 4096) % 64, 0x80 + (code // 64) % 64, 0x80 + code % 64)
end

-- On-demand supplemental Unicode glyph atlas (Chinese, Japanese, Korean,
-- Cyrillic, Greek, extended Latin) built by VISE from system fonts.
local Extra: any = nil
local EW, EH = 1, 1
local extra_font: any = nil
local extra_glyphs: { [number]: number } = {}
local extra_needed: { [number]: boolean } = {}
local extra_needed_count = 0
local extra_pending: { string } = {}
local extra_dirty = false
local extra_building = false
local extra_sent_while_building = false
local extra_flush_failed = false
local EXTRA_MAX_CODES = 1024
local GLYPH_ATLAS_EVENT = "vise.ui_kit.glyph_atlas"
local glyph_atlas_sync_hooked = false

local function index_extra_glyphs()
    table.clear(extra_glyphs)
    if type(Extra) == "table" and type(Extra.fonts) == "table" and #Extra.fonts > 0 then
        extra_font = Extra.fonts[1]
        local g = extra_font.glyphs
        if type(g) == "table" then
            for i = 1, #g, 7 do
                extra_glyphs[g[i]] = i
            end
        end
    else
        extra_font = nil
    end
end

local function want_extra_code(code: number): boolean
    if code < 0x80 or code == 0xA0 or code == 0xFEFF then
        return false
    end
    if (code >= 0x80 and code <= 0x9F) or (code >= 0x200B and code <= 0x200D) then
        return false
    end
    -- The supplemental glyph atlas rasterizes BMP codepoints (<= 0xFFFF), matching
    -- core/src/unicode_glyph_atlas.cpp. Skip supplementary-plane codepoints (e.g.
    -- emoji) so they do not consume extra_needed slots or stall text_ready().
    if (code >= 0xD800 and code <= 0xDFFF) or code > 0xFFFF then
        return false
    end
    return true
end

local function note_missing_code(code: number)
    if not want_extra_code(code) or extra_needed[code] or extra_needed_count >= EXTRA_MAX_CODES then
        return
    end
    extra_needed[code] = true
    extra_needed_count += 1
    table.insert(extra_pending, utf8_char(code))
    extra_dirty = true
    if not extra_flush_failed then
        state.extra_asked = -math.huge
    end
end

local function flush_extra_pending(): boolean
    if #extra_pending == 0 then
        return true
    end
    local batch = table.concat(extra_pending)
    local ok, why = gameui_call("need_text", batch)
    if ok == true then
        table.clear(extra_pending)
        extra_flush_failed = false
        extra_dirty = true
        if extra_building then
            extra_sent_while_building = true
        end
        state.extra_asked = -math.huge
        return true
    end
    extra_flush_failed = true
    local w = tostring(why)
    if not state.extra_told[w] then
        state.extra_told[w] = true
        log("Unicode glyph requests are not ready (" .. w .. ")")
    end
    return false
end

local function check_extra()
    if #extra_pending == 0 and not extra_dirty then
        return
    end
    local interval = if extra_building then 0.05 else (1 - 1e-6)
    if state.time - state.extra_asked < interval then
        return
    end
    if #extra_pending > 0 and not flush_extra_pending() then
        state.extra_asked = state.time
        return
    end
    if not extra_dirty then
        return
    end
    state.extra_asked = state.time
    local atlas, why = gameui_call("glyph_atlas")
    if type(atlas) == "table" and type(atlas.key) == "string" and type(atlas.fonts) == "table"
        and #atlas.fonts > 0 and (atlas.width or 0) > 0 and (atlas.height or 0) > 0 then
        local prev_key = if Extra ~= nil then Extra.key else nil
        Extra = atlas
        EW, EH = atlas.width, atlas.height
        index_extra_glyphs()
        extra_building = false
        if extra_sent_while_building or #extra_pending > 0 then
            extra_sent_while_building = false
            extra_dirty = true
            state.extra_asked = -math.huge
        else
            extra_dirty = false
        end
        if prev_key ~= atlas.key and vise ~= nil and vise.events ~= nil and vise.events.emit ~= nil then
            pcall(vise.events.emit, GLYPH_ATLAS_EVENT, { key = atlas.key })
        end
    elseif why == "building" then
        extra_building = true
    elseif why == "empty" then
        extra_building = false
        extra_dirty = false
    else
        extra_building = false
        local w = tostring(why)
        if not state.extra_told[w] then
            state.extra_told[w] = true
            log("supplemental Unicode glyphs are not ready (" .. w .. ")")
        end
    end
end

-- The picture key and texture hash text and icons are drawn from.
local function text_source(): (string, number)
    if Text == Kit then
        return state.atlas_key or "", state.atlas_hash
    end
    return Text.key, Text.hash
end

-- Asks VISE for the game's atlas, at most once a second until it is there.
local function check_look()
    if Text ~= Kit or state.time - state.look_asked < 1 - 1e-6 then
        return
    end
    state.look_asked = state.time
    local atlas, why = gameui_call("game_atlas")
    if type(atlas) == "table" and type(atlas.key) == "string" and type(atlas.fonts) == "table"
        and #atlas.fonts > 0 and (atlas.width or 0) > 0 and (atlas.height or 0) > 0 then
        Text = atlas
        TW, TH = atlas.width, atlas.height
        ICONS = if type(atlas.icons) == "table" then atlas.icons else {}
        index_glyphs()
        log("text and buttons now in the game's own font and icons (" .. atlas.key .. ")")
    elseif why ~= "building" then
        local w = tostring(why)
        if not state.look_told[w] then
            state.look_told[w] = true
            log("the game's look is not ready (" .. w .. "): the kit's own font and buttons for now")
        end
    end
end

-- The game's own pictures by the kit's names: the texture set (its 64-bit key)
-- and the texture's name in it, with its size in pixels.
-- Texture-set keys, not native hashes (so the validator skips them).
local SET = {
    tabs = "0xF12C8D5E71C5119B", -- vise-validate: ignore; the pause menu's tab pictures
    controls = "0x75C5206AEF67001B", -- vise-validate: ignore; the start-up screens' controls
    spinner = "0x5901D069D0C283AC", -- vise-validate: ignore; the busy spinner
    screens = "0x97AF5E91D0CF2A75", -- vise-validate: ignore; the start-up screens' rows and backgrounds (big)
}
local function pic(set: string, texture: string, w: number, h: number): { set: string, texture: string, w: number, h: number, hash: number? }
    return { set = set, texture = texture, w = w, h = h }
end
local GAME_PICTURES: { [string]: { set: string, texture: string, w: number, h: number, hash: number? } } = {
    vi_logo = pic(SET.tabs, "index_options_main", 260, 256),
    menu_map = pic(SET.tabs, "index_map", 64, 64), menu_map_focus = pic(SET.tabs, "index_map_focus", 64, 64),
    menu_game = pic(SET.tabs, "index_game", 64, 64), menu_game_focus = pic(SET.tabs, "index_game_focus", 64, 64),
    menu_store = pic(SET.tabs, "index_offers", 64, 64), menu_store_focus = pic(SET.tabs, "index_offers_focus", 64, 64),
    menu_help = pic(SET.tabs, "index_help", 64, 64), menu_help_focus = pic(SET.tabs, "index_help_focus", 64, 64),
    menu_photo = pic(SET.tabs, "index_photomode", 64, 64),
    menu_photo_focus = pic(SET.tabs, "index_photomode_focus", 64, 64),
    menu_settings = pic(SET.tabs, "index_settings", 64, 64),
    menu_settings_focus = pic(SET.tabs, "index_settings_focus", 64, 64),
    menu_quit = pic(SET.tabs, "index_quit", 64, 64), menu_quit_focus = pic(SET.tabs, "index_quit_focus", 64, 64),
    arrow_left = pic(SET.tabs, "selection_arrow_left", 64, 64),
    arrow_right = pic(SET.tabs, "selection_arrow_right", 64, 64),
    lock = pic(SET.controls, "lock", 64, 64),
    slider_nub = pic(SET.controls, "slider_nub", 12, 44), stepper = pic(SET.controls, "stepper", 32, 64),
    tick = pic(SET.controls, "checkbox_tick", 64, 64), cross = pic(SET.controls, "checkbox_cross", 64, 64),
    star = pic(SET.controls, "star", 128, 128),
    spinner = pic(SET.spinner, "busy_spinner", 64, 64),
    row_selected = pic(SET.screens, "menu_item_en_selected", 960, 128),
    page_background = pic(SET.screens, "background_qr_sign_in", 2048, 1024),
    page_background_pink = pic(SET.screens, "background_warning", 2048, 1024),
    alert_background = pic(SET.screens, "background_settings", 2048, 1024),
}
Draw.GAME_PICTURES = GAME_PICTURES

-- Per set: when the kit last drew from it, when and in which frame it last
-- asked VISE, and the answer.
type SetState = {
    used: number, asked: number, frame: number, loaded: boolean, failed: boolean,
    held: boolean, retry: number,
}
local sets: { [string]: SetState } = {}
local pictures: { [string]: Picture | false } = {}
local generation: number? = nil

local function refresh_host()
    local current = gameui_call("generation")
    if type(current) ~= "number" or current == generation then
        return
    end
    local first = generation == nil
    generation = current
    if first then
        return
    end
    -- The runtime returned the old holds on detach. Releasing those keys
    -- again could affect a new host that happens to use the same hashes.
    table.clear(sets)
    table.clear(pictures)
    table.clear(state.overlay)
    table.clear(state.look_told)
    table.clear(state.extra_told)
    table.clear(state.set_told)
    state.atlas_key, state.atlas_hash, state.atlas_failed = nil, 0, nil
    state.look_asked, state.extra_asked, state.frame, state.backend = -math.huge, -math.huge, -1, nil
    Text, TW, TH = Kit, Kit.width, Kit.height
    ICONS = Kit.icons or {}
    index_glyphs()
    Extra, EW, EH, extra_font = nil, 1, 1, nil
    table.clear(extra_glyphs)
    table.clear(extra_pending)
    extra_building, extra_sent_while_building, extra_flush_failed = false, false, false
    if extra_needed_count > 0 then
        for code in pairs(extra_needed) do
            table.insert(extra_pending, utf8_char(code))
        end
        extra_dirty = true
    else
        extra_dirty = false
    end
end

-- True once a set's pictures can be drawn. Asks VISE at most once a frame, and
-- once a second after it could not ask the game.
local function set_ready(set: string): boolean
    local s = sets[set]
    if s == nil then
        s = { used = 0, asked = -math.huge, frame = -1, loaded = false, failed = false,
            held = false, retry = 0 }
        sets[set] = s
    end
    s.used = state.time
    if s.frame == state.frames or (s.failed and state.time - s.asked < 1 - 1e-6) then
        return s.loaded
    end
    s.frame, s.asked = state.frames, state.time
    local loaded, why = gameui_call("texture_set", set)
    s.loaded = loaded == true
    s.failed = loaded == nil
    s.held = s.held or loaded ~= nil
    if loaded == nil then
        local w = tostring(why)
        if not state.set_told[w] then
            state.set_told[w] = true
            log("the game's pictures are not drawn (" .. w .. "): stand-ins for now")
        end
    end
    return s.loaded
end

-- Gives back the sets the kit has not drawn from for 10 s.
local function release_unused_sets()
    for set, s in pairs(sets) do
        if state.time - s.used > 10 and state.time >= s.retry then
            if s.held then
                local ok, why = gameui_call("texture_set_release", set)
                if not ok and why == "unavailable" then
                    s.retry = state.time + 1
                    continue
                end
            end
            sets[set] = nil
        end
    end
end

-- Forces a backend ("game", "overlay", "record"), or nil to choose again.
Draw.native_call = ncall

function Draw.use(backend: string?)
    state.forced = backend
    state.backend = nil
end

function Draw.backend(): string?
    return state.backend
end

local function load_atlas(): boolean
    if state.atlas_key ~= nil then
        return true
    end
    if state.atlas_failed ~= nil then
        return false
    end
    local g = vise and (vise :: any).gameui
    if type(g) ~= "table" or type(g.picture_load) ~= "function" then
        state.atlas_failed = "vise.gameui.picture_load is not in this host"
        return false
    end
    local ok, key, why = pcall(g.picture_load, Kit.file, Kit.name)
    if not ok or type(key) ~= "string" then
        state.atlas_failed = "atlas not loaded: " .. tostring(if ok then why else key)
        return false
    end
    state.atlas_key = key
    state.atlas_hash = vise.joaat(Kit.name)
    -- The draw skips a texture it cannot find without a word: check once.
    local okr, by_name = pcall(vise.native.resolve, GAME.native)
    log("sprite native by name: " .. tostring(if okr then by_name else "resolve raised") .. "; calling it by hash " .. HASH[GAME.native])
    local okc, found = pcall(ncall, "GRAPHICS::_IS_TEXTURE_IN_DICT", "u64,u32->b", key, state.atlas_hash)
    log(string.format("atlas %s loaded as %s, in its dictionary: %s", Kit.file, key,
        if okc then tostring(found) else "check failed (" .. tostring(found) .. ")"))
    if okc and found == false then
        state.atlas_key = nil
        state.atlas_failed = "the atlas texture is not in its dictionary"
        return false
    end
    return true
end

local PHONE_W, PHONE_H = 512, 1024

local function raster_ready(): boolean
    if not native_ready() then
        return false
    end
    local g = vise and (vise :: any).gameui
    return type(g) == "table" and type(g.raster_frame) == "function" and type(g.picture_rgba) == "function"
end

local function raster_fit(extra: number)
    local need = state.raster_len + extra
    local cur = state.raster_buf
    if cur ~= nil and buffer.len(cur) >= need then
        return
    end
    local cap = math.max(4096, need * 2)
    local next_buf = buffer.create(cap)
    if cur ~= nil and state.raster_len > 0 then
        buffer.copy(next_buf, 0, cur, 0, state.raster_len)
    end
    state.raster_buf = next_buf
end

local function raster_u8(v: number)
    raster_fit(1)
    buffer.writeu8(state.raster_buf :: buffer, state.raster_len, math.clamp(math.floor(v + 0.5), 0, 255))
    state.raster_len += 1
end

local function raster_u16(v: number)
    raster_fit(2)
    buffer.writeu16(state.raster_buf :: buffer, state.raster_len, math.clamp(math.floor(v + 0.5), 0, 65535))
    state.raster_len += 2
end

local function raster_f32(v: number)
    raster_fit(4)
    buffer.writef32(state.raster_buf :: buffer, state.raster_len, v)
    state.raster_len += 4
end

local function raster_rgba(r: number, g: number, b: number, a: number)
    raster_u8(r)
    raster_u8(g)
    raster_u8(b)
    raster_u8(a * 255)
end

local function sx(x: number): number
    return x * PHONE_W / state.width
end

local function sy(y: number): number
    return y * PHONE_H / UI_H
end

local function emit_rect(x: number, y: number, w: number, h: number, r: number, g: number, b: number, a: number, radius: number?)
    raster_u8(1)
    raster_f32(sx(x))
    raster_f32(sy(y))
    raster_f32(sx(w))
    raster_f32(sy(h))
    raster_f32(sy(radius or 0))
    raster_rgba(r, g, b, a)
end

local function emit_line(x1: number, y1: number, x2: number, y2: number, thick: number, r: number, g: number, b: number, a: number)
    raster_u8(3)
    raster_f32(sx(x1))
    raster_f32(sy(y1))
    raster_f32(sx(x2))
    raster_f32(sy(y2))
    raster_f32(sy(thick))
    raster_rgba(r, g, b, a)
end

local function emit_text(text: string, x: number, y: number, size: number, max_width: number, r: number, g: number, b: number, a: number, align: number, weight: number)
    if #text > 65535 then
        text = string.sub(text, 1, 65535)
    end
    raster_u8(5)
    raster_f32(sx(x))
    raster_f32(sy(y))
    raster_f32(size * PHONE_H / UI_H)
    raster_f32(max_width > 0 and sx(max_width) or 0)
    raster_rgba(r, g, b, a)
    raster_u8(align)
    raster_u8(weight)
    raster_u16(#text)
    raster_fit(#text)
    buffer.writestring(state.raster_buf :: buffer, state.raster_len, text)
    state.raster_len += #text
end

local function emit_clip(r: { number }?)
    if state.raster_clip then
        raster_u8(7)
        state.raster_clip = false
    end
    if r == nil then
        return
    end
    raster_u8(6)
    raster_f32(sx(r[1]))
    raster_f32(sy(r[2]))
    raster_f32(sx(r[3]))
    raster_f32(sy(r[4]))
    state.raster_clip = true
end

function Draw.phone_mode(on: boolean)
    state.phone = on
    if state.forced == nil then
        state.backend = nil
    end
end

local function choose()
    if state.forced ~= nil then
        state.backend = state.forced
        state.why = "forced"
    elseif state.phone and raster_ready() then
        state.backend = "raster"
        state.why = "one picture"
    elseif native_ready() and load_atlas() then
        state.backend = "game"
        state.why = "game sprites"
    elseif vise and vise.ui and vise.ui.available and vise.ui.available() then
        state.backend = "overlay"
        state.why = state.atlas_failed or "no native bridge"
    else
        state.backend = "record"
        state.why = state.atlas_failed or "no native bridge and no overlay"
    end
    log("drawing with " .. tostring(state.backend) .. " (" .. state.why .. ")")
end

-- The overlay can only draw inside its own callback: pieces are collected each
-- tick and drawn by the callback. HUD callbacks can only be added while the
-- script loads, so this module hooks it when it is first required (below).
function Draw.hook_overlay()
    if state.overlay_hooked or not (vise and vise.ui and vise.ui.on_hud) then
        return
    end
    state.overlay_hooked = true
    local ok = pcall(vise.ui.on_hud, function()
        local list = state.overlay
        for i = 1, #list do
            local p = list[i]
            if p[1] == "rect" then
                vise.ui.draw_rect(p[2], p[3], p[4], p[5], p[6], p[7], p[8], p[9], p[10])
            elseif p[1] == "text" then
                vise.ui.draw_text(p[2], p[3], p[4], p[5], p[6], p[7], p[8])
            elseif p[1] == "atlas" and vise.ui.draw_game_atlas then
                vise.ui.draw_game_atlas(p[2], p[3], p[4], p[5], p[10], p[11], p[12], p[13], p[6], p[7], p[8], p[9])
            end
        end
    end)
    if not ok then
        state.overlay_hooked = false
    end
end

-- Sets the screen size in pixels (the kit reads it from the game when it can).
function Draw.set_screen(w: number, h: number)
    if w > 0 and h > 0 then
        state.screen_w, state.screen_h = w, h
        state.aspect = w / h
        state.width = UI_H * state.aspect
    end
end

function Draw.width(): number
    return state.width
end

function Draw.height(): number
    return UI_H
end

local function game_frame(): number?
    local ok, n = pcall(ncall, "MISC::GET_FRAME_COUNT", "->i32")
    return if ok and type(n) == "number" then n else nil
end

-- True once this frame has asked for as many sprites as the game will show.
-- Long text stops here: laying out the rest would only use up the tick.
function Draw.full(): boolean
    return state.count >= GAME.max_per_frame
end

function Draw.begin_frame(dt: number?)
    state.time += math.clamp(dt or (1 / 30), 0, 60)
    state.frames += 1
    refresh_host()
    check_look()
    check_extra()
    release_unused_sets()
    if state.backend == nil then
        choose()
    end
    state.peak = math.max(state.peak, state.count)
    state.count = 0
    state.skipped = false
    if state.backend == "record" then
        table.clear(state.record)
    elseif state.backend == "overlay" then
        state.overlay = {}
    elseif state.backend == "raster" then
        state.raster_len = 0
        state.raster_clip = false
        if state.clip ~= nil then
            emit_clip(state.clip)
        end
    elseif state.backend == "game" then
        -- Sprites last one game frame. Two ticks in one frame would draw twice;
        -- frames with no tick show nothing (counted and logged now and then).
        local f = game_frame()
        if f ~= nil then
            if f == state.frame then
                state.skipped = true
            elseif state.frame >= 0 and f > state.frame + 1 then
                state.missed += f - state.frame - 1
            end
            state.frame = f
        end
        state.ticks += 1
        if state.ticks % 600 == 0 then
            log(string.format("last 600 ticks: %d game frames without a tick, most pieces in a frame %d, dropped at most %d",
                state.missed, state.peak, state.dropped_peak))
            state.missed, state.peak, state.dropped_peak = 0, 0, 0
        end
        if not state.skipped and GAME.order ~= nil and GAME.order ~= 4 then
            pcall(ncall, "GRAPHICS::SET_SCRIPT_GFX_DRAW_ORDER", "i32->", GAME.order)
        end
    end
    if state.dropped > 0 then
        state.dropped_peak = math.max(state.dropped_peak, state.dropped)
        state.dropped = 0
    end
end

-- Puts the game's shared draw order back after the kit drew (UI.tick calls it).
local function note_sprite_budget()
    local budget, _why = gameui_call("sprite_budget")
    if type(budget) ~= "table" then
        return
    end
    local warn = if type(budget.warn) == "number" then budget.warn else 360
    local current = budget.current
    if type(current) == "number" and current >= warn and not state.budget_logged then
        local cap = if type(budget.cap) == "number" then budget.cap else 400
        log(string.format("script sprites %d/%d (warn %d)", current, cap, warn))
        state.budget_logged = true
    end
end

local function flush_raster()
    if state.raster_len <= 0 or state.raster_buf == nil then
        return
    end
    local packed = buffer.create(state.raster_len)
    buffer.copy(packed, 0, state.raster_buf, 0, state.raster_len)
    local key, why = gameui_call("raster_frame", "vise_phone", PHONE_W, PHONE_H, packed)
    if type(key) ~= "string" then
        if why ~= nil and why ~= "unchanged" and why ~= "retained" then
            log("raster frame skipped: " .. tostring(why))
        end
        return
    end
    if not native_ready() or vise.joaat == nil then
        return
    end
    state.count += 1
    local hash = vise.joaat("vise_phone")
    pcall(ncall, GAME.native, GAME.sig, key, hash, 0.775, 0.445, 0.175, 0.485,
        0, 255, 255, 255, 255, 0, 0, 1, 1)
end

function Draw.end_frame()
    if state.backend == "raster" then
        flush_raster()
    elseif state.backend == "game" and not state.skipped and GAME.order ~= nil and GAME.order ~= 4 then
        pcall(ncall, "GRAPHICS::SET_SCRIPT_GFX_DRAW_ORDER", "i32->", 4)
    end
    note_sprite_budget()
end

-- Multiplies the alpha of everything drawn until the next call (fades).
function Draw.set_alpha(a: number)
    state.alpha = math.clamp(a, 0, 1)
end

-- Limits drawing to a rectangle until Draw.clip(nil). Pieces outside are skipped
-- and pieces across the edge are cut (pictures and glyphs keep their UVs right).
function Draw.clip(r: Rect?)
    state.clip = r
    if state.backend == "raster" then
        emit_clip(r)
    end
end

-- Fades what is drawn near two edges until Draw.fade_x(nil): a piece whose
-- middle is under len from x1 or x2 is drawn fainter, gone at the edge (the
-- game's tab bar runs out like this).
function Draw.fade_x(x1: number?, x2: number?, len: number?)
    state.fade = if x1 ~= nil and x2 ~= nil then { x1, x2, math.max(1, len or 1) } else nil
end

-- True when the overlay takes the number: not NaN, and within a float's range. It raises on
-- anything else, and VISE then stops calling the HUD function for good.
local FLOAT_MAX = 3.4e38
local function drawable(v: number): boolean
    return v > -FLOAT_MAX and v < FLOAT_MAX
end

local function color_parts(c: Color?): (number, number, number, number)
    if c == nil then
        return 255, 255, 255, state.alpha
    end
    return c[1] or 255, c[2] or 255, c[3] or 255, (c[4] or 1) * state.alpha
end

-- One textured piece: x, y, w, h in UI units; u1, v1, u2, v2 in 0..1.
local function piece(key: string, hash: number, x: number, y: number, w: number, h: number,
    c: Color?, u1: number, v1: number, u2: number, v2: number, heading: number?, kind: string?)
    if w <= 0 or h <= 0 or state.skipped then
        return
    end
    if (heading == nil or heading == 0) and (x >= state.width or y >= UI_H or x + w <= 0 or y + h <= 0) then
        return
    end
    local clip = state.clip
    if clip ~= nil and heading ~= nil and heading ~= 0 then
        -- a turned piece is kept or left out whole, by its middle
        local mx, my = x + w / 2, y + h / 2
        if mx < clip[1] or mx > clip[1] + clip[3] or my < clip[2] or my > clip[2] + clip[4] then
            return
        end
    elseif clip ~= nil then
        local cx, cy, cw, ch = clip[1], clip[2], clip[3], clip[4]
        if x >= cx + cw or y >= cy + ch or x + w <= cx or y + h <= cy then
            return
        end
        if x < cx then
            u1 += (u2 - u1) * (cx - x) / w
            w -= cx - x
            x = cx
        end
        if y < cy then
            v1 += (v2 - v1) * (cy - y) / h
            h -= cy - y
            y = cy
        end
        if x + w > cx + cw then
            u2 -= (u2 - u1) * (x + w - cx - cw) / w
            w = cx + cw - x
        end
        if y + h > cy + ch then
            v2 -= (v2 - v1) * (y + h - cy - ch) / h
            h = cy + ch - y
        end
    end
    local r, g, b, a = color_parts(c)
    local fade = state.fade
    if fade ~= nil then
        local mid = x + w / 2
        a *= math.clamp((mid - fade[1]) / fade[3], 0, 1) * math.clamp((fade[2] - mid) / fade[3], 0, 1)
    end
    if a <= 0 then
        return
    end
    if state.backend == "raster" and (heading == nil or heading == 0) then
        emit_rect(x, y, w, h, r, g, b, a, 0)
        return
    end
    state.count += 1
    local backend = state.backend
    if backend == "game" then
        if state.count > GAME.max_per_frame then
            state.dropped += 1
            return
        end
        local W = state.width
        local nw, nh = w / W, h / UI_H
        local nx, ny = x / W + nw / 2, y / UI_H + nh / 2
        local ok, err = pcall(ncall, GAME.native, GAME.sig, key, hash, nx, ny, nw, nh,
            math.rad(heading or 0), math.floor(r + 0.5), math.floor(g + 0.5), math.floor(b + 0.5),
            math.floor(a * 255 + 0.5), u1, v1, u2, v2)
        if not ok then
            state.faults += 1
            if state.faults <= 3 then
                log("sprite call failed: " .. tostring(err))
            end
            if state.faults >= 20 then
                log("too many failed sprite calls: switching to the overlay")
                Draw.use("overlay")
            end
        end
    elseif backend == "overlay" then
        if kind == "glyph" then
            return -- the overlay draws text with its own font
        end
        local sx, sy = state.screen_w / state.width, state.screen_h / UI_H
        local px, py, pw, ph = x * sx, y * sy, w * sx, h * sy
        if not (drawable(px) and drawable(py) and drawable(pw) and drawable(ph) and drawable(r)
            and drawable(g) and drawable(b) and drawable(a) and drawable(u1) and drawable(v1)
            and drawable(u2) and drawable(v2)) then
            return
        end
        if kind == "icon" and Text ~= Kit and vise.ui.draw_game_atlas ~= nil then
            table.insert(state.overlay, { "atlas", px, py, pw, ph, r / 255, g / 255, b / 255, a, u1, v1, u2, v2 })
        else
            table.insert(state.overlay, { "rect", px, py, pw, ph, r / 255, g / 255, b / 255, a, 0 })
        end
    else
        table.insert(state.record, { kind or "piece", x, y, w, h, r, g, b, a, key, hash, u1, v1, u2, v2,
            heading or 0 })
    end
end

local AW, AH = Kit.width, Kit.height

local function shape_uv(name: string, inset: number?): (number, number, number, number)
    local s = Kit.shapes[name]
    local i = inset or 0
    return (s[1] + i) / AW, (s[2] + i) / AH, (s[1] + s[3] - i) / AW, (s[2] + s[4] - i) / AH
end

local WHITE_U1, WHITE_V1, WHITE_U2, WHITE_V2 = shape_uv("white", 2)

-- A filled rectangle (turned by heading degrees round its middle).
function Draw.rect(x: number, y: number, w: number, h: number, c: Color?, heading: number?)
    piece(state.atlas_key or "", state.atlas_hash, x, y, w, h, c, WHITE_U1, WHITE_V1, WHITE_U2,
        WHITE_V2, heading, "rect")
end

-- A line from x1,y1 to x2,y2, `thick` units wide.
function Draw.line(x1: number, y1: number, x2: number, y2: number, thick: number, c: Color?)
    if state.backend == "raster" then
        local r = if c ~= nil then (c[1] or 255) else 255
        local g = if c ~= nil then (c[2] or 255) else 255
        local b = if c ~= nil then (c[3] or 255) else 255
        local a = (if c ~= nil then (c[4] or 1) else 1) * state.alpha
        emit_line(x1, y1, x2, y2, thick, r, g, b, a)
        return
    end
    if y1 == y2 then
        Draw.rect(math.min(x1, x2), y1 - thick / 2, math.abs(x2 - x1), thick, c)
    elseif x1 == x2 then
        Draw.rect(x1 - thick / 2, math.min(y1, y2), thick, math.abs(y2 - y1), c)
    else
        local len = math.sqrt((x2 - x1) ^ 2 + (y2 - y1) ^ 2)
        local deg = math.deg(math.atan2(y2 - y1, x2 - x1))
        piece(state.atlas_key or "", state.atlas_hash, (x1 + x2) / 2 - len / 2, (y1 + y2) / 2 - thick / 2,
            len, thick, c, WHITE_U1, WHITE_V1, WHITE_U2, WHITE_V2, deg, "rect")
    end
end

-- Outline of a rectangle.
function Draw.frame(x: number, y: number, w: number, h: number, thick: number, c: Color?)
    Draw.rect(x, y, w, thick, c)
    Draw.rect(x, y + h - thick, w, thick, c)
    Draw.rect(x, y + thick, thick, h - thick * 2, c)
    Draw.rect(x + w - thick, y + thick, thick, h - thick * 2, c)
end

-- One of the atlas shapes: circle, ring, soft, fade_down, fade_right, fade_mid,
-- arrow (points right), chevron_right, chevron_left, tri_down, check. heading
-- turns it, in degrees.
function Draw.shape(name: string, x: number, y: number, w: number, h: number, c: Color?, heading: number?)
    if Kit.shapes[name] == nil then
        return
    end
    local u1, v1, u2, v2 = shape_uv(name, if name:sub(1, 4) == "fade" then 0.5 else 0)
    piece(state.atlas_key or "", state.atlas_hash, x, y, w, h, c, u1, v1, u2, v2, heading, "shape")
end

-- A backdrop gradient measured on the game's screens, stretched over x, y, w,
-- h: "backdrop" (the purple pages, Settings and Help) or "alert_backdrop" (the
-- full-screen alert). Without it in the atlas: its middle colour.
local BACKDROP_MID = { backdrop = { 98, 61, 105, 1 }, alert_backdrop = { 40, 60, 97, 1 } }
function Draw.backdrop(x: number, y: number, w: number, h: number, name: string?)
    local n = name or "backdrop"
    if Kit.shapes[n] == nil then
        Draw.rect(x, y, w, h, BACKDROP_MID[n] or BACKDROP_MID.backdrop)
        return
    end
    local u1, v1, u2, v2 = shape_uv(n, 0.5)
    piece(state.atlas_key or "", state.atlas_hash, x, y, w, h, nil, u1, v1, u2, v2, nil, "shape")
end

-- A rectangle with round corners of radius r.
function Draw.round_rect(x: number, y: number, w: number, h: number, r: number, c: Color?)
    r = math.min(r, w / 2, h / 2)
    if r <= 0.5 then
        Draw.rect(x, y, w, h, c)
        return
    end
    local s = Kit.shapes.circle
    local cx, cy, half = s[1], s[2], s[3] / 2
    local key, hash = state.atlas_key or "", state.atlas_hash
    local function corner(px: number, py: number, qx: number, qy: number)
        local u1, v1 = (cx + qx * half) / AW, (cy + qy * half) / AH
        piece(key, hash, px, py, r, r, c, u1, v1, u1 + half / AW, v1 + half / AH, nil, "shape")
    end
    corner(x, y, 0, 0)
    corner(x + w - r, y, 1, 0)
    corner(x, y + h - r, 0, 1)
    corner(x + w - r, y + h - r, 1, 1)
    Draw.rect(x + r, y, w - r * 2, h, c)
    Draw.rect(x, y + r, r, h - r * 2, c)
    Draw.rect(x + w - r, y + r, r, h - r * 2, c)
end

-- A soft shadow under a rectangle, `spread` units past each edge.
function Draw.shadow(x: number, y: number, w: number, h: number, spread: number, c: Color?)
    local s = Kit.shapes.soft
    local key, hash = state.atlas_key or "", state.atlas_hash
    local cx, cy, half = s[1], s[2], s[3] / 2
    local function part(px, py, pw, ph, u1, v1, u2, v2)
        piece(key, hash, px, py, pw, ph, c, (cx + u1) / AW, (cy + v1) / AH, (cx + u2) / AW, (cy + v2) / AH,
            nil, "shape")
    end
    local e = spread
    part(x - e, y - e, e, e, 0, 0, half, half)
    part(x + w, y - e, e, e, half, 0, half * 2, half)
    part(x - e, y + h, e, e, 0, half, half, half * 2)
    part(x + w, y + h, e, e, half, half, half * 2, half * 2)
    part(x, y - e, w, e, half, 0, half, half)
    part(x, y + h, w, e, half, half, half, half * 2)
    part(x - e, y, e, h, 0, half, half, half)
    part(x + w, y, e, h, half, half, half * 2, half)
    part(x, y, w, h, half, half, half, half)
end

-- A picture loaded with vise.gameui.picture_load (Draw.picture loads and caches).
function Draw.image(p: Picture, x: number, y: number, w: number, h: number, c: Color?, uv: Rect?)
    local hash = vise.joaat(p.name)
    if uv ~= nil then
        piece(p.key, hash, x, y, w, h, c, uv[1], uv[2], uv[3], uv[4], nil, "image")
    else
        piece(p.key, hash, x, y, w, h, c, 0, 0, 1, 1, nil, "image")
    end
end

-- Loads a picture from a path under the scripts folder once and returns it, or
-- nil (with the reason logged once) when it cannot be loaded.
function Draw.picture(path: string, name: string?): Picture?
    refresh_host()
    local known = pictures[path]
    if known ~= nil then
        return if known == false then nil else known
    end
    local g = vise and (vise :: any).gameui
    if type(g) ~= "table" or type(g.picture_load) ~= "function" then
        pictures[path] = false
        return nil
    end
    local tex_name = name or (function()
        local prefix = "ui_kit_"
        local mod = vise and (vise :: any).mod
        if type(mod) == "table" and type(mod.id) == "string" and mod.id ~= "" then
            prefix = mod.id .. "_ui_kit_"
        end
        return prefix .. string.gsub(path, "[^%w]", "_")
    end)()
    local ok, key, why = pcall(g.picture_load, path, tex_name)
    if not ok or type(key) ~= "string" then
        log("picture " .. path .. " not loaded: " .. tostring(if ok then why else key))
        pictures[path] = false
        return nil
    end
    local p: Picture = { key = key, name = tex_name }
    pictures[path] = p
    return p
end

-- Named images --------------------------------------------------------------

-- Named images: the game's own pictures (GAME_PICTURES, once their set is
-- loaded), else the icons of the atlas text is drawn with (the game's buttons;
-- drawn stand-ins for lock, arrow_left, arrow_right and tick), else a drawn
-- button.

-- Controller buttons are drawn: a disc (or a pill) with its letters, as the game's
-- hints show them.
local BUTTON_DISC: { [string]: string } = {
    btn_a = "A", btn_b = "B", btn_x = "X", btn_y = "Y", btn_ls = "LS", btn_rs = "RS",
    btn_view = "", btn_menu = "", btn_dpad = "",
}
local BUTTON_PILL: { [string]: string } = { btn_lb = "LB", btn_rb = "RB", btn_lt = "LT", btn_rt = "RT" }
local BUTTON_INK: Color = { 28, 28, 33, 1 }

-- The game atlas has every button the game shows (btn_dpad_up, btn_ls_left,
-- btn_l3...); drawn, the d-pad and stick ones share one look.
local function base_button(name: string): string
    if BUTTON_DISC[name] ~= nil or BUTTON_PILL[name] ~= nil then
        return name
    elseif string.sub(name, 1, 9) == "btn_dpad_" then
        return "btn_dpad"
    elseif name == "btn_l3" or string.sub(name, 1, 7) == "btn_ls_" then
        return "btn_ls"
    elseif name == "btn_r3" or string.sub(name, 1, 7) == "btn_rs_" then
        return "btn_rs"
    end
    return name
end

-- A game picture counts until VISE could not ask the game for its set.
local function game_picture(name: string): any
    local gp = GAME_PICTURES[name]
    if gp ~= nil then
        local s = sets[gp.set]
        if s ~= nil and s.failed then
            return nil
        end
    end
    return gp
end

function Draw.has_icon(name: string): boolean
    local b = base_button(name)
    return game_picture(name) ~= nil or ICONS[name] ~= nil or BUTTON_DISC[b] ~= nil or BUTTON_PILL[b] ~= nil
end

-- The box a controller button takes where a round one is h high: the game's
-- icons keep their own shapes (LB is as wide as A and 0.6 as tall).
function Draw.button_size(name: string, h: number): (number, number)
    local r, a = ICONS[name], ICONS.btn_a
    if r ~= nil and a ~= nil then
        return r[3] * h / a[4], r[4] * h / a[4]
    elseif BUTTON_PILL[base_button(name)] ~= nil then
        return h, h * 0.6
    end
    return h, h
end

local function draw_button(name: string, x: number, y: number, w: number, h: number, c: Color?): boolean
    name = base_button(name)
    local disc = c or { 249, 249, 249, 1 }
    local pill = BUTTON_PILL[name]
    local ring = h / 15 -- the game's dark ring: 2 px round a 26 px disc
    if pill ~= nil then
        Draw.round_rect(x, y, w, h, h * 0.3, BUTTON_INK)
        Draw.round_rect(x + ring, y + ring, w - ring * 2, h - ring * 2, h * 0.25, disc)
        Draw.text(pill, x + w / 2, y + h * 0.16, { size = h * 0.72, face = "heavy", color = BUTTON_INK, align = "center" })
        return true
    end
    local letter = BUTTON_DISC[name]
    if letter == nil then
        return false
    end
    Draw.shape("circle", x, y, w, h, BUTTON_INK)
    Draw.shape("circle", x + ring, y + ring, w - ring * 2, h - ring * 2, disc)
    local cx, cy = x + w / 2, y + h / 2
    if letter ~= "" then
        local size = if #letter > 1 then h * 0.5 else h * 0.66
        Draw.text(letter, cx, cy - size * 0.55, { size = size, face = "heavy", color = BUTTON_INK, align = "center" })
    elseif name == "btn_menu" then
        for i = -1, 1 do
            Draw.rect(cx - w * 0.2, cy + i * h * 0.13 - h * 0.035, w * 0.4, h * 0.07, BUTTON_INK)
        end
    elseif name == "btn_view" then
        Draw.frame(cx - w * 0.2, cy - h * 0.16, w * 0.24, h * 0.22, h * 0.05, BUTTON_INK)
        Draw.frame(cx - w * 0.04, cy - h * 0.06, w * 0.24, h * 0.22, h * 0.05, BUTTON_INK)
    else -- dpad: a plus
        Draw.rect(cx - w * 0.07, cy - h * 0.26, w * 0.14, h * 0.52, BUTTON_INK)
        Draw.rect(cx - w * 0.26, cy - h * 0.07, w * 0.52, h * 0.14, BUTTON_INK)
    end
    return true
end

-- Draws a named image in x, y, w, h (tinted by c; white keeps its own colours).
-- Returns false when this atlas has no such image.
-- part: a slice of the image as fractions { u1, v1, u2, v2 } (default all of it).
function Draw.icon(name: string, x: number, y: number, w: number, h: number, c: Color?, part: Rect?): boolean
    local f = part or { 0, 0, 1, 1 }
    local gp = GAME_PICTURES[name]
    if gp ~= nil and set_ready(gp.set) then
        if gp.hash == nil then
            gp.hash = vise.joaat(gp.texture)
        end
        piece(gp.set, gp.hash :: number, x, y, w, h, c, f[1], f[2], f[3], f[4], nil, "image")
        return true
    end
    local r = ICONS[name]
    if r ~= nil then
        local key, hash = text_source()
        piece(key, hash, x, y, w, h, c, (r[1] + r[3] * f[1]) / TW, (r[2] + r[4] * f[2]) / TH,
            (r[1] + r[3] * f[3]) / TW, (r[2] + r[4] * f[4]) / TH, nil, "icon")
        return true
    end
    return draw_button(name, x, y, w, h, c)
end

-- The pixel size of a named image (nil for drawn buttons and unknown names).
function Draw.icon_size(name: string): (number?, number?)
    local gp = game_picture(name)
    if gp ~= nil then
        return gp.w, gp.h
    end
    local r = ICONS[name]
    if r ~= nil then
        return r[3], r[4]
    end
    return nil, nil
end

-- Text -------------------------------------------------------------------

local ELLIPSIS = 0x2026

-- A face name from a face argument: nil / false / "regular" mean "plain", true
-- means "bold". Fonts built before the faces were named call plain "regular".
local function face_name(face: Face?): string
    if face == true then
        return "bold"
    elseif face == nil or face == false or face == "regular" then
        return "plain"
    end
    return face :: string
end

local function font_face(f: any): string
    return if f.face == nil or f.face == "regular" then "plain" else f.face
end

-- The font of a face whose pixel size best fits `size` on this screen: the
-- smallest at least as big, else the biggest. A face the atlas lacks falls back
-- to plain.
local function pick_font(size: number, face_arg: Face?): (number, any)
    local px = size * state.screen_h / UI_H
    local face = face_name(face_arg)
    local has = false
    for _, f in ipairs(Text.fonts) do
        if font_face(f) == face then
            has = true
            break
        end
    end
    if not has then
        face = "plain"
    end
    local best, best_size = nil :: number?, 0
    local biggest, biggest_size = 1, -1
    for i, f in ipairs(Text.fonts) do
        if font_face(f) == face then
            if f.size >= px * 0.95 and (best == nil or f.size < best_size) then
                best, best_size = i, f.size
            end
            if f.size > biggest_size then
                biggest, biggest_size = i, f.size
            end
        end
    end
    local i = best or biggest
    return i, Text.fonts[i]
end

-- Which font the kit draws with ("game" or "kit").
function Draw.font_source(): string
    return if Text == Kit then "kit" else "game"
end

-- Registers non-Latin text (Chinese, Japanese, Korean, Cyrillic, Greek,
-- extended Latin) so VISE rasterizes its glyphs into the supplemental atlas.
-- Returns true when every character in `text` is already ready to draw.
function Draw.need_text(text: string): boolean
    if type(text) ~= "string" or text == "" then
        return true
    end
    local base_map = glyph_index[1]
    local added = false
    for _, code in ipairs(codes(text)) do
        if (base_map == nil or base_map[code] == nil) and extra_glyphs[code] == nil and want_extra_code(code) then
            if not extra_needed[code] and extra_needed_count < EXTRA_MAX_CODES then
                note_missing_code(code)
                added = true
            end
        end
    end
    if added and #extra_pending > 0 then
        flush_extra_pending()
    end
    return Draw.text_ready(text)
end

-- True when every character in `text` is available in the primary or
-- supplemental glyph atlas (or, with no argument, when no glyph build is pending).
function Draw.text_ready(text: string?): boolean
    if text == nil then
        return #extra_pending == 0 and not extra_dirty and not extra_building
    end
    local base_map = glyph_index[1]
    for _, code in ipairs(codes(text)) do
        if want_extra_code(code) then
            if (base_map == nil or base_map[code] == nil) and extra_glyphs[code] == nil then
                return false
            end
        end
    end
    return true
end

local function is_cjk_breakable(code: number): boolean
    return (code >= 0x2E80 and code <= 0x9FFF)
        or (code >= 0xAC00 and code <= 0xD7AF)
        or (code >= 0xF900 and code <= 0xFAFF)
        or (code >= 0xFE30 and code <= 0xFE4F)
        or (code >= 0xFF00 and code <= 0xFFEF)
end

local function advance(fi: number, font: any, code: number): number
    local i = glyph_index[fi][code]
    if i ~= nil then
        return font.glyphs[i + 6]
    end
    if extra_font ~= nil then
        local ei = extra_glyphs[code]
        if ei ~= nil then
            return extra_font.glyphs[ei + 6] * (font.size / extra_font.size)
        end
    end
    note_missing_code(code)
    local fb = glyph_index[fi][63]
    return if fb ~= nil then font.glyphs[fb + 6] else font.size * 0.5
end

-- Width of a line of text at a size (UI units).
function Draw.measure(text: string, size: number?, face: Face?, tracking: number?): number
    local s = size or 24
    local fi, font = pick_font(s, face)
    local scale = s / font.size
    local w = 0
    local cs = codes(text)
    for _, code in ipairs(cs) do
        w += advance(fi, font, code)
    end
    return w * scale + (tracking or 0) * math.max(0, #cs - 1)
end

-- The size whose capitals are `cap` UI units tall in a face.
function Draw.cap_size(cap: number, face: Face?): number
    local _, font = pick_font(cap / 0.7, face)
    local ratio = (font.cap or font.size * 0.7) / font.size
    local size = cap / ratio
    _, font = pick_font(size, face)
    ratio = (font.cap or font.size * 0.7) / font.size
    return cap / ratio
end

-- How tall the capitals of a face are at a size.
function Draw.cap_height(size: number, face: Face?): number
    local _, font = pick_font(size, face)
    return (font.cap or font.size * 0.7) * size / font.size
end

-- Height of one line at a size.
function Draw.line_height(size: number?, face: Face?): number
    local s = size or 24
    local _, font = pick_font(s, face)
    return font.line * s / font.size
end

-- extra: the letter spacing added after each letter (font units).
local function cut_to(cs: { number }, fi: number, font: any, max_w: number, extra: number?): { number }
    local w, out = 0, {}
    local more = extra or 0
    local dots = advance(fi, font, ELLIPSIS)
    local total = 0
    for _, code in ipairs(cs) do
        total += advance(fi, font, code) + more
    end
    if total - more <= max_w then
        return cs
    end
    for _, code in ipairs(cs) do
        local a = advance(fi, font, code) + more
        if w + a + dots > max_w then
            break
        end
        w += a
        table.insert(out, code)
    end
    while #out > 0 and out[#out] == 32 do
        table.remove(out)
    end
    table.insert(out, ELLIPSIS)
    return out
end

-- `track` is the tracking in font units: a gap after every letter but a line's last.
local function wrap_lines(text: string, fi: number, font: any, max_w: number, track: number?): { { number } }
    local t = track or 0
    local lines = {}
    for para in string.gmatch(text .. "\n", "(.-)\n") do
        local line: { number } = {}
        local lw = 0
        local space = advance(fi, font, 32)
        for word in string.gmatch(para, "%S+") do
            local wc = codes(word)
            local ww = t * math.max(0, #wc - 1)
            local has_cjk = false
            for _, code in ipairs(wc) do
                ww += advance(fi, font, code)
                if not has_cjk and is_cjk_breakable(code) then
                    has_cjk = true
                end
            end
            if not has_cjk and ww <= max_w then
                -- a space between words adds its advance and the gaps either side of it
                if #line > 0 and lw + space + 2 * t + ww > max_w then
                    table.insert(lines, line)
                    line, lw = {}, 0
                end
                if #line > 0 then
                    table.insert(line, 32)
                    lw += space + 2 * t
                end
                for _, code in ipairs(wc) do
                    table.insert(line, code)
                end
                lw += ww
            elseif #line > 0 and lw + space + 2 * t + ww <= max_w then
                table.insert(line, 32)
                lw += space + 2 * t
                for _, code in ipairs(wc) do
                    table.insert(line, code)
                end
                lw += ww
            elseif #line == 0 and ww <= max_w then
                for _, code in ipairs(wc) do
                    table.insert(line, code)
                end
                lw = ww
            else
                if #line > 0 then
                    local first_w = advance(fi, font, wc[1])
                    if has_cjk and is_cjk_breakable(wc[1]) and lw + space + 2 * t + first_w <= max_w then
                        table.insert(line, 32)
                        lw += space + 2 * t
                    else
                        table.insert(lines, line)
                        line, lw = {}, 0
                    end
                end
                for _, code in ipairs(wc) do
                    local cw = advance(fi, font, code)
                    local add = if #line > 0 then t + cw else cw
                    if #line > 0 and lw + add > max_w then
                        table.insert(lines, line)
                        line, lw = {}, 0
                        add = cw
                    end
                    table.insert(line, code)
                    lw += add
                end
            end
        end
        table.insert(lines, line)
    end
    return lines
end

local function draw_codes(cs: { number }, fi: number, font: any, x: number, y: number, scale: number,
    c: Color?, tracking: number?)
    local key, hash = text_source()
    local g = font.glyphs
    local map = glyph_index[fi]
    local pen = x
    local tr = tracking or 0
    for _, code in ipairs(cs) do
        local i = map[code]
        if i ~= nil then
            local gx, gy, gw, gh, xoff, adv = g[i + 1], g[i + 2], g[i + 3], g[i + 4], g[i + 5], g[i + 6]
            if code ~= 32 and code ~= 0xA0 then
                piece(key, hash, pen + xoff * scale, y - font.pad * scale, gw * scale, gh * scale, c,
                    gx / TW, gy / TH, (gx + gw) / TW, (gy + gh) / TH, nil, "glyph")
            end
            pen += adv * scale + tr
        elseif extra_font ~= nil and extra_glyphs[code] ~= nil then
            local ei = extra_glyphs[code]
            local eg = extra_font.glyphs
            local gx, gy, gw, gh, xoff, adv = eg[ei + 1], eg[ei + 2], eg[ei + 3], eg[ei + 4], eg[ei + 5], eg[ei + 6]
            local escale = scale * (font.size / extra_font.size)
            local ey = y + font.ascent * scale - (extra_font.pad + extra_font.ascent) * escale
            if code ~= 32 and code ~= 0xA0 then
                piece(Extra.key, Extra.hash, pen + xoff * escale, ey, gw * escale, gh * escale, c,
                    gx / EW, gy / EH, (gx + gw) / EW, (gy + gh) / EH, nil, "glyph")
            end
            pen += adv * escale + tr
        else
            note_missing_code(code)
            local fb = map[63]
            if fb ~= nil then
                local gx, gy, gw, gh, xoff, adv = g[fb + 1], g[fb + 2], g[fb + 3], g[fb + 4], g[fb + 5], g[fb + 6]
                if code ~= 32 and code ~= 0xA0 then
                    piece(key, hash, pen + xoff * scale, y - font.pad * scale, gw * scale, gh * scale, c,
                        gx / TW, gy / TH, (gx + gw) / TW, (gy + gh) / TH, nil, "glyph")
                end
                pen += adv * scale + tr
            end
        end
    end
end

local function codes_width(cs: { number }, fi: number, font: any): number
    local w = 0
    for _, code in ipairs(cs) do
        w += advance(fi, font, code)
    end
    return w
end

-- Draws text with its top-left (or top-centre / top-right with align) at x, y.
-- Returns the width and height it used.
function Draw.text(text: string, x: number, y: number, opts: TextOpts?): (number, number)
    local o: TextOpts = opts or {}
    local size = o.size or 24
    local fi, font = pick_font(size, o.face or o.bold)
    local scale = size / font.size
    local line_h = font.line * scale + (o.line_gap or 0)
    if o.capline then
        y -= ((font.cap_top or font.pad) - font.pad) * scale
    end
    local lines: { { number } }
    if o.wrap ~= nil then
        lines = wrap_lines(text, fi, font, o.wrap / scale, (o.tracking or 0) / scale)
    else
        lines = { codes(text) }
        if o.max_width ~= nil then
            lines[1] = cut_to(lines[1], fi, font, o.max_width / scale, (o.tracking or 0) / scale)
        end
    end
    local widest = 0
    for n, cs in ipairs(lines) do
        local w = codes_width(cs, fi, font) * scale + (o.tracking or 0) * math.max(0, #cs - 1)
        widest = math.max(widest, w)
        local lx = x
        if o.align == "center" then
            lx = x - w / 2
        elseif o.align == "right" then
            lx = x - w
        end
        local ly = y + (n - 1) * line_h
        if o.measure then
            -- measuring only
        elseif state.backend == "raster" then
            local r, g, b, a = color_parts(o.color)
            local align = if o.align == "center" then 1 elseif o.align == "right" then 2 else 0
            local face = o.face
            local weight = if face == "bold" or face == true or o.bold == true then 1
                elseif face == "condensed" then 2
                elseif face == "heavy" then 3
                else 0
            local body = ""
            for _, code in ipairs(cs) do
                body ..= utf8_char(code)
            end
            emit_text(body, lx, ly, size, o.max_width or 0, r, g, b, a, align, weight)
        elseif state.backend == "overlay" then
            local sx, sy = state.screen_w / state.width, state.screen_h / UI_H
            local r, g, b, a = color_parts(o.color)
            local px, py = lx * sx, ly * sy
            if drawable(px) and drawable(py) and drawable(r) and drawable(g) and drawable(b) and drawable(a) then
                local s = {}
                for _, code in ipairs(cs) do
                    table.insert(s, utf8_char(code))
                end
                table.insert(state.overlay, { "text", px, py, table.concat(s), r / 255, g / 255, b / 255, a })
            end
        else
            if o.shadow and state.backend ~= "game" then
                draw_codes(cs, fi, font, lx + scale * 1.5, ly + scale * 1.5, scale, { 0, 0, 0, 0.6 }, o.tracking)
            end
            draw_codes(cs, fi, font, lx, ly, scale, o.color, o.tracking)
        end
    end
    return widest, #lines * line_h - (o.line_gap or 0)
end

-- How many pieces the frame has drawn so far (the game backend caps them).
function Draw.count(): number
    return state.count
end

local function hook_glyph_atlas_sync()
    if glyph_atlas_sync_hooked or not (vise ~= nil and vise.events ~= nil and vise.events.on ~= nil) then
        return
    end
    glyph_atlas_sync_hooked = true
    local ok = pcall(vise.events.on, GLYPH_ATLAS_EVENT, function(payload: any)
        if type(payload) ~= "table" or type(payload.key) ~= "string" then
            return
        end
        if (Extra ~= nil and Extra.key ~= payload.key) or (Extra == nil and extra_needed_count > 0) then
            extra_dirty = true
            state.extra_asked = -math.huge
        end
    end)
    if not ok then
        glyph_atlas_sync_hooked = false
    end
end

-- Hooked now, while the script that requires the kit is loading: later the
-- overlay fallback could not be hooked. It draws nothing unless that
-- fallback is chosen.
Draw.hook_overlay()
hook_glyph_atlas_sync()

return Draw
