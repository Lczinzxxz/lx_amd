//! `LARP_UNIFORM_LOADS` (`crate::emit::uniform_loads`): in a compute program, each 32-bit
//! element a buffer or texture read gives at a wave-uniform place goes through
//! `WaveReadLaneFirst` at once, so that the driver's compiler sees it as the wave-wide value
//! it is.
//!
//! The console's compiler took a read at a wave-uniform address as uniform and kept what it
//! read in scalar registers (and branched on it as the whole wave). The AMD compiler of the
//! PC driver takes such reads as per-lane values and holds them, and all that is computed
//! from them, in vector registers (CS 6697dff1: 198 VGPRs and 7 waves; 192 and 8 with the
//! first-lane reads). A first-lane read right after the read is exact: every lane that runs
//! the read at that moment reads the same bytes, so the first lane's value is each lane's
//! own; and it is the form any compiler knows to be uniform.
//!
//! Uniform here is what can be told from the module alone ([`Module::varying`]), on the
//! host's own waves (after the lane pairs, [`super::pairs`], when they were made):
//! - Varying are the lane's own system values ([`SOURCES`]), every wave or quad operation but
//!   those whose result is the whole wave's ([`WAVE_WIDE`]), a read through a pointer (group
//!   memory: other lanes store there; a lane's own variable: each lane stores its own value;
//!   only the module's constant tables, globals nothing stores to, are read as their index
//!   is), atomics, the results of calls with an effect (a ray query's handle, so its
//!   state too), and reads other than the resource reads of [`READS`] (an implicit-derivative
//!   sample, a ray query's state).
//! - Everything else is uniform where all its operands are.
//! - A join: a phi in a block two ways from a varying branch both reach (before they meet at
//!   the branch's immediate post-dominator) varies unless all its incoming values are one
//!   value.
//! - A loop a varying branch inside it can leave apart: before the two ways meet, one reaches
//!   a block outside the loop (at once or behind a uniform branch only some lanes then take)
//!   or comes back to the loop's header (those lanes skip a test of this iteration that the
//!   others make). Its lanes may leave it in different iterations, so what it defines varies
//!   after it, and the blocks it leaves to are joins. Inside it the lanes still there run each
//!   iteration together (its back edge is taken by the whole wave), so a value it makes
//!   varies there only as above.
//! - A module whose loops are not all natural (a back edge to a block that does not dominate
//!   it): everything varies.
//!
//! Ported from cool_fox 1e316adbe , with these changes: a loop is
//! left apart by a varying branch where any way from it leaves the loop or comes back to its
//! header (cool_fox: only where one of the branch's two sides is outside the loop, which
//! missed a `continue` past the loop's exit test), reads through pointers and calls with an
//! effect vary, only the known resource reads are uniform where their operands are, and a
//! module with a loop of two ways in is left as it is.

use std::collections::HashMap;

use super::opt::{Effect, effect};
use super::pairs::idoms;
use super::{Attr, Module, Op, Term, V, map_operands, successors};

/// `dx.op` codes whose result is the lane's own, whatever the operands.
const SOURCES: &[i64] = &[
    4,   // loadInput
    83,  // derivCoarseX
    84,  // derivCoarseY
    85,  // derivFineX
    86,  // derivFineY
    87,  // evalSnapped
    88,  // evalSampleIndex
    89,  // evalCentroid
    90,  // sampleIndex
    91,  // coverage
    92,  // innerCoverage
    93,  // threadId
    95,  // threadIdInGroup
    96,  // flattenedThreadIdInGroup
    97,  // domainLocation
    100, // gsInstanceID
    104, // loadOutputControlPoint
    105, // loadPatchConstant
    107, // outputControlPointID
    108, // primitiveID
    110, // waveIsFirstLane
    111, // waveGetLaneIndex
    121, // wavePrefixOp
    122, // quadReadLaneAt
    123, // quadOp
    136, // wavePrefixBitCount
    137, // attributeAtVertex
    138, // viewID
    221, // isHelperLane
];

/// `dx.op` codes whose result is the same in every lane of the wave, whatever the operands.
const WAVE_WIDE: &[i64] = &[
    112, // waveGetLaneCount
    113, // waveAnyTrue
    114, // waveAllTrue
    115, // waveActiveAllEqual
    116, // waveActiveBallot
    118, // waveReadLaneFirst
    119, // waveActiveOp
    120, // waveActiveBit
    135, // waveActiveCountBits
];

