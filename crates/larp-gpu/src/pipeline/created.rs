//! Every pipeline the title creates, kept on disk as the title described
//! it with the containers of its shaders, so that the next start can make
//! the host pipeline of each before the title creates it (`make::listed`).
//!
//! The title creates its whole set while it loads, the same in every run:
//! some 60,000 in its first seconds, before its menu (54,474 vertex and
//! pixel pipelines, its 2,682 compute, 2,829 with a mesh stage), and some
//! 23,500 after the start is pressed, about 23 s before its world's first
//! frame (21,984 of them with a mesh stage: the world's materials); tens
//! more in minutes of play. It never says which of
//! them a place in the world draws with: its own are precompiled, so it
//! creates every permutation and binds what it needs. Compiled anew the
//! second batch takes minutes (3.5 of them on 32 threads) and
//! the title gives it 23 seconds; with this list they are compiled while
//! the menu shows.
//!
//! A record is one creation: its shaders by stage and container hash, then
//! the subobjects of its stream that the graphics state reads
//! (`GraphicsState::read`), as the title passed them, with an input
//! layout's elements and names written out in place of its pointers. A
//! record replayed goes through the same reading as the title's call, so
//! the list outlives a change to how those subobjects are read, and a
//! change to the translator. A subobject type the reading newly takes is
//! not in the records written before: the runs after such a change list
//! those creations again, and the files are then to be deleted for a run
//! to write anew.
//!
//! Three files beside the pipelines' blobs. [`FILE`]: [`TAG`], then each record
//! behind its length. [`SHADERS_FILE`]: the containers the records name.
//! [`QUADS_FILE`]: the keys of the pipelines a draw asked a quad mask
//! variant of, which the title says only at the draw ([`note_quad`]). A
//! run appends what the files lack; creations are told apart by the key a
//! title pipeline has across runs (`make::key_of`: the title's bytes can
//! differ in their padding). The creating thread only puts its record
//! aside ([`note`]); the files are read and written by whoever saves
//! ([`save`]: the blobs' writer, and the end). A run's first save scans the files
//! and works out every record's key, on the saving thread. A file's
//! reading ends at the first record that does not read (one a kill cut
//! short), and the next append writes over it.

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::PCSTR;

use super::Shader;
use super::host::GraphicsState;

#[path = "created/prepare_proof.rs"]
mod prepare_proof;
pub(crate) use prepare_proof::PrepareProof;
pub(super) use prepare_proof::prepare_proof;

const FILE: &str = "created-pipelines.bin";
const TAG: &[u8; 8] = b"VICPSOS1";
/// The containers of the listed creations' shaders, each behind its length.
const SHADERS_FILE: &str = "created-shaders.bin";
const SHADERS_TAG: &[u8; 8] = b"VICPSHD1";
const CATALOG_BUFFER_CAPACITY: usize = 64 * 1024;
/// The keys of the pipelines a draw asked a quad mask variant of, a line each.
const QUADS_FILE: &str = "quad-pipelines.txt";
/// The keys of the graphics pipelines a draw actually used, a line each.
const DRAWN_FILE: &str = "drawn-pipelines.txt";
/// First-use keys are appended in order. Bound speculative startup work and residency.
const DEFAULT_DRAWN_TO_PREFETCH: usize = 768;
const ROOMY_DRAWN_TO_PREFETCH: usize = 1536;
const MAX_DRAWN_TO_PREFETCH: usize = 2048;

/// The stages a record names, by their number in it.
const STAGES: [&str; 8] = ["vertex", "pixel", "domain", "hull", "geometry", "compute", "amplification", "mesh"];

/// The input layout's subobject type: the one whose data is pointers.
const INPUT_LAYOUT: u32 = 12;

/// One creation, taken down while the title's description is read.
pub(crate) struct Record {
    /// Per shader: its stage's number, then its container hash.
    shaders: Vec<u8>,
    count: u8,
    /// The subobjects of a stream, each as its type, its length and its
    /// data; `None` for a description that is no stream.
    state: Option<Vec<u8>>,
}

impl Record {
    pub(crate) fn new(stream: bool) -> Record {
        Record { shaders: Vec::new(), count: 0, state: stream.then(Vec::new) }
    }

    pub(crate) fn shader(&mut self, s: &Shader) {
        let (Some(stage), Ok(hash)) = (STAGES.iter().position(|&n| n == s.stage), u64::from_str_radix(&s.hash, 16))
        else {
            return;
        };
        self.shaders.push(stage as u8);
        self.shaders.extend_from_slice(&hash.to_le_bytes());
        self.count += 1;
    }

    /// Takes down a subobject the graphics state read.
    ///
    /// # Safety
    /// `at` points at a whole subobject of type `kind`, `size` bytes long.
    pub(crate) unsafe fn subobject(&mut self, kind: u32, at: *const u8, size: usize) {
        let Some(state) = &mut self.state else { return };
        let mut data = Vec::new();
        if kind == INPUT_LAYOUT {
            // SAFETY: an input layout's description lies at +8; its
            // elements and their names are the title's, alive for the call.
            unsafe {
                let layout = at.add(8).cast::<D3D12_INPUT_LAYOUT_DESC>().read_unaligned();
                if layout.pInputElementDescs.is_null() {
                    return;
                }
                let elements = std::slice::from_raw_parts(layout.pInputElementDescs, layout.NumElements as usize);
                data.extend_from_slice(&layout.NumElements.to_le_bytes());
                for e in elements {
                    let name = CStr::from_ptr(e.SemanticName.0.cast()).to_bytes();
                    data.extend_from_slice(&(name.len() as u32).to_le_bytes());
                    data.extend_from_slice(name);
                    for field in [
                        e.SemanticIndex,
                        e.Format.0 as u32,
                        e.InputSlot,
                        e.AlignedByteOffset,
                        e.InputSlotClass.0 as u32,
                        e.InstanceDataStepRate,
                    ] {
                        data.extend_from_slice(&field.to_le_bytes());
                    }
                }
            }
        } else {
            // SAFETY: the caller's subobject; its data begins at +4.
            data.extend_from_slice(unsafe { std::slice::from_raw_parts(at.add(4), size.saturating_sub(4)) });
        }
        state.extend_from_slice(&kind.to_le_bytes());
        state.extend_from_slice(&(data.len() as u32).to_le_bytes());
        state.extend_from_slice(&data);
    }

    fn body(&self) -> Vec<u8> {
        let mut body = vec![self.count];
        body.extend_from_slice(&self.shaders);
        body.push(u8::from(self.state.is_some()));
        body.extend_from_slice(self.state.as_deref().unwrap_or_default());
        body
    }
}

/// This run's creations: their keys and their shaders' hashes, and what
/// of them is not looked up in the files yet (records by key, containers
/// by hash); and the pipelines a draw asked a quad mask variant of.
#[derive(Default)]
struct Noted {
    keys: HashSet<String>,
    fresh: Vec<(String, Vec<u8>)>,
    shaders: HashSet<String>,
    fresh_shaders: Vec<Arc<Shader>>,
    quads: HashSet<String>,
    fresh_quads: Vec<String>,
    drawn: HashSet<String>,
    fresh_drawn: Vec<String>,
}

impl Noted {
    fn note(&mut self, key: &str, record: &Record, shaders: &[Arc<Shader>]) {
        if self.keys.insert(key.to_owned()) {
            self.fresh.push((key.to_owned(), record.body()));
            for shader in shaders {
                if self.shaders.insert(shader.hash.clone()) {
                    self.fresh_shaders.push(Arc::clone(shader));
                }
            }
        }
    }
}

static NOTED: Mutex<Option<Noted>> = Mutex::new(None);

/// The title created the pipeline with `key`, described by `record`, of
/// `shaders`: put aside for the next save, with the containers of its
/// shaders, if this run has not seen the key. Nothing is kept without a
/// cache folder.
pub(crate) fn note(key: &str, record: &Record, shaders: &[Arc<Shader>]) {
    if super::blobs::dir().is_none() {
        return;
    }
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    noted.get_or_insert_with(Noted::default).note(key, record, shaders);
}

