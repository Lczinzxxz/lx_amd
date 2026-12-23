//! The graphics pipelines draws have asked for, across runs, made and kept
//! at the start (`LARP_KEEP_USED=1`; off unless asked for).
//!
//! A graphics pipeline made at the menu with nothing asking for it is
//! released, its blob on disk (`super::make`, [`super::make::Pending`]'s
//! making), and the first draw with it makes it again on the thread that
//! asks. Loaded from a blob that is milliseconds for one; a place seen for
//! the first time in a run draws with hundreds in a frame, one after the
//! other on that thread, and a blob the host refuses is compiled there.
//! One PC (Ryzen 5 7500F, RTX 3080 Ti, 2026-12-05): frames of 0.4 to 7.4 s
//! every 10 to 25 s of driving, the card at 0 % meanwhile, in every run
//! anew, and none for four minutes once the places had been seen.
//!
//! So the key of every graphics pipeline a draw asks for is written to
//! `used-pipelines.txt`, a line each, as it is first asked in a run: also
//! one an earlier run wrote, so the file's order is that of last use. At
//! the next start the workers make the most recently used of them at the
//! menu, with the others, and they are kept.
//!
//! Kept pipelines stay in the PC's and the driver's memory for the run
//! (all 95,000 took 11.7 GB), so the list has a limit: the
//! `LARP_KEEP_USED_MAX` most recently used (4096 unless set), the others
//! forgotten when a start reads the file and writes it again without them.
//!
//! The file lies with the blobs it speaks of (`super::blobs::scoped`): a
//! blob store is one adapter's, driver's and capture mode's, and so is
//! what was drawn with from it. Without such a folder nothing is kept.

use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Duration;

const FILE: &str = "used-pipelines.txt";
const SLOW_COMPUTE_FILE: &str = "lx-slow-compute-pipelines.txt";
const ENTRY_COMPUTE_FILE: &str = "lx-entry-compute-pipelines.txt";
// A single map entry can block on hundreds of compute PSOs. Keep a bounded
// history large enough for the entry, still gated by the host commit floor.
const DEFAULT_SLOW_COMPUTE: usize = 640;
const MAX_SLOW_COMPUTE: usize = 1024;
const SLOW_GRAPHICS_FILE: &str = "lx-slow-graphics-pipelines.txt";
const ENTRY_GRAPHICS_FILE: &str = "lx-entry-graphics-pipelines.txt";
const MAX_SLOW_GRAPHICS: usize = 1024;
const MAX_PLAY_QUAD_PREFETCH: usize = 16;
const CRITICAL_COMPUTE_FILE: &str = "lx-critical-compute-pipelines.txt";
const CRITICAL_GRAPHICS_FILE: &str = "lx-critical-graphics-pipelines.txt";
const MAX_CRITICAL: usize = 128;
const STALL_COST_FILE: &str = "lx-stall-cost-v1-pipelines.txt";
const STALL_COST_LIMIT: usize = 1024;
const MAX_WAIT_MS: u16 = 30_000;
/// The keys kept without `LARP_KEEP_USED_MAX`.
const MAX: usize = 4096;

/// `LARP_KEEP_USED=1`: off unless asked for.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_KEEP_USED").is_ok_and(|v| v.trim() == "1"))
}

/// `LARP_KEEP_USED_MAX`: how many keys are kept ([`MAX`] unless it is a
/// number above 0).
fn max() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("LARP_KEEP_USED_MAX").ok().and_then(|v| v.trim().parse().ok()).filter(|n| *n > 0).unwrap_or(MAX)
    })
}

/// The `max` most recently used keys of the file's text, the most recent
/// last: its whole lines of a key's form (a line cut short by a run that
/// ended while writing is left out), each key at its last line.
fn recent(text: &str, max: usize) -> Vec<&str> {
    let mut seen = HashSet::new();
    let mut keys: Vec<&str> = text
        .lines()
        .rev()
        .filter(|l| l.len() == 32 && l.bytes().all(|b| b.is_ascii_hexdigit()))
        .filter(|l| seen.insert(*l))
        .take(max)
        .collect();
    keys.reverse();
    keys
}

/// What a run knows of the list.
struct Used {
    /// The keys earlier runs left, as this start kept them.
    earlier: HashSet<String>,
    /// Those this run has written.
    noted: HashSet<String>,
    /// The file, to append to.
    file: Option<std::fs::File>,
}

