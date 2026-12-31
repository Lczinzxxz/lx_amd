//! The archive profile of a `.larp` file: a ZIP archive narrowed so that
//! every reader sees the same files in it.
//!
//! General ZIP readers disagree about what an archive holds when it has
//! bytes they do not expect, so this reader refuses everything outside the
//! profile rather than interpret it. The central directory is the
//! authority, and the file must be laid out exactly as it says: the local
//! headers and their data fill the file from byte 0 to the central
//! directory, in the directory's order, with no gaps and no overlaps; the
//! directory runs to the end record, and the end record (with no comment)
//! ends the file.
//!
//! Each entry is stored or Deflate (method 0 or 8), with flags 0 or
//! `0x0800` (a UTF-8 name: no encryption, no data descriptor), no extra
//! field and no comment, on disk 0, and is a plain file whatever host it
//! names (no symbolic link, folder or other file type in its external
//! attributes). Its local header repeats the central one's name, method,
//! flags, CRC-32 and sizes. Its name is a relative path of at most 255
//! bytes of UTF-8 (beyond ASCII only with the `0x0800` flag), with no `\`,
//! no control character, no empty, `.` or `..` part and no trailing `/`,
//! unique even when ASCII case is ignored, and not one of the files system
//! tools leave behind (`__MACOSX`, `.DS_Store`, `Thumbs.db`). The first
//! entry is `mimetype`, stored, holding exactly [`MIMETYPE`], so that a
//! file manager finds the type at byte 38. ZIP64 is not part of format 0:
//! a mod is at most 4 GiB − 1 bytes, with at most 65 534 entries of at most
//! 256 MiB each.

use std::collections::HashMap;
use std::ops::Range;

use crate::Refusal;

/// The content of the first entry, `mimetype`, of every mod.
pub const MIMETYPE: &str = "application/vnd.larp.mod+zip";

/// The name of the first entry.
const MIMETYPE_NAME: &str = "mimetype";

/// The largest entry, in bytes, packed or unpacked.
const MAX_ENTRY: u32 = 256 << 20;

/// The longest entry name, in bytes.
const MAX_NAME: usize = 255;

const LOCAL_SIG: u32 = 0x0403_4b50;
const CENTRAL_SIG: u32 = 0x0201_4b50;
const END_SIG: u32 = 0x0605_4b50;
const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;

const LOCAL_LEN: usize = 30;
const CENTRAL_LEN: usize = 46;
const END_LEN: usize = 22;
const ZIP64_LOCATOR_LEN: usize = 20;

const STORED: u16 = 0;
const DEFLATE: u16 = 8;
const UTF8_FLAG: u16 = 0x0800;
/// ZIP 2.0: what stored and Deflate entries need.
const VERSION: u16 = 20;
/// 1980-01-01 00:00 in DOS form, the earliest a ZIP can say.
const DOS_TIME: u16 = 0;
const DOS_DATE: u16 = (1 << 5) | 1;

/// Files that system tools add to folders and archives on their own.
const LEFT_BEHIND: [&str; 3] = ["__MACOSX", ".DS_Store", "Thumbs.db"];

/// A mod file read whole into memory, its layout checked against the
/// profile, and every entry's CRC-32 checked.
pub struct Archive {
    bytes: Vec<u8>,
    /// In file order.
    entries: Vec<Entry>,
    by_name: HashMap<String, usize>,
}

/// One entry of an [`Archive`]: what the central directory says of it, and
/// where its data lies in the file.
struct Entry {
    name: String,
    method: u16,
    size: u32,
    data: Range<usize>,
}

/// An entry as the central directory gives it.
struct Central {
    name: String,
    flags: u16,
    method: u16,
    crc: u32,
    packed: u32,
    size: u32,
    offset: u32,
}

impl Archive {
    /// Reads a whole mod file, refusing anything outside the profile.
    pub fn read(bytes: Vec<u8>) -> Result<Archive, Refusal> {
        if u32::try_from(bytes.len()).is_err() {
            return Err(too_large_for_format());
        }
        let end = find_end(&bytes)?;
        let disk = le16(&bytes, end + 4);
        let dir_disk = le16(&bytes, end + 6);
        let here = le16(&bytes, end + 8);
        let total = le16(&bytes, end + 10);
        let dir_size = le32(&bytes, end + 12);
        let dir_offset = le32(&bytes, end + 16);
        let zip64_locator =
            end >= ZIP64_LOCATOR_LEN && le32(&bytes, end - ZIP64_LOCATOR_LEN) == ZIP64_LOCATOR_SIG;
        if here == u16::MAX
            || total == u16::MAX
            || dir_size == u32::MAX
            || dir_offset == u32::MAX
            || zip64_locator
        {
            return Err(too_large_for_format());
        }
        if disk != 0 || dir_disk != 0 {
            return Err(spans_disks());
        }
        if here != total {
            return Err(Refusal::new(format!(
                "This mod's end record gives two different entry counts ({here} and {total}); the file may be damaged."
            )));
        }
        if u64::from(dir_offset) + u64::from(dir_size) != end as u64 {
            return Err(Refusal::new(
                "This mod has bytes between its central directory and its end record, or the two overlap; \
                 the file may be damaged or made to confuse tools.",
            ));
        }
        let dir_offset = dir_offset as usize;
        let central = read_central(&bytes, dir_offset..end, total)?;
        let by_name = check_unique(&central)?;
        let entries = read_locals(&bytes, &central, dir_offset)?;
        check_mimetype(&bytes, &entries)?;
        for (entry, c) in entries.iter().zip(&central) {
            let plain = match entry.method {
                STORED => &bytes[entry.data.clone()],
                _ => &inflate_entry(&bytes, entry)?[..],
            };
            if crc32(plain) != c.crc {
                return Err(Refusal::new(format!(
                    "The entry {:?} in this mod does not match its CRC-32 checksum, so it is damaged; \
                     get the mod again.",
                    entry.name
                )));
            }
        }
        Ok(Archive {
            bytes,
            entries,
            by_name,
        })
    }

