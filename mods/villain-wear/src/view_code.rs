//! The view code of a card or a menu view: which section camera view, from which side, and the parlor-calibrated
//! preset for a tattoo's place (bone, distance, azimuth). The menu frames a hovered tattoo with it (`tattoo_menu_frame`)
//! and the parlor uses the place names; the card capture of the testkit builds its jobs from the same codes.

/// Section camera views in `section_cam::View` order (`view_index`), as index tokens.
pub const VIEW_TOKENS: [&str; 16] = [
    "whole", "upper", "legs", "feet", "head", "face", "neck", "ear", "wrist", "hand", "hips", "nails", "hat", "left_wrist", "pelvis_close", "tail",
];

/// The view token of a view code (the turn bits, `aim_code`, are not part of it: the cache's view column stays one of
/// `VIEW_TOKENS`).
pub fn view_token(v: Code) -> &'static str {
    VIEW_TOKENS.get(code_view(v) as usize).copied().unwrap_or("whole")
}

/// A job's view code (u16): bits 0..3 the section view index, 4..5 the side quadrant, 6 parlor, 7 nails,
/// 8..11 + 13..15 a 7-bit aim/parlor-preset index (0 = none, 1..14 = legacy `AIM_BONES`, 15.. = `PARLOR_PRESETS`),
/// 12 on the clean Lucia copy instead of the Mandy parlor copy (`LUCIA_BIT`).
pub type Code = u16;

/// Legacy aim bones (indices 1..14, bits 8..11 with bits 13..15 = 0).
pub const AIM_BONES: [(&str, f32); 15] = [
    ("", 0.0),
    ("skel_l_thigh", 1.0),
    ("skel_r_thigh", 1.0),
    ("skel_l_calf", 0.95),
    ("skel_r_calf", 0.95),
    ("earrig_l_lobe", 0.6),
    ("earrig_r_lobe", 0.6),
    ("skel_l_hand", 0.6),
    ("skel_r_hand", 0.6),
    ("skel_l_forearm", 0.9),
    ("skel_r_forearm", 0.9),
    ("skel_l_upperarm", 0.95),
    ("skel_r_upperarm", 0.95),
    ("skel_l_foot", 0.7),
    ("skel_r_foot", 0.7),
];

/// Parlor-calibrated tattoo camera preset (exact bone, distance at 32 deg FOV, anatomical azimuth:
/// 0 deg = front, +90 deg = ped left, 180 deg = back, -90 deg = ped right, vertical offset `dz` in metres,
/// and `raw_bone` to aim directly at a limb joint instead of lerping down the limb).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParlorPreset {
    /// Bone name (empty = view's own target, e.g. torso side).
    pub bone: &'static str,
    /// Distance in metres at 32 deg FOV.
    pub dist: f32,
    /// Anatomical azimuth in degrees.
    pub az_deg: f32,
    /// Vertical target offset in metres (+ = up).
    pub dz: f32,
    /// Aim directly at `bone` joint without `cam_frame::limb_end` lerp (e.g. knee = `skel_*_calf`, elbow = `skel_*_forearm`).
    pub raw_bone: bool,
}

const fn pp(bone: &'static str, dist: f32, az_deg: f32) -> ParlorPreset {
    ParlorPreset { bone, dist, az_deg, dz: 0.0, raw_bone: false }
}

const fn pp_ext(bone: &'static str, dist: f32, az_deg: f32, dz: f32, raw_bone: bool) -> ParlorPreset {
    ParlorPreset { bone, dist, az_deg, dz, raw_bone }
}

const PRESET_BASE: usize = AIM_BONES.len();

#[repr(usize)]
#[derive(Clone, Copy)]
enum P {
    FaceSideR = 0,
    FaceSideL,
    FaceFront,
    EarL,
    EarR,
    EarBackL,
    EarBackR,
    NeckSideR,
    NeckSideL,
    NeckFront,
    NeckBack,
    Chest,
    Collar,
    SternumFullFront,
    Abdomen,
    ObliqueL,
    ObliqueR,
    BackFull,
    BackUpper,
    BackLower,
    Butt,
    UpperArmOuterL,
    UpperArmOuterR,
    ShoulderL,
    ShoulderR,
    ArmSleeveL,
    ArmSleeveR,
    BackUpperArmL,
    BackUpperArmR,
    InnerBicepL,
    InnerBicepR,
    InsideElbowL,
    InsideElbowR,
    ElbowBackL,
    ElbowBackR,
    ForearmOuterL,
    ForearmOuterR,
    ForearmInnerL,
    ForearmInnerR,
    ForearmBackL,
    ForearmBackR,
    WristInnerL,
    WristInnerR,
    WristOuterL,
    WristOuterR,
    WristBackL,
    WristBackR,
    HandL,
    HandR,
    ThighFrontL,
    ThighFrontR,
    HipOuterThighL,
    HipOuterThighR,
    KneeFrontL,
    KneeFrontR,
    KneeBackL,
    KneeBackR,
    CalfInnerL,
    CalfInnerR,
    CalfFrontL,
    CalfFrontR,
    CalfOuterL,
    CalfOuterR,
    AnkleOuterL,
    AnkleOuterR,
    AnkleInnerL,
    AnkleInnerR,
    AnkleBackL,
    AnkleBackR,
    FootL,
    FootR,
    BackLegL,
    BackLegR,
    BackThighL,
    BackThighR,
}

