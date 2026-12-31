-- VISE Modular Body Rig (`scripts/lib/body_rig.luau`)
-- Swaps a ped's visual appearance for an articulated multi-part 3D rig (for
-- example a Roblox R15 / R6 block character, armor suit, mascot, or mecha)
-- by attaching streamed `.zdr` limb drawables onto the ped's live skeleton
-- bones through `BodyProp` and hiding the underlying ped body safely via
-- alpha (`ENTITY::SET_ENTITY_ALPHA`).
--
-- Why this works cleanly on VI 1.0.2.1 without touching `.rpf` files:
--   * Each rigid limb part is streamed as a standard `vise-vfs` add-on prop
--     (`.zdr` + `.ztyp` under `mods/stream/addon/` or a mod package).
--   * Every part rides on the ped's own animated skeleton bone (`SKEL_Head`,
--     `SKEL_Spine3`, `SKEL_Pelvis`, arms, legs), so walking, sprinting,
--     driving, climbing, aiming, and ragdolling animate automatically.
--   * `BodyProp` auto-calibrates each bone's local axes against the ped's
--     standing frame and persists the calibration in `vise.storage`.
--   * The underlying ped stays untouched (same PersChar, archetype, inventory,
--     wardrobe, and save state) and is only hidden once the rig parts are
--     actually worn, then restored cleanly on disable, cutscene, character
--     switch, or script unload.
--
-- Load via `local BodyRig = require("body_rig")`.
--
-- Threading Contract: every method calls natives; call `update` from
-- `vise.on_tick` and `remove` from `vise.on_unload`.

local BodyProp = require("body_prop")

local BodyRig = {}

export type BoneSpec = {
    name: string,
    tag: number,
    side: number,
    forward: number,
    height: number,
}

export type PartSpec = {
    id: string,
    bone_name: string?,
    bone_tag: number?,
    bone_index: number?,
    models: { string },
    side: number?,
    forward: number?,
    height: number?,
    pitch: number?,
    roll: number?,
    yaw: number?,
    lift: number?,
    looks: number?,
    optional: boolean?,
}

export type Options = {
    id: string,
    parts: { PartSpec },
    enabled: boolean?,
    hide_mode: ("alpha" | "visible" | "none")?,
    min_worn_to_hide: number?,
    suspend_in_cutscene: boolean?,
    suspend_in_vehicle: boolean?,
    target_models: { string | number }?,
    start_wait: number?,
    storage_prefix: string?,
    log: ((string) -> ())?,
    on_state_change: ((string, number, number) -> ())?,
}

export type RigStatus = {
    id: string,
    enabled: boolean,
    active: boolean,
    phase: string,
    worn_count: number,
    total_parts: number,
    ped_hidden: boolean,
}

-- Canonical humanoid skeleton anchors (metres in the standing ped frame:
-- side = right, forward = ahead, height = up from entity origin).
-- Standard bone tags are tried first via PED::GET_PED_BONE_INDEX, then
-- ENTITY::GET_ENTITY_BONE_INDEX_BY_NAME(ped, joaat(name)), and finally
-- spatial bone-frame matching via ENTITY::GET_WORLD_POSITION_OF_ENTITY_BONE.
local BONES: { [string]: BoneSpec } = {
    SKEL_Pelvis     = { name = "SKEL_Pelvis",     tag = 11816, side =  0.00, forward =  0.00, height = -0.02 },
    SKEL_Spine3     = { name = "SKEL_Spine3",     tag = 24818, side =  0.00, forward =  0.00, height =  0.24 },
    SKEL_Head       = { name = "SKEL_Head",       tag = 31086, side =  0.00, forward =  0.00, height =  0.56 },
    SKEL_L_UpperArm = { name = "SKEL_L_UpperArm", tag = 45509, side = -0.20, forward =  0.00, height =  0.50 },
    SKEL_L_Forearm  = { name = "SKEL_L_Forearm",  tag = 61163, side = -0.42, forward =  0.02, height =  0.24 },
    SKEL_L_Hand     = { name = "SKEL_L_Hand",     tag = 18905, side = -0.58, forward =  0.03, height =  0.04 },
    SKEL_R_UpperArm = { name = "SKEL_R_UpperArm", tag = 40269, side =  0.20, forward =  0.00, height =  0.50 },
    SKEL_R_Forearm  = { name = "SKEL_R_Forearm",  tag = 28252, side =  0.42, forward =  0.02, height =  0.24 },
    SKEL_R_Hand     = { name = "SKEL_R_Hand",     tag = 57005, side =  0.58, forward =  0.03, height =  0.04 },
    SKEL_L_Thigh    = { name = "SKEL_L_Thigh",    tag = 58271, side = -0.11, forward =  0.00, height = -0.04 },
    SKEL_L_Calf     = { name = "SKEL_L_Calf",     tag = 63931, side = -0.12, forward = -0.01, height = -0.46 },
    SKEL_L_Foot     = { name = "SKEL_L_Foot",     tag = 14201, side = -0.12, forward =  0.02, height = -0.84 },
    SKEL_R_Thigh    = { name = "SKEL_R_Thigh",    tag = 51826, side =  0.11, forward =  0.00, height = -0.04 },
    SKEL_R_Calf     = { name = "SKEL_R_Calf",     tag = 36864, side =  0.12, forward = -0.01, height = -0.46 },
    SKEL_R_Foot     = { name = "SKEL_R_Foot",     tag = 52301, side =  0.12, forward =  0.02, height = -0.84 },
}

