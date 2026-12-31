--!strict
-- VISE in-game AnimGraph visualizer (`scripts/lib/anim_visualizer.luau`)
--
-- Live HUD for an `anim_graph.luau` state machine and for mounted `.mrf`
-- MoVE networks (`vise.anim.graph`): node graph, blackboard, clip timeline,
-- pose overrides, and a rolling transition trace. Drawing uses the overlay
-- HUD (`draw_rect_gradient`, `draw_text_px`, `measure_text_px`, clip rects)
-- and falls back to solid rects and `draw_text` when those pixels are absent.
--
-- Call `:step(dt)` from `vise.on_tick` and `:draw()` from `vise.ui.on_hud`,
-- or `:mount()` once during script init. `:snapshot()` is JSON-serializable.
-- `:publish()` stores it, emits `anim_visualizer:snapshot`, and updates
-- `AnimVisualizer.latest` plus `on_snapshot`.

local AnimGraph = require("anim_graph")

local AnimVisualizer = {}

AnimVisualizer.EVENT = "anim_visualizer:snapshot"
AnimVisualizer.STORAGE_KEY = "anim_visualizer.snapshot"
AnimVisualizer.EXPORT_NAME = "anim_visualizer.snapshot"
AnimVisualizer.latest = nil :: any
AnimVisualizer.on_snapshot = nil :: ((any) -> ())?

AnimVisualizer.hooks = {
	ui = nil :: any,
	input = nil :: any,
	anim = nil :: any,
	events = nil :: any,
	storage = nil :: any,
	exports = nil :: any,
}

local NODE_W = 156
local NODE_H = 58
local GAP_X = 72
local GAP_Y = 26
local PAD = 16
local SPARK = 28
local LOG_MAX = 24
local FADE_SEC = 1.15
local MAX_NODES = 48
local MAX_EDGES = 96
local SCRUB = 0.05

local Vis = {}
Vis.__index = Vis

local function finite(v: any): boolean
	return type(v) == "number" and v == v and v ~= math.huge and v ~= -math.huge
end

local function clamp(v: number, lo: number, hi: number): number
	if v < lo then
		return lo
	end
	if v > hi then
		return hi
	end
	return v
end

local function api(name: string): any
	local hooked = (AnimVisualizer.hooks :: any)[name]
	if hooked ~= nil then
		return hooked
	end
	if type(vise) == "table" then
		return (vise :: any)[name]
	end
	return nil
end

local function call(fn: any, ...: any): (boolean, any, any)
	if type(fn) ~= "function" then
		return false, nil, nil
	end
	local packed = table.pack(pcall(fn, ...))
	if packed[1] ~= true then
		return false, packed[2], nil
	end
	return true, packed[2], packed[3]
end

local function stamp(t: number): string
	local sec = math.floor(t)
	if sec < 0 then
		sec = 0
	end
	local ms = math.floor((t - sec) * 1000 + 0.5)
	if ms >= 1000 then
		ms = 999
	end
	return string.format("%d.%03d", sec, ms)
end

local function fmt_num(v: number): string
	return string.format("%.2f", v)
end

local function fmt_value(v: any): string
	if type(v) == "boolean" then
		return if v then "true" else "false"
	end
	if type(v) == "number" then
		return fmt_num(v)
	end
	if v == nil then
		return "-"
	end
	return tostring(v)
end

local function short_name(text: string, max_chars: number): string
	if #text <= max_chars then
		return text
	end
	if max_chars <= 2 then
		return string.sub(text, 1, max_chars)
	end
	return string.sub(text, 1, max_chars - 2) .. ".."
end

local function sort_strings(list: { string })
	table.sort(list)
end

local function copy_conds(raw: any): { any }
	local out = {}
	if type(raw) ~= "table" then
		return out
	end
	if type(raw.param) == "string" then
		table.insert(out, {
			param = raw.param,
			op = if type(raw.op) == "string" then raw.op else "",
			value = raw.value,
		})
		return out
	end
	for _, item in ipairs(raw) do
		if type(item) == "table" and type(item.param) == "string" then
			table.insert(out, {
				param = item.param,
				op = if type(item.op) == "string" then item.op else "",
				value = item.value,
			})
		end
	end
	return out
end

local function cond_text(cond: any): string
	local op = cond.op
	if type(op) ~= "string" or op == "" then
		return cond.param
	end
	return cond.param .. " " .. op .. " " .. fmt_value(cond.value)
end

local function edge_label(edge: any, graph: any): string
	local parts = {}
	if type(edge.trigger) == "string" and #edge.trigger > 0 then
		table.insert(parts, "evt:" .. edge.trigger)
	end
	for _, cond in ipairs(edge.conds) do
		local kind = nil
		if graph ~= nil and type(graph._params) == "table" then
			local param = graph._params[cond.param]
			if type(param) == "table" then
				kind = param.kind
			end
		end
		if kind == "trigger" then
			table.insert(parts, "evt:" .. cond.param)
		else
			table.insert(parts, cond_text(cond))
		end
	end
	if edge.predicate == true then
		table.insert(parts, "guard")
	end
	if edge.exit_time ~= nil then
		table.insert(parts, string.format("exit %.2f", edge.exit_time))
	end
	if #parts == 0 then
		return ""
	end
	return "[" .. table.concat(parts, ", ") .. "]"
end

local function trace_tag(edge: any, graph: any): string
	if type(edge.trigger) == "string" and #edge.trigger > 0 then
		return "[evt:" .. edge.trigger .. "]"
	end
	if graph ~= nil and type(graph._params) == "table" then
		for _, cond in ipairs(edge.conds) do
			local param = graph._params[cond.param]
			if type(param) == "table" and param.kind == "trigger" then
				return "[evt:" .. cond.param .. "]"
			end
		end
	end
	return edge_label(edge, graph)
end

local function base_layer(graph: any): any
	local layers = graph._layers
	if type(layers) ~= "table" then
		return nil
	end
	for _, layer in ipairs(layers) do
		if type(layer) == "table" and layer.name == "base" then
			return layer
		end
	end
	for _, layer in ipairs(layers) do
		if type(layer) == "table" then
			return layer
		end
	end
	return nil
end

local function edges_from_layer(layer: any): { any }
	local edges = {}
	local list = layer.transitions
	if type(list) ~= "table" then
		return edges
	end
	for index, trans in ipairs(list) do
		if type(trans) == "table" and type(trans.to) == "string" and #edges < MAX_EDGES then
			local conds = {}
			if type(trans.conds) == "table" then
				for _, cond in ipairs(trans.conds) do
					if type(cond) == "table" and type(cond.param) == "string" then
						table.insert(conds, {
							param = cond.param,
							op = if type(cond.op) == "string" then cond.op else "",
							value = cond.value,
						})
					end
				end
			end
			table.insert(edges, {
				from = if type(trans.from) == "string" then trans.from else "",
				to = trans.to,
				wild = trans.wild == true or trans.from == "*",
				priority = if finite(trans.priority) then trans.priority else 0,
				index = index,
				trigger = if type(trans.trigger) == "string" then trans.trigger else nil,
				conds = conds,
				predicate = trans.when_fn ~= nil,
				exit_time = if trans.has_exit_time == true and finite(trans.exit_time) then trans.exit_time else nil,
				broken = trans.broken == true,
			})
		end
	end
	return edges
end

local function edges_from_def(def: any): { any }
	local edges = {}
	local list = def.transitions
	if type(list) ~= "table" then
		return edges
	end
	for index, trans in ipairs(list) do
		if type(trans) == "table" and type(trans.from) == "string" and type(trans.to) == "string" and #edges < MAX_EDGES then
			local when_fn = type(trans.when) == "function"
			table.insert(edges, {
				from = trans.from,
				to = trans.to,
				wild = trans.from == "*",
				priority = if finite(trans.priority) then trans.priority else 0,
				index = index,
				trigger = if type(trans.trigger) == "string" then trans.trigger else nil,
				conds = if when_fn then {} else copy_conds(trans.when),
				predicate = when_fn,
				exit_time = if trans.has_exit_time == true or trans.exit_time ~= nil
					then (if finite(trans.exit_time) then trans.exit_time else 1)
					else nil,
				broken = false,
			})
		end
	end
	return edges
end

local function state_names_of(layer_or_def: any, from_graph: boolean): { string }
	local names = {}
	local states = if from_graph then layer_or_def.states else layer_or_def.states
	if type(states) ~= "table" then
		return names
	end
	for name, _ in pairs(states) do
		if type(name) == "string" and #name > 0 then
			table.insert(names, name)
			if #names >= MAX_NODES then
				break
			end
		end
	end
	sort_strings(names)
	return names
end

