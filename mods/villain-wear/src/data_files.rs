//! The mod's data files and log, the same on every platform: the catalog and its tables (a file beside the mod, else the
//! copy built in), saved looks, measured heights, Protagonist Swap's settings file and `villain-wear.log`. Where the
//! files live is the platform's (`crate::beside`, `crate::beside_read`, `crate::assets_dir`).

use std::io::Write;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;

use cac_core::{BaseTable, Catalog};

use crate::{assets_dir, beside, beside_read};

/// The loaded catalog (tattoo areas, styles and people's pieces applied), for any thread; set once at start.
pub(crate) static CATALOG: OnceLock<std::sync::Arc<Catalog>> = OnceLock::new();
/// Protagonist Swap was loaded beside us this session.
pub(crate) static PROTAG_SWAP_LOADED: AtomicBool = AtomicBool::new(false);
/// A separate mod swaps the leads. We cannot see who it put on, so no look is kept for a lead or put back by itself.
pub(crate) static EXTERNAL_SWAP: AtomicBool = AtomicBool::new(false);

pub(crate) fn external_swap() -> bool {
    EXTERNAL_SWAP.load(std::sync::atomic::Ordering::Relaxed)
}
/// The story cast (`cac_core::story_cast`), read once at start.
pub(crate) static STORY_CAST: OnceLock<cac_core::story_cast::StoryCast> = OnceLock::new();
/// Measured model heights (core `height`, owner 12-11): `villain-wear-heights.tsv`, read at start, added to by the UI
/// thread (`overlay`), written back when it changes. Never trusted: bad lines are skipped.
#[cfg(feature = "testkit")]
pub(crate) static HEIGHTS: std::sync::Mutex<Option<cac_core::height::HeightBook>> = std::sync::Mutex::new(None);
pub(crate) static PEOPLE_PIECES: OnceLock<cac_core::people::PeoplePieces> = OnceLock::new();

pub(crate) const STYLES_FILE: &str = "villain-wear-styles.tsv";
const MAX_CATALOG_BYTES: u64 = 24 * 1024 * 1024;
/// `villain-wear.log` over this size is moved to `villain-wear.log.prev` at the first line of a session.
const LOG_ROTATE_BYTES: u64 = 4 * 1024 * 1024;

/// A config file's text, without a byte order mark.
pub(crate) fn cfg_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned()
}

pub(crate) fn catalog() -> Option<&'static std::sync::Arc<Catalog>> {
    CATALOG.get()
}

pub(crate) fn catalog_category(item: u32) -> Option<String> {
    catalog()?.get(item).map(|it| {
        if it.category == "Underwear" {
            if let Some(p) = crate::probe_logic::underwear_part(&it.name) {
                return p.to_string();
            }
        }
        it.category.clone()
    })
}

pub(crate) fn no_default_var(item: u32) -> Option<u32> {
    catalog().and_then(|c| c.styles().no_default_var(item))
}

pub(crate) fn has_hat_hair(item: u32) -> bool {
    catalog().is_some_and(|c| c.styles().has_hat_hair(item))
}

pub(crate) fn headwear_hair_var(item: u32, hw: cac_core::styles::HeadwearKind) -> Option<u32> {
    catalog().and_then(|c| c.styles().headwear_hair_var(item, hw))
}

pub(crate) fn read_small(path: &Path, max: u64) -> Result<String, String> {
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > max {
        return Err(format!("{len} bytes is over the {max} byte limit"));
    }
    std::fs::read_to_string(path).map_err(|e| e.to_string())
}

