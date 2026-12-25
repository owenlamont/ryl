//! Whole-line extents of each mapping or sequence entry, so a fixer can permute entries
//! without touching their text.

use std::collections::HashMap;
use std::ops::Range;

use ryl_yaml_parser::{
    ErrorKind, Event, Parser, Placement, ScalarStyle, Scanner, Span, StrInput,
    StructureStyle, Tag, TokenType,
};

use crate::directives::{Directives, PerLineRuleApply, directive_scope, disables_file};
use crate::rules::block_scalar_chomping::Header;
use crate::rules::comments::is_ytt_directive;
use crate::rules::support::key_path::Step;
use crate::rules::support::line_syntax::{
    is_magic_first_line, split_lines_inclusive, split_lines_preserve_endings,
};
use crate::rules::support::merge_key::is_merge_directive;
use crate::text_version::{Analysis, TextVersion, lexical::document_options};
use crate::yaml_dom::core_schema_suffix;

pub(crate) struct Scalar {
    pub(crate) text: String,
    pub(crate) style: ScalarStyle,
    pub(crate) tagged: bool,
    absent: bool,
}

impl Scalar {
    /// The text as written: empty where the parser's `text` is a stand-in `~`.
    pub(crate) fn written(&self) -> &str {
        if self.absent { "" } else { &self.text }
    }
}

pub(crate) enum Value {
    Scalar(Scalar),
    /// An index into [`Layout::collections`].
    Mapping(usize),
    Sequence,
    Alias,
}

pub(crate) struct Entry {
    /// `None` for a collection or alias key, and for every sequence entry.
    pub(crate) key: Option<Scalar>,
    pub(crate) value: Value,
    pub(crate) value_tagged: bool,
    /// Where the key starts, or a block sequence entry's own dash.
    pub(crate) key_line: usize,
    pub(crate) key_col: usize,
    /// First line, including leading comments.
    pub(crate) start: usize,
    /// Last line, including trailing comments.
    pub(crate) end: usize,
    pub(crate) ends_keep: bool,
    pub(crate) anchors: Vec<String>,
    pub(crate) aliases: Vec<String>,
    events: Range<usize>,
}

impl Entry {
    fn record_name(&mut self, name: &str, anchor: bool) {
        let list = if anchor {
            &mut self.anchors
        } else {
            &mut self.aliases
        };
        list.push(name.to_owned());
    }
}

pub(crate) struct Collection {
    pub(crate) path: Vec<Step>,
    pub(crate) sequence: bool,
    /// Why the order of entries here can matter to a node elsewhere.
    pub(crate) shared: Option<&'static str>,
    pub(crate) entries: Vec<Entry>,
    style: StructureStyle,
    keyed_or_tagged: bool,
    loose_comment: bool,
}

/// What a node inherits from the nodes around it.
#[derive(Clone, Copy, Default)]
struct Within {
    key: bool,
    shared: Option<&'static str>,
}

pub(crate) struct Layout<'a> {
    pub(crate) lines: Vec<(&'a str, &'a str)>,
    /// Innermost first, so rendering in order sorts children before parents.
    pub(crate) collections: Vec<Collection>,
    /// Lines of directive comments a moved line would detach, each flagged when it is
    /// an own-line `disable-line` (which targets the line below).
    directives: Vec<(usize, bool)>,
    own_line_ytt_directives: Vec<usize>,
    undeclared_alias: bool,
    events: Vec<(Event<'a>, Span)>,
    next: usize,
    /// The position of each block sequence entry's dash, in document order.
    dashes: std::vec::IntoIter<(usize, usize)>,
    /// Every `?`, `:` and `-` indicator, in document order. The parser can place an absent
    /// node at the next token, which may belong to another entry or lie past the last line.
    indicators: Vec<Indicator>,
    headers: std::slice::Iter<'a, Header>,
}

struct Indicator {
    kind: char,
    line: usize,
    col: usize,
}

type End = Option<(usize, usize, bool)>;

