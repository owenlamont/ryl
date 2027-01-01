use crate::common::cli::ryl_on;

const LINE: &str = "# ryl disable-line rule:quoted-strings";

fn formats_to(config: &str, input: &str, expected: &str) {
    let config = format!("line-length = 30\n[format]\n{config}");
    let (code, _, stderr, output) =
        ryl_on(Some(&config), input, &["format", "--no-cache"]);
    assert_eq!((code, output.as_str()), (0, expected), "{stderr}");
    let (code, _, stderr, _) =
        ryl_on(Some(&config), &output, &["format", "--no-cache", "--check"]);
    assert_eq!(code, 0, "{output:?}: {stderr}");
    crate::property::reference::check_strict_events(input, &output).unwrap();
}

#[test]
fn a_directive_on_either_line_keeps_only_that_strings_quotes() {
    for directive in [LINE, "# ryl disable-line"] {
        formats_to(
            "",
            &format!("a: 'one\n  two'  {directive}\nb:   'three\n  four'\n"),
            &format!("a: 'one\n  two'  {directive}\nb: three four\n"),
        );
        formats_to(
            "",
            &format!("{directive}\na: 'one\n  two'\nb:   2\n"),
            &format!("{directive}\na: 'one\n  two'\nb: 2\n"),
        );
    }
}

#[test]
fn a_region_that_starts_or_ends_inside_a_string_keeps_its_quotes() {
    let (off, on) = ("# ryl disable", "# ryl enable");
    formats_to(
        "",
        &format!(
            "a: ['x',  {off} rule:quoted-strings\n  'one\n  two',  {on} rule:quoted-strings\n  'z']\n"
        ),
        &format!(
            "a: ['x',  {off} rule:quoted-strings\n    'one\n    two',  {on} rule:quoted-strings\n    z]\n"
        ),
    );
    formats_to(
        "",
        &format!("a: 'one\n  two'  {off}\n{on}\nb:   'x'\n"),
        &format!("a: 'one\n  two'  {off}\n{on}\nb: x\n"),
    );
}

#[test]
fn a_per_line_ignore_keeps_a_partly_covered_strings_quotes() {
    let config = "[lint.rules]\ncolons = 'enable'\n\
                  [lint.rules.quoted-strings]\nrequired = false\nquote-type = 'single'\n\
                  [[lint.per-line-ignores]]\nregex = 'two'\nrules = ['quoted-strings']\n";
    let input = "a: \"one\n  two\"\nb:   \"x\"\n";
    let (_, _, stderr, output) =
        ryl_on(Some(config), input, &["check", "--no-cache", "--fix"]);
    assert_eq!(output, "a: \"one\n  two\"\nb: 'x'\n", "{stderr}");
}

#[test]
fn kept_quotes_agree_with_indenting_folding_and_collection_style() {
    formats_to(
        "",
        &format!("a:\n      b: 'one\n         two'  {LINE}\n      c:   2\n"),
        &format!("a:\n  b: 'one\n     two'  {LINE}\n  c: 2\n"),
    );
    formats_to(
        "fold-long-lines = true\n",
        &format!("a: 'one two three four five six seven\n  eight'  {LINE}\n"),
        &format!("a: 'one two three four five\n  six seven\n  eight'  {LINE}\n"),
    );
    formats_to(
        "sequence-style = 'block'\n",
        &format!("a: 'one\n  two'  {LINE}\nb: [x,   'y z']\n"),
        &format!("a: 'one\n  two'  {LINE}\nb:\n  - x\n  - y z\n"),
    );
    formats_to(
        "",
        &format!("? 'one\n  two'  {LINE}\n:   x\n"),
        &format!("? 'one\n  two'  {LINE}\n: x\n"),
    );
}
