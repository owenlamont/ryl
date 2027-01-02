//! `ryl format` respaces `colons` and `hyphens` in place, closing the gap a compact
//! collection's indentation hangs on by re-indenting it, and names each document it cannot
//! re-indent: a stderr notice on a write, a finding that fails `--check` and `--diff`.
//! `ryl check --fix` respaces to the lint tolerance.

use std::fs;

use tempfile::tempdir;

use crate::common;
use common::REFUSED;
use common::cli::{run, run_with_stdin, ryl, ryl_on};

const DIRTY: &str = "---\na :  1\nlist:\n  -   x\n";
const COMPACT: &str = "---\nseq:\n  -   a: 1\n      b: 2\n? k\n:   - x\n    - y\n";
const REINDENT: &str = "cannot re-indent this document safely";
const TAB: &str = "cannot re-indent this document safely: a tab indents this line";

#[test]
fn format_and_lint_fixes_preserve_ytt_directives() {
    let input = "#@ name = \"web\"\napiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: #@ name\n";
    for args in [
        &["format", "--no-cache"][..],
        &["check", "--fix", "--no-cache"],
    ] {
        let (code, _, stderr, output) =
            ryl_on(Some("[lint.rules]\ncomments = 'enable'\n"), input, args);
        assert_eq!((code, output.as_str()), (0, input), "{args:?}: {stderr}");
    }
}

fn run_on(input: &str, args: &[&str]) -> (i32, String, String) {
    let (code, _, stderr, after) = ryl_on(None, input, args);
    (code, stderr, after)
}

#[test]
fn keep_chomped_spaces_at_eof_preserve_the_reference_value() {
    let config = "[lint.rules]\ntrailing-spaces = 'enable'\n";
    for (input, expected) in [("- |+\n   ", "- |+\n\n"), ("a: >+\n   ", "a: >+\n\n")] {
        let (code, _, stderr, formatted) = ryl_on(Some(config), input, &["format"]);
        assert_eq!(
            (code, formatted.as_str()),
            (0, expected),
            "{input:?}: {stderr}"
        );
        let (code, _, stderr, fixed) = ryl_on(Some(config), input, &["check", "--fix"]);
        assert_eq!((code, fixed.as_str()), (0, expected), "{input:?}: {stderr}");
    }
}

#[test]
fn a_tab_after_a_compact_keys_colon_trims_its_block_scalars_blank_line_in_one_pass() {
    let input = "g:\n  - v:\t|\n     \n    b: x\n";
    let (code, _, stderr, formatted) = ryl_on(Some("[format]\n"), input, &["format"]);
    assert_eq!(
        (code, formatted.as_str()),
        (0, "g:\n  - v: |\n\n    b: x\n"),
        "{stderr}"
    );
}

#[test]
fn format_respaces_and_reindents_compact_collections() {
    let (code, stderr, formatted) = run_on(DIRTY, &["format"]);
    assert_eq!(
        (code, formatted.as_str()),
        (0, "---\na: 1\nlist:\n  - x\n"),
        "{stderr}"
    );
    let (code, stderr, formatted) =
        run_on(COMPACT, &["format", "-d", "indent-width = 2"]);
    assert_eq!(
        (code, formatted.as_str(), stderr.as_str()),
        (0, "---\nseq:\n  - a: 1\n    b: 2\n? k\n: - x\n  - y\n", "")
    );
}

#[test]
fn refusal_checks_preserve_output_and_only_report_active_documents() {
    for (input, expected, notices) in [
        (DIRTY, "---\na: 1\nlist:\n  - x\n", ""),
        (
            "# ryl disable rule:indentation\na :  1\nlist:\n  -   x\n",
            "# ryl disable rule:indentation\na: 1\nlist:\n  - x\n",
            "",
        ),
        (
            &format!("a :  1\nlist:\n  -   x\n---\n{REFUSED}"),
            &format!("a: 1\nlist:\n  - x\n---\n{REFUSED}"),
            "6:3 indentation not fixed: cannot re-indent this document safely: a tab indents this line\n",
        ),
        (
            "k:\n    a: 1\n---\nb: |\n  \tx\n",
            "k:\n  a: 1\n---\nb: |\n  \tx\n",
            "",
        ),
    ] {
        let (code, stdout, stderr, formatted) =
            ryl_on(Some("[format]\n"), input, &["format", "--no-cache"]);
        let actual: String = stderr
            .lines()
            .map(|line| format!("{}\n", line.split_once("a.yaml:").unwrap().1))
            .collect();
        assert_eq!(
            (code, stdout.as_str(), formatted.as_str(), actual.as_str()),
            (0, "", expected, notices),
            "{input:?}: {stderr}"
        );
    }
}

