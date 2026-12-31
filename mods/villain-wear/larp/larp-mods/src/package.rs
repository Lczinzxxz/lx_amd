//! A whole mod file: the archive with its manifest, its index and the edits
//! the index lists, read and checked as one, and written by one packer.
//!
//! A mod file holds `mimetype`, `mod.toml`, `index.toml`, the edits its
//! index lists under `data/`, and optionally `icon.png`, `README.md` and
//! `LICENSE.txt`; nothing else. Every edit is there with the size and
//! BLAKE3 its index gives, and is a valid edit of its chunk inside its
//! piece's claims; a hold, which claims bytes and changes none, has no
//! entry. [`Builder`] writes files that keep these rules, and
//! reads each one back before it hands it over.

use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::index::{self, Chunk, DataRef, Decoding, EditRef, Index, Made, Piece, Source};
use crate::manifest::Manifest;
use crate::report::in_quotes;
use crate::zip::{self, Archive};
use crate::{Claim, Refusal, edit};

/// The largest mod file, in bytes: 4 GiB − 1, as format 0 has no ZIP64.
const MAX_FILE: u64 = u32::MAX as u64;
/// The most bytes of edits a mod holds in all.
const MAX_DATA: u64 = 1 << 30;
/// The largest decoded chunk, in bytes.
const MAX_CHUNK: usize = 256 << 20;
/// The most edits a file holds: an archive holds at most 65 534 entries,
/// three of them `mimetype`, `mod.toml` and `index.toml`.
const MAX_EDIT_ENTRIES: usize = 65_531;
/// The most bytes of a piece's name kept in its entries' names, so that a
/// name stays within the archive's 255 bytes.
const MAX_ENTRY_PART: usize = 200;
/// The names a mod may hold beside its edits.
const FIXED: [&str; 6] = [
    "mimetype",
    "mod.toml",
    "index.toml",
    "icon.png",
    "README.md",
    "LICENSE.txt",
];

/// A mod file, read whole and checked: its manifest and index parse, every
/// entry its index lists is there with the size and hash it gives and is a
/// valid edit, and it holds nothing else.
pub struct Mod {
    pub manifest: Manifest,
    pub index: Index,
    /// Keys of `mod.toml` this loader does not know.
    pub warnings: Vec<String>,
    /// The BLAKE3 of the whole file.
    pub file_hash: [u8; 32],
    archive: Archive,
}

impl fmt::Debug for Mod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mod")
            .field("manifest", &self.manifest)
            .field("index", &self.index)
            .field("warnings", &self.warnings)
            .field("file_hash", &self.file_hash)
            .finish_non_exhaustive()
    }
}

impl Mod {
    /// Reads and checks a whole mod file.
    pub fn read(bytes: Vec<u8>) -> Result<Mod, Refusal> {
        let file_hash = *blake3::hash(&bytes).as_bytes();
        let archive = Archive::read(bytes)?;
        let (manifest, warnings) = Manifest::parse(&toml_entry(&archive, "mod.toml")?)?;
        let index = Index::parse(&toml_entry(&archive, "index.toml")?)?;
        needs_listed(&manifest, &index)?;
        only_listed(&archive, &index)?;
        check_edits(&archive, &index)?;
        Ok(Mod {
            manifest,
            index,
            warnings,
            file_hash,
            archive,
        })
    }

    /// Reads and checks the mod file at `path`. It must be a regular file,
    /// and its size is checked, before anything is read.
    pub fn open(path: &Path) -> Result<Mod, Refusal> {
        // In quotation marks: a file's name is chosen by whoever made it.
        let shown = in_quotes(&path.display().to_string());
        let unreadable =
            |e: std::io::Error| Refusal::new(format!("The mod file {shown} cannot be read: {e}."));
        let metadata = std::fs::metadata(path).map_err(unreadable)?;
        if metadata.is_dir() {
            return Err(Refusal::new(format!(
                "{shown} is a folder, not a mod file; choose the .larp file itself."
            )));
        }
        // Reading a pipe or a device may never end.
        if !metadata.is_file() {
            return Err(Refusal::new(format!(
                "{shown} is not a regular file (it may be a pipe or a device), so it is not a mod \
                 file."
            )));
        }
        let too_large = |size: u64| {
            Refusal::new(format!(
                "The file {shown} is {size} bytes; a mod file is smaller than 4 GiB."
            ))
        };
        if metadata.len() > MAX_FILE {
            return Err(too_large(metadata.len()));
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        File::open(path)
            .and_then(|file| file.take(MAX_FILE + 1).read_to_end(&mut bytes))
            .map_err(unreadable)?;
        // The file may have grown since its size was read.
        if bytes.len() as u64 > MAX_FILE {
            return Err(too_large(bytes.len() as u64));
        }
        Mod::read(bytes)
    }

    /// The bytes of the edit `edit` of the chunk `chunk`, both counted from
    /// 0 as in [`Mod::index`]. Every edit was checked when the mod was read.
    ///
    /// Panics if there is no such edit, or if it is a hold, which has no
    /// bytes ([`EditRef::holds`]).
    pub fn edit(&self, chunk: usize, edit: usize) -> Vec<u8> {
        let edit = &self.index.chunks[chunk].edits[edit];
        assert!(!edit.holds(), "a hold has no bytes");
        let data = &edit.data;
        self.archive
            .get(data)
            .expect("every edit was read when the mod was checked")
    }

    /// The chunk of this mod's index at `offset` of the file whose key is
    /// `file` (as [`index::normalise`] gives it), if there is one: at most
    /// one chunk of a file starts at an offset, as no two share a byte. For
    /// a [`Patch`](crate::resolve::Patch), they are the file it is listed
    /// under and its `offset`, so a loader finds the chunk in the mod of a
    /// used edit without walking the index itself.
    pub fn chunk_at(&self, file: &str, offset: u64) -> Option<&Chunk> {
        self.index
            .chunks
            .iter()
            .find(|chunk| chunk.file == file && chunk.offset == offset)
    }

    /// The bytes of the entry the `made` table of `chunk`, a chunk of this
    /// mod's index, names, inflated: `None` when the chunk has no `made`
    /// table, or one that names no entry. Its size and BLAKE3 are checked
    /// as an edit's are (they were when the mod was read, and are again
    /// here); it must be one zlib stream, complete, with nothing after it,
    /// that inflates to at most [`MAX_MADE_DATA`](index::MAX_MADE_DATA)
    /// bytes. Only a loader that has the table's `kind` asks for it: this
    /// crate never inflates it itself, and what the bytes mean is the
    /// extension's.
    ///
    /// Where: in that extension's [`Extension::accept`](crate::check::Extension::accept),
    /// which runs when the mod is read, before the check and never during
    /// play (standard, section 7.5). A refusal here, or of the table by the
    /// extension, is then the extension's refusal, and the mod file is
    /// treated as one that does not open. Later, when the bytes are made
    /// for a [`Patch`](crate::resolve::Patch), [`Mod::chunk_at`] finds the
    /// patch's chunk in this mod.
    pub fn made_data(&self, chunk: &Chunk) -> Result<Option<Vec<u8>>, Refusal> {
        let Some(data) = chunk.made.as_ref().and_then(|made| made.data.as_ref()) else {
            return Ok(None);
        };
        let at = made_at(chunk);
        let stream = made_entry(&self.archive, &at, data)?;
        if *blake3::hash(&stream).as_bytes() != data.hash {
            return Err(Refusal::new(format!(
                "The entry {:?} in this mod, which the `made` table of {at} names, does not match \
                 the hash its index gives, so it is damaged; get the mod again.",
                data.data
            )));
        }
        match edit::inflate(&stream, index::MAX_MADE_DATA) {
            Some(bytes) => Ok(Some(bytes)),
            None => Err(Refusal::new(format!(
                "The entry {:?} in this mod, which the `made` table of {at} names, is damaged or \
                 cut short, or is not one zlib stream, or unpacks to more than {} bytes.",
                data.data,
                index::MAX_MADE_DATA
            ))),
        }
    }
}

/// The text of `mod.toml` or `index.toml`, its size checked before it is
/// read.
fn toml_entry(archive: &Archive, name: &str) -> Result<String, Refusal> {
    let size = archive.size(name).ok_or_else(|| {
        Refusal::new(format!(
            "This file holds no {name}, so it is not a mod; every mod has a mod.toml and an \
             index.toml beside its mimetype."
        ))
    })?;
    if size > crate::MAX_TOML as u64 {
        return Err(Refusal::new(format!(
            "This mod's {name} is {size} bytes; at most {} are allowed.",
            crate::MAX_TOML
        )));
    }
    String::from_utf8(archive.get(name)?).map_err(|_| {
        Refusal::new(format!(
            "This mod's {name} is not UTF-8 text, so it cannot be read."
        ))
    })
}

/// Checks that the manifest's `needs` is exactly the names the pieces need:
/// a loader that knows nothing of a piece's `needs` reads only the
/// manifest's, and refuses the mod whole for any name in it.
fn needs_listed(manifest: &Manifest, index: &Index) -> Result<(), Refusal> {
    for piece in &index.pieces {
        if let Some(need) = piece
            .needs
            .iter()
            .find(|need| manifest.needs.binary_search(need).is_err())
        {
            return Err(Refusal::new(format!(
                "The piece {:?} in this mod's index needs {need:?}, but mod.toml does not list it \
                 in `needs`; mod.toml lists every name its pieces need, so that a loader that \
                 knows nothing of a piece's `needs` refuses the mod whole.",
                crate::shown(&piece.name)
            )));
        }
    }
    let needed: BTreeSet<&String> = index.pieces.iter().flat_map(|piece| &piece.needs).collect();
    if let Some(need) = manifest.needs.iter().find(|need| !needed.contains(need)) {
        return Err(Refusal::new(format!(
            "This mod needs {need:?} by its mod.toml, but no piece of its index needs it; \
             `needs` in mod.toml lists exactly the names its pieces need."
        )));
    }
    Ok(())
}

/// Checks that the archive holds nothing but the fixed names and the
/// entries the index lists.
fn only_listed(archive: &Archive, index: &Index) -> Result<(), Refusal> {
    let listed: HashSet<&str> = entry_refs(index)
        .map(|edit| edit.data.as_str())
        .chain(made_refs(index).map(|(_, data)| data.data.as_str()))
        .collect();
    match archive
        .names()
        .find(|name| !FIXED.contains(name) && !listed.contains(name))
    {
        Some(name) => Err(Refusal::new(format!(
            "This mod holds {:?}, which its index does not list; a mod holds only {}, and the \
             edits its index lists.",
            crate::shown(name),
            FIXED.join(", ")
        ))),
        None => Ok(()),
    }
}

/// Checks every edit the index lists: in all at most [`MAX_DATA`] bytes,
/// each there with its size and hash, and valid for its chunk's edited size
/// and its claims. Every size is checked before any edit is read; a chunk's
/// `grown_size` was checked when the index was read. The entry of each
/// `made` table counts in the sum, and is there with its size and hash; it
/// is not an edit, and is not inflated here (see [`Mod::made_data`]).
fn check_edits(archive: &Archive, index: &Index) -> Result<(), Refusal> {
    let total: u64 = entry_refs(index)
        .map(|edit| edit.size)
        .chain(made_refs(index).map(|(_, data)| data.size))
        .sum();
    if total > MAX_DATA {
        return Err(Refusal::new(format!(
            "This mod's index lists {total} bytes of edits in all; a mod holds at most 1 GiB of them."
        )));
    }
    for (chunk, data) in made_refs(index) {
        let at = made_at(chunk);
        let bytes = made_entry(archive, &at, data)?;
        if *blake3::hash(&bytes).as_bytes() != data.hash {
            return Err(Refusal::new(format!(
                "The entry {:?} in this mod, which the `made` table of {at} names, does not match \
                 the hash its index gives, so it is damaged; get the mod again.",
                data.data
            )));
        }
    }
    for edit in entry_refs(index) {
        match archive.size(&edit.data) {
            None => {
                return Err(Refusal::new(format!(
                    "This mod's index lists the entry {:?}, the edit of the piece {:?}, but the mod \
                     does not hold it; the file may be damaged.",
                    edit.data, edit.piece
                )));
            }
            Some(size) if size != edit.size => {
                return Err(Refusal::new(format!(
                    "The entry {:?} in this mod is {size} bytes, but its index says {}; the file \
                     may be damaged.",
                    edit.data, edit.size
                )));
            }
            Some(_) => {}
        }
    }
    for chunk in &index.chunks {
        for edit in chunk.edits.iter().filter(|edit| !edit.holds()) {
            let bytes = archive.get(&edit.data)?;
            if *blake3::hash(&bytes).as_bytes() != edit.hash {
                return Err(Refusal::new(format!(
                    "The entry {:?} in this mod does not match the hash its index gives, so it is \
                     damaged; get the mod again.",
                    edit.data
                )));
            }
            edit::validate(&bytes, chunk.edited_size(), &edit.claims).map_err(|refusal| {
                Refusal::new(format!(
                    "{} It is the entry {:?}, the edit of the piece {:?}.",
                    refusal.0, edit.data, edit.piece
                ))
            })?;
        }
    }
    Ok(())
}

/// The entry each `made` table of the index names, chunk by chunk, with its
/// chunk.
fn made_refs(index: &Index) -> impl Iterator<Item = (&Chunk, &DataRef)> {
    index
        .chunks
        .iter()
        .filter_map(|chunk| Some((chunk, chunk.made.as_ref()?.data.as_ref()?)))
}

/// An appended chunk, as the sentences about its `made` table name it.
fn made_at(chunk: &Chunk) -> String {
    format!(
        "the chunk appended to {:?} at byte {}",
        crate::shown(&chunk.file),
        chunk.offset
    )
}

/// The entry `data` of a `made` table of the chunk `at`, read whole: it
/// must be there, of the size the index gives, which was checked against
/// its limit when the index was read.
fn made_entry(archive: &Archive, at: &str, data: &DataRef) -> Result<Vec<u8>, Refusal> {
    match archive.size(&data.data) {
        None => Err(Refusal::new(format!(
            "This mod's index lists the entry {:?}, which the `made` table of {at} names, but the \
             mod does not hold it; the file may be damaged.",
            data.data
        ))),
        Some(size) if size != data.size => Err(Refusal::new(format!(
            "The entry {:?} in this mod is {size} bytes, but its index says {}; the file may be \
             damaged.",
            data.data, data.size
        ))),
        Some(_) => archive.get(&data.data),
    }
}

/// Every edit of the index that has an entry, chunk by chunk: all but the
/// holds.
fn entry_refs(index: &Index) -> impl Iterator<Item = &EditRef> {
    index
        .chunks
        .iter()
        .flat_map(|chunk| &chunk.edits)
        .filter(|edit| !edit.holds())
}

/// Where a chunk lies in the title's files, and how it decodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkAt {
    pub file: String,
    pub file_size: u64,
    pub offset: u64,
    pub source_size: u32,
    pub decoding: Decoding,
}

