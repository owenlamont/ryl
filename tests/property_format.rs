//! The formatter's guarantee as properties: every pass in `passes::format_passes` must be
//! idempotent, parse-preserving, value-preserving at the representation level (tags,
//! aliases, duplicate keys and entry order included, resolved against the declared YAML
//! version and under YAML 1.1 too), and must keep every comment beside
//! its node and every anchor and alias name. Folding also keeps the two
//! parser-independent properties in `fold`: only lone spaces become line breaks, and
//! every continuation is deeper than its scalar's owner.
//! G11 excludes complementary line-length lint: docs/formatter.md defines a soft target.
//! G11 exempts value-bearing scalar whitespace: the repair (including a final block marker's newline) must change the independently loaded value.
//! G11 exempts diagnostics matching an actual formatter refusal notice in position and concern.

use crate::property::{
    ast, config, passes, properties, reference, representation, settings, strategy,
};
#[path = "property_format/consistency.rs"]
mod consistency;
use crate::common::encoding;
#[path = "property_format/fold.rs"]
mod fold;
#[path = "common/indentation_render.rs"]
mod indentation_render;

use std::collections::BTreeSet;

use proptest::prelude::*;
use ryl::config::{TargetVersion, YamlLintConfig};
use ryl::fix::apply_safe_fixes;
use ryl::lint::lint_str;
use ryl::rules::indentation::{self, IndentSequencesSetting, SpacesSetting};
use ryl_yaml_parser::{Event, Parser};

use config::{synthetic_base_dir, synthetic_path};
use fold::{arb_fold_document, inserted_breaks, under_indented_break};
use passes::{
    FOLD_TARGETS, FORMAT_OWNED_RULES, FormatPass, fold_alone, format_passes,
    named_pass, yaml_rules_for,
};
use properties::arb_document_with_properties;
use reference::check_values;
use representation::{
    Node, Value, annotations, check_annotations, check_yaml_1_1_preserved,
    representation,
};

#[test]
fn root_marker_text_stays_off_column_zero() {
    for (pass, input, expected) in [
        ("format/default", " --- x\n", " --- x\n"),
        ("format/default", " ... x\r\n", " ... x\n"),
        ("format/default", "a\n...\n --- x\n", "a\n...\n --- x\n"),
        ("format/default", " a\n --- b\n", " a\n --- b\n"),
        ("format/default", " a\n ...", " a\n ...\n"),
        (
            "format/default",
            "  a: 1\n  --- b: 2\n",
            "  a: 1\n  --- b: 2\n",
        ),
        ("format/default", " \"--- x\"\n", " --- x\n"),
        ("format/default", " '--- a\n b'\n", " --- a b\n"),
        ("format/default", " \"---\n ---\ta\"\n", " --- ---\ta\n"),
        ("format/default", "k: \"---\ta\"\n", "k: ---\ta\n"),
        ("format/default", " --- : 1\n", "---: 1\n"),
        ("format/default", " ---x\n", "---x\n"),
        ("format/required", " --- x\n", "'--- x'\n"),
    ] {
        reference::check_strict_events(input, expected).unwrap();
        assert_eq!(
            check_pass(named_pass(pass), input).unwrap(),
            expected,
            "{input:?}"
        );
    }
}

#[test]
fn auto_flow_keeps_collection_properties_on_separate_lines() {
    for (kind, width, input) in [
        ("sequence", 5, "a: &x\n  !!seq\n  - b\n"),
        ("mapping", 8, "a: &x\n  !!map\n  b: c\n"),
    ] {
        let cfg = crate::common::format_config::load(&format!(
            "line-length={width}\n[format]\n{kind}-style='flow'\n{kind}-expand='auto'\n",
        ));
        let format =
            |text: &str| ryl::format::format_str(text, &cfg, synthetic_path(), &[]);
        reference::check_strict_events(input, input).unwrap();
        assert_eq!(check_invariants(&format, input).unwrap(), input);
    }
}

#[test]
fn auto_flow_counts_and_places_properties_below_the_key() {
    for (kind, narrow, wide, flow, block, expected) in [
        (
            "sequence",
            5,
            8,
            "a: &x [b]\n",
            "a: &x\n  - b\n",
            "a:\n  &x [b]\n",
        ),
        (
            "mapping",
            8,
            11,
            "a: &x {b: c}\n",
            "a: &x\n  b: c\n",
            "a:\n  &x {b: c}\n",
        ),
    ] {
        for (width, expected) in [(narrow, block), (wide, expected)] {
            let cfg = crate::common::format_config::load(&format!(
                "line-length={width}\n[format]\n{kind}-style='flow'\n{kind}-expand='auto'\n",
            ));
            let format =
                |text: &str| ryl::format::format_str(text, &cfg, synthetic_path(), &[]);
            for input in [flow, block] {
                assert_eq!(check_invariants(&format, input).unwrap(), expected);
            }
        }
    }
}

#[test]
fn auto_flow_converts_block_values_below_the_key_when_inline_overflows() {
    for (kind, width, flow, block, expected) in [
        ("sequence", 5, "a: [b]\n", "a:\n  - b\n", "a:\n  [b]\n"),
        (
            "mapping",
            8,
            "a: {b: c}\n",
            "a:\n  b: c\n",
            "a:\n  {b: c}\n",
        ),
    ] {
        let cfg = crate::common::format_config::load(&format!(
            "line-length={width}\n[format]\n{kind}-style='flow'\n{kind}-expand='auto'\n",
        ));
        let format =
            |text: &str| ryl::format::format_str(text, &cfg, synthetic_path(), &[]);
        for input in [flow, block] {
            assert_eq!(check_invariants(&format, input).unwrap(), expected);
        }
    }
}

#[test]
fn preserved_flow_collapses_before_an_overflow_fallback() {
    for (kind, width, input, inline, block) in [
        ("sequence", 6, "a: [b\n ]\n", "a: [b]\n", "a:\n    - b\n"),
        (
            "mapping",
            9,
            "a: {b: c\n }\n",
            "a: {b: c}\n",
            "a:\n    b: c\n",
        ),
    ] {
        for (width, expected) in
            [(width - 1, block), (width, inline), (width + 1, input)]
        {
            let cfg = crate::common::format_config::load(&format!(
                "indent-width=4\nline-length={width}\n[format]\n{kind}-style='flow'\n",
            ));
            let format =
                |text: &str| ryl::format::format_str(text, &cfg, synthetic_path(), &[]);
            assert_eq!(check_invariants(&format, input).unwrap(), expected);
        }
    }
}

#[test]
fn copied_multiline_flow_keeps_the_parent_conversion_refusal() {
    let cfg = crate::common::format_config::load(
        "indent-width=4\nline-length=6\n[format]\nsequence-style='flow'\nmapping-style='block'\n",
    );
    let format =
        |text: &str| ryl::format::format_str(text, &cfg, synthetic_path(), &[]);
    let input = "{a: [\n b,\n]}\n";
    check_invariants(&format, input).unwrap();
    assert_eq!(format(input), "{a: [\n    b\n]}\n");
}

#[test]
fn preserved_inline_marker_keeps_the_root_flow_collection_compact() {
    let cfg =
        crate::common::format_config::load("[format]\nsequence-expand='always'\n");
    let format =
        |text: &str| ryl::format::format_str(text, &cfg, synthetic_path(), &[]);
    let input = "--- [a]\n";
    check_invariants(&format, input).unwrap();
    assert_eq!(format(input), input);
}

#[test]
fn quoted_marker_in_a_root_collection_keeps_its_value_after_a_directive() {
    for pass in format_passes() {
        check_pass(pass, "%YAML 1.1\n---\n['---']\n").unwrap();
    }
}

#[test]
fn root_collection_conversion_keeps_the_preceding_comment() {
    for pass in format_passes() {
        check_pass(pass, "# c\n[a]\n").unwrap();
    }
}

#[test]
fn nested_expanded_flow_uses_its_final_column_for_overflow() {
    let cfg = crate::common::format_config::load(
        "indent-width=4\nline-length=6\n[format]\nsequence-style='flow'\nmapping-style='block'\nsequence-expand='always'\n",
    );
    let format =
        |text: &str| ryl::format::format_str(text, &cfg, synthetic_path(), &[]);
    check_invariants(&format, "{a: [b]}\n").unwrap();
    assert_eq!(format("{a: [b]}\n"), "a:\n    - b\n");
}

#[test]
fn large_mixed_collection_epochs_settle_before_parallel_emission() {
    let cfg = crate::common::format_config::load(
        "indent-width=4\nline-length=6\n[format]\nsequence-style='flow'\nmapping-style='block'\nsequence-expand='always'\n",
    );
    let padding = format!("# {}\r", "x".repeat(1_048_576));
    let input = format!("{padding}{{a: [b]}}\r");
    let expected = format!("{}a:\n    - b\n", padding.replace('\r', "\n"));
    for threads in [1, 2] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        let format = |text: &str| {
            pool.install(|| ryl::format::format_str(text, &cfg, synthetic_path(), &[]))
        };
        assert_eq!(format(&input), expected);
        assert_eq!(format(&expected), expected);
    }
}

#[test]
fn collection_below_a_sequence_comment_uses_its_own_column() {
    let cfg = crate::common::format_config::load(
        "line-length=8\n[format]\nsequence-style='flow'\nmapping-style='block'\n",
    );
    let format =
        |text: &str| ryl::format::format_str(text, &cfg, synthetic_path(), &[]);
    let input = "-\n  # x\n  {a: [b]}\n";
    check_invariants(&format, input).unwrap();
    assert_eq!(format(input), "-\n  # x\n  a: [b]\n");
}

#[test]
fn folded_crlf_whitespace_tail_seed_keeps_the_reference_value() {
    let input = "a: >\r\n  a\r\n\r\n\r\n    \r\n\r\n\r\n\r\n";
    let output = "a: >\n  a\n\n\n    \n";
    let normalized = input.replace("\r\n", "\n");
    assert_eq!(ryl::rules::trailing_spaces::fix(&normalized), None);
    assert_eq!(
        ryl::rules::empty_lines::fix(
            &normalized,
            &ryl::rules::empty_lines::Config::new(2, 0, 0)
        ),
        Some(output.to_string())
    );
    assert_eq!(representation(input), representation(output));
    let expected =
        Value::Core(ryl::yaml_dom::ScalarOwned::String("a\n\n\n\n  \n".into()));
    assert!(
        representation(input).unwrap().iter().any(
            |node| matches!(node, Node::Scalar { value, .. } if value == &expected)
        )
    );
    assert!(check_values(input, "a: >\n  a\n\n    \n").is_err());
    assert!(ryl::fix::format_events_match(input, output));
    assert!(!ryl::fix::format_events_match(input, "a: >\n  a\n\n    \n"));
    for pass in format_passes() {
        check_invariants(&pass.format, input).unwrap();
    }
}

#[test]
fn folded_multiple_whitespace_lines_reject_an_invented_newline() {
    let input = "a: >\n  a\n\n    \n    \n\n";
    let equivalent = r#"a: "a\n\n  \n  \n""#;
    let mutated = r#"a: "a\n\n  \n\n  \n""#;
    assert_eq!(check_values(input, equivalent), Ok(()));
    assert!(check_values(input, mutated).is_err());
}

#[test]
fn reference_events_ignore_presentation_but_not_content() {
    let input = "a: &x !!str 'b c'\nd: [e, {f: g}]\nh: *x\n";
    for same in [
        "---\na: &x !!str b c\nd:\n- e\n- f: g\nh: *x\n...\n",
        "a: &x !!str \"b c\"\r\nd: [e, {f: g}]\r\nh: *x\r\n",
        input,
    ] {
        assert_eq!(reference::check_events(input, same), Ok(()), "{same:?}");
    }
    for changed in [
        "a: &x !!str 'b  c'\nd: [e, {f: g}]\nh: *x\n",
        "a: !!str 'b c'\nd: [e, {f: &x g}]\nh: *x\n",
        "a: &x 'b c'\nd: [e, {f: g}]\nh: *x\n",
        "a: &x !!str 'b c'\nd: [e, [f, g]]\nh: *x\n",
        "a: &x !!str 'b c'\nd: [e, {f: g}\nh: *x\n",
    ] {
        assert!(
            reference::check_events(input, changed).is_err(),
            "{changed:?}"
        );
    }
    assert_eq!(reference::check_events("a: [", "a: []\n"), Ok(()));
    assert_eq!(
        reference::check_events("p:\n - |\nq: 1\n", "p:\n  - |\nq: 1\n"),
        Ok(())
    );
    let anchor_like = "i: '&j *x'\n";
    assert_eq!(
        reference::check_events(anchor_like, "i: \"&j *x\"\n"),
        Ok(())
    );
    assert!(reference::check_events(anchor_like, "i: '&j *y'\n").is_err());
    assert_eq!(reference::check_events("a: '🦀#'\n", "a: 🦀#\n"), Ok(()));
    assert!(
        reference::check_events("[&a x, &a y, &b z, *b]\n", "[&a x, &a y, &b z, *a]\n")
            .is_err()
    );
}

#[test]
fn reference_events_keep_the_sibling_after_an_empty_nested_block_scalar() {
    assert_eq!(
        reference::check_events("p:\n- |\nq: 1\n", "p:\n  - |\nq: 1\n"),
        Ok(())
    );
}

#[test]
fn blank_scalar_body_moves_with_its_compact_collection() {
    for input in [
        "? !\n:  a:   |+\n     \n\n   b: x\n",
        "-   a: |+\n     \n\n    b: x\n",
        "- a: |+\n     \n\n  b: x\n",
    ] {
        for pass in passes::format_passes() {
            check_pass(pass, input).unwrap();
        }
    }
}

#[test]
fn reference_parser_crash_names_the_input_and_keeps_the_parser_alive() {
    let overflowing = format!("{}b{}\n", "[".repeat(1000), "]".repeat(1000));
    let crash =
        std::panic::catch_unwind(|| reference::check_events("a: b\n", &overflowing))
            .expect_err("a stack overflow in the reference parser must fail the check");
    let message = crash.downcast_ref::<String>().unwrap();
    assert!(
        message.starts_with("reference parser crashed on \"[[[")
            && message.contains("RangeError"),
        "{message}"
    );
    assert_eq!(reference::check_events("a: c\n", "a: 'c'\n"), Ok(()));
}

#[test]
fn reference_block_scalar_matrix_keeps_each_value() {
    #[derive(serde::Deserialize)]
    struct Case {
        family: String,
        input: String,
        expected: String,
        event: String,
    }
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("fixtures/reference_block_scalars.json"))
            .expect("reference parser matrix is valid JSON");
    let format_cfg = YamlLintConfig::from_toml_str("[format]").unwrap();
    let fix_cfg =
        YamlLintConfig::from_toml_str("[lint.rules]\ntrailing-spaces = 'enable'\n")
            .unwrap();
    for case in cases {
        let expected =
            Value::Core(ryl::yaml_dom::ScalarOwned::String(case.expected.clone()));
        let has_value = |text: &str| {
            representation(text).is_some_and(|nodes| {
                nodes.iter().any(|node| matches!(node, Node::Scalar { value, .. } if value == &expected))
            })
        };
        assert!(
            has_value(&case.input),
            "{}: {:?}: {}: {:?}",
            case.family,
            case.input,
            case.event,
            representation(&case.input)
        );
        if case.expected.contains(' ') {
            assert!(
                ryl::rules::trailing_spaces::check(&case.input).is_empty(),
                "{}: {:?}: {}",
                case.family,
                case.input,
                case.event
            );
        }
        let formatted =
            ryl::format::format_str(&case.input, &format_cfg, synthetic_path(), &[]);
        assert!(
            has_value(&formatted),
            "{}: {:?} -> {:?}: {}",
            case.family,
            case.input,
            formatted,
            case.event
        );
        check_values(&case.input, &formatted).unwrap();
        let fixed = apply_safe_fixes(
            &case.input,
            &fix_cfg,
            synthetic_path(),
            synthetic_base_dir(),
        );
        assert!(
            has_value(&fixed),
            "{}: {:?} -> {:?}: {}",
            case.family,
            case.input,
            fixed,
            case.event
        );
        check_values(&case.input, &fixed).unwrap();
    }
}

#[test]
fn block_scalar_tab_after_indent_keeps_reference_value() {
    let input = "k0: |\n  aaa aaa\n  \taaa |\n";
    let expected = Value::Core(ryl::yaml_dom::ScalarOwned::String(
        "aaa aaa\n\taaa |\n".into(),
    ));
    assert!(
        representation(input).is_some_and(|nodes| {
            nodes.iter().any(
                |node| matches!(node, Node::Scalar { value, .. } if value == &expected),
            )
        }),
        "{:?}",
        representation(input)
    );
    check_pass(named_pass("fix/yamllint-default"), input).unwrap();
}

#[test]
fn root_explicit_block_scalar_properties_keep_reference_value() {
    for (input, expected) in [
        (
            "&a |2\n  x\n  ",
            Value::Core(ryl::yaml_dom::ScalarOwned::String(" x\n \n".into())),
        ),
        ("!foo |2\n  x\n  ", Value::Application(" x\n \n".into())),
    ] {
        let nodes = representation(input).expect("reference root scalar parses");
        assert!(
            nodes.iter().any(
                |node| matches!(node, Node::Scalar { value, .. } if value == &expected)
            ),
            "{input:?}: reference event has scalar value {:?}; oracle {nodes:?}",
            expected
        );
        let cfg = YamlLintConfig::from_toml_str("[format]").unwrap();
        let output = ryl::format::format_str(input, &cfg, synthetic_path(), &[]);
        check_values(input, &output).unwrap();
    }
}

#[test]
fn a_comment_after_an_indicated_block_scalar_stays_out_of_its_value() {
    let refused = "k:\n-  a: |1\n     x\n   # c\n";
    for (input, expected) in [
        (refused, refused),
        (
            "k:\n-  a: |2\n     x\n   # c\n",
            "k:\n  - a: |2\n      x\n     # c\n",
        ),
        (
            "-   a: |4\n          \n     # c\n",
            "- a: |4\n        \n     # c\n",
        ),
    ] {
        reference::check_strict_events(input, expected).unwrap();
        let output = check_pass(named_pass("format/default"), input).unwrap();
        assert_eq!(output, expected, "{input:?}");
    }
}

#[test]
fn a_tab_before_a_comment_does_not_count_towards_a_block_scalars_indent() {
    for input in ["k: |1\n  x\n\t# c\n", "k: |\n\n\t# c\n"] {
        let (code, _, stderr, _) = crate::common::cli::ryl_on(
            Some("[format]\n"),
            input,
            &["format", "--check"],
        );
        assert_eq!(code, 0, "{input:?}: {stderr}");
    }
}

