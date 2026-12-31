//! Reads through a null address that end the title (`1.0.2.1`), answered where the title goes on from them soundly.
//! Windows only: the fault comes to our exception handler, and nothing of the title's code changes.
//!
//! Only at the addresses listed here, only for a read, and only below 64 KiB, where no address is ever valid:
//!
//! - **A script's own read** ([`SCRIPT_READS`]). The interpreter takes a value through an address its script holds and
//!   puts it on the script's stack. A script that starts while a save or a mission loads can hold the address of
//!   something that is not there yet, or no longer. The read gives 0, as if the memory were there and empty: the value
//!   goes to the script and nowhere else. For an element of a list the title reads the list's length first and has a way
//!   for "no such element", which a length of 0 takes.
//! - **A search with nothing to look at** ([`NOTHING_FOUND`]). Each has an end for "nothing found", and that is taken.
//!
//! Writes, calls and every other read still end the run: a 0 there would only move the crash or hide damage.
//!
//! From Sauce (`bcbc39e`, `empty_reads.rs`), which has it from LarpCity (#1415, #1633) and the Coroq contributors; all
//! GPL-3.0-or-later. Its other places are ours already, asked about before they fault: [`crate::script_guard`],
//! [`crate::title_fixes`], [`crate::ccd_pair_lookup`], [`crate::skeleton_bone_lookup`], [`crate::leg_ik_bound`],
//! [`crate::entity_components`], [`crate::x3d_fixes`]. `PENGVIN_TITLE_GUARDS=0` leaves all of it out.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use iced_x86::{Decoder, DecoderOptions, Mnemonic};
use pengvin_linux::fault::{Order, register};
use pengvin_linux::winapi::{CONTEXT, EXCEPTION_ACCESS_VIOLATION, EXCEPTION_RECORD};

/// Windows maps nothing in the first 64 KiB of a process.
const NOTHING_IS_MAPPED_BELOW: usize = 0x1_0000;
/// Carry, parity, adjust, zero, sign and overflow: what a compare writes.
const CMP_FLAGS: u32 = 0x8d5;

