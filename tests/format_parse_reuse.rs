use std::path::Path;

use ryl::config::YamlLintConfig;
use ryl::format::format_str;
use ryl::rules::{braces, commas, empty_lines, trailing_spaces};

#[test]
fn comment_punctuation_and_finishing_edits_share_unicode_lines() {
    assert_format(
        "é : { a :  [ x,y ] } #note  \n\n\n",
        "é: {a: [x, y]}  # note\n",
        "max-blank-lines = 0\n",
    );
}

#[test]
fn finishing_reanalyzes_whitespace_only_lines_before_blank_limits() {
    assert_format(
        "é: x  \n  \n\nnext: y  \n",
        "é: x\nnext: y\n",
        "max-blank-lines = 0\n",
    );
}

#[test]
fn scalar_protection_tracks_spacing_quote_and_header_edits() {
    assert_format(
        "a: 'é'\nb: {  c: [ 1,2 ] }\ns: |+\n  value #body\n  \n\n",
        "a: é\nb: {c: [1, 2]}\ns: |+\n  value #body\n\n\n",
        "",
    );
}

#[test]
fn scalar_quote_plans_preserve_flow_context_and_feed_layout() {
    assert_format("a: \"é\tvalue\"\n", "a: é\tvalue\n", "");
    assert_format(
        "é: \"café \\\"quoted\\\"\"\nflow: {\"é\":x, 'café': \"café \\\"quoted\\\"\", apostrophe: 'café''s: value', list: \"café [value]\"}\nrepeated: \"café \\\"quoted\\\"\"\ns: |+\n  value\n  \n",
        "é: café \"quoted\"\nflow: {é: x, café: café \"quoted\", apostrophe: \"café's: value\", list: 'café [value]'}\nrepeated: café \"quoted\"\ns: |+\n  value\n\n",
        "",
    );
}

#[test]
fn settled_quote_keys_keep_a_quote_dependent_colon() {
    assert_format(
        "flow: {\"é\":x} # ryl disable-line rule:colons\n",
        "flow: {'é':x}  # ryl disable-line rule:colons\n",
        "",
    );
}

#[test]
fn line_leading_marker_strings_keep_load_bearing_quotes() {
    for input in [
        "\"--- 'quoted'\"\n",
        "\u{feff}\"--- 'quoted'\"\n",
        "first: value\n...\n\"--- 'quoted'\"\n",
    ] {
        assert_format(input, input, "");
    }
}

#[test]
fn multibyte_text_before_block_scalar_keeps_its_blank_lines() {
    assert_format(
        "a: é
s: |+
  value


",
        "a: é
s: |+
  value


",
        "",
    );
}

#[test]
fn collection_conversion_refreshes_scalar_protection() {
    assert_format(
        "a:\n  - 'é'\n  - two\ns: |+\n  value\n  \n\n",
        "a: [é, two]\ns: |+\n  value\n\n\n",
        "sequence-style = 'flow'\nmapping-style = 'flow'\n",
    );
}

#[test]
fn folding_refreshes_scalar_protection_for_the_next_pass() {
    let cfg = YamlLintConfig::from_toml_str(
        "indent-width = 2\nline-length = 16\n[format]\nfold-long-lines = true\n",
    )
    .unwrap();
    let source = "a: 'é'\nb: aaa bbb ccc ddd eee\ns: |+\n  value\n  \n\n";
    let expected = "a: é\nb: aaa bbb ccc\n  ddd eee\ns: |+\n  value\n\n\n";
    let formatted = format_str(source, &cfg, Path::new("unicode.yaml"), &[]);
    assert_eq!(formatted, expected);
    assert_eq!(
        format_str(&formatted, &cfg, Path::new("unicode.yaml"), &[]),
        expected
    );
}

#[test]
fn partial_scalar_events_still_protect_punctuation() {
    let source = "a: ['x,y',z]\nb: {  k: 'a,b'  }\n---\nbad: [\n";
    assert_eq!(
        commas::fix(source, &commas::Config::new(0, 1, 1)).unwrap(),
        "a: ['x,y', z]\nb: {  k: 'a,b'  }\n---\nbad: [\n"
    );
    assert_eq!(
        braces::fix(
            source,
            &braces::Config::new(braces::Forbid::None, 0, 0, 0, 0)
        )
        .unwrap(),
        "a: ['x,y',z]\nb: {k: 'a,b'}\n---\nbad: [\n"
    );
    assert_eq!(trailing_spaces::fix(source), None);
    assert_eq!(
        empty_lines::fix(source, &empty_lines::Config::new(0, 0, 0)),
        None
    );
    assert_format(source, source, "");
}

