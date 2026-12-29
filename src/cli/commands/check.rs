use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::ArgMatches;
use ryl::cli_support::{LintFile, github_escape, sanitize_control};
use ryl::config::SourceKind;
use ryl::fix::{
    Rewrite, SAFE_FIX_RULE_IDS, UNSAFE_FIX_RULE_IDS, diff_files, rewrite_files,
};
use ryl::lint::lint_str_with_repair_help;
use ryl::rules::ALL_RULE_IDS;
use ryl::{LintProblem, Severity, lint_markdown_str, lint_str};

use crate::cli::args::LintArgs;
use crate::cli::inputs::{
    collect_files, file_paths, has_jinja_header, no_rules_error, run_config,
};
use crate::cli::output::{
    OutputFormat, OutputTarget, github_target, open_targets, reject_input_collisions,
    resolve_targets, validate_targets,
};
use crate::cli::preview::{Preview, PreviewOutput};
use crate::cli::printer::{FileRecord, RecordStream};
use crate::cli::stdin::{
    read_stdin_decoded, resolve_stdin_ctx, resolve_stdin_kind, stdin_preview,
    stdin_requested,
};
use crate::cli::{cache, deprecation};

pub(crate) fn run_lint(
    args: &LintArgs,
    matches: &ArgMatches,
) -> Result<ExitCode, String> {
    args.schema_network.configure(args.source.no_cache);
    if stdin_requested(&args.source)? {
        if args.lint.fix.fix {
            return Err(
                "error: `--fix` is not supported when reading from stdin".to_string()
            );
        }
        return run_stdin_lint(args, matches);
    }

    let (global_cfg, files, ruleless_config_found) = collect_files(args)?;

    if args.lint.compatibility.list_files {
        for (path, .., kind) in &files {
            if *kind == SourceKind::Yaml && has_jinja_header(path) {
                continue;
            }
            println!("{}", sanitize_control(&path.display().to_string()));
        }
        return Ok(ExitCode::SUCCESS);
    }

    // `--diff` has its own unified-diff output, so skip config `[output]`: a config report
    // target must not block it. An explicit CLI report format still conflicts via
    // the CLI-derived targets `validate_targets` reads regardless.
    let run_config = if args.lint.fix.diff {
        None
    } else {
        Some(run_config(
            global_cfg.as_deref(),
            &args.source.inputs,
            args,
        )?)
    };
    let targets = resolve_targets(matches, args, run_config.as_deref())?;
    let config_strict = run_config.is_some_and(|config| config.strict());
    validate_targets(&targets, args.lint.fix.diff)?;
    let targets = &targets;

    reject_input_collisions(targets, file_paths(&files))?;

    if files.is_empty() {
        // Still emit a valid empty report per target, so CI artifact ingestion sees
        // `[]` / `<testsuites .../>` rather than a missing file.
        return RecordStream::open(targets, [])?
            .finish()
            .map(|()| ExitCode::SUCCESS);
    }

    if let Some(config_found) = ruleless_config_found {
        return Err(no_rules_error(config_found));
    }

    if args.lint.fix.diff {
        let mut out = PreviewOutput::new(Preview::Diff, None);
        let stats = diff_files(
            &files,
            (Rewrite::Fix, "--diff"),
            (
                &[],
                &deprecation::file_notice(args.lint.compatibility.no_warnings),
            ),
            &mut |path, outcome| {
                out.push(path, outcome);
            },
        )?;
        return out.finish(&stats, 0);
    }

    lint_and_exit(&files, args, targets, config_strict)
}

