//! Clean-up of a finished module before it is written: the lowering emits
//! one instruction after another as the console code names them, and
//! nothing stands between it and the driver's compiler. Every pass here is
//! exact: the module computes the same values and has the same effects for
//! every input.
//!
//! - [`DEAD`]: instructions without an effect whose result nothing reads
//!   are left out (the lowering computes every dword of every register a
//!   console instruction writes; a guarded write reads the register's old
//!   value whether anything reads the new one or not).
//! - [`FOLD`]: integer arithmetic on constants is done here, and identities
//!   (`x + 0`, `x & -1`, a select between a value and itself, a cast there
//!   and back, a join of one value) give their operand. Float arithmetic is
//!   left alone: `x + 0.0` and `x * 1.0` are not `x` for every `x`.
//! - [`REUSE`]: an instruction without an effect whose operands are those
//!   of an earlier one that every path to it has run gives that one's
//!   result (a descriptor handle made again in each block, an index clamped
//!   again, a register read as a float again).
//! - [`FACTS`]: in the blocks only one side of a branch leads to, the
//!   branch's condition is that side's constant, and so is what the
//!   condition was made of (both terms of an `and` that held, the opposite
//!   comparison). The lowering branches on a lane's condition and then
//!   guards each instruction behind the branch with the same condition.
//! - [`LOADS`]: within a block, a read of the same place as an earlier read
//!   gives that one's result while no store, atomic, barrier or other call
//!   with an effect stands between them (another thread's unsynchronised
//!   store may fall between any two reads or before both: the title's code
//!   cannot tell which).
//! - [`FIXED`]: a read of a buffer the program cannot change gives the
//!   result of the same read in a block above it (one every path to it has
//!   run), as a value without an effect does: in a program that stores to
//!   no buffer, every buffer read; in any program, the reads of the host's
//!   own tables (the lists of view slots, the views' shifts and strides).
//!   The handles and bounds made from a slot so read are then one value
//!   for [`REUSE`]. A read whose first place is inside a branch or a loop
//!   stays there. Not by the view's kind alone: a program can hold a
//!   writable view of memory its read-only views lie in (one of the whole
//!   graphics heap, where its constants are).
//! - [`HOIST`] (opt-in): compute a uniform heap handle and its annotation at
//!   a common dominator or outside a loop. The index uses only constants or
//!   proven uniform host user data and safe integer operations. The target
//!   already reaches an equivalent handle on every path.
//!
//! Which passes run is `emit::shader_opt()` (`LARP_SHADER_OPT`), part of
//! the translation and so of the shader cache's key.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};

mod amd_branches;
mod licm;
use amd_branches::AmdBranches;

use super::{
    Attr, Bin, Cast, Const, Func, MdDef, Module, Op, Term, Ty, TypeDef, V, for_each_operand, pred,
    successors,
};
use crate::emit::shader::{ROOT_CBV_SPACE, SLOT_SHIFTS, SLOT_STRIDES, SLOT_TABLES, USER_DATA_SPACE};

/// Dead-code elimination.
pub const DEAD: u32 = 1;
/// Constants folded, identities removed.
pub const FOLD: u32 = 2;
/// One instruction for one value.
pub const REUSE: u32 = 4;
/// What a branch taken says about its condition.
pub const FACTS: u32 = 8;
/// One read for one place within a block, while nothing is stored.
pub const LOADS: u32 = 16;
/// One read for one place of a buffer the program cannot change, over the
/// blocks above it.
pub const FIXED: u32 = 64;
/// Not a pass over the module: the lowering of a first-lane read in a
/// wave64 program run as two host waves skips the exchange that asks which
/// half has a lane where every lane is in EXEC (`lower.rs`,
/// `v_readfirstlane_b32`).
pub const FIRST: u32 = 32;
/// Invariant uniform descriptor heap handles.
pub const HOIST: u32 = 128;
/// Darner loop invariants involving pure values.
pub const LICM: u32 = 256;
/// The passes over the module.
pub const MODULE: u32 = DEAD | FOLD | REUSE | FACTS | LOADS | FIXED | HOIST | LICM;
/// Every pass.
pub const ALL: u32 = MODULE | FIRST;

/// [`Module::heap_index_kinds`]: the index of a heap handle that is not marked non-uniform.
const UNIFORM_INDEX: u8 = 1;
/// [`Module::heap_index_kinds`]: the index of a heap handle marked non-uniform.
const NON_UNIFORM_INDEX: u8 = 2;

/// What the instructions a module writes use, of the features a shader
/// declares by flag (the validator's "flags must match usage").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Usage {
    /// A wave or quad operation.
    pub wave_ops: bool,
    /// A 64-bit integer, as a result or an operand.
    pub int64: bool,
    /// A typed load of several components from a UAV.
    pub typed_uav_loads: bool,
    /// A handle from the view heap.
    pub heap_views: bool,
    /// A handle from the sampler heap.
    pub heap_samplers: bool,
    /// A 64-bit atomic.
    pub atomic64: bool,
}

/// What makes two instructions without an effect the same value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key<Operands = Vec<V>> {
    Bin(u8, V, V),
    Cast(u8, Ty, V),
    Cmp(u8, V, V),
    Select(V, V, V),
    Extract(V, u32),
    Call(u32, Operands),
    Gep(Ty, V, Operands),
    Load(V),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ExprEntry {
    hash: u64,
    inst: u32,
}

impl ExprEntry {
    const EMPTY: Self = Self { hash: 0, inst: u32::MAX };

    fn home(self, mask: usize) -> usize {
        ((self.hash ^ (self.hash >> 32)) as usize) & mask
    }
}

/// Indexes instructions by expression without owning their operands. The
/// known table removes entries when leaving a dominator subtree. The local
/// read table records occupied slots to clear only those slots on a write.
#[derive(Default)]
struct ExprTable<const LOCAL: bool> {
    slots: Vec<ExprEntry>,
    occupied: Vec<usize>,
    len: usize,
}

impl<const LOCAL: bool> ExprTable<LOCAL> {
    fn grow(&mut self) {
        let capacity = (self.slots.len() * 2).max(64);
        let previous = std::mem::replace(&mut self.slots, vec![ExprEntry::EMPTY; capacity]);
        let mask = capacity - 1;
        self.occupied.clear();
        for entry in previous.into_iter().filter(|&entry| entry != ExprEntry::EMPTY) {
            let mut i = entry.home(mask);
            while self.slots[i] != ExprEntry::EMPTY {
                i = (i + 1) & mask;
            }
            self.slots[i] = entry;
            if LOCAL {
                self.occupied.push(i);
            }
        }
    }

    fn find_or_insert(&mut self, module: &Module, entry: ExprEntry, key: &Key<&[V]>) -> Option<V> {
        if self.len * 2 >= self.slots.len() {
            self.grow();
        }
        let mask = self.slots.len() - 1;
        let mut i = entry.home(mask);
        loop {
            let other = self.slots[i];
            if other == ExprEntry::EMPTY {
                self.slots[i] = entry;
                self.len += 1;
                if LOCAL {
                    self.occupied.push(i);
                }
                return None;
            }
            if other.hash == entry.hash && module.key(other.inst).as_ref() == Some(key) {
                return Some(V::Inst(other.inst));
            }
            i = (i + 1) & mask;
        }
    }
}

impl ExprTable<true> {
    fn clear(&mut self) {
        for i in self.occupied.drain(..) {
            self.slots[i] = ExprEntry::EMPTY;
        }
        self.len = 0;
    }
}

impl ExprTable<false> {
    fn remove(&mut self, entry: ExprEntry) {
        let mask = self.slots.len() - 1;
        let mut hole = entry.home(mask);
        while self.slots[hole] != entry {
            assert!(self.slots[hole] != ExprEntry::EMPTY, "expression trail entry missing");
            hole = (hole + 1) & mask;
        }
        self.len -= 1;
        // Keep every displaced entry reachable from its original probe slot.
        let mut i = (hole + 1) & mask;
        while self.slots[i] != ExprEntry::EMPTY {
            let other = self.slots[i];
            let home = other.home(mask);
            if (hole.wrapping_sub(home) & mask) < (i.wrapping_sub(home) & mask) {
                self.slots[hole] = other;
                hole = i;
            }
            i = (i + 1) & mask;
        }
        self.slots[hole] = ExprEntry::EMPTY;
    }
}

#[derive(Default)]
struct ExprScratch {
    hash: RandomState,
    known: ExprTable<false>,
    read: ExprTable<true>,
    trail: Vec<ExprEntry>,
}

/// The blocks reached from the entry, each after the blocks that dominate
/// it, and each block's children in the dominator tree.
struct Tree {
    order: Vec<usize>,
    children: Vec<Vec<usize>>,
    /// Per block: the reached blocks that branch to it, once per edge.
    preds: Vec<Vec<usize>>,
    idom: Vec<usize>,
}

impl Tree {
    fn dominates(&self, parent: usize, mut block: usize) -> bool {
        while block != parent {
            let next = self.idom[block];
            if next == block || next == usize::MAX {
                return false;
            }
            block = next;
        }
        true
    }

    fn common_dominator(&self, mut a: usize, mut b: usize, depth: &[usize]) -> usize {
        while a != b {
            if depth[a] >= depth[b] {
                a = self.idom[a];
            } else {
                b = self.idom[b];
            }
        }
        a
    }
}

#[derive(Clone, Copy)]
struct UniformIndex {
    representative: V,
    /// Deepest block supplying a fixed operand for this expression.
    after: usize,
    movable: bool,
}

struct HeapHandle {
    block: usize,
    make: u32,
    annotation: u32,
    after: usize,
}

/// Canonical key for comparing the same values in either order. Reorder
/// equal/greater/less outcomes without changing how NaNs are handled.
fn canonical_cmp(p: u8, a: V, b: V) -> (u8, V, V) {
    if a <= b {
        return (p, a, b);
    }
    let reversed = match p {
        0..=15 => (p & 0b1001) | ((p & 0b0010) << 1) | ((p & 0b0100) >> 1),
        pred::EQ | pred::NE => p,
        pred::IUGT => pred::IULT,
        pred::IUGE => pred::IULE,
        pred::IULT => pred::IUGT,
        pred::IULE => pred::IUGE,
        pred::SGT => pred::SLT,
        pred::SGE => pred::SLE,
        pred::SLT => pred::SGT,
        pred::SLE => pred::SGE,
        _ => return (p, a, b),
    };
    (reversed, b, a)
}

#[cfg(test)]
#[test]
fn canonical_comparisons_preserve_ordered_and_unordered_outcomes() {
    let lhs = V::Inst(1);
    let rhs = V::Inst(0);
    for p in 0..=15u8 {
        let (flipped, l, r) = canonical_cmp(p, lhs, rhs);
        assert_eq!((l, r), (rhs, lhs));
        for (old, new) in [(1, 1), (2, 4), (4, 2), (8, 8)] {
            assert_eq!(p & old != 0, flipped & new != 0);
        }
        assert_eq!(canonical_cmp(flipped, l, r), (flipped, l, r));
    }
    assert_eq!(canonical_cmp(pred::SGT, lhs, rhs), (pred::SLT, rhs, lhs));
    assert_eq!(canonical_cmp(pred::IULT, lhs, rhs), (pred::IUGT, rhs, lhs));
    assert_ne!(canonical_cmp(pred::SGT, lhs, rhs), canonical_cmp(pred::IUGT, lhs, rhs));
}

/// The comparison that holds exactly when `p` does not (floats 0-15,
/// integers 32-41).
fn opposite(p: u8) -> u8 {
    match p {
        0..=15 => 15 - p,
        pred::EQ => pred::NE,
        pred::NE => pred::EQ,
        pred::IUGT => pred::IULE,
        pred::IULE => pred::IUGT,
        pred::IUGE => pred::IULT,
        pred::IULT => pred::IUGE,
        pred::SGT => pred::SLE,
        pred::SLE => pred::SGT,
        pred::SGE => pred::SLT,
        _ => pred::SGE,
    }
}

/// What holds in the block being walked: values that are a known bit there,
/// and comparisons (by their operands) with a known outcome.
#[derive(Default)]
struct Facts {
    bits: Vec<u8>,
    compares: HashMap<(u8, V, V), bool>,
    trail: Vec<Fact>,
}

enum Fact {
    Bit(usize),
    Compare((u8, V, V)),
}

impl Facts {
    fn bit(&self, v: V) -> Option<bool> {
        let V::Inst(i) = v else { return None };
        match self.bits.get(i as usize) {
            Some(1) => Some(false),
            Some(2) => Some(true),
            _ => None,
        }
    }