impl Used {
    /// Reads the list in `dir`, keeps its `max` most recent keys and, when
    /// the file needs pruning or a final newline, rewrites it before appending.
    fn open(dir: &Path, name: &str, max: usize) -> Used {
        let path = dir.join(name);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let kept = recent(&text, max);
        // A run can end after the last hex digit but before the newline.
        // Separate that valid key from the next append.
        let unended = !text.is_empty() && !text.ends_with('\n');
        let mut rewritten = false;
        if unended || text.lines().count() > kept.len() {
            let whole: String = kept.iter().map(|k| format!("{k}\n")).collect();
            let tmp = dir.join(format!("{name}.tmp"));
            rewritten = std::fs::write(&tmp, whole).and_then(|()| std::fs::rename(&tmp, &path)).is_ok();
            if !rewritten {
                let _ = std::fs::remove_file(&tmp);
            }
        }
        let earlier = kept.into_iter().map(str::to_owned).collect();
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&path).ok();
        // The file could not be written again (another program holds it open)
        // and still ends in the middle of a line: that line is ended before a
        // key is appended, and where not even that can be written this run
        // writes none.
        if unended && !rewritten && file.as_mut().is_some_and(|f| f.write_all(b"\n").is_err()) {
            file = None;
        }
        Used { earlier, noted: HashSet::new(), file }
    }

    /// A draw asked for `key`: written once a run, at the file's end.
    fn note(&mut self, key: &str) {
        if self.noted.contains(key) {
            return;
        }
        self.noted.insert(key.to_owned());
        if let Some(file) = self.file.as_mut() {
            let _ = file.write_all(format!("{key}\n").as_bytes());
        }
    }
}

/// The list, once the blobs' folder is known ([`with`]).
static USED: Mutex<Option<Used>> = Mutex::new(None);
static SLOW_COMPUTE: ReplayHistory = ReplayHistory::new(SLOW_COMPUTE_FILE, MAX_SLOW_COMPUTE);
static SLOW_GRAPHICS: ReplayHistory = ReplayHistory::new(SLOW_GRAPHICS_FILE, MAX_SLOW_GRAPHICS);
static ENTRY_COMPUTE: ReplayHistory = ReplayHistory::new(ENTRY_COMPUTE_FILE, MAX_SLOW_COMPUTE);
static ENTRY_GRAPHICS: ReplayHistory = ReplayHistory::new(ENTRY_GRAPHICS_FILE, MAX_SLOW_GRAPHICS);
static CRITICAL_COMPUTE: ReplayHistory = ReplayHistory::new(CRITICAL_COMPUTE_FILE, MAX_CRITICAL);
static CRITICAL_GRAPHICS: ReplayHistory = ReplayHistory::new(CRITICAL_GRAPHICS_FILE, MAX_CRITICAL);
static HISTORIES: [&ReplayHistory; 6] = [
    &SLOW_COMPUTE,
    &SLOW_GRAPHICS,
    &ENTRY_COMPUTE,
    &ENTRY_GRAPHICS,
    &CRITICAL_COMPUTE,
    &CRITICAL_GRAPHICS,
];

#[derive(Default)]
struct WaitBatch {
    seen: HashSet<String>,
    pending: Vec<String>,
}

struct ReplayHistory {
    name: &'static str,
    limit: usize,
    batch: Mutex<Option<WaitBatch>>,
}

impl ReplayHistory {
    const fn new(name: &'static str, limit: usize) -> Self {
        Self { name, limit, batch: Mutex::new(None) }
    }

    fn note(&self, key: &str) {
        let mut batch = self.batch.lock().unwrap_or_else(|error| error.into_inner());
        let batch = batch.get_or_insert_with(WaitBatch::default);
        if batch.seen.len() < self.limit * 4 && batch.seen.insert(key.to_owned()) {
            batch.pending.push(key.to_owned());
        }
    }

    fn waiting(&self) -> bool {
        self.batch.lock().unwrap_or_else(|error| error.into_inner())
            .as_ref().is_some_and(|batch| !batch.pending.is_empty())
    }

    fn save(&self, dir: &Path) -> io::Result<()> {
        let mut pending = {
            let mut batch = self.batch.lock().unwrap_or_else(|error| error.into_inner());
            batch.as_mut().map_or_else(Vec::new, |batch| std::mem::take(&mut batch.pending))
        };
        if pending.is_empty() {
            return Ok(());
        }
        let mut lines = String::with_capacity(pending.len() * 33);
        for key in &pending {
            lines.push_str(key);
            lines.push('\n');
        }
        let result = Used::open(dir, self.name, self.limit).file
            .ok_or_else(|| io::Error::other("could not open pipeline wait history"))
            .and_then(|mut file| file.write_all(lines.as_bytes()));
        if result.is_err() {
            let mut batch = self.batch.lock().unwrap_or_else(|error| error.into_inner());
            let queue = &mut batch.get_or_insert_with(WaitBatch::default).pending;
            pending.append(queue);
            *queue = pending;
        }
        result
    }
}

