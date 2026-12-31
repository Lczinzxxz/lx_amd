use super::*;

// ---- camera and stage ----------------------------------------------------------------------------------------
//
// The camera widget and the `StagePresenter` (core) are wired here. The widget is live only while the host says
// the studio is Active (`set_studio_active`); otherwise it stays locked with `camera_ui::LOCKED_REASON`, nothing
// is clickable and the camera does not move. All camera time is fixed-step (`CAM_STEP_MS`), so the result does
// not depend on the frame rate. Unproven conventions stay on the camera (`set_camera_conventions`).
impl App {
    /// The studio's state, from the host (the studio state machine). Camera controls are live only while true.
    /// Turning it on frames the current screen once; turning it off drops any drag, held button and queued input.
    pub fn set_studio_active(&mut self, on: bool) {
        if on == self.studio_active {
            return;
        }
        self.studio_active = on;
        self.cam_acc = 0.0;
        self.cam_pending = CameraInput::default();
        self.cam_press = None;
        self.drag_from = None;
        // `prev_down` is deliberately kept (it tracks the button every frame, active or not): a button that is
        // already held when the studio turns on did not press on the stage, so it never starts an orbit
        if on {
            self.frame_for_screen();
        } else {
            self.cam_focus = None;
            if self.focus_target == FocusTarget::Camera {
                self.focus_target = FocusTarget::Browser;
            }
        }
    }

    pub fn studio_active(&self) -> bool {
        self.studio_active
    }

    /// Who is staged: the protagonist in their own model. Drops the old bounds and reframes.
    pub fn set_protagonist(&mut self, who: Protagonist) {
        self.set_character(who, who.key(), Some(Kind::Player));
    }

    /// An arbitrary model for the current protagonist (any key, any kind). Drops the old bounds and reframes.
    pub fn set_model(&mut self, model_key: u64, kind: Option<Kind>) {
        let who = self.presenter.readout().protagonist;
        self.set_character(who, model_key, kind);
    }

    pub fn set_character(&mut self, who: Protagonist, model_key: u64, kind: Option<Kind>) {
        self.set_read_protagonist(match who {
            Protagonist::Lucia => ModelProtagonist::Lucia,
            Protagonist::Jason => ModelProtagonist::Jason,
        });
        if self.presenter.set_character(who, model_key, kind) {
            self.frame_for_screen();
        }
    }

    /// The measured size of the shown model, from the host. Never assumed; `None` = unknown (default framing,
    /// the readout says "framing estimated").
    pub fn set_character_bounds(&mut self, bounds: Option<CharacterBounds>) {
        self.presenter.set_bounds(bounds);
    }

    /// The camera's unproven conventions (heading, fov kind, drag/stick signs). Applied from the next step.
    pub fn set_camera_conventions(&mut self, c: CameraConventions) {
        self.presenter.camera_mut().conv = c;
    }

    /// Where the character stands (ped origin and RAW heading). False when the heading could not be decoded.
    pub fn set_character_pose_raw(&mut self, origin: [f32; 3], raw_heading: f32) -> bool {
        self.presenter.set_pose_raw(origin, raw_heading)
    }

    /// Off: a screen change no longer frames the camera (the player's view is left alone).
    pub fn set_auto_frame(&mut self, on: bool) {
        self.presenter.auto_frame = on;
    }

    /// What the camera is doing now (view, distance, angles, whether the size is known).
    pub fn camera_readout(&self) -> Readout {
        self.presenter.readout()
    }

    /// The camera to write to the game this tick (`Gameplay` while the studio is not active).
    pub fn camera_mode(&self) -> CameraMode {
        if self.studio_active {
            self.presenter.camera().camera_mode()
        } else {
            CameraMode::Gameplay
        }
    }

    pub fn stage(&self) -> &StagePresenter {
        &self.presenter
    }

    pub fn camera_widget(&self) -> CameraWidget {
        if self.studio_active {
            CameraWidget::from_readout(&self.presenter.readout())
        } else if self.section_cam {
            CameraWidget { avail: camera_ui::CameraAvail::Ready, active: self.section_view, moving: false }
        } else {
            CameraWidget::locked(camera_ui::LOCKED_REASON)
        }
    }

    /// Where the camera widget sits (bottom of the centre, over the game's character).
    pub(crate) fn camera_area(&self) -> Rect {
        let c = self.geo.centre;
        Rect::new(c.x, c.bottom() - 220.0, c.w, 220.0)
    }