BodyRig.BONES = BONES

local BONE_SCAN_MAX = 400
local BONE_VERIFY_RADIUS = 0.55
local BONE_SPATIAL_RADIUS = 0.45

local function ncall(name: string, sig: string, ...: any): (boolean, ...any)
    return pcall(vise.native.call, name, sig, ...)
end

local function is_valid_handle(h: any): boolean
    return h ~= nil and h ~= false and h ~= 0 and h ~= "" and h ~= "0"
end

local function ped_frame_basis(ped: any): ({ number }?, { { number } }?)
    local ok0, ox, oy, oz = ncall("ENTITY::GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS", "h,v3->v3", ped, 0, 0, 0)
    local okx, xx, xy, xz = ncall("ENTITY::GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS", "h,v3->v3", ped, 1, 0, 0)
    local oky, yx, yy, yz = ncall("ENTITY::GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS", "h,v3->v3", ped, 0, 1, 0)
    local okz, zx, zy, zz = ncall("ENTITY::GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS", "h,v3->v3", ped, 0, 0, 1)
    if not (ok0 and okx and oky and okz) then
        return nil, nil
    end
    if type(ox) ~= "number" or type(xx) ~= "number" or type(yx) ~= "number" or type(zx) ~= "number" then
        return nil, nil
    end
    local origin = { ox, oy, oz }
    local basis = {
        { xx - ox, xy - oy, xz - oz }, -- right (+side)
        { yx - ox, yy - oy, yz - oz }, -- forward (+forward)
        { zx - ox, zy - oy, zz - oz }, -- up (+height)
    }
    return origin, basis
end

local function world_to_local(origin: { number }, basis: { { number } }, wx: number, wy: number, wz: number): (number, number, number)
    local dx, dy, dz = wx - origin[1], wy - origin[2], wz - origin[3]
    local r = basis[1]
    local f = basis[2]
    local u = basis[3]
    return dx * r[1] + dy * r[2] + dz * r[3],
        dx * f[1] + dy * f[2] + dz * f[3],
        dx * u[1] + dy * u[2] + dz * u[3]
end

local function bone_local_pos(ped: any, origin: { number }, basis: { { number } }, idx: number): (number?, number?, number?)
    if idx < 0 then
        return nil, nil, nil
    end
    local ok, bx, by, bz = ncall("ENTITY::GET_WORLD_POSITION_OF_ENTITY_BONE", "h,i32->v3", ped, idx)
    if not ok or type(bx) ~= "number" or type(by) ~= "number" or type(bz) ~= "number" then
        return nil, nil, nil
    end
    if bx == 0 and by == 0 and bz == 0 then
        return nil, nil, nil
    end
    local lx, ly, lz = world_to_local(origin, basis, bx, by, bz)
    if math.abs(lx) > 3.0 or math.abs(ly) > 3.0 or math.abs(lz) > 3.0 then
        return nil, nil, nil
    end
    return lx, ly, lz
end

