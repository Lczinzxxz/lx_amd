//! Sums that many threads of a hosted DLL's shader write to one cell, without one thread sending the other back for ever.
//!
//! Apex NR adds up the pixels it moves in a work group's shared memory with a loop: read the cell, add, put it back if
//! nobody else wrote it, else once more. Where many pixels land on one cell (the camera brakes or turns) the threads
//! keep sending each other back, and a step of half a millisecond took up to 145 ms with the whole game waiting.
//! The loop is kept for its first try, the quickest way where nobody is in the way; a thread that was too late then has
//! the card add for it (`OpAtomicFAddEXT`), which always succeeds. That instruction alone, always, cost 1.2 ms a frame
//! (RX 7800 XT). The sum is the same either way; any other loop goes to the driver as it came.
//!
//! The cells are whole numbers to the shader, and the specification wants the sum's cell to be a float. Mesa takes the
//! pointer as it is, so this is for its driver only ([`ADDS`]).

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// The driver is Mesa's RADV, and `shaderSharedFloat32AtomicAdd` is on.
pub static ADDS: AtomicBool = AtomicBool::new(false);
static NATIVE: AtomicUsize = AtomicUsize::new(0);

const EXTENSION: u32 = 10;
const CAPABILITY: u32 = 17;
const TYPE_FLOAT: u32 = 22;
const TYPE_POINTER: u32 = 32;
const ACCESS_CHAIN: u32 = 65;
const IN_BOUNDS_ACCESS_CHAIN: u32 = 66;
const BITCAST: u32 = 124;
const F_ADD: u32 = 129;
const I_EQUAL: u32 = 170;
const COMPARE_EXCHANGE: u32 = 230;
const PHI: u32 = 245;
const LOOP_MERGE: u32 = 246;
const SELECTION_MERGE: u32 = 247;
const LABEL: u32 = 248;
const BRANCH: u32 = 249;
const BRANCH_CONDITIONAL: u32 = 250;
const ATOMIC_F_ADD: u32 = 6035;
const ATOMIC_FLOAT32_ADD: u32 = 6033;
const WORKGROUP: u32 = 4;

struct Op<'a> {
    code: u32,
    words: &'a [u32],
}

fn read(words: &[u32]) -> Option<Vec<Op<'_>>> {
    let mut at = 5;
    let mut all = Vec::new();
    while at < words.len() {
        let long = (words[at] >> 16) as usize;
        let part = words.get(at..at + long).filter(|part| !part.is_empty())?;
        all.push(Op { code: words[at] & 0xffff, words: part });
        at += long;
    }
    Some(all)
}

fn put(out: &mut Vec<u32>, code: u32, operands: &[u32]) {
    out.push((operands.len() as u32 + 1) << 16 | code);
    out.extend_from_slice(operands);
}

/// `words` with the summing loops in shared memory ended after one try, or `None` where there are none.
pub fn rewrite(words: &[u32]) -> Option<Vec<u32>> {
    if words.first() != Some(&0x0723_0203) {
        return None;
    }
    let ops = read(words)?;
    let sums: HashMap<usize, Sum> = (0..ops.len()).filter_map(|at| sum(&ops, at)).collect();
    if sums.is_empty() {
        return None;
    }
    let mut next = words[3];
    let mut out = words[..5].to_vec();
    let mut told = false;
    for (at, op) in ops.iter().enumerate() {
        if op.code != CAPABILITY && !told {
            put(&mut out, CAPABILITY, &[ATOMIC_FLOAT32_ADD]);
            let name: Vec<u32> = b"SPV_EXT_shader_atomic_float_add\0".chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
            put(&mut out, EXTENSION, &name);
            told = true;
        }
        if let Some(sum) = sums.get(&at) {
            put(&mut out, ATOMIC_F_ADD, &[sum.float, next, sum.cell, sum.scope, sum.order, sum.number]);
            put(&mut out, BRANCH, &[sum.end]);
            next += 1;
        } else {
            out.extend_from_slice(op.words);
        }
    }
    out[3] = next;
    Some(out)
}

/// What the card adds for a thread that was too late.
struct Sum {
    float: u32,
    cell: u32,
    scope: u32,
    order: u32,
    number: u32,
    /// The block after the loop.
    end: u32,
}