    fn forget(&mut self, mark: usize) {
        for fact in self.trail.drain(mark..).rev() {
            match fact {
                Fact::Bit(i) => self.bits[i] = 0,
                Fact::Compare(key) => {
                    self.compares.remove(&key);
                }
            }
        }
    }
}

fn mask(bits: u32) -> u64 {
    if bits >= 64 { !0 } else { (1 << bits) - 1 }
}

/// `x` of `bits` bits as a signed number.
fn signed(bits: u32, x: u64) -> i64 {
    if bits < 64 && x >> (bits - 1) & 1 != 0 {
        (x | !mask(bits)) as i64
    } else {
        x as i64
    }
}

/// What `v` stands for after the replacements so far.
fn resolve(repl: &[Option<V>], mut v: V) -> V {
    while let V::Inst(i) = v {
        match repl[i as usize] {
            Some(r) => v = r,
            None => break,
        }
    }
    v
}

/// Replaces every value `op` reads by `f` of it.
fn map_operands(op: &mut Op, mut f: impl FnMut(V) -> V) {
    match op {
        Op::Bin(_, a, b) | Op::Cmp(_, a, b) | Op::Store(a, b) | Op::AtomicRmw(_, a, b) => {
            *a = f(*a);
            *b = f(*b);
        }
        Op::Cast(_, v) | Op::Extract(v, _) | Op::Load(v) => *v = f(*v),
        Op::Select(a, b, c) | Op::CmpXchg(a, b, c) => {
            *a = f(*a);
            *b = f(*b);
            *c = f(*c);
        }
        Op::Call(_, args) => args.iter_mut().for_each(|a| *a = f(*a)),
        Op::Phi(inc) => inc.iter_mut().for_each(|x| x.0 = f(x.0)),
        Op::Gep(_, p, idx) => {
            *p = f(*p);
            idx.iter_mut().for_each(|i| *i = f(*i));
        }
    }
}

/// What a call does besides returning its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Effect {
    /// Nothing, and the result depends on the arguments alone for the whole
    /// run of the shader (arithmetic, handles, inputs, constant buffers,
    /// resource sizes).
    Pure,
    /// Nothing, but the result depends on memory a store may change
    /// (buffer and texture reads).
    Reads,
    /// Nothing, but the result depends on which lanes run the instruction
    /// (wave and quad operations).
    Lanes,
    /// Stores, atomics, barriers, outputs, discards: always kept.
    Writes,
}

pub(super) fn effect(f: &Func) -> Effect {
    let name = f.name.strip_prefix("dx.op.").unwrap_or(&f.name);
    match f.attr {
        Some(Attr::ReadNone) => Effect::Pure,
        // A shader cannot write a constant buffer or resize a resource.
        Some(Attr::ReadOnly)
            if name.starts_with("cbufferLoadLegacy") || name.starts_with("getDimensions") =>
        {
            Effect::Pure
        }
        Some(Attr::ReadOnly) if name.starts_with("wave") => Effect::Lanes,
        Some(Attr::ReadOnly) => Effect::Reads,
        // Declared with the attribute of calls that have effects, and have
        // none: they read the other lanes' values.
        _ if name.starts_with("wave") || name.starts_with("quad") => Effect::Lanes,
        _ => Effect::Writes,
    }
}

impl Module {
    /// Runs the clean-up passes named in `passes` ([`ALL`]: every one).
    pub(crate) fn optimise(&mut self, passes: u32) {
        // `LARP_AMD_BRANCHES=1` (off): two Radeon programs' workarounds.
        let branches = AmdBranches::for_shader(
            amd_branches::asked() && crate::emit::lower::host_is_amd(),
            crate::emit::by_hash::current_hash(),
        );
        self.optimise_with_branches(passes, branches);
    }

    fn optimise_with_branches(&mut self, passes: u32, branches: AmdBranches) {
        let mut ped_search = branches == AmdBranches::Skinning && passes & FACTS != 0;
        let effects = (passes & (REUSE | LOADS | FIXED | DEAD) != 0).then(|| self.effects());
        let effects = effects.as_deref().unwrap_or_default();
        let mut expr = ExprScratch::default();
        let mut dead_clean = false;
        if passes & (FOLD | REUSE | FACTS | LOADS | FIXED) != 0 {
            // Values merged in one round can make two joins the same in
            // the next (a loop's registers that only go round), and a
            // branch that goes one way leaves blocks with one way in.
            // The dominator tree only reads the blocks' targets, which only `prune` and
            // `simplify_cfg` change: one tree serves every round until either does.
            let mut tree = None;
            for _ in 0..4 {
                let mut changed = self.merge(passes, effects, &mut expr, &mut tree);
                if ped_search && self.fold_ped_search() {
                    ped_search = false;
                    changed = true;
                    tree = None;
                }
                let mut reached = None;
                if passes & FOLD != 0 {
                    changed |= self.retype_float_phis();
                    let pruned = self.prune();
                    changed |= pruned;
                    if branches == AmdBranches::Classifier && self.branch_on_plain_conditions() {
                        changed = true;
                        tree = None;
                    }
                    if changed {
                        dead_clean = false;
                    }
                    if passes & DEAD != 0 && !dead_clean {
                        // Drop dead ALU and unread phis first so dead diamonds
                        // become empty trampolines for `simplify_cfg`.
                        reached = Some(self.drop_dead_insts(effects));
                        dead_clean = true;
                    }
                    let fold_diamonds = passes & (DEAD | FIXED) == (DEAD | FIXED);
                    let simplified = self.simplify_cfg(reached, fold_diamonds);
                    if simplified {
                        dead_clean = false;
                    }
                    if pruned || simplified {
                        tree = None;
                    }
                    changed |= simplified;
                } else if changed {
                    dead_clean = false;
                }
                if !changed {
                    break;
                }
            }
        }
        // Do this after the established passes expose common index inputs.
        // A final REUSE walk merges the copies now in a shared block.
        if passes & HOIST != 0 && self.hoist_handles() && passes & REUSE != 0 {
            self.merge(REUSE, effects, &mut expr, &mut None);
            dead_clean = false;
        }
        if passes & LICM != 0 && self.lift_loop_invariants() {
            if passes & REUSE != 0 {
                self.merge(REUSE, effects, &mut expr, &mut None);
            }
            dead_clean = false;
        }
        if passes & DEAD != 0 {
            if !dead_clean {
                self.drop_dead_insts(effects);
            }
            self.drop_unused_functions();
            self.drop_unused_tables();
        }
    }

    /// Per function: what a call of it does.
    pub(super) fn effects(&self) -> Vec<Effect> {
        self.funcs.iter().map(effect).collect()
    }

    /// The blocks reached from the entry.
    pub(super) fn reached(&self) -> Vec<bool> {
        let mut seen = vec![false; self.blocks.len()];
        if self.blocks.is_empty() {
            return seen;
        }
        let mut stack = vec![0usize];
        seen[0] = true;
        while let Some(b) = stack.pop() {
            for &s in successors(self.blocks[b].term).iter() {
                if !seen[s] {
                    seen[s] = true;
                    stack.push(s);
                }
            }
        }
        seen
    }

    fn dominator_tree(&self) -> Tree {
        let n = self.blocks.len();
        let succs = |b: usize| successors(self.blocks[b].term);
        // Reverse postorder, as `write` lays the blocks out.
        let mut seen = vec![false; n];
        let mut post = Vec::new();
        let mut stack = vec![(0usize, 0usize)];
        seen[0] = true;
        while let Some(top) = stack.last_mut() {
            let (b, k) = *top;
            top.1 += 1;
            match succs(b).get(k) {
                Some(&s) if !seen[s] => {
                    seen[s] = true;
                    stack.push((s, 0));
                }
                Some(_) => {}
                None => {
                    post.push(b);
                    stack.pop();
                }
            }
        }
        post.reverse();
        let order = post;
        let mut number = vec![usize::MAX; n];
        for (k, &b) in order.iter().enumerate() {
            number[b] = k;
        }
        let mut preds = vec![Vec::new(); n];
        for &b in &order {
            for &s in succs(b).iter() {
                preds[s].push(b);
            }
        }
        // Immediate dominators (Cooper, Harvey and Kennedy's iteration).
        let mut idom = vec![usize::MAX; n];
        idom[0] = 0;
        let mut changed = true;
        while changed {
            changed = false;
            for &b in &order[1..] {
                let mut new = usize::MAX;
                for &p in &preds[b] {
                    if idom[p] == usize::MAX {
                        continue;
                    }
                    if new == usize::MAX {
                        new = p;
                        continue;
                    }
                    let (mut x, mut y) = (p, new);
                    while x != y {
                        while number[x] > number[y] {
                            x = idom[x];
                        }
                        while number[y] > number[x] {
                            y = idom[y];
                        }
                    }
                    new = x;
                }
                if idom[b] != new {
                    idom[b] = new;
                    changed = true;
                }
            }
        }
        let mut children = vec![Vec::new(); n];
        for &b in &order[1..] {
            children[idom[b]].push(b);
        }
        Tree {
            order,
            children,
            preds,
            idom,
        }
    }

    /// Notes that `v` (an i1) is `holds` in the block being walked, and what
    /// follows from it for the values `v` was made of.
    fn learn(&self, v: V, holds: bool, facts: &mut Facts, depth: u32) {
        let V::Inst(i) = v else { return };
        let at = i as usize;
        if facts.bits.is_empty() {
            facts.bits.resize(self.insts.len(), 0);
        }
        if facts.bits[at] != 0 {
            return;
        }
        facts.bits[at] = if holds { 2 } else { 1 };
        facts.trail.push(Fact::Bit(at));
        if depth == 0 {
            return;
        }
        match self.insts[i as usize].op {
            // Both terms of an `and` that holds hold; neither of an `or`
            // that does not.
            Op::Bin(Bin::And, a, b) if holds => {
                self.learn(a, true, facts, depth - 1);
                self.learn(b, true, facts, depth - 1);
            }
            Op::Bin(Bin::Or, a, b) if !holds => {
                self.learn(a, false, facts, depth - 1);
                self.learn(b, false, facts, depth - 1);
            }
            Op::Bin(Bin::Xor, a, b) => {
                let (x, k) = match (self.int_k(a), self.int_k(b)) {
                    (None, Some((1, k))) => (a, k),
                    (Some((1, k)), None) => (b, k),
                    _ => return,
                };
                self.learn(x, holds != (k != 0), facts, depth - 1);
            }
            Op::Cmp(p, a, b) => {
                for (key, result) in [
                    (canonical_cmp(p, a, b), holds),
                    (canonical_cmp(opposite(p), a, b), !holds),
                ] {
                    if let std::collections::hash_map::Entry::Vacant(e) = facts.compares.entry(key) {
                        e.insert(result);
                        facts.trail.push(Fact::Compare(key));
                    }
                }
            }
            _ => {}
        }
    }

    fn int_bits(&self, ty: Ty) -> Option<u32> {
        match self.types[ty.0 as usize] {
            TypeDef::Int(bits) => Some(bits),
            _ => None,
        }
    }

    /// Whether constant `v` (`from -> to`) can be bitcast without emitting an instruction.
    fn can_const_bitcast(&self, v: V, from: Ty, to: Ty) -> bool {
        let V::Const(c) = v else { return false };
        let Some(to_ty) = self.types.get(to.0 as usize) else {
            return false;
        };
        let to_float = matches!(to_ty, TypeDef::Float);
        match self.consts.get(c as usize).map(|(_, k)| k) {
            Some(Const::Int(bits)) if to_float && self.int_bits(from) == Some(32) => {
                let b32 = *bits as u32;
                !((b32 & 0x7fc0_0000) == 0x7f80_0000 && (b32 & 0x003f_ffff) != 0)
            }
            Some(Const::Float(_)) if self.int_bits(to) == Some(32) => true,
            Some(Const::Undef) => true,
            _ => false,
        }
    }

    /// Whether `v` (`from -> to`) can be reinterpreted without emitting a bitcast instruction.
    fn can_free_bitcast(&self, v: V, from: Ty, to: Ty) -> bool {
        if let V::Inst(j) = v
            && let Op::Cast(Cast::Bitcast, z) = self.insts[j as usize].op
            && self.type_of(z) == to
        {
            return true;
        }
        self.can_const_bitcast(v, from, to)
    }

