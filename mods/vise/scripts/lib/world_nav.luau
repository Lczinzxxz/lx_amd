--!strict
-- VISE World Navigation, Zones & Objective Blip Library (`scripts/lib/world_nav.luau`)
--
-- Clean-room MIT gameplay navigation utilities for VI 1.0.2.1 (VISE C ABI 1.1):
--   * Pure-Luau 2D/3D distance, VI radian heading, and heading-relative offsets
--   * Flicker-free hysteresis zone watcher (`ZoneWatch`)
--   * Stepped ground-Z probe (`resolve_ground_z`) with safe height fallback
--   * Tracked waypoint, GPS route, and objective blip helper (`BlipTracker`) with
--     cross-script removal retry and automatic `vise.on_unload` cleanup
--
-- Threading Contract:
--   * Pure math helpers (`dist2d`, `dist3d`, `heading_between`, `offset_from_heading`,
--     `is_within`, `normalize_heading`, `angle_delta`, `ZoneWatch`) make ZERO native
--     calls and are safe anywhere (init, `vise.on_tick`, or `vise.ui.*` callbacks).
--   * Native-calling helpers (`player_coords`, `resolve_ground_z`, `BlipTracker`
--     mutators, `tick`, `cleanup`) MUST only be called inside `vise.on_tick`.
--
-- Quick start:
--   local WorldNav = require("world_nav")
--   local zone = WorldNav.ZoneWatch.new(120.0, -440.0, 14.0, 8.0, 12.0)
--   local blips = WorldNav.BlipTracker.new()
--   vise.on_tick(function()
--       blips:tick()
--       local ok, px, py, pz = WorldNav.player_coords()
--       if ok and zone:update(px, py, pz) == "entered" then
--           vise.log("Arrived at drop-off!")
--       end
--   end)

local WorldNav = {}

local TWO_PI = math.pi * 2.0
local ZERO_HANDLE = string.rep("\0", 16)
local DEFAULT_GROUND_OFFSETS: { number } = { 2.0, 15.0, 50.0, 150.0, 400.0 }
local DEFAULT_GROUND_CEILINGS: { number } = { 600.0, 1000.0 }
local MIN_VALID_Z = -200.0
local MAX_VALID_Z = 4000.0

-- Binary-verified VI 1.0.2.1 blip style & HUD color hashes (JOAAT32).
WorldNav.BLIP_STYLE_WAYPOINT = 0x85C4987B

WorldNav.COLORS = {
    WHITE = 0x41DD2EAF,
    YELLOW = 0x96085F9C,
    RED = 0x333FC632,
    OBJECTIVE = 0x0490DEB3,
}

export type ZoneState = "entered" | "inside" | "exited" | "outside"

export type ZoneWatchOpts = {
    use_2d: boolean?,
    max_dz: number?,
}

export type GroundProbeOpts = {
    request_collision: boolean?,
    probe_offsets: { number }?,
    fallback_heights: { number }?,
    use_approx_fallback: boolean?,
}

export type BlipOpts = {
    style: number?,
    sprite: number?,
    color: number?,
    scale: number?,
    gps_slot: number?,
    gps_color: number?,
    gps_flags: number?,
}

export type GpsRouteOpts = {
    color: number?,
    flags: number?,
    entity: string?,
}

export type ZoneWatchObject = {
    x: number,
    y: number,
    z: number,
    enter_radius: number,
    exit_radius: number,
    use_2d: boolean,
    max_dz: number?,
    update: (self: ZoneWatchObject, px: number, py: number, pz: number) -> ZoneState,
    is_inside: (self: ZoneWatchObject) -> boolean,
    distance: (self: ZoneWatchObject, px: number, py: number, pz: number) -> number,
    set_center: (self: ZoneWatchObject, x: number, y: number, z: number) -> (),
    reset: (self: ZoneWatchObject) -> (),
}