/// The sum of the loop whose `OpAtomicCompareExchange` stands at `at`, with the place of the branch that tries again.
fn sum(ops: &[Op<'_>], at: usize) -> Option<(usize, Sum)> {
    let &[_, _, found, cell, scope, order, _, new, old] = ops[at].words else { return None };
    if ops[at].code != COMPARE_EXCHANGE {
        return None;
    }
    let by = |id: u32, codes: &[u32]| ops.iter().find(|op| codes.contains(&op.code) && op.words.get(2) == Some(&id)).map(|op| op.words);
    let block = |id: u32| ops.iter().position(|op| op.code == LABEL && op.words[1] == id);

    // new = bits(float(old) + number)
    let whole = by(by(new, &[BITCAST])?[3], &[F_ADD])?;
    let float = whole[1];
    ops.iter().find(|op| op.code == TYPE_FLOAT && op.words[1] == float && op.words[2] == 32)?;
    let of_old = |id: u32| by(id, &[BITCAST]).is_some_and(|cast| cast[3] == old);
    let number = match (of_old(whole[3]), of_old(whole[4])) {
        (true, false) => whole[4],
        (false, true) => whole[3],
        _ => return None,
    };
    // The cell is in the work group's memory.
    let pointer = by(cell, &[ACCESS_CHAIN, IN_BOUNDS_ACCESS_CHAIN])?[1];
    ops.iter().find(|op| op.code == TYPE_POINTER && op.words[1] == pointer && op.words[2] == WORKGROUP)?;

    // Done if found is old, else to `again`, which does nothing but go on to the loop's next turn.
    let [is_same, selection, branch] = ops.get(at + 1..at + 4)? else { return None };
    if [is_same.code, selection.code, branch.code] != [I_EQUAL, SELECTION_MERGE, BRANCH_CONDITIONAL]
        || !(is_same.words[3..] == [found, old] || is_same.words[3..] == [old, found])
        || branch.words[1] != is_same.words[2]
    {
        return None;
    }
    let (end, again) = (branch.words[2], branch.words[3]);
    let retry = block(again)? + 1;
    let turn = ops.get(retry).filter(|op| op.code == BRANCH && selection.words[1] == again)?.words[1];
    let head = ops.get(block(turn)? + 1).filter(|op| op.code == BRANCH)?.words[1];
    let head = block(head)?;
    let [phi, merge] = ops.get(head + 1..head + 3)? else { return None };
    let known = phi.code == PHI
        && phi.words[2] == old
        && phi.words.len() == 7
        && (phi.words[3..5] == [found, turn] || phi.words[5..7] == [found, turn])
        && merge.code == LOOP_MERGE
        && merge.words[1..3] == [end, turn]
        // The block after the loop has one way in now; with the second it must not tell them apart.
        && ops.get(block(end)? + 1).is_some_and(|op| op.code != PHI);
    known.then_some((retry, Sum { float, cell, scope, order, number, end }))
}

/// `VkShaderModuleCreateInfo`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Info {
    kind: i32,
    next: *const c_void,
    flags: u32,
    size: usize,
    code: *const u32,
}

#[cfg(windows)]
type Create = unsafe extern "system" fn(usize, *const Info, *const c_void, *mut u64) -> i32;
#[cfg(unix)]
type Create = unsafe extern "C" fn(usize, *const Info, *const c_void, *mut u64) -> i32;

/// Our `vkCreateShaderModule` in front of `native`; `None` where the device has no such sums.
pub(crate) fn in_front_of(native: usize) -> Option<usize> {
    if !ADDS.load(Ordering::Acquire) {
        return None;
    }
    let _ = NATIVE.compare_exchange(0, native, Ordering::AcqRel, Ordering::Acquire);
    Some(create as *const () as usize)
}

