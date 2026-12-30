#[derive(Clone, Copy)]
pub(super) struct Initial<'a> {
    buffer: &'a str,
}

pub(super) struct Key {
    pub(super) at: usize,
    pub(super) present: bool,
    pub(super) separated: bool,
}

impl Key {
    pub(super) fn observe(buffer: &str, end: usize) -> Self {
        let rest = &buffer[end..];
        let at = end
            + rest
                .find(|ch| !matches!(ch, ' ' | '\t' | '\n' | '\r'))
                .unwrap_or(rest.len());
        let present = buffer[at..].starts_with(':');
        let separated = present && {
            let after = &buffer[at + 1..];
            let trailing_comma = after
                .strip_prefix(',')
                .is_some_and(|rest| rest.trim_start().starts_with([']', '}']));
            trailing_comma || after.starts_with([' ', '\t', '\n', '\r'])
        };
        Self {
            at,
            present,
            separated,
        }
    }
}

impl<'a> Initial<'a> {
    pub(super) const fn new(buffer: &'a str) -> Self {
        Self { buffer }
    }

    pub(super) fn following(self, end: usize) -> Option<(usize, usize)> {
        let rest = &self.buffer[end..];
        let gap = rest.len() - rest.trim_start_matches(' ').len();
        rest[gap..].starts_with(':').then_some((end + gap, gap))
    }

    pub(super) fn adjacent(
        self,
        end: usize,
        ends: Option<super::Ends>,
    ) -> Option<(usize, char)> {
        let rest = &self.buffer[end..];
        let token = next_token(rest);
        let after = token.strip_prefix(':')?;
        let at = end + rest.len() - token.len();
        let Some(ends) = ends else {
            return after.chars().next().map(|next| (at, next));
        };
        // The formatter closes the gap to a `,` or bracket and drops a trailing comma.
        let below = after.trim_start_matches([' ', '\t']);
        let below = below
            .strip_prefix(',')
            .filter(|rest| next_token(rest).starts_with([']', '}']))
            .map(|rest| rest.trim_start_matches([' ', '\t']))
            .filter(|rest| !ends.keeps_comma || rest.starts_with([']', '}']))
            .unwrap_or(below);
        let next = match below.chars().next() {
            Some(next @ (',' | ']' | '}')) => next,
            _ if below.len() < after.len() => ' ',
            _ => after.chars().next().unwrap_or(' '),
        };
        Some((at, next))
    }
}

fn next_token(mut rest: &str) -> &str {
    loop {
        rest = rest.trim_start_matches([' ', '\t', '\r', '\n']);
        let Some(comment) = rest.strip_prefix('#') else {
            return rest;
        };
        rest = comment.find(['\r', '\n']).map_or("", |eol| &comment[eol..]);
    }
}
