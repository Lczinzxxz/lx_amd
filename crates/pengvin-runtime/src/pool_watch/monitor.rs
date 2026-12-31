//! How full every pool the title makes gets. The two inits' detours hand each pool over; a thread reads their
//! used counts once a second, warns in the log before one runs out, and keeps each constructor's highest count
//! over all sessions in `<state home>/pools.tsv`, so sizes come from play and not from crashes.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, Once};
use std::time::Duration;

const EVERY: Duration = Duration::from_secs(1);
/// Seconds between writes of the file (only when a peak moved) and between the log's lists.
const WRITE: u64 = 10;
const LIST: u64 = 300;
/// A pool is warned about from this share of its size, again when it is full.
const WARN: u64 = 90;
/// Seconds between the trace's rows, and the smallest pool it follows. The trace (`<state home>/pool-trace/
/// <start>-<pid>.tsv`: second, made_from, used, count) tells a pool that only fills (objects never let go) from
/// one that rises and falls with what is around the player.
const TRACE: u64 = 10;
const TRACED_FROM: u32 = 500;

struct Pool {
    from: u32,
    size: u32,
    shipped: u32,
    made: u32,
    peak: u32,
    warned: u64,
}

/// By the pool object's address: one made again at the same place replaces the last.
static POOLS: LazyLock<Mutex<HashMap<usize, Pool>>> = LazyLock::new(Mutex::default);

/// The init has made `pool`. `from` is the constructor's return address as an offset in the image.
pub(super) fn made(pool: usize, from: usize, size: u32, shipped: u32, made: u32) {
    let entry = Pool { from: from as u32, size, shipped, made, peak: 0, warned: 0 };
    POOLS.lock().unwrap_or_else(|p| p.into_inner()).insert(pool, entry);
    static START: Once = Once::new();
    START.call_once(|| {
        if let Err(e) = std::thread::Builder::new().name("pengvin pools".into()).spawn(watch) {
            tracing::warn!(%e, "title pools: not watched, no thread");
        }
    });
}

/// Object size, count and used count of the pool at `at` (+8, +0xc, +0x10), or `None` where its memory is gone.
/// A guarded read: the title may free a pool's object at any time. (`process_vm_readv` cannot read the title's
/// memory, which is the card's mapping.)
fn read(at: usize) -> Option<[u32; 3]> {
    let mut out = [0u8; 12];
    pengvin_linux::mem::read(at + 8, &mut out).ok()?;
    let word = |i: usize| u32::from_le_bytes([out[i], out[i + 1], out[i + 2], out[i + 3]]);
    Some([word(0), word(4), word(8)])
}

fn file() -> PathBuf {
    pengvin_core::paths::state_home().join("pools.tsv")
}

/// The highest count the pool made from `from` reached in an earlier session, 0 for one never seen.
pub(super) fn earlier_peak(from: usize) -> u32 {
    static EARLIER: LazyLock<BTreeMap<u32, Peak>> =
        LazyLock::new(|| std::fs::read_to_string(file()).map(|t| parse(&t)).unwrap_or_default());
    u32::try_from(from).ok().and_then(|from| EARLIER.get(&from)).map_or(0, |p| p.peak)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Peak {
    size: u32,
    shipped: u32,
    made: u32,
    peak: u32,
}

/// The constructors' peaks of a file this wrote: `from size shipped made peak percent`, after a header.
fn parse(text: &str) -> BTreeMap<u32, Peak> {
    let row = |line: &str| {
        let mut f = line.split('\t');
        let from = u32::from_str_radix(f.next()?.strip_prefix("0x")?, 16).ok()?;
        let mut next = || f.next()?.parse().ok();
        Some((from, Peak { size: next()?, shipped: next()?, made: next()?, peak: next()? }))
    };
    text.lines().filter_map(row).collect()
}

fn written(peaks: &BTreeMap<u32, Peak>) -> String {
    let mut out = String::from("made_from\tobject_bytes\tshipped\tmade\tpeak\tpeak_percent_of_shipped\n");
    for (from, p) in peaks {
        let percent = u64::from(p.peak) * 100 / u64::from(p.shipped.max(1));
        out += &format!("{from:#x}\t{}\t{}\t{}\t{}\t{percent}\n", p.size, p.shipped, p.made, p.peak);
    }
    out
}

fn save(path: &Path, peaks: &BTreeMap<u32, Peak>) -> std::io::Result<()> {
    let new = path.with_extension("tsv.new");
    std::fs::write(&new, written(peaks))?;
    std::fs::rename(new, path)
}

/// The session's trace file, opened (and its folder made) on first use; `None` when it cannot be.
fn trace_file() -> Option<std::fs::File> {
    let dir = pengvin_core::paths::state_home().join("pool-trace");
    std::fs::create_dir_all(&dir).ok()?;
    let start = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let path = dir.join(format!("{start}-{}.tsv", std::process::id()));
    let mut f = std::fs::File::create(&path).ok()?;
    std::io::Write::write_all(&mut f, b"second\tmade_from\tused\tcount\n").ok()?;
    tracing::info!(path = %path.display(), "title pools: used counts traced every {TRACE} s");
    Some(f)
}

/// `PENGVIN_POOL_DUMP=<made_from hex>@<second>`: at that second of the watch, the pool's object storage and its
/// slot words (`[pool+0x28]`, one u32 each: the free list's next index and the taken bit `[pool+0x30]`) are
/// written to `<state home>/pool-dump/<made_from>-<pid>.bin`: u32 count, u32 object size, u32 taken mask, then
/// the slot words, then the objects. A diagnostic: which objects a pool holds, to compare with another runtime.
fn dump_asked() -> Option<(u32, u64)> {
    let v = std::env::var("PENGVIN_POOL_DUMP").ok()?;
    let (from, at) = v.split_once('@')?;
    Some((u32::from_str_radix(from.trim_start_matches("0x").trim_start_matches('+'), 16).ok()?, at.parse().ok()?))
}

fn dump(at: usize, from: u32) {
    let word = |at: usize| {
        let mut b = [0u8; 8];
        pengvin_linux::mem::read(at, &mut b).ok().map(|_| u64::from_le_bytes(b))
    };
    let (Some(storage), Some(slots), Some([size, count, _])) = (word(at), word(at + 0x28), read(at)) else { return };
    let mut mask = [0u8; 4];
    if pengvin_linux::mem::read(at + 0x30, &mut mask).is_err() {
        return;
    }
    let mut out = Vec::with_capacity(12 + count as usize * (4 + size as usize));
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&mask);
    let mut part = |from: u64, len: usize| {
        let start = out.len();
        out.resize(start + len, 0);
        for (i, chunk) in out[start..].chunks_mut(1 << 20).enumerate() {
            let _ = pengvin_linux::mem::read(from as usize + (i << 20), chunk);
        }
    };
    part(slots, count as usize * 4);
    part(storage, count as usize * size as usize);
    // The title's model reference counts (u16 per model index, the low 22 bits of a CBaseModelInfo's +120;
    // pointer at +0x77accc8, read by the unload loop at +0x5247b08): 4 Mi entries, appended after the objects.
    if from == 0x5ab_b987
        && let Some(refs) = word(super::BASE.load(std::sync::atomic::Ordering::Relaxed) + 0x77a_ccc8)
    {
        part(refs, 8 << 20);
    }
    let dir = pengvin_core::paths::state_home().join("pool-dump");
    let path = dir.join(format!("{from:x}-{}.bin", std::process::id()));
    match std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, &out)) {
        Ok(()) => tracing::info!(path = %path.display(), bytes = out.len(), "title pools: a pool dumped (PENGVIN_POOL_DUMP)"),
        Err(e) => tracing::warn!(%e, "title pools: the dump is not written"),
    }
}

