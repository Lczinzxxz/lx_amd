-- VISE Gun-Shop / ItemDatabase Helper Library (`scripts/lib/shop.luau`)
-- High-level Luau wrapper for VI 1.0.2.1 ITEMDATABASE catalog queries and
-- VISE custom gun-shop item injection (`vise.shop` when wired by core).
-- Loadable via `local Shop = require("shop")`.

local Shop = {}

export type ShopItemOptions = {
    filter_mask_match: number?, -- 0 = any weapon/shop collection
    price_override: number?,    -- -1 = keep stock price
    force_unlock: boolean?,     -- default true (override _ITEMDATABASE_IS_ITEM_BLOCKED)
    category_hash: (string | number)?,
}

local unload_hook_installed = false

-- Offline tests cannot assign vise.shop or vise.native (the host freezes vise).
-- nil uses the live globals. false forces that side off.
Shop.hooks = {
    bridge = nil :: any,
    native = nil :: any,
}

local function get_core_bridge(): any
    local hooked = Shop.hooks.bridge
    if hooked == false then
        return nil
    end
    if type(hooked) == "table" then
        return hooked
    end
    local bridge = (vise :: any)["shop"]
    if type(bridge) == "table" then
        return bridge
    end
    return nil
end

-- Resolves an item/tag/category name (JOAAT32 via `vise.joaat`), hex string ("0x..."),
-- or non-negative integer into a 32-bit unsigned hash number.
function Shop.resolve_hash(value: string | number): number?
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

local function ensure_unload_cleanup()
    if unload_hook_installed then
        return
    end
    unload_hook_installed = true
    vise.on_unload(function(_reason)
        Shop.clear()
    end)
end

-- Returns true when the native C++ shop catalog injection bridge (`vise.shop`) is active.
function Shop.catalog_available(): boolean
    local bridge = get_core_bridge()
    if bridge == nil then
        return false
    end
    if type(bridge.is_available) == "function" then
        return bridge.is_available() == true
    end
    if type(bridge.available) == "function" then
        return bridge.available() == true
    end
    return type(bridge.add_item) == "function"
end

local function natives_ready(): boolean
    local hooked = Shop.hooks.native
    if hooked == false then
        return false
    end
    if type(hooked) == "table" then
        if type(hooked.available) == "function" then
            return hooked.available() == true
        end
        return type(hooked.call) == "function"
    end
    return vise.native.available()
end

local function native_call(name: string, sig: string, ...: any): ...any
    local hooked = Shop.hooks.native
    if type(hooked) == "table" and type(hooked.call) == "function" then
        return hooked.call(name, sig, ...)
    end
    return vise.native.call(name, sig, ...)
end

-- Registers a weapon or item hash for injection into live ITEMDATABASE gun-shop
-- collections. Registrations are owner-tagged and automatically removed on reload/unload.
function Shop.add_item(item: string | number, opts: ShopItemOptions?): (boolean, number | string)
    local item_hash = Shop.resolve_hash(item)
    if item_hash == nil then
        return false, "invalid item hash or name"
    end

    local bridge = get_core_bridge()
    if bridge == nil or type(bridge.add_item) ~= "function" then
        return false, "vise.shop catalog bridge unavailable"
    end

    local category_hash = 0
    if opts ~= nil and opts.category_hash ~= nil then
        local resolved_cat = Shop.resolve_hash(opts.category_hash)
        if resolved_cat == nil then
            return false, "invalid category_hash"
        end
        category_hash = resolved_cat
    end

    local spec = {
        item_hash = item_hash,
        filter_mask_match = if opts ~= nil and opts.filter_mask_match ~= nil then opts.filter_mask_match else 0,
        price_override = if opts ~= nil and opts.price_override ~= nil then opts.price_override else -1,
        force_unlock = if opts ~= nil and opts.force_unlock ~= nil then opts.force_unlock else true,
        category_hash = category_hash,
    }

    local ok, res, err = pcall(bridge.add_item, spec)
    if not ok then
        return false, tostring(res)
    end
    if res == false then
        return false, if err ~= nil then tostring(err) else "add_item rejected"
    end

    ensure_unload_cleanup()
    return true, item_hash