-- Optional test/host hooks for deterministic offline testing without live game natives.
WorldNav.hooks = {
    player_coords = nil :: (() -> (boolean, number, number, number))?,
    ground_z = nil :: ((x: number, y: number, probe_z: number) -> (boolean, number))?,
    approx_height = nil :: ((x: number, y: number) -> (boolean, number))?,
    add_coord_blip = nil :: ((style: number, x: number, y: number, z: number) -> number?)?,
    add_entity_blip = nil :: ((style: number, entity: string) -> number?)?,
    add_radius_blip = nil :: ((style: number, x: number, y: number, z: number, radius: number) -> number?)?,
    remove_blip = nil :: ((id: number) -> boolean)?,
    blip_exists = nil :: ((id: number) -> boolean)?,
    set_waypoint = nil :: ((x: number, y: number, z: number, flags: number) -> boolean)?,
    clear_waypoint = nil :: (() -> boolean)?,
    start_gps_route = nil :: ((slot: number, color: number, flags: number, x: number, y: number, z: number, entity: string) -> boolean)?,
    stop_gps_route = nil :: ((slot: number) -> boolean)?,
}

local function is_finite(v: unknown): boolean
    return type(v) == "number" and v == v and v ~= math.huge and v ~= -math.huge
end

local function is_valid_handle(h: unknown): boolean
    return type(h) == "string" and #(h :: string) == 16 and h ~= ZERO_HANDLE
end

local function native_ready(): boolean
    return type(vise) == "table"
        and type(vise.native) == "table"
        and type(vise.native.available) == "function"
        and vise.native.available() == true
end

local function has_native(name: string): boolean
    if not native_ready() then
        return false
    end
    if type(vise.native.resolve) ~= "function" then
        return true
    end
    local ok, addr = pcall(vise.native.resolve, name)
    return ok and addr ~= nil
end

-- ============================================================================
-- 1. Pure Math, Distance & VI Radian Heading Helpers
-- ============================================================================

-- 2D horizontal (XY plane) Euclidean distance.
function WorldNav.dist2d(ax: number, ay: number, bx: number, by: number): number
    local dx = bx - ax
    local dy = by - ay
    return math.sqrt(dx * dx + dy * dy)
end

-- 3D Euclidean distance.
function WorldNav.dist3d(ax: number, ay: number, az: number, bx: number, by: number, bz: number): number
    local dx = bx - ax
    local dy = by - ay
    local dz = bz - az
    return math.sqrt(dx * dx + dy * dy + dz * dz)
end

-- Normalizes an angle in radians into [0, 2*pi).
function WorldNav.normalize_heading(rad: number): number
    if not is_finite(rad) then
        return 0.0
    end
    local wrapped = rad % TWO_PI
    if wrapped < 0.0 then
        wrapped += TWO_PI
    end
    return wrapped
end

-- Shortest signed angular delta from `from_rad` to `to_rad` in (-pi, pi].
function WorldNav.angle_delta(from_rad: number, to_rad: number): number
    local diff = (to_rad - from_rad) % TWO_PI
    if diff > math.pi then
        diff -= TWO_PI
    elseif diff < -math.pi then
        diff += TWO_PI
    end
    return diff
end

-- Computes VI heading in RADIANS [0, 2*pi) facing from (ax, ay) toward (bx, by).
-- Convention: 0 = North (+Y), +pi/2 = West (-X), pi = South (-Y), 3*pi/2 = East (+X).
function WorldNav.heading_between(ax: number, ay: number, bx: number, by: number): number
    local dx = bx - ax
    local dy = by - ay
    if dx == 0.0 and dy == 0.0 then
        return 0.0
    end
    return WorldNav.normalize_heading(math.atan2(-dx, dy))
end

