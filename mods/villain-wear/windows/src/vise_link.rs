//! Windows backend of the script-thread host (`crate::script_host`); replaces external VISE / `villain-wear.asi`.
//!
//! Hooks the script interpreter's entry (`base + 0x3de_2550`, VISE 0.3.2's `script_tick` site) and ticks the
//! features there once per title frame, inside a script that has a ped task: its caller (`script_call`,
//! `+0x3de_1f10`) has already made that script the current one (`[TLS + 0x1478]`, `+0xf38`) and pushed a live
//! code frame, so `preview_copy` finds the running program and can ask for peds through it. Ticking from
//! `script_call` with no script running (the first port) left no program, and the preview copy never came
//! (owner 12-12 run 9205). `invoke(hash, args)` calls the verified 1.0.2.1 native handlers from
//! `profiles/natives.1.0.2.1.json` directly.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::*};

use crate::hook::{self, Regs};

#[path = "vise_link_logic.rs"]
mod logic;
use logic::{classify_head, plan, vise_from_state, FaultCount, Head, Plan, Vise, Why, FAULT_LIMIT};

pub(crate) use crate::script_host::{attached, configure_skip, current_thread, cutscene_playing, save_loading, MAX_ARGS, MAX_RETURNS};

const SCRIPT_INTERPRET: usize = 0x3de_2550;
const SCRIPT_INTERPRET_HEAD: [u8; 19] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0xD8, 0x04, 0x00, 0x00,
];
const FRAME_NUMBER: usize = 0xa94_37ac;
const TLS_SCRIPT_THREAD: usize = 0x1478;

static NATIVES: OnceLock<NativeMap> = OnceLock::new();

#[repr(C)]
struct NativeCallCtx {
    args: *mut u64,
    ret: *mut u64,
    argc: i32,
    /// VISE writes 0 here (Gta6NativeCallCtx::reserved).
    reserved: i32,
}

struct NativeMap {
    by_hash: Vec<(u64, u32)>,
    by_name: Vec<(Box<str>, u64)>,
}

fn parse_natives_json(text: &str) -> NativeMap {
    let mut by_hash: Vec<(u64, u32)> = Vec::with_capacity(6900);
    let mut by_name: Vec<(Box<str>, u64)> = Vec::with_capacity(6900);
    let mut cur_hash: Option<u64> = None;
    let mut cur_name: Option<Box<str>> = None;
    let mut cur_rva: Option<u32> = None;

    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('{') {
            cur_hash = None;
            cur_name = None;
            cur_rva = None;
        } else if let Some(rest) = line.strip_prefix("\"hash\"") {
            if let Some(hex) = rest.split('"').nth(1).and_then(|s| s.strip_prefix("0x")) {
                cur_hash = u64::from_str_radix(hex, 16).ok();
            }
        } else if let Some(rest) = line.strip_prefix("\"name\"") {
            if let Some(name) = rest.split('"').nth(1) {
                cur_name = Some(name.into());
            }
        } else if let Some(rest) = line.strip_prefix("\"rva\"") {
            if let Some(hex) = rest.split('"').nth(1).and_then(|s| s.strip_prefix("0x")) {
                cur_rva = u32::from_str_radix(hex, 16).ok();
            }
        } else if line.starts_with('}') {
            if let (Some(h), Some(rva)) = (cur_hash.take(), cur_rva.take()) {
                by_hash.push((h, rva));
                if let Some(name) = cur_name.take() {
                    by_name.push((name, h));
                }
            }
        }
    }
    by_hash.sort_unstable_by_key(|&(h, _)| h);
    by_hash.dedup_by_key(|(h, _)| *h);
    by_name.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    by_name.dedup_by(|a, b| a.0 == b.0);
    NativeMap { by_hash, by_name }
}

fn parse_natives_bin_zlib(compressed: &[u8]) -> NativeMap {
    const RAW_MAX: usize = 4 << 20;
    let Some(raw) = cac_body_pure::iris_bc7::zlib_inflate_up_to(compressed, RAW_MAX) else {
        return NativeMap { by_hash: Vec::new(), by_name: Vec::new() };
    };
    if raw.len() < 4 {
        return NativeMap { by_hash: Vec::new(), by_name: Vec::new() };
    }
    let cnt = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
    let header_end = 4usize.saturating_add(cnt.saturating_mul(12));
    if header_end > raw.len() {
        return NativeMap { by_hash: Vec::new(), by_name: Vec::new() };
    }
    let mut by_hash = Vec::with_capacity(cnt);
    let mut by_name = Vec::with_capacity(cnt);
    let rva_base = 4 + cnt * 8;
    for i in 0..cnt {
        let hp = 4 + i * 8;
        let rp = rva_base + i * 4;
        let h = u64::from_le_bytes(raw[hp..hp + 8].try_into().unwrap());
        let rva = u32::from_le_bytes(raw[rp..rp + 4].try_into().unwrap());
        by_hash.push((h, rva));
    }
    let mut pos = header_end;
    for &(h, _) in &by_hash {
        if pos + 2 > raw.len() {
            break;
        }
        let nl = u16::from_le_bytes([raw[pos], raw[pos + 1]]) as usize;
        pos += 2;
        if pos + nl > raw.len() {
            break;
        }
        if nl > 0 {
            if let Ok(name) = std::str::from_utf8(&raw[pos..pos + nl]) {
                by_name.push((Box::<str>::from(name), h));
            }
        }
        pos += nl;
    }
    by_name.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    NativeMap { by_hash, by_name }
}

