use std::path::Path;

use ryl::config::YamlLintConfig;
use ryl::lint::lint_str;
use ryl::rules;

#[test]
fn shared_check_analysis_matches_relaxed_helpers_with_unicode() {
    let samples = [
        "café: { z :  Yes ,a: [ 1 ,2 ] }\n",
        "café: &a {x: 1}\ncopy: *a\nunused: &a 2\n",
        "café: *missing\na: True\n",
        "café: 1\ncafé: 2\n",
        "café: .5\noctal: 010\nempty:\nquoted: 'plain'\n",
        "café: !!omap []\nscalar: |\n  words  \n\n",
        "café: &a {x: 1}\ncopy: {<<: *a}\n",
        "%YAML 1.1\n---\ncafé: Yes\n...\n%YAML 1.2\n---\ncafé: True\n",
        "{café: &é 1, b: *é, c: &é 2, d: *absent}\n",
    ];
    for sample in samples {
        for ending in ["\n", "\r\n", "\r"] {
            let content = sample.replace('\n', ending);
            macro_rules! compare {
                ($rule:ident) => {{
                    let cfg = YamlLintConfig::from_toml_str(&format!(
                        "[lint.rules.{}]\n",
                        rules::$rule::ID
                    ))
                    .unwrap();
                    let expected: Vec<_> = rules::$rule::check(
                        &content,
                        &rules::$rule::Config::resolve(&cfg),
                    )
                    .into_iter()
                    .map(|hit| (hit.line, hit.column, hit.message))
                    .collect();
                    let actual: Vec<_> =
                        lint_str(&content, Path::new("in.yaml"), &cfg, Path::new("."))
                            .into_iter()
                            .filter(|hit| hit.rule == Some(rules::$rule::ID))
                            .map(|hit| (hit.line, hit.column, hit.message))
                            .collect();
                    assert_eq!(actual, expected, "{}: {content:?}", rules::$rule::ID);
                }};
            }
            compare!(anchors);
            compare!(braces);
            compare!(brackets);
            compare!(colons);
            compare!(commas);
            compare!(comments);
            compare!(document_start);
            compare!(document_end);
            compare!(empty_values);
            compare!(float_values);
            compare!(key_duplicates);
            compare!(octal_values);
            compare!(quoted_strings);
            compare!(tags);
            compare!(truthy);
        }
    }
}

#[test]
fn a_syntax_error_follows_the_findings_on_the_lines_above_it() {
    let cfg = YamlLintConfig::from_toml_str(
        "[lint.rules]\nanchors = { forbid-unused-anchors = true }\ncolons = 'enable'\n",
    )
    .unwrap();
    for (content, above, syntax) in [
        ("a:  1\nb: [x\nc:  2\n", &[(1, 4, "colons")][..], 3),
        ("a:  1\nb: [x,\ny]\nc:  2\n", &[(1, 4, "colons")], 3),
        ("a:  *x\nb: [x\n", &[(1, 4, "colons"), (1, 5, "anchors")], 2),
        ("a: &x 1\nb: [x\n", &[], 2),
        ("a: &x 1\n---\nb: [x\n", &[(1, 4, "anchors")], 3),
        (
            "a:  1\n# ryl disable\nb:  1\nc: [x\n",
            &[(1, 4, "colons")],
            4,
        ),
        ("%YAML 2.0\n---\na:  1\n", &[], 1),
    ] {
        let problems = lint_str(content, Path::new("in.yaml"), &cfg, Path::new("."));
        let (last, rest) = problems.split_last().unwrap();
        let found: Vec<_> = rest
            .iter()
            .map(|problem| (problem.line, problem.column, problem.rule.unwrap()))
            .collect();
        assert_eq!(found, above, "{content:?}");
        assert_eq!((last.line, last.rule), (syntax, None), "{content:?}");
        assert!(last.message.starts_with("syntax error:"), "{last:?}");
    }
}

#[test]
fn a_finding_above_a_syntax_error_offers_an_unsafe_fix_only_if_one_can_run() {
    for (content, offered) in [
        ("a: yes\n", true),
        ("a: yes\nb: [x\n", false),
        ("a: yes\nb: [c,\nd]\n", true),
    ] {
        for unsafe_fixes in [false, true] {
            let mut cfg =
                YamlLintConfig::from_toml_str("[lint.rules.truthy]\n").unwrap();
            if unsafe_fixes {
                cfg.set_unsafe_fixes(true);
            }
            let problems =
                lint_str(content, Path::new("in.yaml"), &cfg, Path::new("."));
            let truthy = &problems[0];
            assert_eq!(truthy.rule, Some("truthy"), "{content:?}");
            assert_eq!(
                (
                    truthy.hidden_unsafe_fix,
                    truthy.message.contains("unsafe fix")
                ),
                (offered && !unsafe_fixes, offered && unsafe_fixes),
                "{content:?}: {truthy:?}"
            );
        }
    }
}

