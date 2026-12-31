//! One run of `ryl format` settles a file and keeps its values, whatever the columns of
//! its comments, the tabs in it and the lines its flow collections break on.

use std::path::Path;

use proptest::prelude::*;
use proptest::sample::select;
use ryl::config::YamlLintConfig;
use ryl::format::format_str;

const SETTINGS: &[&str] = &[
    "[format]\n",
    "indent-width = 1\n[format]\n",
    "indent-width = 2\n[format]\n",
    "indent-width = 3\n[format]\n",
    "indent-width = 2\n[format]\nindent-sequences = true\n",
    "indent-width = 2\n[format]\nindent-sequences = false\n",
    "indent-width = 2\n[format]\ndocument-start = 'add'\n",
    "indent-width = 4\n[format]\ncomment-spacing = 5\n",
    "[format]\nmapping-style = 'flow'\nsequence-style = 'flow'\n",
    "indent-width = 2\n[format]\nmapping-style = 'flow'\nsequence-style = 'flow'\n",
    "indent-width = 2\n[format]\nmapping-style = 'flow'\nsequence-style = 'block'\n",
    "indent-width = 8\n[format]\nmapping-style = 'flow'\n",
    "line-length = 16\n[format]\nmapping-style = 'flow'\n",
    "indent-width = 2\nline-length = 12\n[format]\nmapping-style = 'flow'\nsequence-style = 'flow'\n",
    "indent-width = 2\nline-length = 20\n[format]\nsequence-expand = 'auto'\nmapping-expand = 'auto'\ndash-on-own-line = true\n",
    "line-length = 24\n[format]\nsequence-expand = 'auto'\nmapping-expand = 'auto'\n",
];

/// Values on their key's line; a break continues at the key's indent.
const SCALARS: &[&str] = &[
    "x",
    "''",
    "\"y z\"",
    "1",
    "[a, b]",
    "{k: v}",
    "&n q",
    "!!str 3",
    "東京",
    "[a,\n  \tx ]",
    "{a: 1,\n\t b: 2 }",
    "[{a\n  ,\n  }]",
    "{aa: {a: [aaaaaa,aa]}}",
    "[b\n ]",
    "[a,\n  b\n]",
    "{a: 1\n }",
];

/// Lines that end a document, where the layout above them decides how they are read.
const TAILS: &[&str] = &[
    " ---",
    " ...",
    "? - {\n    a}\n: x",
    "? - [\n  a]\n:\n  aa: {a: [aaaaaa,aaaa]}",
    "? a\n:x: [a,\n   b]\n y:\n   - {c: 1,\n      d: 2}",
    "  \t|+",
    " |\n\t\n # c",
    "-\n    ? -\n        x: \"y\n          z\"",
];

const SEPARATORS: &[&str] = &[
    "\n---\n",
    "\n...\n---\n",
    "\n--- # m\n",
    "\n...\n",
    "\n#\n---\n",
    "\n ---\n",
];

fn spaces(count: usize) -> String {
    " ".repeat(count)
}

fn comment() -> impl Strategy<Value = String> {
    let lead = prop_oneof![
        2 => (0usize..7).prop_map(spaces),
        1 => select(vec!["\t", " \t", "  \t "]).prop_map(str::to_owned),
    ];
    let text = select(vec![
        "#",
        "# c",
        "#\td",
        "# 住所",
        "# ryl format-disable",
        "# ryl format-enable",
        "# yamllint disable-line",
        "# ryl disable rule:comments-indentation",
        "# ryl enable",
    ]);
    (lead, text).prop_map(|(lead, text)| format!("{lead}{text}"))
}

fn comments(most: usize) -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(comment(), 0..=most)
}

/// A block scalar under a header at `indent`: text, tab lines, and a comment near the
/// text's indent, straight below the text or with a tab-only line between them.
fn block_scalar(indent: usize) -> impl Strategy<Value = Vec<String>> {
    let text = select(vec!["t", "t\tu", "# not", "\tq"]);
    (
        select(vec!["|", ">", "|-", "|+", ">-"]),
        1usize..5,
        prop::collection::vec(text, 0..3),
        prop::option::of(select(vec!["", "\t", "@\t", "\t#"])),
        prop::option::of((
            prop::option::of(select(vec!["\t", " \t", "\t "])),
            0usize..4,
            comment(),
        )),
    )
        .prop_map(move |(header, step, body, blank, tail)| {
            let pad = spaces(indent + step);
            let mut lines = vec![format!("@ {header}")];
            lines.extend(body.iter().map(|text| format!("{pad}{text}")));
            lines.extend(blank.map(|line| line.replace('@', &pad)));
            if let Some((tab, column, comment)) = tail {
                let column = (indent + step + column).saturating_sub(2);
                lines.push(format!("{pad}t"));
                lines.extend(tab.map(str::to_owned));
                lines.push(format!("{}{}", spaces(column), comment.trim_start()));
            }
            lines
        })
}

