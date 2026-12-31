//! AMD's Windows driver keeps the shaders it compiled in files of its own. WingVIn gives it a folder beside its own cache
//! and sees to it that no file grows past what the driver can handle.
//!
//! Why: a finished shader of ours (`VK_EXT_shader_object` binary) is compiled again by the driver unless these files hold it
//! (70 ms on average, up to 36 s, against 1-6 ms). Left alone, the driver keeps one file a program under the user's
//! `AppData`. All places in it are 32-bit numbers and nothing stops it at 4 GiB: past that it writes over the file's own
//! start, and every shader in it is lost (seen with 26.12.1 after 25% of the full set).
//!
//! What the driver offers: the folder and the name come from the environment, and it opens up to ten files, `name.parc`,
//! `name_1.parc` to `name_9.parc`: the first one it may write takes what is new, all others are read. So a file that has
//! grown to `FULL` is made read-only, and the next start of a process goes on in the next one. The preparation, which
//! writes most, starts a new process when `crowded` says so.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const FILES: usize = 10;
/// A file of this size takes nothing more from the next start on. Room for a long session's new shaders stays below 4 GiB.
const FULL: u64 = 3 << 30;
/// The preparation stops here for a fresh process; what is being compiled then still fits.
const CROWDED: u64 = 3584 << 20;
/// The step to the next file did not work at this start: asking for a fresh process again would go on for ever.
static STUCK: AtomicBool = AtomicBool::new(false);
const OF: &str = "driver.txt";
const OLD: &str = "old";

fn folder() -> PathBuf {
    crate::paths::cache_home().join("driver-shaders")
}

fn file(folder: &Path, k: usize) -> PathBuf {
    folder.join(if k == 0 { "shaders.parc".to_owned() } else { format!("shaders_{k}.parc") })
}

fn let_write(path: &Path, write: bool) {
    let Ok(meta) = path.metadata() else { return };
    let mut permissions = meta.permissions();
    if permissions.readonly() == write {
        permissions.set_readonly(!write);
        let _ = std::fs::set_permissions(path, permissions);
    }
}

/// Clears what another driver version left, closes the files that are full, and gives the first `room` that is left a file.
fn tidy(folder: &Path, full: u64) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let clear = || {
        for k in 0..FILES {
            let path = file(folder, k);
            let_write(&path, true);
            let _ = std::fs::remove_file(&path);
        }
    };
    if folder.join(OLD).exists() {
        clear();
        std::fs::remove_file(folder.join(OLD))?;
    }
    let sizes: Vec<_> = (0..FILES).map(|k| file(folder, k).metadata().map_or(0, |meta| meta.len())).collect();
    if sizes.iter().all(|&size| size >= full) {
        // 30 GiB of shaders are those of many versions of this program: begin anew.
        clear();
    } else {
        for (k, _) in sizes.iter().enumerate().filter(|&(_, &size)| size >= full) {
            let_write(&file(folder, k), false);
        }
    }
    Ok(())
}

/// Tells the driver, through this process's environment, where its files are. Before it is loaded, and before any thread.
pub fn prepare() {
    if std::env::var_os("PENGVIN_NO_DRIVER_CACHE").is_some() {
        return;
    }
    let folder = folder();
    if tidy(&folder, FULL).is_ok() {
        // SAFETY: called at the start of `main`, with no other thread.
        unsafe {
            std::env::set_var("AMD_VK_PIPELINE_CACHE_PATH", &folder);
            std::env::set_var("AMD_VK_PIPELINE_CACHE_FILENAME", "shaders");
        }
        STUCK.store(any_crowded(&folder), Ordering::Relaxed);
    }
}

/// Whether the file being written has no room for much more.
pub fn crowded() -> bool {
    !STUCK.load(Ordering::Relaxed) && any_crowded(&folder())
}

fn any_crowded(folder: &Path) -> bool {
    (0..FILES).any(|k| file(folder, k).metadata().is_ok_and(|meta| meta.len() >= CROWDED && !meta.permissions().readonly()))
}

/// Notes which driver the files are from. Another one reads none of them: the next start clears them.
pub fn belongs_to(uuid: [u8; 16]) {
    let folder = folder();
    let now = format!("{:032x}", u128::from_be_bytes(uuid));
    let was = std::fs::read_to_string(folder.join(OF)).ok();
    if was.as_deref() == Some(now.as_str()) || !folder.exists() {
        return;
    }
    if was.is_some() {
        let _ = std::fs::write(folder.join(OLD), "");
    }
    let _ = std::fs::write(folder.join(OF), now);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_files_are_closed_and_an_old_drivers_are_cleared() {
        let folder = std::env::temp_dir().join(format!("driver-cache-{}", std::process::id()));
        tidy(&folder, 4).unwrap();
        std::fs::write(file(&folder, 0), b"12345").unwrap();
        std::fs::write(file(&folder, 1), b"12").unwrap();
        tidy(&folder, 4).unwrap();
        let closed = |k| file(&folder, k).metadata().unwrap().permissions().readonly();
        assert!(closed(0) && !closed(1));
        std::fs::write(folder.join(OLD), b"").unwrap();
        tidy(&folder, 4).unwrap();
        assert!(!file(&folder, 0).exists() && !file(&folder, 1).exists() && !folder.join(OLD).exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
