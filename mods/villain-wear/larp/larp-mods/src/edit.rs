//! The byte encoding of an edit: one piece's changes to one decoded chunk.
//!
//! An edit is one zlib stream (RFC 1950). Inflated, it is a sequence of
//! runs. A run is `skip` as unsigned LEB128, `len` as unsigned LEB128 (at
//! least 1), then `len` bytes. A cursor starts at 0; each run moves it
//! forward by `skip`, writes its bytes there, and leaves it after them. The
//! cursor never passes the chunk's edited size (its `grown_size` when it
//! grows, else its `decoded_size`). There is at least one run
//! and no trailing bytes. Only one form is read for any edit: each number
//! is written in as few bytes as it needs (so `0x80 0x00` for 0 is
//! refused), and every run after the first has a `skip` of at least 1 (two
//! runs back to back are written as one). Bytes the runs skip stay as the
//! game has them, so an edit carries only the bytes a mod changes and
//! nothing of the title.

use std::borrow::Cow;

use crate::{Claim, Refusal};

/// The largest decoded chunk, in bytes.
const MAX_CHUNK: u32 = 256 << 20;

/// The edit that turns `original` into `replacement`, of one length: one
/// run for each stretch of bytes that differ. Every changed byte must lie
/// inside one of the piece's `claims`. For a chunk that grows, `original`
/// is the game's bytes followed by zeros up to the grown size, as
/// [`Builder::chunk`](crate::package::Builder::chunk) gives it.
pub fn encode(original: &[u8], replacement: &[u8], claims: &[Claim]) -> Result<Vec<u8>, Refusal> {
    if original.len() != replacement.len() {
        return Err(Refusal::new(format!(
            "The new chunk is {} bytes but the one it is made from is {}; an edit is made between two chunks of one length.",
            replacement.len(),
            original.len()
        )));
    }
    if original.len() > MAX_CHUNK as usize {
        return Err(too_large(original.len()));
    }
    let claims = apart(claims);
    let mut plain = Vec::new();
    let (mut cursor, mut i) = (0, 0);
    while i < original.len() {
        if original[i] == replacement[i] {
            i += 1;
            continue;
        }
        let start = i;
        while i < original.len() && original[i] != replacement[i] {
            i += 1;
        }
        if !claimed(start as u32, i as u32, &claims) {
            return Err(Refusal::new(format!(
                "This piece changes {} bytes from byte {start} of the chunk, outside every range it claims; \
                 widen the piece's claims or leave those bytes as the game has them.",
                i - start
            )));
        }
        push_leb((start - cursor) as u32, &mut plain);
        push_leb((i - start) as u32, &mut plain);
        plain.extend_from_slice(&replacement[start..i]);
        cursor = i;
    }
    if plain.is_empty() {
        return Err(Refusal::new(
            "The new chunk is the same as the game's, so this piece has no edit to make in it.",
        ));
    }
    deflate(&plain)
}

/// The edit that writes `runs`, each (where it starts, its bytes), over a
/// chunk of `edited_size` bytes, as they are given: for a chunk whose
/// starting bytes the caller knows and this crate does not, so the caller
/// says which bytes differ (an appended chunk with a `made` table, as
/// [`Builder::appended_made`](crate::package::Builder::appended_made)
/// takes it). There is at least one run, none of them empty, in order of
/// where they start, apart and not touching (two runs that touch are one),
/// and the last ends within `edited_size`; anything else is refused.
pub fn encode_runs(runs: &[(u32, &[u8])], edited_size: u32) -> Result<Vec<u8>, Refusal> {
    if edited_size > MAX_CHUNK {
        return Err(too_large(edited_size as usize));
    }
    if runs.is_empty() {
        return Err(Refusal::new(
            "This piece is given no run to write; an edit writes at least one.",
        ));
    }
    let mut plain = Vec::new();
    let mut cursor: Option<u64> = None;
    for &(at, bytes) in runs {
        if bytes.is_empty() {
            return Err(Refusal::new(format!(
                "This piece is given a run of no bytes at byte {at}; a run writes at least one."
            )));
        }
        let end = u64::from(at) + bytes.len() as u64;
        if end > u64::from(edited_size) {
            return Err(Refusal::new(format!(
                "This piece is given a run that writes up to byte {end} of a chunk that is only \
                 {edited_size} bytes long."
            )));
        }
        let skip = match cursor {
            None => u64::from(at),
            Some(cursor) if u64::from(at) == cursor => {
                return Err(Refusal::new(format!(
                    "This piece is given two runs that touch at byte {at}; write them as one run."
                )));
            }
            Some(cursor) if u64::from(at) < cursor => {
                return Err(Refusal::new(format!(
                    "This piece is given runs out of order or share bytes at byte {at}; give them \
                     in order of where they start, apart."
                )));
            }
            Some(cursor) => u64::from(at) - cursor,
        };
        push_leb(skip as u32, &mut plain);
        push_leb(bytes.len() as u32, &mut plain);
        plain.extend_from_slice(bytes);
        cursor = Some(end);
    }
    deflate(&plain)
}

