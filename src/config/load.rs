use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::config::env::Env;
use crate::config::paths::{
    FileOrders, IgnoreFile, PathGlob, build_ignore_matcher, build_per_file_ignores,
    build_per_line_ignores, compiled_ignore_lines, fits_any_folder, read_ignore_files,
};
use crate::config::usage::Usage;
use crate::config::{RuleConfig, YamlLintConfig, unknown_rule_error};
use crate::config_schema::{
    FixConfig, NormalizedConfig, NormalizedMarkdown, format_keys,
    normalize_toml_config, normalized_config_to_toml_value, parse_toml_config_str,
    validate_toml_config,
};
use crate::format::FormatSettings;
use crate::rules::key_ordering::KeyOrder;
use crate::rules::sequence_ordering::SequenceOrder;
use crate::rules::{key_ordering, quoted_strings, schema, sequence_ordering};
use crate::yaml_dom::{ScalarOwned, YamlOwned};

impl YamlLintConfig {
    /// `None` when a pyproject.toml has no `[tool.ryl]` table.
    pub(super) fn from_toml(
        text: &str,
        pyproject: bool,
    ) -> Result<Option<Self>, String> {
        let Some(config) = parse_toml_config_str(text, pyproject)? else {
            return Ok(None);
        };
        validate_toml_config(&config)?;
        let normalized = normalize_toml_config(&config);
        let mut cfg = Self {
            deprecated_keys: config.deprecated_keys(),
            ignore_from_file_key: if config.exclude_from_file.is_some() {
                "exclude-from-file"
            } else {
                "ignore-from-file"
            },
            format: FormatSettings::new(
                config.format.unwrap_or_default(),
                format_keys(text, pyproject),
            ),
            ..Self::default()
        };
        cfg.apply_normalized_config(normalized);
        Ok(Some(cfg))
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
        // Without directives, the configured schemas are the same for every document.
        if self.schema_request().is_some() && !self.schema_directives() {
            self.look_up_schema(env);
            return Ok(());
        }
        self.resolved.schema_store = crate::rules::schema::net::schema_store(env);
        match crate::rules::schema::prepare(self, base, env)? {
            crate::rules::schema::Preparation::Ready(schema) => {
                self.resolved.schema = schema;
                self.look_up_schema(env);
            }
            crate::rules::schema::Preparation::NeedsRemotePreparation => {
                self.resolved.needs_remote_preparation = true;
            }
        }
        Ok(())
    }

    fn lookup_key(&self, entry: &schema::store::Entry) -> String {
        let pins = self.rule_option(schema::ID, "pins");
        format!("{} {pins:?}", entry.addresses[0])
    }

    /// Takes the schemas that preparing `prepared`, a copy of this config, loaded.
    #[cfg(feature = "lsp")]
    pub(crate) fn adopt_schemas(&mut self, prepared: &Self) {
        self.resolved = prepared.resolved.clone();
    }

    /// Frees the compiled patterns of a copy that is kept for its schemas.
    #[cfg(feature = "lsp")]
    pub(crate) fn release_patterns(&mut self) {
        self.ignore_matcher = None;
        self.yaml_matcher = None;
        self.markdown_matcher = None;
        self.per_file_ignore_matchers = Vec::new();
        self.per_line_ignore_matchers = Vec::new();
        self.key_orders = Vec::new();
        self.sequence_orders = Vec::new();
        self.prose = Vec::new();
        for filter in self
            .rules
            .values_mut()
            .filter_map(|rule| rule.filter.as_mut())
        {
            filter.matcher = None;
        }
    }

    pub(crate) fn share_lookups(&mut self, lookups: &schema::Lookups) {
        self.resolved.lookups = Arc::clone(lookups);
    }

    /// Shares this file's finished lookup through `lookups`, or refuses it where they
    /// would hold more than `bytes` or `resources`.
    #[cfg(feature = "lsp")]
    pub(crate) fn retain_lookup(
        &mut self,
        lookups: &schema::Lookups,
        bytes: usize,
        resources: usize,
    ) {
        if let Some(found) = self.resolved.looked_up.clone()
            && let Some([entry]) = self.schema_request().map(|it| it.listed.as_slice())
        {
            let key = self.lookup_key(entry);
            let mut lookups = lookups.lock().expect("schema lookup lock");
            let held = |size: fn(&schema::LookedUp) -> usize| {
                size(&found) + lookups.values().map(|found| size(found)).sum::<usize>()
            };
            let refused = held(|found| found.bytes) > bytes
                || held(|found| found.resources) > resources;
            let kept = lookups.entry(key).or_insert_with(|| {
                if refused {
                    let reason = "the server's limit for looked-up schemas is reached";
                    Arc::new(schema::LookedUp::failed(entry.unusable(reason)))
                } else {
                    found
                }
            });
            self.resolved.looked_up = Some(Arc::clone(kept));
        }
    }

