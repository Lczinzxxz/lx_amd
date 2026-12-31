--!strict
-- VISE Entity-Bound Persistent Metadata (`scripts/lib/entity_meta.luau`)
--
-- Attach structured key/value metadata to VI 1.0.2.1 16-byte entity handles
-- (peds, vehicles, objects) with:
--   * Automatic GC cleanup when tracked entities despawn, die, or expire (TTL)
--   * Namespaced isolated stores (`EntityMeta.scope("fuel")`) or default store
--   * Optional persistent identity bindings backed by `vise.storage` so state
--     survives script reloads and game sessions (`bind_id` / `save` / `load`)
--   * Injectable `EntityMeta.hooks` for deterministic offline testing
--
-- Threading Contract:
--   `prune()` and `tick(dt)` call `ENTITY::DOES_ENTITY_EXIST` (and optionally
--   `ENTITY::IS_ENTITY_DEAD`), so call them inside `vise.on_tick`.
--
-- Quick start:
--   local EntityMeta = require("entity_meta")
--   EntityMeta.set(veh, "fuel", 0.85)
--   EntityMeta.set(veh, "owner", "player")
--   EntityMeta.on_prune(function(ent, data, reason)
--       vise.log("Cleaned up entity (" .. reason .. "), fuel=" .. tostring(data.fuel))
--   end)
--   vise.on_tick(function(dt)
--       EntityMeta.tick(dt)
--   end)

local EntityMeta = {}

local ZERO_HANDLE = string.rep("\0", 16)
local DEFAULT_PRUNE_INTERVAL_S = 1.0
local DEFAULT_STORAGE_PREFIX = "entity_meta:"

export type PruneReason = "despawned" | "dead" | "expired" | "cleared"
export type PruneCallback = (entity: string, data: { [string]: any }, reason: PruneReason) -> ()

export type StoreOpts = {
    prune_interval_s: number?,
    prune_dead: boolean?,
    storage_key: string?,
    auto_save: boolean?,
}

export type SetOpts = {
    ttl_s: number?,
    prune_dead: boolean?,
}

-- Optional test/host stand-ins for native entity checks and clock.
EntityMeta.hooks = {
    entity_exists = nil :: ((string) -> boolean)?,
    entity_dead = nil :: ((string) -> boolean)?,
    clock = nil :: (() -> number)?,
}

local function is_valid_handle(entity: unknown): boolean
    return type(entity) == "string" and #(entity :: string) == 16 and entity ~= ZERO_HANDLE
end

local function is_finite_positive(v: unknown): boolean
    return type(v) == "number" and v == v and v ~= math.huge and (v :: number) > 0
end

local function native_ready(): boolean
    return vise ~= nil and vise.native ~= nil and vise.native.available ~= nil and vise.native.available()
end

local function entity_exists(entity: string): boolean?
    if EntityMeta.hooks.entity_exists ~= nil then
        local ok, res = pcall(EntityMeta.hooks.entity_exists, entity)
        if ok and type(res) == "boolean" then
            return res
        end
        return nil
    end
    if not native_ready() then
        return nil
    end
    local ok, exists = pcall(vise.native.call, "ENTITY::DOES_ENTITY_EXIST", "h->b", entity)
    if not ok or type(exists) ~= "boolean" then
        return nil
    end
    return exists
end

local function entity_is_dead(entity: string): boolean?
    if EntityMeta.hooks.entity_dead ~= nil then
        local ok, res = pcall(EntityMeta.hooks.entity_dead, entity)
        if ok and type(res) == "boolean" then
            return res
        end
        return nil
    end
    if not native_ready() then
        return nil
    end
    local ok, dead = pcall(vise.native.call, "ENTITY::IS_ENTITY_DEAD", "h->b", entity)
    if not ok or type(dead) ~= "boolean" then
        return nil
    end
    return dead
end

local function shallow_copy(src: { [string]: any }): { [string]: any }
    local dst: { [string]: any } = {}
    for k, v in pairs(src) do
        dst[k] = v
    end
    return dst
end