/// Open destinations before `--fix` mutates anything (so an unopenable `--output-file` fails
/// fast), then fix/lint/write and map the tally to an exit code.
///
/// # Errors
///
/// Returns an error if an output destination fails.
fn lint_and_exit(
    files: &[LintFile],
    args: &LintArgs,
    targets: &[OutputTarget],
    config_strict: bool,
) -> Result<ExitCode, String> {
    let sinks = open_targets(targets)?;

    let no_warnings = args.lint.compatibility.no_warnings;
    let mut before_fix = args
        .lint
        .fix
        .fix
        .then(|| apply_fixes_reporting_skips(files, no_warnings));

    let after = before_fix
        .as_mut()
        .map(|stats| std::mem::take(&mut stats.after));
    let mut stream = RecordStream::start(targets, sinks, file_paths(files));
    let mut summary = LintSummary::default();
    let mut fixed = 0;
    let emit = |idx: usize, (outcome, stderr): (LintOutcome, Vec<u8>)| {
        let (path, ..) = &files[idx];
        let outcome = match &before_fix {
            Some(stats) => {
                fixed += fix_rule_counts(&stats.before[idx], no_warnings)
                    .iter()
                    .zip(fix_rule_counts(&outcome, no_warnings))
                    .map(|(before, after)| before.saturating_sub(after))
                    .sum::<usize>();
                outcome
            }
            None => outcome,
        };
        stream.replay_stderr(&stderr);
        stream.push(&summary.record(path, outcome, no_warnings));
    };
    if let Some(after) = after {
        let mut emit = emit;
        for (index, outcome) in after.into_iter().enumerate() {
            emit(index, (outcome, Vec::new()));
        }
    } else {
        lint_files_cached(files, &args.source.cache_settings(), no_warnings, emit)?;
    }
    stream.finish().map(|()| {
        if before_fix.is_some()
            && let found = fixed + summary.problem_count
            && found > 0
        {
            eprintln!(
                "Found {} {} ({} fixed, {} remaining).",
                found,
                pluralize("problem", found),
                fixed,
                summary.problem_count
            );
        }
        let human = targets.iter().any(|target| {
            matches!(
                target.format,
                OutputFormat::Standard | OutputFormat::Colored
            )
        });
        let github = github_target(targets);
        if summary.hidden_unsafe_fixes > 0 && (human || github || before_fix.is_some()) {
            let versions = files
                .iter()
                .map(|(_, context, _)| match context.config.source_version() {
                    ryl::config::SourceVersion::Yaml11 => "1.1",
                    ryl::config::SourceVersion::Yaml12 => "1.2",
                })
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
                .join("/");
            let message = format!(
                "{} unsafe {} available with `--fix --unsafe-fixes` (source-version: {}; set source-version to change).",
                summary.hidden_unsafe_fixes,
                if summary.hidden_unsafe_fixes == 1 {
                    "fix"
                } else {
                    "fixes"
                },
                versions
            );
            if github {
                eprintln!("::notice::{}", github_escape(&message, false));
            } else {
                eprintln!("{message}");
            }
        }
        if before_fix
            .as_ref()
            .is_none_or(|stats| stats.errors.is_empty())
        {
            summary_to_exit(&summary, args.lint.compatibility.strict(config_strict))
        } else {
            ExitCode::from(2)
        }
    })
}

fn apply_fixes_reporting_skips(
    files: &[LintFile],
    no_warnings: bool,
) -> ryl::fix::FixStats {
    let stats =
        rewrite_files(files, Rewrite::Fix, &deprecation::file_notice(no_warnings));
    let _ = std::io::stderr().write_all(&stats.leading_notices);
    let _ = std::io::stderr().write_all(&stats.notices);
    stats
}

fn summary_to_exit(summary: &LintSummary, strict: bool) -> ExitCode {
    if summary.has_error {
        ExitCode::from(1)
    } else if summary.has_warning && strict {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    }
}

