use crate::common;
use common::cli::run;

use std::fs;
use std::process::Command;

use tempfile::tempdir;

fn disable_doc_start_config(dir: &std::path::Path) -> std::path::PathBuf {
    let cfg = dir.join("config.toml");
    fs::write(
        &cfg,
        "[lint.rules]\ndocument-start = \"disable\"\nnew-line-at-end-of-file = \"enable\"\n",
    )
    .unwrap();
    cfg
}

#[test]
fn parsable_format_outputs_expected_diagnostic() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dir.path().join("missing.yaml");
    fs::write(&file, "key: value").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("parsable")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "parsable format should keep error exit");
    assert!(stdout.is_empty(), "parsable format should write to stderr");
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 1, "expected single diagnostic line: {stderr}");
    let line = lines[0];
    assert!(
        line.contains(&format!(":{}:{}: [error]", 1, 11)),
        "missing location: {line}"
    );
    assert!(
        line.contains(
            "no new line character at the end of file (new-line-at-end-of-file)"
        ),
        "unexpected diagnostic payload: {line}"
    );

    let warn_cfg = dir.path().join("config-warning.toml");
    fs::write(
        &warn_cfg,
        "[lint.rules]\ndocument-start = \"disable\"\nnew-line-at-end-of-file = { level = \"warning\" }\n",
    )
    .unwrap();
    let (warn_code, warn_stdout, warn_stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("parsable")
        .arg("-c")
        .arg(&warn_cfg)
        .arg(&file));
    assert_eq!(warn_code, 0, "warning-level parsable format should exit 0");
    assert!(warn_stdout.is_empty(), "warnings should emit on stderr");
    assert!(
        warn_stderr.contains("[warning]"),
        "expected warning line: {warn_stderr}"
    );
}

#[test]
fn parsable_format_omits_rule_suffix_for_syntax_errors() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dir.path().join("invalid.yaml");
    fs::write(&file, "foo: [1, 2\n").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("parsable")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "syntax errors should exit 1");
    assert!(
        stdout.is_empty(),
        "syntax diagnostics should print to stderr"
    );
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 1, "expected single diagnostic line: {stderr}");
    let diagnostic = lines[0];
    assert!(
        diagnostic.contains("[error]"),
        "syntax diagnostic must report an error: {diagnostic}"
    );
    assert!(
        diagnostic.contains("(syntax)"),
        "missing syntax marker: {diagnostic}"
    );
    assert!(
        !diagnostic.contains("(syntax) ("),
        "syntax diagnostics must not include rule suffix: {diagnostic}"
    );
}

#[test]
fn standard_format_omits_rule_suffix_for_syntax_errors() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dir.path().join("invalid.yaml");
    fs::write(&file, "foo: [1, 2\n").unwrap();

    let (code, stdout, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .arg("check")
        .arg("--format")
        .arg("standard")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "syntax errors should fail: {stderr}");
    assert!(stdout.is_empty(), "standard diagnostics should use stderr");
    assert_eq!(
        stderr,
        format!(
            "{}\n  1:6       error    syntax error: unclosed bracket '[' (syntax)\n\n",
            file.display()
        )
    );
}

#[test]
fn github_format_emits_workflow_commands() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dir.path().join("missing.yaml");
    fs::write(&file, "key: value").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("github")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "github format should keep error exit");
    assert!(stdout.is_empty(), "github format writes to stderr");
    assert!(
        stderr.contains("::group::"),
        "missing GitHub group: {stderr}"
    );
    assert!(
        stderr.contains("::error file="),
        "missing GitHub error command: {stderr}"
    );
    assert!(
        stderr.contains("::endgroup::"),
        "missing GitHub endgroup: {stderr}"
    );
}

#[test]
fn github_format_omits_rule_marker_for_syntax_error() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dir.path().join("invalid.yaml");
    fs::write(&file, "foo: [1, 2\n").unwrap();

    let (code, stdout, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .arg("check")
        .arg("--format")
        .arg("github")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "syntax errors should fail: {stderr}");
    assert!(stdout.is_empty(), "GitHub diagnostics should use stderr");
    let diagnostic = stderr
        .lines()
        .find(|line| line.starts_with("::error file="))
        .expect("expected GitHub error command");
    assert_eq!(
        diagnostic.rsplit_once("::").map(|(_, message)| message),
        Some("1:6 syntax error: unclosed bracket '[' (syntax)"),
        "unexpected GitHub syntax diagnostic: {diagnostic}"
    );
}

#[test]
fn github_format_escapes_newlines_to_prevent_command_injection() {
    let dir = tempdir().unwrap();
    let cfg = dir.path().join("config.yml");
    fs::write(&cfg, "rules:\n  key-duplicates: enable\n").unwrap();
    let file = dir.path().join("inject.yaml");
    // A duplicate key whose name embeds a newline and a fake workflow command;
    // the key text is echoed verbatim into the key-duplicates message.
    fs::write(
        &file,
        "\"x\\n::error::INJECTED\": 1\n\"x\\n::error::INJECTED\": 2\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (_code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("github")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert!(
        stderr.contains("%0A"),
        "the newline in the key must be encoded as %0A: {stderr}"
    );
    assert!(
        !stderr.contains("\n::error::INJECTED"),
        "an embedded newline must not start a new ::error:: command: {stderr}"
    );
}

