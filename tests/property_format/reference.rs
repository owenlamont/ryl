use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use super::representation::representation;

struct ReferenceParser {
    child: Child,
    input: ChildStdin,
    output: Receiver<String>,
    events: HashMap<String, Option<Vec<String>>>,
}

impl ReferenceParser {
    fn new() -> Self {
        let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
        let parser = tests.join("yaml-reference-parser/parser-1.2/javascript");
        assert!(
            parser.join("lib/parser.js").is_file(),
            "{} is not the YAML reference parser: run \
             `git submodule update --init tests/yaml-reference-parser`",
            parser.display()
        );
        let mut child = Command::new("node")
            .args(["-e", include_str!("reference.cjs")])
            .arg(parser)
            .env("NODE_PATH", tests.join("property_format/node_shims"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start the YAML reference parser with Node");
        let input = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let (sender, output) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            input,
            output,
            events: HashMap::new(),
        }
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn events(&mut self, content: &str) -> Option<Vec<String>> {
        let normalized = content.replace("\r\n", "\n").replace('\r', "\n");
        if let Some(events) = self.events.get(&normalized) {
            return events.clone();
        }
        writeln!(
            self.input,
            "{}",
            serde_json::to_string(&normalized).unwrap()
        )
        .unwrap_or_else(|error| {
            panic!("reference parser exited ({error}) before {normalized:?}")
        });
        // The corpus gate sets a longer budget: the parser takes minutes on its largest
        // files, which property cases never approach.
        let seconds = std::env::var("RYL_REFERENCE_TIMEOUT_S")
            .ok()
            .and_then(|seconds| seconds.parse().ok())
            .unwrap_or(60);
        let line = match self.output.recv_timeout(Duration::from_secs(seconds)) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => {
                self.stop();
                panic!("reference parser took over {seconds} s on {normalized:?}");
            }
            Err(RecvTimeoutError::Disconnected) => {
                panic!("reference parser exited on {normalized:?}")
            }
        };
        let events = match serde_json::from_str(&line).expect("reference parser reply")
        {
            Reply::Events(events) => events.map(|events| without_presentation(&events)),
            Reply::Crash { crash } => {
                panic!("reference parser crashed on {normalized:?}: {crash}")
            }
        };
        self.events.insert(normalized, events.clone());
        events
    }
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Reply {
    Events(Option<String>),
    Crash { crash: String },
}

impl Drop for ReferenceParser {
    fn drop(&mut self) {
        self.stop();
    }
}

/// `events` without the document markers, flow indicators and scalar styles formatting
/// may change (ryl's own representation checks how each scalar resolves), and with each
/// anchor named by its definition order, leaving the names to `check_annotations`.
fn without_presentation(events: &str) -> Vec<String> {
    let mut anchors = HashMap::new();
    let mut defined = 0..;
    events
        .lines()
        .map(|event| {
            let (head, value) = match event.strip_prefix("=VAL ") {
                Some(rest) => {
                    let properties: usize = rest
                        .split(' ')
                        .take_while(|word| word.starts_with(['&', '<']))
                        .map(|word| word.len() + 1)
                        .sum();
                    (&event[..4 + properties], Some(&rest[properties + 1..]))
                }
                None => (event, None),
            };
            let mut words: Vec<String> = head
                .split_whitespace()
                .filter(|word| !matches!(*word, "---" | "..." | "{}" | "[]"))
                .map(|word| {
                    if let Some(name) = word.strip_prefix('&') {
                        let number = defined.next().unwrap();
                        anchors.insert(name, number);
                        format!("&{number}")
                    } else if let Some(name) = word.strip_prefix('*') {
                        format!(
                            "*{}",
                            anchors
                                .get(name)
                                .map_or_else(|| name.to_owned(), usize::to_string)
                        )
                    } else {
                        word.to_owned()
                    }
                })
                .collect();
            words.extend(value.map(|value| format!(":{value}")));
            words.join(" ")
        })
        .collect()
}

/// Compares ryl's representation of `input` and `output`, then the YAML 1.2 reference
/// parser's events.
pub fn check_values(input: &str, output: &str) -> Result<(), String> {
    let before = representation(input);
    let after = representation(output);
    if before.is_some() != after.is_some() {
        return Err(format!("parse-preservation: output {output:?}"));
    }
    if before != after {
        return Err(format!(
            "value-preservation: output {output:?}; before {before:?}; after {after:?}"
        ));
    }
    if input == output {
        return Ok(());
    }
    check_events(input, output)
}

/// Compares the YAML 1.2 reference parser's events for `input` and `output`; an input it
/// rejects is a lenient repair, so only ryl's own checks apply.
pub fn check_events(input: &str, output: &str) -> Result<(), String> {
    compare_events(input, output, false)
}

pub fn check_strict_events(input: &str, output: &str) -> Result<(), String> {
    compare_events(input, output, true)
}

thread_local! {
    static PARSER: RefCell<ReferenceParser> = RefCell::new(ReferenceParser::new());
}

pub fn accepts(content: &str) -> bool {
    PARSER.with(|parser| parser.borrow_mut().events(content).is_some())
}

/// Every scalar's value in text order, or `None` when the YAML 1.2 reference parser
/// rejects `content`. A sort keeps them all, whatever order it leaves them in.
pub fn sorted_values(content: &str) -> Option<Vec<String>> {
    let events = PARSER.with(|parser| parser.borrow_mut().events(content))?;
    let mut values: Vec<String> = events
        .iter()
        .filter_map(|event| Some(event.split_once(" :")?.1))
        // The parser reads two empty lines after a bare `|` as a line break, though the
        // grammar (`l-literal-content`) and every loader read an empty value.
        .map(|value| if value == "\\n" { "" } else { value }.to_owned())
        .collect();
    values.sort();
    Some(values)
}

fn compare_events(input: &str, output: &str, strict: bool) -> Result<(), String> {
    PARSER.with(|parser| {
        let mut parser = parser.borrow_mut();
        let Some(before) = parser.events(input) else {
            return if strict {
                Err(format!("the reference parser rejects input {input:?}"))
            } else {
                Ok(())
            };
        };
        match parser.events(output) {
            None => Err(format!(
                "parse-preservation: the reference parser rejects output {output:?}"
            )),
            Some(after) if after != before => Err(format!(
                "value-preservation: reference events differ for output {output:?}; \
                 before {before:?}; after {after:?}"
            )),
            Some(_) => Ok(()),
        }
    })
}
