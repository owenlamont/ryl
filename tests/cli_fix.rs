use std::fs::{self, OpenOptions};
use std::process::Command;

use tempfile::tempdir;

use crate::common;
use common::cli::{run, ryl};

#[test]
fn fix_activating_disable_file_suppresses_remaining_diagnostics() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "\n# ryl disable-file\na:  1\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint]\nunfixable = ['colons']\n[lint.rules]\ncolons = 'enable'\nempty-lines = 'enable'\n",
    )
    .unwrap();

    let (code, stdout, stderr) =
        run(ryl(dir.path()).arg("check").arg("--fix").arg(&file));
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    assert!(stdout.is_empty(), "{stdout}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "# ryl disable-file\na:  1\n"
    );
    assert!(stderr.contains("0 remaining"), "{stderr}");
}

#[test]
fn fix_applies_safe_newline_and_comment_fixes() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: value #comment").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\ncomments = 'enable'\nnew-lines = 'enable'\nnew-line-at-end-of-file = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe).arg("--fix").arg(&file));
    assert_eq!(
        code, 0,
        "fix should succeed: stdout={stdout} stderr={stderr}"
    );
    assert!(
        stderr.contains("Found 3 problems (3 fixed, 0 remaining)."),
        "expected fix summary in stderr: {stderr}"
    );
    assert!(stdout.is_empty(), "expected no stdout: {stdout}");

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(fixed, "key: value  # comment\n");
}

#[test]
fn refused_scalar_reports_skip_and_keeps_the_whole_file() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    let input = "---\n|+\n  x\n\n  #foo\n...\n---\na: 1  \n";
    fs::write(&file, input).unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ntrailing-spaces = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _, stderr) = run(Command::new(exe).arg("check").arg("--fix").arg(&file));
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(fs::read_to_string(&file).unwrap(), input);
    assert!(
        stderr.contains("skipped by --fix")
            && stderr.contains("block scalar value may change")
            && stderr.contains(&format!("{}:2:1", file.display())),
        "{stderr}"
    );
}

#[test]
fn stream_disable_stays_active_after_refused_scalar_in_fix() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    let input = "# ryl disable\n---\n|+\n  x\n\n  #foo\n...\n---\nb:  1  \n";
    fs::write(&file, input).unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ntrailing-spaces = 'enable'\n",
    )
    .unwrap();
    let (code, _, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .arg("check")
        .arg("--fix")
        .arg(&file));
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(fs::read_to_string(&file).unwrap(), input);
}

#[test]
fn refused_markdown_scalar_reports_host_file_and_line() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.md");
    let input = "Intro\n\n```yaml\n|+\n  x\n\n  #foo\n```\n\n```yaml\na: 1  \n```\n";
    fs::write(&file, input).unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ntrailing-spaces = 'enable'\n",
    )
    .unwrap();
    let (code, _, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .arg("check")
        .arg("--fix")
        .arg("--markdown")
        .arg(&file));
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        input.replace("a: 1  ", "a: 1")
    );
    assert!(
        stderr.contains(&format!("{}:4:1", file.display())),
        "{stderr}"
    );
    assert!(stderr.contains("cannot fix this file safely"), "{stderr}");
}

#[test]
fn fix_respects_toml_unfixable_rules() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: value #comment").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\ncomments = 'enable'\nnew-lines = 'enable'\nnew-line-at-end-of-file = 'enable'\n[lint]\nunfixable = ['comments']\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe).arg("--fix").arg(&file));
    assert_eq!(
        code, 1,
        "comment diagnostics should remain: stdout={stdout} stderr={stderr}"
    );
    assert!(
        stderr.contains("Found 3 problems (1 fixed, 2 remaining)."),
        "expected partial fix summary in stderr: {stderr}"
    );

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(fixed, "key: value #comment\n");
}

#[test]
fn fix_never_mutates_unparsable_yaml() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    // Two root-level flow sequences are not a valid YAML stream. The file also
    // carries CRLF, trailing spaces and no final newline (each individually
    // fixable) but `--fix` must leave a non-parsing file byte-for-byte intact.
    let original = "[1,2 ,3]   \r\n[4,5 ,6]";
    fs::write(&file, original).unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ncommas = 'enable'\ntrailing-spaces = 'enable'\nnew-lines = 'enable'\nnew-line-at-end-of-file = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe).arg("--fix").arg(&file));
    assert_eq!(
        code, 1,
        "a syntax error still fails: stdout={stdout} stderr={stderr}"
    );
    assert_eq!(
        fs::read(&file).unwrap(),
        original.as_bytes(),
        "unparsable YAML must be left byte-for-byte unchanged by --fix"
    );
}