/// The one packer of mod files: pieces and chunks go in, a checked mod file
/// comes out.
pub struct Builder {
    manifest: Manifest,
    pieces: Vec<Piece>,
    chunks: Vec<Chunk>,
    /// The edits' entries, in the index's order.
    data: Vec<(String, Vec<u8>)>,
}

impl Builder {
    pub fn new(manifest: Manifest) -> Builder {
        Builder {
            manifest,
            pieces: Vec::new(),
            chunks: Vec::new(),
            data: Vec::new(),
        }
    }

    /// Adds a piece that needs nothing. A name or label the index does not
    /// allow is refused by [`Builder::finish`]; a piece that gets no edit is
    /// left out there.
    pub fn piece(&mut self, name: &str, label: &str) {
        self.piece_needing(name, label, &[]);
    }

    /// Adds a piece that needs the capabilities `needs` (standard, section
    /// 9.1), in any order: they are written sorted, each once. A name the
    /// index does not allow is refused by [`Builder::finish`].
    pub fn piece_needing(&mut self, name: &str, label: &str, needs: &[&str]) {
        let mut needs: Vec<String> = needs.iter().map(|need| (*need).to_owned()).collect();
        needs.sort_unstable();
        needs.dedup();
        self.pieces.push(Piece {
            name: name.to_owned(),
            label: label.to_owned(),
            needs,
        });
    }

    /// Adds a chunk the mod changes from `original` to `replacement`, both
    /// decoded. Each owner is a piece added before and the ranges of the
    /// chunk it stands for; its claims are sorted and joined where they
    /// touch or overlap, and no two owners claim the same byte. Each owner
    /// gets an edit of the differences inside its claims, unless there are
    /// none. A difference no owner claims, or no difference at all, is
    /// refused, and the builder is left as it was.
    ///
    /// A `replacement` longer than `original` grows the chunk (standard,
    /// section 7.3): its `grown_size` is the replacement's length, and the
    /// game's bytes are taken to go on as zeros. The owner whose claims reach
    /// past `original` grows it; it must claim every byte from there on and
    /// need `grow`, and its edit writes only the new bytes that are not
    /// zero. A `replacement` shorter than `original` is refused.
    pub fn chunk(
        &mut self,
        at: ChunkAt,
        original: &[u8],
        replacement: &[u8],
        owners: &[(&str, Vec<Claim>)],
    ) -> Result<(), Refusal> {
        let file = index::normalise(&at.file);
        let place = format!(
            "the chunk of {:?} at offset {}",
            crate::shown(&file),
            at.offset
        );
        if replacement.len() < original.len() {
            return Err(Refusal::new(format!(
                "The new bytes for {place} are {} long but the game's are {}; a piece can change \
                 bytes, and add bytes after the game's, but a chunk is never shorter.",
                replacement.len(),
                original.len()
            )));
        }
        if replacement.len() > MAX_CHUNK {
            return Err(Refusal::new(format!(
                "The new bytes for {place} are {} long; a mod may edit chunks of at most 256 MiB.",
                replacement.len()
            )));
        }
        let decoded_size = original.len() as u32;
        let size = replacement.len() as u32;
        let grown_size = (size > decoded_size).then_some(size);
        let owners = self.owners(&place, size, owners)?;
        let grower = match grown_size {
            Some(grown_size) => Some(self.grower(&place, decoded_size, grown_size, &owners)?),
            None => None,
        };
        // The fingerprint is of the game's own bytes; the edits are made
        // against them followed by zeros up to the grown size.
        let fingerprint = *blake3::hash(original).as_bytes();
        let mut padded = original.to_vec();
        padded.resize(replacement.len(), 0);
        let original = padded.as_slice();
        // Every owner's claims together, sorted; owners share no byte.
        let mut all: Vec<Claim> = owners
            .iter()
            .flat_map(|(_, claims)| claims.iter().cloned())
            .collect();
        all.sort_unstable_by_key(|claim| claim.start);
        let unclaimed = (0..original.len())
            .find(|&i| original[i] != replacement[i] && !edit::inside(i as u32, &all));
        if let Some(i) = unclaimed {
            return Err(Refusal::new(format!(
                "The new bytes for {place} differ from the game's at byte {i} of the chunk, which \
                 no piece claims; give that byte to a piece or leave it as the game has it."
            )));
        }

        let number = self.chunks.len() + 1;
        let (mut edits, mut data) = (Vec::new(), Vec::new());
        for (piece, claims) in owners {
            let range = |claim: &Claim| claim.start as usize..claim.end as usize;
            if claims
                .iter()
                .all(|claim| original[range(claim)] == replacement[range(claim)])
            {
                continue;
            }
            let mut owned = original.to_vec();
            for claim in &claims {
                owned[range(claim)].copy_from_slice(&replacement[range(claim)]);
            }
            let bytes = edit::encode(original, &owned, &claims)?;
            let name = entry_name(number, piece, &data);
            edits.push(EditRef {
                piece: piece.to_owned(),
                claims,
                data: name.clone(),
                size: bytes.len() as u64,
                hash: *blake3::hash(&bytes).as_bytes(),
            });
            data.push((name, bytes));
        }
        if let (Some(grown_size), Some(grower)) = (grown_size, grower)
            && !edits.iter().any(|edit| edit.piece == grower)
        {
            return Err(Refusal::new(format!(
                "The new bytes for {place} add {} bytes, all zero, and the piece {grower:?}, which \
                 claims them, changes nothing else; an edit writes only new bytes that are not \
                 zero, so this growth cannot be written.",
                grown_size - decoded_size
            )));
        }
        if edits.is_empty() {
            return Err(Refusal::new(format!(
                "The new bytes for {place} are the same as the game's, so there is nothing to put \
                 in the mod."
            )));
        }
        self.chunks.push(Chunk {
            file,
            file_size: at.file_size,
            offset: at.offset,
            source_size: at.source_size,
            decoded_size,
            decoding: at.decoding,
            grown_size,
            source: Source::Game {
                original: fingerprint,
            },
            edits,
            made: None,
        });
        self.data.extend(data);
        Ok(())
    }

