--!strict
-- VISE UI kit: the game's full-screen alert (`scripts/lib/ui_kit_alert.luau`)
--
-- As the game draws its own (No network connection): the title in capitals
-- over a thin rule, the body under it, the alert screen's art over its navy
-- gradient, and the button hints at the bottom right. Any hint's button
-- closes it and calls on_close with that button's action.
--
--   UI.alert{ title, body, hints?, background?, on_close? }
--
-- hints: { { button, label } }, button A / B / X / Y (or accept, back, alt,
-- extra), up to four; default { { "A", "Got it" } }. background: nil for the
-- game's pool art, false for the gradient alone, or a picture path (your own
-- art, stretched over the screen as the game's is). on_close(action): the
-- action of the button pressed, nil when something else closed it.

local Draw = require("ui_kit_draw")
local Input = require("ui_kit_input")
local Look = require("ui_kit_look")
local Parts = require("ui_kit_parts")

local Alert = {}
Alert.__index = Alert
Alert.kit = nil :: any

local BUTTONS = { A = "accept", B = "back", X = "alt", Y = "extra" }

local function log_error(where: string, err: any)
    if vise and vise.log then
        vise.log("ui_kit: " .. where .. " failed: " .. tostring(err))
    end
end

function Alert.action(button: any): string
    local s = tostring(button)
    return BUTTONS[string.upper(s)] or s
end

function Alert.new(o: { [string]: any })
    local self = setmetatable({}, Alert) :: any
    self.title = tostring(o.title or "")
    self.body = tostring(o.body or "")
    self.on_close = o.on_close
    self.hints = {}
    for _, h in ipairs(o.hints or { { "A", "Got it" } }) do
        table.insert(self.hints, { Alert.action(h[1]), tostring(h[2] or "") })
    end
    assert(#self.hints >= 1 and #self.hints <= 4, "an alert has one to four buttons (A, B, X, Y)")
    self.show_art = o.background ~= false
    self.picture = if type(o.background) == "string" then Draw.picture(o.background) else nil
    self.is_open = false
    self.closed_with = nil :: string?
    self.drawn = { title = nil :: string?, lines = nil :: number?, hints = nil :: number? }
    return self
end

function Alert:open()
    local kit = self.kit or Alert.kit
    if kit ~= nil then
        kit.focus(self)
    end
end

function Alert:close()
    local kit = self.kit or Alert.kit
    if kit ~= nil then
        kit.unfocus(self)
    end
end

function Alert:_opened()
    self.is_open = true
    self.closed_with = nil
end

function Alert:_closed()
    self.is_open = false
    if self.on_close then
        local ok, err = pcall(self.on_close, self.closed_with)
        if not ok then
            log_error("on_close", err)
        end
    end
end

-- One tick of input. Returns false when a hint's button closes it.
function Alert:update(_dt: number): boolean
    for _, h in ipairs(self.hints) do
        if Input.pressed(h[1]) then
            self.closed_with = h[1]
            return false
        end
    end
    return true
end

function Alert:draw(on_top: boolean?)
    local A, G = Look.alert, Look.page
    local w, h = Draw.width(), Draw.height()
    Draw.backdrop(0, 0, w, h, "alert_backdrop")
    if self.show_art then
        if self.picture ~= nil then
            Draw.image(self.picture, 0, 0, w, h)
        else
            Draw.icon("alert_background", 0, 0, w, h)
        end
    end
    local title = string.upper(self.title)
    Draw.text(title, A.x, A.title_cap_top, { size = Draw.cap_size(A.title_cap, A.title_face),
        face = A.title_face, color = A.text, capline = true, tracking = A.title_tracking, max_width = A.title_w })
    Draw.rect(A.x, A.rule_y, A.rule_solid, A.rule_h, A.rule)
    Draw.shape("fade_right", A.x + A.rule_solid, A.rule_y, A.rule_w - A.rule_solid, A.rule_h, A.rule)
    local used = Parts.body(self.body, A.x, A.body_cap_top, A.body_w, A.body_tracking)
    self.drawn.title = title
    self.drawn.lines = math.floor((used - G.body_cap) / G.body_pitch + 0.5) + 1
    if on_top ~= false then
        Parts.hints(self.hints)
        self.drawn.hints = #self.hints
    end
end

return Alert