/// `waveReadLaneAt`: uniform where the lane read is.
const WAVE_READ_AT: i64 = 117;
/// `waveReadLaneFirst`.
const WAVE_READ_FIRST: u32 = 118;

/// Resource reads whose result is uniform where their operands are: they read memory every
/// lane sees the same, at a place (and level, or gradients) their operands give.
const READS: &[&str] = &[
    "dx.op.bufferLoad.",
    "dx.op.rawBufferLoad.",
    "dx.op.textureLoad.",
    "dx.op.sampleLevel.",
    "dx.op.sampleGrad.",
    "dx.op.sampleCmpLevelZero.",
    "dx.op.textureGather.",
];

/// The reads whose 32-bit elements go through a first-lane read where they are uniform (as
/// cool_fox measured them).
const FIRST_LANE: &[&str] = &[
    "dx.op.bufferLoad.",
    "dx.op.rawBufferLoad.",
    "dx.op.textureLoad.",
    "dx.op.sampleLevel.",
    "dx.op.textureGather.",
];

impl Module {
    /// The global pointer `p` points into (the global, or an element or cast of a pointer
    /// into it); `None` where that cannot be told (a select or join of pointers).
    fn base_global(&self, p: V) -> Option<u32> {
        match p {
            V::Global(g) => Some(g),
            V::Inst(i) => match &self.insts[i as usize].op {
                Op::Gep(_, base, _) | Op::Cast(_, base) => self.base_global(*base),
                _ => None,
            },
            _ => None,
        }
    }

    /// Per global: whether the module may change it (a store or an atomic through a pointer
    /// into it). Every global where a store's pointer cannot be followed to its global.
    fn written_globals(&self) -> Vec<bool> {
        let mut written = vec![false; self.globals.len()];
        for inst in &self.insts {
            let (Op::Store(p, _) | Op::AtomicRmw(_, p, _) | Op::CmpXchg(p, _, _)) = &inst.op else {
                continue;
            };
            match self.base_global(*p) {
                Some(g) => written[g as usize] = true,
                None => return vec![true; self.globals.len()],
            }
        }
        written
    }

    /// Whether pointer `p` points into one of the module's constant tables (a global with an
    /// initialiser that nothing stores to, or an element of one): memory no lane changes. A
    /// global with an initialiser that the program stores to (a lane's own variable, HLSL's
    /// `static`, as `LARP_LOOP_EXIT`'s flag) is not one: `written` ([`Self::written_globals`]).
    fn constant_place(&self, p: V, written: &[bool]) -> bool {
        self.base_global(p)
            .is_some_and(|g| self.globals[g as usize].init.is_some() && !written[g as usize])
    }

    /// Whether call `i` of function `f` (a body instruction) may give the lanes that run it
    /// together different values, with `varies` saying it of an operand.
    fn call_varies(&self, i: u32, f: u32, args: &[V], varies: impl Fn(V) -> bool) -> bool {
        match self.dx_code(i) {
            Some(code) if SOURCES.contains(&code) => return true,
            Some(code) if WAVE_WIDE.contains(&code) => return false,
            Some(WAVE_READ_AT) => return args.get(2).is_none_or(|&l| varies(l)),
            _ => {}
        }
        let func = &self.funcs[f as usize];
        match effect(func) {
            Effect::Pure => args.iter().any(|&a| varies(a)),
            Effect::Reads if READS.iter().any(|r| func.name.starts_with(r)) => {
                args.iter().any(|&a| varies(a))
            }
            _ => true,
        }
    }

