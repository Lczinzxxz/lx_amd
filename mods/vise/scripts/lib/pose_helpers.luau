--!strict
-- VISE Ped Bone Pose Helper Module (`scripts/lib/pose_helpers.luau`)
-- Pure-Luau wrapper for the 7 `VISE::_PED_BONE_*` built-in natives backed by
-- VISE's 1.0.2.1 AnimPose FK pass (`AnimPoseApiExt`).
-- Loadable via `local Pose = require("pose_helpers")`.
--
-- Threading Contract:
--   * All functions in this module invoke or probe host natives and MUST only
--     be called inside `vise.on_tick` (or `vise.on_unload` for "reload"/"removed").
--   * Every function degrades gracefully when the pose natives are unavailable.

local PoseHelpers = {}

local ZERO_HANDLE = string.rep("\0", 16)

export type PoseVec3 = {
    x: number?,
    y: number?,
    z: number?,
    [number]: number,
}

export type PoseBoneSpec = {
    rot: PoseVec3?,
    offset: PoseVec3?,
    scale: PoseVec3?,
    blend: number?,
}

export type PoseHooks = {
    available: (() -> boolean)?,
    resolve: ((name: string) -> any)?,
    call: ((name: string, sig: string, ...any) -> ...any)?,
    handle_valid: ((handle: string) -> boolean)?,
}

-- Optional override hooks for offline testing or custom wrappers.
PoseHelpers.hooks = {} :: PoseHooks

local function is_finite(v: any): boolean
    return type(v) == "number" and v == v and v ~= math.huge and v ~= -math.huge
end

local function is_valid_ped(ped: any): boolean
    if type(ped) ~= "string" or #ped ~= 16 or ped == ZERO_HANDLE then
        return false
    end
    local hook = PoseHelpers.hooks.handle_valid
    if type(hook) == "function" then
        local ok, valid = pcall(hook, ped)
        return ok and valid == true
    end
    if type(vise) == "table" and type(vise.native) == "table" and type(vise.native.handle_valid) == "function" then
        local ok, valid = pcall(vise.native.handle_valid, ped)
        if ok then
            return valid == true
        end
    end
    return true
end

local function native_available(): boolean
    local hook = PoseHelpers.hooks.available
    if type(hook) == "function" then
        local ok, avail = pcall(hook)
        return ok and avail == true
    end
    if type(vise) ~= "table" or type(vise.native) ~= "table" then
        return false
    end
    if type(vise.native.available) ~= "function" then
        return false
    end
    local ok, avail = pcall(vise.native.available)
    return ok and avail == true
end

local function has_native(name: string): boolean
    if not native_available() then
        return false
    end
    local resolve_hook = PoseHelpers.hooks.resolve
    if type(resolve_hook) == "function" then
        local ok, resolved = pcall(resolve_hook, name)
        return ok and resolved ~= nil
    end
    if type(vise) == "table" and type(vise.native) == "table" and type(vise.native.resolve) == "function" then
        local ok, resolved = pcall(vise.native.resolve, name)
        if not ok or resolved == nil then
            return false
        end
    end
    return true
end

local function invoke(name: string, sig: string, ...: any): (boolean, any)
    local call_hook = PoseHelpers.hooks.call
    if type(call_hook) == "function" then
        return pcall(call_hook, name, sig, ...)
    end
    return pcall(vise.native.call, name, sig, ...)
end

local function resolve_blend(blend: number?): number?
    if blend == nil then
        return 1.0
    end
    if not is_finite(blend) then
        return nil
    end
    if blend < 0.0 or blend > 1.0 then
        return nil
    end
    return blend
end

local function extract_vec3(v: any): (boolean, number, number, number)
    if type(v) ~= "table" then
        return false, 0, 0, 0
    end
    local x = v.x
    if x == nil then
        x = v[1]
    end
    local y = v.y
    if y == nil then
        y = v[2]
    end
    local z = v.z
    if z == nil then
        z = v[3]
    end
    if not is_finite(x) or not is_finite(y) or not is_finite(z) then
        return false, 0, 0, 0
    end
    return true, x :: number, y :: number, z :: number
end

local function set_channel(
    native_name: string,
    ped: string,
    bone_index: number,
    v0: number,
    v1: number,
    v2: number,
    blend: number?
): boolean
    if not has_native(native_name) then
        return false
    end
    if not is_valid_ped(ped) then
        return false
    end
    if not is_finite(bone_index) or bone_index < 0 then
        return false
    end
    if not is_finite(v0) or not is_finite(v1) or not is_finite(v2) then
        return false
    end
    local safe_blend = resolve_blend(blend)
    if safe_blend == nil then
        return false
    end
    local ok, res = invoke(
        native_name,
        "h,i32,f32,f32,f32,f32->b",
        ped,
        math.floor(bone_index),
        v0,
        v1,
        v2,
        safe_blend
    )
    return ok and res == true
end

-- Returns true when the host exposes VISE's `VISE::_PED_BONE_*` natives.
function PoseHelpers.available(): boolean
    return has_native("VISE::_PED_BONE_SET_ROTATION")
