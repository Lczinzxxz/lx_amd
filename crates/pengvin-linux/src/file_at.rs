//! Reads and writes at a place in a file, and what tells one file from another, by the same names
//! on both systems.

#[cfg(unix)]
pub use std::os::unix::fs::FileExt;

#[cfg(windows)]
pub trait FileExt {
    fn read_exact_at(&self, bytes: &mut [u8], at: u64) -> std::io::Result<()>;
    fn write_all_at(&self, bytes: &[u8], at: u64) -> std::io::Result<()>;
}

/// They move the file's own position, unlike Unix's; nothing here reads by that.
#[cfg(windows)]
impl FileExt for std::fs::File {
    fn read_exact_at(&self, mut bytes: &mut [u8], mut at: u64) -> std::io::Result<()> {
        use std::os::windows::fs::FileExt as _;
        while !bytes.is_empty() {
            let got = self.seek_read(bytes, at)?;
            if got == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            bytes = &mut bytes[got..];
            at += got as u64;
        }
        Ok(())
    }

    fn write_all_at(&self, mut bytes: &[u8], mut at: u64) -> std::io::Result<()> {
        use std::os::windows::fs::FileExt as _;
        while !bytes.is_empty() {
            let put = self.seek_write(bytes, at)?;
            if put == 0 {
                return Err(std::io::ErrorKind::WriteZero.into());
            }
            bytes = &bytes[put..];
            at += put as u64;
        }
        Ok(())
    }
}

/// More handles than threads that read at once; two threads with one handle only wait for each other.
#[cfg(windows)]
const HANDLES: usize = 32;

/// A file many threads read at once. Windows lets the readers of one handle in one after another, however many
/// wait (12 threads: 210 MB/s and single reads of over a second, against 1700 MB/s and 2 ms with a handle each), so
/// each thread gets a handle of its own when it first reads; on Unix `pread` is enough.
#[cfg(windows)]
#[derive(Default)]
pub struct Together {
    handles: [std::sync::OnceLock<Option<std::fs::File>>; HANDLES],
}

#[cfg(windows)]
impl Together {
    /// The calling thread's handle of `file`; `file` itself where the system gives no other.
    pub fn of<'a>(&'a self, file: &'a std::fs::File) -> &'a std::fs::File {
        self.handle(file, 0).unwrap_or(file)
    }

    fn handle(&self, file: &std::fs::File, flags: u32) -> Option<&std::fs::File> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        thread_local!(static OWN: usize = NEXT.fetch_add(1, Ordering::Relaxed) % HANDLES);
        // A thread that is ending has no number any more.
        let own = OWN.try_with(|own| *own).unwrap_or(0);
        self.handles[own].get_or_init(|| again(file, flags)).as_ref()
    }
}

/// The same as [`Together`], read past the system's file cache: what Linux drops from the cache after a read while RAM is
/// short never gets into it here.
#[cfg(windows)]
#[derive(Default)]
pub struct Past(Together);

#[cfg(windows)]
impl Past {
    /// `None`: this file is not read that way, or this read failed; the usual way says why.
    pub fn read(&self, file: &std::fs::File, out: &mut [u8], offset: u64) -> Option<usize> {
        use std::os::windows::fs::FileExt as _;
        /// Offsets, lengths and addresses such reads want, on every drive.
        const SECTOR: usize = 4096;
        const ROOM: usize = 1 << 20;
        #[repr(align(4096))]
        struct Room([u8; ROOM]);
        thread_local!(static HELD: std::cell::RefCell<Option<Box<Room>>> = const { std::cell::RefCell::new(None) });

        let file = self.0.handle(file, NO_BUFFERING)?;
        let lead = (offset % SECTOR as u64) as usize;
        let wanted = (lead + out.len()).min(ROOM);
        let sectors = wanted.next_multiple_of(SECTOR);
        if lead == 0 && out.len() >= SECTOR && (out.as_ptr() as usize).is_multiple_of(SECTOR) {
            let whole = out.len().min(4 * ROOM) / SECTOR * SECTOR;
            return file.seek_read(&mut out[..whole], offset).ok();
        }
        HELD.try_with(|held| {
            let mut held = held.borrow_mut();
            // SAFETY: bytes, for which zeros are fine; too large to be made on the stack first.
            let room = held.get_or_insert_with(|| unsafe { Box::<Room>::new_zeroed().assume_init() });
            let got = file.seek_read(&mut room.0[..sectors], offset - lead as u64).ok()?;
            let got = got.min(wanted).saturating_sub(lead);
            out[..got].copy_from_slice(&room.0[lead..lead + got]);
            Some(got)
        })
        .ok()?
    }
}