/// A draw asked for the quad mask variant of the pipeline with `key`.
pub(crate) fn note_quad(key: &str) {
    if super::blobs::dir().is_none() {
        return;
    }
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    let noted = noted.get_or_insert_with(Noted::default);
    if noted.quads.insert(key.to_owned()) {
        noted.fresh_quads.push(key.to_owned());
    }
}

/// A draw asked for the graphics pipeline with `key` (called at most once per
/// pipeline per run from `make::ready`).
pub(crate) fn note_drawn(key: &str) {
    if super::blobs::dir().is_none() {
        return;
    }
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    let noted = noted.get_or_insert_with(Noted::default);
    if noted.drawn.insert(key.to_owned()) {
        noted.fresh_drawn.push(key.to_owned());
    }
}

/// Whether anything waits for a save.
pub(crate) fn waiting() -> bool {
    NOTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|n| {
            !n.fresh.is_empty()
                || !n.fresh_shaders.is_empty()
                || !n.fresh_quads.is_empty()
                || !n.fresh_drawn.is_empty()
        })
}

/// The files as the saves of this run know them: the keys of the list's
/// records, the hashes of the stored containers, each file's length up to
/// its last whole record, the pipelines with a quad mask variant, and the
/// graphics pipelines draws asked for.
struct Disk {
    keys: HashSet<String>,
    whole: u64,
    shaders: HashSet<String>,
    shaders_whole: u64,
    quads: HashSet<String>,
    drawn: HashSet<String>,
    drawn_whole: u64,
}

struct CatalogWriter {
    disk: Option<Disk>,
    lease: Option<File>,
}

static WRITER: Mutex<CatalogWriter> = Mutex::new(CatalogWriter { disk: None, lease: None });

fn lock_catalog(dir: &Path) -> io::Result<File> {
    std::fs::create_dir_all(dir)?;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(dir.join("created-catalog.lock"))
}

#[cfg(test)]
#[test]
fn lx_catalog_writer_excludes_another_lease() {
    let dir = std::env::temp_dir().join(format!("lx-catalog-test-{}", std::process::id()));
    let first = lock_catalog(&dir).unwrap();
    assert_eq!(lock_catalog(&dir).unwrap_err().raw_os_error(), Some(32));
    drop(first);
    drop(lock_catalog(&dir).unwrap());
    std::fs::remove_file(dir.join("created-catalog.lock")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

impl Disk {
    fn read(dir: &Path) -> io::Result<Self> {
        let mut keys = HashSet::new();
        let whole = match visit_bounded_records(&dir.join(FILE), TAG, u64::MAX, usize::MAX, |body| {
            let Some(recipe) = listed(body) else { return false };
            keys.insert(recipe.key());
            true
        }) {
            Ok(whole) => whole,
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error),
        };
        let (shaders, shaders_whole) = shader_index(&dir.join(SHADERS_FILE))?;
        Ok(Self {
            keys,
            whole,
            shaders,
            shaders_whole,
            quads: read_key_file(dir, QUADS_FILE),
            // Index drawn keys on their first save, independently of the shader catalog.
            drawn: HashSet::new(),
            drawn_whole: 0,
        })
    }

    fn append_drawn(&mut self, path: &Path, pending: &mut Vec<String>) -> io::Result<()> {
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        // A failed write can leave whole keys before a torn one. Re-index on the
        // first nonempty file or a changed length. Normal saves reuse the index.
        if file.metadata()?.len() != self.drawn_whole {
            let bytes = std::fs::read(path)?;
            let (keys, whole) = drawn_index(&bytes);
            let mut end = whole as u64;
            if whole != bytes.len() {
                // Windows append handles cannot truncate. Refuse to trim a file
                // that changed while we were reading it.
                let repair = OpenOptions::new().write(true).open(path)?;
                if repair.metadata()?.len() != bytes.len() as u64 {
                    return Err(io::Error::other("drawn pipeline history changed during recovery"));
                }
                repair.set_len(end)?;
            } else if !bytes.is_empty() && !bytes.ends_with(b"\n") {
                file.write_all(b"\n")?;
                end += 1;
            }
            self.drawn = keys;
            self.drawn_whole = end;
        }
        pending.retain(|key| !self.drawn.contains(key));
        let batch: String = pending.iter().map(|key| format!("{key}\n")).collect();
        file.write_all(batch.as_bytes())?;
        self.drawn_whole += batch.len() as u64;
        Ok(())
    }
}

fn open_at(path: &Path, whole: u64) -> io::Result<File> {
    let mut file = OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    file.set_len(whole)?;
    file.seek(SeekFrom::Start(whole))?;
    Ok(file)
}

fn buffered_writer<W: Write>(file: W) -> BufWriter<W> {
    BufWriter::with_capacity(CATALOG_BUFFER_CAPACITY, file)
}

/// Writes `bodies`, each behind its length, at `whole` of the file at
/// `path` (behind `tag` in a new file); the file's length then.
fn append<'a>(path: &Path, whole: u64, tag: &[u8; 8], bodies: impl Iterator<Item = &'a [u8]>) -> io::Result<u64> {
    let mut out = buffered_writer(open_at(path, whole)?);
    let end = write_records(&mut out, whole, tag, bodies).and_then(|end| {
        out.flush()?;
        Ok(end)
    });
    // Discard any unwritten buffer after an error. The next append starts
    // at the last synced boundary and rewrites the batch from there.
    let (file, _) = out.into_parts();
    let end = end?;
    file.sync_data()?;
    Ok(end)
}

fn write_records<'a>(
    out: &mut impl Write,
    mut whole: u64,
    tag: &[u8; 8],
    bodies: impl Iterator<Item = &'a [u8]>,
) -> io::Result<u64> {
    if whole == 0 {
        out.write_all(tag)?;
        whole = tag.len() as u64;
    }
    for body in bodies {
        let len = u32::try_from(body.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "pipeline catalog record exceeds u32 length"))?;
        out.write_all(&len.to_le_bytes())?;
        out.write_all(body)?;
        whole += 4 + u64::from(len);
    }
    Ok(whole)
}

fn append_shaders(path: &Path, whole: u64, shaders: &[Arc<Shader>]) -> io::Result<u64> {
    append(path, whole, SHADERS_TAG, shaders.iter().map(|shader| &*shader.container))
}

/// Appends what was put aside and the files lack: the containers first,
/// so that the list names no shader the store has not. How many creations
/// it wrote and how many the list holds then; `None` with no cache folder
/// or nothing put aside. What a failed write leaves unwritten is put aside
/// again.
pub(crate) fn save() -> Option<io::Result<(usize, usize)>> {
    let dir = super::blobs::dir()?;
    let mut writer = WRITER.lock().unwrap_or_else(|e| e.into_inner());
    if writer.lease.is_none() {
        // Keep the OS lease while this process holds a cached index. A second
        // process can still read the cache and retry its saves when we exit.
        match lock_catalog(dir) {
            Ok(lease) => writer.lease = Some(lease),
            Err(error) => return Some(Err(io::Error::new(error.kind(), format!("pipeline catalog writer: {error}")))),
        }
    }
    save_to(dir, &mut writer.disk, &NOTED, append_shaders)
}

