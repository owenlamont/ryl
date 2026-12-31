use ryl::config::YamlLintConfig;
use ryl::rules::quoted_strings::{self, Config};

fn build_config(yaml: &str) -> Config {
    let cfg = YamlLintConfig::from_yaml_str(yaml).expect("config should parse");
    Config::resolve(&cfg)
}

#[test]
fn required_true_flags_plain_values() {
    let cfg =
        build_config("rules:\n  document-start: disable\n  quoted-strings: enable\n");
    let hits = quoted_strings::check("foo: bar\n", &cfg);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 1);
    assert_eq!(hits[0].column, 6);
    assert_eq!(
        hits[0].message,
        "string value is not quoted with any quotes"
    );
}

#[test]
fn quote_type_single_requires_single_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n",
    );
    let hits = quoted_strings::check("foo: \"bar\"\n", &cfg);
    assert_eq!(hits.len(), 1);
    assert_eq!(
        hits[0].message,
        "string value is not quoted with single quotes"
    );
}

#[test]
fn quote_type_consistent_uses_first_quoted_style() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: consistent\n",
    );
    let hits = quoted_strings::check("first: 'one'\nsecond: \"two\"\n", &cfg);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 2);
    assert_eq!(hits[0].column, 9);
    assert_eq!(
        hits[0].message,
        "string value is not quoted with consistent quotes"
    );
}

#[test]
fn quote_type_consistent_ignores_plain_scalars_for_style_choice() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: false\n    quote-type: consistent\n",
    );
    let hits =
        quoted_strings::check("plain: value\nfirst: \"one\"\nsecond: 'two'\n", &cfg);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 3);
    assert_eq!(hits[0].column, 9);
    assert_eq!(
        hits[0].message,
        "string value is not quoted with consistent quotes"
    );
}

#[test]
fn quote_type_consistent_keeps_style_across_documents() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: consistent\n",
    );
    let hits = quoted_strings::check("---\nfirst: 'one'\n---\nsecond: \"two\"\n", &cfg);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 4);
    assert_eq!(hits[0].column, 9);
    assert_eq!(
        hits[0].message,
        "string value is not quoted with consistent quotes"
    );
}

#[test]
fn non_string_plain_values_are_ignored() {
    let cfg =
        build_config("rules:\n  document-start: disable\n  quoted-strings: enable\n");
    let hits = quoted_strings::check("foo: 123\n", &cfg);
    assert!(hits.is_empty(), "numeric scalars should be skipped");
}

#[test]
fn required_false_respects_extra_required() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: false\n    extra-required: ['^http']\n",
    );
    let hits = quoted_strings::check("- http://example.com\n", &cfg);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].message, "string value is not quoted");
}

#[test]
fn only_when_needed_flags_redundant_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n",
    );
    let hits = quoted_strings::check("foo: \"bar\"\n", &cfg);
    assert_eq!(hits.len(), 1);
    assert_eq!(
        hits[0].message,
        "string value is redundantly quoted with any quotes"
    );
}

#[test]
fn only_when_needed_respects_extra_allowed() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n    extra-allowed: ['^http']\n",
    );
    let hits = quoted_strings::check("foo: \"http://example\"\n", &cfg);
    assert!(hits.is_empty(), "quoted URL should be allowed");
}

#[test]
fn required_false_flags_mismatched_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: false\n    quote-type: single\n",
    );
    let hits = quoted_strings::check("foo: \"bar\"\n", &cfg);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].message.contains("single quotes"));
}

#[test]
fn only_when_needed_extra_required_enforces_quoting() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n    extra-required: ['^foo']\n",
    );
    let hits = quoted_strings::check("foo: foo\n", &cfg);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].message.contains("not quoted"));
}

#[test]
fn only_when_needed_flags_mismatched_quote_type() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n    quote-type: single\n",
    );
    let hits = quoted_strings::check("foo: \"bar\"\n", &cfg);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].message.contains("single quotes"));
}

#[test]
fn only_when_needed_mismatched_quote_type_when_quotes_required() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n    quote-type: single\n",
    );
    let hits = quoted_strings::check("foo: \"!bar\"\n", &cfg);
    assert_eq!(hits.len(), 1);
    assert_eq!(
        hits[0].message,
        "string value is not quoted with single quotes"
    );
}

