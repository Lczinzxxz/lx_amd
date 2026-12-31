//! Projects in the mods folder: previewed for their id, in place of the
//! mod files of that id.

// `vec![0..8]` is a list of one claim, not a mistaken range of numbers.
#![allow(clippy::single_range_in_vec_init)]

use std::path::Path;

use super::*;
use crate::check::{Folder, NoExtension};
use crate::manifest::Manifest;
use crate::order::{Entry, ORDER_FILE, Order, Source};
use crate::preview::{Choice, State};
use crate::project::PROJECT_FILE;
use crate::report::{ModReport, ModStatus, ProjectRow};
use crate::testkit::{Game, built_preview, manifest, mod_changing, mod_made_of, project_in};

/// A synthetic game, an empty mods folder, and an empty cache folder for
/// built previews.
struct Setup {
    game: Game,
    mods: tempfile::TempDir,
    cache: tempfile::TempDir,
}

impl Setup {
    fn new() -> Setup {
        Setup {
            game: Game::new(),
            mods: tempfile::tempdir().unwrap(),
            cache: tempfile::tempdir().unwrap(),
        }
    }

    fn mods(&self) -> &Path {
        self.mods.path()
    }

    fn cache(&self) -> &Path {
        self.cache.path()
    }

    fn folder(&self) -> Folder {
        Folder(self.game.path().to_path_buf())
    }

    /// Puts a file into the mods folder.
    fn put(&self, file: &str, bytes: &[u8]) {
        std::fs::write(self.mods().join(file), bytes).unwrap();
    }

    /// Saves the list: each (id, name, switched on), top to bottom. A name
    /// ending ".larp" names a file; any other, a project.
    fn list(&self, entries: &[(&str, &str, bool)]) {
        let mods = entries
            .iter()
            .map(|&(id, name, enabled)| Entry {
                id: ModId::parse(id).unwrap(),
                source: match name.ends_with(".larp") {
                    true => Source::File(name.into()),
                    false => Source::Project(name.into()),
                },
                enabled,
                if_other_files: None,
                answered_for: None,
            })
            .collect();
        Order { mods }.save(self.mods()).unwrap();
    }

    /// Reads the folder with the cache of built previews.
    fn load(&self) -> Session {
        load_with(
            self.mods(),
            &self.folder(),
            Some(self.cache()),
            &Capabilities::none(),
            &NoExtension,
        )
    }
}

/// A mod `id` at `version` whose piece "body" writes `byte` over the
/// first 8 bytes of chunk `chunk`.
fn versioned(s: &Setup, id: &str, version: [u32; 3], chunk: usize, byte: u8) -> Vec<u8> {
    let manifest = Manifest {
        version,
        ..manifest(id)
    };
    mod_made_of(&s.game, manifest, &[("body", chunk, 0..8, byte)])
}

/// A mod `id` whose piece "body" writes `byte` over the first 8 bytes of
/// chunk 0.
fn body(s: &Setup, id: &str, byte: u8) -> Vec<u8> {
    mod_changing(&s.game, id, &[("body", 0, 0..8, byte)])
}

/// The edit of a mod's piece "body" that writes `byte` over the first 8
/// bytes of chunk 0.
fn edit_of(s: &Setup, byte: u8) -> Vec<u8> {
    Mod::read(body(s, "a.any", byte)).unwrap().edit(0, 0)
}

fn fingerprint(seed: &[u8]) -> String {
    blake3::hash(seed).to_hex().to_string()
}

/// The state of the project `project` after a build that worked.
fn built(project: &str) -> State {
    State {
        project: project.into(),
        built_from: Some(fingerprint(b"built")),
        built_at: Some(1_700_000_000),
        failed_from: None,
        failed_files: None,
        choice: None,
    }
}

/// The state of the project `project` after a build that worked and a
/// later one that failed, and the player's `choice`.
fn failed(project: &str, choice: Option<Choice>) -> State {
    State {
        failed_from: Some(fingerprint(b"failed")),
        choice,
        ..built(project)
    }
}

/// Each row's (file, status, listed), top to bottom.
fn rows(session: &Session) -> Vec<(&str, &ModStatus, bool)> {
    session
        .report
        .mods
        .iter()
        .map(|r| (r.file.as_str(), &r.status, r.listed))
        .collect()
}

/// The first row for the file or project `file`.
fn row<'a>(session: &'a Session, file: &str) -> &'a ModReport {
    session
        .report
        .mods
        .iter()
        .find(|row| row.file == file)
        .unwrap_or_else(|| panic!("no row for {file}: {:#?}", session.report))
}

/// The (mod id, edit bytes) of every used edit, by file and offset.
fn applied(session: &Session) -> Vec<(String, Vec<u8>)> {
    session
        .patches("packs.bin")
        .iter()
        .flat_map(|patch| &patch.edits)
        .map(|edit| (edit.mod_id.to_string(), edit.data.clone()))
        .collect()
}

