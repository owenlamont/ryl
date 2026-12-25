use std::fs;
use std::path::Path;

use ryl::config::{Overrides, discover_config};
use ryl::lint::lint_str;
use serde_json::{Value, json};

use crate::common::cli::{run, run_with_stdin, ryl};

mod directives;
pub(crate) mod yaml_schemas;

#[test]
fn schema_identifiers_scope_local_and_cross_file_references_once() {
    for schema in [
        json!({"$id":"nested/base.json","$defs":{"name":{"type":"string"}},"properties":{"name":{"$ref":"#/$defs/name"}}}),
        json!({"$id":"nested/base.json","properties":{"name":{"$ref":"name.json"}}}),
        json!({"$id":"https://example.com/nested/base.json","$defs":{"name":{"type":"string"}},"properties":{"name":{"$ref":"#/$defs/name"}}}),
        json!({"properties":{"name":{"$id":"nested/child.json","$defs":{"value":{"type":"string"}},"$ref":"#/$defs/value"}}}),
        json!({"$schema":"http://json-schema.org/draft-07/schema#","$id":"nested/base.json","definitions":{"name":{"type":"string"}},"properties":{"name":{"$ref":"#/definitions/name"}}}),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("nested")).unwrap();
        fs::write(dir.path().join("nested/name.json"), r#"{"type":"string"}"#).unwrap();
        let _ = config(dir.path(), &schema);
        for (yaml, code) in [("name: text\n", 0), ("name: 1\n", 1)] {
            fs::write(dir.path().join("in.yaml"), yaml).unwrap();
            let (status, stdout, stderr) = run(ryl(dir.path())
                .arg("check")
                .arg("-c")
                .arg(dir.path().join(".ryl.toml"))
                .arg(dir.path().join("in.yaml")));
            assert_eq!(status, code, "{schema}: {stdout}{stderr}");
            if code == 1 {
                let output = format!("{stdout}{stderr}");
                assert!(output.contains("schema"), "{output}");
                assert!(output.contains("value is not of type"), "{output}");
            }
        }
    }
}

#[test]
fn schema_legacy_builtin_metaschema_refs_validate_offline() {
    for draft in ["04", "06", "07"] {
        let dir = tempfile::tempdir().unwrap();
        let meta = format!("http://json-schema.org/draft-{draft}/schema#");
        config(dir.path(), &json!({"$schema":meta,"$ref":meta}));
        for (yaml, code) in [("{}\n", 0), ("title: []\n", 1)] {
            let input = dir.path().join("in.yaml");
            fs::write(&input, yaml).unwrap();
            let mut cmd = ryl(dir.path());
            cmd.args(["check", "--offline", "--no-cache", "-c"])
                .arg(dir.path().join(".ryl.toml"))
                .arg(&input);
            let (actual, stdout, stderr) = run(&mut cmd);
            assert_eq!(actual, code, "draft {draft}, {yaml}: {stdout}{stderr}");
            if code == 1 {
                assert!(stderr.contains("1:8"), "{stderr}");
                assert!(stderr.contains("value is not of type"), "{stderr}");
            }
        }
    }
}

#[test]
fn schema_modern_builtin_metaschema_refs_keep_complexity_screening() {
    for draft in ["2019-09", "2020-12"] {
        let dir = tempfile::tempdir().unwrap();
        let meta = format!("https://json-schema.org/draft/{draft}/schema");
        fs::write(
            dir.path().join("schema.json"),
            json!({"$schema":meta,"$ref":meta}).to_string(),
        )
        .unwrap();
        fs::write(
            dir.path().join(".ryl.toml"),
            "[[lint.rules.schema.schemas]]\npath = 'schema.json'\n",
        )
        .unwrap();
        fs::write(dir.path().join("in.yaml"), "{}\n").unwrap();
        let mut cmd = ryl(dir.path());
        cmd.args(["check", "--offline", "--no-cache", "-c"])
            .arg(dir.path().join(".ryl.toml"))
            .arg(dir.path().join("in.yaml"));
        let (code, stdout, stderr) = run(&mut cmd);
        assert_eq!(code, 2, "{draft}: {stdout}{stderr}");
        assert!(
            stderr.contains("overlapping recursive branches"),
            "{draft}: {stderr}"
        );
    }
}

#[test]
fn schema_contains_failure_has_grammatical_masked_message() {
    for (schema, yaml, message) in [
        (
            json!({"contains":{"const":1}}),
            "[2]\n",
            "array items do not satisfy the `contains` constraints",
        ),
        (
            json!({"contains":{"const":1},"minContains":2}),
            "[1]\n",
            "array items do not satisfy the `contains` constraints",
        ),
        (
            json!({"contains":{"const":1},"maxContains":1}),
            "[1, 1]\n",
            "array items do not satisfy the `contains` constraints",
        ),
        (json!({"minItems":1}), "[]\n", "value has fewer than 1 item"),
        (
            json!({"minItems":2}),
            "[]\n",
            "value has fewer than 2 items",
        ),
        (
            json!({"minProperties":1}),
            "{}\n",
            "value has fewer than 1 property",
        ),
        (
            json!({"minProperties":2}),
            "{}\n",
            "value has fewer than 2 properties",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        config(dir.path(), &schema);
        fs::write(dir.path().join("in.yaml"), yaml).unwrap();
        let mut cmd = ryl(dir.path());
        cmd.args(["check", "--offline", "--no-cache", "-c"])
            .arg(dir.path().join(".ryl.toml"))
            .arg(dir.path().join("in.yaml"));
        let (code, stdout, stderr) = run(&mut cmd);
        assert_eq!(code, 1, "{schema}: {stdout}{stderr}");
        assert!(
            format!("{stdout}{stderr}").contains("1:1"),
            "{stdout}{stderr}"
        );
        assert!(
            format!("{stdout}{stderr}").contains(message),
            "{stdout}{stderr}"
        );
        let hits = findings(&schema, yaml);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].message, message);
        assert_eq!((hits[0].line, hits[0].column), (1, 1));
    }
}

pub(crate) fn config(dir: &Path, schema: &Value) -> ryl::config::ConfigContext {
    fs::write(dir.join("schema.json"), schema.to_string()).unwrap();
    fs::write(
        dir.join(".ryl.toml"),
        "[lint.rules.schema]\n[[lint.rules.schema.schemas]]\npath = 'schema.json'\n",
    )
    .unwrap();
    discover_config(
        &[],
        &Overrides {
            config_file: Some(dir.join(".ryl.toml")),
            config_data: None,
        },
    )
    .unwrap()
}

pub(crate) fn findings(schema: &Value, yaml: &str) -> Vec<ryl::lint::LintProblem> {
    let dir = tempfile::tempdir().unwrap();
    let ctx = config(dir.path(), schema);
    lint_str(
        yaml,
        &dir.path().join("in.yaml"),
        &ctx.config,
        &ctx.base_dir,
    )
}

#[test]
fn alias_diagnostics_blame_the_use_site() {
    let hits = findings(
        &json!({"properties":{"copy":{"type":"string"}}}),
        "base: &base {x: 1}\ncopy: *base\n",
    );
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!((hits[0].line, hits[0].column), (2, 7));
    assert_eq!(hits[0].rule, Some("schema"));
    assert_eq!(hits[0].message, "value is not of type \"string\"");
}

#[test]
fn truncated_mapping_refuses_a_missing_key_without_panicking() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = config(dir.path(), &json!(true));
    let hits =
        ryl::rules::schema::check("a: 1\nb", &ctx.config, &dir.path().join("in.yaml"));
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].message, "cannot validate: incomplete YAML document");
}

#[test]
fn presentation_comments_do_not_become_schema_nodes() {
    let hits = findings(
        &json!({"const":{"items":[1,2]}}),
        "# header\nitems:\n  # first\n  - 1\n  # second\n  - 2\n# end\n",
    );
    assert!(hits.is_empty(), "{hits:?}");
}

#[test]
fn escaped_pointers_and_additional_properties_blame_keys() {
    let hits = findings(
        &json!({"properties":{"a/b~c":{"type":"integer"}},"additionalProperties":false}),
        "a/b~c: nope\nextra: 1\n",
    );
    assert_eq!(hits.len(), 2);
    assert_eq!((hits[0].line, hits[0].column), (1, 8));
    assert_eq!(hits[0].message, "value is not of type \"integer\"");
    assert_eq!((hits[1].line, hits[1].column), (2, 1));
    assert_eq!(
        hits[1].message,
        "Additional properties are not allowed ('extra' was unexpected)"
    );
    assert!(hits.iter().all(|hit| hit.rule == Some("schema")));
}

