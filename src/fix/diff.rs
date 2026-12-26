use std::io::Write;
use std::path::Path;

use similar::TextDiff;

use crate::cli_support::LintFile;
use crate::config::{SourceKind, YamlLintConfig};
use crate::decoder;
use crate::fix::files::{
    Notice, ReadOptions, read_in_order, rewrite_schemas, symlink_notice,
};
use crate::fix::markdown::{MarkdownRefusal, fix_markdown_cached, region_skips};
use crate::fix::{
    Rewrite, rewrite_parse_gate, rewrite_parse_notice, rewritten, skip_notice,
    unfixed_with_analysis,
};
use crate::format::{FormatCache, positions};
use crate::lint::{self, LintProblem};
use crate::markdown_embed::markdown_region_problems;

/// A rewrite preview; formatting changes can have no applicable text diff.
#[derive(Debug, Default)]
pub struct DiffOutcome {
    pub changed: bool,
    pub diff: Option<String>,
    pub skipped: Vec<LintProblem>,
    pub problems: Vec<LintProblem>,
}

/// Aggregated `--diff` results across all linted files.
#[derive(Debug, Default)]
pub struct DiffStats {
    pub changed_files: usize,
    /// Files a format preview would leave unchanged with a refusal among their findings.
    pub refused_files: usize,
    /// Per-file stderr, including skip notices, in input order.
    pub notices: Vec<u8>,
    pub skipped: bool,
    /// Files read that would not change and drew no skip.
    pub unchanged: usize,
}

impl DiffStats {
    pub fn record(&mut self, path: &Path, outcome: &DiffOutcome, flag: &str) {
        self.changed_files += usize::from(outcome.changed);
        let refused = !outcome.changed && !outcome.problems.is_empty();
        self.refused_files += usize::from(refused);
        self.unchanged +=
            usize::from(!outcome.changed && !refused && outcome.skipped.is_empty());
        self.skipped |= !outcome.skipped.is_empty();
        for problem in &outcome.skipped {
            self.notices
                .extend_from_slice(skip_notice(path, problem, flag).as_bytes());
        }
    }
}

fn cwd_relative_label(path: &Path) -> String {
    let cwd = std::env::current_dir().unwrap_or_default();
    #[cfg(windows)]
    let label = {
        let rooted = match path.components().next() {
            Some(std::path::Component::Prefix(prefix))
                if matches!(prefix.kind(), std::path::Prefix::Disk(_))
                    && !path.has_root() =>
            {
                let std::path::Prefix::Disk(drive) = prefix.kind() else {
                    unreachable!()
                };
                std::path::absolute(format!("{}:", char::from(drive)))
                    .expect("an input drive is absolutizable")
                    .join(
                        path.strip_prefix(prefix.as_os_str())
                            .expect("the prefix came from this path"),
                    )
            }
            _ => cwd.join(path),
        };
        let mut absolute = std::path::PathBuf::new();
        for component in rooted.components() {
            if component == std::path::Component::ParentDir {
                absolute.pop();
            } else {
                absolute.push(component.as_os_str());
            }
        }
        windows_diff_label(&absolute.to_string_lossy(), &cwd.to_string_lossy())
    };
    #[cfg(not(windows))]
    let label = {
        let abspath = crate::cli_support::lexical_abspath(path);
        abspath.trim_prefix(&cwd).display().to_string()
    };
    crate::cli_support::sanitize_control(&label).into_owned()
}

#[must_use]
pub fn windows_diff_label(path: &str, cwd: &str) -> String {
    let path = diff_display_path(path);
    let cwd = diff_display_path(cwd);
    if path == cwd {
        String::new()
    } else {
        path.trim_prefix(&format!("{}/", cwd.trim_end_matches('/')))
            .to_owned()
    }
}

fn diff_display_path(path: &str) -> String {
    let label = path.replace('\\', "/");
    if let Some(unc) = label.strip_prefix("//?/UNC/") {
        format!("//{unc}")
    } else {
        label.trim_prefix("//?/").to_owned()
    }
}

