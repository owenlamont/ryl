use crate::common;
use common::cli::ryl_on;

const SPACING: &str = "[lint.rules]\nbrackets = 'enable'\nbraces = 'enable'\n";

fn lint(config: &str, input: &str) -> (i32, String) {
    let (code, stdout, stderr, _) = ryl_on(
        Some(config),
        input,
        &["check", "--no-cache", "--output-format", "parsable"],
    );
    (code, stdout + &stderr)
}

fn rewritten(config: &str, input: &str, command: &[&str]) -> String {
    let (code, _, stderr, output) = ryl_on(Some(config), input, command);
    assert_eq!(code, 0, "{input:?}: {stderr}");
    output
}

#[test]
fn a_space_after_text_ending_in_a_hash_is_reported_and_removed() {
    for (input, finding, fixed) in [
        (
            "[a# ]\n",
            "1:4: [error] too many spaces inside brackets",
            "[a#]\n",
        ),
        (
            "{a: b# }\n",
            "1:7: [error] too many spaces inside braces",
            "{a: b#}\n",
        ),
        (
            "[é# ]\n",
            "1:4: [error] too many spaces inside brackets",
            "[é#]\n",
        ),
    ] {
        let (code, output) = lint(SPACING, input);
        assert_eq!(code, 1, "{input:?}: {output}");
        assert!(output.contains(finding), "{input:?}: {output}");
        for command in [
            &["check", "--no-cache", "--fix"][..],
            &["format", "--no-cache"],
        ] {
            assert_eq!(rewritten(SPACING, input, command), fixed, "{command:?}");
        }
    }
}

#[test]
fn a_minimum_applies_after_text_ending_in_a_hash() {
    let config =
        "[lint.rules.brackets]\nmin-spaces-inside = 1\nmax-spaces-inside = 1\n";
    let (code, output) = lint(config, "[ a#]\n");
    assert_eq!(code, 1, "{output}");
    assert!(
        output.contains("1:5: [error] too few spaces inside brackets"),
        "{output}"
    );
    let fixed = rewritten(config, "[ a#]\n", &["check", "--no-cache", "--fix"]);
    assert_eq!(fixed, "[ a# ]\n");
}

#[test]
fn quoting_text_ending_in_a_hash_settles_in_one_format_run() {
    let config = "[lint.rules.quoted-strings]\nquote-type = 'any'\nrequired = true\n";
    let format = &["format", "--no-cache"];
    assert_eq!(rewritten(config, "[a# ]\n", format), "['a#']\n");
}

#[test]
fn a_comment_before_a_closing_bracket_keeps_its_spacing() {
    for input in [
        "[a  # c\n]\n",
        "[a  #\n]\n",
        "[  # c\n]\n",
        "{a: b  # c }\n}\n",
    ] {
        assert_eq!(lint(SPACING, input), (0, String::new()), "{input:?}");
        assert_eq!(
            rewritten(SPACING, input, &["check", "--no-cache", "--fix"]),
            input
        );
    }
}