    /// Canvas-pixel centre of a camera button (for scripted drivers and tests).
    pub fn camera_btn_pos(&self, a: CameraAction) -> Option<(f32, f32)> {
        let l = camera_ui::layout(self.camera_area());
        l.buttons.iter().find(|(b, _)| *b == a).map(|(_, r)| ((r.x + r.w / 2.0) * self.scale, (r.y + r.h / 2.0) * self.scale))
    }

    /// A point on the stage that is not a camera button (for scripted drivers and tests).
    pub fn stage_point(&self) -> (f32, f32) {
        let c = self.geo.centre;
        ((c.x + c.w / 2.0) * self.scale, (c.y + c.h * 0.4) * self.scale)
    }

    /// Where the studio panel is docked: the right-hand browser panel plus the right third of the centre stage. The
    /// left two thirds of the centre stay clear, so the character (the game's own, in the overlay) and its middle
    /// column stay visible while the panel is open.
    pub fn studio_panel_area(&self) -> Rect {
        let (c, p) = (self.geo.centre, self.geo.panel);
        // no room left for a centre stage (portrait, or a window narrower than the rail plus the panel): the dock is
        // the panel alone, kept inside the window, so its width is never negative or beyond the screen
        if c.w <= 0.0 {
            let x = p.x.max(0.0);
            return Rect::new(x, p.y, (p.right() - x).max(0.0), p.h);
        }
        let x = (c.x + c.w * (2.0 / 3.0)).clamp(0.0, p.right().max(0.0));
        Rect::new(x, p.y, (p.right() - x).max(0.0), p.h)
    }

    /// Draws the studio panel docked to the right (nothing while it is closed). Called by `draw` AFTER the browser panel
    /// so it covers that panel, and only the right third of the stage.
    pub(crate) fn studio_panel_slot(&self, g: &mut Gfx) {
        if !self.panel_open {
            return;
        }
        let area = self.studio_panel_area();
        g.rrect(area, 0.0, GRAPHITE.with_alpha(246));
        let hover = self.mouse_px.map(|(x, y)| (x / self.scale, y / self.scale));
        let l = self.panel.borrow_mut().draw(g, &self.world, area, hover);
        *self.panel_layout.borrow_mut() = Some(l);
    }

    /// The pointer is over the live stage: the centre, minus the dock while the studio panel is open (the left two thirds
    /// of the centre stay usable for orbit and zoom). The model browser still covers the whole stage's input.
    pub(super) fn over_live_stage(&self, mouse: Option<(f32, f32)>) -> bool {
        self.cam_live()
            && !self.mb_open
            && mouse.is_some_and(|(x, y)| {
                let (x, y) = (x / self.scale, y / self.scale);
                self.geo.centre.contains(x, y) && !(self.panel_open && self.studio_panel_area().contains(x, y))
            })
    }

    /// (footwear category on Clothing, makeup category on Hair).
    pub(super) fn cam_key(&self) -> (bool, bool) {
        let cat = self.category.as_deref();
        (
            self.tab == Tab::Clothing && matches!(cat, Some("Shoes" | "Socks"))
                || self.tab == Tab::Makeup && cat == Some("Toenails"),
            self.tab == Tab::Makeup && !matches!(cat, Some("Fingernails" | "Toenails" | "Nails")),
        )
    }

    pub(super) fn cam_area_of_tab(&self) -> StudioArea {
        match self.tab {
            Tab::Character => StudioArea::Character,
            Tab::Body | Tab::Skin => StudioArea::Body,
            Tab::Face | Tab::Eyes => StudioArea::Face,
            Tab::Hair => StudioArea::Hair,
            Tab::Makeup => StudioArea::Face,
            Tab::Clothing => StudioArea::Clothing,
            Tab::Headwear => StudioArea::Hair,
            Tab::Accessories | Tab::Tattoos => StudioArea::Details,
            Tab::Looks => StudioArea::Looks,
            // the whole figure moves
            Tab::Animations => StudioArea::Body,
            Tab::Settings | Tab::Garment | Tab::Voice => StudioArea::Character,
            Tab::Addon => StudioArea::Body,
            Tab::Fur => StudioArea::Clothing,
        }
    }

    /// Area-to-view policy, applied once per screen change: Hair upper body, Shoes/Socks feet, Face and Makeup
    /// face close-up, otherwise full body. One request to the presenter, never a lock; `auto_frame` off skips it.
    pub(super) fn frame_for_screen(&mut self) {
        let key = self.cam_key();
        self.cam_frame_key = key;
        if key.1 {
            if self.presenter.auto_frame {
                self.presenter.select_view(ViewPreset::FaceCloseUp);
            }
        } else {
            self.presenter.area_changed(self.cam_area_of_tab(), key.0);
        }
    }

