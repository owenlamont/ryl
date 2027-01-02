use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::ops::Deref;
use std::rc::Rc;

use crate::rules::support::{line_syntax, punctuation, token_spacing};
use ryl_yaml_parser::{
    ErrorKind, Event, Parser, ScalarStyle, ScanError, Span, StructureStyle,
};
pub(crate) mod edits;
mod events;
pub(crate) mod lexical;
pub(crate) mod model;
mod spans;
use events::StoredEvent;

use crate::rules::block_scalar_chomping::{self, Header};
use crate::rules::support::span_utils::marker_byte_offset;

/// A rewrite that would be unsafe, at a byte of the text a rewrite leaves.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Refusal {
    pub(crate) at: usize,
    pub(crate) reason: &'static str,
}

impl Refusal {
    /// This refusal of `from` at the same character of `to`, which differs from `from` in
    /// whitespace and escaped line breaks only.
    pub(crate) fn moved(self, from: &str, to: &str) -> Self {
        let kept = |ch: char| !matches!(ch, ' ' | '\t' | '\r' | '\n' | '\\');
        let before = from[..self.at].matches(kept).count();
        let at = to
            .match_indices(kept)
            .nth(before)
            .map_or(to.len(), |(at, _)| at);
        Self { at, ..self }
    }
}

pub struct TextVersion<'text> {
    text: Cow<'text, str>,
    strict_valid: bool,
    refusal: Option<Refusal>,
    event_capacity: usize,
    epoch: Rc<()>,
    parsed: OnceCell<ParsedFacts>,
    headers: OnceCell<Vec<Header>>,
    line_table: OnceCell<LineTable>,
    /// The characters before each `CHARACTER_BLOCK` bytes of the text.
    character_blocks: OnceCell<Vec<usize>>,
    tokens: OnceCell<lexical::Tokens>,
    sites: OnceCell<Vec<token_spacing::Site>>,
    flow_sites: OnceCell<Vec<(usize, u8)>>,
    directives: OnceCell<crate::directives::Directives>,
    format_suppression: OnceCell<crate::format::directives::Suppression>,
    layout_facts: OnceCell<crate::format::layout::facts::PlanFacts>,
    scalar_lines: OnceCell<Vec<(usize, usize)>>,
    content_blanks: OnceCell<std::collections::HashSet<usize>>,
}

const CHARACTER_BLOCK: usize = 32;

fn count_characters(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&byte| byte & 0xC0 != 0x80).count()
}

struct LineTable {
    starts: Vec<usize>,
    endings: Vec<u8>,
}

impl LineTable {
    fn new(text: &str) -> Self {
        let mut starts = vec![0];
        let mut endings = Vec::new();
        for (_, end, next) in line_syntax::scan_lines(text) {
            starts.push(next);
            endings.push(
                u8::try_from(next - end)
                    .expect("a YAML line ending is at most two bytes"),
            );
        }
        if endings.last() == Some(&0) {
            starts.pop();
        }
        starts.shrink_to_fit();
        Self { starts, endings }
    }
}

#[derive(Clone, Copy)]
pub struct Analysis<'text> {
    source: &'text TextVersion<'text>,
}

impl<'text> TextVersion<'text> {
    pub fn new(text: impl Into<Cow<'text, str>>) -> Self {
        Self {
            text: text.into(),
            strict_valid: false,
            refusal: None,
            event_capacity: 0,
            epoch: Rc::new(()),
            parsed: OnceCell::new(),
            headers: OnceCell::new(),
            line_table: OnceCell::new(),
            character_blocks: OnceCell::new(),
            tokens: OnceCell::new(),
            sites: OnceCell::new(),
            flow_sites: OnceCell::new(),
            directives: OnceCell::new(),
            format_suppression: OnceCell::new(),
            layout_facts: OnceCell::new(),
            scalar_lines: OnceCell::new(),
            content_blanks: OnceCell::new(),
        }
    }

