use super::*;

struct Fixture {
    module: Module,
    int: Ty,
    props: Ty,
    cbv: V,
    row_load: V,
    make: V,
    annotate: V,
    store: V,
}

fn function(m: &mut Module, name: &str, ty: Ty, args: Vec<Ty>, attr: Attr) -> V {
    let fty = m.func_ty(ty, args);
    m.ptr(fty);
    m.function(name, fty, Some(attr), false)
}

impl Fixture {
    fn new() -> Self {
        let mut m = Module::default();
        let (int, byte, bit) = (m.int(32), m.int(8), m.int(1));
        let ptr = m.ptr(byte);
        let handle = m.named_struct("dx.types.Handle", vec![ptr]);
        let props = m.named_struct("dx.types.ResourceProperties", vec![int; 2]);
        let binding = m.named_struct("dx.types.ResBind", vec![int, int, int, byte]);
        let row = m.named_struct("dx.types.CBufRet.i32", vec![int; 4]);
        let void = m.void();
        let main = m.func_ty(void, vec![]);
        m.function("main", main, None, true);
        let make = function(&mut m, "dx.op.createHandleFromHeap", handle, vec![int, int, bit, bit], Attr::ReadNone);
        let bind = function(&mut m, "dx.op.createHandleFromBinding", handle, vec![int, binding, int, bit], Attr::ReadNone);
        let annotate = function(&mut m, "dx.op.annotateHandle", handle, vec![int, handle, props], Attr::ReadNone);
        let row_load = function(&mut m, "dx.op.cbufferLoadLegacy.i32", row, vec![int, handle, int], Attr::ReadOnly);
        let store = function(&mut m, "fixture.store", void, vec![handle], Attr::NoUnwind);

        let entry = m.new_block();
        let (zero, space, class, no) = (m.i32(0), m.i32(USER_DATA_SPACE), m.i8(2), m.bool(false));
        let binding = m.aggregate(binding, &[zero, zero, space, class]);
        let op = m.i32(217);
        let cbv = m.call(entry, bind, vec![op, binding, zero, no]);
        let cbv_props = [m.i32(13), m.i32(64)];
        let cbv_props = m.aggregate(props, &cbv_props);
        let op = m.i32(216);
        let cbv = m.call(entry, annotate, vec![op, cbv, cbv_props]);
        Self { module: m, int, props, cbv, row_load, make, annotate, store }
    }

    fn read_user_data(&mut self, block: usize, row: V) -> (V, V) {
        let op = self.module.i32(59);
        let load = self.module.call(block, self.row_load, vec![op, self.cbv, row]);
        (load, self.module.extract(block, load, 0))
    }

    fn lane_index(&mut self, block: usize) -> V {
        let f = function(&mut self.module, "dx.op.waveGetLaneIndex", self.int, vec![self.int], Attr::ReadNone);
        let op = self.module.i32(111);
        self.module.call(block, f, vec![op])
    }

    fn diamond(&mut self, otherwise_returns: bool) -> (usize, usize) {
        let lane = self.lane_index(0);
        let zero = self.module.i32(0);
        let condition = self.module.cmp(0, pred::EQ, lane, zero);
        let yes = self.module.new_block();
        let no = self.module.new_block();
        self.module.terminate(0, Term::CondBr(condition, yes, no));
        self.module.terminate(yes, Term::Ret);
        if otherwise_returns {
            self.module.terminate(no, Term::Ret);
        } else {
            self.module.terminate(no, Term::Br(no));
        }
        (yes, no)
    }

    fn heap(&mut self, block: usize, index: V, non_uniform: bool, kind: u32) -> (V, V) {
        let m = &mut self.module;
        let (is_sampler, non_uniform) = (m.bool(false), m.bool(non_uniform));
        let op = m.i32(218);
        let raw = m.call(block, self.make, vec![op, index, is_sampler, non_uniform]);
        let op = m.i32(216);
        let props = [m.i32(kind), m.i32(0)];
        let props = m.aggregate(self.props, &props);
        let annotated = m.call(block, self.annotate, vec![op, raw, props]);
        m.call(block, self.store, vec![annotated]);
        (raw, annotated)
    }

