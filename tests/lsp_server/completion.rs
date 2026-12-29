use std::fs;
use std::ops::Range;

use lsp_types::{CompletionItem, CompletionTextEdit, Documentation};
use ryl::lsp::encoding::{PositionEncoding, offset_at};
use ryl::yaml_dom::YamlOwned;

use super::{Client, Uri, Value, file_uri, json, project};

pub(crate) const CONFIG: &str = "
[files]
markdown = ['*.md']
[[lint.rules.schema.schemas]]
files = ['*.yaml', '*.md']
path = 'schema.json'
";

pub(crate) fn complete(
    client: &mut Client,
    uri: &Uri,
    line: u32,
    character: u32,
) -> Vec<CompletionItem> {
    let id = client.request(
        "textDocument/completion",
        json!({
            "textDocument": {"uri": uri},
            "position": {"line": line, "character": character},
        }),
    );
    serde_json::from_value(client.response(&id).response_result.unwrap()).unwrap()
}

fn edit<'a>(text: &str, item: &'a CompletionItem) -> (Range<usize>, &'a str) {
    let Some(CompletionTextEdit::Edit(edit)) = &item.text_edit else {
        panic!("expected a text edit");
    };
    let start = offset_at(text, edit.range.start, PositionEncoding::Utf16);
    let end = offset_at(text, edit.range.end, PositionEncoding::Utf16);
    (start..end, &edit.new_text)
}

pub(crate) fn replaced<'a>(text: &'a str, item: &CompletionItem) -> &'a str {
    &text[edit(text, item).0]
}

pub(crate) fn apply(text: &str, item: &CompletionItem) -> String {
    let (range, new_text) = edit(text, item);
    let mut text = text.to_owned();
    text.replace_range(range, new_text);
    text
}

pub(crate) fn run(
    client: &mut Client,
    uri: &Uri,
    marked: &str,
) -> (String, Vec<CompletionItem>) {
    let (prefix, suffix) = marked.split_once('▏').unwrap();
    let text = format!("{prefix}{suffix}");
    client.did_open(uri.clone(), &text);
    let _ = client.diagnostics();
    let line = prefix.bytes().filter(|&byte| byte == b'\n').count();
    let column = prefix.rsplit('\n').next().unwrap().encode_utf16().count();
    let items = complete(
        client,
        uri,
        u32::try_from(line).unwrap(),
        u32::try_from(column).unwrap(),
    );
    (text, items)
}

fn check(schema: &Value, cases: &[(&str, &[&str])]) {
    let dir = project(CONFIG);
    fs::write(dir.path().join("schema.json"), schema.to_string()).unwrap();
    let (mut client, initialized) = Client::launch(None, None);
    assert!(initialized.capabilities.completion_provider.is_some());
    let uri = file_uri(dir.path(), "test.yaml");
    for &(marked, expected) in cases {
        let (_, items) = run(&mut client, &uri, marked);
        let mut labels: Vec<_> = items.iter().map(|item| item.label.as_str()).collect();
        labels.sort_unstable();
        assert_eq!(labels, expected, "{marked:?}");
    }
    client.shutdown();
}

#[test]
fn root_partial_key_and_existing_siblings() {
    check(
        &json!({"properties": {"name": {}, "other": {}}}),
        &[
            ("▏", &["name", "other"]),
            ("na▏\nother: 2\n", &["name"]),
            ("\"na▏\"\nother: 2\n", &["name"]),
            ("other: 2\nna▏\n", &["name"]),
            ("na▏me: yes\nother: 2\n", &["name"]),
            ("name: value # ▏comment\n", &[]),
            ("na▏ # comment: x\n", &["name", "other"]),
            ("na▏ 1\n", &["name", "other"]),
            ("other: &a {x: 1}\nna▏\n", &["name"]),
            ("other: 'two\n  li▏nes'\n", &[]),
            ("other: 'li▏nes\n  two'\n", &[]),
            ("na▏]\n", &[]),
        ],
    );
}

#[test]
fn indented_empty_key_after_block_sequence_item() {
    check(
        &json!({"properties": {"list": {"items": {"properties": {"name": {}, "other": {}}}}}}),
        &[
            ("list:\n  - ▏\n", &["name", "other"]),
            ("list:\n  - other: 2\n    ▏\n", &["name"]),
        ],
    );
}

