//! Property test for `sequence-ordering`'s `--fix`: a model of the document renders both
//! the input and, with its selected arrays sorted by plain string comparison, the exact
//! text the fix must produce. An array the fix must decline is generated as fixed text
//! with the reason its finding has to carry.

use std::path::Path;
use std::sync::LazyLock;

use proptest::prelude::*;
use ryl::config::{Overrides, YamlLintConfig, discover_config};
use ryl::fix::apply_safe_fixes;
use ryl::rules::sequence_ordering::{self, Config};

use crate::property::{parses_strictly, reference::sorted_values};

static CONFIG: LazyLock<YamlLintConfig> = LazyLock::new(|| {
    let toml = "[[lint.rules.sequence-ordering.orders]]\npath = '$.words'\n\
                [[lint.rules.sequence-ordering.orders]]\npath = '$.users'\nby = 'id'\n\
                [[lint.rules.sequence-ordering.orders]]\npath = '$.users[*].tags'\n\
                [[lint.rules.sequence-ordering.orders]]\npath = '$.pairs'\nby = 'id'\n\
                [[lint.rules.sequence-ordering.orders]]\npath = '$.group.words'\n\
                [[lint.rules.sequence-ordering.orders]]\npath = \"$['~']\"\n";
    let overrides = Overrides {
        config_file: None,
        config_data: Some(toml.to_owned()),
    };
    discover_config(&[], &overrides)
        .expect("config loads")
        .config
});

/// Each value as `(lines, decoded text)`; later lines are relative to the dash.
const VALUES: &[(&[&str], &str)] = &[
    (&["a"], "a"),
    (&["'a'"], "a"),
    (&["\"\\x61\""], "a"),
    (&["B"], "B"),
    (&["é"], "é"),
    (&["9"], "9"),
    (&["10"], "10"),
    (&["~"], "~"),
    (&["null"], "null"),
    (&[""], ""),
    (&["b", "    c"], "b c"),
    (&["|", "    a", "    b"], "a\nb\n"),
    (&[">-", "    c"], "c"),
    (&["|"], ""),
];

/// Arrays the fix must leave alone, with the reason each finding must give.
const DECLINED: &[(&str, &str)] = &[
    ("words: [b, a]", "flow sequences are not sorted"),
    (
        "words: &w\n- b\n- a",
        "an alias can repeat the anchored node",
    ),
    ("words: !t\n- b\n- a", "tagged or part of a key"),
    ("words:\n- !t b\n- a", "an entry has a tag"),
    ("words:\n- b\n# loose\n\n- a", "attached to neither"),
    ("words:\n- |+\n  b\n\n- a", "keep-chomping"),
    (
        "words:\n- b # ryl disable-line\n- a",
        "suppression directive",
    ),
    ("words:\n- b\n#@ x\n- a", "ytt directive"),
    ("words:\n- a\n- [b]", "it is a sequence"),
    ("words:\n- a\n- b: 1", "it is a mapping"),
    ("words:\n- &x a\n- *x", "it is an alias"),
    ("words:\n- a\n- ? b", "it is a mapping"),
    ("words:\n- a\n- ?", "it is a mapping"),
    ("words:\n- b\n- |+", "keep-chomping"),
    (
        "pairs:\n- &k id: z\n  *k : 0\n- id: a",
        "it has an alias as a key",
    ),
    (
        "group: &g\n  words:\n  - b\n  - a",
        "an alias can repeat the anchored node",
    ),
];

/// Entries of the root mapping that no path selects, with keys that need `?` or an alias.
const UNSELECTED: &[&str] = &[
    "",
    "?",
    "? |",
    "? e\n:",
    "?\n:\n- b\n- a",
    "? |\n  t\n:\n- b\n- a",
    "&k k: 1\n*k : [b, a]",
];

#[derive(Debug, Clone)]
struct Item {
    lead: bool,
    dash: &'static str,
    value: (&'static [&'static str], &'static str),
    note: bool,
    trail: bool,
}

#[derive(Debug, Clone)]
struct User {
    lead: bool,
    id_first: bool,
    id: (&'static str, &'static str),
    shared: &'static str,
    tags: Array<Item>,
    /// Ends in a bare `:`, an absent key and value.
    colon: bool,
}

