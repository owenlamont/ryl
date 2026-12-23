use ryl_yaml_parser::{Event, Parser, ScalarStyle, ScanError, StructureStyle};

fn parse_events(input: &str) -> Result<Vec<Event<'_>>, ScanError> {
    Parser::new_from_str(input)
        .map(|event| event.map(|(event, _)| event))
        .collect()
}

fn first_error_info(input: &str) -> String {
    for event in Parser::new_from_str(input) {
        if let Err(error) = event {
            return error.info();
        }
    }
    panic!("expected parser error");
}

fn scalar_values(events: &[Event<'_>]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| {
            if let Event::Scalar(value, ..) = event {
                Some(value.to_string())
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn explicit_block_mapping_empty_key_is_null() {
    let events = parse_events("?\n: value\n").unwrap();

    assert_eq!(
        events,
        vec![
            Event::StreamStart,
            Event::DocumentStart(false, None),
            Event::MappingStart(StructureStyle::Block, 0, None),
            Event::Scalar("~".into(), ScalarStyle::Plain, 0, None),
            Event::Scalar("value".into(), ScalarStyle::Plain, 0, None),
            Event::MappingEnd,
            Event::DocumentEnd,
            Event::StreamEnd,
        ]
    );
}

#[test]
fn flow_mapping_entry_without_colon_gets_null_value() {
    let events = parse_events("{foo}").unwrap();

    assert_eq!(scalar_values(&events), vec!["foo", "~"]);
    assert!(matches!(events.get(2), Some(Event::MappingStart(..))));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::MappingEnd))
    );
}

#[test]
fn flow_sequence_explicit_mapping_can_omit_key_and_value() {
    let events = parse_events("[? ]").unwrap();

    assert_eq!(scalar_values(&events), vec!["~", "~"]);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::SequenceStart(..)))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::MappingStart(..)))
    );
}

#[test]
fn flow_sequence_explicit_mapping_can_omit_value() {
    let events = parse_events("[? foo]").unwrap();

    assert_eq!(scalar_values(&events), vec!["foo", "~"]);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::MappingEnd))
    );
}

#[test]
fn flow_sequence_explicit_mapping_can_omit_key_before_value() {
    for (input, value) in [("[? :]", "~"), ("[? : v]", "v"), ("[? # c\n : v]", "v")] {
        let events = parse_events(input).unwrap();

        assert_eq!(scalar_values(&events), vec!["~", value], "{input}");
        assert!(
            events
                .iter()
                .any(|event| matches!(event, Event::MappingStart(..))),
            "{input} should hold a single-pair mapping",
        );
    }
}

#[test]
fn flow_sequence_entry_requires_comma_before_next_collection() {
    assert_eq!(
        first_error_info("[a [b]]"),
        "while parsing a flow sequence, expected ',' or ']'"
    );
}

#[test]
fn repeated_document_end_markers_do_not_start_empty_documents() {
    let events = parse_events("...\n...\n").unwrap();

    assert_eq!(events, vec![Event::StreamStart, Event::StreamEnd]);
}

#[test]
fn block_mapping_rejects_unkeyed_content_after_nested_sequence() {
    assert_eq!(
        first_error_info("a:\n  - b\n c\n"),
        "while parsing a block mapping, did not find expected key"
    );
}

#[test]
fn flow_mapping_requires_comma_between_pairs() {
    assert_eq!(
        first_error_info("{a: b c: d}"),
        "while parsing a flow mapping, did not find expected ',' or '}'"
    );
}

#[test]
fn block_sequence_rejects_explicit_mapping_entry_without_dash() {
    assert_eq!(
        first_error_info("- a\n? b\n"),
        "while parsing a block collection, did not find expected '-' indicator"
    );
}

fn first_error_kind(
    input: &str,
    options: ryl_yaml_parser::Options,
) -> ryl_yaml_parser::ErrorKind {
    Parser::new_from_str_with_options(input, options)
        .find_map(Result::err)
        .unwrap_or_else(|| panic!("{input:?} must fail"))
        .kind()
        .clone()
}

#[test]
fn block_collections_starting_a_node_respect_the_nesting_limit() {
    use ryl_yaml_parser::ErrorKind;
    let limit = ryl_yaml_parser::options! { block_nesting_limit: 0 };
    assert_eq!(
        first_error_kind("- a\n", limit.clone()),
        ErrorKind::RecursionLimitExceeded
    );
    assert_eq!(
        first_error_kind("a: b\n", limit),
        ErrorKind::RecursionLimitExceeded
    );
}

#[test]
fn node_properties_report_undeclared_tags_and_anchor_overflow_in_either_order() {
    use ryl_yaml_parser::ErrorKind;
    let options = ryl_yaml_parser::Options::default();
    assert_eq!(
        first_error_kind("&a !u!x v\n", options),
        ErrorKind::UndeclaredTagHandle
    );
    let mut parser = Parser::new_from_str("!t &a v\n");
    parser.set_anchor_offset(usize::MAX);
    let error = parser
        .find_map(Result::err)
        .expect("anchor ids must not overflow");
    assert_eq!(error.kind(), &ErrorKind::AnchorCountOverflow);
}

#[test]
fn explicit_key_before_a_literal_nul_needs_separation() {
    use ryl_yaml_parser::ErrorKind;
    for strict in [false, true] {
        let options = ryl_yaml_parser::options! { strict_indentation: strict };
        assert_eq!(
            first_error_kind("?\0", options.clone()),
            ErrorKind::ExpectedWhitespace
        );
        let streamed = Parser::new_from_iter_with_options("?\0".chars(), options)
            .find_map(Result::err)
            .expect("a literal NUL is not the end of input");
        assert_eq!(streamed.kind(), &ErrorKind::ExpectedWhitespace);
    }
}