static TLS_SLOT: AtomicUsize = AtomicUsize::new(usize::MAX);

fn resolve_tls_slot_from_image(base: usize) -> Option<usize> {
    if base == 0 {
        return None;
    }
    let site = base + crate::probe_logic::TID_READ_RVA;
    let mut b = [0u8; 9];
    if !crate::mem::bytes(site, &mut b) {
        return None;
    }
    if b == crate::probe_logic::TLS_LOAD_RAX {
        return Some(0);
    }
    if b[0] == 0xe8 && b[5..9] == crate::probe_logic::NOP4 {
        let rel = i32::from_le_bytes([b[1], b[2], b[3], b[4]]);
        let thunk = (site + 5).wrapping_add_signed(rel as isize);
        let mut t = [0u8; 17];
        if crate::mem::bytes(thunk, &mut t) {
            if let Some(disp) = crate::probe_logic::host_tls_thunk_disp(&t) {
                return Some((disp / 8) as usize);
            }
        }
    }
    None
}

fn tls_array() -> usize {
    let arr: usize;
    // SAFETY: reads this thread's own TEB field 0x58 (the TLS array pointer).
    unsafe { core::arch::asm!("mov {}, gs:[0x58]", out(reg) arr, options(nostack, readonly, preserves_flags)) };
    arr
}

pub(crate) fn title_tls_block() -> Option<usize> {
    let arr = tls_array();
    if arr < 0x1_0000 {
        return None;
    }
    let mut slot = TLS_SLOT.load(Acquire);
    if slot == usize::MAX {
        if let Some(found) = resolve_tls_slot_from_image(crate::script_host::base()) {
            if TLS_SLOT.compare_exchange(usize::MAX, found, AcqRel, Acquire).is_ok() {
                crate::log(&format!("vise_link: title TLS slot {found} (from host thunk)"));
            }
            slot = found;
        } else {
            return None;
        }
    }
    crate::mem::u64(arr + slot * 8).map(|v| v as usize).filter(|&b| b >= 0x1_0000)
}

fn title_tls_block_for_thread(thread: usize) -> Option<usize> {
    if let Some(b) = title_tls_block() {
        return Some(b);
    }
    let arr = tls_array();
    if arr < 0x1_0000 || thread < 0x1_0000 {
        return None;
    }
    for slot in 0..128usize {
        let Some(b) = crate::mem::u64(arr + slot * 8).map(|v| v as usize).filter(|&v| v >= 0x1_0000) else {
            continue;
        };
        if crate::mem::u64(b + TLS_SCRIPT_THREAD) == Some(thread as u64) {
            if TLS_SLOT.compare_exchange(usize::MAX, slot, AcqRel, Acquire).is_ok() {
                crate::log(&format!("vise_link: title TLS slot {slot} (from script thread scan)"));
            }
            return Some(b);
        }
    }
    None
}