#[test]
fn human_formats_escape_control_characters_in_messages() {
    let dir = tempdir().unwrap();
    let cfg = dir.path().join("config.yml");
    fs::write(&cfg, "rules:\n  key-duplicates: enable\n").unwrap();
    let file = dir.path().join("esc.yaml");
    // A duplicate key carrying a raw ESC (YAML \x1b) echoed into the message; the
    // parsable format has no ANSI of its own, so any ESC in the output is the payload.
    fs::write(&file, "\"\\x1b[2Jx\": 1\n\"\\x1b[2Jx\": 2\n").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (_code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("parsable")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert!(
        !stderr.contains('\u{1b}'),
        "a raw ESC control char must not reach the terminal: {stderr:?}"
    );
    assert!(
        stderr.contains("\\u{1b}"),
        "the control char must be rendered as a visible escape: {stderr}"
    );
}

#[test]
fn github_format_escapes_control_chars_not_just_newlines() {
    let dir = tempdir().unwrap();
    let cfg = dir.path().join("config.yml");
    fs::write(&cfg, "rules:\n  key-duplicates: enable\n").unwrap();
    let file = dir.path().join("esc.yaml");
    fs::write(&file, "\"\\x1b[31mEVIL\": 1\n\"\\x1b[31mEVIL\": 2\n").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (_code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("github")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    // The GitHub format has no ANSI of its own, so a raw ESC would be the payload
    // reaching the CI log viewer; it must be rendered as a literal escape, not a
    // %XX (which the runner would decode back into a control char).
    assert!(
        !stderr.contains('\u{1b}'),
        "raw ESC must not reach the GitHub log: {stderr:?}"
    );
    assert!(
        stderr.contains("\\u{1b}"),
        "ESC must be rendered as a literal escape in the GitHub format: {stderr}"
    );
}

#[cfg(unix)]
#[test]
fn github_format_escapes_percent_cr_and_property_delimiters() {
    let dir = tempdir().unwrap();
    let cfg = dir.path().join("config.yml");
    fs::write(&cfg, "rules:\n  key-duplicates: enable\n").unwrap();
    // The filename's `:`/`,` exercise the `file=` property escaping; the duplicate
    // key carries a literal `%` and a CR into the message.
    let file = dir.path().join("we:ird,name.yaml");
    fs::write(&file, "\"a%b\\rc\": 1\n\"a%b\\rc\": 2\n").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (_code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("github")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert!(
        stderr.contains("%3A") && stderr.contains("%2C"),
        "`:` and `,` in the file= path must be percent-escaped: {stderr}"
    );
    assert!(
        stderr.contains("%25"),
        "a literal `%` must become %25: {stderr}"
    );
    assert!(stderr.contains("%0D"), "a CR must become %0D: {stderr}");
}

#[cfg(unix)]
#[test]
fn error_message_paths_are_escaped_in_github_format() {
    // A filename with an embedded newline + a fake workflow command, whose content
    // is invalid UTF-8 so linting fails and the error message (which embeds the
    // path) is emitted. The path must be sanitized so the newline cannot start a
    // new ::command:: in CI.
    let dir = tempdir().unwrap();
    let file = dir.path().join("evil\n::error::ARM_INJECT.yaml");
    fs::write(&file, [0x80u8]).unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (_code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("github")
        .arg("-d")
        .arg("rules:\n  document-start: enable\n")
        .arg(&file));
    assert!(
        !stderr.contains("\n::error::ARM_INJECT"),
        "an error-message path must not inject a workflow command: {stderr:?}"
    );
}

#[test]
fn colored_format_uses_ansi_sequences() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dir.path().join("missing.yaml");
    fs::write(&file, "key: value").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("colored")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "colored format should keep error exit");
    assert!(stdout.is_empty(), "colored format writes to stderr");
    assert!(
        stderr.contains("\u{001b}[4m") && stderr.contains("\u{001b}[31m"),
        "expected ANSI sequences in colored output: {stderr}"
    );

    let warn_cfg = dir.path().join("config-warning.toml");
    fs::write(
        &warn_cfg,
        "[lint.rules]\ndocument-start = \"disable\"\nnew-line-at-end-of-file = { level = \"warning\" }\n",
    )
    .unwrap();
    let (warn_code, warn_stdout, warn_stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("colored")
        .arg("-c")
        .arg(&warn_cfg)
        .arg(&file));
    assert_eq!(warn_code, 0, "warning-level colored output should exit 0");
    assert!(warn_stdout.is_empty(), "warnings should emit on stderr");
    assert!(
        warn_stderr.contains("\u{001b}[33mwarning")
            && warn_stderr.contains("(new-line-at-end-of-file)"),
        "expected colored warning payload: {warn_stderr}"
    );
}

#[test]
fn colored_format_omits_rule_suffix_for_syntax_errors() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dir.path().join("syntax.yaml");
    fs::write(&file, "foo: [1, 2\n").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("colored")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "syntax errors should exit 1");
    assert!(
        stdout.is_empty(),
        "syntax diagnostics should print to stderr"
    );
    let lines: Vec<&str> = stderr
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert!(
        lines.len() >= 2,
        "expected path and diagnostic lines: {stderr}"
    );
    let diagnostic = lines[1];
    assert!(
        diagnostic.contains("(syntax)"),
        "missing syntax marker: {diagnostic}"
    );
    assert!(
        !diagnostic.contains("  \u{001b}[2m("),
        "syntax diagnostics must not include colored rule suffix: {diagnostic}"
    );
}

#[test]
fn colored_format_matches_reference_layout() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("layout.yaml");
    fs::write(&file, "list: [1,2]\n").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("colored")
        .arg("-d")
        .arg("[lint.rules]\ncommas = \"enable\"\ndocument-start = { level = \"warning\" }\n")
        .arg(&file));
    assert_eq!(code, 1, "colored format should exit 1 when errors occur");
    assert!(
        stdout.is_empty(),
        "colored format diagnostics must print on stderr"
    );
    let expected = format!(
        "\u{001b}[4m{path}\u{001b}[0m\n  \u{001b}[2m1:1\u{001b}[0m       \u{001b}[33mwarning\u{001b}[0m  missing document start \"---\"  \u{001b}[2m(document-start)\u{001b}[0m\n  \u{001b}[2m1:10\u{001b}[0m      \u{001b}[31merror\u{001b}[0m    too few spaces after comma  \u{001b}[2m(commas)\u{001b}[0m\n\n",
        path = file.display()
    );
    assert_eq!(stderr, expected, "colored diagnostic payload mismatch");
}

#[test]
fn standard_format_remains_plain_text() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dir.path().join("missing.yaml");
    fs::write(&file, "key: value").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("standard")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "standard format should keep error exit");
    assert!(stdout.is_empty(), "standard format writes to stderr");
    assert!(
        !stderr.contains("\u{001b}"),
        "standard format should not use ANSI: {stderr}"
    );
    assert!(
        !stderr.contains("::group::"),
        "standard format should not emit GitHub commands: {stderr}"
    );
}

#[test]
fn auto_format_honors_force_color_env() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dir.path().join("missing.yaml");
    fs::write(&file, "key: value").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .env("FORCE_COLOR", "1")
        .env_remove("NO_COLOR")
        .env_remove("GITHUB_ACTIONS")
        .env_remove("GITHUB_WORKFLOW")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "auto format should keep error exit");
    assert!(
        stdout.is_empty(),
        "auto format writes diagnostics to stderr"
    );
    assert!(
        stderr.contains("\u{001b}[4m") && stderr.contains("\u{001b}[31m"),
        "force color should enable colored output: {stderr}"
    );
}