pub const PARLOR_PRESETS: [ParlorPreset; 75] = [
    // Face & ears (compensate for Mandy's slight rightward head turn in idle pose)
    pp("skel_head", 0.55, -40.0),                       // FaceSideR
    pp("skel_head", 0.55, 41.0),                        // FaceSideL
    pp("skel_head", 0.55, 0.0),                         // FaceFront
    pp_ext("earrig_l_lobe", 0.50, 95.0, 0.02, false),   // EarL (left ear front/side)
    pp_ext("earrig_r_lobe", 0.50, -55.0, 0.02, false),  // EarR (right ear front/side)
    pp_ext("earrig_l_lobe", 0.50, 130.0, 0.02, false),  // EarBackL (behind left ear)
    pp_ext("earrig_r_lobe", 0.50, -125.0, 0.02, false), // EarBackR (behind right ear)
    // Neck
    pp("skel_neck1", 0.52, -74.0),                      // NeckSideR
    pp("skel_neck1", 0.52, 79.0),                       // NeckSideL
    pp_ext("skel_neck1", 0.56, 0.0, -0.02, false),      // NeckFront
    pp("skel_neck1", 0.56, 180.0),                      // NeckBack (nape / upper-mid)
    // Torso front & sides
    pp_ext("skel_spine3", 0.85, 0.0, 0.12, false),      // Chest (upper chest / sternum, raised above bra line)
    pp_ext("skel_neck1", 0.68, 0.0, -0.06, false),      // Collar (collarbone left/right/centre)
    pp("skel_spine3", 1.20, 0.0),                       // SternumFullFront
    pp("skel_spine2", 0.94, 0.0),                       // Abdomen
    pp_ext("skel_spine2", 0.82, 55.0, 0.05, false),     // ObliqueL (front-3/4 past hanging arm)
    pp_ext("skel_spine2", 0.82, -55.0, 0.05, false),    // ObliqueR (front-3/4 past hanging arm)
    // Back
    pp("skel_spine3", 1.20, 180.0),                     // BackFull
    pp_ext("skel_spine3", 0.92, 180.0, 0.15, false),    // BackUpper (shoulder blades / traps)
    pp_ext("skel_pelvis", 0.82, 180.0, 0.12, false),    // BackLower (lower back above hips)
    pp("skel_pelvis", 0.79, 180.0),                     // Butt
    // Arms
    pp("skel_l_upperarm", 0.78, 72.0),                  // UpperArmOuterL
    pp("skel_r_upperarm", 0.78, -72.0),                 // UpperArmOuterR
    pp("skel_l_upperarm", 0.85, 73.0),                  // ShoulderL
    pp("skel_r_upperarm", 0.85, -73.0),                 // ShoulderR
    pp_ext("skel_l_forearm", 1.15, 70.0, 0.0, true),    // ArmSleeveL (elbow midpoint, full shoulder-to-wrist sleeve)
    pp_ext("skel_r_forearm", 1.15, -70.0, 0.0, true),   // ArmSleeveR
    pp("skel_l_upperarm", 0.72, 135.0),                 // BackUpperArmL
    pp("skel_r_upperarm", 0.72, -135.0),                // BackUpperArmR
    pp("skel_l_upperarm", 0.65, 22.0),                  // InnerBicepL (same-side front-3/4, avoids chest occlusion)
    pp("skel_r_upperarm", 0.65, -22.0),                 // InnerBicepR
    pp_ext("skel_l_forearm", 0.79, -25.0, 0.0, true),   // InsideElbowL
    pp_ext("skel_r_forearm", 0.79, 25.0, 0.0, true),    // InsideElbowR
    pp_ext("skel_l_forearm", 0.65, 155.0, 0.0, true),   // ElbowBackL (raw elbow joint from rear-outer)
    pp_ext("skel_r_forearm", 0.65, -155.0, 0.0, true),  // ElbowBackR
    pp("skel_l_forearm", 0.72, 68.0),                   // ForearmOuterL
    pp("skel_r_forearm", 0.72, -75.0),                  // ForearmOuterR
    pp("skel_l_forearm", 0.60, -35.0),                  // ForearmInnerL (diagonal across front onto palm-side)
    pp("skel_r_forearm", 0.60, 35.0),                   // ForearmInnerR
    pp("skel_l_forearm", 0.68, 158.0),                  // ForearmBackL (rear-outer so hip doesn't clip forearm)
    pp("skel_r_forearm", 0.68, -158.0),                 // ForearmBackR
    // Wrists & hands
    pp_ext("skel_l_hand", 0.50, 14.0, 0.03, true),      // WristInnerL (raw wrist joint from same-side front)
    pp_ext("skel_r_hand", 0.50, -14.0, 0.03, true),     // WristInnerR
    pp_ext("skel_l_hand", 0.52, 75.0, 0.03, true),      // WristOuterL
    pp_ext("skel_r_hand", 0.52, -75.0, 0.03, true),     // WristOuterR
    pp_ext("skel_l_hand", 0.52, 130.0, 0.03, true),     // WristBackL
    pp_ext("skel_r_hand", 0.52, -130.0, 0.03, true),    // WristBackR
    pp_ext("skel_l_hand", 0.46, 78.0, -0.05, false),    // HandL (side-on back of hand & fingers, clears hip)
    pp_ext("skel_r_hand", 0.46, -78.0, -0.05, false),   // HandR
    // Legs, knees, ankles & feet
    pp("skel_l_thigh", 0.97, 0.0),                      // ThighFrontL
    pp("skel_r_thigh", 0.97, 0.0),                      // ThighFrontR
    pp("skel_l_thigh", 0.88, 52.0),                     // HipOuterThighL (front-3/4 clears hanging hand)
    pp("skel_r_thigh", 0.88, -52.0),                    // HipOuterThighR
    pp_ext("skel_l_calf", 0.85, 0.0, 0.0, true),        // KneeFrontL (raw knee joint, no calf lerp)
    pp_ext("skel_r_calf", 0.85, 0.0, 0.0, true),        // KneeFrontR
    pp_ext("skel_l_calf", 0.85, 180.0, 0.0, true),      // KneeBackL
    pp_ext("skel_r_calf", 0.85, 180.0, 0.0, true),      // KneeBackR
    pp("skel_l_calf", 0.72, -32.0),                     // CalfInnerL (angled across gap onto inner calf)
    pp("skel_r_calf", 0.72, 32.0),                      // CalfInnerR
    pp("skel_l_calf", 0.95, 0.0),                       // CalfFrontL
    pp("skel_r_calf", 0.95, 0.0),                       // CalfFrontR
    pp("skel_l_calf", 0.95, 70.0),                      // CalfOuterL
    pp("skel_r_calf", 0.95, -70.0),                     // CalfOuterR
    pp_ext("skel_l_foot", 0.65, 60.0, 0.06, false),     // AnkleOuterL
    pp_ext("skel_r_foot", 0.65, -60.0, 0.06, false),    // AnkleOuterR
    pp_ext("skel_l_foot", 0.52, -74.0, 0.06, false),    // AnkleInnerL
    pp_ext("skel_r_foot", 0.52, 74.0, 0.06, false),     // AnkleInnerR
    pp_ext("skel_l_foot", 0.65, 180.0, 0.08, false),    // AnkleBackL
    pp_ext("skel_r_foot", 0.65, 180.0, 0.08, false),    // AnkleBackR
    pp("skel_l_foot", 0.48, 0.0),                       // FootL
    pp("skel_r_foot", 0.48, 0.0),                       // FootR
    pp("skel_l_calf", 1.00, 180.0),                     // BackLegL
    pp("skel_r_calf", 1.00, 180.0),                     // BackLegR
    pp("skel_l_thigh", 1.00, 180.0),                    // BackThighL
    pp("skel_r_thigh", 1.00, 180.0),                    // BackThighR
];

