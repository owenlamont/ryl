//! Inputs `ryl format` once needed a second run for, or lost text from. Each helper
//! checks that a second run changes nothing.

use crate::common;
use crate::property::reference;

const BARE: &str = "[format]\n";
const FLOW: &str = "[format]\nmapping-style = 'flow'\n";
const AUTO_EXPAND: &str =
    "line-length = 24\n[format]\nsequence-expand = 'auto'\nmapping-expand = 'auto'\n";

fn settled(config: &str, input: &str) -> String {
    let format = |text: &str| {
        common::cli::ryl_on(Some(config), text, &["format", "--no-cache"]).3
    };
    let output = format(input);
    assert_eq!(format(&output), output, "a second run changes {input:?}");
    output
}

/// The file written for `input`, which holds the values the reference parser reads
/// from `input`.
fn formatted(config: &str, input: &str) -> String {
    let output = settled(config, input);
    reference::check_strict_events(input, &output).unwrap();
    output
}

/// The file written for an `input` the reference parser rejects, which it now reads.
fn repaired(config: &str, input: &str) -> String {
    assert!(!reference::accepts(input), "{input:?} needs no repair");
    let output = settled(config, input);
    assert!(reference::accepts(&output), "{output:?}");
    output
}

#[test]
fn a_comma_on_its_own_line_after_an_empty_value_settles() {
    let config =
        "line-length = 1\n[format]\nsequence-style = 'flow'\nmapping-style = 'block'\n";
    assert_eq!(formatted(config, "[{a\n  ,\n  }]\n"), "[{a\n}]\n");
}

#[test]
fn a_no_break_space_starting_a_line_is_text_not_indentation() {
    for (input, output) in [
        ("?\n   k\n \u{a0}x\n:\n   v\n", "?\n  k\n \u{a0}x\n:\n  v\n"),
        ("a:\n   k\n \u{a0}x\n", "a:\n  k\n \u{a0}x\n"),
        (
            "a:\n  # ryl disable-line rule:indentation\n    \u{a0} \nb:   1\n",
            "a:\n    # ryl disable-line rule:indentation\n    \u{a0}\nb: 1\n",
        ),
    ] {
        assert_eq!(formatted(BARE, input), output);
    }
}

#[test]
fn flow_and_block_spellings_move_alike_above_a_directive_comment() {
    for (input, output) in [
        (
            " - {a: 1,\n   b: 2 }\n # ryl format-disable\n",
            "- {a: 1,\n   b: 2}\n # ryl format-disable\n",
        ),
        (
            " - a: 1\n   b: 2\n # ryl format-disable\n",
            "- a: 1\n  b: 2\n # ryl format-disable\n",
        ),
    ] {
        assert_eq!(formatted(BARE, input), output);
    }
}

#[test]
fn a_directive_comment_stays_where_the_collection_above_it_is_restyled() {
    let config =
        "line-length = 12\n[format]\nmapping-style = 'flow'\nsequence-style = 'flow'\n";
    assert_eq!(
        formatted(config, " - {a: 1,\n   b: 2 }\n # ryl format-disable\n"),
        "- a: 1\n  b: 2\n # ryl format-disable\n"
    );
}

#[test]
fn format_ignore_covers_the_comment_that_ends_its_node() {
    assert_eq!(
        formatted(
            BARE,
            "p: 0\n# ryl format-ignore\na:\n    b: 1\n      #B\nq:\n    r: 1\n"
        ),
        "p: 0\n# ryl format-ignore\na:\n    b: 1\n      #B\nq:\n  r: 1\n"
    );
}

#[test]
fn a_repair_keeps_each_line_once_beside_a_disabled_region() {
    assert_eq!(
        repaired(
            BARE,
            "-\n  e0:\n# ryl format-disable\n# ryl format-enable\n- [a,\n\tb]\n"
        ),
        "- e0:\n# ryl format-disable\n# ryl format-enable\n- [a,\n   b]\n"
    );
}