    /// Adds a chunk past the end of the file `file`, which is `after` bytes
    /// long as the mod finds it: `bytes` from byte `offset` on, where the
    /// game has none (standard, section 7.3). The piece `owner`, added
    /// before and needing `append`, claims all of it; its edit writes the
    /// bytes that are not zero over zeros. Refused, the builder left as it
    /// was: an `offset` below `after`, no bytes, more than 256 MiB of them,
    /// bytes that are all zero (the edit would hold no run), an owner the mod
    /// does not have, or one that does not need `append`. A chunk whose
    /// bytes start as an extension makes them is added by
    /// [`Builder::appended_made`].
    pub fn appended(
        &mut self,
        file: &str,
        after: u64,
        offset: u64,
        bytes: &[u8],
        owner: &str,
    ) -> Result<(), Refusal> {
        let file = index::normalise(file);
        let place = format!(
            "bytes appended to {:?} from byte {offset}",
            crate::shown(&file)
        );
        if offset < after {
            return Err(Refusal::new(format!(
                "The {place} would start inside the file, which is {after} bytes long; appended \
                 bytes lie wholly past its end."
            )));
        }
        if bytes.is_empty() {
            return Err(Refusal::new(format!(
                "There are no {place}; an appended chunk holds at least one byte."
            )));
        }
        // Checked before the zeros the edit is made against are set aside.
        if bytes.len() > MAX_CHUNK {
            return Err(Refusal::new(format!(
                "The {place} are {} long; a mod may edit chunks of at most 256 MiB.",
                bytes.len()
            )));
        }
        let Some(piece) = self.pieces.iter().find(|piece| piece.name == owner) else {
            return Err(Refusal::new(format!(
                "The piece {owner:?} is given {place}, but the mod has no such piece; add the \
                 piece first."
            )));
        };
        if !piece.needs.iter().any(|need| need == crate::APPEND) {
            return Err(Refusal::new(format!(
                "The piece {owner:?} is given {place}, but does not need \"append\"; a piece with \
                 an edit in an appended chunk lists the capability \"append\" in its `needs`."
            )));
        }
        if bytes.iter().all(|&byte| byte == 0) {
            return Err(Refusal::new(format!(
                "The {place} are all zero, so the piece {owner:?} would have no edit to write: an \
                 edit writes only bytes that are not zero over the zeros an appended chunk starts \
                 as."
            )));
        }
        let size = bytes.len() as u32;
        // One claim, the whole chunk, not a mistaken range of numbers.
        #[allow(clippy::single_range_in_vec_init)]
        let claims = vec![0..size];
        let edit = edit::encode(&vec![0; bytes.len()], bytes, &claims)?;
        let name = entry_name(self.chunks.len() + 1, owner, &[]);
        self.chunks.push(Chunk {
            file,
            file_size: after,
            offset,
            source_size: size,
            decoded_size: size,
            decoding: Decoding::Stored,
            grown_size: None,
            source: Source::Appended { after },
            edits: vec![EditRef {
                piece: owner.to_owned(),
                claims,
                data: name.clone(),
                size: edit.len() as u64,
                hash: *blake3::hash(&edit).as_bytes(),
            }],
            made: None,
        });
        self.data.push((name, edit));
        Ok(())
    }

    /// Adds a chunk past the end of a file, as [`Builder::appended`] does,
    /// whose bytes start as the extension `made.kind` makes them in place of
    /// zeros (standard, section 7.3). `at` gives the place: `file`;
    /// `file_size`, the file's length as the mod finds it, which is also the
    /// chunk's `after`; `offset`, at least that; `source_size`, the chunk's
    /// size; and `decoding`, which is "stored". `made` is the table's `kind`
    /// and the extension's own keys, its `data` left `None`: the builder
    /// names the entry itself, from `data`, the bytes it holds inflated,
    /// when given.
    ///
    /// This crate does not know the bytes the chunk starts as, so the edit
    /// is given as `runs`, each (where it starts in the chunk, its bytes),
    /// and written as given: the caller, who knows the starting bytes,
    /// gives only the bytes that differ from them, or a single run of one
    /// byte when none does (an appended chunk has one edit, of at least one
    /// run). The piece `owner`, added before, needs `append` and
    /// `made.kind`, and claims the whole chunk.
    ///
    /// Refused, the builder left as it was: another decoding; an `offset`
    /// below `file_size`; a size of 0 or more than 256 MiB; an owner the mod
    /// does not have, or one that does not need both names; a table that
    /// already names an entry, or whose `kind` or own keys the index would
    /// refuse; runs that are none, empty, out of order, touching, sharing a
    /// byte or past the chunk's end; `data` that is more than
    /// [`MAX_MADE_DATA`](index::MAX_MADE_DATA) bytes long, or whose packed
    /// entry is.
    pub fn appended_made(
        &mut self,
        at: ChunkAt,
        runs: &[(u32, &[u8])],
        owner: &str,
        made: Made,
        data: Option<&[u8]>,
    ) -> Result<(), Refusal> {
        let file = index::normalise(&at.file);
        let (after, offset, size) = (at.file_size, at.offset, at.source_size);
        let place = format!(
            "bytes appended to {:?} from byte {offset}",
            crate::shown(&file)
        );
        if at.decoding != Decoding::Stored {
            return Err(Refusal::new(format!(
                "The {place} are given the decoding \"{}\"; an appended chunk is read from no \
                 file, so it is \"stored\".",
                at.decoding
            )));
        }
        if offset < after {
            return Err(Refusal::new(format!(
                "The {place} would start inside the file, which is {after} bytes long; appended \
                 bytes lie wholly past its end."
            )));
        }
        if size == 0 {
            return Err(Refusal::new(format!(
                "There are no {place}; an appended chunk holds at least one byte."
            )));
        }
        if size as usize > MAX_CHUNK {
            return Err(Refusal::new(format!(
                "The {place} are {size} long; a mod may edit chunks of at most 256 MiB."
            )));
        }
        let Some(piece) = self.pieces.iter().find(|piece| piece.name == owner) else {
            return Err(Refusal::new(format!(
                "The piece {owner:?} is given {place}, but the mod has no such piece; add the \
                 piece first."
            )));
        };
        for need in [crate::APPEND, made.kind.as_str()] {
            if !piece.needs.iter().any(|name| name == need) {
                return Err(Refusal::new(format!(
                    "The piece {owner:?} is given {place}, which start as {:?} makes them, but \
                     does not need {need:?}; a piece with the edit of an appended chunk with a \
                     `made` table lists \"append\" and the table's `kind` in its `needs`.",
                    made.kind
                )));
            }
        }
        if made.data.is_some() {
            return Err(Refusal::new(format!(
                "The `made` table given for the {place} already names an entry; the builder \
                 names the entry itself, from the bytes it is given, so give the table without \
                 one."
            )));
        }
        index::check_made(&format!("The `made` table for the {place}"), &made)?;
        let edit = edit::encode_runs(runs, size)?;
        let number = self.chunks.len() + 1;
        let mut entries = vec![(entry_name(number, owner, &[]), edit)];
        let made = match data {
            None => made,
            Some(bytes) => {
                if bytes.len() > index::MAX_MADE_DATA {
                    return Err(Refusal::new(format!(
                        "The `made` table for the {place} is given {} bytes for its entry; an \
                         entry a `made` table names unpacks to at most {} bytes.",
                        bytes.len(),
                        index::MAX_MADE_DATA
                    )));
                }
                let packed = edit::deflate(bytes)?;
                if packed.len() > MAX_CHUNK {
                    return Err(Refusal::new(format!(
                        "The `made` table for the {place} is given bytes that pack to {}; an \
                         entry is at most 256 MiB.",
                        packed.len()
                    )));
                }
                let name = made_entry_name(number, owner);
                let data = DataRef {
                    data: name.clone(),
                    size: packed.len() as u64,
                    hash: *blake3::hash(&packed).as_bytes(),
                };
                entries.push((name, packed));
                Made {
                    data: Some(data),
                    ..made
                }
            }
        };
        let (name, edit) = &entries[0];
        // One claim, the whole chunk, not a mistaken range of numbers.
        #[allow(clippy::single_range_in_vec_init)]
        let claims = vec![0..size];
        self.chunks.push(Chunk {
            file,
            file_size: after,
            offset,
            source_size: size,
            decoded_size: size,
            decoding: Decoding::Stored,
            grown_size: None,
            source: Source::Appended { after },
            edits: vec![EditRef {
                piece: owner.to_owned(),
                claims,
                data: name.clone(),
                size: edit.len() as u64,
                hash: *blake3::hash(edit).as_bytes(),
            }],
            made: Some(made),
        });
        self.data.extend(entries);
        Ok(())
    }

    /// Adds a hold of the piece `piece`, added before: it claims `claims` of
    /// the chunk at `at`, whose decoded bytes in the game are `original`, and
    /// changes none of them (standard, section 7.4). The claims are sorted
    /// and joined where they touch or overlap. When a chunk at that place is
    /// already in the mod, the hold joins it: it must be the same request,
    /// made from the same bytes, the piece must have no edit there yet, and
    /// no other piece may claim a byte the hold claims; add a chunk's edits
    /// with [`Builder::chunk`] before its holds. Otherwise the hold is the
    /// chunk's first edit. Its claims lie below the game's `original.len()`
    /// bytes: a hold never grows a chunk. A chunk whose decoding an
    /// extension names has no hold. Anything refused leaves the
    /// builder as it was.
    pub fn hold(
        &mut self,
        at: ChunkAt,
        original: &[u8],
        piece: &str,
        claims: &[Claim],
    ) -> Result<(), Refusal> {
        let file = index::normalise(&at.file);
        let place = format!(
            "the chunk of {:?} at offset {}",
            crate::shown(&file),
            at.offset
        );
        if let Some(name) = at.decoding.extension() {
            return Err(Refusal::new(format!(
                "The piece {piece:?} is given a hold of {place}, which is decoded as {name:?}, a \
                 decoding an extension names; a hold is for the game's bytes as the standard's \
                 own decodings give them, so a chunk whose decoding an extension names has no \
                 hold."
            )));
        }
        if original.len() > MAX_CHUNK {
            return Err(Refusal::new(format!(
                "The game's bytes for {place} are {} long; a mod may edit chunks of at most \
                 256 MiB.",
                original.len()
            )));
        }
        let decoded_size = original.len() as u32;
        let mut owners = self.owners(&place, decoded_size, &[(piece, claims.to_vec())])?;
        let (_, claims) = owners.pop().expect("one owner in, one out");
        if claims.is_empty() {
            return Err(Refusal::new(format!(
                "The piece {piece:?} is given a hold of {place} with no claim; a hold claims at \
                 least one range of its chunk."
            )));
        }
        let fingerprint = *blake3::hash(original).as_bytes();
        let source = Source::Game {
            original: fingerprint,
        };
        let hold = EditRef::hold(piece, claims);
        let Some(chunk) = self
            .chunks
            .iter_mut()
            .find(|chunk| chunk.file == file && chunk.offset == at.offset)
        else {
            self.chunks.push(Chunk {
                file,
                file_size: at.file_size,
                offset: at.offset,
                source_size: at.source_size,
                decoded_size,
                decoding: at.decoding,
                grown_size: None,
                source,
                edits: vec![hold],
                made: None,
            });
            return Ok(());
        };
        if (
            chunk.source_size,
            chunk.decoded_size,
            &chunk.decoding,
            chunk.source,
        ) != (at.source_size, decoded_size, &at.decoding, source)
        {
            return Err(Refusal::new(format!(
                "The piece {piece:?} is given a hold of {place}, but the mod already has {place} as \
                 another request: another size, decoding or bytes of the game; a hold is of the \
                 same request as the chunk's edits, made from the same bytes."
            )));
        }
        if chunk.edits.iter().any(|edit| edit.piece == piece) {
            return Err(Refusal::new(format!(
                "The piece {piece:?} already has an edit in {place}; a piece has at most one edit \
                 in each chunk, and the claims of its edit hold the bytes it does not change."
            )));
        }
        for edit in &chunk.edits {
            for claim in &edit.claims {
                if let Some(shared) = hold
                    .claims
                    .iter()
                    .find(|own| own.start < claim.end && claim.start < own.end)
                {
                    return Err(Refusal::new(format!(
                        "The pieces {:?} and {piece:?} both claim byte {} of {place}; within one \
                         mod no two pieces claim the same bytes of a chunk.",
                        edit.piece,
                        shared.start.max(claim.start)
                    )));
                }
            }
        }
        chunk.edits.push(hold);
        Ok(())
    }