-- Offsets a world position along a VI radian heading.
-- `forward` moves ahead (-sin(h), +cos(h)), `right` moves right (+cos(h), +sin(h)), `up` adds to Z.
function WorldNav.offset_from_heading(
    x: number,
    y: number,
    z: number,
    heading_rad: number,
    forward: number,
    right: number?,
    up: number?
): (number, number, number)
    local r = right or 0.0
    local u = up or 0.0
    local s = math.sin(heading_rad)
    local c = math.cos(heading_rad)
    local nx = x - s * forward + c * r
    local ny = y + c * forward + s * r
    local nz = z + u
    return nx, ny, nz
end

-- Returns true if (ax, ay, az) is within `radius` of (bx, by, bz).
-- Defaults to 3D distance when `use_2d ~= true`; pass `use_2d = true` for horizontal-only checks.
function WorldNav.is_within(
    ax: number,
    ay: number,
    az: number,
    bx: number,
    by: number,
    bz: number,
    radius: number,
    use_2d: boolean?
): boolean
    if not is_finite(radius) or radius < 0.0 then
        return false
    end
    local dx = bx - ax
    local dy = by - ay
    if use_2d == true then
        return (dx * dx + dy * dy) <= (radius * radius)
    end
    local dz = bz - az
    return (dx * dx + dy * dy + dz * dz) <= (radius * radius)
end

-- Queries the local player's world coordinates inside `vise.on_tick` -> (ok, x, y, z).
function WorldNav.player_coords(): (boolean, number, number, number)
    if WorldNav.hooks.player_coords ~= nil then
        local ok, valid, x, y, z = pcall(WorldNav.hooks.player_coords)
        if ok and valid == true and is_finite(x) and is_finite(y) and is_finite(z) then
            return true, x, y, z
        end
        return false, 0.0, 0.0, 0.0
    end
    if not native_ready() then
        return false, 0.0, 0.0, 0.0
    end
    local ok_p, ped = pcall(vise.native.call, "PLAYER::PLAYER_PED_ID", "->h")
    if not ok_p or not is_valid_handle(ped) then
        return false, 0.0, 0.0, 0.0
    end
    local ok_c, x, y, z = pcall(vise.native.call, "ENTITY::GET_ENTITY_COORDS", "h,b->v3", ped, true)
    if not ok_c or not is_finite(x) or not is_finite(y) or not is_finite(z) then
        return false, 0.0, 0.0, 0.0
    end
    return true, x, y, z
end

-- ============================================================================
-- 2. Hysteresis Zone Watcher (`ZoneWatch`)
-- ============================================================================

local ZoneWatch = {}
ZoneWatch.__index = ZoneWatch
WorldNav.ZoneWatch = ZoneWatch

-- Creates a hysteresis zone watcher so arrival/departure events never flicker at the boundary.
-- `exit_radius` is automatically clamped to >= `enter_radius` (defaults to enter * 1.25 + 1.5m).
function ZoneWatch.new(
    x: number,
    y: number,
    z: number,
    enter_radius: number,
    exit_radius: number?,
    opts: ZoneWatchOpts?
): ZoneWatchObject
    local er = if is_finite(enter_radius) and enter_radius > 0.0 then enter_radius else 1.0
    local default_exit = math.max(er * 1.25, er + 1.5)
    local xr = if exit_radius ~= nil and is_finite(exit_radius) then math.max(exit_radius, er) else default_exit
    local o = opts or {}
    local max_dz: number? = if o.max_dz ~= nil and is_finite(o.max_dz) and (o.max_dz :: number) > 0.0
        then o.max_dz
        else nil

    local self: any = setmetatable({
        x = x,
        y = y,
        z = z,
        enter_radius = er,
        exit_radius = xr,
        use_2d = o.use_2d == true,
        max_dz = max_dz,
        _inside = false,
    }, ZoneWatch)
    return self :: ZoneWatchObject
end

function ZoneWatch:distance(px: number, py: number, pz: number): number
    if self.use_2d then
        return WorldNav.dist2d(px, py, self.x, self.y)
    end
    return WorldNav.dist3d(px, py, pz, self.x, self.y, self.z)
end

function ZoneWatch:is_inside(): boolean
    return self._inside == true
end