#[test]
fn a_blank_block_scalar_keeps_the_tab_line_that_ends_it() {
    for (input, output) in [
        ("a:\n  |\n \t\n# c\n", "a:\n  |\n    \t\n# c\n"),
        ("# c\n\n  \t|+\n", "   # c\n\n  \t|+\n"),
        (
            "- |\n\t\n \n# c\n---\nz:  1\n",
            "- |\n\t\n\n# c\n---\nz: 1\n",
        ),
        (
            "a: |\n \t\nb:  1\n---\nz:  1\n",
            "a: |\n  \t\nb: 1\n---\nz: 1\n",
        ),
        ("- |\n\t\n \t\n # c\n", "- |\n\t\n\n# c\n"),
    ] {
        assert_eq!(formatted(BARE, input), output);
        crate::property::reference::check_events(input, output).unwrap();
    }
}

#[test]
fn the_spaces_of_a_blank_block_scalar_count_from_its_collection() {
    for (input, output) in [
        ("k:\n |\n  \nz:   1\n", "k:\n  |\n  \nz: 1\n"),
        ("-\n   |\n  \n-   z\n", "-\n  |\n  \n- z\n"),
        (" :\n#\n  |\n   \n :\n#\n", ":\n  #\n  |\n  \n:\n#\n"),
        ("k:\n- |-\n  \nz:   1\n", "k:\n  - |-\n    \nz: 1\n"),
        (
            "k:\n- # c\n- |\n  \nz:   1\n",
            "k:\n  -  # c\n  - |\n    \nz: 1\n",
        ),
    ] {
        assert_eq!(formatted(BARE, input), output);
    }
}

#[test]
fn a_comment_below_blank_block_scalar_text_stays_left_of_its_collection() {
    for (input, output) in [
        ("-\n >+2\n   \n# c\n", "-\n  >+2\n   \n# c\n"),
        (
            "- a:\n    |-2\n     \n  # c\n",
            "- a:\n    |-2\n     \n  # c\n",
        ),
    ] {
        reference::check_strict_events(input, output).unwrap();
        assert_eq!(formatted(BARE, input), output);
    }
}

#[test]
fn a_comment_kept_out_of_block_scalar_text_follows_the_next_entry() {
    for (input, output) in [
        ("-\n |2\n # c\n- b\n", "-\n  |2\n# c\n- b\n"),
        ("-\n |2\n   x\n # c\n- b\n", "-\n  |2\n   x\n# c\n- b\n"),
    ] {
        assert_eq!(formatted(BARE, input), output);
    }
}

#[test]
fn a_tab_line_below_a_block_scalar_on_its_own_line_stays_outside() {
    assert_eq!(formatted(BARE, " |-\n \t\n\t\n...\n"), "|-\n  \t\n\n...\n");
    assert_eq!(
        formatted("[format]\ndocument-end = 'add'\n", "k:\n |\n\t\n \n"),
        "k:\n  |\n\t\n\n...\n"
    );
}

#[test]
fn a_strip_chomped_block_scalar_drops_its_blank_lines() {
    assert_eq!(formatted(BARE, "-  k: |1-\n    \n \t\n"), "- k: |1-\n");
}

#[test]
fn a_block_scalar_keeps_its_tab_line_above_a_directive_comment() {
    assert_eq!(
        formatted(
            "indent-width = 1\n[format]\n",
            " a: |\n  x\n\t\n # ryl format-disable\n"
        ),
        "a: |\n x\n\t\n # ryl format-disable\n"
    );
}

#[test]
fn a_tab_line_is_emptied_once_the_comment_below_it_moves_left() {
    let config = "indent-width = 2\n[format]\nmapping-style = 'flow'\nsequence-style = 'block'\n";
    assert_eq!(
        formatted(
            config,
            "- b\n- [b\n ]\n- >\n t\n\t\n #\n#ryl format-disable\n..."
        ),
        "- b\n- - b\n- >\n    t\n\n#\n#ryl format-disable\n..."
    );
}

#[test]
fn a_broken_flow_key_in_a_nested_item_leaves_the_line_limit_measured_at_width_two() {
    assert_eq!(
        settled(
            "line-length = 24\n[format]\nmapping-style = 'flow'\n",
            "? - {\n    a}\n: {aa: {a: [aaaaaa,aa]}}\n"
        ),
        "? - {\n    a}\n:\n  aa: {a: [aaaaaa, aa]}\n"
    );
}