impl<'a> Layout<'a> {
    pub(crate) fn with_analysis(input: Analysis<'a>) -> Option<Self> {
        let (undeclared_alias, events) = match &input.parsed().error {
            None => (false, data_events(input).collect()),
            Some(error) if matches!(error.kind(), ErrorKind::UnknownAnchor) => {
                let options = ryl_yaml_parser::options! {
                    emit_comments: false,
                    accept_undeclared_aliases: true,
                };
                let parser = Parser::new_from_str_with_options(input.text(), options);
                (true, parser.collect::<Result<_, _>>().ok()?)
            }
            Some(_) => return None,
        };
        let mut layout = Self {
            lines: split_lines_preserve_endings(input.text())
                .map(|(_, content, ending)| (content, ending))
                .collect(),
            collections: Vec::new(),
            directives: Vec::new(),
            own_line_ytt_directives: Vec::new(),
            undeclared_alias,
            events,
            next: 0,
            dashes: Vec::new().into_iter(),
            indicators: Vec::new(),
            headers: input.headers().iter(),
        };
        let names = layout.scan_tokens(input.text());
        while let Some((event, _)) = layout.events.get(layout.next) {
            if event.is_node() {
                layout.node(&[], Within::default());
            } else {
                layout.next += 1;
            }
        }
        for collection in layout
            .collections
            .iter_mut()
            .filter(|c| c.style == StructureStyle::Block)
        {
            layout_block(&layout.lines, collection);
            for entry in &mut collection.entries {
                let within = names.partition_point(|n| n.0 < entry.key_line)
                    ..names.partition_point(|n| n.0 <= entry.end);
                for (_, name, anchor) in &names[within] {
                    entry.record_name(name, *anchor);
                }
            }
        }
        Some(layout)
    }

    /// Records the comments and indicators in `buffer`, returning the line and name of each
    /// anchor (flagged) and alias.
    fn scan_tokens(&mut self, buffer: &'a str) -> Vec<(usize, String, bool)> {
        let mut names = Vec::new();
        let mut dashes = Vec::new();
        let mut tokens =
            Scanner::with_options(StrInput::new(buffer), document_options())
                .map_while(Result::ok)
                .map(ryl_yaml_parser::Token::into_parts)
                .peekable();
        while let Some((span, token)) = tokens.next() {
            let line = span.start.line() - 1;
            let mut indicator =
                |kind, col| self.indicators.push(Indicator { kind, line, col });
            match token {
                TokenType::Key if !span.is_empty() => indicator('?', span.start.col()),
                TokenType::Value => indicator(':', span.start.col()),
                TokenType::Anchor(name) => names.push((line, name.into_owned(), true)),
                TokenType::Alias(name) => names.push((line, name.into_owned(), false)),
                // The token sits past the dash's blanks and inline comment.
                TokenType::BlockEntry => {
                    let gap_end = match tokens.peek() {
                        Some((comment, TokenType::Comment(_)))
                            if comment.start.line() == span.start.line() =>
                        {
                            comment.start.col()
                        }
                        _ => span.start.col(),
                    };
                    let text = self.lines[line].0;
                    let dash = text[..byte_at(text, gap_end)]
                        .trim_end_matches([' ', '\t'])
                        .trim_start_matches('\u{feff}');
                    let col = dash.chars().count() - 1;
                    indicator('-', col);
                    dashes.push((line, col));
                }
                TokenType::Comment(comment) => {
                    let own_line = comment.placement() != Placement::Right;
                    if own_line && is_ytt_directive(comment.text()) {
                        self.own_line_ytt_directives.push(line);
                    }
                    match directive_scope(comment.text()) {
                        Some(true) if !own_line => {}
                        Some(line_scoped) => self.directives.push((line, line_scoped)),
                        None => {}
                    }
                }
                _ => {}
            }
        }
        self.dashes = dashes.into_iter();
        names
    }

