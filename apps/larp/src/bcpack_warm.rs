//! `larp.exe bcpack-warm`: open the BCPack decoded-result cache and print
//! what is already in it, without starting the title. New entries are only
//! stored by real runs (each BCPack request that hits a file source is
//! written back), so this subcommand is a status probe and a background-
//! thread kick-off, not a decoder.
//!
//! `--cap-gb N` overrides `LARP_DSTORAGE_CACHE_GB` for the duration of the
//! process; the setting is read by `store::open` when it first sees it.
//! `--wait SECONDS` caps how long the main thread waits for the background
//! read of `index.bin` to finish before the counters are printed; the
//! thread that opens the cache always finishes on its own.
//!
//! `--list <GAME_DIR>` is a separate mode: it does not touch the cache at
//! all, just walks the folder and reports one line per candidate extension
//! (`.bcpk`, `.dds`, `.bin`, ...) with file count and bytes. A launcher
//! uses that to size `--cap-gb` before a real warm run.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use larp_hle::modules::dstorage::{self, CacheState};

const CANDIDATE_EXTS: &[&str] = &[
    "bcpk", "bc7", "bc3", "bc1", "dds", "tex", "bin", "blob", "pak", "arc", "stream",
];

pub(crate) fn run(cap_gb: Option<u32>, wait_secs: u32, list: Option<PathBuf>) -> Result<()> {
    if let Some(game_dir) = list {
        return run_list(&game_dir);
    }
    run_warm(cap_gb, wait_secs)
}

fn run_warm(cap_gb: Option<u32>, wait_secs: u32) -> Result<()> {
    if let Some(gb) = cap_gb {
        // SAFETY: single-threaded here, before the store thread starts.
        unsafe { std::env::set_var("LARP_DSTORAGE_CACHE_GB", gb.to_string()); }
    }
    let config = larp_core::Config::load().context("load larp config")?;
    let dir = config
        .cache_subdir("dstorage")
        .context("create dstorage cache subdir")?;
    println!("dstorage cache: {}", dir.display());
    dstorage::open_cache(dir);

    let deadline = std::time::Instant::now() + Duration::from_secs(wait_secs.into());
    loop {
        let stats = dstorage::cache_stats();
        match stats.state {
            CacheState::Ready | CacheState::Failed => {
                print_stats(&stats);
                return Ok(());
            }
            _ => {}
        }
        if std::time::Instant::now() >= deadline {
            print_stats(&stats);
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn print_stats(stats: &dstorage::CacheStats) {
    let state = match stats.state {
        CacheState::Off => "off",
        CacheState::Loading => "loading",
        CacheState::Ready => "ready",
        CacheState::Failed => "failed",
    };
    let gib = |bytes: u64| (bytes as f64) / (1u64 << 30) as f64;
    println!("state   : {state}");
    println!("entries : {}", stats.entries);
    println!("data    : {:.2} GiB", gib(stats.data_bytes));
    println!("cap     : {:.2} GiB", gib(stats.cap_bytes));
    println!("full    : {}", stats.full);
    println!("writing : {}", stats.writing);
    println!("queued  : {}", stats.pending);
}

fn run_list(game_dir: &Path) -> Result<()> {
    anyhow::ensure!(
        game_dir.is_dir(),
        "{} is not a directory",
        game_dir.display()
    );
    println!("scanning: {}", game_dir.display());

    let mut counts = std::collections::HashMap::<String, (u64, u64)>::new();
    let mut total_files: u64 = 0;
    let mut total_bytes: u64 = 0;
    let mut max_depth: u32 = 0;
    walk(game_dir, 0, &mut |path, size, depth| {
        let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
            return;
        };
        let lower = ext.to_ascii_lowercase();
        if !CANDIDATE_EXTS.contains(&lower.as_str()) {
            return;
        }
        let entry = counts.entry(lower).or_insert((0, 0));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = entry.1.saturating_add(size);
        total_files = total_files.saturating_add(1);
        total_bytes = total_bytes.saturating_add(size);
        if depth > max_depth {
            max_depth = depth;
        }
    })
    .with_context(|| format!("walk {}", game_dir.display()))?;

    let gib = |bytes: u64| (bytes as f64) / (1u64 << 30) as f64;
    let mut sorted: Vec<_> = counts.into_iter().collect();
    sorted.sort_by(|a, b| b.1.1.cmp(&a.1.1));
    for (ext, (files, bytes)) in &sorted {
        println!("{ext:8} {files:8}  {:>8.3} GiB", gib(*bytes));
    }
    println!("--");
    println!("total   {total_files:8}  {:>8.3} GiB  depth {max_depth}", gib(total_bytes));
    Ok(())
}

fn walk(
    dir: &Path,
    depth: u32,
    on_file: &mut impl FnMut(&Path, u64, u32),
) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let ty = match entry.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        if ty.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ty.is_dir() {
            if let Err(err) = walk(&path, depth + 1, on_file) {
                tracing::warn!(dir = %path.display(), %err, "skip subdir");
            }
        } else if ty.is_file() {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            on_file(&path, size, depth);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_reports_files_by_extension() {
        let tmp = std::env::temp_dir().join("larp_bcpack_warm_walk_test");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("a/b")).unwrap();
        std::fs::write(tmp.join("one.bcpk"), b"abc").unwrap();
        std::fs::write(tmp.join("a/two.dds"), b"defg").unwrap();
        std::fs::write(tmp.join("a/b/three.bin"), b"hij").unwrap();
        std::fs::write(tmp.join("a/b/skip.txt"), b"ignored").unwrap();

        let mut hits = Vec::new();
        walk(&tmp, 0, &mut |path, size, depth| {
            if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
                hits.push((ext.to_ascii_lowercase(), size, depth));
            }
        })
        .unwrap();

        hits.sort();
        let exts: Vec<&str> = hits.iter().map(|(e, _, _)| e.as_str()).collect();
        assert!(exts.contains(&"bcpk"));
        assert!(exts.contains(&"dds"));
        assert!(exts.contains(&"bin"));
        assert!(exts.contains(&"txt")); // walk reports every file, caller filters
        let max_depth = hits.iter().map(|(_, _, d)| *d).max().unwrap();
        assert_eq!(max_depth, 2);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn candidate_exts_list_is_lowercase() {
        for ext in CANDIDATE_EXTS {
            assert_eq!(ext.to_ascii_lowercase().as_str(), *ext);
        }
    }
}
