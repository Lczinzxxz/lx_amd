//! A mod project: a folder a tool can build into a mod, marked by the small
//! file `larp-project.toml` at its top.
//!
//! The file says the id the project's builds carry, the name players see,
//! the maker if given, and which builder builds it. The builder is a name,
//! never a command: a tool keeps its own table from builder names to
//! programs, so a project someone hands the player cannot choose what
//! runs. The standard defines this file so that any tool can read and
//! write it, so it is read as strictly as the list: a key it does not know
//! is a refusal, as is anything else outside the shape the standard gives.

use std::path::Path;

use serde::Deserialize;

use crate::Refusal;
use crate::manifest::{self, FORMAT, ModId};

/// The project file's name, at the top of a project folder.
pub const PROJECT_FILE: &str = "larp-project.toml";

/// The start of every sentence about the file as a whole.
const WHOSE: &str = "This project's larp-project.toml";

/// What starts the sentences about one of the file's keys, possessive.
const WHOSE_KEY: &str = "This project's larp-project.toml's";

/// The longest builder name, in bytes.
const MAX_BUILDER: usize = 64;

/// A mod project, as its `larp-project.toml` describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// The id the project's builds carry; it never changes.
    pub id: ModId,
    /// The name players see.
    pub name: String,
    /// The maker's name, if given.
    pub author: Option<String>,
    /// The name of the builder that builds it: 1 to 64 lowercase ASCII
    /// letters, digits and hyphens, never a command.
    pub builder: String,
}

impl Project {
    /// Reads and checks the text of a `larp-project.toml`.
    pub fn parse(text: &str) -> Result<Project, Refusal> {
        crate::no_byte_order_mark(WHOSE, text)?;
        let table: toml::Table = crate::read_toml(WHOSE, text)?;
        crate::check_format(&table, WHOSE, "tool")?;
        let raw: RawProject = crate::read_toml(WHOSE, text)?;
        raw.check()
    }

    /// Reads and checks the `larp-project.toml` in the folder `dir`. No
    /// such name is no project; one that cannot be read, is not a regular
    /// file, or is not of the shape the standard gives is a refusal. What
    /// it is, and its size, are checked before it is opened.
    pub fn load(dir: &Path) -> Result<Option<Project>, Refusal> {
        crate::read_toml_file(&dir.join(PROJECT_FILE), WHOSE, None)?
            .map(|text| Project::parse(&text))
            .transpose()
    }

    /// The project as `larp-project.toml`: `format`, `id`, `name`, `author`
    /// when there is one, and `builder`, one to a line.
    pub fn to_toml(&self) -> String {
        let mut out = format!(
            "format = {FORMAT}\nid = {}\nname = {}\n",
            crate::quoted(self.id.as_str()),
            crate::quoted(&self.name)
        );
        if let Some(author) = &self.author {
            out.push_str(&format!("author = {}\n", crate::quoted(author)));
        }
        out.push_str(&format!("builder = {}\n", crate::quoted(&self.builder)));
        out
    }
}

/// `larp-project.toml` as TOML gives it, before the checks. Every key is
/// known: any other is a refusal.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProject {
    /// Checked from the table before this is read.
    #[serde(rename = "format")]
    _format: serde::de::IgnoredAny,
    id: Option<String>,
    name: Option<String>,
    author: Option<String>,
    builder: Option<String>,
}

impl RawProject {
    /// The checks the standard makes of a project file, lengths first so
    /// that no message repeats more of its text than the limits allow.
    fn check(self) -> Result<Project, Refusal> {
        let id = required("id", self.id)?;
        let name = required("name", self.name)?;
        let builder = required("builder", self.builder)?;
        manifest::check_name(WHOSE_KEY, &name)?;
        if let Some(author) = &self.author {
            manifest::check_author(WHOSE_KEY, author)?;
        }
        let id = ModId::parse(&id).map_err(|refusal| {
            Refusal::new(format!(
                "{WHOSE} gives an `id` this tool cannot use. {refusal}"
            ))
        })?;
        let named = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
        if builder.len() > MAX_BUILDER || !builder.bytes().all(named) {
            return Err(Refusal::new(format!(
                "{WHOSE} gives `builder` as {:?}; a builder is named, never given as a command: \
                 1 to {MAX_BUILDER} lowercase letters, digits or hyphens, like \"modkit\".",
                crate::shown(&builder)
            )));
        }
        Ok(Project {
            id,
            name,
            author: self.author,
            builder,
        })
    }
}

