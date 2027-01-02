use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use globset::{Glob, GlobBuilder, GlobMatcher, escape as glob_escape};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use regex::Regex;

use crate::bounded_read::MAX_CONFIG_BYTES;
use crate::cli_support::{
    is_symlink_or_junction, lexical_abspath, normalize_lexically,
};
use crate::config::env::{Env, process_cwd, read_unnamed};
use crate::config_schema::NormalizedPerLineIgnore;
use crate::directives::PerLineRuleApply;
use crate::discover::VCS_DIRECTORIES;
use crate::fix::file_identity;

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

/// `path` when it lies inside `root` and no symlink, junction or version control folder
/// is on the way to it.
pub(super) fn contained(root: &Path, path: &Path) -> Option<PathBuf> {
    let target = lexical_abspath(path);
    let (mut current, rest) = [Some(lexical_abspath(root)), root.canonicalize().ok()]
        .into_iter()
        .flatten()
        .find_map(|root| {
            let rest = target.strip_prefix(&root).ok()?;
            Some((root, rest))
        })?;
    // Resolves links without opening the file, which would wait on a pipe.
    let identity = |path: &Path| file_identity(&path.canonicalize().ok()?);
    for part in rest.components() {
        let next = current.join(part);
        let next_identity = identity(&next);
        // The file identity catches other spellings of the folder, such as `GIT~1`.
        if std::fs::symlink_metadata(&next)
            .is_ok_and(|metadata| is_symlink_or_junction(&metadata))
            || VCS_DIRECTORIES.iter().any(|vcs| {
                part.as_os_str().eq_ignore_ascii_case(vcs)
                    || next_identity.is_some()
                        && identity(&current.join(vcs)) == next_identity
            })
        {
            return None;
        }
        current = next;
    }
    Some(current)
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
        validate_glob(pattern).map_err(|err| {
            let (_, pattern) = split_negation(pattern);
            format!(
                "invalid config: per-file-ignores pattern '{pattern}' is invalid: {err}"
            )
        })?;
        let glob = PathGlob::new(pattern, base_dir, case_insensitive);
        Ok(Self { glob, rules })
    }
}

/// Short enough that a valid glob always compiles, and longer than a path needs.
const MAX_GLOB_BYTES: usize = 16 * 1024;

/// Checks a glob as [`PathGlob::new`] needs, ignoring a leading `!`.
pub(crate) fn validate_glob(pattern: &str) -> Result<(), String> {
    let (_, glob) = split_negation(pattern);
    if glob.len() > MAX_GLOB_BYTES {
        return Err(format!("longer than the {MAX_GLOB_BYTES} byte limit"));
    }
    Glob::new(glob).map_err(|err| err.to_string())?;
    // Resolving `{a/../b}` drops its opening brace, whatever the anchor.
    Glob::new(&absolute_glob_pattern(glob, Path::new("")))
        .map(drop)
        .map_err(|err| format!("resolved as a path, {err}"))
}

/// The base folder of a config that serves files in every folder, each file being directly
/// in its own base folder. No file system allows a name this long.
pub(crate) const ANY_FOLDER: &str = match std::str::from_utf8(&[b'_'; 256]) {
    Ok(name) => name,
    Err(_) => unreachable!(),
};

/// Whether a path glob selects the same files of a folder whatever the folder is.
pub(super) fn fits_any_folder(pattern: &str) -> bool {
    let (_, pattern) = split_negation(pattern);
    Path::new(pattern).is_absolute()
        || absolute_glob_pattern(pattern, Path::new(ANY_FOLDER)).contains(ANY_FOLDER)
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
    /// The folder to match a file in instead of its own.
    any_folder: Option<PathBuf>,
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

    /// Takes a pattern [`validate_glob`] accepts. `base_dir` resolves against the cwd, as
    /// walked and CLI paths do.
    pub(crate) fn new(pattern: &str, base_dir: &Path, case_insensitive: bool) -> Self {
        let (negated, pattern) = split_negation(pattern);
        let basename = GlobBuilder::new(pattern)
            .case_insensitive(case_insensitive)
            .build()
            .expect("the glob is validated")
            .compile_matcher();
        let cwd = lexical_abspath(Path::new("."));
        let anchor = normalize_lexically(&cwd.join(base_dir));
        let absolute = GlobBuilder::new(&absolute_glob_pattern(pattern, &anchor))
            .case_insensitive(case_insensitive)
            .build()
            .expect("the resolved glob is validated")
            .compile_matcher();
        Self {
            basename: Compiled(basename),
            absolute: Compiled(absolute),
            negated,
            cwd,
            any_folder: (anchor.ends_with(ANY_FOLDER)
                && !Path::new(pattern).is_absolute())
            .then_some(anchor),
        }
    }

    pub(crate) fn matches(&self, path: &Path) -> bool {
        let matched = path.file_name().is_some_and(|file_name| {
            self.basename.is_match(Path::new(file_name))
                || self.absolute.is_match(self.any_folder.as_ref().map_or_else(
                    || normalize_lexically(&self.cwd.join(path)),
                    |folder| folder.join(file_name),
                ))
        });
        matched != self.negated
    }
}

