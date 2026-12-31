mod support;
#[path = "../../../tests/common/yaml_suite.rs"]
mod yaml_suite;
use std::{
    fs::{self, DirEntry},
    path::Path,
    process::ExitCode,
};

use libtest_mimic::{Arguments, Failed, Trial, run};

use ryl_yaml_parser::{
    Event, Marker, Options, Parser, ScanError, Span, SpannedEventReceiver,
};
use yaml_suite::Case;

type Result<T, E = Box<dyn std::error::Error>> = std::result::Result<T, E>;

const YAML_TEST_SUITE_SRC: &str = "tests/yaml-test-suite/src";

struct YamlTest {
    case: Case,
    strict_indentation: bool,
}

fn main() -> Result<ExitCode> {
    if cfg!(miri) {
        eprintln!("========================================================");
        eprintln!("/!\\ yaml-test-suite is skipped under Miri isolation /!\\");
        eprintln!("========================================================");
        return Ok(ExitCode::SUCCESS);
    }

    if !Path::new(YAML_TEST_SUITE_SRC).is_dir() {
        return Err(format!(
            "{YAML_TEST_SUITE_SRC} is missing; run from the workspace root after \
             `git submodule update --init crates/ryl-yaml-parser/tests/yaml-test-suite`"
        )
        .into());
    }

    let mut arguments = Arguments::from_args();
    if arguments.test_threads.is_none() {
        arguments.test_threads = Some(1);
    }
    let entries =
        fs::read_dir(YAML_TEST_SUITE_SRC)?.collect::<std::io::Result<Vec<_>>>()?;
    // Nextest starts a process per case, so exact filters must not parse the entire catalog.
    if arguments.exact
        && let Some(filter) = arguments.filter.as_deref()
    {
        let name = filter.strip_suffix("::strict").unwrap_or(filter);
        let fixture = name.split_once('-').map_or(name, |(fixture, _)| fixture);
        let filename = format!("{fixture}.yaml");
        if let Some(entry) = entries
            .iter()
            .find(|entry| entry.file_name() == filename.as_str())
        {
            return Ok(run(&arguments, load_tests_from_file(entry)?).exit_code());
        }
    }
    let tests: Vec<Vec<_>> = entries
        .iter()
        .map(load_tests_from_file)
        .collect::<Result<_>>()?;
    let mut tests: Vec<_> = tests.into_iter().flatten().collect();
    if tests.is_empty() {
        return Err("yaml-test-suite contains no active tests".into());
    }
    tests.sort_by(|a, b| a.name().cmp(b.name()));

    Ok(run(&arguments, tests).exit_code())
}

#[allow(clippy::needless_pass_by_value)]
fn run_yaml_test(data: YamlTest) -> Result<(), Failed> {
    let reporter = parse_to_events(
        &data.case.yaml,
        ryl_yaml_parser::options! {
            strict_indentation: data.strict_indentation,
        },
    );
    let actual_events = reporter.as_ref().map(|reporter| &reporter.events);
    let events_diff =
        actual_events.map(|events| events_differ(events, &data.case.events));
    let error_text = match (&events_diff, data.case.invalid) {
        (Ok(x), true) => Some(format!("no error when expected: {x:#?}")),
        (Err(_), true) | (Ok(None), false) => None,
        (Err(e), false) => Some(format!("unexpected error {e:?}")),
        (Ok(Some(diff)), false) => Some(format!("events differ: {diff}")),
    };

    if let Some(mut txt) = error_text {
        add_error_context(
            &mut txt,
            &data.case,
            events_diff.err().map(ScanError::marker),
        );
        Err(txt.into())
    } else if let Some((mut msg, span)) = reporter
        .as_ref()
        .ok()
        .and_then(|reporter| reporter.span_failures.first().cloned())
    {
        add_error_context(&mut msg, &data.case, Some(&span.start));
        Err(msg.into())
    } else {
        Ok(())
    }
}

// Enrich the error message with the failing input, and a caret pointing
// at the position that errored.
fn add_error_context(text: &mut String, desc: &Case, marker: Option<&Marker>) {
    use std::fmt::Write;
    let _ = writeln!(text, "\n### Input:\n{}\n### End", desc.yaml);
    if let Some(mark) = marker {
        writeln!(text, "### Error position").unwrap();
        let lines: Vec<_> = desc.yaml.split('\n').collect();
        let highlight_line = mark.line().saturating_sub(1);

        for line in lines.iter().take(highlight_line) {
            writeln!(text, "{line}").unwrap();
        }

        let line = lines.get(highlight_line).copied().unwrap_or("");
        writeln!(text, "\x1B[91;1m{line}").unwrap();
        for _ in 0..mark.col() {
            write!(text, " ").unwrap();
        }
        writeln!(text, "^\x1b[m").unwrap();

        for line in lines.iter().skip(highlight_line.saturating_add(1)) {
            writeln!(text, "{line}").unwrap();
        }
        writeln!(text, "### End error position").unwrap();
    }
}

