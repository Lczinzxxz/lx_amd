//! Studio camera mathematics: orbit, framing presets, smoothing, and the gameplay <-> studio blend. Pure: no game
//! access, no clock (time arrives as `dt_ms`), no dependencies. The DLL feeds it input and writes the result
//! (`CameraMode::Studio` or `CameraPose`) into the game's camera block; stopping the writes is the whole exit.
//!
//! Relation to `preview::Orbit`: SUPERSEDED for the studio, deliberately. `Orbit` clamps distance to [0.5, 6] m
//! and wraps yaw, which would block a Face close-up (about 0.4 m) and cannot express a floor plane, per-channel
//! smoothing or height-based framing. `Orbit` and the `Preview` trait are left untouched (nothing implements them).
//!
//! CONVENTIONS (all in `CameraConventions`, flip there after a runtime check; one function each):
//! - World up is +Z, right-handed. CONFIRMED: menyoo-src/repo/src/hook.rs:1421 ("right-handed Z-up").
//! - Look basis from yaw psi / pitch th (radians): fwd=[cos th cos psi, cos th sin psi, sin th], right=[sin psi,
//!   -cos psi, 0], up=[-sin th cos psi, -sin th sin psi, cos th]. CONFIRMED: hook.rs:1428-1432 (`look_basis`).
//! - Heading h (degrees): ped forward = [-sin h, cos h, 0], right = [cos h, sin h, 0], i.e. counter-clockwise from
//!   +Y seen from above. CONFIRMED in Menyoo: hook.rs:33589-33592 and 33477-33480 (matrix built from heading),
//!   33677 (inverse `atan2(-fx, fy)`). UNPROVEN for THIS game's `Pose.heading` (units and sign): check at run time.
//! - Mouse: dragging right turns the look yaw by -dx (hook.rs:1502), dragging down lowers the look pitch by dy
//!   (hook.rs:1510). Same here: drag right moves the camera toward the character's right side.
//! - FOV block value is a VERTICAL fov in degrees (Menyoo clamp 10..125). UNPROVEN (C-preview-camera.md and AB3
//!   both say so); `vertical_fov: false` makes the block value horizontal and converts through the aspect ratio.
//! - The anchor is the character's FEET. Whether the ped origin at +0x70 is the feet is UNPROVEN
//!   (`origin_above_feet`, used by `set_subject_origin`).
//! - Angles stored here: `yaw` = camera position around the character in degrees, 0 = in front (looking at the
//!   face), positive = toward the character's LEFT; `elev` = camera elevation above the target in degrees
//!   (positive = camera above, looking down; the game-style look pitch is `-elev`).

use std::f64::consts::PI;

pub const DEFAULT_HEIGHT_M: f32 = 1.75;
pub const DEFAULT_FOV_DEG: f32 = 45.0;
pub const DEFAULT_ELEV_DEG: f64 = 8.0;

/// How the raw heading value read from the game maps to degrees. The ped's heading slot (ped+0x50) was observed in
/// about -1..1, so it is NOT degrees; which encoding it is stays UNPROVEN and is chosen here, never hard-coded
/// elsewhere. The three single-value encodings below are candidates, not findings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeadingEncoding {
    /// The value is degrees already (the pre-proof default).
    Degrees,
    Radians,
    /// -1..1 is a half turn each way: degrees = raw * 180.
    HalfTurns,
    /// raw = sin(heading). One value cannot say front from back: the principal branch (-90..90) is used, the other
    /// branch is `CameraConventions::heading_branch_flip`.
    SinOfHeading,
    /// raw = cos(heading). Principal branch 0..180; the mirrored branch is `heading_branch_flip`.
    CosOfHeading,
}

/// Conventions that a run-time check may need to flip. Defaults are the CONFIRMED-in-Menyoo values. Every field
/// here is one switch: flipping it flips exactly one behaviour, consistently for mouse, stick and keyboard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraConventions {
    /// +1.0: heading is counter-clockwise from +Y (Menyoo). -1.0 flips the sense. UNPROVEN for this game.
    pub heading_sign: f64,
    /// Added to the heading (degrees) after the sign, for a different zero direction. UNPROVEN, 0.
    pub heading_offset_deg: f64,
    /// Unit/encoding of the raw heading handed to `decode_heading` / `StudioCamera::set_subject_raw`. UNPROVEN.
    pub heading_encoding: HeadingEncoding,
    /// For the ambiguous single-value encodings (sin, cos): take the other solution. UNPROVEN.
    pub heading_branch_flip: bool,
    /// true: the block's FOV is vertical. UNPROVEN.
    pub vertical_fov: bool,
    /// Distance from the ped origin down to the feet in metres (used by `set_subject_origin`). UNPROVEN, 0.
    pub origin_above_feet: f32,
    /// +1.0: dragging right moves the camera toward the character's right. -1.0 flips. UNPROVEN.
    pub drag_x_sign: f64,
    /// +1.0: dragging down raises the camera. -1.0 flips. UNPROVEN.
    pub drag_y_sign: f64,
    /// +1.0: stick right moves the camera toward the character's right. -1.0 flips. UNPROVEN.
    pub stick_x_sign: f64,
    /// +1.0: stick up lowers the camera (look up), like the game's look stick. -1.0 flips. UNPROVEN.
    pub stick_y_sign: f64,
}

