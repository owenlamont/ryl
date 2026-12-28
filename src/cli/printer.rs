use std::io::Write;
use std::path::{Path, PathBuf};

use ryl::cli_support::{
    github_escape, report_display_path, report_relative_path, sanitize_control,
};
use ryl::report::{GitlabState, JunitReport, ReportEntry, SarifState};
use ryl::{LintProblem, Severity};

use crate::cli::output::{
    Destination, OutputFormat, OutputSink, OutputTarget, open_targets,
};

// Writes into an owned `Vec<u8>` cannot fail, so they `expect` rather than leave dead `?`
// error arms; only the final write to the destination is fallible.
const OUTPUT_INFALLIBLE: &str =
    "writing diagnostics to an in-memory buffer cannot fail";

/// Renders each file's [`FileRecord`] to every target as it arrives, so output never waits
/// for the whole run. `JUnit`'s root counts precede its body, so its body is held until
/// [`RecordStream::finish`].
pub(crate) struct RecordStream<'a> {
    targets: &'a [OutputTarget],
    /// Each target's writer with its first write failure, after which only that target's
    /// writes are skipped.
    writers: Vec<(Box<dyn Write>, std::io::Result<()>)>,
    junit: Option<JunitReport>,
    gitlab: Option<GitlabState>,
    sarif: Option<SarifState>,
    errors_to_stderr: bool,
    project_root: PathBuf,
    /// The first failure among the closed writers, which `finish` reports.
    status: std::io::Result<()>,
}