fn watch() {
    let path = file();
    let asked = dump_asked();
    let mut trace = trace_file();
    let mut rows = String::new();
    let mut peaks = std::fs::read_to_string(&path).map(|t| parse(&t)).unwrap_or_default();
    let (mut second, mut moved, mut urgent, mut failed) = (0u64, false, false, false);
    loop {
        std::thread::sleep(EVERY);
        second += 1;
        let mut pools = POOLS.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((from, at)) = asked
            && second == at
            && let Some((&pool, _)) = pools.iter().find(|(_, p)| p.from == from)
        {
            dump(pool, from);
        }
        pools.retain(|&at, pool| {
            let Some([size, count, used]) = read(at) else { return false };
            if size != pool.size || count != pool.made {
                return false; // Freed, and something else is there now.
            }
            if second % TRACE == 0 && count >= TRACED_FROM && used <= count {
                rows += &format!("{second}\t{:#x}\t{used}\t{count}\n", pool.from);
            }
            if used > pool.peak && used <= count {
                pool.peak = used;
                let best = peaks.entry(pool.from).or_insert(Peak { size, shipped: pool.shipped, made: count, peak: 0 });
                if used > best.peak || best.made != count {
                    *best = Peak { size, shipped: pool.shipped, made: count, peak: used.max(best.peak) };
                    moved = true;
                }
                let percent = u64::from(used) * 100 / u64::from(count);
                if count >= 64 && percent >= WARN && percent / 10 > pool.warned {
                    pool.warned = percent / 10;
                    urgent = true;
                    tracing::warn!(
                        made_from = format_args!("+{:#x}", pool.from),
                        used,
                        count,
                        percent,
                        shipped = pool.shipped,
                        "title pools: one is filling up"
                    );
                }
            }
            true
        });
        if second == 30 || second % LIST == 0 {
            let bytes = |count: fn(&Pool) -> u32| {
                pools.values().map(|p| u64::from(count(p)) * u64::from(p.size)).sum::<u64>() >> 20
            };
            let mut fullest: Vec<_> = pools.values().filter(|p| p.made >= 64).collect();
            fullest.sort_by_key(|p| std::cmp::Reverse(u64::from(p.peak) * 1000 / u64::from(p.made)));
            let top: Vec<_> =
                fullest.iter().take(12).map(|p| format!("+{:#x} {}/{}", p.from, p.peak, p.made)).collect();
            tracing::info!(
                pools = pools.len(),
                shipped_mib = bytes(|p| p.shipped),
                made_mib = bytes(|p| p.made),
                fullest = top.join(", "),
                "title pools: peaks so far"
            );
        }
        drop(pools);
        if !rows.is_empty() {
            if let Some(f) = trace.as_mut()
                && std::io::Write::write_all(f, rows.as_bytes()).is_err()
            {
                trace = None;
            }
            rows.clear();
        }
        // At once for one that fills: the title may not live ten seconds more.
        if moved && (urgent || second % WRITE == 0) {
            (moved, urgent) = (false, false);
            if let Err(e) = save(&path, &peaks)
                && !failed
            {
                failed = true;
                tracing::warn!(%e, path = %path.display(), "title pools: the peaks are not kept");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_peaks_read_back_as_written() {
        let peaks = BTreeMap::from([(0x5ab_a504, Peak { size: 80, shipped: 11000, made: 88000, peak: 12000 })]);
        assert_eq!(parse(&written(&peaks)), peaks);
        assert!(parse("made_from\tx\nnonsense\n").is_empty());
    }
}
