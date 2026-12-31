//! Body presets (Body tab, "Presets"): named bodies, one list for every character, kept in `villain-wear-bodypresets.txt`
//! beside the DLL. Config `body_presets = on|off` (default on) in villain-wear-render.txt. Pure part and tests:
//! `cac_body_pure::presets`.
//!
//! Ported from Modmee 0.41.1 body_presets.inc (KLVS, Z-ROX), GPL-3.0-or-later: named body choices kept and put on again.
//! Saving a preset writes this file at once (never a body or skin file); applying one only moves the sliders, so it is
//! worn and saved by Wear like any slider change. The lists of older versions (one file per character) are taken over
//! once, while the one file does not exist; those files stay as they are.

use std::io::ErrorKind;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::*};
use std::sync::Mutex;

use cac_body_pure::presets as ps;
use cac_body_pure::shared;

pub static ENABLED: AtomicBool = AtomicBool::new(true);
static RELOAD: AtomicBool = AtomicBool::new(true);
/// How many characters' bodies the leads were looked for in (`keep_leads`).
static BODIES: AtomicUsize = AtomicUsize::new(0);
/// One tick at a time.
static TICK: Mutex<()> = Mutex::new(());
/// A larger file is not ours.
const MAX_FILE: usize = 256 * 1024;

fn note(what: &str, detail: &str) {
    crate::log(&format!("body presets: {what} {detail}"));
}

fn write(text: &str) {
    let Some(p) = crate::beside(ps::FILE) else { return note("save_failed", "no folder beside the DLL") };
    let tmp = p.with_extension("tmp");
    match std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &p)) {
        Ok(()) => note("saved", ps::FILE),
        Err(e) => note("save_failed", &e.to_string()),
    }
}

/// The list of the file in `dir`; without one, the older per-character lists joined (`true`: to be written). An
/// unreadable file is an error, never an empty list that the next save would write over it.
fn read(dir: &std::path::Path, sex_of: impl Fn(u64) -> Option<bool>) -> Result<(ps::Loaded, bool), String> {
    match std::fs::read_to_string(dir.join(ps::FILE)) {
        Ok(t) if t.len() < MAX_FILE => return Ok((ps::from_text(&t), false)),
        Ok(t) => return Err(format!("{} is {} bytes", ps::FILE, t.len())),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    let mut old: Vec<(u64, std::path::PathBuf)> = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .filter_map(|f| {
            let f = f.ok()?;
            let name = f.file_name().into_string().ok()?;
            let key = name.strip_prefix(ps::OLD_PREFIX)?.strip_suffix(".txt")?;
            Some((u64::from_str_radix(key, 16).ok()?, f.path()))
        })
        .collect();
    old.sort();
    let mut all = ps::Loaded::default();
    for (key, path) in old {
        let Some(t) = std::fs::read_to_string(path).ok().filter(|t| t.len() < MAX_FILE) else { continue };
        let l = ps::from_text(&t);
        all.refused += l.refused;
        ps::join(&mut all.list, l.list, sex_of(key));
    }
    let any = !all.list.is_empty();
    Ok((all, any))
}

/// Writes the list when it changed since the last write.
fn save_changes() {
    let text = {
        let mut g = ps::lock();
        if !g.enabled || g.rev == g.saved_rev {
            return;
        }
        g.saved_rev = g.rev;
        ps::to_text(&g.list, &g.leads)
    };
    write(&text);
}

/// The leads' own controls go into the file once they were read (only looked for when another body was).
fn keep_leads() {
    let n = shared::lock().bodies.len();
    if BODIES.swap(n, Relaxed) == n {
        return;
    }
    for (key, female) in [(cac_core::LUCIA_KEY, true), (cac_core::JASON_KEY, false)] {
        if let Some(b) = shared::body_of(key) {
            ps::keep_lead(female, &b.base);
        }
    }
}

/// Menu opened: the list is read again from the file.
pub fn reload_on_open() {
    RELOAD.store(true, Relaxed);
}

/// On the game's script thread, every script tick (cheap: the file is touched when the menu opens or the list changed).
pub fn tick() {
    if !ENABLED.load(Relaxed) {
        return;
    }
    let Ok(_one) = TICK.try_lock() else { return };
    keep_leads();
    // an unsaved change is written before the list is read again (Modmee body_presets.inc:12-40)
    save_changes();
    if !RELOAD.swap(false, Relaxed) {
        return;
    }
    let Some(file) = crate::beside(ps::FILE) else { return };
    let Some(dir) = file.parent() else { return };
    let got = read(dir, crate::body_shape::sex_of);
    let mut g = ps::lock();
    g.enabled = got.is_ok();
    match got {
        Ok((l, joined)) => {
            note("read", &format!("presets={} refused_lines={} from_older_files={joined}", l.list.len(), l.refused));
            g.list = l.list;
            g.leads = l.leads;
            g.sel = None;
            g.rev += 1;
            g.saved_rev = if joined { g.rev - 1 } else { g.rev };
            BODIES.store(0, Relaxed);
        }
        Err(e) => note("read_failed", &e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_lists_are_taken_over_once_and_an_unreadable_file_is_no_empty_list() {
        let dir = std::env::temp_dir().join(format!("vw-bodypresets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sex = |k: u64| (k == 1).then_some(true);
        assert_eq!(read(&dir, sex).unwrap(), (ps::Loaded::default(), false), "nothing kept yet");
        for key in ["0000000000000001", "0000000000000002"] {
            std::fs::write(dir.join(format!("{}{key}.txt", ps::OLD_PREFIX)), "preset Preset 1\nsize 1.1\n").unwrap();
        }
        let (l, joined) = read(&dir, sex).unwrap();
        let got: Vec<_> = l.list.iter().map(|p| (p.name.as_str(), p.female)).collect();
        assert!(joined);
        assert_eq!(got, [("Preset 1", Some(true)), ("Preset 1 2", None)]);
        std::fs::write(dir.join(ps::FILE), ps::to_text(&l.list[..1], &l.leads)).unwrap();
        let (l, joined) = read(&dir, sex).unwrap();
        assert_eq!((l.list.len(), joined), (1, false), "the one file is the list now");
        std::fs::write(dir.join(ps::FILE), [0xff, 0xfe, 0xfd]).unwrap();
        assert!(read(&dir, sex).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
