//! Updates pushed to the player's copy: a signed list of the program's files, and the parts they are packed in.
//! GPL-3.0-or-later.
//!
//! What is published (`src/bin/pengvin-publish.rs` makes it): `update.txt`, the list with its signature as the last
//! line, and one deflated part per name `<sha256>`, a larger one cut into `<sha256>.0`, `<sha256>.1` and so on. A part holds one file, or the files of one folder under `bin/` or
//! `deps/`. Only the parts that hold a file the folder does not have as listed are fetched.
//!
//! The list is trusted by its Ed25519 signature alone (the public key is built in), the parts by the list's hashes, so
//! it does not matter where they are kept. Only the program's own files can be named (`allowed`): saves, settings,
//! mods, photos, caches and logs are out of reach.
//!
//! An update is staged whole in `update/new`, then moved into place, what it replaces going to `previous/`. A program
//! that runs can be renamed but, on Windows, not written over, so every replaced file is renamed away first. A stop in
//! between is finished at the next start. Going back is the same move with `previous/` as what is staged.

pub mod lx;

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

/// The first line of a list.
const HEAD: &str = "pengvin-update 1";
/// What is installed: the list last put in place.
pub const INSTALLED: &str = "installed.txt";
pub const PROGRAM: &str = "WingVIn.exe";
/// Where the update source is named, beside the program. Not part of any update.
pub const SETTINGS: &str = "update.toml";
/// The other files of the program's folder itself that an update may carry, beside `*.exe` and `*.dll`.
const DOCUMENTS: [&str; 4] = ["README.txt", "LICENSE.txt", "CREDITS.txt", "KEYBINDS.txt"];
/// The folders an update may carry files in.
const FOLDERS: [&str; 3] = ["bin", "built-in", "deps"];
/// Larger than any list or part we would publish: a wrong answer from a server is not read without end.
const MOST_LIST: u64 = 4 << 20;
const MOST_PART: u64 = 1 << 30;
/// Radicle's web servers refuse larger files (413; 6 MB passed, 49 MB did not), so a larger part is published in pieces.
const PIECE: usize = 4 << 20;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct File {
    pub sha256: String,
    pub size: u64,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Part {
    pub sha256: String,
    pub size: u64,
    /// How many files it is published in: `<sha256>` where 1, else `<sha256>.0` and on.
    pub pieces: u64,
    pub files: Vec<File>,
}

/// The list. `serial` orders versions; `version` is what is shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct List {
    pub serial: u64,
    pub version: String,
    /// Published for those who chose the Nightly channel only. Signed with the rest, so it cannot be passed off as stable.
    pub nightly: bool,
    pub notes: Vec<String>,
    pub parts: Vec<Part>,
}

impl List {
    pub fn text(&self) -> String {
        let mut t = format!("{HEAD}\nserial {}\nversion {}\n", self.serial, self.version);
        if self.nightly {
            t.push_str("channel nightly\n");
        }
        for n in &self.notes {
            t.push_str(&format!("note {n}\n"));
        }
        for p in &self.parts {
            t.push_str(&format!("part {} {}\n", p.sha256, p.size));
            if p.pieces > 1 {
                t.push_str(&format!("pieces {}\n", p.pieces));
            }
            for f in &p.files {
                t.push_str(&format!("file {} {} {}\n", f.sha256, f.size, f.path));
            }
        }
        t
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        if lines.next() != Some(HEAD) {
            return Err("not an update list this program knows".into());
        }
        let mut list = Self::default();
        let hash = |h: &str| {
            (h.len() == 64 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).then(|| h.to_owned())
        };
        for line in lines {
            let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
            let bad = || format!("the update list has a line that cannot be read: {line}");
            match word {
                "serial" => list.serial = rest.parse().ok().ok_or_else(bad)?,
                "version" => list.version = rest.to_owned(),
                "channel" => list.nightly = rest == "nightly",
                "note" => list.notes.push(rest.to_owned()),
                "part" => {
                    let (h, size) = rest.split_once(' ').ok_or_else(bad)?;
                    let size = size.parse().ok().filter(|s| *s <= MOST_PART).ok_or_else(bad)?;
                    list.parts.push(Part { sha256: hash(h).ok_or_else(bad)?, size, pieces: 1, files: Vec::new() });
                }
                "pieces" => {
                    let part = list.parts.last_mut().ok_or_else(bad)?;
                    part.pieces = rest.parse().ok().filter(|n| (1..=part.size.max(1)).contains(n)).ok_or_else(bad)?;
                }
                "file" => {
                    let mut f = rest.splitn(3, ' ');
                    let (Some(h), Some(size), Some(path)) = (f.next(), f.next(), f.next()) else { return Err(bad()) };
                    if !allowed(path) {
                        return Err(format!("the update list names a file it may not: {path}"));
                    }
                    let size = size.parse().ok().filter(|s| *s <= MOST_PART).ok_or_else(bad)?;
                    let part = list.parts.last_mut().ok_or_else(bad)?;
                    part.files.push(File { sha256: hash(h).ok_or_else(bad)?, size, path: path.to_owned() });
                }
                // The signature, and what a later build may add.
                _ => {}
            }
        }
        if list.files().next().is_none() {
            return Err("the update list names no files".into());
        }
        Ok(list)
    }

