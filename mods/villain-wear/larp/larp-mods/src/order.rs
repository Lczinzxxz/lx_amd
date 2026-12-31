//! The player's list of mods: the saved order, `order.toml`.
//!
//! It lives in the mods folder beside the `.larp` files and says which mods
//! are on, in what order, and what the player answered about a mod made
//! for other game files. Where two mods change the same piece, the one
//! LOWER in the list wins. The standard defines this file so another mod
//! manager could write it, so it is read strictly: a key it does not know
//! is a refusal, as is anything else outside the shape the standard gives.

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::Path;

use serde::Deserialize;

use crate::Refusal;
use crate::manifest::{FORMAT, ModId};
use crate::report::{ModStatus, Report};

/// The saved order's file name, in the mods folder.
pub const ORDER_FILE: &str = "order.toml";

/// The file [`Order::save`] writes in full before it takes `order.toml`'s
/// place. One left behind is this tool's own and is written over.
const NEW_FILE: &str = "order.toml.new";

/// The comment `order.toml` starts with, saying the list's direction.
const HEADING: &str = "# Your mods, top to bottom. LOWER WINS: where two mods change the same \
                       piece, the one lower in this list is used.";

/// The most mods in the list.
const MAX_MODS: usize = 65_534;
/// The longest `file`, in bytes: the longest file name most systems allow.
const MAX_FILE_NAME: usize = 255;

/// The start of every sentence about the file as a whole.
const WHOSE: &str = "The order.toml in your mods folder";

/// What the player answered about a mod made for other game files: TOML
/// `"use-what-fits"` or `"off"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IfOtherFiles {
    /// Use the pieces that still fit the files the player has.
    UseWhatFits,
    /// Switch the mod off.
    Off,
}

impl IfOtherFiles {
    /// The TOML spelling.
    fn as_str(self) -> &'static str {
        match self {
            IfOtherFiles::UseWhatFits => "use-what-fits",
            IfOtherFiles::Off => "off",
        }
    }
}

/// Where an entry's mod is: TOML `file = "…"` or `project = "…"`, one of
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The mod file's name in the mods folder: a bare name ending `.larp`.
    File(String),
    /// The name of a project in the mods folder: a mod being worked on,
    /// built before the game starts.
    Project(String),
}

/// One mod in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: ModId,
    /// The file or the project the mod is in.
    pub source: Source,
    pub enabled: bool,
    /// The player's answer for a mod made for other game files; `None` is
    /// not answered.
    pub if_other_files: Option<IfOtherFiles>,
    /// The fingerprint of the check result the answer was given for, as 64
    /// lowercase hex digits; present exactly when there is an answer.
    pub answered_for: Option<String>,
}

impl Entry {
    /// The mod file's name, when the entry names a file.
    pub fn file(&self) -> Option<&str> {
        match &self.source {
            Source::File(file) => Some(file),
            Source::Project(_) => None,
        }
    }

    /// The project's name, when the entry names a project.
    pub fn project(&self) -> Option<&str> {
        match &self.source {
            Source::File(_) => None,
            Source::Project(project) => Some(project),
        }
    }

    /// The name the entry gives: the file's or the project's.
    pub fn named(&self) -> &str {
        match &self.source {
            Source::File(name) | Source::Project(name) => name,
        }
    }
}

/// The saved order: the mods top to bottom. Where two mods change the same
/// piece, the last one wins.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Order {
    pub mods: Vec<Entry>,
}

impl Order {
    /// Reads and checks the `order.toml` in the mods folder `dir`. No file
    /// is an empty order; one that cannot be read, is not a regular file,
    /// or is not of the shape the standard gives is a refusal, never an
    /// empty order. What it is, and its size, are checked before anything
    /// is read.
    pub fn load(dir: &Path) -> Result<Order, Refusal> {
        match crate::read_toml_file(&dir.join(ORDER_FILE), WHOSE, Some("to start an empty list"))? {
            Some(text) => Order::parse(&text),
            None => Ok(Order::default()),
        }
    }

    /// Writes the order to `order.toml` in the mods folder `dir`. It is
    /// checked first with the rules [`Order::load`] applies: an order that
    /// would not load is not written, and the error, of kind
    /// `InvalidInput`, says why. It is written in full to `order.toml.new`
    /// first, then put in its place, so no half-written `order.toml` is
    /// ever left.
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        check(&self.mods)
            .map_err(|refusal| std::io::Error::new(ErrorKind::InvalidInput, refusal.0))?;
        let new = dir.join(NEW_FILE);
        let mut file = File::create(&new)?;
        file.write_all(self.to_toml().as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(new, dir.join(ORDER_FILE))
    }

    /// Adds the mods of `found` whose id the list does not hold, at the
    /// bottom in id order and switched on, and gives back their ids. An id
    /// found twice is added once, with the first file given for it.
    pub fn add_new(&mut self, found: &[(ModId, String)]) -> Vec<ModId> {
        let listed: HashSet<&ModId> = self.mods.iter().map(|entry| &entry.id).collect();
        let mut new: BTreeMap<&ModId, &String> = BTreeMap::new();
        for (id, file) in found {
            if !listed.contains(id) {
                new.entry(id).or_insert(file);
            }
        }
        let added: Vec<Entry> = new
            .into_iter()
            .map(|(id, file)| Entry {
                id: id.clone(),
                source: Source::File(file.clone()),
                enabled: true,
                if_other_files: None,
                answered_for: None,
            })
            .collect();
        let ids = added.iter().map(|entry| entry.id.clone()).collect();
        self.mods.extend(added);
        ids
    }