#[test]
fn tagged_scalars_are_skipped() {
    let cfg =
        build_config("rules:\n  document-start: disable\n  quoted-strings: enable\n");
    let hits = quoted_strings::check("foo: !!str yes\n", &cfg);
    assert!(
        hits.is_empty(),
        "explicitly tagged scalars should be ignored"
    );
}

#[test]
fn literal_block_is_ignored() {
    let cfg =
        build_config("rules:\n  document-start: disable\n  quoted-strings: enable\n");
    let hits = quoted_strings::check("foo: |\n  line\n", &cfg);
    assert!(hits.is_empty(), "literal blocks are outside rule scope");
}

#[test]
fn double_quoted_non_printable_is_considered_needed() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n",
    );
    let yaml = "foo: \"\\a\"\n";
    let hits = quoted_strings::check(yaml, &cfg);
    assert!(hits.is_empty(), "non-printable characters require quotes");
}

#[test]
fn quoted_value_starting_with_bang_keeps_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n",
    );
    let hits = quoted_strings::check("foo: \"!foo\"\n", &cfg);
    assert!(hits.is_empty(), "values starting with bang need quotes");
}

#[test]
fn required_false_allows_plain_strings_without_extras() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: false\n",
    );
    let hits = quoted_strings::check("foo: bar\n", &cfg);
    assert!(hits.is_empty(), "plain values should be allowed");
}

#[test]
fn required_false_respects_matching_quote_type() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: false\n    quote-type: double\n",
    );
    let hits = quoted_strings::check("foo: \"bar\"\n", &cfg);
    assert!(hits.is_empty(), "matching quotes should be permitted");
}

#[test]
fn complex_keys_do_not_suppress_value_diagnostics() {
    let cfg =
        build_config("rules:\n  document-start: disable\n  quoted-strings: enable\n");
    let yaml = "? { key: value }\n: data\n";
    let hits = quoted_strings::check(yaml, &cfg);
    assert_eq!(hits.len(), 1, "expected value diagnostic, got: {:?}", hits);
    assert_eq!(hits[0].line, 2);
    assert_eq!(hits[0].column, 3);
    assert_eq!(
        hits[0].message,
        "string value is not quoted with any quotes"
    );
}

#[test]
fn allow_quoted_quotes_permits_mismatched_quotes_with_inner_quote() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: double\n    allow-quoted-quotes: true\n",
    );
    let hits = quoted_strings::check("foo: 'bar\"baz'\n", &cfg);
    assert!(hits.is_empty(), "mismatched quoting should be permitted");
}

#[test]
fn check_keys_true_flags_keys() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n    check-keys: true\n    extra-required: ['[:]']\n",
    );
    let hits = quoted_strings::check("foo:bar: baz\n", &cfg);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 1);
    assert_eq!(hits[0].column, 1);
    assert_eq!(hits[0].message, "string key is not quoted");
}

#[test]
fn flow_context_retain_quotes_when_needed() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n",
    );
    let hits = quoted_strings::check("items: [\"a,b\"]\n", &cfg);
    assert!(
        hits.is_empty(),
        "quotes are required in flow contexts containing commas"
    );
}

#[test]
fn flow_context_after_multibyte_key_retain_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n",
    );
    let yaml = "\u{00E9}: [\"a,b\"]\n";
    let hits = quoted_strings::check(yaml, &cfg);
    assert!(
        hits.is_empty(),
        "flow context after multibyte key should keep quotes"
    );
}

#[test]
fn multiline_backslash_requires_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n",
    );
    let yaml = "foo: \"line1\\\n  line2\"\n";
    let hits = quoted_strings::check(yaml, &cfg);
    assert!(
        hits.is_empty(),
        "backslash line continuations should require quotes"
    );
}

#[test]
fn multiline_flow_tokens_require_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n",
    );
    let yaml = "foo: \"{ missing\"\n";
    let hits = quoted_strings::check(yaml, &cfg);
    assert!(hits.is_empty(), "unbalanced flow tokens should keep quotes");
}