    /// The owners of a chunk `size` bytes long, checked, with their claims
    /// sorted and joined.
    fn owners<'a>(
        &self,
        place: &str,
        size: u32,
        owners: &[(&'a str, Vec<Claim>)],
    ) -> Result<Vec<(&'a str, Vec<Claim>)>, Refusal> {
        let mut out: Vec<(&str, Vec<Claim>)> = Vec::with_capacity(owners.len());
        for (piece, claims) in owners {
            if !self.pieces.iter().any(|p| p.name == *piece) {
                return Err(Refusal::new(format!(
                    "The piece {piece:?} is given bytes of {place}, but the mod has no such piece; \
                     add the piece first."
                )));
            }
            if out.iter().any(|(p, _)| p == piece) {
                return Err(Refusal::new(format!(
                    "The piece {piece:?} is named twice for {place}; a piece has at most one edit \
                     in each chunk, so give it all its claims at once."
                )));
            }
            let mut sorted = claims.clone();
            sorted.sort_unstable_by_key(|claim| (claim.start, claim.end));
            let mut joined: Vec<Claim> = Vec::with_capacity(sorted.len());
            for claim in sorted {
                if claim.start >= claim.end {
                    return Err(Refusal::new(format!(
                        "The piece {piece:?} claims {}..{} of {place}, which holds no bytes; a \
                         claim covers at least one byte.",
                        claim.start, claim.end
                    )));
                }
                if claim.end > size {
                    return Err(Refusal::new(format!(
                        "The piece {piece:?} claims bytes up to {} of {place}, which is only \
                         {size} bytes long.",
                        claim.end
                    )));
                }
                match joined.last_mut() {
                    Some(last) if claim.start <= last.end => last.end = last.end.max(claim.end),
                    _ => joined.push(claim),
                }
            }
            out.push((piece, joined));
        }
        let mut all: Vec<(u32, u32, &str)> = out
            .iter()
            .flat_map(|(piece, claims)| claims.iter().map(|c| (c.start, c.end, *piece)))
            .collect();
        all.sort_unstable();
        for pair in all.windows(2) {
            let ((_, end, piece), (start, _, next)) = (pair[0], pair[1]);
            if start < end {
                return Err(Refusal::new(format!(
                    "The pieces {piece:?} and {next:?} both claim byte {start} of {place}; within \
                     one mod no two pieces claim the same bytes of a chunk."
                )));
            }
        }
        Ok(out)
    }

    /// The piece that grows a chunk from `decoded_size` to `grown_size`
    /// bytes: the one owner whose claims reach past `decoded_size`, which
    /// must claim every byte from there on and need `grow`.
    fn grower<'a>(
        &self,
        place: &str,
        decoded_size: u32,
        grown_size: u32,
        owners: &[(&'a str, Vec<Claim>)],
    ) -> Result<&'a str, Refusal> {
        // Claims are sorted, joined and apart, so the last reaches furthest.
        let Some((piece, last)) = owners.iter().find_map(|(piece, claims)| {
            let last = claims.last()?;
            (last.end > decoded_size).then_some((*piece, last))
        }) else {
            return Err(Refusal::new(format!(
                "The new bytes for {place} are {grown_size} long, longer than the game's \
                 {decoded_size}, but no piece claims the new bytes from byte {decoded_size}; give \
                 them all to the one piece that grows the chunk."
            )));
        };
        if last.start > decoded_size || last.end < grown_size {
            return Err(Refusal::new(format!(
                "The piece {piece:?} claims bytes of {place} past the game's {decoded_size} but \
                 not every byte from there to {grown_size}; the piece that grows a chunk claims \
                 all of its new bytes."
            )));
        }
        let needs_grow = self
            .pieces
            .iter()
            .find(|p| p.name == piece)
            .is_some_and(|p| p.needs.iter().any(|need| need == crate::GROW));
        if !needs_grow {
            return Err(Refusal::new(format!(
                "The piece {piece:?} grows {place}, but does not need \"grow\"; a piece that \
                 grows a chunk lists the capability \"grow\" in its `needs`."
            )));
        }
        Ok(piece)
    }

    /// Writes the mod file: `mod.toml`, `index.toml`, then the edits, each
    /// stored. A piece with no edit in any chunk changes nothing and is left
    /// out; a mod with no edit at all is refused. The manifest's `needs` is
    /// written from the pieces kept, every name they need once, sorted,
    /// whatever the manifest given says. The file is read back with
    /// [`Mod::read`] before it is returned, so a builder never hands over a
    /// file a loader refuses.
    pub fn finish(mut self) -> Result<Vec<u8>, Refusal> {
        let edited: HashSet<&str> = self
            .chunks
            .iter()
            .flat_map(|chunk| &chunk.edits)
            .map(|edit| edit.piece.as_str())
            .collect();
        let pieces: Vec<Piece> = self
            .pieces
            .iter()
            .filter(|piece| edited.contains(piece.name.as_str()))
            .cloned()
            .collect();
        if pieces.is_empty() {
            return Err(Refusal::new(
                "This mod changes nothing: none of its pieces has an edit in any chunk, so there \
                 is no mod to build.",
            ));
        }
        let changing: HashSet<&str> = self
            .chunks
            .iter()
            .flat_map(|chunk| &chunk.edits)
            .filter(|edit| !edit.holds())
            .map(|edit| edit.piece.as_str())
            .collect();
        if let Some(piece) = pieces
            .iter()
            .find(|piece| !changing.contains(piece.name.as_str()))
        {
            return Err(Refusal::new(format!(
                "The piece {:?} holds bytes but changes none: every edit of it is a hold; a piece \
                 has an edit that changes bytes in at least one chunk, so give it a change or \
                 leave its holds out.",
                piece.name
            )));
        }
        let mut needs: Vec<String> = pieces
            .iter()
            .flat_map(|piece| piece.needs.iter().cloned())
            .collect();
        needs.sort_unstable();
        needs.dedup();
        self.manifest.needs = needs;
        let index = Index {
            pieces,
            chunks: self.chunks,
        };
        let (manifest, index) = (self.manifest.to_toml(), index.to_toml());
        crate::within_toml_limit("mod.toml", &manifest)?;
        crate::within_toml_limit("index.toml", &index)?;
        if self.data.len() > MAX_EDIT_ENTRIES {
            return Err(Refusal::new(format!(
                "This mod has {} edits; a mod file holds at most {MAX_EDIT_ENTRIES}.",
                self.data.len()
            )));
        }
        let total: u64 = self.data.iter().map(|(_, bytes)| bytes.len() as u64).sum();
        if total > MAX_DATA {
            return Err(Refusal::new(format!(
                "This mod's edits come to {total} bytes in all; a mod holds at most 1 GiB of them."
            )));
        }
        let mut entries: Vec<(&str, &[u8])> = vec![
            ("mod.toml", manifest.as_bytes()),
            ("index.toml", index.as_bytes()),
        ];
        entries.extend(
            self.data
                .iter()
                .map(|(name, bytes)| (name.as_str(), bytes.as_slice())),
        );
        let bytes = zip::write(&entries);
        Mod::read(bytes.clone())?;
        Ok(bytes)
    }
}

/// The name of an edit's entry: `data/NNNN-<piece>.edit`, N the chunk's
/// number, with the piece's name in ASCII lower case and then every
/// character outside `a-z0-9-` written as `-`, and a number added if an
/// edit of the chunk in `taken` already has the name. The entry of a
/// `made` table ends `.made` instead ([`made_entry_name`]).
fn entry_name(number: usize, piece: &str, taken: &[(String, Vec<u8>)]) -> String {
    named(number, piece, "edit", taken)
}

/// The name of the entry of a `made` table of the chunk `number`, whose
/// edit is the piece `piece`'s: `data/NNNN-<piece>.made`.
fn made_entry_name(number: usize, piece: &str) -> String {
    named(number, piece, "made", &[])
}

/// An entry's name, `data/NNNN-<piece>.<suffix>`, as [`entry_name`] says.
fn named(number: usize, piece: &str, suffix: &str, taken: &[(String, Vec<u8>)]) -> String {
    let keep = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    let mut part: String = piece
        .to_ascii_lowercase()
        .chars()
        .map(|c| if keep(c) { c } else { '-' })
        .collect();
    part.truncate(MAX_ENTRY_PART);
    let base = format!("data/{number:04}-{part}");
    let mut name = format!("{base}.{suffix}");
    let mut n = 2;
    while taken.iter().any(|(other, _)| *other == name) {
        name = format!("{base}-{n}.{suffix}");
        n += 1;
    }
    name
}

#[cfg(test)]
// `vec![0..100]` is a list of one claim, not a mistaken range of numbers.
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;
    use crate::testkit::{
        self, Game, entry, manifest, mod_changing, mod_made_of, mod_needing, rewritten, with_index,
        zlib,
    };
    use crate::{edit, zip};

    /// The test mod most tests start from: two pieces in chunk 0.
    fn two_pieces(game: &Game) -> Vec<u8> {
        mod_changing(
            game,
            "test.two",
            &[("tail", 0, 0..100, 0xaa), ("ears", 0, 200..300, 0xbb)],
        )
    }

    fn refused(bytes: Vec<u8>, words: &[&str]) {
        let refusal = Mod::read(bytes).expect_err("the mod is refused").0;
        for word in words {
            assert!(refusal.contains(word), "{refusal:?} does not name {word:?}");
        }
    }

    #[test]
    fn a_built_mod_opens_and_carries_its_edits() {
        let game = Game::new();
        let bytes = two_pieces(&game);
        let hash = *blake3::hash(&bytes).as_bytes();
        let m = Mod::read(bytes).unwrap();
        assert_eq!(m.file_hash, hash);
        assert!(m.warnings.is_empty());
        assert_eq!(m.manifest, manifest("test.two"));
        assert_eq!(m.index.chunks.len(), 1);
        let chunk = &m.index.chunks[0];
        assert_eq!(chunk.edits.len(), 2);
        let (at, original) = game.chunk(0);
        assert_eq!(
            (
                &*chunk.file,
                chunk.offset,
                chunk.source_size,
                &chunk.decoding
            ),
            ("packs.bin", at.offset, at.source_size, &Decoding::Zlib)
        );
        assert_eq!(
            chunk.source,
            Source::Game {
                original: *blake3::hash(&original).as_bytes()
            }
        );
        assert_eq!(chunk.decoded_size, 4096);
        let mut out = original.clone();
        for i in 0..chunk.edits.len() {
            edit::apply(&m.edit(0, i), &mut out).unwrap();
        }
        let mut replacement = original;
        replacement[0..100].fill(0xaa);
        replacement[200..300].fill(0xbb);
        assert_eq!(out, replacement);
    }

    #[test]
    fn an_edit_entry_is_named_by_chunk_and_piece() {
        let game = Game::new();
        let m = Mod::read(mod_changing(
            &game,
            "test.names",
            &[
                ("tail", 1, 0..8, 1),
                ("tail", 0, 0..8, 1),
                ("Big Tail!", 1, 9..10, 1),
            ],
        ))
        .unwrap();
        let data: Vec<&str> = m
            .index
            .chunks
            .iter()
            .flat_map(|c| &c.edits)
            .map(|e| e.data.as_str())
            .collect();
        assert_eq!(
            data,
            [
                "data/0001-tail.edit",
                "data/0001-big-tail-.edit",
                "data/0002-tail.edit"
            ]
        );
    }

