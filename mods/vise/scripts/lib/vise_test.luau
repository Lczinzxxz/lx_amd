--!strict
-- VISE mod tests (`scripts/lib/vise_test.luau`)
--
-- Writes tests for a Luau mod that `vise-manage test` (the vise-mod-test runner) runs offline,
-- with the mod's own scripts loaded against a fake game. Put test files in the mod's `tests`
-- folder, named `<anything>.test.luau`:
--
--   local T = require("vise_test")
--
--   T.fake("PLAYER::PLAYER_PED_ID", "h", 1)
--   T.fake("ENTITY::GET_ENTITY_COORDS", "v3", 100, 200, 30)
--
--   T.test("warps the player to the garage", function()
--       vise.events.emit("garage:warp")
--       T.wait(500)
--       local calls = T.calls("ENTITY::SET_ENTITY_COORDS", "h,v3,b,b,b,b")
--       T.equal(#calls, 1)
--       T.near(calls[1][2].x, -42.5)
--       T.logged("warped")
--   end)
--
-- The fake game: every known native answers, with zeros (false, 0, an empty handle) unless a
-- test fakes it. T.fake's types follow native signatures: i32, u32, i64, u64, f32, b, h (a
-- handle, given as a number), v3 (x, y, z). Natives that write into a buffer leave it as it is.
--
-- Each test file gets a fresh game with the mod loaded. Its tests run one after another in a
-- tick handler, so T.wait() lets game time pass; the mod's scripts share the game between the
-- tests of one file. A test passes unless it raises an error (T.* checks raise one with the
-- line); a script error in the mod while the tests run fails the file.

local T = {}

type Case = { name: string, fn: () -> () }

local cases: { Case } = {}
local reply: any = nil
local started = false

local function ask(name: string, payload: any): any
    reply = nil
    vise.events.emit(name, payload)
    local answer = reply
    reply = nil
    if answer == nil then
        error("vise_test: no answer from the test runner (run tests with `vise-manage test`)", 3)
    end
    if answer.error ~= nil then
        error("vise_test: " .. tostring(answer.error), 3)
    end
    return answer
end

vise.events.on("vise_test:reply", function(payload: any)
    reply = payload
end)

local MAX_SHOWN = 8 -- entries shown per table in a failure message

local function describe(v: any, depth: number?): string
    if type(v) == "string" then
        return string.format("%q", v)
    elseif type(v) == "table" then
        local x, y, z = v.x or v[1], v.y or v[2], v.z or v[3]
        if type(x) == "number" and type(y) == "number" and type(z) == "number" and next(v, next(v, next(v, next(v)))) == nil then
            return string.format("(%g, %g, %g)", x, y, z)
        end
        local level = (depth or 0) + 1
        if level > 3 then
            return "{...}"
        end
        local parts, n = {}, #v
        for i = 1, math.min(n, MAX_SHOWN) do
            table.insert(parts, describe(v[i], level))
        end
        local keys = {}
        for k in v do
            if not (type(k) == "number" and k >= 1 and k <= n and k % 1 == 0) then
                table.insert(keys, k)
            end
        end
        table.sort(keys, function(a, b) return tostring(a) < tostring(b) end)
        for _, k in keys do
            if #parts >= MAX_SHOWN then
                break
            end
            local name = if type(k) == "string" and string.match(k, "^[%a_][%w_]*$") then k else "[" .. describe(k, level) .. "]"
            table.insert(parts, name .. " = " .. describe(v[k], level))
        end
        if n + #keys > MAX_SHOWN then
            table.insert(parts, "...")
        end
        return "{" .. table.concat(parts, ", ") .. "}"
    end
    return tostring(v)
end

-- Tables are the same when they hold the same keys with the same values (cycles included).
local function same(a: any, b: any, seen: { [any]: { [any]: boolean } }): boolean
    if a == b then
        return true
    end
    if type(a) ~= "table" or type(b) ~= "table" then
        return false
    end
    local pairs_seen = seen[a]
    if pairs_seen ~= nil and pairs_seen[b] then
        return true -- already being compared further up
    end
    seen[a] = pairs_seen or {}
    seen[a][b] = true
    for k, v in a do
        if not same(v, b[k], seen) then
            return false
        end
    end
    for k in b do
        if a[k] == nil then
            return false
        end
    end
    return true
end

local function values(...: any): { any }
    return table.pack(...) :: any
end

