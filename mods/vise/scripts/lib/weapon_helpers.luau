--!strict
-- VISE Weapon Info & Verified Field Helper Module (`scripts/lib/weapon_helpers.luau`)
-- Pure-Luau wrapper for the 6 `VISE::_WEAPON_INFO_*` built-in natives backed by
-- VISE's binary-verified VI 1.0.2.1 weapon catalog & CWeaponInfoSpec accessors.
-- Loadable via `local Weapon = require("weapon_helpers")`.
--
-- Threading Contract:
--   * All native-calling functions MUST only be called inside `vise.on_tick`
--     (or `vise.on_unload` for "reload"/"removed").
--   * Every function degrades gracefully when the weapon natives are unavailable.

local WeaponHelpers = {}

-- Binary-verified 1.0.2.1 CWeaponInfo / CWeaponInfoSpec field hashes
-- (exact case-insensitive JOAAT32 constants from `core/include/vise/pose_weapon_natives.hpp`).
WeaponHelpers.FIELDS = {
    GROUP_HASH = 0x31A9E426,         -- spec + 0x2C (u32, rw): GROUP_*
    CARRY_CLASS = 0x42CC7C4B,        -- spec + 0x30 (u32, rw): 1 = class-1, 2 = shortarm, 3 = longarm
    INFINITE_AMMO_FLAG = 0x1592A493, -- spec + 0x208 (u32, rw): checked by SET_PED_INFINITE_AMMO
    WEAPON_FLAGS = 0xFC7124C4,       -- spec + 0x348 (u32, rw): bit 10 longarm/shortarm, 0x410 handedness
    SUBLETHAL = 0x18DFD508,          -- spec + 0x362 bit 5 (u8 bit, rw: 0 or 1)
    DEFAULT_AMMO = 0xE66BD2F8,       -- info + 0x110 -> slots[0] + 0x28 -> ammo + 0x20 (u32, ro)
    AMMO_SLOT_COUNT = 0xDA5756D2,    -- info + 0x118 (u16, ro)
}

WeaponHelpers.CARRY_CLASS = {
    CLASS_1 = 1,
    SHORTARM = 2,
    LONGARM = 3,
}

export type WeaponHooks = {
    available: (() -> boolean)?,
    resolve: ((name: string) -> any)?,
    call: ((name: string, sig: string, ...any) -> ...any)?,
}

-- Optional override hooks for offline testing or custom wrappers.
WeaponHelpers.hooks = {} :: WeaponHooks

local function is_finite(v: any): boolean
    return type(v) == "number" and v == v and v ~= math.huge and v ~= -math.huge
end

local function native_available(): boolean
    local hook = WeaponHelpers.hooks.available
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
    local resolve_hook = WeaponHelpers.hooks.resolve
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

local function invoke(name: string, sig: string, ...: any): (boolean, ...any)
    local call_hook = WeaponHelpers.hooks.call
    if type(call_hook) == "function" then
        return pcall(call_hook, name, sig, ...)
    end
    return pcall(vise.native.call, name, sig, ...)
end

local function hash_string_u32(text: string): number?
    if #text == 0 then
        return nil
    end
    if type(vise) == "table" and type(vise.joaat) == "function" then
        local ok, h = pcall(vise.joaat, text)
        if ok and is_finite(h) and (h :: number) ~= 0 then
            return bit32.band(math.floor(h :: number), 0xFFFFFFFF)
        end
    end
    return nil
end

local function resolve_u32_hash(value: string | number): number?
    if type(value) == "number" then
        if not is_finite(value) then
            return nil
        end
        local u = bit32.band(math.floor(value), 0xFFFFFFFF)
        if u == 0 then
            return nil
        end
        return u
    end
    if type(value) == "string" then
        return hash_string_u32(value)
    end
    return nil
end

local function resolve_field_hash(field_or_hash: string | number): number?
    if type(field_or_hash) == "string" then
        local named = (WeaponHelpers.FIELDS :: { [string]: number })[string.upper(field_or_hash)]
        if named ~= nil then
            return named
        end
    end
    return resolve_u32_hash(field_or_hash)
end

-- Returns true when the host exposes VISE's `VISE::_WEAPON_INFO_*` natives.
function WeaponHelpers.available(): boolean
    return has_native("VISE::_WEAPON_INFO_COUNT")
end

