//! Property tests for **configuration parsing** robustness.
//!
//! Two config-path defects a property test guards against: a panic on an empty
//! config (`docs[0]`) and an out-of-memory on a billion-laughs config. This suite
//! generates randomized configs, mixing valid settings with hostile ones (invalid
//! regexes, ill-typed and out-of-range scalars, bogus locales), renders them to
//! both YAML and TOML, and asserts the oracle-free invariant that the whole
//! pipeline **errors or succeeds but never panics**:
//!
//! - YAML configs are parsed with [`YamlLintConfig::from_yaml_str`] and, when they
//!   parse, used to lint sample documents. Config validation rejects hostile option
//!   values (invalid regexes, wrong types) before a rule's `resolve()` runs, so the
//!   `.expect()` calls in `key-ordering`/`quoted-strings` `resolve()` are not
//!   reachable from a config that parses; the value here is the guard against a
//!   future *validation gap*: were one introduced, a generated config would carry a
//!   bad value into `resolve()` and panic the property.
//! - TOML configs are pushed through `parse -> validate -> normalize`, the
//!   TOML-specific surface. This includes generated `[[per-line-ignores]]` entries
//!   (TOML-only), with hostile regex/glob/rules values to exercise
//!   `validate_per_line_ignores`, plus `[rules] ALL`, `[per-file-ignores]` and
//!   `key-ordering` `orders`; a TOML config that validates is then loaded from a file
//!   (which compiles its globs and paths) and linted with like a YAML one.
//!
//! - Each TOML config is rendered in both the deprecated top-level shape and the
//!   nested `[lint]` shape, which must load to the same effective config (or both
//!   fail), with only the deprecated shape reporting deprecated keys.
//!
//! Deterministic siblings pin the empty-config, invalid-regex, billion-laughs, and
//! valid-config cases so the random invariant cannot pass vacuously if the generator
//! drifts.

#[path = "property_config/strategy.rs"]
mod strategy;

use crate::common;

use std::path::Path;

use proptest::prelude::*;
use ryl::config::{Overrides, YamlLintConfig, discover_config_with};
use ryl::config_schema::TomlConfig;
use ryl::config_schema::{
    normalize_toml_config, parse_toml_config_str, toml_config_to_value,
    validate_toml_config,
};
use ryl::lint::lint_str;

use strategy::{arb_config, arb_glob, render_toml, render_yaml};

/// Documents crafted to trigger the rules whose `resolve()` compiles config
/// regexes or reads typed options, so a hostile option value reaches the rule.
const SAMPLE_DOCS: &[&str] = &[
    "b: 1\na: 2\n",
    "name: value\nok_key: 'x'\n",
    "list: [1,2 ,3]\n",
    "flag: yes\n",
    "base: &base {key: value}\ncopy: *base\nmerged:\n  <<: *base\n",
];

fn lint_with(yaml_config: &str) -> Option<YamlLintConfig> {
    let cfg = YamlLintConfig::from_yaml_str(yaml_config).ok()?;
    for doc in SAMPLE_DOCS {
        // Panics here (e.g. a rule's resolve() `.expect()`) fail the property.
        let _ = lint_str(doc, Path::new("in.yaml"), &cfg, Path::new("."));
    }
    Some(cfg)
}

