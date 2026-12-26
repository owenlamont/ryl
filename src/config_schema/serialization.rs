use crate::yaml_dom::{MappingOwned, ScalarOwned, YamlOwned};
use serde::de::{DeserializeSeed, MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;
use std::marker::PhantomData;

use super::{
    LintTable, MarkdownTable, NormalizedConfig, NormalizedFixConfig,
    NormalizedMarkdown, NormalizedPerLineIgnore, PerLineIgnore, RuleEntry, RuleOptions,
    RuleSelector, RuleSwitch, RulesTable, StringOrVec, TomlConfig, UnsafeFixConfig,
    YamlConfig,
};

macro_rules! option_union {
    ($name:ident, $expected:literal, $($variant:ident($type:ty)),+ $(,)?) => {
        impl<'de> Deserialize<'de> for super::$name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                #[derive(Deserialize)]
                #[serde(untagged)]
                enum Options { $($variant($type)),+ }
                serde_json::Value::deserialize(deserializer).and_then(|value| {
                    match Options::deserialize(&value) {
                        Ok(options) => Ok(match options { $(Options::$variant(value) => Self::$variant(value)),+ }),
                        Err(_) => Err(invalid_option_value(&value, $expected)),
                    }
                })
            }
        }
    };
}

option_union!(
    StringOrVec,
    "a string or a list of strings",
    One(String),
    Many(Vec<String>)
);
option_union!(
    ForbidSetting,
    "a boolean or \"non-empty\"",
    Bool(bool),
    Mode(super::ForbidMode)
);
option_union!(
    SpacesSetting,
    "an integer or \"consistent\"",
    Int(i64),
    Mode(super::SpacesMode)
);
option_union!(
    IndentSequencesSetting,
    "a boolean, \"whatever\", or \"consistent\"",
    Bool(bool),
    Mode(super::IndentSequencesMode)
);
option_union!(
    QuotedStringsRequired,
    "a boolean or \"only-when-needed\"",
    Bool(bool),
    Mode(super::QuotedStringsRequiredMode)
);

fn invalid_option_value<E: serde::de::Error>(
    value: &serde_json::Value,
    expected: &str,
) -> E {
    use serde::de::Unexpected;
    use serde_json::Value;
    let unexpected = match value {
        Value::Null => Unexpected::Unit,
        Value::Bool(value) => Unexpected::Bool(*value),
        Value::Number(value) => {
            if let Some(value) = value.as_i64() {
                Unexpected::Signed(value)
            } else if let Some(value) = value.as_u64() {
                Unexpected::Unsigned(value)
            } else {
                Unexpected::Float(
                    value
                        .as_f64()
                        .expect("JSON numbers have a numeric representation"),
                )
            }
        }
        Value::String(value) => Unexpected::Str(value),
        Value::Array(_) => Unexpected::Seq,
        Value::Object(_) => Unexpected::Map,
    };
    E::invalid_value(unexpected, &expected)
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for RuleEntry<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EntryVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for EntryVisitor<T> {
            type Value = RuleEntry<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str(
                    "a boolean, \"enable\", \"disable\", or a rule options table",
                )
            }

            fn visit_bool<E: serde::de::Error>(
                self,
                value: bool,
            ) -> Result<Self::Value, E> {
                Ok(RuleEntry::Bool(value))
            }

            fn visit_str<E: serde::de::Error>(
                self,
                value: &str,
            ) -> Result<Self::Value, E> {
                RuleSwitch::deserialize(serde::de::value::StrDeserializer::new(value))
                    .map(RuleEntry::Switch)
            }

            fn visit_map<M: MapAccess<'de>>(
                self,
                map: M,
            ) -> Result<Self::Value, M::Error> {
                let mut common = CommonOptions {
                    map,
                    level: None,
                    ignore: None,
                    ignore_from_file: None,
                };
                let specific = T::deserialize(MapAccessDeserializer::new(&mut common))?;
                Ok(RuleEntry::Options(RuleOptions {
                    level: common.level,
                    ignore: common.ignore,
                    ignore_from_file: common.ignore_from_file,
                    specific,
                }))
            }
        }

        deserializer.deserialize_any(EntryVisitor(PhantomData))
    }
}

struct CommonOptions<M> {
    map: M,
    level: Option<super::RuleLevel>,
    ignore: Option<StringOrVec>,
    ignore_from_file: Option<StringOrVec>,
}

