//! Whether a mod was made for the game files it meets.
//!
//! For every chunk a mod changes, its index gives the BLAKE3 of the chunk's
//! decoded bytes as its maker had them. Before a mod is applied, each such
//! chunk is read from the player's own files, decoded exactly as the
//! translation layer decodes it for the title, and hashed. A piece fits
//! when every chunk it has an edit in matches; the others were made for
//! other files. Game files are reached through [`GameFiles`], so the same
//! check runs before launch and inside the layer.
//!
//! A chunk whose decoding an extension names (standard, section 9.2) is
//! found and placed here as any chunk is, then checked by the
//! [`Extension`] the loader plugs in; its text may put that check later
//! than the start, and until then the chunk counts as fitting.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::OnceLock;

use larp_formats::bcpack::{self, Tables};

use crate::index::{Chunk, Decoding, MAX_BCPACK_CHUNK, Source};
use crate::package::Mod;
use crate::{Capabilities, Refusal};

/// The largest chunk, decoded, and the largest zlib stream inflated in
/// front of a BCPack stream, in bytes.
const MAX_CHUNK: usize = 256 << 20;

/// The game's files, by key: the lower-cased, forward-slashed path the
/// index gives as a chunk's `file`.
pub trait GameFiles {
    /// The size of the file `key`, in bytes, or `None` if there is no such
    /// file.
    fn size(&self, key: &str) -> Option<u64>;
    /// Exactly `len` bytes of the file `key` from byte `offset`; anything
    /// less is an error.
    fn read(&self, key: &str, offset: u64, len: u32) -> std::io::Result<Vec<u8>>;
}

/// The game's files in a folder, only ever opened for reading. A key is
/// found as given or, failing that, part by part with ASCII case ignored,
/// as Windows would find it. A key never reaches outside the folder: one
/// that is absolute, or holds a `..`, `.` or empty part, a `\` or a `:`,
/// names no file. A symbolic link inside the folder is followed wherever it
/// leads, as the game itself would follow it: the folder is the player's
/// own, and only the key a mod gives is kept from leaving it.
pub struct Folder(pub PathBuf);

impl Folder {
    /// The file `key` in the folder, if there is one. A part that matches
    /// two entries of its folder with case ignored names no file.
    fn find(&self, key: &str) -> Option<PathBuf> {
        let parts: Vec<&str> = key.split('/').collect();
        if key.contains(['\\', ':'])
            || parts
                .iter()
                .any(|part| part.is_empty() || *part == "." || *part == "..")
        {
            return None;
        }
        let given = self.0.join(key);
        if given.is_file() {
            return Some(given);
        }
        let mut path = self.0.clone();
        for part in parts {
            let mut found = None;
            for entry in std::fs::read_dir(&path).ok()? {
                let name = entry.ok()?.file_name();
                if name
                    .as_encoded_bytes()
                    .eq_ignore_ascii_case(part.as_bytes())
                {
                    if found.is_some() {
                        return None;
                    }
                    found = Some(name);
                }
            }
            path.push(found?);
        }
        path.is_file().then_some(path)
    }
}

impl GameFiles for Folder {
    fn size(&self, key: &str) -> Option<u64> {
        let metadata = std::fs::metadata(self.find(key)?).ok()?;
        metadata.is_file().then_some(metadata.len())
    }

    fn read(&self, key: &str, offset: u64, len: u32) -> io::Result<Vec<u8>> {
        let path = self.find(key).ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, format!("there is no file {key}"))
        })?;
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        // Checked before anything is allocated: the file must hold every byte.
        match offset.checked_add(u64::from(len)) {
            Some(end) if end <= size => {}
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("the file is {size} bytes, so it ends before them"),
                ));
            }
        }
        file.seek(SeekFrom::Start(offset))?;
        let mut bytes = vec![0; len as usize];
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}

/// What an extension finds of a chunk whose decoding it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChunkFit {
    /// The chunk is in the game files as the mod was made from it.
    Fits,
    /// The extension's text puts the check later than now: the chunk
    /// counts as fitting until then, and the pieces with an edit in it are
    /// in [`Fit::later`]. A loader that finds it does not fit then switches
    /// them off as the standard's section 10.4 says.
    Later,
    /// The chunk was made for other files; the sentence says why, naming
    /// the file in quotation marks.
    OtherFiles(String),
}

/// What a loader plugs into the check for the decodings an extension
/// names (standard, section 9.2): the extension's own rules for a mod, and
/// its check of the chunks it decodes. A loader that has an extension also
/// has its names among its [`Capabilities`]; a loader that lacks a name
/// leaves out every piece that needs it, and the extension is never asked
/// about a chunk only such pieces change. A loader with no extension passes
/// [`NoExtension`].
pub trait Extension {
    /// Whether the mod `m`, already read and checked as the standard says,
    /// keeps the rules the extension's text adds; if not, a sentence saying
    /// why. A mod it refuses is treated exactly as a file that does not
    /// open: it drops out before the newest file of an id is chosen (so an
    /// older file of that id it accepts is used), is reported as refused
    /// with the sentence, and stays refused when the player's list switches
    /// it off.
    ///
    /// The core asks about every mod, as it cannot tell which extension a
    /// name belongs to beyond the grammar. So `accept` looks only at what
    /// its own names govern, and accepts a mod that uses none of them: a
    /// loader that lacks every name of an extension applies none of its
    /// refusals.
    fn accept(&self, m: &Mod) -> Result<(), Refusal>;

    /// Whether `chunk`, whose decoding names this extension, is in `game` as
    /// the mod was made from it, as the extension's text says: what its
    /// decoded bytes are (`decoded_size`, `original`), and how and when they
    /// are tested. Asked only once the core has found the chunk's file and
    /// the chunk lies wholly inside it (`file`, `offset` and `source_size`
    /// keep their meaning; `file_size` is a hint). Never asked about a chunk
    /// of the decodings the standard itself defines.
    fn chunk_fits(&self, chunk: &Chunk, game: &dyn GameFiles) -> ChunkFit;
}

/// The extension of a loader that has none: it accepts every mod. A
/// loader that names no extension's name among its capabilities never
/// sends it a chunk; one that does, and plugs in nothing, finds the chunk
/// made for other files, with a sentence saying so.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoExtension;

impl Extension for NoExtension {
    fn accept(&self, _: &Mod) -> Result<(), Refusal> {
        Ok(())
    }

    fn chunk_fits(&self, chunk: &Chunk, _: &dyn GameFiles) -> ChunkFit {
        ChunkFit::OtherFiles(format!(
            "The chunk of {} at byte {} is decoded as {}, but this loader has no extension that \
             reads that name, so it cannot check the chunk.",
            crate::report::in_quotes(&chunk.file),
            chunk.offset,
            crate::report::in_quotes(&chunk.decoding.to_string())
        ))
    }
}

