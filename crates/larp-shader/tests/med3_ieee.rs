//! Exercises MED3 through the ordinary GFX10 container and DXIL emitter.

use std::process::Command;

use larp_shader::{ShaderError, emit};
use larp_shader::emit::validator::Validator;

#[path = "page_boundaries/page_boundary_input.rs"]
mod guest;

pub(crate) const OUTPUT_ADDRESS: u32 = 0x2_0000;
const SET_IEEE: u32 = 0xBA80_0241;
const WAIT: u32 = 0xBF80_0007;

pub(crate) fn set_ieee(on: u32) -> [u32; 3] {
    [SET_IEEE, on, WAIT]
}

pub(crate) fn med3(omod: u32, abs: u32, neg: u32, clamp: bool) -> [u32; 2] {
    [0xD557_0000 | abs << 8 | u32::from(clamp) << 15,
     257 | 258 << 9 | 259 << 18 | omod << 27 | neg << 29]
}

pub(crate) fn shader(body: &[u32], guest64: bool) -> Vec<u8> {
    let mut code = vec![
        0x7E02_0200, 0x7E04_0201, 0x7E06_0202, // v1..v3 <- s0..s2
        0x7E08_0203, 0x7E0A_0280,                 // v[4:5] <- dynamic output address
    ];
    code.extend_from_slice(body);
    code.extend([0xDC70_8000, 0x007D_0004, 0xBF81_0000]); // global_store_dword v[4:5], v0; end
    guest::compute_container(&code, 8, 4 << 1, [1, 1, 1], guest64)
}

fn joined(left: u32, right: u32, omod: u32) -> Vec<u32> {
    let mut code = vec![0xBF06_8003, 0xBF85_0004]; // s_cmp_eq_u32 s3, 0; s_cbranch_scc1 right
    code.extend(set_ieee(left));
    code.push(0xBF82_0003); // s_branch join
    code.extend(set_ieee(right));
    code.extend(med3(omod, 0, 0, false));
    code
}

pub(crate) fn loop_med3(initial: u32, next: u32, reset: bool, omod: u32) -> Vec<u32> {
    let mut code = Vec::from(set_ieee(initial));
    code.push(0xBE84_0382); // s_mov_b32 s4, 2 (iteration count)
    let header = code.len();
    if reset {
        code.extend(set_ieee(1));
    }
    code.extend(med3(omod, 0, 0, false));
    code.extend(set_ieee(next));
    code.extend([
        0x8084_8104, // s_sub_u32 s4, s4, 1
        0xBF07_8004, // s_cmp_lg_u32 s4, 0
    ]);
    let delta = header as isize - (code.len() + 1) as isize;
    code.push(0xBF85_0000 | u32::from(delta as i16 as u16));
    code
}

#[test]
fn med3_ieee_modes_and_control_flow() {
    const PHASE: &str = "P80_TEST_IEEE_PHASE";
    if let Ok(state) = std::env::var(PHASE) {
        let on = state == "on";
        let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
        for guest64 in [false, true] {
            let translate = |body: &[u32]| emit::translate(&shader(body, guest64));
            let check = |r: Result<emit::HostShader, ShaderError>| {
                let Err(ShaderError::Unsupported { what, .. }) = r else {
                    panic!("expected a diagnostic for unproven MODE.IEEE, got {r:?}");
                };
                assert!(what.starts_with("v_med3_f32 with unproven MODE.IEEE"), "{what}");
            };
            let op = med3(1, 0, 0, false);
            let a = translate(&[set_ieee(0).as_slice(), &op].concat()).unwrap();
            let b = translate(&[set_ieee(1).as_slice(), &op].concat()).unwrap();
            if on {
                assert_ne!(a.dxil, b.dxil);
            } else {
                assert_eq!(a.dxil, b.dxil);
            }
            for original in [&a, &b] {
                validator.validate(&mut original.dxil.clone()).expect("validate mode-specific DXIL");
            }
            if on {
                let direct = translate(&joined(1, 1, 1)).unwrap();
                validator.validate(&mut direct.dxil.clone()).expect("validate same-mode join");
                check(translate(&joined(0, 1, 1)));
                check(translate(&[&[0xBF06_8003, 0xBF85_0003][..], &set_ieee(1), &op].concat()));
                check(translate(&[&[0xB983_0241, WAIT][..], &op].concat()));
                // One MODE write covering bit 9 and a neighboring field.
                check(translate(&[&[0xBA80_0A01, 2, WAIT][..], &op].concat()));
                check(translate(&loop_med3(1, 0, false, 1)));
                for body in [loop_med3(1, 1, false, 1), loop_med3(0, 0, true, 1)] {
                    let repeated = translate(&body).unwrap();
                    validator.validate(&mut repeated.dxil.clone()).expect("validate loop DXIL");
                }
                let readback = [set_ieee(1).as_slice(), &[0xB906_0241], &op].concat();
                assert!(matches!(translate(&readback),
                    Err(ShaderError::Unsupported { what: "MODE.IEEE readback needs guest-wave state", .. })));
            }
            eprintln!("guest wave{} MODE.IEEE probe {state}", if guest64 { 64 } else { 32 });
        }
        return;
    }
    for (setting, state) in [(None, "default"), (Some("0"), "off"), (Some("1"), "on")] {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "med3_ieee_modes_and_control_flow", "--nocapture"]).env(PHASE, state);
        if let Some(setting) = setting {
            command.env("LARP_MED3_IEEE", setting);
        } else {
            command.env_remove("LARP_MED3_IEEE");
        }
        let result = command.output().unwrap();
        assert!(result.status.success(), "{state}:\n{}{}", String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr));
        eprint!("{}", String::from_utf8_lossy(&result.stderr));
    }
}