#[test]
fn repairs_empty_and_partial_values_and_preserves_flow_structure() {
    check(
        &json!({"properties": {"mode": {"enum": ["on", "off"]},
        "list": {"items": {"type": "boolean"}}}}),
        &[
            ("mode: ▏", &["off", "on"]),
            ("mode:▏", &["off", "on"]),
            ("mode: o▏f\n", &["off", "on"]),
            ("{mode: ▏}", &["off", "on"]),
            ("{mo▏}", &["list", "mode"]),
            ("{mo▏", &["list", "mode"]),
            ("list: [▏]", &["false", "true"]),
            ("list: [▏", &["false", "true"]),
            ("list: [false, ▏]", &["false", "true"]),
        ],
    );
}

#[test]
fn uses_parsed_siblings_before_a_later_syntax_error() {
    check(
        &json!({"properties": {"name": {}, "other": {}}}),
        &[
            ("other: 2\nna▏\ninvalid: [\n", &["name"]),
            ("{na▏me: x, other: [", &["name"]),
            ("{other: {a: [\n{na▏\nb: 1\n", &[]),
            ("other: [\nna▏: ]\n}\n", &[]),
        ],
    );
}

#[test]
fn merges_shapes_and_prunes_only_known_discriminators() {
    check(
        &json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "properties": {"mode": {"enum": ["build", "deploy"]}},
            "allOf": [
                {"oneOf": [
                    {"properties": {"mode": {"const": "build"}, "build": {}, "shared": {}}},
                    {"properties": {"mode": {"const": "deploy"}, "deploy": {}, "shared": {}}}
                ]},
                {"anyOf": [{"type": "object", "properties": {"common": {}}}, {"properties": {"also": {}}}, true]},
                true,
                {"if": {"properties": {"mode": {"enum": ["build"], "description": "d"}}, "required": ["mode"]},
                 "then": {"properties": {"cache": {}}}, "else": {"properties": {"region": {}}}}
            ]
        }),
        &[
            (
                "▏",
                &[
                    "also", "build", "cache", "common", "deploy", "mode", "region",
                    "shared",
                ],
            ),
            (
                "mode: build\n▏",
                &["also", "build", "cache", "common", "shared"],
            ),
            (
                "mode: deploy\n▏",
                &["also", "common", "deploy", "region", "shared"],
            ),
            ("mode: b▏", &["build", "deploy"]),
            ("mode: [▏]", &[]),
            ("mode: unknown\n▏", &["also", "common", "region"]),
        ],
    );
}

#[test]
fn descends_through_static_refs_and_dynamic_mapping_keys() {
    check(
        &json!({
            "$defs": {"job": {"properties": {"mode": {"const": "run"}, "retry": {"type": ["null", "boolean"]}}}},
            "properties": {
                "pattern": {"patternProperties": {"^job-": {"$ref": "#/$defs/job"}}, "additionalProperties": false},
                "extra": {"additionalProperties": {"$ref": "#/$defs/job"}, "properties": {"off": false}},
                "tuple": {"prefixItems": [{"const": 1}], "items": {"const": 2}}
            }
        }),
        &[
            ("pattern:\n  job-one:\n    ▏", &["mode", "retry"]),
            ("pattern:\n  other:\n    ▏", &[]),
            ("extra:\n  ▏", &[]),
            ("extra:\n  a/b~c:\n    mode: ▏", &["run"]),
            ("extra: {build: {retry: ▏}}", &["false", "true"]),
            ("tuple: [▏]", &["1"]),
            ("tuple: [1, ▏]", &["2"]),
        ],
    );
}