/// The bytes a chunk's `source` decodes to, `decoded_size` long, exactly
/// as the translation layer hands them to the title (and as the hash a
/// mod records was taken): stored, the bytes themselves, which must be
/// `decoded_size` long; zlib, inflated, a stream that ends short zero-filled
/// to `decoded_size`; BCPack, after zlib when that is named, unpacked into
/// `decoded_size` bytes. A BCPack chunk decodes to at most 128 MiB, as
/// unpacking takes up to twice that in working memory. A zlib stream in
/// front of BCPack may inflate to at most twice `decoded_size` and 64 KiB
/// more, and never past 256 MiB. A decoding an extension names is never
/// decoded here, but by the extension ([`Extension`]): it is refused, and
/// [`check`] never hands one here.
pub fn decode(decoding: Decoding, source: &[u8], decoded_size: u32) -> Result<Vec<u8>, Refusal> {
    let size = decoded_size as usize;
    if size > MAX_CHUNK {
        return Err(Refusal::new(format!(
            "The chunk is said to decode to {size} bytes; a chunk decodes to at most {MAX_CHUNK}."
        )));
    }
    if matches!(decoding, Decoding::Bcpack(_) | Decoding::ZlibBcpack(_))
        && decoded_size > MAX_BCPACK_CHUNK
    {
        return Err(Refusal::new(format!(
            "The chunk is said to decode to {size} bytes; a BCPack chunk decodes to at most \
             {MAX_BCPACK_CHUNK}."
        )));
    }
    match decoding {
        Decoding::Extension(name) => Err(not_ours(&name)),
        Decoding::Stored if source.len() != size => Err(Refusal::new(format!(
            "The chunk is stored as {} bytes, but it is said to be {size}.",
            source.len()
        ))),
        Decoding::Stored => Ok(source.to_vec()),
        Decoding::Zlib => {
            let mut out = vec![0; size];
            inflate(source, &mut out)?;
            Ok(out)
        }
        Decoding::Bcpack(bc) => unpack(bc, source, size),
        Decoding::ZlibBcpack(bc) => {
            // The console's order: zlib first, then BCPack.
            let limit = size
                .saturating_mul(2)
                .saturating_add(1 << 16)
                .min(MAX_CHUNK);
            let mut packed = vec![0; limit];
            let written = inflate(source, &mut packed)?;
            packed.truncate(written);
            unpack(bc, &packed, size)
        }
    }
}

/// The refusal [`decode`] gives a decoding an extension names.
fn not_ours(name: &str) -> Refusal {
    Refusal::new(format!(
        "The chunk is decoded as {name:?}, a decoding an extension names; only that extension \
         decodes it (standard, section 9.2)."
    ))
}

/// Inflates one zlib stream into `out`, as the translation layer does: the
/// stream must end, and may end short of `out` (the rest stays as it was)
/// but never past it. Bytes after the stream's end are not read. Returns
/// how many bytes it wrote.
fn inflate(source: &[u8], out: &mut [u8]) -> Result<usize, Refusal> {
    let mut state = zlib_rs::Inflate::new(true, 15);
    // `Inflate::decompress` cannot tell a valid empty stream from a full
    // buffer when there is no room at all, so an empty `out` is given one
    // byte of scratch and the count checked after.
    let out_len = out.len();
    let mut scratch = [0u8; 1];
    let dest = if out_len == 0 { &mut scratch[..] } else { out };
    let (mut in_pos, mut out_pos) = (0usize, 0usize);
    let status = loop {
        match state.decompress(
            &source[in_pos..],
            &mut dest[out_pos..],
            zlib_rs::InflateFlush::NoFlush,
        ) {
            Ok(zlib_rs::Status::Ok) => {
                let next_in = state.total_in() as usize;
                let next_out = state.total_out() as usize;
                if next_in == in_pos && next_out == out_pos {
                    break Ok(zlib_rs::Status::BufError);
                }
                (in_pos, out_pos) = (next_in, next_out);
            }
            other => break other,
        }
    };
    let written = state.total_out() as usize;
    match status {
        Ok(zlib_rs::Status::StreamEnd) if written <= out_len => Ok(written),
        Err(_) => Err(Refusal::new("The chunk is not a valid zlib stream.")),
        _ if written >= out_len => Err(Refusal::new(format!(
            "The chunk's zlib stream does not end within {out_len} bytes."
        ))),
        _ => Err(Refusal::new(
            "The chunk's zlib stream stops before its end, so it is cut short.",
        )),
    }
}

/// Unpacks a BCPack stream of BC `bc` blocks into `size` bytes.
fn unpack(bc: u8, source: &[u8], size: usize) -> Result<Vec<u8>, Refusal> {
    let tables = bcpack_tables()?;
    let mut out = vec![0; size];
    bcpack::decode(bc, source, &mut out, tables).map_err(|e| {
        Refusal::new(format!(
            "The chunk is not a BCPack stream of {size} bytes of BC{bc} blocks ({}).",
            e.0
        ))
    })?;
    Ok(out)
}

/// The BCPack format's constant tables, parsed once.
fn bcpack_tables() -> Result<&'static Tables, Refusal> {
    static TABLES: OnceLock<Result<Tables, bcpack::Error>> = OnceLock::new();
    TABLES.get_or_init(Tables::builtin).as_ref().map_err(|e| {
        Refusal::new(format!(
            "The BCPack tables built into this program cannot be read ({}), so no BCPack chunk \
             can be checked.",
            e.0
        ))
    })
}

/// Whether one piece of a mod fits the game files it meets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PieceFit {
    Fits,
    /// The piece was made for other files; the sentence says why.
    OtherFiles(String),
    /// The piece needs a capability the loader lacks, named here (the first
    /// of the piece's `needs` it lacks). It neither fits nor does not fit:
    /// it is left out, holds nothing off and is not in the fingerprint.
    Lacks(String),
}

/// How each piece of a mod fits the game files it meets, by piece name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fit {
    /// The BLAKE3 of the whole mod file, as [`Mod::file_hash`] gives it.
    pub file_hash: [u8; 32],
    pub pieces: BTreeMap<String, PieceFit>,
    /// The pieces that fit with a chunk the extension checks later
    /// ([`ChunkFit::Later`]): they count as fitting until then. Not in the
    /// fingerprint.
    pub later: BTreeSet<String>,
}

impl Fit {
    /// Whether no piece was made for other files: every piece fits, apart
    /// from those the loader lacks a capability for, which count neither way.
    pub fn all_fit(&self) -> bool {
        !self
            .pieces
            .values()
            .any(|fit| matches!(fit, PieceFit::OtherFiles(_)))
    }

    /// 64 lowercase hex digits that stand for this mod file and the pieces
    /// of it made for other files: the BLAKE3 of the file's hash, then each
    /// such piece's name, in order, after its length as 8 bytes
    /// little-endian. The same while neither changes. A piece the loader
    /// lacks a capability for is not in it.
    pub fn fingerprint(&self) -> String {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&self.file_hash);
        for (name, fit) in &self.pieces {
            if let PieceFit::OtherFiles(_) = fit {
                hasher.update(&(name.len() as u64).to_le_bytes());
                hasher.update(name.as_bytes());
            }
        }
        hasher.finalize().to_hex().to_string()
    }
}

