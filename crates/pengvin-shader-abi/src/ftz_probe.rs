/// Dynamic `f32` bit patterns passed in the probe's input buffer so the host driver cannot
/// constant-fold away arithmetic flush-to-zero behavior.
pub const FTZ_PROBE_INPUTS: [u32; 17] = [
    0x0000_0001, //  0: +denorm (smallest positive subnormal)
    0x8000_0001, //  1: -denorm (smallest negative subnormal)
    0x007f_ffff, //  2: +max_denorm (largest positive subnormal)
    0x0080_0000, //  3: +min_norm (2^-126)
    0x8080_0000, //  4: -min_norm (-2^-126)
    0x0080_0001, //  5: +min_norm + 1 ulp
    0x0000_0000, //  6: +0.0
    0x8000_0000, //  7: -0.0
    0x3f80_0000, //  8: +1.0
    0x3f00_0000, //  9: +0.5
    0x7f80_0000, // 10: +Inf
    0x7f00_0000, // 11: 2^127
    0x7e96_7699, // 12: 1e38
    0xc2fe_0000, // 13: -127.0
    0x0000_0001, // 14: dynamic uniform bool flag (non-zero -> true)
    0x3f7f_ffff, // 15: +1.0 - 2^-24 (pre-rounding underflow boundary with min_norm)
    0xbf7f_ffff, // 16: -(1.0 - 2^-24)
];

pub const FTZ_PROBE_OUTPUTS: usize = 30;
pub const FTZ_PROBE_WORDS: usize = FTZ_PROBE_INPUTS.len() + FTZ_PROBE_OUTPUTS;

pub const CASE_NAMES: [&str; FTZ_PROBE_OUTPUTS] = [
    "add(+denorm, +0.0) == +0.0",
    "add(-denorm, -0.0) == -0.0",
    "add(+max_denorm, +max_denorm) == +0.0",
    "sub(min_norm+1ulp, min_norm) == +0.0",
    "mul(+denorm, dyn +1.0) == +0.0",
    "mul(-denorm, dyn +1.0) == -0.0",
    "mul(+denorm, +Inf) is NaN",
    "mul(min_norm, 0.5) == +0.0",
    "mul(-min_norm, 0.5) == -0.0",
    "fma(+denorm, 1e38, +0.0) == +0.0",
    "fma(min_norm, 0.5, +0.0) == +0.0",
    "fma(min_norm, 0.5, min_norm) == 1.5*min_norm",
    "mad(min_norm, 0.5, min_norm) == min_norm",
    "eq(+denorm, +0.0) == 1",
    "gt(+denorm, +0.0) == 0",
    "lt(-denorm, +0.0) == 0",
    "eq(+denorm, -denorm) == 1",
    "sqrt(+denorm) == +0.0",
    "rsq(+denorm) == +Inf",
    "div(+1.0, +max_denorm) == +Inf",
    "div(+1.0, 2^127) == +0.0",
    "exp2(-127.0) == +0.0",
    "ldexp(min_norm, -1) == +0.0",
    "ldexp(+max_denorm, 10) == +0.0",
    "mul(+denorm, select(u, lit +1.0, lit +2.0)) == +0.0",
    "add(+denorm, select(u, lit +0.0, lit +2.0)) == +0.0",
    "mul(1-2^-24, min_norm) == +0.0 (pre-rounding FTZ)",
    "mul(-(1-2^-24), min_norm) == -0.0 (pre-rounding FTZ)",
    "fma(1-2^-24, min_norm, +0.0) == +0.0 (pre-rounding FTZ)",
    "mad(1-2^-24, min_norm, min_norm) == min_norm (pre-rounding FTZ)",
];

const SPIRV_MAGIC: u32 = 0x0723_0203;
const SPIRV_VERSION_1_6: u32 = 0x0001_0600;
const CAP_SHADER: u32 = 1;
const CAP_INT64: u32 = 11;
const CAP_PHYSICAL_STORAGE_BUFFER_ADDRESSES: u32 = 5347;
const ADDR_PHYSICAL_STORAGE_BUFFER_64: u32 = 5348;
const MEM_GLSL450: u32 = 1;
const EXEC_GL_COMPUTE: u32 = 5;
const MODE_LOCAL_SIZE: u32 = 17;
const SC_PUSH_CONSTANT: u32 = 9;
const SC_PHYSICAL_STORAGE_BUFFER: u32 = 5349;
const DEC_BLOCK: u32 = 2;
const DEC_ARRAY_STRIDE: u32 = 6;
const DEC_OFFSET: u32 = 35;
const DEC_NO_CONTRACTION: u32 = 42;
const MEM_ALIGNED: u32 = 0x2;

