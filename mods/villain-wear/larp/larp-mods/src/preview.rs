//! Where a project's built mod lies, and what state its last build left.
//!
//! A tool that builds projects keeps each project's builds in a folder of
//! its own inside a cache folder it chooses: [`folder`] names it from the
//! project's name in the mods folder. There lie the last build that worked,
//! [`built_file`], the builder's output, [`OUTPUT_FILE`], and the small
//! state file, [`STATE_FILE`]: which state of the project the build was
//! made from and when, which state failed to build, and what the player
//! chose then. Reading never writes; [`State::write`] writes only inside
//! the cache folder it is given. Portable.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::manifest::{FORMAT, ModId};
use crate::package::Mod;

/// The state file's name, in a project's folder of the cache.
pub const STATE_FILE: &str = "state.toml";
/// The builder's output of the last build that failed, in a project's
/// folder of the cache.
pub const OUTPUT_FILE: &str = "output.txt";

/// The last build that worked, in a project's folder of the cache.
const BUILT_FILE: &str = "built.larp";
/// The file [`State::write`] writes in full before it takes the state
/// file's place.
const NEW_STATE_FILE: &str = "state.toml.new";

/// The start of every sentence about the state file. None is shown: a
/// state file that is not of its shape is read as no state.
const WHOSE: &str = "A preview's state.toml";

/// The folder of the cache `cache` that holds the builds of the project
/// named `project` in the mods folder: the first 32 lowercase hex digits
/// of the BLAKE3 of that name.
pub fn folder(cache: &Path, project: &str) -> PathBuf {
    let hash = blake3::hash(project.as_bytes()).to_hex();
    cache.join(&hash[..32])
}

/// Where the last build of the project `project` that worked lies.
pub fn built_file(cache: &Path, project: &str) -> PathBuf {
    folder(cache, project).join(BUILT_FILE)
}

/// The last build of the project `project` that worked, from the cache
/// `cache`, when there is one: [`built_file`] counts only when it opens as
/// a mod and carries the project's id `id`. One that is not there, is
/// damaged, is refused by this reader or carries another id is no build.
pub fn last_build(cache: &Path, project: &str, id: &ModId) -> Option<Mod> {
    Mod::open(&built_file(cache, project))
        .ok()
        .filter(|m| &m.manifest.id == id)
}

/// What the player chose when a build failed: TOML `"use-last"` or
/// `"without"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Use the last build that worked.
    UseLast,
    /// Play without the preview.
    Without,
}

impl Choice {
    /// The TOML spelling.
    fn as_str(self) -> &'static str {
        match self {
            Choice::UseLast => "use-last",
            Choice::Without => "without",
        }
    }
}

/// What the state file of a project says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    /// The project's name in the mods folder.
    pub project: String,
    /// The fingerprint of the project's files the last build that worked
    /// was made from: 64 lowercase hex digits.
    pub built_from: Option<String>,
    /// When the last build that worked was made, in seconds since 1970.
    pub built_at: Option<u64>,
    /// What the last build that failed is remembered for, as the tool that
    /// builds previews (`larp-preview`) writes it: 64 lowercase hex digits
    /// made from the fingerprint of the project's files it was tried from
    /// (the failure's sentence when none could be taken) together with the
    /// builder's program (its path, size and modification time; a mark
    /// when none was found). Only compared, never taken apart.
    pub failed_from: Option<String>,
    /// The fingerprint of the project's files that failure was tried from
    /// alone (the failure's sentence's hash when none could be taken), as
    /// [`State::built_from`] is: so a tool can tell whether a failure was
    /// for the files as they are now, whatever program it was had with.
    /// None in a state file written before it was kept.
    pub failed_files: Option<String>,
    /// What the player chose after that failure.
    pub choice: Option<Choice>,
}

/// How a project stands, from its state and whether a build that worked is
/// there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// The last build worked: it is used.
    Built,
    /// The last build failed and the player chose to use the one before.
    EarlierBuild,
    /// No build is there and none failed.
    NotBuilt,
    /// The last build failed and no build is used; `waiting` when the
    /// player has not chosen yet.
    DidNotBuild { waiting: bool },
}

impl State {
    /// The state of the project `project` in the cache `cache`. A state
    /// file that is not there, cannot be read, is not of its shape, or
    /// names another project is read as no state: [`State::default`] with
    /// `project` set.
    pub fn read(cache: &Path, project: &str) -> State {
        let path = folder(cache, project).join(STATE_FILE);
        crate::read_toml_file(&path, WHOSE, None)
            .ok()
            .flatten()
            .and_then(|text| parse(&text))
            .filter(|state| state.project == project)
            .unwrap_or_else(|| State {
                project: project.to_owned(),
                ..State::default()
            })
    }