    /// Adds the mods `report` found in the folder that the list does not
    /// hold, at the bottom in id order and switched on, and gives back
    /// their ids. A file the report does not use because another holds the
    /// same mod is not added: of two files of one id and version the report
    /// keeps neither, and which one to keep is the player's choice, not a
    /// file name's; nor is a file set aside for its id's project. Nor is a
    /// file or project an entry of the list already names for another mod
    /// (compared as [`Order::save`] compares names): the list would name it
    /// twice and could not be saved, so no other new mod would be added
    /// either. That entry is left as it is; the report says its file or
    /// project holds another mod.
    ///
    /// A project the report uses for its id (built or not) is taken in as
    /// [`Order::preview`] takes it: an entry of its id that names a file,
    /// or another project, names it from then on in its place; with no
    /// entry of its id, one is added. Its id is given back only when an
    /// entry was added.
    pub fn add_found(&mut self, report: &Report) -> Vec<ModId> {
        let named = |file: &str| {
            self.mods
                .iter()
                .any(|entry| entry.named().eq_ignore_ascii_case(file))
        };
        let found: Vec<(ModId, String)> = report
            .mods
            .iter()
            .filter(|row| !row.listed && row.project.is_none())
            .filter(|row| !named(&row.file))
            .filter(|row| {
                !matches!(
                    row.status,
                    ModStatus::SameAs(_) | ModStatus::OlderVersion(_) | ModStatus::SetAside(_)
                )
            })
            .filter_map(|row| Some((row.id.clone()?, row.file.clone())))
            .collect();
        let projects: Vec<(ModId, String)> = report
            .mods
            .iter()
            .filter(|row| row.project.is_some())
            .filter(|row| !named(&row.file))
            .filter(|row| {
                !matches!(
                    row.status,
                    ModStatus::SameAs(_)
                        | ModStatus::Missing
                        | ModStatus::HoldsAnother(_)
                        | ModStatus::Refused(_)
                )
            })
            .filter_map(|row| Some((row.id.clone()?, row.file.clone())))
            .collect();
        let start = self.mods.len();
        self.add_new(&found);
        for (id, project) in &projects {
            self.preview(id, project);
        }
        // The files and projects added, together in id order.
        let added = &mut self.mods[start..];
        added.sort_by(|a, b| a.id.cmp(&b.id));
        added.iter().map(|entry| entry.id.clone()).collect()
    }

    /// Keeps the player's answer for the mod `id`, given for the check
    /// result whose fingerprint is `for_fit`. False, with nothing changed,
    /// when the list does not hold the mod.
    pub fn answer(&mut self, id: &ModId, answer: IfOtherFiles, for_fit: &str) -> bool {
        let Some(entry) = self.mods.iter_mut().find(|entry| entry.id == *id) else {
            return false;
        };
        entry.if_other_files = Some(answer);
        entry.answered_for = Some(for_fit.to_owned());
        true
    }

    /// Takes the mod `id` out of the list and gives back its entry; the
    /// others keep their order. `None`, with nothing changed, when the list
    /// does not hold the mod.
    pub fn remove(&mut self, id: &ModId) -> Option<Entry> {
        let at = self.mods.iter().position(|entry| entry.id == *id)?;
        Some(self.mods.remove(at))
    }

    /// Makes the entry of the mod `id` name the file `file`; its place, its
    /// switch and its answer stay. False, with nothing changed, when the
    /// list does not hold the mod or its entry names a project. The name is
    /// checked when the list is saved, as every entry is.
    pub fn replace_file(&mut self, id: &ModId, file: &str) -> bool {
        let Some(entry) = self.mods.iter_mut().find(|entry| entry.id == *id) else {
            return false;
        };
        let Source::File(named) = &mut entry.source else {
            return false;
        };
        file.clone_into(named);
        true
    }

    /// Makes the entry of the mod `id` name the project `project` from now
    /// on, its place, its switch and its answer kept, and gives `true`.
    /// With no entry of the mod, adds one at the bottom, switched on, and
    /// gives `false`. The name is checked when the list is saved.
    pub fn preview(&mut self, id: &ModId, project: &str) -> bool {
        let source = Source::Project(project.to_owned());
        match self.mods.iter_mut().find(|entry| entry.id == *id) {
            Some(entry) => {
                entry.source = source;
                true
            }
            None => {
                self.mods.push(Entry {
                    id: id.clone(),
                    source,
                    enabled: true,
                    if_other_files: None,
                    answered_for: None,
                });
                false
            }
        }
    }

    /// Makes the entry of the mod `id`, when it names a project, name the
    /// file `file` again, its place, its switch and its answer kept; with
    /// no `file`, takes the entry out. False, with nothing changed, when
    /// the list does not hold the mod or its entry names a file.
    pub fn stop_preview(&mut self, id: &ModId, file: Option<&str>) -> bool {
        let Some(at) = self.mods.iter().position(|entry| entry.id == *id) else {
            return false;
        };
        if self.mods[at].project().is_none() {
            return false;
        }
        match file {
            Some(file) => self.mods[at].source = Source::File(file.to_owned()),
            None => {
                self.mods.remove(at);
            }
        }
        true
    }

    /// Reads and checks the text of an `order.toml`.
    fn parse(text: &str) -> Result<Order, Refusal> {
        crate::no_byte_order_mark(WHOSE, text)?;
        let table: toml::Table = crate::read_toml(WHOSE, text)?;
        crate::check_format(&table, WHOSE, "loader")?;
        let raw: RawOrder = crate::read_toml(WHOSE, text)?;
        let mods = raw
            .entries
            .into_iter()
            .enumerate()
            .map(|(i, entry)| entry.into_entry(i + 1))
            .collect::<Result<Vec<_>, _>>()?;
        check(&mods)?;
        Ok(Order { mods })
    }

    /// The order as `order.toml`: the heading, `format`, then one `[[mod]]`
    /// table for each entry, top to bottom. An entry's answer is written
    /// only when it has both the answer and what it answered.
    fn to_toml(&self) -> String {
        let mut out = format!("{HEADING}\nformat = {FORMAT}\n");
        for entry in &self.mods {
            let key = match entry.source {
                Source::File(_) => "file",
                Source::Project(_) => "project",
            };
            out.push_str(&format!(
                "\n[[mod]]\nid = {}\n{key} = {}\nenabled = {}\n",
                crate::quoted(entry.id.as_str()),
                crate::quoted(entry.named()),
                entry.enabled
            ));
            if let (Some(answer), Some(fit)) = (entry.if_other_files, &entry.answered_for) {
                out.push_str(&format!(
                    "if_other_files = \"{}\"\nanswered_for = {}\n",
                    answer.as_str(),
                    crate::quoted(fit)
                ));
            }
        }
        out
    }
}

/// The checks the standard makes of an order, on reading it and before
/// writing it: the number of mods, each entry, and that no mod and no file
/// is listed twice.
fn check(mods: &[Entry]) -> Result<(), Refusal> {
    if mods.len() > MAX_MODS {
        return Err(Refusal::new(format!(
            "{WHOSE} lists {} mods; at most {MAX_MODS} are allowed.",
            mods.len()
        )));
    }
    for (i, entry) in mods.iter().enumerate() {
        check_entry(entry, i + 1)?;
    }
    listed_once(mods)?;
    files_once(mods)
}

/// The start of every sentence about entry `number` (from 1).
fn entry_at(number: usize) -> String {
    format!("Entry {number} of the order.toml in your mods folder")
}

