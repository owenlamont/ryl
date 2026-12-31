use ryl::config::YamlLintConfig;
use ryl::rules::indentation::{
    self, Config, IndentSequencesSetting, SpacesSetting, Violation,
};

fn config(
    spaces: SpacesSetting,
    indent_sequences: IndentSequencesSetting,
    multi: bool,
) -> Config {
    Config::new(spaces, indent_sequences, multi)
}

fn parse_config(yaml: &str) -> Config {
    let cfg = YamlLintConfig::from_yaml_str(yaml).expect("config should parse");
    Config::resolve(&cfg)
}

#[test]
fn detects_unindented_sequence_in_mapping() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "root:\n- item\n";
    let hits = indentation::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 2,
            column: 1,
            message: "wrong indentation: expected 2 but found 0".to_string(),
        }]
    );
}

#[test]
fn allows_unindented_sequence_when_disabled() {
    let cfg = config(
        SpacesSetting::Fixed(2),
        IndentSequencesSetting::False,
        false,
    );
    let yaml = "root:\n- item\n";
    let hits = indentation::check(yaml, &cfg);
    assert!(hits.is_empty());
}

#[test]
fn detects_indented_sequence_when_disabled() {
    let cfg = config(
        SpacesSetting::Fixed(2),
        IndentSequencesSetting::False,
        false,
    );
    let yaml = "root:\n  - item\n";
    let hits = indentation::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 2,
            column: 3,
            message: "wrong indentation: expected 0 but found 2".to_string(),
        }]
    );
}

#[test]
fn detects_over_indented_sequence_when_required() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "root:\n      - item\n";
    let hits = indentation::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 2,
            column: 7,
            message: "wrong indentation: expected 2 but found 6".to_string(),
        }]
    );
}

#[test]
fn enforces_consistent_spacing() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "root:\n   child: value\n";
    let hits = indentation::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 2,
            column: 4,
            message: "wrong indentation: expected 2 but found 3".to_string(),
        }]
    );
}

#[test]
fn checks_multiline_strings_when_enabled() {
    let cfg = config(SpacesSetting::Fixed(4), IndentSequencesSetting::True, true);
    let yaml = "quote: |\n    good\n     bad\n";
    let hits = indentation::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 3,
            column: 6,
            message: "wrong indentation: expected 4 but found 5".to_string(),
        }]
    );
}

#[test]
fn multiline_strings_ignored_when_disabled() {
    let cfg = config(SpacesSetting::Fixed(4), IndentSequencesSetting::True, false);
    let yaml = "quote: |\n    good\n     bad\n";
    let hits = indentation::check(yaml, &cfg);
    assert!(hits.is_empty());
}

#[test]
fn folded_multiline_reports_violation() {
    let cfg = config(SpacesSetting::Fixed(4), IndentSequencesSetting::True, true);
    let yaml = "quote: >\n    good\n     bad\n";
    let hits = indentation::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 3,
            column: 6,
            message: "wrong indentation: expected 4 but found 5".to_string(),
        }]
    );
}

#[test]
fn consistent_spaces_detects_violation() {
    let cfg = config(
        SpacesSetting::Consistent,
        IndentSequencesSetting::True,
        false,
    );
    let yaml = "root:\n  child:\n    grand: 1\n  other:\n      bad: 2\n";
    let hits = indentation::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 5,
            column: 7,
            message: "wrong indentation: expected 4 but found 6".to_string(),
        }]
    );
}

#[test]
fn multiline_resets_context_after_block() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, true);
    let yaml = "quote: |\n  text\nnext: value\n";
    let hits = indentation::check(yaml, &cfg);
    assert!(hits.is_empty());
}

#[test]
fn indent_sequences_consistent_detects_mixed_styles() {
    let cfg = config(
        SpacesSetting::Fixed(2),
        IndentSequencesSetting::Consistent,
        false,
    );
    let yaml = "root:\n- top\nanother:\n  - inner\n";
    let hits = indentation::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 4,
            column: 3,
            message: "wrong indentation: expected 0 but found 2".to_string(),
        }]
    );
}