    /// The names of the entries, in file order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.name.as_str())
    }

    /// The bytes of the entry named `name`: a copy if it is stored, inflated
    /// to its declared size if it is Deflate.
    pub fn get(&self, name: &str) -> Result<Vec<u8>, Refusal> {
        let entry = self
            .by_name
            .get(name)
            .map(|&i| &self.entries[i])
            .ok_or_else(|| Refusal::new(format!("This mod has no entry named {name:?}.")))?;
        match entry.method {
            STORED => Ok(self.bytes[entry.data.clone()].to_vec()),
            _ => inflate_entry(&self.bytes, entry),
        }
    }

    /// The declared unpacked size of the entry named `name`, if there is one.
    pub fn size(&self, name: &str) -> Option<u64> {
        self.by_name
            .get(name)
            .map(|&i| u64::from(self.entries[i].size))
    }
}

/// Finds the one end record, which must close the file with no comment.
/// Every place a reader searching from the end could take for an end record
/// is looked at, so that two of them are refused rather than one chosen.
fn find_end(bytes: &[u8]) -> Result<usize, Refusal> {
    if bytes.len() < END_LEN {
        return Err(no_end());
    }
    let (mut found, mut complete, mut seen) = (None, 0, false);
    for at in (0..=bytes.len() - END_LEN).rev() {
        if le32(bytes, at) != END_SIG {
            continue;
        }
        seen = true;
        // A record whose comment runs exactly to the end of the file.
        if at + END_LEN + le16(bytes, at + 20) as usize == bytes.len() {
            complete += 1;
            found.get_or_insert(at);
        }
    }
    match found {
        Some(_) if complete > 1 => Err(Refusal::new(
            "This mod has more than one ZIP end record, so different tools could see different files in it; \
             pack it again.",
        )),
        Some(at) if at + END_LEN != bytes.len() => Err(Refusal::new(
            "This mod has a comment after its ZIP end record, which the standard does not allow; pack it again.",
        )),
        Some(at) => Ok(at),
        None if seen => Err(Refusal::new(
            "This mod has bytes after its ZIP end record, which the standard does not allow; \
             pack it again, or get it again if something was added to it.",
        )),
        None => Err(no_end()),
    }
}

/// Reads the `total` records of the central directory, which fill `dir`
/// exactly, checking each against the profile.
fn read_central(bytes: &[u8], dir: Range<usize>, total: u16) -> Result<Vec<Central>, Refusal> {
    let miscounted = || {
        Refusal::new(format!(
            "This mod's end record counts {total} entries, but its central directory does not hold exactly \
             that many; the file may be damaged."
        ))
    };
    // Each record takes at least its fixed part, so the directory's size
    // bounds the count before anything is allocated by it.
    let mut list = Vec::with_capacity(usize::from(total).min(dir.len() / CENTRAL_LEN));
    let mut at = dir.start;
    for _ in 0..total {
        if at + CENTRAL_LEN > dir.end || le32(bytes, at) != CENTRAL_SIG {
            return Err(miscounted());
        }
        let flags = le16(bytes, at + 8);
        let method = le16(bytes, at + 10);
        let crc = le32(bytes, at + 16);
        let packed = le32(bytes, at + 20);
        let size = le32(bytes, at + 24);
        let name_len = le16(bytes, at + 28) as usize;
        let extra_len = le16(bytes, at + 30) as usize;
        let comment_len = le16(bytes, at + 32) as usize;
        let start_disk = le16(bytes, at + 34);
        let external = le32(bytes, at + 38);
        let offset = le32(bytes, at + 42);
        let next = at + CENTRAL_LEN + name_len + extra_len + comment_len;
        if next > dir.end {
            return Err(miscounted());
        }
        let name = check_name(&bytes[at + CENTRAL_LEN..at + CENTRAL_LEN + name_len])?;
        check_flags_and_method(&name, flags, method)?;
        if flags != UTF8_FLAG && !name.is_ascii() {
            // Without the flag, APPNOTE says the name is code page 437, and
            // other readers would list another name than this one.
            return Err(Refusal::new(format!(
                "The entry name {name:?} in this mod goes beyond ASCII, but the entry does not set the \
                 UTF-8 flag (0x0800), so other tools would read another name; pack the mod again."
            )));
        }
        if extra_len != 0 {
            return Err(Refusal::new(format!(
                "The entry {name:?} in this mod has an extra field, which the standard does not allow; \
                 pack the mod again."
            )));
        }
        if comment_len != 0 {
            return Err(Refusal::new(format!(
                "The entry {name:?} in this mod has a comment, which the standard does not allow; \
                 pack the mod again."
            )));
        }
        if start_disk != 0 {
            return Err(spans_disks());
        }
        if packed == u32::MAX || size == u32::MAX || offset == u32::MAX {
            return Err(too_large_for_format());
        }
        check_plain_file(&name, external)?;
        if size > MAX_ENTRY || packed > MAX_ENTRY {
            return Err(Refusal::new(format!(
                "The entry {name:?} in this mod is {} bytes, more than the 256 MiB an entry may hold.",
                size.max(packed)
            )));
        }
        if method == STORED && packed != size {
            return Err(Refusal::new(format!(
                "The stored entry {name:?} in this mod says it unpacks to {size} bytes but holds {packed}; \
                 the file may be damaged."
            )));
        }
        list.push(Central {
            name,
            flags,
            method,
            crc,
            packed,
            size,
            offset,
        });
        at = next;
    }
    if at != dir.end {
        return Err(miscounted());
    }
    Ok(list)
}