/// Checks that `edit` is well formed for a chunk whose edited size is
/// `edited_size` bytes (its `grown_size` when it grows, else its
/// `decoded_size`) and writes only inside `claims`.
pub fn validate(edit: &[u8], edited_size: u32, claims: &[Claim]) -> Result<(), Refusal> {
    let plain = inflate_edit(edit, edited_size)?;
    let claims = apart(claims);
    each_run(&plain, edited_size, |run| {
        let end = run.at + run.bytes.len();
        if claimed(run.at as u32, end as u32, &claims) {
            return Ok(());
        }
        Err(Refusal::new(format!(
            "An edit in this mod writes {} bytes from byte {} of its chunk, outside every range its piece claims.",
            run.bytes.len(),
            run.at
        )))
    })
}

/// Writes `edit`'s runs into `out`, the decoded chunk. The edit should have
/// passed [`validate`]; even so, every run is checked in a first pass, and
/// nothing is written unless all of them fit.
pub fn apply(edit: &[u8], out: &mut [u8]) -> Result<(), Refusal> {
    let size = u32::try_from(out.len()).map_err(|_| too_large(out.len()))?;
    let plain = inflate_edit(edit, size)?;
    each_run(&plain, size, |_| Ok(()))?;
    each_run(&plain, size, |run| {
        out[run.at..run.at + run.bytes.len()].copy_from_slice(run.bytes);
        Ok(())
    })
}

/// One run of an inflated edit: where it writes in the chunk, and what.
struct Run<'a> {
    at: usize,
    bytes: &'a [u8],
}

/// Inflates an edit for a chunk whose edited size is `edited_size` bytes. A
/// sensible edit inflates to at most `edited_size + 10 * runs` bytes;
/// anything longer than `2 * edited_size + 64` is refused before it is read.
fn inflate_edit(edit: &[u8], edited_size: u32) -> Result<Vec<u8>, Refusal> {
    if edited_size > MAX_CHUNK {
        return Err(too_large(edited_size as usize));
    }
    inflate(edit, 2 * edited_size as usize + 64).ok_or_else(|| {
        Refusal::new(
            "An edit in this mod is damaged or cut short, or unpacks to far more than its chunk could need.",
        )
    })
}

/// Walks an inflated edit run by run, handing each to `visit`. Checks that
/// each run is whole, not empty, written in the canonical form, and inside
/// a chunk whose edited size is `edited_size` bytes. Nothing is collected:
/// the number of runs comes from the mod, so it must not decide how much is
/// allocated.
fn each_run<'a>(
    plain: &'a [u8],
    edited_size: u32,
    mut visit: impl FnMut(Run<'a>) -> Result<(), Refusal>,
) -> Result<(), Refusal> {
    let (mut pos, mut cursor) = (0, 0u64);
    let mut first = true;
    while pos < plain.len() {
        let skip = read_leb(plain, &mut pos)?;
        let len = read_leb(plain, &mut pos)?;
        if skip == 0 && !first {
            return Err(Refusal::new(
                "An edit in this mod has two runs back to back, which must be written as one run.",
            ));
        }
        if len == 0 {
            return Err(Refusal::new(
                "An edit in this mod has a run of no bytes, which the standard does not allow.",
            ));
        }
        let at = cursor + u64::from(skip);
        let end = at + u64::from(len);
        if end > u64::from(edited_size) {
            return Err(Refusal::new(format!(
                "An edit in this mod writes up to byte {end} of a chunk that is only {edited_size} bytes long."
            )));
        }
        let bytes = plain.get(pos..pos + len as usize).ok_or_else(cut_short)?;
        pos += len as usize;
        visit(Run {
            at: at as usize,
            bytes,
        })?;
        cursor = end;
        first = false;
    }
    if first {
        return Err(Refusal::new(
            "An edit in this mod is empty; an edit must change at least one byte.",
        ));
    }
    Ok(())
}