local function layout_machine(names: { string }, edges: { any }, entry: string): any
	local known: { [string]: boolean } = {}
	for _, name in ipairs(names) do
		known[name] = true
	end
	if known[entry] ~= true then
		entry = names[1] or ""
	end
	local depth: { [string]: number } = {}
	if entry ~= "" then
		depth[entry] = 0
		local queue = { entry }
		local head = 1
		while head <= #queue do
			local name = queue[head]
			head += 1
			local d = depth[name] :: number
			for _, edge in ipairs(edges) do
				if edge.wild ~= true and edge.from == name and known[edge.to] == true and depth[edge.to] == nil then
					depth[edge.to] = d + 1
					table.insert(queue, edge.to)
				end
			end
		end
	end
	local max_d = 0
	for _, d in pairs(depth) do
		if d > max_d then
			max_d = d
		end
	end
	local rest = max_d + 1
	for _, name in ipairs(names) do
		if depth[name] == nil then
			depth[name] = rest
		end
	end
	local columns: { [number]: { string } } = {}
	local max_col = 0
	for _, name in ipairs(names) do
		local d = depth[name] :: number
		local col = columns[d]
		if col == nil then
			col = {}
			columns[d] = col
		end
		table.insert(col, name)
		if d > max_col then
			max_col = d
		end
	end
	local max_rows = 1
	for d = 0, max_col do
		local col = columns[d]
		if col ~= nil then
			sort_strings(col)
			if d == depth[entry] then
				for i, name in ipairs(col) do
					if name == entry then
						table.remove(col, i)
						table.insert(col, 1, entry)
						break
					end
				end
			end
			if #col > max_rows then
				max_rows = #col
			end
		end
	end
	local nodes = {}
	local by_name: { [string]: any } = {}
	for d = 0, max_col do
		local col = columns[d]
		if col ~= nil then
			for row, name in ipairs(col) do
				local node = {
					name = name,
					x = PAD + d * (NODE_W + GAP_X),
					y = PAD + (row - 1) * (NODE_H + GAP_Y),
					w = NODE_W,
					h = NODE_H,
					column = d,
					row = row - 1,
				}
				table.insert(nodes, node)
				by_name[name] = node
			end
		end
	end
	local width = PAD * 2 + (max_col + 1) * NODE_W + max_col * GAP_X
	local height = PAD * 2 + max_rows * NODE_H + (max_rows - 1) * GAP_Y
	if #nodes == 0 then
		width = PAD * 2 + NODE_W
		height = PAD * 2 + NODE_H
	end
	local bus = height + 8
	local drawn = {}
	for _, edge in ipairs(edges) do
		local a = by_name[edge.from]
		local b = by_name[edge.to]
		if edge.wild == true then
			a = nil
		end
		if b ~= nil then
			local points = {}
			if a == nil then
				points = { PAD * 0.5, b.y + b.h * 0.5, b.x, b.y + b.h * 0.5 }
			elseif a == b then
				local x = a.x + a.w
				local y = a.y + 12
				points = { x, y, x + 18, y, x + 18, y + 22, x, y + 22 }
			elseif b.x > a.x + 4 then
				local y1 = a.y + a.h * 0.5
				local y2 = b.y + b.h * 0.5
				local x1 = a.x + a.w
				local x2 = b.x
				if math.abs(y1 - y2) < 1 then
					points = { x1, y1, x2, y2 }
				else
					local mid = (x1 + x2) * 0.5
					points = { x1, y1, mid, y1, mid, y2, x2, y2 }
				end
			else
				points = {
					a.x + a.w * 0.5,
					a.y + a.h,
					a.x + a.w * 0.5,
					bus,
					b.x + b.w * 0.5,
					bus,
					b.x + b.w * 0.5,
					b.y + b.h,
				}
			end
			table.insert(drawn, {
				from = edge.from,
				to = edge.to,
				wild = edge.wild == true,
				priority = edge.priority,
				index = edge.index,
				trigger = edge.trigger,
				conds = edge.conds,
				predicate = edge.predicate == true,
				exit_time = edge.exit_time,
				broken = edge.broken == true,
				points = points,
				label = edge_label(edge, nil),
			})
		end
	end
	if bus > height and #drawn > 0 then
		for _, edge in ipairs(drawn) do
			if #edge.points > 4 then
				height = math.max(height, bus + PAD)
				break
			end
		end
	end
	return {
		nodes = nodes,
		edges = drawn,
		width = width,
		height = height,
		entry = entry,
	}
end

local function blend_weight(ease: any, elapsed: number, blend_in: number): number
	if ease == "linear" or blend_in <= 0 then
		return 1
	end
	local t = elapsed / blend_in
	if t <= 0 then
		return 0
	end
	if t >= 1 then
		return 1
	end
	if ease == "ease_in" then
		return t * t
	end
	if ease == "ease_out" then
		local inv = 1 - t
		return 1 - inv * inv
	end
	return t * t * (3 - 2 * t)
end

local function num_ok(op: string, left: number, right: number): boolean
	if op == "==" then
		return left == right
	end
	if op == "~=" or op == "!=" then
		return left ~= right
	end
	if op == ">" then
		return left > right
	end
	if op == ">=" then
		return left >= right
	end
	if op == "<" then
		return left < right
	end
	if op == "<=" then
		return left <= right
	end
	return false
end

local function param_rec(graph: any, key: string): any
	if graph == nil or type(graph._params) ~= "table" then
		return nil
	end
	return graph._params[key]
end

local function cond_passes(graph: any, cond: any): boolean
	local param = param_rec(graph, cond.param)
	if type(param) ~= "table" then
		return false
	end
	local op = if type(cond.op) == "string" then cond.op else ""
	if param.kind == "trigger" then
		local latched = param.trigger_value == true
		if op == "not" or op == "~=" or op == "!=" then
			return not latched
		end
		if type(cond.value) == "boolean" then
			return latched == cond.value
		end
		return latched
	end
	if param.kind == "boolean" then
		if op == "" then
			return param.bool_value == true
		end
		if type(cond.value) ~= "boolean" then
			return false
		end
		if op == "==" then
			return param.bool_value == cond.value
		end
		if op == "~=" or op == "!=" then
			return param.bool_value ~= cond.value
		end
		return false
	end
	if param.kind ~= "number" or not finite(param.number_value) then
		return false
	end
	if op == "" then
		return param.number_value > 0
	end
	if not finite(cond.value) then
		return false
	end
	return num_ok(op, param.number_value, cond.value)
end

local function edge_available(graph: any, edge: any, state_name: string?, phase: number): boolean
	if edge.broken == true or state_name == nil or edge.to == state_name then
		return false
	end
	if edge.wild ~= true and edge.from ~= state_name then
		return false
	end
	if edge.exit_time ~= nil and phase < edge.exit_time then
		return false
	end
	if type(edge.trigger) == "string" and #edge.trigger > 0 then
		local param = param_rec(graph, edge.trigger)
		if type(param) ~= "table" or param.trigger_value ~= true then
			return false
		end
	end
	if edge.predicate == true and #edge.conds == 0 and (edge.trigger == nil or edge.trigger == "") then
		return false
	end
	for _, cond in ipairs(edge.conds) do
		if not cond_passes(graph, cond) then
			return false
		end
	end
	return true
end

local function quat_euler(rot: any): (number?, number?, number?)
	if type(rot) ~= "table" then
		return nil, nil, nil
	end
	local x = if finite(rot.x) then rot.x else 0
	local y = if finite(rot.y) then rot.y else 0
	local z = if finite(rot.z) then rot.z else 0
	local w = if finite(rot.w) then rot.w else 1
	local sinr = 2 * (w * x + y * z)
	local cosr = 1 - 2 * (x * x + y * y)
	local roll = math.atan2(sinr, cosr)
	local sinp = 2 * (w * y - z * x)
	local pitch = if math.abs(sinp) >= 1 then (if sinp > 0 then math.pi * 0.5 else -math.pi * 0.5) else math.asin(sinp)
	local siny = 2 * (w * z + x * y)
	local cosy = 1 - 2 * (y * y + z * z)
	local yaw = math.atan2(siny, cosy)
	return math.deg(roll), math.deg(pitch), math.deg(yaw)
end

local function json_escape(text: string): string
	return (string.gsub(text, '["\\\n\r\t]', function(ch: string): string
		if ch == '"' or ch == "\\" then
			return "\\" .. ch
		end
		if ch == "\n" then
			return "\\n"
		end
		if ch == "\r" then
			return "\\r"
		end
		return "\\t"
	end))
end

local function is_array(tbl: { [any]: any }): number?
	local n = 0
	local max_i = 0
	for k, _ in pairs(tbl) do
		if type(k) ~= "number" or k < 1 or k % 1 ~= 0 then
			return nil
		end
		n += 1
		if k > max_i then
			max_i = k
		end
	end
	if n == 0 or max_i ~= n then
		return nil
	end
	return n
end