/// Checks that no two names are the same, even when ASCII case is ignored,
/// and gives each name's place in the list.
fn check_unique(central: &[Central]) -> Result<HashMap<String, usize>, Refusal> {
    let mut folded: HashMap<String, usize> = HashMap::with_capacity(central.len());
    for (i, c) in central.iter().enumerate() {
        if let Some(&j) = folded.get(&c.name.to_ascii_lowercase()) {
            let other = &central[j].name;
            return Err(Refusal::new(if *other == c.name {
                format!("The name {other:?} appears twice in this mod; pack it again.")
            } else {
                format!(
                    "The names {other:?} and {:?} in this mod differ only in upper and lower case, \
                     which some systems cannot tell apart; rename one of them.",
                    c.name
                )
            }));
        }
        folded.insert(c.name.to_ascii_lowercase(), i);
    }
    Ok(central
        .iter()
        .enumerate()
        .map(|(i, c)| (c.name.clone(), i))
        .collect())
}

/// Walks the local headers from byte 0 in the central directory's order,
/// checking that each agrees with its central record and that they and
/// their data fill the file up to the directory exactly.
fn read_locals(
    bytes: &[u8],
    central: &[Central],
    dir_offset: usize,
) -> Result<Vec<Entry>, Refusal> {
    let mut entries = Vec::with_capacity(central.len());
    let mut pos = 0;
    for (i, c) in central.iter().enumerate() {
        let name = &c.name;
        let at = c.offset as usize;
        if at != pos {
            return Err(Refusal::new(if i == 0 {
                "This mod has bytes before its first entry, which the standard does not allow; \
                 pack it again."
                    .to_owned()
            } else if at < pos {
                format!(
                    "The entry {name:?} in this mod overlaps the one before it; the file may be damaged \
                     or made to confuse tools."
                )
            } else {
                format!(
                    "This mod has unaccounted bytes before the entry {name:?}; the file may be damaged \
                     or made to confuse tools."
                )
            }));
        }
        let runs_into = || {
            Refusal::new(format!(
                "The entry {name:?} in this mod runs into its central directory; the file may be damaged."
            ))
        };
        if at + LOCAL_LEN > dir_offset {
            return Err(runs_into());
        }
        if le32(bytes, at) != LOCAL_SIG {
            return Err(Refusal::new(format!(
                "The entry {name:?} in this mod has no local header where the central directory says; \
                 the file may be damaged."
            )));
        }
        let name_len = le16(bytes, at + 26) as usize;
        if le16(bytes, at + 28) != 0 {
            return Err(Refusal::new(format!(
                "The entry {name:?} in this mod has an extra field, which the standard does not allow; \
                 pack the mod again."
            )));
        }
        let data_start = at + LOCAL_LEN + name_len;
        let data_end = data_start + c.packed as usize;
        if data_end > dir_offset {
            return Err(runs_into());
        }
        let disagreement = [
            (
                "name",
                bytes[at + LOCAL_LEN..data_start] != *name.as_bytes(),
            ),
            ("flags", le16(bytes, at + 6) != c.flags),
            ("method", le16(bytes, at + 8) != c.method),
            ("CRC-32", le32(bytes, at + 14) != c.crc),
            ("packed size", le32(bytes, at + 18) != c.packed),
            ("size", le32(bytes, at + 22) != c.size),
        ]
        .into_iter()
        .find(|&(_, differs)| differs);
        if let Some((what, _)) = disagreement {
            return Err(Refusal::new(format!(
                "The entry {name:?} in this mod has a local header that disagrees with the central directory \
                 about its {what}; the file may be damaged or made to confuse tools."
            )));
        }
        entries.push(Entry {
            name: name.clone(),
            method: c.method,
            size: c.size,
            data: data_start..data_end,
        });
        pos = data_end;
    }
    if pos != dir_offset {
        return Err(Refusal::new(
            "This mod has unaccounted bytes before its central directory; the file may be damaged \
             or made to confuse tools.",
        ));
    }
    Ok(entries)
}

