//! Large pixel shaders for AMD's Windows compiler.
//!
//! That compiler marks everything a lookup with an implicit mip level or a quad swap is computed from, and walks a web of
//! phis anew for each marked value: a shader of 240,000 words takes 170 s, where the rest of the compiler needs 3 s
//! (`notes/windows-findings.md`, section 5). Here those operations say the same with plain subgroup shuffles, which are
//! not marked: a lookup gets the gradients of its quad's first three pixels, a swap becomes a shuffle.
//!
//! The marking is also what keeps helper pixels running. One derivative of the pixel's position after the last of these
//! operations does that instead: all that can come before it runs for whole quads, and it hangs on nothing itself.
use std::collections::HashMap;

use super::ops::*;
use super::{Code, Module, flow};

/// Words of code from which the marking costs more than the rewrite: 150,000 take 2.4 s as they are, 210,000 over 80 s.
const LARGE: usize = 160_000;

/// The bits of a derivative that never comes: a NaN with a payload no card makes.
const NEVER: u32 = 0x7fc1_2345;

const OP_DPDX: u32 = 207;

pub(crate) fn run(module: &mut Module) {
    if super::spirv::size(&module.functions) >= LARGE {
        rewrite(module);
    }
}

fn quad_op(op: u32) -> bool {
    matches!(op, OP_IMAGE_SAMPLE_IMPLICIT_LOD | OP_IMAGE_SAMPLE_DREF_IMPLICIT_LOD | OP_GROUP_NON_UNIFORM_QUAD_SWAP)
}

/// Whether a value of `code` may be computed for the pixels on screen alone: the compiler leaves whole quads for these,
/// and may then compute what lies around them without the helper pixels.
fn writes_memory(code: &Code) -> bool {
    code.iter().any(|(inst, args)| match inst.op {
        OP_IMAGE_WRITE | OP_ATOMIC_EXCHANGE..=OP_ATOMIC_XOR => true,
        OP_STORE => args.len() > 2,
        _ => false,
    })
}

/// The module's types, constants and inputs: the one that is there, or a new one.
struct Declared<'a> {
    module: &'a mut Module,
}

impl Declared<'_> {
    fn find(&mut self, op: u32, ty: u32, args: &[u32]) -> u32 {
        let found = self.module.decls.iter().find(|(inst, have)| inst.op == op && inst.ty == ty && *have == args).map(|(inst, _)| inst.id);
        found.unwrap_or_else(|| {
            let id = self.module.fresh();
            self.module.decls.push(op, ty, id, args);
            id
        })
    }

    fn built_in(&mut self, built_in: u32, vector: u32, flat: bool) -> u32 {
        let of = |(inst, args): (&super::Inst, &[u32])| (inst.op == OP_DECORATE && args.len() == 3 && args[1] == DEC_BUILTIN && args[2] == built_in).then(|| args[0]);
        if let Some(id) = self.module.annotations.iter().find_map(of) {
            return id;
        }
        let ptr = self.find(OP_TYPE_POINTER, 0, &[SC_INPUT, vector]);
        let id = self.module.fresh();
        self.module.decls.push(OP_VARIABLE, ptr, id, &[SC_INPUT]);
        self.module.annotations.push(OP_DECORATE, 0, 0, &[id, DEC_BUILTIN, built_in]);
        if flat {
            self.module.annotations.push(OP_DECORATE, 0, 0, &[id, DEC_FLAT]);
        }
        self.module.interface.push(id);
        id
    }
}

/// Where the derivative goes, and what function that is in.
struct Anchors {
    /// The function's place in the code, first and last.
    within: (usize, usize),
    /// The blocks, by their label's place.
    blocks: Vec<usize>,
}

