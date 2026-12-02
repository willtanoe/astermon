//! Spike S3: validate shared JSON schemas (`schemas/`) against shared
//! valid/invalid fixtures (`schemas/fixtures/`).

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value;

fn read_json(path: &Path) -> Value {
    let raw =
        fs::read_to_string(path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("invalid JSON in {}: {e}", path.display()))
}

fn collect_targets(schemas_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut targets = vec![
        ("envelope".to_string(), schemas_dir.join("envelope.json")),
        ("result".to_string(), schemas_dir.join("result.json")),
        ("events".to_string(), schemas_dir.join("events.json")),
    ];
    let mut tools = Vec::new();
    for entry in fs::read_dir(schemas_dir.join("tools")).expect("schemas/tools dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().is_some_and(|e| e == "json") {
            let stem = path.file_stem().unwrap().to_str().unwrap();
            tools.push((format!("tools.{stem}"), path));
        }
    }
    tools.sort_by(|a, b| a.0.cmp(&b.0));
    targets.extend(tools);
    targets
}

fn fixture_names(dir: &Path) -> BTreeSet<String> {
    fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .map(|p| p.file_stem().unwrap().to_str().unwrap().to_string())
        .collect()
}

#[test]
fn all_schemas_and_fixtures_agree_in_rust() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas");
    let targets = collect_targets(&root);
    assert_eq!(
        targets.len(),
        20,
        "expected 3 core schemas + 17 v1 tool schemas"
    );

    let expected_names: BTreeSet<String> = targets.iter().map(|(n, _)| n.clone()).collect();
    let valid_names = fixture_names(&root.join("fixtures/valid"));
    let invalid_names = fixture_names(&root.join("fixtures/invalid"));
    assert_eq!(
        valid_names, expected_names,
        "valid fixtures must match schemas 1:1"
    );
    assert_eq!(
        invalid_names, expected_names,
        "invalid fixtures must match schemas 1:1"
    );

    for (name, schema_path) in targets {
        let schema = read_json(&schema_path);
        let validator = jsonschema::validator_for(&schema)
            .unwrap_or_else(|e| panic!("schema {name} failed to compile: {e}"));

        let valid = read_json(&root.join(format!("fixtures/valid/{name}.json")));
        assert!(
            validator.is_valid(&valid),
            "valid fixture {name} failed validation: {:?}",
            validator
                .iter_errors(&valid)
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
        );

        let invalid = read_json(&root.join(format!("fixtures/invalid/{name}.json")));
        assert!(
            !validator.is_valid(&invalid),
            "invalid fixture {name} unexpectedly passed validation"
        );
    }
}
