//! CPU-only regression for the own-bits key on a real container parse.

#[path = "page_boundaries/page_boundary_input.rs"]
mod fixture;

use larp_shader::emit;

#[test]
fn own_bits_digest_requires_a_split_wave64_compute_group() {
    let no_rules = [0; 32];
    assert_eq!(emit::rules_for(b"not a DXBC container"), no_rules);
    let mut expected = blake3::Hasher::new();
    expected.update(&13u64.to_le_bytes());
    expected.update(&32u64.to_le_bytes());
    expected.update(blake3::hash(include_bytes!("../src/emit/own_bits.rs")).as_bytes());
    let expected = *expected.finalize().as_bytes();
    let code = [0xbf81_0000]; // s_endpgm.
    for (guest64, threads, host32_wants_own_bits) in [
        (true, [32, 1, 1], false),
        (true, [33, 1, 1], true),
        (true, [8, 8, 1], true),
        (true, [128, 1, 1], true),
        (false, [64, 1, 1], false),
    ] {
        let container = fixture::compute_container(&code, 4, 4 << 1, threads, guest64);
        emit::set_host_max_wave(64);
        assert_eq!(emit::rules_for(&container), no_rules, "{guest64} {threads:?}");
        emit::set_host_max_wave(32);
        let want = if host32_wants_own_bits { expected } else { no_rules };
        assert_eq!(emit::rules_for(&container), want, "{guest64} {threads:?}");
    }
    emit::set_host_max_wave(64);
}
