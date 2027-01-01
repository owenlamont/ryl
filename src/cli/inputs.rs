use std::borrow::Cow;
use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ryl::cli_support::{
    CliConfigFlags, ConfigCache, LintFile, ResolvedConfig, lexical_abspath,
    resolve_ctx, sanitize_control,
};
use ryl::config::{
    ConfigContext, Env, LocalSchemasEnv, Overrides, SourceKind, YamlLintConfig,
    discover_config_with, is_inline_toml,
};
use ryl::decoder;
use ryl::directives::starts_with_jinja_header;
use ryl::discover::{is_walked_file, walk_dir};

use crate::cli::args::{LintArgs, cli_config_flags};

const NO_RULES_ENABLED_ERROR: &str = "error: configuration enables no rules, so nothing would be linted; enable at \
     least one rule in the existing configuration, or pass '--enable ALL'";

const NO_CONFIG_ERROR: &str = "error: no configuration found and ryl enables no rules by default; create a \
     config that enables rules, run 'ryl init' to write a starter config, or pass '--enable ALL'";

pub(crate) fn no_rules_error(config_found: bool) -> String {
    if config_found {
        NO_RULES_ENABLED_ERROR.to_string()
    } else {
        NO_CONFIG_ERROR.to_string()
    }
}

type Candidate<'a> = Result<(Cow<'a, Path>, bool), String>;

fn gather_inputs(inputs: &[PathBuf]) -> impl Iterator<Item = Candidate<'_>> {
    let (directories, explicit): (Vec<_>, Vec<_>) = inputs
        .iter()
        .map(PathBuf::as_path)
        .partition(|path| path.is_dir());
    directories
        .into_iter()
        .flat_map(walk_dir)
        .filter_map(|entry| match entry {
            Ok(entry) => is_walked_file(&entry)
                .then(|| Ok((Cow::Owned(entry.into_path()), false))),
            Err(error) => error
                .io_error()
                .is_some_and(|io| io.kind() == ErrorKind::Unsupported)
                .then(|| Err(error.to_string())),
        })
        .chain(
            explicit
                .into_iter()
                .map(|path| Ok((Cow::Borrowed(path), true))),
        )
}

fn cli_overrides(args: &LintArgs) -> Overrides {
    Overrides {
        config_file: args.source.config_file.clone(),
        config_data: args.source.config_data.as_ref().map(|raw| {
            if !raw.is_empty() && !raw.contains(':') && !is_inline_toml(raw) {
                format!("extends: {raw}")
            } else {
                raw.clone()
            }
        }),
    }
}

pub(crate) fn discover_cli_config(
    inputs: &[PathBuf],
    args: &LintArgs,
) -> Result<ConfigContext, String> {
    discover_config_with(inputs, &cli_overrides(args), cli_config_flags(args).env())
}

fn build_global_cfg(
    inputs: &[PathBuf],
    args: &LintArgs,
) -> Result<Option<ConfigContext>, String> {
    if args.source.config_data.is_some()
        || args.source.config_file.is_some()
        || std::env::var("YAMLLINT_CONFIG_FILE").is_ok()
    {
        discover_cli_config(inputs, args).map(Some)
    } else {
        Ok(None)
    }
}

/// The config behind run-level output and strict settings: the global one, or the first
/// project config discovered along the inputs (argument-order sensitive), whose remote
/// schemas stay unfetched.
///
/// # Errors
///
/// Propagates config discovery/parse/validation errors, including for empty inputs.
pub(crate) fn run_config<'a>(
    global_cfg: Option<&'a ResolvedConfig>,
    inputs: &[PathBuf],
    args: &LintArgs,
) -> Result<Cow<'a, YamlLintConfig>, String> {
    if let Some(ctx) = global_cfg {
        return Ok(Cow::Borrowed(&ctx.config));
    }
    let flags = cli_config_flags(args);
    let env: &dyn Env = if flags.format_only {
        flags.env()
    } else {
        &LocalSchemasEnv
    };
    discover_config_with(inputs, &cli_overrides(args), env)
        .map(|ctx| Cow::Owned(ctx.config))
}

pub(crate) fn file_paths(files: &[LintFile]) -> impl Iterator<Item = &Path> {
    files.iter().map(|(path, ..)| path.as_path())
}

type CollectedFiles = (Option<Arc<ResolvedConfig>>, Vec<LintFile>, Option<bool>);