/// How each piece of `m` fits `game`. A chunk fits when its file is there
/// and holds the chunk's bytes, they can be read, they decode, and the
/// decoded bytes hash to the chunk's `original`. The `file_size` the index
/// gives is a hint, never a test: a file of another size fits while it
/// holds the chunk as it was. An appended chunk ([`Source::Appended`]) fits
/// only when its file is exactly `after` bytes long, and is not read at all.
/// A piece fits when every
/// chunk it has an edit in fits. Each chunk is read once, and never more
/// than its `source_size`. A piece that does not fit is given the reason of
/// the first chunk, in the index's order, that does not.
///
/// A piece that needs a capability `capabilities` lacks is left out as
/// [`PieceFit::Lacks`], whatever its chunks hold; a chunk only such pieces
/// change is not read.
///
/// A chunk whose decoding an extension names is tested here as any chunk
/// is for its file and its place (it lies wholly inside the file; its
/// `file_size` stays a hint), and only then handed to `extension`; nothing
/// of it is read here. [`ChunkFit::OtherFiles`] is a chunk that does not
/// fit, and [`ChunkFit::Later`] one that counts as fitting, whose pieces
/// that fit are also in [`Fit::later`]. Every piece
/// with an edit in such a chunk needs the extension's name, so a loader
/// that lacks it never asks `extension`.
pub fn check(
    m: &Mod,
    game: &dyn GameFiles,
    capabilities: &Capabilities,
    extension: &dyn Extension,
) -> Fit {
    let mut pieces: BTreeMap<String, PieceFit> = m
        .index
        .pieces
        .iter()
        .map(|piece| {
            let fit = match capabilities.first_lacked(&piece.needs) {
                Some(name) => PieceFit::Lacks(name.to_owned()),
                None => PieceFit::Fits,
            };
            (piece.name.clone(), fit)
        })
        .collect();
    let mut later = BTreeSet::new();
    for chunk in &m.index.chunks {
        let lacking = |piece: &str| matches!(pieces.get(piece), Some(PieceFit::Lacks(_)));
        if chunk.edits.iter().all(|edit| lacking(&edit.piece)) {
            continue;
        }
        let reason = match chunk.decoding.extension() {
            None => match chunk_fits(chunk, game) {
                Ok(()) => continue,
                Err(reason) => reason,
            },
            // Steps 1 and 2 are the core's for every chunk: only a chunk
            // that lies inside its file is handed to the extension.
            Some(_) => match size_here(chunk, game)
                .and_then(|size| inside(chunk, size))
                .map(|()| extension.chunk_fits(chunk, game))
            {
                Err(reason) => reason,
                Ok(ChunkFit::Fits) => continue,
                Ok(ChunkFit::Later) => {
                    later.extend(chunk.edits.iter().map(|edit| edit.piece.clone()));
                    continue;
                }
                Ok(ChunkFit::OtherFiles(reason)) => reason,
            },
        };
        for edit in &chunk.edits {
            let fit = pieces.entry(edit.piece.clone()).or_insert(PieceFit::Fits);
            if *fit == PieceFit::Fits {
                *fit = PieceFit::OtherFiles(reason.clone());
            }
        }
    }
    // A piece awaited that does not fit, or lacks, is not awaited.
    later.retain(|piece| pieces.get(piece) == Some(&PieceFit::Fits));
    Fit {
        file_hash: m.file_hash,
        pieces,
        later,
    }
}

/// Step 1 of the check (standard, section 10.1): the size of the chunk's
/// file in `game`; if there is no such file, a sentence that names it, in
/// quotation marks.
fn size_here(chunk: &Chunk, game: &dyn GameFiles) -> Result<u64, String> {
    game.size(&chunk.file).ok_or_else(|| {
        format!(
            "{} is not among the game's files here, but the mod was made with it.",
            crate::report::in_quotes(&chunk.file)
        )
    })
}

/// Step 2 of the check for a chunk that is not appended: it lies wholly
/// inside its file, `size` bytes long; if not, a sentence that names the
/// file, in quotation marks.
fn inside(chunk: &Chunk, size: u64) -> Result<(), String> {
    let (at, source_size) = (chunk.offset, chunk.source_size);
    if at.saturating_add(u64::from(source_size)) > size {
        return Err(format!(
            "{} is {size} bytes here, so it ends before the chunk the mod changes, \
             {source_size} bytes from byte {at}.",
            crate::report::in_quotes(&chunk.file)
        ));
    }
    Ok(())
}

/// Whether one chunk of the decodings the standard defines is in `game` as
/// the mod was made from it; if not, a sentence that names the file, in
/// quotation marks, and says why.
fn chunk_fits(chunk: &Chunk, game: &dyn GameFiles) -> Result<(), String> {
    let (key, at, source_size) = (&chunk.file, chunk.offset, chunk.source_size);
    // The key is the mod's text: quoted, so it cannot read as the report's.
    let file = crate::report::in_quotes(key);
    let size = size_here(chunk, game)?;
    // An appended chunk's test is the file's length alone: nothing of the
    // file is read for it.
    let original = match chunk.source {
        Source::Appended { after } if size == after => return Ok(()),
        Source::Appended { after } => {
            return Err(format!(
                "{file} is {size} bytes long here, but the mod adds bytes past its end and was \
                 made for a file of {after} bytes: the file's length differs from the one the \
                 mod was made for."
            ));
        }
        Source::Game { original } => original,
    };
    inside(chunk, size)?;
    let source = game.read(key, at, source_size).map_err(|e| {
        format!(
            "{file} cannot be read here, {source_size} bytes from byte {at}: {}.",
            e.to_string().trim_end_matches('.')
        )
    })?;
    if source.len() != source_size as usize {
        return Err(format!(
            "{file} gave {} bytes from byte {at} here, not the {source_size} asked for.",
            source.len()
        ));
    }
    let decoding = chunk.decoding.clone();
    let decoded = decode(decoding, &source, chunk.decoded_size).map_err(|refusal| {
        format!(
            "The chunk of {file} at byte {at} does not decode here as it did where the mod was \
             made: {refusal}"
        )
    })?;
    if *blake3::hash(&decoded).as_bytes() != original {
        return Err(format!(
            "The chunk of {file} at byte {at} is not the bytes the mod was made from: these game \
             files are not the ones the mod was made for."
        ));
    }
    Ok(())
}

