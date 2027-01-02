use std::fs;
use std::path::{Path, PathBuf};

use crate::config::env::{ClosureEnv, Env, SystemEnv, process_cwd, read_unnamed};
use crate::config::paths::{
    ANY_FOLDER, CASE_INSENSITIVE_PATHS, path_has_name, paths_equal,
};
use crate::config::{YamlLintConfig, legacy_yaml};
use crate::config_schema::{
    DeprecatedKey, DeprecatedKeyUse, LEGACY_YAML_SOURCES, LegacyYamlSource,
    SourceVersion, TargetVersion,
};

#[derive(Debug, Clone, Default)]
pub struct Overrides {
    pub config_file: Option<PathBuf>,
    pub config_data: Option<String>,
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
    load_fallback(envx, &envx.current_dir())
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
        PerFileConfig::Fallback(folder) => load_fallback(envx, &folder),
    }
}

/// A located project config still to load, or the folder the fallback config applies to.
pub(crate) enum PerFileConfig {
    Project {
        cfg_path: PathBuf,
        notices: Vec<String>,
    },
    Fallback(PathBuf),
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
    Ok(PerFileConfig::Fallback(start_dir.to_path_buf()))
}

/// The user's own config with `folder` as its base, or an empty config.
pub(crate) fn load_fallback(
    envx: &dyn Env,
    folder: &Path,
) -> Result<ConfigContext, String> {
    try_user_global_core(envx, folder)?.map_or_else(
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
}

/// The fallback config every folder can use, or `None` where it depends on the folder: it
/// reads files relative to the folder, or has a path glob that leads out of it.
pub(crate) fn load_shared_fallback(
    envx: &dyn Env,
) -> Result<Option<ConfigContext>, String> {
    match load_fallback(envx, Path::new(ANY_FOLDER)) {
        Ok(ctx) => Ok(ctx.config.fits_any_folder().then_some(ctx)),
        Err(error) if error.contains(ANY_FOLDER) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Project root for a config at `p`: normally its parent directory, but a `.config/`
/// discovery candidate (`.config/.ryl.toml` or `.config/ryl.toml`) anchors at that
/// directory's parent, since `.config/` is a config container by convention, never a
/// content root: path-based `[files]`/`exclude` globs and relative `exclude-from-file`
/// paths then resolve against the project root, not `.config/`. Gated on the candidate
/// *filenames* (not "any TOML in `.config/`") so an arbitrarily-named or explicitly
/// pointed-at config inside `.config/` keeps its parent-directory base. An empty
/// grandparent (a relative `.config/<file>` in the cwd) resolves to the cwd.
pub(crate) fn config_base_dir(envx: &dyn Env, p: &Path) -> PathBuf {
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
    let discovered = origin == LegacyYamlSource::Project;
    let cfg = load_config_from_path_core(envx, p, &base, discovered)?
        .expect("missing [tool.ryl] should be filtered or returned as an error before this point");
    let write_root = process_cwd().join(&base);
    let mut ctx =
        finalize_context(envx, cfg, base, Some(p.to_path_buf()), notices, true)?;
    ctx.config.write_root = Some(write_root);
    Ok(ctx)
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
        let cfg = load_config_from_path_core(envx, &candidate, base_dir, true)?.expect(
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
            let data = read_unnamed(envx, &p)?;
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
pub(super) const TOML_PROJECT_CONFIG_CANDIDATES: [&str; 5] = [
    ".ryl.toml",
    "ryl.toml",
    ".config/.ryl.toml",
    ".config/ryl.toml",
    "pyproject.toml",
];
pub(super) const YAML_PROJECT_CONFIG_CANDIDATES: [&str; 3] =
    [".yamllint", ".yamllint.yaml", ".yamllint.yml"];
pub(crate) const RYL_USER_GLOBAL_CONFIG_CANDIDATES: [&str; 2] =
    [".ryl.toml", "ryl.toml"];

#[derive(Debug, Clone)]
pub(super) struct ProjectConfigDiscovery {
    pub(super) cfg_path: PathBuf,
    notices: Vec<String>,
}

fn load_config_from_path_core(
    envx: &dyn Env,
    path: &Path,
    base_dir: &Path,
    discovered: bool,
) -> Result<Option<YamlLintConfig>, String> {
    let data = if discovered {
        read_unnamed(envx, path)?
    } else {
        envx.read_to_string(path)?
    };
    let insensitive = envx.case_insensitive_paths();
    if is_toml_path_with_case(path, insensitive) {
        let pyproject = path_has_name(path, &["pyproject.toml"], insensitive);
        let cfg = YamlLintConfig::from_toml(&data, pyproject)?;
        if cfg.is_none() && !discovered {
            return Err(format!(
                "failed to parse config file {}: missing [tool.ryl] section",
                path.display()
            ));
        }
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
pub(super) fn candidate_path(dir: &Path, name: &str) -> PathBuf {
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

pub(super) fn find_project_config_core(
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