impl<'de, M: MapAccess<'de>> MapAccess<'de> for CommonOptions<M> {
    type Error = M::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Self::Error> {
        let mut seed = seed;
        while let Some(key) = self.map.next_key_seed(OptionKeySeed(seed))? {
            match key {
                OptionKey::Specific(specific) => return Ok(Some(specific)),
                OptionKey::Common(key, next_seed) => {
                    seed = next_seed;
                    match key.as_str() {
                        "level" => self.level = self.map.next_value()?,
                        "ignore" => self.ignore = self.map.next_value()?,
                        _ => self.ignore_from_file = self.map.next_value()?,
                    }
                }
            }
        }
        Ok(None)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> Result<V::Value, Self::Error> {
        self.map.next_value_seed(seed)
    }
}

struct OptionKeySeed<K>(K);

enum OptionKey<K, V> {
    Common(String, K),
    Specific(V),
}

impl<'de, K: DeserializeSeed<'de>> DeserializeSeed<'de> for OptionKeySeed<K> {
    type Value = OptionKey<K, K::Value>;

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Self::Value, D::Error> {
        let key =
            String::deserialize(deserializer).expect("TOML option keys are strings");
        match key.as_str() {
            "level" | "ignore" | "ignore-from-file" => {
                Ok(OptionKey::Common(key, self.0))
            }
            _ => self
                .0
                .deserialize(serde::de::value::StringDeserializer::new(key))
                .map(OptionKey::Specific),
        }
    }
}

pub(crate) fn string_or_vec_items(value: &StringOrVec) -> Vec<String> {
    match value {
        StringOrVec::One(item) => vec![item.clone()],
        StringOrVec::Many(items) => items.clone(),
    }
}

fn ignore_patterns_from_string_or_vec(value: &StringOrVec) -> Vec<String> {
    match value {
        StringOrVec::One(item) => super::patterns_from_scalar(item),
        StringOrVec::Many(items) => items
            .iter()
            .flat_map(|item| super::patterns_from_scalar(item))
            .collect(),
    }
}

fn normalize_fix_policy(lint: &LintTable) -> Option<NormalizedFixConfig> {
    (lint.fixable.is_some() || lint.unfixable.is_some()).then(|| NormalizedFixConfig {
        fixable: lint
            .fixable
            .clone()
            .unwrap_or_else(|| vec![super::FixableRuleSelector::All]),
        unfixable: lint.unfixable.clone().unwrap_or_default(),
    })
}

fn normalize_per_file_ignores(
    ignores: &std::collections::BTreeMap<String, Vec<RuleSelector>>,
) -> std::collections::BTreeMap<String, Vec<String>> {
    ignores
        .iter()
        .map(|(pattern, rules)| {
            (
                pattern.clone(),
                rules.iter().map(|rule| rule.as_str().to_string()).collect(),
            )
        })
        .collect()
}

fn normalize_per_line_ignores(
    ignores: &[PerLineIgnore],
) -> Vec<NormalizedPerLineIgnore> {
    ignores
        .iter()
        .map(|entry| NormalizedPerLineIgnore {
            regex: entry.regex.clone(),
            path: entry.path.clone(),
            rules: entry
                .rules
                .iter()
                .map(|rule| rule.as_str().to_string())
                .collect(),
        })
        .collect()
}

#[must_use]
pub(crate) fn toml_value_to_yaml_owned(value: &toml::Value) -> YamlOwned {
    match value {
        toml::Value::String(text) => {
            YamlOwned::Value(ScalarOwned::String(text.clone()))
        }
        toml::Value::Integer(num) => YamlOwned::Value(ScalarOwned::Integer(*num)),
        toml::Value::Float(num) => {
            let rendered = num.to_string();
            YamlOwned::load_from_str(&rendered)
                .ok()
                .and_then(|docs| docs.into_iter().next())
                .unwrap_or(YamlOwned::Value(ScalarOwned::String(rendered)))
        }
        toml::Value::Boolean(flag) => YamlOwned::Value(ScalarOwned::Boolean(*flag)),
        toml::Value::Datetime(dt) => {
            YamlOwned::Value(ScalarOwned::String(dt.to_string()))
        }
        toml::Value::Array(items) => {
            YamlOwned::Sequence(items.iter().map(toml_value_to_yaml_owned).collect())
        }
        toml::Value::Table(table) => {
            let mut map = MappingOwned::new();
            for (key, val) in table {
                map.insert(
                    YamlOwned::Value(ScalarOwned::String(key.clone())),
                    toml_value_to_yaml_owned(val),
                );
            }
            YamlOwned::Mapping(map)
        }
    }
}

