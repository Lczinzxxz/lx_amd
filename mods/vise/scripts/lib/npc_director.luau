--!strict
-- VISE Living NPC Spawner & Behavior Director (`scripts/lib/npc_director.luau`)
--
-- Clean-room MIT helper for spawning and managing reactive ambient/mission NPCs
-- on VI 1.0.2.1 (VISE C ABI 1.1):
--   * Model request / load wait / guaranteed release hygiene (`request_model`, `release_model`)
--   * Safe ped spawning via `VISE::_CREATE_PED` with ground-Z snap, visibility restore,
--     optional mission-entity claim, and reactive defaults (`block_non_temp_events = false`)
--   * Both coroutine (`spawn_ped` / `director:spawn`) and non-blocking tick-driven
--     (`director:spawn_async` + `director:tick(dt)`) spawn workflows
--   * Guarded behavior presets (`set_ambient_wander`, `set_scenario`, `set_combat_target`,
--     `set_flee_from_player`, `give_loadout`, `clear_tasks`) that fail gracefully without throwing
--   * Scoped group tracker (`Director.new()`) that cleanly deletes or releases spawned peds
--     on mission completion, abort, or `vise.on_unload`
--
-- Threading Contract:
--   * All spawn, tasking, tick, and cleanup functions call game natives and MUST be called
--     inside `vise.on_tick`.
--   * `director:count()` and `director:pending_count()` are safe to read inside `vise.ui.*`.
--
-- Quick start:
--   local NpcDirector = require("npc_director")
--   local cast = NpcDirector.Director.new()
--   cast:spawn_async({
--       model = "a_m_y_skater_01",
--       x = 120.0, y = -440.0, z = 14.0,
--       behavior = "wander",
--   }, function(ped, err)
--       if ped then
--           vise.log("Spawned living NPC!")
--       end
--   end)
--   vise.on_tick(function(dt)
--       cast:tick(dt)
--   end)

local WorldNav = require("world_nav")

local NpcDirector = {}

local ZERO_HANDLE = string.rep("\0", 16)
local DEFAULT_MODEL_TIMEOUT_MS = 2500
local DEFAULT_SPAWN_TIMEOUT_MS = 3500
local DEFAULT_SEARCH_RADIUS = 8.0
local POLL_STEP_MS = 50

-- Verified VI 1.0.2.1 64-bit ped model hashes (MurmurHash3_x64_128 low 64 bits).
NpcDirector.PED_MODEL_HASHES = {
    a_m_y_skater_01 = "0x4BEC7AD8E68C98D3",
    player_zero = "0xC2EF4E3028B7EF11",
    player_one = "0x0D55AC9A19F4487A",
}

-- Verified VI 1.0.2.1 weapon loadout & add-reason JOAAT32 hashes.
NpcDirector.LOADOUTS = {
    POLICE_OFFICER = 0xADBC0C67, -- lo_police_officer
    REASON_LOADOUT = 0x066532DD, -- LoadOut
}

export type BehaviorPreset = "wander" | "scenario" | "combat_player" | "flee_player" | "none"

export type SpawnOpts = {
    model: string,
    x: number,
    y: number,
    z: number,
    heading: number?,
    snap_ground: boolean?,
    invincible: boolean?,
    block_non_temp_events: boolean?,
    mission_entity: boolean?,
    visible: boolean?,
    search_radius: number?,
    async_candidates: ((x: number, y: number, z: number, radius: number) -> { string })?,
    timeout_ms: number?,
    tag: string?,
    behavior: BehaviorPreset?,
    scenario: (string | number)?,
    wander_radius: number?,
    loadout: (string | number)?,
    loadout_reason: number?,
}

export type WanderOpts = {
    x: number?,
    y: number?,
    z: number?,
    radius: number?,
    min_length: number?,
    time_between_walks: number?,
    keep_blocking: boolean?,
}

export type ScenarioOpts = {
    duration_ms: number?,
    play_enter_anim: boolean?,
    keep_blocking: boolean?,
}

export type CombatOpts = {
    combat_flags: number?,
    threat_response: number?,
}

export type DirectorOpts = {
    auto_cleanup_on_unload: boolean?,
    default_cleanup_mode: ("delete" | "release")?,
    prune_dead_on_tick: boolean?,
}