/// Entries in order, and whether a blank line follows each slot.
#[derive(Debug, Clone)]
struct Array<T> {
    entries: Vec<T>,
    gaps: Vec<bool>,
}

#[derive(Debug, Clone)]
enum Words {
    Items(Array<Item>),
    Declined((&'static str, &'static str)),
}

#[derive(Debug, Clone)]
struct Document {
    words: Words,
    users: Array<User>,
    other: Array<Item>,
    before: &'static str,
    after: &'static str,
    newline: &'static str,
}

fn arb_array<T: std::fmt::Debug + Clone>(
    entry: impl Strategy<Value = T>,
) -> impl Strategy<Value = Array<T>> {
    prop::collection::vec((entry, prop::bool::weighted(0.1)), 1..=4).prop_map(|slots| {
        let (entries, gaps) = slots.into_iter().unzip();
        Array { entries, gaps }
    })
}

fn arb_item() -> impl Strategy<Value = Item> {
    (
        prop::bool::weighted(0.2),
        prop::sample::select(&["- ", "-   "][..]),
        prop::sample::select(VALUES),
        prop::bool::weighted(0.2),
        prop::bool::weighted(0.2),
    )
        .prop_map(|(lead, dash, value, note, trail)| Item {
            lead,
            dash,
            value,
            note,
            trail: trail && value.0.len() == 1 && value.0 != ["|"],
        })
}

fn arb_user() -> impl Strategy<Value = User> {
    const IDS: &[(&str, &str)] =
        &[("a", "a"), ("'a'", "a"), ("10", "10"), ("9", "9"), ("", "")];
    (
        prop::bool::weighted(0.2),
        any::<bool>(),
        prop::sample::select(IDS),
        arb_array(arb_item()),
        prop::bool::weighted(0.2),
    )
        .prop_map(|(lead, id_first, id, mut tags, colon)| {
            // A blank line after a user's last line belongs to the slot of the user.
            tags.gaps.pop();
            tags.gaps.push(false);
            User {
                lead,
                id_first,
                id,
                shared: "0",
                tags,
                colon,
            }
        })
}

/// Users of whom the first, which sorts first, may anchor a value that others repeat.
fn arb_users() -> impl Strategy<Value = Array<User>> {
    (arb_array(arb_user()), any::<bool>()).prop_map(|(mut users, anchored)| {
        if anchored && let [first, others @ ..] = &mut users.entries[..] {
            first.id = ("", "");
            first.shared = "&v 0";
            for user in others {
                user.shared = "*v";
            }
        }
        users
    })
}

fn arb_document() -> impl Strategy<Value = Document> {
    (
        prop_oneof![
            4 => arb_array(arb_item()).prop_map(Words::Items),
            1 => prop::sample::select(DECLINED).prop_map(Words::Declined),
        ],
        arb_users(),
        arb_array(arb_item()),
        prop::sample::select(UNSELECTED),
        prop::sample::select(UNSELECTED),
        prop::sample::select(&["\n", "\r\n", "\r"][..]),
    )
        .prop_map(|(words, users, other, before, after, newline)| Document {
            words,
            users,
            other,
            before,
            after,
            newline,
        })
}

fn array_lines<T>(
    array: &Array<T>,
    indent: &str,
    entry: impl Fn(&T) -> Vec<String>,
) -> Vec<String> {
    let mut lines = Vec::new();
    for (value, gap) in array.entries.iter().zip(&array.gaps) {
        lines.extend(entry(value).iter().map(|line| format!("{indent}{line}")));
        lines.extend(gap.then(String::new));
    }
    lines
}

fn item_lines(item: &Item) -> Vec<String> {
    let mut value = item.value.0.iter();
    let first = value.next().expect("a value has a line");
    let mut lines = Vec::new();
    if item.lead {
        lines.push(format!("# about {first}"));
    }
    let note = if item.note && !first.starts_with('b') {
        "  # note"
    } else {
        ""
    };
    lines.push(format!("{}{first}{note}", item.dash));
    lines.extend(value.map(ToString::to_string));
    if item.trail {
        lines.push(format!("  # after {first}"));
    }
    lines
}

