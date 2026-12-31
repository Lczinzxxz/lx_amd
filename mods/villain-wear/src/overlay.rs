//! Starts the overlay pieces the player's config asks for. Nothing is installed unless
//! `villain-wear-render.txt` (beside the DLL) says so; the default is the game exactly as it was.
//!
//! ```text
//! mode = off | observe | rect | canvas      (default off)
//!   observe : DXGI hooks log what they see (spike step 1); nothing is drawn
//!   rect    : also draws one solid rectangle, no input hooks (step 2)
//!   canvas  : draws the studio canvas as a textured quad, installs the input hooks, runs the UI thread
//!             (steps 3 to 5). The studio runs on a MOCK game for the try-on; its look controls are the real ones.
//! frame_work = off | on                     (default off)
//!   on      : the look changes, mod on/off and "put on now" that call into the game run from the frame hook.
//!             Off, the settings take effect at the next load (next dress).
//! studio_ui = off | on                      (default off; only meaningful with mode = canvas)
//!   on      : the UI thread calls the studio bridge each tick (`cac_ui::studio_host`): the real world status, entry
//!             decision and facet availability appear in the studio panel (Character screen, "Wardrobe Studio"), the
//!             model browser (Character screen, "Models") lists `catalog-models.tsv` beside the DLL when it is there,
//!             and the camera key hint comes from the real key map. It implies NOTHING else: it does NOT enable
//!             `studio_adapter` (without it the panel says "not assessed" and entry is refused), `gate_feed`,
//!             `frame_work` or any write. It never sends `Open`; a model Apply or Switch back is logged (bounded) and
//!             answered "Not available: live game operations are disabled"; the camera shows "requested" because no
//!             read-back exists; `studio_active` is true only if the machine's real phase is Active (never forced).
//! anim_wheel = off | on                     (default off; needs mode = canvas; see anim_wheel.rs)
//!   on      : holding `anim_wheel_key` (default 6) or `anim_wheel_pad` (default LB + D-pad Up) with the menu closed
//!             shows the animation wheel; what is picked plays on the PLAYER.
//! anim_wheel_mode = off | standalone | game_wheel   (wins over anim_wheel; game_wheel: hold LB, RB, RB shows an
//!             Animations page in the game's own wheel, letting go of LB plays; see anim_wheel.rs)
//! ```
//! Runs on the worker thread (never under the loader lock). Every piece is optional and failing to install
//! one leaves the game untouched.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use cac_core::{Catalog, Gender, ModelCatalog};
use cac_input_pure::InputSink;
use cac_render::{Focus, channel};
use cac_ui::app::{App, Key};
use cac_ui::keymap::{self, CamKeyTracker};
use cac_ui::mock::MockBackend;
use cac_ui::presenter::{Presenter, RawFrame};
#[cfg(feature = "testkit")]
use cac_ui::studio_host::{HostReport, HostWorld, StudioHost};
use cac_ui::text::Text;

use crate::input::hooks;
use crate::render::d3d12::Mode;
use crate::render::dxgi_hook;
use crate::{beside, beside_read, log, read_render_cfg};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    Off,
    Observe,
    Rect,
    Canvas,
}

const MODEL_FAVS_FILE: &str = "villain-wear-model-favourites.txt";

static LEVEL: OnceLock<Level> = OnceLock::new();

/// Mod load: the overlay level from the render config (`mode`). True for canvas mode, which the animation wheel needs.
pub(crate) fn configure_level(text: &str) -> bool {
    let level = match crate::wears_logic::parse_value(text, "mode").as_deref() {
        Some("observe") => Level::Observe,
        Some("rect") => Level::Rect,
        Some("canvas") => Level::Canvas,
        _ => Level::Off,
    };
    let _ = LEVEL.set(level);
    level == Level::Canvas
}

#[cfg(feature = "testkit")]
fn read_studio_ui() -> bool {
    crate::wears_logic::parse_studio_ui(&read_render_cfg())
}

type Prefetched = (ModelCatalog, cac_core::fur_palette::PaletteTable);
static PREFETCH: std::sync::Mutex<Option<std::thread::JoinHandle<Prefetched>>> = std::sync::Mutex::new(None);

/// Reads the model list and the fur palettes on a thread, so the UI thread finds them ready (`ui_thread` joins it).
/// Only in canvas mode, the one mode with a UI thread.
pub(crate) fn prefetch_data() {
    if LEVEL.get() != Some(&Level::Canvas) {
        return;
    }
    let job = std::thread::Builder::new()
        .name("vw-prefetch".into())
        .spawn(|| (load_model_catalog(), crate::characters::fur_palettes()));
    if let (Ok(j), Ok(mut slot)) = (job, PREFETCH.lock()) {
        *slot = Some(j);
    }
}

/// The prefetched data when the thread finished (or is finishing); read here when there is none or it panicked.
fn take_prefetched() -> Prefetched {
    let job = PREFETCH.lock().ok().and_then(|mut s| s.take());
    job.and_then(|j| j.join().ok()).unwrap_or_else(|| (load_model_catalog(), crate::characters::fur_palettes()))
}

/// `catalog-models.tsv` beside the DLL (local game data, never shipped): the model browser's list. Missing, too big or
/// unparsable: only the two leads are listed, and the log says why.
fn load_model_catalog() -> ModelCatalog {
    const MAX_BYTES: u64 = 8 * 1024 * 1024;
    let Some(text) = crate::read_data_or_builtin("catalog-models.tsv", MAX_BYTES) else {
        log("studio_ui: catalog-models.tsv not available; the model browser lists only the two leads");
        return ModelCatalog::new();
    };
    match ModelCatalog::from_tsv(&text).map_err(|e| format!("line {}: {}", e.line, e.what)) {
        Ok(mut c) => {
            log(&format!("studio_ui: catalog-models.tsv: {} models", c.len()));
            // child models are never offered (owner 12-11): the child list and the child-word rule
            let kids = c.remove_where(|m| cac_core::people::child_signifier(m.key, &m.model, &[]).is_some() || cac_core::people::child_name(&m.display));
            log(&format!("studio_ui: {kids} child models taken out of the model list"));
            add_people(&mut c);
            let bodies: std::collections::HashMap<u64, Gender> =
                c.iter().filter(|m| m.kind == cac_core::models::Kind::Ped).filter_map(|m| Some((m.key, body_of_name(&m.model, &m.display)?))).collect();
            log(&format!("studio_ui: {} characters with a known body", bodies.len()));
            let _ = MODEL_BODIES.set(bodies);
            c
        }
        Err(e) => {
            log(&format!("studio_ui: catalog-models.tsv not usable ({e}); the model browser lists only the two leads"));
            ModelCatalog::new()
        }
    }
}

/// The Any person list as read (cac_core::people): the body gender of a person target (its sex column).
static PEOPLE: OnceLock<cac_core::people::PeopleList> = OnceLock::new();

/// The body of every character the Models tab offers whose name or label tells it: the people list knows only some.
static MODEL_BODIES: OnceLock<std::collections::HashMap<u64, Gender>> = OnceLock::new();

#[derive(Clone, Copy)]
enum EditedTarget {
    Lead(Gender),
    Npc(u64),
    Played(u64),
}

fn edited_lead_of(
    st_kind: Option<crate::target::Kind>,
    st_lead_male: Option<bool>,
    wanted: crate::target::Kind,
    preview_prior: Option<crate::target::Kind>,
    played: Option<Gender>,
) -> Option<Gender> {
    if st_kind == Some(crate::target::Kind::Partner) {
        if let Some(m) = st_lead_male {
            return Some(if m { Gender::Male } else { Gender::Female });
        }
    }
    if wanted == crate::target::Kind::Partner || preview_prior == Some(crate::target::Kind::Partner) {
        return match played {
            Some(Gender::Female) => Some(Gender::Male),
            Some(Gender::Male) => Some(Gender::Female),
            other => other,
        };
    }
    played
}

/// The lead the menu edits: the other lead while it is the target (Partner) or while a model preview opened from
/// Partner is active/closing, else the played one. Random character's pool and Protagonist Swap's line follow it.
pub(crate) fn edited_lead() -> Option<Gender> {
    let st = crate::target::status();
    let wanted = crate::target::wanted();
    let preview_prior = MODEL_PREVIEW.try_lock().ok().and_then(|pv| pv.map(|(prior, _)| prior));
    let played = crate::model_swap::original_lead().or_else(crate::add_items::player_body);
    edited_lead_of(st.kind, st.lead_male, wanted, preview_prior, played)
}

/// Protagonist Swap dresses the edited lead: keep the target on it (Me or Partner).
fn keep_lead_target() {
    if !matches!(crate::target::wanted(), crate::target::Kind::Me | crate::target::Kind::Partner)
        && !matches!(crate::target::status().kind, Some(crate::target::Kind::Me | crate::target::Kind::Partner))
    {
        crate::target::ask(crate::target::Kind::Me);
    }
}

fn edited_target_model(e: EditedTarget) -> Option<u64> {
    const LUCIA_MODEL: u64 = 0x6b13_b6b4_3f95_9856;
    const JASON_MODEL: u64 = 0xfbf1_dae4_1545_b75d;
    match e {
        EditedTarget::Lead(Gender::Female) => Some(LUCIA_MODEL),
        EditedTarget::Lead(Gender::Male) => Some(JASON_MODEL),
        EditedTarget::Lead(Gender::Any) => None,
        EditedTarget::Npc(m) | EditedTarget::Played(m) => (m != 0).then_some(m),
    }
}

fn body_of_target(model: u64, name: &str, listed_female: Option<bool>) -> Option<Gender> {
    const LUCIA_MODEL: u64 = 0x6b13_b6b4_3f95_9856;
    const JASON_MODEL: u64 = 0xfbf1_dae4_1545_b75d;
    if model == LUCIA_MODEL {
        return Some(Gender::Female);
    }
    if model == JASON_MODEL {
        return Some(Gender::Male);
    }
    if let Some(f) = listed_female {
        return Some(if f { Gender::Female } else { Gender::Male });
    }
    body_of_name(name, "")
}

/// The body a model name tells (`a_f_y_...`, `cmp_recrd_f_00`), else its label's "(F)" / "(M)".
fn body_of_name(name: &str, label: &str) -> Option<Gender> {
    let low = name.to_ascii_lowercase();
    if low.contains("_f_") || low.starts_with("a_f_") || low.starts_with("s_f_") || low.starts_with("g_f_") || low.starts_with("u_f_") || low.contains("_female") {
        Some(Gender::Female)
    } else if low.contains("_m_") || low.starts_with("a_m_") || low.starts_with("s_m_") || low.starts_with("g_m_") || low.starts_with("u_m_") || low.contains("_male") {
        Some(Gender::Male)
    } else if label.contains("(F)") {
        Some(Gender::Female)
    } else if label.contains("(M)") {
        Some(Gender::Male)
    } else {
        None
    }
}

/// The "Any person" list (catalog-people-models.tsv, cac_core::people, ported from Modmee): adults only, checked again.
fn add_people(c: &mut ModelCatalog) {
    let file = cac_core::people::PEOPLE_FILE;
    let l = PEOPLE.get();
    if l.is_some() {
        // read once (its sex column names the body gender of a person target)
        let n = l.map_or(0, |l| l.apply(c));
        return log(&format!("studio_ui: {file}: Any person list applied again ({n} new)"));
    }
    let Some(text) = crate::read_data_or_builtin(file, 2 * 1024 * 1024) else {
        return log(&format!("studio_ui: no {file} available; no Any person list"));
    };
    match cac_core::people::PeopleList::from_tsv(&text).map_err(|e| format!("line {}: {}", e.line, e.what)) {
        Ok(l) => {
            let added = l.apply(c);
            log(&format!(
                "studio_ui: {file}: {} adults under Any person ({added} new to the model list); {} waiting, {} refused (a known child signifier)",
                l.len(),
                l.waiting,
                l.refused
            ));
            let _ = PEOPLE.set(l);
        }
        Err(e) => log(&format!("studio_ui: {file} not usable ({e}); no Any person list")),
    }
}

/// `thumbs-atlas.bin` + `thumbs-index.tsv` beside the DLL (local game data baked by `tools/thumbs/bake.py`, never
/// shipped): the clothing browser's item pictures and swatches. Read once, read-only, size-checked and parsed by
/// `cac_ui::thumbs::Atlas`; missing or unusable, the browser keeps its glyphs and procedural chips and the log says why.
fn load_thumbs() -> Option<Arc<cac_ui::thumbs::Atlas>> {
    let dir = beside_read(cac_ui::thumbs::ATLAS_FILE)?.parent()?.to_path_buf();
    if !dir.join(cac_ui::thumbs::ATLAS_FILE).exists() {
        log("overlay: no thumbs-atlas.bin beside the DLL; the clothing browser shows category glyphs and drawn chips");
        return None;
    }
    match cac_ui::thumbs::Atlas::load_dir(&dir) {
        Ok(a) => {
            let (cards, swatches) = a.cell_counts();
            log(&format!("overlay: thumbs atlas: {} items, {cards} card pictures, {swatches} swatches", a.len()));
            Some(Arc::new(a))
        }
        Err(e) => {
            log(&format!("overlay: thumbs atlas not usable ({e}); the clothing browser shows category glyphs and drawn chips"));
            None
        }
    }
}

#[cfg(feature = "testkit")]
fn wall_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

static SINK: InputSink = InputSink::new();
static STARTED: OnceLock<()> = OnceLock::new();

pub fn start(catalog: Arc<Catalog>) {
    if STARTED.set(()).is_err() {
        return;
    }
    #[cfg(feature = "testkit")]
    let studio_ui = {
        let on = read_studio_ui();
        log(&format!("overlay: studio_ui (studio bridge in the UI thread, no Open, no write): {} (set `studio_ui = on` in villain-wear-render.txt; default off; needs mode = canvas)", if on { "ON" } else { "off" }));
        on
    };
    #[cfg(not(feature = "testkit"))]
    let studio_ui = false;
    let level = LEVEL.get().copied().unwrap_or(Level::Off);
    log(&format!("overlay: mode {level:?} (set `mode = observe|rect|canvas` in villain-wear-render.txt; default off)"));
    if level == Level::Off {
        return;
    }
    let (writer, reader) = channel();
    let mode = match level {
        Level::Observe => Mode::Off,
        Level::Rect => Mode::SolidRect { x: 64, y: 64, w: 480, h: 200, rgba: [0.55, 0.10, 0.12, 0.75] },
        _ => Mode::Canvas,
    };
    match dxgi_hook::install(mode, reader) {
        Ok(report) => log(&format!("overlay: DXGI hooks: {report:?}")),
        Err(e) => {
            log(&format!("overlay: DXGI hooks NOT installed ({e}); nothing is drawn"));
            return;
        }
    }
    if level != Level::Canvas {
        return;
    }
    let focus: &'static Arc<Focus> = Box::leak(Box::new(Arc::new(Focus::new())));
    crate::hotkeys::apply_sink(&SINK);
    match hooks::install(&**focus, &SINK) {
        Ok(report) => log(&format!("overlay: input hooks: {report}")),
        Err(e) => {
            log(&format!("overlay: input hooks NOT installed ({e}); the studio cannot be opened"));
            return;
        }
    }
    let spawned = std::thread::Builder::new().name("villain-wear-ui".into()).spawn(move || {
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ui_thread(catalog, writer, focus.clone(), studio_ui)));
        if run.is_err() {
            hooks::on_close();
            crate::eye_colour::menu_closed();
            crate::addon_host::panels_menu_closed();
            pswap_trial_closed();
            hover_pick_clear();
            focus.kill();
            log("overlay: the UI thread PANICKED; the studio is off for this session and the game has its input");
        }
    });
    if let Err(e) = spawned {
        log(&format!("overlay: UI thread not started ({e})"));
    }
}

