-- VISE Shared Vehicle Helper Module (`scripts/lib/vehicle_helpers.luau`)
-- Pure-Luau reusable vehicle telemetry and control helpers for VI 1.0.2.1 (VISE C ABI 1.1).
-- Loadable via `local Vehicle = require("vehicle_helpers")`.
--
-- Threading Contract:
--   * Pure conversion and formatting helpers (`mps_to_kmh`, `mps_to_mph`, `kmh_to_mps`,
--     `mph_to_mps`, `kmh_to_mph`, `mph_to_kmh`, `format_speed`, `format_speed_from_kmh`,
--     `heading_cardinal`, `format_heading`, `format_telemetry`) make ZERO native calls
--     and are safe anywhere (init, tick, or `vise.ui.*` render callbacks).
--   * Native-calling helpers (`current_vehicle`, `is_valid_vehicle`, `get_speed_*`,
--     `set_forward_speed`, `apply_boost`, `is_engine_running`, `is_on_all_wheels`,
--     `get_health`, `get_heading_*`, `clean`, `repair`, `flip_upright`) MUST only be
--     called inside `vise.on_tick`.

local VehicleHelpers = {}

VehicleHelpers.MPS_TO_KMH = 3.6
VehicleHelpers.MPS_TO_MPH = 2.23693629
VehicleHelpers.KMH_TO_MPH = 0.62137119
VehicleHelpers.DEFAULT_MAX_SPEED_MPS = 95.0 -- ~342 km/h (~212 mph)
VehicleHelpers.MIN_FORWARD_SPEED_MPS = -30.0
VehicleHelpers.MAX_FORWARD_SPEED_MPS = 150.0

export type VehicleHealth = {
    ok: boolean,
    engine: number,
    body: number,
    petrol: number,
    dirt: number,
    engine_pct: number,
    body_pct: number,
}

export type VehicleParamInfo = {
    hash: number,
    tag: number,
}

export type VehicleHandlingFieldInfo = {
    hash: number,
    name: string,
}

export type StandoutVehicleVariant = {
    model: string,
    display: string,
    category: string,
    preset_hash: number,
    spec: string,
}

