mod serialization;
mod validation;

use std::collections::{BTreeMap, BTreeSet};
use std::num::{NonZeroU8, NonZeroU16};

use crate::yaml_dom::{MappingOwned, YamlOwned};
use schemars::{JsonSchema, Schema, schema_for};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(crate) use serialization::yaml_owned_to_toml_value;
pub use serialization::{
    normalize_toml_config, normalized_config_to_toml_value, toml_config_to_value,
};

/// JSON Schema root for `ryl` TOML configuration.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[schemars(title = "ryl TOML config")]
pub struct TomlConfig {
    /// Directory for the on-disk result cache.
    #[serde(rename = "cache-dir")]
    pub cache_dir: Option<String>,
    /// Glob patterns assigning files to source kinds (`yaml`, `markdown`).
    pub files: Option<FilesTable>,
    /// Behaviour for YAML embedded in markdown (front matter and fenced blocks).
    pub markdown: Option<MarkdownTable>,
    /// Output targets: which format goes to which destination (file/stdout/stderr).
    pub output: Option<OutputTable>,
    /// Files to skip, as one multi-line string or a list of gitignore-style patterns.
    pub exclude: Option<StringOrVec>,
    /// Paths to files that contain exclude patterns, such as `.gitignore`.
    #[serde(rename = "exclude-from-file")]
    pub exclude_from_file: Option<StringOrVec>,
    /// Deprecated: use `exclude`.
    #[schemars(extend("deprecated" = true))]
    pub ignore: Option<StringOrVec>,
    /// Deprecated: use `exclude-from-file`.
    #[serde(rename = "ignore-from-file")]
    #[schemars(extend("deprecated" = true))]
    pub ignore_from_file: Option<StringOrVec>,
    /// Locale identifier used by diagnostics.
    pub locale: Option<String>,
    /// The formatter's line length, and the default for `[lint.rules.line-length] max`.
    #[serde(rename = "line-length")]
    pub line_length: Option<NonZeroU16>,
    /// The formatter's indent width, and the default for `[lint.rules.indentation] spaces`.
    #[serde(rename = "indent-width")]
    pub indent_width: Option<NonZeroU8>,
    /// The oldest YAML version whose readers must load `ryl format` and `--fix` output
    /// to the same values (default `"1.1"`).
    #[serde(rename = "target-version")]
    pub target_version: Option<TargetVersion>,
    /// The YAML version an undeclared document's author meant; it steers only the
    /// direction of unsafe fixes (default `"1.2"`).
    #[serde(rename = "source-version")]
    pub source_version: Option<SourceVersion>,
    /// Apply unsafe fixes with `--fix` and `--diff` (default false).
    #[serde(rename = "unsafe-fixes")]
    pub unsafe_fixes: Option<bool>,
    /// Linter settings: rule configuration, fix policy, and rule ignores.
    pub lint: Option<LintTable>,
    /// Formatter settings.
    pub format: Option<FormatTable>,
    /// Deprecated: use `lint.fixable` and `lint.unfixable`.
    #[schemars(extend("deprecated" = true))]
    pub fix: Option<FixTable>,
    /// Deprecated: use `lint.per-file-ignores`.
    #[serde(rename = "per-file-ignores")]
    #[schemars(extend("deprecated" = true))]
    pub per_file_ignores: Option<BTreeMap<String, Vec<RuleSelector>>>,
    /// Deprecated: use `lint.per-line-ignores`.
    #[serde(rename = "per-line-ignores")]
    #[schemars(extend("deprecated" = true))]
    pub per_line_ignores: Option<Vec<PerLineIgnore>>,
    /// Deprecated: use `lint.rules`.
    #[schemars(extend("deprecated" = true))]
    pub rules: Option<TomlRulesTable>,
    #[serde(flatten, default)]
    #[schemars(skip)]
    extra: BTreeMap<String, toml::Value>,
}

/// The `[lint]` table.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LintTable {
    /// Return exit code 2 when only warnings (no errors) are found (default false).
    pub strict: Option<bool>,
    /// Rule configuration table.
    pub rules: Option<TomlRulesTable>,
    /// Rules `--fix` may fix (default `["ALL"]`).
    pub fixable: Option<Vec<FixableRuleSelector>>,
    /// Rules `--fix` must not fix, overriding `fixable`.
    pub unfixable: Option<Vec<FixRuleName>>,
    /// Rules whose unsafe fix `--fix` applies as if it were safe.
    #[serde(rename = "extend-safe-fixes")]
    pub extend_safe_fixes: Option<Vec<UnsafeFixRule>>,
    /// Per-file rule ignores.
    #[serde(rename = "per-file-ignores")]
    pub per_file_ignores: Option<BTreeMap<String, Vec<RuleSelector>>>,
    /// Per-line rule ignores: suppress rules on lines/files matching a pattern.
    #[serde(rename = "per-line-ignores")]
    pub per_line_ignores: Option<Vec<PerLineIgnore>>,
}

/// The `[format]` table: `ryl format`'s targets.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, default, rename_all = "kebab-case")]
#[schemars(extend("not" = json!({
    "properties": {"prose-wrap": true, "fold-long-lines": true},
    "required": ["prose-wrap", "fold-long-lines"]
})))]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each bool is an independent `[format]` key"
)]
pub struct FormatTable {
    /// Preferred quote for strings that need quoting; `preserve` leaves quoting alone.
    pub quote_style: QuoteStyleTarget,
    /// Whether to keep optional quotes while selecting their quote style.
    pub keep_quotes: bool,
    /// Line ending; `native` is the platform's, `auto` the one most of the file uses.
    pub line_ending: LineEndingTarget,
    /// Whether to add, preserve or remove an optional first `---` marker.
    pub document_start: DocumentStartTarget,
    /// Whether to add a missing `...` document end marker.
    pub document_end: MarkerTarget,
    /// Whether to split plain, quoted and `>` scalar lines longer than `line-length` at spaces.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = false))]
    pub fold_long_lines: Option<bool>,
    /// Whether to preserve, wrap or join physical prose lines.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = "preserve"))]
    pub prose_wrap: Option<ProseWrap>,
    /// First-match scalar wrapping preferences; active only with `prose-wrap = "always"`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub prose: Vec<ProseEntry>,
    /// Whether to pad the inside of a non-empty flow mapping's braces with one space.
    pub brace_spacing: bool,
    /// Opt in to unstable style changes before a minor release promotes them to stable.
    pub preview: bool,
    /// Exact number of spaces between content and an inline comment.
    pub comment_spacing: NonZeroU8,
    /// Whether to add a missing space after a comment's `#`.
    pub comment_starting_space: MarkerTarget,
    /// Most consecutive blank lines kept between content lines.
    pub max_blank_lines: u8,
    /// Collection style for sequences; `preserve` leaves each as written.
    pub sequence_style: CollectionStyleTarget,
    /// Collection style for mappings; `preserve` leaves each as written.
    pub mapping_style: CollectionStyleTarget,
    /// Line breaks inside flow sequences; `preserve` leaves each as written.
    pub sequence_expand: ExpandTarget,
    /// Line breaks inside flow mappings; `preserve` leaves each as written.
    pub mapping_expand: ExpandTarget,
    /// Order of a node's anchor and tag; `preserve` leaves each as written.
    pub property_order: PropertyOrderTarget,
    /// Whether a block sequence under a mapping key is indented past the key.
    pub indent_sequences: bool,
    /// Whether a block mapping in a block sequence starts on the line after its `-`.
    pub dash_on_own_line: bool,
}

