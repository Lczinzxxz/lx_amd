--!strict
-- VISE declarative XML patch builder (`scripts/lib/xml_patch.luau`)
--
-- Builds `vise.xml_patch.v1` documents for `.vpatch.json`. Op names and fields
-- match `vise_vfs::xml_patch` in plugins/vise-vfs/src/xml_patch_engine.hpp.
-- `normalize_target` mirrors `vise_vfs::normalize_vfs_path`.
-- `detect_conflicts` applies the same writer / bit-overlap rules as apply_one
-- when each path string names a distinct node (no XML document is loaded).

local xml_patch = {}

local SCHEMA = "vise.xml_patch.v1"
local MAX_PATH = 1024
local MAX_MOD = 256
local MAX_OPS = 4096
local INT_MIN = -2147483648
local INT_MAX = 2147483647

export type OpTable = {
	op: string,
	path: string,
	attr: string?,
	value: string?,
	factor: number?,
	delta: number?,
	min: number?,
	max: number?,
	mask: string?,
	xml: string?,
	dedupe_text: string?,
	match_child: string?,
	match_value: string?,
}

export type PresetTable = {
	label: string,
	blurb: string?,
	default_on: boolean?,
}

export type PatchTable = {
	schema: string,
	mod: string,
	target: string,
	priority: number,
	enabled: boolean?,
	preset: PresetTable?,
	ops: { OpTable },
	source_path: string?,
}

export type ConflictEntry = {
	target: string,
	path: string,
	field: string,
	mod_a: string,
	mod_b: string,
	detail: string,
}

type OpRec = {
	op: string,
	path: string,
	attr: string?,
	value: string?,
	has_value: boolean,
	factor: number?,
	delta: number?,
	min_value: number?,
	max_value: number?,
	mask: string?,
	xml: string?,
	dedupe_text: string?,
	match_child: string?,
	match_value: string?,
}

type Builder = {
	mod: string,
	target_raw: string,
	priority: number,
	enabled_flag: boolean,
	preset_label: string?,
	preset_blurb: string?,
	preset_default_on: boolean?,
	ops: { OpRec },
	set_attr: (self: Builder, path: string, attr: string, value: string) -> Builder,
	scale_attr: (self: Builder, path: string, attr: string, factor: number, min: number?, max: number?) -> Builder,
	add_attr: (self: Builder, path: string, attr: string, delta: number, min: number?, max: number?) -> Builder,
	set_text: (self: Builder, path: string, value: string) -> Builder,
	bitset_set: (self: Builder, path: string, mask_hex_or_int: string | number, attr: string?) -> Builder,
	bitset_clear: (self: Builder, path: string, mask_hex_or_int: string | number, attr: string?) -> Builder,
	append_child: (self: Builder, path: string, xml_fragment: string, dedupe_text: string?) -> Builder,
	remove_node: (self: Builder, path: string) -> Builder,
	upsert_item: (self: Builder, path: string, match_child: string, match_value: string, xml_fragment: string) -> Builder,
	enabled: (self: Builder, flag: boolean) -> Builder,
	preset: (self: Builder, label: string, blurb: string?, default_on: boolean?) -> Builder,
	validate: (self: Builder) -> (boolean, string?),
	to_table: (self: Builder) -> PatchTable,
	to_json: (self: Builder, pretty: boolean?) -> string,
}

local function is_finite(n: number): boolean
	return n == n and n ~= math.huge and n ~= -math.huge
end

local function to_lower_ascii(ch: string): string
	local b = string.byte(ch)
	if b >= 65 and b <= 90 then
		return string.char(b + 32)
	end
	return ch
end

local function lower_ascii(text: string): string
	return (string.gsub(text, "%a", to_lower_ascii))
end