/// The first block after the last quad operation that all of them lead to and more than one path enters, so that the
/// compiler does not join it with theirs and move the derivative up. Without such a block, those that return.
fn anchors(code: &Code) -> Option<Anchors> {
    let mut found = None;
    for (begin, end) in flow::functions(code) {
        let blocks = flow::blocks_of(code, begin, end);
        let holds = |block: &flow::Block| code.insts[block.start..block.end].iter().any(|inst| quad_op(inst.op));
        let from: Vec<usize> = (0..blocks.len()).filter(|&b| holds(&blocks[b])).collect();
        let Some(&last) = from.last() else { continue };
        if found.is_some() {
            return None;
        }
        let mut led_to_by = vec![0usize; blocks.len()];
        for &start in &from {
            let mut met = vec![false; blocks.len()];
            let mut walk = blocks[start].succs.clone();
            while let Some(b) = walk.pop() {
                if !std::mem::replace(&mut met[b], true) {
                    led_to_by[b] += 1;
                    walk.extend(&blocks[b].succs);
                }
            }
        }
        let common = (last + 1..blocks.len()).find(|&b| led_to_by[b] == from.len() && blocks[b].preds.len() > 1);
        let places: Vec<usize> = match common {
            Some(b) => vec![b],
            None => (0..blocks.len()).filter(|&b| code.insts[blocks[b].end - 1].op == OP_RETURN).collect(),
        };
        found = Some(Anchors { within: (begin, end), blocks: places.into_iter().map(|b| blocks[b].start).collect() });
    }
    found.filter(|anchors| !anchors.blocks.is_empty())
}

struct Emit {
    code: Code,
    bound: u32,
}

impl Emit {
    fn value(&mut self, op: u32, ty: u32, args: &[u32]) -> u32 {
        let id = self.bound;
        self.bound += 1;
        self.code.push(op, ty, id, args);
        id
    }
}

