//! XGameSave: the user's game saves, kept on the host under the title's
//! data directory, next to persistent local storage (`runtime::Title::
//! saves`), never in the cache. A provider is a folder per user and
//! service configuration, a container a folder in it.
//!
//! An update is all or nothing, as documented: each one writes a complete
//! new version of the container (`v<N>.new/`, unchanged blobs hard-linked
//! from the previous version), flushed to disk, and one directory rename
//! commits it (`v<N>`); the highest committed version is the container.
//! A crash leaves the old version or the new one, never a mix; leftovers
//! are removed on sight. Deleting a container renames it away first.
//!
//! Names are exact: a version's `manifest` holds the container's name, its
//! display name and the blob names (blob `i` is the file `i`), so case,
//! characters the host forbids, reserved device names and length never
//! reach a file name. Beside it, `blobs` holds the number of blob names
//! (u32 LE): a manifest that lost its tail can still parse, with fewer
//! names, and the count tells it from a whole one. Versions written before
//! the count have no `blobs` file and are read as before. A container's
//! folder is its name made safe (and shortened) plus a hash of the exact
//! name, so names differing only in case get different folders. Offline there is no cloud copy, so nothing
//! ever needs a sync.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::VecDeque;
use std::ffi::{CString, c_char, c_void};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::xasync::{self, AsyncBlock, E_INVALIDARG};
use super::xgameruntime::{
    Guid, HRESULT, Interface, Methods, Object, S_OK, add_ref, missing, put, text,
};
use super::{save_appearance, storage, xuser};
use crate::runtime;

pub const PROVIDER: Guid = Guid::new(
    0x704c_3f58,
    0xe629,
    0x4cc2,
    [0xb1, 0x97, 0x30, 0x51, 0x1b, 0x99, 0x6f, 0xe2],
);
/// As the title (2026) asks for it; every slot it calls takes
/// the public API's arguments in the same order as under the provider's
/// own id (older titles).
pub const IID_2026: Guid = Guid::new(
    0x1bff_f3af,
    0xf14a,
    0x40a3,
    [0x8e, 0x35, 0x9a, 0xda, 0x90, 0x65, 0x93, 0xf9],
);

pub static OBJECT: Object = Object::new("game save", &VTABLE);
pub const INTERFACES: &[Interface] =
    &[(PROVIDER, PROVIDER, &OBJECT), (PROVIDER, IID_2026, &OBJECT)];

// The public API's error codes.
pub const INVALID_CONTAINER_NAME: HRESULT = 0x8083_0001_u32 as i32;
pub const NO_ACCESS: HRESULT = 0x8083_0002_u32 as i32;
pub const OUT_OF_LOCAL_STORAGE: HRESULT = 0x8083_0003_u32 as i32;
pub const UPDATE_TOO_BIG: HRESULT = 0x8083_0005_u32 as i32;
pub const QUOTA_EXCEEDED: HRESULT = 0x8083_0006_u32 as i32;
pub const BUFFER_TOO_SMALL: HRESULT = 0x8083_0007_u32 as i32;
pub const BLOB_NOT_FOUND: HRESULT = 0x8083_0008_u32 as i32;

/// Per user and title, as documented.
const QUOTA: u64 = 256 << 20;
/// What one update may write in all, as documented.
const MAX_UPDATE: usize = 16 << 20;
const MANIFEST: &str = "manifest";
const STORY_DATA: &str = "Save Game Data";

fn story_slot(name: &str) -> bool {
    name.strip_prefix("SARC").is_some_and(|index| index.len() == 4 && index.bytes().all(|b| b.is_ascii_digit()))
}
/// The number of blob names in the version's manifest (u32 LE). Not a
/// number, so no blob file can have this name.
const BLOB_COUNT: &str = "blobs";
/// Readable part of a container's folder name, at most.
const READABLE: usize = 100;

/// Every save operation, so none sees another's half-made version.
static SAVES: Mutex<()> = Mutex::new(());

fn saves_lock() -> std::sync::MutexGuard<'static, ()> {
    SAVES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Sequence the storage operations by submission, independently of the
/// order in which the XAsync background threads start.
static SUBMISSIONS: (Mutex<VecDeque<Arc<()>>>, Condvar) =
    (Mutex::new(VecDeque::new()), Condvar::new());

struct SaveTurn(Arc<()>);

impl SaveTurn {
    fn enqueue() -> Self {
        let token = Arc::new(());
        SUBMISSIONS.0.lock().unwrap_or_else(|e| e.into_inner()).push_back(token.clone());
        Self(token)
    }

    fn wait(&self) {
        let (queue, changed) = &SUBMISSIONS;
        let queue = queue.lock().unwrap_or_else(|e| e.into_inner());
        drop(changed.wait_while(queue, |queue| {
            !queue.front().is_some_and(|next| Arc::ptr_eq(next, &self.0))
        }).unwrap_or_else(|e| e.into_inner()));
    }
}

impl Drop for SaveTurn {
    fn drop(&mut self) {
        let (queue, changed) = &SUBMISSIONS;
        let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
        // A rejected XAsync block drops its turn even if the worker never ran.
        queue.retain(|queued| !Arc::ptr_eq(queued, &self.0));
        changed.notify_all();
    }
}

/// The previous complete revision remains readable if the process has to
/// terminate before this wait finishes.
pub(super) fn drain_submissions(timeout: Duration) -> bool {
    let (queue, changed) = &SUBMISSIONS;
    let queue = queue.lock().unwrap_or_else(|e| e.into_inner());
    let (queue, _) = changed.wait_timeout_while(queue, timeout, |queue| !queue.is_empty())
        .unwrap_or_else(|e| e.into_inner());
    queue.is_empty()
}

fn storage_async(
    block: *mut AsyncBlock,
    identity: *const c_void,
    work: impl FnOnce() -> Result<Vec<u8>, HRESULT> + Send + 'static,
) -> HRESULT {
    let turn = SaveTurn::enqueue();
    xasync::pending_with(block, identity, move || {
        turn.wait();
        let result = work();
        // Release the storage queue before XAsync invokes the title callback.
        drop(turn);
        result
    })
}

fn status_result(hr: HRESULT) -> Result<Vec<u8>, HRESULT> {
    if hr < 0 { Err(hr) } else { Ok(Vec::new()) }
}

