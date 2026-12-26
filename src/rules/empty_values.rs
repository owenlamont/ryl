//! `empty-values`: flag an empty value in a block mapping, flow mapping, or block
//! sequence (a `key:` with nothing after it). Mirrors yamllint's `empty-values`. The
//! ryl-only, TOML-only `forbid-empty-keys` option (default off) also flags an entry with
//! no key (`: value`). No safe `--fix`: the rule exists to make the author choose between
//! `~`, `null`, or restructuring, so auto-inserting a literal would contradict its purpose.

use ryl_yaml_parser::{Event, ScalarStyle, Span, SpannedEventReceiver, StructureStyle};

use crate::config::YamlLintConfig;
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
    let mut receiver = EmptyValuesReceiver::new(&cfg);
    for (event, span) in input.event_iter() {
        receiver.on_event(event, span);
    }
    // A tagged/anchored empty value (e.g. `a: !!str`) is an implicit scalar
    // that the parser positions at a virtual spot which can fall past the document;
    // keep the report on a real position.
    let mut diagnostics = receiver.diagnostics;
    for violation in &mut diagnostics {
        violation.line = violation.line.min(input.line_count());
        let max_column = input.line_content(violation.line - 1).chars().count() + 1;
        violation.column = violation.column.min(max_column);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NodeContext {
    mapping: Option<(StructureStyle, NodePosition)>,
    in_block_sequence: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NodePosition {
    Key,
    Value,
}

struct EmptyValuesReceiver<'cfg> {
    config: &'cfg Config,
    containers: Vec<ContainerState>,
    diagnostics: Vec<Violation>,
    previous: Span,
    /// The spans of the event before each empty key and of the key.
    empty_keys: Vec<(Span, Span)>,
}

impl<'cfg> EmptyValuesReceiver<'cfg> {
    fn new(config: &'cfg Config) -> Self {
        Self {
            config,
            containers: Vec::new(),
            diagnostics: Vec::new(),
            previous: Span::default(),
            empty_keys: Vec::new(),
        }
    }

    fn reset(&mut self) {
        self.containers.clear();
    }

    fn begin_node(&mut self) -> NodeContext {
        let mapping = if let Some(ContainerState::Mapping { style, expect_key }) =
            self.containers.last_mut()
        {
            if *expect_key {
                *expect_key = false;
                Some((*style, NodePosition::Key))
            } else {
                *expect_key = true;
                Some((*style, NodePosition::Value))
            }
        } else {
            None
        };

        let in_block_sequence = matches!(
            self.containers.last(),
            Some(ContainerState::Sequence {
                style: StructureStyle::Block,
            })
        );

        NodeContext {
            mapping,
            in_block_sequence,
        }
    }

    fn pop_container(&mut self) {
        let _ = self.containers.pop();
    }

    fn handle_scalar(&mut self, style: ScalarStyle, span: Span, ctx: NodeContext) {
        if span.is_empty() {
            if let Some((style, NodePosition::Value)) = ctx.mapping {
                match style {
                    StructureStyle::Block if self.config.forbid_block_mappings => {
                        self.record(span, BLOCK_MAPPING_MESSAGE);
                    }
                    StructureStyle::Flow if self.config.forbid_flow_mappings => {
                        self.record(span, FLOW_MAPPING_MESSAGE);
                    }
                    _ => {}
                }
                return;
            }

            if ctx.mapping.is_some()
                && style == ScalarStyle::Plain
                && self.config.forbid_empty_keys
            {
                self.empty_keys.push((self.previous, span));
            }

            if ctx.in_block_sequence && self.config.forbid_block_sequences {
                self.record(span, BLOCK_SEQUENCE_MESSAGE);
            }
        }
    }

    fn record(&mut self, span: Span, message: &str) {
        let line = span.start.line();
        let column =
            if let Some(ContainerState::Mapping { .. }) = self.containers.last() {
                span.start.col() + 2
            } else {
                span.start.col() + 1
            };
        self.diagnostics.push(Violation {
            line,
            column,
            message: message.to_string(),
        });
    }
}

enum ContainerState {
    Mapping {
        style: StructureStyle,
        expect_key: bool,
    },
    Sequence {
        style: StructureStyle,
    },
}

impl SpannedEventReceiver<'_> for EmptyValuesReceiver<'_> {
    fn on_event(&mut self, event: Event<'_>, span: Span) {
        match event {
            Event::StreamStart
            | Event::DocumentStart(..)
            | Event::StreamEnd
            | Event::DocumentEnd => {
                self.reset();
            }
            Event::MappingStart(style, _, _) => {
                self.begin_node();
                // Implicit mappings in flow sequences keep the legacy block-mapping diagnostic.
                let style = if style == StructureStyle::Flow && span.is_empty() {
                    StructureStyle::Block
                } else {
                    style
                };
                self.containers.push(ContainerState::Mapping {
                    style,
                    expect_key: true,
                });
            }
            Event::SequenceStart(style, _, _) => {
                self.begin_node();
                self.containers.push(ContainerState::Sequence { style });
            }
            Event::MappingEnd | Event::SequenceEnd => {
                self.pop_container();
            }
            Event::Scalar(_, style, _, _) => {
                let ctx = self.begin_node();
                self.handle_scalar(style, span, ctx);
            }
            Event::Alias(_) => {
                self.begin_node();
            }
            _ => return,
        }
        self.previous = span;
    }
}
