use std::path::Path;

use ryl::config::YamlLintConfig;
use ryl::lint::lint_str;
use ryl::rules::empty_values::{self, Config, Violation};

fn resolve_config(data: &str) -> Config {
    let cfg = YamlLintConfig::from_yaml_str(data).unwrap();
    empty_values::Config::resolve(&cfg)
}

#[test]
fn reports_block_mapping_empty_value() {
    let yaml = "block:\n  missing:\n";
    let cfg = resolve_config("rules:\n  empty-values: enable\n");
    let hits = empty_values::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 2,
            column: 11,
            message: "empty value in block mapping".to_string(),
        }]
    );
}

#[test]
fn reports_flow_mapping_empty_value() {
    let yaml = "root: { key: }\n";
    let cfg = resolve_config("rules:\n  empty-values: enable\n");
    let hits = empty_values::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 1,
            column: 13,
            message: "empty value in flow mapping".to_string(),
        }]
    );
}

#[test]
fn implicit_flow_mapping_retains_block_mapping_behavior() {
    let yaml = "[missing: ]\n";
    let cfg = resolve_config("rules:\n  empty-values: enable\n");
    let hits = empty_values::check(yaml, &cfg);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].message, "empty value in block mapping");

    let cfg = resolve_config(
        "rules:\n  empty-values:\n    forbid-in-block-mappings: false\n",
    );
    assert!(empty_values::check(yaml, &cfg).is_empty());
}

#[test]
fn reports_block_sequence_empty_value() {
    let yaml = "-\n";
    let cfg = resolve_config("rules:\n  empty-values: enable\n");
    let hits = empty_values::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 1,
            column: 2,
            message: "empty value in block sequence".to_string(),
        }]
    );
}

#[test]
fn respects_block_sequence_flag() {
    let yaml = "-\n";
    let cfg = resolve_config(
        "rules:\n  empty-values:\n    forbid-in-block-sequences: false\n",
    );
    let hits = empty_values::check(yaml, &cfg);
    assert!(hits.is_empty());
}

#[test]
fn respects_flow_mapping_flag() {
    let yaml = "root: { key: }\n";
    let cfg =
        resolve_config("rules:\n  empty-values:\n    forbid-in-flow-mappings: false\n");
    let hits = empty_values::check(yaml, &cfg);
    assert!(hits.is_empty());
}

#[test]
fn respects_block_mapping_flag() {
    let yaml = "key:\n";
    let cfg = resolve_config(
        "rules:\n  empty-values:\n    forbid-in-block-mappings: false\n",
    );
    let hits = empty_values::check(yaml, &cfg);
    assert!(hits.is_empty());
}

#[test]
fn ignores_flow_sequences() {
    let yaml = "seq: [ value ]\n";
    let cfg = resolve_config("rules:\n  empty-values: enable\n");
    let hits = empty_values::check(yaml, &cfg);
    assert!(hits.is_empty());
}

#[test]
fn ignores_empty_nodes_outside_mappings_and_block_sequences() {
    let cfg = resolve_config("rules:\n  empty-values: enable\n");
    for yaml in ["---\n---\na: 1\n", "[!!str , a]\n"] {
        assert_eq!(empty_values::check(yaml, &cfg), [], "{yaml}");
    }
}

#[test]
fn handles_alias_nodes() {
    let yaml = "anchors:\n  value: &id 1\nusage:\n  alias: *id\n";
    let cfg = resolve_config("rules:\n  empty-values: enable\n");
    let hits = empty_values::check(yaml, &cfg);
    assert!(hits.is_empty());
}

#[test]
fn reports_tagged_empty_value_at_eof_in_bounds() {
    // `a: !!str` is a tagged but empty value with no trailing newline, so the report
    // must land on the only real line (found by the property-check fuzzer once it
    // began synthesizing tags). The column follows the untagged `a:` convention of
    // pointing where the value would go, here past the tag.
    let yaml = "a: !!str";
    let cfg = resolve_config("rules:\n  empty-values: enable\n");
    let hits = empty_values::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 1,
            column: 9,
            message: "empty value in block mapping".to_string(),
        }]
    );
}

#[test]
fn skips_the_values_inside_an_unquoted_template() {
    let cfg = resolve_config("rules:\n  empty-values: enable\n");
    for (yaml, expected) in [
        ("é: {{ a }}\n", &[][..]),
        ("a: {{ [b, c] }}\n", &[]),
        ("- {{ pin('é', max='x') }}\n", &[]),
        ("{{ a }}: 1\n", &[]),
        ("{{ a }}:\n", &[(1, 9)]),
        ("a: [{{ b }}, {c}]\n", &[(1, 17)]),
        ("a: {{ b: }}\n", &[(1, 9), (1, 12)]),
        ("a: {{ b }, c}\n", &[(1, 10), (1, 11), (1, 14)]),
        ("a: {{ b }, c}\nd: 1\n", &[(1, 10), (1, 11), (1, 14)]),
        (
            "- {{ b }, c}\n-\n- {{ d }}\n",
            &[(1, 9), (1, 10), (1, 13), (2, 2)],
        ),
        ("a: [{{ b }}: , c]\n", &[(1, 13)]),
        ("x: {{{ k1 }}: v1, k2: , k3: }\n", &[(1, 22), (1, 28)]),
        ("x: {{{ k }}: {{ v }}}\n", &[]),
        ("x: {{{ a }}}\n", &[]),
        ("x: {{{ a }}, b}\n", &[(1, 13), (1, 16)]),
    ] {
        let found: Vec<_> = empty_values::check(yaml, &cfg)
            .iter()
            .map(|hit| (hit.line, hit.column))
            .collect();
        assert_eq!(found, expected, "{yaml:?}");
    }
}

