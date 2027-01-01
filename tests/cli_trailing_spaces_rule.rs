use std::fs;
use std::process::Command;

use tempfile::tempdir;

use crate::common;
use common::cli::{run, ryl_on};

#[test]
fn trailing_spaces_reports_error() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("bad.yaml");
    fs::write(&file, "key: value \n").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("-d")
        .arg("rules:\n  trailing-spaces: enable\n")
        .arg(&file));
    assert_eq!(code, 1, "expected failure: stdout={stdout} stderr={stderr}");
    let output = if stderr.is_empty() { &stdout } else { &stderr };
    assert!(
        output.contains("trailing spaces"),
        "missing message: {output}"
    );
    assert!(
        output.contains("trailing-spaces"),
        "rule id missing from output: {output}"
    );
}

#[test]
fn warning_level_does_not_fail() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("warn.yaml");
    fs::write(&file, "key: value \n").unwrap();
    let config = dir.path().join("config.yml");
    fs::write(&config, "rules:\n  trailing-spaces:\n    level: warning\n").unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) = run(Command::new(exe)
        .arg("check")
        .arg("-c")
        .arg(&config)
        .arg(&file));
    assert_eq!(
        code, 0,
        "warnings should not fail: stdout={stdout} stderr={stderr}"
    );
    let output = if stderr.is_empty() { &stdout } else { &stderr };
    assert!(
        output.contains("warning"),
        "expected warning output: {output}"
    );
}

#[test]
fn rule_ignore_skips_file() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("ignored.yaml");
    fs::write(&file, "key: value \n").unwrap();
    let config = dir.path().join("config.toml");
    fs::write(
        &config,
        "[lint.rules]\ntrailing-spaces = { ignore = [\"ignored.yaml\"] }\n",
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
        "ignored file should pass: stdout={stdout} stderr={stderr}"
    );
    assert!(stdout.trim().is_empty(), "expected no stdout: {stdout}");
    assert!(stderr.trim().is_empty(), "expected no stderr: {stderr}");
}

#[test]
fn fix_keeps_block_scalar_spaces_after_an_anchor_or_tag_holding_a_colon() {
    for input in [
        "g:\n  - &a: |+\n     \n  - x\n",
        "g:\n  - &a:\t|+\n     \n  - x\n",
        "g:\n  - !t:x |+\n     \n  - x\n",
    ] {
        let (code, stdout, stderr, fixed) = ryl_on(
            None,
            input,
            &["check", "--fix", "--enable", "trailing-spaces"],
        );
        assert_eq!(code, 1, "{input:?}: {stdout}{stderr}");
        assert_eq!(fixed, input, "the spaces belong to the `|+` scalar");
    }
}
