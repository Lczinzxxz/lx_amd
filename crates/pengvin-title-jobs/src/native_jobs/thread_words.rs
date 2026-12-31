//! Words every thread has at the same distance from its segment base, so code we
//! write into the title can reach them in one instruction: `segment:[offset]`.
//!
//! Linux: thread-locals of the program lie there anyway. Windows: they do not (they
//! hang off a table), but the slots `TlsAlloc` gives do, and start as 0 in each thread.

#[cfg(windows)]
mod host {
    use pengvin_linux::winapi::{TlsAlloc, TlsFree, TlsSetValue};
    use std::sync::OnceLock;

    pub(in super::super) const SEGMENT: u8 = 0x65;
    const SLOTS: usize = 0x1480;
    const DIRECT: u32 = 64;
    pub(super) const WORDS: usize = 9;

    /// Where the words start, or none when Windows has no nine slots in a row left.
    pub(super) fn offset() -> Option<usize> {
        static FIRST: OnceLock<Option<u32>> = OnceLock::new();
        FIRST
            .get_or_init(reserve)
            .map(|first| SLOTS + first as usize * size_of::<usize>())
    }

    fn reserve() -> Option<u32> {
        let mut taken: Vec<u32> = Vec::new();
        let mut first = None;
        loop {
            let slot = unsafe { TlsAlloc() };
            if slot == u32::MAX {
                break;
            }
            taken.push(slot);
            if slot >= DIRECT {
                break;
            }
            first = (0..=slot).find(|&at| (at..at + WORDS as u32).all(|slot| taken.contains(&slot)));
            if first.is_some() {
                break;
            }
        }
        let ours = |slot: u32| first.is_some_and(|first| (first..first + WORDS as u32).contains(&slot));
        for slot in taken.into_iter().filter(|&slot| !ours(slot)) {
            unsafe { TlsFree(slot) };
        }
        first.filter(|&first| {
            (first..first + WORDS as u32).all(|slot| unsafe {
                let word = (base() + SLOTS + slot as usize * size_of::<usize>()) as *mut usize;
                let marker = 0x5a5a_0000 + slot as usize;
                let set = TlsSetValue(slot, marker as *mut _) != 0;
                let seen = word.read_volatile() == marker;
                let cleared = TlsSetValue(slot, std::ptr::null_mut()) != 0;
                set && seen && cleared && word.read_volatile() == 0
            })
        })
    }

    pub(super) fn base() -> usize {
        let base: usize;
        unsafe {
            std::arch::asm!("mov {}, gs:[0x30]", out(reg) base, options(nostack, readonly, preserves_flags));
        }
        base
    }
}

#[cfg(unix)]
mod host {
    use std::cell::Cell;

    pub(in super::super) const SEGMENT: u8 = 0x64;
    pub(super) const WORDS: usize = 9;

    #[repr(align(16))]
    struct Words([Cell<usize>; WORDS]);

    thread_local! {
        static OURS: Words = const { Words([const { Cell::new(0) }; WORDS]) };
    }

    pub(super) fn offset() -> Option<usize> {
        Some(OURS.with(|words| words.0.as_ptr() as usize).wrapping_sub(base()))
    }

    pub(super) fn base() -> usize {
        let base: usize;
        unsafe {
            std::arch::asm!("mov {}, fs:[0]", out(reg) base, options(nostack, readonly, preserves_flags));
        }
        base
    }
}

/// The prefix byte that reaches the words of the thread that runs the code.
pub(super) use host::SEGMENT;

/// Four pairs for `herds::claims`, then one word for `idle_locks::kept`.
pub(super) const CLAIMS: usize = 0;
pub(super) const KEPT: usize = 8;

/// The distance of `word` from the segment base, the same in every thread.
pub(super) fn offset(word: usize) -> Option<i32> {
    assert!(word < host::WORDS);
    let at = host::offset()? as isize + (word * size_of::<usize>()) as isize;
    i32::try_from(at).ok()
}

/// This thread's own `word`.
pub(super) fn here(word: usize) -> Option<*mut usize> {
    let offset = offset(word)?;
    Some(host::base().wrapping_add_signed(offset as isize) as *mut usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_thread_has_its_own_words_at_one_offset() {
        let read = |offset: i32| {
            let value: usize;
            unsafe {
                #[cfg(windows)]
                std::arch::asm!("mov {}, gs:[{}]", out(reg) value, in(reg) offset as isize);
                #[cfg(unix)]
                std::arch::asm!("mov {}, fs:[{}]", out(reg) value, in(reg) offset as isize);
            }
            value
        };
        for word in 0..host::WORDS {
            unsafe { here(word).unwrap().write(100 + word) };
        }
        std::thread::spawn(move || {
            for word in 0..host::WORDS {
                assert_eq!(read(offset(word).unwrap()), 0);
                unsafe { here(word).unwrap().write(7) };
            }
        })
        .join()
        .unwrap();
        for word in 0..host::WORDS {
            assert_eq!(read(offset(word).unwrap()), 100 + word);
            unsafe { here(word).unwrap().write(0) };
        }
    }
}
