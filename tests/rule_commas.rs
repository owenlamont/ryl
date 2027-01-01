use ryl::rules::commas::{self, Config, Violation};

fn defaults() -> Config {
    Config::new(0, 1, 1)
}

#[test]
fn empty_input_returns_no_diagnostics() {
    let cfg = defaults();
    let diagnostics = commas::check("", &cfg);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
}

#[test]
fn accepts_well_spaced_flow_sequence() {
    let cfg = defaults();
    let diagnostics = commas::check("[1, 2]\n", &cfg);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
}

#[test]
fn reports_space_before_comma() {
    let cfg = defaults();
    let diagnostics = commas::check("[1 ,2]\n", &cfg);
    assert_eq!(
        diagnostics,
        vec![
            Violation {
                line: 1,
                column: 3,
                message: "too many spaces before comma".to_string(),
            },
            Violation {
                line: 1,
                column: 5,
                message: "too few spaces after comma".to_string(),
            },
        ]
    );
}

#[test]
fn reports_missing_space_after_comma() {
    let cfg = defaults();
    let diagnostics = commas::check("[1,2]\n", &cfg);
    assert_eq!(
        diagnostics,
        vec![Violation {
            line: 1,
            column: 4,
            message: "too few spaces after comma".to_string(),
        }]
    );
}

#[test]
fn reports_excess_space_after_comma() {
    let cfg = defaults();
    let diagnostics = commas::check("[1,  2]\n", &cfg);
    assert_eq!(
        diagnostics,
        vec![Violation {
            line: 1,
            column: 5,
            message: "too many spaces after comma".to_string(),
        }]
    );
}

#[test]
fn ignores_newline_after_comma() {
    let cfg = defaults();
    let diagnostics = commas::check("[1,\n  2]\n", &cfg);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
}

#[test]
fn ignores_comma_at_line_start() {
    let cfg = defaults();
    let diagnostics = commas::check("[\n  1\n, 2]\n", &cfg);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
}

#[test]
fn newline_before_comma_is_ignored() {
    let cfg = defaults();
    let diagnostics = commas::check("[1\n, 2]\n", &cfg);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
}

#[test]
fn fixing_keeps_a_comma_on_its_own_line() {
    assert_eq!(
        commas::fix("[1\n,2]\n", &defaults()),
        Some("[1\n, 2]\n".into())
    );
}

#[test]
fn ignores_commas_inside_scalars() {
    let cfg = defaults();
    let diagnostics = commas::check("[\"café, menu\", 3]\n", &cfg);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
}

#[test]
fn respects_relaxed_spacing_config() {
    let cfg = Config::new(-1, 0, -1);
    let diagnostics = commas::check("[1   ,2]\n", &cfg);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
}

#[test]
fn handles_flow_mapping_entries() {
    let cfg = defaults();
    let diagnostics = commas::check("{foo: 1 ,bar: 2}\n", &cfg);
    assert_eq!(
        diagnostics,
        vec![
            Violation {
                line: 1,
                column: 8,
                message: "too many spaces before comma".to_string(),
            },
            Violation {
                line: 1,
                column: 10,
                message: "too few spaces after comma".to_string(),
            },
        ]
    );
}

#[test]
fn allows_comment_after_comma_on_same_line() {
    let cfg = defaults();
    let diagnostics = commas::check("[1, # comment\n  2]\n", &cfg);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
}

#[test]
fn allows_comment_after_comma_with_crlf() {
    let cfg = defaults();
    let diagnostics = commas::check("[1, # comment\r\n  2]\r\n", &cfg);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
}

#[test]
fn carriage_return_after_comma_is_ignored() {
    let cfg = defaults();
    let diagnostics = commas::check("[1,\r\n  2]\r\n", &cfg);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
}

#[test]
fn trailing_spaces_without_next_token_do_not_panic() {
    let cfg = defaults();
    let diagnostics = commas::check("[1,  ", &cfg);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
}

#[test]
fn bare_carriage_return_is_treated_as_line_break() {
    let cfg = defaults();
    let diagnostics = commas::check("[1, 2]\r", &cfg);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
}

#[test]
fn bare_carriage_return_before_comma_is_ignored() {
    let cfg = defaults();
    let diagnostics = commas::check("[1\r, 2]\r", &cfg);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
}

#[test]
fn fix_normalizes_spacing_around_commas() {
    let cfg = defaults();
    let fixed = commas::fix("[1 ,2,  3]\n", &cfg);
    assert_eq!(fixed, Some("[1, 2, 3]\n".to_string()));
}