function ZoneWatch:set_center(x: number, y: number, z: number)
    if is_finite(x) and is_finite(y) and is_finite(z) then
        self.x = x
        self.y = y
        self.z = z
    end
end

function ZoneWatch:reset()
    self._inside = false
end

-- Evaluates position against the hysteresis boundary -> "entered" | "inside" | "exited" | "outside".
function ZoneWatch:update(px: number, py: number, pz: number): ZoneState
    if not (is_finite(px) and is_finite(py) and is_finite(pz)) then
        return if self._inside then "inside" else "outside"
    end
    local d = self:distance(px, py, pz)
    local dz = math.abs(pz - self.z)

    if not self._inside then
        local z_ok = self.max_dz == nil or dz <= (self.max_dz :: number)
        if d <= self.enter_radius and z_ok then
            self._inside = true
            return "entered"
        end
        return "outside"
    end

    local z_exceeded = self.max_dz ~= nil and dz > ((self.max_dz :: number) * 1.25)
    if d > self.exit_radius or z_exceeded then
        self._inside = false
        return "exited"
    end
    return "inside"
end

-- ============================================================================
-- 3. Safe Ground-Z Resolver (call inside `vise.on_tick`)
-- ============================================================================

local function probe_ground_native(x: number, y: number, probe_z: number): (boolean, number)
    if WorldNav.hooks.ground_z ~= nil then
        local ok, hit, gz = pcall(WorldNav.hooks.ground_z, x, y, probe_z)
        if ok and hit == true and is_finite(gz) and gz > MIN_VALID_Z and gz < MAX_VALID_Z then
            return true, gz
        end
        return false, 0.0
    end
    if not native_ready() then
        return false, 0.0
    end
    local out_z = buffer.create(4)
    local out_norm = buffer.create(16)
    local ok, hit = pcall(
        vise.native.call,
        "MISC::GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD",
        "v3,buf,buf->b",
        x,
        y,
        probe_z,
        out_z,
        out_norm
    )
    if ok and hit == true then
        local gz = buffer.readf32(out_z, 0)
        if is_finite(gz) and gz > MIN_VALID_Z and gz < MAX_VALID_Z then
            return true, gz
        end
    end
    return false, 0.0
end

local function probe_approx_height(x: number, y: number): (boolean, number)
    if WorldNav.hooks.approx_height ~= nil then
        local ok, hit, az = pcall(WorldNav.hooks.approx_height, x, y)
        if ok and hit == true and is_finite(az) and az > MIN_VALID_Z and az < MAX_VALID_Z then
            return true, az
        end
        return false, 0.0
    end
    if not native_ready() then
        return false, 0.0
    end
    local ok, az = pcall(vise.native.call, "PATH::GET_APPROX_HEIGHT_FOR_POINT", "f32,f32->f32", x, y)
    if ok and is_finite(az) and az > -150.0 and az < 2000.0 then
        return true, az
    end
    return false, 0.0
end

-- Resolves ground elevation at (x, y) using stepped collision probes via
-- `MISC::GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD`, falling back to
-- `PATH::GET_APPROX_HEIGHT_FOR_POINT` and finally `fallback_z` / `hint_z`.
-- Returns `(resolved_z, exact_ground_found)`.
function WorldNav.resolve_ground_z(
    x: number,
    y: number,
    hint_z: number?,
    fallback_z: number?,
    opts: GroundProbeOpts?
): (number, boolean)
    local safe_hint = if is_finite(hint_z) then hint_z :: number else 30.0
    local safe_fallback = if is_finite(fallback_z) then fallback_z :: number else safe_hint
    if not (is_finite(x) and is_finite(y)) then
        return safe_fallback, false
    end

    local o = opts or {}
    if o.request_collision ~= false and native_ready() and WorldNav.hooks.ground_z == nil then
        pcall(vise.native.call, "STREAMING::REQUEST_COLLISION_AT_COORD", "v3->", x, y, safe_hint)
    end

    local offsets = o.probe_offsets or DEFAULT_GROUND_OFFSETS
    for _, off in ipairs(offsets) do
        if is_finite(off) then
            local hit, gz = probe_ground_native(x, y, safe_hint + off)
            if hit then
                return gz, true
            end
        end
    end

    local ceilings = o.fallback_heights or DEFAULT_GROUND_CEILINGS
    for _, h in ipairs(ceilings) do
        if is_finite(h) then
            local hit, gz = probe_ground_native(x, y, h)
            if hit then
                return gz, true
            end
        end
    end

    if o.use_approx_fallback ~= false then
        local approx_ok, az = probe_approx_height(x, y)
        if approx_ok then
            return az, false
        end
    end

    return safe_fallback, false
