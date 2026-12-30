use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;

use ryl_yaml_parser::{ErrorKind, Parser, ScanError, Span};
use serde_json::{Map, Value};

use super::navigation::{Schema, find_in_documents, pointer_tokens};
use super::{Association, hover};
use crate::config::YamlLintConfig;
use crate::rules::support::span_utils::marker_byte_offset;
use crate::text_version::TextVersion;

const CURSOR: &str = "__ryl_cursor__";
const MAX_CLOSED_FLOWS: usize = 8;
const MAX_ITEMS: usize = 512;
const MAX_WORK: usize = 1 << 18;
const STEP_WORK: usize = 1 << 5;
const PATTERN_WORK: usize = 1 << 12;
const MAX_PATTERN_BYTES: usize = 1 << 16;

/// What one request may still spend on walking a schema.
struct Work(usize);

impl Work {
    fn spend(&mut self, cost: usize) -> bool {
        let left = self.0.checked_sub(cost);
        self.0 = left.unwrap_or(0);
        left.is_some()
    }
}

pub(crate) struct Suggestion<'a> {
    pub(crate) is_key: bool,
    pub(crate) value: Cow<'a, Value>,
    pub(crate) annotations: [Option<&'a str>; 2],
}

pub(crate) struct Completion<'a> {
    pub(crate) range: Range<usize>,
    pub(crate) before: &'static str,
    pub(crate) after_key: &'static str,
    pub(crate) after_value: &'static str,
    pub(crate) suggestions: Vec<Suggestion<'a>>,
}

/// The scalar holding the cursor marker, as projected from the marked text.
struct Place<'a> {
    association: &'a Association,
    root: Value,
    /// The value being typed, or the mapping whose key is being typed.
    pointer: String,
    is_key: bool,
    scalar: Range<usize>,
}

pub(crate) fn at<'a>(
    config: &'a YamlLintConfig,
    path: &Path,
    text: &str,
    cursor: usize,
) -> Option<Completion<'a>> {
    let (head, tail) = text.split_at(cursor);
    let line_head = &head[head.rfind(['\n', '\r']).map_or(0, |at| at + 1)..];
    let line_tail = &tail[..tail.find(['\n', '\r', '#']).unwrap_or(tail.len())];
    let (word, rest) = line_tail.split_at(
        line_tail
            .find(|ch: char| ch.is_whitespace() || ",]}".contains(ch))
            .unwrap_or(line_tail.len()),
    );
    let bare_entry =
        !line_head.contains([':', '#', '[', '{', ',']) && !line_tail.contains(':');
    let gap = if head.ends_with(':') { " " } else { "" };
    let colon = if bare_entry { ": " } else { "" };

    let marker = cursor + gap.len();
    let line = format!("{head}{gap}{CURSOR}{word}{colon}{rest}");
    let whole = format!("{line}{}", &tail[line_tail.len()..]);
    let place =
        locate(config, path, &TextVersion::new(whole), marker).or_else(|| {
            locate(config, path, &TextVersion::new(close_flow(line)), marker)
        })?;

    let start = place.scalar.start.min(cursor);
    let quoted = text[start..cursor].starts_with(['"', '\'']);
    let comment = !quoted
        && tail.starts_with('#')
        && (start == cursor || head.ends_with([' ', '\t']));
    let end = if comment {
        cursor
    } else {
        place.scalar.end - gap.len() - CURSOR.len()
    };
    let took_colon = bare_entry && end > cursor + word.len();
    let typed = text.get(start..end)?;
    // The marker can make an indicator beside it part of a plain scalar.
    let is_scalar = |text: &str| {
        text.trim_start().chars().next().is_none_or(|first| {
            first.is_alphanumeric() || ['_', '$', '/', '"', '\''].contains(&first)
        })
    };
    let one_scalar = is_scalar(typed) && (!bare_entry || is_scalar(rest));
    if took_colon || !one_scalar || typed.contains(['\n', '\r']) {
        return None;
    }
    let has_colon = text[end..].trim_start().starts_with(':');
    Some(Completion {
        before: if start == cursor { gap } else { "" },
        after_key: if has_colon { "" } else { ": " },
        after_value: if comment { " " } else { "" },
        range: start..end,
        suggestions: suggestions(&place, bare_entry),
    })
}

fn close_flow(mut text: String) -> String {
    for _ in 0..MAX_CLOSED_FLOWS {
        let error = Parser::new_from_str(&text).find_map(Result::err);
        let close = match error.as_ref().map(ScanError::kind) {
            Some(ErrorKind::UnclosedFlowCollection { open: '[' }) => ']',
            Some(ErrorKind::UnclosedFlowCollection { .. }) => '}',
            _ => break,
        };
        text.push(close);
    }
    text
}

