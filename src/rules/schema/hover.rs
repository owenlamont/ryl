use std::collections::HashSet;
use std::path::Path;

use ryl_yaml_parser::{Event, Marker, ScalarStyle, Span};
use serde_json::Value;

use super::Association;
use super::navigation::{Schema, find_in_documents, pointer_tokens};
use crate::config::YamlLintConfig;
use crate::rules::support::span_utils::marker_byte_offset;
use crate::text_version::TextVersion;

pub(crate) fn at<'a>(
    cfg: &'a YamlLintConfig,
    path: &Path,
    text: &str,
    position: (usize, usize),
) -> Option<([Option<&'a str>; 2], Span)> {
    let version = TextVersion::new(text);
    let omitted = version
        .analysis()
        .event_iter()
        .filter_map(|(event, span)| {
            (span.is_empty()
                && matches!(event, Event::Scalar(_, ScalarStyle::Plain, 0, None)))
            .then_some(span.start.index())
        })
        .collect::<HashSet<_>>();
    find_in_documents(cfg, path, &version, |association, projected| {
        if projected.ambiguous {
            return None;
        }
        let (pointer, span) = projected
            .nodes
            .iter()
            .map(|(pointer, span)| {
                let mut span = *span;
                if span.is_empty()
                    && omitted.contains(&span.start.index())
                    && let Some(key) = projected.keys.get(pointer)
                {
                    let start = span.start;
                    let offset = marker_byte_offset(start).get();
                    span = if text.as_bytes().get(offset) == Some(&b':') {
                        Span::empty(
                            Marker::new(
                                start.index() + 1,
                                start.line(),
                                start.col() + 1,
                            )
                            .with_byte_offset(Some(offset + 1)),
                        )
                    } else {
                        Span::empty(key.end)
                    };
                }
                (pointer, span)
            })
            .chain(
                projected
                    .keys
                    .iter()
                    .map(|(pointer, span)| (pointer, *span)),
            )
            .filter(|(_, span)| {
                (span.start.line(), span.start.col()) <= position
                    && (position < (span.end.line(), span.end.col())
                        || position == (span.start.line(), span.start.col()))
            })
            .min_by_key(|(_, span)| span.end.index() - span.start.index())?;
        let schema = Schema::root(association);
        lookup(
            association,
            Some(schema),
            &pointer_tokens(pointer),
            &projected.value,
        )
        .map(|annotations| (annotations, span))
    })
}

pub(super) fn lookup<'a>(
    association: &'a Association,
    mut next: Option<Schema<'a>>,
    tokens: &[String],
    instance: &Value,
) -> Option<[Option<&'a str>; 2]> {
    let mut remaining = tokens;
    let mut instance = instance;
    let mut seen = HashSet::new();
    let mut annotations = [None; 2];
    let mut steps = 0;
    while let Some(schema) = next
        && steps < 128
        && seen.insert((std::ptr::from_ref(schema.value), remaining.len()))
    {
        steps += 1;
        let value = schema.value;
        let draft = schema.draft;
        let old_ref = schema.reference_replaces_schema();
        if !old_ref && remaining.is_empty() {
            for (slot, keyword) in annotations.iter_mut().zip(["title", "description"])
            {
                let Some(text) = value.get(keyword).and_then(Value::as_str) else {
                    continue;
                };
                if slot.is_some_and(|previous| previous != text) {
                    return None;
                }
                *slot = Some(text);
            }
        }
        if ["$dynamicRef", "$recursiveRef"]
            .iter()
            .any(|key| draft.is_known_keyword(key) && value.get(key).is_some())
        {
            return None;
        }
        if let Some(reference) = schema.reference() {
            if !old_ref
                && !remaining.is_empty()
                && (value.get("properties").is_some() || value.get("items").is_some())
            {
                return None;
            }
            next = schema.resolve(association, reference);
            continue;
        }
        let Some((token, tail)) = remaining.split_first() else {
            let annotated = annotations.iter().any(Option::is_some);
            return annotated.then_some(annotations);
        };
        let child = if instance.is_object() {
            value.get("properties")?.get(token)?
        } else {
            if draft.is_known_keyword("prefixItems")
                && value.get("prefixItems").is_some()
            {
                return None;
            }
            value
                .get("items")
                .filter(|items| items.is_object() || items.is_boolean())?
        };
        instance = if let Some(object) = instance.as_object() {
            object
                .get(token)
                .expect("projection pointer identifies an object member")
        } else {
            instance
                .get(
                    token
                        .parse::<usize>()
                        .expect("projection array pointer is an index"),
                )
                .expect("projection pointer identifies an array item")
        };
        next = schema.child(child);
        remaining = tail;
    }
    None
}