/// `name` as a file name: letters, digits, `-` and `_` stay, every other
/// byte becomes `%XX`. The result never contains a dot.
fn file_name(name: &str) -> String {
    name.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The name behind a file name from [`file_name`]; `None` for other files.
fn decode(file: &str) -> Option<String> {
    if file.contains('.') {
        return None;
    }
    let mut out = Vec::new();
    let mut bytes = file.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

/// The container's folder: its name made safe, cut short, then `~` and a
/// hash of the exact name (64-bit FNV-1a, stable across builds).
fn container_dir(root: &Path, name: &str) -> PathBuf {
    let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    let mut readable = file_name(name);
    readable.truncate(READABLE); // ASCII only
    root.join(format!("{readable}~{hash:016x}"))
}

/// Documented: the path part (up to the last `/`) letters, digits, `_` and
/// `/`; the file part letters, digits, `_`, `.` and `-`, not empty, not
/// ending in `.`, no `..`; 256 characters at most.
fn valid_container(name: &str) -> bool {
    let (path, file) = name.rsplit_once('/').unwrap_or(("", name));
    name.len() <= 256
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'/')
        && !file.is_empty()
        && !file.ends_with('.')
        && !file.contains("..")
        && file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// A committed version of a container.
struct Version {
    dir: PathBuf,
    /// Includes occupied newer numbers whose version could not be read.
    highest: u64,
    name: String,
    display: String,
    /// Blob names; blob `i` is the file `i`.
    blobs: Vec<String>,
}

impl Version {
    fn blob(&self, i: usize) -> PathBuf {
        self.dir.join(i.to_string())
    }

    fn sizes(&self) -> Vec<(String, u64)> {
        let size = |i| std::fs::metadata(self.blob(i)).map_or(0, |m| m.len());
        let blobs = self.blobs.iter().enumerate();
        blobs.map(|(i, n)| (n.clone(), size(i))).collect()
    }
}

/// The manifest: length-prefixed strings (u32 LE): container name, display
/// name, then each blob name.
fn manifest(name: &str, display: &str, blobs: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for s in [name, display].into_iter().chain(blobs.iter().copied()) {
        out.extend_from_slice(&(s.len() as u32).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    }
    out
}

fn parse_manifest(bytes: &[u8]) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let (len, tail) = rest.split_first_chunk::<4>()?;
        let len = u32::from_le_bytes(*len) as usize;
        out.push(String::from_utf8(tail.get(..len)?.to_vec()).ok()?);
        rest = &tail[len..];
    }
    (out.len() >= 2).then_some(out)
}

fn version_number(name: &str) -> Option<u64> {
    let digits = name.strip_prefix('v')?;
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// VIctory's recovery rule: establish a readable version before pruning
/// any older one. A broken newer directory keeps its number, not its priority.
fn current(dir: &Path) -> std::io::Result<Option<Version>> {
    let mut committed = Vec::new();
    let mut highest = 0;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let file = entry.file_name();
        let file = file.to_string_lossy();
        if let Some(n) = version_number(&file) {
            highest = highest.max(n);
            if entry.path().is_dir() { committed.push(n); }
        } else if file.strip_suffix(".new").and_then(version_number).is_some() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    committed.sort_unstable_by(|a, b| b.cmp(a));
    for (i, number) in committed.iter().enumerate() {
        let path = dir.join(format!("v{number}"));
        let manifest = match std::fs::read(path.join(MANIFEST)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        let Some(mut names) = parse_manifest(&manifest) else { continue };
        let blobs = names.split_off(2);
        let Ok([name, display]) = <[String; 2]>::try_from(names) else { continue };
        // A manifest cut at a string boundary parses with fewer blob names
        // whose files are here; the count, written before it, tells. None:
        // a version written before the count.
        match std::fs::read(path.join(BLOB_COUNT)) {
            Ok(count) if count == (blobs.len() as u32).to_le_bytes() => {}
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let expected = container_dir(Path::new(""), &name);
        if !dir.file_name().zip(expected.file_name()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b)) {
            continue;
        }
        let complete = (0..blobs.len()).try_fold(true, |ok, b| -> std::io::Result<bool> {
            match std::fs::metadata(path.join(b.to_string())) {
                Ok(m) => Ok(ok && m.is_file()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(e) => Err(e),
            }
        })?;
        if !complete { continue; }
        for old in &committed[i + 1..] {
            let _ = std::fs::remove_dir_all(dir.join(format!("v{old}")));
        }
        return Ok(Some(Version { dir: path, highest, name, display, blobs }));
    }
    if highest == 0 { Ok(None) } else {
        Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "no complete committed save version"))
    }
}

/// The version of container `name` in `dir`; none for a missing container
/// or another name that hashes alike.
fn current_named(dir: &Path, name: &str) -> std::io::Result<Option<Version>> {
    match current(dir) {
        Ok(v) => Ok(v.filter(|v| v.name == name)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Where a crash test stops the process (test builds only).
fn step() {
    #[cfg(test)]
    crash_tests::crash_point();
}

/// A blob of a new version: new data, or the previous version's file.
enum Source<'a> {
    Data(&'a [u8]),
    Kept(PathBuf),
}

/// Link unchanged blobs first. Only the ones that could not be linked need
/// room for another copy while the previous version is still committed.
fn stage_kept(
    staged: &Path,
    blobs: &[(&str, Source<'_>)],
    manifest_len: usize,
    link: impl Fn(&Path, &Path) -> std::io::Result<()>,
    free: impl FnOnce(&Path) -> Option<u64>,
) -> std::io::Result<()> {
    let mut needed = (manifest_len as u64).saturating_add(size_of::<u32>() as u64);
    let mut copies = Vec::new();
    for (i, (_, source)) in blobs.iter().enumerate() {
        match source {
            Source::Data(data) => needed = needed.saturating_add(data.len() as u64),
            Source::Kept(from) => {
                let to = staged.join(i.to_string());
                if link(from, &to).is_err() {
                    needed = needed.saturating_add(std::fs::metadata(from)?.len());
                    copies.push((from, to));
                } else {
                    step();
                }
            }
        }
    }
    if !copies.is_empty() && needed > free(staged).unwrap_or(0) {
        return Err(std::io::ErrorKind::StorageFull.into());
    }
    for (from, to) in copies {
        std::fs::copy(from, to)?;
        step();
    }
    Ok(())
}

/// How many times a save is tried again, and the wait before each: at most 8 x 290 ms, 2.3 s,
/// for a file a virus scanner, an indexer or a backup tool holds for a moment (clancy d7085e9,
/// after ReVIctory 330fd13). Each try of [`commit`] starts by clearing its own `v<N>.new` and
/// writes the whole version again, and no committed version is touched before the rename, so
/// a try again cannot mix two writes.
const SAVE_RETRIES: u32 = 8;
const SAVE_RETRY_MS: u64 = 290;

/// Windows' errors of a file another program holds: 5 (access denied), 32 (sharing violation),
/// 33 (lock violation). Any other error is not tried again.
fn held_by_another(error: &std::io::Error) -> bool {
    matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

/// `op` run again, up to [`SAVE_RETRIES`] times after the first, while it fails with an error
/// of [`held_by_another`]; `wait` is called with the pause before each new try.
fn retried<T>(
    mut op: impl FnMut() -> std::io::Result<T>,
    mut wait: impl FnMut(std::time::Duration),
    mut said: impl FnMut(&std::io::Error, u32),
) -> std::io::Result<T> {
    let mut attempt = 0;
    loop {
        match op() {
            Err(e) if attempt < SAVE_RETRIES && held_by_another(&e) => {
                attempt += 1;
                said(&e, attempt);
                wait(std::time::Duration::from_millis(SAVE_RETRY_MS));
            }
            done => return done,
        }
    }
}

/// [`commit`], tried again while a file is held by another program (see [`retried`]).
fn commit_retried(
    dir: &Path,
    number: u64,
    name: &str,
    display: &str,
    blobs: &[(&str, Source<'_>)],
    appearance: Option<&str>,
) -> std::io::Result<()> {
    retried(
        || commit(dir, number, name, display, blobs, appearance),
        std::thread::sleep,
        |e, attempt| {
            tracing::warn!(dir = %dir.display(), error = %e, attempt, retries = SAVE_RETRIES, "game save: a file is held by another program; trying again");
        },
    )
}

/// Writes version `number` of the container in `dir` and commits it.
fn commit(
    dir: &Path,
    number: u64,
    name: &str,
    display: &str,
    blobs: &[(&str, Source<'_>)],
    appearance: Option<&str>,
) -> std::io::Result<()> {
    let staged = dir.join(format!("v{number}.new"));
    if staged.exists() {
        std::fs::remove_dir_all(&staged)?;
    }
    std::fs::create_dir_all(&staged)?;
    let write = |path: PathBuf, data: &[u8]| -> std::io::Result<()> {
        let mut file = std::fs::File::create(path)?;
        file.write_all(data)?;
        file.sync_all()
    };
    let names: Vec<&str> = blobs.iter().map(|(n, _)| *n).collect();
    let manifest = manifest(name, display, &names);
    stage_kept(
        &staged, blobs, manifest.len() + appearance.map_or(0, str::len),
        |from, to| std::fs::hard_link(from, to), storage::disk_free,
    )?;
    for (i, (_, source)) in blobs.iter().enumerate() {
        if let Source::Data(data) = source {
            write(staged.join(i.to_string()), data)?;
            step();
        }
    }
    if let Some(appearance) = appearance {
        write(staged.join(save_appearance::FILE), appearance.as_bytes())?;
        step();
    }
    write(staged.join(BLOB_COUNT), &(names.len() as u32).to_le_bytes())?;
    write(staged.join(MANIFEST), &manifest)?;
    step();
    std::fs::rename(&staged, dir.join(format!("v{number}")))?;
    step();
    Ok(())
}

#[cfg(test)]
#[test]
fn save_copy_fallback_checks_all_unlinked_blobs_before_writing() {
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("larp-save-copy-{}-{unique}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let old = root.join("old");
    std::fs::write(&old, b"keep").unwrap();
    let blobs = [
        ("new", Source::Data(b"123")),
        ("first copy", Source::Kept(old.clone())),
        ("linked", Source::Kept(old.clone())),
        ("second copy", Source::Kept(old.clone())),
    ];
    let manifest_len = manifest("slot", "", &["new", "first copy", "linked", "second copy"]).len();
    let link = |_: &Path, to: &Path| {
        if to.ends_with("2") {
            // Stand in for a directory entry that needs no new blob data.
            std::fs::File::create_new(to).map(drop)
        } else {
            Err(std::io::ErrorKind::Unsupported.into())
        }
    };
    // The manifest, four-byte blob count, three new bytes and two copies need room.
    // The successful link costs no additional blob data.
    let needed = manifest_len as u64 + 4 + 3 + 4 + 4;
    let staged = root.join("too-small");
    std::fs::create_dir(&staged).unwrap();
    let error = stage_kept(&staged, &blobs, manifest_len, link, |_| Some(needed - 1)).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::StorageFull);
    assert!(!staged.join("1").exists() && !staged.join("3").exists());
    assert_eq!(std::fs::read(&old).unwrap(), b"keep");

    let staged = root.join("fits");
    std::fs::create_dir(&staged).unwrap();
    stage_kept(&staged, &blobs, manifest_len, link, |_| Some(needed)).unwrap();
    assert_eq!(std::fs::metadata(staged.join("2")).unwrap().len(), 0);
    for i in [1, 3] {
        assert_eq!(std::fs::read(staged.join(i.to_string())).unwrap(), b"keep");
    }

    let staged = root.join("other-volume");
    std::fs::create_dir(&staged).unwrap();
    // Across volumes all three kept blobs need copies. Only the destination is short.
    let error = stage_kept(&staged, &blobs, manifest_len,
        |_, _| Err(std::io::ErrorKind::CrossesDevices.into()),
        |dir| Some(if dir == staged { needed } else { u64::MAX }),
    ).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::StorageFull);
    assert!(std::fs::read_dir(&staged).unwrap().next().is_none());
    let error = stage_kept(&staged, &blobs, manifest_len,
        |_, _| Err(std::io::ErrorKind::CrossesDevices.into()), |_| None,
    ).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::StorageFull);
    assert!(std::fs::read_dir(&staged).unwrap().next().is_none());
    assert_eq!(std::fs::read(&old).unwrap(), b"keep");
    std::fs::remove_dir_all(root).unwrap();
}

/// A save held for a moment by a scanner or an indexer (errors 5, 32, 33) is tried again, a
/// bounded number of times; any other error, and a file held for good, end the save.
#[cfg(test)]
#[test]
fn a_save_held_for_a_moment_is_tried_again_a_bounded_number_of_times() {
    use std::io::Error;
    use std::time::Duration;
    for code in [5, 32, 33] {
        let (mut tries, mut waited) = (0, Duration::ZERO);
        let got = retried(
            || {
                tries += 1;
                if tries <= 3 { Err(Error::from_raw_os_error(code)) } else { Ok(tries) }
            },
            |d| waited += d,
            |_, _| {},
        );
        assert_eq!(got.unwrap(), 4, "error {code}");
        assert_eq!(waited, Duration::from_millis(3 * SAVE_RETRY_MS));
    }
    // Held for good: the first try and 8 more, 2.32 s of waiting at most.
    let (mut tries, mut waited) = (0, Duration::ZERO);
    let got: std::io::Result<()> = retried(
        || {
            tries += 1;
            Err(Error::from_raw_os_error(32))
        },
        |d| waited += d,
        |_, _| {},
    );
    assert_eq!(got.unwrap_err().raw_os_error(), Some(32));
    assert_eq!(tries, 1 + SAVE_RETRIES);
    assert!(waited <= Duration::from_millis(2500), "{waited:?}");
    // Another error: once.
    let mut tries = 0;
    let got: std::io::Result<()> = retried(
        || {
            tries += 1;
            Err(Error::from_raw_os_error(112))
        },
        |_| panic!("no wait"),
        |_, _| {},
    );
    assert_eq!(got.unwrap_err().raw_os_error(), Some(112));
    assert_eq!(tries, 1);
}

/// The containers under a provider's root, by exact name; containers in
/// the old one-file-per-blob layout are converted first.
fn containers(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        let file = entry.file_name().to_string_lossy().into_owned();
        if !path.is_dir() {
            continue;
        }
        if file.ends_with(".gone") {
            let _ = std::fs::remove_dir_all(&path);
        } else if file.contains('~') {
            if let Ok(Some(v)) = current(&path) {
                out.push((v.name, path));
            }
        } else if let Some(name) = decode(&file)
            && let Some(dir) = migrate(root, &name, &path)
        {
            out.push((name, dir));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Moves a container of the old layout (blob files named by encoded name,
/// a `.display` file) into a committed version, then removes it.
fn migrate(root: &Path, name: &str, old: &Path) -> Option<PathBuf> {
    let dir = container_dir(root, name);
    let done = current_named(&dir, name).ok()?.is_some(); // a crash after the commit
    if !done {
        // Keep the source intact until every blob can be read and the new version commits.
        let refused = |path: &Path, error: std::io::Error| -> Option<PathBuf> {
            tracing::warn!(container = name, file = %path.display(), %error,
                "game save: postponed migration to the versioned layout");
            None
        };
        let display_path = old.join(".display");
        let display = match std::fs::read_to_string(&display_path) {
            Ok(display) => display,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return refused(&display_path, error),
        };
        let files = match std::fs::read_dir(old) {
            Ok(files) => files,
            Err(error) => return refused(old, error),
        };
        let mut blobs = Vec::new();
        for file in files {
            let file = match file {
                Ok(file) => file,
                Err(error) => return refused(old, error),
            };
            let Some(blob) = file.file_name().to_str().and_then(decode) else { continue };
            let path = file.path();
            match file.file_type() {
                Ok(kind) if kind.is_dir() => continue,
                Ok(_) => {}
                Err(error) => return refused(&path, error),
            }
            match std::fs::read(&path) {
                Ok(data) => blobs.push((blob, data)),
                Err(error) => return refused(&path, error),
            }
        }
        blobs.sort();
        let sources: Vec<_> = blobs
            .iter()
            .map(|(n, d)| (n.as_str(), Source::Data(d)))
            .collect();
        commit_retried(&dir, 1, name, &display, &sources, None).ok()?;
    }
    std::fs::remove_dir_all(old).ok()?;
    tracing::debug!(container = name, "game save: moved to the versioned layout");
    Some(dir)
}

fn used_bytes(root: &Path) -> u64 {
    containers(root)
        .iter()
        .filter_map(|(name, dir)| current_named(dir, name).ok().flatten())
        .map(|v| v.sizes().iter().map(|(_, size)| size).sum::<u64>())
        .sum()
}

struct Provider {
    root: PathBuf,
}
struct Container {
    name: String,
    dir: PathBuf,
}
#[derive(Clone)]
struct Update {
    name: String,
    dir: PathBuf,
    display: Option<String>,
    /// Blob writes (`Some`) and deletions (`None`), in order.
    changes: Vec<(String, Option<Arc<[u8]>>)>,
}

/// A handle we gave out.
fn get<'a, T>(handle: *const T) -> Option<&'a T> {
    // SAFETY: handles are boxes we created and the title has not closed.
    unsafe { handle.as_ref() }
}
fn give<T>(value: T) -> *mut T {
    Box::into_raw(Box::new(value))
}
fn take<T>(handle: *mut T) {
    if !handle.is_null() {
        // SAFETY: as in `get`; closing ends the handle.
        drop(unsafe { Box::from_raw(handle) });
    }
}

impl Provider {
    /// The provider for the only user and `config` (the service
    /// configuration id), under `saves`. An empty id names no
    /// configuration, like none: as a folder name it would be the user's
    /// folder itself, where the other configurations' folders are.
    fn open(saves: &Path, config: Option<&str>) -> Result<Provider, HRESULT> {
        let config = config.filter(|c| !c.is_empty()).unwrap_or("default");
        let root = saves
            .join(format!("{:016X}", xuser::XUID))
            .join(file_name(config));
        std::fs::create_dir_all(&root).map_err(|e| io_error(&root, &e))?;
        let _saves = saves_lock();
        containers(&root); // converts old containers now
        Ok(Provider { root })
    }

    fn remaining(&self) -> u64 {
        let _saves = saves_lock();
        remaining(&self.root)
    }

    fn container(&self, name: &str) -> Container {
        Container {
            name: name.to_owned(),
            dir: container_dir(&self.root, name),
        }
    }
}

/// Quota left under a provider's root, or less if the host disk is fuller.
fn remaining(root: &Path) -> u64 {
    QUOTA
        .saturating_sub(used_bytes(root))
        .min(storage::disk_free(root).unwrap_or(0))
}

/// Why an update writing `written` bytes, `replaced` of them over blobs it
/// replaces, does not fit: past the per-user quota (`used` bytes kept), or
/// past the host disk's `free` bytes, which is not the user's quota (the
/// new version is written before the old one goes, so nothing it replaces
/// counts there).
fn no_room(written: u64, replaced: u64, used: u64, free: u64) -> Option<HRESULT> {
    if written > QUOTA.saturating_sub(used) + replaced {
        Some(QUOTA_EXCEEDED)
    } else if written > free {
        Some(OUT_OF_LOCAL_STORAGE)
    } else {
        None
    }
}

fn io_error(dir: &Path, e: &std::io::Error) -> HRESULT {
    tracing::warn!(dir = %dir.display(), %e, "game save: failed");
    if e.kind() == std::io::ErrorKind::StorageFull {
        OUT_OF_LOCAL_STORAGE
    } else {
        NO_ACCESS
    }
}

impl Update {
    fn story_write(&self) -> bool {
        story_slot(&self.name)
            && self.changes.iter().any(|(name, data)| name == STORY_DATA && data.is_some())
    }

    /// Applies the update as one new version of the container.
    fn submit(&self, submitted_appearance: Option<String>) -> HRESULT {
        let _saves = saves_lock();
        let current = match current(&self.dir) {
            Ok(v) => v,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return io_error(&self.dir, &e),
        };
        if current.as_ref().is_some_and(|v| v.name != self.name) {
            // Another container's name hashes alike: never mix the two.
            return NO_ACCESS;
        }
        // The blobs after the update: name → new data or the kept file.
        let mut blobs: Vec<(&str, Source<'_>)> = current
            .iter()
            .flat_map(|v| {
                let kept = v.blobs.iter().enumerate();
                kept.map(|(i, n)| (n.as_str(), Source::Kept(v.blob(i))))
            })
            .collect();
        for (name, data) in &self.changes {
            blobs.retain(|(n, _)| n != name);
            if let Some(data) = data {
                blobs.push((name, Source::Data(data)));
            }
        }
        blobs.sort_by(|a, b| a.0.cmp(b.0));
        let appearance = if story_slot(&self.name) && blobs.iter().any(|(name, _)| *name == STORY_DATA) {
            if self.story_write() {
                submitted_appearance
            } else {
                current.as_ref().and_then(|v| save_appearance::Appearance::in_revision(&v.dir).encode())
            }
        } else {
            None
        };
        let written: usize = blobs
            .iter()
            .map(|(_, s)| match s {
                Source::Data(d) => d.len(),
                Source::Kept(_) => 0,
            })
            .sum();
        if written > MAX_UPDATE {
            return UPDATE_TOO_BIG;
        }
        let replaced: u64 = current.as_ref().map_or(0, |v| {
            let sizes = v.sizes();
            let changed = sizes.iter().filter(|(n, _)| self.changes.iter().any(|(c, _)| c == n));
            changed.map(|(_, size)| size).sum()
        });
        let root = self.dir.parent().unwrap_or(&self.dir);
        let free = storage::disk_free(root).unwrap_or(0).saturating_sub(appearance.as_ref().map_or(0, |a| a.len() as u64));
        if let Some(hr) = no_room(written as u64, replaced, used_bytes(root), free) {
            return hr;
        }
        let display = self.display.as_deref();
        let display = display.or(current.as_ref().map(|v| v.display.as_str()));
        let Some(number) = current.as_ref().map_or(Some(1), |v| v.highest.checked_add(1)) else { return NO_ACCESS };
        if let Err(e) = commit_retried(&self.dir, number, &self.name, display.unwrap_or(""), &blobs, appearance.as_deref()) {
            return io_error(&self.dir, &e);
        }
        if appearance.is_some() && self.changes.iter().any(|(name, _)| name == STORY_DATA) {
            tracing::info!(slot = %self.name, number, "LX: wardrobe saved with story slot");
        }
        // The old version is garbage now; a crash here leaves it for later.
        if let Some(old) = &current {
            let _ = std::fs::remove_dir_all(&old.dir);
            step();
        }
        S_OK
    }
}

#[cfg(test)]
#[test]
fn a_bad_newer_version_does_not_displace_the_last_complete_save() {
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("larp-recover-{}-{unique}", std::process::id()));
    let dir = container_dir(&root, "test");
    commit(&dir, 1, "test", "", &[("checkpoint", Source::Data(b"last good"))], None).unwrap();
    std::fs::create_dir(dir.join("v2")).unwrap();
    std::fs::write(dir.join("v2/manifest"), b"torn").unwrap();
    std::fs::create_dir(dir.join("v3")).unwrap();
    std::fs::write(dir.join("v3/manifest"), manifest("test", "", &["missing"])).unwrap();
    commit(&dir, 4, "another slot", "", &[("checkpoint", Source::Data(b"wrong slot"))], None).unwrap();
    std::fs::create_dir(dir.join("v09")).unwrap();
    let c = Container { dir: dir.clone(), name: "test".into() };
    assert_eq!(read(&c, None).unwrap()[0].1, b"last good");
    let update = Update { dir: dir.clone(), name: "test".into(), display: None,
        changes: vec![("checkpoint".into(), Some(Arc::from(&b"next"[..])))] };
    assert_eq!(update.submit(None), S_OK);
    assert!(dir.join("v5/manifest").is_file());
    assert_eq!(read(&c, None).unwrap()[0].1, b"next");
    assert!(dir.join("v09").is_dir());
    std::fs::remove_dir_all(root).unwrap();
}

/// A newer version whose manifest lost its tail (#5210) does not displace
/// the last complete save. Cut at a string boundary, the manifest still
/// parses, with fewer blob names (or none) whose files the version holds,
/// and before the count it was read as the whole save, pruning the older one.
#[cfg(test)]
#[test]
fn a_newer_version_with_a_torn_manifest_does_not_displace_the_last_complete_save() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("larp-torn-{}-{unique}", std::process::id()));
    let full = manifest("slot", "Slot", &["a", "b", "c"]);
    let mut displaced = Vec::new();
    for cut in 0..full.len() {
        let root = base.join(cut.to_string());
        let dir = container_dir(&root, "slot");
        let old = [
            ("a", Source::Data(b"old a")),
            ("b", Source::Data(b"old b")),
            ("c", Source::Data(b"old c")),
        ];
        commit(&dir, 1, "slot", "Slot", &old, None).unwrap();
        let new = [
            ("a", Source::Data(b"new a")),
            ("b", Source::Data(b"new b")),
            ("c", Source::Data(b"new c")),
        ];
        commit(&dir, 2, "slot", "Slot", &new, None).unwrap();
        std::fs::write(dir.join("v2").join(MANIFEST), &full[..cut]).unwrap();
        let c = Container {
            dir: dir.clone(),
            name: "slot".into(),
        };
        let read = read(&c, None);
        if !dir.join("v1").is_dir()
            || read
                .as_ref()
                .map_or(true, |b| b.len() != 3 || b[0].1 != b"old a")
        {
            displaced.push(cut);
        }
    }
    let _ = std::fs::remove_dir_all(&base);
    assert_eq!(
        displaced,
        [0_usize; 0],
        "cuts of {} bytes that displaced v1",
        full.len()
    );
}

/// The count sits beside the manifest, which keeps its bytes, so a build
/// without the count still reads the saves this one writes. A version from
/// before the count (no `blobs` file) and an empty save still load; a count
/// that does not match, or was itself cut short, is skipped.
#[cfg(test)]
#[test]
fn the_blob_count_keeps_old_and_empty_saves_readable() {
    assert_eq!(
        manifest("s", "", &["ab"]),
        b"\x01\0\0\0s\0\0\0\0\x02\0\0\0ab"
    );
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("larp-count-{}-{unique}", std::process::id()));
    let names = |dir: &Path, name: &str| {
        let c = Container {
            dir: dir.to_owned(),
            name: name.into(),
        };
        read(&c, None)
            .unwrap()
            .into_iter()
            .map(|(n, d)| (n, String::from_utf8(d).unwrap()))
            .collect::<Vec<_>>()
    };

    // Written before the count.
    let dir = container_dir(&root, "old");
    commit(&dir, 1, "old", "", &[("a", Source::Data(b"kept"))], None).unwrap();
    assert_eq!(
        std::fs::read(dir.join("v1").join(BLOB_COUNT)).unwrap(),
        1_u32.to_le_bytes()
    );
    std::fs::remove_file(dir.join("v1").join(BLOB_COUNT)).unwrap();
    assert_eq!(names(&dir, "old"), [("a".to_owned(), "kept".to_owned())]);

    // An empty save is a whole one.
    let dir = container_dir(&root, "empty");
    commit(&dir, 1, "empty", "", &[("a", Source::Data(b"first"))], None).unwrap();
    commit(&dir, 2, "empty", "", &[], None).unwrap();
    assert!(names(&dir, "empty").is_empty());
    assert!(!dir.join("v1").exists());

    // A count that does not match the manifest, or is cut short.
    for count in [&2_u32.to_le_bytes()[..], &[1, 0][..], &[][..]] {
        let dir = container_dir(&root.join(count.len().to_string()), "bad");
        commit(&dir, 1, "bad", "", &[("a", Source::Data(b"good"))], None).unwrap();
        commit(&dir, 2, "bad", "", &[("a", Source::Data(b"newer"))], None).unwrap();
        std::fs::write(dir.join("v2").join(BLOB_COUNT), count).unwrap();
        assert_eq!(
            names(&dir, "bad"),
            [("a".to_owned(), "good".to_owned())],
            "count {count:?}"
        );
        assert!(dir.join("v1").is_dir());
    }
    std::fs::remove_dir_all(root).unwrap();
}

/// A blob of the old layout that cannot be read now (another program
/// holds it open) stops the move: the old folder stays as it is, and the
/// move is made whole at a later open. Before, the blob was left out of the
/// new version, and the next open deleted the old folder with it.
#[cfg(all(test, windows))]
#[test]
fn a_blob_that_cannot_be_read_is_not_lost_when_the_old_layout_is_moved() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("larp-migrate-{}-{unique}", std::process::id()));
    let old = root.join(file_name("slot"));
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join(file_name("a")), b"first").unwrap();
    std::fs::write(old.join(file_name("b")), b"second").unwrap();
    std::fs::write(old.join(".display"), b"Slot").unwrap();
    {
        // Open with no sharing, as a scanner or a backup tool may hold it.
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(old.join(file_name("b")));
        let _held = held.unwrap();
        let _ = migrate(&root, "slot", &old);
    }
    let found = containers(&root);
    let c = Container { dir: container_dir(&root, "slot"), name: "slot".into() };
    let blobs = read(&c, None);
    let _ = std::fs::remove_dir_all(&root);
    let blobs = blobs.expect("the container is there");
    let names: Vec<&str> = blobs.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["a", "b"]);
    assert_eq!(blobs[1].1, b"second");
    assert_eq!(found.len(), 1, "{found:?}");
}

/// If a crash happens after `migrate` commits `v1` to the new folder and before
/// it removes the old one, `containers` sees both folders on the next scan and
/// must still report the container once (not double-count it in `used_bytes` or
/// emit duplicate entries during enumeration).
#[cfg(test)]
#[test]
fn a_migration_interrupted_after_commit_lists_and_counts_the_save_once() {
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("larp-mig-dedup-{}-{unique}", std::process::id()));
    let old = root.join(file_name("slot"));
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join(file_name("a")), b"data").unwrap();
    let dir = container_dir(&root, "slot");
    commit(&dir, 1, "slot", "", &[("a", Source::Data(b"data"))], None).unwrap();

    assert_eq!(containers(&root), [("slot".to_owned(), dir)]);
    assert!(!old.exists());

    // Re-create the crash-after-commit state to verify `used_bytes` does not double-count.
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join(file_name("a")), b"data").unwrap();
    assert_eq!(used_bytes(&root), 4);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(all(test, windows))]
#[test]
fn a_locked_legacy_blob_can_be_recovered_on_the_next_migration_attempt() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("larp-mig-locked-{}-{unique}", std::process::id()));
    let old = root.join(file_name("slot"));
    let dir = container_dir(&root, "slot");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join(file_name("a")), b"first").unwrap();
    let locked = old.join(file_name("b"));
    std::fs::write(&locked, b"second").unwrap();

    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&locked).unwrap();
    assert_eq!(migrate(&root, "slot", &old), None);
    assert!(old.exists());
    assert!(!dir.exists());
    drop(held);

    assert_eq!(containers(&root), [("slot".to_owned(), dir.clone())]);
    let container = Container { dir, name: "slot".to_owned() };
    assert_eq!(
        read(&container, None).unwrap(),
        [("a".to_owned(), b"first".to_vec()), ("b".to_owned(), b"second".to_vec())]
    );
    assert!(!old.exists());
    std::fs::remove_dir_all(root).unwrap();
}

