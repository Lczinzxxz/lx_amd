-- VISE Body Prop Module (`scripts/lib/body_prop.luau`)
-- Wears an object (a prop model) on a ped: pinned to a bone so it moves with
-- the body, at a place given in the PED'S OWN frame as it stands (metres to
-- its right, ahead of it and up from its origin, plus pitch, roll and yaw in
-- degrees), not in the bone's frame, whose axes differ from bone to bone and
-- are not written down anywhere. The module reads the bone's axes from the
-- game itself: it pins the object at the bone once, reads where it ended up,
-- and then pins it again with the offset and turn that put it where it was
-- asked to be.
--
-- A ped standing still is not still: its idle animation sways the chest a few
-- centimetres and turns it ten degrees or so against the ped's own frame, so a
-- place worked out at one moment is off by as much (a body camera ends up half
-- inside the shirt, or round the side of the chest). So the module puts the
-- object on the first time the ped stands still, looks again once a second
-- while it stands still and, after `looks` looks, pins it at the middle of
-- what they read (the median of each number). That place, in the bone's own
-- terms, is kept in the script's storage (key `place_key`) with the ped's
-- model, the bone and the options, so a later load pins the object there at
-- once, however the ped stands or moves.
--
-- The bone, unless `bone` is given: of the bones on the body's middle line in
-- a run like a spine (each the next index and 4-20 cm above the one before),
-- the nearest to the place. Helper bones near the middle line that are not in
-- such a run do not bend with the body: an object pinned to one stays upright
-- and floats off the ped when it leans or crouches. The bone is picked when
-- the object is asked for and again the first time the ped stands still
-- (walking or turning, its spine leaves the middle line).
--
-- Models streamed by vise-vfs (`mods/stream`): vise-vfs builds before 0.5.2
-- took over the game's model streaming some seconds after scripts started, and
-- an object asked for before that loaded the game's own model, which then
-- stayed for the whole game. With `start_wait` set, while the model to be
-- asked for is not loaded, objects wait until the module has run that many
-- seconds.
--
-- How ENTITY::ATTACH_ENTITY_TO_ENTITY reads its turn (radians or degrees,
-- the axis order of each rotation order) is measured once with a test pin and
-- kept in the script's storage (`vise.storage`, key `storage_key`), so a later
-- load places the object at once.
--
-- VISE::_CREATE_OBJECT gives no handle, and the game may make the object long
-- after it was asked for (its model has to load), at the place asked for then.
-- Objects are asked for as static props, which the game makes with their
-- origin at the very spot asked for, in mid-air at the ped's chest: an object
-- of the model within 10 cm of that spot is taken as the answer. The module
-- keeps every request that was not answered: an object that comes for one
-- while another is being waited for is worn, and one that comes after another
-- is worn already (or when none is wanted any more) is deleted, for five
-- minutes after the request. `remove` deletes the ones already there; one
-- still loading when the script unloads can come after it. An object worn
-- through another BodyProp of the same script is never taken or deleted, and
-- an object near the ped is only taken over (from an earlier load of the
-- script) when it is attached to that ped.
--
-- Every pin is checked (ENTITY::IS_ENTITY_ATTACHED_TO_ENTITY) before the
-- module goes on; after three pins that do not hold, or four requests that
-- bring nothing, the module gives up (`is_worn` stays false) until made anew.
-- Loadable via `local BodyProp = require("body_prop")`.
--
--     local BodyProp = require("body_prop")
--     local cam = BodyProp.new({
--         models = { "my_cam", "prop_am_camera_action_01a" }, -- the first the game knows
--         side = 0.08, forward = 0.16, height = 0.40,         -- the middle of the object
--         pitch = -7,                                         -- its top leaning into the chest
--         lift = 0.038,                                       -- the object's origin below its middle
--     })
--     vise.on_tick(function(dt) cam:update(dt, true) end)     -- true: wear it now
--     vise.on_unload(function(reason) cam:remove(reason) end)
--
-- Threading Contract: every method calls natives: call them from
-- `vise.on_tick` only (`remove` also from `vise.on_unload`).
--
-- Natives used: PLAYER::PLAYER_PED_ID, STREAMING::IS_MODEL_VALID,
-- VISE::_CREATE_OBJECT (queues the spawn; the object is found by
-- OBJECT::GET_CLOSEST_OBJECT_OF_TYPE), ENTITY::GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS,
-- ENTITY::GET_WORLD_POSITION_OF_ENTITY_BONE, ENTITY::ATTACH_ENTITY_TO_ENTITY,
-- ENTITY::DETACH_ENTITY, ENTITY::SET_ENTITY_COLLISION, ENTITY::DOES_ENTITY_EXIST,
-- ENTITY::GET_ENTITY_MODEL, OBJECT::DELETE_OBJECT, STREAMING::HAS_MODEL_LOADED,
-- PED::IS_PED_IN_ANY_VEHICLE, ENTITY::GET_ENTITY_SPEED,
-- ENTITY::IS_ENTITY_ATTACHED_TO_ENTITY.

local BodyProp = {}

