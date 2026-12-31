//! Project files (`larp-project.toml`) a reader accepts, and ones it
//! refuses.

use super::*;

pub(super) fn projects(set: &mut Set) {
    let full = "format = 0\nid = \"fennec.winter-tail\"\nname = \"Winter Tail\"\n\
                author = \"Fennec\"\nbuilder = \"modkit\"\n";
    set.valid_project(
        "minimal",
        "A project file with only the keys a project gives: `format`, `id`, `name` and \
         `builder`; no `author`.",
        "format = 0\nid = \"example.tail\"\nname = \"Example Tail\"\nbuilder = \"modkit\"\n",
    );
    set.valid_project(
        "full",
        "The project file most project refusals start from: every key, the author too, built by \
         the builder named modkit.",
        full,
    );

    let swap = |from: &str, to: &str| replaced(full, from, to).into_bytes();
    set.refuse_project(
        "format-1",
        "The project file says format 1; this standard is format 0.",
        "written in format 1",
        &swap("format = 0", "format = 1"),
    );
    set.refuse_project(
        "format-missing",
        "The project file has no `format`.",
        "has no `format`",
        &swap("format = 0\n", ""),
    );
    set.refuse_project(
        "id-missing",
        "The project file has no `id`.",
        "has no `id`",
        &swap("id = \"fennec.winter-tail\"\n", ""),
    );
    set.refuse_project(
        "bad-id",
        "The project's id \"Fennec.Winter-Tail\" has upper-case letters.",
        "is not a mod id",
        &swap("\"fennec.winter-tail\"", "\"Fennec.Winter-Tail\""),
    );
    set.refuse_project(
        "name-missing",
        "The project file has no `name`.",
        "has no `name`",
        &swap("name = \"Winter Tail\"\n", ""),
    );
    set.refuse_project(
        "builder-missing",
        "The project file has no `builder`.",
        "has no `builder`",
        &swap("builder = \"modkit\"\n", ""),
    );
    let long = "m".repeat(65);
    // (name, the builder, why, the words of the refusal)
    let builders: [(&str, &str, &str, &'static str); 4] = [
        (
            "upper-case",
            "Modkit",
            "The project's builder is Modkit; a builder's name is in lower case.",
            "a builder is named",
        ),
        (
            "a-path",
            "/usr/bin/modkit",
            "The project's builder is a path to a program; a builder is a name, never a command.",
            "never given as a command",
        ),
        (
            "with-space",
            "mod kit",
            "The project's builder holds a space; a builder is a name, never a command.",
            "never given as a command",
        ),
        (
            "too-long",
            &long,
            "The project's builder is 65 letters long; at most 64 are allowed.",
            "1 to 64 lowercase letters",
        ),
    ];
    for (name, builder, why, holds) in builders {
        set.refuse_project(
            &format!("builder-{name}"),
            why,
            holds,
            &swap("\"modkit\"", &format!("\"{builder}\"")),
        );
    }
    set.refuse_project(
        "unknown-key",
        "The project file has a key `command` a project file does not have; any unknown key is a \
         refusal.",
        "unknown field `command`",
        format!("{full}command = \"modkit build\"\n").as_bytes(),
    );
    set.refuse_project(
        "byte-order-mark",
        "The project file starts with a UTF-8 byte-order mark (EF BB BF); it never starts with \
         one.",
        "byte-order mark",
        format!("\u{feff}{full}").as_bytes(),
    );
    set.refuse_project(
        "not-toml",
        "The project file is not TOML: the builder's name is not in quotes.",
        "cannot be read at line 5",
        &swap("\"modkit\"", "modkit"),
    );
}
