//! What a mod changes: the index, `index.toml`.
//!
//! The index lists the mod's pieces, and the chunks (read requests of the
//! title, or, for a plain chunk, bytes of a file that any request holding
//! them whole, and not decoded, reads) it changes, each with the piece edits
//! that apply to it. It is machine-written, so it is read strictly: a key it
//! does not know is a refusal, as is anything else outside the shape the
//! standard gives.
//!
//! A chunk is found by position (`file`, `offset`, `source_size`) and
//! accepted only if its decoded bytes hash to `original`: the fingerprint
//! is the test, the position a hint. A chunk may instead be appended, wholly
//! past the end of its file: it has no `original`, and its test is that the
//! file is exactly `after` bytes long ([`Source`]); its bytes start as zeros,
//! or as the extension its `made` table names makes them ([`Made`]). Each
//! edit names its piece and the ranges of the decoded chunk the piece
//! stands for (its claims); within one mod no two pieces claim the same
//! bytes of a chunk. An edit with claims and no entry is a hold: it claims
//! bytes and changes none.

use std::collections::HashMap;
use std::fmt;

use serde::Deserialize;

use crate::{Claim, Refusal};

/// The largest chunk, decoded or as the file holds it, and the largest
/// edit, in bytes.
const MAX_SIZE: u64 = 256 << 20;
/// The largest chunk a BCPack decoding (`bcpack-N` or `zlib+bcpack-N`)
/// decodes to, in bytes: unpacking takes up to twice the decoded size in
/// working memory, which stays within [`MAX_SIZE`].
pub const MAX_BCPACK_CHUNK: u32 = 128 << 20;
/// The most pieces in a mod.
const MAX_PIECES: usize = 4096;
/// The most chunks, and the most edits, in a mod: an archive holds at most
/// 65 535 entries, `mimetype` among them.
const MAX_CHUNKS: usize = 65_534;
const MAX_EDITS: usize = 65_534;
/// The most claims in one edit: as many as there may be edits.
const MAX_CLAIMS: usize = 65_534;
/// The longest piece name, in characters.
const MAX_PIECE_NAME: usize = 64;
/// The longest piece label, in characters.
const MAX_LABEL: usize = 80;
/// The longest `file` or `data` path, in bytes: an archive's longest name.
const MAX_PATH: usize = 255;
/// How an extension's decoding name starts (standard, section 9.2):
/// `title:`, then the manifest's `game`, `:` and a word.
const EXTENSION_PREFIX: &str = "title:";
/// The longest word of an extension's decoding name, in characters.
const MAX_EXTENSION_WORD: usize = 40;
/// The most keys a `made` table gives of its extension's own, beside
/// `kind`, `data`, `size` and `hash`.
const MAX_MADE_KEYS: usize = 16;
/// The longest name of a `made` table's own key, in characters.
const MAX_MADE_KEY: usize = 40;
/// The longest text a `made` table's own key holds, in characters.
const MAX_MADE_TEXT: usize = 200;
/// The most integers in a list a `made` table's own key holds.
const MAX_MADE_LIST: usize = 16;
/// The most bytes the entry a `made` table names inflates to: as many as a
/// chunk may hold.
pub const MAX_MADE_DATA: usize = MAX_SIZE as usize;

/// How a chunk's bytes decode, by name: `"stored"`, `"zlib"`, `"bcpack-N"`
/// or `"zlib+bcpack-N"`, with N the BCPack mode. A title's request may name
/// any mode from 1 to 15 ([`Decoding::from_options`]); an index takes only
/// the modes that decode: 1, 3, 4, 5, 6 and 7. Or a name an extension gives
/// (standard, section 9.2): `title:`, the manifest's `game`, `:` and a word
/// of 1 to 40 lower-case ASCII letters, digits and `-`. Such a chunk is
/// checked and decoded as the extension's own text says, never by this
/// crate ([`check::Extension`](crate::check::Extension)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decoding {
    Stored,
    Zlib,
    Bcpack(u8),
    ZlibBcpack(u8),
    /// The whole name, as the index gives it; it is also a capability's
    /// name, which every piece with an edit in the chunk lists in `needs`.
    Extension(String),
}

impl Decoding {
    /// The extension's name, for a decoding an extension names; `None` for
    /// the decodings section 9 of the standard defines.
    pub fn extension(&self) -> Option<&str> {
        match self {
            Decoding::Extension(name) => Some(name),
            _ => None,
        }
    }

    /// The decoding a read request's options word asks for: bit 0 is zlib,
    /// bits 1 to 4 the BCPack mode (0 for none), bit 21 means nothing here.
    /// Any other bit is a decoding this standard does not name: `None`.
    pub fn from_options(options: u64) -> Option<Decoding> {
        let options = options & !(1 << 21);
        if options & !0x1f != 0 {
            return None;
        }
        let zlib = options & 1 != 0;
        Some(match (zlib, (options >> 1) as u8) {
            (false, 0) => Decoding::Stored,
            (true, 0) => Decoding::Zlib,
            (false, mode) => Decoding::Bcpack(mode),
            (true, mode) => Decoding::ZlibBcpack(mode),
        })
    }

    /// The decoding a name in an index stands for; only the spellings
    /// [`Decoding`]'s `Display` writes are read.
    fn from_name(name: &str) -> Option<Decoding> {
        let mode = |text: &str| {
            let canonical = !text.starts_with('0') && text.bytes().all(|b| b.is_ascii_digit());
            let mode: u8 = text.parse().ok().filter(|_| canonical)?;
            (1..=15).contains(&mode).then_some(mode)
        };
        match name {
            "stored" => Some(Decoding::Stored),
            "zlib" => Some(Decoding::Zlib),
            _ => match name.strip_prefix("zlib+bcpack-") {
                Some(n) => mode(n).map(Decoding::ZlibBcpack),
                None => mode(name.strip_prefix("bcpack-")?).map(Decoding::Bcpack),
            },
        }
    }
}

/// The size of one block of BCPack mode `mode`, in bytes, for the modes the
/// decoder takes (1 and 3 to 7); `None` for a mode that never decodes.
fn bcpack_block(mode: u8) -> Option<u32> {
    match mode {
        1 | 4 => Some(8),
        3 | 5 | 6 | 7 => Some(16),
        _ => None,
    }
}

impl fmt::Display for Decoding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Decoding::Stored => f.write_str("stored"),
            Decoding::Zlib => f.write_str("zlib"),
            Decoding::Bcpack(mode) => write!(f, "bcpack-{mode}"),
            Decoding::ZlibBcpack(mode) => write!(f, "zlib+bcpack-{mode}"),
            Decoding::Extension(name) => f.write_str(name),
        }
    }
}

/// What a mod changes, as [`Index::parse`] reads it from `index.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    pub pieces: Vec<Piece>,
    pub chunks: Vec<Chunk>,
}

/// A part of a mod that stands or falls together. Every piece has an edit
/// in at least one chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    /// Unique in the mod; the maker's word.
    pub name: String,
    /// The name shown to players.
    pub label: String,
    /// The capabilities the piece needs, in ascending order of their bytes;
    /// empty when it needs nothing, as when the index leaves `needs` out.
    pub needs: Vec<String>,
}

/// One read request of the title that the mod changes; or, for a plain
/// chunk (stored, not appended, and not grown by a loader), bytes of the
/// file that any request holding them whole, and not decoded, reads
/// (standard, section 7.3). "The request" below means those bytes for a
/// plain chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    /// The file's key, as [`normalise`] gives it.
    pub file: String,
    pub file_size: u64,
    pub offset: u64,
    /// The bytes the file holds for the request.
    pub source_size: u32,
    /// The bytes the request decodes to.
    pub decoded_size: u32,
    pub decoding: Decoding,
    /// The bytes a loader hands the title for the request when the mod
    /// grows it, more than `decoded_size`; `None` when it does not grow.
    /// `source_size`, `decoded_size`, `decoding` and `source` describe the
    /// game's own bytes either way.
    pub grown_size: Option<u32>,
    /// What the chunk's edits are made from, and so what a loader tests.
    pub source: Source,
    pub edits: Vec<EditRef>,
    /// For an appended chunk only, and only when given: the extension that
    /// makes the bytes the chunk starts as, in place of zeros (standard,
    /// section 7.3). `None` for every other chunk.
    pub made: Option<Made>,
}

/// What a chunk's edits are made from, and so what a loader tests before it
/// applies them (standard, sections 7.3 and 10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The game's own bytes, decoded: the chunk fits while they hash to
    /// `original`, the BLAKE3 of the bytes the mod was made from.
    Game { original: [u8; 32] },
    /// None: the chunk is appended, wholly past the end of its file, which
    /// was `after` bytes long where the mod was made. Its edit is made
    /// against the bytes it starts as, zeros or what its [`Made`] table's
    /// extension makes, and the chunk fits only while the file is exactly
    /// `after` bytes long; nothing of the file is read for it.
    Appended { after: u64 },
}

/// An appended chunk's `made` table (standard, section 7.3): the chunk's
/// bytes start as the extension `kind` makes them, in place of zeros, and
/// its edit is applied over them. This crate checks only the table's shape
/// and hands it on; it makes nothing, and reads nothing of `keys` or of the
/// entry: only the extension does.
#[derive(Debug, Clone, PartialEq)]
pub struct Made {
    /// An extension's name, by the grammar of section 9.2, which the piece
    /// with the chunk's edit lists in its `needs`.
    pub kind: String,
    /// Every key of the table but `kind`, `data`, `size` and `hash`: at
    /// most [`MAX_MADE_KEYS`], each named by 1 to [`MAX_MADE_KEY`] of
    /// `a`–`z`, `0`–`9`, `_` and `-`, and holding an integer, a text of at
    /// most [`MAX_MADE_TEXT`] characters, or a list of at most
    /// [`MAX_MADE_LIST`] integers. What they mean is the extension's.
    pub keys: toml::Table,
    /// The entry of the archive the table names, when it names one, read
    /// as an edit's entry is: one zlib stream, inflated by
    /// [`Mod::made_data`](crate::package::Mod::made_data).
    pub data: Option<DataRef>,
}

// No key of a read table holds a float, so a table equals itself.
impl Eq for Made {}

/// An entry of the archive, as an edit's or a `made` table's three keys
/// name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataRef {
    /// The entry's name, under `data/`.
    pub data: String,
    /// The entry's size, in bytes, unpacked by the archive.
    pub size: u64,
    /// The BLAKE3 of the entry.
    pub hash: [u8; 32],
}

impl Chunk {
    /// The size the chunk's edits are made against: `grown_size` when the
    /// chunk grows, else `decoded_size`.
    pub fn edited_size(&self) -> u32 {
        self.grown_size.unwrap_or(self.decoded_size)
    }

    /// The number (from 0) of the edit that grows the chunk: the one that
    /// claims bytes from `decoded_size` on. `None` when the chunk does not
    /// grow.
    pub fn growing_edit(&self) -> Option<usize> {
        self.edits.iter().position(|edit| edit.grows(self))
    }
}

/// One piece's edit of a chunk: an entry of the archive; or a hold, which
/// claims bytes and changes none ([`EditRef::holds`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditRef {
    pub piece: String,
    /// The ranges of the decoded chunk the piece stands for, sorted and
    /// apart; the edit writes only inside them.
    pub claims: Vec<Claim>,
    /// The archive entry holding the edit, under `data/`; empty for a hold.
    pub data: String,
    /// The entry's size, in bytes; 0 for a hold.
    pub size: u64,
    /// The BLAKE3 of the entry; all zeros for a hold.
    pub hash: [u8; 32],
}

impl EditRef {
    /// A hold of the piece `piece`: it claims `claims` and changes no byte
    /// (standard, section 7.4). It takes part in who wins as any edit, and
    /// has no entry, so nothing of it is applied.
    pub fn hold(piece: &str, claims: Vec<Claim>) -> EditRef {
        EditRef {
            piece: piece.to_owned(),
            claims,
            data: String::new(),
            size: 0,
            hash: [0; 32],
        }
    }

    /// Whether this is a hold: an edit entry with claims and no `data`,
    /// `size` or `hash`. A read index never has an edit with an empty
    /// `data` otherwise.
    pub fn holds(&self) -> bool {
        self.data.is_empty()
    }

    /// Whether this edit, of `chunk`, grows it: whether it claims any byte
    /// at or past the chunk's `decoded_size`.
    pub fn grows(&self, chunk: &Chunk) -> bool {
        self.claims
            .iter()
            .any(|claim| claim.end > chunk.decoded_size)
    }
}

impl Index {
    /// Reads and checks an `index.toml`.
    pub fn parse(text: &str) -> Result<Index, Refusal> {
        const FILE: &str = "index.toml";
        crate::within_toml_limit(FILE, text)?;
        crate::no_byte_order_mark("This mod's index.toml", text)?;
        let raw: RawIndex = crate::read_toml("This mod's index.toml", text)?;
        let edits = raw.chunk.iter().map(|chunk| chunk.edit.len()).sum();
        counted(raw.piece.len(), raw.chunk.len(), edits)?;
        let pieces = check_pieces(raw.piece)?;
        let mut names: Vec<&str> = pieces.iter().map(|piece| piece.name.as_str()).collect();
        names.sort_unstable();
        let chunks = raw
            .chunk
            .into_iter()
            .enumerate()
            .map(|(i, chunk)| chunk.check(i + 1, &names))
            .collect::<Result<Vec<_>, _>>()?;
        chunks_apart(&chunks)?;
        one_length(&chunks)?;
        data_once(&chunks)?;
        every_piece_edited(&pieces, &chunks)?;
        growers_need_grow(&pieces, &chunks)?;
        appenders_need_append(&pieces, &chunks)?;
        extension_users_need_it(&pieces, &chunks)?;
        makers_need_it(&pieces, &chunks)?;
        Ok(Index { pieces, chunks })
    }

    /// The index as `index.toml`: `[[piece]]` tables, then `[[chunk]]`
    /// tables each followed by its `[[chunk.edit]]` tables, with claims as
    /// `[start, length]` pairs and hashes as 64 lowercase hex digits; a hold
    /// is written as its `piece` and `claims` alone, and a `made` table as
    /// one inline table after `after`.
    pub fn to_toml(&self) -> String {
        let mut out = String::new();
        for piece in &self.pieces {
            out.push_str(&format!(
                "[[piece]]\nname = {}\nlabel = {}\n",
                crate::quoted(&piece.name),
                crate::quoted(&piece.label)
            ));
            if !piece.needs.is_empty() {
                let needs: Vec<String> = piece.needs.iter().map(|n| crate::quoted(n)).collect();
                out.push_str(&format!("needs = [{}]\n", needs.join(", ")));
            }
            out.push('\n');
        }
        for chunk in &self.chunks {
            out.push_str(&format!(
                "[[chunk]]\nfile = {}\nfile_size = {}\noffset = {}\nsource_size = {}\n\
                 decoded_size = {}\n",
                crate::quoted(&chunk.file),
                chunk.file_size,
                chunk.offset,
                chunk.source_size,
                chunk.decoded_size,
            ));
            if let Some(grown_size) = chunk.grown_size {
                out.push_str(&format!("grown_size = {grown_size}\n"));
            }
            out.push_str(&format!("decoding = \"{}\"\n", chunk.decoding));
            match chunk.source {
                Source::Game { original } => {
                    out.push_str(&format!("original = \"{}\"\n", hex(&original)));
                }
                Source::Appended { after } => {
                    out.push_str(&format!("appended = true\nafter = {after}\n"));
                }
            }
            if let Some(made) = &chunk.made {
                out.push_str(&format!("made = {}\n", made_text(made)));
            }
            for edit in &chunk.edits {
                let claims: Vec<String> = edit
                    .claims
                    .iter()
                    .map(|claim| {
                        format!("[{}, {}]", claim.start, claim.end.wrapping_sub(claim.start))
                    })
                    .collect();
                out.push_str(&format!(
                    "\n  [[chunk.edit]]\n  piece = {}\n  claims = [{}]\n",
                    crate::quoted(&edit.piece),
                    claims.join(", "),
                ));
                // A hold gives none of the three.
                if !edit.holds() {
                    out.push_str(&format!(
                        "  data = {}\n  size = {}\n  hash = \"{}\"\n",
                        crate::quoted(&edit.data),
                        edit.size,
                        hex(&edit.hash)
                    ));
                }
            }
            out.push('\n');
        }
        out.truncate(out.trim_end().len());
        out.push('\n');
        out
    }
}

