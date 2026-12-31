--!strict
-- VISE Shared World Doors Helper Module (`scripts/lib/door_helpers.luau`)
-- Pure-Luau reusable helpers for VI 1.0.2.1 world building, garage, and gate
-- doors (`OBJECT::` door registry, not vehicle doors).
-- Loadable via `local Door = require("door_helpers")`.
--
-- Composes VISE's guarded 1.0.2.1 Swiss-table door natives (`VISE::_DOOR_*`)
-- with the verified `OBJECT::_REQUEST_SET_DOOR_FLAGS` and
-- `OBJECT::_SET_DOOR_OPEN_RATIO` script natives (see
-- `docs/re-deep/world-doors-1.0.2.1.md`).
--
-- Threading Contract:
--   * Pure flag-bit helpers (`is_locked(flags_or_info)`, `is_broken(flags_or_info)`,
--     `is_permanently_locked(flags_or_info)`) make ZERO native calls when given a
--     numeric flags bitmask or a `DoorInfo` table and are safe anywhere.
--   * Native-calling helpers (`available`, `count`, `list`, `get_info`, `get_pos`,
--     `find_nearest`, `is_locked(door_id)`, `is_broken(door_id)`, `unlock`, `lock`,
--     `set_open_ratio`) MUST only be called inside `vise.on_tick`.

local Door = {}

Door.FLAG_LOCKED = 0x00000001
Door.FLAG_BROKEN_MASK = 0x00280000
Door.FLAG_BROKEN_VALUE = 0x00080000
Door.FLAGS_PERMANENTLY_LOCKED = 0x01000001
Door.DEFAULT_DRIVE_MODE = 2

export type DoorInfo = {
    id: string,
    flags: number,
    open_ratio: number,
    target_ratio: number,
    locked: boolean,
    broken: boolean,
    permanently_locked: boolean,
}

export type DoorPos = {
    x: number,
    y: number,
    z: number,
}

local ZERO_DOOR_ID = "0x0000000000000000"

local function is_finite(v: any): boolean
    return type(v) == "number" and v == v and v ~= math.huge and v ~= -math.huge
end

local function is_valid_door_id(id: any): boolean
    if type(id) == "string" then
        if id == "" or id == ZERO_DOOR_ID then
            return false
        end
        local hex = string.match(id, "^0[xX]([0-9A-Fa-f]+)$")
        if hex ~= nil then
            if #hex > 16 then
                return false
            end
            return string.find(hex, "[^0]") ~= nil
        end
        local dec = string.match(id, "^([0-9]+)$")
        if dec ~= nil then
            return string.find(dec, "[^0]") ~= nil
        end
        return false
    elseif type(id) == "number" then
        return is_finite(id) and id > 0 and id < 18446744073709551616 and math.floor(id) == id
    end
    return false
end

local function extract_vec3(pos: any): (boolean, number, number, number)
    if type(pos) ~= "table" then
        return false, 0, 0, 0
    end
    local x = pos.x
    if x == nil then
        x = pos[1]
    end
    local y = pos.y
    if y == nil then
        y = pos[2]
    end
    local z = pos.z
    if z == nil then
        z = pos[3]
    end
    if not is_finite(x) or not is_finite(y) or not is_finite(z) then
        return false, 0, 0, 0
    end
    return true, x :: number, y :: number, z :: number
end

local function has_native(name: string): boolean
    if type(vise) ~= "table" or type(vise.native) ~= "table" then
        return false
    end
    if type(vise.native.available) ~= "function" or not vise.native.available() then
        return false
    end
    if type(vise.native.resolve) == "function" then
        local ok, resolved = pcall(vise.native.resolve, name)
        if not ok or resolved == nil then
            return false
        end
    end
    return true
end

local function clamp_ratio(ratio: number): number
    if ratio < -1.0 then
        return -1.0
    elseif ratio > 1.0 then
        return 1.0
    end
    return ratio
end

local function extract_flags(target: any): number?
    if type(target) == "number" then
        if not is_finite(target) then
            return nil
        end
        return math.floor(target)
    elseif type(target) == "table" then
        local f = target.flags
        if is_finite(f) then
            return math.floor(f :: number)
        end
        return nil
    elseif type(target) == "string" then
        local info = Door.get_info(target)
        if info ~= nil then
            return info.flags
        end
        return nil
    end
    return nil
end