#[test]
fn a_block_scalar_moves_with_its_key_when_format_disable_follows() {
    let indicated = "-   key: >1\n        x\n# ryl format-disable\n";
    for (config, input, expected) in [
        ("", indicated, "- key: >1\n      x\n# ryl format-disable\n"),
        (
            "dash-on-own-line = true\n",
            indicated,
            "-\n  key: >1\n      x\n# ryl format-disable\n",
        ),
        (
            "",
            "k:\n- |\n  x\n# ryl format-disable\n",
            "k:\n  - |\n      x\n# ryl format-disable\n",
        ),
    ] {
        reference::check_strict_events(input, expected).unwrap();
        let config = format!("[format]\n{config}");
        let (_, _, stderr, output) =
            crate::common::cli::ryl_on(Some(&config), input, &["format"]);
        assert_eq!(output, expected, "{stderr}");
    }
}

#[test]
fn a_blank_block_scalar_in_a_nested_sequence_is_trimmed_in_one_pass() {
    for opener in ["-", "?"] {
        let input = format!("{opener}    - >7\n          \n{opener} t\n");
        let output = check_pass(named_pass("format/default"), &input).unwrap();
        assert_eq!(output, format!("{opener} - >7\n\n{opener} t\n"));
    }
}

#[test]
fn a_comment_ending_an_empty_block_scalar_stays_a_comment() {
    for (input, expected) in [
        ("a: |4 \n  # c\n", "a: |4\n  # c\n"),
        ("|4 \n  # c\n", "|4\n  # c\n"),
        (
            "-   a: |2\n     # c\n    b: 1\n",
            "- a: |2\n  # c\n  b: 1\n",
        ),
        ("a: >4\n  \n  # c \nb: 1\n", "a: >4\n\n# c\nb: 1\n"),
    ] {
        reference::check_strict_events(input, expected).unwrap();
        let output = check_pass(named_pass("format/default"), input).unwrap();
        assert_eq!(output, expected, "{input:?}");
        check_pass(named_pass("fix/yamllint-default"), input).unwrap();
    }
}

#[test]
fn rewriting_a_root_block_scalar_counts_its_indicator_from_minus_one() {
    let format = "[format]\n";
    let fold = "line-length = 9\n[format]\nfold-long-lines = true\n";
    let fix = "[lint.rules]\ntrailing-spaces = 'enable'\ndocument-end = 'enable'\n";
    for (config, input, expected) in [
        (format, "|1 \n\ttext  \n", "|1\n\ttext  \n"),
        (format, "|1 \n# text  \n \n", "|1\n# text  \n \n"),
        (format, "|2 \n  text\n ", "|2\n  text\n"),
        (format, "|+2\n text\n  ", "|+2\n text\n  \n"),
        (fold, ">2\n aaa bbb ccc\n", ">2\n aaa bbb\n ccc\n"),
        (fold, ">1\naaa bbb ---\n", ">1\naaa bbb ---\n"),
        (fix, "|1 \n# text  \n \n", "|1\n# text  \n \n...\n"),
        (fix, "|2 \n text  \n \n", "|2\n text  \n\n...\n"),
    ] {
        let cfg = YamlLintConfig::from_toml_str(config).unwrap();
        let output = if config == fix {
            apply_safe_fixes(input, &cfg, synthetic_path(), synthetic_base_dir())
        } else {
            ryl::format::format_str(input, &cfg, synthetic_path(), &[])
        };
        assert_eq!(output, expected, "{input:?}");
        reference::check_strict_events(input, &output).unwrap();
    }
}

#[test]
fn nested_blank_block_scalar_before_dedented_mapping_is_not_rewritten() {
    let input = "a:\n  b: |-\n    \n\nc: x\n";
    let format_cfg =
        YamlLintConfig::from_toml_str("[format]\nmax-blank-lines = 0\n").unwrap();
    let fix_cfg = YamlLintConfig::from_toml_str(
        "[lint.rules]\ntrailing-spaces = 'enable'\nempty-lines = 'enable'\n",
    )
    .unwrap();
    assert_eq!(
        ryl::format::format_str(input, &format_cfg, synthetic_path(), &[]),
        input
    );
    assert_eq!(
        apply_safe_fixes(input, &fix_cfg, synthetic_path(), synthetic_base_dir()),
        input
    );
    assert!(
        ryl::format::refusals(input, &format_cfg)
            .iter()
            .any(|notice| {
                notice.message
                    == "cannot format this file safely: block scalar value may change"
            })
    );
}

#[test]
fn explicit_blank_scalar_before_document_end_uses_key_indent() {
    let input = "? a\n:  a: |3+\n    \n\n\n...\n# gap\nvz: 1\n";
    let fixed = ryl::rules::trailing_spaces::fix(input).unwrap();
    assert_eq!(fixed, input.replacen("    \n", "\n", 1));
    reference::check_strict_events(input, &fixed).unwrap();
    let expected = Value::Core(ryl::yaml_dom::ScalarOwned::String("\n\n\n\n".into()));
    assert!(
        representation(input).is_some_and(|nodes| {
            nodes.iter().any(
                |node| matches!(node, Node::Scalar { value, .. } if value == &expected),
            )
        }),
        "{:?}",
        representation(input)
    );
    let cfg = YamlLintConfig::from_toml_str("[format]\n").unwrap();
    let output = ryl::format::format_str(input, &cfg, synthetic_path(), &[]);
    check_values(input, &output).unwrap();
}

#[test]
fn compact_mapping_blank_scalar_before_document_end_keeps_reference_value() {
    let input = "a:\n  - a: |\n      \n...\na: 1\n";
    let expected = Value::Core(ryl::yaml_dom::ScalarOwned::String(" \n".into()));
    assert!(representation(input).is_some_and(|nodes| {
        nodes.iter().any(
            |node| matches!(node, Node::Scalar { value, .. } if value == &expected),
        )
    }));
    let cfg = YamlLintConfig::from_toml_str("indent-width = 76\n[format]\n").unwrap();
    let output = ryl::format::format_str(input, &cfg, synthetic_path(), &[]);
    check_values(input, &output).unwrap();
}

#[test]
fn explicit_key_sequence_blank_scalar_uses_the_dash_indent() {
    for input in [
        "? a\n: - |1   \n    \n\n\n\n",
        "---\n? a\n: - |1\n    \n\n\n\n...\n",
    ] {
        let expected = Value::Core(ryl::yaml_dom::ScalarOwned::String(" \n".into()));
        let nodes = representation(input).expect("explicit key scalar parses");
        assert!(
            nodes.iter().any(
                |node| matches!(node, Node::Scalar { value, .. } if value == &expected),
            ),
            "{input:?}: {nodes:?}"
        );
    }
}

#[test]
fn compact_explicit_key_scalar_refuses_marker_shift() {
    let input = "? a\r\n:   -   !!str >  \r\n    \r\n    -   !local\r\n      a: [p_0 ,tRUE ,'True']\r\n";
    let format_cfg = YamlLintConfig::from_toml_str("[format]\n").unwrap();
    assert_eq!(
        ryl::format::format_str(input, &format_cfg, synthetic_path(), &[]),
        input
    );
    assert!(
        ryl::format::refusals(input, &format_cfg)
            .iter()
            .any(|notice| {
                notice.message
                    == "cannot format this file safely: block scalar value may change"
            })
    );
    let fix_cfg = YamlLintConfig::from_toml_str(
        "[lint.rules]\ncolons = 'enable'\nhyphens = 'enable'\ntrailing-spaces = 'enable'\n",
    )
    .unwrap();
    assert_eq!(
        apply_safe_fixes(input, &fix_cfg, synthetic_path(), synthetic_base_dir()),
        input
    );
}

#[test]
fn nested_blank_scalar_before_sibling_key_refuses_reindent() {
    let input =
        "? a\n: -\n    a: &blk >\n      \n        \n\n         \n\n\n    a: x\n";
    let expected = Value::Core(ryl::yaml_dom::ScalarOwned::String(
        " \n   \n\n    \n".into(),
    ));
    assert!(representation(input).is_some_and(|nodes| {
        nodes.iter().any(
            |node| matches!(node, Node::Scalar { value, .. } if value == &expected),
        )
    }));
    let cfg = YamlLintConfig::from_toml_str("[format]\n").unwrap();
    assert_eq!(
        ryl::format::format_str(input, &cfg, synthetic_path(), &[]),
        input
    );
    assert!(ryl::format::refusals(input, &cfg).iter().any(|notice| {
        notice.message
            == "cannot format this file safely: block scalar value may change"
    }));
}

#[test]
fn keep_scalar_with_comment_shaped_content_refuses_rewrite() {
    let input = "a:\n  - |+\n    #x \n\n  - y\n";
    let cfg = YamlLintConfig::from_toml_str("[format]\n").unwrap();
    assert_eq!(
        ryl::format::format_str(input, &cfg, synthetic_path(), &[]),
        input
    );
    assert!(ryl::format::refusals(input, &cfg).iter().any(|notice| {
        notice.message
            == "cannot format this file safely: block scalar value may change"
    }));
}

#[test]
fn cr_only_scalar_refusal_exempts_unchanged_lint_findings() {
    let input = "a:\r   - |+  \r     #grj  \r     paa5114   \r\r\r";
    let cfg = YamlLintConfig::from_toml_str(&consistency::agreeing_lint("[format]\n"))
        .unwrap();
    let (output, notices) = ryl::fix::rewrite_str(
        input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        ryl::config::SourceKind::Yaml,
        ryl::fix::Rewrite::Format,
    );
    assert!(output.is_none());
    let problems = lint_str(input, synthetic_path(), &cfg, synthetic_base_dir());
    assert!(
        problems.iter().all(|problem| {
            consistency::refused(input, input, problem, &notices, &problems)
        }),
        "{notices:?}: {problems:?}"
    );
}

#[test]
fn folded_keep_terminal_blank_line_matches_reference_value() {
    for (input, expected) in [
        ("a: >+2\n  ", "\n\n"),
        ("a: >+2\n\n", "\n\n"),
        ("a: >+\n  x\n  ", "x\n\n\n"),
        ("a: >+\n  \n  ", "\n\n\n\n"),
        ("a: >+\n  \n\n", "\n\n\n\n"),
        ("a: >1+\n   \n\n", "  \n\n\n\n"),
        ("- >+2\n ", "\n\n"),
        ("- >+2\n  ", "\n\n"),
        ("- >+2\n   ", " \n"),
        ("'it''s': >1+\n    \n", "   \n"),
        ("'it''s': >1+\n    \n\n", "   \n\n\n\n"),
        ("---\nit's: >1+\n    \n\n...\n", "   \n\n\n\n"),
    ] {
        let nodes = representation(input).expect("folded keep scalar parses");
        assert!(nodes.iter().any(|node| matches!(node, Node::Scalar { value: Value::Core(ryl::yaml_dom::ScalarOwned::String(value)), .. } if value == expected)),
            "{input:?}: expected reference value {expected:?}, got {nodes:?}");
    }
}

#[test]
fn explicit_terminal_content_line_matches_reference_value() {
    let input = "a: |1\n \n le4 ";
    let expected = Value::Core(ryl::yaml_dom::ScalarOwned::String("\nle4 \n".into()));
    assert!(representation(input).is_some_and(|nodes| {
        nodes.iter().any(
            |node| matches!(node, Node::Scalar { value, .. } if value == &expected),
        )
    }));
}

#[test]
fn wide_indent_with_blank_scalar_reports_a_refusal() {
    let input = "a:\r\n  -  a :  !!str |3- \r\n       \r\n         \r\n\r\n\r\n     # h3\r\n     h0_: {  '<<' : [  kc''1 ,\"0x-1\" ,tail \t ,'a:,!['  ]  }\r\n";
    let table = "indent-width = 188\nline-length = 18613\n[format]\nquote-style = 'preserve'\nline-ending = 'cr-lf'\ndocument-start = 'add'\ndocument-end = 'preserve'\nfold-long-lines = false\nbrace-spacing = false\npreview = false\ncomment-spacing = 145\ncomment-starting-space = 'preserve'\nmax-blank-lines = 137\nsequence-style = 'flow'\nmapping-style = 'preserve'\nindent-sequences = true\ndash-on-own-line = false\n";
    let agreeing = consistency::agreeing_lint(table);
    let cfg = YamlLintConfig::from_toml_str(&agreeing).unwrap();
    let (formatted, notices) = ryl::fix::rewrite_str(
        input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        ryl::config::SourceKind::Yaml,
        ryl::fix::Rewrite::Format,
    );
    let output = formatted.unwrap_or_else(|| input.to_string());
    let before = lint_str(input, synthetic_path(), &cfg, synthetic_base_dir());
    let mut problems = lint_str(&output, synthetic_path(), &cfg, synthetic_base_dir());
    problems.retain(|problem| {
        !consistency::content_whitespace(
            &output,
            problem.rule,
            problem.line,
            problem.column,
        ) && !consistency::refused(input, &output, problem, &notices, &before)
    });
    assert!(
        problems.is_empty(),
        "output {output:?}; problems {problems:?}; notices {notices:?}"
    );
}

#[test]
fn literal_clip_blank_only_eof_matches_reference_value() {
    for input in ["a: |\n\n\n", "---\na: |\n\n\n...\n"] {
        let nodes = representation(input).expect("literal clip scalar parses");
        assert!(nodes.iter().any(|node| matches!(node, Node::Scalar { value: Value::Core(ryl::yaml_dom::ScalarOwned::String(value)), .. } if value == "\n")),
            "{input:?}: reference event is =VAL |\\n, oracle {nodes:?}");
        check_pass(named_pass("fix/yamllint-default"), input).unwrap();
    }
}

#[test]
fn a_tab_line_after_a_blank_only_literal_settles_in_one_run() {
    let cfg = YamlLintConfig::from_toml_str("[format]").unwrap();
    for (input, expected) in [
        ("- |\n \n\t", "- |\n"),
        ("a: |2\n\n\t\n\t\n", "a: |2\n"),
        ("- |\n\n \n\t", "- |\n\n\n"),
    ] {
        let output = ryl::format::format_str(input, &cfg, synthetic_path(), &[]);
        assert_eq!(output, expected, "{input:?}");
        check_pass(named_pass("format/default"), input).unwrap();
    }
}

#[test]
fn one_terminal_blank_after_clipped_literal_is_removable() {
    let input = "a:\r  a: |\r\r";
    let cfg = YamlLintConfig::from_toml_str(&consistency::agreeing_lint("[format]\n"))
        .unwrap();
    let output = ryl::format::format_str(input, &cfg, synthetic_path(), &[]);
    assert!(!output.ends_with("\n\n"), "{output:?}");
    check_values(input, &output).unwrap();
    assert!(lint_str(&output, synthetic_path(), &cfg, synthetic_base_dir()).is_empty());
}

#[test]
fn keep_scalar_eof_blank_line_survives_a_reindent_that_empties_it() {
    let cfg = YamlLintConfig::from_toml_str(
        "line-length = 12\nindent-width = 1\n[format]\nfold-long-lines = true\n",
    )
    .unwrap();
    let format =
        |text: &str| ryl::format::format_str(text, &cfg, synthetic_path(), &[]);
    for input in [
        "tail: |+\n  h67x6\ncollection_0: |+\n  h67x6\n ",
        "a: >+\r\n  h\r\n ",
    ] {
        check_invariants(&format, input).unwrap();
    }
}

#[test]
fn leading_space_before_header_only_scalar_is_fixable() {
    let input = " \na: |";
    let cfg = YamlLintConfig::from_toml_str("[format]\n").unwrap();
    let output = ryl::format::format_str(input, &cfg, synthetic_path(), &[]);
    assert!(!output.starts_with(" \n"), "{output:?}");
    check_values(input, &output).unwrap();
}

#[test]
fn tagged_header_only_scalar_keeps_its_yaml_1_1_value() {
    check_yaml_1_1_preserved("a: !!str |", "a: !!str |\n...\n").unwrap();
}

/// yamllint's `default` preset, bar the lint-owned `truthy` and the preserved
/// `document-start`, and the quoted-strings options the formatter page documents as
/// accepting zero-config output.
fn profile_anchor_configs() -> &'static [YamlLintConfig; 2] {
    static CONFIGS: std::sync::LazyLock<[YamlLintConfig; 2]> = std::sync::LazyLock::new(
        || {
            [
                YamlLintConfig::from_yaml_str(
                    "extends: default\nrules:\n  truthy: disable\n  document-start: disable\n",
                )
                .expect("the default preset loads"),
                YamlLintConfig::from_toml_str(
                    "[lint.rules.quoted-strings]\nquote-type = 'single'\n\
                     required = 'only-when-needed'\n\
                     allow-double-quotes-for-escaping = true\nallow-quoted-quotes = true\n",
                )
                .expect("the quoted-strings config loads"),
            ]
        },
    );
    &CONFIGS
}

fn check_preserved(input: &str, output: &str) -> Result<(), String> {
    check_values(input, output)?;
    check_annotations(input, output)
}

fn check_strict(text: &str) -> Result<(), String> {
    ryl_yaml_parser::Parser::new_from_str_with_options(
        text,
        ryl_yaml_parser::options! { strict_indentation: true },
    )
    .collect::<Result<Vec<_>, _>>()
    .map(drop)
    .map_err(|error| format!("strict output: {error}: {text:?}"))
}

fn check_invariants(
    format: &dyn Fn(&str) -> String,
    input: &str,
) -> Result<String, String> {
    let once = check_first_run(format, input)?;
    check_settled(format, &once)?;
    Ok(once)
}

fn check_first_run(
    format: &dyn Fn(&str) -> String,
    input: &str,
) -> Result<String, String> {
    let once = format(input);
    check_preserved(input, &once)?;
    if once != input {
        check_strict(&once)?;
    }
    Ok(once)
}

fn check_settled(format: &dyn Fn(&str) -> String, once: &str) -> Result<(), String> {
    let twice = format(once);
    if twice != once {
        return Err(format!("idempotence: once {once:?}; twice {twice:?}"));
    }
    Ok(())
}

fn check_yaml_1_1_values(
    format: &dyn Fn(&str) -> String,
    input: &str,
) -> Result<(), String> {
    let once = format(input);
    check_yaml_1_1_preserved(input, &once)
}

fn check_pass(pass: &FormatPass, input: &str) -> Result<String, String> {
    check_first_run(&pass.format, input)
        .and_then(|once| {
            check_settled(&pass.format, &once).or_else(|violation| {
                if !passes::may_need_second_run(&pass.cfg, input) {
                    return Err(violation);
                }
                let twice = check_first_run(&pass.format, &once)?;
                check_settled(&pass.format, &twice)
            })?;
            if pass.cfg.schema_directives()
                && ryl::rules::schema::document_directives(input)
                    != ryl::rules::schema::document_directives(&once)
            {
                return Err("schema selection changed".to_owned());
            }
            if pass.cfg.target_version() != TargetVersion::Yaml12 {
                check_yaml_1_1_preserved(input, &once)?;
            }
            Ok(once)
        })
        .map_err(|violation| format!("pass '{}' on {input:?}: {violation}", pass.name))
}