impl Default for FormatTable {
    fn default() -> Self {
        Self {
            quote_style: QuoteStyleTarget::Single,
            keep_quotes: false,
            line_ending: LineEndingTarget::Lf,
            document_start: DocumentStartTarget::Preserve,
            document_end: MarkerTarget::Preserve,
            fold_long_lines: None,
            prose_wrap: None,
            prose: Vec::new(),
            brace_spacing: false,
            preview: false,
            comment_spacing: NonZeroU8::new(2).expect("2 is non-zero"),
            comment_starting_space: MarkerTarget::Add,
            max_blank_lines: 2,
            sequence_style: CollectionStyleTarget::Preserve,
            mapping_style: CollectionStyleTarget::Preserve,
            sequence_expand: ExpandTarget::Preserve,
            mapping_expand: ExpandTarget::Preserve,
            property_order: PropertyOrderTarget::Preserve,
            indent_sequences: true,
            dash_on_own_line: false,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct ProseEntry {
    /// File globs relative to the config directory; `!` excludes.
    #[schemars(length(min = 1))]
    pub files: Vec<String>,
    /// `JSONPath` subset: `$`, `.name`, `['name']`, `[*]`, `.*`.
    pub path: String,
    /// Literal tokens before which an existing single space may become a line break.
    #[schemars(length(min = 1))]
    pub break_before: Vec<String>,
    /// Regex matches in decoded scalar content are opaque to wrapping.
    #[serde(default)]
    pub protected_patterns: Vec<String>,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum ProseWrap {
    #[default]
    Preserve,
    Always,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum QuoteStyleTarget {
    Single,
    Double,
    Preserve,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum LineEndingTarget {
    Lf,
    CrLf,
    Native,
    Auto,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema,
)]
pub enum TargetVersion {
    #[default]
    #[serde(rename = "1.1")]
    Yaml11,
    #[serde(rename = "1.2")]
    Yaml12,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema,
)]
pub enum SourceVersion {
    #[serde(rename = "1.1")]
    Yaml11,
    #[default]
    #[serde(rename = "1.2")]
    Yaml12,
}

/// A rule with an unsafe fix, accepted by `lint.extend-safe-fixes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub enum UnsafeFixRule {
    #[serde(rename = "octal-values")]
    OctalValues,
    #[serde(rename = "schema-dependent-values")]
    SchemaDependentValues,
    #[serde(rename = "truthy")]
    Truthy,
}

impl UnsafeFixRule {
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::OctalValues => "octal-values",
            Self::SchemaDependentValues => "schema-dependent-values",
            Self::Truthy => "truthy",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum MarkerTarget {
    Add,
    Preserve,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum DocumentStartTarget {
    Add,
    Preserve,
    Remove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum CollectionStyleTarget {
    Preserve,
    Block,
    Flow,
}

/// The order a node's anchor and tag are written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum PropertyOrderTarget {
    Preserve,
    /// `&a !!seq`, as eemeli's `yaml` and libfyaml write them.
    AnchorFirst,
    /// `!!seq &a`, as prettier and the YAML spec's examples write them.
    TagFirst,
}

/// Whether a flow collection sits on one line or spreads one entry per line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ExpandTarget {
    Preserve,
    /// One line where it fits `line-length`, else one entry per line.
    Auto,
    /// One entry per line.
    Always,
    /// One line.
    Never,
}

pub type TomlRulesTable = RulesTable<
    TomlQuotedStringsOptions,
    TomlKeyDuplicatesOptions,
    TomlAnchorsOptions,
    CommentsIndentationOptions,
    TomlHyphensOptions,
    TomlCommentsOptions,
    TomlKeyOrderingOptions,
    TomlEmptyValuesOptions,
>;

/// A ryl-native TOML key at a deprecated location, and the key that replaces it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeprecatedKey {
    pub key: &'static str,
    pub replacement: &'static str,
    pub deprecated_since: &'static str,
    pub removed_in: Option<&'static str>,
}

const LINT_TABLE_SINCE: &str = "0.25.0";

/// Every deprecated TOML key location, the single source the deprecation warnings and
/// `--migrate-configs` read.
pub const DEPRECATED_TOML_KEYS: [DeprecatedKey; 7] = [
    DeprecatedKey {
        key: "rules",
        replacement: "lint.rules",
        deprecated_since: LINT_TABLE_SINCE,
        removed_in: None,
    },
    DeprecatedKey {
        key: "fix.fixable",
        replacement: "lint.fixable",
        deprecated_since: LINT_TABLE_SINCE,
        removed_in: None,
    },
    DeprecatedKey {
        key: "fix.unfixable",
        replacement: "lint.unfixable",
        deprecated_since: LINT_TABLE_SINCE,
        removed_in: None,
    },
    DeprecatedKey {
        key: "per-file-ignores",
        replacement: "lint.per-file-ignores",
        deprecated_since: LINT_TABLE_SINCE,
        removed_in: None,
    },
    DeprecatedKey {
        key: "per-line-ignores",
        replacement: "lint.per-line-ignores",
        deprecated_since: LINT_TABLE_SINCE,
        removed_in: None,
    },
    DeprecatedKey {
        key: "ignore",
        replacement: "exclude",
        deprecated_since: LINT_TABLE_SINCE,
        removed_in: None,
    },
    DeprecatedKey {
        key: "ignore-from-file",
        replacement: "exclude-from-file",
        deprecated_since: LINT_TABLE_SINCE,
        removed_in: None,
    },
];

/// A way of supplying yamllint YAML config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LegacyYamlSource {
    Project,
    ConfigFile,
    ConfigData,
    EnvVar,
    UserGlobal,
}

/// How to replace one [`LegacyYamlSource`]; `{path}` in `replacement` is its file, as one
/// shell word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LegacyYamlDeprecation {
    pub source: LegacyYamlSource,
    pub replacement: &'static str,
    pub deprecated_since: &'static str,
    pub removed_in: Option<&'static str>,
}

const LEGACY_YAML_SINCE: &str = LINT_TABLE_SINCE;
pub const MIGRATE_VERSION_SUFFIX: &str =
    concat!(" with ryl ", env!("CARGO_PKG_VERSION"), " or later");

pub const LEGACY_YAML_SOURCES: [LegacyYamlDeprecation; 5] = [
    LegacyYamlDeprecation {
        source: LegacyYamlSource::Project,
        replacement: "run `ryl --migrate-configs --migrate-write --migrate-delete-old --migrate-root {path}`{version} to \
                      convert it to .ryl.toml",
        deprecated_since: LEGACY_YAML_SINCE,
        removed_in: None,
    },
    LegacyYamlDeprecation {
        source: LegacyYamlSource::ConfigFile,
        replacement: "run `ryl --migrate-configs --migrate-write --migrate-delete-old --migrate-root {path}`{version} and \
                      pass the TOML it writes to `-c`",
        deprecated_since: LEGACY_YAML_SINCE,
        removed_in: None,
    },
    LegacyYamlDeprecation {
        source: LegacyYamlSource::ConfigData,
        replacement: "pass inline TOML to `-d` instead",
        deprecated_since: LEGACY_YAML_SINCE,
        removed_in: None,
    },
    LegacyYamlDeprecation {
        source: LegacyYamlSource::EnvVar,
        replacement: "YAMLLINT_CONFIG_FILE is deprecated too: run `ryl --migrate-configs \
                      --migrate-write --migrate-delete-old --migrate-root {path}`{version} and pass the TOML it writes to \
                      `-c`",
        deprecated_since: LEGACY_YAML_SINCE,
        removed_in: None,
    },
    LegacyYamlDeprecation {
        source: LegacyYamlSource::UserGlobal,
        replacement: "run `ryl --migrate-user-config --migrate-write`{version} to convert it to ryl's \
                      own user config",
        deprecated_since: LEGACY_YAML_SINCE,
        removed_in: None,
    },
];

/// A deprecated key found in a config; `overridden` when its replacement is also set,
/// so the deprecated value is ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeprecatedKeyUse {
    pub key: &'static DeprecatedKey,
    pub overridden: bool,
}

impl TomlConfig {
    /// The deprecated keys this config sets, in [`DEPRECATED_TOML_KEYS`] order.
    #[must_use]
    pub fn deprecated_keys(&self) -> Vec<DeprecatedKeyUse> {
        let lint = self.lint.as_ref();
        let fix = self.fix.as_ref();
        // Positional: one `(legacy set, replacement set)` pair per `DEPRECATED_TOML_KEYS` row.
        let presence: [(bool, bool); DEPRECATED_TOML_KEYS.len()] = [
            (
                self.rules.is_some(),
                lint.is_some_and(|l| l.rules.is_some()),
            ),
            (
                fix.is_some_and(|f| f.fixable.is_some()),
                lint.is_some_and(|l| l.fixable.is_some()),
            ),
            (
                fix.is_some_and(|f| f.unfixable.is_some()),
                lint.is_some_and(|l| l.unfixable.is_some()),
            ),
            (
                self.per_file_ignores.is_some(),
                lint.is_some_and(|l| l.per_file_ignores.is_some()),
            ),
            (
                self.per_line_ignores.is_some(),
                lint.is_some_and(|l| l.per_line_ignores.is_some()),
            ),
            (self.ignore.is_some(), self.exclude.is_some()),
            (
                self.ignore_from_file.is_some(),
                self.exclude_from_file.is_some(),
            ),
        ];
        DEPRECATED_TOML_KEYS
            .iter()
            .zip(presence)
            .filter(|(_, (legacy, _))| *legacy)
            .map(|(key, (_, overridden))| DeprecatedKeyUse { key, overridden })
            .collect()
    }

