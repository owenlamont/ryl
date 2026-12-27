use std::path::Path;

use proptest::prelude::*;
use ryl::config::YamlLintConfig;
use ryl::format::format_str;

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

/// What precedes an entry: nothing, or a document marker marked up as in `ENTRIES`.
const MARKERS: &[&str] = &["", "", "---@\n", "^---\n"];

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
    fn only_the_lines_a_directive_covers_keep_their_endings(
        entries in prop::collection::vec((prop::sample::select(MARKERS), prop::sample::select(ENTRIES), any::<bool>(), 0usize..3), 1..5),
        newline in prop::sample::select(vec!["\r\n", "\r"]),
        style in prop::sample::select(vec!["block", "flow", "preserve"]),
        own_line in any::<bool>(),
        width in 12usize..60,
        indent in 2usize..5,
        document_start in prop::sample::select(vec!["add", "preserve"]),
        document_end in prop::sample::select(vec!["add", "preserve"]),
    ) {
        let input: String = entries
            .iter()
            .enumerate()
            .map(|(index, (marker, entry, covered, blanks))| {
                let (inline, above) = if *covered { (DIRECTIVE, format!("{DIRECTIVE}\n")) } else { ("", String::new()) };
                // An inserted `...` would part the comment from the marker it covers.
                let above_marker = if document_end == "add" { "" } else { above.trim_start() };
                let marker = marker.replace('^', above_marker);
                format!("{marker}k{index}:{entry}\n")
                    .replace('@', &format!("{inline}{}", "\n".repeat(*blanks)))
                    .replace('^', &above)
                    .replace('\n', newline)
            })
            .collect();
        let settings = format!("line-length = {width}\nindent-width = {indent}\n[format]\ndocument-start = '{document_start}'\ndocument-end = '{document_end}'\nsequence-expand = 'auto'\nmapping-expand = 'auto'\nline-ending = 'lf'\nsequence-style = '{style}'\nmapping-style = '{style}'\ndash-on-own-line = {own_line}\n");
        let cfg = YamlLintConfig::from_toml_str(&settings).unwrap();
        let output = format_str(&input, &cfg, Path::new("case.yaml"), &[]);
        let mut above = ("", "");
        for line in output.split_inclusive(if newline == "\r" { &['\r', '\n'][..] } else { &['\n'] }) {
            let text = line.trim_end_matches(['\r', '\n']);
            let covered = !text.trim_start().starts_with('#') && (text.contains(DIRECTIVE) || above.0.trim() == DIRECTIVE.trim());
            let blank_below_lone_cr = text.is_empty() && above.1 == "\r";
            let ending = if covered || blank_below_lone_cr { newline } else { "\n" };
            prop_assert_eq!(&line[text.len()..], ending, "settings {:?}; input {:?}; output {:?}", settings, input, output);
            above = (text, ending);
        }
        crate::property::reference::check_strict_events(&input, &output).map_err(TestCaseError::fail)?;
        prop_assert_eq!(format_str(&output, &cfg, Path::new("case.yaml"), &[]), output);
    }
}