const OP_EXT_INST_IMPORT: u32 = 11;
const OP_EXT_INST: u32 = 12;
const OP_MEMORY_MODEL: u32 = 14;
const OP_ENTRY_POINT: u32 = 15;
const OP_EXECUTION_MODE: u32 = 16;
const OP_CAPABILITY: u32 = 17;
const OP_TYPE_VOID: u32 = 19;
const OP_TYPE_BOOL: u32 = 20;
const OP_TYPE_INT: u32 = 21;
const OP_TYPE_FLOAT: u32 = 22;
const OP_TYPE_ARRAY: u32 = 28;
const OP_TYPE_STRUCT: u32 = 30;
const OP_TYPE_POINTER: u32 = 32;
const OP_TYPE_FUNCTION: u32 = 33;
const OP_CONSTANT: u32 = 43;
const OP_FUNCTION: u32 = 54;
const OP_FUNCTION_END: u32 = 56;
const OP_VARIABLE: u32 = 59;
const OP_LOAD: u32 = 61;
const OP_STORE: u32 = 62;
const OP_ACCESS_CHAIN: u32 = 65;
const OP_DECORATE: u32 = 71;
const OP_MEMBER_DECORATE: u32 = 72;
const OP_U_CONVERT: u32 = 113;
const OP_CONVERT_U_TO_PTR: u32 = 120;
const OP_BITCAST: u32 = 124;
const OP_I_ADD: u32 = 128;
const OP_F_ADD: u32 = 129;
const OP_F_SUB: u32 = 131;
const OP_F_MUL: u32 = 133;
const OP_F_DIV: u32 = 136;
const OP_SELECT: u32 = 169;
const OP_I_NOT_EQUAL: u32 = 171;
const OP_F_ORD_EQUAL: u32 = 180;
const OP_F_ORD_LESS_THAN: u32 = 184;
const OP_F_ORD_GREATER_THAN: u32 = 186;
const OP_SHIFT_LEFT_LOGICAL: u32 = 196;
const OP_BITWISE_OR: u32 = 197;
const OP_LABEL: u32 = 248;
const OP_RETURN: u32 = 253;

const GLSL_EXP2: u32 = 29;
const GLSL_SQRT: u32 = 31;
const GLSL_INVERSE_SQRT: u32 = 32;
const GLSL_FMA: u32 = 50;
const GLSL_LDEXP: u32 = 53;

struct Emitter {
    next_id: u32,
    annotations: Vec<u32>,
    types: Vec<u32>,
    body: Vec<u32>,
}

impl Emitter {
    fn new() -> Self {
        Self {
            next_id: 1,
            annotations: Vec::new(),
            types: Vec::new(),
            body: Vec::new(),
        }
    }

    fn id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn emit(buf: &mut Vec<u32>, op: u32, head: &[u32], args: &[u32]) {
        buf.push((((1 + head.len() + args.len()) as u32) << 16) | op);
        buf.extend_from_slice(head);
        buf.extend_from_slice(args);
    }

    fn ty(&mut self, op: u32, args: &[u32]) -> u32 {
        let id = self.id();
        Self::emit(&mut self.types, op, &[id], args);
        id
    }

    fn c32(&mut self, ty: u32, val: u32) -> u32 {
        let id = self.id();
        Self::emit(&mut self.types, OP_CONSTANT, &[ty, id], &[val]);
        id
    }

    fn c64(&mut self, ty: u32, val: u64) -> u32 {
        let id = self.id();
        Self::emit(
            &mut self.types,
            OP_CONSTANT,
            &[ty, id],
            &[val as u32, (val >> 32) as u32],
        );
        id
    }

    fn dec(&mut self, target: u32, dec: u32, args: &[u32]) {
        Self::emit(&mut self.annotations, OP_DECORATE, &[target, dec], args);
    }

    fn mdec(&mut self, target: u32, member: u32, dec: u32, args: &[u32]) {
        Self::emit(
            &mut self.annotations,
            OP_MEMBER_DECORATE,
            &[target, member, dec],
            args,
        );
    }