fn preset_bits(p: P) -> Code {
    let idx = PRESET_BASE + (p as usize);
    debug_assert!(idx < 128);
    (((idx & 0x0F) as Code) << 8) | ((((idx >> 4) & 0x07) as Code) << 13)
}

fn code_preset_index(code: Code) -> usize {
    usize::from((code >> 8) & 0x0F) | (usize::from((code >> 13) & 0x07) << 4)
}

pub fn bone_id(name: &str) -> u32 {
    let mut h: u32 = 0;
    for b in name.bytes() {
        h = h.wrapping_add(u32::from(b.to_ascii_lowercase()));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// Parlor-calibrated camera preset encoded in `code`, if any.
pub fn code_preset(code: Code) -> Option<ParlorPreset> {
    let i = code_preset_index(code);
    (i >= PRESET_BASE).then(|| PARLOR_PRESETS.get(i - PRESET_BASE).copied()).flatten()
}

/// The aim of a code: (bone id, distance m), None = the view's own framing (or bone-less preset).
pub fn code_aim(code: Code) -> Option<(u32, f32)> {
    let i = code_preset_index(code);
    if i == 0 {
        return None;
    }
    if i < AIM_BONES.len() {
        return Some((bone_id(AIM_BONES[i].0), AIM_BONES[i].1));
    }
    let p = PARLOR_PRESETS.get(i - PRESET_BASE)?;
    (!p.bone.is_empty()).then(|| (bone_id(p.bone), p.dist))
}

/// Packed `section_cam::AIM` word for `code`: low 32 bits bone id (0 = view target), high 32 bits distance f32 bits.
pub fn code_aim_word(code: Code) -> u64 {
    if let Some((b, d)) = code_aim(code) {
        return u64::from(b) | (u64::from(d.to_bits()) << 32);
    }
    if let Some(p) = code_preset(code) {
        if p.dist.is_finite() && p.dist > 0.0 {
            return u64::from(p.dist.to_bits()) << 32;
        }
    }
    0
}

/// True when card capture should temporarily swap loose female hair to the tied-up parlor bun (`PARLOR_UPDO`) so
/// hair never hides earrings, ear tattoos, neck tattoos, collarbone/chest tattoos, or back tattoos (owner 12-14).
pub fn code_needs_updo(code: Code) -> bool {
    let v = code_view(code);
    if v == V_EAR || v == V_NECK {
        return true;
    }
    if code & PARLOR_BIT != 0 {
        let idx = code_preset_index(code);
        return idx == PRESET_BASE + P::BackUpper as usize
            || idx == PRESET_BASE + P::BackFull as usize
            || idx == PRESET_BASE + P::Collar as usize;
    }
    false
}

/// True when card capture frames lower-body garments (`legs` / `hips` / `pelvis_close`): temporarily strips male
/// upper-body clothing on both the base shot and each item shot so a hanging shirt never hides Jason's pants,
/// shorts, or underwear.
pub fn code_needs_shirtless(code: Code) -> bool {
    matches!(code_view(code), 2 | 10 | 14)
}

/// Exact camera azimuth (radians, 0 = front, + = ped left, - = ped right): parlor-calibrated preset when set,
/// else the coarse quadrant turn (`quadrant_facing`).
pub fn code_facing(code: Code) -> f32 {
    match code_preset(code) {
        Some(p) => p.az_deg.to_radians(),
        None => quadrant_facing(code_quadrant(code)),
    }
}

/// A job's view code: the section view index (low 4 bits) and the side the camera looks from (bits 4..5): 0 front,
/// 1 the character's left, 2 back, 3 the character's right. Each code has its own base picture and exposure, and the
/// queue groups jobs by code, so the tattoos of one place are taken together with one turn and one strip.
/// Set in the view code of every tattoo job: the copy is in parlor mode for these (`probe_logic::PARLOR_CAPTURE`), and
/// the queue's view grouping puts every tattoo after all other cards, one block (owner 12-11).
pub const PARLOR_BIT: Code = 0x40;
#[cfg(feature = "testkit")]
/// Set in the view code of every Nails job: the copy holds the nail pose (`anim_play::NAILS_CAPTURE`) and the queue's
/// grouping makes Nails one block after every other card (owner 12-11).
pub const NAILS_BIT: Code = 0x80;
#[cfg(feature = "testkit")]
/// Set in the view code of a tattoo job the Mandy parlor copy cannot show (the game's fit lookup refused it on her
/// body, or the plan moved the whole block; owner 12-11 option A): it is taken on the clean Lucia copy. Its own group,
/// so the stand-in changes once per group, not per card.
pub const LUCIA_BIT: Code = 0x1000;

#[cfg(feature = "testkit")]
/// The view code of a Nails card: the hand, from the front, in the nail pose.
pub fn nails_code() -> Code {
    aim_code(V_HAND, 0) | NAILS_BIT
}

#[cfg(feature = "testkit")]
/// The view code of a Toenails card: close-up top-down on the left foot and toes.
pub fn toenails_code() -> Code {
    aim_code(V_FEET, 0) | preset_bits(P::FootL)
}

pub fn aim_code(view: u8, quadrant: u8) -> Code {
    Code::from(view & 0x0F) | (Code::from(quadrant & 3) << 4)
}
pub fn code_view(code: Code) -> u8 {
    (code & 0x0F) as u8
}
pub fn code_quadrant(code: Code) -> u8 {
    ((code >> 4) & 3) as u8
}
/// The camera's turn of a side, radians, in `section_cam::facing_of`'s convention (+pi/2 = the character's left).
pub fn quadrant_facing(q: u8) -> f32 {
    use std::f32::consts::{FRAC_PI_2, PI};
    [0.0, FRAC_PI_2, PI, -FRAC_PI_2][(q & 3) as usize]
}

#[cfg(feature = "testkit")]
/// The quadrant of a camera turn in `quadrant_facing`'s convention (the nearest of front, left, back, right).
pub fn facing_quadrant(facing: f32) -> u8 {
    use std::f32::consts::FRAC_PI_2;
    ((facing / FRAC_PI_2).round() as i32).rem_euclid(4) as u8
}

pub(crate) const V_WHOLE: u8 = 0;
pub(crate) const V_UPPER: u8 = 1;
pub(crate) const V_LEGS: u8 = 2;
pub(crate) const V_FEET: u8 = 3;
pub(crate) const V_FACE: u8 = 5;
pub(crate) const V_NECK: u8 = 6;
pub(crate) const V_EAR: u8 = 7;
pub(crate) const V_WRIST: u8 = 8;
pub(crate) const V_HAND: u8 = 9;
pub(crate) const V_HIPS: u8 = 10;

/// The words of a tattoo place id's source ("tattoonecklt" -> neck, lt), longest match first (Modmee's place words,
/// core tattoo_places). Unknown letters end the split (None).
fn place_words(src: &str) -> Option<Vec<&'static str>> {
    // 12-13: + the words of the 36 places named from Menyoo's slots (cheekbone, forehead, butt, body, head, inn = inner,
    // a / b = the second and third piece of one place, "armlwrart")
    const W: [&str; 43] = [
        "cheekbone", "forehead", "fingers", "shoulder", "stomach", "temple", "collar", "sleeve", "elbow", "ankle", "thumb", "torso", "wrist", "chest", "knee",
        "neck", "back", "face", "brow", "butt", "body", "head", "feet", "hand", "ribs", "full", "arm", "ear", "hip", "leg", "lwr", "upr", "bck", "out", "frt",
        "ctr", "mid", "inn", "lt", "rt", "in", "a", "b",
    ];
    let mut rest = src.strip_prefix("tattoo")?;
    let mut out = Vec::new();
    'outer: while !rest.is_empty() {
        for w in W {
            if let Some(r) = rest.strip_prefix(w) {
                out.push(w);
                rest = r;
                continue 'outer;
            }
        }
        return None;
    }
    Some(out)
}

