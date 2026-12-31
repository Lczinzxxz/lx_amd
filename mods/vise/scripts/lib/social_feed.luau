--!strict
-- Shared Snapmatic-style phone feed (`scripts/lib/social_feed.luau`).
--
-- One home-screen tile for every mod that requires this module. Profiles, posts,
-- and comments are published on `vise.events` (`vise.social_feed`); the mod whose
-- id sorts first draws the phone UI and owns the tile. Callbacks stay in the
-- script that created the record. The phone screen is drawn inside the calibrated
-- rect (see PhoneApp). Photo scrims are layered rects. Files use draw_image and
-- atlas rectangles use draw_game_atlas.
--
-- Load with `local SocialFeed = require("social_feed")`, then call
-- `SocialFeed.tick` from `vise.on_tick` and `SocialFeed.draw` from `vise.ui.on_hud`.

local SocialFeed = {}

local BUS = "vise.social_feed"
local EV_CALL = "vise.phone.open_contact_call"
local EV_SMS = "vise.phone.open_contact_sms"
local TILE_NAME = "vise_social"
local OVERLAY_TOKEN = 846531
local MAX_COMMENTS = 80
local BUS_COMMENTS = 24
local MAX_REPLIES = 8
local MAX_TAGS = 8

local DEFAULT_RECT = { x = 0.775, y = 0.445, w = 0.175, h = 0.485 }

export type SocialComment = {
	id: string,
	author_id: string,
	author_handle: string,
	author_name: string,
	text: string,
	likes: number,
	timestamp: number,
	timestamp_text: string?,
	verified: boolean,
	is_player: boolean,
}

export type PostHandle = {
	id: string,
	profile_id: string,
	owner: string,
	caption: string,
	image: string?,
	location: string?,
	timestamp: number,
	timestamp_text: string?,
	likes: number,
	liked: boolean,
	saved: boolean,
	comments: { SocialComment },
	like: (self: PostHandle, on: boolean) -> boolean,
	save: (self: PostHandle, on: boolean) -> boolean,
	add_comment: (self: PostHandle, spec: any) -> (SocialComment?, string?),
	get_comments: (self: PostHandle) -> { SocialComment },
	remove: (self: PostHandle) -> boolean,
}

export type ProfileHandle = {
	id: string,
	owner: string,
	handle: string,
	name: string,
	bio: string,
	avatar: string?,
	banner: string?,
	verified: boolean,
	followers: number,
	following: number,
	contact_id: number?,
	followed: boolean,
	post: (self: ProfileHandle, spec: any) -> (PostHandle?, string?),
	set_followers: (self: ProfileHandle, followers: number, following: number?) -> boolean,
	link_contact: (self: ProfileHandle, contact_id: number?) -> boolean,
	set_followed: (self: ProfileHandle, on: boolean) -> boolean,
	remove: (self: ProfileHandle) -> boolean,
}

export type SocialRow = {
	kind: string,
	id: string?,
	label: string?,
	text: string?,
	key: string?,
	index: number?,
}

export type SocialState = {
	open: boolean,
	view: string,
	tab: number,
	tab_id: string,
	index: number,
	part: string,
	post_key: string?,
	profile_key: string?,
	compose: string,
	host: boolean,
	mounted: boolean,
	title: string,
	card_style: string,
	max_visible_comments: number,
}

type CommentRec = {
	id: string,
	author_id: string,
	author_handle: string,
	author_name: string,
	text: string,
	likes: number,
	timestamp: number,
	timestamp_text: string?,
	verified: boolean,
	is_player: boolean,
}

type ProfileRec = {
	owner: string,
	id: string,
	handle: string,
	name: string,
	bio: string,
	avatar: string?,
	banner: string?,
	verified: boolean,
	followers: number,
	following: number,
	contact_id: number?,
	followed: boolean,
	on_call: any,
	on_text: any,
	dead: boolean,
	mine: boolean,
	handle_obj: any,
}

type PostRec = {
	owner: string,
	id: string,
	profile_id: string,
	image: string?,
	image_uv: { number }?,
	caption: string,
	location: string?,
	timestamp: number,
	timestamp_text: string?,
	likes: number,
	liked: boolean,
	saved: boolean,
	comments: { CommentRec },
	reply_choices: { string },
	tags: { string },
	seq: number,
	on_like: any,
	on_comment: any,
	dead: boolean,
	mine: boolean,
	handle_obj: any,
	comment_count: number,
}

type TabSpec = {
	id: string,
	label: string,
	kind: string,
	tag: string?,
}

type FeedConfig = {
	title: string,
	accent: { number },
	background: { number },
	card_style: string,
	font_scale: number,
	font_sizes: { title: number?, body: number?, meta: number? }?,
	font_path: string?,
	max_visible_comments: number,
	tabs: { TabSpec },
	persist: boolean,
	storage_key: string,
	player_id: string,
	player_handle: string,
	player_name: string,
	mod_id: string?,
	icon_path: string?,
	icon_key: any,
	open_key: string?,
}

type NavSnap = {
	view: string,
	index: number,
	tab: number,
	part: string,
	post_key: string?,
	profile_key: string?,
	scroll: number,
}

type Nav = {
	open: boolean,
	view: string,
	tab: number,
	index: number,
	scroll: number,
	part: string,
	post_key: string?,
	profile_key: string?,
	compose: string,
	kb_row: number,
	kb_col: number,
	shift: boolean,
	flash: number,
	flash_key: string?,
	stack: { NavSnap },
	from_tile: boolean,
	saw_phone: boolean,
	detail_scroll: number,
}

local KEY_ROWS: { { string } } = {
	{ "q", "w", "e", "r", "t", "y", "u", "i", "o", "p" },
	{ "a", "s", "d", "f", "g", "h", "j", "k", "l" },
	{ "shift", "z", "x", "c", "v", "b", "n", "m", "del" },
	{ "space", "post" },
}

local session_owner = tostring({})
local current_owner = session_owner
local next_seq = 0
local mounted = false
local suppress_save = false
local tile_id: number? = nil
local tile_cooldown = 0
local tile_logged = false
local bus_logged = false
local draw_logged = false
local overlay_on = false
local loaded_font: number? = nil
local loaded_font_path: string? = nil
local hold_dir = 0
local hold_time = 0
local hold_next = 0.38
local hold_hdir = 0
local hold_htime = 0
local hold_hnext = 0.38
local axis_latch_y = 0
local axis_latch_x = 0

local profile_recs: { [string]: ProfileRec } = {}
local post_recs: { [string]: PostRec } = {}
local profile_rec_of: { [any]: ProfileRec } = {}
local post_rec_of: { [any]: PostRec } = {}
local hosts: { [string]: boolean } = {}
local saved_overlay: { [string]: boolean } = {}
local follow_overlay: { [string]: boolean } = {}
local mem_liked: { [string]: boolean } = {}
local mem_notes: { [string]: { any } } = {}
local mem_followers: { [string]: number } = {}
local mem_following: { [string]: number } = {}

local PostMethods: { [string]: any } = {}
local ProfileMethods: { [string]: any } = {}

local function default_tabs(): { TabSpec }
	return {
		{ id = "for_you", label = "For You", kind = "all" },
		{ id = "following", label = "Following", kind = "following" },
		{ id = "saved", label = "Saved", kind = "saved" },
	}
end

local function default_config(): FeedConfig
	return {
		title = "Snapmatic",
		accent = { 0.93, 0.22, 0.48, 1 },
		background = { 0.05, 0.06, 0.08, 0.98 },
		card_style = "photo",
		font_scale = 1,
		font_sizes = nil,
		font_path = nil,
		max_visible_comments = 2,
		tabs = default_tabs(),
		persist = false,
		storage_key = "social_feed",
		player_id = "player",
		player_handle = "you",
		player_name = "You",
		mod_id = nil,
		icon_path = nil,
		icon_key = nil,
		open_key = nil,
	}
end

local config: FeedConfig = default_config()

local nav: Nav = {
	open = false,
	view = "feed",
	tab = 1,
	index = 1,
	scroll = 1,
	part = "card",
	post_key = nil,
	profile_key = nil,
	compose = "",
	kb_row = 1,
	kb_col = 1,
	shift = false,
	flash = 0,
	flash_key = nil,
	stack = {},
	from_tile = false,
	saw_phone = false,
	detail_scroll = 1,
}

local publish_post: (PostRec) -> ()
local publish_profile: (ProfileRec) -> ()
local save_persist: () -> ()
local add_comment: (PostRec, any, boolean) -> (SocialComment?, string?)
local set_like: (PostRec, boolean) -> boolean
local create_post: (any) -> (any, string?)
local create_profile: (any) -> (any, string?)
local post_handle: (PostRec) -> any
local profile_handle: (ProfileRec) -> any
local close_screen: () -> ()
local go_back: () -> ()
local build_rows: () -> { SocialRow }
local open_post_view: (PostRec) -> ()
local open_profile_view: (ProfileRec) -> ()

local function log(msg: string)
	local fn = (vise :: any).log
	if type(fn) ~= "function" then
		return
	end
	if #msg > 180 then
		msg = string.sub(msg, 1, 180)
	end
	pcall(fn, msg)
end

local function bus_emit(payload: { [string]: any })
	payload.v = 1
	local events = (vise :: any).events
	if type(events) ~= "table" or type(events.emit) ~= "function" then
		return
	end
	local ok, err = pcall(events.emit, BUS, payload)
	if not ok and not bus_logged then
		bus_logged = true
		log("social feed bus failed")
		if type(err) == "string" and #err > 0 and #err < 80 then
			log(string.sub(err, 1, 80))
		end
	end
end

local function emit_named(name: string, payload: { [string]: any })
	local events = (vise :: any).events
	if type(events) ~= "table" or type(events.emit) ~= "function" then
		return
	end
	pcall(events.emit, name, payload)
end

local function clip(v: any, n: number): string
	if type(v) ~= "string" then
		return ""
	end
	if #v <= n then
		return v
	end
	return string.sub(v, 1, n)
end

local function trim(s: string): string
	return (string.gsub(s, "^%s*(.-)%s*$", "%1"))
end

local function finite_nonneg(v: any): number?
	if type(v) ~= "number" or v ~= v or v == math.huge or v < 0 then
		return nil
	end
	return v
end

local function valid_id(v: any): string?
	local s: string? = nil
	if type(v) == "string" then
		s = v
	elseif type(v) == "number" and v == v and v ~= math.huge and v >= 0 and v == math.floor(v) and v < 1e15 then
		s = tostring(math.floor(v))
	end
	if s == nil or #s < 1 or #s > 48 then
		return nil
	end
	if string.match(s, "^[%w%-%_%.]+$") == nil then
		return nil
	end
	return s
end

local function valid_handle(v: any): string?
	if type(v) ~= "string" then
		return nil
	end
	local s = v
	if string.sub(s, 1, 1) == "@" then
		s = string.sub(s, 2)
	end
	s = string.lower(s)
	if #s < 1 or #s > 24 then
		return nil
	end
	if string.match(s, "^[%w_%.]+$") == nil then
		return nil
	end
	return s
end

local function owner_id(): string
	if type(config.mod_id) == "string" and config.mod_id ~= "" then
		return config.mod_id
	end
	local mod = (vise :: any).mod
	if type(mod) == "table" and type(mod.id) == "string" and mod.id ~= "" then
		local id = valid_id(mod.id)
		if id ~= nil then
			return id
		end
	end
	return session_owner
end

local function now_seconds(): number
	local time_api = (vise :: any).time
	if type(time_api) == "table" and type(time_api.now) == "function" then
		local ok, value = pcall(time_api.now)
		if ok and type(value) == "number" and value == value and value ~= math.huge then
			return value
		end
	end
	return 0
end

local function norm_color(c: any, fallback: { number }): { number }
	if type(c) ~= "table" then
		return { fallback[1], fallback[2], fallback[3], fallback[4] }
	end
	local r = tonumber((c :: any)[1]) or fallback[1]
	local g = tonumber((c :: any)[2]) or fallback[2]
	local b = tonumber((c :: any)[3]) or fallback[3]
	local a = tonumber((c :: any)[4])
	if a == nil then
		a = fallback[4]
	end
	if r > 1 or g > 1 or b > 1 or a > 1 then
		r, g, b = r / 255, g / 255, b / 255
		if a > 1 then
			a = a / 255
		end
	end
	return {
		math.clamp(r, 0, 1),
		math.clamp(g, 0, 1),
		math.clamp(b, 0, 1),
		math.clamp(a, 0, 1),
	}
end

local function parse_tabs(raw: any): { TabSpec }?
	if type(raw) ~= "table" then
		return nil
	end
	local out: { TabSpec } = {}
	for _, item in raw :: { any } do
		if type(item) == "table" then
			local id = valid_id(item.id) or valid_handle(tostring(item.id or ""))
			if id ~= nil then
				local kind = "tag"
				if item.kind == "all" or item.kind == "following" or item.kind == "saved" then
					kind = item.kind
				end
				local tag: string? = nil
				if type(item.tag) == "string" and item.tag ~= "" then
					tag = string.sub(item.tag, 1, 24)
					kind = "tag"
				elseif kind == "tag" then
					tag = id
				end
				local label = clip(item.label, 24)
				if label == "" then
					label = id
				end
				table.insert(out, { id = id, label = label, kind = kind, tag = tag })
			end
		end
	end
	if #out == 0 then
		return nil
	end
	return out
end