end

-- Unregisters a previously registered custom shop item owned by this script.
function Shop.remove_item(item: string | number): boolean
    local item_hash = Shop.resolve_hash(item)
    if item_hash == nil then
        return false
    end
    local bridge = get_core_bridge()
    if bridge == nil or type(bridge.remove_item) ~= "function" then
        return false
    end
    local ok, res = pcall(bridge.remove_item, item_hash)
    return ok and res == true
end

-- Clears all custom shop items registered by this script.
function Shop.clear(): number
    local bridge = get_core_bridge()
    if bridge == nil then
        return 0
    end
    local fn = bridge.clear or bridge.clear_owner
    if type(fn) ~= "function" then
        return 0
    end
    local ok, removed = pcall(fn)
    if ok and type(removed) == "number" then
        return removed
    end
    return 0
end

export type ShopObservedCollection = {
    collection_id: number,
    sequence: number,
    filter_hash: number,
    item_count: number,
    filter_bytes: { number },
    sample_hashes: { number },
}

-- Returns how many live shop collections have been captured in VISE's 16-entry ring buffer.
function Shop.observed_count(): number
    local bridge = get_core_bridge()
    if bridge == nil then
        return 0
    end
    local fn = bridge.observed_count or bridge.get_observed_count
    if type(fn) ~= "function" then
        return 0
    end
    local ok, count = pcall(fn)
    if ok and type(count) == "number" then
        return count
    end
    return 0
end

-- Newest retained shop collections, oldest of that window first, at most 16.
-- Each row carries the slot, packed filter mask, 48 filter bytes, and sample hashes.
function Shop.observed_collections(): { ShopObservedCollection }
    local bridge = get_core_bridge()
    if bridge == nil or type(bridge.observed_collections) ~= "function" then
        return {}
    end
    local ok, rows = pcall(bridge.observed_collections)
    if ok and type(rows) == "table" then
        return rows
    end
    return {}
end

-- ---------------------------------------------------------------------------
-- Verified VI 1.0.2.1 ITEMDATABASE / MISC scalar native wrappers
-- ---------------------------------------------------------------------------

function Shop.is_item_blocked(item: string | number): boolean?
    if not natives_ready() then
        return nil
    end
    local h = Shop.resolve_hash(item)
    if h == nil then
        return nil
    end
    local ok, blocked = pcall(native_call, "ITEMDATABASE::_ITEMDATABASE_IS_ITEM_BLOCKED", "u32->b", h)
    if not ok then
        return nil
    end
    return blocked == true
end

function Shop.is_key_valid(item: string | number, cost_type: number?): boolean?
    if not natives_ready() then
        return nil
    end
    local h = Shop.resolve_hash(item)
    if h == nil then
        return nil
    end
    local ok, valid = pcall(
        native_call,
        "ITEMDATABASE::_ITEMDATABASE_IS_KEY_VALID",
        "u32,u32->b",
        h,
        cost_type or 0
    )
    if not ok then
        return nil
    end
    return valid == true
end

function Shop.is_award_disabled(award: string | number, cost_type: number?): boolean?
    if not natives_ready() then
        return nil
    end
    local h = Shop.resolve_hash(award)
    if h == nil then
        return nil
    end
    local ok, disabled = pcall(
        native_call,
        "ITEMDATABASE::_ITEMDATABASE_IS_AWARD_DISABLED",
        "u32,u32->b",
        h,
        cost_type or 0
    )
    if not ok then
        return nil
    end
    return disabled == true
end

function Shop.is_intrinsic_item(item: string | number, cost_type: number?): boolean?
    if not natives_ready() then
        return nil
    end
    local h = Shop.resolve_hash(item)
    if h == nil then
        return nil
    end
    local ok, intrinsic = pcall(
        native_call,
        "ITEMDATABASE::_ITEMDATABASE_IS_INTRINSIC_ITEM",
        "u32,u32->b",
        h,
        cost_type or 0
    )
    if not ok then
        return nil
    end
    return intrinsic == true