impl Default for CameraConventions {
    fn default() -> Self {
        CameraConventions {
            heading_sign: 1.0,
            heading_offset_deg: 0.0,
            heading_encoding: HeadingEncoding::Degrees,
            heading_branch_flip: false,
            vertical_fov: true,
            origin_above_feet: 0.0,
            drag_x_sign: 1.0,
            drag_y_sign: 1.0,
            stick_x_sign: 1.0,
            stick_y_sign: 1.0,
        }
    }
}

impl CameraConventions {
    /// The character's forward direction on the ground plane for a heading in degrees.
    pub fn heading_forward_xy(&self, heading_deg: f64) -> [f64; 2] {
        let h = (self.heading_sign * heading_deg + self.heading_offset_deg).rem_euclid(360.0).to_radians();
        [-h.sin(), h.cos()]
    }

    /// Raw heading value from the game to degrees, by `heading_encoding`. `None` for a non-finite value or one that
    /// cannot be a sine/cosine (beyond 1 by more than 0.001); never a guess.
    pub fn decode_heading(&self, raw: f32) -> Option<f32> {
        let r = fin(raw)?;
        let deg = match self.heading_encoding {
            HeadingEncoding::Degrees => r,
            HeadingEncoding::Radians => r.to_degrees(),
            HeadingEncoding::HalfTurns => r * 180.0,
            HeadingEncoding::SinOfHeading => {
                if r.abs() > 1.001 {
                    return None;
                }
                let d = r.clamp(-1.0, 1.0).asin().to_degrees();
                if self.heading_branch_flip { 180.0 - d } else { d }
            }
            HeadingEncoding::CosOfHeading => {
                if r.abs() > 1.001 {
                    return None;
                }
                let d = r.clamp(-1.0, 1.0).acos().to_degrees();
                if self.heading_branch_flip { -d } else { d }
            }
        };
        Some(deg.rem_euclid(360.0) as f32)
    }

    /// When BOTH the sine and the cosine of the heading are known the quadrant is unambiguous. Degrees in 0..360.
    pub fn decode_heading_pair(&self, sin: f32, cos: f32) -> Option<f32> {
        let (s, c) = (fin(sin)?, fin(cos)?);
        if s * s + c * c < 1e-12 {
            return None;
        }
        Some(s.atan2(c).to_degrees().rem_euclid(360.0) as f32)
    }
}

/// Look basis `(right, forward, up)` from yaw and pitch in radians. CONFIRMED against Menyoo hook.rs:1428-1432.
pub fn look_basis(yaw: f64, pitch: f64) -> ([f64; 3], [f64; 3], [f64; 3]) {
    let (sp, cp) = pitch.sin_cos();
    let (sy, cy) = yaw.sin_cos();
    ([sy, -cy, 0.0], [cp * cy, cp * sy, sp], [-sp * cy, -sp * sy, cp])
}

/// Where the camera looks from, as the game's camera block wants it: position, forward and up (unit), vertical or
/// block-convention fov in degrees. Right = forward x up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraPose {
    pub pos: [f32; 3],
    pub forward: [f32; 3],
    pub up: [f32; 3],
    pub fov_deg: f32,
}

impl CameraPose {
    pub fn right(&self) -> [f32; 3] {
        let r = cross(to64(self.forward), to64(self.up));
        to32(norm_or(r, [1.0, 0.0, 0.0]))
    }
    /// A pose looking from `pos` at `target` with world up; a degenerate look (same point, or straight up/down)
    /// keeps a usable basis.
    pub fn look_at(pos: [f32; 3], target: [f32; 3], fov_deg: f32) -> CameraPose {
        let f = norm_or(sub(to64(target), to64(pos)), [0.0, 1.0, 0.0]);
        let r = norm_or(cross(f, [0.0, 0.0, 1.0]), [1.0, 0.0, 0.0]);
        let u = cross(r, f);
        CameraPose { pos, forward: to32(f), up: to32(u), fov_deg }
    }
}

/// Which part of the character a framing preset frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FramingPreset {
    FullBody,
    UpperBody,
    Face,
    Feet,
}

/// Where the camera stands around the character.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnglePreset {
    Front,
    /// Camera at the character's left side.
    SideLeft,
    /// Camera at the character's right side.
    SideRight,
    Back,
    /// Front, turned toward the character's right.
    ThreeQuarter,
    /// Front, turned toward the character's left.
    ThreeQuarterLeft,
}

impl AnglePreset {
    /// Camera yaw in degrees (0 = front, positive toward the character's left).
    pub fn yaw_deg(self) -> f64 {
        match self {
            AnglePreset::Front => 0.0,
            AnglePreset::SideLeft => 90.0,
            AnglePreset::SideRight => -90.0,
            AnglePreset::Back => 180.0,
            AnglePreset::ThreeQuarter => -40.0,
            AnglePreset::ThreeQuarterLeft => 40.0,
        }
    }
}