#[test]
fn a_tab_in_a_document_nothing_moves_in_is_not_refused() {
    for input in [
        "sql: |\n  SELECT\n  \tid\n",
        "-\t # c\n  a: 1\n",
        "|\n\n  \ttext\n",
    ] {
        for (args, summary) in [
            (&["format", "--no-cache"][..], ""),
            (
                &["format", "--no-cache", "--check"],
                "1 file already formatted\n",
            ),
            (
                &["format", "--no-cache", "--diff"],
                "1 file already formatted\n",
            ),
        ] {
            let (code, stdout, stderr, formatted) =
                ryl_on(Some("[format]\n"), input, args);
            assert_eq!(
                (code, stdout.as_str(), stderr.as_str(), formatted.as_str()),
                (0, "", summary, input),
                "{args:?}"
            );
        }
    }
}

#[test]
fn a_preview_does_not_refuse_a_tab_that_a_write_replaces() {
    for scalar in ["|\n", "|\n\n  x\n", "x\nb: |+\n  y\n\n"] {
        let input = format!("a:\n -\t{scalar}");
        let (code, stderr, after) = run_on(&input, &["format", "--no-cache"]);
        assert_eq!(code, 0, "{stderr}");
        assert!(after.starts_with("a:\n  - "), "{after}");
        for mode in ["--check", "--diff"] {
            let (code, stderr, _) = run_on(&input, &["format", "--no-cache", mode]);
            assert_eq!(code, 1, "{mode}: {stderr}");
            assert!(!stderr.contains(TAB), "{mode}: {stderr}");
        }
    }
}

#[test]
fn a_preview_places_a_refusal_on_the_line_its_input_holds() {
    let refused = "b: word\n  \tx\n# ryl format-ignore\nc:\n z\n";
    for (changed, written, previewed) in [
        ("a: 'x\n  y'\n", "3:3", "4:3"),
        ("a: 'x\n  y'\n\n\n\n\n", "5:3", "8:3"),
    ] {
        let input = format!("{changed}{refused}");
        for (mode, position) in [(None, written), (Some("--check"), previewed)] {
            let args: Vec<_> =
                ["format", "--no-cache"].into_iter().chain(mode).collect();
            let (_, stderr, _) = run_on(&input, &args);
            let notice = stderr.lines().find(|line| line.contains(TAB));
            assert!(
                notice.is_some_and(|line| line.contains(position)),
                "{mode:?} {position}: {stderr}"
            );
        }
    }
}

#[test]
fn a_preview_places_a_refusal_past_what_a_write_removes_or_moves() {
    let own_line = "[format]\ndash-on-own-line = true\nindent-sequences = false\n";
    let expanded = "line-length = 1\n[format]\ndocument-start = 'add'\n\
                    document-end = 'add'\nmapping-style = 'block'\n";
    for (config, input, position, message) in [
        ("[format]\n", "a:\n    -\t\n      \tx\n", "3:7", TAB),
        (
            "[format]\n",
            "b: word\n  \tx\na:\n    y: 1\n---\nnext: 1\n",
            "2:3",
            TAB,
        ),
        ("[format]\n", "k:\n    p: word\n      \tx", "3:7", TAB),
        ("[format]\n", "-\r  \tx\r", "2:3", TAB),
        (
            "[format]\ndash-on-own-line = true\ndocument-start = 'remove'\n",
            "---\n# ryl disable-line rule:colons\n- k: v  # c\n",
            "3:1",
            "the directive above it would cover only the dash",
        ),
        (
            "[format]\ndash-on-own-line = true\ndocument-start = 'add'\n",
            "# ryl disable-line rule:colons\n- '-a': v  # c\n",
            "2:1",
            "the directive above it would cover only the dash",
        ),
        (
            expanded,
            "f: {a: 1, b: 2}\n---\nb: word\n  \tx\na:\n -\tx\n",
            "4:3",
            TAB,
        ),
        (
            own_line,
            "k:\n  # ryl disable-line rule:colons\n  - z: 1 # t\n",
            "3:3",
            "the directive above it would cover only the dash",
        ),
    ] {
        let args = ["format", "--check", "--no-cache", "-d", config];
        let (_, stderr, _) = run_on(input, &args);
        let notice = stderr.lines().find(|line| line.contains(message));
        assert!(
            notice.is_some_and(|line| line.contains(position)),
            "{input:?}: {stderr}"
        );
    }
}