pub(super) fn replay_waiting() -> bool {
    HISTORIES.iter().any(|history| history.waiting())
}

/// Save on the pipeline cache writer or at shutdown, without holding the
/// locks used by draw and dispatch calls over a filesystem operation.
pub(super) fn save_replay() {
    if !replay_waiting() {
        return;
    }
    let Some(dir) = super::blobs::scoped() else { return };
    static SAVING: Mutex<()> = Mutex::new(());
    let _saving = SAVING.lock().unwrap_or_else(|error| error.into_inner());
    for history in HISTORIES {
        if let Err(error) = history.save(&dir) {
            tracing::warn!(%error, list = history.name, "LX pipelines: wait history will be retried");
        }
    }
}

/// `f` with the list, read at the first call that finds the blobs' folder;
/// `None` while there is none.
fn with<T>(cache: &Mutex<Option<Used>>, name: &str, limit: usize, f: impl FnOnce(&mut Used) -> T) -> Option<T> {
    let mut used = cache.lock().unwrap_or_else(|e| e.into_inner());
    if used.is_none() {
        let dir = super::blobs::scoped()?;
        let read = Used::open(&dir, name, limit);
        tracing::info!(
            keys = read.earlier.len(),
            at_most = limit,
            list = name,
            "LX pipelines: loaded a scoped prefetch list"
        );
        *used = Some(read);
    }
    used.as_mut().map(f)
}

/// Whether a draw of an earlier run asked for the pipeline with `key`: it
/// is made at the start and kept.
pub(crate) fn wanted(key: &str) -> bool {
    on() && with(&USED, FILE, max(), |used| used.earlier.contains(key)).unwrap_or(false)
}

/// A draw asked for the graphics pipeline with `key` for the first time in
/// this run.
pub(crate) fn note(key: &str) {
    if on() {
        with(&USED, FILE, max(), |used| used.note(key));
    }
}

/// Compute pipelines that blocked a real dispatch on this adapter and driver.
pub(super) fn slow_compute_wanted(key: &str) -> bool {
    compute_prefetch().is_some_and(|selection| {
        selection.members.contains(key) && !selection.staged_play.iter().any(|selected| selected == key)
    })
}

pub(super) fn note_slow_compute(key: &str, entering: bool) {
    let history = if entering { &ENTRY_COMPUTE } else { &SLOW_COMPUTE };
    history.note(key);
}

/// Previous slow graphics waits on this adapter and driver. The caller reserves
/// space for them within the existing graphics prefetch limit.
pub(super) fn slow_graphics_for_warmup(limit: usize) -> Vec<String> {
    static GRAPHICS: OnceLock<(String, String, String)> = OnceLock::new();
    let Some(dir) = super::blobs::scoped() else { return Vec::new() };
    let (entry, slow, critical) = GRAPHICS.get_or_init(|| {
        let mut slow = std::fs::read_to_string(dir.join(SLOW_GRAPHICS_FILE)).unwrap_or_default();
        let quads = super::created::quads();
        if !quads.is_empty() {
            let play = &startup_stalls(&dir)[stall_group(false, false)];
            promote_measured_quads(&mut slow, play, &quads);
        }
        (
            std::fs::read_to_string(dir.join(ENTRY_GRAPHICS_FILE)).unwrap_or_default(),
            slow,
            std::fs::read_to_string(dir.join(CRITICAL_GRAPHICS_FILE)).unwrap_or_default(),
        )
    });
    prioritize_entry(entry, slow, critical, limit.min(MAX_SLOW_GRAPHICS))
}

pub(super) fn slow_compute_for_warmup() -> Vec<String> {
    compute_prefetch().map_or_else(Vec::new, |selection| {
        selection.ordered.iter().filter(|key| !selection.staged_play.contains(key)).cloned().collect()
    })
}

struct ComputePrefetch {
    ordered: Vec<String>,
    members: HashSet<String>,
    entry: HashMap<String, u16>,
    staged_play: Vec<String>,
}

pub(super) fn entry_compute_cost(key: &str) -> u16 {
    compute_prefetch().and_then(|selection| selection.entry.get(key)).copied().unwrap_or(0)
}

pub(super) fn measured_play_compute() -> &'static [String] {
    compute_prefetch().map_or(&[], |selection| selection.staged_play.as_slice())
}

