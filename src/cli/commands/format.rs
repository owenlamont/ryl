use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use ryl::cli_support::sanitize_control;
use ryl::config::YamlLintConfig;
use ryl::fix::{
    DiffStats, Rewrite, diff_files, rewrite_files, rewrite_str, skip_notice,
};
use ryl::{LintProblem, decoder};

use crate::cli::args::{
    CliFormat, CompatibilityLintFlags, FormatArgs, LintArgs, LintFlags,
};
use crate::cli::inputs::{collect_files, file_paths, run_config};
use crate::cli::output::{
    OutputTarget, config_or_default_targets, default_target, github_target,
    reject_input_collisions, validate_targets,
};
use crate::cli::preview::{Preview, PreviewOutput};
use crate::cli::printer::RecordStream;
use crate::cli::stdin::{
    read_stdin_decoded, resolve_stdin_ctx, resolve_stdin_kind, stdin_preview,
    stdin_requested,
};
use crate::cli::{cache, deprecation};

/// Stderr notice for a file `--fix`/`--diff` left untouched, or for a rule's finding it
/// could not fix. Path and message are user-controlled, so both are sanitized; `action` is
/// the literal flag name.
fn eprint_skip_notice(path: &Path, problem: &LintProblem, action: &str) {
    eprint!("{}", skip_notice(path, problem, action));
}

fn format_lint_args(format: &FormatArgs) -> LintArgs {
    LintArgs {
        format_only: true,
        source: format.source.clone(),
        lint: LintFlags {
            compatibility: CompatibilityLintFlags {
                no_warnings: format.no_warnings,
                ..CompatibilityLintFlags::default()
            },
            markdown: format.markdown,
            ..LintFlags::default()
        },
        ..LintArgs::default()
    }
}

/// `ryl format`: rewrite each input in place (stdin to stdout), or preview with
/// `--check`/`--diff`. Unlike `check`, a config enabling no rules is not an error.
///
/// # Errors
///
/// A usage or config error, or a file that cannot be read or written.
pub(crate) fn run_format(format: &FormatArgs) -> Result<ExitCode, String> {
    let args = format_lint_args(format);
    let preview = if format.diff {
        Some(Preview::Diff)
    } else {
        format.check.then_some(Preview::Check)
    };
    if stdin_requested(&args.source)? {
        return run_stdin_format(&args, preview, format.output_format);
    }
    let (global_cfg, files, _) = collect_files(&args)?;
    warn_format_conflicts(files.iter().map(|(_, context, _)| &*context.config), &args);
    let settings = args.source.cache_settings();
    let mut pending = Vec::new();
    let mut entries = Vec::new();
    let mut cache_hits = Vec::new();
    let notice = deprecation::file_notice(format.no_warnings);
    for file @ (path, context, kind) in &files {
        let symlink = std::fs::symlink_metadata(path)
            .is_ok_and(|metadata| metadata.file_type().is_symlink());
        let entry = if format.diff || symlink {
            None
        } else {
            settings.entry(file, "format", None)?
        };
        let (entry, bytes) = entry.unzip();
        let hit = entry.as_deref().is_some_and(cache::clean_hit);
        if let Some(bytes) = bytes.filter(|_| hit) {
            deprecation::record_bytes(
                &bytes,
                &context.config,
                *kind,
                format.no_warnings,
            );
        }
        cache_hits.push(hit);
        if !hit {
            pending.push(file.clone());
            entries.push(entry);
        }
    }
    if let Some(preview) = preview {
        let output_config = if preview == Preview::Check {
            Some(run_config(
                global_cfg.as_deref(),
                &args.source.inputs,
                &args,
            )?)
        } else {
            None
        };
        let targets =
            format_targets(preview, format.output_format, output_config.as_deref())?;
        reject_input_collisions(&targets, file_paths(&files))?;
        let prefixes = cache_notice_prefixes(&cache_hits);
        let findings = RecordStream::open(&targets, file_paths(&pending))?;
        let mut out = PreviewOutput::new(preview, Some(findings));
        let stats = diff_files(
            &pending,
            (Rewrite::Format, preview.flag()),
            (&prefixes, &notice),
            &mut |path, outcome| out.push(path, outcome),
        )?;
        let pending = stats.changed_files + stats.refused_files;
        if preview == Preview::Check && pending == 0 && !stats.skipped {
            for entry in entries.into_iter().flatten() {
                cache::mark_clean(&entry)?;
            }
        }
        return out.finish(&stats, cache_hits.iter().filter(|hit| **hit).count());
    }
    let mut stats = rewrite_files(&pending, Rewrite::Format, &notice);
    for (index, entry) in entries.into_iter().enumerate() {
        if stats.errors.iter().any(|(failed, _)| *failed == index)
            || stats.skipped.contains(&index)
        {
            continue;
        }
        if entry.is_some() {
            settings
                .entry(&pending[index], "format", None)
                .and_then(|current| {
                    current
                        .as_ref()
                        .map(|(path, _)| cache::mark_clean(path))
                        .transpose()
                })?;
        }
    }
    stats.notices = ordered_cache_notices(&cache_hits, &stats.file_notices);
    let _ = std::io::stderr().write_all(&stats.notices);
    Ok(if stats.errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    })
}

