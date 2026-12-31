use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[path = "../pengvin-shader/glsl.rs"]
mod glsl;
use glsl::{Job, compile};

const UNDEF: u32 = 1;
const EXT_INST_IMPORT: u32 = 11;
const EXT_INST: u32 = 12;
const ENTRY_POINT: u32 = 15;
const EXECUTION_MODE: u32 = 16;
const CAPABILITY: u32 = 17;
const TYPE_VOID: u32 = 19;
const TYPE_INT: u32 = 21;
const TYPE_VECTOR: u32 = 23;
const TYPE_ARRAY: u32 = 28;
const TYPE_FORWARD_POINTER: u32 = 39;
const CONSTANT: u32 = 43;
const VECTOR_SHUFFLE: u32 = 79;
const DECORATE: u32 = 71;
const MEMBER_DECORATE: u32 = 72;
const SPEC_ID: u32 = 1;
const ORIGIN_UPPER_LEFT: u32 = 7;
const LOCAL_SIZE: u32 = 17;
const OUTPUT_VERTICES: u32 = 26;
const NO_CONTRACTION: u32 = 42;
const FMA: u32 = 50;
const DENORM_FLUSH_TO_ZERO: u32 = 4460;
const SIGNED_ZERO_INF_NAN_PRESERVE: u32 = 4461;
const CAP_DENORM_FLUSH_TO_ZERO: u32 = 4465;
const CAP_SIGNED_ZERO_INF_NAN_PRESERVE: u32 = 4466;

struct FloatModes {
    anchor: u32,
    capabilities: &'static [u32],
    modes: &'static [(u32, u32)],
}

fn float_modes(stage: &str, ftz: Option<bool>) -> FloatModes {
    match (stage, ftz) {
        ("Mesh" | "Pixel", Some(true)) => FloatModes {
            anchor: if stage == "Mesh" { OUTPUT_VERTICES } else { ORIGIN_UPPER_LEFT },
            capabilities: &[CAP_DENORM_FLUSH_TO_ZERO, CAP_SIGNED_ZERO_INF_NAN_PRESERVE],
            modes: &[
                (DENORM_FLUSH_TO_ZERO, 32),
                (SIGNED_ZERO_INF_NAN_PRESERVE, 16),
                (SIGNED_ZERO_INF_NAN_PRESERVE, 32),
            ],
        },
        ("Compute", Some(true)) => FloatModes {
            anchor: LOCAL_SIZE,
            capabilities: &[CAP_SIGNED_ZERO_INF_NAN_PRESERVE, CAP_DENORM_FLUSH_TO_ZERO],
            modes: &[
                (SIGNED_ZERO_INF_NAN_PRESERVE, 32),
                (DENORM_FLUSH_TO_ZERO, 32),
            ],
        },
        ("Compute", Some(false)) => FloatModes {
            anchor: LOCAL_SIZE,
            capabilities: &[CAP_SIGNED_ZERO_INF_NAN_PRESERVE],
            modes: &[(SIGNED_ZERO_INF_NAN_PRESERVE, 32)],
        },
        ("Compute" | "Mesh" | "Pixel", None) => FloatModes {
            anchor: if stage == "Pixel" { ORIGIN_UPPER_LEFT } else { LOCAL_SIZE },
            capabilities: &[],
            modes: &[],
        },
        _ => panic!("unsupported native float modes: {stage}, ftz={ftz:?}"),
    }
}

