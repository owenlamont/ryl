use super::{Config, QuoteStyle, Spelling, quote_style};
use ryl_yaml_parser::ScalarStyle;

#[derive(Clone, Copy)]
pub(super) struct Initial<'a> {
    pub(super) style: ScalarStyle,
    content: &'a str,
}

impl<'a> Initial<'a> {
    pub(super) fn new(source: &'a str, style: ScalarStyle) -> Self {
        let content = match quote_style(style) {
            Some(_) => &source[1..source.len() - 1],
            None => source,
        };
        Self { style, content }
    }

    pub(super) fn quotes(self) -> Option<QuoteStyle> {
        quote_style(self.style)
    }

    /// Whether double quotes carry an escape; the formatter ignores an escaped `"`.
    pub(super) fn escapes(self, config: &Config) -> bool {
        self.style == ScalarStyle::DoubleQuoted
            && self.content.match_indices('\\').any(|(at, _)| {
                config.avoid_escapes.is_none()
                    || !self.content[at + 1..].starts_with('"')
            })
    }

    pub(super) fn escape_exempt(self, config: &Config) -> bool {
        config.allow_double_quotes_for_escaping && self.escapes(config)
    }

    pub(super) fn multiline(self) -> bool {
        self.content.contains(['\n', '\r'])
    }

    pub(super) fn escaped_line_ending(self) -> bool {
        self.content.contains("\\\n") || self.content.contains("\\\r\n")
    }

    /// The content in `target` quotes, its line breaks kept.
    pub(super) fn requoted(self, target: QuoteStyle) -> Spelling {
        let text = match self.style {
            ScalarStyle::SingleQuoted => self.content.replace("''", "'"),
            ScalarStyle::DoubleQuoted => self.content.replace("\\\"", "\""),
            _ => self.content.to_owned(),
        };
        match target {
            QuoteStyle::Single => Spelling::quoted(&text, target),
            QuoteStyle::Double => {
                Spelling::double(&text.replace('\\', "\\\\").replace('"', "\\\""))
            }
        }
    }
}

pub(super) fn constrain_keys(
    input: crate::text_version::Analysis<'_>,
    replacements: &mut Vec<super::Replacement>,
    freeze_collections: bool,
) -> Vec<super::Violation> {
    use crate::rules::support::mapping_key_walker::Walker;
    use crate::text_version::lexical::Kind;
    use ryl_yaml_parser::Event;

    let buffer = input.text();
    let grows = |&(start, end, ref spelling): &super::Replacement| {
        spelling.as_str().chars().count()
            > buffer[start.get()..end.get()].chars().count()
    };
    if !replacements.iter().any(grows) {
        return Vec::new();
    }
    let mut indicators = input
        .tokens()
        .iter(buffer)
        .filter_map(|(span, kind)| matches!(kind, Kind::Key).then_some(span))
        .peekable();
    let mut walker = Walker::new();
    let mut keys = Vec::new();
    for (event, span) in input.event_iter() {
        let simple = if walker.expects_key()
            && matches!(
                event,
                Event::Scalar(..)
                    | Event::Alias(_)
                    | Event::SequenceStart(..)
                    | Event::MappingStart(..)
            ) {
            indicators
                .next_if(|key| key.start.index() <= span.start.index())
                .filter(|key| key.slice(buffer) != Some("?"))
        } else {
            None
        };
        match event {
            Event::Scalar(..) => {
                let collection_key = walker.any_metadata(|&simple| simple);
                if simple.is_some() || collection_key {
                    keys.push((
                        simple.map_or(span.start, |key| key.start),
                        super::marker_byte_offset(span.end).get(),
                        collection_key,
                    ));
                }
                walker.node();
            }
            Event::Alias(_) => {
                walker.node();
            }
            Event::MappingStart(..) => walker.enter_mapping((), simple.is_some()),
            Event::SequenceStart(..) => walker.enter_sequence(simple.is_some()),
            Event::MappingEnd | Event::SequenceEnd => walker.exit_container(),
            _ => {}
        }
    }
    let mut refusals = Vec::new();
    replacements.retain(|replacement| {
        if !grows(replacement) {
            return true;
        }
        let (start, end, spelling) = replacement;
        let after = spelling.as_str().chars().count();
        let before = keys.partition_point(|&(key, _, _)| super::marker_byte_offset(key).get() <= start.get());
        let Some(&(key, key_end, collection_key)) = before.checked_sub(1).map(|index| &keys[index]) else {
            return true;
        };
        if start.get() >= key_end {
            return true;
        }
        if collection_key && freeze_collections {
            refusals.push(super::Violation {
                line: key.line(), column: key.col() + 1,
                message: "cannot add quotes inside an implicit collection key; use an explicit `?` key".to_owned(),
            });
            return false;
        }
        let key_start = super::marker_byte_offset(key).get();
        let characters = buffer[key_start..start.get()].chars().count()
            + after + buffer[end.get()..key_end].chars().count();
        if characters <= crate::format::layout::MAX_KEY_CHARACTERS {
            return true;
        }
        refusals.push(super::Violation {
            line: key.line(), column: key.col() + 1,
            message: "cannot add required quotes: the implicit key would exceed 1024 characters; shorten the key or use an explicit `?` key".to_owned(),
        });
        false
    });
    refusals
}
