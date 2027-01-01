use crate::common;
use common::cli::ryl_on;

const CASES: [(&str, &str); 2] = [
    (
        "---\u{a0}x\n---\nkey:  value\n",
        "1:4 indentation not fixed: cannot format this file safely: parsers disagree on a document marker before a Unicode space",
    ),
    (
        "a:  1\n--- >2+\n  word\n\n ",
        "5:2 indentation not fixed: cannot format this file safely: a final line break would change the block scalar above it",
    ),
];

#[test]
fn format_says_why_it_leaves_a_whole_file_alone() {
    for (input, notice) in CASES {
        let (_, _, stderr, output) =
            ryl_on(Some("[format]\n"), input, &["format", "--no-cache"]);
        assert_eq!(output, input);
        assert!(stderr.contains(notice), "{input:?}: {stderr}");
        let (code, _, _, _) = ryl_on(
            Some("[format]\n"),
            input,
            &["format", "--no-cache", "--check"],
        );
        assert_eq!(code, 1, "{input:?}");
    }
}

#[test]
fn fix_says_why_it_leaves_a_whole_file_alone() {
    let (input, _) = CASES[0];
    let (_, _, stderr, output) = ryl_on(
        Some("[lint.rules]\ncolons = 'enable'\n"),
        input,
        &["check", "--no-cache", "--fix"],
    );
    assert_eq!(output, input);
    assert!(
        stderr.contains("1:4 skipped by --fix: cannot fix this file safely: parsers disagree on a document marker before a Unicode space"),
        "{stderr}"
    );
}

#[test]
fn a_refusal_after_lines_were_joined_points_into_the_file_as_written() {
    let long = "a".repeat(1020);
    for (input, place) in [
        (
            "a: \"one\\\n  two\"\n--- >2+\n  word\n\n ".to_string(),
            ":6:2 ",
        ),
        (
            format!("a: one\n  two\nb: {{? é : 1, [b,{long}]: v}}\n"),
            ":2:14 ",
        ),
    ] {
        let (_, _, stderr, output) = ryl_on(
            Some("[format]\nprose-wrap = 'never'\n"),
            &input,
            &["format", "--no-cache"],
        );
        assert!(stderr.contains(place), "{output:?}: {stderr}");
    }
}