    fn node(&mut self, path: &[Step], mut within: Within) -> End {
        let (event, span) = self.events[self.next].clone();
        self.next += 1;
        if event.anchor_id().is_some() {
            within.shared = Some("an alias can repeat the anchored node it sits in");
        }
        let at = |keep| Some((span.end.line() - 1, span.end.col(), keep));
        match event {
            Event::Scalar(_, ScalarStyle::Literal | ScalarStyle::Folded, ..) => {
                let header = self.headers.next();
                at(header.is_some_and(|header| header.chomping == Some('+')))
            }
            Event::SequenceStart(style, _, tag) => {
                self.collection(path, within, style, tag.as_deref(), true)
            }
            Event::MappingStart(style, _, tag) => {
                self.collection(path, within, style, tag.as_deref(), false)
            }
            Event::Scalar(_, _, 0, None) if span.is_empty() => {
                let (before, _) = self.indicators_around(span);
                before.last().map(|last| (last.line, last.col + 1, false))
            }
            _ => at(false),
        }
    }

    /// The indicators before the start of `span`, and those from it on.
    fn indicators_around(&self, span: Span) -> (&[Indicator], &[Indicator]) {
        let at = (span.start.line() - 1, span.start.col());
        let next = self.indicators.partition_point(|i| (i.line, i.col) < at);
        self.indicators.split_at(next)
    }

    /// The line and column of the mapping key at the next event, or just past the `?` of
    /// a block scalar or an absent one.
    fn key_start(&self) -> (usize, usize) {
        let (event, span) = &self.events[self.next];
        if matches!(event, Event::Scalar(..))
            && (span.is_empty() || is_block_scalar(event))
            && let Some(mark) = self.question_mark(*span)
        {
            return (mark.line, mark.col + 1);
        }
        (span.start.line() - 1, span.start.col())
    }

    /// The `?` of the explicit key starting at `span`.
    fn question_mark(&self, span: Span) -> Option<&Indicator> {
        let last = self.indicators_around(span).0.last();
        last.filter(|indicator| indicator.kind == '?')
    }

    fn collection(
        &mut self,
        path: &[Step],
        within: Within,
        style: StructureStyle,
        tag: Option<&Tag>,
        sequence: bool,
    ) -> End {
        let block = style == StructureStyle::Block;
        let kind = if sequence { "seq" } else { "map" };
        let mut entries = Vec::new();
        let mut end = None;
        while !matches!(
            self.events[self.next].0,
            Event::SequenceEnd | Event::MappingEnd
        ) {
            let entry = self.entry(path, within, sequence, sequence && block);
            end = end.max(entry.1);
            entries.push(entry.0);
        }
        let close = self.events[self.next].1.end;
        self.next += 1;
        self.collections.push(Collection {
            path: path.to_vec(),
            sequence,
            shared: within.shared,
            entries,
            style,
            keyed_or_tagged: within.key
                || tag.is_some_and(|tag| {
                    core_schema_suffix(tag).as_deref() != Some(kind)
                }),
            loose_comment: false,
        });
        if block {
            end
        } else {
            end.max(Some((close.line() - 1, close.col(), false)))
        }
    }

