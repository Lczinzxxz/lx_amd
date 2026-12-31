-- Cases for tests/phone_folder.rs: the shipped scripts/vise_phone_folder.luau against a fake phone.
-- tests/phone_folder_host.cpp gives `run_folder_script()` and calls the function returned here with
-- a case's name.

local PHONE_OWN = 7 -- the surface the phone shows on its own
local PHONE_ENT = "phone"
local DT = 1 / 60

local phone = {
    in_hand = true,
    open = true,
    shown = PHONE_OWN,  -- what the phone reads back
    queued = {} :: { { id: number, at: number } },
    swap_ticks = 2,     -- how long a swap takes to read back
    stuck = false,      -- swaps never read back
}
local surfaces: { [number]: boolean } = { [PHONE_OWN] = true }
local tick = 0
local ticks: { (number) -> () } = {}
local unloads: { (string) -> () } = {}
local handlers: { [string]: { (any) -> () } } = {}
local pad: { [string]: boolean } = {}
local tile_opened = 0
local HOME_SELECT = 0xE15DE0A1
local select = { held = false, refuse = 0, calls = 0 } -- refuse: how many calls fail first
local overlay_busy = false -- an app has claimed the phone's screen
local logs: { string } = {}
local blocked = 0 -- the last tick phone controls were blocked in
local launches: { number } = {}
local on_launch: ((number) -> ())? = nil

local function owned(): number
    local n = -1 -- the phone's own does not count
    for _ in surfaces do
        n += 1
    end
    return n
end

local function put(id: number)
    assert(surfaces[id], "a freed surface was put on the phone: " .. id)
    table.insert(phone.queued, { id = id, at = tick + phone.swap_ticks })
end

local function settle()
    while not phone.stuck and phone.queued[1] ~= nil and phone.queued[1].at <= tick do
        phone.shown = table.remove(phone.queued, 1).id
    end
end

local function allocate(): number
    local id = 20
    while surfaces[id] do -- ids are used again once freed, as the title does
        id += 1
    end
    surfaces[id] = true
    return id
end

local function free(id: number)
    assert(id ~= PHONE_OWN and surfaces[id], "freed a surface that is not allocated: " .. id)
    surfaces[id] = nil
end

-- Failures raised under the folder script, which guards its native calls and events: step() raises them.
local errors: { string } = {}
local natives: { [string]: (...any) -> ...any } = {
    ["PLAYER::PLAYER_PED_ID"] = function() return "ped" end,
    ["MOBILE::_GET_MOBILE_PHONE_MODEL_FOR_PED"] = function() return 99 end,
    ["ENTITY::_GET_ENTITY_ATTACHED_TO_PED_RIGHT_HAND"] = function()
        return if phone.in_hand then PHONE_ENT else ""
    end,
    ["ENTITY::_GET_ENTITY_ATTACHED_TO_PED_LEFT_HAND"] = function() return "" end,
    ["ENTITY::GET_ENTITY_MODEL"] = function() return 99 end,
    ["ENTITY::DOES_ENTITY_EXIST"] = function() return phone.in_hand end,
    ["0x1C97BB4B57671734"] = function() return allocate() end,
    ["0xB349B42239365CDF"] = function(id) free(id) end,
    ["0x8322B5196D98C143"] = function(_, _, id) put(id) return 0 end,
    ["0x05DB53CE80F94EE6"] = function() return phone.shown end,
    ["0x92C93F43E72CA7D7"] = function() return 0 end,
    ["PAD::DISABLE_CONTROL_ACTION"] = function() blocked = tick end,
}

