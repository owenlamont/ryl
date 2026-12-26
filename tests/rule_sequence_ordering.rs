use std::path::Path;

use ryl::config::{Overrides, YamlLintConfig, discover_config};
use ryl::fix::apply_safe_fixes;
use ryl::rules::sequence_ordering::{self, Config};

const WORDS: &str = "[[lint.rules.sequence-ordering.orders]]\npath = '$.words'\n";
const USERS: &str =
    "[[lint.rules.sequence-ordering.orders]]\npath = '$.users'\nby = 'id'\n";
const ROOT: &str = "[[lint.rules.sequence-ordering.orders]]\npath = '$'\n";

fn load(toml: &str) -> YamlLintConfig {
    let overrides = Overrides {
        config_file: None,
        config_data: Some(toml.to_owned()),
    };
    discover_config(&[], &overrides)
        .expect("config loads")
        .config
}

fn fix(toml: &str, input: &str) -> Option<String> {
    let cfg = load(toml);
    sequence_ordering::fix(input, &Config::resolve(&cfg, Path::new("t.yaml")))
}

fn findings(toml: &str, input: &str) -> Vec<(usize, usize, String)> {
    let cfg = load(toml);
    sequence_ordering::check(input, &Config::resolve(&cfg, Path::new("t.yaml")))
        .into_iter()
        .map(|found| (found.line, found.column, found.message))
        .collect()
}

fn assert_sorts(toml: &str, input: &str, expected: &str) {
    assert_eq!(
        fix(toml, input).as_deref(),
        Some(expected),
        "input: {input:?}"
    );
    assert_eq!(fix(toml, expected), None, "not idempotent: {expected:?}");
    assert_eq!(findings(toml, expected), [], "still reported: {expected:?}");
}

#[test]
fn reports_each_entry_that_sorts_before_an_earlier_one() {
    assert_eq!(
        findings(WORDS, "words:\n  - b\n  -  a\n  - c\n  - b\n"),
        [
            (3, 3, "wrong ordering of entry \"a\" in sequence".to_owned()),
            (5, 3, "wrong ordering of entry \"b\" in sequence".to_owned()),
        ]
    );
}

#[test]
fn leaves_unselected_and_short_sequences_alone() {
    for input in [
        "other: [b, a]\nmore:\n  words: [b, a]\n",
        "words: [b]\n",
        "words: [[b]]\n",
        "words: {b: 1, a: 2}\n",
        "words: [b, a\n",
    ] {
        assert_eq!(findings(WORDS, input), [], "input: {input:?}");
        assert_eq!(fix(WORDS, input), None, "input: {input:?}");
    }
}

#[test]
fn moves_each_entry_with_its_comments_and_dash() {
    for (input, expected) in [
        (
            "words:\n  # B.\n  - b  # b note\n    # b trail\n\n  - a\n",
            "words:\n  - a\n\n  # B.\n  - b  # b note\n    # b trail\n",
        ),
        ("words:\n- b\n-  a\n", "words:\n-  a\n- b\n"),
        ("words:\r\n- b\r\n- a", "words:\r\n- a\r\n- b"),
        (
            "words:\n  - |\n    b\n    c\n  - >-\n    a\n",
            "words:\n  - >-\n    a\n  - |\n    b\n    c\n",
        ),
        (
            "words:\n  - # B.\n    b\n  -\n    a\n",
            "words:\n  -\n    a\n  - # B.\n    b\n",
        ),
        (
            "x: &a 1\nwords:\n  - \"b\n    c\"\n  - a\ny: *a\n",
            "x: &a 1\nwords:\n  - a\n  - \"b\n    c\"\ny: *a\n",
        ),
    ] {
        assert_sorts(WORDS, input, expected);
    }
    assert_sorts(
        USERS,
        "users:\n  -  id: z\n     n: 1\n  - # A.\n    n: 2\n    id: a\n",
        "users:\n  - # A.\n    n: 2\n    id: a\n  -  id: z\n     n: 1\n",
    );
    assert_sorts(
        USERS,
        "users:\n- {id: a, v: &x 0}\n- {id: c, v: *x}\n- {id: b, v: *x}\n",
        "users:\n- {id: a, v: &x 0}\n- {id: b, v: *x}\n- {id: c, v: *x}\n",
    );
    assert_sorts(
        USERS,
        "users:\n- id: b\n  :\n- id: a\n",
        "users:\n- id: a\n- id: b\n  :\n",
    );
    assert_sorts(ROOT, "\u{feff}- b\n- a\n", "\u{feff}- a\n- b\n");
}

#[test]
fn keeps_the_enclosing_dash_in_place() {
    let nested = "[[lint.rules.sequence-ordering.orders]]\npath = '$[*]'\n";
    assert_sorts(nested, "- - b\n  - a\n- - c\n", "- - a\n  - b\n- - c\n");
}