#[test]
fn multiline_backslash_with_crlf_requires_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n",
    );
    let yaml = "foo: \"line1\\\r\n  line2\"\n";
    let hits = quoted_strings::check(yaml, &cfg);
    assert!(
        hits.is_empty(),
        "CRLF backslash continuations should require quotes"
    );
}

#[test]
fn multiline_empty_double_quoted_value_is_handled() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n",
    );
    let yaml = "foo: \"\n\"\n";
    let hits = quoted_strings::check(yaml, &cfg);
    assert!(hits.is_empty(), "blank multi-line content should not panic");
}

#[test]
fn inner_double_quotes_are_preserved() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n",
    );
    let yaml = "foo: \"\\\"bar\\\"\"\n";
    let hits = quoted_strings::check(yaml, &cfg);
    assert!(hits.is_empty(), "embedded quotes should keep outer quoting");
}

#[test]
fn fix_only_when_needed_removes_redundant_double_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    );
    let result = quoted_strings::fix("foo: \"bar\"\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: bar\n"));
}

#[test]
fn fix_only_when_needed_removes_redundant_single_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    );
    let result = quoted_strings::fix("foo: 'bar'\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: bar\n"));
}

#[test]
fn only_when_needed_keeps_quotes_on_integers_beyond_i64() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    );
    let integers = "- '9223372036854775808'\n- '-9223372036854775809'\n- '0x1FFFFFFFFFFFFFFFF'\n- '0o7777777777777777777777'\n";
    let buffer = format!("{integers}- '0xG'\n- '0o8'\n");
    let hits = quoted_strings::check(&buffer, &cfg);
    assert_eq!(
        hits.iter().map(|hit| hit.line).collect::<Vec<_>>(),
        [5, 6],
        "only the non-integer hex/octal lookalikes are redundantly quoted"
    );
    let fixed = quoted_strings::fix(&buffer, &cfg);
    assert_eq!(fixed, Some(format!("{integers}- 0xG\n- 0o8\n")));
}

#[test]
fn fix_only_when_needed_converts_double_to_single_when_needed() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    );
    let result = quoted_strings::fix("foo: \"{value}\"\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: '{value}'\n"));
}

#[test]
fn fix_only_when_needed_keeps_single_quotes_when_needed_and_correct() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    );
    let result = quoted_strings::fix("foo: '{value}'\n", &cfg);
    assert_eq!(result.as_deref(), None);
}

#[test]
fn fix_only_when_needed_preserves_quotes_on_values_needing_escaping() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    );
    let result = quoted_strings::fix("foo: \"a\\nb\"\n", &cfg);
    assert_eq!(result.as_deref(), None);
}

#[test]
fn fix_required_always_adds_single_quotes_to_plain() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n",
    );
    let result = quoted_strings::fix("foo: bar\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: 'bar'\n"));
}

#[test]
fn fix_required_always_converts_double_to_single() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n",
    );
    let result = quoted_strings::fix("foo: \"bar\"\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: 'bar'\n"));
}

#[test]
fn fix_required_always_keeps_correct_single_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n",
    );
    let result = quoted_strings::fix("foo: 'bar'\n", &cfg);
    assert_eq!(result.as_deref(), None);
}

#[test]
fn fix_required_always_adds_double_quotes_to_plain_when_configured() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: double\n",
    );
    let result = quoted_strings::fix("foo: bar\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: \"bar\"\n"));
}

#[test]
fn fix_required_always_converts_single_to_double() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: double\n",
    );
    let result = quoted_strings::fix("foo: 'bar'\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: \"bar\"\n"));
}

#[test]
fn fix_converts_double_to_single_escaping_inner_single_quote() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n",
    );
    let result = quoted_strings::fix("foo: \"it's\"\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: 'it''s'\n"));
}

#[test]
fn fix_removes_quotes_from_value_with_inner_single_quote_when_not_needed() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    );
    let result = quoted_strings::fix("foo: 'it''s'\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: it's\n"));
}

#[test]
fn fix_consistent_converts_to_first_seen_style() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: consistent\n",
    );
    let result = quoted_strings::fix("first: 'one'\nsecond: \"two\"\n", &cfg);
    assert_eq!(result.as_deref(), Some("first: 'one'\nsecond: 'two'\n"));
}

