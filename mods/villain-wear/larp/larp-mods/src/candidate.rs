//! What adding one mod file to the mods folder would do, worked out before
//! anything is copied: what the file says of itself, which of its pieces
//! fit the player's game files, how it stands beside a mod or a project of
//! its id the folder holds, and whose pieces it would win over. Who wins is worked out
//! by the code [`load`](crate::load) uses, with the file standing where it
//! would land.

use std::cmp::Ordering;
use std::path::Path;

use crate::check::{self, GameFiles, PieceFit};
use crate::index::Piece;
use crate::manifest::ModId;
use crate::order::{Entry, IfOtherFiles, Order, Source};
use crate::package::Mod;
use crate::report::{PieceStatus, Report};
use crate::resolve::{self, About, Found, STAND_IN};
use crate::{Capabilities, Refusal};

/// What adding one mod file would do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub about: About,
    /// The BLAKE3 of the whole file, as `Mod::file_hash`.
    pub file_hash: [u8; 32],
    /// Each piece, in the index's order, and whether it fits the player's
    /// game files.
    pub pieces: Vec<(Piece, PieceFit)>,
    pub standing: Standing,
    /// The pieces of other mods this one would win over where it would
    /// land, top to bottom.
    pub wins_over: Vec<WinsOver>,
}

/// How the file stands beside a mod of its id the folder holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// The folder holds the project `project` of this id, previewed in its
    /// place whatever the versions: the file would be set aside.
    Previewed { project: String },
    /// No mod of this id is in the folder or the list: it would go to the
    /// bottom, switched on.
    New,
    /// The folder holds an older version in `file`: this one would take its
    /// place.
    Newer { file: String, have: [u32; 3] },
    /// The folder holds this same version in `file` (`same_bytes`: the very
    /// same file).
    Same { file: String, same_bytes: bool },
    /// The folder holds a newer version in `file`.
    Older { file: String, have: [u32; 3] },
}

/// The pieces of one other mod the file would win over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinsOver {
    pub mod_id: ModId,
    pub mod_name: String,
    /// (this mod's piece label, the other mod's piece label)
    pub pieces: Vec<(String, String)>,
}

/// What adding the mod file at `path` to the mods folder `mods_dir` would
/// do. Reads and writes nothing but `path` and what `load` reads. A file
/// that is not a mod is a refusal with one sentence; so is a list that
/// cannot be read, with the list's sentence.
///
/// `wins_over` is worked out by the code `load` uses, with the file
/// standing where it would land (the bottom of the list for
/// [`Standing::New`], its id's place for [`Standing::Newer`]), switched on,
/// and its pieces that do not fit left out. For [`Standing::Previewed`],
/// [`Standing::Same`] and [`Standing::Older`] it is empty. No project's
/// build is read: the folder's projects take part as not built. When the list names the id for a file
/// that does not hold that mod, the standing is still [`Standing::New`]:
/// the file would go to the bottom, and that entry is the caller's to
/// settle.
///
/// The pieces are checked, and who wins worked out, for a loader with
/// `capabilities` and `extension`: a piece that needs one it lacks is
/// [`PieceFit::Lacks`], and is left out of `wins_over`. A file `extension`
/// does not accept is a refusal with its sentence, and a mod of the folder
/// it does not accept is refused as `load` refuses it.
pub fn candidate(
    mods_dir: &Path,
    game: &dyn GameFiles,
    path: &Path,
    capabilities: &Capabilities,
    extension: &dyn check::Extension,
) -> Result<Candidate, Refusal> {
    let mut order = Order::load(mods_dir)?;
    let m = Mod::open(path)?;
    extension.accept(&m)?;
    let fit = check::check(&m, game, capabilities, extension);
    let pieces = m
        .index
        .pieces
        .iter()
        .map(|piece| {
            let fits = fit.pieces.get(&piece.name).cloned();
            (piece.clone(), fits.unwrap_or(PieceFit::Fits))
        })
        .collect();
    let mut found = resolve::list(mods_dir, None, extension);
    found.take_listed(&order, None, extension);
    let standing = standing(&order, &found, &m);
    let (about, file_hash, id) = (About::of(&m), m.file_hash, m.manifest.id.clone());
    let wins_over = match standing {
        Standing::Previewed { .. } | Standing::Same { .. } | Standing::Older { .. } => Vec::new(),
        Standing::New | Standing::Newer { .. } => {
            // Switched on, its pieces that do not fit left out: the terms
            // of a mod the player answered to use what fits.
            let terms = Entry {
                id: id.clone(),
                source: Source::File(STAND_IN.to_owned()),
                enabled: true,
                if_other_files: Some(IfOtherFiles::UseWhatFits),
                answered_for: Some(fit.fingerprint()),
            };
            if standing == Standing::New {
                order.remove(&id);
                order.mods.push(terms.clone());
            }
            let stand_in = Some((m, &terms));
            let (report, _, _) =
                resolve::decide(&order, found, stand_in, game, capabilities, extension);
            beaten(&report, &id)
        }
    };
    Ok(Candidate {
        about,
        file_hash,
        pieces,
        standing,
        wins_over,
    })
}

