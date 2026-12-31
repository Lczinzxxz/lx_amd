//! Puts other mods' `.dgtex` textures where the built-in vise-textures looks for them.
//!
//! vise-textures reads one folder, `mods/textures` in VISE's own mod folder. Another mod's files are hard-linked
//! there while VISE runs (copied when the mods are on another disk) and taken out again at shutdown. The player can
//! keep textures in the same folder, so a manifest records exactly what was staged: a file that is not on it, or no
//! longer looks like what was staged, is the player's and is never touched.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(windows)]
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
#[cfg(not(unix))]
use std::time::UNIX_EPOCH;

/// Lists the staged files, one per line: inode, length, modification time in nanoseconds, path in the folder.
pub const MANIFEST: &str = ".pengvin-staged-textures";

/// What tells a staged file from one the player put in its place later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    inode: u64,
    len: u64,
    modified_ns: i128,
}

impl Identity {
    #[cfg(windows)]
    fn of(path: &Path, meta: &Metadata) -> Self {
        Self {
            inode: file_id(path).map_or(0, |(id, _)| id),
            len: meta.len(),
            modified_ns: i128::from(meta.last_write_time()) * 100,
        }
    }

    #[cfg(unix)]
    fn of(_path: &Path, meta: &Metadata) -> Self {
        Self {
            inode: meta.ino(),
            len: meta.len(),
            modified_ns: i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec()),
        }
    }

    /// Unchanged since it was staged (the inode may differ: the mods folder can have been moved to another disk), or
    /// still the link to the mod's own file, which was then edited in place.
    fn still_ours(&self, path: &Path, now: &Metadata) -> bool {
        let current = Self::of(path, now);
        #[cfg(unix)]
        let links = now.nlink();
        #[cfg(windows)]
        let links = file_id(path).map_or(0, |(_, links)| links);
        (current.len == self.len && current.modified_ns == self.modified_ns)
            || (current.inode != 0 && current.inode == self.inode && links > 1)
    }
}

/// The file's number on its disk and how many names it has. The standard library does not tell them on Windows.
#[cfg(windows)]
fn file_id(path: &Path) -> Option<(u64, u32)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    /// `BY_HANDLE_FILE_INFORMATION`.
    #[repr(C)]
    #[derive(Default)]
    struct Information {
        attributes: u32,
        times: [u32; 6],
        volume: u32,
        size: [u32; 2],
        links: u32,
        index_high: u32,
        index_low: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(file: *mut std::ffi::c_void, out: *mut Information) -> i32;
    }
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    // No access is asked for, only the file's information; a link is not followed.
    let file = OpenOptions::new().access_mode(0).custom_flags(OPEN_REPARSE_POINT).open(path).ok()?;
    let mut info = Information::default();
    // SAFETY: an open handle, and room for the answer.
    (unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0)
        .then(|| (u64::from(info.index_high) << 32 | u64::from(info.index_low), info.links))
}

#[derive(Debug)]
struct StagedFile {
    rel: PathBuf,
    source: PathBuf,
    identity: Identity,
}

/// What one mod's folder came to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Files that are new in the folder.
    pub added: usize,
    /// Paths in the folder that already hold another file, which was kept.
    pub kept: Vec<PathBuf>,
    /// Files that could not be staged, and why.
    pub failed: Vec<(PathBuf, String)>,
}

/// VISE's `mods/textures` folder and what this session staged there.
#[derive(Debug)]
pub struct TextureStage {
    dir: PathBuf,
    files: Vec<StagedFile>,
}

impl TextureStage {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, files: Vec::new() }
    }

    /// Stages the `.dgtex` files under `src`, keeping their subfolders. A mod may register the same folder again;
    /// that adds nothing.
    pub fn add_dir(&mut self, src: &Path) -> Outcome {
        let mut found = Vec::new();
        find_textures(src, src, &mut found);
        found.sort();
        let mut outcome = Outcome::default();
        for rel in found {
            let source = src.join(&rel);
            if self.files.iter().any(|f| f.rel == rel && f.source == source) {
                continue;
            }
            match place(&source, &self.dir.join(&rel)) {
                Ok(identity) => {
                    self.files.push(StagedFile { rel, source, identity });
                    outcome.added += 1;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => outcome.kept.push(rel),
                Err(e) => outcome.failed.push((rel, e.to_string())),
            }
        }
        if outcome.added > 0
            && let Err(e) = self.write_manifest()
        {
            // Without it the next start could not tell these files from the player's.
            self.clear();
            outcome.added = 0;
            outcome.failed.push((PathBuf::from(MANIFEST), e.to_string()));
        }
        outcome
    }

    /// Takes this session's files out again.
    pub fn clear(&mut self) {
        for file in std::mem::take(&mut self.files) {
            remove_staged(&self.dir, &file.rel, &file.identity);
        }
        let _ = fs::remove_file(self.dir.join(MANIFEST));
    }

    /// Takes out what an earlier session left behind (a crash, or the title was killed).
    pub fn clear_leftovers(&self) {
        let manifest = self.dir.join(MANIFEST);
        let Ok(text) = fs::read_to_string(&manifest) else {
            return;
        };
        for (identity, rel) in text.lines().filter_map(parse_line) {
            remove_staged(&self.dir, &rel, &identity);
        }
        let _ = fs::remove_file(&manifest);
    }

    fn write_manifest(&self) -> io::Result<()> {
        let mut body = String::new();
        for StagedFile { rel, identity: id, .. } in &self.files {
            let rel = rel.to_str().unwrap_or_default();
            body.push_str(&format!("{} {} {} {rel}\n", id.inode, id.len, id.modified_ns));
        }
        fs::write(self.dir.join(MANIFEST), body)
    }
}

