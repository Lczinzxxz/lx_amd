//! What a mod says of itself: the manifest, `mod.toml`.
//!
//! The tool writes it. `format`, `id`, `name`, `version` and `game` are
//! required; everything else is display data for people, bounded in
//! length, which a loader shows and enforces nothing by. A key this loader
//! does not know is a warning, never a refusal, so a later writer can add
//! keys; anything under the top-level table `x` is an extension area and is
//! ignored without a word. `[[option]]` and the names `requires`,
//! `optional`, `conflicts` and `load_after` are kept for later versions.

use std::fmt;

use serde::Deserialize;

use crate::Refusal;

/// The title this loader serves, by its id.
pub const GAME: &str = "7952987A";

/// The one format this loader reads: the trial.
pub const FORMAT: u32 = 0;

/// The longest `name`, in characters.
const MAX_NAME: usize = 80;
/// The longest `description` or `terms`, in characters.
const MAX_LONG_TEXT: usize = 4000;
/// The longest of every other string, in characters.
const MAX_TEXT: usize = 200;
/// The most items in a list.
const MAX_ITEMS: usize = 64;
/// The longest part of a mod id, in characters.
const MAX_ID_PART: usize = 32;

/// A mod's id: `maker.modname`, two parts joined by one `.`, each 1 to 32
/// lowercase ASCII letters, digits and hyphens, starting with a letter or
/// digit. It never changes after release. It proves nothing about who made
/// a mod; a shared maker part links one maker's mods.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ModId(String);

impl ModId {
    pub fn parse(text: &str) -> Result<ModId, Refusal> {
        let part = |p: &str| {
            (1..=MAX_ID_PART).contains(&p.len())
                && !p.starts_with('-')
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        match text.split_once('.') {
            Some((maker, name)) if part(maker) && part(name) => Ok(ModId(text.to_owned())),
            _ => Err(Refusal::new(format!(
                "{:?} is not a mod id: an id is two parts joined by one dot, like \"maker.long-tail\", \
                 each 1 to {MAX_ID_PART} lowercase letters, digits or hyphens, starting with a letter \
                 or digit.",
                crate::shown(text)
            ))),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The maker part, before the `.`.
    pub fn maker(&self) -> &str {
        self.0.split('.').next().unwrap_or_default()
    }
}

impl fmt::Display for ModId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A mod's manifest, as [`Manifest::parse`] reads it from `mod.toml`. An
/// empty string or list stands for a key the manifest leaves out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub id: ModId,
    /// The name shown to players.
    pub name: String,
    /// Three numbers; higher is newer, nothing more.
    pub version: [u32; 3],
    /// The title's id; always [`GAME`] once parsed.
    pub game: String,
    /// The package versions the mod was made for, for people: fingerprints
    /// decide whether it fits.
    pub made_for: Vec<String>,
    /// The capabilities the mod's pieces need: every name a piece of its
    /// index lists in its own `needs`, once, in ascending order of their
    /// bytes ([`Mod::read`](crate::package::Mod::read) checks it against
    /// the index). A name the loader does not know is not refused here.
    pub needs: Vec<String>,
    pub description: String,
    pub made_with: Option<MadeWith>,
    /// Mods this one is meant to overlap; shown as intended.
    pub overlaps: Vec<ModId>,
    pub credits: Vec<Credit>,
    /// What this mod derives from.
    pub built_on: Vec<BuiltOn>,
    pub permissions: Permissions,
    /// Terms in the maker's own words.
    pub terms: String,
    /// An SPDX id, or a pointer to `LICENSE.txt`.
    pub license: String,
    /// Where to ask.
    pub contact: String,
}

/// The tool that wrote the mod, and the project it was built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MadeWith {
    pub tool: String,
    pub version: String,
    /// A fingerprint of the project.
    pub project: Option<String>,
}

/// Someone the maker credits. Every field is optional (empty).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Credit {
    pub name: String,
    pub role: String,
    pub link: String,
}

/// A work this mod derives from. Every field is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuiltOn {
    pub name: String,
    pub id: Option<ModId>,
    pub link: String,
}

/// The maker's statement of what others may do. Absent means not stated,
/// which means ask; a loader shows them and enforces nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Permissions {
    pub remix: Option<Answer>,
    pub reupload: Option<Answer>,
    pub paid_use: Option<Answer>,
    pub credit_required: Option<Answer>,
}

/// One permission's answer: TOML `"yes"`, `"ask"` or `"no"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Yes,
    Ask,
    No,
}

