-- VISE Custom Engine Audio & Script Audio Bank Helper (`scripts/lib/audio.luau`)
-- High-level Luau wrapper for VI 1.0.2.1 script audio banks (Path A) and
-- RPM-driven XAudio2 custom engine loop packs (Path B).
-- Loadable via `local Audio = require("audio")`.
--
-- Quick 5-line custom vehicle engine sound example:
--   local Audio = require("audio")
--   Audio.register_model_engine("banshee", {
--       loops = {
--           { path = "snd/v10_idle.wav", rpm = 900 },
--           { path = "snd/v10_mid.wav",  rpm = 3800 },
--           { path = "snd/v10_high.wav", rpm = 7200 },
--       },
--   })
--   Audio.start_watcher()

local ViseHelpers = require("vise_helpers")

local Audio = {}

export type EngineLoopBand = {
    path: string,
    rpm: number,
}

export type EngineAudioOptions = {
    loops: { EngineLoopBand },
    ref_rpm: number?,
    throttle_control: (number | string)?,
    volume: number?,
    near: number?,
    far: number?,
}

-- Offline tests cannot replace frozen `vise` tables; nil uses live runtime APIs.
Audio.hooks = {
    audio = nil :: any,
    native = nil :: any,
}

local unload_hook_installed = false
local watcher_installed = false
local owned_binds: { [number]: boolean } = {}
local owned_banks: { [string | number]: boolean } = {}
local model_engines: { [string]: EngineAudioOptions } = {}

local active_vehicle: string? = nil
local active_model: string? = nil
local active_bind_id: number? = nil

local function audio_api(): any
    local hooked = Audio.hooks.audio
    if type(hooked) == "table" then
        return hooked
    end
    return vise.audio
end

local function native_api(): any
    local hooked = Audio.hooks.native
    if type(hooked) == "table" then
        return hooked
    end
    return vise.native
end

local function natives_ready(): boolean
    local api = native_api()
    return type(api) == "table" and type(api.available) == "function" and api.available() == true
end

local function handle_valid(h: any): boolean
    local api = native_api()
    if type(api) == "table" and type(api.handle_valid) == "function" then
        return api.handle_valid(h) == true
    end
    return type(h) == "string" and #h == 16
end

local function native_call(name: string, sig: string, ...: any): ...any
    local api = native_api()
    return api.call(name, sig, ...)
end

local function normalize_model_key(model: string): string?
    if type(model) ~= "string" or #model == 0 then
        return nil
    end
    if #model == 18 then
        local prefix = string.sub(model, 1, 2)
        if prefix == "0x" or prefix == "0X" then
            return "0x" .. string.upper(string.sub(model, 3))
        end
    end
    return ViseHelpers.model_hash64(model)
end

local function ensure_unload_cleanup()
    if unload_hook_installed then
        return
    end
    unload_hook_installed = true
    if type(vise) == "table" and type(vise.on_unload) == "function" then
        pcall(vise.on_unload, function(_reason)
            Audio.cleanup()
        end)
    end
end

-- Path A: registers a script audio bank (string name or JOAAT32 hash).
-- Must be called inside vise.on_tick.
function Audio.bank_register(name: string | number): boolean
    ensure_unload_cleanup()
    local api = audio_api()
    if type(api) ~= "table" or type(api.bank_register) ~= "function" then
        return false
    end
    local ok = api.bank_register(name) == true
    if ok then
        owned_banks[name] = true
    end
    return ok
end

-- Path A: returns true once the registered script audio bank has finished loading.
function Audio.bank_loaded(name: string | number): boolean
    local api = audio_api()
    if type(api) ~= "table" or type(api.bank_loaded) ~= "function" then
        return false
    end
    return api.bank_loaded(name) == true
end

-- Path A: unregisters a script audio bank.
function Audio.bank_unregister(name: string | number): boolean
    owned_banks[name] = nil
    local api = audio_api()
    if type(api) ~= "table" or type(api.bank_unregister) ~= "function" then
        return false
    end
    return api.bank_unregister(name) == true
end

-- Path A: registers a script audio bank and polls bank_loaded via WAIT until
-- loaded or timeout_ms (default 2000 ms) elapses. Must run inside vise.on_tick.
function Audio.bank_wait(name: string | number, timeout_ms: number?): boolean
    if not Audio.bank_register(name) then
        return false
    end
    if Audio.bank_loaded(name) then
        return true
    end
    local budget = if type(timeout_ms) == "number" and timeout_ms > 0 then timeout_ms else 2000
    local step_ms = 50
    local elapsed = 0
    while elapsed < budget do
        WAIT(step_ms)
        elapsed += step_ms
        if Audio.bank_loaded(name) then
            return true
        end
    end
    return Audio.bank_loaded(name)
end

-- Path B: binds 1..4 WAV/Ogg Opus engine loop layers to a vehicle handle.
-- Returns bind id on success or nil when audio cannot start.
function Audio.engine_bind(vehicle: ViseHandle | number, opts: EngineAudioOptions): number?
    ensure_unload_cleanup()
    local api = audio_api()
    if type(api) ~= "table" or type(api.engine_bind) ~= "function" then
        return nil
    end
    local id = api.engine_bind(vehicle, opts)
    if type(id) == "number" then
        owned_binds[id] = true
        return id
    end
    return nil
