use std::fs;
use std::process::Command;

use tempfile::tempdir;

use crate::common;
use common::cli::{run, ryl_on};

fn project(
    config: &str,
    name: &str,
    body: &str,
) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join(".ryl.toml"), config).unwrap();
    let file = dir.path().join(name);
    fs::write(&file, body.as_bytes()).unwrap();
    (dir, file)
}

fn fix(file: &std::path::Path) -> (i32, String, String) {
    run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .arg("--fix")
        .arg(file))
}

const TRAILING: &str =
    "files = { markdown = [\"*.md\"] }\n[lint.rules]\ntrailing-spaces = \"enable\"\n";
const COMMAS: &str =
    "files = { markdown = [\"*.md\"] }\n[lint.rules]\ncommas = \"enable\"\n";

#[test]
fn fix_rewrites_indented_fenced_block_preserving_indent() {
    let body = "- item\n\n  ```yaml\n  nums: [1,2,3]\n  ```\n";
    let (_dir, file) = project(COMMAS, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "- item\n\n  ```yaml\n  nums: [1, 2, 3]\n  ```\n",
        "fenced block fixed and re-indented to the fence column"
    );
}

#[test]
fn fix_preserves_crlf_in_fenced_block() {
    let body = "# t\r\n\r\n```yaml\r\nnums: [1,2,3]\r\n```\r\n";
    let (_dir, file) = project(COMMAS, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "# t\r\n\r\n```yaml\r\nnums: [1, 2, 3]\r\n```\r\n",
        "CRLF newlines must be preserved through the fix"
    );
}

#[test]
fn fix_skips_and_reports_unparsable_embedded_region() {
    // An embedded region with an undefined alias does not parse, so the strict gate
    // skips it (its commas issue stays unfixed) and the CLI reports the skip mapped
    // to the alias's line in the host markdown document.
    let body = "# title\n\n```yaml\na: *missing\nb: [1,2]\n```\n";
    let (_dir, file) = project(COMMAS, "doc.md", body);

    let (_code, _out, err) = fix(&file);

    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        body,
        "an unparsable embedded region is left unchanged"
    );
    assert!(
        err.contains("skipped by --fix")
            && err.contains("unknown anchor")
            && err.contains("doc.md:4:"),
        "skip notice maps to the alias's host line: {err}"
    );
}

#[test]
fn fix_skip_notice_uses_post_fix_line_after_earlier_region_shrinks() {
    // An earlier region's empty-lines fix removes blank lines, shifting the later
    // unparsable region up; the skip notice must point at the alias's line in the
    // WRITTEN file (10), not its original line (12).
    let config =
        "files = { markdown = [\"*.md\"] }\n[lint.rules.empty-lines]\nmax = 1\n";
    let body = "# t\n\n```yaml\na: 1\n\n\n\nb: 2\n```\n\n```yaml\nc: *missing\n```\n";
    let (_dir, file) = project(config, "doc.md", body);

    let (_code, _out, err) = fix(&file);

    assert!(
        err.contains("doc.md:10:") && err.contains("unknown anchor"),
        "skip notice must use the post-fix line (10): {err}"
    );
    assert!(
        !err.contains("doc.md:12:"),
        "must not report the stale pre-fix line 12: {err}"
    );
}

#[test]
fn fix_handles_front_matter_and_multiple_fenced_blocks() {
    let body = "---\nfoo: [1,2]\n---\n\n```yaml\nbar: [3,4]\n```\n\nText\n\n```yaml\nbaz: [5,6]\n```\n";
    let (_dir, file) = project(COMMAS, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "---\nfoo: [1, 2]\n---\n\n```yaml\nbar: [3, 4]\n```\n\nText\n\n```yaml\nbaz: [5, 6]\n```\n",
        "front matter and every fenced block must be fixed back-to-front"
    );
}

#[test]
fn fix_does_not_inject_document_start_or_final_newline() {
    let config = "files = { markdown = [\"*.md\"] }\n[lint.rules]\ndocument-start = \"enable\"\ntrailing-spaces = \"enable\"\n";
    let body = "---\nfoo: bar  \n---\n\n```yaml\nbaz: qux  \n```\n";
    let (_dir, file) = project(config, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "---\nfoo: bar\n---\n\n```yaml\nbaz: qux\n```\n",
        "file-shape rules must not inject --- or trailing newlines into fragments"
    );
}

#[test]
fn fix_skips_ragged_indent_block_but_reports() {
    let body = "Intro\n\n   ```yaml\n   a: [1,2 ]\n  b: 3\n   ```\n";
    let (_dir, file) = project(COMMAS, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 1, "stderr={err}");
    assert!(err.contains("4:10") && err.contains("commas"), "{err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        body,
        "ragged-indent block must be left byte-identical"
    );
}

