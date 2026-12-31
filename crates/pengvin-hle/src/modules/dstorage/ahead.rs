use std::collections::HashMap;
#[cfg(unix)]
use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::ops::Range;
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::ffi::{OsStrExt, OsStringExt};
#[cfg(unix)]
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::{Duration, Instant};

use pengvin_linux::thread::{self, Class};

use super::{blocks, disk};

const MAGIC: &[u8; 16] = b"pengvin load 01\n";
const PIECE_BYTES: usize = 16;
const KEPT_FREE: usize = 6 << 30;
const MOST_PIECES: usize = 400_000;
const TOGETHER: usize = 512;
const LARGEST: u64 = 1 << 20;
const GAP: u64 = 32 << 10;
const READERS: usize = 16;
const READERS_UNKNOWN: usize = 4;
const SHADERS_FIRST: Duration = Duration::from_secs(3);
const BEHIND: i32 = 10;
const LOOKS: Duration = Duration::from_millis(50);
const LONGEST: Duration = Duration::from_secs(240);

const ASLEEP: u8 = 0;
const COMING: u8 = 1;
const HERE: u8 = 2;
const GONE: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Piece {
    file: u32,
    len: u32,
    at: u64,
}

impl Piece {
    fn end(&self) -> u64 {
        self.at + u64::from(self.len)
    }
}

struct Seat {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    path: PathBuf,
}

#[derive(Default)]
struct Count {
    reads: AtomicU64,
    bytes: AtomicU64,
}

impl Count {
    const fn new() -> Self {
        Self { reads: AtomicU64::new(0), bytes: AtomicU64::new(0) }
    }

    fn add(&self, len: usize) {
        self.reads.fetch_add(1, Ordering::Relaxed);
        self.bytes.fetch_add(len as u64, Ordering::Relaxed);
    }

    fn mb(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed) >> 20
    }
}

static NOTING: AtomicBool = AtomicBool::new(false);
static SHORT: AtomicBool = AtomicBool::new(false);
static SEATS: Mutex<Vec<Seat>> = Mutex::new(Vec::new());
static PIECES: Mutex<Vec<Piece>> = Mutex::new(Vec::new());
static CHOSEN: Mutex<Option<Instant>> = Mutex::new(None);
static PICKED: Condvar = Condvar::new();
static ALL: Count = Count::new();
static FROM_RAM: Count = Count::new();
static PULLED: Count = Count::new();
static AHEAD: RwLock<Option<Arc<Ahead>>> = RwLock::new(None);

fn lock<T>(own: &Mutex<T>) -> MutexGuard<'_, T> {
    own.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default)]
pub(super) struct Seated(OnceLock<Option<u32>>);

impl Seated {
    fn of(&self, file: &File) -> Option<u32> {
        *self.0.get_or_init(|| seat(file))
    }
}

/// Windows: a file is told from another by its full path.
#[cfg(windows)]
fn seat(file: &File) -> Option<u32> {
    let path = pengvin_linux::file_at::path_of(file)?;
    let mut seats = lock(&SEATS);
    let nth = seats.iter().position(|own| own.path == path).unwrap_or_else(|| {
        seats.push(Seat { path });
        seats.len() - 1
    });
    u32::try_from(nth).ok()
}

#[cfg(unix)]
fn seat(file: &File) -> Option<u32> {
    let meta = file.metadata().ok()?;
    let (dev, ino) = (meta.dev(), meta.ino());
    let mut seats = lock(&SEATS);
    let nth = match seats.iter().position(|own| own.ino == ino && own.dev == dev) {
        Some(nth) => nth,
        None => {
            let path = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()?;
            seats.push(Seat { dev, ino, path });
            seats.len() - 1
        }
    };
    u32::try_from(nth).ok()
}

pub(super) struct Reading {
    file: u32,
    at: u64,
    held: Option<(Arc<Ahead>, usize)>,
}

impl Reading {
    pub(super) fn starts(seated: &Seated, file: &File, at: u64) -> Option<Self> {
        if !NOTING.load(Ordering::Acquire) {
            return None;
        }
        let file = seated.of(file)?;
        let ahead = AHEAD.read().unwrap_or_else(|e| e.into_inner()).clone();
        let held = ahead.and_then(|ahead| {
            let nth = *ahead.places.get(&(file, at))? as usize;
            match ahead.states[nth].compare_exchange(ASLEEP, GONE, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => {
                    ahead.leaves(nth);
                    None
                }
                Err(state) => (state != GONE).then_some((ahead, nth)),
            }
        });
        Some(Self { file, at, held })
    }