#[test]
fn auto_format_respects_no_color_env() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dir.path().join("missing.yaml");
    fs::write(&file, "key: value").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .env("FORCE_COLOR", "1")
        .env("NO_COLOR", "1")
        .env_remove("GITHUB_ACTIONS")
        .env_remove("GITHUB_WORKFLOW")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "auto format with NO_COLOR keeps error exit");
    assert!(stdout.is_empty(), "diagnostics should be on stderr");
    assert!(
        !stderr.contains("\u{001b}"),
        "NO_COLOR should disable ANSI sequences: {stderr}"
    );
}

#[test]
fn auto_format_without_color_env_uses_plain_output_for_piped_stderr() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dir.path().join("missing.yaml");
    fs::write(&file, "key: value").unwrap();

    let (code, stdout, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .arg("check")
        .env_remove("NO_COLOR")
        .env_remove("FORCE_COLOR")
        .env_remove("GITHUB_ACTIONS")
        .env_remove("GITHUB_WORKFLOW")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "missing newline should fail: {stderr}");
    assert!(stdout.is_empty(), "auto diagnostics should use stderr");
    assert!(
        stderr.contains("new-line-at-end-of-file") && !stderr.contains('\u{001b}'),
        "piped stderr should use plain diagnostics: {stderr}"
    );
}

// --- JUnit / GitLab report formats ---

/// A file missing its trailing newline trips `new-line-at-end-of-file`, giving every
/// report format at least one diagnostic to render.
fn dirty_yaml(dir: &std::path::Path) -> std::path::PathBuf {
    let file = dir.join("dirty.yaml");
    fs::write(&file, "key: value").unwrap();
    file
}

#[test]
fn gitlab_format_writes_json_array_to_stdout() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "gitlab format keeps the error exit code");
    assert!(
        stderr.is_empty(),
        "report formats go to stdout, not stderr: {stderr}"
    );
    let json: serde_json::Value =
        serde_json::from_str(&stdout).expect("gitlab output is a JSON array");
    let issues = json.as_array().expect("top level array");
    assert_eq!(issues.len(), 1, "one diagnostic expected: {stdout}");
    assert_eq!(issues[0]["check_name"], "new-line-at-end-of-file");
    assert_eq!(issues[0]["severity"], "major");
    assert_eq!(issues[0]["location"]["lines"]["begin"], 1);
}

#[test]
fn junit_format_writes_xml_to_stdout() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("junit")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "junit format keeps the error exit code");
    assert!(
        stderr.is_empty(),
        "report formats go to stdout, not stderr: {stderr}"
    );
    assert!(
        stdout.contains("<testsuites name=\"ryl\""),
        "junit output should start with a testsuites root: {stdout}"
    );
    assert!(
        stdout.contains("type=\"new-line-at-end-of-file\""),
        "the diagnostic's rule id should appear as the failure type: {stdout}"
    );
}

#[test]
fn output_file_writes_report_and_leaves_streams_clean() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());
    let report = dir.path().join("report.xml");
    fs::write(&report, "stale report".repeat(100)).unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("junit")
        .arg("-o")
        .arg(&report)
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "--output-file keeps the error exit code");
    assert!(
        stdout.is_empty(),
        "with --output-file nothing goes to stdout: {stdout}"
    );
    assert!(
        stderr.is_empty(),
        "with --output-file nothing goes to stderr: {stderr}"
    );
    let written = fs::read_to_string(&report).expect("report file written");
    assert!(
        written.contains("<testsuites"),
        "the report file holds the junit document: {written}"
    );
    assert!(!written.contains("stale report"), "{written}");
}

#[cfg(unix)]
#[test]
fn output_file_writes_report_to_piped_stdout() {
    check_output_file_descriptor("/dev/stdout");
}

#[cfg(unix)]
#[test]
fn output_file_writes_report_to_piped_stderr() {
    check_output_file_descriptor("/dev/stderr");
}

#[cfg(unix)]
#[test]
fn output_file_writes_report_to_piped_fd() {
    check_output_file_descriptor("/dev/fd/3");
}

#[cfg(unix)]
#[test]
fn output_file_accepts_a_device_that_cannot_be_truncated() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let (code, stdout, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .args([
            "check",
            "--output-format",
            "gitlab",
            "-o",
            "/dev/null",
            "-c",
        ])
        .arg(&cfg)
        .arg(dirty_yaml(dir.path())));
    assert_eq!(code, 1, "{stderr}");
    assert!(stdout.is_empty() && stderr.is_empty(), "{stdout}{stderr}");
}

#[cfg(unix)]
fn check_output_file_descriptor(path: &str) {
    use common::cli::run_with_deadline;

    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());
    let (code, stdout, stderr) = run_with_deadline(
        Command::new("sh")
            .args(["-c", r#"exec 3>&1; exec "$@""#, "sh"])
            .arg(env!("CARGO_BIN_EXE_ryl"))
            .args([
                "check",
                "--output-format",
                "gitlab",
                "--output-file",
                path,
                "-c",
            ])
            .arg(&cfg)
            .arg(&file),
    );
    assert_eq!(code, 1, "{path}: {stderr}");
    let (report, other) = if path == "/dev/stderr" {
        (stderr, stdout)
    } else {
        (stdout, stderr)
    };
    assert!(other.is_empty(), "{path}: {other}");
    assert_gitlab_report(&report);
}

#[cfg(unix)]
#[test]
fn output_file_sends_complete_report_to_a_fifo_reader() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    use common::cli::{make_pipe, output_tuple, wait_with_deadline};

    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());
    let fifo = dir.path().join("report.fifo");
    let received = dir.path().join("received.json");
    make_pipe(&fifo);

    let reader = Command::new("cat")
        .arg(&fifo)
        .stdout(fs::File::create(&received).unwrap())
        .spawn()
        .unwrap();
    let writer = common::cli::ryl(dir.path())
        .args(["check", "--output-format", "gitlab", "--output-file"])
        .arg(&fifo)
        .arg("-c")
        .arg(&cfg)
        .arg(&file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let writer = wait_with_deadline(writer, deadline);
    let reader = wait_with_deadline(reader, deadline);

    let (code, stdout, stderr) =
        output_tuple(writer.expect("ryl finished writing to the FIFO"));
    assert_eq!(code, 1, "{stderr}");
    assert!(stdout.is_empty() && stderr.is_empty(), "{stdout}{stderr}");
    assert!(
        reader
            .expect("cat received EOF from the FIFO")
            .status
            .success()
    );
    assert_gitlab_report(&fs::read_to_string(received).unwrap());
}

#[cfg(unix)]
fn assert_gitlab_report(report: &str) {
    let entries: Vec<serde_json::Value> = serde_json::from_str(report).unwrap();
    assert_eq!(entries.len(), 1, "{report}");
    assert_eq!(entries[0]["check_name"], "new-line-at-end-of-file");
}

