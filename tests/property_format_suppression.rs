use std::path::Path;

use proptest::prelude::*;
use ryl::config::YamlLintConfig;
use ryl::format::format_str;
use ryl::lint::lint_str;

const DIRECTIVE: &str = "  # ryl disable-line rule:new-lines";

/// Mapping values whose lines a format can split, join or convert: `@` takes a directive
/// and blank lines, and `^` a directive on a line of its own.
const ENTRIES: &[&str] = &[
    " [a, \"b\"]@",
    " [a, [b]]@",
    " [{x: 1, y: 2}, b]@",
    " {x: [1, 2], y: 2}@",
    "@\n  - a\n  - b",
    "\n  - a\n  - b@",
    "\n  -\n    x: 1@\n    y: 2",
    "\n  - x: 1\n    y: 2@",
    " 'a\n  b'@",
    " |@\n  x",
    "\n  -\n    x: |@\n      y",
    "\n^  - x: 1\n    y: 2",
    "\n^  - {x: 1, y: 2}\n  - b",
    "\n^  - - x: |\n\n        y",
    "\n  x: |@\n    y",
];

/// What precedes an entry: nothing, or document markers marked up as in `ENTRIES`.
const MARKERS: &[&str] = &[
    "",
    "",
    "---@\n",
    "^---\n",
    "^--- [a, b]@\n---\n",
    "---@\n# c\n",
];

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: crate::property::failure_persistence!("property_format_suppression"),
        ..ProptestConfig::default()
    })]
    #[test]
    fn ignored_nodes_and_regions_keep_source_bytes(document in crate::property::suppression::arb_document(), indent_sequences in any::<bool>(), own_line in any::<bool>(), width in 1usize..5, policy in prop::sample::select(vec!["legacy", "preserve", "always", "never"])) {
        let wrapping = if policy == "legacy" { "fold-long-lines = true".to_string() } else { format!("prose-wrap = '{policy}'") };
        let settings = format!("line-length = 20\nindent-width = {width}\n[format]\ndash-on-own-line = {own_line}\n{wrapping}\nquote-style = 'double'\nsequence-style = 'block'\nsequence-expand = 'auto'\nindent-sequences = {indent_sequences}\n");
        let cfg = YamlLintConfig::from_toml_str(&settings).unwrap();
        let output = format_str(&document.text, &cfg, Path::new("case.yaml"), &[]);
        prop_assert!(output.contains(&document.protected), "settings {settings:?}; input {:?}; protected {:?}; output {output:?}", document.text, document.protected);
        prop_assert!(output.contains("before: 0"));
        prop_assert!(output.contains("after: 1"));
        if document.independent_conversion {
            let conversion = if indent_sequences { &format!("convert:\n{0:1$}- 3\n{0:1$}- 4\n", "", width) } else { "convert:\n- 3\n- 4\n" };
            prop_assert!(output.contains(conversion));
        }
        crate::property::reference::check_strict_events(&document.text, &output).map_err(TestCaseError::fail)?;
        prop_assert_eq!(format_str(&output, &cfg, Path::new("case.yaml"), &[]), output);
    }

    #[test]
    fn line_endings_are_kept_or_converted_for_the_whole_file(
        entries in prop::collection::vec((prop::sample::select(MARKERS), prop::sample::select(ENTRIES), any::<bool>(), 0usize..3), 1..5),
        newline in prop::sample::select(vec!["\r\n", "\r"]),
        style in prop::sample::select(vec!["block", "flow", "preserve"]),
        own_line in any::<bool>(),
        width in 12usize..60,
        indent in 2usize..5,
        document_start in prop::sample::select(vec!["add", "preserve", "remove"]),
        document_end in prop::sample::select(vec!["add", "preserve"]),
    ) {
        let input: String = entries
            .iter()
            .enumerate()
            .map(|(index, (marker, entry, covered, blanks))| {
                let (inline, above) = if *covered { (DIRECTIVE, format!("{DIRECTIVE}\n")) } else { ("", String::new()) };
                let marker = marker.replace('^', above.trim_start());
                format!("{marker}k{index}:{entry}\n")
                    .replace('@', &format!("{inline}{}", "\n".repeat(*blanks)))
                    .replace('^', &above)
                    .replace('\n', newline)
            })
            .collect();
        let settings = format!("line-length = {width}\nindent-width = {indent}\n[format]\ndocument-start = '{document_start}'\ndocument-end = '{document_end}'\nsequence-expand = 'auto'\nmapping-expand = 'auto'\nline-ending = 'lf'\nsequence-style = '{style}'\nmapping-style = '{style}'\ndash-on-own-line = {own_line}\n");
        let cfg = YamlLintConfig::from_toml_str(&settings).unwrap();
        let output = format_str(&input, &cfg, Path::new("case.yaml"), &[]);
        let breaks: Vec<_> = output.matches(['\r', '\n']).collect();
        let kept = breaks.concat() == newline.repeat(breaks.len() / newline.len());
        prop_assert!(kept || !output.contains('\r'), "settings {settings:?}; input {input:?}; output {output:?}");
        prop_assert!(!kept || input.contains(DIRECTIVE.trim()), "settings {settings:?}; input {input:?}; output {output:?}");
        let lint = YamlLintConfig::from_toml_str("[lint.rules]\nnew-lines = 'enable'\n").unwrap();
        prop_assert_eq!(lint_str(&output, Path::new("case.yaml"), &lint, Path::new(".")), []);
        crate::property::reference::check_strict_events(&input, &output).map_err(TestCaseError::fail)?;
        prop_assert_eq!(format_str(&output, &cfg, Path::new("case.yaml"), &[]), output);
    }
}
