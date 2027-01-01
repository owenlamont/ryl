use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::config::{
    ANY_FOLDER, ConfigContext, Env, FormatEnv, LocalSchemasEnv, PerFileConfig,
    SourceKind, SystemEnv, Usage, YamlLintConfig, load_fallback, load_project_config,
    load_shared_fallback, locate_per_file,
};
use crate::rules::schema::Lookups;

pub struct ResolvedConfig {
    pub base_dir: PathBuf,
    pub config: Arc<YamlLintConfig>,
    pub found: bool,
}

pub type LintFile = (PathBuf, Arc<ResolvedConfig>, SourceKind);

#[must_use]
pub fn small_file_batch(files: &[LintFile]) -> bool {
    match files {
        [] => true,
        [file] => file
            .0
            .metadata()
            .is_ok_and(|metadata| metadata.len() <= 65_536),
        _ => false,
    }
}

/// `compute` each file on the rayon pool and hand each result, with the stderr it wrote, to
/// `emit` in input order, stopping at `emit`'s first error. The caller is not a pool
/// worker, so it emits while every worker computes; tasks never block, so a nested
/// `rayon::join` cannot deadlock.
///
/// # Errors
///
/// Returns the first error from `emit`.
///
/// # Panics
///
/// Panics with a message of its own when `compute` panics; the panic hook has already
/// printed the original.
pub fn try_for_each_ordered<R: Send, E>(
    files: &[LintFile],
    compute: impl Fn(&LintFile) -> R + Sync,
    mut emit: impl FnMut(usize, (R, Vec<u8>)) -> Result<(), E>,
) -> Result<(), E> {
    let compute = |file: &LintFile| capture_file_stderr(|| compute(file));
    if small_file_batch(files) {
        return files
            .iter()
            .enumerate()
            .try_for_each(|(index, file)| emit(index, compute(file)));
    }
    // Several small files per task amortise the wakeup each spawn costs.
    let threads = rayon::current_num_threads();
    let chunk = (files.len() / (threads * 4)).clamp(1, 8);
    // Tasks computed past the oldest unemitted one: enough to keep every worker busy past
    // a slow file while memory stays flat in the file count.
    let in_flight = threads * 8;
    let chunks = files.len().div_ceil(chunk);
    let (sender, receiver) = std::sync::mpsc::channel();
    rayon::in_place_scope_fifo(|scope| {
        let spawn = |task: usize| {
            let (sender, compute) = (sender.clone(), &compute);
            scope.spawn_fifo(move |_| {
                let start = task * chunk;
                let batch = &files[start..files.len().min(start + chunk)];
                let results =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        batch.iter().map(compute).collect::<Vec<_>>()
                    }));
                let _ = sender.send((task, results.ok()));
            });
        };
        (0..chunks.min(in_flight)).for_each(spawn);
        let mut ring = Vec::from_fn(in_flight, |_| None);
        for task in 0..chunks {
            let results = loop {
                if let Some(results) = ring[task % in_flight].take() {
                    break results;
                }
                let (done, results) = receiver.recv().expect("a spawned task replies");
                ring[done % in_flight] = Some(results);
            };
            if task + in_flight < chunks {
                spawn(task + in_flight);
            }
            for (offset, result) in results
                .expect("a file's worker panicked")
                .into_iter()
                .enumerate()
            {
                emit(task * chunk + offset, result)?;
            }
        }
        Ok(())
    })
}

mod stderr;
pub(crate) use stderr::write_file_stderr;

pub(crate) fn capture_file_stderr<T>(f: impl FnOnce() -> T) -> (T, Vec<u8>) {
    crate::format::layout::stats::unrecorded(|| stderr::capture_file_stderr(f))
}

/// Replace control characters with a visible `\u{..}` escape, so a crafted key, anchor,
/// or filename cannot inject terminal escape sequences or, via a newline, a GitHub
/// Actions workflow command, nor split a single-line message. Printable text (incl.
/// multibyte Unicode) is untouched except bidi controls; the safe case borrows without allocating.
#[must_use]
pub fn sanitize_control(text: &str) -> Cow<'_, str> {
    escape_chars(text, is_output_control)
}

pub(crate) fn is_output_control(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

#[cfg(feature = "lsp")]
pub(crate) fn sanitize_owned(text: String) -> String {
    match sanitize_control(&text) {
        Cow::Borrowed(_) => text,
        Cow::Owned(escaped) => escaped,
    }
}

/// Replace each char `escaped` matches with a visible `\u{..}` escape, borrowing when none does.
pub(crate) fn escape_chars(
    text: &str,
    escaped: impl Fn(char) -> bool + Copy,
) -> Cow<'_, str> {
    if !text.contains(escaped) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if escaped(ch) {
            write!(out, "\\u{{{:x}}}", ch as u32)
                .expect("writing to a String is infallible");
        } else {
            out.push(ch);
        }
    }
    Cow::Owned(out)
}