#[test]
fn output_file_redirects_streaming_format() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());
    let report = dir.path().join("out.txt");

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("parsable")
        .arg("-o")
        .arg(&report)
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "redirected streaming format keeps the error exit");
    assert!(
        stderr.is_empty(),
        "--output-file diverts the streaming diagnostics: {stderr}"
    );
    let written = fs::read_to_string(&report).expect("report file written");
    assert!(
        written.contains(": [error]") && written.contains("new-line-at-end-of-file"),
        "the parsable diagnostic should be in the file: {written}"
    );
}

#[test]
fn output_file_open_failure_is_usage_error() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());
    // A path under a directory that does not exist cannot be created.
    let report = dir.path().join("missing-dir").join("report.json");

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("-o")
        .arg(&report)
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 2, "an unopenable --output-file is a usage error");
    assert!(
        stderr.contains("cannot open --output-file"),
        "expected an open-failure message: {stderr}"
    );
}

#[test]
fn diff_with_report_format_is_usage_error() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("--diff")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 2, "--diff with a report format is a usage error");
    assert!(
        stderr.contains("`--diff` cannot be combined with"),
        "expected the diff/report conflict message: {stderr}"
    );
}

#[test]
fn gitlab_reports_processing_error_as_blocker() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let missing = dir.path().join("absent.yaml");

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, _stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("-c")
        .arg(&cfg)
        .arg(&missing));
    assert_eq!(code, 1, "a file that cannot be read is an error");
    let json: serde_json::Value =
        serde_json::from_str(&stdout).expect("gitlab output is JSON");
    let issues = json.as_array().expect("array");
    assert_eq!(issues.len(), 1, "the read failure is one issue: {stdout}");
    assert_eq!(issues[0]["check_name"], "error");
    assert_eq!(issues[0]["severity"], "blocker");
}

#[test]
fn gitlab_format_reads_stdin_with_filename() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());

    let exe = env!("CARGO_BIN_EXE_ryl");
    let mut child = Command::new(exe)
        .arg("check")
        // The path is relativized against CI_PROJECT_DIR when set; clear it so the
        // assertion holds regardless of the surrounding (GitLab) CI environment.
        .env_remove("CI_PROJECT_DIR")
        .arg("-")
        .arg("--format")
        .arg("gitlab")
        .arg("--stdin-filename")
        .arg("nested/from-stdin.yaml")
        .arg("-c")
        .arg(&cfg)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn ryl");
    use std::io::Write as _;
    child.stdin.take().unwrap().write_all(b"key: value").ok();
    let out = child.wait_with_output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "stdin diagnostic keeps error exit"
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let json: serde_json::Value =
        serde_json::from_str(&stdout).expect("gitlab output is JSON");
    assert_eq!(
        json[0]["location"]["path"], "nested/from-stdin.yaml",
        "the stdin filename becomes location.path: {stdout}"
    );
}

#[test]
fn every_gitlab_target_gets_every_issue() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());
    let (one, two) = (dir.path().join("one.json"), dir.path().join("two.json"));

    let (code, _stdout, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .args(["check", "--format", "gitlab", "-o"])
        .arg(&one)
        .args(["--format", "gitlab", "-o"])
        .arg(&two)
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "{stderr}");
    let one = fs::read_to_string(&one).unwrap();
    assert!(one.contains("new-line-at-end-of-file"), "{one}");
    assert_eq!(fs::read_to_string(&two).unwrap(), one);
}

#[cfg(target_os = "linux")]
#[test]
fn output_file_write_failure_is_reported() {
    // `/dev/full` opens successfully but fails every write with ENOSPC, exercising the
    // destination-write error path (the one fallible step once rendering is done).
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("-o")
        .arg("/dev/full")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 2, "a failed write is a usage error");
    assert!(
        stderr.contains("failed to write output"),
        "expected a write-failure message: {stderr}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn stdout_write_failure_is_reported_once_output_ends() {
    // Stdout on `/dev/full` needs no truncation, so the failure surfaces only as the
    // buffered output is flushed.
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());
    for args in [
        &["check", "--format", "parsable", "-o", "-"][..],
        &["check", "--diff"],
        &["format", "--diff"],
    ] {
        let full = fs::File::options().write(true).open("/dev/full").unwrap();
        let (code, _stdout, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
            .args(args)
            .arg("-c")
            .arg(&cfg)
            .arg(&file)
            .stdout(full));
        assert_eq!(code, 2, "{args:?}: a failed write is a usage error");
        assert!(
            stderr.contains("failed to write output"),
            "{args:?}: expected a write-failure message: {stderr}"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn failed_stdout_still_closes_the_report_files() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());
    let (gitlab, junit) = (
        dir.path().join("report.json"),
        dir.path().join("report.xml"),
    );
    let full = fs::File::options().write(true).open("/dev/full").unwrap();

    let (code, _stdout, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .args([
            "check", "--format", "parsable", "-o", "-", "--format", "gitlab", "-o",
        ])
        .arg(&gitlab)
        .args(["--format", "junit", "-o"])
        .arg(&junit)
        .arg("-c")
        .arg(&cfg)
        .arg(&file)
        .stdout(full));
    assert_eq!(code, 2, "{stderr}");
    let issues: serde_json::Value = serde_json::from_slice(&fs::read(&gitlab).unwrap())
        .expect("a complete JSON report");
    assert_eq!(issues.as_array().map(Vec::len), Some(1), "{issues}");
    let xml = fs::read_to_string(&junit).unwrap();
    assert!(xml.trim_end().ends_with("</testsuites>"), "{xml}");
}

/// Spawn ryl reading `input` from stdin with the given args, returning (code, stdout, stderr).
fn run_stdin(args: &[&str], input: &[u8]) -> (i32, String, String) {
    let exe = env!("CARGO_BIN_EXE_ryl");
    let mut child = Command::new(exe)
        .arg("check")
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn ryl");
    use std::io::Write as _;
    // A usage error (e.g. a rejected `--output-file`) makes ryl exit before reading stdin,
    // closing the pipe; a broken-pipe write here is expected, so the exit code/output (not
    // the write) is what the caller asserts.
    child.stdin.take().unwrap().write_all(input).ok();
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy_owned(out.stdout),
        String::from_utf8_lossy_owned(out.stderr),
    )
}

#[test]
fn stdin_diff_with_report_format_is_usage_error() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let cfg = cfg.to_str().unwrap();

    let (code, _stdout, stderr) = run_stdin(
        &["-", "--format", "gitlab", "--diff", "-c", cfg],
        b"key: value",
    );
    assert_eq!(
        code, 2,
        "--diff with a report format is a usage error on stdin"
    );
    assert!(
        stderr.contains("`--diff` cannot be combined with"),
        "expected the diff/report conflict message: {stderr}"
    );
}