    /// The effective `[lint]` table: each key from `[lint]`, else from its deprecated
    /// location.
    #[must_use]
    pub fn merged_lint(&self) -> LintTable {
        let lint = self.lint.clone().unwrap_or_default();
        let fix = self.fix.as_ref();
        LintTable {
            strict: lint.strict,
            rules: lint.rules.or_else(|| self.rules.clone()),
            fixable: lint
                .fixable
                .or_else(|| fix.and_then(|fix| fix.fixable.clone())),
            unfixable: lint
                .unfixable
                .or_else(|| fix.and_then(|fix| fix.unfixable.clone())),
            extend_safe_fixes: lint.extend_safe_fixes,
            per_file_ignores: lint
                .per_file_ignores
                .or_else(|| self.per_file_ignores.clone()),
            per_line_ignores: lint
                .per_line_ignores
                .or_else(|| self.per_line_ignores.clone()),
        }
    }

    /// The effective `exclude` and `exclude-from-file`, each else its deprecated `ignore`
    /// spelling.
    #[must_use]
    pub fn merged_exclude(&self) -> (Option<&StringOrVec>, Option<&StringOrVec>) {
        (
            self.exclude.as_ref().or(self.ignore.as_ref()),
            self.exclude_from_file
                .as_ref()
                .or(self.ignore_from_file.as_ref()),
        )
    }

    /// This config with every deprecated key moved to its replacement.
    #[must_use]
    pub fn to_nested(&self) -> Self {
        let (exclude, exclude_from_file) = self.merged_exclude();
        Self {
            exclude: exclude.cloned(),
            exclude_from_file: exclude_from_file.cloned(),
            ignore: None,
            ignore_from_file: None,
            lint: Some(self.merged_lint()),
            fix: None,
            per_file_ignores: None,
            per_line_ignores: None,
            rules: None,
            ..self.clone()
        }
    }
}

/// File-to-source-kind glob mapping (ryl-only; TOML). Each kind selects which
/// files are linted as that kind. A file matching more than one kind is an error.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FilesTable {
    /// Glob patterns for files linted directly as YAML.
    pub yaml: Option<Vec<String>>,
    /// Glob patterns for markdown files whose embedded YAML is linted.
    pub markdown: Option<Vec<String>>,
}

/// Markdown embedding behaviour. ryl-only (TOML); yamllint has no equivalent.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MarkdownTable {
    /// Lint the leading YAML front matter block. Defaults to `true`.
    #[serde(rename = "front-matter")]
    pub front_matter: Option<bool>,
    /// Lint fenced `yaml`/`yml` code blocks. Defaults to `true`.
    #[serde(rename = "fenced-blocks")]
    pub fenced_blocks: Option<bool>,
}

/// Output targets (ryl-only; TOML). Each format present is rendered to its destination,
/// so several formats produce several outputs in one run (e.g. console plus a report
/// file). A CLI `--format` overrides this table wholesale. yamllint has no equivalent;
/// see `docs/output-formats.md`.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OutputTable {
    /// Auto-detected console format (GitHub annotations in CI, otherwise colored/plain).
    pub auto: Option<OutputDestination>,
    /// Plain text grouped per file.
    pub standard: Option<OutputDestination>,
    /// Plain text with ANSI colors.
    pub colored: Option<OutputDestination>,
    /// GitHub Actions workflow commands.
    pub github: Option<OutputDestination>,
    /// One `path:line:col: [level] message (rule)` line per diagnostic.
    pub parsable: Option<OutputDestination>,
    /// `JUnit` XML test report.
    pub junit: Option<OutputDestination>,
    /// `GitLab` Code Quality JSON report.
    pub gitlab: Option<OutputDestination>,
}

impl OutputTable {
    /// Every format entry as `(format-name, destination?)`, in a fixed order. The single
    /// authoritative enumeration of the table's fields, so validation and the CLI don't
    /// hand-maintain a parallel list.
    #[must_use]
    pub fn entries(&self) -> [(&'static str, Option<&OutputDestination>); 7] {
        [
            ("auto", self.auto.as_ref()),
            ("standard", self.standard.as_ref()),
            ("colored", self.colored.as_ref()),
            ("github", self.github.as_ref()),
            ("parsable", self.parsable.as_ref()),
            ("junit", self.junit.as_ref()),
            ("gitlab", self.gitlab.as_ref()),
        ]
    }
}

/// Where one format's output goes. An absent `path` means the format's default stream
/// (stderr for the console formats, stdout for `junit`/`gitlab`); `"-"` means stdout; any
/// other value is a file path.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OutputDestination {
    pub path: Option<String>,
}

/// JSON Schema root for yamllint-compatible YAML configuration.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[schemars(title = "ryl yamllint-compatible YAML config")]
pub struct YamlConfig {
    /// Preset or config file to extend.
    pub extends: Option<String>,
    /// Glob patterns used to identify YAML files while scanning directories.
    #[serde(rename = "yaml-files")]
    pub yaml_files: Option<Vec<String>>,
    /// Ignore patterns, either as one multi-line string or a list of patterns.
    pub ignore: Option<StringOrVec>,
    /// Paths to files that contain ignore patterns.
    #[serde(rename = "ignore-from-file")]
    pub ignore_from_file: Option<StringOrVec>,
    /// Locale identifier used by diagnostics.
    pub locale: Option<String>,
    /// Rule configuration table.
    pub rules: Option<RulesTable>,
    #[serde(flatten, default)]
    #[schemars(skip)]
    extra: BTreeMap<String, toml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
struct PyProjectToml {
    #[serde(default)]
    tool: PyProjectToolTable,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
struct PyProjectToolTable {
    ryl: Option<TomlConfig>,
}

/// A TOML field that accepts either one string or a list of strings.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(untagged, expecting = "a string or a list of strings")]
pub enum StringOrVec {
    One(String),
    Many(Vec<String>),
}

/// Rule severity override.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub enum RuleLevel {
    #[serde(rename = "error")]
    Error,
    #[serde(rename = "warning")]
    Warning,
}

/// Shorthand rule enable/disable syntax.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
pub enum RuleSwitch {
    #[serde(rename = "enable")]
    Enable,
    #[serde(rename = "disable")]
    Disable,
}

/// Common rule entry shape used by TOML config.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(rename = "RuleEntryFor{T}")]
#[serde(untagged)]
pub enum RuleEntry<T> {
    Bool(bool),
    Switch(RuleSwitch),
    Options(RuleOptions<T>),
}

/// Common rule fields plus rule-specific options.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[schemars(rename = "RuleOptionsFor{T}")]
#[serde(deny_unknown_fields)]
pub struct RuleOptions<T> {
    pub level: Option<RuleLevel>,
    pub ignore: Option<StringOrVec>,
    #[serde(rename = "ignore-from-file")]
    pub ignore_from_file: Option<StringOrVec>,
    #[serde(flatten)]
    pub specific: T,
}

/// Empty rule-specific table for rules that only support common fields.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoOptions {}

/// The deprecated `[fix]` table; its keys now live in `[lint]`.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FixTable {
    pub fixable: Option<Vec<FixableRuleSelector>>,
    pub unfixable: Option<Vec<FixRuleName>>,
}

/// A rule selector accepted by `lint.fixable`.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
pub enum FixableRuleSelector {
    #[serde(rename = "ALL")]
    All,
    #[serde(rename = "braces")]
    Braces,
    #[serde(rename = "brackets")]
    Brackets,
    #[serde(rename = "colons")]
    Colons,
    #[serde(rename = "commas")]
    Commas,
    #[serde(rename = "comments")]
    Comments,
    #[serde(rename = "comments-indentation")]
    CommentsIndentation,
    #[serde(rename = "document-end")]
    DocumentEnd,
    #[serde(rename = "document-start")]
    DocumentStart,
    #[serde(rename = "empty-lines")]
    EmptyLines,
    #[serde(rename = "hyphens")]
    Hyphens,
    #[serde(rename = "key-ordering")]
    KeyOrdering,
    #[serde(rename = "new-line-at-end-of-file")]
    NewLineAtEndOfFile,
    #[serde(rename = "new-lines")]
    NewLines,
    #[serde(rename = "octal-values")]
    OctalValues,
    #[serde(rename = "quoted-strings")]
    QuotedStrings,
    #[serde(rename = "schema-dependent-values")]
    SchemaDependentValues,
    #[serde(rename = "sequence-ordering")]
    SequenceOrdering,
    #[serde(rename = "trailing-spaces")]
    TrailingSpaces,
    #[serde(rename = "truthy")]
    Truthy,
    #[serde(rename = "yaml-directive")]
    YamlDirective,
}

