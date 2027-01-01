//! `comments-indentation`: a comment must be indented like the content that follows
//! it (else like the content it trails). Mirrors yamllint's `comments-indentation`.
//! Safe `--fix` re-indents the comment; comments carry no YAML structure, so moving
//! one cannot change the parse.
//!
//! The ryl-only, TOML-only `allow-any-open-indent` option (default off) additionally
//! accepts a comment whose indent matches any still-open enclosing block level. The
//! levels come from the parser's parsed block structure (`compute_open_indents`), not a
//! line scan, so multiline scalars, URLs, and flow collections never create a false
//! level.
//!
//! Sources: adrienverge/yamllint#141.
use crate::rules::support::span_utils::BytePos;
use crate::text_version::edits::Edit;

use crate::text_version::lexical::Kind as LexicalKind;
use ryl_yaml_parser::{Event, ScalarStyle, Span, SpannedEventReceiver};

use crate::config::YamlLintConfig;
use crate::rules::block_scalar_chomping::{self, Header};
use crate::rules::support::line_syntax::{
    is_magic_first_line, leading_whitespace_width,
};
use crate::rules::support::span_utils::marker_byte_offset;
use crate::text_version::{Analysis, TextVersion};

mod input;
mod target;

pub const ID: &str = "comments-indentation";
pub const MESSAGE: &str = "comment not indented like content";

