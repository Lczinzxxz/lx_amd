use super::Addresses;
use super::lower::LoweringCtx;
use super::ops::*;

pub(crate) const TITLE_HIGH_WORD: u32 = 0x1f;

impl LoweringCtx<'_> {
    fn reads_can_leave_the_title(&self) -> bool {
        self.opts.target.addresses == Addresses::Identity && self.harness.is_none() && self.title_space()
    }

    pub(super) fn buffer_high_word(&self, writes: bool) -> u32 {
        if !writes && self.reads_can_leave_the_title() { 0x3FFF_0000 | TITLE_HIGH_WORD } else { 0x3FFF_FFFF }
    }

    pub(super) fn scalar_load_base(&mut self, pointer: u32) -> u32 {
        let ty = self.b.ty_u64();
        let pointer = if self.reads_can_leave_the_title() {
            let word = self.b.ty_u32();
            let (low, high) = self.unpack_u64(pointer);
            let keep = self.b.const_u32(TITLE_HIGH_WORD);
            let high = self.b.emit_res(OP_BITWISE_AND, word, &[high, keep]);
            self.pack_u64(low, high)
        } else {
            pointer
        };
        let align = self.b.const_u64(!3);
        self.b.emit_res(OP_BITWISE_AND, ty, &[pointer, align])
    }

    pub(crate) fn title_va(&mut self, address: u32, bytes: u64) -> u32 {
        match self.opts.target.addresses {
            Addresses::Identity => address,
            Addresses::Rebased | Addresses::Segmented | Addresses::Direct => {
                if let Some((base, over)) = self.known_sum.filter(|sum| sum.0 == address).map(|sum| (sum.1, sum.2))
                    && self.arena_aligned()
                {
                    // The base's move serves every load from it, and the offset goes into the load itself.
                    let u64_ty = self.b.ty_u64();
                    let moved = self.arena_moved(base);
                    let over = self.b.const_u64(u64::from(over));
                    return self.b.emit_res(OP_I_ADD, u64_ty, &[moved, over]);
                }
                self.rebased(address, bytes)
            }
        }
    }

    pub(crate) fn title_va_bytes(&mut self, address: u32, bytes_u64: u32) -> u32 {
        match self.opts.target.addresses {
            Addresses::Identity => address,
            Addresses::Rebased | Addresses::Segmented | Addresses::Direct => self.rebased_checked_bytes(address, bytes_u64).0,
        }
    }

    pub(crate) fn title_va_checked(&mut self, address: u32, bytes: u64) -> (u32, u32) {
        let bool_ty = self.b.ty_bool();
        let zero = self.b.const_u64(0);
        let non_zero = self.b.emit_res(OP_I_NOT_EQUAL, bool_ty, &[address, zero]);
        match self.opts.target.addresses {
            Addresses::Identity => (address, non_zero),
            Addresses::Rebased | Addresses::Segmented | Addresses::Direct => {
                let (rebased, inside) = self.rebased_checked(address, bytes);
                let valid = self.b.emit_res(OP_LOGICAL_AND, bool_ty, &[non_zero, inside]);
                (rebased, valid)
            }
        }
    }

    pub(crate) fn memory_va(&mut self, address: u32, bytes: u64) -> u32 {
        if self.harness.is_some() { address } else { self.title_va(address, bytes) }
    }

    pub(super) fn arena_and_size(&mut self) -> (u32, u32) {
        if self.opts.target.addresses == Addresses::Direct {
            (self.b.const_u64(0), self.b.const_u64(1 << 37))
        } else {
            self.b.arena_and_size()
        }
    }

    fn rebased(&mut self, address: u32, bytes: u64) -> u32 {
        self.rebased_checked(address, bytes).0
    }

    fn rebased_checked(&mut self, address: u32, bytes: u64) -> (u32, u32) {
        let bytes_u64 = self.b.const_u64(bytes.max(1));
        self.rebased_checked_bytes(address, bytes_u64)
    }

    fn rebased_checked_bytes(&mut self, address: u32, bytes: u32) -> (u32, u32) {
        let (offset, inside) = self.arena_offset(address, bytes);
        if self.opts.null_window() {
            return (self.window_address(address), inside);
        }
        if self.opts.target.addresses == Addresses::Direct {
            return (offset, inside);
        }
        (self.arena_address(offset), inside)
    }

    pub(super) fn segmented(&self) -> bool {
        self.opts.target.addresses == Addresses::Segmented && self.harness.is_none()
    }

    /// Translate a bounds-checked title offset only after all indexing.
    /// Set 0 contains the actual bases, not a guessed inter-buffer stride.
    pub(super) fn arena_address(&mut self, offset: u32) -> u32 {
        let u64_ty = self.b.ty_u64();
        let (arena, _) = self.arena_and_size();
        if self.arena_aligned() {
            // The arena starts on its own size: an offset inside it only fills the bits the start leaves free.
            return self.with_arena_high(offset, arena, false);
        }
        if !self.segmented() {
            return self.b.emit_res(OP_I_ADD, u64_ty, &[arena, offset]);
        }
        let u32_ty = self.b.ty_u32();
        let globals = self.b.indexed_globals_var();
        let member = self.b.ty_ptr(SC_UNIFORM, u32_ty);
        let flags = self.b.const_u32(2);
        let ptr = self.b.access_chain(member, globals, &[flags]);
        let shift = self.b.load(u32_ty, ptr);
        let index = self.b.emit_res(OP_SHIFT_RIGHT_LOGICAL, u64_ty, &[offset, shift]);
        let three = self.b.const_u32(3);
        let slot = self.b.emit_res(OP_SHIFT_LEFT_LOGICAL, u64_ty, &[index, three]);
        let entry = self.b.emit_res(OP_I_ADD, u64_ty, &[arena, slot]);
        let ptr = self.card_ptr(entry, u64_ty, 8 | READ_ONLY_BLOCK);
        let base = self.b.load_aligned(u64_ty, ptr, 8);
        let start = self.b.emit_res(OP_SHIFT_LEFT_LOGICAL, u64_ty, &[index, shift]);
        let local = self.b.emit_res(OP_I_SUB, u64_ty, &[offset, start]);
        self.b.emit_res(OP_I_ADD, u64_ty, &[base, local])
    }

    pub(super) fn amd_shapes(&self) -> bool {
        self.opts.target.amd_shapes && self.opts.target.addresses == Addresses::Rebased && self.harness.is_none()
    }

    /// `address` within the arena's 128 GiB, its bits above dropped: one scalar instruction, where a compare of 64-bit
    /// values takes a vector one, a mask and two selects.
    pub(super) fn arena_wrapped(&mut self, address: u32) -> u32 {
        let u64_ty = self.b.ty_u64();
        let mask = self.b.const_u64((1 << 37) - 1);
        self.b.emit_res(OP_BITWISE_AND, u64_ty, &[address, mask])
    }

    /// The arena starts at a multiple of its own 128 GiB, so its address and an offset in it share no bits.
    pub(super) fn arena_aligned(&self) -> bool {
        self.amd_shapes() && self.opts.target.arena_aligned
    }

    /// `address` with the arena's high word joined in, its own bits above 128 GiB dropped first where `wrap` says so. The
    /// low word stays as it is: one or two instructions, where a 64-bit sum is a pair with a carry.
    fn with_arena_high(&mut self, address: u32, arena: u32, wrap: bool) -> u32 {
        let u32_ty = self.b.ty_u32();
        let (low, mut high) = self.unpack_u64(address);
        let (_, start) = self.unpack_u64(arena);
        if wrap {
            let mask = self.b.const_u32(31);
            high = self.b.emit_res(OP_BITWISE_AND, u32_ty, &[high, mask]);
        }
        let high = self.b.emit_res(OP_BITWISE_OR, u32_ty, &[high, start]);
        self.pack_u64(low, high)
    }

    /// The card's address of the title's `address`, whatever it is: always inside the arena (`arena_wrapped`).
    pub(super) fn arena_moved(&mut self, address: u32) -> u32 {
        let (arena, _) = self.arena_and_size();
        self.with_arena_high(address, arena, true)
    }

    /// `arena_rows` at an offset known here, from a base already moved to the card's address: one comparison and one select
    /// a row, the offset itself in the load. Past `limit` it reads the arena's first 64 KiB, bound to nothing and so zero.
    pub(super) fn arena_rows_at(&mut self, moved: u32, offset: u32, limit: u32, dwords: usize, read_only: bool) -> Vec<u32> {
        let u64_ty = self.b.ty_u64();
        let bool_ty = self.b.ty_bool();
        let (arena, _) = self.arena_and_size();
        let mut words = Vec::with_capacity(dwords);
        for row in (0..dwords).step_by(4) {
            let start = offset + 4 * row as u32;
            let first = self.b.const_u32(start);
            let inside = if super::target::no_limits() { self.b.const_bool(true) } else { self.b.emit_res(OP_U_LESS_THAN, bool_ty, &[first, limit]) };
            let from = self.b.select(u64_ty, inside, moved, arena);
            let delta = self.b.const_u64(u64::from(start));
            let at = if start == 0 { from } else { self.b.emit_res(OP_I_ADD, u64_ty, &[from, delta]) };
            words.extend(self.load_word_chunks(at, (dwords - row).min(4), super::lower::word_tag(read_only), read_only));
        }
        words
    }

    /// Whether `arena_rows_at` may read `dwords` words at `offset`: a read past the limit has to stay in the first 64 KiB.
    pub(super) fn arena_row_fits(&self, offset: u32, dwords: usize) -> bool {
        self.arena_aligned() && u64::from(offset) + 4 * dwords as u64 <= 64 << 10
    }

    /// `dwords` words at `offset` from the title's `base`, zero from `limit` bytes on. A range ends on a row of 16 bytes,
    /// so one check stands for a row: its first word's, which gives a row cut short the memory's words after the cut.
    pub(super) fn arena_rows(&mut self, base: u32, offset: u32, limit: u32, dwords: usize, read_only: bool) -> Vec<u32> {
        let u32_ty = self.b.ty_u32();
        let u64_ty = self.b.ty_u64();
        let bool_ty = self.b.ty_bool();
        let (arena, _) = self.arena_and_size();
        let wide = self.b.emit_res(OP_U_CONVERT, u64_ty, &[offset]);
        let first = self.b.emit_res(OP_I_ADD, u64_ty, &[base, wide]);
        let first = if self.arena_aligned() {
            self.arena_moved(first)
        } else {
            let first = self.arena_wrapped(first);
            self.b.emit_res(OP_I_ADD, u64_ty, &[arena, first])
        };
        let mut words = Vec::with_capacity(dwords);
        for row in (0..dwords).step_by(4) {
            let (at, start) = if row == 0 {
                (first, offset)
            } else {
                let delta = self.b.const_u64(4 * row as u64);
                let short = self.b.const_u32(4 * row as u32);
                (self.b.emit_res(OP_I_ADD, u64_ty, &[first, delta]), self.b.emit_res(OP_I_ADD, u32_ty, &[offset, short]))
            };
            let inside = if super::target::no_limits() { self.b.const_bool(true) } else { self.b.emit_res(OP_U_LESS_THAN, bool_ty, &[start, limit]) };
            // The arena's start, title address 0, is bound to nothing and reads as zero.
            let at = self.b.select(u64_ty, inside, at, arena);
            words.extend(self.load_word_chunks(at, (dwords - row).min(4), super::lower::word_tag(read_only), read_only));
        }
        words
    }

    pub(super) fn arena_offset(&mut self, address: u32, bytes: u32) -> (u32, u32) {
        let u64_ty = self.b.ty_u64();
        let bool_ty = self.b.ty_bool();
        if self.amd_shapes() {
            // An address outside is the title's error, and one the console faults on: it lands somewhere in the arena.
            let inside = self.b.const_bool(true);
            return (self.arena_wrapped(address), inside);
        }
        let (_, size) = self.arena_and_size();
        let last = self.b.emit_res(OP_I_SUB, u64_ty, &[size, bytes]);
        let inside = self.b.emit_res(OP_U_LESS_THAN_EQUAL, bool_ty, &[address, last]);
        let mut inside = if self.opts.target.addresses == Addresses::Direct {
            let fits = self.b.emit_res(OP_U_LESS_THAN_EQUAL, bool_ty, &[bytes, size]);
            self.b.emit_res(OP_LOGICAL_AND, bool_ty, &[inside, fits])
        } else {
            inside
        };
        let zero = self.b.const_u64(0);
        if self.segmented() {
            // A zero-sized format or an underflow must never index past the table.
            let positive = self.b.emit_res(OP_I_NOT_EQUAL, bool_ty, &[bytes, zero]);
            let fits = self.b.emit_res(OP_U_LESS_THAN_EQUAL, bool_ty, &[bytes, size]);
            let valid = self.b.emit_res(OP_LOGICAL_AND, bool_ty, &[positive, fits]);
            inside = self.b.emit_res(OP_LOGICAL_AND, bool_ty, &[inside, valid]);
        }
        (self.b.select(u64_ty, inside, address, zero), inside)
    }

    pub(crate) fn title_ptr(&mut self, address: u32, ty: u32, bytes: u64, tag: u32) -> u32 {
        let at = self.title_va(address, bytes);
        self.card_ptr(at, ty, tag)
    }

    /// (Test) One for each wave in the count of the page at `at`, a card address.
    pub(super) fn count_read(&mut self, at: u32, typed: bool) {
        let [counts, arena] = super::target::read_counts();
        if counts == 0 {
            return;
        }
        let (u32_ty, u64_ty, bool_ty) = (self.b.ty_u32(), self.b.ty_u64(), self.b.ty_bool());
        let stage = match self.opts.stage {
            super::ShaderStage::Compute => 0,
            super::ShaderStage::Pixel => 1,
            _ => 2,
        };
        let table = (2 * stage + u64::from(typed)) << 23;
        let arena = self.b.const_u64(arena);
        let at = self.b.emit_res(OP_I_SUB, u64_ty, &[at, arena]);
        let sixteen = self.b.const_u32(16);
        let page = self.b.emit_res(OP_SHIFT_RIGHT_LOGICAL, u64_ty, &[at, sixteen]);
        let last = self.b.const_u64((1 << 21) - 1);
        let page = self.b.emit_res(OP_BITWISE_AND, u64_ty, &[page, last]);
        let four = self.b.const_u64(4);
        let by = self.b.emit_res(OP_I_MUL, u64_ty, &[page, four]);
        let table = self.b.const_u64(table);
        let told = self.b.const_u64(counts);
        let table = self.b.emit_res(OP_I_ADD, u64_ty, &[told, table]);
        let word = self.b.emit_res(OP_I_ADD, u64_ty, &[table, by]);
        let blk_ty = self.b.ty_phys_buf_block(u32_ty, 4);
        let blk_ptr_ty = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, blk_ty);
        let blk = self.b.emit_res(OP_CONVERT_U_TO_PTR, blk_ptr_ty, &[word]);
        let ptr_ty = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, u32_ty);
        let zero = self.b.const_u32(0);
        let ptr = self.b.access_chain(ptr_ty, blk, &[zero]);
        let subgroup = self.b.const_u32(SCOPE_SUBGROUP);
        let first = self.b.emit_res(OP_GROUP_NON_UNIFORM_ELECT, bool_ty, &[subgroup]);
        let one = self.b.const_u32(1);
        let add = self.b.select(u32_ty, first, one, zero);
        let scope = self.b.const_u32(SCOPE_DEVICE);
        let order = self.b.const_u32(MEM_SEM_NONE);
        self.b.emit_res(OP_ATOMIC_I_ADD, u32_ty, &[ptr, scope, order, add]);
    }

    pub(crate) fn card_ptr(&mut self, at: u32, ty: u32, tag: u32) -> u32 {
        self.count_read(at, false);
        let blk_ty = self.b.ty_phys_buf_block(ty, tag);
        let blk_ptr_ty = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, blk_ty);
        let blk_ptr = self.b.emit_res(OP_CONVERT_U_TO_PTR, blk_ptr_ty, &[at]);
        let elem_ptr_ty = self.b.ty_ptr(SC_PHYSICAL_STORAGE_BUFFER, ty);
        let zero = self.b.const_u32(0);
        self.b.access_chain(elem_ptr_ty, blk_ptr, &[zero])
    }

    pub(crate) fn title_word(&mut self, address: u32) -> u32 {
        let u32_ty = self.b.ty_u32();
        self.title_ptr(address, u32_ty, 4, 4)
    }

    pub(crate) fn card_word(&mut self, at: u32) -> u32 {
        let u32_ty = self.b.ty_u32();
        self.card_ptr(at, u32_ty, 4)
    }
}
