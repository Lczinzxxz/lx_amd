//! Mod files (`.larp`): what a mod contains, how it is checked, and how its
//! edits are applied to the chunks the title streams. Portable: bytes in,
//! bytes out, so it builds and tests natively.
//!
//! Modules: [`edit`] (the byte encoding of one piece's changes to one
//! decoded chunk), [`zip`] (the archive profile a mod file keeps),
//! [`manifest`] (what a mod says of itself, `mod.toml`), [`index`] (what
//! it changes, `index.toml`), [`package`] (a whole mod file, read and
//! written), [`order`] (the player's list of mods, `order.toml`),
//! [`check`] (whether a mod was made for the game files it meets),
//! [`resolve`] (who wins each piece: [`load`] reads the folder and the list
//! once and gives the patches to apply), [`report`] (what it found, in
//! sentences), [`candidate`] (what adding one mod file would do, before
//! it is added), [`project`] (a folder a tool builds into a mod,
//! `larp-project.toml`), [`preview`] (where a project's built mod lies,
//! and the state its last build left) and [`pengvin`] (LARP as a PengVIn
//! mod: `LARP.ini` and which folder holds the mods). With the `testkit` feature, `testkit` makes a
//! synthetic title and mods of it for tests.

use std::collections::BTreeSet;
use std::fmt;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::Path;

pub mod candidate;
pub mod check;
pub mod edit;
pub mod index;
pub mod manifest;
pub mod order;
pub mod package;
pub mod pengvin;
pub mod preview;
pub mod project;
pub mod report;
pub mod resolve;
#[cfg(any(test, feature = "testkit"))]
pub mod testkit;
pub mod zip;

pub use report::Report;
pub use resolve::{About, Applied, Patch, Session, load, load_with};

/// The longest `mod.toml`, `index.toml` or `order.toml`, in bytes.
const MAX_TOML: usize = 16 << 20;
/// The deepest a value of `mod.toml`, `index.toml` or `order.toml` lies: a
/// value directly in the document is at depth 1, and each table or array
/// it sits inside adds one (a dotted key or a table header nests like the
/// tables it names). It is below the TOML reader's own limit, so that the
/// limit is the standard's, not the library's.
const MAX_DEPTH: usize = 64;

/// Reads TOML text as `T`, refusing a value nested deeper than
/// [`MAX_DEPTH`]. `whose` starts the sentences, like "This mod's mod.toml".
fn read_toml<'a, T: serde::Deserialize<'a>>(whose: &str, text: &'a str) -> Result<T, Refusal> {
    let document = toml::de::DeTable::parse(text).map_err(|e| not_toml(whose, text, &e))?;
    if let Some(span) = document
        .get_ref()
        .values()
        .find_map(|value| too_deep(value, 1))
    {
        let line = text.as_bytes()[..span.start.min(text.len())]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
            + 1;
        return Err(Refusal::new(format!(
            "{whose} nests a value more than {MAX_DEPTH} levels deep, at line {line}; at most \
             {MAX_DEPTH} levels are allowed."
        )));
    }
    T::deserialize(toml::de::Deserializer::from(document)).map_err(|e| not_toml(whose, text, &e))
}

/// Where the first value deeper than [`MAX_DEPTH`] lies in the text, if
/// any, for `value` lying `depth` deep. The TOML reader's own limit bounds
/// how deep this goes.
fn too_deep(
    value: &toml::Spanned<toml::de::DeValue<'_>>,
    depth: usize,
) -> Option<std::ops::Range<usize>> {
    if depth > MAX_DEPTH {
        return Some(value.span());
    }
    match value.get_ref() {
        toml::de::DeValue::Array(items) => items.iter().find_map(|item| too_deep(item, depth + 1)),
        toml::de::DeValue::Table(table) => {
            table.values().find_map(|item| too_deep(item, depth + 1))
        }
        _ => None,
    }
}

/// A refusal for TOML that is not of the shape the standard gives, naming
/// the line and showing it where it can. `whose` starts the sentence, like
/// "This mod's mod.toml".
fn not_toml(whose: &str, text: &str, error: &toml::de::Error) -> Refusal {
    let message = cut(error.message().trim_end_matches(['\n', '.']), 200);
    let Some(span) = error.span() else {
        return Refusal::new(format!("{whose} cannot be read: {message}."));
    };
    let start = span.start.min(text.len());
    let number = text.as_bytes()[..start]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1;
    let line = text.lines().nth(number - 1).unwrap_or_default().trim();
    Refusal::new(format!(
        "{whose} cannot be read at line {number} (`{}`): {message}.",
        shown(line)
    ))
}