/// Whether every byte of `start..end` lies inside some claim. `claims`
/// are sorted and apart, as [`apart`] gives them; they may touch, so a run
/// may cross from one into the next. The claim a run starts in is found by
/// a binary search, so a check costs no more for an edit with many claims.
fn claimed(mut start: u32, end: u32, claims: &[Claim]) -> bool {
    let mut at = claims.partition_point(|claim| claim.end <= start);
    while start < end {
        match claims.get(at) {
            Some(claim) if claim.start <= start => start = claim.end,
            _ => return false,
        }
        at += 1;
    }
    true
}

/// Whether byte `at` lies inside one of `claims`, which are sorted and
/// apart, as [`apart`] gives them.
pub(crate) fn inside(at: u32, claims: &[Claim]) -> bool {
    let i = claims.partition_point(|claim| claim.end <= at);
    claims.get(i).is_some_and(|claim| claim.start <= at)
}

/// `claims` sorted by start, with claims that share bytes joined, so that
/// no two share a byte. Claims an index gives are already so, and are
/// borrowed as they are.
pub(crate) fn apart(claims: &[Claim]) -> Cow<'_, [Claim]> {
    if claims.windows(2).all(|pair| pair[0].end <= pair[1].start) {
        return Cow::Borrowed(claims);
    }
    let mut sorted = claims.to_vec();
    sorted.sort_unstable_by_key(|claim| claim.start);
    let mut joined: Vec<Claim> = Vec::with_capacity(sorted.len());
    for claim in sorted {
        match joined.last_mut() {
            Some(last) if claim.start < last.end => last.end = last.end.max(claim.end),
            _ => joined.push(claim),
        }
    }
    Cow::Owned(joined)
}

fn push_leb(mut value: u32, out: &mut Vec<u8>) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// Reads one unsigned LEB128 number that fits in 32 bits, written in as
/// few bytes as it needs.
fn read_leb(plain: &[u8], pos: &mut usize) -> Result<u32, Refusal> {
    let mut value = 0u64;
    for shift in (0..35).step_by(7) {
        let byte = *plain.get(*pos).ok_or_else(cut_short)?;
        *pos += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            // A last byte of 0 after others adds nothing: the number was
            // written longer than needed.
            if byte == 0 && shift > 0 {
                return Err(Refusal::new(
                    "An edit in this mod writes a number in more bytes than it needs, which the standard does not allow.",
                ));
            }
            return u32::try_from(value).map_err(|_| too_large_number());
        }
    }
    Err(too_large_number())
}

fn cut_short() -> Refusal {
    Refusal::new("An edit in this mod ends in the middle of a run; the file may be damaged.")
}

fn too_large_number() -> Refusal {
    Refusal::new(
        "An edit in this mod holds a number too large for any chunk; the file may be damaged.",
    )
}

fn too_large(size: usize) -> Refusal {
    Refusal::new(format!(
        "A chunk of {size} bytes is larger than the 256 MiB a mod may edit."
    ))
}

/// Compresses an inflated edit at zlib level 6.
pub(crate) fn deflate(plain: &[u8]) -> Result<Vec<u8>, Refusal> {
    let mut buf = vec![0u8; zlib_rs::compress_bound(plain.len())];
    let (packed, rc) = zlib_rs::compress_slice(&mut buf, plain, zlib_rs::DeflateConfig::new(6));
    if rc != zlib_rs::ReturnCode::Ok {
        return Err(Refusal::new(
            "The packer could not pack this piece's edit; the fault is the packer's, not the mod's.",
        ));
    }
    Ok(packed.to_vec())
}