#[test]
fn yaml_projection_refuses_ambiguous_or_unrepresentable_nodes() {
    for (input, reason) in [
        ("a: 1\n'a': 2\n", "duplicate mapping key"),
        ("1: value\n", "non-string or complex mapping key"),
        ("? [a, b]\n: value\n", "non-string or complex mapping key"),
        ("18446744073709551616\n", "integer outside i64/u64 range"),
        ("-.inf\n", "non-finite float"),
        ("!Foo value\n", "tag !Foo"),
        ("!!int nope\n", "invalid scalar tag"),
        ("!Foo [a]\n", "tag !Foo"),
        ("a: *missing\n", "unresolved alias"),
        (
            "%YAML 1.1\n---\n2001-01-01\n",
            "unsupported YAML 1.1 scalar",
        ),
    ] {
        let hits = findings(&json!(true), input);
        assert!(
            hits.iter()
                .any(|hit| hit.message == format!("cannot validate: {reason}")),
            "{input:?}: {hits:?}"
        );
    }
}

#[test]
fn a_document_after_an_undeclared_alias_is_validated() {
    let hits = findings(
        &json!({"properties":{"b":{"type":"string"}}}),
        "a: *missing\n---\nb: 1\n",
    );
    let found: Vec<_> = hits
        .iter()
        .map(|hit| (hit.line, hit.column, hit.message.as_str()))
        .collect();
    assert_eq!(
        found,
        [
            (1, 4, "cannot validate: unresolved alias"),
            (3, 4, "value is not of type \"string\"")
        ]
    );
}

#[test]
fn wide_integers_floats_core_tags_and_explicit_yaml11_resolve() {
    for (input, value) in [
        ("9223372036854775808", json!(9223372036854775808_u64)),
        ("18446744073709551615", json!(u64::MAX)),
        ("-9223372036854775808", json!(i64::MIN)),
        ("0xB", json!(11)),
        ("0o13", json!(11)),
        ("011", json!(11)),
        (".5", json!(0.5)),
        ("true", json!(true)),
        ("null", Value::Null),
        ("!!str 1", json!("1")),
        ("!!int '2'", json!(2)),
        ("! 2", json!("2")),
        ("'2'", json!("2")),
        ("%YAML 1.1\n---\nyes", json!(true)),
        ("%YAML 1.1\n---\n011", json!(9)),
        ("%YAML 1.1\n---\n1.5", json!(1.5)),
        ("%YAML 1.1\n---\nhello", json!("hello")),
        ("%YAML 1.1\n---\nnull", Value::Null),
    ] {
        assert!(
            findings(&json!({"const":value}), &format!("{input}\n")).is_empty(),
            "{input}"
        );
    }
}

#[test]
fn explicit_yaml11_tags_require_matching_lexical_values() {
    for scalar in [
        "!!int true",
        "!!bool 1",
        "!!float true",
        "!!int 1.5",
        "!!bool nope",
        "!!int nope",
        "!!float nope",
        "!!int 2001-01-01",
    ] {
        let hits = findings(&json!(true), &format!("%YAML 1.1\n---\n{scalar}\n"));
        assert_eq!(hits.len(), 1, "{scalar}: {hits:?}");
        assert_eq!(
            hits[0].message, "cannot validate: invalid scalar tag",
            "{scalar}"
        );
    }
    for (scalar, value) in [
        ("!!bool yes", json!(true)),
        ("!!int 011", json!(9)),
        ("!!float 011", json!(11.0)),
        ("!!float 1.5", json!(1.5)),
    ] {
        assert!(
            findings(
                &json!({"const":value}),
                &format!("%YAML 1.1\n---\n{scalar}\n")
            )
            .is_empty(),
            "{scalar}"
        );
    }
}

#[test]
fn yaml11_merge_keys_expand_only_in_mapping_key_context() {
    let schema = json!({"const":{"job":{"image":"rust"}}});
    for version in ["", "%YAML 1.1\n---\n"] {
        assert!(
            findings(&schema, &format!("{version}job: {{<<: {{image: rust}}}}\n"))
                .is_empty()
        );
    }
    assert_eq!(
        findings(&json!(true), "%YAML 1.1\n---\n<<\n")[0].message,
        "cannot validate: unsupported YAML 1.1 scalar"
    );
}

#[test]
fn alternative_errors_follow_best_match_depth_count_and_ties() {
    for keyword in ["oneOf", "anyOf"] {
        let schema = json!({keyword:[
            {"type":"object", "required":["runner", "steps"]},
            {"type":"object", "required":["uses"]}
        ]});
        assert_eq!(
            findings(&schema, "{}\n")[0].message,
            "\"uses\" is a required property"
        );
        let schema = json!({keyword:[
            {"properties":{"a":{"type":"string"}}},
            {"type":"array"}
        ]});
        let hits = findings(&schema, "a: 1\n");
        assert_eq!(hits[0].message, "value is not of type \"string\"");
        assert_eq!((hits[0].line, hits[0].column), (1, 4));
        let schema = json!({keyword:[{"required":["a"]},{"required":["b"]}]});
        let hits = findings(&schema, "{secret: do-not-print}\n");
        assert_eq!(
            hits[0].message,
            format!(
                "value is not valid under any of the schemas listed in the '{keyword}' keyword"
            )
        );
    }
    let hits = findings(
        &json!({"oneOf":[
            {"anyOf":[{"type":"array"},{"properties":{"a":{"required":["nested"]}}}]},
            {"type":"string"}
        ]}),
        "a: {}\n",
    );
    assert_eq!(hits[0].message, "\"nested\" is a required property");
    assert_eq!((hits[0].line, hits[0].column), (1, 4));
    let hits = findings(
        &json!({"anyOf":[
            {"allOf":[{"properties":{"a":{"type":"string"}}},{"required":["parent"]}]},
            {"required":["x","y","z"]}
        ]}),
        "a: 1\n",
    );
    assert_eq!(hits[0].message, "\"parent\" is a required property");
}

#[test]
fn alternative_relevance_checks_types_and_breaks_error_ties_by_instance_path() {
    for (kind, yaml) in [
        ("null", "null"),
        ("boolean", "true"),
        ("object", "{}"),
        ("array", "[]"),
        ("number", "1.5"),
        ("string", "secret"),
        ("integer", "1"),
        ("integer", "18446744073709551615"),
        ("integer", "1.0"),
    ] {
        let hits = findings(
            &json!({"anyOf":[{"type":kind,"const":"expected"},false]}),
            yaml,
        );
        assert_eq!(
            hits[0].message, "\"expected\" was expected",
            "{kind}: {hits:?}"
        );
    }
    for (schema, yaml) in [
        (
            json!({"type":["integer","boolean"],"const":"expected"}),
            "true",
        ),
        (json!({"type":"integer","const":"expected"}), "1.5"),
        (json!({"type":"integer","const":"expected"}), "text"),
        (
            json!({"$schema":"http://json-schema.org/draft-04/schema#","type":"integer","enum":[42]}),
            "1.0",
        ),
    ] {
        let draft = schema
            .get("$schema")
            .cloned()
            .unwrap_or(json!("https://json-schema.org/draft/2020-12/schema"));
        assert_eq!(
            findings(&json!({"$schema":draft,"anyOf":[schema,{"not":{}}]}), yaml).len(),
            1
        );
    }
    let hits = findings(
        &json!({"anyOf":[
            {"allOf":[{"properties":{"z":{"type":"string"}}},{"properties":{"a":{"type":"string"}}}]},
            {"type":"array"}
        ]}),
        "z: 1\na: 2\n",
    );
    assert_eq!((hits[0].line, hits[0].column), (2, 4));
    let hits = findings(
        &json!({"anyOf":[{"items":{"type":"string"}},{"type":"object"}]}),
        "[ok, ok, 2, ok, ok, ok, ok, ok, ok, ok, 10]\n",
    );
    assert_eq!((hits[0].line, hits[0].column), (1, 10));
    let hits = findings(
        &json!({"anyOf":[{"required":["first","second"]},{"required":["a","b","c"]}]}),
        "{}\n",
    );
    assert_eq!(hits[0].message, "\"first\" is a required property");
}

