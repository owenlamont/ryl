//! Inputs `ryl format` once needed a second run for, or lost text from. Each helper
//! checks that a second run changes nothing.

use crate::common;
use crate::property::reference;

const BARE: &str = "[format]\n";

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
fn a_no_break_space_starting_a_continuation_line_keeps_its_indent() {
    for (input, output) in [
        ("?\n   k\n \u{a0}x\n:\n   v\n", "?\n  k\n \u{a0}x\n:\n  v\n"),
        ("a:\n   k\n \u{a0}x\n", "a:\n  k\n \u{a0}x\n"),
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
        ("a:\n  |\n \t\n# c\n", "a:\n  |\n \t\n# c\n"),
        ("# c\n\n  \t|+\n", "   # c\n\n  \t|+\n"),
        (
            "- |\n\t\n \n# c\n---\nz:  1\n",
            "- |\n\t\n\n# c\n---\nz: 1\n",
        ),
        (
            "a: |\n \t\nb:  1\n---\nz:  1\n",
            "a: |\n \t\nb: 1\n---\nz: 1\n",
        ),
        ("- |\n\t\n \t\n # c\n", "- |\n\t\n\n# c\n"),
    ] {
        assert_eq!(formatted(BARE, input), output);
    }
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