/// Absolute, lexically-normalized form of `path` (`a/../b` -> `b`). Purely lexical:
/// symlinks are **not** resolved, so a symlink stays distinct from its target (matching
/// ruff, preserving the `--fix`/`--diff` symlink skip).
///
/// # Panics
///
/// Panics if `path` is empty (`std::path::absolute` rejects it); callers pass non-empty
/// file paths or the stdin label.
#[must_use]
pub fn lexical_abspath(path: &Path) -> PathBuf {
    let absolute =
        std::path::absolute(path).expect("a non-empty input path is absolutizable");
    normalize_lexically(&absolute)
}

/// Resolves an absolute path's `.` and `..` without touching the filesystem.
pub(crate) fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        if component == std::path::Component::ParentDir {
            // The path is rooted, so `pop` is a no-op at the root (`/..` == `/`).
            out.pop();
        } else {
            out.push(component);
        }
    }
    out
}

// In GitHub Actions workflow-command output a raw newline would start a new
// `::command::`: a CI injection vector. Escape as `@actions/core` does (data escapes
// `%`/CR/LF; a `property` like `file=` also escapes `:`/`,`), but render any other
// control char as a literal `\u{..}`, never a `%XX` the runner would decode back into a
// raw control char that could drive ANSI sequences, so the result holds no control char.
#[must_use]
pub fn github_escape(value: &str, property: bool) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '\r' => out.push_str("%0D"),
            '\n' => out.push_str("%0A"),
            ':' if property => out.push_str("%3A"),
            ',' if property => out.push_str("%2C"),
            c if is_output_control(c) => {
                write!(out, "\\u{{{:x}}}", c as u32)
                    .expect("writing to a String is infallible");
            }
            c => out.push(c),
        }
    }
    out
}

/// `display` made relative to `project_root`, forward-slashed, no `./` prefix (GitLab's
/// requirement), `..` segments for a path outside the root. Control chars are escaped
/// so a crafted filename cannot inject.
#[must_use]
pub fn report_display_path(display: &Path, project_root: &Path) -> String {
    sanitize_control(&report_relative_path(display, project_root)).into_owned()
}

/// Project-relative report path with native separators normalized to slashes.
#[must_use]
pub fn report_relative_path(display: &Path, project_root: &Path) -> String {
    let absolute = lexical_abspath(display);
    let root = lexical_abspath(project_root);
    let relative = relativize(&absolute, &root);
    relative
        .to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/")
}

/// `target` relative to `base` (both absolute, lexically normalized), with `..` for the
/// unshared part of `base`. Two different Windows drive prefixes share nothing and fall
/// back to a `..`-prefixed path, since no cross-drive relative path exists.
fn relativize(target: &Path, base: &Path) -> PathBuf {
    let mut target_parts = target.components().peekable();
    let mut base_parts = base.components().peekable();
    while target_parts.peek().is_some() && target_parts.peek() == base_parts.peek() {
        target_parts.next();
        base_parts.next();
    }
    let mut relative = PathBuf::new();
    for _ in base_parts {
        relative.push("..");
    }
    relative.extend(target_parts);
    relative
}

/// Resolve the configuration context for `path`, reusing `global_cfg` when present.
///
/// # Errors
/// Returns an error when configuration discovery fails for `path`.
pub fn resolve_ctx(
    path: &Path,
    global_cfg: Option<&Arc<ResolvedConfig>>,
    flags: &CliConfigFlags,
    cache: &mut ConfigCache,
) -> Result<(Arc<ResolvedConfig>, Vec<String>), String> {
    if let Some(context) = global_cfg {
        return Ok((Arc::clone(context), Vec::new()));
    }
    let start = path
        .parent()
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    if let Some(entry) = cache.by_dir.get(&start) {
        return Ok((Arc::clone(entry), Vec::new()));
    }
    let envx = flags.env();
    let (entry, notices) = match locate_per_file(path, envx)? {
        PerFileConfig::Project {
            cfg_path,
            mut notices,
        } => {
            if let Some(entry) = cache.by_config.get(&cfg_path) {
                (Arc::clone(entry), notices)
            } else {
                let mut ctx = load_project_config(&cfg_path, envx)?;
                // Each spelling keeps its own base dir, but one file warns once.
                let identity =
                    std::fs::canonicalize(&cfg_path).unwrap_or(cfg_path.clone());
                if !cache.warned.insert(identity) {
                    ctx.notices.clear();
                }
                let entry = resolved(ctx, flags, &cache.lookups, &mut notices)?;
                // A link to a folder spells its config another way; a config that is
                // itself a link is loaded, and counts, for each folder holding one.
                let folder = std::fs::canonicalize(cfg_path.with_file_name("."))
                    .unwrap_or(cfg_path.clone());
                let name = cfg_path.file_name().unwrap_or_default();
                if cache.counted.insert(folder.join(name)) {
                    cache.usage.add(&entry.config).map_err(|excess| {
                        format!("invalid config: {}: {excess}", cfg_path.display())
                    })?;
                }
                cache.by_config.insert(cfg_path, Arc::clone(&entry));
                (entry, notices)
            }
        }
        PerFileConfig::Fallback(folder) => {
            let mut notices = Vec::new();
            let shared = if let Some(shared) = cache.fallback.get() {
                shared.clone()
            } else {
                let shared = load_shared_fallback(envx)?
                    .map(|ctx| resolved(ctx, flags, &cache.lookups, &mut notices))
                    .transpose()?;
                cache.fallback.get_or_init(|| shared).clone()
            };
            let entry = match shared {
                Some(shared) if shared.base_dir == Path::new(ANY_FOLDER) => {
                    Arc::new(ResolvedConfig {
                        base_dir: folder,
                        config: Arc::clone(&shared.config),
                        found: shared.found,
                    })
                }
                Some(shared) => shared,
                None => resolved(
                    load_fallback(envx, &folder)?,
                    flags,
                    &cache.lookups,
                    &mut notices,
                )?,
            };
            (entry, notices)
        }
    };
    cache.by_dir.insert(start, Arc::clone(&entry));
    Ok((entry, notices))
}