/// The checks the standard makes of entry `number` (from 1) beyond its id
/// and the spelling of its answer, which [`ModId`] and [`IfOtherFiles`]
/// hold.
fn check_entry(entry: &Entry, number: usize) -> Result<(), Refusal> {
    let at = entry_at(number);
    match &entry.source {
        Source::File(file) => check_file_name(file).map_err(|refusal| {
            Refusal::new(format!(
                "{at} gives a `file` this loader cannot use. {refusal}"
            ))
        })?,
        Source::Project(project) => check_project_name(project).map_err(|refusal| {
            Refusal::new(format!(
                "{at} gives a `project` this loader cannot use. {refusal}"
            ))
        })?,
    }
    match (entry.if_other_files, &entry.answered_for) {
        (None, None) => Ok(()),
        (Some(_), None) => Err(Refusal::new(format!(
            "{at} gives `if_other_files` but no `answered_for`; an answer is kept with the \
             fingerprint of the check it answered, so give both or neither."
        ))),
        (None, Some(_)) => Err(Refusal::new(format!(
            "{at} gives `answered_for` but no `if_other_files`; an answer is kept with the \
             fingerprint of the check it answered, so give both or neither."
        ))),
        (Some(_), Some(fit)) => {
            let lower_hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
            if fit.len() != 64 || !fit.bytes().all(lower_hex) {
                return Err(Refusal::new(format!(
                    "{at} gives `answered_for` as {:?}; it must be a fingerprint written as 64 \
                     lowercase hex digits.",
                    crate::shown(fit)
                )));
            }
            Ok(())
        }
    }
}

/// Checks that no mod is listed twice.
fn listed_once(mods: &[Entry]) -> Result<(), Refusal> {
    let mut ids: Vec<(&ModId, usize)> = mods
        .iter()
        .enumerate()
        .map(|(i, entry)| (&entry.id, i + 1))
        .collect();
    ids.sort_unstable();
    if let Some(pair) = ids.windows(2).find(|pair| pair[0].0 == pair[1].0) {
        let ((id, first), (_, second)) = (pair[0], pair[1]);
        return Err(Refusal::new(format!(
            "{WHOSE} lists the mod {id} twice, as entries {first} and {second}; each mod is \
             listed once."
        )));
    }
    Ok(())
}

/// Checks that no file and no project is listed twice, files and projects
/// together. Names are compared with ASCII letters' case ignored, as some
/// systems ignore it.
fn files_once(mods: &[Entry]) -> Result<(), Refusal> {
    fn folded(name: &str) -> impl Iterator<Item = u8> + '_ {
        name.bytes().map(|b| b.to_ascii_lowercase())
    }
    let mut indices: Vec<usize> = (0..mods.len()).collect();
    indices.sort_by(|&a, &b| {
        folded(mods[a].named())
            .cmp(folded(mods[b].named()))
            .then(a.cmp(&b))
    });
    let twice = indices.windows(2).find(|pair| {
        mods[pair[0]]
            .named()
            .eq_ignore_ascii_case(mods[pair[1]].named())
    });
    if let Some(&[first, second]) = twice {
        let what = match mods[first].source {
            Source::File(_) => "file",
            Source::Project(_) => "project",
        };
        return Err(Refusal::new(format!(
            "{WHOSE} lists the {what} {:?} twice, as entries {} and {}; a {what} holds one mod \
             and is listed once.",
            crate::shown(mods[first].named()),
            first + 1,
            second + 1
        )));
    }
    Ok(())
}

/// Checks that `name` can name a mod file right in the mods folder, read
/// the same by every system: at most 255 bytes; no folder, drive, `:` or
/// control characters; none of the other characters Windows cannot hold in
/// a name ([`NOT_ON_WINDOWS`]); a name before a lowercase `.larp`, ending
/// in no space or dot, which Windows would drop; and not a name Windows
/// keeps for a device.
pub fn check_file_name(name: &str) -> Result<(), Refusal> {
    let shown = crate::shown(name);
    within_name_limit("file", name)?;
    let stem = name.strip_suffix(".larp").unwrap_or_default();
    if stem.is_empty() || name.contains(['/', '\\', ':']) || name.chars().any(char::is_control) {
        return Err(Refusal::new(format!(
            "The file name {shown:?} is not the name of a file right in the mods folder: it must \
             end \".larp\", like \"long-tail.larp\", and hold no folder, drive, `:` or control \
             characters."
        )));
    }
    if name.contains(NOT_ON_WINDOWS) {
        return Err(Refusal::new(format!(
            "The file name {shown:?} holds `*`, `?`, `\"`, `<`, `>` or `|`, which Windows \
             cannot hold in a name, so it would not be read the same everywhere. Take them out \
             of the name."
        )));
    }
    no_device("file", name, stem)?;
    if stem.ends_with([' ', '.']) {
        return Err(Refusal::new(format!(
            "The file name {shown:?} has a space or a dot just before \".larp\"; Windows drops \
             those, so it would name another file. Take them out of the name."
        )));
    }
    Ok(())
}

/// The characters other than `/`, `\`, `:` and control characters that
/// Windows cannot hold in a name: neither a mod file's name nor a
/// project's holds any of them.
pub const NOT_ON_WINDOWS: [char; 6] = ['*', '?', '"', '<', '>', '|'];

/// Checks that `name` can name a project in the mods folder (a folder, or
/// a link to one, whose target holds `larp-project.toml`), read the same
/// by every system: 1 to 255 bytes; no folder, drive, `:` or control
/// characters; none of the other characters Windows cannot hold in a name
/// ([`NOT_ON_WINDOWS`]); ending in no space or dot, which Windows would
/// drop; not a name Windows keeps for a device; and not a name of a mod
/// file or of the list, whatever the case of its letters.
pub fn check_project_name(name: &str) -> Result<(), Refusal> {
    let shown = crate::shown(name);
    within_name_limit("folder", name)?;
    if name.is_empty() || name.contains(['/', '\\', ':']) || name.chars().any(char::is_control) {
        return Err(Refusal::new(format!(
            "The folder name {shown:?} is not the name of a folder right in the mods folder: it \
             must not be empty and must hold no `/`, `\\`, `:` or control characters."
        )));
    }
    if name.contains(NOT_ON_WINDOWS) {
        return Err(Refusal::new(format!(
            "The folder name {shown:?} holds `*`, `?`, `\"`, `<`, `>` or `|`, which Windows \
             cannot hold in a name, so it would not be read the same everywhere. Take them out \
             of the name."
        )));
    }
    no_device("folder", name, name)?;
    if name.ends_with([' ', '.']) {
        return Err(Refusal::new(format!(
            "The folder name {shown:?} ends in a space or a dot; Windows drops those, so it would \
             name another folder. Take them out of the name."
        )));
    }
    let ends_larp =
        name.len() >= 5 && name.as_bytes()[name.len() - 5..].eq_ignore_ascii_case(b".larp");
    if ends_larp {
        return Err(Refusal::new(format!(
            "The folder name {shown:?} ends \".larp\", which names a mod file; give the project's \
             folder a name that does not."
        )));
    }
    if [ORDER_FILE, NEW_FILE]
        .iter()
        .any(|file| name.eq_ignore_ascii_case(file))
    {
        return Err(Refusal::new(format!(
            "The folder name {shown:?} is the name of the list, order.toml, or of the file it is \
             saved through; give the project's folder another name."
        )));
    }
    Ok(())
}

