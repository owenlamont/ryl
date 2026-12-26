use ryl_yaml_parser::Event;

use crate::lint::LintProblem;
use crate::rules::support::line_syntax::starts_with_document_marker;
use crate::rules::support::span_utils::marker_byte_offset;
use crate::text_version::{Analysis, TextVersion};

/// `problems`, found in `output`, moved to where `input` holds the same content. Formatting
/// keeps every scalar in order, so a position is found again from the scalar before it.
pub(crate) fn in_input(input: &str, output: &str, problems: &mut [LintProblem]) {
    if problems.is_empty() || input == output {
        return;
    }
    let (input, output) = (TextVersion::new(input), TextVersion::new(output));
    let (input, output) = (input.analysis(), output.analysis());
    let (old, new) = (scalar_starts(input), scalar_starts(output));
    let (old_lines, new_lines) = (input.byte_line_starts(), output.byte_line_starts());
    for problem in problems {
        let start = new_lines[problem.line - 1];
        let line = &output.text()[start..];
        let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
        let whole_line = problem.column == 1 && line.starts_with(' ');
        let column = if whole_line {
            indent
        } else {
            line.char_indices()
                .nth(problem.column - 1)
                .map_or(line.len(), |(at, _)| at)
        };
        let at = start + column;
        let scalar = new.partition_point(|&start| start <= at) - 1;
        let from = old[scalar];
        let found = from
            + find_again(
                &output.text()[new[scalar]..],
                at - new[scalar],
                &input.text()[from..],
            );
        problem.line = old_lines.partition_point(|&start| start <= found);
        if !whole_line {
            let line = old_lines[problem.line - 1];
            problem.column = input.text()[line..found].chars().count() + 1;
        }
    }
}

/// The start of the text, then of each scalar and alias that is written out.
fn scalar_starts(source: Analysis<'_>) -> Vec<usize> {
    let written = source.event_iter().filter_map(|(event, span)| {
        let start = marker_byte_offset(span.start).get();
        (matches!(event, Event::Scalar(..) | Event::Alias(..))
            && start < marker_byte_offset(span.end).get())
        .then_some(start)
    });
    std::iter::once(0).chain(written).collect()
}

/// Where `old` holds what `new` holds `at`: past as many alphanumerics, the same repeat of
/// the same mark, else the last one there, else the first place that far in.
fn find_again(new: &str, at: usize, old: &str) -> usize {
    let passed = new[..at].chars().filter(|ch| ch.is_alphanumeric()).count();
    let wanted = marks(new, passed).find(|(found, _)| *found == at);
    let is_wanted =
        |found: &(usize, _)| wanted.is_some_and(|(_, mark)| mark == found.1);
    let repeat = marks(new, passed)
        .take_while(|(found, _)| *found <= at)
        .filter(is_wanted)
        .count();
    marks(old, passed)
        .filter(is_wanted)
        .take(repeat)
        .last()
        .or(marks(old, passed).next())
        .map_or(old.len(), |(found, _)| found)
}

/// Each character after `passed` alphanumerics, through the next one, with whether it is
/// part of its line's indentation or of a document marker.
fn marks(text: &str, passed: usize) -> impl Iterator<Item = (usize, (char, bool))> {
    let (mut seen, mut line_start, mut lead_end) = (0, true, 0);
    text.char_indices()
        .map(move |(at, ch)| {
            let before = seen;
            seen += usize::from(ch.is_alphanumeric());
            if line_start {
                let line = &text[at..];
                let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
                let marker = usize::from(starts_with_document_marker(line)) * 3;
                lead_end = at + indent + marker;
            }
            line_start = matches!(ch, '\n' | '\r');
            (before, (at, (ch, at < lead_end)))
        })
        .skip_while(move |(before, _)| *before < passed)
        .take_while(move |(before, _)| *before == passed)
        .map(|(_, mark)| mark)
}