#[test]
fn a_tab_ended_file_keeps_the_spaces_of_its_blank_block_scalar() {
    for pass in ["format/default", "fix/yamllint-default"] {
        for header in ["- |-", "- |", "- >", "a: |-", "a:\n  b: |-"] {
            let input = format!("{header}\n     \n\t\n");
            assert_eq!(check_pass(named_pass(pass), &input).unwrap(), input);
        }
        check_pass(named_pass(pass), "- |+\n  \n\t\n").unwrap();
    }
    let format = &named_pass("format/default").format;
    for (input, output) in [
        ("- |-\n  \n", "- |-\n"),
        ("- |-\n  \n\n", "- |-\n"),
        ("- |-\n \n\t\n", "- |-\n"),
        ("- |2-\n   \n\t\n", "- |2-\n   \n"),
    ] {
        assert_eq!(check_invariants(format, input).unwrap(), output);
    }
}

#[test]
fn a_comment_below_a_collapsed_mapping_settles_when_reindenting_is_refused() {
    let format = &named_pass("format/mixed-collections").format;
    for (input, output) in [
        (
            "a:\n g: x\n # c\nb: |\n\t#\n",
            "a: {g: x}\n# c\nb: |\n\t#\n",
        ),
        (":\n g: ''\n #\n:\t#\n", ": {g: ''}\n#\n:\t #\n"),
        (
            "- !local\n   g: x\n   # c\n- |\n\t#\n",
            "- !local {g: x}\n# c\n- |\n\t#\n",
        ),
    ] {
        assert_eq!(check_invariants(format, input).unwrap(), output);
    }
}

#[test]
fn a_comment_beside_tab_indented_content_settles_when_another_document_moves() {
    let format = &named_pass("format/default").format;
    for (tabbed, output) in [
        ("k:\n   # c\n   \tword\n", "k:\n    # c\n   \tword\n"),
        (
            "k:\n  {\n  # c\n  \ta: 1,\n  # d\n  \tb: 2\n  }\n",
            "k:\n  {\n   # c\n  \ta: 1,\n   # d\n  \tb: 2\n  }\n",
        ),
        ("b: |\n  t\n\t#\n # c\n", "b: |\n  t\n\t#\n # c\n"),
    ] {
        assert_eq!(
            check_invariants(format, &format!("{tabbed}---\n-   a: 1\n    b: 2\n"))
                .unwrap(),
            format!("{output}---\n- a: 1\n  b: 2\n")
        );
    }
}

#[test]
fn a_broken_nested_flow_needs_at_most_two_runs_under_a_short_line_length() {
    let input = "? - {\n    a}\n: {aa: {a: [aaaaaa,aa]}}\n";
    check_pass(named_pass("format/flow-patterns"), input).unwrap();
}

#[test]
fn directive_profile_preserves_spelling_without_changing_zero_config_profiles() {
    let source = "#$schema: none\nx: 1\n";
    assert_eq!(
        (named_pass("format/preview").format)(source),
        (named_pass("format/default").format)(source)
    );
    assert_eq!(
        (named_pass("format/schema-directives").format)(source),
        source
    );
}

#[test]
fn omitted_mapping_key_formats_without_indentation_errors() {
    let input = ":  a\n";
    let cfg =
        YamlLintConfig::from_toml_str("[lint.rules]\nindentation='enable'\n").unwrap();
    let (formatted, refusals) = ryl::fix::rewrite_str(
        input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        ryl::config::SourceKind::Yaml,
        ryl::fix::Rewrite::Format,
    );
    let output = formatted.expect("the extra space after the colon needs formatting");
    assert!(refusals.is_empty(), "{refusals:?}");
    assert!(ryl::format::conflicts(&cfg).is_empty());
    let problems = lint_str(&output, synthetic_path(), &cfg, synthetic_base_dir());
    assert!(problems.is_empty(), "{problems:?}");
    check_invariants(
        &|text| ryl::format::format_str(text, &cfg, synthetic_path(), &[]),
        input,
    )
    .unwrap();
}

#[test]
fn implicit_collection_key_quote_refusals_survive_a_document_marker() {
    let input = "[a, {b: c}]: |\n  a";
    let cfg = YamlLintConfig::from_toml_str("[format]\ndocument-start = 'add'\n[lint.rules.quoted-strings]\nrequired = true\ncheck-keys = true\n").unwrap();
    let (output, notices) = ryl::fix::rewrite_str(
        input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        ryl::config::SourceKind::Yaml,
        ryl::fix::Rewrite::Format,
    );
    let output = output.unwrap();
    assert_eq!(output, "---\n[a, {b: c}]: |\n  a\n");
    assert!(
        notices
            .iter()
            .any(|notice| notice.rule == Some("quoted-strings")
                && notice.message
                    == "cannot add quotes inside an implicit collection key; use an explicit `?` key")
    );
    let before = lint_str(input, synthetic_path(), &cfg, synthetic_base_dir());
    let problems = lint_str(&output, synthetic_path(), &cfg, synthetic_base_dir());
    assert_eq!(problems.len(), 3);
    assert!(
        problems.iter().all(|problem| consistency::refused(
            input, &output, problem, &notices, &before
        )),
        "{problems:?}: {notices:?}"
    );
}

#[test]
fn anchored_sequence_after_omitted_key_converts_to_block() {
    let input = ": &a [b]\n";
    let cfg =
        YamlLintConfig::from_toml_str("[format]\nsequence-style='block'\n").unwrap();
    let output = ryl::format::format_str(input, &cfg, synthetic_path(), &[]);
    assert_ne!(output, input);
    check_invariants(
        &|text| ryl::format::format_str(text, &cfg, synthetic_path(), &[]),
        input,
    )
    .unwrap();
}

#[test]
fn explicit_key_nested_flow_overflow_converges_in_one_pass() {
    let input = "? a\n: [[b]]\n";
    let settings =
        "line-length=5\n[format]\nsequence-style='flow'\nindent-sequences=false\n";
    let cfg = YamlLintConfig::from_toml_str(settings).unwrap();
    check_invariants(
        &|text| ryl::format::format_str(text, &cfg, synthetic_path(), &[]),
        input,
    )
    .unwrap();
}

#[test]
fn anchored_sequence_nested_flow_uses_the_body_column() {
    let input = "- &a [[b]]\n";
    let cfg = YamlLintConfig::from_toml_str(
        "indent-width=3\nline-length=7\n[format]\nsequence-style='flow'\n",
    )
    .unwrap();
    let format =
        |text: &str| ryl::format::format_str(text, &cfg, synthetic_path(), &[]);
    assert_eq!(format(input), "- &a\n  - [b]\n");
    check_invariants(&format, input).unwrap();
}

#[test]
fn mapping_below_dash_measures_nested_flow_at_its_indentation() {
    let input = "-\n  &a {b: [c]}\n";
    let cfg = YamlLintConfig::from_toml_str(
        "indent-width=3\nline-length=8\n[format]\nsequence-style='flow'\nmapping-style='flow'\n",
    )
    .unwrap();
    let format =
        |text: &str| ryl::format::format_str(text, &cfg, synthetic_path(), &[]);
    assert_eq!(format(input), "-\n   &a\n   b:\n      - c\n");
    check_invariants(&format, input).unwrap();
}

#[test]
fn collection_properties_keep_nested_flow_widths_stable() {
    for properties in ["&a", "!t", "&a !t", "!t &a"] {
        for expand in ["auto", "never", "preserve", "always"] {
            for (body, width) in [
                ("[[b]]", 7),
                ("[{b: c}]", 10),
                ("{b: [c]}", 8),
                ("{b: {c: d}}", 11),
            ] {
                let cfg = YamlLintConfig::from_toml_str(&format!(
                    "indent-width=3\nline-length={width}\n[format]\nsequence-style='flow'\nmapping-style='flow'\nsequence-expand='{expand}'\nmapping-expand='{expand}'\n"
                ))
                .unwrap();
                let format = |text: &str| {
                    ryl::format::format_str(text, &cfg, synthetic_path(), &[])
                };
                for input in [
                    format!("- {properties} {body}\n"),
                    format!("-\n  {properties} {body}\n"),
                    format!("- {properties}\n  {body}\n"),
                ] {
                    check_invariants(&format, &input)
                        .unwrap_or_else(|error| panic!("{input:?}, {expand}: {error}"));
                }
            }
        }
    }
}

#[test]
fn parent_properties_do_not_narrow_a_next_line_flow_value() {
    for properties in ["&a", "!t"] {
        let input = format!(
            "parent: {properties}\n    item:\n        [{}]\n",
            "b".repeat(29)
        );
        let output = check_pass(named_pass("format/flow-expand-auto"), &input).unwrap();
        assert_eq!(output, input);
    }
}

#[test]
fn split_explicit_key_keeps_its_question_mark_as_the_mapping_column() {
    let cfg = crate::common::format_config::load(
        "line-length=7\n[format]\nsequence-style='flow'\nmapping-style='block'\nsequence-expand='auto'\nmapping-expand='auto'\n",
    );
    let format =
        |text: &str| ryl::format::format_str(text, &cfg, synthetic_path(), &[]);
    check_invariants(&format, "?\n  k\n: 0\nabc: {v: [x]}\n").unwrap();
}

#[test]
fn colon_prefixed_plain_key_keeps_its_blank_block_scalar_value() {
    check_pass(named_pass("format/default"), "':foo': |1\n  \nnext: 1\n").unwrap();
}

/// Formats `input` and checks its ambiguous block scalar notice against a fresh analysis
/// of the output, returning the output and whether the write reported one.
fn check_ambiguity_notice(input: &str) -> (String, bool) {
    let cfg = YamlLintConfig::from_toml_str("[format]\n").unwrap();
    let (output, notices) = ryl::fix::rewrite_str(
        input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        ryl::config::SourceKind::Yaml,
        ryl::fix::Rewrite::Format,
    );
    let output = output.unwrap_or_else(|| input.to_owned());
    let ambiguous = |notices: &[ryl::lint::LintProblem]| {
        notices.iter().any(|notice| {
            notice.message
                == "cannot format this file safely: block scalar value may change"
        })
    };
    let reported = ambiguous(&notices);
    assert_eq!(
        reported,
        ambiguous(&ryl::format::refusals(&output, &cfg)),
        "{input:?} -> {output:?}"
    );
    (output, reported)
}

#[test]
fn joining_a_dash_can_leave_a_keep_scalar_ambiguous() {
    for (input, expected, reported) in [
        ("-\n  a: |+\n\n  # x\n", "- a: |+\n\n  # x\n", true),
        ("-\n  a: |\n\n  # x\n", "- a: |\n\n  # x\n", false),
        ("-\n  a: |\n\n    x\n", "- a: |\n\n    x\n", false),
        ("-\n  a: |\n\n \n  # x\n", "-\n  a: |\n\n \n  # x\n", true),
    ] {
        assert_eq!(
            check_ambiguity_notice(input),
            (expected.to_owned(), reported)
        );
    }
}

#[test]
fn explicit_value_compact_sequence_keeps_its_blank_block_scalar_value() {
    check_reindent("? q\n: -  k: |1+\n     \n", 4).unwrap();
}

