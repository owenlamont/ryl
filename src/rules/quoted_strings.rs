//! `quoted-strings`: enforce a scalar quoting policy: quote type (single/double/any),
//! when quotes are required versus redundant, and extra allow/require patterns. Mirrors
//! yamllint's `quoted-strings`. Safe `--fix` adds or normalises quoting only where the
//! rewrite provably preserves the scalar's value.

use std::collections::HashMap;

mod input;
pub(crate) mod protection;
mod spelling;
mod target;
use crate::text_version::model::{Role, Scalar as ScalarModel};
pub(crate) use spelling::{
    LayoutStyle, Restyled, Retained, Spelling, StyleCursor, Styles,
};
use target::Verdict;

use std::sync::Arc;

use regex::Regex;
use ryl_yaml_parser::{Event, Parser, ScalarStyle, Span, StructureStyle};

use crate::config::TargetVersion;
use crate::config::YamlLintConfig;
use crate::rules::support::collection_style::RetainedContext;
use crate::rules::support::mapping_key_walker::Walker;
use crate::rules::support::span_utils::{
    BytePos, apply_replacements, marker_byte_offset,
};
use crate::rules::support::yaml_version::{Readers, event_version};
use crate::rules::{colons, indentation};
use crate::user_regex::compile_option;

pub const ID: &str = "quoted-strings";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuoteType {
    Any,
    Single,
    Double,
    Consistent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteStyle {
    Single,
    Double,
}

fn quote_style(style: ScalarStyle) -> Option<QuoteStyle> {
    match style {
        ScalarStyle::SingleQuoted => Some(QuoteStyle::Single),
        ScalarStyle::DoubleQuoted => Some(QuoteStyle::Double),
        ScalarStyle::Plain | ScalarStyle::Literal | ScalarStyle::Folded => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequiredMode {
    Always,
    Never,
    OnlyWhenNeeded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuoteRetention {
    Needed,
    Existing,
}

#[derive(Debug, Clone)]
struct Requirements {
    required: RequiredMode,
    extra_required: Arc<[Regex]>,
    extra_required_flow: Arc<[Regex]>,
    extra_allowed: Arc<[Regex]>,
    check_keys: bool,
}

#[derive(Debug, Clone)]
pub struct Config {
    quote_type: QuoteType,
    quote_type_label: &'static str,
    required: RequiredMode,
    allow_quoted_quotes: bool,
    allow_double_quotes_for_escaping: bool,
    avoid_escapes: Option<QuoteStyle>,
    retention: QuoteRetention,
    pub check_keys: bool,
    target: TargetVersion,
    requirements: Requirements,
}

impl Config {
    /// Resolve the rule configuration from the parsed yamllint configuration.
    ///
    /// # Panics
    ///
    /// Panics when option types are invalid. Configuration parsing validates
    /// options before resolution, so this only occurs when constructing configs
    /// manually in tests.
    #[must_use]
    pub fn resolve(cfg: &YamlLintConfig) -> Self {
        let (quote_type, quote_type_label) = match cfg.rule_option_str(ID, "quote-type")
        {
            Some("single") => (QuoteType::Single, "single"),
            Some("double") => (QuoteType::Double, "double"),
            Some("consistent") => (QuoteType::Consistent, "consistent"),
            _ => (QuoteType::Any, "any"),
        };

        let required =
            cfg.rule_option(ID, "required")
                .map_or(RequiredMode::Always, |node| {
                    if node.as_bool() == Some(false) {
                        RequiredMode::Never
                    } else if node.as_str() == Some("only-when-needed") {
                        RequiredMode::OnlyWhenNeeded
                    } else {
                        RequiredMode::Always
                    }
                });

        let allow_quoted_quotes = cfg
            .rule_option(ID, "allow-quoted-quotes")
            .and_then(crate::yaml_dom::YamlOwned::as_bool)
            .unwrap_or(false);

        let allow_double_quotes_for_escaping = cfg
            .rule_option(ID, "allow-double-quotes-for-escaping")
            .and_then(crate::yaml_dom::YamlOwned::as_bool)
            .unwrap_or(false);

        let check_keys = cfg
            .rule_option(ID, "check-keys")
            .and_then(crate::yaml_dom::YamlOwned::as_bool)
            .unwrap_or(false);

        Self {
            quote_type,
            quote_type_label,
            required,
            allow_quoted_quotes,
            allow_double_quotes_for_escaping,
            avoid_escapes: None,
            retention: QuoteRetention::Needed,
            check_keys,
            target: cfg.target_version(),
            requirements: Requirements {
                required,
                extra_required: compile_option(cfg, ID, "extra-required"),
                extra_required_flow: compile_option(cfg, ID, "extra-required-flow"),
                extra_allowed: compile_option(cfg, ID, "extra-allowed"),
                check_keys,
            },
        }
    }

    pub(crate) fn fixes_require_diagnostics(&self) -> bool {
        self.required == RequiredMode::Always
    }

    #[must_use]
    pub fn with_allow_double_quotes_for_escaping(mut self, value: bool) -> Self {
        self.allow_double_quotes_for_escaping = value;
        self
    }

    /// Quotes only where `required = "only-when-needed"` lint needs them, in whichever
    /// quotes avoid an escape, else in `style`; keys included.
    #[must_use]
    pub fn ladder(style: QuoteStyle, target: TargetVersion) -> Self {
        let (quote_type, quote_type_label) = match style {
            QuoteStyle::Single => (QuoteType::Single, "single"),
            QuoteStyle::Double => (QuoteType::Double, "double"),
        };
        Self {
            quote_type,
            quote_type_label,
            required: RequiredMode::OnlyWhenNeeded,
            allow_quoted_quotes: false,
            allow_double_quotes_for_escaping: true,
            avoid_escapes: Some(style),
            retention: QuoteRetention::Needed,
            check_keys: true,
            target,
            requirements: Requirements {
                required: RequiredMode::OnlyWhenNeeded,
                extra_required: Arc::default(),
                extra_required_flow: Arc::default(),
                extra_allowed: Arc::default(),
                check_keys: true,
            },
        }
    }

    pub(crate) const fn with_keep_quotes(mut self, keep: bool) -> Self {
        self.retention = if keep {
            QuoteRetention::Existing
        } else {
            QuoteRetention::Needed
        };
        self
    }

    pub(crate) fn with_requirements(mut self, cfg: &YamlLintConfig) -> Self {
        if cfg.rule_level(ID).is_some() {
            self.requirements = cfg.resolved(ID, Self::resolve).requirements.clone();
        }
        self
    }

    pub(crate) fn has_flow_requirements(&self) -> bool {
        !self.requirements.extra_required_flow.is_empty()
    }
}

impl Requirements {
    fn requires_in_flow(&self, value: &str, context: RetainedContext) -> bool {
        context.in_flow() && matches_any(&self.extra_required_flow, value)
    }

    fn matches_pattern(&self, value: &str) -> bool {
        matches_any(&self.extra_required, value)
            || matches_any(&self.extra_required_flow, value)
    }

    fn requires(&self, model: &ScalarModel<'_>, context: RetainedContext) -> bool {
        self.covers(model)
            && (self.required == RequiredMode::Always
                || matches_any(&self.extra_required, model.value()))
            || self.requires_in_flow(model.value(), context)
    }

    fn allows(&self, model: &ScalarModel<'_>) -> bool {
        self.covers(model) && matches_any(&self.extra_allowed, model.value())
    }

    fn covers(&self, model: &ScalarModel<'_>) -> bool {
        !model.is_key() || self.check_keys
    }

    fn may_quote_plain(&self, context: RetainedContext) -> bool {
        self.required == RequiredMode::Always
            || !self.extra_required.is_empty()
            || context.in_flow() && !self.extra_required_flow.is_empty()
    }
}

fn matches_any(patterns: &[Regex], value: &str) -> bool {
    patterns.iter().any(|pattern| pattern.is_match(value))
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
        cfg,
    )
}

pub(crate) fn check_with_analysis(
    input: crate::text_version::Analysis<'_>,
    cfg: &Config,
) -> Vec<Violation> {
    if cfg.required == RequiredMode::Never
        && cfg.quote_type == QuoteType::Any
        && cfg.requirements.extra_required.is_empty()
        && !input.parsed().has_flow_collections
    {
        return Vec::new();
    }
    let mut walk = Walk::new(cfg);
    let mut consistent = None;
    let mut cache = HashMap::new();
    let mut violations = Vec::new();
    for (event, span) in input.event_iter() {
        let Some((model, style)) = walk.scalar(&event) else {
            continue;
        };
        let context = walk.context();
        if target::skip_scalar(cfg, style, &model, context) {
            continue;
        }
        let verdict = target::Candidate {
            config: cfg,
            model: &model,
            initial: target::Initial::new(source(input.text(), &span), style),
            placement: target::Placement {
                context,
                column: indentation::RetainedColumn::from_marker(span.start),
                colon: colons::context(
                    input.text(),
                    span.end.byte_offset(),
                    None,
                    None,
                ),
            },
            consistent: &mut consistent,
            cache: &mut cache,
        }
        .verdict();
        let node = if model.is_key() { "key" } else { "value" };
        let quotes = cfg.quote_type_label;
        let message = match verdict {
            None | Some(Verdict::Allowed) => continue,
            Some(Verdict::Redundant) => {
                format!("string {node} is redundantly quoted with {quotes} quotes")
            }
            Some(Verdict::Unquoted) if cfg.required != RequiredMode::Always => {
                format!("string {node} is not quoted")
            }
            Some(Verdict::Unquoted | Verdict::WrongQuotes) => {
                format!("string {node} is not quoted with {quotes} quotes")
            }
        };
        violations.push(Violation {
            line: span.start.line(),
            column: span.start.col() + 1,
            message,
        });
    }
    violations
}

/// Follows a file's events, turning each scalar into what the rule asks about it.
struct Walk<'cfg> {
    config: &'cfg Config,
    walker: Walker<(), RetainedContext>,
    readers: Readers,
}

impl<'cfg> Walk<'cfg> {
    fn new(config: &'cfg Config) -> Self {
        Self {
            config,
            walker: Walker::new(),
            readers: Readers::of(None, config.target),
        }
    }

    /// Advances past `event`; every event must come through here.
    fn scalar<'e>(
        &mut self,
        event: &'e Event<'_>,
    ) -> Option<(ScalarModel<'e>, ScalarStyle)> {
        match event {
            Event::DocumentStart(_, version) => {
                self.readers =
                    Readers::of(version.map(event_version), self.config.target);
            }
            Event::SequenceStart(style, _, _) => self
                .walker
                .enter_sequence(RetainedContext::from_style(*style)),
            Event::MappingStart(style, _, _) => self
                .walker
                .enter_mapping((), RetainedContext::from_style(*style)),
            Event::SequenceEnd | Event::MappingEnd => self.walker.exit_container(),
            Event::Scalar(value, style, _, tag) => {
                let role = if self.walker.node().active() {
                    Role::Key
                } else {
                    Role::Value
                };
                let model = ScalarModel::new(value, tag.as_deref(), role, self.readers);
                return Some((model, *style));
            }
            Event::Alias(_) => {
                self.walker.node();
            }
            _ => {}
        }
        None
    }

    fn context(&self) -> RetainedContext {
        RetainedContext::enclosing(&self.walker)
    }
}

fn plain_scalar_equivalent(value: &str) -> bool {
    let snippet = ["key: ", value, "\n"].concat();
    let mut scalars = 0;
    let mut equivalent = false;
    for item in Parser::new_from_str(&snippet) {
        let Ok((event, _)) = item else {
            return false;
        };
        if let Event::Scalar(text, style, _, _) = event {
            scalars += 1;
            if scalars == 2 {
                equivalent = style == ScalarStyle::Plain && text == value;
            }
        }
    }
    equivalent
}

fn contains_plain_indicator_token(value: &str) -> bool {
    value.split_whitespace().any(|token| {
        matches!(token, "!" | "&" | "*" | "|" | ">" | "?" | "@" | "%" | "`")
    })
}

fn contains_non_printable(value: &str) -> bool {
    !value.chars().all(ryl_yaml_parser::input::is_printable)
}

fn source<'a>(buffer: &'a str, span: &Span) -> &'a str {
    span.slice(buffer).expect("the parser tracks byte offsets")
}