/// A unified diff, or `None` when identical, like `ruff check --diff`: 3 context lines
/// (pinned against a `similar` default change) and a plain `--- path`/`+++ path` header,
/// CWD-relative (so `git apply -p0` works) and sanitized
/// against injected escapes or forged hunks. The body is verbatim.
pub(crate) fn render_unified_diff(
    original: &str,
    fixed: &str,
    path: &Path,
) -> Option<String> {
    if original == fixed {
        return None;
    }
    let label = cwd_relative_label(path);
    // git/patch headers use forward slashes; normalize the Windows `\` (Unix leaves `\`
    // alone, where it is a filename character, not a separator).
    #[cfg(windows)]
    let label = label.replace('\\', "/");
    // Split on `\n` only (not `similar`'s CR-aware `from_lines`) so a bare `\r` is diff
    // *content* `git apply` matches byte-for-byte. Identical to `from_lines` on LF/CRLF; a
    // side ending in a bare `\r` is unrenderable and `diff_outcome` skips it before here.
    let original_lines: Vec<&str> = original.split_inclusive('\n').collect();
    let fixed_lines: Vec<&str> = fixed.split_inclusive('\n').collect();
    Some(
        TextDiff::configure()
            .newline_terminated(true)
            .diff_slices(&original_lines, &fixed_lines)
            .unified_diff()
            .context_radius(3)
            .header(&label, &label)
            .to_string(),
    )
}

/// The `--diff` outcome for `content` (file and stdin paths), gated like `--fix`: unparsable
/// YAML yields one skip; Markdown diffs at host level via
/// [`fix_markdown_str`](super::fix_markdown_str), skipping each unparsable region. A path
/// unrepresentable in a diff header is skipped here.
#[must_use]
pub fn diff_outcome(
    content: &str,
    cfg: &YamlLintConfig,
    path: &Path,
    base_dir: &Path,
    kind: SourceKind,
    rewrite: Rewrite,
) -> DiffOutcome {
    let mut outcome = diff_and_skips(content, cfg, path, base_dir, kind, rewrite);
    if rewrite == Rewrite::Format
        && (outcome.diff.is_some() || outcome.changed && outcome.problems.is_empty())
    {
        outcome
            .problems
            .push(would_reformat(outcome.diff.as_deref()));
    }
    if rewrite == Rewrite::Format {
        let (refused, skipped): (Vec<_>, _) = std::mem::take(&mut outcome.skipped)
            .into_iter()
            .partition(|skip| skip.rule.is_some());
        outcome.problems.extend(refused);
        outcome.skipped = skipped;
    }
    if path_unrepresentable_in_diff(path) {
        outcome.diff = None;
        outcome.changed &= rewrite == Rewrite::Format;
        outcome.skipped.push(diff_skip(
            "filename has non-UTF-8 bytes or control characters; no applicable diff path",
        ));
    }
    outcome
}

/// The one finding a file `ryl format` would change gets, at the first change in `diff`
/// (the start, without one), as ruff reports an unformatted file.
fn would_reformat(diff: Option<&str>) -> LintProblem {
    let (line, column) = diff.map_or((1, 1), first_change);
    LintProblem {
        line,
        column,
        level: lint::Severity::Error,
        message: "File would be reformatted".to_string(),
        rule: Some("unformatted"),
        hidden_unsafe_fix: false,
    }
}

/// The 1-based line and character column of the first change a unified `diff` makes to its
/// old text.
fn first_change(diff: &str) -> (usize, usize) {
    let mut lines = diff.lines().skip_while(|line| !line.starts_with("@@"));
    let header = lines
        .next()
        .expect("a diff of changed text has a hunk")
        .trim_start_matches("@@ -");
    let mut line = header
        .split([',', ' '])
        .next()
        .and_then(|start| start.parse::<usize>().ok())
        .map_or(1, |start| start.max(1));
    let mut removed = None;
    for text in lines {
        match text.split_at_checked(1) {
            Some((" ", _)) if removed.is_none() => line += 1,
            Some(("-", old)) => {
                removed.get_or_insert(old);
            }
            Some(("+", new)) => {
                let same = removed.map_or(0, |old: &str| {
                    old.chars()
                        .zip(new.chars())
                        .take_while(|(a, b)| a == b)
                        .count()
                });
                return (line, same + 1);
            }
            Some(("\\", _)) => {}
            _ => break,
        }
    }
    (line, 1)
}