/// Inflates a whole zlib stream, or `None` if it is damaged, cut short, or
/// longer than `limit`. The buffer grows as the stream needs it: an edit is
/// usually far smaller than the limit its chunk allows.
pub(crate) fn inflate(stream: &[u8], limit: usize) -> Option<Vec<u8>> {
    // A byte more than the limit, so a longer stream shows as one.
    let room = limit + 1;
    let mut out = vec![0u8; room.min(64 << 10)];
    let mut state = zlib_rs::Inflate::new(true, 15);
    loop {
        let (before_in, before_out) = (state.total_in(), state.total_out());
        if before_out as usize == out.len() {
            if out.len() == room {
                return None;
            }
            out.resize(out.len().saturating_mul(2).min(room), 0);
        }
        let status = state
            .decompress(
                &stream[before_in as usize..],
                &mut out[before_out as usize..],
                zlib_rs::InflateFlush::NoFlush,
            )
            .ok()?;
        if status == zlib_rs::Status::StreamEnd {
            // An edit is one stream: nothing may follow it.
            if state.total_in() as usize != stream.len() {
                return None;
            }
            break;
        }
        if state.total_in() == before_in && state.total_out() == before_out {
            return None;
        }
    }
    out.truncate(state.total_out() as usize);
    (out.len() <= limit).then_some(out)
}