#[test]
fn merge_expansion_obeys_explicit_and_sequence_precedence() {
    let schema = json!({"properties":{"job":{"type":"object","properties":{"script":{"const":"test"},"image":{"const":"rust"}},"required":["script","image"],"additionalProperties":false}}});
    for yaml in [
        "base: &base {script: test}\njob: {<<: *base, image: rust}\n",
        "job: {script: test, <<: {script: ignored, image: rust}}\n",
        "job: {<<: [{script: test}, {script: ignored, image: rust}]}\n",
        "job: {<<: {script: ignored, image: rust}, script: test}\n",
        "job: {!!merge '<<': {script: test, image: rust}}\n",
    ] {
        assert!(findings(&schema, yaml).is_empty(), "{yaml}");
    }
    for yaml in [
        "job: {<<: bad}\n",
        "job: {<<: [bad]}\n",
        "job: {<<: {}, <<: {}}\n",
    ] {
        assert!(
            findings(&schema, yaml)[0]
                .message
                .contains("cannot validate")
        );
    }
    assert!(findings(&json!({"required":["<<"]}), "'<<': value\n").is_empty());
}

#[test]
fn documents_are_validated_independently_including_empty_documents() {
    assert_eq!(
        findings(&json!({"type":"integer"}), "---\n1\n---\nnope\n---\n").len(),
        2
    );
    assert!(findings(&json!(true), "").is_empty());
}

#[test]
fn projection_refusals_name_the_exceeded_budget_and_limit() {
    let mut aliases = String::from("a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n");
    for i in 1..8 {
        aliases.push_str(&format!(
            "a{i}: &a{i} [{}]\n",
            vec![format!("*a{}", i - 1); 10].join(", ")
        ));
    }
    assert!(
        findings(&json!(true), &aliases)[0]
            .message
            .contains("storage bytes (limit 16777216)")
    );
    let large = format!("{}\n", "x".repeat(16 * 1024 * 1024 + 1));
    assert!(
        findings(&json!(true), &large)[0]
            .message
            .contains("storage bytes (limit 16777216)")
    );
    let deep = format!("{}0{}\n", "[".repeat(130), "]".repeat(130));
    assert!(
        findings(&json!(true), &deep)[0]
            .message
            .contains("depth limit (limit 128)")
    );
}

#[test]
fn diagnostics_are_capped_per_file_with_a_truncation_note() {
    let yaml = format!(
        "{}\n---\n{}\n",
        "- nope\n".repeat(100),
        "- nope\n".repeat(2)
    );
    let hits = findings(&json!({"items":{"type":"integer"}}), &yaml);
    assert_eq!(hits.len(), 101);
    assert!(hits.iter().any(|hit| hit.message.contains("truncated")));
}

#[test]
fn first_matching_association_wins_with_negated_globs() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(false));
    fs::write(dir.path().join("other.json"), "true").unwrap();
    let cfg = "[[lint.rules.schema.schemas]]\npath = 'schema.json'\nfiles = ['*.yaml', '!skip.yaml']\n[[lint.rules.schema.schemas]]\npath = 'other.json'\n";
    fs::write(dir.path().join(".ryl.toml"), cfg).unwrap();
    for (name, expected) in [("in.yaml", 1), ("skip.yaml", 0)] {
        fs::write(dir.path().join(name), "a: 1\n").unwrap();
        let result = run(ryl(dir.path())
            .args(["check", "--no-cache", "-c"])
            .arg(dir.path().join(".ryl.toml"))
            .arg(dir.path().join(name)));
        assert_eq!(result.0, expected, "{result:?}");
        assert!(result.1.is_empty(), "{result:?}");
        assert_eq!(
            result
                .2
                .matches("False schema does not allow value")
                .count(),
            usize::from(expected == 1),
            "{result:?}"
        );
        if expected == 0 {
            assert!(result.2.is_empty(), "{result:?}");
        }
    }
}

#[test]
fn stdin_filename_markdown_and_directives_use_normal_rule_routing() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!({"required":["needed"]}));
    let cfg = dir.path().join(".ryl.toml");
    for (yaml, expected) in [
        ("a: 1\n", 1),
        ("# ryl disable rule:schema\na: 1\n", 0),
        ("a: 1 # ryl disable-line rule:schema\n", 0),
    ] {
        let result = run_with_stdin(
            ryl(dir.path()).args(["check", "-c"]).arg(&cfg).args([
                "--stdin-filename",
                "in.yaml",
                "-",
            ]),
            yaml.as_bytes(),
        );
        assert_eq!(result.0, expected, "{result:?}");
    }
    fs::write(dir.path().join("in.md"), "---\na: 1\n---\nbody\n").unwrap();
    let result = run(ryl(dir.path())
        .args(["check", "--markdown", "-c"])
        .arg(&cfg)
        .arg(dir.path().join("in.md")));
    assert_eq!(result.0, 1, "{result:?}");
    assert!(
        format!("{}{}", result.1, result.2).contains("2:1"),
        "{result:?}"
    );
    fs::write(
        &cfg,
        "[[lint.rules.schema.schemas]]\npath = 'schema.json'\nfiles = ['*.yaml']\n",
    )
    .unwrap();
    assert_eq!(
        run_with_stdin(
            ryl(dir.path()).args(["check", "-c"]).arg(&cfg).arg("-"),
            b"a: 1\n"
        )
        .0,
        0
    );
}

#[test]
fn all_without_associations_and_schema_free_debug_remain_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let env =
        crate::common::fake_env::FakeEnv::new().with_cwd(dir.path().join("missing"));
    let cfg = ryl::config::discover_config_with(
        &[],
        &Overrides {
            config_file: None,
            config_data: Some("[lint.rules]\nALL = 'enable'\n".to_owned()),
        },
        &env,
    )
    .unwrap()
    .config;
    assert!(format!("{cfg:?}").ends_with("resolved: Resolved }"));
    assert!(ryl::rules::schema::check("a: 1\n", &cfg, Path::new("a.yaml")).is_empty());
}

fn failure(dir: &Path, expected: &str) {
    fs::write(dir.join("in.yaml"), "a: 1\n").unwrap();
    let result = run(ryl(dir)
        .env_remove("RYL_SCHEMA_ALLOWED_ORIGINS")
        .env("XDG_CONFIG_HOME", dir.join("user-config"))
        .args(["check", "-c"])
        .arg(dir.join(".ryl.toml"))
        .arg(dir.join("in.yaml")));
    assert_eq!(result.0, 2, "{result:?}");
    assert!(result.2.contains(expected), "{result:?}");
}

#[test]
fn schema_config_errors_fail_before_linting() {
    let network_error = if cfg!(feature = "schema-network") {
        "origin not granted"
    } else {
        "network support"
    };
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("outside.json"), "true").unwrap();
    for (schema, expected) in [
        ("{", "schema.json"),
        (r#"{"type":"invalid"}"#, "schema.json"),
        (
            r#"{"$ref":"https://example.invalid/schema"}"#,
            network_error,
        ),
        (
            r#"{"$defs":{"unused":{"$ref":"https://example.invalid/schema"}}}"#,
            network_error,
        ),
        (r#"{"$ref":"../outside.json"}"#, "escapes config"),
        (
            r#"{"$ref":"file://user@localhost/schema.json"}"#,
            "invalid international domain name",
        ),
    ] {
        config(dir.path(), &json!(true));
        let outside_uri =
            url::Url::from_file_path(outside.path().join("outside.json")).unwrap();
        fs::write(
            dir.path().join("schema.json"),
            schema.replace("../outside.json", outside_uri.as_str()),
        )
        .unwrap();
        failure(dir.path(), expected);
    }
    fs::remove_file(dir.path().join("schema.json")).unwrap();
    failure(dir.path(), "schema.json");
    fs::write(
        dir.path().join("schema.json"),
        format!("{}true", " ".repeat(16 * 1024 * 1024)),
    )
    .unwrap();
    failure(dir.path(), "size limit");
}

#[test]
fn configured_root_is_confined_like_references() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("outside.json"), "true").unwrap();
    for path in [
        outside
            .path()
            .join("outside.json")
            .to_string_lossy()
            .into_owned(),
        format!(
            "../{}/outside.json",
            outside.path().file_name().unwrap().to_str().unwrap()
        ),
    ] {
        fs::write(
            dir.path().join(".ryl.toml"),
            format!("[[lint.rules.schema.schemas]]\npath = '{path}'\n"),
        )
        .unwrap();
        failure(dir.path(), "schema");
    }
}