/// Asks for a part of a file before it is read, as `posix_fadvise(WILLNEED)` does on Linux: a read nobody waits for brings it
/// into the system's file cache, and its bytes go nowhere.
#[cfg(windows)]
#[derive(Default)]
pub struct Soon(std::sync::OnceLock<Option<std::fs::File>>);

/// What Windows writes to when a read ends (`OVERLAPPED`).
#[cfg(windows)]
#[repr(C)]
struct Overlapped {
    status: usize,
    got: usize,
    at: [u32; 2],
    event: usize,
}

#[cfg(windows)]
struct Asked {
    is_taken: std::sync::atomic::AtomicBool,
    read: std::cell::UnsafeCell<Overlapped>,
}

// SAFETY: only who takes it writes to it, and only while Windows is done with it.
#[cfg(windows)]
unsafe impl Sync for Asked {}

#[cfg(windows)]
impl Soon {
    /// Longest part asked for at once.
    pub const LONGEST: usize = 1 << 20;

    /// Whether it was asked for: not when too many are still under way.
    pub fn ask(&self, file: &std::fs::File, at: u64, len: usize) -> bool {
        use std::ffi::c_void;
        use std::os::windows::io::AsRawHandle;
        use std::sync::atomic::{AtomicBool, Ordering, fence};
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn ReadFile(file: *mut c_void, to: *mut c_void, len: u32, got: *mut u32, read: *mut Overlapped) -> i32;
            fn VirtualAlloc(at: *mut c_void, len: usize, kind: u32, access: u32) -> *mut c_void;
        }
        const OVERLAPPED: u32 = 0x4000_0000;
        const RESERVE_AND_COMMIT: u32 = 0x3000;
        const READ_AND_WRITE: u32 = 4;
        const PENDING: usize = 0x103;
        const AT_ONCE: usize = 32;
        // They stay for good: Windows may write to them until the last read has ended.
        static ASKED: [Asked; AT_ONCE] = [const {
            Asked {
                is_taken: AtomicBool::new(false),
                read: std::cell::UnsafeCell::new(Overlapped { status: 0, got: 0, at: [0; 2], event: 0 }),
            }
        }; AT_ONCE];
        // Where all of them put their bytes, over each other; nobody reads them.
        static NOWHERE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

        let Some(file) = self.0.get_or_init(|| again(file, OVERLAPPED)) else {
            return false;
        };
        // SAFETY: new memory, kept for good.
        let nowhere = *NOWHERE
            .get_or_init(|| unsafe { VirtualAlloc(std::ptr::null_mut(), Self::LONGEST, RESERVE_AND_COMMIT, READ_AND_WRITE) } as usize);
        if nowhere == 0 {
            return false;
        }
        for asked in &ASKED {
            if asked.is_taken.swap(true, Ordering::Acquire) {
                continue;
            }
            let read = asked.read.get();
            // SAFETY: taken above, so no other thread writes to it; Windows writes the status last.
            let is_free = unsafe { (&raw const (*read).status).read_volatile() } != PENDING;
            if is_free {
                fence(Ordering::Acquire);
                // SAFETY: Windows is done with it; it and the bytes stay for good.
                unsafe {
                    read.write(Overlapped { status: 0, got: 0, at: [at as u32, (at >> 32) as u32], event: 0 });
                    ReadFile(
                        file.as_raw_handle(),
                        nowhere as *mut c_void,
                        len.min(Self::LONGEST) as u32,
                        std::ptr::null_mut(),
                        read,
                    );
                }
            }
            asked.is_taken.store(false, Ordering::Release);
            if is_free {
                return true;
            }
        }
        false
    }
}

#[cfg(windows)]
const NO_BUFFERING: u32 = 0x2000_0000;

/// The same open file under another handle, to read, with these flags.
#[cfg(windows)]
fn again(file: &std::fs::File, flags: u32) -> Option<std::fs::File> {
    use std::ffi::c_void;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ReOpenFile(file: *mut c_void, access: u32, share: u32, flags: u32) -> *mut c_void;
    }
    const GENERIC_READ: u32 = 0x8000_0000;
    const SHARE_ALL: u32 = 7;
    // SAFETY: an open handle; the new one is ours alone.
    let again = unsafe { ReOpenFile(file.as_raw_handle(), GENERIC_READ, SHARE_ALL, flags) };
    (!again.is_null() && again as isize != -1).then(|| unsafe { std::fs::File::from_raw_handle(again) })
}

