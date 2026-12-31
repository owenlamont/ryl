use std::path::Path;

use crate::config::YamlLintConfig;
use crate::fix::{
    ParsedInput, Rewrite, overlong_key_notice, rewrite_parse_gate,
    rewrite_parse_notice, rewritten, suppressed_rules, unfixed_with_analysis,
};
use crate::format::{FormatCache, positions};
use crate::lint::{self, LintProblem};
use crate::markdown_embed::{
    EmbeddedRegion, MarkdownSources, RegionKind, extract_regions,
};
use crate::rules::support::line_syntax::buffer_newline;
use crate::rules::support::span_utils::BytePos;
use crate::text_version::TextVersion;

/// What `--fix` leaves in a Markdown region: its `strict` parse error, else its
/// [`unfixed_with_analysis`] notices.
pub(super) fn region_skips(
    region: &str,
    strict: Option<LintProblem>,
    (cfg, path, base_dir): (&YamlLintConfig, &Path, &Path),
    output: Option<&TextVersion<'_>>,
) -> Vec<LintProblem> {
    if let Some(problem) = strict {
        return vec![problem];
    }
    let local;
    let version = if let Some(output) = output.filter(|output| &***output == region) {
        output
    } else {
        local = TextVersion::new(region);
        &local
    };
    unfixed_with_analysis(version.analysis(), cfg, path, base_dir)
}

/// Apply `rewrite` to each embedded YAML region of `markdown` and splice the results back
/// in, or `None` if nothing changed. File-shape rules are excluded per [`suppressed_rules`].
/// Each line regains the prefix the parser stripped (spaces, a blockquote `> `, or a tab), and
/// a region is rewritten only when re-applying that prefix reproduces the original raw bytes
/// exactly, and parsing the replacement recovers the full rewritten region. Ragged regions
/// and rewrites that change Markdown boundaries are left untouched. Regions are spliced
/// back-to-front so earlier edits do not shift later offsets.
#[must_use]
pub fn fix_markdown_str(
    markdown: &str,
    path: &Path,
    cfg: &YamlLintConfig,
    base_dir: &Path,
    rewrite: Rewrite,
) -> Option<String> {
    fix_markdown_cached(markdown, path, cfg, base_dir, rewrite, false).0
}

pub(super) struct MarkdownRefusal {
    pub(super) problem: LintProblem,
    pub(super) blocks_preview: bool,
}

fn markdown_refusal(
    region: &EmbeddedRegion,
    reason: &str,
    blocks_preview: bool,
) -> MarkdownRefusal {
    let kind = match region.kind {
        RegionKind::FrontMatter => "front matter",
        RegionKind::FencedBlock => "fenced YAML block",
    };
    MarkdownRefusal {
        problem: LintProblem {
            line: region.line_offset + 1,
            column: region.col_offset + 1,
            level: lint::Severity::Error,
            message: format!("{kind} {reason}"),
            rule: None,
            hidden_unsafe_fix: false,
        },
        blocks_preview,
    }
}

pub(super) fn fix_markdown_cached(
    markdown: &str,
    path: &Path,
    cfg: &YamlLintConfig,
    base_dir: &Path,
    rewrite: Rewrite,
    refusal_lines_in_output: bool,
) -> (Option<String>, Vec<MarkdownRefusal>) {
    if crate::markdown_embed::markdown_has_unsupported_cr(markdown) {
        let skip = crate::markdown_embed::unsupported_cr_skip();
        let reported = refusal_lines_in_output || rewrite == Rewrite::Format;
        let refusals = reported.then_some(MarkdownRefusal {
            problem: skip,
            blocks_preview: false,
        });
        return (None, refusals.into_iter().collect());
    }
    let sources = MarkdownSources {
        front_matter: cfg.markdown_front_matter(),
        fenced_blocks: cfg.markdown_fenced_blocks(),
    };
    let mut regions = extract_regions(markdown, sources);
    regions.sort_by_key(|region| std::cmp::Reverse(region.raw_span.start));
    let mut cache = FormatCache::default();
    let mut run = |read_back| {
        rewrite_regions(
            markdown,
            &regions,
            (path, cfg, base_dir),
            (sources, rewrite, read_back),
            refusal_lines_in_output,
            &mut cache,
        )
    };
    let (out, problems, written) = run(ReadBack::Whole);
    if regions_hold(
        out.as_deref().unwrap_or(markdown),
        &regions,
        &written,
        sources,
    ) {
        return (out, problems);
    }
    let (out, problems, _) = run(ReadBack::EachRegion);
    (out, problems)
}

/// Where a rewritten region is checked to read back as written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadBack {
    /// Once over the whole document, by [`regions_hold`].
    Whole,
    /// Region by region, as each is written.
    EachRegion,
}

/// A region's rewrite, spanning its replacement text alone, and the lines it adds.
type Written = Option<(EmbeddedRegion, isize)>;

