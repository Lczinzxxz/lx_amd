//! Villain-Voice discovery and live INI pack switcher for the Voice tab.
//!
//! Discovers a sibling `VillainVoice` (or `villain-voice`) folder under `<mods>/`, scans its
//! `voice_packs/` directory for pack folders / `.vpack` archives, reads `active_pack` from its
//! live-reloading INI (`libvillain_voice.ini` or `villain_voice.ini`), and writes back user picks
//! cleanly without disturbing comments or other keys (Villain-Voice hot-reloads every ~1 s).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

struct VoiceHost {
    dir: PathBuf,
    ini_files: Vec<PathBuf>,
    packs_dir: PathBuf,
    last_scan: Instant,
}

static HOST: Mutex<Option<VoiceHost>> = Mutex::new(None);
const RESCAN_INTERVAL: Duration = Duration::from_secs(2);

fn looks_like_voice_dir(dir: &Path) -> bool {
    dir.join("libvillain_voice.ini").is_file()
        || dir.join("villain_voice.ini").is_file()
        || dir.join("libvillain_voice.so").is_file()
        || dir.join("villain_voice.dll").is_file()
}

fn find_voice_dir(mod_dir: Option<&Path>, data_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(m) = mod_dir {
        if looks_like_voice_dir(m) {
            return Some(m.to_path_buf());
        }
    }
    let mut roots = Vec::new();
    if let Some(m) = mod_dir {
        if let Some(p) = m.parent() {
            roots.push(p.to_path_buf());
        }
    }
    if let Some(d) = data_dir {
        if let Some(p) = d.parent().and_then(|p| p.parent()).and_then(|p| p.parent()) {
            if !roots.iter().any(|r| r == p) {
                roots.push(p.to_path_buf());
            }
        }
    }
    for root in &roots {
        for name in ["VillainVoice", "villain-voice", "villain_voice"] {
            let cand = root.join(name);
            if cand.is_dir() && looks_like_voice_dir(&cand) {
                return Some(cand);
            }
        }
        if let Ok(rd) = fs::read_dir(root) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.is_dir() && looks_like_voice_dir(&p) {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn ini_paths(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for name in ["libvillain_voice.ini", "villain_voice.ini"] {
        let p = dir.join(name);
        if p.is_file() {
            out.push(p);
        }
    }
    if out.is_empty() {
        out.push(dir.join("libvillain_voice.ini"));
    }
    out
}

fn parse_ini_key<'a>(text: &'a str, key_want: &str) -> Option<&'a str> {
    for raw in text.lines() {
        let line = raw.trim_start_matches('\u{feff}').split(['#', ';']).next()?.trim();
        let Some((k, v)) = line.split_once('=') else { continue };
        if k.trim().eq_ignore_ascii_case(key_want) {
            let val = v.trim();
            if !val.is_empty() {
                return Some(val);
            }
        }
    }
    None
}

fn rewrite_active_pack(text: &str, pack: &str) -> String {
    let mut out = String::with_capacity(text.len() + 32);
    let mut replaced = false;
    for raw in text.lines() {
        let stripped = raw.trim_start_matches('\u{feff}');
        let code = stripped.split(['#', ';']).next().unwrap_or("").trim();
        let is_active = code
            .split_once('=')
            .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("active_pack"));
        if is_active && !replaced {
            out.push_str("active_pack = ");
            out.push_str(pack);
            out.push('\n');
            replaced = true;
        } else {
            out.push_str(raw);
            out.push('\n');
        }
    }
    if !replaced {
        out.push_str("active_pack = ");
        out.push_str(pack);
        out.push('\n');
    }
    out
}

fn scan_packs(packs_dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    if let Ok(rd) = fs::read_dir(packs_dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                    if !name.starts_with('.') && !name.eq_ignore_ascii_case("default") {
                        found.push(name.to_string());
                    }
                }
            } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("vpack")) {
                if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                    if !stem.starts_with('.') && !stem.eq_ignore_ascii_case("default") {
                        found.push(stem.to_string());
                    }
                }
            }
        }
    }
    found.sort_by_key(|s| s.to_ascii_lowercase());
    found.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    let mut packs = Vec::with_capacity(found.len() + 1);
    packs.push("default".to_string());
    packs.extend(found);
    packs
}