fn rewrite(module: &mut Module) {
    if module.model != EXEC_MODEL_FRAGMENT || writes_memory(&module.functions) {
        return;
    }
    let Some(anchors) = anchors(&module.functions) else { return };
    let mut types: HashMap<u32, (u32, Vec<u32>)> = HashMap::new();
    let mut constants: HashMap<u32, u32> = HashMap::new();
    let mut type_of: HashMap<u32, u32> = HashMap::new();
    for (inst, args) in module.decls.iter() {
        if inst.ty == 0 {
            types.insert(inst.id, (inst.op, args.to_vec()));
        } else {
            type_of.insert(inst.id, inst.ty);
            if inst.op == OP_CONSTANT && args.len() == 1 {
                constants.insert(inst.id, args[0]);
            }
        }
    }
    type_of.extend(module.functions.insts.iter().filter(|inst| inst.ty != 0).map(|inst| (inst.id, inst.ty)));
    // The output the derivative hangs on, once each value is made: a float vector.
    let output = module.decls.iter().find_map(|(inst, args)| {
        (inst.op == OP_VARIABLE && args.first() == Some(&SC_OUTPUT)).then_some(())?;
        let vector = types.get(&inst.ty)?.1.get(1).copied()?;
        let (OP_TYPE_VECTOR, parts) = types.get(&vector).map(|(op, args)| (*op, args))? else { return None };
        let (OP_TYPE_FLOAT, width) = types.get(&parts[0]).map(|(op, args)| (*op, args))? else { return None };
        (width.first() == Some(&32)).then_some((inst.id, vector))
    });
    let Some((output, output_type)) = output else { return };

    let mut d = Declared { module };
    let u32_ty = d.find(OP_TYPE_INT, 0, &[32, 0]);
    let f32_ty = d.find(OP_TYPE_FLOAT, 0, &[32]);
    let bool_ty = d.find(OP_TYPE_BOOL, 0, &[]);
    let vectors = [f32_ty, d.find(OP_TYPE_VECTOR, 0, &[f32_ty, 2]), d.find(OP_TYPE_VECTOR, 0, &[f32_ty, 3])];
    let vec4 = d.find(OP_TYPE_VECTOR, 0, &[f32_ty, 4]);
    let [none, one, two, three, corner, never] = [0, 1, 2, 3, !3, NEVER].map(|value| d.find(OP_CONSTANT, u32_ty, &[value]));
    let zero = d.find(OP_CONSTANT, f32_ty, &[0]);
    let lane = d.built_in(BUILTIN_SUBGROUP_LOCAL_INVOCATION_ID, u32_ty, true);
    let position = d.built_in(BUILTIN_FRAG_COORD, vec4, false);
    let local = d.find(OP_TYPE_POINTER, 0, &[SC_FUNCTION, u32_ty]);
    let kept = module.fresh();
    module.capabilities.insert(CAP_GROUP_NON_UNIFORM_SHUFFLE);

    let code = std::mem::take(&mut module.functions);
    let mut out = Emit { code: Code::with_capacity(code.len() + 4096), bound: module.bound };
    let mut declared = false;
    let mut anchor = false;
    for (k, (inst, args)) in code.iter().enumerate() {
        let inside = (anchors.within.0..=anchors.within.1).contains(&k);
        if anchor && matches!(inst.op, OP_RETURN | OP_SELECTION_MERGE | OP_LOOP_MERGE | OP_BRANCH | OP_BRANCH_CONDITIONAL | OP_SWITCH | OP_UNREACHABLE) {
            anchor = false;
            let at = out.value(OP_LOAD, vec4, &[position]);
            let x = out.value(OP_COMPOSITE_EXTRACT, f32_ty, &[at, 0]);
            let across = out.value(OP_DPDX, f32_ty, &[x]);
            let bits = out.value(OP_BITCAST, u32_ty, &[across]);
            out.code.push(OP_STORE, 0, 0, &[kept, bits]);
        }
        match inst.op {
            OP_RETURN if inside => {
                let bits = out.value(OP_LOAD, u32_ty, &[kept]);
                let came = out.value(OP_I_EQUAL, bool_ty, &[bits, never]);
                let whole = out.value(OP_LOAD, output_type, &[output]);
                let part = out.value(OP_COMPOSITE_EXTRACT, f32_ty, &[whole, 0]);
                let part = out.value(OP_SELECT, f32_ty, &[came, zero, part]);
                let whole = out.value(OP_COMPOSITE_INSERT, output_type, &[part, whole, 0]);
                out.code.push(OP_STORE, 0, 0, &[output, whole]);
            }
            OP_GROUP_NON_UNIFORM_QUAD_SWAP => {
                let by = [one, two, three][constants[&args[2]] as usize];
                let this = out.value(OP_LOAD, u32_ty, &[lane]);
                let other = out.value(OP_BITWISE_XOR, u32_ty, &[this, by]);
                out.code.push_for(inst, OP_GROUP_NON_UNIFORM_SHUFFLE, inst.ty, inst.id, &[args[0], args[1], other]);
                continue;
            }
            OP_IMAGE_SAMPLE_IMPLICIT_LOD | OP_IMAGE_SAMPLE_DREF_IMPLICIT_LOD => {
                let fixed = if inst.op == OP_IMAGE_SAMPLE_IMPLICIT_LOD { 2 } else { 3 };
                let mask = args.get(fixed).copied().unwrap_or(IMG_OP_NONE);
                let mut rest = args.get(fixed + 1..).unwrap_or_default();
                let image = types[&type_of[&args[0]]].1[0];
                let dims = match types[&image].1[1] {
                    0 | 5 => 1,
                    2 | 3 => 3,
                    _ => 2,
                };
                let vector = vectors[dims - 1];
                let mut at = args[1];
                let have = match &types[&type_of[&at]] {
                    (OP_TYPE_VECTOR, parts) => parts[1] as usize,
                    _ => 1,
                };
                if have != dims {
                    at = if dims == 1 {
                        out.value(OP_COMPOSITE_EXTRACT, f32_ty, &[at, 0])
                    } else {
                        let parts: Vec<u32> = [at, at].into_iter().chain(0..dims as u32).collect();
                        out.value(OP_VECTOR_SHUFFLE, vector, &parts)
                    };
                }
                let scope = three;
                let this = out.value(OP_LOAD, u32_ty, &[lane]);
                let first = out.value(OP_BITWISE_AND, u32_ty, &[this, corner]);
                let start = out.value(OP_GROUP_NON_UNIFORM_SHUFFLE, vector, &[scope, at, first]);
                let bias = (mask & IMG_OP_BIAS != 0).then(|| {
                    let (&bias, others) = rest.split_first().unwrap();
                    rest = others;
                    out.value(OP_GLSL + GLSL_EXP2, f32_ty, &[bias])
                });
                let gradients = [one, two].map(|step| {
                    let next = out.value(OP_BITWISE_OR, u32_ty, &[first, step]);
                    let there = out.value(OP_GROUP_NON_UNIFORM_SHUFFLE, vector, &[scope, at, next]);
                    let slope = out.value(OP_F_SUB, vector, &[there, start]);
                    match bias {
                        Some(scale) if dims == 1 => out.value(OP_F_MUL, vector, &[slope, scale]),
                        Some(scale) => {
                            let scale = out.value(OP_COMPOSITE_CONSTRUCT, vector, &vec![scale; dims]);
                            out.value(OP_F_MUL, vector, &[slope, scale])
                        }
                        None => slope,
                    }
                });
                let mut ops = args[..fixed].to_vec();
                ops.push(mask & !IMG_OP_BIAS | IMG_OP_GRAD);
                ops.extend(gradients);
                ops.extend_from_slice(rest);
                out.code.push_for(inst, inst.op + 1, inst.ty, inst.id, &ops);
                continue;
            }
            _ => {}
        }
        out.code.copy(&code, inst);
        if inst.op == OP_LABEL && inside {
            if !declared {
                declared = true;
                out.code.push(OP_VARIABLE, local, kept, &[SC_FUNCTION, none]);
            }
            anchor = anchors.blocks.contains(&k);
        }
    }
    module.bound = out.bound;
    module.functions = out.code;
}