export type Options = {
    models: { string },     -- model names, the first one the game knows is used
    side: number?,          -- metres to the ped's right (default 0)
    forward: number?,       -- metres ahead of the ped's origin (default 0)
    height: number?,        -- metres up from the ped's origin (default 0)
    pitch: number?,         -- degrees: the object's top away from the ped (positive) or toward it
    roll: number?,          -- degrees: the object's top to the ped's right (positive) or left
    yaw: number?,           -- degrees: turned to the ped's left (positive) or right
    lift: number?,          -- metres from the object's origin up to its middle (along its own up)
    bone: number?,          -- a bone index; nil: the bone on the body's middle line nearest the place
    log: ((string) -> ())?, -- where the module's lines go (default: none)
    storage_key: string?,   -- where the measured attach reading is kept (default "body_prop_fit")
    on_worn: ((string) -> ())?, -- called with the model name once the object is in place
    looks: number?,         -- still looks the kept place is the middle of (default 6; 1: the first look)
    place_key: string?,     -- where the place is kept (default "body_prop_place:" .. the first model name;
                            -- two wearers of one model at different places need their own keys)
    start_wait: number?,    -- seconds objects wait at game start while their model is not loaded (default 0)
    target_fn: ((body: any, ped: string) -> ({ number }?, { { number } }?))?, -- optional dynamic target frame (origin, 3x3 basis)
}

type V = { number }
type M = { { number } }
type Frame = { o: V, m: M }
type Fit = { order: number, unit: string, perm: number, frame: string }
type Look = { off: V, loc: M }

local OFFSET = "ENTITY::GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS"
local BONE_AT = "ENTITY::GET_WORLD_POSITION_OF_ENTITY_BONE"
local ATTACH_SIG = "h,h,i32,v3,v3,b,b,b,b,i32->"
local BONES_MOST = 400
local FIND_RADIUS = 1.5 -- around the place: an object an earlier load left on the ped
-- Objects are asked for as static props, which the game makes with their
-- origin at the very spot asked for: an object of the model this close to an
-- open request's spot (in mid-air at the ped's chest) is taken as its answer.
local REPLY_RADIUS = 0.1
local PIN_TRIES = 3 -- pins that do not hold before the object is given up
local READ_FAIL_MOST = 10 -- unreadable calibration reads in a row before giving up
local DELETE_TRIES = 5
local FRAME_NEAR = 0.05 -- a test pin's offset frame: the bone found this close
local UNDECIDED_MOST = 3
local SPAWN_WAIT_S = 6
local SPAWN_TRIES = 4
local MISSES_BEFORE_NEXT = 2
local SETTLE_TICKS = 2
local SETTLE_S = 0.12
local CHECK_S = 1
local SWEEP_S = 1
local ASKED_S = 300
local TEST_TURN: V = { 25, 40, 55 }
local TEST_OFFSET: V = { 0.05, 0.10, 0.15 }
local ORDERS = { 2, 0, 1, 3, 4, 5 }
local MATCH = 0.1
local STILL_S = 0.6 -- standing still this long before a look
local STILL_SPEED = 0.2 -- metres a second
local LOOK_S = 1
local MIDDLE_SIDE = 0.06 -- a bone this close to the middle line (the chest sways about 3 cm)
local MIDDLE_AHEAD = 0.14

-- ---------------------------------------------------------------------------
-- Vectors and 3 x 3 matrices (columns are axes: m[row][column])
-- ---------------------------------------------------------------------------

local function sub(a: V, b: V): V
    return { a[1] - b[1], a[2] - b[2], a[3] - b[3] }
end
local function add(a: V, b: V, k: number?): V
    local s = k or 1
    return { a[1] + b[1] * s, a[2] + b[2] * s, a[3] + b[3] * s }
end
local function dot(a: V, b: V): number
    return a[1] * b[1] + a[2] * b[2] + a[3] * b[3]
end
local function len(a: V): number
    return math.sqrt(dot(a, a))
end
local function cols(x: V, y: V, z: V): M
    return { { x[1], y[1], z[1] }, { x[2], y[2], z[2] }, { x[3], y[3], z[3] } }
end
local function col(m: M, c: number): V
    return { m[1][c], m[2][c], m[3][c] }
end
local function mul(a: M, b: M): M
    local out = {}
    for r = 1, 3 do
        out[r] = {}
        for c = 1, 3 do
            out[r][c] = a[r][1] * b[1][c] + a[r][2] * b[2][c] + a[r][3] * b[3][c]
        end
    end
    return out
end
local function scaled(a: V, k: number): V
    return { a[1] * k, a[2] * k, a[3] * k }
end
local function cross(a: V, b: V): V
    return { a[2] * b[3] - a[3] * b[2], a[3] * b[1] - a[1] * b[3], a[1] * b[2] - a[2] * b[1] }
end
local function tr(a: M): M
    return { { a[1][1], a[2][1], a[3][1] }, { a[1][2], a[2][2], a[3][2] }, { a[1][3], a[2][3], a[3][3] } }
end
local function apply(a: M, v: V): V
    return { dot(a[1], v), dot(a[2], v), dot(a[3], v) }
end
local function apart(a: M, b: M): number
    local s = 0
    for r = 1, 3 do
        for c = 1, 3 do
            s += (a[r][c] - b[r][c]) ^ 2
        end
    end
    return math.sqrt(s)
end
local function turn_about(axis: number, a: number): M
    local c, s = math.cos(a), math.sin(a)
    if axis == 1 then
        return { { 1, 0, 0 }, { 0, c, -s }, { 0, s, c } }
    elseif axis == 2 then
        return { { c, 0, s }, { 0, 1, 0 }, { -s, 0, c } }
    end
    return { { c, -s, 0 }, { s, c, 0 }, { 0, 0, 1 } }
end
-- Axis orders: about p[1] first, then p[2], then p[3], each about the fixed
-- axes: m = R(p3) R(p2) R(p1). `ang` is by axis (x, y, z), in radians.
local PERMS = { { 1, 2, 3 }, { 1, 3, 2 }, { 2, 1, 3 }, { 2, 3, 1 }, { 3, 1, 2 }, { 3, 2, 1 } }
local function compose(p: { number }, ang: V): M
    return mul(turn_about(p[3], ang[p[3]]), mul(turn_about(p[2], ang[p[2]]), turn_about(p[1], ang[p[1]])))
