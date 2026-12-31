use std::collections::{BTreeSet, HashMap};
use std::num::NonZeroU16;
use std::path::Path;

use crate::config::YamlLintConfig;
use crate::config_schema::{
    CollectionStyleTarget, DocumentStartTarget, ExpandTarget, FormatTable,
    LineEndingTarget, MarkerTarget, PropertyOrderTarget, ProseWrap, QuoteStyleTarget,
};
use crate::fix::{
    NewlinePolicy, ParsedInput, PassTracking, Passes, RefusedKey, ReindentCache,
    ReindentEvidence, rewrite_parse_gate,
};
use crate::lint::{LintProblem, Severity, lint_str};
use crate::rules::braces::Forbid;
use crate::rules::support::collection_style;
use crate::rules::{
    braces, brackets, colons, commas, comments, comments_indentation, document_end,
    document_start, empty_lines, hyphens, indentation, line_length,
    new_line_at_end_of_file, new_lines, quoted_strings, trailing_spaces,
};
use crate::text_version::{Analysis, TextVersion};

pub(crate) mod directives;
pub(crate) mod expression;
pub(crate) mod layout;
pub(crate) mod positions;
mod prose;

/// The rules `ryl format` applies, whatever the lint config enables.
pub const FORMAT_RULE_IDS: [&str; 16] = [
    new_lines::ID,
    comments::ID,
    comments_indentation::ID,
    commas::ID,
    braces::ID,
    brackets::ID,
    colons::ID,
    hyphens::ID,
    indentation::ID,
    new_line_at_end_of_file::ID,
    quoted_strings::ID,
    trailing_spaces::ID,
    document_start::ID,
    document_end::ID,
    empty_lines::ID,
    line_length::ID,
];

/// Formatter input for [`conflicts`] to lint: one instance of each target's concern, bar
/// the shebang and blank-line run, which `conflicts` adds per the `[format]` table.
const CONFLICT_PROBE: &str = "# lead\nkey: value  # note\n'a: b': 'c'\nplain: 'x'\n\
    necessary: 'a: b'\n\
    escape: \"tab\\there\"\nslash: \"back\\\\slash\"\napostrophe: \"it's: x\"\nquote: 'say \"hi\": x'\n\
    flow: {a: 1, b: [1, 2]}\nempty: {}\nnone: []\nblock: |\n  text\nlist:\n- item\npairs:\n- k: v\n";