#[test]
fn stdin_output_file_without_format_is_usage_error() {
    // The stdin path resolves output targets too, so an unpaired `--output-file` is the
    // same usage error there as for file inputs.
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let report = dir.path().join("out.txt");
    let (code, _stdout, stderr) = run_stdin(
        &[
            "-",
            "-o",
            report.to_str().unwrap(),
            "-c",
            cfg.to_str().unwrap(),
        ],
        b"key: value",
    );
    assert_eq!(
        code, 2,
        "an unpaired --output-file is a usage error on stdin"
    );
    assert!(
        stderr.contains("--output-file must follow an --output-format"),
        "expected the unpaired-output message: {stderr}"
    );
}

#[test]
fn stdin_output_file_open_failure_is_usage_error() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let bad = dir.path().join("missing-dir").join("report.json");
    let (code, _stdout, stderr) = run_stdin(
        &[
            "-",
            "--format",
            "gitlab",
            "-o",
            bad.to_str().unwrap(),
            "-c",
            cfg.to_str().unwrap(),
        ],
        b"key: value",
    );
    assert_eq!(
        code, 2,
        "an unopenable --output-file is a usage error on stdin"
    );
    assert!(
        stderr.contains("cannot open --output-file"),
        "expected an open-failure message: {stderr}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn stdin_output_file_write_failure_is_reported() {
    // The stdin path writes through the same commit step; `/dev/full` opens but fails the
    // write, surfacing it on the stdin code path too.
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let (code, _stdout, stderr) = run_stdin(
        &[
            "-",
            "--format",
            "gitlab",
            "-o",
            "/dev/full",
            "-c",
            cfg.to_str().unwrap(),
        ],
        b"key: value",
    );
    assert_eq!(code, 2, "a failed write is a usage error on stdin");
    assert!(
        stderr.contains("failed to write output"),
        "expected a write-failure message: {stderr}"
    );
}

#[test]
fn output_file_pointing_at_a_linted_input_is_rejected() {
    // Guard against data loss: writing the report to a file that is also being linted
    // would truncate the source. Must be refused before any lint/fix runs.
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());
    let original = fs::read_to_string(&file).unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("-o")
        .arg(&file)
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(
        code, 2,
        "output file colliding with an input is a usage error"
    );
    assert!(
        stderr.contains("is also a linted input"),
        "expected a collision message: {stderr}"
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        original,
        "the input file must be left untouched"
    );
}

#[test]
fn output_file_collision_is_reported_before_ruleless_config() {
    let dir = tempdir().unwrap();
    let file = dirty_yaml(dir.path());
    let original = fs::read_to_string(&file).unwrap();
    let (code, stdout, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .args(["check", "-d", "[lint]", "-f", "gitlab", "-o"])
        .arg(&file)
        .arg(&file));
    assert_eq!(code, 2, "{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
    assert!(stderr.contains("is also a linted input"), "{stderr}");
    assert_eq!(fs::read_to_string(file).unwrap(), original);
}

#[test]
fn empty_input_emits_an_empty_gitlab_report() {
    // A clean/empty project must still produce a valid `[]` artifact, not a missing file.
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let empty = dir.path().join("empty");
    fs::create_dir(&empty).unwrap();
    let report = dir.path().join("gl.json");

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, _stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("-o")
        .arg(&report)
        .arg("-c")
        .arg(&cfg)
        .arg(&empty));
    assert_eq!(code, 0, "an empty project lints clean");
    assert_eq!(
        fs::read_to_string(&report).unwrap().trim(),
        "[]",
        "the report file holds an empty JSON array"
    );
}

#[test]
fn gitlab_path_is_relative_to_ci_project_dir() {
    // Like ruff, location.path is relativized against CI_PROJECT_DIR when set.
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let nested = dir.path().join("pkg");
    fs::create_dir(&nested).unwrap();
    let file = nested.join("dirty.yaml");
    fs::write(&file, "key: value").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, _stderr) = run(Command::new(exe)
        .arg("check")
        .env("CI_PROJECT_DIR", dir.path())
        .arg("--format")
        .arg("gitlab")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1);
    let json: serde_json::Value =
        serde_json::from_str(&stdout).expect("gitlab output is JSON");
    assert_eq!(
        json[0]["location"]["path"], "pkg/dirty.yaml",
        "path is relative to CI_PROJECT_DIR: {stdout}"
    );
}

#[test]
fn empty_input_report_open_failure_is_usage_error() {
    // The empty-report path must still surface an unopenable --output-file as a usage error.
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let empty = dir.path().join("empty");
    fs::create_dir(&empty).unwrap();
    let report = dir.path().join("missing-dir").join("gl.json");

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("-o")
        .arg(&report)
        .arg("-c")
        .arg(&cfg)
        .arg(&empty));
    assert_eq!(
        code, 2,
        "an unopenable --output-file is a usage error even when empty"
    );
    assert!(
        stderr.contains("cannot open --output-file"),
        "expected an open-failure message: {stderr}"
    );
}

#[test]
fn ignored_stdin_emits_an_empty_gitlab_report() {
    // An ignored stdin filename is an empty input set; the report must still be a valid `[]`.
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "ignore = [\"ignored.yaml\"]\n[lint.rules]\ncolons = \"enable\"\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let mut child = Command::new(exe)
        .arg("check")
        .current_dir(dir.path())
        .arg("-")
        .arg("--stdin-filename")
        .arg(dir.path().join("ignored.yaml"))
        .arg("--format")
        .arg("gitlab")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn ryl");
    use std::io::Write as _;
    child.stdin.take().unwrap().write_all(b"key:  value\n").ok();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0), "ignored stdin lints clean");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "[]",
        "ignored stdin still emits an empty JSON array"
    );
}

#[test]
fn ignored_stdin_report_open_failure_is_usage_error() {
    // The ignored-stdin empty-report path must still surface an unopenable --output-file.
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "ignore = [\"ignored.yaml\"]\n[lint.rules]\ncolons = \"enable\"\n",
    )
    .unwrap();
    let report = dir.path().join("missing-dir").join("gl.json");

    let exe = env!("CARGO_BIN_EXE_ryl");
    let mut child = Command::new(exe)
        .arg("check")
        .current_dir(dir.path())
        .arg("-")
        .arg("--stdin-filename")
        .arg(dir.path().join("ignored.yaml"))
        .arg("--format")
        .arg("gitlab")
        .arg("-o")
        .arg(&report)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn ryl");
    use std::io::Write as _;
    child.stdin.take().unwrap().write_all(b"key:  value\n").ok();
    let out = child.wait_with_output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(2),
        "unopenable --output-file is a usage error"
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("cannot open --output-file"),
        "expected an open-failure message: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

