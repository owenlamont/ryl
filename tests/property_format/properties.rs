//! Adds what the safe-fix generator never emits to the stacked generator's mappings:
//! anchors, aliases to anchors defined earlier, core, local and non-specific tags on
//! scalars and flow collections, quoted scalars whose content needs escaping (the quote
//! ladder's top rung), quoted block mapping keys, which the ladder rewrites too, and alias
//! keys and anchored or tagged empty keys, whose space before `:` is required.

use proptest::prelude::*;

use super::ast::{
    BlockEntry, FlowStyle, MultilineLine, MultilineQuotedSpec, Node, Scalar, SeqBody,
};
use super::stack::{StackedDocument, arb_stacked_document};
use super::strategy::arb_quoted_payload;

const TAGS: [&str; 3] = ["!!str", "!local", "!"];

const ESCAPED: [(bool, &str); 22] = [
    (false, "?foo"),
    (false, ":foo"),
    (true, ":?foo"),
    (false, "a?b"),
    (false, "/health?ready=true"),
    (false, "secret"),
    (true, "keep"),
    (true, "line\nbreak"),
    (true, "tab\there"),
    (true, "back\\slash"),
    (true, "say \"hi\""),
    (false, "it's"),
    (true, "it's: x"),
    (false, "say \"hi\": x"),
    (false, "it's \\ x: y"),
    (true, "it's \"x\": y"),
    (false, "it's \"x\": y"),
    (true, "café \"quoted\""),
    (true, "café \"quoted\": value"),
    (false, "café's: value"),
    (true, "café [value]"),
    (true, "🦀 é 世 \"quoted\""),
];

const QUOTED_KEYS: [&str; 10] = [
    "'?foo'",
    "':foo'",
    "'quoted'",
    "\"double\"",
    "'a: b'",
    "'no'",
    "'011'",
    "\"tab\\there\"",
    "'it''s'",
    "'#hash'",
];

#[derive(Debug, Clone, Copy)]
pub enum Property {
    None,
    Anchor,
    Tag(usize),
    AnchorAndTag(usize),
    Alias,
    Escaped(usize),
    QuotedKey(usize),
    GuardedKey(usize),
    AliasKey,
    /// A tag from `TAGS`, or an anchor past its end, on an empty key.
    EmptyKey(usize),
    OmittedKey,
    AnchoredOmittedKey,
    GapInteractions,
}

fn arb_property() -> impl Strategy<Value = Property> {
    prop_oneof![
        4 => Just(Property::None),
        2 => Just(Property::Anchor),
        1 => (0..TAGS.len()).prop_map(Property::Tag),
        1 => (0..TAGS.len()).prop_map(Property::AnchorAndTag),
        2 => Just(Property::Alias),
        2 => (0..ESCAPED.len()).prop_map(Property::Escaped),
        2 => (0..QUOTED_KEYS.len()).prop_map(Property::QuotedKey),
        1 => (1021..=1023usize).prop_map(Property::GuardedKey),
        1 => Just(Property::AliasKey),
        1 => (0..=TAGS.len()).prop_map(Property::EmptyKey),
        1 => Just(Property::OmittedKey),
        1 => Just(Property::AnchoredOmittedKey),
        1 => Just(Property::GapInteractions),
    ]
}

struct Decorator<'a> {
    properties: &'a [Property],
    next: usize,
    anchors: usize,
}