local function dist3(ax: number, ay: number, az: number, bx: number, by: number, bz: number): number
    local dx, dy, dz = ax - bx, ay - by, az - bz
    return math.sqrt(dx * dx + dy * dy + dz * dz)
end

-- Resolves a bone index for `spec` on `ped`:
--   1. Explicit `part.bone_index` if provided.
--   2. Cached index in `vise.storage` for `(ped_model, bone_name)`.
--   3. `ENTITY::GET_ENTITY_BONE_INDEX_BY_NAME(ped, vise.joaat(name))` (`h,u32->i32` on 1.0.2.1).
--   4. `PED::GET_PED_BONE_INDEX(ped, tag)` verified against the ped frame.
--   5. Spatial nearest-bone fallback across `0..BONE_SCAN_MAX - 1` with hemisphere guard.
local function resolve_bone_index(
    ped: any,
    ped_model: any,
    part: PartSpec,
    origin: { number }?,
    basis: { { number } }?,
    cache_prefix: string
): number?
    if type(part.bone_index) == "number" and part.bone_index >= 0 then
        return part.bone_index
    end

    local bname = part.bone_name
    local canon = if bname ~= nil then BONES[bname] else nil
    local tag = part.bone_tag or (if canon ~= nil then canon.tag else nil)
    local want_s = if part.side ~= nil then part.side elseif canon ~= nil then canon.side else 0
    local want_f = if part.forward ~= nil then part.forward elseif canon ~= nil then canon.forward else 0
    local want_h = if part.height ~= nil then part.height elseif canon ~= nil then canon.height else 0

    local storage_key: string? = nil
    if bname ~= nil and ped_model ~= nil and vise.storage ~= nil then
        storage_key = string.format("%s_bone_%s_%s", cache_prefix, tostring(ped_model), bname)
        local ok_s, cached = pcall(vise.storage.get, storage_key)
        if ok_s and type(cached) == "number" and cached >= 0 then
            return cached
        end
    end

    local function store_idx(idx: number): number
        if storage_key ~= nil and vise.storage ~= nil then
            pcall(vise.storage.set, storage_key, idx)
        end
        return idx
    end

    local function verify_and_store(idx: number, radius: number, enforce_side: boolean): number?
        if idx < 0 then
            return nil
        end
        if origin ~= nil and basis ~= nil then
            local lx, ly, lz = bone_local_pos(ped, origin, basis, idx)
            if lx == nil or ly == nil or lz == nil then
                return nil
            end
            if enforce_side and math.abs(want_s) >= 0.07 then
                if (want_s < 0 and lx > -0.02) or (want_s > 0 and lx < 0.02) then
                    return nil
                end
            end
            if dist3(lx, ly, lz, want_s, want_f, want_h) > radius then
                return nil
            end
        end
        return store_idx(idx)
    end

    -- 1.0.2.1 exact bone lookup by unsigned 32-bit joaat hash (works in any pose: standing, seated, driving).
    if bname ~= nil and type(vise.joaat) == "function" then
        local ok_u, idx_u = ncall("ENTITY::GET_ENTITY_BONE_INDEX_BY_NAME", "h,u32->i32", ped, vise.joaat(bname))
        if ok_u and type(idx_u) == "number" and idx_u >= 0 then
            return store_idx(idx_u)
        end
    end

    if bname ~= nil then
        local ok_s, idx_s = ncall("ENTITY::GET_ENTITY_BONE_INDEX_BY_NAME", "h,str->i32", ped, bname)
        if ok_s and type(idx_s) == "number" and idx_s >= 0 then
            return store_idx(idx_s)
        end
    end

    if tag ~= nil then
        local ok_t, idx_t = ncall("PED::GET_PED_BONE_INDEX", "h,i32->i32", ped, tag)
        if ok_t and type(idx_t) == "number" and idx_t >= 0 then
            local hit = verify_and_store(idx_t, BONE_VERIFY_RADIUS, false)
            if hit ~= nil then
                return hit
            end
        end
    end

    if origin == nil or basis == nil then
        return nil
    end

    local best_idx: number? = nil
    local best_dist = BONE_SPATIAL_RADIUS
    local need_side = math.abs(want_s) >= 0.07
    for i = 0, BONE_SCAN_MAX - 1 do
        local lx, ly, lz = bone_local_pos(ped, origin, basis, i)
        if lx ~= nil and ly ~= nil and lz ~= nil then
            local side_ok = true
            if need_side then
                if (want_s < 0 and lx > -0.02) or (want_s > 0 and lx < 0.02) then
                    side_ok = false
                end
            end
            if side_ok then
                local d = dist3(lx, ly, lz, want_s, want_f, want_h)
                if d < best_dist then
                    best_dist = d
                    best_idx = i
                end
            end
        end
    end
    if best_idx ~= nil then
        return store_idx(best_idx)
    end
    return nil