#[test]
fn a_joined_flow_key_leaves_the_width_to_the_next_indented_line() {
    for (input, output) in [
        (
            "? - {\n    a}\n:\n  aa: {a: [aaaaaa,aa]}\n",
            "? - {a}\n:\n  aa: {a: [aaaaaa, aa]}\n",
        ),
        (
            "? - {\n    a}\n:\n  aa: {a: [aaaaaa,aaaa]}\n",
            "? - {a}\n:\n  aa:\n    {a: [aaaaaa, aaaa]}\n",
        ),
    ] {
        assert_eq!(formatted(AUTO_EXPAND, input), output);
    }
    assert_eq!(
        repaired(AUTO_EXPAND, "? - [\n  a]\n:\n  aa: {a: [aaaaaa,aaaa]}\n"),
        "? - [a]\n:\n  aa:\n    {a: [aaaaaa, aaaa]}\n"
    );
}

#[test]
fn a_collection_restyled_above_the_width_line_keeps_that_width() {
    let config =
        "line-length = 18\n[format]\nmapping-style = 'flow'\nsequence-style = 'flow'\n";
    assert_eq!(
        formatted(
            config,
            "a0: {x: [p, q], y: 2}\n? - {\n    a}\n: 1\nc2:\n   - {aa: [aaa, aa]}\n"
        ),
        "a0:\n  x: [p, q]\n  y: 2\n? - {\n    a}\n: 1\nc2:\n  - aa: [aaa, aa]\n"
    );
}

#[test]
fn implicit_pairs_close_after_the_width_line_is_rewritten() {
    let config =
        "line-length = 12\n[format]\nmapping-style = 'flow'\nsequence-style = 'flow'\n";
    assert_eq!(
        formatted(
            config,
            "- {a: 1,\n  b: 2 }\n- - [  # c\n      m]\n- [\n  a: 1,\n  b: 2\n  ]\n"
        ),
        "- a: 1\n  b: 2\n- - [  # c\n    m]\n- - {a: 1}\n  - {b: 2}\n"
    );
}

#[test]
fn a_flow_continuation_line_in_a_nested_item_sets_no_width_and_passes_the_indentation_rule()
 {
    let config =
        "[format]\nmapping-style = 'block'\n[lint.rules]\nindentation = 'enable'\n";
    let output = formatted(
        config,
        "- - [  # c\n    m]\n  - b:\n      c: 1\n---\nx:\n  y: 1\n",
    );
    assert_eq!(
        output,
        "- - [  # c\n    m]\n  - b:\n      c: 1\n---\nx:\n  y: 1\n"
    );
    let (code, _, diagnostics, _) =
        common::cli::ryl_on(Some(config), &output, &["check", "--no-cache"]);
    assert_eq!(code, 0, "{diagnostics}");
}

#[test]
fn a_line_format_may_not_move_does_not_set_the_width() {
    assert_eq!(
        formatted(
            "line-length = 16\n[format]\nmapping-style = 'flow'\n",
            "\tq\n---\n- !l\n e\n-\n k: {a: {b: [aaa]}}\n   #ryl format-disable"
        ),
        "\tq\n---\n- !l\n  e\n- k:\n    a:\n      b: [aaa]\n   #ryl format-disable"
    );
    let pinned_first = "\tq\n---\na:\n    # ryl format-disable\n    - x\n    # ryl format-enable\nz:\n  k: v\n";
    assert_eq!(formatted(BARE, pinned_first), pinned_first);
}

#[test]
fn a_comment_is_placed_once() {
    assert_eq!(
        formatted("indent-width = 1\n[format]\n", "-\n  -\n #\n---\n ---\n"),
        "-\n -\n #\n---\n ---\n"
    );
    for (input, output) in [
        (
            "a:\n g: x\n # c\nb: |\n\t#\n",
            "a: {g: x}\n# c\nb: |\n\t#\n",
        ),
        ("a:\n g: x\n\t# z\n", "a: {g: x}\n# z\n"),
    ] {
        assert_eq!(formatted(FLOW, input), output);
    }
}

