//! Lists a reader accepts, and lists it refuses (section 12 of the
//! standard).

// `vec![0..8]` is a list of one claim, not a mistaken range of numbers.
#![allow(clippy::single_range_in_vec_init)]

use super::*;

/// The heading the reference writer gives `order.toml`.
const HEADING: &str = "# Your mods, top to bottom. LOWER WINS: where two mods change the same \
                       piece, the one lower in this list is used.\n";

pub(super) fn orders(set: &mut Set) {
    let one = format!(
        "{HEADING}format = 0\n\n[[mod]]\nid = \"example.tail\"\nfile = \"example-tail.larp\"\n\
         enabled = true\n"
    );
    let fit = hex(b"a synthetic check result");
    set.valid_order(
        "one",
        "The list most list refusals start from: one mod, switched on, under the heading the \
         reference writer gives the file.",
        &one,
    );
    set.valid_order(
        "empty",
        "A list with no mods: only `format`.",
        "format = 0\n",
    );
    set.valid_order(
        "list",
        "Four mods top to bottom: one switched off, one answered \"use-what-fits\" and one \
         answered \"off\" for a check result, each with the fingerprint it answered.",
        &format!(
            "{HEADING}format = 0\n\n\
             [[mod]]\nid = \"example.every-field\"\nfile = \"Every Field.larp\"\nenabled = true\n\n\
             [[mod]]\nid = \"example.one-piece\"\nfile = \"one-piece.larp\"\nenabled = false\n\n\
             [[mod]]\nid = \"example.two-pieces\"\nfile = \"two-pieces.larp\"\nenabled = true\n\
             if_other_files = \"use-what-fits\"\nanswered_for = \"{fit}\"\n\n\
             [[mod]]\nid = \"example.tail\"\nfile = \"example-tail.larp\"\nenabled = true\n\
             if_other_files = \"off\"\nanswered_for = \"{fit}\"\n"
        ),
    );
    let names = [
        "My Mod (v2) ü.larp",
        "x.y.larp",
        " leading-space.larp",
        "null.larp",
        "console.larp",
        "com10.larp",
        "a.nul.larp",
    ];
    let mut text = format!("{HEADING}format = 0\n");
    for (n, name) in names.iter().enumerate() {
        text.push_str(&format!(
            "\n[[mod]]\nid = \"example.name-{n}\"\nfile = {}\nenabled = true\n",
            crate::quoted(name)
        ));
    }
    text.push_str(&format!(
        "\n[[mod]]\nid = \"example.longest\"\nfile = \"{}.larp\"\nenabled = true\n",
        "a".repeat(250)
    ));
    set.valid_order(
        "file-names",
        "File names that are allowed though they look odd: spaces, brackets and letters beyond \
         ASCII, more than one dot, a leading space, names that only start like a Windows \
         device (null, console, com10, a.nul), and a name of 255 bytes.",
        &text,
    );

    let swap = |from: &str, to: &str| replaced(&one, from, to).into_bytes();
    let add = |lines: &str| format!("{one}{lines}").into_bytes();
    set.refuse_order(
        "not-toml",
        "The list is not TOML: a table header is not closed.",
        "(`[[mod]`)",
        &swap("[[mod]]", "[[mod]"),
    );
    set.refuse_order(
        "not-utf8",
        "The list holds the byte 0xFF in a comment, so it is not UTF-8.",
        "not UTF-8",
        &[one.as_bytes(), b"# \xff\n"].concat(),
    );
    set.refuse_order(
        "byte-order-mark",
        "The list starts with a UTF-8 byte-order mark (EF BB BF); a list never starts with one.",
        "byte-order mark",
        format!("\u{feff}{one}").as_bytes(),
    );
    set.refuse_order(
        "format-missing",
        "The list has no `format`.",
        "has no `format`",
        &swap("format = 0\n", ""),
    );
    set.refuse_order(
        "format-1",
        "The list says format 1; this standard is format 0.",
        "written in format 1",
        &swap("format = 0", "format = 1"),
    );
    set.refuse_order(
        "format-not-a-number",
        "The list's `format` is the text \"0\".",
        "not a whole number",
        &swap("format = 0", "format = \"0\""),
    );
    set.refuse_order(
        "unknown-key",
        "The list has a key `colour` the list does not have; any unknown key is a refusal.",
        "unknown field `colour`",
        &swap("format = 0", "format = 0\ncolour = \"orange\""),
    );
    set.refuse_order(
        "unknown-key-in-entry",
        "An entry has a key `priority` the list does not have.",
        "unknown field `priority`",
        &add("priority = 3\n"),
    );
    set.refuse_order(
        "extension-table",
        "The list has an `[x]` table; the list has no extension area.",
        "unknown field `x`",
        &add("\n[x]\nnote = 1\n"),
    );
    for key in ["id", "file", "enabled"] {
        let line = match key {
            "id" => "id = \"example.tail\"\n",
            "file" => "file = \"example-tail.larp\"\n",
            _ => "enabled = true\n",
        };
        let holds: &'static str = match key {
            "id" => "missing field `id`",
            "file" => "gives neither `file` nor `project`",
            _ => "missing field `enabled`",
        };
        set.refuse_order(
            &format!("{key}-missing"),
            &format!(
                "An entry has no `{key}`; every entry gives `id`, `enabled`, and `file` or \
                 `project`."
            ),
            holds,
            &swap(line, ""),
        );
    }
    set.refuse_order(
        "enabled-not-boolean",
        "An entry's `enabled` is the text \"yes\", not true or false.",
        "(`enabled = \"yes\"`): invalid type",
        &swap("enabled = true", "enabled = \"yes\""),
    );
    set.refuse_order(
        "bad-id",
        "An entry's id \"Example.Tail\" has upper-case letters.",
        "is not a mod id",
        &swap("id = \"example.tail\"", "id = \"Example.Tail\""),
    );
    set.refuse_order(
        "id-twice",
        "The list names the mod example.tail twice.",
        "lists the mod example.tail twice",
        &add("\n[[mod]]\nid = \"example.tail\"\nfile = \"other.larp\"\nenabled = false\n"),
    );
    set.refuse_order(
        "file-twice",
        "Two entries name the file example-tail.larp, once as Example-Tail.larp: files are \
         compared with ASCII case ignored.",
        "lists the file",
        &add("\n[[mod]]\nid = \"example.other\"\nfile = \"Example-Tail.larp\"\nenabled = true\n"),
    );
    // (name, the file as TOML writes it, why, the words of the refusal)
    let files: [(&str, &str, &str, &'static str); 12] = [
        (
            "in-folder",
            "mods/example-tail.larp",
            "An entry's file is mods/example-tail.larp, a file in a folder.",
            "right in the mods folder",
        ),
        (
            "backslash",
            "mods\\\\example-tail.larp",
            "An entry's file holds a backslash.",
            "right in the mods folder",
        ),
        (
            "not-larp",
            "example-tail.LARP",
            "An entry's file ends in .LARP; the ending is .larp in lower case.",
            "right in the mods folder",
        ),
        (
            "extension-only",
            ".larp",
            "An entry's file is .larp, with no name before the ending.",
            "right in the mods folder",
        ),
        (
            "colon",
            "c:example-tail.larp",
            "An entry's file holds a colon.",
            "right in the mods folder",
        ),
        (
            "control-character",
            "example\\u0007tail.larp",
            "An entry's file holds a control character (0x07).",
            "right in the mods folder",
        ),
        (
            "device-name",
            "nul.larp",
            "An entry's file is nul.larp; NUL is a name Windows keeps for a device.",
            "Windows keeps for a device",
        ),
        (
            "device-name-before-dots",
            "lpt1 .tail.larp",
            "An entry's file is \"lpt1 .tail.larp\": Windows reads LPT1, with the spaces before \
             the first dot dropped, as a device whatever follows.",
            "Windows keeps for a device",
        ),
        (
            "space-before-extension",
            "example-tail .larp",
            "An entry's file has a space just before .larp, which Windows drops.",
            "a space or a dot just before",
        ),
        (
            "dot-before-extension",
            "example-tail..larp",
            "An entry's file has a dot just before .larp, which Windows drops.",
            "a space or a dot just before",
        ),
        (
            "asterisk",
            "example*tail.larp",
            "An entry's file holds an asterisk, which Windows cannot hold in a name.",
            "Windows cannot hold in a name",
        ),
        (
            "quotation-mark",
            "example\\\"tail.larp",
            "An entry's file holds a quotation mark, which Windows cannot hold in a name.",
            "Windows cannot hold in a name",
        ),
    ];
    for (name, file, why, holds) in files {
        set.refuse_order(
            &format!("file-{name}"),
            why,
            holds,
            &swap("\"example-tail.larp\"", &format!("\"{file}\"")),
        );
    }
    set.refuse_order(
        "file-too-long",
        "An entry's file name is 257 bytes long (126 letters of two bytes, then .larp); at most \
         255 are allowed.",
        "is 257 bytes long",
        &swap("example-tail.larp", &format!("{}.larp", "é".repeat(126))),
    );
    set.refuse_order(
        "answer-without-fingerprint",
        "An entry gives `if_other_files` but no `answered_for`.",
        "gives `if_other_files` but no `answered_for`",
        &add("if_other_files = \"off\"\n"),
    );
    set.refuse_order(
        "fingerprint-without-answer",
        "An entry gives `answered_for` but no `if_other_files`.",
        "gives `answered_for` but no `if_other_files`",
        &add(&format!("answered_for = \"{fit}\"\n")),
    );
    set.refuse_order(
        "answer-other-word",
        "An entry's `if_other_files` is \"Off\"; it must be \"use-what-fits\" or \"off\".",
        "must be \"use-what-fits\" or \"off\"",
        &add(&format!(
            "if_other_files = \"Off\"\nanswered_for = \"{fit}\"\n"
        )),
    );
    set.refuse_order(
        "fingerprint-upper-case",
        "An entry's `answered_for` is written in upper-case hex.",
        "64 lowercase hex digits",
        &add(&format!(
            "if_other_files = \"off\"\nanswered_for = \"{}\"\n",
            fit.to_uppercase()
        )),
    );
    set.refuse_order(
        "fingerprint-short",
        "An entry's `answered_for` has 63 hex digits.",
        "64 lowercase hex digits",
        &add(&format!(
            "if_other_files = \"off\"\nanswered_for = \"{}\"\n",
            &fit[1..]
        )),
    );
    let mut many = String::from("format = 0\nmod = [\n");
    for n in 0..65_535 {
        many.push_str(&format!(
            "{{id=\"a.m{n}\",file=\"{n}.larp\",enabled=true}},\n"
        ));
    }
    many.push_str("]\n");
    set.refuse_order(
        "too-many-mods",
        "The list holds 65535 mods; it holds at most 65534.",
        "lists 65535 mods; at most 65534",
        many.as_bytes(),
    );
    projects(set, &one, &fit);
}