#[test]
fn reconciled_quote_edit_refreshes_protected_scalars() {
    assert_format(
        "a: 'é'  # ryl disable-line rule:quoted-strings\nb: 'é'\ns: |+\n  value\n  \n\n",
        "a: 'é'  # ryl disable-line rule:quoted-strings\nb: é\ns: |+\n  value\n\n\n",
        "",
    );
}

#[test]
fn newline_and_document_marker_edits_refresh_protected_scalars() {
    assert_format(
        "a: 'é'\r\ns: |+\r\n  value\r\n  \r\n\r\n",
        "---\na: é\ns: |+\n  value\n\n\n...\n",
        "document-start = 'add'\ndocument-end = 'add'\n",
    );
}

const BLOCK: &str = "sequence-style = \"block\"\n";

fn assert_format(source: &str, expected: &str, settings: &str) {
    let cfg = YamlLintConfig::from_toml_str(&format!(
        "indent-width = 2\n[format]\n{settings}"
    ))
    .unwrap();
    let formatted = format_str(source, &cfg, Path::new("unicode.yaml"), &[]);
    assert_eq!(formatted, expected);
    assert_eq!(
        format_str(&formatted, &cfg, Path::new("unicode.yaml"), &[]),
        expected
    );
}

#[test]
fn spaces_after_an_explicit_key_without_a_value_are_removed_in_one_run() {
    for (input, output) in [
        ("? x\n ", "? x\n"),
        ("?\n ", "?\n"),
        ("- ? x\n ", "- ? x\n"),
        ("? - a\n  ", "? - a\n"),
        ("? x\n\n ", "? x\n"),
    ] {
        assert_format(input, output, "");
    }
}

#[test]
fn comments_above_a_block_scalar_header_align_in_one_run() {
    for (input, output) in [
        (" -\n#\n  |", "-\n  #\n  |\n"),
        (" :\n#\n  |", ":\n  #\n  |\n"),
        ("-\n#\n  |+\n\n", "-\n  #\n  |+\n\n"),
    ] {
        assert_format(input, output, "");
    }
}

#[test]
fn comments_between_moved_flow_lines_align_in_one_run() {
    for (input, output) in [
        ("[\n :\n #\na]", "[\n  :\n    #\n    a]\n"),
        ("[\n ?\n #\na]", "[\n  ?\n    #\n    a]\n"),
        ("{\n :\n #\nq}", "{\n  :\n    #\n    q}\n"),
    ] {
        assert_format(input, output, "");
    }
}

#[test]
fn comment_after_a_removed_comma_aligns_in_one_run() {
    for (input, output) in [
        ("{:\n, #\n}", "{:\n#\n}\n"),
        ("[?\n, #\n]", "[?\n#\n]\n"),
        ("[q\n, #c\n]", "[q\n# c\n]\n"),
        ("[\n n\n,\t #\n]", "[\n  n\n  #\n]\n"),
        ("[q\n,    #c\n]", "[q\n# c\n]\n"),
    ] {
        assert_format(input, output, "");
    }
    assert_format("- [q\n , #c\n ]\n- [r]", "- [q\n # c\n ]\n- - r\n", BLOCK);
}

#[test]
fn a_document_without_a_marker_starts_after_the_end_marker_before_it() {
    for (input, output) in [
        ("[]\n...\n#\n ---", "---\n[]\n...\n---\n #\n ---\n"),
        (" ---\n...\n |\n#", "---\n ---\n...\n---\n|\n  #\n"),
        (" ---\n...\n #\n a", "---\n ---\n...\n---\n#\na\n"),
    ] {
        assert_format(input, output, "document-start = \"add\"\n");
    }
}

#[test]
fn every_dash_of_a_line_moves_to_its_own_line_in_one_run() {
    for (input, output) in [
        ("- ? - :", "-\n  ? -\n      :\n"),
        ("- ? - ? - x: y", "-\n  ? -\n      ? -\n          x: y\n"),
    ] {
        assert_format(input, output, "dash-on-own-line = true\n");
    }
    assert_format(
        "k: [a]\nl:\n    -   ? -   x: [b]\n",
        "k:\n  - a\nl:\n  -\n    ? -\n        x:\n          - b\n",
        &format!("{BLOCK}dash-on-own-line = true\n"),
    );
}

