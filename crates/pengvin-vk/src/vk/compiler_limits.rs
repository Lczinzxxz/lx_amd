//! Two limits of LLVM's register coalescer, lowered inside AMD's Windows driver.
//!
//! The coalescer looks at a register with many definitions anew for each copy it might join. LLVM stops that after
//! `large-interval-freq-threshold` tries for registers of more than `large-interval-size-threshold` definitions, but its
//! defaults (256 tries, 100 definitions) let large shaders take minutes: one pixel shader 277.7 s, with these values
//! 1.9 s (driver 26.12.1). The code comes out a little larger (+0.1% on a compute program of 487,000 words).
//!
//! Both are ordinary variables in the driver's data, in our own process; no file is changed. They are found by LLVM's own
//! records of its options, by name, and touched only where the whole record looks as LLVM lays it out.

use std::sync::OnceLock;

const LIMITS: [(&str, u32); 2] = [("large-interval-size-threshold", 20), ("large-interval-freq-threshold", 10)];

/// An option's record, from its name on: the name's address and length, then the value, then the default with a mark that it is set.
const VALUE: usize = 0x68;
const DEFAULT: usize = 0x78;
const HAS_DEFAULT: usize = 0x7c;
const RECORD: usize = 0x80;

/// Lowers the limits in the loaded driver, once; whether both hold. Before the first compile, after the device is made.
pub fn lowered() -> bool {
    static DONE: OnceLock<bool> = OnceLock::new();
    *DONE.get_or_init(|| {
        if std::env::var_os("PENGVIN_NO_COMPILER_LIMITS").is_some() {
            return false;
        }
        // SAFETY: the driver stays loaded while the device lives, and its sections are mapped as its headers say.
        let Some((names, data)) = (unsafe { sections(c"amdvlk64.dll") }) else { return false };
        let places = LIMITS.map(|(name, _)| find(name, &names, &data));
        for ((name, value), place) in LIMITS.iter().zip(&places) {
            let Some(offset) = place else {
                tracing::warn!(name, "the driver's shader compiler has no such limit; large shaders may take minutes");
                return false;
            };
            // SAFETY: inside the driver's writable data, aligned; its compiler only reads it.
            let at = unsafe { &*((data.start + offset + VALUE) as *const std::sync::atomic::AtomicU32) };
            let was = at.load(std::sync::atomic::Ordering::Relaxed);
            at.store(was.min(*value), std::sync::atomic::Ordering::Relaxed);
            tracing::info!(name, was, now = was.min(*value), "a limit of the driver's shader compiler is lowered");
        }
        true
    })
}

struct Section {
    start: usize,
    bytes: Vec<u8>,
}

fn word(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?) as usize)
}

fn half(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Where in `data` the option's record begins; none unless exactly one looks right in every part.
fn find(name: &str, names: &Section, data: &Section) -> Option<usize> {
    let mut found = None;
    for at in (0..data.bytes.len().saturating_sub(RECORD)).step_by(8) {
        if word(&data.bytes, at + 8) != Some(name.len()) {
            continue;
        }
        let Some(text) = word(&data.bytes, at)?.checked_sub(names.start) else { continue };
        if names.bytes.get(text..text.saturating_add(name.len())) != Some(name.as_bytes()) {
            continue;
        }
        let value = half(&data.bytes, at + VALUE)?;
        if value != half(&data.bytes, at + DEFAULT)? || data.bytes[at + HAS_DEFAULT] != 1 || !(1..=100_000).contains(&value) {
            continue;
        }
        if found.replace(at).is_some() {
            return None;
        }
    }
    found
}

/// The loaded module's constants and writable data, copied.
#[cfg(windows)]
unsafe fn sections(module: &std::ffi::CStr) -> Option<(Section, Section)> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleA(name: *const std::ffi::c_char) -> *const u8;
    }
    let base = unsafe { GetModuleHandleA(module.as_ptr()) };
    if base.is_null() {
        return None;
    }
    let read = |at: usize, len: usize| unsafe { std::slice::from_raw_parts(base.add(at), len) };
    let short = |at: usize| u16::from_le_bytes([read(at, 2)[0], read(at, 2)[1]]) as usize;
    let long = |at: usize| u32::from_le_bytes(read(at, 4).try_into().unwrap()) as usize;
    let pe = long(0x3c);
    let table = pe + 24 + short(pe + 20);
    let section = |name: &[u8; 8]| {
        (0..short(pe + 6)).map(|k| table + 40 * k).find(|&at| read(at, 8) == name).map(|at| {
            let (len, start) = (long(at + 8), long(at + 12));
            Section { start: base as usize + start, bytes: read(start, len).to_vec() }
        })
    };
    Some((section(b".rdata\0\0")?, section(b".data\0\0\0")?))
}

#[cfg(not(windows))]
unsafe fn sections(_module: &std::ffi::CStr) -> Option<(Section, Section)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(name_at: usize, len: usize, value: u32, default: u32) -> Vec<u8> {
        let mut r = vec![0u8; RECORD + 8];
        r[..8].copy_from_slice(&(name_at as u64).to_le_bytes());
        r[8..16].copy_from_slice(&(len as u64).to_le_bytes());
        r[VALUE..VALUE + 4].copy_from_slice(&value.to_le_bytes());
        r[DEFAULT..DEFAULT + 4].copy_from_slice(&default.to_le_bytes());
        r[HAS_DEFAULT] = 1;
        r
    }

    #[test]
    fn an_option_is_found_by_its_name_and_only_as_llvm_lays_it_out() {
        let name = LIMITS[0].0;
        let names = Section { start: 0x1000, bytes: [b"xx".as_slice(), name.as_bytes(), b"\0"].concat() };
        let data = |bytes: Vec<u8>| Section { start: 0x9000, bytes };
        let good = record(0x1002, name.len(), 100, 100);
        assert_eq!(find(name, &names, &data([vec![0; 16], good.clone()].concat())), Some(16));
        assert_eq!(find(name, &names, &data(record(0x1002, name.len(), 100, 7))), None, "not the default");
        assert_eq!(find(name, &names, &data(record(0x1003, name.len(), 100, 100))), None, "another name");
        assert_eq!(find(name, &names, &data([good.clone(), good].concat())), None, "two of them");
    }
}
