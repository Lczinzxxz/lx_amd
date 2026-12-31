//! (Test, `PENGVIN_CARD_COUNTERS=<file>`) What a compute program's waves wait for, from the card's own counters, by program:
//! `VK_AMD_gpa_interface`, which AMD's Windows driver offers. One dispatch in a few gets a session of its own with one of
//! the sets of counters below; every few seconds the sums go to the file. Each measured call runs alone on the card.
//!
//! Event numbers: `soc21_enum.h` of the Linux kernel (RDNA 3), the same as in Mesa's `ac_perfcounter_gfx11.c`.

use std::collections::HashMap;
use std::ffi::c_void;
use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use super::backend::{self, VkCommandBuffer};
use super::marks::Kind;
use crate::vk::context::GPA_TYPES;

const SQ_WGP: u32 = 49;
const TCP: u32 = 10;
const GL1C: u32 = 35;
const GL2C: u32 = 38;
const GRBM: u32 = 17;

/// Name, block, event. A shader engine's first and second block stand for all; at most 8 of `SQ_WGP`, 4 of the others.
const SETS: [&[(&str, u32, u32)]; 4] = [
    &[
        ("card_cycles", GRBM, 2), ("wave_cycles", SQ_WGP, 0x18), ("wait_ifetch", SQ_WGP, 0x29), ("wait_cnt", SQ_WGP, 0x24),
        ("wait_inst", SQ_WGP, 0x1a), ("wait_any", SQ_WGP, 0x23), ("busy", SQ_WGP, 0x3), ("insts", SQ_WGP, 0x30), ("valu_cycles", SQ_WGP, 0x67),
        ("l2_req", GL2C, 0x3), ("l2_miss", GL2C, 0x2b), ("l2_ram_rd", GL2C, 0x67), ("l2_rd128", GL2C, 0x66),
    ],
    &[
        ("card_cycles", GRBM, 2), ("wave_cycles", SQ_WGP, 0x18), ("icache_req", SQ_WGP, 0x10d), ("icache_miss", SQ_WGP, 0x10f),
        ("icache_dup", SQ_WGP, 0x110), ("scalar_req", SQ_WGP, 0x125), ("scalar_miss", SQ_WGP, 0x127), ("scalar_dup", SQ_WGP, 0x128),
        ("wait_barrier", SQ_WGP, 0x2a),
        ("l1_req", GL1C, 0xe), ("l1_miss", GL1C, 0x12), ("l1_tlb_req", GL1C, 0x41), ("l1_tlb_miss", GL1C, 0x43),
    ],
    &[
        ("card_cycles", GRBM, 2), ("wave_cycles", SQ_WGP, 0x18), ("waves", SQ_WGP, 0x4), ("valu", SQ_WGP, 0x3e), ("salu", SQ_WGP, 0x3a),
        ("smem", SQ_WGP, 0x3b), ("vmem_load", SQ_WGP, 0x42), ("vmem_store", SQ_WGP, 0x43), ("vmem_cycles", SQ_WGP, 0x6a),
        ("l0_req", TCP, 0x9), ("l0_miss", TCP, 0x11), ("l0_l1_latency", TCP, 0x25), ("l0_latency", TCP, 0x27),
    ],
    &[
        ("card_cycles", GRBM, 2), ("wave_cycles", SQ_WGP, 0x18), ("wait_cnt", SQ_WGP, 0x24), ("wait_vm", SQ_WGP, 0x25),
        ("wait_scalar", SQ_WGP, 0x26), ("wait_alu", SQ_WGP, 0x2d), ("wait_other", SQ_WGP, 0x2f), ("scalar_full", SQ_WGP, 0x66),
        ("vmem_stall", SQ_WGP, 0x78),
        ("mem_rd", GL2C, 0x60), ("mem_rd_snoop", GL2C, 0x61), ("mem_rd_level", GL2C, 0x6d), ("mem_rd_dram", GL2C, 0x6e),
        ("l1_l2_latency", GL1C, 0x8), ("l1_miss", GL1C, 0x12),
    ],
];

const ROUND: Duration = Duration::from_secs(6);
/// Sessions of one round, and how many calls pass between two measured ones.
const MOST: usize = 768;
/// Rounds the file speaks of: the last ones.
const KEPT: usize = 9;
const APART: u64 = 7;

#[repr(C)]
#[derive(Clone, Copy)]
struct Counter {
    block: u32,
    instance: u32,
    event: u32,
}

#[repr(C)]
struct Begin {
    ty: u32,
    next: *const c_void,
    sample: u32,
    internal: u32,
    flush: u32,
    masked: u32,
    stages: u32,
    count: u32,
    counters: *const Counter,
    interval: u32,
    memory: u64,
    trace: u32,
    trace_quiet: u32,
    trace_memory: u64,
    before: u32,
    after: u32,
}

#[repr(C)]
struct Create {
    ty: u32,
    next: *const c_void,
    copy_of: u64,
}