/// Checks that `name`, of a `what` ("file" or "folder") right in the mods
/// folder, is at most [`MAX_FILE_NAME`] bytes long.
fn within_name_limit(what: &str, name: &str) -> Result<(), Refusal> {
    if name.len() > MAX_FILE_NAME {
        return Err(Refusal::new(format!(
            "The {what} name {:?} is {} bytes long; a {what} name is at most {MAX_FILE_NAME} \
             bytes.",
            crate::shown(name),
            name.len()
        )));
    }
    Ok(())
}

/// Checks that `name`, of a `what` ("file" or "folder") right in the mods
/// folder, does not start with a device name. Windows reads the part of
/// `stem` (the name without an extension the tool adds) before the first
/// dot, its trailing spaces dropped, as a device whatever follows.
fn no_device(what: &str, name: &str, stem: &str) -> Result<(), Refusal> {
    let first = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    if let Some(device) = DEVICES.iter().find(|d| d.eq_ignore_ascii_case(first)) {
        return Err(Refusal::new(format!(
            "The {what} name {:?} starts with {device}, a name Windows keeps for a device, so \
             Windows would not read it as a {what}. Give the {what} another name.",
            crate::shown(name)
        )));
    }
    Ok(())
}

/// The names Windows keeps for devices, whatever follows them after a dot.
const DEVICES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM0", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
    "COM8", "COM9", "LPT0", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    "CONIN$", "CONOUT$",
];

/// `order.toml` as TOML gives it, before the checks. Every key is known:
/// any other is a refusal.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOrder {
    /// Checked from the table before this is read.
    #[serde(rename = "format")]
    _format: serde::de::IgnoredAny,
    #[serde(default, rename = "mod")]
    entries: Vec<RawEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEntry {
    id: String,
    file: Option<String>,
    project: Option<String>,
    enabled: bool,
    if_other_files: Option<String>,
    answered_for: Option<String>,
}

impl RawEntry {
    /// Entry `number` (from 1), with its id, the file or project it names,
    /// and its answer read; [`check`] makes the rest of the checks.
    fn into_entry(self, number: usize) -> Result<Entry, Refusal> {
        let id = ModId::parse(&self.id).map_err(|refusal| {
            Refusal::new(format!(
                "In entry {number} of the order.toml in your mods folder, {refusal}"
            ))
        })?;
        let source = match (self.file, self.project) {
            (Some(file), None) => Source::File(file),
            (None, Some(project)) => Source::Project(project),
            (Some(_), Some(_)) => {
                return Err(Refusal::new(format!(
                    "{} gives both `file` and `project`; an entry names its mod by `file` or by \
                     `project`, one of them.",
                    entry_at(number)
                )));
            }
            (None, None) => {
                return Err(Refusal::new(format!(
                    "{} gives neither `file` nor `project`; an entry names its mod by `file` or \
                     by `project`, one of them.",
                    entry_at(number)
                )));
            }
        };
        let if_other_files = match self.if_other_files.as_deref() {
            None => None,
            Some("use-what-fits") => Some(IfOtherFiles::UseWhatFits),
            Some("off") => Some(IfOtherFiles::Off),
            Some(other) => {
                return Err(Refusal::new(format!(
                    "{} gives `if_other_files` as {:?}; it must be \"use-what-fits\" or \"off\".",
                    entry_at(number),
                    crate::shown(other)
                )));
            }
        };
        Ok(Entry {
            id,
            source,
            enabled: self.enabled,
            if_other_files,
            answered_for: self.answered_for,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::ModReport;

    /// The comment `order.toml` starts with.
    const HEADING: &str = "# Your mods, top to bottom. LOWER WINS: where two mods change the same \
                           piece, the one lower in this list is used.\n";

    fn id(text: &str) -> ModId {
        ModId::parse(text).unwrap()
    }

    fn fit(seed: &[u8]) -> String {
        blake3::hash(seed).to_hex().to_string()
    }

    fn entry(text: &str, file: &str) -> Entry {
        Entry {
            id: id(text),
            source: Source::File(file.into()),
            enabled: true,
            if_other_files: None,
            answered_for: None,
        }
    }

    /// A mods folder whose `order.toml` holds `text`.
    fn folder(text: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(ORDER_FILE), text).unwrap();
        dir
    }

    fn loaded(text: &str) -> Order {
        Order::load(folder(text).path()).unwrap_or_else(|e| panic!("{e}\n{text}"))
    }

    fn refused(text: &str, words: &[&str]) {
        let refusal = Order::load(folder(text).path())
            .expect_err("the order is refused")
            .0;
        assert!(refusal.contains("order.toml"), "{refusal:?}");
        for word in words {
            assert!(refusal.contains(word), "{refusal:?} does not name {word:?}");
        }
    }

    const ONE: &str = "format = 0\n\n[[mod]]\nid = \"maker.long-tail\"\nfile = \"long-tail.larp\"\nenabled = true\n";

    fn with_answer(answer: &str, answered_for: &str) -> String {
        format!("{ONE}if_other_files = \"{answer}\"\nanswered_for = \"{answered_for}\"\n")
    }

    #[test]
    fn a_byte_order_mark_is_refused() {
        refused(&format!("\u{feff}{ONE}"), &["byte-order mark"]);
    }

    #[test]
    fn no_file_is_an_empty_order() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Order::load(dir.path()).unwrap(), Order::default());
        assert_eq!(loaded("format = 0\n"), Order::default());
    }

