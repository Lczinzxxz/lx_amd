//! Mods refused for what the archive holds as a whole, and for their
//! edits (sections 5.9, 7.5 and 8 of the standard).

// `vec![0..8]` is a list of one claim, not a mistaken range of numbers.
#![allow(clippy::single_range_in_vec_init)]

use super::*;

pub(super) fn whole_mod(game: &Game, set: &mut Set) {
    let base = tail(game);
    let without = |name: &str| rewritten(base.clone(), |entries| entries.retain(|e| e.0 != name));
    set.refuse(
        "mod-no-manifest",
        "The file holds no mod.toml.",
        "holds no mod.toml",
        without("mod.toml"),
    );
    set.refuse(
        "mod-no-index",
        "The file holds no index.toml.",
        "holds no index.toml",
        without("index.toml"),
    );
    // A text just over 16 MiB, packed with Deflate so the file stays small.
    let over_16_mib = |name: &str| {
        let mut raws = raws(base.clone());
        let at = raws
            .iter()
            .position(|raw| raw.name == name.as_bytes())
            .unwrap();
        let mut text = raws[at].packed.clone();
        text.extend_from_slice(b"# ");
        text.resize((16 << 20) + 1, b'#');
        text.push(b'\n');
        raws[at] = Raw::deflated(name, &text);
        hand_built(&[], &raws)
    };
    set.refuse(
        "mod-manifest-over-16-mib",
        "mod.toml is 16 MiB and two bytes long (a long comment); at most 16 MiB is allowed.",
        "at most 16777216",
        over_16_mib("mod.toml"),
    );
    set.refuse(
        "mod-index-over-16-mib",
        "index.toml is 16 MiB and two bytes long (a long comment); at most 16 MiB is allowed.",
        "at most 16777216",
        over_16_mib("index.toml"),
    );
    let not_utf8 = |name: &str| {
        rewritten(base.clone(), |entries| {
            entry(entries, name).extend_from_slice(b"# \xff\n");
        })
    };
    set.refuse(
        "mod-manifest-not-utf8",
        "mod.toml holds the byte 0xFF in a comment, so it is not UTF-8.",
        "not UTF-8",
        not_utf8("mod.toml"),
    );
    set.refuse(
        "mod-index-not-utf8",
        "index.toml holds the byte 0xFF in a comment, so it is not UTF-8.",
        "not UTF-8",
        not_utf8("index.toml"),
    );
    set.refuse(
        "mod-unlisted-entry",
        "The file holds data/notes.txt, which the index does not list and which is not one of \
         the optional files.",
        "which its index does not list",
        rewritten(base.clone(), |entries| {
            entries.push(("data/notes.txt".into(), b"hello".to_vec()));
        }),
    );
    set.refuse(
        "mod-other-optional-name",
        "The file holds readme.txt; the optional files are named icon.png, README.md and \
         LICENSE.txt exactly.",
        "which its index does not list",
        rewritten(base.clone(), |entries| {
            entries.push(("readme.txt".into(), b"hello".to_vec()));
        }),
    );
    set.refuse(
        "mod-listed-edit-missing",
        "The index lists data/0001-tail.edit, but the file does not hold it.",
        "does not hold it",
        without("data/0001-tail.edit"),
    );
    set.refuse(
        "mod-edit-size-differs",
        "The edit entry is one byte longer than the size the index gives.",
        "but its index says",
        rewritten(base.clone(), |entries| {
            entry(entries, "data/0001-tail.edit").push(0);
        }),
    );
    set.refuse(
        "mod-edit-hash-differs",
        "One byte of the edit entry is changed, so it no longer matches the hash the index gives.",
        "does not match the hash its index gives",
        rewritten(base.clone(), |entries| {
            let data = entry(entries, "data/0001-tail.edit");
            let last = data.len() - 1;
            data[last] ^= 1;
        }),
    );
    set.refuse(
        "mod-edits-over-1-gib",
        "The index gives five edits of 256 MiB each, over the 1 GiB of edits a mod may hold; a \
         reader refuses before it reads any of them.",
        "at most 1 GiB",
        with_index(
            made(
                game,
                "example.large",
                "Large",
                &[
                    ("a", 0, 0..8, 1),
                    ("b", 0, 9..10, 1),
                    ("a", 1, 0..8, 1),
                    ("b", 1, 9..10, 1),
                    ("a", 2, 0..8, 1),
                ],
            ),
            |index, _| {
                for e in index.chunks.iter_mut().flat_map(|c| &mut c.edits) {
                    e.size = 256 << 20;
                }
            },
        ),
    );
}