type Replacement = (BytePos, BytePos, Spelling);

#[must_use]
pub fn fix(buffer: &str, cfg: &Config) -> Option<String> {
    let text = crate::text_version::TextVersion::new(buffer);
    let mut cache = HashMap::new();
    let mut fixer = Fixer::new(cfg, text.analysis(), &mut cache);
    fixer.settle = false;
    let replacements = fixer.run();
    (!replacements.is_empty()).then(|| {
        apply_replacements(
            buffer,
            replacements
                .into_iter()
                .map(|(start, end, spelling)| (start, end, spelling.into_text()))
                .collect(),
        )
    })
}

pub(crate) trait ConvertedLayout {
    fn forms(&self) -> &crate::rules::support::collection_style::Forms;
    fn generated_key(&self, end: usize) -> bool;
    fn column(&self, start: usize) -> usize;
}

pub(crate) fn retained_flow_scalars(
    input: crate::text_version::Analysis<'_>,
    cfg: &Config,
) -> Vec<usize> {
    let mut walk = Walk::new(cfg);
    let mut retained = Vec::new();
    let block = RetainedContext::from_style(StructureStyle::Block);
    for (event, span) in input.event_iter() {
        if let Some((model, style)) = walk.scalar(&event)
            && style == ScalarStyle::Plain
            && walk.context().in_flow()
            && cfg.requirements.matches_pattern(model.value())
            && cfg.requirements.requires(&model, block)
            && !target::skip_scalar(cfg, style, &model, block)
        {
            retained.push(marker_byte_offset(span.start).get());
        }
    }
    retained
}

