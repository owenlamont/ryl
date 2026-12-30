use std::path::PathBuf;

use clap::{Parser, ValueEnum};
use ryl::cli_support::CliConfigFlags;
use ryl::migrate::MigrationSource;
use ryl::rules::ALL_RULE_IDS;

use crate::cli::cache;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum CliFormat {
    Auto,
    Standard,
    Colored,
    Github,
    Parsable,
    Junit,
    Gitlab,
    Sarif,
}

#[derive(Parser, Debug)]
#[command(
    name = "ryl",
    version,
    about = "Fast YAML linter and formatter",
    // The `--migrate-*` sub-flags require at least one migration trigger.
    group(clap::ArgGroup::new("migrate_mode")
        .args(["migrate_configs", "migrate_user_config", "migrate_directives"])
        .multiple(true)),
    group(clap::ArgGroup::new("project_migration")
        .args(["migrate_configs", "migrate_directives"])
        .multiple(true)),
    group(clap::ArgGroup::new("config_migration")
        .args(["migrate_configs", "migrate_user_config"])
        .multiple(true))
)]
#[command(args_conflicts_with_subcommands = true)]
// These are independent toggles, not state better modeled as an enum.
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct Cli {
    #[command(flatten)]
    pub lint_args: LintArgs,

    // These print-and-exit meta-actions are `exclusive` so combining them with a lint/fix
    // request is a usage error. `--migrate-configs` is not exclusive: it combines with its
    // `requires`-bound `--migrate-*` sub-flags.
    /// Print the JSON Schema for ryl TOML config and exit
    #[arg(
        long = "print-toml-config-schema",
        default_value_t = false,
        exclusive = true
    )]
    pub print_toml_config_schema: bool,

    /// Print the JSON Schema for yamllint-compatible YAML config and exit (deprecated)
    #[arg(
        long = "print-yaml-config-schema",
        default_value_t = false,
        exclusive = true
    )]
    pub print_yaml_config_schema: bool,

    /// Import linter/formatter configs into .ryl.toml and move deprecated ryl TOML keys
    #[arg(long = "migrate-configs", default_value_t = false)]
    pub migrate_configs: bool,

    /// Convert legacy user-global config into ryl.toml or move deprecated TOML keys
    #[arg(long = "migrate-user-config", default_value_t = false)]
    pub migrate_user_config: bool,

    /// Preview source suppression comment conversion; --migrate-write applies edits
    #[arg(long = "migrate-directives", default_value_t = false)]
    pub migrate_directives: bool,

    /// Print a shell completion script for SHELL and exit
    #[arg(
        long = "generate-completions",
        value_name = "SHELL",
        value_enum,
        exclusive = true
    )]
    pub generate_completions: Option<clap_complete::Shell>,

    #[command(flatten)]
    pub migrate: MigrateFlags,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

/// Subcommands; none (bare `ryl <paths>`) lints, like `check`. A bare subcommand token
/// (`check`/`format`/`init`/`self`/`server`) resolves to the subcommand, so lint a path of
/// that name with `ryl check <name>`.
#[derive(clap::Subcommand, Debug)]
pub(crate) enum Commands {
    /// Lint YAML inputs (the explicit form of bare `ryl <paths>`)
    Check(LintArgs),
    /// Format YAML inputs in place
    Format(FormatArgs),
    /// Write a starter .ryl.toml in the current directory
    Init {
        /// Starter ruleset to write
        #[arg(long, value_enum, default_value = "default", value_name = "NAME")]
        preset: ryl::config::init::Preset,
    },
    /// Manage this ryl installation
    #[cfg(feature = "schema-network")]
    #[command(name = "self", subcommand)]
    SelfCommand(SelfCommand),
    /// Run the language server (LSP) over stdio for editor integration
    #[cfg(feature = "lsp")]
    Server(SchemaNetworkArgs),
}

#[cfg(feature = "schema-network")]
#[derive(clap::Subcommand, Debug)]
pub(crate) enum SelfCommand {
    /// Update a ryl installed by install.sh or install.ps1 to the latest release
    Update,
}

/// The lint pass arguments, flattened both at the top level (bare `ryl <paths>`) and under
/// `ryl check`, so the two forms are byte-for-byte equivalent.
#[derive(clap::Args, Debug, Default)]
pub(crate) struct LintArgs {
    #[command(flatten)]
    pub schema_network: SchemaNetworkArgs,
    #[arg(skip)]
    pub format_only: bool,
    #[command(flatten)]
    pub source: SourceArgs,

    /// Output format (auto, standard, colored, github, parsable, junit, gitlab, sarif). Repeatable:
    /// each `--output-format` may be followed by an `--output-file` to send that format to a
    /// file, so console and report artifacts can be produced together.
    #[arg(
        short = 'f',
        long = "output-format",
        visible_alias = "format",
        value_enum
    )]
    pub format: Vec<CliFormat>,

    /// Destination for the preceding `--output-format` (a path, or `-` for stdout).
    /// Repeatable; each binds to the most recent `--output-format`. Default stream
    /// otherwise: stderr for the console formats, stdout for reports.
    #[arg(
        short = 'o',
        long = "output-file",
        value_name = "FILE",
        conflicts_with = "diff"
    )]
    pub output_file: Vec<PathBuf>,

    #[command(flatten)]
    pub lint: LintFlags,
}

