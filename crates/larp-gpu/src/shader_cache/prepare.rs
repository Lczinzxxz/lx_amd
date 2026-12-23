use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use larp_pipeline::CacheKey;
use larp_shader::{Container, DxilProgram, FourCC};

use super::{CACHE, HostShader, KEYED, build, decode};

mod immutable;
use immutable::ProofFiles;

const FILE: &str = ".translated-sets";
const MAX_MARKER_BYTES: u64 = 64 << 10;
const MAX_RECORDS: usize = 32;

struct Preparation {
    keys: HashMap<(blake3::Hash, bool), CacheKey>,
    visited: u64,
    failed: bool,
}

static ACTIVE: AtomicBool = AtomicBool::new(false);
static PREPARATION: Mutex<Option<Preparation>> = Mutex::new(None);

/// Preserve the pre-proof cache identity. The rest of shader_cache.rs stays
/// in the identity, including future changes to the translator and encoding.
pub(super) fn cache_source_identity(source: &str) -> String {
    let eol = if source.contains("\r\n") { "\r\n" } else { "\n" };
    let addition = format!("pub(crate) mod prepare;{eol}{eol}");
    let memory_only = format!("    prepare::failed(); // prepare-proof: memory-only result{eol}");
    let build_input = format!("        let source = prepare::cache_source_identity(include_str!(\"shader_cache.rs\"));{eol}");
    let packed_module = format!("pub(crate) mod packed;{eol}");
    source.replacen(&packed_module, "", 1)
        .replacen("if let Ok(bytes) = packed::read(cache, &path)", "if let Ok(bytes) = std::fs::read(&path)", 1)
        .replacen(&addition, "", 1)
        .replacen(&memory_only, "", 1)
        .replacen(&build_input, "", 1)
        .replacen(".chain([source.as_str()])", r#".chain([include_str!("shader_cache.rs")])"#, 1)
}

pub(crate) fn begin() -> bool {
    if CACHE.get().is_none() {
        return false;
    }
    let mut state = PREPARATION.lock().unwrap_or_else(|e| e.into_inner());
    if state.is_some() {
        return false;
    }
    *state = Some(Preparation {
        keys: HashMap::new(),
        visited: 0,
        failed: false,
    });
    ACTIVE.store(true, Ordering::Release);
    true
}

pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

pub(crate) fn failed() {
    if active()
        && let Some(state) = PREPARATION.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
    {
        state.failed = true;
    }
}

pub(crate) fn visited(count: u64) {
    if active()
        && let Some(state) = PREPARATION.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
    {
        state.visited = count;
    }
}

/// The same converter, prefix and full contents used by the normal cache lookup.
/// The closure cannot run: this constructs a key and never asks for conversion.
fn key_for(container: &[u8], quad: bool) -> CacheKey {
    let converter = super::Translate {
        id: if quad { "shader-quad-mask.dxil" } else { "shader.dxil" },
        translate: |_: &[u8]| -> Result<HostShader, String> { unreachable!("Prepare proof is read-only") },
        ran: AtomicBool::new(false),
    };
    let settings = build();
    let flags = [
        u8::from(larp_shader::emit::host_uses_wave32()),
        u8::from(larp_shader::emit::differs_by_diagnostics(container)),
    ];
    let rules = larp_shader::emit::rules_for(container);
    let parts = [&settings[..], &flags[..], &rules[..], container];
    debug_assert_eq!(KEYED, settings.len() + flags.len() + rules.len());
    CacheKey::from_parts(&converter, &parts)
}

pub(crate) fn expect(full_hash: blake3::Hash, container: &[u8], quad: bool) {
    if let Some(state) = PREPARATION.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        // Recipes share shader containers. Derive each variant's key only once.
        state.keys.entry((full_hash, quad)).or_insert_with(|| key_for(container, quad));
    }
}

/// Validate the actual persisted bytes, including the container and its digest.
fn valid_entry(bytes: &[u8]) -> bool {
    let Some(shader) = decode(bytes) else { return false };
    let Ok(container) = Container::parse(&shader.dxil) else { return false };
    if container.size != shader.dxil.len() || container.digest != larp_shader::emit::container_digest(&shader.dxil) {
        return false;
    }
    container.part(FourCC::DXIL).is_some_and(|part| {
        DxilProgram::parse(part.data).is_ok_and(|program| program.is_standard_layout())
    })
}

