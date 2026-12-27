use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::bounded_read::read_regular_config_text;

use super::{
    Formatter, absolute_source,
    options::{escaped, truthy},
    read, resolved_source_path,
};

const PRETTIER: &[&str] = &[
    "package.json",
    "package.yaml",
    ".prettierrc",
    ".prettierrc.json",
    ".prettierrc.yml",
    ".prettierrc.yaml",
    ".prettierrc.json5",
    ".prettierrc.js",
    "prettier.config.js",
    ".prettierrc.ts",
    "prettier.config.ts",
    ".prettierrc.mjs",
    "prettier.config.mjs",
    ".prettierrc.mts",
    "prettier.config.mts",
    ".prettierrc.cjs",
    "prettier.config.cjs",
    ".prettierrc.cts",
    "prettier.config.cts",
    ".prettierrc.toml",
];
const YAMLFMT: &[&str] = &[
    ".yamlfmt",
    "yamlfmt.yml",
    "yamlfmt.yaml",
    ".yamlfmt.yaml",
    ".yamlfmt.yml",
];
const DPRINT: &[&str] = &[
    "dprint.json",
    "dprint.jsonc",
    ".dprint.json",
    ".dprint.jsonc",
];
const BIOME: &[&str] = &["biome.json", "biome.jsonc", ".biome.json", ".biome.jsonc"];
const YAMLFIX: &[&str] = &["pyproject.toml", "yamlfix.toml", ".yamlfix.toml"];

pub(super) struct Candidate {
    pub excludes: Vec<String>,
    pub tool: Formatter,
    pub source: PathBuf,
    pub sources: Vec<PathBuf>,
    pub values: Option<Map<String, Value>>,
    pub warnings: Vec<String>,
}

impl Candidate {
    fn new(tool: Formatter, source: &Path, values: Map<String, Value>) -> Self {
        let source = absolute_source(source);
        Self {
            excludes: Vec::new(),
            tool,
            sources: vec![source.clone()],
            source,
            values: Some(values),
            warnings: Vec::new(),
        }
    }

    fn unsupported(tool: Formatter, source: &Path, reason: &str) -> Self {
        let mut candidate = Self::new(tool, source, Map::new());
        candidate.values = None;
        candidate.warnings.push(reason.to_owned());
        candidate
    }
}

pub(super) fn kind(path: &Path) -> Option<Formatter> {
    let name = path
        .file_name()
        .expect("discovery visits file paths")
        .to_str()?;
    if PRETTIER.contains(&name) {
        Some(Formatter::Prettier)
    } else if YAMLFMT.contains(&name) {
        Some(Formatter::Yamlfmt)
    } else if DPRINT.contains(&name) {
        Some(Formatter::Dprint)
    } else if BIOME.contains(&name) {
        Some(Formatter::Biome)
    } else if YAMLFIX.contains(&name) {
        Some(Formatter::Yamlfix)
    } else {
        None
    }
}

pub(super) fn is_source(path: &Path) -> bool {
    if super::super::is_symlink(path) {
        return kind(path).is_some();
    }
    match path.file_name().and_then(|name| name.to_str()) {
        Some("pyproject.toml") => read_regular_config_text(path)
            .ok()
            .and_then(|text| toml::from_str::<toml::Value>(&text).ok())
            .and_then(|value| value.get("tool")?.get("yamlfix").cloned())
            .is_some(),
        Some("package.json" | "package.yaml") => read::prettier(path)
            .ok()
            .and_then(|value| value.get("prettier").cloned())
            .is_some_and(|value| truthy(&value)),
        _ => kind(path).is_some(),
    }
}

pub(super) fn load(
    tool: Formatter,
    paths: &[PathBuf],
    explicit: bool,
    selected: bool,
) -> Result<Option<Candidate>, String> {
    if paths.is_empty() {
        return Ok(None);
    }
    match tool {
        Formatter::Prettier => prettier(paths),
        Formatter::Yamlfmt => yamlfmt(paths),
        Formatter::Dprint => dprint(paths),
        Formatter::Biome => biome(paths, selected),
        Formatter::Yamlfix => yamlfix(paths, explicit),
    }
}

