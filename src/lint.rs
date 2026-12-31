use std::path::Path;

use crate::config::{RuleLevel, SourceKind, YamlLintConfig};
use crate::decoder;
use crate::fix::{Rewrite, rewrite_str};
use crate::rules::support::yaml_version;
use crate::rules::{
    anchors, block_scalar_chomping, braces, brackets, colons, commas, comments,
    comments_indentation, document_end, document_start, empty_lines, empty_values,
    float_values, hyphens, indentation, key_duplicates, key_ordering, line_length,
    merge_keys, new_line_at_end_of_file, new_lines, octal_values, quoted_strings,
    schema, schema_dependent_values, sequence_ordering, tags, trailing_spaces, truthy,
    unicode_line_breaks, yaml_directive,
};
use crate::text_version::lexical::Kind;
use crate::text_version::{Analysis, ParsedFacts, TextVersion};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
        }
    }
}

impl From<RuleLevel> for Severity {
    fn from(value: RuleLevel) -> Self {
        match value {
            RuleLevel::Error => Self::Error,
            RuleLevel::Warning => Self::Warning,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LintProblem {
    pub line: usize,
    pub column: usize,
    pub level: Severity,
    pub message: String,
    pub rule: Option<&'static str>,
    /// Carries an unsafe fix this run's config leaves unapplied.
    pub hidden_unsafe_fix: bool,
}

struct NullSink;
impl<'i> ryl_yaml_parser::EventReceiver<'i> for NullSink {
    fn on_event(&mut self, _ev: ryl_yaml_parser::Event<'i>) {}
}

/// Lint a single YAML file and return diagnostics sorted by line, column and rule.
///
/// # Errors
///
/// Returns `Err(String)` when the file cannot be read.
pub fn lint_file(
    path: &Path,
    cfg: &YamlLintConfig,
    base_dir: &Path,
) -> Result<Vec<LintProblem>, String> {
    let content = decoder::read_file(path)?;
    Ok(lint_str_with_repair_help(&content, path, cfg, base_dir))
}

/// Lint the YAML embedded in a markdown file and return diagnostics whose
/// positions point back into the markdown document.
///
/// # Errors
///
/// Returns `Err(String)` when the file cannot be read.
pub fn lint_markdown_file(
    path: &Path,
    cfg: &YamlLintConfig,
    base_dir: &Path,
) -> Result<Vec<LintProblem>, String> {
    let content = decoder::read_file(path)?;
    Ok(crate::markdown_embed::lint_markdown_str(
        &content, path, cfg, base_dir,
    ))
}

macro_rules! emit_problems {
    ($diagnostics:expr, $rule:ident, $hits:expr, $level:expr, $message:expr, $hidden:expr) => {
        $diagnostics.extend($hits.into_iter().map(|hit| $crate::lint::LintProblem {
            line: hit.line,
            column: hit.column,
            level: $level,
            hidden_unsafe_fix: $hidden(&hit),
            message: $message(hit),
            rule: Some($rule::ID),
        }))
    };
}

macro_rules! lint_rule {
    ($d:ident, $cfg:expr, $input:expr, $path:expr, $base:expr, $m:ident, analysis, schema) => {
        lint_rule!(@gated $d, $cfg, $path, $base, $m,
            $m::check_with_analysis($input, $cfg, $path),
            |hit: $m::Violation| hit.message);
    };
    ($d:ident, $cfg:expr, $input:expr, $path:expr, $base:expr, $m:ident, analysis, value) => {
        lint_rule!(@gated $d, $cfg, $path, $base, $m,
            $m::check_with_analysis($input, *$cfg.resolved($m::ID, $m::Config::resolve)),
            |hit: $m::Violation| hit.message);
    };
    ($d:ident, $cfg:expr, $input:expr, $path:expr, $base:expr, $m:ident, analysis, path) => {
        lint_rule!(@gated $d, $cfg, $path, $base, $m,
            $m::check_with_analysis($input, &$m::Config::resolve($cfg, $path)),
            |hit: $m::Violation| hit.message);
    };
    ($d:ident, $cfg:expr, $input:expr, $path:expr, $base:expr, $m:ident, analysis, no_config) => {
        lint_rule!(@gated $d, $cfg, $path, $base, $m,
            $m::check_with_analysis($input),
            |hit: $m::Violation| hit.message);
    };
    ($d:ident, $cfg:expr, $input:expr, $path:expr, $base:expr, $m:ident, analysis, no_config, message) => {
        lint_rule!(@gated $d, $cfg, $path, $base, $m,
            $m::check_with_analysis($input),
            |_| $m::MESSAGE.to_string());
    };
    ($d:ident, $cfg:expr, $input:expr, $path:expr, $base:expr, $m:ident, analysis) => {
        lint_rule!(@gated $d, $cfg, $path, $base, $m,
            $m::check_with_analysis($input, $cfg.resolved($m::ID, $m::Config::resolve)),
            |hit: $m::Violation| hit.message);
    };
    ($d:ident, $cfg:expr, $input:expr, $path:expr, $base:expr, $m:ident, analysis, unsafe_fix) => {
        lint_rule!(@gated $d, $cfg, $path, $base, $m,
            $m::check_with_analysis($input, $cfg.resolved($m::ID, $m::Config::resolve)),
            |hit: $m::Violation| hit.message,
            |hit: &$m::Violation| hit.hidden_unsafe_fix);
    };
    ($d:ident, $cfg:expr, $input:expr, $path:expr, $base:expr, $m:ident, analysis, message) => {
        lint_rule!(@gated $d, $cfg, $path, $base, $m,
            $m::check_with_analysis($input, *$cfg.resolved($m::ID, $m::Config::resolve)),
            |_| $m::MESSAGE.to_string());
    };
    ($d:ident, $cfg:expr, $content:expr, $path:expr, $base:expr, $m:ident) => {
        lint_rule!(@gated $d, $cfg, $path, $base, $m,
            $m::check($content, $cfg.resolved($m::ID, $m::Config::resolve)),
            |hit: $m::Violation| hit.message);
    };
    ($d:ident, $cfg:expr, $content:expr, $path:expr, $base:expr, $m:ident, no_config) => {
        lint_rule!(@gated $d, $cfg, $path, $base, $m,
            $m::check($content),
            |hit: $m::Violation| hit.message);
    };
    ($d:ident, $cfg:expr, $content:expr, $path:expr, $base:expr, $m:ident, no_config, message) => {
        lint_rule!(@gated $d, $cfg, $path, $base, $m,
            $m::check($content),
            |_| $m::MESSAGE.to_string());
    };
    ($d:ident, $cfg:expr, $content:expr, $path:expr, $base:expr, $m:ident, platform) => {
        lint_rule!(@gated $d, $cfg, $path, $base, $m,
            $m::check($content, *$cfg.resolved($m::ID, $m::Config::resolve), $m::platform_newline()),
            |hit: $m::Violation| hit.message);
    };
    (@gated $d:ident, $cfg:expr, $path:expr, $base:expr, $m:ident, $hits:expr, $message:expr) => {
        lint_rule!(@gated $d, $cfg, $path, $base, $m, $hits, $message, |_: &_| false);
    };
    (@gated $d:ident, $cfg:expr, $path:expr, $base:expr, $m:ident, $hits:expr, $message:expr, $hidden:expr) => {
        if let Some(level) = $cfg.rule_level($m::ID)
            && !$cfg.is_rule_ignored($m::ID, $path, $base)
        {
            emit_problems!($d, $m, $hits, level.into(), $message, $hidden);
        }
    };
}

macro_rules! lint_rules {
    ($d:ident, $cfg:ident, $path:ident, $base:ident;
     $($input:ident => $rule:ident $(, $mode:ident)*;)*) => {
        $(lint_rule!($d, $cfg, $input, $path, $base, $rule $(, $mode)*);)*
    };
}

// Split dispatch for clippy's complexity limit.
fn collect_layout_diagnostics(
    diagnostics: &mut Vec<LintProblem>,
    input: Analysis<'_>,
    cfg: &YamlLintConfig,
    path: &Path,
    base_dir: &Path,
) {
    let content = input.text();
    lint_rules!(diagnostics, cfg, path, base_dir;
        input => document_start, analysis, value;
        input => document_end, analysis, value;
        input => yaml_directive, analysis, value;
        content => new_line_at_end_of_file, no_config, message;
        content => new_lines, platform;
        content => empty_lines;
        input => commas, analysis;
        input => colons, analysis;
        input => braces, analysis;
        input => brackets, analysis;
    );
}

fn collect_value_diagnostics(
    diagnostics: &mut Vec<LintProblem>,
    input: Analysis<'_>,
    cfg: &YamlLintConfig,
    path: &Path,
    base_dir: &Path,
) {
    lint_rules!(diagnostics, cfg, path, base_dir;
        input => comments, analysis;
        input => anchors, analysis, value;
        input => tags, analysis;
        input => schema, analysis, schema;
        input => octal_values, analysis, unsafe_fix;
        input => float_values, analysis;
        input => empty_values, analysis, value;
        input => quoted_strings, analysis;
        input => truthy, analysis, unsafe_fix;
        input => schema_dependent_values, analysis, unsafe_fix;
    );
}

fn collect_block_diagnostics(
    diagnostics: &mut Vec<LintProblem>,
    input: Analysis<'_>,
    cfg: &YamlLintConfig,
    path: &Path,
    base_dir: &Path,
) {
    let content = input.text();
    lint_rules!(diagnostics, cfg, path, base_dir;
        input => key_duplicates, analysis, value;
        input => key_ordering, analysis, path;
        input => sequence_ordering, analysis, path;
        input => hyphens, analysis;
        input => comments_indentation, analysis, message;
        input => indentation, analysis;
        content => line_length;
        input => trailing_spaces, analysis, no_config, message;
        content => unicode_line_breaks, no_config;
        input => merge_keys, analysis, no_config;
        input => block_scalar_chomping, analysis, no_config, message;
    );
}

/// Lint YAML content held in memory and return diagnostics sorted by line, column and
/// rule.
///
/// `path` is used purely for diagnostic context and per-rule ignore matching;
/// no filesystem reads are performed.
#[must_use]
pub fn lint_str(
    content: &str,
    path: &Path,
    cfg: &YamlLintConfig,
    base_dir: &Path,
) -> Vec<LintProblem> {
    if crate::directives::disables_file(content) {
        return Vec::new();
    }

    let snapshot = source(content, path, cfg, base_dir);
    let input = snapshot.analysis();
    lint_with_analysis(input, path, cfg, base_dir, None).unwrap_or_else(
        |(syntax, _)| with_findings_above(syntax, input, path, cfg, base_dir),
    )
}

pub(crate) fn source<'a>(
    content: &'a str,
    path: &Path,
    cfg: &YamlLintConfig,
    base_dir: &Path,
) -> TextVersion<'a> {
    let snapshot = TextVersion::new(content);
    let input = snapshot.analysis();
    let lexical = [
        "anchors",
        "block-scalar-chomping",
        "braces",
        "brackets",
        "colons",
        "commas",
        "comments",
        "comments-indentation",
        "hyphens",
        "indentation",
        "line-length",
        "trailing-spaces",
        "empty-lines",
        "key-ordering",
    ]
    .iter()
    .any(|rule| {
        cfg.rule_level(rule).is_some() && !cfg.is_rule_ignored(rule, path, base_dir)
    });
    let (facts, tokens) = if lexical {
        ParsedFacts::parse_observed(content, 0)
    } else {
        (ParsedFacts::parse(content, 0), None)
    };
    input.seed_facts(facts);
    if let Some(tokens) = tokens {
        input.seed_tokens(tokens);
    }
    snapshot
}

pub(crate) fn lint_with_analysis(
    input: Analysis<'_>,
    path: &Path,
    cfg: &YamlLintConfig,
    base_dir: &Path,
    candidates: Option<&mut Vec<&'static str>>,
) -> Result<Vec<LintProblem>, (LintProblem, bool)> {
    let content = input.text();
    let facts = input.parsed();
    if let Some(syntax) = parse_error_from_result(content, facts.syntax_error()) {
        let repairable = facts.syntax_error().is_some_and(|error| {
            matches!(
                error.kind(),
                ryl_yaml_parser::ErrorKind::InvalidIndentation
                    | ryl_yaml_parser::ErrorKind::InvalidQuotedScalarIndent
                    | ryl_yaml_parser::ErrorKind::TabInIndentation
                    | ryl_yaml_parser::ErrorKind::PlainScalarStartsWithIndicatorBeforeFlowIndicator {
                        indicator: '?'
                    }
            )
        });
        return Err((syntax, repairable));
    }
    Ok(rule_findings(input, path, cfg, base_dir, candidates))
}

/// The findings on the lines above `syntax`, then `syntax`. `schema` needs the whole
/// document.
fn with_findings_above(
    syntax: LintProblem,
    input: Analysis<'_>,
    path: &Path,
    cfg: &YamlLintConfig,
    base_dir: &Path,
) -> Vec<LintProblem> {
    let mut problems = rule_findings(input, path, cfg, base_dir, None);
    let end = scanned_lines(input, syntax.line);
    problems.retain(|problem| problem.line < end && problem.rule != Some(schema::ID));
    problems.push(syntax);
    problems
}

/// The first line at or above `error` that a rule may misread: one the scanner had not
/// passed when it failed, or the start of a scalar running into the error's line.
fn scanned_lines(input: Analysis<'_>, error: usize) -> usize {
    match input.tokens().iter(input.text()).last() {
        Some((_, Kind::StreamEnd)) | None => error,
        Some((last, _)) if last.end.line() >= error => last.start.line().min(error),
        Some((last, _)) => last.end.line() + 1,
    }
}

fn rule_findings(
    input: Analysis<'_>,
    path: &Path,
    cfg: &YamlLintConfig,
    base_dir: &Path,
    candidates: Option<&mut Vec<&'static str>>,
) -> Vec<LintProblem> {
    let content = input.text();
    let mut diagnostics = Vec::new();
    collect_layout_diagnostics(&mut diagnostics, input, cfg, path, base_dir);
    collect_value_diagnostics(&mut diagnostics, input, cfg, path, base_dir);
    collect_block_diagnostics(&mut diagnostics, input, cfg, path, base_dir);

    if let Some(candidates) = candidates {
        candidates.extend(diagnostics.iter().filter_map(|problem| problem.rule));
    }
    let per_line = cfg.per_line_applies(path);
    let directives =
        crate::directives::Directives::parse_per_line_with_analysis(input, &per_line);
    diagnostics.retain(|problem| {
        !problem.rule.is_some_and(|rule| {
            directives.is_disabled(rule, problem.line)
                || (rule == new_lines::ID && directives.keeps_endings(input))
        })
    });

    if let Some(warning) = higher_minor_version_warning(content) {
        diagnostics.push(warning);
    }
    diagnostics.sort_by_key(|problem| (problem.line, problem.column, problem.rule));

    diagnostics
}

fn strict_scan(content: &str) -> Result<(), ryl_yaml_parser::ScanError> {
    let mut parser = ryl_yaml_parser::Parser::new_from_str_with_options(
        content,
        ryl_yaml_parser::options! { strict_indentation: true },
    );
    let mut sink = NullSink;
    parser.load(&mut sink, true)
}

fn syntax_problem(err: &ryl_yaml_parser::ScanError) -> LintProblem {
    let marker = err.marker();
    LintProblem {
        line: marker.line(),
        column: marker.col() + 1,
        level: Severity::Error,
        message: format!("syntax error: {} (syntax)", err.info()),
        rule: None,
        hidden_unsafe_fix: false,
    }
}

pub(crate) fn strict_parse_error(content: &str) -> Option<LintProblem> {
    unsupported_version_error(content)
        .or_else(|| strict_scan(content).err().as_ref().map(syntax_problem))
}

pub(crate) fn parse_error_from_result(
    content: &str,
    error: Option<&ryl_yaml_parser::ScanError>,
) -> Option<LintProblem> {
    unsupported_version_error(content).or_else(|| error.map(syntax_problem))
}

/// A `%YAML` directive whose major version is not 1; the spec mandates rejecting a
/// higher major version, so ryl surfaces it as a syntax error (yamllint parity).
fn unsupported_version_error(content: &str) -> Option<LintProblem> {
    yaml_version::first_unsupported_major(content).map(|directive| LintProblem {
        line: directive.line,
        column: directive.column,
        level: Severity::Error,
        message: "syntax error: found incompatible YAML document (version 1.* is \
                  required) (syntax)"
            .to_string(),
        rule: None,
        hidden_unsafe_fix: false,
    })
}

/// A `%YAML 1.x` directive with a minor above 2 is processed as 1.2 with a warning, as
/// the spec directs for a higher minor version.
fn higher_minor_version_warning(content: &str) -> Option<LintProblem> {
    yaml_version::first_higher_minor(content).map(|directive| LintProblem {
        line: directive.line,
        column: directive.column,
        level: Severity::Warning,
        message: format!(
            "YAML version {}.{} is newer than 1.2; processing as YAML 1.2",
            directive.version.0, directive.version.1
        ),
        rule: None,
        hidden_unsafe_fix: false,
    })
}

/// [`lint_str`], naming the rewrites that repair a syntax error ryl can repair.
#[must_use]
pub fn lint_str_with_repair_help(
    content: &str,
    path: &Path,
    cfg: &YamlLintConfig,
    base_dir: &Path,
) -> Vec<LintProblem> {
    if crate::directives::disables_file(content) {
        return Vec::new();
    }
    let source = source(content, path, cfg, base_dir);
    lint_analysis_with_repair_help(source.analysis(), path, cfg, base_dir, None)
}

pub(crate) fn lint_analysis_with_repair_help(
    input: Analysis<'_>,
    path: &Path,
    cfg: &YamlLintConfig,
    base_dir: &Path,
    candidates: Option<&mut Vec<&'static str>>,
) -> Vec<LintProblem> {
    let content = input.text();
    let mut problem = match lint_with_analysis(input, path, cfg, base_dir, candidates) {
        Ok(problems) => return problems,
        Err((problem, false)) => {
            return with_findings_above(problem, input, path, cfg, base_dir);
        }
        Err((problem, true)) => problem,
    };
    let repairable = |rewrite| {
        rewrite_str(content, cfg, path, base_dir, SourceKind::Yaml, rewrite)
            .0
            .is_some_and(|fixed| strict_parse_error(&fixed).is_none())
    };
    let fix = repairable(Rewrite::Fix);
    let format = repairable(Rewrite::Format);
    let commands = [
        "",
        "ryl format",
        "ryl check --fix",
        "ryl check --fix or ryl format",
    ][usize::from(fix) * 2 + usize::from(format)];
    if !commands.is_empty() {
        problem.message.push_str("; help: ");
        problem.message.push_str(commands);
        problem.message.push_str(" can repair it");
    }
    with_findings_above(problem, input, path, cfg, base_dir)
}
