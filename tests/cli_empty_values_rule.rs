use std::fs;
use std::process::Command;

use tempfile::tempdir;

use crate::common;
use common::cli::{command_output, run, ryl_on};

#[test]
fn empty_values_reports_all_diagnostics() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("invalid.yaml");
    fs::write(&file, "block:\n  missing:\nflow: { missing: }\nseq:\n  -\n").unwrap();

    let config = dir.path().join("config.yml");
    fs::write(
        &config,
        "rules:\n  document-start: disable\n  empty-values: enable\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("-c")
        .arg(&config)
        .arg(&file));
    assert_eq!(code, 1, "expected failure: stdout={stdout} stderr={stderr}");
    let output = if stderr.is_empty() { &stdout } else { &stderr };
    assert!(
        output.contains("empty value in block mapping"),
        "missing block mapping message: {output}"
    );
    assert!(
        output.contains("empty value in flow mapping"),
        "missing flow mapping message: {output}"
    );
    assert!(
        output.contains("empty value in block sequence"),
        "missing block sequence message: {output}"
    );
}

#[test]
fn empty_values_honors_flags() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("ok.yaml");
    fs::write(&file, "block:\n  missing:\nflow: { missing: }\nseq:\n  -\n").unwrap();

    let config = dir.path().join("config.toml");
    fs::write(
        &config,
        "[lint.rules]\ndocument-start = \"disable\"\nempty-values = { forbid-in-block-mappings = false, forbid-in-flow-mappings = false, forbid-in-block-sequences = false }\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("-c")
        .arg(&config)
        .arg(&file));
    assert_eq!(
        code, 0,
        "expected success when all checks disabled: stdout={stdout} stderr={stderr}"
    );
    assert!(stdout.trim().is_empty(), "expected no stdout: {stdout}");
    assert!(stderr.trim().is_empty(), "expected no stderr: {stderr}");
}

#[test]
fn empty_key_suppressions_apply_on_the_line_of_the_key() {
    let config = "[lint.rules.empty-values]
forbid-empty-keys = true
forbid-in-block-mappings = false
[[lint.per-line-ignores]]
regex = '^\\?'
rules = ['empty-values']
";
    let input = "a: 1\n?\n---\n: v\n---\n: w  # ryl disable-line rule:empty-values\n";
    let (code, stdout, stderr, _) = ryl_on(Some(config), input, &["check"]);
    let output = command_output(&stdout, &stderr);
    assert_eq!(code, 1, "{output}");
    assert!(output.contains("4:1"), "{output}");
    assert_eq!(
        output.matches("empty key in mapping").count(),
        1,
        "{output}"
    );
}