#[cfg(unix)]
#[test]
fn root_and_ref_symlinks_cannot_escape_the_config_directory() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("outside.json"), "true").unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("outside.json"),
        dir.path().join("escape.json"),
    )
    .unwrap();
    config(dir.path(), &json!(true));
    fs::write(dir.path().join("schema.json"), r#"{"$ref":"escape.json"}"#).unwrap();
    failure(dir.path(), "escapes config");
    fs::write(
        dir.path().join(".ryl.toml"),
        "[[lint.rules.schema.schemas]]\npath = 'escape.json'\n",
    )
    .unwrap();
    failure(dir.path(), "escapes config");
}

#[test]
fn referenced_schema_edits_invalidate_cache_after_an_unmatched_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("child.json"), "true").unwrap();
    config(dir.path(), &json!({"$ref":"child.json"}));
    fs::write(dir.path().join(".ryl.toml"), "[[lint.rules.schema.schemas]]\npath = 'schema.json'\nfiles = ['matched.yaml']\n").unwrap();
    fs::write(dir.path().join("child.json"), "true").unwrap();
    for name in ["unmatched.yaml", "matched.yaml"] {
        fs::write(dir.path().join(name), "a: 1\n").unwrap();
    }
    let check = || {
        run(ryl(dir.path())
            .env_remove("RYL_NO_CACHE")
            .args(["check", "--cache-dir"])
            .arg(dir.path().join("cache"))
            .arg("-c")
            .arg(dir.path().join(".ryl.toml"))
            .arg(dir.path().join("unmatched.yaml"))
            .arg(dir.path().join("matched.yaml")))
    };
    assert_eq!(check().0, 0);
    assert!(
        fs::read_dir(dir.path().join("cache").join(env!("CARGO_PKG_VERSION")))
            .unwrap()
            .next()
            .is_some()
    );
    assert_eq!(check().0, 0);
    fs::write(dir.path().join("child.json"), "false").unwrap();
    assert_eq!(check().0, 1);
}

#[test]
fn minimal_schemas_exercise_recursive_draft2020_and_sibling_references() {
    let dir = tempfile::tempdir().unwrap();
    for name in [
        "github-workflow",
        "compose-spec",
        "pre-commit-config",
        "pre-commit-hooks",
    ] {
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("tests/fixtures/schema/{name}.json")),
            dir.path().join(format!("{name}.json")),
        )
        .unwrap();
    }
    for (schema, yaml, invalid, expected) in [
        (
            "github-workflow",
            "on: push\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo ok\n",
            "jobs:\n  test:\n    steps:\n      - run: echo ok\n",
            "\"runs-on\" is a required property",
        ),
        (
            "compose-spec",
            "services:\n  web:\n    image: nginx\n",
            "services: {web: {extra: true}}\n",
            "Unevaluated properties",
        ),
        (
            "pre-commit-config",
            "repos:\n  - repo: local\n    hooks:\n      - id: test\n        name: test\n        entry: echo\n        language: system\n",
            "repos: [{hooks: [{}]}]\n",
            "\"id\" is a required property",
        ),
    ] {
        fs::write(
            dir.path().join(".ryl.toml"),
            format!("[[lint.rules.schema.schemas]]\npath = '{schema}.json'\n"),
        )
        .unwrap();
        let ctx = discover_config(
            &[],
            &Overrides {
                config_file: Some(dir.path().join(".ryl.toml")),
                config_data: None,
            },
        )
        .unwrap();
        let hits = lint_str(
            yaml,
            &dir.path().join("in.yaml"),
            &ctx.config,
            &ctx.base_dir,
        );
        assert!(hits.is_empty(), "{schema}: {hits:?}");
        let hits = lint_str(
            invalid,
            &dir.path().join("in.yaml"),
            &ctx.config,
            &ctx.base_dir,
        );
        assert_eq!(hits.len(), 1, "{schema}: {hits:?}");
        assert!(hits[0].message.contains(expected), "{schema}: {hits:?}");
        if schema == "github-workflow" {
            assert_eq!((hits[0].line, hits[0].column), (3, 5));
            let hits = lint_str(
                "jobs: {test: {runs-on: linux, steps: [{steps: [{run: 1}]}]}}\n",
                &dir.path().join("in.yaml"),
                &ctx.config,
                &ctx.base_dir,
            );
            assert_eq!(hits.len(), 1);
            assert!(hits[0].message.contains("is not of type"), "{hits:?}");
        }
    }
}

#[test]
fn format_does_not_load_missing_lint_schemas() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[[lint.rules.schema.schemas]]\npath = 'missing.json'\n",
    )
    .unwrap();
    fs::write(dir.path().join("in.yaml"), "a: 1\n").unwrap();
    for explicit in [false, true] {
        let mut command = ryl(dir.path());
        command.arg("format");
        if explicit {
            command.arg("-c").arg(dir.path().join(".ryl.toml"));
        }
        let result = run(command.arg(dir.path().join("in.yaml")));
        assert_eq!(result.0, 0, "{result:?}");
    }
    let result = run_with_stdin(
        ryl(dir.path())
            .args(["format", "-c"])
            .arg(dir.path().join(".ryl.toml"))
            .arg("-"),
        b"a: 1\n",
    );
    assert_eq!(result.0, 0, "{result:?}");
}

#[cfg(feature = "lsp")]
#[test]
fn schema_editor_diagnostics_count_utf16_after_astral_characters() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = config(dir.path(), &json!({"properties":{"😀":{"type":"integer"}}}));
    let hits = ryl::lsp::analysis::diagnostics(
        "{😀: nope}\n",
        &dir.path().join("in.yaml"),
        &ctx.config,
        &ctx.base_dir,
        ryl::config::SourceKind::Yaml,
        ryl::lsp::encoding::PositionEncoding::Utf16,
    );
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].range.start.character, 5);
}

#[test]
fn bounded_regex_failure_is_a_cannot_validate_diagnostic() {
    let input = format!("'{}!'\n", "a".repeat(80));
    let hits = findings(&json!({"pattern":r"^(a|aa)+\1$"}), &input);
    assert!(
        hits.iter()
            .any(|hit| hit.message.starts_with("cannot validate:")),
        "{hits:?}"
    );
}

#[test]
fn cyclic_aliases_and_expanded_depth_are_refused() {
    assert!(
        findings(&json!(true), "a: &a [*a]\n")[0]
            .message
            .contains("unresolved alias")
    );
    let yaml = format!(
        "a: &a {}x{}\nb: {}*a{}\n",
        "[".repeat(70),
        "]".repeat(70),
        "[".repeat(70),
        "]".repeat(70)
    );
    assert!(
        findings(&json!(true), &yaml)[0]
            .message
            .contains("depth limit")
    );
}

#[test]
fn schema_ref_limit_and_combined_byte_limit_are_config_errors() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    let refs = (0..1024)
        .map(|i| {
            let name = format!("child{i}.json");
            fs::write(dir.path().join(&name), "true").unwrap();
            json!({"$ref": name})
        })
        .collect::<Vec<_>>();
    fs::write(
        dir.path().join("schema.json"),
        json!({"allOf":refs}).to_string(),
    )
    .unwrap();
    failure(dir.path(), "resource limit");
    fs::write(
        dir.path().join("schema.json"),
        json!({"$ref":"large.json"}).to_string(),
    )
    .unwrap();
    fs::write(
        dir.path().join("large.json"),
        format!("{}true", " ".repeat(16 * 1024 * 1024)),
    )
    .unwrap();
    failure(dir.path(), "size limit");
}

#[test]
fn local_uri_conversion_decodes_escaped_filenames_and_refuses_unc() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("child space.json"), "true").unwrap();
    let ctx = config(dir.path(), &json!({"$ref":"child%20space.json"}));
    assert!(
        lint_str(
            "1\n",
            &dir.path().join("in.yaml"),
            &ctx.config,
            &ctx.base_dir
        )
        .is_empty()
    );
    fs::write(
        dir.path().join("schema.json"),
        json!({"$ref":"file://other-host/share/schema.json"}).to_string(),
    )
    .unwrap();
    failure(dir.path(), "UNC");
}