#[cfg(test)]
// `vec![0..8]` is a list of one claim, not a mistaken range of numbers.
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;
    use crate::package::{Builder, ChunkAt};
    use crate::testkit::{Game, manifest, mod_changing, mod_needing};

    fn zlib(plain: &[u8]) -> Vec<u8> {
        let mut buf = vec![0u8; zlib_rs::compress_bound(plain.len())];
        let (packed, rc) = zlib_rs::compress_slice(&mut buf, plain, zlib_rs::DeflateConfig::new(6));
        assert_eq!(rc, zlib_rs::ReturnCode::Ok);
        packed.to_vec()
    }

    fn folder(game: &Game) -> Folder {
        Folder(game.path().to_path_buf())
    }

    /// A mod with the piece "a" in chunk 0 and the piece "b" in chunk 2.
    fn two_chunks(game: &Game) -> Mod {
        Mod::read(mod_changing(
            game,
            "test.check",
            &[("a", 0, 10..20, 0xaa), ("b", 2, 100..108, 0xbb)],
        ))
        .unwrap()
    }

    /// The reason a piece does not fit; panics if it fits.
    fn reason(fit: &Fit, piece: &str) -> String {
        match &fit.pieces[piece] {
            PieceFit::OtherFiles(reason) => reason.clone(),
            other => panic!("the piece {piece:?} is {other:?}"),
        }
    }

    fn says(reason: &str, words: &[&str]) {
        for word in words {
            assert!(reason.contains(word), "{reason:?} does not say {word:?}");
        }
    }

    /// Writes over chunk 2 of the game's file a valid zlib stream of other
    /// bytes, as long as the chunk's stream (zero bytes after the stream's
    /// end are not read).
    fn change_chunk_2(game: &Game) {
        let (at, _) = game.chunk(2);
        let mut other = zlib(&[0x55; 4096]);
        assert!(other.len() <= at.source_size as usize);
        other.resize(at.source_size as usize, 0);
        let path = game.path().join(&at.file);
        let mut file = std::fs::read(&path).unwrap();
        file[at.offset as usize..][..other.len()].copy_from_slice(&other);
        std::fs::write(&path, file).unwrap();
    }

    /// Writes over chunk 0 of the game's file a valid zlib stream of other
    /// bytes, as [`change_chunk_2`] does for chunk 2.
    fn change_chunk_0(game: &Game) {
        let (at, _) = game.chunk(0);
        let mut other = zlib(&[0x66; 4096]);
        assert!(other.len() <= at.source_size as usize);
        other.resize(at.source_size as usize, 0);
        let path = game.path().join(&at.file);
        let mut file = std::fs::read(&path).unwrap();
        file[at.offset as usize..][..other.len()].copy_from_slice(&other);
        std::fs::write(&path, file).unwrap();
    }

    #[test]
    fn a_mod_made_from_these_files_fits() {
        let game = Game::new();
        let fit = check(
            &two_chunks(&game),
            &folder(&game),
            &Capabilities::none(),
            &NoExtension,
        );
        assert_eq!(fit.pieces.len(), 2);
        assert_eq!(fit.pieces["a"], PieceFit::Fits);
        assert_eq!(fit.pieces["b"], PieceFit::Fits);
        assert!(fit.all_fit());
    }

    #[test]
    fn a_changed_chunk_makes_only_its_pieces_not_fit() {
        let game = Game::new();
        let m = two_chunks(&game);
        change_chunk_2(&game);
        let fit = check(&m, &folder(&game), &Capabilities::none(), &NoExtension);
        assert_eq!(fit.pieces["a"], PieceFit::Fits);
        says(&reason(&fit, "b"), &["packs.bin", "not the bytes"]);
        assert!(!fit.all_fit());

        // Bytes that are no longer a stream are said too.
        let (at, _) = game.chunk(2);
        let path = game.path().join(&at.file);
        let mut file = std::fs::read(&path).unwrap();
        file[at.offset as usize..][..at.source_size as usize].fill(0xff);
        std::fs::write(&path, file).unwrap();
        let fit = check(&m, &folder(&game), &Capabilities::none(), &NoExtension);
        assert_eq!(fit.pieces["a"], PieceFit::Fits);
        says(&reason(&fit, "b"), &["packs.bin", "decode"]);
    }

    #[test]
    fn a_file_of_another_size_fits_while_its_chunks_are_there() {
        let game = Game::new();
        let m = two_chunks(&game);
        let path = game.path().join("packs.bin");
        let bytes = std::fs::read(&path).unwrap();

        // `file_size` is a hint: a longer file whose chunks are where they
        // were, as they were, fits.
        let mut longer = bytes.clone();
        longer.extend_from_slice(&[0; 100]);
        std::fs::write(&path, &longer).unwrap();
        assert!(check(&m, &folder(&game), &Capabilities::none(), &NoExtension).all_fit());

        // A file cut short inside chunk 2: chunk 0 still fits, chunk 2 does
        // not lie inside the file.
        let (at, _) = game.chunk(2);
        let cut = at.offset + u64::from(at.source_size) - 1;
        std::fs::write(&path, &bytes[..cut as usize]).unwrap();
        let fit = check(&m, &folder(&game), &Capabilities::none(), &NoExtension);
        assert_eq!(fit.pieces["a"], PieceFit::Fits);
        says(
            &reason(&fit, "b"),
            &["\"packs.bin\" is ", &cut.to_string(), "ends before"],
        );
    }

    #[test]
    fn a_missing_file_is_said_in_words() {
        let game = Game::new();
        let m = two_chunks(&game);
        let path = game.path().join("packs.bin");
        std::fs::remove_file(&path).unwrap();
        let fit = check(&m, &folder(&game), &Capabilities::none(), &NoExtension);
        for piece in ["a", "b"] {
            says(
                &reason(&fit, piece),
                &["\"packs.bin\" is not among the game's files"],
            );
        }
        assert!(!fit.all_fit());
    }

    #[test]
    fn a_short_zlib_stream_is_zero_filled() {
        let plain: Vec<u8> = (1..=100).collect();
        let stream = zlib(&plain);
        let decoded = decode(Decoding::Zlib, &stream, 128).unwrap();
        assert_eq!(&decoded[..100], &plain[..]);
        assert_eq!(&decoded[100..], &[0; 28]);
        assert_eq!(decode(Decoding::Zlib, &stream, 100).unwrap(), plain);
        says(&decode(Decoding::Zlib, &stream, 99).unwrap_err().0, &["99"]);

        // A mod made from the zero-filled chunk fits.
        let dir = tempfile::tempdir().unwrap();
        let mut file = vec![0xee; 16];
        file.extend_from_slice(&stream);
        std::fs::write(dir.path().join("short.bin"), &file).unwrap();
        let at = ChunkAt {
            file: "short.bin".into(),
            file_size: file.len() as u64,
            offset: 16,
            source_size: stream.len() as u32,
            decoding: Decoding::Zlib,
        };
        let mut replacement = decoded.clone();
        replacement[120] = 7;
        let mut builder = Builder::new(manifest("test.short"));
        builder.piece("end", "End");
        builder
            .chunk(at, &decoded, &replacement, &[("end", vec![100..128])])
            .unwrap();
        let m = Mod::read(builder.finish().unwrap()).unwrap();
        let fit = check(
            &m,
            &Folder(dir.path().to_path_buf()),
            &Capabilities::none(),
            &NoExtension,
        );
        assert_eq!(fit.pieces["end"], PieceFit::Fits);
    }

    #[test]
    fn decode_refuses_bytes_that_do_not_decode() {
        assert_eq!(decode(Decoding::Stored, b"abcd", 4).unwrap(), b"abcd");
        says(
            &decode(Decoding::Stored, b"abcd", 5).unwrap_err().0,
            &["4", "5"],
        );
        let stream = zlib(&[9; 64]);
        assert!(decode(Decoding::Zlib, &stream[..stream.len() - 3], 64).is_err());
        assert!(decode(Decoding::Zlib, &[0xff; 32], 64).is_err());
        for decoding in [
            Decoding::Bcpack(7),
            Decoding::ZlibBcpack(7),
            Decoding::Bcpack(2),
        ] {
            assert!(decode(decoding, &[0xff; 32], 64).is_err());
        }
        assert!(decode(Decoding::Stored, &[], (256 << 20) + 1).is_err());
    }

    #[test]
    fn decode_refuses_a_stream_that_needs_a_preset_dictionary() {
        let plain = [3u8; 64];
        assert_eq!(decode(Decoding::Zlib, &zlib(&plain), 64).unwrap(), plain);
        let stream = crate::testkit::raw::zlib_with_dictionary(&plain);
        says(
            &decode(Decoding::Zlib, &stream, 64).unwrap_err().0,
            &["not a valid zlib stream"],
        );
        assert!(decode(Decoding::ZlibBcpack(7), &stream, 64).is_err());
    }

    #[test]
    fn decode_refuses_a_bcpack_chunk_over_128_mib() {
        for decoding in [Decoding::Bcpack(7), Decoding::ZlibBcpack(7)] {
            let refusal = decode(decoding, &[0xff; 32], MAX_BCPACK_CHUNK + 1)
                .unwrap_err()
                .0;
            says(&refusal, &["BCPack", "134217729", "134217728"]);
        }
    }

    /// A [`Folder`] that counts the reads of each byte range.
    struct Counting {
        folder: Folder,
        reads: std::cell::RefCell<Vec<(String, u64, u32)>>,
    }

    impl GameFiles for Counting {
        fn size(&self, key: &str) -> Option<u64> {
            self.folder.size(key)
        }

        fn read(&self, key: &str, offset: u64, len: u32) -> io::Result<Vec<u8>> {
            self.reads.borrow_mut().push((key.to_owned(), offset, len));
            self.folder.read(key, offset, len)
        }
    }

    #[test]
    fn a_chunk_with_edits_of_several_pieces_is_read_once() {
        let game = Game::new();
        let m = Mod::read(mod_changing(
            &game,
            "test.once",
            &[("a", 1, 0..8, 0xaa), ("b", 1, 100..108, 0xbb)],
        ))
        .unwrap();
        assert_eq!(m.index.chunks[0].edits.len(), 2);
        let files = Counting {
            folder: folder(&game),
            reads: Default::default(),
        };
        let fit = check(&m, &files, &Capabilities::none(), &NoExtension);
        assert!(fit.all_fit());
        let (at, _) = game.chunk(1);
        assert_eq!(
            files.reads.into_inner(),
            [(at.file, at.offset, at.source_size)]
        );
    }

    #[test]
    fn a_chunk_only_a_hold_touches_is_checked_as_any_chunk() {
        let game = Game::new();
        // `tail` writes over bytes 0 to 9 of chunk 0 and holds bytes 0 to 99
        // of chunk 2; `ears` writes over bytes 100 to 109 of chunk 0.
        let (at, original) = game.chunk(0);
        let mut replacement = original.clone();
        replacement[..10].fill(0x11);
        replacement[100..110].fill(0x22);
        let mut builder = Builder::new(manifest("test.hold"));
        builder.piece("tail", "Tail");
        builder.piece("ears", "Ears");
        builder
            .chunk(
                at.clone(),
                &original,
                &replacement,
                &[("tail", vec![0..10]), ("ears", vec![100..110])],
            )
            .unwrap();
        let (held, original) = game.chunk(2);
        builder
            .hold(held.clone(), &original, "tail", &[0..100])
            .unwrap();
        let bytes = builder.finish().unwrap();
        let m = Mod::read(bytes.clone()).unwrap();
        assert!(m.index.chunks[1].edits[0].holds());

        // Read and fingerprinted, once.
        let files = Counting {
            folder: folder(&game),
            reads: Default::default(),
        };
        assert!(check(&m, &files, &Capabilities::none(), &NoExtension).all_fit());
        assert_eq!(
            files.reads.into_inner(),
            [
                (at.file, at.offset, at.source_size),
                (held.file, held.offset, held.source_size)
            ]
        );

        // Changed, the piece that holds it was made for other files, and the
        // fingerprint names it.
        change_chunk_2(&game);
        let fit = check(&m, &folder(&game), &Capabilities::none(), &NoExtension);
        says(&reason(&fit, "tail"), &["packs.bin", "not the bytes"]);
        assert_eq!(fit.pieces["ears"], PieceFit::Fits);
        let mut expected = blake3::Hasher::new();
        expected.update(blake3::hash(&bytes).as_bytes());
        expected.update(&4u64.to_le_bytes());
        expected.update(b"tail");
        assert_eq!(fit.fingerprint(), expected.finalize().to_hex().to_string());
    }

    #[test]
    fn a_mod_with_another_request_shape_does_not_fit_and_does_not_panic() {
        let game = Game::new();
        let (at, original) = game.chunk(1);

        // Half the stream: the read is another request than the title's.
        let half = ChunkAt {
            source_size: at.source_size / 2,
            ..at.clone()
        };
        let mut replacement = original.clone();
        replacement[0..8].fill(1);
        let mut builder = Builder::new(manifest("test.half"));
        builder.piece("p", "P");
        builder
            .chunk(half, &original, &replacement, &[("p", vec![0..8])])
            .unwrap();
        let m = Mod::read(builder.finish().unwrap()).unwrap();
        let fit = check(&m, &folder(&game), &Capabilities::none(), &NoExtension);
        says(&reason(&fit, "p"), &["packs.bin", "decode", "cut short"]);

        // An original twice as long as the chunk the game's stream gives.
        let doubled = [original.clone(), original.clone()].concat();
        let mut replacement = doubled.clone();
        replacement[0..8].fill(1);
        let mut builder = Builder::new(manifest("test.doubled"));
        builder.piece("p", "P");
        builder
            .chunk(at, &doubled, &replacement, &[("p", vec![0..8])])
            .unwrap();
        let m = Mod::read(builder.finish().unwrap()).unwrap();
        let fit = check(&m, &folder(&game), &Capabilities::none(), &NoExtension);
        says(&reason(&fit, "p"), &["packs.bin", "not the bytes"]);
    }

    #[test]
    fn the_fingerprint_changes_when_the_fit_changes() {
        let game = Game::new();
        let m = two_chunks(&game);
        let fits = check(&m, &folder(&game), &Capabilities::none(), &NoExtension);
        let first = fits.fingerprint();
        assert_eq!(first.len(), 64);
        assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(
            check(&m, &folder(&game), &Capabilities::none(), &NoExtension).fingerprint(),
            first
        );

        change_chunk_2(&game);
        let changed = check(&m, &folder(&game), &Capabilities::none(), &NoExtension).fingerprint();
        assert_ne!(changed, first);

        // Another mod file with the same fit is another fingerprint.
        let other =
            Mod::read(mod_changing(&game, "test.other", &[("a", 0, 10..20, 0xab)])).unwrap();
        let other_fit = check(&other, &folder(&game), &Capabilities::none(), &NoExtension);
        assert!(other_fit.all_fit());
        assert_ne!(other_fit.fingerprint(), first);
    }

    /// A mod with the piece "a" in chunk 2, which needs `needs`, and the
    /// piece "b" in chunk 0.
    fn needing(game: &Game, needs: &[&str]) -> Mod {
        Mod::read(mod_needing(
            game,
            "test.needs",
            &[("a", 2, 10..20, 0xaa), ("b", 0, 100..108, 0xbb)],
            &[("a", needs)],
        ))
        .unwrap()
    }

    #[test]
    fn a_piece_that_needs_what_the_loader_lacks_neither_fits_nor_does_not() {
        let game = Game::new();
        let m = needing(&game, &["x-test"]);
        let has = check(
            &m,
            &folder(&game),
            &Capabilities::of(&["x-test"]),
            &NoExtension,
        );
        assert_eq!(has.pieces["a"], PieceFit::Fits);
        assert!(has.all_fit());
        let lacks = check(&m, &folder(&game), &Capabilities::none(), &NoExtension);
        assert_eq!(lacks.pieces["a"], PieceFit::Lacks("x-test".into()));
        assert_eq!(lacks.pieces["b"], PieceFit::Fits);
        // Not a failure, and not in the fingerprint.
        assert!(lacks.all_fit());
        assert_eq!(lacks.fingerprint(), has.fingerprint());

        // Where its chunk is not the mod's, a loader that has the name
        // finds the piece made for other files; one that lacks it does not
        // look, and the piece still only lacks.
        change_chunk_2(&game);
        let has = check(
            &m,
            &folder(&game),
            &Capabilities::of(&["x-test"]),
            &NoExtension,
        );
        says(&reason(&has, "a"), &["not the bytes"]);
        assert!(!has.all_fit());
        let lacks = check(&m, &folder(&game), &Capabilities::none(), &NoExtension);
        assert_eq!(lacks.pieces["a"], PieceFit::Lacks("x-test".into()));
        assert!(lacks.all_fit());
        assert_ne!(lacks.fingerprint(), has.fingerprint());
    }

    #[test]
    fn a_piece_lacks_the_first_name_the_loader_lacks() {
        let game = Game::new();
        let m = needing(&game, &["x-a", "x-b", "x-c"]);
        let fit = |names: &[&str]| {
            check(&m, &folder(&game), &Capabilities::of(names), &NoExtension).pieces["a"].clone()
        };
        assert_eq!(fit(&[]), PieceFit::Lacks("x-a".into()));
        assert_eq!(fit(&["x-a", "x-c"]), PieceFit::Lacks("x-b".into()));
        assert_eq!(fit(&["x-a", "x-b"]), PieceFit::Lacks("x-c".into()));
        assert_eq!(fit(&["x-c", "x-b", "x-a", "x-d"]), PieceFit::Fits);
    }

    #[test]
    fn a_chunk_only_pieces_that_lack_change_is_not_read() {
        let game = Game::new();
        let m = needing(&game, &["x-test"]);
        let files = Counting {
            folder: folder(&game),
            reads: Default::default(),
        };
        check(&m, &files, &Capabilities::none(), &NoExtension);
        let (at, _) = game.chunk(0);
        assert_eq!(
            files.reads.into_inner(),
            [(at.file, at.offset, at.source_size)]
        );
    }

    /// "lacks" comes before "cannot decode" (standard, sections 9 and 13):
    /// a piece that needs a capability the loader lacks is settled from the
    /// index, before any chunk of it is read or decoded, so a BCPack chunk
    /// it has an edit in can never give it another status.
    #[test]
    fn a_piece_that_lacks_is_given_lacks_whatever_its_bcpack_chunk_holds() {
        let game = Game::new();
        let (at, original) = game.chunk(1);
        let bcpack = ChunkAt {
            decoding: Decoding::Bcpack(7),
            ..at
        };
        let mut replacement = original.clone();
        replacement[0..16].fill(1);
        let mut builder = Builder::new(manifest("test.bcpack"));
        builder.piece_needing("a", "A", &["x-test"]);
        builder
            .chunk(bcpack, &original, &replacement, &[("a", vec![0..16])])
            .unwrap();
        let m = Mod::read(builder.finish().unwrap()).unwrap();

        // A loader with the name reads and decodes the chunk, and the game's
        // bytes there are no such BCPack chunk.
        let has = check(
            &m,
            &folder(&game),
            &Capabilities::of(&["x-test"]),
            &NoExtension,
        );
        assert!(
            matches!(has.pieces["a"], PieceFit::OtherFiles(_)),
            "{has:?}"
        );

        // One without it reads nothing, and the piece only lacks.
        let files = Counting {
            folder: folder(&game),
            reads: Default::default(),
        };
        let lacks = check(&m, &files, &Capabilities::none(), &NoExtension);
        assert_eq!(lacks.pieces["a"], PieceFit::Lacks("x-test".into()));
        assert!(files.reads.into_inner().is_empty());
    }

    /// A piece MAY name a capability it does not use (standard, section
    /// 9.1): a piece that names `grow` and grows nothing is read, and a
    /// loader that lacks `grow` leaves it out all the same.
    #[test]
    fn a_piece_that_names_grow_without_growing_is_read_and_left_out_without_it() {
        let game = Game::new();
        let m = needing(&game, &["grow"]);
        assert!(
            m.index
                .chunks
                .iter()
                .all(|chunk| chunk.grown_size.is_none())
        );
        let fit = check(&m, &folder(&game), &Capabilities::none(), &NoExtension);
        assert_eq!(fit.pieces["a"], PieceFit::Lacks("grow".into()));
        assert_eq!(fit.pieces["b"], PieceFit::Fits);
        let fit = check(&m, &folder(&game), &Capabilities::reference(), &NoExtension);
        assert_eq!(fit.pieces["a"], PieceFit::Fits);
        assert_eq!(fit.pieces["b"], PieceFit::Fits);
    }

    #[test]
    fn a_grown_chunk_is_checked_against_the_game_s_own_bytes() {
        let game = Game::new();
        let m = Mod::read(crate::testkit::mod_growing(
            &game,
            "test.grown",
            0,
            100,
            0xaa,
            true,
        ))
        .unwrap();
        let fit = check(&m, &folder(&game), &Capabilities::reference(), &NoExtension);
        assert_eq!(fit.pieces["tail"], PieceFit::Fits);
        assert_eq!(fit.pieces["ears"], PieceFit::Fits);
        let fit = check(&m, &folder(&game), &Capabilities::none(), &NoExtension);
        assert_eq!(fit.pieces["tail"], PieceFit::Lacks("grow".into()));
        assert_eq!(fit.pieces["ears"], PieceFit::Fits);
    }

    /// A mod whose piece `tail`, which needs `append`, appends 64 bytes to
    /// `packs.bin` from byte `offset`, made for a `packs.bin` of `after`
    /// bytes; `ears` changes bytes 200 to 299 of chunk 0.
    fn appending(game: &Game, after: u64, offset: u64) -> Mod {
        Mod::read(crate::testkit::mod_appending(
            game,
            "test.append",
            after,
            offset,
            &crate::testkit::appended_bytes(64, 0xaa),
            true,
        ))
        .unwrap()
    }

    #[test]
    fn an_appended_chunk_fits_only_a_file_exactly_after_bytes_long() {
        let game = Game::new();
        let path = game.path().join("packs.bin");
        let bytes = std::fs::read(&path).unwrap();
        let len = bytes.len() as u64;
        for offset in [len, len + 100] {
            let m = appending(&game, len, offset);
            // Nothing of the file is read for the appended chunk: only
            // chunk 0, for the ears.
            let files = Counting {
                folder: folder(&game),
                reads: Default::default(),
            };
            let fit = check(&m, &files, &Capabilities::reference(), &NoExtension);
            assert_eq!(fit.pieces["tail"], PieceFit::Fits);
            assert_eq!(fit.pieces["ears"], PieceFit::Fits);
            let (at, _) = game.chunk(0);
            assert_eq!(
                files.reads.into_inner(),
                [(at.file, at.offset, at.source_size)]
            );
            let fit = check(&m, &folder(&game), &Capabilities::none(), &NoExtension);
            assert_eq!(fit.pieces["tail"], PieceFit::Lacks("append".into()));
            assert_eq!(fit.pieces["ears"], PieceFit::Fits);
        }

        // A file one byte longer grew, and one byte shorter shrank: either
        // way the appended chunk does not fit, and the ears still do.
        let m = appending(&game, len, len);
        let mut longer = bytes.clone();
        longer.push(0);
        for (file, size) in [
            (longer, len + 1),
            (bytes[..len as usize - 1].to_vec(), len - 1),
        ] {
            std::fs::write(&path, &file).unwrap();
            let fit = check(&m, &folder(&game), &Capabilities::reference(), &NoExtension);
            says(
                &reason(&fit, "tail"),
                &[
                    &format!("\"packs.bin\" is {size} bytes long here"),
                    &format!("a file of {len} bytes"),
                    "the file's length differs from the one the mod was made for",
                ],
            );
            assert_eq!(fit.pieces["ears"], PieceFit::Fits);
            assert!(!fit.all_fit());
        }
        // A missing file is said as for any chunk.
        std::fs::remove_file(&path).unwrap();
        let fit = check(&m, &folder(&game), &Capabilities::reference(), &NoExtension);
        says(
            &reason(&fit, "tail"),
            &["\"packs.bin\" is not among the game's files"],
        );
    }

    /// An extension that answers every chunk it is given with `answer`,
    /// and counts the chunks.
    struct Answering {
        answer: ChunkFit,
        asked: std::cell::Cell<usize>,
    }

    impl Answering {
        fn new(answer: ChunkFit) -> Answering {
            Answering {
                answer,
                asked: std::cell::Cell::new(0),
            }
        }
    }

    impl Extension for Answering {
        fn accept(&self, _: &Mod) -> Result<(), Refusal> {
            Ok(())
        }

        fn chunk_fits(&self, chunk: &Chunk, _: &dyn GameFiles) -> ChunkFit {
            assert_eq!(chunk.decoding.extension(), Some(EXTENSION.as_str()));
            self.asked.set(self.asked.get() + 1);
            self.answer.clone()
        }
    }

    /// An extension that must never be asked.
    struct NeverAsked;

    impl Extension for NeverAsked {
        fn accept(&self, _: &Mod) -> Result<(), Refusal> {
            Ok(())
        }

        fn chunk_fits(&self, chunk: &Chunk, _: &dyn GameFiles) -> ChunkFit {
            panic!("the extension is asked about {chunk:?}")
        }
    }

    static EXTENSION: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(crate::testkit::extension_name);

    /// A mod whose piece "tail", which needs the extension's name, has an
    /// edit in a chunk at chunk 2's place decoded as that name, and whose
    /// piece "ears" changes chunk 0.
    fn extended(game: &Game) -> Mod {
        Mod::read(crate::testkit::mod_extended(
            game,
            "test.extended",
            &EXTENSION,
            2,
            true,
        ))
        .unwrap()
    }

    fn has_it() -> Capabilities {
        Capabilities::of(&[EXTENSION.as_str()])
    }

    #[test]
    fn a_chunk_an_extension_checks_later_fits_until_then() {
        let game = Game::new();
        let m = extended(&game);
        let later = Answering::new(ChunkFit::Later);
        let fit = check(&m, &folder(&game), &has_it(), &later);
        assert_eq!(later.asked.get(), 1);
        assert_eq!(fit.pieces["tail"], PieceFit::Fits);
        assert_eq!(fit.pieces["ears"], PieceFit::Fits);
        assert_eq!(fit.later, BTreeSet::from(["tail".to_owned()]));
        assert!(fit.all_fit());
        // `later` is not in the fingerprint: it is that of the mod whose
        // pieces all fit, which is that of the file alone.
        let fits = check(
            &m,
            &folder(&game),
            &has_it(),
            &Answering::new(ChunkFit::Fits),
        );
        assert!(fits.later.is_empty() && fits.all_fit());
        assert_eq!(fit.fingerprint(), fits.fingerprint());
        assert_eq!(
            fit.fingerprint(),
            blake3::hash(&m.file_hash).to_hex().to_string()
        );
        // The core's own chunks are checked as ever: only chunk 0 is read.
        let files = Counting {
            folder: folder(&game),
            reads: Default::default(),
        };
        check(&m, &files, &has_it(), &later);
        let (at, _) = game.chunk(0);
        assert_eq!(
            files.reads.into_inner(),
            [(at.file, at.offset, at.source_size)]
        );
    }

    #[test]
    fn a_chunk_an_extension_finds_made_for_other_files_does_not_fit() {
        let game = Game::new();
        let m = extended(&game);
        let why = "The extension's chunk is not the one the mod was made for.";
        let other = Answering::new(ChunkFit::OtherFiles(why.into()));
        let fit = check(&m, &folder(&game), &has_it(), &other);
        assert_eq!(fit.pieces["tail"], PieceFit::OtherFiles(why.into()));
        assert_eq!(fit.pieces["ears"], PieceFit::Fits);
        assert!(fit.later.is_empty());
        assert!(!fit.all_fit());
        let fits = check(
            &m,
            &folder(&game),
            &has_it(),
            &Answering::new(ChunkFit::Fits),
        );
        assert_ne!(fit.fingerprint(), fits.fingerprint());

        // A piece awaited stays awaited while another piece does not fit.
        change_chunk_0(&game);
        let fit = check(
            &m,
            &folder(&game),
            &has_it(),
            &Answering::new(ChunkFit::Later),
        );
        assert_eq!(fit.pieces["tail"], PieceFit::Fits);
        says(&reason(&fit, "ears"), &["not the bytes"]);
        assert_eq!(fit.later, BTreeSet::from(["tail".to_owned()]));
    }

    #[test]
    fn a_piece_awaited_and_made_for_other_files_is_not_awaited() {
        let game = Game::new();
        // "tail" has an edit in the extension's chunk and one in chunk 0.
        let mut m = extended(&game);
        let ears = m.index.chunks[0].edits[0].clone();
        m.index.chunks[0].edits[0].piece = "tail".into();
        assert_eq!(ears.piece, "ears");
        m.index.pieces.retain(|piece| piece.name == "tail");
        change_chunk_0(&game);
        let fit = check(
            &m,
            &folder(&game),
            &has_it(),
            &Answering::new(ChunkFit::Later),
        );
        says(&reason(&fit, "tail"), &["not the bytes"]);
        assert!(fit.later.is_empty(), "{fit:?}");
        assert!(!fit.all_fit());
    }

    #[test]
    fn the_core_finds_and_places_an_extension_s_chunk_before_asking_it() {
        let game = Game::new();
        let m = extended(&game);
        // `file_size` stays a hint: a wrong one does not matter.
        let mut hint = extended(&game);
        hint.index.chunks[1].file_size += 1000;
        let fits = Answering::new(ChunkFit::Fits);
        let fit = check(&hint, &folder(&game), &has_it(), &fits);
        assert_eq!(fit.pieces["tail"], PieceFit::Fits);
        assert_eq!(fits.asked.get(), 1);

        // A file cut short inside the chunk: it does not lie inside the
        // file, and the extension is never asked.
        let (at, _) = game.chunk(2);
        let path = game.path().join("packs.bin");
        let bytes = std::fs::read(&path).unwrap();
        let cut = at.offset + u64::from(at.source_size) - 1;
        std::fs::write(&path, &bytes[..cut as usize]).unwrap();
        let fit = check(&m, &folder(&game), &has_it(), &NeverAsked);
        says(
            &reason(&fit, "tail"),
            &["\"packs.bin\" is ", &cut.to_string(), "ends before"],
        );
        assert_eq!(fit.pieces["ears"], PieceFit::Fits);
        assert!(fit.later.is_empty());

        // A missing file is said as for any chunk.
        std::fs::remove_file(&path).unwrap();
        let fit = check(&m, &folder(&game), &has_it(), &NeverAsked);
        says(
            &reason(&fit, "tail"),
            &["\"packs.bin\" is not among the game's files"],
        );
    }

    #[test]
    fn a_loader_that_lacks_the_extension_s_name_never_asks_it_nor_reads_its_chunk() {
        let game = Game::new();
        let m = extended(&game);
        let files = Counting {
            folder: folder(&game),
            reads: Default::default(),
        };
        let fit = check(&m, &files, &Capabilities::reference(), &NeverAsked);
        assert_eq!(fit.pieces["tail"], PieceFit::Lacks(EXTENSION.clone()));
        assert_eq!(fit.pieces["ears"], PieceFit::Fits);
        assert!(fit.later.is_empty());
        assert!(fit.all_fit());
        let (at, _) = game.chunk(0);
        assert_eq!(
            files.reads.into_inner(),
            [(at.file, at.offset, at.source_size)]
        );
        // The same with no capability at all, and with no extension.
        let fit = check(&m, &folder(&game), &Capabilities::none(), &NoExtension);
        assert_eq!(fit.pieces["tail"], PieceFit::Lacks(EXTENSION.clone()));
    }

    #[test]
    fn a_loader_with_the_name_and_no_extension_finds_the_chunk_does_not_fit() {
        let game = Game::new();
        let m = extended(&game);
        assert_eq!(NoExtension.accept(&m), Ok(()));
        let fit = check(&m, &folder(&game), &has_it(), &NoExtension);
        says(
            &reason(&fit, "tail"),
            &["\"packs.bin\"", EXTENSION.as_str()],
        );
        assert_eq!(fit.pieces["ears"], PieceFit::Fits);
    }

    #[test]
    fn decode_is_never_given_an_extension_s_decoding() {
        let decoding = Decoding::Extension(EXTENSION.clone());
        let refusal = decode(decoding, b"abcd", 4).unwrap_err().0;
        says(&refusal, &[EXTENSION.as_str(), "extension"]);
    }

    #[test]
    fn the_folder_finds_keys_in_any_case_and_never_outside_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("game");
        std::fs::create_dir_all(root.join("Data/CHARS")).unwrap();
        std::fs::write(root.join("Data/CHARS/People.BIN"), b"0123456789").unwrap();
        std::fs::write(dir.path().join("outside.bin"), b"secret").unwrap();
        let files = Folder(root.clone());

        assert_eq!(files.size("data/chars/people.bin"), Some(10));
        assert_eq!(files.read("data/chars/people.bin", 2, 3).unwrap(), b"234");
        assert_eq!(files.size("Data/CHARS/People.BIN"), Some(10));
        // A short read is an error.
        assert!(files.read("data/chars/people.bin", 8, 3).is_err());
        assert!(files.read("data/chars/people.bin", 11, 1).is_err());
        // A folder is not a file.
        assert_eq!(files.size("data/chars"), None);
        assert_eq!(files.size("data/chars/other.bin"), None);

        // Two entries that differ only in case: neither is chosen.
        std::fs::create_dir(root.join("twice")).unwrap();
        std::fs::write(root.join("twice/A.bin"), b"a").unwrap();
        std::fs::write(root.join("twice/a.BIN"), b"b").unwrap();
        assert_eq!(files.size("twice/a.bin"), None);

        let outside = dir.path().join("outside.bin");
        for key in [
            "../outside.bin",
            "data/../../outside.bin",
            outside.to_str().unwrap(),
            "data\\chars\\people.bin",
            "c:/outside.bin",
            "",
        ] {
            assert_eq!(files.size(key), None, "{key:?}");
            assert!(files.read(key, 0, 1).is_err(), "{key:?}");
        }
    }
}