#[test]
fn a_preview_stands_in_for_the_installed_mod_of_its_id() {
    let s = Setup::new(); // game, mods folder, cache folder
    s.put("suit.larp", &versioned(&s, "a.suit", [9, 0, 0], 0, 0x11));
    s.list(&[("a.suit", "suit.larp", true)]);
    project_in(s.mods(), "suit-work", "a.suit");
    built_preview(
        s.cache(),
        "suit-work",
        &mod_changing(&s.game, "a.suit", &[("body", 0, 0..8, 0x22)]),
        &built("suit-work"),
    );
    let session = load_with(
        s.mods(),
        &s.folder(),
        Some(s.cache()),
        &Capabilities::none(),
        &NoExtension,
    );
    let rows: Vec<_> = session
        .report
        .mods
        .iter()
        .map(|r| (r.file.as_str(), &r.status, r.listed))
        .collect();
    assert_eq!(
        rows,
        [
            ("suit-work", &ModStatus::Used, true),
            ("suit.larp", &ModStatus::SetAside("suit-work".into()), false)
        ]
    );
    assert_eq!(
        session.patches("packs.bin")[0].edits[0].data,
        edit_of(&s, 0x22)
    ); // the preview's bytes

    // The row is the built mod's, under the project's name.
    let preview = row(&session, "suit-work");
    assert_eq!(preview.id, Some(ModId::parse("a.suit").unwrap()));
    assert_eq!(preview.name, "Test mod a.suit");
    assert!(preview.fit.is_some());
    assert_eq!(
        preview.project,
        Some(ProjectRow {
            earlier_build: false,
            built_at: Some(1_700_000_000),
            project_file: None,
        })
    );
    assert_eq!(session.about["suit-work"].manifest.id.as_str(), "a.suit");
    // The file set aside is not checked; what it says of itself is known.
    let set_aside = row(&session, "suit.larp");
    assert_eq!(set_aside.id, Some(ModId::parse("a.suit").unwrap()));
    assert_eq!(set_aside.name, "Test mod a.suit");
    assert_eq!(
        (set_aside.fit.as_ref(), set_aside.project.as_ref()),
        (None, None)
    );
    assert!(session.about.contains_key("suit.larp"));
    assert_eq!(
        session.report.sentences(),
        [
            "Mods, top to bottom; lower wins.",
            "\"Test mod a.suit\" (a mod project): used.",
            "\"suit.larp\": off while its project \"suit-work\" is in your mods folder. Take the \
             project out to use this file.",
        ]
    );
    assert!(!session.report.needs_player());
}

#[test]
fn a_project_s_build_takes_part_and_the_file_set_aside_does_not() {
    let s = Setup::new();
    let hat = mod_changing(&s.game, "a.hat", &[("hat", 1, 0..8, 0x33)]);
    s.put("suit.larp", &body(&s, "a.suit", 0x11));
    s.put("hat.larp", &hat);
    s.list(&[("a.suit", "suit-work", true)]);
    project_in(s.mods(), "suit-work", "a.suit");
    built_preview(
        s.cache(),
        "suit-work",
        &body(&s, "a.suit", 0x22),
        &built("suit-work"),
    );
    let session = s.load();
    let taking: Vec<(&str, Vec<u8>)> = session
        .taking_part()
        .iter()
        .map(|m| (m.manifest.id.as_str(), m.edit(0, 0)))
        .collect();
    // The build, by its bytes, then the mod not in the list yet.
    assert_eq!(
        taking,
        [
            ("a.suit", edit_of(&s, 0x22)),
            ("a.hat", Mod::read(hat).unwrap().edit(0, 0)),
        ]
    );

    // Not built: no mod of its id takes part, nor its file set aside.
    let s = Setup::new();
    s.put("suit.larp", &body(&s, "a.suit", 0x11));
    project_in(s.mods(), "suit-work", "a.suit");
    let session = s.load();
    assert!(session.taking_part().is_empty());
    assert!(session.mod_of(&ModId::parse("a.suit").unwrap()).is_none());
}

#[test]
fn without_a_cache_every_project_is_not_built() {
    let s = Setup::new();
    s.put("suit.larp", &body(&s, "a.suit", 0x11));
    project_in(s.mods(), "suit-work", "a.suit");
    built_preview(
        s.cache(),
        "suit-work",
        &body(&s, "a.suit", 0x22),
        &built("suit-work"),
    );
    for session in [
        load_with(
            s.mods(),
            &s.folder(),
            None,
            &Capabilities::none(),
            &NoExtension,
        ),
        load(s.mods(), &s.folder(), &Capabilities::none(), &NoExtension),
    ] {
        assert_eq!(
            rows(&session),
            [
                ("suit-work", &ModStatus::NotBuilt, false),
                ("suit.larp", &ModStatus::SetAside("suit-work".into()), false)
            ]
        );
        assert!(session.patches("packs.bin").is_empty());
        let preview = row(&session, "suit-work");
        assert_eq!(preview.name, "Test project suit-work");
        assert_eq!(preview.project, Some(ProjectRow::default()));
        assert!(!session.about.contains_key("suit-work"));
    }
    // With the cache, the build is used.
    assert_eq!(row(&s.load(), "suit-work").status, ModStatus::Used);
}

