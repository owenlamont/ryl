use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::num::{NonZeroU8, NonZeroU16};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock};

use crate::cli_support::lexical_abspath;
use crate::directives::PerLineRuleApply;
use crate::rules::key_ordering::{self, KeyOrder};
use crate::rules::sequence_ordering::{self, SequenceOrder};
use crate::yaml_dom::{ScalarOwned, YamlOwned};
use globset::{GlobBuilder, GlobMatcher, escape as glob_escape};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use regex::Regex;

use crate::config_schema::{
    DeprecatedKey, DeprecatedKeyUse, FixableRuleSelector as TomlFixableRuleSelector,
    LEGACY_YAML_SOURCES, LegacyYamlSource, NormalizedConfig, NormalizedFixConfig,
    NormalizedMarkdown, NormalizedPerLineIgnore, OutputTable, TomlConfig, format_keys,
    normalize_toml_config, normalized_config_to_toml_value, parse_toml_config_str,
    validate_toml_config, yaml_rule_filter_patterns, yaml_rule_level,
};
use crate::decoder;
use crate::format::FormatSettings;

pub mod init;
pub(crate) mod legacy_yaml;
mod resolved;

pub use crate::config_schema::{
    FixRuleName as FixRule, RuleLevel, SourceVersion, TargetVersion, UnsafeFixConfig,
};