local function encode_json(value: any, depth: number, seen: { [any]: boolean }): string
	if depth > 12 then
		return "null"
	end
	local t = type(value)
	if value == nil or t == "function" or t == "thread" or t == "userdata" then
		return "null"
	end
	if t == "boolean" then
		return if value then "true" else "false"
	end
	if t == "number" then
		if not finite(value) then
			return "0"
		end
		if value % 1 == 0 and math.abs(value) < 1e15 then
			return string.format("%.0f", value)
		end
		return string.format("%.6g", value)
	end
	if t == "string" then
		return '"' .. json_escape(value) .. '"'
	end
	if t ~= "table" then
		return "null"
	end
	if seen[value] then
		return "null"
	end
	seen[value] = true
	local n = is_array(value)
	if n ~= nil then
		local parts = table.create(n)
		for i = 1, n do
			parts[i] = encode_json(value[i], depth + 1, seen)
		end
		seen[value] = nil
		return "[" .. table.concat(parts, ",") .. "]"
	end
	local keys = {}
	for k, _ in pairs(value) do
		if type(k) == "string" then
			table.insert(keys, k)
		end
	end
	sort_strings(keys)
	local parts = table.create(#keys)
	for i, k in ipairs(keys) do
		parts[i] = '"' .. json_escape(k) .. '":' .. encode_json(value[k], depth + 1, seen)
	end
	seen[value] = nil
	return "{" .. table.concat(parts, ",") .. "}"
end

local function default_binds(): { [string]: string }
	return {
		toggle_visible = "F4",
		toggle_interactive = "F5",
		up = "UP",
		down = "DOWN",
		left = "LEFT",
		right = "RIGHT",
		activate = "ENTER",
		reset_pose = "R",
		mute = "M",
		solo = "N",
		panel = "TAB",
		pad_up = "DPAD_UP",
		pad_down = "DPAD_DOWN",
		pad_left = "DPAD_LEFT",
		pad_right = "DPAD_RIGHT",
		pad_activate = "A",
		pad_reset = "B",
		pad_mute = "X",
		pad_solo = "Y",
		pad_panel = "RB",
	}
end

local function key_down(name: string): boolean
	local input = api("input")
	if type(input) ~= "table" or type(name) ~= "string" or #name == 0 then
		return false
	end
	local ok, down = call(input.is_down, name)
	return ok and down == true
end

local function pad_down(name: string): boolean
	local input = api("input")
	if type(input) ~= "table" or type(name) ~= "string" or #name == 0 then
		return false
	end
	local ok, down = call(input.pad_is_down, name)
	return ok and down == true
end

local function pad_axis(name: string): number
	local input = api("input")
	if type(input) ~= "table" then
		return 0
	end
	local ok, value = call(input.pad_axis, name)
	if ok and finite(value) then
		return value
	end
	return 0
end

function Vis:_push_log(text: string)
	local row = { t = self._now, text = text }
	table.insert(self._log, row)
	if #self._log > LOG_MAX then
		table.remove(self._log, 1)
	end
end

function Vis:_note_signal(watch: any, value: any)
	local prev = watch.last
	if prev ~= nil and prev ~= value then
		self:_push_log(watch.name .. " " .. fmt_value(prev) .. " -> " .. fmt_value(value))
	end
	watch.last = value
	if (watch.kind == "float" or watch.kind == "int") and finite(value) then
		local ring = watch.ring
		ring[watch.head] = value
		watch.head = if watch.head >= SPARK then 1 else watch.head + 1
		if watch.count < SPARK then
			watch.count += 1
		end
	end
end

function Vis:_read_graph_value(kind: string, name: string): any
	local graph = self._graph
	if graph == nil then
		return nil
	end
	local param = param_rec(graph, name)
	if type(param) == "table" then
		if param.kind == "number" then
			return param.number_value
		end
		if param.kind == "boolean" then
			return param.bool_value
		end
		if param.kind == "trigger" then
			return param.trigger_value == true
		end
	end
	if kind == "bool" and type(graph.get_bool) == "function" then
		return graph:get_bool(name)
	end
	if (kind == "float" or kind == "int") and type(graph.get_float) == "function" then
		return graph:get_float(name)
	end
	if type(graph.get_param) == "function" then
		return graph:get_param(name)
	end
	return nil
end

function Vis:_read_mrf_value(kind: string, name: string): any
	local anim = api("anim")
	local graph = if type(anim) == "table" then anim.graph else nil
	local ped = self._ped
	if type(graph) ~= "table" or ped == nil then
		return nil
	end
	if kind == "bool" then
		local ok, value = call(graph.get_bool, ped, name)
		return if ok then value == true else nil
	end
	if kind == "float" then
		local ok, value = call(graph.get_float, ped, name)
		return if ok and finite(value) then value else nil
	end
	if kind == "int" then
		local ok, value = call(graph.get_int, ped, name)
		return if ok and finite(value) then value else nil
	end
	if kind == "hash" then
		local ok, value = call(graph.get_hash, ped, name)
		if ok and finite(value) then
			return string.format("0x%08X", value % 4294967296)
		end
		return nil
	end
	return nil
end

function Vis:_bind_graph_params()
	local graph = self._graph
	local next_watches: { [string]: any } = {}
	for name, watch in pairs(self._watches) do
		if watch.source ~= "graph" then
			next_watches[name] = watch
		end
	end
	self._watches = next_watches
	if graph == nil or type(graph._params) ~= "table" then
		return
	end
	for name, param in pairs(graph._params) do
		if type(name) == "string" and type(param) == "table" then
			local kind = if param.kind == "number" then "float" elseif param.kind == "boolean" then "bool" else "trigger"
			self._watches[name] = {
				name = name,
				kind = kind,
				source = "graph",
				last = nil,
				ring = table.create(SPARK, 0),
				head = 1,
				count = 0,
			}
		end
	end
end

function Vis:_capture_topology()
	local graph = self._graph
	local layer = if graph ~= nil then base_layer(graph) else nil
	if layer == nil then
		self._layout = layout_machine({}, {}, "")
		self._edges = {}
		self._state_defs = {}
		return
	end
	local names = state_names_of(layer, true)
	local edges = edges_from_layer(layer)
	local entry = if type(layer.default_state) == "string" then layer.default_state else (names[1] or "")
	self._layout = layout_machine(names, edges, entry)
	self._edges = edges
	local defs: { [string]: any } = {}
	if type(layer.states) == "table" then
		for name, rec in pairs(layer.states) do
			if type(name) == "string" and type(rec) == "table" then
				defs[name] = rec
			end
		end
	end
	self._state_defs = defs
	self._layer = layer
end

function Vis:_focus_items(): { any }
	local items = {}
	local layout = self._layout
	if layout ~= nil then
		for _, node in ipairs(layout.nodes) do
			table.insert(items, { panel = "node", id = node.name })
		end
	end
	local names = {}
	for name, _ in pairs(self._watches) do
		table.insert(names, name)
	end
	sort_strings(names)
	for _, name in ipairs(names) do
		table.insert(items, { panel = "signal", id = name })
	end
	for _, pose in ipairs(self._poses) do
		table.insert(items, { panel = "pose", id = pose.bone })
	end
	return items
end

function Vis:_selection_item(): any
	local items = self:_focus_items()
	self._items = items
	if #items == 0 then
		self._index = 1
		return nil
	end
	if self._keep_id ~= nil then
		for i, item in ipairs(items) do
			if item.panel == self._keep_panel and item.id == self._keep_id then
				self._index = i
				break
			end
		end
	end
	if self._index < 1 then
		self._index = 1
	end
	if self._index > #items then
		self._index = #items
	end
	local item = items[self._index]
	self._keep_panel = item.panel
	self._keep_id = item.id
	return item
end

function Vis:selection(): any
	local item = self:_selection_item()
	if item == nil then
		return nil
	end
	return { panel = item.panel, id = item.id, index = self._index }
end

function Vis:_active_state_name(): string?
	local graph = self._graph
	if graph == nil or type(graph.current_state) ~= "function" then
		return nil
	end
	local ok, name = call(graph.current_state, graph)
	if ok and type(name) == "string" then
		return name
	end
	return nil
end

function Vis:_phase(): number
	local graph = self._graph
	if graph == nil or type(graph.phase) ~= "function" then
		return 0
	end
	local ok, phase = call(graph.phase, graph)
	if ok and finite(phase) then
		return clamp(phase, 0, 1)
	end
	return 0
end

function Vis:_elapsed(): number
	local graph = self._graph
	if graph == nil or type(graph.state_time) ~= "function" then
		return 0
	end
	local ok, elapsed = call(graph.state_time, graph)
	if ok and finite(elapsed) then
		return elapsed
	end
	return 0
end

function Vis:_find_edge(from_name: string, to_name: string): any
	local best = nil
	for _, edge in ipairs(self._edges) do
		if edge.to == to_name and (edge.from == from_name or edge.wild == true) then
			if best == nil or edge.priority > best.priority or (edge.priority == best.priority and edge.wild ~= true and best.wild == true) then
				best = edge
			end
		end
	end
	return best
end

function Vis:_observe_state()
	local name = self:_active_state_name()
	local prev = self._last_state
	if prev == nil then
		self._last_state = name
		self._entered_at = self._now
		return
	end
	if name == prev then
		return
	end
	local ms = math.floor((self._now - self._entered_at) * 1000 + 0.5)
	if ms < 0 then
		ms = 0
	end
	local label = ""
	if self._forced ~= nil and self._forced == name then
		label = "[jump]"
	elseif type(prev) == "string" and type(name) == "string" then
		local edge = self:_find_edge(prev, name)
		if edge ~= nil then
			label = trace_tag(edge, self._graph)
		end
	end
	local from_name = if type(prev) == "string" then prev else "-"
	local to_name = if type(name) == "string" then name else "-"
	local gap = if label ~= "" then " " else ""
	self:_push_log(string.format("%s -> %s%s%s %dms", from_name, to_name, gap, label, ms))
	self._last_edge = { from = from_name, to = to_name, age = 0 }
	self._last_state = name
	self._entered_at = self._now
	self._forced = nil
end

function Vis:_sample_signals()
	for _, watch in pairs(self._watches) do
		local value = if watch.source == "mrf"
			then self:_read_mrf_value(watch.kind, watch.name)
			else self:_read_graph_value(watch.kind, watch.name)
		if value ~= nil then
			self:_note_signal(watch, value)
		end
	end
end

function Vis:_refresh_mrf()
	if self._now - self._mrf_at < 0.5 then
		return
	end
	self._mrf_at = self._now
	local anim = api("anim")
	local graph = if type(anim) == "table" then anim.graph else nil
	local listed = {}
	if type(graph) == "table" and type(graph.list) == "function" then
		local ok, assets = call(graph.list)
		if ok and type(assets) == "table" then
			for _, asset in ipairs(assets) do
				if type(asset) == "table" and #listed < 8 then
					table.insert(listed, {
						name = if type(asset.name) == "string" then asset.name else "",
						version = if finite(asset.version) then asset.version else 0,
						state_count = if finite(asset.state_count) then asset.state_count else 0,
						signal_count = if finite(asset.signal_count) then asset.signal_count else 0,
					})
				end
			end
		end
	end
	self._mrf = listed
end

function Vis:_collect_poses(state_name: string?): { any }
	local poses = {}
	local rec = if state_name ~= nil then self._state_defs[state_name] else nil
	local overrides = if type(rec) == "table" then rec.pose_overrides else nil
	if type(overrides) ~= "table" then
		self._poses = poses
		return poses
	end
	local bones = {}
	for bone, _ in pairs(overrides) do
		table.insert(bones, tostring(bone))
	end
	sort_strings(bones)
	local solo = self._solo
	for _, bone in ipairs(bones) do
		local src = overrides[bone]
		if src == nil then
			local as_num = tonumber(bone)
			if as_num ~= nil then
				src = overrides[as_num]
			end
		end
		if type(src) == "table" then
			local authored = if finite(src.weight) then src.weight else 1
			local local_w = self._weights[bone]
			local weight = if finite(local_w) then local_w else authored
			local muted = self._muted[bone] == true
			if solo ~= nil and solo ~= bone then
				weight = 0
			end
			if muted then
				weight = 0
			end
			local rx, ry, rz = quat_euler(src.rot)
			table.insert(poses, {
				bone = bone,
				weight = weight,
				authored = authored,
				muted = muted,
				solo = solo == bone,
				rot = src.rot,
				pos = src.pos,
				scale = src.scale,
				additive = src.additive == true,
				euler = if rx ~= nil then { x = rx, y = ry, z = rz } else nil,
			})
		end
	end
	self._poses = poses
	return poses
end

function Vis:_apply_pose()
	local ped = self._ped
	local anim = api("anim")
	local pose = if type(anim) == "table" then anim.pose else nil
	if ped == nil or type(pose) ~= "table" or self._pose_custom ~= true then
		return
	end
	for _, item in ipairs(self._poses) do
		local opts: any = {
			weight = clamp(item.weight, 0, 1),
			additive = item.additive == true,
		}
		if type(item.rot) == "table" then
			opts.rot = item.rot
		end
		if type(item.pos) == "table" then
			opts.pos = item.pos
		end
		if item.scale ~= nil then
			opts.scale = item.scale
		end
		if type(pose.set) == "function" then
			call(pose.set, ped, item.bone, opts)
		end
	end
end

function Vis:_write_signal(watch: any, value: any): boolean
	if watch.source == "mrf" then
		local anim = api("anim")
		local graph = if type(anim) == "table" then anim.graph else nil
		local ped = self._ped
		if type(graph) ~= "table" or ped == nil then
			return false
		end
		local ok = false
		if watch.kind == "bool" and type(value) == "boolean" then
			ok = call(graph.set_bool, ped, watch.name, value)
		elseif watch.kind == "float" and finite(value) then
			ok = call(graph.set_float, ped, watch.name, value)
		elseif watch.kind == "int" and finite(value) then
			ok = call(graph.set_int, ped, watch.name, value)
		elseif watch.kind == "hash" and (type(value) == "string" or finite(value)) then
			ok = call(graph.set_hash, ped, watch.name, value)
		else
			return false
		end
		if ok then
			self:_note_signal(watch, value)
		end
		return ok
	end
	local graph = self._graph
	if graph == nil then
		return false
	end
	local wrote = false
	if watch.kind == "bool" and type(value) == "boolean" and type(graph.set_bool) == "function" then
		wrote = graph:set_bool(watch.name, value) == true
	elseif watch.kind == "float" and finite(value) and type(graph.set_float) == "function" then
		wrote = graph:set_float(watch.name, value) == true
	elseif watch.kind == "int" and finite(value) and type(graph.set_float) == "function" then
		wrote = graph:set_float(watch.name, value) == true
	elseif watch.kind == "trigger" and value == true and type(graph.trigger) == "function" then
		wrote = graph:trigger(watch.name) == true
		if wrote then
			self:_push_log("fire " .. watch.name)
		end
	elseif type(graph.set_param) == "function" and (type(value) == "boolean" or finite(value)) then
		wrote = graph:set_param(watch.name, value) == true
	end
	if wrote and watch.kind ~= "trigger" then
		self:_note_signal(watch, value)
	elseif wrote then
		watch.last = true
	end
	return wrote
end

function Vis:set_signal(name: string, value: any): boolean
	if self._dead or type(name) ~= "string" then
		return false
	end
	local watch = self._watches[name]
	if watch == nil then
		return false
	end
	return self:_write_signal(watch, value)
end

function Vis:get_signal(name: string): any
	local watch = self._watches[name]
	if watch == nil then
		return nil
	end
	if watch.source == "mrf" then
		local live = self:_read_mrf_value(watch.kind, watch.name)
		return if live ~= nil then live else watch.last
	end
	local live = self:_read_graph_value(watch.kind, watch.name)
	return if live ~= nil then live else watch.last
end

function Vis:fire(name: string): boolean
	return self:set_signal(name, true)
end

function Vis:jump(name: string): boolean
	local graph = self._graph
	if self._dead or graph == nil or type(name) ~= "string" or type(graph.force_state) ~= "function" then
		return false
	end
	local ok = graph:force_state(name) == true
	if ok then
		self._forced = name
		self:_observe_state()
	end
	return ok
end

function Vis:set_pose_weight(bone: string, weight: number): boolean
	if self._dead or type(bone) ~= "string" or not finite(weight) then
		return false
	end
	self._weights[bone] = clamp(weight, 0, 1)
	self._pose_custom = true
	self:_collect_poses(self:_active_state_name())
	self:_apply_pose()
	return true
end

function Vis:mute(bone: string, on: boolean?): boolean
	if type(bone) ~= "string" then
		return false
	end
	local next_on = if type(on) == "boolean" then on else self._muted[bone] ~= true
	self._muted[bone] = if next_on then true else nil
	self._pose_custom = true
	self:_collect_poses(self:_active_state_name())
	self:_apply_pose()
	return true
end

function Vis:solo(bone: string, on: boolean?): boolean
	if type(bone) ~= "string" then
		return false
	end
	local enable = if type(on) == "boolean" then on else self._solo ~= bone
	self._solo = if enable then bone else nil
	self._pose_custom = true
	self:_collect_poses(self:_active_state_name())
	self:_apply_pose()
	return true
end

function Vis:reset_pose(): boolean
	if self._dead then
		return false
	end
	self._weights = {}
	self._muted = {}
	self._solo = nil
	self._pose_custom = false
	local ped = self._ped
	local anim = api("anim")
	local pose = if type(anim) == "table" then anim.pose else nil
	if ped ~= nil and type(pose) == "table" and type(pose.clear) == "function" then
		call(pose.clear, ped)
	end
	local poses = self:_collect_poses(self:_active_state_name())
	if ped ~= nil and type(pose) == "table" and type(pose.set) == "function" then
		for _, item in ipairs(poses) do
			local opts: any = { weight = item.authored, additive = item.additive }
			if type(item.rot) == "table" then
				opts.rot = item.rot
			end
			if type(item.pos) == "table" then
				opts.pos = item.pos
			end
			if item.scale ~= nil then
				opts.scale = item.scale
			end
			call(pose.set, ped, item.bone, opts)
		end
	end
	self:_push_log("reset pose")
	return true
end

function Vis:_nudge(item: any, dir: number): boolean
	if item == nil then
		return false
	end
	if item.panel == "signal" then
		local watch = self._watches[item.id]
		if watch == nil then
			return false
		end
		local scale = if key_down("SHIFT") or key_down("LSHIFT") then 5 else 1
		if watch.kind == "float" then
			local cur = self:get_signal(watch.name)
			local base = if finite(cur) then cur else 0
			return self:set_signal(watch.name, base + dir * SCRUB * scale)
		end
		if watch.kind == "int" then
			local cur = self:get_signal(watch.name)
			local base = if finite(cur) then cur else 0
			return self:set_signal(watch.name, base + dir * scale)
		end
		return false
	end
	if item.panel == "pose" then
		local cur = 1
		for _, pose in ipairs(self._poses) do
			if pose.bone == item.id then
				cur = pose.weight
				break
			end
		end
		return self:set_pose_weight(item.id, cur + dir * SCRUB)
	end
	return false
end

function Vis:_activate(item: any): boolean
	if item == nil then
		return false
	end
	if item.panel == "node" then
		return self:jump(item.id)
	end
	if item.panel == "signal" then
		local watch = self._watches[item.id]
		if watch == nil then
			return false
		end
		if watch.kind == "bool" then
			local cur = self:get_signal(watch.name)
			return self:set_signal(watch.name, cur ~= true)
		end
		if watch.kind == "trigger" then
			return self:fire(watch.name)
		end
		return false
	end
	if item.panel == "pose" then
		return self:mute(item.id)
	end
	return false
end

function Vis:command(name: string): boolean
	if self._dead or type(name) ~= "string" then
		return false
	end
	if name == "toggle_visible" then
		self._visible = not self._visible
		return true
	end
	if name == "toggle_interactive" then
		self._interactive = not self._interactive
		self:_push_log(if self._interactive then "interactive on" else "interactive off")
		return true
	end
	if not self._interactive then
		return false
	end
	local item = self:_selection_item()
	if name == "up" then
		if self._index > 1 then
			self._index -= 1
			self._keep_id = nil
			self:_selection_item()
			return true
		end
		return false
	end
	if name == "down" then
		local items = self._items or {}
		if self._index < #items then
			self._index += 1
			self._keep_id = nil
			self:_selection_item()
			return true
		end
		return false
	end
	if name == "panel" then
		local items = self._items or {}
		if item == nil then
			return false
		end
		local panels = { "node", "signal", "pose" }
		local at = 1
		for i, panel in ipairs(panels) do
			if panel == item.panel then
				at = i
				break
			end
		end
		for hop = 1, #panels do
			local panel = panels[(at + hop - 1) % #panels + 1]
			for i, candidate in ipairs(items) do
				if candidate.panel == panel then
					self._index = i
					self._keep_id = nil
					self:_selection_item()
					return true
				end
			end
		end
		return false
	end
	if name == "left" then
		return self:_nudge(item, -1)
	end
	if name == "right" then
		return self:_nudge(item, 1)
	end
	if name == "activate" then
		return self:_activate(item)
	end
	if name == "reset_pose" then
		return self:reset_pose()
	end
	if name == "mute" and item ~= nil and item.panel == "pose" then
		return self:mute(item.id)
	end
	if name == "solo" and item ~= nil and item.panel == "pose" then
		return self:solo(item.id)
	end
	return false
end

function Vis:_edge_down(slot: string, down: boolean): boolean
	local prev = self._held[slot] == true
	self._held[slot] = down
	return down and not prev
end

function Vis:_poll_input()
	local binds = self._binds
	local function edge(action: string, key: string?, pad: string?): boolean
		local down = false
		if key ~= nil and key_down(key) then
			down = true
		end
		if pad ~= nil and pad_down(pad) then
			down = true
		end
		return self:_edge_down(action, down)
	end
	if edge("toggle_visible", binds.toggle_visible, nil) then
		self:command("toggle_visible")
		return
	end
	if edge("toggle_interactive", binds.toggle_interactive, nil) then
		self:command("toggle_interactive")
		return
	end
	if not self._interactive then
		return
	end
	local order = {
		{ "activate", binds.activate, binds.pad_activate },
		{ "reset_pose", binds.reset_pose, binds.pad_reset },
		{ "mute", binds.mute, binds.pad_mute },
		{ "solo", binds.solo, binds.pad_solo },
		{ "panel", binds.panel, binds.pad_panel },
		{ "up", binds.up, binds.pad_up },
		{ "down", binds.down, binds.pad_down },
		{ "left", binds.left, binds.pad_left },
		{ "right", binds.right, binds.pad_right },
	}
	for _, row in ipairs(order) do
		if edge(row[1], row[2], row[3]) then
			self:command(row[1])
			return
		end
	end
	local lx = pad_axis("LX")
	if math.abs(lx) >= 0.55 then
		self:_nudge(self:_selection_item(), if lx > 0 then 1 else -1)
	end
end

function Vis:_tick_player()
	if self._bind_player ~= true or self._ped ~= nil then
		return
	end
	if type(vise) ~= "table" or type(vise.native) ~= "table" or type(vise.native.available) ~= "function" then
		return
	end
	local ok_av, on = call(vise.native.available)
	if not ok_av or on ~= true or type(vise.native.call) ~= "function" then
		return
	end
	local ok, ped = call(vise.native.call, "PLAYER::PLAYER_PED_ID", "->h")
	if ok and type(vise.native.handle_valid) == "function" then
		local valid = false
		local ok_h, flag = call(vise.native.handle_valid, ped)
		valid = ok_h and flag == true
		if valid then
			self:set_ped(ped)
		end
	end
end

function Vis:set_ped(ped: any): boolean
	if self._dead then
		return false
	end
	self._ped = ped
	local graph = self._graph
	if graph == nil then
		return ped ~= nil
	end
	if type(graph.is_running) == "function" and graph:is_running() and type(graph.set_ped) == "function" then
		return graph:set_ped(ped) == true
	end
	if ped ~= nil and type(graph.attach) == "function" then
		return graph:attach(ped) == true
	end
	return false
end

function Vis:set_interactive(on: boolean)
	self._interactive = on == true
end

function Vis:interactive(): boolean
	return self._interactive == true
end

function Vis:set_visible(on: boolean)
	self._visible = on == true
end

function Vis:visible(): boolean
	return self._visible == true
end

function Vis:watch(name: string, kind: string?, source: string?): boolean
	if self._dead or type(name) ~= "string" or #name == 0 then
		return false
	end
	local use_kind = if type(kind) == "string" then kind else "float"
	if use_kind ~= "bool" and use_kind ~= "float" and use_kind ~= "int" and use_kind ~= "hash" and use_kind ~= "trigger" then
		return false
	end
	local prev = self._watches[name]
	self._watches[name] = {
		name = name,
		kind = use_kind,
		source = if source == "mrf" then "mrf" else "graph",
		last = if prev ~= nil then prev.last else nil,
		ring = if prev ~= nil then prev.ring else table.create(SPARK, 0),
		head = if prev ~= nil then prev.head else 1,
		count = if prev ~= nil then prev.count else 0,
	}
	return true
end

function Vis:unwatch(name: string): boolean
	if type(name) ~= "string" or self._watches[name] == nil then
		return false
	end
	self._watches[name] = nil
	return true
end

function Vis:layout(): any
	local layout = self._layout
	if layout == nil then
		return { nodes = {}, edges = {}, width = 0, height = 0, entry = "" }
	end
	local nodes = {}
	for i, node in ipairs(layout.nodes) do
		nodes[i] = {
			name = node.name,
			x = node.x,
			y = node.y,
			w = node.w,
			h = node.h,
			column = node.column,
			row = node.row,
		}
	end
	local edges = {}
	for i, edge in ipairs(layout.edges) do
		local points = {}
		for p, value in ipairs(edge.points) do
			points[p] = value
		end
		edges[i] = {
			from = edge.from,
			to = edge.to,
			wild = edge.wild,
			points = points,
			label = edge.label,
		}
	end
	return {
		nodes = nodes,
		edges = edges,
		width = layout.width,
		height = layout.height,
		entry = layout.entry,
	}
end

function Vis:trace(): { any }
	local out = {}
	for i, row in ipairs(self._log) do
		out[i] = { t = row.t, text = row.text }
	end
	return out
end

function Vis:_clip_info(state_name: string?): any
	local rec = if state_name ~= nil then self._state_defs[state_name] else nil
	local phase = self:_phase()
	local elapsed = self:_elapsed()
	if type(rec) ~= "table" then
		return {
			dict = "",
			name = "",
			rate = 1,
			loop = false,
			upper_body = false,
			secondary = false,
			ease = "linear",
			blend_in = 0,
			blend_out = 0,
			phase = phase,
			elapsed = elapsed,
			blend = 1,
		}
	end
	local ease = if type(rec.ease) == "string" then rec.ease else "linear"
	local blend_in = if finite(rec.blend_in) then rec.blend_in else 0
	return {
		dict = if rec.dict ~= nil then tostring(rec.dict) else "",
		name = if rec.clip ~= nil then tostring(rec.clip) else "",
		rate = if finite(rec.rate) then rec.rate else 1,
		loop = rec.loop == true,
		upper_body = rec.upper_body == true,
		secondary = rec.secondary == true,
		ease = ease,
		blend_in = blend_in,
		blend_out = if finite(rec.blend_out) then rec.blend_out else 0,
		phase = phase,
		elapsed = elapsed,
		blend = blend_weight(ease, elapsed, blend_in),
	}
end

function Vis:snapshot(): any
	local state_name = self:_active_state_name()
	local clip = self:_clip_info(state_name)
	local poses = self:_collect_poses(state_name)
	local phase = clip.phase
	local states = {}
	local layout = self._layout
	if layout ~= nil then
		for _, node in ipairs(layout.nodes) do
			table.insert(states, {
				name = node.name,
				x = node.x,
				y = node.y,
				active = node.name == state_name,
			})
		end
	end
	local transitions = {}
	if layout ~= nil then
		for _, edge in ipairs(layout.edges) do
			local hot = self._last_edge ~= nil and self._last_edge.from == edge.from and self._last_edge.to == edge.to
			table.insert(transitions, {
				from = edge.from,
				to = edge.to,
				available = edge_available(self._graph, edge, state_name, phase),
				hot = hot,
				label = edge_label(edge, self._graph),
			})
		end
	end
	local signals = {}
	local names = {}
	for name, _ in pairs(self._watches) do
		table.insert(names, name)
	end
	sort_strings(names)
	for _, name in ipairs(names) do
		local watch = self._watches[name]
		local value = self:get_signal(name)
		local shown: any = value
		if shown == nil then
			shown = false
			if watch.kind == "float" or watch.kind == "int" then
				shown = 0
			elseif watch.kind == "hash" then
				shown = ""
			end
		end
		table.insert(signals, {
			name = name,
			kind = watch.kind,
			source = watch.source,
			value = shown,
		})
	end
	local pose_out = {}
	for _, item in ipairs(poses) do
		local quat = nil
		if type(item.rot) == "table" then
			quat = {
				x = if finite(item.rot.x) then item.rot.x else 0,
				y = if finite(item.rot.y) then item.rot.y else 0,
				z = if finite(item.rot.z) then item.rot.z else 0,
				w = if finite(item.rot.w) then item.rot.w else 1,
			}
		end
		table.insert(pose_out, {
			bone = item.bone,
			weight = item.weight,
			muted = item.muted == true,
			solo = item.solo == true,
			euler = item.euler,
			quat = quat,
		})
	end
	local log = {}
	for i, row in ipairs(self._log) do
		log[i] = { t = row.t, text = row.text }
	end
	local running = false
	local graph = self._graph
	if graph ~= nil and type(graph.is_running) == "function" then
		running = graph:is_running() == true
	end
	return {
		schema = "vise.anim_visualizer.snapshot.v1",
		name = self._title,
		time = self._now,
		running = running,
		interactive = self._interactive == true,
		visible = self._visible == true,
		active = {
			state = if state_name ~= nil then state_name else "",
			phase = phase,
			elapsed = clip.elapsed,
			blend = clip.blend,
		},
		states = states,
		transitions = transitions,
		signals = signals,
		clip = {
			dict = clip.dict,
			name = clip.name,
			rate = clip.rate,
			loop = clip.loop,
			upper_body = clip.upper_body,
			secondary = clip.secondary,
			ease = clip.ease,
			blend_in = clip.blend_in,
			blend_out = clip.blend_out,
			phase = clip.phase,
			blend = clip.blend,
		},
		pose = pose_out,
		log = log,
		mrf = self._mrf,
		last_transition = if self._last_edge ~= nil
			then {
				from = self._last_edge.from,
				to = self._last_edge.to,
				age = self._last_edge.age,
			}
			else nil,
	}
end

function Vis:snapshot_json(): string
	return encode_json(self:snapshot(), 0, {})
end

function Vis:_export_hook()
	if self._exported then
		return
	end
	local exports = api("exports")
	if type(exports) ~= "table" or type(exports.provide) ~= "function" then
		return
	end
	local ok = pcall(exports.provide, AnimVisualizer.EXPORT_NAME, function()
		return AnimVisualizer.latest
	end)
	if ok then
		self._exported = true
	end
end

function Vis:publish(ready: any?): any
	local snap = if type(ready) == "table" and ready.schema == "vise.anim_visualizer.snapshot.v1" then ready else self:snapshot()
	self._latest = snap
	AnimVisualizer.latest = snap
	if type(AnimVisualizer.on_snapshot) == "function" then
		pcall(AnimVisualizer.on_snapshot, snap)
	end
	local events = api("events")
	if type(events) == "table" and type(events.emit) == "function" then
		call(events.emit, AnimVisualizer.EVENT, snap)
	end
	local storage = api("storage")
	if type(storage) == "table" and type(storage.set) == "function" then
		call(storage.set, AnimVisualizer.STORAGE_KEY, snap)
	end
	self:_export_hook()
	return snap
end

function Vis:step(dt: number?)
	if self._dead or self._graph == nil then
		return
	end
	local step = 0
	if finite(dt) and (dt :: number) > 0 then
		step = if (dt :: number) > 1 then 1 else (dt :: number)
	end
	self._now += step
	if self._last_edge ~= nil then
		self._last_edge.age += step
	end
	if self._drive == true and type(self._graph.step) == "function" then
		self._graph:step(step)
	elseif self._drive == true and type(self._graph.tick) == "function" then
		self._graph:tick(step)
	end
	self:_observe_state()
	self:_poll_input()
	self:_observe_state()
	self:_sample_signals()
	self:_refresh_mrf()
	self:_collect_poses(self:_active_state_name())
	if self._pose_custom == true then
		self:_apply_pose()
	end
	if self._auto_publish == true then
		self._pub_acc += step
		if self._pub_acc >= self._pub_every then
			self._pub_acc = 0
			self:publish()
		end
	end
end

function Vis:attach(target: any): boolean
	if self._dead or type(target) ~= "table" then
		return false
	end
	if self._owned == true and self._graph ~= nil and type(self._graph.destroy) == "function" then
		self._graph:destroy()
	end
	self._graph = nil
	self._owned = false
	self._last_state = nil
	self._last_edge = nil
	self._forced = nil
	self._entered_at = self._now
	if type(target.tick) == "function" and type(target._layers) == "table" then
		self._graph = target
		self._owned = false
		self._drive = self._opt_drive == true
	else
		local ok, graph = pcall(AnimGraph.new, target)
		if not ok or type(graph) ~= "table" or base_layer(graph) == nil then
			if type(graph) == "table" and type(graph.destroy) == "function" then
				graph:destroy()
			end
			return false
		end
		local ped = target.ped
		if ped ~= nil and type(graph.attach) == "function" then
			graph:attach(ped)
			self._ped = ped
		elseif type(graph.start) == "function" then
			graph:start(nil)
		end
		self._graph = graph
		self._owned = true
		self._drive = self._opt_drive ~= false
	end
	self:_bind_graph_params()
	self:_capture_topology()
	self:_observe_state()
	self:_collect_poses(self:_active_state_name())
	return true
end

function Vis:detach()
	if self._owned == true and self._graph ~= nil and type(self._graph.destroy) == "function" then
		self._graph:destroy()
	end
	self._graph = nil
	self._owned = false
	self._layout = layout_machine({}, {}, "")
	self._edges = {}
	self._state_defs = {}
	self._poses = {}
end

function Vis:destroy()
	if self._dead then
		return
	end
	self:detach()
	self._dead = true
	self._visible = false
end

local function ui_of(): any
	if AnimVisualizer.hooks.ui ~= nil then
		return AnimVisualizer.hooks.ui
	end
	return api("ui")
end

local function paint_gradient(ui: any, x: number, y: number, w: number, h: number, c0: { number }, c1: { number }, vertical: boolean)
	if w <= 0 or h <= 0 then
		return
	end
	local fn = ui.draw_rect_gradient
	if type(fn) == "function" then
		local drawn = fn(x, y, w, h, c0[1], c0[2], c0[3], c0[4], c1[1], c1[2], c1[3], c1[4], if vertical then 1 else 0)
		if drawn ~= false then
			return
		end
	end
	if type(ui.draw_rect) ~= "function" then
		return
	end
	local bands = 4
	local span = if vertical then h else w
	local thick = span / bands
	for i = 0, bands - 1 do
		local t = i / (bands - 1)
		local r = c0[1] + (c1[1] - c0[1]) * t
		local g = c0[2] + (c1[2] - c0[2]) * t
		local b = c0[3] + (c1[3] - c0[3]) * t
		local a = c0[4] + (c1[4] - c0[4]) * t
		if vertical then
			ui.draw_rect(x, y + i * thick, w, thick + 0.5, r, g, b, a, 0)
		else
			ui.draw_rect(x + i * thick, y, thick + 0.5, h, r, g, b, a, 0)
		end
	end
end

local function paint_text(ui: any, x: number, y: number, text: string, size: number, r: number, g: number, b: number, a: number, weight: number)
	local fn = ui.draw_text_px
	if type(fn) == "function" then
		local drawn = fn(x, y, text, size, r, g, b, a, weight, 0)
		if drawn ~= false then
			return
		end
	end
	if type(ui.draw_text) == "function" then
		ui.draw_text(x, y, text, r, g, b, a)
	end
end

local function measure_px(ui: any, text: string, size: number, weight: number): (number, number)
	local fn = ui.measure_text_px
	if type(fn) == "function" then
		local w, h = fn(text, size, weight)
		if finite(w) and w > 0 then
			return w, if finite(h) then h else size
		end
	end
	if type(ui.measure_text) == "function" then
		local w, h = ui.measure_text(text)
		if finite(w) and w > 0 then
			return w, if finite(h) then h else 16
		end
	end
	return #text * size * 0.52, size
end

local function paint_line(ui: any, x1: number, y1: number, x2: number, y2: number, r: number, g: number, b: number, a: number, thick: number)
	if type(ui.draw_line) == "function" then
		ui.draw_line(x1, y1, x2, y2, r, g, b, a, thick)
	end
end

local function paint_arrow(ui: any, points: { number }, r: number, g: number, b: number, a: number)
	local n = #points
	if n < 4 then
		return
	end
	local i = 1
	while i + 3 <= n do
		paint_line(ui, points[i], points[i + 1], points[i + 2], points[i + 3], r, g, b, a, 1.6)
		i += 2
	end
	local x2 = points[n - 1]
	local y2 = points[n]
	local x1 = points[n - 3]
	local y1 = points[n - 2]
	local dx = x2 - x1
	local dy = y2 - y1
	local len = math.sqrt(dx * dx + dy * dy)
	if len < 0.001 then
		return
	end
	dx /= len
	dy /= len
	local px = -dy
	local py = dx
	paint_line(ui, x2, y2, x2 - dx * 8 + px * 3.5, y2 - dy * 8 + py * 3.5, r, g, b, a, 1.6)
	paint_line(ui, x2, y2, x2 - dx * 8 - px * 3.5, y2 - dy * 8 - py * 3.5, r, g, b, a, 1.6)
end

function Vis:_paint(ui: any, ox: number, oy: number)
	local vw, vh = 1920, 1080
	if type(ui.viewport_size) == "function" then
		local w, h = ui.viewport_size()
		if finite(w) and finite(h) and w >= 640 and h >= 360 then
			vw, vh = w, h
		end
	end
	local panel_w = math.min(1000, vw - 36)
	local panel_h = math.min(660, vh - 36)
	local x = ox
	local y = oy
	if x + panel_w > vw - 12 then
		x = math.max(12, vw - panel_w - 12)
	end
	if y + panel_h > vh - 12 then
		y = math.max(12, vh - panel_h - 12)
	end
	paint_gradient(ui, x, y, panel_w, panel_h, { 0.05, 0.06, 0.09, 0.94 }, { 0.03, 0.05, 0.07, 0.94 }, true)
	paint_gradient(ui, x, y, panel_w, 36, { 0.16, 0.07, 0.14, 1 }, { 0.05, 0.16, 0.18, 1 }, false)
	if type(ui.draw_rect_outline) == "function" then
		ui.draw_rect_outline(x, y, panel_w, panel_h, 0.85, 0.28, 0.42, 0.9, 8, 1.25)
	end
	local state_name = self:_active_state_name() or "-"
	local clip = self:_clip_info(self:_active_state_name())
	local title = self._title .. "   " .. state_name
	measure_px(ui, title, 18, 2)
	paint_text(ui, x + 14, y + 8, short_name(title, 42), 18, 0.96, 0.94, 0.95, 1, 2)
	local phase_text = string.format("%.2fs   phase %.2f -> 1.00   blend %.2f", clip.elapsed, clip.phase, clip.blend)
	local pw = measure_px(ui, phase_text, 13, 1)
	paint_text(ui, x + panel_w - pw - 16, y + 11, phase_text, 13, 0.78, 0.9, 0.92, 1, 1)
	local mode = if self._interactive then "LIVE" else "VIEW"
	paint_text(ui, x + panel_w - 64, y + 8, "", 12, 1, 1, 1, 0, 0)
	paint_text(ui, x + 14, y + 8, short_name(title, 42), 18, 0.96, 0.94, 0.95, 1, 2)

	local graph_x = x + 12
	local graph_y = y + 46
	local graph_w = math.floor(panel_w * 0.60)
	local graph_h = math.floor(panel_h * 0.52)
	local side_x = graph_x + graph_w + 8
	local side_w = panel_w - graph_w - 32
	if type(ui.push_clip_rect) == "function" then
		ui.push_clip_rect(graph_x, graph_y, graph_w, graph_h)
	end
	if type(ui.draw_rect) == "function" then
		ui.draw_rect(graph_x, graph_y, graph_w, graph_h, 0.04, 0.05, 0.07, 0.9, 6)
	end
	local layout = self._layout
	local scale = 1
	if layout ~= nil and layout.width > 0 and layout.height > 0 then
		scale = math.min((graph_w - 12) / layout.width, (graph_h - 28) / layout.height)
		if scale > 1.35 then
			scale = 1.35
		end
		if scale < 0.2 then
			scale = 0.2
		end
	end
	local origin_x = graph_x + 8
	local origin_y = graph_y + 8
	local function sx(px: number): number
		return origin_x + px * scale
	end
	local function sy(py: number): number
		return origin_y + py * scale
	end
	local selected = self:selection()
	local state_now = self:_active_state_name()
	local phase_now = self:_phase()
	if layout ~= nil then
		for _, edge in ipairs(layout.edges) do
			local hot = self._last_edge ~= nil and self._last_edge.from == edge.from and self._last_edge.to == edge.to
			local age = if hot and self._last_edge ~= nil then self._last_edge.age else FADE_SEC
			local fade = clamp(1 - age / self._fade, 0, 1)
			local available = edge_available(self._graph, edge, state_now, phase_now)
			local r, g, b, a = 0.32, 0.38, 0.44, 0.85
			if available then
				r, g, b, a = 0.35, 0.86, 0.78, 0.95
			end
			if hot and fade > 0 then
				r, g, b, a = 1, 0.52, 0.22, 0.35 + 0.65 * fade
			end
			local pts = {}
			for p = 1, #edge.points, 2 do
				table.insert(pts, sx(edge.points[p]))
				table.insert(pts, sy(edge.points[p + 1]))
			end
			paint_arrow(ui, pts, r, g, b, a)
		end
		for _, node in ipairs(layout.nodes) do
			local nx = sx(node.x)
			local ny = sy(node.y)
			local nw = node.w * scale
			local nh = node.h * scale
			local active = node.name == state_now
			local picked = selected ~= nil and selected.panel == "node" and selected.id == node.name
			if active then
				if type(ui.draw_rect) == "function" then
					ui.draw_rect(nx - 4, ny - 4, nw + 8, nh + 8, 1, 0.25, 0.42, 0.28, 8)
				end
				paint_gradient(ui, nx, ny, nw, nh, { 0.36, 0.08, 0.16, 0.98 }, { 0.12, 0.05, 0.1, 0.98 }, true)
			else
				paint_gradient(ui, nx, ny, nw, nh, { 0.1, 0.12, 0.16, 0.96 }, { 0.06, 0.07, 0.1, 0.96 }, true)
			end
			if type(ui.draw_rect_outline) == "function" then
				local br, bg, bb = 0.35, 0.42, 0.5
				if active then
					br, bg, bb = 1, 0.35, 0.52
				elseif picked then
					br, bg, bb = 0.4, 0.85, 0.95
				end
				ui.draw_rect_outline(nx, ny, nw, nh, br, bg, bb, 1, 6, if active then 2 else 1.2)
			end
			paint_text(ui, nx + 8, ny + 6, short_name(node.name, 16), 15, 0.95, 0.95, 0.96, 1, if active then 2 else 1)
			local bar_w = math.max(0, (nw - 16) * (if active then phase_now else 0))
			if type(ui.draw_rect) == "function" then
				ui.draw_rect(nx + 8, ny + nh - 14, nw - 16, 6, 0.15, 0.16, 0.2, 1, 2)
			end
			if bar_w > 0 then
				paint_gradient(ui, nx + 8, ny + nh - 14, bar_w, 6, { 1, 0.4, 0.55, 1 }, { 1, 0.75, 0.4, 1 }, false)
			end
			if active then
				paint_text(ui, nx + 8, ny + 24, string.format("%.2f -> 1.00", phase_now), 12, 0.9, 0.78, 0.82, 1, 0)
			end
		end
	end
	if type(ui.pop_clip_rect) == "function" then
		ui.pop_clip_rect()
	end
	paint_text(ui, graph_x + 8, graph_y + graph_h - 16, short_name(self._hint, 64), 12, 0.62, 0.68, 0.74, 1, 0)

	local side_y = graph_y
	local signal_h = math.floor(graph_h * 0.62)
	if type(ui.draw_rect) == "function" then
		ui.draw_rect(side_x, side_y, side_w, signal_h, 0.05, 0.06, 0.08, 0.92, 6)
	end
	paint_text(ui, side_x + 10, side_y + 6, "BLACKBOARD", 13, 0.55, 0.85, 0.9, 1, 2)
	if type(ui.push_clip_rect) == "function" then
		ui.push_clip_rect(side_x, side_y + 22, side_w, signal_h - 26)
	end
	local names = {}
	for name, _ in pairs(self._watches) do
		table.insert(names, name)
	end
	sort_strings(names)
	local row_y = side_y + 26
	for _, name in ipairs(names) do
		local watch = self._watches[name]
		local picked = selected ~= nil and selected.panel == "signal" and selected.id == name
		local value = self:get_signal(name)
		if picked and type(ui.draw_rect) == "function" then
			ui.draw_rect(side_x + 6, row_y - 2, side_w - 12, 20, 0.12, 0.18, 0.22, 0.9, 3)
		end
		paint_text(ui, side_x + 10, row_y, short_name(name, 14), 13, 0.86, 0.88, 0.9, 1, 1)
		if watch.kind == "bool" or watch.kind == "trigger" then
			local on = value == true
			local label = if watch.kind == "trigger" then (if on then "PULSE" else "IDLE") else (if on then "ON" else "OFF")
			local cr, cg, cb = 0.45, 0.28, 0.32
			if on then
				cr, cg, cb = 0.2, 0.78, 0.48
			end
			if type(ui.draw_rect) == "function" then
				ui.draw_rect(side_x + side_w - 58, row_y - 1, 46, 16, cr, cg, cb, 0.95, 3)
			end
			paint_text(ui, side_x + side_w - 52, row_y, label, 12, 0.05, 0.06, 0.07, 1, 2)
		else
			local shown = fmt_value(value)
			paint_text(ui, side_x + side_w - 58, row_y, shown, 12, 0.75, 0.9, 0.95, 1, 0)
			if watch.count > 1 and type(ui.draw_line) == "function" then
				local spark_x = side_x + 92
				local spark_w = math.max(8, side_w - 160)
				local spark_y = row_y + 12
				local start = watch.head - watch.count
				if start < 1 then
					start += SPARK
				end
				local min_v = 0
				local max_v = 1
				for s = 0, watch.count - 1 do
					local idx = (start - 1 + s) % SPARK + 1
					local sample = watch.ring[idx]
					if finite(sample) then
						if s == 0 or sample < min_v then
							min_v = sample
						end
						if s == 0 or sample > max_v then
							max_v = sample
						end
					end
				end
				if max_v - min_v < 0.001 then
					max_v = min_v + 1
				end
				local prev_x = nil
				local prev_y = nil
				for s = 0, watch.count - 1 do
					local idx = (start - 1 + s) % SPARK + 1
					local sample = watch.ring[idx]
					if finite(sample) then
						local px = spark_x + (s / math.max(1, SPARK - 1)) * spark_w
						local py = spark_y - ((sample - min_v) / (max_v - min_v)) * 10
						if prev_x ~= nil then
							paint_line(ui, prev_x, prev_y :: number, px, py, 0.4, 0.8, 0.95, 0.9, 1.2)
						end
						prev_x = px
						prev_y = py
					end
				end
			end
		end
		row_y += 18
		if row_y > side_y + signal_h - 8 then
			break
		end
	end
	if #names == 0 then
		paint_text(ui, side_x + 10, row_y, "no signals", 13, 0.5, 0.55, 0.6, 1, 0)
	end
	if self._mrf[1] ~= nil then
		local asset = self._mrf[1]
		paint_text(
			ui,
			side_x + 10,
			side_y + signal_h - 18,
			short_name(string.format("mrf %s v%d  %d states", asset.name, asset.version, asset.state_count), 36),
			12,
			0.55,
			0.7,
			0.72,
			1,
			0
		)
	end
	if type(ui.pop_clip_rect) == "function" then
		ui.pop_clip_rect()
	end

	local clip_y = side_y + signal_h + 8
	local clip_h = graph_y + graph_h - clip_y
	if type(ui.draw_rect) == "function" then
		ui.draw_rect(side_x, clip_y, side_w, clip_h, 0.05, 0.06, 0.08, 0.92, 6)
	end
	paint_text(ui, side_x + 10, clip_y + 6, "CLIP", 13, 0.9, 0.7, 0.45, 1, 2)
	local clip_line = if clip.name ~= "" then clip.dict .. "/" .. clip.name else "(no clip)"
	paint_text(ui, side_x + 10, clip_y + 24, short_name(clip_line, 28), 13, 0.9, 0.9, 0.92, 1, 1)
	paint_text(
		ui,
		side_x + 10,
		clip_y + 42,
		string.format("x%.2f  %s  %s  %s", clip.rate, if clip.loop then "loop" else "once", if clip.upper_body then "upper" else "full", clip.ease),
		12,
		0.7,
		0.74,
		0.78,
		1,
		0
	)
	local track_x = side_x + 10
	local track_y = clip_y + clip_h - 22
	local track_w = side_w - 20
	if track_w > 8 and type(ui.draw_rect) == "function" then
		ui.draw_rect(track_x, track_y, track_w, 8, 0.12, 0.13, 0.16, 1, 2)
		local fill = track_w * clip.phase
		if fill > 0 then
			paint_gradient(ui, track_x, track_y, fill, 8, { 0.95, 0.55, 0.25, 1 }, { 1, 0.85, 0.45, 1 }, false)
		end
		if clip.blend_in > 0 and clip.elapsed > 0 then
			local mark = track_w * clamp(clip.blend_in / math.max(clip.elapsed / math.max(clip.phase, 0.001), 0.001), 0, 1)
			paint_line(ui, track_x + mark, track_y - 2, track_x + mark, track_y + 10, 0.6, 0.85, 0.95, 0.8, 1)
		end
	end

	local pose_y = graph_y + graph_h + 8
	local log_h = 92
	local pose_h = panel_h - (pose_y - y) - log_h - 16
	if pose_h < 48 then
		pose_h = 48
	end
	if type(ui.draw_rect) == "function" then
		ui.draw_rect(graph_x, pose_y, panel_w - 24, pose_h, 0.05, 0.06, 0.08, 0.92, 6)
	end
	paint_text(ui, graph_x + 10, pose_y + 6, "POSE", 13, 0.78, 0.7, 0.95, 1, 2)
	paint_text(ui, graph_x + 70, pose_y + 6, "R reset   M mute   N solo", 12, 0.55, 0.58, 0.64, 1, 0)
	if type(ui.push_clip_rect) == "function" then
		ui.push_clip_rect(graph_x, pose_y + 22, panel_w - 24, pose_h - 26)
	end
	local pose_row = pose_y + 26
	if #self._poses == 0 then
		paint_text(ui, graph_x + 10, pose_row, "no fk overrides on this state", 13, 0.5, 0.55, 0.6, 1, 0)
	end
	for _, item in ipairs(self._poses) do
		local picked = selected ~= nil and selected.panel == "pose" and selected.id == item.bone
		if picked and type(ui.draw_rect) == "function" then
			ui.draw_rect(graph_x + 6, pose_row - 2, panel_w - 36, 18, 0.14, 0.1, 0.18, 0.9, 3)
		end
		local euler = ""
		if type(item.euler) == "table" then
			euler = string.format("  eul %.0f %.0f %.0f", item.euler.x or 0, item.euler.y or 0, item.euler.z or 0)
		end
		local flags = ""
		if item.solo then
			flags ..= " solo"
		end
		if item.muted then
			flags ..= " mute"
		end
		paint_text(ui, graph_x + 10, pose_row, short_name(item.bone, 22) .. euler .. flags, 13, 0.9, 0.88, 0.95, 1, 1)
		local bar = 80 * clamp(item.weight, 0, 1)
		if type(ui.draw_rect) == "function" then
			ui.draw_rect(graph_x + panel_w - 160, pose_row + 2, 80, 8, 0.15, 0.14, 0.18, 1, 2)
			if bar > 0 then
				ui.draw_rect(graph_x + panel_w - 160, pose_row + 2, bar, 8, 0.72, 0.48, 0.95, 1, 2)
			end
		end
		paint_text(ui, graph_x + panel_w - 72, pose_row, fmt_num(item.weight), 12, 0.85, 0.82, 0.9, 1, 0)
		pose_row += 18
		if pose_row > pose_y + pose_h - 8 then
			break
		end
	end
	if type(ui.pop_clip_rect) == "function" then
		ui.pop_clip_rect()
	end

	local log_y = y + panel_h - log_h - 8
	if type(ui.draw_rect) == "function" then
		ui.draw_rect(graph_x, log_y, panel_w - 24, log_h, 0.03, 0.04, 0.05, 0.94, 6)
	end
	paint_text(ui, graph_x + 10, log_y + 6, "TRACE", 13, 0.95, 0.62, 0.4, 1, 2)
	if type(ui.push_clip_rect) == "function" then
		ui.push_clip_rect(graph_x, log_y + 22, panel_w - 24, log_h - 26)
	end
	local show = math.min(4, #self._log)
	local start = #self._log - show + 1
	local ly = log_y + 24
	for i = start, #self._log do
		local row = self._log[i]
		if row ~= nil then
			paint_text(ui, graph_x + 10, ly, short_name(stamp(row.t) .. "  " .. row.text, 110), 13, 0.82, 0.84, 0.8, 1, 0)
			ly += 16
		end
	end
	if show == 0 then
		paint_text(ui, graph_x + 10, ly, "waiting for a transition", 13, 0.5, 0.55, 0.6, 1, 0)
	end
	if type(ui.pop_clip_rect) == "function" then
		ui.pop_clip_rect()
	end
	paint_text(ui, x + panel_w - 70, y + 10, mode, 12, if self._interactive then 0.4 else 0.7, 0.9, 0.7, 1, 2)
end

function Vis:draw(ox: number?, oy: number?): boolean
	if self._dead or self._visible ~= true or self._graph == nil then
		return false
	end
	local ui = ui_of()
	if type(ui) ~= "table" then
		return false
	end
	if AnimVisualizer.hooks.ui == nil then
		if type(ui.available) ~= "function" then
			return false
		end
		local ok, on = call(ui.available)
		if not ok or on ~= true then
			return false
		end
	end
	local x = if finite(ox) then ox :: number else 28
	local y = if finite(oy) then oy :: number else 28
	local ok = pcall(function()
		self:_paint(ui, x, y)
	end)
	return ok
end

function Vis:mount(): boolean
	if self._mounted or self._dead then
		return self._mounted == true
	end
	if type(vise) ~= "table" or type(vise.on_tick) ~= "function" then
		return false
	end
	local ok_tick = pcall(vise.on_tick, function(dt: number)
		self:_tick_player()
		self:step(dt)
	end)
	if not ok_tick then
		return false
	end
	if type(vise.ui) == "table" and type(vise.ui.on_hud) == "function" then
		pcall(vise.ui.on_hud, function()
			self:draw()
		end)
	end
	if type(vise.on_unload) == "function" then
		pcall(vise.on_unload, function()
			self:destroy()
		end)
	end
	self._mounted = true
	return true
end

function AnimVisualizer.new(opts: any?): any
	local o = if type(opts) == "table" then opts else {}
	local binds = default_binds()
	if type(o.binds) == "table" then
		for key, value in pairs(o.binds) do
			if type(key) == "string" and type(value) == "string" then
				binds[key] = value
			end
		end
	end
	local title = if type(o.title) == "string" and #o.title > 0 then o.title else "ANIM"
	local self = setmetatable({
		_title = title,
		_dead = false,
		_visible = o.visible ~= false,
		_interactive = o.interactive == true,
		_opt_drive = if o.drive == nil then nil else o.drive == true,
		_drive = false,
		_owned = false,
		_auto_publish = o.auto_publish == true,
		_pub_every = if finite(o.publish_interval) and o.publish_interval > 0 then o.publish_interval else 0.25,
		_pub_acc = 0,
		_bind_player = o.bind_player == true,
		_fade = if finite(o.fade) and o.fade > 0 then o.fade else FADE_SEC,
		_binds = binds,
		_graph = nil,
		_ped = nil,
		_now = 0,
		_entered_at = 0,
		_last_state = nil,
		_last_edge = nil,
		_forced = nil,
		_layout = layout_machine({}, {}, ""),
		_edges = {},
		_state_defs = {},
		_layer = nil,
		_watches = {},
		_log = {},
		_poses = {},
		_weights = {},
		_muted = {},
		_solo = nil,
		_pose_custom = false,
		_mrf = {},
		_mrf_at = -1,
		_index = 1,
		_items = {},
		_keep_panel = "node",
		_keep_id = nil,
		_held = {},
		_exported = false,
		_mounted = false,
		_latest = nil,
		_hint = string.format(
			"%s hide   %s interact   arrows   enter   R reset",
			binds.toggle_visible,
			binds.toggle_interactive
		),
	}, Vis)
	return self
end

return AnimVisualizer
