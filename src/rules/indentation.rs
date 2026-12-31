//! `indentation`: yamllint's token-driven rule on the parser's scanner. No safe
//! `--fix`; `ryl format` re-indents through [`reindent`], which places each line where
//! the check expects it.

use crate::rules::quoted_strings::{self, LayoutStyle};
use crate::text_version::lexical::Kind as LexicalKind;
use crate::text_version::{Analysis, TextVersion};
use std::borrow::Cow;

use crate::config::YamlLintConfig;
use crate::rules::support::span_utils::marker_byte_offset;
pub(crate) use crate::rules::support::token_spacing::IndentationGap as Gap;
use crate::rules::support::token_spacing::{GapRequest, Indicator};

mod input;
mod projected;
mod rewrite;
mod settlement;
mod shape;

pub(crate) use rewrite::reindent_scoped;
pub(crate) use rewrite::reindent_with_analysis;
pub(crate) use rewrite::{Candidates, Layout, Targets};
pub use rewrite::{Cause, Refusal, Reindented, fix, reindent};
pub(crate) use rewrite::{CollectionFeasibility, CollectionGeometry, LineGeometry};

pub const ID: &str = "indentation";

#[derive(Clone, Copy)]
pub(crate) struct RetainedColumn(usize);

pub(crate) struct RetainedLine(usize);

