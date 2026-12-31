//! Mods refused for their manifest (section 6 of the standard).

// `vec![0..8]` is a list of one claim, not a mistaken range of numbers.
#![allow(clippy::single_range_in_vec_init)]

use super::*;

pub(super) fn manifests(game: &Game, set: &mut Set) {
    let base = tail(game);
    let text = |change: &dyn Fn(String) -> String| with_manifest(base.clone(), change);
    let swap = |from: &'static str, to: String| text(&move |t| replaced(&t, from, &to));
    let add = |lines: String| text(&move |t| format!("{t}{lines}"));

    set.refuse(
        "manifest-not-toml",
        "mod.toml is not TOML: a string is not closed.",
        "at line 3 (`name = \"Example Tail`)",
        swap("name = \"Example Tail\"", "name = \"Example Tail".into()),
    );
    set.refuse(
        "manifest-wrong-type",
        "`name` is a number, not text.",
        "(`name = 5`): invalid type",
        swap("name = \"Example Tail\"", "name = 5".into()),
    );
    set.refuse(
        "manifest-byte-order-mark",
        "mod.toml starts with a UTF-8 byte-order mark (EF BB BF); the TOML files of a mod never \
         start with one.",
        "byte-order mark",
        text(&|t| format!("\u{feff}{t}")),
    );
    set.refuse(
        "manifest-nesting-65-deep",
        "mod.toml holds, in its `x` table, a value 65 levels deep: `x` is at depth 1, \
         `x.example-packer` at 2, the array `nest` at 3, and 62 arrays one in another hold the \
         number 0. TOML in a mod nests at most 64 levels deep.",
        "more than 64 levels deep",
        add(nest(62)),
    );
    set.refuse(
        "manifest-format-missing",
        "mod.toml has no `format`.",
        "has no `format`",
        swap("format = 0\n", String::new()),
    );
    set.refuse(
        "manifest-format-1",
        "`format` is 1; this standard is format 0, and a reader refuses a format it does not \
         know.",
        "written in format 1",
        swap("format = 0", "format = 1".into()),
    );
    set.refuse(
        "manifest-format-not-a-number",
        "`format` is the text \"0\", not a whole number.",
        "not a whole number",
        swap("format = 0", "format = \"0\"".into()),
    );
    for key in ["id", "name", "version", "game"] {
        let line = match key {
            "id" => "id = \"example.tail\"\n",
            "name" => "name = \"Example Tail\"\n",
            "version" => "version = \"1.0.0\"\n",
            _ => "game = \"7952987A\"\n",
        };
        let holds: &'static str = match key {
            "id" => "has no `id`",
            "name" => "has no `name`",
            "version" => "has no `version`",
            _ => "has no `game`",
        };
        set.refuse(
            &format!("manifest-{key}-missing"),
            &format!("mod.toml has no `{key}`, one of the five required keys."),
            holds,
            swap(line, String::new()),
        );
    }
    set.refuse(
        "manifest-name-empty",
        "`name` is empty, which counts as missing.",
        "has no `name`",
        swap("name = \"Example Tail\"", "name = \"\"".into()),
    );
    let ids: [(&str, &str, &str); 6] = [
        ("uppercase", "Example.tail", "has an upper-case letter"),
        ("one-part", "example", "has one part, not two"),
        ("three-parts", "example.tail.two", "has three parts"),
        (
            "part-too-long",
            "abcdefghijklmnopqrstuvwxyz0123456.tail",
            "has a part of 33 characters; at most 32 are allowed",
        ),
        (
            "starts-with-hyphen",
            "-example.tail",
            "has a part starting with a hyphen",
        ),
        ("underscore", "example.tail_two", "holds an underscore"),
    ];
    for (name, id, what) in ids {
        set.refuse(
            &format!("manifest-id-{name}"),
            &format!("The id {id:?} {what}."),
            "is not a mod id",
            swap(
                "id = \"example.tail\"",
                format!("id = {}", crate::quoted(id)),
            ),
        );
    }
    set.refuse(
        "manifest-overlaps-not-an-id",
        "`overlaps` names \"tail\", which is not a mod id.",
        "is not a mod id",
        add("overlaps = [\"tail\"]\n".into()),
    );
    set.refuse(
        "manifest-built-on-id-not-an-id",
        "A `[[built_on]]` table gives the id \"Tail\", which is not a mod id.",
        "is not a mod id",
        add("\n[[built_on]]\nname = \"Tail\"\nid = \"Tail\"\n".into()),
    );
    let versions: [(&str, &str, &str); 7] = [
        ("two-numbers", "1.0", "has two numbers, not three"),
        ("four-numbers", "1.0.0.0", "has four numbers, not three"),
        (
            "empty-number",
            "1..0",
            "has an empty number between its dots",
        ),
        (
            "non-ascii-digit",
            "1.0.\u{661}",
            "ends in U+0661, an Arabic-Indic digit one: the numbers are written in the ASCII \
             digits 0 to 9 only",
        ),
        ("leading-zero", "1.01.0", "has a number with a leading zero"),
        (
            "too-large",
            "4294967296.0.0",
            "has a number over 4294967295",
        ),
        ("plus", "1.0.+1", "has a sign"),
    ];
    for (name, version, what) in versions {
        set.refuse(
            &format!("manifest-version-{name}"),
            &format!("The version {version:?} {what}."),
            "three whole numbers joined by dots",
            swap(
                "version = \"1.0.0\"",
                format!("version = {}", crate::quoted(version)),
            ),
        );
    }
    set.refuse(
        "manifest-version-not-text",
        "`version` is a TOML array, not text.",
        "(`version = [1, 0, 0]`): invalid type",
        swap("version = \"1.0.0\"", "version = [1, 0, 0]".into()),
    );
    set.refuse(
        "manifest-other-game",
        "`game` is 0000FFFF, another title's id.",
        "is for the game \"0000FFFF\"",
        swap("game = \"7952987A\"", "game = \"0000FFFF\"".into()),
    );
    set.refuse(
        "manifest-game-lower-case",
        "`game` is 7952987a: the id is compared exactly, so lower case is another id.",
        "is for the game \"7952987a\"",
        swap("game = \"7952987A\"", "game = \"7952987a\"".into()),
    );
    set.refuse(
        "manifest-needs-options",
        "`needs` lists \"options\", which format 0 keeps for later and a trial reader does not \
         have.",
        "needs \"options\", which this loader does not have yet",
        add("needs = [\"options\"]\n".into()),
    );
    set.refuse(
        "manifest-needs-unknown",
        "`needs` lists \"colour-sets\", a feature format 0 does not name.",
        "needs \"colour-sets\"",
        add("needs = [\"colour-sets\"]\n".into()),
    );
    set.refuse(
        "manifest-option-without-needs",
        "The manifest has an `[[option]]` table but does not list \"options\" in `needs`.",
        "does not list \"options\" in `needs`",
        add("\n[[option]]\nname = \"colour\"\n".into()),
    );
    set.refuse(
        "manifest-permission-other-word",
        "`permissions.remix` is \"maybe\"; it must be \"yes\", \"ask\" or \"no\".",
        "must be \"yes\", \"ask\" or \"no\"",
        add("\n[permissions]\nremix = \"maybe\"\n".into()),
    );
    set.refuse(
        "manifest-permission-capitalised",
        "`permissions.reupload` is \"No\"; the words are lower case.",
        "must be \"yes\", \"ask\" or \"no\"",
        add("\n[permissions]\nreupload = \"No\"\n".into()),
    );
    set.refuse(
        "manifest-made-with-without-version",
        "`made_with` gives a tool but no version; both are required when it is given.",
        "missing field `version`",
        add("made_with = { tool = \"example-packer\" }\n".into()),
    );
    set.refuse(
        "manifest-made-with-tool-empty",
        "`made_with` gives the tool as empty text; when `made_with` is given, its tool and \
         version are named.",
        "`made_with.tool` is empty",
        add("made_with = { tool = \"\", version = \"0.1.0\" }\n".into()),
    );
    set.refuse(
        "manifest-made-with-version-empty",
        "`made_with` gives the version as empty text.",
        "`made_with.version` is empty",
        add("made_with = { tool = \"example-packer\", version = \"\" }\n".into()),
    );
    set.refuse(
        "manifest-name-too-long",
        "`name` is 81 characters long; at most 80 are allowed.",
        "`name` is 81 characters long",
        swap(
            "name = \"Example Tail\"",
            format!("name = \"{}\"", "é".repeat(81)),
        ),
    );
    set.refuse(
        "manifest-description-too-long",
        "`description` is 4001 characters long; at most 4000 are allowed.",
        "`description` is 4001 characters long",
        add(format!("description = \"{}\"\n", "é".repeat(4001))),
    );
    set.refuse(
        "manifest-terms-too-long",
        "`terms` is 4001 characters long; at most 4000 are allowed.",
        "`terms` is 4001 characters long",
        add(format!("terms = \"{}\"\n", "x".repeat(4001))),
    );
    set.refuse(
        "manifest-text-too-long",
        "`contact` is 201 characters long; text other than the name, the description and the \
         terms holds at most 200.",
        "`contact` is 201 characters long",
        add(format!("contact = \"{}\"\n", "x".repeat(201))),
    );
    set.refuse(
        "manifest-list-item-too-long",
        "An item of `made_for` is 201 characters long; at most 200 are allowed.",
        "`made_for` is 201 characters long",
        add(format!("made_for = [\"{}\"]\n", "1".repeat(201))),
    );
    set.refuse(
        "manifest-list-too-long",
        "`made_for` has 65 items; a list holds at most 64.",
        "65 items in `made_for`",
        add(format!(
            "made_for = [{}]\n",
            vec!["\"1.0.0.0\""; 65].join(", ")
        )),
    );
    set.refuse(
        "manifest-too-many-credits",
        "The manifest has 65 `[[credit]]` tables; at most 64 are allowed.",
        "65 items in `credit`",
        add("\n[[credit]]\nname = \"A. Maker\"\n".repeat(65)),
    );
    // The manifest's `needs` (section 6.2), from the mod whose `tail` needs
    // "x-example" (valid/piece-needs.larp). Only mod.toml changes.
    let needs = |names: &[&str], from: &'static str, to: String| {
        with_manifest(needing(game, names), |t| replaced(&t, from, &to))
    };
    const ONE: &str = "needs = [\"x-example\"]";
    set.refuse(
        "manifest-needs-leaves-out-a-piece-s-name",
        "The piece `tail` needs \"x-example\", but the manifest leaves `needs` out; the manifest \
         lists every name its pieces need.",
        "needs \"x-example\", but mod.toml does not list it",
        needs(&["x-example"], "needs = [\"x-example\"]\n", String::new()),
    );
    set.refuse(
        "manifest-needs-a-name-no-piece-needs",
        "The manifest's `needs` lists \"x-example\" and \"x-other\", but no piece needs \
         \"x-other\"; the manifest lists exactly the names its pieces need.",
        "needs \"x-other\" by its mod.toml, but no piece",
        needs(
            &["x-example"],
            ONE,
            "needs = [\"x-example\", \"x-other\"]".into(),
        ),
    );
    set.refuse(
        "manifest-needs-not-a-name",
        "The manifest's `needs` lists \"x example\", which holds a space; a capability name is 1 \
         to 200 ASCII letters, digits, `-`, `_` or `:`.",
        "\"x example\" in `needs`, which is not a capability name",
        needs(&["x-example"], ONE, "needs = [\"x example\"]".into()),
    );
    set.refuse(
        "manifest-needs-out-of-order",
        "The manifest's `needs` lists \"x-other\" before \"x-example\"; the names are listed in \
         ascending order of their bytes.",
        "\"x-example\" after \"x-other\"",
        needs(
            &["x-example", "x-other"],
            "needs = [\"x-example\", \"x-other\"]",
            "needs = [\"x-other\", \"x-example\"]".into(),
        ),
    );
    set.refuse(
        "manifest-needs-twice",
        "The manifest's `needs` lists \"x-example\" twice.",
        "\"x-example\" twice",
        needs(
            &["x-example"],
            ONE,
            "needs = [\"x-example\", \"x-example\"]".into(),
        ),
    );
}