impl Decorator<'_> {
    fn decorate(&mut self, entries: &mut [BlockEntry]) {
        for entry in entries {
            if matches!(
                self.properties[self.next % self.properties.len()],
                Property::AnchoredOmittedKey
            ) {
                self.next += 1;
                entry.key.clear();
                entry.colon.explicit = None;
                entry.value =
                    Node::Scalar(Scalar::Plain(format!("{}[x, y]", self.anchor())));
                continue;
            }
            let key = match self.properties[self.next % self.properties.len()] {
                Property::QuotedKey(index) => Some(QUOTED_KEYS[index].to_string()),
                Property::GuardedKey(1021) => Some("[a, {b: c}]".to_owned()),
                Property::GuardedKey(length) => Some("é".repeat(length)),
                Property::AliasKey if self.anchors > 0 => {
                    Some(format!("*a{} ", self.next % self.anchors))
                }
                Property::OmittedKey => Some(String::new()),
                Property::EmptyKey(index) => Some(
                    TAGS.get(index)
                        .map_or_else(|| self.anchor(), |tag| format!("{tag} ")),
                ),
                _ => None,
            };
            if let Some(key) = key {
                self.next += 1;
                entry.key = key;
            }
            match &mut entry.value {
                Node::BlockMap(nested) => self.decorate(nested),
                Node::BlockSeq(items) => {
                    items
                        .iter_mut()
                        .for_each(|item| self.decorate_item(&mut item.body));
                }
                node => self.decorate_inline(node),
            }
        }
    }

    fn decorate_item(&mut self, body: &mut SeqBody) {
        match body {
            SeqBody::Inline(node) => self.decorate_inline(node),
            SeqBody::TaggedMap(_, nested) | SeqBody::CompactMap(nested) => {
                self.decorate(nested)
            }
            SeqBody::CompactSeq(nodes) => nodes
                .iter_mut()
                .for_each(|(_, node)| self.decorate_inline(node)),
            SeqBody::MultilineQuoted(spec) => self.decorate_multiline(spec),
            _ => {}
        }
    }

    fn decorate_inline(&mut self, node: &mut Node) {
        match node {
            Node::Scalar(scalar) => {
                let property = self.properties[self.next % self.properties.len()];
                self.next += 1;
                *scalar = self.apply(property, scalar);
            }
            Node::FlowSeq(items, _) => {
                items.iter_mut().for_each(|item| self.decorate_inline(item));
                self.decorate_collection(node);
            }
            Node::FlowMap(pairs, _) => {
                for (key, value) in pairs {
                    if matches!(
                        self.properties[self.next % self.properties.len()],
                        Property::OmittedKey
                    ) {
                        *key = Scalar::Plain(String::new());
                        self.next += 1;
                    }
                    self.decorate_inline(value);
                }
                self.decorate_collection(node);
            }
            Node::MultilineFlow(spec) => {
                for (_, scalar) in &mut spec.items {
                    let property = self.properties[self.next % self.properties.len()];
                    self.next += 1;
                    *scalar = self.apply(property, scalar);
                }
            }
            Node::MultilineQuoted(spec) => self.decorate_multiline(spec),
            _ => {}
        }
    }

    fn decorate_multiline(&mut self, spec: &mut MultilineQuotedSpec) {
        for line in &mut spec.lines {
            let property = self.properties[self.next % self.properties.len()];
            self.next += 1;
            if let MultilineLine::Content(text) = line
                && let Property::QuotedKey(index) = property
            {
                *text = format!("#{}", QUOTED_KEYS[index]);
            }
        }
    }

    /// Puts an anchor or tag on flow collection `node`, which then renders as raw text.
    fn decorate_collection(&mut self, node: &mut Node) {
        let mut text = match self.properties[self.next % self.properties.len()] {
            Property::Anchor => self.anchor(),
            Property::Tag(tag) => format!("{} ", TAGS[tag]),
            Property::AnchorAndTag(tag) => format!("{}{} ", self.anchor(), TAGS[tag]),
            _ => return,
        };
        self.next += 1;
        node.render(&mut text);
        *node = Node::Scalar(Scalar::Plain(text));
    }

    fn apply(&mut self, property: Property, scalar: &Scalar) -> Scalar {
        let already_tagged =
            matches!(scalar, Scalar::Plain(text) if text.starts_with('!'));
        let prefix = match property {
            Property::GapInteractions => {
                return Scalar::Plain("{ é :  [ \"é\tvalue\" ,y ] }".into());
            }
            Property::OmittedKey => {
                return Scalar::Plain("[: 1, {: [a, b]}]".into());
            }
            Property::None
            | Property::QuotedKey(_)
            | Property::GuardedKey(_)
            | Property::AliasKey
            | Property::EmptyKey(_)
            | Property::AnchoredOmittedKey => return scalar.clone(),
            Property::Escaped(index) => {
                let (double, payload) = ESCAPED[index];
                let payload = payload.to_string();
                return if double {
                    Scalar::DoubleQuoted(payload)
                } else {
                    Scalar::SingleQuoted(payload)
                };
            }
            _ if already_tagged => return scalar.clone(),
            Property::Alias if self.anchors > 0 => {
                return Scalar::Plain(format!("*a{}", self.next % self.anchors));
            }
            Property::Alias => return scalar.clone(),
            Property::Anchor => self.anchor(),
            Property::Tag(tag) => format!("{} ", TAGS[tag]),
            Property::AnchorAndTag(tag) => format!("{}{} ", self.anchor(), TAGS[tag]),
        };
        let mut text = prefix;
        scalar.render(&mut text);
        Scalar::Plain(text)
    }

    fn anchor(&mut self) -> String {
        self.anchors += 1;
        format!("&a{} ", self.anchors - 1)
    }
}

