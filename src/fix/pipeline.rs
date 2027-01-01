use std::borrow::Cow;
use std::path::Path;

use ryl_yaml_parser::{ErrorKind, Event, ScalarStyle, Span};

use crate::config::YamlLintConfig;
use crate::directives::{Directives, PerLineRuleApply};
use crate::fix::events::representation_matches;
use crate::fix::{
    FIX_PIPELINE_MAX_PASSES, RULE_FIX_MAX_ITERATIONS, SAFE_FIX_RULE_IDS,
    UNSAFE_FIX_RULE_IDS,
};
use crate::lint::{self, LintProblem};
use crate::rules::support::collection_style;
use crate::rules::support::line_syntax::first_line_break;
use crate::rules::support::span_utils::marker_byte_offset;
use crate::rules::{
    braces, brackets, colons, commas, comments, comments_indentation, document_end,
    document_start, empty_lines, hyphens, indentation, key_ordering, line_length,
    new_line_at_end_of_file, new_lines, octal_values, quoted_strings,
    schema_dependent_values, sequence_ordering, trailing_spaces, truthy,
    yaml_directive,
};
use crate::text_version::lexical::Kind;
use crate::text_version::{Analysis, TextVersion};

#[must_use]
pub fn apply_safe_fixes(
    input: &str,
    cfg: &YamlLintConfig,
    path: &Path,
    base_dir: &Path,
) -> String {
    apply_safe_fixes_filtered(input, cfg, path, base_dir, &[])
}

/// Apply safe fixes, skipping any rule whose id is in `skip` (the markdown write-back path
/// passes [`suppressed_rules`](super::suppressed_rules)).
#[must_use]
pub fn apply_safe_fixes_filtered(
    input: &str,
    cfg: &YamlLintConfig,
    path: &Path,
    base_dir: &Path,
    skip: &[&str],
) -> String {
    fix_version(
        input,
        TextVersion::new(input),
        (cfg, path, base_dir),
        skip,
        None,
    )
    .0
    .into_text()
}

pub(super) fn fix_version<'a>(
    input: &'a str,
    source: TextVersion<'a>,
    (cfg, path, base_dir): (&YamlLintConfig, &Path, &Path),
    skip: &[&str],
    initial: Option<Vec<&'static str>>,
) -> (TextVersion<'a>, Option<Vec<LintProblem>>) {
    let passes = Passes::lint(cfg, path, base_dir, skip);
    let mut initial = initial.map(|rules| (source.analysis().epoch(), rules));
    let mut latest = None;
    let mut candidates = |input: Analysis<'_>| {
        let mut rules = Vec::new();
        if let Some((epoch, supplied)) = initial.take()
            && std::rc::Rc::ptr_eq(&epoch, &input.epoch())
        {
            rules = supplied;
        } else {
            let problems =
                lint::lint_with_analysis(input, path, cfg, base_dir, Some(&mut rules))
                    .expect("fix candidates are collected from strictly valid YAML");
            latest = Some((input.epoch(), problems));
        }
        rules.retain(|rule| {
            !skip.contains(rule)
                && rule_enabled(rule, cfg, path, base_dir)
                && SAFE_FIX_RULE_IDS
                    .iter()
                    .chain(&UNSAFE_FIX_RULE_IDS)
                    .any(|id| id == rule)
        });
        rules
    };
    let output = rewrite(
        input,
        source,
        &passes,
        &mut PassTracking {
            reindented: None,
            strict_input: None,
            unprobed: false,
            candidates: Some(&mut candidates),
        },
    );
    let problems = latest
        .filter(|(epoch, _)| std::rc::Rc::ptr_eq(epoch, &output.analysis().epoch()))
        .map(|(_, problems)| problems);
    (output, problems)
}