fn select_measured_play(slow: &str, entry: &HashMap<String, u16>, costs: &HashMap<String, u16>, limit: usize) -> Vec<String> {
    let mut candidates: Vec<_> = recent(slow, MAX_SLOW_COMPUTE).into_iter().filter_map(|key| {
        let cost = costs.get(key).copied()?;
        (cost >= 500 && !entry.contains_key(key)).then_some((key, cost))
    }).collect();
    candidates.sort_by(|(a, a_cost), (b, b_cost)| b_cost.cmp(a_cost).then_with(|| a.cmp(b)));
    candidates.into_iter().take(limit).map(|(key, _)| key.to_owned()).collect()
}

#[test]
fn measured_play_selection_is_bounded_and_excludes_entry() {
    let keys: Vec<String> = (0..7).map(|index| format!("{index:032x}")).collect();
    let entry = [(keys[6].clone(), 80)].into_iter().collect();
    let costs = keys.iter().enumerate().map(|(index, key)| (key.clone(), (index as u16 + 1) * 200)).collect();
    assert_eq!(select_measured_play(&keys.join("\n"), &entry, &costs, 4), [keys[5].clone(), keys[4].clone(), keys[3].clone(), keys[2].clone()]);
}

fn compute_prefetch() -> Option<&'static ComputePrefetch> {
    static COMPUTE: OnceLock<ComputePrefetch> = OnceLock::new();
    if let Some(selection) = COMPUTE.get() {
        return Some(selection);
    }
    let dir = super::blobs::scoped()?;
    Some(COMPUTE.get_or_init(|| {
        let drawn = super::created::drawn_limit();
        let limit = (drawn * 13 / 16).clamp(DEFAULT_SLOW_COMPUTE, MAX_SLOW_COMPUTE).min(drawn);
        let recorded = std::fs::read_to_string(dir.join(ENTRY_COMPUTE_FILE)).unwrap_or_default();
        let slow = std::fs::read_to_string(dir.join(SLOW_COMPUTE_FILE)).unwrap_or_default();
        let critical = std::fs::read_to_string(dir.join(CRITICAL_COMPUTE_FILE)).unwrap_or_default();
        let costs = startup_stalls(&dir);
        let entry_costs = &costs[stall_group(true, true)];
        let entry = recent(&recorded, limit).into_iter().map(|key| {
            (key.to_owned(), entry_costs.get(key).copied().unwrap_or(1))
        }).collect();
        let play_costs = &costs[stall_group(true, false)];
        let prepare_compute = super::make::startup_compute_prefetch();
        let prefetch_play = if prepare_compute {
            // A title-thread compile can stop presentation for seconds. Preparing a small number
            // of recorded dependencies at startup avoids relying on a free worker during play.
            select_measured_play(&slow, &entry, play_costs, 4).into_iter()
                .filter(|key| play_costs.get(key).is_some_and(|&ms| ms >= 3000)).collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let staged_play = if super::make::measured_play_enabled() {
            let limit = if super::make::measured_play_disk_enabled() { 14 } else { 4 };
            select_measured_play(&slow, &entry, play_costs, limit + prefetch_play.len()).into_iter()
                .filter(|key| !prefetch_play.contains(key)).take(limit).collect()
        } else {
            Vec::new()
        };
        let mut ordered = prioritize_entry(&recorded, &slow, &critical, limit);
        let additional = measured_stall_candidates(&ordered, true);
        ordered.extend(additional);
        if prepare_compute {
            prioritize_measured_entry_compute(&mut ordered, costs);
            reserve_slow_play_compute(&mut ordered, prefetch_play);
        }
        let members = ordered.iter().cloned().collect();
        ComputePrefetch { ordered, members, entry, staged_play }
    }))
}

/// Measured stalls supplement the existing per-driver history. The startup
/// snapshot also drives residency, so recording new waits cannot change a
/// selection while workers are preparing it.
type StallCosts = [HashMap<String, u16>; 4];
static STARTUP_STALLS: OnceLock<StallCosts> = OnceLock::new();
static OBSERVED_STALLS: LazyLock<Mutex<StallCosts>> = LazyLock::new(Mutex::default);

fn stall_group(compute: bool, entering: bool) -> usize {
    usize::from(compute) + 2 * usize::from(!entering)
}

fn prioritize_measured_entry_compute(keys: &mut [String], costs: &StallCosts) {
    let entry = &costs[stall_group(true, true)];
    keys.sort_by_key(|key| std::cmp::Reverse(entry.get(key).copied().unwrap_or(0)));
}

