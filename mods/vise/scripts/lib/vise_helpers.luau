-- VISE Luau SDK Helper Library (`scripts/lib/vise_helpers.luau`)
-- Reusable, binary-verified helpers for VI 1.0.2.1 Luau mods (VISE C ABI 1.1).
--
-- Threading & Sandbox Contract:
--   * Native-calling helpers (player_ped, current_vehicle, entity_coords, entity_heading,
--     teleport_entity, set_weather, set_clock, get_clock) MUST only be called inside
--     vise.on_tick (never at top-level script init or inside vise.ui.* callbacks).
--   * Because vise-luau sandboxes each watched .luau file independently without require()
--     or filesystem I/O, copy the helpers you need into your mod (or bundle with a build
--     step). This file also returns the ViseHelpers table for luau-lsp and module tooling,
--     and loads cleanly in vise-offline-demo.exe when natives are unavailable.
--
-- ============================================================================
-- VI 1.0.2.1 Hashing Reference: vise.joaat() vs. model_hash64()
-- ============================================================================
-- VI uses TWO distinct hash families in 1.0.2.1:
--
--   1. 32-bit Jenkins One-At-A-Time (`vise.joaat(name)` -> u32 number)
--      Used for weather keys ("EXTRASUNNY", "RAIN", "THUNDER"), camera names
--      ("DEFAULT_SCRIPTED_CAMERA"), and weapon spec keys. Pass with "u32" slots.
--
--   2. 64-bit Model Hash (`ViseHelpers.model_hash64(name)` -> "0x%016X" string)
--      VI's CModelInfo::GetBaseModelInfoFromHashKey hashes vehicle, ped, and
--      object model names with case-insensitive ASCII MurmurHash3_x64_128
--      (seed = 0, returning the low 64 bits h1).
--
--      Why a hex string instead of a Lua number?
--      Luau numbers are IEEE-754 doubles (exact integers only up to 2^53 - 1).
--      A 64-bit model hash loses its lowest 11 bits if stored as a Lua number.
--      VISE ABI 1.1 "u64" native slots therefore accept lossless "0x%016llX"
--      strings directly, e.g.:
--
--        local hash64 = ViseHelpers.model_hash64("banshee") -- "0x4892BE1F9E76DE37"
--        pcall(vise.native.call, "STREAMING::REQUEST_MODEL", "u64->", hash64)
--        local ok, loaded = pcall(vise.native.call, "STREAMING::HAS_MODEL_LOADED", "u64->b", hash64)
--
--      Reference C++ implementation: sdk/include/vise_game.hpp (`vise::game::model_hash64`).
--      Verified 1.0.2.1 examples are also pre-listed in `ViseHelpers.KNOWN_MODEL_HASHES`.

local ViseHelpers = {}

local unload_registered = false
local owned_cams: { [number]: boolean } = {}
local owned_tracked_spawns: { [number]: boolean } = {}
local dirty: { [string]: boolean } = {}
local dirty_exp: { [number]: boolean } = {}
local dirty_fire: { [number]: boolean } = {}

local function ensure_unload()
    if unload_registered or type(vise) ~= "table" or type(vise.on_unload) ~= "function" then
        return
    end
    if pcall(vise.on_unload, function() ViseHelpers.cleanup() end) then
        unload_registered = true
    end
end

local function mark(key: string, active: boolean)
    dirty[key] = if active then true else nil
    if active then
        ensure_unload()
    end
end

-- Verified VI 1.0.2.1 64-bit model hashes (MurmurHash3_x64_128, seed 0, low 64 bits).
ViseHelpers.KNOWN_MODEL_HASHES = {
    -- Vehicles
    banshee = "0x4892BE1F9E76DE37",
    cheetah2 = "0xA7F6AF9F0637077C",
    rhino = "0x833F7939ECB6A4E3",
    akane = "0x81C17FD1616D25F4",
    airgator = "0x10880FEC5B245C35",
    hydra = "0xE056CAF6ED883052",
    sandking_4dr = "0x5414B212485DF7C9",
    trailergooseneck = "0x524EE43F28963650",
    -- Peds & Wildlife
    player_zero = "0xC2EF4E3028B7EF11",
    player_one = "0x0D55AC9A19F4487A",
    a_c_alligator_01 = "0xE16499EB1B7A6734",
    a_c_sharktiger = "0xD5F0871D393437EF",
    a_m_y_skater_01 = "0x4BEC7AD8E68C98D3",
}

-- Clamps `v` into the inclusive range [lo, hi].
function ViseHelpers.clamp(v: number, lo: number, hi: number): number
    if v ~= v or v < lo then
        return lo
    end
    if v > hi then
        return hi
    end
    return v
end

-- Normalizes a tick delta-time into a safe positive step for simulation math.
function ViseHelpers.safe_dt(dt: number, max_dt: number?): number
    local ceiling = max_dt or 0.1
    local raw = if dt > 0.0 then dt else (1.0 / 60.0)
    return ViseHelpers.clamp(raw, 0.001, ceiling)
end

-- Creates an independent rising-edge hotkey detector backed by vise.input.is_key_down.
-- Usage:
--   local key_pressed = ViseHelpers.make_key_edge()
--   if key_pressed(0x75) then ... end -- fires once per key press
function ViseHelpers.make_key_edge(): (number) -> boolean
    local prev_down: { [number]: boolean } = {}
    return function(vk: number): boolean
        if vk == nil or vk ~= vk then
            return false
        end
        local down = vise.input.is_key_down(vk)
        local was_down = prev_down[vk] == true
        prev_down[vk] = down
        return down and not was_down
    end
end

-- ============================================================================
-- Exact 64-bit Model Hash (MurmurHash3_x64_128, seed 0, low 64 bits)
-- ============================================================================

local function u64_add(ah: number, al: number, bh: number, bl: number): (number, number)
    local lo = al + bl
    local carry = if lo >= 4294967296 then 1 else 0
    return bit32.band(ah + bh + carry, 0xFFFFFFFF), bit32.band(lo, 0xFFFFFFFF)
end

local function u64_xor(ah: number, al: number, bh: number, bl: number): (number, number)
    return bit32.bxor(ah, bh), bit32.bxor(al, bl)
end

local function u64_rotl(h: number, l: number, r: number): (number, number)
    if r >= 32 then
        local s = r - 32
        if s == 0 then
            return l, h
        end
        return bit32.bor(bit32.lshift(l, s), bit32.rshift(h, 32 - s)),
            bit32.bor(bit32.lshift(h, s), bit32.rshift(l, 32 - s))
    end
    return bit32.bor(bit32.lshift(h, r), bit32.rshift(l, 32 - r)),
        bit32.bor(bit32.lshift(l, r), bit32.rshift(h, 32 - r))
end

local function u64_mul(ah: number, al: number, bh: number, bl: number): (number, number)
    local a0 = bit32.band(al, 0xFFFF)
    local a1 = bit32.rshift(al, 16)
    local a2 = bit32.band(ah, 0xFFFF)
    local a3 = bit32.rshift(ah, 16)

    local b0 = bit32.band(bl, 0xFFFF)
    local b1 = bit32.rshift(bl, 16)
    local b2 = bit32.band(bh, 0xFFFF)
    local b3 = bit32.rshift(bh, 16)

    local p0 = a0 * b0
    local r0 = p0 % 65536
    local c0 = math.floor(p0 / 65536)

    local p1 = a0 * b1 + a1 * b0 + c0
    local r1 = p1 % 65536
    local c1 = math.floor(p1 / 65536)

    local p2 = a0 * b2 + a1 * b1 + a2 * b0 + c1
    local r2 = p2 % 65536
    local c2 = math.floor(p2 / 65536)

    local p3 = a0 * b3 + a1 * b2 + a2 * b1 + a3 * b0 + c2
    local r3 = p3 % 65536

    return r3 * 65536 + r2, r1 * 65536 + r0
end

local function u64_fmix64(h: number, l: number): (number, number)
    h, l = u64_xor(h, l, 0, bit32.rshift(h, 1))
    h, l = u64_mul(h, l, 0xFF51AFD7, 0xED558CCD)
    h, l = u64_xor(h, l, 0, bit32.rshift(h, 1))
    h, l = u64_mul(h, l, 0xC4CEB9FE, 0x1A85EC53)
    h, l = u64_xor(h, l, 0, bit32.rshift(h, 1))
    return h, l
end

-- Computes VI's 64-bit model hash (case-insensitive ASCII MurmurHash3_x64_128,
-- seed 0, low 64 bits) and returns an uppercase "0x%016X" string for ABI 1.1 "u64" slots.
function ViseHelpers.model_hash64(name: string): string
    local C1H, C1L = 0x87C37B91, 0x114253D5
    local C2H, C2L = 0x4CF5AD43, 0x2745937F

    -- The game's model-name table folds A-Z to a-z and a backslash to a slash.
    local lower = string.gsub(string.lower(name), "%\\", "/")
    local len = #lower
    local nblocks = math.floor(len / 16)
    local h1h, h1l = 0, 0
    local h2h, h2l = 0, 0

    for i = 0, nblocks - 1 do
        local base = i * 16 + 1
        local b0, b1, b2, b3, b4, b5, b6, b7 = string.byte(lower, base, base + 7)
        local b8, b9, b10, b11, b12, b13, b14, b15 = string.byte(lower, base + 8, base + 15)

        local k1l = b0 + b1 * 256 + b2 * 65536 + b3 * 16777216
        local k1h = b4 + b5 * 256 + b6 * 65536 + b7 * 16777216
        local k2l = b8 + b9 * 256 + b10 * 65536 + b11 * 16777216
        local k2h = b12 + b13 * 256 + b14 * 65536 + b15 * 16777216

        k1h, k1l = u64_mul(k1h, k1l, C1H, C1L)
        k1h, k1l = u64_rotl(k1h, k1l, 31)
        k1h, k1l = u64_mul(k1h, k1l, C2H, C2L)
        h1h, h1l = u64_xor(h1h, h1l, k1h, k1l)
        h1h, h1l = u64_rotl(h1h, h1l, 27)
        h1h, h1l = u64_add(h1h, h1l, h2h, h2l)
        h1h, h1l = u64_mul(h1h, h1l, 0, 5)
        h1h, h1l = u64_add(h1h, h1l, 0, 0x52DCE729)

        k2h, k2l = u64_mul(k2h, k2l, C2H, C2L)
        k2h, k2l = u64_rotl(k2h, k2l, 33)
        k2h, k2l = u64_mul(k2h, k2l, C1H, C1L)
        h2h, h2l = u64_xor(h2h, h2l, k2h, k2l)
        h2h, h2l = u64_rotl(h2h, h2l, 31)
        h2h, h2l = u64_add(h2h, h2l, h1h, h1l)
        h2h, h2l = u64_mul(h2h, h2l, 0, 5)
        h2h, h2l = u64_add(h2h, h2l, 0, 0x38495AB5)
    end

    local tail_start = nblocks * 16 + 1
    local rem = len % 16
    local k1h, k1l = 0, 0
    local k2h, k2l = 0, 0

    for j = 0, rem - 1 do
        local byte_val = string.byte(lower, tail_start + j)
        if j < 4 then
            k1l = bit32.bxor(k1l, bit32.lshift(byte_val, j * 8))
        elseif j < 8 then
            k1h = bit32.bxor(k1h, bit32.lshift(byte_val, (j - 4) * 8))
        elseif j < 12 then
            k2l = bit32.bxor(k2l, bit32.lshift(byte_val, (j - 8) * 8))
        else
            k2h = bit32.bxor(k2h, bit32.lshift(byte_val, (j - 12) * 8))
        end
    end

    if rem > 8 then
        k2h, k2l = u64_mul(k2h, k2l, C2H, C2L)
        k2h, k2l = u64_rotl(k2h, k2l, 33)
        k2h, k2l = u64_mul(k2h, k2l, C1H, C1L)
        h2h, h2l = u64_xor(h2h, h2l, k2h, k2l)
    end
    if rem > 0 then
        k1h, k1l = u64_mul(k1h, k1l, C1H, C1L)
        k1h, k1l = u64_rotl(k1h, k1l, 31)
        k1h, k1l = u64_mul(k1h, k1l, C2H, C2L)
        h1h, h1l = u64_xor(h1h, h1l, k1h, k1l)
    end

    h1h, h1l = u64_xor(h1h, h1l, 0, len)
    h2h, h2l = u64_xor(h2h, h2l, 0, len)
    h1h, h1l = u64_add(h1h, h1l, h2h, h2l)
    h2h, h2l = u64_add(h2h, h2l, h1h, h1l)
    h1h, h1l = u64_fmix64(h1h, h1l)
    h2h, h2l = u64_fmix64(h2h, h2l)
    h1h, h1l = u64_add(h1h, h1l, h2h, h2l)

    return string.format("0x%08X%08X", h1h, h1l)