#[test]
fn fix_skips_and_reports_unparsable_file_with_undefined_alias() {
    // An undefined alias is not a syntax error in lint (the `anchors` rule reports
    // it, matching yamllint), but the parser cannot resolve it, so the strict `--fix`
    // gate refuses to mutate the file and prints why, rather than silently skipping
    // it or rewriting an invalid document. The CRLF endings are NOT normalized.
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    let original = "a: *missing\r\nb: 1\r\n";
    fs::write(&file, original).unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\nnew-lines = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (_code, _stdout, stderr) = run(Command::new(exe).arg("--fix").arg(&file));

    assert_eq!(
        fs::read(&file).unwrap(),
        original.as_bytes(),
        "an unparsable file is left byte-for-byte unchanged by --fix"
    );
    assert!(
        stderr.contains("skipped by --fix") && stderr.contains("unknown anchor"),
        "the skip notice must explain why the file was not fixed: {stderr}"
    );
}

#[test]
fn fix_respects_toml_fixable_allowlist() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: value #comment").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\ncomments = 'enable'\nnew-lines = 'enable'\nnew-line-at-end-of-file = 'enable'\n[lint]\nfixable = ['comments']\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe).arg("--fix").arg(&file));
    assert_eq!(
        code, 1,
        "missing final newline should remain: stdout={stdout} stderr={stderr}"
    );
    assert!(
        stderr.contains("Found 3 problems (2 fixed, 1 remaining)."),
        "expected partial fix summary in stderr: {stderr}"
    );

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(fixed, "key: value  # comment");
}

#[test]
fn fix_handles_write_error() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("read_only.yaml");
    // Missing newline so it needs a fix
    fs::write(&file, "key: value").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\nnew-line-at-end-of-file = 'enable'\n",
    )
    .unwrap();

    let original_permissions = fs::metadata(&file).unwrap().permissions();
    let mut perms = original_permissions.clone();
    perms.set_readonly(true);
    fs::set_permissions(&file, perms).unwrap();
    if OpenOptions::new().write(true).open(&file).is_ok() {
        fs::set_permissions(&file, original_permissions).unwrap();
        return;
    }

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe).arg("--fix").arg(&file));

    fs::set_permissions(&file, original_permissions).unwrap();

    assert_eq!(
        code, 2,
        "fix should fail on read-only file: stderr={stderr}"
    );
    assert!(
        stderr.contains("failed to write fixed file"),
        "error message should mention write failure: {stderr}"
    );
}

#[test]
fn fix_reports_summary_for_invalid_yaml() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("invalid.yaml");
    fs::write(&file, "key: [\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\nkey-duplicates = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe).arg("--fix").arg(&file));

    assert_eq!(
        code, 1,
        "invalid yaml should fail: stdout={stdout} stderr={stderr}"
    );
    assert!(
        stderr.contains("Found 1 problem (0 fixed, 1 remaining)."),
        "expected invalid-yaml summary in stderr: {stderr}"
    );
    assert!(stdout.is_empty(), "expected no stdout: {stdout}");
}

#[test]
fn fix_with_no_warnings_hides_warning_only_summary() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: value #comment").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\nnew-line-at-end-of-file = 'disable'\n[lint.rules.comments]\nlevel = 'warning'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("--fix")
        .arg("--no-warnings")
        .arg(&file));

    assert_eq!(
        code, 0,
        "warning-only fix should pass: stdout={stdout} stderr={stderr}"
    );
    assert!(stderr.trim().is_empty(), "expected no stderr: {stderr}");
    assert!(stdout.is_empty(), "expected no stdout: {stdout}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "key: value  # comment");
}

#[test]
fn fix_missing_file_reports_read_error() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("missing.yaml");
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\nnew-line-at-end-of-file = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe).arg("--fix").arg(&file));

    assert_eq!(
        code, 2,
        "missing file should fail: stdout={stdout} stderr={stderr}"
    );
    assert!(
        stderr.contains("failed to read"),
        "expected read error in stderr: {stderr}"
    );
    assert!(stdout.is_empty(), "expected no stdout: {stdout}");
}

