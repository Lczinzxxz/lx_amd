use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{ObjectStore, catalog, catalog::Driver, idle_directory, receipts::Stages};

type Key = [u8; 32];
type Inode = (u64, u64);

#[derive(Default)]
struct Group {
    names: Vec<PathBuf>,
    bytes: u64,
    value: u64,
    protected: bool,
    active: Option<Key>,
}

pub(super) struct Active {
    stages: std::sync::Arc<Stages>,
    dirs: [File; 3],
}

impl Active {
    pub(super) fn of(store: &ObjectStore) -> Option<Self> {
        let stages = store.catalog.as_ref()?.receipts.stages.clone();
        if stages.retired().is_empty() {
            return None;
        }
        let lease = |i: usize| store.leases[i].as_ref()?.try_clone().ok();
        Some(Self { stages, dirs: [lease(0)?, lease(1)?, lease(2)?] })
    }

    fn exclusive(self) -> Option<Self> {
        self.dirs.iter().all(|dir| dir.try_lock().is_ok()).then_some(self)
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        for dir in &self.dirs {
            let _ = dir.lock_shared();
        }
    }
}

fn directories(base: &Path) -> Vec<(String, Vec<PathBuf>)> {
    let mut found: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for file in std::fs::read_dir(base).into_iter().flatten().flatten() {
        if !file.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Ok(name) = file.file_name().into_string() else {
            continue;
        };
        let id = name.strip_suffix("-merged").unwrap_or(&name);
        if id != name && !id.starts_with("v2-") {
            continue;
        }
        if id == "translations-v1"
            || ["v1-", "v2-", "spirv-v1-"].iter().any(|p| {
                id.strip_prefix(p)
                    .is_some_and(|s| s.len() == 16 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            })
        {
            found.entry(id.to_string()).or_default().push(file.path());
        }
    }
    found.into_iter().collect()
}

/// The volume's serial number and the file's index on it; opened for its attributes only.
#[cfg(windows)]
fn file_number(path: &Path) -> Option<Inode> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(file: *mut std::ffi::c_void, info: *mut [u32; 13]) -> i32;
    }
    let file = std::fs::OpenOptions::new().access_mode(0).open(path).ok()?;
    // BY_HANDLE_FILE_INFORMATION is 13 DWORDs: the serial at 7, the index's halves at 11 and 12.
    let mut info = [0u32; 13];
    // SAFETY: an open handle and an out-buffer of the structure's size.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    (ok != 0).then(|| (u64::from(info[7]), u64::from(info[11]) << 32 | u64::from(info[12])))
}

fn priority(used: u64, cost: u64, count: u64, now: u64) -> u64 {
    let age = now.saturating_sub(used) / 3600;
    (1_000 + cost.min(120_000_000))
        .saturating_mul(count.min(100) + 1)
        .saturating_mul(1000)
        / (age + 1)
}

pub(super) fn last_size(base: &Path) -> Option<u64> {
    let bytes = std::fs::read(base.join("budget.bin")).ok()?;
    Some(u64::from_le_bytes(bytes.get(8..)?.try_into().ok()?))
}

pub(super) fn maintain(
    base: &Path,
    open: &[String],
    peers: &[String],
    driver: Option<Driver>,
    limit: u64,
    active: Option<Active>,
) {
    let last = base.join("budget.bin");
    if last
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|t| t.as_secs() < 600)
        && std::fs::read(&last).is_ok_and(|bytes| bytes.len() == 16 && bytes[..8] == limit.to_le_bytes())
    {
        return;
    }
    prune(base, open, peers, driver, limit, active);
}

/// Number of most-recently-used idle `v2-*` / `spirv-v1-*` store identities spared from whole-store
/// retirement when trimming over budget, keeping cross-version reuse (`previous_stores` / `peers`)
/// and recent rollbacks warm before falling back to per-file eviction.
pub(super) const KEEP_RECENT_IDLE_STORES: usize = 2;

fn mtime_secs(m: &std::fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        m.mtime().max(0) as u64
    }
    #[cfg(not(unix))]
    {
        m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
    }
}
/// How long the stores of the last replaced driver build stay after their last use, whatever the
/// budget: the new build cannot load them, and only going back to the old one would. Those of
/// builds before it go at once.
const REPLACED_KEPT_SECS: u64 = 3 * 24 * 3600;
const REPLACED_KEPT_LOW_DISK_SECS: u64 = 24 * 3600;
const LOW_DISK: u64 = 10 << 30;

