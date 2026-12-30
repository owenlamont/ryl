//! Property tests that the safe-fix pipeline converges: no fixer needs the
//! `RULE_FIX_MAX_ITERATIONS` cap to stop, the pipeline reaches a fixed point within
//! `FIX_PIPELINE_MAX_PASSES` without revisiting an earlier state (a cycle between
//! fixers), and so one `apply_safe_fixes` call leaves nothing for a second to change.
//!
//! The pipeline is probed by calling each rule's public `fix` in pipeline order,
//! iterating each rule and then the whole pass to a fixed point, so a fixer or pass the
//! caps would silently truncate fails here. The probe must reproduce `apply_safe_fixes`
//! byte-for-byte, which pins its rule table to the production order. The generator
//! (`stack`) stacks file-shape issues around the safe-fix suite's entries so fixers
//! genuinely interact; a deterministic sibling pins a stacked input that several fixers
//! rewrite, so the property cannot pass vacuously.

use crate::property::{ast, config, stack};

use proptest::prelude::*;
use ryl::config::YamlLintConfig;
use ryl::fix::{
    FIX_PIPELINE_MAX_PASSES, RULE_FIX_MAX_ITERATIONS, apply_safe_fixes, safe_fix_start,
};
use ryl::rules::{
    braces, brackets, colons, commas, comments, comments_indentation, document_end,
    document_start, empty_lines, hyphens, key_ordering, new_line_at_end_of_file,
    new_lines, quoted_strings, sequence_ordering, trailing_spaces, truthy,
    yaml_directive,
};
use ryl_yaml_parser::{Scanner, StrInput, TokenType};

use config::{
    SAFE_FIX_RULES, named_config, parse_for_compare, parse_for_compare_migrated,
    reference_safe_eof_append, safe_fix_configs, synthetic_base_dir, synthetic_path,
};
use stack::{Decoration, Filler, FollowOn, StackedDocument, arb_stacked_document};

type RuleFix<'a> = (&'static str, Box<dyn Fn(&str) -> Option<String> + 'a>);

/// The safe-fix rules in the order whose sequential fixes `apply_safe_fixes` reproduces.
/// Every matrix config
/// enables `new-lines`, so the final newline is always the configured one.
fn pipeline_rules(cfg: &YamlLintConfig) -> Vec<RuleFix<'_>> {
    let newline = new_lines::expected_newline(
        new_lines::Config::resolve(cfg),
        new_lines::platform_newline(),
    )
    .into_owned();
    let new_lines_cfg = new_lines::Config::resolve(cfg);
    let comments_cfg = comments::Config::resolve(cfg);
    let comments_indentation_cfg = comments_indentation::Config::resolve(cfg);
    let commas_cfg = commas::Config::resolve(cfg);
    let braces_cfg = braces::Config::resolve(cfg);
    let brackets_cfg = brackets::Config::resolve(cfg);
    let colons_cfg = colons::Config::resolve(cfg);
    let hyphens_cfg = hyphens::Config::resolve(cfg);
    let quoted_strings_cfg = quoted_strings::Config::resolve(cfg);
    let document_start_cfg = document_start::Config::resolve(cfg);
    let document_end_cfg = document_end::Config::resolve(cfg);
    let empty_lines_cfg = empty_lines::Config::resolve(cfg);
    let truthy_cfg = truthy::Config::resolve(cfg);
    let key_ordering_cfg =
        key_ordering::Config::resolve(cfg, std::path::Path::new("t.yaml"));
    let sequence_ordering_cfg =
        sequence_ordering::Config::resolve(cfg, std::path::Path::new("t.yaml"));
    let yaml_directive_cfg = yaml_directive::Config::resolve(cfg);
    vec![
        (
            new_lines::ID,
            Box::new(move |buffer| {
                new_lines::fix(buffer, new_lines_cfg, new_lines::platform_newline())
            }),
        ),
        (
            comments::ID,
            Box::new(move |buffer| comments::fix(buffer, &comments_cfg)),
        ),
        (
            comments_indentation::ID,
            Box::new(move |buffer| {
                comments_indentation::fix(buffer, &comments_indentation_cfg)
            }),
        ),
        (
            commas::ID,
            Box::new(move |buffer| {
                let kept = drop_contradicted_commas(
                    buffer,
                    &commas_cfg,
                    &brackets_cfg,
                    &braces_cfg,
                );
                let spaced =
                    commas::fix(kept.as_deref().unwrap_or(buffer), &commas_cfg);
                spaced.or(kept)
            }),
        ),
        (
            braces::ID,
            Box::new(move |buffer| braces::fix(buffer, &braces_cfg)),
        ),
        (
            brackets::ID,
            Box::new(move |buffer| brackets::fix(buffer, &brackets_cfg)),
        ),
        (
            colons::ID,
            Box::new(move |buffer| colons::fix(buffer, &colons_cfg)),
        ),
        (
            hyphens::ID,
            Box::new(move |buffer| hyphens::fix(buffer, &hyphens_cfg)),
        ),
        (
            new_line_at_end_of_file::ID,
            Box::new(move |buffer| new_line_at_end_of_file::fix(buffer, &newline)),
        ),
        (
            quoted_strings::ID,
            Box::new(move |buffer| quoted_strings::fix(buffer, &quoted_strings_cfg)),
        ),
        (trailing_spaces::ID, Box::new(trailing_spaces::fix)),
        (
            document_start::ID,
            Box::new(move |buffer| document_start::fix(buffer, &document_start_cfg)),
        ),
        (
            document_end::ID,
            Box::new(move |buffer| document_end::fix(buffer, &document_end_cfg)),
        ),
        (
            empty_lines::ID,
            Box::new(move |buffer| empty_lines::fix(buffer, &empty_lines_cfg)),
        ),
        (
            truthy::ID,
            Box::new(move |buffer| truthy::fix(buffer, &truthy_cfg)),
        ),
        (
            key_ordering::ID,
            Box::new(move |buffer| key_ordering::fix(buffer, &key_ordering_cfg, &[])),
        ),
        (
            sequence_ordering::ID,
            Box::new(move |buffer| {
                sequence_ordering::fix(buffer, &sequence_ordering_cfg)
            }),
        ),
        (
            yaml_directive::ID,
            Box::new(move |buffer| {
                yaml_directive::fix(buffer, &yaml_directive_cfg, &[])
            }),
        ),
    ]
}

