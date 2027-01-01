mod diff;
mod events;
mod files;
mod markdown;
mod pipeline;

use std::path::Path;

use crate::config::{SourceKind, YamlLintConfig};
use crate::fix::markdown::fix_markdown_cached;
use crate::fix::pipeline::{fix_version, rule_enabled};
use crate::format::FormatCache;
use crate::lint::{self, LintProblem};
use crate::rules::{
    braces, brackets, colons, commas, comments, comments_indentation, document_end,
    document_start, empty_lines, hyphens, key_ordering, new_line_at_end_of_file,
    new_lines, octal_values, quoted_strings, schema_dependent_values,
    sequence_ordering, trailing_spaces, truthy, yaml_directive,
};
use crate::text_version::{Analysis, ParsedFacts, TextVersion};

pub use diff::{
    DiffOutcome, DiffStats, decoded_diff_outcome, diff_files, diff_outcome,
    non_utf8_diff_skip, windows_diff_label,
};
pub(crate) use diff::{path_unrepresentable_in_diff, render_unified_diff};
pub use events::format_events_match;
pub(crate) use events::{
    format_events_match_with_analysis, marker_refusal, non_ascii_marker,
};
pub(crate) use files::file_identity;
pub use files::{FixStats, Notice, rewrite_files};
pub use markdown::fix_markdown_str;
pub(crate) use markdown::{region_prefix, reindent};
pub(crate) use pipeline::{
    NewlinePolicy, PassTracking, Passes, ReindentCache, ReindentEvidence, ambiguous,
    fix_repairs, format_repairs, repair, rewrite,
};
pub use pipeline::{apply_safe_fixes, apply_safe_fixes_filtered, safe_fix_start};

pub const RULE_FIX_MAX_ITERATIONS: usize = 8;
/// Bound on whole-pipeline passes: a later fixer can expose a diagnostic an earlier one
/// fixes (quoted-strings joining a plain scalar's continuation line strands a comment
/// indented to it). Matches ruff's `MAX_ITERATIONS`.
pub const FIX_PIPELINE_MAX_PASSES: usize = 100;

/// File-shape rules suppressed in embedded markdown regions (not standalone files, so `--fix`
/// never injects `---`/`...` or a trailing newline); shared by the check and fix paths.
const SUPPRESSED: [&str; 5] = [
    document_start::ID,
    document_end::ID,
    new_line_at_end_of_file::ID,
    new_lines::ID,
    yaml_directive::ID,
];

#[must_use]
pub fn suppressed_rules() -> &'static [&'static str] {
    &SUPPRESSED
}

/// Every rule with a safe `--fix`, in application order; extend together with `Passes::lint`,
/// `Passes::scalar_fixes` and the layout planner. The LSP drives per-rule
/// "Fix all `<rule>`" actions off this list.
pub const SAFE_FIX_RULE_IDS: [&str; 18] = [
    new_lines::ID,
    comments::ID,
    comments_indentation::ID,
    commas::ID,
    braces::ID,
    brackets::ID,
    colons::ID,
    hyphens::ID,
    new_line_at_end_of_file::ID,
    quoted_strings::ID,
    trailing_spaces::ID,
    document_start::ID,
    document_end::ID,
    empty_lines::ID,
    truthy::ID,
    key_ordering::ID,
    sequence_ordering::ID,
    yaml_directive::ID,
];

/// Every rule with an unsafe fix, which `--fix` applies only under `unsafe-fixes` or
/// `lint.extend-safe-fixes`.
pub const UNSAFE_FIX_RULE_IDS: [&str; 3] =
    [truthy::ID, octal_values::ID, schema_dependent_values::ID];

/// The text transform a write-back or preview applies: the safe lint fixes or the formatter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rewrite {
    Fix,
    Format,
}