fn refresh(h: &mut VoiceHost) {
    let text = h.ini_files.iter().find_map(|p| fs::read_to_string(p).ok()).unwrap_or_default();
    let active_raw = parse_ini_key(&text, "active_pack").unwrap_or("default");
    let active = if active_raw.eq_ignore_ascii_case("none") || active_raw.eq_ignore_ascii_case("off") {
        "default".to_string()
    } else {
        active_raw.to_string()
    };
    if let Some(pd) = parse_ini_key(&text, "packs_dir") {
        let p = Path::new(pd);
        h.packs_dir = if p.is_absolute() { p.to_path_buf() } else { h.dir.join(p) };
    }
    let mut packs = scan_packs(&h.packs_dir);
    if !packs.iter().any(|p| p.eq_ignore_ascii_case(&active)) {
        packs.push(active.clone());
    }
    let ini_name = h
        .ini_files
        .first()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("libvillain_voice.ini");
    let status = format!("VillainVoice ({ini_name}) — reloads live in ~1 s");
    cac_core::voice::publish(true, packs, active, status);
    h.last_scan = Instant::now();
}

pub fn init(mod_dir: Option<&Path>, data_dir: Option<&Path>) {
    let Some(dir) = find_voice_dir(mod_dir, data_dir) else {
        cac_core::voice::publish(false, Vec::new(), "default".into(), String::new());
        return;
    };
    let ini_files = ini_paths(&dir);
    let packs_dir = dir.join("voice_packs");
    let mut host = VoiceHost {
        dir: dir.clone(),
        ini_files,
        packs_dir,
        last_scan: Instant::now() - RESCAN_INTERVAL,
    };
    refresh(&mut host);
    let count = cac_core::voice::snapshot().0.packs.len().saturating_sub(1);
    crate::log(&format!(
        "voice_mod: found VillainVoice at {} ({count} pack(s), active={})",
        dir.display(),
        cac_core::voice::snapshot().0.active
    ));
    if let Ok(mut g) = HOST.lock() {
        *g = Some(host);
    }
}

pub fn menu_tick(on_voice_tab: bool) {
    let Ok(mut g) = HOST.try_lock() else { return };
    let Some(h) = g.as_mut() else { return };
    if let Some(pick) = cac_core::voice::take_pending() {
        let mut wrote = 0usize;
        for path in &h.ini_files {
            let cur = fs::read_to_string(path).unwrap_or_default();
            let next = rewrite_active_pack(&cur, &pick);
            let tmp = path.with_extension("ini.tmp");
            if fs::write(&tmp, &next).is_ok() && fs::rename(&tmp, path).is_ok() {
                wrote += 1;
            } else if fs::write(path, &next).is_ok() {
                wrote += 1;
            }
        }
        crate::log(&format!("voice_mod: active_pack -> {pick} (wrote {wrote} ini file(s))"));
        refresh(h);
        return;
    }
    if cac_core::voice::take_rescan() || (on_voice_tab && h.last_scan.elapsed() >= RESCAN_INTERVAL) {
        refresh(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrite_active_pack_preserves_comments_and_other_keys() {
        let ini = "# comment\nactive_pack = vicki\npacks_dir = voice_packs\nlog_adat_reads = true\n";
        let out = rewrite_active_pack(ini, "default");
        assert!(out.contains("# comment\n"));
        assert!(out.contains("active_pack = default\n"));
        assert!(out.contains("packs_dir = voice_packs\n"));
        assert!(out.contains("log_adat_reads = true\n"));
        assert_eq!(parse_ini_key(&out, "active_pack"), Some("default"));
    }

    #[test]
    fn rewrite_active_pack_appends_when_missing() {
        let ini = "packs_dir = voice_packs\n";
        let out = rewrite_active_pack(ini, "mandy");
        assert_eq!(parse_ini_key(&out, "active_pack"), Some("mandy"));
    }
}
