mod input;

use super::Restyled;
use crate::text_version::Analysis;
use input::{Block, Blocks};
use std::collections::{HashMap, HashSet};

/// The text a block scalar takes in once the tab-only line between them is emptied, if
/// that text is indented by `from` spaces or more. With no text below, the emptied line
/// itself joins the scalar. So does each blank line that stays from line `gap`, where
/// the scalar's blank lines start, to the text.
#[derive(Clone, Copy)]
pub(crate) struct Barrier {
    pub(crate) text: usize,
    pub(crate) spaces: Option<usize>,
    pub(crate) from: usize,
    pub(crate) gap: Option<usize>,
}

pub(crate) struct Protection {
    lines: HashSet<usize>,
    /// Each tab-only line that ends a block scalar and cannot always be emptied.
    barriers: HashMap<usize, Barrier>,
    keep_blank_eof: bool,
}

impl Protection {
    pub(crate) fn barrier(&self, line: usize) -> Option<Barrier> {
        self.barriers.get(&line).copied()
    }
    pub(crate) fn line(&self, line: usize) -> bool {
        self.lines.contains(&line)
    }
    pub(crate) const fn keep_blank_eof(&self) -> bool {
        self.keep_blank_eof
    }
}

fn scanner_indent(block: &Block<'_>) -> usize {
    block.header.span.indent.unwrap_or_else(|| {
        if block.header.span.is_empty()
            || block.header.span.start.line() == block.header.line
        {
            usize::MAX
        } else {
            block.header.span.start.col()
        }
    })
}

pub(crate) fn protection(
    source: Analysis<'_>,
    restyled: &Restyled,
) -> Option<Protection> {
    let blocks = Blocks::new(source);
    if !blocks.valid() {
        return None;
    }
    let mut protected = HashSet::new();
    for (scalar, &(start, last)) in blocks.scalars().zip(blocks.scalar_ranges()) {
        if scalar.block
            || (scalar.escaped && scalar.multiline && !restyled.contains(scalar.start))
        {
            protected.extend(start..=last);
        }
    }
    let mut barriers = HashMap::new();
    let mut keep_blank_eof = false;
    let mut next = (0, None);
    for block in blocks.blocks() {
        protected.remove(&block.header.line);
        let indent = scanner_indent(&block);
        let absorbed_from = if indent == usize::MAX {
            block.compact_indent() + 1
        } else {
            indent
        };
        for line in block.header.line + 1..=block.end_line() {
            if blocks.line(line).is_some_and(|text| {
                text.bytes() <= indent && text.spaces() && !blocks.content_blank(line)
            }) {
                protected.remove(&line);
                if block.header.chomping == Some('+')
                    && line == blocks.count()
                    && !blocks.ends_in_break()
                {
                    keep_blank_eof = true;
                }
            } else if let Some(tabs) = blocks.line(line).filter(input::Line::blank_tabs)
            {
                if next.0 <= line {
                    next = blocks.next_text(line);
                }
                let (text, spaces) = next;
                // Emptied, the separator between a scalar with no text and the text below
                // it becomes one more of the scalar's lines, unless the scalar is folded
                // or the line is its only one.
                let dropped = tabs.tab_led() && block.keyed();
                let absorbs = indent == usize::MAX
                    && block.header.chomping != Some('-')
                    && spaces.is_some();
                if block.header.chomping == Some('+') || (absorbs && !dropped) {
                    protected.insert(line);
                } else if spaces.is_some() {
                    let from = absorbed_from;
                    let first = block.header.line + 1;
                    let gap = (absorbs
                        && !block.folded()
                        && (first, text) != (line, line + 1))
                        .then_some(first);
                    barriers.insert(
                        line,
                        Barrier {
                            text,
                            spaces,
                            from,
                            gap,
                        },
                    );
                } else if block.header.chomping.is_none()
                    && !block.folded()
                    && blocks.blank_through(
                        block.header.line,
                        line,
                        block
                            .indicator()
                            .map_or(absorbed_from, |by| block.compact_indent() + by),
                    )
                {
                    // Clipping keeps one break once a scalar with no text has two
                    // lines, and each tab-only line emptied here becomes one of them.
                    let ends = Barrier {
                        text,
                        spaces,
                        from: absorbed_from,
                        gap: None,
                    };
                    barriers
                        .extend(blocks.tab_lines_from(line).map(|line| (line, ends)));
                }
            }
        }
    }
    Some(Protection {
        lines: protected,
        barriers,
        keep_blank_eof,
    })
}