local function copy_comment(c: CommentRec): SocialComment
	return {
		id = c.id,
		author_id = c.author_id,
		author_handle = c.author_handle,
		author_name = c.author_name,
		text = c.text,
		likes = c.likes,
		timestamp = c.timestamp,
		timestamp_text = c.timestamp_text,
		verified = c.verified,
		is_player = c.is_player,
	}
end

local function copy_comments(rec: PostRec): { SocialComment }
	local out: { SocialComment } = {}
	for _, c in rec.comments do
		table.insert(out, copy_comment(c))
	end
	return out
end

local function rec_key(owner: string, id: string): string
	return owner .. "|" .. id
end

local function blank_profile(owner: string, id: string): ProfileRec
	return {
		owner = owner,
		id = id,
		handle = id,
		name = id,
		bio = "",
		avatar = nil,
		banner = nil,
		verified = false,
		followers = 0,
		following = 0,
		contact_id = nil,
		followed = true,
		on_call = nil,
		on_text = nil,
		dead = false,
		mine = false,
		handle_obj = nil,
	}
end

local function blank_post(owner: string, id: string, profile_id: string): PostRec
	return {
		owner = owner,
		id = id,
		profile_id = profile_id,
		image = nil,
		image_uv = nil,
		caption = "",
		location = nil,
		timestamp = 0,
		timestamp_text = nil,
		likes = 0,
		liked = false,
		saved = false,
		comments = {},
		reply_choices = {},
		tags = {},
		seq = 0,
		on_like = nil,
		on_comment = nil,
		dead = false,
		mine = false,
		handle_obj = nil,
		comment_count = 0,
	}
end

post_handle = function(rec: PostRec): any
	if rec.handle_obj ~= nil then
		return rec.handle_obj
	end
	local handle = {}
	rec.handle_obj = handle
	post_rec_of[handle] = rec
	setmetatable(handle, {
		__index = function(_self: any, key: any): any
			local fn = PostMethods[key]
			if fn ~= nil then
				return fn
			end
			local live = post_rec_of[handle]
			if live == nil then
				return nil
			end
			if key == "comments" then
				return copy_comments(live)
			end
			if key == "handle_obj" or key == "dead" or key == "on_like" or key == "on_comment" then
				return nil
			end
			local value = (live :: any)[key]
			if type(value) == "function" then
				return nil
			end
			return value
		end,
	})
	return handle
end

profile_handle = function(rec: ProfileRec): any
	if rec.handle_obj ~= nil then
		return rec.handle_obj
	end
	local handle = {}
	rec.handle_obj = handle
	profile_rec_of[handle] = rec
	setmetatable(handle, {
		__index = function(_self: any, key: any): any
			local fn = ProfileMethods[key]
			if fn ~= nil then
				return fn
			end
			local live = profile_rec_of[handle]
			if live == nil then
				return nil
			end
			if key == "handle_obj" or key == "dead" or key == "on_call" or key == "on_text" then
				return nil
			end
			local value = (live :: any)[key]
			if type(value) == "function" then
				return nil
			end
			return value
		end,
	})
	return handle
end

local function parse_uv(v: any): { number }?
	if type(v) ~= "table" then
		return nil
	end
	local uv: { number } = {}
	for i = 1, 4 do
		local n = (v :: any)[i]
		if type(n) ~= "number" or n ~= n or n == math.huge or n == -math.huge then
			return nil
		end
		uv[i] = n
	end
	return uv
end

local function parse_string_list(v: any, limit: number, item_len: number): { string }
	local out: { string } = {}
	if type(v) ~= "table" then
		return out
	end
	for _, item in v :: { any } do
		if type(item) == "string" and item ~= "" and #out < limit then
			table.insert(out, clip(item, item_len))
		end
	end
	return out
end

local function normalize_comment(spec: any, use_player: boolean): CommentRec?
	if type(spec) ~= "table" then
		return nil
	end
	local text = trim(clip(spec.text, 140))
	if text == "" then
		return nil
	end
	local author_id = valid_id(spec.author_id)
	local author_handle = valid_handle(spec.author_handle)
	local author_name = trim(clip(spec.author_name, 48))
	if use_player or spec.is_player == true then
		if author_id == nil then
			author_id = config.player_id
		end
		if author_handle == nil then
			author_handle = config.player_handle
		end
		if author_name == "" then
			author_name = config.player_name
		end
	end
	if author_id == nil then
		author_id = author_handle or "anon"
	end
	if author_handle == nil then
		author_handle = "anon"
	end
	if author_name == "" then
		author_name = author_handle
	end
	local id = valid_id(spec.id)
	if id == nil then
		next_seq += 1
		id = "c" .. tostring(next_seq)
	end
	local likes = finite_nonneg(spec.likes)
	local timestamp = 0
	local timestamp_text: string? = nil
	if type(spec.timestamp) == "number" and spec.timestamp == spec.timestamp and spec.timestamp ~= math.huge then
		timestamp = spec.timestamp
	elseif type(spec.timestamp) == "string" and spec.timestamp ~= "" then
		timestamp_text = clip(spec.timestamp, 32)
	else
		timestamp = now_seconds()
	end
	return {
		id = id,
		author_id = author_id,
		author_handle = author_handle,
		author_name = author_name,
		text = text,
		likes = if likes ~= nil then math.floor(likes) else 0,
		timestamp = timestamp,
		timestamp_text = timestamp_text,
		verified = spec.verified == true,
		is_player = spec.is_player == true or use_player,
	}
end

local function comment_payload(c: CommentRec): { [string]: any }
	local item: { [string]: any } = {
		id = c.id,
		author_id = c.author_id,
		author_handle = c.author_handle,
		author_name = c.author_name,
		text = c.text,
		likes = c.likes,
		timestamp = c.timestamp,
		verified = c.verified,
		is_player = c.is_player,
	}
	if c.timestamp_text ~= nil then
		item.timestamp_text = c.timestamp_text
	end
	return item
end