/// A fixable rule name accepted by `lint.unfixable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub enum FixRuleName {
    #[serde(rename = "braces")]
    Braces,
    #[serde(rename = "brackets")]
    Brackets,
    #[serde(rename = "colons")]
    Colons,
    #[serde(rename = "commas")]
    Commas,
    #[serde(rename = "comments")]
    Comments,
    #[serde(rename = "comments-indentation")]
    CommentsIndentation,
    #[serde(rename = "document-end")]
    DocumentEnd,
    #[serde(rename = "document-start")]
    DocumentStart,
    #[serde(rename = "empty-lines")]
    EmptyLines,
    #[serde(rename = "hyphens")]
    Hyphens,
    #[serde(rename = "key-ordering")]
    KeyOrdering,
    #[serde(rename = "new-line-at-end-of-file")]
    NewLineAtEndOfFile,
    #[serde(rename = "new-lines")]
    NewLines,
    #[serde(rename = "octal-values")]
    OctalValues,
    #[serde(rename = "quoted-strings")]
    QuotedStrings,
    #[serde(rename = "schema-dependent-values")]
    SchemaDependentValues,
    #[serde(rename = "sequence-ordering")]
    SequenceOrdering,
    #[serde(rename = "trailing-spaces")]
    TrailingSpaces,
    #[serde(rename = "truthy")]
    Truthy,
    #[serde(rename = "yaml-directive")]
    YamlDirective,
}

/// A rule id, or `ALL` for every rule.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
pub enum RuleSelector {
    #[serde(rename = "ALL")]
    All,
    #[serde(rename = "anchors")]
    Anchors,
    #[serde(rename = "block-scalar-chomping")]
    BlockScalarChomping,
    #[serde(rename = "braces")]
    Braces,
    #[serde(rename = "brackets")]
    Brackets,
    #[serde(rename = "colons")]
    Colons,
    #[serde(rename = "commas")]
    Commas,
    #[serde(rename = "comments")]
    Comments,
    #[serde(rename = "comments-indentation")]
    CommentsIndentation,
    #[serde(rename = "document-end")]
    DocumentEnd,
    #[serde(rename = "document-start")]
    DocumentStart,
    #[serde(rename = "empty-lines")]
    EmptyLines,
    #[serde(rename = "empty-values")]
    EmptyValues,
    #[serde(rename = "float-values")]
    FloatValues,
    #[serde(rename = "hyphens")]
    Hyphens,
    #[serde(rename = "indentation")]
    Indentation,
    #[serde(rename = "key-duplicates")]
    KeyDuplicates,
    #[serde(rename = "key-ordering")]
    KeyOrdering,
    #[serde(rename = "line-length")]
    LineLength,
    #[serde(rename = "merge-keys")]
    MergeKeys,
    #[serde(rename = "new-line-at-end-of-file")]
    NewLineAtEndOfFile,
    #[serde(rename = "new-lines")]
    NewLines,
    #[serde(rename = "octal-values")]
    OctalValues,
    #[serde(rename = "quoted-strings")]
    QuotedStrings,
    #[serde(rename = "schema-dependent-values")]
    SchemaDependentValues,
    #[serde(rename = "sequence-ordering")]
    SequenceOrdering,
    #[serde(rename = "tags")]
    Tags,
    #[serde(rename = "schema")]
    Schema,
    #[serde(rename = "trailing-spaces")]
    TrailingSpaces,
    #[serde(rename = "truthy")]
    Truthy,
    #[serde(rename = "unicode-line-breaks")]
    UnicodeLineBreaks,
    #[serde(rename = "yaml-directive")]
    YamlDirective,
}

impl RuleSelector {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Anchors => "anchors",
            Self::BlockScalarChomping => "block-scalar-chomping",
            Self::Braces => "braces",
            Self::Brackets => "brackets",
            Self::Colons => "colons",
            Self::Commas => "commas",
            Self::Comments => "comments",
            Self::CommentsIndentation => "comments-indentation",
            Self::DocumentEnd => "document-end",
            Self::DocumentStart => "document-start",
            Self::EmptyLines => "empty-lines",
            Self::EmptyValues => "empty-values",
            Self::FloatValues => "float-values",
            Self::Hyphens => "hyphens",
            Self::Indentation => "indentation",
            Self::KeyDuplicates => "key-duplicates",
            Self::KeyOrdering => "key-ordering",
            Self::LineLength => "line-length",
            Self::MergeKeys => "merge-keys",
            Self::NewLineAtEndOfFile => "new-line-at-end-of-file",
            Self::NewLines => "new-lines",
            Self::OctalValues => "octal-values",
            Self::QuotedStrings => "quoted-strings",
            Self::SchemaDependentValues => "schema-dependent-values",
            Self::SequenceOrdering => "sequence-ordering",
            Self::Tags => "tags",
            Self::Schema => "schema",
            Self::TrailingSpaces => "trailing-spaces",
            Self::Truthy => "truthy",
            Self::UnicodeLineBreaks => "unicode-line-breaks",
            Self::YamlDirective => "yaml-directive",
        }
    }
}

/// A single `per-line-ignores` entry. Suppresses `rules` on source lines matching
/// `regex` (the whole physical line, unanchored) within files matching `path` (a
/// glob). All present fields must match (logical AND); at least one of `regex`/`path`
/// is required (validated in `validate_toml_config`), so an entry can't disable a rule
/// globally.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PerLineIgnore {
    pub regex: Option<String>,
    pub path: Option<String>,
    pub rules: Vec<RuleSelector>,
}

/// Built-in rule table for TOML config.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct RulesTable<
    Q = QuotedStringsOptions,
    K = KeyDuplicatesOptions,
    A = AnchorsOptions,
    C = NoOptions,
    H = HyphensOptions,
    M = CommentsOptions,
    O = KeyOrderingOptions,
    E = EmptyValuesOptions,
