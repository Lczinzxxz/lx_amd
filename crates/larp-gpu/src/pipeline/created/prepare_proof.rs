use super::*;

/// Complete, immutable views of the two saved catalogs for a single Prepare.
/// The Windows handles deny writes and replacement until this proof is consumed.
pub(crate) struct PrepareProof {
    _recipes: File,
    _shaders: File,
    pub(crate) fingerprint: blake3::Hash,
    pub(crate) recipes: usize,
}

pub(in crate::pipeline) fn prepare_proof(limit: Option<usize>) -> Option<PrepareProof> {
    if !unlimited(limit) {
        return None;
    }
    let checked = super::super::blobs::dir().map(|dir| check_catalog(dir));
    match checked {
        Some(Ok(proof)) => Some(proof),
        Some(Err(error)) => {
            tracing::info!(%error, "Prepare: no shader marker for an incomplete catalog");
            None
        }
        None => None,
    }
}

fn unlimited(limit: Option<usize>) -> bool {
    limit.is_none()
}

fn stable_reader(path: &Path) -> io::Result<File> {
    // FILE_SHARE_READ: other readers may finish while the Prepare is proving this snapshot.
    OpenOptions::new().read(true).share_mode(1).open(path)
}

fn scan_recipes(file: &mut File, mut visit: impl FnMut(Listed)) -> io::Result<(usize, blake3::Hash)> {
    let extent = file.metadata()?.len();
    let mut hash = blake3::Hasher::new();
    let mut count = 0;
    let whole = visit_bounded_input(file, TAG, extent, usize::MAX, |body| {
        let Some(recipe) = listed(body) else { return false };
        let state_tag = 1 + 9 * recipe.shaders.len();
        if body[state_tag] > 1 || (body[state_tag] == 0 && body.len() != state_tag + 1) {
            return false;
        }
        hash.update(&(body.len() as u64).to_le_bytes());
        hash.update(body);
        count += 1;
        visit(recipe);
        true
    })?;
    if whole != extent || count == 0 {
        return Err(io::Error::other("pipeline catalog is empty or incomplete"));
    }
    Ok((count, hash.finalize()))
}

fn check_catalog(dir: &Path) -> io::Result<PrepareProof> {
    let mut recipes = stable_reader(&dir.join(FILE))?;
    let mut shaders = stable_reader(&dir.join(SHADERS_FILE))?;
    let shaders_extent = shaders.metadata()?.len();
    let mut seen_shaders = HashMap::new();
    let mut shader_hash = blake3::Hasher::new();
    let mut ambiguous = false;
    let shaders_whole = visit_shader_records(&mut shaders, |_, len, full| {
        let short = full.to_hex()[..16].to_owned();
        ambiguous |= len == 0 || seen_shaders.insert(short, full).is_some_and(|old| old != full);
        shader_hash.update(full.as_bytes());
    })?;
    if shaders_whole != shaders_extent || ambiguous || seen_shaders.is_empty() {
        return Err(io::Error::other("shader catalog is empty, incomplete or ambiguous"));
    }

    let mut keys = HashSet::new();
    let mut unresolved = false;
    let (count, recipe_hash) = scan_recipes(&mut recipes, |recipe| {
        unresolved |= recipe.shaders.is_empty()
            || recipe.shaders.iter().any(|(_, hash)| !seen_shaders.contains_key(hash))
            || !keys.insert(recipe.key());
    })?;
    if unresolved {
        return Err(io::Error::other("pipeline catalog has a duplicate recipe key, an empty recipe or a missing shader"));
    }

    let mut hash = blake3::Hasher::new();
    hash.update(b"LX Prepare catalog v1\0");
    hash.update(shader_hash.finalize().as_bytes());
    hash.update(recipe_hash.as_bytes());
    Ok(PrepareProof { _recipes: recipes, _shaders: shaders, fingerprint: hash.finalize(), recipes: count })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepare_never_proves_an_explicit_selection() {
        assert!(unlimited(None));
        for bound in [0, 1, 128, usize::MAX] {
            assert!(!unlimited(Some(bound)));
            assert!(prepare_proof(Some(bound)).is_none());
        }
    }

    #[test]
    fn prepare_requires_complete_immutable_catalogs_with_every_reference_present() {
        let dir = std::env::temp_dir().join(format!("lx-prepare-catalog-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let shader = b"synthetic program";
        let hex = blake3::hash(shader).to_hex();
        let short = u64::from_str_radix(&hex[..16], 16).unwrap();
        let mut body = vec![1, 5]; // One compute shader.
        body.extend(short.to_le_bytes());
        body.push(0); // No graphics state.
        let recipe_path = dir.join(FILE);
        let shader_path = dir.join(SHADERS_FILE);
        let record = |tag, bytes: &[u8]| {
            let mut out = Vec::new();
            write_records(&mut out, 0, tag, [bytes].into_iter()).unwrap();
            out
        };
        let list = record(TAG, &body);
        let containers = record(SHADERS_TAG, shader);
        assert!(check_catalog(&dir).is_err());
        std::fs::write(&recipe_path, &list).unwrap();
        std::fs::write(&shader_path, &containers).unwrap();
        let proof = check_catalog(&dir).expect("whole catalogs");
        assert_eq!(proof.recipes, 1);
        assert!(OpenOptions::new().append(true).open(&recipe_path).is_err());
        assert!(OpenOptions::new().write(true).open(&shader_path).is_err());
        let expected = proof.fingerprint;
        let mut same_recipe_twice = list.clone();
        same_recipe_twice.extend_from_slice(&list[TAG.len()..]);
        drop(proof);
        std::fs::write(&recipe_path, &same_recipe_twice).unwrap();
        let mut visits = 0;
        let (total, _) = scan_recipes(&mut stable_reader(&recipe_path).unwrap(), |_| visits += 1).unwrap();
        assert_eq!((visits, total), (2, 2));
        assert!(check_catalog(&dir).is_err(), "a duplicate key makes visit counts ambiguous");

        for end in [0, TAG.len(), list.len() - 1] {
            std::fs::write(&recipe_path, &list[..end]).unwrap();
            assert!(check_catalog(&dir).is_err());
        }
        let mut invalid = body.clone();
        invalid.push(0);
        std::fs::write(&recipe_path, record(TAG, &invalid)).unwrap();
        assert!(check_catalog(&dir).is_err());

        let mut torn = list.clone();
        torn.push(7);
        std::fs::write(&recipe_path, &torn).unwrap();
        assert!(check_catalog(&dir).is_err());
        std::fs::write(&recipe_path, &list).unwrap();

        std::fs::write(&shader_path, &containers[..containers.len() - 1]).unwrap();
        assert!(check_catalog(&dir).is_err());
        std::fs::write(&shader_path, record(SHADERS_TAG, b"another program")).unwrap();
        assert!(check_catalog(&dir).is_err());
        std::fs::write(&shader_path, &containers).unwrap();
        assert_eq!(check_catalog(&dir).unwrap().fingerprint, expected);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
