//! The standard's examples: mod files and lists a reader must accept, ones
//! it must refuse, and mods it must accept that do not fit the synthetic
//! title, each with the reason it stands for, all made from that title.
//! [`vectors`] writes them to a folder with `vectors.toml` naming each;
//! [`examples`] gives them to tests, with the words this crate's refusal
//! holds, so that each refuse example is known to be refused for its own
//! reason and not for another. The examples are made group by group, in
//! the submodules; this module holds what they share.
//!
//! A refuse example differs from a valid file in one respect, so it stands
//! for one rule. Every byte is made here; the output depends on nothing
//! else, so two runs write the same bytes.

// `vec![0..8]` is a list of one claim, not a mistaken range of numbers.
#![allow(clippy::single_range_in_vec_init)]

use std::io;
use std::path::Path;

mod archive;
mod contents;
mod indexes;
mod manifests;
mod mods;
mod orders;
mod projects;

use super::raw::{self, Raw, central, data, end, hand_built, le32, local, mimetype, set16, set32};
use super::{
    Game, entries, entry, extension_name, manifest, mod_built, mod_made_of, rewritten, streams,
    with_index, zlib,
};
use crate::Claim;
use crate::index::{Decoding, Source};
use crate::manifest::{GAME, Manifest};
use crate::package::Builder;
use crate::zip::MIMETYPE;

/// What an example is: a mod file, a player's list (`order.toml`), or a
/// project's `larp-project.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mod,
    Order,
    Project,
}

/// What a reader must do with an example.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Accept it; a mod must also fit the synthetic title.
    Valid,
    /// Refuse it.
    Refuse,
    /// Accept the mod; the check against the synthetic title finds a piece
    /// that does not fit.
    DoesNotFit,
}

/// One example file.
#[derive(Debug, Clone)]
pub struct Example {
    /// Its path in the examples folder, with `/` between parts.
    pub file: String,
    pub kind: Kind,
    pub verdict: Verdict,
    /// What it shows, as a plain sentence.
    pub why: String,
    /// Words this crate's refusal of it holds; empty unless it is refused.
    pub holds: &'static str,
    /// For a mod that does not fit, the fingerprint of the check's result
    /// (standard, section 10.3), worked out here from its definition.
    pub fingerprint: Option<String>,
    pub bytes: Vec<u8>,
}

/// Every example, sorted by file.
pub fn examples() -> Vec<Example> {
    let game = Game::new();
    let mut set = Set(Vec::new());
    mods::valid_mods(&game, &mut set);
    mods::not_fitting(&game, &mut set);
    archive::archive(&game, &mut set);
    contents::whole_mod(&game, &mut set);
    contents::edits(&game, &mut set);
    manifests::manifests(&game, &mut set);
    indexes::indexes(&game, &mut set);
    orders::orders(&mut set);
    projects::projects(&mut set);
    let mut out = set.0;
    out.sort_by(|a, b| a.file.cmp(&b.file));
    out
}

/// Writes the examples into `dir`, which must be empty or not yet exist:
/// `game/packs.bin` (the synthetic title), `valid/*.larp`, `refuse/*.larp`,
/// `does-not-fit/*.larp`, `order/valid-*.toml`, `order/refuse-*.toml`,
/// `project/valid-*.toml`, `project/refuse-*.toml`, and `vectors.toml`,
/// which gives each file's kind, verdict and reason (and for a mod that
/// does not fit, the fingerprint of the check's result), sorted by file.
pub fn vectors(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    if std::fs::read_dir(dir)?.next().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "{} is not empty; the examples are written into an empty folder",
                dir.display()
            ),
        ));
    }
    std::fs::create_dir_all(dir.join("game"))?;
    std::fs::write(dir.join("game/packs.bin"), streams().concat())?;
    let examples = examples();
    let mut list = String::from(LIST_HEADING);
    for example in &examples {
        let path = dir.join(&example.file);
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(&path, &example.bytes)?;
        list.push_str(&format!(
            "\n[[vector]]\nfile = {}\nkind = \"{}\"\nverdict = \"{}\"\nwhy = {}\n",
            crate::quoted(&example.file),
            match example.kind {
                Kind::Mod => "mod",
                Kind::Order => "order",
                Kind::Project => "project",
            },
            match example.verdict {
                Verdict::Valid => "valid",
                Verdict::Refuse => "refuse",
                Verdict::DoesNotFit => "does-not-fit",
            },
            crate::quoted(&example.why)
        ));
        if let Some(fingerprint) = &example.fingerprint {
            list.push_str(&format!("fingerprint = \"{fingerprint}\"\n"));
        }
    }
    std::fs::write(dir.join("vectors.toml"), list)
}