#[repr(C)]
struct Clock {
    ty: u32,
    next: *const c_void,
    mode: u32,
    memory: f32,
    engine: f32,
}

type Device = usize;
struct Calls {
    create: unsafe extern "system" fn(Device, *const Create, *const c_void, *mut u64) -> i32,
    destroy: unsafe extern "system" fn(Device, u64, *const c_void),
    begin: unsafe extern "system" fn(VkCommandBuffer, u64) -> i32,
    end: unsafe extern "system" fn(VkCommandBuffer, u64) -> i32,
    sample: unsafe extern "system" fn(VkCommandBuffer, u64, *const Begin, *mut u32) -> i32,
    done: unsafe extern "system" fn(VkCommandBuffer, u64, u32),
    status: unsafe extern "system" fn(Device, u64) -> i32,
    results: unsafe extern "system" fn(Device, u64, u32, *mut usize, *mut c_void) -> i32,
}

struct Measured {
    session: u64,
    sample: u32,
    program: u32,
    set: usize,
    ended: bool,
}

struct Live {
    device: Device,
    calls: Calls,
    seen: AtomicU64,
    round: Mutex<Vec<Measured>>,
}

fn file() -> Option<&'static std::path::PathBuf> {
    static FILE: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    FILE.get_or_init(|| std::env::var_os("PENGVIN_CARD_COUNTERS").map(Into::into)).as_ref()
}

#[inline]
pub(crate) fn on() -> bool {
    file().is_some()
}

/// Two blocks of each kind: the figures are a sample of the card, not its sum. `GRBM` has one.
fn wanted(set: usize) -> Vec<Counter> {
    SETS[set]
        .iter()
        .flat_map(|&(_, block, event)| {
            let instances: &[u32] = if block == GRBM { &[0] } else { &[0, 3] };
            instances.iter().map(move |&instance| Counter { block, instance, event })
        })
        .collect()
}

fn live() -> Option<&'static Live> {
    static LIVE: OnceLock<Option<Live>> = OnceLock::new();
    static STARTED: std::sync::Once = std::sync::Once::new();
    let live = LIVE
        .get_or_init(|| {
            let vk = backend::get()?;
            if !vk.ctx.extensions.gpa {
                tracing::error!("card counters: the driver has no VK_AMD_gpa_interface");
                return None;
            }
            // SAFETY: names are NUL-terminated and the device was made with the extension, whose header gives these types.
            macro_rules! call {
                ($name:literal) => {
                    unsafe { std::mem::transmute((vk.ctx.inst.get_device_proc_addr)(vk.device, $name.as_ptr())?) }
                };
            }
            let calls = Calls {
                create: call!(c"vkCreateGpaSessionAMD"),
                destroy: call!(c"vkDestroyGpaSessionAMD"),
                begin: call!(c"vkCmdBeginGpaSessionAMD"),
                end: call!(c"vkCmdEndGpaSessionAMD"),
                sample: call!(c"vkCmdBeginGpaSampleAMD"),
                done: call!(c"vkCmdEndGpaSampleAMD"),
                status: call!(c"vkGetGpaSessionStatusAMD"),
                results: call!(c"vkGetGpaSessionResultsAMD"),
            };
            // Outside this mode all but a few counters stand still. It holds the card at one clock, and ends with the device.
            let clock: unsafe extern "system" fn(Device, *mut Clock) -> i32 = call!(c"vkSetGpaDeviceClockModeAMD");
            let mut mode = Clock { ty: GPA_TYPES + 4, next: std::ptr::null(), mode: 2, memory: 0.0, engine: 0.0 };
            // SAFETY: the driver's own call with its own structure.
            let set = unsafe { clock(vk.device, &mut mode) };
            tracing::info!(set, "card counters: on");
            Some(Live { device: vk.device, calls, seen: AtomicU64::new(0), round: Mutex::new(Vec::new()) })
        })
        .as_ref()?;
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new().name("card-counters".into()).spawn(move || run(live));
    });
    Some(live)
}

