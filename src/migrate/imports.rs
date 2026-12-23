use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::config::{Env, SystemEnv, YamlLintConfig};
use crate::config_schema::RuleLevel;
use crate::yaml_dom::YamlOwned;

use super::{
    MigrationEntry, MigrationPlan, SourceCleanup,
    absolute_source_path as absolute_source, resolved_source_path,
};

mod biome;
mod bounded_json5;
mod discovery;
mod dprint;
mod options;
pub(super) mod prettier;
mod read;
mod yamlfix;
mod yamlfmt;

use discovery::Candidate;
use options::{Converted, escaped};

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
#[non_exhaustive]
pub enum MigrationSource {
    Yamllint,
    Prettier,
    Yamlfmt,
    #[value(alias = "pretty-yaml", alias = "pretty_yaml")]
    Dprint,
    Biome,
    Yamlfix,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Formatter {
    Prettier,
    Yamlfmt,
    Dprint,
    Biome,
    Yamlfix,
}

impl Formatter {
    fn selection(self) -> MigrationSource {
        match self {
            Self::Prettier => MigrationSource::Prettier,
            Self::Yamlfmt => MigrationSource::Yamlfmt,
            Self::Dprint => MigrationSource::Dprint,
            Self::Biome => MigrationSource::Biome,
            Self::Yamlfix => MigrationSource::Yamlfix,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Prettier => "Prettier",
            Self::Yamlfmt => "yamlfmt",
            Self::Dprint => "dprint pretty_yaml",
            Self::Biome => "Biome",
            Self::Yamlfix => "yamlfix",
        }
    }

    fn flag_value(self) -> &'static str {
        match self {
            Self::Prettier => "prettier",
            Self::Yamlfmt => "yamlfmt",
            Self::Dprint => "dprint",
            Self::Biome => "biome",
            Self::Yamlfix => "yamlfix",
        }
    }
}

#[derive(Default)]
struct Directory {
    lint: Vec<PathBuf>,
    format: Vec<PathBuf>,
}

pub(super) fn build_project_entries(
    root: &Path,
    selection: Option<MigrationSource>,
    cleanup: &SourceCleanup,
    migrate_directives: bool,
    plan: &mut MigrationPlan,
) -> Result<(), String> {
    if selection == Some(MigrationSource::Yamllint) {
        return super::build_legacy_project_entries(root, plan);
    }
    let explicit = root.is_file();
    let format_files = if explicit && selection.is_some() {
        vec![root.to_path_buf()]
    } else {
        super::discover_configs(root, discovery::is_source)
    };
    if format_files.is_empty() {
        return super::build_legacy_project_entries(root, plan);
    }
    let mut directories: BTreeMap<PathBuf, Directory> = BTreeMap::new();
    let lint_sources = if explicit {
        super::YAML_CONFIG_NAMES
            .iter()
            .map(|name| parent(root).join(name))
            .filter(|path| path.is_file())
            .collect()
    } else {
        super::legacy_yaml_sources(root)
    };
    for path in lint_sources {
        directories
            .entry(parent(&path))
            .or_default()
            .lint
            .push(path);
    }
    for path in format_files {
        directories
            .entry(parent(&path))
            .or_default()
            .format
            .push(path);
    }
    for (directory, files) in directories {
        let directory_plan = build_directory(
            &directory,
            files,
            root,
            selection,
            cleanup,
            migrate_directives,
            plan.export,
        )?;
        plan.skipped += directory_plan.skipped;
        plan.entries.extend(directory_plan.entries);
        plan.cleanup_only_sources
            .extend(directory_plan.cleanup_only_sources);
        plan.warnings.extend(directory_plan.warnings);
    }
    Ok(())
}

fn load_candidates(
    format_paths: &[PathBuf],
    explicit: bool,
    selection: Option<MigrationSource>,
) -> Result<Vec<Candidate>, String> {
    let mut candidates = Vec::new();
    for tool in [
        Formatter::Prettier,
        Formatter::Yamlfmt,
        Formatter::Dprint,
        Formatter::Biome,
        Formatter::Yamlfix,
    ] {
        if selection.is_some_and(|selected| selected != tool.selection()) {
            continue;
        }
        let paths: Vec<_> = format_paths
            .iter()
            .filter(|path| {
                explicit && selection == Some(tool.selection())
                    || discovery::kind(path) == Some(tool)
            })
            .cloned()
            .collect();
        if let Some(candidate) =
            discovery::load(tool, &paths, explicit, selection.is_some())?
        {
            candidates.push(candidate);
        }
    }
    Ok(candidates)
}

