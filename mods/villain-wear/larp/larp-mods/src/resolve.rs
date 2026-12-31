//! Who wins each piece: from the mods folder and the player's list, worked
//! out once, before the game runs, into the bytes of which chunks each used
//! edit changes, and a report in sentences.
//!
//! Lower in the list wins. Walking from the bottom of the list up, a piece
//! is used unless it overlaps a piece already used; where two mods change
//! different pieces, the player gets the mix. Two pieces overlap when their
//! edits claim a shared byte of one chunk, or when they change two chunks
//! that share bytes of one game file without being the same chunk. A mod
//! made for other game files stays off until the player has answered for
//! the check's result. [`load`] never fails, never panics on what it reads,
//! and never writes.
//!
//! A project in the mods folder (a folder, or a link to one, holding
//! `larp-project.toml`) is previewed for its id: its last build that worked,
//! read from the cache [`load_with`] is given, is used as that id's mod,
//! whatever the versions of the mod files of that id, which are set aside.
//! A project the list names whose `larp-project.toml` is refused, or cannot
//! be read, stands for the entry's id as a project whose build failed.

use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap};
use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;

use crate::check::{self, Extension, Fit, GameFiles, PieceFit};
use crate::index::{Chunk, Decoding, Made, Piece, Source};
use crate::manifest::{Manifest, ModId};
use crate::order::{self, Entry, IfOtherFiles, Order};
use crate::package::Mod;
use crate::preview::{self, Standing, State};
use crate::project::{PROJECT_FILE, Project};
use crate::report::{
    ModReport, ModStatus, PieceReport, PieceStatus, ProjectRow, Report, in_quotes,
};
use crate::{Capabilities, Claim, Refusal};

/// The most names of any kind (files, folders, others) read from the mods
/// folder: as many as a list holds.
const MAX_NAMES: usize = 65_534;

/// One chunk that used edits change: one read request of the title, or,
/// for a plain chunk ([`Patch::plain`]), bytes of the file that any request
/// holding them whole, and not decoded, reads (standard, sections 7.3 and
/// 10.4).
///
/// What the reader guarantees of every patch it gives, so that a loader
/// need not test it again:
///
/// - A patch whose `source` is [`Source::Appended`] never has a
///   `grown_size`, its `decoded_size` equals its `source_size`, and it has
///   exactly one edit, which claims all of it.
/// - `grown_size` is `Some` only when the edit that grows the request is
///   among `edits`, and then exactly one of them has [`Applied::grows`] set;
///   when it is `None`, none has.
/// - `edits` is never empty, and holds no hold (standard, section 7.4): a
///   hold claims bytes and changes none, so a request whose used edits are
///   all holds has no patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patch {
    /// The size the first used mod's index gives the file: a hint, never a
    /// test. For an appended request, its `after`.
    pub file_size: u64,
    pub offset: u64,
    pub source_size: u32,
    pub decoded_size: u32,
    /// How the request decodes, as every used edit's chunk gives it: a
    /// loader decodes it so before it tests and applies anything. For a
    /// decoding an extension names, as that extension's text says.
    pub decoding: Decoding,
    /// The bytes a loader hands the title for the request when a used edit
    /// grows it (standard, sections 7.3 and 10.4): the decoded bytes, then
    /// zeros, with the edits applied. `None` when no used edit grows it, and
    /// the request is served at `decoded_size`.
    pub grown_size: Option<u32>,
    /// What every edit was made from, and what a loader tests before it
    /// applies any (standard, section 10.4): the game's decoded bytes, which
    /// must hash to `original`; or, for a request [`Source::Appended`] past
    /// the end of the file, none: its bytes start as `decoded_size` zeros,
    /// or as [`Patch::made`] says, and then the edits are applied; it is
    /// served only while the file is exactly `after` bytes long, and nothing
    /// of the file is read for it.
    pub source: Source,
    /// The used edits, top to bottom in the list. Their claims share no
    /// byte.
    pub edits: Vec<Applied>,
    /// For an appended request whose chunk has a `made` table (standard,
    /// section 7.3), that table: the request's bytes start as its `kind`'s
    /// extension makes them, in place of zeros, and the edit is applied over
    /// them. The loader has that extension, since the piece of the edit
    /// needs its name. Only the extension reads the table's own keys and its
    /// entry ([`Mod::made_data`] of the chunk [`Mod::chunk_at`] finds, by
    /// this patch's file and `offset`, in the mod of the one edit,
    /// `edits[0]`).
    /// `None` for every other request.
    pub made: Option<Made>,
}

impl Patch {
    /// Whether the patch is a plain chunk (standard, section 7.3): stored,
    /// not appended, and not grown, since no used edit grows it (a chunk
    /// whose index gives `grown_size` is plain when the walk leaves out the
    /// piece that grows it, and stays one request when that piece is
    /// switched off during play). A loader serves a plain patch inside every
    /// request of its file that the title asks for as stored and that holds
    /// it whole, from `offset` to `offset` plus `source_size`, testing and
    /// editing its bytes where they lie there; and serves a request that
    /// holds it only in part, or decodes it, with nothing of it applied
    /// (section 10.4). Every other patch is served only to the one request
    /// at its `offset` and `source_size`.
    pub fn plain(&self) -> bool {
        self.decoding == Decoding::Stored
            && matches!(self.source, Source::Game { .. })
            && self.grown_size.is_none()
    }
}

/// One used edit: a piece's change to the decoded chunk, in the encoding of
/// [`edit`](crate::edit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub mod_id: ModId,
    pub piece: String,
    pub data: Vec<u8>,
    /// Whether this is the edit that grows the request: set on exactly one
    /// edit of a patch whose `grown_size` is `Some`, and on none of any
    /// other patch. If the title asks for the request at `decoded_size`
    /// after all, a loader switches this edit's piece off for the run and
    /// serves the request without it.
    pub grows: bool,
}

/// What a mod file that opened says of itself, for a tool that shows it:
/// its manifest, its pieces' names and labels, and the reader's warnings.
/// Never the file's bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    pub manifest: Manifest,
    /// In the index's order.
    pub pieces: Vec<Piece>,
    pub warnings: Vec<String>,
}

/// What [`load`] decided: the report, the patches by game file, and the
/// mods that take part.
#[derive(Debug, Clone, Default)]
pub struct Session {
    pub report: Report,
    /// For each mod file of the folder that opened, by its file name, what
    /// it says of itself, whether or not it is used; and for each project's
    /// build that is there, the same, by the project's name.
    pub about: BTreeMap<String, About>,
    /// By file key, each file's patches sorted by offset. No two patches of
    /// one file share a byte of it. Each is shared, so a loader that keeps
    /// the patches of a file it opens holds the same bytes, not a copy.
    patches: BTreeMap<String, Vec<Arc<Patch>>>,
    /// The mods that take part (standard, section 11.2), top to bottom;
    /// none once [`Session::take_mods`] has taken them.
    mods: Vec<Arc<Mod>>,
    /// For each extension's decoding name any mod that takes part uses, the
    /// places of its chunks, as [`Session::places`] answers: worked out
    /// when the session is made, so it answers without the mods.
    places: BTreeMap<String, Vec<(String, u64)>>,
}

impl Session {
    /// The patches of the game file `file_key` (a key as the index gives
    /// it), sorted by offset; none for a file no used edit changes. No two
    /// share a byte of the file, so the plain patches ([`Patch::plain`]) a
    /// request holds whole are a run of them.
    pub fn patches(&self, file_key: &str) -> &[Arc<Patch>] {
        self.patches.get(file_key).map_or(&[], Vec::as_slice)
    }

    /// Every mod that takes part in the run (standard, section 11.2), top
    /// to bottom as the walk orders them: the file or the project's build
    /// used for its id, switched on, and either fitting or answered "use
    /// what fits"; a mod not in the list yet among them, below the listed
    /// ones. Whether any of its pieces is used plays no part. Each is
    /// shared, so a loader that keeps one holds the same mod, not a copy.
    /// Empty once [`Session::take_mods`] has taken them.
    pub fn taking_part(&self) -> &[Arc<Mod>] {
        &self.mods
    }

    /// The mod of the id `id` that takes part, if any; none for every id
    /// once [`Session::take_mods`] has taken them.
    pub fn mod_of(&self, id: &ModId) -> Option<&Arc<Mod>> {
        self.mods.iter().find(|m| m.manifest.id == *id)
    }

    /// The place, (file key, offset), of every chunk whose decoding the
    /// extension's name `decoding` names, in any mod that takes part,
    /// whatever became of its pieces: sorted, and each place once. Worked
    /// out when the session is made, so it answers the same after
    /// [`Session::take_mods`].
    pub fn places(&self, decoding: &str) -> Vec<(String, u64)> {
        self.places.get(decoding).cloned().unwrap_or_default()
    }

    /// Takes the mods that take part out of the session, top to bottom, so
    /// a loader that keeps the session for the run need not keep each
    /// mod's whole file once it has what it needs of them (a made picture,
    /// say). After it [`Session::taking_part`] is empty and
    /// [`Session::mod_of`] gives none; the patches, the report and
    /// [`Session::places`] answer as before.
    pub fn take_mods(&mut self) -> Vec<Arc<Mod>> {
        std::mem::take(&mut self.mods)
    }
}

/// The places of [`Session::places`] for every extension's decoding name
/// the mods `mods` use.
fn places_of(mods: &[Arc<Mod>]) -> BTreeMap<String, Vec<(String, u64)>> {
    let mut places: BTreeMap<&str, BTreeSet<(&str, u64)>> = BTreeMap::new();
    for chunk in mods.iter().flat_map(|m| &m.index.chunks) {
        if let Some(name) = chunk.decoding.extension() {
            places
                .entry(name)
                .or_default()
                .insert((chunk.file.as_str(), chunk.offset));
        }
    }
    places
        .into_iter()
        .map(|(name, places)| {
            let places = places
                .into_iter()
                .map(|(file, offset)| (file.to_owned(), offset))
                .collect();
            (name.to_owned(), places)
        })
        .collect()
}

/// Reads the mods folder `mods_dir` and its list, checks the mods against
/// `game`, and works out which piece of which mod is used, for a loader
/// with `capabilities` and `extension`: a piece that needs a capability it
/// lacks is left out, a mod `extension` does not accept is refused with its
/// sentence as one that does not open is, before the newest file of an id
/// is chosen, and the chunks whose decoding an extension names are checked
/// by `extension` ([`check::check`]). Every problem becomes a row or a note
/// of the report; a list that cannot be read uses no mod at all. No
/// project's build is read: every project is not built.
pub fn load(
    mods_dir: &Path,
    game: &dyn GameFiles,
    capabilities: &Capabilities,
    extension: &dyn Extension,
) -> Session {
    load_with(mods_dir, game, None, capabilities, extension)
}

/// As [`load`], with the projects' builds read from the cache folder
/// `previews`, as [`preview`] lays it out; with none, every project is not
/// built.
pub fn load_with(
    mods_dir: &Path,
    game: &dyn GameFiles,
    previews: Option<&Path>,
    capabilities: &Capabilities,
    extension: &dyn Extension,
) -> Session {
    let order = match Order::load(mods_dir) {
        Ok(order) => order,
        Err(refusal) => {
            let note = format!(
                "Your mod list (order.toml) could not be read, so no mods are used: {}. Fix or \
                 remove that file.",
                refusal.0.trim_end_matches('.')
            );
            return Session {
                report: Report {
                    notes: vec![note],
                    mods: Vec::new(),
                },
                about: BTreeMap::new(),
                patches: BTreeMap::new(),
                mods: Vec::new(),
                places: BTreeMap::new(),
            };
        }
    };
    let mut found = list(mods_dir, previews, extension);
    found.take_listed(&order, previews, extension);
    let mut about = BTreeMap::new();
    let builds = found
        .previews
        .iter()
        .filter_map(|p| Some((&p.name, p.built.as_ref()?)));
    for (file, m) in found.opened.iter().map(|(file, m)| (file, m)).chain(builds) {
        for warning in &m.warnings {
            found
                .notes
                .push(format!("{}: {warning}", in_quotes(&m.manifest.name)));
        }
        about.insert(file.clone(), About::of(m));
    }
    let (report, patches, mods) = decide(&order, found, None, game, capabilities, extension);
    Session {
        report,
        about,
        patches,
        places: places_of(&mods),
        mods,
    }
}

impl About {
    /// What the opened mod `m` says of itself.
    pub(crate) fn of(m: &Mod) -> About {
        About {
            manifest: m.manifest.clone(),
            pieces: m.index.pieces.clone(),
            warnings: m.warnings.clone(),
        }
    }
}

/// The name the stand-in of [`decide`] is placed under: one no file can
/// have, so it never meets a real one.
pub(crate) const STAND_IN: &str = "\0stand-in";

/// Works out, for the mods `found` in the folder and the list `order`, the
/// report, the patches, and the mods that take part, top to bottom (each
/// edit's bytes are copied into the patches, so each mod is held once). A
/// `stand_in` is one more opened mod, found under the name [`STAND_IN`] and
/// placed as `order` places its id; it takes part on the terms of the entry
/// given with it, whatever entry places it. A piece that needs a capability
/// `capabilities` lacks is left out; the chunks whose decoding an extension
/// names are checked by `extension` (which [`list`] has already asked about
/// every mod).
pub(crate) fn decide<'a>(
    order: &'a Order,
    found: Found,
    stand_in: Option<(Mod, &'a Entry)>,
    game: &dyn GameFiles,
    capabilities: &Capabilities,
    extension: &dyn Extension,
) -> (Report, BTreeMap<String, Vec<Arc<Patch>>>, Vec<Arc<Mod>>) {
    let Found {
        mut opened,
        previews,
        loose,
        mut notes,
        ..
    } = found;
    let terms = stand_in.map(|(m, entry)| {
        opened.push((STAND_IN.to_owned(), m));
        entry
    });
    let mut rows = sequence(order, opened, previews, loose, &mut notes);
    if let Some(entry) = terms {
        for row in rows.iter_mut().filter(|row| row.report.file == STAND_IN) {
            row.entry = Some(entry);
        }
    }
    let players = take_part(&mut rows, game, capabilities, extension);
    let patches = resolve(&mut rows, &players);
    let report = Report {
        notes,
        mods: rows.into_iter().map(|row| row.report).collect(),
    };
    let mods = players
        .into_iter()
        .map(|player| Arc::new(player.m))
        .collect();
    (report, patches, mods)
}

/// A row of the report being worked out, with its mod while it may still
/// be used and the list's entry that places it.
struct Row<'a> {
    report: ModReport,
    m: Option<Mod>,
    entry: Option<&'a Entry>,
}

impl Row<'_> {
    fn of(file: &str, status: ModStatus) -> Row<'static> {
        Row {
            report: ModReport {
                id: None,
                file: file.to_owned(),
                name: file.to_owned(),
                listed: false,
                status,
                fit: None,
                made_for: Vec::new(),
                pieces: Vec::new(),
                project: None,
            },
            m: None,
            entry: None,
        }
    }

    fn opened(file: String, m: Mod, status: ModStatus) -> Row<'static> {
        Row {
            report: ModReport {
                id: Some(m.manifest.id.clone()),
                name: m.manifest.name.clone(),
                made_for: m.manifest.made_for.clone(),
                file,
                listed: false,
                status,
                fit: None,
                pieces: Vec::new(),
                project: None,
            },
            m: Some(m),
            entry: None,
        }
    }

    /// The row of a refused project, by its name in the mods folder.
    fn refused_project(name: &str, why: String) -> Row<'static> {
        let mut row = Row::of(name, ModStatus::Refused(why));
        row.report.project = Some(ProjectRow::default());
        row
    }

    /// The rows of the projects of one id, the one used for the id first,
    /// the others, the same as it, after it in name order.
    fn previewed(projects: Vec<Previewed>) -> Vec<Row<'static>> {
        let first = projects[0].name.clone();
        projects
            .into_iter()
            .enumerate()
            .map(|(at, p)| {
                let standing = p.state.standing(p.built.is_some());
                let project = ProjectRow {
                    earlier_build: at == 0 && standing == Standing::EarlierBuild,
                    built_at: p.built.as_ref().and(p.state.built_at),
                    project_file: p.project_file,
                };
                let status = match standing {
                    _ if at > 0 => ModStatus::SameAs(first.clone()),
                    Standing::Built | Standing::EarlierBuild => ModStatus::Used,
                    Standing::NotBuilt => ModStatus::NotBuilt,
                    Standing::DidNotBuild { waiting } => ModStatus::DidNotBuild { waiting },
                };
                let mut row = match p.built {
                    Some(m) => Row::opened(p.name, m, status),
                    None => {
                        let mut row = Row::of(&p.name, status);
                        row.report.id = Some(p.id.clone());
                        row.report.name = p.title;
                        row
                    }
                };
                if row.report.status != ModStatus::Used {
                    row.m = None;
                }
                row.report.project = Some(project);
                row
            })
            .collect()
    }
}

/// A project of the mods folder, with its build when one that carries its
/// id is there.
pub(crate) struct Previewed {
    /// Its name in the mods folder.
    pub(crate) name: String,
    /// The id its project file gives; for a project the list names whose
    /// project file cannot be used, the entry's.
    pub(crate) id: ModId,
    /// The name its project file gives; for one whose project file cannot
    /// be used, its name in the mods folder.
    title: String,
    /// For a project the list names whose project file is refused, or
    /// cannot be read: what the reader said of it.
    project_file: Option<String>,
    pub(crate) built: Option<Mod>,
    state: State,
}

impl Previewed {
    /// The project `project`, named `name` in the mods folder, with its
    /// build and state from the cache `previews`; with none, no build and
    /// no state. A build `extension` does not accept is no build, as one
    /// that does not open.
    fn read(
        name: String,
        project: Project,
        previews: Option<&Path>,
        extension: &dyn Extension,
    ) -> Previewed {
        Previewed::of(name, project.id, project.name, None, previews, extension)
    }

    /// The project named `name` in the mods folder, which the list names
    /// for the mod `id`, whose project file cannot be used, as the reader
    /// said `why`: as a project of that id, with its build and state from
    /// the cache `previews`, so that it stands as a build that failed.
    fn unusable(
        name: String,
        id: ModId,
        why: String,
        previews: Option<&Path>,
        extension: &dyn Extension,
    ) -> Previewed {
        let title = name.clone();
        Previewed::of(name, id, title, Some(why), previews, extension)
    }

    /// The project named `name` in the mods folder, of the mod `id`,
    /// shown as `title`, with what the reader said of its project file when
    /// that cannot be used, and its build and state from the cache
    /// `previews`; with none, no build and no state. A build `extension`
    /// does not accept is no build, as one that does not open.
    fn of(
        name: String,
        id: ModId,
        title: String,
        project_file: Option<String>,
        previews: Option<&Path>,
        extension: &dyn Extension,
    ) -> Previewed {
        let (built, state) = match previews {
            Some(cache) => (
                preview::last_build(cache, &name, &id).filter(|m| extension.accept(m).is_ok()),
                State::read(cache, &name),
            ),
            None => (
                None,
                State {
                    project: name.clone(),
                    ..State::default()
                },
            ),
        };
        Previewed {
            name,
            id,
            title,
            project_file,
            built,
            state,
        }
    }
}

/// The mods folder as [`list`] reads it.
pub(crate) struct Found {
    /// The mod files that opened, in name order, by file name.
    pub(crate) opened: Vec<(String, Mod)>,
    /// The projects whose file was read, in name order.
    pub(crate) previews: Vec<Previewed>,
    /// The rows of the names that did not open, by name.
    loose: BTreeMap<String, Row<'static>>,
    /// By name, each folder (or link to one) whose project file is refused
    /// or cannot be read, with what the reader said of it; one the list
    /// names becomes a project of the entry's id ([`Found::take_listed`]).
    unusable: BTreeMap<String, String>,
    /// The notes of the report so far.
    notes: Vec<String>,
}

impl Found {
    /// Takes in each project the list `order` names whose project file
    /// cannot be used: it stands for the entry's id, as a project whose
    /// build failed, with its build and state from the cache `previews`,
    /// and its row of a refused project, or of a folder in the earlier
    /// format, is dropped. A folder the list does not name stays as it
    /// was: no id is known for it. A build `extension` does not accept is
    /// no build.
    pub(crate) fn take_listed(
        &mut self,
        order: &Order,
        previews: Option<&Path>,
        extension: &dyn Extension,
    ) {
        for entry in &order.mods {
            let Some(name) = entry.project() else {
                continue;
            };
            let Some(why) = self.unusable.remove(name) else {
                continue;
            };
            self.loose.remove(name);
            self.previews.push(Previewed::unusable(
                name.to_owned(),
                entry.id.clone(),
                why,
                previews,
                extension,
            ));
        }
        self.previews.sort_by(|a, b| a.name.cmp(&b.name));
    }
}