end

-- ============================================================================
-- 4. Tracked Waypoint, GPS Route & Objective Blip Helper (`BlipTracker`)
-- ============================================================================

local BlipTracker = {}
BlipTracker.__index = BlipTracker
WorldNav.BlipTracker = BlipTracker

local all_trackers: { any } = {}
local unload_registered = false

local function ensure_unload_hook()
    if unload_registered then
        return
    end
    if type(vise) == "table" and type(vise.on_unload) == "function" then
        local ok = pcall(vise.on_unload, function(reason: string)
            if reason == "shutdown" then
                return
            end
            for _, tracker in ipairs(all_trackers) do
                tracker:cleanup()
            end
        end)
        if ok then
            unload_registered = true
        end
    end
end

local function blip_still_exists(id: number): boolean
    if WorldNav.hooks.blip_exists ~= nil then
        local ok, alive = pcall(WorldNav.hooks.blip_exists, id)
        return ok and alive == true
    end
    if not native_ready() then
        return false
    end
    local ok_c, bx, by, bz = pcall(vise.native.call, "MAP::GET_BLIP_COORDS", "i32->v3", id)
    if ok_c and (bx ~= 0.0 or by ~= 0.0 or bz ~= 0.0) then
        return true
    end
    local ok_e, alive = pcall(vise.native.call, "MAP::DOES_BLIP_EXIST", "i32->b", id)
    return ok_e and alive == true
end

local function remove_blip_native(id: number): boolean
    if WorldNav.hooks.remove_blip ~= nil then
        local ok, removed = pcall(WorldNav.hooks.remove_blip, id)
        return ok and removed == true
    end
    if not native_ready() then
        return false
    end
    local b = buffer.create(4)
    buffer.writei32(b, 0, id)
    local ok = pcall(vise.native.call, "MAP::REMOVE_BLIP", "buf->", b)
    if not ok then
        return false
    end
    return buffer.readi32(b, 0) == 0
end

local function apply_blip_visuals(id: number, opts: BlipOpts?)
    if opts == nil or not native_ready() or WorldNav.hooks.add_coord_blip ~= nil then
        return
    end
    if opts.sprite ~= nil and is_finite(opts.sprite) then
        pcall(vise.native.call, "MAP::SET_BLIP_SPRITE", "i32,u32,b->", id, math.floor(opts.sprite), true)
    end
    -- Apply color AFTER sprite because setting a sprite resets the colour override.
    if opts.color ~= nil and is_finite(opts.color) then
        pcall(vise.native.call, "MAP::_BLIP_OVERRIDE_COLOUR", "i32,b,u32->b", id, true, math.floor(opts.color))
    end
    if opts.scale ~= nil and is_finite(opts.scale) and (opts.scale :: number) > 0.0 then
        pcall(vise.native.call, "HUD::SET_BLIP_SCALE", "i32,f32->b", id, opts.scale)
    end
end

-- Creates a new scoped blip, waypoint, and GPS-route tracker.
function BlipTracker.new(): any
    local self: any = setmetatable({
        _blips = {} :: { [number]: boolean },
        _pending_remove = {} :: { [number]: boolean },
        _gps_slots = {} :: { [number]: boolean },
        _owns_waypoint = false,
    }, BlipTracker)
    table.insert(all_trackers, self)
    ensure_unload_hook()
    return self