#[test]
fn a_tab_led_comment_moves_with_its_document() {
    assert_eq!(formatted(BARE, "  -  x\n \t#\n"), "- x\n#\n");
}

#[test]
fn a_repaired_comment_follows_its_own_document() {
    assert_eq!(
        repaired(BARE, "a:\n  g\n #\n---\nb: {c: 1,\nd: 2}\n"),
        "a:\n  g\n  #\n---\nb: {c: 1,\n    d: 2}\n"
    );
}

#[test]
fn a_comment_below_a_comment_format_may_not_move_settles() {
    for (input, output) in [
        (
            " - {} \n - |\n   t\n\t\n  #ryl format-disable\n\t#ryl format-enable\n #",
            " - {}\n - |\n   t\n\n  #ryl format-disable\n\t#ryl format-enable\n#\n",
        ),
        (
            "#\n :\n#ryl format-disable\n  1\n #ryl format-enable\n#\n :",
            " #\n :\n#ryl format-disable\n  1\n #ryl format-enable\n #\n :\n",
        ),
        (
            "k:\n- a\n# ryl format-disable\n# ryl format-enable\n# c\n",
            "k:\n  - a\n# ryl format-disable\n# ryl format-enable\n# c\n",
        ),
    ] {
        assert_eq!(formatted(BARE, input), output);
    }
}

#[test]
fn a_comment_the_lint_directives_hold_stays_below_its_block_scalar() {
    assert_eq!(
        formatted(
            BARE,
            "- |\n   x\n # yamllint disable rule:comments-indentation\n- y\n"
        ),
        "- |\n    x\n # yamllint disable rule:comments-indentation\n- y\n"
    );
}

#[test]
fn a_repair_keeps_a_comment_level_with_the_item_below_it() {
    let config = "indent-width = 4\n[format]\nsequence-style = 'block'\nmapping-style = 'block'\n";
    assert_eq!(
        repaired(
            config,
            "repos:\n  - repo: a\n    files: y\n\n  # next\n  - repo: b\nk: [a,\n\tb]\n"
        ),
        "repos:\n    - repo: a\n      files: y\n\n    # next\n    - repo: b\nk:\n    - a\n    - b\n"
    );
}

#[test]
fn a_repaired_comment_stays_left_of_the_block_scalar_text_above_it() {
    for (input, output) in [
        (": [a\n] \n: |\n   c\n  #\n", ": [a\n ]\n: |\n  c\n #\n"),
        (
            ": [a\n] \n: |\n   c\n  #\n---\n-",
            ": [a\n ]\n: |\n  c\n #\n---\n-\n",
        ),
    ] {
        assert_eq!(repaired(BARE, input), output);
    }
}

#[test]
fn a_repaired_tab_line_adds_no_break_to_a_block_scalar_without_text() {
    for (input, output) in [
        ("- a: |\n \t\n\n- z\n", "- a: |\n- z\n"),
        ("- a: |\n\n \t\n# c\n- z\n", "- a: |\n\n# c\n- z\n"),
    ] {
        assert_eq!(repaired(BARE, input), output);
    }
}

#[test]
fn check_fix_places_a_comment_after_a_byte_order_mark() {
    let (code, _, diagnostics, output) = common::cli::ryl_on(
        Some("[lint.rules]\ncomments = 'enable'\ncomments-indentation = 'enable'\n"),
        "a: 1\n...\n\u{feff}#bad",
        &["check", "--fix", "--no-cache"],
    );
    assert_eq!(output, "a: 1\n...\n\u{feff}# bad", "{diagnostics}");
    assert_ne!(code, 101, "{diagnostics}");
}

#[test]
fn a_dash_joins_a_flow_value_broken_before_its_comma() {
    assert_eq!(
        formatted(BARE, " -\n     d0: [a\n       ,\n       ]\n"),
        "- d0: [a\n   ]\n"
    );
}

#[test]
fn a_format_directive_in_an_under_indented_flow_collection_skips_the_file() {
    let input = "a:\n b: [\n# ryl format-disable\nx]\n";
    let (_, _, notices, written) =
        common::cli::ryl_on(Some(BARE), input, &["format", "--no-cache"]);
    assert_eq!(written, input);
    assert!(notices.contains(":4:1 skipped by ryl format"), "{notices}");
}