/// The section camera was switched by the owner (Numpad *, L3 held) or back on as the menu closed.
fn section_cam_toggle_log(on: bool, by: &str) {
    let state = if on { "on" } else { "off" };
    log(&format!("section_cam_toggle: {state} ({by}); off shows the game's own camera"));
    crate::probe_live::emit_ext("section_cam_toggle", &[("on", state.into()), ("by", by.into())]);
}

/// The map lives in `cac_ui::keymap` (pure, host-tested); see there for the choice of the StudioFocus keys.
fn key_of(vk: u16, shift: bool) -> Option<Key> {
    keymap::key_of(crate::hotkeys::remap_vk(vk), shift)
}

fn pad_keys(prev: u16, cur: u16, lt: (u8, u8), rt: (u8, u8)) -> Vec<Key> {
    keymap::pad_keys(prev, cur, lt, rt)
}

/// The menu's try-on goes to the mock game as before, and each garment hovered or committed is also handed to the
/// wardrobe takeover (`probe_logic::TAKEOVER_PICK`), which dresses the home wardrobe's copy with it when
/// `probe_takeover = on` (otherwise nobody reads the pick).
/// Set for the frame in which a held A or held left-click raised a combine commit.
/// The model played when the menu opened (0: the lead's own), put back when a Random character model was not worn.
static OPEN_MODEL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static COMBINE_NEXT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The pick sequence (`TAKEOVER_PICK` >> 32) of the last kept piece (UI thread): a trial that ends must not clear it,
/// since its preview is the base already and a ClearPick would drop its pending keep.
static LAST_KEEP_SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The trial ended (HoverEnd, Discard, Interrupt): the hovered preview comes off the copy (TakeoverCmd::ClearPick),
/// unless the current pick is a kept or committed one (`protect`). Pure: which sequence to clear, if any.
fn trial_end_clear(pick: u64, protect: &[u32]) -> Option<u32> {
    crate::probe_logic::unpack_pick(pick).map(|(seq, _)| seq).filter(|seq| !protect.contains(seq))
}

struct PickBackend {
    inner: cac_ui::mock::MockBackend,
    hovered: Option<u32>,
    /// The wear style the menu chose for the piece it is about to hover (`Backend::style_hint`): (item, variant).
    style: Option<(u32, Option<u32>)>,
    /// The style the hovered piece went out with (0 = none chosen), for its commit.
    hovered_style: u32,
    /// The pick sequence the last Commit went out with (0 = none): never cleared by a later trial end.
    committed_seq: u32,
}

impl cac_ui::backend::Backend for PickBackend {
    fn catalog(&self) -> &Arc<Catalog> {
        self.inner.catalog()
    }
    fn view(&self) -> cac_ui::backend::View {
        self.inner.view()
    }
    fn send(&mut self, input: cac_core::TryOnInput) {
        if crate::capture::test_on() {
            self.inner.send(input);
            return;
        }
        match &input {
            cac_core::TryOnInput::Hover(p) => {
                self.hovered = Some(p.item);
                // a pack-only piece (or every piece of a whole-suit preset): hold all owner models while hovered
                if let Some(pairs) = cac_core::mat_override::preset_pairs(p.item) {
                    crate::pack_hold::note_hover_many(pairs.into_iter().map(|(it, _)| it));
                } else if let Some(pairs) = crate::outfits_logic::outfit_pairs(p.item) {
                    // a model's outfit: every piece's pack (owner 12-19: pieces left out took the face with them)
                    crate::pack_hold::note_hover_many(pairs.into_iter().map(|(it, _)| it));
                } else {
                    crate::pack_hold::note_hover(p.item);
                }
                // its wear style (findings/CS-wear-styles.md): the one chosen in the menu, else none (its own)
                let var = self.style.take().filter(|(i, _)| *i == p.item).and_then(|(_, v)| v).unwrap_or(0);
                self.hovered_style = var;
                crate::probe_logic::set_takeover_pick_styled(p.item, var);
            }
            cac_core::TryOnInput::Commit => {
                // the keep itself goes from the menu's own list (`App::take_kept`, drained in the UI loop): this
                // backend only sees a commit when its mock preview was ready, which in game it often was not
                if let Some(item) = self.hovered {
                    crate::probe_logic::set_takeover_pick_styled(item, self.hovered_style);
                    self.committed_seq = (crate::probe_logic::TAKEOVER_PICK.load(std::sync::atomic::Ordering::Relaxed) >> 32) as u32;
                }
            }
            cac_core::TryOnInput::HoverEnd | cac_core::TryOnInput::Discard | cac_core::TryOnInput::Interrupt(_) => {
                // the mock ends its trial; the copy's hovered preview comes off too (as the Wear card's clear below)
                self.hovered = None;
                use std::sync::atomic::Ordering::Relaxed;
                let protect = [LAST_KEEP_SEQ.load(Relaxed), self.committed_seq];
                if let Some(seq) = trial_end_clear(crate::probe_logic::TAKEOVER_PICK.load(Relaxed), &protect) {
                    crate::probe_logic::push_takeover_cmd(crate::probe_logic::TakeoverCmd::ClearPick(seq));
                }
            }
            _ => {}
        }
        self.inner.send(input);
    }
    fn style_hint(&mut self, item: u32, chosen: Option<u32>) {
        self.style = Some((item, chosen));
    }
    fn set_committed(&mut self, look: cac_core::Appearance) {
        // Prefetch fur packs 2571 (1a63cd8e), 3850 (ed18ae9d), 972 (6515cecd), 2013 (ae55c064) so Fur tab hovers are instant.
        let extra = [0x1a63_cd8eu32, 0xed18_ae9d, 0x6515_cecd, 0xae55_c064];
        crate::pack_hold::note_look(look.outfit.pieces().iter().map(|p| p.item).chain(extra));
        self.inner.set_committed(look);
    }
    fn try_save(&mut self) -> Result<cac_core::Appearance, cac_core::SaveWait> {
        self.inner.try_save()
    }
    fn advance(&mut self, dt_ms: u32) {
        self.inner.advance(dt_ms);
    }
    fn controls(&self) -> cac_ui::backend::Controls {
        self.inner.controls()
    }
    fn controls_mut(&mut self) -> &mut dyn cac_ui::backend::ControlsApi {
        self.inner.controls_mut()
    }
}

/// The UI thread's tick period (about 120 Hz; idle frames are skipped by the presenter).
const FRAME_MS: u64 = 8;

/// Canvas pixels per raw mouse count (the studio cursor reads WM_INPUT deltas, which skip Windows acceleration).
const POINTER_SPEED: f32 = 2.5;