fn user_lines(user: &User) -> Vec<String> {
    let id = [
        format!("id: {}", user.id.0),
        format!("shared: {}", user.shared),
    ];
    let mut tags = vec!["tags:".to_owned()];
    tags.extend(array_lines(&user.tags, "", item_lines));
    let fields = if user.id_first {
        [&id[..], &tags].concat()
    } else {
        [&tags[..], &id].concat()
    };
    let mut lines: Vec<String> = Vec::new();
    if user.lead {
        lines.push(format!("# about {}", user.id.0));
    }
    for (index, field) in fields.iter().enumerate() {
        let prefix = match (index, field.is_empty()) {
            (0, _) => "- ",
            (_, true) => "",
            _ => "  ",
        };
        lines.push(format!("{prefix}{field}"));
    }
    lines.extend(user.colon.then(|| "  :".to_owned()));
    lines
}

impl Document {
    fn render(&self) -> String {
        let mut lines: Vec<String> = self.before.lines().map(str::to_owned).collect();
        match &self.words {
            Words::Declined((text, _)) => {
                lines.extend(text.split('\n').map(str::to_owned));
            }
            Words::Items(items) => {
                lines.push("words:".to_owned());
                lines.extend(array_lines(items, " ", item_lines));
            }
        }
        lines.push("users:".to_owned());
        lines.extend(array_lines(&self.users, "", user_lines));
        lines.push("other:".to_owned());
        lines.extend(array_lines(&self.other, "", item_lines));
        lines.extend(self.after.lines().map(str::to_owned));
        lines.push(String::new());
        lines.join(self.newline)
    }

    fn sorted(&self) -> Self {
        let mut sorted = self.clone();
        if let Words::Items(items) = &mut sorted.words {
            items.entries.sort_by_key(|item| item.value.1);
        }
        for user in &mut sorted.users.entries {
            user.tags.entries.sort_by_key(|item| item.value.1);
        }
        sorted.users.entries.sort_by_key(|user| user.id.1);
        sorted
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: crate::property::failure_persistence!("property_sequence_ordering_fix"),
        ..ProptestConfig::default()
    })]

    #[test]
    fn the_fix_produces_exactly_the_sorted_model(document in arb_document()) {
        let input = document.render();
        let expected = document.sorted().render();
        let path = Path::new("t.yaml");
        let rule = Config::resolve(&CONFIG, path);
        let declined = usize::from(matches!(document.words, Words::Declined(_)));

        let fixed = apply_safe_fixes(&input, &CONFIG, path, Path::new("."));
        prop_assert_eq!(&fixed, &expected, "input {:?}", input);
        prop_assert_eq!(
            sequence_ordering::check(&input, &rule).len() > declined,
            input != expected,
            "an unsorted array is reported exactly when the fix changes it; input {:?}", input
        );
        let left = sequence_ordering::check(&fixed, &rule);
        prop_assert_eq!(left.len(), declined, "findings after the fix; input {:?}", input);
        if let Words::Declined((_, reason)) = document.words {
            prop_assert!(left[0].message.contains(reason), "{:?} lacks {:?}", left, reason);
        }
    }

    #[test]
    fn spaces_or_tabs_beside_an_entry_never_change_a_value(
        document in arb_document(),
        blank in prop::sample::select(&[" ", "  ", "     ", "\t", "  \t"][..]),
    ) {
        let input = document
            .render()
            .split(document.newline)
            .map(|line| if line.is_empty() { blank } else { line })
            .map(|line| line.replace("# after", "\t# after"))
            .collect::<Vec<_>>()
            .join(document.newline);
        let words = format!("words:{}", document.newline);
        let input = input.replacen(&format!("{words} #"), &format!("{words}\t#"), 1);
        let path = Path::new("t.yaml");
        let fixed = apply_safe_fixes(&input, &CONFIG, path, Path::new("."));
        if fixed != input && let Some(values) = sorted_values(&input) {
            prop_assert_eq!(sorted_values(&fixed), Some(values), "input {:?}; fixed {:?}", input, fixed);
        }
        let rule = Config::resolve(&CONFIG, path);
        prop_assert!(
            !parses_strictly(&fixed) || sequence_ordering::check(&fixed, &rule)
                .iter()
                .all(|found| !found.message.contains("failed verification")),
            "the verification backstop fired; input {:?}", input
        );
    }
}