    fn entry(
        &mut self,
        path: &[Step],
        mut within: Within,
        item: bool,
        dashed: bool,
    ) -> (Entry, End) {
        let child = |step| [path, &[step]].concat();
        let first = self.next;
        let (line, col) = if dashed {
            self.dashes
                .next()
                .expect("each block sequence entry has a dash")
        } else {
            self.key_start()
        };
        let mut entry_end = Some((line, col, false));
        let mut key = None;
        let mut step = Step::Item;
        if !item {
            let (event, span) = &self.events[first];
            if let Event::Scalar(text, style, _, tag) = event
                && is_merge_directive(text, *style, tag.as_ref())
            {
                within.shared = Some("a merge key reads it in order");
            }
            key = text_of(event, *span);
            step = key
                .as_ref()
                .map_or(Step::Opaque, |key| Step::Key(key.written().to_owned()));
            let within = Within {
                key: true,
                ..within
            };
            let key_span = *span;
            entry_end = entry_end.max(self.node(&child(Step::Opaque), within));
            // The value of an explicit key is placed on its own `:` when absent.
            let at = self.events[self.next].1;
            if at.is_empty()
                && self.question_mark(key_span).is_some()
                && let [own, ..] = self.indicators_around(at).1
                && own.kind == ':'
                && (own.line, own.col) == (at.start.line() - 1, at.start.col())
            {
                entry_end = entry_end.max(Some((own.line, own.col + 1, false)));
            }
        }
        let (event, span) = self.events[self.next].clone();
        entry_end = entry_end.max(self.node(&child(step), within));
        let value = match &event {
            Event::Alias(_) => Value::Alias,
            Event::SequenceStart(..) => Value::Sequence,
            Event::MappingStart(..) => Value::Mapping(self.collections.len() - 1),
            _ => Value::Scalar(
                text_of(&event, span).expect("any other node is a scalar"),
            ),
        };
        let (end_line, end_col, ends_keep) = entry_end.unwrap_or_default();
        let entry = Entry {
            key,
            value,
            value_tagged: event.tag().is_some(),
            key_line: line,
            key_col: col,
            start: line,
            end: self.content_end(line, end_line, end_col),
            ends_keep,
            anchors: Vec::new(),
            aliases: Vec::new(),
            events: first..self.next,
        };
        (entry, entry_end)
    }

    /// The last line holding entry content, given a span end that may sit at the start
    /// of the next line (block scalars end where the next token begins).
    fn content_end(&self, key_line: usize, line: usize, col: usize) -> usize {
        let mut last = line.min(self.lines.len() - 1);
        if last == line
            && last > key_line
            && is_blank(&self.lines[line].0[..byte_at(self.lines[line].0, col)])
        {
            last -= 1;
        }
        while last > key_line && is_blank(self.lines[last].0) {
            last -= 1;
        }
        last
    }
}

/// The events that carry data or end a node, in order.
fn data_events(input: Analysis<'_>) -> impl Iterator<Item = (Event<'_>, Span)> {
    input
        .event_iter()
        .filter(|(event, _)| !matches!(event, Event::Comment(..)))
}

fn text_of(event: &Event<'_>, span: Span) -> Option<Scalar> {
    let Event::Scalar(text, style, _, tag) = event else {
        return None;
    };
    Some(Scalar {
        text: text.to_string(),
        style: *style,
        tagged: tag.is_some(),
        absent: *style == ScalarStyle::Plain && span.is_empty(),
    })
}

/// `events` with anchor ids numbered by definition order, so moving an anchored node
/// compares equal.
fn renumbered<'e>(events: impl Iterator<Item = Event<'e>>) -> Vec<Event<'e>> {
    let mut ids = HashMap::new();
    events
        .map(|mut event| {
            match &mut event {
                Event::Scalar(_, _, id, _)
                | Event::SequenceStart(_, id, _)
                | Event::MappingStart(_, id, _)
                    if *id != 0 =>
                {
                    let next = ids.len() + 1;
                    ids.insert(*id, next);
                    *id = next;
                }
                Event::Alias(id) => *id = ids.get(id).copied().unwrap_or_default(),
                _ => {}
            }
            event
        })
        .collect()
}

fn is_block_scalar(event: &Event<'_>) -> bool {
    matches!(
        event,
        Event::Scalar(_, ScalarStyle::Literal | ScalarStyle::Folded, ..)
    )
}

fn is_blank(line: &str) -> bool {
    line.trim_matches([' ', '\t']).is_empty()
}

/// Byte offset of char column `col`, past a leading BOM that the parser does not count.
pub(crate) fn byte_at(line: &str, col: usize) -> usize {
    let bom = if line.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    line[bom..]
        .char_indices()
        .nth(col)
        .map_or(line.len(), |(idx, _)| bom + idx)
}

enum Line {
    Blank,
    Comment(usize),
    Other,
}

fn classify(line: &str) -> Line {
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    if is_blank(line) {
        Line::Blank
    } else if line[indent..].starts_with('#') {
        Line::Comment(indent)
    } else {
        Line::Other
    }
}