/// Deletes a container: renamed away (one step), then removed.
fn delete(root: &Path, name: &str) -> HRESULT {
    let _saves = saves_lock();
    let dir = container_dir(root, name);
    match current_named(&dir, name) {
        Ok(Some(_)) => {}
        Ok(None) => return S_OK,
        Err(e) => return io_error(&dir, &e),
    }
    let gone = dir.with_extension("gone");
    let _ = std::fs::remove_dir_all(&gone);
    step();
    if let Err(e) = std::fs::rename(&dir, &gone) {
        return io_error(&dir, &e);
    }
    step();
    let _ = std::fs::remove_dir_all(&gone);
    S_OK
}

/// Reads the named blobs (all of them for `None`) of a container.
type Blobs = Vec<(String, Vec<u8>)>;

fn read_container(c: &Container, names: Option<Vec<String>>) -> Result<(Blobs, Option<save_appearance::Appearance>), HRESULT> {
    let _saves = saves_lock();
    let version = current_named(&c.dir, &c.name)
        .map_err(|e| io_error(&c.dir, &e))?
        .ok_or(BLOB_NOT_FOUND)?;
    let blobs = names.unwrap_or_else(|| version.blobs.clone())
        .into_iter()
        .map(|name| {
            let i = version.blobs.iter().position(|b| *b == name).ok_or(BLOB_NOT_FOUND)?;
            let data = read_blob(&c.dir, &version.blob(i), &name)?;
            Ok((name, data))
        })
        .collect::<Result<Blobs, HRESULT>>()?;
    let appearance = (story_slot(&c.name) && blobs.iter().any(|(name, bytes)| name == STORY_DATA && !bytes.is_empty()))
        .then(|| save_appearance::Appearance::in_revision(&version.dir));
    Ok((blobs, appearance))
}