> {
    #[serde(rename = "ALL")]
    pub all: Option<RuleSwitch>,
    pub anchors: Option<RuleEntry<A>>,
    #[serde(rename = "block-scalar-chomping")]
    pub block_scalar_chomping: Option<RuleEntry<NoOptions>>,
    pub braces: Option<RuleEntry<BraceLikeOptions>>,
    pub brackets: Option<RuleEntry<BraceLikeOptions>>,
    pub colons: Option<RuleEntry<ColonsOptions>>,
    pub commas: Option<RuleEntry<CommasOptions>>,
    pub comments: Option<RuleEntry<M>>,
    #[serde(rename = "comments-indentation")]
    pub comments_indentation: Option<RuleEntry<C>>,
    #[serde(rename = "document-end")]
    pub document_end: Option<RuleEntry<DocumentPresenceOptions>>,
    #[serde(rename = "document-start")]
    pub document_start: Option<RuleEntry<DocumentPresenceOptions>>,
    #[serde(rename = "empty-lines")]
    pub empty_lines: Option<RuleEntry<EmptyLinesOptions>>,
    #[serde(rename = "empty-values")]
    pub empty_values: Option<RuleEntry<E>>,
    #[serde(rename = "float-values")]
    pub float_values: Option<RuleEntry<FloatValuesOptions>>,
    pub hyphens: Option<RuleEntry<H>>,
    pub indentation: Option<RuleEntry<IndentationOptions>>,
    #[serde(rename = "key-duplicates")]
    pub key_duplicates: Option<RuleEntry<K>>,
    #[serde(rename = "key-ordering")]
    pub key_ordering: Option<RuleEntry<O>>,
    #[serde(rename = "line-length")]
    pub line_length: Option<RuleEntry<LineLengthOptions>>,
    #[serde(rename = "merge-keys")]
    pub merge_keys: Option<RuleEntry<NoOptions>>,
    #[serde(rename = "new-line-at-end-of-file")]
    pub new_line_at_end_of_file: Option<RuleEntry<NoOptions>>,
    #[serde(rename = "new-lines")]
    pub new_lines: Option<RuleEntry<NewLinesOptions>>,
    #[serde(rename = "octal-values")]
    pub octal_values: Option<RuleEntry<OctalValuesOptions>>,
    #[serde(rename = "quoted-strings")]
    pub quoted_strings: Option<RuleEntry<Q>>,
    #[serde(rename = "schema-dependent-values")]
    pub schema_dependent_values: Option<RuleEntry<SchemaDependentValuesOptions>>,
    #[serde(rename = "sequence-ordering")]
    pub sequence_ordering: Option<RuleEntry<SequenceOrderingOptions>>,
    pub tags: Option<RuleEntry<TagsOptions>>,
    pub schema: Option<RuleEntry<SchemaOptions>>,
    #[serde(rename = "trailing-spaces")]
    pub trailing_spaces: Option<RuleEntry<NoOptions>>,
    pub truthy: Option<RuleEntry<TruthyOptions>>,
    #[serde(rename = "unicode-line-breaks")]
    pub unicode_line_breaks: Option<RuleEntry<NoOptions>>,
    #[serde(rename = "yaml-directive")]
    pub yaml_directive: Option<RuleEntry<DocumentPresenceOptions>>,
    #[serde(flatten, default)]
    #[schemars(skip)]
    extra: BTreeMap<String, toml::Value>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnchorsOptions {
    #[serde(rename = "forbid-undeclared-aliases")]
    pub forbid_undeclared_aliases: Option<bool>,
    #[serde(rename = "forbid-duplicated-anchors")]
    pub forbid_duplicated_anchors: Option<bool>,
    #[serde(rename = "forbid-unused-anchors")]
    pub forbid_unused_anchors: Option<bool>,
}

/// TOML anchor options include ryl-only policies excluded from YAML configuration.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TomlAnchorsOptions {
    #[serde(rename = "forbid-undeclared-aliases")]
    pub forbid_undeclared_aliases: Option<bool>,
    #[serde(rename = "forbid-duplicated-anchors")]
    pub forbid_duplicated_anchors: Option<bool>,
    #[serde(rename = "forbid-unused-anchors")]
    pub forbid_unused_anchors: Option<bool>,
    #[serde(rename = "forbid-ambiguous-anchor-alias-names")]
    pub forbid_ambiguous_anchor_alias_names: Option<bool>,
    #[serde(rename = "forbid-anchors-and-aliases")]
    pub forbid_anchors_and_aliases: Option<bool>,
    #[serde(rename = "forbid-aliases")]
    pub forbid_aliases: Option<bool>,
}

/// TOML-only `comments-indentation` options. yamllint's rule has none, so the YAML
/// config path keeps `NoOptions` and ryl's `allow-any-open-indent` is TOML-only.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CommentsIndentationOptions {
    #[serde(rename = "allow-any-open-indent")]
    pub allow_any_open_indent: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BraceLikeOptions {
    pub forbid: Option<ForbidSetting>,
    #[serde(rename = "min-spaces-inside")]
    pub min_spaces_inside: Option<i64>,
    #[serde(rename = "max-spaces-inside")]
    pub max_spaces_inside: Option<i64>,
    #[serde(rename = "min-spaces-inside-empty")]
    pub min_spaces_inside_empty: Option<i64>,
    #[serde(rename = "max-spaces-inside-empty")]
    pub max_spaces_inside_empty: Option<i64>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(untagged, expecting = "a boolean or \"non-empty\"")]
