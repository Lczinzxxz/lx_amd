//! Garment Studio, the pure part shared by the Linux .so and the Windows DLL: the `garment_studio` config key
//! (default on) and the background job that fits and builds a garment from `villain-wear-garments/` without ever
//! touching the game thread. Everything heavy is `cac_garment` (host-tested, game-free); this file is the thread,
//! the state the UI polls, and the plan from a picked file. A finished kit is registered with the title by
//! `fur_copies` (`kit_models`: the kit's `copies.tsv` rows are in the fur-copies format) the next time the title starts.

use cac_garment::garment::Kind;
use cac_garment::store;
use cac_garment::util::Job;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// On unless `garment_studio = off`; implies nothing else.
pub fn enabled(cfg: &str) -> bool {
    crate::startup::swap_flag(cfg, &["garment_studio"])
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    Running(String),
    /// The kit folder written (its name) and the notes of the fit.
    Done { name: String, notes: Vec<String> },
    Failed(String),
}

#[derive(Clone)]
pub struct Studio {
    root: PathBuf,
    state: Arc<Mutex<State>>,
    cancel: Arc<AtomicBool>,
}

impl Studio {
    pub fn new(root: &Path) -> Studio {
        Studio { root: root.to_path_buf(), state: Arc::new(Mutex::new(State::Idle)), cancel: Arc::new(AtomicBool::new(false)) }
    }
    /// A finished or failed job is forgotten (the page shows something else now); a running one is left.
    pub fn forget(&self) {
        if !self.busy() {
            Studio::set(&self.state, State::Idle);
        }
    }

    pub fn state(&self) -> State {
        self.state.lock().map(|s| s.clone()).unwrap_or(State::Failed("internal: state".into()))
    }
    pub fn busy(&self) -> bool {
        matches!(self.state(), State::Running(_))
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    fn set(state: &Mutex<State>, s: State) {
        if let Ok(mut g) = state.lock() {
            *g = s;
        }
    }

    /// Fit `source` (a file in `villain-wear-garments/sources/`) to the lead of `sex` (1 Jason, 2 Lucia) as `kind`, all
    /// its meshes, and build the kit, on a background thread. Returns false when a job is already running.
    pub fn start(&self, source: PathBuf, sex: i32, kind: Kind) -> bool {
        {
            let Ok(mut g) = self.state.lock() else { return false };
            if matches!(*g, State::Running(_)) {
                return false;
            }
            *g = State::Running("starting".into());
        }
        self.cancel.store(false, Ordering::Relaxed);
        let (root, state, cancel) = (self.root.clone(), self.state.clone(), self.cancel.clone());
        let spawned = std::thread::Builder::new().name("garment-studio".into()).spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&root, &source, sex, kind, &state, &cancel)));
            Studio::set(&state, match r {
                Ok(Ok((name, notes))) => State::Done { name, notes },
                Ok(Err(e)) => State::Failed(e),
                Err(_) => State::Failed("the garment could not be made".into()),
            });
        });
        if spawned.is_err() {
            Studio::set(&self.state, State::Failed("the garment could not be started".into()));
            return false;
        }
        true
    }
}