fn save_to(
    dir: &Path,
    disk: &mut Option<Disk>,
    noted: &Mutex<Option<Noted>>,
    append_shaders: impl FnOnce(&Path, u64, &[Arc<Shader>]) -> io::Result<u64>,
) -> Option<io::Result<(usize, usize)>> {
    let (fresh, fresh_shaders, fresh_quads, fresh_drawn) = {
        let mut noted = noted.lock().unwrap_or_else(|e| e.into_inner());
        let noted = noted.as_mut()?;
        (
            std::mem::take(&mut noted.fresh),
            std::mem::take(&mut noted.fresh_shaders),
            std::mem::take(&mut noted.fresh_quads),
            std::mem::take(&mut noted.fresh_drawn),
        )
    };
    if fresh.is_empty() && fresh_shaders.is_empty() && fresh_quads.is_empty() && fresh_drawn.is_empty() {
        return None;
    }
    let put_back = |new_shaders, new, new_quads: Vec<String>, new_drawn: Vec<String>| {
        if let Some(noted) = noted.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            noted.fresh_shaders.extend::<Vec<_>>(new_shaders);
            noted.fresh.extend::<Vec<_>>(new);
            noted.fresh_quads.extend(new_quads);
            noted.fresh_drawn.extend(new_drawn);
        }
    };
    let disk = match disk {
        Some(disk) => disk,
        slot => match Disk::read(dir) {
            Ok(index) => slot.insert(index),
            Err(error) => {
                put_back(fresh_shaders, fresh, fresh_quads, fresh_drawn);
                return Some(Err(error));
            }
        },
    };
    let new_shaders: Vec<_> = fresh_shaders.into_iter().filter(|s| !disk.shaders.contains(&s.hash)).collect();
    let new: Vec<_> = fresh.into_iter().filter(|(key, _)| !disk.keys.contains(key)).collect();
    let new_quads: Vec<_> = fresh_quads.into_iter().filter(|key| !disk.quads.contains(key)).collect();
    let mut new_drawn = fresh_drawn;
    if !new_shaders.is_empty() {
        match append_shaders(&dir.join(SHADERS_FILE), disk.shaders_whole, &new_shaders) {
            Ok(whole) => {
                disk.shaders_whole = whole;
                disk.shaders.extend(new_shaders.iter().map(|s| s.hash.clone()));
            }
            Err(e) => {
                put_back(new_shaders, new, new_quads, new_drawn);
                return Some(Err(e));
            }
        }
    }
    if !new.is_empty() {
        match append(&dir.join(FILE), disk.whole, TAG, new.iter().map(|(_, body)| body.as_slice())) {
            Ok(whole) => disk.whole = whole,
            Err(e) => {
                put_back(Vec::new(), new, new_quads, new_drawn);
                return Some(Err(e));
            }
        }
    }
    let count = new.len();
    disk.keys.extend(new.into_iter().map(|(key, _)| key));
    if !new_quads.is_empty() {
        let written = OpenOptions::new().create(true).append(true).open(dir.join(QUADS_FILE)).and_then(|mut file| {
            file.write_all(new_quads.iter().map(|key| format!("{key}\n")).collect::<String>().as_bytes())
        });
        match written {
            Ok(()) => disk.quads.extend(new_quads),
            Err(e) => {
                put_back(Vec::new(), Vec::new(), new_quads, new_drawn);
                return Some(Err(e));
            }
        }
    }
    if new_drawn.iter().any(|key| !disk.drawn.contains(key)) {
        if let Err(e) = disk.append_drawn(&dir.join(DRAWN_FILE), &mut new_drawn) {
            put_back(Vec::new(), Vec::new(), Vec::new(), new_drawn);
            return Some(Err(e));
        }
        disk.drawn.extend(new_drawn);
    }
    Some(Ok((count, disk.keys.len())))
}

fn read_complete(input: &mut impl Read, bytes: &mut [u8]) -> io::Result<bool> {
    match input.read_exact(bytes) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}

/// Hash complete records directly in the read buffer, retaining only offsets.
fn visit_shader_records(
    file: &mut File,
    mut visit: impl FnMut(u64, usize, blake3::Hash),
) -> io::Result<u64> {
    // Bound this pass by the length at open. A writer may append concurrently.
    let extent = file.metadata()?.len();
    let mut reader = BufReader::with_capacity(CATALOG_BUFFER_CAPACITY, file.take(extent));
    let mut tag = [0; SHADERS_TAG.len()];
    if !read_complete(&mut reader, &mut tag)? || &tag != SHADERS_TAG {
        return Ok(0);
    }
    let mut whole = SHADERS_TAG.len() as u64;
    let mut length = [0; 4];
    while read_complete(&mut reader, &mut length)? {
        let len = u32::from_le_bytes(length) as usize;
        let offset = whole + 4;
        if len as u64 > extent.saturating_sub(offset) {
            break;
        }
        let mut left = len;
        let mut hash = blake3::Hasher::new();
        while left > 0 {
            let bytes = reader.fill_buf()?;
            let count = left.min(bytes.len());
            if count == 0 {
                return Ok(whole);
            }
            hash.update(&bytes[..count]);
            reader.consume(count);
            left -= count;
        }
        visit(offset, len, hash.finalize());
        whole = offset + len as u64;
    }
    Ok(whole)
}

fn shader_index(path: &Path) -> io::Result<(HashSet<String>, u64)> {
    let mut shaders = HashSet::new();
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((shaders, 0)),
        Err(error) => return Err(error),
    };
    let whole = visit_shader_records(&mut file, |_, _, full| {
        shaders.insert(full.to_hex()[..16].to_owned());
    })?;
    Ok((shaders, whole))
}

/// Visit only complete records, hashing each container once from its actual bytes.
#[cfg(test)]
fn visit_shaders<'a>(bytes: &'a [u8], mut visit: impl FnMut(blake3::Hash, &'a [u8])) -> u64 {
    if !bytes.starts_with(SHADERS_TAG) {
        return 0;
    }
    let mut at = Reader(&bytes[SHADERS_TAG.len()..]);
    let mut whole = SHADERS_TAG.len();
    while let Some(container) = at.u32().and_then(|len| at.bytes(len as usize)) {
        whole += 4 + container.len();
        visit(blake3::hash(container), container);
    }
    whole as u64
}

/// Index the catalog once, then load only the shaders a recipe actually needs.
pub(super) struct ShaderCatalog {
    file: File,
    records: HashMap<String, ShaderRecord>,
    scratch: Vec<u8>,
}

struct ShaderRecord {
    offset: u64,
    len: usize,
    hash: blake3::Hash,
    loaded: Option<Arc<Shader>>,
}

impl ShaderCatalog {
    pub(super) fn open() -> io::Result<Option<Self>> {
        let Some(dir) = super::blobs::dir() else { return Ok(None) };
        match Self::open_path(&dir.join(SHADERS_FILE)) {
            Ok(catalog) => Ok(Some(catalog)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn open_path(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let mut records = HashMap::new();
        visit_shader_records(&mut file, |offset, len, hash| {
            records.insert(hash.to_hex()[..16].to_owned(), ShaderRecord {
                offset, len, hash, loaded: None,
            });
        })?;
        Ok(Self { file, records, scratch: Vec::new() })
    }

    pub(super) fn resolve(&mut self, stage: &'static str, short: &str) -> Option<Arc<Shader>> {
        let record = self.records.get_mut(short)?;
        if let Some(shader) = &record.loaded {
            return Some(shader.clone());
        }
        self.file.seek(SeekFrom::Start(record.offset)).ok()?;
        self.scratch.try_reserve_exact(record.len.saturating_sub(self.scratch.len())).ok()?;
        self.scratch.resize(record.len, 0);
        self.file.read_exact(&mut self.scratch).ok()?;
        // A concurrent writer can repair a tail while readers have the old offsets.
        // Check the bytes before using the known hash to intern a shared shader.
        if blake3::hash(&self.scratch) != record.hash {
            return None;
        }
        let shader = super::shader_hashed(stage, &self.scratch, record.hash);
        record.loaded = Some(shader.clone());
        Some(shader)
    }
}

/// The listed thread owns this index. Many recipes name the same shader: a
/// repeat should neither hash its bytes again nor contend with live creations.
#[cfg(test)]
struct ListedShaders<'a>(HashMap<String, (blake3::Hash, &'a [u8], Option<Arc<Shader>>)>);

#[cfg(test)]
impl<'a> ListedShaders<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        let mut entries = HashMap::new();
        visit_shaders(bytes, |full, container| {
            entries.insert(full.to_hex()[..16].to_owned(), (full, container, None));
        });
        Self(entries)
    }

    pub(crate) fn resolve(&mut self, stage: &'static str, short: &str) -> Option<Arc<Shader>> {
        let (full, bytes, held) = self.0.get_mut(short)?;
        Some(held.get_or_insert_with(|| super::shader_hashed(stage, bytes, *full)).clone())
    }
}