    pub(super) fn is_held(&self) -> bool {
        self.held.is_some()
    }

    pub(super) fn ends(self, len: usize) {
        ALL.add(len);
        if self.is_held() {
            FROM_RAM.add(len);
        }
        if let Ok(len) = u32::try_from(len) {
            let mut pieces = lock(&PIECES);
            if pieces.len() < MOST_PIECES {
                pieces.push(Piece { file: self.file, len, at: self.at });
            }
        }
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        if let Some((ahead, nth)) = self.held.take()
            && ahead.states[nth].swap(GONE, Ordering::AcqRel) != GONE
        {
            ahead.leaves(nth);
        }
    }
}

pub(crate) fn save_chosen() {
    if NOTING.load(Ordering::Acquire) {
        lock(&CHOSEN).get_or_insert_with(Instant::now);
        PICKED.notify_all();
    }
}

#[cfg(unix)]
fn path_from(bytes: &[u8]) -> Option<PathBuf> {
    Some(PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

#[cfg(windows)]
fn path_from(bytes: &[u8]) -> Option<PathBuf> {
    String::from_utf8(bytes.to_vec()).ok().map(PathBuf::from)
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}

/// A name that is not whole text gets an empty one: its reads are not brought ahead.
#[cfg(windows)]
fn path_bytes(path: &Path) -> &[u8] {
    path.to_str().unwrap_or_default().as_bytes()
}

struct List {
    paths: Vec<PathBuf>,
    pieces: Vec<Piece>,
}

fn took<'a>(rest: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
    let (own, after) = rest.split_at_checked(len)?;
    *rest = after;
    Some(own)
}

fn word(rest: &mut &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(took(rest, 4)?.try_into().ok()?))
}

impl List {
    fn read(path: &Path) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        let mut rest = &bytes[..];
        if took(&mut rest, MAGIC.len())? != MAGIC {
            return None;
        }
        let files = word(&mut rest)?;
        let paths = (0..files)
            .map(|_| {
                let len = word(&mut rest)? as usize;
                path_from(took(&mut rest, len)?)
            })
            .collect::<Option<Vec<_>>>()?;
        let pieces = rest
            .chunks_exact(PIECE_BYTES)
            .map(|mut own| {
                let (file, len) = (word(&mut own)?, word(&mut own)?);
                let at = u64::from_le_bytes(own.try_into().ok()?);
                (file < files && at.checked_add(u64::from(len)).is_some()).then_some(Piece { file, len, at })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self { paths, pieces })
    }

    fn write(&self, path: &Path) -> io::Result<()> {
        let mut out = Vec::with_capacity(128 * self.paths.len() + PIECE_BYTES * self.pieces.len() + 32);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(self.paths.len() as u32).to_le_bytes());
        for path in &self.paths {
            let bytes = path_bytes(path);
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(bytes);
        }
        for piece in &self.pieces {
            out.extend_from_slice(&piece.file.to_le_bytes());
            out.extend_from_slice(&piece.len.to_le_bytes());
            out.extend_from_slice(&piece.at.to_le_bytes());
        }
        let fresh = path.with_extension("new");
        std::fs::write(&fresh, &out)?;
        std::fs::rename(&fresh, path)
    }
}

struct Unit {
    file: u32,
    first: u32,
    count: u32,
    left: AtomicU32,
    held: AtomicU64,
}

impl Unit {
    fn pieces(&self) -> Range<usize> {
        self.first as usize..(self.first + self.count) as usize
    }
}

struct Ahead {
    files: Vec<Option<super::Files>>,
    pieces: Vec<Piece>,
    states: Box<[AtomicU8]>,
    places: HashMap<(u32, u64), u32>,
    units: Vec<Unit>,
    next: AtomicUsize,
    out: AtomicU64,
    used: Mutex<Vec<u32>>,
    is_over: AtomicBool,
}