local G = getfenv(0) :: any
G.vise = {
    log = function(line: string) table.insert(logs, line) end,
    joaat = function(s: string)
        local h = 0
        for i = 1, #s do
            h = (h * 31 + string.byte(s, i)) % 4294967296
        end
        return h
    end,
    on_tick = function(f) table.insert(ticks, f) end,
    on_unload = function(f) table.insert(unloads, f) end,
    native = {
        available = function() return true end,
        handle_valid = function(h) return h == "ped" or (h == PHONE_ENT and phone.in_hand) end,
        call = function(name: string, _sig: string, ...)
            local f = natives[name]
            if f == nil then
                return nil
            end
            local r = table.pack(pcall(f, ...))
            if not r[1] then
                table.insert(errors, tostring(r[2]))
                return nil
            end
            return table.unpack(r, 2, r.n)
        end,
    },
    input = {
        is_key_down = function() return false end,
        pad_is_down = function(b: string) return pad[b] == true end,
        pad_axis = function() return 0 end,
    },
    events = {
        on = function(topic: string, f)
            handlers[topic] = handlers[topic] or {}
            table.insert(handlers[topic], f)
        end,
        emit = function(topic: string, payload)
            if topic == "pengvin_phone_folder:open" then
                table.insert(launches, payload.id)
                if on_launch ~= nil then
                    local ok, err = pcall(on_launch, payload.id)
                    if not ok then
                        table.insert(errors, tostring(err))
                    end
                end
            end
            for _, f in handlers[topic] or {} do
                f(payload)
            end
        end,
    },
    gameui = {
        available = function() return true end,
        picture_load = function() return "key" end,
        phone = {
            is_open = function() return phone.open end,
            app_add = function() return 1 end,
            app_remove = function() end,
            app_poll = function()
                local n = tile_opened
                tile_opened = 0
                return n
            end,
            screen_state = function()
                return { home_active = phone.open, native_overlay_busy = phone.open and overlay_busy }
            end,
            select_watch = function(hash, on)
                if hash ~= HOME_SELECT or type(on) ~= "boolean" then
                    table.insert(errors, "select_watch(" .. tostring(hash) .. ", " .. tostring(on) .. ")")
                end
                select.calls += 1
                if select.refuse > 0 then
                    select.refuse -= 1
                    return false, "unavailable"
                end
                select.held = on
                return true
            end,
        },
    },
}
G.require = function(name: string)
    assert(name == "ui_kit_draw", "unexpected require: " .. name)
    local draw: any = setmetatable({}, { __index = function() return function() end end })
    draw.backend = function() return "game" end
    draw.width = function() return 618 end
    return draw
end

