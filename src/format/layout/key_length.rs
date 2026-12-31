use std::collections::{BTreeMap, BTreeSet};

use super::{Piece, pieces::PlanEdit};
use crate::rules::support::span_utils::BytePos;
use crate::text_version::{Analysis, edits::Edit, lexical::Kind};

/// YAML's limit on an implicit key.
pub(crate) const MAX_KEY_CHARACTERS: usize = 1024;

/// Measures the implicit keys that could outgrow the limit, from the pieces a plan writes.
pub(super) struct Widths<'a> {
    input: Analysis<'a>,
    /// The source bytes of each key's start and `:`.
    keys: Vec<(usize, usize)>,
    /// The characters written before each key's start, and before its `:`.
    starts: BTreeMap<usize, Option<usize>>,
    colons: BTreeMap<usize, usize>,
    /// The source byte written up to, and the characters written.
    read: usize,
    written: usize,
}

impl<'a> Widths<'a> {
    pub(super) fn new(input: Analysis<'a>, edits: &[PlanEdit]) -> Self {
        let keys = growing_keys(input, edits);
        Self {
            input,
            starts: keys.iter().map(|&(start, _)| (start, None)).collect(),
            colons: keys.iter().map(|&(_, colon)| (colon, 0)).collect(),
            keys,
            read: 0,
            written: 0,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub(super) fn write(&mut self, piece: Piece<'_>) {
        match piece {
            // Spaces at a key's first byte go before the key.
            Piece::Spaces(count) => {
                if let Some(Some(start)) = self.starts.get_mut(&self.read) {
                    *start = self.written + count;
                }
            }
            Piece::Text(text) => self.read(text),
        }
        self.written += piece.char_count();
    }

    /// Places each key bound in `text`, when `text` is a slice of the source.
    fn read(&mut self, text: &str) {
        let source = self.input.text();
        let from = (text.as_ptr() as usize).wrapping_sub(source.as_ptr() as usize);
        if from > source.len() {
            return;
        }
        self.read = from + text.len();
        let at = |byte| self.written + self.input.character_count(from..byte);
        for (&byte, start) in self.starts.range_mut(from..=self.read) {
            start.get_or_insert_with(|| at(byte));
        }
        for (&byte, colon) in self.colons.range_mut(from..self.read) {
            *colon = at(byte);
        }
    }

    pub(super) fn overlong(&self) -> Option<usize> {
        self.keys
            .iter()
            .find(|(start, colon)| {
                self.starts[start].is_some_and(|start| {
                    self.colons[colon] > start + MAX_KEY_CHARACTERS
                })
            })
            .map(|&(start, _)| start)
    }
}

/// Each implicit key that could outgrow the limit. Indentation cannot widen a key on one
/// line, so its bytes and its edits' bytes bound its characters. Outside flow collections
/// only quotes widen a key, and the quote pass bounds those.
fn growing_keys(input: Analysis<'_>, edits: &[PlanEdit]) -> Vec<(usize, usize)> {
    if !input.parsed().has_flow_collections {
        return Vec::new();
    }
    let could_outgrow = |start: usize, colon: usize| {
        let added = || {
            let first = edits.partition_point(|edit| edit.0.get() < start);
            edits[first..]
                .iter()
                .take_while(|edit| edit.0.get() <= colon)
                .map(|edit| edit.2.len())
                .sum::<usize>()
        };
        colon - start > MAX_KEY_CHARACTERS
            || input.text()[start..colon].contains(['\n', '\r'])
            || colon - start + added() > MAX_KEY_CHARACTERS
    };
    implicit_keys(input)
        .filter(|&(start, colon)| could_outgrow(start, colon))
        .collect()
}

/// The source bytes of each implicit key's start and `:`, an inner key before the key
/// holding it.
fn implicit_keys(input: Analysis<'_>) -> impl Iterator<Item = (usize, usize)> {
    let mut depth = 0;
    let mut open = Vec::new();
    input
        .tokens()
        .bytes()
        .filter_map(move |(start, end, kind)| {
            match kind {
                Kind::FlowSequenceStart | Kind::FlowMappingStart => depth += 1,
                Kind::FlowSequenceEnd | Kind::FlowMappingEnd => depth -= 1,
                Kind::Key if start == end => open.push((depth, start)),
                Kind::Value => {
                    return open
                        .pop_if(|&mut (at, _)| at == depth)
                        .map(|(_, key)| (key, start));
                }
                _ => {}
            }
            None
        })
}

/// The starts of the `edits`, given in document order, that would take an implicit key
/// past the limit, counting the key's other edits.
pub(crate) fn overlong_key_edits<'e>(
    input: Analysis<'_>,
    edits: impl Iterator<Item = &'e Edit>,
) -> BTreeSet<BytePos> {
    let growth: Vec<_> = edits
        .map(|(start, end, text)| {
            let before = input.character_count(start.get()..end.get());
            (
                *start,
                text.chars().count().cast_signed() - before.cast_signed(),
            )
        })
        .collect();
    let mut refused = BTreeSet::new();
    if growth.iter().all(|&(_, added)| added <= 0) {
        return refused;
    }
    for (start, colon) in implicit_keys(input) {
        let first = growth.partition_point(|(at, _)| at.get() < start);
        let last = growth.partition_point(|(at, _)| at.get() < colon);
        let mut room = MAX_KEY_CHARACTERS.cast_signed()
            - input.character_count(start..colon).cast_signed();
        for &(at, added) in &growth[first..last] {
            if added > room {
                refused.insert(at);
            } else if !refused.contains(&at) {
                room -= added;
            }
        }
    }
    refused
}