impl Passes<'static> {
    pub(crate) fn format(cfg: &YamlLintConfig, content: &str, skip: &[&str]) -> Self {
        let table = cfg.format().targets();
        let on = |rule| !skip.contains(&rule);
        let line_ending = line_ending(cfg, content);
        let indent = indent_width(cfg);
        let brace_padding = i64::from(table.brace_spacing);
        let indentation = on(indentation::ID).then(|| {
            let target = indentation_target(cfg, indent);
            if cfg.indent_width().is_none() {
                target.requiring_consistent()
            } else {
                target
            }
        });
        Self {
            preserve_events: true,
            directive_scope: crate::directives::Scope::Format,
            new_lines: on(new_lines::ID).then_some(line_ending),
            comments: on(comments::ID).then_some(
                comments::Config::exact_gap(
                    usize::from(table.comment_spacing.get()),
                    table.comment_starting_space == MarkerTarget::Add,
                )
                .protecting_modelines(cfg.schema_directives()),
            ),
            indentation,
            repair_indentation: Some(
                indentation.unwrap_or_else(|| indentation_target(cfg, indent)),
            ),
            comments_indentation: on(comments_indentation::ID)
                .then_some(comments_indentation::Config::new(false)),
            commas: on(commas::ID).then_some(commas::Config::new(0, 1, 1)),
            braces: on(braces::ID).then_some(braces::Config::new(
                Forbid::None,
                brace_padding,
                brace_padding,
                0,
                0,
            )),
            brackets: on(brackets::ID).then_some(brackets::Config::new(
                Forbid::None,
                0,
                0,
                -1,
                -1,
            )),
            colons: on(colons::ID).then_some(colons::Config::format()),
            hyphens: on(hyphens::ID).then_some(hyphens::Config::format()),
            property_order: Some(table.property_order)
                .filter(|&order| order != PropertyOrderTarget::Preserve),
            final_newline: on(new_line_at_end_of_file::ID).then(|| {
                NewlinePolicy::Configured(
                    new_lines::expected_newline(
                        line_ending,
                        new_lines::platform_newline(),
                    )
                    .into_owned(),
                )
            }),
            quoted_strings: on(quoted_strings::ID).then(|| quote_config(cfg)).flatten(),
            trailing_spaces: on(trailing_spaces::ID),
            document_start: (table.document_start != DocumentStartTarget::Preserve
                && on(document_start::ID))
            .then_some(document_start::Config::new(
                table.document_start == DocumentStartTarget::Add,
            )),
            document_end: (table.document_end == MarkerTarget::Add
                && on(document_end::ID))
            .then_some(document_end::Config::new(true)),
            empty_lines: on(empty_lines::ID).then_some(empty_lines::Config::new(
                i64::from(table.max_blank_lines),
                0,
                0,
            )),
            truthy: None,
            octal_values: None,
            schema_dependent_values: None,
            key_ordering: None,
            sequence_ordering: None,
            yaml_directive: None,
            prose: Vec::new(),
            line_length: ((table.fold_long_lines.unwrap_or(false)
                || table.prose_wrap == Some(ProseWrap::Always))
                && on(line_length::ID))
            .then(|| line_length::Fold {
                width: line_length(cfg),
                indent,
            }),
            collection_style: Some(collection_style_config(cfg, indent, skip))
                .filter(collection_style::Config::restyles),
            per_line: Vec::new(),
        }
    }
}

fn quote_config(cfg: &YamlLintConfig) -> Option<quoted_strings::Config> {
    let table = cfg.format().targets();
    let style = match table.quote_style {
        QuoteStyleTarget::Single => quoted_strings::QuoteStyle::Single,
        QuoteStyleTarget::Double => quoted_strings::QuoteStyle::Double,
        QuoteStyleTarget::Preserve => return None,
    };
    Some(
        quoted_strings::Config::ladder(style, cfg.target_version())
            .with_keep_quotes(table.keep_quotes)
            .with_requirements(cfg),
    )
}

fn collection_style_config(
    cfg: &YamlLintConfig,
    indent: u8,
    skip: &[&str],
) -> collection_style::Config {
    let table = cfg.format().targets();
    let style = |target, rule| {
        if skip.contains(&rule) {
            CollectionStyleTarget::Preserve
        } else {
            target
        }
    };
    let expand = |target, rule| {
        if skip.contains(&rule) {
            ExpandTarget::Preserve
        } else {
            target
        }
    };
    collection_style::Config {
        sequences: style(table.sequence_style, brackets::ID),
        mappings: style(table.mapping_style, braces::ID),
        shape: collection_style::Shape {
            sequences: expand(table.sequence_expand, brackets::ID),
            mappings: expand(table.mapping_expand, braces::ID),
            padding: usize::from(table.brace_spacing),
            indent_sequences: table.indent_sequences,
            dash_on_own_line: table.dash_on_own_line,
        },
        indent,
        width: line_length(cfg),
        require_consistent_indent: cfg.indent_width().is_none(),
    }
}

/// Each collection `ryl format` would restyle under `cfg` but leaves alone, as a notice.
#[must_use]
pub fn refusals(content: &str, cfg: &YamlLintConfig) -> Vec<LintProblem> {
    refusals_at(content, cfg, indent_width(cfg))
}

fn refusals_at(content: &str, cfg: &YamlLintConfig, indent: u8) -> Vec<LintProblem> {
    refusals_with_analysis(
        TextVersion::new(content).analysis(),
        cfg,
        indent,
        (true, true),
    )
}