#[test]
fn a_comment_no_pass_may_move_keeps_the_block_scalar_text_to_its_right() {
    let config = "indent-width = 1\n[format]\n";
    for input in [
        "a: |\n  x\n # ryl disable rule:comments-indentation\n",
        "a:\n - |\n     x\n    # ryl disable rule:comments-indentation\n",
        "# ryl disable rule:comments-indentation\na: |\n   x\n  # c\n",
    ] {
        assert_eq!(formatted(config, input), input);
    }
    let (_, _, notices, _) = common::cli::ryl_on(
        Some(config),
        "a: |\n  x\n # ryl disable rule:comments-indentation\n",
        &["format", "--no-cache"],
    );
    assert!(notices.contains(":3:1 indentation not fixed"), "{notices}");
}

#[test]
fn a_tab_line_under_a_block_scalar_with_no_text_is_emptied_where_the_value_holds() {
    let config = "[lint.rules]\ntrailing-spaces = 'enable'\n";
    for (input, fixed) in [
        ("a: |\n\t\n# note\n", "a: |\n\n# note\n"),
        ("a: |1\n\t\n#\n", "a: |1\n\n#\n"),
        ("a: >\n\t\n\t\n# note\n", "a: >\n\n\n# note\n"),
        // A second blank line would be one more line break in the value.
        ("a: |\n\t\n\n# note\n", "a: |\n\t\n\n# note\n"),
        // Under a header on its own line the comment would be text.
        ("a:\n  |\n\t\n  # note\n", "a:\n  |\n\t\n  # note\n"),
    ] {
        let written =
            common::cli::ryl_on(Some(config), input, &["check", "--fix", "--no-cache"])
                .3;
        assert_eq!(written, fixed);
        reference::check_strict_events(input, &written).unwrap();
        assert_eq!(formatted(BARE, input), fixed);
    }
}

#[test]
fn tab_lines_that_end_the_file_stay_where_emptying_them_adds_a_break_to_the_value() {
    let config = "[lint.rules]\ntrailing-spaces = 'enable'\n";
    for (input, fixed) in [
        ("a: |\n\t\n\t\n", "a: |\n\t\n\t\n"),
        ("a: |\n\n\t\n", "a: |\n\n\t\n"),
        ("a: |\n\t\n", "a: |\n\n"),
        ("a: |\n\n\n\t\n", "a: |\n\n\n\n"),
        ("a: >\n\t\n\t\n", "a: >\n\n\n"),
    ] {
        let written =
            common::cli::ryl_on(Some(config), input, &["check", "--fix", "--no-cache"])
                .3;
        assert_eq!(written, fixed);
        reference::check_strict_events(input, &written).unwrap();
    }
    assert_eq!(formatted(BARE, "a: |\n\t\n\t\n"), "a: |\n");
    let held = "# ryl disable rule:empty-lines\na: |\n\t\n\t\n";
    assert_eq!(formatted(BARE, held), held);
}

#[test]
fn a_wide_gap_its_rule_may_not_close_moves_with_its_line_beside_a_converted_collection()
{
    let config = "indent-width = 4\n[format]\nmapping-style = 'flow'\n";
    let kept = "# ryl disable-line rule:hyphens\n";
    for (input, output) in [
        (
            format!("x:\n  y: 1\nl:\n  -   a  {kept}"),
            format!("x: {{y: 1}}\nl:\n    -   a  {kept}"),
        ),
        (
            format!("x:\n  y: 1\nl:\n  -   - a  {kept}"),
            format!("x: {{y: 1}}\nl:\n    -   - a  {kept}"),
        ),
        (
            "x:\n  y: 1\nl:\n  ?   a  # ryl disable-line rule:colons\n  : b\n"
                .to_string(),
            "x: {y: 1}\nl:\n    ?   a  # ryl disable-line rule:colons\n    : b\n"
                .to_string(),
        ),
    ] {
        assert_eq!(formatted(config, &input), output);
    }
}

