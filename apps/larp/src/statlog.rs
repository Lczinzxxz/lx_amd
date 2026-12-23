//! A recorder of the title's stat natives, to find the ids of the values the F5 menu
//! does not know yet (the gym's strength, cardio and focus; the criminal profile).
//! Off unless `registrar-academia.txt` lies beside the engine. It only writes down
//! what the title reads and writes: `academia-stats.tsv`, beside that file.

use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// The script handlers of this build (nativedb, build 1794606036), each starting
/// `push rsi; push rdi; sub rsp, 0x28`.
const HANDLERS: [(&str, usize, bool); 6] = [
    ("GET_INT", 0x446_3DE0, false),
    ("GET_BOOL", 0x446_3CC0, false),
    ("GET_FLOAT", 0x446_3D80, false),
    ("SET_INT", 0x446_40B0, true),
    ("SET_BOOL", 0x446_3FA0, true),
    ("SET_FLOAT", 0x446_4000, true),
];
const ENTRY: &[u8] = &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28];
/// The most lines a run writes.
const MOST: usize = 20_000;

static ORIGINALS: [AtomicUsize; 6] = [const { AtomicUsize::new(0) }; 6];

struct Log {
    file: std::fs::File,
    /// The value last written for (handler, stat).
    last: HashMap<(usize, u64), u64>,
    lines: usize,
    start: Instant,
}

static LOG: OnceLock<Mutex<Log>> = OnceLock::new();

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn ReadProcessMemory(process: isize, base: usize, buffer: *mut u64, size: usize, read: *mut usize) -> i32;
}

/// The eight bytes at `at`, or `None` where it is no readable memory.
fn peek(at: u64) -> Option<u64> {
    if at < 0x10000 {
        return None;
    }
    let mut value = 0u64;
    let mut read = 0usize;
    // SAFETY: the call checks the address; the buffer is eight bytes of ours.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as usize, &mut value, 8, &mut read) };
    (ok != 0 && read == 8).then_some(value)
}

fn record(kind: usize, stat: u64, value: u64) {
    let Some(log) = LOG.get() else { return };
    let mut log = log.lock().unwrap_or_else(|e| e.into_inner());
    if log.lines >= MOST || log.last.insert((kind, stat), value) == Some(value) {
        return;
    }
    log.lines += 1;
    let at = log.start.elapsed().as_secs_f32();
    // (the id is an address in some calls: what lies there as well)
    let behind = peek(stat).map_or_else(String::new, |v| format!("{v:#x}"));
    let _ = writeln!(log.file, "{at:.1}\t{}\t{stat:#x}\t{behind}\t{value:#x}", HANDLERS[kind].0);
}

/// The handler `K` of [`HANDLERS`]: the title's own, then what it was asked and answered.
unsafe extern "system" fn hook<const K: usize>(context: *const u64) {
    // SAFETY: the relocated original, published before the detour.
    let original: unsafe extern "system" fn(*const u64) =
        unsafe { std::mem::transmute(ORIGINALS[K].load(Ordering::Acquire)) };
    // SAFETY: the title's own argument.
    unsafe { original(context) };
    let Some(args) = peek(context as u64) else { return };
    let (Some(stat), Some(second)) = (peek(args), peek(args + 8)) else { return };
    let value = if HANDLERS[K].2 {
        second & 0xFFFF_FFFF
    } else {
        peek(second).map_or(0, |v| v & 0xFFFF_FFFF)
    };
    record(K, stat, value);
}

pub fn install(base: usize, image_size: usize) {
    let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|d| d.to_path_buf())) else { return };
    if !dir.join("registrar-academia.txt").exists() {
        return;
    }
    let file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("academia-stats.tsv"));
    let Ok(mut file) = file else {
        tracing::warn!("stat recorder: its file could not be opened");
        return;
    };
    let _ = writeln!(file, "# seconds\tcall\tstat\tbehind\tvalue");
    if LOG.set(Mutex::new(Log { file, last: HashMap::new(), lines: 0, start: Instant::now() })).is_err() {
        return;
    }
    let hooks: [usize; 6] = [
        hook::<0> as *const () as usize,
        hook::<1> as *const () as usize,
        hook::<2> as *const () as usize,
        hook::<3> as *const () as usize,
        hook::<4> as *const () as usize,
        hook::<5> as *const () as usize,
    ];
    let mut placed = 0;
    for (i, &(name, rva, _)) in HANDLERS.iter().enumerate() {
        if rva + ENTRY.len() > image_size {
            continue;
        }
        let target = base + rva;
        // SAFETY: inside the mapped image; the prologue is checked by `detour`; no title thread runs yet.
        match unsafe { larp_loader::detour(target, ENTRY, &[], hooks[i], &ORIGINALS[i]) } {
            Ok(()) => placed += 1,
            Err(e) => tracing::warn!(error = %e, name, "stat recorder: not placed"),
        }
    }
    tracing::info!(placed, "stat recorder on (academia-stats.tsv)");
}
