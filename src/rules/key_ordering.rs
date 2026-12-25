//! `key-ordering`: mapping keys must appear in order (optionally locale-aware, with
//! an ignore list, or a configured list for selected mappings). Mirrors yamllint's
//! `key-ordering`. `--fix` moves each entry with its
//! comments, and leaves a mapping unsorted (reported by [`unfixed`]) wherever that could
//! misattach a comment or change the loaded data.

use std::borrow::Cow;
use std::cell::LazyCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;

use regex::Regex;
use ryl_yaml_parser::{Event, Span, SpannedEventReceiver};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use crate::config::YamlLintConfig;
use crate::directives::PerLineRuleApply;
use crate::rules::support::entry_layout::{
    Collection, Entry, Layout, Mover, UNVERIFIED,
};
use crate::rules::support::key_path::{self, Selector, Step};
use crate::rules::support::mapping_key_walker::Walker;
use crate::text_version::{Analysis, TextVersion};
use crate::yaml_dom::{Scalar, YamlOwned};

pub const ID: &str = "key-ordering";

#[derive(Debug, Clone)]
pub struct Config {
    protect_modelines: bool,
    ignored: Vec<Regex>,
    comparator: Comparator,
    orders: Vec<KeyOrder>,
}

/// One `orders` entry: the mappings it selects and the rank of each listed key.
#[derive(Debug, Clone)]
pub(crate) struct KeyOrder {
    path: Vec<Selector>,
    ranks: HashMap<String, usize>,
    keep_unlisted: bool,
}

impl KeyOrder {
    /// # Panics
    ///
    /// Panics when `entry` is not a validated `orders` entry.
    pub(crate) fn new(entry: &YamlOwned) -> Self {
        let field = |name| entry.as_mapping_get(name);
        let path = field("path").and_then(YamlOwned::as_str);
        let keys = field("keys").and_then(YamlOwned::as_sequence);
        Self {
            path: key_path::parse(path.expect("validated path"))
                .expect("validated path"),
            ranks: (keys.expect("validated keys").iter())
                .filter_map(YamlOwned::as_str)
                .enumerate()
                .map(|(rank, key)| (key.to_owned(), rank))
                .collect(),
            keep_unlisted: field("unlisted").and_then(YamlOwned::as_str)
                == Some("keep"),
        }
    }
}

impl Config {
    #[must_use]
    /// Resolve the rule configuration from the parsed yamllint config.
    ///
    /// # Panics
    ///
    /// Panics when `ignored-keys` contains non-string entries or invalid regexes.
    pub fn resolve(cfg: &YamlLintConfig, path: &Path) -> Self {
        let mut ignored: Vec<Regex> = Vec::new();
        if let Some(node) = cfg.rule_option(ID, "ignored-keys")
            && let crate::yaml_dom::YamlOwned::Sequence(seq) = node
        {
            for entry in seq {
                let pattern = entry
                    .as_str()
                    .expect("key-ordering ignored-keys should be strings");
                ignored.push(
                    crate::user_regex::compile(pattern)
                        .expect("key-ordering ignored-keys regex"),
                );
            }
        }

        Self {
            protect_modelines: cfg.schema_directives(),
            ignored,
            comparator: Comparator::resolve(cfg),
            orders: cfg.key_orders_for(path),
        }
    }

    fn order(&self, path: &[Step]) -> Order<'_> {
        let list = self
            .orders
            .iter()
            .find(|o| key_path::matches(&o.path, path));
        Order { config: self, list }
    }
}

/// How one mapping's keys sort: listed keys first, in list order, then the rest.
#[derive(Clone, Copy)]
struct Order<'a> {
    config: &'a Config,
    list: Option<&'a KeyOrder>,
}

