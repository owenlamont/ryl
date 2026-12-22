use std::num::NonZeroU8;
use std::ops::RangeInclusive;

use serde_json::{Map, Value};

use crate::config_schema::{
    ExpandTarget, FormatTable, LineEndingTarget, MarkerTarget, PropertyOrderTarget,
    QuoteStyleTarget,
};

use super::options::{Converted, Options, strings};

const YAML_SECTIONS: [&str; 6] =
    ["formatter", "yaml", "files", "overrides", "root", "vcs"];

pub(super) fn convert(mut values: Map<String, Value>) -> Result<Converted, String> {
    let mut yaml = section(&mut values, "yaml")?;
    let mut files = Options::new("Biome files", section(&mut values, "files")?)
        .with_null_defaults();
    let mut global =
        Options::new("Biome formatter", section(&mut values, "formatter")?)
            .with_null_defaults();
    let mut options =
        Options::new("Biome yaml.formatter", section(&mut yaml, "formatter")?)
            .with_null_defaults();
    let indent = dimension(&mut global, &mut options, "indentWidth", 2, 0..=24)?;
    let width = dimension(&mut global, &mut options, "lineWidth", 80, 1..=320)?;
    let endings = ["lf", "crlf", "cr", "auto"];
    let global_ending = global.choice("lineEnding", "lf", &endings)?;
    let ending = options.choice("lineEnding", &global_ending, &endings)?;
    let line_ending = match ending.as_str() {
        "crlf" => LineEndingTarget::CrLf,
        "auto" => LineEndingTarget::Native,
        "cr" => {
            options.warn(
                "lineEnding",
                &Value::from("cr"),
                "bare-CR output is not available; using LF",
            );
            LineEndingTarget::Lf
        }
        _ => LineEndingTarget::Lf,
    };
    let quote_style =
        if options.choice("quoteStyle", "double", &["double", "single"])? == "single" {
            QuoteStyleTarget::Single
        } else {
            QuoteStyleTarget::Double
        };
    let brace_spacing = flow_and_newline(&mut global, &mut options)?;
    let excludes = unmapped(values, &yaml, &mut files, &mut global)?;
    let targets = FormatTable {
        quote_style,
        keep_quotes: true,
        brace_spacing,
        line_ending,
        comment_spacing: NonZeroU8::new(1).expect("1 is non-zero"),
        comment_starting_space: MarkerTarget::Preserve,
        max_blank_lines: 1,
        sequence_expand: ExpandTarget::Auto,
        mapping_expand: ExpandTarget::Auto,
        property_order: PropertyOrderTarget::TagFirst,
        ..FormatTable::default()
    };
    let mut warnings = files.into_warnings();
    warnings.extend(global.into_warnings());
    let mut converted = options.finish(targets, indent, width);
    warnings.append(&mut converted.warnings);
    converted.warnings = warnings;
    converted.excludes = excludes;
    Ok(converted)
}

fn dimension<T: TryFrom<i64>>(
    global: &mut Options,
    options: &mut Options,
    key: &str,
    default: i64,
    range: RangeInclusive<i64>,
) -> Result<Option<T>, String> {
    let shared = global.integer_within(key, range.clone())?;
    Ok(match options.integer_within(key, range)? {
        Some(value) => options.dimension(key, value),
        None => global.dimension(key, shared.unwrap_or(default)),
    })
}

fn flow_and_newline(
    global: &mut Options,
    options: &mut Options,
) -> Result<bool, String> {
    let mut brace_spacing = true;
    let mut trailing_newline = true;
    for section in [global, &mut *options] {
        if let Some(spacing) = section.optional_boolean("bracketSpacing")? {
            brace_spacing = spacing;
            if spacing {
                section.warn(
                    "bracketSpacing",
                    &Value::Bool(true),
                    "flow-sequence bracket padding is not available",
                );
            }
        }
        trailing_newline = section
            .optional_boolean("trailingNewline")?
            .unwrap_or(trailing_newline);
        section.optional_boolean("enabled")?;
    }
    if !trailing_newline {
        options.note("removing the final newline is not available");
    }
    Ok(brace_spacing)
}

