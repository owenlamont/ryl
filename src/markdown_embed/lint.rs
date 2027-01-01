//! Lint the YAML regions extracted from a markdown document and translate each
//! diagnostic's position back to the host file.

use std::path::Path;

use super::{EmbeddedRegion, MarkdownSources, extract_regions};
use crate::config::YamlLintConfig;
use crate::fix::suppressed_rules;
use crate::lint::{LintProblem, lint_str};
use crate::rules::schema;
use crate::rules::support::line_syntax::is_blank;

/// Lint every embedded YAML region in `markdown` and return diagnostics whose line/column
/// point into the original markdown document. Each region is linted as an independent
/// document; file-shape rules are suppressed per region kind (see [`suppressed_rules`]).
#[must_use]
pub fn lint_markdown_str(
    markdown: &str,
    path: &Path,
    cfg: &YamlLintConfig,
    base_dir: &Path,
) -> Vec<LintProblem> {
    let suppressed = suppressed_rules();
    let mut problems = markdown_region_problems(markdown, cfg, |region| {
        let mut problems = lint_str(&region.content, path, cfg, base_dir);
        problems
            .retain(|problem| !problem.rule.is_some_and(|id| suppressed.contains(&id)));
        problems
    });
    if problems.len() > schema::MAX_DIAGNOSTICS
        && (cfg.schema_for(path).is_some() || cfg.schema_directives())
    {
        cap_schema_problems(&mut problems);
    }
    problems
}

fn cap_schema_problems(problems: &mut Vec<LintProblem>) {
    let mut count = 0;
    let mut noted = false;
    problems.retain_mut(|problem| {
        if problem.rule != Some(schema::ID) {
            return true;
        }
        if problem.message == schema::TRUNCATION {
            return !std::mem::replace(&mut noted, true);
        }
        if count < schema::MAX_DIAGNOSTICS {
            count += 1;
            return true;
        }
        if noted {
            return false;
        }
        noted = true;
        schema::TRUNCATION.clone_into(&mut problem.message);
        true
    });
}

#[must_use]
pub fn markdown_region_problems(
    markdown: &str,
    cfg: &YamlLintConfig,
    mut region_problems: impl FnMut(&EmbeddedRegion) -> Vec<LintProblem>,
) -> Vec<LintProblem> {
    if super::markdown_has_unsupported_cr(markdown) {
        return vec![super::unsupported_cr_skip()];
    }
    let sources = MarkdownSources {
        front_matter: cfg.markdown_front_matter(),
        fenced_blocks: cfg.markdown_fenced_blocks(),
    };
    let mut skips = Vec::new();
    for region in extract_regions(markdown, sources) {
        if is_blank(&region.content)
            || crate::directives::disables_file(&region.content)
        {
            continue;
        }
        let problems = region_problems(&region);
        skips.extend(in_host(markdown, &region, problems));
    }
    skips
}

/// `problems`, found in `region` of `markdown`, at their positions in `markdown`.
pub(crate) fn in_host(
    markdown: &str,
    region: &EmbeddedRegion,
    mut problems: Vec<LintProblem>,
) -> Vec<LintProblem> {
    if problems.is_empty() {
        return problems;
    }
    let stripped = stripped_indents(markdown, region);
    for problem in &mut problems {
        problem.column += stripped
            .get(problem.line - 1)
            .copied()
            .unwrap_or(region.col_offset);
        problem.line += region.line_offset;
    }
    problems
}

/// Per content line, the chars `CommonMark` stripped from its start (`chars(raw) -
/// chars(content)`: indent, blockquote markers, CRLF normalisation alike), added back to
/// each diagnostic column so positions point into the host document. Per-line, so a ragged
/// block (a line dedented less than the fence) stays correct. Always 0 for front matter.
pub(crate) fn stripped_indents(markdown: &str, region: &EmbeddedRegion) -> Vec<usize> {
    markdown[region.raw_span.clone()]
        .split('\n')
        .zip(region.content.split('\n'))
        .map(|(raw, content)| {
            raw.trim_end_matches('\r')
                .chars()
                .count()
                .saturating_sub(content.trim_end_matches('\r').chars().count())
        })
        .collect()
}
