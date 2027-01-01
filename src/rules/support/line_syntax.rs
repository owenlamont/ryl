use crate::text_version::Analysis;
#[cfg(feature = "lsp")]
use crate::text_version::TextVersion;
#[cfg(feature = "lsp")]
use std::collections::HashSet;

use ryl_yaml_parser::ScalarStyle;
#[cfg(feature = "lsp")]
use ryl_yaml_parser::Span;

/// Whether a line-1 comment, given as its text after the first `#`, is one another
/// tool reads verbatim: a `#!` shebang or a cloud-init `#cloud-config` header.
pub(crate) fn is_magic_first_line_comment(after_hash: &str) -> bool {
    after_hash.trim_start_matches('#').starts_with('!')
        || after_hash.starts_with("cloud-config")
}

/// Whether line 1, without its break, is such a comment starting at column 1.
pub(crate) fn is_magic_first_line(line: &str) -> bool {
    line.strip_prefix('#')
        .is_some_and(is_magic_first_line_comment)
}

/// Whether `text` holds only the whitespace YAML skips, which no other Unicode space is.
pub(crate) fn is_blank(text: &str) -> bool {
    text.bytes()
        .all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n'))
}

pub(crate) fn leading_whitespace_width(line: &str) -> usize {
    line.chars()
        .take_while(|ch| matches!(ch, ' ' | '\t'))
        .count()
}

pub(crate) fn block_indicator(text: &str, from: usize) -> Option<usize> {
    let mut in_comment = false;
    text[from..].char_indices().find_map(|(offset, ch)| {
        in_comment = (in_comment || ch == '#') && !matches!(ch, '\n' | '\r');
        (!in_comment && matches!(ch, '|' | '>')).then_some(from + offset)
    })
}

pub(crate) fn starts_with_document_marker(value: &str) -> bool {
    value
        .strip_prefix("---")
        .or_else(|| value.strip_prefix("..."))
        .is_some_and(|rest| {
            rest.chars()
                .next()
                .is_none_or(|ch| ch.is_whitespace() || ch == '\u{feff}')
        })
}

/// The YAML 1.2 line break at byte `idx` as `(break length, canonical style)`, or
/// `None` when `idx` is not at a break. Single source of truth for the break set:
/// [`scan_lines`], [`first_line_break`], and `new_lines::fix` all classify through it.
pub(crate) fn line_break_at(bytes: &[u8], idx: usize) -> Option<(usize, &'static str)> {
    match bytes.get(idx)? {
        b'\r' if bytes.get(idx + 1) == Some(&b'\n') => Some((2, "\r\n")),
        b'\r' => Some((1, "\r")),
        b'\n' => Some((1, "\n")),
        _ => None,
    }
}

/// The buffer's dominant line-ending style to reuse when inserting a line: CRLF if
/// any is present, else bare `\r` if any (so a `\r`-delimited file is not mixed with
/// LF), else `\n`. Not built on [`line_break_at`]: that reports the first break
/// left-to-right ([`first_line_break`]), a different question.
pub(crate) fn buffer_newline(buffer: &str) -> &'static str {
    if buffer.contains("\r\n") {
        "\r\n"
    } else if buffer.contains('\r') {
        "\r"
    } else {
        "\n"
    }
}

/// The buffer's first YAML 1.2 line break as `(byte index, canonical style)`, or
/// `None`. Distinct from [`buffer_newline`], which reports the dominant style for
/// inserting a line; this reports the first ending verbatim, for callers reusing it.
pub(crate) fn first_line_break(buffer: &str) -> Option<(usize, &'static str)> {
    let bytes = buffer.as_bytes();
    (0..bytes.len())
        .find_map(|idx| line_break_at(bytes, idx).map(|(_, style)| (idx, style)))
}

