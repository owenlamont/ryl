//! Where a mapping key with no text is written: the parser places one absent after a `?` at
//! the next token, which may belong to another entry or document.

use std::cell::LazyCell;

use ryl_yaml_parser::{Event, Marker, Span, SpannedEventReceiver};

use crate::text_version::{Analysis, lexical::Kind};

/// The positions of one kind of indicator, in document order.
#[derive(Default)]
pub(crate) struct Marks(pub(crate) Vec<Marker>);

impl Marks {
    /// The first mark from the end of `previous` to the start of `node`, the event after it.
    pub(crate) fn between(&self, previous: Span, node: Span) -> Option<Marker> {
        let first = self
            .0
            .partition_point(|mark| mark.index() < previous.end.index());
        let mark = self.0.get(first).copied();
        mark.filter(|mark| mark.index() <= node.start.index())
    }

    /// `key`, or its own `?` when it has no text; these are the question marks.
    pub(crate) fn place(&self, previous: Span, key: Span) -> Span {
        let mark = self.between(previous, key).filter(|_| key.is_empty());
        mark.map_or(key, Span::empty)
    }
}

/// Feeds `input` to `receiver`, with each key that has no text at its own `?`.
pub(crate) fn receive_placed_keys<'a, R: SpannedEventReceiver<'a>>(
    input: Analysis<'a>,
    receiver: &mut R,
    expects_key: impl Fn(&R) -> bool,
) {
    let question_marks = LazyCell::new(|| {
        let tokens = input.tokens().iter(input.text());
        let explicit =
            tokens.filter(|(span, kind)| *kind == Kind::Key && !span.is_empty());
        Marks(explicit.map(|(span, _)| span.start).collect())
    });
    let mut previous = Span::default();
    for (event, span) in input.event_iter() {
        if matches!(event, Event::Comment(..)) {
            continue;
        }
        let absent = span.is_empty()
            && matches!(event, Event::Scalar(..))
            && expects_key(receiver);
        let key = absent.then(|| question_marks.place(previous, span));
        receiver.on_event(event, key.unwrap_or(span));
        previous = span;
    }
}