#[test]
fn edits_utf16_columns_in_markdown_crlf_and_bom() {
    let dir = project(CONFIG);
    fs::write(dir.path().join("schema.json"), r#"{"properties":{"name":{"title":"Safe <title>","description":"[link](https://example.org)"}}}"#).unwrap();
    let (mut client, _) = Client::launch(None, None);
    for (path, marked, expected) in [
        (
            "test.yaml",
            "\u{feff}{emoji: 😀, na▏: 1}\r\n",
            "\u{feff}{emoji: 😀, name: 1}\r\n",
        ),
        (
            "test.md",
            "\u{feff}Title\r\n\r\n  \x60\x60\x60yaml\r\n  {emoji: 😀, na▏: 1}\r\n  \x60\x60\x60\r\n",
            "\u{feff}Title\r\n\r\n  \x60\x60\x60yaml\r\n  {emoji: 😀, name: 1}\r\n  \x60\x60\x60\r\n",
        ),
    ] {
        let (text, items) = run(&mut client, &file_uri(dir.path(), path), marked);
        assert_eq!(items.len(), 1, "{marked:?}");
        assert_eq!(apply(&text, &items[0]), expected);
        let Some(Documentation::MarkupContent(markup)) = &items[0].documentation else {
            panic!("expected documentation");
        };
        assert!(markup.value.contains("Safe &#60;title&#62;"));
        assert!(markup.value.contains("&#91;link&#93;"));
    }
    client.shutdown();
}

#[test]
fn caches_local_schema_and_returns_empty_without_a_prepared_schema() {
    let dir = project(CONFIG);
    let file = dir.path().join("schema.json");
    fs::write(&file, r#"{"properties":{"name":{}}}"#).unwrap();
    let (mut client, _) = Client::launch(None, None);
    let uri = file_uri(dir.path(), "test.yaml");
    assert!(complete(&mut client, &uri, 0, 0).is_empty());
    let (_, items) = run(&mut client, &uri, "▏");
    assert_eq!(items[0].label, "name");
    let markdown = "Outside ▏\n\n\x60\x60\x60yaml\nname: 1\n\x60\x60\x60\n";
    let (_, items) = run(&mut client, &file_uri(dir.path(), "test.md"), markdown);
    assert!(items.is_empty());
    let (_, items) = run(&mut client, &file_uri(dir.path(), "unmatched.yml"), "▏");
    assert!(items.is_empty());
    fs::remove_file(file).unwrap();
    assert_eq!(complete(&mut client, &uri, 0, 0)[0].label, "name");
    client.shutdown();
}

#[test]
fn quotes_ambiguous_strings_and_inserts_structured_literals() {
    let dir = project(CONFIG);
    fs::write(dir.path().join("schema.json"), json!({"properties": {
        "mode": {"enum": ["yes", "on", "1.0", "null", "safe", "$var", "a\u{85}b", {"nested": [true, "x"]}]}
    }}).to_string()).unwrap();
    let (mut client, _) = Client::launch(None, None);
    let (text, items) = run(&mut client, &file_uri(dir.path(), "test.yaml"), "mode:▏");
    let mut edited: Vec<_> = items.iter().map(|item| apply(&text, item)).collect();
    edited.sort_unstable();
    assert_eq!(
        edited,
        [
            "mode: \"1.0\"",
            "mode: \"a\\u0085b\"",
            "mode: \"null\"",
            "mode: \"on\"",
            "mode: \"yes\"",
            "mode: $var",
            "mode: safe",
            "mode: {\"nested\":[true,\"x\"]}",
        ]
    );
    for text in edited {
        YamlOwned::load_from_str(&text).expect("accepted suggestion parses");
    }
    client.shutdown();
}

#[test]
fn keeps_the_quotes_around_a_quoted_key() {
    let dir = project(CONFIG);
    fs::write(
        dir.path().join("schema.json"),
        r#"{"properties":{"name":{}}}"#,
    )
    .unwrap();
    let (mut client, _) = Client::launch(None, None);
    let uri = file_uri(dir.path(), "test.yaml");
    for (marked, expected) in
        [("{\"na▏\":1}", "{\"name\":1}"), ("'na▏'\n", "\"name\": \n")]
    {
        let (text, items) = run(&mut client, &uri, marked);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].filter_text.as_deref(), Some("\"name\""));
        assert_eq!(apply(&text, &items[0]), expected);
    }
    client.shutdown();
}

#[test]
fn separates_a_value_from_the_comment_after_it() {
    let dir = project(CONFIG);
    fs::write(
        dir.path().join("schema.json"),
        r#"{"properties":{"active":{"const":true}}}"#,
    )
    .unwrap();
    let (mut client, _) = Client::launch(None, None);
    let uri = file_uri(dir.path(), "test.yaml");
    for (marked, expected) in [
        ("active: ▏# comment", "active: true # comment"),
        ("active: no ▏# comment", "active: true # comment"),
        ("active:▏# comment", "active: true # comment"),
    ] {
        let (text, items) = run(&mut client, &uri, marked);
        assert_eq!(apply(&text, &items[0]), expected);
    }
    client.shutdown();
}

#[test]
fn offers_nothing_in_the_comment_after_a_block_scalar_indicator() {
    check(
        &json!({"properties": {"mode": {"const": "good"}}}),
        &[("mode: | # ▏x\n  bad", &[]), ("mode: ▏ # x", &["good"])],
    );
}

#[test]
fn offers_nothing_beside_an_indicator() {
    check(
        &json!({"properties": {"mode": {"const": "good"}}}),
        &[
            ("▏{mode: bad}", &[]),
            ("mode: ▏[a]", &[]),
            ("mode: ▏&a b", &[]),
            ("mode: ▏*a", &[]),
            ("mode: ▏!x b", &[]),
            ("mode:▏ &a b\nother: *a", &[]),
            ("mode: ▏| # keep\n  body", &[]),
            ("other: 1\n▏---\nother: 2", &[]),
            ("-▏ a", &[]),
        ],
    );
}