/// The deduplicated files the (non-stdin) inputs select, with the global config they were
/// resolved under and [`gather_lint_files`]' no-rules marker; config notices are emitted.
///
/// # Errors
///
/// A usage error for `--stdin-filename` without `-` or for no inputs; otherwise propagates
/// a config or source-kind error.
pub(crate) fn collect_files(args: &LintArgs) -> Result<CollectedFiles, String> {
    if args.source.stdin_filename.is_some() {
        return Err(
            "error: `--stdin-filename` only applies when reading from stdin (`-`)"
                .to_string(),
        );
    }

    if args.source.inputs.is_empty() {
        return Err(
            "error: expected one or more paths (files and/or directories), or `-` for stdin"
                .to_string(),
        );
    }

    let flags = cli_config_flags(args);
    let mut notices = Vec::new();
    let global_cfg = if let Some(mut ctx) = build_global_cfg(&args.source.inputs, args)?
    {
        notices = ctx.notices;
        notices.extend(flags.apply(&mut ctx.config, &ctx.base_dir)?);
        Some(Arc::new(ResolvedConfig {
            base_dir: ctx.base_dir,
            config: Arc::new(ctx.config),
            found: ctx.config_found | flags.enable.is_some(),
        }))
    } else {
        None
    };
    let mut cache = ConfigCache::default();
    let mut files: Vec<LintFile> = Vec::new();
    let ruleless_config_found = gather_lint_files(
        gather_inputs(&args.source.inputs),
        global_cfg.as_ref(),
        &flags,
        &mut cache,
        &mut notices,
        &mut files,
    )?;
    emit_notices(&notices, args.lint.compatibility.no_warnings);
    Ok((global_cfg, files, ruleless_config_found))
}

/// Whether the file opens with a Jinja renderer header; an unreadable file reads as not,
/// so its read error surfaces where the file is linted. The encoding override is read
/// directly so its warning prints once, where the file is read.
pub(crate) fn has_jinja_header(path: &Path) -> bool {
    let encoding = std::env::var("YAMLLINT_FILE_ENCODING").ok();
    std::fs::read(path)
        .ok()
        .and_then(|bytes| {
            decoder::decode_bytes_with_override(bytes, encoding.as_deref()).ok()
        })
        .is_some_and(|text| starts_with_jinja_header(&text))
}

pub(crate) fn jinja_template_error(path: &Path) -> String {
    format!(
        "{}: a Jinja template (`#!` renderer header); ryl does not lint or format \
         templates",
        path.display()
    )
}

/// Config notices are all warnings, so `--no-warnings` silences them.
pub(crate) fn emit_notices(notices: &[String], no_warnings: bool) {
    if no_warnings {
        return;
    }
    let mut seen = HashSet::new();
    for notice in notices.iter().filter(|notice| seen.insert(*notice)) {
        eprintln!("{}", sanitize_control(notice));
    }
}

fn gather_lint_files<'a>(
    candidates: impl Iterator<Item = Candidate<'a>>,
    global_cfg: Option<&Arc<ResolvedConfig>>,
    flags: &CliConfigFlags,
    cache: &mut ConfigCache,
    notices: &mut Vec<String>,
    files: &mut Vec<LintFile>,
) -> Result<Option<bool>, String> {
    // `config_found` of the first selected file that enables no rules, so a no-rules run
    // reports the right message for that file ("no config found" vs "config enables no
    // rules"). `None` means every selected file enables at least one rule.
    let mut ruleless_config_found = None;
    // De-duplicate across the walk and explicit args, so a file listed twice is linted once
    // (and `--diff` does not emit a duplicate patch block that fails to apply).
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for candidate in candidates {
        let (candidate, explicit) = candidate?;
        let path = candidate.as_ref();
        let (context, file_notices) = resolve_ctx(path, global_cfg, flags, cache)?;
        let (cfg, base_dir) = (&context.config, &context.base_dir);
        notices.extend(file_notices);
        if cfg.is_file_ignored(path, base_dir) {
            continue;
        }
        let kind = match cfg.source_kind(path, base_dir)? {
            Some(kind) => kind,
            None if explicit => {
                return Err(format!(
                    "{}: no source kind matches; add a matching glob under \
                     [files].yaml or [files].markdown",
                    path.display()
                ));
            }
            None => continue,
        };
        if explicit && kind == SourceKind::Yaml && has_jinja_header(path) {
            return Err(jinja_template_error(path));
        }
        if !seen.insert(lexical_abspath(path)) {
            continue;
        }
        if !cfg.enables_any_rule() && ruleless_config_found.is_none() {
            ruleless_config_found = Some(context.found);
        }
        files.push((candidate.into_owned(), context, kind));
    }

    Ok(ruleless_config_found)
}
