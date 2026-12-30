use super::{Config, input::Initial};
use crate::format::layout::Permission;
use crate::rules::support::span_utils::BytePos;

pub(crate) struct RetainedKey(super::input::Key);

impl RetainedKey {
    pub(super) const fn new(initial: super::input::Key) -> Self {
        Self(initial)
    }
    pub(crate) fn selected(
        mut self,
        projection: &crate::format::layout::projection::Projection,
    ) -> Self {
        self.0.separated |=
            self.0.present && projection.delta_at(self.after().get()) > 0;
        self
    }
    pub(crate) const fn present(&self) -> bool {
        self.0.present
    }
    pub(crate) const fn separated(&self) -> bool {
        self.0.separated
    }
    pub(crate) const fn at(&self) -> BytePos {
        BytePos::new(self.0.at)
    }
    pub(crate) fn after(&self) -> BytePos {
        BytePos::new(self.0.at + usize::from(self.0.present))
    }
}

/// How `ryl format` ends a flow collection.
#[derive(Clone, Copy)]
pub(crate) struct Ends {
    /// Whether the inside of `{}` is padded.
    pub(crate) padded: bool,
    /// Whether a trailing comma that ends its line stays.
    pub(crate) keeps_comma: bool,
}

pub(crate) struct Guarantees<'a> {
    spaced: bool,
    ends: Option<Ends>,
    permission: Permission<'a>,
}

impl<'a> Guarantees<'a> {
    pub(crate) fn new(
        config: Option<Config>,
        ends: Option<Ends>,
        permission: Permission<'a>,
    ) -> Self {
        Self {
            ends,
            spaced: config == Some(Config::format()),
            permission,
        }
    }

    fn spaces(&self, at: usize) -> bool {
        self.spaced
            && self
                .permission
                .allows(BytePos::new(at), BytePos::new(at + 1))
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Context {
    follows: bool,
    adjacent: bool,
}

impl Context {
    pub(super) fn select(
        initial: Initial<'_>,
        end: Option<usize>,
        key_end: Option<usize>,
        guarantees: Option<&Guarantees<'_>>,
    ) -> Self {
        let spaced = |at| guarantees.is_some_and(|guarantees| guarantees.spaces(at));
        let follows = end
            .and_then(|end| initial.following(end))
            .is_some_and(|(at, gap)| gap == 0 || spaced(at));
        let ends = guarantees.and_then(|guarantees| guarantees.ends);
        let adjacent = key_end
            .and_then(|end| initial.adjacent(end, ends))
            .is_some_and(|(at, next)| {
                !(next.is_whitespace()
                    || next == '}' && ends.is_some_and(|ends| ends.padded))
                    && (matches!(next, ',' | ']' | '}' | '#') || !spaced(at))
            });
        Self { follows, adjacent }
    }

    pub(crate) const fn follows(self) -> bool {
        self.follows
    }

    pub(crate) const fn adjacent(self) -> bool {
        self.adjacent
    }
}