fn fix_rule_to_fixed_point(
    rule: &str,
    fix: &dyn Fn(&str) -> Option<String>,
    input: &str,
    cfg_name: &str,
) -> Result<String, TestCaseError> {
    let mut current = input.to_string();
    for _ in 0..RULE_FIX_MAX_ITERATIONS {
        match fix(&current) {
            Some(next) if next != current => current = next,
            _ => return Ok(current),
        }
    }
    Err(TestCaseError::fail(format!(
        "'{rule}' fix still changing after {RULE_FIX_MAX_ITERATIONS} iterations under config '{cfg_name}'; input {input:?}; last {current:?}"
    )))
}

/// `buffer` without each trailing flow comma whose `commas` spacing the closing rule
/// overrides with a gap `commas` would respace again.
fn drop_contradicted_commas(
    buffer: &str,
    commas: &commas::Config,
    brackets: &brackets::Config,
    braces: &braces::Config,
) -> Option<String> {
    let target = |current: usize, min: i64, max: i64| {
        let (min, max) = (
            usize::try_from(min).unwrap_or(0),
            usize::try_from(max).unwrap_or(usize::MAX),
        );
        if min > max {
            current
        } else {
            current.clamp(min, max)
        }
    };
    let tokens: Vec<_> = Scanner::new(StrInput::new(buffer))
        .map_while(Result::ok)
        .map(|token| {
            let (span, kind) = token.into_parts();
            (
                span.start
                    .byte_offset()
                    .expect("string input has byte offsets"),
                kind,
            )
        })
        .filter(|(_, kind)| !matches!(kind, TokenType::Comment(..)))
        .collect();
    let mut dropped = Vec::new();
    for pair in tokens.windows(2) {
        let [(comma, TokenType::FlowEntry), (close, closing)] = pair else {
            continue;
        };
        let (min, max) = match closing {
            TokenType::FlowSequenceEnd
                if brackets.forbid() == brackets::Forbid::None =>
            {
                (brackets.min_spaces_inside(), brackets.max_spaces_inside())
            }
            TokenType::FlowMappingEnd if braces.forbid() == braces::Forbid::None => {
                (braces.min_spaces_inside(), braces.max_spaces_inside())
            }
            _ => continue,
        };
        let gap = &buffer[comma + 1..*close];
        let wanted = target(
            gap.len(),
            commas.min_spaces_after(),
            commas.max_spaces_after(),
        );
        if !gap.bytes().all(|byte| matches!(byte, b' ' | b'\t')) {
            continue;
        }
        let closing_gap = target(wanted, min, max);
        if target(
            closing_gap,
            commas.min_spaces_after(),
            commas.max_spaces_after(),
        ) != closing_gap
        {
            dropped.push(*comma);
        }
    }
    (!dropped.is_empty()).then(|| {
        let mut text = buffer.to_string();
        for comma in dropped.into_iter().rev() {
            text.remove(comma);
        }
        text
    })
}

