//! Mods a reader accepts: those that fit the synthetic title, and those
//! that do not.

// `vec![0..8]` is a list of one claim, not a mistaken range of numbers.
#![allow(clippy::single_range_in_vec_init)]

use super::*;

pub(super) fn valid_mods(game: &Game, set: &mut Set) {
    set.valid(
        "piece-needs",
        "The piece `tail` needs the capability \"x-example\" (its index gives `needs = \
         [\"x-example\"]`), and the manifest's `needs` lists that name; the piece `ears` needs \
         nothing and leaves `needs` out. No capability's name starts with `x-`, so every reader \
         lacks it and leaves `tail` out, neither fitting nor not fitting; `ears` fits.",
        needing(game, &["x-example"]),
    );
    set.valid(
        "piece-needs-grow-unused",
        "The piece `tail` lists the capability \"grow\" in its `needs`, and the manifest's \
         `needs` lists that name, but no chunk grows: `tail` writes bytes 0 to 99 of the first \
         chunk and gives no `grown_size`. A piece may list a capability it does not use. A \
         reader with \"grow\" finds both pieces fit; one without leaves `tail` out, neither \
         fitting nor not fitting, and `ears` fits.",
        mod_built(
            game,
            named("example.piece-needs-grow-unused", "Piece Needs Grow Unused"),
            &[("tail", 0, 0..100, 0xaa), ("ears", 0, 200..300, 0xbb)],
            &[("tail", &[crate::GROW])],
        ),
    );
    set.valid(
        "grown-chunk",
        "The first chunk grows: its index gives `grown_size = 4160`, more than its \
         `decoded_size` of 4096. The piece `tail` needs the capability \"grow\" and claims bytes \
         4000 to 4159, every new byte among them; its edit writes 0xAA over bytes 4000 to 4127 \
         and nothing over the last 32 new bytes, which stay zero. `ears` writes bytes 200 to 299 \
         of the same chunk and needs nothing. `original` is the BLAKE3 of the game's 4096 bytes, \
         so the chunk fits. A reader with \"grow\" finds both pieces fit; one without leaves \
         `tail` out, neither fitting nor not fitting, and `ears` fits.",
        growing(game),
    );
    set.valid(
        "appended-chunk",
        "The second chunk is appended: it gives `appended = true` and `after`, the length of \
         game/packs.bin, and lies wholly past the end of that file, from byte `after` on. It is \
         stored, 64 bytes, with no `original`, and its `file_size` is its `after`. Its one edit, \
         of the piece `tail`, which needs the capability \"append\", claims all 64 bytes and \
         writes 0xAA over the first 48; the last 16 stay zero. `ears` writes bytes 200 to 299 of \
         the first chunk and needs nothing. game/packs.bin is exactly `after` bytes long, so a \
         reader with \"append\" finds both pieces fit; one without leaves `tail` out, neither \
         fitting nor not fitting, and `ears` fits.",
        appending(game, packs_len()),
    );
    set.valid(
        "edit-and-hold",
        "The piece `tail` has one edit and one hold. Its edit writes 0xAA over bytes 0 to 99 of \
         the first chunk. In the second chunk, `ears` writes 0xBB over bytes 200 to 299, and \
         `tail` holds bytes 0 to 63: an edit entry with `piece` and `claims` and none of `data`, \
         `size` and `hash`, which claims those bytes and changes none. A hold has no entry, so \
         the mod holds two edits under data/. The second chunk is checked as any chunk, and both \
         pieces fit.",
        holding(game),
    );
    set.valid(
        "extension-decoding",
        "The one chunk gives `decoding = \"title:7952987A:x-example\"`, a decoding an extension \
         names: `title:`, the manifest's `game` and a word. Its one edit is of the piece `tail`, \
         which lists that name in its `needs`, as the manifest's `needs` does. No extension may \
         define a word that starts with `x-`, so every reader lacks the name: it leaves `tail` \
         out, neither fitting nor not fitting, and never reads or decodes the chunk.",
        extended(game),
    );
    set.valid(
        "made-chunk",
        "The second chunk is appended, 64 bytes past the end of game/packs.bin, and gives a \
         `made` table: `kind = \"title:7952987A:x-example\"`, the entry data/0002-tail.made by \
         its `data`, `size` and `hash`, and two keys of the extension's own, `rows = [1, 2, 3]` \
         and `side = 8`. Its bytes start as the extension of that name makes them, in place of \
         zeros. The entry is one zlib stream, with the size and hash the table gives. \
         Its one edit, of the piece `tail`, which needs \"append\" and that name, claims all 64 \
         bytes and writes 0xAA over bytes 0 to 15 and 0xBB over bytes 32 to 47. `ears` writes \
         bytes 200 to 299 of the first chunk and needs nothing. No extension may define a word \
         that starts with `x-`, so every reader lacks the name: it leaves `tail` out, neither \
         fitting nor not fitting, and never inflates the entry; `ears` fits.",
        making(game, packs_len()),
    );
    set.valid(
        "one-piece",
        "The smallest kind of mod: one piece, one chunk, one edit, and the five keys the \
         manifest requires.",
        tail(game),
    );
    set.valid(
        "file-size-is-a-hint",
        "The chunk's `file_size` is 1000 bytes more than game/packs.bin holds. `file_size` is a \
         hint, never a test: the chunk lies inside the real file and its bytes are the ones the \
         mod was made from, so it fits.",
        with_index(tail(game), |index, _| index.chunks[0].file_size += 1000),
    );
    set.valid(
        "three-pieces-two-chunks",
        "The mod most index examples start from: `tail` (bytes 0 to 99) and `ears` (200 to 299) \
         in the first chunk, and `body` (0 to 63) in the second.",
        three(game),
    );
    set.valid(
        "stored-chunk",
        "A chunk decoded as \"stored\": 64 bytes of game/packs.bin read as they are (they lie \
         inside its last zlib stream, which does not matter to this request), so `source_size` \
         and `decoded_size` are both 64 and `original` is the BLAKE3 of those bytes.",
        {
            let (last, _) = game.chunk(3);
            let file = streams().concat();
            let at = crate::package::ChunkAt {
                source_size: 64,
                decoding: Decoding::Stored,
                ..last
            };
            let original = file[at.offset as usize..][..64].to_vec();
            let mut replacement = original.clone();
            for byte in &mut replacement[8..16] {
                *byte = !*byte;
            }
            let mut builder = Builder::new(named("example.stored", "Stored"));
            builder.piece("head", "Head");
            builder
                .chunk(at, &original, &replacement, &[("head", vec![8..16])])
                .unwrap();
            builder.finish().unwrap()
        },
    );
    set.valid(
        "plain-chunks-in-one-stretch",
        "Two chunks decoded as \"stored\", neither appended nor growing, so each is a plain \
         chunk: it names bytes of game/packs.bin as they lie, not one request. The first is the \
         64 bytes from the start of the file's last zlib stream, the second the 32 bytes from 80 \
         bytes after that start; they share no byte. One request of 112 bytes from the first \
         chunk's offset, not decoded, would hold both whole, and a loader tests and edits each \
         on its own there. The piece `head` changes bytes 8 to 15 of the first chunk, and \
         `tail` bytes 0 to 7 of the second; both fit.",
        plain(game),
    );
    set.valid(
        "version-zero",
        "The version is \"0.0.0\": each number may be 0, written as one digit.",
        with_manifest(tail(game), |t| {
            replaced(&t, "version = \"1.0.0\"", "version = \"0.0.0\"")
        }),
    );
    set.valid(
        "id-parts-end-with-hyphens",
        "The id is \"example-.tail-\": a part may end with a hyphen, though it may not start \
         with one.",
        with_manifest(tail(game), |t| {
            replaced(&t, "id = \"example.tail\"", "id = \"example-.tail-\"")
        }),
    );
    set.valid(
        "two-pieces-one-chunk",
        "Two pieces change different bytes of one chunk; each has its own edit and claims.",
        with_index(
            made(
                game,
                "example.two-pieces",
                "Two Pieces",
                &[("tail", 0, 0..100, 0xaa), ("ears", 0, 200..300, 0xbb)],
            ),
            |index, _| {
                index.pieces[0].label = "Tail".into();
                index.pieces[1].label = "Ears".into();
            },
        ),
    );
    set.valid(
        "one-piece-two-chunks",
        "One piece has edits in two chunks; another piece has an edit in a third.",
        made(
            game,
            "example.two-chunks",
            "Two Chunks",
            &[
                ("body", 1, 0..64, 0xcc),
                ("body", 3, 1000..1100, 0xcd),
                ("tail", 2, 50..60, 0xce),
            ],
        ),
    );
    set.valid(
        "claims-of-two-pieces-touch",
        "The claims of two pieces in one chunk touch (bytes 0 to 99, and 100 to 199) without \
         sharing a byte, which is allowed.",
        made(
            game,
            "example.touching",
            "Touching Claims",
            &[("tail", 0, 0..100, 0xaa), ("ears", 0, 100..200, 0xbb)],
        ),
    );
    set.valid(
        "edit-at-both-ends-of-its-chunk",
        "An edit whose first run writes byte 0 and whose last run writes the chunk's last byte, \
         4095; the claim is the whole chunk.",
        {
            let (at, original) = game.chunk(2);
            let mut replacement = original.clone();
            replacement[0] ^= 0xff;
            replacement[4095] ^= 0xff;
            let mut builder = Builder::new(named("example.both-ends", "Both Ends"));
            builder.piece("whole", "Whole chunk");
            builder
                .chunk(at, &original, &replacement, &[("whole", vec![0..4096])])
                .unwrap();
            builder.finish().unwrap()
        },
    );
    set.valid(
        "every-manifest-field",
        "The manifest gives every key of format 0, including two credits, a work it is built on, \
         every permission and an `x` table, which a reader ignores without a warning.",
        with_manifest(tail(game), |_| every_field_manifest()),
    );
    set.valid(
        "unknown-and-reserved-keys",
        "The manifest has a key format 0 does not know (`colour`), the four names kept for later \
         (`requires`, `optional`, `conflicts`, `load_after`) and an unknown key in \
         `[permissions]`. Each is a warning, never a refusal: the mod is accepted with six \
         warnings and those keys are left out.",
        with_manifest(tail(game), |text| {
            format!(
                "{text}colour = \"orange\"\nrequires = [\"example.tail\"]\n\
                 optional = [\"example.ears\"]\nconflicts = [\"example.other\"]\n\
                 load_after = [\"example.tail\"]\n\n[permissions]\nremix = \"yes\"\n\
                 ai_training = \"no\"\n"
            )
        }),
    );
    set.valid(
        "toml-1-1-syntax",
        "mod.toml uses syntax TOML 1.1 allows and TOML 1.0 does not: an inline table over \
         several lines with a comma after its last value, the escapes `\\x41` and `\\e`, and \
         (in the `x` table, which a reader ignores but still reads as TOML) a time without \
         seconds. The files of a mod are TOML 1.1, and a reader MUST read them.",
        with_manifest(tail(game), |text| {
            format!(
                "{text}description = \"An \\x41 and an \\e written as escapes.\"\n\
                 made_with = {{\n  tool = \"example-packer\",\n  version = \"0.1.0\",\n}}\n\n\
                 [x.example-packer]\nat = 07:30\n"
            )
        }),
    );
    set.valid(
        "nesting-64-deep",
        "mod.toml holds, in its `x` table, a value 64 levels deep, the most allowed: a value \
         directly in the document is at depth 1 and each table or array around it adds one, so \
         `x` is at depth 1, `x.example-packer` at 2, the array `nest` at 3, and 61 arrays one in \
         another hold the number 0.",
        with_manifest(tail(game), |text| format!("{text}{}", nest(61))),
    );
    set.valid(
        "optional-files",
        "Beside its edits the mod holds the three optional files: icon.png, README.md and \
         LICENSE.txt.",
        rewritten(tail(game), |entries| {
            entries.push(("icon.png".into(), png()));
            entries.push((
                "README.md".into(),
                b"# Example Tail\n\nA synthetic mod for the standard's examples.\n".to_vec(),
            ));
            entries.push((
                "LICENSE.txt".into(),
                b"This synthetic example is dedicated to the public domain (CC0 1.0).\n".to_vec(),
            ));
        }),
    );
    set.valid(
        "deflate-entries",
        "Every entry but `mimetype` is packed with Deflate (method 8), which a reader accepts \
         though the reference packer stores everything.",
        deflated(tail(game)),
    );
    set.valid(
        "zip-flags-0",
        "Every entry has ZIP flags 0 rather than 0x0800; that is allowed while every name is \
         ASCII.",
        {
            let mut raws = raws(tail(game));
            for raw in &mut raws {
                raw.flags = 0;
            }
            hand_built(&[], &raws)
        },
    );
    set.valid(
        "zip-unix-regular-file",
        "An entry made on Unix (version made by 0x0314) whose external attributes say a regular \
         file with mode 644.",
        patched(tail(game), |b| {
            let at = central(b, 3);
            set16(b, at + 4, 0x0314);
            set32(b, at + 38, 0o100644 << 16);
        }),
    );
    set.valid(
        "longest-texts",
        "Text at its limits, counted in characters, not bytes: a name of 80, a description of \
         4000, a contact of 200, 64 `made_for` items, id parts of 32, a piece name of 64 and a \
         label of 80.",
        {
            let id = format!("{}.{}", "m".repeat(32), "n".repeat(32));
            let manifest = Manifest {
                name: format!("Longest {}", "é".repeat(72)),
                description: "é".repeat(4000),
                contact: "é".repeat(200),
                made_for: vec!["1.0.0.0".into(); 64],
                ..manifest(&id)
            };
            let piece = "é".repeat(64);
            let (at, original) = game.chunk(0);
            let mut replacement = original.clone();
            replacement[16..48].fill(0xaa);
            let mut builder = Builder::new(manifest);
            builder.piece(&piece, &"É".repeat(80));
            builder
                .chunk(
                    at,
                    &original,
                    &replacement,
                    &[(piece.as_str(), vec![16..48])],
                )
                .unwrap();
            builder.finish().unwrap()
        },
    );
}

