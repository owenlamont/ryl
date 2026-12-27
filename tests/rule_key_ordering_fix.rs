use regex::Regex;
use ryl::config::YamlLintConfig;
use ryl::directives::PerLineRuleApply;
use ryl::rules::key_ordering::{self, Config};

fn config(options: &str) -> Config {
    let yaml = format!("rules:\n  key-ordering:{options}\n");
    Config::resolve(
        &YamlLintConfig::from_yaml_str(&yaml).expect("config parses"),
        std::path::Path::new("t.yaml"),
    )
}

fn fix(input: &str) -> Option<String> {
    key_ordering::fix(input, &config(" enable"), &[])
}

fn reasons(input: &str) -> Vec<(usize, usize, String)> {
    key_ordering::unfixed(input, &config(" enable"), &[])
        .into_iter()
        .map(|violation| (violation.line, violation.column, violation.message))
        .collect()
}

#[test]
fn sorts_entries_with_their_comments() {
    let cases = [
        (
            "---\n# Gamma setting.\ngamma: 3  # Gamma-specific note.\n# Alpha setting.\nalpha: 1  # Alpha-specific note.\nbeta: 2\n",
            "---\n# Alpha setting.\nalpha: 1  # Alpha-specific note.\nbeta: 2\n# Gamma setting.\ngamma: 3  # Gamma-specific note.\n",
        ),
        ("b: 1\na: 2\n  # about a\n", "a: 2\n  # about a\nb: 1\n"),
        (
            "b:\n  - x\n  # about b\na: 1\n",
            "a: 1\nb:\n  - x\n  # about b\n",
        ),
        ("b: 1\na: 2", "a: 2\nb: 1"),
        (
            "a: &a 0\nc: *a\nb: *a\nd: &a 1\nf: *a\ne: *a\n",
            "a: &a 0\nb: *a\nc: *a\nd: &a 1\ne: *a\nf: *a\n",
        ),
        ("b: 1\r\na: 2\n", "a: 2\r\nb: 1\n"),
        ("b: 1\ra: 2\r", "a: 2\rb: 1\r"),
        ("\u{feff}b: 1\na: 2\n", "\u{feff}a: 2\nb: 1\n"),
        ("- b: 1\n  a: 2\n", "- a: 2\n  b: 1\n"),
        (
            "k:\n- b: [1,\n    2]\n  a: !t x\n",
            "k:\n- a: !t x\n  b: [1,\n    2]\n",
        ),
        (
            "m:\n  b: 1\n  a: |\n    t\n\n# c\n  \nz: 1\n",
            "m:\n  a: |\n    t\n  b: 1\n\n# c\n  \nz: 1\n",
        ),
        ("c: 1\nb: |\n  t\na: 1\n  \n", "a: 1\nb: |\n  t\nc: 1\n  \n"),
        ("b: 1\n\na: |\n", "a: |\n\nb: 1\n"),
        ("b: 1\n  \na: 2\n", "a: 2\n  \nb: 1\n"),
        (
            "b: 1\na: 2\nc: |\n  t\n    \n",
            "a: 2\nb: 1\nc: |\n  t\n    \n",
        ),
        (
            "m:\n  z: |\n    t\n  y: 1\nl: 1\n     \nk: 1\n",
            "m:\n  y: 1\n  z: |\n    t\nl: 1\n     \nk: 1\n",
        ),
        ("b: >\n  folded\n\n\na: 1\n", "a: 1\n\n\nb: >\n  folded\n"),
        ("c: 1\nb: 2\nb: 3\na: 4\n", "a: 4\nb: 2\nb: 3\nc: 1\n"),
        ("x: 0\n<<: {y: 1}\n", "<<: {y: 1}\nx: 0\n"),
        ("d:\n  - ? e\n# lead\na: 1\n", "# lead\na: 1\nd:\n  - ? e\n"),
        ("b: [&p 1, *p]\na: 2\n", "a: 2\nb: [&p 1, *p]\n"),
        ("x: &a 1\ny: *a\nb: 0\n", "b: 0\nx: &a 1\ny: *a\n"),
        (
            "b: 1  # ryl disable-line rule:truthy\n# ryl disable-line rule:line-length\na: 2\n",
            "# ryl disable-line rule:line-length\na: 2\nb: 1  # ryl disable-line rule:truthy\n",
        ),
        (
            "z:\n  b: 1\n  a: 2\n\n# about y\n\ny: 0\n",
            "z:\n  a: 2\n  b: 1\n\n# about y\n\ny: 0\n",
        ),
        (
            "b:\n  d: 1\n  c: 2\na: |\n  text\n",
            "a: |\n  text\nb:\n  c: 2\n  d: 1\n",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(fix(input).as_deref(), Some(expected), "input: {input:?}");
        assert_eq!(fix(expected), None, "not idempotent: {expected:?}");
    }
}

#[test]
fn ignored_keys_hold_their_slots_and_locale_ranks_the_rest() {
    let ignored = config("\n    ignored-keys: [\"^x-\"]");
    assert_eq!(
        key_ordering::fix("c: 1\nx-a: 0\nb: 2\na: 3\n", &ignored, &[]).as_deref(),
        Some("a: 3\nx-a: 0\nb: 2\nc: 1\n")
    );
    let cfg = YamlLintConfig::from_yaml_str(
        "locale: en_US.UTF-8\nrules:\n  key-ordering: enable\n",
    )
    .expect("config parses");
    assert_eq!(
        key_ordering::fix(
            "B: 1\na: 2\n",
            &Config::resolve(&cfg, std::path::Path::new("t.yaml")),
            &[]
        )
        .as_deref(),
        Some("a: 2\nB: 1\n")
    );
}

#[test]
fn leaves_unsafe_mappings_unsorted_with_a_reason() {
    let cases = [
        ("{b: 1, a: 2}\n", 1, 8, "flow mappings are not sorted"),
        (
            "!t\nb: 1\na: 2\n",
            3,
            1,
            "the mapping is tagged or part of a key",
        ),
        (
            "? b: 1\n  a: 2\n: v\n",
            2,
            3,
            "the mapping is tagged or part of a key",
        ),
        (
            "&x b: 1\na: 2\n",
            2,
            1,
            "a key is complex, explicit, or has an anchor or tag",
        ),
        (
            "? b\n: 1\na: 2\n",
            3,
            1,
            "a key is complex, explicit, or has an anchor or tag",
        ),
        (
            "b: 1\n# loose\n\na: 2\n",
            4,
            1,
            "a comment between entries is attached to neither",
        ),
        (
            "b: 1\n  # t\n\n  # loose\na: 2\n",
            5,
            1,
            "a comment between entries is attached to neither",
        ),
        (
            "b: |+\n  t\n\na: 1\n",
            4,
            1,
            "an entry ends in a keep-chomping block scalar",
        ),
        (
            "b: 1\na: |\n  t\n\t# about a\n",
            2,
            1,
            "spaces or tabs beside an entry could change a block scalar",
        ),
        (
            "m:\n\t#\n b: 1\n a: |\n  t\n",
            4,
            2,
            "spaces or tabs beside an entry could change a block scalar",
        ),
        (
            "b: 1\n  \na: |\n",
            3,
            1,
            "spaces or tabs beside an entry could change a block scalar",
        ),
        (
            "b: 1\n# ryl disable-line rule:truthy # ryl disable rule:commas\na: 2\n",
            3,
            1,
            "a suppression directive applies inside it",
        ),
        (
            "b: 1  # ryl disable-line rule:key-ordering\na: 2\n",
            2,
            1,
            "a suppression directive applies inside it",
        ),
        (
            "b: 1\n  # ryl disable-line rule:truthy\na: 2\n",
            3,
            1,
            "a suppression directive applies inside it",
        ),
        (
            "k:\n# ryl disable-line rule:truthy\n  b: 1\n  a: 2\n",
            4,
            3,
            "a suppression directive applies inside it",
        ),
        (
            "#@ if x:\nb: 1\n#@ end\na: 2\n",
            4,
            1,
            "an own-line ytt directive sits inside it",
        ),
        (
            "- d: 1\n  # about c\n  c: 2\n",
            3,
            3,
            "an entry's leading comment would land on a `- ` line",
        ),
        (
            "x: &a 1\nb: *a\na: 2\n",
            2,
            1,
            "an anchor or alias would cross a definition of its name",
        ),
        (
            "- &x 0\n- b: *x\n  a: &x 1\n",
            3,
            3,
            "an anchor or alias would cross a definition of its name",
        ),
        (
            "b: &x 1\na: &x 2\n",
            2,
            1,
            "an anchor or alias would cross a definition of its name",
        ),
        (
            "true: first\nTrue: last\n",
            2,
            1,
            "two differently spelled keys load as the same key",
        ),
        (
            "%YAML 1.1\n---\nyes: first\ntrue: last\n",
            4,
            1,
            "two differently spelled keys load as the same key",
        ),
        (
            "9223372036854775808: first\n0x8000000000000000: last\n",
            2,
            1,
            "two differently spelled keys load as the same key",
        ),
        (
            "b: |\n  t\n    \na: 1\n",
            4,
            1,
            "spaces or tabs beside an entry could change a block scalar",
        ),
    ];
    for (input, line, column, reason) in cases {
        assert_eq!(fix(input), None, "input: {input:?}");
        assert_eq!(
            reasons(input),
            vec![(line, column, reason.to_owned())],
            "input: {input:?}"
        );
    }
}

#[test]
fn reports_nothing_for_ordered_suppressed_or_unparsable_input() {
    for input in [
        "a: 1\nb: 2\n",
        "b: 1\na: 2  # ryl disable-line rule:key-ordering\n",
        "b: *missing\n: [\n",
    ] {
        assert_eq!(fix(input), None, "input: {input:?}");
        assert!(reasons(input).is_empty(), "input: {input:?}");
    }
}

#[test]
fn declines_a_sort_that_moves_a_line_into_a_per_line_ignore() {
    let regex = Regex::new("^  b").expect("regex compiles");
    let rules = [key_ordering::ID];
    let per_line = [PerLineRuleApply {
        regex: Some(&regex),
        rules: Some(&rules),
    }];
    let input = "- b: 1\n  a: 2\n";
    assert_eq!(
        key_ordering::fix(input, &config(" enable"), &per_line),
        None
    );
    assert_eq!(
        key_ordering::unfixed(input, &config(" enable"), &per_line)[0].message,
        "the sorted output failed verification"
    );
}

#[test]
fn a_comment_never_becomes_a_first_line_header() {
    for header in ["#cloud-config", "#!/usr/bin/env app"] {
        let input = format!("z: 1\n{header}\na: 2\n");
        assert_eq!(fix(&input), None, "{header}");
    }
}

#[test]
fn a_file_level_comment_never_moves_to_the_first_line() {
    for comment in ["# ryl disable-file", "#!jinja|yaml"] {
        let input = format!("b: 1\n{comment}\na: 2\n");
        assert_eq!(fix(&input), None, "{comment}");
        assert_eq!(
            reasons(&input),
            [(
                3,
                1,
                "a file-level comment would move to the first line".to_owned()
            )]
        );
        let below = format!("---\n{input}");
        assert_eq!(fix(&below), Some(format!("---\n{comment}\na: 2\nb: 1\n")));
    }
}

#[test]
fn moves_a_mapping_entry_that_ends_in_a_bare_dash() {
    assert_eq!(
        fix("c: 1\na:\n  - x\n  -\nb: 2\n").as_deref(),
        Some("a:\n  - x\n  -\nb: 2\nc: 1\n")
    );
    assert_eq!(
        fix("x:\n  d: 1\n  b:\n    -\nx: 2\n").as_deref(),
        Some("x:\n  b:\n    -\n  d: 1\nx: 2\n"),
        "nothing moves between the key and its dash under a shadowed key"
    );
}

#[test]
fn declines_a_sort_that_changes_a_shadowed_block_scalar() {
    let input = "b: |\n  t\na:\n    \nb: 1\n";
    assert_eq!(fix(input), None);
    let reason = "spaces or tabs beside an entry could change a block scalar";
    assert_eq!(reasons(input), [(3, 1, reason.to_owned())]);
}

#[test]
fn block_scalar_headers_ignore_indicators_inside_quoted_keys() {
    for header in ["|2- # note", ">-2 # note", "|2", ">2"] {
        let entry = format!("'b|+#>2#': {header}\n  body\n");
        let input = format!("{entry}a: 1\n");
        assert_eq!(fix(&input), Some(format!("a: 1\n{entry}")), "{header}");
    }
}

#[test]
fn a_first_line_header_another_tool_reads_stays_put() {
    for header in [
        "#cloud-config",
        "#!/usr/bin/env app",
        "\u{feff}#cloud-config",
    ] {
        let input = format!("{header}\n# about users\nusers: []\nhostname: x\n");
        let sorted = format!("{header}\nhostname: x\n# about users\nusers: []\n");
        assert_eq!(fix(&input), Some(sorted), "{header}");
    }
    assert_eq!(
        fix("# cloud notes\nb: 1\na: 2\n").as_deref(),
        Some("a: 2\n# cloud notes\nb: 1\n"),
        "any other comment moves with its entry"
    );
}

#[test]
fn absent_and_block_scalar_keys_stay_in_place() {
    let reason = "a key is complex, explicit, or has an anchor or tag";
    for tail in ["?\n", "? |\nb: x\n", "? |", "?\n:\n? |+\n\n: 1\n"] {
        let input = format!("z: 1\na: 2\n{tail}");
        assert_eq!(fix(&input), None, "{tail:?}");
        assert_eq!(reasons(&input), [(2, 1, reason.to_owned())], "{tail:?}");
    }
    let block_keys = "? |\n  z\n: 1\n? |\n  a\n: 2\n";
    assert_eq!(fix(block_keys), None);
    assert_eq!(reasons(block_keys), [(5, 3, reason.to_owned())]);
}

#[test]
fn a_key_with_no_text_is_reported_at_its_indicator() {
    for (input, at) in [
        ("é: 1\n?\n---\nx\n", (2, 1)),
        ("\u{feff}é: 1\n?\n---\nx\n", (2, 1)),
        ("é: 1\n?  # note\n\n---\nx\n", (2, 1)),
        ("a: 1\n? |\n: 1\n", (2, 1)),
        ("é: 1\n: x\n", (2, 1)),
        ("{é: 1, ? é, : x}\n", (1, 13)),
    ] {
        let found: Vec<_> = key_ordering::check(input, &config(" enable"))
            .into_iter()
            .map(|violation| (violation.line, violation.column))
            .collect();
        assert_eq!(found, [at], "input: {input:?}");
        let explained: Vec<_> =
            reasons(input).into_iter().map(|r| (r.0, r.1)).collect();
        assert_eq!(explained, found, "input: {input:?}");
    }
    let suppressed = "é: 1\n# ryl disable-line rule:key-ordering\n?\n---\nx\n";
    assert_eq!(reasons(suppressed), []);
}

#[test]
fn an_entry_ending_in_an_absent_node_moves_whole() {
    for (input, expected) in [
        (
            "b:\n  ? e\n  :\n# about a\na: 1\n",
            "# about a\na: 1\nb:\n  ? e\n  :\n",
        ),
        ("b:\n  :\na: 1\n", "a: 1\nb:\n  :\n"),
        ("c:\n  ? a\n: x\nb: 1\n", "b: 1\nc:\n  ? a\n: x\n"),
    ] {
        assert_eq!(fix(input).as_deref(), Some(expected), "input: {input:?}");
    }
}

#[test]
fn a_comment_indented_with_a_tab_moves_with_the_entry_above() {
    assert_eq!(
        fix("z: 1\na: 2\n  \t# about a\n").as_deref(),
        Some("a: 2\n  \t# about a\nz: 1\n")
    );
}