/// The named views the studio offers, as one list of data (`VIEW_PRESETS`): where the camera stands, how high, and
/// what it frames. Angle-only views keep the current framing; framing-only views keep the current angle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewPreset {
    Front,
    SideLeft,
    SideRight,
    Rear,
    ThreeQuarter,
    ThreeQuarterLeft,
    FullBody,
    UpperBody,
    FaceCloseUp,
    FeetInspection,
}

/// One row of the view table. Numbers are TUNABLES (feel, not game truth).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewSpec {
    pub id: ViewPreset,
    pub label: &'static str,
    /// Camera yaw (0 = front, positive toward the character's left); `None` keeps the current angle.
    pub yaw_deg: Option<f64>,
    /// Camera elevation in degrees; `None` keeps the current one.
    pub elev_deg: Option<f64>,
    /// What to frame; `None` keeps the current framing.
    pub framing: Option<FramingPreset>,
}

pub const VIEW_PRESETS: [ViewSpec; 10] = [
    ViewSpec { id: ViewPreset::Front, label: "Front", yaw_deg: Some(0.0), elev_deg: None, framing: None },
    ViewSpec { id: ViewPreset::SideLeft, label: "Left side", yaw_deg: Some(90.0), elev_deg: None, framing: None },
    ViewSpec { id: ViewPreset::SideRight, label: "Right side", yaw_deg: Some(-90.0), elev_deg: None, framing: None },
    ViewSpec { id: ViewPreset::Rear, label: "Rear", yaw_deg: Some(180.0), elev_deg: None, framing: None },
    ViewSpec { id: ViewPreset::ThreeQuarter, label: "Three-quarter", yaw_deg: Some(-40.0), elev_deg: None, framing: None },
    ViewSpec { id: ViewPreset::ThreeQuarterLeft, label: "Three-quarter L", yaw_deg: Some(40.0), elev_deg: None, framing: None },
    ViewSpec { id: ViewPreset::FullBody, label: "Full body", yaw_deg: None, elev_deg: Some(DEFAULT_ELEV_DEG), framing: Some(FramingPreset::FullBody) },
    ViewSpec { id: ViewPreset::UpperBody, label: "Upper body", yaw_deg: None, elev_deg: Some(DEFAULT_ELEV_DEG), framing: Some(FramingPreset::UpperBody) },
    ViewSpec { id: ViewPreset::FaceCloseUp, label: "Face", yaw_deg: None, elev_deg: Some(4.0), framing: Some(FramingPreset::Face) },
    ViewSpec { id: ViewPreset::FeetInspection, label: "Feet", yaw_deg: None, elev_deg: Some(24.0), framing: Some(FramingPreset::Feet) },
];

impl ViewPreset {
    pub const ALL: [ViewPreset; 10] = [
        ViewPreset::Front,
        ViewPreset::SideLeft,
        ViewPreset::SideRight,
        ViewPreset::Rear,
        ViewPreset::ThreeQuarter,
        ViewPreset::ThreeQuarterLeft,
        ViewPreset::FullBody,
        ViewPreset::UpperBody,
        ViewPreset::FaceCloseUp,
        ViewPreset::FeetInspection,
    ];

    pub fn spec(self) -> &'static ViewSpec {
        VIEW_PRESETS.iter().find(|v| v.id == self).expect("every preset has a row")
    }

    pub fn label(self) -> &'static str {
        self.spec().label
    }
}

/// Keyboard equivalents of the right stick and the triggers. Held keys; each pair cancels when both are down.
/// They go through the SAME `CameraInput` fields as a stick, so every stick convention applies to them unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CameraKeys {
    pub orbit_left: bool,
    pub orbit_right: bool,
    pub orbit_up: bool,
    pub orbit_down: bool,
    pub zoom_in: bool,
    pub zoom_out: bool,
}

impl CameraKeys {
    /// Held keys as one step of input (full deflection).
    pub fn to_input(&self) -> CameraInput {
        let ax = |neg: bool, pos: bool| (pos as i8 - neg as i8) as f32;
        CameraInput {
            stick_x: ax(self.orbit_left, self.orbit_right),
            stick_y: ax(self.orbit_down, self.orbit_up),
            zoom_trigger: ax(self.zoom_out, self.zoom_in),
            ..CameraInput::default()
        }
    }
}

/// One framed region, as fractions of the character's height H. TUNABLES, to be measured in game (AB3 E3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shot {
    /// Height of the look-at point above the feet, fraction of H.
    pub target: f64,
    /// Height of the region that must fit the view, fraction of H.
    pub extent: f64,
    /// Width of the region that must fit the view, fraction of H (arms and shoulders).
    pub width: f64,
}

/// The framing table: every number here is a guess to be measured, none is asserted as game truth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Framing {
    pub full_body: Shot,
    pub upper_body: Shot,
    pub face: Shot,
    pub feet: Shot,
    /// Safety margin multiplied onto the distance (> 1 leaves empty border).
    pub margin: f64,
}

impl Default for Framing {
    fn default() -> Self {
        Framing {
            full_body: Shot { target: 0.50, extent: 1.00, width: 0.50 },
            upper_body: Shot { target: 0.74, extent: 0.50, width: 0.42 },
            face: Shot { target: 0.93, extent: 0.17, width: 0.15 },
            feet: Shot { target: 0.06, extent: 0.14, width: 0.30 },
            margin: 1.15,
        }
    }
}