    /// Writes the state to its project's folder of the cache `cache`,
    /// making that folder if it is not there. The whole file is written
    /// under another name first and then put in its place, so no
    /// half-written state file is ever left.
    pub fn write(&self, cache: &Path) -> io::Result<()> {
        let dir = folder(cache, &self.project);
        std::fs::create_dir_all(&dir)?;
        self.write_in(&dir)
    }

    /// Writes the state as the state file of the folder `dir`.
    pub(crate) fn write_in(&self, dir: &Path) -> io::Result<()> {
        let new = dir.join(NEW_STATE_FILE);
        let mut file = File::create(&new)?;
        file.write_all(self.to_toml().as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(new, dir.join(STATE_FILE))
    }

    /// How the project stands; `has_build` when a build that worked is
    /// there.
    pub fn standing(&self, has_build: bool) -> Standing {
        match (&self.failed_from, self.choice, has_build) {
            (None, _, true) => Standing::Built,
            (None, _, false) => Standing::NotBuilt,
            (Some(_), Some(Choice::UseLast), true) => Standing::EarlierBuild,
            (Some(_), Some(Choice::Without), _) => Standing::DidNotBuild { waiting: false },
            (Some(_), _, _) => Standing::DidNotBuild { waiting: true },
        }
    }

    /// The state as its file: `format`, `project`, then each key that has
    /// a value, one to a line.
    fn to_toml(&self) -> String {
        let mut out = format!(
            "format = {FORMAT}\nproject = {}\n",
            crate::quoted(&self.project)
        );
        if let Some(built_from) = &self.built_from {
            out.push_str(&format!("built_from = {}\n", crate::quoted(built_from)));
        }
        if let Some(built_at) = self.built_at {
            out.push_str(&format!("built_at = {built_at}\n"));
        }
        if let Some(failed_from) = &self.failed_from {
            out.push_str(&format!("failed_from = {}\n", crate::quoted(failed_from)));
        }
        if let Some(failed_files) = &self.failed_files {
            out.push_str(&format!("failed_files = {}\n", crate::quoted(failed_files)));
        }
        if let Some(choice) = self.choice {
            out.push_str(&format!("choice = \"{}\"\n", choice.as_str()));
        }
        out
    }
}

/// The state the text of a state file gives, if it is of its shape.
fn parse(text: &str) -> Option<State> {
    crate::no_byte_order_mark(WHOSE, text).ok()?;
    let table: toml::Table = crate::read_toml(WHOSE, text).ok()?;
    crate::check_format(&table, WHOSE, "tool").ok()?;
    let raw: RawState = crate::read_toml(WHOSE, text).ok()?;
    let fingerprint = |value: &Option<String>| {
        let lower_hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
        value
            .as_ref()
            .is_none_or(|value| value.len() == 64 && value.bytes().all(lower_hex))
    };
    if !fingerprint(&raw.built_from)
        || !fingerprint(&raw.failed_from)
        || !fingerprint(&raw.failed_files)
    {
        return None;
    }
    let built_at = match raw.built_at {
        Some(at) => Some(u64::try_from(at).ok()?),
        None => None,
    };
    let choice = match raw.choice.as_deref() {
        None => None,
        Some("use-last") => Some(Choice::UseLast),
        Some("without") => Some(Choice::Without),
        Some(_) => return None,
    };
    Some(State {
        project: raw.project,
        built_from: raw.built_from,
        built_at,
        failed_from: raw.failed_from,
        failed_files: raw.failed_files,
        choice,
    })
}

/// A state file as TOML gives it, before the checks. Every key is known:
/// any other makes the file not of its shape.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawState {
    /// Checked from the table before this is read.
    #[serde(rename = "format")]
    _format: serde::de::IgnoredAny,
    project: String,
    built_from: Option<String>,
    built_at: Option<i64>,
    failed_from: Option<String>,
    failed_files: Option<String>,
    choice: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fingerprint(seed: &[u8]) -> String {
        blake3::hash(seed).to_hex().to_string()
    }

    /// A state of the project "tail-work" failed from one fingerprint,
    /// with `choice`.
    fn failed(choice: Option<Choice>) -> State {
        State {
            project: "tail-work".into(),
            failed_from: Some(fingerprint(b"failed")),
            choice,
            ..State::default()
        }
    }

