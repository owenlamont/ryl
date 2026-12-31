use std::collections::BTreeMap;

use super::{Piece, pieces::PlanEdit};
use crate::text_version::{Analysis, lexical::Kind};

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
    let mut depth = 0;
    let mut open = Vec::new();
    let mut keys = Vec::new();
    for (start, end, kind) in input.tokens().bytes() {
        match kind {
            Kind::FlowSequenceStart | Kind::FlowMappingStart => depth += 1,
            Kind::FlowSequenceEnd | Kind::FlowMappingEnd => depth -= 1,
            Kind::Key if start == end => open.push((depth, start)),
            Kind::Value => keys.extend(
                open.pop_if(|&mut (at, _)| at == depth)
                    .map(|(_, key)| (key, start))
                    .filter(|&(key, colon)| could_outgrow(key, colon)),
            ),
            _ => {}
        }
    }
    keys
}