#[test]
fn fix_applies_new_safe_spacing_rules() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(
        &file,
        "root:\n  mapping: {  key: [1 ,2]   }\n  empty: []\n # wrong\n  next: value\n",
    )
    .unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\nnew-line-at-end-of-file = 'disable'\ncomments-indentation = 'enable'\ncommas = 'enable'\nbraces = 'enable'\n[lint.rules.brackets]\nmin-spaces-inside-empty = 1\nmax-spaces-inside-empty = 1\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe).arg("--fix").arg(&file));

    assert_eq!(
        code, 0,
        "new spacing fixes should succeed: stdout={stdout} stderr={stderr}"
    );
    assert!(
        stderr.contains("Found 6 problems (6 fixed, 0 remaining)."),
        "expected all-new-fixes summary in stderr: {stderr}"
    );
    assert!(stdout.is_empty(), "expected no stdout: {stdout}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "root:\n  mapping: {key: [1, 2]}\n  empty: [ ]\n  # wrong\n  next: value\n"
    );
}

#[test]
fn fix_comments_indentation_handles_crlf_blank_lines_without_newline_normalization() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(
        &file,
        "root:\r\n  # first\r\n\r\n # second\r\n  value: 1\r\n",
    )
    .unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\nnew-lines = 'disable'\nnew-line-at-end-of-file = 'disable'\ncomments-indentation = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe).arg("--fix").arg(&file));

    assert_eq!(
        code, 0,
        "comments-indentation fix should succeed on CRLF input: stdout={stdout} stderr={stderr}"
    );
    assert!(
        stderr.contains("Found 1 problem (1 fixed, 0 remaining)."),
        "expected one fixed CRLF comments-indentation problem: {stderr}"
    );
    assert!(stdout.is_empty(), "expected no stdout: {stdout}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "root:\r\n  # first\r\n\r\n  # second\r\n  value: 1\r\n"
    );
}

#[test]
fn fix_under_best_practice_converges_in_one_invocation_for_escape_sequences() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: \"a\\ta\"\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules.quoted-strings]\nquote-type = \"single\"\nrequired = \"only-when-needed\"\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (_, _, _) = run(Command::new(exe).arg("--fix").arg(&file));
    let first_pass = fs::read_to_string(&file).unwrap();

    let (_, _, _) = run(Command::new(exe).arg("--fix").arg(&file));
    let second_pass = fs::read_to_string(&file).unwrap();

    assert_eq!(
        first_pass, second_pass,
        "one --fix invocation should reach the fixed point; first={first_pass:?} second={second_pass:?}"
    );
}

#[test]
fn fix_reindents_comment_under_joined_plain_scalar_in_one_invocation() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("t.yaml");
    fs::write(&file, "a: b\n  c\n  # x\nd: e\n").unwrap();
    fs::write(
        dir.path().join(".yamllint"),
        "rules:\n  comments-indentation: enable\n  quoted-strings: enable\n",
    )
    .unwrap();

    let (code, _, stderr) = run(ryl(dir.path()).arg("check").arg("--fix").arg(&file));
    assert_eq!(code, 0, "fix should succeed: {stderr}");
    assert!(
        stderr.contains("(3 fixed, 0 remaining)"),
        "expected nothing left for a second --fix: {stderr}"
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "a: 'b c'\n# x\nd: 'e'\n"
    );
}

#[test]
fn fix_with_toml_allow_double_quotes_for_escaping_silences_quoted_strings_diagnostic() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "message: \"line1\\nline2\"\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules.quoted-strings]\nquote-type = \"single\"\nrequired = \"only-when-needed\"\nallow-double-quotes-for-escaping = true\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe).arg("--fix").arg(&file));

    assert_eq!(
        code, 0,
        "fix should succeed without quoted-strings diagnostics: stdout={stdout} stderr={stderr}"
    );
    assert!(
        !stdout.contains("quoted-strings") && !stderr.contains("quoted-strings"),
        "allow-double-quotes-for-escaping should silence quoted-strings diagnostic: stdout={stdout} stderr={stderr}"
    );
    let fixed = fs::read_to_string(&file).unwrap();
    assert!(
        fixed.contains("\"line1\\nline2\""),
        "double-quoted escape sequence should be retained verbatim: {fixed:?}"
    );
}