#[test]
fn fix_rewrites_tab_indented_block_preserving_tab() {
    let body = "- item\n\n\t```yaml\n\tnums: [1,2]\n\t```\n";
    let (_dir, file) = project(COMMAS, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "- item\n\n\t```yaml\n\tnums: [1, 2]\n\t```\n",
        "a uniformly tab-indented fence is fixed with its tab prefix preserved"
    );
}

#[test]
fn fix_rewrites_blockquoted_fence_preserving_markers() {
    let body = "> ```yaml\n> nums: [1,2]\n> more: [3,4]\n> ```\n";
    let (_dir, file) = project(COMMAS, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "> ```yaml\n> nums: [1, 2]\n> more: [3, 4]\n> ```\n",
        "a blockquoted fence is fixed with its `> ` prefix preserved on every line"
    );
}

#[test]
fn fix_handles_unclosed_fence_at_eof() {
    let body = "# t\n\n```yaml\nnums: [1,2]";
    let (_dir, file) = project(COMMAS, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "# t\n\n```yaml\nnums: [1, 2]",
        "unclosed fence is fixed without inventing a closing fence or newline"
    );
}

#[test]
fn fix_preserves_utf8_bom() {
    let body = "\u{feff}---\nfoo: bar  \n---\n";
    let (_dir, file) = project(TRAILING, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 0, "stderr={err}");
    let fixed = fs::read(&file).unwrap();
    assert_eq!(&fixed[..3], &[0xEF, 0xBB, 0xBF], "BOM must be preserved");
    assert_eq!(
        String::from_utf8(fixed).unwrap(),
        "\u{feff}---\nfoo: bar\n---\n",
        "content after the BOM must be fixed"
    );
}

#[test]
fn fix_is_idempotent() {
    let body = "---\nfoo: [1,2]\n---\n";
    let (_dir, file) = project(COMMAS, "doc.md", body);

    let (_c, _o, _e) = fix(&file);
    let once = fs::read_to_string(&file).unwrap();
    let (code, _out, err) = fix(&file);
    let twice = fs::read_to_string(&file).unwrap();

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(once, twice, "a second --fix must be a no-op");
    assert!(
        !err.contains("fixed"),
        "no fixes reported on the second run: {err}"
    );
}

#[test]
fn fix_reports_fixed_and_remaining_summary() {
    let config = "files = { markdown = [\"*.md\"] }\n[lint.rules]\ncommas = \"enable\"\nempty-values = \"enable\"\n";
    let body = "```yaml\nnums: [1,2]\nfoo:\n```\n";
    let (_dir, file) = project(config, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 1, "stderr={err}");
    assert!(err.contains("(1 fixed, 1 remaining)"), "{err}");
}

#[test]
fn fix_leaves_clean_markdown_untouched() {
    let body = "---\nfoo: bar\n---\n";
    let (_dir, file) = project(COMMAS, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        body,
        "no fixes, no rewrite"
    );
    assert!(!err.contains("fixed"), "{err}");
}

#[test]
fn fix_skips_empty_region() {
    let body = "---\n   \n---\n\n```yaml\nnums: [1,2]\n```\n";
    let (_dir, file) = project(COMMAS, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "---\n   \n---\n\n```yaml\nnums: [1, 2]\n```\n",
        "whitespace-only region is skipped while the fixable block is fixed"
    );
}

#[test]
fn markdown_flag_is_noop_when_globs_already_configured() {
    let body = "```yaml\nnums: [1,2]\n```\n";
    let (_dir, file) = project(COMMAS, "doc.md", body);

    let (code, _out, err) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .arg("--fix")
        .arg("--markdown")
        .arg(&file));

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "```yaml\nnums: [1, 2]\n```\n",
        "--markdown leaves an already-configured markdown glob set untouched"
    );
}

#[test]
fn markdown_flag_scans_directory() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ncommas = \"enable\"\n",
    )
    .unwrap();
    fs::write(dir.path().join("doc.md"), "```yaml\nnums: [1,2]\n```\n").unwrap();

    let (code, _out, err) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .arg("--markdown")
        .arg(dir.path()));

    assert_eq!(code, 1, "stderr={err}");
    assert!(
        err.contains("commas"),
        "directory scan with --markdown: {err}"
    );
}

#[test]
fn fix_missing_markdown_file_reports_read_error() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join(".ryl.toml"), COMMAS).unwrap();
    let file = dir.path().join("missing.md");

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 2, "missing markdown file must fail: {err}");
    assert!(err.contains("failed to read"), "{err}");
}