local function deep_copy_json_safe(v: any, depth: number?): any
    local d = depth or 0
    if d > 8 then
        return nil
    end
    local t = type(v)
    if t == "boolean" or t == "string" then
        return v
    elseif t == "number" then
        if v == v and v ~= math.huge and v ~= -math.huge then
            return v
        end
        return nil
    elseif t == "table" then
        local out: { [any]: any } = {}
        for k, val in pairs(v) do
            if type(k) == "string" or type(k) == "number" then
                local copied = deep_copy_json_safe(val, d + 1)
                if copied ~= nil then
                    out[k] = copied
                end
            end
        end
        return out
    end
    return nil
end

type EntityRecord = {
    data: { [string]: any },
    expires_at: number?,
    prune_dead: boolean?,
    stable_id: string?,
}

local Store = {}
Store.__index = Store

local all_stores: { any } = {}

local function now_seconds(store: any): number
    if EntityMeta.hooks.clock ~= nil then
        local ok, t = pcall(EntityMeta.hooks.clock)
        if ok and type(t) == "number" and t == t then
            return t
        end
    end
    return store._clock_s
end

-- Creates a new isolated metadata store with optional persistence and pruning policy.
function EntityMeta.scope(namespace: string?, opts: StoreOpts?): any
    local o = opts or {}
    local ns = if type(namespace) == "string" and #namespace > 0 then namespace else "default"
    local self: any = setmetatable({}, Store)
    self.namespace = ns
    self.storage_key = o.storage_key or (DEFAULT_STORAGE_PREFIX .. ns)
    self.prune_interval_s = if is_finite_positive(o.prune_interval_s)
        then o.prune_interval_s :: number
        else DEFAULT_PRUNE_INTERVAL_S
    self.prune_dead = o.prune_dead == true
    self.auto_save = o.auto_save == true
    self._entries = {} :: { [string]: EntityRecord }
    self._persisted = {} :: { [string]: { [string]: any } }
    self._id_to_entity = {} :: { [string]: string }
    self._listeners = {} :: { PruneCallback }
    self._clock_s = 0.0
    self._prune_accum_s = 0.0
    self._dirty = false
    table.insert(all_stores, self)
    return self
end

function Store:_notify_prune(entity: string, data: { [string]: any }, reason: PruneReason)
    if #self._listeners == 0 then
        return
    end
    local snap = shallow_copy(data)
    -- A copy: a listener may unsubscribe (itself or another) while it is told.
    for _, fn in ipairs(table.clone(self._listeners)) do
        local ok, err = pcall(fn, entity, snap, reason)
        if not ok and vise and vise.log then
            vise.log("entity_meta: on_prune callback failed: " .. tostring(err))
        end
    end
end

function Store:_ensure_record(entity: string): EntityRecord
    local rec = self._entries[entity]
    if rec == nil then
        rec = { data = {} }
        self._entries[entity] = rec
    end
    return rec
end

function Store:_sync_persisted(rec: EntityRecord)
    if rec.stable_id == nil then
        return
    end
    local copy = deep_copy_json_safe(rec.data)
    if type(copy) == "table" and next(copy) ~= nil then
        self._persisted[rec.stable_id] = copy
    else
        self._persisted[rec.stable_id] = nil
    end
    self._dirty = true
end

-- Sets a single metadata key on an entity. Passing nil removes that key.
function Store:set(entity: string, key: string, value: any, opts: SetOpts?): boolean
    if not is_valid_handle(entity) or type(key) ~= "string" or #key == 0 then
        return false
    end
    if value == nil then
        return self:delete(entity, key)
    end
    local rec = self:_ensure_record(entity)
    rec.data[key] = value
    if opts ~= nil then
        if is_finite_positive(opts.ttl_s) then
            rec.expires_at = now_seconds(self) + (opts.ttl_s :: number)
        end
        if opts.prune_dead ~= nil then
            rec.prune_dead = opts.prune_dead
        end
    end
    self:_sync_persisted(rec)
    return true
end