fn run_stdin_lint(args: &LintArgs, matches: &ArgMatches) -> Result<ExitCode, String> {
    let (path, base_dir, cfg, apply_yaml_files, config_found) =
        resolve_stdin_ctx(args)?;

    // As in `run_lint`, `--diff` skips config `[output]` so a config report can't block it.
    let output_config = (!args.lint.fix.diff).then_some(&cfg);
    let targets = resolve_targets(matches, args, output_config)?;
    validate_targets(&targets, args.lint.fix.diff)?;
    let targets = &targets;

    reject_input_collisions(targets, std::iter::once(path.as_path()))?;

    let Some(kind) =
        resolve_stdin_kind(args, &cfg, &path, &base_dir, apply_yaml_files)?
    else {
        // An ignored stdin filename is an empty input set: still emit a valid empty
        // report per target so CI artifact ingestion does not see a missing file.
        return RecordStream::open(targets, [])?
            .finish()
            .map(|()| ExitCode::SUCCESS);
    };

    if args.lint.compatibility.list_files {
        println!("{}", sanitize_control(&path.display().to_string()));
        return Ok(ExitCode::SUCCESS);
    }

    if !cfg.enables_any_rule() {
        return Err(no_rules_error(config_found));
    }

    if args.lint.fix.diff {
        let mut out = PreviewOutput::new(Preview::Diff, None);
        let stats = stdin_preview(
            &path,
            &base_dir,
            &cfg,
            (kind, Rewrite::Fix),
            args.lint.compatibility.no_warnings,
            &mut out,
        )?;
        return out.finish(&stats, 0);
    }

    let content = read_stdin_decoded(&path, Some(kind))?;
    let selected = if let Ok((content, _)) = &content
        && cfg.selects_document_schemas()
    {
        cfg.document_schemas(
            content.content(),
            args.source.stdin_filename.as_deref(),
            &base_dir,
            kind,
            &ryl::config::SystemEnv,
        )
        .map_err(|error| error.to_string())?
    } else {
        std::borrow::Cow::Borrowed(&cfg)
    };
    let outcome = content.map(|(content, _)| {
        deprecation::record(
            content.content(),
            &selected,
            kind,
            args.lint.compatibility.no_warnings,
        );
        match kind {
            SourceKind::Markdown => {
                lint_markdown_str(content.content(), &path, &selected, &base_dir)
            }
            SourceKind::Yaml => {
                lint_str(content.content(), &path, &selected, &base_dir)
            }
        }
    });
    let strict = args.lint.compatibility.strict(cfg.strict());

    let mut summary = LintSummary::default();
    let mut stream = RecordStream::open(targets, [path.as_path()])?;
    stream.push(&summary.record(&path, outcome, args.lint.compatibility.no_warnings));
    stream.finish().map(|()| summary_to_exit(&summary, strict))
}

fn lint_path(file: &LintFile, no_warnings: bool) -> LintOutcome {
    lint_decoded(file, ryl::decoder::read_file(&file.0), no_warnings)
}

fn lint_decoded(
    (path, resolved, kind): &LintFile,
    content: Result<String, String>,
    no_warnings: bool,
) -> LintOutcome {
    let (cfg, base_dir) = (&resolved.config, &resolved.base_dir);
    if let Ok(content) = &content {
        deprecation::record(content, cfg, *kind, no_warnings);
    }
    content.map(|content| match kind {
        SourceKind::Markdown => lint_markdown_str(&content, path, cfg, base_dir),
        SourceKind::Yaml => lint_str_with_repair_help(&content, path, cfg, base_dir),
    })
}

/// Cache misses stored per batch file, so the pending entries stay bounded.
const CACHE_BATCH: usize = 256;

/// As [`lint_files`], serving hits from the lint cache and storing misses.
///
/// # Errors
///
/// Propagates the first cache error.
fn lint_files_cached(
    files: &[LintFile],
    settings: &cache::Settings,
    no_warnings: bool,
    mut emit: impl FnMut(usize, (LintOutcome, Vec<u8>)),
) -> Result<(), String> {
    let compute = |file @ (path, context, kind): &LintFile| -> Result<_, String> {
        let (cfg, base_dir) = (&context.config, &context.base_dir);
        if cfg.selects_document_schemas() {
            let bytes = match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(error) => {
                    return Ok((
                        Err(format!("failed to read {}: {error}", path.display())),
                        None,
                    ));
                }
            };
            let content = match ryl::decoder::decode_bytes(&bytes) {
                Ok(content) => content,
                Err(error) => {
                    return Ok((
                        Err(format!("failed to read {}: {error}", path.display())),
                        None,
                    ));
                }
            };
            let prepared = cfg
                .document_schemas(
                    &content,
                    Some(path),
                    base_dir,
                    *kind,
                    &ryl::config::SystemEnv,
                )
                .map_err(|error| error.to_string())?;
            let entry = settings.entry(
                file,
                "check",
                Some((bytes, format!("{prepared:?}"))),
            )?;
            if let Some(problems) =
                entry.as_ref().and_then(|(path, _)| settings.lint_hit(path))
            {
                return Ok((Ok(problems), None));
            }
            deprecation::record(&content, cfg, *kind, no_warnings);
            let problems = match kind {
                SourceKind::Markdown => {
                    lint_markdown_str(&content, path, &prepared, base_dir)
                }
                SourceKind::Yaml => {
                    lint_str_with_repair_help(&content, path, &prepared, base_dir)
                }
            };
            let stored = entry.filter(|_| prepared.schema_lookup_error().is_none());
            return Ok((Ok(problems), stored.map(|(path, _)| path)));
        }
        let entry = settings.entry(file, "check", None)?;
        if let Some(problems) =
            entry.as_ref().and_then(|(path, _)| settings.lint_hit(path))
        {
            warn_cached_encoding_override();
            let (_, bytes) = entry.as_ref().expect("a lint cache hit has an entry");
            deprecation::record_bytes(bytes, cfg, *kind, no_warnings);
            return Ok((Ok(problems), None));
        }
        let outcome = match entry.as_ref() {
            Some((_, bytes)) => lint_decoded(
                file,
                ryl::decoder::decode_bytes(bytes)
                    .map_err(|err| format!("failed to read {}: {err}", path.display())),
                no_warnings,
            ),
            None => lint_path(file, no_warnings),
        };
        Ok((outcome, entry.map(|(path, _)| path)))
    };
    let mut misses: Vec<(PathBuf, Vec<LintProblem>)> = Vec::new();
    let store = |misses: &mut Vec<(PathBuf, Vec<LintProblem>)>| {
        settings.store_lint_batch(
            std::mem::take(misses)
                .iter()
                .map(|(path, problems)| (path.as_path(), problems.as_slice())),
        )
    };
    let mut stored = Ok(());
    ryl::cli_support::try_for_each_ordered(files, compute, |idx, (result, stderr)| {
        let (outcome, entry) = result?;
        if let (Some(entry), Ok(problems)) = (entry, &outcome) {
            misses.push((entry, problems.clone()));
            if misses.len() == CACHE_BATCH {
                stored = std::mem::replace(&mut stored, Ok(()))
                    .and_then(|()| store(&mut misses));
            }
        }
        emit(idx, (outcome, stderr));
        Ok::<(), String>(())
    })?;
    stored.and_then(|()| store(&mut misses))
}

