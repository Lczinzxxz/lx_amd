//! Per-profile achievements catalog, persistence, XSAPI v2 JSON responder, in-game toast queue,
//! and unlock audio hook.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pengvin_core::hud::{Toast, ToastView};
use serde::{Deserialize, Serialize};

pub const DEFAULT_TITLE_ID: u32 = 0x7952_987A;
pub const DEFAULT_SCID: &str = "00000000-0000-0000-0000-00007952987a";

const FILE_NAME: &str = "achievements.json";
const CATALOG_FILE_NAME: &str = "achievements_catalog.json";

/// Toast lifecycle timings: slide-in, hold (with shrinking bar), slide-out.
const TOAST_IN: Duration = Duration::from_millis(350);
const TOAST_HOLD: Duration = Duration::from_millis(5000);
const TOAST_OUT: Duration = Duration::from_millis(550);
const TOAST_TOTAL: Duration = Duration::from_millis(5900);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AchievementDef {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub locked_description: String,
    #[serde(default = "default_gamerscore")]
    pub gamerscore: u32,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

fn default_gamerscore() -> u32 {
    15
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AchievementProgress {
    #[serde(default)]
    pub unlocked: bool,
    /// Unix timestamp in seconds when unlocked (`0` when locked).
    #[serde(default)]
    pub unlocked_at: i64,
    /// Progress percentage (`0..=100`).
    #[serde(default)]
    pub progress: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct ProfileFile {
    #[serde(default)]
    entries: BTreeMap<String, AchievementProgress>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct StoreFile {
    #[serde(default)]
    profiles: BTreeMap<String, ProfileFile>,
    #[serde(default)]
    discovered: BTreeMap<String, AchievementDef>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AchievementView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub locked_description: String,
    pub gamerscore: u32,
    pub hidden: bool,
    pub icon: Option<String>,
    pub unlocked: bool,
    pub unlocked_at: i64,
    pub progress: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AchievementSummary {
    pub unlocked: usize,
    pub total: usize,
    pub gamerscore_unlocked: u32,
    pub gamerscore_total: u32,
}

impl AchievementSummary {
    pub fn percent(self) -> u32 {
        (self.unlocked * 100).checked_div(self.total).unwrap_or(0) as u32
    }
}

struct ToastEntry {
    content: Arc<Toast>,
    shown_at: Option<Instant>,
}

static ACTIVE_PROFILE: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new("default".into()));
static TOAST_QUEUE: LazyLock<Mutex<VecDeque<ToastEntry>>> = LazyLock::new(Mutex::default);
static ON_UNLOCK: OnceLock<fn()> = OnceLock::new();
static POPUPS: AtomicBool = AtomicBool::new(true);

pub fn on_unlock(hook: fn()) {
    let _ = ON_UNLOCK.set(hook);
}

/// Off, an unlock is saved without a toast, and so without its chime.
pub fn set_popups(on: bool) {
    POPUPS.store(on, Ordering::Relaxed);
}

pub fn set_active_profile(profile: Option<&str>) {
    let key = profile_key(profile).to_owned();
    *ACTIVE_PROFILE.lock().unwrap_or_else(|e| e.into_inner()) = key;
}

fn active_profile() -> String {
    ACTIVE_PROFILE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn profile_key(profile: Option<&str>) -> &str {
    profile.filter(|p| !p.is_empty()).unwrap_or("default")
}

fn store_path() -> PathBuf {
    pengvin_core::paths::state_home().join(FILE_NAME)
}

pub fn catalog_path() -> PathBuf {
    pengvin_core::paths::state_home().join(CATALOG_FILE_NAME)
}

pub fn icons_dir() -> PathBuf {
    pengvin_core::paths::state_home().join("achievement_icons")
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Formats a Unix timestamp (UTC) as `"YYYY-MM-DD HH:MM"` (or empty when `<= 0`).
pub fn format_timestamp(unix_secs: i64) -> String {
    if unix_secs <= 0 {
        return String::new();
    }
    let days = unix_secs.div_euclid(86_400);
    let secs_of_day = unix_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let (year, month, day) = civil_from_days(days);
    let month_name = match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    };
    format!("{month_name} {day}, {year} · {hour:02}:{minute:02} UTC")
}

/// Formats a Unix timestamp as ISO-8601 UTC (`"YYYY-MM-DDTHH:MM:SSZ"`) for XSAPI responses.
fn format_iso8601(unix_secs: i64) -> String {
    if unix_secs <= 0 {
        return "0001-01-01T00:00:00Z".into();
    }
    let days = unix_secs.div_euclid(86_400);
    let secs_of_day = unix_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Howard Hinnant's civil-from-days algorithm (days since 1970-01-01).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

/// Offline fan-made catalog. Local metadata and synced artwork take precedence.
fn builtin_catalog() -> Vec<AchievementDef> {
    let mut defs: Vec<AchievementDef> = serde_json::from_str(include_str!(
        "../assets/achievements/catalog.json"
    )).expect("bundled achievement catalog must be valid");
    for def in &mut defs {
        def.icon = Some(format!("builtin-achievement:{}", def.id));
    }
    defs
}

/// Returns the bundled PNG for an offline catalog icon.
fn builtin_icon_bytes(id: &str) -> Option<&'static [u8]> {
    match id {
        "1" => Some(include_bytes!("../assets/achievements/icons/1.png")),
        "2" => Some(include_bytes!("../assets/achievements/icons/2.png")),
        "3" => Some(include_bytes!("../assets/achievements/icons/3.png")),
        "4" => Some(include_bytes!("../assets/achievements/icons/4.png")),
        "5" => Some(include_bytes!("../assets/achievements/icons/5.png")),
        "6" => Some(include_bytes!("../assets/achievements/icons/6.png")),
        "7" => Some(include_bytes!("../assets/achievements/icons/7.png")),
        "8" => Some(include_bytes!("../assets/achievements/icons/8.png")),
        "9" => Some(include_bytes!("../assets/achievements/icons/9.png")),
        "10" => Some(include_bytes!("../assets/achievements/icons/10.png")),
        "11" => Some(include_bytes!("../assets/achievements/icons/11.png")),
        "12" => Some(include_bytes!("../assets/achievements/icons/12.png")),
        "13" => Some(include_bytes!("../assets/achievements/icons/13.png")),
        "14" => Some(include_bytes!("../assets/achievements/icons/14.png")),
        "15" => Some(include_bytes!("../assets/achievements/icons/15.png")),
        "16" => Some(include_bytes!("../assets/achievements/icons/16.png")),
        "17" => Some(include_bytes!("../assets/achievements/icons/17.png")),
        "18" => Some(include_bytes!("../assets/achievements/icons/18.png")),
        "19" => Some(include_bytes!("../assets/achievements/icons/19.png")),
        "20" => Some(include_bytes!("../assets/achievements/icons/20.png")),
        "21" => Some(include_bytes!("../assets/achievements/icons/21.png")),
        "22" => Some(include_bytes!("../assets/achievements/icons/22.png")),
        "23" => Some(include_bytes!("../assets/achievements/icons/23.png")),
        "24" => Some(include_bytes!("../assets/achievements/icons/24.png")),
        "25" => Some(include_bytes!("../assets/achievements/icons/25.png")),
        "26" => Some(include_bytes!("../assets/achievements/icons/26.png")),
        "27" => Some(include_bytes!("../assets/achievements/icons/27.png")),
        "28" => Some(include_bytes!("../assets/achievements/icons/28.png")),
        "29" => Some(include_bytes!("../assets/achievements/icons/29.png")),
        "30" => Some(include_bytes!("../assets/achievements/icons/30.png")),
        "31" => Some(include_bytes!("../assets/achievements/icons/31.png")),
        "32" => Some(include_bytes!("../assets/achievements/icons/32.png")),
        "33" => Some(include_bytes!("../assets/achievements/icons/33.png")),
        "34" => Some(include_bytes!("../assets/achievements/icons/34.png")),
        "35" => Some(include_bytes!("../assets/achievements/icons/35.png")),
        "36" => Some(include_bytes!("../assets/achievements/icons/36.png")),
        "37" => Some(include_bytes!("../assets/achievements/icons/37.png")),
        "38" => Some(include_bytes!("../assets/achievements/icons/38.png")),
        "39" => Some(include_bytes!("../assets/achievements/icons/39.png")),
        "40" => Some(include_bytes!("../assets/achievements/icons/40.png")),
        "41" => Some(include_bytes!("../assets/achievements/icons/41.png")),
        "42" => Some(include_bytes!("../assets/achievements/icons/42.png")),
        "43" => Some(include_bytes!("../assets/achievements/icons/43.png")),
        "44" => Some(include_bytes!("../assets/achievements/icons/44.png")),
        "45" => Some(include_bytes!("../assets/achievements/icons/45.png")),
        "46" => Some(include_bytes!("../assets/achievements/icons/46.png")),
        "47" => Some(include_bytes!("../assets/achievements/icons/47.png")),
        "48" => Some(include_bytes!("../assets/achievements/icons/48.png")),
        "49" => Some(include_bytes!("../assets/achievements/icons/49.png")),
        "50" => Some(include_bytes!("../assets/achievements/icons/50.png")),
        "51" => Some(include_bytes!("../assets/achievements/icons/51.png")),
        "52" => Some(include_bytes!("../assets/achievements/icons/52.png")),
        "53" => Some(include_bytes!("../assets/achievements/icons/53.png")),
        "54" => Some(include_bytes!("../assets/achievements/icons/54.png")),
        "1000" => Some(include_bytes!("../assets/achievements/icons/1000.png")),
        _ => None,
    }
}

/// The launcher and the in-game badge use the same fallback when a synced file disappears.
pub fn load_icon(id: &str, icon: &str) -> Option<image::DynamicImage> {
    if !icon.starts_with("builtin-achievement:")
        && let Some(image) = image::ImageReader::open(icon)
            .ok()
            .and_then(|reader| reader.with_guessed_format().ok())
            .and_then(|reader| reader.decode().ok())
    {
        return Some(image);
    }
    image::load_from_memory(builtin_icon_bytes(id)?).ok()
}

fn load_catalog_from(path: &Path) -> BTreeMap<String, AchievementDef> {
    let mut map: BTreeMap<_, _> = builtin_catalog()
        .into_iter()
        .map(|def| (def.id.clone(), def))
        .collect();
    if let Ok(text) = std::fs::read_to_string(path)
        && let Ok(custom) = serde_json::from_str::<Vec<AchievementDef>>(&text)
        && custom
            .iter()
            .any(|d| !d.name.trim().is_empty() && d.name != format!("Achievement #{}", d.id))
    {
        for mut def in custom {
            if def.icon.is_none() && builtin_icon_bytes(&def.id).is_some() {
                def.icon = Some(format!("builtin-achievement:{}", def.id));
            }
            map.insert(def.id.clone(), def);
        }
    }
    map
}

/// Atomically writes `defs` to the local catalog path in state storage.
pub fn save_catalog_to(path: &Path, defs: &[AchievementDef]) -> std::io::Result<()> {
    let _lock = acquire_lock(path)?;
    write_json_atomic(path, defs)
}

/// Reads the hex `<TitleId>` element from a local title manifest (`MicrosoftGame.Config` or `microsoft_gameconfig.bin`).
pub fn detect_title_id(game_dir: &Path) -> Option<u32> {
    if let Ok(text) = std::fs::read_to_string(game_dir.join("MicrosoftGame.Config"))
        && let Some(id) = parse_title_id_xml(&text)
    {
        return Some(id);
    }
    if let Ok(bytes) = std::fs::read(game_dir.join("microsoft_gameconfig.bin")) {
        let utf8 = String::from_utf8_lossy(&bytes);
        if let Some(id) = parse_title_id_xml(&utf8) {
            return Some(id);
        }
        if bytes.len() >= 2 {
            let (pairs, _) = bytes.as_chunks::<2>();
            let units: Vec<u16> = pairs
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            let utf16 = String::from_utf16_lossy(&units);
            if let Some(id) = parse_title_id_xml(&utf16) {
                return Some(id);
            }
        }
    }
    None
}

fn parse_title_id_xml(text: &str) -> Option<u32> {
    let lower = text.to_ascii_lowercase();
    let start_tag = lower.find("<titleid>")?;
    let after_open = start_tag + "<titleid>".len();
    let end_rel = lower[after_open..].find("</titleid>")?;
    let raw = text[after_open..after_open + end_rel].trim();
    let hex = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")).unwrap_or(raw);
    u32::from_str_radix(hex, 16).ok()
}

fn acquire_lock(path: &Path) -> std::io::Result<std::fs::File> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    Ok(lock)
}

fn write_json_atomic<T: Serialize + ?Sized>(path: &Path, value: &T) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut tmp, value).map_err(std::io::Error::other)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

fn read_store(path: &Path) -> std::io::Result<StoreFile> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(StoreFile::default()),
        Err(err) => Err(err),
    }
}

fn edit_store(path: &Path, edit: impl FnOnce(&mut StoreFile) -> bool) -> std::io::Result<bool> {
    let _lock = acquire_lock(path)?;
    let mut store = read_store(path)?;
    if !edit(&mut store) {
        return Ok(false);
    }
    write_json_atomic(path, &store)?;
    Ok(true)
}

fn sort_key(id: &str) -> (u8, u64, &str) {
    match id.parse::<u64>() {
        Ok(n) => (0, n, id),
        Err(_) => (1, 0, id),
    }
}

pub fn list_for_profile(profile: Option<&str>) -> Vec<AchievementView> {
    list_from(&store_path(), &catalog_path(), profile)
}

fn list_from(store_file: &Path, catalog_file: &Path, profile: Option<&str>) -> Vec<AchievementView> {
    let store = read_store(store_file).unwrap_or_else(|error| {
        tracing::warn!(%error, "Could not read achievements");
        StoreFile::default()
    });
    let mut defs = load_catalog_from(catalog_file);
    for (id, def) in &store.discovered {
        defs.entry(id.clone()).or_insert_with(|| def.clone());
    }
    let key = profile_key(profile);
    let entries = store.profiles.get(key).map(|p| &p.entries);

    let mut out: Vec<AchievementView> = defs
        .into_values()
        .map(|def| {
            let prog = entries
                .and_then(|e| e.get(&def.id))
                .cloned()
                .unwrap_or_default();
            AchievementView {
                id: def.id,
                name: def.name,
                description: def.description,
                locked_description: def.locked_description,
                gamerscore: def.gamerscore,
                hidden: def.hidden,
                icon: def.icon,
                unlocked: prog.unlocked,
                unlocked_at: prog.unlocked_at,
                progress: if prog.unlocked { 100 } else { prog.progress.min(100) },
            }
        })
        .collect();
    out.sort_by(|a, b| {
        let bucket = |item: &AchievementView| match (item.unlocked, item.hidden) {
            (true, _) => 0u8,
            (false, false) => 1,
            (false, true) => 2,
        };
        (bucket(a), sort_key(&a.id)).cmp(&(bucket(b), sort_key(&b.id)))
    });
    out
}

pub fn summary_of(items: &[AchievementView]) -> AchievementSummary {
    let mut s = AchievementSummary {
        total: items.len(),
        ..AchievementSummary::default()
    };
    for item in items {
        s.gamerscore_total += item.gamerscore;
        if item.unlocked {
            s.unlocked += 1;
            s.gamerscore_unlocked += item.gamerscore;
        }
    }
    s
}

fn apply_updates(
    store_file: &Path,
    catalog_file: &Path,
    profile: Option<&str>,
    updates: Vec<(String, u32)>,
    trigger_toast: bool,
) -> std::io::Result<bool> {
    let defs = load_catalog_from(catalog_file);
    let mut unlocked = Vec::new();
    let changed = edit_store(store_file, |store| {
        let entries = &mut store.profiles.entry(profile_key(profile).to_owned()).or_default().entries;
        let mut changed = false;
        for (id, pct) in updates {
            let def = defs.get(&id).unwrap_or_else(|| {
                store.discovered.entry(id.clone()).or_insert_with(|| AchievementDef {
                    id: id.clone(),
                    name: format!("Achievement #{id}"),
                    description: "Unlocked in the title.".into(),
                    locked_description: "Unlocked in the title.".into(),
                    gamerscore: 15,
                    hidden: false,
                    icon: None,
                })
            });
            let entry = entries.entry(id).or_default();
            if entry.unlocked || pct <= entry.progress {
                continue;
            }
            changed = true;
            entry.progress = pct.min(100);
            if entry.progress == 100 {
                entry.unlocked = true;
                entry.unlocked_at = unix_now();
                unlocked.push(def.clone());
            }
        }
        changed
    })?;
    for def in unlocked {
        tracing::info!(id = %def.id, name = %def.name, gamerscore = def.gamerscore, "achievements: unlocked");
        if trigger_toast && POPUPS.load(Ordering::Relaxed) {
            push_toast(&def);
        }
    }
    Ok(changed)
}

/// Manually sets an achievement unlocked or locked from the launcher UI.
pub fn set_unlocked_manual(profile: Option<&str>, id: &str, unlocked: bool) -> std::io::Result<()> {
    set_unlocked_manual_in(&store_path(), &catalog_path(), profile, id, unlocked)
}

fn set_unlocked_manual_in(
    store_file: &Path,
    catalog_file: &Path,
    profile: Option<&str>,
    id: &str,
    unlocked: bool,
) -> std::io::Result<()> {
    let defs = load_catalog_from(catalog_file);
    edit_store(store_file, |store| {
        if !defs.contains_key(id) && !store.discovered.contains_key(id) {
            store.discovered.insert(
                id.to_owned(),
                AchievementDef {
                    id: id.to_owned(),
                    name: format!("Achievement #{id}"),
                    description: "Unlocked manually.".into(),
                    locked_description: "Unlocked manually.".into(),
                    gamerscore: 15,
                    hidden: false,
                    icon: None,
                },
            );
        }
        let key = profile_key(profile).to_owned();
        let entry = store
            .profiles
            .entry(key)
            .or_default()
            .entries
            .entry(id.to_owned())
            .or_default();
        if unlocked {
            entry.unlocked = true;
            entry.progress = 100;
            if entry.unlocked_at <= 0 {
                entry.unlocked_at = unix_now();
            }
        } else {
            entry.unlocked = false;
            entry.progress = 0;
            entry.unlocked_at = 0;
        }
        true
    })?;
    Ok(())
}

pub fn reset_profile(profile: Option<&str>) -> std::io::Result<()> {
    edit_store(&store_path(), |store| store.profiles.remove(profile_key(profile)).is_some())?;
    Ok(())
}

fn push_toast(def: &AchievementDef) {
    let mut q = TOAST_QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if q.len() < 32 {
        q.push_back(ToastEntry {
            content: Arc::new(Toast {
                id: def.id.clone(),
                name: def.name.clone(),
                description: def.description.clone(),
                gamerscore: def.gamerscore,
                icon: def.icon.clone(),
            }),
            shown_at: None,
        });
    }
}

/// Returns the currently active in-game achievement unlock toast (if any) with animation factors.
pub fn shown_toast() -> Option<ToastView> {
    let (view, just_shown) = shown_toast_at(Instant::now());
    if just_shown && let Some(hook) = ON_UNLOCK.get() {
        hook();
    }
    view
}

fn shown_toast_at(now: Instant) -> (Option<ToastView>, bool) {
    let mut q = TOAST_QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let Some(front) = q.front_mut() else {
            return (None, false);
        };
        let just_shown = front.shown_at.is_none();
        let started = *front.shown_at.get_or_insert(now);
        let elapsed = now.saturating_duration_since(started);
        if elapsed >= TOAST_TOTAL {
            q.pop_front();
            continue;
        }
        let (alpha, slide, progress) = if elapsed < TOAST_IN {
            let t = elapsed.as_secs_f32() / TOAST_IN.as_secs_f32();
            let ease = 1.0 - (1.0 - t).powi(3);
            (ease, 1.0 - ease, 1.0)
        } else if elapsed < TOAST_IN + TOAST_HOLD {
            let t = elapsed.checked_sub(TOAST_IN).unwrap().as_secs_f32() / TOAST_HOLD.as_secs_f32();
            (1.0, 0.0, (1.0 - t).clamp(0.0, 1.0))
        } else {
            let t = elapsed.checked_sub(TOAST_IN).unwrap().checked_sub(TOAST_HOLD).unwrap().as_secs_f32() / TOAST_OUT.as_secs_f32();
            let ease = t.clamp(0.0, 1.0);
            (1.0 - ease, ease * 0.5, 0.0)
        };
        return (
            Some(ToastView {
                content: Arc::clone(&front.content),
                alpha,
                slide,
                progress,
            }),
            just_shown,
        );
    }
}