/// Leave the first measured entry dependencies in place and reuse the rest of the existing budget.
fn reserve_slow_play_compute(keys: &mut Vec<String>, selected: Vec<String>) {
    let capacity = keys.len();
    let after_entry = 16.min(capacity.saturating_sub(selected.len()));
    keys.retain(|key| !selected.contains(key));
    let after_entry = after_entry.min(keys.len());
    keys.splice(after_entry..after_entry, selected);
    keys.truncate(capacity);
}

#[test]
fn preparation_keeps_entry_priority_and_reserves_the_same_budget_for_repeated_play_stalls() {
    let mut keys: Vec<_> = (0..24).map(|n| format!("entry-{n}")).collect();
    keys[23] = "slow-b".into();
    let first_entry = keys[..16].to_vec();
    reserve_slow_play_compute(&mut keys, vec!["slow-a".into(), "slow-b".into()]);
    assert_eq!(keys.len(), 24);
    assert_eq!(keys[..16], first_entry);
    assert_eq!(keys[16..18], ["slow-a", "slow-b"]);
    assert_eq!(keys.iter().filter(|key| *key == "slow-b").count(), 1);
}

#[test]
fn preparation_orders_the_existing_keys_by_measured_entry_compute_wait() {
    let mut keys = ["play", "entry-short", "entry-long", "unknown"].map(str::to_owned);
    let mut costs = StallCosts::default();
    costs[stall_group(true, true)].extend([("entry-long".to_owned(), 900), ("entry-short".to_owned(), 120)]);
    costs[stall_group(true, false)].insert("play".to_owned(), 3000);
    costs[stall_group(true, true)].insert("not-selected".to_owned(), 1100);
    prioritize_measured_entry_compute(&mut keys, &costs);
    assert_eq!(keys, ["entry-long", "entry-short", "play", "unknown"]);
}

fn record_cost(bucket: &mut HashMap<String, u16>, key: &str, cost: u16) {
    if let Some(previous) = bucket.get_mut(key) {
        *previous = (*previous).max(cost);
    } else if bucket.len() < STALL_COST_LIMIT * 4 {
        bucket.insert(key.to_owned(), cost);
    }
}

fn parse_stall_costs(text: &str) -> StallCosts {
    let mut groups: StallCosts = Default::default();
    for line in text.lines() {
        let mut parts = line.split_ascii_whitespace();
        let phase = match parts.next() {
            Some("entry") => true,
            Some("play") => false,
            _ => continue,
        };
        let compute = match parts.next() {
            Some("compute") => true,
            Some("graphics") => false,
            _ => continue,
        };
        let (Some(cost), Some(key), None) = (parts.next(), parts.next(), parts.next()) else { continue };
        let Ok(cost) = cost.parse::<u16>() else { continue };
        if !(20..=MAX_WAIT_MS).contains(&cost) || key.len() != 32
            || !key.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            continue;
        }
        record_cost(&mut groups[stall_group(compute, phase)], key, cost);
    }
    groups
}

fn read_stall_costs(dir: &Path) -> StallCosts {
    let mut text = String::new();
    let Ok(file) = std::fs::File::open(dir.join(STALL_COST_FILE)) else { return Default::default() };
    if file.take(256 << 10).read_to_string(&mut text).is_err() {
        return Default::default();
    }
    parse_stall_costs(&text)
}

fn startup_stalls(dir: &Path) -> &'static StallCosts {
    STARTUP_STALLS.get_or_init(|| {
        let costs = read_stall_costs(dir);
        let keys: usize = costs.iter().map(HashMap::len).sum();
        if keys != 0 {
            tracing::info!(keys, "LX pipelines: loaded measured wait costs");
        }
        costs
    })
}

fn ranked_costs(costs: &HashMap<String, u16>) -> Vec<(&str, u16)> {
    let mut ranked: Vec<_> = costs.iter().map(|(key, &cost)| (key.as_str(), cost)).collect();
    ranked.sort_unstable_by(|(key_a, cost_a), (key_b, cost_b)| cost_b.cmp(cost_a).then(key_a.cmp(key_b)));
    ranked
}

/// A quad-mask PSO has no title creation to queue it before its first draw.
/// Give expensive, recorded variants places in the existing gameplay quota.
fn promote_measured_quads(slow: &mut String, play: &HashMap<String, u16>, bases: &HashSet<String>) {
    let variants: HashSet<_> = bases.iter().map(|base| super::make::quad_key(base)).collect();
    let mut measured = ranked_costs(play).into_iter()
        .filter(|(key, _)| variants.contains(*key))
        .take(MAX_PLAY_QUAD_PREFETCH)
        .collect::<Vec<_>>();
    if measured.is_empty() {
        return;
    }
    if !slow.is_empty() && !slow.ends_with('\n') {
        slow.push('\n');
    }
    tracing::info!(prioritized = measured.len(), "LX pipelines: prioritized measured quad variants within the graphics cap");
    while let Some((key, _)) = measured.pop() {
        slow.push_str(key);
        slow.push('\n');
    }
}

