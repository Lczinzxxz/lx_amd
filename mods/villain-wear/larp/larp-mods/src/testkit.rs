//! A synthetic title and example mods, for this crate's tests and, through
//! the `testkit` feature, other crates'. Every byte is made up here: the
//! title's one file holds counting patterns, not game data.
//!
//! The helpers panic on anything unexpected, as tests want. [`raw`] builds
//! archives field by field; [`vectors`] writes the standard's examples.

use std::path::{Path, PathBuf};

use crate::Claim;
use crate::index::{Decoding, Index, Made};
use crate::manifest::{GAME, Manifest, ModId, Permissions};
use crate::package::{Builder, ChunkAt};
use crate::preview::{self, State};
use crate::project::{PROJECT_FILE, Project};
use crate::zip::{self, Archive};

pub mod raw;
mod vectors;

pub use vectors::{Example, Kind, Verdict, examples, vectors};

/// The one file of the synthetic title.
const FILE: &str = "packs.bin";
/// The chunks in [`FILE`].
const CHUNKS: usize = 4;
/// The decoded size of each chunk.
const CHUNK_SIZE: usize = 4096;

/// A synthetic title in a temporary folder: one file, `packs.bin`, of four
/// zlib streams back to back, each decoding to 4096 bytes of a counting
/// pattern seeded by its number. The same bytes every time.
pub struct Game {
    pub dir: tempfile::TempDir,
}

impl Game {
    /// Writes the title into a new temporary folder.
    pub fn new() -> Game {
        let dir = tempfile::tempdir().expect("a temporary folder");
        std::fs::write(dir.path().join(FILE), streams().concat()).expect("packs.bin is written");
        Game { dir }
    }

    /// The folder the title lies in.
    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Where chunk `n` (from 0) lies, and its decoded bytes.
    pub fn chunk(&self, n: usize) -> (ChunkAt, Vec<u8>) {
        assert!(
            n < CHUNKS,
            "the synthetic title has {CHUNKS} chunks, not {}",
            n + 1
        );
        let streams = streams();
        let file_size = streams.iter().map(Vec::len).sum::<usize>() as u64;
        let offset = streams[..n].iter().map(Vec::len).sum::<usize>() as u64;
        let at = ChunkAt {
            file: FILE.to_owned(),
            file_size,
            offset,
            source_size: streams[n].len() as u32,
            decoding: Decoding::Zlib,
        };
        (at, decoded(n))
    }
}

impl Default for Game {
    fn default() -> Game {
        Game::new()
    }
}

/// Chunk `n` decoded: bytes counting up from a start that differs by chunk.
fn decoded(n: usize) -> Vec<u8> {
    let seed = (n * 61 + 7) as u8;
    (0..CHUNK_SIZE)
        .map(|i| (i as u8).wrapping_add(seed))
        .collect()
}

/// The four chunks as zlib streams, in file order.
fn streams() -> Vec<Vec<u8>> {
    (0..CHUNKS).map(|n| zlib(&decoded(n))).collect()
}

/// `plain` as one zlib stream at level 6.
pub fn zlib(plain: &[u8]) -> Vec<u8> {
    let mut buf = vec![0u8; zlib_rs::compress_bound(plain.len())];
    let (packed, rc) = zlib_rs::compress_slice(&mut buf, plain, zlib_rs::DeflateConfig::new(6));
    assert_eq!(rc, zlib_rs::ReturnCode::Ok, "the chunk compresses");
    packed.to_vec()
}

/// The smallest manifest the standard accepts, for the mod `id`.
pub fn manifest(id: &str) -> Manifest {
    Manifest {
        id: ModId::parse(id).expect("a valid mod id"),
        name: format!("Test mod {id}"),
        version: [1, 0, 0],
        game: GAME.to_owned(),
        made_for: Vec::new(),
        needs: Vec::new(),
        description: String::new(),
        made_with: None,
        overlaps: Vec::new(),
        credits: Vec::new(),
        built_on: Vec::new(),
        permissions: Permissions::default(),
        terms: String::new(),
        license: String::new(),
        contact: String::new(),
    }
}

/// A mod file `id` of `game`: for each tuple (piece name, chunk number,
/// claim, byte), the piece claims that range of the chunk and writes the
/// byte over all of it. Each piece's label is its name.
pub fn mod_changing(game: &Game, id: &str, pieces: &[(&str, usize, Claim, u8)]) -> Vec<u8> {
    mod_made_of(game, manifest(id), pieces)
}

/// As [`mod_changing`], with the manifest given.
pub fn mod_made_of(
    game: &Game,
    manifest: Manifest,
    pieces: &[(&str, usize, Claim, u8)],
) -> Vec<u8> {
    mod_built(game, manifest, pieces, &[])
}

