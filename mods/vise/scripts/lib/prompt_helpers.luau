--!strict
-- VISE Shared Interaction Prompt Module (`scripts/lib/prompt_helpers.luau`)
-- The game's own world interaction prompt (the "Y  BUY GUMBALL ($1)" kind) with
-- your own words, at a world position or on an entity (an object, vehicle or
-- ped), for VI 1.0.2.1 (VISE C ABI 1.1).
-- Loadable via `local Prompt = require("prompt_helpers")`.
--
--   local id = Prompt.at(x, y, z, "OPEN CRATE")      -- at a world position
--   local id = Prompt.on(entity, "SEARCH", 0, 0, 1)  -- on an entity, 1 m above it
--   if Prompt.pressed(id) then ... end               -- true once per press
--   Prompt.set_text(id, "SEARCHED")                  -- change the words any time
--   Prompt.remove(id)                                -- or Prompt.remove_all()
--
-- Threading Contract: every function here calls natives, so call them only
-- inside `vise.on_tick`. Call `Prompt.pressed` every tick for each prompt you
-- want presses from.
--
-- How it works (natives, in order):
--   PLAYER::_REGISTER_STANDALONE_INTERACTION(definition, x, y, z, entity,
--       vx, vy, vz, offset_flag, false, 0, false) -> id. With an entity the game
--       ignores x, y, z: a zero vector puts the prompt on the entity, and with
--       offset_flag = true the vector is an offset from the entity.
--   VISE::_SET_INTERACTION_PROMPT_TEXT(id, text): the words ("" = the button
--       only). Offered when the game's profile has hooks.interaction_text
--       (profiles/1.0.2.1.json does); without it the prompt has no words.
--   PLAYER::_GRANT_INTERACTION(id): the prompt shows once granted.
--   PLAYER::_GET_HAS_INTERACTION_BEEN_COMPLETED(id): true when pressed.
--   PLAYER::_UNREGISTER_STANDALONE_INTERACTION(id): removes it.
--   PLAYER::IS_PLAYER_CONTROL_ON(id): really "is this interaction valid".
--
-- A prompt belongs to the game script VISE was ticking in when it was made, and
-- goes away when that script ends or a save is loaded: check `Prompt.exists`
-- and make it again if you need it to stay. On hosts with vise.on_unload,
-- reloading or removing the script requests removal of its remaining prompts.
-- Remove them yourself when disabling the feature while the script stays loaded.

local Prompt = {}

-- A plain press prompt definition in game 1.0.2.1.
Prompt.DEFINITION = 0x86466347
-- Longest text in bytes (UTF-8).
Prompt.MAX_TEXT = 255

local NO_ENTITY = string.rep("\0", 16)

-- Prompts made through this module.
local mine: { [number]: boolean } = {}
-- Whether each prompt read as pressed on the last Prompt.pressed call.
local was_pressed: { [number]: boolean } = {}

local function is_finite_number(v: unknown): boolean
    return type(v) == "number" and v == v and v ~= math.huge and v ~= -math.huge
end

local function is_valid_id(id: unknown): boolean
    if not is_finite_number(id) then
        return false
    end
    local n = id :: number
    return n ~= 0 and n == math.floor(n)
end

-- A hash as a signed 32-bit number, for "i32" arguments.
local function signed(h: number): number
    return if h >= 0x80000000 then h - 0x100000000 else h
end

