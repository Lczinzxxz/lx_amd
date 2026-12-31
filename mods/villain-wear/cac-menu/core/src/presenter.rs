//! Character presentation: ties the studio camera to the character state (which protagonist, which model, body or
//! face focus) and to the screen the player is on. Pure: no game access, no clock (time arrives as `dt_ms`).
//!
//! Nothing here assumes a human height. The character's size arrives as `CharacterBounds`; until it is known the
//! camera uses its default and `Readout::bounds_known` says so (the UI can show "framing estimated"). A model
//! change drops the old bounds at once (they belong to the old model) and eases to the new framing.
//!
//! The framing tables are tunables measured in game later (see `camera::Framing`); the only thing decided here is
//! WHICH table (`BodyPlan`) and WHICH view each screen asks for. Never locks the camera: an area change frames once,
//! the player can move freely afterwards, and `auto_frame` can be switched off.

use crate::camera::{CameraInput, CameraKeys, Framing, FramingPreset, Shot as FramingShot, StudioCamera, ViewPreset};
use crate::models::{Kind, JASON_KEY, LUCIA_KEY};
use crate::world::CameraMode;

/// The two protagonists; each has their own selected model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Protagonist {
    Lucia,
    Jason,
}

impl Protagonist {
    pub fn key(self) -> u64 {
        match self {
            Protagonist::Lucia => LUCIA_KEY,
            Protagonist::Jason => JASON_KEY,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Protagonist::Lucia => "Lucia",
            Protagonist::Jason => "Jason",
        }
    }
}

/// Size of the character as measured from its model, in metres. Any positive finite size is accepted: a dog, a
/// child, a giant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CharacterBounds {
    pub height: f32,
    /// Widest horizontal extent, when known.
    pub width: Option<f32>,
}

impl CharacterBounds {
    /// `None` for a non-finite or non-positive height.
    pub fn new(height: f32, width: Option<f32>) -> Option<CharacterBounds> {
        if !(height.is_finite() && height > 0.0) {
            return None;
        }
        let width = width.filter(|w| w.is_finite() && *w > 0.0);
        Some(CharacterBounds { height, width })
    }

    /// From an axis-aligned box in the character's local frame (z up): height = z extent, width = the larger of
    /// the x and y extents.
    pub fn from_box(min: [f32; 3], max: [f32; 3]) -> Option<CharacterBounds> {
        let e = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
        CharacterBounds::new(e[2], Some(e[0].max(e[1])))
    }
}

/// Which framing table suits the model's build. `Upright` is the default for everything, including unknown models.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyPlan {
    Upright,
    /// Animals: the head is low and the body is long. TUNABLE guess, measured later.
    Quadruped,
}

impl BodyPlan {
    pub fn of(kind: Option<Kind>) -> BodyPlan {
        match kind {
            Some(Kind::Animal) => BodyPlan::Quadruped,
            _ => BodyPlan::Upright,
        }
    }

    pub fn framing(self) -> Framing {
        match self {
            BodyPlan::Upright => Framing::default(),
            BodyPlan::Quadruped => Framing {
                full_body: FramingShot { target: 0.50, extent: 1.00, width: 1.40 },
                upper_body: FramingShot { target: 0.62, extent: 0.70, width: 0.80 },
                face: FramingShot { target: 0.80, extent: 0.35, width: 0.30 },
                feet: FramingShot { target: 0.08, extent: 0.25, width: 0.60 },
                margin: 1.15,
            },
        }
    }
}

/// Body or face: what the player is looking at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Body,
    Face,
}

/// The screens (UI-SPEC section 3) as far as the camera cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StudioArea {
    Character,
    Body,
    Face,
    Hair,
    Clothing,
    Details,
    Looks,
}

impl StudioArea {
    /// The view a screen asks for when it opens (UI-SPEC: Face frames the face; Shoes frames the feet).
    /// `feet_category`: the Clothing screen is on a footwear or sock category.
    pub fn default_view(self, feet_category: bool) -> ViewPreset {
        match self {
            StudioArea::Face => ViewPreset::FaceCloseUp,
            StudioArea::Hair => ViewPreset::UpperBody,
            StudioArea::Clothing if feet_category => ViewPreset::FeetInspection,
            _ => ViewPreset::FullBody,
        }
    }
}

/// What the UI reads each frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Readout {
    pub protagonist: Protagonist,
    pub model_key: u64,
    pub plan: BodyPlan,
    pub focus: Focus,
    /// The last view requested by name, until the player moves the camera by hand.
    pub view: Option<ViewPreset>,
    pub framing: FramingPreset,
    pub yaw_deg: f32,
    pub elev_deg: f32,
    pub distance: f32,
    pub bounds_known: bool,
    pub transitioning: bool,
}

pub struct StagePresenter {
    camera: StudioCamera,
    protagonist: Protagonist,
    model_key: u64,
    kind: Option<Kind>,
    bounds: Option<CharacterBounds>,
    focus: Focus,
    view: Option<ViewPreset>,
    /// The body view Focus::Body returns to.
    body_view: ViewPreset,
    pub auto_frame: bool,
}

fn manual(i: &CameraInput) -> bool {
    i.drag_dx != 0.0 || i.drag_dy != 0.0 || i.stick_x != 0.0 || i.stick_y != 0.0 || i.wheel_notches != 0.0 || i.zoom_trigger != 0.0
}

impl Default for StagePresenter {
    fn default() -> Self {
        StagePresenter::new()
    }
}

impl StagePresenter {
    /// Lucia in her own model, bounds unknown, FullBody from the front.
    pub fn new() -> StagePresenter {
        StagePresenter {
            camera: StudioCamera::new(),
            protagonist: Protagonist::Lucia,
            model_key: LUCIA_KEY,
            kind: None,
            bounds: None,
            focus: Focus::Body,
            view: Some(ViewPreset::FullBody),
            body_view: ViewPreset::FullBody,
            auto_frame: true,
        }
    }