/// As [`mod_changing`], with each piece named in `needs` needing the
/// capabilities given with it (in any order); the manifest's `needs` is
/// every name they need.
pub fn mod_needing(
    game: &Game,
    id: &str,
    pieces: &[(&str, usize, Claim, u8)],
    needs: &[(&str, &[&str])],
) -> Vec<u8> {
    mod_built(game, manifest(id), pieces, needs)
}

/// The mod of [`mod_made_of`], whose pieces need what `needs` says.
fn mod_built(
    game: &Game,
    manifest: Manifest,
    pieces: &[(&str, usize, Claim, u8)],
    needs: &[(&str, &[&str])],
) -> Vec<u8> {
    let mut builder = Builder::new(manifest);
    let mut names: Vec<&str> = Vec::new();
    let mut chunks: Vec<usize> = Vec::new();
    for &(name, chunk, _, _) in pieces {
        if !names.contains(&name) {
            let needed = needs.iter().find(|(piece, _)| *piece == name);
            builder.piece_needing(name, name, needed.map_or(&[], |(_, names)| names));
            names.push(name);
        }
        if !chunks.contains(&chunk) {
            chunks.push(chunk);
        }
    }
    for n in chunks {
        let (at, original) = game.chunk(n);
        let mut replacement = original.clone();
        let mut owners: Vec<(&str, Vec<Claim>)> = Vec::new();
        for (name, _, claim, byte) in pieces.iter().filter(|piece| piece.1 == n) {
            replacement[claim.start as usize..claim.end as usize].fill(*byte);
            match owners.iter_mut().find(|owner| owner.0 == *name) {
                Some(owner) => owner.1.push(claim.clone()),
                None => owners.push((name, vec![claim.clone()])),
            }
        }
        builder
            .chunk(at, &original, &replacement, &owners)
            .expect("the test mod's chunk is accepted");
    }
    builder.finish().expect("the test mod is built")
}

/// Chunk `n` of the synthetic title grown by `by` bytes, as
/// [`mod_growing`] changes it: `byte` over bytes 4000 to 4095 and over the
/// first half of the new bytes, the rest of them zero.
pub fn grown(n: usize, by: u32, byte: u8) -> Vec<u8> {
    let mut bytes = decoded(n);
    bytes[4000..].fill(byte);
    let half = by as usize / 2;
    bytes.extend(std::iter::repeat_n(byte, half));
    bytes.extend(std::iter::repeat_n(0, by as usize - half));
    bytes
}

/// A mod `id` whose piece `tail`, which needs `grow`, grows chunk `n` of
/// `game` by `by` bytes: it claims bytes 4000 to the grown end and changes
/// them as [`grown`] says. With `ears`, the piece `ears`, which needs
/// nothing, also writes `byte` over bytes 0 to 99 of the chunk.
// `vec![0..100]` is a list of one claim, not a mistaken range of numbers.
#[allow(clippy::single_range_in_vec_init)]
pub fn mod_growing(game: &Game, id: &str, n: usize, by: u32, byte: u8, ears: bool) -> Vec<u8> {
    let (at, original) = game.chunk(n);
    let mut replacement = grown(n, by, byte);
    let mut builder = Builder::new(manifest(id));
    builder.piece_needing("tail", "tail", &[crate::GROW]);
    let mut owners = vec![("tail", vec![4000..CHUNK_SIZE as u32 + by])];
    if ears {
        builder.piece("ears", "ears");
        replacement[..100].fill(byte);
        owners.push(("ears", vec![0..100]));
    }
    builder
        .chunk(at, &original, &replacement, &owners)
        .expect("the grown chunk is accepted");
    builder.finish().expect("the test mod is built")
}

/// The `n` bytes [`mod_appending`] is given to append in the examples:
/// `byte` over the first three quarters, zeros after.
pub fn appended_bytes(n: usize, byte: u8) -> Vec<u8> {
    let mut bytes = vec![byte; n * 3 / 4];
    bytes.resize(n, 0);
    bytes
}

/// A mod `id` whose piece `tail`, which needs `append`, appends `bytes` to
/// `packs.bin` from byte `offset`, made for a `packs.bin` of `after` bytes.
/// With `ears`, the piece `ears`, which needs nothing, also writes 0xBB over
/// bytes 200 to 299 of chunk 0 of `game`; its chunk comes first.
// `vec![200..300]` is a list of one claim, not a mistaken range of numbers.
#[allow(clippy::single_range_in_vec_init)]
pub fn mod_appending(
    game: &Game,
    id: &str,
    after: u64,
    offset: u64,
    bytes: &[u8],
    ears: bool,
) -> Vec<u8> {
    let mut builder = Builder::new(manifest(id));
    builder.piece_needing("tail", "tail", &[crate::APPEND]);
    if ears {
        builder.piece("ears", "ears");
        let (at, original) = game.chunk(0);
        let mut replacement = original.clone();
        replacement[200..300].fill(0xbb);
        builder
            .chunk(at, &original, &replacement, &[("ears", vec![200..300])])
            .expect("the ears' chunk is accepted");
    }
    builder
        .appended(FILE, after, offset, bytes, "tail")
        .expect("the appended chunk is accepted");
    builder.finish().expect("the test mod is built")
}