-- Makes `native` answer with the given values from now on. `kind` is the native's return
-- types, as in its signature after `->` ("b", "i32", "v3", "h", or several: "b,f32").
function T.fake(native: string, kind: string, ...: any)
    local list = values(...)
    local packed: { any } = {}
    for i = 1, (list :: any).n do
        local v = list[i]
        if type(v) == "table" then
            -- A position as one value: { x, y, z } or { x =, y =, z = }.
            table.insert(packed, v.x or v[1])
            table.insert(packed, v.y or v[2])
            table.insert(packed, v.z or v[3])
        else
            table.insert(packed, v)
        end
    end
    ask("vise_test:fake", { native = native, kind = kind, values = packed })
end

-- Writes typed values into a `buf` out-parameter at 1-based argument slot `arg_index`
-- whenever `native` is called. `kind` accepts i32, u32, i64, u64, f32, b, v3, str, or bytes.
function T.fake_out_buf(native: string, arg_index: number, kind: string, ...: any)
    local list = values(...)
    local packed: { any } = {}
    for i = 1, (list :: any).n do
        local v = list[i]
        if type(v) == "table" then
            if v.x ~= nil or v.y ~= nil or v.z ~= nil then
                table.insert(packed, v.x or v[1])
                table.insert(packed, v.y or v[2])
                table.insert(packed, v.z or v[3])
            else
                for j = 1, #v do
                    table.insert(packed, v[j])
                end
            end
        else
            table.insert(packed, v)
        end
    end
    ask("vise_test:fake_out_buf", { native = native, arg = arg_index, kind = kind, values = packed })
end

-- Makes `native` return successive scripted results on each call, clamping to the last
-- entry once exhausted. Each element of `results` may be a scalar, a `{ x, y, z }` vec3
-- table, or a list of values matching `kind`.
function T.fake_seq(native: string, kind: string, results: { any })
    local packed_steps: { { any } } = {}
    for _, step in results do
        local row: { any } = {}
        if type(step) == "table" then
            if step.x ~= nil or step.y ~= nil or step.z ~= nil then
                table.insert(row, step.x or step[1])
                table.insert(row, step.y or step[2])
                table.insert(row, step.z or step[3])
            else
                for _, elem in step do
                    if type(elem) == "table" and (elem.x ~= nil or elem.y ~= nil or elem.z ~= nil) then
                        table.insert(row, elem.x or elem[1])
                        table.insert(row, elem.y or elem[2])
                        table.insert(row, elem.z or elem[3])
                    else
                        table.insert(row, elem)
                    end
                end
            end
        else
            table.insert(row, step)
        end
        table.insert(packed_steps, row)
    end
    ask("vise_test:fake_seq", { native = native, kind = kind, results = packed_steps })
end

-- Returns captured non-internal vise.events emitted since the last reset/clear, oldest first.
-- Pass `name` to filter to a specific event name. Each entry is `{ name = string, payload = any }`.
function T.events(name: string?): { { name: string, payload: any } }
    local answer = ask("vise_test:events", { name = name or "" })
    return answer.events or {}
end

-- Clears captured events without resetting native fakes or recorded calls.
function T.clear_events()
    ask("vise_test:clear_events", {})
end

-- Back to answering with zeros.
function T.unfake(native: string)
    ask("vise_test:unfake", { native = native })
end

-- Forgets every fake and every recorded call.
function T.reset()
    ask("vise_test:reset", {})
end

-- The calls the mod made to `native` since the last reset, oldest first (at most the last 64).
-- Each call is a list of its arguments read with `signature` (the argument types, as in the
-- signature before `->`): numbers, booleans, a handle as its number, v3 as { x, y, z }.
function T.calls(native: string, signature: string?): { { any } }
    local answer = ask("vise_test:calls", { native = native, signature = signature or "" })
    return answer.calls or {}
end

-- How many times the scripts' vise.log output contained `text` (plain text, not a pattern).
function T.log_count(text: string): number
    return ask("vise_test:logged", { text = text }).count or 0
end

-- Checks that some script logged `text`.
function T.logged(text: string, message: string?)
    if T.log_count(text) == 0 then
        error(message or ("expected a log line containing " .. describe(text)), 2)
    end
end