#[derive(clap::Args, Debug, Default)]
pub(crate) struct SchemaNetworkArgs {
    /// Grant an exact HTTPS origin for schema retrieval; repeatable
    #[arg(long = "schema-allow-origin", value_name = "ORIGIN")]
    allowed_origins: Vec<String>,
    /// Look up a schema for each file by its name in ryl's built-in list, and fetch it;
    /// needs the `schema` rule on
    #[arg(long)]
    schema_store: bool,
    /// Use cached schemas without DNS or HTTP
    #[arg(long)]
    offline: bool,
    /// Suppress schema download progress
    #[arg(long)]
    no_progress: bool,
}

impl SchemaNetworkArgs {
    pub fn configure(&self, no_cache: bool) {
        ryl::rules::schema::net::configure(ryl::rules::schema::net::Options {
            allowed_origins: self.allowed_origins.clone(),
            offline: self.offline,
            no_progress: self.no_progress,
            no_cache,
            schema_store: self.schema_store,
        });
    }
}

/// The inputs and config selection shared by `check` and `format`.
#[derive(clap::Args, Debug, Default, Clone)]
pub(crate) struct SourceArgs {
    /// One or more paths: files and/or directories, or `-` to read from stdin
    #[arg(value_name = "PATH_OR_FILE")]
    pub inputs: Vec<PathBuf>,

    /// Filename used for diagnostics, config discovery, and yaml-files matching when reading stdin
    #[arg(long = "stdin-filename", value_name = "FILE")]
    pub stdin_filename: Option<PathBuf>,

    /// Path to configuration file (TOML, or deprecated yamllint YAML)
    #[arg(short = 'c', long = "config-file", value_name = "FILE")]
    pub config_file: Option<PathBuf>,

    /// Inline configuration data (TOML, or deprecated yamllint YAML)
    #[arg(short = 'd', long = "config-data", value_name = "DATA")]
    pub config_data: Option<String>,

    /// Disable lint rules (comma-separated IDs, or ALL); for format, only suppress
    /// conflict warnings
    #[arg(
        long = "disable",
        value_name = "RULES",
        value_delimiter = ',',
        value_parser = parse_rule_selector,
        action = clap::ArgAction::Set,
        num_args = 1
    )]
    disable: Vec<&'static str>,

    /// Replace config exclusions with comma-separated gitignore-style globs, relative to cwd
    #[arg(
        long = "exclude",
        value_name = "GLOBS",
        value_delimiter = ',',
        action = clap::ArgAction::Set,
        num_args = 1
    )]
    exclude: Option<Vec<String>>,

    /// Disable reads and writes for both the file result cache and the schema cache
    #[arg(long = "no-cache", default_value_t = false)]
    pub no_cache: bool,

    /// Directory for the on-disk result cache
    #[arg(long = "cache-dir", value_name = "PATH")]
    cache_dir: Option<PathBuf>,
}

impl SourceArgs {
    pub fn cache_settings(&self) -> cache::Settings {
        cache::Settings::new(self.no_cache, self.cache_dir.clone())
    }
}

#[derive(clap::Args, Debug)]
#[expect(clippy::struct_excessive_bools, reason = "one field per CLI flag")]
pub(crate) struct FormatArgs {
    #[command(flatten)]
    pub source: SourceArgs,

    /// Write nothing; exit 1 if any file would be reformatted or cannot be formatted
    #[arg(long = "check", default_value_t = false, conflicts_with = "diff")]
    pub check: bool,

    /// Print a unified diff of the formatting changes instead of writing them; exits 1 if any
    /// file would change or cannot be formatted
    #[arg(long = "diff", default_value_t = false)]
    pub diff: bool,

    /// Output format for the files `--check` would reformat; overrides `[output]`
    #[arg(long = "output-format", value_enum)]
    pub output_format: Option<CliFormat>,

    /// Format inputs as Markdown (embedded YAML front matter and fenced yaml/yml
    /// blocks) using default globs, without configuring `[files].markdown`
    #[arg(long = "markdown", default_value_t = false)]
    pub markdown: bool,

    /// Suppress configuration and deprecation warnings
    #[arg(long = "no-warnings", default_value_t = false)]
    pub no_warnings: bool,
}

#[derive(clap::Args, Debug, Default)]
pub(crate) struct LintFlags {
    #[command(flatten)]
    pub fix: FixFlags,

    #[command(flatten)]
    pub compatibility: CompatibilityLintFlags,

    /// Lint inputs as Markdown (embedded YAML front matter and fenced yaml/yml
    /// blocks) using default globs, without configuring `[files].markdown`
    #[arg(long = "markdown", default_value_t = false)]
    pub markdown: bool,