/// The text `apply_safe_fixes` runs its fixers on: `input` where it is strictly valid,
/// else its indentation repair, or `None` where no repair makes it valid.
#[doc(hidden)]
#[must_use]
pub fn safe_fix_start(
    input: &str,
    cfg: &YamlLintConfig,
    path: &Path,
    base_dir: &Path,
) -> Option<String> {
    let source = TextVersion::new(input);
    if lint::parse_error_from_result(input, source.analysis().parsed().strict_error())
        .is_none()
    {
        return Some(input.to_owned());
    }
    repair(source.analysis(), &Passes::lint(cfg, path, base_dir, &[]))
        .map(TextVersion::into_text)
}

/// Whether `--fix` can repair `input`'s indentation.
pub(crate) fn fix_repairs(
    input: Analysis<'_>,
    cfg: &YamlLintConfig,
    path: &Path,
    base_dir: &Path,
) -> bool {
    repair(input, &Passes::lint(cfg, path, base_dir, &[])).is_some()
}

/// Whether `ryl format` can repair `input`'s indentation.
pub(crate) fn format_repairs(input: Analysis<'_>, cfg: &YamlLintConfig) -> bool {
    repair(input, &Passes::format(cfg, input.text(), &[])).is_some()
}

/// `input` (whose analysis is `source`) rewritten by `passes`.
pub(crate) fn rewrite<'a>(
    input: &'a str,
    source: TextVersion<'a>,
    passes: &Passes,
    tracking: &mut PassTracking<'_>,
) -> TextVersion<'a> {
    use crate::format::layout::Fallback;
    if crate::directives::disables_file(input) {
        return TextVersion::new(input);
    }
    let Some(mut current) = fix_start(source, passes, tracking) else {
        return TextVersion::new(input);
    };
    for _ in 0..FIX_PIPELINE_MAX_PASSES {
        let candidates = tracking
            .candidates
            .as_mut()
            .map_or_else(Vec::new, |check| check(current.analysis()));
        let epoch = current.analysis().epoch();
        tracking.unprobed = true;
        let (mut output, ambiguous) =
            if passes.layout_needed(current.analysis(), &candidates) {
                match crate::format::layout::format(&mut current, passes, tracking) {
                    Ok(output) => (output, false),
                    Err(Fallback::Unsafe(refusal)) => {
                        crate::format::layout::stats::Recording::fallback(refusal);
                        let refusal = refusal.moved(current.analysis().text(), input);
                        return TextVersion::refused(input, refusal);
                    }
                    Err(reason) => {
                        let ambiguous = matches!(reason, Fallback::Ambiguous);
                        debug_assert!(ambiguous, "{reason:?} dropped a plan");
                        (current, true)
                    }
                }
            } else {
                let ambiguous = ambiguous(current.analysis());
                (current, ambiguous)
            };
        let applicable = |input: Analysis<'_>, rule| {
            !std::rc::Rc::ptr_eq(&epoch, &input.epoch())
                || passes.preserve_events
                || candidates.contains(&rule)
        };
        let mut changed = false;
        for (rule, enabled, fix) in passes.scalar_fixes() {
            if enabled
                && (!ambiguous
                    || [key_ordering::ID, sequence_ordering::ID].contains(&rule))
                && applicable(output.analysis(), rule)
            {
                changed |=
                    fix_rule(&mut output, rule, passes, |input| fix(input, passes));
            }
        }
        current = output;
        if !changed {
            break;
        }
    }
    current
}

fn fix_start<'a>(
    mut source: TextVersion<'a>,
    passes: &Passes<'_>,
    tracking: &mut PassTracking<'_>,
) -> Option<TextVersion<'a>> {
    let strict = tracking.strict_input.unwrap_or_else(|| {
        lint::parse_error_from_result(
            source.analysis().text(),
            source.analysis().parsed().strict_error(),
        )
        .is_none()
    });
    if strict {
        source.mark_strict_valid();
        Some(source)
    } else {
        repair(source.analysis(), passes)
    }
}