    pub fn files(&self) -> impl Iterator<Item = &File> {
        self.parts.iter().flat_map(|p| &p.files)
    }
}

/// A signed list: checked, then read.
pub fn verified(text: &str, key: &VerifyingKey) -> Result<List, String> {
    let bad = || "the update's signature is not right: nothing was changed".to_owned();
    let (body, signature) = text.trim_end().rsplit_once("\nsig ").ok_or_else(bad)?;
    let signature: [u8; 64] = from_hex(signature).and_then(|b| b.try_into().ok()).ok_or_else(bad)?;
    let body = format!("{body}\n");
    key.verify(body.as_bytes(), &Signature::from_bytes(&signature)).ok().ok_or_else(bad)?;
    List::parse(&body)
}

/// The key updates are signed with (its private half is on the publisher's PC alone).
pub fn key() -> Option<VerifyingKey> {
    let bytes: [u8; 32] = from_hex(include_str!("update-key.txt").trim())?.try_into().ok()?;
    VerifyingKey::from_bytes(&bytes).ok()
}

pub fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digit = |b: u8| char::from(b).to_digit(16).map(|d| d as u8);
    let b = text.as_bytes();
    if !b.len().is_multiple_of(2) {
        return None;
    }
    b.chunks_exact(2).map(|p| Some(digit(p[0])? << 4 | digit(p[1])?)).collect()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A program file of the folder, or one in `bin/` or `deps/`: plain names, no way out of the folder. Windows also
/// takes `\`, `:` (streams, drives) and names that end in a dot or a space for other files.
pub fn allowed(path: &str) -> bool {
    let plain = |part: &str| {
        !part.is_empty() && !part.ends_with(['.', ' ']) && !part.chars().any(|c| c.is_control() || "\\:*?\"<>|".contains(c))
    };
    match path.split_once('/') {
        Some((folder, rest)) => FOLDERS.contains(&folder) && rest.split('/').all(plain),
        None => {
            plain(path)
                && (DOCUMENTS.contains(&path)
                    || [".exe", ".dll"].iter().any(|end| path.to_ascii_lowercase().ends_with(end)))
        }
    }
}

fn hash_file(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher).ok()?;
    Some(hex(&hasher.finalize()))
}

/// Whether the file is there as listed.
fn has(root: &Path, f: &File) -> bool {
    let path = root.join(&f.path);
    path.metadata().is_ok_and(|m| m.len() == f.size) && hash_file(&path).as_deref() == Some(&f.sha256)
}

pub fn installed(root: &Path) -> Option<List> {
    List::parse(&std::fs::read_to_string(root.join(INSTALLED)).ok()?).ok()
}

/// Whether `list` replaces what is installed: a newer version does, and the stable one a nightly, however old, once
/// the player is back on the stable channel.
pub fn replaces(list: &List, installed: Option<&List>, nightly: bool) -> bool {
    installed.is_none_or(|now| list.serial > now.serial || !nightly && now.nightly && !list.nightly)
}

/// The version an update replaced, which can be gone back to.
pub fn previous(root: &Path) -> Option<List> {
    List::parse(&std::fs::read_to_string(root.join("previous").join(INSTALLED)).ok()?).ok()
}

/// The project updates come from when `update.toml` names none: its Radicle id, empty while it has none.
const PROJECT: &str = include_str!("update-from.txt");
/// The same files at the project's main home, a Forgejo site: `host/owner/project`. Asked first; Radicle is the way that
/// stays when it is gone.
const HOME: &str = include_str!("update-home.txt");
/// A public Radicle node that is asked over HTTPS; it sends on to one that has the project.
const NODE: &str = "seed.radicle.garden";
/// Asked in turn when [`NODE`] does not answer or does not have the project.
const OTHER_NODES: [&str; 2] = ["iris.radicle.xyz", "rosa.radicle.xyz"];

/// Where updates are taken from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A local folder that holds `update.txt` and the parts (a test, or a copy on a stick).
    Folder(PathBuf),
    /// The files of the latest release of a public project on a Forgejo site: `host/owner/project`. The release for
    /// players holds the ZIP alone; the files lie in the pre-release `update-` and its name, made public before it.
    Forge(String),
    /// The files at the head of a public Radicle project, `rid` without its `rad:`.
    Radicle { node: String, rid: String },
}

impl Source {
    /// The one `update.toml` in `root` names, else those built in, in the order they are asked.
    ///
    /// ```toml
    /// project = "rad:z..."             # or folder = 'D:\updates'
    /// node = "seed.radicle.garden"
    /// ```
    pub fn configured(root: &Path) -> Result<Vec<Self>, String> {
        let text = std::fs::read_to_string(root.join(SETTINGS)).unwrap_or_default();
        Self::all(root, &text, HOME.trim(), PROJECT.trim())
    }