impl Ahead {
    fn of(list: &List) -> Self {
        let mut files: Vec<Option<super::Files>> = Vec::new();
        let seats: Vec<Option<u32>> = list
            .paths
            .iter()
            .map(|path| {
                let file = File::open(path).ok()?;
                let own = seat(&file)?;
                #[cfg(unix)]
                unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_RANDOM) };
                files.resize_with(files.len().max(own as usize + 1), || None);
                files[own as usize] = Some(super::Files::new(file));
                Some(own)
            })
            .collect();
        let mut places = HashMap::with_capacity(list.pieces.len());
        let mut pieces: Vec<Piece> = list
            .pieces
            .iter()
            .filter_map(|piece| Some(Piece { file: seats[piece.file as usize]?, ..*piece }))
            .filter(|piece| piece.len != 0 && places.insert((piece.file, piece.at), 0).is_none())
            .collect();
        let mut units: Vec<Unit> = Vec::new();
        for (nth, batch) in pieces.chunks_mut(TOGETHER).enumerate() {
            batch.sort_unstable_by_key(|piece| (piece.file, piece.at));
            let mut last: Option<(u32, u64, u64)> = None;
            for (i, piece) in batch.iter().enumerate() {
                let joins = last.is_some_and(|(file, from, end)| {
                    file == piece.file && piece.at <= end + GAP && piece.end().saturating_sub(from) <= LARGEST
                });
                if let (true, Some(unit), Some((_, _, end))) = (joins, units.last_mut(), &mut last) {
                    unit.count += 1;
                    *unit.left.get_mut() += 1;
                    *end = (*end).max(piece.end());
                } else {
                    let first = (nth * TOGETHER + i) as u32;
                    units.push(Unit { file: piece.file, first, count: 1, left: AtomicU32::new(1), held: AtomicU64::new(0) });
                    last = Some((piece.file, piece.at, piece.end()));
                }
            }
        }
        for (nth, piece) in pieces.iter().enumerate() {
            places.insert((piece.file, piece.at), nth as u32);
        }
        Self {
            files,
            states: pieces.iter().map(|_| AtomicU8::new(ASLEEP)).collect(),
            pieces,
            places,
            units,
            next: AtomicUsize::new(0),
            out: AtomicU64::new(0),
            used: Mutex::new(Vec::new()),
            is_over: AtomicBool::new(false),
        }
    }

    fn file(&self, unit: &Unit) -> Option<&super::Files> {
        self.files.get(unit.file as usize)?.as_ref()
    }

    fn span(&self, pieces: impl Iterator<Item = usize>) -> Option<Range<u64>> {
        pieces.map(|nth| &self.pieces[nth]).fold(None, |span: Option<Range<u64>>, piece| {
            Some(span.map_or(piece.at..piece.end(), |span| span.start.min(piece.at)..span.end.max(piece.end())))
        })
    }

    fn leaves(&self, nth: usize) {
        let unit = self.units.partition_point(|unit| unit.first as usize <= nth) - 1;
        if self.units[unit].left.fetch_sub(1, Ordering::AcqRel) == 1 {
            lock(&self.used).push(unit as u32);
        }
    }

    fn lets_go(&self, unit: &Unit, keeps: bool) {
        let held = unit.held.swap(0, Ordering::AcqRel);
        if held == 0 {
            return;
        }
        self.out.fetch_sub(held, Ordering::AcqRel);
        // Windows takes what was read back by itself: its file cache counts as free RAM.
        #[cfg(windows)]
        let _ = keeps;
        #[cfg(unix)]
        if !keeps && let (Some(file), Some(span)) = (self.file(unit), self.span(unit.pieces())) {
            unsafe {
                libc::posix_fadvise(file.first.as_raw_fd(), span.start as i64, (span.end - span.start) as i64, libc::POSIX_FADV_DONTNEED);
            }
        }
    }

    fn sweeps(&self) {
        let used = std::mem::take(&mut *lock(&self.used));
        if !used.is_empty() {
            let keeps = blocks::room_for_file_cache();
            used.into_iter().for_each(|unit| self.lets_go(&self.units[unit as usize], keeps));
        }
    }

    fn ends(&self) {
        self.is_over.store(true, Ordering::Release);
        self.sweeps();
        self.units.iter().for_each(|unit| self.lets_go(unit, false));
    }

    fn has_room(&self, len: u64) -> bool {
        loop {
            let (_, available) = blocks::available();
            let Some(spare) = available.checked_sub(KEPT_FREE) else {
                SHORT.store(true, Ordering::Relaxed);
                return false;
            };
            if self.out.load(Ordering::Acquire) + len <= spare as u64 {
                return true;
            }
            if self.is_over.load(Ordering::Acquire) {
                return false;
            }
            std::thread::park_timeout(LOOKS);
        }
    }

    fn pulls(&self) {
        let began = Instant::now();
        while !pengvin_gpu::d3d12x::shader_catalog_opened() && began.elapsed() < SHADERS_FIRST && !self.is_over.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut room = vec![0u8; LARGEST as usize];
        while !self.is_over.load(Ordering::Acquire)
            && let Some(unit) = self.units.get(self.next.fetch_add(1, Ordering::Relaxed))
        {
            let whole = self.span(unit.pieces()).map_or(0, |span| span.end - span.start);
            if !self.has_room(whole) {
                return;
            }
            unit.held.store(whole, Ordering::Release);
            self.out.fetch_add(whole, Ordering::AcqRel);
            let turns = |nth: usize, from: u8, to: u8| {
                self.states[nth].compare_exchange(from, to, Ordering::AcqRel, Ordering::Relaxed).is_ok()
            };
            let Some(span) = self.span(unit.pieces().filter(|&nth| turns(nth, ASLEEP, COMING))) else {
                self.lets_go(unit, true);
                continue;
            };
            let bytes = (span.end - span.start) as usize;
            let came = self.file(unit).is_some_and(|file| reads_through(file, span, &mut room));
            for nth in unit.pieces() {
                if turns(nth, COMING, if came { HERE } else { GONE }) && !came {
                    self.leaves(nth);
                }
            }
            if came {
                PULLED.add(bytes);
            }
        }
    }
}