    /// Lint with exactly these rules (comma-separated ids, or ALL), replacing the
    /// config's selection; works without a config file
    #[arg(
        long = "enable",
        value_name = "RULES",
        value_delimiter = ',',
        value_parser = parse_rule_selector,
        conflicts_with = "list_files"
    )]
    pub enable: Vec<&'static str>,
}

fn parse_rule_selector(value: &str) -> Result<&'static str, String> {
    std::iter::once("ALL")
        .chain(ALL_RULE_IDS)
        .find(|id| *id == value)
        .ok_or_else(|| ryl::config::unknown_rule_error(value))
}

pub(crate) fn cli_config_flags(args: &LintArgs) -> CliConfigFlags {
    let enable = &args.lint.enable;
    let all = enable.contains(&"ALL");
    CliConfigFlags {
        format_only: args.format_only,
        markdown: args.lint.markdown,
        enable: (!enable.is_empty()).then(|| {
            if all {
                ALL_RULE_IDS.to_vec()
            } else {
                enable.clone()
            }
        }),
        from_all: (ALL_RULE_IDS.into_iter())
            .filter(|rule| all && !enable.contains(rule))
            .collect(),
        disable: if args.source.disable.contains(&"ALL") {
            ALL_RULE_IDS.to_vec()
        } else {
            args.source.disable.clone()
        },
        exclude: args.source.exclude.clone(),
        unsafe_fixes: match (args.lint.fix.unsafe_fixes, args.lint.fix.no_unsafe_fixes)
        {
            (true, _) => Some(true),
            (_, true) => Some(false),
            _ => None,
        },
    }
}

#[derive(clap::Args, Debug, Default)]
#[expect(clippy::struct_excessive_bools, reason = "one field per CLI flag")]
pub(crate) struct FixFlags {
    /// Apply safe fixes in place before reporting remaining diagnostics
    #[arg(long = "fix", default_value_t = false)]
    pub fix: bool,

    /// Print a unified diff of the safe fixes to stdout instead of writing them;
    /// never modifies files and exits 1 if any file would change
    #[arg(long = "diff", default_value_t = false, conflicts_with = "fix")]
    pub diff: bool,

    /// Include fixes that may change a value's meaning; overrides `unsafe-fixes`
    #[arg(long = "unsafe-fixes", conflicts_with = "no_unsafe_fixes")]
    unsafe_fixes: bool,

    /// Leave out unsafe fixes and their hint, overriding `unsafe-fixes`
    #[arg(long = "no-unsafe-fixes")]
    no_unsafe_fixes: bool,
}

#[derive(clap::Args, Debug, Default)]
#[expect(clippy::struct_excessive_bools, reason = "one field per CLI flag")]
pub(crate) struct CompatibilityLintFlags {
    /// List the files that would be linted (one per line), then exit
    #[arg(long = "list-files", default_value_t = false)]
    pub list_files: bool,

    /// Return exit code 2 when only lint warnings (no errors) are found
    #[arg(short = 's', long = "strict", conflicts_with = "no_strict")]
    pub strict: bool,

    /// Allow warning-only runs to succeed, overriding `lint.strict`
    #[arg(long = "no-strict")]
    pub no_strict: bool,

    /// Suppress lint, configuration, and deprecation warnings
    #[arg(long = "no-warnings", default_value_t = false)]
    pub no_warnings: bool,
}

impl CompatibilityLintFlags {
    pub fn strict(&self, config_strict: bool) -> bool {
        self.strict || (!self.no_strict && config_strict)
    }
}

#[derive(clap::Args, Debug, Default)]
pub(crate) struct MigrateFlags {
    /// Select a source tool; formatter config imports keep colocated yamllint settings
    #[arg(long = "migrate-from", value_enum, requires = "project_migration")]
    pub from: Option<MigrationSource>,

    /// Directory or file to migrate (default: .)
    #[arg(
        long = "migrate-root",
        value_name = "PATH",
        requires = "project_migration"
    )]
    pub root: Option<PathBuf>,

    /// Apply config and source-comment changes (otherwise preview only)
    #[arg(
        long = "migrate-write",
        default_value_t = false,
        requires = "migrate_mode"
    )]
    pub write: bool,

    /// Print generated TOML to stdout during migration
    #[arg(
        long = "migrate-stdout",
        default_value_t = false,
        requires = "migrate_mode"
    )]
    pub stdout: bool,

    /// Rename source YAML configs or back up rewritten TOML by appending this suffix
    #[arg(
        long = "migrate-rename-old",
        value_name = "SUFFIX",
        conflicts_with = "delete_old",
        requires_all = ["write", "config_migration"]
    )]
    pub rename_old: Option<String>,

    /// Delete source YAML configs after migration; rewritten TOML is kept
    #[arg(
        long = "migrate-delete-old",
        default_value_t = false,
        conflicts_with = "rename_old",
        requires_all = ["write", "config_migration"]
    )]
    pub delete_old: bool,
}
