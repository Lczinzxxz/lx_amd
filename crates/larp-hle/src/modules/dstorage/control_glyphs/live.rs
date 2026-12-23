//! Updates the live choice in our own Scaleform symbol library after it is loaded.
//!
//! The static-slot convention comes from the original Leonida live prompt work.
//! Only the Number between two markers created by our movie is changed.

use super::prompt_input::Family;

const LOW: u64 = 0x4c45_4f4e_4944_4131;
const HIGH: u64 = 0x4c45_4f4e_4944_4132;
const INITIAL: u64 = 0x4c45_4f4e_4944_4146;

fn value(family: Family) -> u64 {
    f64::from(family as u8).to_bits()
}

pub(super) fn initial_movie(movie: &[u8], family: Family) -> Option<Vec<u8>> {
    let needle = INITIAL.to_le_bytes();
    let mut found = movie.windows(8).enumerate().filter(|(_, bytes)| *bytes == needle);
    let (offset, _) = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let mut movie = movie.to_vec();
    movie[offset..offset + 8].copy_from_slice(&value(family).to_le_bytes());
    Some(movie)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Slot {
    low: usize,
    stride: usize,
}

const STRIDES: [usize; 4] = [8, 16, 24, 32];
const MAX_SLOT: usize = 4 * 32 + 8;

fn word(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

fn valid_slots(bytes: &[u8], stride: usize) -> bool {
    let counter = |index, minimum| {
        word(bytes, index * stride).map(f64::from_bits).is_some_and(|n| {
            (minimum..1e9).contains(&n) && n.fract() == 0.0
        })
    };
    word(bytes, 0) == Some(LOW)
        && word(bytes, stride).is_some_and(|v| [0.0f64, 1.0, 2.0].iter().any(|n| n.to_bits() == v))
        && word(bytes, 2 * stride) == Some(HIGH)
        && counter(3, 1.0)
        && counter(4, 0.0)
}

fn find_slots(base: usize, bytes: &[u8], found: &mut Vec<Slot>) {
    let padding = (8 - base % 8) % 8;
    let Some(bytes) = bytes.get(padding..) else { return };
    for (index, chunk) in bytes.chunks_exact(8).enumerate() {
        if chunk != LOW.to_le_bytes() {
            continue;
        }
        let offset = index * 8;
        if let Some(stride) = STRIDES.into_iter().find(|&stride| valid_slots(&bytes[offset..], stride)) {
            let slot = Slot { low: base + padding + offset, stride };
            if !found.contains(&slot) {
                found.push(slot);
            }
        }
    }
}

#[cfg(windows)]
mod windows_live {
    use super::*;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_MAPPED, MEM_PRIVATE, MEMORY_BASIC_INFORMATION, PAGE_READWRITE, VirtualQuery,
    };
    use windows_sys::Win32::System::ProcessStatus::{K32QueryWorkingSetEx, PSAPI_WORKING_SET_EX_INFORMATION};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
    };

    fn read(at: usize, bytes: &mut [u8]) -> bool {
        let mut count = 0;
        // SAFETY: the OS reads only committed accessible pages of this process and fills our buffer.
        let result = unsafe {
            ReadProcessMemory(GetCurrentProcess(), at as *const _, bytes.as_mut_ptr().cast(), bytes.len(), &mut count)
        };
        result != 0 && count == bytes.len()
    }

    fn shown_count(slot: Slot) -> Option<u64> {
        let mut sample = [0; MAX_SLOT];
        let span = 4 * slot.stride + 8;
        if !read(slot.low, &mut sample[..span]) || !valid_slots(&sample[..span], slot.stride) {
            return None;
        }
        word(&sample[..span], 4 * slot.stride)
    }

    fn write(slot: Slot, requested: Family) -> Option<u64> {
        let shown_before = shown_count(slot)?;
        let bytes = value(requested).to_le_bytes();
        let mut count = 0;
        // SAFETY: address is the eight-byte Number in our verified layout. The OS checks it again.
        let result = unsafe {
            WriteProcessMemory(GetCurrentProcess(), (slot.low + slot.stride) as *mut _, bytes.as_ptr().cast(), bytes.len(), &mut count)
        };
        (result != 0 && count == bytes.len()).then_some(shown_before)
    }

    const PAGE: usize = 4096;

    fn region(at: usize) -> Option<MEMORY_BASIC_INFORMATION> {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: VirtualQuery fills an initialized structure without dereferencing the queried address.
        let got = unsafe { VirtualQuery(at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        (got != 0 && info.RegionSize != 0).then_some(info)
    }

    fn regions(mut at: usize, limit: usize, allocation: Option<usize>) -> Vec<(usize, usize)> {
        let mut regions = Vec::new();
        while at < limit {
            let Some(info) = region(at) else { break };
            if allocation.is_some_and(|base| info.AllocationBase as usize != base) {
                break;
            }
            let next = (info.BaseAddress as usize).saturating_add(info.RegionSize);
            if next <= at {
                break;
            }
            if info.State == MEM_COMMIT && matches!(info.Type, MEM_PRIVATE | MEM_MAPPED) && info.Protect == PAGE_READWRITE {
                regions.push((at, next.min(limit) - at));
            }
            at = next;
        }
        // Short writable regions first. Movie state tends to be in heap segments.
        regions.sort_unstable_by_key(|&(start, size)| (size > 16 << 20, start));
        regions
    }

    fn nearby(anchor: Slot) -> (Vec<Slot>, usize) {
        const RADIUS: usize = 32 << 20;
        let Some(info) = region(anchor.low).filter(|info| info.State == MEM_COMMIT) else { return (Vec::new(), 0) };
        let base = info.AllocationBase as usize;
        let page = anchor.low & !(PAGE - 1);
        let start = page.saturating_sub(RADIUS).max(base);
        let end = page.saturating_add(RADIUS + PAGE);
        scan(regions(start, end, Some(base)), false)
    }

    fn scan(ranges: Vec<(usize, usize)>, first_only: bool) -> (Vec<Slot>, usize) {
        const PAGES: usize = 256;
        let mut scratch = vec![0u8; PAGE * PAGES];
        let own = scratch.as_ptr() as usize..scratch.as_ptr() as usize + scratch.len();
        let mut pages = [PSAPI_WORKING_SET_EX_INFORMATION::default(); PAGES];
        let mut found = Vec::new();
        let mut read_bytes = 0usize;
        for (start, size) in ranges {
            let end = start + size;
            let mut at = start;
            while at < end {
                let count = ((end - at) / PAGE).min(PAGES);
                if count == 0 {
                    break;
                }
                let entries = &mut pages[..count];
                for (index, entry) in entries.iter_mut().enumerate() {
                    entry.VirtualAddress = (at + index * PAGE) as *mut _;
                }
                // SAFETY: the OS fills only the entries for the addresses in this process.
                let queried = unsafe {
                    K32QueryWorkingSetEx(GetCurrentProcess(), entries.as_mut_ptr().cast(), size_of_val(entries) as u32)
                } != 0;
                if queried {
                    // Scaleform is reading the active class on every frame. Do not
                    // bring cold game data or the texture heaps into physical RAM.
                    let resident = |entry: &PSAPI_WORKING_SET_EX_INFORMATION| {
                        let page = entry.VirtualAddress as usize;
                        // SAFETY: K32QueryWorkingSetEx filled the flags for this address.
                        (unsafe { entry.VirtualAttributes.Flags }) & 1 != 0
                            && (page >= own.end || page + PAGE <= own.start)
                    };
                    let mut index = 0;
                    while index < count {
                        if !resident(&entries[index]) {
                            index += 1;
                            continue;
                        }
                        let first = index;
                        while index < count && resident(&entries[index]) {
                            index += 1;
                        }
                        let length = (index - first) * PAGE;
                        let address = at + first * PAGE;
                        if read(address, &mut scratch[..length]) {
                            read_bytes += length;
                            find_slots(address, &scratch[..length], &mut found);
                            if first_only && !found.is_empty() {
                                return (found, read_bytes);
                            }
                        }
                    }
                }
                // Repeat the last page at full batches in case the slots straddle it.
                at += if count == PAGES { count - 1 } else { count } * PAGE;
            }
        }
        (found, read_bytes)
    }

    #[test]
    fn discovers_and_updates_two_live_prompt_contexts() {
        #[repr(align(4096))]
        struct PromptPages([u64; 2 * PAGE / size_of::<u64>()]);

        let mut pages = Box::new(PromptPages([0; 2 * PAGE / size_of::<u64>()]));
        let second = PAGE / size_of::<u64>();
        let fields = [LOW, value(Family::PlayStation), HIGH, 1.0f64.to_bits(), 2.0f64.to_bits()];
        pages.0[..fields.len()].copy_from_slice(&fields);
        pages.0[second..second + fields.len()].copy_from_slice(&fields);
        let base = pages.0.as_mut_ptr() as usize;
        let ranges = vec![(base, PAGE), (base + PAGE, PAGE)];
        let (slots, _) = scan(ranges.clone(), true);
        assert_eq!(slots.len(), 1);
        let (slots, _) = scan(ranges, false);
        assert_eq!(slots.len(), 2);
        for slot in slots {
            assert_eq!(write(slot, Family::Keyboard), Some(2.0f64.to_bits()));
        }
        assert_eq!(std::hint::black_box(&pages).0[1], value(Family::Keyboard));
        assert_eq!(std::hint::black_box(&pages).0[second + 1], value(Family::Keyboard));
    }

    #[test]
    fn writing_the_device_keeps_the_movie_visibility_counter_independent() {
        let mut fields = [LOW, value(Family::Xbox), HIGH, 1.0f64.to_bits(), 4.0f64.to_bits()];
        let slot = Slot { low: fields.as_mut_ptr() as usize, stride: size_of::<u64>() };
        assert_eq!(write(slot, Family::Keyboard), Some(4.0f64.to_bits()));
        assert_eq!(fields[1], value(Family::Keyboard));
        assert_eq!(shown_count(slot), Some(4.0f64.to_bits()));
        fields[4] = 6.0f64.to_bits();
        assert_eq!(shown_count(slot), Some(6.0f64.to_bits()));
    }

    pub(super) fn start(served: Family) {
        let thread = std::thread::Builder::new().name("lx native prompts".into()).spawn(move || {
            // SAFETY: changes only this worker's own scheduling priority.
            unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
            let mut slots = Vec::new();
            let mut written = Some(served);
            let mut next_scan = Instant::now() + Duration::from_secs(5);
            let mut next_nearby = Instant::now();
            let mut next_anchor = 0usize;
            let mut attempts = 0u8;
            let trace_render = std::env::var_os("LX_DXR_CONTROL_GLYPHS_TRACE").is_some_and(|value| value == "1");
            let mut feedback: Option<(Vec<(Slot, u64)>, Family, Instant)> = None;
            loop {
                if slots.is_empty() && Instant::now() >= next_scan {
                    let start = Instant::now();
                    let (found, bytes) = scan(regions(0x10000, usize::MAX, None), true);
                    slots = found;
                    attempts += 1;
                    if slots.is_empty() {
                        tracing::info!(attempts, mib = bytes >> 20, ms = start.elapsed().as_millis() as u64, "native prompt slots not ready");
                        if attempts == 4 {
                            tracing::warn!("native prompts kept their startup device because no live slot was verified");
                            return;
                        }
                        next_scan = Instant::now() + Duration::from_secs(1 << attempts);
                    } else {
                        tracing::info!(slots = slots.len(), mib = bytes >> 20, ms = start.elapsed().as_millis() as u64, "native prompt slots ready");
                        written = None;
                        next_nearby = Instant::now();
                    }
                }
                let active = super::super::prompt_input::active();
                let changed = written != Some(active);
                let previous_slots = slots.len();
                // Movies can appear after the world opens, even when two
                // contexts are already known. Revisit one resident neighborhood at a time.
                if !slots.is_empty() && Instant::now() >= next_nearby {
                    next_anchor %= slots.len();
                    let anchor = slots[next_anchor];
                    next_anchor += 1;
                    let start = Instant::now();
                    let (found, bytes) = nearby(anchor);
                    for slot in found {
                        if !slots.contains(&slot) {
                            slots.push(slot);
                        }
                    }
                    if slots.len() > previous_slots {
                        tracing::info!(slots = slots.len(), mib = bytes >> 20, ms = start.elapsed().as_millis() as u64, "native prompt contexts added");
                    }
                    next_nearby = Instant::now() + Duration::from_secs(8);
                }
                if !slots.is_empty() && (changed || slots.len() != previous_slots) {
                    let mut counters = Vec::new();
                    slots.retain(|&slot| {
                        let Some(shown_before) = write(slot, active) else {
                            return false;
                        };
                        if trace_render {
                            counters.push((slot, shown_before));
                        }
                        true
                    });
                    if trace_render && !counters.is_empty() {
                        feedback = Some((counters, active, Instant::now() + Duration::from_millis(450)));
                    }
                    if slots.is_empty() {
                        attempts = 0;
                        next_scan = Instant::now() + Duration::from_secs(1);
                    } else {
                        tracing::info!(?active, slots = slots.len(), "native prompt glyphs switched");
                        written = Some(active);
                    }
                }
                if let Some((counters, family, _)) = feedback.take_if(|(_, _, at)| Instant::now() >= *at) {
                    // lxShown advances only when a Scaleform prompt changes a child's visibility.
                    let visibility_updates: Vec<_> = counters.into_iter().filter_map(|(slot, before)| {
                        shown_count(slot).map(|after| f64::from_bits(after) - f64::from_bits(before))
                    }).collect();
                    tracing::info!(?family, ?visibility_updates, "native prompt visual update check");
                }
                std::thread::sleep(Duration::from_millis(32));
            }
        });
        if let Err(error) = thread {
            tracing::warn!(%error, "could not start the native prompt worker");
        }
    }
}

pub(super) fn start(family: Family) {
    #[cfg(windows)]
    windows_live::start(family);
    #[cfg(not(windows))]
    let _ = family;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unique_slot_can_be_initialized_for_each_device() {
        let field = INITIAL.to_le_bytes();
        for family in [Family::Keyboard, Family::Xbox, Family::PlayStation] {
            assert_eq!(initial_movie(&field, family).unwrap(), value(family).to_le_bytes());
        }
        assert!(initial_movie(&[field, field].concat(), Family::Xbox).is_none());
    }

    #[test]
    fn a_live_slot_requires_both_markers_and_a_real_prompt() {
        let stride = 16;
        let mut bytes = [0; MAX_SLOT];
        for (n, val) in [(0, LOW), (1, value(Family::Keyboard)), (2, HIGH), (3, 3.0f64.to_bits())] {
            bytes[n * stride..n * stride + 8].copy_from_slice(&val.to_le_bytes());
        }
        let mut found = Vec::new();
        find_slots(4096, &bytes, &mut found);
        assert_eq!(found, [Slot { low: 4096, stride }]);
        bytes[3 * stride..3 * stride + 8].fill(0);
        found.clear();
        find_slots(4096, &bytes, &mut found);
        assert!(found.is_empty());
    }
}