    /// Per instruction: whether its value may differ between the lanes of a wave that run it
    /// together (see the module notes). Instructions of unreached blocks stay `false`.
    pub(super) fn varying(&self) -> Vec<bool> {
        let n = self.blocks.len();
        let count = self.insts.len();
        let everything = vec![true; count];
        if n == 0 {
            return everything;
        }
        let (rpo, preds, idom) = self.analyze();
        let written = self.written_globals();
        let mut order = vec![usize::MAX; n];
        for (k, &b) in rpo.iter().enumerate() {
            order[b] = k;
        }
        let dominates = |a: usize, mut b: usize| loop {
            if a == b {
                return true;
            }
            if b == 0 || idom[b] == usize::MAX {
                return false;
            }
            b = idom[b];
        };
        // Natural loops, one per header (all its back edges); a back edge to a block that does
        // not dominate it (a loop with two ways in) leaves every value varying.
        let mut by_header: HashMap<usize, usize> = HashMap::new();
        let mut loops: Vec<Vec<bool>> = Vec::new();
        for &b in &rpo {
            for &h in successors(self.blocks[b].term).iter() {
                if order[h] > order[b] {
                    continue;
                }
                if !dominates(h, b) {
                    return everything;
                }
                let l = *by_header.entry(h).or_insert_with(|| {
                    let mut body = vec![false; n];
                    body[h] = true;
                    loops.push(body);
                    loops.len() - 1
                });
                // (`h` is inside, so the walk never goes past it)
                let mut work = Vec::new();
                if !loops[l][b] {
                    loops[l][b] = true;
                    work.push(b);
                }
                while let Some(x) = work.pop() {
                    for &p in &preds[x] {
                        if !loops[l][p] {
                            loops[l][p] = true;
                            work.push(p);
                        }
                    }
                }
            }
        }
        let mut loops_of: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (l, body) in loops.iter().enumerate() {
            for b in (0..n).filter(|&b| body[b]) {
                loops_of[b].push(l);
            }
        }
        // Immediate post-dominators: the reversed graph from an exit (`n`) behind every
        // block that ends the program.
        let ipdom = {
            let mut back: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
            for &b in &rpo {
                let s = successors(self.blocks[b].term);
                if s.is_empty() {
                    back[n].push(b);
                }
                for &t in s.iter() {
                    back[t].push(b);
                }
            }
            idoms(&back, n)
        };
        let mut block_of = vec![usize::MAX; count];
        for &b in &rpo {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                block_of[i as usize] = b;
            }
        }

