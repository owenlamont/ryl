use crate::common;
use common::cli::ryl_on;

const SPACING: &str =
    "[lint.rules]\nbrackets = 'enable'\nbraces = 'enable'\ncommas = 'enable'\n";

fn lint(config: &str, input: &str) -> (i32, String) {
    let (code, stdout, stderr, _) = ryl_on(
        Some(config),
        input,
        &["check", "--no-cache", "--output-format", "parsable"],
    );
    (code, stdout + &stderr)
}

fn assert_reported(config: &str, input: &str, finding: &str) {
    let (code, output) = lint(config, input);
    assert_eq!(code, 1, "{input:?}: {output}");
    assert!(output.contains(finding), "{input:?}: {output}");
}

#[test]
fn the_required_space_is_not_reported() {
    for input in [
        "[? ]\n",
        "[a, ? ]\n",
        "k: [? ]\n",
        "- [[? ]]\n",
        "{? }\n",
        "{a: 1, ? }\n",
        "[? , a]\n",
        "{? , a: 1}\n",
    ] {
        assert_eq!(lint(SPACING, input), (0, String::new()), "{input:?}");
    }
}

#[test]
fn wider_gaps_are_reported_and_fixed_to_one_space() {
    for (input, finding, fixed) in [
        (
            "[?   ]\n",
            "1:5: [error] too many spaces inside brackets",
            "[? ]\n",
        ),
        (
            "{?  }\n",
            "1:4: [error] too many spaces inside braces",
            "{? }\n",
        ),
        (
            "[?  , a]\n",
            "1:4: [error] too many spaces before comma",
            "[? , a]\n",
        ),
        (
            "[?\t]\n",
            "1:3: [error] too many spaces inside brackets",
            "[? ]\n",
        ),
        (
            "[ ? ]\n",
            "1:2: [error] too many spaces inside brackets",
            "[? ]\n",
        ),
    ] {
        assert_reported(SPACING, input, finding);
        let (code, _, stderr, output) =
            ryl_on(Some(SPACING), input, &["check", "--no-cache", "--fix"]);
        assert_eq!((code, output.as_str()), (0, fixed), "{input:?}: {stderr}");
    }
}

#[test]
fn a_template_elsewhere_in_the_file_does_not_stop_the_fix() {
    let (code, _, stderr, output) = ryl_on(
        Some(SPACING),
        "[ '{{ x }}', ?   ]\n",
        &["check", "--no-cache", "--fix"],
    );
    assert_eq!(
        (code, output.as_str()),
        (0, "['{{ x }}', ? ]\n"),
        "{stderr}"
    );
}

#[test]
fn a_question_mark_that_ends_text_or_has_a_key_earns_no_space() {
    for (input, finding) in [
        ("[a? ]\n", "1:4: [error] too many spaces inside brackets"),
        ("[a ? ]\n", "1:5: [error] too many spaces inside brackets"),
        ("[a? , b]\n", "1:4: [error] too many spaces before comma"),
        ("[? &x ]\n", "1:6: [error] too many spaces inside brackets"),
    ] {
        assert_reported(SPACING, input, finding);
    }
    assert_eq!(lint(SPACING, "[a ?, b]\n"), (0, String::new()));
}

#[test]
fn minimum_spacing_and_forbid_still_apply() {
    let padded = |spaces| {
        format!(
            "[lint.rules.brackets]\nmin-spaces-inside = {spaces}\nmax-spaces-inside = {spaces}\n"
        )
    };
    assert_eq!(lint(&padded(1), "[ ? ]\n"), (0, String::new()));
    assert_reported(&padded(2), "[  ? ]\n", "too few spaces inside brackets");
    for forbid in ["true", "'non-empty'"] {
        let config = format!("[lint.rules.brackets]\nforbid = {forbid}\n");
        let (code, output) = lint(&config, "[? ]\n");
        assert_eq!(code, 1, "{output}");
        assert_eq!(output.lines().count(), 1, "{output}");
        assert!(output.contains("forbidden flow sequence"), "{output}");
    }
}

#[test]
fn format_output_passes_its_own_lint() {
    for expand in ["never", "always"] {
        let config = format!(
            "{SPACING}[format]\nsequence-expand = '{expand}'\nmapping-expand = '{expand}'\n"
        );
        for input in ["[?   ]\n", "{?   }\n", "[? , a]\n", "{? , a: 1}\n"] {
            let (code, _, stderr, output) =
                ryl_on(Some(&config), input, &["format", "--no-cache"]);
            assert_eq!(code, 0, "{input:?}: {stderr}");
            assert_eq!(lint(&config, &output), (0, String::new()), "{output:?}");
        }
    }
}

#[test]
fn a_comma_after_a_lone_question_mark_goes_in_a_file_with_a_template() {
    for gaps in ["? ,", "? , ", "?  ,  ", "?\t,\t", "?   ,   "] {
        for (open, close) in [("[", "]"), ("[[", "]]"), ("[a, ", "]"), ("{k: [", "]}")]
        {
            for expand in ["never", "always"] {
                let config = format!(
                    "{SPACING}[format]\nsequence-expand = '{expand}'\nmapping-expand = '{expand}'\n"
                );
                let rewritten = |template: &str| {
                    let input = format!("t: {template}\nb: {open}{gaps}{close}\n");
                    let (code, _, stderr, output) =
                        ryl_on(Some(&config), &input, &["format", "--no-cache"]);
                    assert_eq!((code, stderr.as_str()), (0, ""), "{input:?}");
                    output
                };
                let plain = rewritten("'y'").replace("'y'", "'{{'");
                assert_eq!(rewritten("'{{'"), plain, "{open}{gaps}{close}");
            }
        }
    }
}