#[test]
fn text_below_a_gap_its_rule_may_not_close_is_indented_from_the_gap_that_stays() {
    for (input, output) in [
        (
            "x:\n  y: 1\nl:\n  -   |  # ryl disable-line rule:hyphens\n      text\n",
            "x: {y: 1}\nl:\n  -   |  # ryl disable-line rule:hyphens\n        text\n",
        ),
        (
            "x:\n  y: 1\nl:\n  k:   [a,  # ryl disable-line rule:colons\n       b]\n",
            "x: {y: 1}\nl:\n  k:   [a,  # ryl disable-line rule:colons\n        b]\n",
        ),
    ] {
        assert_eq!(formatted(FLOW, input), output);
    }
}

#[test]
fn a_gap_joined_onto_the_dash_above_answers_to_the_directive_on_its_own_line() {
    let kept = "# ryl disable-line rule:colons\n";
    for (input, output) in [
        (
            format!("-\n  ?   a  {kept}  : b\n"),
            format!("- ?   a  {kept}  : b\n"),
        ),
        (
            format!("-\n  ?   - a  {kept}      - c\n  : b\n"),
            format!("- ?   - a  {kept}      - c\n  : b\n"),
        ),
        (
            format!("-\n ?   a  {kept} : b\n"),
            format!("- ?   a  {kept}  : b\n"),
        ),
        (
            format!("-  {kept}  ?   a\n  : b\n"),
            format!("-  {kept}  ? a\n  : b\n"),
        ),
    ] {
        assert_eq!(formatted(BARE, &input), output);
    }
}

#[test]
fn a_gap_before_a_comma_or_a_closer_stays_while_the_rule_that_owns_it_is_disabled() {
    for (rule, item) in [
        ("brackets", "[c, ?   ]"),
        ("commas", "b: [c, ?   , d]"),
        ("braces", "{c: 1, ?   }"),
    ] {
        let kept = format!("{item}  # ryl disable-line rule:{rule}\n");
        assert_eq!(
            formatted("indent-width = 3\n[format]\n", &format!("a:\n  - {kept}")),
            format!("a:\n   - {kept}")
        );
    }
    assert_eq!(
        formatted(
            "[format]\nbrace-spacing = true\n",
            "# ryl disable-line rule:brackets\n{k: [?  ]}\n"
        ),
        "# ryl disable-line rule:brackets\n{ k: [?  ] }\n"
    );
}

#[test]
fn a_gap_on_a_row_joined_one_column_after_its_dash_closes_in_the_same_run() {
    assert_eq!(
        formatted(BARE, "-\n ?  - a\n    - b\n : c\n"),
        "- ? - a\n    - b\n  : c\n"
    );
}

#[test]
fn an_indentation_directive_on_a_blank_line_holds_no_collection() {
    let config = "[format]\nsequence-style = 'block'\n";
    let held = "# ryl disable-line rule:indentation\n";
    for (input, output) in [
        (format!("[x]\n{held}\n"), format!("- x\n{held}")),
        (
            format!("a: [x]\n\n{held}\n\n\n"),
            format!("a:\n  - x\n\n{held}"),
        ),
    ] {
        assert_eq!(formatted(config, &input), output);
    }
}

#[test]
fn spaces_on_a_blank_line_stay_where_trailing_spaces_is_disabled_and_its_document_moves()
 {
    let kept = "# ryl disable-line rule:trailing-spaces\n  \n";
    assert_eq!(
        formatted(BARE, &format!("a:\n    - x\n{kept}")),
        format!("a:\n  - x\n{kept}")
    );
}

#[test]
fn tab_lines_below_an_empty_block_scalar_go_where_the_blank_lines_around_them_do() {
    let deleting = "[format]\nmax-blank-lines = 0\n";
    for input in ["a: |\n\t\n\t\n# c\n", "a: |\n\n\t\n\t\n# c\n"] {
        assert_eq!(formatted(deleting, input), "a: |\n# c\n");
    }
    // Two emptied lines that stay would give the scalar a line break.
    assert_eq!(formatted(BARE, "a: |\n\t\n\t\n# c\n"), "a: |\n\t\n\n# c\n");
    let held = "# ryl disable rule:empty-lines\na: |\n\t\n\t\n# c\n";
    assert_eq!(
        formatted(deleting, held),
        "# ryl disable rule:empty-lines\na: |\n\t\n\n# c\n"
    );
}