/// The interpreter's reads through an address of its script: the instruction,
/// and where it stands. Each is followed by the store of what was read to the
/// script's stack, the two compares by the branch to "no such element".
const SCRIPT_READS: &[(&[u8], &[usize])] = &[
    // mov edx, dword ptr [rdx]
    (&[0x8b, 0x12], &[0x3de_5030]),
    // movzx edx, byte ptr [rdx]
    (&[0x0f, 0xb6, 0x12], &[0x3de_45d8]),
    // movzx edx, word ptr [rdx]
    (&[0x0f, 0xb7, 0x12], &[0x3de_4ae7]),
    // movsx edx, byte ptr [rdx]
    (&[0x0f, 0xbe, 0x12], &[0x3de_4412]),
    // movsx edx, word ptr [rdx]
    (&[0x0f, 0xbf, 0x12], &[0x3de_475c]),
    // mov rdx, qword ptr [rdx]
    (&[0x48, 0x8b, 0x12], &[0x3de_5553]),
    // cmp ecx, dword ptr [rdx + 8]
    (&[0x3b, 0x4a, 0x08], &[0x3de_52cb]),
    // cmp edx, dword ptr [rax + 8]
    (&[0x3b, 0x50, 0x08], &[0x3de_27ee, 0x3de_29d2, 0x3de_2c30, 0x3de_2f54, 0x3de_39f1, 0x3de_9530]),
    // mov edx, dword ptr [rdx + 8]
    (&[0x8b, 0x52, 0x08], &[0x3de_915c, 0x3de_916c]),
    // mov eax, dword ptr [rax + rdx]
    (&[0x8b, 0x04, 0x10], &[0x3de_683b]),
    // mov ecx, dword ptr [rcx + rdx]
    (&[0x8b, 0x0c, 0x11], &[0x3de_3655, 0x3de_4797]),
    // movzx ecx, byte ptr [rcx + rdx]
    (&[0x0f, 0xb6, 0x0c, 0x11], &[0x3de_2b48, 0x3de_39b5]),
    // movzx ecx, word ptr [rcx + rdx]
    (&[0x0f, 0xb7, 0x0c, 0x11], &[0x3de_312e, 0x3de_6dc8]),
    // movsx ecx, byte ptr [rcx + rdx]
    (&[0x0f, 0xbe, 0x0c, 0x11], &[0x3de_2963, 0x3de_61cd]),
    // movsx ecx, word ptr [rcx + rdx]
    (&[0x0f, 0xbf, 0x0c, 0x11], &[0x3de_2dd7, 0x3de_508d]),
    // mov rax, qword ptr [rax + rdx]
    (&[0x48, 0x8b, 0x04, 0x10], &[0x3de_6899]),
    // mov rcx, qword ptr [rcx + rdx]
    (&[0x48, 0x8b, 0x0c, 0x11], &[0x3de_460a, 0x3de_5401]),
    // mov eax, dword ptr [rax + rdx + 8]
    (&[0x8b, 0x44, 0x10, 0x08], &[0x3de_62ca]),
    // mov ecx, dword ptr [rcx + rdx + 8]
    (&[0x8b, 0x4c, 0x11, 0x08], &[0x3de_298c, 0x3de_6d94]),
    // mov ecx, dword ptr [rcx + rdx + 0x18]
    (&[0x8b, 0x4c, 0x11, 0x18], &[0x3de_53eb]),
    // movzx ecx, byte ptr [rcx + rdx + 8]
    (&[0x0f, 0xb6, 0x4c, 0x11, 0x08], &[0x3de_527d, 0x3de_8e27]),
    // movzx ecx, byte ptr [rcx + rdx + 0x18]
    (&[0x0f, 0xb6, 0x4c, 0x11, 0x18], &[0x3de_49a5]),
    // movzx ecx, word ptr [rcx + rdx + 8]
    (&[0x0f, 0xb7, 0x4c, 0x11, 0x08], &[0x3de_792b, 0x3de_9724]),
    // movzx ecx, word ptr [rcx + rdx + 0x18]
    (&[0x0f, 0xb7, 0x4c, 0x11, 0x18], &[0x3de_4f10]),
    // movsx ecx, byte ptr [rcx + rdx + 8]
    (&[0x0f, 0xbe, 0x4c, 0x11, 0x08], &[0x3de_64b2, 0x3de_8a50]),
    // movsx ecx, byte ptr [rcx + rdx + 0x18]
    (&[0x0f, 0xbe, 0x4c, 0x11, 0x18], &[0x3de_498e]),
    // movsx ecx, word ptr [rcx + rdx + 8]
    (&[0x0f, 0xbf, 0x4c, 0x11, 0x08], &[0x3de_45c6, 0x3de_922e]),
    // movsx ecx, word ptr [rcx + rdx + 0x18]
    (&[0x0f, 0xbf, 0x4c, 0x11, 0x18], &[0x3de_4ad5]),
    // mov rax, qword ptr [rax + rdx + 8]
    (&[0x48, 0x8b, 0x44, 0x10, 0x08], &[0x3de_531d]),
    // mov rcx, qword ptr [rcx + rdx + 8]
    (&[0x48, 0x8b, 0x4c, 0x11, 0x08], &[0x3de_2b7b, 0x3de_5770]),
    // mov rcx, qword ptr [rcx + rdx + 0x18]
    (&[0x48, 0x8b, 0x4c, 0x11, 0x18], &[0x3de_591f]),
];