#[test]
fn indent_sequences_whatever_allows_both_styles() {
    let cfg = config(
        SpacesSetting::Fixed(2),
        IndentSequencesSetting::Whatever,
        false,
    );
    let yaml = "root:\n- top\nanother:\n  - inner\n";
    let hits = indentation::check(yaml, &cfg);
    assert!(hits.is_empty());
}

#[test]
fn resolve_indent_sequences_from_string_values() {
    let cfg_whatever =
        parse_config("rules:\n  indentation:\n    indent-sequences: whatever\n");
    let yaml = "root:\n- top\n  - inner\n";
    assert!(indentation::check(yaml, &cfg_whatever).is_empty());

    let cfg_consistent =
        parse_config("rules:\n  indentation:\n    indent-sequences: consistent\n");
    let unindented = "root:\n- first\n- second\n";
    assert!(indentation::check(unindented, &cfg_consistent).is_empty());

    let mixed = "a:\n  - first\nb:\n- second\n";
    let hits = indentation::check(mixed, &cfg_consistent);
    assert_eq!(hits.len(), 1, "expected single violation: {hits:?}");
    assert_eq!(hits[0].line, 4);
    assert!(hits[0].message.contains("wrong indentation"));
}

#[test]
fn indentation_config_rejects_non_string_option_keys() {
    let err =
        YamlLintConfig::from_yaml_str("rules:\n  indentation:\n    true: false\n")
            .expect_err("expected validation failure");
    assert!(
        err.contains("cannot convert non-string TOML key"),
        "unexpected error: {err}"
    );
}

#[test]
fn skips_blank_lines_and_top_level_sequence_entries() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "- first\n\nsecond\n";
    assert!(indentation::check(yaml, &cfg).is_empty());
}

#[test]
fn top_level_sequence_of_inline_mappings_is_allowed() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "- name: Foo\n- name: Bar\n";
    assert!(indentation::check(yaml, &cfg).is_empty());
}

#[test]
fn nested_inline_mapping_sequence_entries_share_parent_indent() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "root:\n  - key: Foo\n  - key: Bar\n";
    assert!(indentation::check(yaml, &cfg).is_empty());
}

#[test]
fn reports_misaligned_mapping_with_consistent_spacing() {
    let cfg = config(
        SpacesSetting::Consistent,
        IndentSequencesSetting::True,
        false,
    );
    let yaml = "root:\n  child:\n    nested: 1\n  sibling:\n     bad: 2\n  last:\n     also: 3\n";
    let hits = indentation::check(yaml, &cfg);
    let expected = |line| Violation {
        line,
        column: 6,
        message: "wrong indentation: expected 4 but found 5".to_string(),
    };
    assert_eq!(hits, vec![expected(5), expected(7)]);
}

#[test]
fn consistent_indent_sequences_observe_initial_style() {
    let cfg = config(
        SpacesSetting::Fixed(2),
        IndentSequencesSetting::Consistent,
        false,
    );
    let yaml = "root:\n  - first\n  - second\n";
    assert!(indentation::check(yaml, &cfg).is_empty());
}

#[test]
fn consistent_indent_sequences_detect_style_switch() {
    let cfg = config(
        SpacesSetting::Fixed(2),
        IndentSequencesSetting::Consistent,
        false,
    );
    let yaml = "a:\n  - first\nb:\n- second\n";
    let hits = indentation::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 4,
            column: 1,
            message: "wrong indentation: expected 2 but found 0".to_string(),
        }]
    );
}

#[test]
fn multiline_blocks_reuse_consistent_spacing() {
    let cfg = config(
        SpacesSetting::Consistent,
        IndentSequencesSetting::True,
        true,
    );
    let yaml = "first: |\n  ok\nsecond: |\n  ok\n   bad\n";
    let hits = indentation::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 5,
            column: 4,
            message: "wrong indentation: expected 2 but found 3".to_string(),
        }]
    );
}

