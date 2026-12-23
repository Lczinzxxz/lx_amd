//! The loop-invariant DXIL pass from Darner, restricted to value-only
//! operations. LX keeps descriptor and memory reads in their original blocks.

use super::*;

struct Loop {
    header: usize,
    inside: Vec<bool>,
}

impl Module {
    pub(super) fn lift_loop_invariants(&mut self) -> bool {
        if self.blocks.len() < 2 {
            return false;
        }
        let mut tree = self.dominator_tree();
        let mut loops: Vec<_> = self.loop_regions(&tree).into_iter()
            .map(|(header, inside)| Loop { header, inside })
            .collect();
        if loops.is_empty() {
            return false;
        }
        // Hoist inner loops first so an outer loop can move an expression
        // a second time when its operands also dominate the outer entry.
        loops.sort_by_key(|lp| (lp.inside.iter().filter(|&&in_loop| in_loop).count(), lp.header));
        let effects = self.effects();
        let mut defs = vec![usize::MAX; self.insts.len()];
        for &block in &tree.order {
            for &i in self.blocks[block].phis.iter().chain(&self.blocks[block].body) {
                defs[i as usize] = block;
            }
        }
        let mut changed = false;
        for index in 0..loops.len() {
            let header = loops[index].header;
            let mut incoming = tree.preds[header].iter().copied().filter(|&p| !loops[index].inside[p]);
            let Some(entry) = incoming.next() else { continue };
            if incoming.next().is_some() {
                continue;
            }
            let mut preheader = match self.blocks[entry].term {
                Some(Term::Br(to)) if to == header => Some(entry),
                Some(Term::CondBr(_, yes, no)) if (yes == header) != (no == header) => None,
                _ => continue,
            };
            let bodies: Vec<_> = tree.order.iter().copied().filter(|&b| loops[index].inside[b]).collect();
            loop {
                let mut moved = false;
                for &block in &bodies {
                    let mut body = std::mem::take(&mut self.blocks[block].body);
                    body.retain(|&i| {
                        if !self.can_lift_value(i, &effects) {
                            return true;
                        }
                        let before = preheader.unwrap_or(entry);
                        let mut invariant = true;
                        for_each_operand(&self.insts[i as usize].op, |value| {
                            if let V::Inst(operand) = value {
                                let block = defs[operand as usize];
                                invariant &= block != usize::MAX
                                    && !loops[index].inside[block]
                                    && tree.dominates(block, before);
                            }
                        });
                        if !invariant {
                            return true;
                        }
                        let target = *preheader.get_or_insert_with(|| {
                            self.split_loop_entry(entry, header, index, &mut loops, &mut tree)
                        });
                        self.blocks[target].body.push(i);
                        defs[i as usize] = target;
                        moved = true;
                        false
                    });
                    self.blocks[block].body = body;
                }
                if !moved {
                    break;
                }
                changed = true;
            }
        }
        changed
    }

    fn can_lift_value(&self, i: u32, effects: &[Effect]) -> bool {
        match &self.insts[i as usize].op {
            Op::Bin(Bin::UDiv | Bin::URem, _, rhs) => self.int_k(*rhs).is_some_and(|(_, value)| value != 0),
            Op::Bin(Bin::SDiv, _, rhs) => self.int_k(*rhs).is_some_and(|(bits, value)| {
                value != 0 && signed(bits, value) != -1
            }),
            Op::Bin(..) | Op::Cast(..) | Op::Cmp(..) | Op::Select(..) | Op::Extract(..) => true,
            Op::Call(f, _) if effects[*f as usize] == Effect::Pure => {
                let name = self.funcs[*f as usize].name.as_str();
                let Some(dx) = name.strip_prefix("dx.op.") else { return false };
                matches!(dx.split('.').next().unwrap_or(dx),
                    "unary" | "unaryBits" | "binary" | "tertiary" | "quaternary" | "isSpecialFloat"
                    | "legacyF16ToF32" | "legacyF32ToF16" | "makeDouble" | "splitDouble" | "dot2" | "dot3" | "dot4"
                )
            }
            _ => false,
        }
    }

    /// Materialize a preheader on the taken entry edge. The split happens
    /// only when the pass has an instruction to move.
    fn split_loop_entry(
        &mut self,
        entry: usize,
        header: usize,
        index: usize,
        loops: &mut [Loop],
        tree: &mut Tree,
    ) -> usize {
        let Some(Term::CondBr(cond, yes, no)) = self.blocks[entry].term else {
            unreachable!("only conditional entry edges need splitting");
        };
        let new = self.new_block();
        let to = |block| if block == header { new } else { block };
        self.blocks[entry].term = Some(Term::CondBr(cond, to(yes), to(no)));
        self.blocks[new].term = Some(Term::Br(header));
        for &id in &self.blocks[header].phis {
            if let Op::Phi(incoming) = &mut self.insts[id as usize].op {
                for (_, from) in incoming {
                    if *from == entry {
                        *from = new;
                    }
                }
            }
        }
        tree.idom.push(entry);
        tree.idom[header] = new;
        tree.preds.push(vec![entry]);
        for from in &mut tree.preds[header] {
            if *from == entry {
                *from = new;
            }
        }
        tree.children.push(vec![header]);
        for child in &mut tree.children[entry] {
            if *child == header {
                *child = new;
            }
        }
        let position = tree.order.iter().position(|&b| b == header).expect("the loop header is reachable");
        tree.order.insert(position, new);
        for (i, lp) in loops.iter_mut().enumerate() {
            let outer = i != index && lp.inside[entry] && lp.inside[header];
            lp.inside.push(outer);
        }
        new
    }
}


#[cfg(test)]
mod tests;
