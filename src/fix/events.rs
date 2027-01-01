use ryl_yaml_parser::Event;

use crate::rules::support::yaml_version::Readers;
use crate::rules::trailing_spaces;
use crate::text_version::{Analysis, TextVersion};

fn repair_events_match(original: &str, repaired: &str) -> bool {
    let before = TextVersion::new(original);
    let after = TextVersion::new(repaired);
    representation_matches(before.analysis(), after.analysis())
}

#[doc(hidden)]
#[must_use]
/// # Panics
/// Panics if either input lacks a complete parse.
pub fn format_events_match(original: &str, formatted: &str) -> bool {
    let before = TextVersion::new(original);
    let after = TextVersion::new(formatted);
    if format_events_match_with_analysis(before.analysis(), after.analysis()) {
        return true;
    }
    let normalize = |text: &str| {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        trailing_spaces::fix(&text).unwrap_or(text)
    };
    non_ascii_marker(formatted).is_none()
        && repair_events_match(&normalize(original), &normalize(formatted))
}

pub(crate) fn format_events_match_with_analysis(
    original: Analysis<'_>,
    formatted: Analysis<'_>,
) -> bool {
    non_ascii_marker(formatted.text()).is_none()
        && representation_matches(original, formatted)
}

/// The first non-ASCII whitespace after a document marker, which the reference parser's
/// marker lookahead accepts.
pub(crate) fn non_ascii_marker(formatted: &str) -> Option<usize> {
    const BLOCK: usize = 256;
    let bytes = formatted.as_bytes();
    let follows_marker = |at: usize| {
        ["---", "..."]
            .iter()
            .find_map(|marker| bytes[..at].strip_suffix(marker.as_bytes()))
            .map(|before| before.trim_suffix("\u{feff}".as_bytes()))
            .is_some_and(|before| matches!(before.last(), None | Some(b'\n' | b'\r')))
            && formatted[at..]
                .starts_with(|ch: char| ch.is_whitespace() || ch == '\u{feff}')
    };
    bytes
        .chunks(BLOCK)
        .enumerate()
        .filter(|(_, block)| !block.is_ascii())
        .find_map(|(index, block)| {
            (index * BLOCK..)
                .zip(block)
                .find(|&(at, byte)| !byte.is_ascii() && follows_marker(at))
        })
        .map(|(at, _)| at)
}

pub(crate) fn marker_refusal(text: &str) -> crate::text_version::Refusal {
    crate::text_version::Refusal {
        at: non_ascii_marker(text).unwrap_or(0),
        reason: "parsers disagree on a document marker before a Unicode space",
    }
}

pub(super) fn representation_matches(
    before: Analysis<'_>,
    after: Analysis<'_>,
) -> bool {
    assert!(
        before.parsed().valid && after.parsed().valid,
        "repair operands have complete parses"
    );
    let significant = |event: &Event<'_>| {
        !matches!(
            event,
            Event::Comment(..) | Event::StreamStart | Event::StreamEnd
        )
    };
    let mut left = before
        .event_iter()
        .map(|(event, _)| event)
        .filter(significant);
    let mut right = after
        .event_iter()
        .map(|(event, _)| event)
        .filter(significant);
    let mut comparison = EventComparison::default();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) => {
                if !comparison.matches(&a, &b) {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

#[derive(Default)]
struct EventComparison {
    readers: Readers,
}

impl EventComparison {
    pub(crate) fn matches(&mut self, a: &Event<'_>, b: &Event<'_>) -> bool {
        if let Event::DocumentStart(_, version) = a {
            self.readers = Readers::of(
                version.map(crate::rules::support::yaml_version::event_version),
                crate::config::TargetVersion::Yaml12,
            );
        }
        a == b
            || normalized_event(a.clone(), self.readers)
                == normalized_event(b.clone(), self.readers)
    }
}

fn normalized_event(mut event: Event<'_>, readers: Readers) -> Event<'_> {
    use ryl_yaml_parser::{ScalarStyle, StructureStyle};
    match &mut event {
        Event::DocumentStart(explicit, _) => *explicit = false,
        Event::SequenceStart(style, ..) | Event::MappingStart(style, ..) => {
            *style = StructureStyle::Block;
        }
        Event::Scalar(value, style, _, tag)
            if *style != ScalarStyle::Plain
                || tag.is_some()
                || crate::text_version::model::resolves_to_string_for(
                    readers, value,
                ) =>
        {
            *style = ScalarStyle::DoubleQuoted;
        }
        _ => {}
    }
    event
}
