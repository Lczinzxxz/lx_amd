--!strict
-- VISE Phone App & Live Canvas Toolkit (`scripts/lib/phone_app.luau`)
-- Provides two complementary building blocks for custom in-game phone apps:
--   1. Native-styled phone app shells (`PhoneApp.create_app`) with status bar,
--      colored header, scrollable rows (action/toggle/choice/header/info/uninstall),
--      keyboard/gamepad navigation, and scissor clipping to the phone screen rect.
--   2. High-speed live RGBA8 pixel canvases (`PhoneApp.create_canvas`) backed by
--      Luau `buffer` + `vise.ui.canvas_*` so scripts can stream 60-144 FPS custom
--      graphics or mini-games in the overlay's calibrated phone rectangle.
--
-- Load via `local PhoneApp = require("phone_app")`.

local PhoneApp = {}

-- Registers a launchable tile on the game's home screen. Call GameUI.update()
-- from the script tick to dispatch on_open.
function PhoneApp.register_home(opts: {
    id: string | number,
    label: string?,
    icon_path: string?,
    icon_key: (string | number)?,
    on_open: ((number) -> ())?,
}): (number?, string?)
    local GameUI = require("game_ui")
    return GameUI.phone.app(opts)
end

export type ColorRGBA = { number }

export type ScreenRect = {
    x: number,
    y: number,
    w: number,
    h: number,
    is_open: boolean,
}

export type AppRow = {
    kind: "action" | "toggle" | "choice" | "header" | "info" | "uninstall",
    label: string,
    detail: string?,
    value: any?,
    choices: { string }?,
    on_select: ((row: AppRow) -> ())?,
    on_change: ((value: any, row: AppRow) -> ())?,
}

export type AppTheme = {
    bg: ColorRGBA?,
    header_bg: ColorRGBA?,
    accent: ColorRGBA?,
    row_bg: ColorRGBA?,
    row_selected: ColorRGBA?,
    text: ColorRGBA?,
    muted: ColorRGBA?,
    danger: ColorRGBA?,
    border: ColorRGBA?,
}

export type AppOptions = {
    id: string,
    title: string,
    subtitle: string?,
    theme: AppTheme?,
    rows: { AppRow }?,
    uninstallable: boolean?,
    on_uninstall: (() -> ())?,
    on_back: (() -> ())?,
}

-- Default normalized (0..1) phone screen rect for 16:9 displays.
PhoneApp.DEFAULT_RECT = {
    x = 0.775,
    y = 0.445,
    w = 0.175,
    h = 0.485,
}

local function pack_rgba(r: number, g: number, b: number, a: number?): number
    local cr = math.clamp(math.floor(r), 0, 255)
    local cg = math.clamp(math.floor(g), 0, 255)
    local cb = math.clamp(math.floor(b), 0, 255)
    local ca = math.clamp(math.floor(a or 255), 0, 255)
    return bit32.bor(
        cr,
        bit32.lshift(cg, 8),
        bit32.lshift(cb, 16),
        bit32.lshift(ca, 24)
    )
end

-- Returns pixel-space phone screen rect `(x, y, w, h, is_open)` using the live
-- overlay viewport and `vise.gameui.phone.screen_rect()` (falling back to
-- `PhoneApp.DEFAULT_RECT` when GameUI is offline).
function PhoneApp.screen_pixels(fallback: { x: number, y: number, w: number, h: number }?): ScreenRect
    local vw, vh = vise.ui.viewport_size()
    if vw <= 0 or vh <= 0 then
        vw = 1920
        vh = 1080
    end

    local nx: number? = nil
    local ny: number? = nil
    local nw: number? = nil
    local nh: number? = nil
    local is_open = false

    if type(vise.gameui) == "table" and type(vise.gameui.phone) == "table" then
        is_open = vise.gameui.phone.is_open()
        local rx, ry, rw, rh = vise.gameui.phone.screen_rect()
        if type(rx) == "number" and type(ry) == "number" and type(rw) == "number" and type(rh) == "number" then
            nx, ny, nw, nh = rx, ry, rw, rh
        end
    end

    local fb = fallback or PhoneApp.DEFAULT_RECT
    local fx = nx or fb.x
    local fy = ny or fb.y
    local fw = nw or fb.w
    local fh = nh or fb.h

    return {
        x = math.floor(fx * vw + 0.5),
        y = math.floor(fy * vh + 0.5),
        w = math.max(64, math.floor(fw * vw + 0.5)),
        h = math.max(96, math.floor(fh * vh + 0.5)),
        is_open = is_open,
    }
