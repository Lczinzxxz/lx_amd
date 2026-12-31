--!strict
-- VISE Composable Interaction-Prompt Coordinator (`scripts/lib/prompt_hub.luau`)
--
-- Priority- and distance-based arbiter over `prompt_helpers` so multiple features
-- in one mod — and multiple independent scripts loaded side by side — can declare
-- world/entity interaction prompts without clobbering each other's native prompt
-- slots or leaking prompts when entities despawn.
--
-- How arbitration works:
--   * Prompts belong to a conflict `group` (default: "world").
--   * Within each group, up to `max_active` (default: 1) eligible prompt is active
--     at any time, chosen by:
--       1. Higher `priority` wins
--       2. Closer 3D distance to the player wins ties
--       3. Deterministic lexical `id` tie-break
--   * Across separate Luau scripts, PromptHub instances coordinate over the
--     `"vise.prompt_hub.claim"` event bus channel: if another script holds a
--     higher-priority (or closer equal-priority) prompt in the same group, this
--     script yields its native slot until the peer releases or unloads.
--   * Native prompts are created lazily only for the active winner, refreshed
--     automatically if text changes or the game drops the interaction after a
--     save load, and unregistered immediately when displaced, disabled, out of
--     range, or unloaded.
--
-- Threading Contract:
--   Call `PromptHub.tick(dt)` inside `vise.on_tick`.
--
-- Quick start:
--   local PromptHub = require("prompt_hub")
--   local crate = PromptHub.register({
--       id = "open_crate",
--       pos = { 120.5, -45.0, 12.2 },
--       range = 3.5,
--       priority = 10,
--       text = "OPEN CRATE",
--       on_press = function(entry)
--           entry:set_text("LOOTED")
--           entry:set_enabled(false)
--       end,
--   })
--   vise.on_tick(function(dt)
--       PromptHub.tick(dt)
--   end)

local Prompt = require("prompt_helpers")

local PromptHub = {}

local ZERO_HANDLE = string.rep("\0", 16)
local CLAIM_EVENT = "vise.prompt_hub.claim"
local CLAIM_TTL_S = 1.5
local CLAIM_HEARTBEAT_S = 0.5
local DEFAULT_GROUP = "world"

local owner_token = {}
local OWNER = tostring(owner_token)

export type PromptSpec = {
    id: string,
    text: string | (() -> string),
    pos: { number }?,
    entity: string?,
    offset: { number }?,
    range: number?,
    priority: number?,
    group: string?,
    when: (() -> boolean)?,
    cooldown_s: number?,
    on_press: ((any) -> ())?,
    enabled: boolean?,
}

-- Optional test/host stand-ins for offline testing without game natives.
PromptHub.hooks = {
    player_pos = nil :: (() -> (number?, number?, number?))?,
    entity_pos = nil :: ((string) -> (number?, number?, number?))?,
    entity_exists = nil :: ((string) -> boolean)?,
    prompt_at = nil :: ((number, number, number, string) -> (number?, string?))?,
    prompt_on = nil :: ((string, string, number, number, number) -> (number?, string?))?,
    prompt_set_text = nil :: ((number, string) -> (boolean, string?))?,
    prompt_exists = nil :: ((number) -> boolean)?,
    prompt_pressed = nil :: ((number) -> boolean)?,
    prompt_remove = nil :: ((number) -> (boolean, string?))?,
}

local function is_finite(v: unknown): boolean
    return type(v) == "number" and v == v and v ~= math.huge and v ~= -math.huge
end

local function is_valid_handle(h: unknown): boolean
    return type(h) == "string" and #(h :: string) == 16 and h ~= ZERO_HANDLE
end

local function native_ready(): boolean
    return vise ~= nil and vise.native ~= nil and vise.native.available ~= nil and vise.native.available()
end

local function get_player_pos(): (number?, number?, number?)
    if PromptHub.hooks.player_pos ~= nil then
        local ok, x, y, z = pcall(PromptHub.hooks.player_pos)
        if ok and is_finite(x) and is_finite(y) and is_finite(z) then
            return x, y, z
        end
        return nil, nil, nil
    end
    if not native_ready() then
        return nil, nil, nil
    end
    local ok_p, ped = pcall(vise.native.call, "PLAYER::PLAYER_PED_ID", "->h")
    if not ok_p or not is_valid_handle(ped) then
        return nil, nil, nil
    end
    local ok_c, x, y, z = pcall(vise.native.call, "ENTITY::GET_ENTITY_COORDS", "h,b->v3", ped, true)
    if ok_c and is_finite(x) and is_finite(y) and is_finite(z) then
        return x, y, z
    end
    return nil, nil, nil