/// One `apply_safe_fixes` pass rebuilt from the rules' own `fix` functions, leaving
/// unparsable input untouched.
fn probe_pass(
    state: &str,
    rules: &[RuleFix<'_>],
    cfg: &YamlLintConfig,
    cfg_name: &str,
) -> Result<String, TestCaseError> {
    if parse_for_compare(state).is_none() {
        return Ok(state.to_string());
    }
    if ryl::format::refusals(state, cfg).iter().any(|notice| {
        notice.message
            == "cannot format this file safely: block scalar value may change"
    }) {
        return rules
            .iter()
            .find(|(rule, _)| *rule == key_ordering::ID)
            .map_or_else(
                || Ok(state.to_string()),
                |(rule, fix)| {
                    fix_rule_to_fixed_point(rule, fix.as_ref(), state, cfg_name)
                },
            );
    }
    rules
        .iter()
        .try_fold(state.to_string(), |content, (rule, fix)| {
            fix_rule_to_fixed_point(rule, fix.as_ref(), &content, cfg_name)
        })
}

/// Re-runs the probe pass from production's starting text until it changes nothing,
/// failing on a revisited state or on exceeding the production pass cap, then checks one
/// `apply_safe_fixes` call lands on that fixed point and stays there. Returns the number
/// of passes that changed the starting text.
fn assert_converges(
    input: &str,
    cfg: &YamlLintConfig,
    cfg_name: &str,
) -> Result<usize, TestCaseError> {
    let rules = pipeline_rules(cfg);
    let fixed = apply_safe_fixes(input, cfg, synthetic_path(), synthetic_base_dir());
    if cfg.schema_directives() {
        prop_assert_eq!(
            ryl::rules::schema::document_directives(input),
            ryl::rules::schema::document_directives(&fixed),
            "schema selection changed"
        );
    }
    let Some(start) =
        safe_fix_start(input, cfg, synthetic_path(), synthetic_base_dir())
    else {
        prop_assert_eq!(&fixed, input, "unrepairable input must stay untouched");
        return Ok(0);
    };
    let mut seen = vec![start];
    for pass in 0..FIX_PIPELINE_MAX_PASSES {
        let state = &seen[pass];
        let next = probe_pass(state, &rules, cfg, cfg_name)?;
        if &next == state {
            prop_assert_eq!(
                &fixed,
                state,
                "rule-by-rule probe disagrees with apply_safe_fixes under config '{}'; input {:?}",
                cfg_name,
                input
            );
            if let Some(before) =
                parse_for_compare_migrated(input, cfg).filter(|_| fixed != input)
            {
                prop_assert!(
                    parse_for_compare_migrated(&fixed, cfg).as_ref() == Some(&before)
                        || reference_safe_eof_append(input, &fixed, cfg),
                    "safe fixes changed the loaded value under config '{}'; input {:?}",
                    cfg_name,
                    input
                );
            }
            let refixed =
                apply_safe_fixes(&fixed, cfg, synthetic_path(), synthetic_base_dir());
            prop_assert_eq!(
                &refixed,
                &fixed,
                "a second apply_safe_fixes still changes the output under config '{}'; input {:?}",
                cfg_name,
                input
            );
            return Ok(pass);
        }
        prop_assert!(
            !seen.contains(&next),
            "fix pipeline cycles after {} passes under config '{}'; input {:?}; states {:?}",
            pass + 1,
            cfg_name,
            input,
            seen
        );
        seen.push(next);
    }
    Err(TestCaseError::fail(format!(
        "fix pipeline did not converge within {FIX_PIPELINE_MAX_PASSES} passes under config '{cfg_name}'; input {input:?}; states {seen:?}"
    )))
}

#[test]
fn declined_version_migration_keeps_comparison_in_the_declared_schema() {
    let input = "%YAML 1.1\r---\rg: false\rdwfgj4_:\r  b :  |2+   \r    \r    rgz99u \r\r    #epc9063 \r\r\r\r  # after \t\r  b: {  ':é世': no,'FALSE': '.\"1é?',x86mqf: '>é*',\"'a'&*\": [  ]  }\t\t \t#  @overlay/match missing_ok=True\r";
    let cfg = named_config("target-1.2-toml");
    let fixed = apply_safe_fixes(input, cfg, synthetic_path(), synthetic_base_dir());
    assert_ne!(fixed, input);
    assert!(fixed.starts_with("%YAML 1.1\r"));
    assert_converges(input, cfg, "target-1.2-toml").unwrap();
}

#[test]
fn version_aware_comparison_still_rejects_changed_resolved_values() {
    let cfg = named_config("target-1.2-toml");
    let before = parse_for_compare_migrated("%YAML 1.1\n---\na: no\n", cfg);
    assert_eq!(
        before,
        parse_for_compare_migrated("%YAML 1.2\n---\na: false\n", cfg)
    );
    assert_ne!(
        before,
        parse_for_compare_migrated("%YAML 1.2\n---\na: no\n", cfg)
    );
    assert_ne!(
        before,
        parse_for_compare_migrated("%YAML 1.1\n---\na: yes\n", cfg)
    );
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: crate::property::failure_persistence!("property_fix_convergence"),
        ..ProptestConfig::default()
    })]

    #[test]
    fn safe_fix_pipeline_converges(document in arb_stacked_document()) {
        let input = document.render();
        for prepared in safe_fix_configs() {
            assert_converges(&input, &prepared.cfg, prepared.name)?;
        }
    }
}