end

function Shop.shop_overrides_count(item: string | number, cost_type: number?): number?
    if not natives_ready() then
        return nil
    end
    local h = Shop.resolve_hash(item)
    if h == nil then
        return nil
    end
    local ok, count = pcall(
        native_call,
        "ITEMDATABASE::_ITEMDATABASE_GET_ITEM_SHOP_OVERRIDES_COUNT",
        "u32,u32->i32",
        h,
        cost_type or 0
    )
    if not ok then
        return nil
    end
    return count
end

function Shop.acquire_costs_count(item: string | number, cost_type: number?): number?
    if not natives_ready() then
        return nil
    end
    local h = Shop.resolve_hash(item)
    if h == nil then
        return nil
    end
    local ok, count = pcall(
        native_call,
        "ITEMDATABASE::_ITEMDATABASE_GET_ACQUIRE_COSTS_COUNT",
        "u32,u32->i32",
        h,
        cost_type or 0
    )
    if not ok then
        return nil
    end
    return count
end

function Shop.has_tag(item: string | number, tag: string | number, cost_type: number?): boolean?
    if not natives_ready() then
        return nil
    end
    local item_h = Shop.resolve_hash(item)
    local tag_h = Shop.resolve_hash(tag)
    if item_h == nil or tag_h == nil then
        return nil
    end
    local ok, has = pcall(
        native_call,
        "ITEMDATABASE::_ITEMDATABASE_DOES_ITEM_HAVE_TAG",
        "u32,u32,u32->b",
        item_h,
        tag_h,
        cost_type or 0
    )
    if not ok then
        return nil
    end
    return has == true
end

function Shop.item_pathset(item: string | number, slot_hash: (string | number)?, cost_type: number?): number?
    if not natives_ready() then
        return nil
    end
    local item_h = Shop.resolve_hash(item)
    if item_h == nil then
        return nil
    end
    local slot_h = 0
    if slot_hash ~= nil then
        local resolved = Shop.resolve_hash(slot_hash)
        if resolved == nil then
            return nil
        end
        slot_h = resolved
    end
    local ok, pathset = pcall(
        native_call,
        "ITEMDATABASE::_ITEMDATABASE_GET_ITEM_PATHSET",
        "u32,u32,u32->i32",
        item_h,
        slot_h,
        cost_type or 0
    )
    if not ok then
        return nil
    end
    return pathset
end

function Shop.item_category(item: string | number): number?
    if not natives_ready() then
        return nil
    end
    local h = Shop.resolve_hash(item)
    if h == nil then
        return nil
    end
    local ok, cat = pcall(native_call, "ITEMDATABASE::_GET_ITEM_CATEGORY", "u32->i32", h)
    if not ok then
        return nil
    end
    return cat
end

function Shop.release_collection(collection_id: number): boolean
    if not natives_ready() then
        return false
    end
    local ok, released = pcall(
        native_call,
        "ITEMDATABASE::_ITEMDATABASE_RELEASE_ITEM_COLLECTION",
        "i32->b",
        collection_id
    )
    return ok and released == true
end

function Shop.set_sell_shop_hashes(h0: string | number, h1: string | number, h2: string | number): boolean
    if not natives_ready() then
        return false
    end
    local a = Shop.resolve_hash(h0) or 0
    local b = Shop.resolve_hash(h1) or 0
    local c = Shop.resolve_hash(h2) or 0
    local ok = pcall(native_call, "MISC::_SET_ALL_SELL_SHOP_HASHES", "u32,u32,u32->", a, b, c)
    return ok
end

function Shop.notify_menu_toggled(is_open: boolean): boolean
    if not natives_ready() then
        return false
    end
    local ok = pcall(native_call, "MISC::_ON_SHOP_MENU_TOGGLED", "b->", is_open)
    return ok
end

return Shop