end

-- ============================================================================
-- Safe VI 1.0.2.1 Native Wrappers (call only inside vise.on_tick)
-- ============================================================================

-- Returns true if handle is a valid 16-byte handle and the entity exists in the world.
function ViseHelpers.entity_exists(handle: any): boolean
    if not vise.native.available() or not vise.native.handle_valid(handle) then
        return false
    end
    local ok, exists = pcall(vise.native.call, "ENTITY::DOES_ENTITY_EXIST", "h->b", handle)
    return ok and exists == true
end

-- Returns the local player's 16-byte Ped handle, or nil when unavailable/invalid.
function ViseHelpers.player_ped(): string?
    if not vise.native.available() then
        return nil
    end
    local ok, ped = pcall(vise.native.call, "PLAYER::PLAYER_PED_ID", "->h")
    if not ok or not vise.native.handle_valid(ped) then
        return nil
    end
    return ped
end

-- Returns the player's (or specified ped's) active vehicle handle if it exists, else nil.
function ViseHelpers.current_vehicle(ped: string?): string?
    if not vise.native.available() then
        return nil
    end
    local target_ped = ped or ViseHelpers.player_ped()
    if not target_ped or not vise.native.handle_valid(target_ped) then
        return nil
    end
    local ok_v, veh = pcall(vise.native.call, "PED::GET_VEHICLE_PED_IS_USING", "h,b->h", target_ped, false)
    if not ok_v or not vise.native.handle_valid(veh) then
        return nil
    end
    local ok_ex, exists = pcall(vise.native.call, "ENTITY::DOES_ENTITY_EXIST", "h->b", veh)
    if not ok_ex or not exists then
        return nil
    end
    return veh
end

-- Queries a vehicle's average engine RPM from VI 1.0.2.1's powertrain component
-- (`VEHICLE::GET_VEHICLE_ENVEFF_SCALE` returns rad/s * 9.549296, or -1 on error) -> (ok, rpm).
function ViseHelpers.vehicle_rpm(vehicle: string): (boolean, number)
    if not vise.native.available() or not vise.native.handle_valid(vehicle) then
        return false, -1.0
    end
    local ok, rpm = pcall(vise.native.call, "VEHICLE::GET_VEHICLE_ENVEFF_SCALE", "h->f32", vehicle)
    if not ok or type(rpm) ~= "number" or rpm ~= rpm or rpm < 0.0 then
        return false, -1.0
    end
    return true, rpm
end

-- Safely queries an entity's world coordinates -> (ok, x, y, z).
function ViseHelpers.entity_coords(entity: string, alive: boolean?): (boolean, number, number, number)
    if not vise.native.available() or not vise.native.handle_valid(entity) then
        return false, 0.0, 0.0, 0.0
    end
    local flag = if alive == nil then true else alive
    local ok, x, y, z = pcall(vise.native.call, "ENTITY::GET_ENTITY_COORDS", "h,b->v3", entity, flag)
    if not ok then
        return false, 0.0, 0.0, 0.0
    end
    return true, x, y, z
end

-- Safely queries an entity's heading in radians (VI 1.0.2.1 ABI) -> (ok, heading_rad).
function ViseHelpers.entity_heading(entity: string): (boolean, number)
    if not vise.native.available() or not vise.native.handle_valid(entity) then
        return false, 0.0
    end
    local ok, heading = pcall(vise.native.call, "ENTITY::GET_ENTITY_HEADING", "h->f32", entity)
    if not ok then
        return false, 0.0
    end
    return true, heading
end

-- Requests collision and safely teleports an entity (optionally applying a new heading).
function ViseHelpers.teleport_entity(
    entity: string,
    x: number,
    y: number,
    z: number,
    heading: number?
): boolean
    if not vise.native.available() or not vise.native.handle_valid(entity) then
        return false
    end
    pcall(vise.native.call, "STREAMING::REQUEST_COLLISION_AT_COORD", "v3->", x, y, z)
    local ok = pcall(
        vise.native.call,
        "ENTITY::SET_ENTITY_COORDS_NO_OFFSET",
        "h,v3,b,b,b,f32->",
        entity,
        x,
        y,
        z,
        false,
        false,
        false,
        0.0
    )
    if ok and heading ~= nil then
        pcall(vise.native.call, "ENTITY::SET_ENTITY_HEADING", "h,f32->", entity, heading)
    end
    return ok
end

-- Transitions to a named weather preset (e.g. "EXTRASUNNY", "CLEAR", "RAIN", "THUNDER",
-- "FOGGY", "BLIZZARD"), or clears overrides back to dynamic weather when weather_name is nil/"".
function ViseHelpers.set_weather(weather_name: string?, transition_sec: number?): boolean
    if not vise.native.available() then
        return false
    end
    if weather_name == nil or weather_name == "" then
        dirty.weather = nil
        local ok1 = pcall(vise.native.call, "MISC::CLEAR_OVERRIDE_WEATHER", "->")
        local ok2 = pcall(vise.native.call, "MISC::CLEAR_WEATHER_TYPE_PERSIST", "->")
        local ok3 = pcall(vise.native.call, "MISC::_SET_WEATHER_TYPE_FROZEN", "b->", false)
        return ok1 and ok2 and ok3
    end
    local hash = vise.joaat(weather_name)
    local blend = ViseHelpers.clamp(transition_sec or 2.0, 0.0, 60.0)
    local ok = pcall(
        vise.native.call,
        "MISC::SET_WEATHER_TYPE",
        "u32,b,b,b,f32,b,b->",
        hash,
        true,
        true,
        true,
        blend,
        false,
        false
    )
    if ok then mark("weather", true) end
    return ok
end

-- Sets the world clock safely using the exact 4-cell 1.0.2.1 ABI (`i32,i32,i32,b->`).
-- `skip_time_event` (+0x18 BOOL) dispatches SKIP_TIME (0x9636DA06) when true (default false).
function ViseHelpers.set_clock(
    hour: number,
    minute: number?,
    second: number?,
    skip_time_event: boolean?
): boolean
    if not vise.native.available() then
        return false
    end
    local h = math.floor(hour) % 24
    local m = math.floor(minute or 0) % 60
    local s = math.floor(second or 0) % 60
    local ok = pcall(
        vise.native.call,
        "CLOCK::SET_CLOCK_TIME",
        "i32,i32,i32,b->",
        h,
        m,
        s,
        skip_time_event == true
    )
    return ok
end

-- Reads the current game clock -> (ok, hours, minutes).
function ViseHelpers.get_clock(): (boolean, number, number)
    if not vise.native.available() then
        return false, 0, 0
    end
    local ok_h, hours = pcall(vise.native.call, "CLOCK::GET_CLOCK_HOURS", "->i32")
    local ok_m, minutes = pcall(vise.native.call, "CLOCK::GET_CLOCK_MINUTES", "->i32")
    if not ok_h or not ok_m then
        return false, 0, 0
    end
    return true, hours, minutes
end

-- Queries an entity's velocity in m/s (VI 1.0.2.1 requires bone_idx = -1 for root velocity).
function ViseHelpers.entity_velocity(entity: string, bone_idx: number?): (boolean, number, number, number)
    if not vise.native.available() or not vise.native.handle_valid(entity) then
        return false, 0.0, 0.0, 0.0
    end
    local bone = if bone_idx == nil then -1 else math.floor(bone_idx)
    local ok, vx, vy, vz = pcall(vise.native.call, "ENTITY::GET_ENTITY_VELOCITY", "h,i32->v3", entity, bone)
    if not ok then
        return false, 0.0, 0.0, 0.0
    end
    return true, vx, vy, vz
end

-- Sets an entity's health using the exact 7-cell 1.0.2.1 ABI (note: NO-OP on Vehicles).
function ViseHelpers.set_entity_health(
    entity: string,
    health: number,
    respect_invincible: boolean?,
    p4: boolean?
): boolean
    if not vise.native.available() or not vise.native.handle_valid(entity) then
        return false
    end
    local hp = math.max(0, math.floor(health))
    local ok = pcall(
        vise.native.call,
        "ENTITY::SET_ENTITY_HEALTH",
        "h,i32,u64,u64,b,b->",
        entity,
        hp,
        "0x0000000000000000",
        "0x0000000000000000",
        respect_invincible == true,
        p4 == true
    )
    return ok
end

-- Sets wanted level immediately (0..6 stars) using a 16-byte Ped handle (NOT a player index).
function ViseHelpers.set_wanted_level(ped: string, level: number): boolean
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return false
    end
    local clamped = math.floor(ViseHelpers.clamp(level, 0, 6))
    local ok = pcall(vise.native.call, "PLAYER::SET_PLAYER_WANTED_LEVEL", "h,i32->", ped, clamped)
    return ok
end

-- Reads a ped's wanted level (0..6 stars) using a 16-byte Ped handle.
function ViseHelpers.get_wanted_level(ped: string): (boolean, number)
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return false, 0
    end
    local ok, level = pcall(vise.native.call, "PLAYER::GET_PLAYER_WANTED_LEVEL", "h->i32", ped)
    if not ok then
        return false, 0
    end
    return true, level