/// The keys of the pipelines a draw of some run asked a quad mask variant
/// of.
pub(crate) fn quads() -> HashSet<String> {
    super::blobs::dir().map_or_else(HashSet::new, |dir| read_key_file(dir, QUADS_FILE))
}

pub(super) fn drawn_limit() -> usize {
    static LIMIT: OnceLock<usize> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        if let Some(limit) = std::env::var("LX_DXR_DRAWN_PREFETCH_MAX")
            .ok()
            .and_then(|value| value.trim().parse::<usize>().ok())
            .filter(|&limit| limit != 0)
        {
            return limit.min(MAX_DRAWN_TO_PREFETCH);
        }
        if !std::env::var_os("LX_DXR_PIPELINES_ON_DEMAND").is_some_and(|value| value == "1") {
            return DEFAULT_DRAWN_TO_PREFETCH;
        }
        let ram = crate::host::available_physical_ram();
        let vram = crate::host::host().and_then(crate::host::Host::video_memory)
            .map(|[budget, used, ..]| budget.saturating_sub(used));
        let limit = startup_prefetch_limit(ram, vram);
        tracing::info!(limit, ram_available_mib = ?ram.map(|bytes| bytes >> 20),
            vram_available_mib = ?vram.map(|bytes| bytes >> 20),
            "LX pipelines: selected the prefetch cap from startup memory headroom");
        limit
    })
}

fn startup_prefetch_limit(ram: Option<u64>, vram: Option<u64>) -> usize {
    if ram.is_some_and(|bytes| bytes >= 6 << 30) && vram.is_some_and(|bytes| bytes >= 2 << 30) {
        ROOMY_DRAWN_TO_PREFETCH
    } else {
        DEFAULT_DRAWN_TO_PREFETCH
    }
}

fn slow_graphics_limit(limit: usize) -> usize {
    // Preserve one quarter for recent draws even when an entry frame's
    // recorded waits could fill the whole graphics cap.
    (limit * 3 / 4).min(ROOMY_DRAWN_TO_PREFETCH * 3 / 4)
}

/// The keys of the graphics pipelines draws of earlier runs asked for.
pub(crate) fn drawn(prioritize_slow: bool) -> (HashSet<String>, usize) {
    let limit = drawn_limit();
    let history = if prioritize_slow {
        super::used::slow_graphics_for_warmup(slow_graphics_limit(limit))
    } else {
        Vec::new()
    };
    let additional = if prioritize_slow {
        super::used::measured_stall_candidates(&history, false)
    } else {
        Vec::new()
    };
    let mut keys: HashSet<_> = history.into_iter().collect();
    let prioritized = keys.len();
    if let Some(dir) = super::blobs::dir() {
        extend_recent_drawn_keys(dir, limit, &mut keys);
    }
    keys.extend(additional);
    (keys, prioritized)
}

/// Keep a window of the newest draws so a long catalog never places the full
/// history in memory. Known slow keys already occupy part of the same cap.
fn extend_recent_drawn_keys(dir: &Path, max_keys: usize, keys: &mut HashSet<String>) {
    if keys.len() >= max_keys {
        return;
    }
    let Ok(mut file) = File::open(dir.join(DRAWN_FILE)) else { return };
    let Ok(end) = file.seek(SeekFrom::End(0)) else { return };
    const MAX_TAIL_BYTES: u64 = 256 << 10;
    let start = end.saturating_sub(MAX_TAIL_BYTES).saturating_sub(1);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return;
    }
    let mut bytes = Vec::with_capacity((end - start) as usize);
    if file.take(end - start).read_to_end(&mut bytes).is_err() {
        return;
    }
    let first = if start == 0 {
        0
    } else {
        bytes.iter().position(|&byte| byte == b'\n').map_or(bytes.len(), |index| index + 1)
    };
    let bytes = &bytes[first..];
    for line in bytes[..drawn_whole_len(bytes)].rsplit(|&byte| byte == b'\n') {
        if keys.len() >= max_keys {
            break;
        }
        if let Some(key) = std::str::from_utf8(line).ok().map(str::trim).filter(|key| !key.is_empty()) {
            keys.insert(key.to_owned());
        }
    }
}

/// make::key_of emits 32 hex digits. Only a short hex suffix is a torn key.
/// Preserve complete keys without LF and leave unfamiliar records intact.
fn incomplete_drawn_key(tail: &[u8]) -> bool {
    !tail.is_empty() && tail.len() < 32 && tail.iter().all(u8::is_ascii_hexdigit)
}

fn drawn_whole_len(bytes: &[u8]) -> usize {
    let start = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    if incomplete_drawn_key(&bytes[start..]) { start } else { bytes.len() }
}

fn drawn_index(bytes: &[u8]) -> (HashSet<String>, usize) {
    let whole = drawn_whole_len(bytes);
    let keys = bytes[..whole]
        .split(|&b| b == b'\n')
        .filter_map(|line| std::str::from_utf8(line).ok())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    (keys, whole)
}

fn read_key_file(dir: &Path, file: &str) -> HashSet<String> {
    let listed = std::fs::read_to_string(dir.join(file)).unwrap_or_default();
    listed.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect()
}

/// One creation read back from the file.
#[derive(Clone)]
pub(crate) struct Listed {
    /// Stage and container hash, as `Shader` has them.
    pub(crate) shaders: Vec<(&'static str, String)>,
    /// A stream's subobjects, type and data; `None` if it was no stream.
    state: Option<Vec<(u32, Vec<u8>)>>,
}

impl Listed {
    /// The graphics state the title's call made of these subobjects.
    pub(crate) fn graphics(&self) -> Option<Box<GraphicsState>> {
        let mut graphics = Box::new(GraphicsState::default());
        for (kind, data) in self.state.as_ref()? {
            if *kind == INPUT_LAYOUT {
                let Some((names, elements)) = input_layout(data) else { continue };
                let layout =
                    D3D12_INPUT_LAYOUT_DESC { pInputElementDescs: elements.as_ptr(), NumElements: elements.len() as u32 };
                let mut subobject = [0u64; 3];
                subobject[0] = u64::from(*kind);
                // SAFETY: the layout fits at +8 of the 24 bytes; the state
                // copies the elements and their names (`names` and
                // `elements` live until after the call).
                unsafe {
                    subobject.as_mut_ptr().cast::<u8>().add(8).cast::<D3D12_INPUT_LAYOUT_DESC>().write_unaligned(layout);
                    graphics.read(*kind, subobject.as_ptr().cast());
                }
                drop(names);
            } else {
                // The type, then the data as the title had it at +4; the
                // room of the largest subobject, so a short record reads
                // zeros.
                let mut subobject = [0u8; 4 + 336];
                subobject[..4].copy_from_slice(&kind.to_le_bytes());
                let len = data.len().min(336);
                subobject[4..4 + len].copy_from_slice(&data[..len]);
                // SAFETY: a whole subobject of any type the state reads.
                unsafe { graphics.read(*kind, subobject.as_ptr()) };
            }
        }
        Some(graphics)
    }

    fn computes(&self) -> bool {
        matches!(self.shaders.as_slice(), [("compute", _)])
    }