publish_post = function(rec: PostRec)
	if not rec.mine or rec.dead then
		return
	end
	local comments: { any } = {}
	local start = math.max(1, #rec.comments - BUS_COMMENTS + 1)
	for i = start, #rec.comments do
		table.insert(comments, comment_payload(rec.comments[i]))
	end
	local post: { [string]: any } = {
		id = rec.id,
		profile_id = rec.profile_id,
		caption = rec.caption,
		timestamp = rec.timestamp,
		likes = rec.likes,
		liked = rec.liked,
		saved = false,
		seq = rec.seq,
		comment_count = rec.comment_count,
	}
	if rec.image ~= nil then
		post.image = rec.image
	end
	if rec.image_uv ~= nil then
		post.image_uv = rec.image_uv
	end
	if rec.location ~= nil then
		post.location = rec.location
	end
	if rec.timestamp_text ~= nil then
		post.timestamp_text = rec.timestamp_text
	end
	if #comments > 0 then
		post.comments = comments
	end
	if #rec.reply_choices > 0 then
		post.reply_choices = rec.reply_choices
	end
	if #rec.tags > 0 then
		post.tags = rec.tags
	end
	bus_emit({ kind = "post_put", owner = rec.owner, post = post })
end

publish_profile = function(rec: ProfileRec)
	if not rec.mine or rec.dead then
		return
	end
	local profile: { [string]: any } = {
		id = rec.id,
		handle = rec.handle,
		name = rec.name,
		bio = rec.bio,
		verified = rec.verified,
		followers = rec.followers,
		following = rec.following,
		followed = rec.followed,
	}
	if rec.avatar ~= nil then
		profile.avatar = rec.avatar
	end
	if rec.banner ~= nil then
		profile.banner = rec.banner
	end
	if rec.contact_id ~= nil then
		profile.contact_id = rec.contact_id
	end
	bus_emit({ kind = "profile_put", owner = rec.owner, profile = profile })
end

local function load_persist()
	if not config.persist then
		return
	end
	local storage = (vise :: any).storage
	if type(storage) ~= "table" or type(storage.get) ~= "function" then
		return
	end
	local ok, blob = pcall(storage.get, config.storage_key)
	if not ok or type(blob) ~= "table" then
		return
	end
	table.clear(mem_liked)
	table.clear(mem_notes)
	table.clear(mem_followers)
	table.clear(mem_following)
	table.clear(saved_overlay)
	table.clear(follow_overlay)
	local liked = blob.liked
	if type(liked) == "table" then
		for key, value in liked :: { [any]: any } do
			if type(key) == "string" and value == true then
				mem_liked[key] = true
			end
		end
	end
	local saved = blob.saved
	if type(saved) == "table" then
		for key, value in saved :: { [any]: any } do
			if type(key) == "string" and value == true then
				saved_overlay[key] = true
			end
		end
	end
	local notes = blob.notes
	if type(notes) == "table" then
		for key, value in notes :: { [any]: any } do
			if type(key) == "string" and type(value) == "table" then
				mem_notes[key] = value
			end
		end
	end
	local followers = blob.followers
	if type(followers) == "table" then
		for key, value in followers :: { [any]: any } do
			if type(key) == "string" and type(value) == "number" then
				mem_followers[key] = value
			end
		end
	end
	local following = blob.following
	if type(following) == "table" then
		for key, value in following :: { [any]: any } do
			if type(key) == "string" and type(value) == "number" then
				mem_following[key] = value
			end
		end
	end
	local followed = blob.followed
	if type(followed) == "table" then
		for key, value in followed :: { [any]: any } do
			if type(key) == "string" and type(value) == "boolean" then
				follow_overlay[key] = value
			end
		end
	end
end

save_persist = function()
	if suppress_save or not config.persist then
		return
	end
	local storage = (vise :: any).storage
	if type(storage) ~= "table" or type(storage.set) ~= "function" then
		return
	end
	local liked: { [string]: boolean } = {}
	local notes: { [string]: { any } } = {}
	local followers: { [string]: number } = {}
	local following: { [string]: number } = {}
	for _, rec in post_recs do
		if rec.mine and not rec.dead and rec.liked then
			liked[rec.id] = true
		end
		if rec.mine and not rec.dead then
			local list: { any } = {}
			for _, c in rec.comments do
				if c.is_player and #list < 16 then
					table.insert(list, {
						id = c.id,
						t = c.text,
						s = c.timestamp,
						n = c.author_name,
						h = c.author_handle,
					})
				end
			end
			if #list > 0 then
				notes[rec.id] = list
			end
		end
	end
	for _, rec in profile_recs do
		if rec.mine and not rec.dead then
			followers[rec.id] = rec.followers
			following[rec.id] = rec.following
		end
	end
	local saved: { [string]: boolean } = {}
	local count = 0
	for key, value in saved_overlay do
		if value == true and count < 128 then
			saved[key] = true
			count += 1
		end
	end
	local followed: { [string]: boolean } = {}
	local fcount = 0
	for key, value in follow_overlay do
		if fcount < 128 then
			followed[key] = value
			fcount += 1
		end
	end
	pcall(storage.set, config.storage_key, {
		v = 1,
		liked = liked,
		saved = saved,
		notes = notes,
		followers = followers,
		following = following,
		followed = followed,
	})
end

local function restore_new_profile(rec: ProfileRec)
	if not config.persist or not rec.mine then
		return
	end
	local followers = mem_followers[rec.id]
	if type(followers) == "number" then
		rec.followers = followers
	end
	local following = mem_following[rec.id]
	if type(following) == "number" then
		rec.following = following
	end
	local flag = follow_overlay[rec_key(rec.owner, rec.id)]
	if type(flag) == "boolean" then
		rec.followed = flag
	end
end

local function restore_new_post(rec: PostRec)
	if not config.persist or not rec.mine then
		return
	end
	if mem_liked[rec.id] == true and rec.liked ~= true then
		rec.likes += 1
		rec.liked = true
	end
	if saved_overlay[rec_key(rec.owner, rec.id)] == true then
		rec.saved = true
	end
	local notes = mem_notes[rec.id]
	if type(notes) ~= "table" then
		rec.comment_count = #rec.comments
		return
	end
	for _, note in notes :: { any } do
		if type(note) == "table" and type(note.id) == "string" and type(note.t) == "string" then
			local exists = false
			for _, c in rec.comments do
				if c.id == note.id then
					exists = true
					break
				end
			end
			if not exists and #rec.comments < MAX_COMMENTS then
				table.insert(rec.comments, {
					id = note.id,
					author_id = config.player_id,
					author_handle = if type(note.h) == "string" then note.h else config.player_handle,
					author_name = if type(note.n) == "string" then note.n else config.player_name,
					text = clip(note.t, 140),
					likes = 0,
					timestamp = if type(note.s) == "number" then note.s else 0,
					timestamp_text = nil,
					verified = false,
					is_player = true,
				})
			end
		end
	end
	rec.comment_count = #rec.comments
end

local function fill_comments(rec: PostRec, raw: any, fire: boolean)
	if type(raw) ~= "table" then
		return
	end
	for _, item in raw :: { any } do
		if #rec.comments >= MAX_COMMENTS then
			break
		end
		local comment = normalize_comment(item, false)
		if comment ~= nil then
			local replaced = false
			for i, existing in rec.comments do
				if existing.id == comment.id then
					rec.comments[i] = comment
					replaced = true
					break
				end
			end
			if not replaced then
				table.insert(rec.comments, comment)
				if fire and type(rec.on_comment) == "function" then
					pcall(rec.on_comment, copy_comment(comment), post_handle(rec))
				end
			end
		end
	end
	rec.comment_count = #rec.comments
end

add_comment = function(rec: PostRec, spec: any, fire: boolean): (SocialComment?, string?)
	if rec.dead then
		return nil, "removed"
	end
	local comment = normalize_comment(spec, fire and type(spec) == "table" and spec.is_player == true)
	if comment == nil then
		return nil, "text required"
	end
	if not rec.mine then
		bus_emit({
			kind = "action",
			owner = owner_id(),
			to = rec.owner,
			action = "comment",
			post_id = rec.id,
			text = comment.text,
			author_id = comment.author_id,
			author_handle = comment.author_handle,
			author_name = comment.author_name,
		})
		return copy_comment(comment), nil
	end
	local replaced = false
	for i, existing in rec.comments do
		if existing.id == comment.id then
			rec.comments[i] = comment
			replaced = true
			break
		end
	end
	if not replaced then
		if #rec.comments >= MAX_COMMENTS then
			table.remove(rec.comments, 1)
		end
		table.insert(rec.comments, comment)
	end
	rec.comment_count = #rec.comments
	local copy = copy_comment(comment)
	if fire and type(rec.on_comment) == "function" then
		pcall(rec.on_comment, copy, post_handle(rec))
	end
	save_persist()
	publish_post(rec)
	return copy, nil
end

set_like = function(rec: PostRec, on: boolean): boolean
	if rec.dead then
		return false
	end
	if type(on) ~= "boolean" then
		return false
	end
	if rec.liked == on then
		return true
	end
	rec.liked = on
	if on then
		rec.likes += 1
	else
		rec.likes = math.max(0, rec.likes - 1)
	end
	nav.flash = 0.28
	nav.flash_key = rec_key(rec.owner, rec.id)
	if rec.mine then
		if type(rec.on_like) == "function" then
			pcall(rec.on_like, on, post_handle(rec))
		end
		save_persist()
		publish_post(rec)
	else
		bus_emit({
			kind = "action",
			owner = owner_id(),
			to = rec.owner,
			action = "like",
			post_id = rec.id,
			liked = on,
		})
	end
	return true
end

local function set_saved(rec: PostRec, on: boolean): boolean
	if rec.dead or type(on) ~= "boolean" then
		return false
	end
	rec.saved = on
	local key = rec_key(rec.owner, rec.id)
	if on then
		saved_overlay[key] = true
	else
		saved_overlay[key] = nil
	end
	save_persist()
	return true
end

function PostMethods.like(self: any, on: any): boolean
	local rec = post_rec_of[self]
	if rec == nil then
		return false
	end
	return set_like(rec, on)
end

function PostMethods.save(self: any, on: any): boolean
	local rec = post_rec_of[self]
	if rec == nil then
		return false
	end
	return set_saved(rec, on)
end

function PostMethods.add_comment(self: any, spec: any): (SocialComment?, string?)
	local rec = post_rec_of[self]
	if rec == nil then
		return nil, "removed"
	end
	local fire = true
	if type(spec) == "table" and spec.is_player == nil then
		fire = true
	end
	return add_comment(rec, spec, fire)
end

function PostMethods.get_comments(self: any): { SocialComment }
	local rec = post_rec_of[self]
	if rec == nil or rec.dead then
		return {}
	end
	return copy_comments(rec)
end

function PostMethods.remove(self: any): boolean
	local rec = post_rec_of[self]
	if rec == nil or rec.dead or not rec.mine then
		return false
	end
	rec.dead = true
	post_recs[rec_key(rec.owner, rec.id)] = nil
	bus_emit({ kind = "post_del", owner = rec.owner, id = rec.id })
	save_persist()
	return true
end

function ProfileMethods.post(self: any, spec: any): (any, string?)
	local rec = profile_rec_of[self]
	if rec == nil or rec.dead or not rec.mine then
		return nil, "removed"
	end
	if type(spec) ~= "table" then
		return nil, "bad spec"
	end
	local copy = table.clone(spec)
	copy.profile_id = rec.id
	return create_post(copy)
end

function ProfileMethods.set_followers(self: any, followers: any, following: any): boolean
	local rec = profile_rec_of[self]
	if rec == nil or rec.dead or not rec.mine then
		return false
	end
	local next_followers = finite_nonneg(followers)
	if next_followers == nil then
		return false
	end
	local next_following: number? = nil
	if following ~= nil then
		next_following = finite_nonneg(following)
		if next_following == nil then
			return false
		end
	end
	rec.followers = math.floor(next_followers)
	if next_following ~= nil then
		rec.following = math.floor(next_following)
	end
	save_persist()
	publish_profile(rec)
	return true
end

function ProfileMethods.link_contact(self: any, contact_id: any): boolean
	local rec = profile_rec_of[self]
	if rec == nil or rec.dead or not rec.mine then
		return false
	end
	if contact_id == nil then
		rec.contact_id = nil
		publish_profile(rec)
		return true
	end
	if type(contact_id) ~= "number" or contact_id ~= contact_id or contact_id < 1 or contact_id ~= math.floor(contact_id) or contact_id > 1e9 then
		return false
	end
	rec.contact_id = contact_id
	publish_profile(rec)
	return true
end

function ProfileMethods.set_followed(self: any, on: any): boolean
	local rec = profile_rec_of[self]
	if rec == nil or rec.dead or type(on) ~= "boolean" then
		return false
	end
	rec.followed = on
	follow_overlay[rec_key(rec.owner, rec.id)] = on
	if rec.mine then
		save_persist()
		publish_profile(rec)
	else
		save_persist()
	end
	return true
end

function ProfileMethods.remove(self: any): boolean
	local rec = profile_rec_of[self]
	if rec == nil or rec.dead or not rec.mine then
		return false
	end
	local drop: { string } = {}
	for key, post in post_recs do
		if post.owner == rec.owner and post.profile_id == rec.id and not post.dead then
			post.dead = true
			table.insert(drop, key)
			bus_emit({ kind = "post_del", owner = post.owner, id = post.id })
		end
	end
	for _, key in drop do
		post_recs[key] = nil
	end
	rec.dead = true
	profile_recs[rec_key(rec.owner, rec.id)] = nil
	bus_emit({ kind = "profile_del", owner = rec.owner, id = rec.id })
	save_persist()
	return true
end

create_profile = function(spec: any): (any, string?)
	if type(spec) ~= "table" then
		return nil, "bad spec"
	end
	local id = valid_id(spec.id)
	local handle = valid_handle(spec.handle)
	local name = trim(clip(spec.name, 48))
	if id == nil then
		return nil, "id required"
	end
	if handle == nil then
		return nil, "handle required"
	end
	if name == "" then
		return nil, "name required"
	end
	local owner = owner_id()
	current_owner = owner
	local key = rec_key(owner, id)
	local rec = profile_recs[key]
	local created = rec == nil or rec.dead or not rec.mine
	if rec == nil or rec.dead then
		rec = blank_profile(owner, id)
		profile_recs[key] = rec
	end
	rec.dead = false
	rec.mine = true
	rec.owner = owner
	rec.id = id
	rec.handle = handle
	rec.name = name
	if created or spec.bio ~= nil then
		rec.bio = clip(spec.bio, 160)
	end
	if created or spec.avatar ~= nil then
		rec.avatar = if type(spec.avatar) == "string" and spec.avatar ~= "" then clip(spec.avatar, 180) else nil
	end
	if created or spec.banner ~= nil then
		rec.banner = if type(spec.banner) == "string" and spec.banner ~= "" then clip(spec.banner, 180) else nil
	end
	if created or spec.verified ~= nil then
		rec.verified = spec.verified == true
	end
	if created or spec.followers ~= nil then
		local followers = finite_nonneg(spec.followers)
		rec.followers = if followers ~= nil then math.floor(followers) else 0
	end
	if created or spec.following ~= nil then
		local following = finite_nonneg(spec.following)
		rec.following = if following ~= nil then math.floor(following) else 0
	end
	if spec.contact_id == nil and created then
		rec.contact_id = nil
	elseif spec.contact_id ~= nil then
		local contact = spec.contact_id
		if type(contact) == "number" and contact == contact and contact >= 1 and contact == math.floor(contact) then
			rec.contact_id = contact
		elseif created then
			rec.contact_id = nil
		end
	end
	if created then
		rec.followed = spec.followed ~= false
		restore_new_profile(rec)
	elseif type(spec.followed) == "boolean" then
		rec.followed = spec.followed
	end
	follow_overlay[key] = rec.followed
	if type(spec.on_call) == "function" then
		rec.on_call = spec.on_call
	end
	if type(spec.on_text) == "function" then
		rec.on_text = spec.on_text
	end
	publish_profile(rec)
	save_persist()
	return profile_handle(rec), nil
end

create_post = function(spec: any): (any, string?)
	if type(spec) ~= "table" then
		return nil, "bad spec"
	end
	local caption = trim(clip(spec.caption, 280))
	if caption == "" then
		return nil, "caption required"
	end
	local owner = owner_id()
	current_owner = owner
	local profile_id = valid_id(spec.profile_id)
	if profile_id == nil then
		local author_id = valid_id(spec.author_id) or valid_handle(spec.author_handle)
		local author_name = trim(clip(spec.author_name, 48))
		local author_handle = valid_handle(spec.author_handle) or author_id
		if author_id ~= nil and author_handle ~= nil and author_name ~= "" then
			if profile_recs[rec_key(owner, author_id)] == nil then
				create_profile({
					id = author_id,
					handle = author_handle,
					name = author_name,
				})
			end
			profile_id = author_id
		end
	end
	if profile_id == nil then
		return nil, "profile required"
	end
	if profile_recs[rec_key(owner, profile_id)] == nil then
		return nil, "unknown profile"
	end
	local id = valid_id(spec.id)
	local existing: PostRec? = nil
	if id ~= nil then
		existing = post_recs[rec_key(owner, id)]
	end
	local created = existing == nil or existing.dead
	local rec = existing
	if rec == nil or rec.dead then
		next_seq += 1
		if id == nil then
			id = "p" .. tostring(next_seq)
		end
		rec = blank_post(owner, id, profile_id)
		rec.seq = next_seq
		post_recs[rec_key(owner, id)] = rec
	end
	rec.dead = false
	rec.mine = true
	rec.owner = owner
	rec.profile_id = profile_id
	rec.caption = caption
	if created or spec.image ~= nil then
		rec.image = if type(spec.image) == "string" and spec.image ~= "" then clip(spec.image, 180) else nil
	end
	if created or spec.image_uv ~= nil then
		rec.image_uv = parse_uv(spec.image_uv)
	end
	if created or spec.location ~= nil then
		local location = trim(clip(spec.location, 48))
		rec.location = if location ~= "" then location else nil
	end
	if type(spec.timestamp) == "number" and spec.timestamp == spec.timestamp and spec.timestamp ~= math.huge then
		rec.timestamp = spec.timestamp
		rec.timestamp_text = nil
	elseif type(spec.timestamp) == "string" and spec.timestamp ~= "" then
		rec.timestamp = 0
		rec.timestamp_text = clip(spec.timestamp, 32)
	elseif created then
		rec.timestamp = now_seconds()
		rec.timestamp_text = nil
	end
	if created or spec.likes ~= nil then
		local likes = finite_nonneg(spec.likes)
		rec.likes = if likes ~= nil then math.floor(likes) else 0
	end
	if created or spec.liked ~= nil then
		rec.liked = spec.liked == true
	end
	if created or spec.saved ~= nil then
		if spec.saved == true then
			set_saved(rec, true)
		elseif spec.saved == false then
			set_saved(rec, false)
		end
	end
	if created or spec.reply_choices ~= nil then
		rec.reply_choices = parse_string_list(spec.reply_choices, MAX_REPLIES, 80)
	end
	if created or spec.tags ~= nil then
		rec.tags = parse_string_list(spec.tags, MAX_TAGS, 24)
	end
	if type(spec.on_like) == "function" then
		rec.on_like = spec.on_like
	end
	if type(spec.on_comment) == "function" then
		rec.on_comment = spec.on_comment
	end
	if spec.comments ~= nil then
		rec.comments = {}
		fill_comments(rec, spec.comments, false)
	elseif created then
		rec.comments = {}
		rec.comment_count = 0
	end
	if created then
		restore_new_post(rec)
	end
	rec.comment_count = math.max(rec.comment_count, #rec.comments)
	publish_post(rec)
	save_persist()
	return post_handle(rec), nil
end

local function is_host(): boolean
	if not mounted then
		return false
	end
	local me = owner_id()
	local best = me
	for id, on in hosts do
		if on and id < best then
			best = id
		end
	end
	return best == me
end

local function current_tab(): TabSpec
	local tabs = config.tabs
	local i = nav.tab
	if i < 1 or i > #tabs then
		i = 1
	end
	return tabs[i]
end

local function profile_of(rec: PostRec): ProfileRec?
	return profile_recs[rec_key(rec.owner, rec.profile_id)]
end

local function post_matches(rec: PostRec, tab: TabSpec): boolean
	if tab.kind == "following" then
		local profile = profile_of(rec)
		return profile ~= nil and profile.followed and not profile.dead
	end
	if tab.kind == "saved" then
		return rec.saved
	end
	if tab.kind == "tag" then
		local tag = tab.tag or tab.id
		for _, item in rec.tags do
			if item == tag then
				return true
			end
		end
		return false
	end
	return true
end

local function resolve_query(q: string?): TabSpec
	if q == nil or q == "" then
		return current_tab()
	end
	local lowered = string.lower(q)
	for _, tab in config.tabs do
		if tab.id == q or tab.kind == q or tab.tag == q or string.lower(tab.label) == lowered then
			return tab
		end
	end
	return { id = q, label = q, kind = "tag", tag = q }
end

local function posts_for_tab(tab: TabSpec): { PostRec }
	local list: { PostRec } = {}
	for _, rec in post_recs do
		if not rec.dead and post_matches(rec, tab) then
			table.insert(list, rec)
		end
	end
	table.sort(list, function(a: PostRec, b: PostRec): boolean
		if a.timestamp ~= b.timestamp then
			return a.timestamp > b.timestamp
		end
		return a.seq > b.seq
	end)
	return list
end

local function profile_posts(profile: ProfileRec): { PostRec }
	local list: { PostRec } = {}
	for _, rec in post_recs do
		if not rec.dead and rec.owner == profile.owner and rec.profile_id == profile.id then
			table.insert(list, rec)
		end
	end
	table.sort(list, function(a: PostRec, b: PostRec): boolean
		if a.timestamp ~= b.timestamp then
			return a.timestamp > b.timestamp
		end
		return a.seq > b.seq
	end)
	return list
end

build_rows = function(): { SocialRow }
	local rows: { SocialRow } = {}
	if nav.view == "feed" then
		for _, rec in posts_for_tab(current_tab()) do
			table.insert(rows, {
				kind = "post",
				id = rec.id,
				label = rec.caption,
				key = rec_key(rec.owner, rec.id),
				index = #rows + 1,
			})
		end
	elseif nav.view == "post" and nav.post_key ~= nil then
		local rec = post_recs[nav.post_key]
		if rec ~= nil and not rec.dead then
			local key = nav.post_key
			table.insert(rows, { kind = "author", id = rec.profile_id, key = key, index = 1 })
			table.insert(rows, { kind = "like", id = rec.id, key = key, index = 2 })
			for i, comment in rec.comments do
				table.insert(rows, {
					kind = "comment",
					id = comment.id,
					label = comment.author_name,
					text = comment.text,
					key = key,
					index = #rows + 1,
				})
			end
			for i, choice in rec.reply_choices do
				table.insert(rows, {
					kind = "reply",
					id = rec.id,
					text = choice,
					label = choice,
					key = key,
					index = #rows + 1,
				})
			end
			table.insert(rows, { kind = "write", id = rec.id, label = "Add comment", key = key, index = #rows + 1 })
		end
	elseif nav.view == "profile" and nav.profile_key ~= nil then
		local profile = profile_recs[nav.profile_key]
		if profile ~= nil and not profile.dead then
			if profile.contact_id ~= nil then
				table.insert(rows, { kind = "call", id = profile.id, label = "Call", index = #rows + 1 })
				table.insert(rows, { kind = "message", id = profile.id, label = "Message", index = #rows + 1 })
			end
			for _, rec in profile_posts(profile) do
				table.insert(rows, {
					kind = "grid",
					id = rec.id,
					label = rec.caption,
					key = rec_key(rec.owner, rec.id),
					index = #rows + 1,
				})
			end
		end
	elseif nav.view == "compose" then
		table.insert(rows, { kind = "compose", label = "Post", index = 1 })
	end
	if #rows == 0 and nav.view ~= "compose" then
		table.insert(rows, { kind = "empty", label = "Nothing here yet", index = 1 })
	end
	return rows
end

local function clamp_index()
	local rows = build_rows()
	if #rows < 1 then
		nav.index = 1
	elseif nav.index > #rows then
		nav.index = #rows
	elseif nav.index < 1 then
		nav.index = 1
	end
	if nav.tab > #config.tabs then
		nav.tab = 1
	elseif nav.tab < 1 then
		nav.tab = 1
	end
end

local function focused_post(): PostRec?
	clamp_index()
	local rows = build_rows()
	local row = rows[nav.index]
	if row ~= nil and type(row.key) == "string" then
		local rec = post_recs[row.key]
		if rec ~= nil and not rec.dead then
			return rec
		end
	end
	if nav.post_key ~= nil then
		local rec = post_recs[nav.post_key]
		if rec ~= nil and not rec.dead and (nav.view == "post" or nav.view == "compose") then
			return rec
		end
	end
	return nil
end

local function push_view(view: string)
	table.insert(nav.stack, {
		view = nav.view,
		index = nav.index,
		tab = nav.tab,
		part = nav.part,
		post_key = nav.post_key,
		profile_key = nav.profile_key,
		scroll = nav.scroll,
	})
	nav.view = view
	nav.index = 1
	nav.scroll = 1
	nav.detail_scroll = 1
	nav.part = "card"
end

go_back = function()
	local prev = table.remove(nav.stack)
	if prev == nil then
		if nav.view ~= "feed" then
			nav.view = "feed"
			nav.index = 1
			nav.part = "card"
			nav.compose = ""
			return
		end
		close_screen()
		return
	end
	nav.view = prev.view
	nav.index = prev.index
	nav.tab = prev.tab
	nav.part = prev.part
	nav.post_key = prev.post_key
	nav.profile_key = prev.profile_key
	nav.scroll = prev.scroll
	if nav.view ~= "compose" then
		nav.compose = ""
	end
end

open_post_view = function(rec: PostRec)
	push_view("post")
	nav.post_key = rec_key(rec.owner, rec.id)
end

open_profile_view = function(profile: ProfileRec)
	push_view("profile")
	nav.profile_key = rec_key(profile.owner, profile.id)
	nav.index = 1
end

local function do_contact(kind: string): boolean
	if nav.profile_key == nil then
		return false
	end
	local rec = profile_recs[nav.profile_key]
	if rec == nil or rec.dead or rec.contact_id == nil then
		return false
	end
	local payload = {
		contact_id = rec.contact_id,
		profile_id = rec.id,
		handle = rec.handle,
		name = rec.name,
		owner = rec.owner,
	}
	if kind == "call" then
		emit_named(EV_CALL, payload)
	else
		emit_named(EV_SMS, payload)
	end
	if rec.mine then
		local handle = profile_handle(rec)
		if kind == "call" and type(rec.on_call) == "function" then
			pcall(rec.on_call, handle)
		elseif kind == "text" and type(rec.on_text) == "function" then
			pcall(rec.on_text, handle)
		end
	else
		bus_emit({
			kind = "action",
			owner = owner_id(),
			to = rec.owner,
			action = if kind == "call" then "call" else "text",
			profile_id = rec.id,
		})
	end
	return true
end

local function submit_compose(): boolean
	if nav.view ~= "compose" or nav.post_key == nil then
		return false
	end
	local rec = post_recs[nav.post_key]
	if rec == nil or rec.dead then
		return false
	end
	local text = trim(nav.compose)
	if text == "" then
		return false
	end
	local comment = add_comment(rec, {
		text = text,
		is_player = true,
		author_id = config.player_id,
		author_handle = config.player_handle,
		author_name = config.player_name,
	}, true)
	if comment == nil then
		return false
	end
	nav.compose = ""
	go_back()
	return true
end

local function activate_row(): boolean
	clamp_index()
	local rows = build_rows()
	local row = rows[nav.index]
	if row == nil or row.kind == "empty" then
		return false
	end
	if nav.view == "feed" then
		local rec = focused_post()
		if rec == nil then
			return false
		end
		if nav.part == "author" then
			local profile = profile_of(rec)
			if profile == nil then
				return false
			end
			open_profile_view(profile)
			return true
		end
		open_post_view(rec)
		return true
	end
	if nav.view == "post" then
		local rec = if nav.post_key ~= nil then post_recs[nav.post_key] else nil
		if rec == nil or rec.dead then
			return false
		end
		if row.kind == "author" then
			local profile = profile_of(rec)
			if profile == nil then
				return false
			end
			open_profile_view(profile)
			return true
		elseif row.kind == "like" then
			return set_like(rec, not rec.liked)
		elseif row.kind == "reply" and type(row.text) == "string" then
			local comment = add_comment(rec, { text = row.text, is_player = true }, true)
			return comment ~= nil
		elseif row.kind == "write" then
			push_view("compose")
			nav.post_key = rec_key(rec.owner, rec.id)
			nav.compose = ""
			nav.kb_row = 1
			nav.kb_col = 1
			nav.shift = false
			return true
		end
		return false
	end
	if nav.view == "profile" then
		if row.kind == "call" then
			return do_contact("call")
		elseif row.kind == "message" then
			return do_contact("text")
		elseif row.kind == "grid" and type(row.key) == "string" then
			local rec = post_recs[row.key]
			if rec == nil then
				return false
			end
			open_post_view(rec)
			return true
		end
	end
	return false
end

local function move_index(delta: number)
	local rows = build_rows()
	if #rows == 0 then
		nav.index = 1
		return
	end
	local i = nav.index + math.floor(delta)
	if i < 1 then
		i = 1
	elseif i > #rows then
		i = #rows
	end
	nav.index = i
	if nav.view == "feed" and nav.part ~= "card" and nav.part ~= "author" then
		nav.part = "card"
	end
end

local function move_tab(delta: number)
	local n = #config.tabs
	if n < 1 then
		return
	end
	local i = nav.tab + math.floor(delta)
	if i < 1 then
		i = 1
	elseif i > n then
		i = n
	end
	nav.tab = i
	nav.index = 1
	nav.scroll = 1
	nav.part = "card"
end

local function apply_key(token: string)
	if token == "shift" then
		nav.shift = not nav.shift
		return
	end
	if token == "del" then
		if #nav.compose > 0 then
			nav.compose = string.sub(nav.compose, 1, #nav.compose - 1)
		end
		return
	end
	if token == "space" then
		if #nav.compose < 140 then
			nav.compose ..= " "
		end
		return
	end
	if token == "post" then
		submit_compose()
		return
	end
	if #token == 1 and #nav.compose < 140 then
		local ch = if nav.shift then string.upper(token) else token
		nav.compose ..= ch
	end
end

local function latched_axis(inp: any, name: string, latch: number): (number, number)
	if type(inp.pad_axis) ~= "function" then
		return 0, 0
	end
	local ok, value = pcall(inp.pad_axis, name)
	local v = if ok and type(value) == "number" then value else 0
	local zone = 0
	if v > 0.55 then
		zone = 1
	elseif v < -0.55 then
		zone = -1
	end
	if zone == 0 or zone == latch then
		return 0, if zone == 0 then 0 else latch
	end
	return zone, zone
end

local function poll_open_key(inp: any)
	if type(config.open_key) ~= "string" or config.open_key == "" or type(inp.just_pressed) ~= "function" then
		return
	end
	local ok, pressed = pcall(inp.just_pressed, config.open_key)
	if not ok or pressed ~= true then
		return
	end
	if nav.open then
		close_screen()
	elseif is_host() then
		nav.open = true
		nav.from_tile = false
		nav.saw_phone = false
		nav.view = "feed"
		nav.stack = {}
	end
end

local function phone_live_and_closed(): boolean
	local gui = (vise :: any).gameui
	if type(gui) ~= "table" or type(gui.available) ~= "function" then
		return false
	end
	local ok_av, avail = pcall(gui.available)
	if not ok_av or avail ~= true then
		return false
	end
	local phone = gui.phone
	if type(phone) ~= "table" or type(phone.is_open) ~= "function" then
		return false
	end
	local ok_open, is_open = pcall(phone.is_open)
	return ok_open and is_open == false
end

local function handle_input(dt: number)
	local inp = (vise :: any).input
	if type(inp) ~= "table" then
		return
	end
	poll_open_key(inp)
	if not nav.open or phone_live_and_closed() then
		return
	end
	local function down_key(name: string): boolean
		return type(inp.just_pressed) == "function" and inp.just_pressed(name) == true
	end
	local function held_key(name: string): boolean
		return type(inp.is_down) == "function" and inp.is_down(name) == true
	end
	local function down_pad(name: string): boolean
		return type(inp.pad_just_pressed) == "function" and inp.pad_just_pressed(name) == true
	end
	local function held_pad(name: string): boolean
		return type(inp.pad_is_down) == "function" and inp.pad_is_down(name) == true
	end

	if nav.view == "compose" then
		if down_key("ESCAPE") or down_pad("B") then
			nav.compose = ""
			go_back()
			return
		end
		if down_key("ENTER") or down_key("RETURN") then
			submit_compose()
			return
		end
		if down_key("BACKSPACE") or down_key("BACK") then
			apply_key("del")
		end
		local shift_held = held_key("SHIFT") or held_key("LSHIFT")
		local letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZ"
		for i = 1, 26 do
			local ch = string.sub(letters, i, i)
			if down_key(ch) then
				local out = if shift_held or nav.shift then ch else string.lower(ch)
				if #nav.compose < 140 then
					nav.compose ..= out
				end
			end
		end
		local digits = "0123456789"
		for i = 1, 10 do
			local ch = string.sub(digits, i, i)
			if down_key(ch) and #nav.compose < 140 then
				nav.compose ..= ch
			end
		end
		if down_key("SPACE") and #nav.compose < 140 then
			nav.compose ..= " "
		end
		if down_key("MINUS") and #nav.compose < 140 then
			nav.compose ..= "-"
		end
		if down_key("PERIOD") and #nav.compose < 140 then
			nav.compose ..= "."
		end
		local vzone, next_y = latched_axis(inp, "LY", axis_latch_y)
		axis_latch_y = next_y
		local hzone, next_x = latched_axis(inp, "LX", axis_latch_x)
		axis_latch_x = next_x
		local v = 0
		if down_key("UP") or down_pad("DPAD_UP") or vzone > 0 then
			v = -1
		elseif down_key("DOWN") or down_pad("DPAD_DOWN") or vzone < 0 then
			v = 1
		end
		local h = 0
		if down_key("LEFT") or down_pad("DPAD_LEFT") or hzone < 0 then
			h = -1
		elseif down_key("RIGHT") or down_pad("DPAD_RIGHT") or hzone > 0 then
			h = 1
		end
		if v ~= 0 then
			nav.kb_row = math.clamp(nav.kb_row + v, 1, #KEY_ROWS)
			local row = KEY_ROWS[nav.kb_row]
			if nav.kb_col > #row then
				nav.kb_col = #row
			end
		end
		if h ~= 0 then
			local row = KEY_ROWS[nav.kb_row]
			nav.kb_col = math.clamp(nav.kb_col + h, 1, #row)
		end
		if down_key("SPACE") == false and (down_pad("A") or down_key("SPACE") == nil) then
			-- pad A types the highlighted key; SPACE is already consumed above
		end
		if down_pad("A") then
			local row = KEY_ROWS[nav.kb_row]
			local token = row[nav.kb_col]
			if token ~= nil then
				apply_key(token)
			end
		end
		return
	end

	if down_key("ESCAPE") or down_key("BACKSPACE") or down_key("BACK") or down_pad("B") then
		go_back()
		return
	end
	if down_key("ENTER") or down_key("RETURN") or down_pad("A") then
		activate_row()
		return
	end
	if down_pad("X") or down_key("X") then
		local rec = focused_post()
		if rec ~= nil then
			set_like(rec, not rec.liked)
		end
		return
	end
	if down_pad("Y") or down_key("Y") then
		local rec = focused_post()
		if rec ~= nil then
			set_saved(rec, not rec.saved)
		end
		return
	end
	if nav.view == "feed" and (down_pad("LB") or down_pad("RB")) then
		move_tab(if down_pad("RB") then 1 else -1)
		return
	end

	local vzone, next_y = latched_axis(inp, "LY", axis_latch_y)
	axis_latch_y = next_y
	local hzone, next_x = latched_axis(inp, "LX", axis_latch_x)
	axis_latch_x = next_x
	local v_edge = 0
	if down_key("UP") or down_pad("DPAD_UP") or vzone > 0 then
		v_edge = -1
	elseif down_key("DOWN") or down_pad("DPAD_DOWN") or vzone < 0 then
		v_edge = 1
	end
	local h_edge = 0
	if down_key("LEFT") or down_pad("DPAD_LEFT") or hzone < 0 then
		h_edge = -1
	elseif down_key("RIGHT") or down_pad("DPAD_RIGHT") or hzone > 0 then
		h_edge = 1
	end
	if v_edge ~= 0 then
		hold_dir = v_edge
		hold_time = 0
		hold_next = 0.38
		move_index(v_edge)
	else
		local held_up = held_key("UP") or held_pad("DPAD_UP")
		local held_down = held_key("DOWN") or held_pad("DPAD_DOWN")
		local dir = 0
		if held_up and not held_down then
			dir = -1
		elseif held_down and not held_up then
			dir = 1
		end
		if dir == 0 or dir ~= hold_dir then
			hold_dir = dir
			hold_time = 0
			hold_next = 0.38
		else
			hold_time += dt
			if hold_time >= hold_next then
				hold_next = hold_time + 0.16
				move_index(dir)
			end
		end
	end
	if h_edge ~= 0 then
		hold_hdir = h_edge
		hold_htime = 0
		hold_hnext = 0.38
		if nav.view == "feed" then
			if h_edge < 0 then
				if nav.part == "card" then
					nav.part = "author"
				else
					move_tab(-1)
				end
			else
				if nav.part == "author" then
					nav.part = "card"
				else
					move_tab(1)
				end
			end
		else
			move_index(h_edge)
		end
	end
end

close_screen = function()
	nav.open = false
	nav.from_tile = false
	nav.saw_phone = false
	nav.view = "feed"
	nav.stack = {}
	nav.compose = ""
	nav.index = 1
	nav.part = "card"
	nav.scroll = 1
end

local function release_tile()
	if tile_id == nil then
		return
	end
	local gui = (vise :: any).gameui
	if type(gui) == "table" and type(gui.phone) == "table" and type(gui.phone.app_remove) == "function" then
		pcall(gui.phone.app_remove, tile_id)
	end
	tile_id = nil
	tile_cooldown = 0
end

local function sync_overlay(active: boolean)
	local gui = (vise :: any).gameui
	if type(gui) ~= "table" or type(gui.phone) ~= "table" or type(gui.phone.overlay_set) ~= "function" then
		overlay_on = false
		return
	end
	if active == overlay_on then
		return
	end
	local label = config.title
	if #label > 63 then
		label = string.sub(label, 1, 63)
	end
	local ok = pcall(gui.phone.overlay_set, OVERLAY_TOKEN, active, label)
	if ok then
		overlay_on = active
	end
end

local function service_phone(dt: number)
	local gui = (vise :: any).gameui
	if type(gui) ~= "table" or type(gui.phone) ~= "table" then
		return
	end
	local phone = gui.phone
	if not is_host() then
		release_tile()
		if nav.open then
			close_screen()
		end
		sync_overlay(false)
		return
	end
	local avail = false
	if type(gui.available) == "function" then
		local ok, value = pcall(gui.available)
		avail = ok and value == true
	end
	if not avail then
		return
	end
	if tile_id == nil then
		tile_cooldown -= dt
		if tile_cooldown <= 0 then
			tile_cooldown = 1
			local icon = config.icon_key
			if type(config.icon_path) == "string" and config.icon_path ~= "" and type(gui.picture_load) == "function" then
				local ok, key = pcall(gui.picture_load, config.icon_path)
				if ok and (type(key) == "string" or type(key) == "number") then
					icon = key
				end
			end
			if type(phone.app_add) == "function" then
				local label = config.title
				if #label > 63 then
					label = string.sub(label, 1, 63)
				end
				local ok, id = pcall(phone.app_add, TILE_NAME, label, icon)
				if ok and type(id) == "number" then
					tile_id = id
				elseif not tile_logged then
					tile_logged = true
					log("social feed tile pending")
				end
			end
		end
	end
	if tile_id ~= nil and type(phone.app_poll) == "function" then
		local ok, polled = pcall(phone.app_poll, tile_id)
		if ok and type(polled) == "number" and polled ~= 0 and polled == tile_id and not nav.open then
			nav.open = true
			nav.from_tile = true
			nav.saw_phone = false
			nav.view = "feed"
			nav.index = 1
			nav.part = "card"
			nav.stack = {}
		end
	end
	if nav.open and nav.from_tile and type(phone.is_open) == "function" then
		local ok, open_now = pcall(phone.is_open)
		if ok and open_now == true then
			nav.saw_phone = true
		elseif ok and open_now == false and nav.saw_phone then
			close_screen()
		end
	end
	sync_overlay(nav.open)
end

local function service_font()
	if type(config.font_path) ~= "string" or config.font_path == "" then
		loaded_font = nil
		loaded_font_path = nil
		return
	end
	if loaded_font_path == config.font_path and loaded_font ~= nil then
		return
	end
	local ui = (vise :: any).ui
	if type(ui) ~= "table" or type(ui.load_font) ~= "function" then
		return
	end
	local size = 18
	if config.font_sizes ~= nil and type(config.font_sizes.body) == "number" then
		size = config.font_sizes.body :: number
	end
	size = math.clamp(math.floor(size * config.font_scale), 6, 128)
	local ok, id = pcall(ui.load_font, config.font_path, size)
	if ok and type(id) == "number" then
		loaded_font = id
		loaded_font_path = config.font_path
	end
end

local function screen_pixels(): (number, number, number, number)
	local vw, vh = 1920, 1080
	local ui = (vise :: any).ui
	if type(ui) == "table" and type(ui.viewport_size) == "function" then
		local ok, w, h = pcall(ui.viewport_size)
		if ok and type(w) == "number" and type(h) == "number" and w >= 64 and h >= 64 then
			vw, vh = w, h
		end
	end
	local x, y, rw, rh = DEFAULT_RECT.x, DEFAULT_RECT.y, DEFAULT_RECT.w, DEFAULT_RECT.h
	local gui = (vise :: any).gameui
	if type(gui) == "table" and type(gui.phone) == "table" and type(gui.phone.screen_rect) == "function" then
		local ok, sx, sy, sw, sh = pcall(gui.phone.screen_rect)
		if ok and type(sx) == "number" and type(sy) == "number" and type(sw) == "number" and type(sh) == "number" and sw > 0 and sh > 0 then
			x, y, rw, rh = sx, sy, sw, sh
		end
	end
	return math.floor(x * vw), math.floor(y * vh), math.max(64, math.floor(rw * vw)), math.max(96, math.floor(rh * vh))
end

local function text_width(ui: any, text: string): number
	if type(ui.measure_text) == "function" then
		local ok, w = pcall(ui.measure_text, text)
		if ok and type(w) == "number" and w > 0 then
			return w
		end
	end
	return math.max(1, #text * 7)
end

local function fit_text(ui: any, text: string, max_w: number): string
	if text == "" or max_w <= 8 then
		return ""
	end
	if text_width(ui, text) <= max_w then
		return text
	end
	local lo, hi = 1, #text
	while lo < hi do
		local mid = math.floor((lo + hi + 1) / 2)
		if text_width(ui, string.sub(text, 1, mid) .. "...") <= max_w then
			lo = mid
		else
			hi = mid - 1
		end
	end
	if lo < 1 then
		return ""
	end
	return string.sub(text, 1, lo) .. "..."
end

local function ago(rec: PostRec): string
	if rec.timestamp_text ~= nil and rec.timestamp_text ~= "" then
		return rec.timestamp_text
	end
	if rec.timestamp <= 0 then
		return ""
	end
	local delta = now_seconds() - rec.timestamp
	if delta < 60 then
		return "now"
	elseif delta < 3600 then
		return tostring(math.floor(delta / 60)) .. "m"
	elseif delta < 86400 then
		return tostring(math.floor(delta / 3600)) .. "h"
	end
	return tostring(math.floor(delta / 86400)) .. "d"
end

local function compact_n(n: number): string
	local v = math.max(0, math.floor(n))
	if v >= 1000000 then
		return string.format("%.1fm", v / 1000000)
	elseif v >= 1000 then
		return string.format("%.1fk", v / 1000)
	end
	return tostring(v)
end

local function initials(name: string): string
	local out = ""
	for word in string.gmatch(name, "%S+") do
		out ..= string.upper(string.sub(word, 1, 1))
		if #out >= 2 then
			break
		end
	end
	if out == "" then
		return "?"
	end
	return out
end

local function draw_verified(ui: any, x: number, y: number, s: number)
	ui.draw_rect(x, y, s, s, 0.25, 0.62, 0.95, 1, s)
	ui.draw_line(x + s * 0.22, y + s * 0.52, x + s * 0.42, y + s * 0.72, 1, 1, 1, 1, 1.5)
	ui.draw_line(x + s * 0.42, y + s * 0.72, x + s * 0.78, y + s * 0.28, 1, 1, 1, 1, 1.5)
end

local function draw_heart(ui: any, x: number, y: number, s: number, r: number, g: number, b: number, a: number)
	local u = s * 0.46
	ui.draw_rect(x, y + u * 0.25, u, u, r, g, b, a, u * 0.5)
	ui.draw_rect(x + u * 0.72, y + u * 0.25, u, u, r, g, b, a, u * 0.5)
	ui.draw_rect(x + u * 0.18, y + u * 0.62, u * 1.35, u, r, g, b, a, u * 0.35)
end

local function draw_scrim(ui: any, x: number, y: number, w: number, h: number)
	local bands = 5
	local band_h = math.max(1, h * 0.28 / bands)
	for i = 1, bands do
		local alpha = 0.10 + 0.12 * i
		ui.draw_rect(x, y + h - band_h * i, w, band_h + 1, 0.02, 0.03, 0.05, alpha, 0)
	end
end

local function draw_photo(ui: any, rec: PostRec, x: number, y: number, w: number, h: number)
	local drew = false
	if type(rec.image) == "string" and rec.image ~= "" and type(ui.draw_image) == "function" then
		local ok, res = pcall(ui.draw_image, rec.image, x, y, w, h, 1, 1, 1, 1)
		drew = ok and res == true
	end
	if not drew and rec.image_uv ~= nil and type(ui.draw_game_atlas) == "function" then
		local uv = rec.image_uv
		local ok, res = pcall(ui.draw_game_atlas, x, y, w, h, uv[1], uv[2], uv[3], uv[4], 1, 1, 1, 1)
		drew = ok and res == true
	end
	if not drew then
		ui.draw_rect(x, y, w, h, 0.11, 0.12, 0.16, 1, 0)
		local bands = 4
		local bh = h / bands
		for i = 1, bands do
			ui.draw_rect(x, y + (i - 1) * bh, w, bh + 1, 0.45, 0.16, 0.38, 0.08 + 0.05 * i, 0)
		end
		ui.draw_text(x + w * 0.5 - 18, y + h * 0.5 - 8, "PHOTO", 0.86, 0.88, 0.92, 0.7)
	end
	draw_scrim(ui, x, y, w, h)
end

local function draw_avatar(ui: any, profile: ProfileRec?, x: number, y: number, s: number)
	local accent = config.accent
	ui.draw_rect(x, y, s, s, accent[1], accent[2], accent[3], 1, s * 0.5)
	local drew = false
	if profile ~= nil and type(profile.avatar) == "string" and profile.avatar ~= "" and type(ui.draw_image) == "function" then
		local ok, res = pcall(ui.draw_image, profile.avatar, x, y, s, s, 1, 1, 1, 1)
		drew = ok and res == true
	end
	if not drew then
		local name = if profile ~= nil then profile.name else "?"
		ui.draw_text(x + s * 0.22, y + s * 0.28, initials(name), 1, 1, 1, 0.95)
	end
end

local function card_height(): number
	local scale = config.font_scale
	if config.card_style == "list" then
		return 96 * scale
	elseif config.card_style == "compact" then
		return 176 * scale
	end
	return 268 * scale
end

local function draw_card(ui: any, rec: PostRec, x: number, y: number, w: number, h: number, selected: boolean)
	local accent = config.accent
	ui.draw_rect(x, y, w, h, 0.09, 0.1, 0.13, 1, 10)
	local profile = profile_of(rec)
	local head_h = math.floor(h * 0.16)
	if head_h < 32 then
		head_h = 32
	end
	local avatar = math.min(28, head_h - 8)
	draw_avatar(ui, profile, x + 8, y + 6, avatar)
	local name = if profile ~= nil then profile.name else rec.profile_id
	local handle = if profile ~= nil then "@" .. profile.handle else "@" .. rec.profile_id
	ui.draw_text(x + 12 + avatar, y + 6, fit_text(ui, name, w * 0.55), 0.96, 0.97, 0.98, 1)
	if profile ~= nil and profile.verified then
		draw_verified(ui, x + w - 22, y + 8, 12)
	end
	ui.draw_text(x + 12 + avatar, y + 20, fit_text(ui, handle, w * 0.5), 0.62, 0.66, 0.74, 1)
	local photo_top = y + head_h
	local photo_h = 0
	if config.card_style ~= "list" then
		photo_h = if config.card_style == "compact" then math.floor(h * 0.42) else math.floor(h * 0.52)
		draw_photo(ui, rec, x, photo_top, w, photo_h)
		if rec.location ~= nil then
			ui.draw_rect(x + 8, photo_top + photo_h - 22, math.min(w - 16, 140), 16, 0.02, 0.02, 0.03, 0.55, 8)
			ui.draw_text(x + 12, photo_top + photo_h - 20, fit_text(ui, rec.location, 120), 0.95, 0.95, 0.97, 1)
		end
	end
	local meta_y = photo_top + photo_h + 4
	local heart_s = 14
	if nav.flash > 0 and nav.flash_key == rec_key(rec.owner, rec.id) then
		heart_s = 16
	end
	local hr, hg, hb = 0.55, 0.58, 0.64
	if rec.liked then
		hr, hg, hb = accent[1], accent[2], accent[3]
	end
	draw_heart(ui, x + 10, meta_y, heart_s, hr, hg, hb, 1)
	local meta = compact_n(rec.likes) .. "   " .. compact_n(rec.comment_count) .. " comments"
	local when = ago(rec)
	if when ~= "" then
		meta ..= "   " .. when
	end
	if rec.saved then
		meta ..= "   saved"
	end
	ui.draw_text(x + 32, meta_y, fit_text(ui, meta, w - 44), 0.9, 0.91, 0.94, 1)
	ui.draw_text(x + 10, meta_y + 16, fit_text(ui, rec.caption, w - 20), 0.94, 0.95, 0.97, 1)
	local shown = 0
	local line_y = meta_y + 32
	for _, comment in rec.comments do
		if shown >= config.max_visible_comments or line_y > y + h - 8 then
			break
		end
		local line = "@" .. comment.author_handle .. " " .. comment.text
		ui.draw_text(x + 10, line_y, fit_text(ui, line, w - 20), 0.62, 0.66, 0.74, 1)
		line_y += 14
		shown += 1
	end
	if selected then
		if nav.part == "author" then
			ui.draw_rect_outline(x + 4, y + 4, w - 8, head_h - 2, accent[1], accent[2], accent[3], 1, 8, 1.5)
		else
			ui.draw_rect_outline(x + 1, y + 1, w - 2, h - 2, accent[1], accent[2], accent[3], 1, 10, 1.5)
		end
	end
end

local function draw_tabs(ui: any, x: number, y: number, w: number, h: number)
	local accent = config.accent
	local n = #config.tabs
	if n < 1 then
		return
	end
	local window = math.max(1, math.floor(w / 78))
	local first = math.max(1, nav.tab - math.floor(window / 2))
	if first + window - 1 > n then
		first = math.max(1, n - window + 1)
	end
	local last = math.min(n, first + window - 1)
	local count = last - first + 1
	local chip_w = w / count
	for i = first, last do
		local tab = config.tabs[i]
		local cx = x + (i - first) * chip_w
		local hot = i == nav.tab
		if hot then
			ui.draw_rect(cx + 6, y + h - 3, chip_w - 12, 2, accent[1], accent[2], accent[3], 1, 1)
		end
		local color = if hot then 0.96 else 0.55
		ui.draw_text(cx + 8, y + 4, fit_text(ui, tab.label, chip_w - 16), color, color, color, 1)
	end
end

local function footer_for(view: string): string
	if view == "feed" then
		return "A Open   X Like   Y Save   B Close"
	elseif view == "compose" then
		return "A Key   Enter Post   B Cancel"
	elseif view == "profile" then
		return "A Select   B Back"
	end
	return "A Select   B Back"
end

local function draw_feed(ui: any, x: number, y: number, w: number, h: number)
	local rows = build_rows()
	local posts: { PostRec } = {}
	for _, row in rows do
		if row.kind == "post" and row.key ~= nil then
			local rec = post_recs[row.key]
			if rec ~= nil then
				table.insert(posts, rec)
			end
		end
	end
	if #posts == 0 then
		ui.draw_text(x + 16, y + 24, "No posts on this tab", 0.7, 0.73, 0.78, 1)
		return
	end
	local gap = 8
	local ch = card_height()
	local visible = math.max(1, math.floor((h + gap) / (ch + gap)))
	if nav.index < nav.scroll then
		nav.scroll = nav.index
	elseif nav.index >= nav.scroll + visible then
		nav.scroll = nav.index - visible + 1
	end
	if nav.scroll < 1 then
		nav.scroll = 1
	end
	local cursor = y
	for i = nav.scroll, math.min(#posts, nav.scroll + visible - 1) do
		draw_card(ui, posts[i], x + 8, cursor, w - 16, ch - 4, i == nav.index)
		cursor += ch + gap
		if cursor > y + h then
			break
		end
	end
end

local function draw_detail(ui: any, x: number, y: number, w: number, h: number)
	local rec = if nav.post_key ~= nil then post_recs[nav.post_key] else nil
	if rec == nil or rec.dead then
		ui.draw_text(x + 12, y + 12, "Post unavailable", 0.8, 0.82, 0.86, 1)
		return
	end
	local profile = profile_of(rec)
	local accent = config.accent
	draw_avatar(ui, profile, x + 8, y + 6, 28)
	local name = if profile ~= nil then profile.name else rec.profile_id
	ui.draw_text(x + 42, y + 6, fit_text(ui, name, w - 70), 0.96, 0.97, 0.98, 1)
	ui.draw_text(x + 42, y + 20, fit_text(ui, "@" .. (if profile ~= nil then profile.handle else rec.profile_id), w - 70), 0.62, 0.66, 0.74, 1)
	if profile ~= nil and profile.verified then
		draw_verified(ui, x + w - 24, y + 8, 12)
	end
	local photo_h = math.min(150, math.floor(h * 0.34))
	if config.card_style == "list" then
		photo_h = math.min(72, photo_h)
	end
	draw_photo(ui, rec, x, y + 40, w, photo_h)
	local meta_y = y + 44 + photo_h
	local rows = build_rows()
	local like_hot = false
	local author_hot = false
	for _, row in rows do
		if row.index == nav.index and row.kind == "like" then
			like_hot = true
		elseif row.index == nav.index and row.kind == "author" then
			author_hot = true
		end
	end
	if author_hot then
		ui.draw_rect_outline(x + 4, y + 4, w - 8, 32, accent[1], accent[2], accent[3], 1, 8, 1.5)
	end
	local hr, hg, hb = 0.55, 0.58, 0.64
	if rec.liked then
		hr, hg, hb = accent[1], accent[2], accent[3]
	end
	draw_heart(ui, x + 10, meta_y, if nav.flash > 0 and nav.flash_key == nav.post_key then 16 else 14, hr, hg, hb, 1)
	ui.draw_text(x + 32, meta_y, fit_text(ui, compact_n(rec.likes) .. " likes   " .. compact_n(rec.comment_count) .. " comments", w - 48), 0.92, 0.93, 0.96, 1)
	if like_hot then
		ui.draw_rect_outline(x + 6, meta_y - 2, w - 12, 18, accent[1], accent[2], accent[3], 1, 6, 1.5)
	end
	ui.draw_text(x + 10, meta_y + 18, fit_text(ui, rec.caption, w - 20), 0.95, 0.96, 0.98, 1)
	local list_y = meta_y + 40
	local list_h = y + h - list_y
	if list_h < 20 then
		return
	end
	ui.push_clip_rect(x, list_y, w, list_h)
	local ok, err = pcall(function()
		local cursor = list_y - math.max(0, nav.detail_scroll - 1)
		local selected_y: number? = nil
		for _, row in rows do
			if row.kind == "comment" or row.kind == "reply" or row.kind == "write" then
				local hot = row.index == nav.index
				local label = if row.kind == "comment"
					then "@" .. (row.label or "") .. "  " .. (row.text or "")
					elseif row.kind == "reply" then "Reply: " .. (row.text or "")
					else "Add a comment"
				if row.kind == "comment" then
					label = "@" .. (row.label or "") .. "  " .. (row.text or "")
				end
				if hot then
					ui.draw_rect(x + 6, cursor - 2, w - 12, 18, accent[1], accent[2], accent[3], 0.28, 6)
					selected_y = cursor
				end
				local cr, cg, cb = 0.82, 0.84, 0.88
				if row.kind ~= "comment" then
					cr, cg, cb = accent[1], accent[2], accent[3]
				end
				ui.draw_text(x + 10, cursor, fit_text(ui, label, w - 24), cr, cg, cb, 1)
				cursor += 20
			end
		end
		if selected_y ~= nil and selected_y > list_y + list_h - 20 then
			nav.detail_scroll = math.min(2000, nav.detail_scroll + 20)
		elseif selected_y ~= nil and selected_y < list_y then
			nav.detail_scroll = math.max(1, nav.detail_scroll - 20)
		end
	end)
	ui.pop_clip_rect()
	if not ok then
		error(err, 0)
	end
end

local function draw_profile(ui: any, x: number, y: number, w: number, h: number)
	local profile = if nav.profile_key ~= nil then profile_recs[nav.profile_key] else nil
	if profile == nil or profile.dead then
		ui.draw_text(x + 12, y + 12, "Profile unavailable", 0.8, 0.82, 0.86, 1)
		return
	end
	local accent = config.accent
	local banner_h = math.min(78, math.floor(h * 0.18))
	local drew = false
	if type(profile.banner) == "string" and profile.banner ~= "" and type(ui.draw_image) == "function" then
		local ok, res = pcall(ui.draw_image, profile.banner, x, y, w, banner_h, 1, 1, 1, 1)
		drew = ok and res == true
	end
	if not drew then
		ui.draw_rect(x, y, w, banner_h, accent[1] * 0.35, accent[2] * 0.25, accent[3] * 0.4, 1, 0)
		draw_scrim(ui, x, y, w, banner_h)
	end
	draw_avatar(ui, profile, x + 12, y + banner_h - 16, 42)
	local name_y = y + banner_h + 30
	ui.draw_text(x + 12, name_y, fit_text(ui, profile.name, w - 40), 0.97, 0.97, 0.98, 1)
	if profile.verified then
		draw_verified(ui, x + w - 28, name_y, 14)
	end
	ui.draw_text(x + 12, name_y + 16, fit_text(ui, "@" .. profile.handle, w - 24), 0.62, 0.66, 0.74, 1)
	if profile.bio ~= "" then
		ui.draw_text(x + 12, name_y + 32, fit_text(ui, profile.bio, w - 24), 0.86, 0.88, 0.9, 1)
	end
	local posts = profile_posts(profile)
	local stats = compact_n(#posts) .. " posts   " .. compact_n(profile.followers) .. " followers   " .. compact_n(profile.following) .. " following"
	ui.draw_text(x + 12, name_y + 50, fit_text(ui, stats, w - 24), 0.9, 0.91, 0.94, 1)
	local list_y = name_y + 72
	local rows = build_rows()
	ui.push_clip_rect(x, list_y, w, math.max(1, y + h - list_y))
	local ok, err = pcall(function()
		local cursor = list_y
		for _, row in rows do
			local hot = row.index == nav.index
			if row.kind == "call" or row.kind == "message" then
				if hot then
					ui.draw_rect(x + 8, cursor, w - 16, 22, accent[1], accent[2], accent[3], 0.9, 8)
					ui.draw_text(x + 16, cursor + 3, row.label or "", 1, 1, 1, 1)
				else
					ui.draw_rect_outline(x + 8, cursor, w - 16, 22, accent[1], accent[2], accent[3], 1, 8, 1.25)
					ui.draw_text(x + 16, cursor + 3, row.label or "", accent[1], accent[2], accent[3], 1)
				end
				cursor += 28
			elseif row.kind == "grid" and row.key ~= nil then
				local rec = post_recs[row.key]
				if rec ~= nil then
					local cell = math.floor((w - 24) / 3)
					local col = 0
					local grid_index = 0
					for _, other in rows do
						if other.kind == "grid" then
							grid_index += 1
							if other.id == row.id and other.key == row.key then
								col = (grid_index - 1) % 3
								break
							end
						end
					end
					if col == 0 then
						-- row start already at cursor
					end
					local cx = x + 8 + col * (cell + 4)
					local cy = cursor
					draw_photo(ui, rec, cx, cy, cell, cell)
					if hot then
						ui.draw_rect_outline(cx, cy, cell, cell, accent[1], accent[2], accent[3], 1, 4, 1.5)
					end
					if col == 2 then
						cursor += cell + 6
					end
				end
			end
		end
	end)
	ui.pop_clip_rect()
	if not ok then
		error(err, 0)
	end
end

local function draw_compose(ui: any, x: number, y: number, w: number, h: number)
	local accent = config.accent
	ui.draw_rect(x + 8, y + 8, w - 16, 48, 0.1, 0.11, 0.14, 1, 8)
	local shown = if nav.compose == "" then "Write a comment" else nav.compose
	local color = if nav.compose == "" then 0.5 else 0.95
	ui.draw_text(x + 14, y + 18, fit_text(ui, shown, w - 36), color, color, color, 1)
	ui.draw_text(x + 14, y + 36, tostring(#nav.compose) .. "/140", 0.55, 0.58, 0.64, 1)
	local top = y + 64
	local key_h = math.max(16, math.floor((h - 72) / #KEY_ROWS) - 4)
	for r, row in KEY_ROWS do
		local key_w = (w - 16) / #row
		for c, token in row do
			local kx = x + 8 + (c - 1) * key_w
			local ky = top + (r - 1) * (key_h + 4)
			local hot = nav.kb_row == r and nav.kb_col == c
			if hot then
				ui.draw_rect(kx + 1, ky, key_w - 2, key_h, accent[1], accent[2], accent[3], 0.95, 6)
			else
				ui.draw_rect(kx + 1, ky, key_w - 2, key_h, 0.14, 0.15, 0.18, 1, 6)
			end
			local label = token
			if token == "shift" then
				label = if nav.shift then "ABC" else "abc"
			elseif token == "del" then
				label = "del"
			elseif token == "space" then
				label = "space"
			elseif token == "post" then
				label = "Post"
			elseif nav.shift then
				label = string.upper(token)
			end
			ui.draw_text(kx + 6, ky + 4, fit_text(ui, label, key_w - 10), 0.95, 0.96, 0.98, 1)
		end
	end
end

local function clock_text(): string
	local time_api = (vise :: any).time
	if type(time_api) == "table" and type(time_api.date) == "function" then
		local ok, text = pcall(time_api.date, "%H:%M")
		if ok and type(text) == "string" and text ~= "" then
			return text
		end
	end
	return "--:--"
end

local function draw_screen(ui: any, x: number, y: number, w: number, h: number)
	local bg = config.background
	local accent = config.accent
	local pushed_font = false
	if loaded_font ~= nil and type(ui.push_font) == "function" then
		local ok, pushed = pcall(ui.push_font, loaded_font)
		pushed_font = ok and pushed == true
	end
	ui.draw_rect(x, y, w, h, bg[1], bg[2], bg[3], bg[4], 22)
	local status_h = math.max(22, math.floor(h * 0.055))
	local tab_h = math.max(18, math.floor(h * 0.048))
	local footer_h = math.max(16, math.floor(h * 0.042))
	ui.draw_rect(x, y, w, status_h, 0.03, 0.03, 0.04, 1, 0)
	ui.draw_text(x + 12, y + 4, fit_text(ui, config.title, w * 0.62), 0.97, 0.97, 0.98, 1)
	local clock = clock_text()
	ui.draw_text(x + w - 12 - text_width(ui, clock), y + 4, clock, 0.75, 0.78, 0.82, 1)
	ui.draw_rect(x, y + status_h - 2, w, 2, accent[1], accent[2], accent[3], 1, 0)
	if nav.view == "feed" then
		draw_tabs(ui, x, y + status_h, w, tab_h)
	else
		local back_label = if nav.view == "profile" then "Profile" elseif nav.view == "compose" then "Comment" else "Post"
		ui.draw_text(x + 12, y + status_h + 4, back_label, 0.8, 0.82, 0.86, 1)
	end
	local body_y = y + status_h + (if nav.view == "feed" then tab_h else math.floor(tab_h * 0.7))
	local body_h = h - (body_y - y) - footer_h
	if body_h < 16 then
		body_h = 16
	end
	ui.push_clip_rect(x, body_y, w, body_h)
	local ok, err = pcall(function()
		if nav.view == "feed" then
			draw_feed(ui, x, body_y, w, body_h)
		elseif nav.view == "post" then
			draw_detail(ui, x, body_y, w, body_h)
		elseif nav.view == "profile" then
			draw_profile(ui, x, body_y, w, body_h)
		else
			draw_compose(ui, x, body_y, w, body_h)
		end
	end)
	ui.pop_clip_rect()
	ui.draw_rect(x, y + h - footer_h, w, footer_h, 0.03, 0.03, 0.045, 1, 0)
	ui.draw_text(x + 8, y + h - footer_h + 3, fit_text(ui, footer_for(nav.view), w - 16), 0.62, 0.66, 0.72, 1)
	if pushed_font and type(ui.pop_font) == "function" then
		pcall(ui.pop_font)
	end
	if not ok then
		error(err, 0)
	end
end

local function drop_owner(owner: string)
	local drop_posts: { string } = {}
	for key, rec in post_recs do
		if rec.owner == owner then
			rec.dead = true
			table.insert(drop_posts, key)
		end
	end
	for _, key in drop_posts do
		post_recs[key] = nil
	end
	local drop_profiles: { string } = {}
	for key, rec in profile_recs do
		if rec.owner == owner then
			rec.dead = true
			table.insert(drop_profiles, key)
		end
	end
	for _, key in drop_profiles do
		profile_recs[key] = nil
	end
	hosts[owner] = nil
end

local function retag(old: string, new: string)
	if old == new then
		return
	end
	local moved_profiles: { string } = {}
	for key, rec in profile_recs do
		if rec.mine and rec.owner == old then
			table.insert(moved_profiles, key)
		end
	end
	for _, key in moved_profiles do
		local rec = profile_recs[key]
		profile_recs[key] = nil
		if rec ~= nil then
			rec.owner = new
			profile_recs[rec_key(new, rec.id)] = rec
		end
	end
	local moved_posts: { string } = {}
	for key, rec in post_recs do
		if rec.mine and rec.owner == old then
			table.insert(moved_posts, key)
		end
	end
	for _, key in moved_posts do
		local rec = post_recs[key]
		post_recs[key] = nil
		if rec ~= nil then
			rec.owner = new
			local next_key = rec_key(new, rec.id)
			post_recs[next_key] = rec
			if nav.post_key == key then
				nav.post_key = next_key
			end
		end
	end
	local function retag_map(map: { [string]: any })
		local keys: { string } = {}
		local prefix = old .. "|"
		for key in map do
			if string.sub(key, 1, #prefix) == prefix then
				table.insert(keys, key)
			end
		end
		for _, key in keys do
			local value = map[key]
			map[key] = nil
			map[new .. "|" .. string.sub(key, #prefix + 1)] = value
		end
	end
	retag_map(saved_overlay :: any)
	retag_map(follow_overlay :: any)
end

local function apply_remote_profile(owner: string, data: any)
	if type(data) ~= "table" or owner == owner_id() then
		return
	end
	local id = valid_id(data.id)
	local handle = valid_handle(data.handle)
	local name = trim(clip(data.name, 48))
	if id == nil or handle == nil or name == "" then
		return
	end
	local key = rec_key(owner, id)
	local rec = profile_recs[key]
	if rec == nil or rec.dead then
		rec = blank_profile(owner, id)
		profile_recs[key] = rec
	end
	rec.dead = false
	rec.mine = false
	rec.owner = owner
	rec.id = id
	rec.handle = handle
	rec.name = name
	rec.bio = clip(data.bio, 160)
	rec.avatar = if type(data.avatar) == "string" and data.avatar ~= "" then clip(data.avatar, 180) else nil
	rec.banner = if type(data.banner) == "string" and data.banner ~= "" then clip(data.banner, 180) else nil
	rec.verified = data.verified == true
	local followers = finite_nonneg(data.followers)
	local following = finite_nonneg(data.following)
	rec.followers = if followers ~= nil then math.floor(followers) else 0
	rec.following = if following ~= nil then math.floor(following) else 0
	if type(data.contact_id) == "number" and data.contact_id >= 1 and data.contact_id == math.floor(data.contact_id) then
		rec.contact_id = data.contact_id
	else
		rec.contact_id = nil
	end
	local followed = follow_overlay[key]
	if type(followed) == "boolean" then
		rec.followed = followed
	else
		rec.followed = data.followed ~= false
	end
end

local function apply_remote_post(owner: string, data: any)
	if type(data) ~= "table" or owner == owner_id() then
		return
	end
	local id = valid_id(data.id)
	local profile_id = valid_id(data.profile_id)
	local caption = trim(clip(data.caption, 280))
	if id == nil or profile_id == nil or caption == "" then
		return
	end
	local key = rec_key(owner, id)
	local rec = post_recs[key]
	if rec == nil or rec.dead then
		rec = blank_post(owner, id, profile_id)
		post_recs[key] = rec
	end
	rec.dead = false
	rec.mine = false
	rec.owner = owner
	rec.id = id
	rec.profile_id = profile_id
	rec.caption = caption
	rec.image = if type(data.image) == "string" and data.image ~= "" then clip(data.image, 180) else nil
	rec.image_uv = parse_uv(data.image_uv)
	local location = trim(clip(data.location, 48))
	rec.location = if location ~= "" then location else nil
	if type(data.timestamp) == "number" and data.timestamp == data.timestamp then
		rec.timestamp = data.timestamp
	else
		rec.timestamp = 0
	end
	rec.timestamp_text = if type(data.timestamp_text) == "string" then clip(data.timestamp_text, 32) else nil
	local likes = finite_nonneg(data.likes)
	rec.likes = if likes ~= nil then math.floor(likes) else 0
	rec.liked = data.liked == true
	rec.saved = saved_overlay[key] == true
	rec.reply_choices = parse_string_list(data.reply_choices, MAX_REPLIES, 80)
	rec.tags = parse_string_list(data.tags, MAX_TAGS, 24)
	local seq = finite_nonneg(data.seq)
	rec.seq = if seq ~= nil then math.floor(seq) else 0
	rec.comments = {}
	if type(data.comments) == "table" then
		for _, item in data.comments :: { any } do
			if #rec.comments >= BUS_COMMENTS then
				break
			end
			local comment = normalize_comment(item, false)
			if comment ~= nil then
				table.insert(rec.comments, comment)
			end
		end
	end
	local count = finite_nonneg(data.comment_count)
	rec.comment_count = math.max(#rec.comments, if count ~= nil then math.floor(count) else 0)
end

local function apply_action(payload: any)
	if payload.to ~= owner_id() or payload.owner == owner_id() then
		return
	end
	local action = payload.action
	if action == "like" then
		local id = valid_id(payload.post_id)
		if id == nil or type(payload.liked) ~= "boolean" then
			return
		end
		local rec = post_recs[rec_key(owner_id(), id)]
		if rec ~= nil and rec.mine then
			set_like(rec, payload.liked)
		end
	elseif action == "comment" then
		local id = valid_id(payload.post_id)
		if id == nil then
			return
		end
		local rec = post_recs[rec_key(owner_id(), id)]
		if rec ~= nil and rec.mine then
			add_comment(rec, {
				text = payload.text,
				author_id = payload.author_id,
				author_handle = payload.author_handle,
				author_name = payload.author_name,
				is_player = true,
			}, true)
		end
	elseif action == "call" or action == "text" then
		local id = valid_id(payload.profile_id)
		if id == nil then
			return
		end
		local rec = profile_recs[rec_key(owner_id(), id)]
		if rec ~= nil and rec.mine and not rec.dead then
			local handle = profile_handle(rec)
			if action == "call" and type(rec.on_call) == "function" then
				pcall(rec.on_call, handle)
			elseif action == "text" and type(rec.on_text) == "function" then
				pcall(rec.on_text, handle)
			end
		end
	end
end

local function republish_mine()
	for _, rec in profile_recs do
		if rec.mine and not rec.dead then
			publish_profile(rec)
		end
	end
	for _, rec in post_recs do
		if rec.mine and not rec.dead then
			publish_post(rec)
		end
	end
end

local function handle_bus(payload: any)
	if type(payload) ~= "table" then
		return
	end
	if payload.v ~= nil and payload.v ~= 1 then
		return
	end
	local kind = payload.kind
	local owner = payload.owner
	if type(kind) ~= "string" or type(owner) ~= "string" then
		return
	end
	if kind == "hello" then
		if owner == owner_id() then
			return
		end
		republish_mine()
		if mounted then
			bus_emit({ kind = "host", owner = owner_id(), on = true })
		end
	elseif kind == "bye" then
		if owner ~= owner_id() then
			drop_owner(owner)
		end
	elseif kind == "host" then
		if owner == owner_id() then
			hosts[owner] = payload.on == true and mounted
		else
			hosts[owner] = payload.on == true
		end
	elseif kind == "profile_put" then
		apply_remote_profile(owner, payload.profile)
	elseif kind == "profile_del" then
		if owner ~= owner_id() then
			local id = valid_id(payload.id)
			if id ~= nil then
				local rec = profile_recs[rec_key(owner, id)]
				if rec ~= nil then
					rec.dead = true
					profile_recs[rec_key(owner, id)] = nil
				end
			end
		end
	elseif kind == "post_put" then
		apply_remote_post(owner, payload.post)
	elseif kind == "post_del" then
		if owner ~= owner_id() then
			local id = valid_id(payload.id)
			if id ~= nil then
				local rec = post_recs[rec_key(owner, id)]
				if rec ~= nil then
					rec.dead = true
					post_recs[rec_key(owner, id)] = nil
				end
			end
		end
	elseif kind == "action" then
		apply_action(payload)
	end
end

local function reset_memory()
	table.clear(mem_liked)
	table.clear(mem_notes)
	table.clear(mem_followers)
	table.clear(mem_following)
	table.clear(saved_overlay)
	table.clear(follow_overlay)
end

function SocialFeed.configure(opts: any?)
	if opts ~= nil and type(opts) ~= "table" then
		return
	end
	local spec = if type(opts) == "table" then opts else {}
	local prev = owner_id()
	if type(spec.title) == "string" and trim(spec.title) ~= "" then
		config.title = clip(trim(spec.title), 32)
	end
	if spec.accent ~= nil then
		config.accent = norm_color(spec.accent, config.accent)
	end
	if spec.background ~= nil then
		config.background = norm_color(spec.background, config.background)
	end
	if spec.card_style == "photo" or spec.card_style == "compact" or spec.card_style == "list" then
		config.card_style = spec.card_style
	end
	if type(spec.font_scale) == "number" and spec.font_scale == spec.font_scale then
		config.font_scale = math.clamp(spec.font_scale, 0.75, 1.6)
	end
	if type(spec.font_sizes) == "table" then
		config.font_sizes = {
			title = if type(spec.font_sizes.title) == "number" then spec.font_sizes.title else nil,
			body = if type(spec.font_sizes.body) == "number" then spec.font_sizes.body else nil,
			meta = if type(spec.font_sizes.meta) == "number" then spec.font_sizes.meta else nil,
		}
	end
	if type(spec.font_path) == "string" then
		config.font_path = if spec.font_path ~= "" then spec.font_path else nil
		loaded_font = nil
		loaded_font_path = nil
	end
	if type(spec.max_visible_comments) == "number" and spec.max_visible_comments == spec.max_visible_comments then
		config.max_visible_comments = math.clamp(math.floor(spec.max_visible_comments), 0, 8)
	end
	local tabs = parse_tabs(spec.tabs)
	if tabs ~= nil then
		config.tabs = tabs
		if nav.tab > #tabs then
			nav.tab = 1
		end
	end
	if spec.persist ~= nil then
		config.persist = spec.persist == true
	end
	if type(spec.storage_key) == "string" and spec.storage_key ~= "" then
		config.storage_key = clip(spec.storage_key, 48)
	end
	if type(spec.player_id) == "string" then
		local id = valid_id(spec.player_id)
		if id ~= nil then
			config.player_id = id
		end
	end
	if type(spec.player_handle) == "string" then
		local handle = valid_handle(spec.player_handle)
		if handle ~= nil then
			config.player_handle = handle
		end
	end
	if type(spec.player_name) == "string" and trim(spec.player_name) ~= "" then
		config.player_name = trim(clip(spec.player_name, 48))
	end
	if type(spec.player) == "table" then
		local id = valid_id(spec.player.id)
		local handle = valid_handle(spec.player.handle)
		local name = trim(clip(spec.player.name, 48))
		if id ~= nil then
			config.player_id = id
		end
		if handle ~= nil then
			config.player_handle = handle
		end
		if name ~= "" then
			config.player_name = name
		end
	end
	if spec.mod_id ~= nil then
		if spec.mod_id == false or spec.mod_id == "" then
			config.mod_id = nil
		else
			local id = valid_id(spec.mod_id)
			if id ~= nil then
				config.mod_id = id
			end
		end
	end
	if type(spec.icon_path) == "string" then
		config.icon_path = if spec.icon_path ~= "" then spec.icon_path else nil
	end
	if spec.icon_key ~= nil then
		config.icon_key = spec.icon_key
	end
	if type(spec.open_key) == "string" then
		config.open_key = if spec.open_key ~= "" then spec.open_key else nil
	end
	local next_owner = owner_id()
	if next_owner ~= prev then
		retag(prev, next_owner)
		current_owner = next_owner
		hosts[prev] = nil
		bus_emit({ kind = "bye", owner = prev })
		republish_mine()
	else
		current_owner = next_owner
	end
	if config.persist then
		load_persist()
	end
	if mounted then
		hosts[current_owner] = true
		bus_emit({ kind = "host", owner = current_owner, on = true })
	end
end

function SocialFeed.profile(spec: any): (ProfileHandle?, string?)
	local handle, err = create_profile(spec)
	if handle == nil then
		return nil, err
	end
	return handle :: ProfileHandle, nil
end

function SocialFeed.post(spec: any): (PostHandle?, string?)
	local handle, err = create_post(spec)
	if handle == nil then
		return nil, err
	end
	return handle :: PostHandle, nil
end

function SocialFeed.mount(): boolean
	mounted = true
	current_owner = owner_id()
	hosts[current_owner] = true
	bus_emit({ kind = "host", owner = current_owner, on = true })
	return true
end

function SocialFeed.unmount()
	mounted = false
	local id = owner_id()
	hosts[id] = nil
	bus_emit({ kind = "host", owner = id, on = false })
	release_tile()
	sync_overlay(false)
	close_screen()
end

function SocialFeed.open(): boolean
	if not mounted then
		SocialFeed.mount()
	end
	if not is_host() then
		return false
	end
	nav.open = true
	nav.from_tile = false
	nav.saw_phone = false
	if nav.view == "" then
		nav.view = "feed"
	end
	return true
end

function SocialFeed.close()
	close_screen()
	sync_overlay(false)
end

function SocialFeed.is_open(): boolean
	return nav.open
end

function SocialFeed.clear()
	suppress_save = true
	local old = owner_id()
	for _, rec in post_recs do
		if rec.mine and not rec.dead then
			bus_emit({ kind = "post_del", owner = rec.owner, id = rec.id })
		end
		rec.dead = true
	end
	for _, rec in profile_recs do
		if rec.mine and not rec.dead then
			bus_emit({ kind = "profile_del", owner = rec.owner, id = rec.id })
		end
		rec.dead = true
	end
	table.clear(post_recs)
	table.clear(profile_recs)
	table.clear(hosts)
	reset_memory()
	config = default_config()
	current_owner = owner_id()
	if old ~= current_owner then
		bus_emit({ kind = "host", owner = old, on = false })
	end
	close_screen()
	nav.tab = 1
	if mounted then
		hosts[current_owner] = true
		bus_emit({ kind = "host", owner = current_owner, on = true })
	end
	bus_emit({ kind = "hello", owner = current_owner })
	suppress_save = false
end

function SocialFeed.tick(dt: number?)
	local step = if type(dt) == "number" and dt == dt and dt ~= math.huge then dt else 0
	if step < 0 then
		step = 0
	elseif step > 1 then
		step = 1
	end
	if nav.flash > 0 then
		nav.flash = math.max(0, nav.flash - step)
	end
	current_owner = owner_id()
	service_font()
	local input_ok, input_err = pcall(function()
		local inp = (vise :: any).input
		if nav.open and is_host() then
			handle_input(step)
		elseif type(inp) == "table" then
			poll_open_key(inp)
		end
	end)
	if not input_ok and not bus_logged then
		bus_logged = true
		log("social feed input failed")
		if type(input_err) == "string" then
			log(string.sub(input_err, 1, 80))
		end
	end
	service_phone(step)
end

local function callback_refused(err: any): boolean
	return type(err) == "string" and string.find(err, "active UI callback", 1, true) ~= nil
end

-- The host only accepts draw calls from a HUD callback. Outside one, keep walking
-- the layout so a mistaken tick still cannot kill the script, and so tests can
-- exercise every card, profile, and composer branch.
local function offline_call(fn: any)
	return function(...: any): ...any
		local ok, a, b, c, d = pcall(fn, ...)
		if ok then
			return a, b, c, d
		end
		if callback_refused(a) then
			return false
		end
		error(a, 0)
	end
end

local function offline_ui(ui: any): any
	return setmetatable({}, {
		__index = function(_, key: any): any
			local value = ui[key]
			if type(value) == "function" then
				return offline_call(value)
			end
			return value
		end,
	})
end

function SocialFeed.draw()
	if not nav.open or not is_host() or phone_live_and_closed() then
		return
	end
	local ui = (vise :: any).ui
	if type(ui) ~= "table" or type(ui.draw_rect) ~= "function" or type(ui.push_clip_rect) ~= "function" then
		return
	end
	local x, y, w, h = screen_pixels()
	local target = ui
	local probe_ok, probe_err = pcall(ui.push_clip_rect, x, y, w, h)
	if probe_ok then
		if type(ui.pop_clip_rect) == "function" then
			pcall(ui.pop_clip_rect)
		end
	elseif callback_refused(probe_err) then
		target = offline_ui(ui)
	else
		error(probe_err, 0)
	end
	local pushed = false
	local ok, err = pcall(function()
		target.push_clip_rect(x, y, w, h)
		pushed = true
		draw_screen(target, x, y, w, h)
	end)
	if pushed and type(target.pop_clip_rect) == "function" then
		pcall(target.pop_clip_rect)
	end
	if not ok then
		if not draw_logged then
			draw_logged = true
			log("social feed draw failed")
		end
		error(err, 0)
	end
end

function SocialFeed.rows(): { SocialRow }
	clamp_index()
	return build_rows()
end

function SocialFeed.posts(tab: string?): { PostHandle }
	local list: { PostHandle } = {}
	for _, rec in posts_for_tab(resolve_query(tab)) do
		table.insert(list, post_handle(rec) :: PostHandle)
	end
	return list
end

function SocialFeed.profiles(): { ProfileHandle }
	local list: { ProfileHandle } = {}
	for _, rec in profile_recs do
		if not rec.dead then
			table.insert(list, profile_handle(rec) :: ProfileHandle)
		end
	end
	table.sort(list, function(a: ProfileHandle, b: ProfileHandle): boolean
		return a.handle < b.handle
	end)
	return list
end

function SocialFeed.state(): SocialState
	clamp_index()
	local tab = current_tab()
	return {
		open = nav.open,
		view = nav.view,
		tab = nav.tab,
		tab_id = tab.id,
		index = nav.index,
		part = nav.part,
		post_key = nav.post_key,
		profile_key = nav.profile_key,
		compose = nav.compose,
		host = is_host(),
		mounted = mounted,
		title = config.title,
		card_style = config.card_style,
		max_visible_comments = config.max_visible_comments,
	}
end

function SocialFeed.move(delta: number)
	move_index(delta)
end

function SocialFeed.move_tab(delta: number)
	move_tab(delta)
end

function SocialFeed.activate(): boolean
	return activate_row()
end

function SocialFeed.back()
	go_back()
end

function SocialFeed.quick(action: string): boolean
	if action == "author" then
		if nav.view ~= "feed" then
			return false
		end
		nav.part = "author"
		return true
	end
	local rec = focused_post()
	if rec == nil then
		return false
	end
	if action == "like" then
		return set_like(rec, not rec.liked)
	elseif action == "save" then
		return set_saved(rec, not rec.saved)
	end
	return false
end

function SocialFeed.focus_post(id: string): boolean
	local want = valid_id(id)
	if want == nil then
		return false
	end
	local rows = build_rows()
	for i, row in rows do
		if row.kind == "post" and row.id == want then
			nav.view = "feed"
			nav.index = i
			nav.part = "card"
			return true
		end
	end
	for _, rec in post_recs do
		if rec.id == want and not rec.dead then
			open_post_view(rec)
			return true
		end
	end
	return false
end

function SocialFeed.focus_kind(kind: string, nth: number?): boolean
	local target = if type(nth) == "number" then math.floor(nth) else 1
	if target < 1 then
		target = 1
	end
	local seen = 0
	local rows = build_rows()
	for i, row in rows do
		if row.kind == kind then
			seen += 1
			if seen == target then
				nav.index = i
				if kind == "post" then
					nav.part = "card"
				end
				return true
			end
		end
	end
	return false
end

function SocialFeed.compose_type(text: string): boolean
	if nav.view ~= "compose" or type(text) ~= "string" or text == "" then
		return false
	end
	local room = 140 - #nav.compose
	if room <= 0 then
		return false
	end
	if #text > room then
		text = string.sub(text, 1, room)
	end
	nav.compose ..= text
	return true
end

function SocialFeed.compose_submit(): boolean
	return submit_compose()
end

function SocialFeed.compose_cancel()
	nav.compose = ""
	if nav.view == "compose" then
		go_back()
	end
end

local function on_bus(payload: any)
	local ok, err = pcall(handle_bus, payload)
	if not ok and not bus_logged then
		bus_logged = true
		log("social feed bus failed")
		if type(err) == "string" then
			log(string.sub(err, 1, 80))
		end
	end
end

if type((vise :: any).events) == "table" and type((vise :: any).events.on) == "function" then
	pcall((vise :: any).events.on, BUS, on_bus)
end

if type((vise :: any).on_unload) == "function" then
	pcall((vise :: any).on_unload, function(_reason: string)
		mounted = false
		local id = current_owner
		bus_emit({ kind = "bye", owner = id })
		release_tile()
		sync_overlay(false)
	end)
end

bus_emit({ kind = "hello", owner = owner_id() })

return SocialFeed
