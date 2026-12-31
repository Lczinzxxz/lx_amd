-- VISE wardrobe and clothing-store helper (`scripts/lib/wardrobe_shop.luau`)
-- Registers custom clothing in the game's own wardrobe and clothing store.
-- Loadable via `local WardrobeShop = require("wardrobe_shop")`.
--
-- The worn mesh and the menu icon come from the template item. This module can
-- name the item and publish extra text, and it can list it under a wardrobe
-- section and a store rack. It cannot remove a menu entry once the game has it.
-- Cleanup drops the preload line and ends a store redirect.

local WardrobeShop = {}

WardrobeShop.hooks = {
    native = nil :: any, -- nil = live vise.native, false = offline, table = stand-in
}

local ACCESSORIES = 0x022D877B
local WATCHES_SECTION = 0xDBE270F9
local STORE_ROOT = 0x44C6B5A1
local STORE_WATCHES = 0xD5605A54
local JASON = 0x072B3FF4
local LUCIA = 0xD058819F
local WALLET = 0x96F2DE61
local BANK = 0x545AA73A
local PRICE_MAX = 999999999
local RETRY_LIMIT = 60
local WATCH_SECONDS = 0.5
local TEXT_MAX = 255

-- Known rack names go on the game's own nodes. Anything else is a new section
-- under Accessories (and the same key under the store root).
local KNOWN_RACKS: { [string]: { number } } = {
    caps = { 0x2A8C895A },
    ["baseball caps"] = { 0x2A8C895A },
    hats = { 0x48C6D7C5 },
    shirts = { 0x28ABCF3B },
    ["t-shirts"] = { 0x28ABCF3B },
    jeans = { 0x67ACB504 },
    ["skinny jeans"] = { 0x67ACB504 },
    ["straight jeans"] = { 0x9979DEB3 },
    jewelry = { 0xFAF3C3BD },
    watches = { WATCHES_SECTION, STORE_WATCHES },
}

local GRANT_REASON: { [number]: string } = {
    [-1] = "wardrobe not ready",
    [-2] = "wardrobe not found",
    [-3] = "no item record",
    [-4] = "item factory refused",
    [-5] = "wardrobe refused",
    [-6] = "wardrobe fault",
    [-7] = "wardrobe slot unknown",
    [-8] = "wardrobe guid map refused",
    [-9] = "wardrobe guid map refused",
    [-10] = "wardrobe guid map refused",
    [-11] = "wardrobe guid belongs to another item",
}

local items_by_id: { [string]: any } = {}
local items_order: { any } = {}
local hash_owner: { [number]: string } = {}
local section_anchor: { [number]: number } = {}
local stores: { [string]: any } = {}
local plans: { [string]: any } = {}
local queue: { any } = {}
local retries: { [string]: any } = {}
local callbacks: { [number]: (any, number) -> any } = {}
local next_token = 0
local thread_ok = false
local racks_watched = false
local redirected = false
local skip_native_cleanup = false
local unloading = false
local watch_acc = 0.0
local installed = false

local function trim(value: string): string
    return (string.match(value, "^%s*(.-)%s*$")) or ""
end

function WardrobeShop.resolve_hash(value: string | number): number?
    if type(value) == "number" then
        if value >= 1 and value <= 0xFFFFFFFF and value == math.floor(value) then
            return value
        end
        return nil
    end
    if type(value) ~= "string" or #value == 0 then
        return nil
    end
    local prefix = string.sub(value, 1, 2)
    if (prefix == "0x" or prefix == "0X") and #value <= 10 then
        local parsed = tonumber(string.sub(value, 3), 16)
        if parsed ~= nil and parsed >= 1 and parsed <= 0xFFFFFFFF then
            return parsed
        end
        return nil
    end
    local hashed = vise.joaat(value)
    if hashed == 0 then
        return nil
    end
    return hashed
end

local function natives_ready(): boolean
    local hooked = WardrobeShop.hooks.native
    if hooked == false then
        return false
    end
    if type(hooked) == "table" then
        if type(hooked.available) == "function" then
            local ok, res = pcall(hooked.available)
            return ok and res == true
        end
        return type(hooked.call) == "function"
    end
    local native = (vise :: any).native
    if type(native) ~= "table" or type(native.available) ~= "function" then
        return false
    end
    local ok, res = pcall(native.available)
    return ok and res == true
end

local function native_present(name: string): boolean
    local hooked = WardrobeShop.hooks.native
    if hooked == false then
        return false
    end
    if type(hooked) == "table" then
        if type(hooked.resolve) == "function" then
            local ok, res = pcall(hooked.resolve, name)
            return ok and res ~= nil
        end
        return type(hooked.call) == "function"
    end
    local ok, res = pcall(vise.native.resolve, name)
    return ok and type(res) == "string" and res ~= ""
end

local function native_call(name: string, sig: string, ...: any): any
    local hooked = WardrobeShop.hooks.native
    if type(hooked) == "table" and type(hooked.call) == "function" then
        return hooked.call(name, sig, ...)
    end
    return vise.native.call(name, sig, ...)
end

local function call_native(name: string, sig: string, ...: any): (boolean, any)
    if not native_present(name) then
        return false, "missing"
    end
    local ok, res = pcall(native_call, name, sig, ...)
    if not ok then
        return false, res
    end
    return true, res
end

function WardrobeShop.available(): boolean
    if not natives_ready() then
        return false
    end
    return native_present("VISE::_ITEM_INFO_ADD")
end

local function on_thread(): boolean
    if thread_ok then
        return true
    end
    if not natives_ready() then
        return false
    end
    local ok, err = pcall(native_call, "PLAYER::PLAYER_PED_ID", "->h")
    if ok then
        thread_ok = true
        return true
    end
    if string.find(tostring(err), "unavailable", 1, true) ~= nil then
        return false
    end
    thread_ok = true
    return true
end

local function text_problem(words: string): string?
    if #words < 1 or #words > TEXT_MAX then
        return "text must be 1 to 255 bytes"
    end
    local _, prefix_end = string.find(words, "^%C*")
    if prefix_end ~= #words then
        return "text has a control character"
    end
    return nil
end