pub(crate) fn content_blank_lines(source: Analysis<'_>) -> HashSet<usize> {
    let blocks = Blocks::new(source);
    let mut content = HashSet::new();
    for block in blocks.blocks() {
        let blank_only = block.followed()
            && block.header.line < block.end_line()
            && block.preceding_spaces();
        let indent = if block.explicit_root() {
            scanner_indent(&block)
        } else if blank_only {
            block.compact_indent() + block.indicator().unwrap_or(1)
        } else {
            continue;
        };
        for line in block.header.line + 1..=block.end_line() {
            if blocks
                .line(line)
                .is_some_and(|text| text.bytes() > indent && text.spaces())
            {
                content.insert(line);
            }
        }
    }
    content
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FinalBlank {
    Keep,
    Trim,
    Refuse,
}

pub(crate) fn final_blank(source: Analysis<'_>) -> FinalBlank {
    let blocks = Blocks::new(source);
    let line = blocks
        .line(blocks.count())
        .expect("a document with a missing end is nonempty");
    blocks
        .blocks()
        .find_map(|block| {
            if block.header.line >= blocks.count()
                || block
                    .end_line()
                    .saturating_sub(usize::from(block.header.span.end.col() == 0))
                    != blocks.count()
                || line.empty()
                || !line.spaces()
            {
                return None;
            }
            Some(if line.bytes() <= scanner_indent(&block) {
                FinalBlank::Trim
            } else if block.explicit_root() && block.header.chomping.is_some() {
                FinalBlank::Refuse
            } else {
                FinalBlank::Keep
            })
        })
        .unwrap_or(FinalBlank::Keep)
}

pub(crate) struct Preserved(Vec<bool>);

impl Preserved {
    pub(crate) fn line(&self, line: usize) -> bool {
        self.0[line]
    }
}

pub(crate) fn preserved_lines(
    source: Analysis<'_>,
    empty: &crate::rules::empty_lines::BlankLines<'_>,
) -> Option<Preserved> {
    Blocks::new(source)
        .valid()
        .then(|| preserved_lines_so_far(source, empty))
}

/// [`preserved_lines`], from the scalars before a syntax error too.
pub(crate) fn preserved_lines_so_far(
    source: Analysis<'_>,
    empty: &crate::rules::empty_lines::BlankLines<'_>,
) -> Preserved {
    let blocks = Blocks::new(source);
    let mut protected = vec![false; blocks.count()];
    for &(start, last) in blocks.scalar_ranges() {
        let end = last.min(protected.len());
        let start = start.saturating_sub(1).min(end);
        protected[start..end].fill(true);
    }
    for block in blocks.blocks() {
        let blank_only_literal = block.literal()
            && block.header.chomping.is_none()
            && block.following_blanks() >= 2;
        if block.header.chomping == Some('+') || blank_only_literal {
            continue;
        }
        let last = block.end_line()
            - usize::from(
                block.header.span.end.col() == 0
                    || block.header.span.is_empty()
                    || block.next_token(),
            );
        for line in (block.header.line + 1..=last)
            .rev()
            .take_while(|line| empty.empty(*line - 1))
        {
            *protected
                .get_mut(line - 1)
                .expect("parsed scalar line belongs to the source line table") = false;
        }
    }
    Preserved(protected)
}

pub(crate) fn may_turn_ambiguous(source: Analysis<'_>) -> bool {
    Blocks::new(source).blocks().any(|block| {
        block.header.chomping == Some('+') || block.leading_blank_has_whitespace()
    })
}

pub(crate) fn drops_final_break(source: Analysis<'_>) -> bool {
    let blocks = Blocks::new(source);
    let Some(width) = blocks.final_whitespace_width() else {
        return false;
    };
    blocks.last_block_rooted()
        && blocks.last().is_some_and(|block| {
            block.header.chomping == Some('+')
                && block.end_line() >= blocks.count()
                && block.header.line + 1 < blocks.count()
                && block.indicator().is_some_and(|digit| width < digit)
        })
}

pub(crate) fn folded_tail(
    source: Analysis<'_>,
) -> Option<crate::rules::support::span_utils::BytePos> {
    let blocks = Blocks::new(source);
    if blocks.ends_in_break() {
        return None;
    }
    let blank = blocks
        .line(blocks.count().max(1))
        .is_some_and(|line| line.spaces());
    if !blank || blocks.trailing_blanks() != 2 {
        return None;
    }
    blocks
        .last()
        .filter(|block| block.folded() && block.end_line() >= blocks.count())
        .map(|block| block.header_position())
}