impl Framing {
    pub fn shot(&self, p: FramingPreset) -> Shot {
        match p {
            FramingPreset::FullBody => self.full_body,
            FramingPreset::UpperBody => self.upper_body,
            FramingPreset::Face => self.face,
            FramingPreset::Feet => self.feet,
        }
    }

    /// Distance from the camera to the look-at point so the shot fits the VERTICAL fov and the aspect ratio:
    /// `d = (extent*H/2) / tan(vfov/2) * margin` (AB3 section 3), and the same for the width against the
    /// horizontal fov; the larger wins. Unclamped; inputs must already be sane.
    pub fn distance(&self, p: FramingPreset, height: f64, vfov_deg: f64, aspect: f64) -> f64 {
        self.distance_scaled(p, height, vfov_deg, aspect, 1.0)
    }

    /// `distance` with the shot's width multiplied by `width_scale` (a model wider or narrower than the table
    /// assumes). The vertical extent is never scaled.
    pub fn distance_scaled(&self, p: FramingPreset, height: f64, vfov_deg: f64, aspect: f64, width_scale: f64) -> f64 {
        let s = self.shot(p);
        let t = (vfov_deg.to_radians() / 2.0).tan();
        let dv = (s.extent * height / 2.0) / t;
        let dh = (s.width * width_scale * height / 2.0) / (t * aspect);
        dv.max(dh) * self.margin
    }
}

/// Everything adjustable about feel and limits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraTuning {
    pub framing: Framing,
    pub mouse_deg_per_px: f64,
    /// Full stick deflection, degrees per second.
    pub stick_deg_per_s: f64,
    /// Distance factor per wheel notch (< 1: a positive notch zooms in).
    pub wheel_factor: f64,
    /// Trigger zoom: natural-log distance change per second at full deflection.
    pub trigger_ln_per_s: f64,
    /// Smoothing time constants (ms) for manual input and for preset transitions.
    pub tau_manual_ms: f64,
    pub tau_preset_ms: f64,
    pub min_dist: f64,
    pub max_dist: f64,
    pub min_elev_deg: f64,
    pub max_elev_deg: f64,
    /// The camera never goes below anchor.z + this.
    pub floor_clearance: f64,
    pub max_dt_ms: f64,
    pub height_range: (f64, f64),
    pub fov_range: (f64, f64),
    pub aspect_range: (f64, f64),
}

impl Default for CameraTuning {
    fn default() -> Self {
        CameraTuning {
            framing: Framing::default(),
            mouse_deg_per_px: 0.25,
            stick_deg_per_s: 120.0,
            wheel_factor: 0.88,
            trigger_ln_per_s: 1.2,
            tau_manual_ms: 60.0,
            tau_preset_ms: 200.0,
            min_dist: 0.15,
            max_dist: 30.0,
            min_elev_deg: -8.0,
            max_elev_deg: 85.0,
            floor_clearance: 0.1,
            max_dt_ms: 250.0,
            height_range: (0.3, 3.0),
            fov_range: (10.0, 125.0),
            aspect_range: (0.2, 6.0),
        }
    }
}

/// One step of input. Non-finite fields are ignored; magnitudes are clamped.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CameraInput {
    /// Mouse drag in pixels this step (right, down positive); a delta, not a rate.
    pub drag_dx: f32,
    pub drag_dy: f32,
    /// Right stick, -1..1, x right, y up; a rate (degrees per second).
    pub stick_x: f32,
    pub stick_y: f32,
    /// Wheel notches this step, positive zooms in.
    pub wheel_notches: f32,
    /// Trigger zoom, -1..1, positive zooms in; a rate.
    pub zoom_trigger: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Chan {
    yaw: f64,
    elev: f64,
    tfrac: f64,
    fov: f64,
    dist: f64,
    h: f64,
}

/// The studio camera: orbit state, smoothing, presets.
#[derive(Clone, Debug)]
pub struct StudioCamera {
    pub conv: CameraConventions,
    pub tuning: CameraTuning,
    anchor: [f64; 3],
    height: f64,
    height_known: bool,
    heading_deg: f64,
    aspect: f64,
    framing: FramingPreset,
    zoom_log: f64,
    cur: Chan,
    goal: Chan,
    vel: Chan,
    preset_active: bool,
    width_m: Option<f64>,
}

struct Solved {
    pos: [f64; 3],
    target: [f64; 3],
    fov: f64,
}