/// A required key's value; absent or empty is a refusal.
fn required(key: &str, value: Option<String>) -> Result<String, Refusal> {
    match value {
        Some(value) if !value.is_empty() => Ok(value),
        _ => Err(Refusal::new(format!(
            "{WHOSE} has no `{key}`; a project gives its `format`, `id`, `name` and `builder`."
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = "format = 0\nid = \"fennec.winter-tail\"\nname = \"Winter Tail\"\n\
                           author = \"Fennec\"\nbuilder = \"modkit\"\n";

    /// The refusal of `text`, checked to be about the file as a whole and
    /// to name each of `words`.
    fn refused(text: &str, words: &[&str]) {
        let refusal = Project::parse(text).expect_err("refused").0;
        assert!(
            refusal.starts_with("This project's larp-project.toml"),
            "{refusal}"
        );
        for word in words {
            assert!(refusal.contains(word), "{refusal:?} does not name {word:?}");
        }
    }

    #[test]
    fn the_example_of_the_design_is_read() {
        let p = Project::parse(EXAMPLE).unwrap();
        assert_eq!(
            (
                p.id.as_str(),
                p.name.as_str(),
                p.author.as_deref(),
                p.builder.as_str()
            ),
            (
                "fennec.winter-tail",
                "Winter Tail",
                Some("Fennec"),
                "modkit"
            )
        );
        assert_eq!(Project::parse(&p.to_toml()).unwrap(), p);
    }

    #[test]
    fn a_project_without_an_author_round_trips() {
        let text = "format = 0\nid = \"a.b\"\nname = \"Tail ü\"\nbuilder = \"modkit\"\n";
        let mut p = Project::parse(text).unwrap();
        assert_eq!(p.author, None);
        assert_eq!(p.to_toml(), text);
        p.name = "Quote \" and back\\slash\nand a new line".into();
        assert_eq!(Project::parse(&p.to_toml()).unwrap(), p);
    }

    #[test]
    fn a_builder_is_a_name_never_a_command() {
        let long = "a".repeat(65);
        for builder in [
            "",
            "Modkit",
            "mod kit",
            "/usr/bin/modkit",
            "modkit;rm",
            long.as_str(),
        ] {
            let text = format!("format = 0\nid = \"a.b\"\nname = \"N\"\nbuilder = {builder:?}\n");
            let refusal = Project::parse(&text).unwrap_err().0;
            assert!(
                refusal.starts_with("This project's larp-project.toml"),
                "{refusal}"
            );
            assert!(refusal.contains("builder"), "{refusal}");
        }
        let longest = format!(
            "format = 0\nid = \"a.b\"\nname = \"N\"\nbuilder = \"{}\"\n",
            "a".repeat(64)
        );
        assert_eq!(Project::parse(&longest).unwrap().builder, "a".repeat(64));
        refused(
            &EXAMPLE.replace("builder = \"modkit\"\n", ""),
            &["`builder`"],
        );
    }

    #[test]
    fn a_format_other_than_0_is_refused() {
        refused(&EXAMPLE.replace("format = 0\n", ""), &["`format`"]);
        refused(&EXAMPLE.replace("format = 0", "format = 1"), &["format 1"]);
        refused(
            &EXAMPLE.replace("format = 0", "format = \"0\""),
            &["`format`"],
        );
    }

    #[test]
    fn an_id_missing_or_not_an_id_is_refused() {
        refused(
            &EXAMPLE.replace("id = \"fennec.winter-tail\"\n", ""),
            &["`id`"],
        );
        refused(
            &EXAMPLE.replace("fennec.winter-tail", "Winter Tail"),
            &["`id`", "\"Winter Tail\"", "mod id"],
        );
    }

    #[test]
    fn a_name_missing_is_refused() {
        refused(
            &EXAMPLE.replace("name = \"Winter Tail\"\n", ""),
            &["`name`"],
        );
        refused(&EXAMPLE.replace("\"Winter Tail\"", "\"\""), &["`name`"]);
    }

    #[test]
    fn a_name_or_author_past_the_manifest_s_limits_is_refused() {
        let at = |key: &str, n: usize| {
            EXAMPLE.replace(
                &format!("{key} = \""),
                &format!("{key} = \"{}", "é".repeat(n)),
            )
        };
        // The example's own text adds 11 and 6 characters.
        Project::parse(&at("name", 80 - 11)).unwrap();
        refused(&at("name", 81 - 11), &["`name`", "81", "80"]);
        Project::parse(&at("author", 200 - 6)).unwrap();
        refused(&at("author", 201 - 6), &["`author`", "201", "200"]);
    }

    #[test]
    fn an_unknown_key_is_refused() {
        refused(&format!("{EXAMPLE}command = \"x\"\n"), &["`command`"]);
    }

    #[test]
    fn a_byte_order_mark_is_refused() {
        refused(&format!("\u{feff}{EXAMPLE}"), &["byte-order mark"]);
    }

    #[test]
    fn nesting_past_64_is_refused() {
        let deep = format!("{EXAMPLE}x = {}0{}\n", "[".repeat(64), "]".repeat(64));
        refused(&deep, &["more than 64 levels deep"]);
    }

    #[test]
    fn a_folder_without_the_file_is_no_project() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Project::load(dir.path()), Ok(None));
        std::fs::write(dir.path().join(PROJECT_FILE), EXAMPLE).unwrap();
        assert_eq!(
            Project::load(dir.path()),
            Ok(Some(Project::parse(EXAMPLE).unwrap()))
        );
    }

    #[test]
    fn a_larp_project_toml_that_is_a_folder_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(PROJECT_FILE)).unwrap();
        let refusal = Project::load(dir.path())
            .expect_err("a folder is refused")
            .0;
        assert!(
            refusal.starts_with("This project's larp-project.toml is a folder"),
            "{refusal}"
        );
    }

    /// A device or a pipe is refused before it is opened.
    #[cfg(unix)]
    #[test]
    fn a_larp_project_toml_that_is_not_a_regular_file_is_refused_unopened() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/dev/null", dir.path().join(PROJECT_FILE)).unwrap();
        let refusal = Project::load(dir.path())
            .expect_err("a device is refused")
            .0;
        assert!(
            refusal.starts_with("This project's larp-project.toml is not a regular file"),
            "{refusal}"
        );
    }

    #[test]
    fn a_larp_project_toml_that_is_not_utf_8_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(PROJECT_FILE),
            b"format = 0\nname = \"\xff\"\n",
        )
        .unwrap();
        let refusal = Project::load(dir.path()).expect_err("refused").0;
        assert!(refusal.contains("UTF-8"), "{refusal}");
    }

    /// Its size is read before it is opened: a file that cannot be opened
    /// is refused for its size, so it was not read. (Where permissions do
    /// not hold, as for root, it is still refused for its size.)
    #[cfg(unix)]
    #[test]
    fn a_larp_project_toml_past_the_limit_is_refused_unread() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(PROJECT_FILE);
        // A sparse file: nothing is written.
        std::fs::File::create(&path)
            .unwrap()
            .set_len(crate::MAX_TOML as u64 + 1)
            .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let refusal = Project::load(dir.path()).expect_err("refused").0;
        assert_eq!(
            refusal,
            format!(
                "This project's larp-project.toml is {} bytes; at most {} are allowed.",
                crate::MAX_TOML + 1,
                crate::MAX_TOML
            )
        );
    }
}
