use super::*;

fn function(m: &mut Module, name: &str, result: Ty, args: Vec<Ty>, attr: Attr) -> V {
    let ty = m.func_ty(result, args);
    m.ptr(ty);
    m.function(name, ty, Some(attr), false)
}

#[test]
fn select_swaps_bit_patterns_without_exposing_an_arm() {
    let mut m = Module::default();
    let entry = m.new_block();
    let (bit, float, void) = (m.int(1), m.float(), m.void());
    let condition = function(&mut m, "fixture.condition", bit, vec![], Attr::ReadNone);
    let c = m.call(entry, condition, vec![]);
    let truth = m.bool(true);
    let negated = m.bin(entry, Bin::Xor, truth, c);
    let (zero, nan) = (m.f32(0x8000_0000), m.f32(0x7FC0_1234));
    let result = m.select(entry, negated, zero, nan);
    let sink = function(&mut m, "fixture.write", void, vec![float], Attr::NoUnwind);
    let store = m.call(entry, sink, vec![result]);
    m.terminate(entry, Term::Ret);

    m.optimise(FOLD | DEAD);
    let V::Inst(id) = result else { panic!("expected select") };
    assert!(matches!(m.insts[id as usize].op, Op::Select(cond, a, b) if (cond, a, b) == (c, nan, zero)));
    assert_eq!(m.call_args(store, "fixture.write").unwrap(), [result]);
    let V::Inst(negated) = negated else { panic!("expected xor") };
    assert!(!m.blocks[entry].body.contains(&negated));
}

#[test]
fn nested_umin_keeps_the_tightest_bound_and_keeps_dynamic_guards() {
    let mut m = Module::default();
    let entry = m.new_block();
    let (int, void) = (m.int(32), m.void());
    let input = function(&mut m, "fixture.offset", int, vec![], Attr::ReadNone);
    let x = m.call(entry, input, vec![]);
    let min = function(&mut m, "dx.op.binary.i32", int, vec![int; 3], Attr::ReadNone);
    let opcode = m.i32(40);
    let (small, large, guard) = (m.i32(63), m.i32(511), m.i32(0x7FFF_FFC0));
    let tight = m.call(entry, min, vec![opcode, x, small]);
    let loose = m.call(entry, min, vec![opcode, x, large]);
    let redundant = m.call(entry, min, vec![opcode, large, tight]);
    let tighter = m.call(entry, min, vec![opcode, small, loose]);
    let dynamic = m.call(entry, min, vec![opcode, x, guard]);
    let constants = m.call(entry, min, vec![opcode, guard, large]);
    let u_max = m.i32(u32::MAX);
    let high_constants = m.call(entry, min, vec![opcode, u_max, guard]);
    let sink = function(&mut m, "fixture.write", void, vec![int; 5], Attr::NoUnwind);
    let write = m.call(entry, sink, vec![redundant, tighter, dynamic, constants, high_constants]);
    m.terminate(entry, Term::Ret);

    m.optimise(FOLD | DEAD);
    assert_eq!(m.call_args(write, "fixture.write").unwrap(), [tight, tighter, dynamic, large, guard]);
    assert_eq!(m.umin_operands(tight), Some((x, small)));
    assert_eq!(m.umin_operands(tighter), Some((small, x)));
    assert_eq!(m.umin_operands(dynamic), Some((x, guard)));
    let V::Inst(loose) = loose else { panic!("expected min") };
    assert!(!m.blocks[entry].body.contains(&loose));
}