fn run(live: &'static Live) {
    let mut rounds: std::collections::VecDeque<HashMap<(u32, usize), (u64, Vec<f64>)>> = Default::default();
    let mut lost = 0u64;
    loop {
        std::thread::sleep(ROUND);
        // What is recorded but not yet run gets its time: a full round takes no new ones.
        let mut round = live.round.lock().unwrap_or_else(|e| e.into_inner());
        if round.len() < MOST {
            continue;
        }
        drop(round);
        std::thread::sleep(Duration::from_secs(2));
        round = live.round.lock().unwrap_or_else(|e| e.into_inner());
        let taken = std::mem::take(&mut *round);
        let mut sums: HashMap<(u32, usize), (u64, Vec<f64>)> = HashMap::new();
        for m in &taken {
            let counters = wanted(m.set);
            let mut values = vec![0u64; counters.len()];
            let mut bytes = size_of_val(values.as_slice());
            // SAFETY: the session is ours and its command buffer was submitted seconds ago; `values` holds `bytes`.
            let good = m.ended && unsafe {
                (live.calls.status)(live.device, m.session) == 0
                    && (live.calls.results)(live.device, m.session, m.sample, &mut bytes, values.as_mut_ptr().cast()) == 0
            };
            if !good {
                lost += 1;
                continue;
            }
            let sum = sums.entry((m.program, m.set)).or_insert_with(|| (0, vec![0.0; SETS[m.set].len()]));
            sum.0 += 1;
            let mut at = 0;
            for (k, &(_, block, _)) in SETS[m.set].iter().enumerate() {
                let n = if block == GRBM { 1 } else { 2 };
                sum.1[k] += values[at..at + n].iter().map(|&v| v as f64).sum::<f64>() / n as f64;
                at += n;
            }
        }
        for m in &taken {
            // SAFETY: as above; a session that never ended belongs to a list thrown away, and is left alone.
            if m.ended {
                unsafe { (live.calls.destroy)(live.device, m.session, std::ptr::null()) };
            }
        }
        drop(round);
        rounds.push_back(std::mem::take(&mut sums));
        if rounds.len() > KEPT {
            rounds.pop_front();
        }
        for (key, (n, values)) in rounds.iter().flatten() {
            let sum = sums.entry(*key).or_insert_with(|| (0, vec![0.0; values.len()]));
            sum.0 += n;
            sum.1.iter_mut().zip(values).for_each(|(a, b)| *a += b);
        }
        let mut out = format!("lost {lost} rounds {}\n", rounds.len());
        for ((program, set), (n, values)) in &sums {
            let _ = write!(out, "{program:08x} {set} {n}");
            for ((name, ..), value) in SETS[*set].iter().zip(values) {
                let _ = write!(out, " {name}={:.0}", value / *n as f64);
            }
            out.push('\n');
        }
        if let Some(path) = file() {
            let _ = std::fs::File::create(path).and_then(|mut f| f.write_all(out.as_bytes()));
        }
    }
}

/// Starts to measure a call, if it is one's turn; what [`end`] takes, 0 for none.
pub(crate) fn begin(cmd: VkCommandBuffer, programs: [u32; 4], kind: Kind) -> u64 {
    if !matches!(kind, Kind::Dispatch | Kind::IndirectDispatch) {
        return 0;
    }
    let Some(live) = live() else { return 0 };
    let turn = live.seen.fetch_add(1, Relaxed);
    if turn % APART != 0 {
        return 0;
    }
    let set = (turn / APART) as usize % SETS.len();
    let counters = wanted(set);
    let mut round = live.round.lock().unwrap_or_else(|e| e.into_inner());
    if round.len() >= MOST {
        return 0;
    }
    let make = Create { ty: GPA_TYPES + 3, next: std::ptr::null(), copy_of: 0 };
    let info = Begin {
        ty: GPA_TYPES + 2, next: std::ptr::null(), sample: 0, internal: 1, flush: 0, masked: 1, stages: 0x7f,
        count: counters.len() as u32, counters: counters.as_ptr(), interval: 0, memory: 0,
        trace: 0, trace_quiet: 0, trace_memory: 0, before: 1, after: 0x2000,
    };
    let (mut session, mut sample) = (0u64, 0u32);
    static TOLD: std::sync::Once = std::sync::Once::new();
    // SAFETY: the driver's own calls on a list being recorded by this thread, with arguments that outlive them.
    unsafe {
        let made = (live.calls.create)(live.device, &make, std::ptr::null(), &mut session);
        if made != 0 {
            TOLD.call_once(|| tracing::error!(made, "card counters: no session"));
            return 0;
        }
        let begun = (live.calls.begin)(cmd, session);
        let sampled = if begun == 0 { (live.calls.sample)(cmd, session, &info, &mut sample) } else { -1 };
        TOLD.call_once(|| tracing::info!(begun, sampled, set, "card counters: first session"));
        if begun != 0 {
            (live.calls.destroy)(live.device, session, std::ptr::null());
            return 0;
        }
        if sampled != 0 {
            static REFUSED: std::sync::Once = std::sync::Once::new();
            REFUSED.call_once(|| tracing::error!(sampled, set, "card counters: a set is refused"));
            (live.calls.end)(cmd, session);
            return 0;
        }
    }
    round.push(Measured { session, sample, program: programs[0], set, ended: false });
    session
}

pub(crate) fn end(cmd: VkCommandBuffer, id: u64) {
    let Some(live) = live() else { return };
    let mut round = live.round.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = round.iter_mut().rev().find(|m| m.session == id) {
        // SAFETY: the sample begun on this list by `begin`.
        unsafe {
            (live.calls.done)(cmd, m.session, m.sample);
            m.ended = (live.calls.end)(cmd, m.session) == 0;
        }
    }
}
