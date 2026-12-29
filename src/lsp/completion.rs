use std::borrow::Cow;
use std::fmt::Write;

use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionTextEdit, Documentation,
    MarkupContent, MarkupKind, Position, Range, TextEdit,
};
use serde_json::Value;

use super::encoding::{PositionEncoding, offset_at, position_at};
use super::{schema_position, target::Target};
use crate::cli_support::{is_output_control, sanitize_control};
use crate::rules::schema::completion::{self, Suggestion};
use crate::rules::support::yaml_version;
use crate::yaml_dom::Scalar;

/// YAML limits a simple key to 1024 characters.
const MAX_SPELLING: usize = 1024;

pub(super) fn items(
    text: &str,
    target: &Target,
    position: Position,
    encoding: PositionEncoding,
) -> Option<Vec<CompletionItem>> {
    let config = &target.context.config;
    let yaml = schema_position::at(text, config, target.kind, position, encoding)?;
    let completion = completion::at(config, &target.path, &yaml.body, yaml.offset)?;
    let start = completion.range.start;
    let width = |text: &str| {
        position_at(&[text], 1, text.chars().count() + 1, encoding).character
    };
    let before = &text[..offset_at(text, position, encoding)];
    // A position past the end of its line means the end.
    let column = width(&before[before.rfind(['\n', '\r']).map_or(0, |at| at + 1)..]);
    let left = column.saturating_sub(width(&yaml.body[start..yaml.offset]));
    let right = column + width(&yaml.body[yaml.offset..completion.range.end]);
    let range = Range::new(
        Position::new(position.line, left),
        Position::new(position.line, right),
    );
    let quoted =
        yaml.body[start..].starts_with(['"', '\'']) && !completion.range.is_empty();
    let item = |suggestion: &Suggestion<'_>| {
        let (kind, after) = if suggestion.is_key {
            (CompletionItemKind::PROPERTY, completion.after_key)
        } else {
            (CompletionItemKind::VALUE, completion.after_value)
        };
        let spelling = spelling(&suggestion.value, quoted);
        let name = suggestion.value.as_str().filter(|text| !text.is_empty());
        let annotation = schema_position::annotation(suggestion.annotations);
        (spelling.chars().count() <= MAX_SPELLING).then(|| CompletionItem {
            label: sanitize_control(name.unwrap_or(&spelling)).into_owned(),
            kind: Some(kind),
            documentation: (!annotation.is_empty()).then_some(
                Documentation::MarkupContent(MarkupContent {
                    kind: MarkupKind::Markdown,
                    value: annotation,
                }),
            ),
            filter_text: quoted.then(|| spelling.clone()),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range,
                new_text: format!("{}{spelling}{after}", completion.before),
            })),
            ..CompletionItem::default()
        })
    };
    Some(completion.suggestions.iter().filter_map(item).collect())
}

/// `value` as one line of YAML that any reader resolves to the same type.
fn spelling(value: &Value, quoted: bool) -> String {
    match value.as_str() {
        Some(text) if !quoted && is_plain_string(text) => text.to_owned(),
        _ => escape_controls(&value.to_string()),
    }
}

fn is_plain_string(text: &str) -> bool {
    text.starts_with(|ch: char| ch.is_ascii_alphanumeric() || "_$".contains(ch))
        && text
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"_$-./".contains(&ch))
        && !yaml_version::resolves_to_nonstring_in_yaml_1_1(text)
        && matches!(
            Scalar::resolve_plain_scalar(Cow::Borrowed(text)),
            Scalar::String(_)
        )
}

fn escape_controls(json: &str) -> String {
    let mut yaml = String::with_capacity(json.len());
    for ch in json.chars() {
        if is_output_control(ch)
            || matches!(ch, '\u{2028}' | '\u{2029}' | '\u{fffe}' | '\u{ffff}')
        {
            write!(yaml, "\\u{:04x}", u32::from(ch))
                .expect("writing to a String is infallible");
        } else {
            yaml.push(ch);
        }
    }
    yaml
}