#[test]
fn a_document_another_one_pins_to_its_width_keeps_its_flow_collection_on_one_line() {
    let config = "line-length = 24\n[format]\nmapping-expand = 'auto'\n";
    let pinning = "k:\n k: x\nb: word\n  \tx\n---\n";
    let input = format!("{pinning}k: {{a: [aaaaaaaaa, aaaaaaaaaa]}}\n");
    assert_eq!(formatted(config, &input), input);
    assert_eq!(
        formatted(config, "k: {a: [aaaaaaaaa, aaaaaaaaaa]}\n"),
        "k:\n  {\n    a: [aaaaaaaaa, aaaaaaaaaa],\n  }\n"
    );
}

#[test]
fn a_collection_converted_late_stays_flow_in_a_document_pinned_to_another_width() {
    let config = "[format]\nsequence-style = 'block'\n";
    let input = "k:\n k: x\nb: word\n  \tx\n---\na: [x, y]\n---\n- [a, b]\n";
    let (_, _, notices, written) =
        common::cli::ryl_on(Some(config), input, &["format", "--no-cache"]);
    assert_eq!(written, input.replace("- [a, b]", "- - a\n  - b"));
    assert!(
        notices.contains(":6:4 brackets not fixed: cannot convert to block safely"),
        "{notices}"
    );
    assert_eq!(formatted(config, input), written);
}

#[test]
fn a_comment_stays_level_with_the_comment_above_that_no_pass_may_move() {
    assert_eq!(
        formatted(
            "indent-width = 2\n[format]\n",
            "k:\n k: x\n# ryl disable rule:comments-indentation\n# ryl enable\n",
        ),
        "k:\n  k: x\n# ryl disable rule:comments-indentation\n# ryl enable\n"
    );
}

#[test]
fn a_colon_written_straight_before_its_collection_keeps_the_value() {
    assert_eq!(
        formatted(BARE, "? a\n:x: 1\n y: 2\n"),
        "? a\n:x: 1\n y: 2\n"
    );
    assert_eq!(formatted(BARE, "?\n:! :\n"), "?\n:! :\n");
    let flow = "[format]\nsequence-style = 'flow'\n";
    assert_eq!(formatted(flow, "? a\n:x:\n   - 1\n"), "? a\n:x: [1]\n");
    assert_eq!(formatted(flow, "? a\n:- 1\n"), "? a\n: [1]\n");
}

#[test]
fn a_join_that_removes_the_tab_refusing_its_document_lets_the_rest_expand() {
    let config = "indent-width = 2\n[format]\nmapping-style = 'flow'\nsequence-style = 'block'\n";
    assert_eq!(
        formatted(config, "e: [b]\nj:\n a:\n  \tw\n"),
        "e:\n  - b\nj: {a: w}\n"
    );
    let tab_outside_the_join = "s: word\n  \tx\n";
    assert_eq!(
        formatted(
            config,
            &format!("e: [b]\nj:\n a:\n  \tw\n{tab_outside_the_join}")
        ),
        format!("e: [b]\nj: {{a: w}}\n{tab_outside_the_join}")
    );
    let inferred_width = "[format]\nmapping-style = 'flow'\nsequence-style = 'block'\n";
    assert_eq!(
        formatted(inferred_width, "i:\n a: z\ne: [[]]\nj:\n a:\n  \tw\n"),
        "i: {a: z}\ne:\n  - []\nj: {a: w}\n",
        "the join that sets the width comes before the one that removes the tab"
    );
    assert_eq!(
        formatted(inferred_width, "a:\n  - c\ne: [b]\nj:\n  a:\n   \tw\n"),
        "a:\n  - c\ne:\n  - b\nj: {a: w}\n",
        "no other line of the document moves"
    );
}