-- Parameter value tags returned by VISE::_GET_VEHICLE_PARAM_AT (#452).
VehicleHelpers.PartParamTag = {
    UNKNOWN = 0,
    BOOL = 1,
    F32 = 2,
    U32 = 3,
    I32 = 4,
}

-- Verified VI 1.0.2.1 standout vehicle variants (model + 32-bit factory preset hash, #454).
VehicleHelpers.STANDOUT_VARIANTS = {
    { model = "coquette4", display = "Invetero Coquette D10 (Wrapped 1)", category = "veh_cat_sports", preset_hash = 0x5D4BA9DE, spec = "coquette4:0x5D4BA9DE" },
    { model = "coquette4", display = "Invetero Coquette D10 (Wrapped 2)", category = "veh_cat_sports", preset_hash = 0x2ADF61F5, spec = "coquette4:0x2ADF61F5" },
    { model = "tempesta", display = "Pegassi Tempesta (Wrapped 1)", category = "veh_cat_super", preset_hash = 0x015C91B5, spec = "tempesta:0x015C91B5" },
    { model = "tempesta", display = "Pegassi Tempesta (Wrapped 2)", category = "veh_cat_super", preset_hash = 0x62E1CF09, spec = "tempesta:0x62E1CF09" },
    { model = "tempesta", display = "Pegassi Tempesta (Black)", category = "veh_cat_super", preset_hash = 0x691E2C3B, spec = "tempesta:0x691E2C3B" },
    { model = "stockade", display = "Gruppe Sechs Stockade", category = "veh_cat_commercial", preset_hash = 0x526BC3A0, spec = "stockade:0x526BC3A0" },
    { model = "scorcher", display = "Del Perro Scorcher (Version 2)", category = "veh_cat_bicycles", preset_hash = 0x07A85E2C, spec = "scorcher:0x07A85E2C" },
    { model = "apc", display = "Police APC", category = "veh_cat_emergency", preset_hash = 0xC1445B20, spec = "apc:0xC1445B20" },
    { model = "buffalo6", display = "Police Buffalo 1", category = "veh_cat_emergency", preset_hash = 0x845C4327, spec = "buffalo6:0x845C4327" },
    { model = "coquette4", display = "Police Coquette", category = "veh_cat_emergency", preset_hash = 0x5E3E0034, spec = "coquette4:0x5E3E0034" },
    { model = "gauntlet4", display = "Police Gauntlet 1", category = "veh_cat_emergency", preset_hash = 0x087D0BC4, spec = "gauntlet4:0x087D0BC4" },
    { model = "polmav", display = "Police Maverick 1", category = "veh_cat_emergency", preset_hash = 0xEEC56AEB, spec = "polmav:0xEEC56AEB" },
    { model = "riot", display = "Police Riot 1", category = "veh_cat_emergency", preset_hash = 0x0948AC66, spec = "riot:0x0948AC66" },
    { model = "stanierg2", display = "Police Stanier G2 1", category = "veh_cat_emergency", preset_hash = 0x8BDE041C, spec = "stanierg2:0x8BDE041C" },
    { model = "tempesta", display = "Police Tempesta", category = "veh_cat_emergency", preset_hash = 0xAA5C6802, spec = "tempesta:0xAA5C6802" },
    { model = "patriot3", display = "Military Patriot 1", category = "veh_cat_military", preset_hash = 0x17F1455E, spec = "patriot3:0x17F1455E" },
    { model = "minivan", display = "Sojourn Taxi", category = "veh_cat_service", preset_hash = 0x1E3584FF, spec = "minivan:0x1E3584FF" },
    { model = "stanierg2", display = "Stanier G2 Taxi 1", category = "veh_cat_service", preset_hash = 0x56C55834, spec = "stanierg2:0x56C55834" },
    { model = "verus", display = "Lifeguard Verus", category = "veh_cat_service", preset_hash = 0xD7248959, spec = "verus:0xD7248959" },
} :: { StandoutVehicleVariant }

local CARDINALS: { string } = { "N", "NE", "E", "SE", "S", "SW", "W", "NW" }
local RAD_TO_DEG = 180.0 / math.pi

local function clamp(v: number, lo: number, hi: number): number
    if v ~= v or v < lo then
        return lo
    end
    if v > hi then
        return hi
    end
    return v
end

-- ---------------------------------------------------------------------------
-- 1. Pure-Luau unit conversion & telemetry formatting (safe on render thread)
-- ---------------------------------------------------------------------------

function VehicleHelpers.mps_to_kmh(mps: number): number
    return mps * VehicleHelpers.MPS_TO_KMH
end

function VehicleHelpers.mps_to_mph(mps: number): number
    return mps * VehicleHelpers.MPS_TO_MPH
end

function VehicleHelpers.kmh_to_mps(kmh: number): number
    return kmh / VehicleHelpers.MPS_TO_KMH
end

function VehicleHelpers.mph_to_mps(mph: number): number
    return mph / VehicleHelpers.MPS_TO_MPH
end

function VehicleHelpers.kmh_to_mph(kmh: number): number
    return kmh * VehicleHelpers.KMH_TO_MPH
end

function VehicleHelpers.mph_to_kmh(mph: number): number
    return mph / VehicleHelpers.KMH_TO_MPH
end

-- Normalizes a VI radian heading into display degrees in [0, 360).
function VehicleHelpers.rad_to_heading_deg(heading_rad: number): number
    local deg = (heading_rad * RAD_TO_DEG) % 360.0
    if deg < 0.0 then
        deg += 360.0
    end
    return deg
end

-- Returns an 8-point compass cardinal ("N", "NE", ..., "NW") for a radian heading.
function VehicleHelpers.heading_cardinal(heading_rad: number): string
    local deg = VehicleHelpers.rad_to_heading_deg(heading_rad)
    local idx = (math.floor((deg + 22.5) / 45.0) % 8) + 1
    return CARDINALS[idx] or "N"
end

-- Formats a speed in m/s into a human-readable KM/H or MPH string.
function VehicleHelpers.format_speed(speed_mps: number, use_mph: boolean?, decimals: number?): string
    local d = clamp(math.floor(decimals or 1), 0, 3)
    local mag = math.max(0.0, speed_mps)
    local val = if use_mph then VehicleHelpers.mps_to_mph(mag) else VehicleHelpers.mps_to_kmh(mag)
    local unit = if use_mph then "MPH" else "KM/H"
    return string.format("%." .. tostring(d) .. "f %s", val, unit)
end

-- Formats a speed already in km/h into a human-readable KM/H or MPH string.
function VehicleHelpers.format_speed_from_kmh(kmh: number, use_mph: boolean?, decimals: number?): string
    return VehicleHelpers.format_speed(VehicleHelpers.kmh_to_mps(kmh), use_mph, decimals)
end

-- Formats a VI radian heading into degrees + 8-point compass cardinal (e.g. "045 deg NE").
-- A heading that is not a finite number (NaN, infinite) gives "--- deg".
function VehicleHelpers.format_heading(heading_rad: number): string
    local deg = VehicleHelpers.rad_to_heading_deg(heading_rad)
    if deg ~= deg then
        return "--- deg"
    end
    local rounded = math.floor(deg + 0.5) % 360
    return string.format("%03d deg %s", rounded, VehicleHelpers.heading_cardinal(heading_rad))
end

-- Formats combined speed + heading telemetry string (e.g. "124.5 KM/H | 045 deg NE").
function VehicleHelpers.format_telemetry(speed_mps: number, heading_rad: number, use_mph: boolean?): string
    return VehicleHelpers.format_speed(speed_mps, use_mph, 1) .. " | " .. VehicleHelpers.format_heading(heading_rad)
end

-- ---------------------------------------------------------------------------
-- 2. Verified VI 1.0.2.1 native wrappers (call ONLY inside vise.on_tick)
-- ---------------------------------------------------------------------------

-- Returns true if `veh` is a valid 16-byte handle belonging to an existing vehicle entity.
function VehicleHelpers.is_valid_vehicle(veh: any): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local ok_ex, exists = pcall(vise.native.call, "ENTITY::DOES_ENTITY_EXIST", "h->b", veh)
    if not ok_ex or exists ~= true then
        return false
    end
    local ok_veh, is_veh = pcall(vise.native.call, "ENTITY::IS_ENTITY_A_VEHICLE", "h->b", veh)
    return ok_veh and is_veh == true
end

-- Safely returns the player's (or given ped's) active vehicle 16-byte handle, or nil.
function VehicleHelpers.current_vehicle(ped: string?): string?
    if not vise.native.available() then
        return nil
    end
    local target_ped = ped
    if target_ped == nil then
        local ok_p, p = pcall(vise.native.call, "PLAYER::PLAYER_PED_ID", "->h")
        if not ok_p or not vise.native.handle_valid(p) then
            return nil
        end
        target_ped = p
    elseif not vise.native.handle_valid(target_ped) then
        return nil
    end

    local ok_v, veh = pcall(vise.native.call, "PED::GET_VEHICLE_PED_IS_USING", "h,b->h", target_ped, false)
    if not ok_v or not vise.native.handle_valid(veh) then
        return nil
    end
    local ok_ex, exists = pcall(vise.native.call, "ENTITY::DOES_ENTITY_EXIST", "h->b", veh)
    if not ok_ex or exists ~= true then
        return nil
    end
    return veh
end

-- Reads entity speed in m/s -> (ok, speed_mps).
function VehicleHelpers.get_speed_mps(veh: string): (boolean, number)
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false, 0.0
    end
    local ok, speed_mps = pcall(vise.native.call, "ENTITY::GET_ENTITY_SPEED", "h->f32", veh)
    if not ok or type(speed_mps) ~= "number" then
        return false, 0.0
    end
    return true, math.max(0.0, speed_mps)
end

-- Reads entity speed in km/h -> (ok, speed_kmh).
function VehicleHelpers.get_speed_kmh(veh: string): (boolean, number)
    local ok, mps = VehicleHelpers.get_speed_mps(veh)
    if not ok then
        return false, 0.0
    end
    return true, VehicleHelpers.mps_to_kmh(mps)
end

-- Reads entity speed in mph -> (ok, speed_mph).
function VehicleHelpers.get_speed_mph(veh: string): (boolean, number)
    local ok, mps = VehicleHelpers.get_speed_mps(veh)
    if not ok then
        return false, 0.0
    end
    return true, VehicleHelpers.mps_to_mph(mps)
end

-- Reads entity heading in RADIANS (VI 1.0.2.1 ABI) -> (ok, heading_rad).
function VehicleHelpers.get_heading_rad(veh: string): (boolean, number)
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false, 0.0
    end
    local ok, heading = pcall(vise.native.call, "ENTITY::GET_ENTITY_HEADING", "h->f32", veh)
    if not ok or type(heading) ~= "number" then
        return false, 0.0
    end
    return true, heading
end

-- Reads entity heading converted to display degrees in [0, 360) -> (ok, heading_deg).
function VehicleHelpers.get_heading_deg(veh: string): (boolean, number)
    local ok, rad = VehicleHelpers.get_heading_rad(veh)
    if not ok then
        return false, 0.0
    end
    return true, VehicleHelpers.rad_to_heading_deg(rad)
end

-- Returns true if the vehicle's engine is currently running.
function VehicleHelpers.is_engine_running(veh: string): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local ok, running = pcall(vise.native.call, "VEHICLE::GET_IS_VEHICLE_ENGINE_RUNNING", "h->b", veh)
    return ok and running == true
end

-- Returns true if all wheels of the vehicle are currently in contact with the ground.
function VehicleHelpers.is_on_all_wheels(veh: string): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local ok, wheels = pcall(vise.native.call, "VEHICLE::IS_VEHICLE_ON_ALL_WHEELS", "h->b", veh)
    return ok and wheels == true
end

-- Applies forward speed safely using the exact 4-cell 1.0.2.1 ABI (`h,f32,b->`).
function VehicleHelpers.set_forward_speed(veh: string, speed_mps: number, set_flag: boolean?): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local safe_mps = clamp(speed_mps, VehicleHelpers.MIN_FORWARD_SPEED_MPS, VehicleHelpers.MAX_FORWARD_SPEED_MPS)
    local ok = pcall(
        vise.native.call,
        "VEHICLE::SET_VEHICLE_FORWARD_SPEED",
        "h,f32,b->",
        veh,
        safe_mps,
        set_flag == true
    )
    return ok
end

-- Applies a safe forward speed boost (+delta_mps, capped at max_mps) -> (ok, applied_mps).
function VehicleHelpers.apply_boost(
    veh: string,
    delta_mps: number,
    max_mps: number?,
    require_wheels: boolean?
): (boolean, number)
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false, 0.0
    end
    if require_wheels ~= false and not VehicleHelpers.is_on_all_wheels(veh) then
        return false, 0.0
    end
    local ok_spd, current_mps = VehicleHelpers.get_speed_mps(veh)
    if not ok_spd then
        return false, 0.0
    end
    local cap = clamp(max_mps or VehicleHelpers.DEFAULT_MAX_SPEED_MPS, 1.0, VehicleHelpers.MAX_FORWARD_SPEED_MPS)
    local next_mps = clamp(current_mps + delta_mps, 0.0, cap)
    local ok = VehicleHelpers.set_forward_speed(veh, next_mps, false)
    return ok, next_mps
end

-- Reads normalized [0.0..1.0] VI 1.0.2.1 vehicle health and dirt metrics.
function VehicleHelpers.get_health(veh: string): VehicleHealth
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return {
            ok = false,
            engine = 0.0,
            body = 0.0,
            petrol = 0.0,
            dirt = 0.0,
            engine_pct = 0.0,
            body_pct = 0.0,
        }
    end
    local ok_e, eng = pcall(vise.native.call, "VEHICLE::GET_VEHICLE_ENGINE_HEALTH", "h->f32", veh)
    local ok_b, body = pcall(vise.native.call, "VEHICLE::GET_VEHICLE_BODY_HEALTH", "h->f32", veh)
    local ok_p, petrol = pcall(vise.native.call, "VEHICLE::GET_VEHICLE_PETROL_TANK_HEALTH", "h->f32", veh)
    local ok_d, dirt = pcall(vise.native.call, "VEHICLE::GET_VEHICLE_DIRT_LEVEL", "h->f32", veh)

    local e_val = if ok_e and type(eng) == "number" then eng else 1.0
    local b_val = if ok_b and type(body) == "number" then body else 1.0
    local p_val = if ok_p and type(petrol) == "number" then petrol else 1.0
    local d_val = if ok_d and type(dirt) == "number" then dirt else 0.0

    return {
        ok = ok_e or ok_b,
        engine = e_val,
        body = b_val,
        petrol = p_val,
        dirt = d_val,
        engine_pct = clamp(e_val * 100.0, 0.0, 100.0),
        body_pct = clamp(b_val * 100.0, 0.0, 100.0),
    }
end

-- Washes dirt off the vehicle (sets dirt level to 0.0).
function VehicleHelpers.clean(veh: string): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local ok = pcall(vise.native.call, "VEHICLE::SET_VEHICLE_DIRT_LEVEL", "h,f32->", veh, 0.0)
    return ok
end

-- Performs a full repair (and optional wash + engine restart) using 1.0.2.1 normalized health [0.0..1.0].
function VehicleHelpers.repair(veh: string, clean_dirt: boolean?, restart_engine: boolean?): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local ok_fix = pcall(vise.native.call, "VEHICLE::SET_VEHICLE_FIXED", "h->", veh)
    pcall(vise.native.call, "VEHICLE::SET_VEHICLE_ENGINE_HEALTH", "h,f32->", veh, 1.0)
    pcall(vise.native.call, "VEHICLE::SET_VEHICLE_BODY_HEALTH", "h,f32->", veh, 1.0)
    pcall(vise.native.call, "VEHICLE::SET_VEHICLE_PETROL_TANK_HEALTH", "h,f32->", veh, 1.0)
    if clean_dirt ~= false then
        pcall(vise.native.call, "VEHICLE::SET_VEHICLE_DIRT_LEVEL", "h,f32->", veh, 0.0)
    end
    if restart_engine ~= false then
        pcall(vise.native.call, "VEHICLE::SET_VEHICLE_ENGINE_ON", "h,b,b,b->", veh, true, true, false)
    end
    return ok_fix
end

-- Flips a vehicle upright onto the ground using the exact 5-cell 1.0.2.1 ABI (`h,b,i32,b->b`).
function VehicleHelpers.flip_upright(veh: string): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local ok, placed = pcall(
        vise.native.call,
        "VEHICLE::SET_VEHICLE_ON_GROUND_PROPERLY",
        "h,b,i32,b->b",
        veh,
        true,
        0,
        true
    )
    return ok and placed == true
end

-- ---------------------------------------------------------------------------
-- 3. Typed Vehicle Part Parameters & Introspection (VI 1.0.2.1, #452)
-- ---------------------------------------------------------------------------

local function resolve_u32_key(key: number | string): number?
    if type(key) == "number" then
        if key ~= key or key < 0 or key > 0xFFFFFFFF then
            return nil
        end
        return math.floor(key)
    end
    if type(key) == "string" and #key > 0 then
        local hex = string.match(key, "^0[xX]([0-9a-fA-F]+)$")
        if hex and #hex <= 8 then
            local parsed = tonumber(hex, 16)
            if parsed and parsed > 0 then
                return parsed
            end
            return nil
        end
        if type(vise) == "table" and type(vise.joaat) == "function" then
            return vise.joaat(key)
        end
    end
    return nil
end

-- Returns true if VISE's typed vehicle part parameter natives (#452) are available.
function VehicleHelpers.part_params_available(): boolean
    if not vise.native.available() then
        return false
    end
    local ok, resolved = pcall(vise.native.resolve, "VISE::_GET_VEHICLE_PART_COUNT")
    return ok and resolved ~= nil
end

-- Reads a float (f32) part parameter on `veh` -> (ok, value).
function VehicleHelpers.get_part_param_f32(
    veh: string,
    part_id: number | string,
    param: number | string
): (boolean, number)
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false, 0.0
    end
    local pid = resolve_u32_key(part_id)
    local phash = resolve_u32_key(param)
    if not pid or not phash then
        return false, 0.0
    end
    local ok, found, val = pcall(
        vise.native.call,
        "VISE::_GET_VEHICLE_PART_PARAM_F32",
        "h,u32,u32->b,f32",
        veh,
        pid,
        phash
    )
    if not ok or found ~= true or type(val) ~= "number" then
        return false, 0.0
    end
    return true, val
end

-- Writes a float (f32) part parameter on `veh` -> ok.
function VehicleHelpers.set_part_param_f32(
    veh: string,
    part_id: number | string,
    param: number | string,
    value: number
): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) or type(value) ~= "number" or value ~= value then
        return false
    end
    local pid = resolve_u32_key(part_id)
    local phash = resolve_u32_key(param)
    if not pid or not phash then
        return false
    end
    local ok, applied = pcall(
        vise.native.call,
        "VISE::_SET_VEHICLE_PART_PARAM_F32",
        "h,u32,u32,f32->b",
        veh,
        pid,
        phash,
        value
    )
    return ok and applied == true
end

-- Reads an integer (i32) part parameter on `veh` -> (ok, value).
function VehicleHelpers.get_part_param_i32(
    veh: string,
    part_id: number | string,
    param: number | string
): (boolean, number)
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false, 0
    end
    local pid = resolve_u32_key(part_id)
    local phash = resolve_u32_key(param)
    if not pid or not phash then
        return false, 0
    end
    local ok, found, val = pcall(
        vise.native.call,
        "VISE::_GET_VEHICLE_PART_PARAM_I32",
        "h,u32,u32->b,i32",
        veh,
        pid,
        phash
    )
    if not ok or found ~= true or type(val) ~= "number" then
        return false, 0
    end
    return true, val
end

-- Writes an integer (i32) part parameter on `veh` -> ok.
function VehicleHelpers.set_part_param_i32(
    veh: string,
    part_id: number | string,
    param: number | string,
    value: number
): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) or type(value) ~= "number" or value ~= value then
        return false
    end
    local pid = resolve_u32_key(part_id)
    local phash = resolve_u32_key(param)
    if not pid or not phash then
        return false
    end
    local ok, applied = pcall(
        vise.native.call,
        "VISE::_SET_VEHICLE_PART_PARAM_I32",
        "h,u32,u32,i32->b",
        veh,
        pid,
        phash,
        math.floor(value)
    )
    return ok and applied == true
