//! DLSSNR-AMD's model files out of the player's `nvngx_dlssnr.dll`, without the Python its own scripts need. The DLL is only
//! read, never loaded: its weights lie in it as resources, and their bytes are put in the order DLSSNR-AMD reads them in
//! (`silver.txt`, `small.txt`: places only, nothing of NVIDIA's). Each file must be the one DLSSNR-AMD was tested with.
//!
//! From KittenSX, `apps/kittensx/src/launcher/neural.rs` and `apps/kittensx/data` (GPL-3.0-or-later).

use std::collections::HashMap;
use std::io::Read;

use crate::setup::tool::sha256;

pub struct Model {
    pub file: &'static str,
    sum: &'static str,
    resource: &'static str,
    recipe: &'static str,
}

pub const SILVER: Model = Model {
    file: pengvin_gpu::vk::dlssnr::MODEL_SILVER,
    sum: "2b41c888cf4155b8958c665ba64018ab0bd25c85fc71a2b6db86d0d04d1f7fbd",
    resource: "WEIGHTS_HT",
    recipe: include_str!("silver.txt"),
};
pub const SMALL: Model = Model {
    file: pengvin_gpu::vk::dlssnr::MODEL_SMALL,
    sum: "7e966e2639dbec6596aa0bac3b8761137d2c40ca8cb4aca30df7ca10043c6e33",
    resource: "WEIGHTS_CC_SMALL_FP8",
    recipe: include_str!("small.txt"),
};

/// The files named `name` in a ZIP, in any folder of it, unpacked; at most `most` bytes each. `None`: not a ZIP that can be read.
pub fn unzipped(zip: &[u8], name: &str, most: usize) -> Option<Vec<Vec<u8>>> {
    let end = (0..=zip.len().checked_sub(22)?).rev().take(1 << 16).find(|&at| zip[at..].starts_with(b"PK\x05\x06"))?;
    let (count, mut at) = (word(zip, end + 10)?, long(zip, end + 16)?);
    let mut found = Vec::new();
    for _ in 0..count {
        if !zip.get(at..)?.starts_with(b"PK\x01\x02") {
            return None;
        }
        let (way, packed, size) = (word(zip, at + 10)?, long(zip, at + 20)?, long(zip, at + 24)?);
        let (named, extra, note, from) = (word(zip, at + 28)?, word(zip, at + 30)?, word(zip, at + 32)?, long(zip, at + 42)?);
        let path = String::from_utf8_lossy(zip.get(at + 46..at + 46 + named)?).replace('\\', "/");
        at += 46 + named + extra + note;
        if !path.rsplit('/').next().is_some_and(|last| last.eq_ignore_ascii_case(name)) {
            continue;
        }
        let begin = from + 30 + word(zip, from + 26)? + word(zip, from + 28)?;
        let bytes = zip.get(begin..begin + packed)?;
        if size > most {
            return None;
        }
        let out = match way {
            0 => bytes.to_vec(),
            8 => {
                let mut out = Vec::with_capacity(size);
                flate2::read::DeflateDecoder::new(bytes).take(size as u64).read_to_end(&mut out).ok()?;
                out
            }
            _ => return None,
        };
        if out.len() != size {
            return None;
        }
        found.push(out);
    }
    Some(found)
}

fn word(data: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?)))
}

fn long(data: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn wide(data: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?)).ok()
}