fn locate<'a>(
    config: &'a YamlLintConfig,
    path: &Path,
    version: &TextVersion<'_>,
    marker: usize,
) -> Option<Place<'a>> {
    let around_marker = |span: &Span| {
        let scalar =
            marker_byte_offset(span.start).get()..marker_byte_offset(span.end).get();
        (scalar.start <= marker && marker + CURSOR.len() <= scalar.end)
            .then_some(scalar)
    };
    find_in_documents(config, path, version, |association, projected| {
        let key = projected.keys.iter().find_map(|(pointer, span)| {
            let parent = pointer.rfind('/').expect("a key has a parent");
            Some((&pointer[..parent], around_marker(span)?, true))
        });
        let (pointer, scalar, is_key) = key.or_else(|| {
            projected.nodes.iter().find_map(|(pointer, span)| {
                let scalar = around_marker(span)?;
                let value = projected.value.pointer(pointer);
                // A block scalar's span covers its header, where a comment holds the marker.
                value
                    .and_then(Value::as_str)
                    .is_some_and(|value| value.contains(CURSOR))
                    .then_some((pointer.as_str(), scalar, false))
            })
        })?;
        Some(Place {
            association,
            pointer: pointer.to_owned(),
            root: projected.value,
            is_key,
            scalar,
        })
    })
}

fn suggestions<'a>(place: &Place<'a>, bare_entry: bool) -> Vec<Suggestion<'a>> {
    let tokens = pointer_tokens(&place.pointer);
    let mut instances = vec![&place.root];
    for token in &tokens {
        instances.push(member(instances[instances.len() - 1], token));
    }
    let target = instances[tokens.len()];
    let sole_entry = target.as_object().is_some_and(|object| object.len() == 1);
    let offers_values = !place.is_key || bare_entry && sole_entry;

    let mut pending = vec![(Schema::root(place.association), 0, false)];
    let mut seen = HashSet::new();
    let mut offered_keys = HashSet::new();
    let mut offered_values = HashSet::new();
    let mut output = Vec::new();
    let mut work = Work(MAX_WORK);
    while let Some((schema, depth, optional)) = pending.pop()
        && work.spend(STEP_WORK)
    {
        let value = schema.value;
        let instance = instances[depth];
        if !seen.insert((std::ptr::from_ref(value), depth, optional))
            || optional && verdict(value, instance, &mut work) == Some(false)
        {
            continue;
        }
        let referenced = schema
            .reference()
            .and_then(|reference| schema.resolve(place.association, reference));
        pending.extend(referenced.map(|target| (target, depth, optional)));
        if schema.reference_replaces_schema() {
            continue;
        }
        let conditional = schema.draft.is_known_keyword("if");
        for (shape, may_not_apply) in shapes(value, instance, conditional, &mut work) {
            if !work.spend(STEP_WORK) {
                break;
            }
            let shape = schema.child(shape);
            pending
                .extend(shape.map(|shape| (shape, depth, optional || may_not_apply)));
        }
        if let Some(token) = tokens.get(depth) {
            pending.extend(
                children(&schema, instance, token, &mut work)
                    .into_iter()
                    .filter_map(|child| schema.child(child))
                    .map(|child| (child, depth + 1, false)),
            );
            continue;
        }
        let properties = value.get("properties").and_then(Value::as_object);
        let keys = properties
            .filter(|_| place.is_key)
            .into_iter()
            .flatten()
            .take_while(|_| work.spend(1))
            .filter(|(key, property)| {
                **property != false
                    && target.get(key).is_none()
                    && offered_keys.insert(key.as_str())
            })
            .map(|(key, property)| Suggestion {
                is_key: true,
                value: Cow::Owned(key.as_str().into()),
                annotations: hover::lookup(
                    place.association,
                    schema.child(property),
                    &[],
                    &Value::Null,
                )
                .unwrap_or_default(),
            });
        output.extend(keys.take(MAX_ITEMS - output.len()));
        let values = values(value)
            .take_while(|_| offers_values && work.spend(1))
            .filter(|value| offered_values.insert(*value))
            .map(|value| Suggestion {
                is_key: false,
                value: Cow::Borrowed(value),
                annotations: [None; 2],
            });
        output.extend(values.take(MAX_ITEMS - output.len()));
    }
    output.retain(|suggestion| {
        let name = suggestion.value.as_str().unwrap_or_default();
        suggestion.is_key || !offered_keys.contains(name)
    });
    output
}

pub(super) fn member<'v>(instance: &'v Value, token: &str) -> &'v Value {
    match instance {
        Value::Array(items) => &items[array_index(token)],
        object => &object[token],
    }
}

fn array_index(token: &str) -> usize {
    token.parse().expect("projection array pointer is an index")
}

