--!strict
-- pengvin_phone_folder (`scripts/vise_phone_folder.luau`)
-- Native VISE multi-app phone folder for PengVIn.
--
-- When 2 or more custom phone apps are registered (Luau VISE apps or native
-- C/Rust mods such as PandaMart), VISE's PengVIn host routes them into a
-- single "Apps" folder tile on slot 16 instead of using sideways multipage
-- cycling. Opening the tile renders a frosted rounded folder grid directly
-- on the phone's display.

local ok_draw, Draw = pcall(require, "ui_kit_draw")
if not ok_draw or type(Draw) ~= "table" then
    vise.log("pengvin_phone_folder: ui_kit_draw not available; folder UI inactive")
    return
end

local FOLDER_APP_NAME = "pengvin_phone_folder"
local FOLDER_ICON_PATH = "lib/pengvin_phone_folder_icon.png"
local FOLDER_ICON_NAME = "pengvin_phone_folder_icon"

local TOPIC_ASK = "pengvin_phone_folder:ask"
local TOPIC_APPS = "pengvin_phone_folder:apps"
local TOPIC_OPEN = "pengvin_phone_folder:open"

local COLS = 3
local MAX_ROWS_PER_PAGE = 3
local PAGE_SIZE = COLS * MAX_ROWS_PER_PAGE

local RT_W, RT_H = 690, 1206
local PHONE_FACE = { -0.0426, 0.0358, -0.0572, 0.0802, 0 }
-- Longest wait for the phone to read back its own surface before a launch goes ahead anyway.
local HANDOVER_TIMEOUT = 0.85
-- What the home screen's Select carries when a tile is picked.
local HOME_SELECT = 0xE15DE0A1

local HASH: { [string]: string } = {
    ["HUD::SET_TEXT_RENDER_ID"] = "0xD72A98A81AAF321E",
    ["HUD::GET_DEFAULT_SCRIPT_RENDERTARGET_RENDER_ID"] = "0x92C93F43E72CA7D7",
    ["GRAPHICS::_ALLOCATE_RENDER_TARGET"] = "0x1C97BB4B57671734",
    ["GRAPHICS::_DEALLOCATE_RENDER_TARGET"] = "0xB349B42239365CDF",
    ["GRAPHICS::_UPDATE_RENDER_TARGET_ON_ENTITY"] = "0x8322B5196D98C143",
    ["HUD::_GET_ENTITY_RENDER_TARGET_ID"] = "0x05DB53CE80F94EE6",
    ["GRAPHICS::GET_SCREEN_COORD_FROM_WORLD_COORD"] = "0x3374F13934AF2850",
    ["GRAPHICS::GET_ACTUAL_SCREEN_RESOLUTION"] = "0xB7AE79EB148BBA50",
    ["ENTITY::GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS"] = "0x4F1ED7B7E7660CD7",
    ["LOCALIZATION::GET_CURRENT_LANGUAGE"] = "0x397CA033246E825A",
}

local BLOCK_CONTROLS = {
    0x911CB09E, 0x0DC15ADD, 0x6319DB71, 0x4403F97F, 0xB1DA5574, 0x05CA7C52,
    0xAD7FCC5B, 0x1AF81D9E, 0xA65EBAB4, 0x65F9EC5B, 0x82A9B758, 0xDEB34313,
    0x43DBF61F, 0x37933367, 0xC7B5340A, 0x308588E6, 0x22A3B800, 0x156F7119,
    0xD596CFB0, 0x771D6E13, 0x7C0162C0, 0x4CF871D0,
}

local PAD_BTNS = { "DPAD_UP", "DPAD_DOWN", "DPAD_LEFT", "DPAD_RIGHT", "A", "B" }
local KEY_VKS = {
    { 0x26 },             -- Up
    { 0x28 },             -- Down
    { 0x25 },             -- Left
    { 0x27 },             -- Right
    { 0x0D },             -- Enter
    { 0x08, 0x1B },       -- Backspace / Esc
}
local DIR_UP, DIR_DOWN, DIR_LEFT, DIR_RIGHT, ACT_ACCEPT, ACT_BACK = 1, 2, 3, 4, 5, 6
local REPEAT_DELAY = 0.30
local REPEAT_INTERVAL = 0.11
local RELEASE_SETTLE_TICKS = 3