#[test]
fn fix_handles_alias_value_without_desyncing_quoted_strings() {
    // Both quoted-strings fix passes (the consistent-style finder and the fixer)
    // must advance past an alias value; otherwise the key/value alternation
    // desyncs and the redundantly quoted value after it is misread as a key and
    // left unfixed.
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "anchor: &a 1\nref: *a\nval: \"x\"\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = \"disable\"\n[lint.rules.quoted-strings]\nquote-type = \"consistent\"\nrequired = \"only-when-needed\"\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe).arg("--fix").arg(&file));
    assert_eq!(
        code, 0,
        "fix should succeed: stdout={stdout} stderr={stderr}"
    );
    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "anchor: &a 1\nref: *a\nval: x\n",
        "the redundant quotes after an alias value must be removed: {fixed:?}"
    );
}

#[test]
fn fix_preserves_trailing_spaces_after_backslash_in_multiline_double_quoted_scalar() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: \"a\\  \n  b\"\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\ntrailing-spaces = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "key: \"a\\  \n  b\"\n",
        "stripping spaces between `\\` and the newline inside a multi-line double-quoted scalar would turn the backslash into a line-continuation escape and change the parsed value: {fixed:?}"
    );
}

#[test]
fn fix_strips_trailing_spaces_but_preserves_block_scalar_content() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(
        &file,
        "key: value   \nblock: |\n  line with trailing   \n  line two\n",
    )
    .unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\ntrailing-spaces = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "key: value\nblock: |\n  line with trailing   \n  line two\n",
        "trailing space outside block scalar should be stripped, inside preserved: {fixed:?}"
    );
    assert_eq!(code, 1, "the block scalar's spaces stay reported: {stderr}");
    assert!(
        stderr.contains("3:21") && stderr.contains("trailing-spaces"),
        "{stderr}"
    );
}

#[test]
fn fix_keeps_spaces_the_reference_parser_reads_as_block_scalar_content() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ntrailing-spaces = 'enable'\n",
    )
    .unwrap();
    for input in [
        "a: |+\n  \nb: 1\n",
        "a: |\n  \nb: 1\n",
        "a: >+\n  \nb: 1\n",
        "- |+\n   \n- x\n",
        "|2\n  x\n  ",
        "|-2\n  x\n  ",
        ">2\n  x\n  ",
        "|2+\n  x\n  ",
        "&a |2\n  x\n  ",
        "!foo |2\n  x\n  ",
    ] {
        fs::write(&file, input).unwrap();
        let (code, _, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
            .arg("check")
            .arg("--fix")
            .arg(&file));
        assert_eq!(code, 1, "{input:?}: {stderr}");
        assert!(stderr.contains("trailing-spaces"), "{input:?}: {stderr}");
        assert_eq!(fs::read_to_string(&file).unwrap(), input);
    }
}

#[test]
fn fix_inserts_document_start_marker_when_required() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: value\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "---\nkey: value\n",
        "missing --- should be prepended: {fixed:?}"
    );
    assert_eq!(code, 0, "fix should succeed: stderr={stderr}");
}

#[test]
fn fix_adds_document_start_after_an_end_marker_not_above_explicit_start() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "---\na: b\n...\nb: c\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "---\na: b\n...\n---\nb: c\n",
        "`---` goes after the `...`, not above the explicit start: {fixed:?}"
    );
}

#[test]
fn fix_document_start_skips_buffer_without_document_events() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "# just a comment\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'enable'\nnew-line-at-end-of-file = 'disable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "# just a comment\n",
        "comment-only buffer with no document events must not get a `---` inserted: {fixed:?}"
    );
}

#[test]
fn fix_comments_preserves_top_level_tagged_inline_quoted_scalar() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "!!str \"a #b\"\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\ncomments = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "!!str \"a #b\"\n",
        "top-level tagged inline quoted scalar must be left untouched: {fixed:?}"
    );
}

