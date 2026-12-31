--!strict
-- VISE debug drawing (`scripts/lib/debug_draw.luau`)
--
-- Lines, boxes, spheres, points and labels in the game world, plus a panel of live values,
-- for seeing what a mod is doing while you work on it. Drawn on the VISE overlay HUD, so
-- nothing is added to the game and everything disappears when the script unloads.
--
-- Quick start (require it at the top of your script, not inside a callback):
--   local Debug = require("debug_draw")
--   vise.on_tick(function()
--       Debug.sphere(target, 2.0)                       -- one frame, call it every tick
--       Debug.line(from, to, { color = "red", seconds = 5 })  -- stays 5 seconds
--       Debug.text(ped, "suspect")                      -- a handle follows the entity
--       Debug.watch("speed", speed)                     -- a row in the values panel
--   end)
--
-- A position is { x, y, z }, { x = .., y = .., z = .. }, or an entity handle (the label or
-- shape follows the entity). Options: color ({ r, g, b, a } from 0 to 1, or "red", "green",
-- "blue", "yellow", "white", "cyan", "magenta", "orange"), seconds (0 = this frame only, the
-- default), thickness (pixels, default 2).
--
-- How it works: the library registers its own vise.on_tick and vise.ui.on_hud handlers when
-- it is required. Each tick it projects the shapes queued since the last tick to the screen
-- with GRAPHICS::GET_SCREEN_COORD_FROM_WORLD_COORD (lines are split into pieces, so a line
-- that leaves the screen is drawn up to the edge); the HUD draws the result. A shape with
-- seconds = 0 is drawn once, so code that runs with vise.wait() between frames should pass
-- seconds. At most 4096 points are projected per tick; the panel says how many shapes waited.

local Debug = {}

export type Color = { number }
export type Options = {
    color: (Color | string)?,
    seconds: number?,
    thickness: number?,
}

local NAMED: { [string]: Color } = {
    red = { 1, 0.27, 0.27, 1 },
    green = { 0.3, 1, 0.45, 1 },
    blue = { 0.35, 0.6, 1, 1 },
    yellow = { 1, 0.9, 0.25, 1 },
    white = { 1, 1, 1, 1 },
    cyan = { 0.3, 0.95, 1, 1 },
    magenta = { 1, 0.35, 0.95, 1 },
    orange = { 1, 0.6, 0.2, 1 },
}
local DEFAULT_COLOR = NAMED.green
local MAX_POINTS = 4096
local MAX_QUEUED = 2048 -- shapes kept at once; more are left out
local MAX_PIECES = 16
local PIECE_METRES = 2.0
local CIRCLE_SEGMENTS = 24
local MAX_WATCH_CHARS = 48
local MAX_WATCHES = 32 -- panel rows; a new name past this replaces the stalest row
local PANEL_X, PANEL_Y = 24, 24
local ROW_HEIGHT = 18
local STALE_SECONDS = 2.0

type Shape = {
    kind: string, -- "segments", "ends" (a line whose ends follow entities) or "text"
    anchor: any, -- an entity handle the points are relative to, or nil
    ends: { any }?, -- "ends": the handle (or nil) each end of the line is relative to
    points: { number }, -- x, y, z triples; "segments" pairs them as line pieces
    text: string?,
    color: Color,
    thickness: number,
    expires: number?, -- nil: this frame only
}

local queue: { Shape } = {}
local lines: { number } = {} -- x1, y1, x2, y2 in 0..1, r, g, b, a, thickness (10 per line)
local labels: { any } = {} -- x, y, text, r, g, b, a (7 per label)
local watches: { [string]: { text: string, at: number } } = {}
local watch_order: { string } = {}
local enabled = true
local clock = 0
local waiting = 0 -- timed shapes not projected last tick (over MAX_POINTS), tried again next tick
local skipped = 0 -- shapes left out last tick: one-frame shapes over MAX_POINTS, and adds past MAX_QUEUED
local refused = 0 -- adds past MAX_QUEUED since the last tick
local bx, by = buffer.create(8), buffer.create(8)

-- A number that is not NaN or infinite, else nil. The HUD refuses such numbers with an error,
-- and VISE then stops calling the HUD function, so they must never get that far.
-- (x - x is 0 for every finite number, NaN for NaN and the infinities.)
local function finite(v: any): number?
    if v == nil then
        return nil
    end
    local n = tonumber(v)
    if n ~= nil and n - n == 0 then
        return n
    end
    return nil