#[test]
fn fix_consistent_uses_later_existing_style_for_earlier_plain_scalar() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: consistent\n",
    );
    let result = quoted_strings::fix("plain: value\nquoted: \"two\"\n", &cfg);
    assert_eq!(
        result.as_deref(),
        Some("plain: \"value\"\nquoted: \"two\"\n")
    );
}

#[test]
fn fix_returns_none_when_no_changes_needed() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n",
    );
    let result = quoted_strings::fix("foo: bar\n", &cfg);
    assert_eq!(result.as_deref(), None);
}

#[test]
fn fix_handles_multiple_scalars_in_one_pass() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    );
    let result = quoted_strings::fix("a: \"hello\"\nb: 'world'\nc: \"{flow}\"\n", &cfg);
    assert_eq!(result.as_deref(), Some("a: hello\nb: world\nc: '{flow}'\n"));
}

#[test]
fn fix_required_never_does_not_remove_matching_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: false\n",
    );
    let result = quoted_strings::fix("foo: 'bar'\n", &cfg);
    assert_eq!(result.as_deref(), None);
}

#[test]
fn fix_extra_allowed_permits_quotes_but_still_enforces_quote_type() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n    extra-allowed: ['^http']\n",
    );
    let result = quoted_strings::fix("foo: \"http://example.com\"\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: 'http://example.com'\n"));
}

#[test]
fn fix_respects_extra_required() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: false\n    extra-required: ['^http']\n",
    );
    let result = quoted_strings::fix("- http://example.com\n", &cfg);
    assert_eq!(result.as_deref(), Some("- 'http://example.com'\n"));
}

#[test]
fn fix_extra_allowed_converts_mismatched() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n    extra-allowed: ['^http']\n",
    );
    let result = quoted_strings::fix("foo: \"http://example.com\"\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: 'http://example.com'\n"));
}

#[test]
fn fix_only_when_needed_removes_quotes_when_value_is_plain_scalar_equivalent() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    );
    let result = quoted_strings::fix("foo: \"http://example.com\"\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: http://example.com\n"));
}

#[test]
fn fix_skips_literal_block_scalar() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    );
    let result = quoted_strings::fix("foo: |\n  literal\n", &cfg);
    assert_eq!(result.as_deref(), None);
}

#[test]
fn fix_skips_tagged_scalar() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    );
    let result = quoted_strings::fix("foo: !!str yes\n", &cfg);
    assert_eq!(result.as_deref(), None);
}

#[test]
fn fix_required_never_with_extra_required_adds_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: false\n    extra-required: ['^must']\n",
    );
    let result = quoted_strings::fix("- must be quoted\n", &cfg);
    assert_eq!(result.as_deref(), Some("- 'must be quoted'\n"));
}

#[test]
fn fix_required_never_converts_mismatched_quote_type() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: false\n",
    );
    let result = quoted_strings::fix("foo: \"bar\"\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: 'bar'\n"));
}

#[test]
fn fix_only_when_needed_extra_required_adds_quotes_to_plain() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n    extra-required: ['foo']\n",
    );
    let result = quoted_strings::fix("- foo\n", &cfg);
    assert_eq!(result.as_deref(), Some("- 'foo'\n"));
}

#[test]
fn fix_only_when_needed_extra_allowed_no_mismatch_leaves_alone() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: any\n    required: only-when-needed\n    extra-allowed: ['^safe']\n",
    );
    let result = quoted_strings::fix("foo: \"safe-value\"\n", &cfg);
    assert_eq!(result.as_deref(), None);
}

#[test]
fn fix_required_always_adds_double_quotes_with_quote_type_double() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: double\n",
    );
    let result = quoted_strings::fix("foo: bar\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: \"bar\"\n"));
}

#[test]
fn fix_converts_single_to_double_escaping_inner_double_quote() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: double\n",
    );
    let result = quoted_strings::fix("foo: 'he said \"hi\"'\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: \"he said \\\"hi\\\"\"\n"));
}

#[test]
fn fix_converts_single_to_double_escaping_backslash() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: double\n",
    );
    let result = quoted_strings::fix("foo: 'path\\to'\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: \"path\\\\to\"\n"));
}