#[test]
fn fix_handles_flow_mapping_entries() {
    let cfg = defaults();
    let fixed = commas::fix("{foo: 1 ,bar: 2}\n", &cfg);
    assert_eq!(fixed, Some("{foo: 1, bar: 2}\n".to_string()));
}

#[test]
fn fix_ignores_commas_inside_scalars_and_comments() {
    let cfg = defaults();
    let fixed = commas::fix("[\"café, menu\", # comment\n  3]\n", &cfg);
    assert_eq!(fixed, None);
}

#[test]
fn fix_respects_relaxed_spacing_config() {
    let cfg = Config::new(-1, 0, -1);
    let fixed = commas::fix("[1   ,2]\n", &cfg);
    assert_eq!(fixed, None);
}

#[test]
fn fix_returns_none_for_empty_input() {
    let cfg = defaults();
    let fixed = commas::fix("", &cfg);
    assert_eq!(fixed, None);
}

#[test]
fn ignores_commas_inside_double_curly_templates() {
    let cfg = defaults();
    let diagnostics = commas::check("value: {{ foo(1,2) }}\n", &cfg);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics inside template: {diagnostics:?}"
    );
}

#[test]
fn a_template_ends_at_its_own_closing_braces() {
    for template in [
        "{{ a,b }}",
        "{{ f({a},b) }}",
        "{{{ a,b }}}",
        "{{ a,'}}' }}",
        r#"{{ a,"\"}" }}"#,
        "{{ don't,b }}",
    ] {
        let hits = commas::check(&format!("[{template} , x]\n"), &defaults());
        let columns: Vec<_> = hits.iter().map(|hit| hit.column).collect();
        assert_eq!(columns, [template.len() + 2], "{template}");
    }
    for mapping in ["{{ a }, b,c}", "{{a}, b,c}", "{{a:}, b,c}", "{{ 'a:b',c }}"] {
        let hits = commas::check(&format!("- {mapping}\n- {{{{ x }}}}\n"), &defaults());
        assert_eq!(hits.len(), 1, "{mapping}: {hits:?}");
    }
}

#[test]
fn a_quote_hides_template_braces_only_where_yaml_opens_a_scalar() {
    for (input, expected) in [
        ("[{{ user's name }}, {a: 1 , b: 'x'}]\n", &[(1, 26)][..]),
        ("[{{ a -'b}, 1}, {k, '}}', z}, {c , d}]\n", &[(1, 33)]),
        ("[{{ &a '}}' }} , b]\n", &[(1, 15)]),
        ("[{{ '\\' , a }} , b]\n", &[(1, 15)]),
        ("[{{ a # , '}}\n  , c }} , b]\n", &[(2, 9)]),
    ] {
        let hits = commas::check(input, &defaults());
        let found: Vec<_> = hits.iter().map(|hit| (hit.line, hit.column)).collect();
        assert_eq!(found, expected, "{input}: {hits:?}");
    }
}

#[test]
fn fix_ignores_commas_inside_double_curly_templates() {
    let cfg = defaults();
    let fixed = commas::fix("value: {{ foo(1,2) }}\n", &cfg);
    assert_eq!(fixed, None);
}

#[test]
fn column_counts_characters_not_bytes_before_comma() {
    let diagnostics = commas::check("[ééé , a]\n", &defaults());
    assert_eq!(
        diagnostics,
        vec![Violation {
            line: 1,
            column: 5,
            message: "too many spaces before comma".to_string(),
        }]
    );
}

#[test]
fn fix_leaves_unsatisfiable_spacing_after_alone() {
    let cfg = Config::new(0, 3, 1);
    let fixed = commas::fix("[1 ,2]\n", &cfg);
    assert_eq!(fixed, Some("[1,2]\n".to_string()));
}

#[test]
fn multibyte_neighbors_keep_character_columns_and_byte_fixes() {
    for ending in ["\n", "\r\n", "\r"] {
        let input = format!("# 😀{ending}[é ,😀]{ending}");
        let hits = commas::check(&input, &defaults());
        assert_eq!(
            hits.iter()
                .map(|hit| (hit.line, hit.column))
                .collect::<Vec<_>>(),
            vec![(2, 3), (2, 5)]
        );
        assert_eq!(
            commas::fix(&input, &defaults()).unwrap(),
            format!("# 😀{ending}[é, 😀]{ending}")
        );
    }
}
