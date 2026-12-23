//! Driver workarounds for two specific Radeon programs, from Bogdy V2.4's
//! `amd_branches` (adapted there from iceboerg00/bogdy-amd 5414ec2,
//! LeagueRaINi's bogdy-amd #1026 and hodenbaer's #1489): off unless
//! `LARP_AMD_BRANCHES=1`, and then only on an AMD host and only for the two
//! programs below. Every other program, and WARP, keeps its usual control flow,
//! including the lifetimes of the handles of divergent loops. Bogdy also
//! rewrites negated branch conditions in every program of an AMD host
//! (`BOGDY_AMD_PLAIN_BRANCHES`); that is not carried over.
//!
//! - The shadow classifier (`9991e29feaa26e3e`) loses direct light on an
//!   RX 7800 XT when a branch consumes `xor i1 c, true`: [`Module::branch_on_plain_conditions`].
//! - The skinning program (`dd24ff46af3ae6ee`): RDNA 3 can take the wrong
//!   side of a repeated count test after a record search:
//!   [`Module::fold_ped_search`].
//!
//! The switch is in `LATER_SWITCHES` (part of the shader cache key only when set).

use super::{Module, Op, Term, V, pred};

/// Whether `LARP_AMD_BRANCHES` asks for the workarounds (`1`, `on`, `true`).
pub(super) fn asked() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LARP_AMD_BRANCHES")
            .ok()
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true"))
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum AmdBranches {
    Off,
    Classifier,
    Skinning,
}

impl AmdBranches {
    pub(super) fn for_shader(amd: bool, hash: u64) -> Self {
        match (amd, hash) {
            (true, 0x9991e29feaa26e3e) => Self::Classifier,
            (true, 0xdd24ff46af3ae6ee) => Self::Skinning,
            _ => Self::Off,
        }
    }
}

impl Module {
    /// The shadow classifier loses direct light on an RX 7800 XT when a
    /// branch consumes `xor i1 c, true`. Keep the edges and phi predecessors
    /// identical by exchanging the destinations once per negation.
    pub(super) fn branch_on_plain_conditions(&mut self) -> bool {
        let mut changed = false;
        for b in 0..self.blocks.len() {
            let Some(Term::CondBr(mut c, mut t, mut f)) = self.blocks[b].term else {
                continue;
            };
            if t == f {
                continue;
            }
            while let Some(inner) = self.negated_bit(c) {
                c = inner;
                std::mem::swap(&mut t, &mut f);
                changed = true;
            }
            self.blocks[b].term = Some(Term::CondBr(c, t, f));
        }
        changed
    }