/// Checks the counts of pieces, chunks and edits: at least one piece and
/// one chunk, and no more of each than the caps.
fn counted(pieces: usize, chunks: usize, edits: usize) -> Result<(), Refusal> {
    let refusal = if pieces == 0 {
        "This mod's index lists no piece; a mod has at least one.".to_string()
    } else if chunks == 0 {
        "This mod's index lists no chunk; a mod changes at least one.".to_string()
    } else if pieces > MAX_PIECES {
        format!("This mod's index lists {pieces} pieces; at most {MAX_PIECES} are allowed.")
    } else if chunks > MAX_CHUNKS {
        format!("This mod's index lists {chunks} chunks; at most {MAX_CHUNKS} are allowed.")
    } else if edits > MAX_EDITS {
        format!("This mod's index lists {edits} edits; at most {MAX_EDITS} are allowed.")
    } else {
        return Ok(());
    };
    Err(Refusal::new(refusal))
}

/// Checks piece names: 1 to [`MAX_PIECE_NAME`] characters, no control
/// character, no name twice.
fn check_pieces(raw: Vec<RawPiece>) -> Result<Vec<Piece>, Refusal> {
    for piece in &raw {
        let length = piece.name.chars().count();
        if !(1..=MAX_PIECE_NAME).contains(&length) {
            return Err(Refusal::new(format!(
                "This mod's index has the piece name {:?}, {length} characters long; a piece name \
                 is 1 to {MAX_PIECE_NAME} characters.",
                crate::shown(&piece.name)
            )));
        }
        if piece.name.chars().any(char::is_control) {
            return Err(Refusal::new(format!(
                "This mod's index has the piece name {:?}, which holds a control character; \
                 a piece name is plain text.",
                piece.name
            )));
        }
        let length = piece.label.chars().count();
        if !(1..=MAX_LABEL).contains(&length) {
            return Err(Refusal::new(format!(
                "This mod's index gives the piece {:?} a label {length} characters long; a label \
                 is 1 to {MAX_LABEL} characters.",
                piece.name
            )));
        }
        if piece.label.chars().any(char::is_control) {
            return Err(Refusal::new(format!(
                "This mod's index gives the piece {:?} a label that holds a control character; \
                 a label is plain text on one line.",
                piece.name
            )));
        }
        if let Some(needs) = &piece.needs {
            let whose = format!("The piece {:?} in this mod's index", piece.name);
            if needs.is_empty() {
                return Err(Refusal::new(format!(
                    "{whose} has an empty `needs`; a piece that needs nothing leaves `needs` out."
                )));
            }
            crate::check_needs(&whose, needs)?;
        }
    }
    let mut names: Vec<&str> = raw.iter().map(|piece| piece.name.as_str()).collect();
    names.sort_unstable();
    if let Some(pair) = names.windows(2).find(|pair| pair[0] == pair[1]) {
        return Err(Refusal::new(format!(
            "This mod's index lists the piece {:?} twice; each piece has its own name.",
            pair[0]
        )));
    }
    Ok(raw
        .into_iter()
        .map(|piece| Piece {
            name: piece.name,
            label: piece.label,
            needs: piece.needs.unwrap_or_default(),
        })
        .collect())
}

/// Checks that no two chunks of one file share bytes.
fn chunks_apart(chunks: &[Chunk]) -> Result<(), Refusal> {
    let mut spans: Vec<(&str, u64, u64, usize)> = chunks
        .iter()
        .enumerate()
        .map(|(i, c)| {
            (
                c.file.as_str(),
                c.offset,
                c.offset + u64::from(c.source_size),
                i + 1,
            )
        })
        .collect();
    spans.sort_unstable();
    for pair in spans.windows(2) {
        let ((file, _, end, a), (next_file, start, _, b)) = (pair[0], pair[1]);
        if file == next_file && start < end {
            return Err(Refusal::new(format!(
                "In this mod's index, chunks {} and {} both read bytes of {:?} from byte {start}; \
                 no two chunks of one file share bytes.",
                a.min(b),
                a.max(b),
                crate::shown(file)
            )));
        }
    }
    Ok(())
}

/// Checks that the index gives each file one length: its appended chunks
/// of one file give the same `after`, and no chunk of that file that is not
/// appended reads past it. An index that says otherwise can never fit.
fn one_length(chunks: &[Chunk]) -> Result<(), Refusal> {
    // For each file with an appended chunk: the first such chunk's number
    // (from 1) and its `after`.
    let mut lengths: HashMap<&str, (usize, u64)> = HashMap::new();
    for (i, chunk) in chunks.iter().enumerate() {
        let Source::Appended { after } = chunk.source else {
            continue;
        };
        let (first, length) = *lengths.entry(chunk.file.as_str()).or_insert((i + 1, after));
        if length != after {
            return Err(Refusal::new(format!(
                "In this mod's index, chunks {first} and {} are two appended chunks of one file \
                 with different `after`, {length} and {after}, in {:?}; a mod gives one length for \
                 each file.",
                i + 1,
                crate::shown(&chunk.file)
            )));
        }
    }
    for (i, chunk) in chunks.iter().enumerate() {
        let (Source::Game { .. }, Some(&(appended, after))) =
            (chunk.source, lengths.get(chunk.file.as_str()))
        else {
            continue;
        };
        let end = chunk.offset + u64::from(chunk.source_size);
        if end > after {
            return Err(Refusal::new(format!(
                "In this mod's index, chunk {} is a chunk that is not appended reading past the \
                 `after` of an appended chunk of the same file: it reads {:?} to byte {end}, and \
                 chunk {appended} gives `after` as {after}; a mod gives one length for each file.",
                i + 1,
                crate::shown(&chunk.file)
            )));
        }
    }
    Ok(())
}

/// Checks that every piece has an edit with `data` in some chunk: a piece
/// without one changes nothing, and a packer leaves it out. A piece whose
/// every edit is a hold changes nothing either.
fn every_piece_edited(pieces: &[Piece], chunks: &[Chunk]) -> Result<(), Refusal> {
    let named = |holds: bool| {
        let mut names: Vec<&str> = chunks
            .iter()
            .flat_map(|c| &c.edits)
            .filter(|e| holds || !e.holds())
            .map(|e| e.piece.as_str())
            .collect();
        names.sort_unstable();
        names
    };
    let (any, changing) = (named(true), named(false));
    let has = |names: &[&str], piece: &Piece| names.binary_search(&piece.name.as_str()).is_ok();
    if let Some(piece) = pieces.iter().find(|piece| !has(&any, piece)) {
        return Err(Refusal::new(format!(
            "This mod's index lists the piece {:?}, but no edit names it; every piece a mod lists \
             has an edit in at least one chunk.",
            crate::shown(&piece.name)
        )));
    }
    match pieces.iter().find(|piece| !has(&changing, piece)) {
        Some(piece) => Err(Refusal::new(format!(
            "This mod's index lists the piece {:?}, but every edit of it is a hold, with no \
             `data`, so it changes nothing; every piece a mod lists has an edit with `data` in at \
             least one chunk.",
            crate::shown(&piece.name)
        ))),
        None => Ok(()),
    }
}

/// Checks that the piece of every edit that grows a chunk lists `grow` in
/// its `needs`: a loader that cannot grow a chunk must leave such a piece
/// out, and knows to only by the piece's `needs`.
fn growers_need_grow(pieces: &[Piece], chunks: &[Chunk]) -> Result<(), Refusal> {
    for (number, chunk) in chunks.iter().enumerate() {
        let Some(e) = chunk.growing_edit() else {
            continue;
        };
        let name = &chunk.edits[e].piece;
        let needs_grow = pieces
            .iter()
            .find(|piece| piece.name == *name)
            .is_some_and(|piece| piece.needs.iter().any(|need| need == crate::GROW));
        if !needs_grow {
            return Err(Refusal::new(format!(
                "In this mod's index, chunk {} is grown by the piece {:?}, which does not list \
                 \"grow\" in its `needs`; a piece that grows a chunk needs the capability \
                 \"grow\".",
                number + 1,
                crate::shown(name)
            )));
        }
    }
    Ok(())
}

/// Checks that the piece of the edit of every appended chunk lists
/// `append` in its `needs`: a loader that cannot serve bytes past the end of
/// a file must leave such a piece out, and knows to only by its `needs`.
fn appenders_need_append(pieces: &[Piece], chunks: &[Chunk]) -> Result<(), Refusal> {
    for (number, chunk) in chunks.iter().enumerate() {
        if !matches!(chunk.source, Source::Appended { .. }) {
            continue;
        }
        // An appended chunk has exactly one edit.
        let name = &chunk.edits[0].piece;
        let needs_append = pieces
            .iter()
            .find(|piece| piece.name == *name)
            .is_some_and(|piece| piece.needs.iter().any(|need| need == crate::APPEND));
        if !needs_append {
            return Err(Refusal::new(format!(
                "In this mod's index, chunk {} is appended, and its edit is of the piece {:?}, \
                 which does not list \"append\" in its `needs`; a piece with an edit in an \
                 appended chunk needs the capability \"append\".",
                number + 1,
                crate::shown(name)
            )));
        }
    }
    Ok(())
}

/// Checks that every piece with an edit in a chunk whose decoding an
/// extension names lists that name in its `needs`: a loader without the
/// extension must leave such a piece out, never read the chunk, and knows
/// to only by the piece's `needs`.
fn extension_users_need_it(pieces: &[Piece], chunks: &[Chunk]) -> Result<(), Refusal> {
    for (number, chunk) in chunks.iter().enumerate() {
        let Some(extension) = chunk.decoding.extension() else {
            continue;
        };
        for edit in &chunk.edits {
            let listed = pieces
                .iter()
                .find(|piece| piece.name == edit.piece)
                .is_some_and(|piece| piece.needs.iter().any(|need| need == extension));
            if !listed {
                return Err(Refusal::new(format!(
                    "In this mod's index, chunk {} is decoded as {extension:?}, and has an edit of \
                     the piece {:?}, which does not list {extension:?} in its `needs`; every piece \
                     with an edit in a chunk whose decoding an extension names lists that name in \
                     its `needs`.",
                    number + 1,
                    crate::shown(&edit.piece)
                )));
            }
        }
    }
    Ok(())
}

/// A chunk's `decoding` that starts as an extension's name does, read by
/// the grammar of section 9.2 of the standard: `title:`, the manifest's
/// `game` (which is always [`GAME`](crate::manifest::GAME) once read), `:`
/// and a word of 1 to [`MAX_EXTENSION_WORD`] lower-case ASCII letters,
/// digits and `-`. `at` begins the sentences.
fn extension_decoding(at: &str, name: &str) -> Result<Decoding, Refusal> {
    extension_name(at, "decoding", name)?;
    Ok(Decoding::Extension(name.to_owned()))
}

/// Checks `name`, which starts as an extension's name does and which the
/// index gives as `key`, by the grammar of section 9.2 of the standard.
/// `at` begins the sentences.
fn extension_name(at: &str, key: &str, name: &str) -> Result<(), Refusal> {
    use crate::manifest::GAME;
    let shown = crate::shown(name);
    let parts: Vec<&str> = name.split(':').collect();
    if parts.len() != 3 {
        return Err(Refusal::new(format!(
            "{at} gives `{key}` as {shown:?}, which has {} parts; an extension's name has \
             three, joined by `:`: \"title\", the mod's game and a word, as in \
             \"title:{GAME}:a-1\".",
            parts.len()
        )));
    }
    let (game, word) = (parts[1], parts[2]);
    if game != GAME {
        return Err(Refusal::new(format!(
            "{at} gives `{key}` as {shown:?}, an extension's name for the game {:?}, but \
             this mod is for the game {GAME}; an extension's name gives the mod's own game, as \
             in \"title:{GAME}:a-1\".",
            crate::shown(game)
        )));
    }
    let allowed = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    if !(1..=MAX_EXTENSION_WORD).contains(&word.len()) || !word.bytes().all(allowed) {
        return Err(Refusal::new(format!(
            "{at} gives `{key}` as {shown:?}, whose word after the game, {:?}, is not an \
             extension's word: it must be 1 to {MAX_EXTENSION_WORD} characters, each a \
             lower-case ASCII letter, a digit or `-`.",
            crate::shown(word)
        )));
    }
    Ok(())
}

/// Checks that the piece of the edit of every chunk with a `made` table
/// lists the table's `kind` in its `needs`: a loader without that extension
/// must leave the piece out, and never inflate the table's entry, and knows
/// to only by the piece's `needs`.
fn makers_need_it(pieces: &[Piece], chunks: &[Chunk]) -> Result<(), Refusal> {
    for (number, chunk) in chunks.iter().enumerate() {
        let Some(made) = &chunk.made else {
            continue;
        };
        // A chunk with a `made` table is appended, so it has exactly one
        // edit.
        let name = &chunk.edits[0].piece;
        let kind = &made.kind;
        let listed = pieces
            .iter()
            .find(|piece| piece.name == *name)
            .is_some_and(|piece| piece.needs.iter().any(|need| need == kind));
        if !listed {
            return Err(Refusal::new(format!(
                "In this mod's index, chunk {} has `made` of the kind {kind:?}, and its edit is of \
                 the piece {:?}, which does not list {kind:?} in its `needs`; the piece with the \
                 edit of a chunk with a `made` table lists the table's `kind` in its `needs`.",
                number + 1,
                crate::shown(name)
            )));
        }
    }
    Ok(())
}

/// Checks that no two edits, nor an edit and a `made` table, name the same
/// entry. A hold names none.
fn data_once(chunks: &[Chunk]) -> Result<(), Refusal> {
    let made = chunks
        .iter()
        .filter_map(|c| c.made.as_ref()?.data.as_ref())
        .map(|data| data.data.as_str());
    let mut data: Vec<&str> = chunks
        .iter()
        .flat_map(|c| &c.edits)
        .filter(|e| !e.holds())
        .map(|e| e.data.as_str())
        .chain(made)
        .collect();
    data.sort_unstable();
    if let Some(pair) = data.windows(2).find(|pair| pair[0] == pair[1]) {
        return Err(Refusal::new(format!(
            "This mod's index names the entry {:?} twice; each edit has its own entry under \
             `data/`, as each `made` table that names one does.",
            crate::shown(pair[0])
        )));
    }
    Ok(())
}