fn check_tab_repair(input: &str) -> Result<(), TestCaseError> {
    let strict = ryl_yaml_parser::Parser::new_from_str_with_options(
        input,
        ryl_yaml_parser::options! { strict_indentation: true },
    )
    .collect::<Result<Vec<_>, _>>();
    let valid = reference::sorted_values(input).is_some();
    prop_assert_eq!(strict.is_ok(), valid, "{:?}: {:?}", input, strict);
    let relaxed =
        ryl_yaml_parser::Parser::new_from_str(input).all(|event| event.is_ok());
    let cfg = YamlLintConfig::from_toml_str("[format]").unwrap();
    for output in [
        ryl::format::format_str(input, &cfg, synthetic_path(), &[]),
        apply_safe_fixes(input, &cfg, synthetic_path(), synthetic_base_dir()),
    ] {
        if !valid && relaxed {
            prop_assert_ne!(output.as_str(), input);
        }
        if output != input {
            prop_assert!(
                reference::sorted_values(&output).is_some(),
                "{input:?} -> {output:?}"
            );
            check_preserved(input, &output).map_err(TestCaseError::fail)?;
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: crate::property::failure_persistence!("property_format"),
        ..ProptestConfig::default()
    })]

    #[test]
    fn block_scalar_whitespace_keeps_the_guarantee(input in properties::arb_whitespace_block_scalar()) {
        for pass in format_passes() {
            check_pass(pass, &input).map_err(TestCaseError::fail)?;
        }
    }

    #[test]
    fn unterminated_spaces_keep_the_guarantee(input in properties::arb_unterminated_spaces()) {
        for pass in format_passes() {
            check_pass(pass, &input).map_err(TestCaseError::fail)?;
        }
    }

    #[test]
    fn displaced_comments_keep_the_guarantee(input in properties::arb_displaced_comment()) {
        for pass in format_passes() {
            check_pass(pass, &input).map_err(TestCaseError::fail)?;
        }
    }

    #[test]
    fn a_write_reports_each_block_scalar_its_output_leaves_ambiguous(
        input in properties::arb_blank_led_block_scalar(),
    ) {
        check_ambiguity_notice(&input);
    }

    #[test]
    fn expression_preferences_keep_values_and_reach_a_fixed_point(
        expression in fold::arb_expression(),
        root in any::<bool>(),
        style in 0..4u8,
        width in 1..100u16,
        quote in prop::sample::select(vec!["single", "double", "preserve"]),
        keep_quotes in any::<bool>(),
        newline in prop::sample::select(vec!["\n", "\r\n"]),
    ) {
        let mut scalar = String::new();
        match style {
            0 => scalar = expression.clone(),
            1 => ast::Scalar::SingleQuoted(expression.clone()).render(&mut scalar),
            2 => ast::Scalar::DoubleQuoted(expression.clone()).render(&mut scalar),
            _ => scalar = format!(">-\n  {expression}"),
        }
        let prefix = if root { "" } else { "expression: " };
        let input = format!("{prefix}{scalar}\n").replace('\n', newline);
        let entries = crate::format_expression::ENTRY.replace("$.expression", if root { "$" } else { "$.expression" });
        let table = format!("line-length = {width}\n[format]\nprose-wrap = 'always'\nquote-style = '{quote}'\nkeep-quotes = {keep_quotes}\n{entries}");
        let cfg = crate::common::format_config::load(&table);
        let format = |input: &str| ryl::format::format_str(input, &cfg, synthetic_path(), &[]);
        check_invariants(&format, &input).map_err(TestCaseError::fail)?;
        let output = format(&input);
        reference::check_strict_events(&input, &output).map_err(TestCaseError::fail)?;
    }

    #[test]
    fn collection_layout_uses_final_spellings_and_positions(
        (input, config) in properties::arb_collection_layout(),
    ) {
        let cfg = YamlLintConfig::from_toml_str(&config).unwrap();
        let format = |text: &str| ryl::format::format_str(text, &cfg, synthetic_path(), &[]);
        check_invariants(&format, &input).map_err(TestCaseError::fail)?;
    }

    #[test]
    fn single_pairs_in_flow_collections_keep_their_events(
        input in properties::arb_flow_pairs(),
        config in settings::arb_format_config(),
    ) {
        let cfg = YamlLintConfig::from_toml_str(&config).unwrap();
        let format = |text: &str| ryl::format::format_str(text, &cfg, synthetic_path(), &[]);
        let output = check_invariants(&format, &input).map_err(TestCaseError::fail)?;
        reference::check_strict_events(&input, &output).map_err(TestCaseError::fail)?;
    }

    #[test]
    fn a_nested_flow_places_its_parent_alike_whether_or_not_it_is_empty(
        (config, input, empty, filled) in properties::arb_flow_around_entry(),
    ) {
        let cfg = YamlLintConfig::from_toml_str(&config).unwrap();
        let format = |entry| {
            let input = input.replace("ENTRY", entry);
            ryl::format::format_str(&input, &cfg, synthetic_path(), &[])
        };
        let (with_empty, with_filled) = (format(empty), format(filled));
        prop_assert_eq!(with_empty, with_filled.replace(filled, empty));
    }

    #[test]
    fn quoted_indicator_scalars_keep_their_value(
        value in strategy::arb_quoted_payload(),
        double in any::<bool>(),
        schema in prop::sample::select(vec!["", "%YAML 1.1\n---\n", "%YAML 1.2\n---\n"]),
        properties in prop::sample::select(vec!["", "!!str ", "&a ", "!!str &a "]),
        position in prop::sample::select(vec![("", "\n"), ("- ", "\n"), ("a: ", "\n"), ("[", "]\n")]),
    ) {
        let scalar = if double { ast::Scalar::DoubleQuoted(value.clone()) } else { ast::Scalar::SingleQuoted(value.clone()) };
        let mut quoted = String::new();
        scalar.render(&mut quoted);
        let input = format!("{schema}{}{properties}{quoted}{}", position.0, position.1);
        let nodes = representation(&input).expect("quoted scalar parses");
        let loaded = nodes.iter().rev().find_map(|node| match node {
            Node::Scalar { value, .. } => Some(value),
            _ => None,
        });
        let expected = if schema.contains("1.1") && properties.contains("!!str") {
            Value::Spelling(value)
        } else {
            Value::Core(ryl::yaml_dom::ScalarOwned::String(value))
        };
        prop_assert_eq!(loaded, Some(&expected));
        for pass in format_passes() {
            check_pass(pass, &input).map_err(TestCaseError::fail)?;
        }
    }

    #[test]
    fn repaired_flow_output_parses_strictly(
        values in prop::collection::vec("[a-z]{1,8}", 2..8),
        width in 1u8..5,
        mapping in any::<bool>(),
        comment in any::<bool>(),
    ) {
        let separator = if comment { ", # keep\n" } else { ",\n" };
        let body = if mapping {
            values.iter().enumerate().map(|(index, value)| format!("k{index}: {value}")).collect::<Vec<_>>().join(separator)
        } else {
            values.join(separator)
        };
        let input = format!("flow: {}{body}{}\n", if mapping { '{' } else { '[' }, if mapping { '}' } else { ']' });
        let cfg = YamlLintConfig::from_toml_str(&format!("indent-width = {width}\n[format]")).unwrap();
        let output = ryl::format::format_str(&input, &cfg, synthetic_path(), &[]);
        prop_assert_ne!(&input, &output);
        prop_assert!(ryl_yaml_parser::Parser::new_from_str_with_options(
            &output, ryl_yaml_parser::options! { strict_indentation: true },
        ).collect::<Result<Vec<_>, _>>().is_ok(), "output must parse strictly");
        check_preserved(&input, &output).map_err(TestCaseError::fail)?;
        prop_assert_eq!(ryl::format::format_str(&output, &cfg, synthetic_path(), &[]), output);
        let fixed = apply_safe_fixes(&input, &cfg, synthetic_path(), synthetic_base_dir());
        prop_assert_ne!(&fixed, &input);
        prop_assert!(ryl_yaml_parser::Parser::new_from_str_with_options(
            &fixed, ryl_yaml_parser::options! { strict_indentation: true },
        ).collect::<Result<Vec<_>, _>>().is_ok(), "fixed output must parse strictly");
        check_preserved(&input, &fixed).map_err(TestCaseError::fail)?;
    }

    #[test]
    fn repaired_quoted_continuations_keep_their_value(
        lines in prop::collection::vec(
            (prop::sample::select(vec!["one", "b: 1", "- two", "# three", "---", "---x", "...", "é", ""]), 0usize..4, any::<bool>()),
            1..5,
        ),
        last_indent in 0usize..3,
        double in any::<bool>(),
        escaped_breaks in any::<bool>(),
        (before, depth, after) in prop::sample::select(vec![
            ("a: ", 0usize, "\nz: 1\n"),
            ("- ", 0, "\n- z\n"),
            ("-\t", 0, "\n-\tz\n"),
            ("a:\n  b: ", 2, "\n  z: 1\n"),
            ("- a: ", 2, " # keep\n"),
            ("a: &x [", 0, ", z]\n"),
            ("a: ", 0, "\n"),
        ]),
        final_newline in any::<bool>(),
    ) {
        let after = if final_newline { after } else { after.trim_end() };
        let (quote, first) = if double { ('"', r#"\tq\""#) } else { ('\'', "it''s") };
        let last = lines.len() - 1;
        let structural = std::cell::Cell::new(false);
        let render = |valid: bool| {
            let continuations: String = lines.iter().enumerate().map(|(index, (text, indent, tab))| {
                let leading = if valid {
                    " ".repeat(depth + 1)
                } else {
                    let indent = if index == last { last_indent.min(depth) } else { *indent };
                    let tab = if *tab && indent <= depth { "\t" } else { "" };
                    let marker = indent == 0 && text.starts_with(['-', '.']);
                    if marker || indent <= depth && matches!(*text, "b: 1" | "- two" | "# three") {
                        structural.set(true);
                    }
                    format!("{}{tab}", " ".repeat(indent))
                };
                let escaped = double && escaped_breaks && (index == 0 || !lines[index - 1].0.is_empty());
                let line_break = if escaped { "\\\n" } else { "\n" };
                format!("{line_break}{leading}{text}")
            }).collect();
            format!("{before}{quote}{first}{continuations}{quote}{after}")
        };
        let (input, valid) = (render(false), render(true));
        reference::check_strict_events(&valid, &valid).map_err(TestCaseError::fail)?;
        let cfg = YamlLintConfig::from_toml_str("[format]").unwrap();
        let format = |text: &str| ryl::format::format_str(text, &cfg, synthetic_path(), &[]);
        let fix = |text: &str| apply_safe_fixes(text, &cfg, synthetic_path(), synthetic_base_dir());
        for rewrite in [&format as &dyn Fn(&str) -> String, &fix] {
            let output = rewrite(&input);
            if structural.get() {
                prop_assert_eq!(&output, &input);
                continue;
            }
            prop_assert_ne!(&output, &input);
            reference::check_strict_events(&valid, &output).map_err(TestCaseError::fail)?;
            check_preserved(&valid, &output).map_err(TestCaseError::fail)?;
            prop_assert_eq!(rewrite(&output), output);
        }
    }

    #[test]
    fn tabs_before_a_node_follow_the_reference_parser(
        host in prop::sample::select(vec![
            "@\n", "--- @\n", "-@\n", "- -@\n", "- a\n-@\n", "- k:\n   @\n", "?@\n", "? a\n: @\n",
            "k:@\n", "k:\n@\n", "k: &a\n @\n", "a: 1\n@\n", "[a,\n@]\n", "k: [\n @]\n",
        ]),
        lead in "[ \t]{0,3}",
        node in prop::sample::select(vec![
            "b", "'b'", "k: v", "'k': v", "? a", "- b", "[a]", "{a: 1}", "&x k: v", "&x\n   - b", "# c\n   k: v",
            "b\n@\n   c", "k: b\n@\n     c", "b\n@# c\n   d",
        ]),
        blank in "[ \t]{0,3}",
    ) {
        let input = host.replace('@', &format!("{lead}{}", node.replace('@', &blank)));
        check_tab_repair(&input)?;
    }

    #[test]
    fn tabs_after_a_block_scalar_follow_the_reference_parser(
        host in prop::sample::select(vec![
            "a: @b: 1\n", "- @- b\n", "- k: @  b: 1\n", "k:\n    - @    - b\n", "? @: b\n", "a: @", "a: @---\nb\n",
        ]),
        header in prop::sample::select(vec!["|", ">", "|-", ">+", "|+ # c"]),
        tail in prop::collection::vec(
            prop::sample::select(vec!["", "\t", " \t ", "\t\t", "# c", "\t# c", "         # c"]), 0..=3,
        ),
        ending in prop::sample::select(vec!["\n", "\r\n", "\r"]),
    ) {
        let tail: String = tail.iter().map(|line| format!("{line}\n")).collect();
        let input = host.replace('@', &format!("{header}\n        text\n{tail}")).replace('\n', ending);
        check_tab_repair(&input)?;
    }

    #[test]
    fn imported_format_config_keeps_the_guarantee(
        document in arb_document_with_properties(),
        source in crate::property::migration_strategy::arb_source(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(source.filename), &source.body).unwrap();
        let migration = ryl::migrate::migrate_configs(&ryl::migrate::MigrateOptions {
            from: Some(source.tool), project_root: Some(dir.path().to_path_buf()),
            user_config: None, write_mode: ryl::migrate::WriteMode::Preview,
            output_mode: ryl::migrate::OutputMode::IncludeToml,
            cleanup: ryl::migrate::SourceCleanup::Delete,
        }).unwrap();
        prop_assert_eq!(migration.entries.len(), 1);
        let table = &migration.entries[0].toml;
        let cfg = YamlLintConfig::from_toml_str(table).unwrap();
        let pass = FormatPass {
            name: format!("{:?}: {table}", source.tool), cfg: cfg.clone(),
            format: Box::new(move |input| ryl::format::format_str(input, &cfg, synthetic_path(), &[])),
        };
        check_pass(&pass, &document.render()).map_err(TestCaseError::fail)?;
        let witness = "root:\n   value: [ 1,2 ]\n";
        let output = check_pass(&pass, witness).map_err(TestCaseError::fail)?;
        prop_assert_ne!(output, witness);
    }

    #[test]
    fn random_format_config_keeps_the_guarantee(
        document in arb_document_with_properties(),
        table in settings::arb_format_config(),
    ) {
        let cfg = crate::common::format_config::load(&table);
        let pass = FormatPass {
            name: table,
            cfg: cfg.clone(),
            format: Box::new(move |input| {
                ryl::format::format_str(input, &cfg, synthetic_path(), &[])
            }),
        };
        check_pass(&pass, &document.render()).map_err(TestCaseError::fail)?;
    }

    #[test]
    fn root_explicit_block_scalar_keeps_reference_value(
        style in prop::sample::select(vec!['|', '>']),
        chomp in prop::sample::select(vec!["", "-", "+"]),
        digit in 1usize..=4,
        extra in 0usize..=2,
        text in prop::sample::select(vec!["x", "\tx", "# x", "---x", "a b c d e f"]),
        comment_dedent in 0usize..=3,
        blank in 0usize..=4,
        marker in any::<bool>(),
        ended in any::<bool>(),
    ) {
        let dedent = if text.starts_with('#') { comment_dedent } else { 0 };
        let body = format!("{}{text}", " ".repeat((digit - 1 + extra).saturating_sub(dedent)));
        let blank_ended = format!("{}{style}{digit}{chomp}\n{body}\n{}\n",
            if marker { "---\n" } else { "" }, " ".repeat(blank));
        let input = format!("{blank_ended}{body}{}", if ended { "\n" } else { "" });
        let events: Vec<_> = Parser::new_from_str(&input).map_while(Result::ok).collect();
        let parsed = events.iter().find_map(|(event, _)| match event {
            Event::Scalar(value, ..) => Some(value.replace('\n', "\\n").replace('\t', "\\t")),
            _ => None,
        });
        prop_assert_eq!(parsed.map(|value| vec![value]), reference::sorted_values(&input));
        for pass in [
            named_pass("format/default"),
            named_pass("format/non-defaults"),
            named_pass("fix/yamllint-default"),
        ] {
            check_pass(pass, &input).map_err(TestCaseError::fail)?;
            check_pass(pass, &blank_ended).map_err(TestCaseError::fail)?;
        }
    }

    #[test]
    fn blank_only_block_scalar_at_eof_keeps_its_value(
        header in prop::sample::select(vec!["|", "|-", "|+", ">", ">-", ">+", "|2", "|2-", "|+2", "|2+", ">+2", ">2+"]),
        width in 1usize..=5,
        newline in prop::sample::select(vec!["\n", "\r\n"]),
        tail in prop::collection::vec(prop::sample::select(vec!["", "\t", " \t"]), 0..=2),
        marker in any::<bool>(),
    ) {
        // A wider line above a tab is text to the reference parser and an error to others.
        let width = if tail.is_empty() { width } else { 1 };
        let mut input = format!("- {header}{newline}{}", " ".repeat(width));
        for line in tail {
            input.push_str(newline);
            input.push_str(line);
        }
        if marker {
            input.push_str(newline);
            input.push_str("...");
            input.push_str(newline);
        }
        for pass in [named_pass("format/default"), named_pass("format/non-defaults")] {
            check_pass(pass, &input).map_err(TestCaseError::fail)?;
        }
    }

}

#[test]
fn lenient_repairs_preserve_values_across_presentation_changes() {
    for input in [
        "flow: ['true', 'hello',\n'no']\n",
        "%YAML 1.1\n---\nflow: ['yes',\n'hello']\n",
        "%YAML 1.1\n---\nflow: [yes,\n'hello']\n",
        "%YAML 1.2\n---\nflow: [true, 'true',\nyes]\n",
        "flow: [!!str 'true',\n!local 'hello']\n",
        "flow: [!!str true,\n!local hello]\n",
        "flow: [999999999999999999999999999999,\n'999999999999999999999999999999']\n",
    ] {
        let pass = named_pass("format/default");
        let output = (pass.format)(input);
        assert_ne!(output, input);
        check_pass(pass, input).unwrap();
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: crate::property::failure_persistence!("property_format_consistency"),
        ..ProptestConfig::default()
    })]

    #[test]
    fn random_format_config_agrees_with_lint_and_conflicts(
        document in arb_document_with_properties(),
        table in settings::arb_format_config(),
    ) {
        let agreeing = consistency::agreeing_lint(&table);
        let cfg = crate::common::format_config::load(&agreeing);
        let input = document.render();
        let (formatted, refusals) = ryl::fix::rewrite_str(
            &input, &cfg, synthetic_path(), synthetic_base_dir(),
            ryl::config::SourceKind::Yaml, ryl::fix::Rewrite::Format,
        );
        let output = formatted.unwrap_or(input.clone());
        let before = lint_str(&input, synthetic_path(), &cfg, synthetic_base_dir());
        let mut problems = lint_str(&output, synthetic_path(), &cfg, synthetic_base_dir());
        problems.retain(|problem| !consistency::content_whitespace(&output, problem.rule, problem.line, problem.column) && !consistency::closing_comma(&output, problem.rule, problem.line, problem.column) && !consistency::refused(&input, &output, problem, &refusals, &before));
        let conflicts = ryl::format::conflicts(&cfg);
        if !problems.is_empty() {
            prop_assert!(!conflicts.is_empty(), "missed conflict: {agreeing}\ninput {input:?}\noutput {output:?}\nproblems {problems:?}");
        }
        prop_assert!(problems.is_empty(), "{agreeing}\ninput {input:?}\noutput {output:?}\nproblems {problems:?}\nconflicts {conflicts:?}");
        prop_assert!(conflicts.is_empty(), "{agreeing}\nconflicts {conflicts:?}");
        let disagreeing = agreeing.replace(
            "[lint.rules.colons]\nmax-spaces-before = 0\nmax-spaces-after = 1",
            "[lint.rules.colons]\nmax-spaces-before = 0\nmax-spaces-after = 0",
        );
        let cfg = crate::common::format_config::load(&disagreeing);
        let mut problems = lint_str(&output, synthetic_path(), &cfg, synthetic_base_dir());
        let before = lint_str(&input, synthetic_path(), &cfg, synthetic_base_dir());
        problems.retain(|problem| !consistency::content_whitespace(&output, problem.rule, problem.line, problem.column) && !consistency::closing_comma(&output, problem.rule, problem.line, problem.column) && !consistency::refused(&input, &output, problem, &refusals, &before));
        if !problems.is_empty() {
            prop_assert!(!ryl::format::conflicts(&cfg).is_empty(), "{disagreeing}\noutput {output:?}\nproblems {problems:?}");
        }
    }

}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: crate::property::failure_persistence!("property_format"),
        ..ProptestConfig::default()
    })]

    #[test]
    fn encoded_previews_match_decoded_formatting(
        document in arb_document_with_properties(),
        width in prop::sample::select(vec![1usize, 2, 4]),
        little in any::<bool>(),
        bom in any::<bool>(),
    ) {
        let input = document.render();
        let bytes = encoding::encoded(&input, width, little, bom);
        let decoded = ryl::decoder::decode_bytes_lossless(&bytes).unwrap();
        let cfg = YamlLintConfig::from_toml_str("[format]").unwrap();
        let formatted = ryl::format::format_str(&input, &cfg, synthetic_path(), &[]);
        let outcome = ryl::fix::decoded_diff_outcome(
            &decoded, &cfg, synthetic_path(), synthetic_base_dir(),
            ryl::config::SourceKind::Yaml, ryl::fix::Rewrite::Format,
        );
        prop_assert_eq!(outcome.changed, input != formatted);
        prop_assert_eq!(decoded.encode(&formatted), encoding::encoded(&formatted, width, little, bom));
        if !decoded.is_plain_utf8() {
            prop_assert!(outcome.diff.is_none());
        }
    }

    #[test]
    fn zero_config_output_is_what_the_yamllint_default_preset_asks_for(
        document in arb_document_with_properties()
    ) {
        let output = (named_pass("format/default").format)(&document.render());
        for cfg in profile_anchor_configs() {
            let fixed = apply_safe_fixes(&output, cfg, synthetic_path(), synthetic_base_dir());
            prop_assert_eq!(&fixed, &output, "the preset's fixes still change the output");
        }
    }

    #[test]
    fn nested_sequence_tail_keeps_the_guarantee(input in properties::arb_nested_sequence_tail()) {
        for pass in format_passes() {
            check_pass(pass, &input).map_err(TestCaseError::fail)?;
        }
    }

    #[test]
    fn every_format_pass_keeps_the_guarantee(input in prop_oneof![
        3 => arb_document_with_properties().prop_map(|document| document.render()),
        1 => crate::property::suppression::arb_document().prop_map(|document| document.text),
        1 => properties::arb_quoted_document(),
        1 => properties::arb_whitespace_block_scalar(),
        1 => (1usize..=4, 1usize..=4).prop_map(|(colon, dash)| {
            format!("first: {{s: t}}\n? a\n:{}-{}{{k: x}}\n{}- two\n", " ".repeat(colon), " ".repeat(dash), " ".repeat(colon + 1))
        }),
        1 => prop_oneof![20 => 0usize..=512, 1 => 65_535usize..=65_537].prop_map(|lines| "\n".repeat(lines)),
    ]) {
        for pass in format_passes() {
            check_pass(pass, &input).map_err(TestCaseError::fail)?;
        }
    }

    #[test]
    fn explicit_keys_do_not_hide_inconsistent_indentation(
        width in 2usize..=8,
        compact in any::<bool>(),
        own_line in any::<bool>(),
        nested in any::<bool>(),
        indent_sequences in any::<bool>(),
        key in prop::sample::select(vec!["a", "[a, b]", "|\n  key"]),
    ) {
        let body = if compact {
            format!("? {key}\n: -  a: a\n     b: b\nb:\n{}- c\n", " ".repeat(width))
        } else {
            format!("? {key}\n: a\nb:\n{}- c\n", " ".repeat(width))
        };
        let input = if nested {
            format!("root:\n{}", body.lines().map(|line| format!("  {line}\n")).collect::<String>())
        } else {
            body
        };
        let cfg = YamlLintConfig::from_toml_str(&format!(
            "[format]\ndash-on-own-line = {own_line}\nindent-sequences = {indent_sequences}\n\
             [lint.rules.indentation]\nindent-sequences = {indent_sequences}\n"
        )).unwrap();
        let format = |text: &str| ryl::format::format_str(text, &cfg, synthetic_path(), &[]);
        check_invariants(&format, &input).map_err(TestCaseError::fail)?;
        prop_assert!(lint_str(&format(&input), synthetic_path(), &cfg, synthetic_base_dir()).is_empty());
    }

    #[test]
    fn converted_collections_keep_default_width_lint_clean(
        width in 3usize..=8,
        mapping in any::<bool>(),
        folded in any::<bool>(),
        word in prop::sample::select(vec!["x", "long word", "café"]),
    ) {
        let scalar = if folded { '>' } else { '|' };
        let (style, collection) = if mapping {
            ("mapping", "{d: e}")
        } else {
            ("sequence", "[d, e]")
        };
        let input = format!(
            "a:\n- v: {scalar}\n{}{word}\n  ? x\n  : y\nb:\n- c: {collection}\n",
            " ".repeat(width + 2)
        );
        let cfg = YamlLintConfig::from_toml_str(&format!(
            "[format]\n{style}-style = 'block'\nindent-sequences = false\n\
             [lint.rules.indentation]\nindent-sequences = false\n"
        )).unwrap();
        let output = ryl::format::format_str(&input, &cfg, synthetic_path(), &[]);
        check_values(&input, &output).map_err(TestCaseError::fail)?;
        prop_assert!(
            lint_str(&output, synthetic_path(), &cfg, synthetic_base_dir()).is_empty(),
            "width {width}, {style}, {scalar}: {output:?}"
        );
    }

    /// Narrow or delete this property once a preview style exists.
    #[test]
    fn preview_matches_stable_while_no_preview_style_exists(
        document in arb_document_with_properties()
    ) {
        let input = document.render();
        prop_assert_eq!(
            (named_pass("format/preview").format)(&input),
            (named_pass("format/default").format)(&input)
        );
    }

    #[test]
    fn reindent_places_each_line_or_leaves_its_document(
        input in prop_oneof![
            arb_document_with_properties().prop_map(|document| document.render()),
            properties::arb_whitespace_block_scalar(),
        ],
        width in 1usize..=4,
    ) {
        check_reindent(&input, width).map_err(TestCaseError::fail)?;
    }

    #[test]
    #[ignore = "requires RYL_REINDENT_ORACLE linked against the base library"]
    fn indentation_render_matches_base(
        document in arb_document_with_properties(),
        width in 1usize..=8,
        sequences in 0usize..4,
        dash in prop::option::of(any::<bool>()),
        multi_line in any::<bool>(),
        newline in prop::sample::select(vec!["\n", "\r\n", "\r"]),
        bom in any::<bool>(),
    ) {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let input = format!("{}{}", if bom { "\u{feff}" } else { "" },
            document.render().replace('\n', newline));
        let request = (input, width, sequences, dash, multi_line);
        let mut child = Command::new(std::env::var_os("RYL_REINDENT_ORACLE")
            .expect("set RYL_REINDENT_ORACLE to the base renderer oracle"))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(&serde_json::to_vec(&request).unwrap())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        prop_assert!(output.status.success());
        let expected: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        prop_assert_eq!(indentation_render::render(&request), expected);
    }

    #[test]
    fn every_format_pass_keeps_the_guarantee_on_foldable_documents(
        input in arb_fold_document()
    ) {
        for pass in format_passes() {
            check_pass(pass, &input).map_err(TestCaseError::fail)?;
        }
        for (width, indent) in FOLD_TARGETS {
            check_fold(&input, &fold_alone(&input, width, indent))
                .map_err(|violation| TestCaseError::fail(format!(
                    "fold at width {width}, indent {indent} on {input:?}: {violation}"
                )))?;
        }
    }
}