pub fn arb_document_with_properties() -> impl Strategy<Value = StackedDocument> {
    (
        arb_stacked_document(),
        prop::collection::vec(arb_property(), 1..=8),
        0usize..=8,
        prop::option::weighted(0.2, any::<bool>()),
    )
        .prop_map(|(mut stacked, properties, siblings, explicit_flow)| {
            if let Some(first) = stacked.document.entries.first_mut()
                && let Some(inner_first) = explicit_flow
            {
                let style = FlowStyle {
                    trailing_comma: false,
                    inner_padding: 0,
                    spaces_before_comma: 0,
                    spaces_after_comma: 1,
                    spaces_before_colon: 0,
                    spaces_after_colon: 1,
                };
                let scalar = |text| Node::Scalar(Scalar::Plain(text));
                let inner = Node::FlowSeq(
                    vec![scalar("a".to_owned()), scalar("b".to_owned())],
                    style,
                );
                let other = Node::FlowMap(
                    vec![(
                        Scalar::SingleQuoted(String::new()),
                        scalar("c".repeat(100)),
                    )],
                    style,
                );
                first.colon.explicit = Some(0);
                first.value = Node::FlowSeq(
                    if inner_first {
                        vec![inner, other]
                    } else {
                        vec![other, inner]
                    },
                    style,
                );
            }
            if let (Some(entry), Some(decoration)) = (
                stacked.document.entries.first().cloned(),
                stacked.decorations.first().cloned(),
            ) {
                for index in 0..siblings {
                    let mut sibling = entry.clone();
                    sibling.key = format!("collection_{index}");
                    stacked.document.entries.push(sibling);
                    stacked.decorations.push(decoration.clone());
                }
            }
            Decorator {
                properties: &properties,
                next: 0,
                anchors: 0,
            }
            .decorate(&mut stacked.document.entries);
            stacked
        })
}

#[allow(
    dead_code,
    reason = "the benchmark shares only the decorated AST generator"
)]
pub fn arb_nested_sequence_tail() -> impl Strategy<Value = String> {
    (
        1usize..=4,
        0usize..=8,
        prop::sample::select(vec!["", "...\n", "---\nnext: value\n"]),
        prop::sample::select(vec!["\n", "\r\n", "\r"]),
    )
        .prop_map(|(width, comment, marker, newline)| {
            format!(
                "links:\n{}- nested:\n{}- value\n{}# tail\n{marker}",
                " ".repeat(width),
                " ".repeat(width + 2),
                " ".repeat(comment),
            )
            .replace('\n', newline)
        })
}

#[allow(
    dead_code,
    reason = "the benchmark shares only the decorated AST generator"
)]
pub fn arb_quoted_document() -> impl Strategy<Value = String> {
    (
        prop_oneof![4 => arb_quoted_payload(), 1 => prop::sample::select(vec![
            "---",
            "...",
            "--- x",
            "... # c",
            "---x",
            "...x",
            "---\u{a0}x",
            "...\u{2003}x",
            "---\u{feff}x",
            "first ---\u{feff}x",
        ]).prop_map(str::to_owned)],
        prop::sample::select(vec![
            ("", "\n"),
            ("- ", "\n"),
            ("key: ", "\n"),
            ("[", "]\n"),
            ("key: [a: ", "]\n"),
            ("items: [", ", 'one\n  two']\n"),
            ("a: {b: ", "}\n"),
            ("", ": x\n"),
        ]),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(value, (prefix, suffix), double, multiline)| {
            let scalar = if double {
                Scalar::DoubleQuoted(value)
            } else {
                Scalar::SingleQuoted(value)
            };
            let mut quoted = String::new();
            scalar.render(&mut quoted);
            if multiline && suffix != ": x\n" {
                quoted.insert_str(1, "first\n  ");
            }
            format!("{prefix}{quoted}{suffix}")
        })
}

