use super::{Arg, Block, Inst};

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) struct Set(pub [u64; 4]);

impl Set {
    pub(crate) const ALL: Self = Self([u64::MAX; 4]);

    pub(crate) fn has(&self, r: u16) -> bool {
        r < 256 && self.0[usize::from(r / 64)] >> (r % 64) & 1 != 0
    }

    pub(crate) fn put(&mut self, r: u16) {
        if r < 256 {
            self.0[usize::from(r / 64)] |= 1 << (r % 64);
        }
    }

    pub(crate) fn cut(&mut self, r: u16) {
        if r < 256 {
            self.0[usize::from(r / 64)] &= !(1 << (r % 64));
        }
    }

    /// The words a run of up to 64 registers lies in, and its bits there.
    fn run(range: std::ops::Range<u16>) -> [(usize, u64); 2] {
        let (first, count) = (usize::from(range.start), u32::from(range.end - range.start));
        let bits = u64::MAX.checked_shr(64 - count).unwrap_or(0);
        let (word, shift) = (first / 64, first as u32 % 64);
        [(word, bits << shift), (word + 1, bits.checked_shr(64 - shift).unwrap_or(0))]
    }

    pub(crate) fn put_run(&mut self, range: std::ops::Range<u16>) {
        for (word, bits) in Self::run(range) {
            if let Some(own) = self.0.get_mut(word) {
                *own |= bits;
            }
        }
    }

    fn cut_run(&mut self, range: std::ops::Range<u16>) {
        for (word, bits) in Self::run(range) {
            if let Some(own) = self.0.get_mut(word) {
                *own &= !bits;
            }
        }
    }

    pub(crate) fn join(&mut self, other: &Self) {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            *a |= b;
        }
    }

    pub(crate) fn without(&self, other: &Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] & !other.0[i]))
    }

    pub(crate) fn members(self) -> impl Iterator<Item = u16> {
        self.0.into_iter().zip([0, 64, 128, 192]).flat_map(|(mut word, first)| {
            std::iter::from_fn(move || {
                let r = (word != 0).then(|| word.trailing_zeros() as u16)?;
                word &= word - 1;
                Some(first + r)
            })
        })
    }

    pub(crate) fn meet(&mut self, other: &Self) {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            *a &= b;
        }
    }
}

pub(crate) fn back(set: &mut Set, inst: &Inst) {
    for d in &inst.defs {
        set.cut_run(d.sgprs());
    }
    for a in &inst.args {
        set.put_run(a.sgprs());
    }
}

pub(crate) fn whole(inst: &Inst) -> bool {
    inst.format.vector() && inst.extra.0[1] == 0 && inst.extra.0[2] == 0
}

pub(crate) fn back_vector(set: &mut Set, inst: &Inst, full: bool) {
    if full && whole(inst) {
        for d in &inst.defs {
            set.cut_run(d.vgprs());
        }
    }
    for a in &inst.args {
        set.put_run(a.vgprs());
    }
}

pub(crate) fn exits(blocks: &[Block], entry: &[Set], b: usize) -> Set {
    let mut set = Set::default();
    for &next in &blocks[b].next {
        set.join(&entry[next]);
    }
    set
}

/// `step` puts registers in and takes registers out, whatever the others are: what a whole block does is then known
/// from what it leaves of no register and of all.
pub(crate) fn entries(blocks: &[Block], step: impl Fn(&mut Set, &Inst)) -> Vec<Set> {
    let through: Vec<(Set, Set)> = blocks
        .iter()
        .map(|block| {
            let (mut put, mut kept) = (Set::default(), Set::ALL);
            for inst in block.insts.iter().rev() {
                step(&mut put, inst);
                step(&mut kept, inst);
            }
            (put, kept)
        })
        .collect();
    let mut entry = vec![Set::default(); blocks.len()];
    let mut again = true;
    while again {
        again = false;
        for b in (0..blocks.len()).rev() {
            let mut set = exits(blocks, &entry, b);
            let (put, kept) = &through[b];
            set.meet(kept);
            set.join(put);
            if set != entry[b] {
                entry[b] = set;
                again = true;
            }
        }
    }
    entry
}

pub(crate) fn after(insts: &[Inst], end: Set, step: impl Fn(&mut Set, &Inst)) -> Vec<Set> {
    let mut sets = vec![end; insts.len() + 1];
    let mut set = end;
    for (i, inst) in insts.iter().enumerate().rev() {
        step(&mut set, inst);
        sets[i] = set;
    }
    sets
}

pub(crate) fn reached(blocks: &[Block]) -> Vec<bool> {
    let mut seen = vec![false; blocks.len()];
    let mut list = vec![0];
    while let Some(b) = list.pop() {
        if !std::mem::replace(&mut seen[b], true) {
            list.extend(&blocks[b].next);
        }
    }
    seen
}

pub(crate) fn preceding(blocks: &[Block]) -> Vec<Vec<usize>> {
    let mut from = vec![Vec::new(); blocks.len()];
    for (b, block) in blocks.iter().enumerate() {
        for &next in &block.next {
            from[next].push(b);
        }
    }
    from
}

pub(crate) struct Free {
    list: Vec<u16>,
}

impl Free {
    pub(crate) fn new(busy: &Set, held: &Set, limit: u16) -> Self {
        Self { list: (0..limit).filter(|&r| !busy.has(r) && !held.has(r)).collect() }
    }

    pub(crate) fn one(&mut self) -> Option<u16> {
        self.list.pop()
    }

    pub(crate) fn pair(&mut self) -> Option<u16> {
        let at = self.list.windows(2).rposition(|w| w[0] % 2 == 0 && w[1] == w[0] + 1)?;
        let first = self.list.remove(at);
        self.list.remove(at);
        Some(first)
    }

    pub(crate) fn four(&mut self) -> Option<u16> {
        let at = self.list.windows(4).rposition(|w| w[0] % 4 == 0 && w[3] == w[0] + 3)?;
        let first = self.list[at];
        self.list.drain(at..at + 4);
        Some(first)
    }

    pub(crate) fn mask(&mut self, dwords: u8) -> Option<Arg> {
        let r = if dwords == 2 { self.pair() } else { self.one() }?;
        Some(super::s(r, dwords))
    }
}