fn fin(v: f32) -> Option<f64> {
    if v.is_finite() { Some(v as f64) } else { None }
}
fn to64(v: [f32; 3]) -> [f64; 3] {
    [v[0] as f64, v[1] as f64, v[2] as f64]
}
fn to32(v: [f64; 3]) -> [f32; 3] {
    [v[0] as f32, v[1] as f32, v[2] as f32]
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn norm_or(v: [f64; 3], fallback: [f64; 3]) -> [f64; 3] {
    let l = dot(v, v).sqrt();
    if l.is_finite() && l > 1e-12 { [v[0] / l, v[1] / l, v[2] / l] } else { fallback }
}
/// One exact step of a critically damped spring toward `g` with angular rate `w` (1/s). Snaps (and zeroes the
/// velocity) once both the error and the speed are below `eps` and `veps`.
fn spring(x: &mut f64, v: &mut f64, g: f64, w: f64, dt: f64, eps: f64, veps: f64) {
    let d = *x - g;
    let e = (-w * dt).exp();
    let t = *v + w * d;
    *x = g + (d + t * dt) * e;
    *v = (*v - w * t * dt) * e;
    if (*x - g).abs() < eps && v.abs() < veps {
        *x = g;
        *v = 0.0;
    }
}
fn wrap180(a: f64) -> f64 {
    let r = (a + 180.0).rem_euclid(360.0) - 180.0;
    r
}

impl Default for StudioCamera {
    fn default() -> Self {
        StudioCamera::new()
    }
}

impl StudioCamera {
    /// A camera at the Front / FullBody default, unknown height (`DEFAULT_HEIGHT_M`), anchor at the origin.
    pub fn new() -> StudioCamera {
        let tuning = CameraTuning::default();
        let h = DEFAULT_HEIGHT_M as f64;
        let cur = Chan { yaw: 0.0, elev: DEFAULT_ELEV_DEG, tfrac: tuning.framing.full_body.target, fov: DEFAULT_FOV_DEG as f64, dist: 0.0, h };
        let mut c = StudioCamera {
            conv: CameraConventions::default(),
            tuning,
            anchor: [0.0; 3],
            height: h,
            height_known: false,
            heading_deg: 0.0,
            aspect: 16.0 / 9.0,
            framing: FramingPreset::FullBody,
            zoom_log: 0.0,
            cur,
            goal: cur,
            vel: Chan { yaw: 0.0, elev: 0.0, tfrac: 0.0, fov: 0.0, dist: 0.0, h: 0.0 },
            preset_active: false,
            width_m: None,
        };
        c.refresh_goal();
        c.cur.dist = c.goal.dist;
        c
    }

    // ---- subject --------------------------------------------------------------------------------------------

    /// Sets what is being looked at. `anchor` = the character's feet. A non-finite component keeps the old value.
    /// `height` unknown: pass `None`; the default is used and `height_known()` stays false.
    pub fn set_subject(&mut self, anchor: [f32; 3], height: Option<f32>, heading_deg: f32) {
        for i in 0..3 {
            if let Some(v) = fin(anchor[i]) {
                self.anchor[i] = v.clamp(-1.0e7, 1.0e7);
            }
        }
        match height.and_then(fin) {
            Some(h) => {
                self.height = h.clamp(self.tuning.height_range.0, self.tuning.height_range.1);
                self.height_known = true;
            }
            None => {
                if height.is_none() {
                    self.height = DEFAULT_HEIGHT_M as f64;
                    self.height_known = false;
                }
            }
        }
        if let Some(h) = fin(heading_deg) {
            self.heading_deg = h.rem_euclid(360.0);
        }
        self.refresh_goal();
    }

    /// Like `set_subject` but the position is the ped ORIGIN; `conv.origin_above_feet` is subtracted from z.
    pub fn set_subject_origin(&mut self, origin: [f32; 3], height: Option<f32>, heading_deg: f32) {
        let mut a = origin;
        a[2] -= self.conv.origin_above_feet;
        self.set_subject(a, height, heading_deg);
    }

    /// Like `set_subject_origin` but the heading is the game's RAW value, decoded by `conv.heading_encoding`.
    /// Returns false (heading unchanged) when the raw value cannot be decoded.
    pub fn set_subject_raw(&mut self, origin: [f32; 3], height: Option<f32>, raw_heading: f32) -> bool {
        match self.conv.decode_heading(raw_heading) {
            Some(deg) => {
                self.set_subject_origin(origin, height, deg);
                true
            }
            None => {
                self.set_subject_origin(origin, height, f32::NAN);
                false
            }
        }
    }

    /// Sets the character's horizontal extent in metres (its widest dimension), so wide models (arms out, animals)
    /// still fit the width of the frame. `None` or a non-positive value = unknown: the human-proportioned table
    /// is used as is. The face shot ignores it (a head is not as wide as the body).
    pub fn set_width(&mut self, width_m: Option<f32>) {
        self.width_m = width_m.and_then(fin).filter(|w| *w > 0.0).map(|w| w.clamp(0.05, 50.0));
        self.refresh_goal();
    }

    pub fn width(&self) -> Option<f32> {
        self.width_m.map(|w| w as f32)
    }

    /// Heading in degrees as stored (after decoding, before the sign convention).
    pub fn heading_deg(&self) -> f32 {
        self.heading_deg as f32
    }

    /// Width / height of the render target; framing is recomputed. Non-finite is ignored.
    pub fn set_aspect(&mut self, aspect: f32) {
        if let Some(a) = fin(aspect) {
            self.aspect = a.clamp(self.tuning.aspect_range.0, self.tuning.aspect_range.1);
            self.refresh_goal();
        }
    }

    /// Sets the (block-convention) fov in degrees, clamped to `fov_range`.
    pub fn set_fov(&mut self, fov_deg: f32) {
        if let Some(f) = fin(fov_deg) {
            self.goal.fov = f.clamp(self.tuning.fov_range.0, self.tuning.fov_range.1);
            self.refresh_goal();
        }
    }

    pub fn height(&self) -> f32 {
        self.height as f32
    }
    pub fn height_known(&self) -> bool {
        self.height_known
    }
    pub fn aspect(&self) -> f32 {
        self.aspect as f32
    }
    pub fn framing(&self) -> FramingPreset {
        self.framing
    }
    /// Current camera yaw in degrees, normalised to [-180, 180).
    pub fn yaw_deg(&self) -> f32 {
        wrap180(self.cur.yaw) as f32
    }
    pub fn elev_deg(&self) -> f32 {
        self.effective_elev(&self.cur) as f32
    }
    pub fn distance(&self) -> f32 {
        self.cur.dist as f32
    }
    /// true while a preset transition (or reset) is still moving.
    pub fn transitioning(&self) -> bool {
        self.preset_active
    }

    // ---- presets --------------------------------------------------------------------------------------------

    /// Moves toward an angle preset by the shortest way round. Smooth; interruptible by any input or preset.
    pub fn set_angle(&mut self, a: AnglePreset) {
        self.goal.yaw = self.cur.yaw + wrap180(a.yaw_deg() - self.cur.yaw);
        self.preset_active = true;
    }

    /// Moves toward a framing preset (look-at height and distance); zoom offset is cleared.
    pub fn set_framing(&mut self, p: FramingPreset) {
        self.framing = p;
        self.zoom_log = 0.0;
        self.goal.tfrac = self.tuning.framing.shot(p).target;
        self.preset_active = true;
        self.refresh_goal();
    }

    /// Moves toward a named view (angle, elevation and framing as the table says). Smooth and interruptible. A
    /// framing change clears the zoom offset, an angle-only view keeps it.
    pub fn set_view(&mut self, v: ViewPreset) {
        let spec = v.spec();
        if let Some(y) = spec.yaw_deg {
            self.goal.yaw = self.cur.yaw + wrap180(y - self.cur.yaw);
        }
        if let Some(e) = spec.elev_deg {
            self.goal.elev = e;
        }
        self.preset_active = true;
        match spec.framing {
            Some(f) => self.set_framing(f),
            None => self.refresh_goal(),
        }
    }

    /// Returns to the default view: Front, default elevation, FullBody, no zoom offset. Smooth.
    pub fn reset(&mut self) {
        self.goal.yaw = self.cur.yaw + wrap180(0.0 - self.cur.yaw);
        self.goal.elev = DEFAULT_ELEV_DEG;
        self.set_framing(FramingPreset::FullBody);
    }

    /// Jumps to the goal at once (the blend covers the visual cut).
    pub fn snap_to_goal(&mut self) {
        self.refresh_goal();
        self.cur = self.goal;
        self.vel = Chan { yaw: 0.0, elev: 0.0, tfrac: 0.0, fov: 0.0, dist: 0.0, h: 0.0 };
        self.preset_active = false;
    }

    /// Moves the look-at point up or down by a fraction of H (clamped to 0..1.1). Cleared by the next framing preset.
    pub fn nudge_target(&mut self, delta_frac: f32) {
        if let Some(d) = fin(delta_frac) {
            self.goal.tfrac = (self.goal.tfrac + d.clamp(-1.0, 1.0)).clamp(0.0, 1.1);
        }
    }

    // ---- stepping -------------------------------------------------------------------------------------------

    /// Advances by `dt_ms` (non-finite or negative = 0, clamped to `max_dt_ms`) with this step's input.
    pub fn step(&mut self, dt_ms: f32, input: &CameraInput) {
        let dt_ms = match fin(dt_ms) {
            Some(d) if d > 0.0 => d.min(self.tuning.max_dt_ms),
            _ => 0.0,
        };
        let dt_s = dt_ms / 1000.0;
        let t = self.tuning;
        let mut manual = false;

        let dx = fin(input.drag_dx).unwrap_or(0.0).clamp(-2000.0, 2000.0);
        let dy = fin(input.drag_dy).unwrap_or(0.0).clamp(-2000.0, 2000.0);
        let sx = fin(input.stick_x).unwrap_or(0.0).clamp(-1.0, 1.0);
        let sy = fin(input.stick_y).unwrap_or(0.0).clamp(-1.0, 1.0);
        let wn = fin(input.wheel_notches).unwrap_or(0.0).clamp(-20.0, 20.0);
        let zt = fin(input.zoom_trigger).unwrap_or(0.0).clamp(-1.0, 1.0);

        // drag right = camera toward the character's right (negative yaw); drag down = camera up.
        let cv = &self.conv;
        let dyaw = -dx * cv.drag_x_sign * t.mouse_deg_per_px - sx * cv.stick_x_sign * t.stick_deg_per_s * dt_s;
        let delev = dy * cv.drag_y_sign * t.mouse_deg_per_px - sy * cv.stick_y_sign * t.stick_deg_per_s * dt_s;
        if dyaw != 0.0 || delev != 0.0 || wn != 0.0 || zt != 0.0 {
            manual = true;
        }
        self.goal.yaw += dyaw;
        self.goal.elev += delev;
        self.zoom_log += wn * t.wheel_factor.ln() - zt * t.trigger_ln_per_s * dt_s;
        if manual {
            self.preset_active = false;
        }
        self.refresh_goal();

        if dt_ms > 0.0 {
            // Critically damped spring per channel (exact solution for a constant goal, so the result does not
            // depend on the step size): eases in AND out, keeps its velocity when the goal changes mid-move
            // (interruptible without a pop), never overshoots a static goal.
            let tau = if self.preset_active { t.tau_preset_ms } else { t.tau_manual_ms }.max(1.0);
            let w = 2000.0 / tau;
            let (c, g, v) = (&mut self.cur, &self.goal, &mut self.vel);
            spring(&mut c.yaw, &mut v.yaw, g.yaw, w, dt_s, 0.02, 0.5);
            spring(&mut c.elev, &mut v.elev, g.elev, w, dt_s, 0.02, 0.5);
            spring(&mut c.tfrac, &mut v.tfrac, g.tfrac, w, dt_s, 1e-4, 1e-3);
            spring(&mut c.fov, &mut v.fov, g.fov, w, dt_s, 0.02, 0.5);
            spring(&mut c.dist, &mut v.dist, g.dist, w, dt_s, 5e-4, 1e-2);
            spring(&mut c.h, &mut v.h, g.h, w, dt_s, 1e-4, 1e-3);
        }
        if self.preset_active && self.cur == self.goal {
            self.preset_active = false;
        }
        // keep the unwrapped yaw bounded without changing the view
        let k = (self.cur.yaw / 360.0).trunc() * 360.0;
        if k != 0.0 && self.cur.yaw.abs() > 720.0 {
            self.cur.yaw -= k;
            self.goal.yaw -= k;
        }
        if self.goal.yaw.abs() > 1.0e6 || !self.goal.yaw.is_finite() {
            self.goal.yaw = self.cur.yaw;
        }
    }

    /// True when the camera has reached its goal.
    pub fn settled(&self) -> bool {
        self.cur == self.goal
    }

    // ---- output ---------------------------------------------------------------------------------------------

    pub fn camera_mode(&self) -> crate::world::CameraMode {
        let s = self.solve();
        crate::world::CameraMode::Studio { pos: to32(s.pos), target: to32(s.target), fov_deg: s.fov as f32 }
    }

    /// The same camera as a full basis, for the camera-block writer.
    pub fn pose(&self) -> CameraPose {
        let s = self.solve();
        // look direction from the Menyoo basis so the written matrix matches the confirmed layout
        let d = sub(s.target, s.pos);
        let psi = d[1].atan2(d[0]);
        let th = (d[2] / dot(d, d).sqrt().max(1e-12)).clamp(-1.0, 1.0).asin();
        let (_r, f, u) = look_basis(psi, th);
        CameraPose { pos: to32(s.pos), forward: to32(f), up: to32(u), fov_deg: s.fov as f32 }
    }

    // ---- internals ------------------------------------------------------------------------------------------

    fn vfov_deg(&self, fov_block: f64) -> f64 {
        if self.conv.vertical_fov {
            fov_block
        } else {
            (2.0 * ((fov_block.to_radians() / 2.0).tan() / self.aspect).atan()).to_degrees()
        }
    }

    fn framing_dist(&self) -> f64 {
        let v = self.vfov_deg(self.goal.fov).clamp(1.0, 170.0);
        let ws = match (self.width_m, self.framing) {
            (Some(w), p) if p != FramingPreset::Face => (w / (self.tuning.framing.full_body.width * self.height).max(1e-6)).clamp(0.25, 8.0),
            _ => 1.0,
        };
        self.tuning.framing.distance_scaled(self.framing, self.height, v, self.aspect, ws)
    }

    /// Recomputes the goal distance (framing distance x zoom offset, clamped) and clamps goal angles.
    fn refresh_goal(&mut self) {
        let t = self.tuning;
        let fd = self.framing_dist().max(1e-3);
        let lo = (t.min_dist / fd).ln();
        let hi = ((t.max_dist / fd).ln()).max(lo);
        self.zoom_log = if self.zoom_log.is_finite() { self.zoom_log.clamp(lo, hi) } else { 0.0 };
        self.goal.dist = (fd * self.zoom_log.exp()).clamp(t.min_dist, t.max_dist);
        self.goal.h = self.height;
        self.goal.tfrac = if self.goal.tfrac.is_finite() { self.goal.tfrac.clamp(0.0, 1.1) } else { 0.5 };
        let g = self.goal;
        self.goal.elev = if g.elev.is_finite() { self.clamp_elev(g.elev, g.dist, g.tfrac * g.h) } else { DEFAULT_ELEV_DEG };
        if !self.goal.yaw.is_finite() {
            self.goal.yaw = 0.0;
        }
    }

    /// Lowest elevation that keeps the camera above the floor plane at this distance and target height.
    fn min_elev(&self, dist: f64, target_z: f64) -> f64 {
        let t = &self.tuning;
        let s = ((t.floor_clearance - target_z) / dist.max(1e-6)).clamp(-1.0, 1.0);
        t.min_elev_deg.max(s.asin().to_degrees()).min(t.max_elev_deg)
    }

    fn clamp_elev(&self, e: f64, dist: f64, target_z: f64) -> f64 {
        e.clamp(self.min_elev(dist, target_z), self.tuning.max_elev_deg)
    }

    fn effective_elev(&self, c: &Chan) -> f64 {
        self.clamp_elev(c.elev, c.dist, c.tfrac * c.h)
    }

    fn solve(&self) -> Solved {
        let c = &self.cur;
        let tz = c.tfrac * c.h;
        let target = [self.anchor[0], self.anchor[1], self.anchor[2] + tz];
        let e = self.effective_elev(c).to_radians();
        let d = c.dist.clamp(self.tuning.min_dist, self.tuning.max_dist);
        let f = self.conv.heading_forward_xy(self.heading_deg);
        let (sy, cy) = (c.yaw * PI / 180.0).sin_cos();
        // character forward rotated counter-clockwise by yaw
        let dir = [f[0] * cy - f[1] * sy, f[0] * sy + f[1] * cy];
        let mut pos = [target[0] + d * e.cos() * dir[0], target[1] + d * e.cos() * dir[1], target[2] + d * e.sin()];
        let floor = self.anchor[2] + self.tuning.floor_clearance;
        if pos[2] < floor {
            pos[2] = floor;
        }
        Solved { pos, target, fov: c.fov.clamp(self.tuning.fov_range.0, self.tuning.fov_range.1) }
    }
}

// ---- gameplay <-> studio blend ------------------------------------------------------------------------------

/// Ease in/out (smoothstep) of elapsed/duration. 0 at or before the start, exactly 1 at or after the end;
/// non-finite elapsed counts as 0; duration <= 0 (or non-finite) means an immediate 1.
pub fn blend_factor(elapsed_ms: f32, duration_ms: f32) -> f32 {
    if !duration_ms.is_finite() || duration_ms <= 0.0 {
        return 1.0;
    }
    if !elapsed_ms.is_finite() || elapsed_ms <= 0.0 {
        return 0.0;
    }
    if elapsed_ms >= duration_ms {
        return 1.0;
    }
    let t = elapsed_ms / duration_ms;
    t * t * (3.0 - 2.0 * t)
}

fn slerp(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    let d = dot(a, b).clamp(-1.0, 1.0);
    if d < -0.9995 {
        return if t < 0.5 { a } else { b };
    }
    if d > 0.9995 {
        let l = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];
        return norm_or(l, a);
    }
    let w = d.acos();
    let (s, sa, sb) = (w.sin(), ((1.0 - t) * w).sin(), (t * w).sin());
    norm_or([(a[0] * sa + b[0] * sb) / s, (a[1] * sa + b[1] * sb) / s, (a[2] * sa + b[2] * sb) / s], a)
}