    fn all(root: &Path, text: &str, home: &str, project: &str) -> Result<Vec<Self>, String> {
        if let Some(named) = Self::named(root, text, "")? {
            return Ok(vec![named]);
        }
        let home = (!home.is_empty()).then(|| Self::Forge(home.to_owned()));
        // The node named alone is Radicle's.
        Ok(home.into_iter().chain(Self::named(root, text, project)?).collect())
    }

    fn named(root: &Path, text: &str, project: &str) -> Result<Option<Self>, String> {
        let table: toml::Table = text.parse().map_err(|e| format!("{SETTINGS}: {e}"))?;
        let word = |key: &str| table.get(key).and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty());
        if let Some(folder) = word("folder") {
            return Ok(Some(Self::Folder(root.join(folder))));
        }
        let project = word("project").unwrap_or(project);
        if project.is_empty() {
            return Ok(None);
        }
        let rid = project.strip_prefix("rad:").unwrap_or(project);
        if !(20..64).contains(&rid.len()) || !rid.starts_with('z') || !rid.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(format!("{SETTINGS}: project is written as \"rad:z...\""));
        }
        let node = word("node").unwrap_or(NODE);
        if !node.contains('.') || !node.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b)) {
            return Err(format!("{SETTINGS}: node is the name of a Radicle node, like \"{NODE}\""));
        }
        Ok(Some(Self::Radicle { node: node.to_owned(), rid: rid.to_owned() }))
    }
}

/// The project is not public, or no node that was asked has it: nothing to update from yet.
const NOT_THERE: &str = "WingVIn's project was not found where updates are kept";

/// A source with what it takes to ask it.
pub struct Fetch {
    source: Source,
    agent: ureq::Agent,
    /// Not a folder: where the files of the head are. One commit throughout, so a publication in between changes nothing.
    files: String,
    /// The folder of the source the files are in: [`NIGHTLY`], or none for the stable version.
    place: &'static str,
}

/// Where a source keeps its nightly version: a list and its parts, as beside it for the stable one.
pub const NIGHTLY: &str = "nightly/";

impl Fetch {
    /// `Ok(None)`: the place is known but has nothing, as a project that is not public yet.
    pub fn new(source: Source) -> Result<Option<Self>, String> {
        let agent = ureq::AgentBuilder::new()
            .user_agent("updater")
            .https_only(true)
            .timeout_connect(std::time::Duration::from_secs(10))
            .timeout_read(std::time::Duration::from_secs(30))
            .build();
        let mut fetch = Self { source, agent, files: String::new(), place: "" };
        if let Source::Forge(project) = &fetch.source {
            let (host, name) = project.split_once('/').ok_or("the update server is not named rightly")?;
            let answer = fetch.ask(&format!("https://{host}/api/v1/repos/{name}/releases/latest")).and_then(|reply| answered(reply, release));
            fetch.files = match answer {
                Ok(tag) => format!("https://{project}/releases/download/update-{tag}"),
                Err(why) if why == NOT_THERE => return Ok(None),
                Err(why) => return Err(why),
            };
        }
        if let Source::Radicle { node, rid } = &fetch.source {
            let others = if node == NODE { &OTHER_NODES[..] } else { &[] };
            let nodes: Vec<&str> = std::iter::once(node.as_str()).chain(others.iter().copied()).collect();
            fetch.files = match fetch.first_with(rid, &nodes)? {
                Some(files) => files,
                None => return Ok(None),
            };
        }
        Ok(Some(fetch))
    }

    /// Where the files of the project's head are, on the first of `nodes` that has it. None when a node answered and
    /// none has it; the first node's error when none answered.
    fn first_with(&self, rid: &str, nodes: &[&str]) -> Result<Option<String>, String> {
        let (mut absent, mut first) = (false, None);
        for node in nodes {
            let answer = self.ask(&format!("https://{node}/api/v1/repos/rad:{rid}")).and_then(|reply| answered(reply, head));
            match answer {
                Ok(head) => return Ok(Some(format!("https://{node}/raw/rad:{rid}/{head}"))),
                Err(why) if why == NOT_THERE => absent = true,
                Err(why) => first = first.or(Some(why)),
            }
        }
        match first {
            Some(why) if !absent => Err(why),
            _ => Ok(None),
        }
    }

    fn ask(&self, url: &str) -> Result<Box<dyn Read + Send + Sync>, String> {
        match self.agent.get(url).call() {
            Ok(reply) => Ok(reply.into_reader()),
            Err(ureq::Error::Status(401 | 403 | 404, _)) => Err(NOT_THERE.into()),
            Err(ureq::Error::Status(code, _)) => Err(format!("the update server answered {code}")),
            Err(e) => Err(offline(e)),
        }
    }

    fn open(&self, name: &str) -> Result<Box<dyn Read + Send + Sync>, String> {
        match &self.source {
            Source::Folder(dir) => std::fs::File::open(dir.join(self.place).join(name)).map(|f| Box::new(f) as _).map_err(|e| format!("{name}: {e}")),
            Source::Forge(_) | Source::Radicle { .. } => self.ask(&format!("{}/{}{name}", self.files, self.place)),
        }
    }