-- Returns true when the host exposes VISE's guarded 1.0.2.1 world door natives.
function Door.available(): boolean
    return has_native("VISE::_DOOR_GET_COUNT")
        and has_native("VISE::_DOOR_SNAPSHOT")
        and has_native("VISE::_DOOR_SNAPSHOT_AT")
        and has_native("VISE::_DOOR_GET_INFO")
        and has_native("VISE::_DOOR_GET_POS")
        and has_native("VISE::_DOOR_FIND_NEAREST")
end

-- Returns the live count of valid world doors in the registry, or 0 when unavailable.
function Door.count(): number
    if not has_native("VISE::_DOOR_GET_COUNT") then
        return 0
    end
    local ok, n = pcall(vise.native.call, "VISE::_DOOR_GET_COUNT", "->i32")
    if ok and type(n) == "number" and n > 0 then
        return math.floor(n)
    end
    return 0
end

-- Captures a thread-local snapshot of live 64-bit door IDs (hex strings "0x...")
-- and returns them as an array. Optional `max_count` caps the returned slice.
function Door.list(max_count: number?): { string }
    local out: { string } = {}
    if not has_native("VISE::_DOOR_SNAPSHOT") or not has_native("VISE::_DOOR_SNAPSHOT_AT") then
        return out
    end
    local ok_snap, count = pcall(vise.native.call, "VISE::_DOOR_SNAPSHOT", "->i32")
    if not ok_snap or type(count) ~= "number" or count <= 0 then
        return out
    end
    local limit = math.floor(count)
    if type(max_count) == "number" and is_finite(max_count) and max_count >= 0 then
        limit = math.min(limit, math.floor(max_count))
    end
    for i = 0, limit - 1 do
        local ok_at, door_id = pcall(vise.native.call, "VISE::_DOOR_SNAPSHOT_AT", "i32->u64", i)
        if ok_at and type(door_id) == "string" and is_valid_door_id(door_id) then
            table.insert(out, door_id)
        end
    end
    return out
end

-- Reads live flags, current open ratio, and target ratio for `door_id`.
-- Returns nil when `door_id` is invalid, missing, or door natives are unavailable.
function Door.get_info(door_id: string | number): DoorInfo?
    if not is_valid_door_id(door_id) or not has_native("VISE::_DOOR_GET_INFO") then
        return nil
    end
    local ok, found, flags, open_ratio, target_ratio =
        pcall(vise.native.call, "VISE::_DOOR_GET_INFO", "u64->b,u32,f32,f32", door_id)
    if not ok or found ~= true or type(flags) ~= "number" then
        return nil
    end
    local safe_flags = math.floor(flags)
    local safe_open = if is_finite(open_ratio) then (open_ratio :: number) else 0.0
    local safe_target = if is_finite(target_ratio) then (target_ratio :: number) else 0.0
    return {
        id = tostring(door_id),
        flags = safe_flags,
        open_ratio = safe_open,
        target_ratio = safe_target,
        locked = bit32.band(safe_flags, Door.FLAG_LOCKED) ~= 0,
        broken = bit32.band(safe_flags, Door.FLAG_BROKEN_MASK) == Door.FLAG_BROKEN_VALUE,
        permanently_locked = safe_flags == Door.FLAGS_PERMANENTLY_LOCKED,
    }
end

-- Resolves the world position of a streamed-in door via `g_ObjectPool`.
-- Returns nil if the door is unstreamed (`+0x2C == 0x1FFFF`), unknown, or unavailable.
function Door.get_pos(door_id: string | number): DoorPos?
    if not is_valid_door_id(door_id) or not has_native("VISE::_DOOR_GET_POS") then
        return nil
    end
    local ok, found, x, y, z =
        pcall(vise.native.call, "VISE::_DOOR_GET_POS", "u64->b,v3", door_id)
    if not ok or found ~= true or not is_finite(x) or not is_finite(y) or not is_finite(z) then
        return nil
    end
    return {
        x = x :: number,
        y = y :: number,
        z = z :: number,
    }
end

