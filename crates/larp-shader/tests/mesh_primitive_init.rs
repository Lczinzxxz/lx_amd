//! Validate primitive coverage with shaders translated from GFX10 exports.
//!
//! Requires dxc (DXC or PATH) and the DXIL validator (LARP_DXIL or SDK).

use std::process::Command;

use larp_shader::dxbc::{Container, FourCC, Part};
use larp_shader::emit::{self, HostShader, validator::Validator};
use larp_shader::native::{HwStage, MeshIo, NativeProgram, StageIo};
use larp_shader::{io, ir, resource, structure};

pub(crate) fn mesh(count: u32, guarded: bool) -> HostShader {
    let mut words = vec![
        0x7E00_02FFu32, 1 << 10 | 2 << 20, // v_mov_b32 v0, indices (0, 1, 2)
        0x7E02_02F2,                       // v_mov_b32 v1, 1.0
    ];
    if guarded {
        words.extend([
            0xBE84_037E, // s_mov_b32 s4, exec_lo
            0x7DA4_0280, // v_cmpx_eq_u32 0, v1
        ]);
    }
    words.extend([0xF800_0141, 0]); // exp prim v0, off, off, off
    if guarded {
        words.push(0xBEFE_0304); // s_mov_b32 exec_lo, s4
    }
    words.extend([0xF800_08CF, 0x0101_0101, 0xBF81_0000]); // exp pos0 done; s_endpgm
    let native = NativeProgram {
        stage: HwStage::Ms,
        wave64: false,
        vgprs: 4,
        layout: vec![],
        used: vec![],
        io: StageIo::Ms(MeshIo {
            outputs: vec![],
            clip_cntl: 0,
            threads: 32,
            max_vertices: 32,
            max_primitives: count,
            topology: 2,
            lds_bytes: 0,
        }),
        code: words.iter().flat_map(|word| word.to_le_bytes()).collect(),
    };
    let p = ir::build(&native.code, native.wave64, native.vgprs).unwrap();
    let st = structure::structure(&p).unwrap();
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
    let io = io::raise(&p, &native).unwrap();
    // One float4 SV_Position in the guest output signature.
    let mut signature: Vec<_> = [1, 8, 0, 40, 0, 1, 3, 0, 0x0F, 0u32]
        .into_iter().flat_map(u32::to_le_bytes).collect();
    signature.extend(b"SV_Position\0");
    let position = Part { fourcc: FourCC::OSG1, offset: 0, data: &signature };
    let container = Container { digest: [0; 16], version: (1, 0), size: 0, parts: vec![position], raw: &[] };
    emit::emit(&container, &native, &p, &st, &io, &res).unwrap()
}

#[test]
fn full_entry_export_replaces_only_covered_initialization() {
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    for (count, guarded, writes) in [(32, false, 1), (32, true, 1), (64, false, 3)] {
        let shader = mesh(count, guarded);
        validator.validate(&mut shader.dxil.clone()).expect("validate translated mesh shader");
        let path = std::env::temp_dir().join(format!("larp-mesh-init-{}.dxil", std::process::id()));
        std::fs::write(&path, &shader.dxil).unwrap();
        let compiler = std::env::var_os("DXC").unwrap_or_else(|| "dxc".into());
        let dump = Command::new(compiler).arg("-dumpbin").arg(&path).output();
        let dump = dump.expect("run dxc");
        assert!(dump.status.success(), "{path:?}: {}", String::from_utf8_lossy(&dump.stderr));
        std::fs::remove_file(path).unwrap();
        let dump = String::from_utf8(dump.stdout).unwrap();
        let indices: Vec<_> = dump.lines().filter(|line| line.contains("call void @dx.op.emitIndices")).collect();
        assert_eq!(indices.len(), writes, "count={count} guarded={guarded}\n{dump}");
        assert_eq!(indices.iter().filter(|line| line.contains(", i32 0, i32 1, i32 2)")).count(),
            usize::from(!guarded), "{dump}");
        let allocation = format!("call void @dx.op.setMeshOutputCounts(i32 168, i32 32, i32 {count})");
        assert!(dump.contains(&allocation), "{dump}");
        eprintln!("mesh primitives={count}, guarded={guarded}, emitIndices calls={}", indices.len());
    }
}