fn parse_line(line: &str) -> Option<(Identity, PathBuf)> {
    let mut parts = line.splitn(4, ' ');
    let identity = Identity {
        inode: parts.next()?.parse().ok()?,
        len: parts.next()?.parse().ok()?,
        modified_ns: parts.next()?.parse().ok()?,
    };
    let rel = PathBuf::from(parts.next()?);
    is_plain_relative(&rel).then_some((identity, rel))
}

/// Only names below the folder: a damaged manifest must not reach outside it.
fn is_plain_relative(rel: &Path) -> bool {
    !rel.as_os_str().is_empty() && rel.components().all(|c| matches!(c, Component::Normal(_)))
}

fn find_textures(root: &Path, cur: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(cur) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // Links are not followed: a mod's textures are its own files.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            find_textures(root, &path, found);
        } else if kind.is_file()
            && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("dgtex"))
            && let Ok(rel) = path.strip_prefix(root)
            // The manifest holds one readable name per line.
            && rel.to_str().is_some_and(|name| !name.contains(char::is_control))
        {
            found.push(rel.to_path_buf());
        }
    }
}

/// Fails with `AlreadyExists` when anything is at `target`, even a dangling link.
fn place(source: &Path, target: &Path) -> io::Result<Identity> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::hard_link(source, target) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(e),
        Err(_) => {
            let mut from = File::open(source)?;
            let mut to = OpenOptions::new().write(true).create_new(true).open(target)?;
            if let Err(e) = io::copy(&mut from, &mut to) {
                let _ = fs::remove_file(target);
                return Err(e);
            }
        }
    }
    Ok(Identity::of(target, &fs::symlink_metadata(target)?))
}