    #[test]
    fn a_project_s_folder_is_named_from_its_name() {
        let cache = Path::new("/cache");
        let hex = blake3::hash(b"suit-work").to_hex().to_string();
        assert_eq!(folder(cache, "suit-work"), cache.join(&hex[..32]));
        assert_eq!(
            built_file(cache, "suit-work"),
            cache.join(&hex[..32]).join("built.larp")
        );
        assert_ne!(folder(cache, "suit-work"), folder(cache, "Suit-work"));
    }

    #[test]
    fn standing_follows_the_table() {
        let built = State {
            built_from: Some(fingerprint(b"built")),
            built_at: Some(1_700_000_000),
            ..failed(None)
        };
        let ok = State {
            failed_from: None,
            ..built.clone()
        };
        // No failure: built when a build is there, else not built, whatever
        // the choice.
        for choice in [None, Some(Choice::UseLast), Some(Choice::Without)] {
            let state = State {
                choice,
                ..ok.clone()
            };
            assert_eq!(state.standing(true), Standing::Built, "{state:?}");
            assert_eq!(state.standing(false), Standing::NotBuilt, "{state:?}");
        }
        let use_last = State {
            choice: Some(Choice::UseLast),
            ..built.clone()
        };
        assert_eq!(use_last.standing(true), Standing::EarlierBuild);
        let without = State {
            choice: Some(Choice::Without),
            ..built.clone()
        };
        for has_build in [true, false] {
            assert_eq!(
                without.standing(has_build),
                Standing::DidNotBuild { waiting: false }
            );
            assert_eq!(
                built.standing(has_build),
                Standing::DidNotBuild { waiting: true }
            );
        }
        // "Use the last build" with no build left waits again.
        assert_eq!(
            use_last.standing(false),
            Standing::DidNotBuild { waiting: true }
        );
    }

    #[test]
    fn a_state_round_trips_and_its_file_is_replaced_whole() {
        let cache = tempfile::tempdir().unwrap();
        let state = State {
            project: "Tail \"work\" ü".into(),
            built_from: Some(fingerprint(b"built")),
            built_at: Some(1_700_000_000),
            failed_from: Some(fingerprint(b"failed")),
            failed_files: Some(fingerprint(b"files")),
            choice: Some(Choice::UseLast),
        };
        state.write(cache.path()).unwrap();
        assert_eq!(State::read(cache.path(), &state.project), state);
        let dir = folder(cache.path(), &state.project);
        assert!(!dir.join(NEW_STATE_FILE).exists());
        let without = State {
            choice: Some(Choice::Without),
            built_from: None,
            built_at: None,
            ..state.clone()
        };
        without.write(cache.path()).unwrap();
        assert_eq!(State::read(cache.path(), &state.project), without);
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, [STATE_FILE]);
    }

    #[test]
    fn no_state_file_is_no_state() {
        let cache = tempfile::tempdir().unwrap();
        let none = State {
            project: "tail-work".into(),
            ..State::default()
        };
        assert_eq!(State::read(cache.path(), "tail-work"), none);
        assert_eq!(none.standing(false), Standing::NotBuilt);
        // Reading made nothing.
        assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_state_file_not_of_its_shape_is_no_state() {
        let cache = tempfile::tempdir().unwrap();
        let dir = folder(cache.path(), "tail-work");
        std::fs::create_dir_all(&dir).unwrap();
        let good = failed(Some(Choice::Without)).to_toml();
        let read = |text: &str| {
            std::fs::write(dir.join(STATE_FILE), text).unwrap();
            State::read(cache.path(), "tail-work")
        };
        assert_eq!(read(&good), failed(Some(Choice::Without)));
        let none = State {
            project: "tail-work".into(),
            ..State::default()
        };
        for bad in [
            good.replace("format = 0", "format = 1"),
            good.replace("format = 0\n", ""),
            format!("{good}colour = \"orange\"\n"),
            good.replace("\"without\"", "\"maybe\""),
            good.replace(
                &fingerprint(b"failed"),
                &fingerprint(b"failed").to_uppercase(),
            ),
            good.replace(&fingerprint(b"failed"), &fingerprint(b"failed")[..63]),
            format!(
                "{good}failed_files = \"{}\"\n",
                &fingerprint(b"files")[..63]
            ),
            format!("{good}built_at = -1\n"),
            format!("{good}built_at = \"now\"\n"),
            format!("\u{feff}{good}"),
            "not toml [[[".to_owned(),
            // Another project's state.
            good.replace("tail-work", "other-work"),
        ] {
            assert_eq!(read(&bad), none, "{bad}");
        }
        std::fs::remove_file(dir.join(STATE_FILE)).unwrap();
        std::fs::create_dir(dir.join(STATE_FILE)).unwrap();
        assert_eq!(State::read(cache.path(), "tail-work"), none);
    }
}