impl Order<'_> {
    /// Whether `key` sorts at all; any other key keeps its slot.
    fn ranks(self, key: &str) -> bool {
        !self.config.ignored.iter().any(|re| re.is_match(key))
            && self
                .list
                .is_none_or(|list| !list.keep_unlisted || list.ranks.contains_key(key))
    }

    fn compare(self, left: &str, right: &str) -> Ordering {
        let rank = |key| {
            self.list
                .map_or(0, |list| list.ranks.get(key).copied().unwrap_or(usize::MAX))
        };
        rank(left)
            .cmp(&rank(right))
            .then_with(|| self.config.comparator.compare(left, right))
    }

    fn in_order(self, previous: Option<&str>, current: &str) -> bool {
        previous.is_none_or(|prev| self.compare(prev, current) != Ordering::Greater)
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Comparator {
    Codepoint,
    Locale,
}

impl Comparator {
    pub(crate) fn resolve(cfg: &YamlLintConfig) -> Self {
        cfg.locale().map_or(Self::Codepoint, Self::with_locale)
    }

    fn with_locale(locale: &str) -> Self {
        let base = if let Some((head, _)) = locale.split_once(['.', '@']) {
            head
        } else {
            locale
        };
        if base.eq_ignore_ascii_case("C") || base.eq_ignore_ascii_case("POSIX") {
            Self::Codepoint
        } else {
            Self::Locale
        }
    }

    pub(crate) fn compare(&self, left: &str, right: &str) -> Ordering {
        match self {
            Self::Codepoint => left.cmp(right),
            Self::Locale => {
                normalize_for_locale(left).cmp(&normalize_for_locale(right))
            }
        }
    }
}

fn normalize_for_locale(value: &str) -> String {
    let decomposed: String = value.nfkd().filter(|c| !is_combining_mark(*c)).collect();
    decomposed.to_lowercase()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

#[must_use]
pub fn check(buffer: &str, cfg: &Config) -> Vec<Violation> {
    check_with_analysis(TextVersion::new(buffer).analysis(), cfg)
}

pub(crate) fn check_with_analysis(input: Analysis<'_>, cfg: &Config) -> Vec<Violation> {
    let mut receiver = KeyOrderingReceiver::new(cfg);
    let layout = LazyCell::new(|| Layout::with_analysis(input));
    let mut previous = Span::default();
    for (event, span) in input.event_iter() {
        if matches!(event, Event::Comment(..)) {
            continue;
        }
        let found = receiver.violations.len();
        receiver.on_event(event, span);
        if span.is_empty()
            && let Some(violation) = receiver.violations.get_mut(found)
            && let Some(layout) = layout.as_ref()
        {
            (violation.line, violation.column) = layout.key_position(previous, span);
        }
        previous = span;
    }
    receiver.violations
}

struct KeyOrderingReceiver<'cfg> {
    state: KeyOrderingState<'cfg>,
    violations: Vec<Violation>,
}

impl<'cfg> KeyOrderingReceiver<'cfg> {
    #[allow(clippy::missing_const_for_fn)]
    fn new(cfg: &'cfg Config) -> Self {
        Self {
            state: KeyOrderingState::new(cfg),
            violations: Vec::new(),
        }
    }
}

impl SpannedEventReceiver<'_> for KeyOrderingReceiver<'_> {
    fn on_event(&mut self, event: Event<'_>, span: Span) {
        match event {
            Event::StreamStart => self.state.reset_stream(),
            Event::DocumentStart(..) => self.state.document_start(),
            Event::DocumentEnd => self.state.document_end(),
            Event::SequenceStart(_, _, _) => self.state.enter_sequence(),
            Event::SequenceEnd | Event::MappingEnd => self.state.exit_container(),
            Event::MappingStart(_, _, _) => self.state.enter_mapping(),
            Event::Scalar(value, _, _, _) => {
                self.state
                    .handle_scalar(value.as_ref(), span, &mut self.violations);
            }
            Event::Alias(_) => {
                self.state.step();
                self.state.skip_node();
            }
            _ => {}
        }
    }
}

struct KeyOrderingState<'cfg> {
    config: &'cfg Config,
    walker: Walker<MappingState<'cfg>, Vec<Step>>,
}

impl<'cfg> KeyOrderingState<'cfg> {
    const fn new(config: &'cfg Config) -> Self {
        Self {
            config,
            walker: Walker::new(),
        }
    }

    fn reset_stream(&mut self) {
        self.walker.reset();
    }

    fn document_start(&mut self) {
        self.walker.reset();
    }

    fn document_end(&mut self) {
        self.walker.reset();
    }

    fn enter_mapping(&mut self) {
        let path = self.child_path();
        let state = MappingState {
            keys: Vec::new(),
            order: self.config.order(&path),
            key: None,
        };
        self.walker.enter_mapping(state, path);
    }

    fn enter_sequence(&mut self) {
        let path = self.child_path();
        self.walker.enter_sequence(path);
    }

    /// The step to the node about to begin; a key forgets the previous key's text.
    fn step(&mut self) -> Step {
        let expects_key = self.walker.expects_key();
        match self.walker.current_mapping_mut() {
            Some(state) if expects_key => {
                state.key = None;
                Step::Opaque
            }
            Some(state) => state.key.take().map_or(Step::Opaque, Step::Key),
            None => Step::Item,
        }
    }

    fn child_path(&mut self) -> Vec<Step> {
        let step = self.step();
        self.walker
            .current_metadata_mut()
            .map_or_else(Vec::new, |path| [path.as_slice(), &[step]].concat())
    }

    fn skip_node(&mut self) {
        self.walker.skip_node();
    }

    fn exit_container(&mut self) {
        self.walker.exit_container();
    }

    fn handle_scalar(
        &mut self,
        value: &str,
        span: Span,
        diagnostics: &mut Vec<Violation>,
    ) {
        let context = self.walker.begin_node();
        let state = self.walker.current_mapping_mut();
        let Some(state) = state.filter(|_| context.key_root()) else {
            self.walker.finish_node(context);
            return;
        };
        let absent = value == "~" && span.is_empty();
        state.key = Some(if absent { "" } else { value }.to_owned());
        if !state.order.ranks(value) {
            self.walker.finish_node(context);
            return;
        }
        let keys = &mut state.keys;
        if state.order.in_order(keys.last().map(String::as_str), value) {
            keys.push(value.to_owned());
        } else {
            diagnostics.push(Violation {
                line: span.start.line(),
                column: span.start.col() + 1,
                message: format!("wrong ordering of key \"{value}\" in mapping"),
            });
        }
        self.walker.finish_node(context);
    }
}

