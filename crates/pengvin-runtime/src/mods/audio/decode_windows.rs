//! A mod's sound file on Windows: libsndfile when its DLL lies beside `pengvin.exe` (the official
//! Windows build's `sndfile.dll`), else WAV files by the reader here. Without the DLL other formats
//! do not play, which is said once.

use std::ffi::{CStr, c_char, c_void};

use libloading::Library;

use super::{Info, valid};

type Open = unsafe extern "C" fn(*const c_char, i32, *mut Info) -> *mut c_void;
type OpenWide = unsafe extern "C" fn(*const u16, i32, *mut Info) -> *mut c_void;
type Read = unsafe extern "C" fn(*mut c_void, *mut f32, i64) -> i64;
type Close = unsafe extern "C" fn(*mut c_void) -> i32;

const SFM_READ: i32 = 0x10;

/// Looked for only beside the program: a name alone would be searched for in the current folder
/// and on `PATH`.
fn library() -> Option<&'static Library> {
    static LIB: std::sync::OnceLock<Option<Library>> = std::sync::OnceLock::new();
    LIB.get_or_init(|| {
        let folder = std::env::current_exe().ok()?.parent()?.to_owned();
        let found = ["sndfile.dll", "libsndfile-1.dll"].iter().find_map(|name| {
            // SAFETY: libsndfile's initialisers, from the program's own folder.
            unsafe { Library::new(folder.join(name)) }.ok()
        });
        if found.is_none() {
            tracing::info!("mods: no sndfile.dll beside the program; only WAV sound files play");
        }
        found
    })
    .as_ref()
}

pub(super) fn decode(path: &CStr) -> Option<(u32, u16, Vec<f32>)> {
    let path = path.to_str().ok()?;
    match library() {
        Some(lib) => sndfile(lib, path),
        None => wav(&read_bounded(path)?),
    }
}

fn sndfile(lib: &Library, path: &str) -> Option<(u32, u16, Vec<f32>)> {
    // SAFETY: libsndfile's ABI (`sf_count_t` is 64-bit). No file pointer escapes this function.
    let read = unsafe { lib.get::<Read>(b"sf_readf_float\0") }.ok()?;
    let close = unsafe { lib.get::<Close>(b"sf_close\0") }.ok()?;
    let mut info = Info::default();
    // The wide open takes any path; a build without it takes the ANSI code page.
    // SAFETY: as above; both names are NUL-terminated.
    let ptr = if let Ok(open) = unsafe { lib.get::<OpenWide>(b"sf_wchar_open\0") } {
        let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        unsafe { open(wide.as_ptr(), SFM_READ, &mut info) }
    } else {
        let open = unsafe { lib.get::<Open>(b"sf_open\0") }.ok()?;
        let narrow = std::ffi::CString::new(path).ok()?;
        unsafe { open(narrow.as_ptr(), SFM_READ, &mut info) }
    };
    if ptr.is_null() {
        return None;
    }
    struct File(*mut c_void, Close);
    impl Drop for File {
        fn drop(&mut self) {
            // SAFETY: unique handle closed before the library goes away.
            unsafe { (self.1)(self.0) };
        }
    }
    let file = File(ptr, *close);
    let channels = u16::try_from(info.channels).ok()?;
    let rate = u32::try_from(info.rate).ok()?;
    let len = usize::try_from(info.frames).ok()?.checked_mul(usize::from(channels))?;
    if !valid(rate, channels, len) {
        return None;
    }
    let mut samples = vec![0.0; len];
    // SAFETY: len holds exactly the requested frames in the file's channel layout.
    (unsafe { read(file.0, samples.as_mut_ptr(), info.frames) } == info.frames)
        .then_some((rate, channels, samples))
}

fn read_bounded(path: &str) -> Option<Vec<u8>> {
    const MOST_BYTES: u64 = 256 << 20;
    let info = std::fs::metadata(path).ok()?;
    (info.is_file() && info.len() <= MOST_BYTES).then(|| std::fs::read(path).ok())?
}

/// PCM of 8, 16, 24 or 32 bits and 32-bit float, plain or `WAVE_FORMAT_EXTENSIBLE`.
fn wav(data: &[u8]) -> Option<(u32, u16, Vec<f32>)> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    if data.get(..4)? != b"RIFF" || data.get(8..12)? != b"WAVE" {
        return None;
    }
    let mut at = 12;
    let mut format = None;
    while let Some(id) = data.get(at..at + 4) {
        let len = u32_at(at + 4)? as usize;
        let body = at + 8;
        if id == b"fmt " && len >= 16 {
            let mut tag = u16_at(body)?;
            if tag == 0xFFFE && len >= 40 {
                tag = u16_at(body + 24)?;
            }
            format = Some((tag, u16_at(body + 2)?, u32_at(body + 4)?, u16_at(body + 14)?));
        } else if id == b"data" {
            let (tag, channels, rate, bits) = format?;
            let pcm = data.get(body..body.checked_add(len)?.min(data.len()))?;
            let width = usize::from(bits / 8);
            if !matches!((tag, bits), (1, 8 | 16 | 24 | 32) | (3, 32)) || channels == 0 {
                return None;
            }
            let whole = pcm.len() / (width * usize::from(channels)) * usize::from(channels);
            if !valid(rate, channels, whole) {
                return None;
            }
            let samples = pcm
                .chunks_exact(width)
                .take(whole)
                .map(|s| match (tag, width) {
                    (1, 1) => (f32::from(s[0]) - 128.0) / 128.0,
                    (1, 2) => f32::from(i16::from_le_bytes([s[0], s[1]])) / 32_768.0,
                    (1, 3) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0,
                    (1, _) => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2_147_483_648.0,
                    _ => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
                })
                .collect();
            return Some((rate, channels, samples));
        }
        // Chunks start on even bytes.
        at = body.checked_add(len + (len & 1))?;
    }
    None
}
