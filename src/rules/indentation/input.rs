use crate::format::layout::VirtualLine;

#[derive(Clone, Copy)]
pub(super) struct MappingSite {
    line: usize,
    column: usize,
}

impl MappingSite {
    pub(super) fn observe(start: ryl_yaml_parser::Marker) -> Self {
        Self {
            line: start.line() - 1,
            column: start.col(),
        }
    }

    pub(super) const fn line(self) -> usize {
        self.line
    }

    pub(super) const fn column(self) -> usize {
        self.column
    }
}

#[derive(Clone, Copy)]
pub(super) struct Initial<'a> {
    text: &'a str,
    starts: &'a [usize],
    lines: Option<&'a [VirtualLine<'a>]>,
}

impl<'a> Initial<'a> {
    pub(super) fn source_leading(self, at: usize) -> bool {
        let first = self.text[..at].rfind(['\n', '\r']).map_or(0, |at| at + 1);
        self.text[first..at]
            .trim_matches([' ', '\t', '\u{feff}'])
            .is_empty()
    }

    pub(super) fn scalar(self, token: &super::Token) -> ScalarShape<'a> {
        ScalarShape {
            buffer: self.text,
            range: token.start..token.end,
        }
    }
    pub(super) fn new(text: &'a str, starts: &'a [usize]) -> Self {
        Self {
            text,
            starts,
            lines: None,
        }
    }

    pub(super) fn projected(mut self, lines: &'a [VirtualLine<'a>]) -> Self {
        self.lines = Some(lines);
        self
    }

    pub(super) fn len(self) -> usize {
        self.starts.len()
    }

    pub(super) fn projected_len(self) -> usize {
        self.lines.expect("target input has projected lines").len()
    }

    pub(super) fn scalar_body_indent(self, index: usize) -> Option<usize> {
        let start = self.starts[index];
        let indent = super::count_spaces(self.text, start);
        (!super::char_at(self.text, start + indent).is_some_and(super::is_break))
            .then_some(indent)
    }

    pub(super) fn continuation_indent(self, index: usize) -> Option<usize> {
        let line = &self.lines.expect("target input has projected lines")[index];
        line.content_characters()
            // YAML indents with spaces and separates with tabs; any other space is text.
            .position(|ch| !matches!(ch, ' ' | '\t' | '\n' | '\r'))
            .map(|leading| line.prefix + leading)
    }

    pub(super) fn quoted(self, token: &super::Token) -> bool {
        self.text[token.start..].starts_with(['"', '\''])
    }

    /// Whether `line` of the quoted `token` would be a comment, a document marker or the
    /// start of a block collection on its own.
    pub(super) fn may_be_structure(
        self,
        token: &super::Token,
        line: usize,
        indent: usize,
    ) -> bool {
        use ryl_yaml_parser::{Scanner, StrInput, TokenType};
        let content = self.text[self.starts[line]..token.end - 1]
            .trim_start_matches([' ', '\t', '\r', '\n']);
        let content = content.split(['\n', '\r']).next().unwrap_or_default();
        let marker =
            indent == 0 && ["---", "..."].iter().any(|m| content.starts_with(m));
        if marker || content.starts_with('#') {
            return true;
        }
        Scanner::new(StrInput::new(content))
            .map_while(Result::ok)
            .any(|token| {
                matches!(
                    token.token_type(),
                    TokenType::BlockMappingStart | TokenType::BlockSequenceStart
                )
            })
    }

    pub(super) fn empty_tail(self, index: usize) -> bool {
        let line = &self.lines.expect("target input has projected lines")[index];
        line.ending.is_empty() && line.body.is_empty() && !line.bom
    }

    pub(super) fn diagnostic_bom(self, index: usize) -> bool {
        self.text[..self.starts[index]].ends_with('\u{feff}')
    }

    pub(super) fn block_column(self, at: usize) -> isize {
        let start = self.text[..at].rfind(['\n', '\r']).map_or(0, |at| at + 1);
        super::to_isize(
            self.text[start..at]
                .chars()
                .filter(|&ch| ch != '\u{feff}')
                .count(),
        )
    }

    pub(super) fn origin(self, index: usize) -> Option<usize> {
        let lines = self.lines.expect("target input has projected lines");
        lines.get(index).map(|line| line.origin)
    }

    pub(super) fn prefix(self, index: usize) -> usize {
        self.lines.expect("target input has projected lines")[index].prefix
    }
}

pub(super) struct ScalarShape<'a> {
    buffer: &'a str,
    range: std::ops::Range<usize>,
}

impl ScalarShape<'_> {
    pub(super) fn indentation_indicator(&self) -> Option<isize> {
        self.buffer[self.range.start + 1..]
            .bytes()
            .take_while(|&byte| byte.is_ascii_digit() || matches!(byte, b'+' | b'-'))
            .find(u8::is_ascii_digit)
            .map(|digit| isize::from(digit - b'0'))
    }

    pub(super) fn clipped_literal(&self) -> bool {
        self.buffer[self.range.start..]
            .strip_prefix('|')
            .is_some_and(|rest| {
                !rest
                    .trim_start_matches(|ch: char| ch.is_ascii_digit())
                    .starts_with(['+', '-'])
            })
    }

    pub(super) fn trailing_breaks(&self) -> usize {
        let from = self.buffer[..self.range.start]
            .char_indices()
            .next_back()
            .map_or(0, |(at, _)| at);
        self.buffer[from..self.range.end]
            .char_indices()
            .rev()
            .take_while(|(_, ch)| {
                matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
            })
            .filter(|(at, ch)| {
                *ch == '\n'
                    || (*ch == '\r' && !self.buffer[from + at + 1..].starts_with('\n'))
            })
            .count()
    }
}