const LIST_HEADING: &str = "\
# The examples of the LARP mod standard, format 0 (a trial, which may break).
#
# kind = \"mod\": a mod file, checked against a game folder that holds only
# game/packs.bin (as packs.bin). verdict = \"valid\": a reader accepts it, and
# every piece fits. verdict = \"does-not-fit\": a reader accepts it, and the
# check finds a piece that does not fit; `fingerprint` is the fingerprint of
# the check's result (section 10.3 of the standard). verdict = \"refuse\": a
# reader refuses it.
# kind = \"order\": a player's list, read as order.toml in a mods folder.
# verdict = \"valid\": a reader accepts it; \"refuse\": a reader refuses it.
# kind = \"project\": a project's larp-project.toml, read as that file at the
# top of a project folder. verdict = \"valid\": a reader accepts it;
# \"refuse\": a reader refuses it.
#
# `why` says what each file shows. Each refuse example differs from a valid
# file in one respect; a reader may also notice faults that follow from it,
# and any refusal is the right verdict. How a reader words its refusal is its
# own; the verdict is not.
";

/// The examples as they are made.
struct Set(Vec<Example>);

impl Set {
    fn add(
        &mut self,
        file: String,
        kind: Kind,
        verdict: Verdict,
        why: &str,
        holds: &'static str,
        bytes: Vec<u8>,
    ) {
        assert!(
            !self.0.iter().any(|example| example.file == file),
            "{file} is made once"
        );
        assert_eq!(!holds.is_empty(), verdict == Verdict::Refuse, "{file}");
        self.0.push(Example {
            file,
            kind,
            verdict,
            why: why.to_owned(),
            holds,
            fingerprint: None,
            bytes,
        });
    }

    /// A mod a reader accepts though the check finds the pieces
    /// `not_fitting` do not fit.
    fn does_not_fit(&mut self, name: &str, why: &str, not_fitting: &[&str], bytes: Vec<u8>) {
        let file = format!("does-not-fit/{name}.larp");
        let fingerprint = check_result(&bytes, not_fitting);
        self.add(file, Kind::Mod, Verdict::DoesNotFit, why, "", bytes);
        self.0.last_mut().expect("just added").fingerprint = Some(fingerprint);
    }

    fn valid(&mut self, name: &str, why: &str, bytes: Vec<u8>) {
        let file = format!("valid/{name}.larp");
        self.add(file, Kind::Mod, Verdict::Valid, why, "", bytes);
    }

    fn refuse(&mut self, name: &str, why: &str, holds: &'static str, bytes: Vec<u8>) {
        let file = format!("refuse/{name}.larp");
        self.add(file, Kind::Mod, Verdict::Refuse, why, holds, bytes);
    }

    fn valid_order(&mut self, name: &str, why: &str, text: &str) {
        let file = format!("order/valid-{name}.toml");
        let bytes = text.as_bytes().to_vec();
        self.add(file, Kind::Order, Verdict::Valid, why, "", bytes);
    }

    fn refuse_order(&mut self, name: &str, why: &str, holds: &'static str, text: &[u8]) {
        let file = format!("order/refuse-{name}.toml");
        self.add(
            file,
            Kind::Order,
            Verdict::Refuse,
            why,
            holds,
            text.to_vec(),
        );
    }