end

-- Reads a boolean part parameter on `veh` -> (ok, value).
function VehicleHelpers.get_part_param_bool(
    veh: string,
    part_id: number | string,
    param: number | string
): (boolean, boolean)
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false, false
    end
    local pid = resolve_u32_key(part_id)
    local phash = resolve_u32_key(param)
    if not pid or not phash then
        return false, false
    end
    local ok, found, val = pcall(
        vise.native.call,
        "VISE::_GET_VEHICLE_PART_PARAM_BOOL",
        "h,u32,u32->b,b",
        veh,
        pid,
        phash
    )
    if not ok or found ~= true or type(val) ~= "boolean" then
        return false, false
    end
    return true, val
end

-- Writes a boolean part parameter on `veh` -> ok.
function VehicleHelpers.set_part_param_bool(
    veh: string,
    part_id: number | string,
    param: number | string,
    value: boolean
): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local pid = resolve_u32_key(part_id)
    local phash = resolve_u32_key(param)
    if not pid or not phash then
        return false
    end
    local ok, applied = pcall(
        vise.native.call,
        "VISE::_SET_VEHICLE_PART_PARAM_BOOL",
        "h,u32,u32,b->b",
        veh,
        pid,
        phash,
        value == true
    )
    return ok and applied == true
end

-- Resets a vehicle part parameter back to its archetype default -> ok.
function VehicleHelpers.reset_part_param(
    veh: string,
    part_id: number | string,
    param: number | string
): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local pid = resolve_u32_key(part_id)
    local phash = resolve_u32_key(param)
    if not pid or not phash then
        return false
    end
    local ok, applied = pcall(
        vise.native.call,
        "VISE::_RESET_VEHICLE_PART_PARAM",
        "h,u32,u32->b",
        veh,
        pid,
        phash
    )
    return ok and applied == true
