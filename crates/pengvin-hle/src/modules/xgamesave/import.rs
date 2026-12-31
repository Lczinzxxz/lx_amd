use super::benchmark::profile_root;
use super::{Source, commit, container_dir, current, load, version_number};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{fs, io};

const DEPTH: usize = 10;
const FOLDERS: usize = 20_000;
const KEPT: &str = "saves-before-import";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ImportedSaves {
    pub imported: usize,
    pub unchanged: usize,
    pub failed: usize,
    pub kept: Option<PathBuf>,
}

struct Found {
    version: PathBuf,
    name: String,
    display: String,
    blobs: Vec<String>,
    modified: SystemTime,
}

/// The lock a running title holds on its save folder. Dropping it unlocks the file, so a
/// concurrent fork in another thread cannot keep it held until its exec.
struct Reserved(fs::File);

impl Reserved {
    fn new(title_dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(title_dir)?;
        pengvin_win32::psm::reserve_instance(&title_dir.join("instance.lock"))
            .map(Self)
            .map_err(io::Error::other)
    }
}

impl Drop for Reserved {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn hex(name: &str, digits: usize) -> bool {
    name.len() == digits && name.bytes().all(|b| b.is_ascii_hexdigit())
}

fn container_folder(name: &str) -> bool {
    name.rsplit_once('~').is_some_and(|(_, hash)| hex(hash, 16))
}

fn newest(dir: &Path) -> Option<Found> {
    let mut numbers: Vec<u64> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().to_str().and_then(version_number))
        .collect();
    numbers.sort_unstable_by(|a, b| b.cmp(a));
    numbers.into_iter().find_map(|number| {
        let version = dir.join(format!("v{number}"));
        let (name, display, blobs) = load(&version).ok()??;
        let modified = fs::metadata(version.join(super::MANIFEST))
            .and_then(|m| m.modified())
            .ok()?;
        Some(Found {
            version,
            name,
            display,
            blobs,
            modified,
        })
    })
}

fn found(from: &Path, title: u32, config: &str, own: Option<&Path>) -> Vec<Found> {
    let title = format!("{title:08X}");
    let mut newest_by_name: BTreeMap<String, Found> = BTreeMap::new();
    let mut queue = VecDeque::from([(from.to_owned(), 0)]);
    let mut seen = 0;
    while let Some((dir, depth)) = queue.pop_front() {
        seen += 1;
        if seen > FOLDERS {
            break;
        }
        if own.is_some_and(|own| fs::canonicalize(&dir).is_ok_and(|dir| dir.starts_with(own))) {
            continue;
        }
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if container_folder(name)
            && let Some(save) = newest(&dir)
        {
            match newest_by_name.get(&save.name) {
                Some(kept) if kept.modified >= save.modified => {}
                _ => {
                    newest_by_name.insert(save.name.clone(), save);
                }
            }
            continue;
        }
        if depth >= DEPTH || name.ends_with(".gone") || name.ends_with(".new") {
            continue;
        }
        if hex(name, 8) && !name.eq_ignore_ascii_case(&title) && dir.join("saves").is_dir() {
            continue;
        }
        let user = hex(name, 16);
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if user
                && !entry
                    .file_name()
                    .to_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(config))
            {
                continue;
            }
            queue.push_back((path, depth + 1));
        }
    }
    newest_by_name.into_values().collect()
}

fn same(save: &Found, blobs: &[Vec<u8>], here: &super::Version) -> bool {
    here.name == save.name
        && here.display == save.display
        && here.blobs == save.blobs
        && blobs
            .iter()
            .enumerate()
            .all(|(i, data)| fs::read(here.blob(i)).is_ok_and(|ours| ours == *data))
}

enum Outcome {
    Imported { replaced: bool },
    Unchanged,
}

/// Copies a save version to the backup. It gets its name only once it is whole and on the disk.
fn back_up(version: &Path, to: &Path) -> io::Result<()> {
    let staged = to.with_extension("new");
    if staged.exists() {
        fs::remove_dir_all(&staged)?;
    }
    fs::create_dir_all(&staged)?;
    for file in fs::read_dir(version)? {
        let from = file?.path();
        let copy = staged.join(from.file_name().unwrap_or_default());
        if super::link(&from, &copy).is_err() {
            let mut source = fs::File::open(&from)?;
            // Never an existing file: it could be a link to the save itself.
            let mut file = fs::File::create_new(&copy)?;
            io::copy(&mut source, &mut file)?;
            if let Ok(time) = source.metadata().and_then(|m| m.modified()) {
                let _ = file.set_modified(time);
            }
            file.sync_all()?;
        }
    }
    super::sync_dir(&staged)?;
    fs::rename(&staged, to)?;
    // Up to the title's folder, which holds the backup folder.
    let above = to.ancestors().skip(1);
    let levels = above
        .clone()
        .position(|dir| dir.ends_with(KEPT))
        .map_or(2, |at| at + 2);
    above.take(levels).try_for_each(super::sync_dir)
}

