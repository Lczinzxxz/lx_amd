//! RAM both the title and the card see: a file of memory that is mapped where the title wants it,
//! and at one place of our own the card's driver can import.

#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use pengvin_linux::BackingHandle;

/// The file, open while anything maps it.
#[cfg(unix)]
pub type Backing = OwnedFd;

#[cfg(unix)]
pub fn raw(backing: &Backing) -> BackingHandle {
    backing.as_raw_fd()
}

/// `bytes` of zeroed RAM in a file of their own.
#[cfg(unix)]
pub fn anonymous(bytes: u64) -> std::io::Result<Backing> {
    // SAFETY: a fresh descriptor, owned here; then its size.
    unsafe {
        let fd = libc::memfd_create(c"pengvin-slab".as_ptr(), libc::MFD_CLOEXEC);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let file = OwnedFd::from_raw_fd(fd);
        let size = libc::off_t::try_from(bytes).map_err(|_| std::io::Error::from_raw_os_error(libc::EFBIG))?;
        if libc::ftruncate(fd, size) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(file)
    }
}

/// A section of the system's paging file, closed with this; its views keep its memory.
#[cfg(windows)]
#[derive(Debug)]
pub struct Backing(BackingHandle);

#[cfg(windows)]
impl Drop for Backing {
    fn drop(&mut self) {
        if self.0 == 0 {
            return;
        }
        pengvin_linux::mem::large::closed(self.0);
        // SAFETY: the handle this was made with.
        unsafe { pengvin_linux::winapi::CloseHandle(self.0 as pengvin_linux::winapi::HANDLE) };
    }
}

#[cfg(windows)]
impl Backing {
    /// Of memory that is no file's.
    pub fn none() -> Self {
        Self(0)
    }
}

/// Where our own code reads and writes a pool the card reads in place.
pub(super) enum Seen {
    /// Its file mapped whole, for as long as anything reads it.
    Ours(Mapped),
    /// Its one mapping, the title's.
    #[cfg(windows)]
    Title(std::sync::Arc<super::placed::Memory>),
}

impl Seen {
    pub fn of(backing: &Backing, start: u64, bytes: u64) -> Option<Self> {
        Mapped::of(backing, start, bytes).map(Self::Ours)
    }

    /// None while the title is not shown it.
    pub fn at(&self) -> Option<usize> {
        match self {
            Self::Ours(mapped) => Some(mapped.at),
            #[cfg(windows)]
            Self::Title(memory) => memory.at(),
        }
    }
}

#[cfg(windows)]
pub fn raw(backing: &Backing) -> BackingHandle {
    backing.0
}

#[cfg(windows)]
pub fn anonymous(bytes: u64) -> std::io::Result<Backing> {
    use pengvin_linux::winapi;
    if let Some(section) = pengvin_linux::mem::large::section(bytes) {
        return Ok(Backing(section as BackingHandle));
    }
    // SAFETY: no file, no name: memory only this process has.
    let section = unsafe {
        winapi::CreateFileMappingW(
            winapi::INVALID_HANDLE_VALUE,
            std::ptr::null_mut(),
            winapi::PAGE_READWRITE,
            (bytes >> 32) as u32,
            bytes as u32,
            std::ptr::null(),
        )
    };
    if section.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(Backing(section as BackingHandle))
}

/// `bytes` of a file from `start` mapped wherever there is room, for as long as this lives.
#[derive(Debug)]
pub struct Mapped {
    pub at: usize,
    pub len: usize,
}

impl Mapped {
    pub fn of(backing: &Backing, start: u64, bytes: u64) -> Option<Self> {
        Self::raw(raw(backing), start, bytes)
    }

    #[cfg(unix)]
    pub fn raw(file: BackingHandle, start: u64, bytes: u64) -> Option<Self> {
        let len = usize::try_from(bytes).ok()?;
        // SAFETY: a fresh mapping anywhere of a file the caller holds.
        let at = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file,
                libc::off_t::try_from(start).ok()?,
            )
        };
        (at != libc::MAP_FAILED).then_some(Self { at: at as usize, len })
    }

    #[cfg(windows)]
    pub fn raw(file: BackingHandle, start: u64, bytes: u64) -> Option<Self> {
        use pengvin_linux::winapi;
        let len = usize::try_from(bytes).ok()?;
        // Above the title's addresses: left to the system it may take the low 4 GiB, which the title wants for its own.
        let large = pengvin_linux::mem::large::view(file, 0, start, len);
        let mut above = winapi::MEM_ADDRESS_REQUIREMENTS {
            LowestStartingAddress: pengvin_linux::mem::SPACE.end as *mut _,
            HighestEndingAddress: std::ptr::null_mut(),
            Alignment: if large == 0 { 0 } else { pengvin_linux::mem::large::LARGE },
        };
        let mut placed = winapi::MEM_EXTENDED_PARAMETER {
            Type: winapi::MEM_EXTENDED_PARAMETER_ADDRESS_REQUIREMENTS,
            Value: (&raw mut above) as u64,
        };
        // SAFETY: a fresh view of a section the caller holds, over nothing.
        let at = match winapi::map_view_of_file3() {
            Some(map) => unsafe {
                map(file as winapi::HANDLE, winapi::GetCurrentProcess(), std::ptr::null_mut(), start, len, large, winapi::PAGE_READWRITE, &mut placed, 1)
            },
            None => std::ptr::null_mut(),
        };
        // SAFETY: as above.
        let at = if at.is_null() {
            unsafe { winapi::MapViewOfFile(file as winapi::HANDLE, winapi::FILE_MAP_WRITE, (start >> 32) as u32, start as u32, len) }
        } else {
            at
        };
        (!at.is_null()).then_some(Self { at: at as usize, len })
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: our own mapping, which nothing reads once its last holder is gone.
        #[cfg(unix)]
        unsafe {
            libc::munmap(self.at as *mut _, self.len)
        };
        // SAFETY: as above.
        #[cfg(windows)]
        unsafe {
            pengvin_linux::winapi::UnmapViewOfFile(self.at as *const _)
        };
    }
}
