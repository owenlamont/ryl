use std::io::{BufWriter, Write};
use std::path::Path;
use std::process::ExitCode;

use ryl::fix::{DiffOutcome, DiffStats};

use crate::cli::printer::{FileRecord, RecordStream, then, write_output_error};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Preview {
    Diff,
    Check,
}

impl Preview {
    pub fn flag(self) -> &'static str {
        match self {
            Self::Diff => "--diff",
            Self::Check => "--check",
        }
    }
}

/// Streams a rewrite preview: each changed file's diff to stdout under `--diff`, and each
/// `ryl format` finding to its targets. Skip notices print once the run ends.
pub(crate) struct PreviewOutput<'a> {
    pub preview: Preview,
    diffs: BufWriter<std::io::Stdout>,
    status: std::io::Result<()>,
    findings: Option<RecordStream<'a>>,
}

impl<'a> PreviewOutput<'a> {
    pub fn new(preview: Preview, findings: Option<RecordStream<'a>>) -> Self {
        Self {
            preview,
            diffs: BufWriter::new(std::io::stdout()),
            status: Ok(()),
            findings,
        }
    }

    pub fn push(&mut self, path: &'a Path, outcome: DiffOutcome) {
        let check = self.preview == Preview::Check;
        if let Some(diff) = outcome.diff.as_ref().filter(|_| !check) {
            then(&mut self.status, || self.diffs.write_all(diff.as_bytes()));
        }
        if let Some(findings) = &mut self.findings
            && !outcome.problems.is_empty()
        {
            findings.push(&FileRecord {
                path,
                // `--diff` shows the change itself, as ruff does, rather than a finding.
                kept: outcome
                    .problems
                    .into_iter()
                    .filter(|problem| check || problem.rule != Some("unformatted"))
                    .collect(),
                error: None,
                diff: outcome.diff.filter(|_| check),
            });
        }
    }

    /// Flush the diffs and findings, then print the skip notices and, for `ryl format`,
    /// ruff's closing line.
    ///
    /// # Errors
    ///
    /// Reports the first write failure.
    pub fn finish(
        mut self,
        stats: &DiffStats,
        cached: usize,
    ) -> Result<ExitCode, String> {
        then(&mut self.status, || self.diffs.flush());
        let format = self.findings.is_some();
        self.status
            .map_err(|err| write_output_error(&err))
            .and_then(|()| self.findings.map_or(Ok(()), RecordStream::finish))
            .map(|()| {
                let _ = std::io::stderr().write_all(&stats.notices);
                if format
                    && let Some(summary) = format_summary(
                        stats.changed_files,
                        stats.refused_files,
                        stats.unchanged + cached,
                    )
                {
                    eprintln!("{summary}");
                }
                if stats.changed_files + stats.refused_files == 0 {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                }
            })
    }
}

/// ruff's closing line for a format preview.
fn format_summary(changed: usize, refused: usize, unchanged: usize) -> Option<String> {
    let counts: Vec<String> = [
        (changed, "would be reformatted"),
        (refused, "could not be formatted"),
        (unchanged, "already formatted"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, outcome)| {
        let files = if count == 1 { "file" } else { "files" };
        format!("{count} {files} {outcome}")
    })
    .collect();
    (!counts.is_empty()).then(|| counts.join(", "))
}
