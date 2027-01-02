use ryl::rules::trailing_spaces::{self, Violation};

#[test]
fn nested_explicit_scalar_terminal_indent_is_disposable() {
    let input = "a:\n  |2\n    x\n  ";
    assert_eq!(
        trailing_spaces::check(input),
        vec![Violation { line: 4, column: 1 }]
    );
    assert_eq!(
        trailing_spaces::fix(input).as_deref(),
        Some("a:\n  |2\n    x\n")
    );
}

#[test]
fn fix_trims_siblings_after_nested_block_scalars_without_trimming_content() {
    for header in ["|", ">", "|-", ">-", "|+", ">+", "|2", ">2-", "&a !!str |2"] {
        for (prefix, body, suffix) in [
            ("a:\n  a: ", "", "  b: b \t"),
            ("a:\n  a: ", "    café \t\n", "  b: b \t"),
            ("\u{feff}a:\n  a: ", "    café \t\n", "  b: b \t"),
            ("- a: ", "    café \t\n", "  b: b # c \t"),
            ("a:\n  - ", "", "  # a \t"),
            ("a:\n  - ", "    café \t\n", "  - b \t"),
            ("a:\n  a: ", "    café \t\n     \n", "  # a \t"),
            ("a:\n  a: ", "    café \t\n", "# outside \t"),
            ("a:\n  a: ", "    café \t\n", "... \t"),
        ] {
            for newline in ["\n", "\r\n", "\r"] {
                for ending in ["", newline] {
                    let input = format!("{prefix}{header}\n{body}{suffix}")
                        .replace('\n', newline)
                        + ending;
                    let expected = format!(
                        "{prefix}{header}\n{body}{}",
                        suffix.trim_end_matches([' ', '\t'])
                    )
                    .replace('\n', newline)
                        + ending;
                    assert_eq!(
                        trailing_spaces::fix(&input).as_deref(),
                        Some(expected.as_str()),
                        "{input:?}"
                    );
                    assert_eq!(
                        ryl::yaml_dom::YamlOwned::load_from_str(&input).unwrap(),
                        ryl::yaml_dom::YamlOwned::load_from_str(&expected).unwrap(),
                        "{input:?}"
                    );
                    assert!(trailing_spaces::fix(&expected).is_none(), "{expected:?}");
                }
            }
        }
    }
}

#[test]
fn reports_trailing_space() {
    let input = "---\nsome: text \n";
    let hits = trailing_spaces::check(input);
    assert_eq!(
        hits,
        vec![Violation {
            line: 2,
            column: 11,
        }]
    );
}

#[test]
fn reports_trailing_whitespace_inside_block_scalars_like_yamllint() {
    for (input, expected) in [
        ("lit: |\n  hello  \n  world \n", vec![(2, 8), (3, 8)]),
        ("fold: >\n  foo   \n  bar \n", vec![(2, 6), (3, 6)]),
        ("a: |-\n  x \n", vec![(2, 4)]),
        ("a: |+\n  x \n", vec![(2, 4)]),
        ("a: >-\n  x \n", vec![(2, 4)]),
        ("a: >+\n  x \n", vec![(2, 4)]),
        ("a: |\n  x  \n    y \n", vec![(2, 4), (3, 6)]),
        ("a: |\n  x  ", vec![(2, 4)]),
        ("a: |\n  x\t\n  y \t\n", vec![(2, 4), (3, 4)]),
        ("a: |\r\n  x \r\n", vec![(2, 4)]),
        ("- |\n  x \n- >\n  y  \n", vec![(2, 4), (4, 4)]),
        ("a: |2\n   x \n", vec![(2, 5)]),
        ("a: |+\n  \nb: 1\n", vec![(2, 1)]),
        ("a: |\n  \nb: 1\n", vec![(2, 1)]),
        ("|2\n  x\n  ", vec![(3, 1)]),
        ("g:\n  - &a: |+\n     \n  - x\n", vec![(3, 1)]),
    ] {
        let expected: Vec<_> = expected
            .into_iter()
            .map(|(line, column)| Violation { line, column })
            .collect();
        assert_eq!(trailing_spaces::check(input), expected, "{input:?}");
    }
}

#[test]
fn reports_trailing_tab() {
    let input = "key:\t\n";
    let hits = trailing_spaces::check(input);
    assert_eq!(hits, vec![Violation { line: 1, column: 5 }]);
}

#[test]
fn ignores_clean_lines() {
    let input = "foo: bar\n";
    let hits = trailing_spaces::check(input);
    assert!(hits.is_empty());
}

#[test]
fn handles_crlf_lines() {
    let input = "---\r\nsome: text \r\n";
    let hits = trailing_spaces::check(input);
    assert_eq!(
        hits,
        vec![Violation {
            line: 2,
            column: 11,
        }]
    );
}

#[test]
fn fix_trims_empty_block_scalar_headers_without_touching_bodies() {
    for (input, expected) in [
        ("a: | \t", "a: |"),
        ("a: >+2  # note \t", "a: >+2  # note"),
        ("a: | \t\n  x  ", "a: |\n  x  "),
    ] {
        assert_eq!(trailing_spaces::fix(input).as_deref(), Some(expected));
        assert_eq!(
            ryl::yaml_dom::YamlOwned::load_from_str(input).unwrap(),
            ryl::yaml_dom::YamlOwned::load_from_str(expected).unwrap()
        );
    }
}