        let mut var = vec![false; count];
        let mut join = vec![false; n];
        let mut done = vec![false; n];
        let mut left = vec![false; loops.len()];
        // `v` read in block `at`: varying, defined in no reached block, or made in a loop its
        // lanes leave apart that `at` lies outside of
        let varies = |var: &[bool], left: &[bool], at: usize, v: V| -> bool {
            let V::Inst(i) = v else { return false };
            let d = block_of[i as usize];
            var[i as usize]
                || d == usize::MAX
                || loops_of[d].iter().any(|&l| left[l] && !loops[l][at])
        };
        let mut changed = true;
        while changed {
            changed = false;
            for &b in &rpo {
                for &i in &self.blocks[b].phis {
                    if var[i as usize] {
                        continue;
                    }
                    let Op::Phi(inc) = &self.insts[i as usize].op else {
                        continue;
                    };
                    // (the value as the phi's block sees it: one a loop left apart made is
                    // the lane's own there)
                    let v = inc.iter().any(|&(v, _)| varies(&var, &left, b, v))
                        || join[b] && inc.iter().any(|&(v, _)| v != inc[0].0);
                    if v {
                        var[i as usize] = true;
                        changed = true;
                    }
                }
                for &i in &self.blocks[b].body {
                    if var[i as usize] {
                        continue;
                    }
                    let operand = |v: V| varies(&var, &left, b, v);
                    let v = match &self.insts[i as usize].op {
                        Op::Load(p) => !self.constant_place(*p, &written) || operand(*p),
                        Op::AtomicRmw(..) | Op::CmpXchg(..) => true,
                        Op::Call(f, args) => self.call_varies(i, *f, args, operand),
                        op => {
                            let mut any = false;
                            super::for_each_operand(op, |v| any |= operand(v));
                            any
                        }
                    };
                    if v {
                        var[i as usize] = true;
                        changed = true;
                    }
                }
                let Some(Term::CondBr(c, t, f)) = self.blocks[b].term else {
                    continue;
                };
                if t == f || done[b] || !varies(&var, &left, b, c) {
                    continue;
                }
                done[b] = true;
                changed = true;
                // Where the two ways go before they meet (the branch again is the next
                // iteration's branch, not this one's), and the loops around the branch whose
                // header a way comes back to first: those lanes go on in the next iteration
                // while the others are still in this one, and may leave the loop in another.
                let stop = ipdom[b];
                let mut reach = vec![0u8; n];
                let mut around: Vec<usize> = Vec::new();
                for s in [t, f] {
                    let mut seen = vec![false; n];
                    let mut work = vec![s];
                    while let Some(x) = work.pop() {
                        if x != stop
                            && let Some(&l) = by_header.get(&x)
                            && loops[l][b]
                            && !around.contains(&l)
                        {
                            around.push(l);
                        }
                        if x == b || seen[x] {
                            continue;
                        }
                        seen[x] = true;
                        reach[x] += 1;
                        if x != stop {
                            work.extend(successors(self.blocks[x].term).iter().copied());
                        }
                    }
                }
                for x in 0..n {
                    if reach[x] > 1 {
                        join[x] = true;
                    }
                }
                // (a loop is left apart where a way leaves it, at once or behind a uniform
                // branch only some lanes take, or comes back to its header)
                for &l in &loops_of[b] {
                    if left[l]
                        || !around.contains(&l) && !(0..n).any(|x| reach[x] > 0 && !loops[l][x])
                    {
                        continue;
                    }
                    left[l] = true;
                    for x in (0..n).filter(|&x| loops[l][x]) {
                        for &s in successors(self.blocks[x].term).iter() {
                            if !loops[l][s] {
                                join[s] = true;
                            }
                        }
                    }
                }
            }
        }
        var
    }

    /// `LARP_UNIFORM_LOADS`: each 32-bit element (`f32` or `i32`) a read of [`FIRST_LANE`]
    /// gives at a uniform place ([`Self::varying`]) goes through `WaveReadLaneFirst` right
    /// after it is taken from the read, and everything that read it reads the first lane's.
    /// The number of first-lane reads made.
    pub(crate) fn first_lane_loads(&mut self) -> usize {
        let var = self.varying();
        let (f32t, i32t) = (self.float(), self.int(32));
        let (rpo, _, _) = self.analyze();
        let read = |m: &Module, v: V| -> bool {
            let V::Inst(c) = v else { return false };
            let Op::Call(f, _) = &m.insts[c as usize].op else {
                return false;
            };
            let name = &m.funcs[*f as usize].name;
            !var[c as usize] && FIRST_LANE.iter().any(|r| name.starts_with(r))
        };
        let mut made: Vec<(usize, u32)> = Vec::new();
        for &b in &rpo {
            for &i in &self.blocks[b].body {
                let Op::Extract(agg, _) = self.insts[i as usize].op else {
                    continue;
                };
                let ty = self.insts[i as usize].ty;
                if (ty == f32t || ty == i32t) && read(self, agg) {
                    made.push((b, i));
                }
            }
        }
        if made.is_empty() {
            return 0;
        }
        let code = self.i32(WAVE_READ_FIRST);
        let mut repl: HashMap<u32, V> = HashMap::new();
        let mut blocks: Vec<usize> = Vec::new();
        for &(b, i) in &made {
            let ty = self.insts[i as usize].ty;
            let name = if ty == f32t {
                "waveReadLaneFirst.f32"
            } else {
                "waveReadLaneFirst.i32"
            };
            let f = self.dx_func(name, Attr::NoUnwind, ty, &[ty]);
            let r = self.insts.len() as u32;
            self.insts.push(super::Inst {
                ty,
                op: Op::Call(f, vec![code, V::Inst(i)]),
            });
            repl.insert(i, V::Inst(r));
            blocks.push(b);
        }
        // (each right after its element)
        blocks.dedup();
        for b in blocks {
            let body = std::mem::take(&mut self.blocks[b].body);
            let mut out = Vec::with_capacity(body.len());
            for i in body {
                out.push(i);
                if let Some(&V::Inst(r)) = repl.get(&i) {
                    out.push(r);
                }
            }
            self.blocks[b].body = out;
        }
        // (every reader but the first-lane reads themselves, the last instructions made)
        let fresh = self.insts.len() - made.len();
        for inst in &mut self.insts[..fresh] {
            map_operands(&mut inst.op, |v| {
                if let V::Inst(x) = *v
                    && let Some(&r) = repl.get(&x)
                {
                    *v = r;
                }
            });
        }
        for blk in &mut self.blocks {
            if let Some(Term::CondBr(V::Inst(x), t, f)) = blk.term
                && let Some(&r) = repl.get(&x)
            {
                blk.term = Some(Term::CondBr(r, t, f));
            }
        }
        made.len()
    }
}
