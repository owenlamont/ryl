//! `empty-values`: flag an empty value in a block mapping, flow mapping, or block
//! sequence (a `key:` with nothing after it). Mirrors yamllint's `empty-values`. The
//! ryl-only, TOML-only `forbid-empty-keys` option (default off) also flags an entry with
//! no key (`: value`). No safe `--fix`: the rule exists to make the author choose between
//! `~`, `null`, or restructuring, so auto-inserting a literal would contradict its purpose.

use ryl_yaml_parser::{Event, ScalarStyle, Span, SpannedEventReceiver, StructureStyle};

use crate::config::YamlLintConfig;
use crate::rules::support::mapping_key_walker::Walker;
use crate::rules::support::punctuation::templates;
use crate::rules::support::span_utils::marker_byte_offset;
use crate::text_version::lexical::Kind;

pub const ID: &str = "empty-values";

const BLOCK_MAPPING_MESSAGE: &str = "empty value in block mapping";
const FLOW_MAPPING_MESSAGE: &str = "empty value in flow mapping";
const BLOCK_SEQUENCE_MESSAGE: &str = "empty value in block sequence";
const KEY_MESSAGE: &str = "empty key in mapping";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "independent rule options")]
pub struct Config {
    forbid_block_mappings: bool,
    forbid_flow_mappings: bool,
    forbid_block_sequences: bool,
    forbid_empty_keys: bool,
}