#[test]
fn fix_allow_quoted_quotes_skips_mismatch() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    allow-quoted-quotes: true\n",
    );
    let result = quoted_strings::fix("foo: \"he's\"\n", &cfg);
    assert_eq!(result.as_deref(), None);
}

#[test]
fn fix_with_document_separator_still_fixes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    );
    let result = quoted_strings::fix("---\nfoo: \"bar\"\n", &cfg);
    assert_eq!(result.as_deref(), Some("---\nfoo: bar\n"));
}

#[test]
fn fix_consistent_adds_quotes_to_plain_when_required_always() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: consistent\n",
    );
    let result = quoted_strings::fix("foo: bar\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: 'bar'\n"));
}

#[test]
fn fix_only_when_needed_consistent_extra_required_adds_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: consistent\n    required: only-when-needed\n    extra-required: ['must']\n",
    );
    let result = quoted_strings::fix("- must\n", &cfg);
    assert_eq!(result.as_deref(), Some("- 'must'\n"));
}

#[test]
fn fix_converts_single_to_double_with_tab_escaping() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: double\n",
    );
    let result = quoted_strings::fix("foo: 'a\tb'\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: \"a\\tb\"\n"));
}

#[test]
fn fix_does_not_convert_non_printable_escape_to_single_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: false\n",
    );
    let result = quoted_strings::fix("foo: \"\\a\"\n", &cfg);
    assert_eq!(result.as_deref(), None);
}

#[test]
fn fix_required_never_extra_required_adds_single_quotes_to_sequence_item() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: false\n    extra-required: ['^must']\n",
    );
    let result = quoted_strings::fix("- must\n", &cfg);
    assert_eq!(result.as_deref(), Some("- 'must'\n"));
}

#[test]
fn fix_required_never_plain_no_extra_returns_none() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: false\n",
    );
    let result = quoted_strings::fix("foo: bar\n", &cfg);
    assert_eq!(result.as_deref(), None);
}

#[test]
fn fix_only_when_needed_plain_no_extra_returns_none() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    );
    let result = quoted_strings::fix("foo: bar\n", &cfg);
    assert_eq!(result.as_deref(), None);
}

#[test]
fn fix_preserves_escaped_double_quotes_when_option_set() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    )
    .with_allow_double_quotes_for_escaping(true);
    let result = quoted_strings::fix("foo: \"a\\nb\"\n", &cfg);
    assert_eq!(result.as_deref(), None);
}

#[test]
fn fix_converts_unescaped_double_quotes_when_escaping_option_set() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    )
    .with_allow_double_quotes_for_escaping(true);
    let result = quoted_strings::fix("foo: \"bar\"\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: bar\n"));
}

#[test]
fn fix_only_when_needed_keeps_quotes_for_indicator_tokens() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    );
    let cases = [
        "cron: '30 21 * * 0'\n",
        "value: 'foo * bar'\n",
        "value: 'foo & bar'\n",
        "value: 'foo ! bar'\n",
        "value: 'foo | bar'\n",
        "value: 'foo > bar'\n",
        "value: 'foo ? bar'\n",
        "value: 'foo @ bar'\n",
        "value: 'foo % bar'\n",
        "value: 'foo ` bar'\n",
    ];

    for yaml in cases {
        let result = quoted_strings::fix(yaml, &cfg);
        assert_eq!(result.as_deref(), None, "quotes should stay for {yaml:?}");
    }
}

#[test]
fn only_when_needed_reports_quotes_around_an_indicator_word_like_yamllint() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n",
    );
    for (yaml, expected) in [
        ("cron: '30 21 * * 0'\n", vec![(1, 7)]),
        ("value: 'foo & bar'\n", vec![(1, 8)]),
        ("value: \"foo ! bar\"\n", vec![(1, 8)]),
        ("value: 'foo ` bar'\n", vec![(1, 8)]),
        ("key: 'x ?'\n", vec![(1, 6)]),
        ("seq: ['a | b', 'c > d']\n", vec![(1, 7), (1, 16)]),
        ("cron: '* * * * *'\n", vec![]),
        ("value: '& x'\n", vec![]),
        ("value: '@ x'\n", vec![]),
    ] {
        let hits = quoted_strings::check(yaml, &cfg);
        let found: Vec<_> = hits.iter().map(|hit| (hit.line, hit.column)).collect();
        assert_eq!(found, expected, "{yaml:?}");
        assert!(
            hits.iter().all(|hit| hit.message
                == "string value is redundantly quoted with any quotes"),
            "{hits:?}"
        );
    }
}

