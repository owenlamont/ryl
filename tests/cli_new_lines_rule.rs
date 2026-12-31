use std::fs;
use std::process::Command;

use tempfile::tempdir;

use crate::common;
use common::cli::{command_output, run, ryl_on};

#[test]
fn unix_type_reports_crlf() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("crlf.yaml");
    fs::write(&file, "key: value\r\n").unwrap();
    let config = dir.path().join("config.yml");
    fs::write(
        &config,
        "rules:\n  document-start: disable\n  new-lines:\n    type: unix\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) =
        run(Command::new(exe).arg("-c").arg(&config).arg(&file));
    assert_eq!(code, 1, "expected failure: stdout={stdout} stderr={stderr}");
    let output = command_output(&stdout, &stderr);
    assert!(
        output.contains("wrong new line character: expected \\n"),
        "missing expected message: {output}"
    );
    assert!(output.contains("new-lines"), "rule id missing: {output}");
    assert!(output.contains("1:11"), "incorrect column: {output}");
}

#[test]
fn dos_type_reports_lf() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("lf.yaml");
    fs::write(&file, "key: value\n").unwrap();
    let config = dir.path().join("config.yml");
    fs::write(
        &config,
        "rules:\n  document-start: disable\n  new-lines:\n    type: dos\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) =
        run(Command::new(exe).arg("-c").arg(&config).arg(&file));
    assert_eq!(code, 1, "expected failure: stdout={stdout} stderr={stderr}");
    let output = command_output(&stdout, &stderr);
    assert!(
        output.contains("wrong new line character: expected \\r\\n"),
        "missing expected message: {output}"
    );
    assert!(output.contains("new-lines"), "rule id missing: {output}");
}

#[test]
fn dos_type_accepts_crlf() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("ok.yaml");
    fs::write(&file, "key: value\r\n").unwrap();
    let config = dir.path().join("config.yml");
    fs::write(
        &config,
        "rules:\n  document-start: disable\n  new-lines:\n    type: dos\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) =
        run(Command::new(exe).arg("-c").arg(&config).arg(&file));
    assert_eq!(code, 0, "expected success: stdout={stdout} stderr={stderr}");
}

#[test]
fn platform_type_uses_detected_newline() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("platform.yaml");
    let mismatch = if cfg!(windows) {
        "key: value\n"
    } else {
        "key: value\r\n"
    };
    fs::write(&file, mismatch).unwrap();
    let config = dir.path().join("config.yml");
    fs::write(
        &config,
        "rules:\n  document-start: disable\n  new-lines:\n    type: platform\n",
    )
    .unwrap();

    let exe = env!("CARGO_BIN_EXE_ryl");
    let (code, stdout, stderr) =
        run(Command::new(exe).arg("-c").arg(&config).arg(&file));
    assert_eq!(code, 1, "expected failure: stdout={stdout} stderr={stderr}");
    let output = command_output(&stdout, &stderr);
    if cfg!(windows) {
        assert!(
            output.contains("wrong new line character: expected \\r\\n"),
            "windows platform expectation mismatch: {output}"
        );
    } else {
        assert!(
            output.contains("wrong new line character: expected \\n"),
            "unix platform expectation mismatch: {output}"
        );
    }
    assert!(output.contains("new-lines"), "rule id missing: {output}");
}

#[test]
fn check_and_fix_treat_a_directive_as_covering_the_whole_file() {
    let config = "[lint]\nfixable = ['ALL']\n[lint.rules]\nnew-lines = 'enable'\n";
    let kept = "# ryl disable-line rule:new-lines\r\na: 1\r\nb: 2\r\n";
    let marker = "---  # ryl disable-line rule:new-lines\r\n# header\r\na: 1\r\n";
    let below = "a: 1\r\nb: 2  # ryl disable-line rule:new-lines\r\n";
    for (input, reported, fixed) in [
        (kept, 0, kept),
        (marker, 0, marker),
        (below, 1, &below.replace("\r\n", "\n")),
    ] {
        let (code, _, stderr, _) = ryl_on(Some(config), input, &["check"]);
        assert_eq!(code, reported, "{input:?}: {stderr}");
        let (code, _, stderr, after) = ryl_on(Some(config), input, &["check", "--fix"]);
        assert_eq!((code, after.as_str()), (0, fixed), "{input:?}: {stderr}");
    }
}

#[test]
fn fix_rewrites_a_later_break_that_check_does_not_report() {
    let unix = "a: 1\nb: 2\n";
    let dos = "a: 1\r\nb: 2\r\n";
    let late_dos = "a: 1\nb: 2\r\n";
    let late_unix = "a: 1\r\nb: 2\n";
    let rule = "[lint.rules]\nnew-lines = 'enable'\n";
    let dos_type = "[lint.rules.new-lines]\ntype = 'dos'\n";
    let platform = "[lint.rules.new-lines]\ntype = 'platform'\n";
    let native = if cfg!(windows) { dos } else { unix };
    let ignored = "[lint.rules.new-lines]\nignore = ['*.yaml']\n";
    let unfixable = &format!("[lint]\nunfixable = ['new-lines']\n{rule}");
    let disabled = &format!("# ryl disable rule:new-lines\n{late_dos}");
    for (config, input, fixed) in [
        (rule, late_dos, unix),
        (dos_type, late_unix, dos),
        (platform, late_dos, native),
        (rule, unix, unix),
        (dos_type, dos, dos),
        (ignored, late_dos, late_dos),
        (unfixable, late_dos, late_dos),
        (rule, disabled, disabled),
    ] {
        let (code, _, stderr, after) = ryl_on(Some(config), input, &["check", "--fix"]);
        assert_eq!((code, after.as_str()), (0, fixed), "{config}: {stderr}");
        let (code, diff, stderr, _) = ryl_on(Some(config), input, &["check", "--diff"]);
        assert_eq!(code, i32::from(input != fixed), "{config}: {stderr}");
        assert_eq!(diff.is_empty(), input == fixed, "{config}: {diff}");
    }
}