pub(crate) fn ambiguous(input: Analysis<'_>) -> bool {
    crate::rules::block_scalar_chomping::ambiguous_blank_body_line_with_analysis(input)
        .is_some()
}

fn fix_rule(
    content: &mut TextVersion<'_>,
    rule: &'static str,
    passes: &Passes,
    mut fix: impl FnMut(Analysis<'_>) -> Option<String>,
) -> bool {
    let guarded = passes
        .per_line
        .iter()
        .any(|entry| entry.rules.is_none_or(|ids| ids.contains(&rule)))
        || Directives::parse_per_line_with_analysis(
            content.analysis(),
            &passes.per_line,
        )
        .disables_any(rule);
    let mut changed = false;
    for _ in 0..RULE_FIX_MAX_ITERATIONS {
        let text = content.analysis().text();
        let Some(mut next) = fix(content.analysis()) else {
            break;
        };
        if guarded {
            next = Directives::parse_per_line_with_analysis(
                content.analysis(),
                &passes.per_line,
            )
            .reconcile(rule, text, &next);
        }
        if next == text {
            break;
        }
        *content = TextVersion::new(next);
        changed = true;
    }
    changed
}

/// The line ending the final-newline fix appends.
#[derive(Clone)]
pub(crate) enum NewlinePolicy {
    Configured(String),
    /// Reuse the first line's ending so a `\r`-delimited file's appended final newline
    /// stays `\r` rather than falling back to LF.
    FirstBreak,
}

impl NewlinePolicy {
    pub(crate) fn newline<'a>(&'a self, content: &'a str) -> &'a str {
        match self {
            Self::Configured(newline) => newline,
            Self::FirstBreak => first_line_break(content).map_or("\n", |(_, nl)| nl),
        }
    }
}

/// Each fixer's resolved target, `None` (or `false`) where it does not run.
#[derive(Clone)]
pub(crate) struct Passes<'a> {
    pub(crate) preserve_events: bool,
    pub(crate) directive_scope: crate::directives::Scope,
    pub(crate) new_lines: Option<new_lines::Config>,
    pub(crate) comments: Option<comments::Config>,
    pub(crate) indentation: Option<indentation::Config>,
    pub(crate) repair_indentation: Option<indentation::Config>,
    pub(crate) comments_indentation: Option<comments_indentation::Config>,
    pub(crate) commas: Option<commas::Config>,
    pub(crate) braces: Option<braces::Config>,
    pub(crate) brackets: Option<brackets::Config>,
    pub(crate) colons: Option<colons::Config>,
    pub(crate) hyphens: Option<hyphens::Config>,
    pub(crate) property_order: Option<crate::config_schema::PropertyOrderTarget>,
    pub(crate) final_newline: Option<NewlinePolicy>,
    pub(crate) quoted_strings: Option<quoted_strings::Config>,
    pub(crate) trailing_spaces: bool,
    pub(crate) document_start: Option<document_start::Config>,
    pub(crate) document_end: Option<document_end::Config>,
    pub(crate) empty_lines: Option<empty_lines::Config>,
    pub(crate) truthy: Option<truthy::Config>,
    pub(crate) octal_values: Option<octal_values::Config>,
    pub(crate) schema_dependent_values: Option<schema_dependent_values::Config>,
    pub(crate) key_ordering: Option<key_ordering::Config>,
    pub(crate) sequence_ordering: Option<sequence_ordering::Config<'a>>,
    pub(crate) yaml_directive: Option<yaml_directive::Config>,
    pub(crate) line_length: Option<line_length::Fold>,
    pub(crate) prose: Vec<std::sync::Arc<crate::format::expression::Preference>>,
    pub(crate) collection_style: Option<collection_style::Config>,
    /// Config `per-line-ignores` for this file; re-applied on each guarded re-parse since a
    /// structural fixer can shift which line a regex matches.
    pub(crate) per_line: Vec<PerLineRuleApply<'a>>,
}

type ScalarFix = fn(Analysis<'_>, &Passes<'_>) -> Option<String>;