fn run(root: &Path, source: &Path, sex: i32, kind: Kind, state: &Mutex<State>, cancel: &Arc<AtomicBool>) -> Result<(String, Vec<String>), String> {
    let step = |t: &str| Studio::set(state, State::Running(t.into()));
    let job = Job { cancel: Some(cancel.clone()) };
    let missing = store::missing_reference(root, sex);
    if !missing.is_empty() {
        return Err(format!("the title's own files are missing from {}/{}: {}", store::DIR, store::REFERENCE, missing.join(", ")));
    }
    step("reading the file");
    let (sha, size) = cac_garment::pipeline::file_sha256(source).map_err(|e| e.0)?;
    let src = cac_garment::source::read(source, &job).map_err(|e| e.0)?;
    if src.parts.is_empty() {
        return Err("there is no mesh in the file".into());
    }
    step("reading the body");
    let body = store::read_real_body(root, sex).ok_or("the body files could not be read")?;
    step("checking the file");
    let findings = cac_garment::check::check(&src, &body);
    if let Some(t) = cac_garment::check::first_fatal(&findings) {
        return Err(t.to_string());
    }
    let carrier = store::read_carrier(root).map_err(|e| e.0)?;
    let plan = cac_garment::plan::Plan {
        source: source.to_string_lossy().into(),
        source_sha256: sha,
        source_size: size,
        sex,
        kind,
        parts: (0..src.parts.len()).collect(),
        label: source.file_stem().and_then(|s| s.to_str()).unwrap_or("Garment").to_string(),
        ..Default::default()
    };
    let name = store::kit_dir_name(&plan.shape_key());
    if store::list(root).contains(&name) {
        return Ok((name, vec!["already made".into()]));
    }
    if root.join(store::DIR).join(&name).exists() {
        return Err("this garment is marked for removal; restart the title before making it again".into());
    }
    step("fitting to the body");
    let out = cac_garment::pipeline::fit_source(&plan, &src, &body, &job).map_err(|e| e.0)?;
    step("building the files");
    let kit = cac_garment::kit::build(&out.f, &carrier, &body.palette, &name, &plan.label, &job).map_err(|e| e.0)?;
    let d = cac_garment::garment::donor_of(kind);
    let base = format!("{}_{}_{}", d.host, cac_garment::garment::sex_tag(sex), d.suffix[usize::from(sex == 2)]);
    let parts: Vec<&str> = if d.parts == 4 { vec!["c_full", "c_alt_00", "o_full", "o_alt_00"] } else { vec!["full"] };
    store::write_kit(root, &kit, &base, &parts).map_err(|e| e.0)?;
    let mut notes = cac_garment::check::warnings(&findings);
    notes.extend(out.notes);
    notes.extend(kit.notes);
    Ok((name, notes))
}

/// The job a page request asks for: the source file in `villain-wear-garments/sources/`, the body (1 Jason, 2 Lucia)
/// and the kind of garment. Refuses a file name that leaves the folder.
pub fn job_of(root: &Path, r: &cac_core::garment_studio::Request) -> Result<(PathBuf, i32, Kind), String> {
    let plain = !r.source.is_empty() && !r.source.contains(['/', '\\']) && r.source != ".." && r.source != ".";
    if !plain {
        return Err("the file name is not valid".into());
    }
    let kind = Kind::from_key(r.kind).ok_or("this kind of item cannot be made")?;
    if r.sex != 1 && r.sex != 2 {
        return Err("the body is not known".into());
    }
    Ok((root.join(store::DIR).join(store::SOURCES).join(&r.source), r.sex, kind))
}

/// The page's view of a job state.
pub fn status_of(s: &State) -> cac_core::garment_studio::Status {
    use cac_core::garment_studio::Status;
    match s {
        State::Idle => Status::Idle,
        State::Running(t) => Status::Running(t.clone()),
        State::Done { name, notes } => Status::Done { name: name.clone(), notes: notes.clone() },
        State::Failed(e) => Status::Failed(e.clone()),
    }
}

/// One step between the page and the job: a request the page left starts the job; otherwise the job's state is what the
/// page shows. The page's `Running("starting")` stays until the job reports (never overwritten by an older result).
pub fn sync(shared: &mut cac_core::garment_studio::Shared, studio: &Studio, root: &Path) {
    use cac_core::garment_studio::Status;
    if let Some(r) = shared.request.take() {
        match job_of(root, &r) {
            Ok((file, sex, kind)) => {
                if !studio.start(file, sex, kind) {
                    shared.status = Status::Failed("a garment is already being made".into());
                    return;
                }
            }
            Err(e) => {
                shared.status = Status::Failed(e);
                return;
            }
        }
    }
    if let Some(kit) = shared.remove.take() {
        if studio.busy() {
            shared.status = Status::Failed("a garment is being made; wait for it to finish".into());
        } else {
            match remove_kit(root, &kit) {
                Ok(()) => {
                    studio.forget();
                    shared.status = Status::Removed(shared.made.iter().find(|m| m.kit == kit).map_or(kit.clone(), |m| m.label.clone()));
                    shared.made = made_list(root);
                }
                Err(e) => shared.status = Status::Failed(e),
            }
        }
        return;
    }
    if studio.state() != State::Idle || matches!(shared.status, Status::Running(_)) {
        shared.status = status_of(&studio.state());
    }
}