/// How `m` stands beside the projects and mods of its id in the folder
/// `found`: the project `load` uses for the id, if any; else the mod file
/// it keeps of them.
fn standing(order: &Order, found: &Found, m: &Mod) -> Standing {
    let id = &m.manifest.id;
    // As `load` takes it: the project the list's entry names, else the
    // first by name.
    let named = order
        .mods
        .iter()
        .find(|entry| entry.id == *id)
        .and_then(|entry| entry.project());
    let mut projects = found.previews.iter().filter(|p| p.id == *id);
    let used = match projects.clone().find(|p| Some(p.name.as_str()) == named) {
        Some(p) => Some(p),
        None => projects.next(),
    };
    if let Some(p) = used {
        return Standing::Previewed {
            project: p.name.clone(),
        };
    }
    let same_id = || {
        found
            .opened
            .iter()
            .filter(move |(_, other)| other.manifest.id == *id)
    };
    if same_id().next().is_none() {
        return Standing::New;
    }
    let named = order
        .mods
        .iter()
        .find(|entry| entry.id == *id)
        .and_then(Entry::file);
    let versions = same_id().map(|(file, other)| (file.as_str(), other.manifest.version));
    let kept = resolve::kept(versions, named);
    let (have, file) = (kept.newest, kept.or_first());
    match m.manifest.version.cmp(&have) {
        Ordering::Greater => Standing::Newer { file, have },
        Ordering::Less => Standing::Older { file, have },
        Ordering::Equal => match same_id().find(|(_, other)| other.file_hash == m.file_hash) {
            Some((same, _)) => Standing::Same {
                file: same.clone(),
                same_bytes: true,
            },
            None => Standing::Same {
                file,
                same_bytes: false,
            },
        },
    }
}

