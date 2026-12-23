//! Check that code copied as reference remains outside the compiled translator.
//! Registry coverage is checked by `sources_completeness.rs`.

use std::path::Path;

#[test]
fn unlinked_source_fragments_are_not_inputs_to_the_translator() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for (parent, module, fragment) in [
        ("emit/lower.rs", "perm", "emit/lower/perm.rs"),
        ("emit/sites.rs", "plan", "emit/sites/plan.rs"),
        ("ir.rs", "tests", "ir/tests.rs"),
    ] {
        let parent_source = std::fs::read_to_string(src.join(parent)).unwrap();
        let declaration = format!("mod {module};");
        let file_name = Path::new(fragment).file_name().unwrap().to_str().unwrap();
        assert!(!parent_source.contains(&declaration), "{fragment} is a module of {parent}");
        assert!(!parent_source.contains(&format!(r#"{file_name}""#)), "{parent} includes {fragment}");
        let contents = std::fs::read_to_string(src.join(fragment)).unwrap();
        for registry in [larp_shader::sources(), larp_shader::scoped_sources(), larp_shader::aux_sources()] {
            assert!(!registry.contains(&contents.as_str()), "{fragment} is registered");
        }
    }
}