local function text_error(text: unknown): string?
    if type(text) ~= "string" then
        return "text is not a string"
    end
    if #text > Prompt.MAX_TEXT then
        return string.format("text is %d bytes; at most %d", #text, Prompt.MAX_TEXT)
    end
    if string.find(text, "%c") then
        return "text has a control character"
    end
    return nil
end

-- Changes a prompt's words ("" leaves the button only). Returns true, or false
-- and why not.
function Prompt.set_text(id: number, text: string): (boolean, string?)
    if not is_valid_id(id) then
        return false, "not an interaction id"
    end
    local bad = text_error(text)
    if bad then
        return false, bad
    end
    if not vise.native.available() then
        return false, "natives are not available here"
    end
    local b = buffer.create(#text + 1) -- zero-filled, so the last byte is the NUL
    buffer.writestring(b, 0, text)
    local ok, err = pcall(vise.native.call, "VISE::_SET_INTERACTION_PROMPT_TEXT", "i32,buf->", id, b)
    if not ok then
        return false, tostring(err)
    end
    return true, nil
end

local function make(x: number, y: number, z: number, entity: string, vx: number, vy: number, vz: number,
    offset_flag: boolean, text: unknown): (number?, string?)
    local bad = text_error(text)
    if bad then
        return nil, bad
    end
    if not vise.native.available() then
        return nil, "natives are not available here"
    end
    local ok, id = pcall(vise.native.call, "PLAYER::_REGISTER_STANDALONE_INTERACTION",
        "i32,v3,h,v3,b,b,i32,b->i32", signed(Prompt.DEFINITION), x, y, z, entity, vx, vy, vz,
        offset_flag, false, 0, false)
    if not ok then
        return nil, tostring(id)
    end
    if type(id) ~= "number" or id == 0 then
        return nil, "the game made no interaction"
    end
    local text_ok, text_err = Prompt.set_text(id, text :: string)
    local granted, grant_err = pcall(vise.native.call, "PLAYER::_GRANT_INTERACTION", "i32->", id)
    if not granted then
        -- An interaction that is never granted never shows; take it back.
        local removed = pcall(vise.native.call, "PLAYER::_UNREGISTER_STANDALONE_INTERACTION", "i32->", id)
        if not removed then
            mine[id] = true -- Prompt.remove / remove_all can try again
        end
        return nil, "the prompt could not be shown: " .. tostring(grant_err)
    end
    mine[id] = true
    was_pressed[id] = nil
    if not text_ok then
        return id, "made without words: " .. tostring(text_err)
    end
    return id, nil
end

-- A prompt at a world position. Returns its id, or nil and why not. A second
-- result next to an id means the prompt was made but its words were not set.
function Prompt.at(x: number, y: number, z: number, text: string?): (number?, string?)
    if not is_finite_number(x) or not is_finite_number(y) or not is_finite_number(z) then
        return nil, "position is not three finite numbers"
    end
    if x == 0 and y == 0 and z == 0 then
        return nil, "the game refuses a prompt at 0, 0, 0"
    end
    local words: unknown = if text == nil then "" else text
    return make(x, y, z, NO_ENTITY, 0, 0, 0, false, words)
end

-- A prompt on an entity (a 16-byte handle from a native such as
-- PLAYER::PLAYER_PED_ID or PED::GET_VEHICLE_PED_IS_USING), optionally offset
-- from it by ox, oy, oz metres. It goes with the entity; an entity that does
-- not exist gives no prompt.
function Prompt.on(entity: string, text: string?, ox: number?, oy: number?, oz: number?): (number?, string?)
    if type(entity) ~= "string" or #entity ~= 16 or entity == NO_ENTITY then
        return nil, "not an entity handle"
    end
    local vx: unknown = if ox == nil then 0 else ox
    local vy: unknown = if oy == nil then 0 else oy
    local vz: unknown = if oz == nil then 0 else oz
    if not is_finite_number(vx) or not is_finite_number(vy) or not is_finite_number(vz) then
        return nil, "offset is not three finite numbers"
    end
    local nx, ny, nz = vx :: number, vy :: number, vz :: number
    local offset = nx ~= 0 or ny ~= 0 or nz ~= 0
    local words: unknown = if text == nil then "" else text
    return make(0, 0, 0, entity, nx, ny, nz, offset, words)
end

-- True while the game still has the prompt.
function Prompt.exists(id: number): boolean
    if not is_valid_id(id) or not vise.native.available() then
        return false
    end
    local ok, valid = pcall(vise.native.call, "PLAYER::IS_PLAYER_CONTROL_ON", "i32->b", id)
    return ok and valid == true
end

-- True once each time the player presses the prompt. Call it every tick.
function Prompt.pressed(id: number): boolean
    if not is_valid_id(id) or not vise.native.available() then
        return false
    end
    local ok, completed = pcall(vise.native.call, "PLAYER::_GET_HAS_INTERACTION_BEEN_COMPLETED", "i32->b", id)
    local now = ok and completed == true
    local before = was_pressed[id] == true
    was_pressed[id] = if now then true else nil
    return now and not before
end

-- Removes a prompt this module made (other ids are left alone). Returns true
-- once the game no longer has it. Returns false and why when the game could
-- not be asked or the removal failed; the prompt is still this module's, so
-- Prompt.remove / remove_all can try again.
function Prompt.remove(id: number): (boolean, string?)
    if not is_valid_id(id) or not mine[id] then
        return false, "not a prompt this module made"
    end
    if not vise.native.available() then
        return false, "natives are not available here"
    end
    local ok, valid = pcall(vise.native.call, "PLAYER::IS_PLAYER_CONTROL_ON", "i32->b", id)
    if not ok then
        return false, tostring(valid)
    end
    if valid == true then
        local removed, err = pcall(vise.native.call, "PLAYER::_UNREGISTER_STANDALONE_INTERACTION", "i32->", id)
        if not removed then
            return false, tostring(err)
        end
    end
    mine[id] = nil
    was_pressed[id] = nil
    return true, nil
end

-- Removes every prompt this module made. Returns true, or false and the first
-- reason when one could not be removed (it stays to try again).
function Prompt.remove_all(): (boolean, string?)
    local ids = {}
    for id in mine do
        table.insert(ids, id)
    end
    local all, why = true, nil
    for _, id in ids do
        local ok, err = Prompt.remove(id)
        if not ok then
            all = false
            why = why or err
        end
    end
    return all, why
end

-- Shutdown runs outside the script tick, where native calls are unavailable.
if type(vise.on_unload) == "function" then
    local registered, why = pcall(vise.on_unload, function(reason: string)
        if reason ~= "shutdown" then
            Prompt.remove_all()
        end
    end)
    if not registered then
        vise.log("Prompt: could not register unload cleanup: " .. tostring(why))
    end
end

return Prompt