/// Model menu "dress as": names the story cast id for the played lead in its settings (`story_` lines of villain-wear-settings.txt), which the built-in
/// Protagonist Swap (`pswap`) reads again every second.
/// Protagonist Swap's file with `lead` (`lucia` / `jason`) as the person of `key` on that person's own body (applies at
/// the save-load under way: a character of the other body worn by a model change, owner 12-16).
pub(crate) fn protag_swap_body_theirs(lead: &str, key: u64) -> Result<(), String> {
    if !PROTAG_SWAP_LOADED.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("Protagonist Swap is not loaded".into());
    }
    builtin_swap_running(crate::pswap::DATA_DIR.get().is_some())?;
    let lead_index = match lead {
        "lucia" => 0,
        "jason" => 1,
        _ => return Err(format!("unknown lead `{lead}`")),
    };
    crate::pswap::settings::set_person_body_theirs(lead_index, key)?;
    crate::player_wear::forget_swapped_hair(lead_index);
    Ok(())
}

/// Err when only the separate Protagonist Swap mod is loaded (the built-in one never started, so our settings writes would do nothing).
pub(crate) fn builtin_swap_running(started: bool) -> Result<(), String> {
    if started {
        Ok(())
    } else {
        Err("the separate Protagonist Swap mod is loaded; pick the character in its own menu".into())
    }
}

#[cfg(test)]
mod swap_tests {
    #[test]
    fn external_swap_only_is_an_error() {
        assert!(super::builtin_swap_running(true).is_ok());
        assert!(super::builtin_swap_running(false).unwrap_err().contains("separate Protagonist Swap mod"));
    }

    #[test]
    fn builtin_tsv_zlib_matches_disk_files() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
        let expected = [
            "catalog-wear.tsv",
            "catalog-models.tsv",
            "catalog-basemesh.tsv",
            "catalog-tattoo-zones.tsv",
            "catalog-tattoo-covers.tsv",
            "catalog-owner-names.tsv",
            "catalog-people.tsv",
            "catalog-people-models.tsv",
            "villain-wear-story-cast.tsv",
            "villain-wear-furry.tsv",
            "villain-wear-fur-palette.tsv",
            "villain-wear-anims.tsv",
            "villain-wear-unavailable.tsv",
            "villain-wear-capture-unwearable.tsv",
            "villain-wear-pack-owners.tsv",
            "villain-wear-heights.tsv",
        ];
        for name in expected {
            let disk = std::fs::read_to_string(dir.join(name)).unwrap_or_else(|e| panic!("read {name}: {e}"));
            let embedded = super::builtin_data(name).unwrap_or_else(|| panic!("missing builtin {name}"));
            assert_eq!(embedded, disk, "builtin-tsv.zlib out of sync with data/{name}");
        }
        assert!(super::builtin_data("villain-wear-bare.tsv").is_some());
    }

    #[test]
    fn natives_bin_zlib_matches_json() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
        let json = std::fs::read_to_string(dir.join("natives.1.0.2.1.json")).expect("read natives json");
        let zbytes = std::fs::read(dir.join("natives.1.0.2.1.bin.zlib")).expect("read natives bin zlib");
        let raw = cac_body_pure::iris_bc7::zlib_inflate_up_to(&zbytes, 4 << 20).expect("inflate natives");
        assert!(raw.len() >= 4);
        let cnt = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
        let mut pos = 4;
        let mut bin_rows: Vec<(u64, u32, String)> = Vec::with_capacity(cnt);
        let mut hashes = Vec::with_capacity(cnt);
        for _ in 0..cnt {
            hashes.push(u64::from_le_bytes(raw[pos..pos + 8].try_into().unwrap()));
            pos += 8;
        }
        let mut rvas = Vec::with_capacity(cnt);
        for _ in 0..cnt {
            rvas.push(u32::from_le_bytes(raw[pos..pos + 4].try_into().unwrap()));
            pos += 4;
        }
        for i in 0..cnt {
            let nl = u16::from_le_bytes([raw[pos], raw[pos + 1]]) as usize;
            pos += 2;
            let name = std::str::from_utf8(&raw[pos..pos + nl]).unwrap().to_owned();
            pos += nl;
            bin_rows.push((hashes[i], rvas[i], name));
        }
        assert_eq!(pos, raw.len());
        let mut json_rows: Vec<(u64, u32, String)> = Vec::new();
        let (mut ch, mut cn, mut cr) = (None, None, None);
        for raw_line in json.lines() {
            let line = raw_line.trim();
            if line.starts_with('{') {
                (ch, cn, cr) = (None, None, None);
            } else if let Some(r) = line.strip_prefix("\"hash\"") {
                ch = r.split('"').nth(1).and_then(|s| s.strip_prefix("0x")).and_then(|s| u64::from_str_radix(s, 16).ok());
            } else if let Some(r) = line.strip_prefix("\"name\"") {
                cn = r.split('"').nth(1).map(str::to_owned);
            } else if let Some(r) = line.strip_prefix("\"rva\"") {
                cr = r.split('"').nth(1).and_then(|s| s.strip_prefix("0x")).and_then(|s| u32::from_str_radix(s, 16).ok());
            } else if line.starts_with('}') {
                if let (Some(h), Some(rva)) = (ch.take(), cr.take()) {
                    json_rows.push((h, rva, cn.take().unwrap_or_default()));
                }
            }
        }
        json_rows.sort_unstable_by_key(|r| r.0);
        assert_eq!(bin_rows, json_rows, "natives.1.0.2.1.bin.zlib out of sync with natives.1.0.2.1.json");
    }
}