    /// Constant bitcast `from -> to` without emitting an instruction,
    /// rejecting signaling-NaN integer bit patterns into `f32`.
    fn const_bitcast(&mut self, v: V, from: Ty, to: Ty) -> Option<V> {
        let V::Const(c) = v else { return None };
        let to_float = matches!(self.types.get(to.0 as usize)?, TypeDef::Float);
        match self.consts.get(c as usize)?.1 {
            Const::Int(bits) if to_float && self.int_bits(from) == Some(32) => {
                let b32 = bits as u32;
                if (b32 & 0x7fc0_0000) == 0x7f80_0000 && (b32 & 0x003f_ffff) != 0 {
                    return None;
                }
                Some(self.f32(b32))
            }
            Const::Float(bits) if self.int_bits(to) == Some(32) => {
                Some(self.int_const(to, i64::from(bits as i32)))
            }
            Const::Undef => Some(self.undef(to)),
            _ => None,
        }
    }

    /// Reinterprets `v` (`from -> to`) for free when `v` is an inverse bitcast
    /// from `to` or a bitcastable constant.
    fn free_bitcast(&mut self, v: V, from: Ty, to: Ty) -> Option<V> {
        if let V::Inst(j) = v
            && let Op::Cast(Cast::Bitcast, z) = self.insts[j as usize].op
            && self.type_of(z) == to
        {
            return Some(z);
        }
        self.const_bitcast(v, from, to)
    }

    /// An integer constant's width and value (the bits of that width).
    fn int_k(&self, v: V) -> Option<(u32, u64)> {
        let V::Const(i) = v else { return None };
        let (ty, Const::Int(x)) = &self.consts[i as usize] else {
            return None;
        };
        let bits = self.int_bits(*ty)?;
        Some((bits, *x as u64 & mask(bits)))
    }

    /// The constant `x` of the integer type `ty`, kept sign-extended as
    /// [`Module::i32`] and [`Module::bool`] keep theirs.
    fn k(&mut self, ty: Ty, bits: u32, x: u64) -> V {
        self.int_const(ty, signed(bits, x & mask(bits)))
    }

    fn negated_bit(&self, v: V) -> Option<V> {
        let V::Inst(i) = v else { return None };
        let Op::Bin(Bin::Xor, a, b) = self.insts[i as usize].op else { return None };
        if self.int_k(a) == Some((1, 1)) {
            Some(b)
        } else if self.int_k(b) == Some((1, 1)) {
            Some(a)
        } else {
            None
        }
    }

    fn umin_operands(&self, v: V) -> Option<(V, V)> {
        let [opcode, a, b] = self.call_args(v, "dx.op.binary.i32")? else { return None };
        (self.int_k(*opcode) == Some((32, 40))).then_some((*a, *b))
    }

    /// Fold constant unsigned minima or keep the tighter of two literal
    /// bounds. This needs no range assumption about a dynamic heap offset.
    fn simplify_umin(&mut self, i: u32, changed: &mut bool) -> Option<V> {
        let (a, b) = self.umin_operands(V::Inst(i))?;
        let (input, bound, operand) = match (self.int_k(a), self.int_k(b)) {
            (Some((32, x)), Some((32, y))) => return Some(self.i32(x.min(y) as u32)),
            (None, Some((32, k))) => (a, k, 1),
            (Some((32, k)), None) => (b, k, 2),
            _ => return None,
        };
        let (x, y) = self.umin_operands(input)?;
        let (base, inner_bound) = match (self.int_k(x), self.int_k(y)) {
            (None, Some((32, k))) => (x, k),
            (Some((32, k)), None) => (y, k),
            _ => return None,
        };
        if inner_bound <= bound {
            return Some(input);
        }
        if let Op::Call(_, args) = &mut self.insts[i as usize].op {
            args[operand] = base;
            *changed = true;
        }
        None
    }

    /// The value instruction `i` is known to have without it, if any: a
    /// constant or an earlier value. May instead give `i` simpler operands
    /// (`changed` says so).
    fn simplify(&mut self, i: u32, changed: &mut bool) -> Option<V> {
        let ty = self.insts[i as usize].ty;
        match self.insts[i as usize].op {
            Op::Bin(op, a, b) => {
                // Floats: `x + 0.0`, `x * 1.0` and the like are not `x` for
                // every `x` (a negative zero, a signalling NaN).
                let bits = self.int_bits(ty)?;
                let (ka, kb) = (self.int_k(a).map(|k| k.1), self.int_k(b).map(|k| k.1));
                let all = mask(bits);
                if let (Some(x), Some(y)) = (ka, kb) {
                    // A shift by the width or more and a division by zero
                    // have no defined result: left as they are.
                    let amount = u32::try_from(y).ok().filter(|&y| y < bits);
                    let r = match op {
                        Bin::Add => x.wrapping_add(y),
                        Bin::Sub => x.wrapping_sub(y),
                        Bin::Mul => x.wrapping_mul(y),
                        Bin::And => x & y,
                        Bin::Or => x | y,
                        Bin::Xor => x ^ y,
                        Bin::Shl => x << amount?,
                        Bin::LShr => x >> amount?,
                        Bin::AShr => (signed(bits, x) >> amount?) as u64,
                        Bin::UDiv if y != 0 => x / y,
                        Bin::URem if y != 0 => x % y,
                        _ => return None,
                    };
                    return Some(self.k(ty, bits, r));
                }
                match (op, ka, kb) {
                    (
                        Bin::Add | Bin::Sub | Bin::Or | Bin::Xor | Bin::Shl | Bin::LShr | Bin::AShr,
                        _,
                        Some(0),
                    ) => Some(a),
                    (Bin::Add | Bin::Or | Bin::Xor, Some(0), _) => Some(b),
                    (Bin::Mul | Bin::UDiv, _, Some(1)) => Some(a),
                    (Bin::Mul, Some(1), _) => Some(b),
                    (Bin::Mul | Bin::And, _, Some(0)) => Some(b),
                    (Bin::Mul | Bin::And, Some(0), _) => Some(a),
                    (Bin::And, _, Some(m)) if m == all => Some(a),
                    (Bin::And, Some(m), _) if m == all => Some(b),
                    (Bin::Or, _, Some(m)) if m == all => Some(b),
                    (Bin::Or, Some(m), _) if m == all => Some(a),
                    (Bin::And | Bin::Or, _, _) if a == b => Some(a),
                    _ => None,
                }
            }
            Op::Cmp(p, a, b) if p <= pred::TRUE => {
                // Two float constants compare one way (`v_mul_legacy` asks
                // whether its constant factor is zero).
                let (V::Const(x), V::Const(y)) = (a, b) else {
                    return None;
                };
                let (Const::Float(x), Const::Float(y)) =
                    (&self.consts[x as usize].1, &self.consts[y as usize].1)
                else {
                    return None;
                };
                let (x, y) = (f32::from_bits(*x), f32::from_bits(*y));
                let unordered = x.is_nan() || y.is_nan();
                // Bits 0-2 of a predicate: equal, greater, less; bit 3:
                // or unordered.
                let holds = if unordered {
                    p & 8 != 0
                } else {
                    (p & 1 != 0 && x == y) || (p & 2 != 0 && x > y) || (p & 4 != 0 && x < y)
                };
                Some(self.bool(holds))
            }
            Op::Cmp(p, a, b) => {
                if !(pred::EQ..=pred::SLE).contains(&p) {
                    return None;
                }
                let holds = |x: u64, y: u64, bits: u32| {
                    let (sx, sy) = (signed(bits, x), signed(bits, y));
                    match p {
                        pred::EQ => x == y,
                        pred::NE => x != y,
                        pred::IUGT => x > y,
                        pred::IUGE => x >= y,
                        pred::IULT => x < y,
                        pred::IULE => x <= y,
                        pred::SGT => sx > sy,
                        pred::SGE => sx >= sy,
                        pred::SLT => sx < sy,
                        _ => sx <= sy,
                    }
                };
                if let (Some((bits, x)), Some((_, y))) = (self.int_k(a), self.int_k(b)) {
                    return Some(self.bool(holds(x, y, bits)));
                }
                if a == b {
                    return Some(self.bool(holds(0, 0, 32)));
                }
                // A bit widened and tested again is the bit.
                if p == pred::NE
                    && self.int_k(b).is_some_and(|k| k.1 == 0)
                    && let V::Inst(z) = a
                    && let Op::Cast(Cast::ZExt, x) = self.insts[z as usize].op
                    && self.type_of(x) == ty
                {
                    return Some(x);
                }
                None
            }
            Op::Select(mut c, mut t, mut f) => {
                let mut inner = false;
                while let Some(positive) = self.negated_bit(c) {
                    c = positive;
                    std::mem::swap(&mut t, &mut f);
                    inner = true;
                }
                if let Some((_, c)) = self.int_k(c) {
                    return Some(if c != 0 { t } else { f });
                }
                // Under the same condition an inner select is one of its
                // operands (two guarded writes of one register in a row).
                while let V::Inst(x) = t
                    && let Op::Select(c2, t2, _) = self.insts[x as usize].op
                    && c2 == c
                {
                    (t, inner) = (t2, true);
                }
                while let V::Inst(x) = f
                    && let Op::Select(c2, _, f2) = self.insts[x as usize].op
                    && c2 == c
                {
                    (f, inner) = (f2, true);
                }
                if t == f {
                    return Some(t);
                }
                if self.int_bits(ty) == Some(1)
                    && self.int_k(t).is_some_and(|k| k.1 == 1)
                    && self.int_k(f).is_some_and(|k| k.1 == 0)
                {
                    return Some(c);
                }
                if inner {
                    self.insts[i as usize].op = Op::Select(c, t, f);
                    *changed = true;
                }
                None
            }
            Op::Cast(op, x) => {
                let from = self.type_of(x);
                let through = match x {
                    V::Inst(y) => match self.insts[y as usize].op {
                        Op::Cast(op2, z) => Some((op2, z)),
                        _ => None,
                    },
                    _ => None,
                };
                match op {
                    Cast::Bitcast => {
                        if from == ty {
                            return Some(x);
                        }
                        // There and back: the bits are the same.
                        if let Some((Cast::Bitcast, z)) = through
                            && self.type_of(z) == ty
                        {
                            return Some(z);
                        }
                        let is_i32_f32_pair = (self.int_bits(from) == Some(32)
                            && self.types[ty.0 as usize] == TypeDef::Float)
                            || (self.types[from.0 as usize] == TypeDef::Float
                                && self.int_bits(ty) == Some(32));
                        if is_i32_f32_pair
                            && let V::Inst(s) = x
                            && let Op::Select(c, a, b) = self.insts[s as usize].op
                            && self.can_free_bitcast(a, from, ty)
                            && self.can_free_bitcast(b, from, ty)
                        {
                            let a2 = self.free_bitcast(a, from, ty).expect("pre-checked a");
                            let b2 = self.free_bitcast(b, from, ty).expect("pre-checked b");
                            self.insts[i as usize].op = Op::Select(c, a2, b2);
                            *changed = true;
                            return None;
                        }
                        self.const_bitcast(x, from, ty)
                    }
                    Cast::ZExt | Cast::SExt | Cast::Trunc => {
                        let to = self.int_bits(ty)?;
                        if let Some((bits, k)) = self.int_k(x) {
                            let k = if op == Cast::SExt {
                                signed(bits, k) as u64
                            } else {
                                k
                            };
                            return Some(self.k(ty, to, k));
                        }
                        // Widened and narrowed again.
                        if op == Cast::Trunc
                            && let Some((Cast::ZExt | Cast::SExt, z)) = through
                            && self.type_of(z) == ty
                        {
                            return Some(z);
                        }
                        None
                    }
                    _ => None,
                }
            }
            Op::Call(..) => self.simplify_umin(i, changed),
            _ => None,
        }
    }

    /// What kind of instruction `i` is for merging.
    fn class(&self, effects: &[Effect], i: u32) -> Effect {
        match &self.insts[i as usize].op {
            Op::Bin(..)
            | Op::Cast(..)
            | Op::Cmp(..)
            | Op::Select(..)
            | Op::Extract(..)
            | Op::Gep(..) => Effect::Pure,
            Op::Load(p) => {
                // A constant table reads the same whatever is stored.
                let base = match *p {
                    V::Inst(g) => match &self.insts[g as usize].op {
                        Op::Gep(_, base, _) => *base,
                        _ => *p,
                    },
                    _ => *p,
                };
                match base {
                    V::Global(g) if self.globals[g as usize].init.is_some() => Effect::Pure,
                    _ => Effect::Reads,
                }
            }
            Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => Effect::Writes,
            Op::Phi(_) => Effect::Lanes,
            Op::Call(f, _) => effects[*f as usize],
        }
    }