#[test]
fn nested_dashes_join_their_mappings_in_one_run() {
    for (input, output) in [
        ("-\n  ? -\n      x: y\n-\n  a: b", "- ? - x: y\n- a: b\n"),
        (
            "-\n  ? -\n      ? -\n          x: y\n          z: w",
            "- ? - ? - x: y\n          z: w\n",
        ),
        (
            "-\n    ?   -\n          x: \"y\n            z\"\n        ",
            "- ? - x: y z\n",
        ),
    ] {
        assert_format(input, output, "dash-on-own-line = false\n");
    }
    assert_format(
        "k: [a]\nl:\n    -\n        ?   -\n              x: [b]\n              y: c\n",
        "k:\n  - a\nl:\n  - ? - x:\n          - b\n        y: c\n",
        BLOCK,
    );
}

#[test]
fn a_dash_joins_the_mapping_below_blank_lines_the_formatter_drops() {
    for (input, output) in [
        ("-\n\n :\n#", "- :\n#\n"),
        ("-\n \n\n x: y", "- x: y\n"),
        ("-\n\n  ? -\n\n      x: y", "- ? - x: y\n"),
        (
            "# ryl disable rule:empty-lines\n-\n\n  x: y",
            "# ryl disable rule:empty-lines\n-\n\n  x: y\n",
        ),
    ] {
        assert_format(input, output, "max-blank-lines = 0\n");
    }
    assert_format(
        "k: [a]\nl:\n  -\n\n    x: [b]\n    y: c\n",
        "k:\n  - a\nl:\n  - x:\n      - b\n    y: c\n",
        &format!("{BLOCK}max-blank-lines = 0\n"),
    );
    assert_format("-\n\n x: y", "-\n\n  x: y\n", "max-blank-lines = 1\n");
}

#[test]
fn a_dash_that_stays_apart_never_stops_a_later_join() {
    for (kept, output) in [
        ("- # c\n  x: y\n", "-  # c\n  x: y\n"),
        ("- &a\n  x: y\n", "- &a\n  x: y\n"),
        ("-\n  # c\n  x: y\n", "-\n  # c\n  x: y\n"),
        ("-\n  !t\n  x: y\n", "-\n  !t\n  x: y\n"),
    ] {
        assert_format(
            &format!("{kept}-\n  ? -\n\n      x: y\n"),
            &format!("{output}- ? - x: y\n"),
            "max-blank-lines = 0\n",
        );
    }
}

#[test]
fn bare_cr_edits_refresh_comment_spacing_and_scalar_eof_facts() {
    assert_format(
        "a: \"é\" #comment\rb: [ 1,2 ]\rs: |+\r  value\r  ",
        "a: é  # comment\nb: [1, 2]\ns: |+\n  value\n\n",
        "",
    );
}

#[test]
fn later_document_bom_keeps_distinct_raw_and_indentation_columns() {
    assert_format(
        "\u{feff}a: \"é\" #comment\r\n...\r\n\u{feff}b:\r\n    -  café\r\n    -  \"two\"\r\n",
        "\u{feff}a: é  # comment\n...\n\u{feff}b:\n  - café\n  - two\n",
        "",
    );
}

#[test]
fn reconciled_spacing_refreshes_comment_and_eof_facts() {
    assert_format(
        "a: \"é\" # ryl disable-line rule:comments\nb: \"界\" #plain\nc:  café # ryl disable-line rule:colons\ns: |+\n  value\n  ",
        "a: é # ryl disable-line rule:comments\nb: 界  # plain\nc:  café  # ryl disable-line rule:colons\ns: |+\n  value\n\n",
        "",
    );
}

#[test]
fn partial_late_document_does_not_authorize_snapshot_edits() {
    let source = "a: \"é\" #comment\n...\n---\nb: *missing\n";
    assert_format(source, source, "");
}

#[test]
fn large_bom_epochs_match_serial_scanner_columns() {
    let input = format!(
        "\u{feff}# {}\na: 'é' #note\n...\n\u{feff}b:\n    -  café\n    -  'two'\n",
        "padding ".repeat(131_073)
    );
    let cfg = YamlLintConfig::from_toml_str("[format]\n").unwrap();
    let serial = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap();
    let parallel = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap();
    let expected =
        serial.install(|| format_str(&input, &cfg, Path::new("bom.yaml"), &[]));
    let output =
        parallel.install(|| format_str(&input, &cfg, Path::new("bom.yaml"), &[]));
    assert!(
        output == expected,
        "prefetch must preserve both BOM coordinate views"
    );
    assert!(output.ends_with("a: é  # note\n...\n\u{feff}b:\n  - café\n  - two\n"));
    assert!(
        parallel.install(|| format_str(&output, &cfg, Path::new("bom.yaml"), &[]))
            == output
    );
}
