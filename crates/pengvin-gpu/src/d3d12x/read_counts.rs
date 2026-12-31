//! (Test, `PENGVIN_READ_COUNTS=<file>`) What the title's programs read of the arena, by page of 64 KiB, counted by the
//! programs themselves, and whether the page lay on the card or in RAM. Slow: for finding out what reads RAM.
//! A pixel program that counts loses the early depth test, so its counts are too high.

use std::io::Write;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use crate::vk::context::VkContext;

const PAGES: usize = 1 << 21;
const TABLES: usize = 6;
/// The title address of the counts: the same in each run, so prepared programs stay.
const TOLD: u64 = 0x1f_0000_0000;
static COUNTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Before the first program runs, once title memory is there.
pub(crate) fn tell() {
    if COUNTS.swap(0, Relaxed) != 0 && crate::um::own_at(TOLD as usize, 4 * PAGES * TABLES).is_none() {
        panic!("the read counts at {TOLD:#x} cannot be made");
    }
}

/// Before the first program is made.
pub(crate) fn start(_ctx: &'static VkContext, arena: u64) {
    let Some(file) = std::env::var_os("PENGVIN_READ_COUNTS") else {
        return;
    };
    let [table, base] = &pengvin_shader::spirv::READ_COUNTS;
    base.store(arena, Relaxed);
    table.store(arena + TOLD, Relaxed);
    COUNTS.store(1, Relaxed);
    tracing::info!(arena = format_args!("{arena:#x}"), "read counts: on");
    let mapped = TOLD as usize;
    let started = std::thread::Builder::new().name("read-counts".into()).spawn(move || {
        let read = || {
            let mut now = vec![0u32; PAGES * TABLES];
            // SAFETY: made before the first list went to the card, long before the first look, and never freed.
            unsafe { std::ptr::copy_nonoverlapping(mapped as *const u32, now.as_mut_ptr(), now.len()) };
            now
        };
        loop {
            std::thread::sleep(Duration::from_secs(20));
            let (before, first) = (read(), crate::frame::current());
            std::thread::sleep(Duration::from_secs(5));
            let (after, last) = (read(), crate::frame::current());
            let Ok(mut out) = std::fs::File::create(&file).map(std::io::BufWriter::new) else {
                continue;
            };
            let _ = writeln!(out, "frames {}", last.saturating_sub(first));
            for page in 0..PAGES {
                let read: [u32; TABLES] = std::array::from_fn(|t| after[t * PAGES + page].wrapping_sub(before[t * PAGES + page]));
                if read != [0; TABLES] {
                    let place = crate::vk::arena::place_of((page as u64) << 16);
                    let _ = writeln!(out, "{page:x} {place} {} {} {} {} {} {}", read[0], read[1], read[2], read[3], read[4], read[5]);
                }
            }
        }
    });
    if let Err(why) = started {
        tracing::error!(%why, "read counts: no thread");
    }
}