    fn stored(&self, block: usize) -> Vec<V> {
        let m = &self.module;
        m.blocks[block].body.iter()
            .filter_map(|&id| m.call_args(V::Inst(id), "fixture.store").map(|args| args[0]))
            .collect()
    }
}

fn home(m: &Module, v: V) -> Option<usize> {
    let V::Inst(i) = v else { return None };
    m.blocks.iter().position(|block| block.body.contains(&i))
}

#[test]
fn hoist_merges_uniform_sibling_handles_without_moving_accesses() {
    let mut f = Fixture::new();
    let row = f.module.i32(0);
    let (load, value) = f.read_user_data(0, row);
    let (yes, no) = f.diamond(true);
    let offset = f.module.i32(5);
    let a = f.module.bin(yes, Bin::Add, value, offset);
    let b = f.module.bin(no, Bin::Add, offset, value);
    let (a_raw, a_annotated) = f.heap(yes, a, false, 11);
    let (b_raw, b_annotated) = f.heap(no, b, false, 11);
    let (non_uniform, _) = f.heap(yes, a, true, 11);
    let (_, different_kind) = f.heap(no, b, false, 12);

    f.module.optimise(REUSE | DEAD);
    assert_eq!(home(&f.module, a_raw), Some(yes));
    assert_eq!(home(&f.module, b_raw), Some(no));

    f.module.optimise(HOIST | REUSE | DEAD);
    let use_yes = f.stored(yes);
    let use_no = f.stored(no);
    let shared = use_yes[0];
    assert_eq!((use_yes.len(), use_no.len()), (2, 2));
    assert_eq!(use_no[0], shared, "both original stores keep the same descriptor");
    assert!(shared == a_annotated || shared == b_annotated);
    assert_eq!(home(&f.module, shared), Some(0));
    assert_eq!(home(&f.module, load), Some(0));
    assert_eq!(home(&f.module, non_uniform), Some(yes));
    assert_eq!(home(&f.module, different_kind), Some(no));
    assert_eq!(
        [a_raw, b_raw].into_iter().filter_map(|v| home(&f.module, v)).collect::<Vec<_>>(),
        [0]
    );
    assert!(!f.module.write().is_empty());
}

#[test]
fn hoist_moves_loop_invariants_only_after_their_fixed_inputs() {
    let mut f = Fixture::new();
    let (zero, one, four) = (f.module.i32(0), f.module.i32(1), f.module.i32(4));
    let (load, value) = f.read_user_data(0, zero);
    let head = f.module.new_block();
    let exit = f.module.new_block();
    f.module.terminate(0, Term::Br(head));
    let counter = f.module.phi(head, f.int);
    let next = f.module.bin(head, Bin::Add, counter, one);
    f.module.set_phi(counter, vec![(zero, 0), (next, head)]);
    let more = f.module.cmp(head, pred::IULT, next, four);
    let sum = f.module.bin(head, Bin::Add, value, one);
    let umin = function(&mut f.module, "dx.op.binary.i32", f.int, vec![f.int; 3], Attr::ReadNone);
    let op = f.module.i32(40);
    let bounded = f.module.call(head, umin, vec![op, sum, four]);
    let (fixed, fixed_annotation) = f.heap(head, bounded, false, 11);
    let (varying, _) = f.heap(head, counter, false, 11);
    let (local_load, local) = f.read_user_data(head, zero);
    let (local_handle, _) = f.heap(head, local, false, 11);
    f.module.terminate(head, Term::CondBr(more, head, exit));
    f.module.terminate(exit, Term::Ret);
    f.module.optimise(HOIST);
    for v in [load, sum, bounded, fixed, fixed_annotation] {
        assert_eq!(home(&f.module, v), Some(0), "{v:?}");
    }
    for v in [varying, local_load, local, local_handle] {
        assert_eq!(home(&f.module, v), Some(head), "{v:?}");
    }
    assert_eq!(f.stored(head).len(), 3);
    assert!(!f.module.write().is_empty());
}