/// Dresses the played lead as a story character through Protagonist Swap's settings file (it re-reads the file while
/// the title runs). `id` None = back to the lead itself. Err = why not.
pub(crate) fn protag_swap_dress(id: Option<&str>) -> Result<&'static str, String> {
    use std::sync::atomic::Ordering::Relaxed;
    if !PROTAG_SWAP_LOADED.load(Relaxed) {
        return Err("Protagonist Swap is not loaded".into());
    }
    builtin_swap_running(crate::pswap::DATA_DIR.get().is_some())?;
    let lead = match crate::overlay::edited_lead() {
        Some(cac_core::Gender::Female) => "lucia",
        Some(cac_core::Gender::Male) => "jason",
        _ => return Err("the played lead is not known yet".into()),
    };
    let index = usize::from(lead == "jason");
    crate::pswap::settings::set_by_id(index, id.unwrap_or(lead))?;
    crate::player_wear::forget_swapped_hair(index);
    Ok(lead)
}

fn builtin_tsvs() -> &'static [(String, String)] {
    static CACHE: OnceLock<Vec<(String, String)>> = OnceLock::new();
    CACHE.get_or_init(|| {
        const RAW_MAX: usize = 8 << 20;
        static PACK: &[u8] = include_bytes!("../data/builtin-tsv.zlib");
        let Some(raw) = cac_body_pure::iris_bc7::zlib_inflate_up_to(PACK, RAW_MAX) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(16);
        let mut pos = 0usize;
        while pos + 2 <= raw.len() {
            let nlen = u16::from_le_bytes([raw[pos], raw[pos + 1]]) as usize;
            pos += 2;
            if pos + nlen + 4 > raw.len() {
                break;
            }
            let Ok(name) = std::str::from_utf8(&raw[pos..pos + nlen]) else {
                break;
            };
            pos += nlen;
            let blen = u32::from_le_bytes([raw[pos], raw[pos + 1], raw[pos + 2], raw[pos + 3]]) as usize;
            pos += 4;
            if pos + blen > raw.len() {
                break;
            }
            let Ok(body) = std::str::from_utf8(&raw[pos..pos + blen]) else {
                break;
            };
            pos += blen;
            out.push((name.to_owned(), body.to_owned()));
        }
        out
    })
}

pub(crate) fn builtin_data(name: &str) -> Option<&'static str> {
    if name == "villain-wear-bare.tsv" {
        return Some(cac_core::bare::TEXT);
    }
    builtin_tsvs().iter().find(|(n, _)| n == name).map(|(_, b)| b.as_str())
}