#[test]
fn a_build_that_carries_another_id_is_not_used() {
    let s = Setup::new();
    project_in(s.mods(), "suit-work", "a.suit");
    built_preview(
        s.cache(),
        "suit-work",
        &body(&s, "a.hat", 0x22),
        &built("suit-work"),
    );
    let session = s.load();
    assert_eq!(rows(&session), [("suit-work", &ModStatus::NotBuilt, false)]);
    assert!(session.patches("packs.bin").is_empty());
    assert!(session.about.is_empty());
    // Nor is a build that is not a mod.
    built_preview(s.cache(), "suit-work", b"not a mod", &built("suit-work"));
    assert_eq!(row(&s.load(), "suit-work").status, ModStatus::NotBuilt);
}

#[test]
fn the_state_decides_whether_the_build_is_used() {
    let s = Setup::new();
    project_in(s.mods(), "suit-work", "a.suit");
    let session = |state: &State| {
        built_preview(s.cache(), "suit-work", &body(&s, "a.suit", 0x22), state);
        s.load()
    };

    // The last build failed and the player chose the one before.
    let earlier = session(&failed("suit-work", Some(Choice::UseLast)));
    let preview = row(&earlier, "suit-work");
    assert_eq!(preview.status, ModStatus::Used);
    assert_eq!(
        preview.project,
        Some(ProjectRow {
            earlier_build: true,
            built_at: Some(1_700_000_000),
            project_file: None,
        })
    );
    assert_eq!(applied(&earlier), [("a.suit".into(), edit_of(&s, 0x22))]);
    assert_eq!(
        earlier.report.sentences()[1],
        "\"Test mod a.suit\" (a mod project): used. Its last build failed, so an \
         earlier build is used. It is not in your list yet, so it counts as below every mod in \
         your list."
    );
    let table: toml::Table = toml::from_str(&earlier.report.to_toml()).unwrap();
    let toml_row = &table["mod"].as_array().unwrap()[0];
    assert_eq!(toml_row["project"].as_bool(), Some(true));
    assert_eq!(toml_row["earlier_build"].as_bool(), Some(true));

    // It failed and the player has not chosen: it waits for them.
    let waiting = session(&failed("suit-work", None));
    assert_eq!(
        row(&waiting, "suit-work").status,
        ModStatus::DidNotBuild { waiting: true }
    );
    assert!(waiting.patches("packs.bin").is_empty());
    assert!(waiting.report.needs_player());

    // They chose to play without it.
    let without = session(&failed("suit-work", Some(Choice::Without)));
    assert_eq!(
        row(&without, "suit-work").status,
        ModStatus::DidNotBuild { waiting: false }
    );
    assert!(without.patches("packs.bin").is_empty());
    assert!(!without.report.needs_player());
}

#[test]
fn a_state_that_names_another_project_is_ignored() {
    let s = Setup::new();
    project_in(s.mods(), "suit-work", "a.suit");
    let other = failed("other-work", Some(Choice::Without));
    built_preview(s.cache(), "suit-work", &body(&s, "a.suit", 0x22), &other);
    let session = s.load();
    // As though there were no state: the build there is used.
    let preview = row(&session, "suit-work");
    assert_eq!(preview.status, ModStatus::Used);
    assert_eq!(preview.project, Some(ProjectRow::default()));
    assert_eq!(applied(&session), [("a.suit".into(), edit_of(&s, 0x22))]);
}

#[test]
fn a_refused_project_file_or_name_is_a_refused_row() {
    let s = Setup::new();
    s.put("one.larp", &body(&s, "a.one", 0x11));
    let dir = project_in(s.mods(), "suit-work", "a.suit");
    std::fs::write(
        dir.join(PROJECT_FILE),
        "format = 0\nid = \"a.suit\"\nname = \"Suit\"\nbuilder = \"/bin/sh\"\n",
    )
    .unwrap();
    // A folder Windows would read as another.
    project_in(s.mods(), "tail.", "a.tail");
    // One more, in the earlier trial format as well: the project file is
    // looked for first.
    let both = project_in(s.mods(), "hat-work", "a.hat");
    std::fs::write(both.join("mod.toml"), "x = 1\n").unwrap();
    // Not listed: no id is known for it (a listed one acts as a build that
    // failed, below).
    s.list(&[("a.one", "one.larp", true)]);
    let session = s.load();
    let statuses: Vec<_> = rows(&session)
        .into_iter()
        .map(|(file, status, listed)| (file, matches!(status, ModStatus::Refused(_)), listed))
        .collect();
    assert_eq!(
        statuses,
        [
            ("one.larp", false, true),
            ("hat-work", false, false),
            ("suit-work", true, false),
            ("tail.", true, false),
        ]
    );
    let refused = |file: &str| match &row(&session, file).status {
        ModStatus::Refused(why) => why.clone(),
        other => panic!("{file}: {other:?}"),
    };
    assert!(
        refused("suit-work").starts_with("This project's larp-project.toml gives `builder`"),
        "{}",
        refused("suit-work")
    );
    assert!(
        refused("tail.").starts_with("The folder name \"tail.\" ends in a space or a dot"),
        "{}",
        refused("tail.")
    );
    for file in ["suit-work", "tail.", "hat-work"] {
        assert_eq!(
            row(&session, file).project,
            Some(ProjectRow::default()),
            "{file}"
        );
    }
    assert_eq!(row(&session, "suit-work").id, None);
    assert_eq!(row(&session, "hat-work").status, ModStatus::NotBuilt);
    assert_eq!(row(&session, "one.larp").status, ModStatus::Used);
    assert!(session.report.sentences().contains(&format!(
        "\"suit-work\": not used. {}",
        refused("suit-work")
    )));
}