/// Whether `out` holds exactly `regions` (last first), with each `written` one in place
/// and every region shifted past the rewrites before it.
fn regions_hold(
    out: &str,
    regions: &[EmbeddedRegion],
    written: &[Written],
    sources: MarkdownSources,
) -> bool {
    let (mut bytes, mut lines) = (0, 0);
    let expected = regions
        .iter()
        .zip(written)
        .rev()
        .map(|(original, written)| {
            let mut region = written
                .as_ref()
                .map_or(original, |(region, _)| region)
                .clone();
            let start = original.raw_span.start.strict_add_signed(bytes);
            region.raw_span = start..start + region.raw_span.len();
            region.line_offset = region.line_offset.strict_add_signed(lines);
            if let Some((updated, line_delta)) = written {
                bytes += updated.raw_span.len().cast_signed()
                    - original.raw_span.len().cast_signed();
                lines += line_delta;
            }
            region
        });
    extract_regions(out, sources).into_iter().eq(expected)
}

/// The rewritten document, its notices, and per region its rewrite and added lines;
/// under [`ReadBack::Whole`], a rewrite is not re-parsed, so [`regions_hold`] must check
/// them all.
fn rewrite_regions<'a>(
    markdown: &str,
    regions: &'a [EmbeddedRegion],
    (path, cfg, base_dir): (&Path, &YamlLintConfig, &Path),
    (sources, rewrite, read_back): (MarkdownSources, Rewrite, ReadBack),
    refusal_lines_in_output: bool,
    cache: &mut FormatCache<'a>,
) -> (Option<String>, Vec<MarkdownRefusal>, Vec<Written>) {
    let mut out = markdown.to_string();
    let mut edits = Vec::new();
    let mut notices = Vec::new();
    let mut refusals = Vec::new();
    let mut written_regions = Vec::with_capacity(regions.len());
    for region in regions {
        written_regions.push(None);
        if region.content.trim().is_empty()
            || crate::directives::disables_file(&region.content)
        {
            continue;
        }
        let mut parsed = rewrite_parse_gate(&region.content, rewrite);
        if let Ok(parsed) = &mut parsed {
            rewrite.apply(
                &region.content,
                cfg,
                (path, base_dir),
                suppressed_rules(),
                cache,
                parsed,
            );
        }
        let written = parsed
            .as_ref()
            .ok()
            .map(|parsed| rewritten(&region.content, cache, parsed))
            .filter(|fixed| *fixed != region.content)
            .and_then(|fixed| {
                write_region(
                    &out,
                    region,
                    fixed,
                    (sources, rewrite, read_back),
                    &mut refusals,
                )
            });
        if refusal_lines_in_output || rewrite == Rewrite::Format {
            if let Some((_, _, line_delta)) =
                written.as_ref().filter(|_| refusal_lines_in_output)
            {
                shift_notices(&mut notices, &mut refusals, *line_delta);
            }
            let mode = (rewrite, refusal_lines_in_output);
            let place = (cfg, path, base_dir);
            let found = region_notices(
                (markdown, region),
                &parsed,
                written.as_ref(),
                place,
                mode,
                cache,
            );
            notices.splice(0..0, found);
        } else if let Ok(ParsedInput {
            output: Some(output),
            ..
        }) = &parsed
            && let Some(notice) = overlong_key_notice(output.analysis(), "fix", None)
        {
            // A `--fix` preview lints each region again, which cannot see this refusal.
            let found = crate::markdown_embed::in_host(markdown, region, vec![notice]);
            notices.splice(0..0, found);
        }
        let (Some((replacement, updated, line_delta)), Ok(parsed)) = (written, &parsed)
        else {
            continue;
        };
        if let Some(mut problem) = rewrite_parse_notice(parsed, true) {
            problem.line += region.line_offset;
            problem.column += region.col_offset;
            refusals.push(MarkdownRefusal {
                problem,
                blocks_preview: false,
            });
        }
        if read_back == ReadBack::EachRegion {
            out.replace_range(region.raw_span.clone(), &replacement);
        }
        let span = &region.raw_span;
        edits.push((
            BytePos::new(span.start),
            BytePos::new(span.end),
            replacement,
        ));
        *written_regions.last_mut().expect("pushed for this region") =
            Some((updated, line_delta));
    }
    let mut problems: Vec<_> = notices
        .into_iter()
        .map(|problem| MarkdownRefusal {
            problem,
            blocks_preview: false,
        })
        .collect();
    problems.extend(refusals);
    (
        crate::text_version::edits::render(markdown, edits),
        problems,
        written_regions,
    )
}

fn shift_notices(
    notices: &mut [LintProblem],
    refusals: &mut [MarkdownRefusal],
    line_delta: isize,
) {
    for problem in notices
        .iter_mut()
        .chain(refusals.iter_mut().map(|refusal| &mut refusal.problem))
    {
        problem.line = problem
            .line
            .checked_add_signed(line_delta)
            .expect("rewritten region shifts a later refusal within the document");
    }
}