pub(crate) struct FlowSpellings {
    pub(crate) edits: Vec<crate::format::layout::PlanEdit>,
    pub(crate) styles: Styles,
}

impl FlowSpellings {
    pub(crate) fn new(replacements: Vec<Replacement>) -> Self {
        Self {
            styles: Styles::selected(&replacements),
            edits: replacements
                .into_iter()
                .map(|(start, end, spelling)| {
                    let text = spelling.into_text();
                    let chars = text.chars().count();
                    (
                        start,
                        end,
                        crate::format::layout::Replacement::Text { text, chars },
                    )
                })
                .collect(),
        }
    }
}

pub(crate) fn format_replacements<'a>(
    input: crate::text_version::Analysis<'a>,
    cfg: &'a Config,
    cache: &'a mut HashMap<String, bool>,
    format: bool,
    spaced_colon: &'a colons::Guarantees<'a>,
    frame: Option<&'a dyn ConvertedLayout>,
) -> (Vec<Replacement>, bool) {
    let mut fixer = Fixer::new(cfg, input, cache);
    fixer.spaced_colon = Some(spaced_colon);
    fixer.frame = frame;
    let mut replacements = fixer.run();
    let refusals = if format {
        input::constrain_keys(input, &mut replacements)
    } else {
        Vec::new()
    };
    (replacements, !refusals.is_empty())
}