#[test]
fn a_check_reports_a_change_and_a_refusal_in_one_file() {
    let input = format!("k:\n  a: 1\nj:\n    b: 1\n...\n{REFUSED}");
    let (code, stderr, _) = run_on(&input, &["format", "--check", "--no-cache"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("4:3") && stderr.contains("unformatted"),
        "{stderr}"
    );
    assert!(stderr.contains("7:3") && stderr.contains(TAB), "{stderr}");
    assert!(stderr.contains("1 file would be reformatted\n"), "{stderr}");
}

#[test]
fn a_sibling_held_to_a_tab_documents_width_is_reported_line_by_line() {
    let input = format!("{REFUSED}---\ne:\n  f: 1\ng:\n      h: 1\n");
    let (code, stderr, _) = run_on(
        &input,
        &[
            "format",
            "--check",
            "--no-cache",
            "--output-format",
            "parsable",
        ],
    );
    assert_eq!(code, 1, "{stderr}");
    for notice in [
        format!(":2:3: [error] {TAB} (indentation)"),
        format!(":7:3: [error] {REINDENT} (indentation)"),
        format!(":9:7: [error] {REINDENT} (indentation)"),
    ] {
        assert!(stderr.contains(&notice), "{notice}: {stderr}");
    }
}

#[test]
fn a_dash_reshape_refuses_only_the_tab_document_it_is_in() {
    let config = "[format]\ndash-on-own-line = true\n";
    let sequence = "a:\n  - b: 1\n    c: 2\n";
    let tab = "sql: select\n  \tid\n";
    let (code, _, stderr, _) = ryl_on(
        Some(config),
        &format!("{sequence}{tab}"),
        &["format", "--no-cache", "--check"],
    );
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains(REINDENT), "{stderr}");
    let (code, _, stderr, _) = ryl_on(
        Some(config),
        &format!("{sequence}k: [1,\n  2]\n{tab}"),
        &["format", "--no-cache", "--check"],
    );
    assert_eq!(code, 1, "a moved line beside the split: {stderr}");
    assert!(stderr.contains(REINDENT), "{stderr}");
    let (_, _, stderr, _) = ryl_on(
        Some("[format]\ndash-on-own-line = true\nquote-style = 'double'\n"),
        &format!("{sequence}k: 'one\n  two'\n{tab}"),
        &["format", "--no-cache", "--check"],
    );
    assert!(
        stderr.contains(REINDENT),
        "a collapsed scalar beside the split: {stderr}"
    );
    let (_, _, stderr, _) = ryl_on(
        Some("[format]\ndash-on-own-line = false\n"),
        &format!("{tab}x:\n  -\n    a: 1\n"),
        &["format", "--no-cache", "--check"],
    );
    assert!(
        stderr.contains(REINDENT),
        "a join taking the document's last line: {stderr}"
    );
    let (code, _, stderr, formatted) = ryl_on(
        Some(config),
        &format!("{sequence}---\n{tab}"),
        &["format", "--no-cache"],
    );
    assert_eq!(
        (code, stderr.as_str(), formatted),
        (0, "", format!("a:\n  -\n    b: 1\n    c: 2\n---\n{tab}"))
    );
}

