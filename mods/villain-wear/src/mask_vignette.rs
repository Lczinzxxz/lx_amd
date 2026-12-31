//! Mask vignette, live part (owner 12-11; pure logic and tests: mask_vignette_logic.rs, run in dll/probe-pure;
//! evidence: findings/DM-mask-vignette.md). Settings page: "Mask vignette" (`mask_vignette`, default off), its
//! strength (default 60) and the eye mesh (default 50), cac_core::menu_settings, live.
//!
//! Two halves:
//! - script thread (`tick`, from the VISE tick, every `SCAN_MS` while the setting is on): reads the facts. First
//!   person: CAMERA::_IS_IN_FULL_FIRST_PERSON_MODE 0x6BA55EF6A2A154F5 (VISE profile 1.0.2.1; static disassembly
//!   12-11: the view context's state `+0x98 == 2` or its byte `+0xd4`, the same state the owner's View fourth step
//!   enters through the title's own toggle). Guards: IS_GAMEPLAY_CAM_RENDERING 0xB7CB1BED799F158E (the rendered
//!   director is the gameplay director), ANIMSCENE::_IS_CUTSCENE_PLAYING 0x5729033625EDA6F2, IS_SCREEN_FADED_OUT
//!   0x20D007B80AB8D37F, GET_IS_LOADING_SCREEN_ACTIVE (as furry_aggro). The mask: the REAL player's worn list
//!   (probe_logic read_player / read_worn, read-only memory; the game's player ped, never the menu's preview copy)
//!   against the class table (catalog names, the furry list's heads, villain-wear-mask-vignette.tsv overrides).
//!   Nothing is written to the game.
//! - UI thread (`Driver::tick`, from overlay.rs's UI loop): decides, builds the image for the backbuffer size on a
//!   helper thread (once per size and look, cached), and hands it to the presenter as a passive image (one upload;
//!   the renderer then blends the same texture every frame; no input is taken). Hidden at once when the menu or the
//!   wheel opens, and whenever a guard says so. Logs `mask_vignette_on` / `mask_vignette_off why=...`.

use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Mutex, OnceLock};

use cac_core::menu_settings as ms;
use cac_ui::presenter::Presenter;

use crate::mask_vignette_logic::{self as ml, Class, Facts, Look, Table};
use crate::preview_copy::{base, now_ms};
use crate::probe_logic as pl;
use crate::vise_link::invoke;

/// Per-item overrides beside the DLL (optional): `hex_item class`, class mascot / gas / full / ski / ski_slot / none.
pub const OVERRIDE_FILE: &str = "villain-wear-mask-vignette.tsv";

mod nat {
    // VISE 0.4.0 profile natives.1.0.2.1.json (all present); see findings/DM-mask-vignette.md for each one's evidence
    pub const IS_IN_FULL_FIRST_PERSON_MODE: u64 = 0x6BA5_5EF6_A2A1_54F5; // () -> bool
    pub const IS_GAMEPLAY_CAM_RENDERING: u64 = 0xB7CB_1BED_799F_158E; // () -> bool
    pub const IS_CUTSCENE_PLAYING: u64 = 0x5729_0336_25ED_A6F2; // () -> bool
    pub const IS_SCREEN_FADED_OUT: u64 = 0x20D0_07B8_0AB8_D37F; // () -> bool
    pub const GET_IS_LOADING_SCREEN_ACTIVE: u64 = 0x6F9A_64F3_8E2B_40A7; // () -> bool (as furry_aggro)
    // Static disassembly 12-21 @ RVA 0x04BF6FF0 -> 0x04C05C00: (ped_lo, ped_hi, bool can_wear) sets bit 51
    // (`disable_auto_helmet = !can_wear`) of `[ped_ext + 0xe48]`.
    pub const OVERRIDE_PED_CAN_WEAR_HELMET: u64 = 0x4B84_7FD7_5D0C_01AA;
}

static TABLE: OnceLock<Table> = OnceLock::new();
/// The last facts and when they were read (`now_ms`).
static FACTS: Mutex<Option<(Facts, u64)>> = Mutex::new(None);
static NEXT_SCAN: Mutex<u64> = Mutex::new(0);
/// A fault in a native call or a memory read: off for the session (logged once).
static DISABLED: AtomicBool = AtomicBool::new(false);
/// Auto-helmet guard while wearing a mask: keeps doorless off-roaders / bikes from replacing a worn mask with a helmet.
static HELMET_DISABLED: AtomicBool = AtomicBool::new(false);
static HELMET_STATE: Mutex<(u64, Option<(u64, u64)>, bool)> = Mutex::new((0, None, false));

fn settings() -> (bool, f32, f32) {
    let (v, _) = ms::snapshot();
    (v.on(ms::MASK_VIGNETTE), v.get(ms::MASK_VIGNETTE_STRENGTH), v.get(ms::MASK_VIGNETTE_MESH))
}