fn reads_through(file: &super::Files, span: Range<u64>, room: &mut [u8]) -> bool {
    // A handle for each reader: Windows lets the readers of one in one after another.
    let mut at = span.start;
    while at < span.end {
        let len = room.len().min((span.end - at) as usize);
        match file.read_at(&mut room[..len], at) {
            Ok(n) if n > 0 => at += n as u64,
            _ => return false,
        }
    }
    true
}

pub fn start(list: PathBuf) {
    NOTING.store(true, Ordering::Release);
    if let Err(error) = thread::spawn(Class::Io, "dstorage ahead", 0, move || watches(&list)) {
        NOTING.store(false, Ordering::Release);
        tracing::warn!(%error, "dstorage: what the last load read is not brought ahead");
    }
}

fn watches(path: &Path) {
    thread::lower_current(BEHIND);
    let list = List::read(path);
    let readers = list.as_ref().and_then(|list| list.paths.first()).and_then(|file| disk::is_spinning(file)).map_or(
        READERS_UNKNOWN,
        |is_spinning| if is_spinning { 1 } else { READERS },
    );
    let ahead = list.map(|list| Arc::new(Ahead::of(&list)));
    if let Some(ahead) = &ahead {
        tracing::info!(
            reads = ahead.pieces.len(),
            mb = ahead.pieces.iter().map(|piece| u64::from(piece.len)).sum::<u64>() >> 20,
            units = ahead.units.len(),
            readers,
            "dstorage: what the last load read comes to RAM ahead of this one"
        );
        *AHEAD.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(ahead));
        for i in 0..readers {
            let ahead = Arc::clone(ahead);
            let spawned = thread::spawn(Class::Io, &format!("dstorage ahead {i}"), 0, move || {
                thread::lower_current(BEHIND);
                ahead.pulls();
            });
            if spawned.is_err() {
                break;
            }
        }
    }
    let began = Instant::now();
    let chosen = waits_for_the_world(ahead.as_deref());
    NOTING.store(false, Ordering::Release);
    *AHEAD.write().unwrap_or_else(|e| e.into_inner()) = None;
    if let Some(ahead) = &ahead {
        ahead.ends();
    }
    pengvin_gpu::um::drop_gathered();
    pengvin_gpu::d3d12x::load_is_over();
    let pieces = std::mem::take(&mut *lock(&PIECES));
    let Some(chosen) = chosen else { return };
    tracing::info!(
        ms = chosen.unwrap_or(began).elapsed().as_millis() as u64,
        from = if chosen.is_some() { "save" } else { "start" },
        ms_since_start = began.elapsed().as_millis() as u64,
        reads = pieces.len(),
        read_mb = ALL.mb(),
        ahead_mb = FROM_RAM.mb(),
        pulled_mb = PULLED.mb(),
        short_of_ram = SHORT.load(Ordering::Relaxed),
        "load: from the save to the world"
    );
    let paths = lock(&SEATS).iter().map(|seat| seat.path.clone()).collect();
    if let Err(error) = (List { paths, pieces }).write(path) {
        tracing::warn!(path = %path.display(), %error, "dstorage: what this load read is not written down");
    }
}

fn waits_for_the_world(ahead: Option<&Ahead>) -> Option<Option<Instant>> {
    loop {
        let chosen = *PICKED.wait_timeout(lock(&CHOSEN), LOOKS).unwrap_or_else(|e| e.into_inner()).0;
        pengvin_gpu::pacing::hurry(pengvin_game::loading::hurries());
        if pengvin_game::loading::playing() {
            return Some(chosen);
        }
        if chosen.is_some_and(|chosen| chosen.elapsed() > LONGEST) {
            return None;
        }
        if let Some(ahead) = ahead {
            ahead.sweeps();
        }
    }
}