// --- Multiple output targets: repeatable --format, each paired to an
// --output-file, so console diagnostics and report artifacts can be produced together. ---

#[test]
fn console_and_reports_emit_together() {
    // The headline of the redesign: one run produces console diagnostics *and* two report
    // files. Each `--output-file` binds to the most recent `--format` (RuboCop/Biome style).
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());
    let xml = dir.path().join("report.xml");
    let json = dir.path().join("report.json");

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("standard")
        .arg("--format")
        .arg("junit")
        .arg("-o")
        .arg(&xml)
        .arg("--format")
        .arg("gitlab")
        .arg("-o")
        .arg(&json)
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "any diagnostic keeps the error exit code");
    assert!(
        stdout.is_empty(),
        "neither report defaulted to stdout (both have files): {stdout}"
    );
    assert!(
        stderr.contains("1:11") && stderr.contains("new-line-at-end-of-file"),
        "the standard console format still goes to stderr: {stderr}"
    );
    assert!(
        fs::read_to_string(&xml).unwrap().contains("<testsuites"),
        "the junit report file is written"
    );
    let issues: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&json).unwrap())
            .expect("gitlab report file is JSON");
    assert_eq!(
        issues.as_array().unwrap().len(),
        1,
        "the gitlab report file holds the diagnostic"
    );
}

#[test]
fn console_and_report_use_distinct_default_streams() {
    // With no --output-file, a console format defaults to stderr and a report format to
    // stdout, so the two can coexist on their distinct default streams.
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("standard")
        .arg("--format")
        .arg("gitlab")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1);
    assert!(
        stderr.contains("new-line-at-end-of-file"),
        "the console format goes to stderr: {stderr}"
    );
    let issues: serde_json::Value = serde_json::from_str(&stdout)
        .expect("the report format goes to stdout as JSON");
    assert_eq!(issues.as_array().unwrap().len(), 1, "one issue on stdout");
}

#[test]
fn output_file_dash_writes_report_to_stdout() {
    // `-o -` is an explicit request for stdout (the streams convention), distinct from the
    // default stream the format would otherwise pick.
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, _stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("-o")
        .arg("-")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1);
    let issues: serde_json::Value =
        serde_json::from_str(&stdout).expect("`-o -` sends the report to stdout");
    assert_eq!(issues.as_array().unwrap().len(), 1);
}

#[test]
fn output_file_without_preceding_format_is_usage_error() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());
    let report = dir.path().join("out.txt");

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("-o")
        .arg(&report)
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 2, "an unpaired --output-file is a usage error");
    assert!(
        stderr.contains("--output-file must follow an --output-format"),
        "expected the unpaired-output message: {stderr}"
    );
}

#[test]
fn format_with_two_output_files_is_usage_error() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("-o")
        .arg(dir.path().join("a.json"))
        .arg("-o")
        .arg(dir.path().join("b.json"))
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(
        code, 2,
        "binding two files to one --format is a usage error"
    );
    assert!(
        stderr.contains("an --output-format takes at most one --output-file"),
        "expected the one-output-per-format message: {stderr}"
    );
}

#[test]
fn two_formats_to_stdout_is_usage_error() {
    // Two whole-document reports interleaved on stdout would be an unparsable artifact.
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("--format")
        .arg("junit")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 2, "two reports defaulting to stdout is a usage error");
    assert!(
        stderr.contains("at most one output may go to stdout"),
        "expected the duplicate-stdout message: {stderr}"
    );
}

#[test]
fn two_formats_to_console_is_usage_error() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("standard")
        .arg("--format")
        .arg("parsable")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 2, "two console formats on stderr is a usage error");
    assert!(
        stderr.contains("at most one output may go to the console"),
        "expected the duplicate-stderr message: {stderr}"
    );
}

#[test]
fn two_formats_to_same_file_is_usage_error() {
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());
    let same = dir.path().join("report.out");

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("-o")
        .arg(&same)
        .arg("--format")
        .arg("junit")
        .arg("-o")
        .arg(&same)
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 2, "two reports to one file is a usage error");
    assert!(
        stderr.contains("is written by more than one format"),
        "expected the colliding-output message: {stderr}"
    );
}

#[test]
fn empty_input_with_output_file_creates_file_for_streaming_format() {
    // --output-file uniformly produces the file even for an empty streaming-format run.
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let empty = dir.path().join("empty");
    fs::create_dir(&empty).unwrap();
    let report = dir.path().join("lint.txt");

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, _stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("parsable")
        .arg("-o")
        .arg(&report)
        .arg("-c")
        .arg(&cfg)
        .arg(&empty));
    assert_eq!(code, 0, "an empty project lints clean");
    assert_eq!(
        fs::read_to_string(&report).unwrap(),
        "",
        "the output file is created empty for a clean streaming run"
    );
}

#[test]
fn stdin_output_file_matching_stdin_filename_is_rejected() {
    // The stdin path must honor the same data-loss guard: `-o` equal to the
    // --stdin-filename would truncate the file that label names.
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let target = dir.path().join("config.yaml");
    fs::write(&target, "original: content\n").unwrap();
    let original = fs::read_to_string(&target).unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let mut child = Command::new(exe)
        .arg("check")
        .arg("-")
        .arg("--stdin-filename")
        .arg(&target)
        .arg("--format")
        .arg("gitlab")
        .arg("-o")
        .arg(&target)
        .arg("-c")
        .arg(&cfg)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn ryl");
    use std::io::Write as _;
    child.stdin.take().unwrap().write_all(b"key: value").ok();
    let out = child.wait_with_output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(2),
        "stdin output-file collision is a usage error"
    );
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("is also a linted input"),
        "expected a collision message: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        original,
        "the named file must be left untouched"
    );
}

#[cfg(unix)]
#[test]
fn output_file_symlinked_to_an_input_is_rejected() {
    // A symlinked --output-file resolving to a linted input must be refused (canonical-path
    // match), not just an exact lexical match, so the report cannot truncate the source.
    use std::os::unix::fs::symlink;
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let input = dir.path().join("real.yaml");
    fs::write(&input, "key: value").unwrap();
    let original = fs::read_to_string(&input).unwrap();
    let link = dir.path().join("alias.yaml");
    symlink(&input, &link).unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("-o")
        .arg(&link)
        .arg("-c")
        .arg(&cfg)
        .arg(&input));
    assert_eq!(code, 2, "a symlinked output aliasing an input is refused");
    assert!(
        stderr.contains("is also a linted input"),
        "expected a collision message: {stderr}"
    );
    assert_eq!(
        fs::read_to_string(&input).unwrap(),
        original,
        "the aliased input must be left untouched"
    );
}