end

-- Sets an Euler XYZ rotation override (degrees) on `bone_index` for `ped`.
-- `blend` defaults to 1.0 and must lie in [0.0, 1.0].
function PoseHelpers.set_rotation(
    ped: string,
    bone_index: number,
    rx_deg: number,
    ry_deg: number,
    rz_deg: number,
    blend: number?
): boolean
    return set_channel("VISE::_PED_BONE_SET_ROTATION", ped, bone_index, rx_deg, ry_deg, rz_deg, blend)
end

-- Sets a local translation offset override (meters) on `bone_index` for `ped`.
-- `blend` defaults to 1.0 and must lie in [0.0, 1.0].
function PoseHelpers.set_offset(
    ped: string,
    bone_index: number,
    ox: number,
    oy: number,
    oz: number,
    blend: number?
): boolean
    return set_channel("VISE::_PED_BONE_SET_OFFSET", ped, bone_index, ox, oy, oz, blend)
end

-- Sets a local scale override on `bone_index` for `ped`.
-- `blend` defaults to 1.0 and must lie in [0.0, 1.0].
function PoseHelpers.set_scale(
    ped: string,
    bone_index: number,
    sx: number,
    sy: number,
    sz: number,
    blend: number?
): boolean
    return set_channel("VISE::_PED_BONE_SET_SCALE", ped, bone_index, sx, sy, sz, blend)
end

-- Clears all pose override channels on a single `bone_index` for `ped`.
function PoseHelpers.clear(ped: string, bone_index: number): boolean
    if not has_native("VISE::_PED_BONE_CLEAR") then
        return false
    end
    if not is_valid_ped(ped) or not is_finite(bone_index) or bone_index < 0 then
        return false
    end
    local ok, res = invoke("VISE::_PED_BONE_CLEAR", "h,i32->b", ped, math.floor(bone_index))
    return ok and res == true
end

-- Clears every bone pose override registered for `ped`.
function PoseHelpers.clear_all(ped: string): boolean
    if not has_native("VISE::_PED_BONE_CLEAR_ALL") then
        return false
    end
    if not is_valid_ped(ped) then
        return false
    end
    local ok, res = invoke("VISE::_PED_BONE_CLEAR_ALL", "h->b", ped)
    return ok and res == true
end

-- Returns the number of active bone overrides on `ped` (0 when unavailable or invalid).
function PoseHelpers.override_count(ped: string): number
    if not has_native("VISE::_PED_BONE_OVERRIDE_COUNT") then
        return 0
    end
    if not is_valid_ped(ped) then
        return 0
    end
    local ok, count = invoke("VISE::_PED_BONE_OVERRIDE_COUNT", "h->i32", ped)
    if not ok or type(count) ~= "number" or count < 0 then
        return 0
    end
    return math.floor(count)
end

-- Returns the total skeleton bone count for `ped` (0 when unavailable or invalid).
function PoseHelpers.bone_count(ped: string): number
    if not has_native("VISE::_PED_BONE_COUNT") then
        return 0
    end
    if not is_valid_ped(ped) then
        return 0
    end
    local ok, count = invoke("VISE::_PED_BONE_COUNT", "h->i32", ped)
    if not ok or type(count) ~= "number" or count < 0 then
        return 0
    end
    return math.floor(count)
end

-- Batch-applies a table of bone overrides:
--   `{ [bone_index] = { rot = {x,y,z}, offset = {x,y,z}, scale = {x,y,z}, blend = 1.0 } }`
-- Accepts either array `{x, y, z}` or named `{x = ..., y = ..., z = ...}` vectors.
-- Returns `(all_ok, applied_channel_count)`.
function PoseHelpers.apply_table(
    ped: string,
    overrides: { [number]: PoseBoneSpec }
): (boolean, number)
    if not PoseHelpers.available() or not is_valid_ped(ped) or type(overrides) ~= "table" then
        return false, 0
    end
    local all_ok = true
    local applied = 0
    for bone_index, spec in pairs(overrides) do
        if not is_finite(bone_index) or bone_index < 0 or type(spec) ~= "table" then
            all_ok = false
        else
            local blend = spec.blend
            if spec.rot ~= nil then
                local ok_v, rx, ry, rz = extract_vec3(spec.rot)
                if ok_v and PoseHelpers.set_rotation(ped, bone_index, rx, ry, rz, blend) then
                    applied += 1
                else
                    all_ok = false
                end
            end
            if spec.offset ~= nil then
                local ok_v, ox, oy, oz = extract_vec3(spec.offset)
                if ok_v and PoseHelpers.set_offset(ped, bone_index, ox, oy, oz, blend) then
                    applied += 1
                else
                    all_ok = false
                end
            end
            if spec.scale ~= nil then
                local ok_v, sx, sy, sz = extract_vec3(spec.scale)
                if ok_v and PoseHelpers.set_scale(ped, bone_index, sx, sy, sz, blend) then
                    applied += 1
                else
                    all_ok = false
                end
            end
        end
    end
    return all_ok, applied
end

return PoseHelpers
