//! Random bytes from the system.

use std::io::Result;

/// Fills `bytes` with the system's random bytes.
#[cfg(unix)]
pub fn fill(bytes: &mut [u8]) -> Result<()> {
    use std::io::Read as _;
    std::fs::File::open("/dev/urandom")?.read_exact(bytes)
}

/// Fills `bytes` with the system's random bytes.
#[cfg(windows)]
pub fn fill(bytes: &mut [u8]) -> Result<()> {
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(algorithm: *mut std::ffi::c_void, buffer: *mut u8, bytes: u32, flags: u32) -> i32;
    }
    const USE_SYSTEM_PREFERRED_RNG: u32 = 2;
    let len = u32::try_from(bytes.len()).map_err(std::io::Error::other)?;
    // SAFETY: the pointer and length describe `bytes`.
    let status = unsafe { BCryptGenRandom(std::ptr::null_mut(), bytes.as_mut_ptr(), len, USE_SYSTEM_PREFERRED_RNG) };
    if status < 0 {
        return Err(std::io::Error::other(format!("BCryptGenRandom: {status:#x}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn two_fills_differ() {
        let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
        super::fill(&mut a).unwrap();
        super::fill(&mut b).unwrap();
        assert!(a != b && a != [0; 32]);
    }
}