    fn res(&mut self, op: u32, ty: u32, args: &[u32]) -> u32 {
        let id = self.id();
        Self::emit(&mut self.body, op, &[ty, id], args);
        if matches!(op, OP_F_ADD | OP_F_SUB | OP_F_MUL | OP_F_DIV) {
            self.dec(id, DEC_NO_CONTRACTION, &[]);
        }
        id
    }

    fn glsl(&mut self, ext: u32, ty: u32, op: u32, args: &[u32]) -> u32 {
        let id = self.id();
        Self::emit(&mut self.body, OP_EXT_INST, &[ty, id, ext, op], args);
        if op == GLSL_FMA {
            self.dec(id, DEC_NO_CONTRACTION, &[]);
        }
        id
    }
}

fn encode_string(s: &str) -> Vec<u32> {
    let bytes = s.as_bytes();
    let mut words = vec![0u32; (bytes.len() + 1).div_ceil(4)];
    for (i, &b) in bytes.iter().enumerate() {
        words[i / 4] |= u32::from(b) << (8 * (i % 4));
    }
    words
}

/// Emits a 1-invocation compute shader (no `DenormFlushToZero` execution mode) that takes a 64-bit
/// `PhysicalStorageBuffer` base address in a 2-word (8-byte) push constant block `pc[0..2]`, loads
/// `FTZ_PROBE_INPUTS` from words `0..FTZ_PROBE_INPUTS.len()`, and stores the `FTZ_PROBE_OUTPUTS`
/// arithmetic/comparison probe results into words `FTZ_PROBE_INPUTS.len()..FTZ_PROBE_WORDS`.
pub fn ftz_probe_spirv() -> Vec<u32> {
    let mut e = Emitter::new();
    let glsl_ext = e.id();
    let entry_fn = e.id();
    let entry_lbl = e.id();

    let void_ty = e.ty(OP_TYPE_VOID, &[]);
    let fn_ty = e.ty(OP_TYPE_FUNCTION, &[void_ty]);
    let bool_ty = e.ty(OP_TYPE_BOOL, &[]);
    let u32_ty = e.ty(OP_TYPE_INT, &[32, 0]);
    let i32_ty = e.ty(OP_TYPE_INT, &[32, 1]);
    let u64_ty = e.ty(OP_TYPE_INT, &[64, 0]);
    let f32_ty = e.ty(OP_TYPE_FLOAT, &[32]);

    let c0 = e.c32(u32_ty, 0);
    let c1 = e.c32(u32_ty, 1);
    let c2 = e.c32(u32_ty, 2);
    let c32 = e.c32(u32_ty, 32);

    // 2-word (8-byte) push constant block matching the 8-byte pipeline layout range.
    let pc_arr_ty = e.ty(OP_TYPE_ARRAY, &[u32_ty, c2]);
    e.dec(pc_arr_ty, DEC_ARRAY_STRIDE, &[4]);
    let pc_struct_ty = e.ty(OP_TYPE_STRUCT, &[pc_arr_ty]);
    e.dec(pc_struct_ty, DEC_BLOCK, &[]);
    e.mdec(pc_struct_ty, 0, DEC_OFFSET, &[0]);
    let pc_struct_ptr_ty = e.ty(OP_TYPE_POINTER, &[SC_PUSH_CONSTANT, pc_struct_ty]);
    let pc_var = e.id();
    Emitter::emit(
        &mut e.types,
        OP_VARIABLE,
        &[pc_struct_ptr_ty, pc_var],
        &[SC_PUSH_CONSTANT],
    );
    let pc_ptr_ty = e.ty(OP_TYPE_POINTER, &[SC_PUSH_CONSTANT, u32_ty]);

    let blk_ty = e.ty(OP_TYPE_STRUCT, &[u32_ty]);
    e.dec(blk_ty, DEC_BLOCK, &[]);
    e.mdec(blk_ty, 0, DEC_OFFSET, &[0]);
    let blk_ptr_ty = e.ty(OP_TYPE_POINTER, &[SC_PHYSICAL_STORAGE_BUFFER, blk_ty]);
    let elem_ptr_ty = e.ty(OP_TYPE_POINTER, &[SC_PHYSICAL_STORAGE_BUFFER, u32_ty]);

    let p_lo = e.res(OP_ACCESS_CHAIN, pc_ptr_ty, &[pc_var, c0, c0]);
    let p_hi = e.res(OP_ACCESS_CHAIN, pc_ptr_ty, &[pc_var, c0, c1]);
    let lo = e.res(OP_LOAD, u32_ty, &[p_lo]);
    let hi = e.res(OP_LOAD, u32_ty, &[p_hi]);
    let lo64 = e.res(OP_U_CONVERT, u64_ty, &[lo]);
    let hi64 = e.res(OP_U_CONVERT, u64_ty, &[hi]);
    let hi_sh = e.res(OP_SHIFT_LEFT_LOGICAL, u64_ty, &[hi64, c32]);
    let base = e.res(OP_BITWISE_OR, u64_ty, &[lo64, hi_sh]);

    let load_u = |e: &mut Emitter, idx: usize| -> u32 {
        let off = e.c64(u64_ty, (idx * 4) as u64);
        let addr = e.res(OP_I_ADD, u64_ty, &[base, off]);
        let blk_ptr = e.res(OP_CONVERT_U_TO_PTR, blk_ptr_ty, &[addr]);
        let ptr = e.res(OP_ACCESS_CHAIN, elem_ptr_ty, &[blk_ptr, c0]);
        e.res(OP_LOAD, u32_ty, &[ptr, MEM_ALIGNED, 4])
    };
    let load_f = |e: &mut Emitter, idx: usize| -> u32 {
        let bits = load_u(e, idx);
        e.res(OP_BITCAST, f32_ty, &[bits])
    };

    let p_den = load_f(&mut e, 0);
    let n_den = load_f(&mut e, 1);
    let max_den = load_f(&mut e, 2);
    let p_min = load_f(&mut e, 3);
    let n_min = load_f(&mut e, 4);
    let min_p1 = load_f(&mut e, 5);
    let p_zero = load_f(&mut e, 6);
    let n_zero = load_f(&mut e, 7);
    let p_one = load_f(&mut e, 8);
    let half = load_f(&mut e, 9);
    let p_inf = load_f(&mut e, 10);
    let p_2e127 = load_f(&mut e, 11);
    let big = load_f(&mut e, 12);
    let n_127 = load_f(&mut e, 13);
    let u_flag_word = load_u(&mut e, 14);
    let u_flag = e.res(OP_I_NOT_EQUAL, bool_ty, &[u_flag_word, c0]);
    let p_below1 = load_f(&mut e, 15);
    let n_below1 = load_f(&mut e, 16);

    let out0 = e.res(OP_F_ADD, f32_ty, &[p_den, p_zero]);
    let out1 = e.res(OP_F_ADD, f32_ty, &[n_den, n_zero]);
    let out2 = e.res(OP_F_ADD, f32_ty, &[max_den, max_den]);
    let out3 = e.res(OP_F_SUB, f32_ty, &[min_p1, p_min]);
    let out4 = e.res(OP_F_MUL, f32_ty, &[p_den, p_one]);
    let out5 = e.res(OP_F_MUL, f32_ty, &[n_den, p_one]);
    let out6 = e.res(OP_F_MUL, f32_ty, &[p_den, p_inf]);
    let out7 = e.res(OP_F_MUL, f32_ty, &[p_min, half]);
    let out8 = e.res(OP_F_MUL, f32_ty, &[n_min, half]);
    let out9 = e.glsl(glsl_ext, f32_ty, GLSL_FMA, &[p_den, big, p_zero]);
    let out10 = e.glsl(glsl_ext, f32_ty, GLSL_FMA, &[p_min, half, p_zero]);
    let out11 = e.glsl(glsl_ext, f32_ty, GLSL_FMA, &[p_min, half, p_min]);
    let mad_prod = e.res(OP_F_MUL, f32_ty, &[p_min, half]);
    let out12 = e.res(OP_F_ADD, f32_ty, &[mad_prod, p_min]);

    let b13 = e.res(OP_F_ORD_EQUAL, bool_ty, &[p_den, p_zero]);
    let b14 = e.res(OP_F_ORD_GREATER_THAN, bool_ty, &[p_den, p_zero]);
    let b15 = e.res(OP_F_ORD_LESS_THAN, bool_ty, &[n_den, p_zero]);
    let b16 = e.res(OP_F_ORD_EQUAL, bool_ty, &[p_den, n_den]);
    let out13 = e.res(OP_SELECT, u32_ty, &[b13, c1, c0]);
    let out14 = e.res(OP_SELECT, u32_ty, &[b14, c1, c0]);
    let out15 = e.res(OP_SELECT, u32_ty, &[b15, c1, c0]);
    let out16 = e.res(OP_SELECT, u32_ty, &[b16, c1, c0]);

    let out17 = e.glsl(glsl_ext, f32_ty, GLSL_SQRT, &[p_den]);
    let out18 = e.glsl(glsl_ext, f32_ty, GLSL_INVERSE_SQRT, &[p_den]);
    let out19 = e.res(OP_F_DIV, f32_ty, &[p_one, max_den]);
    let out20 = e.res(OP_F_DIV, f32_ty, &[p_one, p_2e127]);
    let out21 = e.glsl(glsl_ext, f32_ty, GLSL_EXP2, &[n_127]);
    let neg1 = e.c32(i32_ty, -1i32 as u32);
    let pos10 = e.c32(i32_ty, 10);
    let out22 = e.glsl(glsl_ext, f32_ty, GLSL_LDEXP, &[p_min, neg1]);
    let out23 = e.glsl(glsl_ext, f32_ty, GLSL_LDEXP, &[max_den, pos10]);
    let lit_0 = e.c32(f32_ty, 0.0f32.to_bits());
    let lit_1 = e.c32(f32_ty, 1.0f32.to_bits());
    let lit_2 = e.c32(f32_ty, 2.0f32.to_bits());
    let sel_1_or_2 = e.res(OP_SELECT, f32_ty, &[u_flag, lit_1, lit_2]);
    let sel_0_or_2 = e.res(OP_SELECT, f32_ty, &[u_flag, lit_0, lit_2]);
    let out24 = e.res(OP_F_MUL, f32_ty, &[p_den, sel_1_or_2]);
    let out25 = e.res(OP_F_ADD, f32_ty, &[p_den, sel_0_or_2]);
    let out26 = e.res(OP_F_MUL, f32_ty, &[p_below1, p_min]);
    let out27 = e.res(OP_F_MUL, f32_ty, &[n_below1, p_min]);
    let out28 = e.glsl(glsl_ext, f32_ty, GLSL_FMA, &[p_below1, p_min, p_zero]);
    let mad_pre = e.res(OP_F_MUL, f32_ty, &[p_below1, p_min]);
    let out29 = e.res(OP_F_ADD, f32_ty, &[mad_pre, p_min]);

    let results_u32 = [
        e.res(OP_BITCAST, u32_ty, &[out0]),
        e.res(OP_BITCAST, u32_ty, &[out1]),
        e.res(OP_BITCAST, u32_ty, &[out2]),
        e.res(OP_BITCAST, u32_ty, &[out3]),
        e.res(OP_BITCAST, u32_ty, &[out4]),
        e.res(OP_BITCAST, u32_ty, &[out5]),
        e.res(OP_BITCAST, u32_ty, &[out6]),
        e.res(OP_BITCAST, u32_ty, &[out7]),
        e.res(OP_BITCAST, u32_ty, &[out8]),
        e.res(OP_BITCAST, u32_ty, &[out9]),
        e.res(OP_BITCAST, u32_ty, &[out10]),
        e.res(OP_BITCAST, u32_ty, &[out11]),
        e.res(OP_BITCAST, u32_ty, &[out12]),
        out13,
        out14,
        out15,
        out16,
        e.res(OP_BITCAST, u32_ty, &[out17]),
        e.res(OP_BITCAST, u32_ty, &[out18]),
        e.res(OP_BITCAST, u32_ty, &[out19]),
        e.res(OP_BITCAST, u32_ty, &[out20]),
        e.res(OP_BITCAST, u32_ty, &[out21]),
        e.res(OP_BITCAST, u32_ty, &[out22]),
        e.res(OP_BITCAST, u32_ty, &[out23]),
        e.res(OP_BITCAST, u32_ty, &[out24]),
        e.res(OP_BITCAST, u32_ty, &[out25]),
        e.res(OP_BITCAST, u32_ty, &[out26]),
        e.res(OP_BITCAST, u32_ty, &[out27]),
        e.res(OP_BITCAST, u32_ty, &[out28]),
        e.res(OP_BITCAST, u32_ty, &[out29]),
    ];

    for (i, &val) in results_u32.iter().enumerate() {
        let word_idx = FTZ_PROBE_INPUTS.len() + i;
        let off = e.c64(u64_ty, (word_idx * 4) as u64);
        let addr = e.res(OP_I_ADD, u64_ty, &[base, off]);
        let blk_ptr = e.res(OP_CONVERT_U_TO_PTR, blk_ptr_ty, &[addr]);
        let ptr = e.res(OP_ACCESS_CHAIN, elem_ptr_ty, &[blk_ptr, c0]);
        Emitter::emit(&mut e.body, OP_STORE, &[], &[ptr, val, MEM_ALIGNED, 4]);
    }

    let mut out = Vec::with_capacity(64 + e.annotations.len() + e.types.len() + e.body.len());
    out.extend_from_slice(&[SPIRV_MAGIC, SPIRV_VERSION_1_6, 0, e.next_id, 0]);
    for cap in [CAP_SHADER, CAP_INT64, CAP_PHYSICAL_STORAGE_BUFFER_ADDRESSES] {
        Emitter::emit(&mut out, OP_CAPABILITY, &[], &[cap]);
    }
    let glsl_name = encode_string("GLSL.std.450");
    Emitter::emit(&mut out, OP_EXT_INST_IMPORT, &[glsl_ext], &glsl_name);
    Emitter::emit(
        &mut out,
        OP_MEMORY_MODEL,
        &[],
        &[ADDR_PHYSICAL_STORAGE_BUFFER_64, MEM_GLSL450],
    );
    let mut entry_ops = encode_string("main");
    entry_ops.push(pc_var);
    Emitter::emit(&mut out, OP_ENTRY_POINT, &[EXEC_GL_COMPUTE, entry_fn], &entry_ops);
    Emitter::emit(&mut out, OP_EXECUTION_MODE, &[entry_fn, MODE_LOCAL_SIZE], &[1, 1, 1]);
    out.extend_from_slice(&e.annotations);
    out.extend_from_slice(&e.types);
    Emitter::emit(&mut out, OP_FUNCTION, &[void_ty, entry_fn, 0, fn_ty], &[]);
    Emitter::emit(&mut out, OP_LABEL, &[entry_lbl], &[]);
    out.extend_from_slice(&e.body);
    Emitter::emit(&mut out, OP_RETURN, &[], &[]);
    Emitter::emit(&mut out, OP_FUNCTION_END, &[], &[]);
    out
}