#[test]
fn inline_structures_and_comments_preserve_mapping_detection() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "root:\n  inline: { nested: [1, 2] } # trailing comment\n  escaped: \"quote \\\" inside\" # trailing\n  single: 'hash # inside' # trailing\n";
    assert!(indentation::check(yaml, &cfg).is_empty());
}

#[test]
fn compact_flow_mapping_sequence_resets_after_dedent() {
    let cfg = config(
        SpacesSetting::Consistent,
        IndentSequencesSetting::True,
        false,
    );
    let yaml = "root:\n  - {a: 1,\n     b: 2}\nnext: value\n";
    assert!(indentation::check(yaml, &cfg).is_empty());
}

#[test]
fn fixed_spacing_reports_only_the_first_misaligned_sibling() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "root:\n child_one: value\n child_two: value\n";
    let hits = indentation::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 2,
            column: 2,
            message: "wrong indentation: expected 2 but found 1".to_string(),
        }]
    );
}

#[test]
fn plain_scalar_contexts_are_tracked() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "root:\n  nested:\n    value\n";
    assert!(indentation::check(yaml, &cfg).is_empty());
}

#[test]
fn top_level_indented_plain_scalar_is_reported() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "  value\n    deeper\n";
    assert_eq!(
        indentation::check(yaml, &cfg),
        vec![Violation {
            line: 1,
            column: 3,
            message: "wrong indentation: expected 0 but found 2".to_string(),
        }]
    );
}

#[test]
fn sequence_of_mappings_can_dedent_to_root() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "- key:\n    - nested\n- other\n";
    assert!(indentation::check(yaml, &cfg).is_empty());
}

#[test]
fn sequence_entry_mapping_requires_nested_sequence_indent_when_enabled() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "- key:\n  - nested\n";
    let hits = indentation::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 2,
            column: 3,
            message: "wrong indentation: expected 4 but found 2".to_string(),
        }]
    );
}

#[test]
fn top_level_indented_sequence_is_reported_once() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "  - key: Foo\n  - key: Bar\n";
    let hits = indentation::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 1,
            column: 3,
            message: "wrong indentation: expected 0 but found 2".to_string(),
        }]
    );
}

#[test]
fn complex_mapping_keys_are_classified_correctly() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "root:\n  key\\with: value\n  'single_quote': value\n  \"double_quote\": value\n  {braced}: value\n  [bracketed]: value\n";
    assert!(indentation::check(yaml, &cfg).is_empty());
}

#[test]
fn sequence_plain_scalar_creates_other_context() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "root:\n  - item\n    plain\n";
    assert!(indentation::check(yaml, &cfg).is_empty());
}

#[test]
fn consistent_spacing_records_initial_delta() {
    let cfg = config(
        SpacesSetting::Consistent,
        IndentSequencesSetting::True,
        false,
    );
    let yaml = "root:\n  child:\n    grand: 1\n";
    assert!(indentation::check(yaml, &cfg).is_empty());
}

#[test]
fn sequence_indented_under_mapping_finds_parent() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "root:\n  - valid\nchild: value\n";
    assert!(indentation::check(yaml, &cfg).is_empty());
}

#[test]
fn consistent_sequence_spacing_obeys_fixed_step() {
    let cfg = config(
        SpacesSetting::Fixed(2),
        IndentSequencesSetting::Consistent,
        false,
    );
    let yaml = "root:\n      - item\n";
    let hits = indentation::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 2,
            column: 7,
            message: "wrong indentation: expected 2 but found 6".to_string(),
        }]
    );
}

#[test]
fn dash_prefixed_scalar_not_sequence_entry() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "-foo: bar\n";
    assert!(indentation::check(yaml, &cfg).is_empty());
}

#[test]
fn nested_mapping_sequence_resolves_parent_indent() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "root:\n  child:\n    - item\n";
    assert!(indentation::check(yaml, &cfg).is_empty());
}

