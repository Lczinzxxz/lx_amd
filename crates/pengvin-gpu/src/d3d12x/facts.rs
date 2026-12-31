use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};

const MAGIC: &[u8; 16] = b"pengvin facts 01";
const HEAD: usize = 16 + 32 + 32;
const RECORD: usize = 16 + 1;
const SHARDS: usize = 16;
const FILE: &str = "shader-facts";

#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum Fact {
    NeverSplits = 1,
    WavesShown = 2,
    GridOfMeshes = 3,
    GridOfPixels = 4,
}

pub(super) struct About(blake3::Hasher);

impl About {
    pub fn word(&mut self, word: u32) -> &mut Self {
        self.0.update(&word.to_le_bytes());
        self
    }

    pub fn all(&mut self, what: &dyn std::fmt::Debug) -> &mut Self {
        let _ = write!(self.0, "{what:?}");
        self
    }
}

type Facts = HashMap<u128, u8>;

static KEPT: RwLock<Option<Facts>> = RwLock::new(None);
static FOUND: [Mutex<Option<Facts>>; SHARDS] = [const { Mutex::new(None) }; SHARDS];
static OVER: AtomicBool = AtomicBool::new(false);

fn build() -> &'static [u8; 32] {
    static BUILD: OnceLock<[u8; 32]> = OnceLock::new();
    BUILD.get_or_init(|| {
        let mut hasher = blake3::Hasher::new();
        if let Ok(exe) = std::env::current_exe().and_then(std::fs::metadata) {
            for part in pengvin_linux::file_at::stamp(&exe) {
                hasher.update(&part.to_le_bytes());
            }
        }
        hasher.finalize().into()
    })
}

pub(super) fn known(fact: Fact, code: &[u8], about: impl FnOnce(&mut About), find: impl FnOnce() -> Option<u8>) -> Option<u8> {
    if OVER.load(Ordering::Acquire) {
        return find();
    }
    let mut key = About(blake3::Hasher::new());
    key.0.update(&[fact as u8]).update(&(code.len() as u64).to_le_bytes()).update(code);
    about(&mut key);
    let mut bytes = [0; 16];
    key.0.finalize_xof().fill(&mut bytes);
    let key = u128::from_le_bytes(bytes);
    let kept = KEPT.read().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|kept| kept.get(&key).copied());
    let shard = &FOUND[key as usize % SHARDS];
    let found = || shard.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|found| found.get(&key).copied());
    kept.or_else(found).or_else(|| {
        let value = find()?;
        shard.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(key, value);
        Some(value)
    })
}

fn path() -> PathBuf {
    super::object_store::resolve_object_store_dir().join(FILE)
}

fn parse(bytes: &[u8]) -> Option<Facts> {
    let (head, records) = bytes.split_at_checked(HEAD)?;
    let is_whole = head[..16] == *MAGIC && head[16..48] == *build() && head[48..] == *blake3::hash(records).as_bytes();
    is_whole.then(|| {
        records
            .as_chunks::<RECORD>()
            .0
            .iter()
            .map(|record| (u128::from_le_bytes(*record.first_chunk().unwrap()), record[16]))
            .collect()
    })
}

pub(super) fn read_ahead() {
    let spawned = pengvin_linux::thread::spawn(pengvin_linux::thread::Class::Io, "shader facts", 0, || {
        if let Some(facts) = std::fs::read(path()).ok().and_then(|bytes| parse(&bytes)) {
            tracing::info!(facts = facts.len(), "shader facts: what the last launch found of the title's shaders");
            *KEPT.write().unwrap_or_else(|e| e.into_inner()) = Some(facts);
        }
    });
    if let Err(error) = spawned {
        tracing::warn!(%error, "shader facts: found again in this launch");
    }
}

fn write(path: &Path, facts: &Facts) -> io::Result<()> {
    let mut records = Vec::with_capacity(facts.len() * RECORD);
    for (key, value) in facts {
        records.extend_from_slice(&key.to_le_bytes());
        records.push(*value);
    }
    let own = path.with_extension(format!("{}", std::process::id()));
    let mut file = std::fs::File::create(&own)?;
    file.write_all(MAGIC)?;
    file.write_all(build())?;
    file.write_all(blake3::hash(&records).as_bytes())?;
    file.write_all(&records)?;
    drop(file);
    std::fs::rename(&own, path)
}

pub fn load_is_over() {
    if OVER.swap(true, Ordering::AcqRel) {
        return;
    }
    pengvin_vk::footprint::world_begins();
    let mut facts = KEPT.write().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    let kept = facts.len();
    for shard in &FOUND {
        facts.extend(shard.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default());
    }
    if facts.len() == kept {
        return;
    }
    let path = path();
    match write(&path, &facts) {
        Ok(()) => tracing::info!(kept, facts = facts.len(), "shader facts: kept for the next launch"),
        Err(error) => tracing::warn!(path = %path.display(), %error, "shader facts: found again in the next launch"),
    }
}