#[test]
fn probe_covers_every_safe_fix_rule() {
    let probed: Vec<&str> = pipeline_rules(named_config("best-practice"))
        .iter()
        .map(|(rule, _)| *rule)
        .collect();
    let mut sorted = probed.clone();
    sorted.sort_unstable();
    let mut expected = SAFE_FIX_RULES.to_vec();
    expected.sort_unstable();
    assert_eq!(
        sorted, expected,
        "probe rule table must match SAFE_FIX_RULES: {probed:?}"
    );
}

#[test]
fn unterminated_keep_scalar_uses_reference_eof_value() {
    let input = "a: |+ \r\n\r\n  ";
    let fixed = "---\na: |+\n\n\n...\n";
    let cfg = named_config("yamllint-default");
    assert!(reference_safe_eof_append(input, fixed, cfg));
    assert_converges(input, cfg, "yamllint-default").unwrap();
    for changed in [
        "---\na: |+\n\n...\n",
        "---\nb: |+\n\n\n...\n",
        "---\na: |+\n\n\n\n...\n",
    ] {
        assert!(
            !reference_safe_eof_append(input, changed, cfg),
            "{changed:?}"
        );
    }
    assert!(!reference_safe_eof_append("a: one", "a: two\n", cfg));
    assert!(!reference_safe_eof_append(
        "a: |+\n  text\n  ",
        "a: |+\n  text\n",
        cfg
    ));
}

#[test]
fn unterminated_keep_scalar_beside_a_migrated_value_keeps_its_eof_value() {
    let cfg = named_config("target-1.2-toml");
    let input = "%YAML 1.1\n---\na: 1_000\nb: >+\n  x\n\n ";
    let fixed = "%YAML 1.2\n---\na: 1000\nb: >+\n  x\n\n\n...\n";
    assert_eq!(
        apply_safe_fixes(input, cfg, synthetic_path(), synthetic_base_dir()),
        fixed
    );
    assert_converges(input, cfg, "target-1.2-toml").unwrap();
    for changed in [
        fixed.replace("1000", "1001"),
        fixed.replace("1000", "1_000"),
        fixed.replace("\n\n\n...", "\n\n..."),
    ] {
        assert!(
            !reference_safe_eof_append(input, &changed, cfg),
            "{changed:?}"
        );
    }
}

#[test]
fn ambiguous_scalar_still_allows_verified_key_ordering() {
    let cfg = named_config("yamllint-default");
    let input = "gt: [1]\r\ng_0: 1\r\nz:\r\n  - !!str |1\r\n \r\n\r\n...\r\na: 1\r\n";
    let fixed = apply_safe_fixes(input, cfg, synthetic_path(), synthetic_base_dir());
    assert!(fixed.find("g_0:") < fixed.find("gt:"), "{fixed:?}");
    assert_converges(input, cfg, "yamllint-default").unwrap();
}

#[test]
fn trailing_comma_the_closing_rule_contradicts_drops_in_one_probe_pass() {
    let cfg = named_config("yamllint-default");
    for gap in [" ", "\t"] {
        let input = format!("a: [b,{gap}]\nk: |4\n       \n");
        assert_eq!(
            apply_safe_fixes(&input, cfg, synthetic_path(), synthetic_base_dir()),
            "---\na: ['b']\nk: |4\n       \n...\n",
            "gap {gap:?}"
        );
        assert_converges(&input, cfg, "yamllint-default").unwrap();
    }
}