#[cfg(test)]
fn read(c: &Container, names: Option<Vec<String>>) -> Result<Blobs, HRESULT> {
    read_container(c, names).map(|(blobs, _)| blobs)
}

#[cfg(test)]
#[test]
fn appearance_is_part_of_the_slot_revision_and_header_reads_leave_it_alone() {
    let root = std::env::temp_dir().join(format!("lx-story-appearance-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let slot = Container { dir: container_dir(&root, "SARC0002"), name: "SARC0002".to_owned() };
    let other = Container { dir: container_dir(&root, "SARC0000"), name: "SARC0000".to_owned() };
    let blobs = [(STORY_DATA, Source::Data(b"gameplay")), ("Save Game Header", Source::Data(b"header"))];
    let record = "LX-APPEARANCE-1\n01234567|89ABCDEF\n\n";
    commit(&slot.dir, 1, &slot.name, "", &blobs, Some(record)).unwrap();
    commit(&other.dir, 1, &other.name, "", &blobs, None).unwrap();
    let (header, preview) = read_container(&slot, Some(vec!["Save Game Header".to_owned()])).unwrap();
    assert_eq!(header[0].1, b"header");
    assert!(preview.is_none());
    let (data, loaded) = read_container(&slot, None).unwrap();
    assert_eq!(data.len(), 2);
    assert_eq!(data[0].1, b"gameplay");
    assert_eq!(loaded.unwrap().encode().as_deref(), Some(record));
    let (_, legacy) = read_container(&other, None).unwrap();
    assert!(legacy.unwrap().encode().is_none());
    std::fs::write(slot.dir.join("v1").join(save_appearance::FILE), b"invalid").unwrap();
    let (data, damaged) = read_container(&slot, None).unwrap();
    assert_eq!(data[0].1, b"gameplay");
    assert!(damaged.unwrap().encode().is_none());
    std::fs::remove_dir_all(root).unwrap();
}

/// Reads one blob file. The API's size field is a `u32`, so a blob past
/// `u32::MAX` is refused from its metadata, before anything is allocated.
/// A file that does not read as long as its metadata said (changed from
/// outside meanwhile) is refused too ([`read_sized`]).
fn read_blob(dir: &Path, file: &Path, name: &str) -> Result<Vec<u8>, HRESULT> {
    let mut file = std::fs::File::open(file).map_err(|e| io_error(dir, &e))?;
    let len = file.metadata().map_err(|e| io_error(dir, &e))?.len();
    if reportable_size(len).is_none() {
        tracing::warn!(
            dir = %dir.display(),
            blob = name,
            len,
            "game save: blob too large to read"
        );
        return Err(NO_ACCESS);
    }
    match read_sized(&mut file, len).map_err(|e| io_error(dir, &e))? {
        Some(data) => Ok(data),
        None => {
            tracing::warn!(dir = %dir.display(), blob = name, len, "game save: blob changed size while read");
            Err(NO_ACCESS)
        }
    }
}

/// The `len` bytes `from` is to hold, and no more: `None` if it ends before them or goes on
/// past them. Never reads more than one byte past `len`; a want of memory is an error, not
/// an abort.
fn read_sized(from: impl std::io::Read, len: u64) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read as _;
    let mut data = Vec::new();
    data.try_reserve_exact(len as usize + 1).map_err(|_| std::io::Error::from(std::io::ErrorKind::OutOfMemory))?;
    from.take(len.saturating_add(1)).read_to_end(&mut data)?;
    Ok((data.len() as u64 == len).then_some(data))
}

#[cfg(test)]
#[test]
fn a_blob_is_read_only_at_the_size_seen() {
    assert_eq!(read_sized(&b"abc"[..], 3).unwrap(), Some(b"abc".to_vec()));
    assert_eq!(read_sized(&b"abcd"[..], 3).unwrap(), None);
    assert_eq!(read_sized(&b"ab"[..], 3).unwrap(), None);
    assert_eq!(read_sized(&b""[..], 0).unwrap(), Some(Vec::new()));
}

/// One blob as the public API lays it out: name, size, data.
const BLOB: usize = 24;

/// Blobs laid out as the title reads them: the blob array, then each name
/// (NUL-terminated) and its data, with pointers `base` plus offset.
/// The size field is checked, never cast: a blob past `u32::MAX` is an
/// error (`read` already refuses those, so this is the final invariant).
fn layout(blobs: &[(String, Vec<u8>)], base: usize) -> Result<Vec<u8>, HRESULT> {
    let headers = blobs.len().checked_mul(BLOB).ok_or(NO_ACCESS)?;
    let total = blobs
        .iter()
        .try_fold(headers, |len, (name, data)| len.checked_add(name.len() + 1)?.checked_add(data.len()))
        .ok_or(NO_ACCESS)?;
    let mut out = Vec::new();
    out.try_reserve_exact(total).map_err(|_| NO_ACCESS)?;
    out.resize(headers, 0);
    for (i, (name, data)) in blobs.iter().enumerate() {
        let name_at = base + out.len();
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        let data_at = base + out.len();
        out.extend_from_slice(data);
        let size = reportable_size(data.len() as u64).ok_or(NO_ACCESS)?;
        let entry = &mut out[i * BLOB..(i + 1) * BLOB];
        entry[..8].copy_from_slice(&name_at.to_le_bytes());
        entry[8..12].copy_from_slice(&size.to_le_bytes());
        entry[16..].copy_from_slice(&data_at.to_le_bytes());
    }
    Ok(out)
}

/// The names a title passes (`count` strings, or all blobs if null).
fn names(names: *const *const c_char, count: u32) -> Option<Vec<String>> {
    if names.is_null() {
        return None;
    }
    // SAFETY: the title passes `count` strings.
    let names = unsafe { std::slice::from_raw_parts(names, count as usize) };
    Some(names.iter().map(|&n| text(n).unwrap_or_default()).collect())
}

type This = *const Object;
type ContainerCallback = extern "system" fn(*const ContainerInfo, *mut c_void) -> bool;
type BlobCallback = extern "system" fn(*const BlobInfo, *mut c_void) -> bool;

#[repr(C)]
pub struct ContainerInfo {
    pub name: *const c_char,
    pub display_name: *const c_char,
    pub blob_count: u32,
    pub total_size: u64,
    pub last_modified: i64,
    pub needs_sync: bool,
}

#[repr(C)]
pub struct BlobInfo {
    pub name: *const c_char,
    pub size: u32,
}

/// Calls `callback` with the information of each container that passes
/// `keep` until it returns false; never under our lock (it may call us).
fn report(root: &Path, keep: impl Fn(&str) -> bool, context: *mut c_void, callback: ContainerCallback) {
    let infos: Vec<(CString, CString, u32, u64, i64)> = {
        let _saves = saves_lock();
        containers(root)
            .into_iter()
            .filter(|(name, _)| keep(name))
            .filter_map(|(name, dir)| current_named(&dir, &name).ok().flatten())
            .map(|v| {
                let modified = std::fs::metadata(v.dir.join(MANIFEST))
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs() as i64);
                let size = v.sizes().iter().map(|(_, s)| s).sum();
                let count = v.blobs.len() as u32;
                (cstring(&v.name), cstring(&v.display), count, size, modified)
            })
            .collect()
    };
    for (name, display, blob_count, total_size, last_modified) in &infos {
        let info = ContainerInfo {
            name: name.as_ptr(),
            display_name: display.as_ptr(),
            blob_count: *blob_count,
            total_size: *total_size,
            last_modified: *last_modified,
            needs_sync: false,
        };
        if !callback(&info, context) {
            break;
        }
    }
}