end

-- Calibrates the normalized (0..1) phone screen rect for non-16:9 displays.
function PhoneApp.calibrate(x: number, y: number, w: number, h: number): (boolean, string?)
    if type(vise.gameui) ~= "table" or type(vise.gameui.phone) ~= "table" then
        return false, "game ui bridge unavailable"
    end
    return vise.gameui.phone.set_screen_rect(x, y, w, h)
end

-- ---------------------------------------------------------------------------
-- Live RGBA8 Canvas wrapper (60-144 FPS streaming framebuffer)
-- ---------------------------------------------------------------------------

export type LiveCanvas = {
    width: number,
    height: number,
    id: number?,
    pixels: buffer,
    is_valid: (self: LiveCanvas) -> boolean,
    clear: (self: LiveCanvas, r: number, g: number, b: number, a: number?) -> (),
    set_pixel: (self: LiveCanvas, x: number, y: number, r: number, g: number, b: number, a: number?) -> (),
    fill_rect: (self: LiveCanvas, x: number, y: number, w: number, h: number, r: number, g: number, b: number, a: number?) -> (),
    present: (self: LiveCanvas) -> boolean,
    draw: (self: LiveCanvas, x: number, y: number, w: number, h: number, r: number?, g: number?, b: number?, a: number?) -> boolean,
    draw_in_phone: (self: LiveCanvas, padding: number?, r: number?, g: number?, b: number?, a: number?) -> boolean,
    destroy: (self: LiveCanvas) -> boolean,
}

local LiveCanvasMt = {}
LiveCanvasMt.__index = LiveCanvasMt

-- Fills `count` pixels from byte `offset` by doubling copies: one loop step per
-- pixel would exceed the script's execution budget on large canvases.
local function fill_span(buf: buffer, offset: number, count: number, packed: number)
    buffer.writeu32(buf, offset, packed)
    local done = 1
    while done < count do
        local n = math.min(done, count - done)
        buffer.copy(buf, offset + done * 4, buf, offset, n * 4)
        done += n
    end
end

function LiveCanvasMt:is_valid(): boolean
    return self.id ~= nil
end

function LiveCanvasMt:clear(r: number, g: number, b: number, a: number?)
    fill_span(self.pixels, 0, self.width * self.height, pack_rgba(r, g, b, a))
end

function LiveCanvasMt:set_pixel(x: number, y: number, r: number, g: number, b: number, a: number?)
    local ix = math.floor(x)
    local iy = math.floor(y)
    if not (ix >= 0 and iy >= 0 and ix < self.width and iy < self.height) then
        return
    end
    buffer.writeu32(self.pixels, (iy * self.width + ix) * 4, pack_rgba(r, g, b, a))
end

function LiveCanvasMt:fill_rect(
    x: number,
    y: number,
    w: number,
    h: number,
    r: number,
    g: number,
    b: number,
    a: number?
)
    if x ~= x or y ~= y or w ~= w or h ~= h then
        return
    end
    local x0 = math.max(0, math.floor(x))
    local y0 = math.max(0, math.floor(y))
    local x1 = math.min(self.width, math.floor(x + w))
    local y1 = math.min(self.height, math.floor(y + h))
    if not (x1 > x0 and y1 > y0) then
        return
    end
    local buf = self.pixels
    local width = self.width
    local first = (y0 * width + x0) * 4
    fill_span(buf, first, x1 - x0, pack_rgba(r, g, b, a))
    for py = y0 + 1, y1 - 1 do
        buffer.copy(buf, (py * width + x0) * 4, buf, first, (x1 - x0) * 4)
    end
end

function LiveCanvasMt:present(): boolean
    if self.id == nil then
        return false
    end
    return vise.ui.canvas_update(self.id, self.pixels)
end

function LiveCanvasMt:draw(
    x: number,
    y: number,
    w: number,
    h: number,
    r: number?,
    g: number?,
    b: number?,
    a: number?
): boolean
    if self.id == nil then
        return false
    end
    return vise.ui.canvas_draw(self.id, x, y, w, h, r, g, b, a)
end

function LiveCanvasMt:draw_in_phone(
    padding: number?,
    r: number?,
    g: number?,
    b: number?,
    a: number?
): boolean
    if self.id == nil then
        return false
    end
    local rect = PhoneApp.screen_pixels()
    local pad = if type(padding) == "number" and padding == padding and padding > 0 then padding else 0
    local draw_x = rect.x + pad
    local draw_y = rect.y + pad
    local draw_w = math.max(1, rect.w - pad * 2)
    local draw_h = math.max(1, rect.h - pad * 2)
    vise.ui.push_clip_rect(rect.x, rect.y, rect.w, rect.h)
    local ok = vise.ui.canvas_draw(self.id, draw_x, draw_y, draw_w, draw_h, r, g, b, a)
    vise.ui.pop_clip_rect()
    return ok
