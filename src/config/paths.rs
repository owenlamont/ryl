use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use globset::{GlobBuilder, GlobMatcher, escape as glob_escape};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use regex::Regex;

use crate::cli_support::lexical_abspath;
use crate::config::env::{Env, process_cwd};
use crate::config_schema::NormalizedPerLineIgnore;
use crate::directives::PerLineRuleApply;

pub(crate) const CASE_INSENSITIVE_PATHS: bool = cfg!(any(windows, target_os = "macos"));

#[derive(Debug, Clone, Copy)]
pub(super) enum PathCase {
    Sensitive,
    Insensitive,
}

impl From<bool> for PathCase {
    fn from(insensitive: bool) -> Self {
        if insensitive {
            Self::Insensitive
        } else {
            Self::Sensitive
        }
    }
}

impl PathCase {
    pub(super) fn is_insensitive(self) -> bool {
        matches!(self, Self::Insensitive)
    }
}

fn strip_path_prefix<'a>(
    path: &'a Path,
    base: &Path,
    case_insensitive: bool,
) -> Option<&'a Path> {
    let mut components = path.components();
    for base_component in base.components() {
        let component = components.next()?;
        let matched = if case_insensitive {
            component
                .as_os_str()
                .as_encoded_bytes()
                .eq_ignore_ascii_case(base_component.as_os_str().as_encoded_bytes())
        } else {
            component == base_component
        };
        if !matched {
            return None;
        }
    }
    Some(components.as_path())
}

pub(crate) fn paths_equal(left: &Path, right: &Path, case_insensitive: bool) -> bool {
    strip_path_prefix(left, right, case_insensitive)
        .is_some_and(|rest| rest.as_os_str().is_empty())
}

pub(crate) fn path_has_name(
    path: &Path,
    names: &[&str],
    case_insensitive: bool,
) -> bool {
    path.file_name().is_some_and(|name| {
        names.iter().any(|candidate| {
            paths_equal(Path::new(name), Path::new(candidate), case_insensitive)
        })
    })
}

/// A rule's `orders` entries, each with its `files` globs; none match every file.
pub(super) type FileOrders<T> = Vec<(Vec<PathGlob>, T)>;

pub(super) fn orders_for<T: Clone>(orders: &FileOrders<T>, path: &Path) -> Vec<T> {
    orders
        .iter()
        .filter(|(files, _)| PathGlob::selects(files, path))
        .map(|(_, order)| order.clone())
        .collect()
}

/// A compiled matcher whose `Debug` omits the regex engine's match-time caches, because
/// the result cache keys on the config's `Debug`; sibling fields hold its source patterns.
#[derive(Clone)]
pub(super) struct Compiled<T>(T);

impl<T> std::fmt::Debug for Compiled<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Compiled")
    }
}

impl<T> std::ops::Deref for Compiled<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

#[derive(Debug, Clone)]
pub(super) struct PerFileIgnore {
    pub(super) glob: PathGlob,
    pub(super) rules: Vec<String>,
}

impl PerFileIgnore {
    fn new(
        pattern: &str,
        rules: Vec<String>,
        base_dir: &Path,
        case_insensitive: bool,
    ) -> Result<Self, String> {
        let glob = PathGlob::new(pattern, base_dir, case_insensitive).map_err(|err| {
            let (_, pattern) = split_negation(pattern);
            format!(
                "invalid config: per-file-ignores pattern '{pattern}' is invalid: {err}"
            )
        })?;
        Ok(Self { glob, rules })
    }
}

/// A path glob matching a file by its basename or by its absolute path, with a leading
/// `!` inverting the whole match. A file outside the config dir can only match a relative
/// pattern by basename, as in ruff and yamllint.
#[derive(Debug, Clone)]
pub(crate) struct PathGlob {
    basename: Compiled<GlobMatcher>,
    absolute: Compiled<GlobMatcher>,
    pub(crate) negated: bool,
    cwd: PathBuf,
}

impl PathGlob {
    pub(crate) fn selects(globs: &[Self], path: &Path) -> bool {
        (globs.iter().all(|glob| glob.negated)
            || globs.iter().any(|glob| !glob.negated && glob.matches(path)))
            && globs
                .iter()
                .filter(|glob| glob.negated)
                .all(|glob| glob.matches(path))
    }

    /// `base_dir` resolves against the cwd, as walked and CLI paths do.
    pub(crate) fn new(
        pattern: &str,
        base_dir: &Path,
        case_insensitive: bool,
    ) -> Result<Self, globset::Error> {
        let (negated, pattern) = split_negation(pattern);
        let basename = GlobBuilder::new(pattern)
            .case_insensitive(case_insensitive)
            .build()?
            .compile_matcher();
        let cwd = lexical_abspath(Path::new("."));
        let anchor = normalize_lexically(&cwd.join(base_dir));
        let absolute = GlobBuilder::new(&absolute_glob_pattern(pattern, &anchor))
            .case_insensitive(case_insensitive)
            .build()
            .expect("an escaped anchor keeps a valid pattern valid")
            .compile_matcher();
        Ok(Self {
            basename: Compiled(basename),
            absolute: Compiled(absolute),
            negated,
            cwd,
        })
    }

