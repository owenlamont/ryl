//! The yaml-test-suite's cases and event notation, shared with the parser crate's harness.

use std::{borrow::Cow, fs, path::Path};

use ryl_yaml_parser::{Event, ScalarStyle, StructureStyle, Tag};

type Result<T, E = Box<dyn std::error::Error>> = std::result::Result<T, E>;

#[derive(Clone)]
pub struct Case {
    pub name: String,
    pub yaml: String,
    pub events: String,
    pub invalid: bool,
}

#[derive(Default)]
struct RawYamlTest {
    yaml: Option<String>,
    events: Option<String>,
    invalid: Option<bool>,
    skip: Option<bool>,
}

/// The active cases of one suite file.
pub fn load(path: &Path) -> Result<Vec<Case>> {
    let stem = path
        .file_stem()
        .ok_or("unexpected filename")?
        .to_string_lossy();
    let tests = parse_yaml_suite_file(&fs::read_to_string(path)?)
        .map_err(|error| format!("While reading {}: {error}", path.display()))?;
    let several = tests.len() > 1;
    let mut current = RawYamlTest::default();
    let mut cases = Vec::new();
    for (index, test) in tests.into_iter().enumerate() {
        let name = if several {
            format!("{stem}-{index:02}")
        } else {
            stem.to_string()
        };
        // Every field but `fail` is inherited from the test before it.
        current = RawYamlTest {
            yaml: test.yaml.or(current.yaml),
            events: test.events.or(current.events),
            invalid: test.invalid,
            skip: test.skip.or(current.skip),
        };
        if current.skip == Some(true) {
            eprintln!("{name}: disabled by upstream (skip: true)");
            continue;
        }
        let raw = |field: &Option<String>, key| {
            field
                .as_deref()
                .map(visual_to_raw)
                .ok_or_else(|| format!("{name}: missing {key} field"))
        };
        cases.push(Case {
            yaml: raw(&current.yaml, "yaml")?,
            events: raw(&current.events, "tree")?,
            invalid: current.invalid == Some(true),
            name,
        });
    }
    Ok(cases)
}

fn parse_yaml_suite_file(source: &str) -> Result<Vec<RawYamlTest>> {
    let lines: Vec<_> = source.lines().collect();
    let mut tests = Vec::new();
    let mut current = None;
    let mut idx = 0;

    while idx < lines.len() {
        let line = lines[idx];
        if line == "---" || line.trim().is_empty() {
            idx += 1;
            continue;
        }

        if let Some(field) = line.strip_prefix("- ") {
            if let Some(test) = current.take() {
                tests.push(test);
            }
            current = Some(RawYamlTest::default());
            let test = current.as_mut().unwrap();
            idx = parse_suite_field(field, &lines, idx + 1, test)?;
        } else if let Some(field) = line.strip_prefix("  ") {
            let test = current.as_mut().ok_or_else(|| {
                format!("field before first test at line {}", idx + 1)
            })?;
            if field.starts_with(' ') {
                idx += 1;
                continue;
            }
            idx = parse_suite_field(field, &lines, idx + 1, test)?;
        } else {
            return Err(format!("unexpected line {}: {line:?}", idx + 1).into());
        }
    }

    if let Some(test) = current {
        tests.push(test);
    }

    Ok(tests)
}

fn parse_suite_field(
    field: &str,
    lines: &[&str],
    next_idx: usize,
    test: &mut RawYamlTest,
) -> Result<usize> {
    let (key, value) = field
        .split_once(':')
        .ok_or_else(|| format!("malformed test field: {field:?}"))?;
    let value = value.trim_start();

    if value.starts_with('|') {
        let (value, next_idx) = parse_literal_block(lines, next_idx, value)?;
        match key {
            "yaml" => test.yaml = Some(value),
            "tree" => test.events = Some(value),
            _ => {}
        }
        Ok(next_idx)
    } else {
        match key {
            "fail" => test.invalid = Some(value.trim().parse()?),
            "skip" => test.skip = Some(value.trim().parse()?),
            _ => {}
        }
        Ok(next_idx)
    }
}

fn parse_literal_block(
    lines: &[&str],
    start_idx: usize,
    indicator: &str,
) -> Result<(String, usize)> {
    let mut idx = start_idx;
    let mut block_lines = Vec::new();

    while let Some(line) = lines.get(idx) {
        if line.trim().is_empty() {
            block_lines.push(*line);
            idx += 1;
            continue;
        }

        let indent = line.len() - line.trim_start_matches(' ').len();
        if indent <= 2 {
            break;
        }

        block_lines.push(*line);
        idx += 1;
    }

    let explicit_indent = indicator
        .strip_prefix('|')
        .and_then(|suffix| suffix.chars().find_map(|ch| ch.to_digit(10)))
        .map(|indent| indent as usize + 2);
    let detected_indent = block_lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start_matches(' ').len())
        .min();
    let indent = explicit_indent.or(detected_indent).unwrap_or(0);

    let mut block = String::new();
    for line in block_lines {
        if line.trim().is_empty() {
            block.push('\n');
        } else if let Some(content) = line.get(indent..) {
            block.push_str(content);
            block.push('\n');
        } else {
            return Err(format!(
                "literal block line is indented less than {indent}: {line:?}"
            )
            .into());
        }
    }

    if !block.is_empty() {
        while block.ends_with('\n') {
            block.pop();
        }
        block.push('\n');
    }

    Ok((block, idx))
}