end

local function get_entity_exists(entity: string): boolean
    if PromptHub.hooks.entity_exists ~= nil then
        local ok, ex = pcall(PromptHub.hooks.entity_exists, entity)
        return ok and ex == true
    end
    if not native_ready() then
        return false
    end
    local ok, ex = pcall(vise.native.call, "ENTITY::DOES_ENTITY_EXIST", "h->b", entity)
    return ok and ex == true
end

local function get_entity_pos(entity: string): (number?, number?, number?)
    if PromptHub.hooks.entity_pos ~= nil then
        local ok, x, y, z = pcall(PromptHub.hooks.entity_pos, entity)
        if ok and is_finite(x) and is_finite(y) and is_finite(z) then
            return x, y, z
        end
        return nil, nil, nil
    end
    if not native_ready() then
        return nil, nil, nil
    end
    local ok, x, y, z = pcall(vise.native.call, "ENTITY::GET_ENTITY_COORDS", "h,b->v3", entity, true)
    if ok and is_finite(x) and is_finite(y) and is_finite(z) then
        return x, y, z
    end
    return nil, nil, nil
end

local function call_prompt_at(x: number, y: number, z: number, text: string): (number?, string?)
    if PromptHub.hooks.prompt_at ~= nil then
        return PromptHub.hooks.prompt_at(x, y, z, text)
    end
    return Prompt.at(x, y, z, text)
end

local function call_prompt_on(entity: string, text: string, ox: number, oy: number, oz: number): (number?, string?)
    if PromptHub.hooks.prompt_on ~= nil then
        return PromptHub.hooks.prompt_on(entity, text, ox, oy, oz)
    end
    return Prompt.on(entity, text, ox, oy, oz)
end

local function call_prompt_set_text(id: number, text: string): (boolean, string?)
    if PromptHub.hooks.prompt_set_text ~= nil then
        return PromptHub.hooks.prompt_set_text(id, text)
    end
    return Prompt.set_text(id, text)
end

local function call_prompt_exists(id: number): boolean
    if PromptHub.hooks.prompt_exists ~= nil then
        return PromptHub.hooks.prompt_exists(id)
    end
    return Prompt.exists(id)
end

local function call_prompt_pressed(id: number): boolean
    if PromptHub.hooks.prompt_pressed ~= nil then
        return PromptHub.hooks.prompt_pressed(id)
    end
    return Prompt.pressed(id)
end

local function call_prompt_remove(id: number): (boolean, string?)
    if PromptHub.hooks.prompt_remove ~= nil then
        return PromptHub.hooks.prompt_remove(id)
    end
    return Prompt.remove(id)
end

-- State ----------------------------------------------------------------------

type Entry = {
    id: string,
    group: string,
    priority: number,
    text: string | (() -> string),
    pos: { number }?,
    entity: string?,
    offset: { number },
    range: number?,
    when: (() -> boolean)?,
    cooldown_s: number,
    on_press: ((any) -> ())?,
    enabled: boolean,
    cooldown_left: number,
    native_id: number?,
    shown_text: string?,
    shown_pos: { number }?,
    shown_entity: string?,
    active: boolean,
    removed: boolean,
}

type PeerClaim = {
    owner: string,
    group: string,
    id: string,
    priority: number,
    dist: number,
    expires_at: number,
}

local entries: { [string]: Entry } = {}
local group_limits: { [string]: number } = {}
local peer_claims: { [string]: PeerClaim } = {}
local last_broadcast: { [string]: { id: string?, priority: number, dist: number, sent_at: number } } = {}
local clock_s = 0.0

local function emit_claim(payload: { [string]: any })
    if vise and vise.events and vise.events.emit then
        pcall(vise.events.emit, CLAIM_EVENT, payload)
    end
end