#[test]
fn a_disabled_hyphens_rule_silences_the_kept_dash_refusal() {
    let config = "[format]\ndash-on-own-line = true\n";
    for input in [
        "- a: 1  # ryl disable-line rule:hyphens\n  b: 2\n",
        "# ryl disable rule:hyphens\n- a: 1  # note\n  b: 2\n",
        "# ryl disable\n- a: 1  # note\n  b: 2\n",
    ] {
        for (args, summary) in [
            (&["format", "--no-cache"][..], ""),
            (
                &["format", "--no-cache", "--check"],
                "1 file already formatted\n",
            ),
        ] {
            let (code, _, stderr, after) = ryl_on(Some(config), input, args);
            assert_eq!(
                (code, stderr.as_str(), after.as_str()),
                (0, summary, input),
                "{args:?}"
            );
        }
    }
}

#[test]
fn every_refusal_kind_fails_previews_but_not_the_write() {
    let quoted_key = format!("{}: 1\n", "a".repeat(1023));
    for (config, input, rule, reason) in [
        ("[format]\n", REFUSED, "indentation", REINDENT),
        ("[format]\n", " --- x\n", "indentation", REINDENT),
        (
            "[format]\n",
            "-   b: word\n     \tx\n    c: 2\n",
            "hyphens",
            "too many spaces after hyphen",
        ),
        (
            "[format]\ndash-on-own-line = true\n",
            "# ryl disable-line rule:colons\n- k: v  # note\n  j: x\n",
            "hyphens",
            "cannot move this mapping below",
        ),
        (
            "[format]\nsequence-style = 'block'\n",
            "a: [1, 2]\nsql: select\n  \tid\n",
            "brackets",
            "cannot convert to block safely",
        ),
        (
            "[format]\nquote-style = 'double'\n\
             [lint.rules.quoted-strings]\ncheck-keys = true\n",
            &quoted_key,
            "quoted-strings",
            "cannot add required quotes",
        ),
    ] {
        for (flag, expected, summary) in [
            ("--check", 1, "1 file could not be formatted\n"),
            ("--diff", 1, "1 file could not be formatted\n"),
            ("--no-warnings", 0, ""),
        ] {
            let (code, stdout, stderr, after) =
                ryl_on(Some(config), input, &["format", "--no-cache", flag]);
            assert_eq!(
                (code, stdout.as_str(), after.as_str()),
                (expected, "", input),
                "{rule} under {flag}: {stderr}"
            );
            assert!(
                stderr.contains(rule) && stderr.contains(reason),
                "{flag}: {stderr}"
            );
            assert!(stderr.ends_with(summary), "{flag}: {stderr}");
            assert_eq!(
                stderr.matches(reason).count(),
                1,
                "{flag} reports the refusal once: {stderr}"
            );
        }
    }
}

#[test]
fn a_suppressed_refusal_keeps_previews_green() {
    for directive in ["# ryl disable rule:indentation", "# ryl disable-file"] {
        let input = format!("{directive}\n{REFUSED}");
        for flag in ["--check", "--diff"] {
            let (code, stdout, stderr, _) =
                ryl_on(Some("[format]\n"), &input, &["format", "--no-cache", flag]);
            assert_eq!(
                (code, stdout.as_str(), stderr.as_str()),
                (0, "", "1 file already formatted\n"),
                "{directive} under {flag}"
            );
        }
    }
}

#[test]
fn stdin_refusal_fails_previews_but_not_the_write() {
    let dir = tempdir().unwrap();
    for (flag, expected, stdout) in [
        ("--check", 1, ""),
        ("--diff", 1, ""),
        ("--no-warnings", 0, REFUSED),
    ] {
        let (code, out, stderr) = run_with_stdin(
            ryl(dir.path())
                .current_dir(dir.path())
                .args(["format", "-d", "[format]", flag, "-"]),
            REFUSED.as_bytes(),
        );
        assert_eq!((code, out.as_str()), (expected, stdout), "{flag}: {stderr}");
        assert!(stderr.contains(REINDENT), "{flag}: {stderr}");
    }
}

