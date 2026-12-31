//! A mod's optional downloads: files it works without, such as pictures, which its catalog entry
//! offers beside it. They go into its data folder when the player asks for them, so an update of
//! the mod leaves them, and a new archive in the catalog is an update of its own.
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::{AssetPack, Cancelled, CatalogMod, download_archive, lay_out_assets, validate_assets};

/// In a mod's data folder: what a download put there, by its path in the folder.
const RECORD: &str = ".pengvin-packs.json";
/// In a mod's data folder while a download is on its way.
const WORK: &str = ".pengvin-pack";
/// A file up to this size is read to see whether the player changed it since.
const READ_AT_MOST: u64 = 4 * 1024 * 1024;

/// The mod whose pictures PengVIn itself downloaded before they became a catalog download.
const VILLAIN_WEAR: &str = "villain-wear";
/// Where those pictures are, and by which file and SHA-256 they are known: each with the SHA-256 of
/// the archive it is from, or nothing for one from before [`PICTURES`].
const KNOWN: [(&str, &str, &str, &str); 5] = [
    ("villain-wear-meshpatch", "index.tsv", "8593ffddfd28a6550ec72521af7e44ba96bcaa0759be012936278d400efed28a", PICTURES),
    ("villain-wear-meshpatch", "index.tsv", "256273f2da931e68b4ad7baae6ed8965ab1ed1814fe0b576b507658edcd91ccb", ""),
    ("villain-wear-captures-cutout", "index.tsv", "1322ee43b9ff6de0a8a072f661916943614113a152a8656b4dcb8e76aaed26c0", PICTURES),
    ("villain-wear-captures-cutout", "index.tsv", "774f10860a45863bc76b6c9cbf75271034b9d58eb1f0f9b5804ba38b52eef267", ""),
    ("villain-wear-styles.tsv", "", "12de8e660ce095de56551bb6d3020492133ee01638cca3df2fbe40b3e86b029d", PICTURES),
];
/// The last archive that PengVIn itself downloaded.
const PICTURES: &str = "c0e31cd3042edceeef1eedf9ba3b7fc09e973eeabcce9cb968463087ccfad2f1";

/// One of [`CatalogMod::optional_assets`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OptionalPack {
    /// What it adds, as the mod's row on the Mods page names it.
    pub name: String,
    /// The archive, and the files it gives: each `to` is a path in the mod's data folder.
    #[serde(flatten)]
    pub files: AssetPack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackState {
    Missing,
    Installed,
    /// Some of it is missing, or from another archive than the catalog's.
    Outdated,
    /// The player has files of their own wherever it would put one.
    Replaced,
}

/// A file or folder that a download put into a data folder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Placed {
    /// The SHA-256 of the archive it came from; empty while it is being replaced.
    archive: String,
    /// The SHA-256 of a small file, as it was put there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content: Option<String>,
}

/// What a mod has where a download puts a file or folder.
enum Found {
    Nothing,
    /// From the archive with this SHA-256.
    Download(String),
    /// Put there or changed by the player, so no download replaces it.
    Own,
}

type Record = BTreeMap<String, Placed>;

/// Leaves out `item`'s optional downloads that cannot be used: like [`super::lenient`], so that a
/// faulty one does not cost the whole catalog.
pub(super) fn keep_usable(item: &mut CatalogMod) {
    for pack in std::mem::take(&mut item.optional_assets) {
        match pack.check(item) {
            Ok(()) => item.optional_assets.push(pack),
            Err(why) => tracing::warn!(%why, "optional download left out"),
        }
    }
}