/// Reads `name` from `data_dir`, then `mod_dir`, falling back to the embedded copy so
/// Villain Wear works out of the box with zero external files on disk.
pub(crate) fn read_data_or_builtin(name: &str, max: u64) -> Option<String> {
    let builtin = builtin_data(name);
    if let Some(path) = beside_read(name) {
        if path.exists() {
            if let Ok(text) = read_small(&path, max) {
                // a shorter copy is taken for an older shipped one (data folders keep those): the built-in is newer
                if builtin.is_none_or(|b| text.len() >= b.len()) {
                    return Some(text);
                }
                log(&format!("{name}: {} is shorter than the built-in copy, the built-in is used", path.display()));
            }
        }
    }
    if name == STYLES_FILE {
        const STYLES_MAX: usize = 16 << 20;
        static STYLES_ZLIB: &[u8] = include_bytes!("../data/villain-wear-styles.tsv.zlib");
        // a cap, not the exact size: the table grows whenever items are added (an exact size refused it after b1308f064)
        if let Some(raw) = cac_body_pure::iris_bc7::zlib_inflate_up_to(STYLES_ZLIB, STYLES_MAX) {
            if let Ok(text) = String::from_utf8(raw) {
                return Some(text);
            }
        }
    }
    builtin_data(name).map(str::to_owned)
}

/// A data file: `None` when there is none on disk and none built in, else its text or why it was not read
/// (size-capped). A copy on disk shorter than the built-in one is an older shipped copy: the built-in is newer.
pub(crate) fn read_beside(name: &str, max: u64) -> Option<Result<String, String>> {
    let builtin = builtin_data(name);
    if let Some(path) = beside_read(name).filter(|p| p.exists()) {
        match read_small(&path, max) {
            Ok(text) if builtin.is_none_or(|b| text.len() >= b.len()) => return Some(Ok(text)),
            Ok(_) => {}
            Err(e) if builtin.is_none() => return Some(Err(e)),
            Err(_) => {}
        }
    }
    builtin.map(|s| Ok(s.to_owned()))
}

/// Replaces a file through a temporary file and a rename (a reader never sees half of it).
pub(crate) fn write_beside_atomic(name: &str, text: &str) -> bool {
    let Some(path) = beside(name) else { return false };
    let tmp = path.with_file_name(format!("{name}.new"));
    std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, &path).is_ok()
}

const RENDER_FILE: &str = "villain-wear-render.txt";

/// `mesh_patch_logic::fnv64` of every default settings file up to 0.2.4-beta.4: `face_sculpt = off` (0.2.2-beta.4 and
/// older) or `jiggle = off`. The file in the data folder wins over newer defaults, so its owner kept hidden sliders.
const OLD_RENDER_DEFAULTS: [u64; 15] = [
    0x4d02_90fe_5932_9222,
    0x66de_8c21_1db0_e755,
    0x75f5_cc6a_4c26_513c,
    0xae54_11ec_1f01_a942,
    0xafca_ce00_a788_28b1,
    0xef21_25ce_7a73_4d6f,
    0xf296_ce69_f3b5_e1d9,
    0x281e_2dc8_4bc9_d8c3,
    0x2ba8_e8cd_7d86_b8f6,
    0x2dd0_aaf6_24fe_af64,
    0x3760_f337_bff0_57cb,
    0x6e19_d2cf_411d_f678,
    0xdb40_2437_887c_ffef,
    0xdcc4_e28e_0835_4d80,
    0xef81_23e4_fd93_6c71,
];

/// Writes today's settings where there are none, or where the file is an old version's default that nobody changed.
pub(crate) fn seed_render_config(dir: &Path, text: &str) {
    let path = dir.join(RENDER_FILE);
    let old = std::fs::read(&path).is_ok_and(|b| OLD_RENDER_DEFAULTS.contains(&crate::mesh_patch_logic::fnv64(&b)));
    if path.exists() && !old {
        return;
    }
    // beside it first, so a failure leaves the old file whole
    let tmp = path.with_extension("txt.new");
    match std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &path)) {
        Ok(()) => crate::log(&format!("{} {RENDER_FILE} from release defaults", if old { "replaced an unchanged old" } else { "created default" })),
        Err(e) => crate::log(&format!("could not write {RENDER_FILE}: {e}")),
    }
}

