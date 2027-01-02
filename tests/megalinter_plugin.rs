//! The `MegaLinter` plugin descriptor stays in step with ryl's releases and output.

use std::fs;
use std::path::Path;

use regex::Regex;
use tempfile::tempdir;

use crate::common::cli::{run, ryl};

/// `None` in the published crate, which does not package the plugin.
fn descriptor() -> Option<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    fs::read_to_string(
        root.join("mega-linter-plugin-ryl/ryl.megalinter-descriptor.yml"),
    )
    .ok()
}

#[test]
fn plugin_installs_one_of_the_two_newest_releases() {
    let Some(descriptor) = descriptor() else {
        return;
    };
    let changelog =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("CHANGELOG.md"))
            .unwrap();
    let releases: Vec<_> = changelog
        .lines()
        .filter_map(|line| line.strip_prefix("## v")?.split_whitespace().next())
        .take(2)
        .collect();
    let pins: Vec<_> = Regex::new(r"ryl==([\d.]+)")
        .unwrap()
        .captures_iter(&descriptor)
        .map(|pin| pin.extract::<1>().1[0])
        .collect();
    assert_eq!(pins.len(), 2, "expected a Docker and a native pin");
    assert_eq!(pins[0], pins[1], "the Docker and native pins differ");
    assert!(
        releases.contains(&pins[0]),
        "the plugin installs ryl {}; move it to the newest published release of {releases:?}",
        pins[0]
    );
}

/// The arguments listed under `key` the first time it appears.
fn arguments(descriptor: &str, key: &str) -> Vec<String> {
    let (_, list) = descriptor
        .split_once(&format!("    {key}:\n"))
        .expect("argument list");
    list.lines()
        .map_while(|line| line.strip_prefix("      - "))
        .map(|argument| argument.trim_matches(['"', '\'']).to_string())
        .collect()
}

#[test]
fn plugin_writes_sarif_beside_the_text_megalinter_counts() {
    let Some(descriptor) = descriptor() else {
        return;
    };
    let errors = Regex::new(r"cli_lint_errors_regex: &errors '(.+)'")
        .unwrap()
        .captures(&descriptor)
        .map(|found| Regex::new(&found[1]).unwrap())
        .expect("errors regex");
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules]\ncolons = \"enable\"\n",
    )
    .unwrap();
    fs::write(dir.path().join("a.yaml"), "a:  1\n").unwrap();
    let report = dir.path().join("ryl.sarif");
    let sarif_args =
        arguments(&descriptor, "cli_sarif_args")
            .into_iter()
            .map(|argument| {
                argument.replace("{{SARIF_OUTPUT_FILE}}", report.to_str().unwrap())
            });

    let (code, _, output) = run(ryl(dir.path())
        .current_dir(dir.path())
        .args(arguments(&descriptor, "cli_lint_extra_args"))
        .args(sarif_args)
        .arg("a.yaml"));

    assert_eq!(code, 1, "{output}");
    assert_eq!(errors.find_iter(&output).count(), 1, "{output}");
    let sarif: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(report).unwrap()).unwrap();
    assert_eq!(sarif["runs"][0]["results"][0]["ruleId"], "colons");
}

#[test]
fn plugin_regex_reads_formatter_findings_with_and_without_a_rule() {
    let Some(descriptor) = descriptor() else {
        return;
    };
    let pattern = Regex::new(r"sarif_text_regex: '(.+)'")
        .unwrap()
        .captures(&descriptor)
        .map(|found| Regex::new(&found[1]).unwrap())
        .expect("finding regex");
    let dir = tempdir().unwrap();
    fs::write(dir.path().join(".ryl.toml"), "[format]\n").unwrap();
    fs::create_dir(dir.path().join("my dir")).unwrap();
    let unformatted = Path::new("my dir").join("a.yaml");
    fs::write(dir.path().join(&unformatted), "a:  1\n").unwrap();
    fs::write(
        dir.path().join("mixed.md"),
        "```yaml\r\na:  1\nb: 2\r\n```\r\n",
    )
    .unwrap();

    let (_, _, output) = run(ryl(dir.path())
        .current_dir(dir.path())
        .args([
            "format",
            "--check",
            "--output-format",
            "parsable",
            "--markdown",
        ])
        .arg(&unformatted)
        .arg("mixed.md"));

    let findings: Vec<_> = output
        .lines()
        .filter_map(|line| pattern.captures(line))
        .map(|found| {
            ["path", "line", "column", "message", "rule"].map(|name| {
                found
                    .name(name)
                    .map_or("", |field| field.as_str())
                    .to_string()
            })
        })
        .collect();
    assert_eq!(
        findings,
        [
            [
                unformatted.to_str().unwrap(),
                "1",
                "4",
                "File would be reformatted",
                "unformatted"
            ],
            [
                "mixed.md",
                "2",
                "1",
                "fenced YAML block mixes CRLF and LF line endings; cannot write it back safely",
                ""
            ],
        ],
        "{output}"
    );
}