/// Fallback synthetic place words for uncracked metaped `+0x18` `grp=` hashes verified in the 2026-12-14 audit
/// (not in `cac_core::tattoo_places::PLACES` because `PLACES` enforces `joaat(word) == id`).
pub fn unnamed_tattoo_place(place_id: u32, category: &str) -> Option<&'static str> {
    match place_id {
        // Hand/knuckle tattoos (`98ac8891` Vice, `5b396320` Four Suits) sitting inside Hand L/R in metaped order
        0x1527_e13c => Some("tattoohandfingerslt"),
        0xa478_2c36 => Some("tattoohandfingersrt"),
        // Upper-back/shoulder-blade groups (`4c5656c4`/`c324feba`, `1a63fce2`, `8ed2ddd0`, `d9093af3`, `42a59ae2`)
        0x5798_9f8a | 0x60b5_31c3 | 0x2eed_ce35 => Some("tattoobackuprrt"),
        0xe534_fd0f => Some("tattoobackuprlt"),
        0xe0bb_7418 => Some("tattoobackmidlt"),
        // `0xb3a9_19f8` spans two UV sheets (`56583771` upper-left back, `9a27e503` right leg): only map back items
        0xb3a9_19f8 if category == "Back Tattoos" => Some("tattoobackuprlt"),
        // `f776a66c` Together Forever (leg tattoo with no placement block)
        0xaef4_908b => Some("tattooleguprrtlt"),
        _ => None,
    }
}