-- A handle as natives return it (for comparing with what a script stored).
function T.handle(id: number): string
    local b = buffer.create(16)
    buffer.writeu32(b, 0, id % 4294967296)
    buffer.writeu32(b, 4, id // 4294967296)
    return buffer.tostring(b)
end

-- Holds a keyboard key down until T.release, by the names vise.input takes ("F9", "E",
-- "SHIFT"). Only keys the tests press are down: the real keyboard is not read.
function T.hold(key: string)
    ask("vise_test:key", { key = key, down = true })
end

-- Lets go of a key held with T.hold.
function T.release(key: string)
    ask("vise_test:key", { key = key, down = false })
end

-- Presses a key and lets it go a tick later: the mod's vise.input.just_pressed(key) is true
-- on exactly one tick.
function T.press(key: string)
    ask("vise_test:key", { key = key, down = true })
    vise.wait(0)
    ask("vise_test:key", { key = key, down = false })
end

-- Controller input, by the names vise.input takes: buttons ("A", "CROSS", "DPAD_UP", "R2")
-- and axes ("LX", "LY", "RX", "RY" in -1..1, "LT", "RT" in 0..1). The pad counts as
-- connected once a test uses it; T.reset() unplugs it. Real controllers are not read.
function T.pad_hold(name: string)
    ask("vise_test:pad", { name = name, value = 1 })
end

function T.pad_release(name: string)
    ask("vise_test:pad", { name = name, value = 0 })
end

-- Presses a button and lets it go a tick later: vise.input.pad_just_pressed is true once.
function T.pad_press(name: string)
    ask("vise_test:pad", { name = name, value = 1 })
    vise.wait(0)
    ask("vise_test:pad", { name = name, value = 0 })
end

-- Sets a stick or trigger; it stays there until set again.
function T.pad_axis(name: string, value: number)
    ask("vise_test:pad", { name = name, value = value })
end

-- Triggers a real Luau hot-reload of `script_name` (or all mod scripts when omitted),
-- advancing game time so DirectoryWatch commits the reload (running vise.on_unload and
-- preserving vise.hot state across the reload).
function T.reload(script_name: string?): number
    local answer = ask("vise_test:reload", { script = script_name or "" })
    T.wait(600)
    return answer.reloaded or 0
end

-- Seeds `.data/<script_stem>.json` in the temporary workspace with `data` (a table).
-- Call before triggering a load/reload or before a script reads `vise.storage`.
function T.storage_seed(script_stem: string, data: { [string]: any })
    ask("vise_test:storage_seed", { stem = script_stem, data = data })
end

-- Reads `.data/<script_stem>.json` from the temporary workspace.
-- Returns `(data_table, exists_boolean)`.
function T.storage_read(script_stem: string): ({ [string]: any }, boolean)
    local answer = ask("vise_test:storage_read", { stem = script_stem })
    return (answer.data or {}) :: { [string]: any }, answer.exists == true
end

-- Lets `ms` milliseconds of game time pass (the mod's scripts keep ticking).
function T.wait(ms: number)
    local left = math.max(0, ms)
    repeat
        local step = math.min(left, 60000)
        vise.wait(step)
        left -= step
    until left <= 0
end

function T.equal(actual: any, expected: any, message: string?)
    if not same(actual, expected, {}) then
        error(string.format("%sexpected %s, got %s", if message then message .. ": " else "",
            describe(expected), describe(actual)), 2)
    end
end

function T.near(actual: number, expected: number, tolerance: number?, message: string?)
    local tol = tolerance or 1e-3
    -- Written as "not within" so a NaN (which compares false with everything) fails.
    if type(actual) ~= "number" or not (math.abs(actual - expected) <= tol) then
        error(string.format("%sexpected %s (within %g), got %s", if message then message .. ": " else "",
            describe(expected), tol, describe(actual)), 2)
    end
end

function T.truthy(value: any, message: string?)
    if not value then
        error(message or ("expected a true value, got " .. describe(value)), 2)
    end
end

function T.fail(message: string)
    error(message, 2)
end

-- Returns how many times `native_name` was called so far in this test.
function T.call_count(native_name: string): number
    return #T.calls(native_name)
end

-- Asserts `native_name` was called (at least once, or `expected_count` times if given).
function T.assert_called(native_name: string, expected_count: number?, message: string?)
    local count = T.call_count(native_name)
    if expected_count ~= nil then
        if count ~= expected_count then
            error(string.format("%sexpected %s to be called %d time(s), got %d",
                if message then message .. ": " else "", native_name, expected_count, count), 2)
        end
    elseif count == 0 then
        error(string.format("%sexpected %s to be called at least once, got 0",
            if message then message .. ": " else "", native_name), 2)
    end
end

-- Asserts `native_name` was never called in this test.
function T.assert_not_called(native_name: string, message: string?)
    local count = T.call_count(native_name)
    if count ~= 0 then
        error(string.format("%sexpected %s not to be called, got %d call(s)",
            if message then message .. ": " else "", native_name, count), 2)
    end
end

-- Fluent expectation builder: `T.expect(value):to_equal(...)`, `:to_contain(...)`,
-- `:to_match(...)`, `:to_be_truthy()`, `:to_be_falsy()`, `:to_be_near(...)`, `:to_throw(...)`.
function T.expect(actual: any): any
    local matcher = {}
    function matcher:to_equal(expected: any, message: string?)
        if not same(actual, expected, {}) then
            error(string.format("%sexpected %s, got %s", if message then message .. ": " else "",
                describe(expected), describe(actual)), 2)
        end
        return self
    end
    function matcher:to_contain(item: any, message: string?)
        local prefix = if message then message .. ": " else ""
        if type(actual) == "string" then
            if type(item) ~= "string" or string.find(actual, item, 1, true) == nil then
                error(string.format("%sexpected %s to contain %s", prefix, describe(actual), describe(item)), 2)
            end
            return self
        elseif type(actual) == "table" then
            for _, v in actual do
                if same(v, item, {}) then
                    return self
                end
            end
            error(string.format("%sexpected table %s to contain %s", prefix, describe(actual), describe(item)), 2)
        end
        error(string.format("%sto_contain requires a string or table, got %s", prefix, type(actual)), 2)
    end
    function matcher:to_match(pattern: string, message: string?)
        local prefix = if message then message .. ": " else ""
        if type(actual) ~= "string" or string.match(actual, pattern) == nil then
            error(string.format("%sexpected %s to match %s", prefix, describe(actual), describe(pattern)), 2)
        end
        return self
    end
    function matcher:to_be_truthy(message: string?)
        if not actual then
            error(message or ("expected a truthy value, got " .. describe(actual)), 2)
        end
        return self
    end
    function matcher:to_be_falsy(message: string?)
        if actual then
            error(message or ("expected a falsy value, got " .. describe(actual)), 2)
        end
        return self
    end
    function matcher:to_be_near(expected: number, tolerance: number?, message: string?)
        local tol = tolerance or 1e-3
        if type(actual) ~= "number" or not (math.abs(actual - expected) <= tol) then
            error(string.format("%sexpected %s (within %g), got %s", if message then message .. ": " else "",
                describe(expected), tol, describe(actual)), 2)
        end
        return self
    end
    function matcher:to_throw(pattern: string?, message: string?)
        local prefix = if message then message .. ": " else ""
        if type(actual) ~= "function" then
            error(prefix .. "to_throw requires a function", 2)
        end
        local ok, err = pcall(actual)
        if ok then
            error(prefix .. "expected function to throw, but it succeeded", 2)
        end
        if pattern ~= nil then
            local err_text = if type(err) == "string" then err else describe(err)
            if string.find(err_text, pattern, 1, true) == nil then
                error(string.format("%sexpected error matching %s, got %s", prefix, describe(pattern), describe(err_text)), 2)
            end
        end
        return self
    end
    return matcher
end

local names: { [string]: boolean } = {} -- test names taken so far

-- Adds a test. Tests run in the order they were added, starting on the first tick.
-- A name used twice gets " (2)" added, so each result line is one test.
function T.test(name: string, fn: () -> ())
    if started then
        error("vise_test: add tests when the file loads, not while they run", 2)
    end
    -- Two tests with one name would give two result lines nobody can tell apart.
    local base = tostring(name)
    local unique, n = base, 1
    while names[unique] do
        n += 1
        unique = string.format("%s (%d)", base, n)
    end
    names[unique] = true
    table.insert(cases, { name = unique, fn = fn })
end

vise.on_tick(function()
    if started then
        return
    end
    started = true
    local passed, failed = 0, 0
    for _, case in cases do
        local ok, err = pcall(case.fn)
        if ok then
            passed += 1
        else
            failed += 1
        end
        vise.events.emit("vise_test:result", {
            name = case.name,
            ok = ok,
            -- error({ code = 7 }) would print as "table: 0x..."; show what it held.
            message = if ok then nil elseif type(err) == "string" then err else "raised " .. describe(err),
        })
    end
    vise.events.emit("vise_test:done", { passed = passed, failed = failed })
end)

return T