#[cfg_attr(not(feature = "testkit"), allow(unused_variables))]
fn ui_thread(catalog: Arc<Catalog>, writer: cac_render::Writer, focus: Arc<Focus>, studio_ui: bool) {
    let text = match Text::embedded() {
        Ok(t) => t,
        Err(e) => {
            log(&format!("overlay: fonts not usable ({e}); the studio cannot draw"));
            return;
        }
    };
    // the game's fit answers for every catalog item: asked on the game thread, read here for "Fits my body"
    let _ = crate::probe_logic::FIT_TABLE.set(crate::probe_logic::FitTable::new(catalog.iter_ids().collect()));
    crate::capture::set_catalog(&catalog);
    // Wear on the player equips and takes off only catalog pieces (the adult wardrobe)
    crate::player_wear::set_catalog(catalog.iter_ids());
    let cat_of = catalog.clone(); // the hovered tattoo's own area frames the camera (below)
    let outfit_cat = catalog.clone(); // the Outfits chip names each outfit's top pieces
    let impex_cat = catalog.clone(); // shared character files: pieces known, names written
    let backend = MockBackend::new_with_controls(catalog, &[], Gender::Female, Box::new(crate::controls::DllControls));
    let backend = PickBackend { inner: backend, hovered: None, style: None, hovered_style: 0, committed_seq: 0 };
    let mut app = App::new(Box::new(backend), text, Gender::Female);
    app.set_thumbs(load_thumbs());
    // the desktop cursor passes through and is the pointer (owner 2026-12-10): none of our own is drawn, except while
    // the native cursor stays hidden (hooks::draw_own_pointer, set every frame)
    app.system_cursor = true;
    // ui_scale = auto|0.75..2.0 (owner 12-11: the UI scales with the screen; auto keeps captions >= ~10 px)
    let ui_cfg = read_render_cfg();
    match cac_ui::theme::parse_ui_scale(&ui_cfg) {
        Ok(Some(v)) => {
            app.ui_scale = v;
            app.ui_scale_auto = false;
            log(&format!("overlay: ui_scale {v:.2} (config)"));
        }
        Ok(None) => {
            app.ui_scale_auto = true;
            log("overlay: ui_scale auto (scales with the window's height; config ui_scale = auto|0.75..2.0)");
        }
        Err(w) => {
            app.ui_scale_auto = true;
            log(&format!("overlay: {w}"));
        }
    }
    #[cfg(feature = "testkit")]
    let mut host = studio_ui.then(StudioHost::new);
    // the Character screen's list is a read-only local file: always loaded (owner 2026-12-10: no models listed with
    // studio_ui off)
    let (models_cat, fur_palettes) = take_prefetched();
    app.set_model_catalog(&models_cat);
    // the Fur tab (owner 12-11): the furry list's items, and the outfits that hold one of them (added as they are read)
    // load_catalog already parsed the list into FUR_ITEMS (same sorted list); read it again only if that is missing
    let fur = crate::probe_logic::FUR_ITEMS.get().cloned().unwrap_or_else(crate::characters::fur_list);
    app.set_fur(fur.clone());
    app.set_fur_palettes(fur_palettes.clone());
    // the fur strand zones read a colourway's rows as colours (hair_colour.rs, strand_zones_logic.rs)
    crate::hair_colour::set_palettes(fur_palettes.clone());
    crate::saved_looks::set_fur_palettes(fur_palettes.clone());
    // per-lead zone colourways (findings/DX-colour-zones-live.md): the saved book, to the menu and the dress paths
    let colourways = crate::add_items::load_colourways();
    let sync_wolf_fur = |b: &cac_core::colourway::ColourwayBook, lead: Option<cac_core::colourway::Lead>| {
        crate::saved_looks::sync_wolf_fur(b, lead, Some(&fur_palettes));
    };
    sync_wolf_fur(&colourways, crate::add_items::player_body().and_then(cac_core::colourway::Lead::of_body));
    crate::add_items::set_colourways(colourways.clone());
    // per-part RGB material overrides (`c69879c5` Fox, `f253ef95` Cat)
    let mat_overrides = beside(cac_core::mat_override::MAT_FILE)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|s| cac_core::mat_override::MatOverrideBook::from_file_text(&s))
        .unwrap_or_default();
    if !mat_overrides.is_empty() {
        log(&format!("mat_override: loaded {} saved part overrides", mat_overrides.len()));
    }
    crate::saved_looks::set_live_books(colourways.clone(), mat_overrides.clone());
    app.set_colourways(colourways);
    crate::mat_override::set_book(mat_overrides.clone());
    app.set_mat_overrides(mat_overrides);
    // per-lead Saved Looks beside the DLL (migrates legacy cac-outfits.txt once into Lucia)
    let (lucia_looks, jason_looks) = crate::saved_looks::load_all();
    app.set_saved_looks(Gender::Female, lucia_looks);
    app.set_saved_looks(Gender::Male, jason_looks);
    // Model tab favourites (owner 12-12): one hex model key per line
    let favs: Vec<u64> = beside(MODEL_FAVS_FILE)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| t.lines().filter_map(|l| u64::from_str_radix(l.trim().trim_start_matches("0x"), 16).ok()).collect())
        .unwrap_or_default();
    app.set_model_favourites(favs);
    // items the game does not load (owner 12-11, findings/DQ-unloaded-packs.md): hidden unless "Show unavailable"
    // with pack_hold on, those whose owner model is known are shown: the owner is held while the card is used (DW)
    // r18h (owner: "unhide all items, we have the pack unlock fix"): with pack_hold on nothing is hidden; the owner
    // table is still read here (logged once) for the hold itself. With it off, the old filter stays.
    let unavailable = crate::characters::unavailable_list();
    if crate::pack_hold_logic::parse_mode(&ui_cfg).0 {
        let _ = crate::pack_hold::owners();
        // only the pack-only rows come back with the hold: the gold-finish and duplicate rows stay hidden (owner
        // 12-17: Random kept putting on gold pieces because this list was emptied)
        let mut keep: Vec<u32> = unavailable.into_iter().filter(|(_, why)| !why.starts_with("pack ")).map(|(i, _)| i).collect();
        keep.sort_unstable();
        app.set_unavailable(keep);
    } else {
        app.set_unavailable(crate::pack_hold_logic::still_unavailable(unavailable.into_keys(), &crate::pack_hold::owners(), false));
    }
    let mut presenter = Presenter::new(app, writer, focus, (1920, 1080));
    crate::perf_log::mark_init();
    presenter.app_mut().set_hover_dwell_ms(cac_ui::app::HOVER_DWELL_MS); // owner 12-13: 0.3 s rest before a preview
    // raw mouse counts carry no Windows pointer acceleration: 1:1 felt very slow in game (owner, 2026-12-10)
    presenter.pointer_mut().speed = POINTER_SPEED;
    let mut fit_version = 0u32;
    let mut pack_version = 0u64;
    // the Outfits chip (findings/CR-outfits.md): rebuilt when the script thread's table changes; u32::MAX = never shown
    let mut outfits_version = u32::MAX;
    let mut last_host_pairs: Option<Option<Vec<cac_core::Piece>>> = None;
    let mut last_copy_slots: Vec<(u32, u32)> = Vec::new();
    let mut last_copy_up = false;
    let mut last_base_rev = 0u64;
    let mut last_copy_slots_rev = 0u64;
    let mut last_save_look_rev = 0u64;
    let mut last_save_target_zero: Option<bool> = None;
    let mut last_whose: Option<&'static str> = None;
    let mut last_outfits_ver = u32::MAX;
    #[cfg(feature = "testkit")]
    let mut last_heights = 0u64;
    let mut last_visible_drawn = u64::MAX;
    let mut last_visible_open = false;
    let mut last_twins_rev = u64::MAX;
    let mut last_fur_no_female_rev = u64::MAX;
    let mut last_cross_body_hair: Option<bool> = None;
    let mut toggle_bound = None;
    let mut last_toggle_check = 0u64;
    log(&format!("overlay: UI thread running ({})", crate::hotkeys::open_hint()));
    let (mut last, mut was_open) = (hooks::now_ms(), false);
    // the lead the Fur tab's colours went to last, for a book still settling when the menu closed
    let mut last_cw_lead = None;
    let commit_colourways = |b: cac_core::colourway::ColourwayBook, lead: Option<cac_core::colourway::Lead>| {
        // one line per settled change: which pieces got which palette rows, for whom (fur suit reports)
        log(&format!(
            "colourways: committed {} entries, lead={} [{}]",
            b.len(),
            lead.map_or("none", |l| l.token()),
            b.entries().map(|(l, i, c)| format!("{}:{i:08x}:{}", l.token(), c.decoded())).collect::<Vec<_>>().join(",")
        ));
        sync_wolf_fur(&b, lead);
        crate::saved_looks::set_live_colourways(&b);
        crate::add_items::save_colourways(&b);
        crate::add_items::set_colourways(b);
        crate::probe_logic::bump_takeover_pick();
    };
    let (mut pad_prev, mut lt_prev, mut rt_prev) = (0u16, 0u8, 0u8);
    let mut cam_keys = CamKeyTracker::default();
    // held arrows / D-pad repeat and speed up (Up, Down, Left, Right)
    let mut repeat = keymap::HoldRepeat::default();
    let mut arrows_held = [false; 4];
    // A: a tap keeps (on release), a hold past A_HOLD_MS combines (once, while still held)
    let mut a_down_at: Option<u64> = None;
    let mut a_fired = false;
    // Left-click on a combinable clothing card: quick click keeps (on release), hold past A_HOLD_MS combines
    let mut mouse_hold: keymap::ClickHold<cac_ui::app::Hit> = keymap::ClickHold::default();
    // Start: a tap saves, a hold asks to Wear the look on the player (keymap::StartTapHold)
    let mut start_hold = keymap::StartTapHold::default();
    // L3: a tap is StudioFocus (on release), a hold switches the section camera off / on (keymap::TapHold)
    let mut l3_hold = keymap::TapHold::default();
    // the Wear confirm card was shown last tick; the pick sequence of the last keep (its preview is part of the base)
    let (mut wear_card, mut last_keep_seq) = (false, 0u32);
    let mut last_stats = last;
    // what the hidden cards were last worked out for: (undrawn revision, edited body)
    let mut hidden_for = (u64::MAX, 0u64, true);
    // the animation wheel (owner 12-11): held key or chord with the menu closed, plays on the player
    let mut wheel = crate::anim_wheel::Driver::new();
    // the mask vignette (owner 12-11, mask_vignette.rs): first person with a mask on, menu and wheel closed
    let mut vignette = crate::mask_vignette::Driver::new();
    while !crate::stopping() {
        crate::perf_log::observe(presenter.is_open());
        // pace to FRAME_MS (8 ms) while open, or 25 ms while closed (cuts idle closed-menu wakeups & host polls 3x)
        let target_ms = if presenter.is_open() { FRAME_MS } else { 25 };
        let spent = hooks::now_ms().saturating_sub(last);
        std::thread::sleep(Duration::from_millis(target_ms.saturating_sub(spent).max(1)));
        let now = hooks::now_ms();
        let dt = now.saturating_sub(last).min(250) as u32;
        last = now;
        hooks::poll_toggle();
        if let Some(ft) = crate::probe_logic::FIT_TABLE.get() {
            if ft.version() != fit_version {
                fit_version = ft.version();
                presenter.app_mut().set_refused(ft.refused());
            }
        }
        let pv = crate::pack_hold::UI_VERSION.load(std::sync::atomic::Ordering::Acquire);
        if pv != pack_version {
            pack_version = pv;
            let (loading, failed) = crate::pack_hold::ui_lists();
            presenter.app_mut().set_pack_state(loading, failed);
        }
        let ov = crate::outfits_logic::OUTFITS_VERSION.load(std::sync::atomic::Ordering::Acquire);
        if ov != outfits_version {
            outfits_version = ov;
            let (_, t) = crate::outfits_logic::snapshot();
            // the Default cards: the body's own look 0 (the game's DEFAULT_LOOK), None while it is not read yet
            let default_look = cac_core::outfits::look_id(0).and_then(|id| t.get(id)).map(|e| e.pairs().into_iter().map(|(item, pack)| cac_core::Piece { item, pack }).collect());
            presenter.app_mut().set_default_outfit(default_look);
            // a lead in a Protagonist Swap character's look: the table is that character's (outfits::swap_of)
            let edited = {
                let tm = crate::preview_copy::TARGET_MODEL.load(std::sync::atomic::Ordering::Acquire);
                if tm != 0 { tm } else { crate::coll_dress::PLAYER_MODEL.load(std::sync::atomic::Ordering::Relaxed) }
            };
            let model = crate::outfits_logic::swap().map_or(edited, |s| s.key);
            let v = cac_core::outfits::view(&t, model, &outfit_cat);
            crate::probe_live::emit_ext(
                "outfit_cards",
                &[
                    ("model", crate::probe_logic::hex64(t.model)),
                    ("state", match &v { cac_core::outfits::View::Reading => "reading".to_string(), cac_core::outfits::View::Ready(c) => format!("ready_{}", c.len()), cac_core::outfits::View::Unavailable(_) => "unavailable".to_string() }),
                ],
            );
            // an outfit holding a fur item is listed on the Fur tab too
            let fur_outfits: Vec<u32> = match &v {
                cac_core::outfits::View::Ready(cards) => cards
                    .iter()
                    .map(|c| c.id)
                    .filter(|id| crate::outfits_logic::outfit_pairs(*id).is_some_and(|p| p.iter().any(|(i, _)| fur.binary_search(i).is_ok())))
                    .collect(),
                _ => Vec::new(),
            };
            if !fur_outfits.is_empty() {
                log(&format!("fur tab: {} outfits of this model hold a fur item: {:08x?}", fur_outfits.len(), fur_outfits));
            }
            if let cac_core::outfits::View::Ready(cards) = &v {
                let outfit_body = if t.model != 0 { t.model } else { model };
                cac_ui::capture_cache::set_outfit_body(outfit_body);
                crate::capture::add_outfits(&cards.iter().map(|c| c.id).collect::<Vec<_>>(), outfit_body);
            } else if model != 0 {
                cac_ui::capture_cache::set_outfit_body(model);
            }
            presenter.app_mut().set_outfits(v);
            if !fur.is_empty() {
                presenter.app_mut().set_fur(fur.iter().copied().chain(fur_outfits).collect());
            }
        }
        // heights of the people around, INFORMATION ONLY (testkit research data collection only; unread in player builds).
        #[cfg(feature = "testkit")]
        if now.saturating_sub(last_heights) >= if was_open { 5_000 } else { 60_000 } {
            static HEIGHTS_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            last_heights = now;
            if HEIGHTS_BUSY.compare_exchange(false, true, std::sync::atomic::Ordering::AcqRel, std::sync::atomic::Ordering::Relaxed).is_ok() {
                let _ = std::thread::Builder::new().name("vw-heights".into()).spawn(|| {
                    let changed = crate::add_heights(&crate::preview_copy::pool_frames());
                    if changed > 0 {
                        log(&format!("heights: {changed} model sizes measured (information only)"));
                    }
                    HEIGHTS_BUSY.store(false, std::sync::atomic::Ordering::Release);
                });
            }
        }
        if presenter.is_open() {
            presenter.app_mut().set_pad_style(if hooks::pad_is_playstation() { cac_ui::app::PadStyle::PlayStation } else { cac_ui::app::PadStyle::Xbox });
            if now.saturating_sub(last_toggle_check) >= 500 || toggle_bound.is_none() {
                last_toggle_check = now;
                crate::hotkeys::show_host_keys();
                let bound = crate::hotkeys::toggle_studio_binding();
                if bound != toggle_bound {
                    toggle_bound = bound;
                    let (key, pad) = bound.map(crate::hotkeys::toggle_studio_hint).unwrap_or_default();
                    presenter.app_mut().set_toggle_binding(key, pad);
                }
            }
            let addon_on = crate::addon_host::is_loaded();
            presenter.app_mut().set_addon(addon_on);
            {
                static LAST_EXTRA_ANIMS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(2);
                let extra = u8::from(crate::addon_host::unlock_extra_anims());
                if LAST_EXTRA_ANIMS.load(Relaxed) != extra {
                    if let Some(mut s) = cac_core::anims::try_lock() {
                        s.extra = extra != 0;
                        LAST_EXTRA_ANIMS.store(extra, Relaxed);
                    }
                }
            }
            // Random character's pool: people of the lead's own body, again when the lead or the people list changes
            {
                static POOL_FOR: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
                let lead = edited_lead();
                let stamp = match lead { Some(Gender::Female) => 1, Some(Gender::Male) => 2, _ => 0 } | if PEOPLE.get().is_some() { 4 } else { 0 };
                if stamp & 3 != 0 && POOL_FOR.swap(stamp, Relaxed) != stamp {
                    presenter.app_mut().set_random_pool(lead.map(same_body_keys).unwrap_or_default());
                }
            }
            let st = crate::target::status();
            let played = crate::coll_dress::PLAYER_MODEL.load(std::sync::atomic::Ordering::Relaxed);
            let lead = |m: bool| if m { Gender::Male } else { Gender::Female };
            let (edited, npc_body) = match st.kind {
                Some(crate::target::Kind::Nearest | crate::target::Kind::Create(_) | crate::target::Kind::Stand(_)) => {
                    let name = models_cat.get(st.npc_model).map_or("", |m| m.model.as_str());
                    let listed = PEOPLE.get().and_then(|l| l.get(st.npc_model)).and_then(|p| p.female);
                    let body = body_of_target(st.npc_model, name, listed);
                    (if body.is_some() { EditedTarget::Npc(st.npc_model) } else { EditedTarget::Npc(0) }, Some(body))
                }
                // Me while another model is played: the played model's body, not the lead's (a man swapped in by Random
                // character was dressed with Lucia's bra, twin shoes and hands)
                Some(crate::target::Kind::Me) if crate::model_swap::playing_other() => (EditedTarget::Played(played), None),
                Some(crate::target::Kind::Me | crate::target::Kind::Partner) if st.lead_male.is_some() => (EditedTarget::Lead(lead(st.lead_male.unwrap_or(false))), None),
                _ => (EditedTarget::Played(played), None),
            };
            // the lead playing another model: "Fits my body" goes by that model's body (owner 12-19: a male model on
            // Lucia listed her clothes)
            let played_body = match edited {
                EditedTarget::Played(m) if crate::model_swap::playing_other() && m != 0 => {
                    let name = models_cat.get(m).map_or("", |x| x.model.as_str());
                    let listed = PEOPLE.get().and_then(|l| l.get(m)).and_then(|p| p.female);
                    body_of_target(m, name, listed)
                }
                _ => None,
            };
            presenter.app_mut().set_played_body(played_body);
            let edited_model = edited_target_model(edited);
            presenter.app_mut().set_addon_model(edited_model);
            if !crate::capture::is_on() {
                if let Some(m) = edited_model {
                    cac_ui::capture_cache::set_body(m);
                }
            }
            let addon_name = match edited {
                EditedTarget::Npc(m) | EditedTarget::Played(m) => models_cat.get(m).map_or("", |x| x.model.as_str()),
                EditedTarget::Lead(_) => "",
            };
            presenter.app_mut().set_addon_name(addon_name);
            presenter.app_mut().set_addon_body(npc_body.flatten());
            // a lead's copy (Me, or the other lead under the partner diagnostic) is edited in its own body, not the played one's
            let lead_body = match edited {
                EditedTarget::Lead(g) => Some(g),
                _ => None,
            };
            let code = crate::probe_logic::edited_body_code(npc_body, lead_body);
            crate::probe_logic::EDITED_BODY.store(code, std::sync::atomic::Ordering::Relaxed);
            // the Fur tab's zone picker colours the edited lead only (an NPC target: none)
            let cw_lead = match edited {
                EditedTarget::Lead(g) => cac_core::colourway::Lead::of_body(g),
                EditedTarget::Played(_) => crate::add_items::player_body().and_then(cac_core::colourway::Lead::of_body),
                EditedTarget::Npc(_) => None,
            };
            presenter.app_mut().set_colourway_lead(cw_lead);
            last_cw_lead = cw_lead;
            if let Some(b) = presenter.app_mut().take_colourways() {
                commit_colourways(b, cw_lead);
            }
            if let Some(keys) = presenter.app_mut().take_model_favourites() {
                let text: String = keys.iter().map(|k| format!("{k:016x}\n")).collect();
                if !crate::write_beside_atomic(MODEL_FAVS_FILE, &text) {
                    log(&format!("model favourites: {MODEL_FAVS_FILE} not written"));
                }
            }
            if let Some(m) = presenter.app_mut().take_mat_overrides() {
                crate::mat_override::commit(&m);
            }
        }
        if presenter.is_open() && !crate::player_wear::asked() && presenter.app_mut().take_close() {
            // the close card was answered (Wear / Just exit) and any Wear taken by its job: close as the menu key would
            // (the single !presenter.is_open() && was_open cleanup below runs on this frame, including target::reset_on_close)
            presenter.close();
        }
        if !presenter.is_open() && presenter.app_mut().take_model_revert() {
            // closed without wearing a Random character: back to the model the menu was opened with
            put_back_character();
            log("model: random character not worn, switching back");
        }
        crate::capture::test_ui_tick(presenter.app_mut());
        let key_toggle = SINK.take_toggle();
        let suite_toggle = crate::capture::test_menu_toggle(presenter.is_open());
        if key_toggle || suite_toggle {
            // the menu's key (or the test suite) wins over a wheel on screen
            wheel.close(&mut presenter, "menu_key");
            if presenter.is_open() {
                // unworn changes: the app asks Wear / Just exit first and closes through take_close (owner 12-12);
                // scripted test_suite closes directly so confirmation modals never stall automated runs.
                if suite_toggle || presenter.app_mut().request_close() {
                    presenter.close();
                } else {
                    presenter.wake();
                }
            } else if let Some(flag) = crate::title_pause::title_paused() {
                // owner 12-17: not while the title's pause menu or front end is up (our clicks reached it)
                log(&format!("menu: not opened, the title's pause menu is up (flag {flag})"));
                crate::platform::host_toast("Close the pause menu to open Villain Wear", 2500);
                crate::probe_live::emit_ext("menu_open_refused", &[("why", "title_paused".into()), ("flag", flag.into())]);
            } else if !crate::vehicle_gate_logic::open_allowed(crate::vehicle_gate::effective()) {
                // owner 12-11: no menu in a vehicle (vehicle_gate.rs)
                log(&format!("menu_open_refused why={}: {}", crate::vehicle_gate_logic::WHY_REFUSED, crate::vehicle_gate_logic::NOTICE));
                crate::platform::host_toast(crate::vehicle_gate_logic::NOTICE, 2500);
                crate::probe_live::emit_ext("menu_open_refused", &[("why", crate::vehicle_gate_logic::WHY_REFUSED.into())]);
            } else if {
                crate::perf_log::open_requested();
                presenter.open(now)
            } {
                crate::perf_log::opened();
                // Stop the takeover's legacy pre-UI demo cycle (DEFAULT_TAKEOVER_ITEMS) before the preview copy
                // spawns so opening Wear never auto-equips Lucia's hat / biker jacket / boots / shades.
                crate::probe_logic::push_takeover_cmd(crate::probe_logic::TakeoverCmd::ClearPick(0));
                hover_pick_clear();
                let played = if crate::model_swap::playing_other() { crate::coll_dress::PLAYER_MODEL.load(std::sync::atomic::Ordering::Relaxed) } else { 0 };
                OPEN_MODEL.store(played, std::sync::atomic::Ordering::Relaxed);
                // the menu lists what fits the protagonist that loaded (scene watcher; unknown keeps the last body). It
                // opens on the played lead (target Me): that lead's own Undo / saved looks come back (set_edited_lead)
                match crate::probe_logic::PLAYER_BODY.load(std::sync::atomic::Ordering::Relaxed) {
                    1 => presenter.app_mut().set_edited_lead(Gender::Male),
                    2 => presenter.app_mut().set_edited_lead(Gender::Female),
                    _ => {}
                }
                crate::focus_session::open();
                pad_prev = SINK.pad().buttons;
                let _ = SINK.take_sdl_presses();
            }
        }
        if presenter.is_open() && crate::vehicle_gate_logic::should_close(crate::vehicle_gate::effective()) {
            // entered a vehicle with the menu open: the normal close path (cleanup runs below in !presenter.is_open())
            presenter.close();
            log(&format!("menu_closed why={}", crate::vehicle_gate_logic::WHY_CLOSED));
            crate::probe_live::emit_ext("menu_closed", &[("why", crate::vehicle_gate_logic::WHY_CLOSED.into())]);
        }
        crate::preview_copy::WANT.store(presenter.is_open(), std::sync::atomic::Ordering::Relaxed);
        let mut facing = 0.0f32;
        let mut menu_aim = 0u64;
        let mut menu_ovr = 0u64;
        let view = if presenter.is_open() {
            let app = presenter.app();
            // a hovered tattoo frames by its place (bone, side), as the card capture does (owner 12-12).
            // Include unzoned "Tattoos" items (e.g. arm sleeves, shoulders with zone=unknown) so their place still aims.
            let pick_item = crate::probe_logic::unpack_pick(crate::probe_logic::TAKEOVER_PICK.load(std::sync::atomic::Ordering::Relaxed)).map(|(_, item)| item);
            let pick_it = pick_item.and_then(|item| cat_of.get(item).map(|it| (item, it)));
            let is_tattoo = |c: &str| c == "Tattoos" || c.ends_with(" Tattoos");
            let placed = (app.tab == cac_ui::app::Tab::Tattoos)
                .then_some(pick_it)
                .flatten()
                .filter(|(_, it)| is_tattoo(&it.category))
                .map(|(item, it)| crate::view_code::tattoo_menu_frame(&cat_of, item, &it.category));
            // on the Tattoos tab the tattoo tried on now frames the camera by its own area, parlor style (owner 12-10
            // run 11: "it's not properly showcasing the tattoos I'm choosing like the parlor does"); else the chip
            let hovered: Option<&str> = (app.tab == cac_ui::app::Tab::Tattoos)
                .then_some(pick_it)
                .flatten()
                .map(|(_, it)| it.category.as_str())
                .filter(|c| is_tattoo(c));
            // a hovered Underwear piece frames by its finer slot: a bra at the chest, briefs at the hips (owner 12-11);
            // Bracelets/Watches frame whichever wrist the mesh actually sits on; Body Chains frame the upper torso.
            let hovered = hovered.or_else(|| {
                let (item, it) = pick_it?;
                match (it.category.as_str(), app.current_category()) {
                    ("Underwear", Some("Underwear")) => Some(crate::probe_logic::underwear_part(&it.name).unwrap_or("Underwear")),
                    // a hovered piercing frames by its place: nose and brow pieces the face (owner 12-12)
                    ("Piercings & Earrings", Some("Piercings & Earrings" | "Accessories") | None) => crate::probe_logic::piercing_part(&it.name),
                    ("Bracelets" | "Watches", _) => Some(crate::probe_logic::wrist_part(item)),
                    ("Necklaces & Chains", _) => crate::probe_logic::necklace_part(&it.name),
                    ("Hairstyles", _) => crate::section_cam::hair_part(&it.name),
                    ("Nails", _) if crate::nails_logic::wants_feet_camera(&it.category, &it.name) => Some("Toenails"),
                    _ => None,
                }
            });
            // "All" chosen (no category): the piece tried on now frames by its own category (owner 12-12: "when in
            // \"all\" camera isn't moved to proper area"); nothing tried on, the tab's own framing
            let hovered = hovered.or_else(|| {
                if app.current_category().is_some() {
                    return None;
                }
                pick_it.map(|(_, it)| it.category.as_str())
            });
            let cat = hovered.or_else(|| app.current_category());
            let v = if matches!(app.tab, cac_ui::app::Tab::Body | cac_ui::app::Tab::Skin) {
                facing = 0.0;
                crate::section_cam::View::Whole
            } else if let Some(panel_idx) = app.addon_panel_shown() {
                facing = 0.0;
                let pv = crate::addon_host::panel_camera_view(panel_idx)
                    .and_then(crate::section_cam::view_from)
                    .unwrap_or(crate::section_cam::View::Whole);
                if pv == crate::section_cam::View::Upper {
                    menu_ovr = crate::section_cam::pack_aim_override_ext(0.0, Some(0.58), -0.045, false);
                }
                pv
            } else if matches!(app.tab, cac_ui::app::Tab::Face | cac_ui::app::Tab::Eyes) || app.fur_colour_mask_only() {
                facing = 0.0;
                crate::section_cam::View::Face
            } else {
                match cat {
                    Some(c) => {
                        facing = crate::section_cam::facing_of(c);
                        crate::section_cam::menu_view_of(c)
                    }
                    None => crate::section_cam::view_of_tab(cac_ui::app::TABS.iter().find(|t| t.0 == app.tab).map_or("", |t| t.1)),
                }
            };
            match placed {
                Some((pv, pf, pa, po)) if pv != 0 || pa != 0 || po != 0 => {
                    facing = pf;
                    menu_aim = pa;
                    menu_ovr = po;
                    pv
                }
                _ => crate::section_cam::view_index(v),
            }
        } else {
            255
        };
        crate::section_cam::MENU_AIM.store(menu_aim, std::sync::atomic::Ordering::Relaxed);
        crate::section_cam::MENU_AIM_OVERRIDE.store(menu_ovr, std::sync::atomic::Ordering::Relaxed);
        // the card capture's side while it works (a tattoo's own side, owner 12-11), else the menu's
        let facing = if presenter.is_open() { crate::capture::facing_override().unwrap_or(facing) } else { facing };
        crate::section_cam::WANT_FACING.store(facing.to_bits(), std::sync::atomic::Ordering::Relaxed);
        // parlor mode while the Tattoos tab is open (owner 12-11: down to underwear, a woman's hair up, once per tab)
        // the Eyes tab's colour (owner 12-13: live like the rest)
        if presenter.is_open() {
            crate::eye_colour::menu_tick();
            crate::voice_mod::menu_tick(presenter.app().tab == cac_ui::app::Tab::Voice);
            if crate::addon_host::is_loaded() {
                let is_female = crate::probe_logic::edited_body() == Some(cac_core::Gender::Female);
                crate::addon_host::panels_menu_tick(is_female);
            }
            crate::mask_texture::tick();
        }
        crate::probe_logic::PARLOR_TAB.store(presenter.is_open() && presenter.app().tab == cac_ui::app::Tab::Tattoos, std::sync::atomic::Ordering::Relaxed);
        // the cards on screen: their packs prefetched a few at a time (pack_hold), sent only after a redraw or open-state change
        {
            let is_open_now = presenter.is_open();
            if is_open_now != last_visible_open || (is_open_now && presenter.drawn != last_visible_drawn) {
                last_visible_open = is_open_now;
                last_visible_drawn = presenter.drawn;
                static VISIBLE: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
                let now: Vec<u32> = if is_open_now { presenter.app().visible_items() } else { Vec::new() };
                if let Ok(mut v) = VISIBLE.lock() {
                    if *v != now {
                        crate::pack_hold::note_visible(now.iter().copied());
                        *v = now;
                    }
                }
            }
        }
        // Hold all fur suit preset packs (pack 2571 for Cat/Fox/gloves/paws + pack 3850 for Wolf mask) while the Fur tab is open
        static FUR_TAB_WARM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let fur_open = presenter.is_open() && presenter.app().tab == cac_ui::app::Tab::Fur;
        if fur_open != FUR_TAB_WARM.swap(fur_open, std::sync::atomic::Ordering::Relaxed) {
            if fur_open {
                let mut items = Vec::new();
                for p in cac_core::mat_override::SUIT_PRESETS {
                    items.push(p.mask);
                    items.extend_from_slice(p.zone_items);
                }
                crate::pack_hold::note_warm(items);
            } else {
                crate::pack_hold::note_warm(std::iter::empty());
            }
        }
        // External add-on tab strip mode: strip clothing while on the add-on tab without altering base
        crate::probe_logic::ADDON_TAB.store(presenter.is_open() && presenter.app().tab == cac_ui::app::Tab::Addon, std::sync::atomic::Ordering::Relaxed);
        crate::probe_logic::MASK_HIDE_TAB.store(
            presenter.is_open()
                && crate::capture::view_override().is_none()
                && matches!(presenter.app().tab, cac_ui::app::Tab::Hair | cac_ui::app::Tab::Eyes | cac_ui::app::Tab::Face),
            std::sync::atomic::Ordering::Relaxed,
        );
        // the nail pose while the Nails category is open (owner 12-11: nails were hidden in a clenched fist)
        crate::anim_play::NAILS_TAB.store(presenter.is_open() && presenter.app().current_category() == Some("Nails"), std::sync::atomic::Ordering::Relaxed);
        // the makeup pose while any Makeup face sub-category is open, and the grin/teeth pose while Grills is open
        let cur_cat = presenter.app().current_category();
        crate::anim_play::MAKEUP_TAB.store(
            presenter.is_open() && matches!(cur_cat, Some("Makeup" | "Lipstick" | "Eyeshadow" | "Eyeliner" | "Blush" | "Brows" | "Lashes")),
            std::sync::atomic::Ordering::Relaxed,
        );
        crate::anim_play::GRILLZ_TAB.store(
            presenter.is_open() && matches!(cur_cat, Some("Grills" | "Grillz Color")),
            std::sync::atomic::Ordering::Relaxed,
        );
        // while the card capture works (owner idle) its view; any owner input gives the section back the same tick.
        // The menu hears only of the owner's own section changes (card_capture off: exactly as before).
        let owner_view = view;
        let view = if presenter.is_open() { crate::capture::view_override().unwrap_or(view) } else { view };
        // the stage's centre for the section camera's sideways shift (section_cam STAGE_CX), from this frame's layout
        {
            let g = presenter.app().geo();
            if g.w > 0.0 && g.h > 0.0 {
                let cx = (g.centre.x + g.centre.w / 2.0) / g.w;
                crate::section_cam::STAGE_CX.store(cx.to_bits(), std::sync::atomic::Ordering::Relaxed);
                crate::section_cam::STAGE_ASPECT.store((g.w / g.h).to_bits(), std::sync::atomic::Ordering::Relaxed);
            }
        }
        let changed = crate::section_cam::WANT_VIEW.swap(view, std::sync::atomic::Ordering::Relaxed) != view;
        if crate::capture::section_changed_for_menu(owner_view, changed) {
            presenter.app_mut().section_screen_changed();
        }
        if !presenter.is_open() {
            if let Some(b) = presenter.app_mut().take_colourways_now() {
                commit_colourways(b, last_cw_lead);
            }
            crate::capture::ui_tick(false, false);
            if was_open {
                cac_core::hotkey_cfg::with_live(|l| l.cancel());
                hooks::on_close();
                // the studio closed itself (watchdog, window, renderer gone)
                crate::eye_colour::menu_closed();
                crate::addon_host::panels_menu_closed();
                pswap_trial_closed();
                hover_pick_clear();
                crate::probe_logic::EDITED_BODY.store(0, Relaxed);
                last_host_pairs = None;
                was_open = false;
                // people we made and the other lead's copy go with the menu (preview_copy); the next opening starts on Me
                crate::target::reset_on_close();
                if let Ok(mut pv) = MODEL_PREVIEW.lock() {
                    *pv = None; // the close already put the target back to Me
                }
            }
            cam_keys.clear();
            arrows_held = [false; 4];
            a_down_at = None;
            a_fired = false;
            mouse_hold.clear();
            start_hold.clear();
            l3_hold.clear();
            if !crate::section_cam::user_on() {
                crate::section_cam::user_reset();
                section_cam_toggle_log(true, "menu_closed");
            }
            if wear_card {
                crate::probe_live::emit_ext("player_wear_cancelled", &[("why", "menu closed".into())]);
                wear_card = false;
            }
            if !crate::player_wear::busy() {
                crate::player_wear::forget_base();
            }
            wheel.tick(&mut presenter, &SINK, now, hooks::pad_is_playstation());
            vignette.tick(&mut presenter);
            #[cfg(target_os = "linux")]
            crate::render::dxgi_hook::sync_active();
            continue;
        }
        wheel.menu_open();
        vignette.tick(&mut presenter);
        #[cfg(target_os = "linux")]
        crate::render::dxgi_hook::sync_active();
        was_open = true;
        #[cfg(not(target_os = "linux"))]
        hooks::block_title_if_open();
        if !hooks::drain_into_pointer(&SINK, presenter.pointer_mut()) {
            // another program is in front: a key held on the way there is released there
            cam_keys.clear();
            arrows_held = [false; 4];
            mouse_hold.clear();
        }
        // the native cursor is the pointer; while it stays hidden (Windows launchers) the studio draws its own
        presenter.app_mut().system_cursor = !hooks::draw_own_pointer();
        {
            let ptr = presenter.pointer_mut();
            let pos = ptr.is_active().then(|| ptr.position());
            let canvas = ptr.size();
            hooks::report_cursor(pos, canvas, presenter.target_size());
        }
        let mut keys = Vec::new();
        let search_focused = presenter.app().search_focused();
        let pending_actions = crate::hotkeys::take_pending_actions();
        if pending_actions & crate::hotkeys::ACT_SECTION_CAM != 0 {
            section_cam_toggle_log(crate::section_cam::toggle_user(), "action");
        }
        if crate::key_binds::take_clean_toggles() % 2 == 1 {
            let on = !presenter.is_clean();
            presenter.set_clean(on);
        }
        let bound = crate::key_binds::take_keys();
        if !search_focused && !cac_core::hotkey_cfg::capturing() {
            keys.extend(bound);
            if pending_actions & crate::hotkeys::ACT_CYCLE_FOCUS != 0 {
                keys.push(Key::StudioFocus);
            }
            if pending_actions & crate::hotkeys::ACT_SAVE_LOOK != 0 {
                keys.push(Key::Save);
            }
            if pending_actions & crate::hotkeys::ACT_WEAR_LOOK != 0 {
                keys.push(Key::Wear);
            }
        }
        while let Some(e) = SINK.pop_key() {
            if crate::key_binds::capture(e.vk, e.down) {
                crate::hotkeys::apply_sink(&SINK);
                presenter.app_mut().redraw();
                continue;
            }
            let shift = hooks::shift_held(&SINK);
            crate::hotkeys::on_key(e.vk, e.down);
            cam_keys.apply(e.vk, e.down);
            if let Some(i) = [0x26u16, 0x28, 0x25, 0x27].iter().position(|&v| v == e.vk) {
                arrows_held[i] = e.down;
            }
            if e.down {
                if let Some(k) = key_of(e.vk, shift) {
                    // StudioFocus, Save, and Wear are handled by PengVIn's Hotkey Editor actions
                    // so rebinding them never double-fires on the old hardcoded keys.
                    if crate::hotkeys::HOST_ACTIONS && matches!(k, Key::StudioFocus | Key::Save | Key::Wear) {
                        continue;
                    }
                    if shift && k == Key::Accept {
                        COMBINE_NEXT.store(true, Relaxed);
                    }
                    keys.push(k);
                }
            }
        }
        hooks::poll_sdl_pad();
        let mut pad = SINK.pad();
        // a tap that began and ended between two ticks still counts once (it is down for this tick only)
        pad.buttons |= SINK.take_sdl_presses();
        keys.extend(pad_keys(pad_prev, pad.buttons, (lt_prev, pad.lt), (rt_prev, pad.rt)));
        // the D-pad with RB held is the close chord, not navigation
        let dpad = |bit: u16| pad.buttons & bit != 0 && pad.buttons & 0x200 == 0;
        keys.extend(start_hold.step(now, pad.buttons & keymap::PAD_START != 0));
        let l3 = l3_hold.step(now, pad.buttons & keymap::PAD_L3 != 0);
        if l3 == Some(keymap::TapHoldEv::Hold) {
            section_cam_toggle_log(crate::section_cam::toggle_user(), "pad");
        }
        keys.extend(keymap::l3_key(l3));
        // A: tap = Accept on release, hold = Accept that combines
        if pad.buttons & keymap::PAD_A != 0 {
            let since = *a_down_at.get_or_insert(now);
            if !a_fired && now.saturating_sub(since) >= keymap::A_HOLD_MS {
                a_fired = true;
                COMBINE_NEXT.store(true, Relaxed);
                keys.push(Key::Accept);
            }
        } else if a_down_at.take().is_some() {
            if !a_fired {
                keys.push(Key::Accept);
            }
            a_fired = false;
        }
        let held = [arrows_held[0] || dpad(0x1), arrows_held[1] || dpad(0x2), arrows_held[2] || dpad(0x4), arrows_held[3] || dpad(0x8)];
        keys.extend(repeat.step(now, held));
        let mut stick = cac_input_pure::shape::stick(pad.rx, pad.ry, cac_input_pure::shape::STICK_DEAD_ZONE);
        let mut left = cac_input_pure::shape::stick(pad.lx, pad.ly, cac_input_pure::shape::STICK_DEAD_ZONE);
        let trig = cac_input_pure::shape::zoom(pad.lt, pad.rt, cac_input_pure::shape::TRIGGER_DEAD_ZONE);
        let pad_used = pad.buttons != pad_prev || pad.lt >= 128 || pad.rt >= 128 || stick != (0.0, 0.0) || left != (0.0, 0.0);
        // owner 12-12: with the pad's selector on a colour wheel the left stick picks the hue on the outer ring and the
        // right stick moves in the inner square; R3 there swaps the sticks between the wheel and the camera (and is no
        // compare hold)
        let wheel_selected = presenter.app().wheel_selected();
        let r3_down = pad.buttons & keymap::PAD_R3 != 0;
        if wheel_selected && r3_down && pad_prev & keymap::PAD_R3 == 0 {
            presenter.app_mut().toggle_wheel_cam();
        }
        if presenter.app().wheel_sticks_on() {
            presenter.app_mut().wheel_stick(left, stick, dt as f32 / 1000.0);
            stick = (0.0, 0.0);
            left = (0.0, 0.0);
        }
        (pad_prev, lt_prev, rt_prev) = (pad.buttons, pad.lt, pad.rt);
        // while the section camera draws, the right stick turns the character/pitch, triggers zoom (RT in, LT out),
        // and the left stick moves the physical camera left/right in the world and up/down in height
        let section = crate::section_cam::active();
        if section {
            let s = dt as f32 / 1000.0;
            crate::section_cam::orbit(-stick.0 * 2.2 * s, stick.1 * 1.4 * s, (-trig * 1.6 * s).exp());
            if left.0 != 0.0 {
                crate::section_cam::orbit_cam(left.0 * 2.2 * s);
            }
            if left.1 != 0.0 {
                crate::section_cam::pan_z(left.1 * 1.1 * s);
            }
        }
        // the camera widget under the character drives the section camera while it draws (buttons, keys, drag, wheel)
        presenter.app_mut().set_section_cam(section);
        let w = presenter.app_mut().take_section_cam_input();
        if section && !w.is_empty() {
            use cac_core::camera::ViewPreset as P;
            use crate::section_cam::View;
            let frame = w.frame.map(|v| match v {
                P::UpperBody => View::Upper,
                P::FaceCloseUp => View::Face,
                P::FeetInspection => View::Feet,
                _ => View::Whole,
            });
            crate::section_cam::widget_input(w.reset, frame, w.yaw_to, w.dyaw, w.dpitch, w.zoom);
            // buttons only (a drag or held key would log every tick)
            if w.reset || frame.is_some() || w.yaw_to.is_some() {
                crate::preview_copy::note("cam_widget", &format!("reset={} frame={frame:?} yaw_to={:?}", w.reset, w.yaw_to));
            }
        }
        let (cam_stick, cam_trigger) = if section { ((0.0, 0.0), 0.0) } else { (stick, trig) };
        let mut pointer = presenter.pointer_mut().drain();
        let combinable = presenter.app().combinable_hit_at(pointer.pos);
        if pointer.click && hooks::shift_held(&SINK) {
            if let Some(hit) = combinable {
                pointer.click = false;
                let _ = mouse_hold.step(now, false, false, None);
                if presenter.app_mut().combine_hit(hit) {
                    COMBINE_NEXT.store(true, Relaxed);
                }
                presenter.wake();
            }
        } else {
            match mouse_hold.step(now, pointer.click, pointer.left_down, combinable) {
                Some(keymap::ClickHoldEv::Click) => {
                    pointer.click = true;
                }
                Some(keymap::ClickHoldEv::Combine(hit)) => {
                    pointer.click = false;
                    if presenter.app_mut().combine_hit(hit) {
                        COMBINE_NEXT.store(true, Relaxed);
                    }
                    presenter.wake();
                }
                None => {
                    pointer.click = false;
                }
            }
        }
        let compare_held = (!search_focused && crate::hotkeys::is_compare_down()) || (r3_down && !wheel_selected);
        let raw = RawFrame { pointer, keys, compare_held, pad: pad_used, cam_keys: cam_keys.keys(), cam_stick, cam_trigger };
        let owner_input = crate::capture::owner_input(&raw);
        #[cfg(feature = "testkit")]
        if let Some(h) = host.as_mut() {
            // the studio bridge: read-only (the adapter's World answers every write with Unsupported), never an Open
            let app = presenter.app_mut();
            let wall = wall_ms();
            let rep = match crate::studio_link::with_studio(|sw, world, store| h.tick(app, Some(HostWorld { sw, world, store }), None, wall)) {
                Some(r) => r,
                // no adapter running (`studio_adapter` off): nothing is read, the panel says "not assessed"
                None if !crate::studio_link::studio_running() => h.tick(app, None, None, wall),
                // the pump holds the adapter for a few reads: keep the last view this tick
                None => HostReport::default(),
            };
            for line in rep.log {
                log(&line);
            }
        }
        // items with a live twin (add_items) fit the body the twin is for
        let twins_rev = crate::add_items::twins_rev();
        if twins_rev != last_twins_rev {
            if let Ok(l) = crate::add_items_logic::LIVE_TWINS.try_read() {
                let of = |rig| l.iter().filter(|t| t.rig == rig).map(|t| t.item).collect::<Vec<u32>>();
                presenter.app_mut().set_cross_fit(&of(crate::add_items_logic::Rig::Mr1), &of(crate::add_items_logic::Rig::Fr1));
                last_twins_rev = twins_rev;
            }
        }
        let fur_nf_rev = crate::add_items::fur_no_female_rev();
        if fur_nf_rev != last_fur_no_female_rev {
            presenter.app_mut().set_fur_no_female(&crate::add_items::fur_without_female());
            last_fur_no_female_rev = fur_nf_rev;
        }
        let cbh = crate::mesh_patch::hair_cross_body();
        if last_cross_body_hair != Some(cbh) {
            presenter.app_mut().set_cross_body_hair(cbh);
            last_cross_body_hair = Some(cbh);
        }
        // kept items show as worn: revision-gated so the 125 Hz UI loop skips redundant locks, clones and ped reads
        let copy_up = crate::preview_copy::COPY_PED.load(std::sync::atomic::Ordering::Relaxed) != 0;
        let base_rev = crate::player_wear::base_rev();
        let copy_slots_rev = crate::probe_logic::copy_slots_rev();
        let pairs_dirty = copy_up != last_copy_up || (copy_up && base_rev != last_base_rev);
        let slots_dirty = copy_up != last_copy_up || (copy_up && copy_slots_rev != last_copy_slots_rev);
        let mut pairs_changed = false;
        if pairs_dirty {
            last_base_rev = base_rev;
            let new_pairs = if copy_up { crate::player_wear::published_pairs() } else { None };
            if last_host_pairs.as_ref() != Some(&new_pairs) {
                last_host_pairs = Some(new_pairs);
                pairs_changed = true;
            }
        }
        let mut slots_changed = false;
        if slots_dirty {
            last_copy_slots_rev = copy_slots_rev;
            let new_slots = if copy_up {
                let s = crate::probe_logic::copy_slots_snapshot();
                if s.is_empty() { crate::player_wear::copy_worn_slots() } else { s }
            } else {
                Vec::new()
            };
            if last_copy_slots != new_slots {
                last_copy_slots = new_slots;
                slots_changed = true;
            }
        }
        last_copy_up = copy_up;
        let whose = crate::outfits_logic::swap().map(|s| s.name);
        if last_whose != whose {
            slots_changed = true;
            last_whose = whose;
        }
        let host_pairs_ref: Option<&[cac_core::Piece]> = last_host_pairs.as_ref().and_then(|o| o.as_deref());
        if pairs_changed || slots_changed {
            let mut merged_slots: Vec<(u32, u32)> = last_copy_slots
                .iter()
                .map(|&(i, s)| (crate::add_items_logic::base_card_of(i), s))
                .collect();
            if let Some(pairs) = host_pairs_ref {
                for p in pairs {
                    let card = crate::add_items_logic::base_card_of(p.item);
                    if !merged_slots.iter().any(|(i, _)| *i == card) {
                        if let Some(slot) = crate::people_slots::learned_slot(card).or_else(|| crate::people_slots::learned_slot(p.item)) {
                            merged_slots.push((card, slot));
                        }
                    }
                }
            }
            let app = presenter.app_mut();
            let mut drawn: Vec<u32> = Vec::with_capacity(last_copy_slots.len() * 2);
            for &(i, _) in &last_copy_slots {
                drawn.push(i);
                let card = crate::add_items_logic::base_card_of(i);
                if card != i {
                    drawn.push(card);
                }
            }
            app.set_copy_drawn(drawn);
            // Include both raw worn IDs and mapped parent/card IDs (female fur copies & colourway children) plus host pairs.
            if crate::capture::test_on() {
                let mut suite_worn: Vec<u32> = Vec::with_capacity(merged_slots.len() * 2);
                for &(i, _) in &merged_slots {
                    suite_worn.push(i);
                    let card = crate::add_items_logic::base_card_of(i);
                    if card != i {
                        suite_worn.push(card);
                    }
                }
                if let Some(pairs) = host_pairs_ref {
                    for p in pairs {
                        suite_worn.push(p.item);
                        let card = crate::add_items_logic::base_card_of(p.item);
                        if card != p.item {
                            suite_worn.push(card);
                        }
                    }
                }
                crate::capture::test_worn(suite_worn);
            }
            let labels = crate::probe_logic::worn_piece_labels(&merged_slots, whose, &|i| app.names_item(i));
            app.set_worn_labels(labels);
            if pairs_changed {
                let mapped_pairs = host_pairs_ref.map(|ps| {
                    ps.iter()
                        .map(|p| cac_core::Piece { item: crate::add_items_logic::base_card_of(p.item), pack: p.pack })
                        .collect()
                });
                app.set_host_worn_pairs(mapped_pairs);
            }
        }
        // an outfit card whose look is the base shows as worn too
        if pairs_changed || last_outfits_ver != outfits_version {
            last_outfits_ver = outfits_version;
            let outfits = host_pairs_ref
                .map(|p| {
                    let ids: Vec<u32> = p.iter().map(|x| x.item).collect();
                    crate::outfits_logic::worn_cached(&ids).0
                })
                .unwrap_or_default();
            presenter.app_mut().set_host_outfits(outfits);
        }
        // a model change in flight: the applied card reads Loading..., Apply waits
        presenter.app_mut().set_model_swap_busy(crate::model_swap::BUSY.load(Relaxed));
        // a swapped-in model that is not a player rig takes none of the player catalog (greyed cards)
        presenter.app_mut().set_foreign_model(crate::model_swap::foreign_catalog());
        let pressed = raw.pointer.click;
        let drawn_before = presenter.drawn;
        let published = presenter.tick(now, dt, &raw);
        if presenter.drawn != drawn_before {
            crate::perf_log::ui_frame(presenter.last_phase_us.0, published);
        }
        if let Some((cw, mat)) = crate::saved_looks::take_ui_books() {
            presenter.app_mut().set_colourways(cw);
            presenter.app_mut().set_mat_overrides(mat);
        }
        while let Some((lead, looks)) = presenter.app_mut().take_saved_dirty() {
            let written = crate::saved_looks::save_lead(lead, &looks);
            presenter.app_mut().saved_written(lead, written);
            crate::characters::mirror_saved(lead, &looks, &impex_cat);
        }
        if let Some(look) = presenter.app_mut().take_spawn() {
            let model = look.model.as_deref().and_then(crate::kero_npc_logic::model_key_of);
            let pairs: Vec<(u32, u32)> = look.outfit.pieces().iter().map(|p| (p.item, p.pack)).collect();
            match model {
                Some(m) => crate::kero_npc::spawn_saved(m, pairs),
                None => presenter.app_mut().show_notice("This look has no person to spawn", cac_ui::app::Tone::Warn),
            }
        }
        if let Some(look) = presenter.app_mut().take_dress_target() {
            let pairs: Vec<(u32, u32)> = look.outfit.pieces().iter().map(|p| (p.item, p.pack)).collect();
            crate::kero_npc::dress_target(pairs);
        }
        // the look the loaded save gave the player, for Full reset (revision-gated so 125 Hz UI does not lock/clone)
        let target_zero = crate::preview_copy::TARGET_MODEL.load(Relaxed) == 0;
        let sl_rev = crate::player_wear::save_look_rev();
        if last_save_target_zero != Some(target_zero) || sl_rev != last_save_look_rev {
            last_save_target_zero = Some(target_zero);
            last_save_look_rev = sl_rev;
            let save_look = if target_zero { crate::player_wear::save_look() } else { None };
            presenter.app_mut().set_save_look(save_look, crate::player_wear::save_look_reads());
        }
        if let Some(look) = presenter.app_mut().take_applied_look() {
            let own = crate::saved_looks::own_for(crate::outfits::edited_model(), &look);
            let (items, vars) = crate::saved_looks::split_look_pieces(&look, &own);
            let lead = presenter.app().edited_body();
            // Full reset's preview: the outfit only, body and the rest change on Wear
            let full = presenter.app().full_reset_pending();
            let bump = !full && crate::saved_looks::apply_live_extras(lead, &look, presenter.app_mut());
            crate::saved_looks::queue_apply_when_ready(lead, None, items, vars, own, false, "saved_look", bump);
        }
        if pressed {
            // every mouse press: where it landed and what it hit (capped by the log's own budget)
            let raw = hooks::pointer_debug();
            crate::preview_copy::note("click", &format!("{}{raw}", presenter.app().hit_debug()).replace(' ', "_"));
        }
        // A / click / Enter keeps it on the copy; a held A or held left-click combines
        let combine = COMBINE_NEXT.load(Relaxed);
        for (item, style) in presenter.app_mut().take_kept_styled() {
            use crate::probe_logic::{push_takeover_cmd, set_takeover_pick_styled, TakeoverCmd};
            // with the wear style chosen for it: the takeover keeps the piece in that style (findings/CS-wear-styles.md)
            set_takeover_pick_styled(item, style.unwrap_or(0));
            last_keep_seq = (crate::probe_logic::TAKEOVER_PICK.load(Relaxed) >> 32) as u32;
            LAST_KEEP_SEQ.store(last_keep_seq, Relaxed);
            push_takeover_cmd(if combine { TakeoverCmd::Combine(item) } else { TakeoverCmd::Keep(item) });
        }
        // the takeover could not wear a kept piece: its WORN badge goes back with a note
        for item in crate::probe_logic::Takeover::take_wear_refused() {
            presenter.app_mut().report_wear_refused(item);
        }
        // Wear on the player: only after the confirm card's Wear (player_wear.rs does it on the script thread)
        let card = presenter.app().wear_confirm_open();
        if card && !wear_card {
            // the card opened: the hovered preview comes off the copy, so the copy wears its base look when Wear reads it.
            // Not a pick that was just kept: its preview is the base already (and a ClearPick would drop its pending keep).
            let pick = crate::probe_logic::unpack_pick(crate::probe_logic::TAKEOVER_PICK.load(Relaxed));
            let clear = pick.filter(|(seq, _)| *seq != last_keep_seq);
            if let Some((seq, _)) = clear {
                crate::probe_logic::push_takeover_cmd(crate::probe_logic::TakeoverCmd::ClearPick(seq));
            }
            crate::probe_live::emit_ext("player_wear_confirm_shown", &[("preview_cleared", clear.is_some().to_string())]);
        }
        let asked = presenter.app_mut().take_wear();
        let full_reset = asked && presenter.app_mut().take_full_reset();
        if full_reset {
            if let Some(pieces) = crate::player_wear::save_look() {
                let lead = presenter.app().edited_body();
                crate::saved_looks::wear_full_reset(lead, &pieces, presenter.app_mut());
            }
        }
        if asked {
            // a character put on the Protagonist Swap way while the menu was open stays (Wear keeps it)
            if let Ok(mut t) = PSWAP_TRIAL.lock() {
                *t = None;
            }
            let stood = match crate::target::status().kind {
                Some(crate::target::Kind::Stand(k)) => Some(k),
                _ => None,
            };
            // someone the lead can wear goes on the lead, unless their outfit was changed here: that is only on the
            // person tried on
            let on_lead = stood.is_some_and(|k| {
                !presenter.app().wear_changes_outfit() && lead_can_wear(k, edited_lead()) && put_person_on_lead(presenter.app_mut(), k, crate::model_swap::playing_other())
            });
            if on_lead {
                match edited_lead() {
                    Some(Gender::Female) => crate::body_shape::wear_save_on(cac_core::LUCIA_KEY),
                    Some(Gender::Male) => crate::body_shape::wear_save_on(cac_core::JASON_KEY),
                    _ => {}
                }
                end_model_preview();
            } else if let Some(k) = stood {
                // a character tried on: Wear makes the player this person, as dressed now; one of the other body is also
                // kept for the next save-load, when Protagonist Swap builds the lead as them on their own body
                log(&format!(
                    "model: {k:#x} becomes the player by a model change (their body {:?}, lead {:?}, outfit changed {}): the lead's weapons and items come along, clothes do not",
                    body_of_key(k),
                    edited_lead(),
                    presenter.app().wear_changes_outfit()
                ));
                crate::player_wear::save_sliders();
                crate::target::ask_play();
                let lead = crate::model_swap::original_lead().or_else(crate::add_items::player_body);
                if let (Some(l @ (Gender::Female | Gender::Male)), Some(them)) = (lead, body_of_key(k)) {
                    if l != them && crate::PROTAG_SWAP_LOADED.load(Relaxed) {
                        crate::model_swap::next_body(Some((l == Gender::Female, k)));
                    }
                }
            } else if presenter.app().wear_changes_outfit() {
                presenter.app_mut().wore_this_session = true;
                crate::probe_logic::push_takeover_cmd(crate::probe_logic::TakeoverCmd::Worn);
                if full_reset {
                    crate::player_wear::request_full_reset();
                } else {
                    crate::player_wear::request();
                }
            } else {
                crate::player_wear::request_saves_only();
            }
        } else if wear_card && !card {
            crate::probe_live::emit_ext("player_wear_cancelled", &[("why", "cancel".into())]);
        }
        wear_card = card;
        for (text, good) in crate::player_wear::take_notes() {
            presenter.app_mut().show_notice(&text, if good { cac_ui::app::Tone::Good } else { cac_ui::app::Tone::Warn });
        }
        // who the menu edits (owner 12-11): the Character screen's selector, swap, Keep / Play as NPC (target.rs)
        target_ops(presenter.app_mut());
        crate::capture::photo_spot_ui(presenter.app_mut());
        COMBINE_NEXT.store(false, Relaxed); // only the commit of this frame combines
        if let Some(off) = presenter.app_mut().take_wear_hover() {
            crate::probe_logic::push_takeover_cmd(crate::probe_logic::TakeoverCmd::PreviewOff(off));
        }
        for item in presenter.app_mut().take_removed() {
            crate::undress::note_removed(item);
            crate::probe_logic::push_takeover_cmd(crate::probe_logic::TakeoverCmd::Remove(item));
        }
        // None / Default cards (Modmee ui2): one base change each on the copy
        for (off, on) in presenter.app_mut().take_kind_changes() {
            crate::probe_logic::push_kind_change(off, on);
        }
        // Looks tab: Export / Import of shared character files (files only; cac_core::impex)
        if let Some((name, look)) = presenter.app_mut().take_export() {
            let female = match presenter.app().edited_body() {
                Gender::Female => Some(true),
                Gender::Male => Some(false),
                Gender::Any => None,
            };
            match crate::characters::export(&name, &look, &impex_cat, female) {
                Ok(file) => presenter.app_mut().show_notice(&format!("Exported to {}/{file}", cac_core::impex::FOLDER), cac_ui::app::Tone::Good),
                Err(why) => {
                    log(&format!("characters: export of '{name}' failed: {why}"));
                    presenter.app_mut().show_notice(&format!("Not exported: {why}"), cac_ui::app::Tone::Warn)
                }
            }
        }
        if presenter.app_mut().take_import() {
            let (looks, notes) = crate::characters::import(&impex_cat);
            let read = looks.len();
            let added = presenter.app_mut().add_shared(looks);
            let text = match (read, notes.first()) {
                (0, Some(n)) => format!("No shared character read ({n})"),
                (0, None) => format!("No shared characters in {}", cac_core::impex::FOLDER),
                _ => format!("{read} shared characters read, {added} new{}", if notes.is_empty() { String::new() } else { format!("; {} files not read (see the log)", notes.len()) }),
            };
            presenter.app_mut().show_notice(&text, if read > 0 { cac_ui::app::Tone::Good } else { cac_ui::app::Tone::Warn });
        }
        if presenter.app_mut().take_bug_report() {
            let (lead, worn) = presenter.app().report_worn();
            let report = crate::bug_report::build_report(lead, &worn);
            let (text, tone) = if crate::platform::set_clipboard_text(&report) {
                log(&format!("bug_report: copied {} bytes to the clipboard", report.len()));
                ("Bug report copied to the clipboard".to_string(), cac_ui::app::Tone::Good)
            } else {
                log("bug_report: no clipboard available; packing zip fallback");
                match crate::bug_report::pack_bug_report() {
                    Ok((_, n)) => (
                        format!("Clipboard unavailable; saved {} ({n} files)", crate::bug_report::REPORT_ZIP_NAME),
                        cac_ui::app::Tone::Good,
                    ),
                    Err(e) => (format!("Could not copy or save bug report ({e})"), cac_ui::app::Tone::Warn),
                }
            };
            presenter.app_mut().show_notice(&text, tone);
        }
        // Looks tab: To wardrobe (the title's own wardrobe slots; wardrobe_save.rs, port of Modmee 0.41.1 wardrobesave.inc)
        {
            let lead = match presenter.app().edited_body() {
                Gender::Any => crate::controls::active_lead_gender(),
                g => g,
            };
            if presenter.app_mut().take_wardrobe_read() {
                crate::wardrobe_save::ask_read(lead);
            }
            if let Some((slot, name, look)) = presenter.app_mut().take_wardrobe_save() {
                let (items, vars) = crate::saved_looks::split_look_pieces(&look, &[]);
                // the wardrobe holds clothes only: the pieces the title copies as the body's own (hair, tattoos, nails) stay out
                let items = crate::wardrobe_save_logic::clothes_only(&items, &|i| {
                    crate::player_wear_logic::is_body(i) || cac_core::outfits::LUCIA_BODY.contains(&i) || crate::appearance_logic::JASON_BODY.contains(&i) || crate::body_split::is_body(i)
                });
                let pairs = crate::wardrobe_save_logic::clean_pairs(&items, &vars, cac_core::outfit::DEFAULT_PACK);
                log(&format!("wardrobe_save: slot {} asked for '{name}', {} pieces", slot + 1, pairs.len()));
                crate::wardrobe_save::ask_save(lead, slot, pairs);
            }
            if let Some(v) = crate::wardrobe_save::take_view() {
                let slots = v.map(|(_, s)| {
                    s.into_iter()
                        .map(|st| match st {
                            crate::wardrobe_save_logic::SlotState::Free => cac_ui::app::WardSlot::Free,
                            crate::wardrobe_save_logic::SlotState::Used(n) => cac_ui::app::WardSlot::Used(n),
                            crate::wardrobe_save_logic::SlotState::Locked => cac_ui::app::WardSlot::Locked,
                        })
                        .collect()
                });
                presenter.app_mut().set_wardrobe_slots(slots);
            }
            if let Some((text, good)) = crate::wardrobe_save::take_outcome() {
                presenter.app_mut().show_notice(&text, if good { cac_ui::app::Tone::Good } else { cac_ui::app::Tone::Warn });
            }
        }
        #[cfg(feature = "testkit")]
        let host_active = host.is_some();
        #[cfg(not(feature = "testkit"))]
        let host_active = false;
        if !host_active {
            model_ops(presenter.app_mut());
        }
        if presenter.app_mut().take_clean_request() {
            crate::preview_copy::CLEAN_REQUESTED.store(true, std::sync::atomic::Ordering::Release);
        }
        // undo / redo / reset (keys, pad, buttons) also step the copy's kept outfits
        for b in presenter.app_mut().take_look_actions() {
            use crate::probe_logic::{push_takeover_cmd, TakeoverCmd};
            match b {
                cac_ui::app::Btn::Undo => push_takeover_cmd(TakeoverCmd::Undo),
                cac_ui::app::Btn::Redo => push_takeover_cmd(TakeoverCmd::Redo),
                cac_ui::app::Btn::Reset => {
                    push_takeover_cmd(TakeoverCmd::Reset);
                    crate::focus_session::revert_unworn();
                    // a character tried and not worn goes too: back to the one of the last Wear (owner 12-16)
                    let tried = presenter.app_mut().drop_model_trial();
                    let pswap_tried = PSWAP_TRIAL.lock().is_ok_and(|t| t.is_some());
                    if tried || pswap_tried {
                        pswap_trial_closed();
                        hover_pick_clear();
                        put_back_character();
                        if !matches!(crate::target::status().kind, Some(crate::target::Kind::Me) | None) {
                            crate::target::ask(crate::target::Kind::Me);
                        }
                        log("model: Reset: back to the character of the last Wear");
                    }
                    // a Wear this session is where Reset goes back to: the player keeps what was worn (owner 12-17)
                }
                cac_ui::app::Btn::Save | cac_ui::app::Btn::Wear | cac_ui::app::Btn::Clean | cac_ui::app::Btn::RandomLook | cac_ui::app::Btn::RandomCharacter => {}
            }
        }
        // the card capture after the menu's own picks and keeps of this tick: they always win
        crate::capture::ui_tick(true, owner_input);
        // the body being edited (another lead, a stand-in), else the player's: its bad pieces are the ones hidden
        let edited_body = match crate::preview_copy::TARGET_MODEL.load(std::sync::atomic::Ordering::Acquire) {
            0 => crate::coll_dress::PLAYER_MODEL.load(std::sync::atomic::Ordering::Relaxed),
            m => m,
        };
        let merge_styles = cac_core::menu_settings::snapshot().0.on(cac_core::menu_settings::MERGE_STYLES);
        let hidden_now = (crate::probe_logic::UNDRAWN_REV.load(std::sync::atomic::Ordering::Relaxed), edited_body, merge_styles);
        if hidden_now != hidden_for {
            hidden_for = hidden_now;
            // only what we chose to hide (owner 12-23), never a piece for failing to show once
            let (mut hide, mut random_skip) = (Vec::new(), Vec::new());
            if !crate::model_swap::foreign_catalog() {
                hide.extend(crate::unwearable::unwearable_on(edited_body));
                random_skip = crate::probe_logic::undrawn_items();
                // one card for styles the game draws identically: the duplicates hide, the first of each stays
                if merge_styles {
                    hide.extend(crate::usability_logic::duplicate_style_ids());
                }
            }
            presenter.app_mut().set_hidden_items(hide);
            presenter.app_mut().set_random_skip(random_skip);
        }
        if now.saturating_sub(last_stats) >= 5000 {
            last_stats = now;
            presenter.app_mut().set_unshown_items(crate::dropped::unshown_items());
            log(&format!("overlay: {} canvases published; input hooks: {}", presenter.published, hooks::stats_line()));
        }
    }
    if presenter.is_open() {
        presenter.close();
        hooks::on_close();
        crate::eye_colour::menu_closed();
        crate::addon_host::panels_menu_closed();
        pswap_trial_closed();
        hover_pick_clear();
    }
    crate::perf_log::observe(false);
    wheel.close(&mut presenter, "shutdown");
}