fn warn_cached_encoding_override() {
    if std::env::var("YAMLLINT_FILE_ENCODING").is_ok() {
        ryl::decoder::warn_encoding_override();
    }
}

type LintOutcome = Result<Vec<LintProblem>, String>;

/// The tally behind the exit code, independent of which formats render the records.
#[derive(Default)]
struct LintSummary {
    has_error: bool,
    has_warning: bool,
    problem_count: usize,
    hidden_unsafe_fixes: usize,
}

impl LintSummary {
    /// Filter and tally one lint outcome into its [`FileRecord`]. `no_warnings` drops
    /// warning-level diagnostics before they are kept or counted.
    fn record<'a>(
        &mut self,
        path: &'a Path,
        outcome: LintOutcome,
        no_warnings: bool,
    ) -> FileRecord<'a> {
        let (kept, error) = match outcome {
            // A crafted filename could otherwise inject terminal escapes or, via a newline, a
            // GitHub workflow command.
            Err(message) => {
                self.has_error = true;
                self.problem_count += 1;
                (Vec::new(), Some(sanitize_control(&message).into_owned()))
            }
            Ok(mut kept) => {
                kept.retain(|problem| {
                    !(no_warnings && problem.level == Severity::Warning)
                });
                for problem in &kept {
                    match problem.level {
                        Severity::Error => self.has_error = true,
                        Severity::Warning => self.has_warning = true,
                    }
                }
                self.problem_count += kept.len();
                self.hidden_unsafe_fixes += kept
                    .iter()
                    .filter(|problem| problem.hidden_unsafe_fix)
                    .count();
                (kept, None)
            }
        };
        FileRecord {
            path,
            kept,
            error,
            diff: None,
        }
    }
}

type FixRuleCounts = [usize; ALL_RULE_IDS.len()];

/// A file's reported problems per rule with a safe or unsafe fix, so a fix that adds
/// another rule's problem cannot cancel one it cleared.
fn fix_rule_counts(outcome: &LintOutcome, no_warnings: bool) -> FixRuleCounts {
    let mut counts = [0; ALL_RULE_IDS.len()];
    for problem in outcome.iter().flatten() {
        if !(no_warnings && problem.level == Severity::Warning)
            && let Some(rule) = problem.rule
            && SAFE_FIX_RULE_IDS
                .iter()
                .chain(&UNSAFE_FIX_RULE_IDS)
                .any(|id| *id == rule)
            && let Some(idx) = ALL_RULE_IDS.iter().position(|id| *id == rule)
        {
            counts[idx] += 1;
        }
    }
    counts
}

fn pluralize(singular: &str, count: usize) -> &str {
    if count == 1 { singular } else { "problems" }
}