fn diff_and_skips(
    content: &str,
    cfg: &YamlLintConfig,
    path: &Path,
    base_dir: &Path,
    kind: SourceKind,
    rewrite: Rewrite,
) -> DiffOutcome {
    match kind {
        SourceKind::Yaml if crate::directives::disables_file(content) => {
            DiffOutcome::default()
        }
        SourceKind::Yaml => {
            let mut events = match rewrite_parse_gate(content, rewrite) {
                Ok(events) => events,
                Err(problem) => {
                    return DiffOutcome {
                        diff: None,
                        skipped: vec![problem],
                        ..DiffOutcome::default()
                    };
                }
            };
            let mut cache = FormatCache::default();
            let place = (path, base_dir);
            rewrite.apply(content, cfg, place, &[], &mut cache, &mut events);
            let mut skipped = events.output.as_ref().map_or_else(
                || cache.unfixed(content),
                |output| unfixed_with_analysis(output.analysis(), cfg, path, base_dir),
            );
            let fixed = rewritten(content, &cache, &events);
            let changed = fixed != content;
            if rewrite == Rewrite::Format {
                positions::in_input(content, fixed, &mut skipped);
            }
            if changed && ends_in_bare_cr(content, fixed) {
                skipped.push(bare_cr_diff_skip(rewrite));
                return DiffOutcome {
                    changed: rewrite == Rewrite::Format,
                    skipped,
                    ..DiffOutcome::default()
                };
            }
            if let Some(problem) = rewrite_parse_notice(&events, changed) {
                if !changed {
                    skipped.clear();
                }
                skipped.push(problem);
            }
            DiffOutcome {
                changed,
                diff: render_unified_diff(content, fixed, path),
                skipped,
                ..DiffOutcome::default()
            }
        }
        SourceKind::Markdown => markdown_diff(content, cfg, (path, base_dir), rewrite),
    }
}

/// [`diff_and_skips`] for a Markdown host.
fn markdown_diff(
    content: &str,
    cfg: &YamlLintConfig,
    (path, base_dir): (&Path, &Path),
    rewrite: Rewrite,
) -> DiffOutcome {
    // A bare-`\r` markdown host is skipped upstream (`fix_markdown_str` returns
    // `None`), so content reaching `render_unified_diff` never carries a bare `\r`.
    let (fixed, refusals) =
        fix_markdown_cached(content, path, cfg, base_dir, rewrite, false);
    // `--diff` never writes, so skips point at the original content's lines.
    let skips = |markdown| {
        markdown_region_problems(markdown, cfg, |region| {
            let strict = lint::strict_parse_error(&region.content);
            region_skips(&region.content, strict, (cfg, path, base_dir), None)
        })
    };
    // A format preview gets its region notices from `fix_markdown_cached`.
    let mut skipped = if rewrite == Rewrite::Fix {
        skips(content)
    } else {
        Vec::new()
    };
    skipped.retain(|problem| {
        !refusals.iter().any(|refusal| {
            refusal.problem.level == lint::Severity::Warning
                && refusal.problem.line == problem.line
                && refusal.problem.column == problem.column
                && problem.rule.is_none()
        })
    });
    let noticed =
        |refusal: &&MarkdownRefusal| rewrite == Rewrite::Fix || !refusal.blocks_preview;
    skipped.extend(
        refusals
            .iter()
            .filter(noticed)
            .map(|refusal| refusal.problem.clone()),
    );
    // `key-ordering` notices describe the fixed text, so they come from it.
    if let Some(fixed) = fixed.as_ref().filter(|_| rewrite == Rewrite::Fix) {
        skipped.retain(|problem| problem.rule.is_none());
        skipped.extend(skips(fixed).into_iter().filter(|p| p.rule.is_some()));
    }
    let changed = fixed.is_some();
    let diff = fixed.and_then(|fixed| render_unified_diff(content, &fixed, path));
    DiffOutcome {
        changed,
        diff,
        skipped,
        problems: refusals
            .into_iter()
            .filter(|refusal| refusal.blocks_preview)
            .map(|refusal| refusal.problem)
            .collect(),
    }
}

/// Whether either side ends in a bare `\r`, which `similar` renders as a hunk line no patch
/// tool accepts (a mid-line `\r` is fine), so `--diff` skips it (use `--fix`).
fn ends_in_bare_cr(original: &str, fixed: &str) -> bool {
    original.ends_with('\r') || fixed.ends_with('\r')
}