#[test]
fn fix_comments_preserves_tagged_inline_quoted_scalar_in_flow_contexts() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(
        &file,
        "seq: [!!str \"a #b\",!!str \"c #d\"]\nmap: {!!str \"e #f\": 1}\n",
    )
    .unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\ncomments = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "seq: [!!str \"a #b\",!!str \"c #d\"]\nmap: {!!str \"e #f\": 1}\n",
        "tagged inline quoted scalars inside flow seq/map (preceded by `[`, `,`, or `{{`) must be left untouched: {fixed:?}"
    );
}

#[test]
fn fix_comments_preserves_tagged_inline_quoted_scalar_value() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: !!str \"a #b\"\nanc: &x \"c #d\"\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\ncomments = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "key: !!str \"a #b\"\nanc: &x \"c #d\"\n",
        "`#` inside an inline quoted scalar preceded by a tag/anchor must not be treated as a comment: {fixed:?}"
    );
}

#[test]
fn fix_comments_preserves_quoted_value_after_flow_colon_without_space() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "flow: {\"a\":\"b #c\"}\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\ncomments = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "flow: {\"a\":\"b #c\"}\n",
        "`#` inside a quoted value immediately after a flow-context `:` must not be treated as a comment: {fixed:?}"
    );
}

#[test]
fn fix_preserves_top_level_tagged_block_scalar_body() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "!!str |\n  body   #c\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\ncomments = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "!!str |\n  body   #c\n",
        "top-level tagged block-scalar body must be left untouched: {fixed:?}"
    );
}

#[test]
fn fix_preserves_block_scalar_body_with_tag_and_anchor_headers() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(
        &file,
        "tagged: !!str |\n  body   #c\nanchored: &a >\n  more   #c\n",
    )
    .unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\ncomments = 'enable'\ntrailing-spaces = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "tagged: !!str |\n  body   #c\nanchored: &a >\n  more   #c\n",
        "tagged/anchored block-scalar bodies must be recognised and left untouched: {fixed:?}"
    );
}

#[test]
fn fix_does_not_skip_continuation_when_plain_scalar_ends_with_marker_like_suffix() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "desc: version >2\n  body   #c\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\ntrailing-spaces = 'enable'\ncomments = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "desc: version >2\n  body   # c\n",
        "plain scalar ending with `>2`/`|2`/`|` must not be treated as a block-scalar header — continuation lines must still receive comments-rule fixes: {fixed:?}"
    );
}

#[test]
fn fix_empty_lines_does_not_collapse_whitespace_only_lines() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: a\n   \nkey2: b\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\nempty-lines = { max = 0, max-start = 0, max-end = 0 }\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "key: a\n   \nkey2: b\n",
        "empty-lines::fix must match check's definition (truly empty lines only); whitespace-only lines belong to trailing-spaces: {fixed:?}"
    );
}

#[test]
fn fix_empty_lines_preserves_blanks_inside_multiline_plain_scalar() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: a\n\n  b\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\nempty-lines = { max = 0, max-start = 0, max-end = 0 }\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "key: a\n\n  b\n",
        "blank lines inside a multi-line plain scalar are paragraph breaks and must be preserved: {fixed:?}"
    );
}

#[test]
fn fix_empty_lines_preserves_blanks_inside_flow_quoted_value_without_space() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "flow: {\"a\":\"b\n\n c\"}\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\nempty-lines = { max = 0, max-start = 0, max-end = 0 }\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "flow: {\"a\":\"b\n\n c\"}\n",
        "blank lines inside a quoted value immediately after a flow-context `:` must be preserved: {fixed:?}"
    );
}

#[test]
fn fix_comments_handles_quote_chars_at_line_start_and_in_plain_scalars() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(
        &file,
        "'quoted-key': value\nplain: a\"b\nother: c #comment\n",
    )
    .unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\ncomments = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "'quoted-key': value\nplain: a\"b\nother: c  # comment\n",
        "quote at line start should toggle quote state cleanly; `\"` inside plain scalar must not toggle; comment fix must run for `other: c #comment`: {fixed:?}"
    );
}

#[test]
fn fix_skips_document_start_when_yaml_directive_present() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "%YAML 1.1\nkey: value\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "%YAML 1.1\nkey: value\n",
        "fix must not rewrite files with YAML directives: {fixed:?}"
    );
}

#[test]
fn fix_appends_document_end_marker_when_required() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "---\nkey: value\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-end = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "---\nkey: value\n...\n",
        "missing ... should be appended: {fixed:?}"
    );
    assert_eq!(code, 0, "fix should succeed: stderr={stderr}");
}