#[test]
fn accepts_a_block_scalar_without_content() {
    let cfg = resolve_config("rules:\n  empty-values: enable\n");
    for yaml in [
        "a: |\nb: 1\n",
        "a: >-\n",
        "a: |  # note\n\nb: 1\n",
        "a: &x !!str |\nb: 1\n",
        "- |\n- a\n",
        "? a\n: |\nb: 1\n",
    ] {
        assert_eq!(empty_values::check(yaml, &cfg), [], "{yaml:?}");
    }
}

const KEYS_ONLY: &str = "[lint.rules.empty-values]
forbid-in-block-mappings = false
forbid-in-flow-mappings = false
forbid-in-block-sequences = false
forbid-empty-keys = true
";

fn empty_keys(config: &str, yaml: &str) -> Vec<(usize, usize)> {
    let cfg = YamlLintConfig::from_toml_str(config).unwrap();
    lint_str(yaml, Path::new("in.yaml"), &cfg, Path::new("."))
        .into_iter()
        .map(|hit| {
            assert_eq!(hit.message, "empty key in mapping", "{yaml:?}");
            (hit.line, hit.column)
        })
        .collect()
}

#[test]
fn reports_each_form_of_empty_key_where_the_key_would_be() {
    for (yaml, expected) in [
        (": value\n", vec![(1, 1)]),
        ("flow: {: value}\n", vec![(1, 8)]),
        ("[a, : value]\n", vec![(1, 5)]),
        ("!!str : tag only\n", vec![(1, 1)]),
        ("&a : anchor only\n", vec![(1, 1)]),
        ("&a !!str : both\n", vec![(1, 1)]),
        ("{a: 1, !!str : v, &a : w}\n", vec![(1, 8), (1, 19)]),
        ("?\n: value\n", vec![(1, 1)]),
        ("? # comment\n\n: value\n", vec![(1, 1)]),
        ("? !!str\n: value\n", vec![(1, 1)]),
        ("{? , a: b}\n", vec![(1, 2)]),
        ("[? : value]\n", vec![(1, 2)]),
        ("? : nested\n", vec![(1, 3)]),
    ] {
        assert_eq!(empty_keys(KEYS_ONLY, yaml), expected, "{yaml:?}");
    }
}

#[test]
fn accepts_written_alias_and_collection_keys() {
    for yaml in [
        "\"\": v\n'': w\n",
        "!!str \"\": v\n",
        "~: v\nnull: w\n",
        "a: &x b\n*x : v\n",
        "? |\n: v\n",
        "? - a\n: v\n",
        "? {a: b}\n: v\n",
        "? a\n",
        "a:\n",
    ] {
        assert_eq!(empty_keys(KEYS_ONLY, yaml), [], "{yaml:?}");
    }
}

#[test]
fn places_an_empty_key_beside_other_nodes_and_documents() {
    for (yaml, expected) in [
        ("a: 1\n?\n---\nx\n", vec![(2, 1)]),
        ("a: 1\n---\n: b\n...\n---\n?", vec![(3, 1), (6, 1)]),
        ("a:\n?\n?\nb:\n  : c\n", vec![(2, 1), (3, 1), (5, 3)]),
        ("&m\n&k : v\n", vec![(2, 1)]),
        ("a: !!str x\n: &b y\n", vec![(2, 1)]),
        ("- : v\n- a: |\n    x\n  : w\n", vec![(1, 3), (4, 3)]),
        ("é: {世: 1, : v}\r\n: é\r\n", vec![(1, 11), (2, 1)]),
        ("\u{feff}: v\n", vec![(1, 1)]),
        ("\u{feff}?\n", vec![(1, 1)]),
    ] {
        assert_eq!(empty_keys(KEYS_ONLY, yaml), expected, "{yaml:?}");
    }
}

#[test]
fn leaves_empty_keys_alone_unless_the_option_is_set() {
    for config in [
        "[lint.rules]\nempty-values = \"enable\"\n",
        "[lint.rules.empty-values]\nforbid-empty-keys = false\n",
    ] {
        assert_eq!(empty_keys(config, ": v\n!!str : w\n"), [], "{config}");
    }
}