end
local function decompose(p: { number }, m: M): V
    local i, j, k = p[1], p[2], p[3]
    local s = if (j - i) % 3 == 1 then 1 else -1
    local ang = { 0, 0, 0 }
    ang[j] = math.asin(math.clamp(-s * m[k][i], -1, 1))
    ang[i] = math.atan2(s * m[k][j], m[k][k])
    ang[k] = math.atan2(s * m[j][i], m[i][i])
    return ang
end
local function unit_of(u: string): number
    return if u == "deg" then 180 / math.pi else 1
end
-- The rotation nearest a matrix that is nearly one (columns made unit length
-- and square to each other, the third kept first).
local function upright(m: M): M
    local z = col(m, 3)
    z = scaled(z, 1 / len(z))
    local x = add(col(m, 1), z, -dot(col(m, 1), z))
    x = scaled(x, 1 / len(x))
    return cols(x, cross(z, x), z)
end
local function median(v: { number }): number
    local s = table.clone(v)
    table.sort(s)
    local n = #s
    return if n % 2 == 1 then s[(n + 1) // 2] else (s[n // 2] + s[n // 2 + 1]) / 2
end
-- The middle of several looks: the median of each number (so a look or two
-- taken mid-sway count for little), the turn made a rotation again.
local function middle_of(looks: { Look }): (V, M)
    local function med(get: (Look) -> number): number
        local v = {}
        for _, l in looks do
            table.insert(v, get(l))
        end
        return median(v)
    end
    local off = { med(function(l) return l.off[1] end), med(function(l) return l.off[2] end), med(function(l) return l.off[3] end) }
    local loc: M = {}
    for r = 1, 3 do
        loc[r] = {}
        for c = 1, 3 do
            loc[r][c] = med(function(l) return l.loc[r][c] end)
        end
    end
    return off, upright(loc)
end

BodyProp._math = { compose = compose, decompose = decompose, PERMS = PERMS, middle_of = middle_of } -- for tests

-- Optional test/host hooks for offline testing without the game: every native
-- call goes through `native` (same arguments and results as vise.native.call)
-- and every handle check through `handle_valid`.
BodyProp.hooks = {
    native = nil :: ((name: string, sig: string, ...any) -> ...any)?,
    handle_valid = nil :: ((h: any) -> boolean)?,
}

-- The objects worn through this module (handle -> its BodyProp), so that one
-- wearer never takes or deletes another's.
local held: { [string]: any } = setmetatable({}, { __mode = "v" }) :: any
local deleting: { [string]: any } = setmetatable({}, { __mode = "v" }) :: any

local function handle_ok(h: any): boolean
    local hook = BodyProp.hooks.handle_valid
    if hook ~= nil then
        return hook(h)
    end
    return vise.native.handle_valid(h)
end

-- ---------------------------------------------------------------------------
-- The object
-- ---------------------------------------------------------------------------

local Prop = {}
Prop.__index = Prop

local function number_or(v: any, default: number): number
    return if type(v) == "number" and v == v then v else default
end

function BodyProp.new(opts: Options)
    assert(type(opts) == "table" and type(opts.models) == "table" and #opts.models > 0, "BodyProp.new needs models")
    local self = setmetatable({}, Prop)
    self.models = table.clone(opts.models)
    self.side = number_or(opts.side, 0)
    self.forward = number_or(opts.forward, 0)
    self.height = number_or(opts.height, 0)
    self.pitch = math.rad(number_or(opts.pitch, 0))
    self.roll = math.rad(number_or(opts.roll, 0))
    self.yaw = math.rad(number_or(opts.yaw, 0))
    self.lift = number_or(opts.lift, 0)
    self.want_bone = opts.bone
    self.say = opts.log or function(_: string) end
    self.key = opts.storage_key or "body_prop_fit"
    self.on_worn = opts.on_worn
    self.looks_want = math.clamp(math.floor(number_or(opts.looks, 6)), 1, 30)
    self.place_key = opts.place_key or ("body_prop_place:" .. opts.models[1])
    self.start_wait = math.max(number_or(opts.start_wait, 0), 0)
    self.target_fn = opts.target_fn
    self.sig = string.format("%.4f|%.4f|%.4f|%.2f|%.2f|%.2f|%.4f", self.side, self.forward, self.height,
        math.deg(self.pitch), math.deg(self.roll), math.deg(self.yaw), self.lift)
    self.warned = {}
    self.model_i = 0
    self.model = ""
    self.stage = "none" -- none, spawning, zero, test, final, worn, given_up
    self.obj = nil :: string?
    self.ped = nil :: string?
    self.bone = nil :: number?
    self.tries = 0
    self.clock = 0
    self.next_spawn = 0
    self.asked = {} :: { { at: V, t: number, model: string } } -- spawn requests not answered yet
    self.since_sweep = 0
    self.spawned_s = 0
    self.pinned_ticks = 0
    self.pinned_s = 0
    self.order_try = 1
    self.since_check = 0
    self.bone_m = nil :: Frame?
    self.fit = nil :: Fit?
    self.ped_model = nil :: string?
    self.still_s = 0
    self.told_wait = false
    self.bone_fresh = false -- the bone was picked again, standing still, for this object
    self.off_b = nil :: V? -- the object's place in the bone's frame, as pinned
    self.loc = nil :: M? -- and its axes
    self.looks = {} :: { Look }
    self.look_s = 0
    self.kept = false -- the place is the kept one: no more looks
    self.pin_fails = 0 -- pins in a row that did not hold
    self.read_fails = 0 -- unreadable calibration frames/bones in a row
    self.undecided = 0 -- test pins whose offset frame could not be told
    self.leftover = {} :: { { h: string, tries: number } } -- deleted objects still in the world
    local stored = vise.storage.get(self.key)
    if type(stored) == "string" then
        local o, u, p, f = string.match(stored, "^(%d)|(%a+)|(%d)|(%a+)$")
        if o ~= nil then
            self.fit = { order = tonumber(o) :: number, unit = u :: string, perm = tonumber(p) :: number, frame = f :: string }
        end
    end
    return self
end

function Prop:call(name: string, sig: string, ...: any): (boolean, any, any, any)
    local ok, a, b, c = pcall(BodyProp.hooks.native or vise.native.call, name, sig, ...)
    if not ok then
        if not self.warned[name] then
            self.warned[name] = true
            self.say(name .. " failed: " .. tostring(a))
        end
        return false, nil, nil, nil
    end
    return true, a, b, c
end

function Prop:exists(e: string): boolean
    local ok, yes = self:call("ENTITY::DOES_ENTITY_EXIST", "h->b", e)
    return ok and yes == true
end

-- An entity's place and axes in the world, read from points of it.
function Prop:frame(e: string): Frame?
    local pts = {}
    for i, at in { { 0, 0, 0 }, { 1, 0, 0 }, { 0, 1, 0 }, { 0, 0, 1 } } do
        local ok, x, y, z = self:call(OFFSET, "h,v3->v3", e, at[1], at[2], at[3])
        if not ok or type(x) ~= "number" or type(y) ~= "number" or type(z) ~= "number" then
            return nil
        end
        pts[i] = { x, y, z }
    end
    return { o = pts[1], m = cols(sub(pts[2], pts[1]), sub(pts[3], pts[1]), sub(pts[4], pts[1])) }
end

-- Where the object should be: its origin and axes in the world.
function Prop:target(body: Frame, who: string?): (V, M)
    if self.target_fn ~= nil and who ~= nil then
        local ok_t, o, m = pcall(self.target_fn, body, who)
        if ok_t and o ~= nil and m ~= nil then
            return add(o, col(m, 3), -self.lift), m
        end
    end
    local m = mul(body.m, mul(turn_about(3, self.yaw), mul(turn_about(2, self.roll), turn_about(1, -self.pitch))))
    local middle = add(add(add(body.o, col(body.m, 1), self.side), col(body.m, 2), self.forward), col(body.m, 3), self.height)
    return add(middle, col(m, 3), -self.lift), m
end

-- The bone to wear the object on (see the top of the file), and whether it
-- is one of a spine. Without a spine: the nearest bone on the middle line,
-- else the nearest of all.
function Prop:pick_bone(ped: string, body: Frame): (number?, boolean)
    local want = { self.side, self.forward, self.height }
    local seen: { [number]: V } = {}
    local missing = 0
    local inv = tr(body.m)
    for i = 0, BONES_MOST - 1 do
        local ok, x, y, z = self:call(BONE_AT, "h,i32->v3", ped, i)
        if not ok or type(x) ~= "number" or (x == 0 and y == 0 and z == 0) then
            missing += 1
            if missing >= 8 then
                break
            end
        else
            missing = 0
            seen[i] = apply(inv, sub({ x, y, z }, body.o))
        end
    end
    local function middle(i: number): boolean
        local l = seen[i]
        return l ~= nil and math.abs(l[1]) < MIDDLE_SIDE and math.abs(l[2]) < MIDDLE_AHEAD
    end
    local function step(i: number): boolean -- bone i is 4-20 cm above bone i - 1, both on the middle line
        if not (middle(i) and middle(i - 1)) then
            return false
        end
        local up = seen[i][3] - seen[i - 1][3]
        return up >= 0.04 and up <= 0.2
    end
    local spine, spine_d, mid, mid_d, any, any_d = nil, math.huge, nil, math.huge, nil, math.huge
    for i, l in seen do
        local d = len(sub(l, want))
        if d < any_d then
            any, any_d = i, d
        end
        if middle(i) and d < mid_d then
            mid, mid_d = i, d
        end
        if step(i) and step(i - 1) and d < spine_d then
            spine, spine_d = i, d
        end
    end
    local pick, d, how = spine, spine_d, "on the spine"
    if pick == nil then
        pick, d, how = mid, mid_d, "on the middle line, no spine seen"
    end
    if pick == nil then
        pick, d, how = any, any_d, "none on the middle line"
    end
    self.say(string.format("bone %s (%s, %.2f m from the place)", tostring(pick), how, d))
    return pick, spine ~= nil
end

-- The kept place (see the top of the file) for this ped model, bone and
-- options: the offset and axes in the bone's frame.
function Prop:place_head(): string
    return string.format("%s|%s|%s", tostring(self.ped_model), tostring(self.bone), self.sig)
end
function Prop:kept_place(): (V?, M?)
    local v = vise.storage.get(self.place_key)
    local head = self:place_head() .. "|"
    if type(v) ~= "string" or string.sub(v, 1, #head) ~= head then
        return nil, nil
    end
    local n: { number } = {}
    for part in string.gmatch(string.sub(v, #head + 1), "[^|]+") do
        local x = tonumber(part)
        if x == nil then
            return nil, nil
        end
        table.insert(n, x)
    end
    if #n ~= 12 then
        return nil, nil
    end
    return { n[1], n[2], n[3] }, upright({ { n[4], n[5], n[6] }, { n[7], n[8], n[9] }, { n[10], n[11], n[12] } })
end
-- The bone of the kept place for this ped model and options, if any.
function Prop:kept_bone(): number?
    local v = vise.storage.get(self.place_key)
    if type(v) ~= "string" then
        return nil
    end
    local model, bone, rest = string.match(v, "^([^|]*)|(%d+)|(.*)$")
    if model ~= tostring(self.ped_model) or rest == nil or string.sub(rest, 1, #self.sig + 1) ~= self.sig .. "|" then
        return nil
    end
    return tonumber(bone)
end
-- Keeps the place in storage. It stays in use for this load if storage
-- refuses it (full: a later load measures again).
function Prop:keep()
    self.kept = true
    local o, m = self.off_b :: V, self.loc :: M
    local saved = vise.storage.set(self.place_key, string.format("%s|%.5f|%.5f|%.5f|%.5f|%.5f|%.5f|%.5f|%.5f|%.5f|%.5f|%.5f|%.5f",
        self:place_head(), o[1], o[2], o[3], m[1][1], m[1][2], m[1][3], m[2][1], m[2][2], m[2][3], m[3][1], m[3][2], m[3][3]))
    if saved == false then
        self.say("storage would not keep the place (" .. self.place_key .. "): it is used now and measured again next load")
    end
end

-- Pins the object to the bone. False when the native call failed; whether a
-- pin held is read later with `attached`.
function Prop:pin(off: V, rot: V, order: number): boolean
    self.pinned_ticks, self.pinned_s = 0, 0
    return (self:call("ENTITY::ATTACH_ENTITY_TO_ENTITY", ATTACH_SIG, self.obj, self.ped, self.bone or -1,
        off[1], off[2], off[3], rot[1], rot[2], rot[3], false, false, false, false, order))
end

-- Pins the object at a place in the bone's frame (offset and axes).
function Prop:pin_at(off_b: V, loc: M): boolean
    local fit = self.fit :: Fit
    self.off_b, self.loc = off_b, loc
    local off = if fit.frame == "self" then apply(tr(loc), off_b) else off_b
    local ang = decompose(PERMS[fit.perm], loc)
    local k = unit_of(fit.unit)
    return self:pin(off, { ang[1] * k, ang[2] * k, ang[3] * k }, fit.order)
end

-- Whether `h` is attached to the ped `who`.
function Prop:attached(h: string, who: string): boolean
    local ok, yes = self:call("ENTITY::IS_ENTITY_ATTACHED_TO_ENTITY", "h,h->b", h, who)
    return ok and yes == true
end

-- After a pin settled: true when the object is on the ped. Else the pin is
-- made again (`again`), and after PIN_TRIES pins that did not hold the
-- object is given up.
function Prop:holds(o: string, who: string, again: () -> ()): boolean
    if self:attached(o, who) then
        self.pin_fails = 0
        return true
    end
    self.pin_fails += 1
    if self.pin_fails >= PIN_TRIES then
        self.say(string.format("the object did not stay on the ped after %d pins: giving up", self.pin_fails))
        self:give_up()
    else
        again()
    end
    return false
end

-- Where the object should be, in the frame of a bone at `b`, as the body at
-- `body` stands now: (offset, axes).
function Prop:look_from(b: Frame, body: Frame, who: string?): (V, M)
    local where, axes = self:target(body, who)
    local inv = tr(b.m)
    return apply(inv, sub(where, b.o)), mul(inv, axes)
end

function Prop:standing_still(ped: string): boolean
    local ok_v, riding = self:call("PED::IS_PED_IN_ANY_VEHICLE", "h,b,b,b->b", ped, true, false, false)
    local ok_s, speed = self:call("ENTITY::GET_ENTITY_SPEED", "h->f32", ped)
    return ok_v and riding == false and ok_s and type(speed) == "number" and speed < STILL_SPEED
end

-- Forgets how the object was placed (a new object measures again, or takes
-- the kept place).
function Prop:forget()
    self.bone_m, self.off_b, self.loc = nil, nil, nil
    self.looks, self.look_s, self.kept, self.bone_fresh = {}, 0, false, false
    self.pin_fails, self.read_fails, self.undecided = 0, 0, 0
end

-- While worn: a look a second while the ped stands still, until the place is
-- kept.
function Prop:look_again(dt: number, who: string)
    local loc, off = self.loc, self.off_b
    if self.kept or loc == nil or off == nil or self.fit == nil then
        return
    end
    self.look_s += dt
    if self.look_s < LOOK_S or self.still_s < STILL_S then
        return
    end
    self.look_s = 0
    local now, body = self:frame(self.obj :: string), self:frame(who)
    if now == nil or body == nil then
        return
    end
    local bm = mul(now.m, tr(loc))
    local b = { o = sub(now.o, apply(bm, off)), m = bm }
    local l_off, l_loc = self:look_from(b, body, who)
    table.insert(self.looks, { off = l_off, loc = l_loc })
    if #self.looks < self.looks_want then
        return
    end
    local m_off, m_loc = middle_of(self.looks)
    if not self:pin_at(m_off, m_loc) then
        return -- tried again at the next look
    end
    self:keep()
    self.say(string.format("place kept: the middle of %d still looks, %.1f cm from the first", #self.looks,
        len(sub(m_off, self.looks[1].off)) * 100))
end

function Prop:settled(): boolean
    return self.pinned_ticks >= SETTLE_TICKS and self.pinned_s >= SETTLE_S
end

-- The nearest object of the model (default: the one in use) within `radius`
-- of a place that no other BodyProp wears.
function Prop:find(at: V, radius: number, model: string?): string?
    local want = model or self.model
    for _, mission in { true, false } do
        local ok, h = self:call("OBJECT::GET_CLOSEST_OBJECT_OF_TYPE", "v3,f32,u64,u64,b->h",
            at[1], at[2], at[3], radius, want, 0, mission)
        if ok and type(h) == "string" and handle_ok(h) and self:exists(h)
            and deleting[h] == nil and (held[h] == nil or held[h] == self) then
            local got, is = self:call("ENTITY::GET_ENTITY_MODEL", "h->u64", h)
            if got and type(is) == "string" and string.upper(is) == string.upper(want) then
                return h
            end
        end
    end
    return nil
end

-- Makes `h` the object this wearer holds (nil: none).
function Prop:hold(h: string?)
    local old = self.obj
    if old ~= nil and held[old] == self then
        held[old] = nil
    end
    self.obj = h
    if h ~= nil then
        held[h] = self
    end
end

-- An object that came for one of the open requests, the newest request
-- first, with its model; its request is closed. Requests older than ASKED_S
-- are forgotten.
function Prop:find_asked(): (string?, string?)
    for i = #self.asked, 1, -1 do
        local e = self.asked[i]
        if self.clock - e.t >= ASKED_S then
            table.remove(self.asked, i)
        else
            local h = self:find(e.at, REPLY_RADIUS, e.model)
            if h ~= nil then
                table.remove(self.asked, i)
                return h, e.model
            end
        end
    end
    return nil, nil
end

-- Detaches and deletes an object. One the game still shows afterwards is
-- deleted again later (up to DELETE_TRIES times).
function Prop:drop(h: string)
    if not self:exists(h) then
        return
    end
    self:call("ENTITY::DETACH_ENTITY", "h,b,b->", h, false, false)
    self:call("OBJECT::DELETE_OBJECT", "buf->", buffer.fromstring(h))
    if self:exists(h) then
        deleting[h] = self
        table.insert(self.leftover, { h = h, tries = 1 })
    elseif deleting[h] == self then
        deleting[h] = nil
    end
end

-- Deletes again the objects that were still there after a delete.
function Prop:drop_leftover()
    local keep = {}
    for _, e in self.leftover do
        if self:exists(e.h) then
            if e.tries < DELETE_TRIES then
                self:call("OBJECT::DELETE_OBJECT", "buf->", buffer.fromstring(e.h))
                e.tries += 1
                if self:exists(e.h) then
                    table.insert(keep, e)
                elseif deleting[e.h] == self then
                    deleting[e.h] = nil
                end
            else
                if deleting[e.h] == self then
                    deleting[e.h] = nil
                end
                self.say(string.format("an object would not go after %d deletes: leaving it", e.tries))
            end
        elseif deleting[e.h] == self then
            deleting[e.h] = nil
        end
    end
    self.leftover = keep
end

-- Deletes objects that came for an open request after another is worn (or
-- when none is wanted any more) and forgets requests older than ASKED_S.
-- While the worn object has gone, a late one is left for the next request.
function Prop:sweep()
    local worn = self.obj
    if worn ~= nil and not self:exists(worn) then
        return
    end
    local keep = {}
    for _, e in self.asked do
        if self.clock - e.t < ASKED_S then
            local h = self:find(e.at, REPLY_RADIUS, e.model)
            if h ~= nil and h ~= worn then
                self:drop(h)
                self.say(string.format("an object asked for %.0f s ago came after another: deleted it", self.clock - e.t))
            else
                table.insert(keep, e)
            end
        end
    end
    self.asked = keep
end

-- Takes the object off and deletes it, and any that already came for open
-- requests. `reason` "shutdown" (the game is closing) leaves them to the game.
-- An object still loading when the script unloads can come after it.
function Prop:remove(reason: any?)
    local obj = self.obj
    if reason ~= "shutdown" then
        if obj ~= nil then
            self:drop(obj)
            self.say("off (" .. tostring(reason or "asked") .. ")")
        end
        for _, e in self.asked do
            local h = self:find(e.at, REPLY_RADIUS, e.model)
            if h ~= nil and h ~= obj then
                self:drop(h)
            end
        end
    end
    self:hold(nil)
    self:forget()
    if self.stage ~= "given_up" then
        self.stage = "none"
    end
end

-- Stops trying: the object (if any) is deleted and none is asked for again
-- until the wearer is made anew.
function Prop:give_up()
    local obj = self.obj
    if obj ~= nil then
        self:drop(obj)
    end
    self:hold(nil)
    self:forget()
    self.stage = "given_up"
end

-- Takes an object as the one worn and pins it at the bone.
function Prop:take(h: string, model: string?)
    self:hold(h)
    self.tries = 0
    if model ~= nil and model ~= self.model then
        for i, name in self.models do
            if vise.mm3_64(name) == model then
                self.model_i, self.model = i, model
                self.say("the model " .. name .. " came after all: wearing it")
            end
        end
    end
    self:call("ENTITY::SET_ENTITY_COLLISION", "h,b,b,b->", h, false, false, false)
    self:pin({ 0, 0, 0 }, { 0, 0, 0 }, 2)
    self.stage = "zero"
end

function Prop:is_worn(): boolean
    return self.stage == "worn"
end

function Prop:choose_model()
    for i, name in self.models do
        local ok, valid = self:call("STREAMING::IS_MODEL_VALID", "u64->b", vise.mm3_64(name))
        if (ok and valid == true) or i == #self.models then
            self.model_i, self.model = i, vise.mm3_64(name)
            self.say("model " .. name .. (if ok and valid == true then "" else " (the game knows none of them)"))
            return
        end
    end
end

function Prop:note_read_fail()
    self.read_fails += 1
    if self.read_fails >= READ_FAIL_MOST then
        self.say(string.format("could not read the object or bone frame after %d tries: giving up", self.read_fails))
        self:give_up()
    end
end

-- After a test pin: which unit, axis order and offset frame explain where the
-- object went. The offset frame is told against the bone's position read now,
-- in the same pose: the chest moves between the zero pin and the test pin.
function Prop:read_test(who: string)
    local b, now = self.bone_m :: Frame, self:frame(self.obj :: string)
    if now == nil then
        self:note_read_fail()
        return
    end
    local inv = tr(b.m)
    local got = mul(inv, now.m)
    local best, best_d = nil, math.huge
    for _, unit in { "rad", "deg" } do
        local k = unit_of(unit)
        local ang = { TEST_TURN[1] / k, TEST_TURN[2] / k, TEST_TURN[3] / k }
        for pi, p in PERMS do
            local d = apart(compose(p, ang), got)
            if d < best_d then
                best, best_d = { unit = unit, perm = pi }, d
            end
        end
    end
    local order = ORDERS[self.order_try]
    if best ~= nil and best_d < MATCH then
        local ok, x, y, z = self:call(BONE_AT, "h,i32->v3", who, self.bone or -1)
        if not ok or type(x) ~= "number" or type(y) ~= "number" or type(z) ~= "number" then
            self:note_read_fail()
            return
        end
        self.read_fails = 0
        -- the bone's axes now, from the object and the turn just read; where
        -- the bone would be if the offset were in its frame, or the object's
        local k = unit_of(best.unit)
        local turn = compose(PERMS[best.perm], { TEST_TURN[1] / k, TEST_TURN[2] / k, TEST_TURN[3] / k })
        local bone_at = { x, y, z }
        local d_bone = len(sub(sub(now.o, apply(mul(now.m, tr(turn)), TEST_OFFSET)), bone_at))
        local d_self = len(sub(sub(now.o, apply(now.m, TEST_OFFSET)), bone_at))
        local near, far = math.min(d_bone, d_self), math.max(d_bone, d_self)
        if near > FRAME_NEAR or far - near < FRAME_NEAR then
            self.undecided += 1
            self.say(string.format("the test pin's offset fits neither frame well (bone %.3f m, object %.3f m)%s", d_bone, d_self,
                if self.undecided >= UNDECIDED_MOST then ": trying the next order" else ": testing again"))
            if self.undecided >= UNDECIDED_MOST then
                self.undecided = 0
                self.order_try += 1
            end
            return
        end
        local f = if d_bone < d_self then "bone" else "self"
        self.fit = { order = order, unit = best.unit, perm = best.perm, frame = f }
        if vise.storage.set(self.key, string.format("%d|%s|%d|%s", order, best.unit, best.perm, f)) == false then
            self.say("storage would not keep the attach reading (" .. self.key .. "): it is measured again next load")
        end
        self.say(string.format("the game reads a pin's turn in %s, order %d = axes %d%d%d, its offset in the %s frame",
            best.unit, order, PERMS[best.perm][1], PERMS[best.perm][2], PERMS[best.perm][3], f))
    else
        self.say(string.format("rotation order %d read as nothing known (closest %.3f)", order, best_d))
        self.order_try += 1
    end
end

-- Call every tick. `want`: whether the object should be worn now; `ped`: whose
-- body (default: the player's).
function Prop:update(dt: number, want: boolean, ped: string?)
    self.clock += dt
    self.pinned_ticks += 1
    self.pinned_s += dt
    local who = ped
    if who == nil then
        local ok, p = self:call("PLAYER::PLAYER_PED_ID", "->h")
        who = if ok and type(p) == "string" and handle_ok(p) then p else nil
    end
    self.since_sweep += dt
    local to_sweep = #self.asked > 0 and (self.obj ~= nil or who == nil or not want)
    if self.since_sweep >= SWEEP_S and (to_sweep or #self.leftover > 0) then
        self.since_sweep = 0
        self:drop_leftover()
        if to_sweep then
            self:sweep()
        end
    end
    if who == nil or not want then
        if self.obj ~= nil then
            self:remove(if who == nil then "no ped" else "not wanted")
        end
        return
    end
    if self.ped ~= nil and self.ped ~= who then
        self:remove("another ped")
        self.bone, self.ped_model = nil, nil
    end
    self.ped = who
    if self.ped_model == nil then
        local ok, model = self:call("ENTITY::GET_ENTITY_MODEL", "h->u64", who)
        self.ped_model = if ok and model ~= nil then tostring(model) else "?"
    end
    local obj = self.obj
    if obj ~= nil then
        self.still_s = if self:standing_still(who) then self.still_s + dt else 0
    end
    if obj ~= nil and self.stage == "worn" then
        self.since_check += dt
        if self.since_check >= CHECK_S then
            self.since_check = 0
            if not self:exists(obj) then
                self.say("the object is gone: making another")
                self:hold(nil)
                self:forget()
                self.stage = "none"
                return
            end
        end
        self:look_again(dt, who)
        return
    end

    if self.stage == "none" then
        if self.clock < self.next_spawn then
            return
        end
        if self.model_i == 0 then
            self:choose_model()
        end
        if self.clock < self.start_wait then
            local ok, yes = self:call("STREAMING::HAS_MODEL_LOADED", "u64->b", self.model)
            if not (ok and yes == true) then
                if not self.told_wait then
                    self.told_wait = true
                    self.say(string.format("the game has just started: the first object comes in %.0f s", self.start_wait - self.clock))
                end
                return
            end
        end
        if self.tries >= SPAWN_TRIES then
            self.say(string.format("no object after %d tries: giving up", self.tries))
            self:give_up()
            return
        end
        local body = self:frame(who)
        if body == nil then
            return
        end
        if self.bone == nil then
            if self.want_bone ~= nil then
                self.bone = self.want_bone
            else
                local pick, sure = self:pick_bone(who, body)
                local kept = self:kept_bone()
                if not sure and kept ~= nil then
                    self.say(string.format("no spine seen just now: bone %d, kept from before", kept))
                    pick = kept
                end
                self.bone = pick
            end
        end
        local where = self:target(body, who)
        -- one an earlier load of the script left on this ped
        local old = self:find(where, FIND_RADIUS)
        if old ~= nil and self:attached(old, who) then
            self.say("found one already on the ped: taking it")
            self:take(old)
            return
        end
        local ok, queued = self:call("VISE::_CREATE_OBJECT", "u64,v3,b->i32", self.model, where[1], where[2], where[3], false)
        if ok and queued == 0 then
            -- not sent to the game (every spawn slot busy): asked again soon
            if not self.warned.refused then
                self.warned.refused = true
                self.say("the game is busy with other spawns: asking again")
            end
            self.next_spawn = self.clock + 2
            return
        end
        self.tries += 1
        self.spawned_s = 0
        table.insert(self.asked, { at = where, t = self.clock, model = self.model })
        self.stage = "spawning"
        return
    end

    if self.stage == "spawning" then
        self.spawned_s += dt
        local h, model = self:find_asked()
        if h ~= nil then
            self:take(h, model)
        elseif self.spawned_s > SPAWN_WAIT_S then
            self.stage, self.next_spawn = "none", self.clock + 2
            if self.model_i < #self.models and self.tries >= MISSES_BEFORE_NEXT then
                self.model_i += 1
                self.model, self.tries = vise.mm3_64(self.models[self.model_i]), 0
                self.say("trying the model " .. self.models[self.model_i] .. " instead")
            end
        end
        return
    end

    if self.stage == "given_up" then
        -- an object asked for before can still come
        local h, model = self:find_asked()
        if h ~= nil then
            self:take(h, model)
        end
        return
    end

    if obj == nil or not self:exists(obj) then
        self:hold(nil)
        self:forget()
        self.stage = "none"
        return
    end
    local o = obj :: string

    if self.stage == "zero" then
        if not self:settled() or not self:holds(o, who, function()
            self:pin({ 0, 0, 0 }, { 0, 0, 0 }, 2)
        end) then
            return
        end
        local b, body = self:frame(o), self:frame(who)
        if b == nil or body == nil then
            self:note_read_fail()
            return
        end
        self.read_fails = 0
        self.bone_m = b
        local fit = self.fit
        -- the place kept from before: on at once, however the ped stands
        local k_off, k_loc = self:kept_place()
        if fit ~= nil and k_off ~= nil and k_loc ~= nil then
            self.kept = true
            if self:pin_at(k_off, k_loc) then
                self.stage = "final"
            end
            return
        end
        -- else measured from how the bone sits now: only while the ped stands still
        if self.still_s < STILL_S then
            return
        end
        if not self.bone_fresh and self.want_bone == nil then
            self.bone_fresh = true
            local now, sure = self:pick_bone(who, body)
            if now ~= nil and sure and now ~= self.bone then
                self.say(string.format("bone %d now (it was %s): pinning there", now, tostring(self.bone)))
                self.bone = now
                self:pin({ 0, 0, 0 }, { 0, 0, 0 }, 2)
                return
            end
        end
        if fit ~= nil then
            local off, loc = self:look_from(b, body, who)
            self.looks, self.look_s, self.kept = { { off = off, loc = loc } }, 0, false
            if self:pin_at(off, loc) then
                if self.looks_want <= 1 then
                    self:keep()
                end
                self.stage = "final"
            end
        elseif self.order_try <= #ORDERS then
            if self:pin(TEST_OFFSET, TEST_TURN, ORDERS[self.order_try]) then
                self.stage = "test"
            end
        else
            self.say("no rotation order read as known: giving up")
            self:give_up()
        end
        return
    end

    if self.stage == "test" then
        if not self:settled() or not self:holds(o, who, function()
            self:pin(TEST_OFFSET, TEST_TURN, ORDERS[self.order_try])
        end) then
            return
        end
        self:read_test(who)
        self:pin({ 0, 0, 0 }, { 0, 0, 0 }, 2)
        self.stage = "zero"
        return
    end

    if self.stage == "final" then
        if not self:settled() or not self:holds(o, who, function()
            self:pin_at(self.off_b :: V, self.loc :: M)
        end) then
            return
        end
        -- a check that does not depend on how the ped stands: the pin's origin,
        -- as the object gives it, against the game's own bone position
        local now, loc, off = self:frame(o), self.loc, self.off_b
        local ok, x, y, z = self:call(BONE_AT, "h,i32->v3", who, self.bone or -1)
        if now ~= nil and loc ~= nil and off ~= nil and ok and type(x) == "number" then
            local at = sub(now.o, apply(mul(now.m, tr(loc)), off))
            self.say(string.format("in place%s: the pin is %.1f cm from bone %s", if self.kept then " (kept from before)" else "",
                len(sub(at, { x, y, z })) * 100, tostring(self.bone)))
        end
        self.stage = "worn"
        if self.on_worn then
            pcall(self.on_worn, self.models[self.model_i])
        end
    end
end

return BodyProp