    /// The key the title pipeline has across runs (`make::key_of`).
    pub(crate) fn key(&self) -> String {
        super::make::key_of(self.shaders.iter().map(|(stage, hash)| (*stage, hash.as_str())), self.graphics().as_deref())
    }
}

/// An input layout's names and elements from a record's data.
fn input_layout(data: &[u8]) -> Option<(Vec<CString>, Vec<D3D12_INPUT_ELEMENT_DESC>)> {
    let mut at = Reader(data);
    let count = at.u32()?;
    let mut names = Vec::new();
    let mut fields = Vec::new();
    for _ in 0..count {
        let len = at.u32()? as usize;
        names.push(CString::new(at.bytes(len)?).ok()?);
        fields.push([at.u32()?, at.u32()?, at.u32()?, at.u32()?, at.u32()?, at.u32()?]);
    }
    let elements = names
        .iter()
        .zip(fields)
        .map(|(name, f)| D3D12_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR(name.as_ptr().cast()),
            SemanticIndex: f[0],
            Format: DXGI_FORMAT(f[1] as i32),
            InputSlot: f[2],
            AlignedByteOffset: f[3],
            InputSlotClass: D3D12_INPUT_CLASSIFICATION(f[4] as i32),
            InstanceDataStepRate: f[5],
        })
        .collect();
    Some((names, elements))
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(taken)
    }

    fn u8(&mut self) -> Option<u8> {
        self.bytes(1).map(|b| b[0])
    }

    fn u32(&mut self) -> Option<u32> {
        self.bytes(4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.bytes(8).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes)
    }
}

/// One record's body.
fn listed(body: &[u8]) -> Option<Listed> {
    let mut at = Reader(body);
    let mut shaders = Vec::new();
    for _ in 0..at.u8()? {
        let stage = *STAGES.get(usize::from(at.u8()?))?;
        shaders.push((stage, format!("{:016x}", at.u64()?)));
    }
    let state = match at.u8()? {
        0 => None,
        _ => {
            let mut state = Vec::new();
            while !at.0.is_empty() {
                let kind = at.u32()?;
                let len = at.u32()? as usize;
                state.push((kind, at.bytes(len)?.to_vec()));
            }
            Some(state)
        }
    };
    Some(Listed { shaders, state })
}

/// Visits up to `limit` valid recipes in file order, one at a time.
/// With no limit, the return value is the file's append boundary.
#[cfg(test)]
fn visit_listed(bytes: &[u8], limit: Option<usize>, mut visit: impl FnMut(Listed)) -> u64 {
    if !bytes.starts_with(TAG) {
        return 0;
    }
    let mut at = Reader(&bytes[TAG.len()..]);
    let mut whole = TAG.len();
    for _ in 0..limit.unwrap_or(usize::MAX) {
        let record = at.u32().and_then(|len| {
            let recipe = listed(at.bytes(len as usize)?)?;
            Some((len, recipe))
        });
        let Some((len, recipe)) = record else { break };
        whole += 4 + len as usize;
        visit(recipe);
    }
    whole as u64
}

#[cfg(test)]
fn parse(bytes: &[u8]) -> (Vec<Listed>, u64) {
    let mut records = Vec::new();
    let whole = visit_listed(bytes, None, |record| records.push(record));
    (records, whole)
}

/// Visits saved creations up to the requested limit. Explicit preparation
/// starts with pipelines that held up a real draw or dispatch on this driver.
pub(crate) fn visit_list(limit: Option<usize>, prioritize_slow: bool, mut visit: impl FnMut(Listed)) {
    let Some(path) = super::blobs::dir().map(|dir| dir.join(FILE)) else { return };
    let Ok(mut file) = File::open(&path) else { return };
    let Ok(meta) = file.metadata() else { return };
    let extent = meta.len();
    if !prioritize_slow || limit == Some(0) {
        let _ = scan_saved_list(&mut file, extent, limit, |recipe| {
            visit(recipe);
            true
        });
        return;
    }

    let max = limit.unwrap_or(usize::MAX);
    let mut keys = super::used::slow_compute_for_warmup();
    keys.truncate(max);
    keys.extend(super::used::slow_graphics_for_warmup(max));
    // When diagnosing a graphics translator change, prepare the draws
    // that appeared in play before filling the budget with unseen compute.
    if let Some(dir) = path.parent()
        && limit.is_some()
        && std::env::var_os("LX_DXR_PREPARE_DRAWN_FIRST").is_some_and(|value| value == "1")
    {
        let mut recent = HashSet::new();
        extend_recent_drawn_keys(dir, max, &mut recent);
        let mut already: HashSet<_> = keys.iter().cloned().collect();
        let mut additional: Vec<_> = recent.into_iter().filter(|key| already.insert(key.clone())).collect();
        additional.sort_unstable();
        tracing::info!(drawn = additional.len(), "LX pipelines: prepare recent draws before speculative recipes");
        keys.extend(additional);
    }
    let preferred: Vec<_> = ranked_recipes(&path, &keys, &HashSet::new()).into_iter()
        .map(|(rank, recipe, _)| (rank, recipe))
        .collect();
    tracing::info!(
        prioritized = preferred.len().min(max),
        "LX pipelines: preparation starts with previously slow recipes"
    );
    let _ = visit_with_priority(&mut file, extent, limit, preferred, visit);
}

/// Visits the same file extent on every pass, without copying all its records.
fn scan_saved_list(
    file: &mut (impl Read + Seek),
    extent: u64,
    limit: Option<usize>,
    mut visit: impl FnMut(Listed) -> bool,
) -> io::Result<()> {
    let mut remaining = limit.unwrap_or(usize::MAX);
    if remaining == 0 {
        return Ok(());
    }
    file.rewind()?;
    visit_bounded_input(file, TAG, extent, usize::MAX, |body| {
        let Some(recipe) = listed(body) else { return false };
        remaining -= 1;
        visit(recipe) && remaining != 0
    })?;
    Ok(())
}

fn visit_with_priority(
    file: &mut (impl Read + Seek),
    extent: u64,
    limit: Option<usize>,
    preferred: Vec<(usize, Listed)>,
    mut visit: impl FnMut(Listed),
) -> io::Result<()> {
    let mut remaining = limit.unwrap_or(usize::MAX);
    let sent: HashSet<String> = preferred
        .into_iter()
        .take(remaining)
        .map(|(_, recipe)| {
            let key = recipe.key();
            remaining -= 1;
            visit(recipe);
            key
        })
        .collect();

    // Compute results cannot be deferred in a presented frame. Prepare even
    // recipes the previous play session did not reach before the other draws.
    if remaining != 0 {
        scan_saved_list(file, extent, None, |recipe| {
            if recipe.computes() && !sent.contains(&recipe.key()) {
                remaining -= 1;
                visit(recipe);
            }
            remaining != 0
        })?;
    }
    if remaining != 0 {
        scan_saved_list(file, extent, limit, |recipe| {
            if !recipe.computes() && !sent.contains(&recipe.key()) {
                remaining -= 1;
                visit(recipe);
            }
            remaining != 0
        })?;
    }
    Ok(())
}

/// Read complete records through one reused buffer. The returned offset
/// excludes an incomplete record or one rejected by the visitor.
fn visit_bounded_records(
    path: &Path,
    tag: &[u8; 8],
    file_budget: u64,
    record_budget: usize,
    visit: impl FnMut(&[u8]) -> bool,
) -> io::Result<u64> {
    let file = File::open(path)?;
    let remaining = file.metadata()?.len().min(file_budget);
    visit_bounded_input(file, tag, remaining, record_budget, visit)
}