#[allow(
    dead_code,
    reason = "the benchmark shares only the decorated AST generator"
)]
pub fn arb_whitespace_block_scalar() -> impl Strategy<Value = String> {
    let ordinary = (1usize..=4).prop_flat_map(|indent| {
        (
            prop::sample::select(vec!['|', '>']),
            prop::sample::select(vec!["", "-", "+"]),
            any::<bool>(),
            prop::collection::vec((0usize..=3, "[a-z]{1,6}( [a-z]{1,6})?"), 0..=4),
            prop::collection::vec((0usize..=indent + 4, 0usize..=4), 1..=4),
            0usize..=4,
            prop::sample::select(vec!["\n", "\r\n", "\r"]),
            any::<bool>(),
            any::<bool>(),
            prop::option::weighted(0.2, 0usize..=indent + 2),
        )
            .prop_map(
                move |(
                    style,
                    chomp,
                    explicit,
                    body,
                    whitespace,
                    trailing,
                    ending,
                    terminated,
                    conversion,
                    tab_ended,
                )| {
                    let indicator = if explicit {
                        indent.to_string()
                    } else {
                        String::new()
                    };
                    let text = if conversion {
                        "one two three four five six seven eight nine ten"
                    } else {
                        "a"
                    };
                    let mut input = format!(
                        "{}a: {style}{indicator}{chomp}\n{}{text}\n",
                        if conversion { "first: [a,b]\n" } else { "" },
                        " ".repeat(indent),
                    );
                    for (extra, text) in body {
                        input.push_str(&format!(
                            "{}{text}\n",
                            " ".repeat(indent + extra)
                        ));
                    }
                    for (spaces, blanks) in whitespace {
                        input.push_str(&"\n".repeat(blanks));
                        input.push_str(&" ".repeat(spaces));
                        input.push('\n');
                    }
                    input.push_str(&"\n".repeat(trailing));
                    if let Some(spaces) = tab_ended {
                        input.push_str(&format!("\t\n{}# note\n", " ".repeat(spaces)));
                    }
                    if !terminated {
                        input.pop();
                    }
                    input.replace('\n', ending)
                },
            )
    });
    let movable_blank = (
        prop::sample::select(vec!['|', '>']),
        prop::sample::select(vec!["", "-", "+"]),
        7usize..=9,
        "[a-z]{1,8}",
        prop::sample::select(vec!["\n", "\r\n", "\r"]),
    ).prop_map(|(style, chomp, spaces, word, ending)| {
        format!("root:\n  - a: {style}2{chomp}\n{}\n    b: x\nother: ' alpha beta {word} gamma delta'\n", " ".repeat(spaces)).replace('\n', ending)
    });
    let tab_ended_blank = (
        prop::sample::select(vec!["- ", "a: ", "a:\n  b: "]),
        prop::sample::select(vec!["|-", "|+", ">", ">-", ">+", "|2-"]),
        prop::collection::vec(0usize..=5, 1..=3),
        prop::sample::select(vec!["\t", " \t", "\t\n"]),
        prop::sample::select(vec!["\n", "\r\n", "\r"]),
    )
        .prop_map(|(lead, header, blanks, tab, ending)| {
            let blanks: String = blanks
                .iter()
                .map(|&width| " ".repeat(width) + "\n")
                .collect();
            format!("{lead}{header}\n{blanks}{tab}").replace('\n', ending)
        });
    let tabbed_body = (
        prop::sample::select(vec!["|", ">", "|-", ">-", "|+", ">+", "|2", ">2-"]),
        prop::sample::select(vec!["text", "\ttext", "\t"]),
        prop::sample::select(vec!["\n", "\r\n"]),
    )
        .prop_map(|(header, first, ending)| {
            format!("a:\n    script: {header}\n      {first}\n\n      \t\n      \tmore\n    next: 1\n")
                .replace('\n', ending)
        });
    prop_oneof![3 => ordinary, 1 => movable_blank, 1 => tab_ended_blank, 1 => tabbed_body]
}