/// `line` past its indentation and the `-`, `?` and `:` indicators leading it, with the
/// indicators: what closing the gaps after them leaves alone.
fn past_indicators(line: &str) -> (String, &str) {
    let mut indicators = String::new();
    let mut rest = line.trim_start();
    while let Some(after) = rest
        .strip_prefix(['-', '?', ':'])
        .filter(|after| after.is_empty() || after.starts_with(' '))
    {
        indicators.push_str(&rest[..1]);
        rest = after.trim_start();
    }
    (indicators, rest)
}

fn lines(text: &str) -> Vec<&str> {
    text.split("\r\n")
        .flat_map(|part| part.split(['\r', '\n']))
        .collect()
}

/// Re-indent's own guarantee on top of the pipeline's: only leading spaces and the gaps
/// after indicators change, a refused document keeps its bytes, and every other line is
/// where `indentation` expects. An input the parser cannot parse is left to the
/// parse-preservation check.
fn has_block_scalar(input: &str) -> bool {
    ryl_yaml_parser::Parser::new_from_str(input).any(|event| {
        matches!(
            event,
            Ok((
                ryl_yaml_parser::Event::Scalar(
                    _,
                    ryl_yaml_parser::ScalarStyle::Literal
                        | ryl_yaml_parser::ScalarStyle::Folded,
                    ..
                ),
                _
            ))
        )
    })
}

/// Moving every line to the column `check` expects keeps a valid file valid.
fn check_expected_columns(input: &str, spaces: SpacesSetting) -> Result<(), String> {
    if check_strict(input).is_err() {
        return Ok(());
    }
    for sequences in [
        IndentSequencesSetting::True,
        IndentSequencesSetting::False,
        IndentSequencesSetting::Consistent,
    ] {
        // `check` names no single column here, only "at least" one.
        if (spaces, sequences)
            == (SpacesSetting::Consistent, IndentSequencesSetting::True)
        {
            continue;
        }
        let cfg = indentation::Config::new(spaces, sequences, false);
        check_strict(&indentation::reindent(input, &cfg).text).map_err(|error| {
            format!("{spaces:?}, {sequences:?}, {input:?}: {error}")
        })?;
    }
    Ok(())
}

#[test]
fn expected_columns_keep_a_flow_collection_inside_its_block() {
    for input in [
        "- k: [\n   a\n   ]\n",
        "- - {\n   a: b\n   }\n",
        "x:\n  - k: [\n     a\n     ]\n",
        "- - - [\n     a\n     ]\n",
        "a:\n  b: 1\nc:\n  - k: [\n     a\n     ]\n",
    ] {
        for spaces in (1..=4)
            .map(SpacesSetting::Fixed)
            .chain([SpacesSetting::Consistent])
        {
            check_expected_columns(input, spaces).unwrap();
        }
    }
}

fn check_reindent(input: &str, width: usize) -> Result<(), String> {
    if representation(input).is_none() {
        return Ok(());
    }
    check_expected_columns(input, SpacesSetting::Fixed(width))?;
    check_expected_columns(input, SpacesSetting::Consistent)?;
    let after_flush_value = format!("? a\n:\n- b\n---\n{input}");
    check_expected_columns(&after_flush_value, SpacesSetting::Consistent)?;
    let cfg = indentation::Config::new(
        SpacesSetting::Fixed(width),
        IndentSequencesSetting::True,
        false,
    );
    let out = indentation::reindent(input, &cfg);
    // Block scalar bodies carry their own re-indent refusals; structure alone must never
    // need the event check.
    let changed = out
        .refused
        .iter()
        .find(|doc| matches!(doc.cause, indentation::Cause::Changed(_)));
    if let Some(doc) = changed.filter(|_| !has_block_scalar(input)) {
        return Err(format!(
            "plan changed events: lines {:?}, width {width}, {input:?}",
            doc.lines
        ));
    }
    let (before, after) = (lines(input), lines(&out.text));
    check_values(input, &out.text)?;
    let refused = |line: usize| out.refused.iter().any(|doc| doc.lines.contains(&line));
    if before.len() != after.len() {
        return Err(format!(
            "surgical: width {width}, {input:?} -> {:?}",
            out.text
        ));
    }
    for (line, (old, new)) in (1..).zip(before.iter().zip(&after)) {
        if past_indicators(old) != past_indicators(new) || (refused(line) && old != new)
        {
            return Err(format!(
                "surgical: line {line}, width {width}, {input:?} -> {:?}",
                out.text
            ));
        }
    }
    match indentation::check(&out.text, &cfg)
        .into_iter()
        .find(|hit| !refused(hit.line))
    {
        Some(hit) => Err(format!(
            "completeness: {hit:?}, width {width}, {input:?} -> {:?}",
            out.text
        )),
        None => Ok(()),
    }
}

#[test]
fn mixed_width_flow_conversion_keeps_consistent_indent_lint_clean() {
    for width in 3..=8 {
        for (style, value) in [("mapping", "{d: e}"), ("sequence", "[d, e]")] {
            for scalar in ['>', '|'] {
                let input = format!(
                    "a:\n- v: {scalar}\n{}x\n  ? x\n  : y\nb:\n- c: {value}\n",
                    " ".repeat(width + 2)
                );
                let cfg = YamlLintConfig::from_toml_str(&format!(
                    "[format]\n{style}-style = 'block'\nindent-sequences = false\n\
                     [lint.rules.indentation]\nindent-sequences = false\n"
                ))
                .unwrap();
                assert!(ryl::format::refusals(&input, &cfg).is_empty(), "{input:?}");
                let output =
                    ryl::format::format_str(&input, &cfg, synthetic_path(), &[]);
                check_values(&input, &output).unwrap();
                assert!(
                    lint_str(&output, synthetic_path(), &cfg, synthetic_base_dir())
                        .is_empty(),
                    "width {width}, {style}, {scalar}: {output:?}"
                );
            }
        }
    }
}

#[test]
fn bare_dash_sequences_reindent_without_a_refusal() {
    let cfg = YamlLintConfig::from_toml_str("[format]\n").unwrap();
    for (input, expected) in [
        (
            "- name: t\n  loop:\n  -\n  - a\n  - b\n",
            "- name: t\n  loop:\n    -\n    - a\n    - b\n",
        ),
        ("k:\n-   # c\n- b\n", "k:\n  -  # c\n  - b\n"),
        (
            "a:\n- x\n-\nb:\n-\n---\nk: 1\n",
            "a:\n  - x\n  -\nb:\n  -\n---\nk: 1\n",
        ),
    ] {
        let (formatted, notices) = ryl::fix::rewrite_str(
            input,
            &cfg,
            synthetic_path(),
            synthetic_base_dir(),
            ryl::config::SourceKind::Yaml,
            ryl::fix::Rewrite::Format,
        );
        assert_eq!(formatted.as_deref(), Some(expected), "{input:?}");
        assert!(notices.is_empty(), "{input:?}: {notices:?}");
        check_values(input, expected).unwrap();
    }
}

#[test]
fn continuation_after_closed_dash_gap_stays_deeper_than_the_dash() {
    check_reindent("a:\n  -  a\n   a\n", 3).unwrap();
}

#[test]
fn terminal_block_scalar_spaces_move_with_the_body() {
    for input in [
        "a: |\n  a\n\n  ",
        "a: >+\n  a\n\n  ",
        "a: |+\n    a\n ",
        "? a\n:  - |1\n  \n     ",
        "a:\n  -  |1\n    a\n",
        "a:\n  -  |1\n     ",
        "a: |\n  a\n\n  \nb: x\n  ",
    ] {
        for pass in format_passes() {
            check_pass(pass, input).unwrap();
        }
        for width in 1..=4 {
            check_reindent(input, width).unwrap();
            let cfg = indentation::Config::new(
                SpacesSetting::Fixed(width),
                IndentSequencesSetting::True,
                false,
            );
            let output = indentation::reindent(input, &cfg);
            assert!(output.refused.is_empty(), "{input:?}: {output:?}");
            assert_eq!(
                indentation::reindent(&output.text, &cfg).text,
                output.text,
                "width {width}, {input:?}"
            );
        }
    }
}

#[test]
fn default_width_dash_split_keeps_consistent_indent() {
    let input =
        "a:\n   - !!map\n     ? a\n     : [b]\n   -  c: [d]\n      ? e\n      : [f]\n";
    let cfg = YamlLintConfig::from_toml_str(
        "[format]\nsequence-style = 'flow'\nmapping-style = 'flow'\n\
         indent-sequences = false\ndash-on-own-line = true\n\
         [lint.rules.indentation]\nindent-sequences = false\n\
         [lint.rules.hyphens]\nmax-spaces-after = 1\ndash-on-own-line = true\n",
    )
    .unwrap();
    let (formatted, notices) = ryl::fix::rewrite_str(
        input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        ryl::config::SourceKind::Yaml,
        ryl::fix::Rewrite::Format,
    );
    let output = formatted.as_deref().unwrap_or(input);
    check_values(input, output).unwrap();
    let before = lint_str(input, synthetic_path(), &cfg, synthetic_base_dir());
    let problems = lint_str(output, synthetic_path(), &cfg, synthetic_base_dir());
    assert!(problems.iter().all(|problem| {
        consistency::refused(input, output, problem, &notices, &before)
    }));
}

#[test]
fn default_width_formats_explicit_keys_and_scalar_bodies() {
    let mut input =
        "a:\n- !!map\n  ? a\n  : [b]\n- c: [d]\n  ? e\n  : [f]\n".to_string();
    for index in 1..=6 {
        input.push_str(&format!("x{index}: >\n        value\n"));
    }
    let cfg = YamlLintConfig::from_toml_str(
        "[format]\nindent-sequences = false\ndash-on-own-line = true\n\
         [lint.rules.indentation]\nindent-sequences = false\n",
    )
    .unwrap();
    assert!(lint_str(&input, synthetic_path(), &cfg, synthetic_base_dir()).is_empty());
    let (formatted, notices) = ryl::fix::rewrite_str(
        &input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        ryl::config::SourceKind::Yaml,
        ryl::fix::Rewrite::Format,
    );
    let mut expected =
        "a:\n- !!map\n  ? a\n  : [b]\n-\n  c: [d]\n  ? e\n  : [f]\n".to_string();
    for index in 1..=6 {
        expected.push_str(&format!("x{index}: >\n  value\n"));
    }
    assert_eq!(formatted.as_deref(), Some(expected.as_str()));
    assert!(notices.is_empty(), "{notices:?}");
    check_values(&input, &expected).unwrap();
}

#[test]
fn refused_dash_split_reports_nested_colon_gap() {
    let input = "!!str :\n  - a: b #a\n    ? a\n    :  -   b: {r_o: c}\n           ha_r: {d: e} # z\n";
    let cfg = YamlLintConfig::from_toml_str(
        "[format]\nindent-sequences = false\ndash-on-own-line = true\n\
         [lint.rules.indentation]\nindent-sequences = false\n\
         [lint.rules.colons]\nmax-spaces-after = 1\n",
    )
    .unwrap();
    let (formatted, notices) = ryl::fix::rewrite_str(
        input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        ryl::config::SourceKind::Yaml,
        ryl::fix::Rewrite::Format,
    );
    let output = formatted.as_deref().unwrap_or(input);
    check_values(input, output).unwrap();
    let before = lint_str(input, synthetic_path(), &cfg, synthetic_base_dir());
    let problems = lint_str(output, synthetic_path(), &cfg, synthetic_base_dir());
    assert!(problems.iter().all(|problem| {
        consistency::refused(input, output, problem, &notices, &before)
    }));
}

fn check_fold(input: &str, output: &str) -> Result<(), String> {
    let breaks = inserted_breaks(input, output)?;
    match under_indented_break(output, &breaks) {
        Some(at) => Err(format!(
            "continuation at byte {at} of {output:?} is too shallow"
        )),
        None => Ok(()),
    }
}

#[test]
fn fold_checks_pass_real_folds_and_fail_broken_ones() {
    for (input, folded) in [
        ("- key: aaa bbb ccc\n", "- key: aaa\n    bbb\n    ccc\n"),
        ("k:\n- aaa bbb\n", "k:\n- aaa\n  bbb\n"),
        ("aaa bbb\r\n", "aaa\r\n  bbb\r\n"),
    ] {
        assert_eq!(fold_alone(input, 6, 2), folded);
        check_fold(input, folded).unwrap_or_else(|violation| panic!("{violation}"));
        check_invariants(&|s: &str| fold_alone(s, 6, 2), input)
            .unwrap_or_else(|violation| panic!("{violation}"));
    }
    for (input, broken, what) in [
        (
            "k: aaa  bbb\n",
            "k: aaa \n  bbb\n",
            "breaks at a double space",
        ),
        ("k: aaa bbb\n", "k: aaa\n  bbbb\n", "changes a character"),
        (
            "k: aaa bbb\n",
            "k: aaa\n            bbb\n",
            "lengthens a line",
        ),
        (
            "- key: aaa bbb\n",
            "- key: aaa\n  bbb\n",
            "indents to the owner",
        ),
        (
            "aaa bbb\n",
            "aaa\nbbb\n",
            "indents a root scalar to column 0",
        ),
    ] {
        assert!(
            check_fold(input, broken).is_err(),
            "a fold that {what} must fail the fold checks"
        );
    }
    for (input, broken) in [
        ("k: aaa  bbb\n", "k: aaa\n  bbb\n"),
        ("- key: aaa bbb\n", "- key: aaa\n  bbb\n"),
    ] {
        assert!(check_invariants(&|_: &str| broken.to_string(), input).is_err());
    }
}

#[test]
fn quote_ladder_unquotes_only_when_the_plain_scalar_is_the_same_string() {
    let cases = [
        ("k: 'abc'\n", "\nk: abc\n"),
        ("k: \"abc\"\n", "\nk: abc\n"),
        ("k: '011'\n", "\nk: '011'\n"),
        ("k: 'true'\n", "\nk: 'true'\n"),
        ("k: \"a: b\"\n", "\nk: 'a: b'\n"),
        ("%YAML 1.1\n---\nk: 'no'\n", "\nk: 'no'\n"),
        ("%YAML 1.1\n---\nk: '0b101'\n", "\nk: '0b101'\n"),
    ];
    for pass_name in ["fix/best-practice", "format/default"] {
        let pass = named_pass(pass_name);
        for (input, expected) in cases {
            check_pass(pass, input).unwrap_or_else(|violation| panic!("{violation}"));
            let output = (pass.format)(input);
            assert!(
                format!("\n{output}").contains(expected),
                "pass '{pass_name}' on {input:?} must emit {expected:?}, got {output:?}"
            );
        }
    }
}

/// The formatter keeps quotes any YAML 1.1 reader needs, so its output means the same to
/// PyYAML and Docker Compose, until a `%YAML 1.2` directive declares those readers out.
#[test]
fn format_ladder_keeps_quotes_a_yaml_1_1_reader_needs_unless_declared_1_2() {
    let pass = named_pass("format/default");
    let kept = [
        "no",
        "Yes",
        "ON",
        "off",
        "0b101",
        "1_000",
        "1:20",
        "190:20:30.15",
        "2001-12-14",
        "<<",
        "=",
        "y",
        "N",
        "1e3",
        "-1E+3",
        "008",
        "+.5",
        "-.5",
    ];
    for value in ["no", "1_000", "2001-12-14", "y"] {
        let output = (pass.format)(&format!("%YAML 1.2\n---\nk: \"{value}\"\n"));
        assert!(
            format!("\n{output}").contains(&format!("\nk: {value}\n")),
            "{value:?} is a string to every YAML 1.2 reader, got {output:?}"
        );
    }
    for prelude in ["", "%YAML 1.1\n---\n"] {
        for value in kept {
            for (input, expected) in [
                (
                    format!("{prelude}k: \"{value}\"\n"),
                    format!("\nk: '{value}'\n"),
                ),
                (
                    format!("{prelude}\"{value}\": 1\n"),
                    format!("\n'{value}': 1\n"),
                ),
            ] {
                let output = (pass.format)(&input);
                assert!(
                    format!("\n{output}").contains(&expected),
                    "{input:?} must emit {expected:?}, got {output:?}"
                );
            }
        }
        for value in ["_", "._", "1.2.3"] {
            let output = (pass.format)(&format!("{prelude}k: '{value}'\n"));
            assert!(
                format!("\n{output}").contains(&format!("\nk: {value}\n")),
                "'{value}' is a string to every reader, got {output:?}"
            );
        }
    }
}

#[test]
fn zero_config_indentation_is_what_the_yamllint_default_preset_asks_for() {
    let input = "k:\n    - a\n    - b:\n         c: 1\nm:\n     n: 2\n";
    let output = (named_pass("format/default").format)(input);
    assert_ne!(output, input, "the input must need re-indenting");
    let problems = lint_str(
        &output,
        synthetic_path(),
        &profile_anchor_configs()[0],
        synthetic_base_dir(),
    );
    assert!(problems.is_empty(), "{output:?}: {problems:?}");
}

#[test]
fn quote_ladder_converts_physical_line_breaks_without_changing_folding() {
    let pass = named_pass("format/default");
    for (input, expected) in [
        ("a: \"#h0w\n\n    #t5988\"\n", "a: '#h0w\n\n    #t5988'\n"),
        ("a: \"#first\n    last\"\n", "a: '#first\n    last'\n"),
        (
            "a: \"#first\n\n\n    last\"\n",
            "a: '#first\n\n\n    last'\n",
        ),
        (
            "a: \"#say \\\"hi\\\"\n\n    it's\"\n",
            "a: '#say \"hi\"\n\n    it''s'\n",
        ),
        (
            "? \"#key\n\n    tail\"\n: value\n",
            "? '#key\n\n    tail'\n: value\n",
        ),
        (
            "a: \"#first\\n\n    last\"\n",
            "a: \"#first\\n\n    last\"\n",
        ),
        ("a: \"#first\\\n    last\"\n", "a: \"#first\\\n    last\"\n"),
    ] {
        for newline in ["\n", "\r\n", "\r"] {
            let input = input.replace('\n', newline);
            check_pass(pass, &input).unwrap_or_else(|violation| panic!("{violation}"));
            assert_eq!((pass.format)(&input), expected, "{input:?}");
        }
    }
}