impl Manifest {
    /// Reads and checks a `mod.toml`. The strings beside the manifest are
    /// warnings: keys this loader does not know, which it leaves out.
    pub fn parse(text: &str) -> Result<(Manifest, Vec<String>), Refusal> {
        const FILE: &str = "mod.toml";
        crate::within_toml_limit(FILE, text)?;
        crate::no_byte_order_mark("This mod's mod.toml", text)?;
        let table: toml::Table = crate::read_toml("This mod's mod.toml", text)?;
        match table.get("format") {
            Some(toml::Value::Integer(n)) if *n == i64::from(FORMAT) => {}
            Some(toml::Value::Integer(n)) => {
                return Err(Refusal::new(format!(
                    "This mod is written in format {n}; this loader reads format {FORMAT}."
                )));
            }
            Some(_) => {
                return Err(Refusal::new(format!(
                    "This mod's `format` is not a whole number; this loader reads format {FORMAT}."
                )));
            }
            None => {
                return Err(Refusal::new(format!(
                    "This mod's mod.toml has no `format`; a mod must say which format it is \
                     written in (this loader reads format {FORMAT})."
                )));
            }
        }
        let warnings = unknown_keys(&table);
        let has_options = table.contains_key("option");
        let raw: RawManifest = crate::read_toml("This mod's mod.toml", text)?;
        let manifest = raw.check(has_options)?;
        Ok((manifest, warnings))
    }

    /// The manifest as `mod.toml`: `format` first, then the keys in this
    /// struct's order, the tables (`[[credit]]`, `[[built_on]]`,
    /// `[permissions]`) last as TOML requires. Empty values are left out.
    pub fn to_toml(&self) -> String {
        let mut out = format!("format = {FORMAT}\n");
        let mut line = |key: &str, value: String| out.push_str(&format!("{key} = {value}\n"));
        line("id", crate::quoted(self.id.as_str()));
        line("name", crate::quoted(&self.name));
        let [major, minor, patch] = self.version;
        line(
            "version",
            crate::quoted(&format!("{major}.{minor}.{patch}")),
        );
        line("game", crate::quoted(&self.game));
        if !self.made_for.is_empty() {
            line("made_for", list(self.made_for.iter().map(String::as_str)));
        }
        if !self.needs.is_empty() {
            line("needs", list(self.needs.iter().map(String::as_str)));
        }
        if !self.description.is_empty() {
            line("description", crate::quoted(&self.description));
        }
        if let Some(made_with) = &self.made_with {
            let project = match made_with.project.as_deref() {
                Some(project) if !project.is_empty() => {
                    format!(", project = {}", crate::quoted(project))
                }
                _ => String::new(),
            };
            let tool = crate::quoted(&made_with.tool);
            let version = crate::quoted(&made_with.version);
            line(
                "made_with",
                format!("{{ tool = {tool}, version = {version}{project} }}"),
            );
        }
        if !self.overlaps.is_empty() {
            line("overlaps", list(self.overlaps.iter().map(ModId::as_str)));
        }
        for (key, value) in [
            ("terms", &self.terms),
            ("license", &self.license),
            ("contact", &self.contact),
        ] {
            if !value.is_empty() {
                line(key, crate::quoted(value));
            }
        }
        let fields = |out: &mut String, fields: &[(&str, &str)]| {
            for (key, value) in fields {
                if !value.is_empty() {
                    out.push_str(&format!("{key} = {}\n", crate::quoted(value)));
                }
            }
        };
        for credit in &self.credits {
            out.push_str("\n[[credit]]\n");
            fields(
                &mut out,
                &[
                    ("name", &credit.name),
                    ("role", &credit.role),
                    ("link", &credit.link),
                ],
            );
        }
        for built_on in &self.built_on {
            out.push_str("\n[[built_on]]\n");
            let id = built_on.id.as_ref().map_or("", ModId::as_str);
            fields(
                &mut out,
                &[
                    ("name", &built_on.name),
                    ("id", id),
                    ("link", &built_on.link),
                ],
            );
        }
        let p = &self.permissions;
        let answers = [
            ("remix", p.remix),
            ("reupload", p.reupload),
            ("paid_use", p.paid_use),
            ("credit_required", p.credit_required),
        ];
        if answers.iter().any(|(_, answer)| answer.is_some()) {
            out.push_str("\n[permissions]\n");
            for (key, answer) in answers {
                if let Some(answer) = answer {
                    out.push_str(&format!("{key} = {}\n", crate::quoted(answer.as_str())));
                }
            }
        }
        out
    }
}

impl Answer {
    /// The TOML spelling.
    fn as_str(self) -> &'static str {
        match self {
            Answer::Yes => "yes",
            Answer::Ask => "ask",
            Answer::No => "no",
        }
    }
}

/// The top-level keys of format 0, beside `x`.
const KNOWN: &[&str] = &[
    "format",
    "id",
    "name",
    "version",
    "game",
    "made_for",
    "needs",
    "description",
    "made_with",
    "overlaps",
    "credit",
    "built_on",
    "permissions",
    "terms",
    "license",
    "contact",
    "option",
];

/// Names kept for later versions, which a trial writer does not emit.
const RESERVED: &[&str] = &["requires", "optional", "conflicts", "load_after"];

/// The keys of the tables inside a manifest.
const INNER: &[(&str, &[&str])] = &[
    ("made_with", &["tool", "version", "project"]),
    ("credit", &["name", "role", "link"]),
    ("built_on", &["name", "id", "link"]),
    (
        "permissions",
        &["remix", "reupload", "paid_use", "credit_required"],
    ),
];