/// The Character screen's target block: the host's view in, the asks out, the answers as notices.
fn target_ops(app: &mut App) {
    use cac_ui::app::Tone;
    use cac_ui::target_select::{Choice, Current, TargetAsk, TargetView};
    use crate::target::Kind;
    let st = crate::target::status();
    let gender = |m: bool| if m { Gender::Male } else { Gender::Female };
    // the edited lead decides the body the menu lists for, and which lead's own menu state is shown
    if let (Some(Kind::Me | Kind::Partner), Some(m)) = (st.kind, st.lead_male) {
        app.set_edited_lead(gender(m));
    }
    // a lead who plays as another person has neither model
    let edited_male = st.lead_male.or(st.played_male).or_else(|| crate::model_swap::original_lead().map(|g| g == Gender::Male)).unwrap_or(true);
    let current = st.kind.map(|k| match k {
        Kind::Me => Current::Lead { male: edited_male, partner: false },
        Kind::Partner => Current::Lead { male: edited_male, partner: true },
        Kind::Nearest => Current::Nearest,
        Kind::Create(_) => Current::Created,
        Kind::Stand(_) => Current::Standing,
    });
    app.set_target_view(TargetView {
        available: crate::preview_copy::ENABLED.load(Relaxed),
        current,
        played: st.played_male.map(gender),
        npc_model: st.npc_model,
        kept: st.kept,
        playing_npc: st.playing_other,
        busy: st.busy,
        // the other lead edited (Partner): their Protagonist Swap character, not the played lead's look (owner 12-16:
        // Restore on Lucia showed Jason's "Wear ...'s look")
        look: if st.kind == Some(Kind::Partner) { partner_look(edited_male) } else { crate::appearance::menu_state() },
        // Take Off Everything and Stay Undressed: the played lead only
        undress: (st.kind == Some(Kind::Me) && st.played_male.is_some()).then(crate::undress::stay_on),
    });
    for a in app.take_target_asks() {
        log(&format!("target: {a:?} asked"));
        match a {
            TargetAsk::Select(Choice::Me) => {
                crate::probe_logic::cancel_takeover_keeps();
                crate::target::ask(Kind::Me);
            }
            TargetAsk::Select(Choice::Nearest) => {
                crate::probe_logic::cancel_takeover_keeps();
                crate::target::ask(Kind::Nearest);
            }
            TargetAsk::Select(Choice::Create) => {} // only through its confirm (CreateNpc)
            TargetAsk::CreateNpc { key } => {
                crate::probe_logic::cancel_takeover_keeps();
                crate::target::ask(Kind::Create(key));
            }
            TargetAsk::SwapLead => {
                crate::probe_logic::cancel_takeover_keeps();
                crate::target::ask_swap_lead();
            }
            TargetAsk::KeepNpc => crate::target::ask_keep(),
            TargetAsk::TakeOffAll => crate::undress::take_off_everything(),
            TargetAsk::StayUndressed => crate::undress::toggle_stay(),
            TargetAsk::PlayAsNpc => crate::target::ask_play(),
            TargetAsk::SwitchBack if crate::model_swap::ENABLED.load(Relaxed) => crate::model_swap::ask(crate::model_swap::Ask::SwitchBack),
            TargetAsk::SwitchBack => app.show_notice("Model change is off (model_swap).", Tone::Warn),
            TargetAsk::RestoreLook => {
                let partner = st.kind == Some(Kind::Partner);
                if let Some(g) = edited_lead() {
                    crate::dress_gate::clear_lead(usize::from(g == Gender::Male));
                }
                if crate::PROTAG_SWAP_LOADED.load(Relaxed) {
                    match crate::protag_swap_dress(None) {
                        Ok(lead) => {
                            clear_appearance_pick(lead);
                            crate::appearance::story_dropped(lead == "lucia");
                            crate::probe_logic::push_takeover_cmd(crate::probe_logic::TakeoverCmd::Rebase);
                            log(&format!("target: restore look: {lead} back to own look (Protagonist Swap)"));
                        }
                        Err(e) => log(&format!("target: restore look: Protagonist Swap not reset: {e}")),
                    }
                }
                // the last pick belonged to the look just dropped: a later bump (the Eyes tab) must not show it again
                crate::probe_logic::cancel_takeover_keeps();
                // the appearance look is the played lead's: only theirs is restored from here
                if !partner {
                    crate::appearance::request_restore();
                    if !crate::model_swap::playing_other() && crate::player_wear::request_mixed_body_repair() {
                        app.show_notice("Restoring your character's original body and outfit...", Tone::Good);
                    }
                }
            }
            TargetAsk::WearLook => crate::appearance::request_wear(),
            TargetAsk::CopyNpc => crate::kero_npc::ask(crate::kero_npc_logic::Ask::CopyNearest),
            TargetAsk::DressLikeMe => crate::kero_npc::ask(crate::kero_npc_logic::Ask::DressLikeMe),
            TargetAsk::SaveNpc => crate::kero_npc::ask(crate::kero_npc_logic::Ask::SaveNearest),
            TargetAsk::FixCombination => crate::appearance_ops::ask_fix(),
            TargetAsk::RemoveKit => crate::appearance_ops::ask_kit(),
        }
    }
    // Saved NPCs: the person's look becomes a saved look (the menu's own book, written like any saved look)
    for s in crate::kero_npc::take_saved() {
        use cac_core::{Outfit, Piece};
        let mut look = cac_core::Appearance::new();
        look.model = (s.model != 0).then(|| crate::kero_npc_logic::model_text(s.model));
        look.outfit = Outfit::from_pieces(s.pairs.iter().filter(|p| p.0 != 0).map(|p| if p.1 == 0 { Piece::new(p.0) } else { Piece { item: p.0, pack: p.1 } }));
        match app.add_named_look(&format!("NPC: {}", s.name), look, s.lead) {
            Ok(name) => app.show_notice(&format!("Saved as {name}"), Tone::Good),
            Err(e) => app.show_notice(&e, Tone::Warn),
        }
    }
    for (text, good) in crate::appearance::take_notes() {
        app.show_notice(&text, if good { Tone::Good } else { Tone::Warn });
    }
    for (text, good) in crate::target::take_notes() {
        app.show_notice(&text, if good { Tone::Good } else { Tone::Warn });
    }
}