/// Checks that the first entry is `mimetype`, stored, holding [`MIMETYPE`].
fn check_mimetype(bytes: &[u8], entries: &[Entry]) -> Result<(), Refusal> {
    let first = entries
        .first()
        .filter(|entry| entry.name == MIMETYPE_NAME)
        .ok_or_else(|| {
            Refusal::new(
                "This mod does not begin with the `mimetype` entry, so it is not a .larp file; \
                 pack it again with the larp packer.",
            )
        })?;
    if first.method != STORED {
        return Err(Refusal::new(
            "This mod's `mimetype` entry is compressed; it must be stored so a file manager can read it. \
             Pack the mod again.",
        ));
    }
    let content = &bytes[first.data.clone()];
    if content != MIMETYPE.as_bytes() {
        return Err(Refusal::new(format!(
            "This mod's `mimetype` entry reads {:?}, not {MIMETYPE:?}, so it is not a .larp mod.",
            String::from_utf8_lossy(content)
        )));
    }
    Ok(())
}

/// Checks an entry name against the profile and gives it as text.
fn check_name(raw: &[u8]) -> Result<String, Refusal> {
    if raw.is_empty() {
        return Err(Refusal::new(
            "This mod has an entry with an empty name; pack it again.",
        ));
    }
    if raw.len() > MAX_NAME {
        return Err(Refusal::new(format!(
            "An entry name in this mod is {} bytes long; names may be at most 255 bytes.",
            raw.len()
        )));
    }
    let name = std::str::from_utf8(raw).map_err(|_| {
        Refusal::new(format!(
            "The entry name {:?} in this mod is not valid UTF-8; names must be UTF-8 text.",
            String::from_utf8_lossy(raw)
        ))
    })?;
    let refuse = |why: &str| {
        Err(Refusal::new(format!(
            "The entry name {name:?} in this mod {why}"
        )))
    };
    if name.chars().any(char::is_control) {
        return refuse("holds a control character; rename the file.");
    }
    if name.contains('\\') {
        return refuse("holds a backslash; use `/` between folders.");
    }
    let drive = raw.len() >= 2 && raw[0].is_ascii_alphabetic() && raw[1] == b':';
    if name.starts_with('/') || drive {
        return refuse("is an absolute path; names must be relative to the mod.");
    }
    if name.ends_with('/') {
        return refuse("ends in `/`, which makes it a folder; a mod holds files only.");
    }
    if name
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return refuse(
            "has an empty, `.` or `..` part; names must lead straight to a file inside the mod.",
        );
    }
    if name.split('/').any(|part| {
        LEFT_BEHIND
            .iter()
            .any(|junk| part.eq_ignore_ascii_case(junk))
    }) {
        return refuse(
            "is a file a system tool leaves behind (__MACOSX, .DS_Store, Thumbs.db); \
             pack the mod again without it.",
        );
    }
    Ok(name.to_owned())
}

/// Checks that the external attributes make the entry a plain file for
/// every reader. Some readers honour the Unix file type and the MS-DOS
/// directory bit whatever host the entry says it was made on, so both are
/// checked for every host: the file type must be none or a regular file,
/// and the directory bit clear.
fn check_plain_file(name: &str, external: u32) -> Result<(), Refusal> {
    const DOS_DIRECTORY: u32 = 0x10;
    let refuse = |why: &str| {
        Err(Refusal::new(format!(
            "The entry {name:?} in this mod {why}"
        )))
    };
    match (external >> 16) & 0o170000 {
        0 | 0o100000 => {}
        0o120000 => return refuse("is a symbolic link; a mod holds files only."),
        0o040000 => return refuse("is marked as a folder; a mod holds files only."),
        _ => {
            return refuse(
                "is not a plain file (a device, pipe or socket); a mod holds files only.",
            );
        }
    }
    if external & DOS_DIRECTORY != 0 {
        return refuse("is marked as a folder; a mod holds files only.");
    }
    Ok(())
}

fn check_flags_and_method(name: &str, flags: u16, method: u16) -> Result<(), Refusal> {
    if flags != 0 && flags != UTF8_FLAG {
        return Err(Refusal::new(format!(
            "The entry {name:?} in this mod has ZIP flags {flags:#06x}; only 0 and 0x0800 (a UTF-8 name) \
             are allowed, so no encryption and no data descriptor. Pack the mod again."
        )));
    }
    if method != STORED && method != DEFLATE {
        return Err(Refusal::new(format!(
            "The entry {name:?} in this mod is packed with method {method}; only stored (0) and \
             Deflate (8) entries are allowed. Pack the mod again."
        )));
    }
    Ok(())
}

/// Inflates a Deflate entry, which must be one whole raw Deflate stream
/// unpacking to exactly its declared size (already capped at 256 MiB).
fn inflate_entry(bytes: &[u8], entry: &Entry) -> Result<Vec<u8>, Refusal> {
    inflate_raw(&bytes[entry.data.clone()], entry.size as usize).ok_or_else(|| {
        Refusal::new(format!(
            "The entry {:?} in this mod is not one whole Deflate stream of the {} bytes it declares; \
             the file may be damaged.",
            entry.name, entry.size
        ))
    })
}

/// Inflates a raw Deflate stream (no zlib header), or `None` if it is
/// damaged, has bytes after its end, or does not unpack to exactly `size`
/// bytes. The buffer grows as the stream needs it, up to one byte more than
/// `size`, so a stream that claims much and holds little costs little.
fn inflate_raw(stream: &[u8], size: usize) -> Option<Vec<u8>> {
    // A byte more than the size, so a longer stream shows as one.
    let room = size + 1;
    let mut out = vec![0u8; room.min(64 << 10)];
    let mut state = zlib_rs::Inflate::new(false, 15);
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
    (out.len() == size).then_some(out)
}

