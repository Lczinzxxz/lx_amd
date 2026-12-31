//! Mods refused for their index (section 7 of the standard).

// `vec![0..8]` is a list of one claim, not a mistaken range of numbers.
#![allow(clippy::single_range_in_vec_init)]

use super::*;

pub(super) fn indexes(game: &Game, set: &mut Set) {
    let base = three(game);
    let text = |change: &dyn Fn(String) -> String| with_index_text(base.clone(), change);
    let swap = |from: &'static str, to: String| text(&move |t| replaced(&t, from, &to));
    let index = |change: &dyn Fn(&mut crate::index::Index)| {
        with_index(base.clone(), |index, _| change(index))
    };
    // A mod whose two pieces each have edits in two chunks: `tail` in
    // `chunks[0]` (0 to 99) and `chunks[1]` (0 to 63), `body` in `chunks[1]`
    // (100 to 163) and `chunks[2]` (0 to 63). An edit or a chunk's edits can
    // go without leaving a piece with none.
    let spread = made(
        game,
        "example.spread",
        "Spread",
        &[
            ("tail", 0, 0..100, 0xaa),
            ("tail", 1, 0..64, 0xab),
            ("body", 1, 100..164, 0xcc),
            ("body", 2, 0..64, 0xcd),
        ],
    );
    let spread_index = |change: &dyn Fn(&mut crate::index::Index)| {
        with_index(spread.clone(), |index, _| change(index))
    };
    // `chunks[0]` (the index's chunk 1) holds `tail` (0 to 99) and `ears`
    // (200 to 299); `chunks[1]` (chunk 2) holds `body` (0 to 63). The
    // pieces are `tail`, `ears`, `body`, in that order.
    let (chunk0, _) = game.chunk(0);
    let (chunk1, _) = game.chunk(1);
    let file_size = chunk0.file_size;

    // The shape of the file.
    set.refuse(
        "index-not-toml",
        "index.toml is not TOML: a table header is not closed.",
        "(`[[piece]`)",
        swap("[[piece]]", "[[piece]".into()),
    );
    set.refuse(
        "index-byte-order-mark",
        "index.toml starts with a UTF-8 byte-order mark (EF BB BF); the TOML files of a mod never \
         start with one.",
        "byte-order mark",
        text(&|t| format!("\u{feff}{t}")),
    );
    set.refuse(
        "index-unknown-key",
        "index.toml has a key `format`, which the index does not have; any unknown key in the \
         index is a refusal.",
        "unknown field `format`",
        text(&|t| format!("format = 0\n{t}")),
    );
    set.refuse(
        "index-unknown-key-in-piece",
        "A `[[piece]]` table has a key `colour` the index does not have.",
        "unknown field `colour`",
        swap("label = \"tail\"", "label = \"tail\"\ncolour = 1".into()),
    );
    set.refuse(
        "index-unknown-key-in-chunk",
        "A `[[chunk]]` table has a key `hint` the index does not have.",
        "unknown field `hint`",
        swap(
            "decoding = \"zlib\"",
            "decoding = \"zlib\"\nhint = 1".into(),
        ),
    );
    set.refuse(
        "index-unknown-key-in-edit",
        "A `[[chunk.edit]]` table has a key `extra` the index does not have.",
        "unknown field `extra`",
        swap(
            "  piece = \"tail\"",
            "  piece = \"tail\"\n  extra = 1".into(),
        ),
    );
    set.refuse(
        "index-extension-table",
        "index.toml has an `[x]` table; unlike the manifest, the index has no extension area.",
        "unknown field `x`",
        text(&|t| format!("{t}\n[x]\nnote = 1\n")),
    );
    set.refuse(
        "index-missing-key",
        "A `[[piece]]` table has no `label`.",
        "missing field `label`",
        swap("label = \"tail\"\n", String::new()),
    );
    set.refuse(
        "index-no-piece",
        "The index lists no piece.",
        "lists no piece",
        index(&|i| i.pieces.clear()),
    );
    set.refuse(
        "index-no-chunk",
        "The index lists pieces but no chunk.",
        "lists no chunk",
        index(&|i| i.chunks.clear()),
    );
    set.refuse(
        "index-too-many-pieces",
        "The index lists 4097 pieces; at most 4096 are allowed. (The entries are packed with \
         Deflate to keep the file small.)",
        "4097 pieces",
        deflated(with_index(base.clone(), |index, entries| {
            // Each new piece writes one byte of its own, in the first chunk's
            // bytes 300 to 3999 or the second's 100 to 493, so each has an
            // edit and nothing else is wrong.
            for n in index.pieces.len()..4097 {
                let name = format!("p{n}");
                index.pieces.push(crate::index::Piece {
                    name: name.clone(),
                    label: format!("P{n}"),
                    needs: Vec::new(),
                });
                let k = n as u32 - 3;
                let (chunk, at) = if k < 3700 {
                    (0, 300 + k)
                } else {
                    (1, k - 3600)
                };
                let mut plain = Vec::new();
                let mut skip = at;
                while skip >= 0x80 {
                    plain.push(skip as u8 | 0x80);
                    skip >>= 7;
                }
                plain.extend([skip as u8, 1, 0xee]);
                let bytes = zlib(&plain);
                let data = format!("data/{name}.edit");
                index.chunks[chunk].edits.push(crate::index::EditRef {
                    piece: name,
                    claims: vec![at..at + 1],
                    data: data.clone(),
                    size: bytes.len() as u64,
                    hash: *blake3::hash(&bytes).as_bytes(),
                });
                entries.push((data, bytes));
            }
        })),
    );

    set.refuse(
        "index-too-many-edits",
        "The index lists 65535 edits (4096 pieces with an edit each in 15 chunks, and 4095 in a \
         16th); at most 65534 are allowed. (The entries are packed with Deflate to keep the file \
         small.)",
        "65535 edits",
        deflated(with_index(base.clone(), |index, _| {
            index.pieces = (0..4096)
                .map(|n| crate::index::Piece {
                    name: format!("p{n}"),
                    label: format!("P{n}"),
                    needs: Vec::new(),
                })
                .collect();
            let template = index.chunks[0].clone();
            index.chunks = (0..16u32)
                .map(|c| crate::index::Chunk {
                    offset: u64::from(c),
                    source_size: 1,
                    edits: (0..if c < 15 { 4096 } else { 4095 })
                        .map(|p| crate::index::EditRef {
                            piece: format!("p{p}"),
                            claims: vec![p..p + 1],
                            data: format!("data/{c}-{p}"),
                            size: 1,
                            hash: template.edits[0].hash,
                        })
                        .collect(),
                    ..template.clone()
                })
                .collect();
        })),
    );

    set.refuse(
        "index-too-many-claims",
        "One edit has 65535 claims (bytes 16 to 47, then every other byte from 49 on, in a chunk \
         said to decode to 262144 bytes); an edit has at most 65534. (The entries are packed with \
         Deflate to keep the file small.)",
        "65535 claims",
        deflated(with_index(tail(game), |index, _| {
            let chunk = &mut index.chunks[0];
            chunk.decoded_size = 262_144;
            let claims = &mut chunk.edits[0].claims;
            claims.extend((0..65_534u32).map(|k| 49 + 2 * k..50 + 2 * k));
            assert_eq!(claims.len(), 65_535);
        })),
    );

    // Pieces.
    set.refuse(
        "index-piece-twice",
        "Two pieces are named `tail`: the third piece, once `body`, is renamed with its edit, so \
         each has an edit, in different chunks.",
        "lists the piece \"tail\" twice",
        index(&|i| {
            i.pieces[2].name = "tail".into();
            i.chunks[1].edits[0].piece = "tail".into();
        }),
    );
    set.refuse(
        "index-piece-without-edit",
        "The index lists a piece, `idle`, that no edit names; every piece a mod lists has an edit \
         in at least one chunk.",
        "but no edit names it",
        index(&|i| {
            i.pieces.push(crate::index::Piece {
                name: "idle".into(),
                label: "Idle".into(),
                needs: Vec::new(),
            })
        }),
    );
    let pieces: [(&str, &str, String, &'static str); 3] = [
        (
            "empty",
            "A piece name is empty.",
            String::new(),
            "1 to 64 characters",
        ),
        (
            "too-long",
            "A piece name is 65 characters long; at most 64 are allowed.",
            "é".repeat(65),
            "1 to 64 characters",
        ),
        (
            "control-character",
            "A piece name holds a tab, a control character.",
            "ta\til".into(),
            "control character",
        ),
    ];
    for (name, why, value, holds) in pieces {
        set.refuse(
            &format!("index-piece-name-{name}"),
            why,
            holds,
            // The piece's edit is renamed with it.
            index(&|i| {
                i.pieces[2].name = value.clone();
                i.chunks[1].edits[0].piece = value.clone();
            }),
        );
    }
    let labels: [(&str, &str, String, &'static str); 3] = [
        (
            "empty",
            "A piece's label is empty.",
            String::new(),
            "1 to 80 characters",
        ),
        (
            "too-long",
            "A piece's label is 81 characters long; at most 80 are allowed.",
            "é".repeat(81),
            "1 to 80 characters",
        ),
        (
            "control-character",
            "A piece's label holds a line break.",
            "Ta\nil".into(),
            "control character",
        ),
    ];
    for (name, why, value, holds) in labels {
        set.refuse(
            &format!("index-label-{name}"),
            why,
            holds,
            index(&|i| i.pieces[0].label = value.clone()),
        );
    }

    // Chunks.
    let files: [(&str, &str, &str); 4] = [
        ("upper-case", "Packs.bin", "has an upper-case letter"),
        ("backslash", "game\\packs.bin", "holds a backslash"),
        ("dot-part", "./packs.bin", "has a `.` part"),
        ("drive", "g:/packs.bin", "starts with a drive"),
    ];
    for (name, file, what) in files {
        set.refuse(
            &format!("index-file-{name}"),
            &format!("A chunk's `file` {file:?} {what}; a file is written as its key."),
            "is written as its key",
            index(&|i| i.chunks[0].file = file.into()),
        );
    }
    let never_found: [(&str, &str, &str); 4] = [
        (
            "dot-dot-part",
            "data/../packs.bin",
            "has a `..` part, which would reach out of the game's folder",
        ),
        (
            "colon",
            "packs.bin:extra",
            "holds a `:`, which on Windows names a stream inside a file",
        ),
        (
            "control-character",
            "packs\tbin",
            "holds a tab, a control character",
        ),
        (
            "line-break",
            "packs.bin\n",
            "ends in a line break, a control character",
        ),
    ];
    for (name, file, what) in never_found {
        set.refuse(
            &format!("index-file-{name}"),
            &format!(
                "A chunk's `file` {file:?} {what}; no game file is found by such a key, so it is \
                 refused when the mod is read."
            ),
            "no `..` part, no `:` and no control character",
            index(&|i| i.chunks[0].file = file.into()),
        );
    }
    set.refuse(
        "index-file-too-long",
        "A chunk's `file` is 256 bytes long; at most 255 are allowed.",
        "at most 255 bytes",
        index(&|i| i.chunks[0].file = "a".repeat(256)),
    );
    let numbers: [(&str, &str, String, String, &'static str); 7] = [
        (
            "file-size-negative",
            "A chunk's `file_size` is -1.",
            format!("file_size = {file_size}"),
            "file_size = -1".into(),
            "`file_size` as -1",
        ),
        (
            "offset-negative",
            "A chunk's `offset` is -1.",
            "offset = 0\n".into(),
            "offset = -1\n".into(),
            "`offset` as -1",
        ),
        (
            "source-size-zero",
            "A chunk's `source_size` is 0.",
            format!("source_size = {}", chunk0.source_size),
            "source_size = 0".into(),
            "`source_size` as 0",
        ),
        (
            "source-size-over-256-mib",
            "A chunk's `source_size` is 256 MiB and one byte.",
            format!("source_size = {}", chunk0.source_size),
            "source_size = 268435457".into(),
            "`source_size` as 268435457",
        ),
        (
            "decoded-size-zero",
            "A chunk's `decoded_size` is 0.",
            "decoded_size = 4096".into(),
            "decoded_size = 0".into(),
            "`decoded_size` as 0",
        ),
        (
            "decoded-size-over-256-mib",
            "A chunk's `decoded_size` is 256 MiB and one byte.",
            "decoded_size = 4096".into(),
            "decoded_size = 268435457".into(),
            "`decoded_size` as 268435457",
        ),
        (
            "size-not-a-whole-number",
            "A chunk's `decoded_size` is 4096.0, a TOML float.",
            "decoded_size = 4096".into(),
            "decoded_size = 4096.0".into(),
            "(`decoded_size = 4096.0`): invalid type",
        ),
    ];
    for (name, why, from, to, holds) in numbers {
        set.refuse(
            &format!("index-{name}"),
            why,
            holds,
            text(&|t| replaced(&t, &from, &to)),
        );
    }
    set.refuse(
        "index-chunk-past-file-end",
        "A chunk reads past the end of its file: its `offset` and `source_size` add up to one \
         byte more than `file_size`.",
        "past the end of a file",
        index(&|i| {
            // Both chunks of the file give the same size.
            for chunk in &mut i.chunks {
                chunk.file_size = chunk1.offset + u64::from(chunk1.source_size) - 1;
            }
        }),
    );
    let decodings: [(&str, &str, &str); 5] = [
        ("unknown", "deflate", "is not a name format 0 gives"),
        ("capitalised", "Zlib", "is not spelled in lower case"),
        (
            "mode-zero",
            "bcpack-0",
            "names BCPack mode 0, which is no mode",
        ),
        (
            "mode-sixteen",
            "bcpack-16",
            "names BCPack mode 16, which is no mode",
        ),
        (
            "leading-zero",
            "bcpack-07",
            "writes its mode with a leading zero",
        ),
    ];
    for (name, decoding, what) in decodings {
        set.refuse(
            &format!("index-decoding-{name}"),
            &format!("A chunk's `decoding` {decoding:?} {what}."),
            "`decoding` as",
            swap(
                "decoding = \"zlib\"",
                format!("decoding = {}", crate::quoted(decoding)),
            ),
        );
    }
    set.refuse(
        "index-bcpack-over-128-mib",
        "A chunk decoded with zlib then BCPack says it decodes to 128 MiB and one byte; a BCPack \
         chunk decodes to at most 128 MiB.",
        "a BCPack chunk decodes to at most",
        index(&|i| {
            i.chunks[1].decoding = Decoding::ZlibBcpack(7);
            i.chunks[1].decoded_size = (128 << 20) + 1;
        }),
    );
    set.refuse(
        "index-stored-sizes-differ",
        "A chunk is \"stored\", so it decodes to the bytes it reads, but its `source_size` is \
         not its `decoded_size`; such a chunk could never fit, so it is refused when the mod is \
         read.",
        "a stored chunk's two sizes are the same",
        swap("decoding = \"zlib\"", "decoding = \"stored\"".into()),
    );
    for (name, decoding) in [("2", "bcpack-2"), ("15", "zlib+bcpack-15")] {
        set.refuse(
            &format!("index-bcpack-mode-{name}"),
            &format!(
                "A chunk's `decoding` is {decoding:?}: BCPack mode {name} never decodes (the \
                 modes are 1, 3, 4, 5, 6 and 7), so such a chunk could never fit."
            ),
            "never decodes",
            swap(
                "decoding = \"zlib\"",
                format!("decoding = {}", crate::quoted(decoding)),
            ),
        );
    }
    set.refuse(
        "index-bcpack-size-not-whole-blocks",
        "A chunk decoded with BCPack mode 7, whose blocks are 16 bytes, gives a `decoded_size` of \
         4104, which is not a whole number of blocks.",
        "not a whole number of",
        index(&|i| {
            i.chunks[1].decoding = Decoding::Bcpack(7);
            i.chunks[1].decoded_size = 4104;
        }),
    );
    let original = {
        let (_, bytes) = game.chunk(0);
        hex(&bytes)
    };
    set.refuse(
        "index-original-upper-case",
        "A chunk's `original` is written in upper-case hex.",
        "64 lowercase hex digits",
        text(&|t| replaced(&t, &original, &original.to_uppercase())),
    );
    set.refuse(
        "index-original-short",
        "A chunk's `original` has 63 hex digits.",
        "64 lowercase hex digits",
        text(&|t| replaced(&t, &original, &original[1..])),
    );
    set.refuse(
        "index-chunk-without-edit",
        "A chunk has no `[[chunk.edit]]`: the second chunk's edits are gone from the index, while \
         its pieces keep their edits in the first and third.",
        "has no edit",
        // The edits' entries go too, so that none is left unlisted.
        with_index(spread.clone(), |index, entries| {
            let gone: Vec<String> = index.chunks[1].edits.drain(..).map(|e| e.data).collect();
            entries.retain(|(name, _)| !gone.contains(name));
        }),
    );
    set.refuse(
        "index-chunks-share-file-bytes",
        "Two chunks of one file share bytes: the second starts one byte before the first ends.",
        "both read bytes of",
        index(&|i| i.chunks[1].offset = chunk1.offset - 1),
    );
    set.refuse(
        "index-plain-chunks-share-file-bytes",
        "Two plain chunks of one file share a byte: the second starts at the first one's last \
         byte. A plain chunk names bytes of its file, not one request, but plain chunks of one \
         file share no byte all the same.",
        "both read bytes of",
        with_index(plain(game), |i, _| {
            i.chunks[1].offset = i.chunks[0].offset + 63
        }),
    );

    // Edits and claims.
    set.refuse(
        "index-edit-of-unlisted-piece",
        "An edit names the piece `horns`, which the index does not list. It was an edit of \
         `tail`, which keeps its edit in the first chunk.",
        "does not list as a piece",
        spread_index(&|i| i.chunks[1].edits[0].piece = "horns".into()),
    );
    set.refuse(
        "index-piece-twice-in-chunk",
        "A chunk has two edits of the piece `tail`.",
        "has the piece \"tail\" twice",
        index(&|i| i.chunks[0].edits[1].piece = "tail".into()),
    );
    set.refuse(
        "index-edit-without-claim",
        "An edit claims nothing.",
        "with no claim",
        index(&|i| i.chunks[0].edits[0].claims.clear()),
    );
    set.refuse(
        "index-claim-negative",
        "A claim starts at -1.",
        "never below 0",
        swap("claims = [[0, 100]]", "claims = [[-1, 100]]".into()),
    );
    set.refuse(
        "index-claim-length-zero",
        "A claim covers 0 bytes.",
        "of length 0",
        swap("claims = [[0, 100]]", "claims = [[0, 0]]".into()),
    );
    set.refuse(
        "index-claim-past-chunk",
        "`body`'s claim of 4097 bytes from byte 0 ends at byte 4097, past the chunk's 4096; its \
         edit writes inside the claim.",
        "past the chunk's `decoded_size`",
        swap("claims = [[0, 64]]", "claims = [[0, 4097]]".into()),
    );
    set.refuse(
        "index-claim-three-numbers",
        "A claim is written [0, 100, 5]: a claim is two whole numbers, start and length, and \
         nothing more.",
        "a claim is two whole numbers",
        swap("claims = [[0, 100]]", "claims = [[0, 100, 5]]".into()),
    );
    set.refuse(
        "index-claim-third-not-a-number",
        "A claim is written [0, 100, \"x\"]: a claim is two whole numbers and nothing more.",
        "a claim is two whole numbers",
        swap("claims = [[0, 100]]", "claims = [[0, 100, \"x\"]]".into()),
    );
    let claims: [(&str, &str, &[Claim], &'static str); 3] = [
        (
            "touch",
            "One edit's claims touch at byte 50; they must be written as one claim.",
            &[0..50, 50..100],
            "touch at byte 50",
        ),
        (
            "out-of-order",
            "One edit's claims are not in order of where they start.",
            &[50..100, 0..10],
            "out of order",
        ),
        (
            "share-bytes",
            "One edit's claims share bytes 50 to 59.",
            &[0..60, 50..100],
            "out of order or share bytes",
        ),
    ];
    for (name, why, value, holds) in claims {
        set.refuse(
            &format!("index-claims-{name}"),
            why,
            holds,
            index(&|i| i.chunks[0].edits[0].claims = value.to_vec()),
        );
    }
    set.refuse(
        "index-pieces-claim-same-bytes",
        "Two pieces of one mod claim byte 99 of one chunk.",
        "both claiming bytes",
        index(&|i| i.chunks[0].edits[1].claims = vec![99..300]),
    );
    let data: [(&str, &str, String, &'static str); 3] = [
        (
            "not-under-data",
            "An edit's `data` is \"edits/0001-tail.edit\", not under `data/`.",
            "edits/0001-tail.edit".into(),
            "lies under `data/`",
        ),
        (
            "folder-only",
            "An edit's `data` is \"data/\" with no name after it.",
            "data/".into(),
            "lies under `data/`",
        ),
        (
            "too-long",
            "An edit's `data` is 256 bytes long; at most 255 are allowed.",
            format!("data/{}", "a".repeat(251)),
            "at most 255 bytes",
        ),
    ];
    for (name, why, value, holds) in data {
        set.refuse(
            &format!("index-data-{name}"),
            why,
            holds,
            index(&|i| i.chunks[0].edits[0].data = value.clone()),
        );
    }
    set.refuse(
        "index-data-twice",
        "Two edits, of `tail` in one chunk and of `body` in another, name the same entry under \
         `data/`. Their bytes are the same (each writes 0xCC over bytes 0 to 63), so the entry \
         is right for both, and the second entry is gone; only the naming is wrong.",
        "names the entry",
        with_index(
            made(
                game,
                "example.same-edit",
                "Same Edit",
                &[("tail", 0, 0..64, 0xcc), ("body", 1, 0..64, 0xcc)],
            ),
            |i, entries| {
                let (tail, body) = (&i.chunks[0].edits[0], &i.chunks[1].edits[0]);
                assert_eq!((tail.size, tail.hash), (body.size, body.hash));
                let tail = tail.data.clone();
                let gone = std::mem::replace(&mut i.chunks[1].edits[0].data, tail);
                entries.retain(|(name, _)| *name != gone);
            },
        ),
    );
    set.refuse(
        "index-edit-size-zero",
        "An edit's `size` is 0.",
        "`size` as 0",
        index(&|i| i.chunks[0].edits[0].size = 0),
    );
    set.refuse(
        "index-edit-size-over-256-mib",
        "An edit's `size` is 256 MiB and one byte.",
        "`size` as 268435457",
        index(&|i| i.chunks[0].edits[0].size = (256 << 20) + 1),
    );
    set.refuse(
        "index-edit-hash-upper-case",
        "An edit's `hash` is written in upper-case hex.",
        "64 lowercase hex digits",
        {
            let bytes = base.clone();
            let m = crate::package::Mod::read(bytes.clone()).unwrap();
            let hash: String = m.index.chunks[0].edits[0]
                .hash
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            with_index_text(bytes, |t| replaced(&t, &hash, &hash.to_uppercase()))
        },
    );
    // A chunk that grows (sections 7.3 and 7.4), from the mod whose `tail`
    // grows the first chunk from 4096 bytes to 4160 (valid/grown-chunk.larp).
    let grown = |change: &dyn Fn(&mut crate::index::Index)| {
        with_index(growing(game), |index, _| change(index))
    };
    set.refuse(
        "index-grown-size-not-more",
        "A chunk gives `grown_size = 4096`, the same as its `decoded_size`; a chunk that grows \
         gives a `grown_size` more than its `decoded_size`, and one that does not leaves it out.",
        "a `grown_size` more than its `decoded_size`",
        grown(&|i| i.chunks[0].grown_size = Some(4096)),
    );
    set.refuse(
        "index-grown-size-over-256-mib",
        "A chunk's `grown_size` is 256 MiB and one byte, past the limit of a decoded size; it is \
         refused when the index is read, before any memory is set aside for the chunk or any edit \
         is inflated.",
        "`grown_size` as 268435457",
        grown(&|i| i.chunks[0].grown_size = Some((256 << 20) + 1)),
    );
    set.refuse(
        "index-grown-size-bcpack-over-128-mib",
        "A chunk decoded with zlib then BCPack mode 7 grows to 128 MiB and 16 bytes; a BCPack \
         chunk grows to at most 128 MiB, as it decodes to at most that.",
        "a BCPack chunk grows to at most",
        grown(&|i| {
            let size = (128 << 20) + 16;
            i.chunks[0].decoding = Decoding::ZlibBcpack(7);
            i.chunks[0].grown_size = Some(size);
            i.chunks[0].edits[0].claims = vec![4000..size];
        }),
    );
    set.refuse(
        "index-grown-size-bcpack-not-whole-blocks",
        "A chunk decoded with zlib then BCPack mode 7, whose blocks are 16 bytes, grows from 4096 \
         bytes to 4104, which is not a whole number of blocks.",
        "`grown_size` as 4104, which is not a whole number of",
        grown(&|i| {
            i.chunks[0].decoding = Decoding::ZlibBcpack(7);
            i.chunks[0].grown_size = Some(4104);
            i.chunks[0].edits[0].claims = vec![4000..4104];
        }),
    );
    set.refuse(
        "index-grown-claim-leaves-new-bytes",
        "`tail` claims bytes 4000 to 4158 of a chunk that grows from 4096 bytes to 4160: bytes \
         at and past `decoded_size`, but not every new byte; the edit that grows a chunk claims \
         every byte from `decoded_size` to `grown_size`.",
        "but not every byte from `decoded_size` to `grown_size`",
        grown(&|i| i.chunks[0].edits[0].claims = vec![4000..4159]),
    );
    set.refuse(
        "index-grown-claim-past-grown-size",
        "`tail` claims bytes 4000 to 4160 of a chunk that grows to 4160 bytes; a claim ends \
         within the chunk's edited size, its `grown_size`.",
        "past the chunk's `grown_size`",
        grown(&|i| i.chunks[0].edits[0].claims = vec![4000..4161]),
    );
    set.refuse(
        "index-grown-by-two-edits",
        "Both pieces claim every new byte of the chunk that grows (`ears` now needs \"grow\" too, \
         and claims bytes 200 to 299 and 4096 to 4159); a chunk that grows has exactly one edit \
         that grows it.",
        "two edits that grow it",
        grown(&|i| {
            i.pieces[1].needs = vec![crate::GROW.into()];
            i.chunks[0].edits[1].claims = vec![200..300, 4096..4160];
        }),
    );
    set.refuse(
        "index-grown-by-no-edit",
        "A chunk gives `grown_size = 4160`, but no edit claims a byte at or past its \
         `decoded_size` of 4096 (`tail` claims only bytes 4000 to 4095); a chunk that grows has \
         exactly one edit that grows it.",
        "no edit claims a byte at or past its `decoded_size`",
        grown(&|i| i.chunks[0].edits[0].claims = vec![4000..4096]),
    );
    set.refuse(
        "index-grown-without-grow",
        "`tail` grows the chunk but does not list \"grow\" in its `needs` (and the manifest's \
         `needs`, which lists what the pieces need, is gone with it); a piece that grows a chunk \
         needs the capability \"grow\".",
        "does not list \"grow\" in its `needs`",
        with_manifest(
            with_index(growing(game), |i, _| i.pieces[0].needs.clear()),
            |t| replaced(&t, "needs = [\"grow\"]\n", ""),
        ),
    );
    // An appended chunk (section 7.3), from the mod whose `tail` appends 64
    // bytes past the end of game/packs.bin (valid/appended-chunk.larp); its
    // appended chunk is the second.
    let after = packs_len();
    let appended = |change: &dyn Fn(&mut crate::index::Index)| {
        with_index(appending(game, after), |index, _| change(index))
    };
    let appended_text = |from: &str, to: &str| {
        let (from, to) = (from.to_owned(), to.to_owned());
        with_index_text(appending(game, after), move |t| replaced(&t, &from, &to))
    };
    let after_line = format!("after = {after}\n");
    set.refuse(
        "index-appended-false",
        "The appended chunk gives `appended = false` in place of `appended = true`; the key is \
         there only to say yes, and a chunk that is not appended leaves it out.",
        "the key is there only to say yes",
        appended_text("appended = true\n", "appended = false\n"),
    );
    set.refuse(
        "index-appended-after-without-appended",
        "The chunk of the smallest mod, which is not appended, gives `after`; only an appended \
         chunk gives `after`.",
        "`after` without `appended = true`",
        with_index_text(tail(game), |t| {
            replaced(
                &t,
                "decoding = \"zlib\"\n",
                "decoding = \"zlib\"\nafter = 0\n",
            )
        }),
    );
    set.refuse(
        "index-appended-without-after",
        "The appended chunk gives `appended = true` but no `after`; an appended chunk gives the \
         length its file had where the mod was made.",
        "`appended = true` without `after`",
        appended_text(&after_line, ""),
    );
    set.refuse(
        "index-appended-with-original",
        "The appended chunk also gives `original`, the BLAKE3 of 64 zero bytes; there are no \
         bytes of the game to fingerprint past the end of a file, so an appended chunk gives no \
         `original`.",
        "an appended chunk that gives `original`",
        appended_text(
            &after_line,
            &format!("{after_line}original = \"{}\"\n", hex(&[0; 64])),
        ),
    );
    set.refuse(
        "index-appended-with-grown-size",
        "The appended chunk of 64 bytes gives `grown_size = 128`; an appended chunk is as long as \
         its own bytes, and never grows.",
        "an appended chunk that gives `grown_size`",
        appended(&|i| i.chunks[1].grown_size = Some(128)),
    );
    set.refuse(
        "index-appended-not-stored",
        "The appended chunk gives `decoding = \"zlib\"` (with its two sizes still the same); the \
         bytes of an appended chunk are read from no file, so it is \"stored\".",
        "an appended chunk with a `decoding` other than \"stored\"",
        appended(&|i| i.chunks[1].decoding = Decoding::Zlib),
    );
    set.refuse(
        "index-appended-offset-below-after",
        "The appended chunk starts one byte before its `after`, so its first byte would lie \
         inside the file; an appended chunk lies wholly past the end of its file.",
        "an appended chunk with an `offset` below its `after`",
        appended(&|i| i.chunks[1].offset = after - 1),
    );
    set.refuse(
        "index-appended-file-size-not-after",
        "The appended chunk's `file_size` is 1000 more than its `after`; both give the length of \
         its file where the mod was made, so an appended chunk's `file_size` equals its `after`.",
        "an appended chunk with a `file_size` other than its `after`",
        appended(&|i| i.chunks[1].file_size = after + 1000),
    );
    set.refuse(
        "index-appended-two-edits",
        "The appended chunk has two edits: `tail` claims bytes 0 to 31 of it and `ears` (which now \
         needs \"append\" too) bytes 32 to 63, its edit the entry data/0002-ears.edit; an appended \
         chunk has exactly one edit, which claims all of it.",
        "an appended chunk with two edits or more",
        with_index(appending(game, after), |index, entries| {
            index.pieces[1].needs = vec![crate::APPEND.into()];
            let chunk = &mut index.chunks[1];
            chunk.edits[0].claims = vec![0..32];
            let mut ears = chunk.edits[0].clone();
            ears.piece = "ears".into();
            ears.claims = vec![32..64];
            ears.data = "data/0002-ears.edit".into();
            let bytes = entry(entries, &chunk.edits[0].data).clone();
            entries.push((ears.data.clone(), bytes));
            chunk.edits.push(ears);
        }),
    );
    set.refuse(
        "index-appended-claim-not-whole",
        "The edit of the appended chunk claims bytes 0 to 47, every byte it writes, but not the \
         16 zero bytes after them; the edit of an appended chunk claims the whole chunk.",
        "whose edit does not claim the whole chunk",
        appended(&|i| i.chunks[1].edits[0].claims = vec![0..48]),
    );
    set.refuse(
        "index-appended-without-append",
        "`tail` appends a chunk but does not list \"append\" in its `needs` (and the manifest's \
         `needs`, which lists what the pieces need, is gone with it); a piece with an edit in an \
         appended chunk needs the capability \"append\".",
        "does not list \"append\" in its `needs`",
        with_manifest(
            with_index(appending(game, after), |i, _| i.pieces[0].needs.clear()),
            |t| replaced(&t, "needs = [\"append\"]\n", ""),
        ),
    );
    set.refuse(
        "index-appended-after-negative",
        "The appended chunk gives `after = -1`; `after` is a whole number from 0 to \
         9223372036854775807.",
        "`after` as -1",
        appended_text(&after_line, "after = -1\n"),
    );
    // The last byte a file may have is byte 9223372036854775806.
    let past = i64::MAX as u64 - 63;
    set.refuse(
        "index-appended-past-the-limit",
        "The appended chunk is made for a file 9223372036854775744 bytes long and starts there \
         (as do its `after` and `file_size`), so its 64 bytes would end at byte \
         9223372036854775808, past the longest a file can be.",
        "an appended chunk whose `offset` plus `source_size` is more than",
        appended(&|i| {
            let chunk = &mut i.chunks[1];
            (chunk.file_size, chunk.offset) = (past, past);
            chunk.source = crate::index::Source::Appended { after: past };
        }),
    );
    set.refuse(
        "index-appended-two-lengths",
        "A second appended chunk of game/packs.bin, an edit of `tail` with the entry \
         data/0003-tail.edit, gives `after` 100 more than the first does, and starts there: the \
         mod gives the file two lengths, and could never fit all of it.",
        "two appended chunks of one file with different `after`",
        with_index(appending(game, after), |index, entries| {
            let mut second = index.chunks[1].clone();
            (second.file_size, second.offset) = (after + 100, after + 100);
            second.source = crate::index::Source::Appended { after: after + 100 };
            second.edits[0].data = "data/0003-tail.edit".into();
            let bytes = entry(entries, &index.chunks[1].edits[0].data).clone();
            entries.push((second.edits[0].data.clone(), bytes));
            index.chunks.push(second);
        }),
    );
    set.refuse(
        "index-appended-file-read-past-after",
        "The appended chunk gives `after` (and `file_size`) as 300, but the first chunk, which is \
         not appended, reads game/packs.bin up to byte 322: the mod says the file is 300 bytes \
         long and that it holds a byte past that.",
        "a chunk that is not appended reading past the `after` of an appended chunk of the same \
         file",
        appended(&|i| {
            i.chunks[1].file_size = 300;
            i.chunks[1].source = crate::index::Source::Appended { after: 300 };
        }),
    );
    set.refuse(
        "index-appended-extension-decoding",
        "The appended chunk gives `decoding = \"title:7952987A:x-example\"`, a decoding an \
         extension names, and `tail` lists that name in its `needs` beside \"append\", as the \
         manifest's `needs` does; the bytes of an appended chunk are read from no file, so it is \
         \"stored\".",
        "an appended chunk with a `decoding` other than \"stored\"",
        with_manifest(
            appended(&|i| {
                let name = extension_name();
                i.chunks[1].decoding = Decoding::Extension(name.clone());
                i.pieces[0].needs.push(name);
            }),
            |t| {
                replaced(
                    &t,
                    "needs = [\"append\"]",
                    &format!("needs = [\"append\", \"{}\"]", extension_name()),
                )
            },
        ),
    );
    // A decoding an extension names (section 9.2), from the mod whose one
    // chunk is decoded as "title:7952987A:x-example" and whose `tail` needs
    // that name (valid/extension-decoding.larp).
    let renamed = |to: &str| {
        let (from, to) = (extension_name(), to.to_owned());
        let index_to = to.clone();
        with_manifest(
            with_index_text(extended(game), move |t| t.replace(&from, &index_to)),
            move |t| t.replace(&extension_name(), &to),
        )
    };
    set.refuse(
        "index-extension-another-game",
        "The chunk gives `decoding = \"title:0000FFFF:x-example\"`, an extension's name for the \
         game 0000FFFF, and `tail` and the manifest list that name in `needs`; the mod is for \
         the game 7952987A, and an extension's name gives the mod's own game.",
        "an extension's name for the game",
        renamed("title:0000FFFF:x-example"),
    );
    set.refuse(
        "index-extension-word-upper-case",
        "The chunk gives `decoding = \"title:7952987A:X-Example\"`, and `tail` and the manifest \
         list that name in `needs`; the word after the game is lower-case ASCII letters, digits \
         and `-`.",
        "is not an extension's word",
        renamed("title:7952987A:X-Example"),
    );
    set.refuse(
        "index-extension-word-41-characters",
        "The chunk gives `decoding` as an extension's name whose word after the game is 41 \
         characters long, and `tail` and the manifest list that name in `needs`; the word is 1 \
         to 40 characters.",
        "is not an extension's word",
        renamed(&format!("title:7952987A:x-{}", "e".repeat(39))),
    );
    set.refuse(
        "index-extension-four-parts",
        "The chunk gives `decoding = \"title:7952987A:x-example:2\"`, four parts joined by `:`, \
         and `tail` and the manifest list that name in `needs`; an extension's name has three.",
        "an extension's name has three",
        renamed("title:7952987A:x-example:2"),
    );
    set.refuse(
        "index-extension-not-in-needs",
        "The chunk gives `decoding = \"title:7952987A:x-example\"`, but its edit's piece, \
         `tail`, does not list that name in its `needs` (the manifest's `needs`, which lists what \
         the pieces need, is gone with it); every piece with an edit in a chunk whose decoding \
         an extension names lists that name in its `needs`.",
        "every piece with an edit in a chunk whose decoding an extension names lists that name in \
         its `needs`",
        with_manifest(
            with_index(extended(game), |i, _| i.pieces[0].needs.clear()),
            |t| replaced(&t, &format!("needs = [\"{}\"]\n", extension_name()), ""),
        ),
    );
    // A piece's `needs` (section 7.2), from the mod whose `tail` needs
    // "x-example" (valid/piece-needs.larp). Only index.toml changes.
    let needs = |names: &[&str], from: &'static str, to: String| {
        with_index_text(needing(game, names), |t| replaced(&t, from, &to))
    };
    const ONE: &str = "needs = [\"x-example\"]";
    set.refuse(
        "index-piece-needs-empty",
        "The piece `tail` gives `needs = []`; a piece that needs nothing leaves `needs` out.",
        "an empty `needs`",
        with_index_text(tail(game), |t| {
            replaced(&t, "label = \"tail\"\n", "label = \"tail\"\nneeds = []\n")
        }),
    );
    set.refuse(
        "index-piece-needs-not-a-name",
        "The piece `tail` needs \"x example\", which holds a space; a capability name is 1 to \
         200 ASCII letters, digits, `-`, `_` or `:`.",
        "\"x example\" in `needs`, which is not a capability name",
        needs(&["x-example"], ONE, "needs = [\"x example\"]".into()),
    );
    set.refuse(
        "index-piece-needs-name-too-long",
        "The piece `tail` needs a name 201 characters long; a capability name is at most 200.",
        "a name 201 characters long",
        needs(
            &["x-example"],
            ONE,
            format!("needs = [\"x-{}\"]", "e".repeat(199)),
        ),
    );
    set.refuse(
        "index-piece-needs-out-of-order",
        "The piece `tail` lists \"x-other\" before \"x-example\" in `needs`; the names are \
         listed in ascending order of their bytes.",
        "\"x-example\" after \"x-other\"",
        needs(
            &["x-example", "x-other"],
            "needs = [\"x-example\", \"x-other\"]",
            "needs = [\"x-other\", \"x-example\"]".into(),
        ),
    );
    set.refuse(
        "index-piece-needs-twice",
        "The piece `tail` lists \"x-example\" twice in `needs`.",
        "\"x-example\" twice",
        needs(
            &["x-example"],
            ONE,
            "needs = [\"x-example\", \"x-example\"]".into(),
        ),
    );
    set.refuse(
        "index-piece-needs-65",
        "The piece `tail` lists 65 names in `needs`; a piece lists at most 64. (The manifest, \
         which can list no more than 64, lists only \"x-example\".)",
        "65 names in `needs`",
        needs(
            &["x-example"],
            ONE,
            format!(
                "needs = [\"x-example\", {}]",
                (0..64)
                    .map(|n| format!("\"x-more-{n:02}\""))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ),
    );

    // Holds (section 7.4), from the mod whose `tail` edits the first chunk
    // and holds bytes 0 to 63 of the second, where `ears` edits bytes 200
    // to 299 (valid/edit-and-hold.larp).
    let holds = |change: &dyn Fn(&mut crate::index::Index, &mut Vec<(String, Vec<u8>)>)| {
        with_index(holding(game), |index, entries| change(index, entries))
    };
    // Makes the edit `e` of the chunk `c` a hold with the same claims, and
    // takes its entry out of the archive.
    let to_hold = |index: &mut crate::index::Index,
                   entries: &mut Vec<(String, Vec<u8>)>,
                   c: usize,
                   e: usize| {
        let edit = &mut index.chunks[c].edits[e];
        let data = std::mem::take(&mut edit.data);
        *edit = crate::index::EditRef::hold(&edit.piece, edit.claims.clone());
        entries.retain(|(name, _)| *name != data);
    };
    set.refuse(
        "index-edit-data-without-hash",
        "The edit of `tail` in the first chunk gives `data` and `size` but no `hash`; an edit \
         gives all three of `data`, `size` and `hash`, and a hold none of them.",
        "but not `hash`",
        with_index_text(holding(game), |t| {
            let at = t
                .find("  data = \"data/0001-tail.edit\"\n")
                .expect("the tail's edit");
            let start = at + t[at..].find("  hash = ").expect("its hash");
            let end = start + t[start..].find('\n').expect("a line") + 1;
            format!("{}{}", &t[..start], &t[end..])
        }),
    );
    // `tail` also writes 0xAA over bytes 0 to 99 of the second chunk, so it
    // keeps an edit with `data` when the edit below is a hold.
    let tail_elsewhere = |builder: &mut Builder| {
        let (at, original) = game.chunk(1);
        let mut replacement = original.clone();
        replacement[..100].fill(0xaa);
        builder
            .chunk(at, &original, &replacement, &[("tail", vec![0..100])])
            .expect("the tail's other chunk is accepted");
    };
    set.refuse(
        "index-hold-on-appended-chunk",
        "`ears` writes bytes 200 to 299 of the first chunk, `tail` writes bytes 0 to 99 of the \
         second, and the one edit of the appended chunk, of `tail`, which needs \"append\", is a \
         hold: it claims the chunk's 64 bytes and gives no `data`, `size` or `hash` (its entry is \
         gone with them); nothing of the game is there to hold, so an appended chunk's edit gives \
         its bytes.",
        "is a hold, with no `data`",
        {
            let (at, original) = game.chunk(0);
            let mut replacement = original.clone();
            replacement[200..300].fill(0xbb);
            let mut builder = Builder::new(named("example.appended-hold", "Appended Hold"));
            builder.piece_needing("tail", "Tail", &[crate::APPEND]);
            builder.piece("ears", "Ears");
            builder
                .chunk(at, &original, &replacement, &[("ears", vec![200..300])])
                .expect("the ears' chunk is accepted");
            tail_elsewhere(&mut builder);
            let after = packs_len();
            builder
                .appended(
                    "packs.bin",
                    after,
                    after,
                    &crate::testkit::appended_bytes(64, 0xaa),
                    "tail",
                )
                .expect("the appended chunk is accepted");
            let bytes = builder.finish().expect("the base is built");
            with_index(bytes, |index, entries| to_hold(index, entries, 2, 0))
        },
    );
    set.refuse(
        "index-hold-in-extension-chunk",
        "The first chunk is decoded as \"title:7952987A:x-example\", and `tail` writes bytes 0 \
         to 99 of it; `ears` writes bytes 200 to 299 of the second chunk and also holds bytes 200 \
         to 299 of the first, and both list that name in their `needs`, as the manifest does; a \
         hold is for the game's bytes as the standard's own decodings give them, so a chunk \
         whose decoding an extension names has no hold.",
        "a chunk whose decoding an extension names has no hold",
        {
            let name = extension_name();
            let (at, original) = game.chunk(0);
            let at = crate::package::ChunkAt {
                decoding: Decoding::Extension(name.clone()),
                ..at
            };
            let mut replacement = original.clone();
            replacement[..100].fill(0xaa);
            let mut builder = Builder::new(named("example.extension-hold", "Extension Hold"));
            builder.piece_needing("tail", "Tail", &[&name]);
            builder.piece_needing("ears", "Ears", &[&name]);
            builder
                .chunk(at, &original, &replacement, &[("tail", vec![0..100])])
                .expect("the extension's chunk is accepted");
            let (at, original) = game.chunk(1);
            let mut replacement = original.clone();
            replacement[200..300].fill(0xbb);
            builder
                .chunk(at, &original, &replacement, &[("ears", vec![200..300])])
                .expect("the ears' chunk is accepted");
            let bytes = builder.finish().expect("the base is built");
            with_index(bytes, |index, _| {
                index.chunks[0]
                    .edits
                    .push(crate::index::EditRef::hold("ears", vec![200..300]))
            })
        },
    );
    set.refuse(
        "index-hold-shares-edited-bytes",
        "In the second chunk, `tail` holds bytes 180 to 219, and `ears` edits bytes 200 to 299: \
         a hold counts as an edit does, and within one mod no two pieces claim the same bytes of \
         a chunk.",
        "both claiming bytes from byte 200",
        holds(&|index, _| index.chunks[1].edits[1].claims = vec![180..220]),
    );
    set.refuse(
        "index-piece-only-holds",
        "The edit of `ears` in the second chunk is a hold of bytes 200 to 299 (its entry is gone \
         with its `data`), so every edit of `ears` is a hold and it changes nothing; every piece a \
         mod lists has an edit with `data` in at least one chunk.",
        "every edit of it is a hold",
        holds(&|index, entries| to_hold(index, entries, 1, 0)),
    );
    set.refuse(
        "index-hold-grows-chunk",
        "The first chunk grows to 4160 bytes; `ears` writes bytes 200 to 299 of it, and `tail`, \
         which needs \"grow\" and writes bytes 0 to 99 of the second chunk, claims bytes 4000 \
         to 4159 of it with a hold (its entry is gone with its `data`); a hold has no data, so it \
         never grows a chunk: it claims only bytes below `decoded_size`.",
        "a hold has no data, so it never grows a chunk",
        {
            let (at, original) = game.chunk(0);
            let mut replacement = crate::testkit::grown(0, 64, 0xaa);
            replacement[200..300].fill(0xbb);
            let mut builder = Builder::new(named("example.grown-hold", "Grown Hold"));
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
            tail_elsewhere(&mut builder);
            let bytes = builder.finish().expect("the base is built");
            with_index(bytes, |index, entries| to_hold(index, entries, 0, 0))
        },
    );

    // A `made` table (section 7.3), from the mod whose `tail` appends a
    // chunk that starts as "title:7952987A:x-example" makes it, from the
    // entry data/0002-tail.made, with the keys `rows = [1, 2, 3]` and
    // `side = 8` (valid/made-chunk.larp); its appended chunk is the second.
    let kind = extension_name();
    let made = |change: &dyn Fn(&mut crate::index::Index, &mut Vec<(String, Vec<u8>)>)| {
        with_index(making(game, after), |index, entries| change(index, entries))
    };
    // The value of the key `key` of the `made` table replaced by `to`.
    let made_key = |key: &str, to: &str| {
        let (key, to) = (format!("{key} = "), to.to_owned());
        with_index_text(making(game, after), move |t| {
            let line = t.find("made = {").expect("the made table");
            let start = line + t[line..].find(&key).expect("the key") + key.len();
            let end = start + t[start..].find([',', ' ']).expect("the value's end");
            format!("{}{to}{}", &t[..start], &t[end..])
        })
    };
    // The `made` table's text with `from` replaced by `to`.
    let made_text = |from: &str, to: &str| {
        let (from, to) = (from.to_owned(), to.to_owned());
        with_index_text(making(game, after), move |t| replaced(&t, &from, &to))
    };
    set.refuse(
        "index-made-not-appended",
        "The first chunk, of the game's bytes, gives the `made` table in place of the appended \
         chunk, and its piece `ears` lists \"title:7952987A:x-example\" in its `needs`; only an \
         appended chunk starts as an extension makes it.",
        "gives `made`, but is not appended",
        made(&|index, _| {
            index.chunks[0].made = index.chunks[1].made.take();
            index.pieces[1].needs = vec![extension_name()];
        }),
    );
    set.refuse(
        "index-made-without-kind",
        "The `made` table gives no `kind`; a `made` table names the extension that makes the \
         bytes the chunk starts as.",
        "gives `made` without `kind`",
        made_text(&format!("kind = \"{kind}\", "), ""),
    );
    set.refuse(
        "index-made-kind-not-text",
        "The `made` table gives `kind = 7952987`, an integer; `kind` is an extension's name.",
        "`made.kind` as 7952987, which is not text",
        made_key("kind", "7952987"),
    );
    set.refuse(
        "index-made-kind-not-an-extension",
        "The `made` table gives `kind = \"append\"`, the name of a capability this standard \
         defines, not an extension's name, which starts with `title:`.",
        "which is not an extension's name",
        made_key("kind", "\"append\""),
    );
    set.refuse(
        "index-made-kind-another-game",
        "The `made` table gives `kind = \"title:0000FFFF:x-example\"`, an extension's name for \
         the game 0000FFFF, and `tail` and the manifest list that name in `needs`; the mod is \
         for the game 7952987A, and an extension's name gives the mod's own game.",
        "`made.kind` as \"title:0000FFFF:x-example\", an extension's name for the game",
        {
            let other = "title:0000FFFF:x-example";
            with_manifest(
                with_index_text(making(game, after), |t| t.replace(&extension_name(), other)),
                |t| t.replace(&extension_name(), other),
            )
        },
    );
    set.refuse(
        "index-made-kind-not-in-needs",
        "The piece `tail`, whose edit is the appended chunk's, does not list the `made` table's \
         `kind`, \"title:7952987A:x-example\", in its `needs` (nor does the manifest, which lists \
         what the pieces need); the piece with the edit of a chunk with a `made` table lists the \
         table's `kind` in its `needs`.",
        "lists the table's `kind` in its `needs`",
        with_manifest(
            made(&|index, _| index.pieces[0].needs = vec![crate::APPEND.into()]),
            |t| {
                replaced(
                    &t,
                    &format!("needs = [\"append\", \"{}\"]", extension_name()),
                    "needs = [\"append\"]",
                )
            },
        ),
    );
    set.refuse(
        "index-made-data-without-hash",
        "The `made` table gives `data` and `size` but no `hash`; a `made` table gives all three \
         of `data`, `size` and `hash`, as an edit does, or none of them.",
        "gives `data` and `size` but not `hash`",
        with_index_text(making(game, after), |t| {
            let line = t.find("made = {").expect("the made table");
            let start = line + t[line..].find(", hash = ").expect("its hash");
            let end = start + ", hash = \"\"".len() + 64;
            format!("{}{}", &t[..start], &t[end..])
        }),
    );
    set.refuse(
        "index-made-size-not-an-integer",
        "The `made` table gives its entry's `size` as text, `size = \"90\"`; `size` is an \
         integer.",
        "`made.size` as \"90\", which is not an integer",
        made_key("size", "\"90\""),
    );
    set.refuse(
        "index-made-size-over-limit",
        "The `made` table gives its entry's `size` as 268435457; an entry's `size` is 1 to \
         268435456, as an edit's is, and the index is refused before anything is inflated.",
        "gives `size` as 268435457",
        made_key("size", "268435457"),
    );
    set.refuse(
        "index-made-17-keys",
        "The `made` table gives 17 keys of the extension's own, `k00` to `k14` (each 0), `rows` \
         and `side`; a `made` table gives at most 16 beside `kind`, `data`, `size` and `hash`.",
        "17 keys of its extension's own",
        made_text(
            "rows = ",
            &format!(
                "{}rows = ",
                (0..15)
                    .map(|n| format!("k{n:02} = 0, "))
                    .collect::<String>()
            ),
        ),
    );
    set.refuse(
        "index-made-key-upper-case",
        "The `made` table names a key of its own `Side`; such a key is 1 to 40 characters of \
         `a`–`z`, `0`–`9`, `_` and `-`.",
        "a key of a `made` table is 1 to 40 characters",
        made_text("side = 8", "Side = 8"),
    );
    set.refuse(
        "index-made-key-float",
        "The `made` table gives `side = 8.5`, a float; a value of a `made` table's own key is an \
         integer, a text of at most 200 characters, or a list of at most 16 integers.",
        "`made.side` as 8.5, a float",
        made_text("side = 8", "side = 8.5"),
    );
    set.refuse(
        "index-made-key-table",
        "The `made` table gives `side = { n = 8 }`, a table; a value of a `made` table's own key \
         is an integer, a text of at most 200 characters, or a list of at most 16 integers.",
        "`made.side` as a table",
        made_text("side = 8", "side = { n = 8 }"),
    );
    set.refuse(
        "index-made-key-text-201-characters",
        "The `made` table gives `side` a text of 201 characters; a text a `made` table's own key \
         holds is at most 200.",
        "a text of 201 characters",
        made_text("side = 8", &format!("side = \"{}\"", "e".repeat(201))),
    );
    set.refuse(
        "index-made-key-list-17-integers",
        "The `made` table gives `side` a list of 17 integers; a list a `made` table's own key \
         holds is at most 16 integers.",
        "a list of 17 items",
        made_text(
            "side = 8",
            &format!(
                "side = [{}]",
                (0..17)
                    .map(|n| n.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ),
    );
    set.refuse(
        "index-made-key-list-of-text",
        "The `made` table gives `rows = [1, 2, \"3\"]`, a list that holds a text; a list a `made` \
         table's own key holds is of integers only.",
        "a list that holds a text",
        made_text("rows = [1, 2, 3]", "rows = [1, 2, \"3\"]"),
    );
    set.refuse(
        "index-made-key-boolean",
        "The `made` table gives `side = true`, a boolean; a value of a `made` table's own key is \
         an integer, a text of at most 200 characters, or a list of at most 16 integers.",
        "`made.side` as true, a boolean",
        made_text("side = 8", "side = true"),
    );
    set.refuse(
        "index-made-key-list-of-boolean",
        "The `made` table gives `rows = [1, 2, true]`, a list that holds a boolean; a list a \
         `made` table's own key holds is of integers only.",
        "a list that holds a boolean",
        made_text("rows = [1, 2, 3]", "rows = [1, 2, true]"),
    );
    set.refuse(
        "index-made-kind-word-upper-case",
        "The `made` table gives `kind = \"title:7952987A:X-Example\"`, and `tail` and the \
         manifest list that name in `needs`; the word after the game is lower-case ASCII \
         letters, digits and `-`.",
        "`made.kind` as \"title:7952987A:X-Example\", whose word after the game",
        {
            let other = "title:7952987A:X-Example";
            with_manifest(
                with_index_text(making(game, after), |t| t.replace(&extension_name(), other)),
                |t| t.replace(&extension_name(), other),
            )
        },
    );
    set.refuse(
        "index-made-entry-named-twice",
        "The `made` table names the entry data/0001-ears.edit, the edit of `ears` in the first \
         chunk (and data/0002-tail.made is gone with its name); each edit, and each `made` table \
         that names one, has its own entry.",
        "names the entry \"data/0001-ears.edit\" twice",
        made(&|index, entries| {
            let data = index.chunks[1]
                .made
                .as_mut()
                .unwrap()
                .data
                .as_mut()
                .unwrap();
            let gone = std::mem::replace(&mut data.data, "data/0001-ears.edit".into());
            entries.retain(|(name, _)| *name != gone);
        }),
    );
    set.refuse(
        "mod-made-entry-missing",
        "The index's `made` table names the entry data/0002-tail.made, which the mod does not \
         hold.",
        "does not hold it",
        made(&|_, entries| entries.retain(|(name, _)| name != "data/0002-tail.made")),
    );
    set.refuse(
        "mod-made-entry-size-differs",
        "The entry data/0002-tail.made is one byte longer than the `size` the `made` table gives.",
        "but its index says",
        made(&|_, entries| entry(entries, "data/0002-tail.made").push(0)),
    );
    set.refuse(
        "mod-made-entry-hash-differs",
        "The last byte of the entry data/0002-tail.made differs from the one the `made` table's \
         `hash` was taken of.",
        "does not match the hash its index gives",
        made(&|_, entries| {
            let data = entry(entries, "data/0002-tail.made");
            let last = data.len() - 1;
            data[last] ^= 1;
        }),
    );
}