local PALETTE = {
    bg_top = { 74, 80, 94, 1 },
    bg_bottom = { 54, 58, 70, 1 },
    card_fill = { 132, 136, 148, 0.74 },
    card_border = { 255, 255, 255, 0.16 },
    select_ring = { 255, 255, 255, 1 },
    tile_bg = { 46, 50, 62, 1 },
    text_primary = { 248, 250, 254, 1 },
    text_muted = { 216, 222, 232, 0.90 },
    dot_active = { 248, 250, 254, 0.95 },
    dot_idle = { 255, 255, 255, 0.35 },
    locked_tint = { 255, 255, 255, 0.38 },
}

local BADGE_COLORS = {
    { 226, 68, 96, 1 },   -- coral
    { 48, 168, 228, 1 },  -- sky
    { 54, 186, 126, 1 },  -- emerald
    { 148, 96, 232, 1 },  -- violet
    { 236, 148, 42, 1 },  -- amber
    { 64, 122, 232, 1 },  -- cobalt
}

local STRINGS: { [string]: { title: string, empty: string } } = {
    en = { title = "Apps", empty = "No apps" },
    de = { title = "Apps", empty = "Keine Apps" },
    fr = { title = "Applis", empty = "Aucune appli" },
    es = { title = "Apps", empty = "Sin apps" },
    it = { title = "App", empty = "Nessuna app" },
    pt = { title = "Apps", empty = "Sem apps" },
    pl = { title = "Aplikacje", empty = "Brak aplikacji" },
}

local LANG_HASH_MAP: { [number]: string } = {}
for _, pair in {
    { "en", "en" }, { "fr", "fr" }, { "de", "de" }, { "it", "it" },
    { "es", "es" }, { "es-mx", "es" }, { "mx", "es" },
    { "pt", "pt" }, { "pt-br", "pt" }, { "br", "pt" }, { "pl", "pl" },
} do
    LANG_HASH_MAP[vise.joaat(pair[1])] = pair[2]
end
local LANG_ID_MAP = { [0] = "en", [1] = "fr", [2] = "de", [3] = "it", [4] = "es", [5] = "pt", [6] = "pl", [11] = "es" }

type AppItem = {
    id: number,
    name: string,
    label: string,
    icon: string,
    picture: string,
    locked: boolean,
    native_ui: boolean,
}

local clock = 0.0
local lang = "en"
local lang_timer = -1.0
local lang_raw: any = nil
local logged: { [string]: boolean } = {}

local apps: { AppItem } = {}
local heard_host = false
local ask_timer = 0.0
local folder_app_id: number? = nil
local register_retry_at = 0.0

local state = {
    open = false,
    mode = "phone",
    sel = 1,
    release_guard = false,
    release_clear_ticks = 0,
    -- Launch waiting for the phone to have its own surface back (step_handover).
    handover = nil :: { id: number, at: number }?,
}

local phone = {
    ent = nil :: string?,
    rt = -1,
    on = nil :: string?,
    was_rt = -1,
    fails = 0,
    warm = 0,
}
local default_rt_id: number? = nil
local select_held = false -- the home screen's Select is ours (sync_select_watch)

local held = { false, false, false, false, false, false }
local hold_time = { 0.0, 0.0, 0.0, 0.0 }
local next_repeat = { 0.0, 0.0, 0.0, 0.0 }

local function log_once(key: string, msg: string)
    if not logged[key] then
        logged[key] = true
        vise.log("pengvin_phone_folder: " .. msg)
    end
end

local function native_call(name: string, sig: string, ...: any): (boolean, ...any)
    return pcall(vise.native.call, HASH[name] or name, sig, ...)
end

local function strings_for_lang(): { title: string, empty: string }
    return STRINGS[lang] or STRINGS.en
end

local function resolve_lang(n: any): string
    if type(n) ~= "number" then
        return "en"
    end
    return LANG_HASH_MAP[n % 4294967296] or LANG_ID_MAP[n] or "en"
end

local function valid_handle(h: any): boolean
    return type(h) == "string" and vise.native.handle_valid(h)
end

local function entity_exists(h: string): boolean
    local ok, exists = native_call("ENTITY::DOES_ENTITY_EXIST", "h->b", h)
    return ok and exists == true