#[test]
fn schema_config_validates_globs_and_required_paths() {
    for config in [
        "[[lint.rules.schema.schemas]]\npath = 'schema.json'\nfiles = ['[']\n",
        "[[lint.rules.schema.schemas]]\nfiles = []\n",
        "[lint.rules.schema]\nschemas = 1\n",
    ] {
        assert!(ryl::config::YamlLintConfig::from_toml_str(config).is_err());
    }
}

#[test]
fn nested_merges_preserve_values_and_replace_descendant_spans() {
    let expected = json!({"job":{"a":0,"z":{"array":[true,null,1,"text"]}}});
    let yaml =
        "job: {<<: {a: {nested: wrong}, z: {array: [true, null, 1, text]}}, a: 0}\n";
    assert!(findings(&json!({"const":expected}), yaml).is_empty());
}

#[test]
fn regex_failures_inside_combinators_and_property_names_are_refused() {
    let pattern = json!({"pattern":r"^(a|aa)+\1$"});
    let value = format!("{}!", "a".repeat(80));
    for schema in [
        json!({"anyOf":[pattern,{"type":"integer"}]}),
        json!({"oneOf":[pattern,{"type":"integer"}]}),
    ] {
        let hits = findings(&schema, &format!("'{value}'\n"));
        assert!(
            hits[0].message.starts_with("cannot validate:"),
            "{schema}: {hits:?}"
        );
    }
    assert!(
        findings(
            &json!({"propertyNames":pattern}),
            &format!("'{value}': 1\n")
        )[0]
        .message
        .starts_with("cannot validate:")
    );
}

#[test]
fn explicit_yaml11_core_types_and_inherited_scalar_anchors_resolve() {
    for (yaml, expected) in [
        ("!!int '11'", json!(11)),
        ("!!bool yes", json!(true)),
        ("!!float '1.5'", json!(1.5)),
    ] {
        assert!(
            findings(
                &json!({"const":expected}),
                &format!("%YAML 1.1\n---\n{yaml}\n")
            )
            .is_empty()
        );
    }
    assert!(findings(&json!({"const":{"a":1,"b":1}}), "a: &a 1\nb: *a\n").is_empty());
}

#[test]
fn projection_budget_bounds_each_kind_of_allocation() {
    let limit = 16 * 1024 * 1024;
    for (allocation, yaml) in [
        (
            "anchor storage",
            format!("a: &a '{}'\n", "x".repeat(9 * 1024 * 1024)),
        ),
        (
            "alias expansion",
            format!("a: &a '{}'\nb: *a\n", "x".repeat(6 * 1024 * 1024)),
        ),
        (
            "mapping value pointer",
            format!("a: {}\n", "x".repeat(limit - 1)),
        ),
        (
            "nested key pointer",
            format!("a: {{b: {}}}\n", "x".repeat(limit - 12)),
        ),
        (
            "merge subtree",
            format!("job: {{<<: {{x: {}}}}}\n", "x".repeat(9 * 1024 * 1024)),
        ),
        (
            "merge value pointer",
            format!("job: {{<<: {{x: {}}}}}\n", "x".repeat((limit - 8) / 2)),
        ),
        ("node count", format!("[{}~]\n", "~,".repeat(1_000_000))),
    ] {
        let hits = findings(&json!(true), &yaml);
        let expected = if allocation == "node count" {
            "node count (limit 1000000)"
        } else {
            "storage bytes (limit 16777216)"
        };
        assert!(
            hits[0].message.contains(expected),
            "{allocation}: {:?}",
            hits[0]
        );
    }
}

#[test]
fn a_projection_refusal_after_the_diagnostic_cap_reports_truncation() {
    let yaml = format!("{}---\n!Foo value\n", "- nope\n".repeat(100));
    let hits = findings(&json!({"items":{"type":"integer"}}), &yaml);
    assert_eq!(hits.len(), 101);
    assert!(hits.iter().any(|hit| hit.message.contains("truncated")));
}

#[test]
fn repeated_schema_paths_and_unreadable_roots_use_the_confined_reader() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    fs::write(dir.path().join(".ryl.toml"), "[[lint.rules.schema.schemas]]\npath = 'schema.json'\nfiles = ['skip.yaml']\n[[lint.rules.schema.schemas]]\npath = 'schema.json'\n").unwrap();
    fs::write(dir.path().join("in.yaml"), "1\n").unwrap();
    assert_eq!(
        run(ryl(dir.path())
            .args(["check", "-c"])
            .arg(dir.path().join(".ryl.toml"))
            .arg(dir.path().join("in.yaml")))
        .0,
        0
    );
    fs::write(
        dir.path().join(".ryl.toml"),
        "[[lint.rules.schema.schemas]]\npath = '.'\n",
    )
    .unwrap();
    failure(dir.path(), "schema");
}

#[test]
fn schema_config_requires_an_existing_base_directory() {
    let dir = tempfile::tempdir().unwrap();
    let env =
        crate::common::fake_env::FakeEnv::new().with_cwd(dir.path().join("missing"));
    let result = ryl::config::discover_config_with(
        &[],
        &Overrides {
            config_file: None,
            config_data: Some(
                "[[lint.rules.schema.schemas]]\npath = 'schema.json'\n".to_owned(),
            ),
        },
        &env,
    );
    assert!(result.unwrap_err().contains("schema base"));
}

#[test]
fn schema_selectors_work_in_per_file_and_per_line_ignores() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(false));
    for ignores in [
        "[lint.per-file-ignores]\n'*.yaml' = ['schema']\n",
        "[[lint.per-line-ignores]]\nregex = '^skip$'\nrules = ['schema']\n",
    ] {
        let text =
            format!("{ignores}[[lint.rules.schema.schemas]]\npath = 'schema.json'\n");
        fs::write(dir.path().join(".ryl.toml"), text).unwrap();
        let ctx = discover_config(
            &[],
            &Overrides {
                config_file: Some(dir.path().join(".ryl.toml")),
                config_data: None,
            },
        )
        .unwrap();
        assert!(
            lint_str(
                "skip\n",
                &dir.path().join("in.yaml"),
                &ctx.config,
                &ctx.base_dir
            )
            .is_empty()
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_drive_relative_roots_are_not_config_relative_paths() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[[lint.rules.schema.schemas]]\npath = 'C:outside.json'\n",
    )
    .unwrap();
    failure(dir.path(), "root path must be relative");
}

#[test]
fn markdown_caps_schema_findings_across_regions_and_keeps_other_rules() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!({"items":{"type":"integer"}}));
    fs::write(dir.path().join(".ryl.toml"), "[lint.rules]\ntrailing-spaces = 'enable'\n[[lint.rules.schema.schemas]]\npath = 'schema.json'\n").unwrap();
    let ctx = discover_config(
        &[],
        &Overrides {
            config_file: Some(dir.path().join(".ryl.toml")),
            config_data: None,
        },
    )
    .unwrap();
    for size in [60, 120] {
        let region = format!("```yaml\n{}```\n", "- bad  \n".repeat(size));
        let hits = ryl::markdown_embed::lint_markdown_str(
            &region.repeat(2),
            &dir.path().join("in.md"),
            &ctx.config,
            &ctx.base_dir,
        );
        assert_eq!(
            hits.iter().filter(|hit| hit.rule == Some("schema")).count(),
            101
        );
        assert_eq!(
            hits.iter()
                .filter(|hit| hit.message.contains("truncated"))
                .count(),
            1
        );
        assert_eq!(
            hits.iter()
                .filter(|hit| hit.rule == Some("trailing-spaces"))
                .count(),
            size * 2
        );
    }
}

#[test]
fn markdown_without_a_matching_schema_keeps_all_other_findings() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(false));
    fs::write(dir.path().join(".ryl.toml"), "[lint.rules]\ntrailing-spaces = 'enable'\n[[lint.rules.schema.schemas]]\npath = 'schema.json'\nfiles = ['*.yaml']\n").unwrap();
    let ctx = discover_config(
        &[],
        &Overrides {
            config_file: Some(dir.path().join(".ryl.toml")),
            config_data: None,
        },
    )
    .unwrap();
    let markdown = format!("```yaml\n{}```\n", "- bad  \n".repeat(120));
    let hits = ryl::markdown_embed::lint_markdown_str(
        &markdown,
        &dir.path().join("in.md"),
        &ctx.config,
        &ctx.base_dir,
    );
    assert_eq!(hits.len(), 120);
    assert!(hits.iter().all(|hit| hit.rule == Some("trailing-spaces")));
}