#[cfg(test)]
mod tests {
    use super::super::{builder::Builder, spirv};
    use super::*;

    /// A lookup with a bias in one arm of a branch, then a swap where the arms meet, then a block both lead to.
    fn shader(write: bool) -> Module {
        let mut b = Builder::new(EXEC_MODEL_FRAGMENT, "main");
        let entry = b.alloc_id();
        let [arm, meet, side, end] = [(); 4].map(|()| b.alloc_id());
        let (u32_ty, f32_ty, vec2, vec4) = (b.ty_u32(), b.ty_f32(), b.ty_vec2_f32(), b.ty_vec4_f32());
        let input = b.ty_ptr(SC_INPUT, vec4);
        let place = b.global_var(input, SC_INPUT);
        b.decorate(place, DEC_BUILTIN, &[BUILTIN_FRAG_COORD]);
        let output = b.ty_ptr(SC_OUTPUT, vec4);
        let colour = b.global_var(output, SC_OUTPUT);
        let image = b.ty_image(f32_ty, 1, 0, 0, 0, 1, 0);
        let sampled = b.ty_sampled_image(image);
        let texture = b.ty_ptr(SC_UNIFORM_CONSTANT, sampled);
        let texture = b.global_var(texture, SC_UNIFORM_CONSTANT);
        let at = b.load(vec4, place);
        let coord = b.emit_res(OP_VECTOR_SHUFFLE, vec2, &[at, at, 0, 1]);
        let x = b.emit_res(OP_COMPOSITE_EXTRACT, f32_ty, &[at, 0]);
        let bits = b.emit_res(OP_BITCAST, u32_ty, &[x]);
        let zero = b.const_u32(0);
        let boolean = b.ty_bool();
        let on = b.emit_res(OP_I_EQUAL, boolean, &[bits, zero]);
        b.emit(OP_SELECTION_MERGE, &[meet, 0]);
        b.emit(OP_BRANCH_CONDITIONAL, &[on, arm, meet]);
        b.label(arm);
        let texture = b.load(sampled, texture);
        let texel = b.emit_res(OP_IMAGE_SAMPLE_IMPLICIT_LOD, vec4, &[texture, coord, IMG_OP_BIAS, x]);
        b.store(colour, texel);
        b.emit(OP_BRANCH, &[meet]);
        b.label(meet);
        let scope = b.const_u32(SCOPE_SUBGROUP);
        let swapped = b.emit_res(OP_GROUP_NON_UNIFORM_QUAD_SWAP, u32_ty, &[scope, bits, zero]);
        let on = b.emit_res(OP_I_EQUAL, boolean, &[swapped, zero]);
        b.emit(OP_SELECTION_MERGE, &[end, 0]);
        b.emit(OP_BRANCH_CONDITIONAL, &[on, side, end]);
        b.label(side);
        if write {
            let whole = b.emit_res(OP_COMPOSITE_CONSTRUCT, vec4, &[x, x, x, x]);
            b.emit(OP_IMAGE_WRITE, &[image, coord, whole]);
        }
        b.emit(OP_BRANCH, &[end]);
        b.label(end);
        b.emit(OP_RETURN, &[]);
        b.build(entry, None)
    }