/// The pieces of other mods in `report` that the mod `id` beats, mod by
/// mod, top to bottom.
fn beaten(report: &Report, id: &ModId) -> Vec<WinsOver> {
    report
        .mods
        .iter()
        .filter_map(|row| {
            let pieces: Vec<(String, String)> = row
                .pieces
                .iter()
                .filter_map(|piece| match &piece.status {
                    PieceStatus::BeatenBy {
                        mod_id,
                        piece_label,
                        ..
                    } if mod_id == id => Some((piece_label.clone(), piece.label.clone())),
                    _ => None,
                })
                .collect();
            if pieces.is_empty() {
                return None;
            }
            Some(WinsOver {
                mod_id: row.id.clone()?,
                mod_name: row.name.clone(),
                pieces,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::ffi::OsString;

    use crate::check::{Folder, NoExtension};
    use crate::order::{Entry, ORDER_FILE};
    use crate::report::in_quotes;
    use crate::testkit::{Game, manifest, mod_made_of, project_in, with_index};

    fn id(text: &str) -> ModId {
        ModId::parse(text).unwrap()
    }

    /// The manifest of the mod `id` at `version`.
    fn at_version(id: &str, version: [u32; 3]) -> crate::manifest::Manifest {
        crate::manifest::Manifest {
            version,
            ..manifest(id)
        }
    }

    /// A synthetic game, a mods folder, and a folder elsewhere for the
    /// file to add.
    struct Setup {
        game: Game,
        mods: tempfile::TempDir,
        elsewhere: tempfile::TempDir,
    }

    impl Setup {
        fn new() -> Setup {
            Setup {
                game: Game::new(),
                mods: tempfile::tempdir().unwrap(),
                elsewhere: tempfile::tempdir().unwrap(),
            }
        }

        /// Writes a mod into the mods folder as `file`.
        fn put(&self, file: &str, bytes: &[u8]) {
            std::fs::write(self.mods.path().join(file), bytes).unwrap();
        }

        /// Writes a file outside the mods folder and gives its path.
        fn outside(&self, file: &str, bytes: &[u8]) -> std::path::PathBuf {
            let path = self.elsewhere.path().join(file);
            std::fs::write(&path, bytes).unwrap();
            path
        }

        /// Saves the list: each (id, file) switched on, top to bottom.
        fn list(&self, entries: &[(&str, &str)]) {
            let mods = entries
                .iter()
                .map(|(text, file)| Entry {
                    id: id(text),
                    source: Source::File((*file).into()),
                    enabled: true,
                    if_other_files: None,
                    answered_for: None,
                })
                .collect();
            Order { mods }.save(self.mods.path()).unwrap();
        }

        fn candidate(&self, path: &Path) -> Result<Candidate, Refusal> {
            candidate(
                self.mods.path(),
                &Folder(self.game.path().into()),
                path,
                &Capabilities::none(),
                &NoExtension,
            )
        }

        /// Every name in the mods folder, sorted.
        fn snapshot_names(&self) -> Vec<OsString> {
            let mut names: Vec<OsString> = std::fs::read_dir(self.mods.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort();
            names
        }

        /// Every name in the mods folder with its bytes.
        fn snapshot(&self) -> BTreeMap<OsString, Vec<u8>> {
            std::fs::read_dir(self.mods.path())
                .unwrap()
                .map(|entry| {
                    let entry = entry.unwrap();
                    (entry.file_name(), std::fs::read(entry.path()).unwrap())
                })
                .collect()
        }
    }

    fn wins_over(mod_id: &str, pieces: &[(&str, &str)]) -> WinsOver {
        WinsOver {
            mod_id: id(mod_id),
            mod_name: format!("Test mod {mod_id}"),
            pieces: pieces
                .iter()
                .map(|(this, other)| (this.to_string(), other.to_string()))
                .collect(),
        }
    }

    #[test]
    fn a_mod_nobody_has_is_new_and_wins_over_what_it_overlaps() {
        let s = Setup::new();
        let a = mod_made_of(&s.game, manifest("test.a"), &[("a-tail", 0, 0..100, 1)]);
        s.put("a.larp", &a);
        s.list(&[("test.a", "a.larp")]);
        let c = mod_made_of(&s.game, manifest("test.c"), &[("c-tail", 0, 50..150, 2)]);
        let path = s.outside("c.larp", &c);
        let before = s.snapshot();

        let found = s.candidate(&path).unwrap();
        assert_eq!(found.standing, Standing::New);
        assert_eq!(
            found.wins_over,
            [wins_over("test.a", &[("c-tail", "a-tail")])]
        );
        assert_eq!(found.about.manifest, manifest("test.c"));
        assert_eq!(found.file_hash, *blake3::hash(&c).as_bytes());
        let names: Vec<&str> = found.pieces.iter().map(|(p, _)| p.name.as_str()).collect();
        assert_eq!(names, ["c-tail"]);
        assert!(found.pieces.iter().all(|(_, fit)| *fit == PieceFit::Fits));
        assert_eq!(s.snapshot(), before);
        assert!(s.snapshot().contains_key(&OsString::from(ORDER_FILE)));
    }

    /// An extension that refuses the mod of the id it holds.
    struct Refusing(&'static str);

    impl check::Extension for Refusing {
        fn accept(&self, m: &Mod) -> Result<(), Refusal> {
            if m.manifest.id.as_str() == self.0 {
                return Err(Refusal::new(format!(
                    "This extension refuses the mod {}.",
                    self.0
                )));
            }
            Ok(())
        }

        fn chunk_fits(&self, _: &crate::index::Chunk, _: &dyn GameFiles) -> check::ChunkFit {
            check::ChunkFit::Fits
        }
    }

    #[test]
    fn a_mod_the_extension_does_not_accept_is_a_refusal_and_wins_over_nothing() {
        let s = Setup::new();
        let a = mod_made_of(&s.game, manifest("test.a"), &[("a-tail", 0, 0..100, 1)]);
        s.put("a.larp", &a);
        s.list(&[("test.a", "a.larp")]);
        let c = mod_made_of(&s.game, manifest("test.c"), &[("c-tail", 0, 50..150, 2)]);
        let path = s.outside("c.larp", &c);
        let found = |refused: &'static str| {
            candidate(
                s.mods.path(),
                &Folder(s.game.path().into()),
                &path,
                &Capabilities::none(),
                &Refusing(refused),
            )
        };
        assert_eq!(
            found("test.c").unwrap_err().0,
            "This extension refuses the mod test.c."
        );
        // The mod in the folder the extension refuses is not there to beat.
        let c = found("test.a").unwrap();
        assert_eq!(c.standing, Standing::New);
        assert!(c.wins_over.is_empty(), "{:?}", c.wins_over);
    }

    #[test]
    fn a_newer_version_would_take_the_old_ones_place() {
        let s = Setup::new();
        let made = |text, version, pieces: &[(&str, usize, crate::Claim, u8)]| {
            mod_made_of(&s.game, at_version(text, version), pieces)
        };
        // The new a changes chunk 0, as the mod above its place does, and
        // chunk 1, as b, below it, does.
        s.put(
            "top.larp",
            &made("test.top", [1, 0, 0], &[("top-body", 0, 0..100, 1)]),
        );
        s.put(
            "a.larp",
            &made("test.a", [0, 1, 0], &[("old-ears", 2, 0..100, 1)]),
        );
        s.put(
            "b.larp",
            &made("test.b", [1, 0, 0], &[("b-tail", 1, 0..100, 1)]),
        );
        s.list(&[
            ("test.top", "top.larp"),
            ("test.a", "a.larp"),
            ("test.b", "b.larp"),
        ]);
        let new = made(
            "test.a",
            [0, 2, 0],
            &[("new-body", 0, 0..100, 2), ("new-tail", 1, 0..100, 2)],
        );
        let path = s.outside("a-0.2.0.larp", &new);

        let found = s.candidate(&path).unwrap();
        assert_eq!(
            found.standing,
            Standing::Newer {
                file: "a.larp".into(),
                have: [0, 1, 0]
            }
        );
        assert_eq!(
            found.wins_over,
            [wins_over("test.top", &[("new-body", "top-body")])]
        );
    }

    #[test]
    fn the_same_version_and_an_older_one_are_told_apart() {
        let s = Setup::new();
        let made = |version, byte| {
            mod_made_of(
                &s.game,
                at_version("test.a", version),
                &[("tail", 0, 0..100, byte)],
            )
        };
        let own = made([0, 1, 0], 1);
        s.put("a.larp", &own);
        // Something it would overlap, were it worked out.
        let b = mod_made_of(&s.game, manifest("test.b"), &[("tail", 0, 0..100, 3)]);
        s.put("b.larp", &b);
        s.list(&[("test.b", "b.larp"), ("test.a", "a.larp")]);

        let other_bytes = s.outside("other.larp", &made([0, 1, 0], 2));
        let found = s.candidate(&other_bytes).unwrap();
        assert_eq!(
            found.standing,
            Standing::Same {
                file: "a.larp".into(),
                same_bytes: false
            }
        );
        assert_eq!(found.wins_over, []);

        let copy = s.outside("copy.larp", &own);
        for path in [copy, s.mods.path().join(".").join("a.larp")] {
            let found = s.candidate(&path).unwrap();
            assert_eq!(
                found.standing,
                Standing::Same {
                    file: "a.larp".into(),
                    same_bytes: true
                },
                "{path:?}"
            );
            assert_eq!(found.wins_over, []);
        }

        let older = s.outside("older.larp", &made([0, 0, 9], 4));
        let found = s.candidate(&older).unwrap();
        assert_eq!(
            found.standing,
            Standing::Older {
                file: "a.larp".into(),
                have: [0, 1, 0]
            }
        );
        assert_eq!(found.wins_over, []);
    }

    #[test]
    fn a_piece_made_for_other_files_is_marked_and_left_out_of_wins_over() {
        let s = Setup::new();
        let a = mod_made_of(
            &s.game,
            manifest("test.a"),
            &[("a-body", 0, 0..100, 1), ("a-tail", 1, 0..100, 1)],
        );
        s.put("a.larp", &a);
        s.list(&[("test.a", "a.larp")]);
        let c = mod_made_of(
            &s.game,
            manifest("test.c"),
            &[("c-body", 0, 0..100, 2), ("c-tail", 1, 0..100, 2)],
        );
        // The chunk c's tail changes was made from other bytes than the
        // player's game files hold.
        let c = with_index(c, |index, _| {
            index.chunks[1].source = crate::index::Source::Game { original: [0; 32] }
        });
        let path = s.outside("c.larp", &c);

        let found = s.candidate(&path).unwrap();
        assert_eq!(found.standing, Standing::New);
        assert_eq!(found.pieces.len(), 2);
        assert_eq!(found.pieces[0].0.name, "c-body");
        assert_eq!(found.pieces[0].1, PieceFit::Fits);
        assert_eq!(found.pieces[1].0.name, "c-tail");
        assert!(
            matches!(found.pieces[1].1, PieceFit::OtherFiles(_)),
            "{:?}",
            found.pieces[1]
        );
        assert_eq!(
            found.wins_over,
            [wins_over("test.a", &[("c-body", "a-body")])]
        );
    }

    #[test]
    fn a_file_whose_id_is_previewed_would_be_set_aside() {
        let s = Setup::new();
        let made = |version, byte| {
            mod_made_of(
                &s.game,
                at_version("test.a", version),
                &[("tail", 0, 0..100, byte)],
            )
        };
        // Something it would overlap, were it worked out.
        let b = mod_made_of(&s.game, manifest("test.b"), &[("tail", 0, 0..100, 3)]);
        s.put("b.larp", &b);
        project_in(s.mods.path(), "b-work", "test.a");
        project_in(s.mods.path(), "a-work", "test.a");
        s.list(&[("test.b", "b.larp")]);
        let newer = s.outside("newer.larp", &made([9, 0, 0], 1));
        let before = s.snapshot_names();

        // With no file of its id installed, and with one: whatever the
        // versions, the project the folder uses for the id is named.
        for installed in [false, true] {
            if installed {
                s.put("a.larp", &made([0, 1, 0], 2));
            }
            let found = s.candidate(&newer).unwrap();
            assert_eq!(
                found.standing,
                Standing::Previewed {
                    project: "a-work".into()
                }
            );
            assert_eq!(found.wins_over, []);
        }
        let mut after = before;
        after.push("a.larp".into());
        after.sort();
        assert_eq!(s.snapshot_names(), after);

        // The list naming the other project of the id: that one is named.
        let mut order = Order::load(s.mods.path()).unwrap();
        order.preview(&id("test.a"), "b-work");
        order.save(s.mods.path()).unwrap();
        assert_eq!(
            s.candidate(&newer).unwrap().standing,
            Standing::Previewed {
                project: "b-work".into()
            }
        );
    }

    #[test]
    fn a_file_whose_project_is_gone_stands_beside_the_installed_file_in_its_place() {
        let s = Setup::new();
        let made = |text, version, pieces: &[(&str, usize, crate::Claim, u8)]| {
            mod_made_of(&s.game, at_version(text, version), pieces)
        };
        s.put(
            "top.larp",
            &made("test.top", [1, 0, 0], &[("top-body", 0, 0..100, 1)]),
        );
        s.put(
            "a.larp",
            &made("test.a", [0, 1, 0], &[("old-ears", 2, 0..100, 1)]),
        );
        s.put(
            "b.larp",
            &made("test.b", [1, 0, 0], &[("b-tail", 1, 0..100, 1)]),
        );
        // The list names test.a's project, which is not in the folder.
        s.list(&[("test.top", "top.larp"), ("test.b", "b.larp")]);
        let mut order = Order::load(s.mods.path()).unwrap();
        order.mods.insert(
            1,
            Entry {
                id: id("test.a"),
                source: Source::Project("a-work".into()),
                enabled: true,
                if_other_files: None,
                answered_for: None,
            },
        );
        order.save(s.mods.path()).unwrap();
        let new = made(
            "test.a",
            [0, 2, 0],
            &[("new-body", 0, 0..100, 2), ("new-tail", 1, 0..100, 2)],
        );
        let path = s.outside("a-0.2.0.larp", &new);

        let found = s.candidate(&path).unwrap();
        assert_eq!(
            found.standing,
            Standing::Newer {
                file: "a.larp".into(),
                have: [0, 1, 0]
            }
        );
        // In the entry's place: below top, above b.
        assert_eq!(
            found.wins_over,
            [wins_over("test.top", &[("new-body", "top-body")])]
        );
        let older = s.outside(
            "older.larp",
            &made("test.a", [0, 0, 1], &[("x", 3, 0..1, 3)]),
        );
        assert_eq!(
            s.candidate(&older).unwrap().standing,
            Standing::Older {
                file: "a.larp".into(),
                have: [0, 1, 0]
            }
        );
    }

    /// Each refusal is one sentence on one line that names the file in
    /// quotation marks.
    fn one_sentence_naming(refusal: &str, path: &Path) {
        assert!(!refusal.chars().any(char::is_control), "{refusal:?}");
        assert!(
            refusal.contains(&in_quotes(&path.display().to_string())),
            "{refusal:?} does not name {path:?}"
        );
        assert!(refusal.ends_with('.'), "{refusal:?}");
        assert_eq!(refusal.matches(". ").count(), 0, "{refusal:?}");
    }

    #[cfg(unix)]
    #[test]
    fn what_is_not_a_mod_file_is_one_sentence_and_never_read_whole() {
        use std::os::unix::fs::PermissionsExt;

        let s = Setup::new();
        let here = s.elsewhere.path();
        let refused = |path: &Path| -> String {
            // Run apart, so that a call that waits for a pipe's writer
            // fails the test instead of hanging it.
            let (send, receive) = std::sync::mpsc::channel();
            let (mods, game, path_owned) = (
                s.mods.path().to_path_buf(),
                s.game.path().to_path_buf(),
                path.to_path_buf(),
            );
            std::thread::spawn(move || {
                let found = candidate(
                    &mods,
                    &Folder(game),
                    &path_owned,
                    &Capabilities::none(),
                    &NoExtension,
                );
                let _ = send.send(found);
            });
            receive
                .recv_timeout(std::time::Duration::from_secs(20))
                .unwrap_or_else(|_| panic!("{path:?} is read as though it were a file"))
                .expect_err("it is not a mod")
                .0
        };

        let folder = here.join("folder.larp");
        std::fs::create_dir(&folder).unwrap();
        let dangling = here.join("dangling.larp");
        std::os::unix::fs::symlink(here.join("nowhere.larp"), &dangling).unwrap();
        let pipe = here.join("pipe.larp");
        let made = std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap();
        assert!(made.success());
        // One byte over the largest mod file format 0 allows; sparse, so
        // nothing is written.
        let huge = here.join("huge.larp");
        std::fs::File::create(&huge)
            .unwrap()
            .set_len(u64::from(u32::MAX) + 1)
            .unwrap();
        for path in [&folder, &dangling, &pipe, &huge] {
            one_sentence_naming(&refused(path), path);
        }
        let refusal = refused(&huge);
        assert!(refusal.contains("4294967296"), "{refusal:?}");

        let locked = here.join("locked.larp");
        std::fs::write(&locked, b"not read").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads a file of mode 000 anyway; there is nothing to test.
        if std::fs::read(&locked).is_err() {
            one_sentence_naming(&refused(&locked), &locked);
        }
        assert_eq!(s.snapshot(), BTreeMap::new());
    }

    #[test]
    fn a_list_that_cannot_be_read_is_a_refusal() {
        let s = Setup::new();
        std::fs::write(s.mods.path().join(ORDER_FILE), "format = 9").unwrap();
        let c = mod_made_of(&s.game, manifest("test.c"), &[("tail", 0, 0..100, 2)]);
        let path = s.outside("c.larp", &c);
        let refusal = s.candidate(&path).expect_err("the list is refused").0;
        assert_eq!(
            refusal,
            "The order.toml in your mods folder is written in format 9; this loader reads \
             format 0."
        );
    }
}