-- Merges multiple keys onto an entity in one call.
function Store:patch(entity: string, fields: { [string]: any }, opts: SetOpts?): boolean
    if not is_valid_handle(entity) or type(fields) ~= "table" then
        return false
    end
    local rec = self:_ensure_record(entity)
    for k, v in pairs(fields) do
        if type(k) == "string" and #k > 0 then
            rec.data[k] = v
        end
    end
    if opts ~= nil then
        if is_finite_positive(opts.ttl_s) then
            rec.expires_at = now_seconds(self) + (opts.ttl_s :: number)
        end
        if opts.prune_dead ~= nil then
            rec.prune_dead = opts.prune_dead
        end
    end
    self:_sync_persisted(rec)
    return true
end

-- Reads one metadata key for an entity, or `default` when absent.
function Store:get(entity: string, key: string, default: any?): any
    if not is_valid_handle(entity) or type(key) ~= "string" then
        return default
    end
    local rec = self._entries[entity]
    if rec == nil then
        return default
    end
    local v = rec.data[key]
    if v == nil then
        return default
    end
    return v
end

-- True when the entity has metadata (or has a specific key when `key` is given).
function Store:has(entity: string, key: string?): boolean
    if not is_valid_handle(entity) then
        return false
    end
    local rec = self._entries[entity]
    if rec == nil then
        return false
    end
    if key == nil then
        return next(rec.data) ~= nil
    end
    return rec.data[key] ~= nil
end

-- Deletes one key from an entity; removes the entity record when its last key is deleted.
function Store:delete(entity: string, key: string): boolean
    if not is_valid_handle(entity) or type(key) ~= "string" then
        return false
    end
    local rec = self._entries[entity]
    if rec == nil or rec.data[key] == nil then
        return false
    end
    rec.data[key] = nil
    self:_sync_persisted(rec)
    if next(rec.data) == nil and rec.stable_id == nil then
        self._entries[entity] = nil
    end
    return true
end

-- Returns a shallow copy of all key/value metadata on an entity, or nil if untracked.
function Store:all(entity: string): { [string]: any }?
    if not is_valid_handle(entity) then
        return nil
    end
    local rec = self._entries[entity]
    if rec == nil then
        return nil
    end
    return shallow_copy(rec.data)
end

-- Returns sorted metadata keys attached to an entity.
function Store:keys(entity: string): { string }
    local out: { string } = {}
    if not is_valid_handle(entity) then
        return out
    end
    local rec = self._entries[entity]
    if rec == nil then
        return out
    end
    for k in pairs(rec.data) do
        table.insert(out, k)
    end
    table.sort(out)
    return out
end

-- Returns all currently tracked entity handles (optionally filtered by having `key` / `value`).
function Store:entities(filter_key: string?, filter_value: any?): { string }
    local out: { string } = {}
    for entity, rec in pairs(self._entries) do
        if filter_key == nil then
            table.insert(out, entity)
        elseif filter_value == nil then
            if rec.data[filter_key] ~= nil then
                table.insert(out, entity)
            end
        elseif rec.data[filter_key] == filter_value then
            table.insert(out, entity)
        end
    end
    return out
end

-- Number of tracked entities in this store.
function Store:count(): number
    local n = 0
    for _ in pairs(self._entries) do
        n += 1
    end
    return n
end

-- Removes all live metadata attached to one entity.
function Store:clear_entity(entity: string, reason: PruneReason?): boolean
    if not is_valid_handle(entity) then
        return false
    end
    local rec = self._entries[entity]
    if rec == nil then
        return false
    end
    self._entries[entity] = nil
    if rec.stable_id ~= nil and self._id_to_entity[rec.stable_id] == entity then
        self._id_to_entity[rec.stable_id] = nil
    end
    self:_notify_prune(entity, rec.data, reason or "cleared")
    return true
end

-- Removes all tracked entities from live memory (persisted snapshots stay until cleared).
function Store:clear_all(): number
    local handles: { string } = {}
    for entity in pairs(self._entries) do
        table.insert(handles, entity)
    end
    for _, entity in ipairs(handles) do
        self:clear_entity(entity, "cleared")
    end
    return #handles
end

-- Registers a callback fired whenever an entity's metadata is pruned or cleared.
-- Returns an unsubscribe function.
function Store:on_prune(fn: PruneCallback): () -> ()
    table.insert(self._listeners, fn)
    return function()
        local idx = table.find(self._listeners, fn)
        if idx ~= nil then
            table.remove(self._listeners, idx)
        end
    end
end