/// `index.toml` as TOML gives it, before the checks. Every key is known:
/// any other is a refusal.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawIndex {
    #[serde(default)]
    piece: Vec<RawPiece>,
    #[serde(default)]
    chunk: Vec<RawChunk>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPiece {
    name: String,
    label: String,
    /// Left out when the piece needs nothing; never empty when given.
    needs: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawChunk {
    file: String,
    file_size: i64,
    offset: i64,
    source_size: i64,
    decoded_size: i64,
    /// Left out when the chunk does not grow.
    grown_size: Option<i64>,
    decoding: String,
    /// Left out, and only left out, when the chunk is appended.
    original: Option<String>,
    /// Given, as `true`, only when the chunk is appended.
    appended: Option<bool>,
    /// Given only when the chunk is appended.
    after: Option<i64>,
    /// Given, when at all, only when the chunk is appended; [`made`] reads
    /// it.
    made: Option<toml::Table>,
    #[serde(default)]
    edit: Vec<RawEdit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEdit {
    piece: String,
    /// Each claim as TOML gives it; [`RawEdit::check`] reads it as exactly
    /// two whole numbers.
    claims: Vec<toml::Value>,
    /// `data`, `size` and `hash` are all given, or, for a hold, none.
    data: Option<String>,
    size: Option<i64>,
    hash: Option<String>,
}

impl RawChunk {
    /// The checks the standard makes of chunk `number` (from 1) and its
    /// edits. `names` is the sorted piece names.
    fn check(self, number: usize, names: &[&str]) -> Result<Chunk, Refusal> {
        let at = format!("In this mod's index, chunk {number}");
        if self.file.len() > MAX_PATH {
            return Err(Refusal::new(format!(
                "{at} gives a `file` {} bytes long; a file's key is at most {MAX_PATH} bytes.",
                self.file.len()
            )));
        }
        if self.file.is_empty() || normalise(&self.file) != self.file {
            return Err(Refusal::new(format!(
                "{at} gives `file` as {:?}; a file is written as its key: no drive, no `.` parts, \
                 forward slashes, ASCII lower case.",
                crate::shown(&self.file)
            )));
        }
        // Keys no game file is ever found by: a loader never reaches out
        // of the game's folder, nor opens a stream after a `:`.
        if self.file.split('/').any(|part| part == "..")
            || self.file.contains(':')
            || self.file.chars().any(char::is_control)
        {
            return Err(Refusal::new(format!(
                "{at} gives `file` as {:?}; a file's key has no `..` part, no `:` and no control \
                 character, as no game file is found by such a key.",
                crate::shown(&self.file)
            )));
        }
        let file_size = whole(&at, "file_size", self.file_size, 0, i64::MAX as u64)?;
        let offset = whole(&at, "offset", self.offset, 0, i64::MAX as u64)?;
        let source_size = whole(&at, "source_size", self.source_size, 1, MAX_SIZE)? as u32;
        let decoded_size = whole(&at, "decoded_size", self.decoded_size, 1, MAX_SIZE)? as u32;
        // `Some` for an appended chunk, which lies wholly past the end of its
        // file as it was where the mod was made, `after` bytes long.
        let after = match (self.appended, self.after) {
            (None, None) => None,
            (Some(false), _) => {
                return Err(Refusal::new(format!(
                    "{at} gives `appended = false`; the key is there only to say yes, so a chunk \
                     that is not appended leaves it out."
                )));
            }
            (None, Some(_)) => {
                return Err(Refusal::new(format!(
                    "{at} gives `after` without `appended = true`; only an appended chunk, one past \
                     the end of its file, gives `after`."
                )));
            }
            (Some(true), None) => {
                return Err(Refusal::new(format!(
                    "{at} gives `appended = true` without `after`; an appended chunk gives the \
                     length its file had where the mod was made."
                )));
            }
            (Some(true), Some(after)) => Some(whole(&at, "after", after, 0, i64::MAX as u64)?),
        };
        let end = offset + u64::from(source_size);
        match after {
            None if end > file_size => {
                return Err(Refusal::new(format!(
                    "{at} reads {source_size} bytes from byte {offset}, to byte {end}, past the end \
                     of a file whose `file_size` is {file_size}."
                )));
            }
            None => {}
            Some(after) if file_size != after => {
                return Err(Refusal::new(format!(
                    "{at} is an appended chunk with a `file_size` other than its `after`: \
                     {file_size}, and {after}; both give the length of its file where the mod \
                     was made."
                )));
            }
            Some(after) if offset < after => {
                return Err(Refusal::new(format!(
                    "{at} is an appended chunk with an `offset` below its `after`: it starts at \
                     byte {offset} of a file that was {after} bytes long; an appended chunk lies \
                     wholly past the end of its file."
                )));
            }
            // A chunk that is not appended ends within its `file_size`, and
            // so within this limit; an appended chunk is held to it here.
            Some(_) if end > i64::MAX as u64 => {
                return Err(Refusal::new(format!(
                    "{at} is an appended chunk whose `offset` plus `source_size` is more than {}: \
                     it would end at byte {end}, and no file is that long.",
                    i64::MAX
                )));
            }
            Some(_) => {}
        }
        let decoding = match self.decoding.starts_with(EXTENSION_PREFIX) {
            true => extension_decoding(&at, &self.decoding)?,
            false => Decoding::from_name(&self.decoding).ok_or_else(|| {
                Refusal::new(format!(
                    "{at} gives `decoding` as {:?}; it must be \"stored\", \"zlib\", \"bcpack-N\" \
                     or \"zlib+bcpack-N\", with N one of the modes 1, 3, 4, 5, 6 and 7, or an \
                     extension's name, \"title:<game>:<word>\".",
                    crate::shown(&self.decoding)
                ))
            })?,
        };
        if after.is_some() && decoding != Decoding::Stored {
            return Err(Refusal::new(format!(
                "{at} is an appended chunk with a `decoding` other than \"stored\", \"{decoding}\"; \
                 the bytes of an appended chunk are not read from the file, so nothing decodes \
                 them."
            )));
        }
        if decoding == Decoding::Stored && source_size != decoded_size {
            return Err(Refusal::new(format!(
                "{at} is stored, so it decodes to the bytes it reads, but it reads {source_size} \
                 bytes and gives `decoded_size` as {decoded_size}; a stored chunk's two sizes are \
                 the same."
            )));
        }
        if let Decoding::Bcpack(mode) | Decoding::ZlibBcpack(mode) = &decoding {
            let mode = *mode;
            if decoded_size > MAX_BCPACK_CHUNK {
                return Err(Refusal::new(format!(
                    "{at} gives `decoded_size` as {decoded_size} for a BCPack chunk; a BCPack \
                     chunk decodes to at most {MAX_BCPACK_CHUNK} bytes."
                )));
            }
            let Some(block) = bcpack_block(mode) else {
                return Err(Refusal::new(format!(
                    "{at} gives `decoding` as \"{decoding}\"; BCPack mode {mode} never decodes: \
                     the modes are 1, 3, 4, 5, 6 and 7."
                )));
            };
            if !decoded_size.is_multiple_of(block) {
                return Err(Refusal::new(format!(
                    "{at} gives `decoded_size` as {decoded_size}, which is not a whole number of \
                     the {block}-byte blocks of BCPack mode {mode}."
                )));
            }
        }
        if after.is_some() && self.grown_size.is_some() {
            return Err(Refusal::new(format!(
                "{at} is an appended chunk that gives `grown_size`; an appended chunk is as long as \
                 its own bytes, and never grows."
            )));
        }
        // Checked here, before any edit is read: a loader sets aside memory
        // for a chunk that grows, and inflates its edits, by this size.
        let grown_size = match self.grown_size {
            Some(size) => Some(grown(&at, size, decoded_size, &decoding)?),
            None => None,
        };
        let sizes = Sizes {
            decoded: decoded_size,
            grown: grown_size,
        };
        let source = match (after, self.original.as_deref()) {
            (None, Some(text)) => Source::Game {
                original: blake3_hex(&at, "original", text)?,
            },
            (Some(after), None) => Source::Appended { after },
            (Some(_), Some(_)) => {
                return Err(Refusal::new(format!(
                    "{at} is an appended chunk that gives `original`; there are no bytes of the \
                     game to fingerprint past the end of a file, so it gives none."
                )));
            }
            (None, None) => {
                return Err(Refusal::new(format!(
                    "{at} has no `original`; every chunk that is not appended gives the BLAKE3 of \
                     the game's bytes it was made from."
                )));
            }
        };
        // Read before the edits: its entry's `size` is checked here, before
        // anything is inflated.
        let made = match (self.made, after) {
            (None, _) => None,
            (Some(_), None) => {
                return Err(Refusal::new(format!(
                    "{at} gives `made`, but is not appended; only an appended chunk, one past the \
                     end of its file, starts as an extension makes it, for the game has no bytes \
                     there."
                )));
            }
            (Some(table), Some(_)) => Some(made(&at, table)?),
        };
        if self.edit.is_empty() {
            return Err(Refusal::new(format!(
                "{at} has no edit; every chunk a mod lists carries at least one."
            )));
        }
        let edits = self
            .edit
            .into_iter()
            .map(|edit| edit.check(&at, sizes, names))
            .collect::<Result<Vec<_>, _>>()?;

        if let Some(grown_size) = grown_size {
            let mut growing = edits
                .iter()
                .filter(|edit| edit.claims.iter().any(|claim| claim.end > decoded_size));
            match (growing.next(), growing.next()) {
                (None, _) => {
                    return Err(Refusal::new(format!(
                        "{at} gives `grown_size` as {grown_size}, but no edit claims a byte at or \
                         past its `decoded_size` of {decoded_size}; a chunk that grows has exactly \
                         one edit that grows it."
                    )));
                }
                (Some(one), Some(two)) => {
                    return Err(Refusal::new(format!(
                        "{at} has two edits that grow it, of the pieces {:?} and {:?}; a chunk \
                         that grows has exactly one edit that grows it.",
                        one.piece, two.piece
                    )));
                }
                (Some(_), None) => {}
            }
        }
        // An extension may test such a chunk only later than the start, and a
        // request only holds claim has nothing applied: nothing would test
        // the held bytes.
        if let (Some(name), Some(hold)) =
            (decoding.extension(), edits.iter().find(|edit| edit.holds()))
        {
            return Err(Refusal::new(format!(
                "{at} is decoded as {name:?}, a decoding an extension names, and has a hold of \
                 the piece {:?}; a hold is for the game's bytes as this standard's own decodings \
                 give them, so a chunk whose decoding an extension names has no hold.",
                hold.piece
            )));
        }
        if after.is_some() {
            if let [one, two, ..] = edits.as_slice() {
                return Err(Refusal::new(format!(
                    "{at} is an appended chunk with two edits or more, of the pieces {:?} and {:?}; \
                     an appended chunk has exactly one edit, which claims all of it.",
                    one.piece, two.piece
                )));
            }
            if edits[0].holds() {
                return Err(Refusal::new(format!(
                    "{at} is an appended chunk whose one edit, of the piece {:?}, is a hold, with \
                     no `data`; nothing of the game is there to hold, so an appended chunk's edit \
                     gives its bytes.",
                    edits[0].piece
                )));
            }
            let claims = &edits[0].claims;
            if claims.len() != 1 || claims[0] != (0..decoded_size) {
                return Err(Refusal::new(format!(
                    "{at} is an appended chunk whose edit does not claim the whole chunk, \
                     [0, {decoded_size}]; the edit of the piece {:?} claims {}.",
                    edits[0].piece,
                    claims
                        .iter()
                        .map(|claim| format!("[{}, {}]", claim.start, claim.end - claim.start))
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
        }

        let mut pieces: Vec<&str> = edits.iter().map(|edit| edit.piece.as_str()).collect();
        pieces.sort_unstable();
        if let Some(pair) = pieces.windows(2).find(|pair| pair[0] == pair[1]) {
            return Err(Refusal::new(format!(
                "{at} has the piece {:?} twice; a piece has at most one edit in each chunk.",
                pair[0]
            )));
        }
        let mut claims: Vec<(u32, u32, &str)> = edits
            .iter()
            .flat_map(|edit| {
                edit.claims
                    .iter()
                    .map(|claim| (claim.start, claim.end, edit.piece.as_str()))
            })
            .collect();
        claims.sort_unstable();
        for pair in claims.windows(2) {
            let ((_, end, piece), (start, _, next_piece)) = (pair[0], pair[1]);
            if start < end {
                return Err(Refusal::new(format!(
                    "{at} has the pieces {piece:?} and {next_piece:?} both claiming bytes from byte \
                     {start}; within one mod no two pieces claim the same bytes of a chunk."
                )));
            }
        }
        Ok(Chunk {
            file: self.file,
            file_size,
            offset,
            source_size,
            decoded_size,
            decoding,
            grown_size,
            source,
            edits,
            made,
        })
    }
}

/// A chunk's `grown_size` as the index gives it, checked: more than
/// `decoded_size`, within the limits of a decoded size, and for a BCPack
/// chunk, at most [`MAX_BCPACK_CHUNK`] and a whole number of blocks.
fn grown(at: &str, size: i64, decoded_size: u32, decoding: &Decoding) -> Result<u32, Refusal> {
    let grown_size = whole(at, "grown_size", size, 1, MAX_SIZE)? as u32;
    if grown_size <= decoded_size {
        return Err(Refusal::new(format!(
            "{at} gives `grown_size` as {grown_size}, but its `decoded_size` is {decoded_size}; a \
             chunk that grows gives a `grown_size` more than its `decoded_size`."
        )));
    }
    if let &Decoding::Bcpack(mode) | &Decoding::ZlibBcpack(mode) = decoding {
        if grown_size > MAX_BCPACK_CHUNK {
            return Err(Refusal::new(format!(
                "{at} gives `grown_size` as {grown_size} for a BCPack chunk; a BCPack chunk grows \
                 to at most {MAX_BCPACK_CHUNK} bytes."
            )));
        }
        // The mode was checked with `decoded_size`.
        let block = bcpack_block(mode).expect("a mode that decodes");
        if !grown_size.is_multiple_of(block) {
            return Err(Refusal::new(format!(
                "{at} gives `grown_size` as {grown_size}, which is not a whole number of the \
                 {block}-byte blocks of BCPack mode {mode}."
            )));
        }
    }
    Ok(grown_size)
}

/// A chunk's sizes, as its edits are checked against them.
#[derive(Clone, Copy)]
struct Sizes {
    decoded: u32,
    grown: Option<u32>,
}

impl RawEdit {
    /// The checks the standard makes of one edit of a chunk of `sizes`: its
    /// claims end within the chunk's edited size, and an edit that claims a
    /// byte at or past `decoded_size` claims every byte from there to
    /// `grown_size`.
    /// `at` begins the sentences.
    fn check(self, at: &str, sizes: Sizes, names: &[&str]) -> Result<EditRef, Refusal> {
        let decoded_size = sizes.decoded;
        if names.binary_search(&self.piece.as_str()).is_err() {
            return Err(Refusal::new(format!(
                "{at} has an edit of the piece {:?}, which the index does not list as a piece.",
                crate::shown(&self.piece)
            )));
        }
        let piece = format!("{at} has an edit of the piece {:?}", self.piece);
        if self.claims.is_empty() {
            return Err(Refusal::new(format!(
                "{piece} with no claim; an edit claims at least one range of its chunk."
            )));
        }
        if self.claims.len() > MAX_CLAIMS {
            return Err(Refusal::new(format!(
                "{piece} with {} claims; an edit has at most {MAX_CLAIMS}.",
                self.claims.len()
            )));
        }
        let mut claims: Vec<Claim> = Vec::with_capacity(self.claims.len());
        for claim in &self.claims {
            let (start, length) = match claim.as_array().map(Vec::as_slice) {
                Some([toml::Value::Integer(start), toml::Value::Integer(length)]) => {
                    (*start, *length)
                }
                _ => {
                    return Err(Refusal::new(format!(
                        "{piece} with the claim {}; a claim is two whole numbers, \
                         [start, length], and nothing more.",
                        crate::shown(&claim.to_string())
                    )));
                }
            };
            if start < 0 || length < 0 {
                return Err(Refusal::new(format!(
                    "{piece} with the claim [{start}, {length}]; a claim's start and length are \
                     never below 0."
                )));
            }
            if length == 0 {
                return Err(Refusal::new(format!(
                    "{piece} with the claim [{start}, 0] of length 0; a claim covers at least one byte."
                )));
            }
            let end = start as u64 + length as u64;
            let (key, size) = match sizes.grown {
                Some(grown_size) => ("grown_size", grown_size),
                None => ("decoded_size", decoded_size),
            };
            if end > u64::from(size) {
                return Err(Refusal::new(format!(
                    "{piece} with the claim [{start}, {length}], which ends at byte {end}, past the \
                     chunk's `{key}` of {size}."
                )));
            }
            let claim = start as u32..end as u32;
            if let Some(last) = claims.last() {
                if claim.start == last.end {
                    return Err(Refusal::new(format!(
                        "{piece} whose claims touch at byte {}; write them as one claim.",
                        claim.start
                    )));
                }
                if claim.start < last.end {
                    return Err(Refusal::new(format!(
                        "{piece} whose claims are out of order or share bytes at byte {}; list them \
                         in order of where they start, apart.",
                        claim.start
                    )));
                }
            }
            claims.push(claim);
        }
        let at = format!("{at}, the edit of the piece {:?},", self.piece);
        let (data, size, hash) = match (self.data, self.size, self.hash) {
            (Some(data), Some(size), Some(hash)) => (data, size, hash),
            (None, None, None) => {
                // The claims are in order and apart, so the last reaches
                // furthest.
                if let Some(last) = claims.last()
                    && last.end > decoded_size
                {
                    return Err(Refusal::new(format!(
                        "{at} is a hold that claims a byte at or past the chunk's `decoded_size` \
                         of {decoded_size}; a hold has no data, so it never grows a chunk: it \
                         claims only bytes below `decoded_size`."
                    )));
                }
                return Ok(EditRef::hold(&self.piece, claims));
            }
            (data, size, hash) => {
                let keys = [
                    ("`data`", data.is_some()),
                    ("`size`", size.is_some()),
                    ("`hash`", hash.is_some()),
                ];
                let listed = |given: bool| {
                    keys.iter()
                        .filter(|(_, is)| *is == given)
                        .map(|(key, _)| *key)
                        .collect::<Vec<_>>()
                        .join(" and ")
                };
                return Err(Refusal::new(format!(
                    "{at} gives {} but not {}; an edit gives all three of `data`, `size` and \
                     `hash`, and a hold none of them.",
                    listed(true),
                    listed(false)
                )));
            }
        };
        // The claims are in order and apart, so the last reaches furthest;
        // to claim every new byte it starts at or below `decoded_size`.
        if let (Some(grown_size), Some(last)) = (sizes.grown, claims.last())
            && last.end > decoded_size
            && (last.start > decoded_size || last.end < grown_size)
        {
            return Err(Refusal::new(format!(
                "{at} claims a byte at or past the chunk's `decoded_size` but not every byte \
                 from `decoded_size` to `grown_size`, {decoded_size} to {grown_size}; the edit \
                 that grows a chunk claims all of them."
            )));
        }
        let entry = entry_ref(&at, "an edit's entry", "edit", data, size, &hash)?;
        Ok(EditRef {
            piece: self.piece,
            claims,
            data: entry.data,
            size: entry.size,
            hash: entry.hash,
        })
    }
}

/// The three keys that name an entry, `data`, `size` and `hash`, checked as
/// section 7.4 of the standard says of an edit's: `data` under `data/` and
/// at most [`MAX_PATH`] bytes, `size` 1 to [`MAX_SIZE`] (checked here, before
/// anything is read or inflated), `hash` a BLAKE3 in hex. `at` begins the
/// sentences, `whose` names the entry, and an example's name ends in
/// `.<suffix>`.
fn entry_ref(
    at: &str,
    whose: &str,
    suffix: &str,
    data: String,
    size: i64,
    hash: &str,
) -> Result<DataRef, Refusal> {
    if data.len() > MAX_PATH {
        return Err(Refusal::new(format!(
            "{at} gives a `data` {} bytes long; an entry's name is at most {MAX_PATH} bytes.",
            data.len()
        )));
    }
    if data.len() <= "data/".len() || !data.starts_with("data/") {
        return Err(Refusal::new(format!(
            "{at} gives `data` as {:?}; {whose} lies under `data/`, as in \
             \"data/0001-tail.{suffix}\".",
            crate::shown(&data)
        )));
    }
    let size = whole(at, "size", size, 1, MAX_SIZE)?;
    let hash = blake3_hex(at, "hash", hash)?;
    Ok(DataRef { data, size, hash })
}

/// A chunk's `made` table as the index gives it, checked (standard, section
/// 7.3): `kind` an extension's name by the grammar of section 9.2; `data`,
/// `size` and `hash` all given or none, and read as an edit's are; and the
/// extension's own keys few, plainly named, and holding only integers, short
/// texts and short lists of integers, so that a reader writes the table back
/// without knowing the extension. `at` begins the sentences.
fn made(at: &str, mut table: toml::Table) -> Result<Made, Refusal> {
    use crate::manifest::GAME;
    use toml::Value;
    let not = |key: &str, value: &Value, what: &str| {
        Refusal::new(format!(
            "{at} gives `made.{key}` as {}, which is not {what}.",
            crate::shown(&value.to_string())
        ))
    };
    let kind = match table.remove("kind") {
        None => {
            return Err(Refusal::new(format!(
                "{at} gives `made` without `kind`; a `made` table names, by `kind`, the extension \
                 that makes the bytes the chunk starts as, as in \"title:{GAME}:a-1\"."
            )));
        }
        Some(Value::String(kind)) => kind,
        Some(other) => {
            return Err(Refusal::new(format!(
                "{} `kind` is an extension's name, as in \"title:{GAME}:a-1\".",
                not("kind", &other, "text").0
            )));
        }
    };
    if !kind.starts_with(EXTENSION_PREFIX) {
        return Err(Refusal::new(format!(
            "{at} gives `made.kind` as {:?}, which is not an extension's name: such a name starts \
             with \"{EXTENSION_PREFIX}\", as in \"title:{GAME}:a-1\".",
            crate::shown(&kind)
        )));
    }
    extension_name(at, "made.kind", &kind)?;

    let mut text = |key: &str| match table.remove(key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(other) => Err(not(key, &other, "text")),
    };
    let (data, hash) = (text("data")?, text("hash")?);
    let size = match table.remove("size") {
        None => None,
        Some(Value::Integer(size)) => Some(size),
        Some(other) => return Err(not("size", &other, "an integer")),
    };
    let at_table = format!("{at}, the `made` table,");
    let data = match (data, size, hash) {
        (Some(data), Some(size), Some(hash)) => Some(entry_ref(
            &at_table,
            "a `made` table's entry",
            "made",
            data,
            size,
            &hash,
        )?),
        (None, None, None) => None,
        (data, size, hash) => {
            let keys = [
                ("`data`", data.is_some()),
                ("`size`", size.is_some()),
                ("`hash`", hash.is_some()),
            ];
            let listed = |given: bool| {
                keys.iter()
                    .filter(|(_, is)| *is == given)
                    .map(|(key, _)| *key)
                    .collect::<Vec<_>>()
                    .join(" and ")
            };
            return Err(Refusal::new(format!(
                "{at_table} gives {} but not {}; a `made` table gives all three of `data`, `size` \
                 and `hash`, or none of them.",
                listed(true),
                listed(false)
            )));
        }
    };

    if table.len() > MAX_MADE_KEYS {
        return Err(Refusal::new(format!(
            "{at} gives `made` {} keys of its extension's own; a `made` table gives at most \
             {MAX_MADE_KEYS} beside `kind`, `data`, `size` and `hash`.",
            table.len()
        )));
    }
    let allowed = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-';
    let a = |value: &Value| match value {
        Value::Integer(_) => "an integer",
        Value::String(_) => "a text",
        Value::Float(_) => "a float",
        Value::Boolean(_) => "a boolean",
        Value::Datetime(_) => "a date or time",
        Value::Array(_) => "a list",
        Value::Table(_) => "a table",
    };
    for (key, value) in &table {
        if !(1..=MAX_MADE_KEY).contains(&key.len()) || !key.bytes().all(allowed) {
            return Err(Refusal::new(format!(
                "{at} gives `made` the key {:?}; a key of a `made` table is 1 to {MAX_MADE_KEY} \
                 characters, each a lower-case ASCII letter `a`–`z`, a digit `0`–`9`, `_` or `-`.",
                crate::shown(key)
            )));
        }
        let what = match value {
            Value::Integer(_) => continue,
            Value::String(text) => match text.chars().count() {
                length if length <= MAX_MADE_TEXT => continue,
                length => format!("a text of {length} characters"),
            },
            Value::Array(items) if items.len() > MAX_MADE_LIST => {
                format!("a list of {} items", items.len())
            }
            Value::Array(items) => match items.iter().find(|item| !item.is_integer()) {
                None => continue,
                Some(item) => format!("a list that holds {}", a(item)),
            },
            other => a(other).to_owned(),
        };
        let shown = match value {
            Value::Table(_) => String::new(),
            _ => format!("{}, ", crate::shown(&value.to_string())),
        };
        return Err(Refusal::new(format!(
            "{at} gives `made.{key}` as {shown}{what}; a value of a `made` table's own key is an \
             integer, a text of at most {MAX_MADE_TEXT} characters, or a list of at most \
             {MAX_MADE_LIST} integers."
        )));
    }
    Ok(Made {
        kind,
        keys: table,
        data,
    })
}

/// Checks a `made` table a packer is given, `made.data` aside, as [`made`]
/// checks one an index gives: its `kind` and its own keys. Its own keys
/// never use the four names the table keeps, `kind`, `data`, `size` and
/// `hash`. `at` begins the sentences.
pub(crate) fn check_made(at: &str, made: &Made) -> Result<(), Refusal> {
    if let Some(key) = ["kind", "data", "size", "hash"]
        .into_iter()
        .find(|key| made.keys.contains_key(*key))
    {
        return Err(Refusal::new(format!(
            "{at} gives `made` a key of its extension's own named {key:?}, a name the table keeps \
             for itself; give the extension's key another name."
        )));
    }
    let mut table = made.keys.clone();
    table.insert("kind".into(), toml::Value::String(made.kind.clone()));
    self::made(at, table).map(|_| ())
}

/// A `made` table as one inline table: `kind`, the entry's three keys when
/// it names one, then the extension's own keys in the order of their names'
/// bytes.
fn made_text(made: &Made) -> String {
    fn value_text(value: &toml::Value) -> String {
        match value {
            toml::Value::String(text) => crate::quoted(text),
            toml::Value::Array(items) => format!(
                "[{}]",
                items.iter().map(value_text).collect::<Vec<_>>().join(", ")
            ),
            other => other.to_string(),
        }
    }
    let mut parts = vec![format!("kind = {}", crate::quoted(&made.kind))];
    if let Some(data) = &made.data {
        parts.push(format!("data = {}", crate::quoted(&data.data)));
        parts.push(format!("size = {}", data.size));
        parts.push(format!("hash = \"{}\"", hex(&data.hash)));
    }
    let mut keys: Vec<(&String, &toml::Value)> = made.keys.iter().collect();
    keys.sort_unstable_by(|a, b| a.0.cmp(b.0));
    for (key, value) in keys {
        let bare = !key.is_empty()
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        let key = if bare {
            key.clone()
        } else {
            crate::quoted(key)
        };
        parts.push(format!("{key} = {}", value_text(value)));
    }
    format!("{{ {} }}", parts.join(", "))
}

/// A TOML integer that must lie in `min..=max`.
fn whole(at: &str, key: &str, value: i64, min: u64, max: u64) -> Result<u64, Refusal> {
    match u64::try_from(value) {
        Ok(value) if (min..=max).contains(&value) => Ok(value),
        _ => Err(Refusal::new(format!(
            "{at} gives `{key}` as {value}; it must be a whole number from {min} to {max}."
        ))),
    }
}

/// A BLAKE3 hash written as 64 lowercase hex digits.
fn blake3_hex(at: &str, key: &str, text: &str) -> Result<[u8; 32], Refusal> {
    let lower_hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    if text.len() != 64 || !text.bytes().all(lower_hex) {
        return Err(Refusal::new(format!(
            "{at} gives `{key}` as {:?}; it must be a BLAKE3 hash written as 64 lowercase hex digits.",
            crate::shown(text)
        )));
    }
    let mut hash = [0; 32];
    for (i, byte) in hash.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).expect("two hex digits");
    }
    Ok(hash)
}

/// 64 lowercase hex digits.
fn hex(hash: &[u8; 32]) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// A path as the title gave it, as the key mod indexes use: no drive, no
/// `.` parts, forward slashes, ASCII lower case.
pub fn normalise(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = match path.split_once(':') {
        Some((drive, rest)) if drive.len() == 1 => rest,
        _ => path.as_str(),
    };
    path.split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
        .to_ascii_lowercase()
}

#[cfg(test)]
// `&[0..8]` is a list of one claim, not a mistaken range of numbers.
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        blake3::hash(bytes).to_hex().to_string()
    }

    fn hash(bytes: &[u8]) -> [u8; 32] {
        *blake3::hash(bytes).as_bytes()
    }

    /// The design's example index, with real hashes of synthetic bytes.
    fn spec_text() -> String {
        format!(
            r#"[[piece]]
name = "tail"
label = "Tail"

[[chunk]]
file = "packs.bin"
file_size = 4798213264
offset = 4778161104
source_size = 12438
decoded_size = 65536
decoding = "zlib"
original = "{original}"

  [[chunk.edit]]
  piece = "tail"
  claims = [[8616, 24]]
  data = "data/0056-tail.edit"
  size = 41
  hash = "{hash}"
"#,
            original = hex(b"a synthetic decoded chunk"),
            hash = hex(b"a synthetic edit")
        )
    }

    fn edit(piece: &str, claims: &[Claim], data: &str) -> EditRef {
        EditRef {
            piece: piece.into(),
            claims: claims.to_vec(),
            data: data.into(),
            size: 41,
            hash: hash(data.as_bytes()),
        }
    }

    /// A valid index with two pieces and two chunks of one file, whose
    /// edits' claims touch without sharing a byte, as do the chunks.
    fn good() -> Index {
        Index {
            pieces: vec![
                Piece {
                    name: "tail".into(),
                    label: "Tail".into(),
                    needs: Vec::new(),
                },
                Piece {
                    name: "ears".into(),
                    label: "Ears".into(),
                    needs: Vec::new(),
                },
            ],
            chunks: vec![
                Chunk {
                    file: "packs.bin".into(),
                    file_size: 100_000,
                    offset: 4096,
                    source_size: 1000,
                    decoded_size: 65536,
                    decoding: Decoding::Zlib,
                    grown_size: None,
                    made: None,
                    source: Source::Game {
                        original: hash(b"chunk one"),
                    },
                    edits: vec![
                        edit("tail", &[100..124, 200..300], "data/0001-tail.edit"),
                        edit("ears", &[124..200], "data/0001-ears.edit"),
                    ],
                },
                Chunk {
                    file: "packs.bin".into(),
                    file_size: 100_000,
                    offset: 5096,
                    source_size: 2000,
                    decoded_size: 4096,
                    decoding: Decoding::ZlibBcpack(7),
                    grown_size: None,
                    made: None,
                    source: Source::Game {
                        original: hash(b"chunk two"),
                    },
                    edits: vec![edit("tail", &[0..4096], "data/0002-tail.edit")],
                },
            ],
        }
    }

    fn accepted(index: &Index) {
        assert_eq!(Index::parse(&index.to_toml()).as_ref(), Ok(index));
    }

    fn refused_text(text: &str, words: &[&str]) {
        let refusal = Index::parse(text).expect_err("the index is refused").0;
        for word in words {
            assert!(refusal.contains(word), "{refusal:?} does not name {word:?}");
        }
    }

    fn refused(change: impl FnOnce(&mut Index), words: &[&str]) {
        let mut index = good();
        change(&mut index);
        refused_text(&index.to_toml(), words);
    }

    #[test]
    fn normalises_like_the_tool() {
        assert_eq!(
            normalise(r"G:\.\data\chars\people\people_loose.bin"),
            "data/chars/people/people_loose.bin"
        );
        assert_eq!(normalise(r"G:\packs.bin"), "packs.bin");
        assert_eq!(normalise(r"g:/Data/X.BIN"), "data/x.bin");
    }

    #[test]
    fn a_byte_order_mark_is_refused() {
        refused_text(
            &format!("\u{feff}{}", spec_text()),
            &["index.toml", "byte-order mark"],
        );
    }

    #[test]
    fn the_spec_index_parses() {
        let index = Index::parse(&spec_text()).unwrap();
        assert_eq!(
            index.pieces,
            [Piece {
                name: "tail".into(),
                label: "Tail".into(),
                needs: Vec::new(),
            }]
        );
        assert_eq!(
            index.chunks,
            [Chunk {
                file: "packs.bin".into(),
                file_size: 4_798_213_264,
                offset: 4_778_161_104,
                source_size: 12438,
                decoded_size: 65536,
                decoding: Decoding::Zlib,
                grown_size: None,
                made: None,
                source: Source::Game {
                    original: hash(b"a synthetic decoded chunk"),
                },
                edits: vec![EditRef {
                    piece: "tail".into(),
                    claims: vec![8616..8640],
                    data: "data/0056-tail.edit".into(),
                    size: 41,
                    hash: hash(b"a synthetic edit"),
                }],
            }]
        );
    }

    #[test]
    fn an_index_round_trips() {
        accepted(&good());
        let spec = Index::parse(&spec_text()).unwrap();
        accepted(&spec);
        let mut odd = good();
        odd.pieces[0].label = "Quote \" and back\\slash".into();
        odd.pieces[1].label = "é".repeat(80);
        accepted(&odd);
    }

    #[test]
    fn decodings_spell_as_the_standard_says() {
        assert_eq!(Decoding::from_options(0), Some(Decoding::Stored));
        assert_eq!(Decoding::from_options(1), Some(Decoding::Zlib));
        assert_eq!(Decoding::from_options(0x20_0001), Some(Decoding::Zlib));
        assert_eq!(
            Decoding::from_options(1 | 7 << 1),
            Some(Decoding::ZlibBcpack(7))
        );
        assert_eq!(Decoding::from_options(15 << 1), Some(Decoding::Bcpack(15)));
        assert_eq!(Decoding::from_options(1 << 21), Some(Decoding::Stored));
        assert_eq!(Decoding::from_options(1 << 22), None);
        assert_eq!(Decoding::from_options(1 << 5), None);
        assert_eq!(Decoding::from_options(u64::MAX), None);
        let spelled = [
            (Decoding::Stored, "stored"),
            (Decoding::Zlib, "zlib"),
            (Decoding::Bcpack(1), "bcpack-1"),
            (Decoding::Bcpack(6), "bcpack-6"),
            (Decoding::ZlibBcpack(7), "zlib+bcpack-7"),
        ];
        assert_eq!(Decoding::Bcpack(15).to_string(), "bcpack-15");
        for (decoding, name) in spelled {
            assert_eq!(decoding.to_string(), name);
            let mut text = spec_text().replace("\"zlib\"", &format!("\"{name}\""));
            if decoding == Decoding::Stored {
                // A stored chunk reads as many bytes as it decodes to.
                text = text.replace("source_size = 12438", "source_size = 65536");
            }
            assert_eq!(Index::parse(&text).unwrap().chunks[0].decoding, decoding);
        }
        for name in [
            "bcpack-0",
            "bcpack-16",
            "bcpack-07",
            "Zlib",
            "bcpack+zlib-1",
            "zlib+bcpack-",
            "deflate",
        ] {
            let text = spec_text().replace("\"zlib\"", &format!("\"{name}\""));
            refused_text(
                &text,
                &["`decoding`", name, "one of the modes 1, 3, 4, 5, 6 and 7"],
            );
        }
    }

    #[test]
    fn an_index_without_pieces_or_chunks_is_refused() {
        refused_text("", &["no piece"]);
        refused_text(
            "[[piece]]\nname = \"tail\"\nlabel = \"Tail\"\n",
            &["no chunk"],
        );
        let no_pieces = spec_text().replace("[[piece]]\nname = \"tail\"\nlabel = \"Tail\"\n", "");
        refused_text(&no_pieces, &["no piece"]);
    }

    #[test]
    fn piece_names_are_unique_short_and_printable() {
        refused(|i| i.pieces[1].name = "tail".into(), &["\"tail\"", "twice"]);
        refused(
            |i| i.pieces[1].name = String::new(),
            &["piece name", "1 to 64"],
        );
        refused(
            |i| i.pieces[1].name = "é".repeat(65),
            &["piece name", "1 to 64"],
        );
        refused(
            |i| i.pieces[1].name = "ea\nrs".into(),
            &["piece name", "control"],
        );
        let mut longest = good();
        longest.pieces[1].name = "é".repeat(64);
        longest.chunks[0].edits[1].piece = "é".repeat(64);
        accepted(&longest);
    }

    #[test]
    fn a_file_that_is_not_normalised_is_refused() {
        for file in [
            "Packs.bin",
            "./packs.bin",
            "data\\x.bin",
            "/packs.bin",
            "c:packs.bin",
            "a//b",
            "",
        ] {
            refused(|i| i.chunks[1].file = file.into(), &["chunk 2", "`file`"]);
        }
    }

    #[test]
    fn a_file_key_no_game_file_has_is_refused() {
        for file in [
            "../packs.bin",
            "data/../packs.bin",
            "data/..",
            "ab:c",
            "data/x:y",
            "a\tb",
            "a\u{85}b",
        ] {
            refused(
                |i| i.chunks[1].file = file.into(),
                &["chunk 2", "`file`", "no `..` part"],
            );
        }
        let mut odd = good();
        odd.chunks[1].file = "data/É..x/...".into();
        accepted(&odd);
    }

    #[test]
    fn a_stored_chunk_reads_as_many_bytes_as_it_decodes_to() {
        refused(
            |i| {
                i.chunks[1].decoding = Decoding::Stored;
                i.chunks[1].source_size = 4095;
            },
            &["chunk 2", "stored", "4095", "4096"],
        );
        let mut stored = good();
        stored.chunks[1].decoding = Decoding::Stored;
        stored.chunks[1].source_size = 4096;
        stored.chunks[1].file_size = 100_000;
        accepted(&stored);
    }

    #[test]
    fn a_bcpack_chunk_names_a_mode_that_decodes_whole_blocks() {
        for mode in [2, 8, 9, 15] {
            for decoding in [Decoding::Bcpack(mode), Decoding::ZlibBcpack(mode)] {
                refused(
                    |i| i.chunks[1].decoding = decoding,
                    &["chunk 2", &format!("mode {mode}"), "1, 3, 4, 5, 6 and 7"],
                );
            }
        }
        for (mode, block) in [(1, 8), (3, 16), (4, 8), (5, 16), (6, 16), (7, 16)] {
            let mut whole = good();
            whole.chunks[1].decoding = Decoding::Bcpack(mode);
            whole.chunks[1].decoded_size = block;
            whole.chunks[1].edits[0].claims = vec![0..block];
            accepted(&whole);
            refused(
                |i| {
                    let chunk = &mut i.chunks[1];
                    chunk.decoding = Decoding::ZlibBcpack(mode);
                    chunk.decoded_size = block + block / 2;
                    chunk.edits[0].claims = vec![0..block];
                },
                &["chunk 2", "`decoded_size`", &format!("{block}-byte blocks")],
            );
        }
    }

    /// The modes and block sizes the index allows are the ones the
    /// decoder takes.
    #[test]
    fn the_bcpack_modes_are_the_decoders() {
        use larp_formats::bcpack::{Tables, decode};
        let tables = Tables::builtin().unwrap();
        for mode in 1..=15u8 {
            let unsupported = |size: usize| {
                decode(mode, &[], &mut vec![0; size], &tables)
                    .is_err_and(|e| e.0 == "unsupported BC format")
            };
            let not_whole = |size: usize| {
                decode(mode, &[], &mut vec![0; size], &tables)
                    .is_err_and(|e| e.0 == "destination is not a whole number of blocks")
            };
            match bcpack_block(mode) {
                None => assert!(unsupported(16), "mode {mode}"),
                Some(block) => {
                    assert!(!unsupported(16), "mode {mode}");
                    assert!(!not_whole(block as usize), "mode {mode}");
                    assert!(not_whole(block as usize / 2), "mode {mode}");
                }
            }
        }
    }

    #[test]
    fn sizes_are_non_zero_and_at_most_256_mib() {
        refused(
            |i| i.chunks[1].source_size = 0,
            &["chunk 2", "`source_size`"],
        );
        refused(
            |i| i.chunks[1].decoded_size = 0,
            &["chunk 2", "`decoded_size`"],
        );
        refused(|i| i.chunks[1].edits[0].size = 0, &["chunk 2", "`size`"]);
        let over = (256 << 20) + 1;
        refused(
            |i| i.chunks[1].source_size = over,
            &["chunk 2", "`source_size`", "268435457"],
        );
        refused(
            |i| i.chunks[1].decoded_size = over,
            &["chunk 2", "`decoded_size`", "268435457"],
        );
        refused(
            |i| i.chunks[1].edits[0].size = over as u64,
            &["chunk 2", "`size`", "268435457"],
        );
        let mut largest = good();
        let chunk = &mut largest.chunks[1];
        (chunk.file_size, chunk.source_size, chunk.decoded_size) = (1 << 30, 256 << 20, 256 << 20);
        // Only a chunk that is not BCPack may decode to 256 MiB.
        chunk.decoding = Decoding::Zlib;
        chunk.edits[0].size = 256 << 20;
        accepted(&largest);
    }

    #[test]
    fn a_bcpack_chunk_decodes_to_at_most_128_mib() {
        // Chunk 2 of `good` is zlib+bcpack-7.
        let mut largest = good();
        let chunk = &mut largest.chunks[1];
        (chunk.file_size, chunk.decoded_size) = (1 << 30, MAX_BCPACK_CHUNK);
        chunk.edits[0].claims = vec![0..MAX_BCPACK_CHUNK];
        accepted(&largest);
        largest.chunks[1].decoding = Decoding::Bcpack(1);
        accepted(&largest);
        for decoding in [Decoding::ZlibBcpack(7), Decoding::Bcpack(1)] {
            refused(
                |i| {
                    let chunk = &mut i.chunks[1];
                    chunk.decoding = decoding;
                    chunk.decoded_size = MAX_BCPACK_CHUNK + 1;
                },
                &[
                    "chunk 2",
                    "`decoded_size`",
                    "134217729",
                    "134217728",
                    "BCPack",
                ],
            );
        }
        let mut zlib = good();
        let chunk = &mut zlib.chunks[1];
        (chunk.file_size, chunk.decoded_size, chunk.decoding) =
            (1 << 30, 256 << 20, Decoding::Zlib);
        accepted(&zlib);
    }

    #[test]
    fn a_negative_or_too_large_number_is_refused() {
        let cases = [
            ("file_size = 4798213264", "file_size = -1", "`file_size`"),
            ("offset = 4778161104", "offset = -1", "`offset`"),
            (
                "source_size = 12438",
                "source_size = -12438",
                "`source_size`",
            ),
            (
                "source_size = 12438",
                "source_size = 4294967296",
                "`source_size`",
            ),
            (
                "decoded_size = 65536",
                "decoded_size = -65536",
                "`decoded_size`",
            ),
            (
                "decoded_size = 65536",
                "decoded_size = 9223372036854775807",
                "`decoded_size`",
            ),
            ("size = 41", "size = -41", "`size`"),
            ("[[8616, 24]]", "[[-1, 24]]", "claim"),
            ("[[8616, 24]]", "[[8616, -24]]", "claim"),
            ("[[8616, 24]]", "[[4294967295, 2]]", "claim"),
            (
                "[[8616, 24]]",
                "[[9223372036854775807, 9223372036854775807]]",
                "claim",
            ),
        ];
        for (from, to, word) in cases {
            refused_text(&spec_text().replace(from, to), &["chunk 1", word]);
        }
    }

    #[test]
    fn a_chunk_past_the_end_of_its_file_is_refused() {
        refused(
            |i| i.chunks[1].file_size = 7095,
            &["chunk 2", "`file_size`", "7096", "7095"],
        );
        let mut ends_at_end = good();
        ends_at_end.chunks[1].file_size = 7096;
        accepted(&ends_at_end);
        refused_text(
            &spec_text().replace("offset = 4778161104", "offset = 9223372036854775807"),
            &["chunk 1", "`file_size`"],
        );
    }

    #[test]
    fn a_chunk_without_edits_is_refused() {
        refused(|i| i.chunks[1].edits.clear(), &["chunk 2", "no edit"]);
    }

    #[test]
    fn a_piece_no_edit_names_is_refused() {
        let refusal = Index::parse(
            &{
                let mut index = good();
                index.pieces.push(Piece {
                    name: "horns".into(),
                    label: "Horns".into(),
                    needs: Vec::new(),
                });
                index
            }
            .to_toml(),
        )
        .expect_err("the index is refused")
        .0;
        assert_eq!(
            refusal,
            "This mod's index lists the piece \"horns\", but no edit names it; every piece a mod \
             lists has an edit in at least one chunk."
        );
    }

    #[test]
    fn an_edit_of_an_unlisted_piece_is_refused() {
        refused(
            |i| i.chunks[1].edits[0].piece = "horns".into(),
            &["chunk 2", "\"horns\""],
        );
    }

    #[test]
    fn claims_are_sorted_apart_and_inside_the_chunk() {
        refused(
            |i| i.chunks[1].edits[0].claims.clear(),
            &["chunk 2", "\"tail\"", "no claim"],
        );
        refused(
            |i| i.chunks[1].edits[0].claims = vec![5..5],
            &["chunk 2", "\"tail\"", "length 0"],
        );
        refused(
            |i| i.chunks[1].edits[0].claims = vec![4000..4097],
            &["chunk 2", "\"tail\"", "4097", "4096"],
        );
        refused(
            |i| i.chunks[0].edits[0].claims = vec![200..300, 100..124],
            &["chunk 1", "\"tail\"", "order"],
        );
        refused(
            |i| i.chunks[0].edits[0].claims = vec![100..200, 200..300],
            &["chunk 1", "\"tail\"", "touch"],
        );
        refused(
            |i| i.chunks[0].edits[1].claims = vec![150..160, 155..170],
            &["chunk 1", "\"ears\"", "order"],
        );
    }

    #[test]
    fn a_claim_is_exactly_two_whole_numbers() {
        let refusal = Index::parse(&spec_text().replace("[[8616, 24]]", "[[8616, 24, 5]]"))
            .unwrap_err()
            .0;
        assert_eq!(
            refusal,
            "In this mod's index, chunk 1 has an edit of the piece \"tail\" with the claim \
             [8616, 24, 5]; a claim is two whole numbers, [start, length], and nothing more."
        );
        for claims in [
            "[[8616, 24, 5]]",
            "[[8616, 24, \"x\"]]",
            "[[8616, 24, {a = 1}]]",
            "[[8616, 24, 1, 2, 3, 4, 5, 6, 7]]",
            "[[8616]]",
            "[[]]",
            "[[8616, \"24\"]]",
            "[[8616.0, 24]]",
            "[8616, 24]",
        ] {
            refused_text(
                &spec_text().replace("[[8616, 24]]", claims),
                &["chunk 1", "\"tail\"", "two whole numbers"],
            );
        }
    }

    #[test]
    fn an_edit_has_at_most_65534_claims() {
        let claims = |n: u32| {
            let list: Vec<String> = (0..n).map(|k| format!("[{}, 1]", 2 * k)).collect();
            spec_text()
                .replace("decoded_size = 65536", "decoded_size = 262144")
                .replace("[[8616, 24]]", &format!("[{}]", list.join(", ")))
        };
        let most = Index::parse(&claims(65_534)).unwrap();
        assert_eq!(most.chunks[0].edits[0].claims.len(), 65_534);
        refused_text(
            &claims(65_535),
            &["chunk 1", "\"tail\"", "65535 claims", "at most 65534"],
        );
    }

    #[test]
    fn two_pieces_claiming_the_same_bytes_of_a_chunk_are_refused() {
        refused(
            |i| i.chunks[0].edits[1].claims = vec![124..201],
            &["chunk 1", "\"tail\"", "\"ears\"", "200"],
        );
        refused(
            |i| i.chunks[0].edits[1].claims = vec![0..1, 250..260],
            &["chunk 1", "\"tail\"", "\"ears\"", "250"],
        );
        let mut apart = good();
        apart.chunks[0].edits[1].claims = vec![0..100, 124..200, 300..400];
        accepted(&apart);
    }

    #[test]
    fn a_piece_twice_in_one_chunk_is_refused() {
        refused(
            |i| i.chunks[0].edits[1].piece = "tail".into(),
            &["chunk 1", "\"tail\"", "twice"],
        );
    }

    #[test]
    fn data_lies_under_data() {
        for data in ["mods/0001.edit", "data/", "Data/0001.edit", "0001.edit"] {
            refused(
                |i| i.chunks[1].edits[0].data = data.into(),
                &["chunk 2", "\"tail\"", "`data`"],
            );
        }
        refused(
            |i| i.chunks[0].edits[1].data = "mods/0001-ears.edit".into(),
            &["chunk 1", "\"ears\"", "`data`"],
        );
    }

    #[test]
    fn two_chunks_sharing_bytes_of_a_file_are_refused() {
        refused(
            |i| i.chunks[1].offset = 5095,
            &["chunks 1 and 2", "packs.bin", "5095"],
        );
        refused(
            |i| i.chunks[0].offset = 6000,
            &["chunks 1 and 2", "packs.bin"],
        );
        let mut other_file = good();
        other_file.chunks[1].file = "data/other.bin".into();
        other_file.chunks[1].offset = 4096;
        accepted(&other_file);
    }

    #[test]
    fn a_data_path_used_twice_is_refused() {
        refused(
            |i| i.chunks[1].edits[0].data = "data/0001-ears.edit".into(),
            &["\"data/0001-ears.edit\"", "twice"],
        );
    }

    #[test]
    fn an_unknown_key_in_the_index_is_refused() {
        refused_text(
            &format!("format = 0\n{}", spec_text()),
            &["index.toml", "format"],
        );
        refused_text(
            &spec_text().replace("label = \"Tail\"", "label = \"Tail\"\ncolour = 1"),
            &["colour"],
        );
        refused_text(
            &spec_text().replace("decoded_size = 65536", "decoded_size = 65536\nhint = 1"),
            &["hint"],
        );
        refused_text(
            &spec_text().replace("size = 41", "size = 41\n  extra = 1"),
            &["extra"],
        );
        refused_text(
            &format!("{}[x]\na = 1\n", spec_text()),
            &["index.toml", "x"],
        );
    }

    #[test]
    fn a_missing_key_in_the_index_is_refused() {
        refused_text(
            &spec_text().replace("label = \"Tail\"\n", ""),
            &["index.toml", "label"],
        );
        // An edit without `hash` gives some of the three keys a hold leaves
        // out (section 7.4).
        refused_text(
            &spec_text().replace("  hash = ", "  # hash = "),
            &["chunk 1", "but not `hash`"],
        );
        refused_text(
            &spec_text().replace("  claims = ", "  # claims = "),
            &["index.toml", "claims"],
        );
    }

    #[test]
    fn a_hash_that_is_not_64_hex_digits_is_refused() {
        let original = hex(b"a synthetic decoded chunk");
        for bad in [
            original.to_uppercase(),
            original[1..].to_string(),
            format!("{original}0"),
            format!("g{}", &original[1..]),
        ] {
            refused_text(
                &spec_text().replace(&original, &bad),
                &["chunk 1", "`original`", "64"],
            );
        }
        let edit_hash = hex(b"a synthetic edit");
        refused_text(
            &spec_text().replace(&edit_hash, &edit_hash[..10]),
            &["chunk 1", "\"tail\"", "`hash`", "64"],
        );
    }

    #[test]
    fn the_refusals_of_an_edit_name_its_piece() {
        refused(
            |i| i.chunks[0].edits[1].size = 0,
            &["chunk 1", "\"ears\"", "`size`"],
        );
        refused(
            |i| i.chunks[0].edits[1].size = (256 << 20) + 1,
            &["chunk 1", "\"ears\"", "`size`"],
        );
        let ears_hash = super::hex(&hash(b"data/0001-ears.edit"));
        let text = good()
            .to_toml()
            .replace(&ears_hash, &ears_hash.to_uppercase());
        refused_text(&text, &["chunk 1", "\"ears\"", "`hash`"]);
    }

    #[test]
    fn a_file_or_data_path_over_255_bytes_is_refused() {
        refused(
            |i| i.chunks[1].file = "a".repeat(256),
            &["chunk 2", "`file`", "256", "255"],
        );
        refused(
            |i| i.chunks[1].edits[0].data = format!("data/{}", "a".repeat(251)),
            &["chunk 2", "\"tail\"", "`data`", "256", "255"],
        );
        let mut longest = good();
        longest.chunks[1].file = "a".repeat(255);
        longest.chunks[1].edits[0].data = format!("data/{}", "a".repeat(250));
        accepted(&longest);
    }

    #[test]
    fn labels_are_short_and_printable() {
        refused(
            |i| i.pieces[1].label = String::new(),
            &["\"ears\"", "label", "1 to 80"],
        );
        refused(
            |i| i.pieces[1].label = "é".repeat(81),
            &["\"ears\"", "label", "81", "1 to 80"],
        );
        refused(
            |i| i.pieces[1].label = "Ea\nrs".into(),
            &["\"ears\"", "label", "control"],
        );
        refused(
            |i| i.pieces[1].label = "Ea\u{7f}rs".into(),
            &["\"ears\"", "label", "control"],
        );
    }

    #[test]
    fn more_than_the_caps_is_refused() {
        // The spec's own piece makes it one more.
        let pieces = "[[piece]]\nname = \"p\"\nlabel = \"P\"\n".repeat(MAX_PIECES);
        refused_text(
            &format!("{pieces}{}", spec_text()),
            &["4097 pieces", "4096"],
        );
        assert!(counted(MAX_PIECES, MAX_CHUNKS, MAX_EDITS).is_ok());
        let refusal = counted(1, MAX_CHUNKS + 1, MAX_CHUNKS + 1).unwrap_err().0;
        assert!(
            refusal.contains("65535 chunks") && refusal.contains("65534"),
            "{refusal}"
        );
        let refusal = counted(1, 1, MAX_EDITS + 1).unwrap_err().0;
        assert!(
            refusal.contains("65535 edits") && refusal.contains("65534"),
            "{refusal}"
        );
    }

    #[test]
    fn an_index_over_16_mib_is_refused() {
        let text = format!("{}# {}\n", spec_text(), "a".repeat(16 << 20));
        refused_text(&text, &["index.toml", "16777216"]);
    }

    /// `good()` with the tail needing `names`.
    fn needing(names: &[&str]) -> Index {
        let mut index = good();
        index.pieces[0].needs = names.iter().map(|name| name.to_string()).collect();
        index
    }

    #[test]
    fn a_piece_says_what_it_needs_and_needs_nothing_is_left_out() {
        let index = needing(&["x-test", "x_test:2"]);
        accepted(&index);
        let text = index.to_toml();
        assert!(
            text.contains(
                "[[piece]]\nname = \"tail\"\nlabel = \"Tail\"\nneeds = [\"x-test\", \"x_test:2\"]\n"
            ),
            "{text}"
        );
        // The ears need nothing, and no `needs` is written for them.
        assert_eq!(text.matches("needs").count(), 1, "{text}");
        assert!(!good().to_toml().contains("needs"));
        // Every form a name may take, at both ends of the limits.
        let long = "A".repeat(200);
        let most: Vec<String> = (0..64).map(|n| format!("x-{n:02}")).collect();
        let most: Vec<&str> = most.iter().map(String::as_str).collect();
        for names in [
            vec!["a"],
            vec!["0", ":", "Z", "_", "z"],
            vec![long.as_str()],
            most,
        ] {
            accepted(&needing(&names));
        }
    }

    #[test]
    fn a_piece_s_needs_of_another_shape_are_refused() {
        let at = "The piece \"tail\" in this mod's index";
        // `to_toml` never writes an empty list, so it is written here.
        refused_text(
            &spec_text().replace("label = \"Tail\"", "label = \"Tail\"\nneeds = []"),
            &[at, "an empty `needs`", "leaves `needs` out"],
        );
        for name in ["x test", "", "x/test", "é", "x.test"] {
            refused(
                |i| *i = needing(&[name]),
                &[at, &format!("{name:?}"), "not a capability name"],
            );
        }
        let long = "a".repeat(201);
        refused(
            |i| *i = needing(&[&long]),
            &[at, "201 characters", "1 to 200"],
        );
        refused(
            |i| *i = needing(&["x-b", "x-a"]),
            &[at, "\"x-a\" after \"x-b\"", "ascending order"],
        );
        refused(|i| *i = needing(&["x-a", "x-a"]), &[at, "\"x-a\" twice"]);
        let many: Vec<String> = (0..65).map(|n| format!("x-{n:02}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        refused(|i| *i = needing(&many), &[at, "65 names", "at most 64"]);
        refused_text(
            &spec_text().replace("label = \"Tail\"", "label = \"Tail\"\nneeds = \"x-test\""),
            &["index.toml"],
        );
    }

    /// `good()` with its first chunk (65536 bytes decoded) grown to 70000,
    /// the tail, which needs `grow`, claiming bytes 65000 to the end.
    fn grown() -> Index {
        let mut index = needing(&["grow"]);
        let chunk = &mut index.chunks[0];
        chunk.grown_size = Some(70_000);
        chunk.edits[0].claims = vec![100..124, 200..300, 65_000..70_000];
        index
    }

    #[test]
    fn a_chunk_may_grow_and_grown_size_is_written_only_when_given() {
        let index = grown();
        accepted(&index);
        let text = index.to_toml();
        assert!(
            text.contains("decoded_size = 65536\ngrown_size = 70000\ndecoding = \"zlib\"\n"),
            "{text}"
        );
        assert_eq!(text.matches("grown_size").count(), 1, "{text}");
        assert!(!good().to_toml().contains("grown_size"));
        assert!(!spec_text().contains("grown_size"));
        assert_eq!(
            Index::parse(&spec_text()).unwrap().chunks[0].grown_size,
            None
        );

        let chunk = &index.chunks[0];
        assert_eq!((chunk.decoded_size, chunk.edited_size()), (65_536, 70_000));
        assert_eq!(chunk.growing_edit(), Some(0));
        assert!(chunk.edits[0].grows(chunk) && !chunk.edits[1].grows(chunk));
        let plain = &good().chunks[0];
        assert_eq!((plain.edited_size(), plain.growing_edit()), (65_536, None));

        // The tail's claim may start anywhere at or below `decoded_size`, and
        // a claim of the whole grown chunk is one claim.
        for claims in [vec![65_536..70_000], vec![0..100, 300..70_000]] {
            let mut index = grown();
            index.chunks[0].edits[0].claims = claims;
            index.chunks[0].edits.truncate(1);
            index.pieces.truncate(1);
            accepted(&index);
        }
        // A BCPack chunk grows by whole blocks, to at most 128 MiB.
        let mut bcpack = needing(&["grow"]);
        bcpack.chunks[0].edits[0].claims = vec![100..124, 200..300];
        bcpack.chunks[1].grown_size = Some(4112);
        bcpack.chunks[1].edits[0].claims = vec![0..4112];
        accepted(&bcpack);
        bcpack.chunks[1].grown_size = Some(MAX_BCPACK_CHUNK);
        bcpack.chunks[1].edits[0].claims = vec![0..MAX_BCPACK_CHUNK];
        accepted(&bcpack);
        // At most 256 MiB.
        let mut largest = grown();
        largest.chunks[0].grown_size = Some(256 << 20);
        largest.chunks[0].edits[0].claims = vec![100..124, 200..300, 65_000..256 << 20];
        accepted(&largest);
    }

    #[test]
    fn a_grown_size_of_another_size_is_refused() {
        let with = |size: i64| {
            grown()
                .to_toml()
                .replace("grown_size = 70000", &format!("grown_size = {size}"))
        };
        refused_text(
            &with(65_536),
            &[
                "chunk 1",
                "`grown_size` as 65536",
                "a `grown_size` more than its `decoded_size`",
            ],
        );
        refused_text(&with(1000), &["chunk 1", "more than its `decoded_size`"]);
        for size in [0, -1, (256 << 20) + 1] {
            refused_text(
                &with(size),
                &[
                    "chunk 1",
                    &format!("`grown_size` as {size}"),
                    "from 1 to 268435456",
                ],
            );
        }
        refused_text(
            &grown()
                .to_toml()
                .replace("grown_size = 70000", "grown_size = 70000.0"),
            &["index.toml", "grown_size"],
        );
        let bcpack = |size: u32| {
            let mut index = needing(&["grow"]);
            index.chunks[0].edits[0].claims = vec![100..124, 200..300];
            index.chunks[1].grown_size = Some(size);
            index.chunks[1].edits[0].claims = vec![0..size];
            index.to_toml()
        };
        refused_text(
            &bcpack(4104),
            &[
                "chunk 2",
                "`grown_size` as 4104",
                "not a whole number of",
                "16-byte blocks",
            ],
        );
        refused_text(
            &bcpack(MAX_BCPACK_CHUNK + 16),
            &[
                "chunk 2",
                "`grown_size` as 134217744",
                "grows to at most 134217728",
            ],
        );
    }

    #[test]
    fn the_edit_that_grows_claims_every_new_byte() {
        let claims = |claims: Vec<Claim>| {
            let mut index = grown();
            index.chunks[0].edits[0].claims = claims;
            index.to_toml()
        };
        let partial = "claims a byte at or past the chunk's `decoded_size` but not every byte \
                       from `decoded_size` to `grown_size`, 65536 to 70000";
        for tail in [
            vec![65_000..69_999],
            vec![65_000..65_537],
            vec![65_537..70_000],
            vec![65_000..66_000, 66_001..70_000],
        ] {
            let mut all = vec![100..124, 200..300];
            all.extend(tail);
            refused_text(&claims(all), &["chunk 1", "\"tail\"", partial]);
        }
        refused_text(
            &claims(vec![100..124, 200..300, 65_000..70_001]),
            &[
                "chunk 1",
                "\"tail\"",
                "ends at byte 70001, past the chunk's `grown_size` of 70000",
            ],
        );
        // Without `grown_size`, a claim past `decoded_size` is refused as
        // before.
        refused(
            |i| i.chunks[0].edits[0].claims = vec![100..124, 200..300, 65_000..65_537],
            &["chunk 1", "past the chunk's `decoded_size` of 65536"],
        );
    }

    #[test]
    fn a_chunk_that_grows_has_exactly_one_edit_that_grows_it() {
        let mut two = grown();
        two.pieces[1].needs = vec!["grow".into()];
        two.chunks[0].edits[1].claims = vec![124..200, 65_536..70_000];
        refused_text(
            &two.to_toml(),
            &["chunk 1", "two edits that grow it", "\"tail\"", "\"ears\""],
        );
        let mut none = needing(&["grow"]);
        none.chunks[0].grown_size = Some(70_000);
        refused_text(
            &none.to_toml(),
            &[
                "chunk 1",
                "no edit claims a byte at or past its `decoded_size` of 65536",
            ],
        );
    }

    #[test]
    fn a_piece_that_grows_a_chunk_needs_grow() {
        let mut index = grown();
        index.pieces[0].needs = vec!["x-test".into()];
        refused_text(
            &index.to_toml(),
            &[
                "chunk 1",
                "the piece \"tail\"",
                "which does not list \"grow\" in its `needs`",
            ],
        );
        index.pieces[0].needs.clear();
        refused_text(
            &index.to_toml(),
            &["which does not list \"grow\" in its `needs`"],
        );
        // A piece may need `grow` with other names.
        index.pieces[0].needs = vec!["grow".into(), "x-test".into()];
        accepted(&index);
    }

    /// `good()` with a third chunk appended to `packs.bin`, which was 100,000
    /// bytes long where the mod was made: 64 bytes from its end, all claimed
    /// by the tail, which needs `append`.
    fn appended() -> Index {
        let mut index = needing(&["append"]);
        index.chunks.push(Chunk {
            file: "packs.bin".into(),
            file_size: 100_000,
            offset: 100_000,
            source_size: 64,
            decoded_size: 64,
            decoding: Decoding::Stored,
            grown_size: None,
            made: None,
            source: Source::Appended { after: 100_000 },
            edits: vec![edit("tail", &[0..64], "data/0003-tail.edit")],
        });
        index
    }

    #[test]
    fn a_chunk_may_lie_past_the_end_of_its_file() {
        let index = appended();
        accepted(&index);
        let text = index.to_toml();
        assert!(
            text.contains(
                "offset = 100000\nsource_size = 64\ndecoded_size = 64\ndecoding = \"stored\"\n\
                 appended = true\nafter = 100000\n\n  [[chunk.edit]]"
            ),
            "{text}"
        );
        // `appended` and `after` only for the appended chunk, and `original`
        // only for the other two.
        assert_eq!(text.matches("appended").count(), 1, "{text}");
        assert_eq!(text.matches("after").count(), 1, "{text}");
        assert_eq!(text.matches("original").count(), 2, "{text}");
        let plain = good().to_toml();
        assert!(!plain.contains("appended") && !plain.contains("after"));
        assert_eq!(
            Index::parse(&spec_text()).unwrap().chunks[0].source,
            Source::Game {
                original: hash(b"a synthetic decoded chunk")
            }
        );

        // Anywhere at or past its `after`, which may be 0, so long as it ends
        // within the limit of a file's length.
        let last = i64::MAX as u64 - 64;
        let at = |after: u64, offset: u64| {
            let mut index = appended();
            let chunk = &mut index.chunks[2];
            chunk.file = "data/new.bin".into();
            (chunk.file_size, chunk.offset) = (after, offset);
            chunk.source = Source::Appended { after };
            index
        };
        for (after, offset) in [(0, 0), (0, 5), (7, 7), (last, last), (0, last)] {
            accepted(&at(after, offset));
        }
        for (after, offset) in [(last + 1, last + 1), (0, i64::MAX as u64)] {
            refused_text(
                &at(after, offset).to_toml(),
                &[
                    "In this mod's index, chunk 3",
                    "an appended chunk whose `offset` plus `source_size` is more than \
                     9223372036854775807",
                    &format!("end at byte {}", offset + 64),
                ],
            );
        }
        // The piece may need other names beside `append`.
        let mut index = appended();
        index.pieces[0].needs = vec!["append".into(), "grow".into()];
        accepted(&index);
    }

    #[test]
    fn a_mod_gives_one_length_for_each_file() {
        // A second appended chunk of `packs.bin`, 100,000 bytes further on.
        let second = |after: u64| {
            let mut index = appended();
            index.chunks.push(Chunk {
                offset: 200_000,
                file_size: after,
                source: Source::Appended { after },
                edits: vec![edit("tail", &[0..64], "data/0004-tail.edit")],
                ..index.chunks[2].clone()
            });
            index
        };
        accepted(&second(100_000));
        refused_text(
            &second(150_000).to_toml(),
            &[
                "In this mod's index, chunks 3 and 4",
                "two appended chunks of one file with different `after`",
                "100000",
                "150000",
                "\"packs.bin\"",
            ],
        );
        // Of another file, another length.
        let mut other = second(150_000);
        other.chunks[3].file = "data/new.bin".into();
        accepted(&other);

        // A chunk of the same file that is not appended reads up to byte
        // 7096, so the file was at least that long.
        let after = |after: u64| {
            let mut index = appended();
            index.chunks[2].file_size = after;
            index.chunks[2].source = Source::Appended { after };
            index
        };
        accepted(&after(7096));
        refused_text(
            &after(7095).to_toml(),
            &[
                "In this mod's index, chunk 2",
                "a chunk that is not appended reading past the `after` of an appended chunk of the \
                 same file",
                "7096",
                "chunk 3",
                "7095",
            ],
        );
        let mut other = after(7095);
        other.chunks[2].file = "data/new.bin".into();
        accepted(&other);
    }

    #[test]
    fn an_appended_chunk_of_another_shape_is_refused() {
        let at = "In this mod's index, chunk 3";
        let text = appended().to_toml();
        let with = |from: &str, to: &str| {
            assert!(text.contains(from), "{from:?} is in {text}");
            text.replacen(from, to, 1)
        };
        fn refused_from(change: impl FnOnce(&mut Index), words: &[&str]) {
            let mut index = appended();
            change(&mut index);
            refused_text(&index.to_toml(), words);
        }
        refused_text(
            &with("appended = true", "appended = false"),
            &[at, "`appended = false`", "the key is there only to say yes"],
        );
        refused_text(
            &with("appended = true\n", ""),
            &[at, "`after` without `appended = true`"],
        );
        refused_text(
            &with("after = 100000\n", ""),
            &[at, "`appended = true` without `after`"],
        );
        refused_text(
            &with(
                "after = 100000\n",
                &format!("after = 100000\noriginal = \"{}\"\n", hex(b"other")),
            ),
            &[at, "an appended chunk that gives `original`"],
        );
        refused_text(
            &with(
                "decoded_size = 64\n",
                "decoded_size = 64\ngrown_size = 128\n",
            ),
            &[at, "an appended chunk that gives `grown_size`"],
        );
        refused_from(
            |i| i.chunks[2].decoding = Decoding::Zlib,
            &[
                at,
                "an appended chunk with a `decoding` other than \"stored\"",
                "\"zlib\"",
            ],
        );
        refused_from(
            |i| i.chunks[2].offset = 99_999,
            &[
                at,
                "an appended chunk with an `offset` below its `after`",
                "99999",
                "100000",
            ],
        );
        refused_from(
            |i| i.chunks[2].file_size = 100_001,
            &[
                at,
                "an appended chunk with a `file_size` other than its `after`",
                "100001",
                "100000",
            ],
        );
        refused_from(
            |i| {
                i.pieces[1].needs = vec!["append".into()];
                i.chunks[2].edits[0].claims = vec![0..32];
                i.chunks[2]
                    .edits
                    .push(edit("ears", &[32..64], "data/0003-ears.edit"));
            },
            &[
                at,
                "an appended chunk with two edits or more",
                "\"tail\"",
                "\"ears\"",
            ],
        );
        for claims in [vec![0..63], vec![1..64], vec![0..10, 20..64]] {
            refused_from(
                |i| i.chunks[2].edits[0].claims = claims.clone(),
                &[at, "whose edit does not claim the whole chunk", "[0, 64]"],
            );
        }
        for needs in [vec![], vec!["grow".to_string(), "x-test".to_string()]] {
            refused_from(
                |i| i.pieces[0].needs = needs.clone(),
                &[
                    at,
                    "the piece \"tail\"",
                    "which does not list \"append\" in its `needs`",
                ],
            );
        }
        // Keys of another type or range.
        refused_text(
            &with("appended = true", "appended = 1"),
            &["index.toml", "appended"],
        );
        refused_text(
            &with("after = 100000", "after = -1"),
            &[at, "`after` as -1", "from 0 to 9223372036854775807"],
        );
        // `after` past its range.
        refused_text(
            &with("after = 100000", "after = -5"),
            &[at, "`after` as -5", "from 0 to 9223372036854775807"],
        );
        // A chunk that is not appended still gives `original`.
        let original = format!("original = \"{}\"\n", hex(b"a synthetic decoded chunk"));
        refused_text(
            &spec_text().replace(&original, ""),
            &[
                "chunk 1",
                "no `original`",
                "every chunk that is not appended",
            ],
        );
    }

    /// The name an extension of this mod's game gives the word `word`.
    fn extension(word: &str) -> String {
        format!("title:{}:{word}", crate::manifest::GAME)
    }

    /// `good()` with its second chunk decoded as the extension's name
    /// `name`, and `tail`, its one piece there, needing that name.
    fn extended(name: &str) -> Index {
        let mut index = needing(&[name]);
        index.chunks[1].decoding = Decoding::Extension(name.into());
        index
    }

    #[test]
    fn a_chunk_may_be_decoded_as_an_extension_of_the_mod_s_game_names() {
        let name = extension("a-1");
        let index = extended(&name);
        accepted(&index);
        assert!(
            index
                .to_toml()
                .contains(&format!("decoded_size = 4096\ndecoding = \"{name}\"\n")),
            "{}",
            index.to_toml()
        );
        let decoding = &index.chunks[1].decoding;
        assert_eq!(decoding.extension(), Some(name.as_str()));
        assert_eq!(decoding.to_string(), name);
        for core in [
            Decoding::Stored,
            Decoding::Zlib,
            Decoding::Bcpack(7),
            Decoding::ZlibBcpack(1),
        ] {
            assert_eq!(core.extension(), None);
        }
        // A word of 1 to 40 lower-case letters, digits and `-`.
        for word in ["a", "0", "-", "x-example", "0-z9", &"z".repeat(40)] {
            accepted(&extended(&extension(word)));
        }
        // A stored chunk's two sizes are the same; an extension's need not
        // be, and it names no BCPack block size.
        let mut sizes = extended(&name);
        (sizes.chunks[1].source_size, sizes.chunks[1].decoded_size) = (2000, 4099);
        sizes.chunks[1].edits[0].claims = vec![0..4099];
        accepted(&sizes);
    }

    #[test]
    fn an_extension_s_name_outside_its_grammar_is_refused() {
        let game = crate::manifest::GAME;
        let cases: Vec<(String, Vec<String>)> = vec![
            (
                "title:0000FFFF:a-1".into(),
                vec![
                    "the game \"0000FFFF\"".into(),
                    format!("this mod is for the game {game}"),
                ],
            ),
            (
                format!("title:{}:a-1", game.to_lowercase()),
                vec![format!("the game \"{}\"", game.to_lowercase())],
            ),
            (extension(""), vec!["1 to 40 characters".into()]),
            (
                extension(&"z".repeat(41)),
                vec![
                    format!("\"{}\"", "z".repeat(41)),
                    "1 to 40 characters".into(),
                ],
            ),
            (
                extension("A-1"),
                vec!["\"A-1\"".into(), "lower-case ASCII letter".into()],
            ),
            (
                extension("a_1"),
                vec!["\"a_1\"".into(), "lower-case ASCII letter".into()],
            ),
            (extension("a:b"), vec!["4 parts".into(), "three".into()]),
            (
                format!("title:{game}"),
                vec!["2 parts".into(), "three".into()],
            ),
        ];
        for (name, words) in cases {
            let mut words: Vec<&str> = words.iter().map(String::as_str).collect();
            let shown = format!("{name:?}");
            words.extend(["In this mod's index, chunk 2", "`decoding` as", &shown]);
            refused_text(&extended(&name).to_toml(), &words);
        }
        // A core name not spelled as section 9 spells it is refused as
        // before, and the sentence names the extension's form too.
        refused_text(
            &spec_text().replace("\"zlib\"", "\"Title:x\""),
            &["`decoding` as \"Title:x\"", "\"title:<game>:<word>\""],
        );
    }

    #[test]
    fn every_piece_with_an_edit_in_an_extension_s_chunk_lists_its_name() {
        let name = extension("a-1");
        let mut index = extended(&name);
        index.pieces[0].needs.clear();
        let refusal = |index: &Index| Index::parse(&index.to_toml()).unwrap_err().0;
        let words = |piece: &str| {
            vec![
                "In this mod's index, chunk 2".to_owned(),
                format!("the piece \"{piece}\""),
                format!("does not list \"{name}\" in its `needs`"),
            ]
        };
        let says = |refusal: String, words: Vec<String>| {
            for word in words {
                assert!(refusal.contains(&word), "{refusal:?} does not say {word:?}");
            }
        };
        says(refusal(&index), words("tail"));
        // Another name of the same extension is not this one.
        index.pieces[0].needs = vec![extension("a-2")];
        says(refusal(&index), words("tail"));

        // Each piece with an edit there lists it: `ears` too, once it has one.
        let mut both = extended(&name);
        both.chunks[1].edits[0].claims = vec![0..2048];
        both.chunks[1]
            .edits
            .push(edit("ears", &[2048..4096], "data/0002-ears.edit"));
        says(refusal(&both), words("ears"));
        both.pieces[1].needs = vec![name.clone()];
        accepted(&both);
        // A piece may list it with other names.
        both.pieces[0].needs = vec!["grow".into(), name.clone(), "x-test".into()];
        accepted(&both);
    }

    #[test]
    fn an_appended_chunk_is_never_decoded_as_an_extension_s_name() {
        let name = extension("a-1");
        let mut index = appended();
        index.pieces[0].needs = vec!["append".into(), name.clone()];
        accepted(&index);
        index.chunks[2].decoding = Decoding::Extension(name.clone());
        refused_text(
            &index.to_toml(),
            &[
                "In this mod's index, chunk 3",
                "an appended chunk with a `decoding` other than \"stored\"",
                &format!("\"{name}\""),
            ],
        );
    }

    /// `good()` with its second chunk shared: `tail` edits bytes 0 to 2047,
    /// and `ears`, whose edit is in the first chunk, holds bytes 2048 to
    /// 4095 there, changing none.
    fn holding() -> Index {
        let mut index = good();
        let chunk = &mut index.chunks[1];
        chunk.edits[0].claims = vec![0..2048];
        chunk.edits.push(EditRef::hold("ears", vec![2048..4096]));
        index
    }

    #[test]
    fn an_edit_entry_with_claims_and_no_data_is_a_hold() {
        let index = holding();
        accepted(&index);
        let chunk = &index.chunks[1];
        assert!(!chunk.edits[0].holds() && chunk.edits[1].holds());
        assert!(
            good()
                .chunks
                .iter()
                .flat_map(|chunk| &chunk.edits)
                .all(|edit| !edit.holds())
        );
        // A hold is written as its piece and its claims, and nothing else.
        let text = index.to_toml();
        assert!(
            text.ends_with("\n  [[chunk.edit]]\n  piece = \"ears\"\n  claims = [[2048, 2048]]\n"),
            "{text}"
        );
        assert_eq!(text.matches("data = ").count(), 3, "{text}");
        // Two holds name no entry, so they never name the same one.
        let mut two = holding();
        let mut third = two.chunks[1].clone();
        third.offset = 7096;
        third.source = Source::Game {
            original: hash(b"chunk three"),
        };
        third.edits = vec![
            edit("tail", &[0..100], "data/0003-tail.edit"),
            EditRef::hold("ears", vec![100..200]),
        ];
        two.chunks.push(third);
        accepted(&two);
    }

    #[test]
    fn an_edit_entry_with_some_of_data_size_and_hash_is_refused() {
        let text = spec_text();
        let data = "  data = \"data/0056-tail.edit\"\n";
        let size = "  size = 41\n";
        let hash = format!("  hash = \"{}\"\n", hex(b"a synthetic edit"));
        let without = |keys: &[&str]| {
            keys.iter().fold(text.clone(), |text, key| {
                assert!(text.contains(key), "{key:?}");
                text.replace(key, "")
            })
        };
        let at = "In this mod's index, chunk 1, the edit of the piece \"tail\",";
        let rule = "an edit gives all three of `data`, `size` and `hash`, and a hold none of them";
        for (keys, words) in [
            (
                vec![hash.as_str()],
                "gives `data` and `size` but not `hash`",
            ),
            (vec![size], "gives `data` and `hash` but not `size`"),
            (vec![data], "gives `size` and `hash` but not `data`"),
            (
                vec![size, hash.as_str()],
                "gives `data` but not `size` and `hash`",
            ),
            (
                vec![data, hash.as_str()],
                "gives `size` but not `data` and `hash`",
            ),
            (vec![data, size], "gives `hash` but not `data` and `size`"),
        ] {
            refused_text(&without(&keys), &[at, words, rule]);
        }
        // With none of the three it is a hold: here the one piece's only
        // edit, so the piece changes nothing.
        refused_text(
            &without(&[data, size, hash.as_str()]),
            &["the piece \"tail\"", "every edit of it is a hold"],
        );
    }

    #[test]
    fn a_hold_on_an_appended_chunk_is_refused() {
        let mut index = appended();
        index.chunks[2].edits[0] = EditRef::hold("tail", vec![0..64]);
        refused_text(
            &index.to_toml(),
            &[
                "In this mod's index, chunk 3",
                "is an appended chunk whose one edit, of the piece \"tail\", is a hold",
                "nothing of the game is there to hold",
            ],
        );
    }

    #[test]
    fn a_hold_never_grows_a_chunk() {
        // `ears` gets an edit in the second chunk, so it keeps one when its
        // edit in the first is a hold.
        let grown_with_ears = || {
            let mut index = grown();
            index.chunks[1].edits[0].claims = vec![0..2048];
            index.chunks[1]
                .edits
                .push(edit("ears", &[2048..4096], "data/0002-ears.edit"));
            index
        };
        // Below `decoded_size`, a hold in a chunk that grows is as any.
        let mut index = grown_with_ears();
        index.chunks[0].edits[1] = EditRef::hold("ears", vec![124..200]);
        accepted(&index);
        assert_eq!(index.chunks[0].growing_edit(), Some(0));
        // At or past it, refused, even when it claims every new byte.
        for claims in [
            vec![124..200, 65_536..70_000],
            vec![124..200, 69_999..70_000],
        ] {
            let mut index = grown_with_ears();
            index.chunks[0].edits[1] = EditRef::hold("ears", claims);
            refused_text(
                &index.to_toml(),
                &[
                    "In this mod's index, chunk 1, the edit of the piece \"ears\",",
                    "is a hold that claims a byte at or past the chunk's `decoded_size` of 65536",
                    "a hold has no data, so it never grows a chunk",
                ],
            );
        }
        // So is the hold of the piece that needs `grow`, in place of its edit.
        let mut index = grown();
        let claims = index.chunks[0].edits[0].claims.clone();
        index.chunks[0].edits[0] = EditRef::hold("tail", claims);
        refused_text(
            &index.to_toml(),
            &[
                "the piece \"tail\"",
                "a hold has no data, so it never grows a chunk",
            ],
        );
    }

    #[test]
    fn a_hold_counts_when_no_two_pieces_claim_the_same_byte() {
        let mut index = holding();
        index.chunks[1].edits[1].claims = vec![2000..4096];
        refused_text(
            &index.to_toml(),
            &[
                "In this mod's index, chunk 2",
                "the pieces \"tail\" and \"ears\" both claiming bytes from byte 2000",
            ],
        );
        // Touching is not sharing.
        let mut index = holding();
        index.chunks[1].edits[1].claims = vec![2048..2049];
        accepted(&index);
    }

    #[test]
    fn a_piece_whose_every_edit_is_a_hold_is_refused() {
        let mut index = good();
        index.chunks[0].edits[1] = EditRef::hold("ears", vec![124..200]);
        refused_text(
            &index.to_toml(),
            &[
                "This mod's index lists the piece \"ears\"",
                "every edit of it is a hold",
                "every piece a mod lists has an edit with `data` in at least one chunk",
            ],
        );
    }

    #[test]
    fn a_chunk_an_extension_decodes_has_no_hold() {
        let name = extension("a-1");
        let mut index = extended(&name);
        index.chunks[1].edits[0].claims = vec![0..2048];
        index.chunks[1]
            .edits
            .push(EditRef::hold("ears", vec![2048..4096]));
        // Refused whether or not the piece lists the name: a hold is for the
        // game's bytes as the standard's own decodings give them.
        for needs in [vec![], vec![name.clone()]] {
            index.pieces[1].needs = needs;
            refused_text(
                &index.to_toml(),
                &[
                    "In this mod's index, chunk 2",
                    &format!("is decoded as \"{name}\""),
                    "a hold of the piece \"ears\"",
                    "a chunk whose decoding an extension names has no hold",
                ],
            );
        }
        // The same hold in a chunk the standard decodes is accepted.
        index.chunks[1].decoding = Decoding::ZlibBcpack(7);
        index.pieces[1].needs.clear();
        accepted(&index);
    }

    #[test]
    fn an_extension_s_chunk_decodes_to_at_most_256_mib() {
        let name = extension("a-1");
        let mut largest = extended(&name);
        let chunk = &mut largest.chunks[1];
        (chunk.file_size, chunk.decoded_size) = (1 << 30, 256 << 20);
        chunk.edits[0].claims = vec![0..256 << 20];
        accepted(&largest);
        largest.chunks[1].decoded_size = (256 << 20) + 1;
        refused_text(
            &largest.to_toml(),
            &["chunk 2", "`decoded_size`", "268435457", "268435456"],
        );
    }

    /// The `made` table of [`made()`]: the kind `kind`, the entry
    /// `data/0003-tail.made`, and two keys of its own, `rows = [1, 2, 3]`
    /// and `side = 8`.
    fn made_table(kind: &str) -> Made {
        let mut keys = toml::Table::new();
        keys.insert("side".into(), toml::Value::Integer(8));
        keys.insert(
            "rows".into(),
            toml::Value::Array(vec![1.into(), 2.into(), 3.into()]),
        );
        Made {
            kind: kind.into(),
            keys,
            data: Some(DataRef {
                data: "data/0003-tail.made".into(),
                size: 41,
                hash: hash(b"made"),
            }),
        }
    }

    /// [`appended()`] with its appended chunk, chunk 3, starting as the
    /// extension `x-made` of this mod's game makes it, and `tail` needing
    /// that name beside `append`.
    fn made() -> Index {
        let kind = extension("x-made");
        let mut index = appended();
        index.pieces[0].needs = vec!["append".into(), kind.clone()];
        index.chunks[2].made = Some(made_table(&kind));
        index
    }

    /// The text of [`made()`] with `from` replaced by `to`; `from` must be
    /// there.
    fn made_text(from: &str, to: &str) -> String {
        let text = made().to_toml();
        assert!(text.contains(from), "{from:?} is in {text}");
        text.replacen(from, to, 1)
    }

    #[test]
    fn an_appended_chunk_may_start_as_an_extension_makes_it() {
        let kind = extension("x-made");
        let index = made();
        accepted(&index);
        assert_eq!(index.chunks[2].made, Some(made_table(&kind)));
        assert_eq!(index.chunks[0].made, None);
        // One line after `after`: `kind`, the entry's three keys, then the
        // extension's own keys in the order of their bytes.
        let text = index.to_toml();
        let line = format!(
            "appended = true\nafter = 100000\nmade = {{ kind = \"{kind}\", data = \
             \"data/0003-tail.made\", size = 41, hash = \"{}\", rows = [1, 2, 3], side = 8 }}\n\n",
            hex(b"made")
        );
        assert!(text.contains(&line), "{text}");
        assert_eq!(text.matches("made =").count(), 1, "{text}");
        assert!(!good().to_toml().contains("made"));

        // Without an entry, and without keys of its own.
        let mut bare = made();
        bare.chunks[2].made.as_mut().unwrap().data = None;
        accepted(&bare);
        assert!(
            bare.to_toml().contains(&format!(
                "made = {{ kind = \"{kind}\", rows = [1, 2, 3], side = 8 }}\n"
            )),
            "{}",
            bare.to_toml()
        );
        bare.chunks[2].made.as_mut().unwrap().keys.clear();
        accepted(&bare);
        assert!(
            bare.to_toml()
                .contains(&format!("made = {{ kind = \"{kind}\" }}\n")),
            "{}",
            bare.to_toml()
        );

        // Sixteen keys, each value at the edge of what is allowed: any
        // integer, a text of 200 characters, a list of 0 to 16 integers.
        let mut most = made();
        let keys = &mut most.chunks[2].made.as_mut().unwrap().keys;
        keys.clear();
        let values: Vec<toml::Value> = vec![
            i64::MIN.into(),
            i64::MAX.into(),
            0.into(),
            "é\"\\ \u{1F98A}".repeat(40).into(),
            String::new().into(),
            toml::Value::Array(Vec::new()),
            toml::Value::Array((0..16).map(toml::Value::from).collect()),
            "plain".into(),
        ];
        for (n, value) in values.iter().cycle().take(16).enumerate() {
            keys.insert(format!("k{n:02}"), value.clone());
        }
        keys.insert(format!("a_-0{}", "z".repeat(36)), keys["k00"].clone());
        keys.remove("k15");
        accepted(&most);

        // An extension of the mod's game with any word, `x-` or not.
        let mut other = made();
        let kind = extension("made-2");
        other.pieces[0].needs = vec!["append".into(), kind.clone()];
        other.chunks[2].made.as_mut().unwrap().kind = kind;
        accepted(&other);
    }

    #[test]
    fn made_on_a_chunk_that_is_not_appended_is_refused() {
        let kind = extension("x-made");
        let mut index = needing(&[&kind]);
        let mut table = made_table(&kind);
        table.data = None;
        index.chunks[0].made = Some(table);
        refused_text(
            &index.to_toml(),
            &[
                "In this mod's index, chunk 1",
                "gives `made`, but is not appended",
                "only an appended chunk",
            ],
        );
    }

    #[test]
    fn a_made_kind_is_an_extension_s_name_its_piece_lists() {
        let kind = extension("x-made");
        let at = "In this mod's index, chunk 3";
        let quoted = format!("kind = \"{kind}\"");
        refused_text(
            &made_text(&format!("{quoted}, "), ""),
            &[at, "gives `made` without `kind`"],
        );
        refused_text(
            &made_text(&quoted, "kind = 5"),
            &[at, "`made.kind` as 5", "not text"],
        );
        refused_text(
            &made_text(&quoted, "kind = \"append\""),
            &[
                at,
                "`made.kind` as \"append\"",
                "is not an extension's name",
            ],
        );
        // The grammar of a decoding an extension names, with its sentences.
        let game = crate::manifest::GAME;
        for (name, words) in [
            ("title:0000FFFF:x-made".to_string(), "the game \"0000FFFF\""),
            (extension("X-Made"), "is not an extension's word"),
            (extension(&"z".repeat(41)), "is not an extension's word"),
            (extension(""), "is not an extension's word"),
            (format!("title:{game}:x-made:2"), "which has 4 parts"),
        ] {
            let mut index = made();
            index.pieces[0].needs = vec!["append".into(), name.clone()];
            index.chunks[2].made.as_mut().unwrap().kind = name.clone();
            refused_text(
                &index.to_toml(),
                &[at, &format!("`made.kind` as {name:?}"), words],
            );
        }
        // The piece with the chunk's edit lists the kind in its `needs`.
        for needs in [
            vec!["append".to_string()],
            vec!["append".into(), extension("x-other")],
        ] {
            let mut index = made();
            index.pieces[0].needs = needs;
            refused_text(
                &index.to_toml(),
                &[
                    at,
                    &format!("has `made` of the kind {kind:?}"),
                    "the piece \"tail\"",
                    &format!("does not list {kind:?} in its `needs`"),
                ],
            );
        }
        // Beside other names.
        let mut index = made();
        index.pieces[0].needs = vec!["append".into(), "grow".into(), kind, "x-test".into()];
        accepted(&index);
    }

    #[test]
    fn a_made_table_gives_all_of_data_size_and_hash_or_none() {
        let at = "In this mod's index, chunk 3, the `made` table,";
        let data = "data = \"data/0003-tail.made\", ";
        let size = "size = 41, ";
        let hash = format!("hash = \"{}\", ", hex(b"made"));
        let without = |keys: &[&str]| {
            keys.iter().fold(made().to_toml(), |text, key| {
                assert!(text.contains(key), "{key:?}");
                text.replace(key, "")
            })
        };
        let rule = "a `made` table gives all three of `data`, `size` and `hash`, or none of them";
        for (keys, words) in [
            (
                vec![hash.as_str()],
                "gives `data` and `size` but not `hash`",
            ),
            (vec![size], "gives `data` and `hash` but not `size`"),
            (vec![data], "gives `size` and `hash` but not `data`"),
            (
                vec![size, hash.as_str()],
                "gives `data` but not `size` and `hash`",
            ),
            (
                vec![data, hash.as_str()],
                "gives `size` but not `data` and `hash`",
            ),
            (vec![data, size], "gives `hash` but not `data` and `size`"),
        ] {
            refused_text(&without(&keys), &[at, words, rule]);
        }
        accepted(&Index::parse(&without(&[data, size, hash.as_str()])).unwrap());

        // Each read as an edit's: `size` within the limit of an edit's, the
        // entry under `data/`, the hash in hex, and no entry named twice.
        for (from, to, words) in [
            (size, "size = 268435457, ", "`size` as 268435457"),
            (size, "size = 0, ", "`size` as 0"),
            (size, "size = -1, ", "`size` as -1"),
        ] {
            refused_text(
                &made_text(from, to),
                &[at, words, "a whole number from 1 to 268435456"],
            );
        }
        refused_text(
            &made_text(data, "data = \"made/0003-tail.made\", "),
            &[
                at,
                "`data` as \"made/0003-tail.made\"",
                "lies under `data/`",
            ],
        );
        refused_text(
            &made_text(&hash, "hash = \"ABC\", "),
            &[at, "`hash` as \"ABC\"", "BLAKE3"],
        );
        for (from, to, words) in [
            (data, "data = 5, ", "`made.data` as 5, which is not text"),
            (
                size,
                "size = \"41\", ",
                "`made.size` as \"41\", which is not an integer",
            ),
            (
                hash.as_str(),
                "hash = 1, ",
                "`made.hash` as 1, which is not text",
            ),
        ] {
            refused_text(
                &made_text(from, to),
                &["In this mod's index, chunk 3 gives", words],
            );
        }
        refused_text(
            &made_text(data, "data = \"data/0001-tail.edit\", "),
            &["names the entry \"data/0001-tail.edit\" twice"],
        );
        // The largest `size` an edit may give is allowed.
        accepted(&Index::parse(&made_text(size, "size = 268435456, ")).unwrap());
    }

    #[test]
    fn a_made_table_s_own_keys_are_few_and_plain() {
        let at = "In this mod's index, chunk 3 gives";
        let rule = "an integer, a text of at most 200 characters, or a list of at most 16 integers";
        let side = "side = 8";
        for (to, words) in [
            ("side = 1.5".to_string(), "a float"),
            ("side = true".into(), "a boolean"),
            ("side = 1979-05-27".into(), "a date or time"),
            ("side = { a = 1 }".into(), "a table"),
            ("a.b = 1, side = 8".into(), "`made.a`"),
            ("side = [1, \"a\"]".into(), "a list that holds a text"),
            ("side = [1.5]".into(), "a list that holds a float"),
            ("side = [1, true]".into(), "a list that holds a boolean"),
            ("side = [[1]]".into(), "a list that holds a list"),
            (
                format!(
                    "side = [{}]",
                    (0..17)
                        .map(|n| n.to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                "a list of 17 items",
            ),
            (
                format!("side = \"{}\"", "é".repeat(201)),
                "a text of 201 characters",
            ),
        ] {
            refused_text(&made_text(side, &to), &[at, words, rule]);
        }
        // At most 16 keys of its own.
        let extra: String = (0..15).map(|n| format!("k{n:02} = 1, ")).collect();
        refused_text(
            &made_text("rows = ", &format!("{extra}rows = ")),
            &[at, "`made` 17 keys", "at most 16"],
        );
        accepted(&Index::parse(&made_text("rows = [1, 2, 3], ", &extra)).unwrap());
        // A key's name is 1 to 40 of `a`–`z`, `0`–`9`, `_` and `-`.
        for name in [
            "Side".to_string(),
            "\"s\u{e9}\"".into(),
            "\"s d\"".into(),
            "\"\"".into(),
            "z".repeat(41),
        ] {
            refused_text(
                &made_text(side, &format!("{name} = 8")),
                &[at, "the key", "1 to 40 characters"],
            );
        }
    }
}