pub(crate) fn append_beside(name: &str, lines: &[String]) {
    let Some(path) = beside(name) else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        for l in lines {
            let _ = writeln!(f, "{}", redact_paths(l));
        }
        let _ = f.flush();
    }
}

/// Logs are shared in bug reports (owner 12-19): no user names and no folder layout. Every absolute path in a line is
/// cut to its last two parts after `.../`, never a user name (`Z:\\home\\bob\\Games\\x\\bin\\mods\\nsfwear.dll` -> `.../mods/nsfwear.dll`);
/// a path is a run of non-space characters that starts with `/`, `\\` or a drive letter and holds at least two
/// separators. Relative names are left alone.
pub(crate) fn redact_paths(line: &str) -> std::borrow::Cow<'_, str> {
    let b = line.as_bytes();
    let starts = |i: usize| {
        let at_word = i == 0 || matches!(b[i - 1], b' ' | b'\t' | b'(' | b'[' | b'=' | b'"' | b'\'' | b',' | b':' | b'<');
        at_word
            && (matches!(b[i], b'/' | b'\\')
                || (b[i].is_ascii_alphabetic() && b.get(i + 1) == Some(&b':') && matches!(b.get(i + 2), Some(b'/' | b'\\'))))
    };
    let mut out = String::new();
    let (mut i, mut last) = (0, 0);
    while i < b.len() {
        if !starts(i) {
            i += 1;
            continue;
        }
        let end = b[i..].iter().position(|c| matches!(c, b' ' | b'\t' | b')' | b']' | b'"' | b'\'' | b',' | b';')).map_or(b.len(), |n| i + n);
        let seg = &line[i..end];
        let parts: Vec<&str> = seg.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
        let seps = seg.bytes().filter(|c| matches!(c, b'/' | b'\\')).count();
        if seps >= 2 && parts.len() >= 2 && !seg.starts_with("//") {
            // a kept part right after home / Users is a user name: dropped too
            let user_dir = |k: usize| k > 0 && ["home", "users"].iter().any(|u| parts[k - 1].eq_ignore_ascii_case(u));
            let kept: Vec<&str> = (parts.len() - 2..parts.len()).filter(|&k| !user_dir(k)).map(|k| parts[k]).collect();
            out.push_str(&line[last..i]);
            out.push_str(".../");
            out.push_str(&kept.join("/"));
            last = end;
        }
        i = end.max(i + 1);
    }
    if last == 0 {
        return std::borrow::Cow::Borrowed(line);
    }
    out.push_str(&line[last..]);
    std::borrow::Cow::Owned(out)
}

/// A line in `villain-wear.log` (and the platform's own log, and the in-mod test suite when it runs).
pub(crate) fn log(line: &str) {
    let line = &redact_paths(line);
    crate::capture::test_log(line);
    crate::platform::host_log(line);
    let mut text = format!("{}  {line}", crate::local_timestamp());
    // the file is written by its own thread: a game-thread hook that logs never waits on a file open (a Windows
    // virus scan can make that milliseconds); without the thread the line is written here as before
    if let Some(tx) = LOG_TX.get_or_init(start_log_writer) {
        match tx.send(text) {
            Ok(()) => return,
            Err(back) => text = back.0,
        }
    }
    write_log_lines(&[text]);
}

static LOG_TX: OnceLock<Option<std::sync::mpsc::Sender<String>>> = OnceLock::new();

/// The `villain-wear.log` writer: lines that arrive together go out in one open and write.
fn start_log_writer() -> Option<std::sync::mpsc::Sender<String>> {
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::Builder::new()
        .name("villain-wear-log".into())
        .spawn(move || {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                while let Ok(first) = rx.recv() {
                    let mut batch = vec![first];
                    while let Ok(more) = rx.try_recv() {
                        batch.push(more);
                    }
                    write_log_lines(&batch);
                }
            }));
        })
        .ok()
        .map(|_| tx)
}

