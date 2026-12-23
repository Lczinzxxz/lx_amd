//! Run the bitcode tests without enabling the shader crate's legacy unit fixtures.

#![allow(dead_code)]

#[path = "../src/emit"]
mod dxil {
    mod bitcode;
}

mod emit {
    pub mod shader {
        pub use larp_shader::emit::{ROOT_CBV_SPACE, SLOT_SHIFTS, SLOT_STRIDES, SLOT_TABLES, USER_DATA_SPACE};
    }
}

#[test]
fn handle_hoisting_is_opt_in() {
    use std::process::Command;

    const EXPECT: &str = "LX_P37_TEST_OPT_EXPECT";
    if let Ok(expected) = std::env::var(EXPECT) {
        assert_eq!(larp_shader::emit::shader_opt(), expected.parse::<u32>().unwrap());
        return;
    }
    for (switch, expected) in [
        (None, 127),
        (Some("invalid"), 127),
        (Some("0"), 0),
        (Some("127"), 127),
        (Some("0x80"), 128),
        (Some("255"), 255),
    ] {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "handle_hoisting_is_opt_in", "--nocapture"]).env(EXPECT, expected.to_string());
        if let Some(value) = switch {
            command.env("LARP_SHADER_OPT", value);
        } else {
            command.env_remove("LARP_SHADER_OPT");
        }
        let output = command.output().expect("child optimizer setting test");
        assert!(output.status.success(), "{switch:?}: {output:?}");
    }
}