    /// `text` with its facts and lexical tokens taken from one parse.
    pub(crate) fn observed(text: String) -> TextVersion<'static> {
        let (facts, tokens) = ParsedFacts::parse_observed(&text, 0);
        let version = TextVersion {
            tokens: tokens.map_or_else(OnceCell::new, OnceCell::from),
            ..TextVersion::new(text)
        };
        version.analysis().seed_facts(facts);
        version
    }

    pub fn analysis(&self) -> Analysis<'_> {
        Analysis { source: self }
    }

    pub fn into_text(self) -> String {
        self.text.into_owned()
    }

    pub(crate) fn mark_strict_valid(&mut self) {
        self.strict_valid = true;
    }

    /// `text` as a rewrite leaves it after `refusal`.
    pub(crate) fn refused(text: &'text str, refusal: Refusal) -> Self {
        let mut version = Self::new(text);
        version.refuse(refusal);
        version
    }

    pub(crate) fn refuse(&mut self, refusal: Refusal) {
        self.refusal = Some(refusal);
    }

    pub(crate) fn release_tokens(&mut self) {
        self.tokens.take();
    }

    pub(crate) fn release_layout(&mut self) {
        self.headers.take();
        self.line_table.take();
        self.character_blocks.take();
        self.tokens.take();
        self.sites.take();
        self.flow_sites.take();
        self.directives.take();
        self.format_suppression.take();
        self.layout_facts.take();
        self.scalar_lines.take();
        self.content_blanks.take();
    }

    pub(crate) fn inherit_event_capacity(&mut self, previous: Analysis<'_>) {
        self.event_capacity = previous.parsed().events.len();
    }
}

impl Deref for TextVersion<'_> {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.text
    }
}

impl<'text> Analysis<'text> {
    pub(crate) fn epoch(self) -> Rc<()> {
        Rc::clone(&self.source.epoch)
    }

    /// Why a rewrite left this text alone, at a 1-based line and column.
    pub(crate) fn refusal(self) -> Option<(usize, usize, &'static str)> {
        let Refusal { at, reason } = self.source.refusal?;
        let starts = self.byte_line_starts();
        let line = starts.partition_point(|&from| from <= at);
        let column = self.character_count(starts[line - 1]..at) + 1;
        Some((line, column, reason))
    }

    pub(crate) fn strict_valid(self) -> bool {
        self.source.strict_valid
    }