end

-- Creates a tracked map blip at world coordinates (x, y, z). Returns blip handle or nil.
function BlipTracker:add_coord_blip(x: number, y: number, z: number, opts: BlipOpts?): number?
    if not (is_finite(x) and is_finite(y) and is_finite(z)) then
        return nil
    end
    local style = if opts ~= nil and is_finite(opts.style)
        then math.floor(opts.style :: number)
        else WorldNav.BLIP_STYLE_WAYPOINT

    local id: number? = nil
    if WorldNav.hooks.add_coord_blip ~= nil then
        local ok, res = pcall(WorldNav.hooks.add_coord_blip, style, x, y, z)
        if ok and type(res) == "number" and res ~= 0 then
            id = res
        end
    elseif native_ready() then
        local ok, res = pcall(vise.native.call, "MAP::BLIP_ADD_FOR_COORDS", "u32,v3->i32", style, x, y, z)
        if ok and type(res) == "number" and res ~= 0 then
            id = res
        end
    end

    if id == nil then
        return nil
    end

    apply_blip_visuals(id, opts)
    self._pending_remove[id] = nil
    self._blips[id] = true

    if opts ~= nil and opts.gps_slot ~= nil and is_finite(opts.gps_slot) then
        self:start_gps_route(math.floor(opts.gps_slot), x, y, z, {
            color = opts.gps_color or opts.color or WorldNav.COLORS.OBJECTIVE,
            flags = opts.gps_flags,
        })
    end
    return id
end

-- Creates a tracked map blip attached to a 16-byte entity handle. Returns blip handle or nil.
function BlipTracker:add_entity_blip(entity: string, opts: BlipOpts?): number?
    if not is_valid_handle(entity) then
        return nil
    end
    local style = if opts ~= nil and is_finite(opts.style)
        then math.floor(opts.style :: number)
        else WorldNav.BLIP_STYLE_WAYPOINT

    local id: number? = nil
    if WorldNav.hooks.add_entity_blip ~= nil then
        local ok, res = pcall(WorldNav.hooks.add_entity_blip, style, entity)
        if ok and type(res) == "number" and res ~= 0 then
            id = res
        end
    elseif native_ready() then
        local ok, res = pcall(
            vise.native.call,
            "MAP::BLIP_ADD_FOR_ENTITY",
            "u32,h,u32,i32,v3,b->i32",
            style,
            entity,
            0,
            0,
            0.0,
            0.0,
            0.0,
            false
        )
        if ok and type(res) == "number" and res ~= 0 then
            id = res
        end
    end

    if id == nil then
        return nil
    end

    apply_blip_visuals(id, opts)
    self._pending_remove[id] = nil
    self._blips[id] = true

    if opts ~= nil and opts.gps_slot ~= nil and is_finite(opts.gps_slot) then
        self:start_gps_route(math.floor(opts.gps_slot), 0.0, 0.0, 0.0, {
            color = opts.gps_color or opts.color or WorldNav.COLORS.OBJECTIVE,
            flags = opts.gps_flags,
            entity = entity,
        })
    end
    return id
end

-- Creates a tracked circular radius blip on the map. Returns blip handle or nil.
function BlipTracker:add_radius_blip(x: number, y: number, z: number, radius: number, opts: BlipOpts?): number?
    if not (is_finite(x) and is_finite(y) and is_finite(z) and is_finite(radius) and radius > 0.0) then
        return nil
    end
    local style = if opts ~= nil and is_finite(opts.style)
        then math.floor(opts.style :: number)
        else WorldNav.BLIP_STYLE_WAYPOINT

    local id: number? = nil
    if WorldNav.hooks.add_radius_blip ~= nil then
        local ok, res = pcall(WorldNav.hooks.add_radius_blip, style, x, y, z, radius)
        if ok and type(res) == "number" and res ~= 0 then
            id = res
        end
    elseif native_ready() then
        local ok, res = pcall(
            vise.native.call,
            "MAP::BLIP_ADD_FOR_RADIUS",
            "u32,v3,f32,b->i32",
            style,
            x,
            y,
            z,
            radius,
            false
        )
        if ok and type(res) == "number" and res ~= 0 then
            id = res
        end
    end

    if id == nil then
        return nil
    end

    apply_blip_visuals(id, opts)
    self._pending_remove[id] = nil
    self._blips[id] = true
    return id