impl Rewrite {
    /// How the CLI names this rewrite's in-place mode in notices.
    #[must_use]
    pub fn flag(self) -> &'static str {
        match self {
            Self::Fix => "--fix",
            Self::Format => "ryl format",
        }
    }

    /// Rewrites `input` into `parsed.output` or `cache`, for [`rewritten`] to read.
    fn apply<'a>(
        self,
        input: &'a str,
        cfg: &YamlLintConfig,
        (path, base_dir): (&Path, &Path),
        skip: &[&str],
        cache: &mut FormatCache<'a>,
        parsed: &mut ParsedInput<'a>,
    ) {
        match self {
            Self::Fix => {
                let source = TextVersion::new(input);
                source.analysis().seed_facts(
                    parsed.facts.take().expect("fix facts are transferred once"),
                );
                source.analysis().seed_tokens(
                    parsed
                        .tokens
                        .take()
                        .expect("fix tokens are transferred once"),
                );
                let mut candidates = Vec::new();
                let before = parsed.diagnostics.as_ref().map(|_| {
                    lint::lint_with_analysis(
                        source.analysis(),
                        path,
                        cfg,
                        base_dir,
                        Some(&mut candidates),
                    )
                    .map_err(|problem| vec![problem])
                });
                let (output, latest) = fix_version(
                    input,
                    source,
                    (cfg, path, base_dir),
                    skip,
                    before.as_ref().map(|_| candidates),
                );
                let after = before.as_ref().map(|before| {
                    if *output == *input
                        && let Ok(problems) = before
                    {
                        return problems.clone();
                    }
                    if crate::directives::disables_file(&output) {
                        return Vec::new();
                    }
                    latest.unwrap_or_else(|| {
                        lint::lint_analysis_with_repair_help(
                            output.analysis(),
                            path,
                            cfg,
                            base_dir,
                            None,
                        )
                    })
                });
                parsed.diagnostics = before
                    .map(|before| before.unwrap_or_else(|syntax| syntax))
                    .zip(after);
                parsed.output = Some(output);
            }
            Self::Format => cache.format_with_facts(input, cfg, path, skip, parsed),
        }
    }
}

/// What [`Rewrite::apply`] made of `input`.
fn rewritten<'r>(
    input: &str,
    cache: &'r FormatCache<'_>,
    parsed: &'r ParsedInput<'_>,
) -> &'r str {
    parsed
        .output
        .as_deref()
        .or_else(|| cache.output(input))
        .expect("the input was rewritten")
}

pub(crate) struct ParsedInput<'a> {
    pub(crate) diagnostics: Option<(Vec<LintProblem>, Vec<LintProblem>)>,
    pub(crate) output: Option<TextVersion<'a>>,
    pub(crate) facts: Option<ParsedFacts>,
    pub(crate) tokens: Option<crate::text_version::lexical::Tokens>,
    pub(crate) prefetched: bool,
    pub(crate) strict_error: Option<LintProblem>,
}

pub(crate) fn rewrite_parse_gate<'a>(
    content: &str,
    rewrite: Rewrite,
) -> Result<ParsedInput<'a>, LintProblem> {
    let (facts, tokens, prefetched) = if rewrite == Rewrite::Fix {
        let (facts, tokens) = ParsedFacts::parse_observed(content, 0);
        (facts, tokens, false)
    } else {
        ParsedFacts::parse_for_format(content)
    };
    if let Some(problem) = lint::parse_error_from_result(content, facts.error()) {
        return Err(problem);
    }
    let strict_error = lint::parse_error_from_result(content, facts.strict_error());
    Ok(ParsedInput {
        diagnostics: None,
        output: None,
        facts: Some(facts),
        tokens,
        prefetched,
        strict_error,
    })
}

/// Render the stderr notice for a skipped input or unfixed rule.
#[must_use]
pub fn skip_notice(path: &Path, problem: &LintProblem, flag: &str) -> String {
    if problem.level == lint::Severity::Warning && problem.rule.is_none() {
        return format!(
            "{}:{}:{} {}\n",
            crate::cli_support::sanitize_control(&path.display().to_string()),
            problem.line,
            problem.column,
            crate::cli_support::sanitize_control(&problem.message),
        );
    }
    let what = problem.rule.map_or_else(
        || format!("skipped by {flag}"),
        |rule| format!("{rule} not fixed"),
    );
    format!(
        "{}:{}:{} {what}: {}\n",
        crate::cli_support::sanitize_control(&path.display().to_string()),
        problem.line,
        problem.column,
        crate::cli_support::sanitize_control(&problem.message),
    )
}

/// `content` after `rewrite` (`None` when unchanged), plus the skips to report against the
/// rewritten text: unparsable YAML is left untouched with one skip; for Markdown, each
/// region [`fix_markdown_str`] left alone.
#[must_use]
pub fn rewrite_str(
    content: &str,
    cfg: &YamlLintConfig,
    path: &Path,
    base_dir: &Path,
    kind: SourceKind,
    rewrite: Rewrite,
) -> (Option<String>, Vec<LintProblem>) {
    let output = rewrite_checked(content, cfg, path, base_dir, kind, rewrite, false);
    (output.rewritten, output.skipped)
}

#[derive(Default)]
struct RewriteOutcome {
    rewritten: Option<String>,
    skipped: Vec<LintProblem>,
    before: Vec<LintProblem>,
    after: Vec<LintProblem>,
}