unsafe extern "win64" fn on_interpret(regs: *mut Regs) {
    let thread = unsafe { (*regs).rcx as usize };
    let base = crate::script_host::base();
    let frame = if base == 0 { 0 } else { unsafe { ((base + FRAME_NUMBER) as *const u32).read_volatile() } };
    // The interpreter hook sees every script entry; the result (more threads wanted) is not needed here.
    let _ = crate::script_host::step(thread, frame, title_tls_block_for_thread);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vw_vise_attach(_host: *const std::ffi::c_void) -> i32 {
    0
}

/// VISE as it stands now: its core's own status (`vise_core_get_status`, core_runtime.h) when vise_core.dll is loaded,
/// else Starting when VISE's proxy is loaded (an xinput1_4.dll outside System32 with vise_core.dll beside it: the
/// proxy loads the core from its own folder on a thread of its own), else Absent. `active_since` keeps when ACTIVE was
/// first seen.
fn vise_now(started: std::time::Instant, active_since: &mut Option<u64>) -> Vise {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    #[repr(C)]
    struct Status {
        size: u32,
        state: i32,
        loaded_plugins: u32,
        failed_plugins: u32,
        matched_image_base: u64,
    }
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    // SAFETY: lookups of already loaded modules by name; the buffers are ours; vise_core_get_status takes a struct whose
    // size field says 24 bytes (VISE_CORE_STATUS_INFO_V1_SIZE) and writes at most that much.
    unsafe {
        let core = GetModuleHandleW(wide("vise_core.dll").as_ptr());
        if !core.is_null() {
            let Some(get) = GetProcAddress(core, c"vise_core_get_status".as_ptr().cast()) else { return Vise::Starting };
            let get: unsafe extern "C" fn(*mut Status) -> i32 = std::mem::transmute(get);
            let mut st = Status { size: 24, state: 0, loaded_plugins: 0, failed_plugins: 0, matched_image_base: 0 };
            if get(&mut st) != 1 {
                return Vise::Starting;
            }
            let now = started.elapsed().as_millis() as u64;
            if st.state != 2 {
                *active_since = None;
            } else if active_since.is_none() {
                *active_since = Some(now);
            }
            return vise_from_state(st.state, active_since.map_or(0, |t| now.saturating_sub(t)));
        }
        let mut sys = [0u16; 260];
        let m = (GetSystemDirectoryW(sys.as_mut_ptr(), sys.len() as u32) as usize).min(sys.len());
        let sys = String::from_utf16_lossy(&sys[..m]).to_ascii_lowercase();
        let mut path = [0u16; 520];
        for proxy in ["xinput1_4.dll", "dinput8.dll", "version.dll", "dxgi.dll", "wininet.dll", "bink2w64.dll"] {
            let h = GetModuleHandleW(wide(proxy).as_ptr());
            if h.is_null() {
                continue;
            }
            let n = (GetModuleFileNameW(h, path.as_mut_ptr(), path.len() as u32) as usize).min(path.len());
            if n == 0 {
                continue;
            }
            let p = std::path::PathBuf::from(String::from_utf16_lossy(&path[..n]));
            let own = m != 0 && p.to_string_lossy().to_ascii_lowercase().starts_with(&sys);
            if !own && p.with_file_name("vise_core.dll").is_file() {
                return Vise::Starting;
            }
        }
        // ViceHook / ScriptHookV style loaders may hook SCRIPT_INTERPRET shortly after image map: give them
        // `ACTIVE_GRACE_MS` to place their detour before we hook the entry ourselves.
        for loader in ["ViceHook.dll", "ScriptHookV.dll"] {
            if !GetModuleHandleW(wide(loader).as_ptr()).is_null() {
                let now = started.elapsed().as_millis() as u64;
                let first = *active_since.get_or_insert(now);
                return Vise::Active(now.saturating_sub(first));
            }
        }
        Vise::Absent
    }
}

fn read_head(at: usize) -> Head {
    let mut found = [0u8; 19];
    if crate::mem::bytes(at, &mut found) { classify_head(&found, &SCRIPT_INTERPRET_HEAD) } else { Head::Other }
}

pub fn install_native_host(game: usize) {
    let (map, source) = match crate::read_beside("profiles/natives.1.0.2.1.json", 4 * 1024 * 1024)
        .and_then(|r| r.ok())
        .map(|text| parse_natives_json(&text))
    {
        Some(map) => (map, "profiles/natives.1.0.2.1.json"),
        None => (parse_natives_bin_zlib(include_bytes!("../../data/natives.1.0.2.1.bin.zlib")), "embedded 1.0.2.1 native table"),
    };
    let count = map.by_hash.len();
    let _ = NATIVES.set(map);
    crate::script_host::set_base(game);

    // VISE hooks this entry only while its 19 original bytes are there (inline_hook.cpp), and this DLL loads first:
    // hooking at once would push VISE's plugins onto its own worker thread. Wait for VISE's hook and chain in front
    // of it; hook the entry alone only when VISE is absent or never placed one (vise_link_logic).
    let entry = game + SCRIPT_INTERPRET;
    let started = std::time::Instant::now();
    let mut active_since = None;
    let mut vise: Vise;
    let why = loop {
        vise = vise_now(started, &mut active_since);
        let waited = started.elapsed().as_millis() as u64;
        match plan(vise, read_head(entry), waited) {
            Plan::Hook(why) => break why,
            Plan::Refuse => {
                crate::log(&format!("vise_link: script host not attached: unknown code at the interpreter entry {entry:#x} after {waited} ms (VISE {vise:?})"));
                return;
            }
            Plan::Wait => {
                if crate::stopping() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    };
    let case = match why {
        Why::DetourPresent => "VISE's (or another tool's) detour was already in place: chaining in front of it",
        Why::ViseAbsent => "no VISE: hooking the entry alone",
        Why::ViseNoHook => "VISE is loaded but placed no script hook: hooking the entry alone",
    };
    crate::log(&format!("vise_link: interpreter entry after {} ms: {case} (VISE {vise:?})", started.elapsed().as_millis()));

    match hook::hook_entry_chainable(entry, &SCRIPT_INTERPRET_HEAD, on_interpret, "vw_script_interpret") {
        Ok((patch, chained)) => match hook::write_live(&[patch]) {
            Ok(_) => {
                crate::script_host::set_attached(true);
                crate::log(&format!(
                    "vise_link: native script host active{} ({count} natives from {source})",
                    if chained { " (chained onto existing detour, e.g. VISE)" } else { "" }
                ));
                crate::preview_copy::note(
                    "vise_attached",
                    &format!("{} natives={count}", if chained { "native_chained" } else { "native" }),
                );
            }
            Err(e) => {
                crate::log(&format!("vise_link: script_call write failed: {e}"));
            }
        },
        Err(e) => {
            crate::log(&format!("vise_link: script_call hook failed: {e}"));
        }
    }
}

/// Faults of native handlers this session (VISE logs each; after `FAULT_LIMIT` no native is called any more, as
/// native_engine's FAULT does for the engine calls).
static FAULTS: std::sync::Mutex<FaultCount> = std::sync::Mutex::new(FaultCount::new());

fn note_fault(hash: u64, f: crate::guard::Fault) {
    let Ok(mut c) = FAULTS.lock() else { return };
    let v = c.record(hash);
    if v.log_it {
        crate::log(&format!(
            "vise_link: native {hash:#018x} faulted (code {:#010x} at {:#x}, data {:#x}); {} of {} faults before natives stop",
            f.code, f.address, f.data, c.count(), FAULT_LIMIT
        ));
    }
    if v.latched_now {
        crate::log("vise_link: too many native faults: no more natives are called this session");
    }
}

fn faults_latched() -> bool {
    FAULTS.lock().map_or(true, |c| c.latched())
}

pub fn invoke(hash: u64, args: &[u64]) -> Option<[u64; MAX_RETURNS]> {
    if !attached() || args.len() > MAX_ARGS || faults_latched() {
        return None;
    }
    // A native run from any other thread races the title's script thread for the locks and state it touches,
    // which can leave them broken for every other mod's natives too. PengVIn refuses such calls the same way.
    if !crate::script_host::on_script_turn() {
        off_turn_refused(hash);
        return None;
    }
    let base = crate::script_host::base();
    let map = NATIVES.get()?;
    let idx = map.by_hash.binary_search_by_key(&hash, |&(h, _)| h).ok()?;
    let rva = map.by_hash[idx].1 as usize;
    if base == 0 || rva == 0 {
        return None;
    }
    // 32-byte alignment as VISE (core_dll.cpp live_gta6_native_trampoline): handlers use vmovaps ymm, and some write
    // up to 80 bytes into the result, so the result buffer is 16 qwords; only the first MAX_RETURNS are handed on.
    const RESULT_QWORDS: usize = 16;
    const _: () = assert!(RESULT_QWORDS >= MAX_RETURNS);
    #[repr(C, align(32))]
    struct ArgBuf([u64; MAX_ARGS]);
    #[repr(C, align(32))]
    struct RetBuf([u64; RESULT_QWORDS]);

    let mut arg_buf = ArgBuf([0; MAX_ARGS]);
    arg_buf.0[..args.len()].copy_from_slice(args);
    let mut ret_buf = RetBuf([0; RESULT_QWORDS]);
    let mut ctx = NativeCallCtx {
        args: arg_buf.0.as_mut_ptr(),
        ret: ret_buf.0.as_mut_ptr(),
        argc: args.len() as i32,
        reserved: 0,
    };
    let handler: unsafe extern "win64" fn(*mut NativeCallCtx) = unsafe { std::mem::transmute(base + rva) };
    if let Err(f) = crate::guard::guarded(|| unsafe { handler(&mut ctx) }) {
        note_fault(hash, f);
        return None;
    }
    let mut out = [0u64; MAX_RETURNS];
    out.copy_from_slice(&ret_buf.0[..MAX_RETURNS]);
    Some(out)
}

pub fn resolve(name: &str) -> Option<u64> {
    let by_name = &NATIVES.get()?.by_name;
    let idx = by_name.binary_search_by(|(n, _)| n.as_ref().cmp(name)).ok()?;
    Some(by_name[idx].1)
}

/// Logs the first few natives refused for running outside the features' script turn, so the caller can be found.
fn off_turn_refused(hash: u64) {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static LOGGED: AtomicU32 = AtomicU32::new(0);
    if LOGGED.fetch_add(1, Relaxed) < 8 {
        crate::log(&format!(
            "vise_link: native {hash:#018x} refused: called outside the script turn (thread {})",
            unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
        ));
    }
}