fn refusals_with_analysis(
    input: Analysis<'_>,
    cfg: &YamlLintConfig,
    indent: u8,
    (ambiguous, unsettled): (bool, bool),
) -> Vec<LintProblem> {
    if let Some(line) = ambiguous
        .then(|| {
            crate::rules::block_scalar_chomping::ambiguous_blank_body_line_with_analysis(
                input,
            )
        })
        .flatten()
    {
        return vec![LintProblem {
            line,
            column: 1,
            level: Severity::Error,
            message: "cannot format this file safely: block scalar value may change"
                .to_string(),
            rule: Some(indentation::ID),
            hidden_unsafe_fix: false,
        }];
    }
    if !unsettled {
        return Vec::new();
    }
    collection_style::findings(
        input,
        collection_style_config(cfg, indent, &[]),
        Some(&indentation_target(cfg, indent)),
    )
    .into_iter()
    .filter(|finding| finding.refused.is_some())
    .map(collection_style::Finding::into_problem)
    .collect()
}

/// `input` formatted per `cfg`'s `[format]` table, skipping any rule in `skip`.
#[must_use]
pub fn format_str(
    input: &str,
    cfg: &YamlLintConfig,
    path: &Path,
    skip: &[&str],
) -> String {
    let Ok(mut parsed) = rewrite_parse_gate(input, crate::fix::Rewrite::Format) else {
        return input.to_string();
    };
    format_tracked(
        input,
        cfg,
        path,
        skip,
        &mut PassTracking {
            candidates: None,
            reindented: None,
            strict_input: Some(parsed.strict_error.is_none()),
            unprobed: false,
        },
        &mut parsed,
    )
    .into_text()
}

/// The `[format]` table resolved once, with the keys the config set explicitly.
#[derive(Debug, Clone, Default)]
pub struct FormatSettings {
    targets: FormatTable,
    explicit: BTreeSet<String>,
}

impl FormatSettings {
    pub(crate) const fn new(targets: FormatTable, explicit: BTreeSet<String>) -> Self {
        Self { targets, explicit }
    }

    #[must_use]
    pub const fn targets(&self) -> &FormatTable {
        &self.targets
    }

    /// Whether the config set the `[format]` key `key` (kebab-case) itself.
    #[must_use]
    pub fn is_explicit(&self, key: &str) -> bool {
        self.explicit.contains(key)
    }
}

/// The indent width `ryl format` targets without a top-level `indent-width`.
pub const DEFAULT_INDENT_WIDTH: u8 = 2;

/// The line length `ryl format` targets without a top-level `line-length`.
pub const DEFAULT_LINE_LENGTH: u16 = 80;

/// The line length `ryl format` targets: the top-level `line-length`, else
/// [`DEFAULT_LINE_LENGTH`].
#[must_use]
pub fn line_length(cfg: &YamlLintConfig) -> u16 {
    cfg.line_length()
        .map_or(DEFAULT_LINE_LENGTH, NonZeroU16::get)
}

#[must_use]
pub fn indent_width(cfg: &YamlLintConfig) -> u8 {
    cfg.indent_width()
        .map_or(DEFAULT_INDENT_WIDTH, std::num::NonZeroU8::get)
}

fn line_ending(cfg: &YamlLintConfig, content: &str) -> new_lines::Config {
    let kind = match cfg.format().targets().line_ending {
        LineEndingTarget::CrLf => new_lines::LineKind::Dos,
        LineEndingTarget::Native => new_lines::LineKind::Platform,
        LineEndingTarget::Auto
            if 2 * content.matches("\r\n").count() > content.matches('\n').count() =>
        {
            new_lines::LineKind::Dos
        }
        LineEndingTarget::Lf | LineEndingTarget::Auto => new_lines::LineKind::Unix,
    };
    new_lines::Config { kind }
}