#[test]
fn fix_markdown_write_error_is_reported() {
    let (_dir, file) = project(COMMAS, "doc.md", "```yaml\nnums: [1,2]\n```\n");

    let original_permissions = fs::metadata(&file).unwrap().permissions();
    let mut perms = original_permissions.clone();
    perms.set_readonly(true);
    fs::set_permissions(&file, perms).unwrap();
    if fs::OpenOptions::new().write(true).open(&file).is_ok() {
        fs::set_permissions(&file, original_permissions).unwrap();
        return;
    }

    let (code, _out, err) = fix(&file);

    fs::set_permissions(&file, original_permissions).unwrap();

    assert_eq!(code, 2, "read-only markdown fix must fail: {err}");
    assert!(err.contains("failed to write fixed file"), "{err}");
}

#[test]
fn fix_does_not_corrupt_fence_inside_front_matter() {
    let body = "---\nzzz: [9,9]\nfoo: |\n  ```yaml\n  bar: [1,2]\n  ```\n---\n";
    let (_dir, file) = project(COMMAS, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "---\nzzz: [9, 9]\nfoo: |\n  ```yaml\n  bar: [1,2]\n  ```\n---\n",
        "a fence nested in a front-matter scalar must not be fixed as standalone \
         YAML or cause overlapping-splice corruption"
    );
}

#[test]
fn markdown_flag_applies_to_global_config() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("doc.md");
    fs::write(&file, "```yaml\nnums: [1,2]\n```\n").unwrap();

    let (code, _out, err) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .arg("--markdown")
        .arg("-d")
        .arg("rules: {commas: enable}")
        .arg(&file));

    assert_eq!(code, 1, "stderr={err}");
    assert!(
        err.contains("commas"),
        "--markdown must enable markdown on a -d/-c global config: {err}"
    );
}

#[test]
fn fix_drops_fence_crossing_front_matter_terminator() {
    let body = "---\ntags: [x,y]\ndesc: |\n  ```yaml\n  inner: [1,2]\n---\nafter: [3,4]\n```\n\ntext\n";
    let (_dir, file) = project(COMMAS, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "---\ntags: [x, y]\ndesc: |\n  ```yaml\n  inner: [1,2]\n---\nafter: [3,4]\n```\n\ntext\n",
        "only the front matter is fixed; a fence crossing the terminator is left \
         untouched (no overlapping splice)"
    );
}

#[test]
fn fix_leaves_fence_inside_disabled_front_matter_untouched() {
    let config = "files = { markdown = [\"*.md\"] }\nmarkdown = { front-matter = false }\n[lint.rules]\ncommas = \"enable\"\n";
    let body = "---\ndesc: |\n  ```yaml\n  inner: [1,2]\n  ```\n---\n\ntext\n";
    let (_dir, file) = project(config, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        body,
        "front-matter content (including a nested fence) must be untouched when \
         front-matter is disabled"
    );
}

#[test]
fn fix_drops_fence_opening_on_last_front_matter_line() {
    let body = "---\ndesc: |\n  ```yaml\n---\nafter: [1,2]\n```\n";
    let (_dir, file) = project(COMMAS, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        body,
        "a fence opening on the last front-matter line is not a body fence; --fix \
         must leave the document untouched"
    );
}

#[test]
fn markdown_flag_wins_over_overlapping_yaml_glob() {
    let config = "files = { yaml = [\"*.md\"] }\n[lint.rules]\ncommas = \"enable\"\n";
    let (_dir, file) = project(config, "doc.md", "```yaml\nnums: [1,2]\n```\n");

    let (code, _out, err) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .arg("--markdown")
        .arg(&file));

    assert_eq!(code, 1, "stderr={err}");
    assert!(err.contains("commas"), "linted as markdown: {err}");
    assert!(
        !err.contains("matches both"),
        "--markdown-injected globs must win over yaml on overlap: {err}"
    );
}

#[test]
fn markdown_flag_enables_fix_without_files_glob() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ncommas = \"enable\"\n",
    )
    .unwrap();
    let file = dir.path().join("doc.md");
    fs::write(&file, "```yaml\nnums: [1,2]\n```\n").unwrap();

    let (code, _out, err) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .arg("--fix")
        .arg("--markdown")
        .arg(&file));

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "```yaml\nnums: [1, 2]\n```\n",
        "--markdown enables embedded-YAML fixing without a [files].markdown glob"
    );
}

#[test]
fn fix_recases_truthy_in_front_matter_and_fenced_block() {
    let config = "files = { markdown = [\"*.md\"] }\n[lint.rules.truthy]\n";
    let body = "---\nenabled: TRUE\n---\n\nTrue text\n\n```yaml\nvisible: False\n```\n";
    let (_dir, file) = project(config, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 0, "stderr={err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "---\nenabled: true\n---\n\nTrue text\n\n```yaml\nvisible: false\n```\n"
    );
}