    #[must_use]
    pub fn text(self) -> &'text str {
        &self.source.text
    }

    pub(crate) fn parsed(self) -> &'text ParsedFacts {
        self.source
            .parsed
            .get_or_init(|| ParsedFacts::parse(self.text(), self.source.event_capacity))
    }

    pub(crate) fn headers(self) -> &'text [Header] {
        if let Some(facts) = self.layout_facts() {
            return &facts.headers;
        }
        self.source
            .headers
            .get_or_init(|| match self.source.parsed.get() {
                Some(facts) if !facts.has_block_scalars() => Vec::new(),
                _ => block_scalar_chomping::headers_with_analysis(self),
            })
    }

    pub(crate) fn event_iter(self) -> impl Iterator<Item = (Event<'text>, Span)> {
        let facts = self.parsed();
        facts.events.iter().map(move |(event, span)| {
            (
                event.borrow(self.text(), &facts.tables),
                facts.spans.get(*span),
            )
        })
    }

    pub(crate) fn event_values(self) -> impl Iterator<Item = Event<'text>> {
        let facts = self.parsed();
        facts
            .events
            .iter()
            .map(move |(event, _)| event.borrow(self.text(), &facts.tables))
    }

    pub(crate) fn byte_line_starts(self) -> &'text [usize] {
        &self.line_table().starts
    }

    fn line_table(self) -> &'text LineTable {
        self.source.line_table.get_or_init(|| {
            crate::format::layout::stats::count(
                crate::format::layout::stats::Counter::Lines,
            );
            LineTable::new(self.text())
        })
    }

    /// `self.text()[range].chars().count()` in constant time after the first call.
    pub(crate) fn character_count(self, range: std::ops::Range<usize>) -> usize {
        let bytes = self.text().as_bytes();
        let blocks = self.source.character_blocks.get_or_init(|| {
            let mut before = 0;
            let blocks = (0..=bytes.len()).step_by(CHARACTER_BLOCK).map(|start| {
                let end = bytes.len().min(start + CHARACTER_BLOCK);
                before += count_characters(&bytes[start..end]);
                before
            });
            std::iter::once(0).chain(blocks).collect()
        });
        let before = |at: usize| {
            let block = at / CHARACTER_BLOCK;
            blocks[block] + count_characters(&bytes[block * CHARACTER_BLOCK..at])
        };
        before(range.end) - before(range.start)
    }

    pub(crate) fn lines(self) -> impl Iterator<Item = (usize, &'text str, &'text str)> {
        self.lines_from(0)
    }

    pub(crate) fn lines_from(
        self,
        first: usize,
    ) -> impl Iterator<Item = (usize, &'text str, &'text str)> {
        (first..self.line_count()).map(move |line| {
            let (start, end, next) = self.line_range(line);
            (line, &self.text()[start..end], &self.text()[end..next])
        })
    }

    pub(crate) fn line_count(self) -> usize {
        self.line_table().endings.len()
    }

    fn line_range(self, line: usize) -> (usize, usize, usize) {
        let table = self.line_table();
        let starts = &table.starts;
        let start = starts[line];
        let next = starts.get(line + 1).copied().unwrap_or(self.text().len());
        let end = next - usize::from(table.endings.get(line).copied().unwrap_or(0));
        (start, end, next)
    }

    pub(crate) fn line_content(self, line: usize) -> &'text str {
        let (start, end, _) = self.line_range(line);
        &self.text()[start..end]
    }

    pub(crate) fn get_line(self, line: usize) -> Option<&'text str> {
        (line < self.line_count()).then(|| self.line_content(line))
    }

    pub(crate) fn line_contents_from(
        self,
        first: usize,
    ) -> impl DoubleEndedIterator<Item = &'text str> + ExactSizeIterator + Clone {
        self.line_contents_range(first..self.line_count())
    }

    pub(crate) fn line_contents_range(
        self,
        range: std::ops::Range<usize>,
    ) -> impl DoubleEndedIterator<Item = &'text str> + ExactSizeIterator + Clone {
        // Skipping mapped lines still decodes them, so bound the range before mapping.
        range.map(move |line| self.line_content(line))
    }

    pub(crate) fn line_is_empty(self, line: usize) -> bool {
        let (start, end, _) = self.line_range(line);
        start == end
    }

    pub(crate) fn seed_tokens(self, tokens: lexical::Tokens) {
        self.source.tokens.get_or_init(|| tokens);
    }

    pub(crate) fn tokens(self) -> &'text lexical::Tokens {
        self.source.tokens.get_or_init(|| {
            crate::format::layout::stats::count(
                crate::format::layout::stats::Counter::Tape,
            );
            crate::format::layout::stats::count(
                crate::format::layout::stats::Counter::Scan,
            );
            lexical::scan(self.text())
        })
    }

    pub(crate) fn directives(self) -> &'text crate::directives::Directives {
        self.source
            .directives
            .get_or_init(|| crate::directives::Directives::parse_uncached(self))
    }

    pub(crate) fn format_suppression(
        self,
    ) -> &'text crate::format::directives::Suppression {
        self.source
            .format_suppression
            .get_or_init(|| crate::format::directives::Suppression::parse(self))
    }

    pub(crate) fn sites(self) -> &'text [token_spacing::Site] {
        self.source
            .sites
            .get_or_init(|| token_spacing::sites_with_analysis(self))
    }

    pub(crate) fn format_sites(self) -> &'text [token_spacing::Site] {
        self.layout_facts()
            .map_or_else(|| self.sites(), |facts| &facts.sites)
    }

    pub(crate) fn flow_sites(self) -> &'text [(usize, u8)] {
        self.source
            .flow_sites
            .get_or_init(|| punctuation::flow_sites(self, true))
    }

    pub(crate) fn seed_facts(self, facts: ParsedFacts) {
        self.source.parsed.get_or_init(|| facts);
    }

    pub(crate) fn layout_facts(
        self,
    ) -> Option<&'text crate::format::layout::facts::PlanFacts> {
        self.source.layout_facts.get()
    }

    pub(crate) fn seed_layout_facts(
        self,
        facts: crate::format::layout::facts::PlanFacts,
    ) {
        self.source.layout_facts.get_or_init(|| facts);
    }

    pub(crate) fn scalar_lines(self) -> &'text [(usize, usize)] {
        self.source
            .scalar_lines
            .get_or_init(|| line_syntax::scalar_line_ranges(self))
    }

    pub(crate) fn content_blank_lines(self) -> &'text std::collections::HashSet<usize> {
        self.source.content_blanks.get_or_init(|| {
            crate::rules::trailing_spaces::content_blank_lines_with_analysis(self)
        })
    }
}