fn parse_toml_without_panicking(toml_config: &str) {
    if let Ok(Some(typed)) = parse_toml_config_str(toml_config, false)
        && validate_toml_config(&typed).is_ok()
    {
        assert_eq!(
            toml_config_to_value(&typed),
            toml::from_str::<toml::Value>(toml_config).unwrap()
        );
        let _ = normalize_toml_config(&typed);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".ryl.toml");
        std::fs::write(dir.path().join("schema.json"), r#"{"type":"object"}"#).unwrap();
        std::fs::write(&file, toml_config).unwrap();
        let overrides = Overrides {
            config_file: Some(file),
            config_data: None,
        };
        let env = crate::common::fake_env::FakeEnv::new()
            .with_cwd(dir.path())
            .with_file(overrides.config_file.as_ref().unwrap(), toml_config)
            .with_var("RYL_OFFLINE", "1");
        if let Ok(ctx) = discover_config_with(&[], &overrides, &env) {
            let cfg = ctx.config;
            for doc in SAMPLE_DOCS {
                let _ = lint_str(doc, Path::new("in.yaml"), &cfg, Path::new("."));
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 256,
        failure_persistence: crate::property::failure_persistence!("property_config"),
        ..ProptestConfig::default()
    })]

    #[test]
    fn config_parsing_and_linting_never_panics(model in arb_config()) {
        lint_with(&render_yaml(&model));
        parse_toml_without_panicking(&render_toml(&model, "lint."));
    }

    #[test]
    fn path_globs_load_or_are_refused(glob in arb_glob()) {
        let config = format!(
            "[lint.rules]\ntruthy = 'enable'\n[lint.per-file-ignores]\n'{glob}' = ['ALL']\n"
        );
        parse_toml_without_panicking(&config);
    }

    #[test]
    fn legacy_and_nested_toml_shapes_load_identically(model in arb_config()) {
        let legacy = render_toml(&model, "");
        let nested = render_toml(&model, "lint.");
        let effective = |text: &str| {
            YamlLintConfig::from_toml_str(text).map(|cfg| cfg.to_toml_string())
        };
        prop_assert_eq!(effective(&legacy).ok(), effective(&nested).ok());
        let deprecated = |text: &str| {
            parse_toml_config_str(text, false)
                .ok()
                .flatten()
                .map(|cfg: TomlConfig| cfg.deprecated_keys().len())
        };
        prop_assert_eq!(deprecated(&nested).unwrap_or(0), 0);
        if let Some(count) = deprecated(&legacy) {
            prop_assert!(count > 0, "the legacy shape always sets `rules`");
        }
    }

    #[test]
    fn case_insensitive_config_paths_have_identical_effect(
        folder in "[a-z]{1,12}", filename in "[a-z]{1,12}", negated in any::<bool>(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let env = common::fake_env::FakeEnv::new().with_cwd(dir.path())
            .with_case_insensitive_paths(true);
        let prefix = if negated { "!" } else { "" };
        let config = format!(
            "exclude = ['{folder}/skip/**']\n[files]\nyaml = ['{folder}/**/*.yaml']\n\
             [lint.rules.truthy]\nignore = ['{folder}/rule/**']\n\
             [lint.per-file-ignores]\n'{prefix}{folder}/ignored/**' = ['truthy']\n"
        );
        let ctx = discover_config_with(&[], &Overrides {
            config_data: Some(config), config_file: None,
        }, &env).unwrap();
        for subdir in ["keep", "skip", "rule", "ignored"] {
            let path = dir.path().join(format!("{folder}/{subdir}/{filename}.yaml"));
            let alias = std::path::PathBuf::from(path.to_string_lossy().to_ascii_uppercase());
            prop_assert_eq!(ctx.config.source_kind(&path, &ctx.base_dir).unwrap(),
                ctx.config.source_kind(&alias, &ctx.base_dir).unwrap());
            prop_assert_eq!(ctx.config.is_file_ignored(&path, &ctx.base_dir),
                ctx.config.is_file_ignored(&alias, &ctx.base_dir));
            prop_assert_eq!(lint_str("a: yes\n", &path, &ctx.config, &ctx.base_dir),
                lint_str("a: yes\n", &alias, &ctx.config, &ctx.base_dir));
        }
    }
}

#[test]
fn empty_yaml_config_errors_without_panicking() {
    assert!(
        YamlLintConfig::from_yaml_str("").is_err(),
        "an empty YAML config is not a mapping and must error"
    );
}

#[test]
fn empty_toml_config_errors_without_panicking() {
    assert!(
        parse_toml_config_str("", false).is_err(),
        "an empty TOML config configures nothing and must error"
    );
}

#[test]
fn invalid_regex_config_errors_without_panicking() {
    let yaml = "rules:\n  key-ordering:\n    level: error\n    ignored-keys: [\"(\"]\n";
    assert!(
        YamlLintConfig::from_yaml_str(yaml).is_err(),
        "an invalid regex must be rejected at parse time, not panic in resolve()"
    );
}

#[test]
fn billion_laughs_config_errors_without_panicking() {
    let mut yaml = String::from("a0: &a0 \"x\"\n");
    for level in 1..=9 {
        let refs = vec![format!("*a{}", level - 1); 9].join(",");
        yaml.push_str(&format!("a{level}: &a{level} [{refs}]\n"));
    }
    yaml.push_str(&format!("boom: [{}]\n", ["*a9"; 9].join(",")));
    assert!(
        YamlLintConfig::from_yaml_str(&yaml).is_err(),
        "alias expansion must be capped and reported, not exhaust memory"
    );
}

#[test]
fn per_line_ignores_config_is_handled_without_panicking() {
    // Valid entry (regex + path + rules incl. ALL): parses, validates, normalizes.
    parse_toml_without_panicking(
        "[rules]\ncomments = \"enable\"\n\n[[per-line-ignores]]\nregex = \"^ok$\"\n\
         path = \"*.yaml\"\nrules = [\"comments\", \"ALL\"]\n",
    );
    // Invalid entries must be rejected by validation (not panic): a bad regex, a bad
    // glob, neither regex nor path, and an empty rules list.
    for bad in [
        "[[per-line-ignores]]\nregex = \"(\"\nrules = [\"comments\"]\n",
        "[[per-line-ignores]]\npath = \"[\"\nrules = [\"comments\"]\n",
        "[[per-line-ignores]]\nrules = [\"comments\"]\n",
        "[[per-line-ignores]]\nregex = \"^ok$\"\nrules = []\n",
    ] {
        let typed = parse_toml_config_str(bad, false)
            .expect("parses into the typed model")
            .expect("standalone config is present");
        assert!(
            validate_toml_config(&typed).is_err(),
            "invalid per-line-ignores entry must be rejected: {bad}"
        );
    }
}

#[test]
fn toml_all_switch_is_handled_without_panicking() {
    for config in [
        "[rules]\nALL = \"enable\"\n[per-file-ignores]\n\"*.yaml\" = [\"ALL\"]\n",
        "[rules]\nALL = \"disable\"\ntruthy = \"enable\"\n",
    ] {
        assert!(YamlLintConfig::from_toml_str(config).is_ok(), "{config}");
        parse_toml_without_panicking(config);
    }
}

#[test]
fn rich_valid_config_lints_without_panicking() {
    let yaml = "ignore:\n  - \"vendor/**\"\nlocale: \"en_US.UTF-8\"\nrules:\n  \
                key-ordering:\n    level: error\n    ignored-keys: [\"^ok$\"]\n  \
                quoted-strings:\n    required: false\n  trailing-spaces: enable\n";
    let cfg = lint_with(yaml);
    assert!(
        cfg.is_some(),
        "a well-formed config must parse and lint cleanly"
    );
}