impl<'a> Passes<'a> {
    fn scalar_fixes(&self) -> [(&'static str, bool, ScalarFix); 6] {
        macro_rules! entry {
            ($rule:ident, |$passes:ident| $cfg:expr $(, $lines:expr)?) => {
                ($rule::ID, self.$rule.is_some(), |input, $passes| {
                    $rule::fix_with_analysis(input, $cfg $(, $lines)?)
                })
            };
        }
        [
            entry!(truthy, |p| p.truthy.as_ref()?),
            entry!(octal_values, |p| p.octal_values.as_ref()?),
            entry!(schema_dependent_values, |p| p
                .schema_dependent_values
                .as_ref()?),
            entry!(key_ordering, |p| p.key_ordering.as_ref()?, &p.per_line),
            entry!(sequence_ordering, |p| p.sequence_ordering.as_ref()?),
            entry!(yaml_directive, |p| p.yaml_directive?, &p.per_line),
        ]
    }

    fn layout_needed(&self, input: Analysis<'_>, candidates: &[&str]) -> bool {
        self.preserve_events
            || input.text().contains('\u{feff}')
            || input.parsed().has_block_scalars()
            || self.new_lines.is_some_and(|cfg| {
                let newline =
                    new_lines::expected_newline(cfg, new_lines::platform_newline());
                input.lines().any(|(_, _, ending)| {
                    !ending.is_empty() && ending != newline.as_ref()
                })
            })
            || self.comments_indentation.is_some()
                && input
                    .event_values()
                    .any(|event| matches!(event, Event::Comment(..)))
            || self.quoted_strings.as_ref().is_some_and(|cfg| {
                input.parsed().scalars().any(|(style, span)| {
                    span.start.line() != span.end.line()
                        || style != ryl_yaml_parser::ScalarStyle::Plain
                            && !cfg.fixes_require_diagnostics()
                })
            })
            || candidates
                .iter()
                .any(|rule| !self.scalar_fixes().iter().any(|(id, _, _)| id == rule))
    }

    /// The safe fixes `cfg` enables for `path`.
    fn lint(
        cfg: &'a YamlLintConfig,
        path: &Path,
        base_dir: &Path,
        skip: &[&str],
    ) -> Self {
        let on =
            |rule| !skip.contains(&rule) && rule_enabled(rule, cfg, path, base_dir);
        // Unlike the fixers, the ending ignores `fixable`: an unfixable `new-lines` still
        // dictates the appended newline.
        let newline = if cfg.rule_level(new_lines::ID).is_some()
            && !cfg.is_rule_ignored(new_lines::ID, path, base_dir)
        {
            NewlinePolicy::Configured(
                new_lines::expected_newline(
                    new_lines::Config::resolve(cfg),
                    new_lines::platform_newline(),
                )
                .into_owned(),
            )
        } else {
            NewlinePolicy::FirstBreak
        };
        Self {
            preserve_events: false,
            directive_scope: crate::directives::Scope::Lint,
            new_lines: on(new_lines::ID).then(|| new_lines::Config::resolve(cfg)),
            comments: on(comments::ID).then(|| comments::Config::resolve(cfg)),
            indentation: None,
            repair_indentation: (!skip.contains(&indentation::ID)
                && cfg
                    .fix()
                    .fixable
                    .contains(&crate::config::FixableRuleSelector::All)
                && !cfg.is_rule_ignored(indentation::ID, path, base_dir))
            .then(|| {
                crate::format::indentation_target(cfg, crate::format::indent_width(cfg))
            }),
            comments_indentation: on(comments_indentation::ID)
                .then(|| comments_indentation::Config::resolve(cfg)),
            commas: on(commas::ID).then(|| commas::Config::resolve(cfg)),
            braces: on(braces::ID).then(|| braces::Config::resolve(cfg)),
            brackets: on(brackets::ID).then(|| brackets::Config::resolve(cfg)),
            colons: on(colons::ID).then(|| colons::Config::resolve(cfg)),
            hyphens: on(hyphens::ID).then(|| hyphens::Config::resolve(cfg)),
            property_order: None,
            final_newline: on(new_line_at_end_of_file::ID).then_some(newline),
            quoted_strings: on(quoted_strings::ID).then(|| {
                cfg.resolved(quoted_strings::ID, quoted_strings::Config::resolve)
                    .clone()
            }),
            trailing_spaces: on(trailing_spaces::ID),
            document_start: on(document_start::ID)
                .then(|| document_start::Config::resolve(cfg)),
            document_end: on(document_end::ID)
                .then(|| document_end::Config::resolve(cfg)),
            empty_lines: on(empty_lines::ID).then(|| empty_lines::Config::resolve(cfg)),
            truthy: on(truthy::ID).then(|| truthy::Config::resolve(cfg)),
            octal_values: (on(octal_values::ID)
                && cfg.applies_unsafe_fix(octal_values::ID))
            .then(|| octal_values::Config::resolve(cfg)),
            schema_dependent_values: (on(schema_dependent_values::ID)
                && cfg.applies_unsafe_fix(schema_dependent_values::ID))
            .then(|| schema_dependent_values::Config::resolve(cfg)),
            key_ordering: on(key_ordering::ID)
                .then(|| key_ordering::Config::resolve(cfg, path)),
            sequence_ordering: on(sequence_ordering::ID)
                .then(|| sequence_ordering::Config::resolve(cfg, path)),
            yaml_directive: on(yaml_directive::ID)
                .then(|| yaml_directive::Config::resolve(cfg)),
            line_length: None,
            prose: Vec::new(),
            collection_style: None,
            per_line: cfg.per_line_applies(path),
        }
    }
}

pub(crate) type ReindentCache = Option<ReindentEvidence>;

pub(crate) struct ReindentEvidence {
    epoch: std::rc::Rc<()>,
    config: indentation::Config,
    pub(crate) refused: Vec<indentation::Refusal>,
    pub(crate) kept_dash_lines: Vec<(usize, usize)>,
    /// The 1-based line and column of each consistent-width violation, when known.
    pub(crate) inconsistent: Option<Vec<(usize, usize)>>,
    /// Whether the plan showed the text holds no ambiguous block scalar.
    pub(crate) unambiguous: bool,
    /// Whether the plan left every collection in its configured style.
    pub(crate) settled: bool,
    pub(crate) quotes_refused: bool,
}

impl ReindentEvidence {
    pub(crate) fn new(
        input: Analysis<'_>,
        config: indentation::Config,
        refused: Vec<indentation::Refusal>,
        kept_dash_lines: Vec<(usize, usize)>,
        inconsistent: Option<Vec<(usize, usize)>>,
        (unambiguous, settled): (bool, bool),
    ) -> Self {
        Self {
            epoch: input.epoch(),
            config,
            refused,
            kept_dash_lines,
            inconsistent,
            unambiguous,
            settled,
            quotes_refused: false,
        }
    }

