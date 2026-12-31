use std::assert_matches;
use std::{fs, process::Command};

use jsonschema::validator_for;
use ryl::config_schema::FixableRuleSelector::QuotedStrings as SelQuotedStrings;
use ryl::config_schema::{
    DEPRECATED_TOML_KEYS, NormalizedConfig, normalize_toml_config,
    normalized_config_to_toml_value, parse_toml_config_str, schema_value,
    toml_config_to_value, validate_toml_config, yaml_schema_value,
};
use serde_json::{Value, json};

#[test]
fn prose_wrap_and_legacy_folding_are_exclusive_even_when_false() {
    let schema = schema_value();
    let validator = validator_for(&schema).unwrap();
    let format = properties_for_ref(&schema, "format");
    assert_eq!(format["fold-long-lines"]["default"], false);
    assert_eq!(format["prose-wrap"]["default"], "preserve");
    for text in [
        "[format]\n",
        "[format]\nfold-long-lines = false\n",
        "[format]\nfold-long-lines = true\n",
    ] {
        let typed = parse_toml_config_str(text, false).unwrap().unwrap();
        validate_toml_config(&typed).unwrap();
        let serialized = toml::to_string(&toml_config_to_value(&typed)).unwrap();
        assert!(!serialized.contains("prose-wrap"));
        assert!(validator.is_valid(&toml_to_json(&serialized)));
        ryl::config::YamlLintConfig::from_toml_str(&serialized).unwrap();
    }
    for mode in ["preserve", "always", "never"] {
        for fold in [true, false] {
            let text =
                format!("[format]\nprose-wrap = '{mode}'\nfold-long-lines = {fold}\n");
            let typed = parse_toml_config_str(&text, false).unwrap().unwrap();
            let error = validate_toml_config(&typed).unwrap_err();
            assert!(error.contains("remove `fold-long-lines`"), "{error}");
            assert!(!validator.is_valid(&toml_to_json(&text)));
        }
        let text = format!("[format]\nprose-wrap = '{mode}'\n");
        let typed = parse_toml_config_str(&text, false).unwrap().unwrap();
        validate_toml_config(&typed).unwrap();
        assert!(validator.is_valid(&toml_to_json(&text)));
        let serialized = toml::to_string(&toml_config_to_value(&typed)).unwrap();
        ryl::config::YamlLintConfig::from_toml_str(&serialized).unwrap();
    }
    assert!(
        ryl::config::YamlLintConfig::from_toml_str(
            "[format]\nprose-wrap = 'sometimes'\n"
        )
        .is_err()
    );
}

#[test]
fn pyproject_prose_wrap_conflicts_reject_explicit_legacy_false() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("pyproject.toml");
    let yaml = dir.path().join("input.yaml");
    fs::write(
        &config,
        "[tool.ryl.format]\nprose-wrap = 'never'\nfold-long-lines = false\n",
    )
    .unwrap();
    fs::write(&yaml, "a: hello\n  world\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ryl"))
        .args(["format", "--no-cache", "-c"])
        .arg(&config)
        .arg(&yaml)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("remove `fold-long-lines`")
    );
}

#[test]
fn quote_retention_is_a_boolean_formatter_target_with_a_false_default() {
    assert!(
        !ryl::config::YamlLintConfig::from_toml_str("[format]\n")
            .unwrap()
            .format()
            .targets()
            .keep_quotes
    );
    for keep in [true, false] {
        let config = ryl::config::YamlLintConfig::from_toml_str(&format!(
            "[format]\nkeep-quotes = {keep}\n"
        ))
        .unwrap();
        assert_eq!(config.format().targets().keep_quotes, keep);
    }
    assert!(
        ryl::config::YamlLintConfig::from_toml_str("[format]\nkeep-quotes = 'true'\n")
            .is_err()
    );
}

fn toml_to_json(input: &str) -> Value {
    let parsed: toml::Table = input.parse().expect("valid TOML fixture");
    serde_json::to_value(parsed).expect("TOML value should serialize to JSON")
}

fn properties_for_ref<'a>(schema: &'a Value, property: &str) -> &'a Value {
    let target = schema
        .get("properties")
        .and_then(|root| root.get(property))
        .expect("schema property should exist");

    let reference = target
        .get("$ref")
        .and_then(Value::as_str)
        .or_else(|| {
            target
                .get("anyOf")
                .and_then(Value::as_array)
                .and_then(|variants| {
                    variants
                        .iter()
                        .find_map(|variant| variant.get("$ref").and_then(Value::as_str))
                })
        })
        .expect("schema property should reference a definition");
    let (definitions_key, definition) = reference
        .strip_prefix("#/$defs/")
        .map(|definition| ("$defs", definition))
        .or_else(|| {
            reference
                .strip_prefix("#/definitions/")
                .map(|definition| ("definitions", definition))
        })
        .expect("schema ref should point into a definitions map");

    schema
        .get(definitions_key)
        .and_then(|defs| defs.get(definition))
        .and_then(|entry| entry.get("properties"))
        .expect("schema definition properties should exist")
}

fn checked_in_schema(path: &str) -> Value {
    let root = env!("CARGO_MANIFEST_DIR");
    let data = fs::read_to_string(format!("{root}/{path}"))
        .expect("checked-in schema artifact should exist");
    serde_json::from_str(&data)
        .expect("checked-in schema artifact should be valid JSON")
}

fn checked_in_text(path: &str) -> String {
    let root = env!("CARGO_MANIFEST_DIR");
    fs::read_to_string(format!("{root}/{path}"))
        .expect("checked-in artifact should exist")
}