-- Optional test/host hooks for deterministic offline testing without live game natives.
NpcDirector.hooks = {
    resolve_model = nil :: ((model: string) -> string)?,
    request_model = nil :: ((hash64: string) -> boolean)?,
    has_model_loaded = nil :: ((hash64: string) -> boolean)?,
    release_model = nil :: ((hash64: string) -> boolean)?,
    create_ped = nil :: ((hash64: string, x: number, y: number, z: number, heading: number) -> boolean)?,
    find_spawned_ped = nil :: ((x: number, y: number, z: number, radius: number, hash64: string) -> string?)?,
    entity_exists = nil :: ((handle: string) -> boolean)?,
    entity_dead = nil :: ((handle: string) -> boolean)?,
    delete_ped = nil :: ((handle: string) -> boolean)?,
    release_ped = nil :: ((handle: string) -> boolean)?,
    player_ped = nil :: (() -> string?)?,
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

local function make_handle_buffer(handle: string): buffer
    local b = buffer.create(16)
    buffer.writestring(b, 0, handle, 16)
    return b
end

local function joaat_or_u32(val: string | number): number?
    if type(val) == "number" then
        if is_finite(val) then
            return math.floor(val)
        end
        return nil
    end
    if type(val) == "string" and #val > 0 then
        if type(vise) == "table" and type(vise.joaat) == "function" then
            local ok, h = pcall(vise.joaat, val)
            if ok and type(h) == "number" then
                return h
            end
        end
    end
    return nil
end

local function normalize_hash64(v: unknown): string?
    if type(v) == "string" then
        local s = v :: string
        if string.match(s, "^0[xX][0-9A-Fa-f]+$") ~= nil then
            return "0x" .. string.upper(string.sub(s, 3))
        end
    elseif type(v) == "number" and is_finite(v) then
        return string.format("0x%016X", math.floor(v :: number))
    end
    return nil
end

local function get_player_ped(): string?
    if NpcDirector.hooks.player_ped ~= nil then
        local ok, p = pcall(NpcDirector.hooks.player_ped)
        if ok and is_valid_handle(p) then
            return p
        end
        return nil
    end
    if not native_ready() then
        return nil
    end
    local ok, ped = pcall(vise.native.call, "PLAYER::PLAYER_PED_ID", "->h")
    if ok and is_valid_handle(ped) then
        return ped
    end
    return nil
end

local function entity_exists(handle: string): boolean
    if not is_valid_handle(handle) then
        return false
    end
    if NpcDirector.hooks.entity_exists ~= nil then
        local ok, ex = pcall(NpcDirector.hooks.entity_exists, handle)
        return ok and ex == true
    end
    if not native_ready() then
        return false
    end
    local ok, ex = pcall(vise.native.call, "ENTITY::DOES_ENTITY_EXIST", "h->b", handle)
    return ok and ex == true
end

local function entity_is_dead(handle: string): boolean
    if not is_valid_handle(handle) then
        return true
    end
    if NpcDirector.hooks.entity_dead ~= nil then
        local ok, dead = pcall(NpcDirector.hooks.entity_dead, handle)
        return ok and dead == true
    end
    if not native_ready() then
        return false
    end
    local ok, dead = pcall(vise.native.call, "ENTITY::IS_ENTITY_DEAD", "h->b", handle)
    return ok and dead == true
end

-- ============================================================================
-- 1. Model Hashing, Streaming Request & Release Hygiene
-- ============================================================================

-- Resolves a ped model name (e.g. "a_m_y_skater_01") or "0x..." hex string to a 64-bit hash string.
function NpcDirector.resolve_model_hash(model: string): string?
    if type(model) ~= "string" or #model == 0 then
        return nil
    end
    if NpcDirector.hooks.resolve_model ~= nil then
        local ok, h = pcall(NpcDirector.hooks.resolve_model, model)
        if ok and type(h) == "string" and #h > 0 then
            return h
        end
        return nil
    end
    local existing_hex = normalize_hash64(model)
    if existing_hex ~= nil then
        return existing_hex
    end
    local lower = string.lower(model)
    local known = (NpcDirector.PED_MODEL_HASHES :: { [string]: string })[lower]
    if known ~= nil then
        return known
    end
    if type(vise) == "table" and type(vise.mm3_64) == "function" then
        local ok, h = pcall(vise.mm3_64, lower)
        if ok and type(h) == "string" and #h > 0 then
            return normalize_hash64(h) or h
        end
    end
    return nil
end

local function has_model_loaded_hash(hash64: string): boolean
    if NpcDirector.hooks.has_model_loaded ~= nil then
        local ok, loaded = pcall(NpcDirector.hooks.has_model_loaded, hash64)
        return ok and loaded == true
    end
    if not native_ready() then
        return false
    end
    local ok, loaded = pcall(vise.native.call, "STREAMING::HAS_MODEL_LOADED", "u64->b", hash64)
    return ok and loaded == true
end

-- Requests a model into streaming memory and optionally waits (when `WAIT` is available
-- inside a tick coroutine) up to `timeout_ms`. Returns `(loaded, hash64_or_err)`.
function NpcDirector.request_model(model: string, timeout_ms: number?): (boolean, string)
    local hash64 = NpcDirector.resolve_model_hash(model)
    if hash64 == nil then
        return false, "could not resolve 64-bit model hash for '" .. tostring(model) .. "'"
    end

    if NpcDirector.hooks.request_model ~= nil then
        local ok, accepted = pcall(NpcDirector.hooks.request_model, hash64)
        if not ok or accepted ~= true then
            return false, "model request rejected"
        end
        return has_model_loaded_hash(hash64), hash64
    end

    if not native_ready() then
        return false, "natives unavailable"
    end

    local ok_valid, valid = pcall(vise.native.call, "STREAMING::IS_MODEL_VALID", "u64->b", hash64)
    if ok_valid and valid == false then
        return false, "invalid model hash " .. hash64
    end

    pcall(vise.native.call, "STREAMING::REQUEST_MODEL", "u64->", hash64)
    if has_model_loaded_hash(hash64) then
        return true, hash64
    end

    local limit = if is_finite(timeout_ms) then math.max(0.0, timeout_ms :: number) else DEFAULT_MODEL_TIMEOUT_MS
    local waited = 0.0
    if limit > 0.0 and type(WAIT) == "function" then
        while waited < limit do
            local ok_w = pcall(WAIT, POLL_STEP_MS)
            if not ok_w then
                break
            end
            waited += POLL_STEP_MS
            if has_model_loaded_hash(hash64) then
                return true, hash64
            end
        end
    end

    return has_model_loaded_hash(hash64), hash64
end

-- Releases a model's script streaming reference via `STREAMING::SET_MODEL_AS_NO_LONGER_NEEDED`.
function NpcDirector.release_model(model_or_hash: string): boolean
    local hash64 = NpcDirector.resolve_model_hash(model_or_hash)
    if hash64 == nil then
        return false
    end
    if NpcDirector.hooks.release_model ~= nil then
        local ok, res = pcall(NpcDirector.hooks.release_model, hash64)
        return ok and res == true
    end
    if not native_ready() then
        return false
    end
    local ok = pcall(vise.native.call, "STREAMING::SET_MODEL_AS_NO_LONGER_NEEDED", "u64->", hash64)
    return ok
end

-- ============================================================================
-- 2. Behavior Presets & Ped Configuration (all guarded, never throw)
-- ============================================================================

-- Clears ped tasks (`immediate = true` uses `CLEAR_PED_TASKS_IMMEDIATELY`).
function NpcDirector.clear_tasks(ped: string, immediate: boolean?): boolean
    if not entity_exists(ped) or not native_ready() then
        return false
    end
    if immediate == true then
        local ok = pcall(vise.native.call, "TASK::CLEAR_PED_TASKS_IMMEDIATELY", "h,b,b->", ped, false, false)
        return ok
    end
    local ok = pcall(vise.native.call, "TASK::CLEAR_PED_TASKS", "h,b->", ped, true)
    return ok
end

-- Assigns natural ambient wandering (either in an area or standard city wander).
-- Leaves the ped reactive to world events unless `opts.keep_blocking == true`.
function NpcDirector.set_ambient_wander(ped: string, opts: WanderOpts?): boolean
    if not entity_exists(ped) or not native_ready() then
        return false
    end
    local o = opts or {}
    if o.keep_blocking ~= true then
        pcall(vise.native.call, "PED::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS", "h,b->", ped, false)
    end
    if is_finite(o.x) and is_finite(o.y) and is_finite(o.z) and is_finite(o.radius) and (o.radius :: number) > 0.0 then
        local min_len = if is_finite(o.min_length) then o.min_length :: number else 2.0
        local pause_s = if is_finite(o.time_between_walks) then o.time_between_walks :: number else 4.0
        local ok = pcall(
            vise.native.call,
            "TASK::TASK_WANDER_IN_AREA",
            "h,v3,f32,f32,f32,b->",
            ped,
            o.x :: number,
            o.y :: number,
            o.z :: number,
            o.radius :: number,
            min_len,
            pause_s,
            false
        )
        return ok
    end
    local speed_or_heading = if is_finite(o.radius) then o.radius :: number else 10.0
    local ok = pcall(vise.native.call, "TASK::TASK_WANDER_STANDARD", "h,f32,i32->", ped, speed_or_heading, 0)
    return ok
end

-- Starts an in-place scenario using the binary-verified 1.0.2.1 hash native
-- `TASK::TASK_START_SCENARIO_IN_PLACE_HASH` (never the unstable legacy 9-cell variant).
function NpcDirector.set_scenario(ped: string, scenario: string | number, opts: ScenarioOpts?): boolean
    if not entity_exists(ped) or not native_ready() then
        return false
    end
    local hash = joaat_or_u32(scenario)
    if hash == nil or hash == 0 then
        return false
    end
    local o = opts or {}
    if o.keep_blocking ~= true then
        pcall(vise.native.call, "PED::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS", "h,b->", ped, false)
    end
    local duration = if is_finite(o.duration_ms) then math.floor(o.duration_ms :: number) else -1
    local enter_anim = o.play_enter_anim ~= false
    local ok = pcall(
        vise.native.call,
        "TASK::TASK_START_SCENARIO_IN_PLACE_HASH",
        "h,u32,i32,b,u32,f32,b->",
        ped,
        hash,
        duration,
        enter_anim,
        0,
        0.0,
        false
    )
    return ok
end

-- Orders `ped` into combat against `target_ped` via `TASK::TASK_COMBAT_PED`.
function NpcDirector.set_combat_target(ped: string, target_ped: string, opts: CombatOpts?): boolean
    if not entity_exists(ped) or not entity_exists(target_ped) or not native_ready() then
        return false
    end
    local o = opts or {}
    local flags = if is_finite(o.combat_flags) then math.floor(o.combat_flags :: number) else 0
    local response = if is_finite(o.threat_response) then math.floor(o.threat_response :: number) else 16
    local ok = pcall(
        vise.native.call,
        "TASK::TASK_COMBAT_PED",
        "h,h,u32,i32,i32,i32->",
        ped,
        target_ped,
        flags,
        response,
        0,
        0
    )
    return ok
end

-- Orders `ped` to flee from the local player (or an explicit `threat_ped`) via
-- the verified 1.0.2.1 `TASK::TASK_FLEE_PED` (`h,h,i32,u64->`) ABI.
function NpcDirector.set_flee_from_player(ped: string, threat_ped: string?, style_flags: number?): boolean
    if not entity_exists(ped) or not native_ready() then
        return false
    end
    local threat = if is_valid_handle(threat_ped) then threat_ped :: string else get_player_ped()
    if threat == nil or not entity_exists(threat) then
        return false
    end
    local flags = if is_finite(style_flags) then math.floor(style_flags :: number) else 0
    local ok = pcall(
        vise.native.call,
        "TASK::TASK_FLEE_PED",
        "h,h,i32,u64->",
        ped,
        threat,
        flags,
        "0x0000000000000000"
    )
    return ok
end

-- Grants a verified VI 1.0.2.1 weapon collection loadout via
-- `WEAPON::_GIVE_WEAPON_COLLECTION_TO_PED` (`h,u32,u32->`).
function NpcDirector.give_loadout(
    ped: string,
    loadout: string | number,
    reason_hash: number?
): boolean
    if not entity_exists(ped) or not native_ready() then
        return false
    end
    local loadout_hash = joaat_or_u32(loadout)
    if loadout_hash == nil or loadout_hash == 0 then
        return false
    end
    local reason = if is_finite(reason_hash)
        then math.floor(reason_hash :: number)
        else NpcDirector.LOADOUTS.REASON_LOADOUT
    local ok = pcall(
        vise.native.call,
        "WEAPON::_GIVE_WEAPON_COLLECTION_TO_PED",
        "h,u32,u32->",
        ped,
        loadout_hash,
        reason
    )
    return ok
end

-- Applies post-spawn hygiene (visibility, mission claim, ground snap, reactivity, preset).
local function configure_spawned_ped(ped: string, opts: SpawnOpts)
    if not native_ready() then
        return
    end
    -- VI 1.0.2.1 async-spawned peds can arrive hidden; make visible by default.
    if opts.visible ~= false then
        pcall(vise.native.call, "ENTITY::SET_ENTITY_VISIBLE", "h,b->", ped, true)
        pcall(vise.native.call, "ENTITY::SET_ENTITY_ALPHA", "h,i32,b->", ped, 255, false)
    end
    if opts.mission_entity ~= false then
        pcall(vise.native.call, "ENTITY::SET_ENTITY_AS_MISSION_ENTITY", "h,b,b->", ped, true, true)
    end
    if opts.snap_ground ~= false then
        pcall(vise.native.call, "ENTITY::PLACE_ENTITY_ON_GROUND_PROPERLY", "h,b->b", ped, false)
    end
    if opts.invincible == true then
        pcall(vise.native.call, "ENTITY::SET_ENTITY_INVINCIBLE", "h,b->", ped, true)
    end
    -- Default to a reactive living ped (`false`), NOT a frozen statue.
    local block_events = opts.block_non_temp_events == true
    pcall(vise.native.call, "PED::SET_BLOCKING_OF_NON_TEMPORARY_EVENTS", "h,b->", ped, block_events)

    if opts.loadout ~= nil then
        NpcDirector.give_loadout(ped, opts.loadout, opts.loadout_reason)
    end

    local preset = opts.behavior
    if preset == "wander" then
        NpcDirector.set_ambient_wander(ped, {
            x = opts.x,
            y = opts.y,
            z = opts.z,
            radius = opts.wander_radius,
            keep_blocking = block_events,
        })
    elseif preset == "scenario" and opts.scenario ~= nil then
        NpcDirector.set_scenario(ped, opts.scenario, { keep_blocking = block_events })
    elseif preset == "combat_player" then
        local player = get_player_ped()
        if player ~= nil then
            NpcDirector.set_combat_target(ped, player)
        end
    elseif preset == "flee_player" then
        NpcDirector.set_flee_from_player(ped)
    end
end

-- ============================================================================
-- 3. Ped Spawning (`spawn_ped`) & Async Poll Helper
-- ============================================================================

local function find_matching_ped(
    x: number,
    y: number,
    z: number,
    radius: number,
    target_hash64: string,
    exclude: { [string]: boolean }?
): string?
    if NpcDirector.hooks.find_spawned_ped ~= nil then
        local ok, ped = pcall(NpcDirector.hooks.find_spawned_ped, x, y, z, radius, target_hash64)
        if ok and is_valid_handle(ped) then
            local h = ped :: string
            if exclude == nil or not exclude[h] then
                return h
            end
        end
        return nil
    end

    if not native_ready() then
        return nil
    end

    local out_ped = buffer.create(16)
    local ok, found = pcall(
        vise.native.call,
        "PED::GET_CLOSEST_PED",
        "v3,f32,b,b,buf,b,b,b,b->b",
        x,
        y,
        z,
        radius,
        true,
        true,
        out_ped,
        false,
        false,
        false,
        false
    )
    if not ok or found ~= true then
        return nil
    end

    local candidate = buffer.readstring(out_ped, 0, 16)
    if not is_valid_handle(candidate) then
        return nil
    end
    local player = get_player_ped()
    if player ~= nil and candidate == player then
        return nil
    end
    if exclude ~= nil and exclude[candidate] then
        return nil
    end

    local ok_m, ent_model = pcall(vise.native.call, "ENTITY::GET_ENTITY_MODEL", "h->u64", candidate)
    if ok_m then
        local norm = normalize_hash64(ent_model)
        if norm ~= nil and norm == target_hash64 then
            return candidate
        end
    end
    return nil
end

local function queue_ped_create(
    hash64: string,
    x: number,
    y: number,
    z: number,
    heading_rad: number
): (boolean, string?)
    if NpcDirector.hooks.create_ped ~= nil then
        local ok, accepted = pcall(NpcDirector.hooks.create_ped, hash64, x, y, z, heading_rad)
        if ok and accepted == true then
            return true, nil
        end
        return false, "create_ped hook rejected spawn"
    end
    if not native_ready() then
        return false, "natives unavailable"
    end
    if not has_native("VISE::_CREATE_PED") then
        return false, "VISE::_CREATE_PED unavailable on this build"
    end
    local ok, accepted = pcall(
        vise.native.call,
        "VISE::_CREATE_PED",
        "u64,v3,f32->i32",
        hash64,
        x,
        y,
        z,
        heading_rad
    )
    if ok and accepted == 1 then
        return true, nil
    end
    return false, "VISE::_CREATE_PED did not accept spawn request"
end

-- Spawns a living ped with full model request/wait/release hygiene and ground-Z snap.
-- Note: uses `WAIT()` to poll `VISE::_CREATE_PED` arrival; call from a `vise.on_tick`
-- coroutine, or use `Director:spawn_async()` for non-blocking tick polling.
-- Returns `(ped_handle, nil)` on success, or `(nil, err_reason)` on failure.
function NpcDirector.spawn_ped(opts: SpawnOpts, exclude: { [string]: boolean }?): (string?, string?)
    if type(opts) ~= "table" or type(opts.model) ~= "string" or #opts.model == 0 then
        return nil, "spawn_ped requires opts.model"
    end
    if not (is_finite(opts.x) and is_finite(opts.y) and is_finite(opts.z)) then
        return nil, "spawn_ped requires finite x, y, z coordinates"
    end

    local loaded, hash_or_err = NpcDirector.request_model(opts.model, opts.timeout_ms)
    if not loaded then
        if normalize_hash64(hash_or_err) ~= nil then
            NpcDirector.release_model(hash_or_err)
            return nil, "model did not finish loading: " .. hash_or_err
        end
        return nil, hash_or_err
    end
    local hash64 = hash_or_err

    local spawn_z = opts.z
    if opts.snap_ground ~= false then
        local gz = WorldNav.resolve_ground_z(opts.x, opts.y, opts.z, opts.z)
        spawn_z = gz
    end
    local heading = if is_finite(opts.heading) then opts.heading :: number else 0.0
    local radius = if is_finite(opts.search_radius) and (opts.search_radius :: number) > 0.0
        then opts.search_radius :: number
        else DEFAULT_SEARCH_RADIUS

    local queued, queue_err = queue_ped_create(hash64, opts.x, opts.y, spawn_z, heading)
    if not queued then
        NpcDirector.release_model(hash64)
        return nil, queue_err or "ped spawn failed"
    end

    local ped = find_matching_ped(opts.x, opts.y, spawn_z, radius, hash64, exclude)
    local timeout = if is_finite(opts.timeout_ms)
        then math.max(0.0, opts.timeout_ms :: number)
        else DEFAULT_SPAWN_TIMEOUT_MS
    local waited = 0.0
    if ped == nil and timeout > 0.0 and type(WAIT) == "function" then
        while waited < timeout do
            local ok_w = pcall(WAIT, POLL_STEP_MS)
            if not ok_w then
                break
            end
            waited += POLL_STEP_MS
            ped = find_matching_ped(opts.x, opts.y, spawn_z, radius, hash64, exclude)
            if ped ~= nil then
                break
            end
        end
    end

    -- Always release the streaming model reference once spawn resolves or times out.
    NpcDirector.release_model(hash64)

    if ped == nil then
        return nil, "spawned ped did not arrive before timeout"
    end

    configure_spawned_ped(ped, opts)
    return ped, nil
end

-- ============================================================================
-- 4. Scoped Group & Lifecycle Director (`Director`)
-- ============================================================================

local function delete_ped_native(handle: string): boolean
    if not is_valid_handle(handle) then
        return false
    end
    if NpcDirector.hooks.delete_ped ~= nil then
        local ok, res = pcall(NpcDirector.hooks.delete_ped, handle)
        return ok and res == true
    end
    if not native_ready() then
        return false
    end
    if not entity_exists(handle) then
        return true
    end
    pcall(vise.native.call, "ENTITY::SET_ENTITY_AS_MISSION_ENTITY", "h,b,b->", handle, true, true)
    local b = make_handle_buffer(handle)
    local ok = pcall(vise.native.call, "PED::DELETE_PED", "buf->", b)
    if not ok then
        local b2 = make_handle_buffer(handle)
        ok = pcall(vise.native.call, "ENTITY::DELETE_ENTITY", "buf->", b2)
    end
    return ok
end

local function release_ped_native(handle: string): boolean
    if not is_valid_handle(handle) then
        return false
    end
    if NpcDirector.hooks.release_ped ~= nil then
        local ok, res = pcall(NpcDirector.hooks.release_ped, handle)
        return ok and res == true
    end
    if not native_ready() then
        return false
    end
    if not entity_exists(handle) then
        return true
    end
    local b = make_handle_buffer(handle)
    local ok = pcall(vise.native.call, "ENTITY::SET_PED_AS_NO_LONGER_NEEDED", "buf->", b)
    if not ok then
        local b2 = make_handle_buffer(handle)
        ok = pcall(vise.native.call, "ENTITY::SET_ENTITY_AS_NO_LONGER_NEEDED", "buf->", b2)
    end
    return ok
end

type TrackedPed = {
    handle: string,
    tag: string?,
}

type PendingSpawn = {
    id: number,
    opts: SpawnOpts,
    hash64: string,
    spawn_z: number,
    heading: number,
    radius: number,
    stage: "request_model" | "wait_ped",
    elapsed_ms: number,
    timeout_ms: number,
    on_ready: ((ped: string?, err: string?) -> ())?,
    before: { [string]: boolean }?,
    next_scan: number?,
}

local Director = {}
Director.__index = Director
NpcDirector.Director = Director

local all_directors: { any } = {}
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
            for _, dir in ipairs(all_directors) do
                if dir._auto_cleanup_on_unload then
                    dir:cleanup(dir._default_cleanup_mode)
                end
            end
        end)
        if ok then
            unload_registered = true
        end
    end
