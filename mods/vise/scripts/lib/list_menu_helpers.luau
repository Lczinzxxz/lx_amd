--!strict
-- VISE Shared List Menu Module (`scripts/lib/list_menu_helpers.luau`)
-- The game's own vertical list menu (the kind a fridge or a cupboard opens:
-- (A) on the highlighted row, dots on the others, BACK (B) at the bottom
-- right) with your own rows, and which row the player picked, for VI
-- 1.0.2.1 (VISE C ABI 1.1).
-- Loadable via `local ListMenu = require("list_menu_helpers")`.
--
--   ListMenu.open({ "Wave", { text = "Sit down", enabled = false }, "Leave" })
--   local event, row = ListMenu.update()  -- every tick, open or not
--   if event == "picked" then ... end     -- A on `row` (1-based); the list closed
--   if event == "back" then ... end       -- B; the list closed
--   if event == "blocked" then ... end    -- A on a greyed `row`; the list stays open
--   ListMenu.set_enabled(2, true)         -- grey (false) or un-grey a row while open
--   ListMenu.close()                      -- close it yourself any time
--
-- A row is your own words (a string), or a game text label (its joaat hash, a
-- number) shown with the game's words, or a table { text = words or label,
-- enabled = false } for a greyed row (enabled defaults to true). Options for
-- ListMenu.open:
--   highlight = n      start on row n (default 1)
--   stay_open = true   A reports the pick and leaves the list open; B closes it
--   x, y, z            pin the list to a world position (see below)
-- The game's list-menu natives expose no verified colour or text scale
-- controls. Inline colour/size markup in borrowed labels is unverified in
-- this menu on 1.0.2.1; use enabled = false for the native greyed style.
--
-- Threading Contract: every function here calls natives, so call them only
-- inside `vise.on_tick`. Call `ListMenu.update` once every tick, whether or
-- not the list is open: it reads the buttons and keeps the highlight right.
--
-- How it works (natives, in order):
--   TASK::_TASK_CLEAR_LIST_MENU_ITEMS(): empties the game's list.
--   Per row: HUD::_CREATE_LOCALIZED_TEXT(0, label, 0) -> text, then
--       HUD::_INSERT_LIST_MENU_ITEM(text, true, enabled, true, -1) appends it
--       (enabled false draws it greyed).
--   HUD::_SET_ENTITY_LIST_MENU_HIGHLIGHT(row - 1): the highlighted row.
--   HUD::_OPEN_LIST_MENU_AT_COORDS(x, y, z, 0, 0): shows it. At 0, 0, 0 it is
--       a plain list in mid-screen. At a world position the list scrolls so
--       the highlighted row sits on that point's place on screen, which can
--       put rows off screen.
--   PAD::IS_CONTROL_PRESSED(0, INPUT_GAME_MENU_UP / _DOWN / _ACCEPT /
--       _CANCEL): the buttons, read every tick. A press is a button that is
--       down on this tick and was up on the last. (IS_CONTROL_JUST_PRESSED is
--       true only on the game frame the button went down; a script tick
--       doesn't come every frame, so it missed quick taps the list itself saw.)
--       A button already down when the list opens, such as the A that opened
--       it, is no press until it is let go. Gameplay input is off while the
--       list is open.
--   HUD::_UPDATE_LIST_MENU_ITEM_STATE(enabled, row - 1): greys a row of the
--       open list or makes it white again (ListMenu.set_enabled).
--   HUD::_CLOSE_LIST_MENU(): takes it away. The game never closes the list on
--       A or B by itself; this module does.
--
-- Your own words: a row's text must come from a text label the game has. For
-- a row of your words the module lends one label from ListMenu.LABEL_POOL your
-- words (VISE::_SET_TEXT_LABEL, offered when the game's profile has
-- hooks.text_labels; profiles/1.0.2.1.json does) while the list is open, and
-- gives it back (VISE::_CLEAR_TEXT_LABEL) when the list closes. One label per
-- row: rows sharing one label did not keep their own words. While lent, a
-- label shows your words everywhere the game shows it, so the pool holds
-- labels the game rarely shows; replace ListMenu.LABEL_POOL with your own list
-- if one of them clashes with your mod, and don't set words on the pool's
-- labels yourself. The game shows rows in capitals. VISE keeps every distinct
-- set of words for as long as the game runs (64 KiB in all), so keep row
-- words fixed rather than putting a counter or a timer in them.
--
-- The highlight: no native reads it back. The game moves it on each d-pad
-- press and wraps at both ends, so the module follows the presses itself.
-- Setting the highlight on the tick of a press moves it twice, so the module
-- sets it again only once the buttons are quiet: about 15 ticks after a
-- press, 5 after opening and 10 after a pick that leaves the list open (the
-- tick of the press counts as the first). That puts the game back in step if
-- it ever missed a press.
--
-- Greyed rows: the game draws a greyed row in grey (a grey (A) when it is
-- highlighted, a grey dot when not), but the highlight still stops on it and
-- A on it still reaches the script, so the module reports that A as
-- "blocked" (with the row) and leaves the list open. The module keeps its own
-- record of which rows are greyed (ListMenu.is_enabled); the game's own,
-- HUD::_GET_IS_UI_LIST_MENU_ITEM_ENABLED, reads row n (0-based) at index n + 2.
--
-- Good to know:
--   * The game has one list: opening one replaces whatever list is on screen,
--     and the module can't see a list closed or replaced by anything else
--     (another script, a save load). Call ListMenu.close() when the reason for
--     your list goes away.
--   * Long lists scroll: the game shows about three rows at a time around the
--     highlight (with the highlight on the last row of three, only the last
--     two are on screen).
--   * The game's idle camera (after about 30 s without input) hides the list
--     until the player presses any button.
--   * Reloading or removing the script closes its list and restores lent
--     labels on hosts with vise.on_unload. Close it yourself when disabling
--     the feature while the script stays loaded.

local ListMenu = {}

-- Most rows in one list. The default label pool has 12 labels, and longer
-- lists have not been tried in the game.
ListMenu.MAX_ROWS = 12
-- Longest words for one row, in bytes (UTF-8).
ListMenu.MAX_WORDS = 255
-- Text labels lent to rows of your own words, in this order (label names, as
-- for vise.joaat). Labels the game does not have are skipped.
ListMenu.LABEL_POOL = {
    "INTERACT_DEFUSE", "INTERACT_THREATEN", "INTERACT_INTIMIDATE", "INTERACT_LOOT",
    "INTERACT_ROB", "INTERACT_INSPECT", "INTERACT_SEARCH", "INTERACT_SELL",
    "INTERACT_GIVE", "INTERACT_HELP", "INTERACT_BUY", "INTERACT_DRINK",
}

export type RowSpec = {
    text: string | number,
    enabled: boolean?,
}
export type Row = string | number | RowSpec
export type Options = {
    highlight: number?,
    stay_open: boolean?,
    x: number?,
    y: number?,
    z: number?,
}

local PLAYER_CONTROL = 0
local UP = vise.joaat("INPUT_GAME_MENU_UP")
local DOWN = vise.joaat("INPUT_GAME_MENU_DOWN")
local ACCEPT = vise.joaat("INPUT_GAME_MENU_ACCEPT")
local CANCEL = vise.joaat("INPUT_GAME_MENU_CANCEL")
local BUTTONS = { UP, DOWN, ACCEPT, CANCEL }
local NO_TEXT = "0x" .. string.rep("0", 16) -- a u64 result of 0, as Luau gets it

-- Ticks before the highlight is set again, counting the tick of the press,
-- the open or the pick (see above).
local QUIET_AFTER_PRESS = 15
local QUIET_AFTER_OPEN = 5
local QUIET_AFTER_PICK = 10

local is_open = false
local row_count = 0
local highlight = 0 -- the game's row number (0-based)
local stays_open = false
local enabled: { boolean } = {} -- per row (1-based) of the open list, or the last one
local sync_in = -1 -- ticks until the highlight is set again; -1 = none
local lent: { number } = {} -- labels lent to the open list's rows
local cleaned_up = false
local was_down: { [number]: boolean } = {} -- per button, down on the last tick

local function is_finite_number(v: unknown): boolean
    return type(v) == "number" and v == v and v ~= math.huge and v ~= -math.huge
end

local function is_u32(v: unknown): boolean
    if not is_finite_number(v) then
        return false
    end
    local n = v :: number
    return n >= 0 and n <= 0xFFFFFFFF and n == math.floor(n)
end

local function words_error(words: string): string?
    if #words == 0 then
        return "words are empty"
    end
    if #words > ListMenu.MAX_WORDS then
        return string.format("words are %d bytes; at most %d", #words, ListMenu.MAX_WORDS)
    end
    if string.find(words, "%c") then
        return "words have a control character"
    end
    return nil
end

-- The words as VISE::_SET_TEXT_LABEL wants them: a buffer ending in a NUL.
local function words_buffer(words: string): buffer
    local b = buffer.create(#words + 1) -- zero-filled, so the last byte is the NUL
    buffer.writestring(b, 0, words)
    return b
end

local function give_labels_back()
    for _, label in lent do
        pcall(vise.native.call, "VISE::_CLEAR_TEXT_LABEL", "u32->b", label)
    end
    table.clear(lent)
end

-- Once, before anything else: words a reload of the script left on the pool's
-- labels go back. (Natives are unavailable while a script loads, so this
-- waits for the first call from a tick where natives are available.)
local function clean_up_once()
    if cleaned_up or not vise.native.available() then
        return
    end
    cleaned_up = true
    for _, name in ListMenu.LABEL_POOL do
        if type(name) == "string" then
            if not pcall(vise.native.call, "VISE::_CLEAR_TEXT_LABEL", "u32->b", vise.joaat(name)) then
                return -- this VISE has no text labels (or no natives here)
            end
        end
    end
end

local function set_highlight(row: number)
    pcall(vise.native.call, "HUD::_SET_ENTITY_LIST_MENU_HIGHLIGHT", "i32->", row)
end

local function is_down(action: number): boolean
    local ok, down = pcall(vise.native.call, "PAD::IS_CONTROL_PRESSED", "i32,u32->b", PLAYER_CONTROL, action)
    return ok and down == true
end

-- Buttons down as the list opens are no press until let go.
local function note_held_buttons()
    for _, action in BUTTONS do
        was_down[action] = is_down(action)
    end
end

-- The buttons that went down since the last tick.
local function presses(): { [number]: boolean }
    local pressed: { [number]: boolean } = {}
    for _, action in BUTTONS do
        local down = is_down(action)
        pressed[action] = down and not was_down[action]
        was_down[action] = down
    end
    return pressed
end

-- Empties the game's list and gives lent labels back after a failed open.
local function abandon(why: string): (boolean, string?)
    pcall(vise.native.call, "TASK::_TASK_CLEAR_LIST_MENU_ITEMS", "->")
    give_labels_back()
    return false, why
end

-- Closes the list if this module opened it, and gives its labels back.
function ListMenu.close()
    if is_open then
        pcall(vise.native.call, "HUD::_CLOSE_LIST_MENU", "->")
        is_open = false
        sync_in = -1
    end
    give_labels_back()
end

-- Opens the list with these rows (1 to ListMenu.MAX_ROWS), replacing a list
-- this module has open. Returns true, or false and why not.
function ListMenu.open(rows: { Row }, options: Options?): (boolean, string?)
    clean_up_once()
    if type(rows) ~= "table" then
        return false, "rows is not a table"
    end
    if options ~= nil and type(options) ~= "table" then
        return false, "options is not a table"
    end
    local opts: Options = options or {}
    local count = #rows
    if count == 0 then
        return false, "no rows"
    end
    if count > ListMenu.MAX_ROWS then
        return false, string.format("%d rows; at most %d", count, ListMenu.MAX_ROWS)
    end
    local first = if opts.highlight == nil then 1 else opts.highlight
    if type(first) ~= "number" or first < 1 or first > count or first ~= math.floor(first) then
        return false, "highlight is not one of the rows"
    end
    if opts.stay_open ~= nil and type(opts.stay_open) ~= "boolean" then
        return false, "stay_open is not true or false"
    end
    local ox: unknown = if opts.x == nil then 0 else opts.x
    local oy: unknown = if opts.y == nil then 0 else opts.y
    local oz: unknown = if opts.z == nil then 0 else opts.z
    if not is_finite_number(ox) or not is_finite_number(oy) or not is_finite_number(oz) then
        return false, "position is not three finite numbers"
    end
    local x, y, z = ox :: number, oy :: number, oz :: number
    local used_labels: { [number]: boolean } = {}
    local texts: { string | number } = {}
    local states: { boolean } = {}
    for i = 1, count do
        local row: unknown = rows[i]
        local text: unknown = row
        local state: unknown = true
        if type(row) == "table" then
            text = (row :: { text: unknown, enabled: unknown }).text
            if (row :: { text: unknown, enabled: unknown }).enabled ~= nil then
                state = (row :: { text: unknown, enabled: unknown }).enabled
            end
        end
        if type(state) ~= "boolean" then
            return false, string.format("row %d: enabled is not true or false", i)
        end
        if type(text) == "number" then
            if not is_u32(text) then
                return false, string.format("row %d: label is not a valid u32 hash", i)
            end
            used_labels[text] = true
            texts[i] = text
        elseif type(text) == "string" then
            local bad = words_error(text)
            if bad then
                return false, string.format("row %d: %s", i, bad)
            end
            texts[i] = text
        else
            return false, string.format("row %d is neither words nor a label", i)
        end
        states[i] = state
    end
    if not vise.native.available() then
        return false, "natives are not available here"
    end

    ListMenu.close()

    -- Each row's label: a game label as given, or a lent one with the words.
    local labels: { number } = {}
    local pool_index = 1
    for i = 1, count do
        local text = texts[i]
        if type(text) == "number" then
            labels[i] = text
        else
            local words = text
            local label: number? = nil
            while label == nil and pool_index <= #ListMenu.LABEL_POOL do
                local pool_name: unknown = ListMenu.LABEL_POOL[pool_index]
                pool_index += 1
                if type(pool_name) == "string" then
                    local candidate = vise.joaat(pool_name)
                    if not used_labels[candidate] then
                        local ok, shown = pcall(vise.native.call, "VISE::_SET_TEXT_LABEL", "u32,buf->b", candidate,
                            words_buffer(words))
                        if not ok then
                            return abandon("this VISE can't set text labels: " .. tostring(shown))
                        end
                        if shown == true then
                            used_labels[candidate] = true
                            table.insert(lent, candidate)
                            label = candidate
                        end
                    end
                end
            end
            if label == nil then
                return abandon(string.format("no label left in ListMenu.LABEL_POOL for row %d", i))
            end
            labels[i] = label
        end
    end

    local cleared, clear_err = pcall(vise.native.call, "TASK::_TASK_CLEAR_LIST_MENU_ITEMS", "->")
    if not cleared then
        return abandon(tostring(clear_err))
    end
    for i = 1, count do
        local label = labels[i]
        local ok, text = pcall(vise.native.call, "HUD::_CREATE_LOCALIZED_TEXT", "i32,u32,u64->u64", 0, label, 0)
        if not ok then
            return abandon(string.format("row %d: %s", i, tostring(text)))
        end
        if type(text) ~= "string" or text == NO_TEXT then
            return abandon(string.format("row %d: the game made no text", i))
        end
        local inserted, insert_err = pcall(vise.native.call, "HUD::_INSERT_LIST_MENU_ITEM", "u64,b,b,b,i32->", text,
            true, states[i], true, -1)
        if not inserted then
            return abandon(string.format("row %d: %s", i, tostring(insert_err)))
        end
    end
    set_highlight(first - 1)
    local opened, open_err = pcall(vise.native.call, "HUD::_OPEN_LIST_MENU_AT_COORDS", "v3,f32,i32->", x, y, z, 0, 0)
    if not opened then
        return abandon(tostring(open_err))
    end
    is_open = true
    row_count = count
    highlight = first - 1
    stays_open = opts.stay_open == true
    enabled = states
    note_held_buttons()
    -- A set just before opening is sometimes ignored: set it again soon.
    sync_in = QUIET_AFTER_OPEN
    return true, nil
end

-- Call once every tick. Returns "picked" and the row (1-based) when the player
-- presses A, "blocked" and the row when they press A on a greyed row, "back"
-- and the highlighted row when they press B, or nil. A pick closes the list
-- unless it was opened with stay_open; a blocked A leaves it open; B always
-- closes it.
function ListMenu.update(): (string?, number?)
    clean_up_once()
    if not is_open or row_count <= 0 then
        return nil, nil
    end
    local pressed = presses()
    if pressed[UP] then
        highlight = (highlight - 1) % row_count -- the game wraps too
        sync_in = QUIET_AFTER_PRESS
    elseif pressed[DOWN] then
        highlight = (highlight + 1) % row_count
        sync_in = QUIET_AFTER_PRESS
    end
    local event: string? = nil
    local row = highlight + 1
    if pressed[ACCEPT] then
        if enabled[row] == false then
            event = "blocked" -- the game lets A through on a greyed row
            sync_in = QUIET_AFTER_PICK -- an A may move the game's highlight
        elseif stays_open then
            event = "picked"
            sync_in = QUIET_AFTER_PICK
        else
            event = "picked"
            ListMenu.close()
        end
    elseif pressed[CANCEL] then
        event = "back"
        ListMenu.close()
    end
    if is_open and sync_in > 0 then
        sync_in -= 1
        if sync_in == 0 then
            sync_in = -1
            set_highlight(highlight)
        end
    end
    if event == nil then
        return nil, nil
    end
    return event, row
end

-- Greys row `row` (1-based) of the open list (false) or makes it white again
-- (true). The highlight still stops on a greyed row; A on it is "blocked".
-- Returns true, or false and why not.
function ListMenu.set_enabled(row: number, on: boolean): (boolean, string?)
    if not is_open then
        return false, "the list is not open"
    end
    if type(row) ~= "number" or row < 1 or row > row_count or row ~= math.floor(row) then
        return false, string.format("row %s is not one of the rows", tostring(row))
    end
    if type(on) ~= "boolean" then
        return false, "enabled is not true or false"
    end
    local ok, err = pcall(vise.native.call, "HUD::_UPDATE_LIST_MENU_ITEM_STATE", "b,i32->", on, row - 1)
    if not ok then
        return false, tostring(err)
    end
    enabled[row] = on
    return true, nil
end

-- True when row `row` (1-based) of the open list is not greyed; after the list
-- closes, as it was when it closed. False for a row the list does not have.
function ListMenu.is_enabled(row: number): boolean
    return enabled[row] == true
end

-- True while this module has the list open.
function ListMenu.is_open(): boolean
    return is_open
end

-- The highlighted row (1-based) as the module follows it; after the list
-- closes, the row that was highlighted last (to open it there again).
function ListMenu.highlighted(): number
    return highlight + 1
end

-- Shutdown runs outside the script tick, where native calls are unavailable.
if type(vise.on_unload) == "function" then
    local registered, why = pcall(vise.on_unload, function(reason: string)
        if reason ~= "shutdown" then
            ListMenu.close()
        end
    end)
    if not registered then
        vise.log("ListMenu: could not register unload cleanup: " .. tostring(why))
    end
end

return ListMenu