#[test]
fn fix_document_end_appends_marker_when_leading_comments_precede_start_marker() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "# c\n---\nkey: value\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-end = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "# c\n---\nkey: value\n...\n",
        "leading comments/blanks before the only `---` must not be treated as a separate document — fix must still append `...`: {fixed:?}"
    );
}

#[test]
fn fix_adds_document_end_to_every_document_of_a_stream() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: a\n---\nkey: b\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-end = 'enable'\ndocument-start = 'disable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(fixed, "key: a\n...\n---\nkey: b\n...\n");
}

#[test]
fn fix_uses_crlf_when_buffer_uses_crlf_line_endings() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: value\r\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'enable'\ndocument-end = 'enable'\nnew-lines = 'disable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "---\r\nkey: value\r\n...\r\n",
        "marker insertions must use the buffer's line ending: {fixed:?}"
    );
}

#[test]
fn fix_appends_newline_when_buffer_lacks_final_newline() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: value").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-end = 'enable'\ndocument-start = 'disable'\nnew-line-at-end-of-file = 'disable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "key: value\n...\n",
        "fix must insert a newline before `...` when buffer lacks one: {fixed:?}"
    );
}

#[test]
fn fix_preserves_block_scalar_body_when_marker_carries_indent_indicator() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(
        &file,
        "literal: |2\n   line with trailing   \n   line two\n",
    )
    .unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\ntrailing-spaces = 'enable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "literal: |2\n   line with trailing   \n   line two\n",
        "explicit-indent block-scalar bodies must be left untouched: {fixed:?}"
    );
}

#[test]
fn fix_preserves_block_scalar_body_with_chomp_and_indent_indicator() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "folded: >-2\n   first\n\n   second\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\nempty-lines = { max = 0, max-start = 0, max-end = 0 }\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "folded: >-2\n   first\n\n   second\n",
        "explicit-chomp-and-indent block-scalar bodies must keep their blank lines: {fixed:?}"
    );
}

#[test]
fn fix_preserves_blank_lines_inside_multiline_double_quoted_scalar() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: \"a\n\n b\"\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\nempty-lines = { max = 0, max-start = 0, max-end = 0 }\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "key: \"a\n\n b\"\n",
        "blank lines inside a multi-line double-quoted scalar must be preserved: {fixed:?}"
    );
}

#[test]
fn fix_trims_blanks_after_plain_scalar_containing_apostrophe() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: it's\n\n\nkey2: b\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\nempty-lines = { max = 0, max-start = 0, max-end = 0 }\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "key: it's\nkey2: b\n",
        "apostrophe inside a plain scalar must not block trimming of subsequent blank-line runs: {fixed:?}"
    );
}

#[test]
fn fix_handles_doubled_quote_escape_in_multiline_single_quoted_scalar() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: 'a''b\n\n c'\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\nempty-lines = { max = 0, max-start = 0, max-end = 0 }\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "key: 'a''b\n\n c'\n",
        "doubled '' escape inside a multi-line single-quoted scalar must not exit quote tracking: {fixed:?}"
    );
}

#[test]
fn fix_preserves_blank_lines_inside_multiline_single_quoted_scalar() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "key: 'a\n\n b'\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ndocument-start = 'disable'\nempty-lines = { max = 0, max-start = 0, max-end = 0 }\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "key: 'a\n\n b'\n",
        "blank lines inside a multi-line single-quoted scalar must be preserved: {fixed:?}"
    );
}

#[test]
fn fix_trims_consecutive_blank_lines_outside_block_scalars() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(
        &file,
        "key: a\n\n\n\n\nblock: |\n  one\n\n\n  two\nlast: z\n",
    )
    .unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\nempty-lines = { max = 2, max-start = 0, max-end = 0 }\ndocument-start = 'disable'\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let _ = run(Command::new(exe).arg("--fix").arg(&file));

    let fixed = fs::read_to_string(&file).unwrap();
    assert_eq!(
        fixed, "key: a\n\n\nblock: |\n  one\n\n\n  two\nlast: z\n",
        "outside runs trimmed to max=2, inner block-scalar blanks preserved: {fixed:?}"
    );
}