/// `event` in the suite's notation, or `None` for a comment.
pub fn event_line(event: &Event<'_>) -> Option<String> {
    let line: String = match event {
        Event::StreamStart => "+STR".into(),
        Event::StreamEnd => "-STR".into(),

        Event::DocumentStart(explicit, _) => {
            if *explicit { "+DOC ---" } else { "+DOC" }.into()
        }
        Event::DocumentEnd => "-DOC".into(),

        Event::SequenceStart(style, idx, tag) => {
            let style = match style {
                StructureStyle::Block => "",
                StructureStyle::Flow => " []",
            };
            format!(
                "+SEQ{style}{}{}",
                format_index(*idx),
                format_tag(tag.as_ref())
            )
        }
        Event::SequenceEnd => "-SEQ".into(),

        Event::MappingStart(style, idx, tag) => {
            let style = match style {
                StructureStyle::Block => "",
                StructureStyle::Flow => " {}",
            };
            format!(
                "+MAP{style}{}{}",
                format_index(*idx),
                format_tag(tag.as_ref())
            )
        }
        Event::MappingEnd => "-MAP".into(),

        Event::Scalar(text, style, idx, tag) => {
            let kind = match style {
                ScalarStyle::Plain => ":",
                ScalarStyle::SingleQuoted => "'",
                ScalarStyle::DoubleQuoted => r#"""#,
                ScalarStyle::Literal => "|",
                ScalarStyle::Folded => ">",
            };
            format!(
                "=VAL{}{} {kind}{}",
                format_index(*idx),
                format_tag(tag.as_ref()),
                escape_text(text)
            )
        }
        Event::Alias(idx) => format!("=ALI *{idx}"),
        _ => return None,
    };
    Some(line)
}

fn format_index(idx: usize) -> String {
    if idx > 0 {
        format!(" &{idx}")
    } else {
        String::new()
    }
}

fn escape_text(text: &str) -> String {
    let mut text = text.to_owned();
    for (ch, replacement) in [
        ('\\', r"\\"),
        ('\n', "\\n"),
        ('\r', "\\r"),
        ('\x08', "\\b"),
        ('\t', "\\t"),
    ] {
        text = text.replace(ch, replacement);
    }
    text
}

fn format_tag(tag: Option<&Cow<'_, Tag>>) -> String {
    if let Some(tag) = tag {
        format!(" <{}{}>", tag.handle(), tag.suffix())
    } else {
        String::new()
    }
}

/// Convert the snippets from "visual" to "actual" representation
fn visual_to_raw(yaml: &str) -> String {
    let mut yaml = yaml.to_owned();
    for (pat, replacement) in [
        ("\u{2423}", " "),
        ("\u{BB}", "\t"),
        ("\u{2014}", ""), // Tab line continuation \u{2014}\u{2014}\u{BB}
        ("\u{2190}", "\r"),
        ("\u{21D4}", "\u{FEFF}"),
        ("\u{21B5}", ""), // Trailing newline marker
        ("\u{220E}\n", ""),
    ] {
        yaml = yaml.replace(pat, replacement);
    }
    yaml
}

/// Adapt suite events to the parser's public event representation.
///
/// Anchors use numeric IDs, missing untagged nodes use `~`, and document ends
/// do not expose whether the marker was explicit. Preserve the other metadata.
pub fn expected_events(expected_tree: &str) -> Vec<String> {
    let mut anchors = vec![];
    expected_tree
        .split('\n')
        .map(|s| s.trim_start().to_owned())
        .filter(|s| !s.is_empty())
        .map(|mut s| {
            // Anchor name-to-number conversion
            if let Some(start) = s.find('&')
                && s[..start].find(':').is_none()
            {
                let len = s[start..].find(' ').unwrap_or(s[start..].len());
                anchors.push(s[start + 1..start + len].to_owned());
                s = s.replace(&s[start..start + len], &format!("&{}", anchors.len()));
            }
            // Alias nodes name-to-number
            if s.starts_with("=ALI") {
                let start = s.find('*').unwrap();
                let name = &s[start + 1..];
                let idx = anchors
                    .iter()
                    .enumerate()
                    .rfind(|(_, v)| v == &name)
                    .unwrap()
                    .0;
                s = s.replace(&s[start..], &format!("*{}", idx + 1));
            }
            match &*s {
                // The public event does not carry document-end explicitness.
                "-DOC ..." => "-DOC".into(),
                // The parser represents untagged missing/null scalars as a plain "~" event.
                // Normalize the YAML test-suite's canonical empty-content form to that local
                // convention, including anchored nodes.
                "=VAL :" => "=VAL :~".into(),
                s if s.starts_with("=VAL &")
                    && !s.contains('<')
                    && s.ends_with(" :") =>
                {
                    format!("{s}~")
                }
                s => s.into(),
            }
        })
        .collect()
}