fn members<'a>(schema: &'a Value, keyword: &str) -> impl Iterator<Item = &'a Value> {
    let list = schema.get(keyword).and_then(Value::as_array);
    list.into_iter().flatten()
}

/// The subschemas applied to the same instance, and whether each is one of several.
fn shapes<'a>(
    schema: &'a Value,
    instance: &Value,
    conditional: bool,
    work: &mut Work,
) -> impl Iterator<Item = (&'a Value, bool)> + use<'a> {
    let condition = schema.get("if").filter(|_| conditional);
    let met = condition.map(|condition| verdict(condition, instance, work));
    let branch = |keyword, ruled_out| {
        let applies = met.is_some_and(|met| met != Some(ruled_out));
        schema.get(keyword).filter(|_| applies)
    };
    let combined = [("allOf", false), ("oneOf", true), ("anyOf", true)];
    [branch("then", false), branch("else", true)]
        .into_iter()
        .flatten()
        .map(|shape| (shape, false))
        .chain(combined.into_iter().flat_map(|(keyword, optional)| {
            members(schema, keyword).map(move |shape| (shape, optional))
        }))
}

fn values(schema: &Value) -> impl Iterator<Item = &Value> {
    let listed = schema
        .get("const")
        .into_iter()
        .chain(members(schema, "enum"));
    let mut types = schema
        .get("type")
        .into_iter()
        .chain(members(schema, "type"));
    let boolean = schema.get("const").or(schema.get("enum")).is_none()
        && types.any(|name| name == "boolean");
    let booleans = [&Value::Bool(true), &Value::Bool(false)];
    listed.chain(booleans.into_iter().filter(move |_| boolean))
}

fn children<'a>(
    schema: &Schema<'a>,
    instance: &Value,
    token: &str,
    work: &mut Work,
) -> Vec<&'a Value> {
    let value = schema.value;
    if instance.is_array() {
        let (tuple, others) = if schema.draft.is_known_keyword("prefixItems") {
            ("prefixItems", "items")
        } else if value.get("items").is_some_and(Value::is_array) {
            ("items", "additionalItems")
        } else {
            ("", "items")
        };
        let item = members(value, tuple).nth(array_index(token));
        return item.or_else(|| value.get(others)).into_iter().collect();
    }
    let matches = |pattern: &str| {
        regex::RegexBuilder::new(pattern)
            .size_limit(MAX_PATTERN_BYTES)
            .dfa_size_limit(MAX_PATTERN_BYTES)
            .build()
            .map(|pattern| pattern.is_match(token))
    };
    let patterns = value.get("patternProperties").and_then(Value::as_object);
    let mut all_readable = true;
    let mut found: Vec<_> = patterns
        .into_iter()
        .flatten()
        .take_while(|_| work.spend(PATTERN_WORK))
        .filter_map(|(pattern, child)| {
            let verdict = matches(pattern);
            all_readable &= verdict.is_ok();
            verdict.unwrap_or(false).then_some(child)
        })
        .chain(value.get("properties").and_then(|named| named.get(token)))
        .collect();
    if found.is_empty() && all_readable {
        found.extend(value.get("additionalProperties"));
    }
    found
}

/// Whether the scalars already present satisfy `schema`, or `None` if undecided.
fn verdict(schema: &Value, instance: &Value, work: &mut Work) -> Option<bool> {
    let typed = instance.as_str().is_none_or(|text| !text.contains(CURSOR));
    let is_scalar = typed && !instance.is_object() && !instance.is_array();
    let mut result = Some(true);
    for (keyword, constraint) in schema.as_object()? {
        if !work.spend(1) {
            return None;
        }
        let met = match keyword.as_str() {
            "const" => is_scalar.then(|| instance == constraint),
            "enum" => {
                let mut allowed = members(schema, "enum");
                is_scalar
                    .then(|| allowed.any(|value| !work.spend(1) || value == instance))
            }
            "required" => members(schema, "required")
                .take_while(|_| work.spend(1))
                .all(|key| key.as_str().is_some_and(|key| instance.get(key).is_some()))
                .then_some(true),
            "properties" => {
                let present = instance.as_object().into_iter().flatten();
                let mut absent = constraint.as_object().map_or(0, Map::len);
                let mut all = Some(true);
                for (key, value) in present {
                    if work.spend(1)
                        && let Some(property) = constraint.get(key)
                    {
                        absent -= 1;
                        all = both(all, verdict(property, value, work));
                    }
                }
                both(all, (absent == 0).then_some(true))
            }
            "title" | "description" | "$comment" => Some(true),
            _ => None,
        };
        result = both(result, met);
    }
    result
}

fn both(left: Option<bool>, right: Option<bool>) -> Option<bool> {
    match (left, right) {
        (Some(false), _) | (_, Some(false)) => Some(false),
        (Some(true), Some(true)) => Some(true),
        _ => None,
    }
}
