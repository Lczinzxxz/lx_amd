//! Windows: what mods made for other loaders of this game find in our folder, so that they work as their authors ship
//! them, with their own installers. Nothing here is a mod's code.
//!
//! Such an installer (Leonida Outfitters') looks for a `ViceHook.dll` in the mods folder and then puts everything there.
//! Ours is built into VISE, so a note has that name. The archives it makes go to `mods\rpf`, as Vodka shows them over the
//! game's own.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use pengvin_win32::file_overlay::{self, Layer};

use super::plugin_memory;

/// Tells the installer that ViceHook's plugins work here. Not a library: the real one is loaded before any plugin.
const HOOK: &str = "ViceHook.dll";
const NOTE: &str = "WingVIn has ViceHook built in. This file only tells the installers of mods so.\r\n";
/// Leonida Outfitters' library for the archives it makes.
const ARCHIVES: &str = "WardrobeStudioArchives.dll";
/// DriveHUD's own file for its keys.
const DRIVEHUD_KEYS: &str = "evail-keys.ini";
/// F3 is PengVIn's, F4 VISE's, F2 and F5 to F10 are taken by DriveHUD itself.
const DRIVEHUD_KEY: &str = "F1";

/// Whether `name` in the mods folder belongs to a mod or to this file, and is no mod by itself.
pub(super) fn part(name: &OsStr) -> bool {
    let name = name.to_string_lossy().to_ascii_lowercase();
    matches!(name.as_str(), "vicehook.dll" | "uikit.dll" | "wardrobestudioarchives.dll" | "rpf" | "drivehud" | "scripts" | "textures" | "stream" | "packages")
        || name.starts_with("wardrobestudio-setup")
}

/// Called before the library at `path` loads.
pub(super) fn before(path: &Path) {
    if !path.file_name().is_some_and(|name| name.eq_ignore_ascii_case("drivehud.dll")) {
        return;
    }
    let Some(play) = program_folder() else { return };
    let beside = path.parent().map(|folder| folder.join(DRIVEHUD_KEYS));
    if play.join(DRIVEHUD_KEYS).exists() || play.join("evail-taster.ini").exists() || beside.is_some_and(|file| file.exists()) {
        return;
    }
    // DriveHUD's menu opens with F3, which shows our performance overlay. Its own file names another key.
    match std::fs::write(play.join(DRIVEHUD_KEYS), format!("Menu key = {DRIVEHUD_KEY}\r\n")) {
        Ok(()) => super::notice(&format!("DriveHUD: {DRIVEHUD_KEY} opens its menu"), 8000),
        Err(why) => tracing::warn!(%why, "mods: DriveHUD's menu stays on F3"),
    }
}

/// Where DriveHUD compares the title's code at a read of its thread storage. The loader points all such reads elsewhere
/// (`pengvin-loader/src/windows_tls.rs`), which DriveHUD takes for another version of the title.
const TLS_READS: [usize; 6] = [0x4b52, 0x6_5fda, 0x2c_5a00, 0x64_3cd5, 0x64_4933, 0x4f6_1f00];
const AS_SHIPPED: u32 = 0x58;

/// The title's thread storage reads as its file has them, until this is dropped. Only before the title runs.
pub(super) struct Checked(Vec<usize>);

/// Called before the library at `path` loads, which looks at the title from a thread of its own.
pub(super) fn show_shipped(path: &Path) -> Option<Checked> {
    if !path.file_name().is_some_and(|name| name.eq_ignore_ascii_case("drivehud.dll")) {
        return None;
    }
    let ours = pengvin_loader::TITLE_TLS_OFFSET.load(Ordering::Acquire) as u32;
    let (base, size) = plugin_memory::title_at()?;
    let reads: Vec<usize> = TLS_READS
        .into_iter()
        .filter(|at| at + 9 <= size)
        .map(|at| base + at)
        // SAFETY: inside the title's mapped code.
        .filter(|&at| unsafe { std::slice::from_raw_parts(at as *const u8, 5) }.starts_with(&[0x65, 0x48, 0x8b]))
        .filter(|&at| ours != 0 && put(at + 5, ours, AS_SHIPPED))
        .collect();
    PARTS_IN.store(false, Ordering::Release);
    Some(Checked(reads))
}