/// A project the list names whose project file is refused, or cannot be
/// read, acts as a project whose build failed, for the entry's id: the
/// files of that id are set aside; it waits for the player once a build of
/// it was tried and failed, and follows their choice; what the reader said
/// of the file comes with its row.
#[test]
fn a_listed_project_whose_file_cannot_be_used_acts_as_a_failed_build() {
    let s = Setup::new();
    s.put("suit.larp", &body(&s, "a.suit", 0x11));
    let dir = project_in(s.mods(), "suit-work", "a.suit");
    std::fs::write(
        dir.join(PROJECT_FILE),
        "format = 0\nid = \"a.suit\"\nname = \"Suit\"\nbuilder = \"Modkit\"\n",
    )
    .unwrap();
    s.list(&[("a.suit", "suit-work", true)]);
    let words = |session: &Session| {
        let row = row(session, "suit-work");
        row.project.as_ref().unwrap().project_file.clone().unwrap()
    };

    // Not tried yet: not built, and the installed file is set aside.
    let session = s.load();
    assert_eq!(
        rows(&session),
        [
            ("suit-work", &ModStatus::NotBuilt, true),
            ("suit.larp", &ModStatus::SetAside("suit-work".into()), false),
        ]
    );
    let why = words(&session);
    assert!(
        why.starts_with("This project's larp-project.toml gives `builder` as \"Modkit\""),
        "{why}"
    );
    assert_eq!(
        row(&session, "suit-work").id,
        Some(ModId::parse("a.suit").unwrap())
    );
    assert!(
        session.report.notes.is_empty(),
        "{:?}",
        session.report.notes
    );
    assert!(applied(&session).is_empty());

    // Tried and failed, with no choice: it waits, and its sentence says
    // what the reader said.
    built_preview(
        s.cache(),
        "suit-work",
        &body(&s, "a.suit", 0x22),
        &failed("suit-work", None),
    );
    let session = s.load();
    assert_eq!(
        row(&session, "suit-work").status,
        ModStatus::DidNotBuild { waiting: true }
    );
    assert!(session.report.needs_player());
    assert!(
        session
            .report
            .sentences()
            .iter()
            .any(|line| line.contains(&why)),
        "{:?}",
        session.report.sentences()
    );
    assert!(applied(&session).is_empty());
    assert!(
        session.report.to_toml().contains("project_file = "),
        "{}",
        session.report.to_toml()
    );

    // The player chose the last build that worked: it is used.
    built_preview(
        s.cache(),
        "suit-work",
        &body(&s, "a.suit", 0x22),
        &failed("suit-work", Some(Choice::UseLast)),
    );
    let session = s.load();
    assert_eq!(row(&session, "suit-work").status, ModStatus::Used);
    assert!(
        row(&session, "suit-work")
            .project
            .as_ref()
            .unwrap()
            .earlier_build
    );
    assert_eq!(applied(&session), [("a.suit".into(), edit_of(&s, 0x22))]);
    assert!(!session.report.needs_player());

    // Play without it: nothing of the id is used, and nothing waits.
    built_preview(
        s.cache(),
        "suit-work",
        &body(&s, "a.suit", 0x22),
        &failed("suit-work", Some(Choice::Without)),
    );
    let session = s.load();
    assert_eq!(
        row(&session, "suit-work").status,
        ModStatus::DidNotBuild { waiting: false }
    );
    assert!(applied(&session).is_empty());
    assert!(!session.report.needs_player());

    // A project file that cannot be read, here a link that leads round in
    // a circle, is said to be so, not refused.
    std::fs::remove_file(dir.join(PROJECT_FILE)).unwrap();
    std::os::unix::fs::symlink(PROJECT_FILE, dir.join(PROJECT_FILE)).unwrap();
    let session = s.load();
    assert_eq!(
        row(&session, "suit-work").status,
        ModStatus::DidNotBuild { waiting: false }
    );
    let why = words(&session);
    assert!(
        why.starts_with("This project's larp-project.toml cannot be read:"),
        "{why}"
    );
    assert_eq!(
        row(&session, "suit.larp").status,
        ModStatus::SetAside("suit-work".into())
    );

    // The list naming it no more: left alone again, as no id is known for
    // it; the installed file is used.
    s.list(&[]);
    let session = s.load();
    assert_eq!(rows(&session), [("suit.larp", &ModStatus::Used, false)]);
}

#[test]
fn an_entry_naming_a_project_the_folder_does_not_hold_is_missing_in_its_place() {
    let s = Setup::new();
    s.put("one.larp", &body(&s, "a.one", 0x11));
    s.put(
        "two.larp",
        &mod_changing(&s.game, "a.two", &[("tail", 1, 0..8, 0x33)]),
    );
    s.list(&[
        ("a.one", "one.larp", true),
        ("a.suit", "suit-work", true),
        ("a.two", "two.larp", true),
    ]);
    let session = s.load();
    assert_eq!(
        rows(&session),
        [
            ("one.larp", &ModStatus::Used, true),
            ("suit-work", &ModStatus::Missing, true),
            ("two.larp", &ModStatus::Used, true),
        ]
    );
    let missing = row(&session, "suit-work");
    assert_eq!(missing.id, Some(ModId::parse("a.suit").unwrap()));
    assert_eq!(missing.project, Some(ProjectRow::default()));
    assert!(
        session.report.notes.is_empty(),
        "{:?}",
        session.report.notes
    );
    assert_eq!(
        session.report.sentences()[2],
        "\"suit-work\": named in your list but not in the folder."
    );
}