    fn valid_project(&mut self, name: &str, why: &str, text: &str) {
        let file = format!("project/valid-{name}.toml");
        let bytes = text.as_bytes().to_vec();
        self.add(file, Kind::Project, Verdict::Valid, why, "", bytes);
    }

    fn refuse_project(&mut self, name: &str, why: &str, holds: &'static str, text: &[u8]) {
        let file = format!("project/refuse-{name}.toml");
        self.add(
            file,
            Kind::Project,
            Verdict::Refuse,
            why,
            holds,
            text.to_vec(),
        );
    }
}

/// The smallest manifest, for the mod `id` named `name`.
fn named(id: &str, name: &str) -> Manifest {
    Manifest {
        name: name.into(),
        ..manifest(id)
    }
}

/// A mod named `name`, made as [`mod_made_of`] makes one.
fn made(game: &Game, id: &str, name: &str, pieces: &[(&str, usize, Claim, u8)]) -> Vec<u8> {
    mod_made_of(game, named(id, name), pieces)
}

/// The mod most refusals start from: the piece `tail` claims bytes 16 to 47
/// of chunk 0 and changes them all.
fn tail(game: &Game) -> Vec<u8> {
    made(
        game,
        "example.tail",
        "Example Tail",
        &[("tail", 0, 16..48, 0xaa)],
    )
}

/// The mod the index's refusals start from: `tail` (bytes 0 to 99) and
/// `ears` (200 to 299) in chunk 0, and `body` (0 to 63) in chunk 1.
fn three(game: &Game) -> Vec<u8> {
    made(
        game,
        "example.three-pieces",
        "Three Pieces",
        &[
            ("tail", 0, 0..100, 0xaa),
            ("ears", 0, 200..300, 0xbb),
            ("body", 1, 0..64, 0xcc),
        ],
    )
}

/// The mod the examples of `needs` start from: `tail` (bytes 0 to 99 of
/// the first chunk), which needs the capabilities `needs`, and `ears` (200
/// to 299), which needs nothing. No capability's name starts with `x-`, so
/// every reader lacks those the examples name.
fn needing(game: &Game, needs: &[&str]) -> Vec<u8> {
    mod_built(
        game,
        named("example.piece-needs", "Piece Needs"),
        &[("tail", 0, 0..100, 0xaa), ("ears", 0, 200..300, 0xbb)],
        &[("tail", needs)],
    )
}

/// The mod the examples of a chunk that grows start from: the piece `tail`,
/// which needs `grow`, grows the first chunk from 4096 bytes to 4160: it
/// claims bytes 4000 to 4159, writes 0xAA over bytes 4000 to 4127, and
/// leaves the last 32 new bytes zero; `ears`, which needs nothing, writes
/// 0xBB over bytes 200 to 299 of the same chunk.
fn growing(game: &Game) -> Vec<u8> {
    let (at, original) = game.chunk(0);
    let mut replacement = super::grown(0, 64, 0xaa);
    replacement[200..300].fill(0xbb);
    let mut builder = Builder::new(named("example.grown-chunk", "Grown Chunk"));
    builder.piece_needing("tail", "Tail", &[crate::GROW]);
    builder.piece("ears", "Ears");
    builder
        .chunk(
            at,
            &original,
            &replacement,
            &[("tail", vec![4000..4160]), ("ears", vec![200..300])],
        )
        .expect("the grown chunk is accepted");
    builder.finish().expect("the example is built")
}