end

local function color_of(c: any): Color
    if type(c) == "string" then
        return NAMED[string.lower(c)] or DEFAULT_COLOR
    elseif type(c) == "table" then
        local r, g, b = finite(c[1]), finite(c[2]), finite(c[3])
        if r and g and b then
            return { math.clamp(r, 0, 1), math.clamp(g, 0, 1), math.clamp(b, 0, 1), math.clamp(finite(c[4]) or 1, 0, 1) }
        end
    end
    return DEFAULT_COLOR
end

-- Splits a position into an entity anchor (a handle) or a fixed point.
local function where(p: any): (any, number, number, number)
    if type(p) == "string" then
        return p, 0, 0, 0
    end
    if type(p) ~= "table" then
        error("debug_draw: a position is { x, y, z }, { x =, y =, z = } or an entity handle", 3)
    end
    local x = tonumber(p.x or p[1])
    local y = tonumber(p.y or p[2])
    local z = tonumber(p.z or p[3])
    if not (x and y and z) then
        error("debug_draw: a position needs x, y and z numbers", 3)
    end
    if x - x ~= 0 or y - y ~= 0 or z - z ~= 0 then
        error("debug_draw: a position needs finite x, y and z (not NaN or infinite)", 3)
    end
    return nil, x, y, z
end

local function add(kind: string, anchor: any, points: { number }, opts: Options?, text: string?, ends: { any }?)
    if #queue >= MAX_QUEUED then
        refused += 1
        return
    end
    local o: any = opts or {}
    local seconds = finite(o.seconds) or 0
    table.insert(queue, {
        kind = kind,
        anchor = anchor,
        ends = ends,
        points = points,
        text = text,
        color = color_of(o.color),
        thickness = math.clamp(finite(o.thickness) or 2, 0.5, 16),
        expires = if seconds > 0 then clock + seconds else nil,
    })
end

-- Appends a straight piece from a to b, split so each part projects on its own.
local function push_line(points: { number }, ax: number, ay: number, az: number, bx_: number, by_: number, bz: number, max_pieces: number?)
    local dx, dy, dz = bx_ - ax, by_ - ay, bz - az
    local length = math.sqrt(dx * dx + dy * dy + dz * dz)
    local pieces = math.clamp(math.ceil(length / PIECE_METRES), 1, max_pieces or MAX_PIECES)
    for i = 0, pieces - 1 do
        local t0, t1 = i / pieces, (i + 1) / pieces
        table.insert(points, ax + dx * t0)
        table.insert(points, ay + dy * t0)
        table.insert(points, az + dz * t0)
        table.insert(points, ax + dx * t1)
        table.insert(points, ay + dy * t1)
        table.insert(points, az + dz * t1)
    end
end

-- A line from `from` to `to`. With handles, each end follows its entity.
function Debug.line(from: any, to: any, opts: Options?)
    local a_anchor, ax, ay, az = where(from)
    local b_anchor, bx_, by_, bz = where(to)
    if a_anchor ~= nil or b_anchor ~= nil then
        -- Each end is relative to its own entity: split into pieces when projected.
        add("ends", nil, { ax, ay, az, bx_, by_, bz }, opts, nil, { a_anchor, b_anchor })
        return
    end
    local points = {}
    push_line(points, ax, ay, az, bx_, by_, bz)
    add("segments", nil, points, opts)
end