/// Extend each entry over the comments attached to it: a run at the key column directly
/// above the key leads it, a run indented deeper directly after its content trails it.
/// Anything else between two entries marks the collection `loose_comment`. A line-1
/// header another tool reads belongs to no entry.
fn layout_block(lines: &[(&str, &str)], collection: &mut Collection) {
    let count = collection.entries.len();
    let header = is_magic_first_line(lines[0].0.trim_prefix('\u{feff}'));
    for index in 0..count {
        let col = collection.entries[index].key_col;
        let floor = if index == 0 {
            usize::from(header)
        } else {
            collection.entries[index - 1].end + 1
        };
        let mut end = collection.entries[index].end;
        let limit = collection
            .entries
            .get(index + 1)
            .map_or(lines.len(), |e| e.key_line);
        while end + 1 < limit
            && matches!(classify(lines[end + 1].0), Line::Comment(c) if c > col)
        {
            end += 1;
        }
        let entry = &mut collection.entries[index];
        entry.end = end;
        let indented = lines[entry.key_line].0.chars().take(col).all(|c| c == ' ');
        while indented
            && entry.start > floor
            && matches!(classify(lines[entry.start - 1].0), Line::Comment(c) if c == col)
        {
            entry.start -= 1;
        }
        if index > 0 {
            let start = collection.entries[index].start;
            let gap = lines[..start].iter().skip(floor);
            collection.loose_comment |=
                gap.into_iter().any(|(line, _)| !is_blank(line));
        }
    }
}

impl Layout<'_> {
    pub(crate) fn has_alias_key(&self, entry: &Entry) -> bool {
        matches!(self.events[entry.events.start].0, Event::Alias(_))
    }

    /// Where diagnostics report the key of `entry`, which for a key with no text can be
    /// another line than `key_line`.
    pub(crate) fn reported_at(&self, entry: &Entry) -> (usize, usize) {
        let start = self.events[entry.events.start].1.start;
        (start.line(), start.col() + 1)
    }

    /// The buffer with each listed collection's entries dealt into its slots: `order[slot]`
    /// is the entry that moves there. Each slot keeps its key-line prefix (indent or an
    /// enclosing `- `), the blank lines after it, and every line keeps its own terminator.
    fn render(&self, sorts: &[(usize, Vec<usize>)]) -> String {
        let mut lines: Vec<String> = self
            .lines
            .iter()
            .map(|(line, _)| (*line).to_owned())
            .collect();
        for (index, order) in sorts {
            let entries = &self.collections[*index].entries;
            let (first, last) = (entries[0].start, entries[entries.len() - 1].end);
            let mut out = Vec::with_capacity(last + 1 - first);
            for (slot, &from) in order.iter().enumerate() {
                let (source, target) = (&entries[from], &entries[slot]);
                let (prefix, body) = (&lines[target.key_line], &lines[source.key_line]);
                out.extend_from_slice(&lines[source.start..source.key_line]);
                out.push(format!(
                    "{}{}",
                    &prefix[..byte_at(prefix, target.key_col)],
                    &body[byte_at(body, source.key_col)..]
                ));
                out.extend_from_slice(&lines[source.key_line + 1..=source.end]);
                if let Some(next) = entries.get(slot + 1) {
                    out.extend_from_slice(&lines[target.end + 1..next.start]);
                }
            }
            lines.splice(first..=last, out);
        }
        let mut out = String::new();
        for (line, (_, ending)) in lines.iter().zip(&self.lines) {
            out.push_str(line);
            out.push_str(ending);
        }
        out
    }

    fn permutes(&self, sorts: &[(usize, Vec<usize>)], fixed: &str) -> bool {
        let mut expected: Vec<usize> = (0..self.events.len()).collect();
        for (index, order) in sorts {
            let entries = &self.collections[*index].entries;
            let moved: Vec<usize> = order
                .iter()
                .flat_map(|&from| &expected[entries[from].events.clone()])
                .copied()
                .collect();
            let first = entries[0].events.start;
            expected[first..first + moved.len()].copy_from_slice(&moved);
        }
        let fixed = TextVersion::new(fixed);
        fixed.analysis().parsed().strict_error().is_none()
            && renumbered(expected.iter().map(|&at| self.events[at].0.clone()))
                == renumbered(data_events(fixed.analysis()).map(|(event, _)| event))
    }
}