end

-- Moves an existing blip to new world coordinates.
function BlipTracker:set_blip_coords(id: number, x: number, y: number, z: number): boolean
    if not (is_finite(id) and id ~= 0 and is_finite(x) and is_finite(y) and is_finite(z)) then
        return false
    end
    if not native_ready() then
        return false
    end
    local ok, moved = pcall(vise.native.call, "MAP::SET_BLIP_COORDS", "i32,v3->b", math.floor(id), x, y, z)
    return ok and moved == true
end

-- Removes one tracked (or external) blip cleanly; queues cross-script retries if needed.
function BlipTracker:remove_blip(id: number): boolean
    if not is_finite(id) or id == 0 then
        return false
    end
    local bid = math.floor(id)
    self._blips[bid] = nil
    if remove_blip_native(bid) then
        self._pending_remove[bid] = nil
        return true
    end
    if blip_still_exists(bid) then
        self._pending_remove[bid] = true
        return false
    end
    self._pending_remove[bid] = nil
    return true
end

-- Sets the player's map waypoint using the unpacked 1.0.2.1 ABI (`f32,f32,f32,i32->`).
function BlipTracker:set_waypoint(x: number, y: number, z: number, flags: number?): boolean
    if not (is_finite(x) and is_finite(y) and is_finite(z)) then
        return false
    end
    local fl = if is_finite(flags) then math.floor(flags :: number) else 0
    local ok = false
    if WorldNav.hooks.set_waypoint ~= nil then
        local call_ok, res = pcall(WorldNav.hooks.set_waypoint, x, y, z, fl)
        ok = call_ok and res == true
    elseif native_ready() then
        ok = pcall(vise.native.call, "HUD::_SET_NEW_WAYPOINT_AT_COORD", "f32,f32,f32,i32->", x, y, z, fl)
    end
    if ok then
        self._owns_waypoint = true
    end
    return ok
end

-- Clears the player's active map waypoint.
function BlipTracker:clear_waypoint(): boolean
    self._owns_waypoint = false
    if WorldNav.hooks.clear_waypoint ~= nil then
        local call_ok, res = pcall(WorldNav.hooks.clear_waypoint)
        return call_ok and res == true
    end
    if not native_ready() then
        return false
    end
    local ok = pcall(vise.native.call, "MAP::SET_WAYPOINT_OFF", "->")
    return ok
end

-- Starts a tracked story-style GPS route in slot 1..255 (keeps out of player waypoint slot 0).
function BlipTracker:start_gps_route(
    slot: number,
    x: number,
    y: number,
    z: number,
    opts: GpsRouteOpts?
): boolean
    if not is_finite(slot) then
        return false
    end
    local s = math.floor(slot)
    if s < 0 or s > 255 then
        return false
    end
    if not (is_finite(x) and is_finite(y) and is_finite(z)) then
        return false
    end
    local o = opts or {}
    local color = if is_finite(o.color) then math.floor(o.color :: number) else WorldNav.COLORS.OBJECTIVE
    local flags = if is_finite(o.flags) then math.floor(o.flags :: number) else 0
    local entity = if is_valid_handle(o.entity) then o.entity :: string else ZERO_HANDLE

    local started = false
    if WorldNav.hooks.start_gps_route ~= nil then
        local ok, res = pcall(WorldNav.hooks.start_gps_route, s, color, flags, x, y, z, entity)
        started = ok and res == true
    elseif has_native("VISE::_START_GPS_ROUTE") then
        local ok, dispatched = pcall(
            vise.native.call,
            "VISE::_START_GPS_ROUTE",
            "i32,u32,u32,v3,h->i32",
            s,
            color,
            flags,
            x,
            y,
            z,
            entity
        )
        started = ok and dispatched == 1
    end

    if started then
        self._gps_slots[s] = true
    end
    return started