#[test]
fn schema_size_budget_is_shared_across_separate_roots() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["first.json", "second.json"] {
        fs::write(
            dir.path().join(name),
            json!({"$comment":"x".repeat(9 * 1024 * 1024),"type":"integer"})
                .to_string(),
        )
        .unwrap();
    }
    fs::write(dir.path().join(".ryl.toml"), "[[lint.rules.schema.schemas]]\npath = 'first.json'\n[[lint.rules.schema.schemas]]\npath = 'second.json'\n").unwrap();
    let error = discover_config(
        &[],
        &Overrides {
            config_file: Some(dir.path().join(".ryl.toml")),
            config_data: None,
        },
    )
    .unwrap_err();
    assert!(error.contains("second.json"), "{error}");
    assert!(error.contains("size limit"), "{error}");
}

#[test]
fn local_ref_query_aliases_reuse_the_confined_file_contents() {
    assert!(findings(&json!({"$defs":{"value":{"type":"integer"}},"$ref":"schema.json?alias#/$defs/value"}), "1\n").is_empty());
}

#[test]
fn distinct_uri_aliases_count_toward_resource_and_byte_limits() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    fs::write(dir.path().join("child.json"), "true").unwrap();
    let refs = (0..1024)
        .map(|i| json!({"$ref":format!("child.json?alias{i}")}))
        .collect::<Vec<_>>();
    fs::write(
        dir.path().join("schema.json"),
        json!({"allOf":refs}).to_string(),
    )
    .unwrap();
    failure(dir.path(), "resource limit");
    fs::write(
        dir.path().join("schema.json"),
        json!({"$comment":"x".repeat(8 * 1024 * 1024),"$defs":{"value":true},"$ref":"schema.json?alias#/$defs/value"}).to_string(),
    ).unwrap();
    failure(dir.path(), "size limit");
}

#[test]
fn unsupported_documents_do_not_skip_later_documents() {
    let hits = findings(
        &json!({"type":"object","required":["needed"]}),
        "---\n!Foo value\n---\nother: 1\n---\nneeded: 1\n",
    );
    assert_eq!(hits.len(), 2);
    assert!(
        hits.iter()
            .any(|hit| hit.line == 2 && hit.message.contains("tag !Foo"))
    );
    assert!(
        hits.iter()
            .any(|hit| hit.line == 4 && hit.message.contains("required property"))
    );
}

#[test]
fn a_bare_relative_config_path_anchors_schemas_at_the_working_directory() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(false));
    fs::write(dir.path().join("in.yaml"), "1\n").unwrap();
    let result = run(ryl(dir.path()).current_dir(dir.path()).args([
        "check",
        "--no-cache",
        "-c",
        ".ryl.toml",
        "in.yaml",
    ]));
    assert_eq!(result.0, 1, "{result:?}");
    assert!(format!("{}{}", result.1, result.2).contains("schema"));
}

fn reference_dag(levels: usize) -> Value {
    let mut definitions = serde_json::Map::new();
    definitions.insert("s0".to_owned(), json!({"type":"integer"}));
    for level in 1..=levels {
        let reference = json!({"$ref":format!("#/$defs/s{}", level - 1)});
        definitions.insert(format!("s{level}"), json!({"allOf":[reference,reference]}));
    }
    json!({"$defs":definitions,"$ref":format!("#/$defs/s{levels}")})
}

#[test]
fn expanded_reference_dag_is_refused_before_validation() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    fs::write(
        dir.path().join("schema.json"),
        reference_dag(24).to_string(),
    )
    .unwrap();
    failure(
        dir.path(),
        "schema 'schema.json': schema too complex: expanded weight 201326511 exceeds 1000000",
    );
}

#[test]
fn recursive_refusal_locations_preserve_schema_paths() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    for (schema, location) in [
        (
            json!({"properties":{"a~/b":{"$ref":"#/properties/a~0~1b"}}}),
            "#/properties/a~0~1b",
        ),
        (
            json!({"$schema":"http://json-schema.org/draft-07/schema#","items":[true,{"$ref":"#/items/1"}]}),
            "#/items/1",
        ),
        (json!({"items":{"$ref":"#/items"}}), "#/items"),
    ] {
        fs::write(dir.path().join("schema.json"), schema.to_string()).unwrap();
        failure(
            dir.path(),
            &format!("schema too complex: non-descending cycle at {location}\n"),
        );
    }
}

#[test]
fn recursive_cycles_and_overlapping_branches_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    for (schema, reason) in [
        (
            json!({"anyOf":[{"$ref":"#"},{"$ref":"#"}]}),
            "non-descending cycle",
        ),
        (
            json!({"anyOf":[{"items":{"$ref":"#"}},{"items":{"$ref":"#"}}]}),
            "overlapping recursive branches",
        ),
        (
            json!({"items":[{"$ref":"#"},{"$ref":"#"}],"$schema":"http://json-schema.org/draft-07/schema#"}),
            "overlapping recursive branches",
        ),
        (
            json!({"oneOf":[{"type":"object","items":{"$ref":"#"}},{"type":"array","items":{"$ref":"#"}}]}),
            "overlapping recursive branches",
        ),
    ] {
        fs::write(dir.path().join("schema.json"), schema.to_string()).unwrap();
        failure(dir.path(), &format!("schema too complex: {reason} at #"));
    }
}

#[test]
fn recursive_properties_and_disjoint_applicability_are_accepted() {
    for schema in [
        json!({"properties":{"left":{"$ref":"#"},"right":{"$ref":"#"}}}),
        json!({"oneOf":[{"type":"object","additionalProperties":{"$ref":"#"}},{"type":"array","items":{"$ref":"#"}}]}),
        json!({"items":{"$ref":"#"}}),
    ] {
        assert!(findings(&schema, "{}\n").is_empty());
    }
}

#[test]
fn schema_screen_handles_boolean_children_and_property_dependencies() {
    for schema in [
        json!({"dependencies":{"a":["b"]},"properties":{"a":true},"items":false}),
        json!({"$schema":"http://json-schema.org/draft-07/schema#","contentSchema":5}),
    ] {
        assert!(findings(&schema, "{}\n").is_empty());
    }
}

#[test]
fn schema_screen_reports_unresolved_and_malformed_subschemas() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    for schema in [
        json!({"$ref":"#/missing"}),
        json!({"$dynamicRef":"http://[invalid"}),
        json!({"items":5}),
    ] {
        fs::write(dir.path().join("schema.json"), schema.to_string()).unwrap();
        failure(dir.path(), "schema 'schema.json':");
    }
}

#[test]
fn recursive_properties_overlap_other_object_applicators_and_converging_paths() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    for schema in [
        json!({"additionalProperties":{"$ref":"#"},"properties":{"x":{"$ref":"#"}}}),
        json!({"properties":{"x":{"$ref":"#"}},"unevaluatedProperties":{"$ref":"#"}}),
        json!({"$defs":{"n":{"items":{"$ref":"#"}}},"allOf":[{"allOf":[{"$ref":"#/$defs/n"},{"$ref":"#/$defs/n"}]}]}),
    ] {
        fs::write(dir.path().join("schema.json"), schema.to_string()).unwrap();
        failure(
            dir.path(),
            "schema too complex: overlapping recursive branches",
        );
    }
}

#[test]
fn nonspecific_collection_tags_project_as_ordinary_collections() {
    for (schema, yaml) in [
        (json!({"const":[1,2]}), "! [1, 2]\n"),
        (json!({"const":{"a":1}}), "! {a: 1}\n"),
    ] {
        assert!(findings(&schema, yaml).is_empty());
    }
}

#[test]
fn property_names_blame_the_offending_nested_escaped_key() {
    for (schema, yaml, line, column) in [
        (
            json!({"propertyNames":{"pattern":"^[a-z]+$"}}),
            "good: 1\nBAD: 2\n",
            2,
            1,
        ),
        (
            json!({"properties":{"nested":{"propertyNames":{"pattern":"^[a-z]+$"}}}}),
            "nested:\n  good: 1\n  a/~BAD: 2\n",
            3,
            3,
        ),
    ] {
        let hits = findings(&schema, yaml);
        assert_eq!(hits.len(), 1);
        assert_eq!((hits[0].line, hits[0].column), (line, column));
    }
}