pub(crate) fn yaml_owned_to_toml_value(
    value: &YamlOwned,
) -> Result<toml::Value, String> {
    if let Some(text) = value.as_str() {
        return Ok(toml::Value::String(text.to_string()));
    }
    if let Some(flag) = value.as_bool() {
        return Ok(toml::Value::Boolean(flag));
    }
    if let Some(num) = value.as_integer() {
        return Ok(toml::Value::Integer(num));
    }
    if value.is_null() {
        return Err(
            "cannot convert null values to TOML (TOML has no null type)".to_string()
        );
    }
    if let Some(items) = value.as_sequence() {
        let out: Result<Vec<_>, _> =
            items.iter().map(yaml_owned_to_toml_value).collect();
        return out.map(toml::Value::Array);
    }
    if let Some(map) = value.as_mapping() {
        let mut out = toml::map::Map::new();
        for (key, val) in map {
            let Some(key_text) = key.as_str() else {
                return Err(format!("cannot convert non-string TOML key: {key:?}"));
            };
            out.insert(key_text.to_string(), yaml_owned_to_toml_value(val)?);
        }
        return Ok(toml::Value::Table(out));
    }
    Err("cannot convert this YAML node to TOML".to_string())
}

/// # Panics
/// Panics if serializing already-validated typed TOML rules unexpectedly stops producing
/// a TOML table.
pub fn normalize_toml_config(config: &TomlConfig) -> NormalizedConfig {
    let lint = config.merged_lint();
    let (exclude, exclude_from_file) = config.merged_exclude();
    let mut rules = lint
        .rules
        .as_ref()
        .map_or_else(std::collections::BTreeMap::new, normalized_rules_from_table);
    let rules_from_all = expand_all_rules(&mut rules);
    NormalizedConfig {
        strict: lint.strict,
        cache_dir: config.cache_dir.clone(),
        ignore_patterns: exclude.map(ignore_patterns_from_string_or_vec),
        ignore_from_files: exclude_from_file.map(string_or_vec_items),
        per_file_ignores: lint
            .per_file_ignores
            .as_ref()
            .map_or_else(std::collections::BTreeMap::new, normalize_per_file_ignores),
        per_line_ignores: lint
            .per_line_ignores
            .as_deref()
            .map_or_else(Vec::new, normalize_per_line_ignores),
        yaml_file_patterns: config.files.as_ref().and_then(|files| files.yaml.clone()),
        markdown_file_patterns: config
            .files
            .as_ref()
            .and_then(|files| files.markdown.clone()),
        markdown: config.markdown.as_ref().map(normalize_markdown_table),
        output: config.output.clone(),
        locale: config.locale.clone(),
        line_length: config.line_length,
        indent_width: config.indent_width,
        target_version: config.target_version,
        unsafe_fix: UnsafeFixConfig {
            unsafe_fixes: config.unsafe_fixes,
            extend_safe_fixes: lint.extend_safe_fixes.clone().unwrap_or_default(),
            source_version: config.source_version,
        },
        fix: normalize_fix_policy(&lint),
        rules,
        rules_from_all,
    }
}

/// Expands `ALL`, returning the rules it added rather than the table naming them.
fn expand_all_rules(
    rules: &mut std::collections::BTreeMap<String, YamlOwned>,
) -> Vec<&'static str> {
    if rules.remove("ALL").as_ref().and_then(YamlOwned::as_str) != Some("enable") {
        return Vec::new();
    }
    let added: Vec<&'static str> = crate::rules::ALL_RULE_IDS
        .into_iter()
        .filter(|id| !rules.contains_key(*id))
        .collect();
    for id in &added {
        rules.insert(
            (*id).to_string(),
            YamlOwned::Value(ScalarOwned::String("enable".into())),
        );
    }
    added
}

fn normalize_markdown_table(table: &MarkdownTable) -> NormalizedMarkdown {
    NormalizedMarkdown {
        front_matter: table.front_matter,
        fenced_blocks: table.fenced_blocks,
    }
}