end

local function player_ped(): string?
    local ok, ped = native_call("PLAYER::PLAYER_PED_ID", "->h")
    return if ok and valid_handle(ped) then ped else nil
end

local function phone_api(): any
    local g = vise.gameui
    if type(g) ~= "table" or type(g.phone) ~= "table" then
        return nil
    end
    local ok, avail = pcall(g.available)
    return if ok and avail == true then g.phone else nil
end

local function phone_is_open(): boolean
    local ph = phone_api()
    if ph == nil or type(ph.is_open) ~= "function" then
        return false
    end
    local ok, open = pcall(ph.is_open)
    return ok and open == true
end

-- An app has claimed the phone's screen (phone.overlay_set). The folder never claims it itself,
-- so this is always another app. False when VISE cannot tell.
local function app_on_screen(): boolean
    local ph = phone_api()
    if ph == nil or type(ph.screen_state) ~= "function" then
        return false
    end
    local ok, screen = pcall(ph.screen_state)
    return ok and type(screen) == "table" and screen.native_overlay_busy == true
end

-- Takes the home screen's Select from the phone, or gives it back. A refused call leaves
-- select_held as it was, so the next tick tries again.
local function hold_select(on: boolean)
    if select_held == on then
        return
    end
    local g = vise.gameui
    local ph = if type(g) == "table" then g.phone else nil
    if type(ph) ~= "table" or type(ph.select_watch) ~= "function" then
        return
    end
    local ok, done, why = pcall(ph.select_watch, HOME_SELECT, on)
    if ok and done == true then
        select_held = on
    else
        log_once(
            if on then "select_hold" else "select_release",
            (if on then "home Select not held: " else "home Select not released yet: ")
                .. tostring(if ok then why else done)
        )
    end
end

-- The home screen stays live behind the folder: while the folder is up, hands over to an app or
-- waits for its buttons to be let go, A must not pick the tile behind it again.
local function sync_select_watch()
    hold_select((state.open or state.handover ~= nil or state.release_guard) and phone_is_open())
end

local function find_phone_entity(): string?
    local ped = player_ped()
    if ped == nil then
        return nil
    end
    local ok_m, model = native_call("MOBILE::_GET_MOBILE_PHONE_MODEL_FOR_PED", "h->u32", ped)
    for _, getter in { "ENTITY::_GET_ENTITY_ATTACHED_TO_PED_RIGHT_HAND", "ENTITY::_GET_ENTITY_ATTACHED_TO_PED_LEFT_HAND" } do
        local ok, ent = native_call(getter, "h->h", ped)
        if ok and valid_handle(ent) then
            local ok2, em = native_call("ENTITY::GET_ENTITY_MODEL", "h->u32", ent)
            if ok2 and ok_m and type(em) == "number" and em ~= 0 and em == model then
                return ent
            end
        end
    end
    return nil
end

local function entity_rt_id(ent: any): number?
    if ent == nil or not valid_handle(ent) or not entity_exists(ent) then
        return nil
    end
    local ok, id = native_call("HUD::_GET_ENTITY_RENDER_TARGET_ID", "h,i32->i32", ent, 0)
    return if ok and type(id) == "number" then id else nil
end

local function phone_attach(): boolean
    if phone.rt >= 0 and phone.on ~= nil and valid_handle(phone.on) and entity_exists(phone.on) then
        return true
    end
    if phone.fails >= 3 then
        return false
    end
    local ent = find_phone_entity()
    if ent == nil then
        return false
    end
    if phone.rt < 0 then
        local ok, id = native_call("GRAPHICS::_ALLOCATE_RENDER_TARGET", "i32,i32,i32,b->i32", RT_W, RT_H, 28, false)
        if not ok or type(id) ~= "number" or id < 0 then
            phone.fails += 1
            return false
        end
        phone.rt = id
    end
    if phone.on ~= ent and phone.warm < 2 then
        phone.ent = ent
        return true
    end
    if phone.on ~= ent then
        local ok, prev = native_call("HUD::_GET_ENTITY_RENDER_TARGET_ID", "h,i32->i32", ent, 0)
        phone.was_rt = if ok and type(prev) == "number" and prev ~= phone.rt then prev else -1
        native_call("GRAPHICS::_UPDATE_RENDER_TARGET_ON_ENTITY", "h,i32,i32->i32", ent, 0, phone.rt)
        phone.on = ent
    end
    return true
