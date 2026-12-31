use std::fs;
use std::path::Path;

use ryl::config::{ConfigContext, Overrides, discover_config};
use serde_json::json;

use super::failure;
use crate::common::cli::{run, ryl};

fn config(dir: &Path, schemas: &[&str]) -> Result<ConfigContext, String> {
    let entries = schemas
        .iter()
        .map(|path| format!("[[lint.rules.schema.schemas]]\npath = '{path}'\n"))
        .collect::<String>();
    fs::write(dir.join(".ryl.toml"), entries).unwrap();
    discover_config(
        &[],
        &Overrides {
            config_file: Some(dir.join(".ryl.toml")),
            config_data: None,
        },
    )
}

pub(crate) fn findings(schema: &str, yaml: &str) -> Vec<ryl::LintProblem> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("schema.yaml"), schema).unwrap();
    let ctx = config(dir.path(), &["schema.yaml"]).unwrap();
    ryl::lint_str(
        yaml,
        &dir.path().join("in.yaml"),
        &ctx.config,
        &ctx.base_dir,
    )
}

#[test]
fn yaml_and_json_encodings_report_the_same_diagnostic() {
    let dir = tempfile::tempdir().unwrap();
    let yaml = "\
# Deployment settings
description: |
  Shared by every service.
type: object
properties:
  name: &text {type: string}
  owner: *text
  replicas:
    type: integer
required: [name, replicas]
";
    let json = json!({
        "type":"object",
        "properties":{"name":{"type":"string"},"owner":{"type":"string"},"replicas":{"type":"integer"}},
        "required":["name","replicas"]
    });
    fs::write(dir.path().join("schema.json"), json.to_string()).unwrap();
    fs::write(dir.path().join("schema.yaml"), yaml).unwrap();
    fs::write(dir.path().join("schema.YML"), yaml).unwrap();
    let input = "name: example\nreplicas: invalid\n";
    fs::write(dir.path().join("in.yaml"), input).unwrap();
    fs::write(dir.path().join("in.md"), format!("---\n{input}---\n")).unwrap();
    for (file, location) in [("in.yaml", "2:11"), ("in.md", "3:11")] {
        let outputs = ["schema.json", "schema.yaml", "schema.YML"].map(|schema| {
            config(dir.path(), &[schema]).unwrap();
            run(ryl(dir.path())
                .args(["check", "--markdown", "-c"])
                .arg(dir.path().join(".ryl.toml"))
                .arg(dir.path().join(file)))
        });
        assert_eq!(outputs[0].0, 1, "{outputs:?}");
        assert!(outputs[0].2.contains(location), "{outputs:?}");
        assert!(
            outputs.iter().all(|output| output == &outputs[0]),
            "{outputs:?}"
        );
    }
}

#[test]
fn malformed_yaml_schemas_are_config_errors_with_locations() {
    let dir = tempfile::tempdir().unwrap();
    for (schema, expected) in [
        ("type: [\n", "schema.yaml:1:7: syntax error"),
        (
            "\n# empty\n",
            "schema.yaml:1:1: schema must contain exactly one YAML document",
        ),
        (
            "true\n---\nfalse\n",
            "schema.yaml:2:1: schema must contain exactly one YAML document",
        ),
        (
            "%YAML 2.0\n---\ntrue\n",
            "schema.yaml:1:1: syntax error: found incompatible",
        ),
        (
            "properties:\n  1: true\n",
            "schema.yaml:2:3: cannot convert to JSON: non-string or complex mapping key",
        ),
        ("type: *missing\n", "schema.yaml:1:7: syntax error"),
    ] {
        fs::write(dir.path().join("schema.yaml"), schema).unwrap();
        config(dir.path(), &["schema.yaml"]).unwrap_err();
        failure(dir.path(), expected);
    }
    fs::write(dir.path().join("schema.yaml"), b"type: \xff\n").unwrap();
    failure(dir.path(), "schema.yaml: invalid utf-8 data");
}

#[test]
fn references_cross_between_yaml_and_json_and_invalidate_the_cache() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("root.yaml"),
        "$ref: 'middle.json#/$defs/entry'\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("middle.json"),
        json!({"$defs":{"entry":{"$ref":"leaf.yml#/$defs/value"}}}).to_string(),
    )
    .unwrap();
    let leaf = |kind| {
        fs::write(
            dir.path().join("leaf.yml"),
            format!("$defs:\n  value:\n    type: {kind}\n"),
        )
        .unwrap();
    };
    leaf("integer");
    config(dir.path(), &["root.yaml"]).unwrap();
    fs::write(dir.path().join("in.yaml"), "1\n").unwrap();
    let check = || {
        run(ryl(dir.path())
            .env_remove("RYL_NO_CACHE")
            .args(["check", "--cache-dir"])
            .arg(dir.path().join("cache"))
            .arg("-c")
            .arg(dir.path().join(".ryl.toml"))
            .arg(dir.path().join("in.yaml")))
    };
    assert_eq!(check().0, 0);
    assert!(dir.path().join("cache").exists());
    leaf("string");
    let result = check();
    assert_eq!(result.0, 1, "{result:?}");
    assert!(result.2.contains("value is not of type"), "{result:?}");
}

#[test]
fn yaml_references_stay_confined_to_the_config_directory() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("outside.yaml");
    fs::write(&target, "true\n").unwrap();
    fs::write(
        dir.path().join("schema.yaml"),
        format!("$ref: {}\n", url::Url::from_file_path(&target).unwrap()),
    )
    .unwrap();
    config(dir.path(), &["schema.yaml"]).unwrap_err();
    failure(dir.path(), "escapes config");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&target, dir.path().join("link.yaml")).unwrap();
        fs::write(dir.path().join("schema.yaml"), "$ref: link.yaml\n").unwrap();
        failure(dir.path(), "escapes config");
    }
}