end

-- Creates a scoped NPC group director for a mission, encounter, or ambient cluster.
function Director.new(opts: DirectorOpts?): any
    local o = opts or {}
    local self: any = setmetatable({
        _peds = {} :: { [string]: TrackedPed },
        _pending = {} :: { PendingSpawn },
        _next_req_id = 1,
        _cleanups = 0, -- counts cleanup() calls, so tick() sees one made from a callback
        _auto_cleanup_on_unload = o.auto_cleanup_on_unload ~= false,
        _default_cleanup_mode = (o.default_cleanup_mode or "delete") :: "delete" | "release",
        _prune_dead_on_tick = o.prune_dead_on_tick == true,
    }, Director)
    table.insert(all_directors, self)
    if self._auto_cleanup_on_unload then
        ensure_unload_hook()
    end
    return self
end

function Director:_exclude_map(): { [string]: boolean }
    local map: { [string]: boolean } = {}
    for handle in pairs(self._peds) do
        map[handle] = true
    end
    return map
end

-- Tracks an externally spawned ped handle inside this director.
function Director:track(ped: string, tag: string?): boolean
    if not is_valid_handle(ped) then
        return false
    end
    self._peds[ped] = { handle = ped, tag = tag }
    return true
end

function Director:untrack(ped: string): boolean
    if self._peds[ped] == nil then
        return false
    end
    self._peds[ped] = nil
    return true