end

-- Puts the phone's own surface back on its display; ours stays allocated until phone_free.
local function phone_restore()
    if phone.on ~= nil and valid_handle(phone.on) and entity_exists(phone.on) and phone.was_rt >= 0 then
        native_call("GRAPHICS::_UPDATE_RENDER_TARGET_ON_ENTITY", "h,i32,i32->i32", phone.on, 0, phone.was_rt)
    end
end

local function phone_free()
    if phone.rt >= 0 then
        native_call("GRAPHICS::_DEALLOCATE_RENDER_TARGET", "i32->", phone.rt)
    end
    phone.rt, phone.on, phone.was_rt, phone.warm = -1, nil, -1, 0
end

local function phone_detach()
    phone_restore()
    phone_free()
end

local function screen_size(): (number, number)
    local bw, bh = buffer.create(8), buffer.create(8)
    if native_call("GRAPHICS::GET_ACTUAL_SCREEN_RESOLUTION", "buf,buf->", bw, bh) then
        local w, h = buffer.readi32(bw, 0), buffer.readi32(bh, 0)
        if w >= 320 and h >= 200 and w <= 16384 and h <= 16384 then
            return w, h
        end
    end
    return 1920, 1080
end

local function world_to_screen(x: number, y: number, z: number, sw: number, sh: number): (number?, number?)
    local bx, by = buffer.create(8), buffer.create(8)
    local ok, on = native_call("GRAPHICS::GET_SCREEN_COORD_FROM_WORLD_COORD", "v3,buf,buf->b", x, y, z, bx, by)
    if not ok or on ~= true then
        return nil, nil
    end
    local fx, fy = buffer.readf32(bx, 0), buffer.readf32(by, 0)
    if not (fx > -0.5 and fx < 1.5 and fy > -0.5 and fy < 1.5) then
        return nil, nil
    end
    return fx * sw, fy * sh
end

local function phone_screen_box(sw: number, sh: number): (number?, number?, number?, number?)
    local ent = phone.ent
    if ent == nil or not valid_handle(ent) then
        ent = find_phone_entity()
        phone.ent = ent
    end
    if ent ~= nil then
        local x1, y1, x2, y2 = math.huge, math.huge, -math.huge, -math.huge
        local valid_all = true
        for i = 0, 3 do
            local ox = if i == 0 or i == 3 then PHONE_FACE[1] else PHONE_FACE[2]
            local oz = if i < 2 then PHONE_FACE[4] else PHONE_FACE[3]
            local ok, x, y, z = native_call("ENTITY::GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS", "h,v3->v3", ent, ox, PHONE_FACE[5], oz)
            if not ok or type(x) ~= "number" then
                valid_all = false
                break
            end
            local px, py = world_to_screen(x, y, z, sw, sh)
            if px == nil then
                valid_all = false
                break
            end
            x1, y1 = math.min(x1, px), math.min(y1, py :: number)
            x2, y2 = math.max(x2, px), math.max(y2, py :: number)
        end
        if valid_all and (x2 - x1) >= sw * 0.03 and (y2 - y1) >= sh * 0.08 then
            return x1, y1, x2 - x1, y2 - y1
        end
    end
    local ph = phone_api()
    if ph ~= nil and type(ph.screen_rect) == "function" then
        local ok, rx, ry, rw, rh = pcall(ph.screen_rect)
        if ok and type(rx) == "number" and type(ry) == "number" and type(rw) == "number" and type(rh) == "number"
            and rw > 0.05 and rh > 0.1
        then
            return rx * sw, ry * sh, rw * sw, rh * sh
        end
    end
    return nil, nil, nil, nil
end

-- Event bus wiring with C++ PengVIn VISE host
local bus: any = (vise :: any).events
if type(bus) ~= "table" or type(bus.on) ~= "function" or type(bus.emit) ~= "function" then
    bus = nil
end