pub(crate) fn is_comment(line: &crate::format::layout::VirtualLine<'_>) -> bool {
    line.content().trim_start().starts_with('#')
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Config {
    allow_any_open_indent: bool,
}

impl Config {
    #[must_use]
    pub fn resolve(cfg: &YamlLintConfig) -> Self {
        Self {
            allow_any_open_indent: cfg.rule_option_bool(
                ID,
                "allow-any-open-indent",
                false,
            ),
        }
    }

    #[must_use]
    pub const fn new(allow_any_open_indent: bool) -> Self {
        Self {
            allow_any_open_indent,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Violation {
    pub line: usize,
    pub column: usize,
}

#[must_use]
pub fn check(buffer: &str, cfg: &Config) -> Vec<Violation> {
    check_with_analysis(TextVersion::new(buffer).analysis(), *cfg)
}

pub(crate) fn check_with_analysis(input: Analysis<'_>, cfg: Config) -> Vec<Violation> {
    let mut diagnostics: Vec<Violation> = Vec::new();
    if input.text().is_empty() {
        return diagnostics;
    }

    let lines = build_lines(input);

    let prev_content_indents = compute_prev_content_indents(&lines);
    let next_content_indents = compute_next_content_indents(&lines);
    // Only the option's open-block check consults this, so skip the parse entirely
    // when it's off (the common default path).
    let open_indents = if cfg.allow_any_open_indent {
        compute_open_indents(input, lines.len())
    } else {
        Vec::new()
    };

    let mut last_comment_indent: Option<usize> = None;

    for (idx, line) in lines.iter().enumerate() {
        match line.kind {
            LineKind::Comment => {
                let prev_indent = prev_content_indents[idx].unwrap_or(0);
                let next_indent = next_content_indents[idx].unwrap_or(0);
                let reference_indent =
                    last_comment_indent.unwrap_or_else(|| prev_indent.max(next_indent));

                if !comment_is_aligned(
                    line.indent,
                    reference_indent,
                    next_indent,
                    open_indents.get(idx).map_or(&[], Vec::as_slice),
                ) {
                    diagnostics.push(Violation {
                        line: idx + 1,
                        column: line.indent + 1,
                    });
                }

                last_comment_indent = Some(line.indent);
            }
            LineKind::ScalarTrailingComment => last_comment_indent = Some(line.indent),
            LineKind::Other | LineKind::MagicFirstLine => {
                last_comment_indent = None;
            }
            LineKind::Empty | LineKind::ScalarBody => {}
        }
    }

    diagnostics
}

#[must_use]
pub fn fix(buffer: &str, cfg: &Config) -> Option<String> {
    crate::text_version::edits::fix(buffer, |input| edits(input, *cfg))
}

pub(crate) fn edits(input: Analysis<'_>, cfg: Config) -> Vec<Edit> {
    let buffer = input.text();
    if buffer.is_empty() {
        return Vec::new();
    }

    let lines = build_lines(input);

    let open_indents = if cfg.allow_any_open_indent {
        compute_open_indents(input, lines.len())
    } else {
        Vec::new()
    };
    let mut planner = target::Planner::new(&lines, &open_indents);
    let mut edits = Vec::new();
    let mut offset = 0;
    for (index, raw, ending) in input.lines() {
        let prefix = lines[index].indent;
        let tabs = matches!(lines[index].kind, LineKind::Comment)
            && raw[..prefix].contains('\t');
        if let Some(indent) = planner.line(index, tabs) {
            edits.push((
                BytePos::new(offset),
                BytePos::new(offset + prefix),
                " ".repeat(indent),
            ));
        }
        offset += raw.len() + ending.len();
    }
    if planner.finish() { edits } else { Vec::new() }
}

fn comment_is_aligned(
    indent: usize,
    reference_indent: usize,
    next_indent: usize,
    open_indents: &[usize],
) -> bool {
    indent == reference_indent
        || indent == next_indent
        || open_indents.contains(&indent)
}

/// Each line's kind, as `check` and `fix` judge it.
struct RetainedLines<'a>(std::borrow::Cow<'a, [LineInfo]>);

impl RetainedLines<'_> {
    fn kind(&self, line: usize) -> Option<LineKind> {
        self.0.get(line).map(|info| info.kind)
    }
}

/// Whether `line` is a comment on a line of its own, outside every block scalar.
pub(crate) fn whole_line_comment(
    source: Analysis<'_>,
    line: &crate::format::layout::VirtualLine<'_>,
) -> bool {
    is_comment(line)
        && line.tail.is_empty()
        && build_lines(source)[line.origin].kind == LineKind::Comment
}

/// The column `check` wants each source line's whole-line comment at.
pub(crate) struct Wanted {
    columns: Vec<Option<(usize, usize)>>,
    moves: bool,
}

impl Wanted {
    /// `pinned` says which source lines the format directives keep as they are: no
    /// comment follows one of those, or one its rule is disabled for, since whether it
    /// reads as a block scalar's trailing comment turns on text the run rewrites.
    pub(crate) fn new(
        source: Analysis<'_>,
        config: Option<Config>,
        pinned: impl Fn(usize) -> bool,
    ) -> Self {
        let retained = build_lines(source);
        let open = if config.is_some_and(|cfg| cfg.allow_any_open_indent) {
            compute_open_indents(source, retained.len())
        } else {
            Vec::new()
        };
        let mut planner = target::Planner::new(&retained, &open);
        let directives = source.directives();
        let columns = retained
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let held = line.kind.comment()
                    && (pinned(index) || directives.is_disabled(ID, index + 1));
                if held {
                    planner.hold(index);
                }
                let wanted = config
                    .filter(|_| !held)
                    .and_then(|_| planner.line(index, false))
                    .unwrap_or(line.indent);
                (line.kind == LineKind::Comment).then_some((line.indent, wanted))
            })
            .collect();
        Self {
            columns,
            moves: planner.finish(),
        }
    }

    /// The column the comment on source line `line` is found at, and the one it
    /// belongs at.
    pub(crate) fn column(&self, line: usize) -> Option<(usize, usize)> {
        self.columns[line]
    }
}

