//! Report contracts checked through the emitters and their CLI entry points.

use std::collections::HashMap;
use std::fs;
use std::sync::LazyLock;

use jsonschema::{Validator, validator_for};
use quick_xml::Reader;
use quick_xml::escape::unescape;
use quick_xml::events::Event;
use ryl::report::{ReportEntry, render_gitlab, render_junit, render_sarif};
use ryl::rules::ALL_RULE_IDS;
use ryl::{LintProblem, Severity};
use serde_json::{Value, json};

use crate::common::cli::{run, ryl};

pub(crate) static SARIF_SCHEMA: LazyLock<Validator> = LazyLock::new(|| {
    let schema: Value =
        serde_json::from_str(include_str!("fixtures/sarif-2.1.0.schema.json"))
            .expect("vendored SARIF schema is valid JSON");
    jsonschema::options()
        .should_validate_formats(true)
        .build(&schema)
        .expect("vendored SARIF schema compiles offline")
});

fn sarif_run(bytes: &[u8]) -> Value {
    let mut report: Value =
        serde_json::from_slice(bytes).expect("SARIF output is valid JSON");
    SARIF_SCHEMA
        .validate(&report)
        .expect("SARIF output satisfies the official schema");
    assert_eq!(report["version"], "2.1.0");
    let runs = report["runs"].as_array_mut().unwrap();
    assert_eq!(runs.len(), 1);
    runs.pop().unwrap()
}