fn visit_bounded_input(
    input: impl Read,
    tag: &[u8; 8],
    remaining: u64,
    record_budget: usize,
    mut visit: impl FnMut(&[u8]) -> bool,
) -> io::Result<u64> {
    let mut input = BufReader::with_capacity(CATALOG_BUFFER_CAPACITY, input.take(remaining));
    let mut header = [0; 8];
    if !read_complete(&mut input, &mut header)? || &header != tag {
        return Ok(0);
    }
    let mut whole = header.len() as u64;
    let mut length = [0; 4];
    let mut record = Vec::new();
    while read_complete(&mut input, &mut length)? {
        let length = u32::from_le_bytes(length) as usize;
        if length == 0 || length > record_budget || length as u64 > remaining.saturating_sub(whole + 4) {
            break;
        }
        record.try_reserve_exact(length.saturating_sub(record.len())).map_err(io::Error::other)?;
        record.resize(length, 0);
        if !read_complete(&mut input, &mut record)? || !visit(&record) {
            break;
        }
        whole += 4 + length as u64;
    }
    Ok(whole)
}

fn ranked_recipes(path: &Path, keys: &[String], quad_bases: &HashSet<String>) -> Vec<(usize, Listed, bool)> {
    if keys.is_empty() {
        return Vec::new();
    }
    let ranks: HashMap<_, _> = keys.iter().enumerate().map(|(rank, key)| (key.as_str(), rank)).collect();
    // Quad variants have their own recorded waits but share their base recipe.
    let quad_ranks: HashMap<_, _> = quad_bases.iter().filter_map(|base| {
        ranks.get(super::make::quad_key(base).as_str()).map(|&rank| (base.as_str(), rank))
    }).collect();

    let mut matches = HashMap::with_capacity(ranks.len());
    let recipes = visit_bounded_records(path, TAG, 64 << 20, 1 << 20, |body| {
        let Some(recipe) = listed(body) else { return false };
        let key = recipe.key();
        let quad = quad_ranks.get(key.as_str()).copied().filter(|_| recipe.state.is_some() && !recipe.computes());
        if let Some(&rank) = ranks.get(key.as_str()) {
            if let Some(quad_rank) = quad {
                matches.entry(quad_rank).or_insert_with(|| (recipe.clone(), true));
            }
            matches.entry(rank).or_insert((recipe, false));
        } else if let Some(rank) = quad {
            matches.entry(rank).or_insert((recipe, true));
        }
        matches.len() < ranks.len()
    });
    if recipes.is_err() {
        return Vec::new();
    }
    let mut recipes: Vec<_> = matches.into_iter().map(|(rank, (recipe, quad))| (rank, recipe, quad)).collect();
    recipes.sort_unstable_by_key(|(rank, _, _)| *rank);
    recipes
}

/// These keys occupy existing retention slots. Reconstruct only their recorded
/// PSOs so that the driver can load them before the title creates them again.
pub(super) fn slow_recipes(
    selected_limit: usize,
    compute_only: bool,
    entry_graphics: bool,
) -> Vec<(Listed, Vec<Arc<Shader>>, bool)> {
    let compute = super::used::slow_compute_for_warmup();
    let mut keys = if compute_only {
        // Reuse the previously measured graphics keys that already have
        // residency slots. Keep all the existing startup compute slots.
        let mut keys = compute;
        keys.truncate(selected_limit);
        if entry_graphics {
            keys.extend(super::used::slow_graphics_for_warmup(8));
        }
        keys
    } else {
        let mut graphics = super::used::slow_graphics_for_warmup(slow_graphics_limit(drawn_limit()));
        let additional = super::used::measured_stall_candidates(&graphics, false);
        graphics.extend(additional);
        let mut graphics = graphics.into_iter();
        let mut keys = Vec::with_capacity(compute.len() + graphics.len());
        // Keep both kinds moving when the device only has room for part of the history.
        for key in compute {
            keys.push(key);
            keys.extend(graphics.next());
        }
        keys.extend(graphics);
        keys
    };
    if !compute_only {
        keys.truncate(selected_limit);
    }
    let Some(dir) = super::blobs::dir().filter(|_| !keys.is_empty()) else { return Vec::new() };
    let recipes = ranked_recipes(&dir.join(FILE), &keys, &quads());
    if recipes.is_empty() {
        return Vec::new();
    }
    let mut missing = HashMap::<_, HashSet<_>>::new();
    for (_, recipe, _) in &recipes {
        for (stage, hash) in &recipe.shaders {
            missing.entry(hash.as_str()).or_default().insert(*stage);
        }
    }
    let mut shaders = HashMap::<_, HashMap<_, _>>::with_capacity(missing.len());
    let containers = visit_bounded_records(&dir.join(SHADERS_FILE), SHADERS_TAG, 256 << 20, 8 << 20, |body| {
        let full_hash = blake3::hash(body);
        if let Some((hash, stages)) = missing.remove_entry(&full_hash.to_hex()[..16]) {
            let resolved = stages.into_iter().map(|stage| (stage, super::shader_hashed(stage, body, full_hash))).collect();
            shaders.insert(hash.to_owned(), resolved);
        }
        !missing.is_empty()
    });
    if containers.is_err() {
        return Vec::new();
    }
    drop(missing);
    recipes.into_iter().filter_map(|(_, recipe, quad)| {
        let resolved = recipe.shaders.iter()
            .map(|(stage, hash)| shaders.get(hash)?.get(stage).cloned())
            .collect::<Option<Vec<_>>>()?;
        Some((recipe, resolved, quad))
    }).collect()
}

#[cfg(test)]
#[path = "created/tests.rs"]
mod registration_tests;

#[cfg(test)]
#[path = "created/retry_tests.rs"]
mod retry_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_catalog_streams_only_the_requested_record() {
        let dir = registration_tests::TestDir::new();
        let path = dir.0.join(SHADERS_FILE);
        let wanted = b"small LX test shader";
        let mut file = SHADERS_TAG.to_vec();
        let size = 2 * CATALOG_BUFFER_CAPACITY;
        file.extend_from_slice(&(size as u32).to_le_bytes());
        file.resize(file.len() + size, 17);
        file.extend_from_slice(&(wanted.len() as u32).to_le_bytes());
        file.extend_from_slice(wanted);
        file.extend_from_slice(&4096_u32.to_le_bytes());
        file.extend_from_slice(b"torn tail");
        std::fs::write(&path, file).unwrap();