/// The project went away, and a mod file of its id is installed: that
/// file keeps the entry's place, on the entry's terms, until the project
/// is back.
#[test]
fn the_installed_file_of_a_gone_project_keeps_the_entry_s_place() {
    let s = Setup::new();
    s.put("one.larp", &body(&s, "a.one", 0x11));
    s.put(
        "two.larp",
        &mod_changing(&s.game, "a.two", &[("tail", 1, 0..8, 0x33)]),
    );
    // It changes what the mod below it changes, so its place shows.
    s.put(
        "suit.larp",
        &mod_changing(&s.game, "a.suit", &[("tail", 1, 0..8, 0x22)]),
    );
    s.list(&[
        ("a.one", "one.larp", true),
        ("a.suit", "suit-work", true),
        ("a.two", "two.larp", true),
    ]);
    let session = s.load();
    assert_eq!(
        rows(&session),
        [
            ("one.larp", &ModStatus::Used, true),
            ("suit.larp", &ModStatus::DoingNothing, true),
            ("two.larp", &ModStatus::Used, true),
        ]
    );
    assert_eq!(row(&session, "suit.larp").project, None);
    assert_eq!(
        session.report.notes,
        [
            "Your list names the project \"suit-work\" for \"Test mod a.suit\", but that project \
             is not in your mods folder now, so the installed file \"suit.larp\" takes its \
             place."
        ]
    );
    let sentences = session.report.sentences();
    assert!(
        sentences
            .iter()
            .all(|line| !line.contains("not in your list yet")),
        "{sentences:#?}"
    );

    // The list is not changed: it still names the project.
    let mut order = Order::load(s.mods()).unwrap();
    assert_eq!(order.add_found(&session.report), Vec::<ModId>::new());
    order.save(s.mods()).unwrap();
    let saved = Order::load(s.mods()).unwrap();
    assert_eq!(saved.mods[1].project(), Some("suit-work"));

    // On the entry's terms: switched off, it is switched off.
    s.list(&[
        ("a.one", "one.larp", true),
        ("a.suit", "suit-work", false),
        ("a.two", "two.larp", true),
    ]);
    let session = s.load();
    assert_eq!(row(&session, "suit.larp").status, ModStatus::SwitchedOff);
    // Not used, so the note does not say it is.
    assert_eq!(
        session.report.notes,
        [
            "Your list names the project \"suit-work\" for \"Test mod a.suit\", but that project \
             is not in your mods folder now, so the installed file \"suit.larp\" takes its \
             place."
        ]
    );

    // The project is back: it is previewed in that same place.
    s.list(&[
        ("a.one", "one.larp", true),
        ("a.suit", "suit-work", true),
        ("a.two", "two.larp", true),
    ]);
    project_in(s.mods(), "suit-work", "a.suit");
    built_preview(
        s.cache(),
        "suit-work",
        &mod_changing(&s.game, "a.suit", &[("hat", 3, 0..8, 0x44)]),
        &built("suit-work"),
    );
    let session = s.load();
    assert_eq!(
        rows(&session),
        [
            ("one.larp", &ModStatus::Used, true),
            ("suit-work", &ModStatus::Used, true),
            ("two.larp", &ModStatus::Used, true),
            ("suit.larp", &ModStatus::SetAside("suit-work".into()), false),
        ]
    );
    assert!(
        session.report.notes.is_empty(),
        "{:?}",
        session.report.notes
    );
}

/// The entry's folder holds another id's project, and a mod file of the
/// entry's id is installed: that file keeps the entry's place.
#[test]
fn the_installed_file_keeps_the_place_of_an_entry_whose_folder_holds_another_project() {
    let s = Setup::new();
    project_in(s.mods(), "suit-work", "a.hat");
    s.put("suit.larp", &body(&s, "a.suit", 0x22));
    s.put(
        "two.larp",
        &mod_changing(&s.game, "a.two", &[("tail", 1, 0..8, 0x33)]),
    );
    s.list(&[("a.suit", "suit-work", true), ("a.two", "two.larp", true)]);
    let session = s.load();
    assert_eq!(
        rows(&session),
        [
            ("suit.larp", &ModStatus::Used, true),
            ("two.larp", &ModStatus::Used, true),
            ("suit-work", &ModStatus::NotBuilt, false),
        ]
    );
    assert_eq!(
        session.report.notes,
        [
            "Your list names the project \"suit-work\" for \"Test mod a.suit\", but that folder \
             holds \"Test project suit-work\" now, so the installed file \"suit.larp\" takes \
             its place."
        ]
    );
}