fn prettier(paths: &[PathBuf]) -> Result<Option<Candidate>, String> {
    let mut paths = paths.to_vec();
    paths.sort_by_key(|path| rank(path, PRETTIER));
    for path in paths {
        if matches!(
            path.extension().and_then(|extension| extension.to_str()),
            Some("js" | "mjs" | "cjs" | "ts" | "mts" | "cts")
        ) {
            return Ok(Some(Candidate::unsupported(
                Formatter::Prettier,
                &path,
                "JavaScript/TypeScript configurations are not executed; no formatter settings were imported",
            )));
        }
        if super::super::is_symlink(&path) {
            return Ok(Some(Candidate::unsupported(
                Formatter::Prettier,
                &path,
                "refusing to follow a symlink; no formatter settings were imported",
            )));
        }
        let mut value = read::prettier(&path)?;
        if matches!(
            path.file_name().and_then(|name| name.to_str()),
            Some("package.json" | "package.yaml")
        ) {
            value = match value.get_mut("prettier") {
                Some(value) if truthy(value) => value.take(),
                _ => continue,
            };
        }
        if let Value::String(name) = &value
            && !name.is_empty()
        {
            return Ok(Some(Candidate::unsupported(
                Formatter::Prettier,
                &path,
                "shared configuration packages are not imported or executed",
            )));
        }
        if value.is_null() || value == false || value == 0 || value == "" {
            value = Value::Object(Map::new());
        }
        if let Value::Array(values) = value {
            value = Value::Object(
                values
                    .into_iter()
                    .enumerate()
                    .map(|(index, value)| (index.to_string(), value))
                    .collect(),
            );
        }
        let values = read::object(value, &path)?;
        let mut candidate = Candidate::new(Formatter::Prettier, &path, values);
        let directory = resolved_source_path(path.parent().unwrap_or(Path::new(".")));
        if directory
            .ancestors()
            .any(|parent| parent.join(".editorconfig").is_file())
        {
            candidate.warnings.push("EditorConfig is not imported; unspecified formatter dimensions use Prettier's defaults".to_owned());
        }
        prettier_ignore(&mut candidate, &directory)?;
        return Ok(Some(candidate));
    }
    Err("the shared file has no prettier configuration".to_owned())
}

fn prettier_ignore(candidate: &mut Candidate, directory: &Path) -> Result<(), String> {
    let ignore = directory.join(".prettierignore");
    if !ignore.is_file() {
        return Ok(());
    }
    if super::super::is_symlink(&ignore) {
        candidate.warnings.push(
            ".prettierignore is a symlink; file selection was not imported".to_owned(),
        );
        return Ok(());
    }
    let text = read_regular_config_text(&ignore)
        .map_err(|error| format!("cannot read {}: {error}", ignore.display()))?;
    let mut builder = ignore::gitignore::GitignoreBuilder::new(directory);
    builder.allow_unclosed_class(false);
    for (line, pattern) in text.lines().enumerate() {
        if let Err(error) = builder.add_line(None, pattern) {
            candidate.warnings.push(format!(
                ".prettierignore:{}: pattern not imported: {error}",
                line + 1
            ));
        } else if !pattern.trim().is_empty() && !pattern.starts_with('#') {
            candidate.excludes.push(pattern.to_owned());
        }
    }
    candidate.sources.push(ignore);
    Ok(())
}