/// Interpolates between two poses by the eased factor of `elapsed/duration`: position and fov linearly, forward and
/// up by spherical interpolation, then re-orthonormalised. Exactly `from` at 0 and exactly `to` at 1.
pub fn blend_poses(from: &CameraPose, to: &CameraPose, elapsed_ms: f32, duration_ms: f32) -> CameraPose {
    let k = blend_factor(elapsed_ms, duration_ms);
    if k <= 0.0 {
        return *from;
    }
    if k >= 1.0 {
        return *to;
    }
    let k = k as f64;
    let lerp = |a: f32, b: f32| (a as f64 + (b as f64 - a as f64) * k) as f32;
    let f = slerp(norm_or(to64(from.forward), [0.0, 1.0, 0.0]), norm_or(to64(to.forward), [0.0, 1.0, 0.0]), k);
    let u0 = slerp(norm_or(to64(from.up), [0.0, 0.0, 1.0]), norm_or(to64(to.up), [0.0, 0.0, 1.0]), k);
    let r = norm_or(cross(f, u0), [1.0, 0.0, 0.0]);
    let u = cross(r, f);
    CameraPose {
        pos: [lerp(from.pos[0], to.pos[0]), lerp(from.pos[1], to.pos[1]), lerp(from.pos[2], to.pos[2])],
        forward: to32(f),
        up: to32(u),
        fov_deg: lerp(from.fov_deg, to.fov_deg),
    }
}

/// Entering: from the game's CURRENT gameplay pose (re-read every frame) to the studio pose.
pub fn blend_from_gameplay(gameplay: &CameraPose, studio: &CameraPose, elapsed_ms: f32, duration_ms: f32) -> CameraPose {
    blend_poses(gameplay, studio, elapsed_ms, duration_ms)
}

/// Leaving: from the last studio pose to the CURRENT gameplay pose (keeps updating); once `blend_factor` is 1 the
/// caller stops writing. A fault or a loading screen: stop writing at once, there is no state to unwind.
pub fn blend_to_gameplay(studio: &CameraPose, gameplay: &CameraPose, elapsed_ms: f32, duration_ms: f32) -> CameraPose {
    blend_poses(studio, gameplay, elapsed_ms, duration_ms)
}
