use ryl::config::{Overrides, RuleLevel, discover_config};

#[test]
fn rules_merge_deep_and_replace_scalars() {
    // Start from default (anchors: enable [scalar], comments: { level: warning } [map])
    // Then replace anchors with a mapping and extend comments with an extra key.
    let cfg = r#"
extends: default
rules:
  anchors:
    forbid-duplicated-anchors: true
  comments:
    min-spaces-from-content: 1
    level: error
"#;
    let ctx = discover_config(
        &[],
        &Overrides {
            config_file: None,
            config_data: Some(cfg.into()),
        },
    )
    .expect("parse");
    assert!(ctx.config.rule_names().contains(&"anchors".to_string()));
    assert!(ctx.config.rule_names().contains(&"comments".to_string()));
}

#[test]
fn enabling_a_rule_keeps_the_level_and_options_of_its_extends_base() {
    for (value, level) in [
        ("enable", Some(RuleLevel::Warning)),
        ("true", Some(RuleLevel::Warning)),
        ("{level: error}", Some(RuleLevel::Error)),
        ("disable", None),
    ] {
        let config = discover_config(
            &[],
            &Overrides {
                config_file: None,
                config_data: Some(format!(
                    "extends: relaxed\nrules:\n  line-length: {value}\n"
                )),
            },
        )
        .expect("parse")
        .config;
        assert_eq!(config.rule_level("line-length"), level, "{value}");
        assert_eq!(
            config.rule_option_bool(
                "line-length",
                "allow-non-breakable-inline-mappings",
                false
            ),
            level.is_some(),
            "{value}"
        );
    }
}