#[test]
fn blank_ci_project_dir_does_not_panic() {
    // A set-but-blank CI_PROJECT_DIR is treated as unset; it must not panic lexical_abspath.
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, _stderr) = run(Command::new(exe)
        .arg("check")
        .env("CI_PROJECT_DIR", "")
        .arg("--format")
        .arg("gitlab")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(
        code, 1,
        "a blank CI_PROJECT_DIR must report diagnostics, not panic"
    );
    let json: serde_json::Value =
        serde_json::from_str(&stdout).expect("valid JSON output, not a panic");
    assert_eq!(
        json.as_array().unwrap().len(),
        1,
        "the diagnostic is still reported"
    );
}

#[cfg(unix)]
#[test]
fn output_file_hardlinked_to_an_input_is_rejected() {
    // A hard-linked --output-file shares the input's inode under a distinct path; the
    // file-identity (same-file) check must refuse it so the report cannot truncate the
    // input through the hard link.
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let input = dir.path().join("real.yaml");
    fs::write(&input, "key: value").unwrap();
    let original = fs::read_to_string(&input).unwrap();
    let hardlink = dir.path().join("hard.yaml");
    fs::hard_link(&input, &hardlink).unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("-o")
        .arg(&hardlink)
        .arg("-c")
        .arg(&cfg)
        .arg(&input));
    assert_eq!(code, 2, "a hard-linked output aliasing an input is refused");
    assert!(
        stderr.contains("is also a linted input"),
        "expected a collision message: {stderr}"
    );
    assert_eq!(
        fs::read_to_string(&input).unwrap(),
        original,
        "the hard-linked input must be left untouched"
    );
}

#[test]
fn gitlab_path_uses_dotdot_for_files_outside_the_project_root() {
    // A file above CI_PROJECT_DIR is expressed with `..` segments (ruff-style), not an
    // absolute path.
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dir.path().join("dirty.yaml");
    fs::write(&file, "key: value").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, _stderr) = run(Command::new(exe)
        .arg("check")
        // Project root is a subdirectory below the file, so the file is one level up.
        .env("CI_PROJECT_DIR", dir.path().join("sub"))
        .arg("--format")
        .arg("gitlab")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1);
    let json: serde_json::Value =
        serde_json::from_str(&stdout).expect("gitlab output is JSON");
    assert_eq!(
        json[0]["location"]["path"], "../dirty.yaml",
        "a file above the project root uses a `..` segment: {stdout}"
    );
}

// --- TOML [output] config: a project's config can define output targets;
// a CLI --format overrides them wholesale (CLI > config > default). ---

/// Write a TOML config enabling new-line-at-end-of-file (so `dirty_yaml` trips) plus the
/// given `[output]` body, and return its path.
fn output_config(dir: &std::path::Path, output_body: &str) -> std::path::PathBuf {
    let cfg = dir.join("ryl.toml");
    fs::write(
        &cfg,
        format!(
            "[lint.rules]\nnew-line-at-end-of-file = \"enable\"\ndocument-start = \"disable\"\n{output_body}"
        ),
    )
    .unwrap();
    cfg
}

#[test]
fn config_output_writes_report_to_file() {
    let dir = tempdir().unwrap();
    let cfg = output_config(dir.path(), "[output.gitlab]\npath = \"gl.json\"\n");
    let file = dirty_yaml(dir.path());
    let report = dir.path().join("gl.json");

    let exe = env!("CARGO_BIN_EXE_ryl");
    // Run from the project dir so the config's relative `path` lands beside the inputs.
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .current_dir(dir.path())
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1, "the diagnostic keeps the error exit code");
    assert!(
        stdout.is_empty() && stderr.is_empty(),
        "the report went to the file"
    );
    let issues: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&report).unwrap())
            .expect("config-driven gitlab report is JSON");
    assert_eq!(
        issues.as_array().unwrap().len(),
        1,
        "one diagnostic in the report"
    );
}

#[test]
fn config_output_console_and_report_together() {
    // `[output.auto]` (no path) keeps the console on its default stream while a second
    // entry writes a report file: the issue's simultaneous-output ask, set in config.
    let dir = tempdir().unwrap();
    let cfg = output_config(
        dir.path(),
        "[output.auto]\n\n[output.gitlab]\npath = \"gl.json\"\n",
    );
    let file = dirty_yaml(dir.path());

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .current_dir(dir.path())
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1);
    assert!(
        stderr.contains("new-line-at-end-of-file"),
        "the auto console format stays on stderr: {stderr}"
    );
    let issues: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("gl.json")).unwrap())
            .expect("the gitlab report file is JSON");
    assert_eq!(issues.as_array().unwrap().len(), 1);
}

#[test]
fn config_output_dash_path_is_stdout() {
    let dir = tempdir().unwrap();
    let cfg = output_config(dir.path(), "[output.gitlab]\npath = \"-\"\n");
    let file = dirty_yaml(dir.path());

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, _stderr) = run(Command::new(exe)
        .arg("check")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1);
    let issues: serde_json::Value = serde_json::from_str(&stdout)
        .expect("`path = \"-\"` sends the report to stdout");
    assert_eq!(issues.as_array().unwrap().len(), 1);
}

#[test]
fn cli_format_overrides_config_output() {
    // A CLI --format replaces the config's [output] wholesale; the config report is not
    // written.
    let dir = tempdir().unwrap();
    let cfg = output_config(dir.path(), "[output.gitlab]\npath = \"gl.json\"\n");
    let file = dirty_yaml(dir.path());

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("parsable")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 1);
    assert!(
        stderr.contains("new-line-at-end-of-file"),
        "the CLI format went to stderr: {stderr}"
    );
    assert!(
        !dir.path().join("gl.json").exists(),
        "the config's gitlab report must not be written when --format overrides it"
    );
}

#[test]
fn config_output_is_auto_discovered_from_project_config() {
    // Without -c, the run reads [output] from the project config governing the inputs, so
    // `ryl .` honors a project's `.ryl.toml [output]` (the run_output_config None branch).
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\nnew-line-at-end-of-file = \"enable\"\ndocument-start = \"disable\"\n\n[output.gitlab]\npath = \"gl.json\"\n",
    )
    .unwrap();
    fs::write(dir.path().join("dirty.yaml"), "key: value").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, _stderr) = run(Command::new(exe)
        .arg("check")
        .current_dir(dir.path())
        .arg("."));
    assert_eq!(code, 1, "the project config's rule still fires");
    let issues: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("gl.json")).unwrap())
            .expect("auto-discovered gitlab report is JSON");
    assert_eq!(issues.as_array().unwrap().len(), 1);
}