    pub fn camera(&self) -> &StudioCamera {
        &self.camera
    }

    /// For conventions and tuning (the unproven switches live on the camera).
    pub fn camera_mut(&mut self) -> &mut StudioCamera {
        &mut self.camera
    }

    pub fn bounds(&self) -> Option<CharacterBounds> {
        self.bounds
    }

    /// Who is shown and in which model. A change of protagonist, model or kind drops the bounds (they described the
    /// old model), switches the framing table and eases to the new framing. Returns true when anything changed.
    pub fn set_character(&mut self, protagonist: Protagonist, model_key: u64, kind: Option<Kind>) -> bool {
        if protagonist == self.protagonist && model_key == self.model_key && kind == self.kind {
            return false;
        }
        self.protagonist = protagonist;
        self.model_key = model_key;
        self.kind = kind;
        self.bounds = None;
        self.camera.tuning.framing = BodyPlan::of(kind).framing();
        self.apply_bounds();
        true
    }

    /// The measured size of the shown model. `None` = unknown again (the default size is used).
    pub fn set_bounds(&mut self, bounds: Option<CharacterBounds>) {
        self.bounds = bounds;
        self.apply_bounds();
    }

    fn apply_bounds(&mut self) {
        let h = self.bounds.map(|b| b.height);
        // limits that suit the size: the defaults are tuned for a person, a tiny or huge model needs room
        let base = crate::camera::CameraTuning::default();
        let hm = h.map_or(crate::camera::DEFAULT_HEIGHT_M, |h| h) as f64;
        self.camera.tuning.height_range = (base.height_range.0.min(hm), base.height_range.1.max(hm));
        self.camera.tuning.min_dist = base.min_dist.min(hm * 0.08);
        self.camera.tuning.max_dist = base.max_dist.max(hm * 20.0);
        self.camera.tuning.floor_clearance = base.floor_clearance.min(hm * 0.05);
        self.camera.set_subject([f32::NAN; 3], h, f32::NAN);
        self.camera.set_width(self.bounds.and_then(|b| b.width));
        // re-aim at the current framing under the (possibly new) table; the camera eases there
        let cur = self.camera.framing();
        self.camera.set_framing(cur);
    }

    /// Where the character stands: the ped ORIGIN and the RAW heading (decoded by the camera's conventions).
    /// Returns false when the heading could not be decoded (the old heading stays).
    pub fn set_pose_raw(&mut self, origin: [f32; 3], raw_heading: f32) -> bool {
        let h = self.bounds.map(|b| b.height);
        self.camera.set_subject_raw(origin, h, raw_heading)
    }

    pub fn set_aspect(&mut self, aspect: f32) {
        self.camera.set_aspect(aspect);
    }

    /// Asks for a named view. Face close-up is Face focus; everything else is Body focus (framing views also
    /// become the view Focus::Body returns to).
    pub fn select_view(&mut self, v: ViewPreset) {
        self.camera.set_view(v);
        self.view = Some(v);
        match v {
            ViewPreset::FaceCloseUp => self.focus = Focus::Face,
            ViewPreset::FullBody | ViewPreset::UpperBody | ViewPreset::FeetInspection => {
                self.focus = Focus::Body;
                self.body_view = v;
            }
            _ => {}
        }
    }

    /// Body or face focus. Body returns to the last body view (full body at first).
    pub fn set_focus(&mut self, f: Focus) {
        match f {
            Focus::Face => self.select_view(ViewPreset::FaceCloseUp),
            Focus::Body => self.select_view(self.body_view),
        }
    }

    /// The player moved to another screen. Frames once (when `auto_frame`), never locks.
    pub fn area_changed(&mut self, area: StudioArea, feet_category: bool) {
        if self.auto_frame {
            self.select_view(area.default_view(feet_category));
        }
    }

    /// Back to the default view (front, full body, no zoom offset).
    pub fn reset(&mut self) {
        self.camera.reset();
        self.view = Some(ViewPreset::FullBody);
        self.focus = Focus::Body;
        self.body_view = ViewPreset::FullBody;
    }

    /// One fixed-or-variable step with the player's input; returns the camera to write. Any manual input ends the
    /// "named view" state (the camera is no longer on a preset).
    pub fn frame(&mut self, dt_ms: f32, input: &CameraInput) -> CameraMode {
        if manual(input) {
            self.view = None;
        }
        self.camera.step(dt_ms, input);
        self.camera.camera_mode()
    }

    /// Same as `frame` with keyboard keys as the stick/trigger.
    pub fn frame_keys(&mut self, dt_ms: f32, keys: &CameraKeys, base: &CameraInput) -> CameraMode {
        let k = keys.to_input();
        let merged = CameraInput {
            stick_x: (base.stick_x + k.stick_x).clamp(-1.0, 1.0),
            stick_y: (base.stick_y + k.stick_y).clamp(-1.0, 1.0),
            zoom_trigger: (base.zoom_trigger + k.zoom_trigger).clamp(-1.0, 1.0),
            ..*base
        };
        self.frame(dt_ms, &merged)
    }

    pub fn readout(&self) -> Readout {
        Readout {
            protagonist: self.protagonist,
            model_key: self.model_key,
            plan: BodyPlan::of(self.kind),
            focus: self.focus,
            view: self.view,
            framing: self.camera.framing(),
            yaw_deg: self.camera.yaw_deg(),
            elev_deg: self.camera.elev_deg(),
            distance: self.camera.distance(),
            bounds_known: self.bounds.is_some(),
            transitioning: self.camera.transitioning(),
        }
    }
}
