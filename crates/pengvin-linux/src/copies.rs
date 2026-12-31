//! Memory copies on processors where `rep movsb` can be slow.
//!
//! On AMD's family 19h (Zen 3 and 4) `rep movsb` falls to a tenth of its speed when the target lies up to 63 bytes
//! behind the source within a page of 4 KiB (5800X3D: 1.1 against 7.5 GB/s in the cache, 2.9 against 14 from RAM).
//! glibc avoids it there; Microsoft's runtime copies 8 KiB to 1.5 MiB that way whatever the places. The title brings
//! such a runtime along (both systems), and on Windows our program and the card's driver use the system's.
//!
//! Off: flown on a 5800X3D it gave nothing (under half a percent of the bytes copied in play lie in the bad places).
//! `PENGVIN_TEST_COPIES`: `on`, or `title` and `ours` for one half, `count` also counts our copies.

use std::sync::LazyLock;
#[cfg(any(windows, test))]
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

struct Asked {
    title: bool,
    #[cfg_attr(not(windows), allow(dead_code))]
    ours: bool,
    #[cfg_attr(not(windows), allow(dead_code))]
    count: bool,
}

static ASKED: LazyLock<Asked> = LazyLock::new(|| {
    let word = std::env::var("PENGVIN_TEST_COPIES").unwrap_or_default();
    let here = matches!(word.as_str(), "on" | "title" | "ours" | "count") && slow_here();
    Asked { title: here && word != "ours", ours: here && word != "title", count: word == "count" }
});

/// An AMD processor of family 19h with AVX2.
fn slow_here() -> bool {
    use std::arch::x86_64::__cpuid;
    let vendor = __cpuid(0);
    let family = __cpuid(1).eax;
    let family = (family >> 8 & 0xf) + (family >> 20 & 0xff);
    (vendor.ebx, vendor.edx, vendor.ecx) == (0x6874_7541, 0x6974_6e65, 0x444d_4163)
        && family == 0x19
        && std::arch::is_x86_feature_detected!("avx2")
}

/// `cmp r8, 0x180000; ja +0x0d; test byte ptr [rip+d], 2; jne`: the runtime's question whether to copy with `rep movsb`.
/// Gives the offset of the flag's byte from the start of `code`.
fn flag_in(code: &[u8]) -> Option<usize> {
    const ASKS: [u8; 11] = [0x49, 0x81, 0xf8, 0, 0, 0x18, 0, 0x77, 0x0d, 0xf6, 0x05];
    let at = code.windows(18).position(|w| w[..11] == ASKS && w[15..18] == [2, 0x0f, 0x85])?;
    let far = i32::from_le_bytes(code[at + 11..at + 15].try_into().ok()?);
    (at + 16).checked_add_signed(far as isize)
}

/// Makes a runtime of the title's copy with AVX instead of `rep movsb`. True where it did.
///
/// # Safety
/// `base` is the mapped image of the library named `name`; its start code has run (it sets the flag).
pub unsafe fn title_runtime(name: &str, base: *mut u8) -> bool {
    if !ASKED.title || !name.eq_ignore_ascii_case("vcruntime140.dll") {
        return false;
    }
    // SAFETY: the caller's word: the image's headers, and its code as they give it.
    let (code, from, size) = unsafe {
        let u32_at = |at: usize| base.add(at).cast::<u32>().read_unaligned() as usize;
        let head = u32_at(0x3c) + 24;
        let from = u32_at(head + 20);
        (std::slice::from_raw_parts(base.add(from), u32_at(head + 4)), from, u32_at(head + 56))
    };
    let flag = flag_in(code).map(|at| from + at).filter(|&at| at < size);
    let Some(at) = flag else {
        tracing::warn!("copies: the title's runtime asks for no flag that is known; its copies stay as they are");
        return false;
    };
    // SAFETY: a byte of the library's own data, which its start code writes as well.
    unsafe {
        let flag = base.add(at);
        tracing::info!(was = *flag, at, "copies: the title's runtime copies without rep movsb");
        *flag &= !2;
    }
    true
}

