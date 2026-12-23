//! Entries of `by_hash::IDLE_LDS_READS` added for captured LDS faults. The list file is data
//! only (not part of the translator's identity), so only these programs' cache entries change.

const IDLE_LDS_READS: &[u64] = include!("../src/emit/by_hash/idle_lds_reads.rs");

#[test]
fn water_patch_culling_reads_idle_lds_guarded() {
    assert!(IDLE_LDS_READS.contains(&0xcbf9b65f2249ba96));
}

#[test]
fn plane_shot_reads_idle_lds_guarded() {
    assert!(IDLE_LDS_READS.contains(&0xbad01f53f53248e5));
}

#[test]
fn static_sphere_reads_idle_lds_guarded() {
    assert!(IDLE_LDS_READS.contains(&0x06cf47dbd76827cd));
}

#[test]
fn entries_are_unique() {
    let mut sorted = IDLE_LDS_READS.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), IDLE_LDS_READS.len());
}