end

-- Returns the number of archetype parts on `veh` (0 on error/offline).
function VehicleHelpers.get_part_count(veh: string): number
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return 0
    end
    local ok, count = pcall(vise.native.call, "VISE::_GET_VEHICLE_PART_COUNT", "h->i32", veh)
    if not ok or type(count) ~= "number" or count < 0 then
        return 0
    end
    return math.floor(count)
end

-- Returns the 32-bit part ID hash at 0-based `index` on `veh` (0 on error/out-of-range).
function VehicleHelpers.get_part_id_at(veh: string, index: number): number
    if not vise.native.available() or not vise.native.handle_valid(veh) or type(index) ~= "number" or index < 0 then
        return 0
    end
    local ok, part_id = pcall(vise.native.call, "VISE::_GET_VEHICLE_PART_ID_AT", "h,i32->u32", veh, math.floor(index))
    if not ok or type(part_id) ~= "number" then
        return 0
    end
    return part_id
end

-- Enumerates all non-zero 32-bit part ID hashes on `veh`.
function VehicleHelpers.list_part_ids(veh: string): { number }
    local out: { number } = {}
    local count = VehicleHelpers.get_part_count(veh)
    for i = 0, count - 1 do
        local pid = VehicleHelpers.get_part_id_at(veh, i)
        if pid ~= 0 then
            table.insert(out, pid)
        end
    end
    return out