impl RetainedLine {
    pub(crate) const fn from_position(line: usize) -> Self {
        Self(line)
    }
    pub(crate) const fn same_as(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

pub(crate) struct Column {
    origin: usize,
    anchor: crate::rules::support::span_utils::BytePos,
    retained: isize,
    current: isize,
}

impl Column {
    pub(crate) const fn source_anchor(
        &self,
    ) -> crate::rules::support::span_utils::BytePos {
        self.anchor
    }

    pub(crate) const fn origin(&self) -> usize {
        self.origin
    }

    pub(crate) const fn current(&self) -> isize {
        self.current
    }

    pub(crate) const fn delta_to(self, column: isize) -> isize {
        column - self.retained
    }
}

impl RetainedColumn {
    pub(crate) const fn from_position(column: usize) -> Self {
        Self(column)
    }

    pub(crate) const fn characters(self) -> usize {
        self.0
    }

    pub(crate) fn from_marker(marker: ryl_yaml_parser::Marker) -> Self {
        Self(marker.col())
    }

    pub(crate) const fn at_zero(self) -> bool {
        self.0 == 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    spaces: SpacesSetting,
    indent_sequences: IndentSequencesSetting,
    check_multi_line_strings: bool,
    /// Where [`reindent`] puts a block mapping in a block sequence; `None` leaves it.
    dash_on_own_line: Option<bool>,
    drops_blank_lines: bool,
    require_consistent: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpacesSetting {
    Fixed(usize),
    Consistent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndentSequencesSetting {
    True,
    False,
    Whatever,
    Consistent,
}

impl Config {
    #[must_use]
    pub fn resolve(cfg: &YamlLintConfig) -> Self {
        let shared = cfg
            .indent_width()
            .map_or(SpacesSetting::Consistent, |width| {
                SpacesSetting::Fixed(usize::from(width.get()))
            });
        let spaces = cfg.rule_option(ID, "spaces").map_or(shared, |node| {
            node.as_integer()
                .map_or(SpacesSetting::Consistent, |value| {
                    let non_negative = value.max(0);
                    let fixed = usize::try_from(non_negative).unwrap_or(usize::MAX);
                    SpacesSetting::Fixed(fixed)
                })
        });

        let indent_sequences = cfg.rule_option(ID, "indent-sequences").map_or(
            IndentSequencesSetting::True,
            |node| {
                if let Some(choice) = node.as_str() {
                    return if choice == "whatever" {
                        IndentSequencesSetting::Whatever
                    } else {
                        IndentSequencesSetting::Consistent
                    };
                }

                if node.as_bool() == Some(false) {
                    IndentSequencesSetting::False
                } else {
                    IndentSequencesSetting::True
                }
            },
        );

        let check_multi_line_strings = cfg
            .rule_option(ID, "check-multi-line-strings")
            .and_then(crate::yaml_dom::YamlOwned::as_bool)
            .unwrap_or(false);

        Self {
            spaces,
            indent_sequences,
            check_multi_line_strings,
            dash_on_own_line: None,
            drops_blank_lines: false,
            require_consistent: false,
        }
    }

    #[must_use]
    pub const fn new(
        spaces: SpacesSetting,
        indent_sequences: IndentSequencesSetting,
        check_multi_line_strings: bool,
    ) -> Self {
        Self {
            spaces,
            indent_sequences,
            check_multi_line_strings,
            dash_on_own_line: None,
            drops_blank_lines: false,
            require_consistent: false,
        }
    }

    #[must_use]
    pub const fn with_dash_on_own_line(mut self, value: bool) -> Self {
        self.dash_on_own_line = Some(value);
        self
    }

    /// Leaves dash lines and blank lines as they are, so the line count holds.
    pub(crate) const fn keeping_every_line(mut self) -> Self {
        self.dash_on_own_line = None;
        self.drops_blank_lines = false;
        self
    }

    pub(crate) const fn dropping_blank_lines(mut self, value: bool) -> Self {
        self.drops_blank_lines = value;
        self
    }

    pub(crate) const fn with_consistent_spaces(mut self) -> Self {
        self.spaces = SpacesSetting::Consistent;
        self
    }

    pub(crate) const fn requiring_consistent(mut self) -> Self {
        self.require_consistent = true;
        self
    }

    pub(crate) const fn requires_consistency(self) -> bool {
        self.require_consistent
    }

    /// Whether a file indented uniformly by `width` spaces satisfies `spaces`.
    #[must_use]
    pub fn admits_width(&self, width: u8) -> bool {
        match self.spaces {
            SpacesSetting::Consistent => true,
            SpacesSetting::Fixed(spaces) => spaces == usize::from(width),
        }
    }
}

#[must_use]
pub fn check(buffer: &str, cfg: &Config) -> Vec<Violation> {
    check_with_analysis(TextVersion::new(buffer).analysis(), cfg)
}

pub(crate) fn check_with_analysis(input: Analysis<'_>, cfg: &Config) -> Vec<Violation> {
    let line_starts = normalized_line_starts(input);
    let mut analyzer = Analyzer::new(
        input::Initial::new(input.text(), &line_starts),
        cfg,
        Mode::Check,
    );
    analyzer.run(normalized_tokens(input, &line_starts));
    analyzer.diagnostics
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Check,
    /// Record each line's shift to where the check expects it, and expect what follows
    /// from the shifted columns.
    Target,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    StreamBoundary,
    BlockMappingStart,
    BlockSequenceStart,
    BlockEnd,
    BlockEntry,
    FlowEntry,
    FlowMappingStart,
    FlowMappingEnd,
    FlowSequenceStart,
    FlowSequenceEnd,
    Key { explicit: bool },
    Value,
    Property,
    Scalar { style: LayoutStyle, empty: bool },
    Marker,
    Other,
}

impl Kind {
    fn closes_property_value(self) -> bool {
        matches!(
            self,
            Self::Key { .. }
                | Self::Value
                | Self::BlockEnd
                | Self::FlowMappingEnd
                | Self::FlowSequenceEnd
                | Self::FlowEntry
        )
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Token {
    kind: Kind,
    start: usize,
    end: usize,
    line: usize,
    column: usize,
    end_line: usize,
    end_column: usize,
}

impl Token {
    fn restyle(&mut self, styles: &mut quoted_strings::StyleCursor<'_>) {
        if let Kind::Scalar { style, .. } = &mut self.kind
            && let Some(selected) = styles.layout_at(self.start)
        {
            *style = selected;
        }
    }

    fn is(self, kinds: &[Kind]) -> bool {
        kinds.contains(&self.kind)
    }
}

pub(crate) fn block_collection_headers(input: Analysis<'_>) -> Vec<usize> {
    use ryl_yaml_parser::{Event, StructureStyle};
    let starts = normalized_line_starts(input);
    let mut tokens = normalized_tokens(input, &starts);
    let mut headers = Vec::new();
    let mut parents: Vec<(bool, bool)> = Vec::new();
    for (event, _) in input.event_iter() {
        if event.is_node()
            && let Some((true, first)) = parents.last_mut()
        {
            if *first {
                *first = false;
            } else {
                tokens
                    .find(|token| token.kind == Kind::BlockEntry)
                    .expect("each block sequence child has an entry");
            }
        }
        match event {
            Event::MappingStart(style, ..) | Event::SequenceStart(style, ..) => {
                let sequence = matches!(event, Event::SequenceStart(..));
                let block = style == StructureStyle::Block;
                if block {
                    let token = tokens
                        .find(|token| {
                            matches!(
                                (sequence, token.kind),
                                (false, Kind::BlockMappingStart)
                                    | (
                                        true,
                                        Kind::BlockSequenceStart | Kind::BlockEntry
                                    )
                            )
                        })
                        .expect("each block collection has an opening token");
                    let at = if token.kind == Kind::BlockSequenceStart {
                        tokens
                            .find(|token| token.kind == Kind::BlockEntry)
                            .expect("a block sequence has a first entry")
                            .start
                    } else {
                        token.start
                    };
                    headers.push(at);
                }
                parents.push((block && sequence, true));
            }
            Event::MappingEnd | Event::SequenceEnd => {
                parents.pop().expect("each collection end has a start");
            }
            _ => {}
        }
    }
    headers
}

pub(crate) fn normalized_line_starts(input: Analysis<'_>) -> Cow<'_, [usize]> {
    let text = input.text();
    if !text.contains('\u{feff}') {
        return Cow::Borrowed(input.byte_line_starts());
    }
    let mut starts = input.byte_line_starts().to_vec();
    for (span, _) in input.tokens().iter(input.text()) {
        for marker in [span.start, span.end] {
            align_line_start(text, &mut starts[marker.line() - 1], marker);
        }
    }
    for header in input.headers() {
        skip_prefix_bom(text, &mut starts[header.line - 1]);
    }
    Cow::Owned(starts)
}

pub(crate) fn normalized_tokens<'a>(
    input: Analysis<'a>,
    line_starts: &'a [usize],
) -> impl Iterator<Item = Token> {
    normalized_tokens_from(input.text(), line_starts, input.tokens().iter(input.text()))
}

pub(crate) fn normalized_tokens_from<
    'a,
    K: std::borrow::Borrow<LexicalKind<'a>> + 'a,
>(
    text: &'a str,
    line_starts: &'a [usize],
    tokens: impl Iterator<Item = (ryl_yaml_parser::Span, K)> + 'a,
) -> impl Iterator<Item = Token> + 'a {
    crate::format::layout::stats::count(
        crate::format::layout::stats::Counter::Normalize,
    );
    let mut normalizer = Normalizer {
        text,
        line_starts,
        previous: None,
    };
    tokens.filter_map(move |(span, token_type)| {
        normalizer.token(span, token_type.borrow())
    })
}

struct Normalizer<'a> {
    text: &'a str,
    line_starts: &'a [usize],
    previous: Option<Token>,
}

impl Normalizer<'_> {
    fn token(
        &mut self,
        span: ryl_yaml_parser::Span,
        token_type: &LexicalKind<'_>,
    ) -> Option<Token> {
        let (text, line_starts) = (self.text, self.line_starts);
        let (mut start, mut end) = (
            marker_byte_offset(span.start).get(),
            marker_byte_offset(span.end).get(),
        );
        let (mut line, mut end_line) = (span.start.line() - 1, span.end.line() - 1);
        let (mut column, mut end_column) = (span.start.col(), span.end.col());
        let kind = match token_type {
            LexicalKind::Comment { .. } => {
                return None;
            }
            LexicalKind::FlowMappingStart | LexicalKind::FlowMappingEnd
                if start == end =>
            {
                return None;
            }
            LexicalKind::StreamStart | LexicalKind::StreamEnd => Kind::StreamBoundary,
            LexicalKind::BlockMappingStart => Kind::BlockMappingStart,
            LexicalKind::BlockSequenceStart => Kind::BlockSequenceStart,
            LexicalKind::BlockEnd => Kind::BlockEnd,
            LexicalKind::BlockEntry => {
                // the parser marks an entry past the dash's trailing blanks and
                // comment.
                (start, column) = match self.previous.as_ref() {
                    Some(prev) if prev.kind == Kind::BlockSequenceStart => {
                        (prev.start, prev.column)
                    }
                    _ => {
                        let line_start = line_starts[line];
                        let indent = count_spaces(text, line_start);
                        (line_start + indent, indent)
                    }
                };
                line = line_starts.partition_point(|&offset| offset <= start) - 1;
                end = start + 1;
                end_line = line;
                end_column = column + 1;
                Kind::BlockEntry
            }
            LexicalKind::FlowMappingStart => Kind::FlowMappingStart,
            LexicalKind::FlowMappingEnd => Kind::FlowMappingEnd,
            LexicalKind::FlowSequenceStart => Kind::FlowSequenceStart,
            LexicalKind::FlowSequenceEnd => Kind::FlowSequenceEnd,
            LexicalKind::Key => Kind::Key {
                explicit: char_at(text, start) == Some('?')
                    && char_at(text, start + 1)
                        .is_none_or(|ch| matches!(ch, ' ' | '\t') || is_break(ch)),
            },
            LexicalKind::Value => Kind::Value,
            LexicalKind::DocumentStart | LexicalKind::DocumentEnd => Kind::Marker,
            LexicalKind::Anchor | LexicalKind::Tag => Kind::Property,
            LexicalKind::Scalar { style, empty } => {
                let style = quoted_strings::LayoutStyle::retained(*style);
                if style.is_block() {
                    // the parser starts a block scalar at its content, PyYAML at
                    // `|`/`>`.
                    let from = self.previous.as_ref().map_or(0, |prev| prev.end);
                    start =
                        crate::rules::support::line_syntax::block_indicator(text, from)
                            .unwrap_or(start);
                    line = line_starts.partition_point(|&offset| offset <= start) - 1;
                    column = text[line_starts[line]..start].chars().count();
                    let end_line_start = line_starts[end_line];
                    let trailing = end - end_line_start;
                    if count_spaces(text, end_line_start) >= trailing
                        && trailing <= span.start.col()
                    {
                        end = end_line_start;
                        end_column = 0;
                    }
                }
                Kind::Scalar {
                    style,
                    empty: *empty && start == end,
                }
            }
            LexicalKind::FlowEntry => Kind::FlowEntry,
            _ => Kind::Other,
        };
        let token = Token {
            kind,
            start,
            end,
            line,
            column,
            end_line,
            end_column,
        };
        self.previous = Some(token);
        Some(token)
    }
}

fn align_line_start(
    text: &str,
    line_start: &mut usize,
    marker: ryl_yaml_parser::Marker,
) {
    if text[*line_start..].starts_with('\u{feff}')
        && text[*line_start..marker_byte_offset(marker).get()]
            .chars()
            .count()
            > marker.col()
    {
        skip_prefix_bom(text, line_start);
    }
}

fn skip_prefix_bom(text: &str, start: &mut usize) {
    if text[*start..].starts_with('\u{feff}') {
        *start += '\u{feff}'.len_utf8();
    }
}

fn char_at(text: &str, idx: usize) -> Option<char> {
    text.get(idx..).and_then(|tail| tail.chars().next())
}

fn count_spaces(text: &str, from: usize) -> usize {
    text.as_bytes()[from.min(text.len())..]
        .iter()
        .take_while(|&&ch| ch == b' ')
        .count()
}

const fn is_break(ch: char) -> bool {
    matches!(ch, '\n' | '\r')
}

fn to_isize(value: usize) -> isize {
    isize::try_from(value).unwrap_or(isize::MAX)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParentKind {
    Root,
    BlockMapping,
    FlowMapping,
    BlockSequence,
    FlowSequence,
    BlockEntry,
    Key,
    Value,
}

#[derive(Debug, Clone, Copy)]
struct Parent {
    kind: ParentKind,
    indent: isize,
    line_indent: isize,
    explicit_key: bool,
    value_separator: bool,
    implicit_block_seq: bool,
    origin: usize,
}

impl Parent {
    const fn new(kind: ParentKind, indent: isize) -> Self {
        Self {
            kind,
            indent,
            line_indent: indent,
            explicit_key: false,
            value_separator: false,
            implicit_block_seq: false,
            origin: 0,
        }
    }
}

struct UnexpectedToken;

/// The file's `width`, set by `line`, the first that is indented.
#[derive(Clone, Copy)]
pub(crate) struct InferredWidth {
    pub(crate) line: usize,
    pub(crate) width: usize,
}

struct Analyzer<'a> {
    initial: input::Initial<'a>,
    format_constraints: Option<&'a crate::directives::Directives>,
    check_multi_line_strings: bool,
    stack: Vec<Parent>,
    cur_line: usize,
    cur_line_indent: isize,
    spaces: Option<isize>,
    /// Whether `check` is still to infer the file's width from the target layout.
    infers_width: bool,
    inferred: Option<InferredWidth>,
    indent_sequences: IndentSequencesSetting,
    diagnostics: Vec<Violation>,
    mode: Mode,
    shifts: Vec<Option<Shift>>,
    scalar_owners: Option<Vec<(usize, usize)>>,
    block_tails: Vec<BlockTail>,
    gaps: Vec<Gap>,
    /// Whether the last value pushed starts with an anchor and a tag on one line, so
    /// its indent waits for the second of them to show where its body starts.
    paired: bool,
}

/// The line after a block scalar whose body ends before it, with the body's shift and
/// its content column, or the least it can be for an empty body.
pub(crate) type BlockTail = (usize, isize, isize);

#[derive(Debug, Clone, Copy)]
enum Shift {
    /// A line led by a token found at `found`.
    Token { found: isize, delta: isize },
    /// A line inside a multi-line scalar.
    Carried(isize),
    /// A document marker's line, which no comment aligns with, since the markers pass
    /// adds and removes them after comments settle.
    Marker(isize),
}

impl Shift {
    const fn delta(self) -> isize {
        match self {
            Self::Token { delta, .. } | Self::Carried(delta) | Self::Marker(delta) => {
                delta
            }
        }
    }
}

impl<'a> Analyzer<'a> {
    fn new(initial: input::Initial<'a>, cfg: &Config, mode: Mode) -> Self {
        Self {
            initial,
            format_constraints: None,
            check_multi_line_strings: cfg.check_multi_line_strings,
            stack: vec![Parent::new(ParentKind::Root, 0)],
            cur_line: 0,
            cur_line_indent: 0,
            spaces: match cfg.spaces {
                SpacesSetting::Fixed(value) => Some(to_isize(value)),
                SpacesSetting::Consistent => None,
            },
            infers_width: cfg.require_consistent,
            inferred: None,
            indent_sequences: cfg.indent_sequences,
            diagnostics: Vec::new(),
            mode,
            shifts: if mode == Mode::Target {
                vec![None; initial.len()]
            } else {
                Vec::new()
            },
            scalar_owners: None,
            block_tails: Vec::new(),
            gaps: Vec::new(),
            paired: false,
        }
    }

    fn delta(&self, line: usize) -> isize {
        self.shifts
            .get(line)
            .copied()
            .flatten()
            .map_or(0, Shift::delta)
    }

    fn column(&self, token: &Token) -> isize {
        let first = self.gaps.partition_point(|gap| gap.line() < token.line);
        let closed: usize = self.gaps[first..]
            .iter()
            .take_while(|gap| gap.line() == token.line)
            .filter(|gap| gap.column() < token.column)
            .map(|gap| gap.removed())
            .sum();
        to_isize(token.column) + self.delta(token.line) - to_isize(closed)
    }

    fn gap_request(&self, token: &Token, next: Option<&Token>) -> Option<GapRequest> {
        let indicator = match token.kind {
            Kind::BlockEntry => Indicator::Dash,
            Kind::Key { explicit: true } => Indicator::Question,
            Kind::Value if token.line + 1 > self.cur_line => Indicator::Colon,
            _ => return None,
        };
        let next =
            next.filter(|next| next.line == token.line && next.kind != Kind::BlockEnd)?;
        GapRequest::new(
            indicator,
            token.line,
            token.column,
            next.column - token.column - 1,
        )
    }

    fn run(&mut self, mut tokens: impl Iterator<Item = Token>) {
        self.run_with(&mut tokens, |_, _, _, _| {});
    }

    fn run_with(
        &mut self,
        mut tokens: impl Iterator<Item = Token>,
        mut observe: impl FnMut(&Token, Option<&Token>, Option<&Token>, Option<&Token>),
    ) {
        walk(&mut tokens, |token, previous, next, after| {
            observe(token, previous, next, after);
            self.advance(token, previous, next, after, None);
        });
    }

    fn advance(
        &mut self,
        token: &Token,
        prev: Option<&Token>,
        next: Option<&Token>,
        after: Option<&Token>,
        gap: Option<Gap>,
    ) {
        if self.step(token, prev, next, after, gap).is_err() {
            self.push(
                token.line + 1,
                token.column,
                "cannot infer indentation: unexpected token".to_string(),
            );
        }
    }

    fn block_parent(&self) -> Option<&Parent> {
        self.stack.iter().rev().find(|parent| {
            matches!(
                parent.kind,
                ParentKind::BlockMapping | ParentKind::BlockSequence
            )
        })
    }

    fn top(&self) -> Parent {
        self.stack[self.stack.len() - 1]
    }

    fn below_top(&self) -> Parent {
        self.stack[self.stack.len() - 2]
    }

    /// The indent one width past `base` for the line `measured` leads, found at
    /// `found`. A file with no width yet takes it from this line, unless `format` may
    /// not move the line: a pinned line is not the file's choice of width.
    fn detect_indent(&mut self, base: isize, found: isize, measured: &Token) -> isize {
        let width = match self.spaces.filter(|&width| width > 0) {
            Some(width) => width,
            None if self.format_constraints.is_some_and(|permissions| {
                permissions.pins_format_header(measured.start)
            }) =>
            {
                return found;
            }
            None => found - base,
        };
        self.spaces = Some(width);
        if std::mem::take(&mut self.infers_width) {
            self.inferred = Some(InferredWidth {
                line: measured.line,
                width: usize::try_from(width).unwrap_or(0),
            });
        }
        base.saturating_add(width)
    }

    /// Runs `detect` where `check` reads no width from the indentation.
    fn uninferred(&mut self, detect: impl FnOnce(&mut Self) -> isize) -> isize {
        let inferred = (self.infers_width, self.inferred);
        let indent = detect(self);
        (self.infers_width, self.inferred) = inferred;
        indent
    }

    fn detect_flow_indent(&mut self, found: isize, next: &Token) -> isize {
        let infers = self.infers_width;
        let line = self.cur_line_indent;
        let indent = self.detect_indent(line, found, next);
        let Some(block) = self
            .block_parent()
            .map(|parent| parent.indent)
            .filter(|&block| indent <= block)
        else {
            return indent;
        };
        let indent = self.detect_indent(block, found, next);
        if infers {
            self.spaces = Some(indent - line);
            self.inferred = Some(InferredWidth {
                line: next.line,
                width: usize::try_from(indent - line).expect("deeper than its line"),
            });
        }
        indent
    }

    fn step(
        &mut self,
        token: &Token,
        prev: Option<&Token>,
        next: Option<&Token>,
        nextnext: Option<&Token>,
        gap: Option<Gap>,
    ) -> Result<(), UnexpectedToken> {
        let visible = !matches!(
            token.kind,
            Kind::StreamBoundary | Kind::BlockEnd | Kind::Scalar { empty: true, .. }
        );
        let first_in_line = visible && token.line + 1 > self.cur_line;
        let found = to_isize(token.column);
        if first_in_line && self.mode == Mode::Target {
            let expected = self.expected(token, found);
            let delta = expected - found;
            self.shifts[token.line] = Some(if token.kind == Kind::Marker {
                Shift::Marker(delta)
            } else {
                Shift::Token { found, delta }
            });
        }
        if let Some(gap) = gap {
            self.gaps.push(gap);
        }
        if first_in_line && self.mode != Mode::Target {
            let expected = self.expected(token, found);
            if found != expected {
                let message = if expected < 0 {
                    format!("wrong indentation: expected at least {}", found + 1)
                } else {
                    wrong_indent_message(expected, found)
                };
                self.push(token.line + 1, token.column, message);
            }
        }
        if let Kind::Scalar { style, .. } = token.kind {
            if self.check_multi_line_strings {
                self.check_scalar(token, style);
            }
            if self.mode == Mode::Target {
                self.carry_scalar_lines(token, style);
                self.record_scalar_owner(token);
            }
        }
        if visible {
            let trailing = if matches!(token.kind, Kind::Scalar { .. }) {
                self.initial.scalar(token).trailing_breaks()
            } else {
                0
            };
            self.cur_line = token.end_line + 1 - trailing;
            if first_in_line {
                self.cur_line_indent = self.column(token);
            }
        }
        self.update_stack(token, prev, next, nextnext)?;
        self.unwind(token, next)
    }

    fn record_scalar_owner(&mut self, token: &Token) {
        let column = self.block_parent().map_or(0, |parent| parent.indent);
        if let Some(owners) = &mut self.scalar_owners {
            owners.push((token.start, usize::try_from(column).unwrap_or(0)));
        }
    }

    fn expected(&mut self, token: &Token, found: isize) -> isize {
        if self
            .format_constraints
            .is_some_and(|permissions| permissions.pins_format_header(token.start))
            && self.initial.source_leading(token.start)
        {
            return found;
        }
        let top = self.top();
        match token.kind {
            Kind::FlowMappingEnd | Kind::FlowSequenceEnd => top.line_indent.max(
                self.block_parent()
                    .map_or(0, |parent| parent.indent.saturating_add(1)),
            ),
            Kind::Value => top.indent,
            _ if top.kind == ParentKind::Key && top.explicit_key => {
                self.detect_indent(top.indent, found, token)
            }
            _ => top.indent,
        }
    }

    fn update_stack(
        &mut self,
        token: &Token,
        prev: Option<&Token>,
        next: Option<&Token>,
        nextnext: Option<&Token>,
    ) -> Result<(), UnexpectedToken> {
        let column = self.column(token);
        let Some(next) = next else {
            return Ok(());
        };
        let next_column = self.column(next);
        match token.kind {
            Kind::BlockMappingStart | Kind::BlockSequenceStart => {
                let kind = if token.kind == Kind::BlockMappingStart {
                    ParentKind::BlockMapping
                } else {
                    ParentKind::BlockSequence
                };
                self.stack.push(Parent {
                    origin: token.start,
                    ..Parent::new(kind, column)
                });
            }
            Kind::FlowMappingStart | Kind::FlowSequenceStart => {
                // `check` measures a closer from its own line, so its depth sets no width.
                let closes = next.is(&[Kind::FlowMappingEnd, Kind::FlowSequenceEnd])
                    && next_column > self.cur_line_indent;
                let indent = if closes || next.line == token.line {
                    next_column
                } else {
                    self.detect_flow_indent(next_column, next)
                };
                let kind = if token.kind == Kind::FlowMappingStart {
                    ParentKind::FlowMapping
                } else {
                    ParentKind::FlowSequence
                };
                self.stack.push(Parent {
                    line_indent: self.cur_line_indent,
                    ..Parent::new(kind, indent)
                });
            }
            Kind::BlockEntry => {
                if self.top().kind != ParentKind::BlockSequence {
                    self.stack.push(Parent {
                        implicit_block_seq: true,
                        origin: token.start,
                        ..Parent::new(ParentKind::BlockSequence, column)
                    });
                }
                // An entry's content sits deeper than its `-`, so anything else is a sibling
                // or the end of the sequence.
                let empty = next.kind == Kind::BlockEnd
                    || (next.line != token.end_line && next.column <= token.column);
                if !empty {
                    let indent = if next.line == token.end_line {
                        next_column
                    } else {
                        self.detect_indent(column, next_column, next)
                    };
                    self.stack.push(Parent::new(ParentKind::BlockEntry, indent));
                } else if next.kind != Kind::BlockEntry && self.top().implicit_block_seq
                {
                    self.stack.pop();
                }
            }
            Kind::Key { explicit } => {
                self.stack.push(Parent {
                    explicit_key: explicit,
                    ..Parent::new(ParentKind::Key, self.top().indent)
                });
            }
            Kind::Value => self.push_value(token, next, nextnext)?,
            Kind::Property => self.settle_paired(token, prev, next),
            _ => {}
        }
        Ok(())
    }

    fn push_value(
        &mut self,
        separator: &Token,
        next: &Token,
        nextnext: Option<&Token>,
    ) -> Result<(), UnexpectedToken> {
        if matches!(
            self.top().kind,
            ParentKind::BlockMapping
                | ParentKind::FlowMapping
                | ParentKind::FlowSequence
        ) {
            self.stack
                .push(Parent::new(ParentKind::Key, self.top().indent));
        }
        let key = self.top();
        if key.kind != ParentKind::Key {
            return Err(UnexpectedToken);
        }
        self.stack
            .last_mut()
            .expect("the key parent exists")
            .value_separator = true;
        let header_line = separator.line;
        let next = match nextnext {
            Some(after)
                if next.kind == Kind::Property
                    && next.line == header_line
                    && next.line < after.line =>
            {
                after
            }
            _ => next,
        };
        if next.kind.closes_property_value() {
            return Ok(());
        }
        let indent = self.value_indent(key, next, next.line == header_line);
        self.stack.push(Parent::new(ParentKind::Value, indent));
        self.paired = next.kind == Kind::Property
            && nextnext.is_some_and(|after| {
                after.kind == Kind::Property && after.line == next.line
            });
        Ok(())
    }

    /// The indent of `key`'s value, whose first token is `next`.
    fn value_indent(&mut self, key: Parent, next: &Token, same_line: bool) -> isize {
        let next_column = self.column(next);
        // `check` never reports a same-line value, so one must not set the width.
        let unsettled = self.spaces.is_none_or(|width| width <= 0);
        if same_line && (unsettled || !key.explicit_key) {
            next_column
        } else if !key.explicit_key
            && next.is(&[Kind::BlockSequenceStart, Kind::BlockEntry])
        {
            self.sequence_value_indent(key.indent, next_column, next)
        } else if same_line {
            self.uninferred(|analyzer| {
                analyzer.detect_indent(key.indent, next_column, next)
            })
        } else {
            self.detect_indent(key.indent, next_column, next)
        }
    }

    /// Indents a value led by an anchor and a tag from its key, as a lone one is, once
    /// the second shows its body starts on a later line.
    fn settle_paired(&mut self, token: &Token, prev: Option<&Token>, next: &Token) {
        if !(self.paired && prev.is_some_and(|prev| prev.kind == Kind::Property)) {
            return;
        }
        self.paired = false;
        if next.line > token.line && !next.kind.closes_property_value() {
            let key = self.below_top();
            let indent = self.value_indent(key, next, false);
            let value = self
                .stack
                .last_mut()
                .expect("a paired value is on the stack");
            value.indent = indent;
            value.line_indent = indent;
        }
    }

    fn sequence_value_indent(
        &mut self,
        key_indent: isize,
        next_column: isize,
        next: &Token,
    ) -> isize {
        let flush = next_column == key_indent;
        match self.indent_sequences {
            IndentSequencesSetting::False => key_indent,
            IndentSequencesSetting::True if self.spaces.is_none() && flush => -1,
            IndentSequencesSetting::True => {
                self.detect_indent(key_indent, next_column, next)
            }
            setting => {
                if setting == IndentSequencesSetting::Consistent {
                    self.indent_sequences = if flush {
                        IndentSequencesSetting::False
                    } else {
                        IndentSequencesSetting::True
                    };
                }
                if flush {
                    key_indent
                } else {
                    self.detect_indent(key_indent, next_column, next)
                }
            }
        }
    }

    fn unwind(
        &mut self,
        token: &Token,
        next: Option<&Token>,
    ) -> Result<(), UnexpectedToken> {
        let next_is = |kinds: &[Kind]| next.is_some_and(|next| next.is(kinds));
        let mut consumed = false;
        loop {
            let top = self.top();
            let pop = match top.kind {
                ParentKind::FlowSequence => {
                    !consumed && token.kind == Kind::FlowSequenceEnd
                }
                ParentKind::FlowMapping => {
                    !consumed && token.kind == Kind::FlowMappingEnd
                }
                ParentKind::BlockMapping | ParentKind::BlockSequence => {
                    !consumed && token.kind == Kind::BlockEnd && !top.implicit_block_seq
                }
                ParentKind::BlockEntry => {
                    if token.kind != Kind::BlockEntry
                        && (token.kind != Kind::Property
                            || next
                                .is_some_and(|next| next.kind.closes_property_value()))
                        && self.below_top().implicit_block_seq
                        && !next_is(&[Kind::BlockEntry])
                    {
                        self.stack.pop();
                        true
                    } else {
                        next_is(&[Kind::BlockEntry, Kind::BlockEnd])
                    }
                }
                ParentKind::Value => {
                    // An empty value with properties has no scalar token to close its frame.
                    if token.kind == Kind::Value
                        || token.kind == Kind::Property
                            && !next
                                .is_some_and(|next| next.kind.closes_property_value())
                    {
                        false
                    } else {
                        self.stack.pop();
                        true
                    }
                }
                ParentKind::Key => next.is_some_and(|next| {
                    next.kind.closes_property_value()
                        && (next.kind != Kind::Value || top.value_separator)
                }),
                ParentKind::Root => false,
            };
            if !pop {
                return Ok(());
            }
            consumed |= matches!(
                top.kind,
                ParentKind::FlowSequence
                    | ParentKind::FlowMapping
                    | ParentKind::BlockMapping
                    | ParentKind::BlockSequence
            );
            self.stack.pop();
        }
    }

    /// Moves a scalar's later lines: a block body to where [`Self::check_scalar`] expects
    /// it, or with the collection it is indented against where an indentation indicator
    /// fixes its column, and a continuation with the line it starts on.
    fn carry_scalar_lines(&mut self, token: &Token, style: LayoutStyle) {
        let block = style.is_block();
        let last = last_line(token);
        if !block && last <= token.line {
            return;
        }
        let (initial, constraints) = (self.initial, self.format_constraints);
        let held = |line| {
            constraints.zip(initial.origin(line)).is_some_and(
                |(permissions, origin)| permissions.is_format_disabled(origin + 1),
            )
        };
        let fixed = (token.line..=last).any(held);
        let indicator = block
            .then(|| self.initial.scalar(token).indentation_indicator())
            .flatten();
        let delta = if fixed {
            0
        } else if !block {
            self.refuse_quoted_structure(token);
            let quoted = self.initial.quoted(token);
            // A continuation follows its token, but one deeper than its collection stays so,
            // and a quoted one becomes so.
            let carried = self.column(token) - to_isize(token.column);
            let (indent, collection) = self.block_parent().map_or((-1, -1), |parent| {
                (parent.indent, self.initial.block_column(parent.origin))
            });
            (token.line + 1..=last)
                .filter_map(|line| self.initial.continuation_indent(line))
                .map(to_isize)
                .filter(|&column| quoted || column > collection)
                .map(|column| indent + 1 - column)
                .fold(carried, isize::max)
        } else if let Some((_, indent)) = self.body_indents(token).next()
            && indicator.is_none()
        {
            let found = to_isize(indent);
            let parent = self.block_parent().map_or(-1, |parent| parent.indent);
            if held(last + 1) && found > parent {
                0
            } else {
                self.uninferred(|analyzer| {
                    analyzer.expected_scalar_indent(token, style, found)
                }) - found
            }
        } else {
            self.block_parent().map_or(0, |parent| {
                parent.indent - self.initial.block_column(parent.origin)
            })
        };
        if block && token.end_column == 0 {
            let parent = self
                .block_parent()
                .map_or(-1, |parent| self.initial.block_column(parent.origin));
            let content = match (indicator, self.body_indents(token).next()) {
                (None, Some((_, indent))) => to_isize(indent),
                (indicator, _) => parent + indicator.unwrap_or(1),
            };
            self.block_tails.push((token.end_line, delta, content));
        }
        let carried = token.line + 1..=last;
        if !carried.is_empty() {
            self.shifts[carried].fill(Some(Shift::Carried(delta)));
        }
        if block
            && self.initial.projected_len() == last + 2
            && self.initial.empty_tail(last + 1)
        {
            // Keep one space so a keep-chomped scalar retains its unterminated last line.
            let delta = delta.max(1 - to_isize(self.initial.prefix(last + 1)));
            self.shifts[last + 1] = Some(Shift::Carried(delta));
        }
    }

    /// Refuses a quoted scalar with an under-indented line that may not belong to it, as a
    /// missing quote may have swallowed it.
    fn refuse_quoted_structure(&mut self, token: &Token) {
        let Some(parent) = self
            .block_parent()
            .map(|parent| self.initial.block_column(parent.origin))
            .filter(|_| self.initial.quoted(token))
        else {
            return;
        };
        for line in token.line + 1..=last_line(token) {
            if let Some(indent) = self.initial.continuation_indent(line)
                && to_isize(indent) <= parent
                && self.initial.may_be_structure(token, line, indent)
            {
                self.push(line + 1, indent, "quoted line may be structure".into());
            }
        }
    }

    /// Each later line of `token` that is not blank, with its indent.
    fn body_indents(
        &self,
        token: &Token,
    ) -> impl Iterator<Item = (usize, usize)> + use<'a> {
        let initial = self.initial;
        (token.line + 1..=last_line(token)).filter_map(move |line| {
            initial
                .scalar_body_indent(line)
                .map(|indent| (line, indent))
        })
    }

    fn check_scalar(&mut self, token: &Token, style: LayoutStyle) {
        let lines: Vec<(usize, usize)> = self.body_indents(token).collect();
        let Some(&(_, first)) = lines.first() else {
            return;
        };
        let expected = self.expected_scalar_indent(token, style, to_isize(first));
        for (line, indent) in lines {
            let found = to_isize(indent);
            if found != expected {
                self.push(line + 1, indent, wrong_indent_message(expected, found));
            }
        }
    }

    fn expected_scalar_indent(
        &mut self,
        token: &Token,
        style: LayoutStyle,
        found: isize,
    ) -> isize {
        let column = self.column(token);
        let top = self.top();
        match style.inline_content_offset() {
            Some(offset) => column + to_isize(offset),
            None => match top.kind {
                ParentKind::BlockEntry | ParentKind::Key => {
                    self.detect_indent(column, found, token)
                }
                ParentKind::Value if token.line + 1 > self.cur_line => {
                    self.detect_indent(top.indent, found, token)
                }
                ParentKind::Value if self.below_top().explicit_key => {
                    self.detect_indent(column, found, token)
                }
                ParentKind::Value => {
                    self.detect_indent(self.below_top().indent, found, token)
                }
                _ => self.detect_indent(top.indent, found, token),
            },
        }
    }

    fn push(&mut self, line: usize, found: usize, message: String) {
        let bom = usize::from(self.initial.diagnostic_bom(line - 1));
        self.diagnostics.push(Violation {
            line,
            column: found + bom + 1,
            message,
        });
    }
}

fn walk<T: Copy>(
    mut tokens: impl Iterator<Item = T>,
    mut visit: impl FnMut(&T, Option<&T>, Option<&T>, Option<&T>),
) {
    let mut previous = None;
    let mut current = tokens.next();
    let mut next = tokens.next();
    let mut after = tokens.next();
    while let Some(token) = current {
        visit(&token, previous.as_ref(), next.as_ref(), after.as_ref());
        previous = current;
        current = next;
        next = after;
        after = tokens.next();
    }
}

/// The last line holding a character of `token`.
const fn last_line(token: &Token) -> usize {
    if token.end_column > 0 {
        token.end_line
    } else {
        token.end_line.saturating_sub(1)
    }
}

fn wrong_indent_message(expected: isize, found: isize) -> String {
    format!("wrong indentation: expected {expected} but found {found}")
}