pub(super) fn measured_stall_candidates(history: &[String], compute: bool) -> Vec<String> {
    let limit = super::make::extra_stall_prefetch_slots();
    if limit == 0 {
        return Vec::new();
    }
    let Some(dir) = super::blobs::scoped() else { return Vec::new() };
    additional_stalls(history, startup_stalls(&dir), compute, limit)
}

fn additional_stalls(history: &[String], costs: &StallCosts, compute: bool, limit: usize) -> Vec<String> {
    let entry = &costs[stall_group(compute, true)];
    let play = &costs[stall_group(compute, false)];
    let known: HashSet<_> = history.iter().map(String::as_str).collect();
    let mut entry = ranked_costs(entry).into_iter().filter(|(key, _)| !known.contains(key));
    let mut play = ranked_costs(play).into_iter().filter(|(key, _)| !known.contains(key));
    let mut ordered = Vec::with_capacity(limit);
    let mut seen = HashSet::with_capacity(limit);
    // Established history is already scheduled. Two extra entry PSOs for
    // each extra gameplay PSO keep both parts of the route represented.
    while ordered.len() < limit {
        let next = if ordered.len() % 3 == 2 {
            play.next().or_else(|| entry.next())
        } else {
            entry.next().or_else(|| play.next())
        };
        let Some((key, _)) = next else { break };
        if seen.insert(key) {
            ordered.push(key);
        }
    }
    ordered.into_iter().map(str::to_owned).collect()
}

pub(super) fn note_stall(key: &str, compute: bool, entering: bool, wait: Duration) {
    let mut costs = OBSERVED_STALLS.lock().unwrap_or_else(|e| e.into_inner());
    let cost = wait.as_millis().min(u128::from(MAX_WAIT_MS)) as u16;
    record_cost(&mut costs[stall_group(compute, entering)], key, cost);
}

pub(super) fn save_stall_costs() {
    use std::fmt::Write as _;
    let observed = OBSERVED_STALLS.lock().unwrap_or_else(|e| e.into_inner());
    if observed.iter().all(HashMap::is_empty) {
        return;
    }
    let Some(dir) = super::blobs::scoped() else { return };
    let mut merged = read_stall_costs(&dir);
    for (group, current) in merged.iter_mut().zip(observed.iter()) {
        for (key, &cost) in current {
            let previous = group.entry(key.clone()).or_default();
            *previous = (*previous).max(cost);
        }
    }
    let mut text = String::new();
    for (index, costs) in merged.iter().enumerate() {
        let phase = if index < 2 { "entry" } else { "play" };
        let kind = if index % 2 == 0 { "graphics" } else { "compute" };
        for (key, cost) in ranked_costs(costs).into_iter().take(STALL_COST_LIMIT) {
            let _ = writeln!(text, "{phase} {kind} {cost} {key}");
        }
    }
    let tmp = dir.join(format!("{STALL_COST_FILE}.{}.tmp", std::process::id()));
    if let Err(error) = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, dir.join(STALL_COST_FILE))) {
        let _ = std::fs::remove_file(&tmp);
        tracing::debug!(%error, "LX pipelines: could not save measured wait costs");
    }
}

fn prioritize_entry(entry: &str, slow: &str, critical: &str, limit: usize) -> Vec<String> {
    // A batch of short waits should not wash out pipelines which stalled
    // a frame on their own. Keep this history within the same residency cap.
    let mut keys = Vec::with_capacity(limit);
    keys.extend(recent(critical, limit / 8).into_iter().rev());
    let mut seen: HashSet<_> = keys.iter().copied().collect();
    let entry: Vec<_> = recent(entry, limit).into_iter().rev()
        .filter(|key| !seen.contains(*key))
        .collect();
    let capacity = limit - keys.len();
    // A memory guard can stop early preparation before this list is exhausted.
    // Keep both histories in its prefix, with twice as many slots for entry.
    let reserved = entry.len().min(capacity - capacity / 3);
    seen.extend(entry[..reserved].iter().copied());
    let mut gameplay = recent(slow, limit).into_iter().rev()
        .filter(|key| seen.insert(*key))
        .take(capacity - reserved);
    for pair in entry[..reserved].chunks(2) {
        keys.extend_from_slice(pair);
        keys.extend(gameplay.next());
    }
    keys.extend(gameplay);
    let remaining = limit - keys.len();
    keys.extend(entry[reserved..].iter().copied()
        .filter(|key| seen.insert(*key))
        .take(remaining));
    keys.into_iter().map(str::to_owned)
        .collect()
}