/// Where the card camera looks for a tattoo (parlor-calibrated azimuth, distance, and target bone from
/// `place_src`, else from its category). Returns `aim_code(view, quadrant) | PARLOR_BIT | preset_bits(...)`.
pub fn tattoo_aim(place_src: Option<&str>, category: &str) -> Code {
    if let Some(w) = place_src.and_then(place_words) {
        let has = |x: &str| w.contains(&x);
        let both = has("lt") && has("rt");
        let lr = |l: P, r: P| {
            if has("rt") {
                preset_bits(r)
            } else if has("lt") {
                preset_bits(l)
            } else {
                0
            }
        };
        // an inner place (wrist, forearm, ankle "inn") faces the body's front with the arms down: quadrant 0
        let side = if both || has("inn") { 0 } else if has("lt") { 1 } else if has("rt") { 3 } else { 0 };
        let res: Option<(u8, u8, Code)> = if has("butt") {
            Some((V_HIPS, 2, preset_bits(P::Butt)))
        } else if has("ear") {
            let p = if has("bck") { lr(P::EarBackL, P::EarBackR) } else { lr(P::EarL, P::EarR) };
            Some((V_EAR, side, p))
        } else if has("temple") || has("cheekbone") || has("forehead") || has("brow") || has("face") || has("head") {
            let p = if has("rt") {
                preset_bits(P::FaceSideR)
            } else if has("lt") {
                preset_bits(P::FaceSideL)
            } else {
                preset_bits(P::FaceFront)
            };
            Some((V_FACE, 0, p))
        } else if has("body") {
            Some((V_UPPER, 0, preset_bits(P::SternumFullFront)))
        } else if has("neck") {
            let (q, p) = if has("bck") {
                (2, preset_bits(P::NeckBack))
            } else if has("ctr") || has("full") {
                (0, preset_bits(P::NeckFront))
            } else if has("rt") {
                (3, preset_bits(P::NeckSideR))
            } else if has("lt") {
                (1, preset_bits(P::NeckSideL))
            } else {
                (0, preset_bits(P::NeckFront))
            };
            Some((V_NECK, q, p))
        } else if has("back") {
            if has("lwr") {
                Some((V_HIPS, 2, preset_bits(P::BackLower)))
            } else if has("upr") {
                Some((V_UPPER, 2, preset_bits(P::BackUpper)))
            } else {
                Some((V_UPPER, 2, preset_bits(P::BackFull)))
            }
        } else if has("ribs") || (has("torso") && side != 0) {
            Some((V_UPPER, side, lr(P::ObliqueL, P::ObliqueR)))
        } else if has("stomach") {
            Some((V_UPPER, 0, preset_bits(P::Abdomen)))
        } else if has("collar") {
            let p = if has("full") { preset_bits(P::SternumFullFront) } else { preset_bits(P::Collar) };
            Some((V_UPPER, 0, p))
        } else if has("chest") || has("torso") {
            let p = if has("full") || has("torso") {
                preset_bits(P::SternumFullFront)
            } else {
                preset_bits(P::Chest)
            };
            Some((V_UPPER, 0, p))
        } else if has("hip") {
            Some((V_HIPS, side, lr(P::HipOuterThighL, P::HipOuterThighR)))
        } else if has("hand") || has("fingers") || has("thumb") {
            Some((V_HAND, if has("bck") { 2 } else { side }, lr(P::HandL, P::HandR)))
        } else if has("wrist") {
            let (q, p) = if has("inn") || has("frt") {
                (0, lr(P::WristInnerL, P::WristInnerR))
            } else if has("bck") {
                (2, lr(P::WristBackL, P::WristBackR))
            } else {
                (side, lr(P::WristOuterL, P::WristOuterR))
            };
            Some((V_WRIST, q, p))
        } else if has("shoulder") {
            Some((V_UPPER, side, lr(P::ShoulderL, P::ShoulderR)))
        } else if both && has("arm") {
            let (q, p) = if has("bck") { (2, preset_bits(P::BackFull)) } else { (0, preset_bits(P::SternumFullFront)) };
            Some((V_UPPER, q, p))
        } else if has("arm") && has("sleeve") {
            Some((V_UPPER, side, lr(P::ArmSleeveL, P::ArmSleeveR)))
        } else if has("elbow") {
            let (q, p) = if has("bck") {
                (2, lr(P::ElbowBackL, P::ElbowBackR))
            } else {
                (0, lr(P::InsideElbowL, P::InsideElbowR))
            };
            Some((V_UPPER, q, p))
        } else if has("arm") && has("upr") {
            let (q, p) = if has("bck") {
                (2, lr(P::BackUpperArmL, P::BackUpperArmR))
            } else if has("inn") || has("frt") {
                (0, lr(P::InnerBicepL, P::InnerBicepR))
            } else {
                (side, lr(P::UpperArmOuterL, P::UpperArmOuterR))
            };
            Some((V_UPPER, q, p))
        } else if has("arm") {
            let (q, p) = if has("bck") {
                (2, lr(P::ForearmBackL, P::ForearmBackR))
            } else if has("inn") || has("frt") {
                (0, lr(P::ForearmInnerL, P::ForearmInnerR))
            } else {
                (side, lr(P::ForearmOuterL, P::ForearmOuterR))
            };
            Some((V_UPPER, q, p))
        } else if has("ankle") {
            let (q, p) = if has("bck") {
                (2, lr(P::AnkleBackL, P::AnkleBackR))
            } else if has("out") {
                (side, lr(P::AnkleOuterL, P::AnkleOuterR))
            } else if has("inn") {
                (0, lr(P::AnkleInnerL, P::AnkleInnerR))
            } else {
                (0, lr(P::AnkleOuterL, P::AnkleOuterR))
            };
            Some((V_FEET, q, p))
        } else if has("feet") {
            Some((V_FEET, 0, lr(P::FootL, P::FootR)))
        } else if both && (has("leg") || has("knee")) {
            Some((V_LEGS, if has("bck") { 2 } else { 0 }, 0))
        } else if has("leg") && has("sleeve") {
            Some((V_LEGS, 0, 0))
        } else if has("knee") {
            let (q, p) = if has("bck") {
                (2, lr(P::KneeBackL, P::KneeBackR))
            } else {
                (0, lr(P::KneeFrontL, P::KneeFrontR))
            };
            Some((V_LEGS, q, p))
        } else if has("leg") && has("upr") {
            let (q, p) = if has("bck") {
                (2, lr(P::BackThighL, P::BackThighR))
            } else if has("out") {
                (side, lr(P::HipOuterThighL, P::HipOuterThighR))
            } else {
                (0, lr(P::ThighFrontL, P::ThighFrontR))
            };
            Some((V_LEGS, q, p))
        } else if has("leg") {
            let (q, p) = if has("bck") {
                (2, lr(P::BackLegL, P::BackLegR))
            } else if has("inn") {
                (0, lr(P::CalfInnerL, P::CalfInnerR))
            } else if has("out") {
                (side, lr(P::CalfOuterL, P::CalfOuterR))
            } else {
                (0, lr(P::CalfFrontL, P::CalfFrontR))
            };
            Some((V_LEGS, q, p))
        } else {
            None
        };
        if let Some((v, q, p)) = res {
            return aim_code(v, q) | PARLOR_BIT | p;
        }
    }
    let area = category.strip_suffix(" Tattoos").unwrap_or(category);
    let (v, q) = match area {
        "Back" => (V_UPPER, 2),
        "Left Arm" => (V_UPPER, 1),
        "Right Arm" => (V_UPPER, 3),
        "Torso" => (V_UPPER, 0),
        "Left Leg" | "Right Leg" => (V_LEGS, 0),
        "Back of Left Leg" | "Back of Right Leg" => (V_LEGS, 2),
        "Neck" => (V_NECK, 0),
        "Face" => (V_FACE, 0),
        _ => (V_WHOLE, 0),
    };
    aim_code(v, q) | PARLOR_BIT
}