if vise and vise.events and vise.events.on then
    pcall(vise.events.on, CLAIM_EVENT, function(p: any)
        if type(p) ~= "table" or type(p.owner) ~= "string" or p.owner == OWNER then
            return
        end
        if p.kind == "bye" then
            for k, claim in pairs(peer_claims) do
                if claim.owner == p.owner then
                    peer_claims[k] = nil
                end
            end
            return
        end
        if type(p.group) ~= "string" then
            return
        end
        local key = p.owner .. "|" .. p.group
        if p.kind == "release" then
            peer_claims[key] = nil
        elseif p.kind == "claim" and type(p.id) == "string" and is_finite(p.priority) then
            local dist = if is_finite(p.dist) then (p.dist :: number) else math.huge
            peer_claims[key] = {
                owner = p.owner,
                group = p.group,
                id = p.id,
                priority = p.priority :: number,
                dist = dist,
                expires_at = clock_s + CLAIM_TTL_S,
            }
        end
    end)
end

local function deactivate_entry(e: Entry)
    if e.native_id ~= nil then
        call_prompt_remove(e.native_id)
        e.native_id = nil
    end
    e.shown_text = nil
    e.shown_pos = nil
    e.shown_entity = nil
    e.active = false
end

local function resolve_text(e: Entry): string
    if type(e.text) == "function" then
        local ok, res = pcall(e.text :: () -> string)
        if ok and type(res) == "string" then
            return res
        end
        return ""
    end
    return tostring(e.text or "")
end

-- Returns true when candidate A outranks candidate B.
local function outranks(
    a_prio: number, a_dist: number, a_key: string,
    b_prio: number, b_dist: number, b_key: string
): boolean
    if a_prio ~= b_prio then
        return a_prio > b_prio
    end
    if math.abs(a_dist - b_dist) > 1e-4 then
        return a_dist < b_dist
    end
    return a_key < b_key
end

-- Entry handle methods -------------------------------------------------------

local Handle = {}
Handle.__index = Handle

function Handle:set_text(text: string | (() -> string))
    local e = entries[self.id]
    if e ~= nil then
        e.text = text
    end
end

function Handle:set_priority(priority: number)
    local e = entries[self.id]
    if e ~= nil and is_finite(priority) then
        e.priority = priority
    end
end

function Handle:set_enabled(enabled: boolean)
    local e = entries[self.id]
    if e ~= nil then
        e.enabled = enabled == true
        if not e.enabled then
            deactivate_entry(e)
        end
    end
end

function Handle:set_pos(x: number, y: number, z: number)
    local e = entries[self.id]
    if e ~= nil and is_finite(x) and is_finite(y) and is_finite(z) then
        e.pos = { x, y, z }
        e.entity = nil
    end
end

function Handle:set_entity(entity: string, ox: number?, oy: number?, oz: number?)
    local e = entries[self.id]
    if e ~= nil and is_valid_handle(entity) then
        e.entity = entity
        e.pos = nil
        e.offset = {
            if is_finite(ox) then ox :: number else 0,
            if is_finite(oy) then oy :: number else 0,
            if is_finite(oz) then oz :: number else 0,
        }
    end
end

function Handle:is_active(): boolean
    local e = entries[self.id]
    return e ~= nil and e.active
end

function Handle:remove(): boolean
    return PromptHub.unregister(self.id)
end

-- Public Coordinator API -----------------------------------------------------

-- Configures the maximum concurrent active prompts allowed in a conflict group (default 1).
function PromptHub.set_group_limit(group: string, max_active: number)
    if type(group) == "string" and #group > 0 and is_finite(max_active) then
        group_limits[group] = math.max(1, math.floor(max_active))
    end
end

-- Registers (or replaces) a managed interaction prompt and returns its handle.
function PromptHub.register(spec: PromptSpec): any
    assert(type(spec) == "table" and type(spec.id) == "string" and #spec.id > 0,
        "PromptHub.register requires a non-empty string spec.id")
    if entries[spec.id] ~= nil then
        deactivate_entry(entries[spec.id])
    end
    local off = spec.offset or { 0, 0, 0 }
    local entry: Entry = {
        id = spec.id,
        group = if type(spec.group) == "string" and #spec.group > 0 then spec.group else DEFAULT_GROUP,
        priority = if is_finite(spec.priority) then spec.priority :: number else 0,
        text = spec.text or "",
        pos = if type(spec.pos) == "table" and #spec.pos >= 3 then { spec.pos[1], spec.pos[2], spec.pos[3] } else nil,
        entity = if is_valid_handle(spec.entity) then spec.entity else nil,
        offset = {
            if is_finite(off[1]) then off[1] else 0,
            if is_finite(off[2]) then off[2] else 0,
            if is_finite(off[3]) then off[3] else 0,
        },
        range = if is_finite(spec.range) and (spec.range :: number) > 0 then spec.range else nil,
        when = spec.when,
        cooldown_s = if is_finite(spec.cooldown_s) and (spec.cooldown_s :: number) > 0 then spec.cooldown_s :: number else 0,
        on_press = spec.on_press,
        enabled = spec.enabled ~= false,
        cooldown_left = 0,
        native_id = nil,
        shown_text = nil,
        shown_pos = nil,
        shown_entity = nil,
        active = false,
        removed = false,
    }
    entries[entry.id] = entry
    return setmetatable({ id = entry.id }, Handle)