impl<'a> RecordStream<'a> {
    /// Truncate every sink and write each JSON report header, for records of `paths`.
    pub fn start<'p>(
        targets: &'a [OutputTarget],
        sinks: Vec<OutputSink>,
        paths: impl IntoIterator<Item = &'p Path>,
    ) -> Self {
        let project_root = report_project_root();
        let mut writers: Vec<_> = sinks.into_iter().map(OutputSink::start).collect();
        let sarif = targets
            .iter()
            .any(|target| target.format == OutputFormat::Sarif)
            .then(SarifState::default);
        let sarif_header = sarif.as_ref().map(|_| SarifState::header());
        for (target, (writer, status)) in targets.iter().zip(&mut writers) {
            let header = match target.format {
                OutputFormat::Gitlab => &b"["[..],
                OutputFormat::Sarif => {
                    sarif_header.as_deref().expect("SARIF header is kept")
                }
                _ => continue,
            };
            then(status, || writer.write_all(header));
        }
        Self {
            targets,
            writers,
            junit: targets
                .iter()
                .any(|target| target.format == OutputFormat::Junit)
                .then(JunitReport::default),
            gitlab: targets
                .iter()
                .any(|target| target.format == OutputFormat::Gitlab)
                .then(|| {
                    let paths: Vec<_> = paths
                        .into_iter()
                        .map(|path| report_display_path(path, &project_root))
                        .collect();
                    GitlabState::new(paths.iter().map(String::as_str))
                }),
            sarif,
            errors_to_stderr: !targets.iter().any(|target| {
                target.format.is_console()
                    && matches!(&target.destination, Destination::Stderr)
            }),
            project_root,
            status: Ok(()),
        }
    }

    /// Open then start every target. For paths with no `--fix` ordering constraint (empty
    /// input and the format previews); `check` opens early via [`open_targets`].
    ///
    /// # Errors
    ///
    /// Propagates an open failure.
    pub fn open<'p>(
        targets: &'a [OutputTarget],
        paths: impl IntoIterator<Item = &'p Path>,
    ) -> Result<Self, String> {
        Ok(Self::start(targets, open_targets(targets)?, paths))
    }

    /// Replay a file's captured stderr, through the console target when it owns stderr so
    /// the two stay in order.
    pub fn replay_stderr(&mut self, bytes: &[u8]) {
        match self
            .targets
            .iter()
            .position(|target| target.destination == Destination::Stderr)
        {
            Some(index) => {
                let (writer, status) = &mut self.writers[index];
                then(status, || writer.write_all(bytes));
            }
            None => {
                let _ = std::io::stderr().write_all(bytes);
            }
        }
    }

    pub fn push(&mut self, record: &FileRecord) {
        if self.errors_to_stderr
            && let Some(message) = &record.error
        {
            eprintln!("error: {message}");
        }
        let mut gitlab = Vec::new();
        let mut sarif = Vec::new();
        if self.gitlab.is_some() || self.junit.is_some() || self.sarif.is_some() {
            let mut entry = report_entry(record, &self.project_root);
            if let Some(state) = &mut self.sarif {
                state.append(&mut sarif, &entry);
            }
            if let std::borrow::Cow::Owned(path) = sanitize_control(&entry.path) {
                entry.path = path;
            }
            if let Some(state) = &mut self.gitlab {
                state.append(&mut gitlab, &entry);
            }
            if let Some(junit) = &mut self.junit {
                junit.append(&entry);
            }
        }
        for (target, (writer, status)) in self.targets.iter().zip(&mut self.writers) {
            let append: fn(&mut Vec<u8>, &Path, &[LintProblem]) = match target.format {
                OutputFormat::Junit => continue,
                OutputFormat::Gitlab | OutputFormat::Sarif => {
                    let bytes = if target.format == OutputFormat::Gitlab {
                        &gitlab
                    } else {
                        &sarif
                    };
                    then(status, || writer.write_all(bytes));
                    continue;
                }
                OutputFormat::Standard => append_standard,
                OutputFormat::Colored => append_colored,
                OutputFormat::Github => append_github,
                OutputFormat::Parsable => append_parsable,
            };
            let block = console_block(target.format, append, record);
            then(status, || writer.write_all(&block));
        }
    }

    /// Close each report and flush every target.
    ///
    /// # Errors
    ///
    /// Reports the first destination write failure.
    pub fn finish(mut self) -> Result<(), String> {
        self.close();
        std::mem::replace(&mut self.status, Ok(()))
            .map_err(|err| write_output_error(&err))
    }

    /// Close each report and flush every target, once: draining the writers makes a second
    /// call, from `drop` after `finish`, a no-op.
    fn close(&mut self) {
        let junit = self.junit.take().map(JunitReport::finish);
        for (target, (mut writer, mut status)) in
            self.targets.iter().zip(self.writers.drain(..))
        {
            let tail: [&[u8]; 2] = match target.format {
                OutputFormat::Junit => {
                    let (root, body) = junit.as_ref().expect(JUNIT_REPORT_KEPT);
                    [root, body]
                }
                OutputFormat::Gitlab => [b"]\n", b""],
                OutputFormat::Sarif => [SarifState::FOOTER, b""],
                _ => [b"", b""],
            };
            then(&mut status, || {
                tail.iter()
                    .try_for_each(|bytes| writer.write_all(bytes))
                    .and_then(|()| writer.flush())
            });
            self.status = std::mem::replace(&mut self.status, Ok(())).and(status);
        }
    }
}

/// A run that aborts mid-stream still leaves each report a complete document.
impl Drop for RecordStream<'_> {
    fn drop(&mut self) {
        self.close();
    }
}

/// Run `write` unless an earlier write in `status` failed, keeping the first failure.
pub(crate) fn then(
    status: &mut std::io::Result<()>,
    write: impl FnOnce() -> std::io::Result<()>,
) {
    *status = std::mem::replace(status, Ok(())).and_then(|()| write());
}

// A JUnit target means its report is kept, so `finish` only sees `Some`; the `expect` pins
// that invariant rather than leaving an uncovered `None` arm.
const JUNIT_REPORT_KEPT: &str = "the report is kept when a JUnit target is present";