fn yamlfmt(paths: &[PathBuf]) -> Result<Option<Candidate>, String> {
    if paths.len() > 1 {
        return Err("multiple yamlfmt config filenames have nondeterministic source precedence; choose one file with --migrate-root".to_owned());
    }
    let path = &paths[0];
    if super::super::is_symlink(path) {
        return Ok(Some(Candidate::unsupported(
            Formatter::Yamlfmt,
            path,
            "refusing to follow a symlink; no formatter settings were imported",
        )));
    }
    let value = match read::yamlfmt(path)? {
        read::YamlfmtRead::Value(value) => value,
        read::YamlfmtRead::Unsupported(reason) => {
            return Ok(Some(Candidate::unsupported(
                Formatter::Yamlfmt,
                path,
                reason,
            )));
        }
    };
    let values = if value.is_null() {
        Map::new()
    } else {
        read::object(value, path)?
    };
    if let Some(Value::String(kind)) =
        values.get("formatter").and_then(|value| value.get("type"))
        && !kind.is_empty()
        && kind != "basic"
    {
        return Ok(Some(Candidate::unsupported(
            Formatter::Yamlfmt,
            path,
            "only yamlfmt's basic formatter is supported; no formatter settings were imported",
        )));
    }
    Ok(Some(Candidate::new(Formatter::Yamlfmt, path, values)))
}

fn dprint(paths: &[PathBuf]) -> Result<Option<Candidate>, String> {
    let path = preferred(paths, DPRINT);
    let (values, sources) = match extended(Formatter::Dprint, path)? {
        Ok(loaded) => loaded,
        Err(unsupported) => return Ok(Some(unsupported)),
    };
    let plugin =
        values
            .get("plugins")
            .and_then(Value::as_array)
            .is_some_and(|plugins| {
                plugins.iter().filter_map(Value::as_str).any(|plugin| {
                    plugin.contains("pretty_yaml")
                        || plugin == "npm:dprint-plugin-yaml"
                        || plugin.starts_with("npm:dprint-plugin-yaml@")
                })
            });
    if !plugin && !values.contains_key("yaml") {
        return Ok(None);
    }
    let mut candidate = Candidate::new(Formatter::Dprint, path, values);
    candidate.sources = sources;
    if !plugin {
        candidate.warnings.push("the pretty_yaml plugin could not be identified statically; importing only the known yaml section and defaults".to_owned());
    }
    Ok(Some(candidate))
}

fn biome(paths: &[PathBuf], selected: bool) -> Result<Option<Candidate>, String> {
    let path = preferred(paths, BIOME);
    if !selected
        && (super::super::is_symlink(path)
            || !read::value(path, extends_syntax(Formatter::Biome, path))
                .is_ok_and(|own| own.get("yaml").is_some_and(Value::is_object)))
    {
        return Ok(None);
    }
    let (mut values, sources) = match extended(Formatter::Biome, path)? {
        Ok(loaded) => loaded,
        Err(unsupported) => return Ok(Some(unsupported)),
    };
    super::biome::apply_overrides(&mut values);
    let values = Value::Object(values);
    let enabled = |pointer| values.pointer(pointer).and_then(Value::as_bool);
    if enabled("/yaml/formatter/enabled").or_else(|| enabled("/formatter/enabled"))
        == Some(false)
    {
        return Ok(selected.then(|| {
            Candidate::unsupported(
                Formatter::Biome,
                path,
                "the YAML formatter is disabled; no formatter settings were imported",
            )
        }));
    }
    let mut candidate = Candidate::new(
        Formatter::Biome,
        path,
        read::object(values, path).expect("the merged configuration is an object"),
    );
    candidate.sources = sources;
    Ok(Some(candidate))
}

fn preferred<'a>(paths: &'a [PathBuf], names: &[&str]) -> &'a Path {
    paths
        .iter()
        .min_by_key(|path| rank(path, names))
        .expect("there is at least one candidate")
}

type Extended = (Map<String, Value>, Vec<PathBuf>);