/// Split a leading `!` negation marker off a glob pattern, returning `(negated, rest)`.
fn split_negation(pattern: &str) -> (bool, &str) {
    pattern
        .strip_prefix('!')
        .map_or((false, pattern), |rest| (true, rest))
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
    /// Infallible: `validate_per_line_ignores` already checked every regex and glob.
    fn new(
        entry: &NormalizedPerLineIgnore,
        base_dir: &Path,
        case_insensitive: bool,
    ) -> Self {
        let path_glob = entry
            .path
            .as_deref()
            .map(|pattern| PathGlob::new(pattern, base_dir, case_insensitive));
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
) -> Result<Option<Compiled<Gitignore>>, String> {
    if patterns.is_empty() {
        return Ok(None);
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
    match builder.build() {
        Ok(matcher) => Ok(Some(Compiled(matcher))),
        Err(err) => Err(format!(
            "invalid config: the file patterns do not compile: {err}"
        )),
    }
}

/// The pattern lines of one ignore file.
pub(super) struct IgnoreFile {
    path: PathBuf,
    pub(super) lines: Vec<String>,
}

/// `bytes_read` totals every ignore file of a config, since one may list a file often.
pub(super) fn read_ignore_files(
    sources: &[String],
    key: &str,
    envx: &dyn Env,
    base_dir: &Path,
    bytes_read: &mut usize,
) -> Result<Vec<IgnoreFile>, String> {
    let mut files = Vec::new();
    for source in sources {
        let path = base_dir.join(source);
        let data = read_unnamed(envx, &path)
            .map_err(|err| format!("failed to read {key} {}: {err}", path.display()))?;
        *bytes_read += data.len();
        if *bytes_read > MAX_CONFIG_BYTES {
            return Err(format!(
                "invalid config: {key} files total more than {MAX_CONFIG_BYTES} bytes"
            ));
        }
        let lines = (data.lines())
            .map(|line| line.trim_end_matches('\r'))
            .filter(|line| compiled_ignore_line(line))
            .map(str::to_owned)
            .collect();
        files.push(IgnoreFile { path, lines });
    }
    Ok(files)
}

/// The lines a gitignore matcher compiles, which skips blanks and comments.
pub(super) fn compiled_ignore_lines(lines: &[String]) -> impl Iterator<Item = &str> {
    (lines.iter().map(String::as_str)).filter(|line| compiled_ignore_line(line))
}

fn compiled_ignore_line(line: &str) -> bool {
    !line.trim().is_empty() && !line.starts_with('#')
}

pub(super) fn build_ignore_matcher(
    patterns: &[String],
    files: &[IgnoreFile],
    from_file_key: &str,
    base_dir: &Path,
    case_insensitive: bool,
) -> Result<Option<Compiled<Gitignore>>, String> {
    if patterns.is_empty() && files.iter().all(|file| file.lines.is_empty()) {
        return Ok(None);
    }

    let mut builder =
        GitignoreBuilder::new(lexical_abspath(&process_cwd().join(base_dir)));
    builder
        .case_insensitive(case_insensitive)
        .expect("setting case sensitivity is infallible");
    builder.allow_unclosed_class(false);

    for pat in patterns {
        let normalized = pat.trim_end_matches(['\r']);
        if let Err(err) = builder.add_line(None, normalized) {
            return Err(format!(
                "invalid config: ignore pattern '{normalized}' is invalid: {err}"
            ));
        }
    }
    for file in files {
        for line in &file.lines {
            if let Err(err) = builder.add_line(Some(file.path.clone()), line) {
                return Err(format!(
                    "invalid config: {from_file_key} pattern in {} is invalid: {err}",
                    file.path.display()
                ));
            }
        }
    }

    match builder.build() {
        Ok(matcher) => Ok(Some(Compiled(matcher))),
        Err(err) => Err(format!(
            "invalid config: the ignore patterns do not compile: {err}"
        )),
    }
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