/// A nested block scalar that opens with empty and whitespace-only lines.
pub fn arb_blank_led_block_scalar() -> impl Strategy<Value = String> {
    (
        prop::sample::select(vec![
            "-\n  a: ",
            "- a: ",
            "-   a: ",
            "k:\n    a: ",
            "k:\n -\t",
            "k:\n- ",
            "k:\n ",
            "k:\n- # c\n- ",
            "k: # c\n- # c\n  ",
            "k:\n- - # c\n  - ",
            "k:\n- x: # c\n- ",
            "-\n   ",
            " :\n#\n  ",
            " ",
        ]),
        prop::sample::select(vec![
            "|", ">", "|-", "|+", ">+", "|2", "|1+", "|+2", ">+2", "|-2",
        ]),
        prop::collection::vec(
            prop::sample::select(vec!["", "", " ", "  ", "    ", "\t", " \t"]),
            0..=4,
        ),
        prop::sample::select(vec![
            "",
            "# c\n",
            " # c\n",
            "  # c\n",
            "      # c\n",
            " # c\n- z\n",
            "  ",
            "      text\n",
            "...\n",
            "---\n#\n",
        ]),
        prop::sample::select(vec!["\n", "\r\n", "\r"]),
    )
        .prop_map(|(lead, header, blanks, tail, ending)| {
            let blanks: String =
                blanks.iter().map(|spaces| format!("{spaces}\n")).collect();
            format!("{lead}{header}\n{blanks}{tail}").replace('\n', ending)
        })
}

/// A `[format]` table expanding one kind, and a flow collection of the other kind with a slot
/// for an entry of the first, spelled empty and filled.
pub fn arb_flow_around_entry()
-> impl Strategy<Value = (String, String, &'static str, &'static str)> {
    (
        prop::sample::select(vec!["a:\n  ", "a:   ", "-\n  ", "- ", "? "]),
        prop::sample::select(vec!["", "&x ", "!t ", "# c\n  "]),
        prop::sample::select(vec!["", "b,  ", "[],  ", "{},  "]),
        prop::sample::select(vec!["auto", "never"]),
        prop::sample::select(vec![
            ("mapping", "[", "]", "{}", "{k: v}"),
            ("sequence", "{e: ", "}", "[]", "[v]"),
        ]),
    )
        .prop_map(
            |(lead, before, sibling, expand, (kind, open, close, empty, filled))| {
                (
                    format!("[format]\n{kind}-expand = '{expand}'\n"),
                    format!("{lead}{before}{open}{sibling}ENTRY{close}\n"),
                    empty,
                    filled,
                )
            },
        )
}

/// Flow collections holding single pairs, with and without `?`, a key or a value, whose later
/// lines are indented or, at the root, may start at the margin.
pub fn arb_flow_pairs() -> impl Strategy<Value = String> {
    let scalar = prop::sample::select(vec!["a", "b c", "'q'", "\"\"", "!t x", "&a é"]);
    let collection =
        scalar
            .clone()
            .prop_map(str::to_owned)
            .prop_recursive(3, 24, 4, move |node| {
                let key = prop::option::weighted(0.8, scalar.clone());
                let value = prop::option::weighted(0.7, node.clone());
                let pair = (key, any::<bool>(), prop::option::of(value)).prop_map(
                    |(key, explicit, value)| {
                        let question = if explicit { "? " } else { "" };
                        let value = match value {
                            Some(Some(value)) => format!(": {value}"),
                            Some(None) => ":".to_owned(),
                            None if explicit || key.is_some() => String::new(),
                            None => ":".to_owned(),
                        };
                        format!("{question}{}{value}", key.unwrap_or_default())
                    },
                );
                let entries = prop_oneof![
                    prop::collection::vec(prop_oneof![pair.clone(), node], 0..4)
                        .prop_map(|entries| ("[", entries, "]")),
                    prop::collection::vec(pair, 0..4)
                        .prop_map(|entries| ("{", entries, "}")),
                ];
                (
                    entries,
                    prop::sample::select(vec!["", " "]),
                    prop::sample::select(vec![",", ", ", ",\n  ", "\n  , "]),
                    prop::sample::select(vec!["", ",", "\n  ,", "\n  ,\n  "]),
                )
                    .prop_map(
                        |((open, entries, close), padding, comma, trailing)| {
                            let last = if entries.is_empty() { "" } else { trailing };
                            let entries = entries.join(comma);
                            format!("{open}{padding}{entries}{last}{padding}{close}")
                        },
                    )
            });
    prop_oneof![
        (
            prop::sample::select(vec!["", "- ", "k: "]),
            collection.clone()
        )
            .prop_map(|(lead, collection)| format!("{lead}{collection}\n")),
        collection.prop_map(|root| format!("{root}\n").replace("\n  ", "\n")),
    ]
}