    pub(crate) fn matches(
        &self,
        input: Analysis<'_>,
        config: indentation::Config,
    ) -> bool {
        self.describes(input) && self.config == config
    }

    pub(crate) fn describes(&self, input: Analysis<'_>) -> bool {
        std::rc::Rc::ptr_eq(&self.epoch, &input.epoch())
    }

    /// Whether the plan refused nothing, kept no dash, and left no ambiguous scalar or
    /// unconverted collection.
    pub(crate) fn is_quiet(&self) -> bool {
        self.unambiguous
            && self.settled
            && !self.quotes_refused
            && self.kept_dash_lines.is_empty()
            && self.refused.iter().all(|refusal| !refusal.cause.reported())
    }
}

type CandidateCheck<'a> = &'a mut dyn FnMut(Analysis<'_>) -> Vec<&'static str>;

pub(crate) struct PassTracking<'a> {
    pub reindented: Option<&'a mut ReindentCache>,
    pub strict_input: Option<bool>,
    pub unprobed: bool,
    pub candidates: Option<CandidateCheck<'a>>,
}

/// `input` with its spacing repaired, then re-indented to the repair target unless tabs
/// after block scalars were all it had wrong, if the result is strictly valid and has the
/// same representation.
pub(crate) fn repair(
    input: Analysis<'_>,
    passes: &Passes,
) -> Option<TextVersion<'static>> {
    let target = passes.repair_indentation.filter(|_| input.parsed().valid)?;
    let (spaced, last_key) = repair_spacing(input, passes.directive_scope)?;
    let source = spaced.as_ref().map_or(input, TextVersion::analysis);
    // A key after another strict error stays unrepaired.
    let rejected = source.parsed().strict_error().map(|error| {
        let at = error.marker().byte_offset();
        at.expect("string input has byte offsets")
    });
    if rejected.is_some_and(|at| Some(at) <= last_key) {
        return None;
    }
    let only_tails = rejected.is_none()
        && input
            .parsed()
            .strict_error()
            .is_some_and(|error| *error.kind() == ErrorKind::TabAfterBlockScalar);
    let reindented = (!only_tails)
        .then(|| {
            Directives::scoped_per_line(
                source,
                &passes.per_line,
                passes.directive_scope,
            )
            .reconcile(
                indentation::ID,
                source.text(),
                &indentation::reindent_scoped(source, &target, passes.directive_scope)
                    .0
                    .text,
            )
        })
        .filter(|text| text != source.text());
    let mut version = reindented.map(TextVersion::observed).or(spaced)?;
    let output = version.analysis();
    let valid = output.parsed().valid
        && lint::parse_error_from_result(output.text(), output.parsed().strict_error())
            .is_none()
        && representation_matches(input, output);
    valid.then(|| {
        version.mark_strict_valid();
        version
    })
}