fn schemastore_yamllint_schema() -> Value {
    checked_in_schema("tests/fixtures/schemastore-yamllint.json")
}

struct SchemaComparisonCase {
    name: &'static str,
    instance: Value,
    expected: bool,
}

fn sampled_yaml_schema_comparison_cases() -> Vec<SchemaComparisonCase> {
    vec![
        SchemaComparisonCase {
            name: "extends-string",
            instance: json!({ "extends": "default" }),
            expected: true,
        },
        SchemaComparisonCase {
            name: "extends-sequence",
            instance: json!({ "extends": ["default", "relaxed"] }),
            expected: false,
        },
        SchemaComparisonCase {
            name: "yaml-files-list",
            instance: json!({ "yaml-files": ["*.yaml", "*.yml"] }),
            expected: true,
        },
        SchemaComparisonCase {
            name: "yaml-files-scalar",
            instance: json!({ "yaml-files": "*.yaml" }),
            expected: false,
        },
        SchemaComparisonCase {
            name: "ignore-string",
            instance: json!({ "ignore": "vendor/**\ngenerated/**" }),
            expected: true,
        },
        SchemaComparisonCase {
            name: "ignore-from-file-list",
            instance: json!({ "ignore-from-file": [".gitignore", ".yamlignore"] }),
            expected: true,
        },
        SchemaComparisonCase {
            name: "ignore-mutually-exclusive",
            instance: json!({
                "ignore": "vendor/**",
                "ignore-from-file": ".gitignore"
            }),
            expected: false,
        },
        SchemaComparisonCase {
            name: "rule-mapping",
            instance: json!({
                "rules": {
                    "line-length": {
                        "max": 80
                    }
                }
            }),
            expected: true,
        },
    ]
}

fn assert_readable_rule_wrapper_defs(schema: &Value) {
    let defs = schema
        .get("$defs")
        .or_else(|| schema.get("definitions"))
        .and_then(Value::as_object)
        .expect("schema defs should exist");

    // `BraceLikeOptions` (braces/brackets) has the same name in the YAML and TOML
    // schemas, so it is a stable readable-wrapper example for both; `anchors` is
    // not, since the TOML config uses the ryl-only `TomlAnchorsOptions`.
    assert!(defs.contains_key("RuleEntryForBraceLikeOptions"));
    assert!(defs.contains_key("RuleOptionsForBraceLikeOptions"));
    assert!(defs.keys().all(|key| {
        !has_numbered_rule_wrapper_suffix(key, "RuleEntry")
            && !has_numbered_rule_wrapper_suffix(key, "RuleOptions")
    }));
}

fn has_numbered_rule_wrapper_suffix(key: &str, prefix: &str) -> bool {
    key.strip_prefix(prefix).is_some_and(|suffix| {
        !suffix.is_empty() && suffix.chars().all(|ch| ch.is_ascii_digit())
    })
}