#[test]
fn sorts_parents_and_children_in_one_run() {
    let nested = format!(
        "{USERS}[[lint.rules.sequence-ordering.orders]]\npath = '$.users[*].words'\n"
    );
    assert_sorts(
        &nested,
        "users:\n  - id: z\n    words: \n      - b\n      - a\n  - id: a\n    words:\n    - d\n    - c\n",
        "users:\n  - id: a\n    words:\n    - c\n    - d\n  - id: z\n    words: \n      - a\n      - b\n",
    );
}

#[test]
fn compares_decoded_text_stably_whatever_the_type() {
    for (input, expected) in [
        ("words: \n- 9\n- 10\n", "words: \n- 10\n- 9\n"),
        ("words:\n- 11\n- 011\n", "words:\n- 011\n- 11\n"),
        (
            "words:\n- b\n- \"\\x61\"\n- 'B'\n",
            "words:\n- 'B'\n- \"\\x61\"\n- b\n",
        ),
        (
            "words:\n- ~\n- null\n- a\n- # empty\n-\n",
            "words:\n- # empty\n-\n- a\n- null\n- ~\n",
        ),
        (
            "words:\n- b # 1\n- 'b' # 2\n- a\n- b # 3\n",
            "words:\n- a\n- b # 1\n- 'b' # 2\n- b # 3\n",
        ),
    ] {
        assert_sorts(WORDS, input, expected);
    }
}

#[test]
fn locale_ranks_letters_before_case() {
    let input = "words:\n- B\n- a\n";
    assert_eq!(findings(WORDS, input), []);
    assert_sorts(
        &format!("locale = 'en_US.UTF-8'\n{WORDS}"),
        input,
        "words:\n- a\n- B\n",
    );
}

#[test]
fn first_matching_orders_entry_wins() {
    let by_name =
        "[[lint.rules.sequence-ordering.orders]]\npath = '$.*'\nby = 'name'\n";
    let input = "users:\n- {id: b, name: a}\n- {id: a, name: b}\n";
    assert_eq!(findings(&format!("{by_name}{USERS}"), input), []);
    assert_sorts(
        &format!("{USERS}{by_name}"),
        input,
        "users:\n- {id: a, name: b}\n- {id: b, name: a}\n",
    );
}

#[test]
fn reports_why_a_sequence_stays_unsorted() {
    let first = "wrong ordering of entry \"a\" in sequence; not sorted automatically: ";
    for (toml, input, line, column, reason) in [
        (
            WORDS,
            "words: [b, a]\n",
            1,
            12,
            "flow sequences are not sorted",
        ),
        (
            WORDS,
            "words: !t\n- b\n- a\n",
            3,
            1,
            "the sequence is tagged or part of a key",
        ),
        (
            WORDS,
            "? words\n: - b\n  - a\n",
            3,
            3,
            "the sequence starts on the line of a `:` indicator",
        ),
        (
            WORDS,
            "words:\n- b\n# loose\n\n- a\n",
            5,
            1,
            "a comment between entries is attached to neither",
        ),
        (
            WORDS,
            "words:\n- |+\n  b\n\n- a\n",
            5,
            1,
            "an entry ends in a keep-chomping block scalar",
        ),
        (
            WORDS,
            "words:\n- b\n# ryl disable rule:truthy\n- a\n",
            4,
            1,
            "a suppression directive applies inside it",
        ),
        (
            WORDS,
            "words:\n- b\n#@ x\n- a\n",
            4,
            1,
            "an own-line ytt directive sits inside it",
        ),
        (WORDS, "words:\n- !t b\n- a\n", 3, 1, "an entry has a tag"),
        (
            USERS,
            "users:\n- {id: b, v: &x 1}\n- {id: a, v: *x}\n",
            3,
            1,
            "an anchor or alias would cross a definition of its name",
        ),
        (
            "[[lint.rules.sequence-ordering.orders]]\npath = '$[*]'\n",
            "- - b\n  # A.\n  - a\n",
            3,
            3,
            "an entry's leading comment would land on a `- ` line",
        ),
        (
            ROOT,
            "- b\n# ryl disable-file\n- a\n",
            3,
            1,
            "a file-level comment would move to the first line",
        ),
        (
            ROOT,
            "- b\n#!jinja|yaml\n- a\n",
            3,
            1,
            "a file-level comment would move to the first line",
        ),
        (
            WORDS,
            "words: &w\n- b\n- a\n",
            3,
            1,
            "an alias can repeat the anchored node it sits in",
        ),
        (
            "[[lint.rules.sequence-ordering.orders]]\npath = '$.s.*'\nby = 'id'\n",
            "s:\n  <<:\n  - id: b\n  - id: a\n",
            4,
            3,
            "a merge key reads it in order",
        ),
    ] {
        assert_eq!(
            findings(toml, input),
            [(line, column, format!("{first}{reason}"))],
            "input: {input:?}"
        );
        assert_eq!(fix(toml, input), None, "input: {input:?}");
    }
}