#[must_use]
fn bare_cr_diff_skip(rewrite: Rewrite) -> LintProblem {
    diff_skip(&format!(
        "content ends in a bare carriage return, which has no applicable text diff; use {}",
        rewrite.flag(),
    ))
}

/// A 1:1 skip problem for an input that cannot produce an applicable `--diff`.
#[must_use]
fn diff_skip(message: &str) -> LintProblem {
    LintProblem {
        line: 1,
        column: 1,
        level: lint::Severity::Error,
        message: message.to_string(),
        rule: None,
        hidden_unsafe_fix: false,
    }
}

/// The `--diff` skip for a non-UTF-8 (or BOM) input, whose decoded-text diff cannot apply
/// back to the original bytes as `--fix`'s re-encode does. Shared by file and stdin paths.
#[must_use]
pub fn non_utf8_diff_skip() -> LintProblem {
    diff_skip("non-UTF-8 or BOM content has no applicable text diff; use --fix")
}

#[must_use]
pub fn decoded_diff_outcome(
    decoded: &decoder::DecodedFile,
    cfg: &YamlLintConfig,
    path: &Path,
    base_dir: &Path,
    kind: SourceKind,
    rewrite: Rewrite,
) -> DiffOutcome {
    if decoded.is_plain_utf8()
        || kind == SourceKind::Yaml
            && crate::directives::disables_file(decoded.content())
    {
        return diff_outcome(decoded.content(), cfg, path, base_dir, kind, rewrite);
    }
    let mut outcome =
        diff_outcome(decoded.content(), cfg, path, base_dir, kind, rewrite);
    outcome.diff = None;
    outcome.skipped.push(if rewrite == Rewrite::Fix {
        non_utf8_diff_skip()
    } else {
        diff_skip(
            "non-UTF-8 or BOM content has no applicable text diff; use ryl format",
        )
    });
    outcome
}

/// Whether the path can't be faithfully written in a diff header (not valid UTF-8, or holding
/// a control char). Either way the header would name a different path than the on-disk file,
/// so no consumer could apply the patch; `--diff` skips these.
pub(crate) fn path_unrepresentable_in_diff(path: &Path) -> bool {
    let name = path.as_os_str();
    name.to_str().is_none() || name.to_string_lossy().contains(char::is_control)
}

/// Unified diffs for each file's `rewrite`, reading from disk and never writing, each
/// outcome handed to `emit` in input order. A symlinked input is skipped with a warning
/// naming `flag` (parity with `--fix`); other un-diffable inputs (non-UTF-8/BOM content,
/// unparsable, or an unrepresentable name) are skipped via [`diff_outcome`].
/// `preceding_notices` are emitted before each input and after the final input.
///
/// # Errors
///
/// Returns an error if any file cannot be read.
pub fn diff_files<'a>(
    files: &'a [LintFile],
    (rewrite, flag): (Rewrite, &str),
    (preceding_notices, notice): (&[Vec<u8>], Notice<'_>),
    emit: &mut dyn FnMut(&'a Path, DiffOutcome),
) -> Result<DiffStats, String> {
    let mut stats = DiffStats::default();
    read_in_order(
        files,
        notice,
        ReadOptions {
            follow_symlinks: false,
        },
        |decoded, (path, context, kind)| {
            let base_dir = &context.base_dir;
            let cfg = rewrite_schemas(
                &context.config,
                decoded.content(),
                path,
                base_dir,
                *kind,
                rewrite,
            )?;
            Ok(decoded_diff_outcome(
                &decoded, &cfg, path, base_dir, *kind, rewrite,
            ))
        },
        |index, (result, stderr)| {
            let path = &files[index].0;
            if let Some(notices) = preceding_notices.get(index) {
                stats.notices.extend_from_slice(notices);
            }
            if let Some(notice) = symlink_notice(path, flag) {
                stats.notices.extend_from_slice(notice.as_bytes());
                stats.skipped = true;
                return Ok(());
            }
            stats.notices.extend(stderr);
            let outcome = result.inspect_err(|_| {
                let _ = std::io::stderr().write_all(&stats.notices);
            })?;
            stats.record(path, &outcome, flag);
            emit(path, outcome);
            Ok(())
        },
    )?;
    if let Some(notices) = preceding_notices.get(files.len()) {
        stats.notices.extend_from_slice(notices);
    }
    Ok(stats)
}