/// Builds an XSAPI v2 JSON list response for `GET /users/xuid(...)/achievements...`.
fn xsapi_list_json(items: Vec<AchievementView>, title_id: u32) -> String {
    let list: Vec<serde_json::Value> = items
        .iter()
        .map(|a| {
            let state = if a.unlocked {
                "Achieved"
            } else if a.progress > 0 {
                "InProgress"
            } else {
                "NotStarted"
            };
            serde_json::json!({
                "id": a.id,
                "serviceConfigId": DEFAULT_SCID,
                "name": a.name,
                "titleAssociations": [{
                    "name": "The Title",
                    "id": title_id,
                }],
                "progressState": state,
                "progression": {
                    "requirements": [{
                        "id": "00000000-0000-0000-0000-000000000000",
                        "current": a.progress.to_string(),
                        "target": "100",
                        "operationType": "MAXIMUM",
                        "valueType": "Integer",
                        "ruleParticipationType": "Individual"
                    }],
                    "timeUnlocked": format_iso8601(a.unlocked_at)
                },
                "mediaAssets": [],
                "platforms": ["XboxSeries", "Scarlett"],
                "isSecret": a.hidden,
                "description": a.description,
                "lockedDescription": a.locked_description,
                "productId": "",
                "achievementType": "Persistent",
                "participationType": "Individual",
                "timeWindow": null,
                "rewards": [{
                    "name": null,
                    "description": null,
                    "value": a.gamerscore.to_string(),
                    "type": "Gamerscore",
                    "mediaAsset": null,
                    "valueType": "Int"
                }],
                "estimatedTime": "00:00:00",
                "deeplink": null,
                "isRevoked": false
            })
        })
        .collect();
    serde_json::json!({
        "achievements": list,
        "pagingInfo": {
            "continuationToken": null,
            "totalRecords": items.len()
        }
    })
    .to_string()
}