-- Associates a stable string ID (e.g. "player_car", "shopkeeper_docks") with a live
-- entity handle. Any previously persisted metadata for `stable_id` is restored onto
-- the entity; subsequent mutations update the persisted snapshot for `save()`.
function Store:bind_id(entity: string, stable_id: string): boolean
    if not is_valid_handle(entity) or type(stable_id) ~= "string" or #stable_id == 0 then
        return false
    end
    local prev_entity = self._id_to_entity[stable_id]
    if prev_entity ~= nil and prev_entity ~= entity then
        local prev_rec = self._entries[prev_entity]
        if prev_rec ~= nil and prev_rec.stable_id == stable_id then
            prev_rec.stable_id = nil
        end
    end
    local rec = self:_ensure_record(entity)
    if rec.stable_id ~= nil and rec.stable_id ~= stable_id then
        if self._id_to_entity[rec.stable_id] == entity then
            self._id_to_entity[rec.stable_id] = nil
        end
    end
    rec.stable_id = stable_id
    self._id_to_entity[stable_id] = entity
    local saved = self._persisted[stable_id]
    if type(saved) == "table" then
        for k, v in pairs(saved) do
            if rec.data[k] == nil then
                rec.data[k] = deep_copy_json_safe(v)
            end
        end
    end
    self:_sync_persisted(rec)
    return true
end

-- Resolves the currently bound live handle for a stable ID, or nil if none is bound.
function Store:entity_for_id(stable_id: string): string?
    return self._id_to_entity[stable_id]
end

-- Removes a stable ID's persisted snapshot from memory (call save() to flush to disk).
function Store:forget_id(stable_id: string): boolean
    if type(stable_id) ~= "string" or #stable_id == 0 then
        return false
    end
    local had = self._persisted[stable_id] ~= nil
    self._persisted[stable_id] = nil
    local ent = self._id_to_entity[stable_id]
    if ent ~= nil then
        self._id_to_entity[stable_id] = nil
        local rec = self._entries[ent]
        if rec ~= nil and rec.stable_id == stable_id then
            rec.stable_id = nil
        end
    end
    if had then
        self._dirty = true
    end
    return had
end

-- Persists all stable-ID-bound metadata snapshots into `vise.storage`.
function Store:save(storage_key: string?): boolean
    if not (vise and vise.storage and vise.storage.set) then
        return false
    end
    local key = storage_key or self.storage_key
    local payload: { [string]: any } = {}
    local count = 0
    for sid, snap in pairs(self._persisted) do
        local copied = deep_copy_json_safe(snap)
        if type(copied) == "table" and next(copied) ~= nil then
            payload[sid] = copied
            count += 1
        end
    end
    local ok, saved
    if count == 0 then
        ok, saved = pcall(vise.storage.remove, key)
    else
        ok, saved = pcall(vise.storage.set, key, payload)
    end
    if ok and saved ~= false then
        self._dirty = false
        return true
    end
    return false
end

-- Loads persisted stable-ID metadata snapshots from `vise.storage`.
-- Already-bound live entities receive any missing keys immediately.
function Store:load(storage_key: string?): number
    if not (vise and vise.storage and vise.storage.get) then
        return 0
    end
    local key = storage_key or self.storage_key
    local ok, raw = pcall(vise.storage.get, key)
    if not ok or type(raw) ~= "table" then
        return 0
    end
    local loaded = 0
    for sid, snap in pairs(raw) do
        if type(sid) == "string" and #sid > 0 and type(snap) == "table" then
            local copied = deep_copy_json_safe(snap)
            if type(copied) == "table" then
                self._persisted[sid] = copied
                loaded += 1
                local ent = self._id_to_entity[sid]
                if ent ~= nil and self._entries[ent] ~= nil then
                    local rec = self._entries[ent]
                    for k, v in pairs(copied) do
                        if rec.data[k] == nil then
                            rec.data[k] = deep_copy_json_safe(v)
                        end
                    end
                end
            end
        end
    end
    self._dirty = false
    return loaded
end