    pub(super) fn look_up_schema(&mut self, env: &dyn Env) {
        let request = self.resolved.schema_request.clone();
        self.resolved.needs_remote_preparation = false;
        self.resolved.looked_up = match request
            .as_deref()
            .map_or(&[][..], |request| request.listed.as_slice())
        {
            [] => None,
            [entry] => {
                let key = self.lookup_key(entry);
                let lookups = Arc::clone(&self.resolved.lookups);
                let mut lookups = lookups.lock().expect("schema lookup lock");
                if !lookups.contains_key(&key)
                    && let Some(found) = crate::rules::schema::look_up(self, entry, env)
                {
                    lookups.insert(key.clone(), Arc::new(found));
                }
                let found = lookups.get(&key).cloned();
                self.resolved.needs_remote_preparation = found.is_none();
                found
            }
            entries => {
                let path = request
                    .as_deref()
                    .and_then(|request| request.path.as_deref());
                Some(Arc::new(crate::rules::schema::LookedUp::ambiguous(
                    entries,
                    path.expect("only a named file is looked up"),
                )))
            }
        };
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
                    });
                (globs.collect(), order(entry))
            })
            .collect()
    }

    fn path_globs(&self) -> impl Iterator<Item = &str> {
        let in_rules = [
            (key_ordering::ID, "orders"),
            (sequence_ordering::ID, "orders"),
            (schema::ID, "schemas"),
        ]
        .into_iter()
        .filter_map(|(rule, option)| self.rule_option(rule, option)?.as_sequence())
        .flatten()
        .filter_map(|entry| entry.as_mapping_get("files")?.as_sequence())
        .flatten()
        .filter_map(YamlOwned::as_str);
        let prose = self.format.targets().prose.iter();
        (self.per_file_ignores.keys().map(String::as_str))
            .chain((self.per_line_ignores.iter()).filter_map(|e| e.path.as_deref()))
            .chain(in_rules)
            .chain(prose.flat_map(|entry| &entry.files).map(String::as_str))
    }

    pub(super) fn fits_any_folder(&self) -> bool {
        self.path_globs().all(fits_any_folder)
    }

    /// What the config's patterns cost to compile, `ignore_files` included.
    fn pattern_usage<'a>(
        &self,
        ignore_files: impl Iterator<Item = &'a IgnoreFile>,
    ) -> Usage {
        let rule_filters = (self.rules.values())
            .filter_map(|rule| Some(&rule.filter.as_ref()?.patterns));
        let ignore_lines = [
            &self.ignore_patterns,
            &self.yaml_file_patterns,
            &self.markdown_file_patterns,
        ]
        .into_iter()
        .chain(rule_filters)
        .chain(ignore_files.map(|file| &file.lines))
        .flat_map(|lines| compiled_ignore_lines(lines));
        let tally = |(count, bytes), text: &str| (count + 1, bytes + text.len());
        let (ignore_patterns, ignore_bytes) = ignore_lines.fold((0, 0), tally);
        let (path_globs, glob_bytes) = self.path_globs().fold((0, 0), tally);
        let regexes_in_rules: usize = [
            (key_ordering::ID, "ignored-keys"),
            (quoted_strings::ID, "extra-required"),
            (quoted_strings::ID, "extra-required-flow"),
            (quoted_strings::ID, "extra-allowed"),
        ]
        .into_iter()
        .filter_map(|(rule, option)| self.rule_option(rule, option)?.as_sequence())
        .map(Vec::len)
        .sum();
        let prose = self.format.targets().prose.iter();
        let per_line = self.per_line_ignores.iter();
        Usage {
            regexes: regexes_in_rules
                + prose
                    .map(|entry| entry.protected_patterns.len())
                    .sum::<usize>()
                + per_line.filter(|entry| entry.regex.is_some()).count(),
            path_globs,
            ignore_patterns,
            pattern_bytes: ignore_bytes + glob_bytes,
            ..Usage::default()
        }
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

        let mut bytes_read = 0;
        let ignore_files = read_ignore_files(
            &self.ignore_from_files,
            self.ignore_from_file_key,
            envx,
            base_dir,
            &mut bytes_read,
        )?;
        let mut rule_ignore_files = Vec::new();
        for rule in self.rules.values() {
            rule_ignore_files.push(read_ignore_files(
                (rule.filter.as_ref()).map_or(&[], |filter| &filter.from_files),
                "ignore-from-file",
                envx,
                base_dir,
                &mut bytes_read,
            )?);
        }
        self.usage = self.pattern_usage(
            ignore_files
                .iter()
                .chain(rule_ignore_files.iter().flatten()),
        );
        self.usage.check()?;

        self.ignore_matcher = build_ignore_matcher(
            &self.ignore_patterns,
            &ignore_files,
            self.ignore_from_file_key,
            base_dir,
            self.path_case.is_insensitive(),
        )?;
        self.ignore_patterns
            .extend(ignore_files.into_iter().flat_map(|file| file.lines));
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

        self.build_file_kind_matchers(base_dir)?;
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

        for (rule, files) in self.rules.values_mut().zip(rule_ignore_files) {
            rule.build_filter(files, base_dir, self.path_case.is_insensitive())?;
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