    /// Whether this load reads a constant row of the host's per-stage user
    /// data (b0, space0). That buffer has one value for the draw/dispatch.
    /// The read itself is still anchored at its original block.
    fn uniform_user_data_load(&self, i: u32) -> bool {
        let Some([opcode, annotated, row]) = self.call_args(V::Inst(i), "dx.op.cbufferLoadLegacy.i32") else {
            return false;
        };
        if self.int_k(*opcode) != Some((32, 59)) || !matches!(self.int_k(*row), Some((32, _))) {
            return false;
        }
        let Some([op, handle, _]) = self.call_args(*annotated, "dx.op.annotateHandle") else {
            return false;
        };
        if self.int_k(*op) != Some((32, 216)) {
            return false;
        }
        let Some([op, V::Const(binding), index, non_uniform]) =
            self.call_args(*handle, "dx.op.createHandleFromBinding")
        else {
            return false;
        };
        let Const::Aggregate(fields) = &self.consts[*binding as usize].1 else {
            return false;
        };
        self.int_k(*op) == Some((32, 217))
            && self.int_k(*index) == Some((32, 0))
            && self.int_k(*non_uniform) == Some((1, 0))
            && fields
                .iter()
                .map(|&field| self.int_k(V::Const(field)))
                .eq([Some((32, 0)), Some((32, 0)), Some((32, u64::from(USER_DATA_SPACE))), Some((8, 2))])
    }

    fn call_args(&self, value: V, name: &str) -> Option<&[V]> {
        let V::Inst(i) = value else { return None };
        let Op::Call(f, args) = &self.insts[i as usize].op else { return None };
        (self.funcs[*f as usize].name == name).then_some(args)
    }

    /// Intern the safe integer expression using its operands' representatives.
    /// A shared expression is visited once per instruction, even when its
    /// tree expansion would be exponential.
    fn uniform_index_key(&self, i: u32, mut operand: impl FnMut(V) -> Option<V>) -> Option<Key> {
        let inst = &self.insts[i as usize];
        let bits = self.int_bits(inst.ty)?;
        match &inst.op {
            Op::Bin(op, a, b) => {
                let commutes = matches!(op, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor);
                let always_defined = commutes || *op == Bin::Sub
                    || (matches!(op, Bin::Shl | Bin::LShr | Bin::AShr)
                        && self.int_k(*b).is_some_and(|(_, amount)| amount < u64::from(bits)));
                if !always_defined {
                    return None;
                }
                let (mut a, mut b) = (operand(*a)?, operand(*b)?);
                if commutes && b < a {
                    std::mem::swap(&mut a, &mut b);
                }
                Some(Key::Bin(*op as u8, a, b))
            }
            Op::Cast(op @ (Cast::Trunc | Cast::ZExt | Cast::SExt), a) => {
                Some(Key::Cast(*op as u8, inst.ty, operand(*a)?))
            }
            Op::Extract(a, field) => Some(Key::Extract(operand(*a)?, *field)),
            Op::Call(f, args)
                if self.funcs[*f as usize].name == "dx.op.binary.i32"
                    && self.funcs[*f as usize].attr == Some(Attr::ReadNone)
                    && let [opcode, a, b] = args.as_slice()
                    && self.int_k(*opcode).is_some_and(|(width, k)| width == 32 && (37..=40).contains(&k)) =>
            {
                Some(Key::Call(*f, vec![*opcode, operand(*a)?, operand(*b)?]))
            }
            _ => None,
        }
    }

    /// Natural loops, with the members of all backedges to each header.
    fn loop_regions(&self, tree: &Tree) -> HashMap<usize, Vec<bool>> {
        let mut loops = HashMap::new();
        let mut earlier = vec![false; self.blocks.len()];
        for &tail in &tree.order {
            earlier[tail] = true;
            for &header in successors(self.blocks[tail].term).iter() {
                if header == 0 || !earlier[header] || !tree.dominates(header, tail) {
                    continue;
                }
                let members = loops.entry(header).or_insert_with(|| {
                    let mut members = vec![false; self.blocks.len()];
                    members[header] = true;
                    members
                });
                let mut work = vec![tail];
                while let Some(block) = work.pop() {
                    if !std::mem::replace(&mut members[block], true) {
                        work.extend(&tree.preds[block]);
                    }
                }
            }
        }
        loops
    }

    /// Blocks from which execution must reach one of these handle pairs.
    /// Compute the least fixed point: an exit or a cycle avoiding the
    /// handles cannot prove availability on the path that bypasses them.
    /// A discard may deactivate a lane before it reaches a later block.
    fn must_make_handle(&self, tree: &Tree, handles: &[HeapHandle], may_discard: &[bool]) -> Vec<bool> {
        let mut covered = vec![false; self.blocks.len()];
        let mut remaining: Vec<_> = self.blocks.iter().map(|b| successors(b.term).iter().count()).collect();
        let mut work = Vec::new();
        for handle in handles {
            if !std::mem::replace(&mut covered[handle.block], true) {
                work.push(handle.block);
            }
        }
        while let Some(block) = work.pop() {
            for &pred in &tree.preds[block] {
                if !covered[pred] && !may_discard[pred] {
                    remaining[pred] -= 1;
                    if remaining[pred] == 0 {
                        covered[pred] = true;
                        work.push(pred);
                    }
                }
            }
        }
        covered
    }

    /// Lift identical heap handles to their common dominator, or invariant
    /// handles out of a loop. The target must already execute one of those
    /// pairs on every path and all fixed inputs must dominate the target.
    fn hoist_handles(&mut self) -> bool {
        if self.blocks.len() < 2
            || !self.funcs.iter().any(|f| f.name == "dx.op.createHandleFromHeap")
        {
            return false;
        }
        let tree = self.dominator_tree();
        let mut depth = vec![0; self.blocks.len()];
        for &block in &tree.order[1..] {
            depth[block] = depth[tree.idom[block]] + 1;
        }

        let mut location = vec![usize::MAX; self.insts.len()];
        let mut indices: Vec<Option<UniformIndex>> = vec![None; self.insts.len()];
        let mut known = HashMap::new();
        let index_of = |v: V, indices: &[Option<UniformIndex>]| match v {
            V::Inst(id) => indices[id as usize],
            _ => self.int_k(v).map(|_| UniformIndex { representative: v, after: 0, movable: false }),
        };
        let discard = self.func_ids.get("dx.op.discard").copied();
        let mut may_discard = vec![false; self.blocks.len()];
        let mut groups: HashMap<(V, u64, V), Vec<HeapHandle>> = HashMap::new();
        for &block in &tree.order {
            for &phi in &self.blocks[block].phis {
                location[phi as usize] = block;
            }
            let mut previous = None;
            for &i in &self.blocks[block].body {
                location[i as usize] = block;
                let mut after = 0;
                if self.uniform_user_data_load(i) {
                    indices[i as usize] =
                        Some(UniformIndex { representative: V::Inst(i), after: block, movable: false });
                } else if let Some(key) = self.uniform_index_key(i, |v| {
                    let input = index_of(v, &indices)?;
                    if depth[input.after] > depth[after] {
                        after = input.after;
                    }
                    Some(input.representative)
                }) {
                    let representative = *known.entry(key).or_insert(V::Inst(i));
                    indices[i as usize] = Some(UniformIndex { representative, after, movable: true });
                }

                if let Op::Call(f, _) = &self.insts[i as usize].op && discard == Some(*f) {
                    may_discard[block] = true;
                }
                // The emitter builds the handle and its annotation next to each other.
                if !may_discard[block] && let Some(make) = previous
                    && let Some([op, V::Inst(raw), props @ V::Const(_)]) =
                        self.call_args(V::Inst(i), "dx.op.annotateHandle")
                    && self.int_k(*op) == Some((32, 216))
                    && *raw == make
                    && let Some([op, index, heap, non_uniform]) =
                        self.call_args(V::Inst(make), "dx.op.createHandleFromHeap")
                    && self.int_k(*op) == Some((32, 218))
                    && self.int_k(*non_uniform) == Some((1, 0))
                    && let Some((1, heap)) = self.int_k(*heap)
                    && let Some(input) = index_of(*index, &indices)
                {
                    groups.entry((input.representative, heap, *props)).or_default().push(HeapHandle {
                        block, make, annotation: i, after: input.after,
                    });
                }
                previous = Some(i);
            }
        }

        if groups.is_empty() {
            return false;
        }
        let loops = self.loop_regions(&tree);
        let mut goals = vec![None; self.insts.len()];
        let mut work = Vec::new();
        let schedule = |i: u32, target: usize, goals: &mut [Option<usize>], work: &mut Vec<u32>| {
            let home = location[i as usize];
            let goal = &mut goals[i as usize];
            if home != target && tree.dominates(target, home)
                && goal.is_none_or(|old| depth[target] < depth[old])
            {
                *goal = Some(target);
                work.push(i);
            }
        };
        for handles in groups.values() {
            let common = handles.iter().map(|h| h.block)
                .reduce(|a, b| tree.common_dominator(a, b, &depth)).expect("nonempty handle group");
            if handles.iter().all(|h| {
                h.block == common && !loops.values().any(|members| members[h.block])
            }) {
                continue;
            }
            let covered = self.must_make_handle(&tree, handles, &may_discard);
            for handle in handles {
                let mut target = handle.block;
                let mut consider = |candidate| {
                    if depth[candidate] < depth[target]
                        && covered[candidate]
                        && tree.dominates(handle.after, candidate)
                    {
                        target = candidate;
                    }
                };
                consider(common);
                for (&header, members) in &loops {
                    if members[handle.block] {
                        consider(tree.idom[header]);
                    }
                }
                if target != handle.block {
                    schedule(handle.make, target, &mut goals, &mut work);
                    schedule(handle.annotation, target, &mut goals, &mut work);
                }
            }
        }

        if work.is_empty() {
            return false;
        }
        while let Some(i) = work.pop() {
            let target = goals[i as usize].expect("scheduled instruction");
            for_each_operand(&self.insts[i as usize].op, |v| {
                if let V::Inst(dep) = v && indices[dep as usize].is_some_and(|index| index.movable) {
                    schedule(dep, target, &mut goals, &mut work);
                }
            });
        }

        // Visit definitions before their users and append to the target before
        // its terminator. Phi inputs stay on their original edges.
        let mut moved = false;
        for &block in &tree.order[1..] {
            let body = std::mem::take(&mut self.blocks[block].body);
            for i in body {
                if let Some(target) = goals[i as usize] {
                    let mut available = true;
                    for_each_operand(&self.insts[i as usize].op, |v| {
                        if let V::Inst(dep) = v {
                            let def = location[dep as usize];
                            available &= def != usize::MAX && tree.dominates(def, target);
                        }
                    });
                    if available {
                        self.blocks[target].body.push(i);
                        location[i as usize] = target;
                        moved = true;
                        continue;
                    }
                }
                self.blocks[block].body.push(i);
            }
        }
        moved
    }

    /// Whether the program holds a store to a buffer or an atomic (texture
    /// stores change no buffer).
    fn stores_to_buffers(&self) -> bool {
        self.blocks.iter().flat_map(|blk| &blk.body).any(|&i| {
            let Op::Call(f, _) = &self.insts[i as usize].op else {
                return false;
            };
            let name = self.funcs[*f as usize].name.as_str();
            let name = name.strip_prefix("dx.op.").unwrap_or(name);
            name.starts_with("bufferStore") || name.starts_with("rawBufferStore") || name.starts_with("atomic")
        })
    }

    /// [`FIXED`]: whether `i` reads a buffer the program cannot change:
    /// any buffer read where the program stores to none (`every`), else a
    /// read of one of the host's own tables, which no view of the title's
    /// lies in.
    fn fixed_read(&self, i: u32, every: bool) -> bool {
        let call = |v: V, name: &str| -> Option<&[V]> {
            let V::Inst(a) = v else { return None };
            let Op::Call(f, args) = &self.insts[a as usize].op else {
                return None;
            };
            (self.funcs[*f as usize].name == name).then_some(&args[..])
        };
        let Op::Call(f, args) = &self.insts[i as usize].op else {
            return false;
        };
        let name = self.funcs[*f as usize].name.as_str();
        let name = name.strip_prefix("dx.op.").unwrap_or(name);
        if !(name.starts_with("rawBufferLoad") || name.starts_with("bufferLoad")) {
            return false;
        }
        if every {
            return true;
        }
        // The handle's binding: (first, last, space, class), class 0 an SRV.
        let binding = || -> Option<bool> {
            let annotated = call(*args.get(1)?, "dx.op.annotateHandle")?;
            let made = call(*annotated.get(1)?, "dx.op.createHandleFromBinding")?;
            let V::Const(bind) = *made.get(1)? else {
                return None;
            };
            let Const::Aggregate(fields) = &self.consts[bind as usize].1 else {
                return None;
            };
            let field = |n: usize| match self.consts[*fields.get(n)? as usize].1 {
                Const::Int(x) => Some(x as u64 & 0xffff_ffff),
                _ => None,
            };
            let tables = [SLOT_TABLES, SLOT_SHIFTS, SLOT_STRIDES].map(u64::from);
            Some(tables.contains(&field(0)?) && field(2)? == u64::from(ROOT_CBV_SPACE) && field(3)? == 0)
        };
        binding().unwrap_or(false)
    }

