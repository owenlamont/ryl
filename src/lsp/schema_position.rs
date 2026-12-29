use std::{borrow::Cow, fmt::Write};

use lsp_types::Position;

use super::encoding::{PositionEncoding, offset_at, position_at};
use crate::config::{SourceKind, YamlLintConfig};
use crate::rules::support::line_syntax::line_contents;

pub(super) struct YamlPosition<'a> {
    pub(super) body: Cow<'a, str>,
    pub(super) offset: usize,
    pub(super) line: u32,
}

pub(super) fn at<'a>(
    text: &'a str,
    config: &YamlLintConfig,
    kind: SourceKind,
    position: Position,
    encoding: PositionEncoding,
) -> Option<YamlPosition<'a>> {
    let bom = text.starts_with('\u{feff}');
    let text = text.trim_prefix('\u{feff}');
    let mut position = position;
    if bom && position.line == 0 {
        position.character = position
            .character
            .checked_sub(position_at(&["\u{feff}"], 1, 2, encoding).character)?;
    }
    let mut local = position;
    let body = if kind == SourceKind::Markdown {
        if crate::markdown_embed::markdown_has_unsupported_cr(text) {
            return None;
        }
        let region = crate::markdown_embed::extract_regions(
            text,
            crate::markdown_embed::MarkdownSources {
                front_matter: config.markdown_front_matter(),
                fenced_blocks: config.markdown_fenced_blocks(),
            },
        )
        .into_iter()
        .find(|region| {
            let offset = offset_at(text, position, encoding);
            region.raw_span.contains(&offset)
        })?;
        local.line -=
            u32::try_from(region.line_offset).expect("region offset fits LSP line");
        let raw = line_contents(text)[position.line as usize];
        let content_lines = line_contents(&region.content);
        let content = content_lines[local.line as usize];
        let raw_len = raw.chars().count();
        let content_len = content.chars().count();
        let stripped = raw_len.saturating_sub(content_len);
        local.character = local
            .character
            .checked_sub(position_at(&[raw], 1, stripped + 1, encoding).character)?
            .saturating_add(
                u32::try_from(content_len.saturating_sub(raw_len))
                    .expect("synthetic indentation fits LSP column"),
            );
        Cow::Owned(region.content)
    } else {
        Cow::Borrowed(text)
    };
    let offset = offset_at(&body, local, encoding);
    Some(YamlPosition {
        body,
        offset,
        line: local.line,
    })
}

pub(super) fn annotation(annotations: [Option<&str>; 2]) -> String {
    let mut value = String::new();
    for annotation in annotations.into_iter().flatten() {
        if !value.is_empty() {
            value.push_str("\n\n");
        }
        let bounded: String = annotation.chars().take(4096).collect();
        for ch in crate::cli_support::sanitize_control(&bounded).chars() {
            if ch.is_ascii_punctuation() {
                write!(value, "&#{};", u32::from(ch))
                    .expect("writing to a String is infallible");
            } else {
                value.push(ch);
            }
        }
    }
    value
}