fn unmapped(
    mut values: Map<String, Value>,
    yaml: &Map<String, Value>,
    files: &mut Options,
    global: &mut Options,
) -> Result<Vec<String>, String> {
    if global.boolean("useEditorconfig", false)? {
        global.note("EditorConfig is not imported; unspecified formatter dimensions use Biome's defaults");
    }
    for key in [
        "attributePosition",
        "bracketSameLine",
        "delimiterSpacing",
        "expand",
        "formatWithErrors",
        "indentStyle",
    ] {
        global.take(key);
    }
    let mut excludes = Vec::new();
    for section in [&mut *files, &mut *global] {
        file_selection(section, &mut excludes)?;
    }
    for key in ["experimentalScannerIgnores", "ignoreUnknown", "maxSize"] {
        files.take(key);
    }
    if values.get("root") == Some(&Value::Bool(false)) {
        global.note("root = false: imported alone, as Biome applies a nested configuration without extends");
    }
    if values.get("vcs").is_some_and(|vcs| {
        ["enabled", "useIgnoreFile"]
            .iter()
            .any(|key| vcs.get(key) != Some(&Value::Bool(true)))
    }) {
        global.note("vcs: ryl always honours .gitignore, so ignored files that Biome formats are skipped");
    }
    global.note("suppression comments (# biome-ignore format) are not rewritten; replace them with # ryl format-ignore by hand");
    if let Some(overrides) = values.remove("overrides").filter(|value| !value.is_null())
    {
        global.note(&format!("overrides = {overrides}: per-file formatter configuration is not available; only root options are imported"));
    }
    let mut ignored: Vec<_> = values
        .keys()
        .filter(|key| !YAML_SECTIONS.contains(&key.as_str()) && *key != "$schema")
        .cloned()
        .collect();
    ignored.extend(yaml.keys().map(|key| format!("yaml.{key}")));
    if !ignored.is_empty() {
        global.note(&format!(
            "settings outside YAML formatting are not imported: {}",
            ignored.join(", ")
        ));
    }
    Ok(excludes)
}

fn section(
    values: &mut Map<String, Value>,
    key: &str,
) -> Result<Map<String, Value>, String> {
    match values.remove(key) {
        None | Some(Value::Null) => Ok(Map::new()),
        Some(Value::Object(values)) => Ok(values),
        Some(_) => Err(format!("invalid Biome {key}: expected an object")),
    }
}

fn file_selection(
    section: &mut Options,
    excludes: &mut Vec<String>,
) -> Result<(), String> {
    let Some(includes) = section.typed("includes") else {
        return Ok(());
    };
    if !strings(&includes) {
        return Err("invalid Biome includes: expected an array of strings".to_owned());
    }
    let patterns: Vec<_> = includes
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let ignored: Option<Vec<_>> = patterns
        .split_first()
        .filter(|(first, _)| **first == "**")
        .and_then(|(_, rest)| {
            rest.iter().map(|pattern| ignored_path(pattern)).collect()
        });
    match ignored {
        Some(ignored) => excludes.extend(ignored),
        None => section.warn(
            "includes",
            &includes,
            "only \"**\" followed by negated paths is imported; file selection was not imported",
        ),
    }
    Ok(())
}

fn ignored_path(pattern: &str) -> Option<String> {
    let path = pattern.strip_prefix('!')?;
    let path = path.strip_prefix('!').unwrap_or(path);
    let literal = |byte: u8| byte.is_ascii_alphanumeric() || b"_-./*".contains(&byte);
    (path.bytes().all(literal)
        && !path.starts_with('/')
        && !path.contains("./")
        && !path.ends_with('/')
        && !path.is_empty())
    .then(|| format!("/{path}"))
}