    fn key(&self, i: u32) -> Option<Key<&[V]>> {
        let inst = &self.insts[i as usize];
        Some(match &inst.op {
            Op::Bin(op, a, b) => {
                // Integer sums, products and bit operations whichever way
                // round; float ones as written (which NaN an operation of
                // two NaNs gives is the hardware's choice by operand).
                let commutes = matches!(op, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor)
                    && self.int_bits(inst.ty).is_some();
                let (a, b) = if commutes && b < a {
                    (*b, *a)
                } else {
                    (*a, *b)
                };
                Key::Bin(*op as u8, a, b)
            }
            Op::Cast(op, v) => Key::Cast(*op as u8, inst.ty, *v),
            Op::Cmp(p, a, b) => {
                let (p, a, b) = canonical_cmp(*p, *a, *b);
                Key::Cmp(p, a, b)
            },
            Op::Select(c, t, f) => Key::Select(*c, *t, *f),
            Op::Extract(a, n) => Key::Extract(*a, *n),
            Op::Call(f, args) => Key::Call(*f, args.as_slice()),
            Op::Gep(ty, p, idx) => Key::Gep(*ty, *p, idx.as_slice()),
            Op::Load(p) => Key::Load(*p),
            _ => return None,
        })
    }

    /// Per instruction: how the handles `createHandleFromHeap` makes with it as their index
    /// take it, [`UNIFORM_INDEX`] and [`NON_UNIFORM_INDEX`] (0: none does).
    ///
    /// A buffer's size query gets a handle of its own with a non-uniform index (the lowering's
    /// `size_view_handle`: AMD's `amdxc64` crashes, null read at 0x8, when a `getDimensions`
    /// shares a uniform heap handle with the buffer's loads). Its index is computed apart from
    /// the loads' handle's, the same way: one value for both, after a merge of the two, crashes
    /// the same compiler again. [`Self::merge`] keeps two such indices apart.
    fn heap_index_kinds(&self) -> Vec<u8> {
        let mut kinds = vec![0u8; self.insts.len()];
        let Some(&make) = self.func_ids.get("dx.op.createHandleFromHeap") else {
            return kinds;
        };
        for inst in &self.insts {
            let Op::Call(f, args) = &inst.op else { continue };
            if *f != make {
                continue;
            }
            // (opcode, index, samplerHeap, nonUniformIndex)
            let (Some(&V::Inst(index)), Some(&flag)) = (args.get(1), args.get(3)) else {
                continue;
            };
            kinds[index as usize] |= match self.int_k(flag) {
                Some((_, 0)) => UNIFORM_INDEX,
                _ => NON_UNIFORM_INDEX,
            };
        }
        kinds
    }

