//! Mods refused for their archive (section 5 of the standard).

// `vec![0..8]` is a list of one claim, not a mistaken range of numbers.
#![allow(clippy::single_range_in_vec_init)]

use super::*;

pub(super) fn archive(game: &Game, set: &mut Set) {
    let base = tail(game);
    // Entries: 0 mimetype, 1 mod.toml, 2 index.toml, 3 data/0001-tail.edit.
    let edit = 3;
    let with_raws = |change: &dyn Fn(&mut Vec<Raw>)| {
        let mut raws = raws(base.clone());
        change(&mut raws);
        hand_built(&[], &raws)
    };
    let patch = |change: &dyn Fn(&mut Vec<u8>)| patched(base.clone(), change);

    // The end record.
    set.refuse(
        "zip-empty-file",
        "A file of no bytes is not a mod.",
        "no ZIP end record",
        Vec::new(),
    );
    set.refuse(
        "zip-no-end-record",
        "The last byte is cut off, so there is no end record.",
        "no ZIP end record",
        patch(&|b| {
            b.pop();
        }),
    );
    set.refuse(
        "zip-two-end-records",
        "The end record's comment holds a second end record, so readers searching from the end \
         and from the comment would see different files.",
        "more than one ZIP end record",
        patch(&|b| {
            let at = end(b);
            let record = b[at..].to_vec();
            set16(b, at + 20, 22);
            b.extend_from_slice(&record);
        }),
    );
    set.refuse(
        "zip-end-record-comment",
        "The end record has a comment.",
        "comment after its ZIP end record",
        patch(&|b| {
            let at = end(b);
            set16(b, at + 20, 4);
            b.extend_from_slice(b"note");
        }),
    );
    set.refuse(
        "zip-bytes-after-end-record",
        "Bytes follow the end record.",
        "bytes after its ZIP end record",
        patch(&|b| b.extend_from_slice(b"junk")),
    );
    set.refuse(
        "zip-spans-disks",
        "The end record says the archive spans more than one disk.",
        "more than one disk",
        patch(&|b| {
            let at = end(b);
            set16(b, at + 4, 1);
        }),
    );
    set.refuse(
        "zip-entry-on-another-disk",
        "An entry's central record says it starts on disk 1.",
        "more than one disk",
        patch(&|b| {
            let at = central(b, edit);
            set16(b, at + 34, 1);
        }),
    );
    set.refuse(
        "zip-entry-counts-differ",
        "The end record's two entry counts (on this disk, and in all) differ.",
        "two different entry counts",
        patch(&|b| {
            let at = end(b);
            set16(b, at + 8, 3);
        }),
    );
    set.refuse(
        "zip-entry-count-wrong",
        "The end record counts 3 entries, but the central directory holds 4.",
        "does not hold exactly",
        patch(&|b| {
            let at = end(b);
            set16(b, at + 8, 3);
            set16(b, at + 10, 3);
        }),
    );
    set.refuse(
        "zip-gap-before-end-record",
        "Four bytes lie between the central directory and the end record.",
        "between its central directory and its end record",
        patch(&|b| {
            let at = end(b);
            b.splice(at..at, [0u8; 4]);
        }),
    );

    // ZIP64.
    set.refuse(
        "zip64-count-marker",
        "The end record's entry counts are 0xFFFF, which means ZIP64; format 0 has no ZIP64.",
        "larger than the trial format allows",
        patch(&|b| {
            let at = end(b);
            set16(b, at + 8, 0xffff);
            set16(b, at + 10, 0xffff);
        }),
    );
    set.refuse(
        "zip64-offset-marker",
        "The end record's directory offset is 0xFFFFFFFF, which means ZIP64.",
        "larger than the trial format allows",
        patch(&|b| {
            let at = end(b);
            set32(b, at + 16, u32::MAX);
        }),
    );
    set.refuse(
        "zip64-locator",
        "A ZIP64 end locator lies just before the end record.",
        "larger than the trial format allows",
        patch(&|b| {
            let at = end(b);
            let mut locator = 0x0706_4b50u32.to_le_bytes().to_vec();
            locator.resize(20, 0);
            b.splice(at..at, locator);
        }),
    );
    set.refuse(
        "zip64-size-marker",
        "An entry's size is 0xFFFFFFFF, which means ZIP64.",
        "larger than the trial format allows",
        with_raws(&|raws| raws[edit].size = u32::MAX),
    );

    // Where the entries lie.
    set.refuse(
        "zip-bytes-before-first-entry",
        "Four bytes come before the first entry, as in a program with an archive appended.",
        "before its first entry",
        {
            let raws = raws(base.clone());
            hand_built(b"MZ\0\0", &raws)
        },
    );
    set.refuse(
        "zip-entries-overlap",
        "The central directory places the third entry one byte early, inside the second.",
        "overlaps the one before it",
        patch(&|b| {
            let at = central(b, 2);
            let offset = le32(b, at + 42);
            set32(b, at + 42, offset - 1);
        }),
    );
    set.refuse(
        "zip-gap-between-entries",
        "The central directory places the third entry one byte late, leaving a byte no entry \
         accounts for.",
        "unaccounted bytes before the entry",
        patch(&|b| {
            let at = central(b, 2);
            let offset = le32(b, at + 42);
            set32(b, at + 42, offset + 1);
        }),
    );
    set.refuse(
        "zip-gap-before-directory",
        "Three bytes lie between the last entry's data and the central directory.",
        "unaccounted bytes before its central directory",
        patch(&|b| {
            let dir = central(b, 0);
            b.splice(dir..dir, [0u8; 3]);
            let at = end(b);
            set32(b, at + 16, dir as u32 + 3);
        }),
    );
    set.refuse(
        "zip-entry-runs-into-directory",
        "The last entry says it holds 1000 bytes, which run into the central directory.",
        "runs into its central directory",
        patch(&|b| {
            let (l, c) = (local(b, edit), central(b, edit));
            set32(b, l + 18, 1000);
            set32(b, l + 22, 1000);
            set32(b, c + 20, 1000);
            set32(b, c + 24, 1000);
        }),
    );
    set.refuse(
        "zip-no-local-header",
        "Where the central directory places an entry, there is no local header signature.",
        "no local header",
        patch(&|b| {
            let at = local(b, 2);
            b[at] = b'X';
        }),
    );

    // The local header repeats the central record.
    let disagreements: [(&str, &str, &'static str, fn(&mut Vec<u8>, usize)); 6] = [
        (
            "name",
            "its name (one letter differs)",
            "about its name",
            |b, at| b[at + 30] = b'n',
        ),
        ("flags", "its flags", "about its flags", |b, at| {
            set16(b, at + 6, 0)
        }),
        ("method", "its method", "about its method", |b, at| {
            set16(b, at + 8, 8)
        }),
        ("crc", "its CRC-32", "about its CRC-32", |b, at| {
            set32(b, at + 14, 0)
        }),
        (
            "packed-size",
            "its packed size",
            "about its packed size",
            |b, at| set32(b, at + 18, 1),
        ),
        ("size", "its size", "about its size", |b, at| {
            set32(b, at + 22, 1)
        }),
    ];
    for (name, what, holds, change) in disagreements {
        set.refuse(
            &format!("zip-local-header-disagrees-{name}"),
            &format!(
                "The local header of mod.toml disagrees with its central record about {what}."
            ),
            holds,
            patch(&|b| {
                let at = local(b, 1);
                change(b, at);
            }),
        );
    }

    // What an entry is.
    set.refuse(
        "zip-crc-mismatch",
        "One byte of an entry's data is changed, so it no longer matches its CRC-32.",
        "CRC-32",
        patch(&|b| {
            let at = data(b, edit);
            b[at] ^= 1;
        }),
    );
    set.refuse(
        "zip-method-other",
        "An entry says method 12 (bzip2); only stored (0) and Deflate (8) are allowed.",
        "packed with method 12",
        with_raws(&|raws| raws[edit].method = 12),
    );
    set.refuse(
        "zip-flag-encrypted",
        "An entry has ZIP flag 0x0001, encryption.",
        "ZIP flags",
        with_raws(&|raws| raws[edit].flags = 0x0801),
    );
    set.refuse(
        "zip-flag-data-descriptor",
        "An entry has ZIP flag 0x0008, a data descriptor after its data.",
        "ZIP flags",
        with_raws(&|raws| raws[edit].flags = 0x0808),
    );
    set.refuse(
        "zip-extra-field",
        "An entry has an extra field (a timestamp) in its central record and local header.",
        "extra field",
        with_raws(&|raws| raws[edit].extra = vec![0x55, 0x54, 1, 0, 0]),
    );
    set.refuse(
        "zip-extra-field-local-only",
        "An entry has an extra field in its local header only.",
        "extra field",
        patch(&|b| {
            let at = local(b, edit);
            let name_end = at + 30 + raw::le16(b, at + 26) as usize;
            b.splice(name_end..name_end, [0x55, 0x54, 0, 0]);
            set16(b, at + 28, 4);
            let e = end(b);
            let dir = le32(b, e + 16);
            set32(b, e + 16, dir + 4);
        }),
    );
    set.refuse(
        "zip-entry-comment",
        "An entry has a comment.",
        "has a comment",
        with_raws(&|raws| raws[edit].comment = b"hi".to_vec()),
    );
    set.refuse(
        "zip-symlink",
        "An entry made on Unix is a symbolic link.",
        "symbolic link",
        patch(&|b| {
            let at = central(b, edit);
            set16(b, at + 4, 0x0314);
            set32(b, at + 38, 0o120777 << 16);
        }),
    );
    set.refuse(
        "zip-symlink-under-msdos-host",
        "An entry whose host is MS-DOS still carries the Unix type of a symbolic link, which \
         some readers honour whatever the host.",
        "symbolic link",
        patch(&|b| {
            let at = central(b, edit);
            set32(b, at + 38, 0o120777 << 16);
        }),
    );
    set.refuse(
        "zip-folder-msdos-attribute",
        "An entry has the MS-DOS directory attribute (0x10).",
        "marked as a folder",
        patch(&|b| {
            let at = central(b, edit);
            set32(b, at + 38, 0x10);
        }),
    );
    set.refuse(
        "zip-folder-unix-type",
        "An entry made on Unix has the type of a directory.",
        "marked as a folder",
        patch(&|b| {
            let at = central(b, edit);
            set16(b, at + 4, 0x0314);
            set32(b, at + 38, 0o040755 << 16);
        }),
    );
    set.refuse(
        "zip-other-file-type",
        "An entry made on Unix has the type of a named pipe.",
        "not a plain file",
        patch(&|b| {
            let at = central(b, edit);
            set16(b, at + 4, 0x0314);
            set32(b, at + 38, 0o010644 << 16);
        }),
    );
    set.refuse(
        "zip-entry-over-256-mib",
        "A Deflate entry declares it unpacks to 256 MiB and one byte, over the limit of an entry.",
        "more than the 256 MiB",
        with_raws(&|raws| {
            let text = raws[1].packed.clone();
            raws[1] = Raw::deflated("mod.toml", &text);
            raws[1].size = (256 << 20) + 1;
        }),
    );
    set.refuse(
        "zip-stored-sizes-differ",
        "A stored entry's packed size and size differ.",
        "stored entry",
        with_raws(&|raws| raws[edit].size -= 1),
    );
    set.refuse(
        "zip-deflate-wrong-size",
        "A Deflate entry unpacks to one byte more than the size it declares.",
        "not one whole Deflate stream",
        with_raws(&|raws| {
            let text = raws[1].packed.clone();
            raws[1] = Raw::deflated("mod.toml", &text);
            raws[1].size -= 1;
        }),
    );
    set.refuse(
        "zip-deflate-cut-short",
        "A Deflate entry's stream is cut short by one byte.",
        "not one whole Deflate stream",
        with_raws(&|raws| {
            let text = raws[1].packed.clone();
            raws[1] = Raw::deflated("mod.toml", &text);
            raws[1].packed.pop();
        }),
    );
    set.refuse(
        "zip-deflate-bytes-after-stream",
        "A Deflate entry has a byte after the end of its stream.",
        "not one whole Deflate stream",
        with_raws(&|raws| {
            let text = raws[1].packed.clone();
            raws[1] = Raw::deflated("mod.toml", &text);
            raws[1].packed.push(0);
        }),
    );

    // Names.
    let named = |name: &[u8], flags: u16| {
        with_raws(&|raws| {
            let mut extra = Raw::stored("x", b"x");
            extra.name = name.to_vec();
            extra.flags = flags;
            raws.push(extra);
        })
    };
    let names: [(&str, &str, &[u8], &'static str); 15] = [
        ("empty", "An entry has an empty name.", b"", "empty name"),
        (
            "too-long",
            "An entry's name is 256 bytes long; at most 255 are allowed.",
            &[b'a'; 256],
            "at most 255 bytes",
        ),
        (
            "absolute",
            "An entry's name starts with `/`.",
            b"/data/0002-tail.edit",
            "absolute path",
        ),
        (
            "drive",
            "An entry's name starts with a drive, `C:`.",
            b"C:/data/0002-tail.edit",
            "absolute path",
        ),
        (
            "backslash",
            "An entry's name holds a backslash.",
            b"data\\0002-tail.edit",
            "backslash",
        ),
        (
            "control-character",
            "An entry's name holds a control character (0x01).",
            b"data/0002\x01tail.edit",
            "control character",
        ),
        (
            "dot-part",
            "An entry's name has a `.` part.",
            b"data/./0002-tail.edit",
            "`.` or `..` part",
        ),
        (
            "dot-dot-part",
            "An entry's name has a `..` part, which would lead out of the mod.",
            b"data/../../0002-tail.edit",
            "`.` or `..` part",
        ),
        (
            "empty-part",
            "An entry's name has an empty part (`//`).",
            b"data//0002-tail.edit",
            "`.` or `..` part",
        ),
        (
            "folder",
            "An entry's name ends in `/`, which makes it a folder.",
            b"data/",
            "ends in `/`",
        ),
        (
            "macosx",
            "An entry lies under `__MACOSX`, a folder a system tool leaves behind.",
            b"__MACOSX/data/._0001-tail.edit",
            "leaves behind",
        ),
        (
            "ds-store",
            "An entry is a `.DS_Store` file a system tool leaves behind.",
            b"data/.DS_Store",
            "leaves behind",
        ),
        (
            "thumbs-db",
            "An entry is `THUMBS.DB`: the left-behind names are matched with ASCII case ignored.",
            b"THUMBS.DB",
            "leaves behind",
        ),
        (
            "not-utf8",
            "An entry's name is not valid UTF-8 (the byte 0xFF).",
            b"data/\xff.edit",
            "not valid UTF-8",
        ),
        (
            "twice",
            "Two entries are named mod.toml, so readers could take different manifests.",
            b"mod.toml",
            "appears twice",
        ),
    ];
    for (name, why, bytes, holds) in names {
        set.refuse(
            &format!("zip-name-{name}"),
            why,
            holds,
            named(bytes, 0x0800),
        );
    }
    set.refuse(
        "zip-name-differs-only-in-case",
        "Entries named mod.toml and MOD.TOML differ only in case, which some systems cannot \
         tell apart.",
        "differ only in upper and lower case",
        named(b"MOD.TOML", 0x0800),
    );
    set.refuse(
        "zip-name-not-ascii-without-utf8-flag",
        "An entry's name goes beyond ASCII (`é`), but the entry has flags 0, so other readers \
         would take the name as code page 437.",
        "UTF-8 flag",
        named("data/é.edit".as_bytes(), 0),
    );

    // The first entry.
    set.refuse(
        "zip-first-entry-not-mimetype",
        "The first entry is mod.toml, not mimetype.",
        "does not begin with the `mimetype` entry",
        with_raws(&|raws| raws.swap(0, 1)),
    );
    set.refuse(
        "zip-mimetype-deflated",
        "The mimetype entry is packed with Deflate; it must be stored.",
        "must be stored",
        with_raws(&|raws| raws[0] = Raw::deflated("mimetype", MIMETYPE.as_bytes())),
    );
    set.refuse(
        "zip-mimetype-other",
        "The mimetype entry holds `application/zip`.",
        "`mimetype` entry reads",
        with_raws(&|raws| raws[0] = Raw::stored("mimetype", b"application/zip")),
    );
}