/// What rewriting `region` left, positioned in the document it leaves where `in_output`, else
/// in `markdown`.
fn region_notices(
    (markdown, region): (&str, &EmbeddedRegion),
    parsed: &Result<ParsedInput<'_>, LintProblem>,
    written: Option<&(String, EmbeddedRegion, isize)>,
    place: (&YamlLintConfig, &Path, &Path),
    (rewrite, in_output): (Rewrite, bool),
    cache: &FormatCache<'_>,
) -> Vec<LintProblem> {
    let (host, shown) = written
        .filter(|_| in_output)
        .map_or((markdown, region), |(candidate, updated, _)| {
            (candidate, updated)
        });
    // Rewritten YAML parses strictly by construction, so only `--fix` re-checks it.
    let strict = match (written, parsed) {
        (None, Ok(parsed)) => parsed.strict_error.clone(),
        (Some(_), _) if rewrite == Rewrite::Format => None,
        _ => lint::strict_parse_error(&shown.content),
    };
    let output = parsed.as_ref().ok().map(|parsed| {
        let fixed = rewritten(&region.content, cache, parsed);
        (fixed, parsed.output.as_ref())
    });
    let notices = match (strict, output) {
        (None, Some((fixed, None))) => {
            let mut notices = cache.unfixed(&region.content);
            if shown == region {
                positions::in_input(&region.content, fixed, &mut notices);
            }
            notices
        }
        (strict, output) => {
            let output = output.and_then(|(_, output)| output);
            region_skips(&shown.content, strict, place, output)
        }
    };
    crate::markdown_embed::in_host(host, shown, notices)
}

/// `out` with `region` rewritten to `fixed`, the rewritten region, and the lines it adds;
/// `None`, with any refusal, where writing it back would not reproduce `fixed`.
fn write_region(
    out: &str,
    region: &EmbeddedRegion,
    fixed: &str,
    (sources, rewrite, read_back): (MarkdownSources, Rewrite, ReadBack),
    refusals: &mut Vec<MarkdownRefusal>,
) -> Option<(String, EmbeddedRegion, isize)> {
    let Some((prefix, newline)) = region_prefix(out, region) else {
        let raw = &out[region.raw_span.clone()];
        if raw.contains("\r\n")
            && raw.matches('\n').count() > raw.matches("\r\n").count()
        {
            refusals.push(markdown_refusal(
                region,
                "mixes CRLF and LF line endings; cannot write it back safely",
                rewrite == Rewrite::Format,
            ));
        } else if rewrite == Rewrite::Format {
            refusals.push(markdown_refusal(
                region,
                "has unevenly indented lines; cannot write it back safely",
                true,
            ));
        }
        return None;
    };
    let replacement = reindent(fixed, &prefix, newline);
    let updated = if read_back == ReadBack::EachRegion {
        let mut candidate = out.to_owned();
        candidate.replace_range(region.raw_span.clone(), &replacement);
        let expected_span =
            region.raw_span.start..region.raw_span.start + replacement.len();
        extract_regions(&candidate, sources)
            .into_iter()
            .find(|updated| {
                updated.kind == region.kind
                    && updated.raw_span == expected_span
                    && updated.content.replace("\r\n", "\n")
                        == fixed.replace("\r\n", "\n")
            })
    } else {
        Some(EmbeddedRegion {
            content: fixed.to_owned(),
            raw_span: 0..0,
            ..*region
        })
    };
    let Some(mut updated) = updated else {
        if rewrite == Rewrite::Format {
            refusals.push(markdown_refusal(
                region,
                "would change Markdown fence boundaries; left unchanged",
                true,
            ));
        }
        return None;
    };
    updated.raw_span = 0..replacement.len();
    let line_delta = replacement.matches('\n').count().cast_signed()
        - out[region.raw_span.clone()]
            .matches('\n')
            .count()
            .cast_signed();
    Some((replacement, updated, line_delta))
}

/// The prefix the parser stripped from each line of `region` and the host's line ending, or
/// `None` for a ragged region, which re-applying one prefix cannot reproduce.
pub(crate) fn region_prefix(
    markdown: &str,
    region: &EmbeddedRegion,
) -> Option<(String, &'static str)> {
    let raw = &markdown[region.raw_span.clone()];
    let newline = buffer_newline(raw);
    // `raw` starts at the first content line and `col_offset` (its stripped char count)
    // never spans a newline, so the first `col_offset` chars of `raw` are exactly the
    // prefix the parser stripped. The guard below re-checks it against every line, so a
    // ragged prefix still fails and is skipped.
    let prefix: String = raw.chars().take(region.col_offset).collect();
    (reindent(&region.content, &prefix, newline) == raw).then_some((prefix, newline))
}

/// Re-encode dedented region content into its host: each non-empty line regains `prefix` and
/// lines are joined with `newline`. Empty lines stay empty (matching how the parser dedents
/// blanks); the trailing newline is preserved.
pub(crate) fn reindent(content: &str, prefix: &str, newline: &str) -> String {
    let mut out = String::with_capacity(content.len());
    for piece in content.replace("\r\n", "\n").split_inclusive('\n') {
        let (line, terminated) = piece
            .strip_suffix('\n')
            .map_or((piece, false), |line| (line, true));
        if !line.is_empty() {
            out.push_str(prefix);
            out.push_str(line);
        }
        if terminated {
            out.push_str(newline);
        }
    }
    out
}