/// Writes a mod file: a first `mimetype` entry, then `entries` stored, in
/// the order given. The output depends on nothing but the input: every
/// entry has version 20, flags `0x0800`, the time 1980-01-01 00:00, no
/// extra field and no comment. The names are not checked here; a name
/// [`Archive::read`] refuses makes a file it refuses.
///
/// Panics if the file would reach 4 GiB or hold 65 535 entries, which no
/// mod comes near.
pub fn write(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let all = std::iter::once((MIMETYPE_NAME, MIMETYPE.as_bytes())).chain(entries.iter().copied());
    let fits = |n: usize| u32::try_from(n).expect("a mod file is smaller than 4 GiB");
    let mut out = Vec::new();
    let mut dir = Vec::new();
    let mut count: u16 = 0;
    for (name, data) in all {
        let offset = fits(out.len());
        let crc = crc32(data);
        let size = fits(data.len());
        let name_len = u16::try_from(name.len()).expect("an entry name is shorter than 64 KiB");
        put32(&mut out, LOCAL_SIG);
        for v in [VERSION, UTF8_FLAG, STORED, DOS_TIME, DOS_DATE] {
            put16(&mut out, v);
        }
        for v in [crc, size, size] {
            put32(&mut out, v);
        }
        put16(&mut out, name_len);
        put16(&mut out, 0); // extra field
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);

        put32(&mut dir, CENTRAL_SIG);
        for v in [VERSION, VERSION, UTF8_FLAG, STORED, DOS_TIME, DOS_DATE] {
            put16(&mut dir, v);
        }
        for v in [crc, size, size] {
            put32(&mut dir, v);
        }
        for v in [name_len, 0, 0, 0, 0] {
            put16(&mut dir, v); // name, extra field, comment, disk, internal attributes
        }
        put32(&mut dir, 0); // external attributes
        put32(&mut dir, offset);
        dir.extend_from_slice(name.as_bytes());

        count += 1;
        assert!(count < u16::MAX, "a mod holds fewer than 65 535 entries");
    }
    let dir_offset = fits(out.len());
    let dir_size = fits(dir.len());
    out.extend_from_slice(&dir);
    put32(&mut out, END_SIG);
    for v in [0, 0, count, count] {
        put16(&mut out, v); // disk, directory's disk, entries here, entries in all
    }
    put32(&mut out, dir_size);
    put32(&mut out, dir_offset);
    put16(&mut out, 0); // comment
    fits(out.len());
    out
}

/// The CRC-32 of ZIP (reflected, polynomial 0xEDB88320).
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc = CRC_TABLE[((crc ^ u32::from(byte)) & 0xff) as usize] ^ (crc >> 8);
    }
    !crc
}

const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn put16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn no_end() -> Refusal {
    Refusal::new(
        "This mod has no ZIP end record, so it is not a whole .larp file; it may be cut short, so get it again.",
    )
}

fn spans_disks() -> Refusal {
    Refusal::new(
        "This mod says it spans more than one disk, which the standard does not allow; pack it again as one file.",
    )
}