local function step(n: number?)
    for _ = 1, n or 1 do
        tick += 1
        settle()
        for _, f in ticks do
            f(DT)
        end
        assert(#errors == 0, errors[1])
    end
end

local function press(button: string)
    pad[button] = true
    step()
    pad[button] = nil
end

-- A on the home screen's Apps tile: the phone never sees it while its Select is held.
local function pick_tile()
    if not select.held then
        tile_opened += 1
    end
end

local function logged(line: string): number
    local n = 0
    for _, l in logs do
        if l == "pengvin_phone_folder: " .. line then
            n += 1
        end
    end
    return n
end

local function open_folder()
    tile_opened = 1
    step(10 + phone.swap_ticks)
    assert(phone.shown ~= PHONE_OWN and owned() == 1, "the folder is not on the phone")
end

-- The phone shows its own surface and nothing else is allocated.
local function expect_clean(when: string)
    assert(phone.shown == PHONE_OWN, when .. ": the phone reads back surface " .. phone.shown)
    assert(owned() == 0, when .. ": " .. owned() .. " surface(s) left allocated")
end

-- A script phone app that opens on the tick it is signalled and, like the shipped ones, saves what
-- the phone reads back as the phone's own.
local function child_app()
    local app = { rt = -1, was = -1 }
    function app.open()
        app.rt = allocate()
        app.was = if phone.shown ~= app.rt then phone.shown else -1
        put(app.rt)
    end
    function app.close()
        if app.was > 0 then
            put(app.was)
        end
        free(app.rt)
        app.rt = -1
    end
    on_launch = function()
        expect_clean("as the app opens")
        app.open()
    end
    return app
end

local cases: { [string]: () -> () } = {}

function cases.app_gets_the_phones_own_surface()
    for _, swap_ticks in { 0, 1, 2, 10 } do
        phone.swap_ticks = swap_ticks
        local app = child_app()
        local before = #launches
        for round = 1, 3 do
            open_folder()
            press("A")
            step(15)
            assert(#launches == before + round, "the app was signalled " .. (#launches - before) .. " times, not " .. round)
            assert(app.was == PHONE_OWN, "the app saved surface " .. app.was)
            step(120) -- past every folder timeout: the app's page stays
            assert(phone.shown == app.rt and owned() == 1, "the folder disturbed the app's page")
            app.close()
            step(15)
            expect_clean("after the app closed")
        end
    end
end

function cases.app_that_closes_at_once()
    local app = child_app()
    local open = app.open
    app.open = function()
        open()
        app.close()
    end
    open_folder()
    press("A")
    step(120)
    assert(#launches == 1)
    expect_clean("after the app closed")
end

function cases.controls_stay_blocked_until_the_launch()
    phone.swap_ticks = 10
    open_folder()
    press("A")
    while #launches == 0 do
        assert(blocked == tick, "the phone took input while the launch was waiting")
        step()
    end
end

function cases.launch_goes_ahead_when_the_swap_never_reads_back()
    open_folder()
    phone.stuck = true
    press("A")
    step(30)
    assert(#launches == 0, "signalled while the phone read back the folder's surface")
    step(30)
    assert(#launches == 1, "never signalled")
    assert(owned() == 0, "the folder's surface was not freed")
    phone.stuck = false
    step(5)
    expect_clean("afterwards")
end

function cases.phone_put_away_during_the_launch()
    phone.swap_ticks = 10
    open_folder()
    press("A")
    phone.open = false
    step(120)
    assert(#launches == 0, "an app was launched on a phone that was put away")
    expect_clean("afterwards")
end

function cases.phone_entity_gone_during_the_launch()
    phone.swap_ticks = 10
    open_folder()
    press("A")
    phone.in_hand = false
    step(5)
    assert(#launches == 1 and owned() == 0)
end

function cases.folder_reopened_during_the_launch()
    phone.swap_ticks = 2
    open_folder()
    press("A")
    open_folder()
    assert(#launches == 0, "the replaced launch still went ahead")
    press("B")
    step(5)
    expect_clean("after going back")
end

function cases.launch_before_the_folder_is_on_the_phone()
    child_app()
    tile_opened = 1
    step()
    press("A")
    assert(#launches == 1 and owned() == 1, "the folder kept its surface")
end

function cases.native_app()
    phone.swap_ticks = 0
    open_folder()
    pad.DPAD_RIGHT = true
    step()
    pad.DPAD_RIGHT = nil
    press("A")
    assert(launches[1] == 102, "the native app was not signalled at once")
    step()
    expect_clean("after the launch")
end

function cases.back_and_phone_put_away()
    open_folder()
    press("B")
    step(5)
    expect_clean("after going back")
    open_folder()
    phone.open = false
    step(5)
    expect_clean("after the phone was put away")
end

function cases.phone_entity_gone_while_open()
    open_folder()
    phone.in_hand = false
    step(2)
    assert(owned() == 0, "the folder kept its surface without a phone")
    press("B")
    assert(owned() == 0)
end

function cases.unload()
    open_folder()
    unloads[1]("reload")
    assert(owned() == 0 and phone.queued[#phone.queued].id == PHONE_OWN)
end

function cases.unload_during_the_launch()
    phone.swap_ticks = 10
    open_folder()
    press("A")
    unloads[1]("reload")
    assert(owned() == 0 and phone.queued[#phone.queued].id == PHONE_OWN)
end

function cases.tile_pick_behind_an_open_app_is_dropped()
    local app = child_app()
    open_folder()
    press("A")
    step(15)
    assert(#launches == 1 and phone.shown == app.rt)
    overlay_busy = true
    local opened = logged("opened (mode=phone)")
    for _ = 1, 3 do -- A in the app's menu, which the home screen behind it takes too
        pad.A = true
        pick_tile()
        step()
        pad.A = nil
        step(15)
        assert(tile_opened == 0, "the pick was left queued")
        assert(phone.shown == app.rt and owned() == 1, "the folder took the app's screen")
        assert(blocked < tick - 15, "the folder blocked the app's controls")
        assert(not select.held, "the folder held Select under the app")
    end
    assert(logged("opened (mode=phone)") == opened and #launches == 1)
    app.close()
    overlay_busy = false
    step(15)
    expect_clean("after the app closed")
    pick_tile()
    step(5)
    assert(logged("opened (mode=phone)") == opened + 1, "the folder no longer opens")
end

function cases.opens_when_the_screen_state_is_unknown()
    local ph = vise.gameui.phone :: any
    overlay_busy = true
    for _, screen_state in {
        false, -- an older VISE
        function() return false, "unsupported" end,
        function() error("no") end,
        function() return {} end,
    } :: { any } do
        ph.screen_state = screen_state or nil
        open_folder()
        press("B")
        step(5)
        expect_clean("after going back")
    end
end

function cases.select_held_while_the_folder_is_up()
    phone.swap_ticks = 10
    assert(not select.held)
    tile_opened = 1
    step()
    assert(select.held, "not held on the tick the folder opened")
    step(30)
    assert(select.held and select.calls == 1, "called on every tick")
    pad.A = true
    step()
    while #launches == 0 do
        assert(select.held, "let go while the launch was waiting")
        pick_tile()
        step()
    end
    step(60)
    assert(select.held, "let go while A was still down")
    pick_tile()
    step(5)
    assert(logged("opened (mode=phone)") == 1, "the same press opened the folder again")
    pad.A = nil
    step(2)
    assert(select.held, "let go before the 3-tick settle after A was let go")
    step()
    assert(not select.held, "still held after 3 clear ticks")
    step(30)
    assert(select.calls == 2)
    pick_tile()
    step()
    assert(logged("opened (mode=phone)") == 2, "the tile no longer works")
end

function cases.select_held_until_the_closing_button_is_up()
    for _, launch in { false, true } do
        open_folder()
        if launch then -- a native app is signalled at once
            pad.DPAD_RIGHT = true
            step()
            pad.DPAD_RIGHT = nil
        end
        local button = if launch then "A" else "B"
        pad[button] = true
        step(30)
        assert(select.held, button .. " still down")
        pad[button] = nil
        step(2)
        assert(select.held, button .. " released before 3 clear ticks")
        step()
        assert(not select.held, button .. " let go")
        step(5)
    end
    assert(launches[1] == 102)
end

function cases.select_let_go_when_the_phone_is_put_away()
    open_folder()
    pad.A = true
    phone.open = false
    step()
    assert(not select.held, "held with the folder closed and no phone")
    pad.A = nil
    phone.open = true
    step(5)
    assert(not select.held)
end

function cases.select_let_go_on_unload()
    for _, reason in { "reload", "shutdown" } do
        tile_opened = 1
        step()
        assert(select.held)
        unloads[1](reason)
        assert(not select.held, "still held after unload: " .. reason)
        press("B")
        step(5)
    end
end

function cases.select_calls_are_tried_again()
    select.refuse = 3
    tile_opened = 1
    step(3)
    assert(not select.held)
    step()
    assert(select.held, "not tried again")
    press("B")
    select.refuse = 3
    step(2) -- 2 clear ticks left before settle reaches 3
    assert(select.held)
    step(3) -- 3 refused release attempts
    assert(select.held)
    step()
    assert(not select.held, "the release was not tried again")
    local calls = select.calls
    step(30)
    assert(select.calls == calls)
end

function cases.works_without_select_watch()
    (vise.gameui.phone :: any).select_watch = nil
    child_app()
    open_folder()
    press("A")
    step(15)
    assert(#launches == 1)
end

function cases.opening_and_closing_are_logged_once()
    open_folder()
    step(60)
    assert(logged("opened (mode=phone)") == 1 and logged("closed") == 0)
    press("B")
    step(60)
    assert(logged("opened (mode=phone)") == 1 and logged("closed") == 1)
    open_folder()
    press("A") -- the launch closes it too
    step(60)
    assert(logged("opened (mode=phone)") == 2 and logged("closed") == 2)
    phone.in_hand = false -- nothing to put the folder on: it is drawn over the screen
    tile_opened = 1
    step(5)
    assert(logged("opened (mode=screen)") == 1)
end

return function(name: string)
    local case = assert(cases[name], "no such case")
    G.run_folder_script()
    vise.events.emit("pengvin_phone_folder:apps", {
        apps = {
            { id = 101, name = "script_app", label = "Script" },
            { id = 102, name = "native_app", label = "Native", native_ui = true },
        },
    })
    step(2)
    case()
    assert(#errors == 0, errors[1])
end