    /// RDNA 3 can take the wrong side of a repeated count test after a
    /// record search (LeagueRaINi, upstream#1026, upstream#1162).
    /// A record other than -1 proves the first search ran. Fold only the
    /// repeated branch. Keeping the skip edge into the join is important:
    /// otherwise REUSE can share a handle from inside the divergent search
    /// loop with code after it, losing lanes on some compilers.
    pub(super) fn fold_ped_search(&mut self) -> bool {
        if self.blocks.is_empty() {
            return false;
        }
        let tree = self.dominator_tree();
        // Depth in the dominator tree, for the common dominator of two blocks.
        let mut depth = vec![0usize; self.blocks.len()];
        for &b in &tree.order {
            if b != 0 && tree.idom[b] != usize::MAX {
                depth[b] = depth[tree.idom[b]] + 1;
            }
        }
        let compare = |test: V, k: u32| {
            let V::Inst(i) = test else { return None };
            let Op::Cmp(op, a, b) = self.insts[i as usize].op else {
                return None;
            };
            if !matches!(op, pred::EQ | pred::NE) {
                return None;
            }
            let constant = Some((32, u64::from(k)));
            if self.int_k(a) == constant {
                Some((b, op == pred::EQ))
            } else if self.int_k(b) == constant {
                Some((a, op == pred::EQ))
            } else {
                None
            }
        };
        for &join in &tree.order {
            let Some(Term::CondBr(test, yes, no)) = self.blocks[join].term else {
                continue;
            };
            let Some((V::Inst(phi), equal)) = compare(test, u32::MAX) else {
                continue;
            };
            let found = if equal { no } else { yes };
            if yes == no
                || found == 0
                || tree.preds[found][..] != [join]
                || !self.blocks[join].phis.contains(&phi)
            {
                continue;
            }
            let Op::Phi(incoming) = &self.insts[phi as usize].op else {
                continue;
            };
            let missing = |v| self.int_k(v) == Some((32, u64::from(u32::MAX)));
            if !incoming.iter().any(|&(v, _)| missing(v))
                || incoming.len() != tree.preds[join].len()
                || incoming
                    .iter()
                    .any(|&(_, from)| !tree.preds[join].contains(&from))
                || tree.preds[join]
                    .iter()
                    .any(|p| !incoming.iter().any(|(_, from)| from == p))
            {
                continue;
            }
            // Every incoming edge that could give a record must be on the
            // non-empty side of the same count test. Search its dominators.
            let Some(mut arm) = incoming
                .iter()
                .filter_map(|&(v, from)| (!missing(v)).then_some(from))
                .reduce(|a, b| tree.common_dominator(a, b, &depth))
            else {
                continue;
            };
            while arm != 0 {
                if let [first] = tree.preds[arm][..]
                    && tree.dominates(first, join)
                    && !tree.dominates(arm, join)
                    && let Some(Term::CondBr(c, t, f)) = self.blocks[first].term
                    && t != f
                    && let Some((V::Inst(_), empty)) = compare(c, 0)
                    && arm == (if empty { f } else { t })
                    && let Some((again, t, f)) =
                        tree.order.iter().find_map(|&b| match self.blocks[b].term {
                            Some(Term::CondBr(test, t, f))
                                if test == c && t != f && tree.dominates(found, b) =>
                            {
                                Some((b, t, f))
                            }
                            _ => None,
                        })
                {
                    let known = self.bool(!empty);
                    self.blocks[again].term = Some(Term::CondBr(known, t, f));
                    return true;
                }
                let up = tree.idom[arm];
                if up == arm || up == usize::MAX {
                    break;
                }
                arm = up;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::super::opt::{FACTS, FOLD};
    use super::*;
    use crate::emit::bitcode::{Attr, Bin};

    /// The shape of dd24ff46af3ae6ee's two record searches, cut down: `count == 0` skips
    /// the first search with "not found" (-1), the join of that with what it found is asked
    /// whether it is -1, and the "found" side tests `count == 0` again (or, without
    /// `second_on_same_test`, another value). Returns the module and the blocks (skip, body,
    /// work, exit).
    fn searches(second_on_same_test: bool) -> (Module, [usize; 4]) {
        let mut m = Module::default();
        let i32t = m.int(32);
        let tid_ty = m.func_ty(i32t, vec![i32t, i32t]);
        let tid_fn = m.function("dx.op.threadId.i32", tid_ty, Some(Attr::ReadNone), false);
        let void_ty = m.void();
        let barrier_ty = m.func_ty(void_ty, vec![i32t, i32t]);
        let barrier_fn = m.function("dx.op.barrier", barrier_ty, Some(Attr::NoUnwind), false);
        let [entry, skip, search, join, body, skip2, work, exit] = [(); 8].map(|_| m.new_block());
        let (op_tid, op_bar, zero, one, seven, none) = (
            m.i32(93),
            m.i32(80),
            m.i32(0),
            m.i32(1),
            m.i32(7),
            m.i32(u32::MAX),
        );
        let count = m.call(entry, tid_fn, vec![op_tid, zero]);
        let empty = m.cmp(entry, pred::EQ, count, zero);
        m.terminate(entry, Term::CondBr(empty, skip, search));
        m.terminate(skip, Term::Br(join));
        let found = m.bin(search, Bin::Add, count, one);
        m.terminate(search, Term::Br(join));
        let record = m.phi(join, i32t);
        m.set_phi(record, vec![(none, skip), (found, search)]);
        let some = m.cmp(join, pred::NE, none, record);
        m.terminate(join, Term::CondBr(some, body, exit));
        let again = if second_on_same_test {
            empty
        } else {
            m.cmp(body, pred::EQ, count, seven)
        };
        m.bin(body, Bin::Add, record, one);
        m.terminate(body, Term::CondBr(again, skip2, work));
        m.terminate(skip2, Term::Br(exit));
        m.call(work, barrier_fn, vec![op_bar, one]);
        m.terminate(work, Term::Br(exit));
        m.terminate(exit, Term::Ret);
        (m, [skip, body, work, exit])
    }

    #[test]
    fn a_test_made_again_behind_a_not_found_join_is_folded() {
        let (mut m, [skip, body, work, exit]) = searches(true);
        let Some(Term::CondBr(_, skip2, _)) = m.term(body) else { unreachable!() };
        let Some(Term::Br(join)) = m.term(skip) else { unreachable!() };
        assert!(m.fold_ped_search());
        // The skip still joins the record search; the repeated test is now "not empty".
        assert!(matches!(m.term(skip), Some(Term::Br(to)) if to == join));
        assert!(
            matches!(m.term(body), Some(Term::CondBr(c, t, f)) if t == skip2 && f == work && m.int_k(c) == Some((1, 0))),
            "the repeated count test is known to be false on the found side"
        );
        assert!(matches!(m.term(work), Some(Term::Br(to)) if to == exit));
        assert!(!m.fold_ped_search());
    }

    #[test]
    fn other_hosts_keep_the_test_made_again() {
        let (mut m, [_, body, ..]) = searches(true);
        m.optimise_with_branches(FOLD | FACTS, AmdBranches::for_shader(false, 0xdd24ff46af3ae6ee));
        assert!(matches!(m.term(body), Some(Term::CondBr(..))));
    }

    #[test]
    fn a_not_found_join_without_a_test_made_again_is_left_alone() {
        let (mut m, [skip, body, ..]) = searches(false);
        let (unchanged, _) = searches(false);
        assert!(!m.fold_ped_search());
        assert!(matches!(
            (m.term(skip), unchanged.term(skip)),
            (Some(Term::Br(a)), Some(Term::Br(b))) if a == b
        ));
        assert!(matches!(m.term(body), Some(Term::CondBr(..))));
    }

    #[test]
    fn workarounds_are_scoped_to_the_vendor_and_program() {
        use AmdBranches::{Classifier, Off, Skinning};
        for (hash, expected) in [
            (0x9991e29feaa26e3e, Classifier),
            (0xdd24ff46af3ae6ee, Skinning),
            (0x67353810417f6c19, Off),
            (0, Off),
        ] {
            assert_eq!(AmdBranches::for_shader(true, hash), expected);
            assert_eq!(AmdBranches::for_shader(false, hash), Off);
        }
    }

    #[test]
    fn classifier_exchanges_targets_and_preserves_the_loop_phi() {
        let mut m = Module::default();
        let [entry, head, end] = [(); 3].map(|_| m.new_block());
        let i1 = m.int(1);
        let cond = m.phi(head, i1);
        let yes = m.bool(true);
        m.terminate(entry, Term::Br(head));
        let not = m.bin(head, Bin::Xor, yes, cond);
        m.set_phi(cond, vec![(yes, entry), (not, head)]);
        m.terminate(head, Term::CondBr(not, head, end));
        m.terminate(end, Term::Ret);
        assert!(m.branch_on_plain_conditions());
        assert!(
            matches!(m.term(head), Some(Term::CondBr(c, t, f)) if (c, t, f) == (cond, end, head))
        );
        assert!(!m.branch_on_plain_conditions());
        let V::Inst(p) = cond else { unreachable!() };
        assert!(
            matches!(&m.insts[p as usize].op, Op::Phi(inc) if inc.as_slice() == [(yes, entry), (not, head)])
        );
    }

    #[test]
    fn an_empty_search_that_can_still_supply_a_record_keeps_the_count_test() {
        let (mut m, [skip, body, ..]) = searches(true);
        let Some(Term::Br(join)) = m.term(skip) else {
            unreachable!()
        };
        let extra = m.new_block();
        let zero = m.i32(0);
        let one = m.i32(1);
        let phi = m.blocks[join].phis[0] as usize;
        let Op::Phi(ref mut incoming) = m.insts[phi].op else {
            unreachable!()
        };
        incoming.push((one, extra));
        let gate = m.cmp(skip, pred::EQ, zero, one);
        m.blocks[skip].term = Some(Term::CondBr(gate, join, extra));
        m.terminate(extra, Term::Br(join));

        let Some(Term::CondBr(before, ..)) = m.term(body) else {
            unreachable!()
        };
        assert!(!m.fold_ped_search());
        assert!(matches!(m.term(body), Some(Term::CondBr(after, ..)) if after == before));
    }

    #[test]
    fn the_fold_preserves_exit_phis_and_join_values_used_after_the_search() {
        let (mut m, [skip, _, _, exit]) = searches(true);
        let Some(Term::Br(join)) = m.term(skip) else {
            unreachable!()
        };
        let i32t = m.int(32);
        let z = m.i32(0);
        let p = m.phi(exit, i32t);
        let tree = m.dominator_tree();
        let expected: Vec<_> = tree.preds[exit].iter().map(|&from| (z, from)).collect();
        m.set_phi(p, expected.clone());
        let record = V::Inst(m.blocks[join].phis[0]);
        let one = m.i32(1);
        let sum = m.bin(exit, Bin::Add, record, one);
        assert!(m.fold_ped_search());
        assert!(matches!(m.term(skip), Some(Term::Br(b)) if b == join));
        let V::Inst(phi) = p else { unreachable!() };
        let Op::Phi(incoming) = &m.insts[phi as usize].op else {
            unreachable!()
        };
        assert_eq!(incoming, &expected);
        let V::Inst(add) = sum else { unreachable!() };
        assert!(matches!(m.insts[add as usize].op, Op::Bin(Bin::Add, v, _) if v == record));
    }
}