#[test]
fn reports_a_sequence_whose_entries_cannot_be_compared() {
    let first = "sequence entry cannot be compared; not sorted automatically: ";
    for (toml, input, line, reason) in [
        (WORDS, "words:\n- a\n- b\n- [c]\n", 4, "it is a sequence"),
        (
            WORDS,
            "words:\n- a\n- {b: 1}\n",
            3,
            "it is a mapping, which needs `by` in the `orders` entry",
        ),
        (WORDS, "x: &x 1\nwords:\n- a\n- *x\n", 4, "it is an alias"),
        (
            USERS,
            "users:\n- id: a\n- b\n",
            3,
            "it is not a mapping with the key `id`",
        ),
        (USERS, "users:\n- id: a\n- {}\n", 3, "it has no `id` key"),
        (
            USERS,
            "x: &x {id: b}\nusers:\n- id: a\n- <<: *x\n",
            4,
            "it has no `id` key",
        ),
        (
            USERS,
            "users:\n- id: a\n- id: b\n  'id': c\n",
            3,
            "it has more than one `id` key",
        ),
        (
            USERS,
            "users:\n- id: a\n- id: [b]\n",
            3,
            "its `id` is not an untagged plain or quoted value",
        ),
        (
            USERS,
            "users:\n- id: a\n- id: |\n    b\n",
            3,
            "its `id` is not an untagged plain or quoted value",
        ),
        (
            USERS,
            "users:\n- id: a\n- id: !t b\n",
            3,
            "its `id` is not an untagged plain or quoted value",
        ),
        (
            USERS,
            "users:\n- id: a\n- !t id: b\n",
            3,
            "its `id` is not an untagged plain or quoted value",
        ),
    ] {
        assert_eq!(
            findings(toml, input),
            [(line, 1, format!("{first}{reason}"))],
            "input: {input:?}"
        );
        assert_eq!(fix(toml, input), None, "input: {input:?}");
    }
}

#[test]
fn declines_a_sort_the_output_check_rejects() {
    let ignored = "[[lint.rules.sequence-ordering.orders]]\npath = '$[*]'\n\
                   [[lint.per-line-ignores]]\nregex = '^- - a'\nrules = ['sequence-ordering']\n";
    let input = "- - b\n  - a\n";
    assert_eq!(fix(ignored, input), None, "a line moved into an ignore");
    let unverified = "wrong ordering of entry \"a\" in sequence; \
                      not sorted automatically: the sorted output failed verification";
    assert_eq!(findings(ignored, input), [(2, 3, unverified.to_owned())]);
}

#[test]
fn schema_modelines_stay_put_when_directives_are_on() {
    let root = "[lint.rules.schema]\ndirectives = true\n\
                [[lint.rules.sequence-ordering.orders]]\npath = '$'\n";
    let input = "# yaml-language-server: $schema=none\n- b\n- a\n";
    assert_eq!(
        findings(root, input),
        [(
            3,
            1,
            "wrong ordering of entry \"a\" in sequence; not sorted automatically: \
             schema modelines must stay attached to their document"
                .to_owned()
        )]
    );
}

#[test]
fn sorts_text_the_truthy_fix_rewrites_in_the_same_run() {
    let cfg = load(&format!("[lint.rules.truthy]\n{WORDS}"));
    let input = "words:\n- True\n- apple\n";
    assert_eq!(
        apply_safe_fixes(input, &cfg, Path::new("t.yaml"), Path::new(".")),
        "words:\n- apple\n- true\n"
    );
}

#[test]
fn a_first_line_header_another_tool_reads_stays_put() {
    assert_sorts(
        ROOT,
        "#cloud-config\n# about b\n- b\n- a\n",
        "#cloud-config\n- a\n# about b\n- b\n",
    );
}

#[test]
fn reports_without_sorting_in_a_file_with_an_undeclared_alias() {
    let unsorted = "wrong ordering of entry \"a\" in sequence; \
                    not sorted automatically: the file has an undeclared alias";
    let cases = [
        ("words:\n  - b\n  - a\nk: *x\n", 3, unsorted),
        ("k: *x\nwords:\n  - b\n  - a\n", 4, unsorted),
        (
            "words:\n  - b\n  - *x\n  - a\n",
            3,
            "sequence entry cannot be compared; not sorted automatically: it is an alias",
        ),
    ];
    for (input, line, message) in cases {
        assert_eq!(findings(WORDS, input), [(line, 3, message.to_owned())]);
        assert_eq!(fix(WORDS, input), None, "{input:?}");
    }
}

