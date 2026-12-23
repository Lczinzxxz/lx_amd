//! The title's views of its physical pages, as the runtime maps them
//! (`larp_hle` xmem: each allocation of physical pages a section, each
//! mapping a view of consecutive pages of it): which title memory views
//! show now ([`shown`], what makes it readable in place), and which other
//! addresses show the same bytes ([`aliases_of_block`], for the write
//! guards).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

struct Views {
    /// By address: bytes, the section's handle, the offset in it.
    views: BTreeMap<usize, (usize, usize, u64)>,
    /// By section bytes, one 64 KiB block at a time (section, offset): the
    /// addresses of the views' blocks that show them. The title maps the
    /// same physical pages at more than one address (Bink's video planes:
    /// once for the GPU, once 0x600000000 lower for its decoder), and the
    /// write guards must guard every address a block shows at
    /// ([`aliases_of_block`]).
    by_bytes: BTreeMap<(usize, u64), Aliases>,
}

static VIEWS: Mutex<Views> = Mutex::new(Views { views: BTreeMap::new(), by_bytes: BTreeMap::new() });

/// The unit of [`Views::by_bytes`]: the write guards' block.
const ALIAS_BLOCK: usize = 64 << 10;

impl Views {
    /// Adds (or, with `add` false, removes) the blocks of the view at `at`
    /// to [`Views::by_bytes`]. Views not aligned to blocks are left out.
    fn index(&mut self, at: usize, (len, section, offset): (usize, usize, u64), add: bool) {
        if at % ALIAS_BLOCK != 0 || offset % ALIAS_BLOCK as u64 != 0 {
            return;
        }
        for i in 0..len / ALIAS_BLOCK {
            let key = (section, offset + (i * ALIAS_BLOCK) as u64);
            let address = at + i * ALIAS_BLOCK;
            if add {
                match self.by_bytes.get_mut(&key) {
                    Some(set) => {
                        set.insert(address);
                    }
                    None => {
                        self.by_bytes.insert(key, Aliases::One(address));
                    }
                }
            } else if let Some(set) = self.by_bytes.get_mut(&key) {
                set.remove(address);
                if set.is_empty() {
                    self.by_bytes.remove(&key);
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Aliases {
    One(usize),
    Small([usize; 4], u8),
    Many(BTreeSet<usize>),
}

impl Aliases {
    fn len(&self) -> usize {
        match self {
            Self::One(_) => 1,
            Self::Small(_, len) => *len as usize,
            Self::Many(set) => set.len(),
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self, Self::Small(_, 0))
    }

    fn contains(&self, addr: usize) -> bool {
        match self {
            Self::One(a) => *a == addr,
            Self::Small(arr, len) => arr[..*len as usize].binary_search(&addr).is_ok(),
            Self::Many(set) => set.contains(&addr),
        }
    }

    fn iter(&self) -> AliasesIter<'_> {
        match self {
            Self::One(a) => AliasesIter::One(std::iter::once(*a)),
            Self::Small(arr, len) => AliasesIter::Small(arr[..*len as usize].iter()),
            Self::Many(set) => AliasesIter::Many(set.iter()),
        }
    }

    fn insert(&mut self, addr: usize) -> bool {
        match self {
            Self::One(a) => {
                if *a == addr {
                    return false;
                }
                let next = if addr < *a {
                    Self::Small([addr, *a, 0, 0], 2)
                } else {
                    Self::Small([*a, addr, 0, 0], 2)
                };
                *self = next;
                true
            }
            Self::Small(arr, len) => {
                let n = *len as usize;
                if n == 0 {
                    *self = Self::One(addr);
                    return true;
                }
                match arr[..n].binary_search(&addr) {
                    Ok(_) => false,
                    Err(pos) => {
                        if n < 4 {
                            arr.copy_within(pos..n, pos + 1);
                            arr[pos] = addr;
                            *len += 1;
                        } else {
                            let mut set = BTreeSet::from(*arr);
                            set.insert(addr);
                            *self = Self::Many(set);
                        }
                        true
                    }
                }
            }
            Self::Many(set) => set.insert(addr),
        }
    }

    fn remove(&mut self, addr: usize) -> bool {
        match self {
            Self::One(a) => {
                if *a == addr {
                    *self = Self::Small([0; 4], 0);
                    true
                } else {
                    false
                }
            }
            Self::Small(arr, len) => {
                let n = *len as usize;
                match arr[..n].binary_search(&addr) {
                    Err(_) => false,
                    Ok(pos) => {
                        arr.copy_within(pos + 1..n, pos);
                        arr[n - 1] = 0;
                        let new_n = n - 1;
                        if new_n == 1 {
                            *self = Self::One(arr[0]);
                        } else {
                            *len = new_n as u8;
                        }
                        true
                    }
                }
            }
            Self::Many(set) => {
                if !set.remove(&addr) {
                    return false;
                }
                if set.len() <= 4 {
                    let mut arr = [0usize; 4];
                    let mut n = 0;
                    for &v in set.iter() {
                        arr[n] = v;
                        n += 1;
                    }
                    *self = if n == 1 {
                        Self::One(arr[0])
                    } else {
                        Self::Small(arr, n as u8)
                    };
                }
                true
            }
        }
    }
}

enum AliasesIter<'a> {
    One(std::iter::Once<usize>),
    Small(std::slice::Iter<'a, usize>),
    Many(std::collections::btree_set::Iter<'a, usize>),
}

impl Iterator for AliasesIter<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        match self {
            Self::One(it) => it.next(),
            Self::Small(it) => it.next().copied(),
            Self::Many(it) => it.next().copied(),
        }
    }
}

#[cfg(test)]
mod aliases_tests {
    use super::*;

    fn as_vec(a: &Aliases) -> Vec<usize> {
        a.iter().collect()
    }

    #[test]
    fn aliases_insert_remove_promotion_demotion_parity() {
        let mut a = Aliases::One(30);
        assert!(matches!(a, Aliases::One(30)));
        assert_eq!(a.len(), 1);
        assert!(!a.is_empty());
        assert!(a.contains(30));
        assert!(!a.insert(30));

        assert!(a.insert(10));
        assert!(matches!(a, Aliases::Small([10, 30, 0, 0], 2)));
        assert!(a.insert(40));
        assert!(a.insert(20));
        assert_eq!(as_vec(&a), vec![10, 20, 30, 40]);
        assert!(!a.insert(20));

        assert!(a.insert(25));
        assert!(matches!(a, Aliases::Many(_)));
        assert_eq!(a.len(), 5);
        assert_eq!(as_vec(&a), vec![10, 20, 25, 30, 40]);
        assert!(a.insert(5));
        assert_eq!(as_vec(&a), vec![5, 10, 20, 25, 30, 40]);

        assert!(!a.remove(999));
        assert!(a.remove(25));
        assert!(matches!(a, Aliases::Many(_)));
        assert!(a.remove(5));
        assert!(matches!(a, Aliases::Small([10, 20, 30, 40], 4)));
        assert_eq!(as_vec(&a), vec![10, 20, 30, 40]);

        assert!(a.remove(20));
        assert!(a.remove(40));
        assert_eq!(as_vec(&a), vec![10, 30]);
        assert!(a.remove(10));
        assert!(matches!(a, Aliases::One(30)));
        assert!(a.remove(30));
        assert!(a.is_empty());
        assert_eq!(a.len(), 0);
        assert!(as_vec(&a).is_empty());

        assert!(a.insert(77));
        assert!(matches!(a, Aliases::One(77)));
    }

    #[test]
    fn aliases_matches_btreeset_across_mixed_operations() {
        let mut model = BTreeSet::new();
        let mut a = Aliases::Small([0; 4], 0);
        let mut state: u64 = 0x1234_5678_9abc_def0;
        for _ in 0..500 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let val = ((state >> 32) as usize) % 12;
            let op = (state >> 24) & 3;
            if op < 2 {
                assert_eq!(a.insert(val), model.insert(val));
            } else {
                assert_eq!(a.remove(val), model.remove(&val));
            }
            assert_eq!(a.len(), model.len());
            assert_eq!(a.is_empty(), model.is_empty());
            assert_eq!(as_vec(&a), model.iter().copied().collect::<Vec<_>>());
            for probe in 0..12 {
                assert_eq!(a.contains(probe), model.contains(&probe));
            }
        }
    }
}

/// The other addresses (block starts) whose views show the same section
/// bytes as the block at `block` (a block start), if a view holds it.
pub(crate) fn aliases_of_block(block: usize) -> Vec<usize> {
    let v = views();
    let Some((&base, &(_, section, offset))) = v.views.range(..=block).next_back().filter(|(b, w)| **b + w.0 > block)
    else {
        return Vec::new();
    };
    let key = (section, offset + (block - base) as u64);
    v.by_bytes
        .get(&key)
        .map(|set| set.iter().filter(|&a| a != block).collect())
        .unwrap_or_default()
}

fn views() -> std::sync::MutexGuard<'static, Views> {
    VIEWS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The runtime mapped `[at, at + len)` as a view of `section` from
/// `offset` on. Call after [`crate::title_memory_remapped`] of the range.
pub fn title_memory_view(at: usize, len: usize, section: usize, offset: u64) {
    {
        let mut v = views();
        if let Some(old) = v.views.insert(at, (len, section, offset)) {
            v.index(at, old, false);
        }
        v.index(at, (len, section, offset), true);
    }
    // Writable from now on: guarded blocks at other addresses of these
    // bytes are noted written (`crate::watch`; not under our lock, which
    // the guards take after their own).
    crate::watch::views_mapped(at, len);
}

/// What `[at, at + len)` showed is gone ([`crate::title_memory_remapped`]):
/// the views that touch it are forgotten (the runtime tells again those it
/// maps anew).
pub(crate) fn views_gone(at: usize, len: usize) {
    let mut v = views();
    // (An empty range would also give `range` below a start past its end,
    // which panics.)
    if len == 0 || v.views.is_empty() {
        return;
    }
    let end = at.saturating_add(len);
    let first = v.views.range(..=at).next_back().filter(|(base, view)| *base + view.0 > at).map(|(base, _)| *base);
    let gone: Vec<usize> = first.into_iter().chain(v.views.range(at.saturating_add(1)..end).map(|(base, _)| *base)).collect();
    for base in gone {
        if let Some(view) = v.views.remove(&base) {
            v.index(base, view, false);
        }
    }
}

/// Whether views the runtime mapped show every byte of `[at, at + len)`
/// now (`crate::safecopy::read`: what makes a step's source readable
/// in place). Holds only while the caller excludes changes of the mapping
/// over the range (`crate::watch::title_memory_reading_now`).
pub(crate) fn shown(at: usize, len: usize) -> bool {
    let v = views();
    let end = at.saturating_add(len.max(1));
    let Some((&base, &(bytes, ..))) = v.views.range(..=at).next_back().filter(|(base, view)| *base + view.0 > at) else {
        return false;
    };
    let mut reached = base + bytes;
    while reached < end {
        let Some(&(bytes, ..)) = v.views.get(&reached) else {
            return false;
        };
        reached += bytes;
    }
    true
}