/// The first resource of a 64-bit program file under the name `name`.
fn resource<'a>(dll: &'a [u8], name: &str) -> Option<&'a [u8]> {
    let pe = long(dll, 0x3c)?;
    let (sections, optional) = (word(dll, pe + 6)?, word(dll, pe + 20)?);
    let place = |rva: usize| {
        (0..sections).find_map(|i| {
            let at = pe + 24 + optional + 40 * i;
            let (from, size, raw) = (long(dll, at + 12)?, long(dll, at + 16)?, long(dll, at + 20)?);
            (from..from + size).contains(&rva).then(|| raw + rva - from)
        })
    };
    let tree = place(long(dll, pe + 24 + 128)?)?;
    const DEEPER: usize = 0x8000_0000;
    let children = |folder: usize| {
        let count = word(dll, folder + 12).unwrap_or(0) + word(dll, folder + 14).unwrap_or(0);
        (0..count).filter_map(move |i| Some((long(dll, folder + 16 + 8 * i)?, long(dll, folder + 20 + 8 * i)?)))
    };
    let named = |id: usize| {
        if id & DEEPER == 0 {
            return None;
        }
        let at = tree + (id & !DEEPER);
        let text = dll.get(at + 2..at + 2 + 2 * word(dll, at)?)?;
        Some(String::from_utf16_lossy(&text.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()))
    };
    // Kinds, in them names, in them languages.
    for (_, kind) in children(tree).filter(|&(_, at)| at & DEEPER != 0) {
        for (id, names) in children(tree + (kind & !DEEPER)) {
            if named(id).as_deref() != Some(name) || names & DEEPER == 0 {
                continue;
            }
            let (_, leaf) = children(tree + (names & !DEEPER)).next()?;
            let from = place(long(dll, tree + leaf)?)?;
            return dll.get(from..from + long(dll, tree + leaf + 4)?);
        }
    }
    None
}

/// The weights by the name of their layer.
fn records(weights: &[u8]) -> Option<HashMap<&str, &[u8]>> {
    let mut out = HashMap::new();
    let mut at = 8;
    while at < weights.len() {
        let name = weights.get(at + 8..at + 8 + wide(weights, at)?)?;
        at += 8 + name.len();
        let whole = wide(weights, at)?;
        let body = weights.get(at + 8..at + 8 + whole)?;
        out.insert(std::str::from_utf8(name).ok()?, body.get(20..20 + wide(body, 8)?)?);
        at += 8 + whole;
    }
    Some(out)
}

/// A matrix of `rows` by `cols` out of the order the card's own instructions want it in: pieces of 512 bytes with 16 rows of
/// 32, `inner` of them one below the other before the next 32 columns begin.
fn matrix(from: &[u8], rows: usize, cols: usize, inner: usize, out: &mut Vec<u8>) -> Option<()> {
    let start = out.len();
    out.resize(start + rows * cols, 0);
    let from = from.get(..rows * cols)?;
    let to = &mut out[start..];
    for tile in 0..rows / 16 {
        for group in 0..cols / 32 {
            let piece = &from[((tile / inner * (cols / 32) + group) * inner + tile % inner) * 512..][..512];
            for row in 0..16 {
                let line = &mut to[(tile * 16 + row) * cols + group * 32..][..32];
                for (k, byte) in line.iter_mut().enumerate() {
                    *byte = piece[(row % 8 * 4 + k % 8 / 2) * 16 + row / 8 * 8 + k / 8 * 2 + k % 2];
                }
            }
        }
    }
    Some(())
}

/// The queries, keys or values of a wide transformer, which take turns in pieces of 1024 bytes.
fn queries(from: &[u8], which: usize, out: &mut Vec<u8>) -> Option<()> {
    let from = from.get(128..128 + 3 * (1 << 20))?;
    let bits = |value: usize, to: [u32; 5]| to.iter().enumerate().fold(0, |sum, (i, &place)| sum | (value >> i & 1) << place);
    for row in 0..1024 {
        for k in 0..1024 {
            let tile = row >> 5 | (k >> 5) << 5;
            out.push(from[(3 * tile + which) * 1024 + (bits(k, [0, 4, 5, 1, 2]) | bits(row, [6, 7, 8, 3, 9]))]);
        }
    }
    Some(())
}

/// The output projection of the last block: 16 rows of 32 numbers of two bytes.
fn projection(from: &[u8], out: &mut Vec<u8>) -> Option<()> {
    for n in 0..16 {
        for k in 0..32 {
            let at = 2 * (k / 16 * 256 + 32 * (n % 8) + 8 * (k % 8 / 2) + 4 * (n / 8) + k % 2 + 2 * (k % 16 / 8));
            out.extend(from.get(at..at + 2)?);
        }
    }
    Some(())
}

const MAGIC: &[u8] = b"NRMODEL1";