end

function LiveCanvasMt:destroy(): boolean
    if self.id == nil then
        return false
    end
    local id = self.id
    self.id = nil
    return vise.ui.canvas_destroy(id)
end

function PhoneApp.create_canvas(width: number, height: number): LiveCanvas?
    local w = math.floor(width)
    local h = math.floor(height)
    if not (w >= 1 and h >= 1 and w <= 1024 and h <= 1024) then
        return nil
    end
    local id = vise.ui.canvas_create(w, h)
    if id == nil then
        return nil
    end
    local self = {
        width = w,
        height = h,
        id = id,
        pixels = buffer.create(w * h * 4),
    }
    setmetatable(self, LiveCanvasMt)
    return (self :: any) :: LiveCanvas
end

-- ---------------------------------------------------------------------------
-- Native-styled Phone App Shell (clipped inside VI's phone screen rect)
-- ---------------------------------------------------------------------------

local DEFAULT_THEME = {
    bg = { 0.06, 0.07, 0.10, 0.96 },
    header_bg = { 0.11, 0.13, 0.20, 0.98 },
    accent = { 0.98, 0.28, 0.56, 1.00 },
    row_bg = { 0.11, 0.13, 0.18, 0.92 },
    row_selected = { 0.22, 0.18, 0.30, 0.98 },
    text = { 0.95, 0.96, 0.99, 1.00 },
    muted = { 0.62, 0.66, 0.76, 1.00 },
    danger = { 0.92, 0.25, 0.32, 1.00 },
    border = { 0.24, 0.27, 0.36, 0.90 },
}

-- The 1-based index a choice row shows: its value, or the first choice when the value is not
-- a finite number (NaN or infinite values would index nothing and stop the drawing).
local function choice_index(row: AppRow): number
    local value = row.value
    if type(value) ~= "number" or value ~= value or value == math.huge or value == -math.huge then
        return 1
    end
    return math.clamp(math.floor(value), 1, #(row.choices :: { string }))
end

local function row_is_selectable(row: AppRow): boolean
    return row.kind ~= "header" and row.kind ~= "info"
end

export type AppInstance = {
    id: string,
    title: string,
    subtitle: string,
    rows: { AppRow },
    selected: number,
    scroll: number,
    visible: boolean,
    installed: boolean,
    theme: typeof(DEFAULT_THEME),
    set_rows: (self: AppInstance, rows: { AppRow }) -> (),
    move_selection: (self: AppInstance, delta: number) -> (),
    activate_selected: (self: AppInstance) -> (),
    adjust_selected: (self: AppInstance, delta: number) -> (),
    handle_input: (self: AppInstance) -> string?,
    draw: (self: AppInstance, custom_body: ((x: number, y: number, w: number, h: number) -> ())?) -> (),
}

local AppMt = {}
AppMt.__index = AppMt

local function find_first_selectable(rows: { AppRow }): number
    for i = 1, #rows do
        if row_is_selectable(rows[i]) then
            return i
        end
    end
    return 1
end

function AppMt:set_rows(rows: { AppRow })
    self.rows = rows
    if self.selected < 1 or self.selected > #rows or (#rows > 0 and not row_is_selectable(rows[self.selected])) then
        self.selected = find_first_selectable(rows)
    end
    self.scroll = 0
end

function AppMt:move_selection(delta: number)
    local count = #self.rows
    if count == 0 or delta ~= delta or delta == 0 then
        return
    end
    local step = if delta > 0 then 1 else -1
    local idx = math.clamp(math.floor(self.selected), 1, count)
    for _ = 1, count do
        idx += step
        if idx < 1 then
            idx = count
        elseif idx > count then
            idx = 1
        end
        if row_is_selectable(self.rows[idx]) then
            self.selected = idx
            return
        end
    end
end

function AppMt:adjust_selected(delta: number)
    local row = self.rows[self.selected]
    if row == nil or not row_is_selectable(row) then
        return
    end
    local step = if type(delta) == "number" and delta == delta then math.floor(delta) else 0
    if step == 0 then
        return
    end
    if row.kind == "toggle" then
        row.value = not (row.value == true)
        if row.on_change ~= nil then
            row.on_change(row.value, row)
        end
    elseif row.kind == "choice" and row.choices ~= nil and #row.choices > 0 then
        local next_idx = ((choice_index(row) - 1 + step) % #row.choices) + 1
        row.value = next_idx
        if row.on_change ~= nil then
            row.on_change(next_idx, row)
        end
    end
end

function AppMt:activate_selected()
    local row = self.rows[self.selected]
    if row == nil or not row_is_selectable(row) then
        return
    end
    if row.kind == "toggle" or row.kind == "choice" then
        self:adjust_selected(1)
    elseif row.kind == "uninstall" then
        self.installed = false
        self.visible = false
        if row.on_select ~= nil then
            row.on_select(row)
        elseif self._on_uninstall ~= nil then
            self._on_uninstall()
        end
    elseif row.on_select ~= nil then
        row.on_select(row)
    end
end

-- Call once per tick while the app is open to drive arrow/gamepad navigation.
-- Returns "up" | "down" | "left" | "right" | "accept" | "back" | nil.
function AppMt:handle_input(): string?
    if not self.visible or not self.installed then
        return nil
    end
    if vise.input.just_pressed("UP") or vise.input.pad_just_pressed("DPAD_UP") then
        self:move_selection(-1)
        return "up"
    end
    if vise.input.just_pressed("DOWN") or vise.input.pad_just_pressed("DPAD_DOWN") then
        self:move_selection(1)
        return "down"
    end
    if vise.input.just_pressed("LEFT") or vise.input.pad_just_pressed("DPAD_LEFT") then
        self:adjust_selected(-1)
        return "left"
    end
    if vise.input.just_pressed("RIGHT") or vise.input.pad_just_pressed("DPAD_RIGHT") then
        self:adjust_selected(1)
        return "right"
    end
    if vise.input.just_pressed("ENTER") or vise.input.pad_just_pressed("A") then
        self:activate_selected()
        return "accept"
    end
    if vise.input.just_pressed("BACKSPACE") or vise.input.pad_just_pressed("B") then
        if self._on_back ~= nil then
            self._on_back()
        else
            self.visible = false
        end
        return "back"
    end
    return nil
end

function AppMt:draw(custom_body: ((x: number, y: number, w: number, h: number) -> ())?)
    if not self.visible or not self.installed then
        return
    end

    local rect = PhoneApp.screen_pixels()
    local x, y, w, h = rect.x, rect.y, rect.w, rect.h
    local th = self.theme

    vise.ui.push_clip_rect(x, y, w, h)

    -- Phone screen backdrop + subtle bezel border
    vise.ui.draw_rect(x, y, w, h, th.bg[1], th.bg[2], th.bg[3], th.bg[4], 14)
    vise.ui.draw_rect_outline(x, y, w, h, th.border[1], th.border[2], th.border[3], th.border[4], 14, 1.5)

    -- Compact phone status bar
    local status_h = 20
    vise.ui.draw_rect(x, y, w, status_h, 0.03, 0.04, 0.06, 0.92, 0)
    vise.ui.draw_text(x + 10, y + 3, "VISE OS", th.muted[1], th.muted[2], th.muted[3], th.muted[4])
    vise.ui.draw_text(x + w - 42, y + 3, "5G", th.accent[1], th.accent[2], th.accent[3], th.accent[4])

    -- App header bar
    local header_y = y + status_h
    local header_h = if self.subtitle ~= "" then 46 else 34
    vise.ui.draw_rect(x, header_y, w, header_h, th.header_bg[1], th.header_bg[2], th.header_bg[3], th.header_bg[4], 0)
    vise.ui.draw_rect(x, header_y + header_h - 2, w, 2, th.accent[1], th.accent[2], th.accent[3], th.accent[4], 0)
    vise.ui.draw_text(x + 12, header_y + 7, self.title, th.text[1], th.text[2], th.text[3], th.text[4])
    if self.subtitle ~= "" then
        vise.ui.draw_text(x + 12, header_y + 24, self.subtitle, th.muted[1], th.muted[2], th.muted[3], th.muted[4])
    end

    -- Footer hint strip
    local footer_h = 24
    local footer_y = y + h - footer_h
    local body_y = header_y + header_h + 8
    local body_h = math.max(16, footer_y - body_y - 6)

    if custom_body ~= nil then
        vise.ui.push_clip_rect(x + 6, body_y, math.max(1, w - 12), body_h)
        custom_body(x + 6, body_y, math.max(1, w - 12), body_h)
        vise.ui.pop_clip_rect()
    else
        -- Scrollable native-styled row list
        local row_h = 34
        local row_gap = 6
        local step = row_h + row_gap
        local visible_rows = math.max(1, math.floor((body_h + row_gap) / step))

        if self.selected <= self.scroll then
            self.scroll = math.max(0, self.selected - 1)
        elseif self.selected > self.scroll + visible_rows then
            self.scroll = self.selected - visible_rows
        end

        local draw_y = body_y
        local first_i = self.scroll + 1
        local last_i = math.min(#self.rows, self.scroll + visible_rows)
        for i = first_i, last_i do
            local row = self.rows[i]
            local is_sel = (i == self.selected)
            if row.kind == "header" then
                vise.ui.draw_text(
                    x + 12,
                    draw_y + 8,
                    string.upper(row.label),
                    th.accent[1],
                    th.accent[2],
                    th.accent[3],
                    th.accent[4]
                )
            elseif row.kind == "info" then
                vise.ui.draw_text(
                    x + 12,
                    draw_y + 8,
                    row.label,
                    th.muted[1],
                    th.muted[2],
                    th.muted[3],
                    th.muted[4]
                )
            else
                local bg = if is_sel then th.row_selected else th.row_bg
                vise.ui.draw_rect(x + 8, draw_y, w - 16, row_h, bg[1], bg[2], bg[3], bg[4], 7)
                if is_sel then
                    vise.ui.draw_rect(x + 8, draw_y + 4, 3, row_h - 8, th.accent[1], th.accent[2], th.accent[3], th.accent[4], 2)
                end

                local label_col = if row.kind == "uninstall" then th.danger else th.text
                vise.ui.draw_text(
                    x + 18,
                    draw_y + 9,
                    row.label,
                    label_col[1],
                    label_col[2],
                    label_col[3],
                    label_col[4]
                )

                local right_text: string? = row.detail
                if row.kind == "toggle" then
                    right_text = if row.value == true then "ON" else "OFF"
                elseif row.kind == "choice" and row.choices ~= nil and #row.choices > 0 then
                    right_text = "< " .. row.choices[choice_index(row)] .. " >"
                end

                if right_text ~= nil and right_text ~= "" then
                    local tw, _ = vise.ui.measure_text(right_text)
                    local rx = x + w - 18 - math.max(tw, #right_text * 7)
                    local val_col = if row.kind == "toggle" and row.value == true then th.accent else th.muted
                    vise.ui.draw_text(rx, draw_y + 9, right_text, val_col[1], val_col[2], val_col[3], val_col[4])
                end
            end
            draw_y += step
        end
    end

    vise.ui.draw_rect(x, footer_y, w, footer_h, 0.03, 0.04, 0.06, 0.94, 0)
    vise.ui.draw_text(x + 10, footer_y + 4, "ENTER Select   BKSP Back", th.muted[1], th.muted[2], th.muted[3], th.muted[4])

    vise.ui.pop_clip_rect()
end

function PhoneApp.create_app(opts: AppOptions): AppInstance
    local src_theme = opts.theme or {}
    local theme = {
        bg = src_theme.bg or DEFAULT_THEME.bg,
        header_bg = src_theme.header_bg or DEFAULT_THEME.header_bg,
        accent = src_theme.accent or DEFAULT_THEME.accent,
        row_bg = src_theme.row_bg or DEFAULT_THEME.row_bg,
        row_selected = src_theme.row_selected or DEFAULT_THEME.row_selected,
        text = src_theme.text or DEFAULT_THEME.text,
        muted = src_theme.muted or DEFAULT_THEME.muted,
        danger = src_theme.danger or DEFAULT_THEME.danger,
        border = src_theme.border or DEFAULT_THEME.border,
    }

    local rows: { AppRow } = {}
    if opts.rows ~= nil then
        for i = 1, #opts.rows do
            rows[i] = opts.rows[i]
        end
    end
    if opts.uninstallable == true then
        table.insert(rows, {
            kind = "uninstall",
            label = "Uninstall App",
            detail = "Hide",
            on_select = nil,
        })
    end

    local self: any = {
        id = opts.id,
        title = opts.title,
        subtitle = opts.subtitle or "",
        rows = rows,
        selected = find_first_selectable(rows),
        scroll = 0,
        visible = false,
        installed = true,
        theme = theme,
        _on_uninstall = opts.on_uninstall,
        _on_back = opts.on_back,
    }
    setmetatable(self, AppMt)
    return self :: AppInstance
end

return PhoneApp