/// A TOML string holding `text`.
fn quoted(text: &str) -> String {
    toml::Value::String(text.to_owned()).to_string()
}

/// At most 64 characters of a mod's text, for a message.
fn shown(text: &str) -> String {
    cut(text, 64)
}

/// At most `max` characters of `text`; longer text is cut and ends in `…`.
fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// Checks that a `mod.toml` or `index.toml` is within [`MAX_TOML`].
fn within_toml_limit(file: &str, text: &str) -> Result<(), Refusal> {
    if text.len() > MAX_TOML {
        return Err(Refusal::new(format!(
            "This mod's {file} is {} bytes; at most {MAX_TOML} are allowed.",
            text.len()
        )));
    }
    Ok(())
}

/// Checks that TOML text does not start with a UTF-8 byte-order mark, which
/// no writer needs and some readers refuse. `whose` starts the sentence,
/// like "This mod's mod.toml".
fn no_byte_order_mark(whose: &str, text: &str) -> Result<(), Refusal> {
    if text.starts_with('\u{feff}') {
        return Err(Refusal::new(format!(
            "{whose} starts with a byte-order mark (the bytes EF BB BF), which these files never \
             have; save it as UTF-8 without one."
        )));
    }
    Ok(())
}

/// Reads the text of the TOML file at `path`; `None` when there is no such
/// name. One that cannot be read, is not a regular file, is larger than
/// [`MAX_TOML`] or is not UTF-8 is a refusal. What it is, and its size, are
/// checked before it is opened. `whose` starts the sentences, like "The
/// order.toml in your mods folder"; `fix`, when given, ends the sentences
/// about what the name is, saying what moving it away does, like "to start
/// an empty list".
fn read_toml_file(path: &Path, whose: &str, fix: Option<&str>) -> Result<Option<String>, Refusal> {
    let unreadable = |e: std::io::Error| Refusal::new(format!("{whose} cannot be read: {e}."));
    let move_away = |what: &str| {
        fix.map(|fix| format!(" Move {what} away {fix}."))
            .unwrap_or_default()
    };
    // What the name is, before it is opened: opening a pipe waits for a
    // writer, and reading a device may never end.
    let metadata = match std::fs::metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        found => found.map_err(unreadable)?,
    };
    if metadata.is_dir() {
        return Err(Refusal::new(format!(
            "{whose} is a folder; it must be a file.{}",
            move_away("the folder")
        )));
    }
    if !metadata.is_file() {
        return Err(Refusal::new(format!(
            "{whose} is not a regular file (it may be a pipe or a device); it must be a file.{}",
            move_away("it")
        )));
    }
    let too_large = |size: u64| {
        Refusal::new(format!(
            "{whose} is {size} bytes; at most {MAX_TOML} are allowed."
        ))
    };
    if metadata.len() > MAX_TOML as u64 {
        return Err(too_large(metadata.len()));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    File::open(path)
        .map_err(unreadable)?
        .take(MAX_TOML as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    // The file may have grown since its size was read.
    if bytes.len() > MAX_TOML {
        return Err(too_large(bytes.len() as u64));
    }
    String::from_utf8(bytes).map(Some).map_err(|_| {
        Refusal::new(format!(
            "{whose} is not UTF-8 text; it must be TOML, which is always UTF-8."
        ))
    })
}

/// Checks that `table`, read from a file the standard defines, says it is
/// written in [`manifest::FORMAT`]. `whose` starts the sentences, like "The
/// order.toml in your mods folder"; `reader` names what reads it, like
/// "loader".
fn check_format(table: &toml::Table, whose: &str, reader: &str) -> Result<(), Refusal> {
    use manifest::FORMAT;
    match table.get("format") {
        Some(toml::Value::Integer(n)) if *n == i64::from(FORMAT) => Ok(()),
        Some(toml::Value::Integer(n)) => Err(Refusal::new(format!(
            "{whose} is written in format {n}; this {reader} reads format {FORMAT}."
        ))),
        Some(_) => Err(Refusal::new(format!(
            "{whose} gives a `format` that is not a whole number; this {reader} reads format \
             {FORMAT}."
        ))),
        None => Err(Refusal::new(format!(
            "{whose} has no `format`; it must say which format it is written in (this {reader} \
             reads format {FORMAT})."
        ))),
    }
}

/// A range of a decoded chunk that a piece stands for, in bytes. An edit
/// may write only inside its piece's claims.
pub type Claim = std::ops::Range<u32>;

/// The capability of a loader that hands the title a chunk grown past the
/// game's own size (standard, sections 7.3 and 9.1).
pub const GROW: &str = "grow";

/// The capability of a loader that serves a read past the real end of a
/// file from the used appended chunks of that file (standard, sections 7.3,
/// 9.1 and 10.4).
pub const APPEND: &str = "append";

/// What the loader that calls this crate can do beyond what every loader
/// does: the capabilities it has, by name (standard, section 9.1). A piece
/// that needs a capability the loader lacks is left out, neither fitting nor
/// not fitting. A name the loader does not know is one it lacks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capabilities(BTreeSet<String>);

impl Capabilities {
    /// A loader with no capability.
    pub fn none() -> Capabilities {
        Capabilities::default()
    }

    /// The capabilities this crate itself implements, for a loader built on
    /// it: `append` ([`APPEND`]), whose appended requests each [`Patch`]
    /// marks with [`index::Source::Appended`], and `grow` ([`GROW`]), whose
    /// grown size and growing edit each [`Patch`] gives. A loader that cannot
    /// do one of these passes [`Capabilities::of`] the others instead.
    pub fn reference() -> Capabilities {
        Capabilities::of(&[APPEND, GROW])
    }

    /// What the loader this repository ships can do; the window, the command
    /// and modkit answer by it too. Today that is nothing: a piece that needs
    /// `append` or `grow` is left out.
    pub fn shipped() -> Capabilities {
        Capabilities::none()
    }

    /// A loader with the capabilities `names`.
    pub fn of(names: &[&str]) -> Capabilities {
        Capabilities(names.iter().map(|name| (*name).to_owned()).collect())
    }

    /// Whether the loader has the capability `name`.
    pub fn has(&self, name: &str) -> bool {
        self.0.contains(name)
    }

    /// The first of `needs` the loader lacks, in their order, if any.
    pub fn first_lacked<'a>(&self, needs: &'a [String]) -> Option<&'a str> {
        needs
            .iter()
            .map(String::as_str)
            .find(|name| !self.has(name))
    }
}