/// A tattoo's view code from its place (view, side, aim bone), used by the capture's tattoo block and by the menu while
/// a tattoo is hovered (owner 12-12: lower arm, hand and leg front/back tattoos were framed by category only).
pub fn tattoo_code(catalog: &cac_core::catalog::Catalog, item: u32, category: &str) -> Code {
    let src = catalog.tattoo_place(item).and_then(|p| {
        cac_core::tattoo_places::PLACES
            .binary_search_by_key(&p, |x| x.0)
            .ok()
            .map(|i| cac_core::tattoo_places::PLACES[i].2)
            .or_else(|| unnamed_tattoo_place(p, category))
    });
    tattoo_aim(src, category)
}

/// The menu's framing for a hovered tattoo: (view index, parlor azimuth rad, section_cam aim word, aim override word).
pub fn tattoo_menu_frame(catalog: &cac_core::catalog::Catalog, item: u32, category: &str) -> (u8, f32, u64, u64) {
    let c = tattoo_code(catalog, item, category);
    (code_view(c), code_facing(c), code_aim_word(c), code_override_word(c, 0.0))
}

pub fn code_override_word(code: Code, turn: f32) -> u64 {
    match code_preset(code) {
        Some(p) => crate::section_cam::pack_aim_override_ext(
            p.az_deg.to_radians() + turn,
            (p.dist > 0.0).then_some(p.dist),
            p.dz,
            p.raw_bone,
        ),
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tattoos_are_aimed_by_their_place_then_their_area() {
        let a = |src: &str, cat: &str| {
            let c = tattoo_aim(Some(src), cat);
            (view_token(c), code_quadrant(c))
        };
        // the neck: its side, its back, its front (owner: "side of her neck ... pictures head-on")
        assert_eq!(a("tattoonecklt", "Neck Tattoos"), ("neck", 1));
        assert_eq!(a("tattooneckrt", "Neck Tattoos"), ("neck", 3));
        assert_eq!(a("tattooneckbck", "Neck Tattoos"), ("neck", 2));
        assert_eq!(a("tattooneckctr", "Neck Tattoos"), ("neck", 0));
        // arms: outer from the arm's side, back of the arm from behind, front from the front
        assert_eq!(a("tattooarmuprltout", "Left Arm Tattoos"), ("upper", 1));
        assert_eq!(a("tattooarmuprrtbck", "Right Arm Tattoos"), ("upper", 2));
        assert_eq!(a("tattooarmuprltfrt", "Left Arm Tattoos"), ("upper", 0));
        assert_eq!(a("tattoowristltbck", "Left Arm Tattoos"), ("wrist", 2));
        assert_eq!(a("tattoohandfingersrt", "Right Arm Tattoos"), ("hand", 3));
        // torso: front, ribs and torso side from the side, back from behind (lower back at the hips)
        assert_eq!(a("tattoochestlt", "Torso Tattoos"), ("upper", 0));
        assert_eq!(a("tattooribsrt", "Torso Tattoos"), ("upper", 3));
        assert_eq!(a("tattootorsofrt", "Torso Tattoos"), ("upper", 0), "frt is the front, not the right");
        assert_eq!(a("tattoobackupr", "Back Tattoos"), ("upper", 2));
        assert_eq!(a("tattoobacklwrctr", "Back Tattoos"), ("hips", 2));
        // legs: front, back, outer side; ankles and feet at the feet
        assert_eq!(a("tattooleguprltfrt", "Left Leg Tattoos"), ("legs", 0));
        assert_eq!(a("tattooleglwrrtbck", "Back of Right Leg Tattoos"), ("legs", 2));
        assert_eq!(a("tattooleguprrtout", "Right Leg Tattoos"), ("legs", 3));
        assert_eq!(a("tattooankleltout", "Left Leg Tattoos"), ("feet", 1));
        // ears from their side, the face from the front
        assert_eq!(a("tattoofaceearltlwr", "Face Tattoos"), ("ear", 1));
        assert_eq!(a("tattoofacebrowlt", "Face Tattoos"), ("face", 0));
        // no place known: the area, as the menu's hover; nothing known: the whole body from the front
        assert_eq!(tattoo_aim(None, "Back Tattoos"), aim_code(1, 2) | PARLOR_BIT);
        assert_eq!(tattoo_aim(None, "Right Arm Tattoos"), aim_code(1, 3) | PARLOR_BIT);
        assert_eq!(tattoo_aim(Some("tattoozzz"), "Neck Tattoos"), aim_code(6, 0) | PARLOR_BIT);
        assert_eq!(tattoo_aim(None, "Tattoos"), aim_code(0, 0) | PARLOR_BIT);
        assert!(tattoo_aim(Some("tattoonecklt"), "Neck Tattoos") & PARLOR_BIT != 0);
        // codes keep the cache's view token and the side as a turn
        assert_eq!((code_view(aim_code(6, 3)), code_quadrant(aim_code(6, 3))), (6, 3));
        assert_eq!(quadrant_facing(2), std::f32::consts::PI);
        assert_eq!(view_token(aim_code(9, 2)), "hand");
    }

    #[test]
    fn tattoo_aim_bones_zoom_to_the_place() {
        // the names hash to the ids cam_frame already uses
        assert_eq!(bone_id("skel_l_forearm"), 0x052E_A8FA);
        assert_eq!(bone_id("earrig_l_lobe"), 0xD72E_561E);
        let aim = |src: &str, cat: &str| code_aim(tattoo_aim(Some(src), cat)).map(|(b, _)| b);
        assert_eq!(aim("tattooleguprltfrt", "Left Leg Tattoos"), Some(bone_id("skel_l_thigh")));
        assert_eq!(aim("tattooleglwrrtbck", "Back of Right Leg Tattoos"), Some(bone_id("skel_r_calf")));
        assert_eq!(aim("tattoolegkneert", "Right Leg Tattoos"), Some(bone_id("skel_r_calf")));
        assert_eq!(aim("tattoofaceearrtlwr", "Face Tattoos"), Some(bone_id("earrig_r_lobe")));
        assert_eq!(aim("tattoohandlt", "Left Arm Tattoos"), Some(bone_id("skel_l_hand")));
        assert_eq!(aim("tattooarmlwrrtout", "Right Arm Tattoos"), Some(bone_id("skel_r_forearm")));
        assert_eq!(aim("tattooarmuprltout", "Left Arm Tattoos"), Some(bone_id("skel_l_upperarm")));
        assert_eq!(aim("tattooarmshoulderlt", "Tattoos"), Some(bone_id("skel_l_upperarm")));
        assert_eq!(aim("tattooarmshoulderrt", "Right Arm Tattoos"), Some(bone_id("skel_r_upperarm")));
        let c = tattoo_aim(Some("tattooarmsleevelt"), "Tattoos");
        assert_eq!((view_token(c), code_quadrant(c), code_aim(c).map(|(b, _)| b)), ("upper", 1, Some(bone_id("skel_l_forearm"))));
        assert_eq!(code_preset(c), Some(pp_ext("skel_l_forearm", 1.15, 70.0, 0.0, true)));
        let c = tattoo_aim(Some("tattooarmsleevert"), "Tattoos");
        assert_eq!((view_token(c), code_quadrant(c), code_aim(c).map(|(b, _)| b)), ("upper", 3, Some(bone_id("skel_r_forearm"))));
        assert_eq!(code_preset(c), Some(pp_ext("skel_r_forearm", 1.15, -70.0, 0.0, true)));
        assert_eq!(aim("tattoonecklt", "Neck Tattoos"), Some(bone_id("skel_neck1")));
        assert_eq!(code_preset(tattoo_aim(Some("tattoonecklt"), "Neck Tattoos")), Some(pp("skel_neck1", 0.52, 79.0)));
        assert_eq!(code_preset(tattoo_aim(Some("tattooneckrt"), "Neck Tattoos")), Some(pp("skel_neck1", 0.52, -74.0)));
        assert_eq!(code_preset(tattoo_aim(Some("tattooneckctr"), "Neck Tattoos")), Some(pp_ext("skel_neck1", 0.56, 0.0, -0.02, false)));
        assert_eq!(code_preset(tattoo_aim(Some("tattoofacetemplert"), "Face Tattoos")), Some(pp("skel_head", 0.55, -40.0)));
        assert_eq!(code_preset(tattoo_aim(Some("tattooarmuprltbck"), "Left Arm Tattoos")), Some(pp("skel_l_upperarm", 0.72, 135.0)));
        assert_eq!(code_preset(tattoo_aim(Some("tattooarmuprrtbck"), "Right Arm Tattoos")), Some(pp("skel_r_upperarm", 0.72, -135.0)));
        assert_eq!(code_preset(tattoo_aim(Some("tattooanklertinn"), "Right Leg Tattoos")), Some(pp_ext("skel_r_foot", 0.52, 74.0, 0.06, false)));
        assert_eq!(code_preset(tattoo_aim(Some("tattooleglwrrtinn"), "Right Leg Tattoos")), Some(pp("skel_r_calf", 0.72, 32.0)));
        assert_eq!(code_preset(tattoo_aim(Some("tattoofaceearltbck"), "Face Tattoos")), Some(pp_ext("earrig_l_lobe", 0.50, 130.0, 0.02, false)));
        assert_eq!(code_preset(tattoo_aim(Some("tattoofaceearrtfrt"), "Face Tattoos")), Some(pp_ext("earrig_r_lobe", 0.50, -55.0, 0.02, false)));
        assert_eq!(code_preset(tattoo_aim(Some("tattooarmelbowltbck"), "Left Arm Tattoos")), Some(pp_ext("skel_l_forearm", 0.65, 155.0, 0.0, true)));
        assert_eq!(code_preset(tattoo_aim(Some("tattoowristltinn"), "Left Arm Tattoos")), Some(pp_ext("skel_l_hand", 0.50, 14.0, 0.03, true)));
        assert_eq!(code_preset(tattoo_aim(Some("tattoohandfingerslt"), "Left Arm Tattoos")), Some(pp_ext("skel_l_hand", 0.46, 78.0, -0.05, false)));
        assert_eq!(aim("tattoolegsleevelt", "Left Leg Tattoos"), None, "a whole-leg sleeve: the legs view");
        assert_eq!(code_aim(tattoo_aim(None, "Left Leg Tattoos")), None);
        // 12-13 places from Menyoo's slots: an inner wrist / forearm is seen from the front at its forearm
        let c = tattoo_aim(Some("tattoowristltinn"), "Left Arm Tattoos");
        assert_eq!((view_token(c), code_quadrant(c), code_aim(c).map(|(b, _)| b)), ("wrist", 0, Some(bone_id("skel_l_hand"))));
        // ribs side, lower leg back, knee, ankle: each gets its own view / aim
        let c = tattoo_aim(Some("tattooribslt"), "Torso Tattoos");
        assert_eq!((view_token(c), code_quadrant(c), code_aim(c).map(|(b, _)| b)), ("upper", 1, Some(bone_id("skel_spine2"))));
        assert_eq!(code_preset(c), Some(pp_ext("skel_spine2", 0.82, 55.0, 0.05, false)));
        let c = tattoo_aim(Some("tattooleglwrltbck"), "Back of Left Leg Tattoos");
        assert_eq!((view_token(c), code_quadrant(c), code_aim(c).map(|(b, _)| b)), ("legs", 2, Some(bone_id("skel_l_calf"))));
        let c = tattoo_aim(Some("tattoolegkneert"), "Right Leg Tattoos");
        assert_eq!((view_token(c), code_aim(c).map(|(b, _)| b)), ("legs", Some(bone_id("skel_r_calf"))));
        assert!(code_preset(c).is_some_and(|p| p.raw_bone), "knee aims directly at knee joint");
        // Dual-leg (`rtlt`) places must frame both legs (no single-thigh zoom)
        let both_front = tattoo_aim(Some("tattooleguprrtlt"), "Tattoos");
        assert_eq!((view_token(both_front), code_quadrant(both_front), code_preset(both_front)), ("legs", 0, None));
        let both_back = tattoo_aim(Some("tattooleguprrtltbck"), "Tattoos");
        assert_eq!((view_token(both_back), code_quadrant(both_back), code_preset(both_back)), ("legs", 2, None));
        // Chest / BackUpper / BackLower raise target vertically above mid-torso / buttocks
        assert!(code_preset(tattoo_aim(Some("tattoochestlt"), "Torso Tattoos")).is_some_and(|p| p.dz > 0.05));
        assert!(code_preset(tattoo_aim(Some("tattoobackuprlt"), "Back Tattoos")).is_some_and(|p| p.dz > 0.10));
        assert!(code_preset(tattoo_aim(Some("tattoobacklwr"), "Back Tattoos")).is_some_and(|p| p.dz > 0.05));
        assert_eq!(code_preset(tattoo_aim(Some("tattoobuttrt"), "Tattoos")).map(|p| p.dz), Some(0.0));
        // Unnamed metaped grp= fallbacks: hand/knuckle + upper-back + leg; 0xb3a9_19f8 scoped to Back Tattoos only
        assert_eq!(unnamed_tattoo_place(0x1527_e13c, "Left Arm Tattoos"), Some("tattoohandfingerslt"));
        assert_eq!(unnamed_tattoo_place(0xa478_2c36, "Right Arm Tattoos"), Some("tattoohandfingersrt"));
        assert_eq!(unnamed_tattoo_place(0xb3a9_19f8, "Back Tattoos"), Some("tattoobackuprlt"));
        assert_eq!(unnamed_tattoo_place(0xb3a9_19f8, "Right Leg Tattoos"), None);
        assert_eq!(unnamed_tattoo_place(0xaef4_908b, "Tattoos"), Some("tattooleguprrtlt"));
        // Tied-up hair applies to Earrings, Ear/Neck/BackUpper tattoos, never Face/Arm/Chest/Leg
        assert!(code_needs_updo(aim_code(V_EAR, 0)));
        assert!(code_needs_updo(tattoo_aim(Some("tattoofaceearltlwr"), "Face Tattoos")));
        assert!(code_needs_updo(tattoo_aim(Some("tattooneckbck"), "Neck Tattoos")));
        assert!(code_needs_updo(tattoo_aim(Some("tattoobackuprctr"), "Back Tattoos")));
        assert!(!code_needs_updo(aim_code(V_FACE, 0)));
        assert!(!code_needs_updo(tattoo_aim(Some("tattooarmuprltout"), "Left Arm Tattoos")));
        assert!(!code_needs_updo(tattoo_aim(Some("tattoochestlt"), "Torso Tattoos")));
        let c = tattoo_aim(Some("tattooanklertinn"), "Right Leg Tattoos");
        assert_eq!((view_token(c), code_quadrant(c), code_aim(c).map(|(b, _)| b)), ("feet", 0, Some(bone_id("skel_r_foot"))));
        assert_eq!(bone_id("skel_l_foot"), 0x3EC3_BB37);
        assert_eq!(bone_id("skel_r_foot"), 0xAFCE_3373);
        assert_eq!(code_aim(aim_code(V_WHOLE, 0) | (14 << 8)).map(|(b, _)| b), Some(bone_id("skel_r_foot")));
        let c = tattoo_aim(Some("tattooarmlwrltinn"), "Left Arm Tattoos");
        assert_eq!((view_token(c), code_quadrant(c), code_aim(c).map(|(b, _)| b)), ("upper", 0, Some(bone_id("skel_l_forearm"))));
        assert_eq!(view_token(tattoo_aim(Some("tattoobuttrt"), "Tattoos")), "hips");
        assert_eq!(code_quadrant(tattoo_aim(Some("tattooarmlwrart"), "Right Arm Tattoos")), 3);
        assert_eq!(view_token(tattoo_aim(Some("tattoofacecheekbonelt"), "Face Tattoos")), "face");
        // the side and the parlor bit stay
        let c = tattoo_aim(Some("tattooleglwrrtbck"), "Back of Right Leg Tattoos");
        assert_eq!((view_token(c), code_quadrant(c), c & PARLOR_BIT != 0), ("legs", 2, true));
    }

    #[cfg(feature = "testkit")]
    #[test]
    fn facing_quadrant_inverts_quadrant_facing() {
        for q in 0..4u8 {
            assert_eq!(facing_quadrant(quadrant_facing(q)), q);
        }
        assert_eq!(facing_quadrant(-std::f32::consts::PI), 2);
    }
}