pub(super) fn edits(game: &Game, set: &mut Set) {
    // The piece `tail` claims bytes 16 to 47 of a chunk of 4096 bytes.
    let edit = |bytes: Vec<u8>| with_edit(tail(game), bytes);
    let runs = |plain: &[u8]| edit(zlib(plain));
    set.refuse(
        "edit-run-past-end",
        "A run skips 4090 bytes and writes 10, up to byte 4100 of a chunk of 4096.",
        "writes up to byte 4100 of a chunk that is only 4096 bytes long",
        runs(&[0xfa, 0x1f, 10, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7]),
    );
    set.refuse(
        "edit-run-past-grown-size",
        "In the chunk that grows from 4096 bytes to 4160 (valid/grown-chunk.larp), `tail`'s edit \
         has one run that skips 4160 bytes and writes one, at byte 4160: the cursor never passes \
         the chunk's edited size, its `grown_size`.",
        "writes up to byte 4161 of a chunk that is only 4160 bytes long",
        with_edit(growing(game), zlib(&[0xc0, 0x20, 1, 0x55])),
    );
    set.refuse(
        "edit-outside-claims",
        "A run writes byte 200; the piece claims only bytes 16 to 47.",
        "outside every range its piece claims",
        runs(&[0xc8, 0x01, 1, 9]),
    );
    set.refuse(
        "edit-not-zlib",
        "The edit entry is not a zlib stream at all.",
        "is damaged or cut short",
        edit(b"not a zlib stream".to_vec()),
    );
    set.refuse(
        "edit-raw-deflate",
        "The edit is raw Deflate without the zlib header and checksum.",
        "is damaged or cut short",
        edit(raw::raw_deflate(&[16, 1, 9])),
    );
    set.refuse(
        "edit-preset-dictionary",
        "The edit's zlib stream sets the preset-dictionary flag (FDICT) in its header; it is \
         complete and correct for its dictionary, but no reader has one, so it is refused.",
        "is damaged or cut short",
        edit(raw::zlib_with_dictionary(&[16, 1, 9])),
    );
    set.refuse(
        "edit-stream-cut-short",
        "The edit's zlib stream is cut short by one byte.",
        "is damaged or cut short",
        edit({
            let mut stream = zlib(&[16, 1, 9]);
            stream.pop();
            stream
        }),
    );
    set.refuse(
        "edit-bytes-after-stream",
        "A byte follows the end of the edit's zlib stream.",
        "is damaged or cut short",
        edit({
            let mut stream = zlib(&[16, 1, 9]);
            stream.push(0);
            stream
        }),
    );
    set.refuse(
        "edit-unpacks-too-far",
        "The edit inflates to 8257 bytes; an edit of a chunk of 4096 bytes may inflate to at \
         most twice that and 64 more, 8256.",
        "unpacks to far more",
        runs(&vec![0; 2 * 4096 + 65]),
    );
    set.refuse(
        "edit-empty",
        "The edit inflates to nothing: it has no run.",
        "is empty",
        runs(&[]),
    );
    set.refuse(
        "edit-run-of-no-bytes",
        "A run writes 0 bytes.",
        "a run of no bytes",
        runs(&[16, 0]),
    );
    set.refuse(
        "edit-runs-back-to-back",
        "The second run skips 0 bytes; two runs back to back must be written as one.",
        "two runs back to back",
        runs(&[16, 1, 9, 0, 1, 8]),
    );
    set.refuse(
        "edit-number-not-minimal",
        "A skip of 16 is written in two bytes (0x90 0x00) where one is enough.",
        "more bytes than it needs",
        runs(&[0x90, 0x00, 1, 9]),
    );
    set.refuse(
        "edit-number-too-large",
        "A skip is written as a number of 35 bits, more than 32 bits can hold.",
        "too large for any chunk",
        runs(&[0xff, 0xff, 0xff, 0xff, 0x7f, 1, 9]),
    );
    set.refuse(
        "edit-run-cut-short",
        "A run says it writes 5 bytes but the edit ends after 2.",
        "ends in the middle of a run",
        runs(&[16, 5, 9, 9]),
    );
}