/// The model list's one-click preview (owner 12-13: "preview character models in the Model tab by simply clicking on
/// them once"; nobody knows every character by name and Apply on each is too slow): a clicked character model is made
/// in front of the player through the Create NPC target (`target::ask(Kind::Create)`: loaded, spawned, deleted when
/// another model is clicked or the menu closes unless kept). The target from before the first preview comes back
/// when the list closes, unless the owner picked another target meanwhile. Vehicles are never previewed.
static MODEL_PREVIEW: std::sync::Mutex<Option<(crate::target::Kind, u64)>> = std::sync::Mutex::new(None);

/// A character asked to stand in the player's place (Apply, Random character): the menu waits for it.
/// Protagonist Swap's settings as they were before the menu put a character on the lead (owner 12-16: the player is left
/// alone until Wear): restored when the menu closes without Wear. None: nothing tried this way.
static PSWAP_TRIAL: std::sync::Mutex<Option<crate::pswap::settings::Snapshot>> = std::sync::Mutex::new(None);

/// Set when `pswap_trial_closed` put the settings back; read once by the close-without-Wear model revert.
static PSWAP_TRIAL_PUT_BACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The edited other lead's Protagonist Swap character for Restore Original: shown only while one is on (their own
/// look has nothing to restore).
fn partner_look(male: bool) -> Option<(bool, String)> {
    let c = crate::pswap::settings::character(usize::from(male));
    (crate::PROTAG_SWAP_LOADED.load(Relaxed) && c.key != 0).then(|| (true, c.name.to_string()))
}