struct MappingState<'cfg> {
    keys: Vec<String>,
    order: Order<'cfg>,
    key: Option<String>,
}

/// Sort every out-of-order block mapping that can move safely, or `None` when none can.
#[must_use]
pub fn fix(
    buffer: &str,
    cfg: &Config,
    per_line: &[PerLineRuleApply<'_>],
) -> Option<String> {
    fix_with_analysis(TextVersion::new(buffer).analysis(), cfg, per_line)
}

pub(crate) fn fix_with_analysis(
    input: Analysis<'_>,
    cfg: &Config,
    per_line: &[PerLineRuleApply<'_>],
) -> Option<String> {
    let mover = Mover::new(input, ID, per_line, cfg.protect_modelines)?;
    let sorts: Vec<(usize, Vec<usize>)> = plans(&mover, cfg)
        .into_iter()
        .filter_map(|plan| Some((plan.mapping, plan.order.ok()?)))
        .collect();
    if sorts.is_empty() {
        return None;
    }
    mover.apply(&sorts)
}

/// Each mapping with a reported `key-ordering` violation that [`fix`] leaves unsorted,
/// at its first such violation, with the reason as the message.
#[must_use]
pub fn unfixed(
    buffer: &str,
    cfg: &Config,
    per_line: &[PerLineRuleApply<'_>],
) -> Vec<Violation> {
    unfixed_with_analysis(TextVersion::new(buffer).analysis(), cfg, per_line)
}

pub(crate) fn unfixed_with_analysis(
    input: Analysis<'_>,
    cfg: &Config,
    per_line: &[PerLineRuleApply<'_>],
) -> Vec<Violation> {
    let Some(mover) = Mover::new(input, ID, per_line, cfg.protect_modelines) else {
        return Vec::new();
    };
    plans(&mover, cfg)
        .into_iter()
        .map(|plan| Violation {
            line: plan.line,
            column: plan.column,
            message: plan.order.err().unwrap_or(UNVERIFIED).to_owned(),
        })
        .collect()
}

struct Plan {
    mapping: usize,
    line: usize,
    column: usize,
    order: Result<Vec<usize>, &'static str>,
}

fn plans(mover: &Mover<'_, '_>, cfg: &Config) -> Vec<Plan> {
    let mut plans = Vec::new();
    for (index, mapping) in mover.layout.collections.iter().enumerate() {
        if mapping.sequence {
            continue;
        }
        let order = cfg.order(&mapping.path);
        let mut previous: Option<&str> = None;
        let mut first = None;
        for entry in &mapping.entries {
            let Some(key) = entry.key.as_ref().filter(|key| order.ranks(&key.text))
            else {
                continue;
            };
            if order.in_order(previous, &key.text) {
                previous = Some(&key.text);
            } else {
                let (line, column) = mover.layout.reported_at(entry);
                if !mover.directives.is_disabled(ID, line) {
                    first = Some((line, column));
                    break;
                }
            }
        }
        if let Some((line, column)) = first {
            plans.push(Plan {
                mapping: index,
                line,
                column,
                order: sort(mover, mapping, order),
            });
        }
    }
    plans
}

fn sort(
    mover: &Mover<'_, '_>,
    mapping: &Collection,
    rank: Order<'_>,
) -> Result<Vec<usize>, &'static str> {
    mover.movable(mapping)?;
    let order = sorted(&mapping.entries, rank);
    mover.keeps_meaning(&mapping.entries, &order)?;
    keeps_last_key(&mapping.entries, &order)?;
    Ok(order)
}

/// `order[slot]` is the entry that sorts into `slot`; keys that do not rank keep theirs.
fn sorted(entries: &[Entry], order: Order<'_>) -> Vec<usize> {
    let key = |index: usize| {
        entries[index]
            .key
            .as_ref()
            .map_or("", |key| key.text.as_str())
    };
    let mut moving: Vec<usize> = (0..entries.len())
        .filter(|&i| order.ranks(key(i)))
        .collect();
    moving.sort_by(|&a, &b| order.compare(key(a), key(b)));
    let mut moving = moving.into_iter();
    Vec::from_fn(entries.len(), |slot| {
        if order.ranks(key(slot)) {
            moving.next().unwrap_or(slot)
        } else {
            slot
        }
    })
}

/// Keys that load as one key must keep their order, since the last one wins.
fn keeps_last_key(entries: &[Entry], order: &[usize]) -> Result<(), &'static str> {
    let mut latest: HashMap<Scalar<'_>, usize> = HashMap::new();
    for &index in order {
        let identity = entries[index].key.as_ref().and_then(|key| {
            Scalar::resolve_scalar(Cow::Borrowed(&key.text), key.style, None)
        });
        if let Some(identity) = identity
            && latest
                .insert(identity, index)
                .is_some_and(|before| before > index)
        {
            return Err("two differently spelled keys load as the same key");
        }
    }
    Ok(())
}