pub fn normalize_yaml_config(config: &YamlConfig) -> NormalizedConfig {
    NormalizedConfig {
        strict: None,
        cache_dir: None,
        ignore_patterns: config.ignore.as_ref().map(string_or_vec_items),
        ignore_from_files: config.ignore_from_file.as_ref().map(string_or_vec_items),
        per_file_ignores: std::collections::BTreeMap::new(),
        per_line_ignores: Vec::new(),
        yaml_file_patterns: config.yaml_files.clone(),
        markdown_file_patterns: None,
        markdown: None,
        output: None,
        locale: config.locale.clone(),
        line_length: None,
        indent_width: None,
        target_version: None,
        unsafe_fix: UnsafeFixConfig::default(),
        fix: None,
        rules: config
            .rules
            .as_ref()
            .map_or_else(std::collections::BTreeMap::new, normalized_rules_from_table),
        rules_from_all: Vec::new(),
    }
}

fn normalized_rules_from_table<
    Q: Serialize,
    K: Serialize,
    A: Serialize,
    C: Serialize,
    H: Serialize,
    M: Serialize,
    O: Serialize,
    E: Serialize,
>(
    rules: &RulesTable<Q, K, A, C, H, M, O, E>,
) -> std::collections::BTreeMap<String, YamlOwned> {
    rules_table_to_value(rules)
        .as_table()
        .expect("serializing typed rules should yield a table")
        .clone()
        .into_iter()
        .map(|(name, value)| (name, toml_value_to_yaml_owned(&value)))
        .collect()
}

fn insert_serialized<T: Serialize>(
    table: &mut toml::map::Map<String, toml::Value>,
    key: &str,
    value: Option<&T>,
) {
    if let Some(value) = value {
        table.insert(
            key.to_string(),
            toml::Value::try_from(value)
                .expect("serializing typed TOML value should succeed"),
        );
    }
}

fn rules_table_to_value<
    Q: Serialize,
    K: Serialize,
    A: Serialize,
    C: Serialize,
    H: Serialize,
    M: Serialize,
    O: Serialize,
    E: Serialize,
>(
    rules: &RulesTable<Q, K, A, C, H, M, O, E>,
) -> toml::Value {
    let mut table = serialized_table(rules);
    // Flattened datetime extras serialize as private marker tables.
    table.extend(rules.extra.clone());
    toml::Value::Table(table)
}

fn serialized_table<T: Serialize>(value: &T) -> toml::map::Map<String, toml::Value> {
    toml::Table::try_from(value).expect("serializing typed TOML value should succeed")
}

/// # Panics
/// Panics if serializing the typed config into TOML unexpectedly fails.
#[must_use]
pub fn toml_config_to_value(config: &TomlConfig) -> toml::Value {
    let mut table = serialized_table(config);
    if let Some(lint) = config.lint.as_ref() {
        table.insert("lint".to_string(), lint_table_to_value(lint));
    }
    if let Some(rules) = config.rules.as_ref() {
        table.insert("rules".to_string(), rules_table_to_value(rules));
    }
    table.extend(config.extra.clone());
    toml::Value::Table(table)
}

fn lint_table_to_value(lint: &LintTable) -> toml::Value {
    let mut table = serialized_table(lint);
    if let Some(rules) = lint.rules.as_ref() {
        table.insert("rules".to_string(), rules_table_to_value(rules));
    }
    toml::Value::Table(table)
}

fn insert_string_array(
    table: &mut toml::map::Map<String, toml::Value>,
    key: &str,
    values: &[String],
) {
    table.insert(
        key.to_string(),
        toml::Value::Array(
            values
                .iter()
                .map(|item| toml::Value::String(item.clone()))
                .collect(),
        ),
    );
}

fn normalized_rules_to_toml_value(
    rules: &std::collections::BTreeMap<String, YamlOwned>,
) -> toml::Value {
    let mut table = toml::map::Map::new();
    for (name, value) in rules {
        table.insert(
            name.clone(),
            yaml_owned_to_toml_value(value)
                .expect("normalized config should only contain TOML-compatible values"),
        );
    }
    toml::Value::Table(table)
}