impl Preparation {
    fn verified(&self, all_recipes: usize, completed: bool, mut present: impl FnMut(&CacheKey) -> bool) -> Option<NonZeroUsize> {
        if !completed || self.failed || self.visited != all_recipes as u64 {
            return None;
        }
        let count = NonZeroUsize::new(self.keys.len())?;
        self.keys.values().all(&mut present).then_some(count)
    }
}

fn publish_verified(
    cache: &larp_pipeline::Cache,
    state: &Preparation,
    build: blake3::Hash,
    catalog: blake3::Hash,
    recipes: usize,
    completed: bool,
) -> io::Result<Option<NonZeroUsize>> {
    let mut files = ProofFiles::default();
    let verified = state.verified(recipes, completed, |key| files.pin(&cache.path_for(key)));
    if let Some(count) = verified {
        write_marker(cache.root(), build, catalog, recipes, count)?;
        drop(files);
    }
    Ok(verified)
}

pub(crate) fn finish(proof: crate::pipeline::PrepareProof, completed: bool) {
    ACTIVE.store(false, Ordering::Release);
    let Some(state) = PREPARATION.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    let Some(cache) = CACHE.get() else { return };
    let build = blake3::Hash::from_bytes(*build());
    match publish_verified(cache, &state, build, proof.fingerprint, proof.recipes, completed) {
        Ok(Some(count)) => tracing::info!(%build, catalog = %proof.fingerprint, recipes = proof.recipes,
            dxil_entries = count.get(), "Prepare: recorded verified shader cache entries"),
        Ok(None) => tracing::info!(recipes = proof.recipes, visited = state.visited, keys = state.keys.len(),
            failed = state.failed, "Prepare: full shader cache persistence was not proved"),
        Err(error) => tracing::warn!(%error, "Prepare: could not publish the verified shader marker"),
    }
}