local function parse_apps_payload(payload: any): { AppItem }
    local out: { AppItem } = {}
    if type(payload) ~= "table" or type(payload.apps) ~= "table" then
        return out
    end
    for _, entry in payload.apps do
        if type(entry) == "table" and type(entry.id) == "number" and entry.id > 0 then
            local name = if type(entry.name) == "string" then entry.name else ""
            local label = if type(entry.label) == "string" and entry.label ~= "" then entry.label
                elseif name ~= "" then name else "App"
            table.insert(out, {
                id = entry.id,
                name = name,
                label = label,
                icon = if type(entry.icon) == "string" then entry.icon else "",
                picture = if type(entry.picture) == "string" then entry.picture else "",
                locked = entry.locked == true,
                native_ui = entry.native_ui == true,
            })
        end
    end
    return out
end

if bus ~= nil then
    pcall(bus.on, TOPIC_APPS, function(payload: any)
        local list = parse_apps_payload(payload)
        if not heard_host or #list ~= #apps then
            local labels = {}
            for _, a in list do
                table.insert(labels, a.label)
            end
            vise.log(string.format("pengvin_phone_folder: %d app(s): %s", #list, table.concat(labels, ", ")))
        end
        heard_host = true
        apps = list
        if #apps > 0 then
            state.sel = math.clamp(state.sel, 1, #apps)
        else
            state.sel = 1
        end
    end)
end

-- Input helpers
local function key_down(vk: number): boolean
    local ok, v = pcall(vise.input.is_key_down, vk)
    return ok and v == true
end

local function pad_down(btn: string): boolean
    local ok, v = pcall(vise.input.pad_is_down, btn)
    return ok and v == true
end

local function pad_axis(name: string): number
    local ok, v = pcall(vise.input.pad_axis, name)
    return if ok and type(v) == "number" then v else 0
end

local function read_signals(): { boolean }
    local ly, lx = pad_axis("LEFT_Y"), pad_axis("LEFT_X")
    local sig = {}
    for i = 1, 6 do
        local down = pad_down(PAD_BTNS[i])
        for _, vk in KEY_VKS[i] do
            down = down or key_down(vk)
        end
        sig[i] = down
    end
    sig[DIR_UP] = sig[DIR_UP] or ly > 0.5
    sig[DIR_DOWN] = sig[DIR_DOWN] or ly < -0.5
    sig[DIR_LEFT] = sig[DIR_LEFT] or lx < -0.5
    sig[DIR_RIGHT] = sig[DIR_RIGHT] or lx > 0.5
    return sig
end

local function block_phone_controls()
    for _, h in BLOCK_CONTROLS do
        native_call("PAD::DISABLE_CONTROL_ACTION", "i32,u32,b->", 0, h, false)
    end
end

local function move_selection(sel: number, count: number, dir: number): number
    if count <= 0 then
        return 1
    end
    sel = math.clamp(sel, 1, count)
    if dir == DIR_LEFT then
        return if sel > 1 then sel - 1 else count
    elseif dir == DIR_RIGHT then
        return if sel < count then sel + 1 else 1
    elseif dir == DIR_UP then
        return if sel - COLS >= 1 then sel - COLS else sel
    elseif dir == DIR_DOWN then
        if sel + COLS <= count then
            return sel + COLS
        end
        local row = (sel - 1) // COLS
        local last_row = (count - 1) // COLS
        return if row < last_row then count else sel
    end
    return sel
end

local function signal_launch(id: number)
    if bus ~= nil then
        pcall(bus.emit, TOPIC_OPEN, { id = id })
    end
end

-- The phone already has its own surface back (launch_selected), so only ours is left to free.
local function end_handover()
    if state.handover ~= nil then
        state.handover = nil
        phone_free()
    end
end

-- The folder leaves the display; its buttons stay blocked until they are let go.
local function set_closed()
    state.open = false
    state.release_guard = true
    state.release_clear_ticks = 0
    vise.log("pengvin_phone_folder: closed")
end

local function close_folder()
    phone_detach()
    set_closed()
end

local function open_folder()
    end_handover()
    state.mode = if phone_attach() then "phone" else "screen"
    state.open = true
    vise.log("pengvin_phone_folder: opened (mode=" .. state.mode .. ")")
    state.sel = math.clamp(state.sel, 1, math.max(1, #apps))
    held = read_signals()
    hold_time = { 0.0, 0.0, 0.0, 0.0 }
    next_repeat = { 0.0, 0.0, 0.0, 0.0 }
    if bus ~= nil then
        pcall(bus.emit, TOPIC_ASK, {})
    end
end

local function launch_selected()
    local target = apps[state.sel]
    if target == nil or target.locked then
        return
    end
    vise.log("pengvin_phone_folder: launching " .. target.label)
    if target.native_ui or target.name == "pandamart.phone" then
        -- Native C/Rust phone apps render onto the title's own phone render target rather
        -- than allocating a VISE RT; restore the stock RT immediately before signalling.
        close_folder()
        signal_launch(target.id)
    elseif state.mode == "phone" and phone.on ~= nil and phone.was_rt >= 0 then
        -- Script apps save whatever surface the phone reads back when they open and restore it
        -- when they close, so it must be the phone's own by then. The swap is queued: the phone
        -- can read back ours for a few more ticks, so step_handover signals the app.
        phone_restore()
        set_closed()
        state.handover = { id = target.id, at = clock }
    else
        close_folder()
        signal_launch(target.id)
    end
end

local function monogram_for(label: string): string
    local trimmed = string.gsub(label, "^%s*(.-)%s*$", "%1")
    if trimmed == "" then
        return "?"
    end
    -- Extract up to 2 initials from space/camel-case words (e.g. "PandaMart" -> "PM")
    local upper = {}
    for ch in string.gmatch(trimmed, "%u") do
        table.insert(upper, ch)
        if #upper >= 2 then
            break
        end
    end
    if #upper >= 2 then
        return upper[1] .. upper[2]
    end
    return string.upper(string.sub(trimmed, 1, 1))
end

local function badge_color_for(name: string): { number }
    local h = vise.joaat(name)
    return BADGE_COLORS[(h % #BADGE_COLORS) + 1]
end

local function draw_folder(X: number, Y: number, W: number, H: number)
    local s = W / 618
    local n = #apps
    state.sel = math.clamp(state.sel, 1, math.max(1, n))

    -- Subtle dark wallpaper gradient behind the frosted folder
    Draw.rect(X, Y, W, H, PALETTE.bg_bottom)
    Draw.shape("fade_down", X, Y, W, H * 0.62, PALETTE.bg_top)

    local page_count = math.max(1, (n - 1) // PAGE_SIZE + 1)
    local page = (state.sel - 1) // PAGE_SIZE
    local first_idx = page * PAGE_SIZE + 1
    local last_idx = math.min(n, first_idx + PAGE_SIZE - 1)
    local visible_count = math.max(0, last_idx - first_idx + 1)

    local rows = math.max(1, (visible_count - 1) // COLS + 1)
    local cell_w, cell_h = 168 * s, 210 * s
    local pad_x, pad_y = 24 * s, 24 * s
    local dots_h = if page_count > 1 then 34 * s else 0
    local pw = COLS * cell_w + pad_x * 2
    local ph = rows * cell_h + pad_y * 2 + dots_h
    local px = X + (W - pw) / 2
    local py = Y + (H - ph) / 2 + 28 * s

    local words = strings_for_lang()
    Draw.text(words.title, X + W / 2, py - 90 * s, {
        size = 44 * s,
        face = "bold",
        color = PALETTE.text_primary,
        align = "center",
        max_width = W - 60 * s,
    })

    Draw.round_rect(px - 2 * s, py - 2 * s, pw + 4 * s, ph + 4 * s, 48 * s, PALETTE.card_border)
    Draw.round_rect(px, py, pw, ph, 46 * s, PALETTE.card_fill)

    if n == 0 then
        Draw.text(words.empty, X + W / 2, py + ph / 2 - 16 * s, {
            size = 28 * s,
            color = PALETTE.text_muted,
            align = "center",
            max_width = pw - 40 * s,
        })
        return
    end

    local icon_size = 120 * s
    for idx = first_idx, last_idx do
        local a = apps[idx]
        local local_i = idx - first_idx
        local col = local_i % COLS
        local row = local_i // COLS
        local cx = px + pad_x + col * cell_w + cell_w / 2
        local iy = py + pad_y + row * cell_h + 18 * s
        local ix = cx - icon_size / 2
        local selected = (idx == state.sel)

        if selected then
            Draw.shape("circle", ix - 7 * s, iy - 7 * s, icon_size + 14 * s, icon_size + 14 * s, PALETTE.select_ring)
        end

        if a.picture ~= "" and a.icon ~= "" then
            Draw.shape("circle", ix, iy, icon_size, icon_size, PALETTE.tile_bg)
            Draw.image(
                { key = a.icon, name = a.picture } :: any,
                ix,
                iy,
                icon_size,
                icon_size,
                if a.locked then PALETTE.locked_tint else nil
            )
        else
            local bg = badge_color_for(a.name)
            Draw.shape("circle", ix, iy, icon_size, icon_size, if a.locked then PALETTE.tile_bg else bg)
            local mono = monogram_for(a.label)
            local font_sz = if #mono >= 2 then 42 * s else 50 * s
            Draw.text(mono, cx, iy + icon_size / 2 - font_sz * 0.58, {
                size = font_sz,
                face = "bold",
                color = if a.locked then PALETTE.text_muted else PALETTE.text_primary,
                align = "center",
            })
        end

        Draw.text(a.label, cx, iy + icon_size + 14 * s, {
            size = 24 * s,
            face = if selected then "bold" else nil,
            color = if selected then PALETTE.text_primary else PALETTE.text_muted,
            align = "center",
            max_width = cell_w - 12 * s,
        })
    end

    if page_count > 1 then
        local dot_sz = 10 * s
        local dot_gap = 18 * s
        local total_w = page_count * dot_sz + (page_count - 1) * (dot_gap - dot_sz)
        local dx0 = X + (W - total_w) / 2
        local dy = py + ph - pad_y - dot_sz * 0.5
        for p = 0, page_count - 1 do
            local dx = dx0 + p * dot_gap
            Draw.shape("circle", dx, dy, dot_sz, dot_sz, if p == page then PALETTE.dot_active else PALETTE.dot_idle)
        end
    end
end

local function draw_step(dt: number)
    if not state.open then
        return
    end
    Draw.begin_frame(dt)
    local sw, sh = screen_size()
    Draw.set_screen(sw, sh)
    -- Only claim the 3D phone render target when ui_kit_draw is actually using the
    -- in-title "game" sprite backend; never leave the phone screen black in overlay mode.
    if state.mode == "phone" and Draw.backend() ~= "game" then
        phone_detach()
        state.mode = "screen"
    end
    if state.mode == "phone" then
        if not phone_attach() then
            phone_detach()
            state.mode = "screen"
        else
            if default_rt_id == nil then
                local ok, id = native_call("HUD::GET_DEFAULT_SCRIPT_RENDERTARGET_RENDER_ID", "->i32")
                default_rt_id = if ok and type(id) == "number" then id else 0
            end
            Draw.set_screen(RT_W, RT_H)
            native_call("HUD::SET_TEXT_RENDER_ID", "i32->", phone.rt)
            local ok, err = pcall(draw_folder, 0, 0, Draw.width(), 1080)
            native_call("HUD::SET_TEXT_RENDER_ID", "i32->", default_rt_id)
            if ok and phone.on == nil then
                phone.warm += 1
            end
            Draw.set_screen(sw, sh)
            if not ok then
                log_once("draw_rt", "render-target draw error: " .. tostring(err))
            end
        end
    end
    if state.mode == "screen" then
        local bx, by, bw, bh = phone_screen_box(sw, sh)
        if bx == nil then
            bx, by, bw, bh = sw * 0.505, sh * 0.115, sw * 0.205, sh * 0.70
        end
        local k = 1080 / sh
        local ok, err = pcall(draw_folder, (bx :: number) * k, (by :: number) * k, (bw :: number) * k, (bh :: number) * k)
        if not ok then
            log_once("draw_screen", "screen draw error: " .. tostring(err))
        end
    end
    Draw.end_frame()
end

local function step_handover()
    local handover = state.handover
    if handover == nil then
        return
    end
    if not phone_is_open() then
        end_handover() -- phone put away meanwhile: nothing to launch the app on
    elseif entity_rt_id(phone.on) ~= phone.rt or (clock - handover.at) > HANDOVER_TIMEOUT then
        end_handover()
        signal_launch(handover.id)
    end
end

local function step_registration(): boolean
    local ph = phone_api()
    if ph == nil or type(ph.app_poll) ~= "function" then
        return false
    end
    if folder_app_id == nil and clock >= register_retry_at then
        register_retry_at = clock + 3.0
        local ok_p, key = pcall(vise.gameui.picture_load, FOLDER_ICON_PATH, FOLDER_ICON_NAME)
        if not (ok_p and type(key) == "string") then
            log_once("icon_load", "waiting for " .. FOLDER_ICON_PATH)
            return false
        end
        local ok_a, id = pcall(ph.app_add, FOLDER_APP_NAME, strings_for_lang().title, key)
        if ok_a and type(id) == "number" and id > 0 then
            folder_app_id = id
            log_once("ready", "registered native Apps folder tile")
        end
    end
    if folder_app_id == nil then
        return false
    end
    local ok_poll, opened = pcall(ph.app_poll, folder_app_id)
    return ok_poll and type(opened) == "number" and opened > 0
end

if type(vise.on_tick) == "function" then
    vise.on_tick(function(dt: number)
        if type(dt) ~= "number" or dt ~= dt or dt < 0 then
            return
        end
        clock += math.min(dt, 1.0)
        if not vise.native.available() then
            return
        end

        lang_timer -= dt
        if lang_timer <= 0 then
            lang_timer = 5.0
            local ok_l, raw = native_call("LOCALIZATION::GET_CURRENT_LANGUAGE", "->i32")
            local v = if ok_l then raw else nil
            if v ~= lang_raw then
                lang_raw = v
                lang = resolve_lang(v)
            end
        end

        if bus ~= nil and not heard_host then
            ask_timer -= dt
            if ask_timer <= 0 then
                ask_timer = 2.0
                pcall(bus.emit, TOPIC_ASK, {})
            end
        end

        local launched = step_registration()
        step_handover()

        if state.open then
            local still_open = phone_is_open()
            local sig = read_signals()
            local pressed = {}
            for i = 1, 6 do
                pressed[i] = sig[i] and not held[i]
            end
            held = sig

            for _, dir in { DIR_UP, DIR_DOWN, DIR_LEFT, DIR_RIGHT } do
                if pressed[dir] then
                    state.sel = move_selection(state.sel, #apps, dir)
                    hold_time[dir] = 0.0
                    next_repeat[dir] = REPEAT_DELAY
                elseif sig[dir] then
                    hold_time[dir] += math.min(dt, 0.1)
                    if hold_time[dir] >= next_repeat[dir] then
                        state.sel = move_selection(state.sel, #apps, dir)
                        next_repeat[dir] += REPEAT_INTERVAL
                    end
                else
                    hold_time[dir] = 0.0
                    next_repeat[dir] = REPEAT_DELAY
                end
            end
            if pressed[ACT_ACCEPT] then
                launch_selected()
            elseif pressed[ACT_BACK] then
                close_folder()
            end

            block_phone_controls()
            if state.open and not still_open then
                close_folder()
            end
        else
            if state.handover ~= nil then
                block_phone_controls()
            elseif state.release_guard then
                if pad_down("A") or pad_down("B") or key_down(0x0D) or key_down(0x08) or key_down(0x1B) then
                    state.release_clear_ticks = 0
                    block_phone_controls()
                else
                    state.release_clear_ticks += 1
                    if state.release_clear_ticks >= RELEASE_SETTLE_TICKS then
                        state.release_guard = false
                        state.release_clear_ticks = 0
                    end
                end
            end
            if launched then
                -- A in an app's own menu can also pick the tile behind it.
                if app_on_screen() then
                    vise.log("pengvin_phone_folder: tile pick ignored: an app is on the phone")
                else
                    open_folder()
                end
            end
        end

        sync_select_watch()
        draw_step(dt)
    end)
end

if type(vise.on_unload) == "function" then
    vise.on_unload(function(reason: string)
        hold_select(false)
        if reason ~= "shutdown" then
            phone_detach()
            if folder_app_id ~= nil then
                pcall(vise.gameui.phone.app_remove, folder_app_id)
            end
        end
    end)
end

vise.log("pengvin_phone_folder: loaded")
