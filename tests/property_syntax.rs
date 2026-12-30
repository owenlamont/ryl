//! `ryl check` reports a syntax error exactly where the YAML 1.2 reference parser rejects
//! the file, over block indicators, node properties and collections that share a line.

use std::path::Path;

use proptest::prelude::*;
use ryl::config::YamlLintConfig;
use ryl::lint::lint_str;

use crate::property::reference;

fn accepts(content: &str) -> bool {
    let config = YamlLintConfig::from_yaml_str("rules: {anchors: enable}").unwrap();
    lint_str(content, Path::new("case.yaml"), &config, Path::new("."))
        .iter()
        .all(|problem| problem.rule.is_some())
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

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: crate::property::failure_persistence!("property_syntax"),
        ..ProptestConfig::default()
    })]

    #[test]
    fn syntax_errors_match_the_reference_parser(
        lines in prop::collection::vec(arb_line(), 1..=4)
    ) {
        let input = lines.concat();
        prop_assert_eq!(accepts(&input), reference::accepts(&input), "{:?}", input);
    }
}