#[test]
fn directives_select_fragments_of_yaml_schemas() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("schema.yaml"),
        "$defs:\n  count: {type: integer}\n",
    )
    .unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules.schema]\ndirectives = true\n",
    )
    .unwrap();
    for (value, code) in [("1", 0), ("text", 1)] {
        fs::write(
            dir.path().join("in.yaml"),
            format!(
                "# yaml-language-server: $schema=schema.yaml#/$defs/count\n{value}\n"
            ),
        )
        .unwrap();
        let result = run(ryl(dir.path()).arg("check").arg(dir.path().join("in.yaml")));
        assert_eq!(result.0, code, "{result:?}");
    }
}

#[test]
fn alias_expansion_counts_toward_the_shared_schema_size_limit() {
    let dir = tempfile::tempdir().unwrap();
    let schema = format!(
        "$defs:\n  text: &text {{description: {}}}\n  copy: *text\n",
        "x".repeat(2 * 1024 * 1024)
    );
    for name in ["a.yaml", "b.yaml", "c.yaml", "d.yaml"] {
        fs::write(dir.path().join(name), &schema).unwrap();
    }
    config(dir.path(), &["a.yaml", "b.yaml", "c.yaml"]).unwrap();
    let error = config(dir.path(), &["a.yaml", "b.yaml", "c.yaml", "d.yaml"])
        .map(|_| ())
        .unwrap_err();
    assert!(error.contains("'d.yaml': schema"), "{error}");
    assert!(error.contains("size limit"), "{error}");
}

#[test]
fn an_alias_bomb_schema_is_refused_with_its_location() {
    let dir = tempfile::tempdir().unwrap();
    let levels = (1..8)
        .map(|level| {
            let previous = level - 1;
            format!(
                "l{level}: &l{level} [{}]\n",
                format!("*l{previous},").repeat(10)
            )
        })
        .collect::<String>();
    fs::write(
        dir.path().join("schema.yaml"),
        format!("l0: &l0 [x]\n{levels}"),
    )
    .unwrap();
    let error = config(dir.path(), &["schema.yaml"])
        .map(|_| ())
        .unwrap_err();
    assert!(error.contains("schema.yaml:"), "{error}");
    assert!(error.contains("resource limit exceeded"), "{error}");
}

#[cfg(debug_assertions)]
#[test]
fn documents_reuse_the_configured_schemas() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("schema.yaml"), "type: integer\n").unwrap();
    let table = "[lint.rules.schema]\ndirectives = true\n[[lint.rules.schema.schemas]]\npath = 'schema.yaml'\n";
    fs::write(dir.path().join(".ryl.toml"), table).unwrap();
    let path = dir.path().join("in.yaml");
    let context = ryl::config::discover_config(
        std::slice::from_ref(&path),
        &ryl::config::Overrides::default(),
    )
    .unwrap();
    let before = ryl::rules::schema::yaml_projection_count();
    for _ in 0..2 {
        let kind = ryl::config::SourceKind::Yaml;
        let env = &ryl::config::SystemEnv;
        let prepared = context
            .config
            .document_schemas("text\n", Some(&path), &context.base_dir, kind, env)
            .unwrap();
        let problems = ryl::lint_str("text\n", &path, &prepared, &context.base_dir);
        assert_eq!(problems.len(), 1, "{problems:?}");
    }
    assert_eq!(ryl::rules::schema::yaml_projection_count(), before);
}

#[cfg(debug_assertions)]
#[test]
fn uri_aliases_of_a_yaml_schema_project_it_once() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("child.yaml"), "type: integer\n").unwrap();
    let schema = |aliases: usize| {
        let refs = (0..aliases)
            .map(|alias| format!("  - $ref: child.yaml?v={alias}\n"))
            .collect::<String>();
        fs::write(dir.path().join("schema.yaml"), format!("allOf:\n{refs}")).unwrap();
    };
    schema(3);
    let before = ryl::rules::schema::yaml_projection_count();
    config(dir.path(), &["schema.yaml", "schema.yaml"]).unwrap();
    assert_eq!(ryl::rules::schema::yaml_projection_count(), before + 2);
    schema(1024);
    failure(dir.path(), "resource limit");
    fs::write(dir.path().join("child.yaml"), "1: invalid\n").unwrap();
    fs::write(
        dir.path().join("schema.yaml"),
        "allOf:\n  - {$id: a, $schema: 'child.yaml?v=0'}\n  - {$id: b, $schema: 'child.yaml?v=1'}\n",
    )
    .unwrap();
    let before = ryl::rules::schema::yaml_projection_count();
    config(dir.path(), &["schema.yaml"]).unwrap_err();
    assert_eq!(ryl::rules::schema::yaml_projection_count(), before + 2);
    failure(dir.path(), "child.yaml:1:1: cannot convert to JSON");
}

#[cfg(unix)]
#[test]
fn a_json_named_link_to_a_yaml_schema_is_named_in_the_error() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("real.yaml"), "$comment: linked\n").unwrap();
    std::os::unix::fs::symlink("real.yaml", dir.path().join("link.json")).unwrap();
    config(dir.path(), &["link.json"]).unwrap_err();
    failure(dir.path(), "link.json: expected value at line 1 column 1");
}

#[test]
fn a_syntax_error_leaves_the_schema_unchecked() {
    let problems = findings("required: [z]\n", "a: 1\nb: [c\n");
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].rule, None);
}
