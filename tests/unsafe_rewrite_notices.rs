use crate::common;
use common::cli::ryl_on;

const CASES: [(&str, &str); 3] = [
    (
        "---\u{a0}x\n---\nkey:  value\n",
        "1:4 indentation not fixed: cannot format this file safely: parsers disagree on a document marker before a Unicode space",
    ),
    (
        "a: \"one\n  two\"  # ryl disable-line rule:quoted-strings\nb:   2\n",
        "1:4 indentation not fixed: cannot format this file safely: a directive covers only part of this string's quotes",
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
    let config = "[lint.rules]\ncolons = 'enable'\n\
                  [lint.rules.quoted-strings]\nquote-type = 'single'\n";
    let (input, _) = CASES[1];
    let (_, _, stderr, output) =
        ryl_on(Some(config), input, &["check", "--no-cache", "--fix"]);
    assert_eq!(output, input);
    assert!(
        stderr.contains("1:4 skipped by --fix: cannot fix this file safely: a directive covers only part of this string's quotes"),
        "{stderr}"
    );
}