/// The most names in a piece's `needs`, or in the manifest's.
const MAX_NEEDS: usize = 64;
/// The longest capability name, in characters (here, bytes: every
/// character of a name is ASCII).
const MAX_NEED_NAME: usize = 200;

/// Checks a list of capability names, as a piece's `needs` or the
/// manifest's gives it: each 1 to [`MAX_NEED_NAME`] ASCII letters, digits,
/// `-`, `_` or `:`, in ascending order of their bytes, none twice, at most
/// [`MAX_NEEDS`]. `whose` starts the sentences, like "This mod's mod.toml".
fn check_needs(whose: &str, needs: &[String]) -> Result<(), Refusal> {
    if needs.len() > MAX_NEEDS {
        return Err(Refusal::new(format!(
            "{whose} lists {} names in `needs`; at most {MAX_NEEDS} are allowed.",
            needs.len()
        )));
    }
    for name in needs {
        let length = name.chars().count();
        if length > MAX_NEED_NAME {
            return Err(Refusal::new(format!(
                "{whose} lists in `needs` a name {length} characters long; a capability name is 1 \
                 to {MAX_NEED_NAME} characters."
            )));
        }
        let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':');
        if name.is_empty() || !name.chars().all(allowed) {
            return Err(Refusal::new(format!(
                "{whose} lists {:?} in `needs`, which is not a capability name: a name is 1 to \
                 {MAX_NEED_NAME} characters, each an ASCII letter, digit, `-`, `_` or `:`.",
                shown(name)
            )));
        }
    }
    for pair in needs.windows(2) {
        if pair[0] == pair[1] {
            return Err(Refusal::new(format!(
                "{whose} lists {:?} twice in `needs`; each name is listed once.",
                pair[0]
            )));
        }
        if pair[0] > pair[1] {
            return Err(Refusal::new(format!(
                "{whose} lists {:?} after {:?} in `needs`; the names are listed in ascending order \
                 of their bytes.",
                pair[1], pair[0]
            )));
        }
    }
    Ok(())
}