#[cfg(test)]
// `&[0..8]` is a list of one claim, not a mistaken range of numbers.
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    fn zlib_for_test(plain: &[u8]) -> Vec<u8> {
        let mut buf = vec![0u8; zlib_rs::compress_bound(plain.len())];
        let (packed, rc) = zlib_rs::compress_slice(&mut buf, plain, zlib_rs::DeflateConfig::new(6));
        assert_eq!(rc, zlib_rs::ReturnCode::Ok);
        packed.to_vec()
    }

    fn inflate_for_test(stream: &[u8]) -> Vec<u8> {
        inflate(stream, 1 << 20).expect("the edit inflates")
    }

    #[test]
    fn an_edit_carries_only_the_bytes_that_differ() {
        let original = [1u8; 64];
        let mut new = original;
        new[10] = 9;
        new[11] = 8;
        new[40] = 7;
        let e = encode(&original, &new, &[0..64]).unwrap();
        let mut out = original;
        apply(&e, &mut out).unwrap();
        assert_eq!(out, new);
        let plain = inflate_for_test(&e); // skip 10, len 2, 9 8, skip 28, len 1, 7
        assert_eq!(plain, [10, 2, 9, 8, 28, 1, 7]);
    }

    #[test]
    fn a_difference_outside_every_claim_is_refused() {
        let original = [0u8; 16];
        let mut new = original;
        new[12] = 1;
        assert!(encode(&original, &new, &[0..8]).is_err());
    }

    #[test]
    fn identical_bytes_are_refused_as_no_edit() {
        assert!(encode(&[5; 8], &[5; 8], &[0..8]).is_err());
    }

    #[test]
    fn a_run_past_the_end_or_outside_its_claims_is_refused() {
        let e = zlib_for_test(&[6, 4, 1, 1, 1, 1]); // writes 6..10 of an 8-byte chunk
        assert!(validate(&e, 8, &[0..8]).is_err());
        let e = zlib_for_test(&[6, 2, 1, 1]); // writes 6..8, claim is 0..4
        assert!(validate(&e, 8, &[0..4]).is_err());
    }

    #[test]
    fn a_stream_that_needs_a_preset_dictionary_is_refused() {
        let plain = [0, 1, 9];
        assert!(validate(&zlib_for_test(&plain), 8, &[0..8]).is_ok());
        let e = crate::testkit::raw::zlib_with_dictionary(&plain);
        assert!(validate(&e, 8, &[0..8]).is_err());
        assert!(apply(&e, &mut [0; 8]).is_err());
    }

    #[test]
    fn an_empty_run_trailing_bytes_or_no_stream_is_refused() {
        for plain in [&[0u8, 0][..], &[0, 1, 9, 0], &[][..]] {
            assert!(validate(&zlib_for_test(plain), 8, &[0..8]).is_err());
        }
        assert!(validate(b"not zlib", 8, &[0..8]).is_err());
    }

    #[test]
    fn bytes_after_the_stream_are_refused() {
        let mut e = zlib_for_test(&[0, 1, 9]);
        assert!(validate(&e, 8, &[0..8]).is_ok());
        e.push(0);
        assert!(validate(&e, 8, &[0..8]).is_err());
    }

    #[test]
    fn a_number_written_longer_than_needed_is_refused() {
        assert!(validate(&zlib_for_test(&[0, 1, 9]), 8, &[0..8]).is_ok());
        // skip 0 as 0x80 0x00, then len 1 as 0x81 0x00.
        assert!(validate(&zlib_for_test(&[0x80, 0, 1, 9]), 8, &[0..8]).is_err());
        assert!(validate(&zlib_for_test(&[0, 0x81, 0, 9]), 8, &[0..8]).is_err());
    }

    #[test]
    fn back_to_back_runs_are_refused() {
        assert!(validate(&zlib_for_test(&[0, 1, 9, 1, 1, 8]), 8, &[0..8]).is_ok());
        let e = zlib_for_test(&[0, 1, 9, 0, 1, 8]);
        assert!(validate(&e, 8, &[0..8]).is_err());
        assert!(apply(&e, &mut [0u8; 8]).is_err());
    }

    #[test]
    fn an_edit_that_unpacks_past_the_limit_is_refused() {
        // A chunk of 8 bytes allows 2 * 8 + 64 = 80 inflated bytes.
        assert!(inflate_edit(&zlib_for_test(&[0; 80]), 8).is_ok());
        let e = zlib_for_test(&[0; 81]);
        assert!(inflate_edit(&e, 8).is_err());
        assert!(validate(&e, 8, &[0..8]).is_err());
    }

    #[test]
    fn apply_refuses_a_run_past_the_end_and_writes_nothing() {
        // The first run writes byte 0; the second writes 7..11 of 8.
        let e = zlib_for_test(&[0, 1, 1, 6, 4, 1, 1, 1, 1]);
        let mut out = [7u8; 8];
        assert!(apply(&e, &mut out).is_err());
        assert_eq!(out, [7; 8]);
    }

    #[test]
    fn a_run_may_cross_from_one_claim_into_the_next() {
        let original = [0u8; 8];
        let mut new = original;
        new[3] = 1;
        new[4] = 1;
        let e = encode(&original, &new, &[4..8, 0..4]).unwrap();
        assert!(validate(&e, 8, &[0..4, 4..8]).is_ok());
    }

    #[test]
    fn a_run_is_claimed_only_where_claims_cover_it() {
        let claims = [0..4, 4..8, 10..12, 20..30];
        assert!(claimed(0, 8, &claims), "it crosses claims that touch");
        assert!(claimed(5, 6, &claims));
        assert!(!claimed(7, 9, &claims), "it runs into a gap");
        assert!(!claimed(8, 9, &claims));
        assert!(claimed(10, 12, &claims));
        assert!(!claimed(11, 13, &claims));
        assert!(claimed(29, 30, &claims));
        assert!(!claimed(30, 31, &claims), "it starts after the last claim");
        assert!(!claimed(0, 1, &[]));
    }

    #[test]
    fn the_most_claims_and_a_run_in_each_are_checked_in_one_pass() {
        // 65,534 one-byte claims, every other byte, and a run in each: over
        // two billion (run, claim) pairs, so a check that tried every claim
        // for each run would not finish in a test's time.
        let n = 65_534u32;
        let claims: Vec<Claim> = (0..n).map(|k| 2 * k..2 * k + 1).collect();
        let original = vec![0u8; 2 * n as usize];
        let mut new = original.clone();
        for claim in &claims {
            new[claim.start as usize] = 1;
        }
        let e = encode(&original, &new, &claims).unwrap();
        assert!(validate(&e, 2 * n, &claims).is_ok());
        let mut out = original;
        apply(&e, &mut out).unwrap();
        assert_eq!(out, new);
    }

    #[test]
    fn two_edits_with_separate_claims_both_apply() {
        let original = [0u8; 16];
        let (mut a, mut b) = (original, original);
        a[2] = 1;
        b[12] = 2;
        let (ea, eb) = (
            encode(&original, &a, &[0..8]).unwrap(),
            encode(&original, &b, &[8..16]).unwrap(),
        );
        let mut out = original;
        apply(&ea, &mut out).unwrap();
        apply(&eb, &mut out).unwrap();
        assert_eq!((out[2], out[12]), (1, 2));
    }
}