#[test]
fn only_the_refused_file_fails_a_check_and_the_cache_never_hides_it() {
    let home = tempdir().unwrap();
    let dir = home.path().join("project");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join(".ryl.toml"), "[format]\n").unwrap();
    fs::write(dir.join("clean.yaml"), "a: 1\n").unwrap();
    fs::write(dir.join("dirty.yaml"), DIRTY).unwrap();
    fs::write(dir.join("refused.yaml"), REFUSED).unwrap();
    let format = |flag: &str| {
        run(ryl(home.path()).current_dir(&dir).args([
            "format",
            flag,
            "clean.yaml",
            "dirty.yaml",
            "refused.yaml",
        ]))
    };
    let (code, _, stderr) = format("--check");
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.ends_with(
            "1 file would be reformatted, 1 file could not be formatted, \
             1 file already formatted\n"
        ),
        "{stderr}"
    );
    let (code, _, stderr) = format("--no-warnings");
    assert_eq!(code, 0, "{stderr}");
    for run in ["first", "cached"] {
        let (code, stdout, stderr) = format("--check");
        assert_eq!((code, stdout.as_str()), (1, ""), "{run}: {stderr}");
        assert!(
            stderr.contains("refused.yaml")
                && stderr.contains(REINDENT)
                && !stderr.contains("clean.yaml")
                && stderr.ends_with(
                    "1 file could not be formatted, 2 files already formatted\n"
                ),
            "{run}: {stderr}"
        );
    }
    assert!(dir.join(".ryl_cache").is_dir());
}

#[test]
fn default_width_agrees_with_explicit_key_indentation() {
    let config = "[format]\ndash-on-own-line = true\n\
                  [lint.rules.indentation]\nindent-sequences = true\n";
    for (input, expected) in [
        (
            "? a\n: -  a: a\n     b: b\n",
            "? a\n: -\n    a: a\n    b: b\n",
        ),
        ("? a\n: a\nb:\n     - a\n", "? a\n: a\nb:\n  - a\n"),
        (
            "? |\n  key\n: value\nb:\n    c: value\n",
            "? |\n    key\n: value\nb:\n  c: value\n",
        ),
        (
            "root:\n  ? a\n  : a\n  b:\n       - a\n",
            "root:\n  ? a\n  : a\n  b:\n    - a\n",
        ),
    ] {
        let (code, _, stderr, formatted) = ryl_on(Some(config), input, &["format"]);
        assert_eq!(
            (code, formatted.as_str(), stderr.as_str()),
            (0, expected, ""),
            "{input:?}"
        );
        let (code, stdout, stderr, _) = ryl_on(Some(config), &formatted, &["check"]);
        assert_eq!(code, 0, "{input:?}: {stdout}{stderr}");
        let (code, _, stderr, _) =
            ryl_on(Some(config), &formatted, &["format", "--check"]);
        assert_eq!(
            (code, stderr.as_str()),
            (0, "1 file already formatted\n"),
            "{input:?}"
        );
    }
}

#[test]
fn flush_sequence_explicit_key_does_not_override_scalar_indent_width() {
    let config = "[format]\nindent-sequences = false\n";
    let input = "a: |\n  \n   w\np:\n   -\n     ? b\n     : x\n";
    let (code, _, stderr, once) = ryl_on(Some(config), input, &["format"]);
    assert_eq!((code, stderr.as_str()), (0, ""));
    let (code, _, stderr, twice) = ryl_on(Some(config), &once, &["format"]);
    assert_eq!(
        (code, stderr.as_str(), twice.as_str()),
        (0, "", once.as_str())
    );
}

#[test]
fn format_check_passes_the_gaps_directives_keep() {
    let (code, ..) = run_on(DIRTY, &["format", "--check"]);
    assert_eq!(code, 1);
    let disabled = COMPACT
        .replace("a: 1", "a: 1  # yamllint disable-line rule:hyphens")
        .replace("- x", "- x  # yamllint disable-line rule:colons");
    let (code, stderr, _) = run_on(&disabled, &["format", "--check"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("1 file already formatted\n"), "{stderr}");
    assert_eq!(
        stderr
            .matches("yamllint directive aliases are deprecated")
            .count(),
        1,
        "{stderr}"
    );
}

#[test]
fn check_fix_respaces_to_the_tolerance() {
    let config = "rules: {colons: {max-spaces-after: 2}, hyphens: enable}";
    let (code, stderr, fixed) = run_on(
        "a:    1\nb:  2\nlist:\n  -   x\n",
        &["check", "--fix", "-d", config],
    );
    assert_eq!(
        (code, fixed.as_str()),
        (0, "a:  1\nb:  2\nlist:\n  - x\n"),
        "{stderr}"
    );
}

#[test]
fn notices_count_lines_in_the_file_each_mode_leaves() {
    let input = format!("k: 1\n...\n\n\n\n\n{REFUSED}");
    let (_, stderr, _) = run_on(&input, &["format", "--check"]);
    assert!(stderr.contains("8:3") && stderr.contains(TAB), "{stderr}");
    let (_, stderr, formatted) = run_on(&input, &["format"]);
    assert_eq!(formatted, format!("k: 1\n...\n\n\n{REFUSED}"));
    assert!(
        stderr.contains("a.yaml:6:3 indentation not fixed"),
        "{stderr}"
    );
}

#[test]
fn markdown_notices_count_lines_in_the_unchanged_host() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[files]\nmarkdown = ['*.md']\n",
    )
    .unwrap();
    let file = dir.path().join("doc.md");
    fs::write(&file, format!("```yaml\nk: 1\n...\n\n\n\n{REFUSED}```\n")).unwrap();
    let (code, _, stderr) = run(ryl(dir.path()).args(["format", "--check"]).arg(&file));
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("8:3") && stderr.contains(TAB), "{stderr}");
}