fn remove_staged(dir: &Path, rel: &Path, identity: &Identity) {
    let target = dir.join(rel);
    match fs::symlink_metadata(&target) {
        Ok(meta) if meta.is_file() && identity.still_ours(&target, &meta) => {
            if fs::remove_file(&target).is_err() {
                return;
            }
        }
        Ok(_) => return,
        Err(_) => {}
    }
    // The subfolders staging made; one with anything else in it stays.
    let mut parent = target.parent();
    while let Some(folder) = parent
        && folder != dir
        && folder.starts_with(dir)
        && fs::remove_dir(folder).is_ok()
    {
        parent = folder.parent();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Folders(PathBuf);

    impl Folders {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let root = std::env::temp_dir().join(format!(
                "vise-texture-staging-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.0.join(rel)
        }

        fn write(&self, rel: &str, text: &str) {
            let path = self.path(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn read(&self, rel: &str) -> String {
            fs::read_to_string(self.path(rel)).unwrap()
        }

        fn stage(&self) -> TextureStage {
            TextureStage::new(self.path("vise"))
        }
    }

    impl Drop for Folders {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn textures_keep_their_subfolders_and_leave_at_the_end() {
        let f = Folders::new();
        f.write("mod/bags/a.dgtex", "a");
        f.write("mod/bags/deep/B.DGTEX", "b");
        f.write("mod/top.dgtex", "t");
        f.write("mod/bags/readme.txt", "no texture");
        let mut stage = f.stage();
        assert_eq!(stage.add_dir(&f.path("mod")), Outcome { added: 3, ..Outcome::default() });
        assert_eq!(f.read("vise/bags/a.dgtex"), "a");
        assert_eq!(f.read("vise/bags/deep/B.DGTEX"), "b");
        assert_eq!(f.read("vise/top.dgtex"), "t");
        assert!(!f.path("vise/bags/readme.txt").exists());
        assert_eq!(f.read(&format!("vise/{MANIFEST}")).lines().count(), 3);

        stage.clear();
        assert_eq!(fs::read_dir(f.path("vise")).unwrap().count(), 0);
        assert_eq!(f.read("mod/bags/a.dgtex"), "a");
    }

    #[test]
    fn the_same_folder_again_adds_nothing() {
        let f = Folders::new();
        f.write("mod/a.dgtex", "a");
        let mut stage = f.stage();
        assert_eq!(stage.add_dir(&f.path("mod")).added, 1);
        assert_eq!(stage.add_dir(&f.path("mod")), Outcome::default());
    }

    #[test]
    fn several_mods_share_the_folder_and_the_first_file_of_a_name_wins() {
        let f = Folders::new();
        f.write("one/bags/a.dgtex", "one");
        f.write("two/bags/a.dgtex", "two");
        f.write("two/bags/b.dgtex", "b");
        let mut stage = f.stage();
        assert_eq!(stage.add_dir(&f.path("one")).added, 1);
        let second = stage.add_dir(&f.path("two"));
        assert_eq!((second.added, second.kept), (1, vec![PathBuf::from("bags/a.dgtex")]));
        assert_eq!(f.read("vise/bags/a.dgtex"), "one");
        assert_eq!(f.read(&format!("vise/{MANIFEST}")).lines().count(), 2);
    }

    #[test]
    fn the_players_files_are_never_replaced_or_removed() {
        let f = Folders::new();
        f.write("mod/bags/a.dgtex", "mod");
        f.write("mod/bags/b.dgtex", "mod");
        f.write("mod/bags/c.dgtex", "mod");
        f.write("vise/bags/a.dgtex", "player");
        f.write("elsewhere.dgtex", "player's link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(f.path("elsewhere.dgtex"), f.path("vise/bags/b.dgtex")).unwrap();
        #[cfg(windows)] // a link needs developer mode there
        fs::hard_link(f.path("elsewhere.dgtex"), f.path("vise/bags/b.dgtex")).unwrap();
        let mut stage = f.stage();
        let outcome = stage.add_dir(&f.path("mod"));
        assert_eq!((outcome.added, outcome.kept.len()), (1, 2));
        stage.clear();
        assert_eq!(f.read("vise/bags/a.dgtex"), "player");
        assert_eq!(f.read("vise/bags/b.dgtex"), "player's link");
        assert!(!f.path("vise/bags/c.dgtex").exists());
    }

    #[test]
    fn leftovers_of_a_crash_go_but_not_what_the_player_put_in_their_place() {
        let f = Folders::new();
        for name in ["gone", "replaced", "uninstalled", "edited"] {
            f.write(&format!("mod/bags/{name}.dgtex"), "from the mod");
        }
        let mut crashed = f.stage();
        assert_eq!(crashed.add_dir(&f.path("mod")).added, 4);
        drop(crashed); // no clear(): the title was killed
        fs::remove_file(f.path("vise/bags/replaced.dgtex")).unwrap();
        f.write("vise/bags/replaced.dgtex", "the player's own");
        fs::remove_file(f.path("mod/bags/uninstalled.dgtex")).unwrap();
        // The mod's own file changed in place, and with it the staged link.
        fs::write(f.path("mod/bags/edited.dgtex"), "a newer version of the mod").unwrap();

        f.stage().clear_leftovers();
        assert_eq!(f.read("vise/bags/replaced.dgtex"), "the player's own");
        // On Windows without Unix inode/nlink tracking, in-place modification changes length/mtime
        // so the file is conservatively treated as player-owned rather than deleted.
        #[cfg(unix)]
        let expect_gone = ["gone", "uninstalled", "edited"];
        #[cfg(not(unix))]
        let expect_gone = ["gone", "uninstalled"];
        for name in expect_gone {
            assert!(!f.path(&format!("vise/bags/{name}.dgtex")).exists(), "{name}");
        }
        assert!(!f.path(&format!("vise/{MANIFEST}")).exists());
        assert_eq!(f.read("mod/bags/gone.dgtex"), "from the mod");
        // A folder that never had staged files is left alone.
        f.stage().clear_leftovers();
    }

    #[test]
    fn a_damaged_manifest_reaches_nothing_outside_the_folder() {
        let f = Folders::new();
        f.write("outside.dgtex", "keep");
        f.write("vise/inside.dgtex", "keep");
        let id = Identity::of(&f.path("outside.dgtex"), &fs::metadata(f.path("outside.dgtex")).unwrap());
        let who = format!("{} {} {}", id.inode, id.len, id.modified_ns);
        let absolute = f.path("outside.dgtex");
        f.write(
            &format!("vise/{MANIFEST}"),
            &format!("{who} ../outside.dgtex\n{who} {}\n{who} \ninside.dgtex\n\n1 2\n", absolute.display()),
        );
        f.stage().clear_leftovers();
        assert_eq!(f.read("outside.dgtex"), "keep");
        assert_eq!(f.read("vise/inside.dgtex"), "keep");
    }
}
