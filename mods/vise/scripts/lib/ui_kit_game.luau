--!strict
-- VISE UI kit: the game's side (`scripts/lib/ui_kit_game.luau`)
--
-- What the kit needs from the game, for build 1.0.2.1: menu buttons read through
-- the game's own control actions (so any pad the game reads works, PlayStation
-- pads included, not only the XInput pads vise.input sees), gameplay controls
-- switched off while a menu is open, the screen size, and world-to-screen for
-- pinned labels. ui_kit installs it on the first tick with natives; nothing
-- here is needed offline. Every native below was traced before its first call.

local Input = require("ui_kit_input")

local G = {}

-- Each menu action is read from three action families (GAME_MENU_*,
-- SCRIPT_PAD_*, FRONTEND_*): which ones the game keeps mapped outside its own
-- menus differs, and reading one that is unmapped costs nothing.
local READ: { [string]: { number } } = {
    up = { 0x911CB09E, 0x0DC15ADD, 0x6319DB71 },
    down = { 0x4403F97F, 0xB1DA5574, 0x05CA7C52 },
    left = { 0xAD7FCC5B, 0x1AF81D9E, 0xA65EBAB4 },
    right = { 0x65F9EC5B, 0x82A9B758, 0xDEB34313 },
    accept = { 0x43DBF61F, 0x37933367, 0xC7B5340A },
    back = { 0x308588E6, 0x22A3B800, 0x156F7119 },
    alt = { 0xFBD7B3E6, 0xA4DB0458, 0x6DB8C62F },
    extra = { 0xD596CFB0, 0x771D6E13, 0x7C0162C0 },
    tab_left = { 0xCBD5B26E, 0xE624C062, 0xE885EF16 },
    tab_right = { 0x110AD1D2, 0x91E9231C, 0x17BEC168 },
}
local FAMILY = { "game menu", "script pad", "frontend" }
local RAW: { [string]: string } = {
    DPAD_UP = "up", DPAD_DOWN = "down", DPAD_LEFT = "left", DPAD_RIGHT = "right",
    A = "accept", B = "back", X = "alt", Y = "extra", LB = "tab_left", RB = "tab_right",
}

-- Gameplay actions switched off on pad 0 each tick while a menu is open (and
-- until the menu's buttons are let go after it closes). Never one the kit reads.
local BLOCK: { number } = {
    0x4CF871D0, -- phone
    0x0F39B3D4, -- radar mode
    0x972F8D1E, -- character wheel
    0xE8342FF2, -- multiplayer info
    0x580C4473, -- HUD special
    0xF1301666, -- vehicle headlight
    0xAC4BD4F1, -- wheel menu
    0xD9D0E1C0, -- jump
    0x8FFC75D6, -- sprint
    0xCEFD9220, -- enter vehicle
    0x07CE1E61, -- attack
    0xF84FA74F, -- aim
    0xB2F377E8, -- melee
    0xE30CD707, -- reload
    0xDE794E3E, -- cover
    0xDB096B85, -- duck
    0x06052D11, -- dive
    0x7DCA9C75, -- talk
    0xB73BCA77, -- context
    0xF19BE385, -- context secondary
    0x9469BE68, -- draw weapon
    0xCEE12B50, -- special ability
    0xD0842EDF, -- next weapon
    0xF78D7337, -- previous weapon
    0x7F8D09B8, -- next camera
    0x9959A6F0, -- look behind
    0xF8982F00, -- lock-on
    0xF63A17F9, 0x26A18F47, 0x09A92B8B, -- lock-on options
    0xF6BB7378, 0x424BD2D2, -- interact
    0xFEFAB9B4, -- vehicle exit
    0x63A0D258, -- horn
    0x65D24C98, -- handbrake
    0x22E0F7E7, 0x9785CE13, -- radio
    0x889A626F, -- vehicle weapon
    0x4D8FB4C1, 0xFDA83190, -- move
}

local call = require("ui_kit_draw").native_call
local tick_id = 0
local cache: { [number]: boolean } = {}
local cache_tick = -1
local seen: { [number]: boolean } = {}
local busy_ref: (() -> boolean)? = nil

local function pressed(hash: number, family: number, action: string): boolean
    if cache_tick ~= tick_id then
        table.clear(cache)
        cache_tick = tick_id
    end
    local v = cache[hash]
    if v == nil then
        local ok, r = pcall(call, "PAD::IS_CONTROL_PRESSED", "i32,u32->b", 0, hash)
        v = ok and r == true
        cache[hash] = v
        if v and not seen[hash] then
            -- quiet live data: which families fire, in and out of menus
            seen[hash] = true
            vise.log(string.format("ui_kit: game action %s (%s) fires, menu open: %s", action,
                FAMILY[family], tostring(busy_ref ~= nil and busy_ref())))
        end
    end
    return v
end

local function held_fn(action: string): () -> boolean
    local list = READ[action]
    return function()
        for i, h in ipairs(list) do
            if pressed(h, i, action) then
                return true
            end
        end
        return false
    end
end

local function block()
    for _, h in ipairs(BLOCK) do
        pcall(call, "PAD::DISABLE_CONTROL_ACTION", "i32,u32,b->", 0, h, false)
    end
end

-- The game's own pause look over the world (HUD_PauseMenu in the game's
-- TC_mods_APFX.xml: the effect its pause menu plays), on or off. Played and
-- stopped as the game's scripts do, after asking whether it plays (handlers
-- 0x03C0FC80 / 0x03C17370 / 0x03C0D5F0: a locked call into the effect queue,
-- no script-thread lookups). Returns whether the game took the call.
local PAUSE_LOOK = 0xF4089660 -- joaat("HUD_PauseMenu")
local look_on = false
local said_look: { [string]: boolean } = {}
function G.blur(on: boolean): boolean
    local ok, playing = pcall(call, "GRAPHICS::_IS_ANIMPOSTFX_STACKHASH_PLAYING", "u32->b", PAUSE_LOOK)
    if ok and (playing == true) ~= on then
        ok = pcall(call, if on then "GRAPHICS::_PLAY_ANIMPOSTFX_STACKHASH" else "GRAPHICS::_STOP_ANIMPOSTFX_STACKHASH",
            "u32->", PAUSE_LOOK)
    end
    look_on = on and ok
    local key = tostring(on) .. tostring(ok)
    if not said_look[key] then
        said_look[key] = true
        vise.log(string.format("ui_kit: pause look %s: %s (was playing: %s)", if on then "on" else "off",
            if ok then "ok" else "failed", tostring(playing)))
    end
    return ok