    pub(super) fn camera_action(&mut self, a: CameraAction) {
        if !self.studio_active {
            if self.section_cam {
                self.section_action(a);
            }
            return;
        }
        match a {
            CameraAction::View(v) => self.presenter.select_view(v),
            CameraAction::Reset => self.presenter.reset(),
            _ => self.cam_press = Some((a, self.now + CAM_PRESS_MIN_MS)),
        }
    }

    /// Routes this frame's camera input and advances the camera in fixed steps. Does nothing while locked.
    pub(super) fn camera_tick(&mut self, input: &Input, dt: u32, scale: f32) {
        if !self.studio_active && self.section_cam {
            self.section_tick(input, dt, scale);
            return;
        }
        if !self.studio_active {
            self.cam_acc = 0.0;
            self.cam_pending = CameraInput::default();
            self.cam_press = None;
            self.drag_from = None;
            self.prev_down = input.mouse_down;
            return;
        }
        let c = self.geo.centre;
        if c.w > 0.0 && c.h > 0.0 {
            self.presenter.set_aspect(c.w / c.h);
        }
        let over = self.over_live_stage(input.mouse);
        // a drag ends when the model browser opens over it or the pointer becomes unavailable (the studio panel only
        // blocks a drag that STARTS in its dock: `over` is false there)
        if self.mb_open || input.mouse.is_none() {
            self.drag_from = None;
        }
        // orbit by dragging on the stage (design units, so the feel does not depend on the resolution)
        if input.mouse_down {
            if let Some(p) = input.mouse {
                match self.drag_from {
                    Some(prev) => {
                        self.cam_pending.drag_dx += (p.0 - prev.0) / scale;
                        self.cam_pending.drag_dy += (p.1 - prev.1) / scale;
                        self.drag_from = Some(p);
                    }
                    None if !self.prev_down && over && self.hit == Hit::None => self.drag_from = Some(p),
                    None => {}
                }
            }
        } else {
            self.drag_from = None;
        }
        self.prev_down = input.mouse_down;
        if input.wheel != 0.0 && over {
            self.cam_pending.wheel_notches -= input.wheel;
        }
        if input.middle_click && over {
            self.presenter.reset();
        }
        if let Some((_, until)) = self.cam_press {
            if !input.mouse_down && self.now >= until {
                self.cam_press = None;
            }
        }
        // keys: the host's camera keys (not while typing in the search box) plus a held widget button
        let cam_focus = self.focus_target == FocusTarget::Camera && self.camera_focusable();
        let mut keys = if self.search_focus || !cam_focus { CameraKeys::default() } else { input.cam_keys };
        if let Some(h) = self.cam_press.and_then(|(a, _)| a.held()) {
            keys.orbit_left |= h.orbit_left;
            keys.orbit_right |= h.orbit_right;
            keys.orbit_up |= h.orbit_up;
            keys.orbit_down |= h.orbit_down;
            keys.zoom_in |= h.zoom_in;
            keys.zoom_out |= h.zoom_out;
        }
        let stick_ok = !self.search_focus && !self.mb_open;
        let (sx, sy) = if stick_ok { input.cam_stick } else { (0.0, 0.0) };
        let trig = if cam_focus && !self.search_focus { input.cam_trigger } else { 0.0 };
        let stick = CameraInput { stick_x: sx, stick_y: sy, zoom_trigger: trig, ..CameraInput::default() };
        self.cam_acc += dt as f32;
        let mut n = 0;
        while self.cam_acc >= CAM_STEP_MS && n < CAM_MAX_STEPS {
            // deltas (drag, wheel) go in once, on the first step that can take them; rates go in every step
            let base = CameraInput { drag_dx: self.cam_pending.drag_dx, drag_dy: self.cam_pending.drag_dy, wheel_notches: self.cam_pending.wheel_notches, ..stick };
            self.cam_pending = CameraInput::default();
            self.presenter.frame_keys(CAM_STEP_MS, &keys, &base);
            self.cam_acc -= CAM_STEP_MS;
            n += 1;
        }
        if n == CAM_MAX_STEPS {
            self.cam_acc = 0.0;
        }
    }
}