pub fn xsapi_request(root: &Path, verb: &str, body: &[u8]) -> (u16, String) {
    let store = root.join(FILE_NAME);
    let catalog = root.join(CATALOG_FILE_NAME);
    let profile = active_profile();
    if matches!(verb, "POST" | "PUT") {
        handle_xsapi_update_for(&store, &catalog, Some(&profile), body, true)
    } else {
        let items = list_from(&store, &catalog, Some(&profile));
        (200, xsapi_list_json(items, DEFAULT_TITLE_ID))
    }
}

fn handle_xsapi_update_for(
    store_file: &Path,
    catalog_file: &Path,
    profile: Option<&str>,
    body: &[u8],
    trigger_toast: bool,
) -> (u16, String) {
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(body) else {
        tracing::warn!("achievements: unparseable XSAPI update body ({} bytes)", body.len());
        return (400, "{}".into());
    };
    let mut updates: Vec<(String, u32)> = Vec::new();
    if let Some(arr) = val.get("achievements").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some((id, pct)) = extract_update_entry(item) {
                updates.push((id, pct));
            }
        }
    } else if let Some((id, pct)) = extract_update_entry(&val) {
        updates.push((id, pct));
    }
    if updates.is_empty() {
        return (200, "{}".into());
    }
    match apply_updates(store_file, catalog_file, profile, updates, trigger_toast) {
        Ok(true) => (200, "{}".into()),
        Ok(false) => (304, String::new()),
        Err(error) => {
            tracing::warn!(%error, "Could not save achievements");
            (500, "{}".into())
        }
    }
}

fn extract_update_entry(v: &serde_json::Value) -> Option<(String, u32)> {
    let id_val = v.get("id").or_else(|| v.get("AchievementId")).or_else(|| v.get("achievementId"))?;
    let id = match id_val {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        _ => return None,
    };
    let pct_val = v
        .get("percentComplete")
        .or_else(|| v.get("PercentComplete"))
        .or_else(|| v.get("percent_complete"));
    let pct = match pct_val {
        Some(serde_json::Value::Number(n)) => n.as_u64().or_else(|| n.as_f64().map(|f| f.round() as u64)).unwrap_or(100) as u32,
        Some(serde_json::Value::String(s)) => s.parse::<u32>().unwrap_or(100),
        _ => 100,
    };
    Some((id, pct.min(100)))
}