end

function PromptHub.unregister(id: string): boolean
    local e = entries[id]
    if e == nil then
        return false
    end
    deactivate_entry(e)
    e.removed = true
    entries[id] = nil
    return true
end

function PromptHub.clear(): number
    local ids: { string } = {}
    for id in pairs(entries) do
        table.insert(ids, id)
    end
    for _, id in ipairs(ids) do
        PromptHub.unregister(id)
    end
    for group in pairs(last_broadcast) do
        emit_claim({ kind = "release", owner = OWNER, group = group })
    end
    table.clear(last_broadcast)
    return #ids
end

-- Returns the currently active prompt id(s) in `group` (default "world").
function PromptHub.active_ids(group: string?): { string }
    local g = group or DEFAULT_GROUP
    local out: { string } = {}
    for id, e in pairs(entries) do
        if e.group == g and e.active then
            table.insert(out, id)
        end
    end
    table.sort(out)
    return out
end

function PromptHub.count(): number
    local n = 0
    for _ in pairs(entries) do
        n += 1
    end
    return n
end

local function position_changed(a: { number }?, b: { number }?): boolean
    if a == nil or b == nil then
        return a ~= b
    end
    return math.abs(a[1] - b[1]) > 0.01 or math.abs(a[2] - b[2]) > 0.01 or math.abs(a[3] - b[3]) > 0.01
end

local function sync_winner(e: Entry)
    local text = resolve_text(e)
    local need_recreate = false
    if e.native_id == nil then
        need_recreate = true
    elseif not call_prompt_exists(e.native_id) then
        -- Game dropped the interaction (save load / script transition).
        e.native_id = nil
        need_recreate = true
    elseif e.entity ~= nil and e.shown_entity ~= e.entity then
        need_recreate = true
    elseif e.entity == nil and position_changed(e.shown_pos, e.pos) then
        need_recreate = true
    end

    if need_recreate then
        if e.native_id ~= nil then
            call_prompt_remove(e.native_id)
            e.native_id = nil
        end
        local id: number? = nil
        if e.entity ~= nil then
            id = call_prompt_on(e.entity, text, e.offset[1], e.offset[2], e.offset[3])
            e.shown_entity = e.entity
            e.shown_pos = nil
        elseif e.pos ~= nil then
            id = call_prompt_at(e.pos[1], e.pos[2], e.pos[3], text)
            e.shown_pos = { e.pos[1], e.pos[2], e.pos[3] }
            e.shown_entity = nil
        end
        if id ~= nil then
            e.native_id = id
            e.shown_text = text
            e.active = true
        else
            e.active = false
            return
        end
    else
        e.active = true
        if e.shown_text ~= text and e.native_id ~= nil then
            local ok = call_prompt_set_text(e.native_id, text)
            if ok then
                e.shown_text = text
            end
        end
    end

    if e.native_id ~= nil and call_prompt_pressed(e.native_id) then
        if e.cooldown_s > 0 then
            e.cooldown_left = e.cooldown_s
        end
        if e.on_press ~= nil then
            local handle = setmetatable({ id = e.id }, Handle)
            local ok, err = pcall(e.on_press, handle)
            if not ok and vise and vise.log then
                vise.log("prompt_hub: on_press '" .. e.id .. "' failed: " .. tostring(err))
            end
        end
    end
end

