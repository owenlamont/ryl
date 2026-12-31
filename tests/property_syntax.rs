//! `ryl check` reports a syntax error exactly where the YAML 1.2 reference parser rejects
//! the file, over block indicators, node properties and collections that share a line, and
//! names a repair command exactly where running that command removes the error.

use std::path::Path;

use proptest::prelude::*;
use ryl::config::{SourceKind, YamlLintConfig};
use ryl::fix::{Rewrite, rewrite_str};
use ryl::lint::{lint_str, lint_str_with_repair_help};

use crate::property::reference;

fn accepts(content: &str) -> bool {
    let config = YamlLintConfig::from_yaml_str("rules: {anchors: enable}").unwrap();
    lint_str(content, Path::new("case.yaml"), &config, Path::new("."))
        .iter()
        .all(|problem| problem.rule.is_some())
}

/// A block scalar with text, so that only its tail can be blank, then any tab lines.
fn arb_block_scalar() -> impl Strategy<Value = String> {
    (
        0usize..=2,
        prop::sample::select(vec!["- ", "a: ", "? ", ": "]),
        prop::sample::select(vec!["|", ">", "|-", ">+", "|1"]),
        prop::collection::vec(
            prop::sample::select(vec!["", "\t", " \t", "\t \t", "    \t", "\t# c"]),
            0..=2,
        ),
    )
        .prop_map(|(indent, prefix, header, tail)| {
            let indent = " ".repeat(indent);
            let tail: String = tail.iter().map(|line| format!("{line}\n")).collect();
            format!("{indent}{prefix}{header}\n{indent}   text\n{tail}")
        })
}

fn arb_line() -> impl Strategy<Value = String> {
    (
        0usize..=2,
        prop::collection::vec(
            prop::sample::select(vec!["- ", "? ", ": ", "&x ", "!t ", "&x", "!t"]),
            0..=3,
        ),
        prop::sample::select(vec![
            "",
            "b",
            "b: c",
            "\"q\"",
            "{}",
            "{a: b}",
            "[]",
            "[a, b: c]",
            "[: d]",
            "[&x, b]",
            "[&x{}]",
            "# c",
        ]),
    )
        .prop_map(|(indent, prefixes, content)| {
            format!("{}{}{content}\n", " ".repeat(indent), prefixes.concat())
        })
}

/// A `?` key, then a `:` at its column with a block collection or a scalar straight after.
fn arb_explicit_entry() -> impl Strategy<Value = String> {
    (
        0usize..=2,
        prop::sample::select(vec!["", " a", " - a", " a: b"]),
        prop::sample::select(vec![
            "b", "b: c", "- b", "-", "? b", "\"q\": c", "! :", ": c", "b:", "",
        ]),
    )
        .prop_map(|(indent, key, value)| {
            let indent = " ".repeat(indent);
            format!("{indent}?{key}\n{indent}:{value}\n")
        })
}

const REPAIR_CONFIGS: [&str; 6] = [
    "[lint.rules.anchors]\n",
    "[lint.rules.anchors]\n[lint.rules.trailing-spaces]\n[lint.rules.indentation]\n",
    "[lint]\nfixable = ['key-ordering']\n[lint.rules.key-ordering]\n",
    "[lint.rules.indentation]\nindent-sequences = false\n[lint.rules.key-ordering]\n\
     [format]\nmapping-style = 'flow'\nsequence-style = 'flow'\n",
    "line-length = 12\n[lint.rules.anchors]\n[format]\nprose-wrap = 'always'\n\
     mapping-style = 'block'\nsequence-style = 'block'\n",
    "[lint.rules.comments-indentation]\n[lint.rules.quoted-strings]\n\
     [format]\nindent-sequences = false\nmax-blank-lines = 0\n",
];

