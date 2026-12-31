//! Saves scripts an update of VISE deleted.
//!
//! Players used to keep their own scripts in VISE's mod folder, which an update replaces whole. The copies VISE ran
//! last time are still in its data folder then, until it empties that folder at start. Once, before it does, the ones
//! no mod has are moved to a folder of their own. Nothing runs them there: some may be of a mod since removed.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::script_sync::{PARTIAL, files_below};

/// Where they are moved to, in VISE's data folder.
pub const RECOVERED: &str = "recovered-scripts";
/// In VISE's data folder once this is done, so scripts the player deletes later do not come back.
const DONE: &str = ".scripts-recovered";
/// Where VISE Menu keeps the scripts that are switched off, in the folder VISE runs scripts from.
const DISABLED: &str = ".disabled";
/// VI-Stance writes this script in the folder VISE runs scripts from at each start, with an address in it that is only
/// good until the title closes. So it is in no mod's `scripts`, and must not be put to use again.
const GENERATED: &str = "vi_stance.luau";

/// Moves the files in `stage` that neither `own` nor a mod in `mods` has to [`RECOVERED`] in `data`, the first time it
/// is called. Gives their paths there. On an error, `stage` may still have some and must not be emptied.
pub fn recover(stage: &Path, own: &Path, data: &Path, mods: &Path) -> io::Result<Vec<PathBuf>> {
    let done = data.join(DONE);
    if done.exists() {
        return Ok(Vec::new());
    }
    let mut left = if stage.is_dir() { files_below(stage)? } else { Vec::new() };
    // Those switched off last, so that of two of one name the one in use keeps the name.
    left.sort_by_key(|rel| (rel.starts_with(DISABLED), rel.clone()));

    let mut known = vec![own.to_path_buf(), mods.to_path_buf()];
    if !left.is_empty() {
        for entry in fs::read_dir(mods)? {
            known.push(entry?.path().join("scripts"));
        }
    }

    let to = data.join(RECOVERED);
    let mut moved = Vec::new();
    for staged in left {
        let rel = staged.strip_prefix(DISABLED).unwrap_or(&staged);
        if rel == Path::new(GENERATED) || rel.to_string_lossy().ends_with(PARTIAL) || known.iter().any(|dir| dir.join(rel).exists()) {
            continue;
        }
        let rel = free_name(&to, rel);
        let dst = to.join(&rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(stage.join(&staged), &dst)?;
        moved.push(rel);
    }
    fs::create_dir_all(data)?;
    fs::write(done, "")?;
    Ok(moved)
}

/// `rel`, or with a number at its end when `dir` has a file of that name.
fn free_name(dir: &Path, rel: &Path) -> PathBuf {
    let mut name = rel.to_path_buf();
    let mut number = 2;
    while dir.join(&name).symlink_metadata().is_ok() {
        let mut numbered = rel.as_os_str().to_os_string();
        numbered.push(format!(".{number}"));
        name = numbered.into();
        number += 1;
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folders(PathBuf);

    impl Folders {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("vise-script-recovery-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("mods/vise/scripts")).unwrap();
            Self(root)
        }

        fn write(&self, rel: &str, text: &str) {
            let path = self.0.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn read(&self, rel: &str) -> Option<String> {
            fs::read_to_string(self.0.join(rel)).ok()
        }

        fn recover(&self) -> io::Result<Vec<PathBuf>> {
            let data = self.0.join("data");
            recover(&data.join("scripts"), &data.join("user-scripts"), &data, &self.0.join("mods"))
        }
    }

    impl Drop for Folders {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn only_scripts_nobody_has_are_moved() {
        let f = Folders::new("only");
        for (staged, kept_in) in [
            ("vise_phone_folder.luau", "mods/vise/scripts"),
            ("lib/kit.luau", "mods/vise/scripts"),
            ("bag.luau", "mods/outfit-bag/scripts"),
            ("new.luau", "data/user-scripts"),
        ] {
            f.write(&format!("data/scripts/{staged}"), "copy");
            f.write(&format!("{kept_in}/{staged}"), "copy");
        }
        f.write("data/scripts/.disabled/bag.luau", "a mod's, switched off");
        f.write("data/scripts/.data/mine.json", "saved data");
        f.write("data/scripts/half.luau.vise-sync", "ha");
        f.write("data/scripts/vi_stance.luau", "0x7f00");
        f.write("data/scripts/mine.luau", "mine");
        f.write("data/scripts/lib/mine/util.luau", "util");

        assert_eq!(f.recover().unwrap(), [PathBuf::from("lib/mine/util.luau"), PathBuf::from("mine.luau")]);
        assert_eq!(f.read("data/recovered-scripts/mine.luau").as_deref(), Some("mine"));
        assert_eq!(f.read("data/recovered-scripts/lib/mine/util.luau").as_deref(), Some("util"));
        assert_eq!(f.read("data/scripts/.data/mine.json").as_deref(), Some("saved data"));
    }

    #[test]
    fn the_data_folder_inside_the_mods_folder_is_no_mod() {
        let f = Folders::new("data-in-mods");
        f.write("mods/.pengvin/data/vise/scripts/mine.luau", "mine");
        let data = f.0.join("mods/.pengvin/data/vise");
        let moved = recover(&data.join("scripts"), &data.join("user-scripts"), &data, &f.0.join("mods"));
        assert_eq!(moved.unwrap(), [PathBuf::from("mine.luau")]);
    }

    #[test]
    fn it_is_done_once() {
        let f = Folders::new("once");
        assert!(f.recover().unwrap().is_empty());
        assert!(!f.0.join("data/recovered-scripts").exists());

        // Deleted from user-scripts by the player since.
        f.write("data/scripts/deleted.luau", "x");
        assert!(f.recover().unwrap().is_empty());
        assert!(!f.0.join("data/recovered-scripts").exists());
    }

    #[test]
    fn a_script_switched_off_is_moved_too_and_replaces_none() {
        let f = Folders::new("off");
        f.write("data/scripts/a.luau", "on");
        f.write("data/scripts/.disabled/a.luau", "off");
        assert_eq!(f.recover().unwrap(), [PathBuf::from("a.luau"), PathBuf::from("a.luau.2")]);
        assert_eq!(f.read("data/recovered-scripts/a.luau").as_deref(), Some("on"));
        assert_eq!(f.read("data/recovered-scripts/a.luau.2").as_deref(), Some("off"));
    }

    #[test]
    fn a_failure_is_told_and_tried_again() {
        let f = Folders::new("failure");
        f.write("data/scripts/a.luau", "a");
        f.write("data/recovered-scripts", "a file in the way");
        assert!(f.recover().is_err());
        assert_eq!(f.read("data/scripts/a.luau").as_deref(), Some("a"));

        fs::remove_file(f.0.join("data/recovered-scripts")).unwrap();
        assert_eq!(f.recover().unwrap(), [PathBuf::from("a.luau")]);
    }
}