/// What the camera widget asked of the host's section camera since the last `take_section_cam_input`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SectionCamInput {
    /// Turn around the target (radians, positive = the camera moves left) and tilt (radians, positive = from above).
    pub dyaw: f32,
    pub dpitch: f32,
    /// Distance factor (above 1 farther).
    pub zoom: f32,
    /// An angle button: the turn to set, from the section's own framing (radians).
    pub yaw_to: Option<f32>,
    /// A framing button: the body part to frame in place of the section's own.
    pub frame: Option<ViewPreset>,
    /// Reset: back to the section's own framing, no turn, no zoom.
    pub reset: bool,
}

impl Default for SectionCamInput {
    fn default() -> Self {
        SectionCamInput { dyaw: 0.0, dpitch: 0.0, zoom: 1.0, yaw_to: None, frame: None, reset: false }
    }
}

impl SectionCamInput {
    pub fn is_empty(&self) -> bool {
        *self == SectionCamInput::default()
    }
}

/// Held orbit buttons and keys turn the section camera this fast (radians a second) and zoom it by this factor a second.
pub(super) const SECTION_YAW_RATE: f32 = 1.6;
pub(super) const SECTION_PITCH_RATE: f32 = 0.9;
pub(super) const SECTION_ZOOM_RATE: f32 = 1.2;
/// A drag of one design pixel turns it this far (radians); a wheel notch zooms by this exponent.
pub(super) const SECTION_DRAG: f32 = 0.008;
pub(super) const SECTION_WHEEL: f32 = 0.12;

/// The turn (radians, from the section's own framing, which faces the character) an angle button stands for;
/// `None` for the framing buttons.
pub fn section_angle(v: ViewPreset) -> Option<f32> {
    use std::f32::consts::{FRAC_PI_2, PI};
    Some(match v {
        ViewPreset::Front => 0.0,
        ViewPreset::ThreeQuarter => 0.6,
        ViewPreset::ThreeQuarterLeft => -0.6,
        ViewPreset::SideLeft => FRAC_PI_2,
        ViewPreset::SideRight => -FRAC_PI_2,
        ViewPreset::Rear => PI,
        ViewPreset::FullBody | ViewPreset::UpperBody | ViewPreset::FaceCloseUp | ViewPreset::FeetInspection => return None,
    })
}

// ---- section camera ---------------------------------------------------------------------------------------------
//
// While the host's section camera frames the preview (`set_section_cam(true)`) and the studio is not Active, the
// camera widget under the character is live and drives that camera: angle buttons turn it, framing buttons pick the
// body part, held zoom/orbit buttons, keys, drag on the stage and the wheel move it, Reset and middle click go back
// to the section's own framing. The host drains `take_section_cam_input` each tick. The stick and triggers go to the
// section camera in the host, not here.
impl App {
    /// The host's section camera is framing the preview now (or not).
    /// The pad's selector is on a colour wheel (Hair "Any colour" or a fur zone's picker).
    pub fn wheel_selected(&self) -> bool {
        matches!(self.device, Device::Pad)
            && !self.panel_open
            && !self.search_focus
            && self.wear_confirm.is_none()
            && self.target_confirm.is_none()
            && !self.mb_open
            && ((self.hair_colour_shown() && self.hair_colour.wheel_focused())
                || (self.fur_colour_open_item().is_some() && self.fur_colour.wheel_focused())
                || (self.tab == Tab::Eyes && self.eye_sliders.wheel_focused()))
    }

    /// The sticks drive the selected wheel (else the camera): R3 swaps (`toggle_wheel_cam`, owner 12-12).
    pub fn wheel_sticks_on(&self) -> bool {
        self.wheel_selected() && !self.wheel_cam
    }

    pub fn wheel_cam(&self) -> bool {
        self.wheel_cam
    }

    pub fn toggle_wheel_cam(&mut self) {
        self.wheel_cam = !self.wheel_cam;
        self.dirty = true;
    }

    /// The sticks on the selected wheel: left the hue ring, right the inner square. True: the colour changed.
    pub fn wheel_stick(&mut self, left: (f32, f32), right: (f32, f32), dt_s: f32) -> bool {
        if !self.wheel_sticks_on() {
            return false;
        }
        if self.hair_colour_shown() {
            let ch = self.hair_colour.stick(left, right, dt_s);
            self.dirty |= ch;
            return ch;
        }
        if self.tab == Tab::Eyes && self.eye_sliders.wheel_focused() {
            let ch = self.eye_sliders.stick(left, right, dt_s);
            self.dirty |= ch;
            return ch;
        }
        let Some(item) = self.fur_colour_open_item() else { return false };
        let act = build_fur_picker_view(&self.fur_palettes, &self.colourways, &self.mat_overrides, self.colourway_lead, item, self.fur_colour.suit_mask_only())
            .and_then(|pv| self.fur_colour.stick(&pv, left, right, dt_s));
        match act {
            Some(act) => {
                self.apply_fur_colour_action(act);
                self.dirty = true;
                true
            }
            None => false,
        }
    }