    fn open_part(&self, part: &Part) -> Result<Box<dyn Read + '_>, String> {
        if part.pieces <= 1 {
            return Ok(self.open(&part.sha256)?);
        }
        let first = self.open(&format!("{}.0", part.sha256))?;
        Ok(Box::new(Pieces { fetch: self, part: part.sha256.clone(), next: 1, all: part.pieces, now: first }))
    }

    /// The list on offer, its signature checked.
    pub fn list(&self, key: &VerifyingKey) -> Result<List, String> {
        let mut text = String::new();
        self.open("update.txt")?.take(MOST_LIST).read_to_string(&mut text).map_err(offline)?;
        let list = verified(&text, key)?;
        if list.nightly == self.place.is_empty() {
            return Err("the update list is not of the channel it was found in".into());
        }
        Ok(list)
    }

    /// The version to offer: the stable one, or for the Nightly channel the newer of the two. With it, where its
    /// parts are.
    pub fn newest(self, key: &VerifyingKey, nightly: bool) -> Result<(Self, List), String> {
        let stable = self.list(key)?;
        if nightly {
            let other = Self { source: self.source.clone(), agent: self.agent.clone(), files: self.files.clone(), place: NIGHTLY };
            let there = match &other.source {
                Source::Folder(dir) => dir.join(NIGHTLY).join("update.txt").is_file(),
                Source::Forge(_) | Source::Radicle { .. } => true,
            };
            match other.list(key) {
                Ok(list) if list.serial > stable.serial => return Ok((other, list)),
                Ok(_) => {}
                // None is published at the moment.
                Err(why) if !there || why == NOT_THERE => {}
                Err(why) => return Err(why),
            }
        }
        Ok((self, stable))
    }
}

/// A part's pieces read as one, each asked for when the one before it ends.
struct Pieces<'a> {
    fetch: &'a Fetch,
    part: String,
    next: u64,
    all: u64,
    now: Box<dyn Read + Send + Sync>,
}

impl Read for Pieces<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let n = self.now.read(buffer)?;
            if n > 0 || buffer.is_empty() || self.next == self.all {
                return Ok(n);
            }
            self.now = self.fetch.open(&format!("{}.{}", self.part, self.next)).map_err(std::io::Error::other)?;
            self.next += 1;
        }
    }
}

/// The commit in a server's answer.
fn answered(reply: impl Read, head: fn(&str) -> Option<String>) -> Result<String, String> {
    let mut text = String::new();
    reply.take(1 << 20).read_to_string(&mut text).map_err(offline)?;
    head(&text).ok_or_else(|| "the update server's answer could not be read".to_owned())
}

/// The commit at the head of the project's main branch, from a Radicle node.
fn head(answer: &str) -> Option<String> {
    let json: serde_json::Value = serde_json::from_str(answer).ok()?;
    commit_id(json["payloads"]["xyz.radicle.project"]["meta"]["head"].as_str()?)
}

/// The name of the latest release, from a Forgejo site's answer about it.
fn release(answer: &str) -> Option<String> {
    let json: serde_json::Value = serde_json::from_str(answer).ok()?;
    let tag = json["tag_name"].as_str()?;
    let plain = |c: char| c.is_ascii_alphanumeric() || ".-_".contains(c);
    (tag.starts_with(|c: char| c.is_ascii_alphanumeric()) && tag.chars().all(plain)).then(|| tag.to_owned())
}

fn commit_id(head: &str) -> Option<String> {
    (head.len() == 40 && head.bytes().all(|b| b.is_ascii_hexdigit())).then(|| head.to_owned())
}

fn offline(e: impl std::fmt::Display) -> String {
    format!("the update source could not be reached: {e}")
}