/// Back to the model the menu was opened with (a character worn before stays).
fn put_back_character() {
    match OPEN_MODEL.load(std::sync::atomic::Ordering::Relaxed) {
        0 => {
            // the Protagonist Swap settings were already put back as they were at open
            if !PSWAP_TRIAL_PUT_BACK.swap(false, Relaxed) {
                switch_back_look();
            }
            if crate::model_swap::playing_other() {
                crate::model_swap::ask(crate::model_swap::Ask::SwitchBack);
            }
        }
        m => crate::model_swap::ask(crate::model_swap::Ask::Become(m)),
    }
}

/// Keeps Protagonist Swap's settings once, before the menu's first character change on the lead.
fn pswap_trial_begin() {
    let Ok(mut t) = PSWAP_TRIAL.lock() else { return };
    if t.is_none() {
        let mut kept = crate::pswap::settings::snapshot();
        // a character of the other body on a lead's own skeleton (left by the build before the body check, 12-16:
        // Jason wore dj_sj_manager) is not put back: Reset and close give the lead their own look. One on their own
        // body (worn, then a save load) stays.
        for (lead, name, body) in [(0, "lucia", Gender::Female), (1, "jason", Gender::Male)] {
            let c = crate::pswap::settings::character(lead);
            if c.key != 0 && !crate::pswap::settings::body_theirs(lead) && body_of_key(c.key).is_some_and(|b| b != body) {
                log(&format!("model: {name} wore {} of the other body on their own skeleton: not kept", c.id));
                if let Err(e) = kept.as_themself(lead) {
                    log(&format!("model: {name} not reset to themself in the kept settings: {e}"));
                }
            }
        }
        *t = Some(kept);
    }
}

