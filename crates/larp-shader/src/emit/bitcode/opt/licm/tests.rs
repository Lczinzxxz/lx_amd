use super::*;

    struct Kit {
        m: Module,
        b: usize,
        reads: V,
        writes: V,
    }

    fn kit() -> Kit {
        let mut m = Module::default();
        let i32t = m.int(32);
        let void = m.void();
        let fty = m.func_ty(i32t, vec![i32t, i32t]);
        m.ptr(fty);
        let reads = m.function("dx.op.bufferLoad.i32", fty, Some(Attr::ReadOnly), false);
        let writes = m.function("dx.op.bufferStore.i32", fty, Some(Attr::NoUnwind), false);
        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);
        let b = m.new_block();
        Kit {
            m,
            b,
            reads,
            writes,
        }
    }

    #[test]
    fn licm_hoists_pure_invariants_splits_cond_entry_and_respects_traps() {
        // Part 1: conditional entry + nested invariant chain + safe vs unsafe div/rem + reads/lanes.
        let build = || {
            let mut k = kit();
            let i32t = k.m.int(32);
            let fty = k.m.func_ty(i32t, vec![i32t, i32t]);
            let inp = k.m.function("dx.op.loadInput.i32", fty, Some(Attr::ReadNone), false);
            let cb = k.m.function("dx.op.cbufferLoadLegacy.i32", fty, Some(Attr::ReadOnly), false);
            let wave = k.m.function("dx.op.waveReadLaneFirst.i32", fty, Some(Attr::NoUnwind), false);
            let (k0, k1, k3, k7, km1) = (
                k.m.i32(0),
                k.m.i32(1),
                k.m.i32(3),
                k.m.i32(7),
                k.m.i32(u32::MAX),
            );
            let n = k.m.call(k.b, inp, vec![k0, k0]);
            let a = k.m.call(k.b, inp, vec![k1, k0]);
            let d = k.m.call(k.b, inp, vec![k1, k1]); // potentially 0!
            let enter = k.m.cmp(k.b, pred::IUGT, n, k0);
            let (head, exit) = (k.m.new_block(), k.m.new_block());
            k.m.terminate(k.b, Term::CondBr(enter, head, exit));

            let idx = k.m.phi(head, i32t);
            let acc = k.m.phi(head, i32t);
            // Pure loop-invariant chain enters the lazily split preheader.
            let inv1 = k.m.bin(head, Bin::Mul, a, k3);
            let inv2 = k.m.bin(head, Bin::Add, inv1, k7);
            let inv_div_safe = k.m.bin(head, Bin::UDiv, inv2, k3);
            let inv_cb = k.m.call(head, cb, vec![k0, k1]);
            // Negative controls include reads, wave operations and unsafe divisions.
            let unsafe_udiv = k.m.bin(head, Bin::UDiv, a, d);
            let unsafe_sdiv_m1 = k.m.bin(head, Bin::SDiv, a, km1);
            let mem_read = k.m.call(head, k.reads, vec![k0, k1]);
            let lane_op = k.m.call(head, wave, vec![a, k1]);
            // Combine everything into loop accumulator.
            let t0 = k.m.bin(head, Bin::Add, acc, inv_div_safe);
            let t1 = k.m.bin(head, Bin::Add, t0, inv_cb);
            let t2 = k.m.bin(head, Bin::Add, t1, mem_read);
            let t3 = k.m.bin(head, Bin::Add, t2, lane_op);
            let t4 = k.m.bin(head, Bin::Xor, t3, unsafe_udiv);
            let next_acc = k.m.bin(head, Bin::Xor, t4, unsafe_sdiv_m1);
            let next_idx = k.m.bin(head, Bin::Add, idx, k1);
            let more = k.m.cmp(head, pred::IULT, next_idx, n);
            k.m.terminate(head, Term::CondBr(more, head, exit));
            k.m.set_phi(idx, vec![(k0, k.b), (next_idx, head)]);
            k.m.set_phi(acc, vec![(k0, k.b), (next_acc, head)]);

            let final_acc = k.m.phi(exit, i32t);
            k.m.set_phi(final_acc, vec![(k0, k.b), (next_acc, head)]);
            k.m.call(exit, k.writes, vec![k0, final_acc]);
            k.m.terminate(exit, Term::Ret);
            (k.m, k.b, head, inv1, inv2, inv_div_safe, inv_cb, unsafe_udiv, unsafe_sdiv_m1, mem_read, lane_op)
        };

        let (mut m, entry, head, inv1, inv2, inv_div_safe, inv_cb, unsafe_udiv, unsafe_sdiv_m1, mem_read, lane_op) =
            build();
        m.optimise(LICM);
        // Edge `entry -> head` must have been split into a new preheader block.
        let Some(Term::CondBr(_, ph, _)) = m.blocks[entry].term else {
            panic!("entry should stay CondBr");
        };
        assert_ne!(ph, head, "conditional entry must split a dedicated preheader");
        assert!(matches!(m.blocks[ph].term, Some(Term::Br(h)) if h == head));
        let inst_id = |v: V| match v {
            V::Inst(i) => i,
            _ => unreachable!(),
        };
        // Invariant chain hoisted to `ph` in definition order!
        for v in [inv1, inv2, inv_div_safe] {
            assert!(m.blocks[ph].body.contains(&inst_id(v)), "{v:?} should be hoisted to preheader");
            assert!(!m.blocks[head].body.contains(&inst_id(v)), "{v:?} should leave loop header");
        }
        // Negative controls stayed inside `head`!
        for v in [unsafe_udiv, unsafe_sdiv_m1, inv_cb, mem_read, lane_op] {
            assert!(m.blocks[head].body.contains(&inst_id(v)), "{v:?} must NOT be hoisted");
            assert!(!m.blocks[ph].body.contains(&inst_id(v)), "{v:?} must NOT be in preheader");
        }
        // Header phis updated to reference `ph` instead of `entry`!
        for &p in &m.blocks[head].phis {
            let Op::Phi(inc) = &m.insts[p as usize].op else { panic!() };
            assert!(inc.iter().any(|&(_, from)| from == ph), "phi must name split preheader");
            assert!(!inc.iter().any(|&(_, from)| from == entry), "phi must not name stale entry");
        }
        m.write();

        // Part 2: nested loop hoists doubly-invariant expression out of BOTH loops.
        let mut k = kit();
        let i32t = k.m.int(32);
        let (k0, k1, k4) = (k.m.i32(0), k.m.i32(1), k.m.i32(4));
        let x = k.m.call(k.b, k.reads, vec![k0, k1]);
        let (outer, inner, outer_latch, exit) = (
            k.m.new_block(),
            k.m.new_block(),
            k.m.new_block(),
            k.m.new_block(),
        );
        k.m.terminate(k.b, Term::Br(outer));
        let oi = k.m.phi(outer, i32t);
        k.m.terminate(outer, Term::Br(inner));
        let ii = k.m.phi(inner, i32t);
        let dbl_inv = k.m.bin(inner, Bin::Add, x, k4);
        let use_it = k.m.bin(inner, Bin::Add, dbl_inv, ii);
        k.m.call(inner, k.writes, vec![ii, use_it]);
        let next_ii = k.m.bin(inner, Bin::Add, ii, k1);
        let in_more = k.m.cmp(inner, pred::IULT, next_ii, k4);
        k.m.terminate(inner, Term::CondBr(in_more, inner, outer_latch));
        k.m.set_phi(ii, vec![(k0, outer), (next_ii, inner)]);
        let next_oi = k.m.bin(outer_latch, Bin::Add, oi, k1);
        let out_more = k.m.cmp(outer_latch, pred::IULT, next_oi, k4);
        k.m.terminate(outer_latch, Term::CondBr(out_more, outer, exit));
        k.m.set_phi(oi, vec![(k0, k.b), (next_oi, outer_latch)]);
        k.m.terminate(exit, Term::Ret);
        k.m.optimise(LICM);
        assert!(
            k.m.blocks[k.b].body.contains(&inst_id(dbl_inv)),
            "doubly-invariant op must hoist all the way to entry"
        );
        assert!(!k.m.blocks[outer].body.contains(&inst_id(dbl_inv)));
        assert!(!k.m.blocks[inner].body.contains(&inst_id(dbl_inv)));
        k.m.write();
    }

