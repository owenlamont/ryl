//! Diagnostic explanations and escaped annotations from prepared schemas.

use lsp_types::{
    Diagnostic, Hover, HoverContents, MarkupContent, MarkupKind, NumberOrString,
    Position,
};

use crate::config::{SourceKind, YamlLintConfig};
use crate::lsp::encoding::range_contains;
use crate::lsp::encoding::{PositionEncoding, position_at};
use crate::rules::support::line_syntax::line_contents;
use std::path::Path;

const RULES_URL: &str = "https://ryl-docs.pages.dev/rules/";

/// Build a hover for `position` from the document's `diagnostics`, or `None` when no
/// diagnostic covers it. The hover range is the first match so the editor highlights
/// one token even when several diagnostics overlap.
#[must_use]
pub fn hover(diagnostics: &[Diagnostic], position: Position) -> Option<Hover> {
    with_schema(diagnostics, position, None)
}

pub(super) fn with_schema(
    diagnostics: &[Diagnostic],
    position: Position,
    schema: Option<(String, Option<lsp_types::Range>)>,
) -> Option<Hover> {
    let mut matching = diagnostics
        .iter()
        .filter(|d| range_contains(d.range, position));
    let first = matching.next();
    let mut body = String::new();
    if let Some(first) = first {
        body = section(first);
        for diagnostic in matching {
            body.push_str("\n\n");
            body.push_str(&section(diagnostic));
        }
        body.push_str("\n\n[Rule reference](");
        body.push_str(RULES_URL);
        body.push(')');
    }
    let mut range = first.map(|first| first.range);
    if let Some((schema, schema_range)) = schema {
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        body.push_str(&schema);
        range = range.or(schema_range);
    } else if first.is_none() {
        return None;
    }
    Some(Hover {
        contents: HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value: body,
        }),
        range,
    })
}

fn section(diagnostic: &Diagnostic) -> String {
    match &diagnostic.code {
        Some(NumberOrString::String(rule)) => {
            format!("**ryl: {rule}**\n\n{}", diagnostic.message)
        }
        _ => format!("**ryl**\n\n{}", diagnostic.message),
    }
}

pub(super) fn schema(
    text: &str,
    path: &Path,
    config: &YamlLintConfig,
    kind: SourceKind,
    position: Position,
    encoding: PositionEncoding,
) -> Option<(String, Option<lsp_types::Range>)> {
    let yaml = super::schema_position::at(text, config, kind, position, encoding)?;
    let body = &yaml.body;
    let offset = yaml.offset;
    let original = text;
    let bom = text.starts_with('\u{feff}');
    let line = usize::try_from(yaml.line).expect("LSP line fits usize");
    let column = body[..offset]
        .rsplit(['\n', '\r'])
        .next()
        .expect("splitting yields at least one segment")
        .chars()
        .count();
    let (annotations, span) =
        crate::rules::schema::hover::at(config, path, body, (line + 1, column))?;
    let value = super::schema_position::annotation(annotations);
    let range = (kind == SourceKind::Yaml).then(|| {
        let lines = line_contents(original);
        lsp_types::Range::new(
            position_at(
                &lines,
                span.start.line(),
                span.start.col() + 1 + usize::from(bom && span.start.line() == 1),
                encoding,
            ),
            position_at(
                &lines,
                span.end.line(),
                span.end.col() + 1 + usize::from(bom && span.end.line() == 1),
                encoding,
            ),
        )
    });
    Some((value, range))
}