/// Why a mod file, or part of one, is not acceptable. The text is a plain
/// sentence a newcomer can act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

impl Refusal {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refusal {}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document whose deepest value lies `depth` levels deep (a value
    /// directly in the document is at depth 1), nested in each way TOML has.
    fn nested(depth: usize) -> [String; 5] {
        let tables = |n: usize| vec!["a"; n].join(".");
        [
            // An array in an array, ..., holding 0.
            format!("x = {}0{}\n", "[".repeat(depth - 1), "]".repeat(depth - 1)),
            // An inline table in an inline table, ..., holding a = 0.
            format!(
                "x = {}0{}\n",
                "{ a = ".repeat(depth - 1),
                " }".repeat(depth - 1)
            ),
            // A dotted key of `depth` parts.
            format!("{} = 0\n", tables(depth)),
            // A table header of `depth - 1` parts, then a key.
            format!("[{}]\nk = 0\n", tables(depth - 1)),
            // An array of tables (two levels), its table holding the rest
            // as a dotted key.
            format!("[[x]]\n{} = 0\n", tables(depth - 2)),
        ]
    }

    #[test]
    fn nesting_64_deep_is_read_and_65_is_refused() {
        for text in nested(64) {
            let read: Result<toml::Table, _> = read_toml("This test's text", &text);
            assert!(read.is_ok(), "{text:?}: {read:?}");
        }
        // The deepest value is on the first line, or after a header.
        for (text, line) in nested(65).into_iter().zip([1, 1, 1, 2, 2]) {
            let refusal = read_toml::<toml::Table>("This test's text", &text)
                .expect_err("65 deep is refused")
                .0;
            assert_eq!(
                refusal,
                format!(
                    "This test's text nests a value more than 64 levels deep, at line {line}; \
                     at most 64 levels are allowed."
                ),
                "{text:?}"
            );
        }
    }

    #[test]
    fn nesting_past_the_toml_reader_s_own_limit_is_refused() {
        for text in nested(300) {
            assert!(read_toml::<toml::Table>("This test's text", &text).is_err());
        }
    }

    #[test]
    fn the_three_files_refuse_nesting_past_64() {
        let deep = |prefix: &str| format!("{prefix}x = {}0{}\n", "[".repeat(64), "]".repeat(64));
        let refusal = |result: Result<(), Refusal>| result.expect_err("refused").0;
        let manifest = refusal(manifest::Manifest::parse(&deep("format = 0\n")).map(|_| ()));
        assert!(
            manifest.starts_with("This mod's mod.toml nests a value more than 64 levels deep"),
            "{manifest}"
        );
        let index = refusal(index::Index::parse(&deep("")).map(|_| ()));
        assert!(
            index.starts_with("This mod's index.toml nests a value more than 64 levels deep"),
            "{index}"
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("order.toml"), deep("format = 0\n")).unwrap();
        let order = refusal(order::Order::load(dir.path()).map(|_| ()));
        assert!(
            order.starts_with(
                "The order.toml in your mods folder nests a value more than 64 levels deep"
            ),
            "{order}"
        );
    }

    #[test]
    fn the_shipped_loader_lacks_what_added_parts_need() {
        use crate::check::{Folder, NoExtension, PieceFit, check};
        use crate::package::Mod;
        use crate::testkit::{Game, mod_growing};
        let game = Game::new();
        let bytes = mod_growing(&game, "test.grow", 0, 64, 7, false);
        let m = Mod::read(bytes).unwrap();
        let fit = check(&m, &Folder(game.path().into()), &Capabilities::shipped(), &NoExtension);
        assert!(!fit.pieces.is_empty());
        assert!(fit.pieces.values().all(|p| matches!(p, PieceFit::Lacks(n) if n == GROW)));
    }

    #[test]
    fn the_reference_capabilities_are_what_the_crate_implements() {
        let reference = Capabilities::reference();
        assert!(reference.has(GROW) && reference.has("grow"));
        assert!(reference.has(APPEND) && reference.has("append"));
        assert_eq!(reference, Capabilities::of(&["append", "grow"]));
        assert!(!reference.has("x-example"));
        assert!(!Capabilities::none().has(GROW) && !Capabilities::none().has(APPEND));
    }
}