/// Finishes the whole-line comments the layout left level with the token line after
/// them, else the one before. One in a document the layout refused takes the column
/// `check` wants, one straight after a block scalar stays left of its text, and
/// `config` last aligns what the layout itself left out of place, the comments ending
/// a document included. Returns whether a comment moved.
pub(crate) fn place(
    source: Analysis<'_>,
    config: Option<Config>,
    layout: &mut crate::rules::indentation::Layout<'_>,
    candidates: &mut crate::rules::indentation::Candidates,
    permission: crate::format::layout::Permission<'_>,
    reindents: bool,
) -> bool {
    let retained = build_lines(source);
    let normalises =
        reindents || layout.comments.as_ref().is_some_and(|wanted| wanted.moves);
    let count = layout.lines.len();
    let whole: Vec<Option<isize>> = (0..count)
        .map(|index| layout.comment_column(index))
        .collect();
    let free: Vec<bool> = (0..count)
        .map(|index| layout.free_comment(candidates, index))
        .collect();
    let held = hold(
        source,
        layout,
        candidates,
        permission,
        (&whole, &free, &retained),
    );
    let column = |index: usize| layout.column(index, candidates.deltas[index]);
    let found: Vec<isize> =
        (0..count).map(|index| -column(index).delta_to(0)).collect();
    let mut settled = vec![false; count];
    let mut own = found.clone();
    let lines: Vec<_> = (0..count)
        .map(|index| {
            let line = &layout.lines[index];
            let original = retained[line.origin];
            let start = source.byte_line_starts()[line.origin];
            let kept = matches!(
                original.kind,
                LineKind::ScalarBody | LineKind::ScalarTrailingComment
            ) || line.source_anchor(source.text()).get()
                <= start + original.indent;
            let kind = if kept {
                original.kind
            } else {
                classify_line_kind(line.content())
            };
            let written = column(index).current();
            if !free[index] {
                let indent = usize::try_from(written).unwrap_or(0);
                return LineInfo { indent, kind };
            }
            // No line moves in a document the layout refused, so the comment has none
            // to follow.
            settled[index] =
                candidates.held || layout.frozen(&candidates.refused, line.origin);
            let target = if settled[index] {
                whole[index].unwrap_or(found[index])
            } else {
                written
            };
            own[index] = target.max(0);
            // A comment that gets a line of its own here has no column to keep.
            let indent = if kept || config != Some(Config::default()) {
                usize::try_from(target).unwrap_or(0)
            } else {
                usize::MAX
            };
            LineInfo { indent, kind }
        })
        .collect();
    let mut planner = target::Planner::new(&lines, &[]);
    let mut changed = false;
    for index in 0..count {
        // No comment follows one that cannot move, as in `Wanted`.
        if held[index] || !free[index] && lines[index].kind.comment() {
            planner.hold(index);
            continue;
        }
        // A run that re-indents nothing leaves `check` the only say.
        let aligned = (config == Some(Config::default()))
            .then(|| planner.line(index, false))
            .flatten()
            .filter(|_| !candidates.held);
        if !free[index] {
            continue;
        }
        let target = aligned.map_or(own[index], |column| {
            isize::try_from(column).expect("text fits isize")
        });
        let target = layout
            .limit(candidates, index)
            .filter(|_| !settled[index])
            .map_or(target, |limit| target.min(limit - 1).max(0));
        let line = &mut layout.lines[index];
        let plain = whole[index].is_some()
            && line.bridge.is_none()
            && line.tail.is_empty()
            && !line.body.is_empty();
        let indent = &line.body[..line.body.len() - line.body.trim_start().len()];
        let tabbed = plain && normalises && indent.contains('\t');
        let moves = target != found[index];
        changed |= moves || tabbed;
        candidates.deltas[index] = target - found[index];
        if tabbed || (moves && plain && !indent.contains('\t')) {
            line.body = line.body.trim_start_matches([' ', '\t']);
            line.prefix = usize::try_from(target).unwrap_or(0);
            candidates.deltas[index] = 0;
        }
    }
    if config == Some(Config::default()) {
        align_tails(&retained, layout, candidates, permission);
    }
    changed
}

/// Keeps each comment its rule is disabled for where it is, and says which those are.
fn hold(
    source: Analysis<'_>,
    layout: &crate::rules::indentation::Layout<'_>,
    candidates: &mut crate::rules::indentation::Candidates,
    permission: crate::format::layout::Permission<'_>,
    (whole, free, retained): (&[Option<isize>], &[bool], &[LineInfo]),
) -> Vec<bool> {
    (0..layout.lines.len())
        .map(|index| {
            let line = &layout.lines[index];
            let indent = whole[index].map(|_| retained[line.origin].indent);
            let (start, end) = moved_bytes(source, line, indent);
            let held = free[index]
                && !permission.allows(BytePos::new(start), BytePos::new(end));
            candidates.deltas[index] *= isize::from(!held);
            held
        })
        .collect()
}

/// The source bytes a move of the comment on `line` rewrites: its `indent` where the
/// comment has the whole line, else the point its text starts at.
fn moved_bytes(
    source: Analysis<'_>,
    line: &crate::format::layout::VirtualLine<'_>,
    indent: Option<usize>,
) -> (usize, usize) {
    indent.map_or_else(
        || {
            let anchor = line.source_anchor(source.text()).get();
            (anchor, anchor)
        },
        |indent| {
            let start = source.byte_line_starts()[line.origin];
            (start, start + indent)
        },
    )
}