#[test]
fn quote_ladder_escalates_to_double_only_for_escapes() {
    let pass = named_pass("format/default");
    for (input, expected) in [
        ("k: \"line\\n\"\n", "\nk: \"line\\n\"\n"),
        ("k: \"tab\\there\"\n", "\nk: \"tab\\there\"\n"),
        ("k: \"say \\\"hi\\\": x\"\n", "\nk: 'say \"hi\": x'\n"),
    ] {
        check_pass(pass, input).unwrap_or_else(|violation| panic!("{violation}"));
        let output = (pass.format)(input);
        assert!(
            format!("\n{output}").contains(expected),
            "{input:?} must emit {expected:?}, got {output:?}"
        );
    }
}

#[test]
fn quote_ladder_avoids_escapes() {
    for (input, single, double) in [
        ("k: \"it's: x\"\n", "k: \"it's: x\"\n", "k: \"it's: x\"\n"),
        ("k: 'it''s: x'\n", "k: \"it's: x\"\n", "k: \"it's: x\"\n"),
        (
            "k: 'say \"hi\": x'\n",
            "k: 'say \"hi\": x'\n",
            "k: 'say \"hi\": x'\n",
        ),
        (
            "k: \"say \\\"hi\\\": x\"\n",
            "k: 'say \"hi\": x'\n",
            "k: 'say \"hi\": x'\n",
        ),
        (
            "k: \"it's \\\"x\\\": y\"\n",
            "k: 'it''s \"x\": y'\n",
            "k: 'it''s \"x\": y'\n",
        ),
        (
            "k: \"back\\\\slash: x\"\n",
            "k: \"back\\\\slash: x\"\n",
            "k: \"back\\\\slash: x\"\n",
        ),
        (
            "k: 'back\\slash: x'\n",
            "k: 'back\\slash: x'\n",
            "k: \"back\\\\slash: x\"\n",
        ),
        (
            "k: 'it''s \\ x: y'\n",
            "k: 'it''s \\ x: y'\n",
            "k: \"it's \\\\ x: y\"\n",
        ),
        ("k: \"a: b\"\n", "k: 'a: b'\n", "k: \"a: b\"\n"),
        (
            "k: 'it''s\n\n  x'\n",
            "k: 'it''s\n\n  x'\n",
            "k: \"it's\\nx\"\n",
        ),
    ] {
        for (pass_name, expected) in
            [("format/default", single), ("format/quote-double", double)]
        {
            let pass = named_pass(pass_name);
            check_pass(pass, input).unwrap_or_else(|violation| panic!("{violation}"));
            let output = (pass.format)(input);
            assert!(
                output.ends_with(expected),
                "{pass_name}: {input:?} must emit {expected:?}, got {output:?}"
            );
        }
    }
}

#[test]
fn quote_ladder_applies_to_keys() {
    let pass = named_pass("format/default");
    for (input, expected) in [
        ("'k': 1\n", "\nk: 1\n"),
        ("\"k\": 1\n", "\nk: 1\n"),
        ("\"a: b\": 1\n", "\n'a: b': 1\n"),
        ("%YAML 1.1\n---\n'no': 1\n", "\n'no': 1\n"),
    ] {
        check_pass(pass, input).unwrap_or_else(|violation| panic!("{violation}"));
        let output = (pass.format)(input);
        assert!(
            format!("\n{output}").contains(expected),
            "{input:?} must emit {expected:?}, got {output:?}"
        );
    }
}

#[test]
fn the_suite_covers_exactly_the_formatter_rules() {
    assert_eq!(
        BTreeSet::from(FORMAT_OWNED_RULES),
        BTreeSet::from(ryl::format::FORMAT_RULE_IDS)
    );
}

#[test]
fn every_pass_rewrites_a_document_every_format_owned_rule_flags() {
    let input = "# lead\r\n  # misindented\nseq: [ &a0 'x' ,  *a0 ]  #note\n\
                 map: {  k: !!str 'v'  }\nq: 'yes'\n\n\n\nlast: \"plain\"   \nend :  bare\n\
                 list:\n-   item\n\
                 long: alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo \
                 lima mike november";
    assert!(representation(input).is_some(), "dirty input must parse");
    let cfg =
        YamlLintConfig::from_yaml_str(&yaml_rules_for("  quoted-strings: enable\n"))
            .expect("format-owned config parses");
    let flagged: BTreeSet<&str> =
        lint_str(input, synthetic_path(), &cfg, synthetic_base_dir())
            .iter()
            .filter_map(|problem| problem.rule)
            .collect();
    assert_eq!(
        flagged,
        BTreeSet::from(FORMAT_OWNED_RULES),
        "the dirty input must engage every format-owned rule"
    );
    for pass in format_passes() {
        assert_ne!(
            (pass.format)(input),
            input,
            "pass '{}' must have work to do",
            pass.name
        );
        check_pass(pass, input).unwrap_or_else(|violation| panic!("{violation}"));
    }
}

#[test]
fn every_pass_trims_collection_lines_after_block_scalars() {
    for input in [
        "a:\n  - |\n  # a \t\n",
        "a:\n  a: |\n  b: b \t\n",
        "- a: |\n    café \t\n  b: b \t\n",
        "a:\n  a: >\n    café \t\n  b: b \t\n",
        "a:\n  a: |2\n     \n  b: b \t\n",
        "a:\n  - |\n    café \t\n  - b \t\n",
    ] {
        for pass in format_passes() {
            check_pass(pass, input).unwrap();
            let output = (pass.format)(input);
            assert!(
                !output.lines().last().unwrap().ends_with([' ', '\t']),
                "{} left trailing whitespace: {output:?}",
                pass.name
            );
        }
    }
}

#[test]
fn every_pass_preserves_header_only_block_scalars() {
    for header in ["|", ">", "|-", ">-", "|+", ">+", "|2", ">2-", "|+2"] {
        for suffix in ["", " \t", "  # note \t"] {
            let input = format!("a: {header}{suffix}");
            for pass in format_passes() {
                check_pass(pass, &input).unwrap();
            }
        }
    }
}

#[test]
fn every_pass_preserves_unterminated_keep_scalar_break() {
    let input = "- |+\n   ";
    assert!(matches!(
        representation(input).as_deref(),
        Some([_, _, representation::Node::Scalar {
            value: representation::Value::Core(ryl::yaml_dom::ScalarOwned::String(value)),
            ..
        }, ..]) if value == "\n"
    ));
    for input in [input, "a: |+\r\n    ", "a: >+2\n  ", "a: |+\n  x\n  "] {
        check_pass(named_pass("format/default"), input).unwrap();
        for pass in format_passes() {
            check_pass(pass, input).unwrap();
        }
    }
    let cfg = YamlLintConfig::from_toml_str("indent-width = 2\n[format]\n").unwrap();
    let input = "a:\n   b: c\n---\nz: |+\n   ";
    let output = ryl::format::format_str(input, &cfg, synthetic_path(), &[]);
    assert_eq!(output, "a:\n  b: c\n---\nz: |+\n\n");
    check_values(input, &output).unwrap();
}

#[test]
fn keep_scalar_eof_rewrite_preserves_reference_values() {
    for (input, expected, reference, loader) in [
        ("a: |+\n   ", "a: |+\n\n", "\n", ""),
        ("a: >+\n   ", "a: >+\n\n", "\n\n", ""),
        ("a: |+2\n  ", "a: |+2\n\n", "\n", ""),
        ("a: >2+\n  ", "a: >2+\n\n", "\n\n", ""),
        ("a: |+\n  x\n  ", "a: |+\n  x\n\n", "x\n\n", "x\n"),
        ("a: >+\n  x\n  ", "a: >+\n  x\n\n", "x\n\n\n", "x\n"),
    ] {
        assert_ne!(reference, loader, "the parser groups diverge on {input:?}");
        assert_eq!(
            ryl::rules::trailing_spaces::fix(input).as_deref(),
            Some(expected)
        );
        assert_eq!(
            (named_pass("format/default").format)(input),
            expected,
            "reference parser value {reference:?} for {input:?}"
        );
        check_values(input, expected).unwrap();
    }
}

#[test]
fn clip_and_strip_scalar_eof_spaces_remain_fixable() {
    for header in ["|", ">", "|-", ">-", "|2", ">2-"] {
        let input = format!("a: {header}\n  ");
        assert_eq!(
            ryl::rules::trailing_spaces::fix(&input),
            Some(format!("a: {header}\n")),
            "{input:?}"
        );
    }
}

#[test]
fn an_empty_file_needs_no_keep_scalar_eof_rewrite() {
    let cfg = YamlLintConfig::from_toml_str("[format]\n").unwrap();
    assert_eq!(ryl::format::format_str("", &cfg, synthetic_path(), &[]), "");
}

#[test]
fn every_pass_keeps_a_trailing_comment_at_the_end_of_its_document() {
    for input in ["a: 1\n# tail\n", "a: 1\n\n# tail\n", "a: [1]\n# tail"] {
        for pass in format_passes() {
            check_pass(pass, input).unwrap_or_else(|violation| panic!("{violation}"));
        }
    }
}

#[test]
fn representation_tells_apart_what_value_preservation_forbids() {
    for (left, right) in [
        ("a: 1\n", "a: '1'\n"),
        ("a: 1\na: 2\n", "a: 1\n"),
        ("a: 1\nb: 2\n", "b: 2\na: 1\n"),
        ("a: &x 1\nb: *x\n", "a: &x 1\nb: 1\n"),
        ("a: !!str 1\n", "a: '1'\n"),
        ("a: !local x\n", "a: x\n"),
        ("%YAML 1.1\n---\na: 'no'\n", "%YAML 1.1\n---\na: no\n"),
        ("a: 1\n", "a: 1\n---\na: 1\n"),
        ("a: '9223372036854775808'\n", "a: 9223372036854775808\n"),
        (
            "%YAML 1.1\n---\na: !!int 011\n",
            "%YAML 1.1\n---\na: !!int 11\n",
        ),
        ("a: [1]\n", "a: {1: }\n"),
        ("a: |+\r\n    ", "a: |+\r\n"),
        ("a: |2+\n   ", "a: |2+\n"),
        ("- |+\n   ", "- |+\n"),
        ("a: |2+\n  |\n   ", "a: |2+\n  |\n"),
        ("a: |+\n  x\n  ", "a: |+\n  y\n"),
        ("a: >1\n\n\n# tail\n", "a: |1\n\n\n# tail\n"),
        (
            "outer:\n  a: |-1\n   x\n\n\n     ",
            "outer:\n  a: >-1\n   x\n\n\n     ",
        ),
    ] {
        assert_ne!(
            representation(left),
            representation(right),
            "{left:?} and {right:?} must differ"
        );
    }
}

#[test]
fn nested_explicit_indent_uses_document_depth_in_value_oracle() {
    let input = "a:\n  |2\n    x\n  ";
    let trimmed = "a:\n  |2\n    x\n";
    assert_eq!(representation(input), representation(trimmed));
    assert_ne!(representation("|2\n  x\n  "), representation("|2\n  x\n"));
}

#[test]
fn terminal_spaces_only_block_lines_follow_reference_values() {
    for (before, after, index, before_value, after_value) in [
        ("|\n  x\n  ", "|\n  x\n", 0, "x\n", "x\n"),
        (
            "- >\r\n    x\r\n    \r\n    ",
            "- >\r\n    x\r\n    \r\n",
            0,
            "x\n",
            "x\n",
        ),
        (
            "key: |-\n    x\n    \n    ",
            "key: |-\n    x\n    \n",
            1,
            "x",
            "x",
        ),
        (
            "key: >-\r\n    x\r\n    ",
            "key: >-\r\n    x\r\n",
            1,
            "x",
            "x",
        ),
        ("- |+\n    x\n    ", "- |+\n    x\n", 0, "x\n\n", "x\n"),
        (
            ">+\n  x\n  \n  ",
            ">+\n  x\n  \n",
            0,
            "x\n\n\n\n\n\n",
            "x\n\n\n",
        ),
        ("|2\n  x\n  ", "|2\n  x\n", 0, " x\n \n", " x\n"),
        (
            "- >-2\r\n    x\r\n    \r\n    ",
            "- >-2\r\n    x\r\n    \r\n",
            0,
            "  x\n  \n  ",
            "  x\n  ",
        ),
        (
            "key: |+2\n    x\n    ",
            "key: |+2\n    x\n",
            1,
            "  x\n  \n",
            "  x\n",
        ),
        ("- |+\n   ", "- |+\n", 0, "\n", ""),
    ] {
        if before_value == after_value {
            assert_eq!(
                consistency::scalar_value(before, index),
                Some(noyalib::Value::from(before_value)),
                "reference value before: {before:?}"
            );
            assert_eq!(
                consistency::scalar_value(after, index),
                Some(noyalib::Value::from(after_value)),
                "reference value after: {after:?}"
            );
        }
        assert_eq!(
            check_values(before, after).is_ok(),
            before_value == after_value,
            "oracle verdict: {before:?} -> {after:?}"
        );
    }
}

#[test]
fn keep_scalar_before_document_end_follows_reference_parser() {
    for newline in ["\n", "\r\n"] {
        let input = format!("'#hash': |+{newline}{newline}    ");
        let expected = "'#hash': |+\n\n\n...\n";
        let cfg =
            YamlLintConfig::from_toml_str("[format]\ndocument-end = 'add'\n").unwrap();
        assert_eq!(
            ryl::format::format_str(&input, &cfg, synthetic_path(), &[]),
            expected
        );
        check_values(&input, expected).unwrap();
        check_yaml_1_1_preserved(&input, expected).unwrap();
        assert!(check_values(&input, "'#hash': |+\n\n\n\n...\n").is_err());
    }
    assert!(check_values("a: |+\n  x\n    ", "a: |+\n  x\n\n").is_err());
}

#[derive(serde::Deserialize)]
struct ReferenceTerminalBlockPair {
    before: String,
    after: String,
    same: bool,
    before_value: String,
    after_value: String,
}