    pub(crate) fn matches(&self, path: &Path) -> bool {
        let filename_matches = path
            .file_name()
            .is_some_and(|file_name| self.basename.is_match(Path::new(file_name)));
        let matched = filename_matches
            || self
                .absolute
                .is_match(normalize_lexically(&self.cwd.join(path)));
        matched != self.negated
    }
}

/// Split a leading `!` negation marker off a glob pattern, returning `(negated, rest)`.
fn split_negation(pattern: &str) -> (bool, &str) {
    pattern
        .strip_prefix('!')
        .map_or((false, pattern), |rest| (true, rest))
}

/// Resolves an absolute path's `.` and `..` without touching the filesystem, so a glob
/// pattern and the paths it matches normalize identically.
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        if component == Component::ParentDir {
            out.pop();
        } else {
            out.push(component);
        }
    }
    out
}

fn absolute_glob_pattern(pattern: &str, anchor: &Path) -> String {
    let anchored = if Path::new(pattern).is_absolute() {
        PathBuf::from(pattern)
    } else {
        let escaped_anchor = glob_escape(&anchor.to_string_lossy());
        PathBuf::from(format!(
            "{escaped_anchor}{}{pattern}",
            std::path::MAIN_SEPARATOR
        ))
    };
    normalize_lexically(&anchored)
        .to_string_lossy()
        .into_owned()
}

/// The rules a `per-line-ignores` entry suppresses, resolved to `&'static str` ids;
/// `None` means every rule (the `ALL` selector), matching `directives::insert_rules`'s
/// `None`-means-all convention so the directives builder expands `ALL` in one place.
fn resolve_per_line_rules(rules: &[String]) -> Option<Vec<&'static str>> {
    if rules.iter().any(|rule| rule == "ALL") {
        return None;
    }
    Some(
        rules
            .iter()
            .map(|rule| {
                crate::rules::ALL_RULE_IDS
                    .iter()
                    .copied()
                    .find(|id| *id == rule)
                    .expect("per-line-ignores rule names are validated rule ids")
            })
            .collect(),
    )
}

/// Compiled `per-line-ignores` entry: an optional path glob, an optional line regex, and
/// the rules to suppress (`None` = all). No path glob applies to every file. At least one
/// of path/regex is guaranteed by validation.
#[derive(Debug, Clone)]
pub(super) struct PerLineIgnoreMatcher {
    pub(super) path_glob: Option<PathGlob>,
    regex: Option<Regex>,
    rules: Option<Vec<&'static str>>,
}

impl PerLineIgnoreMatcher {
    /// Infallible: `validate_per_line_ignores` already proved every regex/glob compiles.
    fn new(
        entry: &NormalizedPerLineIgnore,
        base_dir: &Path,
        case_insensitive: bool,
    ) -> Self {
        let path_glob = entry.path.as_deref().map(|pattern| {
            PathGlob::new(pattern, base_dir, case_insensitive)
                .expect("per-line-ignores `path` compiles after config validation")
        });
        let regex = entry.regex.as_deref().map(|pattern| {
            crate::user_regex::compile(pattern)
                .expect("per-line-ignores `regex` compiles after config validation")
        });
        Self {
            path_glob,
            regex,
            rules: resolve_per_line_rules(&entry.rules),
        }
    }

    pub(super) fn path_matches(&self, path: &Path) -> bool {
        self.path_glob
            .as_ref()
            .is_none_or(|glob| glob.matches(path))
    }

    pub(super) fn as_apply(&self) -> PerLineRuleApply<'_> {
        PerLineRuleApply {
            regex: self.regex.as_ref(),
            rules: self.rules.as_deref(),
        }
    }
}

pub(super) fn build_per_line_ignores(
    entries: &[NormalizedPerLineIgnore],
    base_dir: &Path,
    case_insensitive: bool,
) -> Vec<PerLineIgnoreMatcher> {
    entries
        .iter()
        .map(|entry| PerLineIgnoreMatcher::new(entry, base_dir, case_insensitive))
        .collect()
}

pub(super) fn build_glob_matcher(
    base_dir: &Path,
    patterns: &[String],
    case_insensitive: bool,
) -> Option<Compiled<Gitignore>> {
    if patterns.is_empty() {
        return None;
    }
    let mut builder =
        GitignoreBuilder::new(lexical_abspath(&process_cwd().join(base_dir)));
    builder
        .case_insensitive(case_insensitive)
        .expect("setting case sensitivity is infallible");
    builder.allow_unclosed_class(false);
    for pat in patterns {
        let normalized = pat.trim_end_matches(['\r']);
        let _ = builder.add_line(None, normalized);
    }
    builder.build().ok().map(Compiled)
}

