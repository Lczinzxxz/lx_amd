--!strict
-- VISE UI kit: input (`scripts/lib/ui_kit_input.luau`)
--
-- Turns the keyboard and the controller into menu actions, with key repeat on
-- held directions, and tells which device was used last so button hints can
-- show the right names. Sources, in order:
--   1. the game's own control actions (any controller the game reads,
--      PlayStation pads included), when this build's natives are known;
--   2. VISE's XInput pad read (vise.input.pad_*);
--   3. the keyboard (vise.input.is_down).
--
-- Actions: up, down, left, right, accept, back, alt, extra, tab_left,
-- tab_right. Input.poll(dt) once per tick; Input.pressed(action) is true on
-- the tick an action is pressed and on each repeat while it is held.

local Input = {}

local KEYS: { [string]: { string } } = {
    up = { "UP" },
    down = { "DOWN" },
    left = { "LEFT" },
    right = { "RIGHT" },
    accept = { "RETURN" },
    back = { "BACK" },
    alt = { "SPACE" },
    extra = { "F" },
    tab_left = { "Q" },
    tab_right = { "E" },
}

local PAD: { [string]: { string } } = {
    up = { "DPAD_UP" },
    down = { "DPAD_DOWN" },
    left = { "DPAD_LEFT" },
    right = { "DPAD_RIGHT" },
    accept = { "A" },
    back = { "B" },
    alt = { "X" },
    extra = { "Y" },
    tab_left = { "LB" },
    tab_right = { "RB" },
}

-- Names for button hints.
local PAD_NAMES = {
    accept = "A", back = "B", alt = "X", extra = "Y", tab_left = "LB", tab_right = "RB",
    up = "D-pad", down = "D-pad", left = "D-pad", right = "D-pad",
}
local KEY_NAMES = {
    accept = "Enter", back = "Backspace", alt = "Space", extra = "F", tab_left = "Q", tab_right = "E",
    up = "Arrows", down = "Arrows", left = "Arrows", right = "Arrows",
}

-- The game's own control reads. Each entry: a function returning true while
-- the action is held (or nil when unknown). Filled in by Input.use_game_controls.
local game_held: { [string]: () -> boolean } = {}
local game_block: (() -> ())? = nil

local REPEAT_FIRST = 0.38
local REPEAT_NEXT = 0.085
local REPEAT_FAST = 0.045
local FAST_AFTER = 1.6
local REPEATS = { up = true, down = true, left = true, right = true }
local ACTIONS = { "up", "down", "left", "right", "accept", "back", "alt", "extra", "tab_left", "tab_right" }

local state = {
    held = {} :: { [string]: number }, -- seconds held
    next_repeat = {} :: { [string]: number },
    pressed = {} :: { [string]: boolean },
    device = "keyboard",
    stick_dir = nil :: string?,
    keyboard_on = true,
    test = nil :: { [string]: boolean }?,
}
Input.state = state

local function call(f: any, ...): any
    local ok, v = pcall(f, ...)
    return if ok then v else nil
end

local function keyboard_held(action: string): boolean
    if not state.keyboard_on or not (vise and vise.input and vise.input.is_down) then
        return false
    end
    for _, k in ipairs(KEYS[action]) do
        if call(vise.input.is_down, k) == true then
            return true
        end
    end
    return false
end

local function pad_held(action: string): boolean
    if not (vise and vise.input and vise.input.pad_is_down) then
        return false
    end
    for _, b in ipairs(PAD[action]) do
        if call(vise.input.pad_is_down, b) == true then
            return true
        end
    end
    if vise.input.pad_axis and (action == "up" or action == "down" or action == "left" or action == "right") then
        local ly = call(vise.input.pad_axis, "LY") or 0
        local lx = call(vise.input.pad_axis, "LX") or 0
        if action == "up" and ly > 0.6 then
            return true
        elseif action == "down" and ly < -0.6 then
            return true
        elseif action == "left" and lx < -0.6 then
            return true
        elseif action == "right" and lx > 0.6 then
            return true
        end
    end
    return false
end

-- Lets the kit read the game's own controls: `held` maps action names to
-- functions that answer whether that control is held this frame, and `block`
-- (optional) stops the game acting on the menu's controls for this frame.
function Input.use_game_controls(held: { [string]: () -> boolean }, block: (() -> ())?)
    game_held = held
    game_block = block
end

-- Call every tick while a menu has focus so the game does not also act on the
-- presses (the character does not walk, the phone does not open).
function Input.block_game()
    if game_block ~= nil then
        pcall(game_block)
    end
end

-- Test hook: a table of held actions replaces every real source.
function Input.set_test(held: { [string]: boolean }?)
    state.test = held