#[test]
fn reference_parser_terminal_block_eof_matrix() {
    // LF verdicts were checked with yaml-parser --events; CRLF and CR use equivalent breaks.
    fn block_value(nodes: &[representation::Node]) -> Option<&str> {
        nodes.iter().rev().find_map(|node| match node {
            representation::Node::Scalar {
                value: representation::Value::Core(ryl::yaml_dom::ScalarOwned::String(value)),
                ..
            } => Some(value.as_str()),
            _ => None,
        })
    }
    let mut checked = 0;
    for line in include_str!("fixtures/reference_terminal_block_eof.jsonl").lines() {
        let pair: ReferenceTerminalBlockPair = serde_json::from_str(line).unwrap();
        for ending in ["\n", "\r\n", "\r"] {
            let before = pair.before.replace('\n', ending);
            let after = pair.after.replace('\n', ending);
            let before_nodes = representation(&before).unwrap();
            let after_nodes = representation(&after).unwrap();
            assert_eq!(
                block_value(&before_nodes),
                Some(pair.before_value.as_str()),
                "{before:?}"
            );
            assert_eq!(
                block_value(&after_nodes),
                Some(pair.after_value.as_str()),
                "{after:?}"
            );
            assert_eq!(
                check_values(&before, &after).is_ok(),
                pair.same,
                "{before:?} -> {after:?}"
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 2_631);
}

#[test]
fn bare_cr_terminal_spaces_do_not_mask_a_real_value_change() {
    let same_value = "a: |\n  a\n";
    let changed_value = "a: |\n  b\n";

    for before in ["a: |\r  a\r  ", "a: |\r\n  a\r  ", "a: |\n  a\r  "] {
        check_values(before, same_value).unwrap();
        check_yaml_1_1_preserved(before, same_value).unwrap();
        assert!(check_values(before, changed_value).is_err());
        check_pass(named_pass("fix/yamllint-default"), before).unwrap();
    }
}

#[test]
fn cr_only_keep_scalar_eof_preserves_two_breaks() {
    let before = "a:\r  - |+\r\r      ";
    let after = "---\na:\n- |+\n\n\n";
    check_values(before, after).unwrap();
    check_yaml_1_1_preserved(before, after).unwrap();
}

#[test]
fn blank_only_clip_scalar_loses_a_reference_break_when_trimmed() {
    assert!(check_values("a: |\n\n\n", "a: |\n").is_err());
}

#[test]
fn tagged_sequence_scalar_uses_its_content_indent() {
    let before = "a:\n  -  !!str |1 \n   #m9he9o8   \n";
    let after = "a:\n  - !!str |1\n   #m9he9o8   \n...\n";
    for ending in ["\n", "\r\n", "\r"] {
        check_values(&before.replace('\n', ending), &after.replace('\n', ending))
            .unwrap();
    }
}

#[test]
fn folded_interior_blank_line_matches_one_literal_break() {
    let folded = "a: >\n  x\n\n  y\n";
    let changed = "a: |\n  x\n\n  y\n";
    let same = "a: |\n  x\n  y\n";
    for ending in ["\n", "\r\n", "\r"] {
        let folded = folded.replace('\n', ending);
        assert!(check_values(&folded, &changed.replace('\n', ending)).is_err());
        check_values(&folded, &same.replace('\n', ending)).unwrap();
    }
}

#[test]
fn folded_terminal_blank_run_matches_reference() {
    for chomp in ["-", "", "+"] {
        for blanks in 0..=3 {
            let suffix = format!("{}     ", "\n".repeat(blanks));
            let literal = format!("outer:\n  a: |{chomp}1\n   x\n{suffix}");
            let folded = format!("outer:\n  a: >{chomp}1\n   x\n{suffix}");
            for ending in ["\n", "\r\n", "\r"] {
                assert_eq!(
                    check_values(
                        &literal.replace('\n', ending),
                        &folded.replace('\n', ending)
                    )
                    .is_ok(),
                    blanks < 2,
                    "{literal:?} -> {folded:?} with {ending:?}"
                );
            }
        }
    }
    check_values(">\n  x\n\n\n\n  ", ">\n  x\n").unwrap();
    check_values("a: >\n  x\n   y\n\n\n   ", "a: |\n  x\n   y\n\n\n   ").unwrap();
    for pass in format_passes() {
        check_pass(pass, "a: >-\n  x\n\n\n  ").unwrap();
    }
    assert!(
        check_values(
            "outer:\n  a: |-1\n   x\n\n\n     \n",
            "outer:\n  a: >-1\n   x\n\n\n     \n",
        )
        .is_err()
    );
}

#[test]
fn folded_scalar_ignores_outdented_terminal_spaces() {
    let input = "outer:\n  a: >-1\n   x\n\n\n ";
    let cfg = YamlLintConfig::from_toml_str("[format]").unwrap();
    let formatted = ryl::format::format_str(input, &cfg, synthetic_path(), &[]);
    assert_eq!(formatted, "outer:\n  a: >-1\n   x\n");
    check_values(input, &formatted).unwrap();
}

#[test]
fn terminal_spaces_after_a_block_scalar_are_outside_the_correction() {
    let terminal_value = |source, loaded| {
        let (span, style) = representation::scalar_tokens(source).pop().unwrap();
        representation::reference_terminal_block_value(
            source, &span, style, loaded, false,
        )
    };
    for before in ["a: |\n  x\n#tail\n  ", "a: |\n  x\n...\n  "] {
        assert_eq!(
            terminal_value(before, ""),
            None,
            "a block scalar ending before EOF must not authorize correction: {before:?}"
        );
    }
    assert_eq!(terminal_value("|\n  x\n  ", "x\n"), Some("x\n".to_owned()));
    assert_eq!(terminal_value("- |+\n   ", ""), Some("\n".to_owned()));
    assert!(check_values("- |+\n   ", "- |+\n").is_err());
}

#[test]
fn a_pass_unquoting_a_yaml_1_1_boolean_fails_only_the_yaml_1_1_check() {
    let input = "k: 'no'\n";
    let unquote = |s: &str| s.replace("'no'", "no");
    check_invariants(&unquote, input).expect("`no` is the same string under YAML 1.2");
    let violation = check_yaml_1_1_values(&unquote, input)
        .expect_err("`no` is a boolean to a YAML 1.1 reader");
    assert!(
        violation.starts_with("yaml-1.1 value-preservation"),
        "{violation}"
    );
    check_yaml_1_1_values(&|s: &str| s.replace("'x'", "x"), "k: 'x'\n")
        .expect("`x` is a string to every reader");
}

#[test]
fn representation_ignores_layout() {
    for (left, right) in [
        ("a: 'x'\n", "a: x\n"),
        ("a: \"x\"\n", "a: 'x'\n"),
        ("a: 1\n", "---\na: 1\n...\n"),
        ("a: {b: 1}\n", "a:\n  b: 1\n"),
        ("a: True\n", "a: true\n"),
        ("%YAML 1.2\n---\na: 'no'\n", "%YAML 1.2\n---\na: no\n"),
        ("a: &x 1\nb: *x\n", "a: &y 1\nb: *y\n"),
        ("%YAML 1.1\n---\na: 1e3\n", "%YAML 1.1\n---\na: '1e3'\n"),
        ("a: |+\r\n    ", "a: |+\r\n\r\n"),
        ("a: |-\n  ", "a: |-\n"),
        ("a: >+\n\n  ", "a: >+\n\n\n"),
        ("a: |+\n  x\n  ", "a: |+\n  x\n\n"),
    ] {
        assert_eq!(
            representation(left),
            representation(right),
            "{left:?} and {right:?} must be equal"
        );
    }
}

#[test]
fn a_trailing_comment_keeps_its_node_on_the_key_line() {
    assert_eq!(
        annotations("k0: aaa aaa #\n"),
        annotations("k0: aaa\n  aaa  #\n")
    );
    assert_eq!(
        annotations("k: [a, b]  # c\nj: 1\n"),
        annotations("k:  # c\n  - a\n  - b\nj: 1\n")
    );
    assert_ne!(
        annotations("k: [a, b]  # c\nj: 1\n"),
        annotations("k:\n  - a\n  - b  # c\nj: 1\n")
    );
}

#[test]
fn a_dash_line_comment_survives_sequence_and_mapping_layout_changes() {
    for (toml, input, expected) in [
        (
            "[format]\nindent-sequences = false\n",
            "k:\n  - # c\n    a: b\n",
            "k:\n-  # c\n  a: b\n",
        ),
        (
            "[format]\nmapping-style = 'flow'\n",
            "- a:\n    b: c\n- # c\n",
            "- a: {b: c}\n-  # c\n",
        ),
    ] {
        let cfg = YamlLintConfig::from_toml_str(toml).expect("format config loads");
        let output = ryl::format::format_str(input, &cfg, synthetic_path(), &[]);
        assert_eq!(output, expected);
        check_preserved(input, &output).expect("comment stays on its sequence item");
    }
}

#[test]
fn a_dash_line_comment_moved_to_another_item_is_detected() {
    let input = "- # c\n  a: b\n- d: e\n";
    let moved = "- a: b\n-  # c\n  d: e\n";
    assert_ne!(annotations(input), annotations(moved));
    assert!(check_annotations(input, moved).is_err());
}

#[test]
fn an_empty_block_scalar_leaves_the_next_line_s_comment_to_its_node() {
    for (spread, joined) in [
        ("a: |  # note", "a: |  # note\n...\n"),
        ("|  # note", "|  # note\n...\n"),
        (
            "k:\n- |\n-\n  a: {x: 1}  #c\n",
            "k:\n  - |\n  - a: {x: 1}  # c\n",
        ),
        ("- >-\n-\n  a  # c\n", "- >-\n- a  # c\n"),
    ] {
        assert_eq!(annotations(spread), annotations(joined), "{joined:?}");
    }
    assert_ne!(
        annotations("- |  # c\n- a\n"),
        annotations("- |\n- a  # c\n")
    );
}

#[test]
fn a_deliberately_broken_pass_fails_the_suite() {
    let input = "%YAML 1.1\n---\n# lead\na: &x 'no'  # note\nb: *x\nc: 1\n";
    type Broken = fn(&str) -> String;
    let broken: [(&str, Broken, &str); 8] = [
        (
            "idempotence",
            |s| format!("{s}\n"),
            "appends a blank line each run",
        ),
        (
            "parse-preservation",
            |s| format!("{s}d: [\n"),
            "breaks the parse",
        ),
        (
            "value-preservation",
            |s| s.replace("'no'", "no"),
            "unquotes under 1.1",
        ),
        (
            "value-preservation",
            |s| s.replace("c: 1\n", ""),
            "drops an entry",
        ),
        (
            "comment/anchor fidelity",
            |s| s.replace("  # note", ""),
            "drops a comment",
        ),
        (
            "comment/anchor fidelity",
            |s| {
                s.replace(
                    "# lead\na: &x 'no'  # note\n",
                    "a: &x 'no'  # note\n# lead\n",
                )
            },
            "moves a comment to another node",
        ),
        (
            "comment/anchor fidelity",
            |s| s.replace("  # note\nb: *x", "\nb: *x  # note"),
            "moves an inline comment to the next line",
        ),
        (
            "comment/anchor fidelity",
            |s| s.replace("&x", "&y").replace("*x", "*y"),
            "renames an anchor",
        ),
    ];
    let broken_spacing: [(&str, (&str, Broken, &str)); 4] = [
        (
            "k: [a] #@ y\n",
            (
                "comment/anchor fidelity",
                |s| s.replace("k: [a] #@ y", "k:  #@ y\n  - a"),
                "moves a ytt directive off the flow collection it trails",
            ),
        ),
        (
            "#@ x\nk: v  #@ y\n",
            (
                "comment/anchor fidelity",
                |s| s.replace("#@", "# @"),
                "turns a ytt directive into a plain comment",
            ),
        ),
        (
            "k:\n    s: |2\n          lead\n        x\n",
            (
                "value-preservation",
                |s| s.replace("    s: |2", "  s: |2"),
                "re-indents a key but not its block scalar's body",
            ),
        ),
        (
            "-   a:\n    b: 1\n",
            (
                "value-preservation",
                |s| s.replace("-   ", "- "),
                "collapses a dash's spaces",
            ),
        ),
    ];
    let cases = broken
        .into_iter()
        .map(|case| (input, case))
        .chain(broken_spacing);
    for (input, (invariant, pass, what)) in cases {
        check_invariants(&|s: &str| s.to_string(), input)
            .expect("identity pass keeps the guarantee");
        let violation = check_invariants(&pass, input)
            .expect_err(&format!("a pass that {what} must fail the suite"));
        assert!(
            violation.starts_with(invariant),
            "a pass that {what} must break {invariant}, got {violation}"
        );
    }
}

/// The corpus gate's verdict on one real-world file before and after `ryl format`:
/// `ok`, the violated invariant, `unparsed` when the original does not parse (the script
/// then requires identical bytes), or `unreadable` when either side is not UTF-8. A value
/// change that also breaks comments or anchors reports the latter, since the script may
/// waive a reviewed value change.
fn corpus_verdict(before: &[u8], after: &[u8]) -> String {
    let (Ok(before), Ok(after)) = (str::from_utf8(before), str::from_utf8(after))
    else {
        return "unreadable".to_string();
    };
    if representation(before).is_none() {
        return "unparsed".to_string();
    }
    let Err(violation) = check_preserved(before, after) else {
        return "ok".to_string();
    };
    let invariant = violation.split(':').next().unwrap_or_default();
    if invariant == "value-preservation" && annotations(before) != annotations(after) {
        return "comment/anchor fidelity".to_string();
    }
    invariant.to_string()
}

#[test]
#[ignore = "driven by scripts/formatter_corpus_check.py over cloned real-world repos"]
fn corpus_pairs_keep_the_guarantee() {
    let pairs = std::env::var("RYL_CORPUS_PAIRS").expect("RYL_CORPUS_PAIRS is set");
    let verdicts =
        std::env::var("RYL_CORPUS_VERDICTS").expect("RYL_CORPUS_VERDICTS is set");
    let pairs = std::fs::read_to_string(pairs).expect("read the pairs file");
    let lines: String = pairs
        .lines()
        .map(|pair| {
            let (before, after) = pair.split_once('\t').expect("a tab-separated pair");
            let read = |path| std::fs::read(path).expect("read a corpus file");
            format!("{}\n", corpus_verdict(&read(before), &read(after)))
        })
        .collect();
    std::fs::write(verdicts, lines).expect("write the verdicts file");
}

#[test]
fn corpus_verdict_names_the_broken_invariant() {
    for (before, after, verdict) in [
        ("a: 'x'  #c\n", "---\na: x  # c\n", "ok"),
        ("###c\na: 1\n", "### c\na: 1\n", "ok"),
        ("## c\na: 1\n", "# c\na: 1\n", "comment/anchor fidelity"),
        ("a: 1\n", "a: '1'\n", "value-preservation"),
        ("a: 1  # c\n", "a: '1'\n", "comment/anchor fidelity"),
        ("a: 1\n", "a: [\n", "parse-preservation"),
        ("a: 1  # c\n", "a: 1\n", "comment/anchor fidelity"),
        ("a: [\n", "a: [\n", "unparsed"),
    ] {
        assert_eq!(
            corpus_verdict(before.as_bytes(), after.as_bytes()),
            verdict,
            "{before:?} -> {after:?}"
        );
    }
    assert_eq!(corpus_verdict(b"a: \xff\n", b"a: 1\n"), "unreadable");
}

#[test]
fn bom_document_marker_keeps_g11_indentation_consistent() {
    let input = "a: a\n...\n\u{feff}\na: 1";
    let cfg = YamlLintConfig::from_toml_str(
        "line-length = 1\n[format]\nquote-style = 'single'\nline-ending = 'lf'\n\
         document-start = 'add'\ndocument-end = 'preserve'\nfold-long-lines = false\n\
         brace-spacing = false\npreview = false\ncomment-spacing = 1\n\
         comment-starting-space = 'preserve'\nmax-blank-lines = 0\n\
         sequence-style = 'preserve'\nmapping-style = 'preserve'\n\
         indent-sequences = false\ndash-on-own-line = false\n\
         [lint.rules.indentation]\nspaces = 'consistent'\n",
    )
    .unwrap();
    let formatted = ryl::format::format_str(input, &cfg, synthetic_path(), &[]);
    assert_eq!(
        indentation::check(&formatted, &indentation::Config::resolve(&cfg)),
        []
    );
    check_invariants(
        &|input| ryl::format::format_str(input, &cfg, synthetic_path(), &[]),
        input,
    )
    .unwrap();
    for pass in format_passes() {
        check_pass(pass, input).unwrap();
    }
}

#[test]
fn g11_content_whitespace_exempts_only_whitespace_repairs_inside_content() {
    use consistency::content_whitespace;
    for (input, rule, line, column) in [
        ("a: >\n  a \n", "trailing-spaces", 2, 4),
        ("a: | # header\n  a \nb: b\n", "trailing-spaces", 2, 4),
        ("a: |+\n  a\n\n", "empty-lines", 3, 1),
        ("a: |\n  café \n", "trailing-spaces", 2, 7),
        ("a: |2\r\n    \r\n\r\n # after\r\n", "trailing-spaces", 2, 1),
        ("a: |2\r\n    \r\n # after\r\n", "trailing-spaces", 2, 1),
        ("- >3\n\n     \n   xy\n", "trailing-spaces", 3, 1),
        (
            "---\na: |\n  a \n...\n\u{feff}---\n\na: 1\n...\n",
            "trailing-spaces",
            3,
            4,
        ),
    ] {
        assert!(
            content_whitespace(input, Some(rule), line, column),
            "{input:?}"
        );
    }
    for (input, rule, line, column) in [
        ("a: |\r\n \r\nFALSE: a\r\n", "trailing-spaces", 2, 1),
        ("a: |\n\n", "empty-lines", 2, 1),
        ("a: |3\n   \n   a\n", "trailing-spaces", 2, 1),
        ("a: |2\n  \n", "trailing-spaces", 2, 1),
        ("a: |-\n  a", "new-line-at-end-of-file", 2, 4),
        ("a: |\n  a", "new-line-at-end-of-file", 2, 4),
        ("a: |+\n  a", "new-line-at-end-of-file", 2, 4),
        ("a: >2\n  a", "new-line-at-end-of-file", 2, 4),
        ("a: >-2\n  a", "new-line-at-end-of-file", 2, 4),
        ("a: |\n  a\n", "new-line-at-end-of-file", 2, 4),
        ("a: |\n  a", "new-line-at-end-of-file", 2, 1),
        ("a: |\n  a\n\n", "empty-lines", 3, 1),
        ("a: |-\r\n  a\r\n\r\n", "empty-lines", 3, 1),
        ("a: |\n  a\n\n...\n", "empty-lines", 3, 1),
    ] {
        assert!(
            !content_whitespace(input, Some(rule), line, column),
            "{input:?}"
        );
    }
    for (input, rule, line, column) in [
        ("a: plain ", "trailing-spaces", 1, 9),
        ("true ", "trailing-spaces", 1, 6),
        ("null ", "trailing-spaces", 1, 6),
        ("011 ", "trailing-spaces", 1, 5),
        ("a: | \n  a\n", "trailing-spaces", 1, 5),
        ("a: |\n  a\nb: b \n", "trailing-spaces", 3, 5),
        ("a: |\n  a\n# after\n\n", "empty-lines", 4, 1),
        ("a: |\n  a\n...\n\n", "empty-lines", 4, 1),
        ("a: |\n  a \n", "indentation", 2, 4),
        ("a: |\n  a \n", "trailing-spaces", 2, 3),
    ] {
        assert!(
            !content_whitespace(input, Some(rule), line, column),
            "{input:?}"
        );
    }
}

#[test]
fn g11_does_not_report_value_bearing_spaces_after_formatting_header_and_comment() {
    let input = "a: |2  \r\n    \r\n # after \t";
    let cfg = YamlLintConfig::from_toml_str(&consistency::agreeing_lint(
        "[format]\nline-ending = 'cr-lf'\n",
    ))
    .unwrap();
    let (formatted, _) = ryl::fix::rewrite_str(
        input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        ryl::config::SourceKind::Yaml,
        ryl::fix::Rewrite::Format,
    );
    let output = formatted.unwrap_or_else(|| input.to_owned());
    assert_eq!(output, "a: |2\r\n    \r\n # after\r\n");
    let problems = lint_str(&output, synthetic_path(), &cfg, synthetic_base_dir());
    assert!(!problems.iter().any(|problem| {
        problem.rule == Some("trailing-spaces") && problem.line == 2
    }));
}

#[test]
fn bare_cr_refusal_mapping_survives_an_independent_line_removal() {
    let input = "a:  !!str |3+  \r   s3t1   \r\r #a\r# x466h6b\rwhuj60:\r  -   a  : [{ é :  [ \"é\tvalue\" ,y ] }  , [ False  , { é :  [ \"é\tvalue\" ,y ] }  , \"0o+7\"  , { é :  [ \"é\tvalue\" ,y ] } ]  , \"&\\\"!🦀'@\u{a0} \",]\t\t#  @overlay/match missing_ok=True\r      # ascii é🦀 tail\r      b :  [ { é :  [ \"é\tvalue\" ,y ] },'🦀\u{a0}',{ é :  [ \"é\tvalue\" ,y ] }, ]\t\t#  g2 qres\r  -  \"#a32\r\r       #zd\r       jxgta5\"\r  -   {\"a\": 1:30,  \"#\\\"#b\u{feff}\\\\—\": { é :  [ \"é\tvalue\" ,y ] },  '?\u{a0}é:': \"tRUE\",  e'v8jer: { é :  [ \"é\tvalue\" ,y ] }}\rcollection_0:  !!str |3+  \r   s3t1   \rcollection_1:  !!str |3+  \r   s3t1   \rcollection_2:  !!str |3+  \r   s3t1   \rcollection_3:  !!str |3+  \r   s3t1   ";
    let table = "line-length = 7\n[format]\nquote-style = 'double'\nkeep-quotes = true\nline-ending = 'native'\ndocument-start = 'preserve'\ndocument-end = 'preserve'\nprose-wrap = 'always'\nbrace-spacing = false\npreview = true\ncomment-spacing = 222\ncomment-starting-space = 'preserve'\nmax-blank-lines = 39\nsequence-style = 'flow'\nmapping-style = 'preserve'\nindent-sequences = true\ndash-on-own-line = true\nsequence-expand = 'auto'\nmapping-expand = 'never'\nproperty-order = 'preserve'\n\n";
    let cfg =
        YamlLintConfig::from_toml_str(&consistency::agreeing_lint(table)).unwrap();
    assert!(ryl::format::conflicts(&cfg).is_empty());
    let (formatted, notices) = ryl::fix::rewrite_str(
        input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        ryl::config::SourceKind::Yaml,
        ryl::fix::Rewrite::Format,
    );
    assert!(formatted.is_none());
    let output = input.replacen("#zd\r       jxgta5", "#zd jxgta5", 1);
    assert_ne!(output, input);
    check_values(input, &output).unwrap();
    let before = lint_str(input, synthetic_path(), &cfg, synthetic_base_dir());
    let problems: Vec<_> =
        lint_str(&output, synthetic_path(), &cfg, synthetic_base_dir())
            .into_iter()
            .filter(|problem| {
                !consistency::content_whitespace(
                    &output,
                    problem.rule,
                    problem.line,
                    problem.column,
                ) && !consistency::closing_comma(
                    &output,
                    problem.rule,
                    problem.line,
                    problem.column,
                )
            })
            .collect();
    assert!(!problems.is_empty());
    assert!(
        problems.iter().all(|problem| consistency::refused(
            input, &output, problem, &notices, &before
        )),
        "{problems:?}: {notices:?}"
    );
    let mut changed = problems[0].clone();
    changed.column += 1;
    assert!(!consistency::refused(
        input, &output, &changed, &notices, &before
    ));
    changed = problems[0].clone();
    changed.message.push_str(" changed");
    assert!(!consistency::refused(
        input, &output, &changed, &notices, &before
    ));
    assert!(!consistency::refused(
        input,
        &output,
        &problems[0],
        &[],
        &before
    ));
    let wrong_ending = if ryl::rules::new_lines::platform_newline() == "\n" {
        "\r\n"
    } else {
        "\n"
    };
    let changed_output = output.replacen('\r', wrong_ending, 1);
    let changed_problem = lint_str(
        &changed_output,
        synthetic_path(),
        &cfg,
        synthetic_base_dir(),
    )
    .into_iter()
    .find(|problem| problem.rule == Some("new-lines") && problem.line == 1)
    .unwrap();
    assert!(!consistency::refused(
        input,
        &changed_output,
        &changed_problem,
        &notices,
        &before
    ));
}

#[test]
fn unchanged_colon_refusals_survive_multiline_scalar_reflow() {
    let input = "%YAML 1.2\r---\r  #  yamllint disable-line rule:line-length\rokqz51  :   hg\r    t4ger\r    q9l\r  \rx_m7i2c: { \"{!世}>]{\" : {'b'  :  'it''s \\ x: y',x__  :  { é :  [ \"é\tvalue\" ,y ] },tail \t  :  'it''s \\ x: y',tail \t  :  { é :  [ \"é\tvalue\" ,y ] }}  , c2_u : 'it''s \\ x: y', } \t \t #  lwtlp5 🦀   \r   #fi\r0o1000000000000000000000: >+ \r \r  hy\r  #ag\r  bzj   \r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r # after \t\r  #  yamllint disable-line rule:line-length\rcollection_0  :   hg\r    t4ger\r    q9l\r  #  yamllint disable-line rule:line-length\rcollection_1  :   hg\r    t4ger\r    q9l\r---\r  #  yamllint disable-line rule:line-length\rokqz51  :   hg\r    t4ger\r    q9l\r  \rx_m7i2c: { \"{!世}>]{\" : {'b'  :  'it''s \\ x: y',x__  :  { é :  [ \"é\tvalue\" ,y ] },tail \t  :  'it''s \\ x: y',tail \t  :  { é :  [ \"é\tvalue\" ,y ] }}  , c2_u : 'it''s \\ x: y', } \t \t #  lwtlp5 🦀   \r   #fi\r0o1000000000000000000000: >+ \r \r  hy\r  #ag\r  bzj   \r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r\r # after \t\r  #  yamllint disable-line rule:line-length\rcollection_0  :   hg\r    t4ger\r    q9l\r  #  yamllint disable-line rule:line-length\rcollection_1  :   hg\r    t4ger\r    q9l\r...\r\r\r\r";
    let table = "indent-width = 189\nline-length = 52567\n[format]\nquote-style = 'preserve'\nkeep-quotes = false\nline-ending = 'auto'\ndocument-start = 'add'\ndocument-end = 'preserve'\nprose-wrap = 'never'\nbrace-spacing = true\npreview = true\ncomment-spacing = 143\ncomment-starting-space = 'add'\nmax-blank-lines = 133\nsequence-style = 'preserve'\nmapping-style = 'preserve'\nindent-sequences = false\ndash-on-own-line = true\nsequence-expand = 'auto'\nmapping-expand = 'auto'\nproperty-order = 'anchor-first'\n\n";
    let cfg =
        YamlLintConfig::from_toml_str(&consistency::agreeing_lint(table)).unwrap();
    let (formatted, notices) = ryl::fix::rewrite_str(
        input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        ryl::config::SourceKind::Yaml,
        ryl::fix::Rewrite::Format,
    );
    assert!(formatted.is_none());
    let output = input.replace("hg\r    t4ger\r    q9l", "hg t4ger q9l");
    assert_ne!(input, output);
    check_values(input, &output).unwrap();
    let before = lint_str(input, synthetic_path(), &cfg, synthetic_base_dir());
    let problems = lint_str(&output, synthetic_path(), &cfg, synthetic_base_dir());
    assert!(!problems.is_empty());
    assert!(
        problems.iter().all(|problem| consistency::refused(
            input, &output, problem, &notices, &before
        )),
        "{problems:?}: {notices:?}"
    );
}

#[test]
fn unchanged_quote_type_refusals_survive_prose_reflow() {
    let input = "a: '#kv\n   #q10d47'\n# ascii é🦀 tail\n0o1000000000000000000000: |3+  \n   \n   s7\n   #u94 \n   obtmfs   \n\ncollection_0: '#kv\n   #q10d47'\n&a0 : '#kv\n   #q10d47'\n*a0 : '#kv\n   #q10d47'\ncollection_3: '#kv\n   #q10d47'\n";
    let cfg = YamlLintConfig::from_toml_str(&consistency::agreeing_lint("indent-width = 102\nline-length = 42\n[format]\nquote-style = 'double'\nkeep-quotes = true\nline-ending = 'lf'\ndocument-start = 'preserve'\ndocument-end = 'preserve'\nprose-wrap = 'never'\nbrace-spacing = false\npreview = true\ncomment-spacing = 228\ncomment-starting-space = 'add'\nmax-blank-lines = 221\nsequence-style = 'flow'\nmapping-style = 'flow'\nindent-sequences = false\ndash-on-own-line = false\nsequence-expand = 'preserve'\nmapping-expand = 'auto'\nproperty-order = 'anchor-first'\n\n")).unwrap();
    let (formatted, notices) = ryl::fix::rewrite_str(
        input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        ryl::config::SourceKind::Yaml,
        ryl::fix::Rewrite::Format,
    );
    assert!(formatted.is_none());
    let output = input.replace("#kv\n   #q10d47", "#kv #q10d47");
    assert_ne!(input, output);
    check_values(input, &output).unwrap();
    let before = lint_str(input, synthetic_path(), &cfg, synthetic_base_dir());
    let problems = lint_str(&output, synthetic_path(), &cfg, synthetic_base_dir());
    assert!(
        problems
            .iter()
            .any(|problem| problem.rule == Some("quoted-strings"))
    );
    assert!(
        problems
            .iter()
            .all(|problem| consistency::content_whitespace(
                &output,
                problem.rule,
                problem.line,
                problem.column
            ) || consistency::refused(
                input, &output, problem, &notices, &before
            )),
        "{problems:?}: {notices:?}"
    );
}

#[test]
fn g11_refusal_exempts_only_the_reported_line_and_concern() {
    let table = "[format]\ndash-on-own-line = true\ndocument-start = 'add'\n";
    let cfg =
        YamlLintConfig::from_toml_str(&consistency::agreeing_lint(table)).unwrap();
    let input = "a:\n  - a: a #a\n";
    let (formatted, refusals) = ryl::fix::rewrite_str(
        input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        ryl::config::SourceKind::Yaml,
        ryl::fix::Rewrite::Format,
    );
    let output = formatted.unwrap_or_else(|| input.to_owned());
    let problems = lint_str(&output, synthetic_path(), &cfg, synthetic_base_dir());
    assert!(!problems.is_empty());
    assert!(
        problems.iter().all(|problem| consistency::refused(
            input,
            &output,
            problem,
            &refusals,
            &lint_str(input, synthetic_path(), &cfg, synthetic_base_dir())
        )),
        "{problems:?}: {refusals:?}"
    );
    let mut other = problems[0].clone();
    other.line += 1;
    assert!(!consistency::refused(
        input,
        &output,
        &other,
        &refusals,
        &[]
    ));
    other.line = problems[0].line;
    other.rule = Some("colons");
    assert!(!consistency::refused(
        input,
        &output,
        &other,
        &refusals,
        &[]
    ));
    assert!(!consistency::refused(
        input,
        &output,
        &problems[0],
        &[],
        &[]
    ));
}

#[test]
fn g11_document_refusal_exempts_an_unchanged_indentation_violation() {
    let table = "indent-width = 155\n[format]\n[lint.rules.indentation]\n";
    let cfg = YamlLintConfig::from_toml_str(table).unwrap();
    let input = "a:\n  - ? a\n    :  - |1\n       #";
    let (formatted, refusals) = ryl::fix::rewrite_str(
        input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        ryl::config::SourceKind::Yaml,
        ryl::fix::Rewrite::Format,
    );
    let output = formatted.unwrap_or_else(|| input.to_owned());
    let before = lint_str(input, synthetic_path(), &cfg, synthetic_base_dir());
    let after = lint_str(&output, synthetic_path(), &cfg, synthetic_base_dir());
    let problem = after
        .iter()
        .find(|problem| problem.rule == Some("indentation") && problem.line == 2)
        .unwrap();
    assert!(before.iter().any(|old| old == problem));
    assert!(consistency::refused(
        input, &output, problem, &refusals, &before
    ));
}

#[test]
fn g11_document_refusal_does_not_exempt_a_new_violation() {
    let cfg = YamlLintConfig::from_toml_str(
        "[format]\nsequence-style = 'block'\nindent-sequences = false\n\
         [lint.rules.indentation]\nindent-sequences = false\n",
    )
    .unwrap();
    let input = "a: [a]\nb: >\n   x\n  #\n";
    let output = "a:\n  - a\nb: >\n   x\n  #\n";
    let before = lint_str(input, synthetic_path(), &cfg, synthetic_base_dir());
    let after = lint_str(output, synthetic_path(), &cfg, synthetic_base_dir());
    let problem = after
        .iter()
        .find(|problem| problem.rule == Some("indentation") && problem.line == 2)
        .unwrap();
    let mut refusal = problem.clone();
    refusal.line = 1;
    refusal.column = 1;
    refusal.message = "cannot re-indent this document safely".to_owned();
    assert!(
        !before
            .iter()
            .any(|old| old.rule == problem.rule && old.message == problem.message)
    );
    assert!(!consistency::refused(
        input,
        output,
        problem,
        &[refusal],
        &before
    ));
}

#[test]
fn g11_document_refusal_does_not_exempt_a_new_duplicate_line_violation() {
    let cfg = YamlLintConfig::from_toml_str(
        "[format]\nsequence-style = 'block'\nindent-sequences = false\n\
         [lint.rules.indentation]\nindent-sequences = false\n",
    )
    .unwrap();
    let input = "a: [a]\nb:\n  - a\nc: >\n   x\n  #\n";
    let output = "a:\n  - a\nb:\n  - a\nc: >\n   x\n  #\n";
    let before = lint_str(input, synthetic_path(), &cfg, synthetic_base_dir());
    let after = lint_str(output, synthetic_path(), &cfg, synthetic_base_dir());
    let new_problem = after
        .iter()
        .find(|problem| problem.rule == Some("indentation") && problem.line == 2)
        .unwrap();
    assert!(before.iter().any(|problem| {
        problem.rule == new_problem.rule
            && problem.message == new_problem.message
            && problem.column == new_problem.column
            && problem.line == 3
    }));
    let refusals = vec![ryl::lint::LintProblem {
        line: 1,
        column: 1,
        level: ryl::lint::Severity::Error,
        message: "cannot re-indent this document safely".to_owned(),
        rule: Some("indentation"),
        hidden_unsafe_fix: false,
    }];
    assert!(!consistency::refused(
        input,
        output,
        new_problem,
        &refusals,
        &before
    ));
}

#[test]
fn g11_scalar_exemptions_require_a_value_change_outside_block_content() {
    use consistency::content_whitespace;
    for (input, rule, line, column) in [
        ("a:\n- a\n\n a", "empty-lines", 3, 1),
        ("a: 'a\n\n  b'\n", "empty-lines", 2, 1),
        ("a: \"a\n\n  b\"\n", "empty-lines", 2, 1),
        ("a:\n  b: |2\n    café \n", "trailing-spaces", 3, 9),
        ("bad: !!bool tRUE\na: |\n  a \n", "trailing-spaces", 3, 4),
    ] {
        assert!(
            content_whitespace(input, Some(rule), line, column),
            "{input:?}"
        );
    }
    for (input, rule, line, column) in [
        ("a: 'a\n  b  \n  c'\n", "trailing-spaces", 2, 4),
        ("a: |-\n  a", "document-end", 2, 1),
        ("a: |\n  a", "document-end", 2, 1),
        ("a: |+\n  a", "document-end", 2, 1),
        ("a: >2\n  a", "document-end", 2, 1),
        ("a: >-2\n  a", "document-end", 2, 1),
        ("a: |\n  a\n", "document-end", 2, 1),
        ("a: plain", "document-end", 1, 1),
        ("a: 'a\n\n b'\n", "indentation", 2, 1),
    ] {
        assert!(
            !content_whitespace(input, Some(rule), line, column),
            "{input:?}"
        );
    }
}

#[test]
fn review_refusal_hides_unrelated_bracket_spacing() {
    let table = consistency::agreeing_lint("[format]\nsequence-style = 'block'\n");
    let cfg = YamlLintConfig::from_toml_str(&table).unwrap();
    let output = "[ x ]: a\n";
    let refusals = ryl::format::refusals(output, &cfg);
    let problems = lint_str(output, synthetic_path(), &cfg, synthetic_base_dir());
    let spacing: Vec<_> = problems
        .iter()
        .filter(|problem| problem.message == "too many spaces inside brackets")
        .collect();
    assert_eq!(spacing.len(), 2);
    assert!(spacing.iter().all(|problem| !consistency::refused(
        output,
        output,
        problem,
        &refusals,
        &[]
    )));
    let mut same_position = spacing[0].clone();
    same_position.column = refusals[0].column;
    assert!(!consistency::refused(
        output,
        output,
        &same_position,
        &refusals,
        &[]
    ));
    same_position.message = ryl::rules::brackets::FORBID_MESSAGE.to_owned();
    assert!(consistency::refused(
        output,
        output,
        &same_position,
        &refusals,
        &[]
    ));
    same_position.column += 1;
    assert!(!consistency::refused(
        output,
        output,
        &same_position,
        &refusals,
        &[]
    ));
    let formatted = ryl::format::format_str(output, &cfg, synthetic_path(), &[]);
    assert_eq!(formatted, "[x]: a\n");
    check_values(output, &formatted).unwrap();
}

#[test]
fn g11_refusal_maps_indentation_through_trailing_space_cleanup() {
    let cfg = YamlLintConfig::from_toml_str(
        "indent-width = 153\n[format]\n[lint.rules.indentation]\n",
    )
    .unwrap();
    let input = "key:\n  -  value: !!str |3- \n        \n";
    let output = "key:\n  -  value: !!str |3-\n        \n";
    let before = lint_str(input, synthetic_path(), &cfg, synthetic_base_dir());
    let after = lint_str(output, synthetic_path(), &cfg, synthetic_base_dir());
    let problem = after
        .iter()
        .find(|problem| problem.rule == Some("indentation") && problem.line == 2)
        .unwrap();
    let mut refusal = problem.clone();
    refusal.line = 1;
    refusal.column = 1;
    refusal.message = "cannot re-indent this document safely".to_owned();
    assert!(consistency::refused(
        input,
        output,
        problem,
        &[refusal.clone()],
        &before,
    ));
    assert!(!consistency::refused(
        input,
        &output.replace("value:", "changed:"),
        problem,
        &[refusal],
        &before,
    ));
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 16,
        failure_persistence: crate::property::failure_persistence!("property_format"),
        ..ProptestConfig::default()
    })]

    #[test]
    fn large_epochs_match_serial_formatting(
        document in arb_document_with_properties(),
        settings in settings::arb_format_config(),
        newline in prop::sample::select(vec!["\n", "\r\n", "\r"]),
    ) {
        let body = document.render().replace('\n', newline);
        let input = format!("#{}{newline}{body}", "padding ".repeat(131_073));
        let serial = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
        let parallel = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
        let cfg = crate::common::format_config::load(&settings);
        let format = || ryl::format::format_str(&input, &cfg, synthetic_path(), &[]);
        let expected = serial.install(format);
        let actual = parallel.install(format);
        prop_assert_eq!(&actual, &expected, "body {:?}; settings {:?}; newline {:?}", body, settings, newline);
        prop_assume!(!passes::may_need_second_run(&cfg, &body));
        let again = parallel.install(|| ryl::format::format_str(&actual, &cfg, synthetic_path(), &[]));
        prop_assert_eq!(actual, again, "body {:?}; settings {:?}; newline {:?}", body, settings, newline);
    }
}

