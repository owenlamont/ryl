use std::collections::HashSet;
use std::path::Path;

#[cfg(not(unix))]
use same_file::Handle;

use crate::cli_support::LintFile;
use crate::config::{SourceKind, YamlLintConfig};
use crate::decoder;
use crate::fix::{Rewrite, RewriteOutcome, rewrite_checked, skip_notice};
use crate::lint::{self, LintProblem};

#[derive(Debug, Clone, Default)]
pub struct FixStats {
    pub before: Vec<Result<Vec<LintProblem>, String>>,
    pub after: Vec<Result<Vec<LintProblem>, String>>,
    pub leading_notices: Vec<u8>,
    pub changed_files: usize,
    /// Per-file skip notices and format errors, in input order.
    pub notices: Vec<u8>,
    pub file_notices: Vec<Vec<u8>>,
    pub skipped: Vec<usize>,
    /// Input index and error for files that could not be read or written.
    pub errors: Vec<(usize, String)>,
}

/// `std::fs::write` follows symlinks, so `--fix` (and `--diff`, its preview) skips a
/// symlinked input with a warning rather than let an untrusted tree redirect the write
/// (`innocent.yaml -> ~/.bashrc`); read-only linting is unaffected. Best-effort: only the
/// final component is checked, not atomically (a full defense needs `O_NOFOLLOW`).
pub(super) fn symlink_notice(path: &Path, flag: &str) -> Option<String> {
    is_symlink(path).then(|| {
        format!(
            "skipping {}: refusing to follow a symlink for {flag}\n",
            crate::cli_support::sanitize_control(&path.display().to_string())
        )
    })
}

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

#[cfg(unix)]
pub(crate) fn file_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::symlink_metadata(path).ok()?;
    Some((metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
pub(crate) fn file_identity(path: &Path) -> Option<Handle> {
    Handle::from_path(path).ok()
}

/// Apply `rewrite` to each file in place, writing each file as soon as it is rewritten.
#[must_use]
pub fn rewrite_files(
    files: &[LintFile],
    rewrite: Rewrite,
    notice: Notice<'_>,
) -> FixStats {
    let mut stats = FixStats::default();
    let batches = hard_link_batches(files);
    let aliases = rewrite == Rewrite::Fix
        && (batches.len() > 1 || files.iter().any(|file| is_symlink(&file.0)));
    let original = aliases.then(|| check_files(files, notice));
    let notice: Notice<'_> = if aliases { &|_, _| {} } else { notice };
    for batch in batches {
        let _ = read_in_order(
            &files[batch.clone()],
            notice,
            ReadOptions {
                follow_symlinks: false,
            },
            |decoded, file| rewrite_file(&decoded, file, rewrite),
            |offset, (mut result, stderr)| {
                let index = batch.start + offset;
                let notice_start = stats.notices.len();
                let path = &files[index].0;
                if rewrite == Rewrite::Fix {
                    stats.before.push(
                        result
                            .as_mut()
                            .map(|output| std::mem::take(&mut output.before))
                            .map_err(|error| error.clone()),
                    );
                    stats.after.push(
                        result
                            .as_mut()
                            .map(|output| std::mem::take(&mut output.after))
                            .map_err(|error| error.clone()),
                    );
                }
                if let Some(notice) = symlink_notice(path, rewrite.flag()) {
                    stats.notices.extend_from_slice(notice.as_bytes());
                    stats
                        .file_notices
                        .push(stats.notices[notice_start..].to_vec());
                    stats.skipped.push(index);
                    return Ok(());
                }
                if rewrite == Rewrite::Fix && !aliases {
                    stats.leading_notices.extend(stderr);
                } else {
                    stats.notices.extend(stderr);
                }
                match result {
                    Ok(output) => {
                        let skipped = output.skipped;
                        stats.changed_files += usize::from(output.rewritten.is_some());
                        if !skipped.is_empty() {
                            stats.skipped.push(index);
                        }
                        for problem in &skipped {
                            stats.notices.extend_from_slice(
                                skip_notice(path, problem, rewrite.flag()).as_bytes(),
                            );
                        }
                    }
                    Err(error) => {
                        if rewrite == Rewrite::Format {
                            let notice = crate::cli_support::sanitize_control(&error);
                            stats.notices.extend_from_slice(
                                format!("error: {notice}\n").as_bytes(),
                            );
                        }
                        stats.errors.push((index, error));
                    }
                }
                stats
                    .file_notices
                    .push(stats.notices[notice_start..].to_vec());
                Ok(())
            },
        );
    }
    if let Some((before, notices)) = original {
        stats.before = before;
        stats.leading_notices = notices;
        stats.after = check_files(files, &|_, _| {}).0;
        stats
            .errors
            .extend(
                stats
                    .after
                    .iter()
                    .enumerate()
                    .filter_map(|(index, outcome)| {
                        outcome.as_ref().err().map(|error| (index, error.clone()))
                    }),
            );
        for (index, error) in &stats.errors {
            stats.before[*index] = Err(error.clone());
            stats.after[*index] = Err(error.clone());
        }
    }
    stats
}

fn rewrite_file(
    decoded: &decoder::DecodedFile,
    (path, context, kind): &LintFile,
    rewrite: Rewrite,
) -> Result<RewriteOutcome, String> {
    let base = &context.base_dir;
    let cfg = rewrite_schemas(
        &context.config,
        decoded.content(),
        path,
        base,
        *kind,
        rewrite,
    )?;
    let output = rewrite_checked(
        decoded.content(),
        &cfg,
        path,
        base,
        *kind,
        rewrite,
        rewrite == Rewrite::Fix,
    );
    if let Some(rewritten) = &output.rewritten {
        decoded.write(path, rewritten)?;
    }
    Ok(output)
}

pub(super) fn rewrite_schemas<'a>(
    cfg: &'a YamlLintConfig,
    text: &str,
    path: &Path,
    base: &Path,
    kind: SourceKind,
    rewrite: Rewrite,
) -> Result<std::borrow::Cow<'a, YamlLintConfig>, String> {
    if rewrite == Rewrite::Format {
        return Ok(std::borrow::Cow::Borrowed(cfg));
    }
    cfg.document_schemas(text, Some(path), base, kind, &crate::config::SystemEnv)
        .map_err(|error| error.to_string())
}