end

-- Coroutine-based spawn (uses `WAIT()` while streaming/resolving) and auto-tracks the ped.
function Director:spawn(opts: SpawnOpts): (string?, string?)
    local ped, err = NpcDirector.spawn_ped(opts, self:_exclude_map())
    if ped ~= nil then
        self:track(ped, opts.tag)
    end
    return ped, err
end

-- Queues a non-blocking ped spawn resolved incrementally by `director:tick(dt)`.
-- Returns a request ID (> 0), or 0 if options/model hash are invalid.
function Director:spawn_async(opts: SpawnOpts, on_ready: ((ped: string?, err: string?) -> ())?): number
    if type(opts) ~= "table" or type(opts.model) ~= "string" or #opts.model == 0 then
        if on_ready ~= nil then
            pcall(on_ready, nil, "spawn_async requires opts.model")
        end
        return 0
    end
    if not (is_finite(opts.x) and is_finite(opts.y) and is_finite(opts.z)) then
        if on_ready ~= nil then
            pcall(on_ready, nil, "spawn_async requires finite x, y, z")
        end
        return 0
    end
    local hash64 = NpcDirector.resolve_model_hash(opts.model)
    if hash64 == nil then
        if on_ready ~= nil then
            pcall(on_ready, nil, "could not resolve 64-bit model hash")
        end
        return 0
    end

    local spawn_z = opts.z
    if opts.snap_ground ~= false then
        local gz = WorldNav.resolve_ground_z(opts.x, opts.y, opts.z, opts.z)
        spawn_z = gz
    end
    local heading = if is_finite(opts.heading) then opts.heading :: number else 0.0
    local radius = if is_finite(opts.search_radius) and (opts.search_radius :: number) > 0.0
        then opts.search_radius :: number
        else DEFAULT_SEARCH_RADIUS
    local timeout = if is_finite(opts.timeout_ms) and (opts.timeout_ms :: number) > 0.0
        then opts.timeout_ms :: number
        else DEFAULT_SPAWN_TIMEOUT_MS

    -- Kick off model streaming immediately.
    if NpcDirector.hooks.request_model ~= nil then
        pcall(NpcDirector.hooks.request_model, hash64)
    elseif native_ready() then
        pcall(vise.native.call, "STREAMING::REQUEST_MODEL", "u64->", hash64)
    end

    local req_id = self._next_req_id
    self._next_req_id += 1
    local req: PendingSpawn = {
        id = req_id,
        opts = opts,
        hash64 = hash64,
        spawn_z = spawn_z,
        heading = heading,
        radius = radius,
        stage = "request_model",
        elapsed_ms = 0.0,
        timeout_ms = timeout,
        on_ready = on_ready,
    }
    table.insert(self._pending, req)
    return req_id