#[test]
fn fix_sorts_keys_and_reports_mappings_it_leaves_unsorted() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(
        &file,
        "# Gamma.\ngamma: 3  # g\nalpha: 1\nflow: {b: 1, a: 2}\n",
    )
    .unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\nkey-ordering = 'enable'\n",
    )
    .unwrap();

    let (code, stdout, stderr) =
        run(ryl(dir.path()).arg("check").arg("--diff").arg(&file));
    assert_eq!(code, 1, "a sort is pending: stderr={stderr}");
    assert!(
        stdout.contains("+alpha: 1\n+flow: {b: 1, a: 2}\n"),
        "diff previews the sort: {stdout}"
    );
    assert!(
        stderr.contains(":2:14 key-ordering not fixed: flow mappings are not sorted"),
        "--diff reports the unsorted mapping: {stderr}"
    );

    let (code, _stdout, stderr) =
        run(ryl(dir.path()).arg("check").arg("--fix").arg(&file));
    assert_eq!(code, 1, "the flow mapping stays reported: stderr={stderr}");
    assert!(
        stderr.contains(
            "input.yaml:2:14 key-ordering not fixed: flow mappings are not sorted"
        ) && stderr.contains("Found 3 problems (2 fixed, 1 remaining)."),
        "notice and summary: {stderr}"
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "alpha: 1\nflow: {b: 1, a: 2}\n# Gamma.\ngamma: 3  # g\n"
    );
}

#[test]
fn unfixable_key_ordering_leaves_keys_and_prints_no_notice() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "b: 1\na: {d: 1, c: 2}\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\nkey-ordering = 'enable'\n[lint]\nunfixable = ['key-ordering']\n",
    )
    .unwrap();

    let (code, _stdout, stderr) =
        run(ryl(dir.path()).arg("check").arg("--fix").arg(&file));
    assert_eq!(code, 1, "stderr={stderr}");
    assert!(!stderr.contains("not fixed"), "no notice: {stderr}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "b: 1\na: {d: 1, c: 2}\n"
    );
}

#[test]
fn fix_leaves_file_unchanged_when_min_spacing_exceeds_max() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "a: {x: 1}\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules.braces]\nmin-spaces-inside = 3\nmax-spaces-inside = 1\n",
    )
    .unwrap();

    let (code, _, stderr) = run(ryl(dir.path()).arg("check").arg("--fix").arg(&file));
    assert_eq!(code, 1, "braces diagnostics should remain: {stderr}");
    assert!(
        stderr.contains("Found 2 problems (0 fixed, 2 remaining)."),
        "expected no fixes in summary: {stderr}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "a: {x: 1}\n");
}

#[test]
fn fix_summary_counts_fixes_that_introduce_another_rules_problem() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("input.yaml");
    fs::write(&file, "a: {x: 1}\n").unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules.braces]\nmin-spaces-inside = 1\nmax-spaces-inside = 1\n[lint.rules.line-length]\nmax = 10\n",
    )
    .unwrap();

    let (code, _, stderr) = run(ryl(dir.path()).arg("check").arg("--fix").arg(&file));
    assert_eq!(
        code, 1,
        "the new line-length problem should remain: {stderr}"
    );
    assert!(
        stderr.contains("Found 3 problems (2 fixed, 1 remaining)."),
        "expected both braces fixes counted: {stderr}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), "a: { x: 1 }\n");
}

#[test]
fn hard_links_count_each_path_in_one_legacy_directive_summary() {
    let dir = tempdir().unwrap();
    let first = dir.path().join("a.yaml");
    let second = dir.path().join("b.yaml");
    fs::write(dir.path().join(".ryl.toml"), "[lint]\n").unwrap();
    fs::write(&first, "# yamllint enable\na: 1").unwrap();
    fs::hard_link(&first, &second).unwrap();

    let (code, _, stderr) = run(ryl(dir.path())
        .args([
            "check",
            "--fix",
            "--no-cache",
            "--enable",
            "new-line-at-end-of-file",
        ])
        .arg(&first)
        .arg(&second));
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        stderr.matches("directive aliases are deprecated").count(),
        1,
        "{stderr}"
    );
    assert!(stderr.contains("deprecated in 2 files;"), "{stderr}");
    assert_eq!(
        fs::read_to_string(&second).unwrap(),
        "# yamllint enable\na: 1\n"
    );
}