/// 1-based line numbers of every `Scalar` event whose `style`/span satisfy `filter`.
/// A block-scalar span ends at the next token after consuming its indentation, or at
/// EOF; only an EOF end line can contain scalar content and needs protection. Its
/// span starts at the first non-blank body line, or is empty on the next token for a
/// blank-only body, so the blank lines above it are added back up to the header.
/// `None` for an unparsable buffer, whose scalar lines are unknown.
#[cfg(feature = "lsp")]
pub(crate) fn protected_scalar_lines<F>(
    buffer: &str,
    mut filter: F,
) -> Option<HashSet<usize>>
where
    F: FnMut(ScalarStyle, Span) -> bool,
{
    let text = TextVersion::new(buffer);
    let input = text.analysis();
    let facts = input.parsed();
    if !facts.valid {
        return None;
    }
    let mut protected = HashSet::new();
    for ((style, span), &(start, last)) in facts.scalars().zip(input.scalar_lines()) {
        if filter(style, span) {
            protected.extend(start..=last);
        }
    }
    Some(protected)
}

pub(crate) fn scalar_line_ranges(input: Analysis<'_>) -> Vec<(usize, usize)> {
    let buffer = input.text();
    let blank: Vec<_> = input
        .lines()
        .map(|(_, line, _)| line.trim_matches([' ', '\t']).is_empty())
        .collect();
    let headers = input.headers();
    input
        .parsed()
        .scalars()
        .map(|(style, span)| {
            let block = matches!(style, ScalarStyle::Literal | ScalarStyle::Folded);
            let start = if block {
                let header = headers
                    .binary_search_by_key(&span.start.index(), |header| {
                        header.span.start.index()
                    })
                    .map_or(span.start.line(), |index| headers[index].line);
                (1..span.start.line())
                    .rev()
                    .take_while(|above| blank.get(above - 1) == Some(&true))
                    .last()
                    .unwrap_or(span.start.line())
                    .max(header)
            } else {
                span.start.line()
            };
            // An absent value has the position of the token after it.
            let before_end = if block {
                span.end.byte_offset() != Some(buffer.len())
            } else {
                span.is_empty()
            };
            let last = span.end.line() - usize::from(span.end.col() == 0 || before_end);
            (start, last)
        })
        .collect()
}

/// `(0-based index, content, ending)` triples per line; `ending` is the matched break
/// or `""` for an unterminated final line. Re-joining every `content + ending`
/// reproduces the buffer byte-for-byte; a trailing break yields no extra empty entry
/// (callers rely on this).
pub(crate) fn split_lines_preserve_endings(
    buffer: &str,
) -> impl Iterator<Item = (usize, &str, &str)> {
    scan_lines(buffer).enumerate().map(
        move |(line_idx, (start, content_end, next_start))| {
            (
                line_idx,
                &buffer[start..content_end],
                &buffer[content_end..next_start],
            )
        },
    )
}

/// Yields `(start, content_end, next_start)` byte offsets per line:
/// `[start..content_end]` is break-free content, `[content_end..next_start]` the
/// matched break (empty for a final unterminated line). Both public splitters below
/// are thin slicing adapters over this, so the break rule lives in one place.
pub(crate) fn scan_lines(buffer: &str) -> impl Iterator<Item = (usize, usize, usize)> {
    let bytes = buffer.as_bytes();
    let mut start = 0usize;
    std::iter::from_fn(move || {
        if start == bytes.len() {
            return None;
        }

        let idx = bytes[start..]
            .iter()
            .position(|byte| matches!(byte, b'\r' | b'\n'))
            .map_or(bytes.len(), |length| start + length);

        // Final line (no break): `line_break_at` is `None`, so the line ends at `idx`
        // with an empty ending; otherwise skip past the matched break.
        let next_start = idx + line_break_at(bytes, idx).map_or(0, |(len, _)| len);

        let current = (start, idx, next_start);
        start = next_start;
        Some(current)
    })
}

/// Line contents indexable by 1-based line number (`lines[line - 1]`), so a parser
/// token's line number lands on its line exactly.
#[cfg(feature = "lsp")]
pub(crate) fn line_contents(buffer: &str) -> Vec<&str> {
    split_lines_preserve_endings(buffer)
        .map(|(_, content, _)| content)
        .collect()
}

/// CR-aware analog of `str::split_inclusive('\n')`: each line including its trailing
/// YAML 1.2 break, the final piece without one if the buffer is unterminated.
/// Concatenating the pieces reproduces the buffer, so a line index maps 1:1 onto a
/// parser (CR-aware) line number.
pub(crate) fn split_lines_inclusive(buffer: &str) -> impl Iterator<Item = &str> {
    scan_lines(buffer).map(move |(start, _, next_start)| &buffer[start..next_start])
}