pub(crate) fn format_refusals(
    input: crate::text_version::Analysis<'_>,
    cfg: &Config,
) -> Vec<Violation> {
    let mut replacements = Fixer::new(cfg, input, &mut HashMap::new()).run();
    let directives =
        crate::directives::Directives::scoped(input, crate::directives::Scope::Format);
    input::constrain_keys(input, &mut replacements)
        .into_iter()
        .filter(|violation| !directives.is_disabled(ID, violation.line))
        .collect()
}

/// The quotes `quote-type = "consistent"` settles a file on: its first covered quoted scalar's.
fn first_quotes(
    input: crate::text_version::Analysis<'_>,
    cfg: &Config,
) -> Option<QuoteStyle> {
    if cfg.quote_type != QuoteType::Consistent {
        return None;
    }
    let mut walk = Walk::new(cfg);
    input.event_iter().find_map(|(event, span)| {
        let (model, style) = walk.scalar(&event)?;
        if target::skip_scalar(cfg, style, &model, walk.context()) {
            return None;
        }
        let initial = target::Initial::new(source(input.text(), &span), style);
        initial.quotes().filter(|_| !initial.escape_exempt(cfg))
    })
}

struct Fixer<'a> {
    config: &'a Config,
    input: crate::text_version::Analysis<'a>,
    spaced_colon: Option<&'a colons::Guarantees<'a>>,
    frame: Option<&'a dyn ConvertedLayout>,
    settle: bool,
    walk: Walk<'a>,
    consistent: Option<QuoteStyle>,
    cache: &'a mut HashMap<String, bool>,
}

impl<'a> Fixer<'a> {
    fn new(
        config: &'a Config,
        input: crate::text_version::Analysis<'a>,
        cache: &'a mut HashMap<String, bool>,
    ) -> Self {
        Self {
            config,
            input,
            spaced_colon: None,
            frame: None,
            settle: true,
            walk: Walk::new(config),
            consistent: first_quotes(input, config),
            cache,
        }
    }