end

local function normalize_target_hashes(list: { string | number }?): { [string]: boolean }?
    if list == nil or #list == 0 then
        return nil
    end
    local set: { [string]: boolean } = {}
    for _, entry in ipairs(list) do
        if type(entry) == "number" then
            set[tostring(entry)] = true
        elseif type(entry) == "string" then
            if string.sub(entry, 1, 2) == "0x" or string.sub(entry, 1, 2) == "0X" then
                set[string.lower(entry)] = true
                local n = tonumber(entry)
                if n ~= nil then
                    set[tostring(n)] = true
                end
            else
                if type(vise.mm3_64) == "function" then
                    local ok_m, h = pcall(vise.mm3_64, entry)
                    if ok_m and h ~= nil then
                        set[tostring(h)] = true
                    end
                end
                if type(vise.joaat) == "function" then
                    local ok_j, h = pcall(vise.joaat, entry)
                    if ok_j and h ~= nil then
                        set[tostring(h)] = true
                    end
                end
            end
        end
    end
    return set
end

local function model_matches(set: { [string]: boolean }?, model_val: any): boolean
    if set == nil then
        return true
    end
    if model_val == nil then
        return false
    end
    local s = tostring(model_val)
    return set[s] == true or set[string.lower(s)] == true
end

local function apply_ped_hide(ped: any, mode: string, hide: boolean): boolean
    if mode == "none" or not is_valid_handle(ped) then
        return false
    end
    if mode == "visible" then
        ncall("ENTITY::SET_ENTITY_VISIBLE", "h,b->", ped, not hide)
        return hide
    end
    -- Default "alpha" mode keeps attached rig drawables visible while hiding
    -- the stock ped mesh cleanly.
    if hide then
        ncall("ENTITY::SET_ENTITY_ALPHA", "h,i32,b->", ped, 0, false)
        return true
    else
        ncall("ENTITY::RESET_ENTITY_ALPHA", "h->", ped)
        ncall("ENTITY::SET_ENTITY_ALPHA", "h,i32,b->", ped, 255, false)
        return false
    end
end

type PartRuntime = {
    spec: PartSpec,
    prop: any?,
    bone_resolved: number?,
}

local RigMT = {}
RigMT.__index = RigMT