/// Two installed files of one version, and the list names neither: both
/// take the entry's place, and neither is used.
#[test]
fn installed_files_of_one_version_take_a_gone_project_s_place_unused() {
    let s = Setup::new();
    s.put("suit-1.larp", &body(&s, "a.suit", 0x22));
    s.put("suit-2.larp", &body(&s, "a.suit", 0x33));
    s.list(&[("a.suit", "suit-work", true)]);
    let session = s.load();
    assert_eq!(
        rows(&session),
        [
            (
                "suit-1.larp",
                &ModStatus::SameAs("suit-2.larp".into()),
                true
            ),
            (
                "suit-2.larp",
                &ModStatus::SameAs("suit-1.larp".into()),
                true
            ),
        ]
    );
    assert_eq!(
        session.report.notes,
        [
            "Your list names the project \"suit-work\" for \"Test mod a.suit\", but that project \
             is not in your mods folder now, so the installed files of that mod take its place."
        ]
    );
}

#[test]
fn an_entry_naming_a_project_of_another_id_is_holds_another() {
    let s = Setup::new();
    project_in(s.mods(), "suit-work", "a.hat");
    s.list(&[("a.suit", "suit-work", true)]);
    let session = s.load();
    assert_eq!(
        rows(&session),
        [
            (
                "suit-work",
                &ModStatus::HoldsAnother("Test project suit-work".into()),
                true
            ),
            ("suit-work", &ModStatus::NotBuilt, false),
        ]
    );
    let expects = &session.report.mods[0];
    assert_eq!(expects.id, Some(ModId::parse("a.suit").unwrap()));
    assert_eq!(expects.project, Some(ProjectRow::default()));
    assert_eq!(
        session.report.mods[1].id,
        Some(ModId::parse("a.hat").unwrap())
    );
}

#[test]
fn of_two_projects_of_one_id_the_one_the_list_names_is_used_else_the_first_by_name() {
    let s = Setup::new();
    s.put("suit.larp", &body(&s, "a.suit", 0x11));
    project_in(s.mods(), "b-work", "a.suit");
    project_in(s.mods(), "a-work", "a.suit");
    built_preview(
        s.cache(),
        "a-work",
        &body(&s, "a.suit", 0x22),
        &built("a-work"),
    );
    built_preview(
        s.cache(),
        "b-work",
        &body(&s, "a.suit", 0x33),
        &built("b-work"),
    );
    let session = s.load();
    assert_eq!(
        rows(&session),
        [
            ("a-work", &ModStatus::Used, false),
            ("b-work", &ModStatus::SameAs("a-work".into()), false),
            ("suit.larp", &ModStatus::SetAside("a-work".into()), false),
        ]
    );
    assert_eq!(applied(&session), [("a.suit".into(), edit_of(&s, 0x22))]);
    // The list naming the second: the second is used, in its place, with
    // no note, and the list is not changed to name the first.
    s.put(
        "one.larp",
        &mod_changing(&s.game, "a.one", &[("tail", 1, 0..8, 0x44)]),
    );
    s.list(&[("a.suit", "b-work", true), ("a.one", "one.larp", true)]);
    let session = s.load();
    assert_eq!(
        rows(&session),
        [
            ("b-work", &ModStatus::Used, true),
            ("a-work", &ModStatus::SameAs("b-work".into()), true),
            ("one.larp", &ModStatus::Used, true),
            ("suit.larp", &ModStatus::SetAside("b-work".into()), false),
        ]
    );
    assert!(
        session.report.notes.is_empty(),
        "{:?}",
        session.report.notes
    );
    assert!(applied(&session).contains(&("a.suit".into(), edit_of(&s, 0x33))));
    let mut order = Order::load(s.mods()).unwrap();
    let before = order.clone();
    assert_eq!(order.add_found(&session.report), []);
    assert_eq!(order, before);
    // The list naming one that is gone: the first by name, with a note.
    s.list(&[("a.suit", "c-work", true), ("a.one", "one.larp", true)]);
    let session = s.load();
    assert_eq!(
        rows(&session)[..2],
        [
            ("a-work", &ModStatus::Used, true),
            ("b-work", &ModStatus::SameAs("a-work".into()), true),
        ]
    );
    assert_eq!(session.report.notes.len(), 1, "{:?}", session.report.notes);
}

#[test]
fn a_switched_off_preview_is_switched_off_whatever_its_build() {
    let s = Setup::new();
    project_in(s.mods(), "suit-work", "a.suit");
    s.list(&[("a.suit", "suit-work", false)]);
    for state in [
        Some(built("suit-work")),
        Some(failed("suit-work", None)),
        None,
    ] {
        let _ = std::fs::remove_dir_all(crate::preview::folder(s.cache(), "suit-work"));
        if let Some(state) = &state {
            built_preview(s.cache(), "suit-work", &body(&s, "a.suit", 0x22), state);
        }
        let session = s.load();
        assert_eq!(
            rows(&session),
            [("suit-work", &ModStatus::SwitchedOff, true)],
            "{state:?}"
        );
        assert!(session.patches("packs.bin").is_empty());
        assert!(!session.report.needs_player());
        let name = match state {
            Some(_) => "Test mod a.suit",
            None => "Test project suit-work",
        };
        assert_eq!(
            session.report.sentences()[1],
            format!("\"{name}\" (a mod project): switched off in your list.")
        );
    }
}