#[test]
fn leaves_a_syntax_error_to_the_parser() {
    for input in [
        "words:\n  - b\n  - a\nk: [1\n",
        "words:\n  - b\n  - a\nk: *x\n- y\n",
    ] {
        assert_eq!(findings(WORDS, input), [], "{input:?}");
    }
}

#[test]
fn checks_a_mapping_whose_explicit_key_has_no_text() {
    for input in ["?\n", "? |\nz: x\n", "- ?\n", "?\n? |"] {
        assert_eq!(findings(WORDS, input), [], "{input:?}");
        assert_eq!(fix(WORDS, input), None, "{input:?}");
    }
}

#[test]
fn a_tilde_names_only_a_written_tilde_key() {
    let tilde = "[[lint.rules.sequence-ordering.orders]]\npath = \"$['~']\"\n";
    let by_tilde = "[[lint.rules.sequence-ordering.orders]]\npath = '$'\nby = '~'\n";
    assert_eq!(fix(tilde, "?\n:\n- b\n- a\n"), None);
    assert_sorts(tilde, "~:\n- b\n- a\n", "~:\n- a\n- b\n");
    assert_eq!(fix(by_tilde, "- ?\n  : b\n- ?\n  : a\n"), None);
    assert_sorts(by_tilde, "- ~: b\n- ~: a\n", "- ~: a\n- ~: b\n");
}

#[test]
fn an_item_with_an_alias_as_a_key_cannot_be_compared() {
    let message = "sequence entry cannot be compared; not sorted automatically: \
                   it has an alias as a key";
    for (input, line) in [
        ("users:\n- &k id: z\n  *k : 0\n- id: a\n", 2),
        ("users:\n- id: z\n  k: &k x\n- ? *k\n  : 0\n  id: a\n", 4),
    ] {
        assert_eq!(findings(USERS, input), [(line, 1, message.to_owned())]);
        assert_eq!(fix(USERS, input), None, "{input:?}");
    }
    assert_sorts(
        USERS,
        "x: &x {k: 1}\nusers:\n- id: z\n  <<: *x\n- <<: *x\n  id: a\n",
        "x: &x {k: 1}\nusers:\n- <<: *x\n  id: a\n- id: z\n  <<: *x\n",
    );
}

#[test]
fn spaces_or_tabs_beside_an_entry_never_change_a_block_scalar() {
    for (toml, input) in [
        (ROOT, "- b\n  \n- |\n"),
        (ROOT, "- b\n\t\n- |\n"),
        (ROOT, "- b\n- |\n  a\n\t# about a\n"),
        (ROOT, "- |\n  b\n- >\n  a\n   \n"),
        (ROOT, "- b\n- |\n  c\n-\n    \n"),
        (WORDS, "words:\n\t#\n - z\n - |\n  a\n"),
        (WORDS, "words:\n\t#\n - z\n - |\n  b\n - a\n"),
    ] {
        assert_eq!(fix(toml, input), None, "{input:?}");
        let message = &findings(toml, input)[0].2;
        assert!(
            message.ends_with(
                "spaces or tabs beside an entry could change a block scalar"
            ),
            "{input:?}: {message}"
        );
    }
    assert_sorts(ROOT, "- b\n\n- |\n", "- |\n\n- b\n");
    assert_sorts(ROOT, "- b\n  \n- a\n", "- a\n  \n- b\n");
}

#[test]
fn a_comment_never_becomes_a_first_line_header() {
    for header in ["#cloud-config", "#!/usr/bin/env app"] {
        let input = format!("- z\n{header}\n- a\n");
        assert_eq!(fix(ROOT, &input), None, "{header}");
    }
}

#[test]
fn a_comment_indented_with_a_tab_moves_with_the_entry_above() {
    assert_sorts(
        ROOT,
        "- z\n- a\n  \t# about a\n",
        "- a\n  \t# about a\n- z\n",
    );
}

#[test]
fn an_empty_keep_scalar_ending_the_file_stays_last() {
    let input = "- z\n- |+\n";
    assert_eq!(fix(ROOT, input), None);
    assert!(
        findings(ROOT, input)[0].2.contains("keep-chomping"),
        "{input:?}"
    );
}

#[test]
fn an_explicit_standard_tag_does_not_stop_a_sort() {
    assert_sorts(ROOT, "!!seq\n- z\n- a\n", "!!seq\n- a\n- z\n");
}

#[test]
fn an_array_nested_under_an_anchored_ancestor_stays_in_place() {
    let nested =
        "[[lint.rules.sequence-ordering.orders]]\npath = '$.parent.group.words'\n";
    let input = "parent:\n  group: &p\n    words:\n    - z\n    - a\ncopy: *p\n";
    assert_eq!(fix(nested, input), None);
    let deeper = "parent: &p\n  group:\n    words:\n    - z\n    - a\ncopy: *p\n";
    assert_eq!(fix(nested, deeper), None);
}