#[test]
fn dynamic_scope_recursion_is_screened_across_resources() {
    for (draft, anchor, reference) in [
        ("2019-09", "$recursiveAnchor", json!({"$recursiveRef":"#"})),
        ("2020-12", "$dynamicAnchor", json!({"$dynamicRef":"#node"})),
    ] {
        let dir = tempfile::tempdir().unwrap();
        config(dir.path(), &json!(true));
        let anchor_value = if draft == "2019-09" {
            json!(true)
        } else {
            json!("node")
        };
        let mut outer = json!({"$schema":format!("https://json-schema.org/draft/{draft}/schema"),"allOf":[{"$ref":"inner.json"},{"$ref":"inner.json"}]});
        outer[anchor] = anchor_value.clone();
        let mut inner = json!({"$schema":format!("https://json-schema.org/draft/{draft}/schema"),"properties":{"x":reference},"required":["absent"]});
        inner[anchor] = anchor_value;
        fs::write(dir.path().join("schema.json"), outer.to_string()).unwrap();
        fs::write(dir.path().join("inner.json"), inner.to_string()).unwrap();
        failure(
            dir.path(),
            "schema too complex: overlapping recursive branches",
        );
        outer["allOf"].as_array_mut().unwrap().pop();
        fs::write(dir.path().join("schema.json"), outer.to_string()).unwrap();
        let ctx = discover_config(
            &[],
            &Overrides {
                config_file: Some(dir.path().join(".ryl.toml")),
                config_data: None,
            },
        );
        assert!(ctx.is_ok(), "{ctx:?}");
    }
}

#[test]
fn inactive_draft_references_and_applicators_are_ignored() {
    for schema in [
        json!({"$schema":"http://json-schema.org/draft-07/schema#","$dynamicRef":"#missing","$recursiveRef":"#missing","prefixItems":[{"$ref":"#missing"}],"dependentSchemas":{"a":{"$ref":"#missing"}},"unevaluatedProperties":{"$ref":"#missing"},"contentSchema":{"$id":"http://[invalid"},"type":"object"}),
        json!({"$schema":"https://json-schema.org/draft/2020-12/schema","$recursiveRef":"#missing","type":"object"}),
    ] {
        assert!(findings(&schema, "{}\n").is_empty());
    }
}

#[test]
fn dynamic_reference_alternatives_overlap_active_siblings() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    fs::write(
        dir.path().join("schema.json"),
        json!({
            "$dynamicAnchor":"node", "properties":{"x":{
                "$dynamicRef":"#node", "properties":{"x":{"$ref":"#"}}
            }}
        })
        .to_string(),
    )
    .unwrap();
    failure(
        dir.path(),
        "schema too complex: overlapping recursive branches",
    );
}

#[test]
fn dynamic_scope_includes_roots_entered_through_fragments() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    for (name, schema) in [
        (
            "schema.json",
            json!({"$ref":"inner.json#/$defs/entry", "$defs":{"base":{"$ref":"base.json"}}}),
        ),
        (
            "inner.json",
            json!({"$dynamicAnchor":"node", "allOf":[{"$ref":"#/$defs/entry"},{"$ref":"#/$defs/entry"}], "$defs":{"entry":{"properties":{"x":{"$dynamicRef":"base.json#node"}}}}}),
        ),
        (
            "base.json",
            json!({"$dynamicAnchor":"node", "required":["absent"]}),
        ),
    ] {
        fs::write(dir.path().join(name), schema.to_string()).unwrap();
    }
    failure(
        dir.path(),
        "schema too complex: overlapping recursive branches",
    );
}

#[test]
fn static_dynamic_anchor_targets_are_screened_before_scope_rebinding() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    for (name, schema) in [
        (
            "schema.json",
            json!({"$dynamicAnchor":"node", "$defs":{"base":{"$ref":"base.json#node"}}, "properties":{"x":{"$dynamicRef":"base.json#node"}}}),
        ),
        (
            "base.json",
            json!({"$dynamicAnchor":"node", "allOf":[{"properties":{"x":{"$dynamicRef":"#node"}}},{"properties":{"x":{"$dynamicRef":"#node"}}}]}),
        ),
    ] {
        fs::write(dir.path().join(name), schema.to_string()).unwrap();
    }
    failure(
        dir.path(),
        "schema too complex: overlapping recursive branches",
    );
}

#[test]
fn dynamic_candidate_edges_are_bounded_before_expansion() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    let definitions = (0..1000)
        .map(|index| {
            (
                format!("n{index}"),
                json!({"$id":format!("n{index}"),"$dynamicAnchor":"node"}),
            )
        })
        .collect::<serde_json::Map<_, _>>();
    let references = vec![json!({"$dynamicRef":"#node"}); 1000];
    fs::write(
        dir.path().join("schema.json"),
        json!({"$dynamicAnchor":"node","$defs":definitions,"allOf":references})
            .to_string(),
    )
    .unwrap();
    failure(
        dir.path(),
        "schema too complex: dynamic reference edges exceed 1000000",
    );
}

#[test]
fn identifiers_below_referenced_unknown_definitions_do_not_require_registered_roots() {
    let hits = findings(
        &json!({"$schema":"http://json-schema.org/draft-07/schema#","$ref":"#/$defs/entry","$defs":{"entry":{"properties":{"x":{"$id":"valid","type":"string"}}}}}),
        "x: 1\n",
    );
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].message, "value is not of type \"string\"");
}

#[test]
fn fragment_targets_with_identifiers_keep_the_resolved_scope() {
    for definitions in ["definitions", "$defs"] {
        for identifier in [json!({}), json!({"$id":"child"})] {
            let mut child = identifier;
            child["type"] = json!("object");
            let schema = json!({"$schema":"http://json-schema.org/draft-07/schema#","$ref":format!("#/{definitions}/entry"),definitions:{"entry":child}});
            assert!(findings(&schema, "{}\n").is_empty());
        }
    }
}

#[test]
fn draft04_reference_sibling_cycles_are_ignored() {
    crate::property_schema::check_legacy_reference_siblings("04", "id", "child");
}

#[test]
fn draft06_reference_sibling_cycles_are_ignored() {
    crate::property_schema::check_legacy_reference_siblings("06", "$id", "child");
}

#[test]
fn draft07_reference_sibling_cycles_are_ignored() {
    crate::property_schema::check_legacy_reference_siblings("07", "$id", "child");
}

#[test]
fn malformed_identifiers_below_referenced_unknown_definitions_are_config_errors() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    fs::write(
        dir.path().join("schema.json"),
        json!({"$schema":"http://json-schema.org/draft-07/schema#","$ref":"#/$defs/entry","$defs":{"entry":{"properties":{"x":{"$id":"http://[invalid"}}}}}).to_string(),
    ).unwrap();
    failure(dir.path(), "Invalid URI reference");
}

#[test]
fn draft2020_reference_sibling_cycles_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    fs::write(
        dir.path().join("schema.json"),
        json!({"$ref":"#/$defs/entry","allOf":[{"$ref":"#"}],"$defs":{"entry":true}})
            .to_string(),
    )
    .unwrap();
    failure(dir.path(), "schema too complex: non-descending cycle at #");
}

#[test]
fn dynamic_scope_includes_embedded_roots_entered_through_fragments() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    for (name, schema) in [
        (
            "schema.json",
            json!({"$ref":"inner.json#/$defs/root/$defs/entry","$defs":{"base":{"$ref":"base.json"}}}),
        ),
        (
            "inner.json",
            json!({"$defs":{"root":{"$id":"embedded","$dynamicAnchor":"node","allOf":[{"$ref":"#/$defs/entry"},{"$ref":"#/$defs/entry"}],"$defs":{"entry":{"properties":{"x":{"$dynamicRef":"base.json#node"}}}}}}}),
        ),
        (
            "base.json",
            json!({"$dynamicAnchor":"node","required":["absent"]}),
        ),
    ] {
        fs::write(dir.path().join(name), schema.to_string()).unwrap();
    }
    failure(
        dir.path(),
        "schema too complex: overlapping recursive branches",
    );
}