/// The mods folder, in name order: the mod files that opened, the
/// projects (each with its build and state from the cache `previews`, when
/// given), and a row for each `.larp` name that did not open (or cannot be
/// read, or is not a file), each project refused for its name or its
/// project file, each folder in the earlier trial format, and each entry of
/// the folder the system could not read. A folder, or a link to one, is a
/// project when it holds `larp-project.toml`, looked for before `mod.toml`.
/// Each folder whose project file is refused, or cannot be read, is also
/// kept aside with what the reader said, for [`Found::take_listed`]. Other
/// names are left alone. At most [`MAX_NAMES`] names are read, the first by
/// name; a note says how many were not.
pub(crate) fn list(dir: &Path, previews: Option<&Path>, extension: &dyn Extension) -> Found {
    let (mut opened, mut loose, mut notes) = (Vec::new(), BTreeMap::new(), Vec::new());
    let (mut projects, mut unusable) = (Vec::new(), BTreeMap::new());
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            notes.push(format!(
                "Your mods folder cannot be read, so no mods are used: {e}."
            ));
            return Found {
                opened,
                previews: projects,
                loose,
                unusable,
                notes,
            };
        }
    };
    // The first names by name, never more than the cap: the largest kept
    // is dropped whenever one more comes. An entry the system cannot read
    // has no name; it takes a place too, while there is one.
    let mut names: BinaryHeap<OsString> = BinaryHeap::new();
    let mut errors: Vec<std::io::Error> = Vec::new();
    let (mut seen, mut unread) = (0usize, 0usize);
    for entry in entries {
        seen += 1;
        match entry {
            Ok(entry) => {
                names.push(entry.file_name());
                if names.len() + errors.len() > MAX_NAMES {
                    names.pop();
                    unread += 1;
                }
            }
            Err(e) if names.len() + errors.len() < MAX_NAMES => errors.push(e),
            Err(_) => unread += 1,
        }
    }
    for (n, e) in errors.into_iter().enumerate() {
        // Keyed by a name no file can have, so it never meets a real one.
        let shown = format!(
            "(an entry of your mods folder that cannot be read, {})",
            n + 1
        );
        let why = format!("The system could not read this entry of your mods folder: {e}.");
        loose.insert(
            format!("\0{n:05}"),
            Row::of(&shown, ModStatus::Refused(why)),
        );
    }
    for name in names.into_sorted_vec() {
        let path = dir.join(&name);
        let shown = name.to_string_lossy().into_owned();
        let larp = shown.to_ascii_lowercase().ends_with(".larp");
        let refused = |why: String| Row::of(&shown, ModStatus::Refused(why));
        let metadata = match std::fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(e) => {
                if larp {
                    let why = format!("The mod file {} cannot be read: {e}.", in_quotes(&shown));
                    loose.insert(shown.clone(), refused(why));
                }
                continue;
            }
        };
        if metadata.is_dir() {
            // A folder whose insides cannot be looked at may not be a
            // project; it is left alone, as other folders are, unless the
            // list names it.
            let project = match std::fs::metadata(path.join(PROJECT_FILE)) {
                Ok(_) => Project::load(&path),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(_) => {
                    if let Err(refusal) = Project::load(&path) {
                        unusable.insert(shown.clone(), refusal.0);
                    }
                    Ok(None)
                }
            };
            if let Err(refusal) = &project {
                unusable.insert(shown.clone(), refusal.0.clone());
            }
            if let Ok(None) = project {
                if path.join("mod.toml").is_file() {
                    loose.insert(shown.clone(), Row::of(&shown, ModStatus::EarlierFormat));
                }
                continue;
            }
            let named = match name.to_str() {
                None => Err(Refusal::new(format!(
                    "The folder name {} is not valid text, so this loader cannot name it; give \
                     the folder another name.",
                    in_quotes(&shown)
                ))),
                Some(_) => order::check_project_name(&shown),
            };
            match named.and(project) {
                Ok(Some(project)) => {
                    projects.push(Previewed::read(shown, project, previews, extension))
                }
                Ok(None) => {}
                Err(refusal) => {
                    loose.insert(shown.clone(), Row::refused_project(&shown, refusal.0));
                }
            }
            continue;
        }
        if !larp {
            continue;
        }
        if !metadata.is_file() {
            let why = format!(
                "{} is not a file, so it is not a mod; a mod is a .larp file.",
                in_quotes(&shown)
            );
            loose.insert(shown.clone(), refused(why));
            continue;
        }
        let opening = match name.to_str() {
            None => Err(Refusal::new(format!(
                "The file name {} is not valid text, so this loader cannot name it; give the \
                 file another name.",
                in_quotes(&shown)
            ))),
            // A mod the extension does not accept is refused as one that
            // does not open (standard, section 9.2).
            Some(_) => order::check_file_name(&shown)
                .and_then(|()| Mod::open(&path))
                .and_then(|m| extension.accept(&m).map(|()| m)),
        };
        match opening {
            Ok(m) => opened.push((shown, m)),
            Err(refusal) => {
                loose.insert(
                    shown.clone(),
                    Row::of(&shown, ModStatus::Refused(refusal.0)),
                );
            }
        }
    }
    if unread > 0 {
        notes.push(format!(
            "Your mods folder holds {seen} names (files, folders and others); only the first \
             {MAX_NAMES}, by name, were read, so {unread} were not."
        ));
    }
    Found {
        opened,
        previews: projects,
        loose,
        unusable,
        notes,
    }
}

/// The rows top to bottom: the list's entries, then mods it does not list
/// in id order, then files that did not open, refused projects and
/// earlier-format folders. Several files of one id are one group: the
/// highest version is kept; of equal versions, the file the list names; if
/// it names none of them, none is kept. A project stands in for the files
/// of its id, whatever their versions: they are set aside, and sit where
/// mods the list does not place sit. Of several projects of one id, the
/// one the list's entry names is used; when it names none of them, the
/// first by name. An entry places its id wherever the folder holds
/// it, with a note when none of its files or projects is the one the entry
/// names; an entry naming a file of an id whose project is here places the
/// project. An entry naming a project the folder does not hold for its id
/// places the id's files, on the entry's terms and with a note, when the
/// folder holds any; the entry still names the project, so it is previewed
/// in that place when it is back. (A project the list names whose project
/// file cannot be used is a project of the entry's id by then.) With none,
/// it is a [`ModStatus::HoldsAnother`] row when that project is of another id,
/// places its refusal when it was refused, and is a [`ModStatus::Missing`]
/// row otherwise. An entry naming a file whose id the folder does not hold
/// is the same, for its file.
fn sequence<'a>(
    order: &'a Order,
    opened: Vec<(String, Mod)>,
    previews: Vec<Previewed>,
    mut loose: BTreeMap<String, Row<'static>>,
    notes: &mut Vec<String>,
) -> Vec<Row<'a>> {
    let entries: HashMap<&ModId, &Entry> = order.mods.iter().map(|e| (&e.id, e)).collect();
    let mut holders: HashMap<String, String> = opened
        .iter()
        .map(|(file, m)| (file.clone(), m.manifest.name.clone()))
        .collect();
    let mut projects: BTreeMap<ModId, Vec<Previewed>> = BTreeMap::new();
    for p in previews {
        let name = match &p.built {
            Some(m) => m.manifest.name.clone(),
            None => p.title.clone(),
        };
        holders.insert(p.name.clone(), name);
        projects.entry(p.id.clone()).or_default().push(p);
    }
    // Of an id's projects, the one its entry names comes first, so it is
    // the one used; the others stay in name order.
    for (id, previewed) in &mut projects {
        let named = entries.get(id).and_then(|entry| entry.project());
        if let Some(at) = previewed
            .iter()
            .position(|p| Some(p.name.as_str()) == named)
        {
            let first = previewed.remove(at);
            previewed.insert(0, first);
        }
    }
    let mut groups: BTreeMap<ModId, Vec<(String, Mod)>> = BTreeMap::new();
    for (file, m) in opened {
        groups
            .entry(m.manifest.id.clone())
            .or_default()
            .push((file, m));
    }
    let mut groups: BTreeMap<ModId, Vec<Row<'static>>> = groups
        .into_iter()
        .map(|(id, files)| {
            let rows = match projects.get(&id) {
                Some(projects) => set_aside(files, &projects[0].name),
                None => group(files, entries.get(&id).and_then(|entry| entry.file())),
            };
            (id, rows)
        })
        .collect();
    let mut projects: BTreeMap<ModId, Vec<Row<'static>>> = projects
        .into_iter()
        .map(|(id, projects)| (id, Row::previewed(projects)))
        .collect();
    let mut rows: Vec<Row<'a>> = Vec::new();
    for entry in &order.mods {
        let placed = match projects.remove(&entry.id) {
            Some(previewed) => {
                // An entry naming a file of the id has not caught up yet,
                // and needs no note: `Order::add_found` makes it name the
                // project.
                if entry
                    .project()
                    .is_some_and(|named| named != previewed[0].report.file)
                {
                    notes.push(moved(entry, &previewed[0].report));
                }
                previewed
            }
            None => match groups.remove(&entry.id) {
                // The project the entry names is not here for its id: the
                // id's files take its place until it is back.
                Some(group) if entry.project().is_some() => {
                    notes.push(stands_in(entry, &group[0].report, &holders));
                    group
                }
                Some(group) => {
                    if group.iter().all(|row| row.report.file != entry.named()) {
                        notes.push(moved(entry, &group[0].report));
                    }
                    group
                }
                None => vec![named_row(entry, &mut loose, &holders)],
            },
        };
        rows.extend(placed.into_iter().map(|mut row| {
            row.report.listed = true;
            row.entry = Some(entry);
            row
        }));
    }
    // Of an id, its projects first, then its files set aside.
    for (id, files) in groups {
        projects.entry(id).or_default().extend(files);
    }
    rows.extend(projects.into_values().flatten());
    rows.extend(loose.into_values());
    rows
}

/// The note for `entry`, whose mod is in the file or project of `row` and
/// not in the one it names.
fn moved(entry: &Entry, row: &ModReport) -> String {
    format!(
        "Your list names {} for {}, but that mod is in {} now; it keeps its place in your list.",
        in_quotes(entry.named()),
        in_quotes(&row.name),
        in_quotes(&row.file)
    )
}

/// The note for `entry`, naming a project the folder does not hold for its
/// id, whose place the id's files take: `kept` is the first of their rows.
/// `holders` gives, by file or project, the name of the mod each holds.
/// (A project the list names whose project file cannot be used stands for
/// the entry's id, so it never comes here.)
fn stands_in(entry: &Entry, kept: &ModReport, holders: &HashMap<String, String>) -> String {
    let gone = match holders.get(entry.named()) {
        Some(other) => format!("that folder holds {} now", in_quotes(other)),
        None => "that project is not in your mods folder now".to_owned(),
    };
    // The file takes the entry's place; whether it is used there (it may
    // be switched off, wait for an answer or be beaten) its row says.
    let instead = match kept.status {
        ModStatus::Used => format!(
            "the installed file {} takes its place",
            in_quotes(&kept.file)
        ),
        _ => "the installed files of that mod take its place".to_owned(),
    };
    format!(
        "Your list names the project {} for {}, but {gone}, so {instead}.",
        in_quotes(entry.named()),
        in_quotes(&kept.name)
    )
}

/// The row of `entry`, whose id the folder does not hold where the entry
/// looks for it: the refusal of the file or project it names, when that
/// was refused; else [`ModStatus::HoldsAnother`] when that holds another
/// mod (`holders` gives, by file or project, the name of the mod each
/// holds); else [`ModStatus::Missing`].
fn named_row(
    entry: &Entry,
    loose: &mut BTreeMap<String, Row<'static>>,
    holders: &HashMap<String, String>,
) -> Row<'static> {
    let refused = loose
        .get(entry.named())
        .is_some_and(|row| matches!(row.report.status, ModStatus::Refused(_)));
    if let Some(row) = refused.then(|| loose.remove(entry.named())).flatten() {
        return row;
    }
    let status = match holders.get(entry.named()) {
        Some(other) => ModStatus::HoldsAnother(other.clone()),
        None => ModStatus::Missing,
    };
    let mut row = Row::of(entry.named(), status);
    row.report.id = Some(entry.id.clone());
    if entry.project().is_some() {
        row.report.project = Some(ProjectRow::default());
    }
    row
}

/// The rows of the files of an id whose project `project` stands in for
/// them, by name: each is set aside, not checked and not used.
fn set_aside(files: Vec<(String, Mod)>, project: &str) -> Vec<Row<'static>> {
    files
        .into_iter()
        .map(|(file, m)| {
            let mut row = Row::opened(file, m, ModStatus::SetAside(project.to_owned()));
            row.m = None;
            row
        })
        .collect()
}

/// The rows of the files of one id, the kept one first, the rest by name.
/// `named` is the file the list names for the id.
fn group(mut files: Vec<(String, Mod)>, named: Option<&str>) -> Vec<Row<'static>> {
    let versions = files
        .iter()
        .map(|(file, m)| (file.as_str(), m.manifest.version));
    let choice = kept(versions, named);
    let (newest, tied, kept) = (choice.newest, &choice.tied, &choice.file);
    if let Some(kept) = kept {
        let at = files.iter().position(|(file, _)| file == kept).unwrap_or(0);
        let first = files.remove(at);
        files.insert(0, first);
    }
    files
        .into_iter()
        .map(|(file, m)| {
            let status = if Some(&file) == kept.as_ref() {
                ModStatus::Used
            } else if m.manifest.version != newest {
                ModStatus::OlderVersion(choice.or_first())
            } else {
                let other = kept
                    .clone()
                    .or_else(|| tied.iter().find(|t| **t != file).cloned());
                ModStatus::SameAs(other.unwrap_or_default())
            };
            let used = status == ModStatus::Used;
            let mut row = Row::opened(file, m, status);
            if !used {
                row.m = None;
            }
            row
        })
        .collect()
}

/// The mod file of the id `id` in the mods folder `mods_dir`: among those
/// that open, and that `extension` accepts, the one of the newest version;
/// of several, the first by name. `None` when the folder holds none.
pub fn installed_file(mods_dir: &Path, id: &ModId, extension: &dyn Extension) -> Option<String> {
    let found = list(mods_dir, None, extension);
    let mut newest: Option<(&String, [u32; 3])> = None;
    for (file, m) in &found.opened {
        let version = m.manifest.version;
        if m.manifest.id == *id && newest.is_none_or(|(_, have)| version > have) {
            newest = Some((file, version));
        }
    }
    newest.map(|(file, _)| file.clone())
}

/// Which of the files of one id is kept.
pub(crate) struct Kept {
    /// The newest version among them.
    pub(crate) newest: [u32; 3],
    /// The files of that version, in the order given.
    pub(crate) tied: Vec<String>,
    /// The file kept: the only one of the newest version or, of several,
    /// the one the list names; none when it names none of them.
    pub(crate) file: Option<String>,
}

/// Which of `files`, the (name, version) of each file of one id, is kept.
/// `named` is the file the list names for the id.
pub(crate) fn kept<'f>(
    files: impl Iterator<Item = (&'f str, [u32; 3])> + Clone,
    named: Option<&str>,
) -> Kept {
    let newest = files
        .clone()
        .map(|(_, version)| version)
        .max()
        .unwrap_or_default();
    let tied: Vec<String> = files
        .filter(|&(_, version)| version == newest)
        .map(|(file, _)| file.to_owned())
        .collect();
    let file = match tied.len() {
        1 => Some(tied[0].clone()),
        _ => named
            .filter(|named| tied.iter().any(|file| file == named))
            .map(str::to_owned),
    };
    Kept { newest, tied, file }
}

impl Kept {
    /// The file kept or, when none is, the first of the newest version.
    pub(crate) fn or_first(&self) -> String {
        self.file
            .clone()
            .unwrap_or_else(|| self.tied.first().cloned().unwrap_or_default())
    }
}

/// A mod that goes on to the walk: its row, and which of its pieces fit.
struct Player {
    row: usize,
    m: Mod,
    /// For each piece of the index, its status if it is left out before
    /// any overlap is weighed: made for other game files, or needing a
    /// capability the loader lacks.
    left_out: Vec<Option<PieceStatus>>,
}