fn check_files(
    files: &[LintFile],
    notice: Notice<'_>,
) -> (Vec<Result<Vec<LintProblem>, String>>, Vec<u8>) {
    let mut outcomes = Vec::new();
    let mut notices = Vec::new();
    let _ = read_in_order(
        files,
        notice,
        ReadOptions {
            follow_symlinks: true,
        },
        |decoded, (path, context, kind)| {
            let base_dir = &context.base_dir;
            let cfg = context
                .config
                .document_schemas(
                    decoded.content(),
                    Some(path),
                    base_dir,
                    *kind,
                    &crate::config::SystemEnv,
                )
                .map_err(|error| error.to_string())?;
            Ok(match kind {
                SourceKind::Yaml => lint::lint_str_with_repair_help(
                    decoded.content(),
                    path,
                    &cfg,
                    base_dir,
                ),
                SourceKind::Markdown => crate::markdown_embed::lint_markdown_str(
                    decoded.content(),
                    path,
                    &cfg,
                    base_dir,
                ),
            })
        },
        |_, (outcome, stderr)| {
            outcomes.push(outcome);
            notices.extend(stderr);
            Ok(())
        },
    );
    (outcomes, notices)
}

#[derive(Clone, Copy)]
pub(super) struct ReadOptions {
    pub(super) follow_symlinks: bool,
}

/// Input ranges in which no two paths name the same file, so the later path of a hard link
/// is read only after the earlier one is written.
fn hard_link_batches(files: &[LintFile]) -> Vec<std::ops::Range<usize>> {
    let mut batches = Vec::new();
    let mut start = 0;
    let mut seen = HashSet::new();
    for (index, (path, ..)) in files.iter().enumerate() {
        let Some(identity) = file_identity(path) else {
            continue;
        };
        if seen.contains(&identity) {
            batches.push(start..index);
            seen.clear();
            start = index;
        }
        seen.insert(identity);
    }
    batches.push(start..files.len());
    batches
}

/// Inspect decoded regular-file content before rewriting.
pub type Notice<'a> = &'a (dyn Fn(&str, &LintFile) + Sync);

/// Read and replay each result and its stderr in input order.
pub(super) fn read_in_order<T: Send>(
    files: &[LintFile],
    notice: Notice<'_>,
    options: ReadOptions,
    compute: impl Fn(decoder::DecodedFile, &LintFile) -> Result<T, String> + Sync,
    emit: impl FnMut(usize, (Result<T, String>, Vec<u8>)) -> Result<(), String>,
) -> Result<(), String> {
    crate::cli_support::try_for_each_ordered(
        files,
        |file| {
            let file_type =
                std::fs::symlink_metadata(&file.0).map(|meta| meta.file_type());
            if !options.follow_symlinks
                && file_type.as_ref().is_ok_and(std::fs::FileType::is_symlink)
            {
                return Err(format!("skipped symlink {}", file.0.display()));
            }
            match decoder::read_file_lossless(&file.0) {
                Ok(decoded) => {
                    if file_type.is_ok_and(|kind| {
                        kind.is_file() || options.follow_symlinks && kind.is_symlink()
                    }) {
                        notice(decoded.content(), file);
                    }
                    compute(decoded, file)
                }
                Err(error) => Err(error),
            }
        },
        emit,
    )
}