    pub fn set_section_cam(&mut self, on: bool) {
        if on == self.section_cam {
            return;
        }
        self.section_cam = on;
        self.cam_press = None;
        self.drag_from = None;
        if !on {
            self.section_out = SectionCamInput::default();
            if !self.studio_active {
                self.cam_focus = None;
                if self.focus_target == FocusTarget::Camera {
                    self.focus_target = FocusTarget::Browser;
                }
            }
        }
    }

    pub fn section_cam(&self) -> bool {
        self.section_cam
    }

    /// The camera widget is live: the studio is Active, or the section camera frames the preview.
    pub(crate) fn cam_live(&self) -> bool {
        self.studio_active || self.section_cam
    }

    /// What the widget asked of the section camera since the last call (then nothing).
    pub fn take_section_cam_input(&mut self) -> SectionCamInput {
        std::mem::take(&mut self.section_out)
    }

    /// A new screen (tab or category): the section frames it its own way again, so no button stays lit.
    pub fn section_screen_changed(&mut self) {
        self.section_view = None;
    }

    pub(super) fn section_action(&mut self, a: CameraAction) {
        match a {
            CameraAction::View(v) => {
                match section_angle(v) {
                    Some(yaw) => self.section_out.yaw_to = Some(yaw),
                    None => self.section_out.frame = Some(v),
                }
                self.section_view = Some(v);
            }
            CameraAction::Reset => {
                self.section_out = SectionCamInput { reset: true, ..SectionCamInput::default() };
                self.section_view = None;
            }
            _ => self.cam_press = Some((a, self.now + CAM_PRESS_MIN_MS)),
        }
    }

    pub(super) fn section_tick(&mut self, input: &Input, dt: u32, scale: f32) {
        let over = self.over_live_stage(input.mouse);
        if self.mb_open || input.mouse.is_none() {
            self.drag_from = None;
        }
        if input.mouse_down {
            if let Some(p) = input.mouse {
                match self.drag_from {
                    Some(prev) => {
                        let s = scale.max(0.01);
                        self.section_out.dyaw -= (p.0 - prev.0) / s * SECTION_DRAG;
                        self.section_out.dpitch += (p.1 - prev.1) / s * SECTION_DRAG;
                        self.drag_from = Some(p);
                    }
                    None if !self.prev_down && over && self.hit == Hit::None => self.drag_from = Some(p),
                    None => {}
                }
            }
        } else {
            self.drag_from = None;
        }
        self.prev_down = input.mouse_down;
        if input.wheel != 0.0 && over {
            self.section_out.zoom *= (input.wheel * SECTION_WHEEL).exp();
        }
        if input.middle_click && over {
            self.section_action(CameraAction::Reset);
        }
        if let Some((_, until)) = self.cam_press {
            if !input.mouse_down && self.now >= until {
                self.cam_press = None;
            }
        }
        let cam_focus = self.focus_target == FocusTarget::Camera && self.camera_focusable();
        let mut keys = if self.search_focus || !cam_focus { CameraKeys::default() } else { input.cam_keys };
        if let Some(h) = self.cam_press.and_then(|(a, _)| a.held()) {
            keys.orbit_left |= h.orbit_left;
            keys.orbit_right |= h.orbit_right;
            keys.orbit_up |= h.orbit_up;
            keys.orbit_down |= h.orbit_down;
            keys.zoom_in |= h.zoom_in;
            keys.zoom_out |= h.zoom_out;
        }
        let t = dt.min(100) as f32 / 1000.0;
        let axis = |a: bool, b: bool| f32::from(u8::from(a)) - f32::from(u8::from(b));
        self.section_out.dyaw += axis(keys.orbit_left, keys.orbit_right) * SECTION_YAW_RATE * t;
        self.section_out.dpitch += axis(keys.orbit_up, keys.orbit_down) * SECTION_PITCH_RATE * t;
        self.section_out.zoom *= (axis(keys.zoom_out, keys.zoom_in) * SECTION_ZOOM_RATE * t).exp();
    }
}
