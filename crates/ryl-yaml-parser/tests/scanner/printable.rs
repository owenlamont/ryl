use proptest::prelude::*;
use proptest::sample::select;
use ryl_yaml_parser::{ErrorKind, Parser};

/// The first character a block scalar rejects as not `nb-char`, if any.
fn rejected_block_scalar_character(content: &str) -> Option<char> {
    let yaml = format!("|\n  {content}\n");
    Parser::new_from_str(&yaml)
        .find_map(Result::err)
        .map(|error| match error.kind() {
            ErrorKind::UnexpectedCharacter { character } => *character,
            ErrorKind::BomInsideDocument => '\u{feff}',
            kind => panic!("{yaml:?}: unexpected error {kind:?}"),
        })
}

fn is_block_scalar_content(character: char) -> bool {
    matches!(
        character,
        '\t' | '\n' | '\r' | '\x20'..='\x7e' | '\u{85}' | '\u{a0}'..='\u{d7ff}'
            | '\u{e000}'..='\u{fefe}' | '\u{ff00}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}'
    )
}

#[test]
fn long_block_scalar_lines_reject_controls_after_the_word_scan() {
    let prefix = "x".repeat(80);
    assert_eq!(
        rejected_block_scalar_character(&format!("{prefix}\u{80}\u{7f}")),
        Some('\u{80}')
    );
    assert_eq!(
        rejected_block_scalar_character(&format!("{prefix}é\u{10000}")),
        None
    );
}

#[test]
fn short_block_scalar_lines_reject_controls() {
    assert_eq!(rejected_block_scalar_character("a\u{1}b"), Some('\u{1}'));
}

#[test]
fn byte_order_marks_are_content_only_in_quoted_scalars() {
    let rejects = |yaml: &str| {
        [
            Parser::new_from_str(yaml).find_map(Result::err),
            Parser::new_from_iter(yaml.chars()).find_map(Result::err),
        ]
        .map(|error| error.map(|error| error.kind().clone()))
    };
    for yaml in [
        "a: x\u{feff}y\n",
        "a: x\n  \u{feff}y\n",
        "[x\u{feff}, y]\n",
        "a\u{feff}: x\n",
        "a: |\n  x\u{feff}y\n",
        "a: >\n  \u{feff}x\n",
        "# x\u{feff}y\n",
        "a: b # x\u{feff}",
    ] {
        let expected = Some(ErrorKind::BomInsideDocument);
        assert_eq!(rejects(yaml), [expected.clone(), expected], "{yaml:?}");
    }
    for yaml in [
        "a: 'x\u{feff}y'\n",
        "a: \"x\n  \u{feff}y\"\n",
        "\u{feff}# x\na: b\n",
        "a: b\n...\n\u{feff}c: d\n",
    ] {
        assert_eq!(rejects(yaml), [None, None], "{yaml:?}");
    }
}

proptest! {
    #[test]
    fn block_scalars_reject_the_first_character_that_is_not_content(
        prefix_len in 0usize..96,
        suffix in select(vec![
            "plain", "\tafter", "éafter", "\u{85}after", "\u{80}after", "\u{7f}after",
            "é\u{7f}after", "\u{85}\u{9f}after", "\u{10000}\u{ffff}after", "\u{fffe}",
            "\u{d7ff}\u{e000}", "\0", "\u{1f}", "\u{a0}",
            "\u{feff}after", "é\u{feff}\u{7f}", "\u{7f}\u{feff}",
        ]),
    ) {
        let content = "x".repeat(prefix_len) + suffix;
        prop_assert_eq!(
            rejected_block_scalar_character(&content),
            content.chars().find(|&character| !is_block_scalar_content(character))
        );
    }
}