#[test]
fn only_when_needed_does_not_flag_indicator_token_content_as_redundant() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n",
    );
    let cases = [
        "cron: '30 21 * * 0'\n",
        "value: 'foo & bar'\n",
        "value: 'foo ! bar'\n",
        "value: 'foo | bar'\n",
        "value: 'foo > bar'\n",
        "value: 'foo ? bar'\n",
        "value: 'foo @ bar'\n",
        "value: 'foo % bar'\n",
        "value: 'foo ` bar'\n",
    ];

    for yaml in cases {
        let hits = quoted_strings::check(yaml, &cfg);
        assert!(
            hits.is_empty(),
            "indicator token content should remain quoted: {yaml:?} => {hits:?}"
        );
    }
}

#[test]
fn fix_only_when_needed_preserves_inline_comments_when_unquoting() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: single\n    required: only-when-needed\n",
    );
    let result = quoted_strings::fix("foo: \"bar\" # trailing comment\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: bar # trailing comment\n"));
}

#[test]
fn fix_only_when_needed_ignores_unterminated_single_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n",
    );
    let result = quoted_strings::fix("foo: 'unterminated\n", &cfg);
    assert_eq!(result.as_deref(), None);
}

#[test]
fn fix_only_when_needed_ignores_unterminated_double_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    required: only-when-needed\n",
    );
    let result = quoted_strings::fix("foo: \"unterminated\n", &cfg);
    assert_eq!(result.as_deref(), None);
}

#[test]
fn fix_escaping_exception_does_not_shield_single_quotes() {
    let cfg = build_config(
        "rules:\n  document-start: disable\n  quoted-strings:\n    quote-type: double\n",
    )
    .with_allow_double_quotes_for_escaping(true);
    let result = quoted_strings::fix("foo: 'bar'\n", &cfg);
    assert_eq!(result.as_deref(), Some("foo: \"bar\"\n"));
}

fn only_when_needed() -> Config {
    build_config("rules:\n  quoted-strings:\n    required: only-when-needed\n")
}

#[test]
fn keeps_quotes_on_yaml_1_1_ambiguous_scalars_under_explicit_1_1() {
    let cfg = only_when_needed();
    // Each resolves to a non-string under YAML 1.1 but a string under 1.2 core, so
    // dropping the quotes would change the value for a consumer honouring the directive.
    for value in [
        "no",
        "Yes",
        "y",
        "N",
        "0b101",
        "1_000",
        "1:30",
        "2002-12-14",
        "08",
        "008",
        "1e5",
        "-.5",
        "0_8",
        "1_0e5",
        ".5e5",
    ] {
        let input = format!("%YAML 1.1\n---\nkey: '{value}'\n");
        assert!(
            quoted_strings::check(&input, &cfg).is_empty(),
            "'{value}' must not be flagged redundant under explicit %YAML 1.1"
        );
        assert!(
            quoted_strings::fix(&input, &cfg).is_none(),
            "--fix must not strip '{value}' under explicit %YAML 1.1"
        );
    }
}

#[test]
fn strips_unambiguous_string_quotes_even_under_explicit_yaml_1_1() {
    let cfg = only_when_needed();
    for value in ["hello", "_", "_1", "._", "1.2.3", ".5_e2"] {
        let input = format!("%YAML 1.1\n---\nkey: '{value}'\n");
        assert_eq!(quoted_strings::check(&input, &cfg).len(), 1, "{input:?}");
        assert_eq!(
            quoted_strings::fix(&input, &cfg),
            Some(format!("%YAML 1.1\n---\nkey: {value}\n")),
        );
    }
}

#[test]
fn required_true_does_not_quote_a_yaml_1_1_boolean_under_explicit_1_1() {
    // `required: true` quotes string scalars, but under `%YAML 1.1` a plain `no` is the
    // boolean false, not a string, so quoting it would change the value.
    let cfg = build_config("rules:\n  quoted-strings:\n    required: true\n");
    let input = "%YAML 1.1\n---\nflag: no\n";
    assert!(quoted_strings::check(input, &cfg).is_empty());
    assert_eq!(quoted_strings::fix(input, &cfg), None);
}