end

-- Advances pending async spawns and prunes despawned/dead tracked peds. Call inside `vise.on_tick`.
function Director:tick(dt_seconds: number?)
    local d_sec = if is_finite(dt_seconds) and (dt_seconds :: number) > 0.0
        then math.min(dt_seconds :: number, 0.5)
        else (1.0 / 30.0)
    local dt_ms = d_sec * 1000.0

    -- 1. Advance non-blocking spawns. The list is taken out first: an on_ready callback may
    -- queue new spawns (they go in the fresh list) or call cleanup(), which cancels every
    -- spawn still pending, including the ones this loop has not finished.
    if #self._pending > 0 then
        local pending = self._pending :: { PendingSpawn }
        self._pending = {}
        local cleanups = self._cleanups
        local keep: { PendingSpawn } = {}
        for _, req in ipairs(pending) do
            req.elapsed_ms += dt_ms
            if self._cleanups ~= cleanups then
                table.insert(keep, req) -- cancelled below
            elseif req.stage == "request_model" then
                if has_model_loaded_hash(req.hash64) then
                    local candidates = req.opts.async_candidates
                    if candidates then
                        req.before = {}
                        for _, ped in ipairs(candidates(req.opts.x, req.opts.y, req.spawn_z, req.radius)) do
                            req.before[ped] = true
                        end
                    end
                    local queued, qerr = queue_ped_create(
                        req.hash64,
                        req.opts.x,
                        req.opts.y,
                        req.spawn_z,
                        req.heading
                    )
                    if queued then
                        req.stage = "wait_ped"
                        req.elapsed_ms = 0
                        table.insert(keep, req)
                    else
                        NpcDirector.release_model(req.hash64)
                        if req.on_ready ~= nil then
                            pcall(req.on_ready, nil, qerr or "ped create rejected")
                        end
                    end
                elseif req.elapsed_ms >= req.timeout_ms then
                    NpcDirector.release_model(req.hash64)
                    if req.on_ready ~= nil then
                        pcall(req.on_ready, nil, "model streaming timed out")
                    end
                else
                    table.insert(keep, req)
                end
            else
                local ped: string? = nil
                local candidates = req.opts.async_candidates
                if candidates then
                    if req.elapsed_ms >= (req.next_scan or 0) then
                        req.next_scan = req.elapsed_ms + 240
                        local excluded = self:_exclude_map()
                        for _, candidate in ipairs(candidates(req.opts.x, req.opts.y, req.spawn_z, req.radius)) do
                            if not excluded[candidate] and not (req.before and req.before[candidate]) then
                                local ok, model = pcall(vise.native.call, "ENTITY::GET_ENTITY_MODEL", "h->u64", candidate)
                                if ok and normalize_hash64(model) == req.hash64 then
                                    ped = candidate
                                    break
                                end
                            end
                        end
                    end
                else
                    ped = find_matching_ped(
                        req.opts.x, req.opts.y, req.spawn_z, req.radius, req.hash64, self:_exclude_map()
                    )
                end
                if ped ~= nil then
                    NpcDirector.release_model(req.hash64)
                    configure_spawned_ped(ped, req.opts)
                    self:track(ped, req.opts.tag)
                    if req.on_ready ~= nil then
                        pcall(req.on_ready, ped, nil)
                    end
                elseif req.elapsed_ms >= req.timeout_ms then
                    NpcDirector.release_model(req.hash64)
                    if req.on_ready ~= nil then
                        pcall(req.on_ready, nil, "spawned ped did not arrive before timeout")
                    end
                else
                    table.insert(keep, req)
                end
            end
        end
        if self._cleanups ~= cleanups then
            for _, req in ipairs(keep) do
                NpcDirector.release_model(req.hash64)
            end
        else
            for _, req in ipairs(self._pending :: { PendingSpawn }) do
                table.insert(keep, req)
            end
            self._pending = keep
        end
    end

    -- 2. Prune vanished (or optionally dead) tracked peds.
    local stale: { string } = {}
    for handle in pairs(self._peds) do
        if not entity_exists(handle) then
            table.insert(stale, handle)
        elseif self._prune_dead_on_tick and entity_is_dead(handle) then
            table.insert(stale, handle)
        end
    end
    for _, handle in ipairs(stale) do
        self._peds[handle] = nil
    end