end

-- Path B: unbinds and stops an active engine audio bind.
function Audio.engine_unbind(id: number): boolean
    owned_binds[id] = nil
    if active_bind_id == id then
        active_bind_id = nil
        active_vehicle = nil
        active_model = nil
    end
    local api = audio_api()
    if type(api) ~= "table" or type(api.engine_unbind) ~= "function" then
        return false
    end
    return api.engine_unbind(id) == true
end

-- Registers custom WAV/Opus RPM loop options for a vehicle model name
-- (e.g. "banshee") or 64-bit model hash string ("0x4892BE1F9E76DE37").
function Audio.register_model_engine(model: string, opts: EngineAudioOptions): boolean
    local key = normalize_model_key(model)
    if key == nil or type(opts) ~= "table" or type(opts.loops) ~= "table" or #opts.loops == 0 then
        return false
    end
    ensure_unload_cleanup()
    model_engines[key] = opts
    return true
end

-- Unregisters a previously registered model engine sound pack.
function Audio.unregister_model_engine(model: string): boolean
    local key = normalize_model_key(model)
    if key == nil or model_engines[key] == nil then
        return false
    end
    model_engines[key] = nil
    if active_model == key and active_bind_id ~= nil then
        Audio.engine_unbind(active_bind_id)
    end
    return true
end

-- Returns the bind id currently attached by the player vehicle watcher, or nil.
function Audio.active_player_bind(): number?
    return active_bind_id
end

-- Updates spatial listener from the player ped and auto-binds/unbinds the
-- registered custom engine sound for the player's current vehicle.
-- Returns true while a model engine sound is bound to the player's vehicle.
function Audio.tick_player_engine(): boolean
    if not natives_ready() then
        return false
    end

    local ok_ped, ped = pcall(native_call, "PLAYER::PLAYER_PED_ID", "->h")
    if not ok_ped or not handle_valid(ped) then
        if active_bind_id ~= nil then
            Audio.engine_unbind(active_bind_id)
        end
        return false
    end

    local api = audio_api()
    if type(api) == "table" and type(api.listener) == "function" then
        local ok_pos, px, py, pz = pcall(native_call, "ENTITY::GET_ENTITY_COORDS", "h,b->v3", ped, true)
        local ok_hdg, hdg = pcall(native_call, "ENTITY::GET_ENTITY_HEADING", "h->f32", ped)
        if ok_pos and ok_hdg and type(px) == "number" and type(hdg) == "number" then
            pcall(api.listener, px, py, pz, hdg)
        end
    end

    local ok_veh, veh = pcall(native_call, "PED::GET_VEHICLE_PED_IS_USING", "h,b->h", ped, false)
    if not ok_veh or not handle_valid(veh) then
        if active_bind_id ~= nil then
            Audio.engine_unbind(active_bind_id)
        end
        return false
    end

    local ok_ex, exists = pcall(native_call, "ENTITY::DOES_ENTITY_EXIST", "h->b", veh)
    if not ok_ex or not exists then
        if active_bind_id ~= nil then
            Audio.engine_unbind(active_bind_id)
        end
        return false
    end

    if active_vehicle == veh and active_bind_id ~= nil then
        return true
    end

    if active_bind_id ~= nil then
        Audio.engine_unbind(active_bind_id)
    end

    local ok_mod, model_hex = pcall(native_call, "ENTITY::GET_ENTITY_MODEL", "h->u64", veh)
    if not ok_mod or type(model_hex) ~= "string" then
        return false
    end
    local key = normalize_model_key(model_hex)
    if key == nil then
        return false
    end
    local opts = model_engines[key]
    if opts == nil then
        return false
    end

    local id = Audio.engine_bind(veh, opts)
    if id ~= nil then
        active_vehicle = veh
        active_model = key
        active_bind_id = id
        return true
    end
    return false
end

-- Installs a single vise.on_tick handler that runs Audio.tick_player_engine()
-- each frame for all registered model engine packs. Must be called during init.
function Audio.start_watcher(): boolean
    if watcher_installed then
        return true
    end
    ensure_unload_cleanup()
    if type(vise) ~= "table" or type(vise.on_tick) ~= "function" then
        return false
    end
    watcher_installed = true
    vise.on_tick(function()
        Audio.tick_player_engine()
    end)
    return true
end

-- Unbinds all script-owned engine loops and unregisters tracked audio banks.
function Audio.cleanup()
    local bind_ids = {}
    for id in pairs(owned_binds) do
        table.insert(bind_ids, id)
    end
    for _, id in ipairs(bind_ids) do
        Audio.engine_unbind(id)
    end
    table.clear(owned_binds)

    local bank_names = {}
    for name in pairs(owned_banks) do
        table.insert(bank_names, name)
    end
    for _, name in ipairs(bank_names) do
        Audio.bank_unregister(name)
    end
    table.clear(owned_banks)
    active_vehicle = nil
    active_model = nil
    active_bind_id = nil
end

return Audio