fn select_candidate(
    format_paths: &[PathBuf],
    explicit: bool,
    selection: Option<MigrationSource>,
    directory: &Path,
) -> Result<Option<Candidate>, String> {
    let mut candidates = load_candidates(format_paths, explicit, selection)?;
    if candidates.len() > 1 {
        let names = candidates
            .iter()
            .map(|candidate| candidate.tool.flag_value())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "multiple YAML formatter configurations apply in {} ({names}); select one with --migrate-from",
            directory.display()
        ));
    }
    Ok(candidates.pop())
}

fn convert(
    candidate: &mut Candidate,
    migrate_directives: bool,
) -> Result<Option<Converted>, String> {
    let Some(values) = candidate.values.take() else {
        return Ok(None);
    };
    let converted = match candidate.tool {
        Formatter::Prettier => prettier::convert(&values, migrate_directives),
        Formatter::Yamlfmt => yamlfmt::convert(values, &parent(&candidate.source)),
        Formatter::Dprint => dprint::convert(values),
        Formatter::Biome => biome::convert(values),
        Formatter::Yamlfix => yamlfix::convert(values),
    };
    converted.map(Some).map_err(|error| {
        format!(
            "invalid config {}: {error}",
            escaped(&candidate.source.display().to_string())
        )
    })
}

fn build_directory(
    directory: &Path,
    mut files: Directory,
    root: &Path,
    selection: Option<MigrationSource>,
    cleanup: &SourceCleanup,
    migrate_directives: bool,
    export: bool,
) -> Result<MigrationPlan, String> {
    let mut plan = MigrationPlan {
        export,
        ..MigrationPlan::default()
    };
    files
        .lint
        .sort_by_key(|path| (super::yaml_config_rank(path), path.clone()));
    let target = directory.join(".ryl.toml");
    if !files.lint.is_empty()
        && !build_lint_entry(&files.lint, root, &target, cleanup, &mut plan)?
    {
        return Ok(plan);
    }
    if files.lint.is_empty() && super::is_symlink(&target) {
        plan.skipped += 1;
        plan.warnings.push(format!(
            "warning: skipping migration to {}: refusing to follow a symlink",
            target.display()
        ));
        return Ok(plan);
    }
    let mut candidate =
        select_candidate(&files.format, root.is_file(), selection, directory)?;
    let mut converted = match &mut candidate {
        Some(candidate) => convert(candidate, migrate_directives)?,
        None => None,
    };
    if root.is_file() && converted.is_none() {
        plan.entries.clear();
        plan.cleanup_only_sources.clear();
    }
    if candidate.is_some() && converted.is_none() {
        plan.skipped += 1;
    }
    let imported = converted.is_some();
    let cleanup_safe = converted
        .as_ref()
        .is_some_and(|converted| converted.cleanup_safe);
    let mut warnings = candidate
        .as_ref()
        .map_or_else(Vec::new, |candidate| candidate.warnings.clone());
    if let Some(converted) = &mut converted {
        warnings.append(&mut converted.warnings);
    }
    if files.lint.is_empty() && converted.is_some() {
        let candidate = candidate
            .as_ref()
            .expect("converted settings have a source");
        if let Some(inherited) = inherited_lint(directory) {
            plan.skipped += 1;
            plan.warnings.push(discovery::warning(&candidate.source, &format!("formatter-only import would shadow inherited configuration {}; source retained; combine lint and formatter settings in the ancestor ryl config manually", escaped(&inherited.display().to_string()))));
            return Ok(plan);
        }
        let cleanup_source =
            cleanup_safe && cleanup_allowed(candidate, &candidate.source, root);
        plan.entries.push(MigrationEntry {
            source: candidate.source.clone(),
            cleanup_source,
            target,
            toml: String::new(),
        });
    }
    if let Some(candidate) = &candidate {
        if *cleanup != SourceCleanup::Keep {
            for source in &candidate.sources {
                if let Some(reason) =
                    cleanup_reason(candidate, source, root, imported, cleanup_safe)
                {
                    warnings.push(format!("source cleanup skipped for {}; {reason}; file left in place; delete it by hand", escaped(&source.display().to_string())));
                }
            }
        }
        if let Some(entry) = plan.entries.first_mut() {
            entry.toml = compose(&entry.toml, converted, candidate, &mut warnings);
            for source in &candidate.sources {
                if imported
                    && cleanup_safe
                    && cleanup_allowed(candidate, source, root)
                    && entry.source != *source
                {
                    plan.cleanup_only_sources.push(source.clone());
                }
            }
        }
        plan.warnings.extend(
            warnings
                .iter()
                .map(|warning| discovery::warning(&candidate.source, warning)),
        );
    }
    finish_directory(plan)
}

