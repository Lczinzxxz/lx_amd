-- VISE Spawn Interception Helper Library (`scripts/lib/spawn_hooks.luau`)
-- High-level Luau helpers for NPC & vehicle spawn filtering, traffic replacement,
-- model-pool randomization, and structured spawn event observation.
-- Loadable via `local SpawnHooks = require("spawn_hooks")`.
--
-- Threading & Safety:
--   * Declarative rules (`block_model`, `replace_model`, `randomize_pool`) execute
--     in pure C++ inside VISE Core with zero Luau VM contention, so they safely
--     intercept spawns on any game thread.
--   * Dynamic callbacks (`on_ped`, `on_vehicle`, `on_spawn`) run synchronously on
--     the script thread with fault isolation and strict timeout quarantine.
--   * All filters and rules registered through this module belong to the calling
--     script and are automatically removed on script reload or unload.

local SpawnHooks = {}

export type SpawnKind = "ped" | "vehicle" | "any"

export type RuleOptions = {
    chance: number?,
    priority: number?,
}

local function is_hex_hash(text: string): boolean
    if #text < 3 or #text > 18 then
        return false
    end
    local prefix = string.sub(text, 1, 2)
    if prefix ~= "0x" and prefix ~= "0X" then
        return false
    end
    return string.match(string.sub(text, 3), "^[0-9a-fA-F]+$") ~= nil
end

local function is_decimal_u64(text: string): boolean
    return #text > 0 and string.match(text, "^[0-9]+$") ~= nil
end

-- Normalizes a model name (hashed via VI 1.0.2.1 lowercase MM3-64),
-- hex hash string ("0x..."), or positive integer into a u64 hash string.
function SpawnHooks.resolve_hash(model: string | number): string?
    if type(model) == "number" then
        if model >= 1 and model == math.floor(model) then
            return string.format("0x%016X", model)
        end
        return nil
    end
    if type(model) ~= "string" or #model == 0 then
        return nil
    end
    if is_hex_hash(model) or is_decimal_u64(model) then
        return model
    end
    return vise.mm3_64(model)
end

local function resolve_list(items: (string | number | { string | number })?): { string }?
    if items == nil then
        return nil
    end
    local out: { string } = {}
    if type(items) == "table" then
        for _, item in ipairs(items :: { string | number }) do
            local h = SpawnHooks.resolve_hash(item)
            if h == nil then
                return nil
            end
            table.insert(out, h)
        end
        return out
    end
    local h = SpawnHooks.resolve_hash(items :: (string | number))
    if h == nil then
        return nil
    end
    table.insert(out, h)
    return out
end

function SpawnHooks.available(): boolean
    return vise.spawn ~= nil and vise.spawn.available()
end

function SpawnHooks.is_enabled(): boolean
    if not SpawnHooks.available() then
        return false
    end
    return vise.spawn.is_enabled()
end

function SpawnHooks.set_enabled(enabled: boolean): boolean
    if not SpawnHooks.available() then
        return false
    end
    return vise.spawn.set_enabled(enabled)
end

function SpawnHooks.stats()
    if not SpawnHooks.available() then
        return nil
    end
    return vise.spawn.stats()
end

-- Blocks matching ped/vehicle model hashes (or all spawns of `kind` if `models` is nil).
function SpawnHooks.block_model(
    kind: SpawnKind,
    models: (string | number | { string | number })?,
    opts: RuleOptions?
): (number | boolean, string?)
    if not SpawnHooks.available() then
        return false, "spawn interception bridge unavailable"
    end
    local match_list: { string }? = nil
    if models ~= nil then
        match_list = resolve_list(models)
        if match_list == nil or #match_list == 0 then
            return false, "invalid model list"
        end
    end
    return vise.spawn.add_rule({
        kind = kind,
        action = "block",
        match = match_list,
        chance = if opts and opts.chance ~= nil then opts.chance else 1.0,
        priority = if opts and opts.priority ~= nil then opts.priority else 0,
    })
end

-- Replaces one or more source models with a target model (or random choice from a target pool).
function SpawnHooks.replace_model(
    kind: SpawnKind,
    from_models: string | number | { string | number },
    to_models: string | number | { string | number },
    opts: RuleOptions?
): (number | boolean, string?)
    if not SpawnHooks.available() then
        return false, "spawn interception bridge unavailable"
    end
    local match_list = resolve_list(from_models)
    local replace_list = resolve_list(to_models)
    if match_list == nil or #match_list == 0 then
        return false, "invalid source model list"
    end
    if replace_list == nil or #replace_list == 0 then
        return false, "invalid replacement model list"
    end
    return vise.spawn.add_rule({
        kind = kind,
        action = "replace",
        match = match_list,
        replace_with = replace_list,
        chance = if opts and opts.chance ~= nil then opts.chance else 1.0,
        priority = if opts and opts.priority ~= nil then opts.priority else 0,
    })
end

-- Randomizes all spawns of `kind` into a uniform selection from `pool`.
function SpawnHooks.randomize_pool(
    kind: SpawnKind,
    pool: { string | number },
    opts: RuleOptions?
): (number | boolean, string?)
    if not SpawnHooks.available() then
        return false, "spawn interception bridge unavailable"
    end
    local replace_list = resolve_list(pool)
    if replace_list == nil or #replace_list == 0 then
        return false, "invalid replacement pool"
    end
    return vise.spawn.add_rule({
        kind = kind,
        action = "replace",
        replace_with = replace_list,
        chance = if opts and opts.chance ~= nil then opts.chance else 1.0,
        priority = if opts and opts.priority ~= nil then opts.priority else 0,
    })
end

function SpawnHooks.on_ped(fn: (req: any) -> any, priority: number?): (number | boolean, string?)
    if not SpawnHooks.available() then
        return false, "spawn interception bridge unavailable"
    end
    return vise.spawn.on_ped(fn, priority)
end

function SpawnHooks.on_vehicle(fn: (req: any) -> any, priority: number?): (number | boolean, string?)
    if not SpawnHooks.available() then
        return false, "spawn interception bridge unavailable"
    end
    return vise.spawn.on_vehicle(fn, priority)
end

function SpawnHooks.on_spawn(
    fn: (req: any) -> any,
    kind: SpawnKind?,
    priority: number?
): (number | boolean, string?)
    if not SpawnHooks.available() then
        return false, "spawn interception bridge unavailable"
    end
    return vise.spawn.on_spawn(fn, kind, priority)
end

function SpawnHooks.remove(token: number): boolean
    if not SpawnHooks.available() then
        return false
    end
    return vise.spawn.remove(token)
end

function SpawnHooks.clear(): number
    if not SpawnHooks.available() then
        return 0
    end
    return vise.spawn.clear()
end

-- Subscribes to passive "vise:ped_spawn" events emitted by VISE Core.
function SpawnHooks.observe_peds(fn: (event_payload: any) -> ()): number
    return vise.events.on("vise:ped_spawn", fn)
end

-- Subscribes to passive "vise:vehicle_spawn" events emitted by VISE Core.
function SpawnHooks.observe_vehicles(fn: (event_payload: any) -> ()): number
    return vise.events.on("vise:vehicle_spawn", fn)
end

return SpawnHooks