/// Removes the garment folder `kit`: only a folder `store::list` names (never `sources`, `reference` or anything else
/// beside it), and never a name that leaves the garments folder. A kit whose files the title registered this session
/// (`in_use`) is not deleted under it: it is marked and deleted at the next start, before anything is registered
/// (`store::apply_pending_deletes`). Either way its id is retired, so no later kit takes an id a saved look may name.
pub fn remove_kit(root: &Path, kit: &str) -> Result<(), String> {
    let plain = !kit.is_empty() && !kit.starts_with('.') && !kit.contains(['/', '\\']);
    if !plain || !store::list(root).iter().any(|k| k == kit) {
        return Err("that garment is not there".into());
    }
    let dir = root.join(store::DIR).join(kit);
    let text = std::fs::read_to_string(dir.join("additem.txt")).unwrap_or_default();
    if in_use(kit, &text) {
        return store::mark_pending_delete(root, kit).map_err(|e| e.0);
    }
    if let Some(id) = store::id_in(&text) {
        store::retire_id(root, id).map_err(|e| e.0)?;
    }
    std::fs::remove_dir_all(dir).map_err(|_| "the garment folder could not be removed".to_string())
}

/// Whether the title has the kit's files registered or its item made this session: `LIVE_GARMENT` names the kit, or a
/// drawable of its `additem.txt` is one `fur_copies` registered.
fn in_use(kit: &str, additem: &str) -> bool {
    let live = crate::add_items_logic::LIVE_GARMENT.read().is_ok_and(|l| l.iter().any(|g| g.kit == kit));
    live || kit_registered(additem, &crate::fur_copies::kit_pairs())
}

/// Whether any drawable the kit's additem.txt swaps in is among the registered copies `(donor, copy)`. Pure.
pub fn kit_registered(additem: &str, registered: &[(u64, u64)]) -> bool {
    match crate::add_items_logic::parse_additem("kit", additem) {
        Ok(spec) => spec.maps.iter().any(|(_, new)| registered.iter().any(|(_, copy)| copy == new)),
        Err(_) => false,
    }
}

/// Start-up, before the kits are registered: deletes the kits `remove_kit` left marked.
pub fn apply_pending_deletes(garments: &Path) {
    if let Some(root) = garments.parent() {
        let gone = store::apply_pending_deletes(root);
        if !gone.is_empty() {
            crate::log(&format!("garment kits removed at start: {}", gone.join(", ")));
        }
    }
}

/// The kits on disk as the page lists them: the folders `store::list` names (no half-written `.tmp`) and their label.
/// The id and `live` come only from the item the title made this session (`LIVE_GARMENT`, numbered once at start-up):
/// a kit made or removed since would renumber a fresh plan, and Wear would then name another kit's item.
pub fn made_list(root: &Path) -> Vec<cac_core::garment_studio::Made> {
    let kits = read_kits(root);
    let (plan, _) = crate::add_items_logic::plan_garments(&kits, &store::retired_ids(root));
    let live = crate::add_items_logic::LIVE_GARMENT.read().map(|l| l.clone()).unwrap_or_default();
    kits.iter()
        .map(|(kit, text)| {
            let label = plan.iter().find(|p| p.spec.kit == *kit).map_or_else(|| kit.clone(), |p| p.spec.label.clone());
            let id = live.iter().find(|l| l.kit == *kit).map(|l| l.id).filter(|_| !text.is_empty());
            cac_core::garment_studio::Made { kit: kit.clone(), label, id, live: id.is_some() }
        })
        .collect()
}