/// Downloads what `list` has and the folder does not, checks all of it and puts it in place. `progress`: bytes so far
/// and in all. `cancelled` is asked between reads; a cancelled download changes nothing.
pub fn install(
    root: &Path,
    fetch: &Fetch,
    list: &List,
    progress: &mut dyn FnMut(u64, u64),
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    let work = root.join("update");
    let new = work.join("new");
    let io = |what: &str, e: std::io::Error| format!("{what}: {e}. Nothing was changed.");
    let _ = std::fs::remove_dir_all(&new);
    std::fs::create_dir_all(work.join("parts")).map_err(|e| io("the update folder could not be made", e))?;
    let missing: Vec<(&Part, Vec<bool>)> = list
        .parts
        .iter()
        .map(|p| (p, p.files.iter().map(|f| !has(root, f)).collect::<Vec<_>>()))
        .filter(|(_, wanted)| wanted.contains(&true))
        .collect();
    let all: u64 = missing.iter().map(|(p, _)| p.size).sum();
    let mut done = 0u64;
    progress(0, all);
    for (part, wanted) in &missing {
        let packed = work.join("parts").join(&part.sha256);
        // One that came whole before an update was cut off is not fetched again.
        if hash_file(&packed).as_deref() != Some(&part.sha256) {
            let mut from = fetch.open_part(part)?.take(part.size + 1);
            let mut to = std::fs::File::create(&packed).map_err(|e| io("the download could not be written", e))?;
            let mut hasher = Sha256::new();
            let mut got = 0u64;
            let mut buffer = vec![0u8; 256 << 10];
            loop {
                if cancelled() {
                    return Err("cancelled. Nothing was changed.".into());
                }
                let n = from.read(&mut buffer).map_err(|e| format!("the download stopped: {e}. Nothing was changed."))?;
                if n == 0 {
                    break;
                }
                hasher.update(&buffer[..n]);
                to.write_all(&buffer[..n]).map_err(|e| io("the download could not be written", e))?;
                got += n as u64;
                progress(done + got.min(part.size), all);
            }
            if got != part.size || hex(&hasher.finalize()) != part.sha256 {
                drop(to);
                let _ = std::fs::remove_file(&packed);
                return Err("a download did not arrive as it was sent. Nothing was changed: try again.".into());
            }
        }
        done += part.size;
        progress(done, all);
        let packed = std::fs::File::open(&packed).map_err(|e| io("the download could not be read", e))?;
        let mut files = flate2::read::DeflateDecoder::new(std::io::BufReader::new(packed));
        for (f, wanted) in part.files.iter().zip(wanted) {
            let mut one = (&mut files).take(f.size);
            if !wanted {
                std::io::copy(&mut one, &mut std::io::sink()).map_err(|e| io("the download could not be unpacked", e))?;
                continue;
            }
            let path = new.join(&f.path);
            path.parent().map_or(Ok(()), std::fs::create_dir_all).map_err(|e| io("the update could not be written", e))?;
            let mut to = std::fs::File::create(&path).map_err(|e| io("the update could not be written", e))?;
            std::io::copy(&mut one, &mut to).and_then(|_| to.sync_all()).map_err(|e| io("the update could not be written", e))?;
            drop(to);
            if hash_file(&path).as_deref() != Some(&f.sha256) {
                return Err(format!("{} is not as listed after unpacking. Nothing was changed.", f.path));
            }
        }
    }
    clear_previous(root)?;
    commit(root, list)
}

fn clear_previous(root: &Path) -> Result<(), String> {
    let previous = root.join("previous");
    let _ = std::fs::remove_dir_all(&previous);
    if previous.exists() {
        return Err("the folder `previous` could not be cleared (is a file in it in use? restart WingVIn). Nothing was changed.".into());
    }
    Ok(())
}

/// Goes back to the version the last update replaced; that update's own files become `previous`.
pub fn go_back(root: &Path) -> Result<(), String> {
    let list = previous(root).ok_or("there is no earlier version to go back to")?;
    let new = root.join("update").join("new");
    let _ = std::fs::remove_dir_all(&new);
    let _ = std::fs::create_dir_all(root.join("update"));
    std::fs::rename(root.join("previous"), &new).map_err(|e| format!("the earlier version could not be moved: {e}. Nothing was changed."))?;
    let _ = std::fs::remove_file(new.join(INSTALLED));
    commit(root, &list)
}

/// The staged files are whole: from here on the move is finished, at the next start if not now.
fn commit(root: &Path, list: &List) -> Result<(), String> {
    let marker = root.join("update").join("commit.txt");
    let partial = marker.with_extension("part");
    std::fs::write(&partial, list.text())
        .and_then(|()| std::fs::rename(&partial, &marker))
        .map_err(|e| format!("the update could not be begun: {e}. Nothing was changed."))?;
    finish(root).map(|_| ())
}

/// A rename that waits for whoever looks at the file just now (a virus scanner reads each new program): up to 10 s.
fn moved(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut wait = std::time::Duration::from_millis(50);
    loop {
        match std::fs::rename(from, to) {
            // 5, 32, 33: Windows' refusals while another program has the file open.
            Err(e) if cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33)) && wait.as_secs() < 5 => {
                std::thread::sleep(wait);
                wait *= 2;
            }
            other => return other,
        }
    }
}

/// Whether an update waits to be moved into place.
pub fn staged(root: &Path) -> bool {
    root.join("update").join("commit.txt").exists()
}