#[test]
fn strict_invalid_input_is_fixed_only_where_it_can_be_repaired() {
    let cfg = named_config("yamllint-default");
    for (input, fixed) in [
        (
            "a: [b, # comment\n]\n",
            "---\na: ['b',  # comment\n ]\n...\n",
        ),
        ("z: [b,\n]\na: c\n", "---\na: 'c'\nz: ['b',\n ]\n...\n"),
        ("a: 'x\ny'\n", "---\na: 'x\n y'\n...\n"),
        ("a: 'x\n---\ny'\n", "a: 'x\n---\ny'\n"),
    ] {
        assert_eq!(
            apply_safe_fixes(input, cfg, synthetic_path(), synthetic_base_dir()),
            fixed
        );
        assert_converges(input, cfg, "yamllint-default").unwrap();
    }
}

#[test]
fn stacked_input_engages_several_fixers_and_converges() {
    let document = dirty_stacked_document();
    let input = document.render();
    assert!(
        parse_for_compare(&input).is_some(),
        "stacked input must parse: {input:?}"
    );
    for prepared in safe_fix_configs() {
        let engaged: Vec<&str> = pipeline_rules(&prepared.cfg)
            .iter()
            .filter(|(_, fix)| fix(&input).is_some_and(|fixed| fixed != input))
            .map(|(rule, _)| *rule)
            .collect();
        assert!(
            engaged.len() >= 6,
            "stacked input must engage several fixers under config '{}': {engaged:?}",
            prepared.name
        );
        let passes = assert_converges(&input, &prepared.cfg, prepared.name)
            .unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(
            passes, 1,
            "pipeline must settle in one pass under '{}'",
            prepared.name
        );
    }
}

#[test]
fn comment_under_joined_plain_scalar_is_fixed_in_one_pass() {
    let passes = assert_converges(
        "a: b\n  c\n  # x\nd: e\n",
        named_config("yamllint-default"),
        "yamllint-default",
    )
    .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        passes, 1,
        "comments-indentation skips the continuation line quoted-strings joins, so the \
         comment is re-indented in the same pass"
    );
}

fn dirty_stacked_document() -> StackedDocument {
    use ast::{
        BlockEntry, ColonGap, Document, FlowStyle, InlineComment, NewlineStyle, Node,
        Scalar,
    };
    let plain = |text: &str| Node::Scalar(Scalar::Plain(text.to_string()));
    let entry = |key: &str, value, comment| BlockEntry {
        leading_comment: None,
        key: key.to_string(),
        colon: ColonGap::default(),
        value,
        trailing_inline_comment: comment,
        layout: ast::Layout::default(),
    };
    let dirty_flow = FlowStyle {
        trailing_comma: false,
        inner_padding: 1,
        spaces_before_comma: 1,
        spaces_after_comma: 2,
        spaces_before_colon: 0,
        spaces_after_colon: 1,
    };
    StackedDocument {
        document: Document {
            version_directive: None,
            entries: vec![
                entry(
                    "items",
                    Node::FlowSeq(vec![plain("a"), plain("b")], dirty_flow),
                    Some(InlineComment {
                        whitespace_before_hash: "  ".to_string(),
                        spaces_after_hash: 0,
                        text: "note".to_string(),
                    }),
                ),
                entry(
                    "name",
                    Node::Scalar(Scalar::DoubleQuoted("x".to_string())),
                    None,
                ),
            ],
            newline: NewlineStyle::Crlf,
            has_final_newline: false,
        },
        decorations: vec![
            Decoration {
                leading: Vec::new(),
                trailing_spaces: 2,
            },
            Decoration {
                leading: vec![
                    Filler::Blank { spaces: 1 },
                    Filler::Blank { spaces: 0 },
                    Filler::Blank { spaces: 0 },
                    Filler::Comment {
                        indent: 2,
                        spaces_after_hash: 0,
                        text: "lead".to_string(),
                    },
                ],
                trailing_spaces: 0,
            },
        ],
        start_marker: false,
        end_marker: false,
        follow_ons: vec![
            FollowOn {
                explicit: false,
                comment: true,
                bom: true,
                key: "k".to_string(),
                block: None,
            },
            FollowOn {
                explicit: true,
                comment: false,
                bom: false,
                key: "m".to_string(),
                block: None,
            },
        ],
        trailing_blank_lines: 2,
        repeated: false,
        tail_spaces: 0,
    }
}
