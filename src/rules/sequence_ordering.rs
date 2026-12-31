//! `sequence-ordering`: the sequences a config names must appear in text order, or in
//! order of one key's text. ryl-only (TOML-only): sequence order is data in YAML
//! (<https://yaml.org/spec/1.2.2/#3222-serialization-tree>), so no other sequence is ever
//! reported. `--fix` moves each entry with its comments, and every sequence it leaves
//! unsorted says why in its finding.

use std::cmp::Ordering;
use std::path::Path;

use ryl_yaml_parser::ScalarStyle;

use crate::config::YamlLintConfig;
use crate::directives::PerLineRuleApply;
use crate::rules::key_ordering::Comparator;
use crate::rules::support::entry_layout::{
    Collection, Entry, Layout, Mover, UNVERIFIED, Value,
};
use crate::rules::support::key_path::{self, Selector};
use crate::text_version::{Analysis, TextVersion};
use crate::yaml_dom::YamlOwned;

pub const ID: &str = "sequence-ordering";

#[derive(Clone)]
pub struct Config<'a> {
    protect_modelines: bool,
    comparator: Comparator,
    orders: Vec<SequenceOrder>,
    per_line: Vec<PerLineRuleApply<'a>>,
}

/// One `orders` entry: the sequences it selects and the key that sorts their mappings.
#[derive(Debug, Clone)]
pub(crate) struct SequenceOrder {
    path: Vec<Selector>,
    by: Option<String>,
}

impl SequenceOrder {
    /// # Panics
    ///
    /// Panics when `entry` is not a validated `orders` entry.
    pub(crate) fn new(entry: &YamlOwned) -> Self {
        let field = |name| entry.as_mapping_get(name).and_then(YamlOwned::as_str);
        Self {
            path: key_path::parse(field("path").expect("validated path"))
                .expect("validated path"),
            by: field("by").map(str::to_owned),
        }
    }
}