/// Nested keys and entries whose last node may be absent, then a last line of spaces with
/// no line break.
pub fn arb_unterminated_spaces() -> impl Strategy<Value = String> {
    let lead = prop::collection::vec(prop::sample::select(vec!["- ", "? "]), 0..=3)
        .prop_map(|lead| lead.concat());
    let last = prop::sample::select(vec![
        "",
        "- a",
        "x",
        "x:",
        "x: y",
        ":",
        "[]",
        "'q'",
        "&a",
        "!t",
        "|\n     b",
        "# c",
        "x\n: y",
        "x\n:",
        "---",
        "x\n---\n?",
        "x\n...",
    ]);
    let gap = prop::sample::select(vec!["\n", "\n\n", "\n \n", "\n# c\n", "\r\n"]);
    (
        prop::option::of(Just("k: v\n")),
        lead,
        last,
        gap,
        1usize..=6,
    )
        .prop_map(|(before, lead, last, gap, spaces)| {
            let before = before.unwrap_or_default();
            format!("{before}{lead}{last}{gap}{}", " ".repeat(spaces))
        })
}

/// A comment between lines that `ryl format` moves.
pub fn arb_displaced_comment() -> impl Strategy<Value = String> {
    let content = || {
        prop::sample::select(vec![
            "-", ":", "?", "a", "- ? -", "? -", "|", "|+", "> \n   b", "---", "...",
            "[]", "x: y",
        ])
    };
    let item = || prop::sample::select(vec!["", "q", "[q]", "'s'"]);
    let indent = || (0usize..=4).prop_map(|width| " ".repeat(width));
    let comment = || prop::sample::select(vec!["#", "# c", "#c", "# c\n  # d"]);
    let below = prop_oneof![comment(), Just("")];
    let block = prop::collection::vec((indent(), content(), indent(), below), 1..=4)
        .prop_map(|lines| {
            lines
                .into_iter()
                .map(|(indent, content, gap, comment)| {
                    format!("{indent}{content}\n{gap}{comment}\n")
                })
                .collect::<String>()
        });
    let comma = prop::sample::select(vec!["", ",", ", ", ",    ", ",\t "]);
    let flow = (
        prop::sample::select(vec!["", "- ", "k: ", "- k:\n    "]),
        any::<bool>(),
        prop::collection::vec((indent(), item(), indent(), comma, comment()), 1..=3),
        indent(),
    )
        .prop_map(|(lead, mapping, lines, last)| {
            let (open, close) = if mapping { ('{', '}') } else { ('[', ']') };
            // The parser reports a missing value before or after a comment by its line.
            let key = if mapping { "k: " } else { "" };
            let body: String = lines
                .into_iter()
                .map(|(indent, item, gap, comma, comment)| {
                    let key = if item.is_empty() { "" } else { key };
                    format!("{indent}{key}{item}\n {gap}{comma}{comment}\n")
                })
                .collect();
            format!("{lead}{open}\n{body}{last} {close}\n")
        });
    let dash_mapping = (
        prop::sample::select(vec!["- ", "- - "]),
        prop::sample::select(vec!["", "&x ", "!!str ", "&x !!str "]),
        prop::sample::select(vec!["1", "[a, b]", "{a: b}"]),
        prop::sample::select(vec!["# note", "#note"]),
    )
        .prop_map(|(dash, property, value, comment)| {
            format!(
                "{dash}{property}key: {value} {comment}\n{}# next key\n{}next: 2\n",
                " ".repeat(dash.len()),
                " ".repeat(dash.len())
            )
        });
    prop_oneof![block, flow, dash_mapping]
}

