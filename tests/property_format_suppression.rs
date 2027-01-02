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

/// Entries of a root sequence whose layout depends on a line before them or a directive:
/// `@` ends a line, and `^` starts one, where a directive can go.
const ITEMS: &[&str] = &[
    "- - [  # c\n    m]@\n",
    "- k: [\n     m, \"--- n\"]@\n",
    "- b:\n    c: 1\n",
    "- {b: {c: 1}}@\n",
    "^- \"a\": 1\n  \"b\":   2\n",
    "^-   \"a\":   1\n    b: 2@\n",
    "^-  |@\n  x\n",
    "-\n  -  \"c\"@\n",
    "- ? a\n  :   \"b\"@\n",
    "- [\n  \"---\", \"... x\"]@\n",
    "^- x: 'a\n    b'\n",
    "- \"a\n  b\"@\n- \"c\"\n",
    "- ? a\n  : k: [\n      m]@\n    l:\n      n: 1\n",
    "- [{ab: '--- a', c: d}]@\n",
    "- {k: {'a\n    #'}}@\n",
    "- [x,'a\n    b']@\n",
    "^-\n  \"a\": 1\n",
];

/// Root flow collections with a marker-like string at the start of a line.
const ROOTS: &[&str] = &[
    "",
    "",
    "[\n\"--- a\", b]\n---\n",
    "{\n\"...\": \"b\"}\n---\n",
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
    #[test]
    fn a_root_sequence_settles_in_one_run_whatever_follows_it(
        root in prop::sample::select(ROOTS),
        items in prop::collection::vec((prop::sample::select(ITEMS), prop::option::of(prop::sample::select(vec!["hyphens", "colons", "quoted-strings", "indentation"]))), 1..5),
        style in prop::sample::select(vec!["block", "flow", "preserve"]),
        own_line in any::<bool>(),
        indent_sequences in any::<bool>(),
        width in prop::option::of(1usize..5),
        line_length in prop::option::of(15usize..30),
    ) {
        let input: String = items
            .iter()
            .map(|(item, rule)| {
                // A conversion elsewhere decides how the body beside a held gap is indented.
                let holds_gap = |rule: &&str| match *rule {
                    "hyphens" => item.contains("-  "),
                    "colons" => item.contains("  :  "),
                    _ => false,
                };
                let directive = rule.filter(|rule| !holds_gap(rule)).map_or_else(String::new, |rule| format!("# ryl disable-line rule:{rule}"));
                let (inline, above) = if directive.is_empty() { (String::new(), String::new()) } else { (format!("  {directive}"), format!("{directive}\n")) };
                item.replace('@', &inline).replace('^', &above)
            })
            .collect();
        let input = format!("{root}{input}");
        let width = width.map_or_else(String::new, |width| format!("indent-width = {width}\n"));
        let line_length = line_length.map_or_else(String::new, |length| format!("line-length = {length}\n"));
        let settings = format!("{width}{line_length}[format]\nsequence-style = '{style}'\nmapping-style = '{style}'\ndash-on-own-line = {own_line}\nindent-sequences = {indent_sequences}\n");
        let cfg = YamlLintConfig::from_toml_str(&settings).unwrap();
        let format = |text: &str| format_str(text, &cfg, Path::new("case.yaml"), &[]);
        let output = format(&input);
        crate::property::reference::check_strict_events(&input, &output).map_err(TestCaseError::fail)?;
        prop_assert_eq!(&format(&output), &output, "settings {:?}; input {:?}", settings, input);
        for neighbour in ["x\n", "[a, b]\n", "- a\n"] {
            let beside = format(&format!("{input}---\n{neighbour}"));
            prop_assert!(beside.starts_with(&format!("{output}---\n")), "settings {settings:?}; input {input:?}; alone {output:?}; beside {beside:?}");
        }
        if width.is_empty() && !input.contains("# ryl") {
            let lint = YamlLintConfig::from_toml_str(&format!("[lint.rules.indentation]\nindent-sequences = {indent_sequences}\n")).unwrap();
            prop_assert_eq!(lint_str(&output, Path::new("case.yaml"), &lint, Path::new(".")), [], "settings {:?}; input {:?}", settings, input);
        }
    }
}