fn load_tests_from_file(entry: &DirEntry) -> Result<Vec<Trial>> {
    let mut result = vec![];
    for case in yaml_suite::load(&entry.path())? {
        for strict_indentation in [false, true] {
            let mut data = YamlTest {
                case: case.clone(),
                strict_indentation,
            };

            // Issue #33 accepts this under-indented flow sequence in the default
            // relaxed mode, matching PyYAML and ruamel.yaml. Strict mode keeps the
            // YAML test suite's original expectation that this input is rejected.
            if !strict_indentation && case.name == "9C9N" {
                data.case.invalid = false;
                data.case.events = concat!(
                    "+STR\n+DOC ---\n+MAP\n=VAL :flow\n+SEQ []\n",
                    "=VAL :a\n=VAL :b\n=VAL :c\n-SEQ\n-MAP\n-DOC\n-STR\n",
                )
                .to_owned();
            }

            let trial_name = if strict_indentation {
                format!("{}::strict", case.name)
            } else {
                case.name.clone()
            };
            result.push(Trial::test(trial_name, move || run_yaml_test(data)));
        }
    }
    Ok(result)
}

fn parse_to_events(
    source: &str,
    options: Options,
) -> Result<EventReporter<'_>, ScanError> {
    let mut str_events = vec![];
    let mut str_error = None;
    let mut iter_events = vec![];
    let mut iter_error = None;

    // Parse as string
    for x in Parser::new_from_str_with_options(source, options.clone()) {
        match x {
            Ok(event) => {
                // Validate every emitted event, including comments and the prefix
                // of malformed input before its expected parse error.
                assert_valid_byte_span(source, &event.0, event.1);
                str_events.push(event);
            }
            Err(e) => {
                str_error = Some(e);
                break;
            }
        }
    }
    // Parse as iter
    for x in Parser::new_from_iter_with_options(source.chars(), options) {
        match x {
            Ok(event) => iter_events.push(event),
            Err(e) => {
                iter_error = Some(e);
                break;
            }
        }
    }

    // No matter the input, we should parse into the same events.
    assert_eq!(str_events, iter_events);
    // Or the same error.
    assert_eq!(str_error, iter_error);
    // If we had an error, return it so the test fails.
    if let Some(err) = str_error {
        return Err(err);
    }

    // Put events into the reporter, for comparison with the test suite.
    let mut reporter = EventReporter::default();
    for x in str_events {
        reporter.on_event(x.0, x.1);
    }
    Ok(reporter)
}

fn assert_valid_byte_span(source: &str, event: &Event<'_>, span: Span) {
    assert!(
        span.end.index() >= span.start.index(),
        "{event:?} span end before start: {span:?}; input: {source:?}",
    );

    for (which, marker) in [("start", span.start), ("end", span.end)] {
        let byte = marker.byte_offset().unwrap_or_else(|| {
            panic!("{event:?} {which} marker has no byte offset; input: {source:?}")
        });
        assert!(
            source.is_char_boundary(byte),
            "{event:?} {which} byte offset {byte} is outside the input or not a char boundary; \
             input: {source:?}",
        );
        assert_eq!(
            source[..byte].chars().count(),
            marker.index(),
            "{event:?} {which} byte offset {byte} does not match its character index; \
             input: {source:?}",
        );
    }
}

#[derive(Default)]
/// A [`SpannedEventReceiver`] checking for inconsistencies in event [`Spans`].
pub struct EventReporter<'input> {
    pub events: Vec<String>,
    last_span: Option<(Event<'input>, Span)>,
    pub span_failures: Vec<(String, Span)>,
}

impl<'input> SpannedEventReceiver<'input> for EventReporter<'input> {
    fn on_event(&mut self, ev: Event<'input>, span: Span) {
        if support::is_comment_event(&(ev)) {
            return;
        }

        if let Some((last_ev, last_span)) = self.last_span.take()
            && (span.start.index() < last_span.start.index()
                || span.end.index() < last_span.end.index())
        {
            self.span_failures.push((
                format!(
                    "event {ev:?}@{span:?} came before event {last_ev:?}@{last_span:?}"
                ),
                span,
            ));
        }
        self.last_span = Some((ev.clone(), span));

        if let Some(line) = yaml_suite::event_line(&ev) {
            self.events.push(line);
        }
    }
}

fn events_differ(actual: &[String], expected: &str) -> Option<String> {
    let actual = actual.iter().map(Some).chain(std::iter::repeat(None));
    let expected = yaml_suite::expected_events(expected);
    let expected = expected.iter().map(Some).chain(std::iter::repeat(None));
    for (idx, (act, exp)) in actual.zip(expected).enumerate() {
        return match (act, exp) {
            (Some(act), Some(exp)) => {
                if act == exp {
                    continue;
                }
                Some(format!(
                    "line {idx} differs: \n=> expected `{exp}`\n=>    found `{act}`",
                ))
            }
            (Some(a), None) => Some(format!("extra actual line: {a:?}")),
            (None, Some(e)) => Some(format!("extra expected line: {e:?}")),
            (None, None) => None,
        };
    }
    unreachable!()
}