#[test]
fn detects_unindented_mapping_sequence_in_mapping() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "metadata:\n  name: test\nsubjects:\n- apiGroup: rbac.authorization.k8s.io\n  kind: User\n  name: kubelet\n";
    let hits = indentation::check(yaml, &cfg);
    assert_eq!(
        hits,
        vec![Violation {
            line: 4,
            column: 1,
            message: "wrong indentation: expected 2 but found 0".to_string(),
        }]
    );
}

#[test]
fn allows_indented_mapping_sequence_in_mapping() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let yaml = "subjects:\n  - apiGroup: rbac.authorization.k8s.io\n    kind: User\n";
    assert!(indentation::check(yaml, &cfg).is_empty());
}

fn hits(yaml: &str, cfg: &Config) -> Vec<(usize, usize, String)> {
    indentation::check(yaml, cfg)
        .into_iter()
        .map(|hit| (hit.line, hit.column, hit.message))
        .collect()
}

fn wrong(line: usize, column: usize, expected: usize) -> (usize, usize, String) {
    let found = column - 1;
    (
        line,
        column,
        format!("wrong indentation: expected {expected} but found {found}"),
    )
}

// Expected diagnostics below were produced by yamllint 1.38 on the same input.
#[test]
fn explicit_keys_latch_the_step_from_their_content() {
    let cfg = config(
        SpacesSetting::Consistent,
        IndentSequencesSetting::True,
        false,
    );
    let yaml = "? a\n: b\n?\n    k\n:\n  v\n";
    assert_eq!(hits(yaml, &cfg), vec![wrong(6, 3, 4)]);
    assert!(hits("?\n", &cfg).is_empty());
}

#[test]
fn multi_line_flow_collections_check_items_and_closers() {
    let cfg = config(
        SpacesSetting::Consistent,
        IndentSequencesSetting::True,
        false,
    );
    let yaml = "a: [\n    1,\n  2,\n  ]\nb: {\n  c: 1\n}\n";
    assert_eq!(
        hits(yaml, &cfg),
        vec![
            wrong(3, 3, 4),
            wrong(4, 3, 1),
            wrong(6, 3, 4),
            wrong(7, 1, 1)
        ]
    );
    assert!(hits("[x,\n a: b\n]\n", &cfg).is_empty());
}

#[test]
fn flow_contents_stay_deeper_than_a_block_opened_on_the_same_line() {
    for (spaces, input, expected) in [
        (2, "- k: [\n   a]\n", "- k: [\n    a]\n"),
        (2, "- k: 1\n  j: [\n   a]\n", "- k: 1\n  j: [\n    a]\n"),
        (2, "- - {\n   a: b}\n", "- - {\n    a: b}\n"),
        (2, "? - [\n   a]\n", "? - [\n    a]\n"),
        (2, "x:\n  - k: [\n     a]\n", "x:\n  - k: [\n      a]\n"),
        (4, "- - - [\n     a]\n", "- - - [\n        a]\n"),
        (4, "- k: [\n   a]\n", "- k: [\n    a]\n"),
    ] {
        let cfg = config(
            SpacesSetting::Fixed(spaces),
            IndentSequencesSetting::True,
            false,
        );
        let output = indentation::reindent(input, &cfg);
        assert_eq!(output.text, expected, "{input:?}");
        assert!(indentation::check(expected, &cfg).is_empty(), "{input:?}");
    }
}

#[test]
fn entries_of_a_flow_value_inside_a_nested_item_set_no_consistent_width() {
    let cfg = config(
        SpacesSetting::Consistent,
        IndentSequencesSetting::True,
        false,
    );
    for opening in [
        "- k: [\n    a]\n",
        "- - [\n    a]\n",
        "- ? k: {\n      a: 1}\n",
    ] {
        for body in ["- k:\n    b: 1\n", "- k:\n      b: 1\n"] {
            assert_eq!(
                hits(&format!("{opening}{body}"), &cfg),
                [],
                "{opening}{body}"
            );
        }
        assert_eq!(
            hits(&format!("{opening}- k:\n    b:\n       c: 1\n"), &cfg),
            [wrong(5, 8, 6)]
        );
    }
}