#[test]
fn markdown_yaml_moves_tabbed_block_scalar_content() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[format]\n[files]\nmarkdown = ['*.md']\n",
    )
    .unwrap();
    let file = dir.path().join("doc.md");
    let input = "Text\n\n  ```yaml\n  a:\n      run: |\n        \tone\n  ```\n";
    let expected = "Text\n\n  ```yaml\n  a:\n    run: |\n      \tone\n  ```\n";
    fs::write(&file, input).unwrap();
    let (code, _, stderr) = run(ryl(dir.path()).arg("format").arg(&file));
    assert_eq!((code, stderr.as_str()), (0, ""));
    assert_eq!(fs::read_to_string(&file).unwrap(), expected);
    let (code, _, stderr) = run(ryl(dir.path())
        .args(["format", "--check", "--no-cache"])
        .arg(&file));
    assert_eq!(code, 0, "{stderr}");
}

#[test]
fn a_dash_join_never_crosses_an_indentation_disable() {
    let disabled = "-\n  k: v  # ryl disable-line rule:indentation";
    for (input, expected) in [
        (format!("{disabled}\n"), format!("{disabled}\n")),
        (
            format!("{disabled}\n  j: x\n"),
            format!("{disabled}\n  j: x\n"),
        ),
        (disabled.to_string(), format!("{disabled}\n")),
        (
            format!("a: 1\n---\n{disabled}\n"),
            format!("a: 1\n---\n{disabled}\n"),
        ),
    ] {
        let (code, stderr, formatted) = run_on(&input, &["format"]);
        assert_eq!(
            (code, formatted.as_str()),
            (0, expected.as_str()),
            "{stderr}"
        );
    }
}

#[test]
fn each_refused_document_is_named_in_line_order() {
    let (_, stderr, _) = run_on(&format!("{REFUSED}...\n{REFUSED}"), &["format"]);
    let lines: Vec<&str> = stderr
        .lines()
        .filter_map(|line| line.split_once("a.yaml:").map(|(_, notice)| notice))
        .filter(|notice| notice.contains("indentation not fixed"))
        .collect();
    assert_eq!(lines.len(), 2, "{stderr}");
    assert!(
        lines[0].starts_with("2:3") && lines[1].starts_with("7:3"),
        "{stderr}"
    );
}

#[test]
fn a_directive_above_a_mapping_keeps_it_beside_its_dash() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[format]\ndash-on-own-line = true\n",
    )
    .unwrap();
    let file = dir.path().join("a.yaml");
    let input =
        "---\nseq:\n  # ryl disable-line rule:colons\n  - k: v  # note\n    j: x\n";
    fs::write(&file, input).unwrap();
    let (code, _, stderr) = run(ryl(dir.path()).arg("format").arg(&file));
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("a.yaml:4:3 hyphens not fixed: cannot move this mapping below"),
        "{stderr}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), input);
}