/// The menu closes or opens: a piece still hovered (no hover end came) comes off the copy and is not shown again on
/// the next open (owner 12-17: an outfit card re-previewed at every open); a kept one stays.
fn hover_pick_clear() {
    let pick = crate::probe_logic::TAKEOVER_PICK.load(Relaxed);
    if trial_end_clear(pick, &[LAST_KEEP_SEQ.load(Relaxed)]).is_some() {
        crate::probe_logic::clear_takeover_pick();
    }
}

/// The menu closed: a character tried on the lead and not worn goes, the lead's own setting comes back.
fn pswap_trial_closed() {
    let Some(before) = PSWAP_TRIAL.lock().ok().and_then(|mut t| t.take()) else { return };
    crate::pswap::settings::restore_snapshot(&before);
    // a lead back to themself loses the tried person's look pick too, as Restore original does (owner 12-17: Reset
    // after Random character left Hammerlady's look on Lucia)
    for (lead, tag) in [(0usize, "lucia"), (1, "jason")] {
        if crate::pswap::settings::character(lead).key == 0 {
            crate::appearance::story_dropped(tag == "lucia");
        }
    }
    crate::coll_dress::mark_player_pairs_stale();
    crate::probe_logic::push_takeover_cmd(crate::probe_logic::TakeoverCmd::Rebase);
    PSWAP_TRIAL_PUT_BACK.store(true, Relaxed);
    log("model: not worn: the character tried on the lead goes (Protagonist Swap settings put back)");
}

/// A person's name in the people list.
pub(crate) fn person_name(key: u64) -> Option<String> {
    PEOPLE.get().and_then(|l| l.get(key)).map(|p| p.label.clone())
}

/// A person's body: the people list, Protagonist Swap's roster, then the model's own name.
pub(crate) fn body_of_key(key: u64) -> Option<Gender> {
    if let Some(f) = PEOPLE.get().and_then(|l| l.get(key)).and_then(|p| p.female) {
        return Some(if f { Gender::Female } else { Gender::Male });
    }
    match crate::pswap::roster::ALL.iter().find(|c| c.2 == key).map(|c| c.3) {
        Some(b'f') => Some(Gender::Female),
        Some(b'm') => Some(Gender::Male),
        _ => MODEL_BODIES.get().and_then(|b| b.get(&key)).copied(),
    }
}

/// The lead can wear the person of `key` the Protagonist Swap way: same body, and a look of their own. The lead stays
/// the lead, so their weapons, their items and the player's clothes keep working; a model change has none of them.
fn lead_can_wear(key: u64, lead_body: Option<Gender>) -> bool {
    crate::PROTAG_SWAP_LOADED.load(std::sync::atomic::Ordering::Relaxed)
        && matches!(lead_body, Some(Gender::Female | Gender::Male))
        && body_of_key(key) == lead_body
        && crate::guard::guarded(|| crate::pswap::wears::looks_of(key)).ok().flatten().is_some_and(|l| l.2 > 0)
}

/// Puts the person of `key` on the edited lead (`lead_can_wear`). `goes_back`: the person played now comes off for it.
fn put_person_on_lead(app: &mut App, key: u64, goes_back: bool) -> bool {
    use cac_ui::app::Tone;
    let hex = format!("{key:#018x}");
    let id = crate::STORY_CAST.get().and_then(|c| c.id_of(key).map(str::to_string)).unwrap_or_else(|| hex.clone());
    let name = PEOPLE.get().and_then(|l| l.get(key)).map(|p| p.label.clone()).or_else(|| app.model_browser().entry(key).map(|e| e.name.clone())).unwrap_or(hex);
    match crate::protag_swap_dress(Some(&id)) {
        Ok(l) => {
            crate::appearance::story_picked(l == "lucia", key, &name);
            log(&format!("model: {key:#x} ({name}): {l} wears their look (Protagonist Swap, person)"));
            if goes_back {
                crate::model_swap::ask(crate::model_swap::Ask::SwitchBack);
            }
            keep_lead_target();
            // nothing for the swap to dress: said at once instead of a wait for a dress that never comes
            if crate::pswap::wears::dress_pending() {
                app.show_notice(&format!("Loading {name}..."), Tone::Good);
            } else {
                app.show_notice("Nothing changed: already wearing this.", Tone::Good);
            }
            true
        }
        Err(e) => {
            log(&format!("model: {key:#x} ({name}): not dressed: {e}"));
            app.show_notice(&format!("Could not wear this character: {e}"), Tone::Bad);
            false
        }
    }
}

/// The keys a random character is picked from: people and story characters of the lead's body.
fn same_body_keys(lead: Gender) -> Vec<u64> {
    let mut keys: Vec<u64> = PEOPLE.get().map(|l| l.iter().map(|p| p.key).collect()).unwrap_or_default();
    keys.extend(crate::pswap::roster::ALL.iter().map(|c| c.2));
    keys.retain(|k| body_of_key(*k) == Some(lead));
    keys.sort_unstable();
    keys.dedup();
    keys
}
static STAND_ASKED: std::sync::Mutex<Option<u64>> = std::sync::Mutex::new(None);

fn model_preview(app: &mut App, select: Option<u64>) {
    use crate::target::Kind;
    let Ok(mut pv) = MODEL_PREVIEW.lock() else { return };
    if let Some(key) = select {
        let is_ped = app.model_browser().entry(key).is_some_and(|e| e.class() != cac_core::model_facts::ModelClass::Vehicle);
        if !is_ped {
            return;
        }
        // a refused preview drops the target to Me (target::refuse): still the same preview session, keep its prior;
        // only a target the owner picked meanwhile (Nearest, Partner) starts a new one
        let prior = match (*pv, crate::target::wanted()) {
            (Some((prior, _)), Kind::Create(_) | Kind::Stand(_) | Kind::Me) => prior,
            // a Create target is a made person: the restore would make a second one, so the session goes back to Me
            (_, Kind::Create(_)) => Kind::Me,
            (_, w) => w,
        };
        // If the selected model is the played lead, switch preview target to Me (spawning a
        // standalone Create ped of the played lead has worn=0 and renders invisible).
        let is_own_lead = match crate::add_items::player_body() {
            Some(cac_core::Gender::Female) => key == 0x6b13_b6b4_3f95_9856,
            Some(cac_core::Gender::Male) => key == 0xfbf1_dae4_1545_b75d,
            _ => false,
        };
        if is_own_lead {
            log(&format!("model: preview {key:#x} is own lead (target Me)"));
            crate::target::ask(Kind::Me);
            *pv = Some((prior, key));
            return;
        }
        log(&format!("model: preview {key:#x} (back to {} on close)", prior.tag()));
        crate::target::ask(Kind::Stand(key));
        *pv = Some((prior, key));
        return;
    }
    if let Some((prior, shown)) = *pv {
        if !app.model_browser_open() {
            let cur = crate::target::wanted();
            if preview_target_matches(cur, prior, shown) {
                log(&format!("model: preview {shown:#x} closed, target back to {}", prior.tag()));
                crate::target::ask(prior);
            }
            *pv = None;
        }
    }
}

fn preview_target_matches(wanted: crate::target::Kind, prior: crate::target::Kind, shown: u64) -> bool {
    wanted == crate::target::Kind::Stand(shown)
        || (wanted == crate::target::Kind::Me && prior == crate::target::Kind::Partner && (shown == cac_core::LUCIA_KEY || shown == cac_core::JASON_KEY))
}

fn preview_return_target(prior: crate::target::Kind) -> crate::target::Kind {
    if prior == crate::target::Kind::Partner {
        crate::target::Kind::Partner
    } else {
        crate::target::Kind::Me
    }
}

/// Ends a model preview at once (Apply, Switch back, menu closed): the preview person goes, returning to Partner
/// when the preview was opened while editing the other lead, else Me.
fn end_model_preview() {
    let Ok(mut pv) = MODEL_PREVIEW.lock() else { return };
    if let Some((prior, shown)) = pv.take() {
        if preview_target_matches(crate::target::wanted(), prior, shown) {
            let back = preview_return_target(prior);
            log(&format!("model: preview {shown:#x} ended (target back to {})", back.tag()));
            crate::target::ask(back);
        }
    }
}

