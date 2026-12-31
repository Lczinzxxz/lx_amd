--!strict
-- VISE Deterministic Mission & Job State Machine (`scripts/lib/mission_flow.luau`)
--
-- Clean-room MIT multi-stage gameplay state machine for VI 1.0.2.1 (VISE C ABI 1.1):
--   * Fault-isolated `on_enter(ctx)`, `on_tick(ctx, dt_ms)`, `on_exit(ctx)` stage hooks
--   * Explicit `transition(next_state)`, `fail(reason)`, `complete(summary)`, `abort(reason)`
--   * Scoped resource registry on `ctx`: `ctx:track_entity(handle)`, `ctx:track_blip(handle)`,
--     `ctx:track_cleanup(fn)` — automatically disposed on fail, complete, abort, or `vise.on_unload`
--   * Built-in stage timer (`ctx:elapsed_ms()`, `ctx:timeout(ms, reason)`, `ctx:remaining_ms()`)
--   * Opt-in player-death and distance-abandon guards with grace / entry gating so they never
--     fire prematurely
--
-- Threading Contract:
--   * Define flows and states at top level; call `flow:start()`, `flow:tick(dt)`, and terminal
--     methods inside `vise.on_tick` when tracked entities/blips or native guards are used.
--   * Read-only accessors (`status`, `is_running`, `current_state`, `elapsed_ms`, `stage_elapsed_ms`,
--     `last_reason`) are safe to read inside `vise.ui.*` HUD/menu callbacks.
--
-- Quick start:
--   local MissionFlow = require("mission_flow")
--   local job = MissionFlow.new("package_run")
--   job:state("approach", {
--       on_enter = function(ctx)
--           ctx:timeout(120000, "Delivery timer expired")
--           ctx:guard_player_death(true)
--       end,
--       on_tick = function(ctx, dt_ms)
--           if ctx.data.arrived then
--               ctx:complete({ payout = 250 })
--           end
--       end,
--   })
--   vise.on_tick(function(dt)
--       job:tick(dt)
--   end)

local MissionFlow = {}

local ZERO_HANDLE = string.rep("\0", 16)
local DEFAULT_MAX_TRANSITIONS_PER_TICK = 8

export type FlowStatus = "idle" | "running" | "completed" | "failed" | "aborted"

export type TrackEntityOpts = {
    delete: boolean?,
    claim_mission_entity: boolean?,
}

export type AbandonGuardOpts = {
    reason: string?,
    use_2d: boolean?,
    grace_ms: number?,
    require_entered: boolean?,
}

export type FlowContext = {
    name: string,
    state: string?,
    data: { [string]: any },
    transition: (self: FlowContext, next_state: string) -> boolean,
    fail: (self: FlowContext, reason: string) -> boolean,
    complete: (self: FlowContext, summary: any?) -> boolean,
    abort: (self: FlowContext, reason: string?) -> boolean,
    track_entity: (self: FlowContext, handle: string, opts: TrackEntityOpts?) -> boolean,
    untrack_entity: (self: FlowContext, handle: string) -> boolean,
    track_blip: (self: FlowContext, handle: number) -> boolean,
    untrack_blip: (self: FlowContext, handle: number) -> boolean,
    track_cleanup: (self: FlowContext, fn: () -> ()) -> () -> (),
    dispose_resources: (self: FlowContext, allow_natives: boolean?) -> (),
    elapsed_ms: (self: FlowContext) -> number,
    total_elapsed_ms: (self: FlowContext) -> number,
    timeout: (self: FlowContext, ms: number, reason: string?) -> (),
    clear_timeout: (self: FlowContext) -> (),
    remaining_ms: (self: FlowContext) -> number?,
    guard_player_death: (self: FlowContext, enabled: boolean?, reason: string?, grace_ms: number?) -> (),
    guard_abandon: (self: FlowContext, x: number, y: number, z: number, max_distance: number, opts: AbandonGuardOpts?) -> (),
    clear_abandon_guard: (self: FlowContext) -> (),
}

export type StateHooks = {
    on_enter: ((ctx: FlowContext) -> ())?,
    on_tick: ((ctx: FlowContext, dt_ms: number) -> ())?,
    on_exit: ((ctx: FlowContext) -> ())?,
}