/// A model file of these entries, each on a multiple of 256 bytes: how long its head is, and the head.
fn head(entries: &[(&str, usize)]) -> Vec<u8> {
    let long = 16 + entries.iter().map(|(name, _)| 20 + name.len()).sum::<usize>();
    let mut out = [MAGIC, &(entries.len() as u32).to_le_bytes(), &[0; 4]].concat();
    let mut at = long.next_multiple_of(256);
    for (name, size) in entries {
        out.extend((name.len() as u32).to_le_bytes());
        out.extend(name.as_bytes());
        out.extend((at as u64).to_le_bytes());
        out.extend((*size as u64).to_le_bytes());
        at = (at + size).next_multiple_of(256);
    }
    out
}

/// Makes one model file. `None`: the DLL does not hold what it should.
pub fn make(dll: &[u8], model: &Model) -> Option<Vec<u8>> {
    let records = records(resource(dll, model.resource)?)?;
    let (mut data, mut entries) = (Vec::with_capacity(160 << 20), Vec::new());
    for line in model.recipe.lines() {
        let mut words = line.split(' ');
        let (name, record, how) = (words.next()?, records.get(words.next()?)?, words.next()?);
        let numbers: Vec<Option<usize>> = words.map(|w| w.parse().ok()).collect();
        let from = |at: Option<usize>| record.get(at?..);
        data.resize(data.len().next_multiple_of(256), 0);
        let begin = data.len();
        match (how, numbers.as_slice()) {
            ("r", [at, None]) => data.extend(from(*at)?),
            ("r", [at, Some(size)]) => data.extend(from(*at)?.get(..*size)?),
            ("m", [at, Some(rows), Some(cols), Some(inner)]) => matrix(from(*at)?, *rows, *cols, *inner, &mut data)?,
            ("q", [Some(which)]) => queries(record, *which, &mut data)?,
            ("o", [at]) => projection(from(*at)?, &mut data)?,
            _ => return None,
        }
        entries.push((name, data.len() - begin));
    }
    let mut out = head(&entries);
    out.resize(out.len().next_multiple_of(256), 0);
    out.append(&mut data);
    (sha256(&out) == model.sum).then_some(out)
}