        let mut catalog = ShaderCatalog::open_path(&path).unwrap();
        assert_eq!(catalog.records.len(), 2);
        assert!(catalog.scratch.is_empty());
        let short = blake3::hash(wanted).to_hex();
        let shader = catalog.resolve("pixel", &short[..16]).unwrap();
        assert_eq!(&*shader.container, wanted);
        assert_eq!(catalog.scratch.len(), wanted.len());
        assert!(Arc::ptr_eq(&shader, &catalog.resolve("pixel", &short[..16]).unwrap()));
        assert!(catalog.resolve("pixel", "missing").is_none());
    }

    #[test]
    fn shader_catalog_refuses_rewritten_bytes_at_an_old_offset() {
        let dir = registration_tests::TestDir::new();
        let path = dir.0.join(SHADERS_FILE);
        let mut file = SHADERS_TAG.to_vec();
        file.extend_from_slice(&3_u32.to_le_bytes());
        file.extend_from_slice(b"abc");
        std::fs::write(&path, &file).unwrap();
        let mut catalog = ShaderCatalog::open_path(&path).unwrap();

        let offset = SHADERS_TAG.len() as u64 + 4;
        let mut writer = OpenOptions::new().write(true).open(&path).unwrap();
        writer.seek(SeekFrom::Start(offset)).unwrap();
        writer.write_all(b"def").unwrap();
        drop(writer);

        let old_hash = blake3::hash(b"abc").to_hex();
        assert!(catalog.resolve("pixel", &old_hash[..16]).is_none());
    }

    #[test]
    fn increased_prefetch_requires_both_startup_memory_budgets() {
        assert_eq!(startup_prefetch_limit(Some(6 << 30), Some(2 << 30)), ROOMY_DRAWN_TO_PREFETCH);
        assert_eq!(startup_prefetch_limit(Some((6 << 30) - 1), Some(2 << 30)), DEFAULT_DRAWN_TO_PREFETCH);
        assert_eq!(startup_prefetch_limit(Some(6 << 30), Some((2 << 30) - 1)), DEFAULT_DRAWN_TO_PREFETCH);
        assert_eq!(startup_prefetch_limit(Some(6 << 30), None), DEFAULT_DRAWN_TO_PREFETCH);
        assert_eq!(startup_prefetch_limit(None, Some(2 << 30)), DEFAULT_DRAWN_TO_PREFETCH);
    }

    #[test]
    fn visiting_recipes_stops_at_the_start_of_a_bad_record() {
        let recipe = [0, 0];
        let mut file = TAG.to_vec();
        file.extend_from_slice(&2u32.to_le_bytes());
        file.extend_from_slice(&recipe);
        let whole = file.len() as u64;
        for body in [&[1, 255][..], &recipe] {
            file.extend_from_slice(&(body.len() as u32).to_le_bytes());
            file.extend_from_slice(body);
        }
        let mut visited = 0;
        assert_eq!(visit_listed(&file, None, |_| visited += 1), whole);
        assert_eq!(visited, 1);
        assert_eq!(visit_listed(b"wrong tag", None, |_| panic!("unexpected recipe")), 0);
    }

    #[test]
    fn scanning_saved_recipes_honors_the_original_file_extent() {
        let recipe = [0, 0];
        let mut file = TAG.to_vec();
        file.extend_from_slice(&2u32.to_le_bytes());
        file.extend_from_slice(&recipe);
        let extent = file.len() as u64;
        file.extend_from_slice(&2u32.to_le_bytes());
        file.extend_from_slice(&recipe);
        let mut input = std::io::Cursor::new(file);
        let mut seen = 0;
        scan_saved_list(&mut input, extent, None, |_| {
            seen += 1;
            true
        }).unwrap();
        assert_eq!(seen, 1);
    }

    #[test]
    fn catalog_index_preserves_the_last_valid_append_boundary() {
        let dir = registration_tests::TestDir::new();
        let path = dir.0.join(FILE);
        let mut bytes = TAG.to_vec();
        let recipe = [0, 0];
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&recipe);
        let whole = bytes.len() as u64;
        for tail in [&[1, 255][..], &[0][..], &[][..]] {
            let mut malformed = bytes.clone();
            malformed.extend_from_slice(&2u32.to_le_bytes());
            malformed.extend_from_slice(tail);
            std::fs::write(&path, &malformed).unwrap();
            let disk = Disk::read(&dir.0).unwrap();
            assert_eq!(disk.whole, whole);
            assert_eq!(disk.keys, HashSet::from([listed(&recipe).unwrap().key()]));
        }
    }

    #[test]
    fn visiting_recipes_respects_the_prepare_limit() {
        let mut file = TAG.to_vec();
        let recipe = [0, 0];
        for _ in 0..3 {
            file.extend_from_slice(&2u32.to_le_bytes());
            file.extend_from_slice(&recipe);
        }
        let mut visited = 0;
        let boundary = visit_listed(&file, Some(2), |_| visited += 1);
        assert_eq!(visited, 2);
        assert_eq!(boundary, (TAG.len() + 12) as u64);
    }

    #[test]
    fn preparation_prefers_slow_recipes_within_the_limit() {
        let mut file = TAG.to_vec();
        let mut recipes = Vec::new();
        for (stage, hash) in [("vertex", 1u64), ("compute", 2), ("mesh", 3), ("compute", 4)] {
            let stage = STAGES.iter().position(|&name| name == stage).unwrap() as u8;
            let mut body = vec![1, stage];
            body.extend_from_slice(&hash.to_le_bytes());
            body.push(0);
            file.extend_from_slice(&(body.len() as u32).to_le_bytes());
            file.extend_from_slice(&body);
            recipes.push(body);
        }
        let key = |index: usize| listed(&recipes[index]).unwrap().key();
        let cases = [
            (None, vec![key(2), key(3), key(1), key(0)]),
            (Some(3), vec![key(2), key(3), key(1)]),
            (Some(1), vec![key(2)]),
            (Some(0), Vec::new()),
        ];
        for (limit, expected) in cases {
            let preferred = vec![(0, listed(&recipes[2]).unwrap()), (1, listed(&recipes[3]).unwrap())];
            let mut observed = Vec::new();
            let mut input = std::io::Cursor::new(&file);
            visit_with_priority(&mut input, file.len() as u64, limit, preferred, |recipe| {
                observed.push(recipe.key());
            }).unwrap();
            assert_eq!(observed, expected);
        }

        let mut observed = Vec::new();
        let mut input = std::io::Cursor::new(&file);
        visit_with_priority(&mut input, file.len() as u64, Some(3), Vec::new(), |recipe| {
            observed.push(recipe.key());
        }).unwrap();
        assert_eq!(observed, [key(1), key(3), key(0)]);
    }

    #[test]
    fn priority_honors_a_known_quad_variant_and_its_base_as_distinct_slots() {
        let dir = registration_tests::TestDir::new();
        let path = dir.0.join(FILE);
        let vertex = STAGES.iter().position(|&name| name == "vertex").unwrap() as u8;
        let mut body = vec![1, vertex];
        body.extend_from_slice(&42u64.to_le_bytes());
        body.push(1);
        let mut file = TAG.to_vec();
        file.extend_from_slice(&(body.len() as u32).to_le_bytes());
        file.extend_from_slice(&body);
        std::fs::write(&path, file).unwrap();

        let base = listed(&body).unwrap().key();
        let quad = super::super::make::quad_key(&base);
        let keys = [quad, base.clone()];
        let known = HashSet::from([base.clone()]);
        let recipes = ranked_recipes(&path, &keys, &known);
        let slots: Vec<_> = recipes.iter().map(|(rank, recipe, quad)| (*rank, recipe.key(), *quad)).collect();
        assert_eq!(slots, [(0, base.clone(), true), (1, base, false)]);

        let recipes = ranked_recipes(&path, &keys, &HashSet::new());
        assert_eq!(recipes.len(), 1);
        assert_eq!(recipes[0].0, 1);
        assert!(!recipes[0].2);
    }

    #[test]
    #[ignore = "offline timing: LARP_LIST_BENCH_DIR is a private, populated pipeline cache"]
    fn compare_catalog_peak() {
        let Some(dir) = std::env::var_os("LARP_LIST_BENCH_DIR").map(std::path::PathBuf::from) else { return };
        let bytes = std::fs::read(dir.join(FILE)).unwrap();
        let capacity = |record: &Listed| {
            record.shaders.capacity() * std::mem::size_of::<(&str, String)>()
                + record.shaders.iter().map(|(_, hash)| hash.capacity()).sum::<usize>()
                + record.state.as_ref().map_or(0, |state| {
                    state.capacity() * std::mem::size_of::<(u32, Vec<u8>)>()
                        + state.iter().map(|(_, data)| data.capacity()).sum::<usize>()
                })
        };
        let mut expected = None;
        for visit in [false, true, true, false] {
            let start = std::time::Instant::now();
            let mut count = 0;
            let mut hash = blake3::Hasher::new();
            let mut largest = 0;
            let mut total = 0;
            let mut consume = |record: &Listed| {
                count += 1;
                hash.update(record.key().as_bytes());
                let bytes = capacity(record);
                total += bytes;
                largest = largest.max(bytes);
            };
            let (whole, slots) = if visit {
                (visit_listed(&bytes, None, |record| consume(&record)), 1)
            } else {
                let (records, whole) = parse(&bytes);
                records.iter().for_each(consume);
                (whole, records.capacity())
            };
            let peak = slots * std::mem::size_of::<Listed>() + if visit { largest } else { total };
            assert!(count > 0);
            let result = (count, whole, hash.finalize());
            assert_eq!(*expected.get_or_insert(result), result);
            println!("catalog visit={visit}: {count} recipes, {peak} recipe bytes live, {} ms", start.elapsed().as_millis());
        }
    }

    #[test]
    fn listed_shaders_share_live_creations_and_ignore_a_torn_last_record() {
        let data = b"synthetic listed shader";
        let mut file = SHADERS_TAG.to_vec();
        file.extend_from_slice(&(data.len() as u32).to_le_bytes());
        file.extend_from_slice(data);
        let whole = file.len();
        file.extend_from_slice(&12u32.to_le_bytes());
        file.push(9);
        let mut count = 0;
        assert_eq!(visit_shaders(&file, |_, _| count += 1), whole as u64);
        assert_eq!(count, 1);
        let live = super::super::shader("pixel", data);
        let mut stored = ListedShaders::new(&file);
        assert!(stored.resolve("pixel", "not in the file").is_none());
        for _ in 0..2 { assert!(Arc::ptr_eq(&live, &stored.resolve("pixel", &live.hash).unwrap())); }
    }

    /// Every listed pixel program with a kill whose killed lanes go on with their quad, in
    /// both forms (`LARP_NO_LIVE_QUADS`): as the translator makes it by default, where the
    /// kill asks the quad's four lanes (`isHelperLane`, `QuadReadLaneAt`) or every lane
    /// goes on, and with the lanes leaving at the kill, where no kill does either and the
    /// program still translates. Names the two programs of issue #353 if the list has them.
    #[test]
    #[ignore = "offline: LARP_LIST_BENCH_DIR is a private, populated pipeline cache"]
    fn listed_pixel_programs_translate_without_live_quads() {
        use larp_shader::emit::{live_quad_kills, live_quads_lowered, translate, translate_leaving_at_kills};
        let Some(dir) = std::env::var_os("LARP_LIST_BENCH_DIR").map(std::path::PathBuf::from) else { return };
        let bytes = std::fs::read(dir.join(SHADERS_FILE)).unwrap();
        let stored = ListedShaders::new(&bytes);
        let [mut programs, mut kills, mut asked, mut went_on, mut changed, mut failed] = [0usize; 6];
        let mut named = Vec::new();
        for (short, (_, container, _)) in &stored.0 {
            let n = live_quad_kills(container);
            if n == 0 {
                continue;
            }
            let Ok(live) = translate(container) else { continue };
            let [quads, all] = live_quads_lowered();
            // (One that fell back by itself is in the other form already.)
            if quads + all == 0 {
                continue;
            }
            programs += 1;
            kills += n;
            asked += quads as usize;
            went_on += all as usize;
            match translate_leaving_at_kills(container) {
                Ok(left) => {
                    assert_eq!(live_quads_lowered(), [0, 0], "{short}: a kill still asks its quad");
                    changed += usize::from(left.dxil != live.dxil);
                    if ["c10e7d95d8266d2a", "43fc2af1f70920f1"].contains(&short.as_str()) {
                        named.push(format!("{short}: {quads} kills ask their quad, {} -> {} bytes", live.dxil.len(), left.dxil.len()));
                    }
                }
                Err(e) => {
                    failed += 1;
                    println!("{short}: does not translate with its killed lanes leaving at the kill: {e}");
                }
            }
        }
        println!(
            "containers={} pixel programs in the live-quads form={programs} (kills {kills}: {asked} ask their quad, \
             {went_on} have every lane go on); with the lanes leaving at the kill: {changed} differ, {failed} do not translate",
            stored.0.len()
        );
        for line in &named {
            println!("{line}");
        }
        assert!(programs > 0, "the list has no pixel program in the live-quads form");
        assert_eq!(failed, 0);
        assert_eq!(changed, programs, "a program is the same in both forms");
    }

    /// How many of the listed programs do not translate for a host whose widest waves are 64
    /// lanes (AMD), and which: a program that does not translate is not drawn or dispatched
    /// with. Run alone (it sets the host's wave size for the process).
    #[test]
    #[ignore = "offline: LARP_LIST_BENCH_DIR is a private, populated pipeline cache"]
    fn listed_programs_translate_for_a_wave64_host() {
        let Some(dir) = std::env::var_os("LARP_LIST_BENCH_DIR").map(std::path::PathBuf::from) else { return };
        let bytes = std::fs::read(dir.join(SHADERS_FILE)).unwrap();
        let stored = ListedShaders::new(&bytes);
        larp_shader::emit::set_host_max_wave(64);
        let mut failed: Vec<(String, String)> = stored
            .0
            .iter()
            .filter_map(|(short, (_, container, _))| {
                larp_shader::emit::translate(container).err().map(|e| (short.clone(), e.to_string()))
            })
            .collect();
        failed.sort();
        println!("wave64 host: containers={} do not translate={}", stored.0.len(), failed.len());
        for (short, why) in &failed {
            println!("  {short}: {why}");
        }
        let limit: usize = std::env::var("LARP_LIST_BENCH_MAX_FAILED").ok().and_then(|v| v.parse().ok()).unwrap_or(usize::MAX);
        assert!(failed.len() <= limit, "{} programs do not translate for a 64-lane host", failed.len());
    }

    #[test]
    fn drawn_pipeline_keys_save_deduplicate_and_reload() {
        let dir = std::env::temp_dir().join(format!(
            "larp-drawn-keys-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let noted = Mutex::new(Some(Noted {
            drawn: HashSet::from(["aaa".to_owned(), "bbb".to_owned()]),
            fresh_drawn: vec!["aaa".to_owned(), "bbb".to_owned()],
            ..Noted::default()
        }));
        let mut disk = None;
        assert!(matches!(save_to(&dir, &mut disk, &noted, append_shaders), Some(Ok((0, 0)))));
        assert_eq!(
            read_key_file(&dir, DRAWN_FILE),
            HashSet::from(["aaa".to_owned(), "bbb".to_owned()])
        );
        let mut keys = HashSet::new();
        extend_recent_drawn_keys(&dir, 0, &mut keys);
        assert!(keys.is_empty());
        extend_recent_drawn_keys(&dir, 1, &mut keys);
        assert_eq!(keys, HashSet::from(["bbb".to_owned()]));
        // Re-noting an existing key and a new key appends only the new key on disk.
        {
            let mut guard = noted.lock().unwrap();
            let n = guard.as_mut().unwrap();
            n.fresh_drawn.push("aaa".to_owned());
            n.fresh_drawn.push("ccc".to_owned());
        }
        assert!(matches!(save_to(&dir, &mut disk, &noted, append_shaders), Some(Ok((0, 0)))));
        let raw = std::fs::read_to_string(dir.join(DRAWN_FILE)).unwrap();
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(lines, vec!["aaa", "bbb", "ccc"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "offline timing: LARP_LIST_BENCH_DIR is a private, populated pipeline cache"]
    fn compare_listed_shader_resolution() {
        use std::time::Instant;
        let Some(dir) = std::env::var_os("LARP_LIST_BENCH_DIR").map(std::path::PathBuf::from) else { return };
        let recipes = parse(&std::fs::read(dir.join(FILE)).unwrap()).0;
        let bytes = std::fs::read(dir.join(SHADERS_FILE)).unwrap();
        let mut expected = None;
        for fast in [false, true, true, false] {
            let began = Instant::now();
            let mut stored = ListedShaders::new(&bytes);
            let mut used = 0;
            let mut fingerprint = blake3::Hasher::new();
            for r in &recipes {
                for (stage, short) in &r.shaders {
                    let s = if fast { stored.resolve(stage, short).unwrap() }
                        else { super::super::shader(stage, stored.0.get(short).unwrap().1) };
                    fingerprint.update(s.stage.as_bytes());
                    fingerprint.update(s.hash.as_bytes());
                    used += 1;
                }
            }
            let digest = fingerprint.finalize();
            assert_eq!(expected.get_or_insert(digest), &digest);
            println!("listed resolver cached={fast} records={} references={used} containers={} ms={:.2}", recipes.len(), stored.0.len(), began.elapsed().as_secs_f64() * 1000.0);
        }
    }
}
