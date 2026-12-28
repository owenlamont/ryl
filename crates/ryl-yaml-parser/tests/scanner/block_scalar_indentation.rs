use ryl_yaml_parser::{ErrorKind, Event, Parser, ScalarStyle};

#[allow(clippy::unreachable)]
#[test]
fn yaml_5llu_block_scalar_wrong_indent_should_fail() {
    // It is ONLY an error for any of the leading empty lines to contain MORE spaces than the first non-empty line.
    let yaml_ok = "block scalar: >\n\n  \n   \n    invalid\n";

    let parser = Parser::new_from_str(yaml_ok);

    for next in parser {
        match next {
            Ok((Event::DocumentEnd, _)) => {
                break; // fine
            }
            Err(err) => {
                unreachable!("{} reported for valid YAML", err);
            }
            _ => {}
        }
    }

    // It IS an error for any of the leading empty lines to contain MORE spaces than the first non-empty line.
    let yaml_invalid =
        "block scalar: >\n\n                             \n   \n    invalid\n";

    let parser = Parser::new_from_str(yaml_invalid);

    for next in parser {
        match next {
            Ok((Event::DocumentEnd, _)) => {
                unreachable!("Document end before any error, invalid YAML");
            }
            Err(_err) => {
                break; // fine
            }
            _ => {}
        }
    }
}

#[test]
fn a_tab_led_comment_can_end_an_empty_block_scalar_and_its_document() {
    for (input, value) in [
        ("a: |\n\t# c\n", ""),
        ("a: |+\n\n\t# c\n# d\n", "\n"),
        ("a: |4\n  \t# c\n...\n", ""),
        ("a: |\n\t# c\n---\nb\n", ""),
    ] {
        let events: Vec<_> = Parser::new_from_str(input)
            .map(|event| event.unwrap().0)
            .collect();
        assert!(
            events.iter().any(|event| matches!(
                event,
                Event::Scalar(text, style, ..)
                    if text == value && *style == ScalarStyle::Literal
            )),
            "{input:?}: {events:?}"
        );
    }
}

#[test]
fn a_tab_led_comment_after_an_empty_block_scalar_cannot_precede_content() {
    for (input, kind) in [
        ("a: |\n\t# c\nb: 1\n", ErrorKind::TabAtBlockScalarStart),
        (
            "a: |4\n  \t# c\nb: 1\n",
            ErrorKind::InvalidBlockScalarIndent,
        ),
        ("a: |\n\tx\n", ErrorKind::TabAtBlockScalarStart),
        ("|\n \n\t# c\n", ErrorKind::InvalidBlockScalarIndent),
    ] {
        let mut parser = Parser::new_from_str(input);
        let error = parser.find_map(Result::err);
        assert_eq!(error.unwrap().kind(), &kind, "{input:?}");
        assert!(parser.strict_indentation_error().is_none(), "{input:?}");
    }
}