fn table() -> &'static Table {
    TABLE.get_or_init(|| {
        let furry = match crate::read_beside(crate::furry_aggro::LIST_FILE, 1 << 20) {
            Some(Ok(t)) => t,
            _ => String::new(),
        };
        let (ov, warn) = match crate::read_beside(OVERRIDE_FILE, 1 << 20) {
            Some(Ok(t)) => ml::parse_overrides(&t),
            Some(Err(e)) => (Vec::new(), vec![format!("not read: {e}")]),
            None => (Vec::new(), Vec::new()),
        };
        for w in warn.iter().take(10) {
            crate::log(&format!("mask_vignette: {OVERRIDE_FILE} {w}"));
        }
        let t = match crate::catalog() {
            Some(c) => {
                let rows: Vec<(u32, &str, &str)> = c.iter_ids().filter_map(|id| c.get(id).map(|it| (id, it.category.as_str(), it.name.as_str()))).collect();
                Table::build(rows, &furry, &ov)
            }
            None => Table::build(std::iter::empty(), &furry, &ov),
        };
        crate::log(&format!(
            "mask_vignette: {} items (mascot {}, gas {}, full {}, ski {}, ski_slot {}; {} overrides)",
            t.len(),
            t.count(Class::Mascot),
            t.count(Class::Gas),
            t.count(Class::Full),
            t.count(Class::Ski),
            t.count(Class::SkiSlot),
            ov.len()
        ));
        t
    })
}

/// `Err` = a fault (the feature turns off); `Ok(None)` = VISE refused or is absent.
fn read_bool(hash: u64) -> Result<Option<bool>, ()> {
    match crate::guard::guarded(|| invoke(hash, &[])) {
        Ok(r) => Ok(r.map(|r| r[0] as u8 != 0)),
        Err(_) => Err(()),
    }
}

fn read_facts() -> Result<Facts, &'static str> {
    let mut f = Facts::default();
    let worn = crate::guard::guarded(|| {
        let b = base();
        let r = pl::read_player(&crate::live::ProcMem, b);
        let paused = b != 0
            && (crate::mem::u8(b + 0x0abb_e2e0).unwrap_or(0) != 0
                || crate::mem::u8(b + 0x0abb_e2e1).unwrap_or(0) != 0
                || crate::mem::u8(b + 0x0744_6278).unwrap_or(0) != 0);
        (r.ped != 0, r.meta.and_then(|m| pl::read_worn(&crate::live::ProcMem, m).ok()).map(|(w, _)| pl::items_of(&w)), paused)
    })
    .map_err(|_| "worn_read")?;
    f.player = worn.0;
    f.mask = worn.1.and_then(|w| {
        let mapped: Vec<u32> = w.into_iter().map(crate::add_items_logic::base_card_of).collect();
        table().worn(&mapped)
    });
    f.first_person = read_bool(nat::IS_IN_FULL_FIRST_PERSON_MODE).map_err(|_| "IS_IN_FULL_FIRST_PERSON_MODE")?;
    f.gameplay_cam = read_bool(nat::IS_GAMEPLAY_CAM_RENDERING).map_err(|_| "IS_GAMEPLAY_CAM_RENDERING")?;
    f.cutscene = read_bool(nat::IS_CUTSCENE_PLAYING).map_err(|_| "IS_CUTSCENE_PLAYING")?;
    f.faded_out = read_bool(nat::IS_SCREEN_FADED_OUT).map_err(|_| "IS_SCREEN_FADED_OUT")?;
    f.loading = if worn.2 { Some(true) } else { read_bool(nat::GET_IS_LOADING_SCREEN_ACTIVE).map_err(|_| "GET_IS_LOADING_SCREEN_ACTIVE")? };
    Ok(f)
}

/// Keeps vehicles from auto-equipping a helmet over a worn mask (independent of the vignette setting).
fn helmet_guard(now: u64) {
    if HELMET_DISABLED.load(Relaxed) || base() == 0 || !crate::vise_link::attached() {
        return;
    }
    let Ok(mut st) = HELMET_STATE.try_lock() else { return };
    if now < st.0 {
        return;
    }
    st.0 = now + 500;
    let wearing_mask = match crate::guard::guarded(|| {
        let r = pl::read_player(&crate::live::ProcMem, base());
        if r.ped == 0 {
            return false;
        }
        r.meta
            .and_then(|m| pl::read_worn(&crate::live::ProcMem, m).ok())
            .map(|(w, _)| {
                let mapped: Vec<u32> = pl::items_of(&w).into_iter().map(crate::add_items_logic::base_card_of).collect();
                table().worn(&mapped).is_some()
            })
            .unwrap_or(false)
    }) {
        Ok(v) => v,
        Err(_) => {
            HELMET_DISABLED.store(true, Relaxed);
            crate::log("mask_helmet_guard: fault reading worn items: off for this session");
            return;
        }
    };
    if !wearing_mask && !st.2 {
        return;
    }
    let me = match crate::guard::guarded(|| invoke(crate::fur_hostility::PLAYER_PED_ID, &[])) {
        Ok(Some(r)) if (r[0] | r[1]) != 0 => (r[0], r[1]),
        Ok(_) => return,
        Err(_) => {
            HELMET_DISABLED.store(true, Relaxed);
            crate::log("mask_helmet_guard: fault in PLAYER_PED_ID: off for this session");
            return;
        }
    };
    if st.1 == Some(me) && st.2 == wearing_mask {
        return;
    }
    let allow: u64 = if wearing_mask { 0 } else { 1 };
    match crate::guard::guarded(|| invoke(nat::OVERRIDE_PED_CAN_WEAR_HELMET, &[me.0, me.1, allow])) {
        Ok(Some(_)) => {
            st.1 = Some(me);
            st.2 = wearing_mask;
            crate::log(&format!("mask_helmet_guard: auto_helmet={} (mask_worn={wearing_mask})", if allow == 0 { "off" } else { "on" }));
        }
        Ok(None) => {}
        Err(_) => {
            HELMET_DISABLED.store(true, Relaxed);
            crate::log("mask_helmet_guard: fault in OVERRIDE_PED_CAN_WEAR_HELMET: off for this session");
        }
    }
}