pub(crate) const UNVERIFIED: &str = "the sorted output failed verification";

/// Moves the entries of `layout`'s collections for the fix of `rule`.
pub(crate) struct Mover<'a, 'r> {
    pub(crate) layout: Layout<'a>,
    pub(crate) directives: Directives,
    rule: &'static str,
    per_line: &'r [PerLineRuleApply<'r>],
    modelines: Vec<usize>,
}

impl<'a, 'r> Mover<'a, 'r> {
    pub(crate) fn new(
        input: Analysis<'a>,
        rule: &'static str,
        per_line: &'r [PerLineRuleApply<'r>],
        protect_modelines: bool,
    ) -> Option<Self> {
        Some(Self {
            layout: Layout::with_analysis(input)?,
            directives: Directives::parse_per_line_with_analysis(input, per_line),
            rule,
            per_line,
            modelines: if protect_modelines {
                crate::rules::schema::directives::modeline_lines(input)
            } else {
                Vec::new()
            },
        })
    }

    /// # Errors
    /// Returns why the entries of `collection` cannot move, whatever their new order.
    pub(crate) fn movable(&self, collection: &Collection) -> Result<(), &'static str> {
        let Self {
            layout, directives, ..
        } = self;
        if layout.undeclared_alias {
            return Err("the file has an undeclared alias");
        }
        let entries = &collection.entries;
        let by_kind = |mapping, sequence| {
            Err(if collection.sequence {
                sequence
            } else {
                mapping
            })
        };
        let (first, last) = (entries[0].start, entries[entries.len() - 1].end);
        let inside = |line: &usize| (first..=last).contains(line);
        if self.modelines.iter().any(inside) {
            return Err("schema modelines must stay attached to their document");
        }
        if collection.style != StructureStyle::Block {
            return by_kind(
                "flow mappings are not sorted",
                "flow sequences are not sorted",
            );
        }
        if collection.keyed_or_tagged {
            return by_kind(
                "the mapping is tagged or part of a key",
                "the sequence is tagged or part of a key",
            );
        }
        let col = entries[0].key_col;
        let plain_starts = entries.iter().enumerate().all(|(slot, entry)| {
            let line = layout.lines[entry.key_line].0;
            let prefix = line[..byte_at(line, col)].trim_start_matches('\u{feff}');
            (collection.sequence || entry.key.is_some())
                && entry.key_col == col
                && if slot == 0 {
                    prefix.split_whitespace().all(|token| token == "-")
                } else {
                    prefix.bytes().all(|byte| byte == b' ')
                }
        });
        if !plain_starts {
            return by_kind(
                "a key is complex, explicit, or has an anchor or tag",
                "the sequence starts on the line of a `:` indicator",
            );
        }
        if collection.loose_comment {
            return Err("a comment between entries is attached to neither");
        }
        if entries.iter().any(|entry| entry.ends_keep) {
            return Err("an entry ends in a keep-chomping block scalar");
        }
        let leading = |line: usize| {
            entries
                .iter()
                .any(|e| (e.start..e.key_line).contains(&line))
        };
        let pinned = layout.directives.iter().any(|&(line, line_scoped)| {
            inside(&line) && !(line_scoped && leading(line))
                || line_scoped && line + 1 == first
        }) || (first..=last)
            .any(|line| directives.is_disabled(self.rule, line + 1));
        if pinned {
            return Err("a suppression directive applies inside it");
        }
        if layout.own_line_ytt_directives.iter().any(inside) {
            return Err("an own-line ytt directive sits inside it");
        }
        Ok(())
    }

    /// # Errors
    /// Returns why dealing `entries` into `order` could change what the text means.
    pub(crate) fn keeps_meaning(
        &self,
        entries: &[Entry],
        order: &[usize],
    ) -> Result<(), &'static str> {
        let mut anchors: HashMap<&str, (Vec<usize>, bool)> = HashMap::new();
        for (index, entry) in entries.iter().enumerate() {
            for (name, defines) in entry
                .anchors
                .iter()
                .map(|name| (name, true))
                .chain(entry.aliases.iter().map(|name| (name, false)))
            {
                let group = anchors.entry(name).or_default();
                if group.0.last() != Some(&index) {
                    group.0.push(index);
                }
                group.1 |= defines;
            }
        }
        if !keep_relative_order(
            order,
            anchors
                .into_values()
                .filter_map(|(group, defines)| defines.then_some(group)),
        ) {
            return Err("an alias would move before its anchor or a redefinition");
        }
        let (slot, moved) = (&entries[0], &entries[order[0]]);
        let line = self.layout.lines[slot.key_line].0;
        if line[..byte_at(line, slot.key_col)].contains('-')
            && moved.start < moved.key_line
        {
            return Err("an entry's leading comment would land on a `- ` line");
        }
        let first = self.layout.lines[moved.start].0;
        if slot.start == 0
            && order[0] != 0
            && (disables_file(first) || is_magic_first_line(first))
        {
            return Err("a file-level comment would move to the first line");
        }
        // After a block scalar, the YAML reference parser can read such a blank line as
        // content and rejects such a comment, while ryl's parser accepts both.
        let hazard = |(line, _): &(&str, &str)| match classify(line) {
            Line::Blank => !line.is_empty(),
            Line::Comment(indent) => line[..indent].contains('\t'),
            Line::Other => false,
        };
        let lines = &self.layout.lines;
        let followed = entries.iter().any(|entry| {
            let (before, after) = lines.split_at(entry.end + 1);
            let trailing = before.iter().rev();
            trailing
                .take_while(|(line, _)| !matches!(classify(line), Line::Other))
                .chain(after.iter().find(|(line, _)| !line.is_empty()))
                .any(hazard)
        });
        let led = |&entry: &usize| {
            let Entry {
                start, key_line, ..
            } = entries[entry];
            lines[start..key_line].iter().any(hazard)
        };
        let unsafe_scalar = order.iter().enumerate().any(|(slot, &from)| {
            (followed && slot != from || order.get(slot + 1).is_some_and(led))
                && self.layout.events[entries[from].events.clone()]
                    .iter()
                    .any(|(event, _)| is_block_scalar(event))
        });
        if unsafe_scalar {
            return Err("spaces or tabs beside an entry could change a block scalar");
        }
        Ok(())
    }

    /// The text with each `(collection, order)` applied, or `None` when it would touch a
    /// line where the rule is disabled or load as anything but that exact permutation.
    pub(crate) fn apply(&self, sorts: &[(usize, Vec<usize>)]) -> Option<String> {
        let fixed = self.layout.render(sorts);
        let after = Directives::parse_with_per_line(&fixed, self.per_line);
        let before = self
            .layout
            .lines
            .iter()
            .map(|(line, ending)| [*line, *ending].concat());
        let disabled_change = before
            .zip(split_lines_inclusive(&fixed))
            .enumerate()
            .any(|(index, (old, new))| {
                old != new && after.is_disabled(self.rule, index + 1)
            });
        (!disabled_change && self.layout.permutes(sorts, &fixed)).then_some(fixed)
    }
}

/// Whether each group of entries keeps its relative order once `order` is applied.
pub(crate) fn keep_relative_order(
    order: &[usize],
    mut groups: impl Iterator<Item = Vec<usize>>,
) -> bool {
    let mut position = vec![0; order.len()];
    for (slot, &from) in order.iter().enumerate() {
        position[from] = slot;
    }
    groups.all(|group| group.is_sorted_by_key(|&entry| position[entry]))
}