fn too_large_for_format() -> Refusal {
    Refusal::new(
        "This mod is larger than the trial format allows (ZIP64, past 4 GiB or 65 534 entries); \
         split it into smaller mods.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::raw::{
        Raw, central, crc32 as crc_for_test, data, end, hand_built, local, mimetype, set16, set32,
    };

    const MOD_TOML: &[u8] = b"format = 0\n";
    const INDEX_TOML: &[u8] = b"[pieces]\n";
    const BODY: &[u8] = &[1, 2, 3, 4, 5];

    fn good() -> Vec<u8> {
        write(&[
            ("mod.toml", MOD_TOML),
            ("index.toml", INDEX_TOML),
            ("data/body.bin", BODY),
        ])
    }

    /// A good archive with `f` applied to its bytes.
    fn broken(f: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
        let mut bytes = good();
        f(&mut bytes);
        bytes
    }

    /// Asserts that `bytes` is refused, by the refusal whose sentence holds
    /// `words`.
    fn refused(bytes: Vec<u8>, words: &str) {
        match Archive::read(bytes) {
            Ok(_) => panic!("read accepted an archive it should refuse for {words:?}"),
            Err(refusal) => assert!(
                refusal.0.contains(words),
                "refused for another reason than {words:?}: {refusal}"
            ),
        }
    }

    #[test]
    fn the_crc_is_the_standard_one() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
        let long: Vec<u8> = (0..1000u32).map(|i| (i * 7) as u8).collect();
        assert_eq!(crc32(&long), crc_for_test(&long));
    }

    #[test]
    fn what_write_makes_read_accepts_and_gives_back() {
        let archive = Archive::read(good()).unwrap();
        let names: Vec<&str> = archive.names().collect();
        assert_eq!(
            names,
            ["mimetype", "mod.toml", "index.toml", "data/body.bin"]
        );
        assert_eq!(archive.get("mimetype").unwrap(), MIMETYPE.as_bytes());
        assert_eq!(archive.get("mod.toml").unwrap(), MOD_TOML);
        assert_eq!(archive.get("index.toml").unwrap(), INDEX_TOML);
        assert_eq!(archive.get("data/body.bin").unwrap(), BODY);
        assert_eq!(archive.size("data/body.bin"), Some(BODY.len() as u64));
        assert_eq!(archive.size("missing"), None);
        assert!(archive.get("missing").is_err());
    }

    #[test]
    fn the_signature_sits_where_a_file_manager_looks() {
        let bytes = good();
        assert_eq!(&bytes[30..38], b"mimetype");
        assert_eq!(&bytes[38..38 + MIMETYPE.len()], MIMETYPE.as_bytes());
    }

    #[test]
    fn the_same_input_gives_the_same_bytes() {
        assert_eq!(good(), good());
    }

    #[test]
    fn an_empty_mod_is_only_the_mimetype() {
        let archive = Archive::read(write(&[])).unwrap();
        assert_eq!(archive.names().collect::<Vec<_>>(), ["mimetype"]);
    }

    #[test]
    fn a_deflate_entry_is_read() {
        let plain: Vec<u8> = b"a piece of a mod ".repeat(200);
        let bytes = hand_built(&[], &[mimetype(), Raw::deflated("data/a.bin", &plain)]);
        let archive = Archive::read(bytes).unwrap();
        assert_eq!(archive.get("data/a.bin").unwrap(), plain);
        assert_eq!(archive.size("data/a.bin"), Some(plain.len() as u64));
    }

    #[test]
    fn the_hand_builder_agrees_with_write() {
        let entries = [("mod.toml", MOD_TOML), ("data/body.bin", BODY)];
        let raws = [
            mimetype(),
            Raw::stored("mod.toml", MOD_TOML),
            Raw::stored("data/body.bin", BODY),
        ];
        assert_eq!(hand_built(&[], &raws), write(&entries));
    }

    #[test]
    fn a_deflate_entry_of_another_size_than_declared_is_refused() {
        let plain = b"twelve bytes".to_vec();
        let mut short = Raw::deflated("data/a.bin", &plain);
        short.size = 11;
        refused(hand_built(&[], &[mimetype(), short]), "Deflate");
        let mut long = Raw::deflated("data/a.bin", &plain);
        long.size = 13;
        refused(hand_built(&[], &[mimetype(), long]), "Deflate");
    }

    #[test]
    fn a_damaged_deflate_stream_is_refused() {
        let plain = b"twelve bytes".to_vec();
        let mut cut = Raw::deflated("data/a.bin", &plain);
        cut.packed.pop();
        refused(hand_built(&[], &[mimetype(), cut]), "Deflate");
        let mut trailing = Raw::deflated("data/a.bin", &plain);
        trailing.packed.push(0);
        refused(hand_built(&[], &[mimetype(), trailing]), "Deflate");
    }

    #[test]
    fn an_entry_over_256_mib_is_refused() {
        let mut big = Raw::deflated("data/a.bin", b"x");
        big.size = (256 << 20) + 1;
        refused(hand_built(&[], &[mimetype(), big]), "256 MiB");
    }

    #[test]
    fn no_end_record_is_refused() {
        refused(broken(|b| b.truncate(b.len() - 1)), "no ZIP end record");
        refused(Vec::new(), "no ZIP end record");
        refused(b"not a zip".to_vec(), "no ZIP end record");
    }

    #[test]
    fn two_end_records_are_refused() {
        // The first end record's comment holds a second one: a reader that
        // searches from the end and one that reads the comment disagree.
        refused(
            broken(|b| {
                let at = end(b);
                let record = b[at..].to_vec();
                set16(b, at + 20, 22);
                b.extend_from_slice(&record);
            }),
            "more than one ZIP end record",
        );
    }

    #[test]
    fn bytes_after_the_end_record_are_refused() {
        refused(
            broken(|b| b.extend_from_slice(b"junk")),
            "bytes after its ZIP end record",
        );
    }

    #[test]
    fn a_comment_on_the_end_record_is_refused() {
        refused(
            broken(|b| {
                let at = end(b);
                set16(b, at + 20, 4);
                b.extend_from_slice(b"note");
            }),
            "comment after its ZIP end record",
        );
    }

    #[test]
    fn bytes_before_the_first_entry_are_refused() {
        let raws = [mimetype(), Raw::stored("mod.toml", MOD_TOML)];
        assert!(Archive::read(hand_built(&[], &raws)).is_ok());
        refused(hand_built(b"MZ\0\0", &raws), "before its first entry");
    }

    #[test]
    fn disk_numbers_other_than_0_are_refused() {
        refused(
            broken(|b| {
                let at = end(b);
                set16(b, at + 4, 1)
            }),
            "disk",
        );
        refused(
            broken(|b| {
                let at = end(b);
                set16(b, at + 6, 1)
            }),
            "disk",
        );
        refused(
            broken(|b| {
                let at = central(b, 2);
                set16(b, at + 34, 1)
            }),
            "disk",
        );
    }

    #[test]
    fn an_entry_count_that_does_not_match_is_refused() {
        // Both counts say 3, but the directory holds 4.
        refused(
            broken(|b| {
                let at = end(b);
                set16(b, at + 8, 3);
                set16(b, at + 10, 3);
            }),
            "counts",
        );
        refused(
            broken(|b| {
                let at = end(b);
                set16(b, at + 8, 5);
                set16(b, at + 10, 5);
            }),
            "counts",
        );
        // The count on this disk and the total disagree.
        refused(
            broken(|b| {
                let at = end(b);
                set16(b, at + 8, 3)
            }),
            "entry counts",
        );
    }

    #[test]
    fn zip64_is_refused() {
        refused(
            broken(|b| {
                let at = end(b);
                set32(b, at + 16, u32::MAX)
            }),
            "larger than the trial format allows",
        );
        refused(
            broken(|b| {
                let at = end(b);
                set16(b, at + 8, u16::MAX);
                set16(b, at + 10, u16::MAX)
            }),
            "larger than the trial format allows",
        );
        let mut big = Raw::stored("data/a.bin", b"x");
        big.size = u32::MAX;
        refused(
            hand_built(&[], &[mimetype(), big]),
            "larger than the trial format allows",
        );
        // A ZIP64 end locator just before the end record.
        refused(
            broken(|b| {
                let at = end(b);
                let mut locator = 0x0706_4b50u32.to_le_bytes().to_vec();
                locator.resize(20, 0);
                b.splice(at..at, locator);
            }),
            "larger than the trial format allows",
        );
    }

    #[test]
    fn a_central_directory_apart_from_the_end_record_is_refused() {
        // A gap of four bytes between them.
        refused(
            broken(|b| {
                let at = end(b);
                b.splice(at..at, [0u8; 4]);
            }),
            "central directory and its end record",
        );
    }

    #[test]
    fn a_method_other_than_stored_or_deflate_is_refused() {
        let mut odd = Raw::stored("data/a.bin", b"x");
        odd.method = 12;
        refused(hand_built(&[], &[mimetype(), odd]), "method");
    }

    #[test]
    fn flags_other_than_utf8_are_refused() {
        for flags in [0x0008, 0x0001, 0x0808, 0x0002] {
            let mut odd = Raw::stored("data/a.bin", b"x");
            odd.flags = flags;
            refused(hand_built(&[], &[mimetype(), odd]), "flags");
        }
        let mut plain = Raw::stored("data/a.bin", b"x");
        plain.flags = 0;
        assert!(Archive::read(hand_built(&[], &[mimetype(), plain])).is_ok());
    }

    #[test]
    fn an_extra_field_is_refused() {
        let mut odd = Raw::stored("data/a.bin", b"x");
        odd.extra = vec![0x55, 0x54, 1, 0, 0];
        refused(hand_built(&[], &[mimetype(), odd]), "extra field");
    }

    #[test]
    fn an_entry_comment_is_refused() {
        let mut odd = Raw::stored("data/a.bin", b"x");
        odd.comment = b"hi".to_vec();
        refused(hand_built(&[], &[mimetype(), odd]), "has a comment");
    }

    #[test]
    fn a_symbolic_link_is_refused() {
        refused(
            broken(|b| {
                let at = central(b, 3);
                set16(b, at + 4, 0x0314); // made on Unix
                set32(b, at + 38, 0o120777 << 16);
            }),
            "symbolic link",
        );
        // The same file type under an MS-DOS host byte, which some readers
        // still honour.
        refused(
            broken(|b| {
                let at = central(b, 3);
                set32(b, at + 38, 0o120777 << 16);
            }),
            "symbolic link",
        );
        // A plain Unix file is fine.
        let bytes = broken(|b| {
            let at = central(b, 3);
            set16(b, at + 4, 0x0314);
            set32(b, at + 38, 0o100644 << 16);
        });
        assert!(Archive::read(bytes).is_ok());
    }

    #[test]
    fn an_entry_marked_as_a_folder_is_refused() {
        // The MS-DOS directory attribute.
        refused(
            broken(|b| {
                let at = central(b, 3);
                set32(b, at + 38, 0x10);
            }),
            "marked as a folder",
        );
        // A Unix directory.
        refused(
            broken(|b| {
                let at = central(b, 3);
                set16(b, at + 4, 0x0314);
                set32(b, at + 38, 0o040755 << 16);
            }),
            "marked as a folder",
        );
    }

    #[test]
    fn an_entry_of_another_file_type_is_refused() {
        // A Unix named pipe.
        refused(
            broken(|b| {
                let at = central(b, 3);
                set16(b, at + 4, 0x0314);
                set32(b, at + 38, 0o010644 << 16);
            }),
            "not a plain file",
        );
    }

    #[test]
    fn a_name_beyond_ascii_needs_the_utf8_flag() {
        // With flags 0 other readers take the name as code page 437, so
        // `é` (C3 A9) would read as `├⌐` there.
        let mut odd = Raw::stored("data/é.bin", b"x");
        odd.flags = 0;
        refused(hand_built(&[], &[mimetype(), odd]), "UTF-8 flag");
        let flagged = Raw::stored("data/é.bin", b"x");
        let archive = Archive::read(hand_built(&[], &[mimetype(), flagged])).unwrap();
        assert_eq!(archive.get("data/é.bin").unwrap(), b"x");
    }

    #[test]
    fn a_local_header_that_disagrees_is_refused() {
        // Name, flags, method, CRC, packed size, size: each in the local
        // header only.
        refused(
            broken(|b| {
                let at = local(b, 1);
                b[at + 30] = b'n'
            }),
            "disagrees",
        );
        refused(
            broken(|b| {
                let at = local(b, 1);
                set16(b, at + 6, 0)
            }),
            "disagrees",
        );
        refused(
            broken(|b| {
                let at = local(b, 1);
                set16(b, at + 8, 8)
            }),
            "disagrees",
        );
        refused(
            broken(|b| {
                let at = local(b, 1);
                set32(b, at + 14, 0)
            }),
            "disagrees",
        );
        refused(
            broken(|b| {
                let at = local(b, 1);
                set32(b, at + 18, 1)
            }),
            "disagrees",
        );
        refused(
            broken(|b| {
                let at = local(b, 1);
                set32(b, at + 22, 1)
            }),
            "disagrees",
        );
    }

    #[test]
    fn a_missing_local_header_is_refused() {
        refused(
            broken(|b| {
                let at = local(b, 2);
                b[at] = b'X'
            }),
            "no local header",
        );
    }

    #[test]
    fn a_crc_that_does_not_match_is_refused() {
        refused(
            broken(|b| {
                let at = data(b, 3);
                b[at] ^= 1
            }),
            "CRC-32",
        );
        refused(
            broken(|b| {
                let (l, c) = (local(b, 3), central(b, 3));
                set32(b, l + 14, 7);
                set32(b, c + 16, 7);
            }),
            "CRC-32",
        );
        let mut odd = Raw::deflated("data/a.bin", b"some bytes");
        odd.crc ^= 1;
        refused(hand_built(&[], &[mimetype(), odd]), "CRC-32");
    }

    #[test]
    fn a_stored_entry_whose_sizes_differ_is_refused() {
        let mut odd = Raw::stored("data/a.bin", b"xy");
        odd.size = 1;
        refused(hand_built(&[], &[mimetype(), odd]), "stored entry");
    }

    #[test]
    fn entries_that_overlap_or_leave_gaps_are_refused() {
        // Entry 2 said to start a byte early (overlap) or late (gap).
        refused(
            broken(|b| {
                let at = central(b, 2);
                let v = le32(b, at + 42);
                set32(b, at + 42, v - 1)
            }),
            "overlaps",
        );
        refused(
            broken(|b| {
                let at = central(b, 2);
                let v = le32(b, at + 42);
                set32(b, at + 42, v + 1)
            }),
            "unaccounted bytes",
        );
        // Bytes between the last entry and the central directory.
        refused(
            broken(|b| {
                let dir = central(b, 0);
                b.splice(dir..dir, [0u8; 3]);
                let at = end(b);
                set32(b, at + 16, dir as u32 + 3);
            }),
            "unaccounted bytes",
        );
        // An entry whose data runs into the central directory.
        refused(
            broken(|b| {
                let (l, c) = (local(b, 3), central(b, 3));
                set32(b, l + 18, 50);
                set32(b, l + 22, 50);
                set32(b, c + 20, 50);
                set32(b, c + 24, 50);
            }),
            "runs into",
        );
    }

    #[test]
    fn bad_names_are_refused() {
        let long = "a".repeat(256);
        let cases: [(&str, &str); 14] = [
            ("", "empty name"),
            (&long, "255 bytes"),
            ("/data/a.bin", "absolute"),
            ("C:/data/a.bin", "absolute"),
            ("data\\a.bin", "backslash"),
            ("data/a\u{1}.bin", "control character"),
            ("data/a\u{7f}.bin", "control character"),
            ("./a.bin", "part"),
            ("../x", "part"),
            ("data/../a.bin", "part"),
            ("data//a.bin", "part"),
            ("data/", "ends in"),
            ("__MACOSX/data/a.bin", "leaves behind"),
            ("data/.DS_Store", "leaves behind"),
        ];
        for (name, words) in cases {
            refused(
                hand_built(&[], &[mimetype(), Raw::stored(name, b"x")]),
                words,
            );
        }
        refused(
            hand_built(&[], &[mimetype(), Raw::stored("Thumbs.db", b"x")]),
            "leaves behind",
        );
        assert!(
            Archive::read(hand_built(
                &[],
                &[mimetype(), Raw::stored(&"a".repeat(255), b"x")]
            ))
            .is_ok()
        );
    }

    #[test]
    fn a_name_that_is_not_utf8_is_refused() {
        let mut odd = Raw::stored("data/a.bin", b"x");
        odd.name = b"data/\xff.bin".to_vec();
        refused(hand_built(&[], &[mimetype(), odd]), "UTF-8");
    }

    #[test]
    fn a_name_twice_is_refused() {
        let raws = [
            mimetype(),
            Raw::stored("mod.toml", b"a"),
            Raw::stored("mod.toml", b"b"),
        ];
        refused(hand_built(&[], &raws), "twice");
    }

    #[test]
    fn names_that_differ_only_in_case_are_refused() {
        let raws = [
            mimetype(),
            Raw::stored("a.txt", b"a"),
            Raw::stored("A.txt", b"b"),
        ];
        refused(hand_built(&[], &raws), "differ only in");
    }

    #[test]
    fn the_first_entry_must_be_the_mimetype() {
        refused(
            hand_built(&[], &[Raw::stored("mod.toml", MOD_TOML), mimetype()]),
            "begin with",
        );
        refused(hand_built(&[], &[]), "begin with");
        refused(
            hand_built(&[], &[Raw::deflated("mimetype", MIMETYPE.as_bytes())]),
            "must be stored",
        );
        refused(
            hand_built(&[], &[Raw::stored("mimetype", b"application/zip")]),
            "mimetype` entry reads",
        );
    }
}