/// Set once DriveHUD has checked the title and loads its other half.
static PARTS_IN: AtomicBool = AtomicBool::new(false);

/// A library of a mod was loaded.
pub(super) fn library_in(name: &str) {
    if name.starts_with("zrox_") {
        PARTS_IN.store(true, Ordering::Release);
    }
}

impl Drop for Checked {
    fn drop(&mut self) {
        let start = Instant::now();
        while !PARTS_IN.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let ours = pengvin_loader::TITLE_TLS_OFFSET.load(Ordering::Acquire) as u32;
        let back = self.0.iter().filter(|&&at| put(at + 5, AS_SHIPPED, ours)).count();
        // A read left as shipped finds our own storage and not the title's.
        assert_eq!(back, self.0.len(), "the title's thread storage reads");
        tracing::info!(reads = back, took_ms = start.elapsed().as_millis() as u64, checked = PARTS_IN.load(Ordering::Acquire), "mods: DriveHUD looked at the title");
    }
}

/// Writes `new` over `old` in the title's code; false when something else is there.
fn put(at: usize, old: u32, new: u32) -> bool {
    use pengvin_linux::winapi as w;
    let mut kept = 0;
    // SAFETY: four bytes of the mapped title, which does not run yet; its protection is put back.
    unsafe {
        let field = at as *mut u32;
        if field.read_unaligned() != old || w::VirtualProtect(at as *mut _, 4, w::PAGE_EXECUTE_READWRITE, &mut kept) == 0 {
            return false;
        }
        field.write_unaligned(new);
        w::VirtualProtect(at as *mut _, 4, kept, &mut kept) != 0
    }
}

fn program_folder() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.to_owned())
}

/// Shows the archives in `mods\rpf` over the game's own in `title_dir`.
pub(super) fn show_archives(root: &Path, title_dir: &str) {
    let folder = root.join("rpf");
    if title_dir.is_empty() || !folder.is_dir() {
        return;
    }
    // Its archives without its plugin: sales in the game then pay far too much (its README).
    if root.join("WardrobeStudio_added.txt").is_file() && !root.join("WardrobeStudio.asi").is_file() {
        tracing::warn!("mods: Leonida Outfitters is switched off: its archives are not shown");
        return;
    }
    let shown = Layer::read(Path::new(title_dir), "", &folder).and_then(|layer| {
        let files = layer.files();
        pengvin_linux::crash::external::mod_archive();
        file_overlay::add(layer, "rpf").map(|_| files)
    });
    match shown {
        Ok(files) => tracing::info!(files, "mods: the archives in mods\\rpf are shown over the game's own"),
        Err(why) => return tracing::warn!(%why, "mods: the archives in mods\\rpf are not shown"),
    }
    // The title refuses archives that are not signed. The mod brings a library that sees to it, and to its clothes being
    // registered; other loaders load every library in the mods folder.
    let library = root.join(ARCHIVES);
    if library.is_file() {
        // SAFETY: a library the player installed as a part of a mod that is on; it stays loaded.
        match unsafe { libloading::Library::new(&library) } {
            Ok(library) => {
                std::mem::forget(library);
                tracing::info!("mods: Leonida Outfitters' library for its archives is loaded");
            }
            Err(why) => tracing::warn!(%why, "mods: Leonida Outfitters' library for its archives does not load"),
        }
    }
}

/// Lets mods' own installers put everything into `root`, when that is the mods folder beside the program.
pub fn show_vise(root: &Path) {
    let Some(beside) = root.parent() else { return };
    let same = |a: &Path, b: &Path| a.canonicalize().is_ok_and(|a| b.canonicalize().is_ok_and(|b| a == b));
    let file = root.join(HOOK);
    if file.exists() || !program_folder().is_some_and(|folder| same(&folder, beside)) {
        return;
    }
    if let Err(why) = std::fs::write(file, NOTE) {
        tracing::warn!(%why, "mods: mods' own installers will not find VISE");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_of_mods_are_no_mods() {
        assert!(part(OsStr::new("UiKit.dll")) && part(OsStr::new("ViceHook.dll")) && !part(OsStr::new("drivehud.dll")));
    }

    #[test]
    fn the_note_does_not_pass_for_vises_own_library() {
        // An installer then looks for VISE's folders, which are not in ours.
        assert!(!NOTE.contains("vise_compat"));
    }
}
