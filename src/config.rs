mod discovery;
mod env;
pub mod init;
pub(crate) mod legacy_yaml;
mod load;
mod paths;
mod resolved;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::num::{NonZeroU8, NonZeroU16};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ignore::gitignore::Gitignore;

use crate::bounded_read::is_special;
use crate::cli_support::lexical_abspath;
use crate::config::env::process_cwd;
use crate::config::load::deep_merge_yaml_owned;
use crate::config::paths::{
    Compiled, FileOrders, IgnoreFile, PathCase, PerFileIgnore, PerLineIgnoreMatcher,
    build_glob_matcher, build_ignore_matcher, orders_for, path_matches_ignore,
    relative_to_base,
};
use crate::config_schema::{
    DeprecatedKeyUse, NormalizedPerLineIgnore, OutputTable, yaml_rule_filter_patterns,
    yaml_rule_level,
};
use crate::directives::PerLineRuleApply;
use crate::format::FormatSettings;
use crate::rules::key_ordering::KeyOrder;
use crate::rules::sequence_ordering::{self, SequenceOrder};
use crate::yaml_dom::{ScalarOwned, YamlOwned};

pub use crate::config_schema::{
    FixConfig, FixRuleName, FixableRuleSelector, RuleLevel, SourceVersion,
    TargetVersion, UnsafeFixConfig,
};
pub use discovery::{
    ConfigContext, Overrides, discover_config, discover_config_with,
    discover_config_with_env, discover_per_file, discover_per_file_with,
    is_inline_toml, user_config_migration_paths,
};
pub(crate) use discovery::{
    PerFileConfig, RYL_USER_GLOBAL_CONFIG_CANDIDATES, find_project_toml_config,
    is_toml_path, load_project_config, locate_per_file,
};
pub use env::{Env, FormatEnv, ServerEnv, SystemEnv};
pub(crate) use paths::{CASE_INSENSITIVE_PATHS, PathGlob, validate_glob};
#[cfg(feature = "lsp")]
pub(crate) use paths::{path_has_name, paths_equal};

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
    /// The folder this config's `[output]` and `cache-dir` paths must stay inside; `None`
    /// when the user wrote the config, as with `-d` and the user-global file.
    write_root: Option<PathBuf>,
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

#[derive(Debug, Clone, Default)]
struct RuleFilter {
    patterns: Vec<String>,
    from_files: Vec<String>,
    matcher: Option<Compiled<Gitignore>>,
}

#[derive(Debug, Clone)]
struct RuleConfig {
    value: YamlOwned,
    filter: Option<RuleFilter>,
}

impl RuleConfig {
    fn new(value: YamlOwned) -> Self {
        Self {
            filter: rule_filter_from_node(&value),
            value,
        }
    }

    /// A bare `enable` sets no options, so it keeps those already here.
    fn merge(&mut self, value: &YamlOwned) {
        let enables = value.as_mapping().is_none() && yaml_rule_level(value).is_some();
        if enables && self.value.as_mapping().is_some() {
            return;
        }
        deep_merge_yaml_owned(&mut self.value, value);
        self.filter = rule_filter_from_node(&self.value);
    }

    /// yamllint reads a rule's `ignore-from-file` instead of its `ignore`, even when
    /// `extends` supplies only one of them.
    fn prefer_ignore_from_file(&mut self) {
        if let Some(options) = self.value.as_mapping_mut()
            && options
                .keys()
                .any(|key| key.as_str() == Some("ignore-from-file"))
        {
            options.retain(|key, _| key.as_str() != Some("ignore"));
            self.filter = rule_filter_from_node(&self.value);
        }
    }

    fn level(&self) -> Option<RuleLevel> {
        yaml_rule_level(&self.value)
    }

    fn option(&self, option: &str) -> Option<&YamlOwned> {
        self.value.as_mapping_get(option)
    }

    fn build_filter(
        &mut self,
        files: Vec<IgnoreFile>,
        base_dir: &Path,
        case_insensitive: bool,
    ) -> Result<(), String> {
        if let Some(filter) = &mut self.filter {
            filter.matcher = build_ignore_matcher(
                &filter.patterns,
                &files,
                "ignore-from-file",
                base_dir,
                case_insensitive,
            )?;
            filter
                .patterns
                .extend(files.into_iter().flat_map(|file| file.lines));
        }
        Ok(())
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
            write_root: None,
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

    fn build_file_kind_matchers(&mut self, base_dir: &Path) -> Result<(), String> {
        self.yaml_matcher = build_glob_matcher(
            base_dir,
            &self.yaml_file_patterns,
            self.path_case.is_insensitive(),
        )?;
        self.markdown_matcher = build_glob_matcher(
            base_dir,
            &self.markdown_file_patterns,
            self.path_case.is_insensitive(),
        )?;
        Ok(())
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
            .iter()
            .flat_map(|schema| &schema.associations)
            .find(|entry| entry.matches(path))
            .or_else(|| self.resolved.looked_up.as_ref()?.association.as_ref().ok())
    }

    #[doc(hidden)]
    pub fn schema_lookup_error(&self) -> Option<&String> {
        self.resolved.looked_up.as_ref()?.association.as_ref().err()
    }

    pub(crate) fn looks_up_schemas(&self) -> bool {
        self.resolved.schema_store
    }

    /// Whether a file's schemas depend on its own name or text.
    #[doc(hidden)]
    pub fn selects_document_schemas(&self) -> bool {
        self.schema_directives() || self.looks_up_schemas()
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

    pub(crate) fn selects_document_schemas_for(
        &self,
        path: Option<&Path>,
        base: &Path,
    ) -> bool {
        self.selects_document_schemas()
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
        if !self.selects_document_schemas_for(path, base) {
            return Ok(Cow::Borrowed(self));
        }
        let mut prepared = self.clone();
        prepared.resolved.lookups = Arc::clone(&self.resolved.lookups);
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
    ///
    /// # Panics
    /// Never: the default globs compile.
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
            )
            .expect("the default globs compile");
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
        let matcher = build_ignore_matcher(
            patterns,
            &[],
            "exclude-from-file",
            process_cwd(),
            CASE_INSENSITIVE_PATHS,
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

    /// `path` if this config may write there for `setting`; `instead` names the
    /// command-line alternative.
    ///
    /// # Errors
    /// Returns an error when the path leaves the folder of a config that is confined to it, or
    /// leads to a device, pipe or socket.
    pub fn writable_path(
        &self,
        setting: &str,
        path: PathBuf,
        instead: &str,
    ) -> Result<PathBuf, String> {
        let Some(root) = &self.write_root else {
            return Ok(path);
        };
        let target = paths::contained(root, &path).ok_or_else(|| {
            format!(
                "invalid config: {setting}: {} must be inside {}, with no symlink or \
                 version control folder on the way; use {instead} to write elsewhere",
                lexical_abspath(&path).display(),
                root.display()
            )
        })?;
        if is_special(&target) {
            return Err(format!(
                "invalid config: {setting}: {} is not a regular file; use {instead} to \
                 write to it",
                target.display()
            ));
        }
        Ok(target)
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
                    .any(|promoted| promoted.as_str() == rule))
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
}