fn format_tracked<'a>(
    input: &'a str,
    cfg: &YamlLintConfig,
    path: &Path,
    skip: &[&str],
    tracking: &mut PassTracking<'_>,
    parsed: &mut ParsedInput<'_>,
) -> TextVersion<'a> {
    let _recording =
        layout::stats::Recording::start(path, input.len(), tracking.strict_input);
    let mut passes = Passes::format(cfg, input, skip);
    if passes.line_length.is_some()
        && cfg.format().targets().prose_wrap == Some(ProseWrap::Always)
    {
        passes.prose = cfg.prose_for(path);
    }
    let mut source = TextVersion::new(input);
    let prefetched = std::mem::take(&mut parsed.prefetched);
    if prefetched {
        layout::stats::prefetched();
    }
    source.analysis().seed_facts(
        parsed
            .facts
            .take()
            .expect("format facts are transferred once"),
    );
    if !prefetched {
        layout::stats::captured();
    }
    source.analysis().seed_tokens(
        parsed
            .tokens
            .take()
            .expect("format tokens are transferred once"),
    );
    if cfg
        .format()
        .targets()
        .prose_wrap
        .is_some_and(|mode| mode != ProseWrap::Preserve)
        && !skip.contains(&line_length::ID)
    {
        if source.analysis().parsed().strict_error().is_some() {
            let Some(repaired) = crate::fix::repair(source.analysis(), &passes) else {
                return TextVersion::new(input);
            };
            source = repaired;
            tracking.strict_input = Some(true);
        }
        let directives = crate::directives::Directives::scoped_per_line(
            source.analysis(),
            &passes.per_line,
            passes.directive_scope,
        );
        if !prose::join(&mut source, &directives) {
            return TextVersion::new(input);
        }
    }
    crate::fix::rewrite(input, source, &passes, tracking)
}

/// Formatter output by input text, so a Markdown host formats each repeated region once;
/// only valid for one `cfg`, `path` and `skip`.
#[derive(Default)]
pub(crate) struct FormatCache<'a> {
    formatted: HashMap<&'a str, String>,
    reindented: ReindentCache,
    latest: Option<(&'a str, TextVersion<'a>)>,
    notices: HashMap<&'a str, Vec<LintProblem>>,
}

impl<'a> FormatCache<'a> {
    /// What formatting `input` wrote, or `None` before [`Self::format_with_facts`].
    pub(crate) fn output(&self, input: &str) -> Option<&str> {
        match &self.latest {
            Some((key, output)) if *key == input => Some(output),
            _ => self.formatted.get(input).map(String::as_str),
        }
    }

    pub(crate) fn into_latest(self) -> Option<TextVersion<'a>> {
        self.latest.map(|(_, output)| output)
    }

    /// What formatting `input` refused, positioned in its output.
    pub(crate) fn unfixed(&self, input: &str) -> Vec<LintProblem> {
        self.notices
            .get(input)
            .expect("the input was formatted")
            .clone()
    }

    pub(crate) fn format_with_facts(
        &mut self,
        input: &'a str,
        cfg: &YamlLintConfig,
        path: &Path,
        skip: &[&str],
        parsed: &mut ParsedInput<'_>,
    ) {
        if self.output(input).is_some() {
            return;
        }
        let strict_input = Some(parsed.strict_error.is_none());
        let output = format_tracked(
            input,
            cfg,
            path,
            skip,
            &mut PassTracking {
                candidates: None,
                reindented: Some(&mut self.reindented),
                strict_input,
                unprobed: false,
            },
            parsed,
        );
        let notices = unfixed(output.analysis(), cfg, self.reindented.as_ref());
        self.notices.insert(input, notices);
        if let Some((key, previous)) = self.latest.replace((input, output)) {
            self.formatted.insert(key, previous.into_text());
        }
    }
}

/// The `indentation` config `ryl format` re-indents to.
pub(crate) fn indentation_target(
    cfg: &YamlLintConfig,
    width: u8,
) -> indentation::Config {
    indentation::Config::new(
        indentation::SpacesSetting::Fixed(usize::from(width)),
        if cfg.format().targets().indent_sequences {
            indentation::IndentSequencesSetting::True
        } else {
            indentation::IndentSequencesSetting::False
        },
        false,
    )
    .with_dash_on_own_line(cfg.format().targets().dash_on_own_line)
    .dropping_blank_lines(cfg.format().targets().max_blank_lines == 0)
}

