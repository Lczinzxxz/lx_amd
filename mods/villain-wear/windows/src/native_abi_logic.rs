//! Shape checks of host-patched title code for the native texture paths (`native_engine::check_abi`). Pure, so the
//! Linux test build runs them too (src/lib.rs includes this file under `cfg(test)`).

/// The renderer entry's first 13 bytes: the title's own prologue, or the host's patch of it, a `jmp rel32` to the
/// host's stub over the first six bytes (`e9 <rel32> cc`) with the rest of the prologue after it. The jump's distance
/// differs per host build (VODKA 0.7.x `db a2 06 fb`, 0.8.1 `0b 97 b1 fa`, read live 12-19), so only its shape counts.
pub fn renderer_entry_ok(b: &[u8; 13]) -> bool {
    const OWN: [u8; 13] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x48];
    const AFTER_JMP: [u8; 8] = [0xcc, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x48];
    *b == OWN || (b[0] == 0xe9 && b[5..] == AFTER_JMP)
}

#[cfg(test)]
mod renderer_entry_tests {
    use super::renderer_entry_ok;

    #[test]
    fn own_prologue_and_every_host_jump_pass_other_bytes_do_not() {
        let own = [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x48];
        let vodka07 = [0xe9, 0xdb, 0xa2, 0x06, 0xfb, 0xcc, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x48];
        let vodka081 = [0xe9, 0x0b, 0x97, 0xb1, 0xfa, 0xcc, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x48];
        assert!(renderer_entry_ok(&own) && renderer_entry_ok(&vodka07) && renderer_entry_ok(&vodka081));
        let mut other_fn = vodka081;
        other_fn[12] = 0x38; // a different frame size: another function
        assert!(!renderer_entry_ok(&other_fn));
        let mut call = vodka081;
        call[0] = 0xe8; // a call, not the host's jump
        assert!(!renderer_entry_ok(&call));
    }
}