    #[test]
    fn pieces_whose_entry_names_would_match_get_apart() {
        let game = Game::new();
        let m = Mod::read(mod_changing(
            &game,
            "test.apart",
            &[("Tail", 0, 0..8, 1), ("tail", 0, 9..10, 1)],
        ))
        .unwrap();
        let data: Vec<&str> = m.index.chunks[0]
            .edits
            .iter()
            .map(|e| e.data.as_str())
            .collect();
        // ASCII letters are lowered before the rest is cleaned.
        assert_eq!(data, ["data/0001-tail.edit", "data/0001-tail-2.edit"]);
    }

    #[test]
    fn a_change_outside_every_claim_stops_the_build() {
        let game = Game::new();
        let (at, original) = game.chunk(2);
        let mut replacement = original.clone();
        replacement[50] ^= 1;
        replacement[150] ^= 1;
        let mut builder = Builder::new(manifest("test.outside"));
        builder.piece("tail", "Tail");
        let refusal = builder
            .chunk(
                at.clone(),
                &original,
                &replacement,
                &[("tail", vec![0..100])],
            )
            .expect_err("the change at 150 is refused")
            .0;
        for word in ["packs.bin", &at.offset.to_string(), "150"] {
            assert!(refusal.contains(word), "{refusal:?} does not name {word:?}");
        }
    }

    #[test]
    fn a_chunk_with_no_change_stops_the_build() {
        let game = Game::new();
        let (at, original) = game.chunk(0);
        let mut builder = Builder::new(manifest("test.same"));
        builder.piece("tail", "Tail");
        assert!(
            builder
                .chunk(at, &original, &original, &[("tail", vec![0..100])])
                .is_err()
        );
    }