#[test]
fn required_true_leaves_a_yaml_1_1_boolean_plain_without_a_directive() {
    // As in yamllint, a word YAML 1.1 reads as a boolean is not a string to quote; go-yaml
    // v2's 1.1 resolver extends that to `y` and `n`.
    let cfg = build_config("rules:\n  quoted-strings:\n    required: true\n");
    for input in ["flag: no\n", "flag: y\n", "n: 1\n"] {
        assert!(quoted_strings::check(input, &cfg).is_empty(), "{input:?}");
        assert_eq!(quoted_strings::fix(input, &cfg), None, "{input:?}");
    }
}

#[test]
fn keeps_yaml_1_1_word_quotes_without_a_1_1_directive() {
    let cfg = only_when_needed();
    // Dropping these quotes would turn the value into a boolean for a YAML 1.1 reader
    // such as yamllint's; an explicit `%YAML 1.2` declares that reader out.
    for value in ["no", "on", "yes", "y", "N"] {
        let input = format!("key: '{value}'\n");
        assert!(quoted_strings::check(&input, &cfg).is_empty(), "{input:?}");
        assert!(quoted_strings::fix(&input, &cfg).is_none(), "{input:?}");
        let declared = format!("%YAML 1.2\n---\n{input}");
        assert_eq!(
            quoted_strings::check(&declared, &cfg).len(),
            1,
            "{declared:?}"
        );
        assert_eq!(
            quoted_strings::fix(&declared, &cfg),
            Some(format!("%YAML 1.2\n---\nkey: {value}\n")),
        );
    }
    let keys = build_config(
        "rules:\n  quoted-strings:\n    required: only-when-needed\n    check-keys: true\n",
    );
    assert!(quoted_strings::check("'n': 1\n", &keys).is_empty());
    assert!(quoted_strings::fix("'n': 1\n", &keys).is_none());
}

#[test]
fn fix_keeps_quotes_on_a_key_whose_colon_needs_them() {
    let cfg = build_config(
        "rules:\n  quoted-strings:\n    required: only-when-needed\n    check-keys: true\n",
    );
    for (input, expected) in [
        ("a: {'no':a, 'b': c}\n", "a: {'no':a, b: c}\n"),
        ("{'k' :v, 'b' : c}\n", "{'k' :v, b : c}\n"),
        ("['k' :v]\n", "['k' :v]\n"),
        (
            "{ \"foo\"\n  :bar, \"b\"\n  : c }\n",
            "{ \"foo\"\n  :bar, b\n  : c }\n",
        ),
        (
            "{ 'foo' # c\n  # d\n  :bar }\n",
            "{ 'foo' # c\n  # d\n  :bar }\n",
        ),
        ("k: 'v' # c", "k: v # c"),
        (
            "? a\n: -\n    '#': 'b]'\n    :&*?1!: dn_b\n",
            "? a\n: -\n    '#': b]\n    :&*?1!: dn_b\n",
        ),
    ] {
        assert_eq!(
            quoted_strings::fix(input, &cfg).unwrap_or_else(|| input.to_owned()),
            expected,
            "{input:?}"
        );
    }
}

#[test]
fn flow_only_requirements_leave_block_documents_unchanged() {
    let cfg = YamlLintConfig::from_toml_str(
        "[lint.rules.quoted-strings]\nrequired = false\nextra-required-flow = ['\\?|^:']\n",
    ).unwrap();
    let rule = Config::resolve(&cfg);
    let input = "block: a?b\nquoted: \"a?b\"\nlist:\n  - :foo\n";
    assert!(quoted_strings::check(input, &rule).is_empty());
    assert!(quoted_strings::fix(input, &rule).is_none());
}