fn module(bytes: &[u8], modes: &FloatModes, strip_custom: bool) -> Vec<u8> {
    let (chunks, tail) = bytes.as_chunks::<4>();
    assert!(tail.is_empty());
    let words: Vec<_> = chunks.iter().copied().map(u32::from_le_bytes).collect();
    assert_eq!(words[0], 0x0723_0203);
    let mut module = words[..5].to_vec();
    let mut capabilities = BTreeSet::new();
    let mut declared = BTreeSet::new();
    let mut glsl = None;
    let mut custom = BTreeSet::new();
    let mut void = None;
    let mut uint = None;
    let mut wide = BTreeSet::new();
    let mut entry = None;
    let mut anchor = None;
    let mut annotations = None;
    let mut precise = BTreeSet::new();
    let mut fused = BTreeSet::new();
    let mut at = 5;
    while at < words.len() {
        let size = (words[at] >> 16) as usize;
        assert!(size != 0);
        let inst = &words[at..at + size];
        let args = &inst[1..];
        let op = inst[0] & 0xffff;
        at += size;
        match op {
            EXT_INST_IMPORT => {
                let import = &bytes[4 * (at - size + 2)..4 * at];
                let name = import.split(|&b| b == 0).next().unwrap();
                match name {
                    b"GLSL.std.450" => glsl = Some(args[0]),
                    b"RADV.raw_desc" | b"RADV.alu" if strip_custom => {
                        custom.insert(args[0]);
                        continue;
                    }
                    _ => {}
                }
            }
            EXT_INST if custom.contains(&args[2]) => {
                if Some(args[0]) != void {
                    module.extend([3 << 16 | UNDEF, args[0], args[1]]);
                }
                continue;
            }
            VECTOR_SHUFFLE if wide.contains(&args[0]) => {
                module.extend([3 << 16 | UNDEF, args[0], args[1]]);
                continue;
            }
            CAPABILITY => {
                capabilities.insert(args[0]);
            }
            ENTRY_POINT => assert!(entry.replace(args[1]).is_none()),
            EXECUTION_MODE if args[1] == modes.anchor => {
                assert!(anchor.replace(module.len()).is_none());
                assert_eq!(entry, Some(args[0]));
            }
            EXECUTION_MODE if args.len() == 3 => {
                declared.insert((args[1], args[2]));
            }
            TYPE_VECTOR if strip_custom && Some(args[1]) == uint && args[2] == 8 => {
                wide.insert(args[0]);
                let length = module[3];
                module[3] += 1;
                module.extend([4 << 16 | CONSTANT, args[1], length, 8]);
                module.extend([4 << 16 | TYPE_ARRAY, args[0], args[1], length]);
                continue;
            }
            DECORATE | MEMBER_DECORATE | TYPE_VOID..=TYPE_FORWARD_POINTER => {
                if op == TYPE_VOID {
                    void = Some(args[0]);
                } else if op == TYPE_INT && args[1..] == [32, 0] {
                    uint = Some(args[0]);
                }
                annotations.get_or_insert(module.len());
                if op == DECORATE && args[1] == NO_CONTRACTION {
                    precise.insert(args[0]);
                }
            }
            EXT_INST if Some(args[2]) == glsl && args[3] == FMA => {
                fused.insert(args[1]);
            }
            _ => {}
        }
        module.extend_from_slice(inst);
    }
    if !fused.is_empty() {
        let at = annotations.expect("FMA shader has no types");
        let decorations = fused
            .difference(&precise)
            .flat_map(|&id| [3 << 16 | DECORATE, id, NO_CONTRACTION]);
        module.splice(at..at, decorations);
    }
    let entry = entry.expect("missing entry point");
    let at = if modes.modes.is_empty() { module.len() } else { anchor.expect("missing stage execution mode") };
    let missing = modes.modes.iter().filter(|mode| !declared.contains(*mode));
    let instructions =
        missing.flat_map(|&(mode, width)| [4 << 16 | EXECUTION_MODE, entry, mode, width]);
    module.splice(at..at, instructions);
    let missing = modes
        .capabilities
        .iter()
        .filter(|cap| !capabilities.contains(*cap));
    module.splice(5..5, missing.flat_map(|&cap| [2 << 16 | CAPABILITY, cap]));
    module.into_iter().flat_map(u32::to_le_bytes).collect()
}

struct NativeOutput {
    name: &'static str,
    ftz: Option<bool>,
    strip: Option<&'static str>,
}

struct NativeJob {
    stem_name: &'static str,
    source: &'static str,
    args: &'static [&'static str],
    defines: &'static [&'static str],
    stage: &'static str,
    samplers: usize,
    outputs: &'static [NativeOutput],
}

fn write_if_changed_bytes(path: &Path, data: &[u8]) {
    if std::fs::read(path).ok().as_deref() != Some(data) {
        std::fs::write(path, data).unwrap();
    }
}