#[test]
fn yaml_config_rejects_output_table() {
    let dir = tempdir().unwrap();
    let cfg = dir.path().join("config.yaml");
    fs::write(
        &cfg,
        "rules:\n  new-line-at-end-of-file: enable\noutput:\n  gitlab:\n    path: gl.json\n",
    )
    .unwrap();
    let file = dirty_yaml(dir.path());

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 2, "`output` in YAML config is a usage error");
    assert!(
        stderr.contains("output is only supported in TOML configuration"),
        "expected the TOML-only message: {stderr}"
    );
}

#[test]
fn config_output_empty_path_is_error() {
    let dir = tempdir().unwrap();
    let cfg = output_config(dir.path(), "[output.gitlab]\npath = \"\"\n");
    let file = dirty_yaml(dir.path());

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 2, "an empty output path is a config error");
    assert!(
        stderr.contains("output.gitlab.path must not be empty"),
        "expected the empty-path message: {stderr}"
    );
}

#[test]
fn diff_ignores_config_output_report_format() {
    // A project `[output.gitlab]` must not turn `--diff` into a usage error.
    // `--diff` previews fixes with its own output and ignores output formatting, so a
    // config-declared report target is irrelevant to it (only an explicit CLI
    // `--format junit|gitlab` conflicts with `--diff`).
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ntrailing-spaces = \"enable\"\n\n[output.gitlab]\npath = \"gl.json\"\n",
    )
    .unwrap();
    fs::write(dir.path().join("dirty.yaml"), "key: value  \n").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .current_dir(dir.path())
        .arg("--diff")
        .arg("."));
    assert_eq!(
        code, 1,
        "the trailing-spaces fix would change a file: {stderr}"
    );
    assert!(
        !stderr.contains("cannot be combined with"),
        "a config report format must not block --diff: {stderr}"
    );
    assert!(
        stdout.contains("@@"),
        "the unified diff preview is printed to stdout: {stdout}"
    );
    assert!(
        !dir.path().join("gl.json").exists(),
        "--diff writes no report file"
    );
}

#[test]
fn diff_with_multiple_streaming_formats_is_allowed() {
    // --diff emits only its own unified diff and ignores --format, so multiple streaming
    // formats (which would otherwise both default to stderr) must not be a usage error.
    let dir = tempdir().unwrap();
    let cfg = dir.path().join("c.toml");
    fs::write(&cfg, "[lint.rules]\ntrailing-spaces = \"enable\"\n").unwrap();
    let file = dir.path().join("dirty.yaml");
    fs::write(&file, "key: value  \n").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--diff")
        .arg("--format")
        .arg("standard")
        .arg("--format")
        .arg("parsable")
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(
        code, 1,
        "the trailing-spaces fix would change the file: {stderr}"
    );
    assert!(
        !stderr.contains("at most one output"),
        "no duplicate-stream error on the --diff path: {stderr}"
    );
    assert!(
        stdout.contains("@@"),
        "the unified diff is printed: {stdout}"
    );
}

#[cfg(unix)]
#[test]
fn two_output_files_aliasing_the_same_file_are_rejected() {
    // Two `--output-file` paths that resolve (via symlink) to one existing file must be
    // rejected by file identity, not just lexical comparison, or the second report would
    // clobber the first.
    use std::os::unix::fs::symlink;
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());
    let real = dir.path().join("real.json");
    fs::write(&real, "stale").unwrap();
    let link = dir.path().join("link.json");
    symlink(&real, &link).unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("-o")
        .arg(&real)
        .arg("--format")
        .arg("junit")
        .arg("-o")
        .arg(&link)
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(code, 2, "two outputs aliasing one file is a usage error");
    assert!(
        stderr.contains("is written by more than one format"),
        "expected the colliding-output message: {stderr}"
    );
}

#[test]
fn earlier_output_artifact_survives_a_later_unopenable_target() {
    // Opening targets must not truncate an existing artifact before a later target fails to
    // open: the earlier file's contents must be intact after the run errors.
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());
    let keep = dir.path().join("keep.json");
    fs::write(&keep, "STALE").unwrap();
    let unopenable = dir.path().join("missing-dir").join("r.xml");

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("-o")
        .arg(&keep)
        .arg("--format")
        .arg("junit")
        .arg("-o")
        .arg(&unopenable)
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(
        code, 2,
        "an unopenable later target is a usage error: {stderr}"
    );
    assert!(
        stderr.contains("cannot open --output-file"),
        "expected the open-failure message: {stderr}"
    );
    assert_eq!(
        fs::read_to_string(&keep).unwrap(),
        "STALE",
        "the earlier artifact must not be truncated when a later target fails to open"
    );
}

#[cfg(unix)]
#[test]
fn two_outputs_under_aliased_parent_dirs_are_rejected() {
    // Two not-yet-created `--output-file` leaves under symlink-aliased parent directories
    // resolve to the same file once opened. Their lexical paths differ and neither leaf
    // exists beforehand, so only the post-open file-identity check catches the collision
    // (before either report is written).
    use std::os::unix::fs::symlink;
    let dir = tempdir().unwrap();
    let cfg = disable_doc_start_config(dir.path());
    let file = dirty_yaml(dir.path());
    let real = dir.path().join("real");
    fs::create_dir(&real).unwrap();
    let link = dir.path().join("link");
    symlink(&real, &link).unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, _stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("--format")
        .arg("gitlab")
        .arg("-o")
        .arg(real.join("r.json"))
        .arg("--format")
        .arg("junit")
        .arg("-o")
        .arg(link.join("r.json"))
        .arg("-c")
        .arg(&cfg)
        .arg(&file));
    assert_eq!(
        code, 2,
        "outputs aliasing one file via a parent symlink is a usage error: {stderr}"
    );
    assert!(
        stderr.contains("is written by more than one format"),
        "expected the colliding-output message: {stderr}"
    );
}

#[test]
fn github_escaping_neutralizes_bidi_controls_in_data_and_properties() {
    for property in [false, true] {
        assert_eq!(
            ryl::cli_support::github_escape(
                "a\u{061c}\u{202e}\u{200f}\u{2069}b",
                property
            ),
            "a\\u{61c}\\u{202e}\\u{200f}\\u{2069}b"
        );
    }
}