fn dir_recency(name: &str, dirs: &[PathBuf], store_used: &HashMap<String, u64>) -> u64 {
    let db_used = store_used.get(name).copied().unwrap_or(0);
    let fs_mtime = dirs
        .iter()
        .filter_map(|d| d.metadata().ok())
        .map(|m| mtime_secs(&m))
        .max()
        .unwrap_or(0);
    db_used.max(fs_mtime)
}

fn retire_dirs(
    dirs: &mut Vec<PathBuf>,
    groups: &mut HashMap<Inode, Group>,
    total: &mut u64,
    removed_roots: &mut Vec<PathBuf>,
    removed_keys: &mut HashSet<Key>,
    retired_stores: &mut usize,
) -> bool {
    let mut removed_here = Vec::new();
    let mut partial_here = Vec::new();
    dirs.retain(|path| {
        if std::fs::remove_dir_all(path).is_ok() || matches!(path.try_exists(), Ok(false)) {
            removed_here.push(path.clone());
            false
        } else {
            partial_here.push(path.clone());
            true
        }
    });
    let any_survived = !dirs.is_empty();
    if !removed_here.is_empty() || !partial_here.is_empty() {
        groups.retain(|_, group| {
            group.names.retain(|file| {
                let deleted = removed_here.iter().any(|root| file.starts_with(root))
                    || (partial_here.iter().any(|root| file.starts_with(root))
                        && matches!(file.try_exists(), Ok(false)));
                if deleted {
                    if any_survived
                        && let Some(key) = file
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .and_then(|s| blake3::Hash::from_hex(s).ok())
                    {
                        removed_keys.insert(*key.as_bytes());
                    }
                    return false;
                }
                true
            });
            if group.names.is_empty() {
                *total = total.saturating_sub(group.bytes);
                false
            } else {
                true
            }
        });
        removed_roots.extend(removed_here);
    }
    if dirs.is_empty() {
        *retired_stores += 1;
        true
    } else {
        false
    }
}