fn unfixed(
    input: Analysis<'_>,
    cfg: &YamlLintConfig,
    evidence: Option<&ReindentEvidence>,
) -> Vec<LintProblem> {
    let evidence = evidence.filter(|evidence| evidence.describes(input));
    if evidence.is_some_and(ReindentEvidence::is_quiet) {
        return Vec::new();
    }
    let indent = indent_width(cfg);
    let mut target = indentation_target(cfg, indent);
    if cfg.indent_width().is_none() {
        target = target.requiring_consistent();
    }
    let cached = evidence.filter(|result| result.matches(input, target));
    let computed;
    let reindented = if let Some(result) = cached {
        result
    } else {
        let result = indentation::reindent_with_analysis(input, &target).0;
        computed = ReindentEvidence::new(
            input,
            target,
            result.refused,
            result.kept_dash_lines,
            None,
            (false, false),
        );
        &computed
    };
    let inconsistent = if reindented
        .refused
        .iter()
        .any(|refusal| refusal.cause.reported())
    {
        reindented.inconsistent.clone().unwrap_or_else(|| {
            indentation::check_with_analysis(input, &target.with_consistent_spaces())
                .into_iter()
                .map(|violation| (violation.line, violation.column))
                .collect()
        })
    } else {
        Vec::new()
    };
    let notice = |rule, message: &str, (line, column)| LintProblem {
        line,
        column,
        level: Severity::Error,
        message: message.to_owned(),
        rule: Some(rule),
        hidden_unsafe_fix: false,
    };
    let kept = reindented.kept_dash_lines.iter().map(|&at| {
        let message =
            "cannot move this mapping below its `-`: a comment follows the `-`";
        notice(hyphens::ID, message, at)
    });
    let overlong = evidence.filter(|evidence| evidence.refused_key == Some(RefusedKey::Length)).map(|_| {
        let message = "cannot format this file safely: an implicit key would exceed 1024 characters";
        notice(indentation::ID, message, (1, 1))
    });
    let reindent = |(message, at)| notice(indentation::ID, message, at);
    let mut problems: Vec<LintProblem> = reindented
        .refused
        .iter()
        .filter(|refusal| refusal.cause.reported())
        .flat_map(|refusal| {
            let site = reindent(refusal_site(input, refusal));
            let sites: Vec<_> = inconsistent
                .iter()
                .filter(|(line, _)| {
                    !matches!(refusal.cause, indentation::Cause::Tab(_))
                        && refusal.lines.contains(line)
                })
                .map(|&at| reindent((REINDENT_REFUSED, at)))
                .collect();
            if sites.is_empty() { vec![site] } else { sites }
        })
        .chain(kept)
        .chain(overlong)
        .collect();
    problems.extend(refused_spacing(input, cfg, &reindented.refused));
    if cached.is_none_or(|evidence| evidence.refused_key == Some(RefusedKey::Quotes)) {
        problems.extend(quote_refusals(input, cfg));
    }
    problems.extend(refusals_with_analysis(
        input,
        cfg,
        indent,
        (!reindented.unambiguous, !reindented.settled),
    ));
    problems.sort_by_key(|problem| (problem.line, problem.column));
    problems.dedup();
    problems
}

fn quote_refusals(input: Analysis<'_>, cfg: &YamlLintConfig) -> Vec<LintProblem> {
    if cfg.rule_level(quoted_strings::ID).is_some()
        && cfg.format().targets().quote_style != QuoteStyleTarget::Preserve
    {
        let style = match cfg.format().targets().quote_style {
            QuoteStyleTarget::Double => quoted_strings::QuoteStyle::Double,
            _ => quoted_strings::QuoteStyle::Single,
        };
        quoted_strings::format_refusals(
            input,
            &quoted_strings::Config::ladder(style, cfg.target_version())
                .with_keep_quotes(cfg.format().targets().keep_quotes)
                .with_requirements(cfg),
        )
        .into_iter()
        .map(|violation| LintProblem {
            line: violation.line,
            column: violation.column,
            message: violation.message,
            rule: Some(quoted_strings::ID),
            level: Severity::Error,
            hidden_unsafe_fix: false,
        })
        .collect()
    } else {
        Vec::new()
    }
}