impl<'a> Config<'a> {
    #[must_use]
    pub fn resolve(cfg: &'a YamlLintConfig, path: &Path) -> Self {
        Self {
            protect_modelines: cfg.schema_directives(),
            comparator: Comparator::resolve(cfg),
            orders: cfg.sequence_orders_for(path),
            per_line: cfg.per_line_applies(path),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

#[must_use]
pub fn check(buffer: &str, cfg: &Config<'_>) -> Vec<Violation> {
    check_with_analysis(TextVersion::new(buffer).analysis(), cfg)
}

pub(crate) fn check_with_analysis(
    input: Analysis<'_>,
    cfg: &Config<'_>,
) -> Vec<Violation> {
    let (findings, _) = analyse(input, cfg);
    findings
        .into_iter()
        .flat_map(|finding| {
            let reason = finding.order.err().map_or_else(String::new, |reason| {
                format!("; not sorted automatically: {reason}")
            });
            finding.violations.into_iter().map(move |mut violation| {
                violation.message.push_str(&reason);
                violation
            })
        })
        .collect()
}

/// Sort every selected sequence that can move safely, or `None` when none can.
#[must_use]
pub fn fix(buffer: &str, cfg: &Config<'_>) -> Option<String> {
    fix_with_analysis(TextVersion::new(buffer).analysis(), cfg)
}

pub(crate) fn fix_with_analysis(
    input: Analysis<'_>,
    cfg: &Config<'_>,
) -> Option<String> {
    analyse(input, cfg).1
}

struct Finding {
    sequence: usize,
    violations: Vec<Violation>,
    /// The entry that sorts into each slot, or why the sequence stays as it is.
    order: Result<Vec<usize>, String>,
}

/// Every selected sequence out of order, and the text with the sortable ones sorted.
fn analyse(input: Analysis<'_>, cfg: &Config<'_>) -> (Vec<Finding>, Option<String>) {
    if cfg.orders.is_empty() {
        return (Vec::new(), None);
    }
    let Some(mover) = Mover::new(input, ID, &cfg.per_line, cfg.protect_modelines)
    else {
        return (Vec::new(), None);
    };
    let mut findings: Vec<Finding> = (0..mover.layout.collections.len())
        .filter_map(|sequence| finding(&mover, cfg, sequence))
        .collect();
    let sorts: Vec<(usize, Vec<usize>)> = findings
        .iter()
        .filter_map(|finding| {
            Some((finding.sequence, finding.order.as_ref().ok()?.clone()))
        })
        .collect();
    if sorts.is_empty() {
        return (findings, None);
    }
    let fixed = mover.apply(&sorts);
    // `Mover::apply` refuses any output that is not valid YAML.
    if fixed.is_none() && input.parsed().strict_error().is_none() {
        for finding in findings.iter_mut().filter(|finding| finding.order.is_ok()) {
            finding.order = Err(UNVERIFIED.to_owned());
        }
    }
    (findings, fixed)
}

fn finding(
    mover: &Mover<'_, '_>,
    cfg: &Config<'_>,
    sequence: usize,
) -> Option<Finding> {
    let layout = &mover.layout;
    let selected = &layout.collections[sequence];
    let entries = &selected.entries;
    if !selected.sequence || entries.len() < 2 {
        return None;
    }
    let order = cfg
        .orders
        .iter()
        .find(|order| key_path::matches(&order.path, &selected.path))?;
    let finding = |mut violations: Vec<Violation>, order| {
        violations.retain(|found| !mover.directives.is_disabled(ID, found.line));
        (!violations.is_empty()).then_some(Finding {
            sequence,
            violations,
            order,
        })
    };
    let violation = |entry: &Entry, message| Violation {
        line: entry.key_line + 1,
        column: entry.key_col + 1,
        message,
    };
    let mut texts = Vec::with_capacity(entries.len());
    for entry in entries {
        match sort_text(layout, entry, order.by.as_deref()) {
            Ok(text) => texts.push(text),
            Err(reason) => {
                let found =
                    violation(entry, "sequence entry cannot be compared".to_owned());
                return finding(vec![found], Err(reason));
            }
        }
    }
    let mut violations = Vec::new();
    let mut greatest = texts[0];
    for (entry, text) in entries.iter().zip(&texts) {
        if cfg.comparator.compare(greatest, text) == Ordering::Greater {
            let message = format!("wrong ordering of entry \"{text}\" in sequence");
            violations.push(violation(entry, message));
        } else {
            greatest = text;
        }
    }
    let mut sorted: Vec<usize> = (0..texts.len()).collect();
    sorted.sort_by(|&a, &b| cfg.comparator.compare(texts[a], texts[b]));
    let refusal = refuse(mover, selected, &sorted);
    finding(violations, refusal.map(|()| sorted).map_err(str::to_owned))
}

fn refuse(
    mover: &Mover<'_, '_>,
    sequence: &Collection,
    order: &[usize],
) -> Result<(), &'static str> {
    if let Some(reason) = sequence.shared {
        return Err(reason);
    }
    mover.movable(sequence)?;
    if sequence.entries.iter().any(|entry| entry.value_tagged) {
        return Err("an entry has a tag");
    }
    mover.keeps_meaning(&sequence.entries, order)
}

/// The text that sorts `entry`: its own, or that of the value under its `by` key.
fn sort_text<'l>(
    layout: &'l Layout<'_>,
    entry: &'l Entry,
    by: Option<&str>,
) -> Result<&'l str, String> {
    let Some(by) = by else {
        return match &entry.value {
            Value::Scalar(value) => Ok(value.written()),
            Value::Alias => Err("it is an alias".to_owned()),
            Value::Sequence => Err("it is a sequence".to_owned()),
            Value::Mapping(_) => {
                Err("it is a mapping, which needs `by` in the `orders` entry"
                    .to_owned())
            }
        };
    };
    let Value::Mapping(mapping) = entry.value else {
        return Err(format!("it is not a mapping with the key `{by}`"));
    };
    let fields = &layout.collections[mapping].entries;
    if fields.iter().any(|field| layout.has_alias_key(field)) {
        return Err("it has an alias as a key".to_owned());
    }
    let named = |field: &&Entry| {
        let key = field.key.as_ref();
        key.is_some_and(|key| key.written() == by)
    };
    let mut fields = fields.iter().filter(named);
    let Some(field) = fields.next() else {
        return Err(format!("it has no `{by}` key"));
    };
    if fields.next().is_some() {
        return Err(format!("it has more than one `{by}` key"));
    }
    let tagged = field.value_tagged || field.key.as_ref().is_some_and(|key| key.tagged);
    match &field.value {
        Value::Scalar(value)
            if !tagged
                && !matches!(
                    value.style,
                    ScalarStyle::Literal | ScalarStyle::Folded
                ) =>
        {
            Ok(value.written())
        }
        _ => Err(format!(
            "its `{by}` is not an untagged plain or quoted value"
        )),
    }
}