end

-- Stops a tracked GPS route slot via `PATH::_STOP_ROUTE_IN_GPS_SLOT`.
function BlipTracker:stop_gps_route(slot: number): boolean
    if not is_finite(slot) then
        return false
    end
    local s = math.floor(slot)
    self._gps_slots[s] = nil
    if WorldNav.hooks.stop_gps_route ~= nil then
        local ok, res = pcall(WorldNav.hooks.stop_gps_route, s)
        return ok and res == true
    end
    if not native_ready() then
        return false
    end
    local ok = pcall(vise.native.call, "PATH::_STOP_ROUTE_IN_GPS_SLOT", "i32->", s)
    return ok
end

-- Retries any blips whose removal was deferred across script threads. Call inside `vise.on_tick`.
function BlipTracker:tick()
    if next(self._pending_remove) == nil then
        return
    end
    local pending: { number } = {}
    for id in pairs(self._pending_remove) do
        table.insert(pending, id)
    end
    for _, id in ipairs(pending) do
        if remove_blip_native(id) or not blip_still_exists(id) then
            self._pending_remove[id] = nil
        end
    end
end

-- Returns number of currently tracked live blips.
function BlipTracker:count(): number
    local n = 0
    for _ in pairs(self._blips) do
        n += 1
    end
    return n
end

-- Removes all tracked blips, stops all tracked GPS routes, and clears any waypoint owned by this tracker.
function BlipTracker:cleanup(): number
    local removed = 0
    local ids: { number } = {}
    for id in pairs(self._blips) do
        table.insert(ids, id)
    end
    for _, id in ipairs(ids) do
        self:remove_blip(id)
        removed += 1
    end

    local slots: { number } = {}
    for slot in pairs(self._gps_slots) do
        table.insert(slots, slot)
    end
    for _, slot in ipairs(slots) do
        self:stop_gps_route(slot)
    end

    if self._owns_waypoint then
        self:clear_waypoint()
    end
    return removed
end

-- Default shared tracker convenience wrappers --------------------------------

local default_tracker = BlipTracker.new()
WorldNav.default_blips = default_tracker

function WorldNav.add_coord_blip(x: number, y: number, z: number, opts: BlipOpts?): number?
    return default_tracker:add_coord_blip(x, y, z, opts)
end

function WorldNav.add_entity_blip(entity: string, opts: BlipOpts?): number?
    return default_tracker:add_entity_blip(entity, opts)
end

function WorldNav.add_radius_blip(x: number, y: number, z: number, radius: number, opts: BlipOpts?): number?
    return default_tracker:add_radius_blip(x, y, z, radius, opts)
end

function WorldNav.remove_blip(id: number): boolean
    return default_tracker:remove_blip(id)
end

function WorldNav.set_waypoint(x: number, y: number, z: number, flags: number?): boolean
    return default_tracker:set_waypoint(x, y, z, flags)
end

function WorldNav.clear_waypoint(): boolean
    return default_tracker:clear_waypoint()
end

function WorldNav.start_gps_route(slot: number, x: number, y: number, z: number, opts: GpsRouteOpts?): boolean
    return default_tracker:start_gps_route(slot, x, y, z, opts)
end

function WorldNav.stop_gps_route(slot: number): boolean
    return default_tracker:stop_gps_route(slot)
end

function WorldNav.tick()
    for _, tracker in ipairs(all_trackers) do
        tracker:tick()
    end
end

function WorldNav.cleanup(): number
    local total = 0
    for _, tracker in ipairs(all_trackers) do
        total += tracker:cleanup()
    end
    return total
end

return WorldNav