-- Returns the number of weapons registered in the live 1.0.2.1 weapon catalog (0 if unavailable).
function WeaponHelpers.count(): number
    if not has_native("VISE::_WEAPON_INFO_COUNT") then
        return 0
    end
    local ok, count = invoke("VISE::_WEAPON_INFO_COUNT", "->i32")
    if not ok or type(count) ~= "number" or count < 0 then
        return 0
    end
    return math.floor(count)
end

-- Returns the u32 weapon hash at 0-based `index` in the catalog (0 on invalid/out-of-range).
function WeaponHelpers.hash_at(index: number): number
    if not has_native("VISE::_WEAPON_INFO_HASH_AT") then
        return 0
    end
    if not is_finite(index) or index < 0 then
        return 0
    end
    local ok, hash = invoke("VISE::_WEAPON_INFO_HASH_AT", "i32->u32", math.floor(index))
    if not ok or type(hash) ~= "number" then
        return 0
    end
    return bit32.band(math.floor(hash), 0xFFFFFFFF)
end

-- Enumerates all non-zero registered weapon hashes in the live catalog.
function WeaponHelpers.list(): { number }
    local out: { number } = {}
    local total = WeaponHelpers.count()
    if total <= 0 or not has_native("VISE::_WEAPON_INFO_HASH_AT") then
        return out
    end
    for i = 0, total - 1 do
        local h = WeaponHelpers.hash_at(i)
        if h ~= 0 then
            table.insert(out, h)
        end
    end
    return out
end

-- Reads a verified u32 field on `weapon_or_hash` (name string or u32 hash).
-- `field_or_hash` accepts `Weapon.FIELDS.*` values, field names (e.g. "CARRY_CLASS"
-- or "carry_class"), or raw u32 JOAAT32 hashes. Returns `nil` if unavailable or absent.
function WeaponHelpers.get_u32(
    weapon_or_hash: string | number,
    field_or_hash: string | number
): number?
    if not has_native("VISE::_WEAPON_INFO_GET_U32") then
        return nil
    end
    local whash = resolve_u32_hash(weapon_or_hash)
    local fhash = resolve_field_hash(field_or_hash)
    if whash == nil or fhash == nil then
        return nil
    end
    local ok, found, val = invoke("VISE::_WEAPON_INFO_GET_U32", "u32,u32->b,u32", whash, fhash)
    if not ok or found ~= true or type(val) ~= "number" then
        return nil
    end
    return bit32.band(math.floor(val), 0xFFFFFFFF)
end

-- Writes a verified writable u32 field on `weapon_or_hash` (records stock value automatically
-- on first write for later reset). Returns true on success.
function WeaponHelpers.set_u32(
    weapon_or_hash: string | number,
    field_or_hash: string | number,
    value: number
): boolean
    if not has_native("VISE::_WEAPON_INFO_SET_U32") then
        return false
    end
    local whash = resolve_u32_hash(weapon_or_hash)
    local fhash = resolve_field_hash(field_or_hash)
    if whash == nil or fhash == nil or not is_finite(value) then
        return false
    end
    local uval = bit32.band(math.floor(value), 0xFFFFFFFF)
    local ok, res = invoke("VISE::_WEAPON_INFO_SET_U32", "u32,u32,u32->b", whash, fhash, uval)
    return ok and res == true
end

-- Restores a single modified field on `weapon_or_hash` back to its recorded stock value.
function WeaponHelpers.reset(
    weapon_or_hash: string | number,
    field_or_hash: string | number
): boolean
    if not has_native("VISE::_WEAPON_INFO_RESET") then
        return false
    end
    local whash = resolve_u32_hash(weapon_or_hash)
    local fhash = resolve_field_hash(field_or_hash)
    if whash == nil or fhash == nil then
        return false
    end
    local ok, res = invoke("VISE::_WEAPON_INFO_RESET", "u32,u32->b", whash, fhash)
    return ok and res == true
end

-- Restores all modified fields on `weapon_or_hash` (or across ALL weapons when omitted).
function WeaponHelpers.reset_all(weapon_or_hash: (string | number)?): boolean
    if not has_native("VISE::_WEAPON_INFO_RESET_ALL") then
        return false
    end
    local whash = 0
    if weapon_or_hash ~= nil then
        local resolved = resolve_u32_hash(weapon_or_hash)
        if resolved == nil then
            return false
        end
        whash = resolved
    end
    local ok, res = invoke("VISE::_WEAPON_INFO_RESET_ALL", "u32->b", whash)
    return ok and res == true
end

return WeaponHelpers