pub enum ForbidSetting {
    Bool(bool),
    Mode(ForbidMode),
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
pub enum ForbidMode {
    #[serde(rename = "non-empty")]
    NonEmpty,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ColonsOptions {
    #[serde(rename = "max-spaces-before")]
    pub max_spaces_before: Option<i64>,
    #[serde(rename = "max-spaces-after")]
    pub max_spaces_after: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CommasOptions {
    #[serde(rename = "max-spaces-before")]
    pub max_spaces_before: Option<i64>,
    #[serde(rename = "min-spaces-after")]
    pub min_spaces_after: Option<i64>,
    #[serde(rename = "max-spaces-after")]
    pub max_spaces_after: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CommentsOptions {
    #[serde(rename = "require-starting-space")]
    pub require_starting_space: Option<bool>,
    #[serde(rename = "ignore-shebangs")]
    pub ignore_shebangs: Option<bool>,
    #[serde(rename = "min-spaces-from-content")]
    pub min_spaces_from_content: Option<i64>,
}

/// TOML-only `comments` options: the yamllint three plus ryl's `max-spaces-from-content`.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TomlCommentsOptions {
    #[serde(rename = "require-starting-space")]
    pub require_starting_space: Option<bool>,
    #[serde(rename = "ignore-shebangs")]
    pub ignore_shebangs: Option<bool>,
    #[serde(rename = "min-spaces-from-content")]
    pub min_spaces_from_content: Option<i64>,
    #[serde(rename = "max-spaces-from-content")]
    pub max_spaces_from_content: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DocumentPresenceOptions {
    pub present: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EmptyLinesOptions {
    pub max: Option<i64>,
    #[serde(rename = "max-start")]
    pub max_start: Option<i64>,
    #[serde(rename = "max-end")]
    pub max_end: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EmptyValuesOptions {
    #[serde(rename = "forbid-in-block-mappings")]
    pub forbid_in_block_mappings: Option<bool>,
    #[serde(rename = "forbid-in-flow-mappings")]
    pub forbid_in_flow_mappings: Option<bool>,
    #[serde(rename = "forbid-in-block-sequences")]
    pub forbid_in_block_sequences: Option<bool>,
}

/// TOML-only `empty-values` options: the yamllint three plus ryl's `forbid-empty-keys`.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TomlEmptyValuesOptions {
    #[serde(rename = "forbid-in-block-mappings")]
    pub forbid_in_block_mappings: Option<bool>,
    #[serde(rename = "forbid-in-flow-mappings")]
    pub forbid_in_flow_mappings: Option<bool>,
    #[serde(rename = "forbid-in-block-sequences")]
    pub forbid_in_block_sequences: Option<bool>,
    #[serde(rename = "forbid-empty-keys")]
    pub forbid_empty_keys: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FloatValuesOptions {
    #[serde(rename = "require-numeral-before-decimal")]
    pub require_numeral_before_decimal: Option<bool>,
    #[serde(rename = "forbid-scientific-notation")]
    pub forbid_scientific_notation: Option<bool>,
    #[serde(rename = "forbid-nan")]
    pub forbid_nan: Option<bool>,
    #[serde(rename = "forbid-inf")]
    pub forbid_inf: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HyphensOptions {
    #[serde(rename = "max-spaces-after")]
    pub max_spaces_after: Option<i64>,
}

/// TOML-only `hyphens` options: the yamllint-compatible `max-spaces-after` plus ryl's
/// `dash-on-own-line`, which has no YAML-config equivalent.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TomlHyphensOptions {
    #[serde(rename = "max-spaces-after")]
    pub max_spaces_after: Option<i64>,
    #[serde(rename = "dash-on-own-line")]
    pub dash_on_own_line: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IndentationOptions {
    pub spaces: Option<SpacesSetting>,
    #[serde(rename = "indent-sequences")]
    pub indent_sequences: Option<IndentSequencesSetting>,
    #[serde(rename = "check-multi-line-strings")]
    pub check_multi_line_strings: Option<bool>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(untagged, expecting = "an integer or \"consistent\"")]
pub enum SpacesSetting {
    Int(i64),
    Mode(SpacesMode),
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
pub enum SpacesMode {
    #[serde(rename = "consistent")]
    Consistent,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(untagged, expecting = "a boolean, \"whatever\", or \"consistent\"")]
pub enum IndentSequencesSetting {
    Bool(bool),
    Mode(IndentSequencesMode),
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
pub enum IndentSequencesMode {
    #[serde(rename = "whatever")]
    Whatever,
    #[serde(rename = "consistent")]
    Consistent,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KeyDuplicatesOptions {
    #[serde(rename = "forbid-duplicated-merge-keys")]
    pub forbid_duplicated_merge_keys: Option<bool>,
}

/// `key-duplicates` options for TOML config. Extends the yamllint-compatible
/// surface with the ryl-only `check-canonical` and `forbid-merge-key-shadowing`
/// knobs (TOML-only, so future yamllint additions cannot clash with the YAML
/// schema; see `crate::config_schema::KeyDuplicatesOptions`).
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TomlKeyDuplicatesOptions {
    #[serde(rename = "forbid-duplicated-merge-keys")]
    pub forbid_duplicated_merge_keys: Option<bool>,
    #[serde(rename = "check-canonical")]
    pub check_canonical: Option<bool>,
    #[serde(rename = "forbid-merge-key-shadowing")]
    pub forbid_merge_key_shadowing: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KeyOrderingOptions {
    #[serde(rename = "ignored-keys")]
    pub ignored_keys: Option<Vec<String>>,
}

/// TOML-only `key-ordering` options: the yamllint-compatible `ignored-keys` plus ryl's
/// `orders`, which has no YAML-config equivalent.
#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TomlKeyOrderingOptions {
    #[serde(rename = "ignored-keys")]
    pub ignored_keys: Option<Vec<String>>,
    pub orders: Option<Vec<KeyOrderEntry>>,
}

/// A configured key order for the mappings that both `files` and `path` select.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KeyOrderEntry {
    /// Globs matched like `per-file-ignores` keys; `!` excludes.
    pub files: Vec<String>,
    /// `JSONPath` subset: `$`, `.name`, `['name']`, `[*]`, `.*`.
    pub path: String,
    pub keys: Vec<String>,
    pub unlisted: Option<Unlisted>,
}

/// Where keys missing from `keys` go: sorted after the listed keys, or kept in place.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Unlisted {
    Sort,
    Keep,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SequenceOrderingOptions {
    pub orders: Option<Vec<SequenceOrderEntry>>,
}

/// Sorts the sequences that `path` selects, in every file or those `files` match.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SequenceOrderEntry {
    /// Globs matched like `per-file-ignores` keys; `!` excludes.
    pub files: Option<Vec<String>>,
    /// `JSONPath` subset: `$`, `.name`, `['name']`, `[*]`, `.*`.
    pub path: String,
    /// The key whose value sorts a sequence of mappings.
    pub by: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TagsOptions {
    #[serde(rename = "forbid-unsafe-tags")]
    pub forbid_unsafe_tags: Option<bool>,
    #[serde(rename = "forbid-removed-types")]
    pub forbid_removed_types: Option<bool>,
    #[serde(rename = "allowed-tags")]
    pub allowed_tags: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SchemaOptions {
    pub directives: Option<bool>,
    pub schemas: Option<Vec<SchemaAssociation>>,
    pub pins: Option<std::collections::BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("oneOf" = json!([
    {"properties": {"path": {}}, "required": ["path"]},
    {"properties": {"url": {}}, "required": ["url"]}
])))]
pub struct SchemaAssociation {
    pub path: Option<String>,
    pub url: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LineLengthOptions {
    pub max: Option<i64>,
    #[serde(rename = "allow-non-breakable-words")]
    pub allow_non_breakable_words: Option<bool>,
    #[serde(rename = "allow-non-breakable-inline-mappings")]
    pub allow_non_breakable_inline_mappings: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NewLinesOptions {
    #[serde(rename = "type")]
    pub line_ending: Option<NewLinesType>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
pub enum NewLinesType {
    #[serde(rename = "unix")]
    Unix,
    #[serde(rename = "dos")]
    Dos,
    #[serde(rename = "platform")]
    Platform,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OctalValuesOptions {
    #[serde(rename = "forbid-implicit-octal")]
    pub forbid_implicit_octal: Option<bool>,
    #[serde(rename = "forbid-explicit-octal")]
    pub forbid_explicit_octal: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct SchemaDependentValuesOptions {
    pub forbid_timestamps: Option<bool>,
    pub forbid_sexagesimal: Option<bool>,
    pub forbid_underscored_numbers: Option<bool>,
    pub forbid_leading_zero_decimals: Option<bool>,
    pub forbid_single_letter_booleans: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QuotedStringsOptions {
    #[serde(rename = "quote-type")]
    pub quote_type: Option<QuoteType>,
    pub required: Option<QuotedStringsRequired>,
    #[serde(rename = "extra-required")]
    pub extra_required: Option<Vec<String>>,
    #[serde(rename = "extra-allowed")]
    pub extra_allowed: Option<Vec<String>>,
    #[serde(rename = "allow-quoted-quotes")]
    pub allow_quoted_quotes: Option<bool>,
    #[serde(rename = "check-keys")]
    pub check_keys: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TomlQuotedStringsOptions {
    #[serde(rename = "quote-type")]
    pub quote_type: Option<QuoteType>,
    pub required: Option<QuotedStringsRequired>,
    #[serde(rename = "extra-required")]
    pub extra_required: Option<Vec<String>>,
    #[serde(rename = "extra-required-flow")]
    pub extra_required_flow: Option<Vec<String>>,
    #[serde(rename = "extra-allowed")]
    pub extra_allowed: Option<Vec<String>>,
    #[serde(rename = "allow-quoted-quotes")]
    pub allow_quoted_quotes: Option<bool>,
    #[serde(rename = "allow-double-quotes-for-escaping")]
    pub allow_double_quotes_for_escaping: Option<bool>,
    #[serde(rename = "check-keys")]
    pub check_keys: Option<bool>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
pub enum QuoteType {
    #[serde(rename = "any")]
    Any,
    #[serde(rename = "single")]
    Single,
    #[serde(rename = "double")]
    Double,
    #[serde(rename = "consistent")]
    Consistent,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(untagged, expecting = "a boolean or \"only-when-needed\"")]
pub enum QuotedStringsRequired {
    Bool(bool),
    Mode(QuotedStringsRequiredMode),
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
pub enum QuotedStringsRequiredMode {
    #[serde(rename = "only-when-needed")]
    OnlyWhenNeeded,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TruthyOptions {
    #[serde(rename = "allowed-values")]
    pub allowed_values: Option<Vec<TruthyAllowedValue>>,
    #[serde(rename = "check-keys")]
    pub check_keys: Option<bool>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema)]
pub enum TruthyAllowedValue {
    #[serde(rename = "YES")]
    YesUpper,
    #[serde(rename = "Yes")]
    YesTitle,
    #[serde(rename = "yes")]
    YesLower,
    #[serde(rename = "NO")]
    NoUpper,
    #[serde(rename = "No")]
    NoTitle,
    #[serde(rename = "no")]
    NoLower,
    #[serde(rename = "TRUE")]
    TrueUpper,
    #[serde(rename = "True")]
    TrueTitle,
    #[serde(rename = "true")]
    TrueLower,
    #[serde(rename = "FALSE")]
    FalseUpper,
    #[serde(rename = "False")]
    FalseTitle,
    #[serde(rename = "false")]
    FalseLower,
    #[serde(rename = "ON")]
    OnUpper,
    #[serde(rename = "On")]
    OnTitle,
    #[serde(rename = "on")]
    OnLower,
    #[serde(rename = "OFF")]
    OffUpper,
    #[serde(rename = "Off")]
    OffTitle,
    #[serde(rename = "off")]
    OffLower,
}

/// # Panics
/// Panics if schemars stops emitting an object schema root for `TomlConfig`.
#[must_use]
pub fn schema() -> Schema {
    let mut schema = schema_for!(TomlConfig);
    // schemars can't emit `additionalProperties: false` on the root (the flattened `extra`
    // catch-all is skipped), so set it here so editors flag the same top-level typos the
    // CLI's `validate_toml_config` rejects.
    schema
        .as_object_mut()
        .expect("schema root should be an object")
        .insert("additionalProperties".to_string(), Value::Bool(false));
    schema
}

/// # Panics
/// Panics if schemars stops emitting an object schema root for `YamlConfig`.
#[must_use]
pub fn yaml_schema() -> Schema {
    let mut schema = schema_for!(YamlConfig);
    let root = schema
        .as_object_mut()
        .expect("schema root should be an object");
    root.entry("allOf").or_insert_with(|| {
        json!([
            {
                "not": {
                    "required": ["ignore", "ignore-from-file"]
                }
            }
        ])
    });
    prune_ryl_only_rules(root);
    schema
}

/// Remove the ryl-only rule properties (and any `$defs` they leave unreferenced) from the
/// generated YAML schema, so it advertises only the yamllint-compatible rule surface. The
/// rules are still rejected at parse time; see `crate::rules::RYL_ONLY_RULE_IDS`.
fn prune_ryl_only_rules(root: &mut serde_json::Map<String, Value>) {
    // Only the rules-table definition carries rule-id-named properties, so dropping the
    // ryl-only ids from every definition's `properties` targets it without depending on
    // schemars' generated definition name.
    let defs = root
        .get_mut("$defs")
        .and_then(Value::as_object_mut)
        .expect("generated YAML schema always has a $defs table");
    for def in defs.values_mut() {
        if let Some(properties) =
            def.get_mut("properties").and_then(Value::as_object_mut)
        {
            for rule in crate::rules::RYL_ONLY_RULE_IDS.into_iter().chain(["ALL"]) {
                properties.remove(rule);
            }
        }
    }
    remove_unreferenced_defs(root);
}

/// Drop `$defs` entries no longer reachable by any `$ref`, iterating until the
/// set is stable so reference chains collapse fully.
fn remove_unreferenced_defs(root: &mut serde_json::Map<String, Value>) {
    loop {
        let mut referenced = std::collections::BTreeSet::new();
        for value in root.values() {
            collect_defs_refs(value, &mut referenced);
        }
        let defs = root
            .get_mut("$defs")
            .and_then(Value::as_object_mut)
            .expect("generated YAML schema always has a $defs table");
        let orphans: Vec<String> = defs
            .keys()
            .filter(|name| !referenced.contains(name.as_str()))
            .cloned()
            .collect();
        if orphans.is_empty() {
            return;
        }
        for orphan in orphans {
            defs.remove(&orphan);
        }
    }
}

fn collect_defs_refs(
    value: &Value,
    referenced: &mut std::collections::BTreeSet<String>,
) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if key == "$ref" {
                    let name = child
                        .as_str()
                        .and_then(|reference| reference.strip_prefix("#/$defs/"))
                        .expect("schema $ref always targets a local $defs entry");
                    referenced.insert(name.to_string());
                } else {
                    collect_defs_refs(child, referenced);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_defs_refs(item, referenced);
            }
        }
        _ => {}
    }
}

/// Deserialize TOML config text into the typed schema model. When `pyproject` is true,
/// extracts `[tool.ryl]` and returns `Ok(None)` when the section is absent.
///
/// # Errors
/// Returns an error if the TOML cannot be parsed into the typed config model.
pub fn parse_toml_config_str(
    input: &str,
    pyproject: bool,
) -> Result<Option<TomlConfig>, String> {
    // Rules must be explicitly enabled, so an empty config (which enables none) is
    // rejected. An empty `[tool.ryl]` table is a present-but-empty config (an error),
    // distinct from an *absent* `[tool.ryl]`, which `toml_document_is_empty` reports as
    // non-empty so discovery keeps looking. Checking the raw document stays correct as
    // `TomlConfig` gains fields.
    if toml_document_is_empty(input, pyproject) {
        return Err("invalid config: configuration is empty".to_string());
    }

    if pyproject {
        return toml::from_str::<PyProjectToml>(input)
            .map(|doc| doc.tool.ryl)
            .map_err(|err| toml_error_text(err, Some(input)));
    }

    toml::from_str::<TomlConfig>(input)
        .map(Some)
        .map_err(|err| toml_error_text(err, Some(input)))
}

/// toml's `Display` is a multi-line snippet; stderr errors must stay on one line.
fn toml_error_text(mut err: toml::de::Error, input: Option<&str>) -> String {
    let location = err
        .span()
        .zip(input)
        .map_or_else(String::new, |(span, input)| {
            let before = input.get(..span.start).unwrap_or(input);
            let line = before.matches('\n').count() + 1;
            let column =
                before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
            format!("TOML parse error at line {line}, column {column}: ")
        });
    err.set_input(None);
    let text = err.to_string();
    let keys = text.strip_prefix(err.message()).unwrap_or_default().trim();
    let separator = if keys.is_empty() { "" } else { " " };
    let prefix = if keys
        .strip_prefix("in `")
        .is_some_and(|path| path.starts_with("rules.") || path.contains(".rules."))
    {
        "invalid config"
    } else {
        "failed to parse config data"
    };
    format!("{prefix}: {location}{}{separator}{keys}", err.message())
}

/// Whether the relevant TOML table has no entries: the whole document for a standalone
/// config, or the `[tool.ryl]` subtable for `pyproject.toml`. A document that fails to
/// parse is not empty (so the real parse error surfaces); an absent `[tool.ryl]` likewise.
fn toml_document_is_empty(input: &str, pyproject: bool) -> bool {
    ryl_table(input, pyproject).is_some_and(|table| table.is_empty())
}

fn ryl_table(input: &str, pyproject: bool) -> Option<toml::Table> {
    let table = input.parse::<toml::Table>().ok()?;
    if !pyproject {
        return Some(table);
    }
    table
        .get("tool")
        .and_then(|tool| tool.get("ryl"))
        .and_then(toml::Value::as_table)
        .cloned()
}

/// The `[format]` keys a TOML config sets explicitly.
pub(crate) fn format_keys(input: &str, pyproject: bool) -> BTreeSet<String> {
    ryl_table(input, pyproject)
        .as_ref()
        .and_then(|table| table.get("format"))
        .and_then(toml::Value::as_table)
        .map_or_default(|format| format.keys().cloned().collect())
}

/// # Errors
/// Returns an error if the typed TOML config violates semantic rules not captured by
/// deserialization alone.
pub fn validate_toml_config(config: &TomlConfig) -> Result<(), String> {
    if let Some(format) = &config.format {
        validation::validate_prose(&format.prose)?;
    }
    if config.format.as_ref().is_some_and(|format| {
        format.fold_long_lines.is_some() && format.prose_wrap.is_some()
    }) {
        return Err("invalid config: `format.prose-wrap` and `format.fold-long-lines` cannot be used together; remove `fold-long-lines` to use `prose-wrap`".to_string());
    }
    if config.extra.contains_key("extends") {
        return Err(
            "invalid config: extends is not supported in TOML configuration"
                .to_string(),
        );
    }

    if config.extra.contains_key("yaml-files") {
        return Err(
            "invalid config: `yaml-files` is not valid in TOML; use `[files]` with \
             `yaml = [...]` instead"
                .to_string(),
        );
    }

    // Top-level keys can't use `deny_unknown_fields` (serde forbids it alongside the
    // flattened `extra`), so the strictness the nested tables get is enforced manually
    // here. `extends`/`yaml-files` are handled above.
    if !config.extra.is_empty() {
        let keys = config
            .extra
            .keys()
            .map(|key| format!("`{key}`"))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "invalid config: unrecognised TOML configuration key(s): {keys}"
        ));
    }

    let lint = config.merged_lint();
    if let Some(entries) = lint.per_line_ignores.as_deref() {
        validation::validate_per_line_ignores(entries)?;
    }

    if let Some(output) = config.output.as_ref() {
        validate_output_table(output)?;
    }

    validation::validate_comments_rule(
        lint.rules
            .as_ref()
            .and_then(|rules| rules.comments.as_ref()),
    )?;
    let (exclude, exclude_from_file) = config.merged_exclude();
    reject_both(
        ("exclude", exclude),
        ("exclude-from-file", exclude_from_file),
    )?;
    lint.rules.as_ref().map_or(Ok(()), RulesTable::validate)
}

/// Reject an empty `path` in an `[output.<format>]` table: it is neither a file
/// (`File::create("")` fails) nor stdout (`"-"`), so it is a config error, not a no-op.
fn validate_output_table(output: &OutputTable) -> Result<(), String> {
    for (name, destination) in output.entries() {
        if let Some(destination) = destination
            && destination.path.as_deref() == Some("")
        {
            return Err(format!(
                "invalid config: output.{name}.path must not be empty (omit it for the \
                 default stream, or use \"-\" for stdout)"
            ));
        }
    }
    Ok(())
}

/// # Errors
/// Returns an error if the typed YAML config violates semantic rules not captured by
/// deserialization alone.
pub fn validate_yaml_config(config: &YamlConfig) -> Result<(), String> {
    reject_both(
        ("ignore", config.ignore.as_ref()),
        ("ignore-from-file", config.ignore_from_file.as_ref()),
    )?;
    config.rules.as_ref().map_or(Ok(()), RulesTable::validate)
}

fn reject_both(
    (patterns_key, patterns): (&str, Option<&StringOrVec>),
    (from_file_key, from_file): (&str, Option<&StringOrVec>),
) -> Result<(), String> {
    if patterns.is_some() && from_file.is_some() {
        return Err(format!(
            "invalid config: {patterns_key} and {from_file_key} keys cannot be used together"
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Default)]
pub struct NormalizedFixConfig {
    pub fixable: Vec<FixableRuleSelector>,
    pub unfixable: Vec<FixRuleName>,
}

#[derive(Debug, Clone, Default)]
pub struct NormalizedConfig {
    pub strict: Option<bool>,
    pub cache_dir: Option<String>,
    pub ignore_patterns: Option<Vec<String>>,
    pub ignore_from_files: Option<Vec<String>>,
    pub per_file_ignores: BTreeMap<String, Vec<String>>,
    pub per_line_ignores: Vec<NormalizedPerLineIgnore>,
    pub yaml_file_patterns: Option<Vec<String>>,
    pub markdown_file_patterns: Option<Vec<String>>,
    pub markdown: Option<NormalizedMarkdown>,
    pub output: Option<OutputTable>,
    pub locale: Option<String>,
    pub line_length: Option<NonZeroU16>,
    pub indent_width: Option<NonZeroU8>,
    pub target_version: Option<TargetVersion>,
    pub unsafe_fix: UnsafeFixConfig,
    pub fix: Option<NormalizedFixConfig>,
    pub rules: BTreeMap<String, YamlOwned>,
    pub rules_from_all: Vec<&'static str>,
}

/// Which unsafe fixes apply, and which reading of an undeclared document they keep.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnsafeFixConfig {
    pub unsafe_fixes: Option<bool>,
    pub extend_safe_fixes: Vec<UnsafeFixRule>,
    pub source_version: Option<SourceVersion>,
}

#[derive(Debug, Clone, Default)]
pub struct NormalizedMarkdown {
    pub front_matter: Option<bool>,
    pub fenced_blocks: Option<bool>,
}

/// Post-parse form of one `per-line-ignores` entry. `rules` holds rule ids or the literal
/// `"ALL"`; the regex/glob are compiled later in `config.rs`.
#[derive(Debug, Clone, Default)]
pub struct NormalizedPerLineIgnore {
    pub regex: Option<String>,
    pub path: Option<String>,
    pub rules: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ParsedYamlConfig {
    pub extends: Vec<String>,
    pub normalized: NormalizedConfig,
}

#[must_use]
fn load_ignore_patterns(node: &YamlOwned) -> Vec<String> {
    parse_string_items(node, patterns_from_scalar)
}

#[must_use]
fn load_ignore_from_files(node: &YamlOwned) -> Vec<String> {
    parse_string_items(node, |value| vec![value.to_owned()])
}

pub(super) fn patterns_from_scalar(value: &str) -> Vec<String> {
    value
        .lines()
        .map(|line| line.trim_end_matches(['\r']))
        .filter(|line| !line.trim().is_empty())
        .map(std::string::ToString::to_string)
        .collect()
}

fn parse_string_items(
    node: &YamlOwned,
    map: impl Fn(&str) -> Vec<String>,
) -> Vec<String> {
    if let Some(seq) = node.as_sequence() {
        let mut values = Vec::with_capacity(seq.len());
        for item in seq {
            let text = item
                .as_str()
                .expect("typed config validation should guarantee string items");
            values.extend(map(text));
        }
        return values;
    }

    let text = node
        .as_str()
        .expect("typed config validation should guarantee string or sequence values");
    map(text)
}

/// TOML rejects an unknown key structurally, while the yamllint-compatible YAML path
/// tolerates one, so every ryl-native top-level key has to be listed here to be caught.
/// `files` carries its YAML spelling because "use TOML" would be the wrong fix for it.
const TOML_ONLY_CONFIG_KEYS: [(&str, Option<&str>); 8] = [
    ("files", Some("`yaml-files`")),
    ("fix", None),
    ("format", None),
    ("lint", None),
    ("markdown", None),
    ("output", None),
    ("per-file-ignores", None),
    ("per-line-ignores", None),
];

pub(crate) fn parse_yaml_config(doc: &YamlOwned) -> Result<ParsedYamlConfig, String> {
    if doc.as_mapping().is_none() {
        return Err("invalid config: not a mapping".to_string());
    }

    if let Some((key, yaml_spelling)) = TOML_ONLY_CONFIG_KEYS
        .into_iter()
        .find(|(key, _)| doc.as_mapping_get(key).is_some())
    {
        return Err(yaml_spelling.map_or_else(
            || format!("invalid config: {key} is only supported in TOML configuration"),
            |spelling| {
                format!(
                    "invalid config: `{key}` is not valid in yamllint-compatible YAML \
                     config; use {spelling} instead"
                )
            },
        ));
    }

    if doc
        .as_mapping_get("rules")
        .is_some_and(|rules| rules.as_mapping_get("ALL").is_some())
    {
        return Err(
            "invalid config: rules.ALL is only supported in TOML configuration"
                .to_string(),
        );
    }

    let typed = parse_typed_yaml_config(doc)?;
    validate_yaml_config(&typed)?;

    let normalized = normalize_typed_yaml_config(doc, &typed);
    if let Some(rule) = normalized
        .rules
        .keys()
        .find(|name| crate::rules::RYL_ONLY_RULE_IDS.contains(&name.as_str()))
    {
        return Err(format!(
            "invalid config: `{rule}` is a ryl-only rule and is not available in \
             yamllint-compatible YAML config; configure it in TOML (`[lint.rules.{rule}]`)"
        ));
    }

    Ok(ParsedYamlConfig {
        extends: typed.extends.iter().cloned().collect(),
        normalized,
    })
}

fn parse_typed_yaml_config(doc: &YamlOwned) -> Result<YamlConfig, String> {
    let mut map = MappingOwned::new();
    for (key, value) in doc.as_mapping().expect(
        "parse_yaml_config should only call parse_typed_yaml_config for mappings",
    ) {
        map.insert(key.clone(), value.clone());
    }
    let value = yaml_owned_to_toml_value(&YamlOwned::Mapping(map))
        .map_err(|err| format!("failed to parse config data: {err}"))?;
    value
        .try_into::<YamlConfig>()
        .map_err(|err| toml_error_text(err, None))
}

fn normalize_typed_yaml_config(
    doc: &YamlOwned,
    config: &YamlConfig,
) -> NormalizedConfig {
    let mut normalized = serialization::normalize_yaml_config(config);
    normalized.ignore_patterns = doc.as_mapping_get("ignore").map(load_ignore_patterns);
    normalized
}

#[must_use]
pub(crate) fn yaml_rule_level(node: &YamlOwned) -> Option<RuleLevel> {
    if let Some(text) = node.as_str() {
        return if text == "disable" {
            None
        } else {
            Some(RuleLevel::Error)
        };
    }

    if let Some(flag) = node.as_bool() {
        return flag.then_some(RuleLevel::Error);
    }

    node.as_mapping()
        .and_then(|map| {
            map.iter().find_map(|(key, value)| {
                if key.as_str() != Some("level") {
                    return None;
                }
                Some(if value.as_str() == Some("warning") {
                    RuleLevel::Warning
                } else {
                    RuleLevel::Error
                })
            })
        })
        .or(Some(RuleLevel::Error))
}

#[must_use]
pub(crate) fn yaml_rule_filter_patterns(
    node: &YamlOwned,
) -> Option<(Vec<String>, Vec<String>)> {
    let map = node.as_mapping()?;
    let ignore = map
        .iter()
        .find_map(|(key, value)| (key.as_str() == Some("ignore")).then_some(value))
        .map_or_default(load_ignore_patterns);
    let ignore_from_files = map
        .iter()
        .find_map(|(key, value)| {
            (key.as_str() == Some("ignore-from-file")).then_some(value)
        })
        .map_or_default(load_ignore_from_files);
    Some((ignore, ignore_from_files))
}

/// # Panics
/// Panics if serializing the generated schema unexpectedly fails.
#[must_use]
pub fn schema_value() -> Value {
    serialized_schema_value(schema())
}

/// # Panics
/// Panics if serializing the generated schema unexpectedly fails.
#[must_use]
pub fn yaml_schema_value() -> Value {
    serialized_schema_value(yaml_schema())
}

/// # Panics
/// Panics if serializing the generated schema unexpectedly fails.
#[must_use]
pub fn schema_string_pretty() -> String {
    serialized_schema_string_pretty(&schema())
}

/// # Panics
/// Panics if serializing the generated schema unexpectedly fails.
#[must_use]
pub fn yaml_schema_string_pretty() -> String {
    serialized_schema_string_pretty(&yaml_schema())
}

fn serialized_schema_value(schema: Schema) -> Value {
    serde_json::to_value(schema).expect("serializing generated schema should succeed")
}

fn serialized_schema_string_pretty(schema: &Schema) -> String {
    serde_json::to_string_pretty(schema)
        .expect("serializing generated schema should succeed")
}