function xml_patch.normalize_target(raw: string): string?
	if type(raw) ~= "string" or raw == "" or #raw > MAX_PATH then
		return nil
	end
	if string.find(raw, "\0", 1, true) ~= nil then
		return nil
	end
	local colon = string.find(raw, ":", 1, true)
	if colon == nil or colon == 1 or (colon - 1) > 64 then
		return nil
	end
	local mount = string.sub(raw, 1, colon - 1)
	if mount == "." or mount == ".." then
		return nil
	end
	if string.match(mount, "^[A-Za-z0-9_%-%.]+$") == nil then
		return nil
	end
	local rest = string.sub(raw, colon + 1)
	rest = string.gsub(rest, "^[/\\]+", "")
	if rest == "" then
		return nil
	end
	local out = lower_ascii(mount) .. ":/"
	local first = true
	local i = 1
	local n = #rest
	while i <= n do
		local c = string.sub(rest, i, i)
		while i <= n and (c == "/" or c == "\\") do
			i += 1
			c = string.sub(rest, i, i)
		end
		if i > n then
			break
		end
		local start_i = i
		while i <= n do
			c = string.sub(rest, i, i)
			if c == "/" or c == "\\" then
				break
			end
			local b = string.byte(c)
			if b < 0x20 or b == 0x7F or c == ":" then
				return nil
			end
			i += 1
		end
		local seg = string.sub(rest, start_i, i - 1)
		if seg == ".." then
			return nil
		end
		if seg ~= "." then
			if not first then
				out ..= "/"
			end
			first = false
			out ..= lower_ascii(seg)
		end
	end
	if first then
		return nil
	end
	return out
end

local function json_escape(text: string): string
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

local function json_string(text: string): string
	return '"' .. json_escape(text) .. '"'
end

local function json_number(n: number): string?
	if not is_finite(n) then
		return nil
	end
	if math.floor(n) == n and n >= -9007199254740992 and n <= 9007199254740992 then
		return string.format("%.0f", n)
	end
	return string.format("%.16g", n)
end