/// The system's `memcpy`, which also moves.
#[cfg(any(windows, test))]
static BEFORE: AtomicUsize = AtomicUsize::new(0);
#[cfg(any(windows, test))]
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

#[cfg(any(windows, test))]
const FROM: usize = 8 << 10;
/// Above this the system's own way (past the cache) is quicker, unless the places are the bad ones.
#[cfg(any(windows, test))]
const FAR: usize = 1 << 20;

#[cfg(any(windows, test))]
unsafe extern "C" fn copy(to: *mut u8, from: *const u8, n: usize) -> *mut u8 {
    let gap = (to as usize).wrapping_sub(from as usize);
    // Overlapping, the target behind the source: that way round is the system's.
    if n < FROM || gap < n || (n > FAR && !bad(gap)) {
        // SAFETY: set before this function is put anywhere; the same promise as `memmove`'s.
        return unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(*mut u8, *const u8, usize) -> *mut u8>(
                BEFORE.load(Ordering::Relaxed),
            )(to, from, n)
        };
    }
    // SAFETY: both ranges are the caller's; put in place only with AVX2; upwards is right for a target before the source.
    unsafe { up(to, from, n) };
    to
}

/// The target up to 63 bytes behind the source within a page.
#[cfg(any(windows, test))]
fn bad(gap: usize) -> bool {
    (1..64).contains(&(gap & 4095))
}

#[cfg(any(windows, test))]
#[target_feature(enable = "avx2")]
unsafe fn up(to: *mut u8, from: *const u8, n: usize) {
    use std::arch::x86_64::*;
    debug_assert!(n >= 256);
    // SAFETY: every read and write lies within `n` bytes of its start. Upwards, each piece is read before a target before
    // the source can reach it; the two ends are read first and written last.
    unsafe {
        let first = _mm256_loadu_si256(from.cast());
        let last = _mm256_loadu_si256(from.add(n - 32).cast());
        let mut at = 32 - (to as usize & 31);
        while at + 128 <= n {
            let (f, t) = (from.add(at), to.add(at));
            let a = _mm256_loadu_si256(f.cast());
            let b = _mm256_loadu_si256(f.add(32).cast());
            let c = _mm256_loadu_si256(f.add(64).cast());
            let d = _mm256_loadu_si256(f.add(96).cast());
            _mm256_store_si256(t.cast(), a);
            _mm256_store_si256(t.add(32).cast(), b);
            _mm256_store_si256(t.add(64).cast(), c);
            _mm256_store_si256(t.add(96).cast(), d);
            at += 128;
        }
        while at + 32 <= n {
            let one = _mm256_loadu_si256(from.add(at).cast());
            _mm256_store_si256(to.add(at).cast(), one);
            at += 32;
        }
        _mm256_storeu_si256(to.add(n - 32).cast(), last);
        _mm256_storeu_si256(to.cast(), first);
    }
}

#[cfg(windows)]
unsafe extern "C" fn counted(to: *mut u8, from: *const u8, n: usize) -> *mut u8 {
    if n >= FROM {
        let gap = (to as usize).wrapping_sub(from as usize);
        COUNTS[0].fetch_add(1, Ordering::Relaxed);
        COUNTS[1].fetch_add(n as u64, Ordering::Relaxed);
        if bad(gap) {
            COUNTS[2].fetch_add(1, Ordering::Relaxed);
            COUNTS[3].fetch_add(n as u64, Ordering::Relaxed);
        }
    }
    // SAFETY: the caller's promise.
    unsafe { copy(to, from, n) }
}