#[test]
fn consistent_width_comes_from_the_first_line_that_is_deeper() {
    let cfg = config(
        SpacesSetting::Consistent,
        IndentSequencesSetting::Consistent,
        false,
    );
    for (rest, expected) in [
        ("- [\n  a]\n- k:\n     a: 1\n", wrong(6, 6, 4)),
        ("- b\n---\nk:\n  a: 1\nj:\n    a: 1\n", wrong(8, 5, 2)),
    ] {
        assert_eq!(
            hits(&format!("? a\n:\n{rest}"), &cfg),
            [expected],
            "{rest:?}"
        );
    }
}

#[test]
fn flush_values_stay_clean_until_a_deeper_line_is_reported() {
    let cfg = config(
        SpacesSetting::Consistent,
        IndentSequencesSetting::True,
        false,
    );
    for input in [
        "? a\n:\n- b\n? c\n: d\n? e\n:\n- f\n",
        "? a\n:\n- b\n---\nx:\n- c\n",
        "? a\n:\n- b\n---\nx: [\n ]\ny:\n- z\n",
        "[\n]\n---\ny:\n- z\n",
    ] {
        assert!(hits(input, &cfg).is_empty(), "{input:?}");
    }
}

#[test]
fn closing_brackets_and_same_line_values_do_not_set_the_consistent_width() {
    let cfg = config(
        SpacesSetting::Consistent,
        IndentSequencesSetting::True,
        false,
    );
    for input in [
        "x: [\n ]\ny:\n  - z\n",
        "x: {\n }\ny:\n  - z\n",
        "x: [\n ]\n? a\n:     b\nk:\n c: 1\n",
    ] {
        assert!(hits(input, &cfg).is_empty(), "{input:?}");
    }
}

#[test]
fn multi_line_scalars_follow_their_owner() {
    let cfg = config(
        SpacesSetting::Consistent,
        IndentSequencesSetting::True,
        true,
    );
    let yaml = "- |\n    x\n     y\n- ? >\n      k\n  : >\n      v\n- key:\n    |\n      a\n- plain\n  cont\n   more\n- 'q\n  r\n   s'\n- k: # c\n    |\n    t\n- ? k\n  : |\n     u\n";
    assert_eq!(
        hits(yaml, &cfg),
        vec![
            wrong(3, 6, 4),
            wrong(13, 4, 2),
            wrong(15, 3, 3),
            wrong(19, 5, 6),
            wrong(22, 6, 6),
        ]
    );
    assert_eq!(hits("|\n  x\n   ", &cfg), vec![wrong(3, 4, 2)]);
}

#[test]
fn unindented_sequence_before_the_step_is_known_expects_at_least_one_more() {
    let cfg = config(
        SpacesSetting::Consistent,
        IndentSequencesSetting::True,
        false,
    );
    assert_eq!(
        hits("- a:\n  - x\n", &cfg),
        vec![(2, 3, "wrong indentation: expected at least 3".to_string())]
    );
}

#[test]
fn multibyte_flow_prefix_keeps_alignment_in_character_columns() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, true);
    assert_eq!(
        indentation::check("é: [😀,\n   x]\n", &cfg),
        vec![Violation {
            line: 2,
            column: 4,
            message: "wrong indentation: expected 4 but found 3".to_string(),
        }]
    );
}

#[test]
fn long_flow_line_keeps_unicode_continuation_alignment() {
    let input = format!("é: [{}\n x]\n", "😀, ".repeat(30_000));
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, true);
    assert_eq!(
        indentation::check(&input, &cfg),
        vec![Violation {
            line: 2,
            column: 2,
            message: "wrong indentation: expected 4 but found 1".to_string(),
        }]
    );
    let output = indentation::reindent(&input, &cfg);
    assert!(output.refused.is_empty(), "{:?}", output.refused);
    assert_eq!(output.text, input.replace("\n x]", "\n    x]"));
}