end

-- Clears a ped's wanted level and all active incident slots using a 16-byte Ped handle.
function ViseHelpers.clear_wanted_level(ped: string): boolean
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return false
    end
    local ok = pcall(vise.native.call, "PLAYER::CLEAR_PLAYER_WANTED_LEVEL", "h->", ped)
    return ok
end

-- Sets armour on one of the 6 body-part zones (0..5) via PED::_FORCE_SET_PED_ARMOUR_ON_BODY_PART.
-- Never uses PED::SET_PED_ARMOUR (repurposed CPedECS_C3E timer native in 1.0.2.1).
function ViseHelpers.set_ped_armour_zone(
    ped: string,
    zone: number,
    value: number,
    apply_as_damage: boolean?
): boolean
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return false
    end
    local z = math.floor(zone)
    if z < 0 or z > 5 then
        return false
    end
    local ok = pcall(
        vise.native.call,
        "PED::_FORCE_SET_PED_ARMOUR_ON_BODY_PART",
        "h,f32,i32,b->",
        ped,
        math.max(0.0, value),
        z,
        apply_as_damage == true
    )
    return ok
end

-- Sets armour across all 6 body-part zones (0..5) on a ped.
function ViseHelpers.set_ped_armour_all_zones(ped: string, per_zone_value: number): boolean
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return false
    end
    local all_ok = true
    for zone = 0, 5 do
        if not ViseHelpers.set_ped_armour_zone(ped, zone, per_zone_value, false) then
            all_ok = false
        end
    end
    return all_ok
end

-- Reads summed armour across all 6 body zones as float via PED::_GET_PED_TOTAL_ARMOUR.
function ViseHelpers.get_ped_total_armour(ped: string): (boolean, number)
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return false, 0.0
    end
    local ok, total = pcall(vise.native.call, "PED::_GET_PED_TOTAL_ARMOUR", "h->f32", ped)
    if not ok then
        return false, 0.0
    end
    return true, total
end

-- Clears ped tasks immediately using the exact 4-cell 1.0.2.1 ABI (`h,b,b->`).
function ViseHelpers.clear_ped_tasks_immediately(
    ped: string,
    clear_secondary: boolean?,
    reset_motion_state: boolean?
): boolean
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return false
    end
    local ok = pcall(
        vise.native.call,
        "TASK::CLEAR_PED_TASKS_IMMEDIATELY",
        "h,b,b->",
        ped,
        clear_secondary == true,
        reset_motion_state == true
    )
    return ok
end

-- Sets script time scale clamped to [0.01, 1.0] to avoid the 0.0 g_TimeScaleLocked trap.
function ViseHelpers.set_time_scale(scale: number): boolean
    if not vise.native.available() then
        return false
    end
    local safe_scale = ViseHelpers.clamp(scale, 0.01, 1.0)
    local ok = pcall(vise.native.call, "MISC::SET_TIME_SCALE", "f32->", safe_scale)
    if ok then mark("time_scale", safe_scale ~= 1.0) end
    return ok
end

-- ============================================================================
-- Binary-Verified VI 1.0.2.1 Camera, Waypoint / Map & Streaming Helpers
-- ============================================================================

-- Binary-verified 32-bit JOAAT32 camera type & shake hashes (game_scarlett_master.exe 1.0.2.1).
ViseHelpers.CAMERA_HASHES = {
    DEFAULT_ANIMATED_CAMERA = 0x397ED48C,
    DRUNK_SHAKE = 0x38208C89,
    HAND_SHAKE = 0xEC6AA82D,
}

-- Binary-verified 32-bit JOAAT32 HUD colour & blip style hashes.
ViseHelpers.HUD_COLORS = {
    COLOR_WHITE = 0x41DD2EAF,
    COLOR_YELLOW = 0x96085F9C,
    COLOR_RED = 0x333FC632,
}

-- Creates a scripted camera (4-byte i32 handle) using a 32-bit JOAAT32 cam hash.
function ViseHelpers.create_camera(cam_hash: number?, active: boolean?): number?
    if not vise.native.available() then
        return nil
    end
    local hash = cam_hash or ViseHelpers.CAMERA_HASHES.DEFAULT_ANIMATED_CAMERA
    local activate = if active == nil then true else active
    local ok, cam = pcall(vise.native.call, "CAMERA::CREATE_CAMERA", "u32,b->i32", hash, activate)
    if not ok or cam == 0 then
        return nil
    end
    owned_cams[cam] = true
    ensure_unload()
    return cam
end

-- Moves a scripted camera using the exact 4-cell 1.0.2.1 ABI (`i32,v3,b->` with trailing BOOL).
function ViseHelpers.set_cam_coord(
    cam: number,
    x: number,
    y: number,
    z: number,
    dirty_flag: boolean?
): boolean
    if not vise.native.available() or cam == 0 then
        return false
    end
    local flag = if dirty_flag == nil then true else dirty_flag
    local ok = pcall(vise.native.call, "CAMERA::SET_CAM_COORD", "i32,v3,b->", cam, x, y, z, flag)
    return ok
end

-- Sets a scripted camera's Euler rotation in RADIANS using the exact 5-cell 1.0.2.1 ABI
-- (`i32,v3,i32,b->` with trailing BOOL; rot_order 2 = YXZ fast-path).
function ViseHelpers.set_cam_rot(
    cam: number,
    rx_rad: number,
    ry_rad: number,
    rz_rad: number,
    rot_order: number?,
    dirty_flag: boolean?
): boolean
    if not vise.native.available() or cam == 0 then
        return false
    end
    local order = if rot_order == nil then 2 else math.floor(rot_order)
    if order < 0 or order > 5 then
        return false
    end
    local flag = if dirty_flag == nil then true else dirty_flag
    local ok = pcall(
        vise.native.call,
        "CAMERA::SET_CAM_ROT",
        "i32,v3,i32,b->",
        cam,
        rx_rad,
        ry_rad,
        rz_rad,
        order,
        flag
    )
    return ok
end

-- Sets a scripted camera's FOV in DEGREES (clamped to binary-verified [1.0, 130.0]).
function ViseHelpers.set_cam_fov(cam: number, fov_deg: number): boolean
    if not vise.native.available() or cam == 0 then
        return false
    end
    local clamped = ViseHelpers.clamp(fov_deg, 1.0, 130.0)
    local ok = pcall(vise.native.call, "CAMERA::SET_CAM_FOV", "i32,f32->", cam, clamped)
    return ok
end

-- Enables or disables scripted camera rendering (exact 6-cell 1.0.2.1 ABI).
function ViseHelpers.render_script_cams(
    render: boolean,
    ease: boolean?,
    ease_time_ms: number?,
    force_relative_if_paused: boolean?,
    use_blend_out_struct: boolean?,
    rendering_options: number?
): boolean
    if not vise.native.available() then
        return false
    end
    local ok = pcall(
        vise.native.call,
        "CAMERA::RENDER_SCRIPT_CAMS",
        "b,b,i32,b,b,i32->",
        render,
        ease == true,
        math.floor(ease_time_ms or 0),
        if force_relative_if_paused == nil then true else force_relative_if_paused,
        use_blend_out_struct == true,
        math.floor(rendering_options or 0)
    )
    if ok then mark("script_cams", render == true) end
    return ok
end

-- Destroys a 4-byte scripted camera handle cleanly.
function ViseHelpers.destroy_cam(cam: number, destroy_all_threads: boolean?): boolean
    if not vise.native.available() or cam == 0 then
        return false
    end
    owned_cams[cam] = nil
    local ok = pcall(vise.native.call, "CAMERA::DESTROY_CAM", "i32,b->", cam, destroy_all_threads == true)
    return ok
end

-- Returns true if the player currently has an active map waypoint.
function ViseHelpers.is_waypoint_active(): boolean
    if not vise.native.available() then
        return false
    end
    local ok, active = pcall(vise.native.call, "MAP::IS_WAYPOINT_ACTIVE", "->b")
    return ok and active == true
end

-- Reads the active player map waypoint coordinates -> (ok, x, y, z).
function ViseHelpers.get_waypoint_coords(): (boolean, number, number, number)
    if not ViseHelpers.is_waypoint_active() then
        return false, 0.0, 0.0, 0.0
    end
    local ok, wx, wy, wz = pcall(vise.native.call, "MAP::_GET_WAYPOINT_COORDS", "->v3")
    if not ok then
        return false, 0.0, 0.0, 0.0
    end
    return true, wx, wy, wz
end

-- Sets a new map waypoint using the CRITICAL 1.0.2.1 UNPACKED f32 ABI (`f32,f32,f32,i32->`).
-- Never pass packed `v3` to HUD::_SET_NEW_WAYPOINT_AT_COORD!
function ViseHelpers.set_new_waypoint_at_coord(
    x: number,
    y: number,
    z: number,
    flags: number?
): boolean
    if not vise.native.available() then
        return false
    end
    local ok = pcall(
        vise.native.call,
        "HUD::_SET_NEW_WAYPOINT_AT_COORD",
        "f32,f32,f32,i32->",
        x,
        y,
        z,
        math.floor(flags or 0)
    )
    return ok
end

-- Shows or hides the minimap via MAP::_SET_SHOW_MINIMAP_OVERRIDE (1.0.2.1 DISPLAY_RADAR replacement).
function ViseHelpers.set_show_minimap_override(show: boolean): boolean
    if not vise.native.available() then
        return false
    end
    local ok = pcall(vise.native.call, "MAP::_SET_SHOW_MINIMAP_OVERRIDE", "b->", show)
    if ok then mark("minimap", show == false) end
    return ok
end

-- Starts a spherical world load scene around (x, y, z) with radius (default 60m).
function ViseHelpers.load_scene_start_sphere(
    x: number,
    y: number,
    z: number,
    radius: number?,
    flags: number?
): boolean
    if not vise.native.available() then
        return false
    end
    local r = radius or 60.0
    if r <= 0.0 then
        return false
    end
    local ok, started = pcall(
        vise.native.call,
        "STREAMING::LOAD_SCENE_START_SPHERE",
        "v3,f32,i32->b",
        x,
        y,
        z,
        r,
        math.floor(flags or 0)
    )
    if ok and started == true then
        mark("load_scene", true)
        return true
    end
    return false
end

-- Returns true if a world load scene is currently active.
function ViseHelpers.is_load_scene_active(): boolean
    if not vise.native.available() then
        return false
    end
    local ok, active = pcall(vise.native.call, "STREAMING::IS_LOAD_SCENE_ACTIVE", "->b")
    return ok and active == true
end

-- Returns true when the active spherical/frustum load scene has finished streaming.
function ViseHelpers.is_load_scene_loaded(): boolean
    if not vise.native.available() then
        return false
    end
    local ok, loaded = pcall(vise.native.call, "STREAMING::IS_LOAD_SCENE_LOADED", "->b")
    return ok and loaded == true
end