#[test]
fn a_syntax_error_adds_no_finding_above_it() {
    let cfg = YamlLintConfig::from_toml_str(
        "[lint.rules]\nempty-lines = { max = 1 }\nquoted-strings = 'enable'\n\
         comments-indentation = { allow-any-open-indent = true }\n",
    )
    .unwrap();
    for content in [
        "a: |\n  x\n\n\n  y\nb: @z\n",
        "a: \"x\n\n\n  y\"\nb: @z\n",
        "a:\n  b:\n    c: 1\n  # d\n    e: 2\nf: @g\n",
        "a: 1\n  b: 2\n",
        "{\n  a: b, # ryl disable-line\n  c: 'it's'\n}\n",
        "a: 'x\n    # y\n  it's'\n",
        "a: 'x\n\n\n  it's'\n",
    ] {
        let problems = lint_str(content, Path::new("in.yaml"), &cfg, Path::new("."));
        let [syntax] = &problems[..] else {
            panic!("{content:?}: {problems:?}");
        };
        assert_eq!(syntax.rule, None, "{content:?}");
    }
}

#[test]
fn syntax_errors_after_an_undeclared_alias_match_those_after_a_scalar() {
    let cfg = YamlLintConfig::from_toml_str("[lint.rules.anchors]\n").unwrap();
    let lint =
        |content: &str| lint_str(content, Path::new("in.yaml"), &cfg, Path::new("."));
    for (content, line, column) in [
        ("k: *x\n- y\n", 2, 3),
        ("*x : 1\n- y\n", 2, 3),
        ("k: [*x, *x\nj: 1\n", 2, 1),
        ("- *x\n- *x\nk: 1\n", 3, 1),
        ("k: 1\n---\nk: *x\n- y\n", 4, 3),
        ("k: *x\n---\nk: 1\n- y\n", 4, 3),
        ("k: *x\nj: !e!t v\n", 2, 4),
        ("k: *x\nj: 'open\n", 3, 1),
        ("k: *x\nj: [a,\nb]\n", 3, 1),
        ("k: *x\n- y\nj: 'open\n", 2, 3),
    ] {
        let problems = lint(content);
        let problem = problems.last().unwrap();
        assert_eq!(
            Some(problem),
            lint(&content.replace("*x", "''")).last(),
            "{content:?}"
        );
        assert_eq!(
            (problem.line, problem.column),
            (line, column),
            "{content:?}"
        );
        assert_eq!(problem.rule, None, "{content:?}");
    }
}

#[test]
fn rules_report_past_an_undeclared_alias() {
    let mut cfg = YamlLintConfig::from_toml_str(
        "[lint.rules]\nempty-values = 'enable'\nkey-duplicates = 'enable'\n\
         key-ordering = 'enable'\noctal-values = 'enable'\ntruthy = 'enable'\n\
         schema-dependent-values = 'enable'\n",
    )
    .unwrap();
    for (content, expected) in [
        (
            "a: *missing\nc: yes\nb:\nb: 010\n",
            &[
                (2, 4, "truthy"),
                (3, 1, "key-ordering"),
                (3, 3, "empty-values"),
                (4, 1, "key-duplicates"),
                (4, 1, "key-ordering"),
                (4, 7, "octal-values"),
            ][..],
        ),
        ("a: *missing\n---\nb: yes\n", &[(3, 4, "truthy")]),
        ("*missing : 1\nb: yes\n", &[(2, 4, "truthy")]),
        (
            "a: 22:22\nb: *missing\n",
            &[(1, 4, "schema-dependent-values")],
        ),
    ] {
        for unsafe_fixes in [false, true] {
            cfg.set_unsafe_fixes(unsafe_fixes);
            let problems =
                lint_str(content, Path::new("in.yaml"), &cfg, Path::new("."));
            let found: Vec<_> = problems
                .iter()
                .map(|hit| (hit.line, hit.column, hit.rule.unwrap()))
                .collect();
            assert_eq!(found, expected, "{content:?}");
            assert!(
                problems.iter().all(|hit| {
                    !hit.hidden_unsafe_fix && !hit.message.contains("unsafe fix")
                }),
                "no fix is offered, since none runs: {problems:?}"
            );
        }
    }
}

#[test]
fn an_undeclared_alias_alone_is_no_syntax_error() {
    let cfg = YamlLintConfig::from_toml_str("[lint.rules.anchors]\n").unwrap();
    let long_comment_run = format!("k: *x\nj:\n{}  - y\n", "# c\n".repeat(1100));
    for (content, aliases) in [
        ("k: *x\n", 1),
        ("*x : {*y : [*z]}\n? *x\n: 1\n", 4),
        ("k: &x 1\n---\nk: *x\n", 1),
        (&long_comment_run, 1),
    ] {
        let problems = lint_str(content, Path::new("in.yaml"), &cfg, Path::new("."));
        assert_eq!(problems.len(), aliases, "{content:?}: {problems:?}");
        assert!(problems.iter().all(|hit| hit.rule == Some("anchors")));
    }
}

#[test]
fn direct_helpers_keep_relaxed_input_diagnostics() {
    let cfg = YamlLintConfig::from_yaml_str("extends: default").unwrap();
    let content = "café: [True,\nFalse]\n";
    assert_eq!(
        rules::truthy::check(content, &rules::truthy::Config::resolve(&cfg)).len(),
        2
    );
    let problems = lint_str(content, Path::new("in.yaml"), &cfg, Path::new("."));
    let truthy = problems
        .iter()
        .filter(|problem| problem.rule == Some("truthy"));
    assert_eq!(truthy.count(), 1);
    assert_eq!(problems.last().unwrap().rule, None);
}