/// The faster form of the large network: DLSSNR-AMD's package has only how its weights differ, entry by entry, by `xor`.
/// What the file does not have is added: `<level>/<entry>` is a copy of that entry, changed.
pub fn faster(large: &[u8], changes: &[u8], sum: &str) -> Option<Vec<u8>> {
    let (count, mut at) = (long(large, 8)?, 16);
    let mut index = Vec::with_capacity(count);
    for _ in 0..count {
        let name = large.get(at + 4..at + 4 + long(large, at)?)?;
        at += 4 + name.len();
        index.push((name, wide(large, at)?, wide(large, at + 8)?));
        at += 16;
    }
    let entries = at;
    let of = |name: &[u8]| index.iter().find(|e| e.0 == name).map(|e| (e.1, e.2));
    let xor = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| a ^ b).collect::<Vec<u8>>();
    let mut out = large.to_vec();
    let mut added: Vec<(&[u8], Vec<u8>)> = Vec::new();
    let mut at = 12;
    if !changes.starts_with(b"NRXDIFF1") {
        return None;
    }
    for _ in 0..long(changes, 8)? {
        let name = changes.get(at + 4..at + 4 + long(changes, at)?)?;
        at += 4 + name.len();
        let change = changes.get(at + 8..at + 8 + wide(changes, at)?)?;
        at += 8 + change.len();
        let known = of(name);
        let base = known.or_else(|| of(&name[name.iter().position(|&b| b == b'/')? + 1..]));
        let (from, _) = base.filter(|&(_, size)| size == change.len())?;
        let made = xor(large.get(from..from + change.len())?, change);
        if known.is_some() {
            out[from..from + change.len()].copy_from_slice(&made);
        } else {
            added.push((name, made));
        }
    }
    let grown = added.iter().map(|(name, _)| 20 + name.len()).sum::<usize>();
    let mut whole = [MAGIC, &((count + added.len()) as u32).to_le_bytes(), &large[12..16]].concat();
    let mut line = |name: &[u8], from: usize, size: usize| {
        whole.extend((name.len() as u32).to_le_bytes());
        whole.extend(name);
        whole.extend((from as u64).to_le_bytes());
        whole.extend((size as u64).to_le_bytes());
    };
    index.iter().for_each(|&(name, from, size)| line(name, from + grown, size));
    let mut end = out.len() + grown;
    for (name, made) in &added {
        line(name, end, made.len());
        end += made.len();
    }
    whole.extend(&out[entries..]);
    added.iter().for_each(|(_, made)| whole.extend(made));
    (sha256(&whole) == sum).then_some(whole)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_matrix_keeps_every_byte_and_finds_its_place() {
        let from: Vec<u8> = (0..64 * 64).map(|i| (i % 251) as u8).collect();
        let mut out = Vec::new();
        matrix(&from, 64, 64, 2, &mut out).unwrap();
        let sorted = |bytes: &[u8]| {
            let mut bytes = bytes.to_vec();
            bytes.sort_unstable();
            bytes
        };
        assert_eq!(sorted(&out), sorted(&from));
        assert_eq!((out[0], out[1], out[2], out[8]), (from[0], from[1], from[16], from[2]));
        assert_eq!(out[32 * 64], from[2048], "the next rows");
        assert!(matrix(&from[1..], 64, 64, 2, &mut out).is_none());
    }

    #[test]
    fn another_file_is_refused_not_read_past_its_end() {
        assert!(make(b"MZ", &SILVER).is_none() && make(b"", &SMALL).is_none());
        assert!(faster(b"", b"", "").is_none());
        assert!(unzipped(b"PK nothing", "a", 9).is_none() && unzipped(b"", "a", 9).is_none());
    }

    #[test]
    fn a_file_comes_out_of_a_zip_by_its_name() {
        let mut zip = b"PK\x03\x04".to_vec();
        zip.extend([0; 22]);
        zip.extend([5, 0, 0, 0]);
        zip.extend(b"x/A.dhello");
        let list = zip.len();
        zip.extend(b"PK\x01\x02");
        zip.extend([0; 16]);
        zip.extend([5, 0, 0, 0, 5, 0, 0, 0, 5, 0]);
        zip.extend([0; 16]);
        zip.extend(b"x/A.d");
        let size = zip.len() - list;
        zip.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
        zip.extend((size as u32).to_le_bytes());
        zip.extend((list as u32).to_le_bytes());
        zip.extend([0, 0]);
        assert_eq!(unzipped(&zip, "a.d", 9), Some(vec![b"hello".to_vec()]));
        assert_eq!(unzipped(&zip, "b.d", 9), Some(vec![]));
        assert_eq!(unzipped(&zip, "a.d", 4), None, "larger than allowed");
    }

    /// `NEURAL_DLL`: the DLL or its ZIP, `NEURAL_PACKAGE`: DLSSNR-AMD's package, unpacked.
    #[test]
    #[ignore = "reads NVIDIA's DLL"]
    fn the_players_dll_gives_the_tested_files() {
        let file = std::fs::read(std::env::var_os("NEURAL_DLL").unwrap()).unwrap();
        let dll = if file.starts_with(b"PK") { unzipped(&file, "nvngx_dlssnr.dll", 1 << 30).unwrap().remove(0) } else { file };
        let package = std::path::PathBuf::from(std::env::var_os("NEURAL_PACKAGE").unwrap());
        for (model, name) in [(SILVER, "CC_SILVER_AARDWOLD_OPTIMIZED"), (SMALL, "CC_SMALL_FP8_OPTIMIZED")] {
            let made = make(&dll, &model).unwrap();
            let sum = std::fs::read_to_string(package.join(name).join(format!("{name}.bin.sha256"))).unwrap();
            let changes = std::fs::read(package.join(name).join(format!("{name}.delta"))).unwrap();
            assert!(faster(&made, &changes, sum.split_whitespace().next().unwrap()).is_some(), "{name}");
        }
    }
}