#[test]
fn referenced_boolean_alternatives_report_validation_errors() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("false.json"), "false").unwrap();
    for keyword in ["anyOf", "oneOf"] {
        for reference in ["false.json", "#/$defs/no"] {
            let ctx = config(
                dir.path(),
                &json!({"$defs":{"no":false},keyword:[{"$ref":reference},{"type":"string"}]}),
            );
            let hits = lint_str(
                "{}\n",
                &dir.path().join("in.yaml"),
                &ctx.config,
                &ctx.base_dir,
            );
            assert_eq!(hits.len(), 1);
            assert!(hits[0].message.contains(keyword), "{hits:?}");
        }
    }
}

#[test]
fn encoded_custom_tag_suffixes_are_refused_on_every_node_kind() {
    for node in ["123", "[123]", "{a: 123}"] {
        let hits = findings(
            &json!(true),
            &format!("%TAG !e! tag:example.com,2020:\n---\nx: !e!%21 {node}\n"),
        );
        assert_eq!(hits.len(), 1, "{node}: {hits:?}");
        assert!(
            hits[0].message.starts_with("cannot validate: tag"),
            "{hits:?}"
        );
        assert_eq!(hits[0].line, 3);
    }
}

#[test]
fn bracketed_schema_paths_resolve_relative_references_and_enforce_confinement() {
    let dir = tempfile::tempdir().unwrap();
    let schemas = dir.path().join("schemas[1]");
    fs::create_dir(&schemas).unwrap();
    #[cfg(unix)]
    let schema_name = "schema[1]^| #%.json";
    #[cfg(not(unix))]
    let schema_name = "schema[1] #%.json";
    fs::write(schemas.join(schema_name), r#"{"$ref":"child%5B1%5D.json"}"#).unwrap();
    fs::write(schemas.join("child[1].json"), r#"{"type":"string"}"#).unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        format!("[[lint.rules.schema.schemas]]\npath = 'schemas[1]/{schema_name}'\n"),
    )
    .unwrap();
    let overrides = Overrides {
        config_file: Some(dir.path().join(".ryl.toml")),
        config_data: None,
    };
    let ctx = discover_config(&[], &overrides).unwrap();
    let hits = lint_str(
        "{}\n",
        &dir.path().join("in.yaml"),
        &ctx.config,
        &ctx.base_dir,
    );
    assert_eq!(hits[0].message, "value is not of type \"string\"");
    let outside_dir = tempfile::tempdir().unwrap();
    let outside = outside_dir.path().join("outside.json");
    fs::write(&outside, "true").unwrap();
    let uri = url::Url::from_file_path(&outside).unwrap();
    fs::write(
        schemas.join(schema_name),
        json!({"$ref":uri.as_str()}).to_string(),
    )
    .unwrap();
    let error = discover_config(&[], &overrides).unwrap_err();
    assert!(error.contains("escapes config base directory"), "{error}");
}

#[test]
fn unevaluated_properties_blame_the_offending_escaped_key() {
    let hits = findings(
        &json!({"properties":{"ok":true},"unevaluatedProperties":false}),
        "ok: 1\na/b~c: 2\n",
    );
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].line, hits[0].column), (2, 1));
}

#[test]
fn additional_items_blame_the_first_extra_item() {
    let hits = findings(
        &json!({"$schema":"http://json-schema.org/draft-07/schema#","items":[true],"additionalItems":false}),
        "- 1\n- 2\n",
    );
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].line, hits[0].column), (2, 3));
}

#[test]
fn unevaluated_items_skip_evaluated_duplicates_and_contains_matches() {
    let hits = findings(
        &json!({"prefixItems":[true],"contains":{"const":0},"unevaluatedItems":false}),
        "- 1\n- 0\n- 1\n- 0\n- 2\n",
    );
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].line, hits[0].column), (3, 3));
}

#[test]
fn unevaluated_item_locations_support_the_projection_depth_limit() {
    let item = format!("{}{}", "[".repeat(128), "]".repeat(128));
    let hits = findings(&json!({"unevaluatedItems":false}), &format!("- {item}\n"));
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0].line, hits[0].column), (1, 3));
}

#[cfg(windows)]
#[test]
fn non_unicode_schema_base_is_a_config_error() {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join(OsString::from_wide(&[0xd800]));
    fs::create_dir(&base).unwrap();
    fs::write(base.join("schema.json"), "true").unwrap();
    fs::write(
        base.join(".ryl.toml"),
        "[[lint.rules.schema.schemas]]\npath = 'schema.json'\n",
    )
    .unwrap();
    let error = discover_config(
        &[],
        &Overrides {
            config_file: Some(base.join(".ryl.toml")),
            config_data: None,
        },
    )
    .unwrap_err();
    assert!(
        error.contains("schema path cannot be represented as a file URI"),
        "{error}"
    );
}

#[test]
fn recursive_ref_fragments_follow_the_validators_resource_root() {
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    fs::write(
        dir.path().join("schema.json"),
        json!({
            "$schema":"https://json-schema.org/draft/2019-09/schema",
            "$defs":{"leaf":true},
            "allOf":[
                {"properties":{"x":{"$recursiveRef":"#/$defs/leaf"}}},
                {"properties":{"x":{"$recursiveRef":"#/$defs/leaf"}}}
            ]
        })
        .to_string(),
    )
    .unwrap();
    failure(
        dir.path(),
        "schema too complex: overlapping recursive branches",
    );
}

#[test]
fn converging_reference_chains_retain_first_descent_masks() {
    let schema = json!({
        "$defs":{"a":{"$ref":"#/$defs/b"},"b":{"items":{"$ref":"#"}}},
        "allOf":[{"$ref":"#/$defs/a"},{"$ref":"#/$defs/b"}]
    });
    let dir = tempfile::tempdir().unwrap();
    config(dir.path(), &json!(true));
    fs::write(dir.path().join("schema.json"), schema.to_string()).unwrap();
    failure(
        dir.path(),
        "schema too complex: overlapping recursive branches",
    );
}

#[test]
fn explicit_yaml11_float_leading_zero_is_decimal() {
    for (yaml, expected) in [
        ("!!float 012", json!(12.0)),
        ("!!float 1:20", json!(80.0)),
        ("!!float 1_2.5", json!(12.5)),
        ("!!float 1e3", json!(1000.0)),
        ("!!int 012", json!(10)),
        ("!!bool y", json!(true)),
        ("!!bool N", json!(false)),
    ] {
        assert!(
            findings(
                &json!({"const":expected}),
                &format!("%YAML 1.1\n---\n{yaml}\n")
            )
            .is_empty(),
            "{yaml}"
        );
    }
    for yaml in ["!!float yes", "!!int 1.5", "!!bool 012"] {
        assert_eq!(
            findings(&json!(true), &format!("%YAML 1.1\n---\n{yaml}\n"))[0].message,
            "cannot validate: invalid scalar tag"
        );
    }
}

#[test]
fn aliased_merge_keys_expand_their_mapping() {
    assert!(
        findings(
            &json!({"const":{"a":1,"x":{"b":2}}}),
            "&m !!merge <<: {a: 1}\nx:\n  *m : {b: 2}\n"
        )
        .is_empty()
    );
}

#[cfg(unix)]
#[test]
fn distinct_non_utf8_reference_paths_keep_distinct_schema_contents() {
    use std::os::unix::ffi::OsStringExt;
    let dir = tempfile::tempdir().unwrap();
    for (byte, schema) in [
        (0xfe, json!({"minimum":10})),
        (0xff, json!({"type":"integer"})),
    ] {
        let name = std::ffi::OsString::from_vec(
            [b"schema".as_slice(), &[byte], b".json"].concat(),
        );
        fs::write(dir.path().join(name), schema.to_string()).unwrap();
    }
    let ctx = config(
        dir.path(),
        &json!({"allOf":[{"$ref":"schema%FE.json"},{"$ref":"schema%FF.json"}]}),
    );
    let hits = lint_str(
        "5\n---\ntext\n",
        &dir.path().join("in.yaml"),
        &ctx.config,
        &ctx.base_dir,
    );
    assert_eq!(
        hits.iter().map(|hit| hit.line).collect::<Vec<_>>(),
        [1, 3],
        "each reference contributes its own constraint: {hits:?}"
    );
}