/// Text the repair handles, or that a layout may refuse around it.
fn arb_repair_part() -> impl Strategy<Value = String> {
    prop_oneof![
        1 => arb_block_scalar(),
        5 => prop::sample::select(vec![
            "t: |\n  x\n\t\n",
            "u: >-\n    x\n \t\n\n",
            "f: [a,\nb]\n",
            "f: {a: 1,\n\tb: 2}\n",
            "f: [?,?,b]\n",
            "q: 'a\n\tb'\n",
            "\tk: 1\n",
            "m:\n  \tn: 1\n",
        ]).prop_map(str::to_owned),
        2 => prop::sample::select(vec![
            "r: |+\n\n  b\n  #c\n\t\n",
            "r: |+\n\n  b\n  #c\n",
            "s: |\n \n--- # d\n",
            "l:\n  - |\n \n    a\n\t\n  - b\n",
            "a: b c d e f g h\n",
            "a:\n  - b\n   # c\n",
        ]).prop_map(str::to_owned),
        1 => prop::sample::select(vec![
            "---\n",
            "...\n",
            "%YAML 1.1\n---\n",
            "# ryl disable rule:indentation\n",
            "# ryl enable rule:indentation\n",
            "# ryl disable\n",
            "# ryl enable\n",
            "# ryl format disable\n",
            "# ryl format enable\n",
        ]).prop_map(str::to_owned),
        1 => arb_line(),
    ]
}

/// The commands `check` names to repair `input`, asserted to be
/// exactly those that leave no syntax error.
fn repair_hints(
    input: &str,
    config: &YamlLintConfig,
) -> Result<Vec<Rewrite>, TestCaseError> {
    let (path, base) = (Path::new("case.yaml"), Path::new("."));
    let syntax_errors = |text: &str| {
        lint_str_with_repair_help(text, path, config, base)
            .into_iter()
            .filter(|problem| problem.rule.is_none())
            .map(|problem| problem.message)
            .collect::<String>()
    };
    let message = syntax_errors(input);
    if message.is_empty() {
        return Ok(Vec::new());
    }
    let mut named = Vec::new();
    for (rewrite, command) in [
        (Rewrite::Fix, "ryl check --fix"),
        (Rewrite::Format, "ryl format"),
    ] {
        let output =
            rewrite_str(input, config, path, base, SourceKind::Yaml, rewrite).0;
        let works = output.as_deref().map(syntax_errors) == Some(String::new());
        prop_assert_eq!(
            message.contains(command),
            works,
            "{} on {:?} gave {:?} after {:?}",
            command,
            input,
            output,
            message
        );
        if works {
            named.push(rewrite);
        }
    }
    Ok(named)
}

#[test]
fn a_repair_hint_names_the_commands_that_work_around_refusals() {
    let config = YamlLintConfig::from_toml_str(REPAIR_CONFIGS[0]).unwrap();
    let both = [Rewrite::Fix, Rewrite::Format];
    let refused = "a: |+\n\n  b\n  #c\n\t\nd: 1\n";
    let notices = rewrite_str(
        refused,
        &config,
        Path::new("case.yaml"),
        Path::new("."),
        SourceKind::Yaml,
        Rewrite::Format,
    )
    .1;
    assert!(
        notices[0]
            .message
            .starts_with("cannot format this file safely"),
        "{notices:?}"
    );
    for (input, named) in [
        (refused.to_owned(), &both[..]),
        ("f: {a: 1,\n\tb: 2}\n".to_owned(), &both),
        (format!("---\nx: |\n  y\n\t\nz: 1\n---\n{refused}"), &both),
        (
            "# ryl format disable\na: |\n  b\n\t\n# ryl format enable\nc:   1\n"
                .to_owned(),
            &both,
        ),
        (
            "# ryl disable rule:indentation\na: |\n  b\n\t\nc: 1\n".to_owned(),
            &[],
        ),
    ] {
        assert_eq!(repair_hints(&input, &config).unwrap(), named, "{input:?}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: crate::property::failure_persistence!("property_syntax"),
        ..ProptestConfig::default()
    })]

    #[test]
    fn syntax_errors_match_the_reference_parser(
        lines in prop::collection::vec(
            prop_oneof![3 => arb_line(), 1 => arb_block_scalar(), 1 => arb_explicit_entry()],
            1..=4,
        )
    ) {
        let input = lines.concat();
        prop_assert_eq!(accepts(&input), reference::accepts(&input), "{:?}", input);
    }

    #[test]
    fn a_repair_hint_names_exactly_the_commands_that_work(
        parts in prop::collection::vec(arb_repair_part(), 1..=5),
        config in prop::sample::select(REPAIR_CONFIGS.to_vec()),
    ) {
        let config = YamlLintConfig::from_toml_str(config).unwrap();
        repair_hints(&parts.concat(), &config)?;
    }
}