/// Mods a reader accepts that do not fit the synthetic title, each with the
/// fingerprint of the check's result.
pub(super) fn not_fitting(game: &Game, set: &mut Set) {
    // `tail` in chunk 0; `body` and `ears` in chunk 1.
    let base = made(
        game,
        "example.not-fitting",
        "Not Fitting",
        &[
            ("tail", 0, 16..48, 0xaa),
            ("body", 1, 0..64, 0xcc),
            ("ears", 1, 100..164, 0xbb),
        ],
    );
    let file_size = game.chunk(0).0.file_size;
    set.does_not_fit(
        "chunk-bytes-differ",
        "The second chunk's `original` is not the BLAKE3 of the bytes the game file gives \
         there, so `body` and `ears`, whose edits are in it, do not fit; `tail` fits. The \
         fingerprint of the check's result names `body` and `ears`, in that order.",
        &["body", "ears"],
        with_index(base.clone(), |index, _| {
            index.chunks[1].source = Source::Game {
                original: *blake3::hash(b"other bytes").as_bytes(),
            };
        }),
    );
    set.does_not_fit(
        "file-missing",
        "The second chunk is of the file other.bin, which the game folder does not hold, so \
         `body` and `ears` do not fit.",
        &["body", "ears"],
        with_index(base.clone(), |index, _| {
            index.chunks[1].file = "other.bin".into();
        }),
    );
    set.does_not_fit(
        "chunk-past-end-of-file",
        "The second chunk starts where game/packs.bin ends; its `file_size` (a hint) says the \
         file is longer. The chunk is not inside the real file, so `body` and `ears` do not fit.",
        &["body", "ears"],
        with_index(base.clone(), |index, _| {
            let chunk = &mut index.chunks[1];
            chunk.offset = file_size;
            chunk.file_size = file_size + u64::from(chunk.source_size);
        }),
    );
    set.does_not_fit(
        "appended-file-grew",
        "The mod of valid/appended-chunk.larp, made for a game/packs.bin one byte shorter: its \
         appended chunk gives `after` (and `file_size` and `offset`) one less than the file's \
         length. The file grew, so it holds a byte where the mod's would go, and its length \
         differs from the one the mod was made for: `tail` does not fit, for a reader with the \
         capability \"append\"; `ears` fits. A reader without \"append\" leaves `tail` out \
         instead, and finds `ears` fits.",
        &["tail"],
        appending(game, packs_len() - 1),
    );
    set.does_not_fit(
        "file-key-non-ascii-upper-case",
        "The second chunk's `file` is \"packs-É.bin\": a key lowers only ASCII letters, so the \
         upper-case É is allowed and the mod is accepted. The game folder holds no such file, \
         so `body` and `ears` do not fit.",
        &["body", "ears"],
        with_index(base.clone(), |index, _| {
            index.chunks[1].file = "packs-É.bin".into();
        }),
    );
}