    fn run(mut self) -> Vec<Replacement> {
        let events = self.input.event_iter();
        let Some(frame) = self.frame else {
            return events
                .filter_map(|(event, span)| self.fix(&event, &span, None))
                .collect();
        };
        let mut written = Walk::new(self.config);
        events
            .zip(frame.forms().events(self.input))
            .filter_map(|((original, _), (event, span))| {
                written.scalar(&original);
                self.fix(&event, &span, Some(written.context()))
            })
            .collect()
    }

    /// `written` is the scalar's context in the source, where a conversion changes it.
    fn fix(
        &mut self,
        event: &Event<'_>,
        span: &Span,
        written: Option<RetainedContext>,
    ) -> Option<Replacement> {
        let (model, style) = self.walk.scalar(event)?;
        let context = self.walk.context();
        // Compatibility quoting can change an already-plain flow scalar's legacy-reader value.
        let legacy_flow = style == ScalarStyle::Plain
            && written.unwrap_or(context).in_flow()
            && self.config.requirements.matches_pattern(model.value());
        if legacy_flow || target::skip_scalar(self.config, style, &model, context) {
            return None;
        }
        let placement = self.placement(&model, span, context);
        let spelling = target::Candidate {
            config: self.config,
            model: &model,
            initial: target::Initial::new(source(self.input.text(), span), style),
            placement,
            consistent: &mut self.consistent,
            cache: self.cache,
        }
        .spelling()?;
        let settled = self
            .settle
            .then(|| self.refix(&model, &spelling, placement))
            .flatten();
        Some((
            marker_byte_offset(span.start),
            marker_byte_offset(span.end),
            settled.unwrap_or(spelling),
        ))
    }

    /// What a second pass would make of `spelling`, so that one pass reaches it.
    fn refix(
        &mut self,
        model: &ScalarModel<'_>,
        spelling: &Spelling,
        placement: target::Placement,
    ) -> Option<Spelling> {
        if spelling.style() == ScalarStyle::Plain {
            return None;
        }
        let follower = if placement.colon.adjacent() { ":x" } else { "" };
        target::Candidate {
            config: self.config,
            model,
            initial: target::Initial::new(spelling.as_str(), spelling.style()),
            placement: target::Placement {
                colon: colons::context(follower, Some(0), Some(0), None),
                ..placement
            },
            consistent: &mut None,
            cache: self.cache,
        }
        .spelling()
    }

    fn placement(
        &self,
        model: &ScalarModel<'_>,
        span: &Span,
        context: RetainedContext,
    ) -> target::Placement {
        let end = marker_byte_offset(span.end).get();
        let column = self
            .frame
            .filter(|_| target::marker_needs_column(model.value()))
            .map_or(span.start.col(), |frame| {
                frame.column(marker_byte_offset(span.start).get())
            });
        let colon = if model.is_key()
            && self.frame.is_some_and(|frame| frame.generated_key(end))
        {
            colons::generated_key_context()
        } else {
            colons::context(
                self.input.text(),
                Some(end),
                model.is_key().then_some(end),
                self.spaced_colon,
            )
        };
        target::Placement {
            context,
            column: indentation::RetainedColumn::from_position(column),
            colon,
        }
    }
}

fn value_needs_double_quotes_for_content(value: &str) -> bool {
    value.contains('\n') || value.contains('\r') || contains_non_printable(value)
}

const DOUBLE_QUOTE_ESCAPES: &[(char, &str)] = &[
    ('\\', "\\\\"),
    ('"', "\\\""),
    ('\0', "\\0"),
    ('\u{7}', "\\a"),
    ('\u{8}', "\\b"),
    ('\t', "\\t"),
    ('\n', "\\n"),
    ('\u{b}', "\\v"),
    ('\u{c}', "\\f"),
    ('\r', "\\r"),
    ('\u{1b}', "\\e"),
];

fn quote_value(value: &str, style: QuoteStyle) -> String {
    if style == QuoteStyle::Single {
        return format!("'{}'", value.replace('\'', "''"));
    }
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for ch in value.chars() {
        match DOUBLE_QUOTE_ESCAPES.iter().find(|(plain, _)| *plain == ch) {
            Some((_, escape)) => quoted.push_str(escape),
            None => quoted.push(ch),
        }
    }
    quoted.push('"');
    quoted
}