    /// [`FOLD`], [`REUSE`], [`FACTS`], [`LOADS`] and [`FIXED`]: one walk over the
    /// dominator tree, `tree` (made here when the caller holds none, and kept for the next
    /// round: nothing here changes a block's targets). Returns whether anything changed.
    fn merge(&mut self, passes: u32, effects: &[Effect], expr: &mut ExprScratch, tree: &mut Option<Tree>) -> bool {
        if self.blocks.is_empty() {
            return false;
        }
        let mut index_kinds = self.heap_index_kinds();
        // Two values that index handles of different kinds stay two (see
        // `heap_index_kinds`); a merge makes the kept one index both kinds.
        let kinds_apart = |kinds: &[u8], i: u32, first: V| {
            let V::Inst(f) = first else { return false };
            let (a, b) = (kinds[i as usize], kinds[f as usize]);
            a != 0 && b != 0 && a != b
        };
        let tree = &*tree.get_or_insert_with(|| self.dominator_tree());
        let reuse = passes & (REUSE | LOADS | FIXED) != 0;
        let fixed = (passes & FIXED != 0).then(|| !self.stores_to_buffers());
        let mut repl: Vec<Option<V>> = vec![None; self.insts.len()];
        let mut changed = false;
        // Joins of one value: until none is left (one gone can leave
        // another with one value).
        if passes & FOLD != 0 {
            let mut again = true;
            while again {
                again = false;
                for &b in &tree.order {
                    for &p in &self.blocks[b].phis {
                        if repl[p as usize].is_some() {
                            continue;
                        }
                        let Op::Phi(incoming) = &self.insts[p as usize].op else {
                            continue;
                        };
                        let mut one = None;
                        let mut same = true;
                        for &(v, _) in incoming {
                            let v = resolve(&repl, v);
                            if v == V::Inst(p) {
                                continue;
                            }
                            match one {
                                None => one = Some(v),
                                Some(o) if o == v => {}
                                Some(_) => same = false,
                            }
                        }
                        if let (true, Some(v)) = (same, one) {
                            // A join of one value is that value, but not where the two
                            // index heap handles of different kinds (as for REUSE below).
                            if kinds_apart(&index_kinds, p, v) {
                                continue;
                            }
                            // The value now indexes the join's handles too: a later join of
                            // it whose handles are of the other kind sees that.
                            if let V::Inst(i) = v {
                                index_kinds[i as usize] |= index_kinds[p as usize];
                            }
                            repl[p as usize] = Some(v);
                            again = true;
                            changed = true;
                        }
                    }
                }
            }
        }
        let mut facts = Facts::default();
        let (yes, no) = (self.bool(true), self.bool(false));
        enum Step {
            Enter(usize),
            Leave { expr: usize, facts: usize },
        }
        let mut steps = vec![Step::Enter(0)];
        while let Some(step) = steps.pop() {
            let b = match step {
                Step::Enter(b) => b,
                Step::Leave { expr: mark, facts: fact_mark } => {
                    for entry in expr.trail.drain(mark..).rev() {
                        expr.known.remove(entry);
                    }
                    facts.forget(fact_mark);
                    continue;
                }
            };
            let mark = Step::Leave { expr: expr.trail.len(), facts: facts.trail.len() };
            // Reached from one block alone, by one side of its branch: the
            // condition is that side's, here and in every block below.
            if passes & FACTS != 0
                && let [p] = tree.preds[b][..]
                && let Some(Term::CondBr(c, t, f)) = self.blocks[p].term
                && t != f
            {
                self.learn(resolve(&repl, c), b == t, &mut facts, 8);
            }
            let known_bit = |facts: &Facts, v: V| match facts.bit(v) {
                Some(true) => yes,
                Some(false) => no,
                None => v,
            };
            expr.read.clear();
            // Two joins of the same values from the same blocks are one.
            if passes & REUSE != 0 && self.blocks[b].phis.len() > 1 {
                let mut joins: HashMap<Vec<(usize, V)>, V> = HashMap::new();
                for &p in &self.blocks[b].phis {
                    if repl[p as usize].is_some() {
                        continue;
                    }
                    let ty = self.insts[p as usize].ty;
                    let Op::Phi(incoming) = &self.insts[p as usize].op else {
                        continue;
                    };
                    let mut key: Vec<(usize, V)> = incoming
                        .iter()
                        .map(|&(v, from)| (from, resolve(&repl, v)))
                        .collect();
                    key.sort();
                    // The type too: an undefined value of one type is not
                    // that of another.
                    key.push((ty.0 as usize, V::Global(u32::MAX)));
                    match joins.get(&key) {
                        Some(&first) if !kinds_apart(&index_kinds, p, first) => {
                            if let V::Inst(f) = first {
                                index_kinds[f as usize] |= index_kinds[p as usize];
                            }
                            repl[p as usize] = Some(first);
                            changed = true;
                        }
                        Some(_) => {}
                        None => {
                            joins.insert(key, V::Inst(p));
                        }
                    }
                }
            }
            let mut body = std::mem::take(&mut self.blocks[b].body);
            let mut kept = 0;
            for n in 0..body.len() {
                let i = body[n];
                map_operands(&mut self.insts[i as usize].op, |v| {
                    let v = resolve(&repl, v);
                    let bit = known_bit(&facts, v);
                    changed |= bit != v;
                    bit
                });
                if let Op::Cmp(p, x, y) = self.insts[i as usize].op
                    && let Some(&holds) = facts.compares.get(&canonical_cmp(p, x, y))
                {
                    repl[i as usize] = Some(if holds { yes } else { no });
                    changed = true;
                    continue;
                }
                if passes & FOLD != 0
                    && let Some(v) = self.simplify(i, &mut changed)
                {
                    repl[i as usize] = Some(v);
                    changed = true;
                    continue;
                }
                if reuse {
                    let class = self.class(effects, i);
                    let unchanging = match class {
                        Effect::Pure => passes & REUSE != 0,
                        Effect::Reads => fixed.is_some_and(|every| self.fixed_read(i, every)),
                        _ => false,
                    };
                    // Reads and wave operations stay local between writes.
                    let local = passes & LOADS != 0 && matches!(class, Effect::Reads | Effect::Lanes);
                    if (unchanging || local) && let Some(key) = self.key(i) {
                        let entry = ExprEntry { hash: expr.hash.hash_one(&key), inst: i };
                        if unchanging {
                            match expr.known.find_or_insert(self, entry, &key) {
                                Some(first) if !kinds_apart(&index_kinds, i, first) => {
                                    if let V::Inst(f) = first {
                                        index_kinds[f as usize] |= index_kinds[i as usize];
                                    }
                                    repl[i as usize] = Some(first);
                                    changed = true;
                                    continue;
                                }
                                // Found, but kept apart: nothing was inserted.
                                Some(_) => {}
                                None => expr.trail.push(entry),
                            }
                        }
                        if local
                            && let Some(first) = expr.read.find_or_insert(self, entry, &key)
                            && !kinds_apart(&index_kinds, i, first)
                        {
                            if let V::Inst(f) = first {
                                index_kinds[f as usize] |= index_kinds[i as usize];
                            }
                            repl[i as usize] = Some(first);
                            changed = true;
                            continue;
                        }
                    }
                    if class == Effect::Writes {
                        expr.read.clear();
                    }
                }
                body[kept] = i;
                kept += 1;
            }
            body.truncate(kept);
            self.blocks[b].body = body;
            if let Some(Term::CondBr(c, t, f)) = self.blocks[b].term {
                let c = known_bit(&facts, resolve(&repl, c));
                self.blocks[b].term = Some(Term::CondBr(c, t, f));
            }
            steps.push(mark);
            for &c in tree.children[b].iter().rev() {
                steps.push(Step::Enter(c));
            }
        }
        expr.read.clear();
        if !changed {
            return false;
        }
        // Everything that read a replaced value reads its replacement
        // (joins read values from blocks walked after them).
        for blk in &mut self.blocks {
            blk.phis.retain(|&p| repl[p as usize].is_none());
            if let Some(Term::CondBr(c, t, f)) = blk.term {
                blk.term = Some(Term::CondBr(resolve(&repl, c), t, f));
            }
        }
        let (blocks, insts) = (&self.blocks, &mut self.insts);
        for blk in blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                map_operands(&mut insts[i as usize].op, |v| resolve(&repl, v));
            }
        }
        true
    }

    /// [`FOLD`]: a branch on a constant goes one way. The side not taken
    /// loses the branching block's values at its joins, and so do the joins
    /// of blocks that nothing reaches any more. Returns whether a branch
    /// changed.
    fn prune(&mut self) -> bool {
        let mut changed = false;
        for b in 0..self.blocks.len() {
            let Some(Term::CondBr(c, t, f)) = self.blocks[b].term else {
                continue;
            };
            // Both sides one block: two edges into it, left as they are.
            if t == f {
                continue;
            }
            let Some((_, k)) = self.int_k(c) else {
                continue;
            };
            let (taken, not) = if k != 0 { (t, f) } else { (f, t) };
            self.blocks[b].term = Some(Term::Br(taken));
            changed = true;
            for n in 0..self.blocks[not].phis.len() {
                let p = self.blocks[not].phis[n];
                if let Op::Phi(incoming) = &mut self.insts[p as usize].op {
                    incoming.retain(|&(_, from)| from != b);
                }
            }
        }
        if !changed {
            return false;
        }
        let reached = self.reached();
        let (blocks, insts) = (&self.blocks, &mut self.insts);
        for (_, blk) in blocks.iter().enumerate().filter(|(b, _)| reached[*b]) {
            for &p in &blk.phis {
                if let Op::Phi(incoming) = &mut insts[p as usize].op {
                    incoming.retain(|&(_, from)| reached[from]);
                }
            }
        }
        true
    }

    fn predecessor_counts(&self, reached: &[bool]) -> Vec<usize> {
        let mut counts = vec![0; self.blocks.len()];
        for (b, block) in self.blocks.iter().enumerate() {
            if reached[b] {
                for &to in successors(block.term).iter() {
                    counts[to] += 1;
                }
            }
        }
        counts
    }

    /// Convert a small descriptor-selection diamond to selects. Run only
    /// instructions that can also be evaluated on the other edge of the
    /// branch; in particular leave all reads and wave operations in place.
    fn fold_simple_diamonds(&mut self, reached: &mut [bool], preds: &mut [usize]) -> bool {
        if self.blocks.len() < 4 {
            return false;
        }
        let mut touched = vec![false; self.blocks.len()];
        let mut changed = false;
        for entry in 0..self.blocks.len() {
            if !reached[entry] || touched[entry] {
                continue;
            }
            let Some(Term::CondBr(cond, t, f)) = self.blocks[entry].term else { continue };
            let Some(Term::Br(join)) = self.blocks[t].term else { continue };
            if t == f || join == 0 || join == entry || touched[join] {
                continue;
            }
            let arm = |b: usize| {
                let block = &self.blocks[b];
                b != 0 && b != entry && b != join && preds[b] == 1 && !touched[b]
                    && block.phis.is_empty() && matches!(block.term, Some(Term::Br(to)) if to == join)
            };
            if !arm(t) || !arm(f) {
                continue;
            }
            let tb = &self.blocks[t].body;
            let fb = &self.blocks[f].body;
            let insts = || tb.iter().chain(fb).map(|&i| &self.insts[i as usize]);
            if tb.len() + fb.len() > 4 || insts().any(|i| {
                match i.op {
                    Op::Extract(..) | Op::Cmp(..) | Op::Select(..)
                    | Op::Cast(Cast::Trunc | Cast::ZExt | Cast::SExt | Cast::Bitcast, _) => false,
                    Op::Bin(Bin::Add | Bin::Sub | Bin::Mul | Bin::And | Bin::Or | Bin::Xor, ..) => {
                        self.int_bits(i.ty).is_none()
                    }
                    _ => true,
                }
            }) {
                continue;
            }
            let signed_index = if let V::Inst(i) = cond {
                matches!(self.insts[i as usize].op,
                    Op::Cmp(pred::SLT, _, zero) if self.int_k(zero) == Some((32, 0)))
            } else {
                false
            };
            if !signed_index && !insts().any(|i| matches!(i.op, Op::Extract(..))) {
                continue;
            }
            let phis = &self.blocks[join].phis;
            if phis.is_empty() || phis.len() > 4 {
                continue;
            }
            let pairs: Option<Vec<_>> = phis.iter().map(|&p| {
                let Op::Phi(incoming) = &self.insts[p as usize].op else { return None };
                let on = |edge| {
                    let mut values = incoming.iter().filter(|&&(_, from)| from == edge);
                    let &(v, _) = values.next()?;
                    values.next().is_none().then_some(v)
                };
                let (yes, no) = (on(t)?, on(f)?);
                let ty = self.insts[p as usize].ty;
                let scalar = matches!(self.types[ty.0 as usize],
                    TypeDef::Int(_) | TypeDef::Float | TypeDef::Double);
                (yes == no || scalar).then_some((p, yes, no))
            }).collect();
            let Some(pairs) = pairs else { continue };

            for b in [t, f] {
                let taken = std::mem::take(&mut self.blocks[b]);
                self.blocks[entry].body.extend(taken.body);
                reached[b] = false;
                preds[b] = 0;
            }
            for (p, yes, no) in pairs {
                let selected = self.select(entry, cond, yes, no);
                let Op::Phi(incoming) = &mut self.insts[p as usize].op else { unreachable!() };
                // A join may have other predecessors, including a loop
                // back edge. Replace exactly the two edges that disappeared.
                incoming.retain(|&(_, from)| from != t && from != f);
                incoming.push((selected, entry));
            }
            self.blocks[entry].term = Some(Term::Br(join));
            preds[join] -= 1;
            for b in [entry, t, f, join] {
                touched[b] = true;
            }
            changed = true;
        }
        changed
    }

    /// Simplifies the CFG in place by folding identical-target conditional
    /// branches (`CondBr(_, t, t)` -> `Br(t)`), threading empty phi-free
    /// trampolines into phi-free targets, and coalescing single-predecessor
    /// unconditional chains (`a: Br(b)` into `a`).
    fn simplify_cfg(&mut self, reached: Option<Vec<bool>>, fold_diamonds: bool) -> bool {
        let n = self.blocks.len();
        if n <= 1 {
            return false;
        }
        let mut reached = reached.unwrap_or_else(|| self.reached());
        let mut pred_count = self.predecessor_counts(&reached);
        let mut any_changed = fold_diamonds && self.fold_simple_diamonds(&mut reached, &mut pred_count);
        let resolve_opt = |repl: &[Option<V>], v: V| -> V {
            if repl.is_empty() { v } else { resolve(repl, v) }
        };
        let mut repl: Vec<Option<V>> = Vec::new();
        let mut phi_marks = vec![0u32; self.insts.len()];
        let mut phi_gen = 0u32;
        let mut any_phi_replaced = false;

        loop {
            let mut round = false;

            // 1. Fold `CondBr(_, t, t)` -> `Br(t)` when every phi in `t`
            // agrees on a single incoming value for `b`.
            for b in 0..n {
                if !reached[b] {
                    continue;
                }
                let Some(Term::CondBr(_, t, f)) = self.blocks[b].term else {
                    continue;
                };
                if t != f {
                    continue;
                }
                let mut can_fold = true;
                for &p in &self.blocks[t].phis {
                    let Op::Phi(incoming) = &self.insts[p as usize].op else {
                        can_fold = false;
                        break;
                    };
                    let mut vals = incoming
                        .iter()
                        .filter(|&&(_, from)| from == b)
                        .map(|&(v, _)| resolve_opt(&repl, v));
                    if let Some(first) = vals.next()
                        && !vals.all(|v| v == first)
                    {
                        can_fold = false;
                        break;
                    }
                }
                if !can_fold {
                    continue;
                }
                for &p in &self.blocks[t].phis {
                    if let Op::Phi(incoming) = &mut self.insts[p as usize].op {
                        let mut kept_one = false;
                        incoming.retain(|&(_, from)| {
                            if from == b {
                                if kept_one {
                                    return false;
                                }
                                kept_one = true;
                            }
                            true
                        });
                    }
                }
                self.blocks[b].term = Some(Term::Br(t));
                pred_count[t] -= 1;
                round = true;
                any_changed = true;
            }

            // 2. Coalesce single-predecessor unconditional fallthrough `a -> b`.
            for a in 0..n {
                if !reached[a] {
                    continue;
                }
                while let Some(Term::Br(b)) = self.blocks[a].term {
                    if b == 0 || b == a || pred_count[b] != 1 {
                        break;
                    }
                    let mut phi_vals: Vec<(u32, V)> = Vec::new();
                    let mut ok = true;
                    if !self.blocks[b].phis.is_empty() {
                        phi_gen += 1;
                        for &pid in &self.blocks[b].phis {
                            phi_marks[pid as usize] = phi_gen;
                        }
                    }
                    for &p in &self.blocks[b].phis {
                        let Op::Phi(incoming) = &self.insts[p as usize].op else {
                            ok = false;
                            break;
                        };
                        let mut from_a = incoming
                            .iter()
                            .filter(|&&(_, from)| from == a)
                            .map(|&(v, _)| resolve_opt(&repl, v));
                        let Some(first) = from_a.next() else {
                            ok = false;
                            break;
                        };
                        if !from_a.all(|v| v == first) {
                            ok = false;
                            break;
                        }
                        if let V::Inst(id) = first {
                            if phi_marks[id as usize] == phi_gen {
                                ok = false;
                                break;
                            }
                            #[cfg(debug_assertions)]
                            debug_assert!(
                                !self.blocks[b].body.contains(&id),
                                "coalesced block {b} phi references instruction {id} in its own body"
                            );
                        }
                        phi_vals.push((p, first));
                    }
                    if !ok {
                        break;
                    }
                    if !phi_vals.is_empty() && repl.is_empty() {
                        repl.resize(self.insts.len(), None);
                    }
                    for (p, v) in phi_vals {
                        repl[p as usize] = Some(v);
                        any_phi_replaced = true;
                    }
                    let b_body = std::mem::take(&mut self.blocks[b].body);
                    let b_term = self.blocks[b].term.take();
                    self.blocks[b].phis.clear();
                    self.blocks[a].body.extend(b_body);
                    self.blocks[a].term = b_term;
                    reached[b] = false;
                    pred_count[b] = 0;

                    let succs = successors(b_term);
                    for (idx, &s) in succs.iter().enumerate() {
                        if succs[..idx].contains(&s) {
                            continue;
                        }
                        for &q in &self.blocks[s].phis {
                            if let Op::Phi(incoming) = &mut self.insts[q as usize].op {
                                for (_, from) in incoming.iter_mut() {
                                    if *from == b {
                                        *from = a;
                                    }
                                }
                            }
                        }
                    }
                    round = true;
                    any_changed = true;
                }
            }

            // 3. Thread jumps through empty phi-free trampolines (`e: Br(t)` with
            //    phi-free `t != 0`): `CondBr` threading preserves critical-edge
            //    splitters (dedicated exits and preheaders), while `Br` threading
            //    may point multiple predecessors at a phi-free target (repaired by
            //    `single_latches()` before `write()`):
            //    - Fold dead diamonds (`CondBr(_, a, b)` where both arms reach the
            //      same phi-free target `t`) -> `Br(t)`.
            //    - Thread `Br(dst)` -> `Br(t)`.
            //    - Thread a `CondBr` arm only when it holds the unique entry chain
            //      to a single-predecessor `t`.
            let mut thread_next = vec![None; n];
            for e in 1..n {
                if reached[e]
                    && self.blocks[e].phis.is_empty()
                    && self.blocks[e].body.is_empty()
                    && let Some(Term::Br(t)) = self.blocks[e].term
                    && t != 0
                    && t != e
                    && self.blocks[t].phis.is_empty()
                {
                    thread_next[e] = Some(t);
                }
            }
            let mut state = vec![0u8; n];
            state[0] = 2;
            let mut dest: Vec<usize> = (0..n).collect();
            let mut stack: Vec<usize> = Vec::new();
            for start in 1..n {
                if state[start] != 0 || thread_next[start].is_none() {
                    state[start] = 2;
                    continue;
                }
                stack.clear();
                let mut cur = start;
                let final_dest = loop {
                    if state[cur] == 2 {
                        break dest[cur];
                    }
                    if state[cur] == 1 {
                        let cyc_start =
                            stack.iter().position(|&b| b == cur).expect("cycle node on stack");
                        let rep = stack[cyc_start..]
                            .iter()
                            .copied()
                            .min_by_key(|&b| (pred_count[b] <= 1, b))
                            .expect("non-empty cycle");
                        if let Some(old_next) = thread_next[rep].take() {
                            self.blocks[rep].term = Some(Term::Br(rep));
                            pred_count[old_next] -= 1;
                            pred_count[rep] += 1;
                            round = true;
                            any_changed = true;
                        }
                        break rep;
                    }
                    if let Some(nxt) = thread_next[cur] {
                        state[cur] = 1;
                        stack.push(cur);
                        cur = nxt;
                    } else {
                        state[cur] = 2;
                        dest[cur] = cur;
                        break cur;
                    }
                };
                for b in stack.drain(..) {
                    state[b] = 2;
                    dest[b] = final_dest;
                }
            }

            let can_single_thread = |arm: usize, target: usize, pred_count: &[usize]| -> bool {
                if arm == target || !reached[target] || pred_count[target] != 1 {
                    return false;
                }
                let mut cur = arm;
                let mut steps = 0usize;
                while cur != target {
                    if pred_count[cur] != 1 || steps >= n {
                        return false;
                    }
                    let Some(nxt) = thread_next[cur] else {
                        return false;
                    };
                    cur = nxt;
                    steps += 1;
                }
                true
            };

            // Phase 3A: rewrite non-trampoline predecessors first so trampolines keep
            // stable terminators until Phase 3B reaps dead ones.
            for p in 0..n {
                if !reached[p] || thread_next[p].is_some() {
                    continue;
                }
                match self.blocks[p].term {
                    Some(Term::Br(dst)) => {
                        let ta = dest[dst];
                        if ta != dst {
                            self.blocks[p].term = Some(Term::Br(ta));
                            pred_count[dst] -= 1;
                            pred_count[ta] += 1;
                            round = true;
                            any_changed = true;
                        }
                    }
                    Some(Term::CondBr(c, a, b)) => {
                        let (ta, tb) = (dest[a], dest[b]);
                        if ta == tb && self.blocks[ta].phis.is_empty() {
                            self.blocks[p].term = Some(Term::Br(ta));
                            pred_count[a] -= 1;
                            pred_count[b] -= 1;
                            pred_count[ta] += 1;
                            round = true;
                            any_changed = true;
                        } else if ta != tb {
                            let mut na = a;
                            let mut nb = b;
                            let mut term_changed = false;
                            if a != ta && can_single_thread(a, ta, &pred_count) {
                                na = ta;
                                pred_count[a] -= 1;
                                pred_count[ta] += 1;
                                term_changed = true;
                            }
                            if b != tb && can_single_thread(b, tb, &pred_count) {
                                nb = tb;
                                pred_count[b] -= 1;
                                pred_count[tb] += 1;
                                term_changed = true;
                            }
                            if term_changed {
                                self.blocks[p].term = Some(Term::CondBr(c, na, nb));
                                round = true;
                                any_changed = true;
                            }
                        }
                    }
                    _ => {}
                }
            }

            let reap_dead_trampolines = |blocks: &mut [super::Block],
                                         reached: &mut [bool],
                                         pred_count: &mut [usize],
                                         thread_next: &[Option<usize>],
                                         round: &mut bool,
                                         any_changed: &mut bool| {
                let mut dead_q = Vec::new();
                for e in 1..n {
                    if reached[e] && pred_count[e] == 0 && thread_next[e].is_some() {
                        dead_q.push(e);
                    }
                }
                let mut qi = 0;
                while qi < dead_q.len() {
                    let e = dead_q[qi];
                    qi += 1;
                    if !reached[e] {
                        continue;
                    }
                    if let Some(Term::Br(nxt)) = blocks[e].term {
                        reached[e] = false;
                        blocks[e].term = None;
                        pred_count[nxt] -= 1;
                        if reached[nxt] && pred_count[nxt] == 0 && thread_next[nxt].is_some() {
                            dead_q.push(nxt);
                        }
                        *round = true;
                        *any_changed = true;
                    }
                }
            };

            // Phase 3B: reap dead trampolines using live terminators.
            reap_dead_trampolines(
                &mut self.blocks,
                &mut reached,
                &mut pred_count,
                &thread_next,
                &mut round,
                &mut any_changed,
            );

            // Phase 3C: shorten any surviving trampoline chains (critical-edge splitters).
            for e in 1..n {
                if !reached[e] || thread_next[e].is_none() {
                    continue;
                }
                if let Some(Term::Br(dst)) = self.blocks[e].term {
                    let ta = dest[dst];
                    if ta != dst {
                        self.blocks[e].term = Some(Term::Br(ta));
                        pred_count[dst] -= 1;
                        pred_count[ta] += 1;
                        round = true;
                        any_changed = true;
                    }
                }
            }

            // Phase 3D: reap interior trampolines orphaned by Phase 3C.
            reap_dead_trampolines(
                &mut self.blocks,
                &mut reached,
                &mut pred_count,
                &thread_next,
                &mut round,
                &mut any_changed,
            );

            if !round {
                break;
            }
        }

        if any_phi_replaced {
            for b in 0..n {
                if !reached[b] {
                    continue;
                }
                if let Some(Term::CondBr(c, t, f)) = self.blocks[b].term {
                    self.blocks[b].term = Some(Term::CondBr(resolve(&repl, c), t, f));
                }
            }
            let (blocks, insts) = (&self.blocks, &mut self.insts);
            for (b, blk) in blocks.iter().enumerate() {
                if !reached[b] {
                    continue;
                }
                for &i in blk.phis.iter().chain(&blk.body) {
                    map_operands(&mut insts[i as usize].op, |v| resolve(&repl, v));
                }
            }
        }

        any_changed
    }

    /// Whether instruction `i` must stay whatever reads it.
    fn has_effect(&self, effects: &[Effect], i: u32) -> bool {
        match &self.insts[i as usize].op {
            Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => true,
            Op::Call(f, _) => effects[*f as usize] == Effect::Writes,
            _ => false,
        }
    }

    /// Keeps the instructions with an effect, the branch conditions, and what
    /// they read, transitively; empties unreachable blocks and returns
    /// reachability (leaving function/table cleanup to [`Self::optimise`]).
    fn drop_dead_insts(&mut self, effects: &[Effect]) -> Vec<bool> {
        let reached = self.reached();
        let mut live = vec![false; self.insts.len()];
        let mut work: Vec<u32> = Vec::new();
        let mark = |live: &mut [bool], work: &mut Vec<u32>, v: V| {
            if let V::Inst(i) = v
                && !live[i as usize]
            {
                live[i as usize] = true;
                work.push(i);
            }
        };
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &i in &blk.body {
                if self.has_effect(effects, i) {
                    mark(&mut live, &mut work, V::Inst(i));
                }
            }
            if let Some(Term::CondBr(c, ..)) = blk.term {
                mark(&mut live, &mut work, c);
            }
        }
        while let Some(i) = work.pop() {
            for_each_operand(&self.insts[i as usize].op, |v| {
                mark(&mut live, &mut work, v)
            });
        }
        for (b, blk) in self.blocks.iter_mut().enumerate() {
            if reached[b] {
                blk.body.retain(|&i| live[i as usize]);
                blk.phis.retain(|&i| live[i as usize]);
            } else {
                blk.body.clear();
                blk.phis.clear();
            }
        }
        reached
    }

    /// Retypes `i32` PHI nodes whose only incoming edges and non-PHI uses are
    /// `bitcast f32 <-> i32` (or constant float bit patterns / peer candidates)
    /// directly to `f32`, eliminating loop-edge bitcasts.
    fn retype_float_phis(&mut self) -> bool {
        let Some(i32t) = self
            .types
            .iter()
            .position(|t| *t == TypeDef::Int(32))
            .map(|i| Ty(i as u32))
        else {
            return false;
        };
        let Some(f32t) = self
            .types
            .iter()
            .position(|t| *t == TypeDef::Float)
            .map(|i| Ty(i as u32))
        else {
            return false;
        };

        let n_insts = self.insts.len();
        let mut is_cand = vec![false; n_insts];
        let mut init_cands: Vec<u32> = Vec::new();
        for blk in &self.blocks {
            for &p in &blk.phis {
                if self.insts[p as usize].ty == i32t
                    && matches!(&self.insts[p as usize].op, Op::Phi(inc) if !inc.is_empty())
                {
                    is_cand[p as usize] = true;
                    init_cands.push(p);
                }
            }
        }
        if init_cands.is_empty() {
            return false;
        }

        let mut non_phi_users: HashMap<u32, Vec<u32>> = HashMap::default();
        let mut phi_consumers: HashMap<u32, Vec<u32>> = HashMap::default();
        let mut phi_inputs: HashMap<u32, Vec<u32>> = HashMap::default();
        for blk in &self.blocks {
            for &p in &blk.phis {
                if let Op::Phi(inc) = &self.insts[p as usize].op {
                    for &(v, _) in inc {
                        if let V::Inst(src) = v
                            && is_cand[src as usize]
                        {
                            phi_consumers.entry(src).or_default().push(p);
                            if is_cand[p as usize] {
                                phi_inputs.entry(p).or_default().push(src);
                            }
                        }
                    }
                }
            }
            for &id in &blk.body {
                for_each_operand(&self.insts[id as usize].op, |v| {
                    if let V::Inst(src) = v
                        && is_cand[src as usize]
                    {
                        non_phi_users.entry(src).or_default().push(id);
                    }
                });
            }
        }

        let is_bitcast_f32_to_i32 = |m: &Self, v: V| -> Option<V> {
            let V::Inst(src) = v else { return None };
            match m.insts[src as usize].op {
                Op::Cast(Cast::Bitcast, f_val) if m.type_of(f_val) == f32t => Some(f_val),
                _ => None,
            }
        };
        let is_bitcast_i32_to_f32 = |m: &Self, uid: u32, pid: u32| -> bool {
            matches!(
                m.insts[uid as usize].op,
                Op::Cast(Cast::Bitcast, V::Inst(src)) if src == pid && m.insts[uid as usize].ty == f32t
            )
        };

        for &p in &init_cands {
            let ok = non_phi_users
                .get(&p)
                .is_none_or(|us| us.iter().all(|&u| is_bitcast_i32_to_f32(self, u, p)));
            if !ok {
                is_cand[p as usize] = false;
            }
        }

        let prune = |m: &Self, is_cand: &mut [bool]| {
            let mut work = std::collections::VecDeque::new();
            let mut in_q = vec![false; n_insts];
            for &p in &init_cands {
                if is_cand[p as usize] {
                    work.push_back(p);
                    in_q[p as usize] = true;
                }
            }
            while let Some(p) = work.pop_front() {
                in_q[p as usize] = false;
                if !is_cand[p as usize] {
                    continue;
                }
                let consumers_ok = phi_consumers
                    .get(&p)
                    .is_none_or(|qs| qs.iter().all(|&q| is_cand[q as usize]));
                let inputs_ok = consumers_ok
                    && match &m.insts[p as usize].op {
                        Op::Phi(inc) => inc.iter().all(|&(v, _)| match v {
                            V::Inst(src) => is_cand[src as usize] || is_bitcast_f32_to_i32(m, v).is_some(),
                            V::Const(c) => match m.consts[c as usize].1 {
                                Const::Int(bits) => {
                                    let b32 = bits as u32;
                                    !((b32 & 0x7fc0_0000) == 0x7f80_0000 && (b32 & 0x003f_ffff) != 0)
                                }
                                Const::Undef => true,
                                _ => false,
                            },
                            _ => false,
                        }),
                        _ => false,
                    };
                if !inputs_ok {
                    is_cand[p as usize] = false;
                    for &q in phi_consumers.get(&p).into_iter().flatten() {
                        if is_cand[q as usize] && !in_q[q as usize] {
                            in_q[q as usize] = true;
                            work.push_back(q);
                        }
                    }
                    for &src in phi_inputs.get(&p).into_iter().flatten() {
                        if is_cand[src as usize] && !in_q[src as usize] {
                            in_q[src as usize] = true;
                            work.push_back(src);
                        }
                    }
                }
            }
        };
        prune(self, &mut is_cand);

        let mut reaches_bitcast = vec![false; n_insts];
        let mut rq = std::collections::VecDeque::new();
        for &p in &init_cands {
            if is_cand[p as usize] && !non_phi_users.get(&p).is_none_or(Vec::is_empty) {
                reaches_bitcast[p as usize] = true;
                rq.push_back(p);
            }
        }
        while let Some(q) = rq.pop_front() {
            for &src in phi_inputs.get(&q).into_iter().flatten() {
                if is_cand[src as usize] && !reaches_bitcast[src as usize] {
                    reaches_bitcast[src as usize] = true;
                    rq.push_back(src);
                }
            }
        }
        for &p in &init_cands {
            is_cand[p as usize] &= reaches_bitcast[p as usize];
        }
        prune(self, &mut is_cand);

        let mut cand_list: Vec<u32> = init_cands
            .iter()
            .copied()
            .filter(|&p| is_cand[p as usize])
            .collect();
        if cand_list.is_empty() {
            return false;
        }
        cand_list.sort_unstable();

        let mut repl: Vec<Option<V>> = vec![None; n_insts];
        for &p in &cand_list {
            if let Some(users) = non_phi_users.get(&p) {
                for &u in users {
                    repl[u as usize] = Some(V::Inst(p));
                }
            }
        }
        let mut new_phis: Vec<(u32, Vec<(V, usize)>)> = Vec::with_capacity(cand_list.len());
        for &p in &cand_list {
            let Op::Phi(inc) = self.insts[p as usize].op.clone() else {
                continue;
            };
            let mut next_inc = Vec::with_capacity(inc.len());
            for (v, pred_blk) in inc {
                let mapped = match v {
                    V::Inst(src) if is_cand[src as usize] => V::Inst(src),
                    V::Inst(src) => match self.insts[src as usize].op {
                        Op::Cast(Cast::Bitcast, f_val) => resolve(&repl, f_val),
                        _ => unreachable!(),
                    },
                    V::Const(c) => match self.consts[c as usize].1 {
                        Const::Int(bits) => self.f32(bits as u32),
                        Const::Undef => self.undef(f32t),
                        _ => unreachable!(),
                    },
                    _ => unreachable!(),
                };
                next_inc.push((mapped, pred_blk));
            }
            new_phis.push((p, next_inc));
        }
        for (p, next_inc) in new_phis {
            self.insts[p as usize].ty = f32t;
            self.insts[p as usize].op = Op::Phi(next_inc);
        }
        for blk in &mut self.blocks {
            blk.body.retain(|&id| repl[id as usize].is_none());
            if let Some(Term::CondBr(c, t, f)) = blk.term {
                blk.term = Some(Term::CondBr(resolve(&repl, c), t, f));
            }
        }
        let (blocks, insts) = (&self.blocks, &mut self.insts);
        for blk in blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                map_operands(&mut insts[i as usize].op, |v| resolve(&repl, v));
            }
        }
        true
    }

    /// See [`Usage`]: over the blocks reached from the entry.
    pub(crate) fn usage(&self) -> Usage {
        let mut u = Usage::default();
        let reached = self.reached();
        let wide = |ty: Ty| self.types[ty.0 as usize] == TypeDef::Int(64);
        // The first field of a handle's annotation: its kind, with the UAV
        // bit; the second: the component type and count.
        let annotation = |h: V| -> Option<(i64, i64)> {
            let V::Inst(a) = h else { return None };
            let Op::Call(f, args) = &self.insts[a as usize].op else {
                return None;
            };
            if self.funcs[*f as usize].name != "dx.op.annotateHandle" {
                return None;
            }
            let V::Const(props) = *args.get(2)? else {
                return None;
            };
            let Const::Aggregate(fields) = &self.consts[props as usize].1 else {
                return None;
            };
            match (
                &self.consts[fields[0] as usize].1,
                &self.consts[fields[1] as usize].1,
            ) {
                (Const::Int(kind), Const::Int(components)) => Some((*kind, *components)),
                _ => None,
            }
        };
        for (_, blk) in self.blocks.iter().enumerate().filter(|(b, _)| reached[*b]) {
            for &i in blk.phis.iter().chain(&blk.body) {
                let inst = &self.insts[i as usize];
                u.int64 |= wide(inst.ty);
                for_each_operand(&inst.op, |v| u.int64 |= wide(self.type_of(v)));
                let Op::Call(f, args) = &inst.op else {
                    continue;
                };
                let name = self.funcs[*f as usize].name.as_str();
                let name = name.strip_prefix("dx.op.").unwrap_or(name);
                if name.starts_with("wave") || name.starts_with("quad") {
                    u.wave_ops = true;
                } else if name == "createHandleFromHeap" {
                    match args.get(2).and_then(|&s| self.int_k(s)) {
                        Some((_, 0)) => u.heap_views = true,
                        _ => u.heap_samplers = true,
                    }
                } else if name.starts_with("atomic") && name.ends_with(".i64") {
                    u.atomic64 = true;
                } else if name.starts_with("textureLoad") || name.starts_with("bufferLoad") {
                    u.typed_uav_loads |= args.get(1).and_then(|&h| annotation(h)).is_none_or(
                        |(kind, components)| kind & 0x1000 != 0 && components >> 8 & 0xff > 1,
                    );
                }
            }
        }
        u
    }

    /// A constant table no remaining load reads leaves the module (the
    /// validator refuses an internal declaration nothing uses). Shared
    /// memory stays declared whether it is read or not.
    fn drop_unused_tables(&mut self) {
        let mut used: Vec<bool> = self.globals.iter().map(|g| g.init.is_none()).collect();
        if used.iter().all(|&u| u) {
            return;
        }
        for blk in &self.blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Global(g) = v {
                        used[g as usize] = true;
                    }
                });
            }
        }
        for md in &self.mds {
            if let MdDef::Value(_, V::Global(g)) = md {
                used[*g as usize] = true;
            }
        }
        if used.iter().all(|&u| u) {
            return;
        }
        let mut new = vec![u32::MAX; used.len()];
        for (next, (old, _)) in used.iter().enumerate().filter(|u| *u.1).enumerate() {
            new[old] = next as u32;
        }
        let mut old = 0;
        self.globals.retain(|_| {
            old += 1;
            used[old - 1]
        });
        let renumber = |v: V| match v {
            V::Global(g) if used[g as usize] => V::Global(new[g as usize]),
            v => v,
        };
        for inst in &mut self.insts {
            map_operands(&mut inst.op, renumber);
        }
        for md in &mut self.mds {
            if let MdDef::Value(_, v) = md {
                *v = renumber(*v);
            }
        }
    }

    /// Declarations no remaining call names leave the module (the validator
    /// refuses an external function nothing uses); the others keep their
    /// order, so `main` stays function 0.
    fn drop_unused_functions(&mut self) {
        let mut used: Vec<bool> = self.funcs.iter().map(|f| f.body).collect();
        for blk in &self.blocks {
            for &i in blk.phis.iter().chain(&blk.body) {
                if let Op::Call(f, _) = self.insts[i as usize].op {
                    used[f as usize] = true;
                }
            }
        }
        for md in &self.mds {
            if let MdDef::Value(_, V::Func(f)) = md {
                used[*f as usize] = true;
            }
        }
        if used.iter().all(|&u| u) {
            return;
        }
        let mut new = vec![u32::MAX; used.len()];
        for (next, (old, _)) in used.iter().enumerate().filter(|u| *u.1).enumerate() {
            new[old] = next as u32;
        }
        let mut old = 0;
        self.funcs.retain(|_| {
            old += 1;
            used[old - 1]
        });
        self.func_ids = self
            .funcs
            .iter()
            .enumerate()
            .map(|(i, f)| (f.name.clone(), i as u32))
            .collect();
        // Instructions that left their block keep a stale number: nothing
        // reads them again.
        for inst in &mut self.insts {
            if let Op::Call(f, _) = &mut inst.op
                && used[*f as usize]
            {
                *f = new[*f as usize];
            }
        }
        for md in &mut self.mds {
            if let MdDef::Value(_, V::Func(f)) = md {
                *f = new[*f as usize];
            }
        }
    }
}