/// The mod the examples of an appended chunk start from, made for a
/// `packs.bin` of `after` bytes: `ears`, which needs nothing, writes 0xBB
/// over bytes 200 to 299 of the first chunk; `tail`, which needs `append`,
/// appends 64 bytes from byte `after` on, 0xAA over the first 48 and zeros
/// over the last 16, and claims all 64. The ears' chunk is chunk 1 of the
/// index, the appended chunk chunk 2.
fn appending(game: &Game, after: u64) -> Vec<u8> {
    let (at, original) = game.chunk(0);
    let mut replacement = original.clone();
    replacement[200..300].fill(0xbb);
    let mut builder = Builder::new(named("example.appended-chunk", "Appended Chunk"));
    builder.piece_needing("tail", "Tail", &[crate::APPEND]);
    builder.piece("ears", "Ears");
    builder
        .chunk(at, &original, &replacement, &[("ears", vec![200..300])])
        .expect("the ears' chunk is accepted");
    builder
        .appended(
            "packs.bin",
            after,
            after,
            &super::appended_bytes(64, 0xaa),
            "tail",
        )
        .expect("the appended chunk is accepted");
    builder.finish().expect("the example is built")
}

/// The mod the examples of a decoding an extension names start from: one
/// chunk, at the place of the first chunk of game/packs.bin, decoded as
/// "title:7952987A:x-example" (the manifest's game, and a word that starts
/// with `x-`, which no extension may define, so every reader lacks it); the
/// piece `tail`, which needs that name, writes 0xAA over bytes 0 to 99 of
/// the first chunk's decoded bytes, which stand for what the extension
/// would give. No reader reads or decodes the chunk.
fn extended(game: &Game) -> Vec<u8> {
    let name = extension_name();
    let (at, original) = game.chunk(0);
    let at = crate::package::ChunkAt {
        decoding: Decoding::Extension(name.clone()),
        ..at
    };
    let mut replacement = original.clone();
    replacement[..100].fill(0xaa);
    let mut builder = Builder::new(named("example.extension-decoding", "Extension Decoding"));
    builder.piece_needing("tail", "Tail", &[&name]);
    builder
        .chunk(at, &original, &replacement, &[("tail", vec![0..100])])
        .expect("the extension's chunk is accepted");
    builder.finish().expect("the example is built")
}

/// The mod the examples of a hold start from: `tail` writes 0xAA over
/// bytes 0 to 99 of the first chunk, and holds bytes 0 to 63 of the second,
/// changing none of them; `ears` writes 0xBB over bytes 200 to 299 of the
/// second. The index's chunk 2 holds the ears' edit, then the tail's hold.
fn holding(game: &Game) -> Vec<u8> {
    let (at, original) = game.chunk(0);
    let mut replacement = original.clone();
    replacement[..100].fill(0xaa);
    let mut builder = Builder::new(named("example.edit-and-hold", "Edit And Hold"));
    builder.piece("tail", "Tail");
    builder.piece("ears", "Ears");
    builder
        .chunk(at, &original, &replacement, &[("tail", vec![0..100])])
        .expect("the tail's chunk is accepted");
    let (at, original) = game.chunk(1);
    let mut replacement = original.clone();
    replacement[200..300].fill(0xbb);
    builder
        .chunk(
            at.clone(),
            &original,
            &replacement,
            &[("ears", vec![200..300])],
        )
        .expect("the ears' chunk is accepted");
    builder
        .hold(at, &original, "tail", &[0..64])
        .expect("the tail's hold is accepted");
    builder.finish().expect("the example is built")
}

/// The bytes the entry of the examples' `made` table holds, inflated: made
/// up, and read by no reader, since none has the table's `kind`.
const MADE_BYTES: &[u8] = b"Made-up bytes an extension of the example would read.";

