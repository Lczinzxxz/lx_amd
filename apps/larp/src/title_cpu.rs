//! Two changes to the title's own processor code, build 1.0.2.1 only, each **off unless its
//! variable is `1`** (ported from Clancy 2.0, `aec1dc4c`). Every place is compared byte for byte
//! with what was read in that executable and left as it is, with a line in the log, when anything
//! differs.
//!
//! - [`cas`] (`LARP_TITLE_CAS_ADD`): 44 loops of `lock cmpxchg` that move a count of the graphics
//!   context are one `lock xadd` each.
//! - [`ring`] (`LARP_TITLE_JOB_RING`): the job ring's next place is found without a 32-bit
//!   division.

mod cas;
mod ring;
#[cfg(test)]
mod run;

/// Whether the bytes at `rva` of the image at `base` are `expected`.
///
/// # Safety
/// The image of build 1.0.2.1 is mapped at `base`.
unsafe fn holds(base: usize, rva: usize, expected: &[u8]) -> bool {
    // SAFETY: inside the mapped image, by contract (the offsets are its own).
    unsafe { std::slice::from_raw_parts((base + rva) as *const u8, expected.len()) == expected }
}

fn asked(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| matches!(v.trim(), "1" | "on" | "true"))
}

/// Places what the variables ask for in the image at `base`, if it is build 1.0.2.1. Call before
/// the title runs, after the other hooks.
pub(crate) fn install(blake3_hex: &str, base: usize) {
    let cas = asked(cas::SWITCH);
    let ring = asked(ring::SWITCH);
    if !(cas || ring) {
        return;
    }
    if blake3_hex != crate::hooks::RETAIL_BUILD {
        tracing::info!("title cpu: none for this build ({}, {})", cas::SWITCH, ring::SWITCH);
        return;
    }
    if cas {
        // SAFETY: the retail image (its hash), mapped at `base`; no title code runs yet.
        match unsafe { cas::install(base) } {
            Ok(n) => tracing::info!("title cpu: {n} loops of the graphics context's count are one locked add each ({})", cas::SWITCH),
            Err(e) => tracing::warn!("title cpu: the context's count left as it is: {e} ({})", cas::SWITCH),
        }
    }
    if ring {
        // SAFETY: as above.
        match unsafe { ring::install(base) } {
            Ok(()) => tracing::info!("title cpu: the job ring's next place is found without a division ({})", ring::SWITCH),
            Err(e) => tracing::warn!("title cpu: the job ring left as it is: {e} ({})", ring::SWITCH),
        }
    }
}