#[test]
fn bom_between_documents_keeps_block_scalar_indentation() {
    let input = "é: x\n...\n\u{feff}---\né: |\n  😀\n";
    let cfg = config(SpacesSetting::Fixed(4), IndentSequencesSetting::True, false);
    let output = indentation::reindent(input, &cfg);
    assert!(output.refused.is_empty(), "{output:?}");
    assert_eq!(output.text, "é: x\n...\n\u{feff}---\né: |\n    😀\n");
    assert!(indentation::check(&output.text, &cfg).is_empty());
}

#[test]
fn a_body_after_an_anchor_and_a_tag_indents_from_its_key() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let input = "k:\n  a: &x !!map\n        b: 1\n  c: &y\n        d: 1\n  \
                 g: &z !!seq\n        - h\n  s: &w !!str x\n";
    let output = indentation::reindent(input, &cfg);
    assert_eq!(
        output.text,
        "k:\n  a: &x !!map\n    b: 1\n  c: &y\n    d: 1\n  g: &z !!seq\n    - h\n  \
         s: &w !!str x\n"
    );
    assert_eq!(
        indentation::check("k:\n  a: &x !!map\n     b: 1\n", &cfg),
        vec![Violation {
            line: 3,
            column: 6,
            message: "wrong indentation: expected 4 but found 5".to_string(),
        }]
    );
}

#[test]
fn omitted_implicit_keys_accept_scalar_collection_and_property_values() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    for input in [
        ": 1\n",
        ":\n: 1\n",
        "a: 1\n: 2\n",
        "?'a: b'\n: [a, b]\n",
        "root:\n  : 1\n",
        "- : 1\n",
        "{: 1, a: 2}\n",
        "[: 1]\n",
        "[:]\n",
        "[a: !tag, : 1]\n",
        "{a: 1, : 2, :}\n",
        "root:\n  :\n    child: value\n  : [a, b]\n",
        "a: !tag\n: 1\n",
        ": !tag\n: 1\n",
        "a: &empty !!str\n: [a, b]\n",
    ] {
        assert_eq!(indentation::check(input, &cfg), [], "{input:?}");
    }
}

#[test]
fn omitted_implicit_keys_keep_normal_and_explicit_key_separators() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    for input in [
        "a: 1\nb: 2\n",
        "?\n: 1\n",
        "? !tag\n: 1\n",
        "? &key\n: !tag\n: 1\n",
        "? [a, b]\n: 1\n: 2\n",
        "? 'a: b'\n: [a, b]\n: 1\n",
        "{a: !tag, : 1}\n",
        "a: &value 1\n*value: 2\n: 3\n",
    ] {
        assert_eq!(indentation::check(input, &cfg), [], "{input:?}");
    }
}

#[test]
fn malformed_mapping_tokens_report_violations_without_panicking() {
    let cfg = config(SpacesSetting::Fixed(2), IndentSequencesSetting::True, false);
    let input = "a:\n - b\n : c\n";
    assert!(indentation::check(input, &cfg).iter().any(|problem| {
        problem.message == "cannot infer indentation: unexpected token"
    }));
}

#[test]
fn anchored_omitted_key_values_obey_the_sequence_indent_setting() {
    for setting in [IndentSequencesSetting::False, IndentSequencesSetting::True] {
        let cfg = config(SpacesSetting::Fixed(2), setting, false);
        let indent = if setting == IndentSequencesSetting::True {
            "  "
        } else {
            ""
        };
        let input =
            format!(": &a\n{indent}- x\n: &b\n{indent}- y\n: &c\n{indent}- z\n");
        assert_eq!(indentation::check(&input, &cfg), []);
        let output = indentation::reindent(&input, &cfg);
        assert_eq!(output.refused, []);
        assert_eq!(output.text, input);
    }
}