-- Finds the closest streamed door within `radius` meters of `pos`.
-- Accepts either `find_nearest(pos_table, radius?)` or `find_nearest(x, y, z, radius?)`.
-- Returns the 64-bit hex door ID string, or nil when none is in range.
function Door.find_nearest(pos_or_x: any, radius_or_y: number?, z_arg: number?, radius_arg: number?): string?
    if not has_native("VISE::_DOOR_FIND_NEAREST") then
        return nil
    end
    local x: number = 0
    local y: number = 0
    local z: number = 0
    local max_r: number = 50.0
    if type(pos_or_x) == "number" then
        if not is_finite(pos_or_x) or not is_finite(radius_or_y) or not is_finite(z_arg) then
            return nil
        end
        x = pos_or_x
        y = radius_or_y :: number
        z = z_arg :: number
        if radius_arg ~= nil then
            if not is_finite(radius_arg) then
                return nil
            end
            max_r = radius_arg
        end
    else
        local ok_pos, px, py, pz = extract_vec3(pos_or_x)
        if not ok_pos then
            return nil
        end
        x, y, z = px, py, pz
        if radius_or_y ~= nil then
            if not is_finite(radius_or_y) then
                return nil
            end
            max_r = radius_or_y
        end
    end
    if max_r <= 0.0 then
        return nil
    end
    local ok, door_id = pcall(
        vise.native.call,
        "VISE::_DOOR_FIND_NEAREST",
        "f32,f32,f32,f32->u64",
        x,
        y,
        z,
        max_r
    )
    if ok and type(door_id) == "string" and is_valid_door_id(door_id) then
        return door_id
    end
    return nil
end

-- Returns true iff bit 0 (locked) is set in a door's flags, DoorInfo, or door ID.
function Door.is_locked(target: any): boolean
    local flags = extract_flags(target)
    if flags == nil then
        return false
    end
    return bit32.band(flags, Door.FLAG_LOCKED) ~= 0
end

-- Returns true iff `(flags & 0x280000) == 0x80000` (`_IS_BROKEN_DOOR` predicate).
function Door.is_broken(target: any): boolean
    local flags = extract_flags(target)
    if flags == nil then
        return false
    end
    return bit32.band(flags, Door.FLAG_BROKEN_MASK) == Door.FLAG_BROKEN_VALUE
end

-- Returns true iff a door has hard-locked flags `0x01000001` (refuses unlock/open).
function Door.is_permanently_locked(target: any): boolean
    local flags = extract_flags(target)
    if flags == nil then
        return false
    end
    return flags == Door.FLAGS_PERMANENTLY_LOCKED
end

-- Requests unlocking a world door via `OBJECT::_REQUEST_SET_DOOR_FLAGS(id, true, 1, 0, 0)`.
-- Refuses hard-locked `0x01000001` doors when live flags are available.
function Door.unlock(door_id: string | number): boolean
    if not is_valid_door_id(door_id) then
        return false
    end
    if not has_native("OBJECT::_REQUEST_SET_DOOR_FLAGS") then
        return false
    end
    local info = Door.get_info(door_id)
    if info ~= nil and info.permanently_locked then
        return false
    end
    local ok = pcall(
        vise.native.call,
        "OBJECT::_REQUEST_SET_DOOR_FLAGS",
        "u64,b,i32,i32,i32->",
        door_id,
        true,
        1,
        0,
        0
    )
    return ok
end

-- Requests locking a world door via `OBJECT::_REQUEST_SET_DOOR_FLAGS(id, true, mask, 1, 0)`.
-- `mask` defaults to 1 (pass `0x200001` to mirror heist scripts' extended lock mask).
function Door.lock(door_id: string | number, mask: number?): boolean
    if not is_valid_door_id(door_id) then
        return false
    end
    if not has_native("OBJECT::_REQUEST_SET_DOOR_FLAGS") then
        return false
    end
    local req_mask = 1
    if mask ~= nil then
        if not is_finite(mask) or mask <= 0 then
            return false
        end
        req_mask = math.floor(mask)
    end
    local ok = pcall(
        vise.native.call,
        "OBJECT::_REQUEST_SET_DOOR_FLAGS",
        "u64,b,i32,i32,i32->",
        door_id,
        true,
        req_mask,
        1,
        0
    )
    return ok
end

-- Drives a world door's target open ratio via `OBJECT::_SET_DOOR_OPEN_RATIO`.
-- Clamps `ratio` to [-1.0, 1.0]; defaults to `force = false`, `mode = 2`.
function Door.set_open_ratio(
    door_id: string | number,
    ratio: number,
    force: boolean?,
    mode: number?
): boolean
    if not is_valid_door_id(door_id) or not is_finite(ratio) then
        return false
    end
    if not has_native("OBJECT::_SET_DOOR_OPEN_RATIO") then
        return false
    end
    local drive_mode = Door.DEFAULT_DRIVE_MODE
    if mode ~= nil then
        if not is_finite(mode) then
            return false
        end
        drive_mode = math.floor(mode)
    end
    local clamped = clamp_ratio(ratio)
    local ok = pcall(
        vise.native.call,
        "OBJECT::_SET_DOOR_OPEN_RATIO",
        "u64,f32,b,i32->",
        door_id,
        clamped,
        force == true,
        drive_mode
    )
    return ok
end

return Door