#[test]
fn hoist_keeps_handles_below_guards_including_zero_trip_loops() {
    for false_edge_returns in [true, false] {
        let mut f = Fixture::new();
        let (body, skip) = f.diamond(false_edge_returns);
        let index = f.module.i32(6);
        let (guarded, annotation) = f.heap(body, index, false, 11);
        let lane = f.lane_index(body);
        let more = f.module.cmp(body, pred::NE, lane, index);
        f.module.terminate(body, Term::CondBr(more, body, skip));
        let before = f.module.write();
        f.module.optimise(HOIST);
        assert_eq!(home(&f.module, guarded), Some(body));
        assert_eq!(home(&f.module, annotation), Some(body));
        assert_eq!(f.module.write(), before);
    }
}

#[test]
fn hoist_rejects_lane_values_dynamic_reads_and_partial_integer_ops() {
    let mut f = Fixture::new();
    let (yes, no) = f.diamond(true);
    let lane = f.lane_index(0);
    let zero = f.module.i32(0);
    let (_, first) = f.read_user_data(0, zero);
    let dynamic = function(&mut f.module, "fixture.load", f.int, vec![f.int], Attr::ReadOnly);
    let mut kept = Vec::new();
    for block in [yes, no] {
        let div = f.module.bin(block, Bin::UDiv, first, first);
        let shift = f.module.bin(block, Bin::Shl, first, first);
        let read = f.module.call(block, dynamic, vec![zero]);
        let (_, dynamic_row) = f.read_user_data(block, lane);
        for index in [lane, div, shift, read, dynamic_row] {
            let (h, a) = f.heap(block, index, false, 11);
            kept.extend([(h, block), (a, block)]);
        }
    }
    let before = f.module.write();
    f.module.optimise(HOIST);
    for (v, block) in kept {
        assert_eq!(home(&f.module, v), Some(block));
    }
    assert_eq!(f.module.write(), before);
}

#[test]
fn hoist_interns_a_shared_index_dag_without_expanding_it() {
    let mut f = Fixture::new();
    let zero = f.module.i32(0);
    let (_, base) = f.read_user_data(0, zero);
    let (yes, no) = f.diamond(true);
    for block in [yes, no] {
        let mut index = base;
        for _ in 0..160 {
            index = f.module.bin(block, Bin::Add, index, index);
        }
        f.heap(block, index, false, 11);
    }
    f.module.optimise(HOIST | REUSE);
    assert_eq!(f.stored(yes), f.stored(no));
    assert_eq!(home(&f.module, f.stored(yes)[0]), Some(0));
    assert!(!f.module.write().is_empty());
}


#[test]
fn hoist_keeps_descriptors_below_a_possible_discard() {
    let mut f = Fixture::new();
    let (yes, no) = f.diamond(true);
    let bit = f.module.int(1);
    let void = f.module.void();
    let discard = function(&mut f.module, "dx.op.discard", void, vec![f.int, bit], Attr::NoUnwind);
    let (opcode, always) = (f.module.i32(82), f.module.bool(true));
    f.module.call(yes, discard, vec![opcode, always]);
    let index = f.module.i32(7);
    let (early, _) = f.heap(yes, index, false, 11);
    let (late, _) = f.heap(no, index, false, 11);
    let before = f.module.write();
    f.module.optimise(HOIST);
    assert_eq!(home(&f.module, early), Some(yes));
    assert_eq!(home(&f.module, late), Some(no));
    assert_eq!(f.module.write(), before);
}