/// One warning for each key outside format 0, at most [`MAX_ITEMS`] of
/// them and a last one saying there are more. `x` and all it holds is
/// left out without a word.
fn unknown_keys(table: &toml::Table) -> Vec<String> {
    // Collecting stops at one key past the cap: that is enough to say there
    // are more, and it keeps the search for repeats short.
    let mut keys: Vec<(String, bool)> = Vec::new();
    'keys: for (key, value) in table {
        if key == "x" {
            continue;
        }
        if RESERVED.contains(&key.as_str()) {
            keys.push((key.clone(), true));
        } else if !KNOWN.contains(&key.as_str()) {
            keys.push((key.clone(), false));
        } else if let Some((_, inner)) = INNER.iter().find(|(name, _)| name == key) {
            let tables: Box<dyn Iterator<Item = &toml::Table>> = match value {
                toml::Value::Table(t) => Box::new(std::iter::once(t)),
                toml::Value::Array(items) => {
                    Box::new(items.iter().filter_map(toml::Value::as_table))
                }
                _ => Box::new(std::iter::empty()),
            };
            for inner_key in tables.flat_map(toml::Table::keys) {
                if inner.contains(&inner_key.as_str()) {
                    continue;
                }
                let dotted = format!("{key}.{inner_key}");
                if !keys.iter().any(|(k, _)| *k == dotted) {
                    keys.push((dotted, false));
                }
                if keys.len() > MAX_ITEMS {
                    break 'keys;
                }
            }
        }
        if keys.len() > MAX_ITEMS {
            break;
        }
    }
    let more = keys.len() > MAX_ITEMS;
    let mut warnings: Vec<String> = keys
        .into_iter()
        .take(MAX_ITEMS)
        .map(|(key, reserved)| {
            let key = crate::shown(&key);
            if reserved {
                format!(
                    "This mod's mod.toml uses `{key}`, a name the standard keeps for later; \
                     this loader leaves it out."
                )
            } else {
                format!("This mod's mod.toml has a key `{key}` this loader does not know; it is left out.")
            }
        })
        .collect();
    if more {
        warnings.push(
            "This mod's mod.toml has more keys this loader does not know; they are left out too."
                .into(),
        );
    }
    warnings
}

/// A TOML array of strings.
fn list<'a>(items: impl Iterator<Item = &'a str>) -> String {
    format!(
        "[{}]",
        items.map(crate::quoted).collect::<Vec<_>>().join(", ")
    )
}

/// `mod.toml` as TOML gives it, before the checks. `format`, `option`, `x`
/// and unknown keys are read from the table beside it.
#[derive(Deserialize)]
struct RawManifest {
    id: Option<String>,
    name: Option<String>,
    version: Option<String>,
    game: Option<String>,
    #[serde(default)]
    made_for: Vec<String>,
    #[serde(default)]
    needs: Vec<String>,
    #[serde(default)]
    description: String,
    made_with: Option<RawMadeWith>,
    #[serde(default)]
    overlaps: Vec<String>,
    #[serde(default)]
    credit: Vec<RawCredit>,
    #[serde(default)]
    built_on: Vec<RawBuiltOn>,
    #[serde(default)]
    permissions: RawPermissions,
    #[serde(default)]
    terms: String,
    #[serde(default)]
    license: String,
    #[serde(default)]
    contact: String,
}

