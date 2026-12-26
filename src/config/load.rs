use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::config::env::Env;
use crate::config::paths::{
    FileOrders, PathGlob, build_ignore_matcher, build_per_file_ignores,
    build_per_line_ignores,
};
use crate::config::{RuleConfig, YamlLintConfig, unknown_rule_error};
use crate::config_schema::{
    FixConfig, NormalizedConfig, NormalizedMarkdown, TomlConfig, format_keys,
    normalize_toml_config, normalized_config_to_toml_value, parse_toml_config_str,
    validate_toml_config,
};
use crate::format::FormatSettings;
use crate::rules::key_ordering::KeyOrder;
use crate::rules::sequence_ordering::SequenceOrder;
use crate::rules::{key_ordering, sequence_ordering};
use crate::yaml_dom::{ScalarOwned, YamlOwned};

impl YamlLintConfig {
    pub(super) fn from_toml_str_with_env(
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

    pub(super) fn merge_from(&mut self, mut other: Self) {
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

    pub(super) fn apply_normalized_config(&mut self, normalized: NormalizedConfig) {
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
            self.fix = fix.clone();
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

pub(super) fn deep_merge_yaml_owned(dst: &mut YamlOwned, src: &YamlOwned) {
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
        fix: (config.fix != FixConfig::default()).then(|| config.fix.clone()),
        rules: config
            .rules
            .iter()
            .map(|(name, rule)| (name.clone(), rule.value.clone()))
            .collect(),
        rules_from_all: Vec::new(),
    }
}