const REINDENT_REFUSED: &str = "cannot re-indent this document safely";

/// The message and 1-based position of the line that raised `refusal`.
fn refusal_site(
    input: Analysis<'_>,
    refusal: &indentation::Refusal,
) -> (&'static str, (usize, usize)) {
    match refusal.cause {
        indentation::Cause::Tab(line) => {
            let starts = input.byte_line_starts();
            let from = starts[line - 1];
            let at = from + input.text()[from..].find('\t').unwrap_or(0);
            let line = starts.partition_point(|&start| start <= at);
            let column = input.text()[starts[line - 1]..at].chars().count() + 1;
            (
                "cannot re-indent this document safely: a tab indents this line",
                (line, column),
            )
        }
        indentation::Cause::Unfollowable(line) | indentation::Cause::Changed(line) => {
            (REINDENT_REFUSED, (line, 1))
        }
        _ => (REINDENT_REFUSED, (*refusal.lines.start(), 1)),
    }
}

fn refused_spacing(
    input: Analysis<'_>,
    cfg: &YamlLintConfig,
    refused: &[indentation::Refusal],
) -> Vec<LintProblem> {
    if refused.iter().all(|refusal| !refusal.cause.reported()) {
        return Vec::new();
    }
    let refused_line = |line| {
        refused
            .iter()
            .any(|refusal| refusal.cause.reported() && refusal.lines.contains(&line))
    };
    hyphens::check_with_analysis(input, &hyphens::Config::resolve(cfg))
        .into_iter()
        .map(|violation| {
            (
                violation.line,
                violation.column,
                violation.message,
                hyphens::ID,
            )
        })
        .chain(
            colons::check_with_analysis(input, &colons::Config::resolve(cfg))
                .into_iter()
                .map(|violation| {
                    (
                        violation.line,
                        violation.column,
                        violation.message,
                        colons::ID,
                    )
                }),
        )
        .filter(|(line, _, _, _)| refused_line(*line))
        .map(|(line, column, message, rule)| LintProblem {
            line,
            column,
            level: Severity::Error,
            message,
            rule: Some(rule),
            hidden_unsafe_fix: false,
        })
        .collect()
}

