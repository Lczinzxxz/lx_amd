-- VISE Shared Menu Bridge Module (`scripts/lib/menu_bridge.luau`)
-- Pure-Luau helper library for integrating `.luau` mods with `vise-menu`'s
-- "Extensions & Custom Menus" JSON bridge (`custom_menu.json` / `custom_menu_cmd.json`).
--
-- Usage:
--   local MenuBridge = require("menu_bridge")
--   local bridge = MenuBridge.new()
--   local page = bridge:add_menu("my_mod", "My Mod", "Custom controls")
--   page:add_toggle("enabled", "Enable Mod", "Toggle feature", false, function(on) ... end)
--   page:add_action("ping", "Ping", "Run an action", function() ... end)
--   bridge:sync(true)
--
--   vise.on_tick(function(_dt)
--       bridge:poll()
--   end)
--
-- Safe to require during script init, tick handlers, or UI callbacks (zero native calls).

local MenuBridge = {}

export type MenuCommand = {
    session: string?,
    seq: number,
    menu_id: string,
    item_id: string,
    type: string,
    value: boolean,
}

export type KeyBindOptions = {
    ctrl: boolean?,
    shift: boolean?,
    alt: boolean?,
}

export type MenuItemDef = {
    id: string,
    label: string,
    description: string,
    kind: string, -- "action" | "toggle"
    value: boolean,
    on_action: (() -> ())?,
    on_toggle: ((boolean) -> ())?,
}

-- ---------------------------------------------------------------------------
-- 1. Sanitization & JSON encoding helpers
-- ---------------------------------------------------------------------------

-- Matches vise-menu's `sanitize_ext_id` (alphanumeric, '_', '-', '.', max 64 chars).
function MenuBridge.sanitize_id(raw: string): string
    local out: { string } = {}
    local count = 0
    for i = 1, #raw do
        local b = string.byte(raw, i)
        local is_alnum = (b >= 48 and b <= 57) or (b >= 65 and b <= 90) or (b >= 97 and b <= 122)
        if is_alnum or b == 95 or b == 45 or b == 46 then
            count += 1
            out[count] = string.char(b)
            if count >= 64 then
                break
            end
        end
    end
    return table.concat(out)
end

-- Strips ASCII control characters and trims leading/trailing whitespace (matches sanitize_ext_text).
function MenuBridge.sanitize_text(raw: string, max_len: number?): string
    local cap = max_len or 240
    local out: { string } = {}
    local count = 0
    for i = 1, #raw do
        local b = string.byte(raw, i)
        if b >= 0x20 and b ~= 0x7F then
            -- The native limit is in bytes. Keep a complete UTF-8 prefix.
            local width = if b >= 240 then 4 elseif b >= 224 then 3 elseif b >= 192 then 2 else 1
            if count + width > cap then
                break
            end
            count += 1
            out[count] = string.char(b)
            if count >= cap then
                break
            end
        end
    end
    local joined = table.concat(out)
    local trimmed = string.match(joined, "^%s*(.-)%s*$")
    return trimmed or ""
end

-- Escapes a UTF-8 string for JSON string literal emission (without surrounding quotes).
function MenuBridge.escape_json(text: string): string
    local escaped = string.gsub(text, '[%z\1-\31\\"]', function(ch: string): string
        if ch == "\\" then
            return "\\\\"
        elseif ch == '"' then
            return '\\"'
        elseif ch == "\b" then
            return "\\b"
        elseif ch == "\f" then
            return "\\f"
        elseif ch == "\n" then
            return "\\n"
        elseif ch == "\r" then
            return "\\r"
        elseif ch == "\t" then
            return "\\t"
        end
        return string.format("\\u%04x", string.byte(ch))
    end)
    return escaped
end

local function is_contiguous_array(tbl: { [any]: any }): (boolean, number)
    local count = 0
    local max_idx = 0
    for k, _ in pairs(tbl) do
        if type(k) ~= "number" or k < 1 or math.floor(k) ~= k then
            return false, 0
        end
        count += 1
        if k > max_idx then
            max_idx = k
        end
    end
    if count == 0 then
        return false, 0
    end
    return max_idx == count, count
end