#[doc(hidden)]
/// # Panics
/// Panics if `value` is a recognized rule selector.
#[must_use]
pub fn unknown_rule_error(value: &str) -> String {
    use clap::builder::{PossibleValuesParser, TypedValueParser};
    use clap::error::{ContextKind, ContextValue};

    let message = format!("no such rule: \"{value}\"");
    let parser = PossibleValuesParser::new(crate::rules::ALL_RULE_IDS);
    let error = parser
        .parse_ref(&clap::Command::new("ryl"), None, value.as_ref())
        .expect_err("rule name was already rejected");
    if let Some(ContextValue::String(suggestion)) =
        error.get(ContextKind::SuggestedValue)
    {
        format!("{message}; did you mean '{suggestion}'?")
    } else {
        message
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Yaml,
    Markdown,
}

pub trait Env {
    fn local_schema_dependencies(
        &self,
    ) -> Option<std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<PathBuf>>>>
    {
        None
    }
    fn schema_policy(
        &self,
    ) -> Option<std::sync::Arc<dyn crate::rules::schema::net::Policy>> {
        None
    }
    fn session_schema_origins(&self) -> Vec<String> {
        Vec::new()
    }
    fn schema_dependencies(&self) -> Option<crate::rules::schema::net::Dependencies> {
        None
    }
    fn remote_schemas(&self) -> bool {
        true
    }
    fn prepare_lint_schemas(&self) -> bool {
        true
    }
    fn case_insensitive_paths(&self) -> bool {
        CASE_INSENSITIVE_PATHS
    }
    fn current_dir(&self) -> PathBuf {
        process_cwd().to_path_buf()
    }
    fn config_dir(&self) -> Option<PathBuf> {
        env::var("XDG_CONFIG_HOME")
            .ok()
            .map(PathBuf::from)
            .or_else(dirs_next::config_dir)
    }
    fn home_dir(&self) -> Option<PathBuf> {
        dirs_next::home_dir()
    }
    /// # Errors
    /// Returns an error string when the file cannot be read.
    fn read_to_string(&self, p: &Path) -> Result<String, String> {
        let bytes = fs::read(p).map_err(|err| {
            format!("failed to read config file {}: {err}", p.display())
        })?;
        decoder::decode_bytes(&bytes)
            .map_err(|err| format!("failed to read config file {}: {err}", p.display()))
    }
    fn path_exists(&self, p: &Path) -> bool {
        p.exists()
    }
    fn env_var(&self, key: &str) -> Option<String> {
        env::var(key).ok()
    }
}

/// Read once: ryl never changes directory, and matching runs once per file.
fn process_cwd() -> &'static Path {
    static CWD: OnceLock<PathBuf> = OnceLock::new();
    CWD.get_or_init(|| env::current_dir().unwrap_or_default())
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemEnv;

#[derive(Debug, Default, Clone, Copy)]
pub struct FormatEnv;

pub struct ServerEnv;

impl Env for ServerEnv {
    fn remote_schemas(&self) -> bool {
        false
    }
}

impl Env for FormatEnv {
    fn prepare_lint_schemas(&self) -> bool {
        false
    }
}

pub(crate) const CASE_INSENSITIVE_PATHS: bool = cfg!(any(windows, target_os = "macos"));

#[derive(Debug, Clone, Copy)]
enum PathCase {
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
    fn is_insensitive(self) -> bool {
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

impl Env for SystemEnv {}

struct ClosureEnv<'a> {
    get: &'a dyn Fn(&str) -> Option<String>,
}

impl Env for ClosureEnv<'_> {
    fn config_dir(&self) -> Option<PathBuf> {
        // Resolve purely from the injected XDG_CONFIG_HOME so this test env stays hermetic
        // and never reads the real config dir (SystemEnv adds the platform-native fallback).
        (self.get)("XDG_CONFIG_HOME").map(PathBuf::from)
    }

    fn home_dir(&self) -> Option<PathBuf> {
        (self.get)("HOME")
            .or_else(|| (self.get)("USERPROFILE"))
            .map(PathBuf::from)
            .or_else(|| SystemEnv.home_dir())
    }

    fn env_var(&self, key: &str) -> Option<String> {
        (self.get)(key)
    }
}

#[derive(Debug, Clone)]
pub struct YamlLintConfig {
    cache_dir: Option<PathBuf>,
    path_case: PathCase,
    ignore_patterns: Vec<String>,
    ignore_from_files: Vec<String>,
    ignore_from_file_key: &'static str,
    #[allow(clippy::struct_field_names)]
    ignore_matcher: Option<Compiled<Gitignore>>,
    cli_exclude_root: Option<PathBuf>,
    per_file_ignores: BTreeMap<String, Vec<String>>,
    per_file_ignore_matchers: Vec<PerFileIgnore>,
    /// Kept alongside the compiled matchers so the config can serialize back to TOML for
    /// `--migrate-configs`.
    per_line_ignores: Vec<NormalizedPerLineIgnore>,
    per_line_ignore_matchers: Vec<PerLineIgnoreMatcher>,
    key_orders: FileOrders<KeyOrder>,
    sequence_orders: FileOrders<SequenceOrder>,
    prose: Vec<std::sync::Arc<crate::format::expression::Preference>>,
    rule_names: Vec<String>,
    rules: std::collections::BTreeMap<String, RuleConfig>,
    yaml_file_patterns: Vec<String>,
    yaml_matcher: Option<Compiled<Gitignore>>,
    markdown_file_patterns: Vec<String>,
    markdown_matcher: Option<Compiled<Gitignore>>,
    /// Set when `--markdown` injected the default globs; lets markdown win over yaml for an
    /// overlapping file instead of hard-erroring, so the flag can't break a run whose yaml
    /// globs happen to match `.md`.
    markdown_from_flag: bool,
    lint_markdown_front_matter: bool,
    lint_markdown_fenced_blocks: bool,
    output: Option<OutputTable>,
    strict: Option<bool>,
    format: FormatSettings,
    source: Option<PathBuf>,
    line_length: Option<NonZeroU16>,
    indent_width: Option<NonZeroU8>,
    target_version: Option<TargetVersion>,
    unsafe_fix: UnsafeFixConfig,
    locale: Option<String>,
    fix: FixConfig,
    deprecated_keys: Vec<DeprecatedKeyUse>,
    rules_from_all: Vec<&'static str>,
    resolved: resolved::Resolved,
}

const DEFAULT_YAML_FILE_PATTERNS: [&str; 3] = ["*.yaml", "*.yml", ".yamllint"];
const DEFAULT_MARKDOWN_FILE_PATTERNS: [&str; 5] =
    ["*.md", "*.markdown", "*.mdx", "*.qmd", "*.Rmd"];

/// A rule's `orders` entries, each with its `files` globs; none match every file.
type FileOrders<T> = Vec<(Vec<PathGlob>, T)>;

fn orders_for<T: Clone>(orders: &FileOrders<T>, path: &Path) -> Vec<T> {
    orders
        .iter()
        .filter(|(files, _)| PathGlob::selects(files, path))
        .map(|(_, order)| order.clone())
        .collect()
}

#[derive(Debug, Clone, Default)]
struct RuleFilter {
    patterns: Vec<String>,
    from_files: Vec<String>,
    matcher: Option<Compiled<Gitignore>>,
}

/// A compiled matcher whose `Debug` omits the regex engine's match-time caches, because
/// the result cache keys on the config's `Debug`; sibling fields hold its source patterns.
#[derive(Clone)]
struct Compiled<T>(T);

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
struct RuleConfig {
    value: YamlOwned,
    filter: Option<RuleFilter>,
}

#[derive(Debug, Clone)]
struct PerFileIgnore {
    glob: PathGlob,
    rules: Vec<String>,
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
struct PerLineIgnoreMatcher {
    path_glob: Option<PathGlob>,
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

    fn path_matches(&self, path: &Path) -> bool {
        self.path_glob
            .as_ref()
            .is_none_or(|glob| glob.matches(path))
    }

    fn as_apply(&self) -> PerLineRuleApply<'_> {
        PerLineRuleApply {
            regex: self.regex.as_ref(),
            rules: self.rules.as_deref(),
        }
    }
}

fn build_per_line_ignores(
    entries: &[NormalizedPerLineIgnore],
    base_dir: &Path,
    case_insensitive: bool,
) -> Vec<PerLineIgnoreMatcher> {
    entries
        .iter()
        .map(|entry| PerLineIgnoreMatcher::new(entry, base_dir, case_insensitive))
        .collect()
}

impl RuleConfig {
    fn new(value: YamlOwned) -> Self {
        Self {
            filter: rule_filter_from_node(&value),
            value,
        }
    }

    fn merge(&mut self, value: &YamlOwned) {
        deep_merge_yaml_owned(&mut self.value, value);
        self.filter = rule_filter_from_node(&self.value);
    }

    fn level(&self) -> Option<RuleLevel> {
        yaml_rule_level(&self.value)
    }

    fn option(&self, option: &str) -> Option<&YamlOwned> {
        self.value.as_mapping_get(option)
    }

    fn build_filter(&mut self, envx: &dyn Env, base_dir: &Path) -> Result<(), String> {
        let Some(filter) = &mut self.filter else {
            return Ok(());
        };
        build_rule_filter(filter, envx, base_dir)
    }

    fn is_ignored(&self, path: &Path, base_dir: &Path, case_insensitive: bool) -> bool {
        self.filter
            .as_ref()
            .and_then(|filter| filter.matcher.as_ref())
            .is_some_and(|matcher| {
                path_matches_ignore(matcher, path, base_dir, case_insensitive)
            })
    }
}

fn rule_filter_from_node(node: &YamlOwned) -> Option<RuleFilter> {
    yaml_rule_filter_patterns(node).map(|(patterns, from_files)| RuleFilter {
        patterns,
        from_files,
        matcher: None,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixConfig {
    fixable: Vec<FixRuleSelector>,
    unfixable: Vec<FixRule>,
}

impl FixRule {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "braces" => Some(Self::Braces),
            "brackets" => Some(Self::Brackets),
            "colons" => Some(Self::Colons),
            "commas" => Some(Self::Commas),
            "comments" => Some(Self::Comments),
            "comments-indentation" => Some(Self::CommentsIndentation),
            "document-end" => Some(Self::DocumentEnd),
            "document-start" => Some(Self::DocumentStart),
            "empty-lines" => Some(Self::EmptyLines),
            "hyphens" => Some(Self::Hyphens),
            "key-ordering" => Some(Self::KeyOrdering),
            "new-line-at-end-of-file" => Some(Self::NewLineAtEndOfFile),
            "new-lines" => Some(Self::NewLines),
            "octal-values" => Some(Self::OctalValues),
            "quoted-strings" => Some(Self::QuotedStrings),
            "schema-dependent-values" => Some(Self::SchemaDependentValues),
            "trailing-spaces" => Some(Self::TrailingSpaces),
            "sequence-ordering" => Some(Self::SequenceOrdering),
            "truthy" => Some(Self::Truthy),
            "yaml-directive" => Some(Self::YamlDirective),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixRuleSelector {
    All,
    Rule(FixRule),
}

impl Default for FixConfig {
    fn default() -> Self {
        Self {
            fixable: vec![FixRuleSelector::All],
            unfixable: Vec::new(),
        }
    }
}

impl FixConfig {
    #[must_use]
    pub fn fixable(&self) -> &[FixRuleSelector] {
        &self.fixable
    }

    #[must_use]
    pub fn unfixable(&self) -> &[FixRule] {
        &self.unfixable
    }

    #[must_use]
    pub fn allows_rule(&self, rule: &str) -> bool {
        let Some(rule) = FixRule::parse(rule) else {
            return false;
        };
        if self.unfixable.contains(&rule) {
            return false;
        }

        self.fixable.iter().any(|entry| match entry {
            FixRuleSelector::All => true,
            FixRuleSelector::Rule(candidate) => *candidate == rule,
        })
    }

    #[must_use]
    fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

impl Default for YamlLintConfig {
    fn default() -> Self {
        Self {
            path_case: CASE_INSENSITIVE_PATHS.into(),
            ignore_patterns: Vec::new(),
            ignore_from_files: Vec::new(),
            ignore_from_file_key: "ignore-from-file",
            ignore_matcher: None,
            cli_exclude_root: None,
            per_file_ignores: BTreeMap::new(),
            per_file_ignore_matchers: Vec::new(),
            per_line_ignores: Vec::new(),
            per_line_ignore_matchers: Vec::new(),
            key_orders: Vec::new(),
            sequence_orders: Vec::new(),
            prose: Vec::new(),
            rule_names: Vec::new(),
            rules: std::collections::BTreeMap::new(),
            yaml_file_patterns: DEFAULT_YAML_FILE_PATTERNS
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            yaml_matcher: None,
            markdown_file_patterns: Vec::new(),
            markdown_matcher: None,
            markdown_from_flag: false,
            lint_markdown_front_matter: true,
            lint_markdown_fenced_blocks: true,
            output: None,
            strict: None,
            cache_dir: None,
            format: FormatSettings::default(),
            source: None,
            line_length: None,
            indent_width: None,
            target_version: None,
            unsafe_fix: UnsafeFixConfig::default(),
            locale: None,
            fix: FixConfig::default(),
            deprecated_keys: Vec::new(),
            rules_from_all: Vec::new(),
            resolved: resolved::Resolved::default(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Overrides {
    pub config_file: Option<PathBuf>,
    pub config_data: Option<String>,
}

impl YamlLintConfig {
    /// Parse standalone TOML config text without filesystem access (like
    /// [`Self::from_yaml_str`]). Does not run [`Self::finalize`], so path-based matchers
    /// are not built here; the lint-ready config comes from `discover_config`.
    ///
    /// # Errors
    /// Returns an error when the TOML is empty or cannot be parsed into a valid config.
    ///
    /// # Panics
    /// Cannot panic in practice: the `None` result is reserved for an absent `[tool.ryl]`
    /// table, which standalone parsing (`pyproject = false`) never produces.
    pub fn from_toml_str(s: &str) -> Result<Self, String> {
        Self::from_toml_str_with_env(s, None, None, false)
            .map(|config| config.expect("standalone TOML config is never absent"))
    }

    #[must_use]
    pub fn ignore_patterns(&self) -> &[String] {
        &self.ignore_patterns
    }

    /// Drop `ignore-from-file` so the serialized config emits the patterns `finalize`
    /// already resolved into `ignore`. User-global migration needs this so the converted
    /// config stays self-contained after it moves to ryl's config dir (the original
    /// relative path would otherwise dangle). Call only after `finalize`.
    pub fn inline_resolved_ignore_from_file(&mut self) {
        self.resolved.reset_rule_facts();
        self.ignore_from_files.clear();
    }

    /// The first relative `ignore-from-file`, top-level or rule-level, read before
    /// `finalize` resolves it.
    pub(crate) fn relative_ignore_from_file(&self) -> Option<String> {
        let rule_files = self
            .rules
            .values()
            .filter_map(|rule| yaml_rule_filter_patterns(&rule.value))
            .flat_map(|(_, files)| files);
        self.ignore_from_files
            .iter()
            .cloned()
            .chain(rule_files)
            .find(|path| !Path::new(path).is_absolute())
    }

    /// Whether any rule sets a *relative* rule-level `ignore-from-file`. User-global
    /// migration refuses these: the rule config is serialized verbatim, so a relative path
    /// cannot be relocated to ryl's config dir without rewriting it (an absolute path is
    /// left as-is). Call only after `finalize`, which populates rule filters.
    #[must_use]
    pub fn has_relative_rule_level_ignore_from_file(&self) -> bool {
        self.rules
            .values()
            .filter_map(|rule| rule.filter.as_ref())
            .flat_map(|filter| filter.from_files.iter())
            .any(|path| !Path::new(path).is_absolute())
    }

    #[must_use]
    pub fn rule_names(&self) -> &[String] {
        &self.rule_names
    }

    /// Whether the config enables at least one rule (one with a severity level). A config
    /// that enables none would lint nothing; the lint CLI rejects that, config resolution
    /// (e.g. for migration) does not.
    #[must_use]
    pub fn enables_any_rule(&self) -> bool {
        self.rules.values().any(|rule| rule.level().is_some())
    }

    /// `rule`'s options from `resolve`, computed once per config and again after any
    /// mutation.
    pub(crate) fn resolved<C: std::any::Any + Send + Sync>(
        &self,
        rule: &str,
        resolve: fn(&Self) -> C,
    ) -> &C {
        self.resolved.rule(rule, || resolve(self))
    }

    #[must_use]
    pub fn rule_level(&self, rule: &str) -> Option<RuleLevel> {
        self.rules.get(rule)?.level()
    }

    #[must_use]
    pub fn rule_option_str(&self, rule: &str, option: &str) -> Option<&str> {
        self.rule_option(rule, option).and_then(YamlOwned::as_str)
    }

    #[must_use]
    pub fn rule_option(&self, rule: &str, option: &str) -> Option<&YamlOwned> {
        self.rules.get(rule)?.option(option)
    }

    #[must_use]
    pub fn rule_option_bool(&self, rule: &str, option: &str, default: bool) -> bool {
        self.rule_option(rule, option)
            .and_then(YamlOwned::as_bool)
            .unwrap_or(default)
    }

    #[must_use]
    pub fn rule_option_int(&self, rule: &str, option: &str, default: i64) -> i64 {
        self.rule_option(rule, option)
            .and_then(YamlOwned::as_integer)
            .unwrap_or(default)
    }

    #[must_use]
    pub fn locale(&self) -> Option<&str> {
        self.locale.as_deref()
    }

    #[must_use]
    pub const fn fix(&self) -> &FixConfig {
        &self.fix
    }

    fn build_file_kind_matchers(&mut self, base_dir: &Path) {
        self.yaml_matcher = build_glob_matcher(
            base_dir,
            &self.yaml_file_patterns,
            self.path_case.is_insensitive(),
        );
        self.markdown_matcher = build_glob_matcher(
            base_dir,
            &self.markdown_file_patterns,
            self.path_case.is_insensitive(),
        );
    }

    /// Matches `path` relative to the exclusions' root.
    #[must_use]
    pub fn is_file_ignored(&self, path: &Path, base_dir: &Path) -> bool {
        self.ignore_matcher.as_ref().is_some_and(|matcher| {
            path_matches_ignore(
                matcher,
                path,
                self.cli_exclude_root.as_deref().unwrap_or(base_dir),
                self.path_case.is_insensitive(),
            )
        })
    }

    /// Disable filename-based rule ignores so every enabled rule runs. Use when linting
    /// content with no real path (e.g. stdin without `--stdin-filename`), so the ignore
    /// patterns cannot accidentally match the synthetic label.
    pub fn disable_path_based_rule_ignores(&mut self) {
        self.resolved.reset_rule_facts();
        self.per_file_ignore_matchers.clear();
        self.key_orders.clear();
        self.sequence_orders.retain(|(files, _)| files.is_empty());
        if let Some(prepared) = &mut self.resolved.schema {
            std::sync::Arc::make_mut(prepared)
                .associations
                .retain(|entry| entry.files.is_empty());
        }
        // A per-line entry with a path constraint can't match a synthetic label, so
        // drop it; pure-regex entries are content-based and still apply to stdin.
        self.per_line_ignore_matchers
            .retain(|matcher| matcher.path_glob.is_none());
        for rule in self.rules.values_mut() {
            if let Some(filter) = rule.filter.as_mut() {
                filter.matcher = None;
            }
        }
    }

    #[must_use]
    pub fn is_rule_ignored(&self, rule: &str, path: &Path, base_dir: &Path) -> bool {
        if !self.resolved.has_path_ignores(|| {
            !self.per_file_ignore_matchers.is_empty()
                || self.rules.values().any(|config| {
                    config
                        .filter
                        .as_ref()
                        .is_some_and(|filter| filter.matcher.is_some())
                })
        }) {
            return false;
        }
        self.rules.get(rule).is_some_and(|config| {
            config.is_ignored(path, base_dir, self.path_case.is_insensitive())
        }) || self
            .per_file_ignore_matchers
            .iter()
            .filter(|entry| entry.glob.matches(path))
            .any(|entry| {
                entry
                    .rules
                    .iter()
                    .any(|candidate| candidate == rule || candidate == "ALL")
            })
    }

    /// `key-ordering`'s `orders` entries whose `files` match `path`, in config order.
    #[must_use]
    pub(crate) fn key_orders_for(&self, path: &Path) -> Vec<KeyOrder> {
        orders_for(&self.key_orders, path)
    }

    /// `sequence-ordering`'s `orders` entries that apply to `path`, in config order.
    #[must_use]
    pub(crate) fn sequence_orders_for(&self, path: &Path) -> Vec<SequenceOrder> {
        orders_for(&self.sequence_orders, path)
    }

    pub(crate) fn prose_for(
        &self,
        path: &Path,
    ) -> Vec<std::sync::Arc<crate::format::expression::Preference>> {
        self.prose
            .iter()
            .filter(|entry| entry.matches_file(path))
            .cloned()
            .collect()
    }

    pub(crate) fn schema_for(
        &self,
        path: &Path,
    ) -> Option<&crate::rules::schema::Association> {
        self.resolved
            .schema
            .as_ref()?
            .associations
            .iter()
            .find(|entry| entry.matches(path))
    }

    #[doc(hidden)]
    pub fn schema_directives(&self) -> bool {
        self.rule_level("schema").is_some()
            && self
                .rule_option("schema", "directives")
                .and_then(YamlOwned::as_bool)
                == Some(true)
    }

    pub(crate) fn schema_directive_for(
        &self,
        value: &str,
    ) -> Option<&crate::rules::schema::Association> {
        self.resolved.schema.as_ref()?.directives.get(value)
    }

    pub(crate) fn schema_request(
        &self,
    ) -> Option<&crate::rules::schema::directives::Request> {
        self.resolved.schema_request.as_deref()
    }

    pub(crate) fn schema_directives_for(
        &self,
        path: Option<&Path>,
        base: &Path,
    ) -> bool {
        self.schema_directives()
            && !path.is_some_and(|path| self.is_rule_ignored("schema", path, base))
    }

    #[cfg(feature = "lsp")]
    pub(crate) fn identify_schema_document(
        &mut self,
        owner: &Path,
        revision: Option<i64>,
        text: &str,
    ) {
        let request = self
            .resolved
            .schema_request
            .as_mut()
            .expect("directive request initialized before identification");
        let request = Arc::make_mut(request);
        owner.clone_into(&mut request.owner);
        request.revision = revision.map(|version| {
            crate::rules::schema::directives::Revision::new(version, text)
        });
    }

    #[cfg(feature = "lsp")]
    pub(crate) fn schema_usage(&self) -> (usize, usize) {
        self.resolved
            .schema
            .as_ref()
            .map_or((0, 0), |schema| (schema.bytes, schema.resources))
    }

    #[doc(hidden)]
    pub fn document_schemas(
        &self,
        text: &str,
        path: Option<&Path>,
        base: &Path,
        kind: SourceKind,
        env: &dyn Env,
    ) -> Result<Cow<'_, Self>, crate::rules::schema::PreparationError> {
        if !self.schema_directives_for(path, base) {
            return Ok(Cow::Borrowed(self));
        }
        let mut prepared = self.clone();
        prepared
            .prepare_document_schemas(text, path, base, kind, env)
            .map_err(|mut error| {
                let label = path.map_or_else(
                    || "<stdin>".to_owned(),
                    |path| path.display().to_string(),
                );
                error.message = format!(
                    "{label}:{}:{}: {}",
                    error.line, error.column, error.message
                );
                error
            })?;
        Ok(Cow::Owned(prepared))
    }

    pub(crate) fn prepare_document_schemas(
        &mut self,
        text: &str,
        path: Option<&Path>,
        base: &Path,
        kind: SourceKind,
        env: &dyn Env,
    ) -> Result<(), crate::rules::schema::PreparationError> {
        self.resolved.schema_request = Some(Arc::new(
            crate::rules::schema::directives::request(text, path, self, kind),
        ));
        self.prepare_schemas(base, env)
    }

    /// The `per-line-ignores` entries applying to `path`, as virtual-disable-line applies
    /// for the directives builder.
    #[must_use]
    pub(crate) fn per_line_applies(&self, path: &Path) -> Vec<PerLineRuleApply<'_>> {
        self.per_line_ignore_matchers
            .iter()
            .filter(|matcher| matcher.path_matches(path))
            .map(PerLineIgnoreMatcher::as_apply)
            .collect()
    }

    #[must_use]
    pub fn is_yaml_candidate(&self, path: &Path, base_dir: &Path) -> bool {
        if let Some(matcher) = &self.yaml_matcher {
            let rel = relative_to_base(path, base_dir, self.path_case.is_insensitive());
            let matched = matcher.matched_path_or_any_parents(&rel, path.is_dir());
            return matched.is_ignore();
        }
        crate::discover::is_yaml_path(path)
    }

    /// Whether `path` is a markdown file to scan for embedded YAML. Always false when
    /// markdown linting is disabled (no `[files].markdown`).
    #[must_use]
    pub fn is_markdown_candidate(&self, path: &Path, base_dir: &Path) -> bool {
        let Some(matcher) = &self.markdown_matcher else {
            return false;
        };
        let rel = relative_to_base(path, base_dir, self.path_case.is_insensitive());
        matcher
            .matched_path_or_any_parents(&rel, path.is_dir())
            .is_ignore()
    }

    /// Resolve which source kind `path` should be linted as, per the `[files]` globs.
    /// `Ok(None)` when no kind matches.
    ///
    /// # Errors
    /// Returns `Err` if `path` matches both the `yaml` and `markdown` globs.
    pub fn source_kind(
        &self,
        path: &Path,
        base_dir: &Path,
    ) -> Result<Option<SourceKind>, String> {
        match (
            self.is_yaml_candidate(path, base_dir),
            self.is_markdown_candidate(path, base_dir),
        ) {
            // `--markdown` injected the markdown globs, so honour the explicit
            // request: treat an overlapping file as markdown rather than aborting.
            (true, true) if self.markdown_from_flag => Ok(Some(SourceKind::Markdown)),
            (true, true) => Err(format!(
                "{}: matches both `yaml` and `markdown` in [files]; a file may \
                 belong to only one source kind",
                path.display()
            )),
            (true, false) => Ok(Some(SourceKind::Yaml)),
            (false, true) => Ok(Some(SourceKind::Markdown)),
            (false, false) => Ok(None),
        }
    }

    /// Enable markdown linting with default globs when none are configured. Backs the
    /// `--markdown` flag. A no-op when `[files].markdown` already lists globs.
    pub fn enable_default_markdown(&mut self, base_dir: &Path) {
        self.resolved.reset_rule_facts();
        if self.markdown_file_patterns.is_empty() {
            self.markdown_file_patterns = DEFAULT_MARKDOWN_FILE_PATTERNS
                .iter()
                .map(|pattern| (*pattern).to_string())
                .collect();
            self.markdown_matcher = build_glob_matcher(
                base_dir,
                &self.markdown_file_patterns,
                self.path_case.is_insensitive(),
            );
            self.markdown_from_flag = true;
        }
    }

    /// Drops a rule that only `ALL` enabled (listed in `from_all`) where it cannot run:
    /// `sequence-ordering` without `orders`, and, with a warning, a `yaml-directive`
    /// requiring directives beside `document-start`'s `present = false`.
    ///
    /// # Errors
    /// Returns an error when the config or CLI named such a rule.
    pub fn resolve_rule_conflicts(
        &mut self,
        from_all: &[&str],
    ) -> Result<Option<String>, String> {
        use crate::rules::{document_start, yaml_directive};
        if self.rule_level(sequence_ordering::ID).is_some()
            && self
                .rule_option(sequence_ordering::ID, "orders")
                .and_then(YamlOwned::as_sequence)
                .is_none_or(std::vec::Vec::is_empty)
        {
            if !from_all.contains(&sequence_ordering::ID) {
                return Err(
                    "invalid config: sequence-ordering needs at least one `orders` entry \
                     naming the arrays to sort"
                        .to_string(),
                );
            }
            self.disable_rules(&[sequence_ordering::ID]);
        }
        if self.rule_level(yaml_directive::ID).is_none()
            || self.rule_level(document_start::ID).is_none()
            || document_start::Config::resolve(self).requires_marker()
            || !yaml_directive::Config::resolve(self).requires_directive()
        {
            return Ok(None);
        }
        if !from_all.contains(&yaml_directive::ID) {
            return Err(
                "invalid config: yaml-directive needs the document start \"---\" \
                 that document-start forbids with present: false"
                    .to_string(),
            );
        }
        self.disable_rules(&[yaml_directive::ID]);
        Ok(Some(format!(
            "warning: `{}` and `{}` with `present = false` are incompatible. \
             Ignoring `{}`.",
            yaml_directive::ID,
            document_start::ID,
            yaml_directive::ID,
        )))
    }

    /// Backs `--enable`: run exactly `selected`, keeping the options of any already enabled.
    pub fn restrict_rules(&mut self, selected: &[&str]) {
        self.resolved.reset_rule_facts();
        self.rules
            .retain(|name, _| selected.contains(&name.as_str()));
        self.rule_names
            .retain(|name| selected.contains(&name.as_str()));
        for rule in selected {
            if self.rule_level(rule).is_none() {
                self.rules.insert(
                    (*rule).to_owned(),
                    RuleConfig::new(YamlOwned::Value(ScalarOwned::String(
                        "enable".into(),
                    ))),
                );
                if !self.rule_names.iter().any(|name| name == rule) {
                    self.rule_names.push((*rule).to_owned());
                }
            }
        }
    }

    pub fn disable_rules(&mut self, disabled: &[&str]) {
        self.resolved.reset_rule_facts();
        self.rules
            .retain(|name, _| !disabled.contains(&name.as_str()));
        self.rule_names
            .retain(|name| !disabled.contains(&name.as_str()));
    }

    /// # Errors
    /// Returns an error for an invalid exclusion glob.
    pub fn replace_exclude(&mut self, patterns: &[String]) -> Result<(), String> {
        self.resolved.reset_rule_facts();
        let (matcher, _) = build_ignore_matcher(
            patterns,
            &[],
            "exclude-from-file",
            &SystemEnv,
            process_cwd(),
        )?;
        self.ignore_patterns = patterns.to_vec();
        self.ignore_from_files.clear();
        self.ignore_matcher = matcher;
        self.cli_exclude_root = Some(process_cwd().to_path_buf());
        Ok(())
    }

    #[must_use]
    pub fn markdown_front_matter(&self) -> bool {
        self.lint_markdown_front_matter
    }

    #[must_use]
    pub fn markdown_fenced_blocks(&self) -> bool {
        self.lint_markdown_fenced_blocks
    }

    /// The TOML `[output]` table, if the config declared one. The CLI resolves it into
    /// destinations; a CLI `--format` overrides it wholesale.
    #[must_use]
    pub fn output(&self) -> Option<&OutputTable> {
        self.output.as_ref()
    }

    #[must_use]
    pub fn strict(&self) -> bool {
        self.strict.unwrap_or(false)
    }

    #[must_use]
    pub fn cache_dir(&self) -> Option<&Path> {
        self.cache_dir.as_deref()
    }

    /// The resolved `[format]` settings (the defaults when the config declared none).
    #[must_use]
    pub fn format(&self) -> &FormatSettings {
        &self.format
    }

    /// The config file this was loaded from, if any.
    #[must_use]
    pub fn source(&self) -> Option<&Path> {
        self.source.as_deref()
    }

    #[must_use]
    pub const fn line_length(&self) -> Option<NonZeroU16> {
        self.line_length
    }

    #[must_use]
    pub const fn indent_width(&self) -> Option<NonZeroU8> {
        self.indent_width
    }

    #[must_use]
    pub fn target_version(&self) -> TargetVersion {
        self.target_version.unwrap_or_default()
    }

    #[must_use]
    pub fn source_version(&self) -> SourceVersion {
        self.unsafe_fix.source_version.unwrap_or_default()
    }

    /// Whether `--fix` applies `rule`'s unsafe fix: `lint.fixable` allows the rule, and
    /// `unsafe-fixes` is on or `lint.extend-safe-fixes` names it.
    #[must_use]
    pub fn applies_unsafe_fix(&self, rule: &str) -> bool {
        self.fix.allows_rule(rule)
            && (self.unsafe_fix.unsafe_fixes == Some(true)
                || self
                    .unsafe_fix
                    .extend_safe_fixes
                    .iter()
                    .any(|promoted| promoted.id() == rule))
    }

    /// Whether `ryl check` advertises unsafe fixes it did not apply; an explicit
    /// `unsafe-fixes = false` silences it, as in ruff.
    #[must_use]
    pub const fn hints_unsafe_fixes(&self) -> bool {
        self.unsafe_fix.unsafe_fixes.is_none()
    }

    /// Override `unsafe-fixes`, as `--unsafe-fixes` and `--no-unsafe-fixes` do.
    pub fn set_unsafe_fixes(&mut self, enabled: bool) {
        self.resolved.reset_rule_facts();
        self.unsafe_fix.unsafe_fixes = Some(enabled);
    }

    fn from_toml_str_with_env(
        s: &str,
        envx: Option<&dyn Env>,
        base_dir: Option<&Path>,
        pyproject: bool,
    ) -> Result<Option<Self>, String> {
        let Some(typed) = parse_toml_config_str(s, pyproject)? else {
            return Ok(None);
        };
        validate_toml_config(&typed)?;
        let _ = (envx, base_dir);
        let explicit = format_keys(s, pyproject);
        Ok(Some(Self::from_typed_toml_config_with_env(
            &typed, explicit,
        )))
    }

    fn from_typed_toml_config_with_env(
        config: &TomlConfig,
        explicit: BTreeSet<String>,
    ) -> Self {
        let normalized = normalize_toml_config(config);
        let mut cfg = Self {
            deprecated_keys: config.deprecated_keys(),
            ignore_from_file_key: if config.exclude_from_file.is_some() {
                "exclude-from-file"
            } else {
                "ignore-from-file"
            },
            format: FormatSettings::new(
                config.format.clone().unwrap_or_default(),
                explicit,
            ),
            ..Self::default()
        };
        cfg.apply_normalized_config(normalized);
        cfg
    }

    fn merge_from(&mut self, mut other: Self) {
        self.ignore_patterns.append(&mut other.ignore_patterns);
        self.ignore_from_files.append(&mut other.ignore_from_files);
        for (name, rule) in other.rules {
            self.merge_rule(&name, &rule.value);
        }
        if !other.yaml_file_patterns.is_empty() {
            self.yaml_file_patterns = other.yaml_file_patterns;
        }
        self.per_file_ignores = other.per_file_ignores;
        self.per_line_ignores = other.per_line_ignores;
        self.locale = self.locale.take().or(other.locale);
    }

    fn apply_normalized_config(&mut self, normalized: NormalizedConfig) {
        self.strict = normalized.strict.or(self.strict);
        if let Some(cache_dir) = &normalized.cache_dir {
            self.cache_dir = Some(PathBuf::from(cache_dir));
        }
        if let Some(ignore) = normalized.ignore_patterns {
            self.ignore_patterns.clear();
            self.ignore_from_files.clear();
            self.ignore_patterns = ignore;
        }

        if let Some(ignore_from_file) = normalized.ignore_from_files {
            self.ignore_patterns.clear();
            self.ignore_from_files = ignore_from_file;
        }

        if let Some(yaml_files) = normalized.yaml_file_patterns {
            self.yaml_file_patterns.clear();
            self.yaml_file_patterns = yaml_files;
        }

        if let Some(markdown_files) = normalized.markdown_file_patterns {
            self.markdown_file_patterns = markdown_files;
        }

        if let Some(markdown) = normalized.markdown {
            if let Some(front_matter) = markdown.front_matter {
                self.lint_markdown_front_matter = front_matter;
            }
            if let Some(fenced_blocks) = markdown.fenced_blocks {
                self.lint_markdown_fenced_blocks = fenced_blocks;
            }
        }

        // A child config's `[output]` replaces an `extends:` base's wholesale (last wins);
        // omitting it preserves the base, like the other top-level tables here.
        if normalized.output.is_some() {
            self.output = normalized.output;
        }

        if !normalized.per_file_ignores.is_empty() {
            self.per_file_ignores = normalized.per_file_ignores;
        }

        if !normalized.per_line_ignores.is_empty() {
            self.per_line_ignores = normalized.per_line_ignores;
        }

        if let Some(locale) = normalized.locale {
            self.locale = Some(locale);
        }

        self.line_length = normalized.line_length;
        self.indent_width = normalized.indent_width;
        self.target_version = normalized.target_version;
        self.unsafe_fix = normalized.unsafe_fix;

        if let Some(fix) = normalized.fix.as_ref() {
            self.fix = typed_fix_config(fix);
        }

        self.rules_from_all = normalized.rules_from_all;
        for (name, value) in &normalized.rules {
            self.merge_rule(name, value);
        }
    }

    /// Render the effective configuration as TOML.
    ///
    /// # Panics
    /// Panics if serializing a validated config as TOML fails unexpectedly.
    #[must_use]
    pub fn to_toml_string(&self) -> String {
        let normalized = normalized_config_from_runtime(self);
        toml::to_string_pretty(&normalized_config_to_toml_value(&normalized))
            .expect("serializing TOML Value should not fail")
    }

    #[doc(hidden)]
    pub fn needs_remote_preparation(&self) -> bool {
        self.resolved.needs_remote_preparation
    }

    pub(crate) fn prepare_schemas(
        &mut self,
        base: &Path,
        env: &dyn Env,
    ) -> Result<(), crate::rules::schema::PreparationError> {
        match crate::rules::schema::prepare(self, base, env)? {
            crate::rules::schema::Preparation::Ready(schema) => {
                self.resolved.schema = schema;
                self.resolved.needs_remote_preparation = false;
            }
            crate::rules::schema::Preparation::NeedsRemotePreparation => {
                self.resolved.needs_remote_preparation = true;
            }
        }
        Ok(())
    }

    /// The validated `orders` entries of `rule`, each with its compiled `files`.
    fn file_orders<T>(
        &self,
        rule: &str,
        base_dir: &Path,
        order: fn(&YamlOwned) -> T,
    ) -> FileOrders<T> {
        let entries = self
            .rule_option(rule, "orders")
            .and_then(YamlOwned::as_sequence);
        (entries.into_iter().flatten())
            .map(|entry| {
                let files = entry
                    .as_mapping_get("files")
                    .and_then(YamlOwned::as_sequence);
                let globs = (files.into_iter().flatten().filter_map(YamlOwned::as_str))
                    .map(|glob| {
                        PathGlob::new(glob, base_dir, self.path_case.is_insensitive())
                            .expect("validated `files` glob")
                    });
                (globs.collect(), order(entry))
            })
            .collect()
    }

    pub(crate) fn finalize(
        &mut self,
        envx: &dyn Env,
        base_dir: &Path,
    ) -> Result<Option<String>, String> {
        self.path_case = envx.case_insensitive_paths().into();
        // Reject unknown rule names (matching yamllint's "no such rule"): an unknown rule
        // is never dispatched by `lint_str`, so without this a typo lints nothing and a
        // config whose only entries are unknown slips past the "no rules enabled" guard.
        if let Some(unknown) = self
            .rule_names
            .iter()
            .find(|name| !crate::rules::ALL_RULE_IDS.contains(&name.as_str()))
        {
            return Err(format!("invalid config: {}", unknown_rule_error(unknown)));
        }
        let from_all = self.rules_from_all.clone();
        let notice = self.resolve_rule_conflicts(&from_all)?;

        let (matcher, extra_patterns) = build_ignore_matcher(
            &self.ignore_patterns,
            &self.ignore_from_files,
            self.ignore_from_file_key,
            envx,
            base_dir,
        )?;
        if !extra_patterns.is_empty() {
            self.ignore_patterns.extend(extra_patterns);
        }
        self.ignore_matcher = matcher;
        self.per_file_ignore_matchers = build_per_file_ignores(
            &self.per_file_ignores,
            base_dir,
            self.path_case.is_insensitive(),
        )?;
        self.per_line_ignore_matchers = build_per_line_ignores(
            &self.per_line_ignores,
            base_dir,
            self.path_case.is_insensitive(),
        );
        self.key_orders = self.file_orders(key_ordering::ID, base_dir, KeyOrder::new);
        self.sequence_orders =
            self.file_orders(sequence_ordering::ID, base_dir, SequenceOrder::new);

        self.build_file_kind_matchers(base_dir);
        self.prose = self
            .format
            .targets()
            .prose
            .iter()
            .map(|entry| {
                std::sync::Arc::new(crate::format::expression::Preference::new(
                    entry,
                    base_dir,
                    self.path_case.is_insensitive(),
                ))
            })
            .collect();

        if envx.prepare_lint_schemas() {
            self.prepare_schemas(base_dir, envx)
                .map_err(|error| error.to_string())?;
        }

        for rule in self.rules.values_mut() {
            rule.build_filter(envx, base_dir)?;
        }
        Ok(notice)
    }

    fn merge_rule(&mut self, name: &str, value: &YamlOwned) {
        if let Some(dst) = self.rules.get_mut(name) {
            dst.merge(value);
        } else {
            self.rules
                .insert(name.to_owned(), RuleConfig::new(value.clone()));
        }
        if !self.rule_names.iter().any(|entry| entry == name) {
            self.rule_names.push(name.to_owned());
        }
    }
}

fn build_rule_filter(
    filter: &mut RuleFilter,
    envx: &dyn Env,
    base_dir: &Path,
) -> Result<(), String> {
    let (matcher, extra_patterns) = build_ignore_matcher(
        &filter.patterns,
        &filter.from_files,
        "ignore-from-file",
        envx,
        base_dir,
    )?;
    if !extra_patterns.is_empty() {
        filter.patterns.extend(extra_patterns);
    }
    filter.matcher = matcher;
    Ok(())
}

fn build_glob_matcher(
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

fn build_ignore_matcher(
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

fn build_per_file_ignores(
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
fn relative_to_base<'a>(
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

fn path_matches_ignore(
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

fn deep_merge_yaml_owned(dst: &mut YamlOwned, src: &YamlOwned) {
    if let (Some(_), Some(src_map)) = (dst.as_mapping(), src.as_mapping()) {
        for (k, v) in src_map {
            let key = k
                .as_str()
                .expect("config parsing should reject non-string mapping keys");
            let merged = dst.as_mapping_get_mut(key).is_some_and(|dv| {
                deep_merge_yaml_owned(dv, v);
                true
            });
            if !merged {
                let map = dst.as_mapping_mut().expect("checked mapping above");
                map.insert(
                    YamlOwned::Value(ScalarOwned::String(key.to_owned())),
                    v.clone(),
                );
            }
        }
    } else {
        *dst = src.clone();
    }
}

fn typed_fix_config(fix: &NormalizedFixConfig) -> FixConfig {
    let fixable = fix
        .fixable
        .iter()
        .copied()
        .map(typed_fix_selector)
        .collect();
    let unfixable = fix.unfixable.clone();
    FixConfig { fixable, unfixable }
}

fn normalized_fix_config(fix: &FixConfig) -> Option<NormalizedFixConfig> {
    if fix.is_default() {
        return None;
    }

    Some(NormalizedFixConfig {
        fixable: fix
            .fixable
            .iter()
            .copied()
            .map(normalized_fix_selector)
            .collect(),
        unfixable: fix.unfixable.clone(),
    })
}

fn normalized_fix_selector(selector: FixRuleSelector) -> TomlFixableRuleSelector {
    match selector {
        FixRuleSelector::All => TomlFixableRuleSelector::All,
        FixRuleSelector::Rule(FixRule::Braces) => TomlFixableRuleSelector::Braces,
        FixRuleSelector::Rule(FixRule::Brackets) => TomlFixableRuleSelector::Brackets,
        FixRuleSelector::Rule(FixRule::Colons) => TomlFixableRuleSelector::Colons,
        FixRuleSelector::Rule(FixRule::Hyphens) => TomlFixableRuleSelector::Hyphens,
        FixRuleSelector::Rule(FixRule::Commas) => TomlFixableRuleSelector::Commas,
        FixRuleSelector::Rule(FixRule::Comments) => TomlFixableRuleSelector::Comments,
        FixRuleSelector::Rule(FixRule::CommentsIndentation) => {
            TomlFixableRuleSelector::CommentsIndentation
        }
        FixRuleSelector::Rule(FixRule::NewLineAtEndOfFile) => {
            TomlFixableRuleSelector::NewLineAtEndOfFile
        }
        FixRuleSelector::Rule(FixRule::DocumentEnd) => {
            TomlFixableRuleSelector::DocumentEnd
        }
        FixRuleSelector::Rule(FixRule::DocumentStart) => {
            TomlFixableRuleSelector::DocumentStart
        }
        FixRuleSelector::Rule(FixRule::EmptyLines) => {
            TomlFixableRuleSelector::EmptyLines
        }
        FixRuleSelector::Rule(FixRule::KeyOrdering) => {
            TomlFixableRuleSelector::KeyOrdering
        }
        FixRuleSelector::Rule(FixRule::NewLines) => TomlFixableRuleSelector::NewLines,
        FixRuleSelector::Rule(FixRule::OctalValues) => {
            TomlFixableRuleSelector::OctalValues
        }
        FixRuleSelector::Rule(FixRule::SchemaDependentValues) => {
            TomlFixableRuleSelector::SchemaDependentValues
        }
        FixRuleSelector::Rule(FixRule::QuotedStrings) => {
            TomlFixableRuleSelector::QuotedStrings
        }
        FixRuleSelector::Rule(FixRule::SequenceOrdering) => {
            TomlFixableRuleSelector::SequenceOrdering
        }
        FixRuleSelector::Rule(FixRule::TrailingSpaces) => {
            TomlFixableRuleSelector::TrailingSpaces
        }
        FixRuleSelector::Rule(FixRule::Truthy) => TomlFixableRuleSelector::Truthy,
        FixRuleSelector::Rule(FixRule::YamlDirective) => {
            TomlFixableRuleSelector::YamlDirective
        }
    }
}

fn normalized_config_from_runtime(config: &YamlLintConfig) -> NormalizedConfig {
    NormalizedConfig {
        strict: config.strict,
        cache_dir: config
            .cache_dir
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
        ignore_patterns: (!config.ignore_patterns.is_empty())
            .then(|| config.ignore_patterns.clone()),
        ignore_from_files: (!config.ignore_from_files.is_empty())
            .then(|| config.ignore_from_files.clone()),
        per_file_ignores: config.per_file_ignores.clone(),
        per_line_ignores: config.per_line_ignores.clone(),
        yaml_file_patterns: Some(config.yaml_file_patterns.clone()),
        markdown_file_patterns: (!config.markdown_file_patterns.is_empty())
            .then(|| config.markdown_file_patterns.clone()),
        markdown: (!config.markdown_file_patterns.is_empty()).then_some(
            NormalizedMarkdown {
                front_matter: Some(config.lint_markdown_front_matter),
                fenced_blocks: Some(config.lint_markdown_fenced_blocks),
            },
        ),
        output: config.output.clone(),
        locale: config.locale.clone(),
        line_length: config.line_length,
        indent_width: config.indent_width,
        target_version: config.target_version,
        unsafe_fix: config.unsafe_fix.clone(),
        fix: normalized_fix_config(&config.fix),
        rules: config
            .rules
            .iter()
            .map(|(name, rule)| (name.clone(), rule.value.clone()))
            .collect(),
        rules_from_all: Vec::new(),
    }
}

fn typed_fix_selector(selector: TomlFixableRuleSelector) -> FixRuleSelector {
    match selector {
        TomlFixableRuleSelector::All => FixRuleSelector::All,
        TomlFixableRuleSelector::Braces => FixRuleSelector::Rule(FixRule::Braces),
        TomlFixableRuleSelector::Brackets => FixRuleSelector::Rule(FixRule::Brackets),
        TomlFixableRuleSelector::Colons => FixRuleSelector::Rule(FixRule::Colons),
        TomlFixableRuleSelector::Hyphens => FixRuleSelector::Rule(FixRule::Hyphens),
        TomlFixableRuleSelector::Commas => FixRuleSelector::Rule(FixRule::Commas),
        TomlFixableRuleSelector::Comments => FixRuleSelector::Rule(FixRule::Comments),
        TomlFixableRuleSelector::CommentsIndentation => {
            FixRuleSelector::Rule(FixRule::CommentsIndentation)
        }
        TomlFixableRuleSelector::NewLineAtEndOfFile => {
            FixRuleSelector::Rule(FixRule::NewLineAtEndOfFile)
        }
        TomlFixableRuleSelector::DocumentEnd => {
            FixRuleSelector::Rule(FixRule::DocumentEnd)
        }
        TomlFixableRuleSelector::DocumentStart => {
            FixRuleSelector::Rule(FixRule::DocumentStart)
        }
        TomlFixableRuleSelector::EmptyLines => {
            FixRuleSelector::Rule(FixRule::EmptyLines)
        }
        TomlFixableRuleSelector::KeyOrdering => {
            FixRuleSelector::Rule(FixRule::KeyOrdering)
        }
        TomlFixableRuleSelector::NewLines => FixRuleSelector::Rule(FixRule::NewLines),
        TomlFixableRuleSelector::OctalValues => {
            FixRuleSelector::Rule(FixRule::OctalValues)
        }
        TomlFixableRuleSelector::SchemaDependentValues => {
            FixRuleSelector::Rule(FixRule::SchemaDependentValues)
        }
        TomlFixableRuleSelector::QuotedStrings => {
            FixRuleSelector::Rule(FixRule::QuotedStrings)
        }
        TomlFixableRuleSelector::SequenceOrdering => {
            FixRuleSelector::Rule(FixRule::SequenceOrdering)
        }
        TomlFixableRuleSelector::TrailingSpaces => {
            FixRuleSelector::Rule(FixRule::TrailingSpaces)
        }
        TomlFixableRuleSelector::Truthy => FixRuleSelector::Rule(FixRule::Truthy),
        TomlFixableRuleSelector::YamlDirective => {
            FixRuleSelector::Rule(FixRule::YamlDirective)
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConfigContext {
    pub config: YamlLintConfig,
    pub base_dir: PathBuf,
    pub source: Option<PathBuf>,
    pub notices: Vec<String>,
    /// `false` only when nothing was found and resolution fell back to an empty config,
    /// which lets the lint CLI distinguish "no configuration found" from "a configuration
    /// that enables no rules".
    pub config_found: bool,
}

fn finalize_context(
    envx: &dyn Env,
    mut cfg: YamlLintConfig,
    base_dir: impl Into<PathBuf>,
    source: Option<PathBuf>,
    mut notices: Vec<String>,
    config_found: bool,
) -> Result<ConfigContext, String> {
    let base_dir = base_dir.into();
    notices.extend(cfg.finalize(envx, &base_dir)?);
    cfg.source.clone_from(&source);
    let config_path = source.as_deref().unwrap_or_else(|| Path::new("config"));
    let file_name = source
        .as_deref()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str());
    let symlink = source.as_deref().is_some_and(crate::migrate::is_symlink);
    // Mirrors the files the migrator rewrites; it only reports pyproject.toml.
    let migrate_command = match file_name {
        _ if symlink => None,
        Some(".ryl.toml" | "ryl.toml")
            if ryl_user_global_dir(envx).as_deref() == config_path.parent() =>
        {
            Some("ryl --migrate-user-config --migrate-write".to_owned())
        }
        Some(".ryl.toml" | "ryl.toml") => {
            migrate_root(config_path, &envx.current_dir()).map(|root| {
                format!("ryl --migrate-configs --migrate-write --migrate-root {root}")
            })
        }
        _ => None,
    };
    notices.extend(cfg.deprecated_keys.iter().map(|used| {
        let remedy = match (&migrate_command, file_name) {
            (Some(command), _) => format!(
                " (run `{command}`{} to update)",
                crate::config_schema::MIGRATE_VERSION_SUFFIX
            ),
            (None, Some("pyproject.toml")) => {
                format!(" (move it to `tool.ryl.{}` by hand)", used.key.replacement)
            }
            (None, _) if symlink => {
                format!(" ({SKIPS_SYMLINKS})")
            }
            (None, Some(".ryl.toml" | "ryl.toml")) => {
                " (quote this config's path and migrate it by hand)".to_owned()
            }
            (None, _) => String::new(),
        };
        deprecation_notice(config_path, &remedy, *used)
    }));
    if cfg.source_version() == SourceVersion::Yaml11
        && cfg.target_version() == TargetVersion::Yaml12
    {
        notices.push(format!(
            "warning: {}: `source-version = \"1.1\"` has no effect under \
             `target-version = \"1.2\"`; to convert YAML 1.1 files, run \
             `ryl check --fix --unsafe-fixes` under `target-version = \"1.1\"` first \
             (https://ryl-docs.pages.dev/yaml-version/#migrating-undeclared-yaml-11-files)",
            config_path.display()
        ));
    }
    Ok(ConfigContext {
        config: cfg,
        base_dir,
        source,
        notices,
        config_found,
    })
}

fn deprecation_notice(
    config_path: &Path,
    remedy: &str,
    used: DeprecatedKeyUse,
) -> String {
    let DeprecatedKey {
        key, replacement, ..
    } = used.key;
    let path = config_path.display();
    if used.overridden {
        format!(
            "warning: {path}: `{key}` is deprecated and ignored because `{replacement}` \
             is also set; remove it"
        )
    } else {
        format!(
            "warning: {path}: `{key}` is deprecated; use `{replacement}` instead{remedy}"
        )
    }
}

fn legacy_yaml_notice(
    envx: &dyn Env,
    source: LegacyYamlSource,
    path: Option<&Path>,
) -> String {
    let row = LEGACY_YAML_SOURCES
        .iter()
        .find(|row| row.source == source)
        .expect("every legacy YAML source has a deprecation row");
    let label = path.map_or_else(
        || "-d/--config-data".to_string(),
        |path| path.display().to_string(),
    );
    let root = match path {
        Some(path) if crate::migrate::is_symlink(path) => {
            return format!(
                "warning: {label}: yamllint YAML config is deprecated; {SKIPS_SYMLINKS}"
            );
        }
        Some(path) => migrate_root(path, &envx.current_dir()),
        None => Some(String::new()),
    };
    let remedy = root.map_or_else(
        || "quote this config's path and migrate it by hand".to_owned(),
        |root| {
            row.replacement
                .replace("{path}", &root)
                .replace("{version}", crate::config_schema::MIGRATE_VERSION_SUFFIX)
        },
    );
    format!("warning: {label}: yamllint YAML config is deprecated; {remedy}")
}

const SKIPS_SYMLINKS: &str = "migration skips symlinks: edit the link's target by hand";

/// `path` resolved against `cwd` with `/` separators and a shell-neutral spelling,
/// or `None` when POSIX shells and PowerShell need different quoting.
fn migrate_root(path: &Path, cwd: &Path) -> Option<String> {
    let text = cwd
        .join(path)
        .display()
        .to_string()
        .replace(std::path::MAIN_SEPARATOR, "/");
    if text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-:~".contains(c))
    {
        Some(text)
    } else if !text.contains(['"', '$', '`', '\\', '!'])
        && !text.chars().any(char::is_control)
    {
        Some(format!("\"{text}\""))
    } else if !text.contains('\'') && !text.chars().any(char::is_control) {
        Some(format!("'{text}'"))
    } else {
        None
    }
}

/// Whether `-d` text is a ryl TOML config rather than yamllint YAML. A yamllint config is
/// a YAML mapping, which never parses as a non-empty TOML table.
#[must_use]
pub fn is_inline_toml(data: &str) -> bool {
    toml::from_str::<toml::Table>(data).is_ok_and(|table| !table.is_empty())
}

/// Discover configuration with precedence:
/// config-data > config-file > project (TOML-first, YAML fallback) > env var >
/// ryl user-global (TOML) > yamllint user-global (YAML) > defaults.
///
/// # Errors
/// Returns an error when a config file cannot be read or parsed.
pub fn discover_config(
    inputs: &[PathBuf],
    overrides: &Overrides,
) -> Result<ConfigContext, String> {
    discover_config_with(inputs, overrides, &SystemEnv)
}

/// Discover configuration using a provided `Env` implementation.
///
/// # Errors
/// Returns an error when a configuration file cannot be read or parsed.
///
/// # Panics
/// Panics only if a built-in preset referenced via `extends:` cannot be parsed.
pub fn discover_config_with(
    inputs: &[PathBuf],
    overrides: &Overrides,
    envx: &dyn Env,
) -> Result<ConfigContext, String> {
    if let Some(ref data) = overrides.config_data {
        let base_dir = envx.current_dir();
        if is_inline_toml(data) {
            let cfg = YamlLintConfig::from_toml_str(data)?;
            return finalize_context(envx, cfg, base_dir, None, Vec::new(), true);
        }
        let cfg = legacy_yaml::parse(data, Some(envx), Some(&base_dir))?;
        let notices =
            vec![legacy_yaml_notice(envx, LegacyYamlSource::ConfigData, None)];
        return finalize_context(envx, cfg, base_dir, None, notices, true);
    }
    if let Some(ref file) = overrides.config_file {
        return ctx_from_config_path_core(
            envx,
            file,
            LegacyYamlSource::ConfigFile,
            Vec::new(),
        );
    }
    let discovered = find_project_config_core(envx, inputs)?;
    if let Some(discovered) = discovered {
        return ctx_from_config_path_core(
            envx,
            &discovered.cfg_path,
            LegacyYamlSource::Project,
            discovered.notices,
        );
    }
    if let Some(ctx) = try_env_config_core(envx)? {
        return Ok(ctx);
    }
    let cwd = envx.current_dir();
    try_user_global_core(envx, &cwd)?.map_or_else(
        move || {
            finalize_context(
                envx,
                YamlLintConfig::default(),
                cwd,
                None,
                Vec::new(),
                false,
            )
        },
        Ok,
    )
}

/// Variant of `discover_config` with injectable environment access to keep tests safe.
///
/// # Errors
/// Returns an error when a config file cannot be read or parsed.
///
/// # Panics
/// Panics only if a built-in preset referenced via `extends:` cannot be parsed
/// (a programming error).
pub fn discover_config_with_env(
    inputs: &[PathBuf],
    overrides: &Overrides,
    env_get: &dyn Fn(&str) -> Option<String>,
) -> Result<ConfigContext, String> {
    discover_config_with(inputs, overrides, &ClosureEnv { get: env_get })
}

/// Discover the config for a single file path, ignoring env/global overrides.
/// Precedence: nearest project config up-tree (TOML-first, YAML fallback), then
/// user-global, then an empty config (no rules enabled).
///
/// # Errors
/// Returns an error when a config file cannot be read or parsed.
///
/// # Panics
/// Panics only if a built-in preset referenced via `extends:` cannot be parsed
/// (a programming error).
pub fn discover_per_file(path: &Path) -> Result<ConfigContext, String> {
    discover_per_file_with(path, &SystemEnv)
}

/// Discover the effective config for a single file using a provided `Env`.
///
/// # Errors
/// Returns an error when a configuration file cannot be read or parsed.
///
/// # Panics
/// Panics only if a built-in preset referenced via `extends:` cannot be parsed
/// (a programming error).
pub fn discover_per_file_with(
    path: &Path,
    envx: &dyn Env,
) -> Result<ConfigContext, String> {
    match locate_per_file(path, envx)? {
        PerFileConfig::Project { cfg_path, notices } => ctx_from_config_path_core(
            envx,
            &cfg_path,
            LegacyYamlSource::Project,
            notices,
        ),
        PerFileConfig::Fallback(ctx) => Ok(*ctx),
    }
}

/// A located project config still to load, or the already-loaded fallback.
pub(crate) enum PerFileConfig {
    Project {
        cfg_path: PathBuf,
        notices: Vec<String>,
    },
    Fallback(Box<ConfigContext>),
}

pub(crate) fn load_project_config(
    cfg_path: &Path,
    envx: &dyn Env,
) -> Result<ConfigContext, String> {
    ctx_from_config_path_core(envx, cfg_path, LegacyYamlSource::Project, Vec::new())
}

pub(crate) fn locate_per_file(
    path: &Path,
    envx: &dyn Env,
) -> Result<PerFileConfig, String> {
    let start_dir = if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    };

    let discovered = find_project_config_core(envx, &[start_dir.to_path_buf()])?;
    if let Some(ProjectConfigDiscovery { cfg_path, notices }) = discovered {
        return Ok(PerFileConfig::Project { cfg_path, notices });
    }
    try_user_global_core(envx, start_dir)?
        .map_or_else(
            || {
                finalize_context(
                    envx,
                    YamlLintConfig::default(),
                    envx.current_dir(),
                    None,
                    Vec::new(),
                    false,
                )
            },
            Ok,
        )
        .map(Box::new)
        .map(PerFileConfig::Fallback)
}

/// Project root for a config at `p`: normally its parent directory, but a `.config/`
/// discovery candidate (`.config/.ryl.toml` or `.config/ryl.toml`) anchors at that
/// directory's parent, since `.config/` is a config container by convention, never a
/// content root: path-based `[files]`/`exclude` globs and relative `exclude-from-file`
/// paths then resolve against the project root, not `.config/`. Gated on the candidate
/// *filenames* (not "any TOML in `.config/`") so an arbitrarily-named or explicitly
/// pointed-at config inside `.config/` keeps its parent-directory base. An empty
/// grandparent (a relative `.config/<file>` in the cwd) resolves to the cwd.
fn config_base_dir(envx: &dyn Env, p: &Path) -> PathBuf {
    let base = p
        .parent()
        .map_or_else(|| envx.current_dir(), Path::to_path_buf);
    let insensitive = envx.case_insensitive_paths();
    let is_config_candidate = path_has_name(&base, &[".config"], insensitive)
        && path_has_name(p, &[".ryl.toml", "ryl.toml"], insensitive);
    if !is_config_candidate {
        return base;
    }
    match base.parent() {
        Some(grandparent) if !grandparent.as_os_str().is_empty() => {
            grandparent.to_path_buf()
        }
        _ => envx.current_dir(),
    }
}

fn ctx_from_config_path_core(
    envx: &dyn Env,
    p: &Path,
    origin: LegacyYamlSource,
    mut notices: Vec<String>,
) -> Result<ConfigContext, String> {
    let base = config_base_dir(envx, p);
    if !is_toml_path_with_case(p, envx.case_insensitive_paths()) {
        notices.push(legacy_yaml_notice(envx, origin, Some(p)));
    }
    let allow_missing_pyproject = origin == LegacyYamlSource::Project;
    let cfg = load_config_from_path_core(envx, p, &base, allow_missing_pyproject)?
        .expect("missing [tool.ryl] should be filtered or returned as an error before this point");
    finalize_context(envx, cfg, base, Some(p.to_path_buf()), notices, true)
}

fn expand_user_path(envx: &dyn Env, raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix('~') {
        let trimmed = rest.trim_start_matches(['/', '\\']);
        return envx
            .home_dir()
            .map_or_else(|| PathBuf::from(raw), |home| home.join(trimmed));
    }
    PathBuf::from(raw)
}

fn try_env_config_core(envx: &dyn Env) -> Result<Option<ConfigContext>, String> {
    let Some(raw) = envx.env_var("YAMLLINT_CONFIG_FILE") else {
        return Ok(None);
    };
    let path = expand_user_path(envx, &raw);
    // YAMLLINT_CONFIG_FILE is yamllint's env var, so it accepts only yamllint YAML configs.
    // Reject a `.toml` target (by extension, the loader's sole YAML-vs-TOML signal) before
    // the existence check: `-c`/project discovery are the route for ryl TOML.
    if is_toml_path_with_case(&path, envx.case_insensitive_paths()) {
        return Err(format!(
            "YAMLLINT_CONFIG_FILE points at a TOML file ({}); it accepts only yamllint YAML \
             configs. Use -c/--config-file or project config discovery for ryl-native TOML.",
            path.display()
        ));
    }
    if !envx.path_exists(&path) {
        return Ok(None);
    }
    ctx_from_config_path_core(envx, &path, LegacyYamlSource::EnvVar, Vec::new())
        .map(Some)
}

/// Checks ryl's own location first, then the yamllint-compatible path so migrators keep
/// working.
fn try_user_global_core(
    envx: &dyn Env,
    base_dir: &Path,
) -> Result<Option<ConfigContext>, String> {
    if let Some(ctx) = try_ryl_user_global_core(envx, base_dir)? {
        return Ok(Some(ctx));
    }
    try_yamllint_user_global_core(envx, base_dir)
}

/// Directory holding ryl's own user-global config, via `config_dir` (`$XDG_CONFIG_HOME`
/// else the platform-native dir), so on macOS it resolves under
/// `~/Library/Application Support/ryl`, unlike the yamllint path.
fn ryl_user_global_dir(envx: &dyn Env) -> Option<PathBuf> {
    envx.config_dir().map(|base| base.join("ryl"))
}

/// yamllint's user-global config path: `$XDG_CONFIG_HOME/yamllint/config` if set, else
/// `~/.config/yamllint/config`, deliberately NOT the platform-native config dir (verified
/// against yamllint/cli.py).
fn yamllint_user_global_path(envx: &dyn Env) -> Option<PathBuf> {
    envx.env_var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| envx.home_dir().map(|home| home.join(".config")))
        .map(|base| base.join("yamllint").join("config"))
}

/// The `(yamllint source, ryl target)` paths for migrating a yamllint user-global config
/// to ryl's location. `None` when no config dir or home can be determined.
#[must_use]
pub fn user_config_migration_paths(envx: &dyn Env) -> Option<(PathBuf, PathBuf)> {
    let source = yamllint_user_global_path(envx)?;
    let target = ryl_user_global_dir(envx)?.join("ryl.toml");
    Some((source, target))
}

/// ryl-native user-global config: `<config-dir>/ryl/{.ryl.toml,ryl.toml}`, TOML only.
fn try_ryl_user_global_core(
    envx: &dyn Env,
    base_dir: &Path,
) -> Result<Option<ConfigContext>, String> {
    let Some(dir) = ryl_user_global_dir(envx) else {
        return Ok(None);
    };
    for name in RYL_USER_GLOBAL_CONFIG_CANDIDATES {
        let candidate = dir.join(name);
        if !envx.path_exists(&candidate) {
            continue;
        }
        let cfg = load_config_from_path_core(envx, &candidate, base_dir, false)?
            .expect(
                "non-pyproject .toml always yields a config (empty errors earlier)",
            );
        return finalize_context(
            envx,
            cfg,
            base_dir.to_path_buf(),
            Some(candidate),
            Vec::new(),
            true,
        )
        .map(Some);
    }
    Ok(None)
}

/// yamllint-compatible user-global config (`<base>/yamllint/config`, YAML).
fn try_yamllint_user_global_core(
    envx: &dyn Env,
    base_dir: &Path,
) -> Result<Option<ConfigContext>, String> {
    yamllint_user_global_path(envx)
        .filter(|p| envx.path_exists(p))
        .map(|p| {
            let data = envx.read_to_string(&p)?;
            let cfg = legacy_yaml::parse(&data, Some(envx), Some(base_dir))?;
            let notices = vec![legacy_yaml_notice(
                envx,
                LegacyYamlSource::UserGlobal,
                Some(&p),
            )];
            finalize_context(envx, cfg, base_dir.to_path_buf(), Some(p), notices, true)
        })
        .transpose()
}

// Project-level TOML config candidates, highest precedence first, checked at every
// ancestor up to HOME. The `.config/` entries accept both hidden and plain names so a
// relocated dotfile keeps its dot. The literal `/` is split and re-joined by
// `candidate_path` so the resolved path uses the native separator. Not mirrored in
// `YAML_PROJECT_CONFIG_CANDIDATES`: `.config/` holds ryl-native TOML only.
const TOML_PROJECT_CONFIG_CANDIDATES: [&str; 5] = [
    ".ryl.toml",
    "ryl.toml",
    ".config/.ryl.toml",
    ".config/ryl.toml",
    "pyproject.toml",
];
const YAML_PROJECT_CONFIG_CANDIDATES: [&str; 3] =
    [".yamllint", ".yamllint.yaml", ".yamllint.yml"];
pub(crate) const RYL_USER_GLOBAL_CONFIG_CANDIDATES: [&str; 2] =
    [".ryl.toml", "ryl.toml"];

#[derive(Debug, Clone)]
struct ProjectConfigDiscovery {
    cfg_path: PathBuf,
    notices: Vec<String>,
}

fn load_config_from_path_core(
    envx: &dyn Env,
    path: &Path,
    base_dir: &Path,
    allow_missing_pyproject: bool,
) -> Result<Option<YamlLintConfig>, String> {
    let data = envx.read_to_string(path)?;
    if path_has_name(path, &["pyproject.toml"], envx.case_insensitive_paths()) {
        let cfg = YamlLintConfig::from_toml_str_with_env(
            &data,
            Some(envx),
            Some(base_dir),
            true,
        )?;
        if cfg.is_none() && !allow_missing_pyproject {
            return Err(format!(
                "failed to parse config file {}: missing [tool.ryl] section",
                path.display()
            ));
        }
        return Ok(cfg);
    }
    if is_toml_path_with_case(path, envx.case_insensitive_paths()) {
        let cfg = YamlLintConfig::from_toml_str_with_env(
            &data,
            Some(envx),
            Some(base_dir),
            false,
        )?;
        return Ok(cfg);
    }
    let cfg = legacy_yaml::parse(&data, Some(envx), Some(base_dir))?;
    Ok(Some(cfg))
}

pub(crate) fn is_toml_path(path: &Path) -> bool {
    is_toml_path_with_case(path, CASE_INSENSITIVE_PATHS)
}

fn is_toml_path_with_case(path: &Path, case_insensitive: bool) -> bool {
    path.extension().is_some_and(|ext| {
        paths_equal(Path::new(ext), Path::new("toml"), case_insensitive)
    })
}

/// Join a `/`-separated candidate onto `dir` component by component so the result uses
/// the platform-native separator instead of a literal `/` (mixed separators on Windows).
fn candidate_path(dir: &Path, name: &str) -> PathBuf {
    name.split('/')
        .fold(dir.to_path_buf(), |path, part| path.join(part))
}

fn build_project_search_starts(envx: &dyn Env, inputs: &[PathBuf]) -> Vec<PathBuf> {
    let cwd = envx.current_dir();
    let mut starts = Vec::new();
    if inputs.is_empty() {
        starts.push(cwd.clone());
        return starts;
    }
    for path in inputs {
        let start = if path.is_dir() {
            path.clone()
        } else {
            path.parent().map_or_else(|| cwd.clone(), Path::to_path_buf)
        };
        // Dropping `.` components keeps one config from being reported under two paths.
        let abs: PathBuf = if start.is_absolute() {
            start
        } else {
            cwd.join(start)
        }
        .components()
        .collect();
        if !starts
            .iter()
            .any(|existing| paths_equal(existing, &abs, envx.case_insensitive_paths()))
        {
            starts.push(abs);
        }
    }
    starts
}

fn find_first_yaml_candidate(
    envx: &dyn Env,
    start: &Path,
    home_abs: Option<&Path>,
) -> Option<PathBuf> {
    let mut dir = start.to_path_buf();
    loop {
        for name in YAML_PROJECT_CONFIG_CANDIDATES {
            let candidate = dir.join(name);
            if envx.path_exists(&candidate) {
                return Some(candidate);
            }
        }
        if home_abs
            .is_some_and(|home| paths_equal(home, &dir, envx.case_insensitive_paths()))
        {
            break;
        }
        match dir.parent() {
            Some(parent) if parent != dir => dir = parent.to_path_buf(),
            _ => break,
        }
    }
    None
}

pub(crate) fn find_project_toml_config(
    envx: &dyn Env,
    inputs: &[PathBuf],
) -> Result<Option<PathBuf>, String> {
    let home =
        project_search_home(envx).map(|home| fs::canonicalize(&home).unwrap_or(home));
    Ok(
        find_project_config_with_home(envx, inputs, home.as_deref())?
            .map(|discovery| discovery.cfg_path)
            .filter(|path| is_toml_path_with_case(path, envx.case_insensitive_paths())),
    )
}

fn project_search_home(envx: &dyn Env) -> Option<PathBuf> {
    envx.env_var("HOME")
        .map(PathBuf::from)
        .or_else(dirs_next::home_dir)
        .map(|home| {
            if home.is_absolute() {
                home
            } else {
                envx.current_dir().join(home)
            }
        })
}

fn find_project_config_core(
    envx: &dyn Env,
    inputs: &[PathBuf],
) -> Result<Option<ProjectConfigDiscovery>, String> {
    find_project_config_with_home(envx, inputs, project_search_home(envx).as_deref())
}

fn find_project_config_with_home(
    envx: &dyn Env,
    inputs: &[PathBuf],
    home_abs: Option<&Path>,
) -> Result<Option<ProjectConfigDiscovery>, String> {
    let starts = build_project_search_starts(envx, inputs);

    for start in &starts {
        let mut dir = start.clone();
        loop {
            for name in TOML_PROJECT_CONFIG_CANDIDATES {
                let candidate = candidate_path(&dir, name);
                if !envx.path_exists(&candidate) {
                    continue;
                }
                if name == "pyproject.toml"
                    && load_config_from_path_core(envx, &candidate, &dir, true)?
                        .is_none()
                {
                    continue;
                }
                let notices = find_first_yaml_candidate(envx, start, home_abs)
                    .map(|yaml_path| {
                        format!(
                            "warning: ignoring legacy YAML config discovery because TOML config {} was found (legacy candidate: {})",
                            candidate.display(),
                            yaml_path.display()
                        )
                    })
                    .into_iter()
                    .collect();
                return Ok(Some(ProjectConfigDiscovery {
                    cfg_path: candidate,
                    notices,
                }));
            }
            if home_abs.is_some_and(|home| {
                paths_equal(home, &dir, envx.case_insensitive_paths())
            }) {
                break;
            }
            match dir.parent() {
                Some(parent) if parent != dir => dir = parent.to_path_buf(),
                _ => break,
            }
        }
    }

    for start in starts {
        if let Some(candidate) = find_first_yaml_candidate(envx, &start, home_abs) {
            return Ok(Some(ProjectConfigDiscovery {
                cfg_path: candidate,
                notices: Vec::new(),
            }));
        }
    }

    Ok(None)
}