fn cstring(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

static INIT: u8 = 0;
static QUOTA_CALL: u8 = 0;
static DELETE: u8 = 0;
static READ: u8 = 0;
static SUBMIT: u8 = 0;

extern "system" fn initialize_async(
    _: This,
    _user: *const c_void,
    config: *const c_char,
    _sync_on_demand: bool,
    block: *mut AsyncBlock,
) -> HRESULT {
    let saves = runtime::title().saves();
    let result = if saves.parent().is_none_or(|p| p.as_os_str().is_empty()) {
        Err(NO_ACCESS)
    } else {
        Provider::open(&saves, text(config).as_deref()).map(|p| xasync::bytes(give(p)))
    };
    xasync::finished_with(block, (&raw const INIT).cast(), result)
}
extern "system" fn initialize_result(
    _: This,
    block: *mut AsyncBlock,
    out: *mut *mut Provider,
) -> HRESULT {
    xasync::result(block, (&raw const INIT).cast(), out)
}
extern "system" fn close_provider(_: This, provider: *mut Provider) {
    take(provider);
}

extern "system" fn quota_async(
    _: This,
    provider: *const Provider,
    block: *mut AsyncBlock,
) -> HRESULT {
    let identity = (&raw const QUOTA_CALL).cast();
    let Some(provider) = get(provider) else {
        return xasync::finished(block, identity, E_INVALIDARG);
    };
    let provider = Provider { root: provider.root.clone() };
    storage_async(block, identity, move || Ok(xasync::bytes(provider.remaining() as i64)))
}
extern "system" fn quota_result(_: This, block: *mut AsyncBlock, out: *mut i64) -> HRESULT {
    xasync::result(block, (&raw const QUOTA_CALL).cast(), out)
}

extern "system" fn delete_async(
    _: This,
    provider: *const Provider,
    name: *const c_char,
    block: *mut AsyncBlock,
) -> HRESULT {
    let identity = (&raw const DELETE).cast();
    let (Some(provider), Some(name)) = (get(provider), text(name)) else {
        return xasync::finished(block, identity, E_INVALIDARG);
    };
    if !valid_container(&name) {
        return xasync::finished(block, identity, INVALID_CONTAINER_NAME);
    }
    let root = provider.root.clone();
    storage_async(block, identity, move || status_result(delete(&root, &name)))
}
extern "system" fn delete_result(_: This, block: *mut AsyncBlock) -> HRESULT {
    let none = std::ptr::null_mut();
    xasync::XAsyncGetResult(block, (&raw const DELETE).cast(), 0, none, none.cast())
}

/// Reports the container if it exists; a missing one is no error, the
/// callback just does not run.
extern "system" fn container_info(
    _: This,
    provider: *const Provider,
    name: *const c_char,
    context: *mut c_void,
    callback: Option<ContainerCallback>,
) -> HRESULT {
    let (Some(p), Some(name), Some(callback)) = (get(provider), text(name), callback) else {
        return E_INVALIDARG;
    };
    if !valid_container(&name) {
        return INVALID_CONTAINER_NAME;
    }
    report(&p.root, |n| n == name, context, callback);
    S_OK
}

extern "system" fn enumerate_containers(
    _: This,
    provider: *const Provider,
    context: *mut c_void,
    callback: Option<ContainerCallback>,
) -> HRESULT {
    let (Some(p), Some(callback)) = (get(provider), callback) else {
        return E_INVALIDARG;
    };
    report(&p.root, |_| true, context, callback);
    S_OK
}

/// The container exists once an update to it is submitted.
extern "system" fn create_container(
    _: This,
    provider: *const Provider,
    name: *const c_char,
    out: *mut *mut Container,
) -> HRESULT {
    let (Some(p), Some(name)) = (get(provider), text(name)) else {
        return E_INVALIDARG;
    };
    if !valid_container(&name) {
        return INVALID_CONTAINER_NAME;
    }
    put(out, give(p.container(&name)))
}
extern "system" fn close_container(_: This, container: *mut Container) {
    take(container);
}

/// The size `enumerate_blobs` may report: the API's field is a `u32`, so a
/// larger blob has no honest size and is left out rather than wrapped.
fn reportable_size(size: u64) -> Option<u32> {
    u32::try_from(size).ok()
}

extern "system" fn enumerate_blobs(
    _: This,
    container: *const Container,
    prefix: *const c_char,
    context: *mut c_void,
    callback: Option<BlobCallback>,
) -> HRESULT {
    let (Some(c), Some(callback)) = (get(container), callback) else {
        return E_INVALIDARG;
    };
    let prefix = text(prefix).unwrap_or_default();
    let blobs = {
        let _saves = saves_lock();
        let version = current_named(&c.dir, &c.name).ok().flatten();
        version.map(|v| v.sizes()).unwrap_or_default()
    };
    for (name, size) in blobs.into_iter().filter(|(n, _)| n.starts_with(&prefix)) {
        let Some(size) = reportable_size(size) else {
            tracing::warn!(
                container = &c.name,
                blob = &name,
                size,
                "game save: blob too large to report, skipped"
            );
            continue;
        };
        let name = cstring(&name);
        let info = BlobInfo {
            name: name.as_ptr(),
            size,
        };
        if !callback(&info, context) {
            break;
        }
    }
    S_OK
}

extern "system" fn read_blobs(
    _: This,
    container: *const Container,
    blob_names: *const *const c_char,
    count: *mut u32,
    size: usize,
    out: *mut u8,
) -> HRESULT {
    let Some(c) = get(container) else {
        return E_INVALIDARG;
    };
    // SAFETY: the title passes its count.
    let wanted = unsafe { count.as_ref() }.copied().unwrap_or(0);
    let (blobs, appearance) = match read_container(c, names(blob_names, wanted)) {
        Ok(blobs) => blobs,
        Err(hr) => return hr,
    };
    let bytes = match layout(&blobs, out as usize) {
        Ok(bytes) => bytes,
        Err(hr) => return hr,
    };
    if out.is_null() || size < bytes.len() {
        return BUFFER_TOO_SMALL;
    }
    // SAFETY: the buffer holds `size` bytes, checked above.
    unsafe { out.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
    let hr = put(count, blobs.len() as u32);
    if hr >= 0 && let Some(appearance) = appearance {
        save_appearance::loaded(&c.name, appearance);
    }
    hr
}

/// Read at once; the result holds the layout with pointers relative to the
/// title's buffer, fixed up when the title takes it.
extern "system" fn read_async(
    _: This,
    container: *const Container,
    blob_names: *const *const c_char,
    count: u32,
    block: *mut AsyncBlock,
) -> HRESULT {
    let mut loaded = None;
    let result = get(container).ok_or(E_INVALIDARG).and_then(|c| {
        let (blobs, appearance) = read_container(c, names(blob_names, count))?;
        let bytes = layout(&blobs, 0)?;
        loaded = appearance.map(|appearance| (c.name.clone(), appearance));
        Ok(bytes)
    });
    xasync::finished_with_result_hook(block, (&raw const READ).cast(), result, move || {
        if let Some((slot, appearance)) = &loaded {
            save_appearance::loaded(slot, appearance.clone());
        }
    })
}
extern "system" fn read_result(
    _: This,
    block: *mut AsyncBlock,
    size: usize,
    out: *mut u8,
    count: *mut u32,
) -> HRESULT {
    let mut used = 0;
    let hr = xasync::XAsyncGetResult(block, (&raw const READ).cast(), size, out.cast(), &mut used);
    // The documented error for a small buffer; the result stays for a
    // retry with a larger one.
    if hr == xasync::E_NOT_SUFFICIENT_BUFFER {
        return BUFFER_TOO_SMALL;
    }
    if hr < 0 {
        return hr;
    }
    // The first name follows the blob array, so its offset gives the count.
    let blobs = if used == 0 {
        0
    } else {
        // SAFETY: the result holds at least one blob entry.
        unsafe { out.cast::<usize>().read_unaligned() / BLOB }
    };
    for i in 0..blobs {
        for field in [0, 16] {
            // SAFETY: within the blob array just written.
            unsafe {
                let p = out.add(i * BLOB + field).cast::<usize>();
                p.write_unaligned(p.read_unaligned() + out as usize);
            }
        }
    }
    put(count, blobs as u32)
}

extern "system" fn create_update(
    _: This,
    container: *const Container,
    display: *const c_char,
    out: *mut *mut Update,
) -> HRESULT {
    let Some(c) = get(container) else {
        return E_INVALIDARG;
    };
    put(
        out,
        give(Update {
            name: c.name.clone(),
            dir: c.dir.clone(),
            display: text(display),
            changes: Vec::new(),
        }),
    )
}
extern "system" fn close_update(_: This, update: *mut Update) {
    take(update);
}

extern "system" fn write_blob(
    _: This,
    update: *mut Update,
    name: *const c_char,
    data: *const u8,
    size: usize,
) -> HRESULT {
    // SAFETY: a handle we gave out; the title does not use it concurrently.
    let (Some(update), Some(name)) = (unsafe { update.as_mut() }, text(name)) else {
        return E_INVALIDARG;
    };
    if name.is_empty() || (data.is_null() && size > 0) {
        return E_INVALIDARG;
    }
    if size > MAX_UPDATE {
        return UPDATE_TOO_BIG;
    }
    let data = if size == 0 {
        Arc::from(&[][..])
    } else {
        // SAFETY: the title passes `size` bytes. Own one shared copy for
        // both the update handle and any in-flight submission.
        Arc::from(unsafe { std::slice::from_raw_parts(data, size) })
    };
    update.changes.push((name, Some(data)));
    S_OK
}

extern "system" fn delete_blob(_: This, update: *mut Update, name: *const c_char) -> HRESULT {
    // SAFETY: as in `write_blob`.
    match (unsafe { update.as_mut() }, text(name)) {
        (Some(update), Some(name)) if !name.is_empty() => {
            update.changes.push((name, None));
            S_OK
        }
        _ => E_INVALIDARG,
    }
}

extern "system" fn submit_async(_: This, update: *const Update, block: *mut AsyncBlock) -> HRESULT {
    let identity = (&raw const SUBMIT).cast();
    let Some(update) = get(update).cloned() else {
        return xasync::finished(block, identity, E_INVALIDARG);
    };
    // Capture on submission, before another load or wardrobe change can
    // alter the outfit that belongs to this revision.
    let story = update.story_write();
    let appearance = story.then(save_appearance::for_save).flatten();
    let submitted = Instant::now();
    storage_async(block, identity, move || {
        let started = Instant::now();
        let hr = update.submit(appearance);
        if story {
            tracing::info!(
                slot = %update.name, queue_ms = started.duration_since(submitted).as_millis(),
                save_ms = started.elapsed().as_millis(), hr, "game save: asynchronous story update finished"
            );
        }
        status_result(hr)
    })
}
extern "system" fn submit_result(_: This, block: *mut AsyncBlock) -> HRESULT {
    let none = std::ptr::null_mut();
    xasync::XAsyncGetResult(block, (&raw const SUBMIT).cast(), 0, none, none.cast())
}


#[cfg(test)]
#[test]
fn pending_story_submissions_own_their_blobs_and_commit_in_order() {
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("larp-story-async-{}-{unique}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let name = "SARC0001";
    let dir = container_dir(&root, name);
    let block = || AsyncBlock {
        queue: std::ptr::null(),
        context: std::ptr::null_mut(),
        callback: None,
        internal: [0; 4],
    };
    let update = |data: &[u8]| Update {
        name: name.into(),
        dir: dir.clone(),
        display: None,
        changes: vec![(STORY_DATA.into(), Some(Arc::from(data)))],
    };
    let first = update(b"first revision");
    let second = update(b"second revision");
    let mut first_block = block();
    let mut second_block = block();

    save_appearance::loaded(name, save_appearance::Appearance::default());
    let (epoch, _) = save_appearance::read_since(0, &mut []);
    let held = SaveTurn::enqueue();
    assert!(save_appearance::update(epoch, 0, b"00000001|00000002"));
    assert_eq!(submit_async(std::ptr::null(), &first, &mut first_block), S_OK);
    assert_eq!(xasync::XAsyncGetStatus(&mut first_block, false), xasync::E_PENDING);
    assert!(save_appearance::update(epoch, 0, b"00000003|00000004"));
    assert_eq!(submit_async(std::ptr::null(), &second, &mut second_block), S_OK);
    assert_eq!(xasync::XAsyncGetStatus(&mut second_block, false), xasync::E_PENDING);
    assert!(save_appearance::update(epoch, 0, b"00000005|00000006"));

    // The title may close its update handles while I/O is still pending.
    drop(first);
    drop(second);
    drop(held);
    assert_eq!(xasync::XAsyncGetStatus(&mut first_block, true), S_OK);
    assert_eq!(xasync::XAsyncGetStatus(&mut second_block, true), S_OK);
    assert_eq!(submit_result(std::ptr::null(), &mut second_block), S_OK);

    let saved = current_named(&dir, name).unwrap().unwrap();
    assert_eq!(saved.highest, 2);
    assert_eq!(std::fs::read(saved.blob(0)).unwrap(), b"second revision");
    assert_eq!(std::fs::read_to_string(saved.dir.join(save_appearance::FILE)).unwrap(),
        "LX-APPEARANCE-1\n00000003|00000004\n\n");
    assert!(drain_submissions(Duration::ZERO));
    save_appearance::loaded(name, save_appearance::Appearance::default());
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(test)]
#[test]
fn a_rejected_save_block_does_not_hold_the_storage_queue() {
    let hr = storage_async(std::ptr::null_mut(), (&raw const SUBMIT).cast(), || {
        panic!("an invalid XAsync block must never start an update")
    });
    assert_eq!(hr, E_INVALIDARG);
    assert!(drain_submissions(Duration::ZERO));
}

static VTABLE: Methods<41> = Methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    missing::<3> as *const (),         // 0x18 initialize (blocking)
    initialize_async as *const (),     // 0x20
    initialize_result as *const (),    // 0x28
    close_provider as *const (),       // 0x30
    missing::<7> as *const (),         // 0x38 remaining quota (blocking)
    quota_async as *const (),          // 0x40
    quota_result as *const (),         // 0x48
    missing::<10> as *const (),        // 0x50 delete (blocking)
    delete_async as *const (),         // 0x58
    delete_result as *const (),        // 0x60
    container_info as *const (),       // 0x68
    enumerate_containers as *const (), // 0x70
    missing::<15> as *const (),        // 0x78 by name prefix
    create_container as *const (),     // 0x80
    close_container as *const (),      // 0x88
    missing::<18> as *const (),        // 0x90 all blob info
    enumerate_blobs as *const (),      // 0x98 by name prefix
    read_blobs as *const (),           // 0xa0
    read_async as *const (),           // 0xa8
    read_result as *const (),          // 0xb0
    create_update as *const (),        // 0xb8
    close_update as *const (),         // 0xc0
    write_blob as *const (),           // 0xc8
    delete_blob as *const (),          // 0xd0
    missing::<27> as *const (),        // 0xd8 submit (blocking)
    submit_async as *const (),         // 0xe0
    submit_result as *const (),        // 0xe8
    missing::<30> as *const (),
    missing::<31> as *const (),
    missing::<32> as *const (),
    missing::<33> as *const (),
    missing::<34> as *const (),
    missing::<35> as *const (),
    missing::<36> as *const (),
    missing::<37> as *const (),
    missing::<38> as *const (),
    missing::<39> as *const (),
    missing::<40> as *const (),
]);

/// A process killed in the middle of a save leaves the old container or
/// the new one, whole. The test runs the save in a child process (this test
/// binary, `crash_child`) that stops for good at the n-th step ([`step`]),
/// for every n until the save finishes, and reads what is left.
/// (Ported from VIctory, GPL-3.0-or-later.)
#[cfg(test)]
mod crash_tests {
    use std::io::BufRead as _;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    static STEPS: AtomicU32 = AtomicU32::new(0);

    /// In a child process of the crash test, stops for good at the step
    /// `XGAMESAVE_TEST_STOP` names and says so.
    pub(super) fn crash_point() {
        let Ok(stop) = std::env::var("XGAMESAVE_TEST_STOP") else {
            return;
        };
        if stop.parse() == Ok(STEPS.fetch_add(1, Ordering::SeqCst) + 1) {
            println!("STOPPED");
            let _ = std::io::stdout().flush();
            loop {
                std::thread::sleep(std::time::Duration::from_secs(60));
            }
        }
    }

    /// A folder of its own under the temp folder.
    fn scratch(name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("larp-save-{name}-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn update(root: &Path, display: &str, changes: &[(&str, Option<&str>)]) -> HRESULT {
        Update {
            name: "Slot".into(),
            dir: container_dir(root, "Slot"),
            display: Some(display.into()),
            changes: changes
                .iter()
                .map(|(n, d)| (n.to_string(), d.map(|d| Arc::from(d.as_bytes()))))
                .collect(),
        }
        .submit(None)
    }

    /// The container `Slot`: display name and blobs.
    fn state(root: &Path) -> Option<(String, Vec<(String, String)>)> {
        let c = Provider { root: root.into() }.container("Slot");
        let display = current_named(&c.dir, "Slot").unwrap()?.display;
        let blobs = read(&c, None).unwrap();
        let text = |(n, d): (String, Vec<u8>)| (n, String::from_utf8(d).unwrap());
        Some((display, blobs.into_iter().map(text).collect()))
    }

    fn old_state() -> Option<(String, Vec<(String, String)>)> {
        Some(("one".into(), vec![
            ("a".into(), "old a".into()), ("b".into(), "old b".into()), ("d".into(), "kept".into()),
        ]))
    }

    /// Run by the crash test in a child process; does nothing otherwise.
    #[test]
    fn crash_child() {
        let (Ok(root), Ok(op)) = (std::env::var("XGAMESAVE_TEST_CHILD"), std::env::var("XGAMESAVE_TEST_OP")) else {
            return;
        };
        let root = PathBuf::from(root);
        let hr = if op == "update" {
            update(&root, "two", &[("a", Some("new a")), ("b", None), ("c", Some("new c"))])
        } else {
            delete(&root, "Slot")
        };
        assert_eq!(hr, S_OK);
        println!("FINISHED");
    }

    /// Kills a process in the middle of an update (and of a deletion) at
    /// every step: what is left is the whole old container or the whole
    /// new one.
    #[test]
    fn a_kill_at_any_step_leaves_old_or_new() {
        let new = Some(("two".into(), vec![
            ("a".into(), "new a".into()), ("c".into(), "new c".into()), ("d".into(), "kept".into()),
        ]));
        for (op, after) in [("update", new), ("delete", None)] {
            let mut seen = (0, 0);
            for stop in 1.. {
                assert!(stop < 100, "{op}: never finished");
                let root = scratch("crash");
                let initial = [("a", Some("old a")), ("b", Some("old b")), ("d", Some("kept"))];
                assert_eq!(update(&root, "one", &initial), S_OK);
                let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "modules::xgamesave::crash_tests::crash_child", "--nocapture"])
                    .args(["--test-threads=1"])
                    .env("XGAMESAVE_TEST_CHILD", &root)
                    .env("XGAMESAVE_TEST_OP", op)
                    .env("XGAMESAVE_TEST_STOP", stop.to_string())
                    .stdout(std::process::Stdio::piped())
                    .spawn()
                    .unwrap();
                let out = std::io::BufReader::new(child.stdout.take().unwrap());
                let mut finished = false;
                for line in out.lines() {
                    let line = line.unwrap();
                    if line.contains("STOPPED") {
                        break;
                    }
                    finished |= line.contains("FINISHED");
                }
                let _ = child.kill();
                child.wait().unwrap();
                let left = state(&root);
                let _ = std::fs::remove_dir_all(&root);
                if left == old_state() {
                    seen.0 += 1;
                } else {
                    assert_eq!(left, after, "{op}, killed at step {stop}");
                    seen.1 += 1;
                }
                if finished {
                    break;
                }
            }
            assert!(seen.0 > 0 && seen.1 > 1, "{op}: {seen:?}");
        }
    }

    /// A kept blob that cannot be hard-linked (NTFS allows 1024 links to a
    /// file) is copied into the new version with its exact bytes.
    #[cfg(windows)]
    #[test]
    fn a_kept_blob_past_the_link_limit_is_copied() {
        let root = scratch("links-root");
        let links = scratch("links");
        assert_eq!(update(&root, "one", &[("a", Some("old a")), ("b", Some("old b"))]), S_OK);
        const NTFS: &str = "the temp folder must be on NTFS, which allows 1024 links to a file";
        let old_b = container_dir(&root, "Slot").join("v1").join("1");
        for i in 0..1023 {
            std::fs::hard_link(&old_b, links.join(i.to_string())).expect(NTFS);
        }
        // Under Wine the temp folder is on a Linux file system, which allows far
        // more links to a file. The blob never runs out of links there, so the
        // copy cannot be reached.
        let Err(full) = std::fs::hard_link(&old_b, links.join("full")) else {
            let _ = std::fs::remove_dir_all(&root);
            let _ = std::fs::remove_dir_all(&links);
            eprintln!("skipped: the temp folder allows more than 1024 links to a file");
            return;
        };
        assert_eq!(full.kind(), std::io::ErrorKind::TooManyLinks, "{NTFS}");

        assert_eq!(update(&root, "two", &[("a", Some("new a"))]), S_OK);

        let new = ("two".into(), vec![("a".into(), "new a".into()), ("b".into(), "old b".into())]);
        let left = state(&root);
        let old_gone = !old_b.exists();
        let kept = std::fs::read(links.join("0")).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&links);
        assert_eq!(left, Some(new));
        assert!(old_gone);
        assert_eq!(kept, b"old b");
    }
}