/// The whole path of an open file.
#[cfg(windows)]
pub fn path_of(file: &std::fs::File) -> Option<std::path::PathBuf> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(file: *mut c_void, path: *mut u16, room: u32, flags: u32) -> u32;
    }
    let mut path = vec![0u16; 1024];
    loop {
        // SAFETY: an open handle and a buffer of the length given.
        let len = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), path.as_mut_ptr(), path.len() as u32, 0) } as usize;
        match len {
            0 => return None,
            _ if len < path.len() => return Some(std::ffi::OsString::from_wide(&path[..len]).into()),
            _ => path.resize(len + 1, 0),
        }
    }
}

/// Whether the disk that holds `file` has to move a head to it; `None` where Windows does not say.
#[cfg(windows)]
pub fn is_spinning(file: &std::path::Path) -> Option<bool> {
    use std::ffi::c_void;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::{Component, Prefix};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn DeviceIoControl(
            device: *mut c_void, code: u32, input: *const c_void, input_len: u32, out: *mut c_void, out_len: u32,
            got: *mut u32, overlapped: *mut c_void,
        ) -> i32;
    }
    const QUERY_PROPERTY: u32 = 0x002d_1400;
    const SEEK_PENALTY: u32 = 7;
    const SHARE_ALL: u32 = 7;
    let file = file.canonicalize().ok()?;
    let Component::Prefix(prefix) = file.components().next()? else { return None };
    let (Prefix::VerbatimDisk(letter) | Prefix::Disk(letter)) = prefix.kind() else { return None };
    // Asked without any access to the disk itself, which needs no rights.
    let disk = std::fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(SHARE_ALL)
        .open(format!(r"\\.\{}:", char::from(letter)))
        .ok()?;
    let asked = [SEEK_PENALTY, 0, 0];
    let mut said = [0u8; 12];
    let mut got = 0;
    // SAFETY: STORAGE_PROPERTY_QUERY in, DEVICE_SEEK_PENALTY_DESCRIPTOR out, both of the lengths given.
    let ok = unsafe {
        DeviceIoControl(
            disk.as_raw_handle(), QUERY_PROPERTY, asked.as_ptr().cast(), 12, said.as_mut_ptr().cast(), 12, &raw mut got,
            std::ptr::null_mut(),
        )
    };
    (ok != 0 && got >= 9).then_some(said[8] != 0)
}

/// Changes when the file is another or was written: its number, change and write times where the
/// system tells them. Windows tells no number without opening it, so its size and times stand for it.
pub fn stamp(meta: &std::fs::Metadata) -> [u64; 7] {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        [
            meta.dev(),
            meta.ino(),
            meta.len(),
            meta.ctime() as u64,
            meta.ctime_nsec() as u64,
            meta.mtime() as u64,
            meta.mtime_nsec() as u64,
        ]
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        [0, 0, meta.len(), meta.creation_time(), 0, meta.last_write_time(), 0]
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::{FileExt, Together};

    #[test]
    fn each_thread_reads_the_same_file_by_its_own_handle() {
        use std::os::windows::io::AsRawHandle;
        let path = std::env::temp_dir().join(format!("pengvin-together-{}", std::process::id()));
        let bytes: Vec<u8> = (0..1_000_003u32).map(|i| (i * 7 >> 3) as u8).collect();
        std::fs::write(&path, &bytes).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let many = Together::default();
        let handles = std::sync::Mutex::new(std::collections::BTreeSet::new());
        std::thread::scope(|scope| {
            for t in 0..8usize {
                let (many, file, bytes, handles) = (&many, &file, &bytes, &handles);
                scope.spawn(move || {
                    handles.lock().unwrap().insert(many.of(file).as_raw_handle() as usize);
                    for i in 0..400 {
                        let at = (i * 65_537 + t * 12_289) % (bytes.len() - 30_000);
                        let mut out = vec![0; 30_000];
                        many.of(file).read_exact_at(&mut out, at as u64).unwrap();
                        assert_eq!(out, bytes[at..at + 30_000]);
                    }
                });
            }
        });
        let handles = handles.into_inner().unwrap();
        assert_eq!(handles.len(), 8);
        assert!(!handles.contains(&(file.as_raw_handle() as usize)));
        drop((many, file));
        std::fs::remove_file(path).unwrap();
    }
}