#[cfg(test)]
mod heap_index_tests {
    use super::*;

    /// Two equal indices, one for a handle marked non-uniform and one for a handle that is
    /// not (when `second_non_uniform` is false): the index arguments of the two handles after
    /// [`REUSE`].
    fn handle_indices(second_non_uniform: bool) -> (V, V) {
        let mut m = Module::default();
        let (i32t, void) = (m.int(32), m.void());
        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);
        let tid_ty = m.func_ty(i32t, vec![i32t, i32t]);
        m.ptr(tid_ty);
        let tid = m.function("dx.op.threadIdInGroup.i32", tid_ty, Some(Attr::ReadNone), false);
        let bool_t = m.int(1);
        let heap_ty = m.func_ty(i32t, vec![i32t, i32t, bool_t, bool_t]);
        m.ptr(heap_ty);
        let heap = m.function("dx.op.createHandleFromHeap", heap_ty, Some(Attr::ReadNone), false);
        let sink_ty = m.func_ty(void, vec![i32t, i32t, i32t]);
        m.ptr(sink_ty);
        let sink = m.function("dx.op.sink", sink_ty, Some(Attr::NoUnwind), false);
        let b = m.new_block();
        let (k95, k0, k1, k218) = (m.i32(95), m.i32(0), m.i32(1), m.i32(218));
        let (no, yes) = (m.bool(false), m.bool(true));
        let lane = m.call(b, tid, vec![k95, k0]);
        let a = m.bin(b, Bin::Add, lane, k1);
        let first = m.call(b, heap, vec![k218, a, no, yes]);
        let again = m.bin(b, Bin::Add, lane, k1);
        let flag = m.bool(second_non_uniform);
        let second = m.call(b, heap, vec![k218, again, no, flag]);
        m.call(b, sink, vec![k0, first, second]);
        m.terminate(b, Term::Ret);
        m.optimise(REUSE);
        let index = |m: &Module, h: V| {
            let V::Inst(i) = h else { panic!("a handle") };
            let Op::Call(_, args) = &m.insts[i as usize].op else { panic!("a call") };
            args[1]
        };
        (index(&m, first), index(&m, second))
    }

    /// Two joins of the same value `x` from both sides of a branch, each the index of a heap
    /// handle, the handles' non-uniform marks `flags`: the two handles' indices and `x` after
    /// [`FOLD`].
    fn folded_join_indices(flags: [bool; 2]) -> (V, V, V) {
        let mut m = Module::default();
        let (i32t, void) = (m.int(32), m.void());
        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);
        let tid_ty = m.func_ty(i32t, vec![i32t, i32t]);
        m.ptr(tid_ty);
        let tid = m.function("dx.op.threadIdInGroup.i32", tid_ty, Some(Attr::ReadNone), false);
        let bool_t = m.int(1);
        let heap_ty = m.func_ty(i32t, vec![i32t, i32t, bool_t, bool_t]);
        m.ptr(heap_ty);
        let heap = m.function("dx.op.createHandleFromHeap", heap_ty, Some(Attr::ReadNone), false);
        let sink_ty = m.func_ty(void, vec![i32t, i32t, i32t]);
        m.ptr(sink_ty);
        let sink = m.function("dx.op.sink", sink_ty, Some(Attr::NoUnwind), false);
        let b = m.new_block();
        let (k95, k0, k1, k218) = (m.i32(95), m.i32(0), m.i32(1), m.i32(218));
        let x = m.call(b, tid, vec![k95, k0]);
        let y = m.call(b, tid, vec![k95, k1]);
        let cond = m.cmp(b, pred::IULT, x, y);
        let (then, other, join) = (m.new_block(), m.new_block(), m.new_block());
        m.terminate(b, Term::CondBr(cond, then, other));
        m.terminate(then, Term::Br(join));
        m.terminate(other, Term::Br(join));
        let no = m.bool(false);
        let mut handles = Vec::new();
        for flag in flags {
            let index = m.phi(join, i32t);
            m.set_phi(index, vec![(x, then), (x, other)]);
            let flag = m.bool(flag);
            handles.push(m.call(join, heap, vec![k218, index, no, flag]));
        }
        m.call(join, sink, vec![k0, handles[0], handles[1]]);
        m.terminate(join, Term::Ret);
        m.optimise(FOLD);
        let index = |m: &Module, h: V| {
            let V::Inst(i) = h else { panic!() };
            let Op::Call(_, args) = &m.insts[i as usize].op else { panic!() };
            args[1]
        };
        (index(&m, handles[0]), index(&m, handles[1]), x)
    }

    #[test]
    fn fold_keeps_joins_of_one_value_apart_by_heap_index_kind() {
        // Of two kinds: one join becomes `x`, the other stays, so the two indices differ.
        for flags in [[false, true], [true, false]] {
            let (a, b, x) = folded_join_indices(flags);
            assert_ne!(a, b, "{flags:?}");
            assert_ne!(a == x, b == x, "{flags:?}: exactly one join folds");
        }
        // Of one kind: both are `x`.
        for flags in [[false, false], [true, true]] {
            let (a, b, x) = folded_join_indices(flags);
            assert!(a == x && b == x, "{flags:?}");
        }
    }

    #[test]
    fn the_index_of_a_non_uniform_heap_handle_is_kept_apart_from_an_equal_uniform_one() {
        // A size query's handle and the loads' handle of one buffer (amdxc64 crash).
        let (a, b) = handle_indices(false);
        assert_ne!(a, b);
        // Of one kind: merged as before.
        let (a, b) = handle_indices(true);
        assert_eq!(a, b);
    }
}

#[cfg(test)]
#[path = "../../../tests/dxil_opt/hoist.rs"]
mod hoist_tests;

#[cfg(test)]
#[path = "../../../tests/dxil_opt/reconciled.rs"]
mod reconciled_tests;

#[cfg(test)]
#[path = "../../../tests/dxil_opt/p69.rs"]
mod p69_tests;
