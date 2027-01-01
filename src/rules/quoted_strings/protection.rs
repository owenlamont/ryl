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
    bare_cr: HashSet<usize>,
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
    pub(crate) fn keeps_bare_cr(&self, line: usize) -> bool {
        self.bare_cr.contains(&line)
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

fn protected_scalar_lines(blocks: &Blocks<'_>, restyled: &Restyled) -> HashSet<usize> {
    blocks
        .scalars()
        .zip(blocks.scalar_ranges())
        .filter(|(scalar, _)| {
            scalar.block
                || (scalar.escaped
                    && scalar.multiline
                    && !restyled.contains(scalar.start))
        })
        .flat_map(|(_, &(start, last))| start..=last)
        .collect()
}

pub(crate) fn protection(
    source: Analysis<'_>,
    restyled: &Restyled,
) -> Option<Protection> {
    let blocks = Blocks::new(source);
    if !blocks.valid() {
        return None;
    }
    let mut protected = protected_scalar_lines(&blocks, restyled);
    let mut barriers = HashMap::new();
    let mut bare_cr = HashSet::new();
    let has_cr = source.text().contains('\r');
    let mut keep_blank_eof = false;
    let mut next = (0, None);
    for block in blocks.blocks() {
        protected.remove(&block.header.line);
        if has_cr && block.indicator().is_some() {
            // The reference parser can reject consecutive bare CRs after an explicit block header.
            bare_cr.extend(blocks.blank_cr_lines(&block));
        }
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
            } else if line == block.end_line()
                && let Some(tabs) = blocks.line(line).filter(input::Line::blank_tabs)
                && block.next_token()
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
                let marker =
                    blocks.line(text).is_some_and(|line| line.document_marker());
                let separates_blank_content = (spaces.is_none() || marker)
                    && block.indicator().is_none()
                    && block.preceding_spaces()
                    && blocks.has_extra_spaces_before(&block, line);
                let protects_clip =
                    blocks.clip_depends_on_tab(&block, line, absorbed_from);
                if marker && protects_clip {
                    protected.extend(blocks.tab_lines(line..=text - 1));
                } else if block.header.chomping == Some('+')
                    || (absorbs && !dropped)
                    || separates_blank_content
                {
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
                } else if protects_clip {
                    // Clipping keeps one break once a scalar with no text has two
                    // lines, and each tab-only line emptied here becomes one of them.
                    let ends = Barrier {
                        text,
                        spaces,
                        from: absorbed_from,
                        gap: None,
                    };
                    barriers.extend(
                        blocks
                            .tab_lines(line..=blocks.count())
                            .map(|line| (line, ends)),
                    );
                }
            }
        }
    }
    Some(Protection {
        lines: protected,
        bare_cr,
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
    TrimFrom(usize),
    Refuse,
}

pub(crate) fn final_blank(source: Analysis<'_>, retains_bare_cr: bool) -> FinalBlank {
    let blocks = Blocks::new(source);
    let line = blocks
        .line(blocks.count())
        .expect("a document with a missing end is nonempty");
    blocks
        .blocks()
        .find_map(|block| {
            if retains_bare_cr
                && block.indicator().is_some()
                && !block.explicit_root()
                && blocks
                    .blank_cr_lines(&block)
                    .any(|line| line == blocks.count())
            {
                return Some(FinalBlank::Keep);
            }
            if block.header.line < blocks.count()
                && block.end_line() >= blocks.count()
                && line.spaces()
                && block.indicator().is_none()
                && block.preceding_spaces()
                && blocks.has_extra_spaces_before(&block, blocks.count() + 1)
            {
                // A marker makes the reference parser treat extra spaces as content.
                return Some(FinalBlank::TrimFrom(block.header.line + 1));
            }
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
                FinalBlank::TrimFrom(blocks.count())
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