#[test]
fn measured_cost_adds_entry_and_play_without_replacing_the_existing_selection() {
    let mut costs: StallCosts = Default::default();
    let entry = &mut costs[stall_group(false, true)];
    record_cost(entry, "entry-low", 23);
    record_cost(entry, "entry-high", 190);
    let play = &mut costs[stall_group(false, false)];
    record_cost(play, "play-high", 224);
    record_cost(play, "play-low", 27);
    record_cost(play, "entry-high", 200);
    record_cost(&mut costs[stall_group(true, true)], "compute", 255);
    let history: Vec<_> = ["play-high", "legacy1", "entry-low"]
        .into_iter().map(str::to_owned).collect();
    assert_eq!(
        additional_stalls(&history, &costs, false, 2),
        ["entry-high", "play-low"]
    );
    assert!(additional_stalls(&history, &costs, false, 0).is_empty());
}

#[test]
fn stall_history_keeps_the_largest_valid_observation_for_each_phase() {
    let key = "00112233445566778899aabbccddeeff";
    let text = format!(
        "entry graphics 20 {key}\nentry graphics 177 {key}\nentry graphics 80 {key}\nplay graphics 66 {key}\nentry compute 0 {key}\nentry graphics 90 0011\n"
    );
    let costs = parse_stall_costs(&text);
    assert_eq!(costs[stall_group(false, true)][key], 177);
    assert_eq!(costs[stall_group(false, false)][key], 66);
    assert!(costs[stall_group(true, true)].is_empty());
    let history = vec![key.to_owned()];
    assert!(additional_stalls(&history, &costs, true, 6).is_empty());
}

pub(super) fn note_slow_graphics(key: &str, entering: bool) {
    let history = if entering { &ENTRY_GRAPHICS } else { &SLOW_GRAPHICS };
    history.note(key);
}