local function text_buffer(words: string): buffer
    local bytes = buffer.create(#words + 1)
    buffer.writestring(bytes, 0, words)
    return bytes
end

local function warn(record: any, message: string)
    local list = record.warnings
    if list == nil then
        list = {}
        record.warnings = list
    end
    table.insert(list, message)
end

local function copy_item(item: any): any
    local out = {
        id = item.id,
        hash = item.hash,
        name = item.name,
        template = item.template,
        price = item.price,
        for_sale = item.for_sale == true,
        section_key = item.section_key,
        protagonist = item.protagonist,
        description = item.description,
        description_hash = item.description_hash,
        icon = item.icon,
        icon_hash = item.icon_hash,
        label = item.label,
        model = item.model,
        drawable = item.drawable,
        texture = item.texture,
        owned = item.owned == true,
        equipped = item.equipped == true,
        live = item.live == true,
        pending = item.pending == true,
        queued = item.queued == true,
        variant = item.variant,
        slot = item.slot,
        preload = item.preload == true,
    }
    local warnings = {}
    if type(item.warnings) == "table" then
        for i, message in item.warnings do
            warnings[i] = message
        end
    end
    out.warnings = warnings
    return out
end

local function adopt(record: any)
    local current = items_by_id[record.id]
    if current == nil then
        items_by_id[record.id] = record
        table.insert(items_order, record)
    elseif current ~= record then
        for i, item in items_order do
            if item == current then
                items_order[i] = record
                break
            end
        end
        items_by_id[record.id] = record
        if plans[current.id] ~= nil and plans[record.id] == nil then
            plans[record.id] = plans[current.id]
        end
    end
    hash_owner[record.hash] = record.id
end

local function forget(record: any)
    if items_by_id[record.id] == record then
        items_by_id[record.id] = nil
        for i, item in items_order do
            if item == record then
                table.remove(items_order, i)
                break
            end
        end
    end
    if hash_owner[record.hash] == record.id then
        hash_owner[record.hash] = nil
    end
    plans[record.id] = nil
    retries[record.id] = nil
end

local function schedule(id: string)
    local job = retries[id]
    if job == nil then
        retries[id] = { wait = 0, left = RETRY_LIMIT, stamp = 1 }
    else
        job.stamp += 1
    end
end

local function parse_price(value: any): (number?, string?)
    if value == nil then
        return nil, nil
    end
    if type(value) ~= "number" or value ~= math.floor(value) or value < 0 or value > PRICE_MAX then
        return nil, "invalid price"
    end
    return value, nil
end

local function parse_protagonist(value: any): (string?, string?)
    if value == nil then
        return nil, nil
    end
    if type(value) ~= "string" then
        return nil, "invalid protagonist"
    end
    local name = string.lower(trim(value))
    if name == "jason" or name == "male" then
        return "jason", nil
    end
    if name == "lucia" or name == "female" then
        return "lucia", nil
    end
    if name == "both" or name == "any" or name == "" then
        return nil, nil
    end
    return nil, "invalid protagonist"
end

local function optional_hash(value: any, label: string, fallback: number): (number?, string?)
    if value == nil then
        return fallback, nil
    end
    if type(value) ~= "string" and type(value) ~= "number" then
        return nil, "invalid " .. label
    end
    local hashed = WardrobeShop.resolve_hash(value :: any)
    if hashed == nil then
        return nil, "invalid " .. label
    end
    return hashed, nil
end

local function whole_number(value: any, allow_zero: boolean): number?
    if type(value) ~= "number" or value ~= math.floor(value) then
        return nil
    end
    if value < 0 or value > 0xFFFFFFFF then
        return nil
    end
    if value == 0 and not allow_zero then
        return nil
    end
    return value
end

local function remember_owned(record: any)
    if record.persist == false or unloading then
        return
    end
    pcall(vise.storage.set, "owned:" .. record.id, true)
end

local function storage_says_owned(record: any): boolean
    if record.persist == false then
        return false
    end
    local ok, value = pcall(vise.storage.get, "owned:" .. record.id)
    return ok and value == true
end

local function load_owned(record: any)
    if storage_says_owned(record) then
        record.owned = true
    end
end

local function publish_text(hash: number, words: string, record: any)
    if not native_present("VISE::_TEXT_SET") then
        warn(record, "VISE::_TEXT_SET missing")
        return
    end
    local problem = text_problem(words)
    if problem ~= nil then
        warn(record, problem)
        return
    end
    local ok, res = call_native("VISE::_TEXT_SET", "u64,buf->i32", hash, text_buffer(words))
    if not ok or res ~= 1 then
        warn(record, "text was not set")
    end
end

local function transient(res: any): boolean
    return res == -1 or res == -2
end

local function apply_name(record: any)
    if not native_present("VISE::_ITEM_SET_NAME") then
        warn(record, "VISE::_ITEM_SET_NAME missing")
        return
    end
    local problem = text_problem(record.name)
    if problem ~= nil then
        warn(record, problem)
        return
    end
    local ok, res = call_native("VISE::_ITEM_SET_NAME", "u64,buf->i32", record.hash, text_buffer(record.name))
    if not ok or res ~= 1 then
        warn(record, "name was not set")
    end
end

local function apply_preload(record: any, plan: any)
    if plan.preload ~= true then
        record.preload = false
        return
    end
    local ok, res = call_native("VISE::_ITEM_INFO_PRELOAD", "u64,u64->i32", record.hash, record.template)
    if ok and res == 1 then
        record.preload = true
    else
        record.preload = false
        warn(record, "preload was not written")
    end
end

local function apply_place(record: any, plan: any)
    if plan.kind == "node" then
        for _, node in plan.keys do
            local ok, res = call_native("VISE::_ITEM_SET_ADD_TO_NODE", "u64,u64->i32", node, record.hash)
            if ok and type(res) == "number" and res >= 0 then
                continue
            end
            warn(record, "item was not added to the rack")
            if plan.retry and transient(res) then
                schedule(record.id)
            end
        end
        -- Also place next to the template in every wardrobe and store rack list
        -- holding it (deduplicated natively), so store racks with alternate node
        -- keys still display the item alongside its template.
        call_native("VISE::_ITEM_SET_ADD_LIKE", "u64,u64->i32", record.hash, record.template)
        return
    end

    local key = plan.key
    local anchor = section_anchor[key]
    if anchor == nil then
        local added_ok, added = call_native(
            "VISE::_ITEM_SET_ADD_SECTION",
            "u64,u64,u64,u64->i32",
            plan.parent,
            key,
            plan.section_template,
            record.hash
        )
        local store_ok, store_added = call_native(
            "VISE::_ITEM_SET_ADD_SECTION",
            "u64,u64,u64,u64->i32",
            plan.store_parent,
            key,
            plan.store_template,
            record.hash
        )
        if type(plan.title) == "string" then
            publish_text(key, plan.title, record)
        end
        local function placed(ok: boolean, res: any): boolean
            return ok and type(res) == "number" and res > 0
        end
        local function already(ok: boolean, res: any): boolean
            return ok and res == 0
        end
        if placed(added_ok, added) or placed(store_ok, store_added) then
            -- Like the anchor, never the stock template, or the item shows up
            -- in every list that already holds that template.
            section_anchor[key] = record.hash
        elseif already(added_ok, added) or already(store_ok, store_added) then
            call_native("VISE::_ITEM_SET_ADD_TO_NODE", "u64,u64->i32", key, record.hash)
            section_anchor[key] = record.hash
        else
            warn(record, "section was not created")
            if plan.retry and (transient(added) or transient(store_added)) then
                schedule(record.id)
            end
        end
        return
    end

    local ok, res = call_native("VISE::_ITEM_SET_ADD_LIKE", "u64,u64->i32", record.hash, anchor)
    if not (ok and type(res) == "number" and res >= 0) then
        warn(record, "item was not listed beside the section anchor")
        if plan.retry and transient(res) then
            schedule(record.id)
        end
    end
end

local function apply_sale(record: any, price: number?)
    if price == nil then
        return
    end
    local ok, res = call_native("VISE::_STORE_ITEM_ADD", "u64,u64,u64->i32", record.hash, price, record.template)
    if ok and type(res) == "number" and res >= 1 and res <= 4 then
        record.price = price
        record.for_sale = true
        return
    end
    record.for_sale = false
    warn(record, "item was not listed for sale")
    if type(res) == "number" and transient(res) then
        local plan = plans[record.id]
        if plan ~= nil and plan.retry then
            schedule(record.id)
        end
    end
end

local function commit_item(record: any): (boolean, string?)
    local plan = plans[record.id]
    if plan == nil then
        return false, "item not ready"
    end
    local ok, res = call_native("VISE::_ITEM_INFO_ADD", "u64,u64->i32", record.hash, record.template)
    if not ok then
        if string.find(tostring(res), "unavailable", 1, true) ~= nil then
            return false, "natives unavailable"
        end
        return false, "item refused"
    end
    if res == 0 then
        return false, "item refused"
    end
    if type(res) ~= "number" or res < 1 then
        if plan.retry and transient(res) then
            record.pending = true
            record.live = false
            record.queued = false
            adopt(record)
            schedule(record.id)
            return true, nil
        end
        return false, "item not ready"
    end

    apply_name(record)
    if record.description_hash ~= nil and type(record.description) == "string" then
        publish_text(record.description_hash, record.description, record)
    end
    if record.icon_hash ~= nil and type(record.icon) == "string" then
        publish_text(record.icon_hash, record.icon, record)
    end
    apply_preload(record, plan)
    apply_place(record, plan)
    apply_sale(record, plan.price)
    record.live = true
    record.pending = false
    record.queued = false
    adopt(record)
    return true, nil
end

local function prepare_item(spec: any): (any?, any?, string?)
    if type(spec) ~= "table" then
        return nil, "expected a table"
    end
    if type(spec.id) ~= "string" then
        return nil, "id required"
    end
    local id = spec.id
    if id == "" or #id > 64 or string.find(id, "%c") ~= nil then
        return nil, "invalid id"
    end

    local hash: number?
    if spec.hash ~= nil then
        if type(spec.hash) ~= "string" and type(spec.hash) ~= "number" then
            return nil, "invalid item hash"
        end
        hash = WardrobeShop.resolve_hash(spec.hash)
    else
        hash = vise.joaat("vise_wear_" .. id)
        if hash == 0 then
            hash = nil
        end
    end
    if hash == nil then
        return nil, "invalid item hash"
    end

    local template: number? = nil
    if spec.template ~= nil then
        if type(spec.template) ~= "string" and type(spec.template) ~= "number" then
            return nil, "invalid template"
        end
        template = WardrobeShop.resolve_hash(spec.template)
        if template == nil then
            return nil, "invalid template"
        end
    elseif spec.model ~= nil then
        if type(spec.model) ~= "string" and type(spec.model) ~= "number" then
            return nil, "invalid model"
        end
        template = WardrobeShop.resolve_hash(spec.model)
        if template == nil then
            return nil, "invalid template"
        end
    else
        return nil, "template required"
    end

    local price, price_err = parse_price(spec.price)
    if price_err ~= nil then
        return nil, price_err
    end
    local protagonist, protagonist_err = parse_protagonist(spec.protagonist)
    if protagonist_err ~= nil then
        return nil, protagonist_err
    end

    local title: string? = nil
    if type(spec.section) == "string" then
        title = trim(spec.section)
    elseif type(spec.category) == "string" then
        title = trim(spec.category)
    end
    if title == "" then
        title = nil
    end

    local override: number? = nil
    if spec.section_key ~= nil then
        if type(spec.section_key) ~= "string" and type(spec.section_key) ~= "number" then
            return nil, "invalid section_key"
        end
        override = WardrobeShop.resolve_hash(spec.section_key)
        if override == nil then
            return nil, "invalid section_key"
        end
    end

    local known = if title ~= nil then KNOWN_RACKS[string.lower(title)] else nil
    local kind = "custom"
    local keys: { number } = {}
    local section_key: number? = nil
    local section_title: string? = nil
    if known ~= nil and override == nil then
        kind = "node"
        for i, node in known do
            keys[i] = node
        end
        section_key = if string.lower(title :: string) == "watches" then STORE_WATCHES else keys[1]
    elseif override ~= nil and (title == nil or known ~= nil) then
        kind = "node"
        keys = { override }
        section_key = override
    elseif title == nil then
        return nil, "section required"
    else
        section_key = override or vise.joaat(title)
        if section_key == nil or section_key == 0 then
            return nil, "invalid section_key"
        end
        section_title = title
    end

    local parent, parent_err = optional_hash(spec.parent, "parent", ACCESSORIES)
    if parent_err ~= nil then
        return nil, parent_err
    end
    local section_template, section_template_err = optional_hash(spec.section_template, "section_template", WATCHES_SECTION)
    if section_template_err ~= nil then
        return nil, section_template_err
    end
    local store_parent, store_parent_err = optional_hash(spec.store_parent, "store_parent", STORE_ROOT)
    if store_parent_err ~= nil then
        return nil, store_parent_err
    end
    local store_template, store_template_err = optional_hash(spec.store_template, "store_template", STORE_WATCHES)
    if store_template_err ~= nil then
        return nil, store_template_err
    end

    local model: number? = nil
    if spec.model ~= nil then
        if type(spec.model) ~= "string" and type(spec.model) ~= "number" then
            return nil, "invalid model"
        end
        model = WardrobeShop.resolve_hash(spec.model)
        if model == nil then
            return nil, "invalid model"
        end
    end
    local drawable: number? = nil
    if spec.drawable ~= nil then
        drawable = whole_number(spec.drawable, true)
        if drawable == nil then
            return nil, "invalid drawable"
        end
    end
    local texture: number? = nil
    if spec.texture ~= nil then
        texture = whole_number(spec.texture, true)
        if texture == nil then
            return nil, "invalid texture"
        end
    end

    local variant: number? = nil
    if spec.variant ~= nil then
        variant = whole_number(spec.variant, true)
        if variant == nil then
            return nil, "invalid variant"
        end
    end
    local slot: number? = nil
    if spec.slot ~= nil then
        if type(spec.slot) ~= "string" and type(spec.slot) ~= "number" then
            return nil, "invalid slot"
        end
        slot = WardrobeShop.resolve_hash(spec.slot)
        if slot == nil then
            return nil, "invalid slot"
        end
    end

    local name = id
    if type(spec.name) == "string" and trim(spec.name) ~= "" then
        name = trim(spec.name)
    elseif type(spec.label) == "string" and trim(spec.label) ~= "" then
        name = trim(spec.label)
    end
    if text_problem(name) ~= nil then
        return nil, "invalid name"
    end

    local description: string? = nil
    local description_hash: number? = nil
    if type(spec.description) == "string" then
        description = spec.description
        description_hash = vise.joaat("vise_desc_" .. id)
        if description_hash == 0 then
            description_hash = nil
        end
    elseif spec.description ~= nil then
        if type(spec.description) ~= "number" then
            return nil, "invalid description"
        end
        description_hash = WardrobeShop.resolve_hash(spec.description)
        if description_hash == nil then
            return nil, "invalid description"
        end
    end

    local icon: any = nil
    local icon_hash: number? = nil
    if type(spec.icon) == "string" then
        icon = spec.icon
        icon_hash = vise.joaat(spec.icon)
        if icon_hash == 0 then
            icon_hash = nil
        end
    elseif spec.icon ~= nil then
        if type(spec.icon) ~= "number" then
            return nil, "invalid icon"
        end
        icon_hash = WardrobeShop.resolve_hash(spec.icon)
        if icon_hash == nil then
            return nil, "invalid icon"
        end
        icon = icon_hash
    end

    local label: string? = nil
    if type(spec.label) == "string" then
        label = spec.label
    end

    local record = {
        id = id,
        hash = hash,
        name = name,
        template = template,
        price = price,
        for_sale = false,
        section_key = section_key,
        protagonist = protagonist,
        description = description,
        description_hash = description_hash,
        icon = icon,
        icon_hash = icon_hash,
        label = label,
        model = model,
        drawable = drawable,
        texture = texture,
        owned = false,
        equipped = false,
        live = false,
        pending = false,
        queued = false,
        variant = variant,
        slot = slot,
        preload = false,
        persist = spec.persist ~= false,
        warnings = {},
    }
    local plan = {
        kind = kind,
        keys = keys,
        key = section_key,
        title = section_title,
        parent = parent,
        section_template = section_template,
        store_parent = store_parent,
        store_template = store_template,
        price = price,
        retry = spec.retry ~= false,
        preload = spec.preload ~= false,
    }
    load_owned(record)
    return record, plan, nil
end

function WardrobeShop.register_item(spec: any): (boolean, any)
    local record, plan, err = prepare_item(spec)
    if record == nil then
        return false, if err ~= nil then err else plan
    end
    local existing = items_by_id[record.id]
    if existing ~= nil and (existing.live or existing.queued or existing.pending) then
        return true, existing
    end
    local owner = hash_owner[record.hash]
    if owner ~= nil and owner ~= record.id then
        return false, "hash already registered"
    end
    if not WardrobeShop.available() then
        return false, "natives unavailable"
    end
    plans[record.id] = plan
    if not on_thread() then
        record.queued = true
        adopt(record)
        table.insert(queue, { kind = "item", id = record.id })
        return true, record
    end
    local ok, reason = commit_item(record)
    if not ok then
        forget(record)
        return false, reason
    end
    return true, record
end

local function watch_racks(store: any): boolean
    if racks_watched then
        return true
    end
    local ok, res = call_native("VISE::_STORE_RACKS_WATCH", "->i32")
    if ok and type(res) == "number" and res >= 0 then
        racks_watched = true
        return true
    end
    warn(store, "store racks are not being watched")
    return false
end

local function commit_store(store: any): (boolean, string?)
    watch_racks(store)
    local prices = store.prices
    if type(prices) == "table" then
        for item_id, price in prices do
            local item = items_by_id[item_id]
            if item ~= nil and item.live then
                apply_sale(item, price)
            elseif item ~= nil then
                warn(store, "item was not ready to reprice")
            end
        end
    end
    store.live = true
    store.queued = false
    return true, nil
end

local function parse_counter(value: any): any?
    if type(value) ~= "table" then
        return nil
    end
    local x = if value.x ~= nil then value.x else value[1]
    local y = if value.y ~= nil then value.y else value[2]
    local z = if value.z ~= nil then value.z else value[3]
    if type(x) ~= "number" or type(y) ~= "number" or type(z) ~= "number" then
        return nil
    end
    if x ~= x or y ~= y or z ~= z then
        return nil
    end
    local max_dist = 0
    if value.max_dist ~= nil then
        if type(value.max_dist) ~= "number" or value.max_dist ~= value.max_dist or value.max_dist < 0 then
            return nil
        end
        max_dist = value.max_dist
    end
    return { x = x, y = y, z = z, max_dist = max_dist }
end

local function resolve_store_section(value: any, fallback: number): (number?, string?)
    if value == nil then
        return fallback, nil
    end
    if type(value) == "number" or (type(value) == "string" and string.sub(value, 1, 2) == "0x") or (type(value) == "string" and string.sub(value, 1, 2) == "0X") then
        local hashed = WardrobeShop.resolve_hash(value)
        if hashed == nil then
            return nil, "invalid section"
        end
        return hashed, nil
    end
    if type(value) ~= "string" then
        return nil, "invalid section"
    end
    local title = trim(value)
    if title == "" then
        return nil, "invalid section"
    end
    local known = KNOWN_RACKS[string.lower(title)]
    if known ~= nil then
        if string.lower(title) == "watches" then
            return STORE_WATCHES, nil
        end
        return known[1], nil
    end
    local hashed = vise.joaat(title)
    if hashed == 0 then
        return nil, "invalid section"
    end
    return hashed, nil
end

function WardrobeShop.register_store(spec: any): (boolean, any)
    if type(spec) ~= "table" then
        return false, "expected a table"
    end
    if type(spec.id) ~= "string" or spec.id == "" or #spec.id > 64 or string.find(spec.id, "%c") ~= nil then
        return false, "id required"
    end
    local existing = stores[spec.id]
    if existing ~= nil and (existing.live or existing.queued) then
        return true, existing
    end
    if type(spec.items) ~= "table" or #spec.items == 0 then
        return false, "items required"
    end
    local ids = {}
    local seen: { [string]: boolean } = {}
    for _, item_id in spec.items do
        if type(item_id) ~= "string" or items_by_id[item_id] == nil then
            return false, "unknown item"
        end
        if not seen[item_id] then
            seen[item_id] = true
            table.insert(ids, item_id)
        end
    end
    local raw_prices = spec.prices
    if raw_prices == nil then
        raw_prices = spec.price_overrides
    end
    if raw_prices == nil then
        raw_prices = {}
    end
    if type(raw_prices) ~= "table" then
        return false, "invalid prices"
    end
    local prices = {}
    for item_id, price in raw_prices do
        if type(item_id) ~= "string" or not seen[item_id] then
            return false, "invalid prices"
        end
        local parsed, price_err = parse_price(price)
        if price_err ~= nil or parsed == nil then
            return false, "invalid price"
        end
        prices[item_id] = parsed
    end
    local first = items_by_id[ids[1]]
    local section_key, section_err = resolve_store_section(spec.section, first.section_key)
    if section_err ~= nil or section_key == nil then
        return false, section_err or "invalid section"
    end
    local seconds = 180
    if spec.seconds ~= nil then
        if type(spec.seconds) ~= "number" or spec.seconds ~= spec.seconds then
            return false, "invalid seconds"
        end
        seconds = math.clamp(math.floor(spec.seconds), 0, 900)
    end
    local counter = nil
    if spec.counter ~= nil then
        counter = parse_counter(spec.counter)
        if counter == nil then
            return false, "invalid counter"
        end
    end
    local protagonist, protagonist_err = parse_protagonist(spec.protagonist)
    if protagonist_err ~= nil then
        return false, protagonist_err
    end
    local name = spec.id
    if type(spec.name) == "string" and trim(spec.name) ~= "" then
        name = trim(spec.name)
    end
    local store = {
        id = spec.id,
        name = name,
        items = ids,
        prices = prices,
        section_key = section_key,
        seconds = seconds,
        counter = counter,
        protagonist = protagonist,
        live = false,
        queued = false,
        warnings = {},
    }
    if not WardrobeShop.available() then
        return false, "natives unavailable"
    end
    stores[store.id] = store
    if not on_thread() then
        store.queued = true
        table.insert(queue, { kind = "store", id = store.id })
        return true, store
    end
    local ok, reason = commit_store(store)
    if not ok then
        stores[store.id] = nil
        return false, reason
    end
    return true, store
end

local function protagonist_allows(filter: string?): (boolean, string?)
    if filter == nil then
        return true, nil
    end
    local ok, hash = call_native("PLAYER::_GET_PLAYER_CHARACTER_HASH", "i32->u32", 0)
    if not ok or type(hash) ~= "number" or hash == 0 then
        return false, "protagonist unknown"
    end
    local want = if filter == "lucia" then LUCIA else JASON
    if hash ~= want then
        return false, "wrong protagonist"
    end
    return true, nil
end

local function read_slot(hash: number): number
    local ok, slot = call_native("VISE::_WARDROBE_SLOT_OF", "u64->u32", hash)
    if ok and type(slot) == "number" and slot > 0 then
        return slot
    end
    return 0
end

local function native_has(item: any): boolean
    local ok, owned = call_native("VISE::_WARDROBE_HAS_ITEM", "u32,u32->b", 0, item.hash)
    return ok and owned == true
end

local function grant_now(item: any): (boolean, string?)
    local slot = item.slot
    if type(slot) ~= "number" or slot <= 0 then
        slot = read_slot(item.template)
        if slot == 0 then
            slot = read_slot(item.hash)
        end
        if slot == 0 then
            return false, "wardrobe slot unknown"
        end
        item.slot = slot
    end
    local ok, res
    if type(item.variant) == "number" and item.variant > 0 then
        ok, res = call_native("VISE::_WARDROBE_GRANT_V", "u64,u64,u64,u64->i32", item.hash, slot, 1, item.variant)
    else
        ok, res = call_native("VISE::_WARDROBE_GRANT", "u64,u64,u64->i32", item.hash, slot, 1)
    end
    if not ok or type(res) ~= "number" then
        return false, "wardrobe grant failed"
    end
    if res ~= 0 and res ~= 1 then
        return false, GRANT_REASON[res] or "wardrobe grant failed"
    end
    item.owned = true
    remember_owned(item)
    return true, nil
end

local function emit_event(name: string, payload: any)
    pcall(vise.events.emit, name, payload)
end

local function purchased_payload(item: any, price: number, pay_with: string): any
    return {
        id = item.id,
        hash = item.hash,
        name = item.name,
        price = price,
        pay_with = pay_with,
    }
end

local function equipped_payload(item: any, price: number?): any
    return {
        id = item.id,
        hash = item.hash,
        name = item.name,
        price = if price ~= nil then price else item.price,
    }
end

local function notify_purchase(item: any, price: number, honor_refuse: boolean): boolean
    local tokens = {}
    for token in callbacks do
        table.insert(tokens, token)
    end
    local allow = true
    for _, token in tokens do
        local fn = callbacks[token]
        if fn ~= nil then
            local ok, res = pcall(fn, item, price)
            if not ok then
                pcall(vise.log, "wardrobe_shop: purchase callback failed: " .. tostring(res))
            elseif honor_refuse and res == false then
                allow = false
            end
        end
    end
    return allow
end

local function read_balance(pathset: number): number?
    local ok, balance = call_native("VISE::_ADD_CASH", "u32,i64->i64", pathset, 0)
    if not ok or type(balance) ~= "number" or balance < 0 then
        return nil
    end
    return balance
end

-- BuckMe goes through the game's own transactions when VISE offers them:
-- after _ADD_CASH writes BuckMe's stack, the game refuses BuckMe transactions
-- (ATMs, purchases) until the next load.
local function bank_tx(): boolean
    return native_present("VISE::_BANK_DEBIT") and native_present("VISE::_BANK_CREDIT")
end

local function credit(pathset: number, amount: number)
    if amount <= 0 then
        return
    end
    if pathset == BANK and bank_tx() then
        call_native("VISE::_BANK_CREDIT", "i64->i64", amount)
        return
    end
    call_native("VISE::_ADD_CASH", "u32,i64->i64", pathset, amount)
end

-- A short wallet clamps to 0 and still looks successful if only the new
-- balance is checked, so compare the balance from before the debit.
local function spend(pathset: number, before: number, price: number): (boolean, string, number)
    local ok, after = call_native("VISE::_ADD_CASH", "u32,i64->i64", pathset, -price)
    if not ok or type(after) ~= "number" or after < 0 then
        return false, "down", 0
    end
    local taken = before - after
    if taken < price then
        if taken > 0 then
            credit(pathset, taken)
        end
        return false, "short", 0
    end
    return true, "ok", taken
end

local function debit(mode: string, price: number): (boolean, number?, number?, string?)
    local function fail_wallet(why: string): (boolean, number?, number?, string?)
        if why == "down" then
            return false, nil, nil, "wallet unavailable"
        end
        return false, nil, nil, "not enough cash"
    end
    if mode == "wallet" or mode == "auto" then
        local before = read_balance(WALLET)
        if before == nil then
            if mode == "wallet" then
                return false, nil, nil, "wallet unavailable"
            end
        elseif before >= price then
            local ok, why, taken = spend(WALLET, before, price)
            if ok then
                return true, WALLET, taken, nil
            end
            if mode == "wallet" then
                return fail_wallet(why)
            end
        elseif mode == "wallet" then
            return false, nil, nil, "not enough cash"
        end
    end
    if (mode == "bank" or mode == "auto") and bank_tx() then
        -- All or nothing: the price, or 0 when BuckMe holds less.
        local ok, took = call_native("VISE::_BANK_DEBIT", "i64->i64", price)
        if not ok or type(took) ~= "number" or took < 0 then
            return false, nil, nil, "bank unavailable"
        end
        if took < price then
            return false, nil, nil, "not enough cash"
        end
        return true, BANK, took, nil
    end
    if mode == "bank" or mode == "auto" then
        local before = read_balance(BANK)
        if before == nil then
            return false, nil, nil, "bank unavailable"
        end
        if before < price then
            return false, nil, nil, "not enough cash"
        end
        local ok, why, taken = spend(BANK, before, price)
        if ok then
            return true, BANK, taken, nil
        end
        if why == "down" then
            return false, nil, nil, "bank unavailable"
        end
        return false, nil, nil, "not enough cash"
    end
    return false, nil, nil, "not enough cash"
end

local function pay_mode(opts: any): (string?, string?)
    local mode = "auto"
    if type(opts) == "table" and opts.pay_with ~= nil then
        if type(opts.pay_with) ~= "string" then
            return nil, "unknown pay_with"
        end
        mode = string.lower(opts.pay_with)
    end
    if mode == "cash" or mode == "wallet" then
        return "wallet", nil
    end
    if mode == "buckme" or mode == "bank" then
        return "bank", nil
    end
    if mode == "auto" then
        return "auto", nil
    end
    return nil, "unknown pay_with"
end

function WardrobeShop.grant_item(item_id: string): (boolean, any)
    if type(item_id) ~= "string" then
        return false, "unknown item"
    end
    local item = items_by_id[item_id]
    if item == nil then
        return false, "unknown item"
    end
    if not item.live then
        return false, "item not ready"
    end
    if not WardrobeShop.available() then
        return false, "natives unavailable"
    end
    if not on_thread() then
        return false, "not on the script thread"
    end
    local allowed, why = protagonist_allows(item.protagonist)
    if not allowed then
        return false, why
    end
    local ok, reason = grant_now(item)
    if not ok then
        return false, reason
    end
    return true, item
end

local BODY_MALE_HASH = 0x28B9713F
local BODY_FEMALE_HASH = 0xF31883A7
local DEFAULT_OUTFIT_VARIANT = 0x44E21C90

type PendingOutfitJob = {
    phase: string,
    ped: any,
    inv_id: number,
    guid: buffer,
    item: any,
    old_kits: { number },
    packed_pair: string,
    collection: number?,
    elapsed: number,
}

local pending_outfit: PendingOutfitJob? = nil

local function cancel_pending_outfit()
    local job = pending_outfit
    pending_outfit = nil
    if job ~= nil and job.collection ~= nil and not skip_native_cleanup then
        call_native("MISC::_RELEASE_OUTFIT_COLLECTION", "u32->", job.collection)
    end
end

local function resolve_outfit_pair(item: any): string
    local kit = item.template
    if native_present("ITEMDATABASE::ITEMDATABASE_FILLOUT_ITEM_INFO") then
        local info = buffer.create(128)
        local ok_info, filled = call_native("ITEMDATABASE::ITEMDATABASE_FILLOUT_ITEM_INFO", "u32,buf->b", item.hash, info)
        if ok_info and filled == true then
            local k = buffer.readu32(info, 0x18)
            if type(k) == "number" and k ~= 0 then
                kit = k
            end
        end
    end
    local variant = if type(item.variant) == "number" and item.variant ~= 0 then item.variant else DEFAULT_OUTFIT_VARIANT
    return string.format("0x%08X%08X", variant, kit)
end

local function start_outfit_collection_apply(job: PendingOutfitJob): boolean
    if not native_present("MISC::_REQUEST_OUTFIT_COLLECTION") or
       not native_present("MISC::_COPY_PED_OUTFIT_TO_COLLECTION") or
       not native_present("MISC::_INSERT_OUTFIT_COLLECTION_ITEM") or
       not native_present("VISE::_LOAD_OUTFIT_COLLECTION") then
        return false
    end
    local ok_req, c = call_native("MISC::_REQUEST_OUTFIT_COLLECTION", "->u32")
    if not ok_req or type(c) ~= "number" or (c % 65536) == 65535 then
        return false
    end
    local ok_cp, copied = call_native("MISC::_COPY_PED_OUTFIT_TO_COLLECTION", "h,u32->b", job.ped, c)
    if not ok_cp or copied ~= true then
        call_native("MISC::_RELEASE_OUTFIT_COLLECTION", "u32->", c)
        return false
    end
    for _, old_kit in job.old_kits do
        call_native("MISC::_REMOVE_OUTFIT_COLLECTION_ITEM", "u32,u32->b", c, old_kit)
    end
    local ok_ins, inserted = call_native("MISC::_INSERT_OUTFIT_COLLECTION_ITEM", "u32,u64->b", c, job.packed_pair)
    if not ok_ins or inserted ~= true then
        call_native("MISC::_RELEASE_OUTFIT_COLLECTION", "u32->", c)
        return false
    end
    local ok_ld, loaded = call_native("VISE::_LOAD_OUTFIT_COLLECTION", "u32->b", c)
    if not ok_ld or loaded ~= true then
        call_native("MISC::_RELEASE_OUTFIT_COLLECTION", "u32->", c)
        return false
    end
    job.collection = c
    job.phase = "loading"
    job.elapsed = 0
    return true
end

local function tick_pending_outfit(dt: number)
    local job = pending_outfit
    if job == nil then
        return
    end
    job.elapsed += dt
    if job.phase == "wait_worn" then
        local ready_to_stream = job.elapsed >= 0.05
        if not ready_to_stream and native_present("INVENTORY::INVENTORY_GET_INVENTORY_ITEM") then
            local rec = buffer.create(128)
            local ok_r, got = call_native("INVENTORY::INVENTORY_GET_INVENTORY_ITEM", "i32,buf,buf,b->b", job.inv_id, job.guid, rec, false)
            if ok_r and got == true and buffer.readu8(rec, 0x28) ~= 0 then
                ready_to_stream = true
            end
        end
        if ready_to_stream then
            if not start_outfit_collection_apply(job) then
                cancel_pending_outfit()
            end
        elseif job.elapsed >= 1.5 then
            cancel_pending_outfit()
        end
    elseif job.phase == "loading" then
        local c = job.collection
        if c == nil then
            pending_outfit = nil
            return
        end
        local ok_app, req = call_native("MISC::_GET_APPEARANCE_OF_OUTFIT_COLLECTION", "u32->h", c)
        if ok_app and req ~= nil and req ~= 0 then
            local ok_has, loaded = call_native("MISC::_HAS_OUTFIT_REQUEST_LOADED", "h->b", req)
            if ok_has and loaded == true then
                call_native("INVENTORY::_APPLY_INVENTORY_ITEM_TO_PED", "h,h,b->b", job.ped, req, false)
                local ok_ch, ch = call_native("PLAYER::_GET_PLAYER_CHARACTER_HASH", "i32->u32", 0)
                if ok_ch and type(ch) == "number" and ch ~= 0 then
                    call_native("PERSCHAR::_SET_PERSCHAR_OUTFIT", "u32,u32->", ch, 0)
                end
                call_native("PED::_SET_PRESET_OUTFIT_FOR_PED", "h,u32->b", job.ped, 0)
                call_native("MISC::_RELEASE_OUTFIT_COLLECTION", "u32->", c)
                job.collection = nil
                pending_outfit = nil
                return
            end
        end
        if job.elapsed >= 5.0 then
            cancel_pending_outfit()
        end
    end
end

local function equip_granted_guid_live(item: any): (boolean, string?)
    if not native_present("INVENTORY::_INVENTORY_GET_INVENTORY_ID_FROM_PED") or
       not native_present("INVENTORY::_INVENTORY_EQUIP_ITEM_WITH_GUID") then
        return true, nil -- offline stand-in without inventory natives
    end
    local ok_ped, ped = call_native("PLAYER::PLAYER_PED_ID", "->h")
    if not ok_ped or ped == nil or ped == 0 then
        return true, nil -- offline test host with no live ped
    end
    local ok_inv, inv_id = call_native("INVENTORY::_INVENTORY_GET_INVENTORY_ID_FROM_PED", "h->i32", ped)
    if not ok_inv or type(inv_id) ~= "number" or inv_id == 0 then
        return true, nil -- offline test host with default unmocked inventory id
    end
    if inv_id == -1 then
        return false, "player inventory unavailable"
    end
    if not native_has(item) then
        local granted, grant_err = grant_now(item)
        if not granted then
            return false, grant_err
        end
    end
    -- Deterministic GUID assigned by VISE::_WARDROBE_GRANT:
    -- { 0x8000000000000000, 0x5649534500000000 | item.hash }.
    -- 1.0.2.1 script GUID converter (0x010FF7B0) reads high DWORD first per 64-bit half.
    local guid = buffer.create(32)
    buffer.writeu32(guid, 0, 0x80000000)
    buffer.writeu32(guid, 4, 0)
    buffer.writeu32(guid, 8, 0x56495345)
    buffer.writeu32(guid, 12, item.hash)

    local old_kits: { number } = {}
    local already_worn = false
    if native_present("INVENTORY::INVENTORY_GET_INVENTORY_ITEM") and
       native_present("INVENTORY::_INVENTORY_GET_INVENTORY_ITEM_CHILD") then
        local target = buffer.create(128)
        local ok_t, got_t = call_native("INVENTORY::INVENTORY_GET_INVENTORY_ITEM", "i32,buf,buf,b->b", inv_id, guid, target, false)
        if ok_t and got_t == true then
            already_worn = buffer.readu8(target, 0x28) ~= 0
            local slot = buffer.readu32(target, 0x24)
            local parent = buffer.create(32)
            buffer.copy(parent, 0, target, 0x14, 16)
            local wardrobe = buffer.create(128)
            local ok_w, got_w = call_native("INVENTORY::INVENTORY_GET_INVENTORY_ITEM", "i32,buf,buf,b->b", inv_id, parent, wardrobe, false)
            if ok_w and got_w == true and slot ~= 0 then
                local count = math.min(buffer.readu32(wardrobe, 0x38), 8192)
                for i = 0, count - 1 do
                    local child = buffer.create(128)
                    local ok_c, got_c = call_native("INVENTORY::_INVENTORY_GET_INVENTORY_ITEM_CHILD", "i32,buf,i32,buf->b", inv_id, parent, i, child)
                    if ok_c and got_c == true then
                        local h = buffer.readu32(child, 0x10)
                        if buffer.readu8(child, 0x28) ~= 0 and
                           buffer.readu32(child, 0x24) == slot and
                           h ~= item.hash and
                           h ~= BODY_MALE_HASH and
                           h ~= BODY_FEMALE_HASH then
                            table.insert(old_kits, h)
                            call_native("INVENTORY::_INVENTORY_EQUIP_ITEM_WITH_GUID", "i32,buf,b,u32->i32", inv_id, child, false, 0)
                        end
                    end
                end
            end
        end
    end

    if not already_worn then
        local ok_eq, eq_res = call_native("INVENTORY::_INVENTORY_EQUIP_ITEM_WITH_GUID", "i32,buf,b,u32->i32", inv_id, guid, true, 0)
        if not ok_eq then
            return false, "inventory equip call failed"
        end
        if type(eq_res) == "number" and eq_res == 0 then
            return false, "inventory equip refused"
        end
    end

    -- Inventory equip alone doesn't update the live ped model; stream and apply the outfit collection.
    cancel_pending_outfit()
    pending_outfit = {
        phase = "wait_worn",
        ped = ped,
        inv_id = inv_id,
        guid = guid,
        item = item,
        old_kits = old_kits,
        packed_pair = resolve_outfit_pair(item),
        collection = nil,
        elapsed = 0,
    }
    return true, nil
end

function WardrobeShop.equip_item(item_id: string): (boolean, any)
    if type(item_id) ~= "string" then
        return false, "unknown item"
    end
    local item = items_by_id[item_id]
    if item == nil then
        return false, "unknown item"
    end
    if not item.owned then
        local ok, res = WardrobeShop.grant_item(item_id)
        if not ok then
            return false, res
        end
    else
        local allowed, why = protagonist_allows(item.protagonist)
        if not allowed then
            return false, why
        end
    end
    local dressed, dress_why = equip_granted_guid_live(item)
    if not dressed then
        return false, dress_why
    end
    item.equipped = true
    emit_event("vise.wardrobe_shop.equipped", equipped_payload(item, item.price))
    return true, item
end

function WardrobeShop.purchase(item_id: string, opts: any?): (boolean, any)
    if type(item_id) ~= "string" then
        return false, "unknown item"
    end
    local item = items_by_id[item_id]
    if item == nil then
        return false, "unknown item"
    end
    if not item.live then
        return false, "item not ready"
    end
    if not WardrobeShop.available() then
        return false, "natives unavailable"
    end
    if not on_thread() then
        return false, "not on the script thread"
    end
    local allowed, why = protagonist_allows(item.protagonist)
    if not allowed then
        return false, why
    end
    if item.owned or storage_says_owned(item) or native_has(item) then
        return false, "already owned"
    end
    local mode, mode_err = pay_mode(opts)
    if mode == nil then
        return false, mode_err
    end
    local price = if item.price ~= nil then item.price else 0
    if type(opts) == "table" and opts.store ~= nil then
        if type(opts.store) ~= "string" or stores[opts.store] == nil then
            return false, "unknown store"
        end
        local override = stores[opts.store].prices[item_id]
        if override ~= nil then
            price = override
        end
    end
    if not notify_purchase(item, price, true) then
        return false, "purchase cancelled"
    end
    local bucket: number? = nil
    local taken = 0
    local paid_with = if mode == "bank" then "bank" else "wallet"
    if price > 0 then
        local ok, pathset, spent, spend_err = debit(mode, price)
        if not ok then
            return false, spend_err
        end
        bucket = pathset
        taken = spent or price
        paid_with = if pathset == BANK then "bank" else "wallet"
    end
    local granted, grant_err = grant_now(item)
    if not granted then
        if bucket ~= nil then
            credit(bucket, taken)
        end
        return false, grant_err
    end
    emit_event("vise.wardrobe_shop.purchased", purchased_payload(item, price, paid_with))
    local equip = true
    if type(opts) == "table" and opts.equip == false then
        equip = false
    end
    if equip then
        local dressed, dress_why = equip_granted_guid_live(item)
        if dressed then
            item.equipped = true
            emit_event("vise.wardrobe_shop.equipped", equipped_payload(item, price))
        else
            warn(item, dress_why or "equip failed")
        end
    end
    return true, item
end

function WardrobeShop.has_item(item_id: string): boolean
    if type(item_id) ~= "string" then
        return false
    end
    local item = items_by_id[item_id]
    if item == nil then
        return false
    end
    if item.owned or storage_says_owned(item) then
        return true
    end
    local owned = false
    pcall(function()
        owned = native_has(item)
    end)
    return owned
end

function WardrobeShop.list_items(): { any }
    local out = {}
    for i, item in items_order do
        out[i] = copy_item(item)
    end
    return out
end

function WardrobeShop.open_store(store_id: string): (boolean, any)
    if type(store_id) ~= "string" then
        return false, "unknown store"
    end
    local store = stores[store_id]
    if store == nil or not store.live then
        return false, if store == nil then "unknown store" else "store not ready"
    end
    if not WardrobeShop.available() then
        return false, "natives unavailable"
    end
    if not on_thread() then
        return false, "not on the script thread"
    end
    local allowed, why = protagonist_allows(store.protagonist)
    if not allowed then
        return false, why
    end
    local ok, res = call_native("VISE::_STORE_OPEN_SECTION", "u64,u64->i32", store.section_key, store.seconds)
    if not ok or type(res) ~= "number" then
        return false, "store section unavailable"
    end
    if res < 0 then
        if res == -1 then
            return false, "store section not ready"
        end
        if res == -3 then
            return false, "store section not found"
        end
        return false, "store section unavailable"
    end
    if store.seconds > 0 and res == 0 then
        return false, "store section not shown"
    end
    redirected = true
    if store.counter ~= nil then
        local counter = store.counter
        local cx, cy, cz = counter.x, counter.y, counter.z
        if cx == 0 and cy == 0 and cz == 0 then
            local ok_ped, ped = call_native("PLAYER::PLAYER_PED_ID", "->h")
            if ok_ped and ped ~= nil and ped ~= 0 then
                local ok_pos, px, py, pz = call_native("ENTITY::GET_ENTITY_COORDS", "h,b->v3", ped, true)
                if ok_pos and type(px) == "number" and type(py) == "number" and type(pz) == "number" then
                    cx, cy, cz = px, py, pz
                end
            end
        end
        local opened, code = call_native(
            "VISE::_STORE_COUNTER_OPEN",
            "f32,f32,f32,f32,u32->i32",
            cx,
            cy,
            cz,
            counter.max_dist,
            store.section_key or 0
        )
        if not opened or code ~= 1 then
            call_native("VISE::_STORE_OPEN_SECTION", "u64,u64->i32", 0, 0)
            redirected = false
            if code == 0 then
                return false, "no rack in reach"
            end
            if code == -4 then
                return false, "store redirect not running"
            end
            return false, "store counter unavailable"
        end
    end
    return true, store
end

function WardrobeShop.close_store(): (boolean, string?)
    if not WardrobeShop.available() then
        return false, "natives unavailable"
    end
    if not on_thread() then
        return false, "not on the script thread"
    end
    local ok, res = call_native("VISE::_STORE_OPEN_SECTION", "u64,u64->i32", 0, 0)
    if not ok or (type(res) == "number" and res < 0) then
        return false, "store section unavailable"
    end
    redirected = false
    return true, nil
end

function WardrobeShop.on_purchase(fn: (any, number) -> any): number
    if type(fn) ~= "function" then
        return 0
    end
    next_token += 1
    callbacks[next_token] = fn
    return next_token
end

function WardrobeShop.off_purchase(token: number): boolean
    if callbacks[token] == nil then
        return false
    end
    callbacks[token] = nil
    return true
end

function WardrobeShop.cleanup(): number
    local removed = 0
    local can_call = not skip_native_cleanup and natives_ready()
    local had_items = #items_order > 0
    local had_store = false
    for _ in stores do
        had_store = true
        break
    end
    if can_call then
        for _, item in items_order do
            if item.preload == true and type(item.hash) == "number" then
                local ok = call_native("VISE::_ITEM_INFO_PRELOAD", "u64,u64->i32", item.hash, 0)
                if ok then
                    removed += 1
                end
                item.preload = false
            end
        end
        if redirected or had_items or had_store then
            call_native("VISE::_STORE_OPEN_SECTION", "u64,u64->i32", 0, 0)
        end
    end
    cancel_pending_outfit()
    items_by_id = {}
    items_order = {}
    hash_owner = {}
    section_anchor = {}
    stores = {}
    plans = {}
    queue = {}
    retries = {}
    racks_watched = false
    redirected = false
    watch_acc = 0
    return removed
end

local function poll_owned()
    if unloading then
        return
    end
    for _, item in items_order do
        if item.live and not item.owned and native_has(item) then
            item.owned = true
            remember_owned(item)
            local price = if item.price ~= nil then item.price else 0
            notify_purchase(item, price, false)
            emit_event("vise.wardrobe_shop.purchased", purchased_payload(item, price, "game"))
            item.equipped = true
            emit_event("vise.wardrobe_shop.equipped", equipped_payload(item, price))
        end
    end
end

local function flush_queue()
    local batch = queue
    queue = {}
    for _, job in batch do
        if job.kind == "item" then
            local record = items_by_id[job.id]
            if record ~= nil and not record.live then
                record.queued = false
                local ok, reason = commit_item(record)
                if not ok and not record.pending then
                    record.live = false
                    record.queued = false
                    warn(record, tostring(reason))
                end
            end
        elseif job.kind == "store" then
            local store = stores[job.id]
            if store ~= nil and not store.live then
                store.queued = false
                commit_store(store)
            end
        end
    end
end

local function flush_retries(dt: number)
    local done = {}
    for id, job in retries do
        job.wait += dt
        if job.wait >= WATCH_SECONDS then
            job.wait = 0
            job.left -= 1
            local record = items_by_id[id]
            if record == nil or job.left <= 0 then
                table.insert(done, id)
                if record ~= nil and not record.live then
                    record.pending = false
                end
            else
                local stamp = job.stamp
                commit_item(record)
                local again = retries[id]
                if again == nil or again.stamp == stamp then
                    table.insert(done, id)
                    if not record.live then
                        record.pending = false
                    end
                end
            end
        end
    end
    for _, id in done do
        retries[id] = nil
    end
end

local function on_tick(dt: number)
    if unloading then
        return
    end
    thread_ok = true
    flush_queue()
    local step = if type(dt) == "number" then dt else 0
    tick_pending_outfit(step)
    flush_retries(step)
    watch_acc += step
    if watch_acc >= WATCH_SECONDS then
        watch_acc = 0
        poll_owned()
    end
end

local function install()
    if installed then
        return
    end
    installed = true
    pcall(function()
        vise.on_tick(on_tick)
    end)
    pcall(function()
        vise.on_unload(function(reason: string)
            unloading = true
            skip_native_cleanup = reason == "shutdown"
            WardrobeShop.cleanup()
        end)
    end)
end

install()

return WardrobeShop