/// The name the tests and examples give a decoding an extension names
/// (standard, section 9.2): `title:`, the manifest's game, `:` and the word
/// `x-example`. No extension's text may define a word that starts with
/// `x-`, so every reader lacks it.
pub fn extension_name() -> String {
    format!("title:{GAME}:x-example")
}

/// A mod `id` whose piece `tail`, which needs the extension's name `name`,
/// changes a chunk decoded as `name`, at chunk `n`'s place in `packs.bin`:
/// it claims bytes 0 to 99 and writes 0xAA over them. The chunk's
/// `original` is the BLAKE3 of chunk `n`'s decoded bytes, which stand here
/// for what the extension would give; no reader decodes them, as every
/// reader lacks the name the examples give. With `ears`, the piece `ears`,
/// which needs nothing, also writes 0xBB over bytes 200 to 299 of chunk 0
/// of `game`; its chunk comes first.
// `vec![0..100]` is a list of one claim, not a mistaken range of numbers.
#[allow(clippy::single_range_in_vec_init)]
pub fn mod_extended(game: &Game, id: &str, name: &str, n: usize, ears: bool) -> Vec<u8> {
    let mut builder = Builder::new(manifest(id));
    builder.piece_needing("tail", "tail", &[name]);
    if ears {
        builder.piece("ears", "ears");
        let (at, original) = game.chunk(0);
        let mut replacement = original.clone();
        replacement[200..300].fill(0xbb);
        builder
            .chunk(at, &original, &replacement, &[("ears", vec![200..300])])
            .expect("the ears' chunk is accepted");
    }
    let (at, original) = game.chunk(n);
    let at = ChunkAt {
        decoding: Decoding::Extension(name.to_owned()),
        ..at
    };
    let mut replacement = original.clone();
    replacement[..100].fill(0xaa);
    builder
        .chunk(at, &original, &replacement, &[("tail", vec![0..100])])
        .expect("the extension's chunk is accepted");
    builder.finish().expect("the test mod is built")
}

/// The `made` table the tests and examples give an appended chunk (standard,
/// section 7.3): the kind `kind` and two keys of the extension's own,
/// `rows = [1, 2, 3]` and `side = 8`; no entry, which a builder names.
pub fn made_table(kind: &str) -> Made {
    let mut keys = toml::Table::new();
    keys.insert("side".into(), toml::Value::Integer(8));
    keys.insert(
        "rows".into(),
        toml::Value::Array(vec![1.into(), 2.into(), 3.into()]),
    );
    Made {
        kind: kind.to_owned(),
        keys,
        data: None,
    }
}

/// A mod `id` whose piece `tail`, which needs `append` and `kind`, appends a
/// chunk of 64 bytes to `packs.bin` at byte `after`, made for a `packs.bin`
/// of `after` bytes, that starts as the extension `kind` makes it, from
/// `data` when given ([`made_table`]). Its edit writes 0xAA over bytes 0 to
/// 15 and 0xBB over bytes 32 to 47, whatever the chunk starts as. With
/// `ears`, the piece `ears`, which needs nothing, also writes 0xBB over
/// bytes 200 to 299 of chunk 0 of `game`; its chunk comes first.
// `vec![200..300]` is a list of one claim, not a mistaken range of numbers.
#[allow(clippy::single_range_in_vec_init)]
pub fn mod_made(
    game: &Game,
    id: &str,
    after: u64,
    kind: &str,
    data: Option<&[u8]>,
    ears: bool,
) -> Vec<u8> {
    let mut builder = Builder::new(manifest(id));
    builder.piece_needing("tail", "tail", &[crate::APPEND, kind]);
    if ears {
        builder.piece("ears", "ears");
        let (at, original) = game.chunk(0);
        let mut replacement = original.clone();
        replacement[200..300].fill(0xbb);
        builder
            .chunk(at, &original, &replacement, &[("ears", vec![200..300])])
            .expect("the ears' chunk is accepted");
    }
    builder
        .appended_made(
            ChunkAt {
                file: FILE.to_owned(),
                file_size: after,
                offset: after,
                source_size: 64,
                decoding: Decoding::Stored,
            },
            &MADE_RUNS,
            "tail",
            made_table(kind),
            data,
        )
        .expect("the made chunk is accepted");
    builder.finish().expect("the test mod is built")
}

