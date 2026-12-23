//! Check all fingerprint registries against the source tree from outside
//! the crate, since `lib.rs` itself enters the global translator key.

use std::path::{Path, PathBuf};

/// Every `.rs` under `dir`, recursively, relative to `root`.
fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            walk(root, &path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path.strip_prefix(root).unwrap().to_path_buf());
        }
    }
}

/// `path` with `/` separators, as `sources()`'s entries are written.
fn relative(path: &Path) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

const SCOPED: &[&str] = &["emit/rayquery.rs", "emit/alike.rs", "emit/own_bits.rs"];

const AUXILIARY: &[&str] = &[
    "emit/buffer_tests.rs",
    "emit/host.rs",
    "emit/rect.rs",
    "emit/tail_tests.rs",
    "emit/validator.rs",
];

/// Rule data is keyed by value. The remaining exemptions are reference
/// fragments confirmed to be unlinked by `sources.rs`.
fn exempt(relative: &str) -> bool {
    relative == "emit/bitcode/opt/licm/tests.rs" // Only compiled by the optimizer fixture tests.
        || (relative.starts_with("emit/by_hash/") && relative.ends_with(".rs"))
        || matches!(
            relative,
            "emit/sites/table.rs" | "emit/lower/perm.rs" | "emit/sites/plan.rs" | "ir/tests.rs"
        )
}

/// The source files in the requested registry, with bytes sorted by path.
fn source_contents(include: impl Fn(&str) -> bool) -> Vec<(String, Vec<u8>)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut paths = Vec::new();
    walk(&root, &root, &mut paths);
    let mut files: Vec<(String, Vec<u8>)> = paths
        .into_iter()
        .map(|path| relative(&path))
        .filter(|path| !exempt(path) && include(path))
        .map(|path| {
            let bytes = std::fs::read(root.join(&path)).unwrap();
            (path, bytes)
        })
        .collect();
    files.sort();
    files
}

/// `files` must be exactly `registered`, as a multiset of contents: the
/// first file whose bytes no entry has is named.
fn check(files: &[(String, Vec<u8>)], registered: &[&str]) -> Result<(), String> {
    let mut remaining: Vec<&str> = registered.to_vec();
    for (path, content) in files {
        let Some(index) = remaining.iter().position(|entry| entry.as_bytes() == content) else {
            return Err(format!("{path}: not registered"));
        };
        remaining.remove(index);
    }
    if !remaining.is_empty() {
        return Err(format!(
            "{} registered entries match no file",
            remaining.len()
        ));
    }
    Ok(())
}

fn core(path: &str) -> bool {
    !SCOPED.contains(&path) && !AUXILIARY.contains(&path)
}

#[test]
fn registries_cover_every_source_once() {
    for (name, files, registered) in [
        ("core", source_contents(core), larp_shader::sources()),
        ("scoped", source_contents(|path| SCOPED.contains(&path)), larp_shader::scoped_sources()),
        ("auxiliary", source_contents(|path| AUXILIARY.contains(&path)), larp_shader::aux_sources()),
    ] {
        check(&files, registered).unwrap_or_else(|error| panic!("{name} source registry: {error}"));
    }
}

/// The check fails on a file `sources()` does not list: the same files
/// plus one that was never registered (nothing is written to disk).
#[test]
fn sources_check_catches_an_unregistered_file() {
    let mut files = source_contents(core);
    files.push((
        "emit/added_later.rs".to_string(),
        b"// a source added later\n".to_vec(),
    ));
    let error =
        check(&files, larp_shader::sources()).expect_err("an unregistered source file must fail");
    eprintln!("simulated unregistered file: {error}");
    assert!(error.contains("emit/added_later.rs"), "{error}");
}
