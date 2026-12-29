#![cfg(feature = "lsp")]
//! Schema completion through the server: accepting a suggestion gives a document that
//! parses with the intended key and value, and every cursor position gets an answer.

use std::fs;

use proptest::prelude::*;
use ryl::yaml_dom::YamlOwned;
use ryl_yaml_parser::{Event, Parser};
use serde_json::json;

use crate::lsp_server::completion::{CONFIG, apply, complete, replaced, run};
use crate::lsp_server::{Client, file_uri, project};

const PIECES: &[&str] = &[
    "a", "é😀", ": ", ":", "#", " #", " ", "\n", "\r\n", "\n  ", "- ", "\"", "'", "{",
    "}", "[", "]", ", ", "|\n", "&x ", "*x", "\t", "? ", "---\n", "\\",
];

/// Whether `text` is empty, an unfinished quoted scalar, or one scalar with no anchor, tag
/// or comment.
fn is_one_scalar(text: &str) -> bool {
    let events = Parser::new_from_str(text).map(|event| event.map(|(event, _)| event));
    let mut scalars = 0;
    for event in events {
        match event {
            Ok(Event::Scalar(_, _, 0, None)) => scalars += 1,
            Ok(
                Event::StreamStart
                | Event::StreamEnd
                | Event::DocumentStart(..)
                | Event::DocumentEnd,
            ) => {}
            Ok(_) => return false,
            Err(_) => return text.trim_start().starts_with(['"', '\'']),
        }
    }
    scalars == usize::from(!text.trim().is_empty())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64,
        failure_persistence: crate::property::failure_persistence!("property_lsp_completion"),
        ..ProptestConfig::default()
    })]

    #[test]
    fn accepted_suggestions_parse_as_intended(
        key in ".{1,24}",
        value in ".{0,32}",
        (before, after) in prop::sample::select(vec![
            ("", ""),
            ("sibling: 1\n", "\nlast: 2\n"),
            ("", "\nlast: 2\nbroken: [\n"),
            ("{", "}"),
            ("{sibling: 1, ", ", last: 2}"),
            ("{sibling: [1], ", ""),
        ]),
    ) {
        let dir = project(CONFIG);
        fs::write(dir.path().join("schema.json"), json!({
            "properties": {key.clone(): {"const": value.clone()}}
        }).to_string()).unwrap();
        let (mut client, _) = Client::launch(None, None);
        let uri = file_uri(dir.path(), "test.yaml");
        let parsed = |text: &str| {
            let text = text.replace("broken: [\n", "");
            let closed = before.starts_with('{') && after.is_empty();
            let text = if closed { text + "}" } else { text };
            YamlOwned::load_from_str(&text).unwrap().remove(0)
        };
        let (text, items) = run(&mut client, &uri, &format!("{before}▏{after}"));
        prop_assert_eq!(items.len(), 1);
        let edited = apply(&text, &items[0]);
        prop_assert!(parsed(&edited).as_mapping_get(&key).unwrap().is_null(), "{edited:?}");
        let typed = edited.strip_suffix(after).unwrap();
        let (text, items) = run(&mut client, &uri, &format!("{typed}▏{after}"));
        prop_assert_eq!(items.len(), 1, "{}", text);
        let edited = apply(&text, &items[0]);
        let yaml = parsed(&edited);
        prop_assert_eq!(yaml.as_mapping_get(&key).unwrap().as_str(), Some(value.as_str()));
        client.shutdown();
    }

    #[test]
    fn every_cursor_position_is_answered(
        pieces in prop::collection::vec(prop::sample::select(PIECES), 0..14),
    ) {
        let dir = project(CONFIG);
        fs::write(dir.path().join("schema.json"), json!({
            "properties": {"a": {"enum": ["#x", true]}, "é😀": {"$ref": "#"}},
            "items": {"$ref": "#"},
        }).to_string()).unwrap();
        let (mut client, _) = Client::launch(None, None);
        let uri = file_uri(dir.path(), "test.yaml");
        let text = pieces.concat();
        client.did_open(uri.clone(), &text);
        let _ = client.diagnostics();
        for (line, content) in (0..).zip(text.split('\n')) {
            for column in 0..=u32::try_from(content.encode_utf16().count()).unwrap() {
                for item in complete(&mut client, &uri, line, column) {
                    apply(&text, &item);
                    // A key may itself end in `:`, which reads as a mapping on its own.
                    let removed = replaced(&text, &item).trim_end_matches(':');
                    prop_assert!(is_one_scalar(removed), "{text:?} loses {removed:?}");
                }
            }
        }
        client.shutdown();
    }
}