/// Aligns the comments ending each document with its last content line.
fn align_tails(
    retained: &[LineInfo],
    layout: &crate::rules::indentation::Layout<'_>,
    candidates: &mut crate::rules::indentation::Candidates,
    permission: crate::format::layout::Permission<'_>,
) {
    for tail in &candidates.document_tails {
        let Some(admission) = target::TrailingAdmission::new(
            tail.start,
            input::Projected::new(&layout.lines[..tail.end]),
        ) else {
            continue;
        };
        let columns =
            (0..=tail.start).map(|line| layout.column(line, candidates.deltas[line]));
        let mut planner = target::Trailing::new(
            admission,
            RetainedLines(std::borrow::Cow::Borrowed(retained)),
            columns,
        );
        let first = planner.first();
        for (offset, candidate_delta) in
            candidates.deltas[first..tail.end].iter_mut().enumerate()
        {
            let line = first + offset;
            let column = layout.column(line, *candidate_delta);
            let anchor = column.source_anchor();
            let moved = planner.line(line, column);
            // `place` has put the comments below a held one where they belong.
            if is_comment(&layout.lines[line]) && !permission.allows(anchor, anchor) {
                break;
            }
            if let Some(delta) = moved {
                *candidate_delta = delta;
            }
        }
    }
}

/// Classify every line once, shared by `check` and `fix`. Scalar tokens come from the
/// scanner rather than the parser, as in `comments_scan`, so a parse error degrades less.
fn build_lines(input: Analysis<'_>) -> std::borrow::Cow<'_, [LineInfo]> {
    if let Some(facts) = input.layout_facts() {
        return std::borrow::Cow::Borrowed(&facts.comment_lines);
    }
    let mut lines = line_facts(input);
    let mut headers = block_scalar_chomping::Headers::new(input);
    for (span, kind) in input.tokens().iter(input.text()) {
        headers.push(span, &kind);
        classify_token(&mut lines, span, &kind);
    }
    classify_headers(&mut lines, &headers.finish());
    std::borrow::Cow::Owned(lines)
}

pub(crate) fn line_facts(input: Analysis<'_>) -> Vec<LineInfo> {
    input
        .lines()
        .map(|(idx, line, _)| {
            let indent = leading_whitespace_width(line);
            let kind = if idx == 0 && is_magic_first_line(line) {
                LineKind::MagicFirstLine
            } else {
                classify_line_kind(&line[indent..])
            };
            LineInfo { indent, kind }
        })
        .collect()
}

pub(crate) fn classify_token(
    lines: &mut [LineInfo],
    span: Span,
    kind: &LexicalKind<'_>,
) {
    // A token after a quoted scalar's closing quote, such as a flow `]`, makes its
    // line content again, as yamllint indents by each token's start line. yamllint's
    // tokens exclude comments, so a trailing comment leaves the line a scalar body, as
    // do the zero-width ends that land on the last line of a file with no final break.
    if !matches!(
        kind,
        LexicalKind::Comment { .. } | LexicalKind::BlockEnd | LexicalKind::StreamEnd
    ) && let Some(line) = lines.get_mut(span.start.line() - 1)
        && line.kind == LineKind::ScalarBody
    {
        line.kind = LineKind::Other;
    }
    let LexicalKind::Scalar { style, .. } = kind else {
        return;
    };
    // A block scalar's span starts on its first body line, or at its indicator when it
    // has no body, and runs on to the indentation of the line after its body.
    let block = matches!(style, ScalarStyle::Literal | ScalarStyle::Folded);
    let first = span.start.line() + usize::from(!block);
    let run_on = lines
        .get(span.end.line() - 1)
        .is_some_and(|line| span.end.col() <= line.indent);
    let last = span.end.line() - usize::from(run_on);
    for line in lines.iter_mut().take(last).skip(first - 1) {
        line.kind = LineKind::ScalarBody;
    }
    if let Some(line) = lines.get_mut(last)
        && run_on
        && line.kind == LineKind::Comment
    {
        line.kind = LineKind::ScalarTrailingComment;
    }
}

/// Makes each block scalar's `|` or `>` line content again.
pub(crate) fn classify_headers(lines: &mut [LineInfo], headers: &[Header]) {
    for header in headers {
        lines[header.line - 1].kind = LineKind::Other;
    }
}

/// For each line (1-based `L` -> `result[L - 1]`), the start columns of the block
/// collections enclosing it: the levels `allow-any-open-indent` accepts a comment
/// against. A collection still open at a syntax error encloses every line below its
/// start.
fn compute_open_indents(input: Analysis<'_>, line_count: usize) -> Vec<Vec<usize>> {
    struct Collector<'b> {
        buffer: &'b str,
        /// Open collections: `(start column, is block, start line)`.
        stack: Vec<(usize, bool, usize)>,
        /// Closed block collections: `(column, start line, end line)`.
        intervals: Vec<(usize, usize, usize)>,
    }
    impl SpannedEventReceiver<'_> for Collector<'_> {
        fn on_event(&mut self, event: Event<'_>, span: Span) {
            match event {
                Event::MappingStart(..) | Event::SequenceStart(..) => {
                    // A collection carries a block indentation level only when it is
                    // itself block (starts at a key/`-`, not `{`/`[`) and is not nested
                    // inside a flow collection: flow children such as the implicit
                    // mappings in `[a: 1, b: 2]` start at a key but have no block level.
                    let byte = marker_byte_offset(span.start).get();
                    let parent_is_flow =
                        self.stack.last().is_some_and(|&(_, block, _)| !block);
                    let is_block = !parent_is_flow
                        && !buffer_starts_with_flow_indicator(self.buffer, byte);
                    self.stack
                        .push((span.start.col(), is_block, span.start.line()));
                }
                Event::MappingEnd | Event::SequenceEnd => {
                    if let Some((col, is_block, start_line)) = self.stack.pop()
                        && is_block
                    {
                        self.intervals.push((col, start_line, span.start.line()));
                    }
                }
                _ => {}
            }
        }
    }

    let mut collector = Collector {
        buffer: input.text(),
        stack: Vec::new(),
        intervals: Vec::new(),
    };
    for (event, span) in input.event_iter() {
        collector.on_event(event, span);
    }
    for (col, is_block, start_line) in collector.stack.drain(..) {
        if is_block {
            collector.intervals.push((col, start_line, line_count));
        }
    }

    let mut result = vec![Vec::new(); line_count];
    for (col, start, end) in collector.intervals {
        // Slice directly to the interval's lines (`take().skip()` would re-walk from 0
        // each time, making this O(sum of end lines), quadratic for deep nesting).
        let hi = end.min(line_count);
        let lo = (start - 1).min(hi);
        for entry in &mut result[lo..hi] {
            entry.push(col);
        }
    }
    result
}

