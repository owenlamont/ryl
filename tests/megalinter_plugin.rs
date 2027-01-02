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
        .split_once(&format!("    {key}:"))
        .expect("argument list");
    list.lines()
        .skip(1)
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
fn plugin_regex_reads_every_field_of_a_finding() {
    let Some(descriptor) = descriptor() else {
        return;
    };
    let (_, line) = descriptor
        .split_once("sarif_text_regex: &finding '")
        .expect("finding regex");
    let pattern = line.lines().next().unwrap().strip_suffix('\'').unwrap();
    let finding = Regex::new(pattern).unwrap();
    let assert_fields = |text: &str, expected: [&str; 6]| {
        let found = finding.captures(text).expect(text);
        let fields = ["path", "line", "column", "severity", "message", "rule"]
            .map(|name| found.name(name).map_or("", |field| field.as_str()));
        assert_eq!(fields, expected, "{text}");
    };

    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join(".ryl.toml"),
        "[lint.rules.comments]\nlevel = \"warning\"\n",
    )
    .unwrap();
    fs::create_dir(dir.path().join("my dir")).unwrap();
    let file = Path::new("my dir").join("a.yaml");
    let path = file.to_str().unwrap();
    for (input, ending, [line, column, severity, message, rule]) in [
        (
            "a: 1  #x\n",
            " (comments)",
            [
                "1",
                "8",
                "warning",
                "missing starting space in comment",
                "comments",
            ],
        ),
        (
            "%YAML 1.3\n---\na: 1\n",
            "processing as YAML 1.2",
            [
                "1",
                "1",
                "warning",
                "YAML version 1.3 is newer than 1.2; processing as YAML 1.2",
                "",
            ],
        ),
        (
            "a: [1,\n2]\n",
            " can repair it",
            [
                "2",
                "1",
                "error",
                "syntax error: invalid indentation",
                "syntax",
            ],
        ),
    ] {
        fs::write(dir.path().join(&file), input).unwrap();
        let (_, _, output) = run(ryl(dir.path())
            .current_dir(dir.path())
            .args(["check", "--output-format", "parsable"])
            .arg(&file));
        let output = output.trim_end();
        assert!(output.ends_with(ending), "{output}");
        assert_fields(output, [path, line, column, severity, message, rule]);
    }
    assert_fields(
        r"C:\my dir\a.yaml:2:3: [error] key (b) repeated (key-duplicates)",
        [
            r"C:\my dir\a.yaml",
            "2",
            "3",
            "error",
            "key (b) repeated",
            "key-duplicates",
        ],
    );
}
