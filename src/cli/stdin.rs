use std::io::Read;
use std::path::{Path, PathBuf};

use ryl::config::{SourceKind, YamlLintConfig};
use ryl::decoder;
use ryl::directives::starts_with_jinja_header;
use ryl::fix::{DiffStats, Rewrite, decoded_diff_outcome};

use crate::cli::args::{LintArgs, SourceArgs, cli_config_flags};
use crate::cli::deprecation;
use crate::cli::inputs::{discover_cli_config, emit_notices, jinja_template_error};
use crate::cli::preview::PreviewOutput;

const STDIN_LABEL: &str = "<stdin>";

/// Whether the inputs name stdin (`-`), which must then be the only input.
pub(crate) fn stdin_requested(source: &SourceArgs) -> Result<bool, String> {
    let has_stdin = source.inputs.iter().any(|p| p.as_path() == Path::new("-"));
    if has_stdin && source.inputs.len() > 1 {
        return Err(
            "error: `-` (stdin) cannot be combined with other inputs".to_string()
        );
    }
    Ok(has_stdin)
}

/// Resolve the source kind for stdin, or `None` to skip an ignored `--stdin-filename`.
/// `--markdown` forces Markdown; with `--stdin-filename` the kind comes from `[files]` globs
/// (no match is an error); without one the input is YAML.
pub(crate) fn resolve_stdin_kind(
    args: &LintArgs,
    cfg: &YamlLintConfig,
    path: &Path,
    base_dir: &Path,
    apply_yaml_files: bool,
) -> Result<Option<SourceKind>, String> {
    if apply_yaml_files && cfg.is_file_ignored(path, base_dir) {
        return Ok(None);
    }
    if args.lint.markdown {
        return Ok(Some(SourceKind::Markdown));
    }
    if !apply_yaml_files {
        return Ok(Some(SourceKind::Yaml));
    }
    match cfg.source_kind(path, base_dir)? {
        Some(kind) => Ok(Some(kind)),
        // No-kind match is an error, like an explicitly-passed file (see `gather_lint_files`).
        None => Err(format!(
            "{}: no source kind matches; add a matching glob under \
             [files].yaml or [files].markdown",
            path.display()
        )),
    }
}

type StdinRead = Result<(decoder::DecodedFile, Vec<u8>), String>;

/// Read and decode stdin; the outer error refuses a YAML Jinja template, the inner one is
/// a read or decode failure.
pub(crate) fn read_stdin_decoded(
    path: &Path,
    kind: Option<SourceKind>,
) -> Result<StdinRead, String> {
    let read_error = |err: String| format!("failed to read {}: {err}", path.display());
    let mut buf = Vec::new();
    if let Err(err) = std::io::stdin().read_to_end(&mut buf) {
        return Ok(Err(read_error(err.to_string())));
    }
    let decoded = decoder::decode_bytes_lossless(&buf);
    if kind == Some(SourceKind::Yaml)
        && decoded
            .as_ref()
            .is_ok_and(|content| starts_with_jinja_header(content.content()))
    {
        return Err(jinja_template_error(path));
    }
    Ok(decoded.map(|content| (content, buf)).map_err(read_error))
}

pub(crate) fn stdin_preview<'a>(
    path: &'a Path,
    base_dir: &Path,
    cfg: &YamlLintConfig,
    (kind, rewrite): (SourceKind, Rewrite),
    no_warnings: bool,
    out: &mut PreviewOutput<'a>,
) -> Result<DiffStats, String> {
    let (decoded, _) = read_stdin_decoded(path, Some(kind))??;
    let cfg = if rewrite == Rewrite::Fix {
        cfg.document_schemas(
            decoded.content(),
            (path != Path::new("<stdin>")).then_some(path),
            base_dir,
            kind,
            &ryl::config::SystemEnv,
        )
        .map_err(|error| error.to_string())?
    } else {
        std::borrow::Cow::Borrowed(cfg)
    };
    deprecation::record(decoded.content(), &cfg, kind, no_warnings);
    let outcome = decoded_diff_outcome(&decoded, &cfg, path, base_dir, kind, rewrite);
    let mut stats = DiffStats::default();
    stats.record(path, &outcome, out.preview.flag());
    out.push(path, outcome);
    Ok(stats)
}

pub(crate) fn resolve_stdin_ctx(
    args: &LintArgs,
) -> Result<(PathBuf, PathBuf, YamlLintConfig, bool, bool), String> {
    let (path, apply_yaml_files) = match args.source.stdin_filename.clone() {
        Some(name) => (name, true),
        None => (PathBuf::from(STDIN_LABEL), false),
    };
    let anchor = if apply_yaml_files {
        path.clone()
    } else {
        PathBuf::from(".")
    };
    let mut ctx = discover_cli_config(std::slice::from_ref(&anchor), args)?;
    let mut cfg = ctx.config;
    let flags = cli_config_flags(args);
    ctx.notices.extend(flags.apply(&mut cfg, &ctx.base_dir)?);
    emit_notices(&ctx.notices, args.lint.compatibility.no_warnings);
    if !apply_yaml_files {
        cfg.disable_path_based_rule_ignores();
    }
    Ok((
        path,
        ctx.base_dir,
        cfg,
        apply_yaml_files,
        ctx.config_found || flags.enable.is_some(),
    ))
}