fn ordered_cache_notices(cache_hits: &[bool], file_notices: &[Vec<u8>]) -> Vec<u8> {
    let mut pending = file_notices.iter();
    let mut ordered = Vec::new();
    for hit in cache_hits {
        if *hit {
            ordered.extend_from_slice(cache_hit_notice());
        } else {
            ordered.extend_from_slice(
                pending.next().expect("each cache miss has notices"),
            );
        }
    }
    ordered
}

fn cache_notice_prefixes(cache_hits: &[bool]) -> Vec<Vec<u8>> {
    let mut prefixes = vec![Vec::new()];
    for hit in cache_hits {
        if *hit {
            prefixes
                .last_mut()
                .expect("the first notice bucket exists")
                .extend_from_slice(cache_hit_notice());
        } else {
            prefixes.push(Vec::new());
        }
    }
    prefixes
}

fn cache_hit_notice() -> &'static [u8] {
    if std::env::var("YAMLLINT_FILE_ENCODING").is_ok() {
        decoder::ENCODING_OVERRIDE_WARNING
    } else {
        &[]
    }
}

/// Under `--check`, `--output-format` beats `[output]`; `--diff` keeps the default target,
/// as in ruff.
fn format_targets(
    preview: Preview,
    output_format: Option<CliFormat>,
    config: Option<&YamlLintConfig>,
) -> Result<Vec<OutputTarget>, String> {
    let targets = match (preview, output_format) {
        (Preview::Diff, _) => vec![default_target(CliFormat::Auto)],
        (Preview::Check, Some(choice)) => vec![default_target(choice)],
        (Preview::Check, None) => config_or_default_targets(config)?,
    };
    validate_targets(&targets, preview == Preview::Diff)?;
    deprecation::set_github_output(github_target(&targets));
    Ok(targets)
}

fn warn_format_conflicts<'a>(
    configs: impl IntoIterator<Item = &'a YamlLintConfig>,
    args: &LintArgs,
) {
    if args.lint.compatibility.no_warnings {
        return;
    }
    let mut distinct: Vec<&YamlLintConfig> = Vec::new();
    for cfg in configs {
        if !distinct.iter().any(|seen| seen.source() == cfg.source()) {
            distinct.push(cfg);
        }
    }
    for cfg in &distinct {
        let prefix = match (distinct.len() > 1, cfg.source()) {
            (true, Some(path)) => {
                format!("{}: ", sanitize_control(&path.display().to_string()))
            }
            _ => String::new(),
        };
        for warning in ryl::format::conflicts(cfg) {
            eprintln!("warning: {prefix}{warning}");
        }
    }
}

/// `ryl format -`: the formatted text goes to stdout, an ignored `--stdin-filename` passing
/// through unchanged.
fn run_stdin_format(
    args: &LintArgs,
    preview: Option<Preview>,
    output_format: Option<CliFormat>,
) -> Result<ExitCode, String> {
    let (path, base_dir, cfg, apply_yaml_files, _) = resolve_stdin_ctx(args)?;
    let kind = resolve_stdin_kind(args, &cfg, &path, &base_dir, apply_yaml_files)?;
    warn_format_conflicts([&cfg], args);
    if let Some(preview) = preview {
        let targets = format_targets(preview, output_format, Some(&cfg))?;
        reject_input_collisions(&targets, std::iter::once(path.as_path()))?;
        let findings = RecordStream::open(&targets, [path.as_path()])?;
        let mut out = PreviewOutput::new(preview, Some(findings));
        let stats = match kind {
            Some(kind) => stdin_preview(
                &path,
                &base_dir,
                &cfg,
                (kind, Rewrite::Format),
                args.lint.compatibility.no_warnings,
                &mut out,
            )?,
            None => DiffStats::default(),
        };
        return out.finish(&stats, 0);
    }
    let (content, raw) = read_stdin_decoded(&path, kind)??;
    if let Some(kind) = kind {
        deprecation::record(
            content.content(),
            &cfg,
            kind,
            args.lint.compatibility.no_warnings,
        );
    }
    let (formatted, skipped) = kind.map_or((None, Vec::new()), |kind| {
        rewrite_str(
            content.content(),
            &cfg,
            &path,
            &base_dir,
            kind,
            Rewrite::Format,
        )
    });
    for problem in &skipped {
        eprint_skip_notice(&path, problem, Rewrite::Format.flag());
    }
    std::io::stdout()
        .write_all(
            &formatted
                .as_ref()
                .map_or_else(|| raw.into(), |formatted| content.encode(formatted)),
        )
        .expect("stdout accepts the output, as `print!` assumes");
    Ok(ExitCode::SUCCESS)
}