/// The mod the examples of a `made` table start from, made for a
/// `packs.bin` of `after` bytes: `ears`, which needs nothing, writes 0xBB
/// over bytes 200 to 299 of the first chunk; `tail`, which needs `append`
/// and "title:7952987A:x-example", appends 64 bytes from byte `after` on
/// that start as that extension makes them, by a `made` table of that
/// `kind`, naming the entry data/0002-tail.made, with the keys
/// `rows = [1, 2, 3]` and `side = 8`; its edit writes 0xAA over
/// bytes 0 to 15 and 0xBB over bytes 32 to 47. The ears' chunk is chunk 1
/// of the index, the appended chunk chunk 2. No extension may define a
/// word that starts with `x-`, so every reader lacks the kind, leaves `tail`
/// out, and never inflates the entry.
fn making(game: &Game, after: u64) -> Vec<u8> {
    let (at, original) = game.chunk(0);
    let mut replacement = original.clone();
    replacement[200..300].fill(0xbb);
    let kind = extension_name();
    let mut builder = Builder::new(named("example.made-chunk", "Made Chunk"));
    builder.piece_needing("tail", "Tail", &[crate::APPEND, &kind]);
    builder.piece("ears", "Ears");
    builder
        .chunk(at, &original, &replacement, &[("ears", vec![200..300])])
        .expect("the ears' chunk is accepted");
    builder
        .appended_made(
            crate::package::ChunkAt {
                file: "packs.bin".into(),
                file_size: after,
                offset: after,
                source_size: 64,
                decoding: Decoding::Stored,
            },
            &super::MADE_RUNS,
            "tail",
            super::made_table(&kind),
            Some(MADE_BYTES),
        )
        .expect("the made chunk is accepted");
    builder.finish().expect("the example is built")
}

/// The mod the examples of plain chunks (standard, section 7.3) start
/// from: two chunks decoded as "stored", neither appended nor grown, inside
/// the last zlib stream of `packs.bin`, read as they lie: 64 bytes from the
/// stream's start, where `head` flips bytes 8 to 15, and 32 bytes from 80
/// bytes after it, where `tail` flips bytes 0 to 7. One request of 112
/// bytes from the first chunk's offset, not decoded, holds both whole. The
/// head's chunk is chunk 1 of the index, the tail's chunk 2.
fn plain(game: &Game) -> Vec<u8> {
    let (last, _) = game.chunk(3);
    let file = streams().concat();
    let mut builder = Builder::new(named("example.plain-chunks", "Plain Chunks"));
    builder.piece("head", "Head");
    builder.piece("tail", "Tail");
    for (from, size, piece, claim) in [(0u64, 64u32, "head", 8..16), (80, 32, "tail", 0..8)] {
        let at = crate::package::ChunkAt {
            offset: last.offset + from,
            source_size: size,
            decoding: Decoding::Stored,
            ..last.clone()
        };
        let original = file[at.offset as usize..][..size as usize].to_vec();
        let mut replacement = original.clone();
        for byte in &mut replacement[claim.start as usize..claim.end as usize] {
            *byte = !*byte;
        }
        builder
            .chunk(at, &original, &replacement, &[(piece, vec![claim])])
            .expect("the plain chunk is accepted");
    }
    builder.finish().expect("the example is built")
}

/// The length of the synthetic title's `packs.bin`, in bytes.
fn packs_len() -> u64 {
    streams().concat().len() as u64
}

/// The mod's entries as hand-built archive entries: `mimetype`, then the
/// rest stored, as the packer writes them.
fn raws(bytes: Vec<u8>) -> Vec<Raw> {
    let mut out = vec![mimetype()];
    out.extend(
        entries(bytes)
            .iter()
            .map(|(name, data)| Raw::stored(name, data)),
    );
    out
}

/// `bytes` with `change` applied.
fn patched(mut bytes: Vec<u8>, change: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    change(&mut bytes);
    bytes
}

/// `text` with `from` replaced by `to`; `from` must be there.
fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "{from:?} is in {text:?}");
    text.replacen(from, to, 1)
}

/// The mod with the text of its entry `name` changed by `change`.
fn with_text(bytes: Vec<u8>, name: &str, change: impl FnOnce(String) -> String) -> Vec<u8> {
    rewritten(bytes, |entries| {
        let text = String::from_utf8(entry(entries, name).clone()).unwrap();
        *entry(entries, name) = change(text).into_bytes();
    })
}

