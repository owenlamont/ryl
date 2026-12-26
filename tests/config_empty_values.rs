use ryl::config::YamlLintConfig;

#[test]
fn error_on_non_bool_block_mapping_option() {
    let err = YamlLintConfig::from_yaml_str(
        "rules:\n  empty-values:\n    forbid-in-block-mappings: 1\n",
    )
    .unwrap_err();
    assert!(err.contains("invalid config:"), "{err}");
    assert!(err.contains("rules.empty-values"), "{err}");
}

#[test]
fn error_on_unknown_option() {
    let err = YamlLintConfig::from_yaml_str(
        "rules:\n  empty-values:\n    unsupported: true\n",
    )
    .unwrap_err();
    assert!(err.contains("invalid config:"), "{err}");
    assert!(err.contains("rules.empty-values"), "{err}");
}

#[test]
fn error_on_non_string_option_key() {
    let err = YamlLintConfig::from_yaml_str("rules:\n  empty-values:\n    1: true\n")
        .unwrap_err();
    assert!(err.contains("cannot convert non-string TOML key"), "{err}");
}

#[test]
fn error_on_forbid_empty_keys_in_yaml_config() {
    let err = YamlLintConfig::from_yaml_str(
        "rules:\n  empty-values:\n    forbid-empty-keys: true\n",
    )
    .unwrap_err();
    assert!(err.contains("unknown field `forbid-empty-keys`"), "{err}");
    assert!(err.contains("rules.empty-values"), "{err}");
}