/// Appends already stamped lines to `villain-wear.log` (rotated once a session past `LOG_ROTATE_BYTES`), else to the
/// temp folder.
fn write_log_lines(lines: &[String]) {
    let primary = beside("villain-wear.log");
    static LOG_ROTATED: OnceLock<()> = OnceLock::new();
    if let Some(ref file) = primary {
        LOG_ROTATED.get_or_init(|| {
            if std::fs::metadata(file).is_ok_and(|m| m.len() > LOG_ROTATE_BYTES) {
                if let Some(prev) = beside("villain-wear.log.prev") {
                    let _ = std::fs::rename(file, prev);
                }
            }
        });
    }
    let open = primary
        .as_ref()
        .and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok())
        .or_else(|| {
            let fb = std::env::temp_dir().join("villain-wear.log");
            std::fs::OpenOptions::new().create(true).append(true).open(fb).ok()
        });
    if let Some(mut f) = open {
        for l in lines {
            let _ = writeln!(f, "{l}");
        }
    }
}

/// Adds measures; writes the file (through a temporary file) when anything changed. Returns how many changed.
#[cfg(feature = "testkit")]
pub(crate) fn add_heights(measures: &[(u64, f32)]) -> usize {
    if measures.is_empty() {
        return 0;
    }
    let Ok(mut g) = HEIGHTS.lock() else { return 0 };
    let b = g.get_or_insert_with(|| {
        let b = read_data_or_builtin(cac_core::height::FILE, 4 * 1024 * 1024)
            .map(|t| cac_core::height::HeightBook::parse(&t))
            .unwrap_or_default();
        log(&format!("{}: {} measured models ({} lines skipped)", cac_core::height::FILE, b.len(), b.skipped));
        b
    });
    let n = measures.iter().filter(|(m, f)| b.set(*m, *f)).count();
    if n > 0 {
        if let Some(path) = beside(cac_core::height::FILE) {
            let tmp = path.with_extension("tsv.tmp");
            let ok = std::fs::write(&tmp, b.serialize()).and_then(|_| std::fs::rename(&tmp, &path));
            if let Err(e) = ok {
                log(&format!("{}: not written ({e})", cac_core::height::FILE));
            }
        }
    }
    n
}