pub(super) fn prune(
    base: &Path,
    open: &[String],
    peers: &[String],
    driver: Option<Driver>,
    limit: u64,
    current: Option<Active>,
) {
    let Some(_guard) = idle_directory(base) else { return };
    let now = SystemTime::now();
    for name in open {
        let _ = File::open(base.join(name)).and_then(|f| f.set_modified(now));
    }
    let now = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let store_info = catalog::store_info(base);
    let mut entries = Vec::new();
    let mut leases = Vec::new();
    let mut idle_v2: Vec<(u64, usize)> = Vec::new();
    let mut idle_spirv: HashMap<String, (u64, usize)> = HashMap::new();

    for (name, dirs) in directories(base) {
        let active = open.contains(&name);
        let lock = (!active)
            .then(|| dirs.iter().map(|d| idle_directory(d)).collect::<Option<Vec<_>>>())
            .flatten();
        let protected = lock.is_none();
        if let Some(lock) = lock {
            leases.extend(lock);
            if name.starts_with("v1-") {
                for path in dirs {
                    let _ = std::fs::remove_dir_all(path);
                }
                continue;
            }
        }
        let recency = dir_recency(&name, &dirs, &store_info.used);
        let idx = entries.len();
        if !protected {
            if name.starts_with("v2-") {
                idle_v2.push((recency, idx));
            } else if name.starts_with("spirv-v1-") {
                idle_spirv.insert(name.clone(), (recency, idx));
            }
        }
        entries.push((name, dirs, active, protected));
    }

    let stats = catalog::priorities(base);
    let mut groups: HashMap<Inode, Group> = HashMap::new();
    let mut idle = Vec::new();
    let mut total = 0;
    for (_name, dirs, active, protected) in &entries {
        let mut pending = dirs.clone();
        while let Some(path) = pending.pop() {
            let recent = path.metadata().map_or(0, |m| mtime_secs(&m));
            for entry in path.read_dir().into_iter().flatten().flatten() {
                let Ok(meta) = entry.metadata() else { continue };
                if meta.is_dir() {
                    pending.push(entry.path());
                    continue;
                }
                if !meta.is_file() {
                    continue;
                }
                let file = entry.path();
                let Some(ext) = file.extension() else { continue };
                if ext != "sobj" && ext != "zst" {
                    continue;
                }
                #[cfg(unix)]
                let (id, disk_bytes) = {
                    use std::os::unix::fs::MetadataExt;
                    ((meta.dev(), meta.ino()), meta.blocks() * 512)
                };
                #[cfg(not(unix))]
                let (id, disk_bytes) = {
                    use std::hash::{Hash, Hasher};
                    // One file may have a name in both of a set's directories: its number on the disk makes it one.
                    let id = file_number(&file).unwrap_or_else(|| {
                        let mut h = std::collections::hash_map::DefaultHasher::new();
                        file.hash(&mut h);
                        (0, h.finish())
                    });
                    (id, meta.len())
                };
                let group = groups.entry(id).or_insert_with(|| {
                    total += disk_bytes;
                    Group {
                        bytes: disk_bytes,
                        ..Group::default()
                    }
                });
                let key = file
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| blake3::Hash::from_hex(s).ok());
                let (used, cost, hits) = key.and_then(|key| stats.get(key.as_bytes()).copied()).unwrap_or((
                    mtime_secs(&meta),
                    0,
                    0,
                ));
                if *active && current.is_some() && ext == "sobj"
                    && path.parent().is_some_and(|dir| dirs.iter().any(|root| dir == root))
                    && let Some(key) = key
                {
                    group.protected |= group.active.replace(*key.as_bytes()).is_some_and(|old| old != *key.as_bytes());
                } else {
                    group.protected |= *protected || (ext == "zst" && now.saturating_sub(used) < 60);
                }
                group.value = group.value.max(priority(used.max(recent), cost, hits, now));
                group.names.push(file);
            }
        }
        if !*protected {
            idle.extend(dirs.iter().cloned());
        }
    }

    let mut retired_stores = 0usize;
    let mut removed = HashSet::<Key>::new();
    let kept_secs = if pengvin_linux::sys::disk_free(base) < LOW_DISK {
        REPLACED_KEPT_LOW_DISK_SECS
    } else {
        REPLACED_KEPT_SECS
    };
    let mut replaced: Vec<(u64, usize, Driver)> = idle_v2
        .iter()
        .filter_map(|&(used, idx)| {
            let old = *store_info.driver_of.get(&entries[idx].0)?;
            driver.is_some_and(|new| new.replaces(&old)).then_some((used, idx, old))
        })
        .collect();
    let last = replaced.iter().max_by_key(|(used, ..)| *used).map(|&(.., old)| old);
    replaced.retain(|(used, _, old)| Some(*old) != last || now.saturating_sub(*used) > kept_secs);
    let replaced: HashSet<usize> = replaced.into_iter().map(|(_, idx, _)| idx).collect();
    if total > limit || !replaced.is_empty() {
        // Retire stores of replaced driver builds and, when over budget, the oldest excess idle
        // ones, as matched (v2, spirv-v1) units so hardlinked files are freed together and stale
        // identities do not stay half-removed; under budget, all other idle stores stay untouched.
        let mut spirv_refs: HashMap<String, usize> = HashMap::new();
        let mut protected_spirv: HashSet<String> = open
            .iter()
            .filter(|name| name.starts_with("spirv-v1-"))
            .cloned()
            .collect();
        for (name, _, _, protected) in &entries {
            if name.starts_with("v2-")
                && let Some(spirv) = store_info.spirv_of.get(name)
            {
                *spirv_refs.entry(spirv.clone()).or_default() += 1;
            } else if name.starts_with("spirv-v1-") && *protected {
                protected_spirv.insert(name.clone());
            }
        }
        // Do not retire a v2-* store while its paired spirv-v1-* is actively locked/protected:
        // its hardlinked files would not be freed anyway and its store row identifies the peer.
        idle_v2.retain(|&(_, idx)| {
            !store_info
                .spirv_of
                .get(&entries[idx].0)
                .is_some_and(|spirv| protected_spirv.contains(spirv))
        });
        let preferred_store = |idx: usize| -> bool {
            let name = &entries[idx].0;
            peers.contains(name)
                || store_info
                    .spirv_of
                    .get(name)
                    .is_some_and(|spirv| peers.contains(spirv))
        };
        idle_v2.sort_unstable_by(|a, b| {
            preferred_store(b.1)
                .cmp(&preferred_store(a.1))
                .then_with(|| b.0.cmp(&a.0))
        });
        let mut retire_candidates: Vec<(u64, usize)> = idle_v2
            .iter()
            .filter(|(_, idx)| !replaced.contains(idx))
            .skip(KEEP_RECENT_IDLE_STORES)
            .chain(idle_v2.iter().filter(|(_, idx)| replaced.contains(idx)))
            .copied()
            .collect();
        let retiring_v2: HashSet<usize> = retire_candidates.iter().map(|&(_, idx)| idx).collect();
        let kept_spirv_names: HashSet<&str> = entries
            .iter()
            .enumerate()
            .filter(|(idx, (name, _, _, _))| name.starts_with("v2-") && !retiring_v2.contains(idx))
            .filter_map(|(_, (name, _, _, _))| store_info.spirv_of.get(name).map(String::as_str))
            .collect();
        let kept_spirv = idle_spirv
            .keys()
            .filter(|name| kept_spirv_names.contains(name.as_str()))
            .count();
        let mut orphan_spirv: Vec<(u64, usize)> = idle_spirv
            .iter()
            .filter(|(name, _)| spirv_refs.get(*name).copied().unwrap_or(0) == 0)
            .map(|(_, &pair)| pair)
            .collect();
        let keep_orphans = KEEP_RECENT_IDLE_STORES.saturating_sub(kept_spirv);
        if orphan_spirv.len() > keep_orphans {
            orphan_spirv.sort_unstable_by(|a, b| {
                preferred_store(b.1)
                    .cmp(&preferred_store(a.1))
                    .then_with(|| b.0.cmp(&a.0))
            });
            retire_candidates.extend_from_slice(&orphan_spirv[keep_orphans..]);
        }
        retire_candidates.sort_unstable_by(|a, b| {
            replaced
                .contains(&b.1)
                .cmp(&replaced.contains(&a.1))
                .then_with(|| preferred_store(a.1).cmp(&preferred_store(b.1)))
                .then_with(|| a.0.cmp(&b.0))
        });
        let mut removed_roots: Vec<PathBuf> = Vec::new();
        for (_, idx) in retire_candidates {
            if total <= limit && !replaced.contains(&idx) {
                break;
            }
            if !retire_dirs(&mut entries[idx].1, &mut groups, &mut total, &mut removed_roots, &mut removed, &mut retired_stores) {
                continue;
            }
            if let Some(spirv_name) = store_info.spirv_of.get(&entries[idx].0)
                && let Some(count) = spirv_refs.get_mut(spirv_name)
            {
                *count = count.saturating_sub(1);
                if *count == 0
                    && let Some((_, spirv_idx)) = idle_spirv.remove(spirv_name)
                {
                    retire_dirs(&mut entries[spirv_idx].1, &mut groups, &mut total, &mut removed_roots, &mut removed, &mut retired_stores);
                }
            }
        }
        if !removed_roots.is_empty() {
            idle.retain(|dir| !removed_roots.contains(dir));
        }
    }

    tracing::info!(bytes = total, limit, retired_stores, "shader cache budget");
    let measure = |bytes: u64| {
        let _ = std::fs::write(
            base.join("budget.bin"),
            [limit.to_le_bytes(), bytes.to_le_bytes()].concat(),
        );
    };
    if total > limit {
        let mut candidates: Vec<_> = groups.into_values().filter(|g| !g.protected).collect();
        candidates.sort_unstable_by_key(|g| g.value.saturating_mul(g.names.len() as u64));
        let current = current.and_then(Active::exclusive);
        for group in candidates {
            if total <= limit {
                break;
            }
            let _lease = if let Some(key) = group.active {
                let Some(active) = &current else { continue };
                let retired = active.stages.retired();
                if !retired.contains(&key) {
                    continue;
                }
                Some(retired)
            } else {
                None
            };
            let mut freed = true;
            for file in group.names {
                if std::fs::remove_file(&file).is_err() {
                    freed = false;
                    continue;
                }
                if let Some(key) = file
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| blake3::Hash::from_hex(s).ok())
                {
                    removed.insert(*key.as_bytes());
                }
            }
            if freed {
                total = total.saturating_sub(group.bytes);
            }
        }
        drop(current);
        for dir in idle {
            for sub in dir.read_dir().into_iter().flatten().flatten() {
                let _ = std::fs::remove_dir(sub.path());
            }
            let _ = std::fs::remove_dir(dir);
        }
    }
    // Release exclusive directory locks before SQLite cleanup/compaction so another build starting
    // concurrently is not blocked on `lock_shared()` while catalog rows are pruned.
    drop(leases);
    measure(total);
    if !removed.is_empty() {
        catalog::discard_missing(base, &removed);
        tracing::info!(bytes = total, limit, evicted = removed.len(), "shader cache trimmed");
    }
    catalog::prune_orphaned(base, open);
}