end

-- The screen size in pixels.
function G.screen(): (number?, number?)
    local bw, bh = buffer.create(8), buffer.create(8)
    local ok = pcall(call, "GRAPHICS::GET_ACTUAL_SCREEN_RESOLUTION", "buf,buf->", bw, bh)
    if not ok then
        return nil, nil
    end
    local w, h = buffer.readi32(bw, 0), buffer.readi32(bh, 0)
    if w < 320 or h < 200 or w > 16384 or h > 16384 then
        return nil, nil
    end
    return w, h
end

-- A world point to 0..1 screen coordinates, or nil off screen.
function G.world_to_screen(x: number, y: number, z: number): (number?, number?)
    local bx, by = buffer.create(8), buffer.create(8)
    local ok, on = pcall(call, "GRAPHICS::GET_SCREEN_COORD_FROM_WORLD_COORD", "v3,buf,buf->b", x, y, z, bx, by)
    if not ok or on ~= true then
        return nil, nil
    end
    return buffer.readf32(bx, 0), buffer.readf32(by, 0)
end

function G.entity_pos(handle: any): (number?, number?, number?)
    local ok, x, y, z = pcall(call, "ENTITY::GET_ENTITY_COORDS", "h,b->v3", handle, true)
    if not ok or type(x) ~= "number" then
        return nil, nil, nil
    end
    return x, y, z
end

-- Where the player's character stands (for labels' distances).
function G.player_pos(): (number?, number?, number?)
    local ok, ped = pcall(call, "PLAYER::PLAYER_PED_ID", "->h")
    if not ok or ped == nil then
        return nil, nil, nil
    end
    return G.entity_pos(ped)
end

-- Hooks the kit up to the game. `busy` answers whether a menu has the controls.
function G.install(ui: any)
    busy_ref = ui.busy
    local held: { [string]: () -> boolean } = {}
    for action in pairs(READ) do
        held[action] = held_fn(action)
    end
    for button, action in pairs(RAW) do
        held["raw:" .. button] = held[action]
    end
    Input.use_game_controls(held, block)
    ui.hooks.screen = G.screen
    ui.hooks.world_to_screen = G.world_to_screen
    ui.hooks.entity_pos = G.entity_pos
    ui.hooks.player_pos = G.player_pos
    if ui.hooks.blur == nil then -- a script (or test) may bring its own
        ui.hooks.blur = G.blur
        -- the kit that took the controls owns the look now: unloading this one
        -- must not stop it
        ui.hooks.blur_handoff = function()
            look_on = false
        end
    end
    -- no front-end sound ids are known for this build: ui.hooks.sound stays unset
    if vise.on_unload ~= nil then
        pcall(vise.on_unload, function(reason: string)
            if reason ~= "shutdown" and look_on then
                pcall(call, "GRAPHICS::_STOP_ANIMPOSTFX_STACKHASH", "u32->", PAUSE_LOOK)
            end
        end)
    end
end

-- Call once per tick before reading (reads are cached for one tick).
function G.next_tick()
    tick_id += 1
end

return G