fn printed_schema(flag: &str) -> Value {
    let exe = env!("CARGO_BIN_EXE_ryl");
    let out = Command::new(exe)
        .arg(flag)
        .output()
        .expect("schema command should run");

    assert!(
        out.status.success(),
        "schema command should succeed: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());

    let stdout =
        String::from_utf8(out.stdout).expect("schema output should be valid UTF-8");
    serde_json::from_str(&stdout).expect("schema output should be JSON")
}

fn printed_schemastore_toml_schema() -> Value {
    let root = env!("CARGO_MANIFEST_DIR");
    let out = Command::new("uv")
        .arg("run")
        .arg("--quiet")
        .arg("scripts/print_ryl_schemastore_schema.py")
        .current_dir(root)
        .output()
        .expect("SchemaStore schema script should run");

    assert!(
        out.status.success(),
        "SchemaStore schema script should succeed: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stderr.is_empty());

    let stdout =
        String::from_utf8(out.stdout).expect("schema output should be valid UTF-8");
    serde_json::from_str(&stdout).expect("schema output should be JSON")
}

fn schema_contains_format_keyword(node: &Value) -> bool {
    match node {
        Value::Object(map) => map.iter().any(|(key, value)| {
            (key == "format" && value.is_string())
                || schema_contains_format_keyword(value)
        }),
        Value::Array(values) => values.iter().any(schema_contains_format_keyword),
        _ => false,
    }
}

#[test]
fn generated_schema_accepts_valid_sample_config() {
    let schema = schema_value();
    let validator = validator_for(&schema).expect("generated schema should compile");
    let instance = toml_to_json(
        r#"
ignore = ["vendor/**", "generated/**"]
locale = "en_US.UTF-8"

[files]
yaml = ["*.yaml", "*.yml"]

[lint.per-file-ignores]
"**/values.yaml" = ["document-start"]

[lint.rules]
document-start = "disable"
comments-indentation = true
new-line-at-end-of-file = "enable"

[lint.rules.comments]
level = "warning"
require-starting-space = true
ignore = ["generated.yaml"]

[lint.rules.indentation]
spaces = "consistent"
indent-sequences = "whatever"
check-multi-line-strings = false

[lint.rules.quoted-strings]
quote-type = "double"
required = "only-when-needed"
extra-required = ["^cmd$"]
allow-double-quotes-for-escaping = true
check-keys = true

[lint]
fixable = ["ALL"]
unfixable = ["comments"]
"#,
    );

    assert!(
        validator.is_valid(&instance),
        "schema should accept sample config"
    );
}

#[test]
fn generated_schema_rejects_invalid_known_field_types() {
    let schema = schema_value();
    let validator = validator_for(&schema).expect("generated schema should compile");
    let instance = toml_to_json(
        r#"
[lint.rules.comments]
require-starting-space = "yes"

[lint]
fixable = "comments"

[lint.per-file-ignores]
"values.yaml" = ["not-a-rule"]
"#,
    );

    assert!(
        !validator.is_valid(&instance),
        "schema should reject invalid field types"
    );
}

#[test]
fn normalize_toml_config_preserves_all_per_file_ignore_rule_names() {
    let typed = parse_toml_config_str(
        r#"
[lint.per-file-ignores]
"all.yaml" = [
    "anchors",
    "braces",
    "brackets",
    "colons",
    "commas",
    "comments",
    "comments-indentation",
    "document-end",
    "document-start",
    "empty-lines",
    "empty-values",
    "float-values",
    "hyphens",
    "indentation",
    "key-duplicates",
    "key-ordering",
    "line-length",
    "new-line-at-end-of-file",
    "new-lines",
    "octal-values",
    "quoted-strings",
    "schema-dependent-values",
    "sequence-ordering",
    "trailing-spaces",
    "truthy",
    "unicode-line-breaks",
    "yaml-directive",
]
"#,
        false,
    )
    .unwrap()
    .unwrap();
    let normalized = normalize_toml_config(&typed);
    let rules = normalized
        .per_file_ignores
        .get("all.yaml")
        .expect("per-file rule list should normalize");
    assert_eq!(
        rules,
        &[
            "anchors",
            "braces",
            "brackets",
            "colons",
            "commas",
            "comments",
            "comments-indentation",
            "document-end",
            "document-start",
            "empty-lines",
            "empty-values",
            "float-values",
            "hyphens",
            "indentation",
            "key-duplicates",
            "key-ordering",
            "line-length",
            "new-line-at-end-of-file",
            "new-lines",
            "octal-values",
            "quoted-strings",
            "schema-dependent-values",
            "sequence-ordering",
            "trailing-spaces",
            "truthy",
            "unicode-line-breaks",
            "yaml-directive",
        ]
    );
}

#[test]
fn generated_schema_exposes_known_rule_properties() {
    let schema = schema_value();
    let rule_properties = properties_for_ref(&schema, "rules");

    assert!(rule_properties.get("quoted-strings").is_some());
    assert!(rule_properties.get("new-line-at-end-of-file").is_some());
    assert!(rule_properties.get("comments-indentation").is_some());
    assert!(rule_properties.get("ALL").is_some());
    let yaml_schema = yaml_schema_value();
    assert!(
        properties_for_ref(&yaml_schema, "rules")
            .get("ALL")
            .is_none()
    );
    let selector = &schema["$defs"]["RuleSelector"]["enum"];
    assert!(selector.as_array().unwrap().contains(&json!("ALL")));
}

#[test]
fn generated_schema_uses_readable_rule_wrapper_names() {
    assert_readable_rule_wrapper_defs(&schema_value());
}

#[test]
fn cli_print_toml_config_schema_outputs_generated_schema_without_inputs() {
    assert_eq!(printed_schema("--print-toml-config-schema"), schema_value());
}

/// The schema-print flags are `exclusive`: pairing one with an input path or the
/// other schema flag is a clap usage error (exit 2), not a silent schema dump
/// that ignores the rest of the request.
#[test]
fn cli_print_config_schema_flags_reject_being_combined() {
    let exe = env!("CARGO_BIN_EXE_ryl");
    let combos: [&[&str]; 2] = [
        &["--print-toml-config-schema", "ignored.yaml"],
        &["--print-toml-config-schema", "--print-yaml-config-schema"],
    ];
    for args in combos {
        let out = Command::new(exe).args(args).output().expect("process");
        assert_eq!(
            out.status.code(),
            Some(2),
            "combining {args:?} should be a usage error"
        );
        assert!(
            !out.stderr.is_empty(),
            "clap should explain the conflict for {args:?}"
        );
    }
}

#[test]
fn schemastore_toml_schema_sets_expected_metadata() {
    let source_schema = schema_value();
    let schemastore_schema = printed_schemastore_toml_schema();

    assert_eq!(
        schemastore_schema.get("$schema").and_then(Value::as_str),
        Some("http://json-schema.org/draft-07/schema#")
    );
    assert_eq!(
        schemastore_schema.get("$id").and_then(Value::as_str),
        Some("https://json.schemastore.org/ryl.json")
    );
    assert!(schemastore_schema.get("$defs").is_none());
    assert_eq!(
        schemastore_schema
            .get("definitions")
            .and_then(Value::as_object)
            .map(|definitions| definitions.len()),
        source_schema
            .get("$defs")
            .and_then(Value::as_object)
            .map(|definitions| definitions.len())
    );
    assert!(!schema_contains_format_keyword(&schemastore_schema));
}

#[test]
fn schemastore_toml_schema_exposes_known_rule_properties() {
    let schema = printed_schemastore_toml_schema();
    let rule_properties = properties_for_ref(&schema, "rules");

    assert!(rule_properties.get("quoted-strings").is_some());
    assert!(rule_properties.get("new-line-at-end-of-file").is_some());
    assert!(rule_properties.get("comments-indentation").is_some());
}

#[test]
fn schemastore_toml_schema_uses_readable_rule_wrapper_names() {
    let schema = printed_schemastore_toml_schema();
    assert_readable_rule_wrapper_defs(&schema);
}

fn required_keys_missing_from_sibling_properties(node: &Value) -> Vec<String> {
    match node {
        Value::Object(map) => {
            let properties = map.get("properties").and_then(Value::as_object);
            let required = map.get("required").and_then(Value::as_array);
            let missing = required
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|key| {
                    properties.is_none_or(|properties| !properties.contains_key(*key))
                });
            missing
                .map(str::to_string)
                .chain(
                    map.values()
                        .flat_map(required_keys_missing_from_sibling_properties),
                )
                .collect()
        }
        Value::Array(values) => values
            .iter()
            .flat_map(required_keys_missing_from_sibling_properties)
            .collect(),
        _ => Vec::new(),
    }
}

#[test]
fn schemastore_toml_schema_defines_every_required_property_for_ajv_strict_mode() {
    let schema = printed_schemastore_toml_schema();
    assert_eq!(
        required_keys_missing_from_sibling_properties(&schema),
        Vec::<String>::new(),
        "SchemaStore compiles with Ajv strictRequired, which rejects a `required` key \
         its own subschema does not define"
    );
}

#[test]
fn schemastore_toml_schema_validates_repo_fixtures() {
    let schema = printed_schemastore_toml_schema();
    let validator =
        validator_for(&schema).expect("SchemaStore TOML schema should compile");
    let valid = toml_to_json(&checked_in_text(
        "tests/fixtures/schemastore/ryl-valid.toml",
    ));
    let invalid = toml_to_json(&checked_in_text(
        "tests/fixtures/schemastore/ryl-invalid.toml",
    ));

    assert!(validator.is_valid(&valid));
    assert!(!validator.is_valid(&invalid));
}

#[test]
fn generated_yaml_schema_accepts_valid_sample_config() {
    let schema = yaml_schema_value();
    let validator = validator_for(&schema).expect("generated schema should compile");
    let instance = json!({
        "extends": "default",
        "yaml-files": ["*.yaml"],
        "ignore": "vendor/**\ngenerated/**",
        "locale": "en_US.UTF-8",
        "rules": {
            "document-start": "disable",
            "comments": {
                "level": "warning",
                "require-starting-space": true,
                "ignore": ["generated.yaml"]
            },
            "quoted-strings": {
                "required": "only-when-needed",
                "extra-required": ["^cmd$"]
            }
        }
    });

    assert!(
        validator.is_valid(&instance),
        "YAML schema should accept sample config"
    );
}

#[test]
fn generated_yaml_schema_rejects_invalid_known_field_types() {
    let schema = yaml_schema_value();
    let validator = validator_for(&schema).expect("generated schema should compile");
    let instance = json!({
        "yaml-files": "*.yaml",
        "ignore": "vendor/**",
        "ignore-from-file": ".gitignore",
        "rules": {
            "comments": {
                "require-starting-space": "yes"
            }
        }
    });

    assert!(
        !validator.is_valid(&instance),
        "YAML schema should reject invalid field types"
    );
}

#[test]
fn generated_yaml_schema_rejects_toml_only_quoted_strings_option() {
    let schema = yaml_schema_value();
    let validator = validator_for(&schema).expect("generated schema should compile");
    let instance = json!({
        "rules": {
            "quoted-strings": {
                "allow-double-quotes-for-escaping": true
            }
        }
    });

    assert!(
        !validator.is_valid(&instance),
        "YAML schema should reject ryl-only quoted-strings options"
    );
}

#[test]
fn anchors_ban_options_are_boolean_and_toml_only() {
    let toml = validator_for(&schema_value()).unwrap();
    let yaml = validator_for(&yaml_schema_value()).unwrap();
    for option in ["forbid-anchors-and-aliases", "forbid-aliases"] {
        for value in [json!(true), json!(false)] {
            let instance = json!({"rules": {"anchors": {
                option: value
            }}});
            assert!(toml.is_valid(&instance));
            assert!(!yaml.is_valid(&instance));
        }
        assert!(!toml.is_valid(&json!({"rules": {"anchors": {
            option: "true"
        }}})));
        let config = parse_toml_config_str(
            &format!("[lint.rules.anchors]\n{option} = true\n"),
            false,
        )
        .unwrap()
        .unwrap();
        let serialized = toml_config_to_value(&config);
        assert_eq!(
            serialized["lint"]["rules"]["anchors"][option],
            toml::Value::Boolean(true)
        );
    }
}

#[test]
fn generated_yaml_schema_uses_readable_rule_wrapper_names() {
    assert_readable_rule_wrapper_defs(&yaml_schema_value());
}

#[test]
fn generated_yaml_schema_matches_schemastore_snapshot_for_sampled_configs() {
    let local_schema = yaml_schema_value();
    let local_validator =
        validator_for(&local_schema).expect("generated YAML schema should compile");
    let schemastore_schema = schemastore_yamllint_schema();
    let schemastore_validator = validator_for(&schemastore_schema)
        .expect("SchemaStore yamllint snapshot should compile");
    // This is a sampled verdict comparison, not a full semantic-equivalence check,
    // because the two schemas use different but plausibly equivalent structures.
    for SchemaComparisonCase {
        name,
        instance,
        expected,
    } in sampled_yaml_schema_comparison_cases()
    {
        assert_eq!(
            local_validator.is_valid(&instance),
            expected,
            "generated YAML schema drifted on sampled case {name}"
        );
        assert_eq!(
            schemastore_validator.is_valid(&instance),
            expected,
            "SchemaStore yamllint snapshot drifted on sampled case {name}"
        );
    }
}

#[test]
fn cli_print_yaml_config_schema_outputs_generated_schema_without_inputs() {
    assert_eq!(
        printed_schema("--print-yaml-config-schema"),
        yaml_schema_value()
    );
}

#[test]
fn checked_in_toml_schema_matches_generated_schema() {
    assert_eq!(checked_in_schema("ryl.toml.schema.json"), schema_value());
}

#[test]
fn checked_in_yaml_schema_matches_generated_schema() {
    assert_eq!(
        checked_in_schema("ryl.yaml.schema.json"),
        yaml_schema_value()
    );
}

#[test]
fn checked_in_toml_example_validates_against_schema() {
    let schema = checked_in_schema("ryl.toml.schema.json");
    let validator = validator_for(&schema).expect("checked-in schema should compile");
    let instance = toml_to_json(&checked_in_text(".ryl.toml.example"));

    assert!(
        validator.is_valid(&instance),
        "checked-in TOML example should validate against schema"
    );
}

#[test]
fn checked_in_toml_example_covers_all_builtin_rules() {
    let schema = schema_value();
    let rule_properties = properties_for_ref(&schema, "rules")
        .as_object()
        .expect("schema rule properties should be an object");
    let instance = toml_to_json(&checked_in_text(".ryl.toml.example"));
    let configured_rules = instance
        .pointer("/lint/rules")
        .and_then(Value::as_object)
        .expect("example config should contain rules");

    assert_eq!(configured_rules.len(), rule_properties.len() - 1);
    for rule_name in rule_properties.keys().filter(|key| *key != "ALL") {
        assert!(
            configured_rules.contains_key(rule_name),
            "example config should include rule {rule_name}"
        );
    }
}

#[test]
fn typed_toml_parser_reads_project_toml() {
    let parsed = parse_toml_config_str(
        r#"
yaml-files = ["*.yaml"]

[lint.rules]
document-start = "disable"
"#,
        false,
    )
    .expect("typed TOML parse should succeed")
    .expect("project TOML should produce config");

    let value = toml_config_to_value(&parsed);
    let document_start = value
        .get("lint")
        .and_then(|lint| lint.get("rules"))
        .and_then(|rules| rules.get("document-start"))
        .and_then(toml::Value::as_str);

    assert_eq!(document_start, Some("disable"));
}

#[test]
fn typed_toml_parser_accepts_toml_only_quoted_strings_option() {
    let parsed = parse_toml_config_str(
        "[lint.rules.quoted-strings]\nallow-double-quotes-for-escaping = true\nextra-required-flow = ['[?:]']\n",
        false,
    )
    .expect("typed TOML parse should succeed")
    .expect("project TOML should produce config");

    validate_toml_config(&parsed)
        .expect("TOML-only quoted-strings option should validate");
}

#[test]
fn typed_toml_to_value_handles_configs_without_rules() {
    let parsed = parse_toml_config_str("locale = \"en_US.UTF-8\"\n", false)
        .expect("typed TOML parse should succeed")
        .expect("project TOML should produce config");

    let value = toml_config_to_value(&parsed);
    assert_eq!(
        value.get("locale").and_then(toml::Value::as_str),
        Some("en_US.UTF-8")
    );
    assert!(value.get("rules").is_none());
}

#[test]
fn typed_toml_parser_round_trips_unknown_extras_and_custom_rules() {
    for location in ["rules", "lint.rules"] {
        let body = format!(
            r#"
flag = true
stamp = 1979-05-27T07:32:00Z

[extra]
name = "demo"
stamps = [1979-05-27, 07:32:00]

[{location}]
anchors = "disable"

[{location}.custom-rule]
count = 3
stamp = 1979-05-27T07:32:00Z
"#
        );
        let parsed = parse_toml_config_str(&body, false)
            .expect("typed TOML parse should succeed")
            .expect("project TOML should produce config");
        let expected: toml::Value = toml::from_str(&body).expect("valid TOML");
        let value = toml_config_to_value(&parsed);
        assert_eq!(value, expected);
        let rendered = toml::to_string(&value).expect("TOML should render");
        assert_eq!(toml::from_str::<toml::Value>(&rendered).unwrap(), expected);
    }
}

#[test]
fn typed_toml_parser_extracts_tool_ryl_from_pyproject() {
    let parsed = parse_toml_config_str(
        r#"
[project]
name = "demo"
version = "0.1.0"

[tool.ryl]
locale = "it_IT.UTF-8"
"#,
        true,
    )
    .expect("typed pyproject parse should succeed")
    .expect("tool.ryl should be present");

    assert_eq!(parsed.locale.as_deref(), Some("it_IT.UTF-8"));
}

#[test]
fn normalize_toml_config_flattens_top_level_fields_and_rules() {
    let parsed = parse_toml_config_str(
        r#"
ignore = "vendor/**"
files = { yaml = ["*.yaml"] }

[lint]
unfixable = ["comments"]

[lint.rules.comments]
level = "warning"
require-starting-space = true
"#,
        false,
    )
    .expect("typed TOML parse should succeed")
    .expect("project TOML should produce config");

    let normalized = normalize_toml_config(&parsed);

    assert_eq!(
        normalized.ignore_patterns,
        Some(vec!["vendor/**".to_string()])
    );
    assert_eq!(
        normalized.yaml_file_patterns,
        Some(vec!["*.yaml".to_string()])
    );
    assert_eq!(
        normalized
            .fix
            .as_ref()
            .expect("fix should normalize")
            .unfixable
            .len(),
        1
    );
    assert!(normalized.rules.contains_key("comments"));
}

#[test]
fn normalized_config_to_toml_value_skips_yaml_files_when_absent() {
    let value = normalized_config_to_toml_value(&NormalizedConfig {
        ignore_patterns: Some(vec!["vendor/**".to_string()]),
        ..NormalizedConfig::default()
    });

    let table = value.as_table().expect("config should serialize as table");
    assert!(!table.contains_key("yaml-files"));
    assert_eq!(
        table
            .get("exclude")
            .and_then(toml::Value::as_array)
            .expect("exclude should serialize as array")
            .len(),
        1
    );
}

#[test]
fn cache_dir_survives_config_normalization_and_rendering() {
    let source =
        "cache-dir = 'build/cache'\n[lint.rules]\ntrailing-spaces = 'enable'\n";
    let config = ryl::config::YamlLintConfig::from_toml_str(source).unwrap();
    assert!(
        config
            .to_toml_string()
            .contains("cache-dir = \"build/cache\"")
    );
    let typed = parse_toml_config_str(source, false).unwrap().unwrap();
    let normalized = ryl::config_schema::normalize_toml_config(&typed);
    let value = normalized_config_to_toml_value(&normalized);
    assert_eq!(value["cache-dir"].as_str(), Some("build/cache"));
}

#[test]
fn typed_toml_parser_returns_none_for_missing_pyproject_section() {
    let parsed = parse_toml_config_str(
        r#"
[project]
name = "demo"
version = "0.1.0"
"#,
        true,
    )
    .expect("typed pyproject parse should succeed");

    assert!(parsed.is_none());
}

#[test]
fn typed_toml_parser_errors_for_invalid_project_toml() {
    let err = parse_toml_config_str("rules = [", false)
        .expect_err("invalid TOML should error");

    assert!(err.contains("failed to parse config data:"));
}

#[test]
fn typed_toml_parser_errors_for_invalid_pyproject_toml() {
    let err = parse_toml_config_str("[tool.ryl]\nrules = [", true)
        .expect_err("invalid pyproject TOML should error");

    assert!(err.contains("failed to parse config data:"));
}

#[test]
fn empty_project_toml_is_rejected_as_empty() {
    for input in ["", "   \n", "# only a comment\n"] {
        let err = parse_toml_config_str(input, false)
            .expect_err("an empty TOML config configures nothing and must error");
        assert_eq!(
            err, "invalid config: configuration is empty",
            "input={input:?}"
        );
    }
}

#[test]
fn empty_tool_ryl_in_pyproject_is_rejected_as_empty() {
    // A present-but-empty `[tool.ryl]` enables no rules, so it is an error, distinct
    // from an *absent* `[tool.ryl]` (covered below), which lets discovery keep looking.
    let err = parse_toml_config_str("[tool.ryl]\n", true)
        .expect_err("an empty [tool.ryl] table configures nothing and must error");
    assert_eq!(err, "invalid config: configuration is empty");
}

#[test]
fn pyproject_without_tool_ryl_is_not_empty_and_yields_no_config() {
    let parsed = parse_toml_config_str("[project]\nname = 'demo'\n", true)
        .expect("an absent [tool.ryl] is 'unconfigured', not an empty-config error");
    assert!(
        parsed.is_none(),
        "no [tool.ryl] section should produce no config"
    );
}

#[test]
fn typed_toml_validation_rejects_exclude_and_exclude_from_file_together() {
    for config in [
        "exclude = ['vendor/**']\nexclude-from-file = ['.ignore-list']\n",
        "ignore = ['vendor/**']\nignore-from-file = ['.ignore-list']\n",
    ] {
        let parsed = parse_toml_config_str(config, false)
            .expect("typed TOML parse should succeed")
            .expect("project TOML should produce config");
        let err = validate_toml_config(&parsed)
            .expect_err("typed validation should reject conflicting exclude settings");
        assert_eq!(
            err,
            "invalid config: exclude and exclude-from-file keys cannot be used together"
        );
    }
}

#[test]
fn typed_toml_validation_rejects_invalid_key_ordering_regex() {
    let parsed = parse_toml_config_str(
        "[lint.rules.key-ordering]\nignored-keys = ['[']\n",
        false,
    )
    .expect("typed TOML parse should succeed")
    .expect("project TOML should produce config");

    let err = validate_toml_config(&parsed)
        .expect_err("typed validation should reject invalid regex");

    assert!(
        err.contains("invalid config: option \"ignored-keys\" of \"key-ordering\" contains invalid regex '[':"),
        "unexpected message: {err}"
    );
}

#[test]
fn typed_toml_validation_accepts_key_ordering_without_ignored_keys() {
    let parsed =
        parse_toml_config_str("[lint.rules.key-ordering]\nlevel = 'warning'\n", false)
            .expect("typed TOML parse should succeed")
            .expect("project TOML should produce config");

    validate_toml_config(&parsed)
        .expect("typed validation should allow key-ordering without regexes");
}

#[test]
fn typed_toml_validation_accepts_valid_key_ordering_regex() {
    let parsed = parse_toml_config_str(
        "[lint.rules.key-ordering]\nignored-keys = ['^ok$']\n",
        false,
    )
    .expect("typed TOML parse should succeed")
    .expect("project TOML should produce config");

    validate_toml_config(&parsed)
        .expect("typed validation should accept valid key-ordering regexes");
}

#[test]
fn typed_toml_validation_rejects_quoted_strings_conflicts() {
    let parsed = parse_toml_config_str(
        "[lint.rules.quoted-strings]\nextra-required = ['^http']\n",
        false,
    )
    .expect("typed TOML parse should succeed")
    .expect("project TOML should produce config");

    let err = validate_toml_config(&parsed).expect_err(
        "typed validation should reject conflicting quoted-strings options",
    );

    assert_eq!(
        err,
        "invalid config: quoted-strings: cannot use both \"required: true\" and \"extra-required\""
    );
}

#[test]
fn typed_toml_validation_rejects_required_true_with_extra_allowed() {
    let parsed = parse_toml_config_str(
        "[lint.rules.quoted-strings]\nrequired = true\nextra-allowed = ['^http']\n",
        false,
    )
    .expect("typed TOML parse should succeed")
    .expect("project TOML should produce config");

    let err = validate_toml_config(&parsed)
        .expect_err("typed validation should reject required true with extra-allowed");

    assert_eq!(
        err,
        "invalid config: quoted-strings: cannot use both \"required: true\" and \"extra-allowed\""
    );
}

#[test]
fn typed_toml_validation_rejects_required_false_with_extra_allowed() {
    let parsed = parse_toml_config_str(
        "[lint.rules.quoted-strings]\nrequired = false\nextra-allowed = ['^http']\n",
        false,
    )
    .expect("typed TOML parse should succeed")
    .expect("project TOML should produce config");

    let err = validate_toml_config(&parsed)
        .expect_err("typed validation should reject required false with extra-allowed");

    assert_eq!(
        err,
        "invalid config: quoted-strings: cannot use both \"required: false\" and \"extra-allowed\""
    );
}

#[test]
fn typed_toml_validation_rejects_invalid_quoted_strings_regex() {
    let parsed = parse_toml_config_str(
        "[lint.rules.quoted-strings]\nrequired = false\nextra-required = ['[']\n",
        false,
    )
    .expect("typed TOML parse should succeed")
    .expect("project TOML should produce config");

    let err = validate_toml_config(&parsed)
        .expect_err("typed validation should reject invalid quoted-strings regex");

    assert!(
        err.starts_with(
            "invalid config: regex \"[\" in option \"extra-required\" of \"quoted-strings\" is invalid:"
        ),
        "unexpected message: {err}"
    );
}

#[test]
fn typed_toml_validation_rejects_invalid_extra_allowed_regex() {
    let parsed = parse_toml_config_str(
        "[lint.rules.quoted-strings]\nrequired = 'only-when-needed'\nextra-allowed = ['[']\n",
        false,
    )
    .expect("typed TOML parse should succeed")
    .expect("project TOML should produce config");

    let err = validate_toml_config(&parsed)
        .expect_err("typed validation should reject invalid extra-allowed regex");

    assert!(
        err.starts_with(
            "invalid config: regex \"[\" in option \"extra-allowed\" of \"quoted-strings\" is invalid:"
        ),
        "unexpected message: {err}"
    );
}

#[test]
fn typed_toml_validation_accepts_only_when_needed_without_regex_lists() {
    let parsed = parse_toml_config_str(
        "[lint.rules.quoted-strings]\nrequired = 'only-when-needed'\n",
        false,
    )
    .expect("typed TOML parse should succeed")
    .expect("project TOML should produce config");

    validate_toml_config(&parsed).expect(
        "typed validation should allow only-when-needed without extra regex lists",
    );
}

#[test]
fn typed_toml_validation_accepts_valid_extra_allowed_regex() {
    let parsed = parse_toml_config_str(
        "[lint.rules.quoted-strings]\nrequired = 'only-when-needed'\nextra-allowed = ['^cmd$']\n",
        false,
    )
    .expect("typed TOML parse should succeed")
    .expect("project TOML should produce config");

    validate_toml_config(&parsed)
        .expect("typed validation should allow valid extra-allowed regexes");
}

#[test]
fn normalize_toml_config_preserves_quoted_strings_in_fixable() {
    let parsed = parse_toml_config_str(
        "[lint]\nfixable = [\"quoted-strings\"]\n\n[lint.rules.quoted-strings]\nquote-type = 'single'\nrequired = 'only-when-needed'\n",
        false,
    )
    .expect("typed TOML parse should succeed")
    .expect("project TOML should produce config");

    let normalized = normalize_toml_config(&parsed);
    let fix = normalized.fix.expect("fix should normalize");
    assert_eq!(fix.fixable.len(), 1);
    assert_matches!(fix.fixable[0], SelQuotedStrings, "expected QuotedStrings");
}

#[test]
fn every_rule_round_trips_through_toml_serialization() {
    let body: String = std::iter::once("[lint.rules]\n".to_string())
        .chain(
            ryl::rules::ALL_RULE_IDS
                .iter()
                .map(|id| format!("{id} = \"enable\"\n")),
        )
        .collect();
    let parsed = parse_toml_config_str(&body, false)
        .expect("typed TOML parse should succeed")
        .expect("config enabling every rule should produce a config");
    let value = toml_config_to_value(&parsed);
    let rules = value
        .get("lint")
        .and_then(|lint| lint.get("rules"))
        .and_then(|rules| rules.as_table())
        .expect("serialized config should have a rules table");
    let mut dropped: Vec<&str> = ryl::rules::ALL_RULE_IDS
        .iter()
        .copied()
        .filter(|id| !rules.contains_key(*id))
        .collect();
    dropped.sort_unstable();
    assert!(
        dropped.is_empty(),
        "rules dropped from rules_table_to_value serialization: {dropped:?}"
    );
}

#[test]
fn toml_schema_root_rejects_unknown_top_level_keys() {
    // The CLI rejects unrecognised top-level TOML keys (validate_toml_config); the
    // published schema must agree so editors flag the same typos rather than accepting a
    // key the CLI then errors on.
    let schema = schema_value();
    assert_eq!(
        schema.get("additionalProperties"),
        Some(&json!(false)),
        "TOML schema root must forbid unknown top-level keys"
    );

    let validator = validator_for(&schema).expect("generated schema should compile");
    let unknown =
        json!({ "preset": "relaxed", "rules": { "document-start": "enable" } });
    assert!(
        !validator.is_valid(&unknown),
        "schema should reject an unknown top-level key like `preset`"
    );
    let valid = json!({ "rules": { "document-start": "enable" } });
    assert!(
        validator.is_valid(&valid),
        "a config using only known top-level keys should pass"
    );
}

#[test]
fn yaml_config_rejects_every_toml_only_key() {
    let cases = [
        ("fix", "fix:\n  fixable: [comments]\n"),
        ("markdown", "markdown:\n  fenced: true\n"),
        ("output", "output:\n  format: parsable\n"),
        (
            "per-file-ignores",
            "per-file-ignores:\n  \"*.yaml\": [comments]\n",
        ),
        (
            "per-line-ignores",
            "per-line-ignores:\n  - regex: \"a\"\n    rules: [comments]\n",
        ),
        ("rules.ALL", "rules:\n  ALL: enable\n"),
    ];

    for (key, data) in cases {
        let err = ryl::config::discover_config(
            &[],
            &ryl::config::Overrides {
                config_file: None,
                config_data: Some(data.to_string()),
            },
        )
        .expect_err(&format!("yaml config should reject `{key}`"));

        assert_eq!(
            err,
            format!("invalid config: {key} is only supported in TOML configuration"),
            "`{key}` in a yamllint-style YAML config must name itself in the error"
        );
    }
}

#[test]
fn yaml_config_rejecting_files_points_at_the_yaml_spelling() {
    let err = ryl::config::discover_config(
        &[],
        &ryl::config::Overrides {
            config_file: None,
            config_data: Some("files:\n  yaml: [\"*.yaml\"]\n".to_string()),
        },
    )
    .expect_err("yaml config should reject the TOML `files` table");

    assert_eq!(
        err,
        "invalid config: `files` is not valid in yamllint-compatible YAML config; \
         use `yaml-files` instead",
        "`files` has a YAML spelling, so the error must name it rather than sending \
         the reader to TOML"
    );
}

#[test]
fn rule_list_typos_name_the_valid_selectors() {
    for config in [
        "[lint.per-file-ignores]\n\"a.yaml\" = [\"truthyy\"]\n",
        "[[lint.per-line-ignores]]\npath = \"a.yaml\"\nrules = [\"truthyy\"]\n",
    ] {
        let err = parse_toml_config_str(config, false).unwrap_err();
        assert!(err.contains("expected one of `ALL`, `anchors`"), "{err}");
    }
}

#[test]
fn deprecated_toml_keys_table_is_pinned() {
    let rows: Vec<_> = DEPRECATED_TOML_KEYS
        .iter()
        .map(|key| {
            (
                key.key,
                key.replacement,
                key.deprecated_since,
                key.removed_in,
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("rules", "lint.rules", "0.25.0", None),
            ("fix.fixable", "lint.fixable", "0.25.0", None),
            ("fix.unfixable", "lint.unfixable", "0.25.0", None),
            ("per-file-ignores", "lint.per-file-ignores", "0.25.0", None),
            ("per-line-ignores", "lint.per-line-ignores", "0.25.0", None),
            ("ignore", "exclude", "0.25.0", None),
            ("ignore-from-file", "exclude-from-file", "0.25.0", None),
        ]
    );
}

#[test]
fn deprecated_keys_follow_table_order_and_flag_overridden_ones() {
    let parsed = parse_toml_config_str(
        "ignore = []\nignore-from-file = 'a'\nexclude-from-file = 'b'\n[rules]\n[fix]\n\
         unfixable = []\n[lint]\nunfixable = []\n[per-file-ignores]\n",
        false,
    )
    .unwrap()
    .unwrap();
    let found: Vec<_> = parsed
        .deprecated_keys()
        .iter()
        .map(|used| (used.key.key, used.overridden))
        .collect();
    assert_eq!(
        found,
        [
            ("rules", false),
            ("fix.unfixable", true),
            ("per-file-ignores", false),
            ("ignore", false),
            ("ignore-from-file", true),
        ]
    );
    let dumped = toml_config_to_value(&parsed);
    assert!(
        dumped.get("rules").is_some(),
        "the typed dump keeps the legacy key"
    );
    assert!(
        dumped
            .get("lint")
            .and_then(|lint| lint.get("rules"))
            .is_none()
    );
    let nested = toml_config_to_value(&parsed.to_nested());
    assert!(nested.get("rules").is_none() && nested.get("fix").is_none());
    assert!(nested.get("ignore").is_none() && nested.get("ignore-from-file").is_none());
    assert_eq!(
        nested
            .get("exclude-from-file")
            .and_then(toml::Value::as_str),
        Some("b")
    );
    assert!(parsed.to_nested().deprecated_keys().is_empty());
}
