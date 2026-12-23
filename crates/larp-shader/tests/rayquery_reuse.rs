//! Lower audited closed rayquery sites with a synthetic ray and output buffer.
//!
//! Requires dxc (DXC or PATH) and the DXIL validator (LARP_DXIL or SDK).

use std::collections::HashMap;
use std::process::Command;

use larp_shader::dxbc::Container;
use larp_shader::emit::{self, HostShader, validator::Validator};
use larp_shader::ir::{EXEC, Reg, Value};
use larp_shader::native::{ComputeIo, HwStage, NativeProgram, RootParam, RootType, StageIo};
use larp_shader::{io, ir, resource, structure};

// CS_RaytraceShadows_Mixed. The two second-structure sites both use
// FORCE_OPAQUE | ACCEPT_FIRST_HIT | CULL_BACK_FACING_TRIANGLES (0x15).
const FIRST: u32 = 2;
pub(crate) const SECOND: u32 = 3;
pub(crate) const THIRD: u32 = 4;

pub(crate) fn query_shader(sites: &[u32]) -> HostShader {
    let v_mov = |dst: u32, src: u32| 0x7E00_0200 | dst << 17 | src;
    let load_view = |offset: u32| [0xF408_0600, (125 << 25) | offset];
    let mut code = vec![0xBE81_0380]; // s_mov_b32 s1, 0 (table high half)
    code.extend(load_view(0x20));
    code.extend(load_view(0x80));
    for reg in 0..45 {
        let src = match reg {
            8 => 2,       // dynamic TMax in s2
            25 => 242,    // direction component 1.0
            _ => 128,     // inline zero
        };
        code.push(v_mov(reg, src));
    }
    code.extend([v_mov(45, 3), v_mov(46, 4)]); // virtual output address
    let mut queries = Vec::new();
    for (n, &site) in sites.iter().enumerate() {
        let result = if site == FIRST { 15 } else { 14 };
        queries.push((code.len() * 4, site, result));
        code.push(v_mov(47, 128)); // retained placeholder in the guest SSA
        code.extend([0xDC70_8000 | (4 * n as u32), 0x007D_002D | (u32::from(result) << 8)]);
    }
    code.push(0xBF81_0000);
    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 48,
        layout: vec![
            RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1,
                       base_register: 0, user_data: 0, slot: 0 },
            RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 3,
                       base_register: 2, user_data: 2, slot: 1 },
        ],
        used: vec![],
        io: StageIo::Cs(ComputeIo { rsrc2: 5 << 1, threads: [1, 1, 1] }),
        code: code.iter().flat_map(|word| word.to_le_bytes()).collect(),
    };
    let mut p = ir::build(&native.code, native.wave64, native.vgprs).unwrap();
    let exec = p.inputs.iter().find(|&&(reg, _)| reg == Reg::S(EXEC)).unwrap().1;
    let mut next_id = p.blocks.iter().flat_map(|b| &b.insts)
        .flat_map(|i| i.writes.iter().map(|&(_, v)| v.0)).max().unwrap() + 1;
    let body = &mut p.blocks[0].insts;
    // Match the offsets of the audited view loads in the site table.
    body[1].machine.offset = 0x5DC;
    body[2].machine.offset = 0x62C;
    let mut values = HashMap::new();
    let mut inserted = 0;
    for inst in body {
        for &(_, site, result) in queries.iter().filter(|&&(at, _, _)| at == inst.machine.offset) {
            let inputs = match site {
                FIRST => [18, 21, 23, 26, 19, 22, 24, 7],
                SECOND => [8, 18, 20, 12, 44, 19, 25, 7],
                THIRD => [8, 21, 22, 23, 24, 25, 44, 7],
                _ => unreachable!(),
            };
            inst.machine.opcode = 0;
            inst.machine.words = vec![0x7E00_0000, 0x5254_4851, 0, site, 0, 0];
            inst.fields = inst.machine.fields(false);
            inserted += 1;
            inst.reads = inputs.into_iter().map(|r| (Reg::V(r), values[&Reg::V(r)])).collect();
            inst.reads.push((Reg::S(EXEC), exec));
            inst.writes = vec![(Reg::V(result), Value(next_id))];
            next_id += 1;
        }
        if inst.name() == "global_store_dword" {
            for (reg, value) in &mut inst.reads {
                if let Some(&current) = values.get(reg) {
                    *value = current;
                }
            }
        }
        values.extend(inst.writes.iter().copied());
    }
    assert_eq!(inserted, sites.len());
    let st = structure::structure(&p).unwrap();
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
    let io = io::raise(&p, &native).unwrap();
    let container = Container { digest: [0; 16], version: (1, 0), size: 0, parts: vec![], raw: &[] };
    emit::emit(&container, &native, &p, &st, &io, &res).unwrap()
}

#[test]
fn allocation_is_shared_only_for_completed_queries_with_identical_flags() {
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    for (sites, allocations, expected_flags) in [
        (&[SECOND][..], 1, &[21][..]),
        (&[SECOND, THIRD][..], 1, &[21, 21][..]),
        (&[SECOND, FIRST, THIRD][..], 2, &[21, 5, 21][..]),
    ] {
        let shader = query_shader(sites);
        validator.validate(&mut shader.dxil.clone()).expect("validate translated rayquery");
        let path = std::env::temp_dir().join(format!("larp-rayquery-reuse-{}.dxil", std::process::id()));
        std::fs::write(&path, &shader.dxil).unwrap();
        let compiler = std::env::var_os("DXC").unwrap_or_else(|| "dxc".into());
        let dump = Command::new(compiler).arg("-dumpbin").arg(&path).output();
        let dump = dump.expect("run dxc");
        assert!(dump.status.success(), "{path:?}: {}", String::from_utf8_lossy(&dump.stderr));
        std::fs::remove_file(path).unwrap();
        let dump = String::from_utf8(dump.stdout).unwrap();
        let allocs = dump.lines().filter(|line| line.contains("call i32 @dx.op.allocateRayQuery")).count();
        let traces: Vec<_> = dump.lines().filter(|line| line.contains("call void @dx.op.rayQuery_TraceRayInline")).collect();
        let statuses = dump.lines().filter(|line| line.contains("call i32 @dx.op.rayQuery_StateScalar.i32(i32 184,")).count();
        assert_eq!(allocs, allocations, "{dump}");
        assert_eq!(traces.len(), sites.len(), "{dump}");
        assert_eq!(statuses, traces.len(), "{dump}");
        let mut handles = HashMap::new();
        for (trace, &flags) in traces.into_iter().zip(expected_flags) {
            let (_, args) = trace.split_once("@dx.op.rayQuery_TraceRayInline(").unwrap();
            let args: Vec<_> = args.split(", ").take(5).collect();
            assert_eq!(args[3], format!("i32 {flags}"), "{trace}");
            let mask = if flags == 21 { 64 } else { 128 };
            assert_eq!(args[4], format!("i32 {mask}"), "{trace}");
            if let Some(previous) = handles.insert(flags, args[1]) {
                assert_eq!(args[1], previous, "{trace}");
            }
        }
        assert_eq!(handles.values().copied().collect::<std::collections::HashSet<_>>().len(), allocations);
        eprintln!("closed queries={}, allocations={allocs}, trace flags={expected_flags:?}", sites.len());
    }
}