/// One record's block in a console `format`, written by `append`: nothing for a clean
/// file, its (already-sanitized) message line for a processing error.
fn console_block(
    format: OutputFormat,
    append: fn(&mut Vec<u8>, &Path, &[LintProblem]),
    record: &FileRecord,
) -> Vec<u8> {
    let mut block = Vec::new();
    if let Some(message) = &record.error {
        writeln!(block, "error: {message}").expect(OUTPUT_INFALLIBLE);
    } else if !record.kept.is_empty() {
        append(&mut block, record.path, &record.kept);
        if matches!(format, OutputFormat::Standard | OutputFormat::Colored)
            && let Some(diff) = &record.diff
        {
            block.pop();
            append_diff(&mut block, diff, format == OutputFormat::Colored);
            writeln!(block).expect(OUTPUT_INFALLIBLE);
        }
    }
    block
}

/// `diff`'s hunks, indented under a file's finding as ruff shows what `--check` would
/// change; tabs survive the control-character escaping.
fn append_diff(out: &mut Vec<u8>, diff: &str, colored: bool) {
    for line in diff.lines().skip_while(|line| !line.starts_with("@@")) {
        let text = line
            .split('\t')
            .map(sanitize_control)
            .collect::<Vec<_>>()
            .join("\t");
        let color = match line.as_bytes().first() {
            Some(b'-') => "31",
            Some(b'+') => "32",
            Some(b'@') => "36",
            _ => "0",
        };
        if colored {
            writeln!(out, "  \u{001b}[{color}m{text}\u{001b}[0m")
        } else {
            writeln!(out, "  {text}")
        }
        .expect(OUTPUT_INFALLIBLE);
    }
}

/// A record (clean files included) as a [`ReportEntry`] with a project-root relative
/// display path; the report emitters decide how to render a clean file.
fn report_entry<'a>(record: &'a FileRecord, project_root: &Path) -> ReportEntry<'a> {
    ReportEntry {
        path: report_relative_path(record.path, project_root),
        problems: &record.kept,
        error: record.error.as_deref(),
    }
}

/// The project root report paths are made relative to: `CI_PROJECT_DIR` when set (matching
/// ruff), otherwise `.`.
fn report_project_root() -> PathBuf {
    // A blank `CI_PROJECT_DIR` is treated as unset: an empty path would panic
    // `lexical_abspath`, and `.` resolves to the cwd.
    std::env::var_os("CI_PROJECT_DIR")
        .filter(|dir| !dir.is_empty())
        .map_or_else(|| PathBuf::from("."), PathBuf::from)
}

pub(crate) fn write_output_error(err: &std::io::Error) -> String {
    format!(
        "error: failed to write output: {}",
        sanitize_control(&err.to_string())
    )
}

/// One linted file's format-agnostic outcome: kept diagnostics or a processing-error message
/// (mutually exclusive; a clean file has neither). Every target renders the same record, so
/// the filter+tally pass runs once.
pub(crate) struct FileRecord<'a> {
    pub path: &'a Path,
    pub kept: Vec<LintProblem>,
    pub error: Option<String>,
    /// The diff `ryl format --check` shows under the file's finding.
    pub diff: Option<String>,
}

// The streaming `append_*` fns are only reached with a non-empty `problems` slice (the
// caller skips clean files), and every write is infallible (see `OUTPUT_INFALLIBLE`).

/// Shared shape of the standard/colored formats: a `header` line, one `format_line` per
/// diagnostic, then a trailing blank line.
fn append_grouped(
    out: &mut Vec<u8>,
    header: &str,
    problems: &[LintProblem],
    format_line: fn(&LintProblem) -> String,
) {
    writeln!(out, "{header}").expect(OUTPUT_INFALLIBLE);
    for problem in problems {
        writeln!(out, "{}", format_line(problem)).expect(OUTPUT_INFALLIBLE);
    }
    writeln!(out).expect(OUTPUT_INFALLIBLE);
}