fn finish_directory(mut plan: MigrationPlan) -> Result<MigrationPlan, String> {
    if let Some(mut entry) = plan.entries.pop() {
        let skipped = plan.skipped;
        if super::accept_target(
            &entry.source,
            &entry.target,
            &mut entry.toml,
            &mut plan,
            false,
        )? {
            plan.entries.push(entry);
        } else {
            plan.cleanup_only_sources.clear();
            if plan.skipped == skipped {
                plan.warnings.clear();
            }
        }
    }
    Ok(plan)
}

fn build_lint_entry(
    files: &[PathBuf],
    root: &Path,
    target: &Path,
    cleanup: &SourceCleanup,
    plan: &mut MigrationPlan,
) -> Result<bool, String> {
    let lint = files.first().expect("lint sources were discovered");
    let export = plan.export;
    plan.export = true;
    let built = super::build_entry(lint, target.to_path_buf(), plan, false)?;
    plan.export = export;
    if !built {
        return Ok(false);
    }
    if root.is_file() {
        plan.entries
            .last_mut()
            .expect("the legacy entry was just constructed")
            .cleanup_source = false;
        if *cleanup != SourceCleanup::Keep {
            for source in files {
                plan.warnings.push(discovery::warning(source, "source cleanup skipped: colocated lint is retained outside the selected file cleanup scope"));
            }
        }
    } else {
        plan.cleanup_only_sources
            .extend(files.iter().skip(1).cloned());
    }
    for source in files.iter().skip(1) {
        plan.warnings.push(format!(
            "warning: skipping lower-precedence config {} in favor of {}",
            source.display(),
            lint.display()
        ));
    }
    Ok(true)
}

fn compose(
    legacy: &str,
    converted: Option<Converted>,
    candidate: &Candidate,
    warnings: &mut Vec<String>,
) -> String {
    let mut table = if legacy.is_empty() {
        toml::Table::new()
    } else {
        toml::from_str::<toml::Table>(legacy)
            .expect("the legacy converter writes valid TOML")
    };
    let mut excludes = candidate.excludes.clone();
    if let Some(converted) = converted {
        excludes.extend(converted.excludes);
        if !legacy.is_empty() {
            let before = YamlLintConfig::from_toml_str(legacy)
                .expect("the legacy converter writes loadable TOML");
            if converted.width.is_some() {
                let max = before.rule_option_int("line-length", "max", 80);
                pin_lint(&mut table, &before, "line-length", "max", max.into());
            }
            if converted.indent.is_some() {
                let spaces = lint_spaces(&before);
                pin_lint(&mut table, &before, "indentation", "spaces", spaces);
            }
        }
        if let Some(indent) = converted.indent {
            table.insert("indent-width".to_owned(), i64::from(indent).into());
        }
        if let Some(width) = converted.width {
            table.insert("line-length".to_owned(), i64::from(width).into());
        }
        table.insert(
            "format".to_owned(),
            toml::Value::try_from(converted.targets)
                .expect("typed formatter settings serialize"),
        );
    }
    if !excludes.is_empty() {
        let mut patterns = table.remove("exclude").map_or_else(Vec::new, |value| {
            value
                .as_array()
                .expect("the legacy converter writes exclusion arrays")
                .clone()
        });
        patterns.extend(excludes.into_iter().map(toml::Value::String));
        table.insert("exclude".to_owned(), patterns.into());
    }
    let body = toml::to_string_pretty(&table).expect("a TOML table serializes");
    let effective = YamlLintConfig::from_toml_str(&body)
        .expect("imported settings write loadable TOML");
    warnings.extend(crate::format::conflicts(&effective));
    let mut result = format!(
        "# Migration source: {} ({})\n",
        escaped(&candidate.source.display().to_string()),
        candidate.tool.name()
    );
    for warning in warnings.iter() {
        writeln!(result, "# Migration warning: {}", escaped(warning))
            .expect("writing to a String cannot fail");
    }
    result.push_str(&body);
    result
}

fn lint_spaces(config: &YamlLintConfig) -> toml::Value {
    config
        .rule_option("indentation", "spaces")
        .and_then(YamlOwned::as_integer)
        .map_or_else(|| "consistent".into(), toml::Value::from)
}

