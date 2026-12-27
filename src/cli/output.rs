use std::fs::File;
use std::io::{BufWriter, IsTerminal, Write};
use std::path::{Path, PathBuf};

use clap::{ArgMatches, ValueEnum};
use ryl::cli_support::{lexical_abspath, sanitize_control};
use ryl::config::YamlLintConfig;
use ryl::config_schema::{OutputDestination, OutputTable};
use same_file::Handle;

use crate::cli::args::{CliFormat, LintArgs};
use crate::cli::deprecation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OutputFormat {
    Standard,
    Colored,
    Github,
    Parsable,
    Junit,
    Gitlab,
}

impl OutputFormat {
    /// Streaming formats emit per diagnostic; junit/gitlab buffer all and serialize once.
    pub const fn is_streaming(self) -> bool {
        matches!(
            self,
            Self::Standard | Self::Colored | Self::Github | Self::Parsable
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Destination {
    Stdout,
    Stderr,
    File(PathBuf),
}

pub(crate) struct OutputTarget {
    pub format: OutputFormat,
    pub destination: Destination,
}

fn default_destination(format: OutputFormat) -> Destination {
    if format.is_streaming() {
        Destination::Stderr
    } else {
        Destination::Stdout
    }
}

/// Resolve `--format`/`--output-file` into targets, pairing each `--output-file` with the
/// most recent `--format` (`-` means stdout), recovering CLI order via clap arg indices.
/// Empty when no `--format` was given, so the caller falls back to config `[output]`.
///
/// # Errors
///
/// Usage error for an `--output-file` with no preceding `--format`, or a second one bound to
/// the same `--format`.
fn resolve_cli_targets(
    matches: &ArgMatches,
    args: &LintArgs,
) -> Result<Vec<OutputTarget>, String> {
    enum Occurrence {
        Format(OutputFormat),
        Output(PathBuf),
    }
    let mut occurrences: Vec<(usize, Occurrence)> = Vec::new();
    if let Some(indices) = matches.indices_of("format") {
        for (index, format) in indices.zip(&args.format) {
            occurrences
                .push((index, Occurrence::Format(detect_output_format(*format))));
        }
    }
    if let Some(indices) = matches.indices_of("output_file") {
        for (index, path) in indices.zip(&args.output_file) {
            occurrences.push((index, Occurrence::Output(path.clone())));
        }
    }
    occurrences.sort_by_key(|(index, _)| *index);

    let mut pending: Vec<(OutputFormat, Option<Destination>)> = Vec::new();
    for (_, occurrence) in occurrences {
        match occurrence {
            Occurrence::Format(format) => pending.push((format, None)),
            Occurrence::Output(path) => {
                let Some((_, destination)) = pending.last_mut() else {
                    return Err("error: --output-file must follow an --output-format"
                        .to_string());
                };
                if destination.is_some() {
                    return Err(
                        "error: an --output-format takes at most one --output-file"
                            .to_string(),
                    );
                }
                *destination = Some(if path.as_os_str() == "-" {
                    Destination::Stdout
                } else {
                    Destination::File(path)
                });
            }
        }
    }
    Ok(pending
        .into_iter()
        .map(|(format, destination)| OutputTarget {
            format,
            destination: destination.unwrap_or_else(|| default_destination(format)),
        })
        .collect())
}

/// The run's output targets, precedence CLI > config > default: the CLI `--format` pairs,
/// else the config `[output]` table, else the default auto-console target.
///
/// # Errors
///
/// Propagates a `--format`/`--output-file` pairing error from [`resolve_cli_targets`], or a
/// config path the config may not write.
pub(crate) fn resolve_targets(
    matches: &ArgMatches,
    args: &LintArgs,
    config: Option<&YamlLintConfig>,
) -> Result<Vec<OutputTarget>, String> {
    let cli_targets = resolve_cli_targets(matches, args)?;
    let targets = if cli_targets.is_empty() {
        config_or_default_targets(config)?
    } else {
        cli_targets
    };
    deprecation::set_github_output(github_target(&targets));
    Ok(targets)
}

pub(crate) fn config_or_default_targets(
    config: Option<&YamlLintConfig>,
) -> Result<Vec<OutputTarget>, String> {
    let mut targets = config.map_or_else(|| Ok(Vec::new()), config_targets)?;
    if targets.is_empty() {
        targets.push(default_target(CliFormat::Auto));
    }
    Ok(targets)
}

pub(crate) fn default_target(choice: CliFormat) -> OutputTarget {
    let format = detect_output_format(choice);
    OutputTarget {
        destination: default_destination(format),
        format,
    }
}

/// One target per declared format, in `OutputTable::entries` order (deterministic). Table
/// field names are exactly the `--format` value names (so the `from_str` cannot fail), and
/// `auto` is env-resolved like `--format auto`.
fn config_targets(config: &YamlLintConfig) -> Result<Vec<OutputTarget>, String> {
    config
        .output()
        .into_iter()
        .flat_map(OutputTable::entries)
        .filter_map(|(name, destination)| {
            let destination = destination?;
            let choice = CliFormat::from_str(name, false)
                .expect("OutputTable field names match CliFormat value names");
            Some(config_target(config, name, choice, destination))
        })
        .collect()
}

fn config_target(
    config: &YamlLintConfig,
    name: &str,
    choice: CliFormat,
    destination: &OutputDestination,
) -> Result<OutputTarget, String> {
    let format = detect_output_format(choice);
    let destination = match destination.path.as_deref() {
        None => default_destination(format),
        Some("-") => Destination::Stdout,
        Some(path) => Destination::File(config.writable_path(
            &format!("output.{name}.path"),
            PathBuf::from(path),
            &format!(
                "`ryl check --output-format {name} --output-file PATH`, or redirect \
                 `ryl format --check --output-format {name}`,"
            ),
        )?),
    };
    Ok(OutputTarget {
        format,
        destination,
    })
}

fn detect_output_format(choice: CliFormat) -> OutputFormat {
    match choice {
        CliFormat::Standard => OutputFormat::Standard,
        CliFormat::Colored => OutputFormat::Colored,
        CliFormat::Github => OutputFormat::Github,
        CliFormat::Parsable => OutputFormat::Parsable,
        CliFormat::Junit => OutputFormat::Junit,
        CliFormat::Gitlab => OutputFormat::Gitlab,
        CliFormat::Auto => {
            if github_env_active() {
                OutputFormat::Github
            } else if supports_color() {
                OutputFormat::Colored
            } else {
                OutputFormat::Standard
            }
        }
    }
}

/// An opened output destination. A file is opened create+write but **not** truncate, so its
/// contents survive until [`OutputSink::start`] truncates it: a later target failing to
/// open then cannot destroy an existing artifact (a freshly created one may be left empty
/// if a later target aborts; see [`open_destination`]).
pub(crate) enum OutputSink {
    /// Buffered stdout or stderr.
    Stream(Box<dyn Write>),
    /// A `--output-file` target, truncated when the output starts.
    File(File),
}

impl OutputSink {
    /// The writer for this sink's complete contents, a file truncated first to clear any
    /// prior artifact.
    pub fn start(self) -> std::io::Result<Box<dyn Write>> {
        match self {
            Self::Stream(writer) => Ok(writer),
            Self::File(file) => {
                file.set_len(0)?;
                Ok(Box::new(BufWriter::new(file)))
            }
        }
    }
}

/// Open one destination for writing. A file is opened create+write but **not** truncate, so
/// an unopenable `--output-file` fails fast (before `--fix` mutates anything) yet an existing
/// destination survives until [`OutputSink::start`] truncates it. A freshly-created
/// destination may be left empty if a later target/collision aborts the run (cleaning it by
/// path would race a concurrent writer); gate CI artifact use on the exit code.
///
/// # Errors
///
/// Returns an error if a [`Destination::File`] path cannot be opened/created.
fn open_destination(destination: &Destination) -> Result<OutputSink, String> {
    match destination {
        Destination::Stdout => Ok(OutputSink::Stream(Box::new(BufWriter::new(
            std::io::stdout(),
        )))),
        Destination::Stderr => Ok(OutputSink::Stream(Box::new(BufWriter::new(
            std::io::stderr(),
        )))),
        Destination::File(path) => {
            let file = File::options()
                .create(true)
                .write(true)
                .truncate(false)
                .open(path)
                .map_err(|err| {
                    format!(
                        "error: cannot open --output-file {}: {err}",
                        sanitize_control(&path.display().to_string())
                    )
                })?;
            Ok(OutputSink::File(file))
        }
    }
}

/// Open every destination up front (so an unopenable `--output-file` fails before `--fix`
/// mutates any source), then reject two outputs resolving to the same file. The collision
/// check runs after opening so `same_file::Handle` can resolve symlink/hard link/aliased
/// parents.
///
/// # Errors
///
/// Propagates the first [`open_destination`] failure, or a same-file collision among the
/// `--output-file` targets.
pub(crate) fn open_targets(
    targets: &[OutputTarget],
) -> Result<Vec<OutputSink>, String> {
    let sinks = targets
        .iter()
        .map(|target| open_destination(&target.destination))
        .collect::<Result<Vec<_>, _>>()?;
    reject_colliding_output_files(targets)?;
    Ok(sinks)
}

fn output_file_paths(targets: &[OutputTarget]) -> impl Iterator<Item = &Path> {
    targets
        .iter()
        .filter_map(|target| match &target.destination {
            Destination::File(path) => Some(path.as_path()),
            Destination::Stdout | Destination::Stderr => None,
        })
}

/// File-independent target guards: `--diff` cannot pair with a report format, and at most one
/// target per console stream. The same-file collision guard needs the files opened (so
/// symlinked parents resolve), so it lives in [`open_targets`] instead.
///
/// # Errors
///
/// Returns a usage error for any of the conflicts above.
pub(crate) fn validate_targets(
    targets: &[OutputTarget],
    diff: bool,
) -> Result<(), String> {
    if diff {
        // `--diff` renders no target (it emits only its own diff), so stream-uniqueness and
        // file-collision do not apply: the sole conflict is an explicit report format.
        return reject_diff_report_conflict(targets);
    }
    reject_duplicate_streams(targets)
}

/// `--diff` with a report format is a usage error: the diff path emits only its patch, so the
/// report would never be produced.
fn reject_diff_report_conflict(targets: &[OutputTarget]) -> Result<(), String> {
    if targets.iter().any(|target| !target.format.is_streaming()) {
        return Err(
            "error: `--diff` cannot be combined with `--output-format junit` or `--output-format gitlab`"
                .to_string(),
        );
    }
    Ok(())
}

/// At most one target per stream; two reports interleaved on one stream are unparsable.
fn reject_duplicate_streams(targets: &[OutputTarget]) -> Result<(), String> {
    let (mut stdout, mut stderr) = (false, false);
    for target in targets {
        match target.destination {
            Destination::Stdout if stdout => {
                return Err(
                    "error: at most one output may go to stdout (`-`); give the others a \
                     file destination"
                        .to_string(),
                );
            }
            Destination::Stderr if stderr => {
                return Err(
                    "error: at most one output may go to the console (stderr); give the \
                     others a file destination"
                        .to_string(),
                );
            }
            Destination::Stdout => stdout = true,
            Destination::Stderr => stderr = true,
            Destination::File(_) => {}
        }
    }
    Ok(())
}

/// A path's identity for collision checks: its lexical absolute form (covering a
/// not-yet-created destination) plus, when it exists, its file identity via
/// `same_file::Handle`. Shared by the output-output and output-input collision guards.
struct PathIdentity<'a> {
    display: &'a Path,
    abs: PathBuf,
    handle: Option<Handle>,
}

impl<'a> PathIdentity<'a> {
    fn of(path: &'a Path) -> Self {
        Self {
            display: path,
            abs: lexical_abspath(path),
            handle: Handle::from_path(path).ok(),
        }
    }

    /// Whether `self` and `other` are lexically equal or (when `self` exists) the same
    /// underlying file, so a symlink or hard link is caught.
    fn same_file(&self, other: &PathIdentity) -> bool {
        self.abs == other.abs || (self.handle.is_some() && self.handle == other.handle)
    }
}

/// No two `--output-file` targets may resolve to the same file (the second would clobber the
/// first). Called from [`open_targets`] after opening, so `same_file::Handle` resolves a
/// shared symlink/hard link/aliased parent that a lexical comparison alone would miss. An
/// existing file without read permission cannot be identity-checked and is matched lexically
/// only: an adversarial, non-real-world case.
fn reject_colliding_output_files(targets: &[OutputTarget]) -> Result<(), String> {
    let outputs: Vec<PathIdentity> =
        output_file_paths(targets).map(PathIdentity::of).collect();
    for (index, output) in outputs.iter().enumerate() {
        if outputs[index + 1..]
            .iter()
            .any(|other| output.same_file(other))
        {
            return Err(format!(
                "error: output path {} is written by more than one format",
                sanitize_control(&output.display.display().to_string())
            ));
        }
    }
    Ok(())
}

/// Refuse an `--output-file` matching a linted input, so a report can never truncate the
/// source it just linted (or, with `--fix`, the freshly-fixed file). Uses the same lexical +
/// file-identity match as [`reject_colliding_output_files`], catching a symlink or hard link
/// onto an input.
///
/// # Errors
///
/// Returns a usage error when an output path resolves to one of the `inputs`.
pub(crate) fn reject_input_collisions<'a>(
    targets: &[OutputTarget],
    inputs: impl Iterator<Item = &'a Path>,
) -> Result<(), String> {
    let outputs: Vec<PathIdentity> =
        output_file_paths(targets).map(PathIdentity::of).collect();
    if outputs.is_empty() {
        return Ok(());
    }
    for input in inputs {
        let input = PathIdentity::of(input);
        for output in &outputs {
            if output.same_file(&input) {
                return Err(format!(
                    "error: output file {} is also a linted input; refusing to overwrite it",
                    sanitize_control(&output.display.display().to_string())
                ));
            }
        }
    }
    Ok(())
}

fn github_env_active() -> bool {
    std::env::var_os("GITHUB_ACTIONS").is_some()
        && std::env::var_os("GITHUB_WORKFLOW").is_some()
}

fn supports_color() -> bool {
    if std::env::var_os("NO_COLOR").is_some() {
        return false;
    }
    if std::env::var_os("FORCE_COLOR").is_some() {
        return true;
    }
    std::io::stderr().is_terminal()
}

pub(crate) fn github_target(targets: &[OutputTarget]) -> bool {
    targets
        .iter()
        .any(|target| target.format == OutputFormat::Github)
}