end

-- Returns the total number of registered runtime vehicle parameters in the title map.
function VehicleHelpers.get_param_count(): number
    if not vise.native.available() then
        return 0
    end
    local ok, count = pcall(vise.native.call, "VISE::_GET_VEHICLE_PARAM_COUNT", "->i32")
    if not ok or type(count) ~= "number" or count < 0 then
        return 0
    end
    return math.floor(count)
end

-- Returns `(param_hash_u32, tag_i32)` at 0-based `index` in the runtime parameter map.
function VehicleHelpers.get_param_at(index: number): (number, number)
    if not vise.native.available() or type(index) ~= "number" or index < 0 then
        return 0, VehicleHelpers.PartParamTag.UNKNOWN
    end
    local ok, param_hash, tag = pcall(vise.native.call, "VISE::_GET_VEHICLE_PARAM_AT", "i32->u32,i32", math.floor(index))
    if not ok or type(param_hash) ~= "number" or type(tag) ~= "number" then
        return 0, VehicleHelpers.PartParamTag.UNKNOWN
    end
    return param_hash, tag
end

-- Enumerates registered runtime vehicle parameters as `{ { hash = u32, tag = i32 }, ... }`.
function VehicleHelpers.list_params(max_entries: number?): { VehicleParamInfo }
    local out: { VehicleParamInfo } = {}
    local count = VehicleHelpers.get_param_count()
    local limit = if type(max_entries) == "number" and max_entries > 0
        then math.min(count, math.floor(max_entries))
        else count
    for i = 0, limit - 1 do
        local h, tag = VehicleHelpers.get_param_at(i)
        if h ~= 0 then
            table.insert(out, { hash = h, tag = tag })
        end
    end
    return out
