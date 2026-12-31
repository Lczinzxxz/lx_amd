static INDEX: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// # Safety
/// `base` is the title's image `info` describes, mapped, with its TLS set up (`finish`).
pub unsafe fn remember(base: usize, info: &pengvin_pe::ImageInfo) {
    let Some(tls) = &info.tls else {
        return;
    };
    let dir = (base + tls.directory_rva as usize) as *const u64;
    // SAFETY: the TLS directory is inside the mapped image (the caller's promise); its third
    // field is the address of the title's index, which the native loader wrote.
    let index = unsafe { dir.add(2).read_unaligned() } as usize;
    if index != 0 {
        // SAFETY: the index's address, inside the mapped image.
        let value = unsafe { (index as *const u32).read_unaligned() };
        INDEX.store(value, std::sync::atomic::Ordering::Relaxed);
    }
}

pub fn index() -> Option<u32> {
    let index = INDEX.load(std::sync::atomic::Ordering::Relaxed);
    (index != u32::MAX).then_some(index)
}

pub fn title_block() -> Option<usize> {
    let index = index()?;
    let array = vector();
    if array == 0 {
        return None;
    }
    // SAFETY: the loader allocated the array with a slot for every module's index.
    let block = unsafe { (array as *const usize).add(index as usize).read() };
    (block != 0).then_some(block)
}

#[cfg(windows)]
pub fn matches_code(actual: &[u8], expected: &[u8]) -> bool {
    crate::windows_tls::matches_code(actual, expected)
}

/// `code` of a mapped title as its file has it: Windows' loader moves the thread storage reads.
#[cfg(windows)]
pub fn as_shipped(code: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    crate::windows_tls::as_shipped(code)
}

#[cfg(unix)]
pub fn as_shipped(code: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    code.into()
}

#[cfg(windows)]
#[inline]
pub fn vector() -> usize {
    crate::windows_tls::vector()
}

#[cfg(unix)]
pub fn matches_code(actual: &[u8], expected: &[u8]) -> bool {
    actual == expected
}

#[cfg(unix)]
#[inline(always)]
pub fn vector() -> usize {
    let array: usize;
    // SAFETY: called on a title thread with the emulated TEB in GS.
    unsafe { std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, readonly, preserves_flags)) };
    array
}