end

-- Keyboard reads can be switched off (a mod that uses the arrows itself).
function Input.keyboard(on: boolean)
    state.keyboard_on = on
end

-- After a key, the keyboard-to-pad mapper's pad press can outlast the key by a
-- tick: pad reads that soon after a key do not switch the hints to the pad.
local KEY_GRACE = 0.3
local since_key = math.huge

function Input.poll(dt: number)
    table.clear(state.pressed)
    since_key += dt
    local key_now = false
    for _, action in ipairs(ACTIONS) do
        local down = false
        local device: string? = nil
        if state.test ~= nil then
            down = state.test[action] == true
            device = if down then state.device else nil
        else
            -- Keyboard first: the keyboard-to-pad mapper also presses the pad
            -- buttons (and so the game's actions) for mapped keys.
            local g = game_held[action]
            if keyboard_held(action) then
                down, device = true, "keyboard"
                key_now = true
            elseif g ~= nil and call(g) == true then
                down, device = true, if since_key < KEY_GRACE then nil else "pad"
            elseif pad_held(action) then
                down, device = true, if since_key < KEY_GRACE then nil else "pad"
            end
        end
        if down then
            if device ~= nil then
                state.device = device
            end
            local t = state.held[action]
            if t == nil then
                state.held[action] = 0
                state.pressed[action] = true
                state.next_repeat[action] = REPEAT_FIRST
            else
                t += dt
                state.held[action] = t
                if REPEATS[action] and t >= state.next_repeat[action] then
                    state.pressed[action] = true
                    state.next_repeat[action] = t + (if t > FAST_AFTER then REPEAT_FAST else REPEAT_NEXT)
                end
            end
        else
            state.held[action] = nil
            state.next_repeat[action] = nil
        end
    end
    if key_now then
        since_key = 0
    end
end

-- Takes what is held now as already pressed (a menu that just opened must not
-- see the press that opened it).
function Input.settle()
    Input.poll(0)
    table.clear(state.pressed)
    -- nor repeat a direction still held from the screen before (the stick that
    -- pointed at a wheel's choice): it acts again once let go
    for action in pairs(state.held) do
        state.next_repeat[action] = math.huge
    end
end

function Input.pressed(action: string): boolean
    return state.pressed[action] == true
end

function Input.held(action: string): boolean
    return state.held[action] ~= nil
end

-- Swallows an action's press for this tick (a parent widget used it).
function Input.consume(action: string)
    state.pressed[action] = nil
end

-- "pad" or "keyboard": the device of the last press.
function Input.device(): string
    return state.device
end

function Input.set_device(d: string)
    state.device = d
end

-- The button name for an action on the last used device.
function Input.name(action: string): string
    if state.device == "pad" then
        return PAD_NAMES[action] or action
    end
    return KEY_NAMES[action] or action
end

-- Change the keys or pad buttons of an action, e.g. Input.bind("accept", { "RETURN", "SPACE" }).
function Input.bind(action: string, keys: { string }?, pad: { string }?, key_name: string?, pad_name: string?)
    if keys ~= nil then
        KEYS[action] = keys
    end
    if pad ~= nil then
        PAD[action] = pad
    end
    if key_name ~= nil then
        KEY_NAMES[action] = key_name
    end
    if pad_name ~= nil then
        PAD_NAMES[action] = pad_name
    end
    if KEYS[action] == nil then
        KEYS[action] = {}
    end
    if PAD[action] == nil then
        PAD[action] = {}
    end
    if table.find(ACTIONS, action) == nil then
        table.insert(ACTIONS, action)
    end
end

-- A key or pad combo that toggles something (opening a menu): true once per press.
local toggles: { [string]: boolean } = {}
function Input.combo(id: string, key: string?, pad: { string }?): boolean
    local down = false
    if key ~= nil and state.keyboard_on and vise and vise.input and vise.input.is_down then
        down = call(vise.input.is_down, key) == true
        if down then
            state.device = "keyboard"
        end
    end
    if not down and pad ~= nil and #pad > 0 then
        local all = true
        for _, b in ipairs(pad) do
            local g = game_held["raw:" .. b]
            local held = (g ~= nil and call(g) == true)
                or (vise and vise.input and vise.input.pad_is_down and call(vise.input.pad_is_down, b) == true)
            if not held then
                all = false
                break
            end
        end
        if all then
            down = true
            state.device = "pad"
        end
    end
    if state.test ~= nil then
        down = state.test["combo:" .. id] == true
    end
    local was = toggles[id] == true
    toggles[id] = down
    return down and not was
end

return Input