#[derive(Default)]
pub(crate) struct ParsedFacts {
    scalars: Vec<(ScalarStyle, u32)>,
    /// The column of the collection holding each block scalar but a root, by the
    /// character where the scalar starts.
    pub(crate) block_scalar_parents: HashMap<usize, usize>,
    pub(crate) document_starts: Vec<usize>,
    pub(crate) has_flow_collections: bool,
    /// Whether the events run to the end of the text, undeclared aliases included.
    pub(crate) valid: bool,
    error: Option<ScanError>,
    undeclared_alias: Option<ScanError>,
    strict_indentation_error: Option<ScanError>,
    events: Vec<(StoredEvent, spans::StoredSpan)>,
    spans: spans::Spans,
    tables: events::Tables,
}

struct Parent {
    column: usize,
    mapping: bool,
}

impl Parent {
    fn new(text: &str, event: &Event<'_>, span: &Span, outer: Option<&Self>) -> Self {
        // An indentless sequence's event starts after its first dash, which is level with
        // the key, and after the comment that dash has.
        let level = |outer: &&Self| {
            let before = &text[..marker_byte_offset(span.start).get()];
            let line = before.rfind(['\n', '\r']).map_or(0, |at| at + 1);
            before[line..].chars().nth(outer.column) == Some('-')
        };
        let column = outer
            .filter(|outer| {
                outer.mapping
                    && matches!(event, Event::SequenceStart(StructureStyle::Block, ..))
            })
            .filter(level)
            .map_or(span.start.col(), |outer| outer.column);
        Self {
            column,
            mapping: matches!(event, Event::MappingStart(..)),
        }
    }
}

impl ParsedFacts {
    pub(crate) fn has_block_scalars(&self) -> bool {
        self.scalars.iter().any(|(style, _)| {
            matches!(style, ScalarStyle::Literal | ScalarStyle::Folded)
        })
    }

    pub(crate) fn scalar_contains(&self, at: usize) -> bool {
        let after = self.scalars.partition_point(|&(_, event)| {
            marker_byte_offset(self.spans.get(self.events[event as usize].1).start)
                .get()
                <= at
        });
        after.checked_sub(1).is_some_and(|index| {
            let event = self.scalars[index].1 as usize;
            at < marker_byte_offset(self.spans.get(self.events[event].1).end).get()
        })
    }

    pub(crate) fn scalars(&self) -> impl Iterator<Item = (ScalarStyle, Span)> {
        self.scalars.iter().map(|&(style, index)| {
            (style, self.spans.get(self.events[index as usize].1))
        })
    }

    fn compact(&mut self) {
        self.events.shrink_to_fit();
        self.scalars.shrink_to_fit();
    }

    fn record(
        &mut self,
        text: &str,
        event: &Event<'_>,
        span: &Span,
        parents: &mut Vec<Parent>,
    ) {
        match event {
            Event::DocumentStart(explicit, _) => {
                // A document without `---` runs from the `...` before it, as its first
                // event can sit below its comments and its block scalar header.
                let opened = (!explicit)
                    .then(|| {
                        self.events.iter().rfind(|(event, _)| {
                            matches!(event, StoredEvent::DocumentEnd)
                        })
                    })
                    .flatten()
                    .map_or(span.start.line() - 1, |(_, end)| {
                        self.spans.get(*end).start.line()
                    });
                self.document_starts.push(opened);
            }
            Event::MappingStart(style, ..) | Event::SequenceStart(style, ..) => {
                parents.push(Parent::new(text, event, span, parents.last()));
                self.has_flow_collections |= *style == StructureStyle::Flow;
            }
            Event::MappingEnd | Event::SequenceEnd => {
                parents.pop();
            }
            Event::Scalar(_, style, ..) => {
                self.scalars.push((
                    *style,
                    u32::try_from(self.events.len())
                        .expect("scalar event index fits u32"),
                ));
                if let Some(parent) = parents.last()
                    && matches!(style, ScalarStyle::Literal | ScalarStyle::Folded)
                {
                    self.block_scalar_parents
                        .insert(span.start.index(), parent.column);
                }
            }
            Event::Alias(0) if self.undeclared_alias.is_none() => {
                self.undeclared_alias =
                    Some(ScanError::from_kind(span.start, ErrorKind::UnknownAnchor));
            }
            _ => {}
        }
    }