/// The runs of the edit of [`mod_made`]'s chunk: 0xAA over bytes 0 to 15,
/// 0xBB over bytes 32 to 47.
pub const MADE_RUNS: [(u32, &[u8]); 2] = [(0, &[0xaa; 16]), (32, &[0xbb; 16])];

/// Makes the folder `name` in the mods folder `mods_dir`, a project whose
/// builds carry the id `id`, named "Test project `name`", built by
/// `modkit`, and gives its path.
pub fn project_in(mods_dir: &Path, name: &str, id: &str) -> PathBuf {
    let dir = mods_dir.join(name);
    std::fs::create_dir(&dir).expect("the project's folder is made");
    let project = Project {
        id: ModId::parse(id).expect("a valid mod id"),
        name: format!("Test project {name}"),
        author: None,
        builder: "modkit".to_owned(),
    };
    std::fs::write(dir.join(PROJECT_FILE), project.to_toml()).expect("the project file is written");
    dir
}

/// Puts a build of the project `name` into the cache `cache`, as a tool
/// that builds previews leaves it: `bytes` as the build that worked, and
/// `state` as the project's state file, whatever project it names.
pub fn built_preview(cache: &Path, name: &str, bytes: &[u8], state: &State) {
    let dir = preview::folder(cache, name);
    std::fs::create_dir_all(&dir).expect("the project's folder of the cache is made");
    std::fs::write(preview::built_file(cache, name), bytes).expect("the build is written");
    state.write_in(&dir).expect("the state is written");
}

/// A mod's entries after `mimetype`, changed by `change` and written
/// again by the packer's archive writer.
pub fn rewritten(bytes: Vec<u8>, change: impl FnOnce(&mut Vec<(String, Vec<u8>)>)) -> Vec<u8> {
    let mut entries = entries(bytes);
    change(&mut entries);
    let entries: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_slice()))
        .collect();
    zip::write(&entries)
}

/// A mod's entries after `mimetype`, in file order, by name.
pub fn entries(bytes: Vec<u8>) -> Vec<(String, Vec<u8>)> {
    let archive = Archive::read(bytes).expect("the mod's archive is read");
    archive
        .names()
        .skip(1)
        .map(|name| (name.to_owned(), archive.get(name).unwrap()))
        .collect()
}

/// The entry named `name` among `entries`.
pub fn entry<'a>(entries: &'a mut [(String, Vec<u8>)], name: &str) -> &'a mut Vec<u8> {
    &mut entries
        .iter_mut()
        .find(|e| e.0 == name)
        .unwrap_or_else(|| panic!("the mod holds {name}"))
        .1
}

/// A mod whose index is changed by `change`, which is also handed the
/// entries, and written again.
pub fn with_index(
    bytes: Vec<u8>,
    change: impl FnOnce(&mut Index, &mut Vec<(String, Vec<u8>)>),
) -> Vec<u8> {
    rewritten(bytes, |entries| {
        let text = String::from_utf8(entry(entries, "index.toml").clone()).unwrap();
        let mut index = Index::parse(&text).unwrap();
        change(&mut index, entries);
        *entry(entries, "index.toml") = index.to_toml().into_bytes();
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_is_the_same_every_time_and_its_chunks_decode() {
        let (one, two) = (Game::new(), Game::new());
        let file = std::fs::read(one.path().join(FILE)).unwrap();
        assert_eq!(file, std::fs::read(two.path().join(FILE)).unwrap());
        let mut hashes = Vec::new();
        for n in 0..CHUNKS {
            let (at, bytes) = one.chunk(n);
            assert_eq!((at.file.as_str(), at.file_size), (FILE, file.len() as u64));
            assert_eq!(at.decoding, Decoding::Zlib);
            let stream = &file[at.offset as usize..][..at.source_size as usize];
            let mut out = vec![0u8; CHUNK_SIZE + 1];
            let (plain, rc) =
                zlib_rs::decompress_slice(&mut out, stream, zlib_rs::InflateConfig::default());
            assert_eq!(rc, zlib_rs::ReturnCode::Ok);
            assert_eq!(plain, &bytes[..]);
            hashes.push(blake3::hash(&bytes));
        }
        let (last, _) = one.chunk(CHUNKS - 1);
        assert_eq!(last.offset + u64::from(last.source_size), file.len() as u64);
        hashes.sort_unstable_by_key(|hash| *hash.as_bytes());
        hashes.dedup();
        assert_eq!(hashes.len(), CHUNKS, "every chunk is different");
    }
}