#[test]
fn the_list_takes_in_a_project_at_the_bottom_or_in_its_id_s_place() {
    let s = Setup::new();
    s.put("one.larp", &body(&s, "a.one", 0x11));
    s.put(
        "suit.larp",
        &mod_changing(&s.game, "a.suit", &[("tail", 1, 0..8, 0x22)]),
    );
    s.put(
        "two.larp",
        &mod_changing(&s.game, "a.two", &[("ears", 2, 0..8, 0x33)]),
    );
    // Not listed yet: a file of an id whose project is here too, and a
    // new file and a new project around it by id.
    s.put("hat.larp", &body(&s, "a.hat", 0x44));
    project_in(s.mods(), "hat-work", "a.hat");
    s.put(
        "cap.larp",
        &mod_changing(&s.game, "a.cap", &[("cap", 3, 0..8, 0x55)]),
    );
    project_in(s.mods(), "new-work", "a.new");
    project_in(s.mods(), "suit-work", "a.suit");
    // The list names the file of the project's id, switched off.
    s.list(&[
        ("a.one", "one.larp", true),
        ("a.suit", "suit.larp", false),
        ("a.two", "two.larp", true),
    ]);

    let session = s.load();
    assert_eq!(
        rows(&session),
        [
            ("one.larp", &ModStatus::Used, true),
            ("suit-work", &ModStatus::SwitchedOff, true),
            ("two.larp", &ModStatus::Used, true),
            ("cap.larp", &ModStatus::Used, false),
            ("hat-work", &ModStatus::NotBuilt, false),
            ("hat.larp", &ModStatus::SetAside("hat-work".into()), false),
            ("new-work", &ModStatus::NotBuilt, false),
            ("suit.larp", &ModStatus::SetAside("suit-work".into()), false),
        ]
    );
    let mut order = Order::load(s.mods()).unwrap();
    let ids = |texts: &[&str]| -> Vec<ModId> {
        texts
            .iter()
            .map(|text| ModId::parse(text).unwrap())
            .collect()
    };
    assert_eq!(
        order.add_found(&session.report),
        ids(&["a.cap", "a.hat", "a.new"])
    );
    order.save(s.mods()).unwrap();
    let text = std::fs::read_to_string(s.mods().join(ORDER_FILE)).unwrap();
    let body_of_list = &text[text.find("format").unwrap()..];
    assert_eq!(
        body_of_list,
        "format = 0\n\
         \n[[mod]]\nid = \"a.one\"\nfile = \"one.larp\"\nenabled = true\n\
         \n[[mod]]\nid = \"a.suit\"\nproject = \"suit-work\"\nenabled = false\n\
         \n[[mod]]\nid = \"a.two\"\nfile = \"two.larp\"\nenabled = true\n\
         \n[[mod]]\nid = \"a.cap\"\nfile = \"cap.larp\"\nenabled = true\n\
         \n[[mod]]\nid = \"a.hat\"\nproject = \"hat-work\"\nenabled = true\n\
         \n[[mod]]\nid = \"a.new\"\nproject = \"new-work\"\nenabled = true\n"
    );
    // Once taken in, nothing more is.
    let session = s.load();
    assert!(
        session
            .report
            .mods
            .iter()
            .all(|row| row.listed || matches!(row.status, ModStatus::SetAside(_)))
    );
    let before = order.clone();
    assert_eq!(order.add_found(&session.report), Vec::<ModId>::new());
    assert_eq!(order, before);
}

/// A real folder (Review Focus 5) and a link to one are previewed alike.
#[cfg(unix)]
#[test]
fn a_project_that_is_a_link_is_previewed_as_a_real_folder_is() {
    let s = Setup::new();
    let elsewhere = tempfile::tempdir().unwrap();
    let target = project_in(elsewhere.path(), "the-suit", "a.suit");
    std::os::unix::fs::symlink(&target, s.mods().join("suit-work")).unwrap();
    s.put("suit.larp", &versioned(&s, "a.suit", [9, 0, 0], 0, 0x11));
    s.list(&[("a.suit", "suit.larp", true)]);
    built_preview(
        s.cache(),
        "suit-work",
        &body(&s, "a.suit", 0x22),
        &built("suit-work"),
    );
    let session = s.load();
    assert_eq!(
        rows(&session),
        [
            ("suit-work", &ModStatus::Used, true),
            ("suit.larp", &ModStatus::SetAside("suit-work".into()), false)
        ]
    );
    assert_eq!(applied(&session), [("a.suit".into(), edit_of(&s, 0x22))]);
    // It is named by the link's name, not its target's.
    assert_eq!(row(&session, "suit-work").name, "Test mod a.suit");
}