fn recorded(data: &Path) -> Record {
    let text = fs::read_to_string(data.join(RECORD)).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn record(data: &Path, placed: &Record) -> Result<()> {
    let path = data.join(RECORD);
    let write = || -> Result<()> {
        // Replaced whole: half a record would forget which files came from a download.
        let mut file = tempfile::NamedTempFile::new_in(data)?;
        file.write_all(serde_json::to_string_pretty(placed)?.as_bytes())?;
        file.persist(&path)?;
        Ok(())
    };
    write().with_context(|| path.display().to_string())
}

/// The SHA-256 of `path` when it is a small file.
fn small_content(path: &Path) -> Option<String> {
    let small = path.metadata().is_ok_and(|meta| meta.is_file() && meta.len() <= READ_AT_MOST);
    small.then(|| crate::setup::tool::sha256_of(path).ok()).flatten()
}

/// The archive that the pictures at `path`, the `place` of `id`'s download, are known to be from.
fn known(id: &str, place: &str, path: &Path) -> Option<String> {
    if id != VILLAIN_WEAR {
        return None;
    }
    let mut same = KNOWN.iter().filter(|(at, ..)| *at == place).peekable();
    let (_, file, ..) = same.peek()?;
    let content = small_content(&if file.is_empty() { path.to_owned() } else { path.join(file) })?;
    same.find(|(_, _, sha, _)| *sha == content).map(|(.., archive)| (*archive).to_owned())
}

/// The folders besides its data folder where the mod `id` also takes its files from.
fn elsewhere(id: &str, mods_root: &Path) -> Vec<PathBuf> {
    if id != VILLAIN_WEAR {
        return Vec::new();
    }
    let saves = pengvin_core::paths::data_home().join("saves");
    vec![mods_root.join(id), mods_root.to_owned(), mods_root.join("villain-wear-assets"), saves.join(id)]
}

/// Moves the pictures a player put into the mod `id`'s own folder to its data folder, before the
/// package in `staging` replaces that folder. Those the data folder has already are the ones in use.
pub(super) fn keep_pictures(id: &str, mods_root: &Path, staging: &Path) -> Result<()> {
    if id != VILLAIN_WEAR {
        return Ok(());
    }
    let (package, data) = (mods_root.join(id), data_folder(mods_root, id));
    for (place, ..) in KNOWN {
        let (from, to) = (package.join(place), data.join(place));
        let there = |path: &Path| fs::symlink_metadata(path).is_ok();
        if there(&from) && !there(&to) && !there(&staging.join(place)) {
            fs::create_dir_all(&data).with_context(|| data.display().to_string())?;
            fs::rename(&from, &to).with_context(|| from.display().to_string())?;
        }
    }
    Ok(())
}

fn data_folder(mods_root: &Path, id: &str) -> PathBuf {
    mods_root.join(".pengvin/data").join(id)
}

/// Where a mod's downloads go, and what is there.
struct Folders<'a> {
    id: &'a str,
    data: PathBuf,
    elsewhere: Vec<PathBuf>,
    placed: Record,
}

impl<'a> Folders<'a> {
    fn of(id: &'a str, mods_root: &Path) -> Self {
        let data = data_folder(mods_root, id);
        Self { id, placed: recorded(&data), data, elsewhere: elsewhere(id, mods_root) }
    }

    /// What the mod has at `place`: in its data folder, else in the first other one that has it.
    fn find(&self, place: &str) -> Found {
        let there = |folder: &Path| Some(folder.join(place)).filter(|path| fs::symlink_metadata(path).is_ok());
        if let Some(path) = there(&self.data)
            && let Some(from) = self.placed.get(place)
            && (from.content.is_none() || from.content == small_content(&path))
        {
            return Found::Download(from.archive.clone());
        }
        match there(&self.data).or_else(|| self.elsewhere.iter().find_map(|folder| there(folder))) {
            Some(path) => known(self.id, place, &path).map_or(Found::Own, Found::Download),
            None => Found::Nothing,
        }
    }
}

impl OptionalPack {
    /// Whether it can be offered with `item`'s other ones.
    fn check(&self, item: &CatalogMod) -> Result<()> {
        ensure!(!self.name.trim().is_empty(), "an optional download for {} has no name", item.id);
        let taken = item.optional_assets.iter().any(|other| other.name == self.name);
        ensure!(!taken, "two optional downloads for {} are named {:?}", item.id, self.name);
        validate_assets(item, std::slice::from_ref(&self.files))
    }