    pub(crate) fn parse(text: &str, event_capacity: usize) -> Self {
        crate::format::layout::stats::count(
            crate::format::layout::stats::Counter::Analysis,
        );
        Self::parse_unrecorded(text, event_capacity)
    }

    fn push(
        &mut self,
        text: &str,
        event: Event<'_>,
        span: &Span,
        parents: &mut Vec<Parent>,
    ) {
        self.record(text, &event, span, parents);
        self.events.push((
            StoredEvent::new(text, event, &mut self.tables),
            self.spans.store(span),
        ));
    }

    pub(crate) fn has_undeclared_alias(&self) -> bool {
        self.undeclared_alias.is_some()
    }

    /// The error that rules out a rewrite, an undeclared alias included.
    pub(crate) fn error(&self) -> Option<&ScanError> {
        self.undeclared_alias.as_ref().or(self.error.as_ref())
    }

    /// [`Self::error`] for a parse with strict indentation.
    pub(crate) fn strict_error(&self) -> Option<&ScanError> {
        self.strict_indentation_error.as_ref().or(self.error())
    }

    /// [`Self::strict_error`] past any undeclared alias, which only `anchors` reports.
    pub(crate) fn syntax_error(&self) -> Option<&ScanError> {
        self.strict_indentation_error
            .as_ref()
            .or(self.error.as_ref())
    }

    pub(crate) fn parse_for_format(
        text: &str,
    ) -> (Self, Option<lexical::Tokens>, bool) {
        if prefetch_enabled(text) {
            let (facts, tokens) =
                rayon::join(|| Self::parse_unrecorded(text, 0), || lexical::scan(text));
            (facts, Some(tokens), true)
        } else {
            let (facts, tokens) = Self::parse_observed(text, 0);
            (facts, tokens, false)
        }
    }

    pub(crate) fn parse_unrecorded(text: &str, event_capacity: usize) -> Self {
        Self::parse_using(text, event_capacity, ())
    }

    pub(crate) fn parse_observed(
        text: &str,
        event_capacity: usize,
    ) -> (Self, Option<lexical::Tokens>) {
        crate::format::layout::stats::count(
            crate::format::layout::stats::Counter::Analysis,
        );
        let mut tokens = lexical::Tokens::default();
        let facts = Self::parse_using(
            text,
            event_capacity,
            |span: &Span, kind: ryl_yaml_parser::TokenKind<'_>| tokens.push(span, kind),
        );
        let tokens = facts.valid.then_some(tokens);
        (facts, tokens)
    }

    fn parse_using(
        text: &str,
        event_capacity: usize,
        observer: impl ryl_yaml_parser::TokenObserver,
    ) -> Self {
        let mut facts = Self {
            events: Vec::with_capacity(event_capacity),
            ..Self::default()
        };
        let mut parents = Vec::new();
        let mut parser = Parser::with_options_and_observer(
            ryl_yaml_parser::StrInput::new(text),
            lexical::document_options(),
            observer,
        );
        for item in parser.by_ref() {
            let (event, span) = match item {
                Ok(pair) => pair,
                Err(error) => {
                    facts.error = Some(error);
                    break;
                }
            };
            facts.push(text, event, &span, &mut parents);
        }
        facts.strict_indentation_error = parser.strict_indentation_error().cloned();
        facts.valid = facts.error.is_none();
        facts.compact();
        facts
    }
}

fn prefetch_enabled(text: &str) -> bool {
    text.len() >= 1_048_576
        && std::thread::available_parallelism().is_ok_and(|cpus| cpus.get() > 1)
        && rayon::current_num_threads() > 1
}