-- Sweeps tracked entities, removing entries whose entity despawned, died (when
-- prune_dead is enabled), or passed their TTL. Returns count pruned.
function Store:prune(opts: { prune_dead: boolean? }?): number
    local t_now = now_seconds(self)
    local global_prune_dead = if opts ~= nil and opts.prune_dead ~= nil
        then opts.prune_dead == true
        else self.prune_dead
    local to_remove: { { entity: string, reason: PruneReason } } = {}
    for entity, rec in pairs(self._entries) do
        if rec.expires_at ~= nil and t_now >= rec.expires_at then
            table.insert(to_remove, { entity = entity, reason = "expired" })
        else
            local exists = entity_exists(entity)
            if exists == false then
                table.insert(to_remove, { entity = entity, reason = "despawned" })
            elseif exists == true then
                local check_dead = if rec.prune_dead ~= nil then rec.prune_dead else global_prune_dead
                if check_dead then
                    local dead = entity_is_dead(entity)
                    if dead == true then
                        table.insert(to_remove, { entity = entity, reason = "dead" })
                    end
                end
            end
        end
    end
    for _, item in ipairs(to_remove) do
        self:clear_entity(item.entity, item.reason)
    end
    return #to_remove
end

-- Advances internal clock and runs periodic GC pruning at `prune_interval_s`.
-- Returns count pruned on this tick (0 when skipped between intervals).
function Store:tick(dt: number?): number
    local d = if type(dt) == "number" and dt == dt and dt > 0 then math.min(dt, 1.0) else (1 / 30)
    self._clock_s += d
    self._prune_accum_s += d
    if self._prune_accum_s >= self.prune_interval_s then
        self._prune_accum_s = 0.0
        return self:prune()
    end
    return 0
end

-- Default shared store convenience wrappers ----------------------------------

local default_store = EntityMeta.scope("default")
EntityMeta.default = default_store

function EntityMeta.set(entity: string, key: string, value: any, opts: SetOpts?): boolean
    return default_store:set(entity, key, value, opts)
end

function EntityMeta.patch(entity: string, fields: { [string]: any }, opts: SetOpts?): boolean
    return default_store:patch(entity, fields, opts)
end

function EntityMeta.get(entity: string, key: string, default: any?): any
    return default_store:get(entity, key, default)
end

function EntityMeta.has(entity: string, key: string?): boolean
    return default_store:has(entity, key)
end

function EntityMeta.delete(entity: string, key: string): boolean
    return default_store:delete(entity, key)
end

function EntityMeta.all(entity: string): { [string]: any }?
    return default_store:all(entity)
end

function EntityMeta.keys(entity: string): { string }
    return default_store:keys(entity)
end

function EntityMeta.entities(filter_key: string?, filter_value: any?): { string }
    return default_store:entities(filter_key, filter_value)
end

function EntityMeta.count(): number
    return default_store:count()
end

function EntityMeta.clear_entity(entity: string, reason: PruneReason?): boolean
    return default_store:clear_entity(entity, reason)
end

function EntityMeta.clear_all(): number
    return default_store:clear_all()
end

function EntityMeta.on_prune(fn: PruneCallback): () -> ()
    return default_store:on_prune(fn)
end

function EntityMeta.bind_id(entity: string, stable_id: string): boolean
    return default_store:bind_id(entity, stable_id)
end

function EntityMeta.entity_for_id(stable_id: string): string?
    return default_store:entity_for_id(stable_id)
end

function EntityMeta.forget_id(stable_id: string): boolean
    return default_store:forget_id(stable_id)
end

function EntityMeta.save(storage_key: string?): boolean
    return default_store:save(storage_key)
end

function EntityMeta.load(storage_key: string?): number
    return default_store:load(storage_key)
end

function EntityMeta.prune(opts: { prune_dead: boolean? }?): number
    return default_store:prune(opts)
end

-- Ticks ALL stores created in this script (default + scoped stores).
function EntityMeta.tick(dt: number?): number
    local total = 0
    for _, st in ipairs(all_stores) do
        total += st:tick(dt)
    end
    return total
end

if type(vise) == "table" and type(vise.on_unload) == "function" then
    pcall(vise.on_unload, function()
        for _, st in ipairs(all_stores) do
            if st.auto_save and st._dirty then
                st:save()
            end
        end
    end)
end

return EntityMeta