/// One warning per enabled formatting rule whose lint options reject what `ryl format`
/// writes under `cfg`'s `[format]` table.
#[must_use]
pub fn conflicts(cfg: &YamlLintConfig) -> Vec<String> {
    if !cfg.enables_any_rule() {
        return Vec::new();
    }
    let table = cfg.format().targets();
    let blanks = "\n".repeat(usize::from(table.max_blank_lines) + 1);
    let shebang = match table.comment_starting_space {
        MarkerTarget::Add => "#!probe\n",
        MarkerTarget::Preserve => "",
    };
    let probe = format!("{shebang}{CONFLICT_PROBE}{blanks}last: 1\n");
    let formatted = format_str(&probe, cfg, Path::new(""), &[]);
    let consistent = consistent_quote_probe(cfg);
    let preserved_forbid = |problem: &LintProblem| match problem.rule {
        Some(braces::ID) => {
            table.mapping_style == CollectionStyleTarget::Preserve
                && problem.message == braces::FORBID_MESSAGE
        }
        Some(brackets::ID) => {
            table.sequence_style == CollectionStyleTarget::Preserve
                && problem.message == brackets::FORBID_MESSAGE
        }
        _ => false,
    };
    let mut rejected: BTreeSet<(&str, bool)> =
        lint_str(&formatted, Path::new(""), cfg, Path::new(""))
            .into_iter()
            .chain(
                consistent.as_deref().into_iter().flat_map(|probe| {
                    lint_str(probe, Path::new(""), cfg, Path::new(""))
                }),
            )
            .filter(|problem| !preserved_forbid(problem))
            .filter_map(|problem| {
                let forbidden = [braces::FORBID_MESSAGE, brackets::FORBID_MESSAGE]
                    .contains(&problem.message.as_str());
                Some((problem.rule?, forbidden))
            })
            .collect();
    if cfg.rule_level(indentation::ID).is_some() && !spaces_admit_format(cfg) {
        rejected.insert((indentation::ID, false));
    }
    if cfg.rule_level(new_lines::ID).is_some()
        && table.line_ending == LineEndingTarget::Auto
    {
        rejected.insert((new_lines::ID, false));
    }
    FORMAT_RULE_IDS
        .into_iter()
        .filter_map(|rule| {
            let targets: Vec<String> = [true, false]
                .into_iter()
                .filter(|&forbidden| rejected.contains(&(rule, forbidden)))
                .filter_map(|forbidden| target(rule, forbidden, cfg))
                .collect();
            (!targets.is_empty()).then(|| {
                if rule == quoted_strings::ID {
                    return quote_conflict(cfg, &formatted, consistent.as_deref());
                }
                if rule == document_start::ID {
                    let present = document_start::Config::resolve(cfg).requires_marker();
                    let format = if present { "remove" } else { "add" };
                    return format!(
                        "the document-start lint rule's options are incompatible: lint.rules.document-start.present = {present} conflicts with format.document-start = \"{format}\"; set lint.rules.document-start.present = {} or format.document-start = \"preserve\"",
                        !present
                    );
                }
                format!(
                    "the {rule} lint rule's options are incompatible with the \
                     formatter's {}. Disable {rule} when using `ryl format`, or \
                     {}.",
                    targets.join(" and "),
                    remedy(rule, cfg)
                )
            })
        })
        .filter(|warning| !warning.is_empty())
        .collect()
}

fn consistent_quote_probe(cfg: &YamlLintConfig) -> Option<String> {
    let style = cfg.format().targets().quote_style;
    if cfg.rule_level(quoted_strings::ID).is_none()
        || style == QuoteStyleTarget::Preserve
        || cfg.rule_option_str(quoted_strings::ID, "quote-type") != Some("consistent")
    {
        return None;
    }
    let opposite = if style == QuoteStyleTarget::Double {
        "'say \"hi\": x'"
    } else {
        "\"it's: x\""
    };
    Some(format_str(
        &format!("- {opposite}\n- 'a: b'\n"),
        cfg,
        Path::new(""),
        &[],
    ))
}

fn quote_conflict(
    cfg: &YamlLintConfig,
    formatted: &str,
    consistent: Option<&str>,
) -> String {
    let lint = cfg.resolved(quoted_strings::ID, quoted_strings::Config::resolve);
    let quoted = |text: &str, violation: &quoted_strings::Violation| {
        text.lines()
            .nth(violation.line - 1)
            .and_then(|line| line.chars().nth(violation.column - 1))
            .is_some_and(|ch| matches!(ch, '\'' | '"'))
    };
    let mut violations = quoted_strings::check(formatted, lint);
    violations.retain(|violation| quoted(formatted, violation));
    if let Some(probe) = consistent {
        violations.extend(
            quoted_strings::check(probe, lint)
                .into_iter()
                .filter(|violation| quoted(probe, violation)),
        );
    }
    let mut reasons = Vec::new();
    let redundant = violations
        .iter()
        .any(|violation| violation.message.contains("redundantly quoted"));
    let escape_conflict = redundant
        && !cfg.rule_option_bool(
            quoted_strings::ID,
            "allow-double-quotes-for-escaping",
            false,
        );
    if redundant && cfg.format().targets().keep_quotes {
        reasons.push("the quoted-strings lint rule's required = \"only-when-needed\" conflicts with format.keep-quotes = true; format.keep-quotes wins. Set format.keep-quotes = false or lint.rules.quoted-strings.required = false without extra-allowed.".to_owned());
    }
    if escape_conflict
        || violations
            .iter()
            .any(|violation| !violation.message.contains("redundantly quoted"))
    {
        let style = match cfg.format().targets().quote_style {
            QuoteStyleTarget::Double => "double",
            _ => "single",
        };
        let quote = cfg
            .rule_option_str(quoted_strings::ID, "quote-type")
            .unwrap_or("any");
        let mut restrictions = format!("quote-type = \"{quote}\"");
        for option in ["allow-quoted-quotes", "allow-double-quotes-for-escaping"] {
            if !cfg.rule_option_bool(quoted_strings::ID, option, false) {
                restrictions.push_str(", ");
                restrictions.push_str(option);
                restrictions.push_str(" = false");
            }
        }
        reasons.push(format!("the quoted-strings lint rule's options ({restrictions}) conflict with format.quote-style = \"{style}\" and its escape avoidance; format.quote-style wins. Use TOML with lint.rules.quoted-strings.quote-type = \"any\" and allow-double-quotes-for-escaping = true, or set format.quote-style = \"preserve\"."));
    }
    reasons.join(" ")
}