/// Switches off what the list switches off, checks the rest against
/// `game` for a loader with `capabilities` and `extension`, and holds back
/// a mod made for other game files unless the player answered for this
/// check's result. Gives the mods that go on.
fn take_part(
    rows: &mut [Row<'_>],
    game: &dyn GameFiles,
    capabilities: &Capabilities,
    extension: &dyn Extension,
) -> Vec<Player> {
    let mut players = Vec::new();
    for (at, row) in rows.iter_mut().enumerate() {
        let off = row.entry.is_some_and(|entry| !entry.enabled);
        // A project switched off is so whatever its build.
        let unbuilt = matches!(
            row.report.status,
            ModStatus::NotBuilt | ModStatus::DidNotBuild { .. }
        );
        if off && unbuilt {
            row.report.status = ModStatus::SwitchedOff;
        }
        // An earlier build is said to be used only if it goes on.
        let earlier = row
            .report
            .project
            .as_mut()
            .is_some_and(|project| std::mem::take(&mut project.earlier_build));
        let Some(m) = row.m.take() else {
            continue;
        };
        if off {
            row.report.status = ModStatus::SwitchedOff;
            continue;
        }
        let fit = check::check(&m, game, capabilities, extension);
        let fingerprint = fit.fingerprint();
        let left_out = left_out(&m, &fit);
        row.report.fit = Some(fingerprint.clone());
        if !fit.all_fit() {
            let answer = row
                .entry
                .filter(|entry| entry.answered_for.as_deref() == Some(fingerprint.as_str()))
                .and_then(|entry| entry.if_other_files);
            let off = match answer {
                Some(IfOtherFiles::UseWhatFits) => None,
                Some(IfOtherFiles::Off) => Some(ModStatus::AnsweredOff),
                None => Some(ModStatus::WaitingForAnswer),
            };
            if let Some(status) = off {
                row.report.status = status;
                row.report.pieces = m
                    .index
                    .pieces
                    .iter()
                    .zip(&left_out)
                    .filter_map(|(piece, status)| {
                        Some(PieceReport {
                            name: piece.name.clone(),
                            label: piece.label.clone(),
                            status: status.clone()?,
                        })
                    })
                    .collect();
                continue;
            }
        }
        if let Some(project) = row.report.project.as_mut() {
            project.earlier_build = earlier;
        }
        players.push(Player {
            row: at,
            m,
            left_out,
        });
    }
    players
}

/// For each piece of `m`, its status if it is left out before the walk:
/// made for other game files, or needing a capability the loader lacks.
fn left_out(m: &Mod, fit: &Fit) -> Vec<Option<PieceStatus>> {
    m.index
        .pieces
        .iter()
        .map(|piece| match fit.pieces.get(&piece.name) {
            Some(PieceFit::OtherFiles(why)) => Some(PieceStatus::OtherFiles(why.clone())),
            Some(PieceFit::Lacks(name)) => Some(PieceStatus::Lacks(name.clone())),
            Some(PieceFit::Fits) | None => None,
        })
        .collect()
}

/// One chunk that used edits change, as the walk fills it.
struct Taken {
    file_size: u64,
    source_size: u32,
    decoded_size: u32,
    grown_size: Option<u32>,
    decoding: Decoding,
    source: Source,
    /// The `made` table of the chunk, which is the first winner's: an
    /// appended chunk's one edit claims all of it, so no other piece is used
    /// in it.
    made: Option<Made>,
    /// The claims of the used pieces, by start: (end, the winner's number,
    /// whether the claim is a hold's).
    claims: BTreeMap<u32, (u32, usize, bool)>,
    /// The used edits: (player, chunk, edit) of each.
    edits: Vec<(usize, usize, usize)>,
}

impl Taken {
    /// Whether `chunk` is this same chunk: the same place in the file,
    /// the same size either side of decoding, grown to the same size or not
    /// at all, read the same way, and the same bytes; or, appended, made for
    /// a file of the same length. A chunk read two ways, or handed to the
    /// title at two sizes, is two chunks on the same bytes, so they
    /// overlap, as do an appended chunk and one of the game's bytes.
    /// `file_size` is a hint and plays no part.
    fn same(&self, chunk: &Chunk) -> bool {
        (
            self.source_size,
            self.decoded_size,
            self.grown_size,
            &self.decoding,
            self.source,
        ) == (
            chunk.source_size,
            chunk.decoded_size,
            chunk.grown_size,
            &chunk.decoding,
            chunk.source,
        )
    }

    /// Each claim held that shares a byte with `claim`, last first: (the
    /// winner's number, whether it is a hold's). The claims held are apart
    /// and sorted, so they are the last that start before `claim` ends, back
    /// to the first that ends at or before it starts.
    fn claimed<'s>(&'s self, claim: &'s Claim) -> impl Iterator<Item = (usize, bool)> + 's {
        self.claims
            .range(..claim.end)
            .rev()
            .take_while(move |(_, (end, _, _))| *end > claim.start)
            .map(|(_, &(_, winner, hold))| (winner, hold))
    }
}

/// The chunks that used edits change, by file key and offset. The chunks
/// of one file never share a byte of it.
type Taking<'m> = HashMap<&'m str, BTreeMap<u64, Taken>>;

/// The claims of used pieces an edit of `chunk` claiming `claims` would
/// overlap, each as (the winner's number, whether it is a hold's): in the
/// same chunk, those sharing a byte with `claims`; in another chunk that
/// shares bytes of the file with this one, all of its claims. None
/// when it overlaps nothing.
fn met(taking: &Taking<'_>, chunk: &Chunk, claims: &[Claim]) -> Vec<(usize, bool)> {
    let Some(requests) = taking.get(chunk.file.as_str()) else {
        return Vec::new();
    };
    if let Some(taken) = requests
        .get(&chunk.offset)
        .filter(|taken| taken.same(chunk))
    {
        return claims
            .iter()
            .flat_map(|claim| taken.claimed(claim))
            .collect();
    }
    let end = chunk.offset + u64::from(chunk.source_size);
    let first = requests
        .range(..=chunk.offset)
        .next_back()
        .filter(|&(&offset, taken)| offset + u64::from(taken.source_size) > chunk.offset);
    let after = requests
        .range(chunk.offset + 1..)
        .take_while(|&(&offset, _)| offset < end);
    first
        .into_iter()
        .chain(after)
        .flat_map(|(_, taken)| taken.claims.values())
        .map(|&(_, winner, hold)| (winner, hold))
        .collect()
}

/// The winner a piece of `m` with the edits `edits`, each (chunk, edit),
/// overlaps, if any, by its number, and whether every claim of that winner
/// the piece meets is a hold's. When it overlaps several, the first met is
/// named.
fn overlapped(taking: &Taking<'_>, m: &Mod, edits: &[(usize, usize)]) -> Option<(usize, bool)> {
    let met: Vec<(usize, bool)> = edits
        .iter()
        .flat_map(|&(c, e)| {
            let chunk = &m.index.chunks[c];
            met(taking, chunk, &chunk.edits[e].claims)
        })
        .collect();
    let &(winner, _) = met.first()?;
    let holds_only = met.iter().all(|&(w, hold)| w != winner || hold);
    Some((winner, holds_only))
}

/// Walks the mods that go on from the bottom of the list up and gives each
/// piece its status and each row its status; then gathers the used edits
/// into patches, top to bottom.
fn resolve(rows: &mut [Row<'_>], players: &[Player]) -> BTreeMap<String, Vec<Arc<Patch>>> {
    let mut taking: Taking<'_> = HashMap::new();
    // The (player, piece) of each used piece, by winner number.
    let mut winners: Vec<(usize, usize)> = Vec::new();
    for (p, player) in players.iter().enumerate().rev() {
        let m = &player.m;
        let mut edits: Vec<Vec<(usize, usize)>> = vec![Vec::new(); m.index.pieces.len()];
        let numbers: HashMap<&str, usize> = m
            .index
            .pieces
            .iter()
            .enumerate()
            .map(|(i, piece)| (piece.name.as_str(), i))
            .collect();
        for (c, chunk) in m.index.chunks.iter().enumerate() {
            for (e, edit) in chunk.edits.iter().enumerate() {
                if let Some(&i) = numbers.get(edit.piece.as_str()) {
                    edits[i].push((c, e));
                }
            }
        }
        let mut pieces = Vec::with_capacity(m.index.pieces.len());
        for (i, piece) in m.index.pieces.iter().enumerate() {
            let status = if let Some(status) = &player.left_out[i] {
                status.clone()
            } else if let Some((winner, holds_only)) = overlapped(&taking, m, &edits[i]) {
                beaten_by(players, winners[winner], m, holds_only)
            } else {
                let winner = winners.len();
                winners.push((p, i));
                for &(c, e) in &edits[i] {
                    let chunk = &m.index.chunks[c];
                    let taken = taking
                        .entry(chunk.file.as_str())
                        .or_default()
                        .entry(chunk.offset)
                        .or_insert_with(|| Taken {
                            file_size: chunk.file_size,
                            source_size: chunk.source_size,
                            decoded_size: chunk.decoded_size,
                            grown_size: chunk.grown_size,
                            decoding: chunk.decoding.clone(),
                            source: chunk.source,
                            made: chunk.made.clone(),
                            claims: BTreeMap::new(),
                            edits: Vec::new(),
                        });
                    // A hold's claims are held as an edit's; it has nothing
                    // to apply.
                    let hold = chunk.edits[e].holds();
                    for claim in &chunk.edits[e].claims {
                        taken.claims.insert(claim.start, (claim.end, winner, hold));
                    }
                    if !hold {
                        taken.edits.push((p, c, e));
                    }
                }
                PieceStatus::Used
            };
            pieces.push(PieceReport {
                name: piece.name.clone(),
                label: piece.label.clone(),
                status,
            });
        }
        let used = pieces
            .iter()
            .filter(|piece| piece.status == PieceStatus::Used)
            .count();
        let report = &mut rows[player.row].report;
        report.status = match used {
            0 => ModStatus::DoingNothing,
            n if n == pieces.len() => ModStatus::Used,
            _ => ModStatus::UsedInPart,
        };
        report.pieces = pieces;
    }
    patches(taking, players)
}

/// The status of a piece of `loser` that the piece `(player, piece)`
/// overlaps, `holds_only` when every claim of that piece it meets is a
/// hold's.
fn beaten_by(
    players: &[Player],
    (p, i): (usize, usize),
    loser: &Mod,
    holds_only: bool,
) -> PieceStatus {
    let winner = &players[p].m;
    let intended = winner.manifest.overlaps.contains(&loser.manifest.id)
        || loser.manifest.overlaps.contains(&winner.manifest.id);
    let piece = &winner.index.pieces[i];
    PieceStatus::BeatenBy {
        mod_id: winner.manifest.id.clone(),
        mod_name: winner.manifest.name.clone(),
        piece: piece.name.clone(),
        piece_label: piece.label.clone(),
        intended,
        holds_only,
    }
}

/// The patches of the used edits, by file and offset, each edit's bytes
/// read from its mod, top to bottom. A request whose used edits are all
/// holds changes nothing, and has no patch; a file with no patch is left
/// out.
fn patches(taking: Taking<'_>, players: &[Player]) -> BTreeMap<String, Vec<Arc<Patch>>> {
    taking
        .into_iter()
        .map(|(file, requests)| {
            let patches: Vec<Arc<Patch>> = requests
                .into_iter()
                .filter(|(_, taken)| !taken.edits.is_empty())
                .map(|(offset, mut taken)| {
                    taken.edits.sort_unstable();
                    let edits: Vec<Applied> = taken
                        .edits
                        .into_iter()
                        .map(|(p, c, e)| {
                            let m = &players[p].m;
                            let chunk = &m.index.chunks[c];
                            Applied {
                                mod_id: m.manifest.id.clone(),
                                piece: chunk.edits[e].piece.clone(),
                                data: m.edit(c, e),
                                grows: chunk.edits[e].grows(chunk),
                            }
                        })
                        .collect();
                    // A request is grown only while the edit that grows it
                    // is used.
                    let grows = edits.iter().any(|edit| edit.grows);
                    Arc::new(Patch {
                        file_size: taken.file_size,
                        offset,
                        source_size: taken.source_size,
                        decoded_size: taken.decoded_size,
                        decoding: taken.decoding,
                        grown_size: taken.grown_size.filter(|_| grows),
                        source: taken.source,
                        edits,
                        made: taken.made,
                    })
                })
                .collect();
            (file.to_owned(), patches)
        })
        .filter(|(_, patches)| !patches.is_empty())
        .collect()
}

#[cfg(test)]
mod preview_tests;

#[cfg(test)]
// `vec![0..8]` is a list of one claim, not a mistaken range of numbers.
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;
    use crate::Claim;
    use crate::check::{ChunkFit, Extension, Folder, NoExtension, check};
    use crate::index::Decoding;
    use crate::order::{Entry, IfOtherFiles, Order};
    use crate::package::{Builder, ChunkAt, Mod};
    use crate::report::{ModReport, ModStatus, PieceStatus};
    use crate::testkit::{Game, manifest, mod_changing, mod_made_of, mod_needing};

    /// A synthetic game and an empty mods folder.
    struct Setup {
        game: Game,
        mods: tempfile::TempDir,
    }

    impl Setup {
        fn new() -> Setup {
            Setup {
                game: Game::new(),
                mods: tempfile::tempdir().unwrap(),
            }
        }

        fn folder(&self) -> Folder {
            Folder(self.game.path().to_path_buf())
        }

        /// Puts a file into the mods folder.
        fn put(&self, file: &str, bytes: &[u8]) {
            std::fs::write(self.mods.path().join(file), bytes).unwrap();
        }

        /// A mod `id` in the file `file`, changing `pieces` as
        /// [`mod_changing`] does.
        fn put_mod(&self, file: &str, id: &str, pieces: &[(&str, usize, Claim, u8)]) {
            self.put(file, &mod_changing(&self.game, id, pieces));
        }

        /// Saves the list: each (id, file) switched on, top to bottom.
        fn list(&self, entries: &[(&str, &str)]) {
            self.save(entries.iter().map(|(id, file)| entry(id, file)).collect());
        }

        fn save(&self, mods: Vec<Entry>) {
            Order { mods }.save(self.mods.path()).unwrap();
        }

        /// Loads as a loader with no capability.
        fn load(&self) -> Session {
            load(
                self.mods.path(),
                &self.folder(),
                &Capabilities::none(),
                &NoExtension,
            )
        }

        /// The fingerprint of the check of the mod in `file`.
        fn fit(&self, file: &str) -> String {
            let m = Mod::open(&self.mods.path().join(file)).unwrap();
            check(&m, &self.folder(), &Capabilities::none(), &NoExtension).fingerprint()
        }

        /// The edit `edit` of chunk `chunk` of the mod in `file`.
        fn edit(&self, file: &str, chunk: usize, edit: usize) -> Vec<u8> {
            Mod::open(&self.mods.path().join(file))
                .unwrap()
                .edit(chunk, edit)
        }
    }

    fn id(text: &str) -> ModId {
        ModId::parse(text).unwrap()
    }

    fn entry(text: &str, file: &str) -> Entry {
        Entry {
            id: id(text),
            source: order::Source::File(file.into()),
            enabled: true,
            if_other_files: None,
            answered_for: None,
        }
    }

    /// The first row for the file `file`.
    fn row<'a>(session: &'a Session, file: &str) -> &'a ModReport {
        session
            .report
            .mods
            .iter()
            .find(|row| row.file == file)
            .unwrap_or_else(|| panic!("no row for {file}: {:#?}", session.report))
    }

    fn piece<'a>(row: &'a ModReport, name: &str) -> &'a PieceStatus {
        &row.pieces
            .iter()
            .find(|piece| piece.name == name)
            .unwrap_or_else(|| panic!("no piece {name} in {row:#?}"))
            .status
    }

    fn beaten(by: &str, piece: &str, intended: bool) -> PieceStatus {
        PieceStatus::BeatenBy {
            mod_id: id(by),
            mod_name: format!("Test mod {by}"),
            piece: piece.into(),
            piece_label: piece.into(),
            intended,
            holds_only: false,
        }
    }

    /// Beaten by the piece `piece` of the mod `by`, whose every claim on
    /// the shared bytes is a hold; not intended.
    fn held(by: &str, piece: &str) -> PieceStatus {
        PieceStatus::BeatenBy {
            mod_id: id(by),
            mod_name: format!("Test mod {by}"),
            piece: piece.into(),
            piece_label: piece.into(),
            intended: false,
            holds_only: true,
        }
    }

    /// The (mod id, piece) of each edit of the patch of chunk `n`, top to
    /// bottom; empty when there is no such patch.
    fn edits_at(session: &Session, game: &Game, n: usize) -> Vec<(String, String)> {
        let (at, _) = game.chunk(n);
        session
            .patches(&at.file)
            .iter()
            .filter(|patch| patch.offset == at.offset)
            .flat_map(|patch| &patch.edits)
            .map(|edit| (edit.mod_id.to_string(), edit.piece.clone()))
            .collect()
    }

    fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    fn statuses(session: &Session) -> Vec<(String, ModStatus)> {
        session
            .report
            .mods
            .iter()
            .map(|row| (row.file.clone(), row.status.clone()))
            .collect()
    }

    fn zlib(plain: &[u8]) -> Vec<u8> {
        let mut buf = vec![0u8; zlib_rs::compress_bound(plain.len())];
        let (packed, rc) = zlib_rs::compress_slice(&mut buf, plain, zlib_rs::DeflateConfig::new(6));
        assert_eq!(rc, zlib_rs::ReturnCode::Ok);
        packed.to_vec()
    }

    /// Writes over chunk 2 of the game's file a zlib stream of 4096 bytes
    /// of 0x55, zero-padded to the chunk's source size.
    fn change_chunk_2(game: &Game) {
        let (at, _) = game.chunk(2);
        let mut other = zlib(&[0x55; 4096]);
        assert!(other.len() <= at.source_size as usize);
        other.resize(at.source_size as usize, 0);
        let path = game.path().join(&at.file);
        let mut file = std::fs::read(&path).unwrap();
        file[at.offset as usize..][..other.len()].copy_from_slice(&other);
        std::fs::write(&path, file).unwrap();
    }

    /// A mod `id` with the piece "tail" claiming `claim` of chunk 2 as
    /// [`change_chunk_2`] leaves it.
    fn mod_for_changed_chunk_2(game: &Game, id: &str, claim: Claim) -> Vec<u8> {
        let (at, _) = game.chunk(2);
        let original = vec![0x55; 4096];
        let mut replacement = original.clone();
        replacement[claim.start as usize..claim.end as usize].fill(9);
        let mut builder = Builder::new(manifest(id));
        builder.piece("tail", "tail");
        builder
            .chunk(at, &original, &replacement, &[("tail", vec![claim])])
            .unwrap();
        builder.finish().unwrap()
    }

    /// The A and B of the mix: A changes body, ears and tail in chunks 0,
    /// 1 and 2; B changes the same bytes of the tail.
    fn mix(s: &Setup) {
        s.put_mod(
            "a.larp",
            "test.a",
            &[
                ("body", 0, 0..100, 1),
                ("ears", 1, 0..100, 2),
                ("tail", 2, 0..100, 3),
            ],
        );
        s.put_mod("b.larp", "test.b", &[("tail", 2, 0..100, 4)]);
    }

    #[test]
    fn a_body_ears_tail_mod_above_a_tail_mod_gives_the_mix() {
        let s = Setup::new();
        mix(&s);
        s.list(&[("test.a", "a.larp"), ("test.b", "b.larp")]);
        let session = s.load();

        assert_eq!(edits_at(&session, &s.game, 0), pairs(&[("test.a", "body")]));
        assert_eq!(edits_at(&session, &s.game, 1), pairs(&[("test.a", "ears")]));
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[("test.b", "tail")]));
        let patches = session.patches("packs.bin");
        assert_eq!(patches.len(), 3);
        for (n, patch) in patches.iter().enumerate() {
            let (at, decoded) = s.game.chunk(n);
            assert_eq!(
                (
                    patch.file_size,
                    patch.offset,
                    patch.source_size,
                    patch.decoded_size
                ),
                (
                    at.file_size,
                    at.offset,
                    at.source_size,
                    decoded.len() as u32
                )
            );
            assert_eq!(
                patch.source,
                Source::Game {
                    original: *blake3::hash(&decoded).as_bytes()
                }
            );
        }
        assert_eq!(patches[0].edits[0].data, s.edit("a.larp", 0, 0));
        assert_eq!(patches[2].edits[0].data, s.edit("b.larp", 0, 0));
        assert!(session.patches("other.bin").is_empty());

        let a = row(&session, "a.larp");
        assert_eq!(a.status, ModStatus::UsedInPart);
        assert_eq!(a.id, Some(id("test.a")));
        assert_eq!(a.name, "Test mod test.a");
        assert!(a.listed);
        assert_eq!(piece(a, "body"), &PieceStatus::Used);
        assert_eq!(piece(a, "ears"), &PieceStatus::Used);
        assert_eq!(piece(a, "tail"), &beaten("test.b", "tail", false));
        let b = row(&session, "b.larp");
        assert_eq!(b.status, ModStatus::Used);
        assert_eq!(piece(b, "tail"), &PieceStatus::Used);
        assert_eq!(statuses(&session).len(), 2);
    }

    #[test]
    fn sentences_read_as_the_plan_fixes_them() {
        let s = Setup::new();
        mix(&s);
        s.list(&[("test.a", "a.larp"), ("test.b", "b.larp")]);
        assert_eq!(
            s.load().report.sentences(),
            [
                "Mods, top to bottom; lower wins.",
                "\"Test mod test.a\": used in part.",
                "  its \"tail\" is not used: \"Test mod test.b\" is lower in your list and changes the \
                 same thing (\"tail\").",
                "\"Test mod test.b\": used.",
            ]
        );
    }

    #[test]
    fn swapping_the_order_swaps_the_winner() {
        let s = Setup::new();
        mix(&s);
        s.list(&[("test.b", "b.larp"), ("test.a", "a.larp")]);
        let session = s.load();
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[("test.a", "tail")]));
        assert_eq!(row(&session, "a.larp").status, ModStatus::Used);
        let b = row(&session, "b.larp");
        assert_eq!(b.status, ModStatus::DoingNothing);
        assert_eq!(piece(b, "tail"), &beaten("test.a", "tail", false));
        assert_eq!(session.report.mods[0].file, "b.larp");
    }

    #[test]
    fn two_pieces_in_one_chunk_with_separate_claims_both_apply() {
        let s = Setup::new();
        s.put_mod("a.larp", "test.a", &[("tail", 3, 0..100, 1)]);
        s.put_mod("b.larp", "test.b", &[("gloves", 3, 200..300, 2)]);
        s.list(&[("test.a", "a.larp"), ("test.b", "b.larp")]);
        let session = s.load();
        assert_eq!(session.patches("packs.bin").len(), 1);
        assert_eq!(
            edits_at(&session, &s.game, 3),
            pairs(&[("test.a", "tail"), ("test.b", "gloves")])
        );
        let patch = &session.patches("packs.bin")[0];
        assert_eq!(patch.edits[0].data, s.edit("a.larp", 0, 0));
        assert_eq!(patch.edits[1].data, s.edit("b.larp", 0, 0));
        assert_eq!(row(&session, "a.larp").status, ModStatus::Used);
        assert_eq!(row(&session, "b.larp").status, ModStatus::Used);

        // The other way up, the other order.
        s.list(&[("test.b", "b.larp"), ("test.a", "a.larp")]);
        assert_eq!(
            edits_at(&s.load(), &s.game, 3),
            pairs(&[("test.b", "gloves"), ("test.a", "tail")])
        );
    }

    /// A mod `id` whose piece `tail` writes 0x11 over bytes 0 to 9 of chunk
    /// 0 and holds `claim` of chunk 2, changing none of it. With `ears`, its
    /// piece `ears` writes 0x22 over bytes 300 to 399 of chunk 2 too.
    fn mod_holding(game: &Game, id: &str, claim: Claim, ears: bool) -> Vec<u8> {
        mod_holding_with(game, id, (0, 0..10), claim, ears)
    }

    /// [`mod_holding`] with the tail's edit, 0x11, over `edit.1` of chunk
    /// `edit.0` in place of bytes 0 to 9 of chunk 0.
    fn mod_holding_with(
        game: &Game,
        id: &str,
        edit: (usize, Claim),
        claim: Claim,
        ears: bool,
    ) -> Vec<u8> {
        let (at, original) = game.chunk(edit.0);
        let mut replacement = original.clone();
        replacement[edit.1.start as usize..edit.1.end as usize].fill(0x11);
        let mut builder = Builder::new(manifest(id));
        builder.piece("tail", "tail");
        builder.piece("ears", "ears");
        builder
            .chunk(at, &original, &replacement, &[("tail", vec![edit.1])])
            .unwrap();
        let (at, original) = game.chunk(2);
        if ears {
            let mut replacement = original.clone();
            replacement[300..400].fill(0x22);
            builder
                .chunk(
                    at.clone(),
                    &original,
                    &replacement,
                    &[("ears", vec![300..400])],
                )
                .unwrap();
        }
        builder.hold(at, &original, "tail", &[claim]).unwrap();
        builder.finish().unwrap()
    }

    #[test]
    fn a_hold_and_an_edit_of_the_same_bytes_overlap_and_the_lower_wins() {
        let s = Setup::new();
        s.put("a.larp", &mod_holding(&s.game, "test.a", 0..100, false));
        s.put_mod("b.larp", "test.b", &[("tail", 2, 50..60, 4)]);

        // The edit lower: the piece that holds is beaten, whole.
        s.list(&[("test.a", "a.larp"), ("test.b", "b.larp")]);
        let session = s.load();
        assert_eq!(
            piece(row(&session, "a.larp"), "tail"),
            &beaten("test.b", "tail", false)
        );
        assert_eq!(row(&session, "a.larp").status, ModStatus::DoingNothing);
        assert_eq!(edits_at(&session, &s.game, 0), pairs(&[]));
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[("test.b", "tail")]));

        // The hold lower: the edit's piece is beaten, and the request that
        // only a hold claims has no patch.
        s.list(&[("test.b", "b.larp"), ("test.a", "a.larp")]);
        let session = s.load();
        assert_eq!(
            piece(row(&session, "b.larp"), "tail"),
            &held("test.a", "tail")
        );
        assert_eq!(row(&session, "a.larp").status, ModStatus::Used);
        assert_eq!(edits_at(&session, &s.game, 0), pairs(&[("test.a", "tail")]));
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[]));
        let patches = session.patches("packs.bin");
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].offset, s.game.chunk(0).0.offset);
    }

    #[test]
    fn a_hold_and_an_edit_of_other_bytes_of_one_request_are_both_used() {
        let s = Setup::new();
        s.put("a.larp", &mod_holding(&s.game, "test.a", 0..100, false));
        s.put_mod("b.larp", "test.b", &[("gloves", 2, 100..200, 2)]);
        for list in [
            [("test.a", "a.larp"), ("test.b", "b.larp")],
            [("test.b", "b.larp"), ("test.a", "a.larp")],
        ] {
            s.list(&list);
            let session = s.load();
            assert_eq!(row(&session, "a.larp").status, ModStatus::Used);
            assert_eq!(row(&session, "b.larp").status, ModStatus::Used);
            // The hold is not applied: the request's patch is the edit alone.
            assert_eq!(
                edits_at(&session, &s.game, 2),
                pairs(&[("test.b", "gloves")])
            );
            assert_eq!(
                patch_at(&session, &s.game, 2).edits[0].data,
                s.edit("b.larp", 0, 0)
            );
        }
    }

    #[test]
    fn a_patch_of_one_edit_and_one_hold_has_one_applied() {
        let s = Setup::new();
        s.put("a.larp", &mod_holding(&s.game, "test.a", 0..100, true));
        s.list(&[("test.a", "a.larp")]);
        let session = s.load();
        assert_eq!(row(&session, "a.larp").status, ModStatus::Used);
        let patch = patch_at(&session, &s.game, 2);
        assert_eq!(patch.edits.len(), 1);
        assert_eq!(patch.edits[0].piece, "ears");
        assert_eq!(patch.edits[0].data, s.edit("a.larp", 1, 0));

        // A mod above whose edit shares a byte with the hold is beaten by
        // it, though the hold's mod has an edit in the same request.
        s.put_mod("b.larp", "test.b", &[("tail", 2, 90..110, 4)]);
        s.list(&[("test.b", "b.larp"), ("test.a", "a.larp")]);
        let session = s.load();
        assert_eq!(
            piece(row(&session, "b.larp"), "tail"),
            &held("test.a", "tail")
        );
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[("test.a", "ears")]));
    }

    #[test]
    fn two_mods_holding_the_same_bytes_overlap_and_the_lower_wins() {
        let s = Setup::new();
        // Each edits its own bytes elsewhere; only the holds share bytes.
        s.put(
            "a.larp",
            &mod_holding_with(&s.game, "test.a", (0, 0..10), 0..100, false),
        );
        s.put(
            "b.larp",
            &mod_holding_with(&s.game, "test.b", (1, 0..10), 50..150, false),
        );
        for (upper, lower) in [("a", "b"), ("b", "a")] {
            let (upper_id, lower_id) = (format!("test.{upper}"), format!("test.{lower}"));
            let (upper_file, lower_file) = (format!("{upper}.larp"), format!("{lower}.larp"));
            s.list(&[(&upper_id, &upper_file), (&lower_id, &lower_file)]);
            let session = s.load();
            assert_eq!(
                piece(row(&session, &upper_file), "tail"),
                &held(&lower_id, "tail")
            );
            assert_eq!(row(&session, &lower_file).status, ModStatus::Used);
            assert_eq!(edits_at(&session, &s.game, 2), pairs(&[]));
        }
        // Holds that only touch do not overlap.
        s.put(
            "b.larp",
            &mod_holding_with(&s.game, "test.b", (1, 0..10), 100..150, false),
        );
        s.list(&[("test.a", "a.larp"), ("test.b", "b.larp")]);
        let session = s.load();
        assert_eq!(row(&session, "a.larp").status, ModStatus::Used);
        assert_eq!(row(&session, "b.larp").status, ModStatus::Used);
    }

    #[test]
    fn a_hold_and_an_edit_of_the_same_request_read_another_way_overlap() {
        let s = Setup::new();
        // The hold claims bytes 0 to 99 of chunk 2; the other mod grows chunk
        // 2 and claims bytes 4000 on: no claim shares a byte, but the two
        // chunks are two requests on the same bytes of the file.
        s.put("a.larp", &mod_holding(&s.game, "test.a", 0..100, false));
        s.put(
            "b.larp",
            &crate::testkit::mod_growing(&s.game, "test.b", 2, 64, 9, false),
        );
        s.list(&[("test.a", "a.larp"), ("test.b", "b.larp")]);
        let session = load_reference(&s);
        assert_eq!(
            piece(row(&session, "a.larp"), "tail"),
            &beaten("test.b", "tail", false)
        );
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[("test.b", "tail")]));
        s.list(&[("test.b", "b.larp"), ("test.a", "a.larp")]);
        let session = load_reference(&s);
        assert_eq!(
            piece(row(&session, "b.larp"), "tail"),
            &held("test.a", "tail")
        );
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[]));
    }

    #[test]
    fn claims_that_touch_only_at_an_end_do_not_overlap() {
        let s = Setup::new();
        s.put_mod("a.larp", "test.a", &[("tail", 3, 0..100, 1)]);
        s.put_mod("b.larp", "test.b", &[("gloves", 3, 100..200, 2)]);
        s.list(&[("test.a", "a.larp"), ("test.b", "b.larp")]);
        let session = s.load();
        assert_eq!(
            edits_at(&session, &s.game, 3),
            pairs(&[("test.a", "tail"), ("test.b", "gloves")])
        );

        // One byte more and they do.
        s.put_mod("b.larp", "test.b", &[("gloves", 3, 99..200, 2)]);
        let session = s.load();
        assert_eq!(
            edits_at(&session, &s.game, 3),
            pairs(&[("test.b", "gloves")])
        );
        assert_eq!(row(&session, "a.larp").status, ModStatus::DoingNothing);
    }

    #[test]
    fn a_mod_that_lost_everything_is_doing_nothing() {
        let s = Setup::new();
        s.put_mod(
            "a.larp",
            "test.a",
            &[("tail", 2, 0..100, 1), ("ears", 1, 0..10, 2)],
        );
        s.put_mod(
            "b.larp",
            "test.b",
            &[("tail", 2, 50..60, 3), ("head", 1, 5..6, 4)],
        );
        s.list(&[("test.a", "a.larp"), ("test.b", "b.larp")]);
        let session = s.load();
        let a = row(&session, "a.larp");
        assert_eq!(a.status, ModStatus::DoingNothing);
        assert_eq!(piece(a, "tail"), &beaten("test.b", "tail", false));
        assert_eq!(piece(a, "ears"), &beaten("test.b", "head", false));
        assert_eq!(row(&session, "b.larp").status, ModStatus::Used);
        assert!(
            session.report.sentences().contains(
                &"\"Test mod test.a\": doing nothing, because every piece it changes is taken by a \
                  mod lower in your list."
                    .to_string()
            ),
            "{:#?}",
            session.report.sentences()
        );
    }

    #[test]
    fn a_declared_overlap_is_reported_as_intended() {
        for (upper, lower) in [(vec!["test.b"], vec![]), (vec![], vec!["test.a"])] {
            let s = Setup::new();
            let mut a = manifest("test.a");
            a.overlaps = upper.iter().map(|text| id(text)).collect();
            let mut b = manifest("test.b");
            b.overlaps = lower.iter().map(|text| id(text)).collect();
            s.put(
                "a.larp",
                &mod_made_of(&s.game, a, &[("tail", 2, 0..100, 1)]),
            );
            s.put(
                "b.larp",
                &mod_made_of(&s.game, b, &[("tail", 2, 0..100, 2)]),
            );
            s.list(&[("test.a", "a.larp"), ("test.b", "b.larp")]);
            let session = s.load();
            assert_eq!(
                piece(row(&session, "a.larp"), "tail"),
                &beaten("test.b", "tail", true)
            );
            assert!(
                session.report.sentences().contains(
                    &"  its \"tail\" is not used: \"Test mod test.b\" is lower in your list and changes \
                      the same thing (\"tail\"). This is expected: the mods say they are meant to \
                      overlap."
                        .to_string()
                ),
                "{:#?}",
                session.report.sentences()
            );
        }
    }

    /// The number of the first winner an edit of `chunk` claiming `claims`
    /// would overlap, as [`met`] finds them, if any.
    fn overlap(taking: &Taking<'_>, chunk: &Chunk, claims: &[Claim]) -> Option<usize> {
        met(taking, chunk, claims)
            .first()
            .map(|&(winner, _)| winner)
    }

    /// Two mods can hardly both fit one request read two ways, so this is
    /// tested on the walk's own record of a request.
    #[test]
    fn one_request_named_with_two_decodings_overlaps() {
        let chunk = |decoding| Chunk {
            file: "packs.bin".into(),
            file_size: 1000,
            offset: 0,
            source_size: 64,
            decoded_size: 64,
            grown_size: None,
            decoding,
            source: Source::Game { original: [7; 32] },
            edits: Vec::new(),
            made: None,
        };
        let taken = Taken {
            file_size: 1000,
            source_size: 64,
            decoded_size: 64,
            grown_size: None,
            decoding: Decoding::Stored,
            source: Source::Game { original: [7; 32] },
            made: None,
            claims: BTreeMap::from([(0, (8, 3, false))]),
            edits: Vec::new(),
        };
        let taking: Taking<'_> = HashMap::from([("packs.bin", BTreeMap::from([(0, taken)]))]);
        // The same request read the same way: only claims decide.
        assert_eq!(overlap(&taking, &chunk(Decoding::Stored), &[16..24]), None);
        assert_eq!(
            overlap(&taking, &chunk(Decoding::Stored), &[4..12]),
            Some(3)
        );
        // Read another way, it is another request on the same bytes.
        assert_eq!(
            overlap(&taking, &chunk(Decoding::Bcpack(1)), &[16..24]),
            Some(3)
        );
        // A `file_size` that differs is a hint, not another request.
        let mut hint = chunk(Decoding::Stored);
        hint.file_size = 2000;
        assert_eq!(overlap(&taking, &hint, &[16..24]), None);
        // Grown, it is another request on the same bytes too.
        let mut grown = chunk(Decoding::Stored);
        grown.grown_size = Some(80);
        assert_eq!(overlap(&taking, &grown, &[16..24]), Some(3));
        // Appended, it is never the same chunk as one of the game's bytes.
        let mut appended = chunk(Decoding::Stored);
        appended.source = Source::Appended { after: 0 };
        assert_eq!(overlap(&taking, &appended, &[16..24]), Some(3));
    }

    /// Two appended chunks are the same chunk by `file`, `offset`,
    /// `source_size` and `after` (standard, section 11.3).
    #[test]
    fn appended_chunks_are_the_same_chunk_by_their_place_size_and_after() {
        let chunk = |source_size: u32, after: u64| Chunk {
            file: "packs.bin".into(),
            file_size: after,
            offset: 1000,
            source_size,
            decoded_size: source_size,
            grown_size: None,
            decoding: Decoding::Stored,
            source: Source::Appended { after },
            edits: Vec::new(),
            made: None,
        };
        let taken = Taken {
            file_size: 1000,
            source_size: 64,
            decoded_size: 64,
            grown_size: None,
            decoding: Decoding::Stored,
            source: Source::Appended { after: 1000 },
            made: None,
            claims: BTreeMap::from([(0, (8, 3, false))]),
            edits: Vec::new(),
        };
        assert!(taken.same(&chunk(64, 1000)));
        assert!(!taken.same(&chunk(64, 999)));
        assert!(!taken.same(&chunk(65, 1000)));
        let taking: Taking<'_> = HashMap::from([("packs.bin", BTreeMap::from([(1000, taken)]))]);
        // The same chunk: only claims decide (an index never gives two
        // edits of one appended chunk claims apart, but the walk would).
        assert_eq!(overlap(&taking, &chunk(64, 1000), &[16..24]), None);
        assert_eq!(overlap(&taking, &chunk(64, 1000), &[0..64]), Some(3));
        // Made for another length: another chunk on the same place.
        assert_eq!(overlap(&taking, &chunk(64, 999), &[16..24]), Some(3));
    }

    #[test]
    fn chunks_that_share_file_bytes_without_being_one_request_overlap() {
        // A stored file, so requests of any shape decode and fit.
        let s = Setup::new();
        let loose: Vec<u8> = (0..1024u32).map(|i| (i * 7) as u8).collect();
        std::fs::write(s.game.path().join("loose.bin"), &loose).unwrap();
        let stored = |id: &str, offset: u32, size: u32, claim: Claim| {
            let at = ChunkAt {
                file: "loose.bin".into(),
                file_size: loose.len() as u64,
                offset: u64::from(offset),
                source_size: size,
                decoding: Decoding::Stored,
            };
            let original = loose[offset as usize..][..size as usize].to_vec();
            let mut replacement = original.clone();
            for byte in &mut replacement[claim.start as usize..claim.end as usize] {
                *byte = !*byte;
            }
            let mut builder = Builder::new(manifest(id));
            builder.piece("p", "p");
            builder
                .chunk(at, &original, &replacement, &[("p", vec![claim])])
                .unwrap();
            builder.finish().unwrap()
        };

        // Bytes 100 to 200 of the file are in both requests, though the
        // claims, counted in each decoded chunk, are apart.
        s.put("a.larp", &stored("test.a", 0, 200, 0..10));
        s.put("b.larp", &stored("test.b", 100, 200, 150..160));
        // Right after B's bytes: shares none.
        s.put("c.larp", &stored("test.c", 300, 100, 0..10));
        s.list(&[
            ("test.a", "a.larp"),
            ("test.c", "c.larp"),
            ("test.b", "b.larp"),
        ]);
        let session = s.load();
        assert_eq!(
            piece(row(&session, "a.larp"), "p"),
            &beaten("test.b", "p", false)
        );
        assert_eq!(row(&session, "b.larp").status, ModStatus::Used);
        assert_eq!(row(&session, "c.larp").status, ModStatus::Used);
        let offsets: Vec<u64> = session
            .patches("loose.bin")
            .iter()
            .map(|patch| patch.offset)
            .collect();
        assert_eq!(offsets, [100, 300]);

        // The same start, another size: another request.
        let s2 = Setup::new();
        std::fs::write(s2.game.path().join("loose.bin"), &loose).unwrap();
        s2.put("a.larp", &stored("test.a", 0, 100, 50..60));
        s2.put("b.larp", &stored("test.b", 0, 200, 0..10));
        s2.list(&[("test.a", "a.larp"), ("test.b", "b.larp")]);
        let session = s2.load();
        assert_eq!(
            piece(row(&session, "a.larp"), "p"),
            &beaten("test.b", "p", false)
        );
        assert_eq!(session.patches("loose.bin").len(), 1);
        assert_eq!(session.patches("loose.bin")[0].source_size, 200);
    }

    #[test]
    fn an_unlisted_mod_counts_as_lowest_in_id_order() {
        let s = Setup::new();
        s.put_mod("l.larp", "test.l", &[("tail", 2, 0..100, 1)]);
        // File names in the other order from the ids.
        s.put_mod("a.larp", "test.z", &[("tail", 2, 0..100, 2)]);
        s.put_mod("z.larp", "test.m", &[("tail", 2, 0..100, 3)]);
        s.list(&[("test.l", "l.larp")]);
        let session = s.load();
        let files: Vec<&str> = session
            .report
            .mods
            .iter()
            .map(|row| row.file.as_str())
            .collect();
        assert_eq!(files, ["l.larp", "z.larp", "a.larp"]);
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[("test.z", "tail")]));
        assert!(row(&session, "l.larp").listed);
        let (m, z) = (row(&session, "z.larp"), row(&session, "a.larp"));
        assert!(!m.listed && !z.listed);
        assert_eq!(piece(m, "tail"), &beaten("test.z", "tail", false));
        assert_eq!(z.status, ModStatus::Used);
        let sentences = s.load().report.sentences();
        assert!(
            sentences.contains(
                &"\"Test mod test.z\": used. It is not in your list yet, so it counts as below \
                  every mod in your list."
                    .to_string()
            ),
            "{sentences:#?}"
        );
        assert!(
            sentences.contains(
                &"\"Test mod test.m\": doing nothing, because every piece it changes is taken by a \
                  mod lower in your list. It is not in your list yet, so it counts as below every \
                  mod in your list."
                    .to_string()
            ),
            "{sentences:#?}"
        );
    }

    #[test]
    fn a_switched_off_mod_is_not_used() {
        let s = Setup::new();
        mix(&s);
        let mut b = entry("test.b", "b.larp");
        b.enabled = false;
        s.save(vec![entry("test.a", "a.larp"), b]);
        let session = s.load();
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[("test.a", "tail")]));
        assert_eq!(row(&session, "a.larp").status, ModStatus::Used);
        let b = row(&session, "b.larp");
        assert_eq!(b.status, ModStatus::SwitchedOff);
        assert!(b.listed);
        assert!(
            session
                .report
                .sentences()
                .contains(&"\"Test mod test.b\": switched off in your list.".to_string())
        );
    }

    #[test]
    fn a_mod_made_for_other_files_waits_then_follows_the_answer() {
        let s = Setup::new();
        s.put_mod(
            "a.larp",
            "test.a",
            &[("body", 0, 0..100, 1), ("tail", 2, 0..100, 2)],
        );
        change_chunk_2(&s.game);
        let fit = s.fit("a.larp");
        let answered = |answer: IfOtherFiles, fingerprint: &str| {
            let mut a = entry("test.a", "a.larp");
            a.if_other_files = Some(answer);
            a.answered_for = Some(fingerprint.into());
            s.save(vec![a]);
            s.load()
        };

        // No answer: off, and nothing is patched.
        s.list(&[("test.a", "a.larp")]);
        let session = s.load();
        let a = row(&session, "a.larp");
        assert_eq!(a.status, ModStatus::WaitingForAnswer);
        assert_eq!(a.fit.as_deref(), Some(fit.as_str()));
        assert!(matches!(piece(a, "tail"), PieceStatus::OtherFiles(_)));
        assert!(session.patches("packs.bin").is_empty());
        assert_eq!(
            session.report.sentences()[1],
            "\"Test mod test.a\": off until you decide. It was made for other game files and some \
             of your game files differ (\"tail\"). Decide in the mods window, or with the \
             command larp-mods answer: use the pieces that still fit, or leave it off."
        );

        // Use what fits: the body is used, the tail left out.
        let session = answered(IfOtherFiles::UseWhatFits, &fit);
        let a = row(&session, "a.larp");
        assert_eq!(a.status, ModStatus::UsedInPart);
        assert_eq!(piece(a, "body"), &PieceStatus::Used);
        let PieceStatus::OtherFiles(why) = piece(a, "tail") else {
            panic!("{a:#?}");
        };
        assert!(why.contains("packs.bin"), "{why}");
        assert_eq!(edits_at(&session, &s.game, 0), pairs(&[("test.a", "body")]));
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[]));
        let sentences = session.report.sentences();
        assert_eq!(sentences[1], "\"Test mod test.a\": used in part.");
        assert_eq!(
            sentences[2],
            format!(
                "  its \"tail\" is left out: it was made for other game files ({}).",
                why.trim_end_matches('.')
            )
        );

        // Off.
        let session = answered(IfOtherFiles::Off, &fit);
        assert_eq!(row(&session, "a.larp").status, ModStatus::AnsweredOff);
        assert!(session.patches("packs.bin").is_empty());
        assert_eq!(
            session.report.sentences()[1],
            "\"Test mod test.a\": off, as you chose, because it was made for other game files."
        );

        // An answer for another check result is no answer.
        let stale = blake3::hash(b"another check").to_hex().to_string();
        for answer in [IfOtherFiles::UseWhatFits, IfOtherFiles::Off] {
            let session = answered(answer, &stale);
            assert_eq!(row(&session, "a.larp").status, ModStatus::WaitingForAnswer);
            assert!(session.patches("packs.bin").is_empty());
        }

        // Its manifest's `made_for` is named.
        let mut m = manifest("test.a");
        m.made_for = vec!["1.0.2.1".into(), "1.0.3.0".into()];
        s.put(
            "a.larp",
            &mod_made_of(
                &s.game,
                m,
                &[("body", 0, 0..100, 1), ("tail", 2, 0..100, 2)],
            ),
        );
        s.list(&[("test.a", "a.larp")]);
        assert!(s.load().report.sentences()[1].contains(
            "It was made for \"1.0.2.1\", \"1.0.3.0\" and some of your game files differ"
        ));
    }

    #[test]
    fn a_piece_left_out_gives_the_next_mod_up_its_chance() {
        let s = Setup::new();
        s.put_mod(
            "a.larp",
            "test.a",
            &[("body", 0, 0..100, 1), ("tail", 2, 0..100, 2)],
        );
        change_chunk_2(&s.game);
        s.put(
            "c.larp",
            &mod_for_changed_chunk_2(&s.game, "test.c", 50..60),
        );
        let mut a = entry("test.a", "a.larp");
        a.if_other_files = Some(IfOtherFiles::UseWhatFits);
        a.answered_for = Some(s.fit("a.larp"));
        s.save(vec![entry("test.c", "c.larp"), a]);
        let session = s.load();
        assert_eq!(row(&session, "c.larp").status, ModStatus::Used);
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[("test.c", "tail")]));
        assert_eq!(edits_at(&session, &s.game, 0), pairs(&[("test.a", "body")]));
    }

    #[test]
    fn a_piece_the_loader_lacks_a_capability_for_gives_the_next_mod_up_its_chance() {
        let s = Setup::new();
        // The lower mod's tail needs `x-test` and overlaps the upper mod's.
        s.put_mod("upper.larp", "test.upper", &[("tail", 2, 0..100, 1)]);
        s.put(
            "lower.larp",
            &mod_needing(
                &s.game,
                "test.lower",
                &[("tail", 2, 50..60, 2), ("body", 0, 0..10, 3)],
                &[("tail", &["x-test"])],
            ),
        );
        s.list(&[("test.upper", "upper.larp"), ("test.lower", "lower.larp")]);

        // A loader that has it: the lower mod's tail wins.
        let session = load(
            s.mods.path(),
            &s.folder(),
            &Capabilities::of(&["x-test"]),
            &NoExtension,
        );
        assert_eq!(
            edits_at(&session, &s.game, 2),
            pairs(&[("test.lower", "tail")])
        );
        assert_eq!(row(&session, "upper.larp").status, ModStatus::DoingNothing);
        let lower = row(&session, "lower.larp");
        assert_eq!(lower.status, ModStatus::Used);
        let has = lower.fit.clone().unwrap();

        // A loader that lacks it: the tail is left out before any overlap
        // is weighed, so the upper mod's tail is used; the mod is not held
        // off, and its fingerprint is the one of every piece fitting.
        let session = s.load();
        assert_eq!(
            edits_at(&session, &s.game, 2),
            pairs(&[("test.upper", "tail")])
        );
        assert_eq!(
            edits_at(&session, &s.game, 0),
            pairs(&[("test.lower", "body")])
        );
        assert_eq!(row(&session, "upper.larp").status, ModStatus::Used);
        let lower = row(&session, "lower.larp");
        assert_eq!(lower.status, ModStatus::UsedInPart);
        assert_eq!(piece(lower, "tail"), &PieceStatus::Lacks("x-test".into()));
        assert_eq!(piece(lower, "body"), &PieceStatus::Used);
        assert_eq!(lower.fit.as_ref(), Some(&has));
        assert!(!session.report.needs_player());
        assert!(
            session.report.sentences().contains(
                &"  its \"tail\" is left out: it needs \"x-test\", which this loader does not \
                  have."
                    .to_owned()
            ),
            "{:#?}",
            session.report.sentences()
        );
        let table: toml::Table = toml::from_str(&session.report.to_toml()).unwrap();
        let tail = &table["mod"].as_array().unwrap()[1]["piece"]
            .as_array()
            .unwrap()[0];
        assert_eq!(tail["name"].as_str(), Some("tail"));
        assert_eq!(tail["status"].as_str(), Some("lacks"));
        assert_eq!(tail["lacks"].as_str(), Some("x-test"));
        assert!(tail.get("needs").is_none());
    }

    #[test]
    fn a_mod_whose_every_piece_lacks_is_doing_nothing_and_says_why() {
        let s = Setup::new();
        s.put(
            "a.larp",
            &mod_needing(
                &s.game,
                "test.a",
                &[("tail", 2, 50..60, 2)],
                &[("tail", &["x-test"])],
            ),
        );
        s.list(&[("test.a", "a.larp")]);
        let session = s.load();
        assert_eq!(row(&session, "a.larp").status, ModStatus::DoingNothing);
        assert_eq!(
            session.report.sentences()[1..],
            [
                "\"Test mod test.a\": doing nothing, because this loader cannot do what its pieces \
                 need.",
                "  its \"tail\" is left out: it needs \"x-test\", which this loader does not have.",
            ]
        );
    }

    /// Loads as the reference loader, which has `grow`.
    fn load_reference(s: &Setup) -> Session {
        load(
            s.mods.path(),
            &s.folder(),
            &Capabilities::reference(),
            &NoExtension,
        )
    }

    /// The patch of chunk `n`.
    fn patch_at<'a>(session: &'a Session, game: &Game, n: usize) -> &'a Patch {
        let (at, _) = game.chunk(n);
        session
            .patches(&at.file)
            .iter()
            .find(|patch| patch.offset == at.offset)
            .unwrap_or_else(|| panic!("no patch of chunk {n}"))
    }

    /// A mod `id` with a chunk decoded as "stored": `size` bytes of
    /// packs.bin from `offset`, read as they lie, of which the piece `piece`
    /// flips the bytes `claim`. With `grow_to`, the piece `tail`, which
    /// needs `grow`, also grows the chunk to that size, claiming every new
    /// byte and leaving them zero but the last, 0xAA.
    fn stored_mod(
        s: &Setup,
        id: &str,
        piece: &str,
        (offset, size): (u64, u32),
        claim: Claim,
        grow_to: Option<u32>,
    ) -> Vec<u8> {
        let file = std::fs::read(s.game.path().join("packs.bin")).unwrap();
        let (at, _) = s.game.chunk(0);
        let at = ChunkAt {
            offset,
            source_size: size,
            decoding: Decoding::Stored,
            ..at
        };
        let original = file[offset as usize..][..size as usize].to_vec();
        let mut replacement = original.clone();
        for byte in &mut replacement[claim.start as usize..claim.end as usize] {
            *byte = !*byte;
        }
        let mut builder = Builder::new(manifest(id));
        builder.piece(piece, piece);
        let mut owners = vec![(piece, vec![claim])];
        if let Some(grown) = grow_to {
            replacement.resize(grown as usize, 0);
            replacement[grown as usize - 1] = 0xaa;
            builder.piece_needing("tail", "tail", &[crate::GROW]);
            owners.push(("tail", vec![size..grown]));
        }
        builder.chunk(at, &original, &replacement, &owners).unwrap();
        builder.finish().unwrap()
    }

    #[test]
    fn a_patch_is_plain_when_stored_of_the_game_s_bytes_and_not_grown() {
        let stored = Patch {
            file_size: 1000,
            offset: 0,
            source_size: 64,
            decoded_size: 64,
            decoding: Decoding::Stored,
            grown_size: None,
            source: Source::Game { original: [7; 32] },
            edits: Vec::new(),
            made: None,
        };
        assert!(stored.plain());
        for other in [
            Patch {
                decoding: Decoding::Zlib,
                ..stored.clone()
            },
            Patch {
                decoding: Decoding::Bcpack(1),
                ..stored.clone()
            },
            Patch {
                decoding: Decoding::Extension(crate::testkit::extension_name()),
                ..stored.clone()
            },
            Patch {
                grown_size: Some(80),
                ..stored.clone()
            },
            Patch {
                source: Source::Appended { after: 0 },
                ..stored.clone()
            },
        ] {
            assert!(!other.plain(), "{other:?}");
        }
    }

    /// Section 11.3: "Plain chunks (section 7.3) are walked as any chunk:
    /// two of different mods are the same chunk only by the keys above, and
    /// their pieces overlap when the two share a byte of the file; plain
    /// chunks that share none do not overlap, even where one request holds
    /// them both." A's and B's chunks touch, so one request could hold both:
    /// both are used, each its own plain patch. C's shares a byte with each,
    /// and is beaten.
    #[test]
    fn plain_chunks_one_request_could_hold_are_walked_as_any_chunk() {
        let s = Setup::new();
        let (last, _) = s.game.chunk(3);
        let o = last.offset;
        s.put(
            "a.larp",
            &stored_mod(&s, "test.a", "head", (o, 64), 8..16, None),
        );
        s.put(
            "b.larp",
            &stored_mod(&s, "test.b", "tail", (o + 64, 32), 0..8, None),
        );
        s.put(
            "c.larp",
            &stored_mod(&s, "test.c", "horn", (o + 63, 8), 0..8, None),
        );
        s.list(&[
            ("test.c", "c.larp"),
            ("test.a", "a.larp"),
            ("test.b", "b.larp"),
        ]);
        let session = s.load();
        assert_eq!(row(&session, "a.larp").status, ModStatus::Used);
        assert_eq!(row(&session, "b.larp").status, ModStatus::Used);
        assert_eq!(row(&session, "c.larp").status, ModStatus::DoingNothing);
        let places: Vec<(u64, u32, bool)> = session
            .patches("packs.bin")
            .iter()
            .map(|patch| (patch.offset, patch.source_size, patch.plain()))
            .collect();
        assert_eq!(places, [(o, 64, true), (o + 64, 32, true)]);
    }

    /// Section 7.3: a stored chunk is plain "unless a loader grows it: a
    /// loader grows a chunk only when the walk of section 11.3 uses the
    /// piece that grows it." With `grow`, the patch is grown and so one
    /// request; without, the tail is left out and the patch is plain.
    #[test]
    fn a_stored_chunk_is_plain_unless_the_loader_grows_it() {
        let s = Setup::new();
        let (last, _) = s.game.chunk(3);
        s.put(
            "a.larp",
            &stored_mod(&s, "test.a", "head", (last.offset, 64), 8..16, Some(80)),
        );
        s.list(&[("test.a", "a.larp")]);
        let patch = |session: &Session| -> Patch {
            let patches = session.patches("packs.bin");
            assert_eq!(patches.len(), 1);
            (*patches[0]).clone()
        };
        let grown = patch(&load_reference(&s));
        assert_eq!(grown.grown_size, Some(80));
        assert!(!grown.plain());
        let session = s.load();
        assert_eq!(
            piece(row(&session, "a.larp"), "tail"),
            &PieceStatus::Lacks("grow".into())
        );
        let ungrown = patch(&session);
        assert_eq!(ungrown.grown_size, None);
        assert!(ungrown.plain());
    }

    #[test]
    fn a_grown_chunk_s_patch_gives_its_size_and_the_edit_that_grows() {
        let s = Setup::new();
        s.put(
            "grown.larp",
            &crate::testkit::mod_growing(&s.game, "test.grown", 0, 100, 0xaa, true),
        );
        s.put_mod("plain.larp", "test.plain", &[("body", 1, 0..10, 1)]);
        s.list(&[("test.grown", "grown.larp"), ("test.plain", "plain.larp")]);
        let session = load_reference(&s);
        assert_eq!(row(&session, "grown.larp").status, ModStatus::Used);
        let patch = patch_at(&session, &s.game, 0);
        assert_eq!((patch.decoded_size, patch.grown_size), (4096, Some(4196)));
        let edits: Vec<(&str, bool)> = patch
            .edits
            .iter()
            .map(|edit| (edit.piece.as_str(), edit.grows))
            .collect();
        assert_eq!(edits, [("tail", true), ("ears", false)]);
        // A chunk that does not grow says so.
        let plain = patch_at(&session, &s.game, 1);
        assert_eq!(plain.grown_size, None);
        assert!(plain.edits.iter().all(|edit| !edit.grows));

        // The game's bytes, then zeros, with the used edits: the new bytes.
        let (_, original) = s.game.chunk(0);
        let mut out = original;
        out.resize(4196, 0);
        for edit in &patch.edits {
            crate::edit::apply(&edit.data, &mut out).unwrap();
        }
        let mut want = crate::testkit::grown(0, 100, 0xaa);
        want[..100].fill(0xaa);
        assert_eq!(out, want);

        // A loader without `grow` leaves the tail out, and uses the rest.
        let session = s.load();
        let grown = row(&session, "grown.larp");
        assert_eq!(grown.status, ModStatus::UsedInPart);
        assert_eq!(piece(grown, "tail"), &PieceStatus::Lacks("grow".into()));
        let patch = patch_at(&session, &s.game, 0);
        assert_eq!(patch.grown_size, None);
        assert_eq!(
            edits_at(&session, &s.game, 0),
            pairs(&[("test.grown", "ears")])
        );
    }

    #[test]
    fn two_mods_growing_one_chunk_overlap_and_the_lower_wins() {
        let s = Setup::new();
        let growing = |id: &str, by: u32, byte: u8| {
            crate::testkit::mod_growing(&s.game, id, 0, by, byte, false)
        };
        // The same growth: the same chunk, whose claims overlap.
        s.put("upper.larp", &growing("test.upper", 100, 1));
        s.put("lower.larp", &growing("test.lower", 100, 2));
        s.list(&[("test.upper", "upper.larp"), ("test.lower", "lower.larp")]);
        let session = load_reference(&s);
        assert_eq!(
            piece(row(&session, "upper.larp"), "tail"),
            &beaten("test.lower", "tail", false)
        );
        assert_eq!(row(&session, "lower.larp").status, ModStatus::Used);
        assert_eq!(
            edits_at(&session, &s.game, 0),
            pairs(&[("test.lower", "tail")])
        );
        assert_eq!(patch_at(&session, &s.game, 0).grown_size, Some(4196));

        // Grown to another size: another chunk on the same bytes.
        s.put("upper.larp", &growing("test.upper", 200, 1));
        let session = load_reference(&s);
        assert_eq!(
            piece(row(&session, "upper.larp"), "tail"),
            &beaten("test.lower", "tail", false)
        );
        assert_eq!(patch_at(&session, &s.game, 0).grown_size, Some(4196));
    }

    /// A mod that grows a request and one that edits the same request below
    /// `decoded_size`, with an index that gives no `grown_size`, name two
    /// chunks that read the same bytes (standard, section 11.3): they
    /// overlap whatever their claims, and the one higher in the list is
    /// beaten.
    #[test]
    fn a_grown_chunk_and_the_same_request_ungrown_overlap() {
        let s = Setup::new();
        s.put(
            "grown.larp",
            &crate::testkit::mod_growing(&s.game, "test.grown", 0, 100, 0xaa, false),
        );
        // Bytes 0 to 9: apart from the growing tail's claim (4000 on).
        s.put_mod("plain.larp", "test.plain", &[("body", 0, 0..10, 1)]);

        s.list(&[("test.grown", "grown.larp"), ("test.plain", "plain.larp")]);
        let session = load_reference(&s);
        assert_eq!(
            piece(row(&session, "grown.larp"), "tail"),
            &beaten("test.plain", "body", false)
        );
        assert_eq!(
            edits_at(&session, &s.game, 0),
            pairs(&[("test.plain", "body")])
        );
        assert_eq!(patch_at(&session, &s.game, 0).grown_size, None);

        s.list(&[("test.plain", "plain.larp"), ("test.grown", "grown.larp")]);
        let session = load_reference(&s);
        assert_eq!(
            piece(row(&session, "plain.larp"), "body"),
            &beaten("test.grown", "tail", false)
        );
        assert_eq!(
            edits_at(&session, &s.game, 0),
            pairs(&[("test.grown", "tail")])
        );
        assert_eq!(patch_at(&session, &s.game, 0).grown_size, Some(4196));
    }

    /// The patch of the request past the end of `packs.bin` at `offset`.
    fn appended_at(session: &Session, offset: u64) -> &Patch {
        session
            .patches("packs.bin")
            .iter()
            .find(|patch| patch.offset == offset)
            .unwrap_or_else(|| panic!("no patch at {offset}"))
    }

    #[test]
    fn an_appended_chunk_s_patch_says_appended_with_after() {
        let s = Setup::new();
        let after = s.game.chunk(0).0.file_size;
        let bytes = crate::testkit::appended_bytes(64, 0xaa);
        s.put(
            "append.larp",
            &crate::testkit::mod_appending(&s.game, "test.append", after, after, &bytes, true),
        );
        s.list(&[("test.append", "append.larp")]);
        let session = load_reference(&s);
        assert_eq!(row(&session, "append.larp").status, ModStatus::Used);
        let patch = appended_at(&session, after);
        assert_eq!(patch.source, Source::Appended { after });
        assert_eq!(
            (
                patch.file_size,
                patch.source_size,
                patch.decoded_size,
                patch.grown_size
            ),
            (after, 64, 64, None)
        );
        let edits: Vec<(&str, bool)> = patch
            .edits
            .iter()
            .map(|edit| (edit.piece.as_str(), edit.grows))
            .collect();
        assert_eq!(edits, [("tail", false)]);
        // Zeros, with the used edit applied, are the bytes appended.
        let mut out = vec![0; 64];
        crate::edit::apply(&patch.edits[0].data, &mut out).unwrap();
        assert_eq!(out, bytes);
        // The game's own request says what it was made from.
        let (_, original) = s.game.chunk(0);
        assert_eq!(
            patch_at(&session, &s.game, 0).source,
            Source::Game {
                original: *blake3::hash(&original).as_bytes()
            }
        );

        // A loader without `append` leaves the tail out, and has no patch
        // past the end of the file.
        let session = s.load();
        let m = row(&session, "append.larp");
        assert_eq!(m.status, ModStatus::UsedInPart);
        assert_eq!(piece(m, "tail"), &PieceStatus::Lacks("append".into()));
        assert_eq!(session.patches("packs.bin").len(), 1);

        // Once the file has grown, the tail was made for other files.
        let path = s.game.path().join("packs.bin");
        let mut longer = std::fs::read(&path).unwrap();
        longer.push(0);
        std::fs::write(&path, longer).unwrap();
        let session = load_reference(&s);
        let m = row(&session, "append.larp");
        assert_eq!(m.status, ModStatus::WaitingForAnswer);
        match piece(m, "tail") {
            PieceStatus::OtherFiles(why) => assert!(
                why.contains("the file's length differs from the one the mod was made for"),
                "{why}"
            ),
            other => panic!("the tail is {other:?}"),
        }
    }

    #[test]
    fn two_mods_appending_at_overlapping_offsets_one_is_used_one_beaten() {
        let s = Setup::new();
        let after = s.game.chunk(0).0.file_size;
        let appending = |id: &str, offset: u64, byte: u8| {
            crate::testkit::mod_appending(
                &s.game,
                id,
                after,
                offset,
                &crate::testkit::appended_bytes(64, byte),
                false,
            )
        };
        // At the same place: the same chunk, each claiming all of it.
        s.put("upper.larp", &appending("test.upper", after, 1));
        s.put("lower.larp", &appending("test.lower", after, 2));
        s.list(&[("test.upper", "upper.larp"), ("test.lower", "lower.larp")]);
        let session = load_reference(&s);
        assert_eq!(
            piece(row(&session, "upper.larp"), "tail"),
            &beaten("test.lower", "tail", false)
        );
        assert_eq!(row(&session, "lower.larp").status, ModStatus::Used);
        let patch = appended_at(&session, after);
        assert_eq!(patch.edits.len(), 1);
        assert_eq!(patch.edits[0].mod_id.to_string(), "test.lower");

        // Covering some same offsets from another place: still beaten.
        s.put("upper.larp", &appending("test.upper", after + 32, 1));
        let session = load_reference(&s);
        assert_eq!(
            piece(row(&session, "upper.larp"), "tail"),
            &beaten("test.lower", "tail", false)
        );
        assert_eq!(session.patches("packs.bin").len(), 1);

        // Apart, both are used.
        s.put("upper.larp", &appending("test.upper", after + 64, 1));
        let session = load_reference(&s);
        assert_eq!(row(&session, "upper.larp").status, ModStatus::Used);
        assert_eq!(row(&session, "lower.larp").status, ModStatus::Used);
        let offsets: Vec<u64> = session
            .patches("packs.bin")
            .iter()
            .map(|patch| patch.offset)
            .collect();
        assert_eq!(offsets, [after, after + 64]);
    }

    /// A mod `id` whose piece `tail`, which needs `needs`, grows chunk 0
    /// from 4096 bytes to 4160 and appends 64 bytes to `packs.bin` from its
    /// end on; `ears`, which needs nothing, writes 0xBB over bytes 200 to
    /// 299 of chunk 1. The builder's refusal when `tail` lacks a name.
    fn growing_and_appending(game: &Game, id: &str, needs: &[&str]) -> Result<Vec<u8>, Refusal> {
        let (at, original) = game.chunk(0);
        let after = at.file_size;
        let mut builder = Builder::new(manifest(id));
        builder.piece_needing("tail", "tail", needs);
        builder.piece("ears", "ears");
        builder.chunk(
            at,
            &original,
            &crate::testkit::grown(0, 64, 0xaa),
            &[("tail", vec![4000..4160])],
        )?;
        let (at, original) = game.chunk(1);
        let mut replacement = original.clone();
        replacement[200..300].fill(0xbb);
        builder.chunk(at, &original, &replacement, &[("ears", vec![200..300])])?;
        builder.appended(
            "packs.bin",
            after,
            after,
            &crate::testkit::appended_bytes(64, 0xcc),
            "tail",
        )?;
        builder.finish()
    }

    #[test]
    fn a_piece_that_grows_one_chunk_and_appends_another_needs_both() {
        let s = Setup::new();
        let bytes = growing_and_appending(&s.game, "test.both", &[crate::GROW, crate::APPEND])
            .expect("a piece that needs both is built");
        let m = Mod::read(bytes.clone()).unwrap();
        let needs = |name: &str| {
            m.index
                .pieces
                .iter()
                .find(|piece| piece.name == name)
                .unwrap()
                .needs
                .clone()
        };
        assert_eq!(needs("tail"), ["append", "grow"]);
        assert!(needs("ears").is_empty());
        // The manifest's `needs` is every name its pieces need.
        assert_eq!(m.manifest.needs, ["append", "grow"]);

        const BOTH: &str = "needs = [\"append\", \"grow\"]";
        for (kept, missing) in [("grow", "append"), ("append", "grow")] {
            // The builder refuses the piece without either name...
            let why = growing_and_appending(&s.game, "test.both", &[kept])
                .unwrap_err()
                .0;
            assert!(
                why.contains(&format!("does not need \"{missing}\"")),
                "{why}"
            );
            // ...and a reader refuses a mod whose piece and manifest both
            // leave either out.
            let one = format!("needs = [\"{kept}\"]");
            let edited = crate::testkit::rewritten(bytes.clone(), |entries| {
                for name in ["mod.toml", "index.toml"] {
                    let entry = crate::testkit::entry(entries, name);
                    let text = String::from_utf8(entry.clone()).unwrap();
                    assert!(text.contains(BOTH), "{name}: {text}");
                    *entry = text.replace(BOTH, &one).into_bytes();
                }
            });
            let why = Mod::read(edited).unwrap_err().0;
            assert!(
                why.contains(&format!("which does not list \"{missing}\" in its `needs`")),
                "{why}"
            );
        }

        // With the reference capabilities it fits and resolves: one patch
        // grown by the tail, one appended by it.
        let fit = check(&m, &s.folder(), &Capabilities::reference(), &NoExtension);
        assert!(
            fit.pieces.values().all(|fit| *fit == PieceFit::Fits),
            "{fit:?}"
        );
        s.put("both.larp", &bytes);
        s.list(&[("test.both", "both.larp")]);
        let session = load_reference(&s);
        assert_eq!(row(&session, "both.larp").status, ModStatus::Used);
        let grows = |patch: &Patch| -> Vec<(String, bool)> {
            patch
                .edits
                .iter()
                .map(|edit| (edit.piece.clone(), edit.grows))
                .collect()
        };
        let grown = patch_at(&session, &s.game, 0);
        assert_eq!(grown.grown_size, Some(4160));
        assert_eq!(grows(grown), [("tail".to_owned(), true)]);
        let after = s.game.chunk(0).0.file_size;
        let appended = appended_at(&session, after);
        assert_eq!(appended.source, Source::Appended { after });
        assert_eq!(grows(appended), [("tail".to_owned(), false)]);
        assert_eq!(
            edits_at(&session, &s.game, 1),
            pairs(&[("test.both", "ears")])
        );
    }

    #[test]
    fn a_loader_with_one_of_grow_and_append_lacks_the_other() {
        let s = Setup::new();
        let bytes =
            growing_and_appending(&s.game, "test.both", &[crate::GROW, crate::APPEND]).unwrap();
        let m = Mod::read(bytes.clone()).unwrap();
        // The first of the piece's `needs` ("append", "grow") the loader
        // lacks.
        let tail = |names: &[&str]| {
            check(&m, &s.folder(), &Capabilities::of(names), &NoExtension).pieces["tail"].clone()
        };
        assert_eq!(tail(&["grow"]), PieceFit::Lacks("append".into()));
        assert_eq!(tail(&["append"]), PieceFit::Lacks("grow".into()));
        assert_eq!(tail(&[]), PieceFit::Lacks("append".into()));
        assert_eq!(tail(&["append", "grow"]), PieceFit::Fits);

        // The walk leaves the tail out, so neither its growth nor its
        // appended bytes are a patch; the ears are used.
        s.put("both.larp", &bytes);
        s.list(&[("test.both", "both.larp")]);
        for (has, lacked) in [("grow", "append"), ("append", "grow")] {
            let session = load(
                s.mods.path(),
                &s.folder(),
                &Capabilities::of(&[has]),
                &NoExtension,
            );
            let both = row(&session, "both.larp");
            assert_eq!(both.status, ModStatus::UsedInPart);
            assert_eq!(piece(both, "tail"), &PieceStatus::Lacks(lacked.into()));
            assert_eq!(piece(both, "ears"), &PieceStatus::Used);
            let offsets: Vec<u64> = session
                .patches("packs.bin")
                .iter()
                .map(|patch| patch.offset)
                .collect();
            assert_eq!(offsets, [s.game.chunk(1).0.offset]);
        }
    }

    #[test]
    fn a_mod_s_lacking_beaten_and_other_files_pieces_each_get_their_own_status() {
        let s = Setup::new();
        s.put(
            "upper.larp",
            &mod_needing(
                &s.game,
                "test.upper",
                &[
                    ("lack", 1, 0..10, 1),
                    ("beat", 0, 0..10, 2),
                    ("other", 2, 0..10, 3),
                    ("ears", 3, 0..10, 4),
                ],
                &[("lack", &["x-test"])],
            ),
        );
        s.put_mod("lower.larp", "test.lower", &[("body", 0, 5..15, 5)]);
        change_chunk_2(&s.game);

        // The fingerprint of the check's result counts the other-files
        // piece alone: not the one that lacks, nor the one that fits (and
        // is beaten later).
        let m = Mod::open(&s.mods.path().join("upper.larp")).unwrap();
        let mut hasher = blake3::Hasher::new();
        hasher.update(&m.file_hash);
        hasher.update(&5u64.to_le_bytes());
        hasher.update(b"other");
        let fingerprint = s.fit("upper.larp");
        assert_eq!(fingerprint, hasher.finalize().to_hex().to_string());

        let mut upper = entry("test.upper", "upper.larp");
        upper.if_other_files = Some(IfOtherFiles::UseWhatFits);
        upper.answered_for = Some(fingerprint.clone());
        s.save(vec![upper, entry("test.lower", "lower.larp")]);
        let session = s.load();
        let upper = row(&session, "upper.larp");
        assert_eq!(upper.status, ModStatus::UsedInPart);
        assert_eq!(upper.fit.as_deref(), Some(fingerprint.as_str()));
        assert_eq!(piece(upper, "lack"), &PieceStatus::Lacks("x-test".into()));
        assert_eq!(piece(upper, "beat"), &beaten("test.lower", "body", false));
        assert!(
            matches!(piece(upper, "other"), PieceStatus::OtherFiles(_)),
            "{upper:#?}"
        );
        assert_eq!(piece(upper, "ears"), &PieceStatus::Used);
        assert_eq!(row(&session, "lower.larp").status, ModStatus::Used);
        assert!(!session.report.needs_player());
    }

    /// Section 11.3 for a loader without `grow`: "A chunk is what its mod's
    /// index says it is, whatever the loader can do: a chunk that gives
    /// `grown_size` stays one that grows even when the loader leaves out the
    /// piece that grows it (section 9.1), so the other pieces with an edit in
    /// it still overlap a piece of another mod whose chunk of the same
    /// request gives no `grown_size`." A's `ears`, below `decoded_size` and
    /// apart from B's claim, still names the request with A's `grown_size`,
    /// so A's `ears` and B's `body` are two chunks on the same bytes: the
    /// upper is beaten, whichever it is.
    #[test]
    fn without_grow_a_chunk_that_grows_is_still_another_chunk_than_the_request_ungrown() {
        let s = Setup::new();
        s.put(
            "a.larp",
            &crate::testkit::mod_growing(&s.game, "test.a", 0, 100, 0xaa, true),
        );
        s.put_mod("b.larp", "test.b", &[("body", 0, 200..210, 1)]);

        s.list(&[("test.a", "a.larp"), ("test.b", "b.larp")]);
        let session = s.load();
        let a = row(&session, "a.larp");
        assert_eq!(piece(a, "tail"), &PieceStatus::Lacks("grow".into()));
        assert_eq!(piece(a, "ears"), &beaten("test.b", "body", false));
        assert_eq!(a.status, ModStatus::DoingNothing);
        assert_eq!(row(&session, "b.larp").status, ModStatus::Used);
        assert_eq!(edits_at(&session, &s.game, 0), pairs(&[("test.b", "body")]));
        assert_eq!(patch_at(&session, &s.game, 0).grown_size, None);

        s.list(&[("test.b", "b.larp"), ("test.a", "a.larp")]);
        let session = s.load();
        let a = row(&session, "a.larp");
        assert_eq!(piece(a, "tail"), &PieceStatus::Lacks("grow".into()));
        assert_eq!(piece(a, "ears"), &PieceStatus::Used);
        assert_eq!(a.status, ModStatus::UsedInPart);
        assert_eq!(
            piece(row(&session, "b.larp"), "body"),
            &beaten("test.a", "ears", false)
        );
        assert_eq!(edits_at(&session, &s.game, 0), pairs(&[("test.a", "ears")]));
        // The request is served at the game's own size: the edit that grows
        // it is not used.
        let patch = patch_at(&session, &s.game, 0);
        assert_eq!((patch.decoded_size, patch.grown_size), (4096, None));
        assert!(patch.edits.iter().all(|edit| !edit.grows));
    }

    #[test]
    fn a_garbled_order_uses_no_mod_and_says_so() {
        let s = Setup::new();
        mix(&s);
        s.put("order.toml", b"mods = [[[");
        let session = s.load();
        assert!(session.report.mods.is_empty());
        assert!(session.patches("packs.bin").is_empty());
        assert_eq!(session.report.notes.len(), 1);
        let note = &session.report.notes[0];
        assert!(
            note.starts_with(
                "Your mod list (order.toml) could not be read, so no mods are used: The order.toml"
            ),
            "{note}"
        );
        assert!(note.contains("line 1"), "{note}");
        assert!(note.ends_with(". Fix or remove that file."), "{note}");
        assert!(!note.contains(".. "), "{note}");
        assert_eq!(session.report.sentences(), std::slice::from_ref(note));
    }

    #[test]
    fn the_same_id_and_version_twice() {
        let s = Setup::new();
        s.put_mod("one.larp", "test.a", &[("tail", 2, 0..100, 1)]);
        s.put_mod("two.larp", "test.a", &[("tail", 2, 0..100, 2)]);
        let session = s.load();
        assert_eq!(
            statuses(&session),
            [
                ("one.larp".into(), ModStatus::SameAs("two.larp".into())),
                ("two.larp".into(), ModStatus::SameAs("one.larp".into())),
            ]
        );
        assert!(session.patches("packs.bin").is_empty());
        assert!(
            session.report.sentences().contains(
                &"\"one.larp\": not used, because \"two.larp\" is the same mod and version; remove one \
                  of them."
                    .to_string()
            ),
            "{:#?}",
            session.report.sentences()
        );

        // The one the list names is used.
        s.list(&[("test.a", "two.larp")]);
        let session = s.load();
        assert_eq!(
            statuses(&session),
            [
                ("two.larp".into(), ModStatus::Used),
                ("one.larp".into(), ModStatus::SameAs("two.larp".into())),
            ]
        );
        assert_eq!(
            session.patches("packs.bin")[0].edits[0].data,
            s.edit("two.larp", 0, 0)
        );

        // A list naming neither leaves both off.
        s.list(&[("test.a", "three.larp")]);
        let session = s.load();
        assert!(session.patches("packs.bin").is_empty());
        assert!(
            session
                .report
                .mods
                .iter()
                .all(|row| matches!(row.status, ModStatus::SameAs(_)))
        );
    }

    #[test]
    fn a_newer_version_is_used_over_an_older_one() {
        let s = Setup::new();
        let mut newer = manifest("test.a");
        newer.version = [1, 2, 0];
        s.put_mod("old.larp", "test.a", &[("tail", 2, 0..100, 1)]);
        s.put(
            "new.larp",
            &mod_made_of(&s.game, newer, &[("tail", 2, 0..100, 2)]),
        );
        // Even when the list names the older file.
        s.list(&[("test.a", "old.larp")]);
        let session = s.load();
        assert_eq!(
            statuses(&session),
            [
                ("new.larp".into(), ModStatus::Used),
                (
                    "old.larp".into(),
                    ModStatus::OlderVersion("new.larp".into())
                ),
            ]
        );
        assert!(session.report.mods.iter().all(|row| row.listed));
        assert_eq!(
            session.patches("packs.bin")[0].edits[0].data,
            s.edit("new.larp", 0, 0)
        );
        assert!(
            session.report.sentences().contains(
                &"\"old.larp\": not used, because \"new.larp\" holds a newer version of the same mod."
                    .to_string()
            )
        );
    }

    #[test]
    fn a_listed_file_that_is_gone_or_holds_another_id_is_reported_and_the_rest_load() {
        let s = Setup::new();
        s.put_mod("b.larp", "test.c", &[("tail", 2, 0..100, 1)]);
        s.put_mod("d.larp", "test.d", &[("body", 0, 0..100, 2)]);
        s.list(&[
            ("test.gone", "gone.larp"),
            ("test.b", "b.larp"),
            ("test.d", "d.larp"),
        ]);
        let session = s.load();
        let rows: Vec<(&str, Option<&str>, bool, &ModStatus)> = session
            .report
            .mods
            .iter()
            .map(|row| {
                (
                    row.file.as_str(),
                    row.id.as_ref().map(ModId::as_str),
                    row.listed,
                    &row.status,
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("gone.larp", Some("test.gone"), true, &ModStatus::Missing),
                (
                    "b.larp",
                    Some("test.b"),
                    true,
                    &ModStatus::HoldsAnother("Test mod test.c".into())
                ),
                ("d.larp", Some("test.d"), true, &ModStatus::Used),
                ("b.larp", Some("test.c"), false, &ModStatus::Used),
            ]
        );
        assert_eq!(edits_at(&session, &s.game, 0), pairs(&[("test.d", "body")]));
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[("test.c", "tail")]));
        let sentences = session.report.sentences();
        assert_eq!(
            sentences[1],
            "\"gone.larp\": named in your list but not in the folder."
        );
        assert_eq!(
            sentences[2],
            "\"b.larp\": your list expects another mod in this file; it holds \"Test mod test.c\". If \
             you no longer want test.b, take it out of order.toml; otherwise put its file back."
        );
        assert!(
            session.report.notes.is_empty(),
            "{:?}",
            session.report.notes
        );
    }

    #[test]
    fn an_earlier_format_folder_is_named() {
        let s = Setup::new();
        std::fs::create_dir(s.mods.path().join("old-suit")).unwrap();
        std::fs::write(s.mods.path().join("old-suit/mod.toml"), "x = 1\n").unwrap();
        std::fs::create_dir(s.mods.path().join("pictures")).unwrap();
        s.put_mod("a.larp", "test.a", &[("tail", 2, 0..100, 1)]);
        let session = s.load();
        assert_eq!(
            statuses(&session),
            [
                ("a.larp".into(), ModStatus::Used),
                ("old-suit".into(), ModStatus::EarlierFormat),
            ]
        );
        let old = row(&session, "old-suit");
        assert_eq!((old.id.as_ref(), old.name.as_str()), (None, "old-suit"));
        assert!(
            session.report.sentences().contains(
                &"\"old-suit\": this mod is in the earlier trial format; rebuild it from its project."
                    .to_string()
            )
        );
    }

    #[test]
    fn a_refused_file_does_not_stop_the_others() {
        let s = Setup::new();
        s.put("broken.larp", b"not a zip at all");
        s.put("NUL.larp", b"");
        s.put("Big.LARP", b"");
        s.put("readme.txt", b"hello");
        s.put("order.toml.new", b"half");
        s.put_mod("a.larp", "test.a", &[("tail", 2, 0..100, 1)]);
        let session = s.load();
        let files: Vec<&str> = session
            .report
            .mods
            .iter()
            .map(|row| row.file.as_str())
            .collect();
        assert_eq!(files, ["a.larp", "Big.LARP", "NUL.larp", "broken.larp"]);
        assert_eq!(row(&session, "a.larp").status, ModStatus::Used);
        for file in ["Big.LARP", "NUL.larp", "broken.larp"] {
            let row = row(&session, file);
            let ModStatus::Refused(why) = &row.status else {
                panic!("{row:#?}");
            };
            assert!(!why.is_empty());
            assert_eq!((row.id.as_ref(), row.name.as_str()), (None, file));
            assert!(
                session
                    .report
                    .sentences()
                    .contains(&format!("\"{file}\": not used. {why}"))
            );
        }
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[("test.a", "tail")]));
    }

    /// A file of the folder whose name holds a character Windows cannot
    /// hold in a name is refused, as such a name in the list is, and is not
    /// opened; the others load.
    #[cfg(unix)]
    #[test]
    fn a_file_named_with_a_character_windows_cannot_hold_is_refused() {
        let s = Setup::new();
        s.put_mod("a.larp", "test.a", &[("tail", 2, 0..100, 1)]);
        s.put_mod("b*c.larp", "test.b", &[("tail", 3, 0..100, 1)]);
        s.put_mod("d|e.larp", "test.d", &[("tail", 1, 0..100, 1)]);
        let session = s.load();
        assert_eq!(row(&session, "a.larp").status, ModStatus::Used);
        for file in ["b*c.larp", "d|e.larp"] {
            let row = row(&session, file);
            let ModStatus::Refused(why) = &row.status else {
                panic!("{row:#?}");
            };
            assert!(why.contains("Windows cannot hold in a name"), "{why}");
            assert_eq!(row.id, None);
        }
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[("test.a", "tail")]));
        assert_eq!(edits_at(&session, &s.game, 3), pairs(&[]));
        assert_eq!(edits_at(&session, &s.game, 1), pairs(&[]));
    }

    #[test]
    fn a_mods_warnings_become_notes() {
        let s = Setup::new();
        let bytes = mod_changing(&s.game, "test.a", &[("tail", 2, 0..100, 1)]);
        let archive = crate::zip::Archive::read(bytes).unwrap();
        let mut entries: Vec<(String, Vec<u8>)> = archive
            .names()
            .filter(|name| *name != "mimetype")
            .map(|name| (name.to_owned(), archive.get(name).unwrap()))
            .collect();
        for (name, data) in &mut entries {
            if name == "mod.toml" {
                let mut text = b"colour = \"orange\"\n".to_vec();
                text.extend_from_slice(data);
                *data = text;
            }
        }
        let refs: Vec<(&str, &[u8])> = entries
            .iter()
            .map(|(name, data)| (name.as_str(), data.as_slice()))
            .collect();
        s.put("a.larp", &crate::zip::write(&refs));
        let session = s.load();
        assert_eq!(row(&session, "a.larp").status, ModStatus::Used);
        assert_eq!(session.report.notes.len(), 1);
        let note = &session.report.notes[0];
        assert!(note.starts_with("\"Test mod test.a\": "), "{note}");
        assert!(note.contains("colour"), "{note}");
        let about = &session.about["a.larp"].warnings;
        assert!(about.len() == 1 && about[0].contains("colour"), "{about:?}");
    }

    #[test]
    fn what_each_mod_file_says_of_itself_comes_with_the_report() {
        let s = Setup::new();
        s.put_mod("a.larp", "test.a", &[("tail", 2, 0..100, 1)]);
        s.put_mod(
            "b.larp",
            "test.b",
            &[("body", 0, 0..100, 1), ("ears", 1, 0..100, 1)],
        );
        // Two files of one mod and version: neither is used, both opened.
        s.put_mod("c1.larp", "test.c", &[("body", 0, 0..100, 2)]);
        s.put_mod("c2.larp", "test.c", &[("body", 0, 0..100, 2)]);
        s.put("x.larp", b"not a mod");
        let session = s.load();
        let files: Vec<&str> = session.about.keys().map(String::as_str).collect();
        assert_eq!(files, ["a.larp", "b.larp", "c1.larp", "c2.larp"]);
        let b = &session.about["b.larp"];
        assert_eq!(b.manifest.id, id("test.b"));
        assert_eq!(b.manifest.name, "Test mod test.b");
        let pieces: Vec<(&str, &str)> = b
            .pieces
            .iter()
            .map(|piece| (piece.name.as_str(), piece.label.as_str()))
            .collect();
        assert_eq!(pieces, [("body", "body"), ("ears", "ears")]);
        assert!(b.warnings.is_empty());
        assert_eq!(session.about["c2.larp"].manifest.id, id("test.c"));
    }

    #[test]
    fn a_mod_cannot_add_lines_to_the_report() {
        let s = Setup::new();
        let mut m = manifest("test.a");
        m.name = "Tail\nMods, top to bottom; lower wins.\r\u{1b}[2J".into();
        m.made_for = vec!["1.0\n2.0".into()];
        s.put(
            "a.larp",
            &mod_made_of(&s.game, m, &[("tail", 2, 0..100, 1)]),
        );
        let session = s.load();
        let sentences = session.report.sentences();
        assert_eq!(sentences.len(), 2, "{sentences:#?}");
        assert_eq!(
            sentences[1],
            "\"TailMods, top to bottom; lower wins.[2J\": used. It is not in your list yet, so it \
             counts as below every mod in your list."
        );

        change_chunk_2(&s.game);
        let sentences = s.load().report.sentences();
        assert!(
            sentences
                .iter()
                .all(|line| !line.chars().any(char::is_control)),
            "{sentences:#?}"
        );
        assert!(
            sentences[1].contains("made for \"1.02.0\" and"),
            "{sentences:#?}"
        );
    }

    #[test]
    fn a_name_or_label_cannot_imitate_the_report_s_own_words() {
        let s = Setup::new();
        let mut a = manifest("test.a");
        a.name = "A\": used. \"B".into();
        s.put(
            "a.larp",
            &mod_made_of(&s.game, a, &[("tail\"x", 2, 0..100, 1)]),
        );
        let mut b = manifest("test.b");
        b.name = "C\"D".into();
        s.put(
            "b.larp",
            &mod_made_of(&s.game, b, &[("tail", 2, 0..100, 2)]),
        );
        s.list(&[("test.a", "a.larp"), ("test.b", "b.larp")]);
        assert_eq!(
            s.load().report.sentences(),
            [
                "Mods, top to bottom; lower wins.",
                "\"A': used. 'B\": doing nothing, because every piece it changes is taken by a \
                 mod lower in your list.",
                "  its \"tail'x\" is not used: \"C'D\" is lower in your list and changes the \
                 same thing (\"tail\").",
                "\"C'D\": used.",
            ]
        );
    }

    #[test]
    fn the_toml_copy_parses_and_says_what_the_sentences_say() {
        let s = Setup::new();
        mix(&s);
        s.put("broken.larp", b"not a zip");
        s.list(&[
            ("test.a", "a.larp"),
            ("test.gone", "gone.larp"),
            ("test.b", "b.larp"),
        ]);
        let mut m = manifest("test.n");
        m.name = "Quote \" and\nline".into();
        s.put("n.larp", &mod_made_of(&s.game, m, &[("x", 3, 0..1, 1)]));
        let session = s.load();
        let text = session.report.to_toml();
        let table: toml::Table = toml::from_str(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
        assert_eq!(table["format"].as_integer(), Some(0));
        assert!(table["notes"].as_array().unwrap().is_empty());
        let mods = table["mod"].as_array().unwrap();
        let field = |i: usize, key: &str| mods[i].get(key).and_then(toml::Value::as_str);
        assert_eq!(mods.len(), 5);
        assert_eq!(field(0, "id"), Some("test.a"));
        assert_eq!(field(0, "file"), Some("a.larp"));
        assert_eq!(field(0, "name"), Some("Test mod test.a"));
        assert_eq!(mods[0]["listed"].as_bool(), Some(true));
        assert_eq!(field(0, "status"), Some("used-in-part"));
        assert_eq!(field(0, "fit").map(str::len), Some(64));
        let pieces = mods[0]["piece"].as_array().unwrap();
        assert_eq!(pieces.len(), 3);
        assert_eq!(pieces[0]["status"].as_str(), Some("used"));
        let tail = &pieces[2];
        assert_eq!(tail["name"].as_str(), Some("tail"));
        assert_eq!(tail["label"].as_str(), Some("tail"));
        assert_eq!(tail["status"].as_str(), Some("beaten"));
        assert_eq!(tail["by_mod"].as_str(), Some("test.b"));
        assert_eq!(tail["by_piece"].as_str(), Some("tail"));
        assert_eq!(tail["intended"].as_bool(), Some(false));
        assert_eq!(field(1, "status"), Some("missing"));
        assert_eq!(field(2, "status"), Some("used"));
        assert_eq!(field(3, "id"), Some("test.n"));
        assert_eq!(field(3, "name"), Some("Quote \" and\nline"));
        assert_eq!(mods[3]["listed"].as_bool(), Some(false));
        assert_eq!(field(4, "status"), Some("refused"));
        assert!(mods[4].get("id").is_none());
        assert!(field(4, "detail").is_some_and(|why| !why.is_empty()));

        // A mod waiting for an answer, and notes.
        change_chunk_2(&s.game);
        s.put("order.toml", b"format = 1\n");
        let session = s.load();
        let table: toml::Table = toml::from_str(&session.report.to_toml()).unwrap();
        assert_eq!(table["notes"].as_array().unwrap().len(), 1);
        assert!(table.get("mod").is_none());
        std::fs::remove_file(s.mods.path().join("order.toml")).unwrap();
        let session = s.load();
        let table: toml::Table = toml::from_str(&session.report.to_toml()).unwrap();
        let a = &table["mod"].as_array().unwrap()[0];
        assert_eq!(a["status"].as_str(), Some("waiting-for-answer"));
        let tail = &a["piece"].as_array().unwrap()[0];
        assert_eq!(tail["status"].as_str(), Some("other-files"));
        assert!(tail["why"].as_str().unwrap().contains("packs.bin"));
    }

    #[test]
    fn a_doing_nothing_mod_says_why() {
        let s = Setup::new();
        s.put_mod(
            "a.larp",
            "test.a",
            &[("body", 0, 0..100, 1), ("tail", 2, 0..100, 2)],
        );
        s.put_mod("b.larp", "test.b", &[("body", 0, 0..100, 3)]);
        change_chunk_2(&s.game);
        let answered = |pieces_fit: bool| {
            let mut a = entry("test.a", "a.larp");
            a.if_other_files = Some(IfOtherFiles::UseWhatFits);
            a.answered_for = Some(s.fit("a.larp"));
            let mut list = vec![a];
            if pieces_fit {
                list.push(entry("test.b", "b.larp"));
            }
            s.save(list);
            s.load().report.sentences()
        };
        // The body is beaten and the tail left out: a mix.
        let sentences = answered(true);
        assert_eq!(
            sentences[1],
            "\"Test mod test.a\": doing nothing; none of its pieces is used."
        );
        assert_eq!(sentences.len(), 5, "{sentences:#?}");

        // Every piece left out.
        s.put_mod("a.larp", "test.a", &[("tail", 2, 0..100, 2)]);
        let sentences = answered(false);
        assert_eq!(
            sentences[1],
            "\"Test mod test.a\": doing nothing, because none of its pieces fit your game files."
        );
        assert!(
            sentences[2].starts_with("  its \"tail\" is left out: "),
            "{sentences:#?}"
        );
    }

    #[test]
    fn a_beaten_piece_is_named_by_its_label_in_words_and_its_name_in_toml() {
        let s = Setup::new();
        s.put_mod("a.larp", "test.a", &[("tail", 2, 0..100, 1)]);
        let mut builder = Builder::new(manifest("test.b"));
        builder.piece("tail-2", "Long tail");
        let (at, original) = s.game.chunk(2);
        let mut replacement = original.clone();
        replacement[0..10].fill(7);
        builder
            .chunk(at, &original, &replacement, &[("tail-2", vec![0..10])])
            .unwrap();
        s.put("b.larp", &builder.finish().unwrap());
        s.list(&[("test.a", "a.larp"), ("test.b", "b.larp")]);
        let session = s.load();
        assert_eq!(
            piece(row(&session, "a.larp"), "tail"),
            &PieceStatus::BeatenBy {
                mod_id: id("test.b"),
                mod_name: "Test mod test.b".into(),
                piece: "tail-2".into(),
                piece_label: "Long tail".into(),
                intended: false,
                holds_only: false,
            }
        );
        assert!(
            session.report.sentences()[2].ends_with("changes the same thing (\"Long tail\")."),
            "{:#?}",
            session.report.sentences()
        );
        let table: toml::Table = toml::from_str(&session.report.to_toml()).unwrap();
        let tail = &table["mod"].as_array().unwrap()[0]["piece"]
            .as_array()
            .unwrap()[0];
        assert_eq!(tail["by_piece"].as_str(), Some("tail-2"));
    }

    #[test]
    fn mods_listed_under_each_others_files_keep_their_places() {
        let s = Setup::new();
        s.put_mod("a.larp", "test.b", &[("tail", 2, 0..100, 1)]);
        s.put_mod("b.larp", "test.a", &[("tail", 2, 0..100, 2)]);
        s.list(&[("test.a", "a.larp"), ("test.b", "b.larp")]);
        let session = s.load();
        let rows: Vec<(&str, Option<&str>, bool, &ModStatus)> = session
            .report
            .mods
            .iter()
            .map(|row| {
                (
                    row.file.as_str(),
                    row.id.as_ref().map(ModId::as_str),
                    row.listed,
                    &row.status,
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("b.larp", Some("test.a"), true, &ModStatus::DoingNothing),
                ("a.larp", Some("test.b"), true, &ModStatus::Used),
            ]
        );
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[("test.b", "tail")]));
        assert_eq!(
            session.report.notes,
            [
                "Your list names \"a.larp\" for \"Test mod test.a\", but that mod is in \"b.larp\" now; it \
                 keeps its place in your list.",
                "Your list names \"b.larp\" for \"Test mod test.b\", but that mod is in \"a.larp\" now; it \
                 keeps its place in your list.",
            ]
        );
    }

    #[test]
    fn a_listed_file_holding_a_mod_listed_elsewhere_leaves_that_mod_its_place() {
        let s = Setup::new();
        s.put_mod("a.larp", "test.c", &[("tail", 2, 0..100, 1)]);
        s.put_mod("d.larp", "test.d", &[("tail", 2, 0..100, 2)]);
        s.list(&[
            ("test.a", "a.larp"),
            ("test.d", "d.larp"),
            ("test.c", "c.larp"),
        ]);
        let session = s.load();
        let rows: Vec<(&str, Option<&str>, bool, &ModStatus)> = session
            .report
            .mods
            .iter()
            .map(|row| {
                (
                    row.file.as_str(),
                    row.id.as_ref().map(ModId::as_str),
                    row.listed,
                    &row.status,
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (
                    "a.larp",
                    Some("test.a"),
                    true,
                    &ModStatus::HoldsAnother("Test mod test.c".into())
                ),
                ("d.larp", Some("test.d"), true, &ModStatus::DoingNothing),
                ("a.larp", Some("test.c"), true, &ModStatus::Used),
            ]
        );
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[("test.c", "tail")]));
        let sentences = session.report.sentences();
        assert_eq!(
            sentences[1],
            "\"a.larp\": your list expects another mod in this file; it holds \"Test mod test.c\". If \
             you no longer want test.a, take it out of order.toml; otherwise put its file back."
        );
        assert_eq!(sentences[4], "\"Test mod test.c\": used.");
        assert!(
            sentences
                .iter()
                .all(|line| !line.contains("not in your list yet")),
            "{sentences:#?}"
        );
        assert_eq!(
            session.report.notes,
            [
                "Your list names \"c.larp\" for \"Test mod test.c\", but that mod is in \"a.larp\" now; it \
              keeps its place in your list."
            ]
        );
    }

    #[test]
    fn a_switched_off_entry_applies_even_when_its_mod_is_in_another_file() {
        let s = Setup::new();
        mix(&s);
        let mut b = entry("test.b", "old-b.larp");
        b.enabled = false;
        s.save(vec![entry("test.a", "a.larp"), b]);
        let session = s.load();
        let b = row(&session, "b.larp");
        assert_eq!(b.status, ModStatus::SwitchedOff);
        assert!(b.listed);
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[("test.a", "tail")]));
        assert_eq!(row(&session, "a.larp").status, ModStatus::Used);
        assert_eq!(session.report.notes.len(), 1, "{:?}", session.report.notes);
        assert!(
            session.report.notes[0]
                .starts_with("Your list names \"old-b.larp\" for \"Test mod test.b\"")
        );
    }

    #[test]
    fn three_files_with_one_id_and_version() {
        let s = Setup::new();
        s.put_mod("one.larp", "test.a", &[("tail", 2, 0..100, 1)]);
        s.put_mod("three.larp", "test.a", &[("tail", 2, 0..100, 3)]);
        s.put_mod("two.larp", "test.a", &[("tail", 2, 0..100, 2)]);
        let session = s.load();
        assert_eq!(
            statuses(&session),
            [
                ("one.larp".into(), ModStatus::SameAs("three.larp".into())),
                ("three.larp".into(), ModStatus::SameAs("one.larp".into())),
                ("two.larp".into(), ModStatus::SameAs("one.larp".into())),
            ]
        );
        assert!(session.patches("packs.bin").is_empty());

        // With one named, the other two are the same as it.
        s.list(&[("test.a", "three.larp")]);
        assert_eq!(
            statuses(&s.load()),
            [
                ("three.larp".into(), ModStatus::Used),
                ("one.larp".into(), ModStatus::SameAs("three.larp".into())),
                ("two.larp".into(), ModStatus::SameAs("three.larp".into())),
            ]
        );
    }

    #[test]
    fn a_matching_fingerprint_without_an_answer_still_waits() {
        let s = Setup::new();
        s.put_mod(
            "a.larp",
            "test.a",
            &[("body", 0, 0..100, 1), ("tail", 2, 0..100, 2)],
        );
        change_chunk_2(&s.game);
        let mut a = entry("test.a", "a.larp");
        a.answered_for = Some(s.fit("a.larp"));
        let order = Order { mods: vec![a] };

        // The list's rules keep such an entry out of order.toml…
        assert!(order.save(s.mods.path()).is_err());
        std::fs::write(
            s.mods.path().join("order.toml"),
            format!(
                "format = 0\n[[mod]]\nid = \"test.a\"\nfile = \"a.larp\"\nenabled = true\n\
                 answered_for = \"{}\"\n",
                s.fit("a.larp")
            ),
        )
        .unwrap();
        let session = s.load();
        assert!(session.report.mods.is_empty());
        assert!(session.report.notes[0].contains("if_other_files"));
        std::fs::remove_file(s.mods.path().join("order.toml")).unwrap();

        // …and were one handed over, the mod would still wait.
        let Found {
            opened,
            previews,
            loose,
            mut notes,
            ..
        } = list(s.mods.path(), None, &NoExtension);
        let mut rows = sequence(&order, opened, previews, loose, &mut notes);
        let players = take_part(&mut rows, &s.folder(), &Capabilities::none(), &NoExtension);
        assert!(players.is_empty());
        assert_eq!(rows[0].report.status, ModStatus::WaitingForAnswer);
    }

    #[test]
    fn a_mods_folder_that_cannot_be_read_uses_no_mod_and_says_so() {
        let s = Setup::new();
        let gone = s.mods.path().join("not-here");
        let session = load(&gone, &s.folder(), &Capabilities::none(), &NoExtension);
        assert!(session.report.mods.is_empty());
        assert!(session.patches("packs.bin").is_empty());
        assert_eq!(session.report.notes.len(), 1);
        assert!(
            session.report.notes[0]
                .starts_with("Your mods folder cannot be read, so no mods are used: "),
            "{:?}",
            session.report.notes
        );
    }

    #[test]
    fn more_names_than_a_list_holds_are_not_all_read() {
        let s = Setup::new();
        // Names of any kind count: two files and a folder that sort first.
        s.put("0-notes.txt", b"hello");
        s.put("0-order.bak", b"");
        std::fs::create_dir(s.mods.path().join("0-pictures")).unwrap();
        for i in 0..65_536 {
            s.put(&format!("m{i:05}.larp"), b"");
        }
        let session = s.load();
        assert_eq!(session.report.mods.len(), 65_531);
        assert_eq!(session.report.mods.last().unwrap().file, "m65530.larp");
        assert_eq!(session.report.notes.len(), 1, "{:?}", session.report.notes);
        let note = &session.report.notes[0];
        assert!(
            note.contains("65539 names") && note.contains("65534") && note.contains("so 5 were"),
            "{note}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_mod_file_that_cannot_be_read_is_refused_with_the_error() {
        let s = Setup::new();
        s.put_mod("a.larp", "test.a", &[("tail", 2, 0..100, 1)]);
        std::os::unix::fs::symlink(
            s.mods.path().join("gone.larp"),
            s.mods.path().join("dangling.larp"),
        )
        .unwrap();
        let socket = s.mods.path().join("socket.larp");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        // Other names that cannot be read are left alone, as other names are.
        std::os::unix::fs::symlink(
            s.mods.path().join("gone.txt"),
            s.mods.path().join("notes.txt"),
        )
        .unwrap();
        let session = s.load();
        let files: Vec<&str> = session
            .report
            .mods
            .iter()
            .map(|row| row.file.as_str())
            .collect();
        assert_eq!(files, ["a.larp", "dangling.larp", "socket.larp"]);
        let ModStatus::Refused(why) = &row(&session, "dangling.larp").status else {
            panic!("{session:#?}");
        };
        assert!(
            why.contains("dangling.larp") && why.contains("cannot be read: "),
            "{why}"
        );
        let ModStatus::Refused(why) = &row(&session, "socket.larp").status else {
            panic!("{session:#?}");
        };
        assert!(
            why.contains("socket.larp") && why.contains("not a file"),
            "{why}"
        );
        assert_eq!(row(&session, "a.larp").status, ModStatus::Used);
    }

    /// A file's name is chosen by whoever made it, and can hold a sentence:
    /// every reason that names it puts it in quotation marks, so it cannot
    /// read as the reason's own words.
    #[cfg(unix)]
    #[test]
    fn a_file_name_in_a_reason_stands_in_quotation_marks() {
        let s = Setup::new();
        let (link, socket, folder) = (
            "x. To repair, do this #.larp",
            "y\". To repair, do that #.larp",
            "z. Do this too #.larp",
        );
        std::os::unix::fs::symlink(s.mods.path().join("gone.bin"), s.mods.path().join(link))
            .unwrap();
        let _listener = std::os::unix::net::UnixListener::bind(s.mods.path().join(socket)).unwrap();
        std::fs::create_dir(s.mods.path().join(folder)).unwrap();
        let session = s.load();
        let reason = |file: &str| match &row(&session, file).status {
            ModStatus::Refused(why) => why.clone(),
            other => panic!("{file}: {other:?}"),
        };
        let why = reason(link);
        assert!(
            why.starts_with("The mod file \"x. To repair, do this #.larp\" cannot be read: "),
            "{why}"
        );
        let why = reason(socket);
        assert!(
            why.starts_with("\"y'. To repair, do that #.larp\" is not a file, so it is not a mod"),
            "{why}"
        );

        // Opening a file names it in quotation marks too: a folder, a
        // device, one that is not there.
        let refusal = Mod::open(&s.mods.path().join(folder)).unwrap_err().0;
        assert!(refusal.starts_with('"'), "{refusal}");
        assert!(
            refusal.contains("z. Do this too #.larp\" is a folder"),
            "{refusal}"
        );
        let refusal = Mod::open(&s.mods.path().join(link)).unwrap_err().0;
        assert!(
            refusal.starts_with("The mod file \"")
                && refusal.contains("x. To repair, do this #.larp\" cannot be read: "),
            "{refusal}"
        );
    }

    /// An extension that refuses the mod of the id it holds, and finds
    /// every chunk it is asked about fits.
    struct Refusing(&'static str);

    impl Extension for Refusing {
        fn accept(&self, m: &Mod) -> Result<(), Refusal> {
            if m.manifest.id.as_str() == self.0 {
                return Err(Refusal::new(format!(
                    "This extension refuses the mod {}, as its text says.",
                    self.0
                )));
            }
            Ok(())
        }

        fn chunk_fits(&self, _: &Chunk, _: &dyn GameFiles) -> ChunkFit {
            ChunkFit::Fits
        }
    }

    /// An extension that refuses every mod of version 1.2.0, and finds
    /// every chunk it is asked about fits.
    struct RefusingNewer;

    impl Extension for RefusingNewer {
        fn accept(&self, m: &Mod) -> Result<(), Refusal> {
            if m.manifest.version == [1, 2, 0] {
                return Err(Refusal::new("This extension refuses version 1.2.0."));
            }
            Ok(())
        }

        fn chunk_fits(&self, _: &Chunk, _: &dyn GameFiles) -> ChunkFit {
            ChunkFit::Fits
        }
    }

    /// A file the extension refuses is one that does not open (standard,
    /// section 9.2): it drops out before the newest file of an id is
    /// chosen, so the older file is used.
    #[test]
    fn a_newest_file_the_extension_refuses_leaves_the_older_one_used() {
        let s = Setup::new();
        let mut newer = manifest("test.a");
        newer.version = [1, 2, 0];
        s.put_mod("old.larp", "test.a", &[("tail", 2, 0..100, 1)]);
        s.put(
            "new.larp",
            &mod_made_of(&s.game, newer, &[("tail", 2, 0..100, 2)]),
        );
        s.list(&[("test.a", "new.larp")]);
        let session = load(
            s.mods.path(),
            &s.folder(),
            &Capabilities::none(),
            &RefusingNewer,
        );
        let sentence = "This extension refuses version 1.2.0.";
        assert_eq!(
            statuses(&session),
            [
                ("old.larp".into(), ModStatus::Used),
                ("new.larp".into(), ModStatus::Refused(sentence.into())),
            ]
        );
        assert_eq!(
            session.patches("packs.bin")[0].edits[0].data,
            s.edit("old.larp", 0, 0)
        );
        // Reported as a file that does not open is: by its name, with no
        // id, and not among the mods that opened.
        let refused = row(&session, "new.larp");
        assert_eq!(
            (refused.id.as_ref(), refused.name.as_str()),
            (None, "new.larp")
        );
        assert!(!session.about.contains_key("new.larp"));
        assert!(session.about.contains_key("old.larp"));
        assert!(
            session
                .report
                .sentences()
                .contains(&format!("\"new.larp\": not used. {sentence}"))
        );
        // The installed file is the one that opens and is accepted.
        let id = ModId::parse("test.a").unwrap();
        assert_eq!(
            installed_file(s.mods.path(), &id, &RefusingNewer).as_deref(),
            Some("old.larp")
        );
        assert_eq!(
            installed_file(s.mods.path(), &id, &NoExtension).as_deref(),
            Some("new.larp")
        );
    }

    #[test]
    fn a_patch_carries_its_chunk_s_decoding() {
        let s = Setup::new();
        let name = crate::testkit::extension_name();
        s.put_mod("plain.larp", "test.plain", &[("body", 0, 0..100, 1)]);
        s.put(
            "extended.larp",
            &crate::testkit::mod_extended(&s.game, "test.extended", &name, 2, false),
        );
        let session = load(
            s.mods.path(),
            &s.folder(),
            &Capabilities::of(&[&name]),
            &Refusing("test.nobody"),
        );
        assert_eq!(row(&session, "extended.larp").status, ModStatus::Used);
        let decodings: Vec<(u64, Decoding)> = session
            .patches("packs.bin")
            .iter()
            .map(|patch| (patch.offset, patch.decoding.clone()))
            .collect();
        let ((zero, _), (two, _)) = (s.game.chunk(0), s.game.chunk(2));
        assert_eq!(
            decodings,
            [
                (zero.offset, Decoding::Zlib),
                (two.offset, Decoding::Extension(name.clone())),
            ]
        );

        // A loader that lacks the name leaves the piece out: no patch.
        let session = load(
            s.mods.path(),
            &s.folder(),
            &Capabilities::reference(),
            &Refusing("test.nobody"),
        );
        assert_eq!(
            piece(row(&session, "extended.larp"), "tail"),
            &PieceStatus::Lacks(name)
        );
        assert_eq!(session.patches("packs.bin").len(), 1);
    }

    #[test]
    fn a_mod_the_extension_does_not_accept_is_refused_with_its_sentence() {
        let s = Setup::new();
        mix(&s);
        s.list(&[("test.a", "a.larp"), ("test.b", "b.larp")]);
        // Without the extension, B's tail wins.
        assert_eq!(
            edits_at(&s.load(), &s.game, 2),
            pairs(&[("test.b", "tail")])
        );

        let session = load(
            s.mods.path(),
            &s.folder(),
            &Capabilities::none(),
            &Refusing("test.b"),
        );
        let sentence = "This extension refuses the mod test.b, as its text says.";
        assert_eq!(
            row(&session, "b.larp").status,
            ModStatus::Refused(sentence.into())
        );
        assert!(row(&session, "b.larp").pieces.is_empty());
        assert_eq!(row(&session, "a.larp").status, ModStatus::Used);
        assert_eq!(edits_at(&session, &s.game, 2), pairs(&[("test.a", "tail")]));
        assert!(
            session
                .report
                .sentences()
                .iter()
                .any(|line| line.contains(sentence)),
            "{:?}",
            session.report.sentences()
        );
    }

    /// A file an extension refuses stays refused when the list switches it
    /// off (standard, section 9.2): it is a file that does not open, not a
    /// mod that is switched off.
    #[test]
    fn a_mod_the_extension_refuses_stays_refused_when_switched_off() {
        let s = Setup::new();
        mix(&s);
        let sentence = "This extension refuses the mod test.b, as its text says.";
        let mut off = entry("test.b", "b.larp");
        off.enabled = false;
        s.save(vec![entry("test.a", "a.larp"), off]);
        // Without the extension, B is only switched off.
        assert_eq!(row(&s.load(), "b.larp").status, ModStatus::SwitchedOff);

        let session = load(
            s.mods.path(),
            &s.folder(),
            &Capabilities::none(),
            &Refusing("test.b"),
        );
        assert_eq!(
            row(&session, "b.larp").status,
            ModStatus::Refused(sentence.into())
        );
        assert!(row(&session, "b.larp").pieces.is_empty());
        assert_eq!(row(&session, "a.larp").status, ModStatus::Used);
        assert!(
            session
                .report
                .sentences()
                .iter()
                .any(|line| line.contains(sentence)),
            "{:?}",
            session.report.sentences()
        );
    }

    #[test]
    fn a_patch_of_a_used_made_chunk_carries_its_made_table() {
        let s = Setup::new();
        let kind = crate::testkit::extension_name();
        let after = s.game.chunk(0).0.file_size;
        let bytes =
            crate::testkit::mod_made(&s.game, "test.made", after, &kind, Some(b"lists"), true);
        let made = Mod::read(bytes.clone()).unwrap().index.chunks[1]
            .made
            .clone();
        assert!(made.is_some());
        s.put("made.larp", &bytes);
        let session = load(
            s.mods.path(),
            &s.folder(),
            &Capabilities::of(&[crate::APPEND, &kind]),
            &NoExtension,
        );
        assert_eq!(row(&session, "made.larp").status, ModStatus::Used);
        let patch = appended_at(&session, after);
        assert_eq!(patch.source, Source::Appended { after });
        assert_eq!(patch.made, made);
        assert_eq!(patch.edits.len(), 1);
        // The loader finds the chunk in the mod of the patch's one edit by
        // the patch's file and offset, and reads the entry from it.
        assert_eq!(patch.edits[0].mod_id.as_str(), "test.made");
        let m = Mod::read(bytes.clone()).unwrap();
        let chunk = m.chunk_at("packs.bin", patch.offset).unwrap();
        assert_eq!(chunk.made, patch.made);
        assert_eq!(m.made_data(chunk).unwrap(), Some(b"lists".to_vec()));
        let ears = s.game.chunk(0).0.offset;
        assert_eq!(m.chunk_at("packs.bin", ears).unwrap().made, None);
        assert!(m.chunk_at("packs.bin", after + 1).is_none());
        assert!(m.chunk_at("other.bin", after).is_none());
        // The ears' patch, of the game's bytes, has none.
        assert_eq!(patch_at(&session, &s.game, 0).made, None);

        // Nor has an appended chunk without a table.
        let s = Setup::new();
        let bytes = crate::testkit::appended_bytes(64, 0xaa);
        s.put(
            "append.larp",
            &crate::testkit::mod_appending(&s.game, "test.append", after, after, &bytes, false),
        );
        let session = load_reference(&s);
        assert_eq!(appended_at(&session, after).made, None);
    }

    #[test]
    fn a_loader_that_lacks_the_kind_leaves_the_piece_out_and_never_inflates_its_entry() {
        let s = Setup::new();
        let kind = crate::testkit::extension_name();
        let after = s.game.chunk(0).0.file_size;
        // The table's entry is not a zlib stream; its size and hash are right.
        let bad = b"not a zlib stream".to_vec();
        let bytes = crate::testkit::with_index(
            crate::testkit::mod_made(&s.game, "test.made", after, &kind, Some(b"lists"), true),
            |index, entries| {
                let data = index.chunks[1]
                    .made
                    .as_mut()
                    .unwrap()
                    .data
                    .as_mut()
                    .unwrap();
                data.size = bad.len() as u64;
                data.hash = *blake3::hash(&bad).as_bytes();
                *crate::testkit::entry(entries, &data.data) = bad.clone();
            },
        );
        let m = Mod::read(bytes.clone()).unwrap();
        assert!(m.made_data(&m.index.chunks[1]).is_err());
        let fit = check(&m, &s.folder(), &Capabilities::reference(), &NoExtension);
        assert_eq!(fit.pieces["tail"], PieceFit::Lacks(kind.clone()));
        assert_eq!(fit.pieces["ears"], PieceFit::Fits);
        assert!(fit.all_fit());

        s.put("made.larp", &bytes);
        let session = load_reference(&s);
        let row = row(&session, "made.larp");
        assert_eq!(row.status, ModStatus::UsedInPart);
        assert_eq!(piece(row, "tail"), &PieceStatus::Lacks(kind));
        let offsets: Vec<u64> = session
            .patches("packs.bin")
            .iter()
            .map(|patch| patch.offset)
            .collect();
        assert_eq!(offsets, [s.game.chunk(0).0.offset]);
    }

    /// How the list of [`session_of`] places a mod.
    enum Listed {
        On,
        Off,
        /// Not in the list yet.
        Missing,
    }

    /// The session of one mod file for each (id, listing): the mod in
    /// `<id with "-" for ".">.larp`, whose piece `tail` writes over ten
    /// bytes of chunk 0 of its own, so no mod beats another. The list
    /// places the mods in the order given.
    fn session_of(mods: &[(&str, Listed)]) -> Session {
        let s = Setup::new();
        let mut entries = Vec::new();
        for (n, (id, listed)) in mods.iter().enumerate() {
            let file = format!("{}.larp", id.replace('.', "-"));
            let start = n as u32 * 100;
            s.put_mod(&file, id, &[("tail", 0, start..start + 10, 1)]);
            match listed {
                Listed::On => entries.push(entry(id, &file)),
                Listed::Off => entries.push(Entry {
                    enabled: false,
                    ..entry(id, &file)
                }),
                Listed::Missing => {}
            }
        }
        s.save(entries);
        s.load()
    }

    #[test]
    fn taking_part_has_unlisted_and_project_mods_but_not_switched_off_ones() {
        // Three mod files; the list switches `c` off; `b` is not in the
        // list yet. (A project's build: see the preview tests.)
        let s = session_of(&[
            ("test.a", Listed::On),
            ("test.b", Listed::Missing),
            ("test.c", Listed::Off),
        ]);
        let ids: Vec<_> = s
            .taking_part()
            .iter()
            .map(|m| m.manifest.id.as_str().to_owned())
            .collect();
        assert_eq!(ids, ["test.a", "test.b"]);
        assert!(s.mod_of(&id("test.c")).is_none());
        assert_eq!(
            s.mod_of(&id("test.b")).map(|m| m.manifest.name.as_str()),
            Some("Test mod test.b")
        );
        // The same mod as the session's list holds, not a copy.
        assert!(Arc::ptr_eq(
            s.mod_of(&id("test.a")).unwrap(),
            &s.taking_part()[0]
        ));
    }

    #[test]
    fn a_mod_waiting_for_an_answer_takes_no_part_until_it_has_one() {
        let s = Setup::new();
        s.put_mod(
            "a.larp",
            "test.a",
            &[("body", 0, 0..100, 1), ("tail", 2, 0..100, 2)],
        );
        change_chunk_2(&s.game);
        let fit = s.fit("a.larp");
        s.list(&[("test.a", "a.larp")]);
        assert!(s.load().taking_part().is_empty());
        let mut a = entry("test.a", "a.larp");
        a.if_other_files = Some(IfOtherFiles::UseWhatFits);
        a.answered_for = Some(fit);
        s.save(vec![a]);
        let session = s.load();
        assert_eq!(session.taking_part().len(), 1);
        assert!(session.mod_of(&id("test.a")).is_some());
    }

    #[test]
    fn places_include_beaten_and_lacking_pieces() {
        // Two mods with a chunk the extension's name decodes at chunk 2's
        // place; the upper is beaten. A third's chunk at chunk 3's place is
        // decoded by a name the loader lacks.
        let s = Setup::new();
        let name = crate::testkit::extension_name();
        let lacked = format!("title:{}:x-lacked", crate::manifest::GAME);
        let extended = |id: &str, name: &str, n: usize| {
            crate::testkit::mod_extended(&s.game, id, name, n, false)
        };
        s.put("a.larp", &extended("test.a", &name, 2));
        s.put("b.larp", &extended("test.b", &name, 2));
        s.put("c.larp", &extended("test.c", &lacked, 3));
        s.list(&[
            ("test.a", "a.larp"),
            ("test.b", "b.larp"),
            ("test.c", "c.larp"),
        ]);
        let session = load(
            s.mods.path(),
            &s.folder(),
            &Capabilities::of(&[&name]),
            &Refusing("test.nobody"),
        );
        assert!(matches!(
            piece(row(&session, "a.larp"), "tail"),
            PieceStatus::BeatenBy { .. }
        ));
        assert_eq!(
            piece(row(&session, "c.larp"), "tail"),
            &PieceStatus::Lacks(lacked.clone())
        );
        let place = |n: usize| ("packs.bin".to_owned(), s.game.chunk(n).0.offset);
        assert_eq!(session.places(&name), vec![place(2)]);
        assert_eq!(session.places(&lacked), vec![place(3)]);
        assert!(session.places("title:7952987A:x-none").is_empty());

        // A mod switched off has no place.
        s.save(vec![
            entry("test.a", "a.larp"),
            entry("test.b", "b.larp"),
            Entry {
                enabled: false,
                ..entry("test.c", "c.larp")
            },
        ]);
        let session = load(
            s.mods.path(),
            &s.folder(),
            &Capabilities::of(&[&name]),
            &Refusing("test.nobody"),
        );
        assert!(session.places(&lacked).is_empty());
    }

    #[test]
    fn places_answer_the_same_after_the_mods_are_taken() {
        let s = Setup::new();
        let name = crate::testkit::extension_name();
        let lacked = format!("title:{}:x-lacked", crate::manifest::GAME);
        s.put(
            "a.larp",
            &crate::testkit::mod_extended(&s.game, "test.a", &name, 2, false),
        );
        s.put(
            "c.larp",
            &crate::testkit::mod_extended(&s.game, "test.c", &lacked, 3, false),
        );
        s.list(&[("test.a", "a.larp"), ("test.c", "c.larp")]);
        let mut session = load(
            s.mods.path(),
            &s.folder(),
            &Capabilities::of(&[&name]),
            &Refusing("test.nobody"),
        );
        let before = (session.places(&name), session.places(&lacked));
        assert_eq!(before.0.len(), 1);
        assert_eq!(before.1.len(), 1);
        let a = Arc::clone(session.mod_of(&id("test.a")).unwrap());
        assert_eq!(Arc::strong_count(&a), 2);

        let taken = session.take_mods();
        assert_eq!(taken.len(), 2);
        assert!(session.taking_part().is_empty());
        assert!(session.mod_of(&id("test.a")).is_none());
        assert_eq!((session.places(&name), session.places(&lacked)), before);
        assert!(session.places("title:7952987A:x-none").is_empty());

        // The session holds the mods no more: letting the taken ones go
        // releases them.
        drop(taken);
        assert_eq!(Arc::strong_count(&a), 1);
    }

    #[test]
    fn a_winner_whose_met_claims_are_a_hold_and_an_edit_is_not_marked_holds_only() {
        let s = Setup::new();
        // A's tail holds bytes 0 to 99 of chunk 2 and changes bytes 0 to 9
        // of chunk 0: its claims are mixed, a hold's and an edit's. (A
        // piece has one edit in each chunk, so the mix is across requests.)
        s.put("a.larp", &mod_holding(&s.game, "test.a", 0..100, false));
        // B's tail meets both: held bytes of chunk 2 and changed ones of
        // chunk 0.
        s.put_mod(
            "b.larp",
            "test.b",
            &[("tail", 2, 50..60, 4), ("tail", 0, 5..6, 4)],
        );
        s.list(&[("test.b", "b.larp"), ("test.a", "a.larp")]);
        assert_eq!(
            piece(row(&s.load(), "b.larp"), "tail"),
            &beaten("test.a", "tail", false)
        );

        // B's tail meeting only the held bytes: marked.
        s.put_mod("b.larp", "test.b", &[("tail", 2, 50..60, 4)]);
        assert_eq!(
            piece(row(&s.load(), "b.larp"), "tail"),
            &held("test.a", "tail")
        );
    }

    #[test]
    fn a_winner_that_only_holds_on_the_shared_bytes_is_marked_so() {
        let s = Setup::new();
        // A's tail holds bytes 0 to 99 of chunk 2 and changes bytes of
        // chunk 0; B's tail changes bytes 50 to 59 of chunk 2.
        s.put("a.larp", &mod_holding(&s.game, "test.a", 0..100, false));
        s.put_mod("b.larp", "test.b", &[("tail", 2, 50..60, 4)]);
        s.list(&[("test.b", "b.larp"), ("test.a", "a.larp")]);
        let session = s.load();
        assert_eq!(
            piece(row(&session, "b.larp"), "tail"),
            &held("test.a", "tail")
        );
        let sentences = session.report.sentences();
        assert!(
            sentences
                .iter()
                .any(|l| l.contains("uses the same bytes (\"tail\")")),
            "{sentences:#?}"
        );

        // The winner changes them: not marked.
        s.list(&[("test.a", "a.larp"), ("test.b", "b.larp")]);
        let session = s.load();
        assert_eq!(
            piece(row(&session, "a.larp"), "tail"),
            &beaten("test.b", "tail", false)
        );
    }
}