    fn count(module: &Module, op: u32) -> usize {
        module.functions.insts.iter().filter(|inst| inst.op == op).count()
    }

    #[test]
    fn quad_operations_become_shuffles_and_one_derivative_follows_them() {
        let mut module = shader(false);
        let end = module.functions.insts.iter().rposition(|inst| inst.op == OP_LABEL).unwrap();
        let end = module.functions.insts[end].id;
        rewrite(&mut module);
        for op in [OP_IMAGE_SAMPLE_IMPLICIT_LOD, OP_GROUP_NON_UNIFORM_QUAD_SWAP] {
            assert_eq!(count(&module, op), 0);
        }
        // three for the lookup's quad, one for the swap
        assert_eq!(count(&module, OP_GROUP_NON_UNIFORM_SHUFFLE), 4);
        let lookup = module.functions.iter().find(|(inst, _)| inst.op == OP_IMAGE_SAMPLE_EXPLICIT_LOD).unwrap();
        assert_eq!((lookup.1.len(), lookup.1[2]), (5, IMG_OP_GRAD));
        let insts = &module.functions.insts;
        let derivative = insts.iter().position(|inst| inst.op == OP_DPDX).unwrap();
        assert_eq!(count(&module, OP_DPDX), 1);
        assert_eq!(insts[..derivative].iter().rfind(|inst| inst.op == OP_LABEL).unwrap().id, end);
        // every type stays declared once, every id is made once
        let mut types: Vec<_> = module.decls.iter().filter(|(inst, _)| inst.ty == 0 && inst.op != OP_TYPE_STRUCT).map(|(inst, args)| (inst.op, args.to_vec())).collect();
        let all = types.len();
        types.sort();
        types.dedup();
        assert_eq!(types.len(), all);
        let mut ids: Vec<u32> = module.decls.insts.iter().chain(insts).map(|inst| inst.id).filter(|&id| id != 0).collect();
        let all = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!((ids.len(), ids.iter().all(|&id| id < module.bound)), (all, true));
        spirv::write(module);
    }

    #[test]
    fn a_shader_that_writes_memory_or_is_small_stays_as_it_is() {
        for (write, by) in [(true, rewrite as fn(&mut Module)), (false, run)] {
            let mut module = shader(write);
            by(&mut module);
            assert_eq!(count(&module, OP_IMAGE_SAMPLE_IMPLICIT_LOD), 1);
            assert_eq!(count(&module, OP_DPDX), 0);
        }
    }
}