end

-- Returns tracked ped handles (optionally filtered by `tag`).
function Director:peds(tag: string?): { string }
    local out: { string } = {}
    for handle, rec in pairs(self._peds :: { [string]: TrackedPed }) do
        if tag == nil or rec.tag == tag then
            table.insert(out, handle)
        end
    end
    return out
end

function Director:count(): number
    local n = 0
    for _ in pairs(self._peds) do
        n += 1
    end
    return n
end

function Director:pending_count(): number
    return #self._pending
end

-- Releases one ped back to the game's ambient population manager.
function Director:release(ped: string): boolean
    self._peds[ped] = nil
    return release_ped_native(ped)
end

-- Deletes one ped cleanly (claiming mission-entity ownership first to avoid ambient delete hazards).
function Director:delete(ped: string): boolean
    self._peds[ped] = nil
    return delete_ped_native(ped)
end

-- Releases all tracked peds back to world control and cancels pending async spawns.
function Director:release_all(): number
    return self:cleanup("release")
end

-- Cleans up all tracked peds ("delete" by default, or "release" to hand back to ambient world)
-- and releases any in-flight model streaming references.
function Director:cleanup(mode: ("delete" | "release")?): number
    local action = mode or self._default_cleanup_mode
    self._cleanups += 1
    local pending = self._pending :: { PendingSpawn }
    self._pending = {}
    for _, req in ipairs(pending) do
        NpcDirector.release_model(req.hash64)
    end

    local handles: { string } = {}
    for handle in pairs(self._peds) do
        table.insert(handles, handle)
    end
    self._peds = {}

    for _, handle in ipairs(handles) do
        if action == "release" then
            release_ped_native(handle)
        else
            delete_ped_native(handle)
        end
    end
    return #handles
end

return NpcDirector