pub fn arb_document_start_removal() -> impl Strategy<Value = String> {
    (
        prop::sample::select(vec![
            "---\nvalue\n",
            "---\n\nvalue\n",
            "--- |\n  value\n",
            "--- !tag value\n",
            "--- &a [value, *a]\n",
            "--- {k: value}\n",
            "--- # comment\na: value\n",
            "---\na: value\n---\nb: 2\n",
            "---\n---\na: value\n",
            "%YAML 1.2\n---\na: value\n",
            "...\n---\na: value\n",
        ]),
        "[a-zé]{1,8}",
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(shape, value, bom, crlf)| {
            let input = format!(
                "{}{}",
                if bom { "\u{feff}" } else { "" },
                shape.replace("value", &value)
            );
            if crlf {
                input.replace('\n', "\r\n")
            } else {
                input
            }
        })
}

pub fn arb_collection_layout() -> impl Strategy<Value = (String, String)> {
    (
        "[a-z]{1,4}",
        any::<bool>(),
        any::<bool>(),
        prop::sample::select(vec!["", "!tag ", "&a "]),
        0usize..9,
        any::<bool>(),
        prop::sample::select(vec!["preserve", "auto", "always", "never"]),
    )
        .prop_map(|(word, mapping, crlf, property, family, spread, expand)| {
            let value = if family == 0 { format!("\"a\n {word}\"") } else { word };
            let (kind, collection) = match (mapping, family == 6 && spread || family == 8) {
                (true, true) => ("mapping", format!("{{\n k: {value}\n }}")),
                (true, false) => ("mapping", format!("{{k: {value}}}")),
                (false, true) => ("sequence", format!("[\n {value}\n ]")),
                (false, false) => ("sequence", format!("[{value}]")),
            };
            let (outer, other) = if mapping {
                (format!("[{property}{collection}]"), "sequence")
            } else {
                (format!("{{a: {property}{collection}}}"), "mapping")
            };
            let (input, config) = match family {
                0 => (
                    format!("{property}{collection} # c\n"),
                    format!("[format]\n{kind}-expand='always'\n"),
                ),
                1 => (
                    format!("--- {property}{collection}\n"),
                    format!("[format]\ndocument-start='remove'\n{kind}-expand='always'\n"),
                ),
                2 => (
                    format!("-\n  {property}{collection}\n"),
                    format!(
                        "indent-width=1\nline-length={}\n[format]\n{kind}-style='flow'\n",
                        property.len() + collection.len() + 1,
                    ),
                ),
                3 => (
                    format!(": {property}{collection}\n"),
                    format!("indent-width=8\nline-length=10\n[format]\n{kind}-style='flow'\n{kind}-expand='always'\n"),
                ),
                4 => (
                    format!("# c\n{property}{collection}\n"),
                    format!("[format]\n{kind}-style='block'\n{kind}-expand='always'\n"),
                ),
                5 => (
                    format!("-\n  # c\n  {outer}\n"),
                    format!("line-length=8\n[format]\n{kind}-style='flow'\n{other}-style='block'\n"),
                ),
                6 => (
                    format!("{outer}\n"),
                    format!("indent-width=4\nline-length=6\n[format]\n{kind}-style='flow'\n{kind}-expand='{expand}'\n{other}-style='block'\n"),
                ),
                7 => (
                    format!("--- {property}{collection}\n"),
                    format!("[format]\n{kind}-expand='always'\n"),
                ),
                _ => (
                    format!("a: {property}{collection}\n"),
                    format!("indent-width=4\nline-length={}\n[format]\n{kind}-style='flow'\n", 3 + property.len() + value.len() + if mapping { 5 } else { 2 }),
                ),
            };
            let input = if crlf { input.replace('\n', "\r\n") } else { input };
            (input, config)
        })
}