fn install(root: &Path, kept: &Path, save: &Found) -> io::Result<Outcome> {
    let blobs = (0..save.blobs.len())
        .map(|i| fs::read(save.version.join(i.to_string())))
        .collect::<io::Result<Vec<_>>>()?;
    let dir = container_dir(root, &save.name);
    // The player's own save of this name may still be in the old layout: moved over first, it is
    // seen here and backed up like any other. Without a name, `old` would be the save folder.
    let old = root.join(super::file_name(&save.name));
    if !save.name.is_empty() && old.is_dir() {
        super::migrate(root, &save.name, &old);
    }
    let here = match current(&dir) {
        Ok(here) => here,
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if let Some(here) = &here {
        if here.name != save.name {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "another save has this folder",
            ));
        }
        if same(save, &blobs, here) {
            return Ok(Outcome::Unchanged);
        }
    }
    let number = here.as_ref().map_or(1, |v| v.highest + 1);
    // The replaced version is copied to the backup first and leaves the slot only once the new one
    // is there: an import stopped in between leaves the slot with a save.
    let backup = match &here {
        Some(here) => {
            let to = kept
                .join(dir.file_name().unwrap_or_default())
                .join(here.dir.file_name().unwrap_or_default());
            if let Err(e) = back_up(&here.dir, &to) {
                let _ = fs::remove_dir_all(to.with_extension("new"));
                return Err(e);
            }
            Some(to)
        }
        None => None,
    };
    let sources: Vec<_> = save
        .blobs
        .iter()
        .zip(&blobs)
        .map(|(name, data)| (name.as_str(), Source::Data(data)))
        .collect();
    if let Err(e) = commit(&dir, number, &save.name, &save.display, &sources) {
        // Not if the new version stayed in the slot after all: it would replace the old one.
        if let Some(copy) = &backup
            && !dir.join(format!("v{number}")).exists()
        {
            let _ = fs::remove_dir_all(copy);
        }
        return Err(e);
    }
    if let Some(here) = &here {
        // Garbage now, as after a save of the title: left behind, the next read removes it.
        let _ = fs::remove_dir_all(&here.dir);
    }
    let manifest = dir.join(format!("v{number}")).join(super::MANIFEST);
    if let Err(e) = fs::File::options()
        .write(true)
        .open(&manifest)
        .and_then(|f| f.set_modified(save.modified))
    {
        tracing::debug!(file = %manifest.display(), %e, "an imported save keeps the time of its import");
    }
    Ok(Outcome::Imported {
        replaced: backup.is_some(),
    })
}

pub fn import_saves(
    game: &Path,
    saves: &Path,
    from: &Path,
    stamp: &str,
) -> io::Result<ImportedSaves> {
    let title = crate::runtime::Title::from_dir(game).id;
    if title == 0 {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the title folder has no MicrosoftGame.config",
        ));
    }
    let root = profile_root(game, saves);
    let config = root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_owned();
    let title_dir = saves.join(format!("{title:08X}"));
    // Held through the import, so no title writes the same saves meanwhile.
    let _reserved = Reserved::new(&title_dir)?;
    let own = fs::canonicalize(title_dir.join("saves")).ok();
    let kept = title_dir.join(KEPT).join(stamp);
    let mut out = ImportedSaves::default();
    let _saves = super::saves_lock();
    for save in found(from, title, &config, own.as_deref()) {
        match install(&root, &kept, &save) {
            Ok(Outcome::Imported { replaced }) => {
                out.imported += 1;
                if replaced {
                    out.kept = Some(kept.clone());
                }
            }
            Ok(Outcome::Unchanged) => out.unchanged += 1,
            Err(e) => {
                tracing::warn!(container = save.name, from = %save.version.display(), %e, "a save was not imported");
                out.failed += 1;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(at: &Path) -> PathBuf {
        let game = at.join("game");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("MicrosoftGame.config"), "<Game><TitleId>7952987A</TitleId></Game>").unwrap();
        game
    }

    #[test]
    fn saves_of_another_copy_come_over() {
        let at = std::env::temp_dir().join(format!("wingvin-import-{}", std::process::id()));
        let _ = fs::remove_dir_all(&at);
        let game = game(&at);
        let (there, here) = (at.join("there"), at.join("here"));
        let put = |saves: &Path, number, name: &str, data: &[u8]| {
            let dir = container_dir(&profile_root(&game, saves), name);
            commit(&dir, number, name, "", &[("data", Source::Data(data))]).unwrap();
        };
        put(&there, 7, "SARC0001", b"theirs");
        put(&there, 2, "SARC0002", b"also theirs");
        put(&here, 3, "SARC0001", b"ours");
        let done = import_saves(&game, &here, &there, "now").unwrap();
        assert_eq!((done.imported, done.unchanged, done.failed), (2, 0, 0));
        assert!(done.kept.unwrap().is_dir());
        for (name, data) in [("SARC0001", &b"theirs"[..]), ("SARC0002", b"also theirs")] {
            let now = current(&container_dir(&profile_root(&game, &here), name)).unwrap().unwrap();
            assert_eq!((now.name.as_str(), fs::read(now.blob(0)).unwrap().as_slice()), (name, data));
        }
        let again = import_saves(&game, &here, &there, "later").unwrap();
        assert_eq!((again.imported, again.unchanged, again.failed), (0, 2, 0));
        fs::remove_dir_all(&at).unwrap();
    }
}