-- Arbitrates all registered prompts across groups, activates winners, deactivates
-- losers, and dispatches presses. Call once per tick inside `vise.on_tick`.
function PromptHub.tick(dt: number?)
    local d = if type(dt) == "number" and dt == dt and dt > 0 then math.min(dt, 0.5) else (1 / 30)
    clock_s += d

    -- Expire stale cross-script peer claims.
    for k, claim in pairs(peer_claims) do
        if clock_s >= claim.expires_at then
            peer_claims[k] = nil
        end
    end

    local px, py, pz = get_player_pos()
    local have_player = px ~= nil and py ~= nil and pz ~= nil

    type Candidate = { entry: Entry, dist: number, sort_key: string }
    local by_group: { [string]: { Candidate } } = {}
    local seen_groups: { [string]: boolean } = {}

    for _, e in pairs(entries) do
        seen_groups[e.group] = true
        if e.cooldown_left > 0 then
            e.cooldown_left = math.max(0, e.cooldown_left - d)
        end
        local eligible = e.enabled and e.cooldown_left <= 0
        if eligible and e.when ~= nil then
            local ok, res = pcall(e.when)
            eligible = ok and res == true
        end

        local tx: number? = nil
        local ty: number? = nil
        local tz: number? = nil
        if eligible then
            if e.entity ~= nil then
                if not get_entity_exists(e.entity) then
                    eligible = false
                else
                    tx, ty, tz = get_entity_pos(e.entity)
                end
            elseif e.pos ~= nil then
                tx, ty, tz = e.pos[1], e.pos[2], e.pos[3]
            else
                eligible = false
            end
        end

        local dist = math.huge
        if eligible and have_player and tx ~= nil and ty ~= nil and tz ~= nil then
            local dx = tx - (px :: number)
            local dy = ty - (py :: number)
            local dz = tz - (pz :: number)
            dist = math.sqrt(dx * dx + dy * dy + dz * dz)
        end
        if eligible and e.range ~= nil then
            if not have_player or dist > e.range then
                eligible = false
            end
        end

        if eligible then
            local bucket = by_group[e.group]
            if bucket == nil then
                bucket = {}
                by_group[e.group] = bucket
            end
            table.insert(bucket, {
                entry = e,
                dist = dist,
                sort_key = OWNER .. "|" .. e.id,
            })
        end
    end

    local winners: { [string]: boolean } = {}

    for group in pairs(seen_groups) do
        local bucket = by_group[group]
        local limit = group_limits[group] or 1
        if bucket == nil or #bucket == 0 then
            if last_broadcast[group] ~= nil then
                emit_claim({ kind = "release", owner = OWNER, group = group })
                last_broadcast[group] = nil
            end
            continue
        end

        table.sort(bucket, function(a: Candidate, b: Candidate): boolean
            return outranks(a.entry.priority, a.dist, a.sort_key, b.entry.priority, b.dist, b.sort_key)
        end)

        -- Count how many peer scripts hold higher-ranked claims in this group.
        local top = bucket[1]
        local prev = last_broadcast[group]
        local changed = prev == nil
            or prev.id ~= top.entry.id
            or prev.priority ~= top.entry.priority
            or math.abs(prev.dist - top.dist) > 0.25
            or (clock_s - prev.sent_at) >= CLAIM_HEARTBEAT_S
        if changed then
            local dist_send = if is_finite(top.dist) then top.dist else 1e9
            emit_claim({
                kind = "claim",
                owner = OWNER,
                group = group,
                id = top.entry.id,
                priority = top.entry.priority,
                dist = dist_send,
            })
            last_broadcast[group] = {
                id = top.entry.id,
                priority = top.entry.priority,
                dist = top.dist,
                sent_at = clock_s,
            }
        end

        local peer_slots_used = 0
        for _, claim in pairs(peer_claims) do
            if claim.group == group then
                if outranks(claim.priority, claim.dist, claim.owner .. "|" .. claim.id,
                    top.entry.priority, top.dist, top.sort_key) then
                    peer_slots_used += 1
                end
            end
        end

        local local_slots = math.max(0, limit - peer_slots_used)
        for i = 1, math.min(#bucket, local_slots) do
            winners[bucket[i].entry.id] = true
        end
    end

    -- Deactivate losers FIRST so their native prompt slot is freed before activating winners.
    for id, e in pairs(entries) do
        if not winners[id] and (e.active or e.native_id ~= nil) then
            deactivate_entry(e)
        end
    end

    -- Activate / update / poll presses on winners.
    local active_list: { Entry } = {}
    for id in pairs(winners) do
        local e = entries[id]
        if e ~= nil then
            table.insert(active_list, e)
        end
    end
    for _, e in ipairs(active_list) do
        if not e.removed then
            sync_winner(e)
        end
    end
end

if type(vise) == "table" and type(vise.on_unload) == "function" then
    pcall(vise.on_unload, function(reason: string)
        emit_claim({ kind = "bye", owner = OWNER })
        if reason ~= "shutdown" then
            PromptHub.clear()
        end
    end)
end

return PromptHub