/// Moves a staged update into place, if there is one. True: something was moved. Safe to do again after a stop.
pub fn finish(root: &Path) -> Result<bool, String> {
    let work = root.join("update");
    let marker = work.join("commit.txt");
    let Ok(text) = std::fs::read_to_string(&marker) else { return Ok(false) };
    let list = List::parse(&text)?;
    let new = work.join("new");
    let previous = root.join("previous");
    let told = |path: &str, e: std::io::Error| format!("{path} could not be replaced ({e}). Close the game and start WingVIn again: it finishes the update.");
    let shelve = |path: &str| -> Result<(), String> {
        let (from, to) = (root.join(path), previous.join(path));
        if !from.exists() {
            return Ok(());
        }
        to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| moved(&from, &to)).map_err(|e| told(path, e))
    };
    // The program last: a stop before it leaves a program that starts and finishes the move.
    let mut files: Vec<&File> = list.files().collect();
    files.sort_by_key(|f| f.path == PROGRAM);
    for f in files {
        let staged = new.join(&f.path);
        if !staged.exists() {
            continue;
        }
        shelve(&f.path)?;
        let to = root.join(&f.path);
        if let Err(e) = to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| moved(&staged, &to)) {
            // Never a folder without its program: the old file comes back, and the next start tries again.
            let _ = moved(&previous.join(&f.path), &to);
            return Err(told(&f.path, e));
        }
    }
    if let Some(old) = installed(root) {
        for gone in old.files().filter(|o| list.files().all(|f| f.path != o.path)) {
            shelve(&gone.path)?;
        }
    }
    shelve(INSTALLED)?;
    std::fs::write(root.join(INSTALLED), &text).map_err(|e| told(INSTALLED, e))?;
    let _ = std::fs::remove_file(&marker);
    let _ = std::fs::remove_dir_all(&work);
    Ok(true)
}