/// Lists whose entries name a project, a folder in the mods folder, by
/// `project` in place of `file`. `one` is the list most list refusals start
/// from; `fit` a fingerprint.
fn projects(set: &mut Set, one: &str, fit: &str) {
    let entry = "\n[[mod]]\nid = \"example.ears\"\nproject = \"ears-work\"\nenabled = true\n";
    let both = format!("{one}{entry}");
    set.valid_order(
        "project",
        "Two mods: example.tail from a file, and example.ears from the project ears-work, a \
         folder in the mods folder, named by `project` in place of `file`.",
        &both,
    );
    set.valid_order(
        "project-answered",
        "An entry that names a project, answered \"use-what-fits\" for a check result, with the \
         fingerprint it answered.",
        &format!("{both}if_other_files = \"use-what-fits\"\nanswered_for = \"{fit}\"\n"),
    );

    let swap = |from: &str, to: &str| replaced(&both, from, to).into_bytes();
    set.refuse_order(
        "file-and-project",
        "The second entry gives both `file` and `project`; an entry names its mod by one of \
         them.",
        "gives both `file` and `project`",
        &swap(
            "project = \"ears-work\"\n",
            "file = \"ears.larp\"\nproject = \"ears-work\"\n",
        ),
    );
    set.refuse_order(
        "neither-file-nor-project",
        "The second entry gives neither `file` nor `project`; an entry names its mod by one of \
         them.",
        "gives neither `file` nor `project`",
        &swap("project = \"ears-work\"\n", ""),
    );
    // (name, the project as TOML writes it, why, the words of the refusal)
    let projects: [(&str, &str, &str, &'static str); 6] = [
        (
            "in-folder",
            "work/ears-work",
            "An entry's project is work/ears-work, a folder in a folder; a project is a folder \
             right in the mods folder.",
            "not the name of a folder right in the mods folder",
        ),
        (
            "ends-larp",
            "ears-work.larp",
            "An entry's project is ears-work.larp; a name that ends .larp names a mod file.",
            "which names a mod file",
        ),
        (
            "device-name",
            "aux",
            "An entry's project is aux; AUX is a name Windows keeps for a device.",
            "would not read it as a folder",
        ),
        (
            "dot-at-end",
            "ears-work.",
            "An entry's project ends in a dot, which Windows drops.",
            "ends in a space or a dot",
        ),
        (
            "asterisk",
            "ears*work",
            "An entry's project holds an asterisk, which Windows cannot hold in a name.",
            "Windows cannot hold in a name",
        ),
        (
            "quotation-mark",
            "ears\\\"work",
            "An entry's project holds a quotation mark, which Windows cannot hold in a name.",
            "Windows cannot hold in a name",
        ),
    ];
    for (name, project, why, holds) in projects {
        set.refuse_order(
            &format!("project-{name}"),
            why,
            holds,
            &swap("\"ears-work\"", &format!("\"{project}\"")),
        );
    }
    set.refuse_order(
        "project-twice",
        "Two entries name the project ears-work, once as Ears-Work: projects are compared with \
         ASCII case ignored.",
        "lists the project",
        format!(
            "{both}\n[[mod]]\nid = \"example.other\"\nproject = \"Ears-Work\"\nenabled = true\n"
        )
        .as_bytes(),
    );
}
