-- VISE DevBridge Game-State Inspection Library (`scripts/lib/debug_inspect.luau`)
-- Provides compact, JSON-serializable inspection snapshots for live debugging
-- over DevBridge (`require("debug_inspect")`).
--
-- All native names and ABI signatures below are verified against VI 1.0.2.1
-- (`profiles/natives.1.0.2.1.json` and `sdk/luau/vise.d.luau`).
-- Native-calling functions must be invoked on the script tick thread (including
-- `vise_luau_dev_eval`, which executes on the tick thread).

local inspect = {}

-- Offline tests cannot replace vise.native or vise.anim: the host freezes that table.
-- nil uses the live globals.
inspect.hooks = {
    native = nil :: any,
    anim = nil :: any,
}

local function native_api(): any
    if inspect.hooks.native ~= nil then
        return inspect.hooks.native
    end
    if type(vise) == "table" then
        return vise.native
    end
    return nil
end

local function anim_api(): any
    if inspect.hooks.anim ~= nil then
        return inspect.hooks.anim
    end
    if type(vise) == "table" then
        return vise.anim
    end
    return nil
end

local function handle_to_hex(handle: any): string?
    if type(handle) == "number" then
        return string.format("0x%X", handle)
    end
    if type(handle) ~= "string" or #handle == 0 then
        return nil
    end
    local parts: { string } = table.create(#handle)
    for i = 1, #handle do
        parts[i] = string.format("%02X", string.byte(handle, i))
    end
    return "0x" .. table.concat(parts)
end

local function safe_call(name: string, sig: string, ...: any): (boolean, ...any)
    local native = native_api()
    if type(native) ~= "table" or type(native.call) ~= "function" then
        return false, "vise.native.call unavailable"
    end
    return pcall(native.call, name, sig, ...)
end

-- Safe pcall wrapper around vise.native.call returning a JSON-serializable table:
--   { ok = boolean, results = { ... }, error = string }
function inspect.probe_native(name: string, ...: any): { [string]: any }
    if type(name) ~= "string" or #name == 0 then
        return {
            ok = false,
            results = {},
            error = "native name must be a non-empty string",
        }
    end
    local native = native_api()
    if type(native) ~= "table" or type(native.call) ~= "function" then
        return {
            ok = false,
            results = {},
            error = "vise.native.call unavailable",
        }
    end
    local packed = table.pack(pcall(native.call, name, ...))
    if packed[1] == true then
        local results: { any } = {}
        for i = 2, packed.n do
            results[i - 1] = packed[i]
        end
        return {
            ok = true,
            results = results,
            error = "",
        }
    end
    return {
        ok = false,
        results = {},
        error = tostring(packed[2]),
    }
end

-- Returns a JSON-serializable snapshot of the local player ped:
--   ped handle (hex), coords, heading, model, health, max_health,
--   in_vehicle, vehicle, wanted_level, alive.
function inspect.player(): { [string]: any }
    local native = native_api()
    if type(native) ~= "table" or type(native.available) ~= "function" or not native.available() then
        return {
            ok = false,
            natives_available = false,
            error = "natives unavailable",
        }
    end

    local ok_ped, ped = safe_call("PLAYER::PLAYER_PED_ID", "->h")
    if not ok_ped or not native.handle_valid(ped) then
        return {
            ok = false,
            natives_available = true,
            exists = false,
            error = if ok_ped then "invalid player ped handle" else tostring(ped),
        }
    end

    local ok_exists, exists_val = safe_call("ENTITY::DOES_ENTITY_EXIST", "h->b", ped)
    local exists = ok_exists and exists_val == true

    local coords: { [string]: number }? = nil
    local ok_pos, px, py, pz = safe_call("ENTITY::GET_ENTITY_COORDS", "h,b->v3", ped, true)
    if ok_pos and type(px) == "number" and type(py) == "number" and type(pz) == "number" then
        coords = { x = px, y = py, z = pz }
    end

    local ok_hdg, heading_val = safe_call("ENTITY::GET_ENTITY_HEADING", "h->f32", ped)
    local heading = if ok_hdg and type(heading_val) == "number" then heading_val else nil

    local ok_model, model_val = safe_call("ENTITY::GET_ENTITY_MODEL", "h->u64", ped)
    local model = if ok_model then model_val else nil

    local ok_hp, hp_val = safe_call("ENTITY::GET_ENTITY_HEALTH", "h->i32", ped)
    local health = if ok_hp and type(hp_val) == "number" then hp_val else nil

    local ok_mhp, mhp_val = safe_call("ENTITY::GET_ENTITY_MAX_HEALTH", "h,b->i32", ped, false)
    local max_health = if ok_mhp and type(mhp_val) == "number" then mhp_val else nil

    local ok_in_veh, in_veh_val = safe_call("PED::IS_PED_IN_ANY_VEHICLE", "h,b,b,b->b", ped, false, false, false)
    local in_vehicle = ok_in_veh and in_veh_val == true

    local vehicle_hex: string? = nil
    if in_vehicle then
        local ok_veh, veh = safe_call("PED::GET_VEHICLE_PED_IS_USING", "h,b->h", ped, false)
        if ok_veh and native.handle_valid(veh) then
            vehicle_hex = handle_to_hex(veh)
        end
    end

    local ok_wl, wl_val = safe_call("PLAYER::GET_PLAYER_WANTED_LEVEL", "h->i32", ped)
    local wanted_level = if ok_wl and type(wl_val) == "number" then wl_val else nil

    local ok_dead, dead_val = safe_call("ENTITY::IS_ENTITY_DEAD", "h->b", ped)
    local alive = if ok_dead then (dead_val ~= true) else nil

    return {
        ok = true,
        natives_available = true,
        ped = handle_to_hex(ped),
        exists = exists,
        coords = coords,
        heading = heading,
        model = model,
        health = health,
        max_health = max_health,
        in_vehicle = in_vehicle,
        vehicle = vehicle_hex,
        wanted_level = wanted_level,
        alive = alive,
    }
end

-- Checks animation dictionary/clip state, custom streamed packs, and pose FK availability.
function inspect.anim(dict: (string | number)?, clip: (string | number)?): { [string]: any }
    local anim = anim_api()
    local has_anim = type(anim) == "table"
    if not has_anim then
        return {
            ok = false,
            error = "vise.anim unavailable",
        }
    end

    local dict_hash: number? = nil
    local clip_hash: number? = nil
    local dict_exists = false
    local has_dict_loaded = false
    local is_playing = false

    if dict ~= nil then
        local ok_dh, dh = pcall(anim.hash, dict)
        if ok_dh and type(dh) == "number" then
            dict_hash = dh
        end
        local ok_ex, ex = pcall(anim.dict_exists, dict)
        if ok_ex then
            dict_exists = ex == true
        end
        local ok_ld, ld = pcall(anim.has_dict_loaded, dict)
        if ok_ld then
            has_dict_loaded = ld == true
        end
    end

    if clip ~= nil then
        local ok_ch, ch = pcall(anim.hash, clip)
        if ok_ch and type(ch) == "number" then
            clip_hash = ch
        end
    end

    local native = native_api()
    if dict ~= nil and clip ~= nil and type(native) == "table" and type(native.available) == "function" and native.available() then
        local ok_ped, ped = safe_call("PLAYER::PLAYER_PED_ID", "->h")
        if ok_ped and native.handle_valid(ped) then
            local ok_pl, pl = pcall(anim.is_playing, ped, dict, clip)
            if ok_pl then
                is_playing = pl == true
            end
        end
    end

    local custom_packs: { any } = {}
    if type(anim.list_custom) == "function" then
        local ok_list, list = pcall(anim.list_custom)
        if ok_list and type(list) == "table" then
            custom_packs = list
        end
    end

    local custom_match: any = nil
    if dict ~= nil then
        for _, entry in ipairs(custom_packs) do
            if type(entry) == "table" then
                if (type(dict) == "string" and entry.name == dict)
                    or (dict_hash ~= nil and entry.hash32 == dict_hash)
                then
                    custom_match = entry
                    break
                end
            end
        end
    end

    local pose_available = false
    if type(anim.pose) == "table" and type(anim.pose.is_available) == "function" then
        local ok_pose, avail = pcall(anim.pose.is_available)
        if ok_pose then
            pose_available = avail == true
        end
    end

    return {
        ok = true,
        dict = dict,
        clip = clip,
        dict_hash = dict_hash,
        clip_hash = clip_hash,
        dict_exists = dict_exists,
        has_dict_loaded = has_dict_loaded,
        is_playing = is_playing,
        pose_available = pose_available,
        custom_pack_count = #custom_packs,
        custom_packs = custom_packs,
        custom_match = custom_match,
    }
end

-- Returns VISE runtime environment, capabilities, and telemetry summary.
function inspect.env(): { [string]: any }
    if type(vise) ~= "table" then
        return {
            ok = false,
            error = "vise global unavailable",
        }
    end

    local ver = if type(vise.version) == "function" then vise.version() else {}
    local platform = if type(vise.platform) == "function" then vise.platform() else "unknown"
    local version_str = if type(ver.version) == "string" then ver.version else "unknown"
    local abi_major = if type(ver.abi_major) == "number" then ver.abi_major else 0
    local abi_minor = if type(ver.abi_minor) == "number" then ver.abi_minor else 0
    local engine = if type(ver.engine) == "string" then ver.engine else "luau"

    local game_ui_available = false
    local game_ui_status = "unavailable"
    if type(vise.gameui) == "table" then
        if type(vise.gameui.available) == "function" then
            local ok_ui, avail = pcall(vise.gameui.available)
            if ok_ui then
                game_ui_available = avail == true
            end
        end
        if type(vise.gameui.status) == "function" then
            local ok_st, st = pcall(vise.gameui.status)
            if ok_st and type(st) == "string" then
                game_ui_status = st
            end
        end
    end

    local pose_available = false
    local custom_anim_packs = 0
    local anim = anim_api()
    if type(anim) == "table" then
        if type(anim.pose) == "table" and type(anim.pose.is_available) == "function" then
            local ok_pose, avail = pcall(anim.pose.is_available)
            if ok_pose then
                pose_available = avail == true
            end
        end
        if type(anim.list_custom) == "function" then
            local ok_list, list = pcall(anim.list_custom)
            if ok_list and type(list) == "table" then
                custom_anim_packs = #list
            end
        end
    end

    local native = native_api()
    local natives_available = type(native) == "table"
        and type(native.available) == "function"
        and native.available() == true

    local stats: any = nil
    if type(vise.stats) == "function" then
        local ok_stats, st = pcall(vise.stats)
        if ok_stats and type(st) == "table" then
            stats = st
        end
    end

    return {
        ok = true,
        version = version_str,
        build = string.format("%s-%s-abi%d.%d", engine, platform, abi_major, abi_minor),
        abi_major = abi_major,
        abi_minor = abi_minor,
        engine = engine,
        platform = platform,
        natives_available = natives_available,
        game_ui_available = game_ui_available,
        game_ui_status = game_ui_status,
        pose_available = pose_available,
        custom_anim_packs = custom_anim_packs,
        stats = stats,
    }
end

return inspect