    /// What the mod `id` in `mods_root` has of it.
    pub fn state(&self, id: &str, mods_root: &Path) -> PackState {
        let folders = Folders::of(id, mods_root);
        let (mut missing, mut current, mut older) = (0, 0, 0);
        for place in self.places() {
            match folders.find(place) {
                Found::Nothing => missing += 1,
                Found::Download(sha) if sha.eq_ignore_ascii_case(&self.files.archive.sha256) => current += 1,
                Found::Download(_) => older += 1,
                Found::Own => {}
            }
        }
        match (missing, current, older) {
            (0, 0, 0) => PackState::Replaced,
            (_, 0, 0) => PackState::Missing,
            (0, _, 0) => PackState::Installed,
            _ => PackState::Outdated,
        }
    }

    /// Downloads it into the data folder of its mod `item` in `mods_root`, in place of the one there. The
    /// player's own files stay, also where it has one, and so does the one there when the download
    /// fails or `cancel` stops it.
    pub fn install(
        &self,
        item: &CatalogMod,
        mods_root: &Path,
        cancel: &AtomicBool,
        on_progress: &mut impl FnMut(String, Option<f32>),
    ) -> Result<()> {
        let data = &data_folder(mods_root, &item.id);
        fs::create_dir_all(data).with_context(|| data.display().to_string())?;
        let folder = File::open(data).with_context(|| data.display().to_string())?;
        folder.try_lock().context("another download into its folder is running")?;
        let work = data.join(WORK);
        // Left there when the launcher was closed during one.
        let _ = fs::remove_dir_all(&work);
        fs::create_dir(&work).with_context(|| work.display().to_string())?;
        let archive = work.join("archive");
        let installed = download_archive(&self.files.archive, &self.name, &archive, cancel, on_progress)
            .and_then(|()| self.place(item, &archive, &work, mods_root, cancel));
        let _ = fs::remove_dir_all(&work);
        // Closing the folder is not enough while another thread starts a program: until that runs, it
        // has the folder open too, and the lock with it.
        let _ = folder.unlock();
        installed
    }

    /// Unpacks the verified `archive` in `work`, a folder in the mod's data folder, and moves its
    /// files into that.
    fn place(&self, item: &CatalogMod, archive: &Path, work: &Path, mods_root: &Path, cancel: &AtomicBool) -> Result<()> {
        let files = work.join("files");
        fs::create_dir(&files).with_context(|| files.display().to_string())?;
        lay_out_assets(archive, item, &self.files, &files)?;
        if cancel.load(Ordering::Relaxed) {
            return Err(anyhow::Error::new(Cancelled));
        }
        let folders = Folders::of(&item.id, mods_root);
        let places: Vec<&str> = self.places().filter(|place| !matches!(folders.find(place), Found::Own)).collect();
        let Folders { data, placed: before, .. } = &folders;
        // Recorded first: closed halfway, what is there still counts as a download, not as the player's.
        let mut placed = before.clone();
        placed.extend(places.iter().map(|place| ((*place).to_owned(), Placed::default())));
        record(data, &placed)?;
        let mut moved = Ok(());
        for (at, place) in places.into_iter().enumerate() {
            if moved.is_ok() {
                let from = files.join(place);
                let now = Placed { archive: self.files.archive.sha256.to_ascii_lowercase(), content: small_content(&from) };
                moved = put(&from, &data.join(place), &work.join(format!("old-{at}")));
                if moved.is_ok() {
                    placed.insert(place.to_owned(), now);
                    continue;
                }
            }
            match before.get(place) {
                Some(was) => placed.insert(place.to_owned(), was.clone()),
                None => placed.remove(place),
            };
        }
        record(data, &placed)?;
        moved
    }

    /// Where its files go, without the places inside another one, which come with that.
    fn places(&self) -> impl Iterator<Item = &str> {
        let all = || self.files.extract.iter().map(|rule| rule.to.as_str());
        all().filter(move |to| !all().any(|other| other != *to && Path::new(to).starts_with(other)))
    }
}

/// Moves `from` to `target`, and what was there to `old`. One that fails leaves `target` as it was.
fn put(from: &Path, target: &Path, old: &Path) -> Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).with_context(|| parent.display().to_string())?;
    }
    let replaces = fs::symlink_metadata(target).is_ok();
    if replaces {
        fs::rename(target, old).with_context(|| target.display().to_string())?;
    }
    if let Err(why) = fs::rename(from, target) {
        if replaces {
            let _ = fs::rename(old, target);
        }
        return Err(why).with_context(|| target.display().to_string());
    }
    Ok(())
}