pub(crate) fn load_catalog() -> Catalog {
    // the styles table (2.5 MB inflated, the largest parse) is read on its own thread while the rest loads
    let styles_job = std::thread::Builder::new().name("villain-wear-styles".into()).spawn(|| {
        let styles_text = assets_dir()
            .and_then(|root| read_small(&root.join(STYLES_FILE), MAX_CATALOG_BYTES).ok())
            .or_else(|| read_data_or_builtin(STYLES_FILE, MAX_CATALOG_BYTES));
        styles_text.and_then(|text| cac_core::StyleTable::from_tsv(&text).ok())
    });
    let mut all = Catalog::new();
    for name in ["catalog-wear.tsv"] {
        if let Some(text) = read_data_or_builtin(name, MAX_CATALOG_BYTES) {
            match Catalog::from_tsv(&text) {
                Ok(c) => {
                    log(&format!("{name}: {} items", c.len()));
                    all.merge(c);
                }
                Err(e) => {
                    log(&format!("{name}: PARSE ERROR line {}: {}", e.line, e.what));
                }
            }
        }
    }
    if let Some(text) = read_data_or_builtin(cac_core::people::PIECES_FILE, MAX_CATALOG_BYTES) {
        // "People's Pieces" go under the worn slot the game's sweep found (people_slots.rs); the rest stay out
        let slots = read_data_or_builtin(cac_core::people::SLOTS_FILE, MAX_CATALOG_BYTES)
            .map(|t| cac_core::people::parse_slots(&t))
            .unwrap_or_default();
        if let Ok(p) = cac_core::people::load_pieces_slotted(&text, &slots, &mut all) {
            log(&format!(
                "{}: {} pieces, {} by worn slot ({} slot rows), {} unsorted",
                cac_core::people::PIECES_FILE,
                p.len(),
                p.slotted,
                slots.len(),
                p.unsorted.len()
            ));
            let _ = PEOPLE_PIECES.set(p);
        }
    }
    if let Some(text) = read_data_or_builtin("catalog-basemesh.tsv", MAX_CATALOG_BYTES) {
        if let Ok(t) = BaseTable::from_tsv(&text) {
            all.set_bases(t);
        }
    }
    let styles = styles_job.ok().and_then(|j| j.join().ok()).flatten();
    if let Some(t) = styles {
        log(&format!("{STYLES_FILE}: {} styled items", t.len()));
        all.set_styles(t);
    }
    if let Some(text) = read_data_or_builtin("catalog-tattoo-zones.tsv", MAX_CATALOG_BYTES) {
        let _ = all.set_tattoo_zones(&text);
    }
    if let Some(text) = read_data_or_builtin("catalog-tattoo-covers.tsv", MAX_CATALOG_BYTES) {
        let _ = all.set_tattoo_covers(&text);
    }
    if let Some(text) = read_data_or_builtin("catalog-owner-names.tsv", MAX_CATALOG_BYTES) {
        let _ = all.set_owner_names(&text);
    }
    let fur = crate::characters::fur_list();
    let _ = all.set_unisex(&fur);
    let _ = crate::probe_logic::FUR_ITEMS.set(fur);
    if crate::garment_studio_logic::enabled_now() {
        // the Garment Studio's kits: a card each in the donor's category, for the kit's body (`add_items_logic`)
        let (plan, warn) = crate::garment_studio_logic::garment_plan();
        for w in warn.iter().take(8) {
            log(&format!("garment kits: {w}"));
        }
        let cards: Vec<_> = plan.iter().filter_map(|g| crate::add_items_logic::garment_card(g, all.get(g.spec.donor).map(|d| d.category.as_str()))).collect();
        let n = cards.into_iter().filter(|c| all.add(c.clone())).count();
        log(&format!("garment kits: {n} wardrobe card(s)"));
    }
    if cac_core::addon::is_present() {
        cac_core::addon::add_to_catalog(&mut all);
        log(&format!(
            "addon: external extension tab '{}' loaded into catalog (active={})",
            cac_core::addon::tab_label().unwrap_or_default(),
            cac_core::addon::is_loaded()
        ));
    }
    log(&format!("catalog: {} items in {} categories", all.len(), all.categories().len()));
    all
}

#[cfg(test)]
mod redact_tests {
    use super::redact_paths;

    #[test]
    fn user_folders_never_reach_the_log() {
        assert_eq!(
            redact_paths(r"loaded as villain-wear.dll; host Z:\home\bob\Games\lmb\bin\larp.exe (pid 572)"),
            "loaded as villain-wear.dll; host .../bin/larp.exe (pid 572)"
        );
        assert_eq!(
            redact_paths("fur_copies: 8 models from /home/maxs/.local/share/PengVIn/mods/villain-wear/villain-wear-furcopies, hooks placed"),
            "fur_copies: 8 models from .../villain-wear/villain-wear-furcopies, hooks placed"
        );
        assert_eq!(redact_paths(r"C:\Users\Ann\x.log"), ".../x.log");
        assert_eq!(redact_paths("dir=/home/ann/"), "dir=.../home");
        assert_eq!(redact_paths("\"/Users/ann/Games/x\""), "\".../Games/x\"");
    }

    #[test]
    fn other_text_is_left_alone() {
        for l in ["15:10:37.343  problem: takeover_lost ped=0x14a892ac0", "key=c09d9731:44e21c90 ratio 3/4", "a/b/c relative", "x /y"] {
            assert_eq!(redact_paths(l), l);
        }
    }
}