/// A single pipeline blocked the title for at least the long-wait threshold.
pub(super) fn note_critical(key: &str, compute: bool) {
    let history = if compute { &CRITICAL_COMPUTE } else { &CRITICAL_GRAPHICS };
    history.note(key);
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0123456789abcdef0123456789abcdef";
    const B: &str = "ffffffffffffffffffffffffffffffff";
    const C: &str = "00112233445566778899aabbccddeeff";

    #[test]
    fn measured_quad_variants_fill_existing_gameplay_slots_by_cost() {
        let fast = super::super::make::quad_key(A);
        let slowest = super::super::make::quad_key(B);
        let play = HashMap::from([(fast.clone(), 31), (slowest.clone(), 66), (A.to_owned(), 250)]);
        let mut history = C.to_owned();
        promote_measured_quads(&mut history, &play, &HashSet::from([A.to_owned(), B.to_owned()]));
        assert_eq!(prioritize_entry(&format!("{B}\n{A}"), &history, "", 4), [A, B, &slowest, &fast]);
        assert_eq!(prioritize_entry(&format!("{B}\n{A}"), &history, "", 3), [A, B, &slowest]);
    }

    #[test]
    fn entry_history_survives_even_with_a_full_gameplay_history() {
        let slow: String = (0..16).map(|key| format!("{key:032x}\n")).collect();
        let entry = format!("{A}\n{B}\n{A}\n");
        let keys = prioritize_entry(&entry, &slow, "", 8);
        assert_eq!(keys.len(), 8);
        assert_eq!(&keys[..2], [A, B]);
        assert_eq!(keys[2], format!("{:032x}", 15));
        assert_eq!(prioritize_entry("", &slow, "", 1), [format!("{:032x}", 15)]);
    }

    #[test]
    fn gameplay_waits_get_space_without_growing_the_prefetch_limit() {
        let records = |first, last| (first..last).map(|key| format!("{key:032x}\n")).collect::<String>();
        let entry = records(0, 12);
        let gameplay = records(12, 24);
        let keys = prioritize_entry(&entry, &gameplay, "", 12);
        assert_eq!(keys.len(), 12);
        assert_eq!(&keys[..6], [11, 10, 23, 9, 8, 22].map(|key| format!("{key:032x}")));
        assert_eq!(&keys[6..], [7, 6, 21, 5, 4, 20].map(|key| format!("{key:032x}")));
        assert_eq!(prioritize_entry(&entry, "", "", 12).len(), 12);
    }

    #[test]
    fn a_long_wait_keeps_its_place_before_newer_bursts_without_expanding_the_cap() {
        let entry: String = (0..30).map(|key| format!("{key:032x}\n")).collect();
        let slow: String = (30..60).map(|key| format!("{key:032x}\n")).collect();
        let critical_key = format!("{:032x}", 30);
        let critical = format!("{B}\n{critical_key}\n{B}\n");
        let keys = prioritize_entry(&entry, &slow, &critical, 16);
        assert_eq!(&keys[..2], &[B, critical_key.as_str()]);
        assert_eq!(keys.len(), 16);
        assert_eq!(keys.iter().collect::<HashSet<_>>().len(), 16);
    }

    #[test]
    fn slow_compute_history_is_separate_from_graphics_history() {
        let dir = std::env::temp_dir().join(format!("lx-slow-compute-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), format!("{A}\n")).unwrap();
        {
            let mut history = Used::open(&dir, SLOW_COMPUTE_FILE, 1);
            history.note(B);
            history.note(C);
        }
        let history = Used::open(&dir, SLOW_COMPUTE_FILE, 1);
        assert_eq!(history.earlier, HashSet::from([C.to_owned()]));
        assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), format!("{A}\n"));
        drop(history);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn replay_history_defers_writes_and_retries_in_order() {
        let dir = std::env::temp_dir().join(format!("lx-deferred-waits-{}", std::process::id()));
        let history = ReplayHistory::new(ENTRY_GRAPHICS_FILE, 4);
        history.note(A);
        history.note(A);
        assert!(!dir.join(ENTRY_GRAPHICS_FILE).exists());
        assert!(history.save(&dir).is_err());
        assert!(history.waiting());

        history.note(B);
        std::fs::create_dir_all(&dir).unwrap();
        history.save(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(ENTRY_GRAPHICS_FILE)).unwrap(), format!("{A}\n{B}\n"));
        assert!(!history.waiting());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn appending_after_a_complete_key_without_a_newline_preserves_both_keys() {
        let dir = std::env::temp_dir().join(format!("larp-used-newline-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), A).unwrap();
        let mut run = Used::open(&dir, FILE, 2);
        run.note(B);
        drop(run);

        let next = Used::open(&dir, FILE, 2);
        assert!(next.earlier.contains(A) && next.earlier.contains(B));
        drop(next);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn locked_rewrite_does_not_join_keys() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("used-locked-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join(FILE);
        std::fs::write(&path, A).unwrap();
        // Allow concurrent reads and writes, but deny replacement while the reader is open.
        let reader = std::fs::OpenOptions::new().read(true).share_mode(3).open(&path).unwrap();
        let mut run = Used::open(&dir, FILE, 2);
        run.note(B);
        drop(run);
        drop(reader);
        let bytes = std::fs::read_to_string(&path).unwrap();
        let next = Used::open(&dir, FILE, 2);
        let saved = (next.earlier.contains(A), next.earlier.contains(B));
        drop(next);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(saved, (true, true), "history after append: {bytes:?}");
    }

    #[test]
    fn the_most_recent_keys_are_kept_each_at_its_last_line() {
        let text = format!("{A}\n\n{B}\n0123456789abcdef\nnot a key at all, thirty-two long!\n{A}\n{C}\n");
        assert_eq!(recent(&text, 10), [B, A, C]);
        assert_eq!(recent(&text, 2), [A, C]);
        assert!(recent("", 2).is_empty());
    }

    #[test]
    fn a_start_forgets_what_is_past_the_limit_and_a_draw_renews_a_key() {
        let dir = std::env::temp_dir().join(format!("larp-used-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut first = Used::open(&dir, FILE, 2);
        assert!(first.earlier.is_empty());
        for key in [A, B, C, A, A] {
            first.note(key);
        }
        drop(first);
        // Written once each, in the order of their first draw of the run.
        assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), format!("{A}\n{B}\n{C}\n"));
        let mut second = Used::open(&dir, FILE, 2);
        assert!(!second.earlier.contains(A) && second.earlier.contains(B) && second.earlier.contains(C));
        assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), format!("{B}\n{C}\n"));
        // B is drawn with again: the next start keeps it over C.
        second.note(B);
        drop(second);
        let third = Used::open(&dir, FILE, 1);
        assert!(third.earlier.contains(B) && !third.earlier.contains(C));
        drop(third);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