-- A box around `center`: `size` is one number (a cube) or { x, y, z } in metres. `heading`
-- (degrees, the game's convention) turns it about the vertical axis.
function Debug.box(center: any, size: number | { number }, opts: (Options & { heading: number? })?)
    local anchor, cx, cy, cz = where(center)
    local sx, sy, sz
    if type(size) == "table" then
        sx, sy, sz = finite(size[1]) or 1, finite(size[2]) or 1, finite(size[3]) or 1
    else
        local s = finite(size) or 1
        sx, sy, sz = s, s, s
    end
    local heading = math.rad(finite(opts and (opts :: any).heading) or 0)
    local c, s = math.cos(heading), math.sin(heading)
    local corners = {}
    for i = 0, 7 do
        local lx = (if i % 2 == 0 then -sx else sx) / 2
        local ly = (if math.floor(i / 2) % 2 == 0 then -sy else sy) / 2
        local lz = (if i >= 4 then sz else -sz) / 2
        corners[i] = { cx + lx * c - ly * s, cy + lx * s + ly * c, cz + lz }
    end
    local edges = { 0, 1, 1, 3, 3, 2, 2, 0, 4, 5, 5, 7, 7, 6, 6, 4, 0, 4, 1, 5, 2, 6, 3, 7 }
    local points = table.create(12 * 6) -- 12 edges, usually one piece each
    for i = 1, #edges, 2 do
        local a, b = corners[edges[i]], corners[edges[i + 1]]
        push_line(points, a[1], a[2], a[3], b[1], b[2], b[3], 4)
    end
    add("segments", anchor, points, opts)
end

-- A wire sphere: three circles of `radius` metres around `center`.
function Debug.sphere(center: any, radius: number, opts: Options?)
    local anchor, cx, cy, cz = where(center)
    local r = finite(radius) or 1
    local points = table.create(3 * CIRCLE_SEGMENTS * 6)
    for plane = 1, 3 do
        for i = 0, CIRCLE_SEGMENTS - 1 do
            local a0 = (i / CIRCLE_SEGMENTS) * math.pi * 2
            local a1 = ((i + 1) / CIRCLE_SEGMENTS) * math.pi * 2
            local u0, v0, u1, v1 = math.cos(a0) * r, math.sin(a0) * r, math.cos(a1) * r, math.sin(a1) * r
            if plane == 1 then
                push_line(points, cx + u0, cy + v0, cz, cx + u1, cy + v1, cz, 1)
            elseif plane == 2 then
                push_line(points, cx + u0, cy, cz + v0, cx + u1, cy, cz + v1, 1)
            else
                push_line(points, cx, cy + u0, cz + v0, cx, cy + u1, cz + v1, 1)
            end
        end
    end
    add("segments", anchor, points, opts)
end

-- A small three-axis cross, `size` metres across (default 0.5).
function Debug.point(at: any, opts: (Options & { size: number? })?)
    local anchor, x, y, z = where(at)
    local h = (finite(opts and (opts :: any).size) or 0.5) / 2
    local points = table.create(3 * 6)
    push_line(points, x - h, y, z, x + h, y, z, 1)
    push_line(points, x, y - h, z, x, y + h, z, 1)
    push_line(points, x, y, z - h, x, y, z + h, 1)
    add("segments", anchor, points, opts)
end

-- Words at a place, centred on it. For a handle, `lift` metres above its origin (default 1).
function Debug.text(at: any, text: any, opts: (Options & { lift: number? })?)
    local anchor, x, y, z = where(at)
    if anchor ~= nil then
        z = finite(opts and (opts :: any).lift) or 1
    end
    add("text", anchor, { x, y, z }, opts, tostring(text))
end

local function format_value(value: any): string
    local kind = type(value)
    if kind == "number" then
        if value == math.floor(value) and math.abs(value) < 1e15 then
            return string.format("%d", value)
        end
        return string.format("%.3f", value)
    elseif kind == "string" then
        if string.find(value, "[%z\1-\31\127-\255]") then
            return string.format("<%d bytes>", #value)
        end
        return value
    elseif kind == "table" then
        local x = tonumber(value.x or value[1])
        local y = tonumber(value.y or value[2])
        local z = tonumber(value.z or value[3])
        if x and y and z then
            return string.format("(%.2f, %.2f, %.2f)", x, y, z)
        end
        local n = 0
        for _ in value do
            n += 1
        end
        return string.format("{%d entries}", n)
    end
    return tostring(value)
end

local function cut(text: string): string
    if #text > MAX_WATCH_CHARS then
        return string.sub(text, 1, MAX_WATCH_CHARS - 3) .. "..."
    end
    return text
end

-- Shows `value` in the panel under `name` until unwatch(name) or clear(). Rows not updated
-- for two seconds turn grey. The panel holds MAX_WATCHES rows: a new name when it is full
-- replaces the row updated longest ago, so a name per entity cannot grow it without end.
function Debug.watch(name: string, value: any)
    local key = cut(tostring(name))
    local text = cut(format_value(value))
    if watches[key] == nil then
        if #watch_order >= MAX_WATCHES then
            local stalest = 1
            for i = 2, #watch_order do
                if watches[watch_order[i]].at < watches[watch_order[stalest]].at then
                    stalest = i
                end
            end
            watches[watch_order[stalest]] = nil
            table.remove(watch_order, stalest)
        end
        table.insert(watch_order, key)
    end
    watches[key] = { text = text, at = clock }
end

function Debug.unwatch(name: string)
    local key = cut(tostring(name))
    if watches[key] ~= nil then
        watches[key] = nil
        local i = table.find(watch_order, key)
        if i then
            table.remove(watch_order, i)
        end
    end
end

-- Removes every shape and panel row.
function Debug.clear()
    table.clear(queue)
    refused, skipped, waiting = 0, 0, 0
    table.clear(lines)
    table.clear(labels)
    table.clear(watches)
    table.clear(watch_order)
end

-- Hides everything while off (shapes queued meanwhile are dropped).
function Debug.set_enabled(on: boolean)
    enabled = on == true
    if not enabled then
        table.clear(queue)
        table.clear(lines)
        table.clear(labels)
    end
end

function Debug.enabled(): boolean
    return enabled
end

local function entity_origin(handle: string): (number?, number?, number?)
    local ok, x, y, z = pcall(vise.native.call, "ENTITY::GET_ENTITY_COORDS", "h,b->v3", handle, true)
    if not ok or type(x) ~= "number" then
        return nil, nil, nil
    end
    return x, y, z
end

local function project(x: number, y: number, z: number): (number?, number?)
    local ok, on = pcall(vise.native.call, "GRAPHICS::GET_SCREEN_COORD_FROM_WORLD_COORD",
        "v3,buf,buf->b", x, y, z, bx, by)
    if not ok or on ~= true then
        return nil, nil
    end
    local sx, sy = buffer.readf32(bx, 0), buffer.readf32(by, 0)
    if not (finite(sx) and finite(sy)) then
        return nil, nil
    end
    return sx, sy
end

-- Queues one projected line for the HUD (skipped when either end is off screen).
local function emit_line(x1: number?, y1: number?, x2: number?, y2: number?, c: Color, thickness: number)
    if x1 == nil or y1 == nil or x2 == nil or y2 == nil then
        return
    end
    local n = #lines
    lines[n + 1], lines[n + 2], lines[n + 3], lines[n + 4] = x1, y1, x2, y2
    lines[n + 5], lines[n + 6], lines[n + 7], lines[n + 8] = c[1], c[2], c[3], c[4]
    lines[n + 9] = thickness
end

local function step(dt: number)
    clock += dt
    table.clear(lines)
    table.clear(labels)
    waiting = 0
    skipped = refused
    refused = 0
    if not enabled then
        table.clear(queue)
        return
    end
    local budget = MAX_POINTS
    local keep: { Shape } = {}
    -- Where an entity is this tick (each handle is asked once); a nil handle is the origin.
    local origins: { [string]: { number } } = {}
    local function origin(handle: any): (boolean, number, number, number)
        if handle == nil then
            return true, 0, 0, 0
        end
        local p = origins[handle]
        if p == nil then
            local x, y, z = entity_origin(handle)
            p = if x and y and z then { x, y, z } else {}
            origins[handle] = p
        end
        if p[1] == nil then
            return false, 0, 0, 0
        end
        return true, p[1], p[2], p[3]
    end

    for _, shape in queue do
        if shape.expires ~= nil and shape.expires <= clock then
            continue -- its time is up
        end
        local points = shape.points
        local needed = #points // 3
        if needed > budget then
            if shape.expires ~= nil then
                waiting += 1
                table.insert(keep, shape) -- try again next tick
            else
                skipped += 1 -- its frame is over: drawing it later would show a stale place
            end
            continue
        end
        budget -= needed
        local c = shape.color
        if shape.kind == "ends" then
            local ends = shape.ends :: { any }
            local found1, ox1, oy1, oz1 = origin(ends[1])
            local found2, ox2, oy2, oz2 = origin(ends[2])
            if found1 and found2 then
                local resolved = {}
                push_line(resolved, points[1] + ox1, points[2] + oy1, points[3] + oz1,
                    points[4] + ox2, points[5] + oy2, points[6] + oz2)
                budget -= #resolved // 3 - needed
                for i = 1, #resolved, 6 do
                    local x1, y1 = project(resolved[i], resolved[i + 1], resolved[i + 2])
                    local x2, y2 = project(resolved[i + 3], resolved[i + 4], resolved[i + 5])
                    emit_line(x1, y1, x2, y2, c, shape.thickness)
                end
            end
        else
            local found, ox, oy, oz = origin(shape.anchor)
            if found then
                if shape.kind == "text" then
                    local sx, sy = project(points[1] + ox, points[2] + oy, points[3] + oz)
                    if sx and sy then
                        local n = #labels
                        labels[n + 1], labels[n + 2], labels[n + 3] = sx, sy, shape.text
                        labels[n + 4], labels[n + 5], labels[n + 6], labels[n + 7] = c[1], c[2], c[3], c[4]
                    end
                else
                    -- Each piece's end is the next piece's start: project each point once.
                    local last_x, last_y, last_z, last_sx, last_sy = nil, nil, nil, nil, nil
                    for i = 1, #points, 6 do
                        local ax, ay, az = points[i] + ox, points[i + 1] + oy, points[i + 2] + oz
                        local x1, y1
                        if ax == last_x and ay == last_y and az == last_z then
                            x1, y1 = last_sx, last_sy
                        else
                            x1, y1 = project(ax, ay, az)
                        end
                        local bx_, by_, bz = points[i + 3] + ox, points[i + 4] + oy, points[i + 5] + oz
                        local x2, y2 = project(bx_, by_, bz)
                        last_x, last_y, last_z, last_sx, last_sy = bx_, by_, bz, x2, y2
                        emit_line(x1, y1, x2, y2, c, shape.thickness)
                    end
                end
            end
        end
        if shape.expires ~= nil then
            table.insert(keep, shape)
        end
    end
    queue = keep
end

-- Text size on the overlay, or an estimate where the overlay cannot measure.
local function measure(text: string): (number, number)
    local ok, w, h = pcall(vise.ui.measure_text, text)
    if ok and type(w) == "number" and w > 0 and type(h) == "number" and h > 0 then
        return w, h
    end
    return #text * 7, 14
end

local function hud()
    if not enabled then
        return
    end
    local w, h = vise.ui.viewport_size()
    if w <= 0 or h <= 0 then
        return
    end
    for i = 1, #lines, 9 do
        vise.ui.draw_line(lines[i] * w, lines[i + 1] * h, lines[i + 2] * w, lines[i + 3] * h,
            lines[i + 4], lines[i + 5], lines[i + 6], lines[i + 7], lines[i + 8])
    end
    for i = 1, #labels, 7 do
        local text = labels[i + 2]
        local tw, th = measure(text)
        local x, y = labels[i] * w - tw / 2, labels[i + 1] * h - th / 2
        vise.ui.draw_rect(x - 4, y - 2, tw + 8, th + 4, 0, 0, 0, 0.55, 3)
        vise.ui.draw_text(x, y, text, labels[i + 3], labels[i + 4], labels[i + 5], labels[i + 6])
    end
    local rows = #watch_order + (if waiting > 0 then 1 else 0) + (if skipped > 0 then 1 else 0)
    if rows == 0 then
        return
    end
    local width = 0
    for _, key in watch_order do
        width = math.max(width, (#key + #watches[key].text + 2) * 7)
    end
    width = math.max(width, 160)
    vise.ui.draw_rect(PANEL_X - 8, PANEL_Y - 6, width + 16, rows * ROW_HEIGHT + 10, 0, 0, 0, 0.6, 4)
    local y = PANEL_Y
    for _, key in watch_order do
        local row = watches[key]
        local fresh = clock - row.at <= STALE_SECONDS
        local shade = if fresh then 1 else 0.55
        vise.ui.draw_text(PANEL_X, y, key, 0.6 * shade, 0.85 * shade, 1 * shade, 1)
        vise.ui.draw_text(PANEL_X + (#key + 2) * 7, y, row.text, shade, shade, shade, 1)
        y += ROW_HEIGHT
    end
    if waiting > 0 then
        vise.ui.draw_text(PANEL_X, y, string.format("debug_draw: %d shapes waiting", waiting), 1, 0.6, 0.2, 1)
        y += ROW_HEIGHT
    end
    if skipped > 0 then
        vise.ui.draw_text(PANEL_X, y, string.format("debug_draw: %d shapes not drawn (too many)", skipped), 1, 0.4, 0.3, 1)
    end
end

vise.on_tick(step)
vise.ui.on_hud(hud)

return Debug