#[test]
fn sarif_catalog_and_findings_match_the_schema() {
    let raw = "bad \"}],{\"ruleId\":\"injected\"\n\u{202e}";
    let report = sarif_run(&render_sarif(&[
        ReportEntry {
            path: "../sub/café #100%?:.yaml".to_owned(),
            problems: &[
                problem(3, 5, Severity::Error, Some("commas"), raw),
                problem(4, 2, Severity::Warning, Some("truthy"), "truthy value"),
                problem(5, 7, Severity::Error, None, "unexpected token"),
            ],
            error: None,
        },
        ReportEntry {
            path: "unreadable.yaml".to_owned(),
            problems: &[],
            error: Some("failed to read unreadable.yaml"),
        },
    ]));
    assert_eq!(report["columnKind"], "unicodeCodePoints");
    let driver = &report["tool"]["driver"];
    assert_eq!(driver["name"], "ryl");
    assert_eq!(driver["version"], env!("CARGO_PKG_VERSION"));
    let rules = driver["rules"].as_array().unwrap();
    assert!(rules.iter().all(|rule| {
        ["shortDescription", "fullDescription", "help"]
            .iter()
            .all(|key| {
                rule[key]["text"]
                    .as_str()
                    .is_some_and(|text| !text.is_empty())
            })
            && rule["helpUri"].is_string()
    }));
    assert_eq!(
        rules
            .iter()
            .map(|rule| rule["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ALL_RULE_IDS
            .into_iter()
            .chain(["syntax", "error", "unformatted"])
            .collect::<Vec<_>>(),
    );
    let results = report["results"].as_array().unwrap();
    assert_eq!(
        results
            .iter()
            .map(|result| (
                result["ruleId"].as_str().unwrap(),
                result["level"].as_str().unwrap()
            ))
            .collect::<Vec<_>>(),
        [
            ("commas", "error"),
            ("truthy", "warning"),
            ("syntax", "error"),
            ("error", "error")
        ],
    );
    assert_eq!(
        results[0]["message"]["text"],
        raw.replace('\n', "\\u{a}").replace('\u{202e}', "\\u{202e}")
    );
    let location = |index: usize| &results[index]["locations"][0]["physicalLocation"];
    assert_eq!(
        location(0)["artifactLocation"]["uri"],
        "../sub/caf%C3%A9%20%23100%25%3F%3A.yaml"
    );
    assert_eq!(
        location(0)["region"],
        json!({"startLine": 3, "startColumn": 5})
    );
    assert_eq!(
        location(3)["region"],
        json!({"startLine": 1, "startColumn": 1})
    );
}

#[test]
fn sarif_check_uses_config_and_streams_alongside_gitlab() {
    let dir = tempfile::tempdir().unwrap();
    let gitlab = dir.path().join("gl.json");
    let config = dir.path().join(".ryl.toml");
    let dirty = dir.path().join("sub").join("dirty #%.yaml");
    fs::create_dir(dirty.parent().unwrap()).unwrap();
    fs::write(&dirty, "café: [1,  2]\n").unwrap();
    let ryl = || {
        let mut cmd = ryl(dir.path());
        cmd.env("CI_PROJECT_DIR", dir.path());
        cmd
    };
    fs::write(&config, "[lint.rules]\ncommas = 'enable'\n[output.sarif]\n").unwrap();
    let (code, stdout, stderr) =
        run(ryl().args(["check", "-c"]).arg(&config).arg(&dirty));
    assert_eq!(code, 1, "{stderr}");
    let report = sarif_run(stdout.as_bytes());
    let result = &report["results"][0];
    assert_eq!(result["ruleId"], "commas");
    assert_eq!(
        result["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "sub/dirty%20%23%25.yaml"
    );
    assert_eq!(
        result["locations"][0]["physicalLocation"]["region"]["startColumn"],
        11
    );

    let sarif = dir.path().join("out.sarif");
    let (code, stdout, stderr) = run(ryl()
        .args(["check", "-c"])
        .arg(&config)
        .args(["-f", "gitlab", "-o"])
        .arg(&gitlab)
        .args(["-f", "sarif", "-o"])
        .arg(&sarif)
        .arg(&dirty));
    assert_eq!(code, 1, "{stderr}");
    assert!(stdout.is_empty());
    assert_eq!(sarif_run(&fs::read(sarif).unwrap()), report);
    let gitlab: Value = serde_json::from_slice(&fs::read(gitlab).unwrap()).unwrap();
    assert_eq!(gitlab[0]["check_name"], "commas");
}

#[test]
fn sarif_empty_check_and_diff_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("clean.yaml");
    fs::write(&file, "a: b\n").unwrap();
    let (code, stdout, stderr) = run(ryl(dir.path())
        .args(["check", "--enable", "commas", "--output-format", "sarif"])
        .arg(&file));
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(sarif_run(stdout.as_bytes())["results"], json!([]));

    let (code, stdout, stderr) = run(ryl(dir.path())
        .args([
            "check",
            "--enable",
            "commas",
            "--output-format",
            "sarif",
            "--diff",
        ])
        .arg(&file));
    assert_eq!(code, 2, "{stderr}");
    assert!(stdout.is_empty());
    assert!(stderr.contains("`--output-format sarif`"), "{stderr}");
}

#[test]
fn sarif_check_keeps_a_complete_report_after_a_failed_read() {
    let dir = tempfile::tempdir().unwrap();
    let (code, stdout, stderr) = run(ryl(dir.path())
        .env("CI_PROJECT_DIR", dir.path())
        .args(["check", "--fix", "--enable", "commas", "-f", "sarif"])
        .arg(dir.path().join("missing.yaml")));
    assert_eq!(code, 2, "{stderr}");
    let report = sarif_run(stdout.as_bytes());
    let results = report["results"].as_array().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["ruleId"], "error");
    assert_eq!(
        results[0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "missing.yaml"
    );
}

#[test]
fn sarif_format_check_declares_the_unformatted_rule() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("dirty.yaml");
    fs::write(&file, "a:    b\n").unwrap();
    let (code, stdout, stderr) = run(ryl(dir.path())
        .args(["format", "--check", "--output-format", "sarif"])
        .arg(&file));
    assert_eq!(code, 1, "{stderr}");
    let report = sarif_run(stdout.as_bytes());
    assert_eq!(report["results"][0]["ruleId"], "unformatted");
}

#[cfg(unix)]
#[test]
fn reports_preserve_literal_backslashes_in_unix_filenames() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a\\b\u{202e}.yaml");
    fs::write(&file, "a: [1,  2]\n").unwrap();
    let gitlab = dir.path().join("gl.json");
    let (code, stdout, stderr) = run(ryl(dir.path())
        .env("CI_PROJECT_DIR", dir.path())
        .args(["check", "--enable", "commas", "-f", "gitlab", "-o"])
        .arg(&gitlab)
        .args(["-f", "sarif"])
        .arg(&file));
    assert_eq!(code, 1, "{stderr}");
    let report = sarif_run(stdout.as_bytes());
    assert_eq!(
        report["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "a%5Cb%E2%80%AE.yaml"
    );
    let gitlab: Value = serde_json::from_slice(&fs::read(gitlab).unwrap()).unwrap();
    assert_eq!(gitlab[0]["location"]["path"], "a\\b\\u{202e}.yaml");
}

fn problem(
    line: usize,
    column: usize,
    level: Severity,
    rule: Option<&'static str>,
    message: &str,
) -> LintProblem {
    LintProblem {
        line,
        column,
        level,
        message: message.to_string(),
        rule,
        hidden_unsafe_fix: false,
    }
}

fn gitlab_json(entries: &[ReportEntry]) -> Value {
    serde_json::from_slice(&render_gitlab(entries))
        .expect("gitlab output is valid JSON")
}

fn junit_xml(entries: &[ReportEntry]) -> String {
    String::from_utf8(render_junit(entries)).expect("junit output is UTF-8")
}

/// Element-name -> occurrence count over an XML document; panics on malformed XML, so a
/// successful parse is itself the well-formedness (and escaping) assertion.
fn element_counts(xml: &str) -> HashMap<String, usize> {
    let mut reader = Reader::from_str(xml);
    let mut counts = HashMap::new();
    loop {
        match reader
            .read_event()
            .expect("junit output is well-formed XML")
        {
            Event::Start(element) | Event::Empty(element) => {
                *counts
                    .entry(element.name().as_ref().to_owned())
                    .or_insert(0) += 1;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    counts
}

#[test]
fn gitlab_output_matches_vendored_schema_and_maps_severity() {
    let schema: Value =
        serde_json::from_str(include_str!("fixtures/gitlab-code-quality.schema.json"))
            .expect("vendored schema is valid JSON");
    let validator = validator_for(&schema).expect("vendored schema compiles");

    let entries = [
        ReportEntry {
            path: "sub/dirty.yaml".to_string(),
            problems: &[
                problem(3, 5, Severity::Error, Some("commas"), "too many spaces"),
                problem(4, 1, Severity::Warning, Some("truthy"), "truthy value"),
                problem(5, 2, Severity::Error, None, "syntax error: boom"),
            ],
            error: None,
        },
        ReportEntry {
            path: "broken.yaml".to_string(),
            problems: &[],
            error: Some("failed to read broken.yaml"),
        },
    ];

    let json = gitlab_json(&entries);
    assert!(
        validator.is_valid(&json),
        "gitlab output must satisfy the published schema: {json}"
    );

    let issues = json.as_array().expect("top level is an array");
    assert_eq!(
        issues.len(),
        4,
        "three diagnostics plus one processing error"
    );

    let severities: Vec<&str> = issues
        .iter()
        .map(|issue| issue["severity"].as_str().unwrap())
        .collect();
    assert_eq!(
        severities,
        ["major", "minor", "major", "blocker"],
        "error->major, warning->minor, processing error->blocker"
    );

    let syntax_issue = &issues[2];
    assert_eq!(
        syntax_issue["check_name"], "syntax",
        "a diagnostic without a rule id reports check_name `syntax`"
    );

    // GitLab requires relative paths without a `./` prefix.
    for issue in issues {
        let path = issue["location"]["path"].as_str().unwrap();
        assert!(
            !path.starts_with("./") && !path.starts_with('/'),
            "location.path must be relative: {path}"
        );
    }
}

#[test]
fn gitlab_skips_clean_files() {
    let entries = [ReportEntry {
        path: "clean.yaml".to_string(),
        problems: &[],
        error: None,
    }];
    let json = gitlab_json(&entries);
    assert_eq!(
        json.as_array().expect("array").len(),
        0,
        "a clean file contributes no GitLab issues"
    );
}

#[test]
fn gitlab_duplicate_diagnostics_get_distinct_fingerprints() {
    // Two byte-identical diagnostics on the same line collide on the base hash; the salt
    // must disambiguate them so GitLab's within-report uniqueness requirement holds.
    let entries = [ReportEntry {
        path: "dup.yaml".to_string(),
        problems: &[
            problem(2, 3, Severity::Error, Some("commas"), "too many spaces"),
            problem(2, 3, Severity::Error, Some("commas"), "too many spaces"),
        ],
        error: None,
    }];
    let json = gitlab_json(&entries);
    let issues = json.as_array().unwrap();
    assert_eq!(issues.len(), 2);
    assert_ne!(
        issues[0]["fingerprint"], issues[1]["fingerprint"],
        "duplicate diagnostics must still produce unique fingerprints"
    );
}

#[test]
fn gitlab_salts_follow_raw_hash_inputs_across_entries() {
    let entries = [
        ReportEntry {
            path: "a\0commas".to_string(),
            problems: &[
                problem(1, 1, Severity::Error, Some("truthy"), "bad"),
                problem(9, 4, Severity::Warning, Some("truthy"), "bad"),
            ],
            error: None,
        },
        ReportEntry {
            path: "a".to_string(),
            problems: &[problem(
                2,
                1,
                Severity::Error,
                Some("commas"),
                "truthy\0bad",
            )],
            error: None,
        },
        ReportEntry {
            path: "a\0commas".to_string(),
            problems: &[problem(3, 1, Severity::Error, Some("truthy"), "bad")],
            error: None,
        },
        ReportEntry {
            path: "e".to_string(),
            problems: &[],
            error: Some("bad"),
        },
        ReportEntry {
            path: "e".to_string(),
            problems: &[
                problem(4, 1, Severity::Error, Some("error"), "bad"),
                problem(5, 1, Severity::Error, Some("error"), "b\0ad"),
            ],
            error: None,
        },
    ];
    let json = gitlab_json(&entries);
    let fingerprints: Vec<_> = json
        .as_array()
        .unwrap()
        .iter()
        .map(|issue| issue["fingerprint"].as_str().unwrap())
        .collect();
    assert_eq!(
        fingerprints,
        [
            "0afb5276f5e7b49fe2b2a1e6dc414f771669b8454d22a03491900d57ad073e1c",
            "57412a0d8ff29581692387207577d770a7dfb3bccfb6222d007b49eecbdef3e8",
            "e2f39e73c20ff908fe529b4f80a0ac757ffbeccd30738464a65a68335f313c29",
            "13095edddd9e0b4c2df61ee2f0cf67b29de7042910a62afb6dfa909150c44f90",
            "7107c61820b3108ab2738bd1b229200fc2508446605982205f7572cea9c945b4",
            "73bcb6467c4a70aba058f67df005cee23bec1910b65145a081caf9f179a81594",
            "c22867f7a5d6d2e411df9170ddddda9c73dcb890e5b006dcacf8ee0485d858a5",
        ]
    );
}

#[test]
fn gitlab_fingerprints_are_stable_across_runs() {
    let build = || {
        gitlab_json(&[ReportEntry {
            path: "a.yaml".to_string(),
            problems: &[problem(
                1,
                1,
                Severity::Error,
                Some("commas"),
                "too many spaces",
            )],
            error: None,
        }])
    };
    let first = build();
    let second = build();
    assert_eq!(
        first[0]["fingerprint"], second[0]["fingerprint"],
        "a stable hash keeps the fingerprint constant across runs"
    );
}

#[test]
fn gitlab_fingerprint_ignores_line_shifts() {
    // An edit elsewhere that shifts a diagnostic's line must not change its fingerprint,
    // or GitLab would treat the same issue as newly introduced and lose cross-run tracking.
    let at = |line| {
        gitlab_json(&[ReportEntry {
            path: "a.yaml".to_string(),
            problems: &[problem(
                line,
                1,
                Severity::Error,
                Some("commas"),
                "too many spaces",
            )],
            error: None,
        }])
    };
    let early = at(3);
    let later = at(40);
    assert_eq!(
        early[0]["fingerprint"], later[0]["fingerprint"],
        "fingerprint must be independent of the diagnostic's line"
    );
    assert_ne!(
        early[0]["location"]["lines"]["begin"], later[0]["location"]["lines"]["begin"],
        "but the reported line still reflects the actual position"
    );
}

#[test]
fn junit_output_is_well_formed_with_matching_counts() {
    let entries = [
        ReportEntry {
            path: "sub/dirty.yaml".to_string(),
            problems: &[
                problem(3, 5, Severity::Error, Some("commas"), "too many spaces"),
                problem(4, 1, Severity::Warning, None, "syntax error"),
            ],
            error: None,
        },
        ReportEntry {
            path: "clean.yaml".to_string(),
            problems: &[],
            error: None,
        },
        ReportEntry {
            path: "broken.yaml".to_string(),
            problems: &[],
            error: Some("failed to read broken.yaml"),
        },
    ];

    let xml = junit_xml(&entries);
    let counts = element_counts(&xml);
    assert_eq!(counts.get("testsuites"), Some(&1));
    assert_eq!(counts.get("testsuite"), Some(&3), "one suite per file");
    assert_eq!(
        counts.get("testcase"),
        Some(&4),
        "two failures, one clean, one error"
    );
    assert_eq!(counts.get("failure"), Some(&2));
    assert_eq!(counts.get("error"), Some(&1));

    assert!(
        xml.contains(
            "<testsuites name=\"ryl\" tests=\"4\" failures=\"2\" errors=\"1\">"
        ),
        "root totals should aggregate every suite: {xml}"
    );
}

#[test]
fn junit_disambiguates_testcases_at_an_identical_position() {
    // Two diagnostics from the same rule at the same line:col must get distinct testcase
    // names, or a JUnit consumer that dedups by name would drop one.
    let entries = [ReportEntry {
        path: "dup.yaml".to_string(),
        problems: &[
            problem(2, 3, Severity::Error, Some("commas"), "first"),
            problem(2, 3, Severity::Error, Some("commas"), "second"),
        ],
        error: None,
    }];
    let xml = junit_xml(&entries);

    let mut reader = Reader::from_str(&xml);
    let mut names = Vec::new();
    loop {
        match reader.read_event().expect("well-formed XML") {
            Event::Start(element) | Event::Empty(element)
                if element.name().as_ref() == "testcase" =>
            {
                for attr in element.attributes() {
                    let attr = attr.expect("valid attribute");
                    if attr.key.as_ref() == "name" {
                        names.push(attr.value.into_owned());
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    assert_eq!(names.len(), 2, "two testcases expected: {xml}");
    assert_ne!(
        names[0], names[1],
        "duplicate-position testcases need unique names"
    );
}

#[test]
fn junit_escapes_special_characters_in_messages() {
    // A crafted message with XML metacharacters must round-trip through the writer and a
    // re-parse, proving quick-xml escaped it rather than producing malformed XML.
    let raw = "a < b & \"c\" > d";
    let entries = [ReportEntry {
        path: "x.yaml".to_string(),
        problems: &[problem(1, 1, Severity::Error, Some("commas"), raw)],
        error: None,
    }];
    let xml = junit_xml(&entries);

    let mut reader = Reader::from_str(&xml);
    let message = loop {
        match reader.read_event().expect("well-formed XML") {
            Event::Start(element) if element.name().as_ref() == "failure" => {
                let attr = element
                    .attributes()
                    .find_map(|attr| {
                        let attr = attr.expect("valid attribute");
                        (attr.key.as_ref() == "message").then_some(attr)
                    })
                    .expect("failure has a message attribute");
                break unescape(&attr.value)
                    .expect("attribute unescapes")
                    .into_owned();
            }
            Event::Eof => panic!("no failure element found"),
            _ => {}
        }
    };
    assert_eq!(message, raw, "the message must survive XML escaping intact");
}

#[test]
fn junit_message_cannot_inject_extra_elements() {
    // A message crafted to close the <failure> and open a new <testcase> must be escaped to
    // text: the document stays well-formed with exactly one testcase and one failure.
    let raw = "boom</failure><testcase name=\"x\"/><failure>";
    let entries = [ReportEntry {
        path: "p.yaml".to_string(),
        problems: &[problem(1, 1, Severity::Error, Some("commas"), raw)],
        error: None,
    }];
    let counts = element_counts(&junit_xml(&entries));
    assert_eq!(
        counts.get("testcase"),
        Some(&1),
        "the payload must not inject a testcase"
    );
    assert_eq!(
        counts.get("failure"),
        Some(&1),
        "the payload must not inject a failure element"
    );
}

#[test]
fn junit_escapes_xml_forbidden_noncharacters() {
    // U+FFFE/U+FFFF are valid Rust chars but illegal in XML 1.0 (even as references); they
    // must be escaped so a crafted scalar cannot make the whole report unparsable.
    let raw = "boom\u{fffe}\u{ffff}";
    let entries = [ReportEntry {
        path: "p.yaml".to_string(),
        problems: &[problem(1, 1, Severity::Error, Some("commas"), raw)],
        error: None,
    }];
    let xml = junit_xml(&entries);
    // element_counts re-parses the document and panics on malformed XML.
    assert_eq!(element_counts(&xml).get("failure"), Some(&1));
    assert!(
        !xml.contains('\u{fffe}') && !xml.contains('\u{ffff}'),
        "XML-forbidden noncharacters must not appear raw in the output: {xml}"
    );
}

#[test]
fn gitlab_message_cannot_inject_json_structure() {
    // A message crafted to break out of its JSON string must be encoded as data, never
    // injecting a sibling field or extra issue.
    let raw = "evil\",\"check_name\":\"injected\",\"x\":\"\n}], [{";
    let entries = [ReportEntry {
        path: "p.yaml".to_string(),
        problems: &[problem(1, 1, Severity::Error, Some("commas"), raw)],
        error: None,
    }];
    let json = gitlab_json(&entries);
    let issues = json.as_array().expect("array");
    assert_eq!(issues.len(), 1, "the payload must not create extra issues");
    assert_eq!(
        issues[0]["check_name"], "commas",
        "check_name comes from the rule, not an injected message field"
    );
    let description = issues[0]["description"].as_str().unwrap();
    assert!(
        !description.contains('\n'),
        "control characters are stripped from the description: {description:?}"
    );
}

#[test]
fn reports_escape_bidi_controls_in_messages_and_paths() {
    let problems = [problem(
        1,
        1,
        Severity::Error,
        Some("schema"),
        "bad\u{202e}key",
    )];
    let entries = [ReportEntry {
        path: "file\u{2066}.yaml".to_owned(),
        problems: &problems,
        error: None,
    }];
    let xml = junit_xml(&entries);
    assert!(!xml.contains(['\u{202e}', '\u{2066}']));
    assert!(xml.contains("\\u{202e}"));
    assert!(xml.contains("\\u{2066}"));
    let json = gitlab_json(&entries);
    assert_eq!(json[0]["description"], "bad\\u{202e}key");
    assert_eq!(json[0]["location"]["path"], "file\\u{2066}.yaml");
}
