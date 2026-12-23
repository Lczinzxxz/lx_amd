use super::*;

fn source(m: &mut Module, block: usize, name: &str, ty: Ty, attr: Attr) -> V {
    let fty = m.func_ty(ty, vec![]);
    m.ptr(fty);
    let f = m.function(name, fty, Some(attr), false);
    m.call(block, f, vec![])
}

fn inst(v: V) -> u32 {
    let V::Inst(i) = v else { panic!("expected instruction: {v:?}") };
    i
}

#[test]
fn expression_probes_survive_collisions_growth_and_removal() {
    let mut m = Module::default();
    let block = m.new_block();
    let ty = m.int(32);
    let a = source(&mut m, block, "fixture.argument", ty, Attr::ReadNone);
    let mut known = ExprTable::<false>::default();
    let mut local = ExprTable::<true>::default();
    let mut entries = Vec::new();
    // Force equal hashes and start the probe chain at the end of the table.
    for n in 1..70 {
        let b = m.i32(n);
        let id = inst(m.bin(block, Bin::Xor, a, b));
        let entry = ExprEntry { hash: 127, inst: id };
        let key = m.key(id).unwrap();
        assert_eq!(known.find_or_insert(&m, entry, &key), None);
        assert_eq!(local.find_or_insert(&m, entry, &key), None);
        entries.push(entry);
    }
    for &entry in entries.iter().step_by(2).rev() {
        known.remove(entry);
    }
    for &entry in entries.iter().skip(1).step_by(2) {
        let key = m.key(entry.inst).unwrap();
        assert_eq!(known.find_or_insert(&m, entry, &key), Some(V::Inst(entry.inst)));
    }
    local.clear();
    for &entry in &entries {
        let key = m.key(entry.inst).unwrap();
        assert_eq!(local.find_or_insert(&m, entry, &key), None);
    }
}

#[test]
fn dominator_facts_keep_each_siblings_comparison_outcome() {
    let mut m = Module::default();
    let [entry, t, f] = std::array::from_fn(|_| m.new_block());
    let ty = m.int(32);
    let a = source(&mut m, entry, "fixture.x", ty, Attr::ReadNone);
    let b = source(&mut m, entry, "fixture.y", ty, Attr::ReadNone);
    let c = m.cmp(entry, pred::SLT, a, b);
    m.terminate(entry, Term::CondBr(c, t, f));
    let bit = m.int(1);
    let void = m.void();
    let sink_ty = m.func_ty(void, vec![bit]);
    m.ptr(sink_ty);
    let sink = m.function("fixture.consume", sink_ty, Some(Attr::NoUnwind), false);
    let stores = [t, f].map(|block| {
        let swapped = m.cmp(block, pred::SGT, b, a);
        let call = m.call(block, sink, vec![swapped]);
        m.terminate(block, Term::Ret);
        call
    });
    m.optimise(FACTS | REUSE);
    for (call, expected) in stores.into_iter().zip([true, false]) {
        let expected = m.bool(expected);
        assert_eq!(m.call_args(call, "fixture.consume").unwrap(), [expected]);
    }
}

#[test]
fn a_write_clears_the_local_read_table() {
    let mut m = Module::default();
    let block = m.new_block();
    let ty = m.int(32);
    let void = m.void();
    let first = source(&mut m, block, "fixture.read", ty, Attr::ReadOnly);
    let duplicate = source(&mut m, block, "fixture.read", ty, Attr::ReadOnly);
    let write = source(&mut m, block, "fixture.write", void, Attr::NoUnwind);
    let later = source(&mut m, block, "fixture.read", ty, Attr::ReadOnly);
    m.terminate(block, Term::Ret);
    m.optimise(LOADS);
    let body = &m.blocks[block].body;
    assert!(!body.contains(&inst(duplicate)));
    assert_eq!(body, &[inst(first), inst(write), inst(later)]);
}

#[test]
fn diamond_preserves_float_bits_and_other_predecessors() {
    let mut m = Module::default();
    let [entry, branch, t, f, bypass, join] = std::array::from_fn(|_| m.new_block());
    let int = m.int(32);
    let value = source(&mut m, entry, "fixture.index", int, Attr::ReadNone);
    let zero = m.i32(0);
    let flag = m.cmp(entry, pred::NE, value, zero);
    m.terminate(entry, Term::CondBr(flag, branch, bypass));
    let negative = m.cmp(branch, pred::SLT, value, zero);
    m.terminate(branch, Term::CondBr(negative, t, f));
    for b in [t, f, bypass] {
        m.terminate(b, Term::Br(join));
    }
    let float = m.float();
    let phi = m.phi(join, float);
    let (minus_zero, nan, plus_zero) = (m.f32(0x8000_0000), m.f32(0x7FC0_1234), m.f32(0));
    m.set_phi(phi, vec![(minus_zero, t), (nan, f), (plus_zero, bypass)]);
    m.terminate(join, Term::Ret);
    let mut reached = m.reached();
    let mut preds = m.predecessor_counts(&reached);

    assert!(m.fold_simple_diamonds(&mut reached, &mut preds));
    assert_eq!(reached, [true, true, false, false, true, true]);
    assert_eq!(preds, m.predecessor_counts(&reached));
    assert!(matches!(m.term(branch), Some(Term::Br(to)) if to == join));
    let Op::Phi(incoming) = &m.insts[inst(phi) as usize].op else { panic!("expected phi") };
    let [(kept, kept_from), (choice, from)] = incoming[..] else { panic!("expected two edges") };
    assert_eq!((kept, kept_from, from), (plus_zero, bypass, branch));
    assert!(matches!(m.insts[inst(choice) as usize].op, Op::Select(c, a, b)
        if (c, a, b) == (negative, minus_zero, nan)));
}

#[test]
fn diamond_leaves_guarded_reads_and_shifts_in_place() {
    for use_shift in [false, true] {
        let mut m = Module::default();
        let [entry, t, f, join] = std::array::from_fn(|_| m.new_block());
        let int = m.int(32);
        let value = source(&mut m, entry, "fixture.index", int, Attr::ReadNone);
        let zero = m.i32(0);
        let negative = m.cmp(entry, pred::SLT, value, zero);
        m.terminate(entry, Term::CondBr(negative, t, f));
        let on_false = if use_shift {
            m.bin(f, Bin::LShr, value, value)
        } else {
            source(&mut m, f, "fixture.guarded_read", int, Attr::ReadOnly)
        };
        m.terminate(t, Term::Br(join));
        m.terminate(f, Term::Br(join));
        let phi = m.phi(join, int);
        m.set_phi(phi, vec![(value, t), (on_false, f)]);
        m.terminate(join, Term::Ret);
        let mut reached = m.reached();
        let mut preds = m.predecessor_counts(&reached);
        assert!(!m.fold_simple_diamonds(&mut reached, &mut preds));
        assert!(m.blocks[f].body.contains(&inst(on_false)));
    }
}