/// Script thread (VISE tick), every tick: one scan per `SCAN_MS` while the setting is on.
pub fn tick() {
    let now = now_ms();
    helmet_guard(now);
    if DISABLED.load(Relaxed) || !settings().0 || base() == 0 || !crate::vise_link::attached() {
        return;
    }
    {
        let Ok(mut next) = NEXT_SCAN.try_lock() else { return };
        if now < *next {
            return;
        }
        *next = now + ml::SCAN_MS;
    }
    match read_facts() {
        Ok(f) => {
            if let Ok(mut g) = FACTS.lock() {
                *g = Some((f, now));
            }
        }
        Err(what) => {
            DISABLED.store(true, Relaxed);
            crate::log(&format!("mask_vignette: fault in {what}: off for this session"));
            crate::probe_live::emit_ext("mask_vignette_off", &[("why", format!("fault_{what}"))]);
        }
    }
}

/// UI thread side.
#[derive(Default)]
pub struct Driver {
    edges: ml::Edges,
    /// The image for (w, h, look), once built.
    cache: Option<((u32, u32, Look), Vec<u8>)>,
    building: Option<((u32, u32, Look), std::thread::JoinHandle<Vec<u8>>)>,
}

fn key_of(w: u32, h: u32, l: Look) -> u64 {
    let c = match l.class {
        Class::Mascot => 1u64,
        Class::Gas => 2,
        Class::Full => 3,
        Class::Ski => 4,
        Class::SkiSlot => 5,
    };
    (w as u64) << 40 | (h as u64) << 24 | c << 16 | (l.strength as u64) << 8 | l.mesh as u64
}

impl Driver {
    pub fn new() -> Driver {
        Driver::default()
    }

    /// Once per UI tick, menu open or closed (call after the wheel's own tick).
    pub fn tick(&mut self, p: &mut Presenter) {
        let (enabled, strength, mesh) = settings();
        let now = now_ms();
        let facts = FACTS.lock().ok().and_then(|g| *g);
        let d = if DISABLED.load(Relaxed) {
            Err(ml::Why::Off)
        } else {
            ml::decide(&ml::Inputs {
                enabled,
                strength,
                mesh,
                menu_open: p.is_open(),
                wheel_open: p.wheel_open(),
                facts: facts.map(|f| f.0),
                facts_age_ms: facts.map_or(u64::MAX, |f| now.saturating_sub(f.1)),
            })
        };
        let item = facts.and_then(|f| f.0.mask).map(|m| m.1);
        if let Some((ev, kv)) = self.edges.step(d, item) {
            crate::probe_live::emit_ext(ev, &kv);
            crate::log(&format!("{ev}: {}", kv.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ")));
        }
        let look = match d {
            Ok(l) => l,
            Err(_) => {
                p.hide_image();
                return;
            }
        };
        let Some((w, h)) = p.target_size() else { return };
        let want = (w, h, look);
        // a finished build goes to the cache
        if self.building.as_ref().is_some_and(|b| b.1.is_finished()) {
            if let Some((k, j)) = self.building.take() {
                match j.join() {
                    Ok(px) => self.cache = Some((k, px)),
                    Err(_) => {
                        DISABLED.store(true, Relaxed);
                        crate::log("mask_vignette: the image build panicked: off for this session");
                    }
                }
            }
        }
        match &self.cache {
            Some((k, px)) if *k == want => {
                p.show_image(key_of(w, h, look), w, h, px);
            }
            _ => {
                // the old look stays up while the new one is built (one build at a time)
                if self.building.is_none() {
                    self.building = std::thread::Builder::new().name("vw-mask-vignette".into()).spawn(move || ml::render(w, h, look)).ok().map(|j| (want, j));
                }
            }
        }
    }
}