-- Stops the active world load scene via STREAMING::LOAD_SCENE_STOP (NEVER misnamed NEW_LOAD_SCENE_STOP!).
function ViseHelpers.load_scene_stop(): boolean
    if not vise.native.available() then
        return false
    end
    dirty.load_scene = nil
    local ok = pcall(vise.native.call, "STREAMING::LOAD_SCENE_STOP", "->")
    return ok
end

-- Returns true while a player switch is active (blocks SET_FOCUS_* and LOAD_SCENE_START_*).
function ViseHelpers.is_player_switch_in_progress(): boolean
    if not vise.native.available() then
        return false
    end
    local ok, active = pcall(vise.native.call, "STREAMING::IS_PLAYER_SWITCH_IN_PROGRESS", "->b")
    return ok and active == true
end

-- ============================================================================
-- Binary-Verified VI 1.0.2.1 Vehicle Physics, Health, Lights & Nitrous Helpers
-- ============================================================================

-- Binary-verified 1.0.2.1 VEHICLE::SET_VEHICLE_LIGHTS modes (0 and >=3 are rejected).
ViseHelpers.VEHICLE_LIGHTS = {
    OFF = 1,
    ON = 2,
}

-- Sets vehicle engine health using normalized [0.0..1.0] scale (NOT V 0..1000).
function ViseHelpers.set_vehicle_engine_health(veh: string, norm_health: number): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local clamped = ViseHelpers.clamp(norm_health, 0.0, 1.0)
    local ok = pcall(vise.native.call, "VEHICLE::SET_VEHICLE_ENGINE_HEALTH", "h,f32->", veh, clamped)
    return ok
end

-- Reads normalized [0.0..1.0] vehicle engine health -> (ok, health).
function ViseHelpers.get_vehicle_engine_health(veh: string): (boolean, number)
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false, 0.0
    end
    local ok, health = pcall(vise.native.call, "VEHICLE::GET_VEHICLE_ENGINE_HEALTH", "h->f32", veh)
    if not ok then
        return false, 0.0
    end
    return true, health
end

-- Sets vehicle body health using normalized [0.0..1.0] scale (NOT V 0..1000).
function ViseHelpers.set_vehicle_body_health(veh: string, norm_health: number): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local clamped = ViseHelpers.clamp(norm_health, 0.0, 1.0)
    local ok = pcall(vise.native.call, "VEHICLE::SET_VEHICLE_BODY_HEALTH", "h,f32->", veh, clamped)
    return ok
end

-- Sets vehicle petrol tank health using normalized [0.0..1.0] scale (NOT V 0..1000).
function ViseHelpers.set_vehicle_petrol_tank_health(veh: string, norm_health: number): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local clamped = ViseHelpers.clamp(norm_health, 0.0, 1.0)
    local ok = pcall(vise.native.call, "VEHICLE::SET_VEHICLE_PETROL_TANK_HEALTH", "h,f32->", veh, clamped)
    return ok
end

-- Sets vehicle dirt level using normalized [0.0..1.0] scale (NOT V 0..15; >1.0 is discarded).
function ViseHelpers.set_vehicle_dirt_level(veh: string, dirt_level: number): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local clamped = ViseHelpers.clamp(dirt_level, 0.0, 1.0)
    local ok = pcall(vise.native.call, "VEHICLE::SET_VEHICLE_DIRT_LEVEL", "h,f32->", veh, clamped)
    return ok
end

-- Full 1.0.2.1 vehicle repair, wash, normalized 1.0 part health, and engine restart.
function ViseHelpers.repair_vehicle(veh: string): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local ok = pcall(vise.native.call, "VEHICLE::SET_VEHICLE_FIXED", "h->", veh)
    ViseHelpers.set_vehicle_dirt_level(veh, 0.0)
    ViseHelpers.set_vehicle_engine_health(veh, 1.0)
    ViseHelpers.set_vehicle_body_health(veh, 1.0)
    ViseHelpers.set_vehicle_petrol_tank_health(veh, 1.0)
    pcall(vise.native.call, "VEHICLE::SET_VEHICLE_ENGINE_ON", "h,b,b,b->", veh, true, true, false)
    return ok
end

-- Sets vehicle headlight mode via VEHICLE::SET_VEHICLE_LIGHTS (ONLY 1=OFF or 2=ON in 1.0.2.1).
function ViseHelpers.set_vehicle_lights(veh: string, mode: number): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local m = math.floor(mode)
    if m ~= ViseHelpers.VEHICLE_LIGHTS.OFF and m ~= ViseHelpers.VEHICLE_LIGHTS.ON then
        return false
    end
    local ok = pcall(vise.native.call, "VEHICLE::SET_VEHICLE_LIGHTS", "h,i32->", veh, m)
    return ok
end

-- Forces all vehicle lights on/off via VEHICLE::_SET_VEHICLE_ALL_LIGHTS_ON.
function ViseHelpers.set_vehicle_all_lights_on(veh: string, on: boolean): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local ok = pcall(vise.native.call, "VEHICLE::_SET_VEHICLE_ALL_LIGHTS_ON", "h,b->", veh, on)
    return ok
end

-- Sets vehicle forward speed using the exact 4-cell 1.0.2.1 ABI (`h,f32,b->`).
function ViseHelpers.set_vehicle_forward_speed(veh: string, speed_mps: number, flag: boolean?): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local ok = pcall(
        vise.native.call,
        "VEHICLE::SET_VEHICLE_FORWARD_SPEED",
        "h,f32,b->",
        veh,
        speed_mps,
        flag == true
    )
    return ok
end

-- Places a vehicle on ground properly using the exact 5-cell 1.0.2.1 ABI (`h,b,i32,b->b`).
function ViseHelpers.set_vehicle_on_ground_properly(
    veh: string,
    p1: boolean?,
    p2: number?,
    p3: boolean?
): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local ok, snapped = pcall(
        vise.native.call,
        "VEHICLE::SET_VEHICLE_ON_GROUND_PROPERLY",
        "h,b,i32,b->b",
        veh,
        if p1 == nil then true else p1,
        math.floor(p2 or 0),
        p3 == true
    )
    return ok and snapped == true
end

-- Grants/overrides nitrous capacity on CVehicleECS_C12 (> 0.0 enables nitrous on any vehicle).
function ViseHelpers.override_nitrous_capacity(veh: string, capacity: number): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) or capacity < 0.0 then
        return false
    end
    local ok = pcall(vise.native.call, "VEHICLE::_OVERRIDE_NITROUS_CAPACITY", "h,f32->", veh, capacity)
    return ok
end

-- Sets normalized [0.0..1.0] nitrous fill level on CVehicleECS_C12.
function ViseHelpers.set_nitrous_level(veh: string, normalized_level: number): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local clamped = ViseHelpers.clamp(normalized_level, 0.0, 1.0)
    local ok = pcall(vise.native.call, "VEHICLE::_SET_NITROUS_LEVEL", "h,f32->", veh, clamped)
    return ok
end

-- Returns true if the vehicle has nitrous capacity > 0.0 on CVehicleECS_C12.
function ViseHelpers.has_nitrous(veh: string): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local ok, has_nos = pcall(vise.native.call, "VEHICLE::_HAS_NITROUS", "h->b", veh)
    return ok and has_nos == true
end

-- Returns true while nitrous boost is actively firing on CVehicleECS_C12.
function ViseHelpers.is_nitrous_active(veh: string): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local ok, active = pcall(vise.native.call, "VEHICLE::IS_NITROUS_ACTIVE", "h->b", veh)
    return ok and active == true
end

-- Sets all fuel tanks to fraction [0.0..1.0] of capacity via VEHICLE::_SET_PETROL_LEVEL_FRACTION.
function ViseHelpers.set_petrol_level_fraction(veh: string, fraction: number): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local clamped = ViseHelpers.clamp(fraction, 0.0, 1.0)
    local ok = pcall(vise.native.call, "VEHICLE::_SET_PETROL_LEVEL_FRACTION", "h,f32->", veh, clamped)
    return ok
end

-- Clamps minimum fuel tank fraction [0.0..1.0] (pass 1.0 for infinite fuel).
function ViseHelpers.set_min_petrol_level_fraction(veh: string, min_fraction: number): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local clamped = ViseHelpers.clamp(min_fraction, 0.0, 1.0)
    local ok = pcall(vise.native.call, "VEHICLE::_SET_MIN_PETROL_LEVEL_FRACTION", "h,f32->", veh, clamped)
    return ok
end

-- Sets vehicle door lock status (expanded 0..20 range in 1.0.2.1; 1=Unlocked, 2=Locked).
function ViseHelpers.set_vehicle_doors_locked(veh: string, lock_status: number): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) then
        return false
    end
    local status = math.floor(lock_status)
    if status < 0 or status > 20 then
        return false
    end
    local ok = pcall(vise.native.call, "VEHICLE::SET_VEHICLE_DOORS_LOCKED", "h,i32->", veh, status)
    return ok
end

-- Per-ped door lock via VEHICLE::_SET_VEHICLE_DOORS_LOCKED_FOR_PED (replaces stubbed _FOR_PLAYER).
function ViseHelpers.set_vehicle_doors_locked_for_ped(veh: string, ped: string, locked: boolean): boolean
    if not vise.native.available() or not vise.native.handle_valid(veh) or not vise.native.handle_valid(ped) then
        return false
    end
    local ok = pcall(
        vise.native.call,
        "VEHICLE::_SET_VEHICLE_DOORS_LOCKED_FOR_PED",
        "h,h,b->",
        veh,
        ped,
        locked
    )
    return ok
end

-- ============================================================================
-- Binary-Verified VI 1.0.2.1 Combat, Weapon Ammo, Carry Limits & Currency
-- ============================================================================

-- Binary-verified 32-bit JOAAT32 currency item & pathset bucket hashes (MONEY:: removed in 1.0.2.1).
ViseHelpers.CURRENCY_HASHES = {
    CURRENCY_CASH = 0x7C407083,
    PATHSET_PLAYER_CURRENCY = 0x96F2DE61,       -- Wallet / on-hand cash
    PATHSET_PLAYER_CURRENCY_BANK = 0x545AA73A,  -- Bank account cash
    PATHSET_PLAYER_CURRENCY_STASH = 0xA1768710, -- Safehouse / stash cash
}

-- Binary-verified 1.0.2.1 CWeaponInventory (+0x234..+0x250) default carry caps & engine clamp.
ViseHelpers.WEAPON_CARRY_LIMITS = {
    DEFAULT_LONGARMS = 2,  -- carry class 3
    DEFAULT_SHORTARMS = 2, -- carry class 2
    DEFAULT_CLASS1 = 1,    -- carry class 1
    MIN_LONGARMS = 1,
    MAX_LONGARMS = 50,     -- hard clamp 0x32 at CWeaponInventory+0x24C
}

-- Toggles infinite reserve ammo for all weapons (WEAPON::_SET_PED_INFINITE_AMMO_ALL).
function ViseHelpers.set_infinite_ammo_all(ped: string, enabled: boolean): boolean
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return false
    end
    local ok = pcall(vise.native.call, "WEAPON::_SET_PED_INFINITE_AMMO_ALL", "h,b->", ped, enabled)
    return ok