impl Config {
    #[must_use]
    pub fn resolve(cfg: &YamlLintConfig) -> Self {
        Self {
            forbid_block_mappings: cfg.rule_option_bool(
                ID,
                "forbid-in-block-mappings",
                true,
            ),
            forbid_flow_mappings: cfg.rule_option_bool(
                ID,
                "forbid-in-flow-mappings",
                true,
            ),
            forbid_block_sequences: cfg.rule_option_bool(
                ID,
                "forbid-in-block-sequences",
                true,
            ),
            forbid_empty_keys: cfg.rule_option_bool(ID, "forbid-empty-keys", false),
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
pub fn check(buffer: &str, cfg: &Config) -> Vec<Violation> {
    check_with_analysis(
        crate::text_version::TextVersion::new(buffer).analysis(),
        *cfg,
    )
}

pub(crate) fn check_with_analysis(
    input: crate::text_version::Analysis<'_>,
    cfg: Config,
) -> Vec<Violation> {
    let mut receiver = EmptyValuesReceiver::new(&cfg, input);
    for (event, span) in input.event_iter() {
        receiver.on_event(event, span);
    }
    // A tagged/anchored empty value (e.g. `a: !!str`) is an implicit scalar
    // that the parser positions at a virtual spot which can fall past the document;
    // keep the report on a real position.
    let mut diagnostics = receiver.diagnostics;
    let mut measured = (0, 0);
    for violation in &mut diagnostics {
        violation.line = violation.line.min(input.line_count());
        if measured.0 != violation.line {
            let line = input.line_content(violation.line - 1);
            measured = (violation.line, line.chars().count() + 1);
        }
        violation.column = violation.column.min(measured.1);
    }
    if !receiver.empty_keys.is_empty() {
        diagnostics.extend(empty_key_violations(input, receiver.empty_keys));
    }
    diagnostics
}

/// Reports each empty key at its own `?`, tag or anchor, one of which can only lie between
/// the event before the key and the key itself, or else at its `:`, where the parser puts it.
fn empty_key_violations(
    input: crate::text_version::Analysis<'_>,
    empty_keys: Vec<(Span, Span)>,
) -> impl Iterator<Item = Violation> {
    let mut openers = input
        .tokens()
        .iter(input.text())
        .filter(|(span, kind)| match kind {
            Kind::Key => !span.is_empty(),
            kind => matches!(kind, Kind::Tag | Kind::Anchor),
        })
        .map(|(span, _)| span.start)
        .peekable();
    empty_keys.into_iter().map(move |(previous, key)| {
        while openers
            .next_if(|opener| opener.index() < previous.start.index())
            .is_some()
        {}
        let start = openers
            .next_if(|opener| opener.index() <= key.start.index())
            .unwrap_or(key.start);
        Violation {
            line: start.line(),
            column: start.col() + 1,
            message: KEY_MESSAGE.to_string(),
        }
    })
}

struct EmptyValuesReceiver<'cfg> {
    config: &'cfg Config,
    input: crate::text_version::Analysis<'cfg>,
    templates: std::cell::OnceCell<Vec<std::ops::Range<usize>>>,
    walker: Walker<(), StructureStyle>,
    diagnostics: Vec<Violation>,
    previous: Span,
    /// The spans of the event before each empty key and of the key.
    empty_keys: Vec<(Span, Span)>,
    /// The collections open inside an unquoted `{{ … }}` template, its own included.
    template_depth: usize,
}

impl<'cfg> EmptyValuesReceiver<'cfg> {
    fn new(config: &'cfg Config, input: crate::text_version::Analysis<'cfg>) -> Self {
        Self {
            config,
            input,
            templates: std::cell::OnceCell::new(),
            walker: Walker::new(),
            diagnostics: Vec::new(),
            previous: Span::default(),
            empty_keys: Vec::new(),
            template_depth: 0,
        }
    }

    fn opens_template(&self, start: usize) -> bool {
        self.input.text()[start..].starts_with("{{")
            && self
                .templates
                .get_or_init(|| templates(self.input))
                .binary_search_by_key(&start, |template| template.start)
                .is_ok()
    }

    fn handle_scalar(&mut self, scalar: ScalarStyle, span: Span) {
        let key = self.walker.node().key_root();
        if scalar != ScalarStyle::Plain || !span.is_empty() {
            return;
        }
        if key {
            if self.config.forbid_empty_keys {
                self.empty_keys.push((self.previous, span));
            }
            return;
        }
        if self.template_depth > 0 {
            return;
        }
        let mapping = self.walker.current_mapping_mut().is_some();
        let Some(&mut style) = self.walker.current_metadata_mut() else {
            return;
        };
        let (forbidden, message) = match (mapping, style) {
            (true, StructureStyle::Block) => {
                (self.config.forbid_block_mappings, BLOCK_MAPPING_MESSAGE)
            }
            (true, StructureStyle::Flow) => {
                (self.config.forbid_flow_mappings, FLOW_MAPPING_MESSAGE)
            }
            (false, StructureStyle::Block) => {
                (self.config.forbid_block_sequences, BLOCK_SEQUENCE_MESSAGE)
            }
            (false, StructureStyle::Flow) => return,
        };
        if forbidden {
            self.diagnostics.push(Violation {
                line: span.start.line(),
                column: span.start.col() + 1 + usize::from(mapping),
                message: message.to_owned(),
            });
        }
    }
}

impl SpannedEventReceiver<'_> for EmptyValuesReceiver<'_> {
    fn on_event(&mut self, event: Event<'_>, span: Span) {
        match event {
            Event::MappingStart(style, _, _) => {
                // Implicit mappings in flow sequences keep the legacy block-mapping diagnostic.
                let style = if style == StructureStyle::Flow && span.is_empty() {
                    StructureStyle::Block
                } else {
                    style
                };
                let start = marker_byte_offset(span.start).get();
                if self.template_depth > 0
                    || style == StructureStyle::Flow && self.opens_template(start)
                {
                    self.template_depth += 1;
                }
                self.walker.enter_mapping((), style);
            }
            Event::SequenceStart(style, _, _) => {
                if self.template_depth > 0 {
                    self.template_depth += 1;
                }
                self.walker.enter_sequence(style);
            }
            Event::MappingEnd | Event::SequenceEnd => {
                self.template_depth = self.template_depth.saturating_sub(1);
                self.walker.exit_container();
            }
            Event::Scalar(_, style, _, _) => {
                self.handle_scalar(style, span);
            }
            Event::Alias(_) => {
                self.walker.node();
            }
            Event::StreamStart
            | Event::DocumentStart(..)
            | Event::DocumentEnd
            | Event::StreamEnd => {}
            _ => return,
        }
        self.previous = span;
    }
}