local function encode_value(value: any, depth: number): string
    if depth > 12 then
        error("menu_bridge: JSON nesting depth limit exceeded")
    end
    local t = type(value)
    if value == nil then
        return "null"
    elseif t == "boolean" then
        return if value then "true" else "false"
    elseif t == "number" then
        if value ~= value or value == math.huge or value == -math.huge then
            return "0"
        end
        if math.floor(value) == value and value >= -9007199254740992 and value <= 9007199254740992 then
            return string.format("%.0f", value)
        end
        return string.format("%.6g", value)
    elseif t == "string" then
        return '"' .. MenuBridge.escape_json(value) .. '"'
    elseif t == "table" then
        local is_arr, arr_len = is_contiguous_array(value)
        if is_arr then
            local parts: { string } = {}
            for i = 1, arr_len do
                parts[i] = encode_value(value[i], depth + 1)
            end
            return "[" .. table.concat(parts, ",") .. "]"
        end
        local keys: { string } = {}
        for k, _ in pairs(value) do
            if type(k) == "string" then
                table.insert(keys, k)
            end
        end
        table.sort(keys)
        local parts: { string } = {}
        for i, k in ipairs(keys) do
            parts[i] = '"' .. MenuBridge.escape_json(k) .. '":' .. encode_value(value[k], depth + 1)
        end
        return "{" .. table.concat(parts, ",") .. "}"
    end
    return "null"
end

-- Encodes a Luau value (nil, boolean, number, string, array, or object table) to compact JSON.
function MenuBridge.encode_json(value: any): string
    return encode_value(value, 0)
end

-- ---------------------------------------------------------------------------
-- 2. Command JSON parser (`custom_menu_cmd.json`)
-- ---------------------------------------------------------------------------

local function unescape_json_string(raw: string): string
    local out: { string } = {}
    local i = 1
    local len = #raw
    while i <= len do
        local ch = string.sub(raw, i, i)
        if ch == "\\" and i < len then
            local nxt = string.sub(raw, i + 1, i + 1)
            if nxt == '"' or nxt == "\\" or nxt == "/" then
                table.insert(out, nxt)
                i += 2
            elseif nxt == "n" then
                table.insert(out, "\n")
                i += 2
            elseif nxt == "r" then
                table.insert(out, "\r")
                i += 2
            elseif nxt == "t" then
                table.insert(out, "\t")
                i += 2
            elseif nxt == "b" then
                table.insert(out, "\b")
                i += 2
            elseif nxt == "f" then
                table.insert(out, "\f")
                i += 2
            else
                table.insert(out, nxt)
                i += 2
            end
        else
            table.insert(out, ch)
            i += 1
        end
    end
    return table.concat(out)
end

local function extract_json_string(raw: string, key: string): string?
    local key_token = '"' .. key .. '"'
    local start_idx = 1
    while true do
        local kpos, kend = string.find(raw, key_token, start_idx, true)
        if not kpos or not kend then
            return nil
        end
        local colon = string.match(raw, "^%s*:%s*()", kend + 1)
        if colon and string.sub(raw, colon, colon) == '"' then
            local i = colon + 1
            local len = #raw
            while i <= len do
                local c = string.sub(raw, i, i)
                if c == "\\" then
                    i += 2
                elseif c == '"' then
                    return unescape_json_string(string.sub(raw, colon + 1, i - 1))
                else
                    i += 1
                end
            end
            return nil
        end
        start_idx = kend + 1
    end
end

local function extract_json_number(raw: string, key: string): number?
    local key_token = '"' .. key .. '"'
    local start_idx = 1
    while true do
        local kpos, kend = string.find(raw, key_token, start_idx, true)
        if not kpos or not kend then
            return nil
        end
        local num_str = string.match(raw, "^%s*:%s*(-?%d+%.?%d*)", kend + 1)
        if num_str then
            return tonumber(num_str)
        end
        start_idx = kend + 1
    end
end

local function extract_json_bool(raw: string, key: string): boolean?
    local key_token = '"' .. key .. '"'
    local start_idx = 1
    while true do
        local kpos, kend = string.find(raw, key_token, start_idx, true)
        if not kpos or not kend then
            return nil
        end
        local bstr = string.match(raw, "^%s*:%s*(%a+)", kend + 1)
        if bstr == "true" then
            return true
        elseif bstr == "false" then
            return false
        end
        start_idx = kend + 1
    end
end