end

-- Toggles infinite ammo clip / true no-reload (WEAPON::_SET_PED_INFINITE_AMMO_CLIP).
function ViseHelpers.set_infinite_ammo_clip(ped: string, enabled: boolean): boolean
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return false
    end
    local ok = pcall(vise.native.call, "WEAPON::_SET_PED_INFINITE_AMMO_CLIP", "h,b->", ped, enabled)
    return ok
end

-- Resolves a ped handle to its CInventory inventory_id (e.g. 0xC0000002 / 0xC0000003), or nil.
function ViseHelpers.get_inventory_id_from_ped(ped: string): number?
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return nil
    end
    local ok, inv_id = pcall(vise.native.call, "INVENTORY::_INVENTORY_GET_INVENTORY_ID_FROM_PED", "h->i32", ped)
    if not ok or inv_id == nil or inv_id == 0 or inv_id == -1 then
        return nil
    end
    return inv_id
end

-- Sets the active longarm carry limit (clamped to [1..50]; default 2 longarms / 2 shortarms / 1 class-1).
function ViseHelpers.set_longarm_carry_limit(inv_id: number, limit: number): boolean
    if not vise.native.available() or inv_id == 0 or inv_id == -1 then
        return false
    end
    local clamped = math.floor(ViseHelpers.clamp(limit, 1, 50))
    local ok, applied = pcall(
        vise.native.call,
        "INVENTORY::_SET_LONGARM_CARRY_LIMIT",
        "i32,u32->b",
        inv_id,
        clamped
    )
    return ok and applied == true
end

-- Resets the active longarm carry limit back to the default (2) via INVENTORY::_RESET_LONGARM_CARRY_LIMIT.
function ViseHelpers.reset_longarm_carry_limit(inv_id: number): boolean
    if not vise.native.available() or inv_id == 0 or inv_id == -1 then
        return false
    end
    local ok, reset_ok = pcall(vise.native.call, "INVENTORY::_RESET_LONGARM_CARRY_LIMIT", "i32->b", inv_id)
    return ok and reset_ok == true
end

-- Scales ALL outgoing damage dealt by `ped` across damage types 0..18 via
-- PED::_SET_DAMAGE_MODIFIER_FOR_DAMAGE_TYPE (use 100.0 for true One-Hit Kill).
-- Never use PED::_SET_TOTAL_PED_DAMAGE_MODIFIER for outgoing damage: it scales INCOMING damage!
function ViseHelpers.set_outgoing_damage_multiplier(ped: string, multiplier: number): boolean
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return false
    end
    local mult = math.max(0.0, multiplier)
    local all_ok = true
    for dmg_type = 0, 18 do
        local ok = pcall(
            vise.native.call,
            "PED::_SET_DAMAGE_MODIFIER_FOR_DAMAGE_TYPE",
            "h,i32,f32->",
            ped,
            dmg_type,
            mult
        )
        if not ok then
            all_ok = false
        end
    end
    return all_ok
end

-- Persistently toggles Explosive Ammo cheat (Bit 0 in CPlayerInfo+0x10A; replaces removed MISC::SET_EXPLOSIVE_AMMO_THIS_FRAME).
function ViseHelpers.set_explosive_ammo_cheat(enabled: boolean, player_idx: number?): boolean
    if not vise.native.available() then
        return false
    end
    local idx = math.floor(ViseHelpers.clamp(player_idx or 0, 0, 255))
    local ok = pcall(vise.native.call, "PLAYER::_SET_EXPLOSIVE_AMMO_CHEAT", "u32,b->", idx, enabled)
    if ok then
        dirty_exp[idx] = if enabled then true else nil
        if enabled then ensure_unload() end
    end
    return ok
end

-- Persistently toggles Fire Ammo cheat (Bit 1 in CPlayerInfo+0x10A via _SET_FORCE_PLAYER_CHEAT_FLAG;
-- replaces removed MISC::SET_FIRE_AMMO_THIS_FRAME).
function ViseHelpers.set_fire_ammo_cheat(enabled: boolean, player_idx: number?): boolean
    if not vise.native.available() then
        return false
    end
    local idx = math.floor(ViseHelpers.clamp(player_idx or 0, 0, 255))
    local ok = pcall(vise.native.call, "PLAYER::_SET_FORCE_PLAYER_CHEAT_FLAG", "u32,b->", idx, enabled)
    if ok then
        dirty_fire[idx] = if enabled then true else nil
        if enabled then ensure_unload() end
    end
    return ok
end

-- Queries an inventory item's 64-bit quantity inside a PATHSET_* bucket -> (ok, quantity).
function ViseHelpers.get_item_quantity_in_pathset(
    inv_id: number,
    item_hash: number,
    pathset_hash: number
): (boolean, number)
    if not vise.native.available() or inv_id == 0 or inv_id == -1 or item_hash == 0 or pathset_hash == 0 then
        return false, 0
    end
    local ok, qty = pcall(
        vise.native.call,
        "INVENTORY::_INVENTORY_GET_ITEM_QUANTITY_IN_PATHSET",
        "i32,u32,u32->i64",
        inv_id,
        item_hash,
        pathset_hash
    )
    if not ok then
        return false, 0
    end
    return true, qty
end

-- Reads player cash balance for a currency pathset (defaults to wallet PATHSET_PLAYER_CURRENCY) -> (ok, amount).
function ViseHelpers.get_currency_balance(inv_id: number, pathset_hash: number?): (boolean, number)
    local bucket = pathset_hash or ViseHelpers.CURRENCY_HASHES.PATHSET_PLAYER_CURRENCY
    return ViseHelpers.get_item_quantity_in_pathset(inv_id, ViseHelpers.CURRENCY_HASHES.CURRENCY_CASH, bucket)
end

-- Credits up to `amount` to the player's BuckMe bank account through the game's
-- own inventory transaction pipeline (respecting the current story cap).
-- Returns (ok, credited) where credited is 0 when BuckMe is full, or (false, -1)
-- when unavailable, invalid, or the inventory is not ready.
function ViseHelpers.credit_bank_account(amount: number): (boolean, number)
    if not vise.native.available() or type(amount) ~= "number" or amount < 1 then
        return false, -1
    end
    local ok, fits = pcall(vise.native.call, "VISE::_BANK_CREDIT", "i64->i64", math.floor(amount))
    if not ok or type(fits) ~= "number" or fits < 0 then
        return false, -1
    end
    return true, fits
end

-- Queries remaining BuckMe bank account capacity without booking a transaction.
-- Returns (ok, room) where room is 0 when BuckMe is full, or (false, -1) when
-- unavailable or the inventory is not ready.
function ViseHelpers.get_bank_room(): (boolean, number)
    if not vise.native.available() then
        return false, -1
    end
    local ok, room = pcall(vise.native.call, "VISE::_BANK_ROOM", "->i64")
    if not ok or type(room) ~= "number" or room < 0 then
        return false, -1
    end
    return true, room
end

