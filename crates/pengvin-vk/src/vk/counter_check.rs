//! (Test, `win-check --memory-speed` with `PENGVIN_CARD_COUNTERS` set) What `VK_AMD_gpa_interface` offers, and which counters
//! count: one known program (`memory_speed.comp`) run under each.
use std::ffi::c_void;

use super::context::{GPA_TYPES, VkContext};

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
struct Block { block: u32, flags: u32, instances: u32, most_event: u32, only: u32, shared: u32, streaming: u32 }
#[repr(C)]
struct Properties { ty: u32, next: *const c_void, flags: u32, trace: u64, engines: u32, count: u32, blocks: *mut Block }
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct Counter { block: u32, instance: u32, event: u32 }
#[repr(C)]
struct Begin { ty: u32, next: *const c_void, sample: u32, internal: u32, flush: u32, masked: u32, stages: u32, count: u32, counters: *const Counter,
    interval: u32, memory: u64, trace: u32, trace_quiet: u32, trace_memory: u64, before: u32, after: u32 }
#[repr(C)]
struct Create { ty: u32, next: *const c_void, copy_of: u64 }
#[repr(C)]
struct Clock { ty: u32, next: *const c_void, mode: u32, memory: f32, engine: f32 }

/// Prints the blocks, then runs `load` in a list of its own under several choices of counters.
pub fn check(ctx: &VkContext, load: impl Fn(usize)) -> Result<(), String> {
    macro_rules! call {
        ($name:literal, $kind:ty) => {
            // SAFETY: the device was made with the extension, whose header gives these types.
            unsafe { std::mem::transmute::<_, $kind>((ctx.inst.get_device_proc_addr)(ctx.device, $name.as_ptr()).ok_or(concat!("no ", stringify!($name)))?) }
        };
    }
    type Cmd = unsafe extern "system" fn(usize, u64) -> i32;
    let create = call!(c"vkCreateGpaSessionAMD", unsafe extern "system" fn(usize, *const Create, *const c_void, *mut u64) -> i32);
    let destroy = call!(c"vkDestroyGpaSessionAMD", unsafe extern "system" fn(usize, u64, *const c_void));
    let begin = call!(c"vkCmdBeginGpaSessionAMD", Cmd);
    let end = call!(c"vkCmdEndGpaSessionAMD", Cmd);
    let sample = call!(c"vkCmdBeginGpaSampleAMD", unsafe extern "system" fn(usize, u64, *const Begin, *mut u32) -> i32);
    let done = call!(c"vkCmdEndGpaSampleAMD", unsafe extern "system" fn(usize, u64, u32));
    let status = call!(c"vkGetGpaSessionStatusAMD", unsafe extern "system" fn(usize, u64) -> i32);
    let results = call!(c"vkGetGpaSessionResultsAMD", unsafe extern "system" fn(usize, u64, u32, *mut usize, *mut c_void) -> i32);
    let clock = call!(c"vkSetGpaDeviceClockModeAMD", unsafe extern "system" fn(usize, *mut Clock) -> i32);
    let mut mine = Properties { ty: GPA_TYPES + 1, next: std::ptr::null(), flags: 0, trace: 0, engines: 0, count: 0, blocks: std::ptr::null_mut() };
    let mut ask = |mine: &mut Properties| {
        let mut both = ash::vk::PhysicalDeviceProperties2 { p_next: std::ptr::from_mut(mine).cast(), ..Default::default() };
        // SAFETY: a chain of the driver's own types; the function's argument is this structure under another name.
        unsafe { (ctx.inst.get_physical_device_properties2)(ctx.physical_device, std::ptr::from_mut(&mut both).cast()) };
    };
    ask(&mut mine);
    let mut blocks = vec![Block::default(); mine.count as usize];
    mine.blocks = blocks.as_mut_ptr();
    ask(&mut mine);
    println!("shader engines {}, blocks (id, instances, last event, counters own, shared, streaming):", mine.engines);
    for b in &blocks {
        println!("  {:3} {:4} {:5} {:3} {:3} {:3}", b.block, b.instances, b.most_event, b.only, b.shared, b.streaming);
    }
    let has = |block: u32| blocks.iter().find(|b| b.block == block).copied();
    let c = |block, instance, event| Counter { block, instance, event };
    let runs: Vec<(&str, bool, u32, Vec<Counter>)> = vec![
        ("GRBM alone", false, 0x7f, vec![c(17, 0, 2), c(17, 0, 0)]),
        ("SQ alone", false, 0x7f, vec![c(6, 0, 4), c(6, 0, 0x14), c(6, 0, 0x10), c(6, 0, 0x11)]),
        ("SQ_WGP 0", false, 0x7f, vec![c(49, 0, 2), c(49, 0, 3), c(49, 0, 4), c(49, 0, 0x18), c(49, 0, 0x30), c(49, 0, 0x3e), c(49, 0, 0x10d)]),
        ("SQ_WGP 0, no mask", true, 0x7f, vec![c(49, 0, 2), c(49, 0, 3), c(49, 0, 4), c(49, 0, 0x18), c(49, 0, 0x30), c(49, 0, 0x3e), c(49, 0, 0x10d)]),
        ("SQ_WGP by place, waves", false, 0x7f, (0..has(49).map_or(0, |b| b.instances)).map(|k| c(49, k, 4)).collect()),
        ("GL2C by place, requests", false, 0x7f, (0..has(38).map_or(0, |b| b.instances)).map(|k| c(38, k, 3)).collect()),
        ("GL1C by place, requests", false, 0x7f, (0..has(35).map_or(0, |b| b.instances)).map(|k| c(35, k, 0xe)).collect()),
        ("TCP by place, requests", false, 0x7f, (0..has(10).map_or(0, |b| b.instances)).map(|k| c(10, k, 9)).collect()),
        ("mixed", false, 0x7f, vec![c(17, 0, 2), c(49, 0, 0x18), c(49, 0, 4), c(38, 0, 3), c(38, 0, 0x2b), c(35, 0, 0xe), c(10, 0, 9)]),
    ];
    for mode in [0u32, 2] {
        let mut info = Clock { ty: GPA_TYPES + 4, next: std::ptr::null(), mode, memory: 0.0, engine: 0.0 };
        // SAFETY: the driver's own call; set back below.
        println!("clock mode {mode}: {}", unsafe { clock(ctx.device, &mut info) });
        for (name, unmasked, stages, counters) in &runs {
            let (mut session, mut id) = (0u64, 0u32);
            let make = Create { ty: GPA_TYPES + 3, next: std::ptr::null(), copy_of: 0 };
            let info = Begin { ty: GPA_TYPES + 2, next: std::ptr::null(), sample: 0, internal: 1, flush: 0, masked: u32::from(!unmasked), stages: *stages,
                count: counters.len() as u32, counters: counters.as_ptr(), interval: 0, memory: 0, trace: 0, trace_quiet: 0, trace_memory: 0, before: 1, after: 0x2000 };
            let mut said = [0i32; 5];
            // SAFETY: the list is recorded and waited for by `submit_one_shot`; arguments outlive the calls.
            unsafe {
                said[0] = create(ctx.device, &make, std::ptr::null(), &mut session);
                ctx.submit_one_shot(ctx.graphics_queue(), |cmd| {
                    said[1] = begin(cmd, session);
                    said[2] = sample(cmd, session, &info, &mut id);
                    load(cmd);
                    if said[2] == 0 {
                        done(cmd, session, id);
                    }
                    said[3] = end(cmd, session);
                    Ok(())
                })
                .map_err(|why| why.to_string())?;
                said[4] = status(ctx.device, session);
                let mut bytes = 0usize;
                let first = results(ctx.device, session, id, &mut bytes, std::ptr::null_mut());
                let mut values = vec![0u64; bytes.div_ceil(8)];
                let second = results(ctx.device, session, id, &mut bytes, values.as_mut_ptr().cast());
                println!("  {name:26} {said:?} {first} {second} {bytes} bytes for {}: {values:?}", counters.len());
                destroy(ctx.device, session, std::ptr::null());
            }
        }
    }
    let mut info = Clock { ty: GPA_TYPES + 4, next: std::ptr::null(), mode: 0, memory: 0.0, engine: 0.0 };
    // SAFETY: as above.
    unsafe { clock(ctx.device, &mut info) };
    Ok(())
}