/// `input` with [`drop_indentation_tabs`] and a space after each flow `?` that a flow
/// indicator follows, which relaxed parsing reads as an empty explicit key, and the byte
/// offset of the last such `?`.
fn repair_spacing(
    input: Analysis<'_>,
    scope: crate::directives::Scope,
) -> Option<(Option<TextVersion<'static>>, Option<usize>)> {
    let directives = Directives::scoped(input, scope);
    let untabbed = match drop_indentation_tabs(input, &directives) {
        Cow::Borrowed(_) => None,
        Cow::Owned(text) => Some(TextVersion::observed(text)),
    };
    let current = untabbed.as_ref().map_or(input, TextVersion::analysis);
    let source = current.text();
    let mut text = String::new();
    let mut copied = 0;
    let mut last_key = None;
    for (span, kind) in current.tokens().iter(source) {
        let end = marker_byte_offset(span.end).get();
        if kind != Kind::Key
            || span.is_empty()
            || !source[end..].starts_with([',', '[', ']', '{', '}'])
        {
            continue;
        }
        if directives.is_disabled(indentation::ID, span.start.line()) {
            return None;
        }
        text.push_str(&source[copied..end]);
        last_key = Some(text.len() - 1);
        text.push(' ');
        copied = end;
    }
    if last_key.is_none() {
        return Some((untabbed, None));
    }
    text.push_str(&source[copied..]);
    Some((Some(TextVersion::observed(text)), last_key))
}