#[test]
fn fix_trims_the_line_after_a_blank_only_block_scalar() {
    assert_eq!(
        trailing_spaces::fix("a: |+\n\nb: 1   \n"),
        Some("a: |+\n\nb: 1\n".to_string())
    );
    assert_eq!(
        trailing_spaces::fix("a: |+\nb: 1   \n"),
        Some("a: |+\nb: 1\n".to_string())
    );
}

#[test]
fn fix_strips_only_block_scalar_blank_indentation() {
    for header in ["|", ">", "|-", ">-", "|+", ">+", "|3", ">3-", "|+3"] {
        for newline in ["\n", "\r\n"] {
            for prefix in ["a: ", "root:\n  a: "] {
                let indent = if prefix.starts_with("root") { 5 } else { 3 };
                let spaces = " ".repeat(indent);
                let input = format!(
                    "{prefix}{header}\n{spaces}\n{spaces}x\n{spaces}\n{spaces} \n{spaces}y  \n"
                ).replace('\n', newline);
                let expected = format!(
                    "{prefix}{header}\n\n{spaces}x\n\n{spaces} \n{spaces}y  \n"
                )
                .replace('\n', newline);
                let fixed = trailing_spaces::fix(&input).unwrap();
                assert_eq!(fixed, expected, "{input:?}");
                assert_eq!(
                    ryl::yaml_dom::YamlOwned::load_from_str(&input).unwrap(),
                    ryl::yaml_dom::YamlOwned::load_from_str(&fixed).unwrap()
                );
                assert!(trailing_spaces::fix(&fixed).is_none());
            }
        }
    }
}

#[test]
fn fix_strips_unterminated_block_scalar_indentation() {
    for header in ["|", ">", "|-", ">-", "|+", ">+", "|2", ">2-", "|+2"] {
        for newline in ["\n", "\r\n", "\r"] {
            for body in ["", "  x\n", "\n"] {
                let body = body.replace('\n', newline);
                let input = format!("a: {header}{newline}{body}  ");
                let clips = body == newline && ["|", "|2"].contains(&header);
                let expected = format!(
                    "a: {header}{newline}{body}{}",
                    if header.contains('+') || clips {
                        newline
                    } else {
                        ""
                    }
                );
                assert_eq!(trailing_spaces::fix(&input), Some(expected.clone()));
                assert!(trailing_spaces::fix(&expected).is_none());
            }
        }
    }
}

#[test]
fn fix_keeps_a_tab_that_stops_a_block_scalar_absorbing_a_comment() {
    for input in [
        "a: |\n  text\n\t\n  # note\n",
        "a: >-\n  text\n\t\n    # note\n",
        " |\n *\n\t\n #\n",
        "a: |1\n  text\n\t\n # note\n",
        "a: |\r\n  text\r\n\t\r\n  # note\r\n",
        "a:\n  b: |\n\n\t\n   # note\n",
    ] {
        assert_eq!(trailing_spaces::fix(input), None, "{input:?}");
    }
    for (input, expected) in [
        ("a: |\n  text\n\t\n # note\n", "a: |\n  text\n\n # note\n"),
        ("a: |\n  text\n\t\nb: 1\n", "a: |\n  text\n\nb: 1\n"),
        (
            "a: |\n  text\n\t\n\t\n  # note\n",
            "a: |\n  text\n\t\n\n  # note\n",
        ),
    ] {
        assert_eq!(trailing_spaces::fix(input).as_deref(), Some(expected));
    }
}

#[test]
fn fix_handles_blank_only_block_scalars_and_unterminated_lines() {
    for header in ["|3", ">3", "|3-", ">-3", "|3+", ">+3"] {
        for suffix in ["", "b: 1\n"] {
            for width in [1, 3, 4] {
                let input = format!("a: {header}\n{}\n{suffix}", " ".repeat(width));
                let expected = format!("a: {header}\n\n{suffix}");
                if width <= 3 {
                    assert_eq!(
                        trailing_spaces::fix(&input),
                        Some(expected),
                        "{input:?}"
                    );
                } else {
                    assert!(trailing_spaces::fix(&input).is_none(), "{input:?}");
                }
            }
        }
    }
    for (input, expected) in [
        ("a: |+\n   ", "a: |+\n\n"),
        ("a: |3-\n   ", "a: |3-\n"),
        ("a: |3+\n   x\n   ", "a: |3+\n   x\n\n"),
        ("a: |3+\n    ", "a: |3+\n    "),
        ("a: |3+\n   \t\n   x\n", "a: |3+\n   \t\n   x\n"),
        ("a:\n  a: |\n    café \t", "a:\n  a: |\n    café \t"),
        (
            "a:\n  a: >2\n    café\n     ",
            "a:\n  a: >2\n    café\n     ",
        ),
    ] {
        assert_eq!(
            trailing_spaces::fix(input).unwrap_or_else(|| input.to_owned()),
            expected
        );
    }
}