-- Parses a `custom_menu_cmd.json` payload written by `vise-menu`.
function MenuBridge.parse_command(raw_json: string): MenuCommand?
    if type(raw_json) ~= "string" or #raw_json == 0 then
        return nil
    end
    local seq = extract_json_number(raw_json, "seq")
    local menu_id = extract_json_string(raw_json, "menu_id")
    local item_id = extract_json_string(raw_json, "item_id")
    local cmd_type = extract_json_string(raw_json, "type")
    if seq == nil or seq <= 0 or seq > 9007199254740991 or seq ~= math.floor(seq)
        or menu_id == nil or item_id == nil or (cmd_type ~= "toggle" and cmd_type ~= "action") then
        return nil
    end
    local val = extract_json_bool(raw_json, "value")
    if cmd_type == "toggle" and val == nil then
        return nil
    end
    return {
        session = extract_json_string(raw_json, "session"),
        seq = seq,
        menu_id = menu_id,
        item_id = item_id,
        type = cmd_type,
        value = val == true,
    }
end

-- ---------------------------------------------------------------------------
-- 3. Ergonomic key-binding helper
-- ---------------------------------------------------------------------------

-- Returns a rising-edge predicate checking `key` plus optional modifier keys.
function MenuBridge.bind_key(key: string | number, opts: KeyBindOptions?): () -> boolean
    local need_ctrl = opts ~= nil and opts.ctrl == true
    local need_shift = opts ~= nil and opts.shift == true
    local need_alt = opts ~= nil and opts.alt == true
    return function(): boolean
        if not vise or not vise.input then
            return false
        end
        if not vise.input.just_pressed(key) then
            return false
        end
        if need_ctrl ~= vise.input.is_down("CTRL") then
            return false
        end
        if need_shift ~= vise.input.is_down("SHIFT") then
            return false
        end
        if need_alt ~= vise.input.is_down("ALT") then
            return false
        end
        return true
    end
end

-- ---------------------------------------------------------------------------
-- 4. Custom Menu Page & Bridge Builder
-- ---------------------------------------------------------------------------

local PageMethods = {}
PageMethods.__index = PageMethods

function PageMethods:add_action(
    id: string,
    label: string,
    description: string?,
    callback: (() -> ())?
)
    local clean_id = MenuBridge.sanitize_id(id)
    local clean_label = MenuBridge.sanitize_text(label, 80)
    if clean_id == "" or clean_label == "" then
        error("menu_bridge: action requires non-empty id and label")
    end
    if self._items_by_id[clean_id] ~= nil then
        error("menu_bridge: duplicate item id " .. clean_id)
    end
    local item: MenuItemDef = {
        id = clean_id,
        label = clean_label,
        description = MenuBridge.sanitize_text(description or "", 240),
        kind = "action",
        value = false,
        on_action = callback,
        on_toggle = nil,
    }
    table.insert(self._items, item)
    self._items_by_id[clean_id] = item
    self._bridge._dirty = true
    return self
end

function PageMethods:add_toggle(
    id: string,
    label: string,
    description: string?,
    initial_value: boolean?,
    callback: ((boolean) -> ())?
)
    local clean_id = MenuBridge.sanitize_id(id)
    local clean_label = MenuBridge.sanitize_text(label, 80)
    if clean_id == "" or clean_label == "" then
        error("menu_bridge: toggle requires non-empty id and label")
    end
    if self._items_by_id[clean_id] ~= nil then
        error("menu_bridge: duplicate item id " .. clean_id)
    end
    local item: MenuItemDef = {
        id = clean_id,
        label = clean_label,
        description = MenuBridge.sanitize_text(description or "", 240),
        kind = "toggle",
        value = initial_value == true,
        on_action = nil,
        on_toggle = callback,
    }
    table.insert(self._items, item)
    self._items_by_id[clean_id] = item
    self._bridge._dirty = true
    return self
end

function PageMethods:set_toggle(id: string, enabled: boolean): boolean
    local item = self._items_by_id[MenuBridge.sanitize_id(id)]
    if not item or item.kind ~= "toggle" then
        return false
    end
    local next_val = enabled == true
    if item.value ~= next_val then
        item.value = next_val
        self._bridge._dirty = true
    end
    return true
end

function PageMethods:get_toggle(id: string): boolean
    local item = self._items_by_id[MenuBridge.sanitize_id(id)]
    if not item or item.kind ~= "toggle" then
        return false
    end
    return item.value == true
end

function PageMethods:set_label(id: string, label: string): boolean
    local item = self._items_by_id[MenuBridge.sanitize_id(id)]
    local clean_label = MenuBridge.sanitize_text(label, 80)
    if not item or clean_label == "" then
        return false
    end
    if item.label ~= clean_label then
        item.label = clean_label
        self._bridge._dirty = true
    end
    return true
end

local BridgeMethods = {}
BridgeMethods.__index = BridgeMethods