/// `input` with a space for each tab before a line's first node, which keeps every column,
/// without the blanks from the first tab that leads a plain or quoted scalar's
/// continuation line, which are never content, and with [`untabbed_tail`].
fn drop_indentation_tabs<'a>(
    input: Analysis<'a>,
    directives: &Directives,
) -> Cow<'a, str> {
    let source = input.text();
    let mut text = String::new();
    let mut copied = 0;
    let mut lead_end = 0;
    let mut content_line = 0;
    for (event, span) in input.event_iter() {
        if matches!(event, Event::Comment(..))
            || (span.start.line()..=span.end.line())
                .any(|line| directives.is_disabled(indentation::ID, line))
        {
            continue;
        }
        let mut at = marker_byte_offset(span.start).get();
        let end = marker_byte_offset(span.end).get();
        if span.start.line() > content_line {
            let from = lead_end.max(input.byte_line_starts()[span.start.line() - 1]);
            let lead = source.get(from..at).unwrap_or_default();
            let leads = lead
                .trim_start_matches([' ', '\t', '-', '?', ':'])
                .is_empty();
            if leads && lead.contains('\t') {
                text.push_str(&source[copied..from]);
                text.push_str(&lead.replace('\t', " "));
                copied = at;
            }
            lead_end = at;
            // Block starts and omitted values are zero-width, and the lead goes on past them.
            if !leads || at < end {
                content_line = span.start.line();
            }
        }
        if matches!(
            event,
            Event::Scalar(_, ScalarStyle::Literal | ScalarStyle::Folded, ..)
        ) && source[end..].starts_with('\t')
        {
            let (tail, resume) = untabbed_tail(input, span);
            text.push_str(
                &source[copied..input.byte_line_starts()[span.end.line() - 1]],
            );
            text.push_str(&tail);
            copied = resume;
            lead_end = resume;
        }
        if !matches!(
            event,
            Event::Scalar(
                _,
                ScalarStyle::Plain
                    | ScalarStyle::SingleQuoted
                    | ScalarStyle::DoubleQuoted,
                ..
            )
        ) {
            continue;
        }
        lead_end = end;
        while let Some(found) = source[at..end].find(['\n', '\r']) {
            let line = source[at + found + 1..end].trim_start_matches(' ');
            at = end - line.len();
            if line.starts_with('\t') {
                text.push_str(&source[copied..at]);
                copied = end - line.trim_start_matches([' ', '\t']).len();
                at = copied;
            }
        }
    }
    if copied == 0 {
        return Cow::Borrowed(source);
    }
    text.push_str(&source[copied..]);
    Cow::Owned(text)
}

/// The blank and comment lines below a block scalar that a tab ended, and where the text
/// after them starts. Comments move left to that text's column, so that the scalar cannot
/// absorb them, and a keep scalar, which would gain the blank lines, loses them.
fn untabbed_tail(input: Analysis<'_>, scalar: Span) -> (String, usize) {
    let blanks = [' ', '\t'];
    let headers = input.headers();
    let mut keep = headers
        .binary_search_by_key(&scalar.start.index(), |header| header.span.start.index())
        .is_ok_and(|at| headers[at].chomping == Some('+'));
    let first = scalar.end.line() - 1;
    let next = input
        .lines_from(first)
        .map(|(_, line, _)| line)
        .find(|line| {
            !line.trim_start_matches(blanks).starts_with('#')
                && !line.trim_matches(blanks).is_empty()
        });
    let column = |line: &str| line.len() - line.trim_start_matches(' ').len();
    let limit = next.map_or(0, column);
    let mut tail = String::new();
    let mut at = input.byte_line_starts()[first];
    for (_, line, ending) in input.lines_from(first) {
        let text = line.trim_start_matches(blanks);
        if text.starts_with('#') {
            tail.push_str(&" ".repeat(column(line).min(limit)));
            tail.push_str(text);
            keep = false;
        } else if !text.is_empty() {
            break;
        }
        if !keep {
            tail.push_str(ending);
        }
        at += line.len() + ending.len();
    }
    (tail, at)
}

pub(super) fn rule_enabled(
    rule: &str,
    cfg: &YamlLintConfig,
    path: &Path,
    base_dir: &Path,
) -> bool {
    cfg.rule_level(rule).is_some()
        && !cfg.is_rule_ignored(rule, path, base_dir)
        && cfg.fix().allows_rule(rule)
}