pub(super) fn build_ignore_matcher(
    patterns: &[String],
    from_files: &[String],
    from_file_key: &str,
    envx: &dyn Env,
    base_dir: &Path,
) -> Result<(Option<Compiled<Gitignore>>, Vec<String>), String> {
    if patterns.is_empty() && from_files.is_empty() {
        return Ok((None, Vec::new()));
    }

    let mut builder =
        GitignoreBuilder::new(lexical_abspath(&process_cwd().join(base_dir)));
    builder
        .case_insensitive(envx.case_insensitive_paths())
        .expect("setting case sensitivity is infallible");
    builder.allow_unclosed_class(false);
    let mut any_pattern = false;

    for pat in patterns {
        let normalized = pat.trim_end_matches(['\r']);
        if let Err(err) = builder.add_line(None, normalized) {
            return Err(format!(
                "invalid config: ignore pattern '{normalized}' is invalid: {err}"
            ));
        }
        any_pattern = true;
    }

    let mut extra_patterns = Vec::new();
    for source in from_files {
        let source_path = Path::new(source);
        let resolved = if source_path.is_absolute() {
            source_path.to_path_buf()
        } else {
            base_dir.join(source_path)
        };
        let data = match envx.read_to_string(&resolved) {
            Ok(text) => text,
            Err(err) => {
                return Err(format!(
                    "failed to read {from_file_key} {}: {err}",
                    resolved.display()
                ));
            }
        };
        for line in data.lines() {
            let normalized = line.trim_end_matches(['\r']);
            if normalized.trim().is_empty() {
                continue;
            }
            if let Err(err) = builder.add_line(Some(resolved.clone()), normalized) {
                return Err(format!(
                    "invalid config: {from_file_key} pattern in {} is invalid: {err}",
                    resolved.display()
                ));
            }
            extra_patterns.push(normalized.to_string());
            any_pattern = true;
        }
    }

    let matcher = any_pattern.then(|| {
        Compiled(
            builder
                .build()
                .expect("ignore matcher build should not fail after validation"),
        )
    });
    Ok((matcher, extra_patterns))
}

pub(super) fn build_per_file_ignores(
    per_file_ignores: &BTreeMap<String, Vec<String>>,
    base_dir: &Path,
    case_insensitive: bool,
) -> Result<Vec<PerFileIgnore>, String> {
    per_file_ignores
        .iter()
        .map(|(pattern, rules)| {
            PerFileIgnore::new(pattern, rules.clone(), base_dir, case_insensitive)
        })
        .collect()
}

/// Resolves a relative path or base via the cwd; a path outside the base falls back
/// to its file name, as `ignore` panics on one not under its root.
pub(super) fn relative_to_base<'a>(
    path: &'a Path,
    base_dir: &Path,
    case_insensitive: bool,
) -> Cow<'a, Path> {
    let plain = |rel: &Path| {
        rel.components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
    };
    if let Some(rel) = strip_path_prefix(path, base_dir, case_insensitive)
        && plain(rel)
        && spelled_as_components(rel)
    {
        return Cow::Borrowed(rel);
    }
    let cwd = process_cwd();
    let (path_from_cwd, base_from_cwd) = (cwd.join(path), cwd.join(base_dir));
    if let Some(rel) =
        strip_path_prefix(&path_from_cwd, &base_from_cwd, case_insensitive)
        && plain(rel)
    {
        return Cow::Owned(rel.components().collect());
    }
    let parent =
        |path: &Path| path.components().any(|part| part == Component::ParentDir);
    let normalized = if parent(path) || parent(base_dir) {
        strip_path_prefix(
            &lexical_abspath(&path_from_cwd),
            &lexical_abspath(&base_from_cwd),
            case_insensitive,
        )
        .map(Path::to_path_buf)
    } else {
        None
    };
    Cow::Owned(
        normalized.unwrap_or_else(|| path.file_name().map_or_default(PathBuf::from)),
    )
}

/// `components()` hides an interior `.` and doubled separators that the matcher still
/// sees, so a path is only matchable as given when its components spell it exactly.
fn spelled_as_components(path: &Path) -> bool {
    let (parts, bytes) = path
        .components()
        .fold((0_usize, 0), |(parts, bytes), part| {
            (parts + 1, bytes + part.as_os_str().len())
        });
    bytes + parts.saturating_sub(1) == path.as_os_str().len()
}

pub(super) fn path_matches_ignore(
    matcher: &Gitignore,
    path: &Path,
    base_dir: &Path,
    case_insensitive: bool,
) -> bool {
    let rel = relative_to_base(path, base_dir, case_insensitive);
    let rel = rel.as_ref();
    let direct = matcher.matched(rel, false);
    if direct.is_whitelist() {
        return false;
    }
    if direct.is_ignore() {
        return true;
    }
    matcher.matched_path_or_any_parents(rel, false).is_ignore()
}