/// The program's files as a list, packed into `out`. Each file of the folder itself is a part; under `bin/` and
/// `deps/` the files of one folder share a part (a release holds at most 1000 files).
pub fn pack(root: &Path, out: &Path, serial: u64, version: &str, nightly: bool, notes: &[String]) -> Result<List, String> {
    fn walk(dir: &Path, found: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() { walk(&path, found)? } else { found.push(path) }
        }
        Ok(())
    }
    let name = |path: &Path| -> Result<String, String> {
        let inside = path.strip_prefix(root).map_err(|e| e.to_string())?;
        Ok(inside.components().filter_map(|c| if let Component::Normal(n) = c { n.to_str() } else { None }).collect::<Vec<_>>().join("/"))
    };
    let mut found = Vec::new();
    for entry in std::fs::read_dir(root).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        // Of the folder itself only the program's own files; settings stay where they are.
        if path.is_file() && allowed(&name(&path)?) {
            found.push(path);
        }
    }
    for folder in FOLDERS {
        if root.join(folder).is_dir() {
            walk(&root.join(folder), &mut found).map_err(|e| format!("{folder}: {e}"))?;
        }
    }
    let mut groups: std::collections::BTreeMap<String, Vec<(String, PathBuf)>> = Default::default();
    for path in found {
        let name = name(&path)?;
        if [".log", ".dmp", ".lock"].iter().any(|end| name.ends_with(end)) {
            continue;
        }
        if !allowed(&name) {
            return Err(format!("{name}: a name an update cannot carry"));
        }
        let parts: Vec<&str> = name.split('/').collect();
        let group = if parts.len() > 2 { parts[..2].join("/") } else { name.clone() };
        groups.entry(group).or_default().push((name, path));
    }
    if !groups.contains_key(PROGRAM) {
        return Err(format!("{PROGRAM} is not in {}", root.display()));
    }
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let mut list = List { serial, version: version.to_owned(), nightly, notes: notes.to_vec(), parts: Vec::new() };
    for (group, mut files) in groups {
        files.sort();
        let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        let mut listed = Vec::new();
        for (name, path) in files {
            let bytes = std::fs::read(&path).map_err(|e| format!("{name}: {e}"))?;
            encoder.write_all(&bytes).map_err(|e| e.to_string())?;
            listed.push(File { sha256: hex(&Sha256::digest(&bytes)), size: bytes.len() as u64, path: name });
        }
        let bytes = encoder.finish().map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MOST_PART {
            return Err(format!("{group}: larger packed than one part may be"));
        }
        let sha256 = hex(&Sha256::digest(&bytes));
        let pieces = bytes.len().div_ceil(PIECE).max(1);
        if pieces == 1 {
            std::fs::write(out.join(&sha256), &bytes).map_err(|e| e.to_string())?;
        } else {
            for (i, piece) in bytes.chunks(PIECE).enumerate() {
                std::fs::write(out.join(format!("{sha256}.{i}")), piece).map_err(|e| e.to_string())?;
            }
        }
        list.parts.push(Part { sha256, size: bytes.len() as u64, pieces: pieces as u64, files: listed });
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pengvin-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn put(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(root: &Path, path: &str) -> Option<String> {
        std::fs::read_to_string(root.join(path)).ok()
    }

    fn sign(list: &List, key: &SigningKey) -> String {
        let text = list.text();
        format!("{text}sig {}\n", hex(&key.sign(text.as_bytes()).to_bytes()))
    }

    #[test]
    fn an_update_goes_in_and_back_and_leaves_saves_and_settings_alone() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let (theirs, ours, out) = (folder("theirs"), folder("ours"), folder("out"));
        for root in [&theirs, &ours] {
            put(root, "WingVIn.exe", "program 1");
            put(root, "deps/fsr/a.dll", "fsr");
            put(root, "bin/gone.txt", "gone");
        }
        put(&theirs, "config.toml", "mine");
        put(&theirs, "saves/save.dat", "my save");
        let first = pack(&ours, &out, 1, "first", false, &[]).unwrap();
        put(&theirs, INSTALLED, &first.text());

        put(&ours, "WingVIn.exe", "program 2");
        std::fs::remove_file(ours.join("bin/gone.txt")).unwrap();
        let second = pack(&ours, &out, 2, "second", false, &["Faster".into()]).unwrap();
        std::fs::write(out.join("update.txt"), sign(&second, &key)).unwrap();

        let fetch = Fetch::new(Source::Folder(out)).unwrap().unwrap();
        let offered = fetch.list(&key.verifying_key()).unwrap();
        assert_eq!(offered, second);
        install(&theirs, &fetch, &offered, &mut |_, _| (), &|| false).unwrap();
        assert_eq!(read(&theirs, "WingVIn.exe").as_deref(), Some("program 2"));
        assert_eq!(read(&theirs, "bin/gone.txt"), None);
        assert_eq!(previous(&theirs).unwrap().version, "first");

        go_back(&theirs).unwrap();
        assert_eq!(read(&theirs, "WingVIn.exe").as_deref(), Some("program 1"));
        assert_eq!(read(&theirs, "bin/gone.txt").as_deref(), Some("gone"));
        assert_eq!(read(&theirs, "config.toml").as_deref(), Some("mine"));
        assert_eq!(read(&theirs, "saves/save.dat").as_deref(), Some("my save"));
    }

    #[test]
    fn a_large_part_goes_in_pieces_and_a_lost_one_changes_nothing() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let (theirs, ours, out) = (folder("theirs3"), folder("ours3"), folder("out3"));
        // Does not pack: hashes one after another.
        let mut big = Vec::new();
        while big.len() < PIECE * 2 + 5000 {
            big.extend(Sha256::digest((big.len() as u64).to_le_bytes()));
        }
        std::fs::write(ours.join(PROGRAM), &big).unwrap();
        put(&theirs, PROGRAM, "program 1");
        let list = pack(&ours, &out, 2, "second", false, &[]).unwrap();
        assert_eq!(list.parts[0].pieces, 3);
        assert!(std::fs::read_dir(&out).unwrap().all(|f| f.unwrap().metadata().unwrap().len() <= PIECE as u64));
        std::fs::write(out.join("update.txt"), sign(&list, &key)).unwrap();
        let fetch = Fetch::new(Source::Folder(out.clone())).unwrap().unwrap();
        let offered = fetch.list(&key.verifying_key()).unwrap();
        assert_eq!(offered, list);

        let last = out.join(format!("{}.2", list.parts[0].sha256));
        std::fs::rename(&last, out.join("away")).unwrap();
        assert!(install(&theirs, &fetch, &offered, &mut |_, _| (), &|| false).is_err());
        assert_eq!(read(&theirs, PROGRAM).as_deref(), Some("program 1"));
        std::fs::rename(out.join("away"), &last).unwrap();
        install(&theirs, &fetch, &offered, &mut |_, _| (), &|| false).unwrap();
        assert!(std::fs::read(theirs.join(PROGRAM)).unwrap() == big);
    }

    #[cfg(windows)]
    #[test]
    fn a_file_somebody_reads_is_waited_for_and_a_kept_one_leaves_the_old_program() {
        use std::os::windows::fs::OpenOptionsExt;
        let held = |path: PathBuf| std::fs::OpenOptions::new().read(true).share_mode(1).open(path).unwrap();
        for (name, frees) in [("held1", true), ("held2", false)] {
            let theirs = folder(name);
            put(&theirs, PROGRAM, "program 1");
            put(&theirs, "update/new/WingVIn.exe", "program 2");
            let file = File { sha256: "0".repeat(64), size: 9, path: PROGRAM.into() };
            let part = Part { sha256: "0".repeat(64), size: 9, pieces: 1, files: vec![file] };
            put(&theirs, "update/commit.txt", &List { serial: 2, version: "2".into(), nightly: false, notes: vec![], parts: vec![part] }.text());
            let reader = held(theirs.join("update/new/WingVIn.exe"));
            if frees {
                let waits = std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                    drop(reader);
                });
                assert_eq!(finish(&theirs), Ok(true));
                waits.join().unwrap();
                assert_eq!(read(&theirs, PROGRAM).as_deref(), Some("program 2"));
            } else {
                assert!(finish(&theirs).is_err());
                assert_eq!(read(&theirs, PROGRAM).as_deref(), Some("program 1"));
                drop(reader);
                assert_eq!(finish(&theirs), Ok(true));
                assert_eq!(read(&theirs, PROGRAM).as_deref(), Some("program 2"));
            }
        }
    }

    #[test]
    fn a_changed_list_is_refused() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let (ours, out) = (folder("ours2"), folder("out2"));
        put(&ours, "WingVIn.exe", "p");
        let list = pack(&ours, &out, 2, "v2", false, &[]).unwrap();
        let signed = sign(&list, &key);
        assert!(verified(&signed, &key.verifying_key()).is_ok());
        assert!(verified(&signed.replace("v2", "v3"), &key.verifying_key()).is_err());
        assert!(verified(&signed, &SigningKey::from_bytes(&[8; 32]).verifying_key()).is_err());
        assert!(verified(&list.text(), &key.verifying_key()).is_err());
    }

    #[test]
    fn a_nightly_reaches_only_those_who_chose_it_and_stable_is_the_way_back() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let (ours, out) = (folder("ours4"), folder("out4"));
        put(&ours, PROGRAM, "stable");
        let publish = |serial: u64, nightly: bool| {
            let to = if nightly { out.join(NIGHTLY) } else { out.clone() };
            std::fs::create_dir_all(&to).unwrap();
            let list = pack(&ours, &to, serial, &format!("v{serial}"), nightly, &[]).unwrap();
            std::fs::write(to.join("update.txt"), sign(&list, &key)).unwrap();
            list
        };
        let offered = |nightly: bool| Fetch::new(Source::Folder(out.clone())).unwrap().unwrap().newest(&key.verifying_key(), nightly);
        let stable = publish(5, false);
        assert_eq!(offered(true).unwrap().1, stable, "no nightly is out");
        put(&ours, PROGRAM, "nightly");
        let nightly = publish(6, true);
        assert_eq!(offered(false).unwrap().1, stable);
        let (from, list) = offered(true).unwrap();
        assert_eq!(list, nightly);
        let theirs = folder("theirs4");
        put(&theirs, PROGRAM, "stable");
        install(&theirs, &from, &list, &mut |_, _| (), &|| false).unwrap();
        assert_eq!(read(&theirs, PROGRAM).as_deref(), Some("nightly"));
        assert!(installed(&theirs).unwrap().nightly);

        assert!(!replaces(&nightly, Some(&nightly), true));
        assert!(!replaces(&stable, Some(&nightly), true), "on Nightly nothing goes back by itself");
        assert!(replaces(&stable, Some(&nightly), false));
        assert!(!replaces(&stable, Some(&stable), false));
        let newer = publish(7, false);
        assert_eq!(offered(true).unwrap().1, newer);

        // A nightly put where the stable version belongs is refused.
        std::fs::copy(out.join(NIGHTLY).join("update.txt"), out.join("update.txt")).unwrap();
        assert!(offered(false).is_err());
    }

    #[test]
    fn only_the_programs_own_files_can_be_named() {
        for good in ["WingVIn.exe", "vulkan-1.dll", "bin/a.exe", "deps/fsr/a b.dll", "README.txt"] {
            assert!(allowed(good), "{good}");
        }
        for bad in ["config.toml", "update.toml", "gui.json", "saves/x", "mods/a.dll", "bin/../x", "bin/", "/bin/x", "bin\\..\\x", "bin/C:x", "bin/x.", "C:/x", "", INSTALLED] {
            assert!(!allowed(bad), "{bad}");
        }
    }

    #[test]
    fn a_project_is_asked_at_a_node_and_nothing_else() {
        let root = Path::new("x");
        let rid = "z2K8fticzSEZb5PF9YDFk2GHY3V3b";
        let at = |node: &str| Ok(Some(Source::Radicle { node: node.into(), rid: rid.into() }));
        assert_eq!(Source::named(root, "", ""), Ok(None));
        assert_eq!(Source::named(root, "", rid), at(NODE));
        assert_eq!(Source::named(root, &format!("project = \"rad:{rid}\"\nnode = \"a.example\""), ""), at("a.example"));
        assert_eq!(Source::named(root, "folder = \"up\"", rid), Ok(Some(Source::Folder(root.join("up")))));
        for bad in ["project = \"rad:../../x\"", "project = \"https://a.example/z\"", &format!("project = \"{rid}\"\nnode = \"a.example/x\"")] {
            assert!(Source::named(root, bad, "").is_err(), "{bad}");
        }
        let forge = Source::Forge("a.example/b/c".into());
        let radicle = Source::Radicle { node: NODE.into(), rid: rid.into() };
        assert_eq!(Source::all(root, "", "a.example/b/c", rid), Ok(vec![forge, radicle.clone()]));
        assert_eq!(Source::all(root, "", "", rid), Ok(vec![radicle]));
        assert_eq!(Source::all(root, "folder = \"up\"", "a.example/b/c", rid), Ok(vec![Source::Folder(root.join("up"))]), "a named one alone");
        let commit = "d3d6687c86508514d4ecc9861c2f8fd6825ef52e";
        assert_eq!(release(r#"{"id":1,"tag_name":"0.1.20","draft":false}"#).as_deref(), Some("0.1.20"));
        assert_eq!(release(r#"{"tag_name":"../x"}"#), None);
        assert_eq!(head(&format!(r#"{{"payloads":{{"xyz.radicle.project":{{"meta":{{"head":"{commit}"}}}}}}}}"#)).as_deref(), Some(commit));
        assert_eq!(head(r#"{"payloads":{"xyz.radicle.project":{"meta":{"head":"../x"}}}}"#), None);
    }

    #[test]
    fn the_built_in_key_is_one() {
        assert!(key().is_some());
    }
}