    #[test]
    fn an_owner_with_nothing_changed_gets_no_edit() {
        let game = Game::new();
        let (at, original) = game.chunk(0);
        let mut replacement = original.clone();
        replacement[10] ^= 0xff;
        let mut builder = Builder::new(manifest("test.idle"));
        builder.piece("tail", "Tail");
        builder.piece("ears", "Ears");
        builder
            .chunk(
                at,
                &original,
                &replacement,
                &[("tail", vec![0..100]), ("ears", vec![200..300])],
            )
            .unwrap();
        let m = Mod::read(builder.finish().unwrap()).unwrap();
        // A piece with no edit changes nothing, so it is left out.
        assert_eq!(
            m.index.pieces,
            [Piece {
                name: "tail".into(),
                label: "Tail".into(),
                needs: Vec::new(),
            }]
        );
        let edits = &m.index.chunks[0].edits;
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].piece, "tail");
    }

    /// The mod with its `mod.toml` changed by `change`.
    fn with_manifest_text(bytes: Vec<u8>, change: impl FnOnce(String) -> String) -> Vec<u8> {
        rewritten(bytes, |entries| {
            let text = String::from_utf8(entry(entries, "mod.toml").clone()).unwrap();
            *entry(entries, "mod.toml") = change(text).into_bytes();
        })
    }

    #[test]
    fn the_manifest_lists_exactly_what_the_pieces_need() {
        let game = Game::new();
        let bytes = mod_needing(
            &game,
            "test.needs",
            &[("tail", 0, 0..100, 0xaa), ("ears", 0, 200..300, 0xbb)],
            &[("tail", &["x-b", "x-test"]), ("ears", &["x-a", "x-test"])],
        );
        let m = Mod::read(bytes.clone()).unwrap();
        // The builder writes the manifest's `needs` from the pieces'.
        assert_eq!(m.manifest.needs, ["x-a", "x-b", "x-test"]);
        assert_eq!(m.index.pieces[0].needs, ["x-b", "x-test"]);
        assert_eq!(m.index.pieces[1].needs, ["x-a", "x-test"]);
        let line = "needs = [\"x-a\", \"x-b\", \"x-test\"]";
        let manifest_text =
            String::from_utf8(entry(&mut testkit::entries(bytes.clone()), "mod.toml").clone())
                .unwrap();
        assert!(manifest_text.contains(line), "{manifest_text}");

        // A name a piece needs that the manifest leaves out.
        refused(
            with_manifest_text(bytes.clone(), |t| {
                t.replace(line, "needs = [\"x-b\", \"x-test\"]")
            }),
            &[
                "The piece \"ears\" in this mod's index needs \"x-a\"",
                "mod.toml does not list it",
            ],
        );
        // A name the manifest lists that no piece needs.
        refused(
            with_manifest_text(bytes, |t| {
                t.replace(line, "needs = [\"x-a\", \"x-b\", \"x-test\", \"x-zz\"]")
            }),
            &["This mod needs \"x-zz\"", "no piece"],
        );
        // A manifest that needs a name while no piece needs any.
        refused(
            with_manifest_text(two_pieces(&game), |t| format!("{t}needs = [\"x-a\"]\n")),
            &["This mod needs \"x-a\"", "no piece"],
        );
    }

    #[test]
    fn the_builder_writes_the_manifest_s_needs_whatever_it_was_given() {
        let game = Game::new();
        let given = Manifest {
            needs: vec!["x-zz".into()],
            ..manifest("test.given")
        };
        let m = Mod::read(mod_made_of(&game, given, &[("tail", 0, 0..100, 0xaa)])).unwrap();
        assert!(m.manifest.needs.is_empty());
        assert!(m.index.pieces[0].needs.is_empty());
    }

    #[test]
    fn a_mod_with_no_edit_is_not_built() {
        let mut builder = Builder::new(manifest("test.empty"));
        builder.piece("tail", "Tail");
        let refusal = builder.finish().expect_err("nothing is built").0;
        assert_eq!(
            refusal,
            "This mod changes nothing: none of its pieces has an edit in any chunk, so there is \
             no mod to build."
        );
    }

    #[test]
    fn owners_that_overlap_repeat_or_are_unknown_stop_the_build() {
        let game = Game::new();
        let (at, original) = game.chunk(0);
        let mut replacement = original.clone();
        replacement[10] ^= 0xff;
        let mut builder = Builder::new(manifest("test.owners"));
        builder.piece("tail", "Tail");
        builder.piece("ears", "Ears");
        let cases: [(&[(&str, Vec<Claim>)], &str); 5] = [
            (
                &[("tail", vec![0..100]), ("ears", vec![99..200])],
                "both claim",
            ),
            (&[("tail", vec![0..100]), ("tail", vec![200..300])], "twice"),
            (&[("mane", vec![0..100])], "mane"),
            (&[("tail", vec![0..4097])], "4097"),
            (&[("tail", vec![5..5])], "no bytes"),
        ];
        for (owners, word) in cases {
            let refusal = builder
                .chunk(at.clone(), &original, &replacement, owners)
                .expect_err("the owners are refused")
                .0;
            assert!(refusal.contains(word), "{refusal:?} does not name {word:?}");
        }
    }

    #[test]
    fn an_owner_s_claims_are_sorted_and_joined() {
        let game = Game::new();
        let (at, original) = game.chunk(0);
        let mut replacement = original.clone();
        replacement[0..30].fill(0);
        let mut builder = Builder::new(manifest("test.joined"));
        builder.piece("tail", "Tail");
        builder
            .chunk(
                at,
                &original,
                &replacement,
                &[("tail", vec![50..60, 10..20, 0..10, 15..30])],
            )
            .unwrap();
        let m = Mod::read(builder.finish().unwrap()).unwrap();
        assert_eq!(m.index.chunks[0].edits[0].claims, [0..30, 50..60]);
    }

    #[test]
    fn a_piece_with_the_most_claims_is_built_and_read_in_one_pass() {
        // 65,534 one-byte claims, every other byte of a chunk, each with a
        // change: a check that tried every claim for each byte or run would
        // not finish in a test's time.
        let n = 65_534u32;
        let at = ChunkAt {
            file: "packs.bin".into(),
            file_size: 1 << 20,
            offset: 0,
            source_size: 2 * n,
            decoding: Decoding::Stored,
        };
        let claims: Vec<Claim> = (0..n).map(|k| 2 * k..2 * k + 1).collect();
        let original = vec![0u8; 2 * n as usize];
        let mut replacement = original.clone();
        for claim in &claims {
            replacement[claim.start as usize] = 1;
        }
        let mut builder = Builder::new(manifest("test.many"));
        builder.piece("tail", "Tail");
        builder
            .chunk(at, &original, &replacement, &[("tail", claims.clone())])
            .unwrap();
        let m = Mod::read(builder.finish().unwrap()).unwrap();
        assert_eq!(m.index.chunks[0].edits[0].claims, claims);
    }

    #[test]
    fn a_chunk_s_file_is_written_as_its_key() {
        let game = Game::new();
        let (mut at, original) = game.chunk(0);
        at.file = r"G:\.\Packs.BIN".into();
        let mut replacement = original.clone();
        replacement[0] ^= 1;
        let mut builder = Builder::new(manifest("test.key"));
        builder.piece("tail", "Tail");
        builder
            .chunk(at, &original, &replacement, &[("tail", vec![0..1])])
            .unwrap();
        let m = Mod::read(builder.finish().unwrap()).unwrap();
        assert_eq!(m.index.chunks[0].file, "packs.bin");
    }

    #[test]
    fn a_piece_the_index_would_refuse_stops_the_build() {
        let game = Game::new();
        let (at, original) = game.chunk(0);
        let mut replacement = original.clone();
        replacement[0] ^= 1;
        let mut builder = Builder::new(manifest("test.label"));
        builder.piece("tail", "a label\non two lines");
        builder
            .chunk(at, &original, &replacement, &[("tail", vec![0..1])])
            .unwrap();
        let refusal = builder.finish().expect_err("the label is refused").0;
        assert!(refusal.contains("label"), "{refusal:?}");
    }

    #[test]
    fn an_unlisted_entry_is_refused() {
        let game = Game::new();
        let bytes = rewritten(two_pieces(&game), |entries| {
            entries.push(("data/notes.txt".into(), b"hello".to_vec()));
        });
        refused(bytes, &["data/notes.txt", "which its index does not list"]);
    }

    #[test]
    fn the_optional_files_are_allowed() {
        let game = Game::new();
        let bytes = rewritten(two_pieces(&game), |entries| {
            for name in ["icon.png", "README.md", "LICENSE.txt"] {
                entries.push((name.into(), b"synthetic".to_vec()));
            }
        });
        assert!(Mod::read(bytes).is_ok());
    }

    #[test]
    fn a_missing_manifest_index_or_entry_is_refused() {
        let game = Game::new();
        for (name, word) in [
            ("mod.toml", "mod.toml"),
            ("index.toml", "index.toml"),
            ("data/0001-ears.edit", "data/0001-ears.edit"),
        ] {
            let bytes = rewritten(two_pieces(&game), |entries| entries.retain(|e| e.0 != name));
            refused(bytes, &[word]);
        }
    }

    #[test]
    fn a_data_entry_with_another_hash_is_refused() {
        let game = Game::new();
        let bytes = rewritten(two_pieces(&game), |entries| {
            let data = entry(entries, "data/0001-tail.edit");
            let last = data.len() - 1;
            data[last] ^= 1;
        });
        refused(bytes, &["data/0001-tail.edit", "hash"]);
    }

    #[test]
    fn a_data_entry_of_another_size_is_refused() {
        let game = Game::new();
        let bytes = rewritten(two_pieces(&game), |entries| {
            entry(entries, "data/0001-tail.edit").push(0);
        });
        refused(bytes, &["data/0001-tail.edit", "bytes"]);
    }

    #[test]
    fn an_edit_that_runs_past_its_chunk_is_refused_when_the_mod_is_opened() {
        let game = Game::new();
        // skip 4090 (LEB128 0xfa 0x1f), len 10, ten bytes: writes 4090..4100
        // of a 4096-byte chunk.
        let mut plain = vec![0xfa, 0x1f, 10];
        plain.extend([7; 10]);
        let bad = zlib(&plain);
        let bytes = with_index(two_pieces(&game), |index, entries| {
            let e = &mut index.chunks[0].edits[0];
            e.size = bad.len() as u64;
            e.hash = *blake3::hash(&bad).as_bytes();
            *entry(entries, &e.data) = bad.clone();
        });
        refused(bytes, &["4100", "4096"]);
    }

    #[test]
    fn an_edit_outside_its_claims_is_refused_when_the_mod_is_opened() {
        let game = Game::new();
        let bytes = with_index(two_pieces(&game), |index, _| {
            index.chunks[0].edits[0].claims = vec![0..50];
        });
        refused(bytes, &["outside every range"]);
    }

    #[test]
    fn edits_over_1_gib_in_all_are_refused() {
        let game = Game::new();
        let bytes = mod_changing(
            &game,
            "test.large",
            &[
                ("a", 0, 0..8, 1),
                ("b", 0, 9..10, 1),
                ("a", 1, 0..8, 1),
                ("b", 1, 9..10, 1),
                ("a", 2, 0..8, 1),
            ],
        );
        let bytes = with_index(bytes, |index, _| {
            for e in index.chunks.iter_mut().flat_map(|c| &mut c.edits) {
                e.size = 256 << 20;
            }
        });
        refused(bytes, &["1 GiB"]);
    }

    #[test]
    fn a_folder_or_a_plain_zip_is_not_a_mod() {
        let game = Game::new();
        let refusal = Mod::open(game.path()).expect_err("a folder is refused").0;
        assert!(
            refusal.contains("is a folder, not a mod file"),
            "{refusal:?}"
        );
        refused(zip::write(&[("readme.txt", b"hello")]), &["mod.toml"]);
        assert!(Mod::read(b"PK not a zip at all".to_vec()).is_err());
        assert!(Mod::open(&game.path().join("packs.bin")).is_err());
    }

    /// A device or a pipe is refused before it is read: reading one may
    /// never end.
    #[cfg(unix)]
    #[test]
    fn a_file_that_is_not_a_regular_file_is_not_opened() {
        let refusal = Mod::open(Path::new("/dev/null"))
            .expect_err("a device is refused")
            .0;
        assert_eq!(
            refusal,
            "\"/dev/null\" is not a regular file (it may be a pipe or a device), so it is not a \
             mod file."
        );
    }

    #[test]
    fn a_mod_file_opens_from_disk() {
        let game = Game::new();
        let bytes = two_pieces(&game);
        let path = game.path().join("two.larp");
        std::fs::write(&path, &bytes).unwrap();
        let m = Mod::open(&path).unwrap();
        assert_eq!(m.file_hash, *blake3::hash(&bytes).as_bytes());
        assert!(Mod::open(&game.path().join("missing.larp")).is_err());
    }

    #[test]
    fn a_file_of_4_gib_is_refused_before_it_is_read() {
        let game = Game::new();
        let path = game.path().join("huge.larp");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(4 << 30).unwrap(); // sparse: nothing is written
        let refusal = Mod::open(&path).expect_err("the file is refused").0;
        assert!(refusal.contains("4 GiB"), "{refusal:?}");
    }

    #[test]
    fn the_same_input_gives_the_same_file() {
        let game = Game::new();
        assert_eq!(two_pieces(&game), two_pieces(&Game::new()));
    }

    #[test]
    fn a_grown_chunk_is_built_read_back_and_applies() {
        let game = Game::new();
        let (at, original) = game.chunk(0);
        let replacement = testkit::grown(0, 100, 0xaa);
        let mut builder = Builder::new(manifest("test.grown"));
        builder.piece_needing("tail", "Tail", &[crate::GROW]);
        builder.piece("ears", "Ears");
        let mut both = replacement.clone();
        both[..100].fill(0xbb);
        builder
            .chunk(
                at,
                &original,
                &both,
                &[("tail", vec![4000..4196]), ("ears", vec![0..100])],
            )
            .unwrap();
        let bytes = builder.finish().unwrap();
        let m = Mod::read(bytes).unwrap();
        assert_eq!(m.manifest.needs, ["grow"]);
        let chunk = &m.index.chunks[0];
        assert_eq!(
            (chunk.decoded_size, chunk.grown_size, chunk.edited_size()),
            (4096, Some(4196), 4196)
        );
        // The fingerprint is of the game's own bytes.
        assert_eq!(
            chunk.source,
            Source::Game {
                original: *blake3::hash(&original).as_bytes()
            }
        );
        assert_eq!(chunk.growing_edit(), Some(0));
        assert_eq!(chunk.edits[0].claims, [4000..4196]);
        assert_eq!(chunk.edits[1].claims, [0..100]);

        // The game's bytes, then zeros: the edits give the new bytes.
        let mut out = original.clone();
        out.resize(4196, 0);
        for i in 0..chunk.edits.len() {
            edit::apply(&m.edit(0, i), &mut out).unwrap();
        }
        assert_eq!(out, both);
        // No run writes the new bytes that are zero.
        let mut marked = original;
        marked.resize(4196, 0xff);
        edit::apply(&m.edit(0, 0), &mut marked).unwrap();
        assert!(marked[4146..].iter().all(|&b| b == 0xff));
        assert!(marked[4096..4146].iter().all(|&b| b == 0xaa));
    }

    #[test]
    fn the_builder_refuses_a_growth_it_cannot_write() {
        let game = Game::new();
        let (at, original) = game.chunk(0);
        let longer = testkit::grown(0, 100, 0xaa);
        let try_chunk = |replacement: &[u8], owners: &[(&str, Vec<Claim>)], needs: &[&str]| {
            let mut builder = Builder::new(manifest("test.grow"));
            builder.piece_needing("tail", "Tail", needs);
            builder.piece("ears", "Ears");
            builder
                .chunk(at.clone(), &original, replacement, owners)
                .expect_err("the chunk is refused")
                .0
        };
        let says = |refusal: String, words: &[&str]| {
            for word in words {
                assert!(refusal.contains(word), "{refusal:?} does not name {word:?}");
            }
        };
        let grow = &[crate::GROW][..];
        says(
            try_chunk(&original[..4000], &[("tail", vec![0..4000])], grow),
            &["4000 long", "the game's are 4096", "never shorter"],
        );
        says(
            try_chunk(&longer, &[("tail", vec![4000..4096])], grow),
            &["4196 long", "no piece claims", "from byte 4096"],
        );
        says(
            try_chunk(&longer, &[("tail", vec![4000..4150])], grow),
            &["\"tail\"", "but not every byte from there to 4196"],
        );
        says(
            try_chunk(&longer, &[("tail", vec![4000..4196])], &[]),
            &["\"tail\"", "does not need \"grow\""],
        );
        says(
            try_chunk(
                &longer,
                &[("tail", vec![4000..4150]), ("ears", vec![4150..4196])],
                grow,
            ),
            &["but not every byte from there to 4196"],
        );
        // New bytes that are all zero, and nothing else changed in the
        // growing piece's claims: there is no byte to write.
        let mut zeros = original.clone();
        zeros.resize(4196, 0);
        zeros[0] ^= 1;
        says(
            try_chunk(
                &zeros,
                &[("tail", vec![4000..4196]), ("ears", vec![0..100])],
                grow,
            ),
            &["\"tail\"", "all zero"],
        );
        // Over 256 MiB.
        let huge = vec![0u8; (256 << 20) + 1];
        says(
            try_chunk(&huge, &[("tail", vec![0..(256 << 20) + 1])], grow),
            &["268435457 long", "at most 256 MiB"],
        );
    }

    #[test]
    fn a_grown_size_over_the_limit_is_refused_before_any_edit_is_inflated() {
        let game = Game::new();
        let bytes = testkit::mod_growing(&game, "test.grown", 0, 100, 0xaa, false);
        // The edit is damaged, so a reader that inflated it first would
        // refuse it for that.
        let bytes = rewritten(bytes, |entries| {
            *entry(entries, "data/0001-tail.edit") = b"not zlib at all".to_vec();
            let index = String::from_utf8(entry(entries, "index.toml").clone()).unwrap();
            assert!(index.contains("grown_size = 4196\n"));
            *entry(entries, "index.toml") = index
                .replace("grown_size = 4196\n", "grown_size = 268435457\n")
                .into_bytes();
        });
        refused(bytes, &["`grown_size` as 268435457"]);
    }

    #[test]
    fn an_edit_that_runs_past_the_grown_size_is_refused() {
        let game = Game::new();
        let bytes = testkit::mod_growing(&game, "test.grown", 0, 100, 0xaa, false);
        // One run: skip 4196 (as LEB128, E4 20), one byte, which would lie
        // at byte 4196 of a chunk of 4196.
        let with_edit = |bytes: Vec<u8>, edit: Vec<u8>| {
            with_index(bytes, |index, entries| {
                let e = &mut index.chunks[0].edits[0];
                e.size = edit.len() as u64;
                e.hash = *blake3::hash(&edit).as_bytes();
                *entry(entries, &e.data) = edit;
            })
        };
        refused(
            with_edit(bytes, zlib(&[0xe4, 0x20, 1, 0x55])),
            &["writes up to byte 4197 of a chunk that is only 4196 bytes long"],
        );
        // The same run one byte earlier writes the last byte of the grown
        // chunk, which the edit claims.
        let bytes = testkit::mod_growing(&game, "test.grown", 0, 100, 0xaa, false);
        assert!(Mod::read(with_edit(bytes, zlib(&[0xe3, 0x20, 1, 0x55]))).is_ok());
    }

    #[test]
    fn an_appended_chunk_is_built_read_back_and_applies() {
        let game = Game::new();
        let after = game.chunk(0).0.file_size;
        let bytes = testkit::appended_bytes(64, 0xaa);
        let m = Mod::read(testkit::mod_appending(
            &game,
            "test.append",
            after,
            after + 10,
            &bytes,
            true,
        ))
        .unwrap();
        assert_eq!(m.manifest.needs, ["append"]);
        assert_eq!(m.index.pieces[0].needs, ["append"]);
        assert!(m.index.pieces[1].needs.is_empty());
        let chunk = &m.index.chunks[1];
        assert_eq!(
            (
                chunk.file.as_str(),
                chunk.file_size,
                chunk.offset,
                chunk.source_size,
                chunk.decoded_size,
                &chunk.decoding,
                chunk.grown_size,
                chunk.source,
            ),
            (
                "packs.bin",
                after,
                after + 10,
                64,
                64,
                &Decoding::Stored,
                None,
                Source::Appended { after }
            )
        );
        assert_eq!(chunk.edits.len(), 1);
        assert_eq!(chunk.edits[0].piece, "tail");
        assert_eq!(chunk.edits[0].claims, [0..64]);
        // The ears' chunk is the game's, with its fingerprint.
        let (_, original) = game.chunk(0);
        assert_eq!(
            m.index.chunks[0].source,
            Source::Game {
                original: *blake3::hash(&original).as_bytes()
            }
        );

        // Zeros, with the edit applied, give the bytes; no run writes the
        // zero bytes at the end.
        let mut out = vec![0; 64];
        edit::apply(&m.edit(1, 0), &mut out).unwrap();
        assert_eq!(out, bytes);
        let mut marked = vec![0xff; 64];
        edit::apply(&m.edit(1, 0), &mut marked).unwrap();
        assert!(marked[48..].iter().all(|&b| b == 0xff));

        // The index says it is appended, where `original` would be, and
        // gives no `original` for it.
        let text = String::from_utf8(
            entry(
                &mut testkit::entries(testkit::mod_appending(
                    &game,
                    "test.append",
                    after,
                    after,
                    &bytes,
                    false,
                )),
                "index.toml",
            )
            .clone(),
        )
        .unwrap();
        assert!(
            text.contains(&format!(
                "decoding = \"stored\"\nappended = true\nafter = {after}\n"
            )),
            "{text}"
        );
        assert!(!text.contains("original"), "{text}");
    }

    #[test]
    fn the_builder_refuses_an_appended_chunk_it_cannot_write() {
        let game = Game::new();
        let after = game.chunk(0).0.file_size;
        let bytes = testkit::appended_bytes(64, 0xaa);
        let try_append = |offset: u64, bytes: &[u8], owner: &str, needs: &[&str]| {
            let mut builder = Builder::new(manifest("test.append"));
            builder.piece_needing("tail", "Tail", needs);
            builder
                .appended("packs.bin", after, offset, bytes, owner)
                .expect_err("the chunk is refused")
                .0
        };
        let says = |refusal: String, words: &[&str]| {
            for word in words {
                assert!(refusal.contains(word), "{refusal:?} does not name {word:?}");
            }
        };
        let append = &[crate::APPEND][..];
        says(
            try_append(after - 1, &bytes, "tail", append),
            &[
                &format!("from byte {}", after - 1),
                &format!("{after} bytes long"),
                "past its end",
            ],
        );
        says(try_append(after, &[], "tail", append), &["no bytes"]);
        says(
            try_append(after, &[0; 64], "tail", append),
            &["all zero", "no edit"],
        );
        says(
            try_append(after, &bytes, "mane", append),
            &["\"mane\"", "no such piece"],
        );
        says(
            try_append(after, &bytes, "tail", &[crate::GROW]),
            &["\"tail\"", "does not need \"append\""],
        );
        // Over 256 MiB: refused before any memory is set aside for it.
        let huge = vec![1u8; (256 << 20) + 1];
        says(
            try_append(after, &huge, "tail", append),
            &["268435457", "at most 256 MiB"],
        );
        // The file's key is written as a key.
        let mut builder = Builder::new(manifest("test.append"));
        builder.piece_needing("tail", "Tail", append);
        builder
            .appended(r"G:\.\Packs.BIN", after, after, &bytes, "tail")
            .unwrap();
        let m = Mod::read(builder.finish().unwrap()).unwrap();
        assert_eq!(m.index.chunks[0].file, "packs.bin");
    }

    /// A builder with the pieces `tail` and `ears`, `tail` writing 0xAA over
    /// bytes 0 to 99 of chunk 0.
    fn tail_edited(game: &Game) -> Builder {
        let (at, original) = game.chunk(0);
        let mut replacement = original.clone();
        replacement[..100].fill(0xaa);
        let mut builder = Builder::new(manifest("test.hold"));
        builder.piece("tail", "Tail");
        builder.piece("ears", "Ears");
        builder
            .chunk(at, &original, &replacement, &[("tail", vec![0..100])])
            .unwrap();
        builder
    }

    #[test]
    fn a_hold_is_built_read_back_and_has_no_entry() {
        let game = Game::new();
        let (at, original) = game.chunk(1);
        let mut builder = tail_edited(&game);
        builder
            .hold(at.clone(), &original, "tail", &[40..64, 0..8, 8..20])
            .unwrap();
        let bytes = builder.finish().unwrap();
        let m = Mod::read(bytes.clone()).unwrap();
        // `ears` has nothing, so it is left out.
        assert_eq!(m.index.pieces.len(), 1);
        assert_eq!(m.index.chunks.len(), 2);
        let chunk = &m.index.chunks[1];
        assert_eq!(
            (chunk.offset, chunk.source_size, chunk.decoded_size),
            (at.offset, at.source_size, 4096)
        );
        assert_eq!((&chunk.decoding, chunk.grown_size), (&Decoding::Zlib, None));
        assert_eq!(
            chunk.source,
            Source::Game {
                original: *blake3::hash(&original).as_bytes()
            }
        );
        // The claims sorted and joined where they touch.
        assert_eq!(chunk.edits, [EditRef::hold("tail", vec![0..20, 40..64])]);
        let data: Vec<String> = testkit::entries(bytes)
            .into_iter()
            .map(|(name, _)| name)
            .filter(|name| name.starts_with("data/"))
            .collect();
        assert_eq!(data, ["data/0001-tail.edit"]);
    }

    #[test]
    fn a_hold_joins_the_chunk_added_at_its_place() {
        let game = Game::new();
        let (at, original) = game.chunk(1);
        let mut replacement = original.clone();
        replacement[200..300].fill(0xbb);
        let mut builder = tail_edited(&game);
        builder
            .chunk(
                at.clone(),
                &original,
                &replacement,
                &[("ears", vec![200..300])],
            )
            .unwrap();
        builder.hold(at, &original, "tail", &[0..200]).unwrap();
        let m = Mod::read(builder.finish().unwrap()).unwrap();
        assert_eq!(m.index.chunks.len(), 2);
        let edits = &m.index.chunks[1].edits;
        assert_eq!(edits.len(), 2);
        assert_eq!((edits[0].piece.as_str(), edits[0].holds()), ("ears", false));
        assert_eq!(edits[1], EditRef::hold("tail", vec![0..200]));
        // The hold changes nothing: the edits give the ears' bytes alone.
        let mut out = original;
        edit::apply(&m.edit(1, 0), &mut out).unwrap();
        assert_eq!(out, replacement);
    }

    #[test]
    fn the_builder_refuses_a_hold_it_cannot_write() {
        let game = Game::new();
        let (at, original) = game.chunk(1);
        let mut replacement = original.clone();
        replacement[200..300].fill(0xbb);
        // Chunk 1 already holds the ears' edit of bytes 200 to 299.
        let builder = || {
            let mut builder = tail_edited(&game);
            builder
                .chunk(
                    at.clone(),
                    &original,
                    &replacement,
                    &[("ears", vec![200..300])],
                )
                .unwrap();
            builder
        };
        let says = |refusal: Refusal, words: &[&str]| {
            for word in words {
                assert!(
                    refusal.0.contains(word),
                    "{:?} does not name {word:?}",
                    refusal.0
                );
            }
        };
        let place = format!("the chunk of \"packs.bin\" at offset {}", at.offset);
        let mut b = builder();
        says(
            b.hold(at.clone(), &original, "mane", &[0..10]).unwrap_err(),
            &["\"mane\"", "no such piece"],
        );
        says(
            b.hold(at.clone(), &original, "tail", &[5..5]).unwrap_err(),
            &["\"tail\"", "holds no bytes"],
        );
        says(
            b.hold(at.clone(), &original, "tail", &[4000..4097])
                .unwrap_err(),
            &["\"tail\"", "up to 4097", "only 4096 bytes long"],
        );
        says(
            b.hold(at.clone(), &original, "tail", &[]).unwrap_err(),
            &["\"tail\"", "no claim", &place],
        );
        says(
            b.hold(at.clone(), &original, "tail", &[150..250])
                .unwrap_err(),
            &[
                "\"ears\"",
                "\"tail\"",
                "byte 200",
                &place,
                "no two pieces claim the same bytes",
            ],
        );
        says(
            b.hold(at.clone(), &original, "ears", &[0..100])
                .unwrap_err(),
            &["\"ears\"", "already has an edit in", "at most one edit"],
        );
        // The same place, but bytes other than the chunk's own.
        let mut other = original.clone();
        other[0] ^= 1;
        says(
            b.hold(at.clone(), &other, "tail", &[0..100]).unwrap_err(),
            &[&place, "another request", "the same request"],
        );
        // Nor in a chunk whose decoding an extension names.
        let extended = ChunkAt {
            decoding: Decoding::Extension(testkit::extension_name()),
            ..game.chunk(2).0
        };
        says(
            b.hold(extended, &original, "tail", &[0..10]).unwrap_err(),
            &["\"tail\"", "a decoding an extension names", "has no hold"],
        );
        // Nothing refused changed the builder.
        b.hold(at.clone(), &original, "tail", &[0..100]).unwrap();
        let m = Mod::read(b.finish().unwrap()).unwrap();
        assert_eq!(m.index.chunks[1].edits.len(), 2);

        // A piece whose every edit is a hold changes nothing: not built.
        let mut b = builder();
        let (at2, original2) = game.chunk(2);
        b.piece("horns", "Horns");
        b.hold(at2, &original2, "horns", &[0..10]).unwrap();
        says(
            b.finish().unwrap_err(),
            &["\"horns\"", "every edit of it is a hold", "changes none"],
        );
    }

    /// The bytes the `made` tables of the tests give their entry: made up,
    /// as what an extension reads would be.
    const MADE: &[u8] = b"made-up lists an extension reads";

    #[test]
    fn a_made_chunk_is_built_read_back_and_its_entry_inflates() {
        let game = Game::new();
        let after = game.chunk(0).0.file_size;
        let kind = testkit::extension_name();
        let bytes = testkit::mod_made(&game, "test.made", after, &kind, Some(MADE), true);
        let m = Mod::read(bytes.clone()).unwrap();
        assert_eq!(m.manifest.needs, ["append", kind.as_str()]);
        assert_eq!(m.index.pieces[0].needs, ["append", kind.as_str()]);
        let chunk = &m.index.chunks[1];
        assert_eq!(
            (
                chunk.offset,
                chunk.source_size,
                chunk.decoded_size,
                &chunk.decoding,
                chunk.source
            ),
            (after, 64, 64, &Decoding::Stored, Source::Appended { after })
        );
        assert_eq!(chunk.edits.len(), 1);
        assert_eq!(chunk.edits[0].claims, [0..64]);
        let made = chunk.made.as_ref().expect("the chunk is made");
        let table = testkit::made_table(&kind);
        assert_eq!((&made.kind, &made.keys), (&table.kind, &table.keys));
        // The entry is named for the chunk and the piece, and is one zlib
        // stream with the size and BLAKE3 the index gives.
        let data = made.data.as_ref().expect("the table names an entry");
        assert_eq!(data.data, "data/0002-tail.made");
        let stored = entry(&mut testkit::entries(bytes), &data.data).clone();
        assert_eq!(data.size, stored.len() as u64);
        assert_eq!(data.hash, *blake3::hash(&stored).as_bytes());
        assert_eq!(m.made_data(chunk).unwrap(), Some(MADE.to_vec()));
        assert_eq!(m.made_data(&m.index.chunks[0]).unwrap(), None);
        // The edit writes the runs given, over whatever the chunk starts as.
        let mut out = vec![0x55; 64];
        edit::apply(&m.edit(1, 0), &mut out).unwrap();
        let mut expected = vec![0x55; 64];
        expected[..16].fill(0xaa);
        expected[32..48].fill(0xbb);
        assert_eq!(out, expected);

        // A table with no entry: nothing to inflate.
        let m = Mod::read(testkit::mod_made(
            &game,
            "test.made",
            after,
            &kind,
            None,
            false,
        ))
        .unwrap();
        let chunk = &m.index.chunks[0];
        assert_eq!(chunk.made, Some(testkit::made_table(&kind)));
        assert_eq!(m.made_data(chunk).unwrap(), None);

        // An edit of a single run of one byte, which may be the byte the
        // chunk starts as: the builder takes the runs as given.
        let mut builder = Builder::new(manifest("test.made"));
        builder.piece_needing("tail", "Tail", &[crate::APPEND, &kind]);
        builder
            .appended_made(
                made_at(after, 4096),
                &[(0, &[0])],
                "tail",
                testkit::made_table(&kind),
                Some(&[]),
            )
            .unwrap();
        let m = Mod::read(builder.finish().unwrap()).unwrap();
        let chunk = &m.index.chunks[0];
        assert_eq!(m.made_data(chunk).unwrap(), Some(Vec::new()));
        let mut out = vec![7; 4096];
        edit::apply(&m.edit(0, 0), &mut out).unwrap();
        assert_eq!((out[0], &out[1..]), (0, &[7; 4095][..]));
    }

    /// Where the builder's tests put an appended chunk of `size` bytes: past
    /// the end of `packs.bin`, which is `after` bytes long.
    fn made_at(after: u64, size: u32) -> ChunkAt {
        ChunkAt {
            file: "packs.bin".into(),
            file_size: after,
            offset: after,
            source_size: size,
            decoding: Decoding::Stored,
        }
    }

    #[test]
    fn the_builder_refuses_a_made_chunk_it_cannot_write() {
        let game = Game::new();
        let after = game.chunk(0).0.file_size;
        let kind = testkit::extension_name();
        let mut b = Builder::new(manifest("test.made"));
        b.piece_needing("tail", "Tail", &[crate::APPEND, &kind]);
        b.piece_needing("mane", "Mane", &[&kind]);
        b.piece_needing("horn", "Horn", &[crate::APPEND]);
        let runs: &[(u32, &[u8])] = &[(0, &[1; 8])];
        let table = || testkit::made_table(&kind);
        let says = |refusal: Refusal, words: &[&str]| {
            for word in words {
                assert!(
                    refusal.0.contains(word),
                    "{:?} does not name {word:?}",
                    refusal.0
                );
            }
        };
        // The place.
        let zlib_at = ChunkAt {
            decoding: Decoding::Zlib,
            ..made_at(after, 64)
        };
        says(
            b.appended_made(zlib_at, runs, "tail", table(), None)
                .unwrap_err(),
            &["\"zlib\"", "\"stored\""],
        );
        let below = ChunkAt {
            offset: after - 1,
            ..made_at(after, 64)
        };
        says(
            b.appended_made(below, runs, "tail", table(), None)
                .unwrap_err(),
            &[&format!("from byte {}", after - 1), "past its end"],
        );
        says(
            b.appended_made(made_at(after, 0), runs, "tail", table(), None)
                .unwrap_err(),
            &["no bytes"],
        );
        // Over 256 MiB: refused before any memory is set aside for it.
        says(
            b.appended_made(made_at(after, (256 << 20) + 1), runs, "tail", table(), None)
                .unwrap_err(),
            &["268435457", "at most 256 MiB"],
        );
        // The owner.
        let at = || made_at(after, 64);
        says(
            b.appended_made(at(), runs, "body", table(), None)
                .unwrap_err(),
            &["\"body\"", "no such piece"],
        );
        says(
            b.appended_made(at(), runs, "mane", table(), None)
                .unwrap_err(),
            &["\"mane\"", "does not need \"append\""],
        );
        says(
            b.appended_made(at(), runs, "horn", table(), None)
                .unwrap_err(),
            &["\"horn\"", &format!("does not need {kind:?}")],
        );
        // The table: the builder names the entry itself, and the table's
        // shape is the index's.
        let mut named = table();
        named.data = Some(index::DataRef {
            data: "data/x.made".into(),
            size: 1,
            hash: [0; 32],
        });
        says(
            b.appended_made(at(), runs, "tail", named, None)
                .unwrap_err(),
            &["already names an entry"],
        );
        let mut plain = table();
        plain.kind = "append".into();
        says(
            b.appended_made(at(), runs, "tail", plain, None)
                .unwrap_err(),
            &["\"append\"", "is not an extension's name"],
        );
        let mut many = table();
        for n in 0..15 {
            many.keys
                .insert(format!("k{n:02}"), toml::Value::Integer(n));
        }
        says(
            b.appended_made(at(), runs, "tail", many, None).unwrap_err(),
            &["17 keys", "at most 16"],
        );
        let mut float = table();
        float.keys.insert("side".into(), toml::Value::Float(1.5));
        says(
            b.appended_made(at(), runs, "tail", float, None)
                .unwrap_err(),
            &["`made.side`", "a float"],
        );
        // The runs: at least one, none empty, in order, apart, inside.
        for (runs, words) in [
            (&[][..], &["no run"][..]),
            (&[(0, &[][..])][..], &["a run of no bytes"][..]),
            (
                &[(10, &[1; 4][..]), (0, &[1; 4][..])][..],
                &["out of order"][..],
            ),
            (
                &[(0, &[1; 4][..]), (2, &[1; 4][..])][..],
                &["out of order or share bytes"][..],
            ),
            (
                &[(0, &[1; 4][..]), (4, &[1; 4][..])][..],
                &["touch at byte 4", "one run"][..],
            ),
            (&[(60, &[1; 8][..])][..], &["up to byte 68", "64 bytes"][..]),
        ] {
            says(
                b.appended_made(at(), runs, "tail", table(), None)
                    .unwrap_err(),
                words,
            );
        }
        // An entry that inflates to more than 256 MiB.
        let huge = vec![0u8; (256 << 20) + 1];
        says(
            b.appended_made(at(), runs, "tail", table(), Some(&huge))
                .unwrap_err(),
            &["268435457", "at most 268435456"],
        );
        // Nothing refused changed the builder.
        b.appended_made(at(), runs, "tail", table(), Some(MADE))
            .unwrap();
        let m = Mod::read(b.finish().unwrap()).unwrap();
        assert_eq!(m.index.chunks.len(), 1);
        assert_eq!(m.index.pieces.len(), 1);
        let data: Vec<String> = m.archive.names().map(str::to_owned).collect();
        assert_eq!(
            data,
            [
                "mimetype",
                "mod.toml",
                "index.toml",
                "data/0001-tail.edit",
                "data/0001-tail.made"
            ]
        );
    }

    #[test]
    fn a_made_entry_is_checked_as_an_edit_s_when_read_and_inflated_only_when_asked() {
        let game = Game::new();
        let after = game.chunk(0).0.file_size;
        let kind = testkit::extension_name();
        let base = || testkit::mod_made(&game, "test.made", after, &kind, Some(MADE), true);
        let name = "data/0002-tail.made";
        let bytes = rewritten(base(), |entries| {
            let data = entry(entries, name);
            let last = data.len() - 1;
            data[last] ^= 1;
        });
        refused(bytes, &[name, "hash"]);
        let bytes = rewritten(base(), |entries| entry(entries, name).push(0));
        refused(bytes, &[name, "bytes"]);
        let bytes = rewritten(base(), |entries| entries.retain(|(n, _)| n != name));
        refused(bytes, &[name, "does not hold it"]);

        // Its size counts in the 1 GiB of all edits: three edits and the
        // entry of 256 MiB each are 1 GiB, and the appended chunk's edit
        // passes it.
        let mut builder = Builder::new(manifest("test.made"));
        builder.piece_needing("tail", "Tail", &[crate::APPEND, &kind]);
        builder.piece("ears", "Ears");
        for n in 0..3 {
            let (at, original) = game.chunk(n);
            let mut replacement = original.clone();
            replacement[0] ^= 1;
            builder
                .chunk(at, &original, &replacement, &[("ears", vec![0..1])])
                .unwrap();
        }
        builder
            .appended_made(
                made_at(after, 64),
                &testkit::MADE_RUNS,
                "tail",
                testkit::made_table(&kind),
                Some(MADE),
            )
            .unwrap();
        let bytes = with_index(builder.finish().unwrap(), |index, _| {
            for e in index.chunks.iter_mut().flat_map(|c| &mut c.edits) {
                e.size = 256 << 20;
            }
            index.chunks[3]
                .made
                .as_mut()
                .unwrap()
                .data
                .as_mut()
                .unwrap()
                .size = 256 << 20;
        });
        refused(bytes, &["1 GiB"]);

        // An entry that is not a zlib stream, with its size and hash right,
        // is read; it is inflated only when asked for, and then refused.
        let bad = b"not a zlib stream".to_vec();
        let bytes = with_index(base(), |index, entries| {
            let data = index.chunks[1]
                .made
                .as_mut()
                .unwrap()
                .data
                .as_mut()
                .unwrap();
            data.size = bad.len() as u64;
            data.hash = *blake3::hash(&bad).as_bytes();
            *entry(entries, name) = bad.clone();
        });
        let m = Mod::read(bytes).unwrap();
        let refusal = m.made_data(&m.index.chunks[1]).unwrap_err().0;
        for word in [name, "damaged", "268435456"] {
            assert!(refusal.contains(word), "{refusal:?} does not name {word:?}");
        }
        // Nor one that inflates past 268,435,456 bytes.
        let big = zlib(&vec![0u8; (256 << 20) + 1]);
        let bytes = with_index(base(), |index, entries| {
            let data = index.chunks[1]
                .made
                .as_mut()
                .unwrap()
                .data
                .as_mut()
                .unwrap();
            data.size = big.len() as u64;
            data.hash = *blake3::hash(&big).as_bytes();
            *entry(entries, name) = big.clone();
        });
        let m = Mod::read(bytes).unwrap();
        assert!(m.made_data(&m.index.chunks[1]).is_err());
        // Nor a chunk of another mod's index.
        let other = Mod::read(base()).unwrap();
        let mut elsewhere = other.index.chunks[1].clone();
        elsewhere.made.as_mut().unwrap().data.as_mut().unwrap().data = "data/0009-tail.made".into();
        assert!(other.made_data(&elsewhere).is_err());
    }
}