fn rewrite_checked(
    content: &str,
    cfg: &YamlLintConfig,
    path: &Path,
    base_dir: &Path,
    kind: SourceKind,
    rewrite: Rewrite,
    checked: bool,
) -> RewriteOutcome {
    match kind {
        SourceKind::Yaml if crate::directives::disables_file(content) => {
            RewriteOutcome::default()
        }
        SourceKind::Yaml => {
            let mut events = match rewrite_parse_gate(content, rewrite) {
                Ok(events) => events,
                Err(problem) => {
                    let before = if checked {
                        lint::lint_str_with_repair_help(content, path, cfg, base_dir)
                    } else {
                        Vec::new()
                    };
                    return RewriteOutcome {
                        after: before.clone(),
                        before,
                        skipped: vec![problem],
                        ..RewriteOutcome::default()
                    };
                }
            };
            events.diagnostics = checked.then(Default::default);
            let mut cache = FormatCache::default();
            let place = (path, base_dir);
            rewrite.apply(content, cfg, place, &[], &mut cache, &mut events);
            let mut skipped = events.output.as_ref().map_or_else(
                || cache.unfixed(content),
                |output| unfixed_with_analysis(output.analysis(), cfg, path, base_dir),
            );
            let fixed = rewritten(content, &cache, &events);
            let changed = fixed != content;
            if let Some(problem) = rewrite_parse_notice(&events, changed) {
                if !changed {
                    skipped.clear();
                }
                skipped.push(problem);
            }
            let (before, after) = events.diagnostics.unwrap_or_default();
            RewriteOutcome {
                rewritten: events
                    .output
                    .or_else(|| cache.into_latest())
                    .filter(|_| changed)
                    .map(TextVersion::into_text),
                skipped,
                before,
                after,
            }
        }
        SourceKind::Markdown => {
            let before = if checked {
                crate::markdown_embed::lint_markdown_str(content, path, cfg, base_dir)
            } else {
                Vec::new()
            };
            let (rewritten, refusals) =
                fix_markdown_cached(content, path, cfg, base_dir, rewrite, true);
            let after = if checked {
                rewritten.as_ref().map_or_else(
                    || before.clone(),
                    |text| {
                        crate::markdown_embed::lint_markdown_str(
                            text, path, cfg, base_dir,
                        )
                    },
                )
            } else {
                Vec::new()
            };
            RewriteOutcome {
                rewritten,
                skipped: refusals
                    .into_iter()
                    .map(|refusal| refusal.problem)
                    .collect(),
                before,
                after,
            }
        }
    }
}

/// What opens a notice that `verb` left a whole file alone.
pub(crate) fn refusal_prefix(verb: &str) -> String {
    format!("cannot {verb} this file safely: ")
}

/// Why `verb` left `input` alone, where a rewrite refused it.
pub(crate) fn refusal_notice(
    input: Analysis<'_>,
    verb: &str,
    rule: Option<&'static str>,
) -> Option<LintProblem> {
    input.refusal().map(|(line, column, reason)| LintProblem {
        line,
        column,
        level: lint::Severity::Error,
        message: format!("{}{reason}", refusal_prefix(verb)),
        rule,
        hidden_unsafe_fix: false,
    })
}

/// Each ambiguous scalar or unsorted mapping `--fix` leaves in `input`.
fn unfixed_with_analysis(
    input: Analysis<'_>,
    cfg: &YamlLintConfig,
    path: &Path,
    base_dir: &Path,
) -> Vec<LintProblem> {
    if let Some(notice) = refusal_notice(input, "fix", None) {
        return vec![notice];
    }
    let mut notices = Vec::new();
    if let Some(line) =
        crate::rules::block_scalar_chomping::ambiguous_blank_body_line_with_analysis(
            input,
        )
    {
        notices.push(LintProblem {
            line,
            column: 1,
            level: lint::Severity::Error,
            message: "cannot fix this file safely: block scalar value may change"
                .to_string(),
            rule: None,
            hidden_unsafe_fix: false,
        });
    }
    if rule_enabled(key_ordering::ID, cfg, path, base_dir) {
        let rule = key_ordering::Config::resolve(cfg, path);
        if key_ordering::check_with_analysis(input, &rule).is_empty() {
            return notices;
        }
        notices.extend(
            key_ordering::unfixed_with_analysis(
                input,
                &rule,
                &cfg.per_line_applies(path),
            )
            .into_iter()
            .map(|violation| LintProblem {
                line: violation.line,
                column: violation.column,
                level: lint::Severity::Error,
                message: violation.message,
                rule: Some(key_ordering::ID),
                hidden_unsafe_fix: false,
            }),
        );
    }
    notices
}

fn rewrite_parse_notice(
    parsed: &ParsedInput<'_>,
    changed: bool,
) -> Option<LintProblem> {
    parsed.strict_error.clone().map(|mut problem| {
        if changed {
            problem.level = lint::Severity::Warning;
            problem.message =
                "input was YAML the spec rejects; repaired it".to_string();
        }
        problem
    })
}