#[test]
fn annotations_count_delayed_property_only_empty_values_before_comments() {
    for property in ["&empty", "!!str", "&empty !!str", "!!str &empty"] {
        let flow = format!("root: {{ value: {property} }}\n# following\nafter: 1\n");
        let block = format!("root:\n  value: {property}\n# following\nafter: 1\n");
        assert_eq!(
            representation::annotations(&flow),
            representation::annotations(&block)
        );
        let moved = format!("root:\n# following\n  value: {property}\nafter: 1\n");
        assert_ne!(
            representation::annotations(&block),
            representation::annotations(&moved)
        );
    }
}

#[test]
fn document_start_removal_preserves_the_stream_and_comments() {
    let pass = named_pass("format/remove-document-start");
    for input in [
        "--- # comment\na: 1\n---\nb: 2\n",
        "--- |\n  text\n",
        "--- !tag &a value\n",
        "---\n---\na: 1\n",
        "%TAG !e! tag:example.com,2026:\n---\n!e!v value\n",
    ] {
        check_invariants(&pass.format, input).unwrap();
    }
    assert!(check_invariants(&|_| "a: 1\n".into(), "---\n---\na: 1\n").is_err());
    assert!(check_annotations("--- # comment\na: 1\n", "a: 1 # comment\n").is_err());
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: crate::property::failure_persistence!("property_format"),
        ..ProptestConfig::default()
    })]

    #[test]
    fn optional_document_start_removal_keeps_invariants(
        input in properties::arb_document_start_removal(),
    ) {
        let decoded = ryl::decoder::decode_bytes_lossless(input.as_bytes()).unwrap();
        for name in ["format/remove-document-start", "fix/remove-document-start"] {
            check_invariants(&named_pass(name).format, decoded.content()).map_err(TestCaseError::fail)?;
        }
    }
}

#[test]
fn removed_document_marker_does_not_hide_leading_blank_lines() {
    let pass = named_pass("format/remove-document-start");
    assert_eq!(
        check_invariants(&pass.format, "---\n\na: 1\n").unwrap(),
        "a: 1\n",
    );
}