fn write_assets_bundle(assets: BTreeMap<String, Vec<u8>>) {
    let dir = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let mut blob = Vec::new();
    let mut dedup: HashMap<Vec<u8>, (usize, usize)> = HashMap::new();
    let mut entries: Vec<(String, usize, usize)> = Vec::with_capacity(assets.len());
    for (name, bytes) in assets {
        let len = bytes.len();
        let loc = if let Some(&existing) = dedup.get(&bytes) {
            existing
        } else {
            let pad = (4 - (blob.len() % 4)) % 4;
            blob.resize(blob.len() + pad, 0);
            let offset = blob.len();
            blob.extend_from_slice(&bytes);
            dedup.insert(bytes, (offset, len));
            (offset, len)
        };
        entries.push((name, loc.0, loc.1));
    }
    let bin_path = dir.join("assets.bin");
    write_if_changed_bytes(&bin_path, &blob);
    let digest = blake3::hash(&blob).to_hex();
    let raw_path = bin_path.to_str().expect("OUT_DIR must be valid UTF-8");
    let mut asm_path = String::with_capacity(raw_path.len());
    for ch in raw_path.chars() {
        match ch {
            '\\' => asm_path.push_str("\\\\"),
            '"' => asm_path.push_str("\\\""),
            '\n' => asm_path.push_str("\\n"),
            '\r' => asm_path.push_str("\\r"),
            _ => asm_path.push(ch),
        }
    }
    let incbin_directive = format!(".incbin \"{asm_path}\"");
    let mut code = String::with_capacity(entries.len() * 64 + 1024);
    code.push_str("#[cfg(target_os = \"linux\")]\n");
    code.push_str("::core::arch::global_asm!(\n");
    // `rustc` does not track files referenced by `.incbin`, so include the
    // bundle digest in the assembly template to invalidate incremental CGUs
    // whenever `assets.bin` bytes change even at identical offsets/lengths.
    code.push_str(&format!("    \"/* assets-blake3: {digest} */\",\n"));
    code.push_str("    \".pushsection .rodata.pengvin_gpu_assets,\\\"a\\\",@progbits\",\n");
    code.push_str("    \".balign 16\",\n");
    code.push_str("    \".hidden __pengvin_gpu_assets_start\",\n");
    code.push_str("    \".globl __pengvin_gpu_assets_start\",\n");
    code.push_str("    \".type __pengvin_gpu_assets_start,@object\",\n");
    code.push_str("    \"__pengvin_gpu_assets_start:\",\n");
    code.push_str(&format!("    {incbin_directive:?},\n"));
    code.push_str(&format!("    \".size __pengvin_gpu_assets_start,{}\",\n", blob.len()));
    code.push_str("    \".popsection\",\n");
    code.push_str("    options(raw),\n");
    code.push_str(");\n");
    code.push_str("#[cfg(target_os = \"linux\")]\n");
    code.push_str(&format!("const ASSETS_LEN: usize = {};\n", blob.len()));
    code.push_str("#[cfg(target_os = \"linux\")]\n");
    code.push_str("unsafe extern \"C\" {\n");
    code.push_str("    static __pengvin_gpu_assets_start: [u8; ASSETS_LEN];\n");
    code.push_str("}\n");
    code.push_str("#[cfg(not(target_os = \"linux\"))]\n");
    code.push_str("static ASSETS_FALLBACK: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/assets.bin\"));\n");
    code.push_str("static TABLE: &[(&str, usize, usize)] = &[\n");
    for (name, offset, len) in &entries {
        code.push_str(&format!("    ({name:?}, {offset}, {len}),\n"));
    }
    code.push_str("];\n");
    code.push_str("pub(crate) fn get(name: &str) -> &'static [u8] {\n");
    code.push_str("    let idx = TABLE\n");
    code.push_str("        .binary_search_by_key(&name, |entry| entry.0)\n");
    code.push_str("        .unwrap_or_else(|_| panic!(\"missing embedded GPU asset: {name}\"));\n");
    code.push_str("    let (_, offset, len) = TABLE[idx];\n");
    code.push_str("    #[cfg(target_os = \"linux\")]\n");
    code.push_str("    {\n");
    code.push_str("        // SAFETY: `__pengvin_gpu_assets_start` is an immutable `[u8; ASSETS_LEN]` in `.rodata`.\n");
    code.push_str("        unsafe { &__pengvin_gpu_assets_start[offset..offset + len] }\n");
    code.push_str("    }\n");
    code.push_str("    #[cfg(not(target_os = \"linux\"))]\n");
    code.push_str("    {\n");
    code.push_str("        &ASSETS_FALLBACK[offset..offset + len]\n");
    code.push_str("    }\n");
    code.push_str("}\n");
    write_if_changed_bytes(&dir.join("assets_table.rs"), code.as_bytes());
}

macro_rules! opt_strip {
    () => { None };
    ($strip:literal) => { Some($strip) };
}