#[test]
fn an_unreadable_pattern_rules_out_additional_properties() {
    check(
        &json!({
            "patternProperties": {"^x(?=y)": {"const": "good"}},
            "additionalProperties": {"const": "bad"},
        }),
        &[("xy: ▏", &[]), ("xz: ▏", &[])],
    );
}

#[test]
fn completion_and_hover_start_at_the_part_a_directive_selects() {
    let dir = project("[lint.rules.schema]\ndirectives = true\n");
    fs::write(
        dir.path().join("schema.json"),
        json!({
            "properties": {"root": {}},
            "$defs": {"part": {"properties": {"ok": {"title": "Chosen"}}}},
        })
        .to_string(),
    )
    .unwrap();
    let (mut client, _) = Client::launch(None, None);
    let uri = file_uri(dir.path(), "test.yaml");
    let header = "# $schema: schema.json#/$defs/part\n";
    let (_, items) = run(&mut client, &uri, &format!("{header}o▏"));
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].label, "ok");
    run(&mut client, &uri, &format!("{header}ok: 1▏"));
    let hover = client.hover(&uri, 1, 0).unwrap();
    assert_eq!(json!(hover)["contents"]["value"], "Chosen");
    client.shutdown();
}

#[test]
fn keeps_a_hash_inside_a_quoted_scalar() {
    let dir = project(CONFIG);
    fs::write(
        dir.path().join("schema.json"),
        r##"{"properties":{"color":{"const":"#000"}}}"##,
    )
    .unwrap();
    let (mut client, _) = Client::launch(None, None);
    let uri = file_uri(dir.path(), "test.yaml");
    for (marked, expected) in [
        ("color: \"▏#fff\"", "color: \"#000\""),
        ("{color: \"▏#x\"}", "{color: \"#000\"}"),
        ("color: 'é▏#😀'", "color: \"#000\""),
    ] {
        let (text, items) = run(&mut client, &uri, marked);
        assert_eq!(items.len(), 1, "{marked:?}");
        assert_eq!(apply(&text, &items[0]), expected);
    }
    client.shutdown();
}

#[test]
fn keeps_offering_items_after_an_unrelated_invalid_value() {
    check(
        &json!({"properties": {"mode": {"enum": ["on"]}, "name": {}}}),
        &[("mode: wrong\n▏", &["name"])],
    );
}

#[test]
fn completes_beside_anchors_and_merge_keys() {
    check(
        &json!({"additionalProperties": {"properties": {"name": {}, "other": {}}}}),
        &[
            ("a: &a\n  other: 1\nb:\n  <<: *a\n  ▏\n", &["name"]),
            ("a: &a\n  ▏\nb: *a\n", &["name", "other"]),
        ],
    );
}

#[test]
fn descends_through_draft_7_tuples_and_references() {
    check(
        &json!({
            "$schema": "http://json-schema.org/draft-07/schema#",
            "definitions": {"flag": {"type": "boolean"}},
            "properties": {
                "tuple": {"items": [{"const": 1}], "additionalItems": {"const": 2}},
                "list": {"items": {"const": 3}},
                "flag": {"$ref": "#/definitions/flag", "const": "ignored"}
            }
        }),
        &[
            ("tuple: [▏]", &["1"]),
            ("tuple: [1, ▏]", &["2"]),
            ("list: [0, ▏]", &["3"]),
            ("flag: ▏", &["false", "true"]),
        ],
    );
}

#[test]
fn offers_scalar_values_on_standalone_lines() {
    check(&json!({"type": "boolean"}), &[("▏", &["false", "true"])]);
    check(
        &json!({"enum": ["push", "tag"], "properties": {"push": {}}}),
        &[("▏", &["push", "tag"]), ("- ▏", &[])],
    );
    check(
        &json!({"properties":{"active":{"const":true}}}),
        &[
            ("active:\n  ▏", &["true"]),
            ("active: ▏# comment", &["true"]),
            ("▏# comment", &["active"]),
        ],
    );
}