/// The mod with the text of `mod.toml` changed by `change`.
fn with_manifest(bytes: Vec<u8>, change: impl FnOnce(String) -> String) -> Vec<u8> {
    with_text(bytes, "mod.toml", change)
}

/// The mod with the text of `index.toml` changed by `change`.
fn with_index_text(bytes: Vec<u8>, change: impl FnOnce(String) -> String) -> Vec<u8> {
    with_text(bytes, "index.toml", change)
}

/// The mod with its one edit's bytes replaced by `edit`, its size and hash
/// in the index made to match.
fn with_edit(bytes: Vec<u8>, edit: Vec<u8>) -> Vec<u8> {
    with_index(bytes, |index, entries| {
        let e = &mut index.chunks[0].edits[0];
        e.size = edit.len() as u64;
        e.hash = *blake3::hash(&edit).as_bytes();
        *entry(entries, &e.data) = edit;
    })
}

/// The mod written again with every entry but `mimetype` as Deflate.
fn deflated(bytes: Vec<u8>) -> Vec<u8> {
    let mut out = vec![mimetype()];
    out.extend(
        entries(bytes)
            .iter()
            .map(|(name, data)| Raw::deflated(name, data)),
    );
    hand_built(&[], &out)
}

fn hex(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// The fingerprint of a check's result, from the standard's definition
/// rather than the crate's code: the BLAKE3 of the mod file's BLAKE3, then
/// for each piece that does not fit, in order of the bytes of its name,
/// the name's length as 8 bytes little-endian and the name.
fn check_result(file: &[u8], not_fitting: &[&str]) -> String {
    let mut names = not_fitting.to_vec();
    // Text compares by its UTF-8 bytes.
    names.sort_unstable();
    let mut bytes = blake3::hash(file).as_bytes().to_vec();
    for name in names {
        bytes.extend_from_slice(&(name.len() as u64).to_le_bytes());
        bytes.extend_from_slice(name.as_bytes());
    }
    hex(&bytes)
}

/// The lines a manifest ends with to hold a value nested deep: the table
/// `[x.example-packer]` (depths 1 and 2) with `nest`, `arrays` arrays one
/// in another (depths 3 to `arrays + 2`), the innermost holding 0.
fn nest(arrays: usize) -> String {
    format!(
        "\n[x.example-packer]\nnest = {}0{}\n",
        "[".repeat(arrays),
        "]".repeat(arrays)
    )
}

/// A picture one pixel square, as a real PNG file.
fn png() -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        let crc = raw::crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    // 1 by 1, 8 bits a channel, RGBA.
    chunk(&mut out, b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
    chunk(&mut out, b"IDAT", &zlib(&[0, 0xd0, 0x70, 0x30, 0xff]));
    chunk(&mut out, b"IEND", &[]);
    out
}

/// The manifest with every key format 0 gives, plain keys before tables.
fn every_field_manifest() -> String {
    format!(
        r#"format = 0
id = "example.every-field"
name = "Every Field"
version = "1.2.0"
game = "{GAME}"
made_for = ["1.0.0.0"]
needs = []
description = "A synthetic mod that gives every key of the manifest."
made_with = {{ tool = "example-packer", version = "0.1.0", project = "{project}" }}
overlaps = ["example.tail"]
terms = "Use it as you like, and say where it came from."
license = "CC0-1.0"
contact = "https://example.org/contact"

[[credit]]
name = "A. Maker"
role = "model"
link = "https://example.org/a-maker"

[[credit]]
name = "B. Painter"
role = "colours"

[[built_on]]
name = "Example Tail"
id = "example.tail"
link = "https://example.org/example-tail"

[permissions]
remix = "ask"
reupload = "no"
paid_use = "no"
credit_required = "yes"

[x.example-packer]
note = "Anything a tool keeps for itself; a reader ignores it."
"#,
        project = hex(b"a synthetic project")
    )
}