/// (folder name, additem.txt text) of every kit; a text that cannot be read is empty (the kit is listed, not usable).
fn read_kits(root: &Path) -> Vec<(String, String)> {
    store::list(root)
        .into_iter()
        .filter(|k| !k.starts_with('.'))
        .map(|k| {
            let text = std::fs::read(root.join(store::DIR).join(&k).join("additem.txt")).ok().filter(|b| b.len() <= 64 * 1024).and_then(|b| String::from_utf8(b).ok()).unwrap_or_default();
            (k, text)
        })
        .collect()
}

/// The wardrobe items of the kits on disk, numbered by `plan_garments`. Read once per session and shared by the
/// catalog and the table: a kit made or removed later must not renumber the items both already use (the fur copies
/// register kits only at start-up too).
pub fn garment_plan() -> &'static (Vec<crate::add_items_logic::GarmentItem>, Vec<String>) {
    static PLAN: std::sync::OnceLock<(Vec<crate::add_items_logic::GarmentItem>, Vec<String>)> = std::sync::OnceLock::new();
    PLAN.get_or_init(|| {
        let Some(root) = crate::beside(store::DIR).and_then(|d| d.parent().map(Path::to_path_buf)) else { return (Vec::new(), Vec::new()) };
        let plan = crate::add_items_logic::plan_garments(&read_kits(&root), &store::retired_ids(&root));
        persist_ids(&root, &plan.0);
        plan
    })
}

/// A kit whose `additem.txt` names no usable id is given the one the plan chose, written once (whole file, renamed), so
/// the id is the kit's from now on.
fn persist_ids(root: &Path, items: &[crate::add_items_logic::GarmentItem]) {
    for it in items.iter().filter(|i| i.spec.stored_id.is_none()) {
        let path = root.join(store::DIR).join(&it.spec.kit).join("additem.txt");
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        if let Err(e) = store::write_whole(&path, cac_garment::kit::additem_with_id(&text, it.id).as_bytes()) {
            crate::log(&format!("garment kit {}: id {:08x} not stored: {}", it.spec.kit, it.id, e.0));
        }
    }
}

/// Not `garment_studio = off` (set at start-up by `configure`).
pub fn enabled_now() -> bool {
    cac_core::garment_studio::lock().enabled
}

/// Start-up (`startup.rs`): the page is on the rail unless `garment_studio = off`.
pub fn configure(cfg: &str) {
    cac_core::garment_studio::lock().enabled = enabled(cfg);
}

static STUDIO: Mutex<Option<Studio>> = Mutex::new(None);
static TICKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Script ticks between looks at `villain-wear-garments/sources/`.
const LIST_EVERY: u32 = 120;