#[derive(Deserialize)]
struct RawMadeWith {
    tool: String,
    version: String,
    project: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawCredit {
    name: String,
    role: String,
    link: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawBuiltOn {
    name: String,
    id: Option<String>,
    link: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawPermissions {
    remix: Option<String>,
    reupload: Option<String>,
    paid_use: Option<String>,
    credit_required: Option<String>,
}

impl RawManifest {
    /// The checks the standard makes of a manifest, lengths first so that
    /// no message repeats more of the mod's text than the limits allow.
    fn check(self, has_options: bool) -> Result<Manifest, Refusal> {
        let id = required("id", self.id)?;
        let name = required("name", self.name)?;
        let version = required("version", self.version)?;
        let game = required("game", self.game)?;

        bounded("id", &id, MAX_TEXT)?;
        check_name(MOD_S, &name)?;
        bounded("version", &version, MAX_TEXT)?;
        bounded("game", &game, MAX_TEXT)?;
        bounded_list("made_for", &self.made_for)?;
        bounded_list("needs", &self.needs)?;
        bounded("description", &self.description, MAX_LONG_TEXT)?;
        if let Some(made_with) = &self.made_with {
            bounded("made_with.tool", &made_with.tool, MAX_TEXT)?;
            bounded("made_with.version", &made_with.version, MAX_TEXT)?;
            bounded(
                "made_with.project",
                made_with.project.as_deref().unwrap_or(""),
                MAX_TEXT,
            )?;
        }
        bounded_list("overlaps", &self.overlaps)?;
        counted("credit", self.credit.len())?;
        for credit in &self.credit {
            bounded("credit.name", &credit.name, MAX_TEXT)?;
            bounded("credit.role", &credit.role, MAX_TEXT)?;
            bounded("credit.link", &credit.link, MAX_TEXT)?;
        }
        counted("built_on", self.built_on.len())?;
        for built_on in &self.built_on {
            bounded("built_on.name", &built_on.name, MAX_TEXT)?;
            bounded(
                "built_on.id",
                built_on.id.as_deref().unwrap_or(""),
                MAX_TEXT,
            )?;
            bounded("built_on.link", &built_on.link, MAX_TEXT)?;
        }
        let p = &self.permissions;
        for (key, answer) in [
            ("permissions.remix", &p.remix),
            ("permissions.reupload", &p.reupload),
            ("permissions.paid_use", &p.paid_use),
            ("permissions.credit_required", &p.credit_required),
        ] {
            bounded(key, answer.as_deref().unwrap_or(""), MAX_TEXT)?;
        }
        bounded("terms", &self.terms, MAX_LONG_TEXT)?;
        bounded("license", &self.license, MAX_TEXT)?;
        bounded("contact", &self.contact, MAX_TEXT)?;

        if let Some(made_with) = &self.made_with {
            for (key, value) in [
                ("made_with.tool", &made_with.tool),
                ("made_with.version", &made_with.version),
            ] {
                if value.is_empty() {
                    return Err(Refusal::new(format!(
                        "This mod's `{key}` is empty; `made_with` names the tool that wrote the \
                         mod and its version, or is left out."
                    )));
                }
            }
        }
        let id = mod_id("id", &id)?;
        let version = parse_version(&version)?;
        if game != GAME {
            return Err(Refusal::new(format!(
                "This mod is for the game {:?}, but this loader is for {GAME}.",
                crate::shown(&game)
            )));
        }
        crate::check_needs("This mod's mod.toml", &self.needs)?;
        // Kept for later (standard, section 16): no loader of the trial has
        // options.
        if self.needs.iter().any(|need| need == "options") {
            return Err(Refusal::new(
                "This mod needs \"options\", which this loader does not have yet.",
            ));
        }
        if has_options && !self.needs.iter().any(|need| need == "options") {
            return Err(Refusal::new(
                "This mod has [[option]] tables but does not list \"options\" in `needs`; \
                 a mod that uses options must say so there.",
            ));
        }
        let overlaps = self
            .overlaps
            .iter()
            .map(|o| mod_id("overlaps", o))
            .collect::<Result<_, _>>()?;
        let built_on = self
            .built_on
            .into_iter()
            .map(|b| {
                Ok(BuiltOn {
                    name: b.name,
                    id: b.id.map(|id| mod_id("built_on.id", &id)).transpose()?,
                    link: b.link,
                })
            })
            .collect::<Result<_, Refusal>>()?;
        let permissions = Permissions {
            remix: answer("permissions.remix", p.remix.as_deref())?,
            reupload: answer("permissions.reupload", p.reupload.as_deref())?,
            paid_use: answer("permissions.paid_use", p.paid_use.as_deref())?,
            credit_required: answer("permissions.credit_required", p.credit_required.as_deref())?,
        };
        Ok(Manifest {
            id,
            name,
            version,
            game,
            made_for: self.made_for,
            needs: self.needs,
            description: self.description,
            made_with: self.made_with.map(|m| MadeWith {
                tool: m.tool,
                version: m.version,
                project: m.project.filter(|project| !project.is_empty()),
            }),
            overlaps,
            credits: self
                .credit
                .into_iter()
                .map(|c| Credit {
                    name: c.name,
                    role: c.role,
                    link: c.link,
                })
                .collect(),
            built_on,
            permissions,
            terms: self.terms,
            license: self.license,
            contact: self.contact,
        })
    }
}

/// A required key's value; absent or empty is a refusal.
fn required(key: &str, value: Option<String>) -> Result<String, Refusal> {
    match value {
        Some(value) if !value.is_empty() => Ok(value),
        _ => Err(Refusal::new(format!(
            "This mod's mod.toml has no `{key}`; every mod gives its `format`, `id`, `name`, \
             `version` and `game`."
        ))),
    }
}

/// What starts the sentences [`bounded`] gives about a manifest's key.
const MOD_S: &str = "This mod's";

/// Checks the name shown to players: at most [`MAX_NAME`] characters.
/// `whose` starts the sentence and names what holds the key, like "This
/// mod's".
pub(crate) fn check_name(whose: &str, name: &str) -> Result<(), Refusal> {
    bounded_in(whose, "name", name, MAX_NAME)
}

/// Checks a maker's name, given as `author`: at most [`MAX_TEXT`]
/// characters, as every other string of a manifest. `whose` starts the
/// sentence, as for [`check_name`].
pub(crate) fn check_author(whose: &str, author: &str) -> Result<(), Refusal> {
    bounded_in(whose, "author", author, MAX_TEXT)
}

/// Checks that `text` is at most `max` characters long.
fn bounded(key: &str, text: &str, max: usize) -> Result<(), Refusal> {
    bounded_in(MOD_S, key, text, max)
}

/// Checks that `text`, the value of `key`, is at most `max` characters
/// long. `whose` starts the sentence, like "This mod's".
fn bounded_in(whose: &str, key: &str, text: &str, max: usize) -> Result<(), Refusal> {
    let length = text.chars().count();
    if length > max {
        return Err(Refusal::new(format!(
            "{whose} `{key}` is {length} characters long; at most {max} are allowed."
        )));
    }
    Ok(())
}

/// Checks that a list has at most [`MAX_ITEMS`] items.
fn counted(key: &str, items: usize) -> Result<(), Refusal> {
    if items > MAX_ITEMS {
        return Err(Refusal::new(format!(
            "This mod lists {items} items in `{key}`; at most {MAX_ITEMS} are allowed."
        )));
    }
    Ok(())
}

/// Checks a list of strings: its length, and each string's.
fn bounded_list(key: &str, items: &[String]) -> Result<(), Refusal> {
    counted(key, items.len())?;
    items
        .iter()
        .try_for_each(|item| bounded(key, item, MAX_TEXT))
}

fn mod_id(key: &str, text: &str) -> Result<ModId, Refusal> {
    ModId::parse(text).map_err(|refusal| Refusal::new(format!("In this mod's `{key}`, {refusal}")))
}

/// Three whole numbers joined by dots, each written without a leading zero.
fn parse_version(text: &str) -> Result<[u32; 3], Refusal> {
    let bad = || {
        Refusal::new(format!(
            "This mod's `version` is {text:?}; it must be three whole numbers joined by dots, \
             like \"1.2.0\", with no leading zeros."
        ))
    };
    let mut parts = text.split('.');
    let mut version = [0; 3];
    for number in &mut version {
        let part = parts.next().ok_or_else(bad)?;
        let digits = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        if !digits || (part.len() > 1 && part.starts_with('0')) {
            return Err(bad());
        }
        *number = part.parse().map_err(|_| bad())?;
    }
    if parts.next().is_some() {
        return Err(bad());
    }
    Ok(version)
}

fn answer(key: &str, text: Option<&str>) -> Result<Option<Answer>, Refusal> {
    match text {
        None => Ok(None),
        Some("yes") => Ok(Some(Answer::Yes)),
        Some("ask") => Ok(Some(Answer::Ask)),
        Some("no") => Ok(Some(Answer::No)),
        Some(other) => Err(Refusal::new(format!(
            "This mod's `{key}` is {other:?}; it must be \"yes\", \"ask\" or \"no\"."
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        blake3::hash(bytes).to_hex().to_string()
    }

    /// The design's example manifest, one key to a line, with the free text
    /// filled in and the plain keys before the tables, as TOML requires.
    fn spec_text() -> String {
        format!(
            r#"format = 0
id = "maker.long-tail"
name = "Long Tail"
version = "1.2.0"
game = "7952987A"
made_for = ["1.0.2.1"]
needs = []
description = "A long tail."
made_with = {{ tool = "modkit", version = "0.3.2", project = "{project}" }}
overlaps = ["other.mod-id"]
terms = "free text in the maker's words"
license = "an SPDX id, or see LICENSE.txt"
contact = "where to ask"

[[credit]]
name = "A. Maker"
role = "model"
link = "https://example.org/a-maker"

[[built_on]]
name = "Base Suit"
id = "base.suit"
link = "https://example.org/base-suit"

[permissions]
remix = "ask"
reupload = "no"
paid_use = "no"
credit_required = "yes"

[x.anything]
"#,
            project = hex(b"a synthetic project")
        )
    }

    const MINIMAL: &str = r#"format = 0
id = "anon-7f3k.tail2"
name = "Tail"
version = "0.1.0"
game = "7952987A"
"#;

    fn parsed(text: &str) -> Manifest {
        let (manifest, warnings) = Manifest::parse(text).expect("the manifest is accepted");
        assert_eq!(warnings, Vec::<String>::new());
        manifest
    }

    fn refused(text: &str, words: &[&str]) {
        let refusal = Manifest::parse(text)
            .expect_err("the manifest is refused")
            .0;
        for word in words {
            assert!(refusal.contains(word), "{refusal:?} does not name {word:?}");
        }
    }

    fn id(text: &str) -> ModId {
        ModId::parse(text).unwrap()
    }

    #[test]
    fn a_byte_order_mark_is_refused() {
        refused(
            &format!("\u{feff}{MINIMAL}"),
            &["mod.toml", "byte-order mark"],
        );
    }

    #[test]
    fn made_with_names_a_tool_and_its_version() {
        for (made_with, key) in [
            ("{ tool = \"\", version = \"0.3.2\" }", "`made_with.tool`"),
            (
                "{ tool = \"modkit\", version = \"\" }",
                "`made_with.version`",
            ),
        ] {
            refused(
                &format!("{MINIMAL}made_with = {made_with}\n"),
                &[key, "empty"],
            );
        }
        let given = parsed(&format!(
            "{MINIMAL}made_with = {{ tool = \"modkit\", version = \"0.3.2\", project = \"\" }}\n"
        ));
        assert_eq!(given.made_with.unwrap().project, None);
    }

    #[test]
    fn the_spec_manifest_parses() {
        let m = parsed(&spec_text());
        assert_eq!(m.id, id("maker.long-tail"));
        assert_eq!(m.name, "Long Tail");
        assert_eq!(m.version, [1, 2, 0]);
        assert_eq!(m.game, "7952987A");
        assert_eq!(m.made_for, ["1.0.2.1"]);
        assert_eq!(m.needs, Vec::<String>::new());
        assert_eq!(m.description, "A long tail.");
        assert_eq!(
            m.made_with,
            Some(MadeWith {
                tool: "modkit".into(),
                version: "0.3.2".into(),
                project: Some(hex(b"a synthetic project")),
            })
        );
        assert_eq!(m.overlaps, [id("other.mod-id")]);
        assert_eq!(
            m.credits,
            [Credit {
                name: "A. Maker".into(),
                role: "model".into(),
                link: "https://example.org/a-maker".into(),
            }]
        );
        assert_eq!(
            m.built_on,
            [BuiltOn {
                name: "Base Suit".into(),
                id: Some(id("base.suit")),
                link: "https://example.org/base-suit".into(),
            }]
        );
        assert_eq!(
            m.permissions,
            Permissions {
                remix: Some(Answer::Ask),
                reupload: Some(Answer::No),
                paid_use: Some(Answer::No),
                credit_required: Some(Answer::Yes),
            }
        );
        assert_eq!(m.terms, "free text in the maker's words");
        assert_eq!(m.license, "an SPDX id, or see LICENSE.txt");
        assert_eq!(m.contact, "where to ask");
    }

    #[test]
    fn a_manifest_round_trips() {
        for text in [spec_text(), MINIMAL.to_string()] {
            let m = parsed(&text);
            assert_eq!(parsed(&m.to_toml()), m);
        }
        let mut m = parsed(&spec_text());
        m.name = "Quote \" and back\\slash\nand a new line".into();
        m.made_with.as_mut().unwrap().project = None;
        m.credits.push(Credit::default());
        m.built_on[0].id = None;
        m.permissions.reupload = None;
        m.made_with.as_mut().unwrap().tool = "two\nlines".into();
        m.credits[0].role = "two\nlines".into();
        assert_eq!(parsed(&m.to_toml()), m);
        // A packer that builds a manifest by hand may give an empty project:
        // it is written as no project, and read back as none.
        m.made_with.as_mut().unwrap().project = Some(String::new());
        assert!(!m.to_toml().contains("project"), "{}", m.to_toml());
        m.made_with.as_mut().unwrap().project = None;
        assert_eq!(parsed(&m.to_toml()), m);
        let mut by_hand = m.clone();
        by_hand.made_with.as_mut().unwrap().project = Some(String::new());
        assert_eq!(parsed(&by_hand.to_toml()), m);
    }

    #[test]
    fn many_unknown_keys_inside_a_table_are_warned_of_quickly() {
        let keys: String = (0..160_000).map(|i| format!("k{i} = 1\n")).collect();
        let text = format!("{MINIMAL}\n[permissions]\n{keys}");
        let started = std::time::Instant::now();
        let (_, warnings) = Manifest::parse(&text).unwrap();
        let took = started.elapsed();
        assert_eq!(warnings.len(), MAX_ITEMS + 1);
        assert!(warnings[0].contains("`permissions.k"), "{warnings:?}");
        assert!(warnings[MAX_ITEMS].contains("more keys"), "{warnings:?}");
        assert!(took < std::time::Duration::from_secs(5), "took {took:?}");
        let repeated = format!("{MINIMAL}{}", "[[credit]]\nfoo = 1\n".repeat(64));
        let (_, warnings) = Manifest::parse(&repeated).unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    #[test]
    fn the_minimal_manifest_has_empty_values() {
        let m = parsed(MINIMAL);
        assert_eq!(m.id.maker(), "anon-7f3k");
        assert_eq!((m.description.as_str(), m.made_with.as_ref()), ("", None));
        assert!(m.made_for.is_empty() && m.overlaps.is_empty() && m.credits.is_empty());
        assert_eq!(m.permissions, Permissions::default());
        assert_eq!(m.to_toml(), MINIMAL);
    }

    #[test]
    fn a_manifest_without_format_is_refused() {
        refused(&MINIMAL.replace("format = 0\n", ""), &["format"]);
    }

    #[test]
    fn a_manifest_of_another_format_is_refused() {
        refused(
            &MINIMAL.replace("format = 0", "format = 1"),
            &["format 1", "format 0"],
        );
        refused(
            &MINIMAL.replace("format = 0", "format = -3"),
            &["format -3", "format 0"],
        );
        refused(
            &MINIMAL.replace("format = 0", "format = \"0\""),
            &["format"],
        );
    }

    #[test]
    fn a_manifest_without_id_name_version_or_game_is_refused() {
        for line in [
            "id = \"anon-7f3k.tail2\"\n",
            "name = \"Tail\"\n",
            "version = \"0.1.0\"\n",
            "game = \"7952987A\"\n",
        ] {
            let key = line.split(' ').next().unwrap();
            refused(&MINIMAL.replace(line, ""), &[&format!("`{key}`")]);
        }
        refused(
            &MINIMAL.replace("name = \"Tail\"", "name = \"\""),
            &["`name`"],
        );
    }

    #[test]
    fn a_bad_id_in_the_manifest_is_refused() {
        refused(
            &MINIMAL.replace("anon-7f3k.tail2", "Anon.tail"),
            &["Anon.tail"],
        );
        refused(
            &spec_text().replace("\"other.mod-id\"", "\"other\""),
            &["\"other\""],
        );
        refused(&spec_text().replace("\"base.suit\"", "\"\""), &["\"\""]);
    }

    #[test]
    fn a_version_that_is_not_three_numbers_is_refused() {
        for version in [
            "1.2",
            "1.2.0.0",
            "1.x.0",
            "01.2.0",
            "1.2.+0",
            "1..0",
            "4294967296.0.0",
        ] {
            refused(&MINIMAL.replace("0.1.0", version), &[version]);
        }
        refused(&MINIMAL.replace("\"0.1.0\"", "[0, 1, 0]"), &["version"]);
        assert_eq!(
            parsed(&MINIMAL.replace("0.1.0", "4294967295.0.10")).version,
            [u32::MAX, 0, 10]
        );
    }

    #[test]
    fn a_mod_for_another_game_is_refused() {
        refused(
            &MINIMAL.replace("7952987A", "0000FFFF"),
            &["\"0000FFFF\"", GAME],
        );
        // The mod's own value stands in quotation marks, cut as the other
        // refusals cut a mod's text, so it cannot pass for the sentence.
        let refusal = |game: &str| {
            Manifest::parse(&MINIMAL.replace("7952987A", game))
                .expect_err("the manifest is refused")
                .0
        };
        assert_eq!(
            refusal("Press Play, all is well"),
            format!(
                "This mod is for the game \"Press Play, all is well\", but this loader is for \
                 {GAME}."
            )
        );
        let long = "x".repeat(100);
        assert_eq!(
            refusal(&long),
            format!(
                "This mod is for the game \"{}…\", but this loader is for {GAME}.",
                "x".repeat(64)
            )
        );
    }

    #[test]
    fn a_needed_feature_this_loader_lacks_is_refused() {
        refused(
            &MINIMAL.replace("game", "needs = [\"options\"]\ngame"),
            &["\"options\"", "does not have yet"],
        );
        refused(
            &MINIMAL.replace("game", "needs = [\"options\", \"x-test\"]\ngame"),
            &["\"options\"", "does not have yet"],
        );
    }

    #[test]
    fn a_needed_name_the_loader_does_not_know_is_read() {
        let text = MINIMAL.replace("game", "needs = [\"x-test\", \"x_test:2\"]\ngame");
        let (m, warnings) = Manifest::parse(&text).unwrap();
        assert_eq!(m.needs, ["x-test", "x_test:2"]);
        assert!(warnings.is_empty());
        assert!(m.to_toml().contains("needs = [\"x-test\", \"x_test:2\"]\n"));
    }

    #[test]
    fn needs_of_another_shape_are_refused() {
        let with = |names: &str| MINIMAL.replace("game", &format!("needs = [{names}]\ngame"));
        for name in ["x test", "", "x/test", "x.test"] {
            refused(
                &with(&format!("{name:?}")),
                &[
                    "This mod's mod.toml",
                    &format!("{name:?}"),
                    "not a capability name",
                ],
            );
        }
        refused(
            &with("\"x-b\", \"x-a\""),
            &[
                "This mod's mod.toml",
                "\"x-a\" after \"x-b\"",
                "ascending order",
            ],
        );
        refused(
            &with("\"x-a\", \"x-a\""),
            &["This mod's mod.toml", "\"x-a\" twice"],
        );
    }

    #[test]
    fn an_option_table_without_options_in_needs_is_refused() {
        refused(
            &format!("{MINIMAL}\n[[option]]\nname = \"colour\"\n"),
            &["[[option]]", "\"options\""],
        );
    }

    #[test]
    fn text_longer_than_its_limit_is_refused() {
        let long = |n| "é".repeat(n);
        let cases = [
            ("name", "name = \"Tail\"", 80),
            ("description", "description = \"x\"", 4000),
            ("terms", "terms = \"x\"", 4000),
            ("contact", "contact = \"x\"", 200),
            ("license", "license = \"x\"", 200),
            ("made_for", "made_for = [\"x\"]", 200),
            ("needs", "needs = [\"x\"]", 200),
        ];
        for (key, line, max) in cases {
            let text = if key == "name" {
                MINIMAL.to_string()
            } else {
                format!("{MINIMAL}{line}\n")
            };
            let fits = text.replace(
                line,
                &line.replace(if key == "name" { "Tail" } else { "x" }, &long(max)),
            );
            if key != "needs" {
                Manifest::parse(&fits).unwrap_or_else(|e| panic!("{key} at {max}: {e}"));
            }
            let over = text.replace(
                line,
                &line.replace(if key == "name" { "Tail" } else { "x" }, &long(max + 1)),
            );
            refused(
                &over,
                &[
                    &format!("`{key}`"),
                    &(max + 1).to_string(),
                    &max.to_string(),
                ],
            );
        }
        let credit = format!("{MINIMAL}\n[[credit]]\nrole = \"{}\"\n", long(201));
        refused(&credit, &["`credit.role`", "201"]);
        let made_with = MINIMAL.replace(
            "game",
            &format!(
                "made_with = {{ tool = \"{}\", version = \"1\" }}\ngame",
                long(201)
            ),
        );
        refused(&made_with, &["`made_with.tool`", "201"]);
    }

    #[test]
    fn a_list_longer_than_64_is_refused() {
        let items = |n| vec!["\"1.0.2.1\""; n].join(", ");
        let fits = MINIMAL.replace("game", &format!("made_for = [{}]\ngame", items(64)));
        assert_eq!(parsed(&fits).made_for.len(), 64);
        let over = MINIMAL.replace("game", &format!("made_for = [{}]\ngame", items(65)));
        refused(&over, &["`made_for`", "65", "64"]);
        let credits = format!("{MINIMAL}{}", "[[credit]]\nname = \"a\"\n".repeat(65));
        refused(&credits, &["`credit`", "65", "64"]);
    }

    #[test]
    fn a_permission_other_than_yes_ask_or_no_is_refused() {
        refused(
            &spec_text().replace("remix = \"ask\"", "remix = \"maybe\""),
            &["`permissions.remix`", "maybe"],
        );
        refused(
            &spec_text().replace("remix = \"ask\"", "remix = \"Yes\""),
            &["`permissions.remix`", "Yes"],
        );
    }

    #[test]
    fn an_unknown_key_is_a_warning_and_x_is_silent() {
        let text = format!(
            "colour = \"orange\"\nrequires = [\"a.b\"]\nload_after = [\"c.d\"]\n{}\n[x]\nother = {{ deep = [1, 2] }}\nmore = true\n",
            spec_text().replace(
                "credit_required = \"yes\"",
                "credit_required = \"yes\"\nai_training = \"no\""
            )
        );
        let (manifest, warnings) = Manifest::parse(&text).unwrap();
        assert_eq!(manifest, parsed(&spec_text()));
        assert_eq!(warnings.len(), 4, "{warnings:?}");
        for key in [
            "`colour`",
            "`requires`",
            "`load_after`",
            "`permissions.ai_training`",
        ] {
            assert!(
                warnings.iter().any(|w| w.contains(key)),
                "no warning names {key}: {warnings:?}"
            );
        }
        assert!(warnings.iter().all(|w| !w.contains("`x")), "{warnings:?}");
        let x_only = format!("{MINIMAL}x = 5\n");
        assert_eq!(Manifest::parse(&x_only).unwrap().1, Vec::<String>::new());
    }

    #[test]
    fn text_that_is_not_toml_is_refused() {
        refused("format = 0\nid = \n", &["mod.toml", "line 2"]);
        refused(
            &MINIMAL.replace("name = \"Tail\"", "name = 5"),
            &["mod.toml", "line 3"],
        );
    }

    #[test]
    fn a_manifest_over_16_mib_is_refused() {
        let text = format!("{MINIMAL}description = \"{}\"\n", "a".repeat(16 << 20));
        refused(&text, &["mod.toml", "16777216"]);
    }

    #[test]
    fn ids_are_two_lowercase_parts() {
        for good in ["maker.long-tail", "anon-7f3k.tail2", "0.9", "a-.b-"] {
            assert_eq!(id(good).as_str(), good);
        }
        assert_eq!(id("maker.long-tail").maker(), "maker");
        assert_eq!(id("maker.long-tail").to_string(), "maker.long-tail");
        let longest = format!("{}.{}", "a".repeat(32), "b".repeat(32));
        assert_eq!(id(&longest).as_str(), longest);
        let too_long = format!("{}.b", "a".repeat(33));
        for bad in [
            "Maker.tail",
            "tail",
            "a.b.c",
            "-a.b",
            "a.",
            ".b",
            "a.-b",
            "a b.c",
            "a_b.c",
            "",
            too_long.as_str(),
        ] {
            let refusal = ModId::parse(bad).expect_err(bad).0;
            assert!(refusal.contains("mod id"), "{refusal:?}");
        }
        assert!(id("a.b") < id("a.c") && id("a.z") < id("b.a"));
    }
}