fn buffer_starts_with_flow_indicator(buffer: &str, byte: usize) -> bool {
    buffer[byte..].starts_with(['{', '['])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LineInfo {
    indent: usize,
    kind: LineKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineKind {
    Empty,
    Comment,
    /// yamllint reads a comment on the line a block scalar's span runs on to as
    /// trailing that scalar, and never checks it.
    ScalarTrailingComment,
    MagicFirstLine,
    ScalarBody,
    Other,
}

impl LineKind {
    const fn comment(self) -> bool {
        matches!(self, Self::Comment | Self::ScalarTrailingComment)
    }
}

fn classify_line_kind(content: &str) -> LineKind {
    let trimmed = content.trim_start_matches([' ', '\t']);

    if trimmed.is_empty() {
        LineKind::Empty
    } else if trimmed.starts_with('#') {
        LineKind::Comment
    } else {
        LineKind::Other
    }
}

fn compute_prev_content_indents(lines: &[LineInfo]) -> Vec<Option<usize>> {
    let mut result: Vec<Option<usize>> = Vec::with_capacity(lines.len());
    let mut latest: Option<usize> = None;
    for line in lines {
        if line.kind == LineKind::Other {
            latest = Some(line.indent);
        }
        result.push(latest);
    }
    result
}

fn compute_next_content_indents(lines: &[LineInfo]) -> Vec<Option<usize>> {
    let mut result: Vec<Option<usize>> = vec![None; lines.len()];
    let mut upcoming: Option<usize> = None;
    for (idx, line) in lines.iter().enumerate().rev() {
        if line.kind == LineKind::Other {
            upcoming = Some(line.indent);
        }
        result[idx] = upcoming;
    }
    result
}