-- Takes `amount` out of the player's BuckMe bank account through the game's own
-- inventory transaction pipeline (BuckMe's stacks only). All or nothing.
-- Returns (ok, taken) where taken is 0 when BuckMe holds less (nothing taken), or
-- (false, -1) when unavailable, invalid, or the inventory is not ready.
function ViseHelpers.debit_bank_account(amount: number): (boolean, number)
    if not vise.native.available() or type(amount) ~= "number" or amount < 1 then
        return false, -1
    end
    local ok, taken = pcall(vise.native.call, "VISE::_BANK_DEBIT", "i64->i64", math.floor(amount))
    if not ok or type(taken) ~= "number" or taken < 0 then
        return false, -1
    end
    return true, taken
end

-- ============================================================================
-- Binary-Verified VI 1.0.2.1 Weather, Clock & Ocean/Water Helpers
-- ============================================================================

-- All 7 binary-verified 32-bit JOAAT32 weather hashes directly proven in game_scarlett_master.exe.
ViseHelpers.WEATHER_HASHES = {
    THUNDER = 0xB677829F,
    HAIL = 0x75A9E268,
    RAIN = 0x54A69840,
    SNOW = 0xEFB6EFF6,
    FOG = 0xD61BDE01,
    SUN = 0x47AE791A,
    WIND = 0x35369828,
}

-- Binary-verified 1.0.2.1 WATER:: bounds & defaults (classic MODIFY_WATER/SET_DEEP_OCEAN_SCALER removed).
ViseHelpers.WATER_BOUNDS = {
    BEAUFORT_AUTO = -1,
    BEAUFORT_MIN = 0,
    BEAUFORT_MAX = 12,
    DEFAULT_CALMED_WAVE_SCALER = 1.0,
    DEFAULT_HEIGHT_OFFSET = 0.0,
}

-- Returns true during night hours (18:00..06:00; sky tod >= 0.75 || <= 0.25) via CLOCK::_IS_NIGHT_TIME.
function ViseHelpers.is_night_time(): boolean
    if not vise.native.available() then
        return false
    end
    local ok, night = pcall(vise.native.call, "CLOCK::_IS_NIGHT_TIME", "->b")
    return ok and night == true
end

-- Reads milliseconds per game minute (default 5000 = 2 real hours per 24h game day in 1.0.2.1).
function ViseHelpers.get_ms_per_game_minute(): (boolean, number)
    if not vise.native.available() then
        return false, 5000
    end
    local ok, ms = pcall(vise.native.call, "CLOCK::GET_MILLISECONDS_PER_GAME_MINUTE", "->i32")
    if not ok then
        return false, 5000
    end
    return true, ms
end

-- Blends between two JOAAT32 weather hashes using the exact 4-cell 1.0.2.1 ABI (`u32,u32,f32,b->`).
function ViseHelpers.set_curr_weather_state(
    prev_hash: number,
    next_hash: number,
    blend: number?,
    freeze: boolean?
): boolean
    if not vise.native.available() then
        return false
    end
    local t = ViseHelpers.clamp(blend or 0.0, 0.0, 1.0)
    local frozen = if freeze == nil then true else freeze
    local ok = pcall(
        vise.native.call,
        "MISC::SET_CURR_WEATHER_STATE",
        "u32,u32,f32,b->",
        prev_hash,
        next_hash,
        t,
        frozen
    )
    if ok then mark("weather", true) end
    return ok
end

-- Sets minimum floor wind speed in m/s (negative clears override) via MISC::SET_WIND_SPEED.
function ViseHelpers.set_wind_speed(speed_mps: number): boolean
    if not vise.native.available() then
        return false
    end
    local ok = pcall(vise.native.call, "MISC::SET_WIND_SPEED", "f32->", speed_mps)
    if ok then mark("wind", speed_mps >= 0.0) end
    return ok
end

-- Sets puddle wetness override (>= 0.0) or clears back to simulation (< 0.0).
function ViseHelpers.set_puddle_level_override(level: number): boolean
    if not vise.native.available() then
        return false
    end
    if level < 0.0 then
        dirty.puddle = nil
        local ok = pcall(vise.native.call, "MISC::_CLEAR_PUDDLE_LEVEL_OVERRIDE", "->")
        return ok
    end
    local ok = pcall(vise.native.call, "MISC::_SET_PUDDLE_LEVEL_OVERRIDE", "f32->", level)
    if ok then mark("puddle", true) end
    return ok
end

-- Immediately clears accumulated surface and puddle wetness via MISC::_REMOVE_WETNESS.
function ViseHelpers.remove_wetness(): boolean
    if not vise.native.available() then
        return false
    end
    local ok = pcall(vise.native.call, "MISC::_REMOVE_WETNESS", "->")
    return ok
end

-- Overrides ocean wave Beaufort scale (clamped [-1..12]: -1 clears override, 0 calm .. 12 hurricane).
function ViseHelpers.override_ocean_beaufort_scale(scale: number, immediate: boolean?): boolean
    if not vise.native.available() then
        return false
    end
    local clamped = math.floor(ViseHelpers.clamp(scale, -1, 12))
    local ok = pcall(
        vise.native.call,
        "WATER::_OVERRIDE_OCEAN_BEAUFORT_SCALE",
        "i32,b->",
        clamped,
        immediate == true
    )
    if ok then mark("beaufort", clamped >= 0) end
    return ok
end

-- Sets global world water elevation offset in meters (0.0 restores normal sea level; flood/drain control).
function ViseHelpers.set_global_water_height_offset(offset_meters: number): boolean
    if not vise.native.available() then
        return false
    end
    local ok = pcall(vise.native.call, "WATER::_SET_GLOBAL_WATER_HEIGHT_OFFSET", "f32->", offset_meters)
    if ok then mark("water_offset", offset_meters ~= 0.0) end
    return ok
end

-- Scales calmed wave height (> 0.0 required; default 1.0) via WATER::SET_CALMED_WAVE_HEIGHT_SCALER.
function ViseHelpers.set_calmed_wave_height_scaler(scaler: number): boolean
    if not vise.native.available() or scaler <= 0.0 then
        return false
    end
    local ok = pcall(vise.native.call, "WATER::SET_CALMED_WAVE_HEIGHT_SCALER", "f32->", scaler)
    if ok then mark("wave_scaler", scaler ~= 1.0) end
    return ok
end

-- Resets the water simulation grid centre back to default camera/player tracking.
function ViseHelpers.reset_water_grid_centre(): boolean
    if not vise.native.available() then
        return false
    end
    local ok = pcall(vise.native.call, "WATER::_RESET_WATER_GRID_CENTRE", "->")
    return ok
end

-- Clears active water effect areas via WATER::_CLEAR_WATER_EFFECT_AREAS.
function ViseHelpers.clear_water_effect_areas(): boolean
    if not vise.native.available() then
        return false
    end
    local ok = pcall(vise.native.call, "WATER::_CLEAR_WATER_EFFECT_AREAS", "->")
    return ok
end

-- ============================================================================
-- Binary-Verified VI 1.0.2.1 Ped Config Flags (ePedScriptConfigFlags) & Ragdoll
-- ============================================================================

-- Exact 1.0.2.1 ePedScriptConfigFlags IDs (0..1115; NEVER use V flag numbers!).
ViseHelpers.PedConfigFlag = {
    DisableExitThroughWindscreen = 6,      -- true = seatbelt ON (inverted vs V 32)
    KeepRelationshipGroupAfterCleanUp = 31, -- PCF_KeepRelationshipGroupAfterCleanUp
    PreventAutoShuffleToDriversSeat = 51,  -- was 184 in V
    DisableExplosionReactions = 59,        -- was 208 in V
    NoCriticalHits = 209,                  -- replaces removed PED::SET_PED_SUFFERS_CRITICAL_HITS
    DrownsInWater = 211,                   -- false = never drown (was 3 in V)
    NeverLeavesGroup = 222,                -- replaces removed PED::SET_PED_NEVER_LEAVES_GROUP
    InfiniteStamina = 540,                 -- single-flag infinite stamina
    DisablePlayerLockon = 724,             -- blocks player auto-aim lockon
}

-- Sets an ePedScriptConfigFlags bit (0..1115) via PED::SET_PED_CONFIG_FLAG (`h,i32,b->`).
function ViseHelpers.set_ped_config_flag(ped: string, flag_id: number, value: boolean): boolean
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return false
    end
    local flag = math.floor(flag_id)
    if flag < 0 or flag > 1115 then
        return false
    end
    local ok = pcall(vise.native.call, "PED::SET_PED_CONFIG_FLAG", "h,i32,b->", ped, flag, value)
    return ok
end

-- Reads an ePedScriptConfigFlags bit (0..1115) via PED::GET_PED_CONFIG_FLAG (`h,i32->b`;
-- 3rd V doExitIfDead argument was removed in 1.0.2.1).
function ViseHelpers.get_ped_config_flag(ped: string, flag_id: number): boolean
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return false
    end
    local flag = math.floor(flag_id)
    if flag < 0 or flag > 1115 then
        return false
    end
    local ok, state = pcall(vise.native.call, "PED::GET_PED_CONFIG_FLAG", "h,i32->b", ped, flag)
    return ok and state == true
end

-- Enables/disables seatbelt (no fly-through windscreen) via PCF_DisableExitThroughWindscreen (6).
function ViseHelpers.set_seatbelt(ped: string, enabled: boolean): boolean
    return ViseHelpers.set_ped_config_flag(ped, ViseHelpers.PedConfigFlag.DisableExitThroughWindscreen, enabled)
end

-- Enables/disables single-flag infinite stamina via PCF_InfiniteStamina (540).
function ViseHelpers.set_infinite_stamina(ped: string, enabled: boolean): boolean
    return ViseHelpers.set_ped_config_flag(ped, ViseHelpers.PedConfigFlag.InfiniteStamina, enabled)
end

-- Enables/disables headshot & critical-hit immunity via PCF_NoCriticalHits (209).
function ViseHelpers.set_no_critical_hits(ped: string, enabled: boolean): boolean
    return ViseHelpers.set_ped_config_flag(ped, ViseHelpers.PedConfigFlag.NoCriticalHits, enabled)
end

-- Enables/disables drowning immunity via inverted PCF_DrownsInWater (211).
function ViseHelpers.set_never_drown(ped: string, enabled: boolean): boolean
    return ViseHelpers.set_ped_config_flag(ped, ViseHelpers.PedConfigFlag.DrownsInWater, not enabled)
end

-- Toggles no-ragdoll via PED::SET_PED_CAN_RAGDOLL + PED::SET_PED_CAN_RAGDOLL_FROM_PLAYER_IMPACT.
function ViseHelpers.set_no_ragdoll(ped: string, enabled: boolean): boolean
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return false
    end
    local can_ragdoll = not enabled
    local ok1 = pcall(vise.native.call, "PED::SET_PED_CAN_RAGDOLL", "h,b->", ped, can_ragdoll)
    local ok2 = pcall(
        vise.native.call,
        "PED::SET_PED_CAN_RAGDOLL_FROM_PLAYER_IMPACT",
        "h,b->",
        ped,
        can_ragdoll
    )
    return ok1 and ok2
end

-- ============================================================================
-- Binary-Verified VI 1.0.2.1 Population, Ped Groups & Relationship Helpers
-- ============================================================================

-- Re-indexed 1.0.2.1 eAcquaintanceType (0 = NONE, NOT Companion! Use 1 = Respect for allies).
ViseHelpers.AcquaintanceType = {
    None = 0,
    Respect = 1,
    Like = 2,
    Ignore = 3,
    Dislike = 4,
    Hate = 5,
}

-- Binary-verified 32-bit JOAAT32 relationship group hashes (game_scarlett_master.exe 1.0.2.1).
ViseHelpers.RELATIONSHIP_GROUPS = {
    REL_NO_RELATIONSHIP = 0x252FF97D,
    PLAYER = 0x6F0783F5,
    COP = 0xA49E591C,
    MILITARY = 0xAD7B8C13,
    LAW = 0x11CA4541,
    COMPANION = 0x880E50D5,
}

-- Sets BOTH persistent vehicle density caps (0x0A4A7D1C & 0x0A4A7D24) via
-- VEHICLE::_SET_VEHICLE_DENSITY_MULTIPLIER_CAP. Mandatory for > 1.0x Chaos Traffic!
function ViseHelpers.set_vehicle_density_cap(cap: number): boolean
    if not vise.native.available() or cap < 0.0 then
        return false
    end
    local ok = pcall(vise.native.call, "VEHICLE::_SET_VEHICLE_DENSITY_MULTIPLIER_CAP", "f32->", cap)
    if ok then mark("veh_density_cap", cap ~= 1.0) end
    return ok
end

-- Sets per-frame random & parked vehicle density via VEHICLE::SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME.
function ViseHelpers.set_vehicle_density_this_frame(mult: number): boolean
    if not vise.native.available() or mult < 0.0 then
        return false
    end
    local ok = pcall(vise.native.call, "VEHICLE::SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME", "f32->", mult)
    return ok
end

-- Sets per-frame random vehicle density via VEHICLE::SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME.
function ViseHelpers.set_random_vehicle_density_this_frame(mult: number): boolean
    if not vise.native.available() or mult < 0.0 then
        return false
    end
    local ok = pcall(
        vise.native.call,
        "VEHICLE::SET_RANDOM_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME",
        "f32->",
        mult
    )
    return ok
end

-- Sets per-frame parked vehicle density via VEHICLE::SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME.
function ViseHelpers.set_parked_vehicle_density_this_frame(mult: number): boolean
    if not vise.native.available() or mult < 0.0 then
        return false
    end
    local ok = pcall(
        vise.native.call,
        "VEHICLE::SET_PARKED_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME",
        "f32->",
        mult
    )
    return ok
end

-- Sets per-frame ped density (unclamped 0x06DD5880 -> works for both 0.0 Ghost Town & 3.0 Chaos).
function ViseHelpers.set_ped_density_this_frame(mult: number): boolean
    if not vise.native.available() or mult < 0.0 then
        return false
    end
    local ok = pcall(vise.native.call, "PED::SET_PED_DENSITY_MULTIPLIER_THIS_FRAME", "f32->", mult)
    return ok
end

-- Sets per-frame scenario ped density (clamped [0.0..1.0] because native executes vminss reduction-only).
function ViseHelpers.set_scenario_ped_density_this_frame(mult: number): boolean
    if not vise.native.available() then
        return false
    end
    local clamped = ViseHelpers.clamp(mult, 0.0, 1.0)
    local ok = pcall(
        vise.native.call,
        "PED::SET_SCENARIO_PED_DENSITY_MULTIPLIER_THIS_FRAME",
        "f32->",
        clamped
    )
    return ok
end

-- Per-frame Ghost Town Mode (0x traffic + 0x peds).
function ViseHelpers.apply_ghost_town_this_frame(): boolean
    if not vise.native.available() then
        return false
    end
    local ok1 = ViseHelpers.set_vehicle_density_this_frame(0.0)
    local ok2 = pcall(
        vise.native.call,
        "VEHICLE::_SET_VEHICLE_DENSITY_MULTIPLIER_ON_ROADS_THIS_FRAME",
        "f32->",
        0.0
    )
    local ok3 = ViseHelpers.set_ped_density_this_frame(0.0)
    local ok4 = ViseHelpers.set_scenario_ped_density_this_frame(0.0)
    local ok5 = pcall(
        vise.native.call,
        "PED::_SET_WANDERING_PED_DENSITY_MULTIPLIER_THIS_FRAME",
        "f32->",
        0.0
    )
    return ok1 and ok2 and ok3 and ok4 and ok5
end

-- Per-frame Chaos Traffic & Crowds (default 3.0x): raises persistent vehicle density caps first!
function ViseHelpers.apply_chaos_traffic_this_frame(mult: number?): boolean
    if not vise.native.available() then
        return false
    end
    local m = mult or 3.0
    if m < 0.0 then
        return false
    end
    local ok1 = ViseHelpers.set_vehicle_density_cap(m)
    local ok2 = ViseHelpers.set_vehicle_density_this_frame(m)
    local ok3 = pcall(
        vise.native.call,
        "VEHICLE::_SET_VEHICLE_DENSITY_MULTIPLIER_ON_ROADS_THIS_FRAME",
        "f32->",
        m
    )
    local ok4 = ViseHelpers.set_ped_density_this_frame(m)
    return ok1 and ok2 and ok3 and ok4
end

-- Clears a spherical area using the exact 4-cell 1.0.2.1 MISC::CLEAR_AREA ABI (`v3,f32,u64->`).
function ViseHelpers.clear_area(
    x: number,
    y: number,
    z: number,
    radius: number,
    clear_flags_hex: string?
): boolean
    if not vise.native.available() or radius <= 0.0 then
        return false
    end
    local ok = pcall(
        vise.native.call,
        "MISC::CLEAR_AREA",
        "v3,f32,u64->",
        x,
        y,
        z,
        radius,
        clear_flags_hex or "0x0000000000000000"
    )
    return ok
end

-- Fetches a ped's 16-byte CPedGroup handle via PED::GET_PED_GROUP_INDEX (NEVER PLAYER::GET_PLAYER_GROUP!).
function ViseHelpers.get_ped_group_index(ped: string): string?
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return nil
    end
    local ok, group = pcall(vise.native.call, "PED::GET_PED_GROUP_INDEX", "h->h", ped)
    if not ok or not vise.native.handle_valid(group) then
        return nil
    end
    return group
end

-- Sets a ped as leader of a 16-byte CPedGroup using the exact 5-cell 1.0.2.1 ABI (`h,h,b->`).
function ViseHelpers.set_ped_as_group_leader(
    ped: string,
    group: string,
    force_replace: boolean?
): boolean
    if not vise.native.available() or not vise.native.handle_valid(ped) or not vise.native.handle_valid(group) then
        return false
    end
    local force = if force_replace == nil then true else force_replace
    local ok = pcall(vise.native.call, "PED::SET_PED_AS_GROUP_LEADER", "h,h,b->", ped, group, force)
    return ok
end

-- Adds a ped as a member of a 16-byte CPedGroup (up to 19 members in 1.0.2.1).
function ViseHelpers.set_ped_as_group_member(ped: string, group: string): boolean
    if not vise.native.available() or not vise.native.handle_valid(ped) or not vise.native.handle_valid(group) then
        return false
    end
    local ok = pcall(vise.native.call, "PED::SET_PED_AS_GROUP_MEMBER", "h,h->", ped, group)
    return ok
end

-- Keeps a ped in its group via PCF_NeverLeavesGroup (flag 222; replaces removed SET_PED_NEVER_LEAVES_GROUP).
function ViseHelpers.set_ped_never_leaves_group(ped: string, enabled: boolean): boolean
    return ViseHelpers.set_ped_config_flag(ped, ViseHelpers.PedConfigFlag.NeverLeavesGroup, enabled)
end

-- Sets relationship (AcquaintanceType 0..5) between two 32-bit JOAAT32 relationship groups.
function ViseHelpers.set_relationship_between_groups(
    rel_type: number,
    group1_hash: number,
    group2_hash: number
): boolean
    if not vise.native.available() then
        return false
    end
    local rel = math.floor(rel_type)
    if rel < 0 or rel > 5 or group1_hash == 0 or group2_hash == 0 then
        return false
    end
    if group1_hash == ViseHelpers.RELATIONSHIP_GROUPS.REL_NO_RELATIONSHIP
        or group2_hash == ViseHelpers.RELATIONSHIP_GROUPS.REL_NO_RELATIONSHIP then
        return false
    end
    local ok = pcall(
        vise.native.call,
        "PED::SET_RELATIONSHIP_BETWEEN_GROUPS",
        "i32,u32,u32->",
        rel,
        group1_hash,
        group2_hash
    )
    return ok
end

-- Assigns a ped's active 32-bit JOAAT32 relationship group hash.
function ViseHelpers.set_ped_relationship_group_hash(ped: string, group_hash: number): boolean
    if not vise.native.available() or not vise.native.handle_valid(ped) or group_hash == 0 then
        return false
    end
    local ok = pcall(vise.native.call, "PED::SET_PED_RELATIONSHIP_GROUP_HASH", "h,u32->", ped, group_hash)
    return ok
end

-- Queries a ped's live 32-bit JOAAT32 relationship group hash -> (ok, group_hash).
function ViseHelpers.get_ped_relationship_group_hash(ped: string): (boolean, number)
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return false, 0
    end
    local ok, group_hash = pcall(vise.native.call, "PED::GET_PED_RELATIONSHIP_GROUP_HASH", "h->u32", ped)
    if not ok then
        return false, 0
    end
    return true, group_hash
end

-- Cruise speed and the verified 1.0.2.1 eDrivingFlags wander mask (0x00104083).
-- mode 0 stays in forward gear. TASK::_TASK_VEHICLE_DRIVE_TO_COORD_2 has no skipped cell.
ViseHelpers.AUTO_DRIVE_SPEED = 20.0
ViseHelpers.AUTO_DRIVE_MODE = 0
ViseHelpers.AUTO_DRIVE_FLAGS = 0x104083
ViseHelpers.AUTO_DRIVE_STOP_RANGE = 5.0
ViseHelpers.AUTO_DRIVE_STRAIGHT_DIST = 8.0
ViseHelpers.SPRINT_BLEND_RATIO = 3.0

-- Drives `vehicle` to a world point. Call from vise.on_tick while a waypoint is set.
function ViseHelpers.drive_vehicle_to_coord(
    vehicle: string,
    x: number,
    y: number,
    z: number,
    speed: number?
): boolean
    if not vise.native.available() or not vise.native.handle_valid(vehicle) then
        return false
    end
    if x ~= x or y ~= y or z ~= z then
        return false
    end
    local ok = pcall(
        vise.native.call,
        "TASK::_TASK_VEHICLE_DRIVE_TO_COORD_2",
        "h,v3,f32,i32,i32,f32,f32->",
        vehicle,
        x,
        y,
        z,
        speed or ViseHelpers.AUTO_DRIVE_SPEED,
        ViseHelpers.AUTO_DRIVE_MODE,
        ViseHelpers.AUTO_DRIVE_FLAGS,
        ViseHelpers.AUTO_DRIVE_STOP_RANGE,
        ViseHelpers.AUTO_DRIVE_STRAIGHT_DIST
    )
    return ok
end

-- While `enabled` and the ped is in a valid interior, raises the move-blend cap to sprint.
-- Outside, or when turned off after it was applied, clears the cap.
function ViseHelpers.apply_sprint_indoors(ped: string, enabled: boolean, cap_held: boolean): (boolean, boolean)
    if not vise.native.available() or not vise.native.handle_valid(ped) then
        return false, cap_held
    end
    local interior_valid = false
    if enabled then
        local ok_id, interior_id = pcall(vise.native.call, "INTERIOR::GET_INTERIOR_FROM_ENTITY", "h->i32", ped)
        if ok_id then
            local ok_valid, valid = pcall(vise.native.call, "INTERIOR::IS_VALID_INTERIOR", "i32->b", interior_id)
            interior_valid = ok_valid and valid == true
        end
    end
    if enabled and interior_valid then
        local ok = pcall(
            vise.native.call,
            "PED::SET_PED_MAX_MOVE_BLEND_RATIO",
            "h,f32->",
            ped,
            ViseHelpers.SPRINT_BLEND_RATIO
        )
        return ok, true
    end
    if cap_held then
        local ok = pcall(vise.native.call, "PED::_CLEAR_PED_MAX_MOVE_BLEND_RATIO", "h->", ped)
        return ok, false
    end
    return true, false
end

-- Drops every ambient blocking sphere. The 1.0.2.1 native takes no script cells.
function ViseHelpers.clear_ambient_blocking_spheres(): boolean
    if not vise.native.available() then
        return false
    end
    local ok = pcall(vise.native.call, "PLAYER::_REMOVE_ALL_AMBIENT_BLOCKING_SPHERES", "->")
    return ok
end

-- ============================================================================
-- Tracked Async Entity Spawning (VI 1.0.2.1, VISE #435)
-- ============================================================================

-- State codes returned by VISE::_CREATE_RESULT (u32->i32,h).
ViseHelpers.TrackedSpawnState = {
    UNKNOWN = 0,
    PENDING = 1,
    READY = 2,
    FAILED = 3,
}

ViseHelpers.DEFAULT_TRACKED_SPAWN_TIMEOUT_SEC = 10.0

local function resolve_model_hash64(model: string): string?
    if type(model) ~= "string" or #model == 0 then
        return nil
    end
    if string.match(model, "^0[xX][0-9a-fA-F]+$") then
        return model
    end
    return ViseHelpers.model_hash64(model)
end

-- Returns true if the tracked-spawn built-in natives are registered on this host.
function ViseHelpers.tracked_spawn_available(): boolean
    if not vise.native.available() then
        return false
    end
    local ok, resolved = pcall(vise.native.resolve, "VISE::_CREATE_RESULT")
    return ok and resolved ~= nil
end

-- Starts a tracked async ped spawn -> non-zero request ID, or 0 if refused.
function ViseHelpers.create_ped_tracked(
    model: string,
    x: number,
    y: number,
    z: number,
    heading_rad: number?
): number
    if not vise.native.available() then
        return 0
    end
    local hash64 = resolve_model_hash64(model)
    if not hash64 or x ~= x or y ~= y or z ~= z then
        return 0
    end
    local hdg = if type(heading_rad) == "number" and heading_rad == heading_rad then heading_rad else 0.0
    local ok, req = pcall(
        vise.native.call,
        "VISE::_CREATE_PED_TRACKED",
        "u64,v3,f32->u32",
        hash64,
        x,
        y,
        z,
        hdg
    )
    if not ok or type(req) ~= "number" or req == 0 then
        return 0
    end
    owned_tracked_spawns[req] = true
    ensure_unload()
    return req
end

-- Starts a tracked async vehicle spawn -> non-zero request ID, or 0 if refused.
function ViseHelpers.create_vehicle_tracked(
    model: string,
    x: number,
    y: number,
    z: number,
    heading_rad: number?
): number
    if not vise.native.available() then
        return 0
    end
    local hash64 = resolve_model_hash64(model)
    if not hash64 or x ~= x or y ~= y or z ~= z then
        return 0
    end
    local hdg = if type(heading_rad) == "number" and heading_rad == heading_rad then heading_rad else 0.0
    local ok, req = pcall(
        vise.native.call,
        "VISE::_CREATE_VEHICLE_TRACKED",
        "u64,v3,f32->u32",
        hash64,
        x,
        y,
        z,
        hdg
    )
    if not ok or type(req) ~= "number" or req == 0 then
        return 0
    end
    owned_tracked_spawns[req] = true
    ensure_unload()
    return req
end

-- Starts a tracked async object spawn -> non-zero request ID, or 0 if refused.
function ViseHelpers.create_object_tracked(
    model: string,
    x: number,
    y: number,
    z: number,
    dynamic: boolean?
): number
    if not vise.native.available() then
        return 0
    end
    local hash64 = resolve_model_hash64(model)
    if not hash64 or x ~= x or y ~= y or z ~= z then
        return 0
    end
    local is_dynamic = if dynamic == nil then true else dynamic == true
    local ok, req = pcall(
        vise.native.call,
        "VISE::_CREATE_OBJECT_TRACKED",
        "u64,v3,b->u32",
        hash64,
        x,
        y,
        z,
        is_dynamic
    )
    if not ok or type(req) ~= "number" or req == 0 then
        return 0
    end
    owned_tracked_spawns[req] = true
    ensure_unload()
    return req
end

-- Polls a tracked spawn request -> (state, entity_handle_or_nil).
-- state: 0=unknown/released, 1=pending, 2=ready, 3=failed.
function ViseHelpers.create_result(request_id: number): (number, string?)
    if not vise.native.available() or type(request_id) ~= "number" or request_id <= 0 then
        return ViseHelpers.TrackedSpawnState.UNKNOWN, nil
    end
    local ok, state, handle = pcall(vise.native.call, "VISE::_CREATE_RESULT", "u32->i32,h", request_id)
    if not ok or type(state) ~= "number" then
        return ViseHelpers.TrackedSpawnState.UNKNOWN, nil
    end
    if state == ViseHelpers.TrackedSpawnState.READY and vise.native.handle_valid(handle) then
        return state, handle
    end
    return state, nil
end

-- Releases a tracked spawn request ID without deleting the spawned entity.
function ViseHelpers.create_release(request_id: number): boolean
    if type(request_id) ~= "number" or request_id <= 0 then
        return false
    end
    owned_tracked_spawns[request_id] = nil
    if not vise.native.available() then
        return false
    end
    local ok, released = pcall(vise.native.call, "VISE::_CREATE_RELEASE", "u32->b", request_id)
    return ok and released == true
end

-- Wraps a tracked spawn request ID in an auto-releasing, timeout-guarded poll handle.
-- Call `task:poll(dt)` from vise.on_tick; it returns `(status, entity_handle_or_nil)` where
-- status is `"pending" | "ready" | "failed" | "timeout" | "released"`.
function ViseHelpers.new_tracked_spawn(request_id: number, timeout_sec: number?): any
    if type(request_id) ~= "number" or request_id <= 0 then
        return nil
    end
    local limit = if type(timeout_sec) == "number" and timeout_sec > 0.0
        then timeout_sec
        else ViseHelpers.DEFAULT_TRACKED_SPAWN_TIMEOUT_SEC

    local task = {
        id = request_id,
        timeout = limit,
        elapsed = 0.0,
        done = false,
        status = "pending",
        entity = nil :: string?,
    }

    function task:release(): boolean
        if self.done and self.id == 0 then
            return false
        end
        local rid = self.id
        self.id = 0
        self.done = true
        if self.status == "pending" then
            self.status = "released"
        end
        if rid > 0 then
            return ViseHelpers.create_release(rid)
        end
        return false
    end

    function task:poll(dt: number?): (string, string?)
        if self.done then
            return self.status, self.entity
        end
        if type(dt) == "number" and dt > 0.0 and dt == dt then
            self.elapsed += dt
        end
        local state, handle = ViseHelpers.create_result(self.id)
        if state == ViseHelpers.TrackedSpawnState.READY and handle ~= nil then
            self.entity = handle
            self.status = "ready"
            self.done = true
            local rid = self.id
            self.id = 0
            ViseHelpers.create_release(rid)
            return "ready", handle
        elseif state == ViseHelpers.TrackedSpawnState.FAILED then
            self.status = "failed"
            self.done = true
            local rid = self.id
            self.id = 0
            ViseHelpers.create_release(rid)
            return "failed", nil
        elseif state == ViseHelpers.TrackedSpawnState.UNKNOWN then
            self.status = "released"
            self.done = true
            owned_tracked_spawns[self.id] = nil
            self.id = 0
            return "released", nil
        elseif self.elapsed >= self.timeout then
            self.status = "timeout"
            self.done = true
            local rid = self.id
            self.id = 0
            ViseHelpers.create_release(rid)
            return "timeout", nil
        end
        return "pending", nil
    end

    return task
end

-- Starts a tracked ped spawn and returns a polled TrackedSpawnTask (auto-releases on completion/timeout/unload).
function ViseHelpers.spawn_ped_tracked(
    model: string,
    x: number,
    y: number,
    z: number,
    heading_rad: number?,
    timeout_sec: number?
): any
    local req = ViseHelpers.create_ped_tracked(model, x, y, z, heading_rad)
    if req == 0 then
        return nil
    end
    return ViseHelpers.new_tracked_spawn(req, timeout_sec)
end

-- Starts a tracked vehicle spawn and returns a polled TrackedSpawnTask (auto-releases on completion/timeout/unload).
function ViseHelpers.spawn_vehicle_tracked(
    model: string,
    x: number,
    y: number,
    z: number,
    heading_rad: number?,
    timeout_sec: number?
): any
    local req = ViseHelpers.create_vehicle_tracked(model, x, y, z, heading_rad)
    if req == 0 then
        return nil
    end
    return ViseHelpers.new_tracked_spawn(req, timeout_sec)
end

-- Starts a tracked object spawn and returns a polled TrackedSpawnTask (auto-releases on completion/timeout/unload).
function ViseHelpers.spawn_object_tracked(
    model: string,
    x: number,
    y: number,
    z: number,
    dynamic: boolean?,
    timeout_sec: number?
): any
    local req = ViseHelpers.create_object_tracked(model, x, y, z, dynamic)
    if req == 0 then
        return nil
    end
    return ViseHelpers.new_tracked_spawn(req, timeout_sec)
end

-- Coroutine helper (call inside a coroutine tick): waits via WAIT(0) until `request_id`
-- resolves or `max_frames` (default 180) elapse, always releasing the request ID.
-- Returns `(ok, entity_handle_or_nil, status)`.
function ViseHelpers.await_tracked_spawn(
    request_id: number,
    max_frames: number?
): (boolean, string?, string)
    if type(request_id) ~= "number" or request_id <= 0 then
        return false, nil, "invalid"
    end
    local budget = if type(max_frames) == "number" and max_frames >= 1 then math.floor(max_frames) else 180
    for _ = 1, budget do
        local state, handle = ViseHelpers.create_result(request_id)
        if state == ViseHelpers.TrackedSpawnState.READY and handle ~= nil then
            ViseHelpers.create_release(request_id)
            return true, handle, "ready"
        elseif state == ViseHelpers.TrackedSpawnState.FAILED then
            ViseHelpers.create_release(request_id)
            return false, nil, "failed"
        elseif state == ViseHelpers.TrackedSpawnState.UNKNOWN then
            owned_tracked_spawns[request_id] = nil
            return false, nil, "released"
        end
        WAIT(0)
    end
    ViseHelpers.create_release(request_id)
    return false, nil, "timeout"
end

-- Idempotently cleans up cameras, tracked spawn handles, and persistent overrides created via this module instance.
function ViseHelpers.cleanup(): boolean
    local cams, tracked_ids, exp_idxs, fire_idxs, snap = {}, {}, {}, {}, {}
    for cam in pairs(owned_cams) do table.insert(cams, cam) end
    for req in pairs(owned_tracked_spawns) do table.insert(tracked_ids, req) end
    for idx in pairs(dirty_exp) do table.insert(exp_idxs, idx) end
    for idx in pairs(dirty_fire) do table.insert(fire_idxs, idx) end
    for k in pairs(dirty) do snap[k] = true end
    table.clear(owned_cams)
    table.clear(owned_tracked_spawns)
    table.clear(dirty_exp)
    table.clear(dirty_fire)
    table.clear(dirty)
    if not vise.native.available() then return false end
    for _, req in ipairs(tracked_ids) do ViseHelpers.create_release(req) end
    if snap.script_cams or #cams > 0 then ViseHelpers.render_script_cams(false, false, 0, true, false, 0) end
    for _, cam in ipairs(cams) do ViseHelpers.destroy_cam(cam, false) end
    if snap.load_scene then ViseHelpers.load_scene_stop() end
    if snap.weather then ViseHelpers.set_weather(nil) end
    if snap.time_scale then ViseHelpers.set_time_scale(1.0) end
    if snap.minimap then ViseHelpers.set_show_minimap_override(true) end
    if snap.wind then ViseHelpers.set_wind_speed(-1.0) end
    if snap.puddle then ViseHelpers.set_puddle_level_override(-1.0) end
    if snap.beaufort then ViseHelpers.override_ocean_beaufort_scale(-1, false) end
    if snap.water_offset then ViseHelpers.set_global_water_height_offset(0.0) end
    if snap.wave_scaler then ViseHelpers.set_calmed_wave_height_scaler(1.0) end
    if snap.veh_density_cap then ViseHelpers.set_vehicle_density_cap(1.0) end
    for _, idx in ipairs(exp_idxs) do ViseHelpers.set_explosive_ammo_cheat(false, idx) end
    for _, idx in ipairs(fire_idxs) do ViseHelpers.set_fire_ammo_cheat(false, idx) end
    return true
end

function ViseHelpers.register_unload_cleanup(): boolean
    ensure_unload()
    return unload_registered
end

-- Lightweight init check when loaded standalone in offline demo/watch hosts.
if vise and vise.log then
    if not vise.native.available() then
        vise.log("vise_helpers: loaded in offline mode (model_hash64('banshee')=" .. ViseHelpers.model_hash64("banshee") .. ")")
    else
        vise.log("vise_helpers: SDK helper library ready")
    end
end

return ViseHelpers