/// History by effective cache build and catalog. The marker is informational.
fn write_marker(
    dir: &Path,
    build: blake3::Hash,
    catalog: blake3::Hash,
    recipes: usize,
    count: NonZeroUsize,
) -> io::Result<()> {
    use std::fs::{File, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt;

    let _lease = OpenOptions::new().write(true).create(true).truncate(false).share_mode(0)
        .open(dir.join(".translated-sets.lock"))?;
    let dest = dir.join(FILE);
    let mut body = String::new();
    match File::open(&dest) {
        Ok(file) => {
            file.take(MAX_MARKER_BYTES + 1).read_to_string(&mut body)?;
            if body.len() as u64 > MAX_MARKER_BYTES {
                return Err(io::Error::other("shader marker exceeds its size limit"));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let prefix = format!("lx-prepare-v1 {build} {catalog} ");
    let mut rows: Vec<_> = body.lines().filter(|line| !line.trim().is_empty() && !line.starts_with(&prefix)).collect();
    if rows.len() >= MAX_RECORDS {
        rows.drain(..rows.len() + 1 - MAX_RECORDS);
    }
    let tmp = dest.with_extension(format!("{}.tmp", std::process::id()));
    let mut output = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let written = (|| {
        for row in rows {
            writeln!(output, "{row}")?;
        }
        writeln!(output, "{prefix}{recipes} {count}")?;
        output.sync_all()
    })();
    drop(output);
    let published = written.and_then(|()| std::fs::rename(&tmp, &dest));
    if published.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    published
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shader_cache::{cached, encode};

    fn fixture_dir(label: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("lx-prepare-{label}-{}", std::process::id()))
    }

    #[test]
    fn prepare_persistence_requires_the_exact_valid_key_for_every_expected_shader() {
        let dir = fixture_dir("persistence");
        let cache = larp_pipeline::Cache::open(&dir).unwrap();
        let input = b"synthetic PC translation input";
        let translator = larp_shader::emit::host::stub_ps;
        let settings = build();
        let wave32 = larp_shader::emit::host_uses_wave32();
        let diagnostics = larp_shader::emit::differs_by_diagnostics(input);
        let rules = larp_shader::emit::rules_for(input);
        let compile = || cached(&cache, "shader.dxil", settings, wave32, diagnostics, &rules, input, |_| Ok(translator()));
        let key = key_for(input, false);
        let quad = key_for(input, true);
        assert_ne!(key, quad);
        let mut proof = Preparation {
            keys: HashMap::from([((blake3::hash(input), false), key)]),
            visited: 3,
            failed: false,
        };
        let build_digest = blake3::Hash::from_bytes(*settings);
        let catalog = blake3::hash(b"catalog");
        let marker = dir.join(FILE);
        let run = |state: &Preparation, recipes, completed| {
            publish_verified(&cache, state, build_digest, catalog, recipes, completed).unwrap()
        };
        assert!(run(&proof, 3, true).is_none());
        assert!(!marker.exists());
        let persisted = compile().unwrap();
        assert!(valid_entry(&encode(&persisted)));
        assert!(run(&proof, 3, false).is_none());
        assert!(run(&proof, 4, true).is_none());
        proof.failed = true;
        assert!(run(&proof, 3, true).is_none());
        proof.failed = false;
        assert!(!marker.exists());
        assert_eq!(run(&proof, 3, true).unwrap().get(), 1);
        let verified = std::fs::read(&marker).unwrap();
        proof.keys.insert((blake3::hash(input), true), quad);
        assert!(run(&proof, 3, true).is_none(), "a normal translation cannot prove a quad variant");
        proof.keys.remove(&(blake3::hash(input), true));
        let mut broken = persisted;
        broken.dxil[4] ^= 1;
        std::fs::write(cache.path_for(&key), encode(&broken)).unwrap();
        assert!(run(&proof, 3, true).is_none(), "same-length corruption");
        std::fs::write(cache.path_for(&key), []).unwrap();
        assert!(run(&proof, 3, true).is_none());
        proof.keys.clear();
        assert!(run(&proof, 3, true).is_none(), "zero output");
        assert_eq!(std::fs::read(&marker).unwrap(), verified, "failed runs do not change the record");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn proof_only_source_edits_preserve_every_other_byte() {
        let old = "use old;\r\n\r\nstatic CACHE: () = ();\n        take().chain([include_str!(\"shader_cache.rs\")]);\r\n";
        let new = old.replace("static CACHE", "pub(crate) mod prepare;\r\n\r\n    prepare::failed(); // prepare-proof: memory-only result\r\nstatic CACHE")
            .replace("        take()", "        let source = prepare::cache_source_identity(include_str!(\"shader_cache.rs\"));\r\n        take()")
            .replace(r#".chain([include_str!("shader_cache.rs")])"#, ".chain([source.as_str()])");
        assert_eq!(cache_source_identity(&new), old);
        assert_ne!(cache_source_identity(&new.replace("use old", "use changed")), old);
    }

    #[test]
    fn p80_source_and_mode_remain_in_the_prepare_cache_identity() {
        let source = include_str!("../shader_cache.rs");
        let canonical = cache_source_identity(source);
        let p80 = r#"            hash.update(b"LARP_MED3_IEEE=1\0");"#;
        let expected = p80.replace("1\\0", "2\\0");
        assert!(canonical.contains(p80));
        assert_eq!(cache_source_identity(&source.replace(p80, &expected)), canonical.replace(p80, &expected));

        let codec = r#"const MAGIC: &[u8; 4] = b"VSH1";"#;
        assert!(canonical.contains(codec));
        let newer = codec.replace("VSH1", "VSH2");
        assert_eq!(cache_source_identity(&source.replace(codec, &newer)), canonical.replace(codec, &newer));
    }

    #[test]
    fn prepare_marker_preserves_other_keys_and_replaces_only_its_own_row() {
        let dir = fixture_dir("marker");
        std::fs::create_dir(&dir).unwrap();
        let build = blake3::hash(b"effective namespace");
        let other = blake3::hash(b"another effective mode");
        let catalog = blake3::hash(b"catalog");
        let another_catalog = blake3::hash(b"another catalog");
        let count = NonZeroUsize::new(3).unwrap();
        let path = dir.join(FILE);
        std::fs::write(&path, "v1 unrelated tool's row\n").unwrap();
        write_marker(&dir, build, catalog, 9, count).unwrap();
        write_marker(&dir, other, catalog, 9, count).unwrap();
        write_marker(&dir, build, another_catalog, 8, count).unwrap();
        write_marker(&dir, build, catalog, 9, NonZeroUsize::new(7).unwrap()).unwrap();
        let body = std::fs::read_to_string(&path).unwrap();
        assert!(body.starts_with("v1 unrelated tool's row\n"));
        assert_eq!(body.lines().count(), 4);
        assert!(body.contains(&format!("lx-prepare-v1 {build} {catalog} 9 7")));
        assert!(body.contains(&format!("lx-prepare-v1 {other} {catalog} 9 3")));
        assert!(body.contains(&format!("lx-prepare-v1 {build} {another_catalog} 8 3")));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