/// Whether `[lint.rules.indentation] spaces` accepts each width `ryl format` can write.
fn spaces_admit_format(cfg: &YamlLintConfig) -> bool {
    let lint = indentation::Config::resolve(cfg);
    lint.admits_width(indent_width(cfg))
}

fn remedy(rule: &str, cfg: &YamlLintConfig) -> String {
    match (rule, cfg.format().targets().quote_style) {
        (indentation::ID, _) if cfg.indent_width().is_none() => {
            "set the top-level TOML `indent-width` to its `spaces` (for a YAML config, follow its migration warning first)".to_owned()
        }
        (new_lines::ID, _) => {
            "set `[format] line-ending` to the ending its `type` names".to_owned()
        }
        _ => "change its options to accept the formatter's output".to_owned(),
    }
}

/// How a warning names the formatter's target for `rule`, or `None` where the `[format]`
/// table leaves that rule's concern alone; `forbidden` when its `forbid` option objects.
fn target(rule: &str, forbidden: bool, cfg: &YamlLintConfig) -> Option<String> {
    let table = cfg.format().targets();
    let key = match rule {
        indentation::ID if !spaces_admit_format(cfg) => {
            return Some(format!("`indent-width = {}`", indent_width(cfg)));
        }
        hyphens::ID
            if !table.dash_on_own_line
                && cfg.rule_option_bool(hyphens::ID, "dash-on-own-line", false) =>
        {
            Some("dash-on-own-line")
        }
        comments::ID
            if table.comment_starting_space == MarkerTarget::Add
                && !cfg.rule_option_bool(comments::ID, "ignore-shebangs", true) =>
        {
            return Some(format!("built-in {rule} style"));
        }
        indentation::ID => Some("indent-sequences"),
        quoted_strings::ID if table.quote_style == QuoteStyleTarget::Preserve => None,
        quoted_strings::ID if table.keep_quotes => Some("keep-quotes"),
        document_start::ID if table.document_start == DocumentStartTarget::Preserve => {
            None
        }
        document_end::ID if table.document_end == MarkerTarget::Preserve => None,
        line_length::ID => return None,
        braces::ID if forbidden => Some("mapping-style"),
        brackets::ID if forbidden => Some("sequence-style"),
        quoted_strings::ID => Some("quote-style"),
        new_lines::ID => Some("line-ending"),
        braces::ID => Some("brace-spacing"),
        comments::ID => Some("comment-spacing"),
        empty_lines::ID => Some("max-blank-lines"),
        document_start::ID | document_end::ID => Some(rule),
        _ => return Some(format!("built-in {rule} style")),
    }?;
    let values = toml::Value::try_from(table).expect("the [format] table serializes");
    Some(format!("`[format] {key} = {}`", values[key]))
}