#[must_use]
pub fn normalized_config_to_toml_value(config: &NormalizedConfig) -> toml::Value {
    let mut table = toml::map::Map::new();

    if let Some(cache_dir) = &config.cache_dir {
        table.insert(
            "cache-dir".to_string(),
            toml::Value::String(cache_dir.clone()),
        );
    }

    if let Some(files) = normalized_files_to_toml_value(config) {
        table.insert("files".to_string(), files);
    }

    if let Some(markdown) = config.markdown.as_ref() {
        table.insert(
            "markdown".to_string(),
            normalized_markdown_to_toml_value(markdown),
        );
    }

    insert_serialized(&mut table, "output", config.output.as_ref());

    if let Some(ignore_from_file) = config.ignore_from_files.as_ref() {
        insert_string_array(&mut table, "exclude-from-file", ignore_from_file);
    } else if let Some(ignore) = config.ignore_patterns.as_ref() {
        insert_string_array(&mut table, "exclude", ignore);
    }

    if let Some(locale) = config.locale.as_ref() {
        table.insert("locale".to_string(), toml::Value::String(locale.clone()));
    }

    insert_serialized(&mut table, "line-length", config.line_length.as_ref());
    insert_serialized(&mut table, "indent-width", config.indent_width.as_ref());
    insert_serialized(&mut table, "target-version", config.target_version.as_ref());
    let unsafe_fix = &config.unsafe_fix;
    insert_serialized(
        &mut table,
        "source-version",
        unsafe_fix.source_version.as_ref(),
    );
    insert_serialized(&mut table, "unsafe-fixes", unsafe_fix.unsafe_fixes.as_ref());

    let lint = normalized_lint_to_toml_table(config);
    if !lint.is_empty() {
        table.insert("lint".to_string(), toml::Value::Table(lint));
    }

    toml::Value::Table(table)
}

fn normalized_lint_to_toml_table(
    config: &NormalizedConfig,
) -> toml::map::Map<String, toml::Value> {
    let mut table = toml::map::Map::new();
    insert_serialized(&mut table, "strict", config.strict.as_ref());
    if let Some(fix) = config.fix.as_ref() {
        insert_serialized(&mut table, "fixable", Some(&fix.fixable));
        insert_serialized(&mut table, "unfixable", Some(&fix.unfixable));
    }
    let promoted = &config.unsafe_fix.extend_safe_fixes;
    if !promoted.is_empty() {
        insert_serialized(&mut table, "extend-safe-fixes", Some(promoted));
    }
    if !config.per_file_ignores.is_empty() {
        insert_serialized(
            &mut table,
            "per-file-ignores",
            Some(&config.per_file_ignores),
        );
    }
    if !config.per_line_ignores.is_empty() {
        table.insert(
            "per-line-ignores".to_string(),
            normalized_per_line_ignores_to_toml_value(&config.per_line_ignores),
        );
    }
    if !config.rules.is_empty() {
        table.insert(
            "rules".to_string(),
            normalized_rules_to_toml_value(&config.rules),
        );
    }
    table
}

fn normalized_files_to_toml_value(config: &NormalizedConfig) -> Option<toml::Value> {
    let mut table = toml::map::Map::new();
    if let Some(yaml) = config.yaml_file_patterns.as_ref() {
        insert_string_array(&mut table, "yaml", yaml);
    }
    if let Some(markdown) = config.markdown_file_patterns.as_ref() {
        insert_string_array(&mut table, "markdown", markdown);
    }
    (!table.is_empty()).then_some(toml::Value::Table(table))
}

fn normalized_markdown_to_toml_value(markdown: &NormalizedMarkdown) -> toml::Value {
    let mut table = toml::map::Map::new();
    table.insert(
        "front-matter".to_string(),
        toml::Value::Boolean(markdown.front_matter.unwrap_or(true)),
    );
    table.insert(
        "fenced-blocks".to_string(),
        toml::Value::Boolean(markdown.fenced_blocks.unwrap_or(true)),
    );
    toml::Value::Table(table)
}

fn normalized_per_line_ignores_to_toml_value(
    per_line_ignores: &[NormalizedPerLineIgnore],
) -> toml::Value {
    toml::Value::Array(
        per_line_ignores
            .iter()
            .map(|entry| {
                let mut table = toml::map::Map::new();
                if let Some(regex) = entry.regex.as_ref() {
                    table.insert(
                        "regex".to_string(),
                        toml::Value::String(regex.clone()),
                    );
                }
                if let Some(path) = entry.path.as_ref() {
                    table.insert("path".to_string(), toml::Value::String(path.clone()));
                }
                insert_string_array(&mut table, "rules", &entry.rules);
                toml::Value::Table(table)
            })
            .collect(),
    )
}