local function mask_to_hex16(raw: string | number): string?
	local hex: string
	if type(raw) == "number" then
		if not is_finite(raw) or raw < 0 or raw > 9007199254740992 or math.floor(raw) ~= raw then
			return nil
		end
		hex = string.format("%x", raw)
	elseif type(raw) == "string" then
		if raw == "" or #raw > 18 then
			return nil
		end
		local body = raw
		if string.sub(raw, 1, 2) == "0x" or string.sub(raw, 1, 2) == "0X" then
			body = string.sub(raw, 3)
			if body == "" or string.match(body, "^[0-9A-Fa-f]+$") == nil then
				return nil
			end
			hex = lower_ascii(body)
		else
			if string.match(body, "^[0-9]+$") == nil then
				return nil
			end
			local n = tonumber(body)
			if n == nil or n < 0 or n > 9007199254740992 or math.floor(n) ~= n then
				return nil
			end
			hex = string.format("%x", n)
		end
	else
		return nil
	end
	if #hex > 16 then
		return nil
	end
	return string.rep("0", 16 - #hex) .. hex
end

local function hex_and(a: string, b: string): boolean
	for i = 1, 16 do
		local da = tonumber(string.sub(a, i, i), 16) or 0
		local db = tonumber(string.sub(b, i, i), 16) or 0
		if bit32.band(da, db) ~= 0 then
			return true
		end
	end
	return false
end

local function hex_or(a: string, b: string): string
	local parts: { string } = {}
	for i = 1, 16 do
		local da = tonumber(string.sub(a, i, i), 16) or 0
		local db = tonumber(string.sub(b, i, i), 16) or 0
		parts[i] = string.format("%x", bit32.bor(da, db))
	end
	return table.concat(parts)
end

local function push_op(self: Builder, rec: OpRec): Builder
	table.insert(self.ops, rec)
	return self
end

local function bounds(min: number?, max: number?): (number?, number?)
	return min, max
end

local BuilderMethods = {}

function BuilderMethods.set_attr(self: Builder, path: string, attr: string, value: string): Builder
	return push_op(self, {
		op = "set_attr",
		path = path,
		attr = attr,
		value = value,
		has_value = true,
	})
end

function BuilderMethods.scale_attr(self: Builder, path: string, attr: string, factor: number, min: number?, max: number?): Builder
	local lo, hi = bounds(min, max)
	return push_op(self, {
		op = "scale_attr",
		path = path,
		attr = attr,
		has_value = false,
		factor = factor,
		min_value = lo,
		max_value = hi,
	})
end

function BuilderMethods.add_attr(self: Builder, path: string, attr: string, delta: number, min: number?, max: number?): Builder
	local lo, hi = bounds(min, max)
	return push_op(self, {
		op = "add_attr",
		path = path,
		attr = attr,
		has_value = false,
		delta = delta,
		min_value = lo,
		max_value = hi,
	})
end

function BuilderMethods.set_text(self: Builder, path: string, value: string): Builder
	return push_op(self, {
		op = "set_text",
		path = path,
		has_value = true,
		value = value,
	})
end

function BuilderMethods.bitset_set(self: Builder, path: string, mask_hex_or_int: string | number, attr: string?): Builder
	local mask = if type(mask_hex_or_int) == "number" then string.format("%.0f", mask_hex_or_int) else mask_hex_or_int
	return push_op(self, {
		op = "bitset_set",
		path = path,
		attr = attr,
		has_value = false,
		mask = mask,
	})
end

function BuilderMethods.bitset_clear(self: Builder, path: string, mask_hex_or_int: string | number, attr: string?): Builder
	local mask = if type(mask_hex_or_int) == "number" then string.format("%.0f", mask_hex_or_int) else mask_hex_or_int
	return push_op(self, {
		op = "bitset_clear",
		path = path,
		attr = attr,
		has_value = false,
		mask = mask,
	})
end

function BuilderMethods.append_child(self: Builder, path: string, xml_fragment: string, dedupe_text: string?): Builder
	return push_op(self, {
		op = "append_child",
		path = path,
		has_value = false,
		xml = xml_fragment,
		dedupe_text = dedupe_text,
	})
end

function BuilderMethods.remove_node(self: Builder, path: string): Builder
	return push_op(self, {
		op = "remove_node",
		path = path,
		has_value = false,
	})
end

function BuilderMethods.upsert_item(self: Builder, path: string, match_child: string, match_value: string, xml_fragment: string): Builder
	return push_op(self, {
		op = "upsert_item",
		path = path,
		has_value = false,
		match_child = match_child,
		match_value = match_value,
		xml = xml_fragment,
	})
end

function BuilderMethods.enabled(self: Builder, flag: boolean): Builder
	self.enabled_flag = flag
	return self
end

function BuilderMethods.preset(self: Builder, label: string, blurb: string?, default_on: boolean?): Builder
	self.preset_label = label
	self.preset_blurb = blurb
	self.preset_default_on = default_on
	return self
end

local function op_error(index: number, message: string): string
	return string.format("op[%d]: %s", index, message)
end

local function check_bounds(rec: OpRec, index: number): string?
	if rec.min_value ~= nil and not is_finite(rec.min_value) then
		return op_error(index, "min is not finite")
	end
	if rec.max_value ~= nil and not is_finite(rec.max_value) then
		return op_error(index, "max is not finite")
	end
	if rec.min_value ~= nil and rec.max_value ~= nil and rec.min_value > rec.max_value then
		return op_error(index, "min > max")
	end
	return nil
end

function BuilderMethods.validate(self: Builder): (boolean, string?)
	if type(self.mod) ~= "string" or self.mod == "" or #self.mod > MAX_MOD then
		return false, "mod id missing or longer than 256 bytes"
	end
	if string.find(self.mod, "\0", 1, true) ~= nil then
		return false, "mod id contains NUL"
	end
	local target = xml_patch.normalize_target(self.target_raw)
	if target == nil then
		return false, "target rejected by virtual path rules"
	end
	if not is_finite(self.priority) or math.floor(self.priority) ~= self.priority then
		return false, "priority must be a finite integer"
	end
	if self.priority < INT_MIN or self.priority > INT_MAX then
		return false, "priority out of range"
	end
	if #self.ops > MAX_OPS then
		return false, "too many ops"
	end
	if self.preset_label ~= nil and self.preset_label == "" then
		return false, "preset label is empty"
	end
	for index, rec in ipairs(self.ops) do
		if type(rec.path) ~= "string" or rec.path == "" then
			return false, op_error(index, "path is empty")
		end
		if string.find(rec.path, "\0", 1, true) ~= nil then
			return false, op_error(index, "path contains NUL")
		end
		if rec.op == "set_attr" then
			if rec.attr == nil or rec.attr == "" or not rec.has_value then
				return false, op_error(index, "set_attr needs attr and value")
			end
		elseif rec.op == "scale_attr" then
			if rec.attr == nil or rec.attr == "" or rec.factor == nil or not is_finite(rec.factor) then
				return false, op_error(index, "scale_attr needs attr and a finite factor")
			end
			local err = check_bounds(rec, index)
			if err ~= nil then
				return false, err
			end
		elseif rec.op == "add_attr" then
			if rec.attr == nil or rec.attr == "" or rec.delta == nil or not is_finite(rec.delta) then
				return false, op_error(index, "add_attr needs attr and a finite delta")
			end
			local err = check_bounds(rec, index)
			if err ~= nil then
				return false, err
			end
		elseif rec.op == "set_text" then
			if not rec.has_value or rec.value == nil then
				return false, op_error(index, "set_text needs value")
			end
		elseif rec.op == "bitset_set" or rec.op == "bitset_clear" then
			if rec.mask == nil or rec.mask == "" then
				return false, op_error(index, "bitset mask is empty")
			end
			if mask_to_hex16(rec.mask) == nil then
				return false, op_error(index, "bitset mask is not a hex or integer mask")
			end
		elseif rec.op == "append_child" then
			if rec.xml == nil or rec.xml == "" then
				return false, op_error(index, "append_child needs xml")
			end
		elseif rec.op == "remove_node" then
			-- path already checked
		elseif rec.op == "upsert_item" then
			if rec.match_child == nil or rec.match_child == "" or rec.xml == nil or rec.xml == "" then
				return false, op_error(index, "upsert_item needs match_child and xml")
			end
		else
			return false, op_error(index, "unknown op")
		end
	end
	return true, nil
end

local function op_to_table(rec: OpRec): OpTable
	local row: OpTable = {
		op = rec.op,
		path = rec.path,
	}
	if rec.attr ~= nil and rec.attr ~= "" then
		row.attr = rec.attr
	end
	if rec.has_value and rec.value ~= nil then
		row.value = rec.value
	end
	if rec.factor ~= nil then
		row.factor = rec.factor
	end
	if rec.delta ~= nil then
		row.delta = rec.delta
	end
	if rec.min_value ~= nil then
		row.min = rec.min_value
	end
	if rec.max_value ~= nil then
		row.max = rec.max_value
	end
	if rec.mask ~= nil then
		row.mask = rec.mask
	end
	if rec.xml ~= nil then
		row.xml = rec.xml
	end
	if rec.dedupe_text ~= nil then
		row.dedupe_text = rec.dedupe_text
	end
	if rec.match_child ~= nil then
		row.match_child = rec.match_child
	end
	if rec.match_value ~= nil then
		row.match_value = rec.match_value
	end
	return row
end

function BuilderMethods.to_table(self: Builder): PatchTable
	local target = xml_patch.normalize_target(self.target_raw) or self.target_raw
	local ops: { OpTable } = {}
	for i, rec in ipairs(self.ops) do
		ops[i] = op_to_table(rec)
	end
	local doc: PatchTable = {
		schema = SCHEMA,
		mod = self.mod,
		target = target,
		priority = self.priority,
		ops = ops,
	}
	if not self.enabled_flag then
		doc.enabled = false
	end
	if self.preset_label ~= nil then
		local preset: PresetTable = { label = self.preset_label }
		if self.preset_blurb ~= nil then
			preset.blurb = self.preset_blurb
		end
		if self.preset_default_on ~= nil then
			preset.default_on = self.preset_default_on
		end
		doc.preset = preset
	end
	return doc
end

local function emit_op_json(rec: OpRec, pretty: boolean, pad: string): string
	local fields: { string } = {}
	local function add(key: string, encoded: string)
		table.insert(fields, json_string(key) .. ":" .. (if pretty then " " else "") .. encoded)
	end
	add("op", json_string(rec.op))
	add("path", json_string(rec.path))
	if rec.attr ~= nil and rec.attr ~= "" then
		add("attr", json_string(rec.attr))
	end
	if rec.has_value and rec.value ~= nil then
		add("value", json_string(rec.value))
	end
	if rec.factor ~= nil then
		add("factor", json_number(rec.factor) or "null")
	end
	if rec.delta ~= nil then
		add("delta", json_number(rec.delta) or "null")
	end
	if rec.min_value ~= nil then
		add("min", json_number(rec.min_value) or "null")
	end
	if rec.max_value ~= nil then
		add("max", json_number(rec.max_value) or "null")
	end
	if rec.mask ~= nil then
		add("mask", json_string(rec.mask))
	end
	if rec.xml ~= nil then
		add("xml", json_string(rec.xml))
	end
	if rec.dedupe_text ~= nil then
		add("dedupe_text", json_string(rec.dedupe_text))
	end
	if rec.match_child ~= nil then
		add("match_child", json_string(rec.match_child))
	end
	if rec.match_value ~= nil then
		add("match_value", json_string(rec.match_value))
	end
	if not pretty then
		return "{" .. table.concat(fields, ",") .. "}"
	end
	local inner = pad .. "    "
	return "{\n" .. inner .. table.concat(fields, ",\n" .. inner) .. "\n" .. pad .. "}"
end

function BuilderMethods.to_json(self: Builder, pretty: boolean?): string
	local use_pretty = pretty == true
	local doc = self:to_table()
	local nl = if use_pretty then "\n" else ""
	local sp = if use_pretty then " " else ""
	local parts: { string } = {}
	local function field(key: string, encoded: string)
		table.insert(parts, json_string(key) .. ":" .. sp .. encoded)
	end
	field("schema", json_string(doc.schema))
	field("mod", json_string(doc.mod))
	field("target", json_string(doc.target))
	field("priority", json_number(doc.priority) or "0")
	if doc.enabled == false then
		field("enabled", "false")
	end
	if doc.preset ~= nil then
		local preset_fields: { string } = {}
		table.insert(preset_fields, json_string("label") .. ":" .. sp .. json_string(doc.preset.label))
		if doc.preset.blurb ~= nil then
			table.insert(preset_fields, json_string("blurb") .. ":" .. sp .. json_string(doc.preset.blurb))
		end
		if doc.preset.default_on ~= nil then
			local flag = if doc.preset.default_on then "true" else "false"
			table.insert(preset_fields, json_string("default_on") .. ":" .. sp .. flag)
		end
		local preset_json: string
		if use_pretty then
			preset_json = "{\n    " .. table.concat(preset_fields, ",\n    ") .. "\n  }"
		else
			preset_json = "{" .. table.concat(preset_fields, ",") .. "}"
		end
		field("preset", preset_json)
	end
	local op_json: { string } = {}
	for i, rec in ipairs(self.ops) do
		op_json[i] = emit_op_json(rec, use_pretty, if use_pretty then "    " else "")
	end
	local ops_body: string
	if not use_pretty then
		ops_body = "[" .. table.concat(op_json, ",") .. "]"
	elseif #op_json == 0 then
		ops_body = "[]"
	else
		ops_body = "[\n    " .. table.concat(op_json, ",\n    ") .. "\n  ]"
	end
	field("ops", ops_body)
	if not use_pretty then
		return "{" .. table.concat(parts, ",") .. "}"
	end
	return "{\n  " .. table.concat(parts, ",\n  ") .. "\n}"
end

function xml_patch.new(mod_id: string, target_vfs_path: string, priority: number?): Builder
	local builder: Builder = {
		mod = mod_id,
		target_raw = target_vfs_path,
		priority = if priority == nil then 0 else priority,
		enabled_flag = true,
		ops = {},
	}
	setmetatable(builder, { __index = BuilderMethods })
	return builder
end

type BitTouch = { mod: string, sets: string, clears: string }

local function read_string(row: { [string]: any }, key: string): string?
	local value = row[key]
	if type(value) == "string" then
		return value
	end
	return nil
end

local function patch_sort_key(doc: PatchTable): (number, string, string)
	local priority = if type(doc.priority) == "number" then doc.priority else 0
	local mod = if type(doc.mod) == "string" then doc.mod else ""
	local source = if type(doc.source_path) == "string" then doc.source_path else ""
	return priority, mod, source
end

function xml_patch.detect_conflicts(patches: { PatchTable }): { ConflictEntry }
	local ordered: { PatchTable } = {}
	for i, doc in ipairs(patches) do
		ordered[i] = doc
	end
	table.sort(ordered, function(a: PatchTable, b: PatchTable): boolean
		local ap, am, asrc = patch_sort_key(a)
		local bp, bm, bsrc = patch_sort_key(b)
		if ap ~= bp then
			return ap < bp
		end
		if am ~= bm then
			return am < bm
		end
		return asrc < bsrc
	end)

	local conflicts: { ConflictEntry } = {}
	local writers: { [string]: string } = {}
	local removed: { [string]: string } = {}
	local bits: { [string]: { BitTouch } } = {}

	local function note(target: string, path: string, field: string, earlier: string, later: string, detail: string)
		table.insert(conflicts, {
			target = target,
			path = path,
			field = field,
			mod_a = earlier,
			mod_b = later,
			detail = detail,
		})
	end

	for _, doc in ipairs(ordered) do
		if doc.enabled == false then
			continue
		end
		local mod = if type(doc.mod) == "string" then doc.mod else ""
		local target = if type(doc.target) == "string" then doc.target else ""
		local ops = doc.ops
		if mod == "" or target == "" or type(ops) ~= "table" then
			continue
		end
		for _, raw in ipairs(ops) do
			local row = raw :: any
			local op = read_string(row, "op") or ""
			local path = read_string(row, "path") or ""
			local removed_key = target .. "\0" .. path
			local prior = removed[removed_key]
			if prior ~= nil and prior ~= mod then
				if op == "remove_node" then
					note(target, path, "#node", prior, mod, "remove_node")
				end
				continue
			end
			if op == "set_attr" then
				local attr = read_string(row, "attr") or ""
				local field = "@" .. attr
				local key = removed_key .. "\0" .. field
				local earlier = writers[key]
				if earlier ~= nil and earlier ~= mod then
					note(target, path, field, earlier, mod, "set_attr")
				end
				writers[key] = mod
			elseif op == "set_text" then
				local field = "#text"
				local key = removed_key .. "\0" .. field
				local earlier = writers[key]
				if earlier ~= nil and earlier ~= mod then
					note(target, path, field, earlier, mod, "set_text")
				end
				writers[key] = mod
			elseif op == "remove_node" then
				local field = "#node"
				local key = removed_key .. "\0" .. field
				local earlier = writers[key]
				if earlier ~= nil and earlier ~= mod then
					note(target, path, field, earlier, mod, "remove_node")
				end
				writers[key] = mod
				removed[removed_key] = mod
			elseif op == "bitset_set" or op == "bitset_clear" then
				local mask_raw = row.mask
				local parsed: string? = nil
				if type(mask_raw) == "string" or type(mask_raw) == "number" then
					parsed = mask_to_hex16(mask_raw)
				end
				if parsed ~= nil then
					local attr = read_string(row, "attr")
					local field = if attr ~= nil and attr ~= "" then "@" .. attr else "#text"
					local key = removed_key .. "\0" .. field
					local setting = op == "bitset_set"
					local touches = bits[key]
					if touches == nil then
						touches = {}
						bits[key] = touches
					end
					for _, touch in ipairs(touches) do
						if touch.mod ~= mod then
							local overlap = if setting then hex_and(parsed, touch.clears) else hex_and(parsed, touch.sets)
							if overlap then
								note(target, path, field, touch.mod, mod, "bitset overlap")
							end
						end
					end
					local found: BitTouch? = nil
					for _, touch in ipairs(touches) do
						if touch.mod == mod then
							found = touch
							break
						end
					end
					if found == nil then
						table.insert(touches, {
							mod = mod,
							sets = if setting then parsed else string.rep("0", 16),
							clears = if setting then string.rep("0", 16) else parsed,
						})
					elseif setting then
						found.sets = hex_or(found.sets, parsed)
					else
						found.clears = hex_or(found.clears, parsed)
					end
				end
			end
		end
	end
	return conflicts
end

return xml_patch