#[test]
fn flow_requirements_include_keys_without_changing_block_scalars() {
    let input = "block: a?b\nwrapped: has(object.spec.foo) &&\n  object.spec.foo?first:second\nflow: {?foo: a?b, :foo: [a?b], ordinary: plain}\n";
    for required in ["false", "'only-when-needed'"] {
        let cfg = YamlLintConfig::from_toml_str(&format!(
            "[lint.rules.quoted-strings]\nrequired = {required}\nextra-required-flow = ['\\?|^:']\n"
        )).unwrap();
        let rule = Config::resolve(&cfg);
        let hits = quoted_strings::check(input, &rule);
        assert_eq!(hits.len(), 4, "{hits:?}");
        assert_eq!(hits[0].message, "string key is not quoted");
        assert!(quoted_strings::fix(input, &rule).is_none());
    }
}

#[test]
fn flow_requirements_combine_with_required_true_and_consistent_quotes() {
    let cfg = YamlLintConfig::from_toml_str(
        "[lint.rules.quoted-strings]\nrequired = true\nquote-type = 'consistent'\nextra-required-flow = ['\\?|^:']\n",
    ).unwrap();
    let rule = Config::resolve(&cfg);
    let input =
        "block: \"value\"\nflow: {?foo: word, :foo: \"quoted\", ordinary: \"fine\"}\n";
    let fixed = quoted_strings::fix(input, &rule).unwrap();
    assert_eq!(
        fixed,
        "block: \"value\"\nflow: {?foo: \"word\", :foo: \"quoted\", ordinary: \"fine\"}\n"
    );
    assert_eq!(quoted_strings::check(&fixed, &rule).len(), 2);
}

#[test]
fn flow_requirements_exempt_empty_tagged_strings_and_anchors() {
    for required in ["false", "true", "'only-when-needed'"] {
        let cfg = YamlLintConfig::from_toml_str(&format!(
            "[lint.rules.quoted-strings]\nrequired = {required}\nextra-required-flow = ['^$']\n"
        )).unwrap();
        let rule = Config::resolve(&cfg);
        for input in [
            "[!!str ]\n",
            "[!!str &a , *a]\n",
            "[&a !!str , *a]\n",
            "key:\n  - !!str\n",
        ] {
            assert!(quoted_strings::check(input, &rule).is_empty(), "{input:?}");
            assert!(quoted_strings::fix(input, &rule).is_none(), "{input:?}");
            crate::property::reference::check_strict_events(input, input).unwrap();
        }
    }
}

#[test]
fn flow_requirements_preserve_plain_explicit_strings_and_other_core_tags() {
    let input = "[!!str a?b, !!int 1, !!str ordinary]\n";
    let expected = "[!!str 'a?b', !!int 1, !!str ordinary]\n";
    for required in ["false", "true", "'only-when-needed'"] {
        let cfg = YamlLintConfig::from_toml_str(&format!(
            "[lint.rules.quoted-strings]\nrequired = {required}\nextra-required-flow = ['\\?|^:|^1$']\n"
        )).unwrap();
        let rule = Config::resolve(&cfg);
        assert_eq!(quoted_strings::check(input, &rule).len(), 1);
        assert!(quoted_strings::fix(input, &rule).is_none());
        assert!(quoted_strings::check(expected, &rule).is_empty());
        assert!(quoted_strings::fix(expected, &rule).is_none());
    }
}

#[test]
fn flow_requirements_recognize_explicit_string_tag_spellings_and_typed_content() {
    let cfg = YamlLintConfig::from_toml_str(
        "[lint.rules.quoted-strings]\nrequired = false\nextra-required-flow = ['\\?|^true$']\n"
    ).unwrap();
    let rule = Config::resolve(&cfg);
    for (input, expected) in [
        (
            "[!<tag:yaml.org,2002:str> a?b]\n",
            "[!<tag:yaml.org,2002:str> 'a?b']\n",
        ),
        (
            "%TAG !s! tag:yaml.org,2002:s\n---\n[!s!tr a?b]\n",
            "%TAG !s! tag:yaml.org,2002:s\n---\n[!s!tr 'a?b']\n",
        ),
        ("[!!str true]\n", "[!!str 'true']\n"),
    ] {
        assert_eq!(quoted_strings::check(input, &rule).len(), 1);
        assert!(quoted_strings::fix(input, &rule).is_none());
        assert!(quoted_strings::check(expected, &rule).is_empty());
    }
}