    #[test]
    fn an_order_toml_that_is_a_folder_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(ORDER_FILE)).unwrap();
        let refusal = Order::load(dir.path()).expect_err("a folder is refused").0;
        assert!(refusal.contains("is a folder"), "{refusal}");
    }

    /// A device or a pipe is refused before it is opened: opening a pipe
    /// waits for a writer, and reading a device may never end.
    #[cfg(unix)]
    #[test]
    fn an_order_toml_that_is_not_a_regular_file_is_refused_unopened() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/dev/null", dir.path().join(ORDER_FILE)).unwrap();
        let refusal = Order::load(dir.path()).expect_err("a device is refused").0;
        assert_eq!(
            refusal,
            "The order.toml in your mods folder is not a regular file (it may be a pipe or a \
             device); it must be a file. Move it away to start an empty list."
        );
    }

    #[test]
    fn an_order_round_trips_with_its_heading() {
        let dir = tempfile::tempdir().unwrap();
        let mut order = Order {
            mods: vec![
                entry("maker.long-tail", "long-tail.larp"),
                entry("anon-7f3k.tail2", "Tail 'two' ü.larp"),
                entry("a.b", "x.larp"),
            ],
        };
        order.mods[1].enabled = false;
        order.mods[1].if_other_files = Some(IfOtherFiles::UseWhatFits);
        order.mods[1].answered_for = Some(fit(b"one check"));
        order.mods[2].if_other_files = Some(IfOtherFiles::Off);
        order.mods[2].answered_for = Some(fit(b"another check"));
        // A leftover from a save that stopped part way is this tool's own.
        std::fs::write(dir.path().join("order.toml.new"), "half a fi").unwrap();
        order.save(dir.path()).unwrap();
        assert!(!dir.path().join("order.toml.new").exists());
        let text = std::fs::read_to_string(dir.path().join(ORDER_FILE)).unwrap();
        assert!(text.starts_with(HEADING), "{text}");
        assert_eq!(Order::load(dir.path()).unwrap(), order);
        // An entry with no answer writes neither key.
        let first = &text[..text.find("anon-7f3k").unwrap()];
        assert!(
            !first.contains("if_other_files") && !first.contains("answered_for"),
            "{text}"
        );
        // Saving again replaces the file.
        let empty = Order::default();
        empty.save(dir.path()).unwrap();
        assert_eq!(Order::load(dir.path()).unwrap(), empty);
        let text = std::fs::read_to_string(dir.path().join(ORDER_FILE)).unwrap();
        assert!(text.starts_with(HEADING), "{text}");
    }

    #[test]
    fn new_mods_go_to_the_bottom_in_id_order_switched_on() {
        let mut order = Order {
            mods: vec![entry("b.x", "b.larp")],
        };
        order.mods[0].enabled = false;
        let found = [
            (id("c.z"), "c.larp".to_string()),
            (id("a.y"), "a.larp".to_string()),
            (id("b.x"), "other-b.larp".to_string()),
            (id("c.z"), "c-again.larp".to_string()),
        ];
        assert_eq!(order.add_new(&found), [id("a.y"), id("c.z")]);
        let mut expected = vec![
            entry("b.x", "b.larp"),
            entry("a.y", "a.larp"),
            entry("c.z", "c.larp"),
        ];
        expected[0].enabled = false;
        assert_eq!(order.mods, expected);
        assert_eq!(order.add_new(&found), Vec::<ModId>::new());
        assert_eq!(order.mods, expected);
    }

    /// A row of a report for the file `file`, holding the mod `id` when
    /// one is given, that the list does not place.
    fn row(id: Option<&str>, file: &str, status: ModStatus) -> ModReport {
        ModReport {
            id: id.map(self::id),
            file: file.into(),
            name: file.into(),
            listed: false,
            status,
            fit: None,
            made_for: Vec::new(),
            pieces: Vec::new(),
            project: None,
        }
    }

    #[test]
    fn the_mods_a_report_found_are_added_unless_another_file_holds_them() {
        let mut order = Order {
            mods: vec![entry("b.x", "b.larp")],
        };
        let listed = ModReport {
            listed: true,
            ..row(Some("b.x"), "b.larp", ModStatus::Used)
        };
        let report = Report {
            notes: Vec::new(),
            mods: vec![
                listed,
                row(Some("c.z"), "c.larp", ModStatus::WaitingForAnswer),
                row(Some("a.y"), "a.larp", ModStatus::Used),
                // Two files of one mod and version: which one to keep is
                // the player's choice, so neither is added.
                row(Some("d.w"), "d1.larp", ModStatus::SameAs("d2.larp".into())),
                row(Some("d.w"), "d2.larp", ModStatus::SameAs("d1.larp".into())),
                // The older of two versions is not added; the newer is.
                row(Some("e.v"), "e2.larp", ModStatus::Used),
                row(
                    Some("e.v"),
                    "e1.larp",
                    ModStatus::OlderVersion("e2.larp".into()),
                ),
                // A file that did not open holds no id.
                row(None, "f.larp", ModStatus::Refused("Not a mod.".into())),
            ],
        };
        assert_eq!(order.add_found(&report), [id("a.y"), id("c.z"), id("e.v")]);
        assert_eq!(
            order.mods,
            [
                entry("b.x", "b.larp"),
                entry("a.y", "a.larp"),
                entry("c.z", "c.larp"),
                entry("e.v", "e2.larp"),
            ]
        );
        assert_eq!(order.add_found(&report), Vec::<ModId>::new());
    }

    #[test]
    fn a_mod_in_a_file_the_list_names_for_another_is_not_added_and_new_mods_still_are() {
        let mut order = Order {
            mods: vec![entry("b.x", "tail.larp"), entry("c.z", "ears.larp")],
        };
        let listed = |id: &str, file: &str, status| ModReport {
            listed: true,
            ..row(Some(id), file, status)
        };
        let report = Report {
            notes: Vec::new(),
            mods: vec![
                // The list names tail.larp for b.x, but it holds y.y now.
                listed("b.x", "tail.larp", ModStatus::HoldsAnother("Y".into())),
                // The same with the name's ASCII case changed.
                listed("c.z", "ears.larp", ModStatus::HoldsAnother("W".into())),
                row(Some("y.y"), "tail.larp", ModStatus::Used),
                row(Some("w.w"), "EARS.larp", ModStatus::Used),
                row(Some("a.new"), "new.larp", ModStatus::Used),
            ],
        };
        let before = order.clone();
        assert_eq!(order.add_found(&report), [id("a.new")]);
        let mut expected = before.mods.clone();
        expected.push(entry("a.new", "new.larp"));
        // The stale entries stay as they are.
        assert_eq!(order.mods, expected);
        let dir = tempfile::tempdir().unwrap();
        order.save(dir.path()).expect("the list can be saved");
        assert_eq!(Order::load(dir.path()).unwrap(), order);
    }

    #[test]
    fn an_answer_is_kept_only_for_a_listed_mod() {
        let mut order = Order {
            mods: vec![entry("a.b", "a.larp")],
        };
        let before = order.clone();
        assert!(!order.answer(&id("c.d"), IfOtherFiles::Off, &fit(b"x")));
        assert_eq!(order, before);
        assert!(order.answer(&id("a.b"), IfOtherFiles::UseWhatFits, &fit(b"x")));
        assert_eq!(
            order.mods[0].if_other_files,
            Some(IfOtherFiles::UseWhatFits)
        );
        assert_eq!(order.mods[0].answered_for, Some(fit(b"x")));
        assert!(order.answer(&id("a.b"), IfOtherFiles::Off, &fit(b"y")));
        assert_eq!(order.mods[0].if_other_files, Some(IfOtherFiles::Off));
        assert_eq!(order.mods[0].answered_for, Some(fit(b"y")));
        assert!(order.mods[0].enabled);
    }

    #[test]
    fn remove_takes_the_entry_out_and_keeps_the_others_in_order() {
        let mut order = Order {
            mods: vec![
                entry("a.a", "a.larp"),
                entry("b.b", "b.larp"),
                entry("c.c", "c.larp"),
            ],
        };
        assert_eq!(order.remove(&id("b.b")), Some(entry("b.b", "b.larp")));
        let ids: Vec<&ModId> = order.mods.iter().map(|entry| &entry.id).collect();
        assert_eq!(ids, [&id("a.a"), &id("c.c")]);
        let before = order.clone();
        assert_eq!(order.remove(&id("b.b")), None);
        assert_eq!(order, before);
        let dir = tempfile::tempdir().unwrap();
        order.save(dir.path()).unwrap();
        assert_eq!(Order::load(dir.path()).unwrap(), order);
    }

    #[test]
    fn replace_file_keeps_place_switch_and_answer() {
        let mut order = Order {
            mods: vec![
                entry("a.a", "a.larp"),
                entry("b.b", "b.larp"),
                entry("c.c", "c.larp"),
            ],
        };
        let answered = "ab".repeat(32);
        assert!(order.answer(&id("b.b"), IfOtherFiles::Off, &answered));
        order.mods[1].enabled = false;
        assert!(order.replace_file(&id("b.b"), "b-2.larp"));
        assert_eq!(
            order.mods[1],
            Entry {
                id: id("b.b"),
                source: Source::File("b-2.larp".into()),
                enabled: false,
                if_other_files: Some(IfOtherFiles::Off),
                answered_for: Some(answered),
            }
        );
        assert_eq!(order.mods[0], entry("a.a", "a.larp"));
        assert_eq!(order.mods[2], entry("c.c", "c.larp"));
        let before = order.clone();
        assert!(!order.replace_file(&id("x.unknown"), "x.larp"));
        assert_eq!(order, before);
    }

    #[test]
    fn a_list_naming_one_file_twice_after_replace_is_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        let mut order = Order {
            mods: vec![entry("a.a", "a.larp"), entry("b.b", "b.larp")],
        };
        order.save(dir.path()).unwrap();
        let saved = std::fs::read(dir.path().join(ORDER_FILE)).unwrap();
        assert!(order.replace_file(&id("b.b"), "a.larp"));
        let error = order.save(dir.path()).expect_err("the list is not saved");
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
        assert!(error.to_string().contains("twice"), "{error}");
        assert_eq!(std::fs::read(dir.path().join(ORDER_FILE)).unwrap(), saved);
    }

    #[test]
    fn a_garbled_order_is_a_refusal_not_an_empty_order() {
        refused("mods = [[[", &["line 1"]);
        refused("format = 0\n[[mod]]\nid = \n", &["line 3"]);
    }

    #[test]
    fn an_id_listed_twice_or_a_path_as_a_file_is_refused() {
        let twice = format!(
            "{ONE}\n[[mod]]\nid = \"maker.long-tail\"\nfile = \"other.larp\"\nenabled = false\n"
        );
        refused(&twice, &["maker.long-tail", "twice"]);
        for path in ["../x.larp", "sub/x.larp"] {
            refused(&ONE.replace("long-tail.larp", path), &[path]);
        }
    }

    #[test]
    fn a_file_listed_twice_is_refused() {
        let second = |file: &str| {
            format!("{ONE}\n[[mod]]\nid = \"other.mod\"\nfile = \"{file}\"\nenabled = true\n")
        };
        refused(&second("long-tail.larp"), &["\"long-tail.larp\"", "twice"]);
        refused(&second("Long-TAIL.larp"), &["\"long-tail.larp\"", "twice"]);
        // Only ASCII letters are compared without case.
        let text = ONE.replace("long-tail.larp", "ü.larp");
        let text =
            format!("{text}\n[[mod]]\nid = \"other.mod\"\nfile = \"Ü.larp\"\nenabled = true\n");
        assert_eq!(loaded(&text).mods.len(), 2);
    }

    #[test]
    fn an_order_that_would_not_load_is_not_saved() {
        let unsaved = |order: &Order, words: &[&str]| {
            let dir = tempfile::tempdir().unwrap();
            let error = order.save(dir.path()).expect_err("the order is not saved");
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
            for word in words {
                assert!(
                    error.to_string().contains(word),
                    "{error} does not name {word:?}"
                );
            }
            assert!(!dir.path().join(ORDER_FILE).exists());
            assert!(!dir.path().join("order.toml.new").exists());
        };
        let mut order = Order::default();
        order.add_new(&[(id("a.b"), "sub/x.larp".into())]);
        unsaved(&order, &["`file`", "sub/x.larp"]);

        let mut order = Order {
            mods: vec![entry("a.b", "a.larp")],
        };
        assert!(order.answer(&id("a.b"), IfOtherFiles::Off, "not a fingerprint"));
        unsaved(&order, &["`answered_for`", "64"]);

        let mut order = Order {
            mods: vec![entry("a.b", "a.larp"), entry("c.d", "A.larp")],
        };
        unsaved(&order, &["\"a.larp\"", "twice"]);
        order.mods[1] = entry("a.b", "c.larp");
        unsaved(&order, &["a.b", "twice"]);
        order.mods[1] = entry("c.d", "c.larp");
        order.mods[1].answered_for = Some(fit(b"x"));
        unsaved(&order, &["`if_other_files`"]);
        order.mods[1].answered_for = None;
        order.mods[1].if_other_files = Some(IfOtherFiles::Off);
        unsaved(&order, &["`answered_for`"]);
        order.mods = (0..=65_534)
            .map(|i| entry(&format!("a.m{i}"), &format!("m{i}.larp")))
            .collect();
        unsaved(&order, &["65535", "65534"]);
    }

    #[test]
    fn a_file_must_be_a_bare_name_ending_larp() {
        for bad in [
            "x.larp/",
            "sub\\\\x.larp",
            ".larp",
            "x.LARP",
            "x.larp.zip",
            "x",
            "..",
            ".",
            "",
            "x\\u0007.larp",
            "x\\n.larp",
            "C:x.larp",
            "x:y.larp",
        ] {
            refused(&ONE.replace("long-tail.larp", bad), &["`file`"]);
        }
        for good in ["a.larp", "Long Tail (v2) ü.larp", "x.y.larp", "x.-.larp"] {
            assert_eq!(
                loaded(&ONE.replace("long-tail.larp", good)).mods[0].file(),
                Some(good)
            );
        }
        let longest = format!("{}.larp", "a".repeat(250));
        assert_eq!(
            loaded(&ONE.replace("long-tail.larp", &longest)).mods[0].file(),
            Some(longest.as_str())
        );
        let over = format!("{}.larp", "é".repeat(126));
        refused(
            &ONE.replace("long-tail.larp", &over),
            &["`file`", "257", "255"],
        );
    }

    #[test]
    fn a_windows_device_name_is_not_a_file_name() {
        for bad in [
            "NUL.larp",
            "nul.larp",
            "Con.larp",
            "PRN.larp",
            "COM0.larp",
            "COM1.larp",
            "LPT0.larp",
            "LPT9.larp",
            "aux .larp",
            "aux  .x.larp",
            "CONIN$.larp",
            "conout$.larp",
            "nul.tar.larp",
        ] {
            let refusal = check_file_name(bad).expect_err(bad).0;
            assert!(refusal.contains("device"), "{bad}: {refusal:?}");
            assert!(!refusal.contains("Entry"), "{bad}: {refusal:?}");
            refused(&ONE.replace("long-tail.larp", bad), &["`file`", "device"]);
        }
        for good in [
            "null.larp",
            "console.larp",
            "com10.larp",
            "a.nul.larp",
            "lpt.larp",
        ] {
            assert_eq!(check_file_name(good), Ok(()), "{good}");
            assert_eq!(
                loaded(&ONE.replace("long-tail.larp", good)).mods[0].file(),
                Some(good)
            );
        }
    }

    #[test]
    fn a_name_windows_would_trim_is_refused() {
        for bad in ["x .larp", "x..larp", "..larp", "x. .larp", "x  .larp"] {
            let refusal = check_file_name(bad).expect_err(bad).0;
            assert!(refusal.contains(bad), "{bad}: {refusal:?}");
            assert!(refusal.contains("Windows"), "{bad}: {refusal:?}");
            refused(&ONE.replace("long-tail.larp", bad), &["`file`", bad]);
        }
        for good in ["x y.larp", "x.y.larp", " x.larp"] {
            assert_eq!(check_file_name(good), Ok(()), "{good}");
        }
    }

    #[test]
    fn a_file_name_holds_no_character_windows_cannot_hold() {
        for bad in [
            "a*b.larp",
            "a?b.larp",
            "a\"b.larp",
            "a<b.larp",
            "a>b.larp",
            "a|b.larp",
            "*.larp",
        ] {
            let refusal = check_file_name(bad).expect_err(bad).0;
            assert!(
                refusal.contains("Windows cannot hold in a name"),
                "{bad:?}: {refusal:?}"
            );
            let toml = bad.replace('"', "\\\"");
            refused(
                &ONE.replace("long-tail.larp", &toml),
                &["`file`", "Windows cannot hold in a name"],
            );
        }
    }

    #[test]
    fn a_project_s_name_in_the_mods_folder_is_checked() {
        for good in ["winter-tail", "Winter Tail v2", "a.b", &"a".repeat(255)] {
            assert_eq!(check_project_name(good), Ok(()), "{good}");
        }
        let long = "a".repeat(256);
        for (bad, word) in [
            ("", "empty"),
            ("a/b", "must hold no `/`"),
            ("CON", "device"),
            ("con.x", "device"),
            ("tail.", "Windows drops"),
            ("tail ", "Windows drops"),
            ("x.larp", "names a mod file"),
            ("X.LARP", "names a mod file"),
            ("order.toml", "the name of the list"),
            ("Order.Toml.New", "the name of the list"),
            (&long, "256 bytes"),
            ("a\u{7}b", "control"),
            ("a*b", "Windows cannot hold"),
            ("a?b", "Windows cannot hold"),
            ("a\"b", "Windows cannot hold"),
            ("a<b", "Windows cannot hold"),
            ("a>b", "Windows cannot hold"),
            ("a|b", "Windows cannot hold"),
            ("a\\b", "must hold no `/`, `\\`"),
            ("c:b", "must hold no `/`, `\\`, `:`"),
            ("a\u{0}b", "control"),
            ("a\u{1f}b", "control"),
        ] {
            let refusal = check_project_name(bad).expect_err(bad).0;
            assert!(refusal.contains(word), "{bad:?}: {refusal:?}");
        }
    }

    /// A list of file entries `(id, file, enabled)`, top to bottom.
    fn list(entries: &[(&str, &str, bool)]) -> Order {
        Order {
            mods: entries
                .iter()
                .map(|&(text, file, enabled)| Entry {
                    enabled,
                    ..entry(text, file)
                })
                .collect(),
        }
    }

    #[test]
    fn an_entry_names_a_project_and_is_written_back_the_same() {
        let text =
            "format = 0\n\n[[mod]]\nid = \"a.suit\"\nproject = \"suit-work\"\nenabled = true\n";
        let order = Order::parse(text).unwrap();
        assert_eq!(order.mods[0].source, Source::Project("suit-work".into()));
        assert_eq!(
            (order.mods[0].file(), order.mods[0].project()),
            (None, Some("suit-work"))
        );
        assert!(
            order
                .to_toml()
                .ends_with("id = \"a.suit\"\nproject = \"suit-work\"\nenabled = true\n")
        );
    }

    #[test]
    fn preview_takes_over_the_entry_in_its_place_and_stop_gives_it_back() {
        let mut order = list(&[("a.one", "one.larp", true), ("a.suit", "suit.larp", false)]);
        order.answer(&id("a.suit"), IfOtherFiles::UseWhatFits, &"0".repeat(64));
        assert!(order.preview(&id("a.suit"), "suit-work"));
        let e = &order.mods[1];
        assert_eq!(
            (e.project(), e.enabled, e.if_other_files),
            (Some("suit-work"), false, Some(IfOtherFiles::UseWhatFits))
        );
        assert!(!order.preview(&id("a.new"), "new-work"));
        assert_eq!(
            (
                order.mods.len(),
                order.mods[2].enabled,
                order.mods[2].project()
            ),
            (3, true, Some("new-work"))
        );
        assert!(order.stop_preview(&id("a.suit"), Some("suit.larp")));
        assert_eq!(order.mods[1].file(), Some("suit.larp"));
        assert!(order.stop_preview(&id("a.new"), None));
        assert_eq!(order.mods.len(), 2);
        assert!(!order.stop_preview(&id("a.one"), None)); // names a file: nothing changed
        assert_eq!(order.mods.len(), 2);
    }

    #[test]
    fn a_project_entry_is_written_and_read_back_and_named_by_its_project() {
        let dir = tempfile::tempdir().unwrap();
        let mut order = list(&[("a.one", "one.larp", true)]);
        assert!(!order.preview(&id("a.suit"), "suit-work"));
        order.save(dir.path()).unwrap();
        assert_eq!(Order::load(dir.path()).unwrap(), order);
        assert_eq!(
            (order.mods[0].named(), order.mods[1].named()),
            ("one.larp", "suit-work")
        );
        // replace_file leaves an entry naming a project alone.
        let before = order.clone();
        assert!(!order.replace_file(&id("a.suit"), "suit.larp"));
        assert_eq!(order, before);
        assert!(!order.stop_preview(&id("x.unknown"), None));
        assert_eq!(order, before);
    }

    /// `ONE` and a second entry whose lines naming its mod are `naming`.
    fn second(naming: &str) -> String {
        format!("{ONE}\n[[mod]]\nid = \"other.mod\"\n{naming}enabled = true\n")
    }

    #[test]
    fn an_entry_names_its_mod_by_file_or_by_project_one_of_them() {
        refused(
            &second("file = \"x.larp\"\nproject = \"x\"\n"),
            &["Entry 2 ", "both `file` and `project`", "one of them"],
        );
        refused(
            &second(""),
            &["Entry 2 ", "neither `file` nor `project`", "one of them"],
        );
    }

    #[test]
    fn a_project_is_checked_and_listed_once() {
        refused(
            &second("project = \"x.larp\"\n"),
            &["Entry 2 ", "`project`", "names a mod file"],
        );
        let text = format!(
            "{}\n[[mod]]\nid = \"third.mod\"\nproject = \"tail\"\nenabled = true\n",
            second("project = \"Tail\"\n")
        );
        refused(&text, &["\"Tail\"", "twice", "entries 2 and 3"]);
        // A project's name never ends ".larp", so it never meets a file's.
        let order = loaded(&format!(
            "{}\n[[mod]]\nid = \"third.mod\"\nproject = \"x\"\nenabled = true\n",
            second("file = \"x.larp\"\n")
        ));
        assert_eq!(order.mods.len(), 3);
        // The list is checked the same before it is written.
        let mut order = list(&[("a.one", "one.larp", true)]);
        order.preview(&id("a.suit"), "CON");
        let error = order.save(tempfile::tempdir().unwrap().path()).unwrap_err();
        assert!(error.to_string().contains("Entry 2 "), "{error}");
        assert!(error.to_string().contains("device"), "{error}");
    }

    #[test]
    fn a_bad_id_is_refused() {
        refused(
            &ONE.replace("maker.long-tail", "Maker"),
            &["\"Maker\"", "mod id"],
        );
        refused(&ONE.replace("\"maker.long-tail\"", "5"), &["line 4"]);
    }

    #[test]
    fn an_unknown_key_is_refused() {
        refused(&format!("colour = \"orange\"\n{ONE}"), &["colour"]);
        refused(&format!("{ONE}priority = 3\n"), &["priority"]);
        refused(&format!("{ONE}[x]\n"), &["`x`"]);
    }

    #[test]
    fn an_order_of_another_format_or_none_is_refused() {
        refused(
            &ONE.replace("format = 0", "format = 1"),
            &["format 1", "format 0"],
        );
        refused(
            &ONE.replace("format = 0", "format = -2"),
            &["format -2", "format 0"],
        );
        refused(
            &ONE.replace("format = 0", "format = \"0\""),
            &["`format`", "format 0"],
        );
        refused(&ONE.replace("format = 0\n", ""), &["`format`", "format 0"]);
    }

    #[test]
    fn every_entry_says_whether_it_is_on() {
        refused(&ONE.replace("enabled = true\n", ""), &["enabled"]);
        refused(
            &ONE.replace("enabled = true", "enabled = \"yes\""),
            &["line 6"],
        );
        refused(&ONE.replace("file = \"long-tail.larp\"\n", ""), &["file"]);
    }

    #[test]
    fn an_answer_and_what_it_answered_go_together() {
        let good = loaded(&with_answer("off", &fit(b"c")));
        assert_eq!(good.mods[0].if_other_files, Some(IfOtherFiles::Off));
        assert_eq!(good.mods[0].answered_for, Some(fit(b"c")));
        let good = loaded(&with_answer("use-what-fits", &fit(b"c")));
        assert_eq!(good.mods[0].if_other_files, Some(IfOtherFiles::UseWhatFits));
        refused(
            &format!("{ONE}if_other_files = \"off\"\n"),
            &["`answered_for`"],
        );
        refused(
            &format!("{ONE}answered_for = \"{}\"\n", fit(b"c")),
            &["`if_other_files`"],
        );
        refused(
            &with_answer("Off", &fit(b"c")),
            &["\"Off\"", "use-what-fits"],
        );
        refused(&with_answer("maybe", &fit(b"c")), &["\"maybe\""]);
        let upper = fit(b"c").to_uppercase();
        refused(&with_answer("off", &upper), &["`answered_for`", "64"]);
        refused(&with_answer("off", &fit(b"c")[..63]), &["`answered_for`"]);
        refused(
            &with_answer("off", &format!("{}0", fit(b"c"))),
            &["`answered_for`"],
        );
    }

    #[test]
    fn an_order_over_16_mib_is_refused_before_it_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = std::fs::File::create(dir.path().join(ORDER_FILE)).unwrap();
        file.set_len((16 << 20) + 1).unwrap();
        let refusal = Order::load(dir.path()).unwrap_err().0;
        assert!(
            refusal.contains("16777217") && refusal.contains("16777216"),
            "{refusal:?}"
        );
    }

    #[test]
    fn an_order_that_is_not_text_or_not_a_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(ORDER_FILE), b"format = 0\n\xff\n").unwrap();
        let refusal = Order::load(dir.path()).unwrap_err().0;
        assert!(
            refusal.contains("order.toml") && refusal.contains("UTF-8"),
            "{refusal:?}"
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(ORDER_FILE)).unwrap();
        let refusal = Order::load(dir.path()).unwrap_err().0;
        assert!(refusal.contains("order.toml"), "{refusal:?}");
    }

    #[test]
    fn more_than_65534_mods_are_refused() {
        let entries = |n: usize| -> String {
            (0..n)
                .map(|i| format!("{{id=\"a.m{i}\",file=\"m{i}.larp\",enabled=true}},"))
                .collect()
        };
        let text = |n| format!("format = 0\nmod = [{}]\n", entries(n));
        assert_eq!(loaded(&text(65_534)).mods.len(), 65_534);
        refused(&text(65_535), &["65535", "65534"]);
    }
}
