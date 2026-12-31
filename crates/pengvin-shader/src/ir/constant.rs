//! Reads of memory the program does not change (`READ_ONLY_BLOCK`: the console's scalar loads) through pointers AMD's
//! Windows compiler holds for constant. It makes one load for the whole wave only where it can prove that no store came
//! before, and never marks a load from an address as unchanging: after any image or buffer store every later one became a
//! load per lane. The push constant class is the one it takes for constant memory. A pointer of that class made from an
//! address is not valid SPIR-V; AMD's driver takes it (`Target::constant_loads`), another need not.
use std::collections::{HashMap, HashSet};

use super::Module;
use super::ops::*;

pub fn run(module: &mut Module) {
    let blocks: HashSet<u32> = module.annotations.iter()
        .filter_map(|(inst, args)| match (inst.op, args) {
            (OP_MEMBER_DECORATE, &[block, 0, DEC_NON_WRITABLE]) => Some(block),
            _ => None,
        })
        .collect();
    // Pointers to those blocks; and by what they point to, the pointers of the constant class there are.
    let mut to_blocks = HashSet::new();
    let mut constant = HashMap::new();
    let mut points_to = HashMap::new();
    for k in 0..module.decls.len() {
        let inst = module.decls.insts[k];
        if inst.op != OP_TYPE_POINTER {
            continue;
        }
        let args = module.decls.args_mut(k);
        points_to.insert(inst.id, args[1]);
        if args[0] == SC_PHYSICAL_STORAGE_BUFFER && blocks.contains(&args[1]) {
            args[0] = SC_PUSH_CONSTANT;
            to_blocks.insert(inst.id);
        } else if args[0] == SC_PUSH_CONSTANT {
            constant.entry(args[1]).or_insert(inst.id);
        }
    }
    if to_blocks.is_empty() {
        return;
    }
    let mut pointers = HashSet::new();
    for k in 0..module.functions.len() {
        let inst = module.functions.insts[k];
        if to_blocks.contains(&inst.ty) {
            pointers.insert(inst.id);
        } else if inst.op == OP_ACCESS_CHAIN && pointers.contains(&module.functions.args(&inst)[0]) {
            let to = points_to[&inst.ty];
            let ty = *constant.entry(to).or_insert_with(|| {
                let id = module.bound;
                module.bound += 1;
                module.decls.push(OP_TYPE_POINTER, 0, id, &[SC_PUSH_CONSTANT, to]);
                id
            });
            module.functions.insts[k].ty = ty;
        }
    }
}