#[test]
fn a_join_that_removes_the_width_another_document_clashed_with_lets_it_expand() {
    let config = "[format]\nsequence-style = 'flow'\nmapping-style = 'block'\n";
    let tab_keeps_the_document = "k:\n-\nf: {s: 1,\n \t t: 2}\n";
    assert_eq!(
        formatted(
            config,
            &format!("{tab_keeps_the_document}o:\n   - a\n---\nn:\n {{m: 1}}\n")
        ),
        format!("{tab_keeps_the_document}o: [a]\n---\nn:\n  m: 1\n")
    );
}

#[test]
fn a_collection_that_cannot_spread_at_the_kept_width_is_left_without_a_loop() {
    let config = "[format]\nsequence-style = 'block'\nmapping-style = 'flow'\n";
    let kept_at_width_three = "a:\n   - c\ne: [b]\nf: [s,\n \t t]\n---\nn: [[q]]\n";
    assert_eq!(formatted(config, kept_at_width_three), kept_at_width_three);
}

#[test]
fn an_indented_root_flow_mapping_with_a_marker_key_turns_block_with_its_quotes() {
    let config = "[format]\nmapping-style = 'block'\n";
    for (input, output) in [
        (" {\"--- b\": 1}\n", "'--- b': 1\n"),
        (
            "k: 1\n---\n   {a: 1,\n    '... b': 2}\n",
            "k: 1\n---\na: 1\n'... b': 2\n",
        ),
        (" {a: {\"--- b\": 1}}\n", "a:\n  --- b: 1\n"),
    ] {
        assert_eq!(formatted(config, input), output);
    }
}

#[test]
fn comments_below_a_held_comment_take_the_next_content_column() {
    let held = "# ryl disable rule:comments-indentation\n";
    for (width, input, output) in [
        (
            3,
            format!("{held}---\n k:\n    k: |\n     t\n    #\n# ryl enable\n k: x\n"),
            format!("{held}---\nk:\n   k: |\n      t\n    #\n# ryl enable\nk: x\n"),
        ),
        (
            2,
            format!("k:\n   k: x\n     {held} # ryl enable\n # c\nj: w\n"),
            format!("k:\n  k: x\n     {held}# ryl enable\n# c\nj: w\n"),
        ),
        // Emptying the tab line makes the held comment the block scalar's own.
        (
            2,
            format!("k:\n   - |\n     t\n\t\n   {held}   # ryl enable\n"),
            format!("k:\n  - |\n      t\n\n   {held}# ryl enable\n"),
        ),
        (
            2,
            format!("k:\n j: x\n{held} k: |\n #\n# ryl enable\n"),
            format!("k:\n  j: x\n{held}  k: |\n #\n# ryl enable\n"),
        ),
        // The tab before `q` keeps this document's indentation as written.
        (
            2,
            format!(
                "k:\n   j: x\n{held}   k: word\n      \tq\n\t\n    #\n    # ryl enable\n"
            ),
            format!(
                "k:\n   j: x\n{held}   k: word\n      \tq\n\n    #\n# ryl enable\n"
            ),
        ),
    ] {
        let config = format!("indent-width = {width}\n[format]\n");
        assert_eq!(settled(&config, &input), output);
    }
}

#[test]
fn a_dash_in_a_document_a_tab_refuses_keeps_its_mapping_on_the_line() {
    let refused = "- b: word\n     \tx\n";
    for (style, input, output) in [
        ("", "-   b: word\n     \tx\n", refused.to_owned()),
        (
            "mapping-style = 'block'\n",
            "-   {a: {b: 1}}\n-   b: word\n     \tx\n---\n-   {a: 1}\n",
            format!("- {{a: {{b: 1}}}}\n{refused}---\n-\n  a: 1\n"),
        ),
    ] {
        let config = format!("[format]\ndash-on-own-line = true\n{style}");
        assert_eq!(formatted(&config, input), output);
    }
}

#[test]
fn an_indented_document_with_a_broken_quoted_scalar_is_skipped() {
    let input = " a: \"x\\\ny: b\"\n";
    let (_, _, notices, written) =
        common::cli::ryl_on(Some(BARE), input, &["format", "--no-cache"]);
    assert_eq!(written, input);
    assert!(notices.contains("syntax error"), "{notices}");
}