-- Bridge instances in this VM share registered pages. Dispatch stays per instance, so a
-- command is only handled by the bridge that owns its menu id.
local shared_menus: { any } = {}
local shared_menus_by_id: { [string]: any } = {}

function BridgeMethods:add_menu(id: string, title: string, description: string?)
    local clean_id = MenuBridge.sanitize_id(id)
    local clean_title = MenuBridge.sanitize_text(title, 80)
    if clean_id == "" or clean_title == "" then
        error("menu_bridge: menu requires non-empty id and title")
    end
    if shared_menus_by_id[clean_id] ~= nil then
        error("menu_bridge: duplicate menu id " .. clean_id)
    end
    local page = setmetatable({
        id = clean_id,
        title = clean_title,
        description = MenuBridge.sanitize_text(description or "", 240),
        _items = {} :: { MenuItemDef },
        _items_by_id = {} :: { [string]: MenuItemDef },
        _bridge = self,
    }, PageMethods)
    table.insert(self._menus, page)
    self._menus_by_id[clean_id] = page
    table.insert(shared_menus, page)
    shared_menus_by_id[clean_id] = page
    self._dirty = true
    return page
end

function BridgeMethods:to_json(): string
    local menu_chunks: { string } = {}
    for i, page in ipairs(self._shared) do
        local item_chunks: { string } = {}
        for j, item in ipairs(page._items) do
            if item.kind == "toggle" then
                item_chunks[j] = string.format(
                    '{"id":"%s","label":"%s","description":"%s","type":"toggle","value":%s}',
                    MenuBridge.escape_json(item.id),
                    MenuBridge.escape_json(item.label),
                    MenuBridge.escape_json(item.description),
                    if item.value then "true" else "false"
                )
            else
                item_chunks[j] = string.format(
                    '{"id":"%s","label":"%s","description":"%s","type":"action"}',
                    MenuBridge.escape_json(item.id),
                    MenuBridge.escape_json(item.label),
                    MenuBridge.escape_json(item.description)
                )
            end
        end
        menu_chunks[i] = string.format(
            '{"id":"%s","title":"%s","description":"%s","items":[%s]}',
            MenuBridge.escape_json(page.id),
            MenuBridge.escape_json(page.title),
            MenuBridge.escape_json(page.description),
            table.concat(item_chunks, ",")
        )
    end
    return '{"menus":[' .. table.concat(menu_chunks, ",") .. "]}"
end

function BridgeMethods:is_dirty(): boolean
    return self._dirty == true
end

function BridgeMethods:sync(force: boolean?): boolean
    if not force and not self._dirty then
        return true
    end
    if not vise or not vise.menu or not vise.menu.sync then
        return false
    end
    local ok = vise.menu.sync(self:to_json())
    if ok then
        self._dirty = false
    end
    return ok == true
end

function BridgeMethods:dispatch_command_json(raw_json: string): MenuCommand?
    local cmd = MenuBridge.parse_command(raw_json)
    if not cmd then
        return nil
    end
    if cmd.session == self._session and cmd.seq <= self._last_seq then
        return nil
    end
    self._session = cmd.session
    self._last_seq = cmd.seq

    local page = self._menus_by_id[cmd.menu_id]
    if not page then
        return cmd
    end
    local item = page._items_by_id[cmd.item_id]
    if not item then
        return cmd
    end

    if cmd.type == "toggle" and item.kind == "toggle" then
        item.value = cmd.value == true
        if item.on_toggle then
            pcall(item.on_toggle, item.value)
        end
    elseif cmd.type == "action" and item.kind == "action" then
        if item.on_action then
            pcall(item.on_action)
        end
    end
    return cmd
end

function BridgeMethods:poll(): MenuCommand?
    if not vise or not vise.menu or not vise.menu.poll_cmd then
        return nil
    end
    local raw = vise.menu.poll_cmd()
    if type(raw) ~= "string" or #raw == 0 or raw == self._last_raw then
        return nil
    end
    self._last_raw = raw
    return self:dispatch_command_json(raw)
end

-- Creates a new custom menu bridge instance.
function MenuBridge.new()
    -- The file holds the previous click until the next publication. Snapshot
    -- it now so a script restart cannot replay that action on its first tick.
    local previous = if vise and vise.menu and vise.menu.poll_cmd then vise.menu.poll_cmd() else nil
    return setmetatable({
        _last_raw = previous,
        _menus = {},
        _menus_by_id = {},
        _shared = shared_menus,
        _dirty = true,
        _last_seq = 0,
    }, BridgeMethods)
end

return MenuBridge