end

-- ---------------------------------------------------------------------------
-- 4. Standout Variants & `model:preset` Helpers (VI 1.0.2.1, #454)
-- ---------------------------------------------------------------------------

local function trim_ascii(s: string): string
    return (string.gsub(s, "^%s*(.-)%s*$", "%1"))
end

-- Parses a `"model"`, `"model:0xPreset32"`, or `"model 0xPreset32"` spawn spec (pure Luau).
-- Returns `(ok, model_or_hash64, preset_hash_u32_or_nil)`.
function VehicleHelpers.parse_model_preset(spec: string): (boolean, string, number?)
    if type(spec) ~= "string" then
        return false, "", nil
    end
    local trimmed = trim_ascii(spec)
    if #trimmed == 0 then
        return false, "", nil
    end
    local model_part, preset_part = string.match(trimmed, "^([^:%s]+)%s*:%s*(.+)$")
    if not model_part then
        model_part, preset_part = string.match(trimmed, "^([^%s]+)%s+(.+)$")
    end
    if not model_part then
        return true, string.lower(trimmed), nil
    end
    local hex = string.match(trim_ascii(preset_part), "^0[xX]([0-9a-fA-F]+)$")
    if not hex or #hex == 0 or #hex > 8 then
        return false, "", nil
    end
    local preset = tonumber(hex, 16)
    if not preset or preset == 0 then
        return false, "", nil
    end
    return true, string.lower(trim_ascii(model_part)), preset
end

-- Formats a `"model:0xXXXXXXXX"` spec (or plain `"model"` when `preset_hash` is nil/0).
function VehicleHelpers.format_model_preset(model: string, preset_hash: number?): string
    local clean_model = string.lower(trim_ascii(model))
    if type(preset_hash) == "number" and preset_hash > 0 and preset_hash <= 0xFFFFFFFF then
        return string.format("%s:0x%08X", clean_model, math.floor(preset_hash))
    end
    return clean_model
end

-- Looks up a curated standout variant by `(model, preset_hash)`, by `preset_hash` alone,
-- or by `"model:0xPreset32"` spec string (pure Luau).
function VehicleHelpers.find_standout_variant(
    model_or_preset: string | number,
    preset_hash: number?
): StandoutVehicleVariant?
    local target_model: string? = nil
    local target_preset: number? = preset_hash
    if type(model_or_preset) == "number" then
        target_preset = math.floor(model_or_preset)
    elseif type(model_or_preset) == "string" then
        if target_preset == nil then
            local ok, parsed_model, parsed_preset = VehicleHelpers.parse_model_preset(model_or_preset)
            if ok and parsed_preset ~= nil then
                target_model = parsed_model
                target_preset = parsed_preset
            else
                target_model = string.lower(trim_ascii(model_or_preset))
            end
        else
            target_model = string.lower(trim_ascii(model_or_preset))
        end
    end
    if target_preset == nil or target_preset == 0 then
        return nil
    end
    for _, v in ipairs(VehicleHelpers.STANDOUT_VARIANTS) do
        if v.preset_hash == target_preset and (target_model == nil or v.model == target_model) then
            return v
        end
    end
    return nil
end

-- Body-piece allowlists for kits that omit chassis pieces on swap (matches vise-menu apply_vehicle_kit).
local STOCKADE_BODY_PARTS = {
    0xD4F4F125, 0x88201601, 0xF4E59FE4, 0x44FD5428, 0x41158B4C,
    0x720D918D, 0xF53E76AD, 0xBE101AAD, 0xE2FFD230, 0x004DED54, 0x7633AF9D,
}
local TEMPESTA_BLACK_BODY_PARTS = { 0x5CB36189, 0xF4594156 }

-- Applies a 32-bit factory preset hash to `veh` via VEHICLE::_APPLY_VEHICLE_PRESET_BY_HASH
-- (call inside vise.on_tick), preserving required chassis pieces for Stockade / Tempesta Black kits.
function VehicleHelpers.apply_preset(veh: string, preset_hash: number | string): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local preset = resolve_u32_key(preset_hash)
    if not preset or preset == 0 then
        return false
    end

    local parts_to_keep: { number }? = nil
    local is_stockade = (preset == 0x526BC3A0 or preset == 0x6459677B)
    if is_stockade then
        parts_to_keep = STOCKADE_BODY_PARTS
    elseif preset == 0x691E2C3B then
        parts_to_keep = TEMPESTA_BLACK_BODY_PARTS
    end

    local installed_before: { number } = {}
    if parts_to_keep ~= nil then
        for _, part in ipairs(parts_to_keep) do
            local ok_i, installed = pcall(vise.native.call, "VEHICLE::_IS_MOD_INSTALLED_ON_VEHICLE", "h,u32->b", veh, part)
            if ok_i and installed == true then
                table.insert(installed_before, part)
            end
        end
        if #installed_before == 0 or (is_stockade and installed_before[1] ~= STOCKADE_BODY_PARTS[1]) then
            return false
        end
    end

    local ok = pcall(vise.native.call, "VEHICLE::_APPLY_VEHICLE_PRESET_BY_HASH", "h,u32->", veh, preset)
    if not ok then
        return false
    end

    for _, part in ipairs(installed_before) do
        local ok_i, installed = pcall(vise.native.call, "VEHICLE::_IS_MOD_INSTALLED_ON_VEHICLE", "h,u32->b", veh, part)
        if not ok_i or installed ~= true then
            pcall(vise.native.call, "VEHICLE::_ADD_MOD_ITEM_TO_VEHICLE", "h,u32,b->", veh, part, false)
        end
    end
    return true
end

-- ---------------------------------------------------------------------------
-- 5. Live Vehicle Handling & Mod-Kit Introspection (VI 1.0.2.1)
-- ---------------------------------------------------------------------------

-- Returns true if VISE's live vehicle handling & mod-kit built-in natives are available.
function VehicleHelpers.handling_available(): boolean
    if not vise.native.available() then
        return false
    end
    local ok, resolved = pcall(vise.native.resolve, "VISE::_GET_VEHICLE_HANDLING_FIELD_COUNT")
    return ok and resolved ~= nil
end

-- Enumerates all supported live vehicle handling/physics fields -> `{ { hash = u32, name = string }, ... }`.
function VehicleHelpers.handling_fields(): { VehicleHandlingFieldInfo }
    local out: { VehicleHandlingFieldInfo } = {}
    if not vise.native.available() then
        return out
    end
    local ok_c, count = pcall(vise.native.call, "VISE::_GET_VEHICLE_HANDLING_FIELD_COUNT", "->i32")
    if not ok_c or type(count) ~= "number" or count <= 0 then
        return out
    end
    local total = math.floor(count)
    local name_buf = buffer.create(64)
    for i = 0, total - 1 do
        local ok_h, fhash = pcall(vise.native.call, "VISE::_GET_VEHICLE_HANDLING_FIELD_AT", "i32->u32", i)
        if ok_h and type(fhash) == "number" and fhash ~= 0 then
            local ok_n, written = pcall(
                vise.native.call,
                "VISE::_GET_VEHICLE_HANDLING_FIELD_NAME_AT",
                "i32,buf,i32->i32",
                i,
                name_buf,
                64
            )
            local fname = ""
            if ok_n and type(written) == "number" and written > 0 then
                fname = buffer.readstring(name_buf, 0, math.min(math.floor(written), 64))
            end
            table.insert(out, { hash = fhash, name = fname })
        end
    end
    return out
end

-- Reads a live float handling/physics field on `veh` by field name, hex string, or u32 hash -> (ok, value).
function VehicleHelpers.get_handling(veh: string, field_or_hash: number | string): (boolean, number)
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false, 0.0
    end
    local fhash = resolve_u32_key(field_or_hash)
    if not fhash or fhash == 0 then
        return false, 0.0
    end
    local ok, found, val = pcall(
        vise.native.call,
        "VISE::_GET_VEHICLE_HANDLING_F32",
        "h,u32->b,f32",
        veh,
        fhash
    )
    if not ok or found ~= true or type(val) ~= "number" then
        return false, 0.0
    end
    return true, val
end

-- Writes a live float handling/physics field on `veh` (records stock baseline on first write) -> ok.
function VehicleHelpers.set_handling(veh: string, field_or_hash: number | string, value: number): boolean
    if
        not vise.native.available()
        or not vise.native.handle_valid(veh)
        or type(value) ~= "number"
        or value ~= value
        or value == math.huge
        or value == -math.huge
    then
        return false
    end
    local fhash = resolve_u32_key(field_or_hash)
    if not fhash or fhash == 0 then
        return false
    end
    local ok, applied = pcall(
        vise.native.call,
        "VISE::_SET_VEHICLE_HANDLING_F32",
        "h,u32,f32->b",
        veh,
        fhash,
        value
    )
    return ok and applied == true
end

-- Restores a single modified handling/physics field on `veh` back to its recorded stock value -> ok.
function VehicleHelpers.reset_handling_field(veh: string, field_or_hash: number | string): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local fhash = resolve_u32_key(field_or_hash)
    if not fhash or fhash == 0 then
        return false
    end
    local ok, restored = pcall(
        vise.native.call,
        "VISE::_RESET_VEHICLE_HANDLING_FIELD",
        "h,u32->b",
        veh,
        fhash
    )
    return ok and restored == true
end

-- Restores all modified handling/physics fields on `veh` back to their recorded stock values -> ok.
function VehicleHelpers.reset_handling(veh: string): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local ok, restored = pcall(vise.native.call, "VISE::_RESET_VEHICLE_HANDLING", "h->b", veh)
    return ok and restored == true
end

-- Returns the fitted 32-bit mod kit hash on `veh` (0 if none or unavailable).
function VehicleHelpers.get_mod_kit_hash(veh: string): number
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return 0
    end
    local ok, kit_hash = pcall(vise.native.call, "VISE::_GET_VEHICLE_MOD_KIT_HASH", "h->u32", veh)
    if not ok or type(kit_hash) ~= "number" then
        return 0
    end
    return kit_hash
end

-- Returns the number of mod groups in `kit_hash` (0 if unknown or unavailable).
function VehicleHelpers.mod_kit_groups(kit_hash: number | string): number
    if not vise.native.available() then
        return 0
    end
    local khash = resolve_u32_key(kit_hash)
    if not khash or khash == 0 then
        return 0
    end
    local ok, count = pcall(vise.native.call, "VISE::_GET_VEHICLE_MOD_KIT_GROUP_COUNT", "u32->i32", khash)
    if not ok or type(count) ~= "number" or count <= 0 then
        return 0
    end
    return math.floor(count)
end

-- Enumerates all non-zero 32-bit mod item hashes in `group_index` (0-based) of `kit_hash`.
function VehicleHelpers.mod_kit_items(kit_hash: number | string, group_index: number): { number }
    local out: { number } = {}
    if not vise.native.available() or type(group_index) ~= "number" or group_index < 0 then
        return out
    end
    local khash = resolve_u32_key(kit_hash)
    if not khash or khash == 0 then
        return out
    end
    local gidx = math.floor(group_index)
    local ok_c, count = pcall(
        vise.native.call,
        "VISE::_GET_VEHICLE_MOD_KIT_ITEM_COUNT",
        "u32,i32->i32",
        khash,
        gidx
    )
    if not ok_c or type(count) ~= "number" or count <= 0 then
        return out
    end
    for i = 0, math.floor(count) - 1 do
        local ok_h, item_hash = pcall(
            vise.native.call,
            "VISE::_GET_VEHICLE_MOD_KIT_ITEM_HASH",
            "u32,i32,i32->u32",
            khash,
            gidx,
            i
        )
        if ok_h and type(item_hash) == "number" and item_hash ~= 0 then
            table.insert(out, item_hash)
        end
    end
    return out
end

return VehicleHelpers