#[test]
fn fix_sorts_embedded_keys_and_maps_the_not_fixed_notice() {
    let config =
        "files = { markdown = [\"*.md\"] }\n[lint.rules]\nkey-ordering = \"enable\"\n";
    let body = "---\nb: 1\na: 2\n---\n\n# t\n\n```yaml\nd: 1\nc: 2\n```\n\n> ```yaml\n> {f: 1, e: 2}\n> ```\n";
    let (_dir, file) = project(config, "doc.md", body);

    let (code, _out, err) = fix(&file);

    assert_eq!(code, 1, "the flow mapping stays reported: {err}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        body.replace("b: 1\na: 2", "a: 2\nb: 1")
            .replace("d: 1\nc: 2", "c: 2\nd: 1"),
    );
    assert!(
        err.contains(
            "doc.md:14:10 key-ordering not fixed: flow mappings are not sorted"
        ),
        "notice maps to the host line and column: {err}"
    );
}

#[test]
fn diff_reports_embedded_not_fixed_notice_against_fixed_text() {
    let config =
        "files = { markdown = [\"*.md\"] }\n[lint.rules]\nkey-ordering = \"enable\"\n";
    let body = "```yaml\nd: 1\nc: 2\n```\n\n```yaml\n{f: 1, e: 2}\n```\n\n```yaml\na: *missing\n```\n";
    let (_dir, file) = project(config, "doc.md", body);

    let (code, out, err) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .arg("check")
        .arg("--diff")
        .arg(&file));

    assert_eq!(code, 1, "a sort is pending: {err}");
    assert!(out.contains("+c: 2\n"), "diff sorts the first block: {out}");
    assert!(
        err.contains("doc.md:7:8 key-ordering not fixed: flow mappings are not sorted")
            && err.contains("doc.md:11:4 skipped by --diff"),
        "both notices: {err}"
    );
}

#[test]
fn a_repeated_region_reports_its_own_notice_on_the_lines_written() {
    let ambiguous = "```yaml\n-\n  a: |+\n\n  # x\n```\n";
    let joined = ambiguous.replace("-\n  a", "- a");
    let host = |region: &str, spaces: &str| {
        format!("{region}\n```yaml\nb:{spaces}1\n```\n\n{region}")
    };
    let input = host(ambiguous, "   ");
    let args = ["format", "--markdown", "--output-format", "parsable"];
    let (_, _, notices, output) = ryl_on(Some("[format]\n"), &input, &args);
    assert_eq!(output, host(&joined, " "));
    for line in [2, 12] {
        let notice = format!("a.md:{line}:1 indentation not fixed: cannot format");
        assert!(notices.contains(&notice), "{notices}");
    }
    let args = [
        "format",
        "--check",
        "--markdown",
        "--output-format",
        "parsable",
    ];
    let (_, stdout, stderr, _) = ryl_on(Some("[format]\n"), &input, &args);
    for line in [2, 13] {
        let notice = format!("a.md:{line}:1: [error] cannot format");
        assert!(stderr.contains(&notice), "{stdout}{stderr}");
    }
}

#[test]
fn a_repeated_region_keeps_its_ignored_tab_unreported() {
    let ignored = "```yaml\nk: 1\n# ryl format-ignore\na:\n    -\tx\n```\n";
    let input = format!("{ignored}\n```yaml\nb: 1\n```\n\n{ignored}");
    let args = ["format", "--markdown", "--no-cache", "--check"];
    let (code, _, stderr, _) = ryl_on(Some("[format]\n"), &input, &args);
    assert_eq!((code, stderr.as_str()), (0, "1 file already formatted\n"));
}

#[test]
fn a_repeated_repairable_region_is_repaired_only_where_its_fence_allows() {
    let uneven = " ~~~yaml\n a: 'b\nc'\n ~~~\n";
    let even = "~~~yaml\na: 'b\nc'\n~~~\n";
    let other = "~~~yaml\nb: 1\n~~~\n";
    let input = [even, other, uneven].join("\n");
    let args = ["format", "--markdown", "--no-cache"];
    let (code, _, stderr, output) = ryl_on(Some("[format]\n"), &input, &args);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(output, ["~~~yaml\na: b c\n~~~\n", other, uneven].join("\n"));
}

#[test]
fn an_unevenly_indented_fence_that_would_change_is_refused() {
    let input = " ~~~yaml\na:\n  -\tx\n ~~~\n";
    for (mode, expected) in [(None, 0), (Some("--check"), 1), (Some("--diff"), 1)] {
        let args: Vec<_> = ["format", "--markdown", "--no-cache"]
            .into_iter()
            .chain(mode)
            .collect();
        let (code, _, stderr, output) = ryl_on(Some("[format]\n"), input, &args);
        assert_eq!(
            (code, output.as_str()),
            (expected, input),
            "{mode:?}: {stderr}"
        );
        assert_eq!(stderr.matches("unevenly indented").count(), 1, "{stderr}");
    }
}