#[test]
fn refusal_notices_count_lines_past_the_markers_format_adds() {
    let (code, _, stderr, formatted) = ryl_on(
        Some("[format]\ndocument-start = 'add'\ndocument-end = 'add'\n"),
        &format!("a: 1\n...\n# note\n{REFUSED}---\n{REFUSED}"),
        &["format", "--no-cache"],
    );
    assert_eq!(
        (code, formatted),
        (
            0,
            format!("---\na: 1\n...\n---\n# note\n{REFUSED}...\n---\n{REFUSED}...\n")
        ),
        "{stderr}"
    );
    let notices: Vec<_> = stderr
        .lines()
        .map(|line| line.split_once("a.yaml:").unwrap().1)
        .collect();
    assert_eq!(
        notices,
        [
            format!("7:3 indentation not fixed: {TAB}"),
            format!("13:3 indentation not fixed: {TAB}"),
        ]
    );
}

#[test]
fn tab_refusals_skip_tabs_that_spacing_replaces() {
    for (config, input, expected, notices) in [
        ("[format]\n", "-\t-1\n", "- -1\n", ""),
        (
            "line-length = 12\nindent-width = 4\n[format]\nfold-long-lines = true\n",
            "a:\r\n  ?  a\r\n  :\t[]\r\n",
            "a:\n    ? a\n    : []\n",
            "",
        ),
        (
            "line-length = 8\n[format]\nfold-long-lines = true\n",
            "- ? aaa aaa\n  : aaa -\taaa\n",
            "- ? aaa aaa\n  : aaa\n    -\taaa\n",
            "",
        ),
    ] {
        let (code, _, stderr, formatted) =
            ryl_on(Some(config), input, &["format", "--no-cache"]);
        let actual: String = stderr
            .lines()
            .map(|line| format!("{}\n", line.split_once("a.yaml:").unwrap().1))
            .collect();
        assert_eq!(
            (code, formatted.as_str(), actual.as_str()),
            (0, expected, notices),
            "{input:?}: {stderr}"
        );
    }
}

#[test]
fn verbatim_tag_hash_is_not_a_comment_inside_flow_collections() {
    let input = "a: [ !<tag:foo#bar>  ]\nb: { k: !<tag:foo#bar>  }\n";
    let config = "[lint.rules]\nbraces = 'enable'\nbrackets = 'enable'\n";
    let (_, _, diagnostics, _) = ryl_on(Some(config), input, &["check", "--no-cache"]);
    for close in ["1:21", "2:24"] {
        assert!(
            diagnostics.contains(close),
            "missing {close}: {diagnostics}"
        );
    }
    let (code, stderr, formatted) = run_on(input, &["format", "--no-cache"]);
    assert_eq!(
        (code, formatted.as_str()),
        (0, "a: [!<tag:foo#bar>]\nb: {k: !<tag:foo#bar>}\n"),
        "{stderr}"
    );
}

#[test]
fn a_refused_document_names_the_colon_gap_it_keeps() {
    let input = "b: word\n  \tx\n? a\n:    b: 1\n     c: 2\n";
    let (code, _, diagnostics, output) = ryl_on(
        Some("[format]\n"),
        input,
        &["format", "--no-cache", "--output-format", "parsable"],
    );
    assert_eq!(code, 0, "{diagnostics}");
    assert!(
        diagnostics.contains(":4:5 colons not fixed: too many spaces after colon"),
        "{diagnostics}"
    );
    assert_eq!(output, input);
}

#[test]
fn a_dash_split_blocked_by_inline_indentation_reports_why() {
    let config = "[format]\ndash-on-own-line = true\n";
    let expected = "k:\n  - a: 1  # ryl disable-line rule:indentation\nz: 1\n";
    for gap in [" ", "  "] {
        let input =
            format!("k:\n  -{gap}a: 1 # ryl disable-line rule:indentation\nz:   1\n");
        let (code, _, stderr, output) =
            ryl_on(Some(config), &input, &["format", "--no-cache"]);
        assert_eq!((code, output.as_str()), (0, expected), "{stderr}");
        assert!(
            stderr.contains(":2:3 hyphens not fixed")
                && stderr.contains(
                    "an indentation directive keeps the mapping on this line"
                ),
            "{stderr}"
        );
        let (code, _, stderr, _) =
            ryl_on(Some(config), &output, &["format", "--check", "--no-cache"]);
        assert_eq!(code, 1, "{stderr}");
        assert!(
            stderr.contains("an indentation directive keeps the mapping on this line"),
            "{stderr}"
        );
    }
}