unsafe extern "win64" fn create(device: usize, info: *const Info, _alloc: *const c_void, out: *mut u64) -> i32 {
    // SAFETY: stored from the driver's own `vkCreateShaderModule` before this is handed out.
    let native: Create = unsafe { std::mem::transmute(NATIVE.load(Ordering::Acquire)) };
    // SAFETY: the DLL's arguments; the code lives through the call.
    unsafe {
        let asked = &*info;
        if !asked.code.is_null() && std::env::var("PENGVIN_TEST_SUMS").as_deref() != Ok("0")
            && let Some(ours) = rewrite(std::slice::from_raw_parts(asked.code, asked.size / 4))
        {
            let result = native(device, &Info { size: ours.len() * 4, code: ours.as_ptr(), ..*asked }, std::ptr::null(), out);
            if result == 0 {
                tracing::info!(bytes = asked.size, "a hosted shader adds up with the card's own sums where threads get in each other's way");
                return result;
            }
        }
        native(device, info, std::ptr::null(), out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shader with one summing loop on a cell of `%20`; `spoil` changes its instructions.
    fn shader(spoil: impl Fn(u32, &mut Vec<u32>)) -> Vec<u32> {
        let mut w = vec![0x0723_0203, 0x1_0300, 0, 60, 0];
        let mut p = |code: u32, operands: &[u32]| {
            let mut operands = operands.to_vec();
            spoil(code, &mut operands);
            put(&mut w, code, &operands);
        };
        p(CAPABILITY, &[1]);
        p(14, &[0, 1]);
        p(15, &[5, 1, 0x6e69_616d, 0, 20]);
        p(19, &[2]);
        p(33, &[3, 2]);
        p(21, &[4, 32, 0]);
        p(TYPE_FLOAT, &[5, 32]);
        p(20, &[6]);
        p(43, &[4, 7, 16]);
        p(43, &[4, 8, 1]);
        p(43, &[5, 9, 0x3f80_0000]);
        p(28, &[10, 4, 7]);
        p(TYPE_POINTER, &[11, WORKGROUP, 10]);
        p(TYPE_POINTER, &[12, WORKGROUP, 4]);
        p(59, &[11, 20, WORKGROUP]);
        p(54, &[2, 1, 0, 3]);
        p(LABEL, &[30]);
        p(ACCESS_CHAIN, &[12, 31, 20, 8]);
        p(61, &[4, 32, 31]);
        p(BRANCH, &[33]);
        p(LABEL, &[33]);
        p(PHI, &[4, 34, 32, 30, 39, 41]);
        p(LOOP_MERGE, &[42, 41, 0]);
        p(BRANCH, &[35]);
        p(LABEL, &[35]);
        p(BITCAST, &[5, 36, 34]);
        p(F_ADD, &[5, 37, 36, 9]);
        p(BITCAST, &[4, 38, 37]);
        p(COMPARE_EXCHANGE, &[4, 39, 31, 8, 8, 8, 38, 34]);
        p(I_EQUAL, &[6, 40, 39, 34]);
        p(SELECTION_MERGE, &[43, 0]);
        p(BRANCH_CONDITIONAL, &[40, 42, 43]);
        p(LABEL, &[42]);
        p(253, &[]);
        p(LABEL, &[43]);
        p(BRANCH, &[41]);
        p(LABEL, &[41]);
        p(BRANCH, &[33]);
        p(56, &[]);
        w
    }

    #[test]
    fn a_thread_that_is_too_late_has_the_card_add() {
        let out = rewrite(&shader(|_, _| ())).unwrap();
        let ops = read(&out).unwrap();
        let at = ops.iter().position(|op| op.code == ATOMIC_F_ADD).unwrap();
        // In the block that tried again, and out of the loop after it.
        assert_eq!((ops[at - 1].code, ops[at - 1].words[1]), (LABEL, 43));
        assert_eq!(ops[at].words[1..], [5, 60, 31, 8, 8, 9]);
        assert_eq!(ops[at + 1].words[1..], [42]);
        assert_eq!(ops.iter().filter(|op| op.code == COMPARE_EXCHANGE).count(), 1);
        assert_eq!(out[3], 61);
        // Nothing left to do in it.
        assert!(rewrite(&out).is_none());
    }

    #[test]
    fn what_is_not_known_stays() {
        let stays = |code: u32, word: usize, value: u32| {
            assert!(rewrite(&shader(|c, w| if c == code { w[word] = value })).is_none(), "{code} {word} {value}");
        };
        stays(TYPE_POINTER, 1, 12); // not shared memory
        stays(TYPE_FLOAT, 1, 64);
        stays(F_ADD, 2, 9); // the number does not come on top of what was there
        stays(I_EQUAL, 3, 8); // the loop ends for another reason
        stays(PHI, 4, 32); // the next turn does not begin with what was found
        stays(LOOP_MERGE, 0, 35);
        assert!(rewrite(&[0x0723_0203, 0, 0, 1, 0]).is_none());
        assert!(rewrite(&[]).is_none());
    }

    #[test]
    #[ignore]
    fn try_folder() {
        let dir = std::env::var("SPV").unwrap();
        for file in std::fs::read_dir(&dir).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "spv")) {
            let words: Vec<u32> = std::fs::read(file.path()).unwrap().chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
            let count = |words: &[u32], code: u32| read(words).unwrap().iter().filter(|op| op.code == code).count();
            let cas = count(&words, COMPARE_EXCHANGE);
            match rewrite(&words) {
                Some(out) => {
                    println!("{:?} {cas} loops, {} sums", file.file_name(), count(&out, ATOMIC_F_ADD));
                    std::fs::write(file.path().with_extension("new"), out.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>()).unwrap();
                }
                None if cas > 0 => println!("{:?} {cas} REFUSED", file.file_name()),
                None => {}
            }
        }
    }
}