/// Points the program's and the driver's `memcpy` and `memmove` at ours. Called once the driver is loaded.
#[cfg(windows)]
pub fn ours() {
    use crate::winapi as w;
    if !ASKED.ours {
        return;
    }
    let mut places = 0;
    for name in [None, Some("vulkan_radeon.dll")] {
        let wide: Option<Vec<u16>> = name.map(|n| n.encode_utf16().chain([0]).collect());
        // SAFETY: a name ended by zero, or none for the program itself.
        let base = unsafe { w::GetModuleHandleW(wide.as_ref().map_or(std::ptr::null(), |n| n.as_ptr())) } as *mut u8;
        if base.is_null() {
            continue;
        }
        // SAFETY: a loaded image: its headers, import tables and names are readable and stay.
        for slot in unsafe { imports(base) } {
            let mut old = 0;
            // SAFETY: a slot of the import table, eight aligned bytes; written whole, so callers see one or the other.
            unsafe {
                let was = *slot;
                let _ = BEFORE.compare_exchange(0, was, Ordering::Relaxed, Ordering::Relaxed);
                if w::VirtualProtect(slot.cast(), 8, w::PAGE_READWRITE, &mut old) == 0 {
                    continue;
                }
                let new = if ASKED.count { counted as *const () } else { copy as *const () } as usize;
                (*slot.cast::<AtomicUsize>()).store(new, Ordering::Release);
                w::VirtualProtect(slot.cast(), 8, old, &mut old);
            }
            places += 1;
        }
    }
    tracing::info!(places, "copies: ours without rep movsb");
    if ASKED.count {
        let _ = std::thread::Builder::new().name("copies".into()).spawn(|| {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(20));
                let [n, bytes, bad, bad_bytes] = [0, 1, 2, 3].map(|i| COUNTS[i].swap(0, Ordering::Relaxed));
                tracing::info!(n, mb = bytes >> 20, bad, bad_mb = bad_bytes >> 20, "copies: of 8 KiB and more in 20 s");
            }
        });
    }
}

/// The slots of `memcpy` and `memmove` from the C runtime in a loaded image's import table.
#[cfg(windows)]
unsafe fn imports(base: *mut u8) -> Vec<*mut usize> {
    let mut found = Vec::new();
    // SAFETY: the caller gives a loaded image.
    unsafe {
        let u32_at = |at: usize| base.add(at).cast::<u32>().read_unaligned() as usize;
        let text = |at: usize| std::ffi::CStr::from_ptr(base.add(at).cast()).to_bytes();
        let pe = u32_at(0x3c);
        let mut entry = u32_at(pe + 24 + 120);
        while entry != 0 && u32_at(entry + 12) != 0 {
            let (names, slots) = (u32_at(entry), u32_at(entry + 16));
            if names != 0 && text(u32_at(entry + 12)).eq_ignore_ascii_case(b"vcruntime140.dll") {
                for i in 0.. {
                    let name = base.add(names + i * 8).cast::<u64>().read_unaligned();
                    if name == 0 {
                        break;
                    }
                    if name >> 63 == 0 && matches!(text(name as usize + 2), b"memcpy" | b"memmove") {
                        found.push(base.add(slots + i * 8).cast());
                    }
                }
            }
            entry += 20;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_as_memmove_does() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        unsafe extern "C" fn plain(to: *mut u8, from: *const u8, n: usize) -> *mut u8 {
            unsafe { std::ptr::copy(from, to, n) };
            to
        }
        BEFORE.store(plain as *const () as usize, Ordering::Relaxed);
        let start: Vec<u8> = (0..300_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
        for n in [0, 1, 31, 8191, 8192, 8193, 8223, 8447, 12_345, 65_536, 100_001] {
            for (to, from) in [(0, 150_000), (7, 150_000), (150_016, 0), (150_001, 33), (100, 101), (0, 32), (5, 100), (16, 0), (64, 0), (9000, 0), (3, 3)] {
                let (mut a, mut b) = (start.clone(), start.clone());
                a.copy_within(from..from + n, to);
                unsafe { copy(b.as_mut_ptr().add(to), b.as_ptr().add(from), n) };
                assert!(a == b, "{n} bytes from {from} to {to}");
            }
        }
    }

    #[test]
    fn the_flag_is_found_by_its_question() {
        let mut code = vec![0x90u8; 64];
        code[8..26].copy_from_slice(&[0x49, 0x81, 0xf8, 0, 0, 0x18, 0, 0x77, 0x0d, 0xf6, 0x05, 20, 0, 0, 0, 2, 0x0f, 0x85]);
        assert_eq!(flag_in(&code), Some(8 + 16 + 20));
        assert_eq!(flag_in(&code[..20]), None);
    }
}
