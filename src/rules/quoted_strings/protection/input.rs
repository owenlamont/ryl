use crate::rules::block_scalar_chomping::Header;
use crate::text_version::Analysis;

pub(super) struct Blocks<'a> {
    source: Analysis<'a>,
}

impl<'a> Blocks<'a> {
    pub(super) fn new(source: Analysis<'a>) -> Self {
        Self { source }
    }
    pub(super) fn valid(&self) -> bool {
        self.source.parsed().valid
    }
    pub(super) fn count(&self) -> usize {
        self.source.line_count()
    }
    pub(super) fn ends_in_break(&self) -> bool {
        self.source.text().ends_with(['\n', '\r'])
    }
    pub(super) fn blocks(&self) -> impl Iterator<Item = Block<'a>> {
        self.source.headers().iter().map(|header| Block {
            source: self.source,
            header,
        })
    }
    pub(super) fn scalar_ranges(&self) -> &[(usize, usize)] {
        self.source.scalar_lines()
    }
    pub(super) fn scalars(&self) -> impl Iterator<Item = Scalar> {
        self.source.parsed().scalars().map(|(style, span)| Scalar {
            block: matches!(
                style,
                ryl_yaml_parser::ScalarStyle::Literal
                    | ryl_yaml_parser::ScalarStyle::Folded
            ),
            escaped: style == ryl_yaml_parser::ScalarStyle::DoubleQuoted,
            multiline: span.end.line() > span.start.line(),
            start: span
                .start
                .byte_offset()
                .expect("stored scalar has a byte offset"),
        })
    }
    pub(super) fn content_blank(&self, line: usize) -> bool {
        self.source.content_blank_lines().contains(&line)
    }
    /// The first nonblank line after `line`, and its leading spaces, or the line past the
    /// end.
    pub(super) fn next_text(&self, line: usize) -> (usize, Option<usize>) {
        (line + 1..)
            .zip(self.source.line_contents_from(line))
            .find(|(_, text)| !text.trim_matches([' ', '\t']).is_empty())
            .map_or((self.count() + 1, None), |(at, text)| {
                (at, Some(text.len() - text.trim_start_matches(' ').len()))
            })
    }
    /// Whether emptying the lines from `tab` on would take a block scalar whose header
    /// is on line `header`, and which has at most one line, to two or more. Its text
    /// starts `from` spaces in.
    pub(super) fn clip_depends_on_tab(
        &self,
        block: &Block<'_>,
        tab: usize,
        absorbed_from: usize,
    ) -> bool {
        let header = block.header.line;
        let from = block
            .indicator()
            .map_or(absorbed_from, |by| block.compact_indent() + by);
        let spaces = |line: &str| line.len() - line.trim_start_matches(' ').len();
        block.header.chomping.is_none()
            && !block.folded()
            && tab - header <= 2
            && self.count() - header >= 2
            && (header + 1..=tab)
                .zip(self.source.line_contents_from(header))
                .all(|(line, text)| {
                    if line == tab {
                        spaces(text) < from
                    } else {
                        spaces(text) == text.len()
                    }
                })
    }
    pub(super) fn blank_cr_lines(
        &self,
        block: &Block<'_>,
    ) -> impl Iterator<Item = usize> + '_ {
        let first = block.header.line;
        let last = block.end_line();
        let separator = block
            .header
            .span
            .end
            .byte_offset()
            .is_some_and(|at| self.source.text()[at..].starts_with(['#', '\t']));
        let final_line = self.count();
        let final_bare_cr = self
            .source
            .lines_from(final_line.saturating_sub(2))
            .next()
            .is_some_and(|(_, _, ending)| ending == "\r");
        self.source
            .lines_from(first)
            .map(|(index, text, ending)| (index + 1, text, ending))
            .take_while(move |&(line, text, _)| {
                separator
                    && (line <= last
                        || text.trim().is_empty()
                        || text.trim_start().starts_with('#'))
            })
            .filter_map(move |(line, text, ending)| {
                ((ending == "\r"
                    || (line == final_line && ending.is_empty() && final_bare_cr))
                    && !text.is_empty()
                    && text.trim_matches([' ', '\t']).is_empty())
                .then_some(line)
            })
    }
    pub(super) fn has_extra_spaces_before(
        &self,
        block: &Block<'_>,
        end: usize,
    ) -> bool {
        let indent = block.compact_indent() + block.indicator().unwrap_or(1);
        (block.header.line + 1..end)
            .any(|line| self.line(line).is_some_and(|text| text.bytes() > indent))
    }

    pub(super) fn tab_lines(
        &self,
        range: std::ops::RangeInclusive<usize>,
    ) -> impl Iterator<Item = usize> + '_ {
        range.filter(|&line| self.line(line).is_some_and(|line| line.blank_tabs()))
    }
    pub(super) fn line(&self, line: usize) -> Option<Line<'a>> {
        self.source.get_line(line - 1).map(|text| Line { text })
    }
}

pub(super) struct Scalar {
    pub(super) block: bool,
    pub(super) escaped: bool,
    pub(super) multiline: bool,
    pub(super) start: usize,
}

pub(super) struct Line<'a> {
    text: &'a str,
}