/// A function's read of something that is not there, and its end for that.
struct Search {
    at: usize,
    code: &'static [u8],
    /// The addresses it reads when there is nothing.
    reads: &'static [usize],
    /// Its own end for "nothing found", in the same frame, which gives back 0
    /// or takes the 0 that `rax` gets here.
    end: usize,
    end_code: &'static [u8],
    /// Where the return address lies above `rsp` at the read, and the callers
    /// (behind their call) that take "nothing found". `None`: all callers do.
    callers: Option<(usize, &'static [usize])>,
}

const NOTHING_FOUND: [Search; 5] = [
    // Whether a part of an object fits a query, asked for each hit; the part's archetype is gone. The end answers
    // "does not fit", and both of its callers go on with the next.
    // mov rax, [rax+650h] | xor edi, edi; mov eax, edi; add rsp, 28h
    Search {
        at: 0x4be_bb60,
        code: &[0x48, 0x8b, 0x80, 0x50, 0x06, 0x00, 0x00],
        reads: &[0x650],
        end: 0x4be_bbb1,
        end_code: &[0x31, 0xff, 0x89, 0xf8, 0x48, 0x83, 0xc4, 0x28],
        callers: None,
    },
    // The best of the ground hits under a point, where their array was given
    // back. The end answers "the first", which only the two callers below read
    // next, each at one of the two reads that follow here.
    // vmulps xmm0, xmm0, [rax+rdi+10h], entered with rdi = 20h | xor ebp, ebp
    Search {
        at: 0x33a_db05,
        code: &[0xc5, 0xf8, 0x59, 0x44, 0x38, 0x10],
        reads: &[0x30],
        end: 0x33a_dee9,
        end_code: &[0x31, 0xed, 0xc5, 0xf8, 0x28, 0xb4, 0x24, 0x90, 0x00, 0x00, 0x00],
        callers: Some((0x178, &[0x33a_e34d, 0x33a_e997])),
    },
    // The ground under a point from those hits: "no ground", the outputs left
    // as they are when the count of hits is 0.
    // vmovss xmm0, [rcx+rax+8] | add rsp, 70h; pop rbx; pop rdi
    Search {
        at: 0x33a_e9a0,
        code: &[0xc5, 0xfa, 0x10, 0x44, 0x01, 0x08],
        reads: &[8],
        end: 0x33a_e9d9,
        end_code: &[0x48, 0x83, 0xc4, 0x70, 0x5b, 0x5f],
        callers: None,
    },
    // The same in the function around it, which then empties the query.
    // vmovss xmm0, [rcx+rax+8] | mov edi, eax; jmp +7fh
    Search {
        at: 0x33a_e356,
        code: &[0xc5, 0xfa, 0x10, 0x44, 0x01, 0x08],
        reads: &[8],
        end: 0x33a_e309,
        end_code: &[0x89, 0xc7, 0xeb, 0x7f],
        callers: None,
    },
    // The scripts' collector marks an object whose first word is empty, or has only the mark (2) for which its other
    // branch leaves the function here.
    // mov rbx, [rax+8] | add rsp, 28h; pop rbx; pop rdi; pop rsi; pop r12; pop r14; pop r15; vzeroupper; ret
    Search {
        at: 0x6e_03db,
        code: &[0x48, 0x8b, 0x58, 0x08],
        reads: &[0x8, 0xa],
        end: 0x6e_039a,
        end_code: &[
            0x48, 0x83, 0xc4, 0x28, 0x5b, 0x5f, 0x5e, 0x41, 0x5c, 0x41, 0x5e, 0x41, 0x5f, 0xc5, 0xf8, 0x77, 0xc3,
        ],
        callers: None,
    },
];

/// What the thread goes on with behind a script's read.
#[derive(Clone, Copy)]
enum Gives {
    /// 0 in this register.
    Zero(usize),
    /// The flags of comparing this register's low half with 0.
    ComparedWithZero(usize),
}

struct ScriptRead {
    at: usize,
    len: usize,
    gives: Gives,
}

struct Image {
    base: usize,
    script: Vec<ScriptRead>,
}

static IMAGE: OnceLock<Image> = OnceLock::new();
static SCRIPTS: AtomicU64 = AtomicU64::new(0);
static SEARCHES: AtomicU64 = AtomicU64::new(0);
static LAST: AtomicUsize = AtomicUsize::new(0);

/// # Safety
/// The image of `size` bytes at `base` is the supported title build, stays mapped, and no title thread runs yet.
pub unsafe fn install(base: usize, size: usize) {
    if !crate::title_guards::wanted() {
        return;
    }
    let found = Image::with(base, |rva, code| {
        rva.checked_add(code.len()).is_some_and(|end| end <= size)
            // SAFETY: inside the mapped image; only read.
            && pengvin_loader::title_code_matches(unsafe { std::slice::from_raw_parts((base + rva) as *const u8, code.len()) }, code)
    });
    let image = match found {
        Ok(image) => image,
        Err(rva) => return tracing::warn!("empty reads: off, title+{rva:#x} is not the expected code"),
    };
    let places = image.script.len() + NOTHING_FOUND.len();
    let _ = IMAGE.set(image);
    if let Err(why) = register(Order::EmptyReads, &[EXCEPTION_ACCESS_VIOLATION], answer) {
        return tracing::warn!(%why, "empty reads: off");
    }
    tracing::info!(places, "empty reads: a script's or a search's read of nothing is answered");
    let spawned = std::thread::Builder::new().name("empty reads".into()).spawn(|| {
        let mut told = [0; 2];
        loop {
            std::thread::sleep(Duration::from_secs(15));
            let now = [SCRIPTS.load(Ordering::Relaxed), SEARCHES.load(Ordering::Relaxed)];
            // Each doubling: a script may ask once a frame.
            if now.iter().zip(told).any(|(&now, told)| now > told * 2) {
                told = now;
                let last = LAST.load(Ordering::Relaxed);
                tracing::warn!(
                    scripts = now[0],
                    searches = now[1],
                    last = format_args!("title+{last:#x}"),
                    "empty reads: answered; the title would have ended there"
                );
            }
        }
    });
    if let Err(why) = spawned {
        tracing::warn!(%why, "empty reads: nobody says when they are answered");
    }
}

/// Runs in the exception handler: no lock, no allocation, no log.
unsafe fn answer(_code: u32, record: &EXCEPTION_RECORD, context: &mut CONTEXT) -> bool {
    let Some(image) = IMAGE.get() else { return false };
    let Some((rva, count)) = image.answer(record, context) else { return false };
    LAST.store(rva, Ordering::Relaxed);
    count.fetch_add(1, Ordering::Relaxed);
    true
}

/// The register of this number, as the processor counts them.
fn register_of(context: &mut CONTEXT, number: usize) -> &mut u64 {
    match number {
        0 => &mut context.Rax,
        1 => &mut context.Rcx,
        2 => &mut context.Rdx,
        _ => unreachable!("checked when the places were read"),
    }
}

impl Image {
    /// The image at `base`, if `holds` says of every place that it has the code expected; else the first that has not.
    fn with(base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Result<Self, usize> {
        for search in &NOTHING_FOUND {
            for (rva, code) in [(search.at, search.code), (search.end, search.end_code)] {
                if !holds(rva, code) {
                    return Err(rva);
                }
            }
        }
        let mut script = Vec::new();
        for (code, places) in SCRIPT_READS {
            let i = Decoder::new(64, code, DecoderOptions::NONE).decode();
            let register = i.op0_register().full_register().number();
            let gives = match i.mnemonic() {
                Mnemonic::Mov | Mnemonic::Movzx | Mnemonic::Movsx if register < 3 => Gives::Zero(register),
                Mnemonic::Cmp if register < 3 => Gives::ComparedWithZero(register),
                _ => return Err(places[0]),
            };
            for &at in *places {
                if !holds(at, code) {
                    return Err(at);
                }
                script.push(ScriptRead { at, len: code.len(), gives });
            }
        }
        script.sort_unstable_by_key(|r| r.at);
        Ok(Self { base, script })
    }

    /// The place of the read that was answered, and its count.
    fn answer(&self, record: &EXCEPTION_RECORD, context: &mut CONTEXT) -> Option<(usize, &'static AtomicU64)> {
        let [kind, address, ..] = record.ExceptionInformation;
        let at_nothing = record.ExceptionCode == EXCEPTION_ACCESS_VIOLATION
            && record.NumberParameters >= 2
            && kind == 0
            && address < NOTHING_IS_MAPPED_BELOW
            && record.ExceptionAddress as u64 == context.Rip;
        if !at_nothing {
            return None;
        }
        let rva = (context.Rip as usize).checked_sub(self.base)?;
        if let Ok(i) = self.script.binary_search_by_key(&rva, |r| r.at) {
            let read = &self.script[i];
            match read.gives {
                Gives::Zero(n) => *register_of(context, n) = 0,
                Gives::ComparedWithZero(n) => {
                    let flags = flags_of_comparing_with_zero(*register_of(context, n) as u32);
                    context.EFlags = context.EFlags & !CMP_FLAGS | flags;
                }
            }
            context.Rip += read.len as u64;
            return Some((rva, &SCRIPTS));
        }
        let search = NOTHING_FOUND.iter().find(|s| s.at == rva && s.reads.contains(&address))?;
        if let Some((above, callers)) = search.callers {
            // SAFETY: the frame of the function that stands at `rip`, on the running thread's own stack.
            let returns_to = unsafe { ((context.Rsp as usize + above) as *const usize).read_unaligned() };
            if !callers.contains(&returns_to.checked_sub(self.base)?) {
                return None;
            }
        }
        context.Rax = 0;
        context.Rip = (self.base + search.end) as u64;
        Some((rva, &SEARCHES))
    }
}

/// `cmp <a>, 0`: no carry, no overflow, no borrow into the upper half of a
/// byte; zero, sign and the parity of the low byte are `a`'s own.
fn flags_of_comparing_with_zero(a: u32) -> u32 {
    u32::from((a as u8).count_ones().is_multiple_of(2)) << 2 | u32::from(a == 0) << 6 | (a >> 31) << 7
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: usize = 0x1_4000_0000;

    fn image() -> Image {
        Image::with(BASE, |_, _| true).unwrap_or_else(|at| panic!("{at:#x}"))
    }

    fn fault(rva: usize, kind: usize, address: usize) -> (EXCEPTION_RECORD, CONTEXT) {
        // SAFETY: plain numbers and pointers, all of them valid as zeros.
        let (mut record, mut context): (EXCEPTION_RECORD, CONTEXT) = unsafe { std::mem::zeroed() };
        record.ExceptionCode = EXCEPTION_ACCESS_VIOLATION;
        record.ExceptionAddress = (BASE + rva) as _;
        record.NumberParameters = 2;
        record.ExceptionInformation[0] = kind;
        record.ExceptionInformation[1] = address;
        context.Rip = (BASE + rva) as u64;
        context.Rax = 7;
        context.Rcx = 7;
        context.Rdx = 7;
        (record, context)
    }

    #[test]
    fn a_script_reads_nothing_as_0() {
        let (record, mut context) = fault(0x3de_5030, 0, 0x2c);
        assert!(image().answer(&record, &mut context).is_some());
        assert_eq!((context.Rdx, context.Rcx, context.Rip), (0, 7, (BASE + 0x3de_5032) as u64));
    }

    #[test]
    fn an_element_of_no_list_is_past_its_end() {
        let (record, mut context) = fault(0x3de_27ee, 0, 8);
        context.EFlags = 0x246 | 1;
        assert!(image().answer(&record, &mut context).is_some());
        // 7 against a length of 0: not below, not equal, odd parity.
        assert_eq!(context.EFlags, 0x202);
        assert_eq!((context.Rdx, context.Rip), (7, (BASE + 0x3de_27f1) as u64));
    }

    #[test]
    fn writes_other_places_and_real_addresses_still_end_the_title() {
        for (rva, kind, address) in [(0x3de_5030, 1, 0), (0x3de_5031, 0, 0), (0x3de_5030, 0, 0x1_0000), (0x33a_e9a0, 0, 9)] {
            let (record, mut context) = fault(rva, kind, address);
            assert!(image().answer(&record, &mut context).is_none(), "{rva:#x} {kind} {address:#x}");
            assert_eq!(context.Rip, (BASE + rva) as u64);
        }
    }

    #[test]
    fn a_search_ends_with_nothing_found_for_the_callers_that_take_it() {
        let mut stack = [0usize; 0x40];
        for (caller, taken) in [(0x33a_e34d, true), (0x33a_e997, true), (0x1234, false)] {
            stack[0x178 / 8] = BASE + caller;
            let (record, mut context) = fault(0x33a_db05, 0, 0x30);
            context.Rsp = stack.as_ptr() as u64;
            assert_eq!(image().answer(&record, &mut context).is_some(), taken);
            assert_eq!(context.Rax, if taken { 0 } else { 7 });
        }
    }

    #[test]
    fn other_code_leaves_all_of_it_out() {
        assert_eq!(Image::with(BASE, |rva, _| rva != 0x3de_5030).err(), Some(0x3de_5030));
    }
}