/// A blob past `u32::MAX` has no honest size for the API's `u32` field:
/// it must be refused, not reported as a wrapped value. Before the fix the
/// inline `size as u32` reported 1 for 4 GiB plus 1 byte.
#[cfg(test)]
#[test]
fn oversized_blob_is_refused_not_wrapped() {
    assert_eq!(reportable_size(4_294_967_297), None);
    // The pre-fix `size as u32` reported this wrapped value.
    assert_eq!(4_294_967_297_u64 as u32, 1);
    assert_eq!(reportable_size(u32::MAX as u64), Some(u32::MAX));
    assert_eq!(reportable_size(16 * 1024 * 1024), Some(16 * 1024 * 1024));
}

/// The by-name read path (`read_blobs` and `read_async` both go through
/// `read_blob` then `layout`) refuses a blob past `u32::MAX` from its
/// metadata, before allocating. `set_len` extends the file without writing
/// any data, and the check fails before any byte is read. Before the fix the
/// file was read whole and `layout` wrote `len as u32`, which is 1 here.
#[cfg(test)]
#[test]
fn oversized_blob_read_is_refused_before_allocating() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("larp-bigblob-{}-{unique}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let big = dir.join("0");
    let f = std::fs::File::create(&big).unwrap();
    f.set_len(u64::from(u32::MAX) + 2).unwrap();
    drop(f);
    let small = dir.join("1");
    std::fs::write(&small, b"abc").unwrap();

    let refused = read_blob(&dir, &big, "big");
    let kept = read_blob(&dir, &small, "small");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(refused, Err(NO_ACCESS));
    assert_eq!(kept, Ok(b"abc".to_vec()));
}

/// `layout` writes the exact size for a blob that fits, and the checked
/// conversion it uses refuses what the old `as u32` cast wrapped.
#[cfg(test)]
#[test]
fn layout_writes_checked_size() {
    let out = layout(&[("a".to_string(), vec![7; 5])], 0).unwrap();
    assert_eq!(&out[8..12], &5u32.to_le_bytes());
    assert_eq!(reportable_size(u64::from(u32::MAX) + 2), None);
}