/// The project went away (Review Focus 1): the link points at nothing.
#[cfg(unix)]
#[test]
fn a_link_to_nothing_listed_as_a_project_is_missing_and_the_others_are_used() {
    let s = Setup::new();
    s.put("one.larp", &body(&s, "a.one", 0x11));
    std::os::unix::fs::symlink(s.mods().join("gone"), s.mods().join("suit-work")).unwrap();
    built_preview(
        s.cache(),
        "suit-work",
        &body(&s, "a.suit", 0x22),
        &built("suit-work"),
    );
    s.list(&[("a.one", "one.larp", true), ("a.suit", "suit-work", true)]);
    let session = s.load();
    assert_eq!(
        rows(&session),
        [
            ("one.larp", &ModStatus::Used, true),
            ("suit-work", &ModStatus::Missing, true),
        ]
    );
    assert_eq!(applied(&session), [("a.one".into(), edit_of(&s, 0x11))]);
    assert!(!session.report.needs_player());
}

#[test]
fn installed_file_is_the_newest_of_the_id_s_files() {
    let s = Setup::new();
    let id = ModId::parse("a.suit").unwrap();
    assert_eq!(installed_file(s.mods(), &id, &NoExtension), None);
    s.put("b-suit.larp", &versioned(&s, "a.suit", [1, 0, 0], 0, 0x11));
    s.put("c-suit.larp", &versioned(&s, "a.suit", [1, 2, 0], 0, 0x22));
    s.put("a-hat.larp", &versioned(&s, "a.hat", [9, 0, 0], 0, 0x33));
    s.put("a-broken.larp", b"not a mod");
    // A project of the id changes nothing.
    project_in(s.mods(), "suit-work", "a.suit");
    assert_eq!(
        installed_file(s.mods(), &id, &NoExtension),
        Some("c-suit.larp".into())
    );
    // Of two of the newest version, the first by name.
    s.put("a-suit.larp", &versioned(&s, "a.suit", [1, 2, 0], 0, 0x44));
    assert_eq!(
        installed_file(s.mods(), &id, &NoExtension),
        Some("a-suit.larp".into())
    );
    assert_eq!(
        installed_file(s.mods(), &ModId::parse("a.none").unwrap(), &NoExtension),
        None
    );
}

#[test]
fn loading_previews_writes_nothing() {
    let s = Setup::new();
    s.put("suit.larp", &body(&s, "a.suit", 0x11));
    project_in(s.mods(), "suit-work", "a.suit");
    built_preview(
        s.cache(),
        "suit-work",
        &body(&s, "a.suit", 0x22),
        &failed("suit-work", None),
    );
    let snapshot = |dir: &Path| -> Vec<(std::path::PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                match path.is_dir() {
                    true => stack.push(path),
                    false => out.push((path.clone(), std::fs::read(&path).unwrap())),
                }
            }
        }
        out.sort();
        out
    };
    let before = (snapshot(s.mods()), snapshot(s.cache()));
    let session = s.load();
    assert_eq!(
        row(&session, "suit-work").status,
        ModStatus::DidNotBuild { waiting: true }
    );
    assert_eq!((snapshot(s.mods()), snapshot(s.cache())), before);
}

/// A folder whose insides cannot be looked at may or may not be a
/// project: it is left alone, as any folder that is not one is.
#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_looked_into_is_left_alone() {
    use std::os::unix::fs::PermissionsExt;
    let s = Setup::new();
    s.put("one.larp", &body(&s, "a.one", 0x11));
    let locked = project_in(s.mods(), "locked", "a.suit");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let session = s.load();
    // Where permissions do not hold, as for root, it is read.
    let readable = std::fs::read_dir(&locked).is_ok();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    if !readable {
        assert_eq!(rows(&session), [("one.larp", &ModStatus::Used, false)]);
    }
}

/// An earlier build is said to be used only when it takes part: not when
/// its entry is switched off, nor while it waits for an answer.
#[test]
fn an_earlier_build_that_takes_no_part_is_not_said_to_be_used() {
    let s = Setup::new();
    project_in(s.mods(), "suit-work", "a.suit");
    let earlier = failed("suit-work", Some(Choice::UseLast));
    let marked = |session: &Session| {
        let table: toml::Table = toml::from_str(&session.report.to_toml()).unwrap();
        let row = &table["mod"].as_array().unwrap()[0];
        (
            row["status"].as_str().unwrap().to_owned(),
            row.get("earlier_build").is_some(),
            row["project"].as_bool(),
        )
    };

    built_preview(s.cache(), "suit-work", &body(&s, "a.suit", 0x22), &earlier);
    s.list(&[("a.suit", "suit-work", false)]);
    let session = s.load();
    assert_eq!(
        row(&session, "suit-work").project,
        Some(ProjectRow {
            earlier_build: false,
            built_at: Some(1_700_000_000),
            project_file: None,
        })
    );
    assert_eq!(marked(&session), ("switched-off".into(), false, Some(true)));

    // A build made for other game files waits for an answer.
    let other_files = crate::testkit::with_index(body(&s, "a.suit", 0x22), |index, _| {
        index.chunks[0].source = crate::index::Source::Game { original: [0; 32] };
    });
    built_preview(s.cache(), "suit-work", &other_files, &earlier);
    s.list(&[("a.suit", "suit-work", true)]);
    let session = s.load();
    assert_eq!(
        marked(&session),
        ("waiting-for-answer".into(), false, Some(true))
    );

    // Taking part, it is.
    built_preview(s.cache(), "suit-work", &body(&s, "a.suit", 0x22), &earlier);
    assert_eq!(marked(&s.load()), ("used".into(), true, Some(true)));
}