/// Resolved configs keyed by input directory, and project configs by their file, so
/// directories sharing one config file share one loaded config; `warned` holds the config
/// files whose notices were already reported.
#[derive(Default)]
pub struct ConfigCache {
    by_dir: HashMap<PathBuf, Arc<ResolvedConfig>>,
    by_config: HashMap<PathBuf, Arc<ResolvedConfig>>,
    warned: HashSet<PathBuf>,
    lookups: Lookups,
    /// The fallback config once loaded, `None` inside where each folder needs its own.
    fallback: OnceCell<Option<Arc<ResolvedConfig>>>,
    /// What the project configs hold, each in `counted` once.
    usage: Usage,
    counted: HashSet<PathBuf>,
}

/// CLI overrides applied to every resolved config.
#[derive(Debug, Default)]
pub struct CliConfigFlags {
    pub format_only: bool,
    pub markdown: bool,
    pub enable: Option<Vec<&'static str>>,
    /// The rules in `enable` that only `ALL` selected.
    pub from_all: Vec<&'static str>,
    pub disable: Vec<&'static str>,
    pub exclude: Option<Vec<String>>,
    pub unsafe_fixes: Option<bool>,
}

impl CliConfigFlags {
    /// The environment to load configs in, which fetches schemas only for a rule that runs.
    #[must_use]
    pub fn env(&self) -> &'static dyn Env {
        let schema = &crate::rules::schema::ID;
        let selected =
            (self.enable.as_ref()).is_none_or(|rules| rules.contains(schema));
        if self.format_only {
            &FormatEnv
        } else if selected && !self.disable.contains(schema) {
            &SystemEnv
        } else {
            &LocalSchemasEnv
        }
    }

    /// Returns a warning when `--enable ALL` had to drop a rule the config conflicts with.
    ///
    /// # Errors
    /// Returns an error for an invalid exclusion glob or conflicting enabled rules.
    pub fn apply(
        &self,
        cfg: &mut YamlLintConfig,
        base_dir: &Path,
    ) -> Result<Option<String>, String> {
        if self.markdown {
            cfg.enable_default_markdown(base_dir);
        }
        if let Some(rules) = &self.enable {
            cfg.restrict_rules(rules);
        }
        cfg.disable_rules(&self.disable);
        if let Some(enabled) = self.unsafe_fixes {
            cfg.set_unsafe_fixes(enabled);
        }
        if let Some(patterns) = &self.exclude {
            cfg.replace_exclude(patterns)?;
        }
        // Finalize already rejected a config naming a rule that cannot run, so one here
        // means the CLI enabled it, by name or through `ALL`.
        cfg.resolve_rule_conflicts(&self.from_all)
    }
}

// The global config is adjusted once by the caller; a discovered one here, before
// caching, so its matcher is built once.
fn resolved(
    ctx: ConfigContext,
    flags: &CliConfigFlags,
    lookups: &Lookups,
    notices: &mut Vec<String>,
) -> Result<Arc<ResolvedConfig>, String> {
    let mut cfg = ctx.config;
    notices.extend(ctx.notices);
    notices.extend(flags.apply(&mut cfg, &ctx.base_dir)?);
    cfg.share_lookups(lookups);
    Ok(Arc::new(ResolvedConfig {
        base_dir: ctx.base_dir,
        config: Arc::new(cfg),
        found: ctx.config_found || flags.enable.is_some(),
    }))
}

#[must_use]
pub fn is_symlink_or_junction(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}
