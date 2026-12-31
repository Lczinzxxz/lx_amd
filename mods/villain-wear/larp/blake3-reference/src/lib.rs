//! BLAKE3 hashes, computed by the official reference implementation (`reference_impl.rs`, BLAKE3-team/BLAKE3 1.8.7,
//! CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception; see LICENSE_* beside Cargo.toml) and given the API the
//! larp crates use from the `blake3` crate: `hash`, `Hasher::{new, update, finalize}`, `Hash::{as_bytes, to_hex}`.
//! The same digests, no SIMD: scalar code only, so the portable Linux .so stays free of AVX.
//!
//! This wrapper: Villain Wear, GPL-3.0-or-later.

// unchanged upstream file: its keyed and derive-key modes are not used here
#[allow(dead_code, clippy::all)]
mod reference_impl;

pub const OUT_LEN: usize = 32;

/// A 32-byte BLAKE3 digest.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Hash([u8; OUT_LEN]);

impl Hash {
    pub const fn from_bytes(bytes: [u8; OUT_LEN]) -> Hash {
        Hash(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; OUT_LEN] {
        &self.0
    }

    /// Lowercase hex, 64 characters.
    pub fn to_hex(&self) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut s = String::with_capacity(2 * OUT_LEN);
        for b in self.0 {
            s.push(char::from(DIGITS[usize::from(b >> 4)]));
            s.push(char::from(DIGITS[usize::from(b & 0xF)]));
        }
        s
    }
}

impl From<[u8; OUT_LEN]> for Hash {
    fn from(bytes: [u8; OUT_LEN]) -> Hash {
        Hash(bytes)
    }
}

impl From<Hash> for [u8; OUT_LEN] {
    fn from(h: Hash) -> [u8; OUT_LEN] {
        h.0
    }
}

impl core::fmt::Display for Hash {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl core::fmt::Debug for Hash {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Hash({})", self.to_hex())
    }
}

/// An incremental hasher: any number of `update` calls, then `finalize`.
pub struct Hasher(reference_impl::Hasher);

impl Hasher {
    pub fn new() -> Hasher {
        Hasher(reference_impl::Hasher::new())
    }

    pub fn update(&mut self, input: &[u8]) -> &mut Hasher {
        self.0.update(input);
        self
    }

    /// The digest of everything added so far (the hasher can take more input after).
    pub fn finalize(&self) -> Hash {
        let mut out = [0u8; OUT_LEN];
        self.0.finalize(&mut out);
        Hash(out)
    }
}

impl Default for Hasher {
    fn default() -> Hasher {
        Hasher::new()
    }
}

/// The BLAKE3 digest of `input`.
pub fn hash(input: &[u8]) -> Hash {
    let mut h = Hasher::new();
    h.update(input);
    h.finalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The input pattern of the official test vectors (`test_vectors.json`): byte i is i % 251.
    fn input(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    /// A deterministic pseudo-random stream (xorshift), for inputs with no pattern.
    fn noise(len: usize, seed: u64) -> Vec<u8> {
        let mut x = seed | 1;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    /// `"name": value` in one case of `test_vectors.json` (a number, or a string without quotes).
    fn field<'a>(case: &'a str, name: &str) -> &'a str {
        let at = case.find(&format!("\"{name}\": ")).unwrap_or_else(|| panic!("{name}")) + name.len() + 4;
        case[at..].trim_start_matches('"').split(['"', ',', '\n']).next().unwrap()
    }

    /// The official vectors (`test_vectors.json`, unchanged from BLAKE3-team/BLAKE3 tag 1.8.7): every case's 131-byte
    /// extended output in all three modes from the reference code, and its 32-byte digest through this crate's API, in
    /// one shot and fed in pieces.
    #[test]
    fn official_test_vectors() {
        let json = include_str!("../test_vectors.json");
        let key: [u8; 32] = field(json, "key").as_bytes().try_into().unwrap();
        let context = field(json, "context_string");
        let cases: Vec<&str> = json.split("\"input_len\"").skip(1).collect();
        assert_eq!(cases.len(), 35);
        for case in cases {
            let case = format!("\"input_len\"{case}");
            let len: usize = field(&case, "input_len").parse().unwrap();
            let data = input(len);
            for (mode, mut h) in [
                ("hash", reference_impl::Hasher::new()),
                ("keyed_hash", reference_impl::Hasher::new_keyed(&key)),
                ("derive_key", reference_impl::Hasher::new_derive_key(context)),
            ] {
                h.update(&data);
                let mut out = vec![0u8; field(&case, mode).len() / 2];
                h.finalize(&mut out);
                let hex: String = out.iter().map(|b| format!("{b:02x}")).collect();
                assert_eq!(hex, field(&case, mode), "{mode}, len {len}");
            }
            let want = &field(&case, "hash")[..64];
            assert_eq!(hash(&data).to_hex(), want, "len {len}");
            let mut pieces = Hasher::new();
            for piece in data.chunks(97) {
                pieces.update(piece);
            }
            assert_eq!(pieces.finalize().to_hex(), want, "pieces, len {len}");
        }
        assert_eq!(hash(b"").to_string(), hash(b"").to_hex());
    }

    #[test]
    fn same_as_upstream_at_every_boundary() {
        // block (64), chunk (1024) and subtree edges, both sides of each, as in the official vector lengths
        let mut lens = vec![0, 1, 2, 7, 8, 63, 64, 65, 127, 128, 129, 1023, 1024, 1025, 2047, 2048, 2049, 3072, 3073];
        lens.extend([4095, 4096, 4097, 5120, 5121, 6144, 6145, 7168, 7169, 8191, 8192, 8193, 16384, 31744, 102400]);
        lens.extend([65535, 65536, 65537, 1 << 20, (1 << 20) + 1]);
        for len in lens {
            for data in [input(len), noise(len, len as u64 + 7)] {
                let want = upstream_blake3::hash(&data);
                assert_eq!(hash(&data).as_bytes(), want.as_bytes(), "len {len}");
                assert_eq!(hash(&data).to_hex(), want.to_hex().to_string(), "hex, len {len}");
            }
        }
    }

    #[test]
    fn large_input_same_as_upstream() {
        let data = noise(9 * 1024 * 1024 + 333, 42);
        assert_eq!(hash(&data).as_bytes(), upstream_blake3::hash(&data).as_bytes());
    }

    #[test]
    fn incremental_same_as_one_shot_and_upstream() {
        let data = noise(70_000, 3);
        let want = upstream_blake3::hash(&data);
        // pieces that straddle block and chunk edges in every way
        for step in [1usize, 3, 63, 64, 65, 1000, 1023, 1024, 1025, 4096, 33_333] {
            let mut h = Hasher::new();
            for piece in data.chunks(step) {
                h.update(piece);
            }
            assert_eq!(h.finalize().as_bytes(), want.as_bytes(), "step {step}");
        }
        // the way the larp crates use it: several updates, finalize, and updating after a finalize
        let mut ours = Hasher::new();
        let mut theirs = upstream_blake3::Hasher::new();
        for part in [&data[..10], &4u64.to_le_bytes()[..], b"tail", &data[10..5000]] {
            ours.update(part);
            theirs.update(part);
            assert_eq!(ours.finalize().as_bytes(), theirs.finalize().as_bytes());
        }
        assert_eq!(Hasher::default().finalize(), hash(b""));
    }
}