fn check_samplers(name: &str, bytes: &[u8], samplers: usize) {
    let words: Vec<_> = bytes.as_chunks::<4>().0.iter().copied().map(u32::from_le_bytes).collect();
    let mut at = 5;
    while at < words.len() {
        let size = (words[at] >> 16) as usize;
        if words[at] & 0xffff == DECORATE && words[at + 2] == SPEC_ID {
            let number = words[at + 3];
            assert!((number as usize) < samplers, "{name}: sampler constant {number} has no entry in `samplers`");
        }
        at += size;
    }
}

macro_rules! samplers {
    () => { 0 };
    (samplers: $samplers:expr, $($rest:tt)*) => {{
        const SAMPLERS: &[[u32; 4]] = $samplers;
        SAMPLERS.len()
    }};
    ($other:tt $($rest:tt)*) => { samplers!($($rest)*) };
}

macro_rules! build {
    ($jobs:ident, $name:ident, $source:literal, $args:expr, $stage:ident, $samplers:expr;
        $(($stem:literal, $defines:expr, $wave64:expr, $push:ident) => [$(($suffix:literal, $ftz:expr $(, $strip:literal)?)),+],)+
    ) => {{
        let source = concat!("src/d3d12x/", $source);
        println!("cargo:rerun-if-changed={source}");
        $(
            $jobs.push(NativeJob {
                stem_name: concat!(stringify!($name), $stem),
                source,
                args: &$args,
                defines: &$defines,
                stage: stringify!($stage),
                samplers: $samplers,
                outputs: &[$(NativeOutput {
                    name: concat!(stringify!($name), $stem, $suffix),
                    ftz: $ftz,
                    strip: opt_strip!($($strip)?),
                }),+],
            });
        )+
    }};
}

#[path = "../pengvin-shader-abi/src/mesh_abi.rs"]
mod mesh;

