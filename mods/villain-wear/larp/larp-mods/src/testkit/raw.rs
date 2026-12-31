//! Archives built by hand, field by field, for tests and the standard's
//! examples: the bytes a mod file's packer would never write, and the
//! places in an archive where a test changes them.
//!
//! The offsets are those of a comment-free archive as
//! [`zip::write`](crate::zip::write) or [`hand_built`] lays it out.

use crate::zip::MIMETYPE;

/// One entry of a hand-built archive, with every field set by the caller.
pub struct Raw {
    pub name: Vec<u8>,
    pub method: u16,
    pub flags: u16,
    /// The bytes the entry holds, as the file holds them.
    pub packed: Vec<u8>,
    pub crc: u32,
    /// The size the entry declares it unpacks to.
    pub size: u32,
    pub extra: Vec<u8>,
    pub comment: Vec<u8>,
}

impl Raw {
    /// A stored entry with the UTF-8 flag, as the packer writes one.
    pub fn stored(name: &str, plain: &[u8]) -> Raw {
        Raw {
            name: name.as_bytes().to_vec(),
            method: 0,
            flags: 0x0800,
            packed: plain.to_vec(),
            crc: crc32(plain),
            size: plain.len() as u32,
            extra: Vec::new(),
            comment: Vec::new(),
        }
    }

    /// A Deflate entry with the UTF-8 flag.
    pub fn deflated(name: &str, plain: &[u8]) -> Raw {
        Raw {
            method: 8,
            packed: raw_deflate(plain),
            ..Raw::stored(name, plain)
        }
    }
}

/// The first entry every mod begins with.
pub fn mimetype() -> Raw {
    Raw::stored("mimetype", MIMETYPE.as_bytes())
}

/// The CRC-32 of ZIP, computed apart from the reader's own.
pub fn crc32(bytes: &[u8]) -> u32 {
    zlib_rs::crc32::crc32(0, bytes)
}

/// Raw Deflate (no zlib header), as a ZIP entry holds it.
pub fn raw_deflate(plain: &[u8]) -> Vec<u8> {
    let mut buf = vec![0u8; zlib_rs::compress_bound(plain.len()) + 64];
    let config = zlib_rs::DeflateConfig {
        window_bits: -15,
        ..zlib_rs::DeflateConfig::new(6)
    };
    let (packed, rc) = zlib_rs::compress_slice(&mut buf, plain, config);
    assert_eq!(rc, zlib_rs::ReturnCode::Ok);
    packed.to_vec()
}

/// A zlib stream of `plain` whose header sets the preset-dictionary flag
/// (FDICT) and names a dictionary of the one byte `x`: complete and
/// correct, but no reader of this standard has the dictionary.
pub fn zlib_with_dictionary(plain: &[u8]) -> Vec<u8> {
    let adler32 = |bytes: &[u8]| {
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in bytes {
            a = (a + u32::from(byte)) % 65_521;
            b = (b + a) % 65_521;
        }
        b << 16 | a
    };
    // CMF 0x78 (Deflate, a 32 KiB window); FLG 0x20 sets FDICT and makes
    // the two bytes a multiple of 31.
    let mut out = vec![0x78, 0x20];
    out.extend_from_slice(&adler32(b"x").to_be_bytes());
    out.extend_from_slice(&raw_deflate(plain));
    out.extend_from_slice(&adler32(plain).to_be_bytes());
    out
}

/// An archive of `entries` exactly as given, after `lead` bytes that the
/// offsets account for. Every entry has version 20, the time 1980-01-01
/// 00:00, disk 0 and external attributes 0, as [`zip::write`]'s entries
/// have.
///
/// [`zip::write`]: crate::zip::write
pub fn hand_built(lead: &[u8], entries: &[Raw]) -> Vec<u8> {
    let mut out = lead.to_vec();
    let mut dir = Vec::new();
    for e in entries {
        let offset = out.len() as u32;
        let fixed = |out: &mut Vec<u8>| {
            for v in [20u16, e.flags, e.method, 0, 0x21] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            for v in [e.crc, e.packed.len() as u32, e.size] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            out.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
            out.extend_from_slice(&(e.extra.len() as u16).to_le_bytes());
        };
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        fixed(&mut out);
        out.extend_from_slice(&e.name);
        out.extend_from_slice(&e.extra);
        out.extend_from_slice(&e.packed);
        dir.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        dir.extend_from_slice(&20u16.to_le_bytes());
        fixed(&mut dir);
        dir.extend_from_slice(&(e.comment.len() as u16).to_le_bytes());
        dir.extend_from_slice(&[0; 8]); // disk, internal and external attributes
        dir.extend_from_slice(&offset.to_le_bytes());
        dir.extend_from_slice(&e.name);
        dir.extend_from_slice(&e.extra);
        dir.extend_from_slice(&e.comment);
    }
    let dir_offset = out.len() as u32;
    out.extend_from_slice(&dir);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]); // disk numbers
    let count = entries.len() as u16;
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&(dir.len() as u32).to_le_bytes());
    out.extend_from_slice(&dir_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

pub fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

pub fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

pub fn set16(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

pub fn set32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// Where the end record of a comment-free archive starts.
pub fn end(bytes: &[u8]) -> usize {
    bytes.len() - 22
}

/// Where entry `i`'s central record starts.
pub fn central(bytes: &[u8], i: usize) -> usize {
    let mut at = le32(bytes, end(bytes) + 16) as usize;
    for _ in 0..i {
        at += 46
            + le16(bytes, at + 28) as usize
            + le16(bytes, at + 30) as usize
            + le16(bytes, at + 32) as usize;
    }
    at
}

/// Where entry `i`'s local header starts.
pub fn local(bytes: &[u8], i: usize) -> usize {
    le32(bytes, central(bytes, i) + 42) as usize
}

/// Where entry `i`'s data starts.
pub fn data(bytes: &[u8], i: usize) -> usize {
    let at = local(bytes, i);
    at + 30 + le16(bytes, at + 26) as usize + le16(bytes, at + 28) as usize
}
