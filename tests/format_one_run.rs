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