fn append_standard(out: &mut Vec<u8>, path: &Path, problems: &[LintProblem]) {
    let display = path.display().to_string();
    let header = sanitize_control(&display);
    append_grouped(out, &header, problems, format_standard);
}

fn append_colored(out: &mut Vec<u8>, path: &Path, problems: &[LintProblem]) {
    let header = format!(
        "\u{001b}[4m{}\u{001b}[0m",
        sanitize_control(&path.display().to_string())
    );
    append_grouped(out, &header, problems, format_colored);
}

fn append_github(out: &mut Vec<u8>, path: &Path, problems: &[LintProblem]) {
    let path_str = path.display().to_string();
    writeln!(out, "::group::{}", github_escape(&path_str, false))
        .expect(OUTPUT_INFALLIBLE);
    let escaped_file = github_escape(&path_str, true);
    for problem in problems {
        writeln!(out, "{}", format_github(problem, &escaped_file))
            .expect(OUTPUT_INFALLIBLE);
    }
    writeln!(out, "::endgroup::").expect(OUTPUT_INFALLIBLE);
    writeln!(out).expect(OUTPUT_INFALLIBLE);
}

fn append_parsable(out: &mut Vec<u8>, path: &Path, problems: &[LintProblem]) {
    let sanitized_path = sanitize_control(&path.display().to_string()).into_owned();
    for problem in problems {
        writeln!(out, "{}", format_parsable(problem, &sanitized_path))
            .expect(OUTPUT_INFALLIBLE);
    }
}

fn format_standard(problem: &LintProblem) -> String {
    let mut line = format!("  {}:{}", problem.line, problem.column);
    line.push_str(&" ".repeat(12usize.saturating_sub(line.len())));
    line.push_str(problem.level.as_str());
    line.push_str(&" ".repeat(21usize.saturating_sub(line.len())));
    line.push_str(&sanitize_control(&problem.message));
    if let Some(rule) = problem.rule {
        line.push_str("  (");
        line.push_str(rule);
        line.push(')');
    }
    line
}

fn format_colored(problem: &LintProblem) -> String {
    let mut line = format!(
        "  \u{001b}[2m{}:{}\u{001b}[0m",
        problem.line, problem.column
    );
    line.push_str(&" ".repeat(20usize.saturating_sub(line.len())));
    let level_str = match problem.level {
        Severity::Warning => "\u{001b}[33mwarning\u{001b}[0m",
        Severity::Error => "\u{001b}[31merror\u{001b}[0m",
    };
    line.push_str(level_str);
    line.push_str(&" ".repeat(38usize.saturating_sub(line.len())));
    line.push_str(&sanitize_control(&problem.message));
    if let Some(rule) = problem.rule {
        line.push_str("  \u{001b}[2m(");
        line.push_str(rule);
        line.push_str(")\u{001b}[0m");
    }
    line
}

/// `escaped_file` is the `file=` property value, escaped once per file by the caller.
fn format_github(problem: &LintProblem, escaped_file: &str) -> String {
    let mut line = format!(
        "::{} file={escaped_file},line={},col={}::{}:{} ",
        problem.level.as_str(),
        problem.line,
        problem.column,
        problem.line,
        problem.column
    );
    if let Some(rule) = problem.rule {
        line.push('[');
        line.push_str(rule);
        line.push_str("] ");
    }
    line.push_str(&github_escape(&problem.message, false));
    line
}

/// `sanitized_path` is sanitized once per file by the caller.
fn format_parsable(problem: &LintProblem, sanitized_path: &str) -> String {
    let mut line = format!(
        "{sanitized_path}:{}:{}: [{}] {}",
        problem.line,
        problem.column,
        problem.level.as_str(),
        sanitize_control(&problem.message)
    );
    if let Some(rule) = problem.rule {
        line.push_str(" (");
        line.push_str(rule);
        line.push(')');
    }
    line
}