fn extended(
    tool: Formatter,
    path: &Path,
) -> Result<Result<Extended, Candidate>, String> {
    if super::super::is_symlink(path) {
        return Ok(Err(Candidate::unsupported(
            tool,
            path,
            "refusing to follow a symlink; no formatter settings were imported",
        )));
    }
    let own = read::object(read::value(path, extends_syntax(tool, path))?, path)?;
    if own
        .get("extends")
        .is_some_and(|value| !super::options::string_or_strings(value))
    {
        return Err(invalid_extends(tool));
    }
    let mut sources = Vec::new();
    Ok(
        match extended_values(tool, path, own, &mut Vec::new(), &mut sources) {
            Ok(values) => Ok((values, sources)),
            Err(error) => Err(Candidate::unsupported(
                tool,
                path,
                &format!(
                    "{error}; flatten the {} configuration locally, then import it; no formatter settings were imported",
                    tool.flag_value()
                ),
            )),
        },
    )
}

fn invalid_extends(tool: Formatter) -> String {
    format!(
        "invalid {} extends: expected a string or array of strings",
        tool.flag_value()
    )
}

fn extends_syntax(tool: Formatter, path: &Path) -> read::Syntax {
    if tool == Formatter::Biome && path.extension().is_some_and(|ext| ext == "json") {
        read::Syntax::Json
    } else {
        read::Syntax::Jsonc
    }
}

fn extended_values(
    tool: Formatter,
    path: &Path,
    mut own: Map<String, Value>,
    stack: &mut Vec<PathBuf>,
    sources: &mut Vec<PathBuf>,
) -> Result<Map<String, Value>, String> {
    let name = tool.flag_value();
    let canonical = resolved_source_path(path);
    if stack.contains(&canonical) || stack.len() >= 32 || sources.len() >= 256 {
        return Err(format!("cyclic or excessive {name} extends"));
    }
    if super::super::is_symlink(path) {
        return Err(format!(
            "refusing to follow a symlink at {}",
            path.display()
        ));
    }
    stack.push(canonical);
    sources.push(absolute_source(path));
    let mut inherited = match own.remove("extends") {
        None => Vec::new(),
        Some(Value::String(base)) if tool == Formatter::Biome => {
            return Err(format!(
                "biome extends {base} is not an array of local files"
            ));
        }
        Some(Value::String(path)) => vec![Value::String(path)],
        Some(Value::Array(paths)) if paths.iter().all(Value::is_string) => paths,
        Some(_) => return Err(invalid_extends(tool)),
    };
    let layer = if tool == Formatter::Dprint {
        inherited.reverse();
        merge_dprint
    } else {
        merge_biome
    };
    let mut values = Map::new();
    for base in inherited.iter().filter_map(Value::as_str) {
        let file = path.parent().unwrap_or(Path::new(".")).join(base);
        if tool == Formatter::Dprint {
            if base.contains("://") || base.starts_with("npm:") {
                return Err(format!("remote dprint extends {base} is not fetched"));
            }
        } else if !file.is_file() {
            return Err(format!("biome extends {base} is not a local file"));
        }
        let inherited =
            read::object(read::value(&file, extends_syntax(tool, &file))?, &file)?;
        let inherited = extended_values(tool, &file, inherited, stack, sources)?;
        layer(&mut values, inherited);
    }
    layer(&mut values, own);
    stack.pop();
    Ok(values)
}

fn merge_biome(target: &mut Map<String, Value>, mut source: Map<String, Value>) {
    source.values_mut().for_each(drop_nulls);
    source.retain(|_, value| !value.is_null());
    if let Some(Value::Array(previous)) = target.get("overrides")
        && let Some(Value::Array(current)) = source.get_mut("overrides")
    {
        current.splice(0..0, previous.iter().cloned());
    }
    merge(target, source);
}

/// Biome reads a null as an absent setting, which inherits.
fn drop_nulls(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.values_mut().for_each(drop_nulls);
            fields.retain(|_, value| !value.is_null());
        }
        Value::Array(items) => items.iter_mut().for_each(drop_nulls),
        _ => {}
    }
}