macro_rules! programs {
    ($vis:vis enum $kind:ident in $folder:literal;
     $($(#[$doc:meta])* pub const $key:ident: $ty:ty = $value:expr;)*
     => $($name:ident($source:literal, $label:literal $(, $flag:literal)*),)*) => {{
        let constants = std::sync::Arc::new([$(format!("-D{}={}u", stringify!($key), $value)),*]);
        let mut jobs: Vec<Job<'static>> = Vec::new();
        $(
            let source = concat!("src/", $folder, "/", $source, ".comp");
            println!("cargo:rerun-if-changed={source}");
            jobs.push({
                let constants = constants.clone();
                Box::new(move || {
                    let defines = [$(concat!("-D", $flag),)*];
                    let options: Vec<_> = constants.iter().map(String::as_str).chain(defines).collect();
                    compile(stringify!($name), source, &["--target-env", "spirv1.5"], &options);
                })
            });
        )*
        jobs
    }};
}

fn builtins(jobs: &mut Vec<Job<'static>>) {
    println!("cargo:rerun-if-changed=src/host_rt/prep.rs");
    println!("cargo:rerun-if-changed=src/d3d12x/kernels/programs.rs");
    println!("cargo:rerun-if-changed=src/d3d12x/records.glsl");
    println!("cargo:rerun-if-changed=src/d3d12x/queued.glsl");
    jobs.extend(include!("src/host_rt/prep.rs"));
    jobs.extend(include!("src/d3d12x/kernels/programs.rs"));
    const RESOLVE: &str = "src/rt_shadow_composite/resolve.comp";
    for (name, define) in [
        ("unpack", "-DPLAIN"),
        ("resolve_pow2", "-DPOWER_OF_TWO_PITCHES"),
    ] {
        jobs.push(Box::new(move || {
            compile(name, RESOLVE, &[], &[define]);
        }));
    }
    for (name, source) in [("boxes_vertex", "src/d3d12x/boxes.vert"), ("boxes_pixel", "src/d3d12x/boxes.frag")] {
        println!("cargo:rerun-if-changed={source}");
        jobs.push(Box::new(move || drop(compile(name, source, &[], &[]))));
    }
    println!("cargo:rerun-if-changed=src/external/reflection.glsl");
    println!("cargo:rerun-if-changed=src/external/fog_pixels.glsl");
    println!("cargo:rerun-if-changed=src/external/strands.glsl");
    println!("cargo:rerun-if-changed=src/external/raw.comp");
    println!("cargo:rerun-if-changed=src/d3d12x/light_cache/common.glsl");
    println!("cargo:rerun-if-changed=src/d3d12x/light_cache/recall.glsl");
    println!("cargo:rerun-if-changed=src/external/water.comp");
    for (name, whole) in [("water", "-DWHOLE=0"), ("water_whole", "-DWHOLE=1")] {
        jobs.push(Box::new(move || {
            compile(name, "src/external/water.comp", &[], &[whole]);
        }));
    }
    for (name, glass, water) in [
        ("raw_opaque", "-DGLASS=0", "-DWATER=0"),
        ("raw_water", "-DGLASS=0", "-DWATER=1"),
        ("raw_glass", "-DGLASS=1", "-DWATER=0"),
    ] {
        jobs.push(Box::new(move || {
            compile(name, "src/external/raw.comp", &[], &[glass, water]);
        }));
    }
    for (name, source, defines) in [
        ("raw_opaque_sparse", "src/external/raw.comp", &["-DGLASS=0", "-DWATER=0", "-DSTEP=2"][..]),
        ("layers_decoded", "src/external/layers.comp", &["-DDECODED"]),
    ] {
        jobs.push(Box::new(move || {
            compile(name, source, &[], defines);
        }));
    }
    // Window glass and car paint, as with AMD Ray Regeneration.
    println!("cargo:rerun-if-changed=../../apps/pengvin/src/setup/rr");
    println!("cargo:rerun-if-changed=src/external/window_glass.comp");
    for (name, source) in [
        ("window_glass_panes", "src/external/window_glass.comp"),
        ("window_glass_frost", "../../apps/pengvin/src/setup/rr/frost.comp"),
        ("window_glass_glazing", "../../apps/pengvin/src/setup/rr/glazing.comp"),
        ("window_glass_haze", "../../apps/pengvin/src/setup/rr/haze.comp"),
        ("window_glass_window", "../../apps/pengvin/src/setup/rr/window.comp"),
        ("car_paint_bare", "../../apps/pengvin/src/setup/rr/bare.comp"),
        ("car_paint_paint", "../../apps/pengvin/src/setup/rr/paint.comp"),
    ] {
        jobs.push(Box::new(move || drop(compile(name, source, &[], &[]))));
    }
    println!("cargo:rerun-if-changed=src/external/sanitize.comp");
    for (name, define) in [("sanitize_colour", "-DCOLOUR"), ("sanitize_motion", "-DMOTION")] {
        jobs.push(Box::new(move || {
            compile(name, "src/external/sanitize.comp", &[], &[define]);
        }));
    }
    jobs.push(Box::new(|| {
        compile("steady_sanitized", "src/external/steady.comp", &[], &["-DSANITIZE"]);
    }));
    jobs.push(Box::new(|| {
        compile("steady_strands", "src/external/steady.comp", &[], &["-DSANITIZE", "-DSTRANDS"]);
    }));
    println!("cargo:rerun-if-changed=src/d3d12x/changed_rows.comp");
    for (name, bytes) in [
        ("changed_rows_1", "-DBYTES=1"),
        ("changed_rows_2", "-DBYTES=2"),
        ("changed_rows_4", "-DBYTES=4"),
        ("changed_rows_8", "-DBYTES=8"),
        ("changed_rows_16", "-DBYTES=16"),
    ] {
        jobs.push(Box::new(move || {
            compile(name, "src/d3d12x/changed_rows.comp", &[], &[bytes]);
        }));
    }
    println!("cargo:rerun-if-changed=src/planar_mirror.comp");
    jobs.push(Box::new(move || drop(compile("planar_mirror", "src/planar_mirror.comp", &[], &[]))));
    println!("cargo:rerun-if-changed=src/planar_mirror_taa.comp");
    for (name, mode) in [
        ("planar_mirror_taa_rgba16f", "-DOUT_MODE=0"),
        ("planar_mirror_taa_r11f", "-DOUT_MODE=1"),
        ("planar_mirror_taa_r32ui", "-DOUT_MODE=2"),
    ] {
        jobs.push(Box::new(move || {
            compile(name, "src/planar_mirror_taa.comp", &[], &[mode]);
        }));
    }
    for (dir, name) in [
        ("rt_shadow_composite", "resolve"),
        ("rt_shadow_composite", "scan"),
        ("external", "e5b9"),
        ("external", "hit"),
        ("external", "materials"),
        ("external", "layers"),
        ("external", "steady"),
        ("external", "thin"),
        ("external", "uncovered"),
        ("external", "fog"),
        ("external", "fog_rays"),
        ("external", "fog_lamps"),
        ("external", "fog_pick"),
        ("external", "fog_view"),
        ("external", "fog_lay"),
        ("external", "fog_tiles"),
        ("external", "fog_cull"),
        ("external", "fog_fill"),
        ("d3d12x/light_cache", "lookup"),
        ("d3d12x/light_cache", "learn"),
        ("d3d12x/light_cache", "settle"),
        ("d3d12x/light_cache", "regions"),
        ("d3d12x/light_cache", "reflect"),
        ("d3d12x/light_cache", "fill"),
        ("d3d12x", "screen_look"),
    ] {
        let source = format!("src/{dir}/{name}.comp");
        println!("cargo:rerun-if-changed={source}");
        jobs.push(Box::new(move || drop(compile(name, &source, &[], &[]))));
    }
}

macro_rules! shaders {
    ($($name:ident($source:literal, $args:expr) {
        stage: $stage:ident $(($lanes:ident, $math:ident))?, $($fields:tt)*
    })*) => {
        fn main() {
            println!("cargo:rerun-if-changed=build.rs");
            let mut jobs = Vec::new();
            builtins(&mut jobs);
            println!("cargo:rerun-if-changed=src/d3d12x/native/registry.rs");
            println!("cargo:rerun-if-changed=src/d3d12x/mesh_buffers.glsl");
            println!("cargo:rerun-if-changed=src/d3d12x/buffer_format.glsl");
            println!("cargo:rerun-if-changed=src/d3d12x/probe_trace.glsl");
            println!("cargo:rerun-if-changed=src/d3d12x/typed_buffer_gfx12.glsl");
            println!("cargo:rerun-if-changed=src/d3d12x/texture_gfx12.glsl");
            println!("cargo:rerun-if-changed=src/d3d12x/nvk.glsl");
            println!("cargo:rerun-if-changed=src/d3d12x/lighting_nvk.glsl");
            println!("cargo:rerun-if-changed=src/d3d12x/meshlet_nvk.glsl");
            println!("cargo:rerun-if-changed=src/d3d12x/foliage_access.glsl");
            println!("cargo:rerun-if-changed=src/d3d12x/foliage_wind.glsl");
            let mut modules = BTreeSet::new();
            let mut native_jobs: Vec<NativeJob> = Vec::new();
            $(
                assert!(modules.insert(stringify!($name)), "duplicate native shader: {}", stringify!($name));
                variants!($stage $(($lanes, $math))?, build, native_jobs, $name, $source, $args, $stage, samplers!($($fields)*));
            )*
            let out_dir = Arc::new(PathBuf::from(std::env::var_os("OUT_DIR").unwrap()));
            let assets: Arc<Mutex<BTreeMap<String, Vec<u8>>>> = Arc::new(Mutex::new(BTreeMap::new()));
            for job in native_jobs {
                let assets = Arc::clone(&assets);
                let out_dir = Arc::clone(&out_dir);
                jobs.push(Box::new(move || {
                    let bytes = compile(job.stem_name, job.source, job.args, job.defines);
                    check_samplers(job.stem_name, &bytes, job.samplers);
                    let mut local = Vec::new();
                    for out in job.outputs {
                        let modes = float_modes(job.stage, out.ftz);
                        let file_name = format!("{}.spv", out.name);
                        let spv = module(&bytes, &modes, false);
                        // Examples still read individual `.spv` files from `OUT_DIR` via `include_bytes!`.
                        write_if_changed_bytes(&out_dir.join(&file_name), &spv);
                        local.push((file_name, spv));
                        if let Some(strip) = out.strip {
                            local.push((
                                format!("{}{strip}.spv", out.name),
                                module(&bytes, &modes, true),
                            ));
                        }
                    }
                    assets.lock().unwrap().extend(local);
                }));
            }
            glsl::run(jobs);
            let mut packed = Arc::try_unwrap(assets).unwrap().into_inner().unwrap();
            for name in [
                "first-use.bin",
                "first-use-masked.bin",
                "native-roots.bin",
                "origins.bin",
            ] {
                let rel = format!("../../first-uses/{name}");
                println!("cargo:rerun-if-changed={rel}");
                let bytes = std::fs::read(&rel)
                    .unwrap_or_else(|why| panic!("reading {rel}: {why}"));
                packed.insert(format!("first-uses/{name}"), bytes);
            }
            write_assets_bundle(packed);
        }
    };
}

include!("src/d3d12x/native/registry.rs");