export type FlowOpts = {
    auto_cleanup_on_unload: boolean?,
    max_transitions_per_tick: number?,
    on_complete: ((summary: any, ctx: FlowContext) -> ())?,
    on_fail: ((reason: string, ctx: FlowContext) -> ())?,
    on_abort: ((reason: string, ctx: FlowContext) -> ())?,
    on_transition: ((from_state: string?, to_state: string, ctx: FlowContext) -> ())?,
    on_error: ((stage: string, err: string) -> ())?,
}

-- Optional test/host hooks for deterministic offline testing without live game natives.
MissionFlow.hooks = {
    player_dead = nil :: (() -> boolean?)?,
    player_pos = nil :: (() -> (boolean, number, number, number))?,
    entity_exists = nil :: ((handle: string) -> boolean)?,
    delete_entity = nil :: ((handle: string) -> boolean)?,
    release_entity = nil :: ((handle: string) -> boolean)?,
    remove_blip = nil :: ((handle: number) -> boolean)?,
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

local function safe_log(msg: string)
    if type(vise) == "table" and type(vise.log) == "function" then
        pcall(vise.log, msg)
    end
end

local function make_handle_buffer(handle: string): buffer
    local b = buffer.create(16)
    buffer.writestring(b, 0, handle, 16)
    return b
end

local function entity_exists(handle: string): boolean
    if MissionFlow.hooks.entity_exists ~= nil then
        local ok, exists = pcall(MissionFlow.hooks.entity_exists, handle)
        return ok and exists == true
    end
    if not native_ready() then
        return false
    end
    local ok, exists = pcall(vise.native.call, "ENTITY::DOES_ENTITY_EXIST", "h->b", handle)
    return ok and exists == true
end

local function dispose_entity(handle: string, delete_mode: boolean, claim_mission: boolean)
    if not is_valid_handle(handle) then
        return
    end
    if delete_mode then
        if MissionFlow.hooks.delete_entity ~= nil then
            pcall(MissionFlow.hooks.delete_entity, handle)
            return
        end
        if not native_ready() or not entity_exists(handle) then
            return
        end
        if claim_mission then
            pcall(vise.native.call, "ENTITY::SET_ENTITY_AS_MISSION_ENTITY", "h,b,b->", handle, true, true)
        end
        local b = make_handle_buffer(handle)
        pcall(vise.native.call, "ENTITY::DELETE_ENTITY", "buf->", b)
        return
    end

    if MissionFlow.hooks.release_entity ~= nil then
        pcall(MissionFlow.hooks.release_entity, handle)
        return
    end
    if not native_ready() or not entity_exists(handle) then
        return
    end
    local b = make_handle_buffer(handle)
    pcall(vise.native.call, "ENTITY::SET_ENTITY_AS_NO_LONGER_NEEDED", "buf->", b)
end

local function dispose_blip(id: number): boolean
    if not is_finite(id) or id == 0 then
        return true
    end
    local bid = math.floor(id)
    if MissionFlow.hooks.remove_blip ~= nil then
        local ok, res = pcall(MissionFlow.hooks.remove_blip, bid)
        return ok and res == true
    end
    if not native_ready() then
        return false
    end
    local b = buffer.create(4)
    buffer.writei32(b, 0, bid)
    local ok = pcall(vise.native.call, "MAP::REMOVE_BLIP", "buf->", b)
    return ok and buffer.readi32(b, 0) == 0
end

local function query_player_dead(): boolean?
    if MissionFlow.hooks.player_dead ~= nil then
        local ok, dead = pcall(MissionFlow.hooks.player_dead)
        if ok and type(dead) == "boolean" then
            return dead
        end
        return nil
    end
    if not native_ready() then
        return nil
    end
    local ok_p, ped = pcall(vise.native.call, "PLAYER::PLAYER_PED_ID", "->h")
    if not ok_p or not is_valid_handle(ped) then
        return nil
    end
    local ok_d, dead = pcall(vise.native.call, "ENTITY::IS_ENTITY_DEAD", "h->b", ped)
    if ok_d and type(dead) == "boolean" then
        return dead
    end
    local ok_idx, pid = pcall(vise.native.call, "PLAYER::GET_PLAYER_INDEX", "->i32")
    if ok_idx and type(pid) == "number" then
        local ok_pd, pdead = pcall(vise.native.call, "PLAYER::IS_PLAYER_DEAD", "i32->b", pid)
        if ok_pd and type(pdead) == "boolean" then
            return pdead
        end
    end
    return nil
end

local function query_player_pos(): (boolean, number, number, number)
    if MissionFlow.hooks.player_pos ~= nil then
        local ok, valid, x, y, z = pcall(MissionFlow.hooks.player_pos)
        if ok and valid == true and is_finite(x) and is_finite(y) and is_finite(z) then
            return true, x, y, z
        end
        return false, 0.0, 0.0, 0.0
    end
    if not native_ready() then
        return false, 0.0, 0.0, 0.0
    end
    local ok_p, ped = pcall(vise.native.call, "PLAYER::PLAYER_PED_ID", "->h")
    if not ok_p or not is_valid_handle(ped) then
        return false, 0.0, 0.0, 0.0
    end
    local ok_c, x, y, z = pcall(vise.native.call, "ENTITY::GET_ENTITY_COORDS", "h,b->v3", ped, true)
    if ok_c and is_finite(x) and is_finite(y) and is_finite(z) then
        return true, x, y, z
    end
    return false, 0.0, 0.0, 0.0
end

type TrackedEntity = {
    handle: string,
    delete: boolean,
    claim_mission: boolean,
}

type AbandonGuard = {
    x: number,
    y: number,
    z: number,
    max_distance: number,
    reason: string,
    use_2d: boolean,
    grace_ms: number,
    elapsed_ms: number,
    require_entered: boolean,
    has_entered: boolean,
}

type DeathGuard = {
    enabled: boolean,
    reason: string,
    grace_ms: number,
    elapsed_ms: number,
}

type TerminalRequest = {
    kind: "complete" | "fail" | "abort",
    payload: any,
}

-- Global flow registry for automatic unload cleanup --------------------------

local all_flows: { any } = {}
local unload_registered = false

local function ensure_unload_hook()
    if unload_registered then
        return
    end
    if type(vise) == "table" and type(vise.on_unload) == "function" then
        local ok = pcall(vise.on_unload, function(reason: string)
            local allow_natives = reason ~= "shutdown"
            for _, flow in ipairs(all_flows) do
                if flow._auto_cleanup_on_unload and flow._status == "running" then
                    flow:_terminate("abort", "script_" .. tostring(reason), allow_natives)
                end
            end
        end)
        if ok then
            unload_registered = true
        end
    end
end

-- Context implementation -----------------------------------------------------

local Context = {}
Context.__index = Context

function Context:transition(next_state: string): boolean
    return self._flow:transition(next_state)
end

function Context:fail(reason: string): boolean
    return self._flow:fail(reason)
end

function Context:complete(summary: any?): boolean
    return self._flow:complete(summary)
end

function Context:abort(reason: string?): boolean
    return self._flow:abort(reason)
end

function Context:track_entity(handle: string, opts: TrackEntityOpts?): boolean
    if not is_valid_handle(handle) then
        return false
    end
    local o = opts or {}
    local list = self._flow._tracked_entities :: { TrackedEntity }
    for _, item in ipairs(list) do
        if item.handle == handle then
            item.delete = o.delete ~= false
            item.claim_mission = o.claim_mission_entity ~= false
            return true
        end
    end
    table.insert(list, {
        handle = handle,
        delete = o.delete ~= false,
        claim_mission = o.claim_mission_entity ~= false,
    })
    return true
end

function Context:untrack_entity(handle: string): boolean
    local list = self._flow._tracked_entities :: { TrackedEntity }
    for i, item in ipairs(list) do
        if item.handle == handle then
            table.remove(list, i)
            return true
        end
    end
    return false
end

function Context:track_blip(handle: number): boolean
    if not is_finite(handle) or handle == 0 then
        return false
    end
    local bid = math.floor(handle)
    local list = self._flow._tracked_blips :: { number }
    if table.find(list, bid) == nil then
        table.insert(list, bid)
    end
    return true
end

function Context:untrack_blip(handle: number): boolean
    if not is_finite(handle) then
        return false
    end
    local bid = math.floor(handle)
    local list = self._flow._tracked_blips :: { number }
    local idx = table.find(list, bid)
    if idx ~= nil then
        table.remove(list, idx)
        return true
    end
    return false
end

function Context:track_cleanup(fn: () -> ()): () -> ()
    assert(type(fn) == "function", "ctx:track_cleanup requires a function")
    local list = self._flow._tracked_cleanups :: { () -> () }
    table.insert(list, fn)
    return function()
        local idx = table.find(list, fn)
        if idx ~= nil then
            table.remove(list, idx)
        end
    end
end

function Context:dispose_resources(allow_natives: boolean?)
    self._flow:_dispose_resources(allow_natives ~= false)
end

function Context:elapsed_ms(): number
    return self._flow._stage_elapsed_ms
end

function Context:total_elapsed_ms(): number
    return self._flow._total_elapsed_ms
end

function Context:timeout(ms: number, reason: string?)
    if not is_finite(ms) or ms <= 0.0 then
        self._flow._stage_timeout_ms = nil
        self._flow._stage_timeout_reason = nil
        return
    end
    self._flow._stage_timeout_ms = ms
    self._flow._stage_timeout_reason = reason
end

function Context:clear_timeout()
    self._flow._stage_timeout_ms = nil
    self._flow._stage_timeout_reason = nil
end

function Context:remaining_ms(): number?
    local limit = self._flow._stage_timeout_ms
    if limit == nil then
        return nil
    end
    return math.max(0.0, limit - self._flow._stage_elapsed_ms)
end

function Context:guard_player_death(enabled: boolean?, reason: string?, grace_ms: number?)
    local on = enabled ~= false
    self._flow._death_guard = {
        enabled = on,
        reason = reason or "Player died",
        grace_ms = if is_finite(grace_ms) and (grace_ms :: number) > 0.0 then grace_ms :: number else 0.0,
        elapsed_ms = 0.0,
    } :: DeathGuard
end

function Context:guard_abandon(
    x: number,
    y: number,
    z: number,
    max_distance: number,
    opts: AbandonGuardOpts?
)
    if not (is_finite(x) and is_finite(y) and is_finite(z) and is_finite(max_distance) and max_distance > 0.0) then
        return
    end
    local o = opts or {}
    self._flow._abandon_guard = {
        x = x,
        y = y,
        z = z,
        max_distance = max_distance,
        reason = o.reason or "Left mission area",
        use_2d = o.use_2d ~= false,
        grace_ms = if is_finite(o.grace_ms) and (o.grace_ms :: number) > 0.0 then o.grace_ms :: number else 0.0,
        elapsed_ms = 0.0,
        require_entered = o.require_entered == true,
        has_entered = false,
    } :: AbandonGuard
end

function Context:clear_abandon_guard()
    self._flow._abandon_guard = nil
end

-- Flow implementation --------------------------------------------------------

local Flow = {}
Flow.__index = Flow

-- Creates a new deterministic mission/job state machine.
function MissionFlow.new(name: string, opts: FlowOpts?): any
    local flow_name = if type(name) == "string" and #name > 0 then name else "mission"
    local o = opts or {}
    local max_trans = if is_finite(o.max_transitions_per_tick) and (o.max_transitions_per_tick :: number) >= 1
        then math.floor(o.max_transitions_per_tick :: number)
        else DEFAULT_MAX_TRANSITIONS_PER_TICK

    local self: any = setmetatable({
        name = flow_name,
        _states = {} :: { [string]: StateHooks },
        _status = "idle" :: FlowStatus,
        _current_state = nil :: string?,
        _last_reason = nil :: string?,
        _last_summary = nil :: any,
        _total_elapsed_ms = 0.0,
        _stage_elapsed_ms = 0.0,
        _stage_timeout_ms = nil :: number?,
        _stage_timeout_reason = nil :: string?,
        _death_guard = nil :: DeathGuard?,
        _abandon_guard = nil :: AbandonGuard?,
        _tracked_entities = {} :: { TrackedEntity },
        _tracked_blips = {} :: { number },
        _pending_blips = {} :: { number },
        _tracked_cleanups = {} :: { () -> () },
        _pending_transition = nil :: string?,
        _pending_terminal = nil :: TerminalRequest?,
        _in_hook = false,
        _max_transitions = max_trans,
        _auto_cleanup_on_unload = o.auto_cleanup_on_unload ~= false,
        _on_complete = o.on_complete,
        _on_fail = o.on_fail,
        _on_abort = o.on_abort,
        _on_transition = o.on_transition,
        _on_error = o.on_error,
        _ctx = nil :: any,
    }, Flow)

    local ctx: any = setmetatable({
        name = flow_name,
        state = nil,
        data = {},
        _flow = self,
    }, Context)
    self._ctx = ctx

    table.insert(all_flows, self)
    if self._auto_cleanup_on_unload then
        ensure_unload_hook()
    end
    return self
end

-- Registers a stage definition (chainable: returns the flow).
function Flow:state(state_name: string, hooks: StateHooks): any
    assert(type(state_name) == "string" and #state_name > 0, "MissionFlow:state requires a non-empty state_name")
    assert(type(hooks) == "table", "MissionFlow:state requires a hooks table")
    self._states[state_name] = hooks
    return self
end

function Flow:_report_error(stage_label: string, err: any)
    local msg = tostring(err)
    if self._on_error ~= nil then
        pcall(self._on_error, stage_label, msg)
    else
        safe_log(string.format("mission_flow[%s]: error in %s: %s", self.name, stage_label, msg))
    end
end

function Flow:_invoke_hook(stage_label: string, fn: ((...any) -> ())?, ...: any): boolean
    if fn == nil then
        return true
    end
    local prev_in = self._in_hook
    self._in_hook = true
    local ok, err = pcall(fn, ...)
    self._in_hook = prev_in
    if not ok then
        self:_report_error(stage_label, err)
        return false
    end
    return true
end

function Flow:_dispose_resources(allow_natives: boolean)
    -- 1. Run custom cleanups in LIFO order (safe even on shutdown if user callbacks avoid natives).
    local cleanups = self._tracked_cleanups :: { () -> () }
    self._tracked_cleanups = {}
    for i = #cleanups, 1, -1 do
        local ok, err = pcall(cleanups[i])
        if not ok then
            self:_report_error("cleanup", err)
        end
    end

    -- 2. Remove tracked blips.
    local blips = self._tracked_blips :: { number }
    self._tracked_blips = {}
    if allow_natives then
        for _, bid in ipairs(blips) do
            if not dispose_blip(bid) then
                table.insert(self._pending_blips, bid)
            end
        end
    end

    -- 3. Delete or release tracked entities in LIFO order.
    local entities = self._tracked_entities :: { TrackedEntity }
    self._tracked_entities = {}
    if allow_natives then
        for i = #entities, 1, -1 do
            local item = entities[i]
            dispose_entity(item.handle, item.delete, item.claim_mission)
        end
    end
end

function Flow:_enter_state(next_state: string): boolean
    local hooks = self._states[next_state]
    if hooks == nil then
        self:_report_error("transition", "unknown state '" .. tostring(next_state) .. "'")
        return false
    end

    local prev_state = self._current_state
    if prev_state ~= nil then
        local prev_hooks = self._states[prev_state]
        if prev_hooks ~= nil and prev_hooks.on_exit ~= nil then
            self:_invoke_hook(prev_state .. ".on_exit", prev_hooks.on_exit, self._ctx)
        end
    end

    self._current_state = next_state
    self._ctx.state = next_state
    self._stage_elapsed_ms = 0.0
    self._stage_timeout_ms = nil
    self._stage_timeout_reason = nil

    if self._on_transition ~= nil then
        pcall(self._on_transition, prev_state, next_state, self._ctx)
    end

    local ok = self:_invoke_hook(next_state .. ".on_enter", hooks.on_enter, self._ctx)
    if not ok then
        self:_terminate("fail", "exception in " .. next_state .. ".on_enter", true)
        return false
    end
    return true
end

function Flow:_terminate(kind: "complete" | "fail" | "abort", payload: any, allow_natives: boolean): boolean
    if self._status ~= "running" then
        return false
    end

    local active_state = self._current_state
    -- Mark terminal state first so re-entrant calls inside on_exit/callbacks cannot recurse.
    self._status = if kind == "complete" then "completed" elseif kind == "fail" then "failed" else "aborted"
    self._pending_transition = nil
    self._pending_terminal = nil
    self._stage_timeout_ms = nil
    self._stage_timeout_reason = nil
    self._death_guard = nil
    self._abandon_guard = nil

    if kind == "complete" then
        self._last_summary = payload
        self._last_reason = nil
    else
        self._last_reason = tostring(payload or kind)
        self._last_summary = nil
    end

    if active_state ~= nil then
        local hooks = self._states[active_state]
        if hooks ~= nil and hooks.on_exit ~= nil then
            self:_invoke_hook(active_state .. ".on_exit", hooks.on_exit, self._ctx)
        end
    end

    self._current_state = nil
    self._ctx.state = nil
    self:_dispose_resources(allow_natives)

    if kind == "complete" and self._on_complete ~= nil then
        pcall(self._on_complete, payload, self._ctx)
    elseif kind == "fail" and self._on_fail ~= nil then
        pcall(self._on_fail, self._last_reason, self._ctx)
    elseif kind == "abort" and self._on_abort ~= nil then
        pcall(self._on_abort, self._last_reason, self._ctx)
    end
    return true
end

function Flow:_flush_pending()
    local hops = 0
    while self._status == "running" do
        if self._pending_terminal ~= nil then
            local req = self._pending_terminal
            self._pending_terminal = nil
            self:_terminate(req.kind, req.payload, true)
            return
        end
        if self._pending_transition == nil then
            return
        end
        hops += 1
        if hops > self._max_transitions then
            local stuck = self._pending_transition
            self._pending_transition = nil
            self:_terminate(
                "fail",
                "transition loop limit exceeded heading to '" .. tostring(stuck) .. "'",
                true
            )
            return
        end
        local target = self._pending_transition
        self._pending_transition = nil
        if not self:_enter_state(target) then
            return
        end
    end
end

-- Starts the flow at `initial_state` with optional initial blackboard table.
function Flow:start(initial_state: string, initial_data: { [string]: any }?): boolean
    if self._states[initial_state] == nil then
        self:_report_error("start", "unknown initial state '" .. tostring(initial_state) .. "'")
        return false
    end
    if self._status == "running" then
        self:_terminate("abort", "restarted", true)
    end

    self._status = "running"
    self._current_state = nil
    self._last_reason = nil
    self._last_summary = nil
    self._total_elapsed_ms = 0.0
    self._stage_elapsed_ms = 0.0
    self._stage_timeout_ms = nil
    self._stage_timeout_reason = nil
    self._death_guard = nil
    self._abandon_guard = nil
    self._pending_transition = nil
    self._pending_terminal = nil
    self._ctx.state = nil
    self._ctx.data = if type(initial_data) == "table" then initial_data else {}

    if not self:_enter_state(initial_state) then
        return false
    end
    self:_flush_pending()
    return self._status == "running" or self._status == "completed"
end

function Flow:transition(next_state: string): boolean
    if self._status ~= "running" then
        return false
    end
    if self._states[next_state] == nil then
        self:_report_error("transition", "unknown state '" .. tostring(next_state) .. "'")
        return false
    end
    if self._in_hook then
        self._pending_transition = next_state
        return true
    end
    local ok = self:_enter_state(next_state)
    if ok then
        self:_flush_pending()
    end
    return ok
end

function Flow:fail(reason: string): boolean
    if self._status ~= "running" then
        return false
    end
    local r = if type(reason) == "string" and #reason > 0 then reason else "failed"
    if self._in_hook then
        self._pending_terminal = { kind = "fail", payload = r }
        return true
    end
    return self:_terminate("fail", r, true)
end

function Flow:complete(summary: any?): boolean
    if self._status ~= "running" then
        return false
    end
    if self._in_hook then
        self._pending_terminal = { kind = "complete", payload = summary }
        return true
    end
    return self:_terminate("complete", summary, true)
end

function Flow:abort(reason: string?): boolean
    if self._status ~= "running" then
        return false
    end
    local r = if type(reason) == "string" and #reason > 0 then reason else "aborted"
    if self._in_hook then
        self._pending_terminal = { kind = "abort", payload = r }
        return true
    end
    return self:_terminate("abort", r, true)
end

function Flow:_retry_pending_blips()
    if #self._pending_blips == 0 then
        return
    end
    local remaining: { number } = {}
    for _, bid in ipairs(self._pending_blips) do
        if not dispose_blip(bid) then
            table.insert(remaining, bid)
        end
    end
    self._pending_blips = remaining
end

function Flow:_evaluate_guards(dt_ms: number): boolean
    -- 1. Stage timeout guard
    if self._stage_timeout_ms ~= nil and self._stage_elapsed_ms >= self._stage_timeout_ms then
        local reason = self._stage_timeout_reason
            or ("Stage '" .. tostring(self._current_state) .. "' timed out")
        self:_terminate("fail", reason, true)
        return false
    end

    -- 2. Opt-in player-death guard
    local dg = self._death_guard :: DeathGuard?
    if dg ~= nil and dg.enabled then
        dg.elapsed_ms += dt_ms
        if dg.elapsed_ms >= dg.grace_ms then
            local dead = query_player_dead()
            if dead == true then
                self:_terminate("fail", dg.reason, true)
                return false
            end
        end
    end

    -- 3. Opt-in distance-abandon guard
    local ag = self._abandon_guard :: AbandonGuard?
    if ag ~= nil then
        ag.elapsed_ms += dt_ms
        local ok_pos, px, py, pz = query_player_pos()
        if ok_pos then
            local dx = px - ag.x
            local dy = py - ag.y
            local dist_sq = if ag.use_2d
                then (dx * dx + dy * dy)
                else (dx * dx + dy * dy + (pz - ag.z) * (pz - ag.z))
            local limit_sq = ag.max_distance * ag.max_distance
            if dist_sq <= limit_sq then
                ag.has_entered = true
            elseif ag.elapsed_ms >= ag.grace_ms then
                if (not ag.require_entered) or ag.has_entered then
                    self:_terminate("fail", ag.reason, true)
                    return false
                end
            end
        end
    end

    return true
end

-- Advances the state machine by `dt_seconds` (from `vise.on_tick(dt)`).
function Flow:tick(dt_seconds: number?)
    self:_retry_pending_blips()
    if self._status ~= "running" then
        return
    end
    local d_sec = if is_finite(dt_seconds) and (dt_seconds :: number) > 0.0
        then math.min(dt_seconds :: number, 0.5)
        else (1.0 / 30.0)
    local dt_ms = d_sec * 1000.0

    self._total_elapsed_ms += dt_ms
    self._stage_elapsed_ms += dt_ms

    if not self:_evaluate_guards(dt_ms) then
        return
    end

    local active_state = self._current_state
    if active_state == nil then
        return
    end
    local hooks = self._states[active_state]
    if hooks ~= nil and hooks.on_tick ~= nil then
        local ok = self:_invoke_hook(active_state .. ".on_tick", hooks.on_tick, self._ctx, dt_ms)
        if not ok then
            self:_terminate("fail", "exception in " .. active_state .. ".on_tick", true)
            return
        end
    end

    self:_flush_pending()
end

function Flow:is_running(): boolean
    return self._status == "running"
end

function Flow:status(): FlowStatus
    return self._status
end

function Flow:current_state(): string?
    return self._current_state
end

function Flow:last_reason(): string?
    return self._last_reason
end

function Flow:last_summary(): any
    return self._last_summary
end

function Flow:elapsed_ms(): number
    return self._total_elapsed_ms
end

function Flow:stage_elapsed_ms(): number
    return self._stage_elapsed_ms
end

function Flow:context(): FlowContext
    return self._ctx
end

return MissionFlow