fn pin_lint(
    table: &mut toml::Table,
    config: &YamlLintConfig,
    rule: &str,
    option: &str,
    value: toml::Value,
) {
    let Some(level) = config.rule_level(rule) else {
        return;
    };
    let rules = table
        .get_mut("lint")
        .and_then(toml::Value::as_table_mut)
        .and_then(|lint| lint.get_mut("rules"))
        .and_then(toml::Value::as_table_mut)
        .expect("the legacy converter writes enabled rules in a lint table");
    let mut options = match rules
        .remove(rule)
        .expect("the legacy converter writes each enabled rule")
    {
        toml::Value::Table(options) => options,
        _ => toml::Table::new(),
    };
    options.insert(
        "level".to_owned(),
        match level {
            RuleLevel::Error => "error",
            RuleLevel::Warning => "warning",
        }
        .into(),
    );
    options.insert(option.to_owned(), value);
    rules.insert(rule.to_owned(), options.into());
}

fn cleanup_allowed(candidate: &Candidate, source: &Path, root: &Path) -> bool {
    discovery::can_cleanup(candidate.tool, source)
        && resolved_source_path(source).starts_with(resolved_source_path(root))
}

fn cleanup_reason(
    candidate: &Candidate,
    source: &Path,
    root: &Path,
    imported: bool,
    cleanup_safe: bool,
) -> Option<&'static str> {
    if !imported {
        Some("configuration was not imported")
    } else if !resolved_source_path(source).starts_with(resolved_source_path(root)) {
        Some("configuration is inherited from outside the migration root")
    } else if matches!(
        candidate.tool,
        Formatter::Prettier | Formatter::Dprint | Formatter::Biome
    ) || source
        .file_name()
        .is_some_and(|name| name == "pyproject.toml")
    {
        Some("configuration is shared with other tools or file types")
    } else if !cleanup_safe {
        Some("configuration contains unrecognized settings")
    } else if !discovery::can_cleanup(candidate.tool, source) {
        Some("source filename is unrecognized for cleanup")
    } else {
        None
    }
}

fn parent(path: &Path) -> PathBuf {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf()
}

fn inherited_lint(directory: &Path) -> Option<PathBuf> {
    let directory = resolved_source_path(directory);
    let home = SystemEnv
        .env_var("HOME")
        .map(PathBuf::from)
        .or_else(dirs_next::home_dir)
        .map(|path| resolved_source_path(&path));
    if home.as_deref() == Some(directory.as_path()) {
        return None;
    }
    for ancestor in directory.parent().into_iter().flat_map(Path::ancestors) {
        if let Some(source) = super::YAML_CONFIG_NAMES
            .iter()
            .map(|name| ancestor.join(name))
            .find(|path| path.is_file())
        {
            return Some(source);
        }
        if home.as_deref() == Some(ancestor) {
            break;
        }
    }
    None
}

pub(super) struct SourceContext {
    pub source: MigrationSource,
    pub values: Option<serde_json::Map<String, serde_json::Value>>,
    pub paths: Vec<PathBuf>,
    pub warnings: Vec<String>,
}

pub(super) fn source_context(
    directory: &Path,
    selection: Option<MigrationSource>,
) -> Result<Option<SourceContext>, String> {
    if selection == Some(MigrationSource::Yamllint) {
        return Ok(None);
    }
    let physical = resolved_source_path(directory);
    let mut seen = Vec::new();
    let mut applicable = Vec::new();
    for directory in physical.ancestors() {
        let entries = std::fs::read_dir(directory)
            .and_then(Iterator::collect::<Result<Vec<_>, _>>)
            .map_err(|error| {
                format!("cannot inspect {}: {error}", directory.display())
            })?;
        let mut paths = Vec::new();
        for entry in entries {
            let path = entry.path();
            if discovery::is_source(&path)
                && discovery::kind(&path).is_some_and(|tool| !seen.contains(&tool))
            {
                paths.push(path);
            }
        }
        applicable.extend(load_candidates(&paths, false, selection)?);
        seen.extend(paths.iter().filter_map(|path| discovery::kind(path)));
    }
    if applicable.len() > 1 {
        let names = applicable
            .iter()
            .map(|candidate| candidate.tool.flag_value())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "multiple YAML formatter configurations apply in {} ({names}); select one with --migrate-from",
            physical.display()
        ));
    }
    for candidate in &mut applicable {
        let original = candidate.values.clone();
        convert(candidate, true)?;
        candidate.values = original;
    }
    Ok(applicable.pop().map(|candidate| SourceContext {
        source: candidate.tool.selection(),
        values: candidate.values,
        paths: candidate.sources,
        warnings: candidate.warnings,
    }))
}

pub(super) fn is_source_config(path: &Path) -> bool {
    discovery::kind(path).is_some()
        || super::is_legacy_yaml_config_path(path)
        || super::is_ryl_toml_config_path(path)
}