/// Script thread (`script_host`): nothing at all while the key is off. The job itself runs on its own thread; this
/// only hands the page's request over, mirrors the state and keeps the file list of the page fresh.
pub fn tick() {
    let Ok(mut g) = STUDIO.try_lock() else { return };
    let busy = g.as_ref().is_some_and(Studio::busy);
    // Avoid blocking locks and synchronous disk `read_dir`/`fs::read` on the game script thread while playing.
    if !busy && !crate::preview_copy::WANT.load(Ordering::Relaxed) {
        return;
    }
    let mut shared = cac_core::garment_studio::lock();
    if !shared.enabled {
        return;
    }
    let Some(root) = crate::beside(store::DIR).and_then(|d| d.parent().map(Path::to_path_buf)) else { return };
    let studio = g.get_or_insert_with(|| Studio::new(&root));
    if TICKS.fetch_add(1, Ordering::Relaxed) % LIST_EVERY == 0 && !studio.busy() {
        shared.sources = store::list_sources(&root).iter().filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_string)).collect();
        shared.made = made_list(&root);
    }
    sync(&mut shared, studio, &root);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_by_default_and_off_when_asked() {
        assert!(enabled(""));
        assert!(enabled("# garment_studio = off"));
        assert!(!enabled("garment_studio = off"));
        assert!(enabled("garment_studio = on"));
    }

    #[test]
    fn a_job_without_the_titles_files_fails_politely_and_off_thread() {
        let root = std::env::temp_dir().join(format!("vw-garment-job-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let s = Studio::new(&root);
        assert_eq!(s.state(), State::Idle);
        assert!(s.start(root.join("x.obj"), 1, Kind::Top));
        let t0 = std::time::Instant::now();
        while s.busy() && t0.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        match s.state() {
            State::Failed(m) => assert!(m.contains("missing") && m.contains("reference"), "{m}"),
            x => panic!("{x:?}"),
        }
        assert!(s.start(root.join("x.obj"), 2, Kind::Hat), "a failed job can be followed by another");
        s.cancel();
        let _ = std::fs::remove_dir_all(&root);
    }

    fn req(source: &str, kind: &'static str, sex: i32) -> cac_core::garment_studio::Request {
        cac_core::garment_studio::Request {
            source: source.into(),
            base: cac_core::garment_studio::Base { item: 1, name: "n".into(), category: "Shoes".into(), gender: cac_core::Gender::Any },
            kind,
            sex,
        }
    }

    #[test]
    fn a_pick_becomes_the_plan_of_the_job() {
        let root = Path::new("/data");
        let (f, sex, kind) = job_of(root, &req("jacket.glb", "top", 2)).unwrap();
        assert_eq!(f, Path::new("/data/villain-wear-garments/sources/jacket.glb"));
        assert_eq!((sex, kind), (2, Kind::Top));
        assert!(job_of(root, &req("../x.glb", "top", 1)).is_err(), "a name that leaves the folder is refused");
        assert!(job_of(root, &req("a/b.glb", "top", 1)).is_err());
        assert!(job_of(root, &req("a.glb", "wings", 1)).is_err());
        assert!(job_of(root, &req("a.glb", "top", 0)).is_err());
    }

    #[test]
    fn the_page_kinds_all_name_a_real_kind() {
        for c in ["T-Shirts & Tops", "Dresses & Jumpsuits", "Pants", "Shoes", "Hats & Caps", "Glasses", "Bags", "Vests & Gilets"] {
            let k = cac_core::garment_studio::kind_of_category(c).unwrap();
            assert!(Kind::from_key(k).is_some(), "{c} -> {k}");
        }
    }

    #[test]
    fn sync_hands_the_request_to_the_job_and_shows_its_state() {
        use cac_core::garment_studio::{Shared, Status};
        let root = std::env::temp_dir().join(format!("vw-garment-sync-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let studio = Studio::new(&root);
        let mut sh = Shared { enabled: true, ..Default::default() };
        sync(&mut sh, &studio, &root);
        assert_eq!(sh.status, Status::Idle, "nothing asked: nothing shown");
        sh.status = Status::Running("starting".into());
        sh.request = Some(req("../bad.glb", "top", 1));
        sync(&mut sh, &studio, &root);
        assert!(sh.request.is_none() && matches!(sh.status, Status::Failed(_)), "a refused request is an error, not a job");
        sh.request = Some(req("x.obj", "top", 2));
        sh.status = Status::Running("starting".into());
        sync(&mut sh, &studio, &root);
        assert!(sh.request.is_none());
        let t = std::time::Instant::now();
        while studio.busy() && t.elapsed().as_secs() < 20 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        sync(&mut sh, &studio, &root);
        assert!(matches!(sh.status, Status::Failed(_)), "{:?}: the title's files are not there, the page shows the error", sh.status);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn configure_follows_the_key() {
        configure("garment_studio = on");
        assert!(cac_core::garment_studio::enabled());
        configure("garment_studio = off");
        assert!(!cac_core::garment_studio::enabled());
    }

    fn garments_root(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("vw-garment-made-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let g = root.join(store::DIR);
        for k in ["gone", "gtwo"] {
            std::fs::create_dir_all(g.join(k)).unwrap();
            std::fs::write(g.join(k).join("additem.txt"), format!("label {k}\ndonor 4336a5cf\nsex 1\nmap 11 a 22\nend\n")).unwrap();
        }
        std::fs::create_dir_all(g.join(store::SOURCES)).unwrap();
        std::fs::write(g.join(store::SOURCES).join("a.obj"), b"x").unwrap();
        std::fs::create_dir_all(g.join(".gone.tmp")).unwrap();
        std::fs::write(g.join(".gone.tmp").join("additem.txt"), b"x").unwrap();
        root
    }

    #[test]
    fn made_garments_are_listed_and_only_those_can_be_removed() {
        let root = garments_root("rm");
        let made = made_list(&root);
        assert_eq!(made.iter().map(|m| m.kit.as_str()).collect::<Vec<_>>().len(), 2, "the half-written .tmp and the sources are not garments");
        assert!(made.iter().all(|m| !m.live && m.id.is_none()), "nothing is live or wearable before the title made it");
        for bad in ["", "..", "../x", "sources", "reference", ".gone.tmp", "gone/..", "nothere", "g\\one"] {
            assert!(remove_kit(&root, bad).is_err(), "{bad:?}");
        }
        assert!(root.join(store::DIR).join(store::SOURCES).join("a.obj").is_file());
        assert!(remove_kit(&root, "gone").is_ok());
        assert!(!root.join(store::DIR).join("gone").exists() && root.join(store::DIR).join("gtwo").is_dir());
        assert_eq!(made_list(&root).len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_registered_kit_is_marked_not_deleted_and_its_id_stays_taken() {
        let root = garments_root("pending");
        let g = root.join(store::DIR);
        // a registered kit (its drawable 22 is among the title's copies) is only marked
        assert!(kit_registered(&std::fs::read_to_string(g.join("gone").join("additem.txt")).unwrap(), &[(0x11, 0x22)]));
        assert!(!kit_registered("nope", &[(0x11, 0x22)]));
        store::mark_pending_delete(&root, "gone").unwrap();
        assert!(g.join("gone").is_dir() && !store::list(&root).contains(&"gone".to_string()), "still on disk, not listed");
        // next start: gone before anything is registered
        apply_pending_deletes(&g);
        assert!(!g.join("gone").exists() && g.join("gtwo").is_dir() && store::pending_deletes(&root).is_empty());
        // a kit made before ids were stored gets one written, once
        let (plan, _) = crate::add_items_logic::plan_garments(&read_kits(&root), &store::retired_ids(&root));
        persist_ids(&root, &plan);
        let text = std::fs::read_to_string(g.join("gtwo").join("additem.txt")).unwrap();
        assert_eq!(store::id_in(&text), Some(plan[0].id));
        let (again, _) = crate::add_items_logic::plan_garments(&read_kits(&root), &[]);
        assert_eq!((again[0].id, again[0].spec.stored_id), (plan[0].id, Some(plan[0].id)));
        assert_eq!((store::ID_FIRST, store::ID_LAST), (crate::add_items_logic::GARMENT_FIRST, crate::add_items_logic::GARMENT_LAST));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_remove_request_is_taken_and_shown() {
        let root = garments_root("sync");
        use cac_core::garment_studio::{Shared, Status};
        let studio = Studio::new(&root);
        let mut sh = Shared { enabled: true, ..Default::default() };
        sh.remove = Some("gtwo".into());
        sync(&mut sh, &studio, &root);
        assert!(sh.remove.is_none() && matches!(sh.status, Status::Removed(_)) && !root.join(store::DIR).join("gtwo").exists(), "{:?}", sh.status);
        sh.remove = Some("sources".into());
        sync(&mut sh, &studio, &root);
        assert!(matches!(sh.status, Status::Failed(_)) && root.join(store::DIR).join(store::SOURCES).is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }
}