impl Line<'_> {
    pub(super) fn spaces(&self) -> bool {
        self.text.bytes().all(|ch| ch == b' ')
    }
    pub(super) fn bytes(&self) -> usize {
        self.text.len()
    }
    pub(super) fn blank_tabs(&self) -> bool {
        self.text.contains('\t') && self.text.trim_matches([' ', '\t']).is_empty()
    }
    pub(super) fn tab_led(&self) -> bool {
        self.text.starts_with('\t')
    }
    pub(super) fn document_marker(&self) -> bool {
        crate::rules::support::line_syntax::starts_with_document_marker(self.text)
    }
    pub(super) fn empty(&self) -> bool {
        self.text.is_empty()
    }
}

pub(super) struct Block<'a> {
    source: Analysis<'a>,
    pub(super) header: &'a Header,
}

impl Block<'_> {
    pub(super) fn end_line(&self) -> usize {
        self.header.span.end.line()
    }
    /// Whether this is a document's root node with an indentation indicator.
    pub(super) fn explicit_root(&self) -> bool {
        self.indicator().is_some()
            && self
                .source
                .parsed()
                .root_scalars
                .get(&self.header.span.start.index())
                == Some(&self.header.span.end.index())
    }
    pub(super) fn indicator(&self) -> Option<usize> {
        self.source
            .line_content(self.header.line - 1)
            .chars()
            .skip(self.header.column)
            .take_while(|ch| !ch.is_whitespace() && *ch != '#')
            .find_map(|ch| ch.to_digit(10))
            .map(|digit| digit as usize)
    }
    /// Whether the header follows its key or dash, whose column bounds the text.
    pub(super) fn keyed(&self) -> bool {
        self.source
            .line_content(self.header.line - 1)
            .chars()
            .take(self.header.column - 1)
            .any(|ch| ch != ' ')
    }
    pub(super) fn followed(&self) -> bool {
        self.header.span.end.byte_offset().is_some_and(|offset| {
            !self.source.text()[offset..]
                .trim_start_matches([' ', '\n', '\r'])
                .is_empty()
        })
    }
    pub(super) fn preceding_spaces(&self) -> bool {
        self.source
            .line_contents_from(self.header.line)
            .take(self.end_line() - 1 - self.header.line)
            .all(|line| line.bytes().all(|ch| ch == b' '))
    }
    pub(super) fn compact_indent(&self) -> usize {
        let line = self.source.line_content(self.header.line - 1);
        let mut rest = line.trim_start_matches(' ');
        let mut parent = line.len() - rest.len();
        while let Some(after) = rest
            .strip_prefix(['-', '?', ':'])
            .filter(|after| after.starts_with(' '))
        {
            parent = line.len() - rest.len();
            rest = after.trim_start_matches(' ');
        }
        let mut key = rest;
        // An anchor or tag may contain `:`, so skip node properties before looking for one.
        while let Some(after) = key.strip_prefix(['&', '!']) {
            key = after
                .trim_start_matches(|c| !matches!(c, ' ' | '\t'))
                .trim_start_matches([' ', '\t']);
        }
        if key
            .split(['|', '>'])
            .next()
            .is_some_and(|key| key.contains(": ") || key.contains(":\t"))
        {
            line.len() - rest.len()
        } else {
            parent
        }
    }
    pub(super) fn literal(&self) -> bool {
        self.source
            .line_content(self.header.line - 1)
            .chars()
            .nth(self.header.column - 1)
            == Some('|')
    }
    pub(super) fn following_blanks(&self) -> usize {
        self.source
            .line_contents_from(self.header.line)
            .take_while(|line| line.trim_matches(' ').is_empty())
            .count()
    }
    pub(super) fn next_token(&self) -> bool {
        self.source
            .get_line(self.end_line() - 1)
            .is_some_and(|line| {
                line.chars()
                    .take(self.header.span.end.col())
                    .all(|ch| ch == ' ')
                    && line.chars().nth(self.header.span.end.col()).is_some()
            })
    }
}

impl<'a> Blocks<'a> {
    pub(super) fn last(&self) -> Option<Block<'a>> {
        self.source.headers().last().map(|header| Block {
            source: self.source,
            header,
        })
    }
    pub(super) fn final_whitespace_width(&self) -> Option<usize> {
        self.source
            .text()
            .rsplit(['\n', '\r'])
            .next()
            .filter(|line| line.trim().is_empty())
            .map(str::len)
            .filter(|&width| width > 0)
    }
    pub(super) fn last_block_rooted(&self) -> bool {
        use ryl_yaml_parser::{Event, ScalarStyle};
        self.source
            .event_values()
            .zip(self.source.event_values().skip(1))
            .filter(|(_, event)| {
                matches!(
                    event,
                    Event::Scalar(_, ScalarStyle::Literal | ScalarStyle::Folded, ..)
                )
            })
            .last()
            .is_some_and(|(before, _)| matches!(before, Event::DocumentStart(..)))
    }
    pub(super) fn trailing_blanks(&self) -> usize {
        self.source
            .line_contents_from(0)
            .rev()
            .take_while(|line| line.trim_matches([' ', '\t']).is_empty())
            .take(2)
            .count()
    }
}

impl Block<'_> {
    pub(super) fn folded(&self) -> bool {
        self.source
            .line_content(self.header.line - 1)
            .chars()
            .nth(self.header.column - 1)
            == Some('>')
    }
    pub(super) fn header_position(&self) -> crate::rules::support::span_utils::BytePos {
        crate::rules::support::span_utils::BytePos::new(
            self.source.byte_line_starts()[self.header.line - 1],
        )
    }
}