/// A value broken over the lines below its key, behind a space YAML may not indent with.
fn broken_value(indent: usize) -> impl Strategy<Value = Vec<String>> {
    (
        select(vec![0usize, 1, 1, 2, 3, 4]),
        select(vec!["", "", "\t", "\u{a0}", "\u{3000}"]),
        prop::option::of(select(vec!['{', '['])),
        comments(1),
        comments(1),
        any::<bool>(),
    )
        .prop_map(move |(step, space, flow, above, between, second)| {
            let step = if flow.is_some() { step } else { step.max(1) };
            let pad = format!(
                "{}{space}",
                spaces(if step == 0 { 0 } else { indent + step })
            );
            match flow {
                None => {
                    let mut lines = vec!["@".to_owned()];
                    lines.extend(above);
                    lines.push(format!("{pad}w"));
                    lines.extend(second.then(|| format!("{}v", spaces(indent + step))));
                    lines
                }
                Some(open) => {
                    let close = if open == '{' { '}' } else { ']' };
                    let mut lines = vec![format!("@ {open}")];
                    lines.extend(above);
                    lines.push(format!("{pad}a: 1,"));
                    lines.extend(between);
                    lines.push(format!("{pad}b: 2"));
                    lines.push(format!("{pad}{close}"));
                    lines
                }
            }
        })
}

/// One entry's lines; `@` stands for its dash or key.
fn entry(indent: usize, depth: u32) -> BoxedStrategy<Vec<String>> {
    let scalar = (
        select(vec![" ", " ", "  ", "\t"]),
        select(SCALARS),
        select(vec!["", "", " # e", "\t# e"]),
    )
        .prop_map(move |(gap, scalar, comment)| {
            let scalar = scalar.replace('\n', &format!("\n{}", spaces(indent)));
            vec![format!("@{gap}{scalar}{comment}")]
        });
    if depth == 0 {
        return scalar.boxed();
    }
    let nested = (select(vec!["", "", " &a", " !l"]), 1usize..5).prop_flat_map(
        move |(property, step)| {
            node(indent + step, depth - 1).prop_map(move |mut lines| {
                lines.insert(0, format!("@{property}"));
                lines
            })
        },
    );
    prop_oneof![
        4 => scalar,
        1 => broken_value(indent),
        1 => block_scalar(indent),
        3 => nested,
    ]
    .boxed()
}

fn node(indent: usize, depth: u32) -> BoxedStrategy<Vec<String>> {
    let entry = (
        entry(indent, depth),
        comments(2),
        prop::option::weighted(0.1, select(vec!["", "  ", "\t", "\t#"])),
    );
    (any::<bool>(), prop::collection::vec(entry, 1..4))
        .prop_map(move |(sequence, entries)| {
            let mut lines = Vec::new();
            for (index, (entry, comments, blank)) in entries.into_iter().enumerate() {
                let head = if sequence {
                    format!("{}-", spaces(indent))
                } else {
                    format!("{}k{index}:", spaces(indent))
                };
                lines.extend(entry.iter().map(|line| line.replacen('@', &head, 1)));
                lines.extend(comments);
                lines.extend(blank.map(str::to_owned));
            }
            lines
        })
        .boxed()
}

fn document() -> impl Strategy<Value = String> {
    (
        (select(vec![0usize, 0, 0, 1, 2]), 1u32..3)
            .prop_flat_map(|(indent, depth)| node(indent, depth)),
        prop::option::weighted(0.1, select(TAILS)),
        prop::option::weighted(
            0.06,
            select(vec![
                "# ryl disable",
                "# yamllint disable rule:indentation",
                "# ryl disable rule:comments-indentation",
            ]),
        ),
    )
        .prop_map(|(mut lines, tail, directive)| {
            lines.extend(tail.map(str::to_owned));
            lines.splice(0..0, directive.map(str::to_owned));
            lines.join("\n")
        })
}

fn file() -> impl Strategy<Value = String> {
    (
        document(),
        prop::collection::vec((select(SEPARATORS), document()), 0..3),
        select(vec!["\n", "\n", ""]),
        select(vec!["\n", "\n", "\r\n", "\r"]),
    )
        .prop_map(|(first, rest, end, newline)| {
            let rest: String = rest
                .into_iter()
                .map(|(separator, document)| format!("{separator}{document}"))
                .collect();
            format!("{first}{rest}{end}").replace('\n', newline)
        })
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: crate::property::failure_persistence!("property_format_layout"),
        ..ProptestConfig::default()
    })]
    #[test]
    fn one_run_settles_the_layout_and_keeps_every_value(
        input in file(),
        settings in select(SETTINGS),
    ) {
        let cfg = YamlLintConfig::from_toml_str(settings).unwrap();
        let format = |text: &str| format_str(text, &cfg, Path::new("case.yaml"), &[]);
        let output = format(&input);
        crate::property::reference::check_events(&input, &output)
            .map_err(|error| TestCaseError::fail(format!("settings {settings:?}; {error}")))?;
        prop_assert_eq!(&format(&output), &output, "settings {:?}; input {:?}", settings, input);
    }
}
