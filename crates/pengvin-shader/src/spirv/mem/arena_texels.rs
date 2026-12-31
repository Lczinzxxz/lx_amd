//! Formatted buffer loads through the card's own format unit where the driver takes no title V# (`Addresses::Rebased`):
//! texel buffer views of the whole arena, one row of windows a format (`texel::arena`). The V#'s base picks the window and
//! its format the row, once a wave; what the views cannot say (a format without one, swizzles, elements off their own size,
//! other bounds modes) is decoded in software. With `Target::arena_stores` formatted stores go the same way, and loads of
//! programs that write buffers read the storage views, which a compiler does not take for constant. That software is most of what
//! a driver compiles and nearly no program ever runs it, so with `Target::arena_lean` it is left out until a program asks for it. After this tree's own address windows for NVK (`texels.rs`).

use super::*;
use crate::spirv::indexed_abi::NUM_F32;
use crate::spirv::texel::arena;

pub(super) struct ArenaTexels {
    pub v: [u32; 4],
    pub stride: u32,
    pub vindex: u32,
    pub soff: u32,
    pub offset: u16,
    pub known: KnownModes,
    /// Read through the storage views: the program writes buffers.
    pub storage: bool,
}

impl LoweringCtx<'_> {
    /// Whether the program may have written what this load reads: then only the storage views may serve it.
    pub(super) fn arena_load_written(&self, inst: &Instruction) -> bool {
        self.writes_buffers && !self.table_views.buffers.get(&inst.offset).is_some_and(|binding| binding.immutable)
    }

    /// Whether the views may serve this load of title memory.
    pub(super) fn arena_texels(&self, inst: &Instruction, name: &str, flags: [bool; 3], known: KnownModes) -> bool {
        self.arena_views(flags, known)
            && name.contains("_load_format_")
            && !name.contains("_d16")
            && !(self.vertex_extents() && vertex_buffer_load(name))
            && (self.opts.target.arena_stores || !self.arena_load_written(inst))
    }

    /// Whether the storage views may serve this store to title memory.
    pub(super) fn arena_stores(&self, name: &str, flags: [bool; 3], known: KnownModes) -> bool {
        self.opts.target.arena_stores && name.contains("_store_format_") && self.arena_views(flags, known)
    }

    fn arena_views(&self, [offen, idxen, lds]: [bool; 3], known: KnownModes) -> bool {
        self.opts.target.arena_texels
            && self.arena_aligned()
            && self.reads_cannot_fault()
            && self.space == crate::spirv::task::Space::Memory
            && !self.code_space
            && !self.coherent
            && idxen && !offen && !lds
            && known.oob_select.is_none_or(|mode| mode == 1)
            && self.opts.card_check.is_none()
            && self.opts.card_range.is_none()
    }

    /// Whether the views hold the load, and the window and index of its element in them.
    fn arena_texel_at(&mut self, load: &ArenaTexels, format: Option<u8>, comps: usize, active: u32) -> Option<[u32; 3]> {
        let word = self.b.ty_u32();
        let flag = self.b.ty_bool();
        let zero = self.b.const_u32(0);
        let [w0, w1, num_records, w3] = load.v;
        let entry = match format {
            Some(format) => {
                let entry = arena::entry(u32::from(format));
                if entry == arena::NONE {
                    return None;
                }
                self.b.const_u32(entry)
            }
            None => {
                let table = match self.texel_table_var[0] {
                    Some(table) => table,
                    None => {
                        let values: Vec<_> = (0..128).map(|f| self.b.const_u32(arena::entry(f))).collect();
                        let table = self.const_table(word, &values);
                        self.texel_table_var[0] = Some(table);
                        table
                    }
                };
                let format = self.buffer_format(w3, None);
                self.table_entry(table, format)
            }
        };
        // The selectors asked for are the format's own, and OOB_SELECT is 1.
        let mode = if load.known.oob_select.is_some() { 0 } else { arena::OOB };
        let asked = self.b.const_u32((1 << (3 * comps as u32)) - 1 | mode);
        let other = self.b.emit_res(OP_BITWISE_XOR, word, &[w3, entry]);
        let other = self.b.emit_res(OP_BITWISE_AND, word, &[other, asked]);
        // Base, offset and stride are whole elements.
        let by = self.b.const_u32(u32::from(load.offset));
        let over = self.b.emit_res(OP_I_ADD, word, &[load.soff, by]);
        let parts = self.b.emit_res(OP_BITWISE_OR, word, &[w0, over]);
        let parts = self.b.emit_res(OP_BITWISE_OR, word, &[parts, load.stride]);
        let below = self.entry_field(entry, arena::MASK_AT, 4);
        let odd = self.b.emit_res(OP_BITWISE_AND, word, &[parts, below]);
        let not = self.b.emit_res(OP_BITWISE_OR, word, &[other, odd]);
        let ok = self.b.emit_res(OP_I_EQUAL, flag, &[not, zero]);

        let shift = self.entry_field(entry, arena::SHIFT_AT, 3);
        let row = self.entry_field(entry, arena::ROW_AT, 6);
        let window = {
            let [two, five, seven, thirty] = [2, 5, 7, 30].map(|k| self.b.const_u32(k));
            let low = self.b.emit_res(OP_SHIFT_RIGHT_LOGICAL, word, &[w0, thirty]);
            let high = self.b.emit_res(OP_BITFIELD_U_EXTRACT, word, &[w1, zero, five]);
            let high = self.b.emit_res(OP_SHIFT_LEFT_LOGICAL, word, &[high, two]);
            let row = self.b.emit_res(OP_SHIFT_LEFT_LOGICAL, word, &[row, seven]);
            let window = self.b.emit_res(OP_BITWISE_OR, word, &[row, high]);
            self.b.emit_res(OP_BITWISE_OR, word, &[window, low])
        };
        let inside = self.b.const_u32((1 << arena::LOG_WINDOW) - 1);
        let first = self.b.emit_res(OP_BITWISE_AND, word, &[w0, inside]);
        let first = self.b.emit_res(OP_I_ADD, word, &[first, over]);
        let first = self.b.emit_res(OP_SHIFT_RIGHT_LOGICAL, word, &[first, shift]);
        let step = self.b.emit_res(OP_SHIFT_RIGHT_LOGICAL, word, &[load.stride, shift]);
        let at = self.b.emit_res(OP_I_MUL, word, &[load.vindex, step]);
        let at = self.b.emit_res(OP_I_ADD, word, &[first, at]);
        // Out of range the card itself gives zero, or one for SEL_1: an index past every view asks for that.
        let kept = self.b.emit_res(OP_U_LESS_THAN, flag, &[load.vindex, num_records]);
        let kept = self.b.emit_res(OP_LOGICAL_AND, flag, &[active, kept]);
        if super::super::target::read_counts()[0] != 0 {
            let wide = self.b.ty_u64();
            let (zero64, low) = (self.b.const_u64(0), self.b.const_u32(0xffff));
            let high = self.b.emit_res(OP_BITWISE_AND, word, &[w1, low]);
            let two = self.b.ty_vec(word, 2);
            let base = self.b.composite_construct(two, &[w0, high]);
            let base = self.b.bitcast(wide, base);
            let rows = self.b.emit_res(OP_I_MUL, word, &[load.vindex, load.stride]);
            let rows = self.b.emit_res(OP_I_ADD, word, &[rows, over]);
            let rows = self.b.emit_res(OP_U_CONVERT, wide, &[rows]);
            let at = self.b.emit_res(OP_I_ADD, wide, &[base, rows]);
            let at = self.b.select(wide, kept, at, zero64);
            let arena = self.b.const_u64(super::super::target::read_counts()[1]);
            let at = self.b.emit_res(OP_I_ADD, wide, &[at, arena]);
            self.count_read(at, true);
        }
        let past = self.b.const_u32(u32::MAX);
        let index = self.b.select(word, kept, at, past);
        Some([ok, window, index])
    }

    /// Whether this program goes without software for what the views do not serve, and says so when it meets it: then it is
    /// made again with it (`d3d12x/lean.rs`). A pixel program that writes nothing keeps the software: a write would
    /// have the card run it for hidden pixels too.
    fn lean(&self) -> bool {
        self.opts.target.arena_lean && (self.opts.stage != crate::spirv::ShaderStage::Pixel || self.writes_buffers)
    }

    /// Leaves word that the views did not serve this program: its V#'s last word, never 0.
    fn tell_unserved(&mut self, access: &ArenaTexels) {
        let word = self.b.ty_u32();
        let scalar = self.b.ty_f32();
        let (array, image) = self.b.arena_storage_array();
        let ptr_ty = self.b.ty_ptr(SC_UNIFORM_CONSTANT, image);
        let told = self.b.const_u32(arena::told());
        let ptr = self.b.access_chain(ptr_ty, array, &[told]);
        let handle = self.b.load(image, ptr);
        let vector = self.b.ty_vec(scalar, 4);
        let mark = self.b.const_u32(arena::TOLD);
        let value = self.b.emit_res(OP_BITWISE_OR, word, &[access.v[3], mark]);
        let value = self.b.bitcast(scalar, value);
        let texel = self.b.composite_construct(vector, &[value; 4]);
        let at = self.b.const_u32(arena::told_at(self.program));
        self.b.emit(OP_IMAGE_WRITE, &[handle, at, texel]);
    }

    /// The load's channels, `None` for a format the views never hold. `software` decodes it whatever it is.
    pub(super) fn arena_texel_load(
        &mut self,
        load: &ArenaTexels,
        format: Option<u8>,
        comps: usize,
        active: u32,
        software: impl FnOnce(&mut Self) -> [u32; 4],
    ) -> Option<[u32; 4]> {
        let word = self.b.ty_u32();
        let [ok, window, index] = self.arena_texel_at(load, format, comps, active)?;
        let zero = self.b.const_u32(0);
        let mut out = [zero; 4];
        for var in out.iter_mut().take(comps) {
            *var = self.b.local_var(word);
        }
        let arms = self.open_if_else(ok);
        let scalar = self.b.ty_f32();
        let (array, image) = if load.storage { self.b.arena_storage_array() } else { self.b.texel_array(NUM_F32, scalar) };
        let ptr_ty = self.b.ty_ptr(SC_UNIFORM_CONSTANT, image);
        // The V# is the wave's, so the window is too: no NonUniform.
        let ptr = self.b.access_chain(ptr_ty, array, &[window]);
        let handle = self.b.load(image, ptr);
        let vector = self.b.ty_vec(scalar, 4);
        let texel = self.b.emit_res(if load.storage { OP_IMAGE_READ } else { OP_IMAGE_FETCH }, vector, &[handle, index]);
        for (c, &var) in out.iter().take(comps).enumerate() {
            let value = self.b.composite_extract(scalar, texel, c as u32);
            let value = self.b.bitcast(word, value);
            self.b.store(var, value);
        }
        self.open_else(arms);
        let loaded = if self.lean() {
            self.tell_unserved(load);
            [zero; 4]
        } else {
            software(self)
        };
        for (c, &var) in out.iter().take(comps).enumerate() {
            self.b.store(var, loaded[c]);
        }
        self.close_if(arms[1]);
        for var in out.iter_mut().take(comps) {
            *var = self.b.load(word, *var);
        }
        Some(out)
    }

    /// Stores `vals` through the storage views, or as `software` does; false, with nothing said, for a format the views never
    /// hold. Channels the instruction does not give are written as zero, as in software.
    pub(super) fn arena_texel_store(
        &mut self,
        store: &ArenaTexels,
        format: Option<u8>,
        (vals, comps): (&[u32; 4], usize),
        active: u32,
        software: impl FnOnce(&mut Self),
    ) -> bool {
        let Some([ok, window, index]) = self.arena_texel_at(store, format, comps, active) else { return false };
        let arms = self.open_if_else(ok);
        let scalar = self.b.ty_f32();
        let (array, image) = self.b.arena_storage_array();
        let ptr_ty = self.b.ty_ptr(SC_UNIFORM_CONSTANT, image);
        let ptr = self.b.access_chain(ptr_ty, array, &[window]);
        let handle = self.b.load(image, ptr);
        let vector = self.b.ty_vec(scalar, 4);
        let channels = vals.map(|value| self.b.bitcast(scalar, value));
        let texel = self.b.composite_construct(vector, &channels);
        // A lane that is off or past the end writes at an index past every view, which the card drops.
        self.b.emit(OP_IMAGE_WRITE, &[handle, index, texel]);
        self.open_else(arms);
        if self.lean() {
            self.tell_unserved(store);
        } else {
            software(self);
        }
        self.close_if(arms[1]);
        true
    }
}