pub fn ftz_probe_failures(outputs: &[u32]) -> Vec<(&'static str, u32)> {
    if outputs.len() < FTZ_PROBE_OUTPUTS {
        return vec![("truncated probe output", outputs.len() as u32)];
    }
    let checks: [(usize, fn(u32) -> bool); FTZ_PROBE_OUTPUTS] = [
        (0, |x| x == 0x0000_0000),
        (1, |x| x == 0x8000_0000),
        (2, |x| x == 0x0000_0000),
        (3, |x| x == 0x0000_0000),
        (4, |x| x == 0x0000_0000),
        (5, |x| x == 0x8000_0000),
        (6, |x| (x & 0x7fff_ffff) > 0x7f80_0000),
        (7, |x| x == 0x0000_0000),
        (8, |x| x == 0x8000_0000),
        (9, |x| x == 0x0000_0000),
        (10, |x| x == 0x0000_0000),
        (11, |x| x == 0x00c0_0000),
        (12, |x| x == 0x0080_0000),
        (13, |x| x == 1),
        (14, |x| x == 0),
        (15, |x| x == 0),
        (16, |x| x == 1),
        (17, |x| x == 0x0000_0000),
        (18, |x| x == 0x7f80_0000),
        (19, |x| x == 0x7f80_0000),
        (20, |x| x == 0x0000_0000),
        (21, |x| x == 0x0000_0000),
        (22, |x| x == 0x0000_0000),
        (23, |x| x == 0x0000_0000),
        (24, |x| x == 0x0000_0000),
        (25, |x| x == 0x0000_0000),
        (26, |x| x == 0x0000_0000),
        (27, |x| x == 0x8000_0000),
        (28, |x| x == 0x0000_0000),
        (29, |x| x == 0x0080_0000),
    ];
    let mut bad = Vec::new();
    for (idx, ok) in checks {
        if !ok(outputs[idx]) {
            bad.push((CASE_NAMES[idx], outputs[idx]));
        }
    }
    bad
}