#[test]
fn uses_the_current_documents_prepared_directive() {
    let dir = project("[lint.rules.schema]\ndirectives = true\n");
    fs::write(
        dir.path().join("first.json"),
        r#"{"properties":{"first":{}}}"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("second.json"),
        r#"{"properties":{"second":{}}}"#,
    )
    .unwrap();
    let (mut client, _) = Client::launch(None, None);
    let uri = file_uri(dir.path(), "test.yaml");
    for (directive, expected) in [("second.json", Some("second")), ("none", None)] {
        let marked =
            format!("# $schema: first.json\nk: v\n---\n# $schema: {directive}\n▏");
        let (_, items) = run(&mut client, &uri, &marked);
        assert_eq!(items.first().map(|item| item.label.as_str()), expected);
    }
    client.shutdown();
}

#[test]
fn bounds_large_and_recursive_schemas() {
    let properties: serde_json::Map<_, _> = (0..600)
        .map(|index| (format!("key{index:03}"), json!({"$ref": "#"})))
        .collect();
    let dir = project(CONFIG);
    let schema = dir.path().join("schema.json");
    fs::write(&schema, json!({"properties": properties}).to_string()).unwrap();
    let (mut client, _) = Client::launch(None, None);
    let uri = file_uri(dir.path(), "test.yaml");
    let (_, items) = run(&mut client, &uri, "key000:\n  key001:\n    ▏");
    assert_eq!(items.len(), 512);
    client.shutdown();
}

fn check_hover_and_completion(root_draft: &str, embedded_draft: &str, name: &Value) {
    let dir = project(CONFIG);
    fs::write(
        dir.path().join("schema.json"),
        json!({
            "$schema": root_draft,
            "definitions": {
                "flag": {"title": "Flag", "type": "boolean"},
                "embedded": {
                    "$schema": embedded_draft,
                    "definitions": {"item": {"properties": {"name": name}}},
                },
            },
            "properties": {
                "item": {"$ref": "#/definitions/embedded/definitions/item"},
            },
        })
        .to_string(),
    )
    .unwrap();
    let (mut client, _) = Client::launch(None, None);
    let uri = file_uri(dir.path(), "test.yaml");
    let (_, items) = run(&mut client, &uri, "item:\n  name: ▏");
    let mut labels: Vec<_> = items.iter().map(|item| item.label.as_str()).collect();
    labels.sort_unstable();
    assert_eq!(labels, ["false", "true"]);
    client.did_open(uri.clone(), "item:\n  name: true\n");
    let _ = client.diagnostics();
    let hover = client.hover(&uri, 1, 3).unwrap();
    assert_eq!(json!(hover)["contents"]["value"], "Flag");
    client.shutdown();
}

const DRAFT_4: &str = "http://json-schema.org/draft-04/schema#";
const DRAFT_7: &str = "http://json-schema.org/draft-07/schema#";
const DRAFT_2020_12: &str = "https://json-schema.org/draft/2020-12/schema";

#[test]
fn an_identifier_keyword_of_another_draft_is_not_an_identifier() {
    check_hover_and_completion(
        DRAFT_2020_12,
        DRAFT_4,
        &json!({"$id": "http://h.example/x", "$ref": "#/definitions/flag"}),
    );
}

#[test]
fn an_invalid_identifier_of_another_draft_is_ignored() {
    check_hover_and_completion(
        DRAFT_4,
        DRAFT_7,
        &json!({"id": "http://[bad", "title": "Flag", "type": "boolean"}),
    );
}

#[test]
fn stops_walking_when_the_work_budget_is_spent() {
    let enumerated = |count: u32| {
        let values: Vec<_> = (0..count).chain([999_999]).collect();
        json!({"anyOf": [{
            "properties": {"n": {"enum": values}, "name": {}}, "required": ["n"],
        }]})
    };
    let shapes =
        |count| json!({"allOf": vec![json!({}); count], "properties": {"name": {}}});
    let patterns = |count| {
        let patterns: serde_json::Map<_, _> = (0..count)
            .map(|index| (format!("^x{index}$"), json!({})))
            .collect();
        json!({"patternProperties": patterns, "additionalProperties": {"const": 1}})
    };
    for (small, large, marked, label) in [
        (enumerated(3), enumerated(300_000), "n: 999999\n▏", "name"),
        (shapes(3), shapes(9000), "▏", "name"),
        (patterns(3), patterns(100), "key: ▏", "1"),
    ] {
        check(&small, &[(marked, &[label])]);
        check(&large, &[(marked, &[])]);
    }
}

#[test]
fn leaves_out_spellings_too_long_for_a_key() {
    check(
        &json!({"properties": {
            "k".repeat(1100): {},
            "value": {"enum": ["x".repeat(1100), true, ""]}
        }}),
        &[
            ("▏", &["value"]),
            ("value: ▏", &["\"\"", "true"]),
            ("value: |\n  te▏xt\n", &[]),
        ],
    );
}
