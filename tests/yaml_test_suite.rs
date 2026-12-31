//! Formats and checks every active case of the parser crate's pinned yaml-test-suite.

use std::{fs, path::Path};

use ryl::config::{SourceKind, YamlLintConfig};
use ryl::fix::{Rewrite, rewrite_str};
use ryl_yaml_parser::Parser;

use crate::common::yaml_suite::{self, Case};

/// Repairs of inputs that relaxed parsing also rejects.
const EXPECTED_REPAIRS: [(&str, &str); 2] = [
    ("DK95-01", "foo: \"bar\n baz\"\n"),
    ("QB6E", "---\nquoted: \"a\n b\n c\"\n"),
];

/// The events of `text`, less the collection styles and `---` that formatting may change.
fn events(text: &str, strict: bool) -> Result<Vec<String>, String> {
    let options = ryl_yaml_parser::options! { strict_indentation: strict };
    Parser::new_from_str_with_options(text, options)
        .filter_map(|item| {
            item.map(|(event, _)| yaml_suite::event_line(&event).map(restyle))
                .map_err(|error| error.to_string())
                .transpose()
        })
        .collect()
}

fn restyle(line: String) -> String {
    for (styled, plain) in [
        ("+SEQ []", "+SEQ"),
        ("+MAP {}", "+MAP"),
        ("+DOC ---", "+DOC"),
    ] {
        if let Some(rest) = line.strip_prefix(styled) {
            return format!("{plain}{rest}");
        }
    }
    line
}

fn verify(case: &Case, cfg: &YamlLintConfig) -> Result<(), String> {
    let place = Path::new("case.yaml");
    let format = |text: &str| {
        let kind = SourceKind::Yaml;
        rewrite_str(text, cfg, place, Path::new(""), kind, Rewrite::Format)
    };
    let (rewritten, notices) = format(&case.yaml);
    let output = rewritten.as_deref().unwrap_or(&case.yaml);
    let ensure = |holds, reason: &str| {
        if holds {
            Ok(())
        } else {
            Err(format!("{}: {reason}: {notices:?}\n{output}", case.name))
        }
    };
    if case.invalid {
        let problems = ryl::lint::lint_str(&case.yaml, place, cfg, Path::new(""));
        let syntax = problems
            .iter()
            .any(|problem| problem.message.contains("syntax"));
        ensure(syntax, "check finds no syntax error")?;
        ensure(!notices.is_empty(), "format gives no notice")?;
        if rewritten.is_none() {
            return Ok(());
        }
        let kept = events(&case.yaml, false).map_or_else(
            |_| EXPECTED_REPAIRS.contains(&(&case.name, output)),
            |before| events(output, true) == Ok(before),
        );
        ensure(kept, "the repair changes events")?;
    } else {
        let expected: Vec<_> = yaml_suite::expected_events(&case.events)
            .into_iter()
            .map(restyle)
            .collect();
        ensure(
            events(output, true) == Ok(expected),
            "formatting changes events",
        )?;
    }
    ensure(events(output, true).is_ok(), "the output is invalid")?;
    ensure(
        format(output).0.is_none(),
        "a second run changes the output",
    )
}

#[test]
fn formatting_keeps_the_events_of_every_case() {
    let parser = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/ryl-yaml-parser");
    // The packaged ryl crate omits the parser's test sources.
    if !parser.is_dir() {
        return;
    }
    let cfg =
        YamlLintConfig::from_toml_str("[format]\nquote-style = 'preserve'\n").unwrap();
    let cases: Vec<_> = fs::read_dir(parser.join("tests/yaml-test-suite/src"))
        .expect("the yaml-test-suite submodule is checked out")
        .flat_map(|entry| yaml_suite::load(&entry.unwrap().path()).unwrap())
        .collect();
    assert_eq!(cases.len(), 402);
    let failures: Vec<_> = cases
        .iter()
        .filter_map(|case| verify(case, &cfg).err())
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