fn merge_dprint(target: &mut Map<String, Value>, mut source: Map<String, Value>) {
    for key in ["excludes", "plugins"] {
        if let Some(Value::Array(previous)) = target.get(key)
            && let Some(Value::Array(current)) = source.get_mut(key)
        {
            current.extend(previous.iter().cloned());
        }
    }
    merge(target, source);
}

fn yamlfix(paths: &[PathBuf], explicit: bool) -> Result<Option<Candidate>, String> {
    let local = paths
        .iter()
        .max_by_key(|path| rank(path, YAMLFIX))
        .expect("there is at least one candidate");
    if explicit
        && local
            .file_name()
            .is_some_and(|name| name != "pyproject.toml")
    {
        if super::super::is_symlink(local) {
            return Ok(Some(Candidate::unsupported(
                Formatter::Yamlfix,
                local,
                "refusing to follow a symlink; no formatter settings were imported",
            )));
        }
        if local
            .extension()
            .is_none_or(|extension| extension != "toml")
        {
            return Ok(Some(Candidate::unsupported(
                Formatter::Yamlfix,
                local,
                "only static TOML yamlfix configurations are supported",
            )));
        }
        let values = read::object(read::value(local, read::Syntax::Toml)?, local)
            .expect("TOML documents always contain a table");
        return Ok(Some(Candidate::new(Formatter::Yamlfix, local, values)));
    }
    let directory = resolved_source_path(local.parent().unwrap_or(Path::new(".")));
    let mut merged = Map::new();
    let mut sources = Vec::new();
    let mut local_present = false;
    for name in YAMLFIX {
        let source = if explicit {
            paths
                .iter()
                .find(|path| path.file_name().is_some_and(|file| file == *name))
                .cloned()
        } else {
            directory
                .ancestors()
                .map(|parent| parent.join(name))
                .find(|path| path.is_file())
        };
        let Some(path) = source else {
            continue;
        };
        if super::super::is_symlink(&path) {
            return Ok(Some(Candidate::unsupported(
                Formatter::Yamlfix,
                local,
                "an effective yamlfix source is a symlink; no formatter settings were imported",
            )));
        }
        let mut value = read::value(&path, read::Syntax::Toml)?;
        if *name == "pyproject.toml" {
            let Some(section) = value
                .get_mut("tool")
                .and_then(|tool| tool.get_mut("yamlfix"))
            else {
                continue;
            };
            value = section.take();
        }
        let values = read::object(value, &path)?;
        let absolute = absolute_source(&path);
        local_present |=
            resolved_source_path(path.parent().unwrap_or(Path::new("."))) == directory;
        sources.push(absolute);
        merge(&mut merged, values);
    }
    if !local_present {
        return Ok(None);
    }
    let mut candidate = Candidate::new(Formatter::Yamlfix, local, merged);
    candidate.sources = sources;
    Ok(Some(candidate))
}

pub(super) fn merge(target: &mut Map<String, Value>, source: Map<String, Value>) {
    for (key, value) in source {
        match (target.get_mut(&key), value) {
            (Some(Value::Object(target)), Value::Object(source)) => {
                merge(target, source);
            }
            (_, value) => {
                target.insert(key, value);
            }
        }
    }
}

fn rank(path: &Path, names: &[&str]) -> usize {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| names.iter().position(|candidate| *candidate == name))
        .unwrap_or(names.len())
}

pub(super) fn can_cleanup(tool: Formatter, path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    match tool {
        Formatter::Yamlfmt => name.is_some_and(|name| YAMLFMT.contains(&name)),
        Formatter::Yamlfix => matches!(name, Some("yamlfix.toml" | ".yamlfix.toml")),
        Formatter::Prettier | Formatter::Dprint | Formatter::Biome => false,
    }
}

pub(super) fn warning(path: &Path, reason: &str) -> String {
    format!(
        "warning: {}: {}",
        escaped(&path.display().to_string()),
        escaped(reason)
    )
}