/// Clears the played lead's story pick (`appearance::clear_pick` owns the file and the live config).
fn clear_appearance_pick(lead_tag: &str) {
    crate::appearance::clear_pick(lead_tag);
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ApplyRoute {
    WearStory(String),
    RestoreOwnLead,
    EntitySwap(u64),
}

/// Pure routing for Model tab Apply: applying the played lead's own model key restores their own look (avoiding
/// `"Already this model."`), story cast entries dress via story look swap, and everything else uses EntitySwap.
fn apply_route(
    key: u64,
    player_body: Option<Gender>,
    cast_id: Option<String>,
    pswap_loaded: bool,
    playing_other: bool,
) -> ApplyRoute {
    let is_own_lead = matches!(
        (player_body, key),
        (Some(Gender::Female), cac_core::LUCIA_KEY) | (Some(Gender::Male), cac_core::JASON_KEY)
    );
    if is_own_lead && (pswap_loaded || playing_other) {
        return ApplyRoute::RestoreOwnLead;
    }
    if let Some(id) = cast_id {
        return ApplyRoute::WearStory(id);
    }
    if is_own_lead {
        return ApplyRoute::RestoreOwnLead;
    }
    ApplyRoute::EntitySwap(key)
}

/// The model list's Apply and Switch back (no studio bridge): a model change through `model_swap` (`model_swap = on`),
/// else answered with a plain refusal so the buttons are usable again. Answers come back on later ticks.
/// Switch back's look half: the lead's own look again (a story character is worn as a look, the model stays).
fn switch_back_look() {
    if let Some(g) = edited_lead() {
        crate::dress_gate::clear_lead(usize::from(g == Gender::Male));
    }
    if crate::PROTAG_SWAP_LOADED.load(Relaxed) {
        match crate::protag_swap_dress(None) {
            Ok(lead) => {
                clear_appearance_pick(lead);
                crate::coll_dress::mark_player_pairs_stale();
                crate::probe_logic::push_takeover_cmd(crate::probe_logic::TakeoverCmd::Rebase);
            }
            Err(e) => log(&format!("model: switch back: Protagonist Swap not reset: {e}")),
        }
    } else {
        crate::appearance::request_restore();
    }
}

fn model_ops(app: &mut App) {
    use cac_ui::app::Tone;
    use cac_ui::model_browser::{BrowserAction, PendingOp};
    use cac_core::models::Mechanism;
    let on = crate::model_swap::ENABLED.load(Relaxed);
    model_preview(app, None);
    static MECH_SET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if on && !MECH_SET.swap(true, Relaxed) {
        app.set_model_mechanism(Mechanism::EntitySwap); // Apply = "Become this model" by default
    }
    for a in app.take_browser_actions() {
        // Apply / Switch back while a preview is shown: the preview person goes first (owner picks a model to become;
        // restoring the old target afterwards could refuse a Partner target while playing another model)
        if matches!(a, BrowserAction::Apply { .. } | BrowserAction::SwitchBack) {
            end_model_preview();
        }
        // a story character is worn the Protagonist Swap way (the lead keeps its model); only NPCs change model
        let cast_id = |key: u64| crate::STORY_CAST.get().and_then(|c| c.id_of(key).map(str::to_string));
        if let BrowserAction::Apply { key, .. } = a {
            let pswap = crate::PROTAG_SWAP_LOADED.load(Relaxed);
            // While playing another model/NPC, `PLAYER_BODY` reflects the NPC's gender; consult `original_lead` first (P1-1).
            let lead_body = edited_lead();
            // Match Body (Kerosene wearlook.cpp, MIT): a woman's look goes on Lucia, a man's on Jason
            let lead_body = if pswap {
                lead_body
            } else {
                let female = body_of_key(key).and_then(|g| match g {
                    Gender::Female => Some(true),
                    Gender::Male => Some(false),
                    Gender::Any => None,
                });
                lead_body.map(|g| crate::kero_npc_logic::lead_for(g, female, cac_core::menu_settings::snapshot().0.on(cac_core::menu_settings::MATCH_BODY)))
            };
            // a look for the other lead leaves the person the player plays as alone
            let playing_other = crate::target_logic::goes_back_for(lead_body, crate::model_swap::original_lead(), crate::model_swap::playing_other());
            // a person of the lead's own body with looks of its own is put on the lead the Protagonist Swap way (owner
            // 12-16: no spawn, the rig stays, cutscenes keep the look); anyone else is tried on in the player's place
            let same_body = lead_body.is_some() && body_of_key(key) == lead_body;
            if cast_id(key).is_none() && lead_can_wear(key, lead_body) {
                pswap_trial_begin();
                put_person_on_lead(app, key, playing_other);
                app.set_action_result(PendingOp::Apply);
                continue;
            }
            match apply_route(key, lead_body, cast_id(key), pswap, playing_other) {
                ApplyRoute::WearStory(id) if on && !same_body => {
                    // tried on in the player's place like anyone else (owner 12-16: leave the player alone until Wear; a
                    // story pick dressed the real lead while the last person tried on still stood, invisible)
                    log(&format!("model: try on story cast {id} ({key:#x}) asked"));
                    crate::target::ask(crate::target::Kind::Stand(key));
                    if let Ok(mut p) = STAND_ASKED.lock() {
                        *p = Some(key);
                    }
                    continue;
                }
                ApplyRoute::WearStory(id) => {
                    // our own look swap (owner 12-12: Protagonist Swap dropped; the real lead and the preview copy alike),
                    // Protagonist Swap only while it is still loaded
                    let dressed = if pswap {
                        pswap_trial_begin();
                        keep_lead_target();
                        crate::protag_swap_dress(Some(&id)).map(|l| {
                            crate::appearance::story_picked(l == "lucia", key, &id);
                            (l, "Protagonist Swap")
                        })
                    } else {
                        match lead_body {
                            Some(cac_core::Gender::Female) => crate::appearance::wear_story(true, key, &id).map(|l| (l, "own look swap")),
                            Some(cac_core::Gender::Male) => crate::appearance::wear_story(false, key, &id).map(|l| (l, "own look swap")),
                            _ => Err("the played lead is not known yet".into()),
                        }
                    };
                    match dressed {
                        Ok((lead, how)) => {
                            log(&format!("model: {key:#x} is story cast {id}: {lead} wears their look ({how})"));
                            if playing_other {
                                crate::model_swap::ask(crate::model_swap::Ask::SwitchBack);
                            }
                            if how == "Protagonist Swap" && !crate::pswap::wears::dress_pending() {
                                app.show_notice("Nothing changed: already wearing this.", Tone::Good);
                            } else {
                                app.show_notice(&format!("Loading {id}... (streaming look)"), Tone::Good);
                            }
                        }
                        Err(e) => {
                            log(&format!("model: {key:#x} story cast {id}: not dressed: {e}"));
                            app.show_notice(&format!("Could not wear this character: {e}"), Tone::Bad);
                        }
                    }
                    app.set_action_result(PendingOp::Apply);
                    continue;
                }
                ApplyRoute::RestoreOwnLead => {
                    if pswap {
                        match crate::protag_swap_dress(None) {
                            Ok(lead) => {
                                clear_appearance_pick(lead);
                                crate::coll_dress::mark_player_pairs_stale();
                                crate::probe_logic::push_takeover_cmd(crate::probe_logic::TakeoverCmd::Rebase);
                                if playing_other {
                                    crate::model_swap::ask(crate::model_swap::Ask::SwitchBack);
                                }
                                log(&format!("model: {key:#x} is own lead ({lead}): back to own look (Protagonist Swap)"));
                                app.show_notice("Back to your own look...", Tone::Good);
                            }
                            Err(e) => {
                                log(&format!("model: {key:#x} own lead restore failed: {e}"));
                                app.show_notice(&format!("Could not restore your own look: {e}"), Tone::Bad);
                            }
                        }
                    } else {
                        crate::appearance::request_restore();
                        if playing_other {
                            crate::model_swap::ask(crate::model_swap::Ask::SwitchBack);
                        }
                        app.show_notice("Back to your own look...", Tone::Good);
                    }
                    app.set_action_result(PendingOp::Apply);
                    continue;
                }
                ApplyRoute::EntitySwap(_) => {}
            }
        }
        if let BrowserAction::SwitchBack = a {
            switch_back_look();
        }
        match a {
            BrowserAction::Select(key) => {
                if crate::PROTAG_SWAP_LOADED.load(Relaxed) && cast_id(key).is_some() {
                    let lead_idx = usize::from(edited_lead() == Some(cac_core::Gender::Male));
                    crate::pswap::wears::prefetch_story(lead_idx, key);
                }
                model_preview(app, Some(key));
            }
            BrowserAction::Apply { key, mechanism: Mechanism::EntitySwap, .. } if on => {
                // tried on in the player's place; the player becomes it only on Wear (owner 12-16)
                log(&format!("model: try on {key:#x} asked"));
                crate::target::ask(crate::target::Kind::Stand(key));
                if let Ok(mut p) = STAND_ASKED.lock() {
                    *p = Some(key);
                }
            }
            BrowserAction::SwitchBack
                if on && crate::model_swap::playing_other() && !crate::target_logic::goes_back_for(edited_lead(), crate::model_swap::original_lead(), true) =>
            {
                log("model: switch back asked for the other lead: only their look");
                app.show_notice("Back to their own look...", Tone::Good);
                app.set_action_result(PendingOp::SwitchBack);
            }
            BrowserAction::SwitchBack if !crate::model_swap::playing_other() && crate::player_wear::request_mixed_body_repair() => {
                log("model: switch back repaired mixed-body save via full reset");
                app.show_notice("Restoring your character's original body and outfit...", Tone::Good);
                app.set_action_result(PendingOp::SwitchBack);
            }
            BrowserAction::SwitchBack if on => {
                log("model: switch back asked");
                crate::model_swap::ask(crate::model_swap::Ask::SwitchBack);
                app.show_notice("Switching back...", Tone::Active);
            }
            BrowserAction::Apply { key, .. } => {
                log(&format!("model: Apply {key:#x} not available"));
                app.show_notice(if on { "Only \"Become this model\" is available so far." } else { "Model change is off (model_swap)." }, Tone::Warn);
                app.set_action_result(PendingOp::Apply);
            }
            BrowserAction::SwitchBack => {
                app.show_notice("Model change is off (model_swap).", Tone::Warn);
                app.set_action_result(PendingOp::SwitchBack);
            }
            _ => {}
        }
    }
    // a character tried on answers the menu once it stands dressed in the player's place, or was refused
    if let Ok(mut p) = STAND_ASKED.lock() {
        if let Some(key) = *p {
            let st = crate::target::status();
            let stands = st.kind == Some(crate::target::Kind::Stand(key)) && !st.busy;
            if stands || crate::target::wanted() != crate::target::Kind::Stand(key) {
                *p = None;
                app.set_action_result(PendingOp::Apply);
            }
        }
    }
    for (back, ok, msg) in crate::model_swap::take_answers() {
        log(&format!("model: {} {}: {msg}", if back { "switch back" } else { "become" }, if ok { "done" } else { "failed" }));
        app.show_notice(&msg, if ok { Tone::Good } else { Tone::Bad });
        app.set_action_result(if back { PendingOp::SwitchBack } else { PendingOp::Apply });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_route_restores_own_lead_instead_of_entity_swap() {
        assert_eq!(
            apply_route(cac_core::LUCIA_KEY, Some(Gender::Female), None, true, false),
            ApplyRoute::RestoreOwnLead
        );
        assert_eq!(
            apply_route(cac_core::JASON_KEY, Some(Gender::Male), None, true, false),
            ApplyRoute::RestoreOwnLead
        );
        assert_eq!(
            apply_route(cac_core::LUCIA_KEY, Some(Gender::Female), Some("lucia".into()), true, false),
            ApplyRoute::RestoreOwnLead
        );
        assert_eq!(
            apply_route(cac_core::LUCIA_KEY, Some(Gender::Female), None, false, true),
            ApplyRoute::RestoreOwnLead
        );
    }

    #[test]
    fn a_character_the_people_list_misses_has_the_body_its_name_tells() {
        assert_eq!(body_of_name("a_f_y_aa_sugarbaby_casual_mixed_mid_00", ""), Some(Gender::Female));
        assert_eq!(body_of_name("m_clb_meet_f_00", "Mission: Clb Meet (F)"), Some(Gender::Female), "a mission's m_ is no man");
        assert_eq!(body_of_name("s_m_x_aa_shopkeeperclothingstorefashion_00", ""), Some(Gender::Male));
        assert_eq!(body_of_name("", "Service Worker (M) #0087"), Some(Gender::Male));
        assert_eq!(body_of_name("cs_janet", "Janet"), None);
    }

    #[test]
    fn apply_route_dresses_story_cast_and_swaps_npcs() {
        assert_eq!(
            apply_route(cac_core::VICKI_KEY, Some(Gender::Female), Some("vicki".into()), true, false),
            ApplyRoute::WearStory("vicki".into())
        );
        // Other lead with a story-cast id wears their story look, not RestoreOwnLead.
        assert_eq!(
            apply_route(cac_core::JASON_KEY, Some(Gender::Female), Some("jason".into()), true, false),
            ApplyRoute::WearStory("jason".into())
        );
        // Generic NPC falls through to EntitySwap.
        assert_eq!(
            apply_route(0x1234_5678_9abc_def0, Some(Gender::Female), None, true, false),
            ApplyRoute::EntitySwap(0x1234_5678_9abc_def0)
        );
        // Unknown player body does not misroute a lead key to RestoreOwnLead.
        assert_eq!(
            apply_route(cac_core::LUCIA_KEY, None, None, true, false),
            ApplyRoute::EntitySwap(cac_core::LUCIA_KEY)
        );
    }

    #[test]
    fn apply_route_uses_original_lead_while_playing_other_model() {
        // Lucia swapped into a male NPC (so PLAYER_BODY became Male), but original_lead is Female:
        let effective = Some(Gender::Female).or(Some(Gender::Male));
        assert_eq!(
            apply_route(cac_core::LUCIA_KEY, effective, Some("lucia".into()), false, true),
            ApplyRoute::RestoreOwnLead
        );
        // Picking Jason while Lucia is original_lead wears Jason's story look (not RestoreOwnLead).
        assert_eq!(
            apply_route(cac_core::JASON_KEY, effective, Some("jason".into()), false, true),
            ApplyRoute::WearStory("jason".into())
        );
    }

    #[test]
    fn partner_edit_survives_model_preview_and_apply() {
        use crate::target::Kind;
        let cal = 0x78b2_6fde_4636_0cd8u64;
        // Playing as Lucia, opened Edit Jason (Partner), then previewed Cal (status is Stand(cal)):
        assert_eq!(preview_return_target(Kind::Partner), Kind::Partner);
        assert_eq!(preview_return_target(Kind::Me), Kind::Me);
        assert_eq!(preview_return_target(Kind::Nearest), Kind::Me);
        // While previewing Cal from Partner: edited_lead stays Jason (Male).
        assert_eq!(
            edited_lead_of(Some(Kind::Stand(cal)), None, Kind::Stand(cal), Some(Kind::Partner), Some(Gender::Female)),
            Some(Gender::Male)
        );
        // Right after end_model_preview() asks Kind::Partner while status is still Stand(cal): edited_lead stays Jason.
        assert_eq!(
            edited_lead_of(Some(Kind::Stand(cal)), None, Kind::Partner, None, Some(Gender::Female)),
            Some(Gender::Male)
        );
        // Playing as Jason, editing Lucia (Partner) and previewing Vicki: edited_lead stays Lucia (Female).
        assert_eq!(
            edited_lead_of(Some(Kind::Stand(cac_core::VICKI_KEY)), None, Kind::Partner, None, Some(Gender::Male)),
            Some(Gender::Female)
        );
        // Previewing the played lead (Lucia) while editing Partner sets target=Me temporarily; closing must still return to Partner.
        assert!(preview_target_matches(Kind::Me, Kind::Partner, cac_core::LUCIA_KEY));
        assert!(preview_target_matches(Kind::Stand(cal), Kind::Partner, cal));
        assert!(!preview_target_matches(Kind::Nearest, Kind::Partner, cal));
    }
}