function BodyRig.new(opts: Options): any
    assert(type(opts) == "table", "BodyRig.new: opts table required")
    assert(type(opts.id) == "string" and opts.id ~= "", "BodyRig.new: non-empty id required")
    assert(type(opts.parts) == "table" and #opts.parts > 0, "BodyRig.new: at least one part required")

    local self = setmetatable({}, RigMT)
    self.id = opts.id
    self.enabled = if opts.enabled == nil then true else (opts.enabled == true)
    self.hide_mode = opts.hide_mode or "alpha"
    self.min_worn_to_hide = math.max(1, opts.min_worn_to_hide or 1)
    self.suspend_in_cutscene = if opts.suspend_in_cutscene == nil then true else (opts.suspend_in_cutscene == true)
    self.suspend_in_vehicle = opts.suspend_in_vehicle == true
    self.target_hashes = normalize_target_hashes(opts.target_models)
    self.start_wait = opts.start_wait or 0
    self.storage_prefix = opts.storage_prefix or ("body_rig:" .. opts.id)
    self.log_fn = opts.log
    self.on_state_change = opts.on_state_change

    self.parts = {} :: { PartRuntime }
    for _, part in ipairs(opts.parts) do
        table.insert(self.parts, {
            spec = part,
            prop = nil,
            bone_resolved = nil,
        })
    end

    self.ped = nil :: any
    self.ped_model = nil :: any
    self.ped_hidden = false
    self.phase = "idle"
    self.last_worn_count = 0
    return self
end

function RigMT:_say(msg: string)
    if self.log_fn ~= nil then
        pcall(self.log_fn, "[body_rig:" .. self.id .. "] " .. msg)
    end
end

function RigMT:_emit_state(phase: string, worn: number)
    if phase ~= self.phase or worn ~= self.last_worn_count then
        self.phase = phase
        self.last_worn_count = worn
        if self.on_state_change ~= nil then
            pcall(self.on_state_change, phase, worn, #self.parts)
        end
    end
end

function RigMT:_restore_ped(ped: any)
    if self.ped_hidden and is_valid_handle(ped) then
        apply_ped_hide(ped, self.hide_mode, false)
    end
    self.ped_hidden = false
end

function RigMT:_teardown_parts(reason: string?)
    for _, entry in ipairs(self.parts) do
        if entry.prop ~= nil then
            pcall(function()
                entry.prop:remove(reason)
            end)
            entry.prop = nil
        end
        entry.bone_resolved = nil
    end
end

-- Limb bone-chain alignment: orient arm & leg segments directly along the live
-- parent->child bone vector so arms/hands/legs stay locked to their real joints
-- even if the ped is idling, leaning, aiming, or seated when calibrating.
local LIMB_ALIGN: { [string]: { child: string?, parent: string?, side_push: number } } = {
    SKEL_L_UpperArm = { child = "SKEL_L_Forearm", side_push = -0.065 },
    SKEL_L_Forearm  = { child = "SKEL_L_Hand",    side_push = -0.045 },
    SKEL_L_Hand     = { parent = "SKEL_L_Forearm", side_push = -0.035 },
    SKEL_R_UpperArm = { child = "SKEL_R_Forearm", side_push =  0.065 },
    SKEL_R_Forearm  = { child = "SKEL_R_Hand",    side_push =  0.045 },
    SKEL_R_Hand     = { parent = "SKEL_R_Forearm", side_push =  0.035 },
    SKEL_L_Thigh    = { child = "SKEL_L_Calf",    side_push = -0.015 },
    SKEL_L_Calf     = { child = "SKEL_L_Foot",    side_push = -0.015 },
    SKEL_R_Thigh    = { child = "SKEL_R_Calf",    side_push =  0.015 },
    SKEL_R_Calf     = { child = "SKEL_R_Foot",    side_push =  0.015 },
}

local function v_sub(a: { number }, b: { number }): { number }
    return { a[1] - b[1], a[2] - b[2], a[3] - b[3] }
end
local function v_add(a: { number }, b: { number }, k: number): { number }
    return { a[1] + b[1] * k, a[2] + b[2] * k, a[3] + b[3] * k }
end
local function v_dot(a: { number }, b: { number }): number
    return a[1] * b[1] + a[2] * b[2] + a[3] * b[3]
end
local function v_cross(a: { number }, b: { number }): { number }
    return { a[2] * b[3] - a[3] * b[2], a[3] * b[1] - a[1] * b[3], a[1] * b[2] - a[2] * b[1] }
end
local function v_norm(a: { number }): { number }?
    local l = math.sqrt(v_dot(a, a))
    if l < 1e-4 then
        return nil
    end
    return { a[1] / l, a[2] / l, a[3] / l }
end

local function bone_world_pos(ped: any, idx: number): { number }?
    local ok, bx, by, bz = ncall("ENTITY::GET_WORLD_POSITION_OF_ENTITY_BONE", "h,i32->v3", ped, idx)
    if not ok or type(bx) ~= "number" or type(by) ~= "number" or type(bz) ~= "number" then
        return nil
    end
    if bx == 0 and by == 0 and bz == 0 then
        return nil
    end
    return { bx, by, bz }
end

local function make_limb_target_fn(
    bone_idx: number,
    other_idx: number,
    is_child: boolean,
    side_push: number
): ((body: any, who: string) -> ({ number }?, { { number } }?))
    return function(body: any, who: string): ({ number }?, { { number } }?)
        local p_self = bone_world_pos(who, bone_idx)
        local p_other = bone_world_pos(who, other_idx)
        if p_self == nil or p_other == nil then
            return nil, nil
        end
        -- Limb meshes extend from origin (0,0,0) DOWN along -Z toward their child joint.
        -- So +Z (`up`) points from child -> self (or from self -> parent for hands).
        local raw_up = if is_child then v_sub(p_self, p_other) else v_sub(p_other, p_self)
        local up = v_norm(raw_up)
        if up == nil then
            return nil, nil
        end
        local bm = body.m
        local body_right = { bm[1][1], bm[2][1], bm[3][1] }
        local body_fwd = { bm[1][2], bm[2][2], bm[3][2] }
        -- Project body_fwd perpendicular to `up`; fall back to body_right if parallel.
        local fwd = v_norm(v_add(body_fwd, up, -v_dot(body_fwd, up)))
        if fwd == nil then
            fwd = v_norm(v_cross(up, body_right))
        end
        if fwd == nil then
            return nil, nil
        end
        local right = v_norm(v_cross(fwd, up))
        if right == nil then
            return nil, nil
        end
        fwd = v_cross(up, right)
        local origin = v_add(p_self, body_right, side_push)
        local mat = {
            { right[1], fwd[1], up[1] },
            { right[2], fwd[2], up[2] },
            { right[3], fwd[3], up[3] },
        }
        return origin, mat
    end
end

function RigMT:_ensure_parts_for_ped(ped: any, ped_model: any)
    local need_resolve = false
    for _, entry in ipairs(self.parts) do
        if entry.prop == nil then
            need_resolve = true
            break
        end
    end
    if not need_resolve then
        return
    end

    local origin, basis = ped_frame_basis(ped)
    local bone_by_name: { [string]: number } = {}
    for _, entry in ipairs(self.parts) do
        local p = entry.spec
        if entry.bone_resolved == nil then
            entry.bone_resolved = resolve_bone_index(ped, ped_model, p, origin, basis, self.storage_prefix)
        end
        if p.bone_name ~= nil and entry.bone_resolved ~= nil then
            bone_by_name[p.bone_name] = entry.bone_resolved
        end
    end

    for _, entry in ipairs(self.parts) do
        if entry.prop == nil then
            local p = entry.spec
            local canon = if p.bone_name ~= nil then BONES[p.bone_name] else nil
            local bone_idx = entry.bone_resolved
            if bone_idx ~= nil or p.bone_name == nil then
                local target_fn = nil
                if p.bone_name ~= nil and bone_idx ~= nil then
                    local chain = LIMB_ALIGN[p.bone_name]
                    if chain ~= nil then
                        local other_name = chain.child or chain.parent
                        local other_idx = if other_name ~= nil then bone_by_name[other_name] else nil
                        if other_idx == nil and other_name ~= nil then
                            other_idx = resolve_bone_index(ped, ped_model, { id = other_name, bone_name = other_name, models = {} }, origin, basis, self.storage_prefix)
                            if other_idx ~= nil then
                                bone_by_name[other_name] = other_idx
                            end
                        end
                        if other_idx ~= nil and other_idx ~= bone_idx then
                            target_fn = make_limb_target_fn(bone_idx, other_idx, chain.child ~= nil, chain.side_push)
                        end
                    end
                end
                self:_say(string.format("part '%s' -> bone %s (model=%s%s)", p.id, tostring(bone_idx), p.models[1] or "?",
                    if target_fn ~= nil then ", chain-aligned" else ""))
                entry.prop = BodyProp.new({
                    models = p.models,
                    side = if p.side ~= nil then p.side elseif canon ~= nil then canon.side else 0,
                    forward = if p.forward ~= nil then p.forward elseif canon ~= nil then canon.forward else 0,
                    height = if p.height ~= nil then p.height elseif canon ~= nil then canon.height else 0,
                    pitch = p.pitch or 0,
                    roll = p.roll or 0,
                    yaw = p.yaw or 0,
                    lift = p.lift or 0,
                    bone = bone_idx,
                    looks = p.looks or 1,
                    start_wait = self.start_wait,
                    storage_key = self.storage_prefix .. ":fit",
                    place_key = self.storage_prefix .. ":place:" .. p.id,
                    target_fn = target_fn,
                    log = self.log_fn,
                })
            end
        end
    end
end

function RigMT:set_enabled(enabled: boolean)
    local next_val = enabled == true
    if next_val == self.enabled then
        return
    end
    self.enabled = next_val
    if not next_val then
        self:_restore_ped(self.ped)
        self:_teardown_parts("disabled")
        self:_emit_state("disabled", 0)
    end
end

function RigMT:toggle(): boolean
    self:set_enabled(not self.enabled)
    return self.enabled
end

function RigMT:status(): RigStatus
    local worn = 0
    for _, entry in ipairs(self.parts) do
        if entry.prop ~= nil and entry.prop:is_worn() then
            worn += 1
        end
    end
    return {
        id = self.id,
        enabled = self.enabled,
        active = self.phase == "active",
        phase = self.phase,
        worn_count = worn,
        total_parts = #self.parts,
        ped_hidden = self.ped_hidden,
    }
end

function RigMT:update(dt: number, explicit_ped: any?)
    local ped = explicit_ped
    if ped == nil then
        local ok_p, player_ped = ncall("PLAYER::PLAYER_PED_ID", "->h")
        if ok_p then
            ped = player_ped
        end
    end

    if not is_valid_handle(ped) then
        if self.ped ~= nil then
            self:_restore_ped(self.ped)
            self:_teardown_parts("no_ped")
            self.ped = nil
            self.ped_model = nil
        end
        self:_emit_state("idle", 0)
        return
    end

    local ok_m, ped_model = ncall("ENTITY::GET_ENTITY_MODEL", "h->u64", ped)
    if not ok_m then
        ped_model = nil
    end

    if self.ped ~= ped or (self.ped_model ~= nil and ped_model ~= nil and self.ped_model ~= ped_model) then
        if self.ped ~= nil then
            self:_restore_ped(self.ped)
            self:_teardown_parts("ped_changed")
        end
        self.ped = ped
        self.ped_model = ped_model
        self:_say(string.format("tracking ped=%s model=%s", tostring(ped), tostring(ped_model)))
    end

    if not self.enabled then
        self:_restore_ped(ped)
        for _, entry in ipairs(self.parts) do
            if entry.prop ~= nil then
                entry.prop:update(dt, false)
            end
        end
        self:_emit_state("disabled", 0)
        return
    end

    if not model_matches(self.target_hashes, ped_model) then
        self:_restore_ped(ped)
        for _, entry in ipairs(self.parts) do
            if entry.prop ~= nil then
                entry.prop:update(dt, false)
            end
        end
        self:_emit_state("target_mismatch", 0)
        return
    end

    if self.suspend_in_cutscene then
        local ok_c, in_cut = ncall("ANIMSCENE::_IS_CUTSCENE_PLAYING", "->b")
        if ok_c and in_cut == true then
            self:_restore_ped(ped)
            for _, entry in ipairs(self.parts) do
                if entry.prop ~= nil then
                    entry.prop:update(dt, false)
                end
            end
            self:_emit_state("suspended_cutscene", 0)
            return
        end
    end

    if self.suspend_in_vehicle then
        local ok_v, in_veh = ncall("PED::IS_PED_IN_ANY_VEHICLE", "h,b->b", ped, false)
        if ok_v and in_veh == true then
            self:_restore_ped(ped)
            for _, entry in ipairs(self.parts) do
                if entry.prop ~= nil then
                    entry.prop:update(dt, false)
                end
            end
            self:_emit_state("suspended_vehicle", 0)
            return
        end
    end

    self:_ensure_parts_for_ped(ped, ped_model)

    local worn = 0
    for _, entry in ipairs(self.parts) do
        if entry.prop ~= nil then
            entry.prop:update(dt, true)
            if entry.prop:is_worn() then
                worn += 1
            end
        end
    end

    if worn >= self.min_worn_to_hide then
        if not self.ped_hidden then
            self.ped_hidden = apply_ped_hide(ped, self.hide_mode, true)
            if self.ped_hidden then
                self:_say(string.format("active (%d/%d parts worn)", worn, #self.parts))
            end
        end
        self:_emit_state("active", worn)
    else
        self:_restore_ped(ped)
        self:_emit_state("loading", worn)
    end
end

function RigMT:remove(reason: string?)
    self:_restore_ped(self.ped)
    self:_teardown_parts(reason or "unload")
    self.ped = nil
    self.ped_model = nil
    self:_emit_state("removed", 0)
end

-- Convenience builder for a 15-bone R15 humanoid rig (such as the Roblox Jason
-- preset generated by `scripts/stream-ped/ped_rig_pack.py`). Each part expects
-- a streamed add-on model named `<prefix>_<part_id>` (e.g. `roblox_jason_head`).
export type RobloxR15Options = {
    id: string?,
    model_prefix: string?,
    include_bandana: boolean?,
    include_goatee: boolean?,
    target_models: { string | number }?,
    hide_mode: ("alpha" | "visible" | "none")?,
    min_worn_to_hide: number?,
    suspend_in_cutscene: boolean?,
    suspend_in_vehicle: boolean?,
    start_wait: number?,
    enabled: boolean?,
    log: ((string) -> ())?,
    on_state_change: ((string, number, number) -> ())?,
}

local R15_LAYOUT: { { id: string, bone: string, lift: number } } = {
    { id = "pelvis",      bone = "SKEL_Pelvis",     lift = 0.00 },
    { id = "torso",       bone = "SKEL_Spine3",     lift = 0.00 },
    { id = "head",        bone = "SKEL_Head",       lift = 0.00 },
    { id = "l_upper_arm", bone = "SKEL_L_UpperArm", lift = 0.00 },
    { id = "l_forearm",   bone = "SKEL_L_Forearm",  lift = 0.00 },
    { id = "l_hand",      bone = "SKEL_L_Hand",     lift = 0.00 },
    { id = "r_upper_arm", bone = "SKEL_R_UpperArm", lift = 0.00 },
    { id = "r_forearm",   bone = "SKEL_R_Forearm",  lift = 0.00 },
    { id = "r_hand",      bone = "SKEL_R_Hand",     lift = 0.00 },
    { id = "l_thigh",     bone = "SKEL_L_Thigh",    lift = 0.00 },
    { id = "l_calf",      bone = "SKEL_L_Calf",     lift = 0.00 },
    { id = "l_foot",      bone = "SKEL_L_Foot",     lift = 0.00 },
    { id = "r_thigh",     bone = "SKEL_R_Thigh",    lift = 0.00 },
    { id = "r_calf",      bone = "SKEL_R_Calf",     lift = 0.00 },
    { id = "r_foot",      bone = "SKEL_R_Foot",     lift = 0.00 },
}

function BodyRig.roblox_r15(opts: RobloxR15Options?): any
    local cfg = opts or ({} :: RobloxR15Options)
    local prefix = cfg.model_prefix or "roblox_jason"
    local parts: { PartSpec } = {}
    for _, slot in ipairs(R15_LAYOUT) do
        local b = BONES[slot.bone]
        table.insert(parts, {
            id = slot.id,
            bone_name = slot.bone,
            bone_tag = b.tag,
            models = { prefix .. "_" .. slot.id },
            side = b.side,
            forward = b.forward,
            height = b.height,
            lift = slot.lift,
        })
    end
    if cfg.include_bandana ~= false then
        local hb = BONES.SKEL_Head
        table.insert(parts, {
            id = "bandana",
            bone_name = "SKEL_Head",
            bone_tag = hb.tag,
            models = { prefix .. "_bandana" },
            side = hb.side,
            forward = hb.forward,
            height = hb.height,
            optional = true,
        })
    end
    if cfg.include_goatee == true then
        local hb = BONES.SKEL_Head
        table.insert(parts, {
            id = "goatee",
            bone_name = "SKEL_Head",
            bone_tag = hb.tag,
            models = { prefix .. "_goatee" },
            side = hb.side,
            forward = hb.forward,
            height = hb.height,
            optional = true,
        })
    end
    return BodyRig.new({
        id = cfg.id or prefix,
        parts = parts,
        enabled = cfg.enabled,
        hide_mode = cfg.hide_mode or "alpha",
        min_worn_to_hide = cfg.min_worn_to_hide or 4,
        suspend_in_cutscene = cfg.suspend_in_cutscene,
        suspend_in_vehicle = cfg.suspend_in_vehicle,
        target_models = cfg.target_models,
        start_wait = cfg.start_wait or 3,
        log = cfg.log,
        on_state_change = cfg.on_state_change,
    })
end

return BodyRig
