use std::path::Path;
use std::sync::LazyLock;

use ryl::config::{Overrides, YamlLintConfig, discover_config};
use ryl::rules::{
    block_scalar_chomping, key_ordering, merge_keys, new_line_at_end_of_file,
    new_lines, sequence_ordering, trailing_spaces, unicode_line_breaks, yaml_directive,
};

#[derive(Debug, Clone)]
pub struct Span {
    pub rule: &'static str,
    pub line: usize,
    pub column: usize,
}

const TRIGGER_ALL_RULES: &str = "rules:
  anchors:
    forbid-undeclared-aliases: true
    forbid-duplicated-anchors: true
    forbid-unused-anchors: true
  braces: enable
  brackets: enable
  colons: enable
  commas: enable
  comments: enable
  comments-indentation: enable
  document-end: enable
  document-start: enable
  empty-lines: enable
  empty-values: enable
  float-values:
    require-numeral-before-decimal: true
    forbid-scientific-notation: true
    forbid-nan: true
    forbid-inf: true
  hyphens: enable
  indentation:
    spaces: 2
    indent-sequences: true
  key-duplicates: enable
  key-ordering: enable
  line-length:
    max: 20
    allow-non-breakable-words: false
  new-line-at-end-of-file: enable
  new-lines:
    type: unix
  octal-values: enable
  quoted-strings:
    quote-type: single
    required: only-when-needed
  trailing-spaces: enable
  truthy: enable
";

#[must_use]
pub fn trigger_all_config() -> &'static YamlLintConfig {
    static CONFIG: LazyLock<YamlLintConfig> = LazyLock::new(|| {
        YamlLintConfig::from_yaml_str(TRIGGER_ALL_RULES)
            .expect("property-check trigger config must parse")
    });
    &CONFIG
}

// `tags` is ryl-only, so it is configured through TOML rather than the YAML
// trigger above (yamllint-compatible YAML config rejects ryl-only rules).
const TAGS_RULE_TOML: &str = "[rules.tags]
forbid-unsafe-tags = true
forbid-removed-types = true
allowed-tags = [\"!keep\"]
";

// `orders` is TOML-only and compiled when a config file loads, so this config comes
// from a file; its wildcards reach mapping values and sequence items at any depth.
const ORDERS_TOML: &str = "[rules.key-ordering]

[[rules.key-ordering.orders]]
files = ['*']
path = '$.*[*]'
keys = ['b', 'a']

[[rules.key-ordering.orders]]
files = ['*']
path = '$[*].*'
keys = ['b', 'a']
unlisted = 'keep'

[[rules.sequence-ordering.orders]]
path = '$[*]'
by = 'a'

[[rules.sequence-ordering.orders]]
path = '$.*'
";

fn orders_config() -> &'static YamlLintConfig {
    static CONFIG: LazyLock<(tempfile::TempDir, YamlLintConfig)> =
        LazyLock::new(|| {
            let dir = tempfile::tempdir().expect("tempdir");
            let file = dir.path().join(".ryl.toml");
            std::fs::write(&file, ORDERS_TOML).expect("write config");
            let overrides = Overrides {
                config_file: Some(file),
                config_data: None,
            };
            let config = discover_config(&[], &overrides).expect("orders config loads");
            (dir, config.config)
        });
    &CONFIG.1
}

fn schema_config() -> &'static YamlLintConfig {
    static CONFIG: LazyLock<(tempfile::TempDir, YamlLintConfig)> =
        LazyLock::new(|| {
            let dir = tempfile::tempdir().unwrap();
            let ctx =
                crate::cli_schema_rule::config(dir.path(), &serde_json::json!(false));
            (dir, ctx.config)
        });
    &CONFIG.1
}

#[must_use]
pub fn tags_config() -> &'static YamlLintConfig {
    static CONFIG: LazyLock<YamlLintConfig> = LazyLock::new(|| {
        YamlLintConfig::from_toml_str(TAGS_RULE_TOML)
            .expect("property-check tags trigger config must parse")
    });
    &CONFIG
}

// `check-canonical` / `forbid-merge-key-shadowing` are ryl-only (TOML), so the
// canonical/merge paths of `key-duplicates` are fuzzed through this config in
// addition to the default YAML one above.
const KEY_DUPLICATES_CANONICAL_TOML: &str = "[rules.key-duplicates]
check-canonical = true
forbid-merge-key-shadowing = true
forbid-duplicated-merge-keys = true
";

#[must_use]
pub fn anchors_forbidden_configs() -> &'static [YamlLintConfig; 2] {
    static CONFIGS: LazyLock<[YamlLintConfig; 2]> = LazyLock::new(|| {
        ["forbid-anchors-and-aliases", "forbid-aliases"].map(|option| {
            YamlLintConfig::from_toml_str(&format!(
                "[lint.rules.anchors]\n\
             {option} = true\n\
             forbid-undeclared-aliases = true\n\
             forbid-duplicated-anchors = true\n\
             forbid-unused-anchors = true\n\
             forbid-ambiguous-anchor-alias-names = true\n",
            ))
            .expect("property-check forbidden anchors config must parse")
        })
    });
    &CONFIGS
}

#[must_use]
pub fn key_duplicates_canonical_config() -> &'static YamlLintConfig {
    static CONFIG: LazyLock<YamlLintConfig> = LazyLock::new(|| {
        YamlLintConfig::from_toml_str(KEY_DUPLICATES_CANONICAL_TOML)
            .expect("property-check key-duplicates canonical config must parse")
    });
    &CONFIG
}

// `allow-any-open-indent` is ryl-only (TOML), so the open-block-indent acceptance
// path of `comments-indentation` is fuzzed through this config in addition to the
// default (option-off) YAML one above.
const COMMENTS_INDENTATION_OPEN_TOML: &str = "[rules.comments-indentation]
allow-any-open-indent = true
";

#[must_use]
pub fn comments_indentation_open_config() -> &'static YamlLintConfig {
    static CONFIG: LazyLock<YamlLintConfig> = LazyLock::new(|| {
        YamlLintConfig::from_toml_str(COMMENTS_INDENTATION_OPEN_TOML)
            .expect("property-check comments-indentation open config must parse")
    });
    &CONFIG
}

// `dash-on-own-line` is ryl-only (TOML), so the dash-on-own-line path of `hyphens` is
// fuzzed through this config in addition to the default YAML one above.
const HYPHENS_DASH_ON_OWN_LINE_TOML: &str = "[rules.hyphens]
dash-on-own-line = true
";

#[must_use]
pub fn hyphens_dash_on_own_line_config() -> &'static YamlLintConfig {
    static CONFIG: LazyLock<YamlLintConfig> = LazyLock::new(|| {
        YamlLintConfig::from_toml_str(HYPHENS_DASH_ON_OWN_LINE_TOML)
            .expect("property-check hyphens dash-on-own-line config must parse")
    });
    &CONFIG
}

#[must_use]
pub fn empty_values_keys_config() -> &'static YamlLintConfig {
    static CONFIG: LazyLock<YamlLintConfig> = LazyLock::new(|| {
        YamlLintConfig::from_toml_str(
            "[lint.rules.empty-values]\nforbid-empty-keys = true\n",
        )
        .expect("property-check empty-values keys config must parse")
    });
    &CONFIG
}

#[must_use]
pub fn document_end_forbidden_config() -> &'static YamlLintConfig {
    static CONFIG: LazyLock<YamlLintConfig> = LazyLock::new(|| {
        YamlLintConfig::from_yaml_str("rules: {document-end: {present: false}}")
            .expect("property-check forbidden document-end config must parse")
    });
    &CONFIG
}

// The trigger-all config pins `spaces: 2`; this one fuzzes step latching.
const INDENTATION_CONSISTENT_YAML: &str = "rules:
  indentation:
    spaces: consistent
    indent-sequences: consistent
    check-multi-line-strings: true
";

#[must_use]
pub fn indentation_consistent_config() -> &'static YamlLintConfig {
    static CONFIG: LazyLock<YamlLintConfig> = LazyLock::new(|| {
        YamlLintConfig::from_yaml_str(INDENTATION_CONSISTENT_YAML)
            .expect("property-check consistent indentation config must parse")
    });
    &CONFIG
}

// The trigger-all config reports every long line; this one reads each as a mapping first.
const LINE_LENGTH_INLINE_YAML: &str = "rules:
  line-length:
    max: 5
    allow-non-breakable-inline-mappings: true
";

fn line_length_inline_config() -> &'static YamlLintConfig {
    static CONFIG: LazyLock<YamlLintConfig> = LazyLock::new(|| {
        YamlLintConfig::from_yaml_str(LINE_LENGTH_INLINE_YAML)
            .expect("property-check inline line-length config must parse")
    });
    &CONFIG
}

macro_rules! collect_standard {
    ($spans:ident, $cfg:expr, $content:expr, $module:path) => {{
        use $module as rule;
        let resolved = rule::Config::resolve($cfg);
        for violation in rule::check($content, &resolved) {
            $spans.push(Span {
                rule: rule::ID,
                line: violation.line,
                column: violation.column,
            });
        }
    }};
}

#[must_use]
pub fn collect_spans(content: &str, cfg: &YamlLintConfig) -> Vec<Span> {
    let mut spans = Vec::new();
    collect_standard!(spans, cfg, content, ryl::rules::anchors);
    for config in anchors_forbidden_configs() {
        collect_standard!(spans, config, content, ryl::rules::anchors);
    }
    collect_standard!(spans, cfg, content, ryl::rules::braces);
    collect_standard!(spans, cfg, content, ryl::rules::brackets);
    collect_standard!(spans, cfg, content, ryl::rules::colons);
    collect_standard!(spans, cfg, content, ryl::rules::commas);
    collect_standard!(spans, cfg, content, ryl::rules::comments);
    collect_standard!(spans, cfg, content, ryl::rules::comments_indentation);
    collect_standard!(
        spans,
        comments_indentation_open_config(),
        content,
        ryl::rules::comments_indentation
    );
    collect_standard!(spans, cfg, content, ryl::rules::document_end);
    collect_standard!(
        spans,
        document_end_forbidden_config(),
        content,
        ryl::rules::document_end
    );
    collect_standard!(spans, cfg, content, ryl::rules::document_start);
    collect_standard!(spans, cfg, content, ryl::rules::empty_lines);
    collect_standard!(spans, cfg, content, ryl::rules::empty_values);
    collect_standard!(
        spans,
        empty_values_keys_config(),
        content,
        ryl::rules::empty_values
    );
    collect_standard!(spans, cfg, content, ryl::rules::float_values);
    collect_standard!(spans, cfg, content, ryl::rules::hyphens);
    collect_standard!(
        spans,
        hyphens_dash_on_own_line_config(),
        content,
        ryl::rules::hyphens
    );
    collect_standard!(spans, cfg, content, ryl::rules::indentation);
    collect_standard!(
        spans,
        indentation_consistent_config(),
        content,
        ryl::rules::indentation
    );
    collect_standard!(spans, cfg, content, ryl::rules::key_duplicates);
    collect_standard!(
        spans,
        key_duplicates_canonical_config(),
        content,
        ryl::rules::key_duplicates
    );
    for config in [cfg, orders_config()] {
        let resolved = key_ordering::Config::resolve(config, Path::new("t.yaml"));
        for violation in key_ordering::check(content, &resolved) {
            spans.push(Span {
                rule: key_ordering::ID,
                line: violation.line,
                column: violation.column,
            });
        }
    }
    let resolved =
        sequence_ordering::Config::resolve(orders_config(), Path::new("t.yaml"));
    for violation in sequence_ordering::check(content, &resolved) {
        spans.push(Span {
            rule: sequence_ordering::ID,
            line: violation.line,
            column: violation.column,
        });
    }
    collect_standard!(spans, cfg, content, ryl::rules::line_length);
    collect_standard!(
        spans,
        line_length_inline_config(),
        content,
        ryl::rules::line_length
    );
    collect_standard!(spans, cfg, content, ryl::rules::octal_values);
    collect_standard!(spans, cfg, content, ryl::rules::quoted_strings);
    collect_standard!(spans, cfg, content, ryl::rules::schema_dependent_values);
    collect_standard!(spans, tags_config(), content, ryl::rules::tags);
    for hit in ryl::rules::schema::check(content, schema_config(), Path::new("in.yaml"))
    {
        spans.push(Span {
            rule: "schema",
            line: hit.line,
            column: hit.column,
        });
    }
    collect_standard!(spans, cfg, content, ryl::rules::truthy);

    if let Some(violation) = new_line_at_end_of_file::check(content) {
        spans.push(Span {
            rule: new_line_at_end_of_file::ID,
            line: violation.line,
            column: violation.column,
        });
    }
    let new_lines_cfg = new_lines::Config::resolve(cfg);
    if let Some(violation) =
        new_lines::check(content, new_lines_cfg, new_lines::platform_newline())
    {
        spans.push(Span {
            rule: new_lines::ID,
            line: violation.line,
            column: violation.column,
        });
    }
    for violation in trailing_spaces::check(content) {
        spans.push(Span {
            rule: trailing_spaces::ID,
            line: violation.line,
            column: violation.column,
        });
    }
    for violation in unicode_line_breaks::check(content) {
        spans.push(Span {
            rule: unicode_line_breaks::ID,
            line: violation.line,
            column: violation.column,
        });
    }
    for violation in merge_keys::check(content) {
        spans.push(Span {
            rule: merge_keys::ID,
            line: violation.line,
            column: violation.column,
        });
    }
    static TARGET_1_2: LazyLock<YamlLintConfig> = LazyLock::new(|| {
        YamlLintConfig::from_toml_str("target-version = \"1.2\"\n")
            .expect("target 1.2 config must parse")
    });
    let directive_cfg = yaml_directive::Config::resolve(&TARGET_1_2);
    for violation in yaml_directive::check(content, directive_cfg) {
        spans.push(Span {
            rule: yaml_directive::ID,
            line: violation.line,
            column: violation.column,
        });
    }
    for violation in block_scalar_chomping::check(content) {
        spans.push(Span {
            rule: block_scalar_chomping::ID,
            line: violation.line,
            column: violation.column,
        });
    }

    spans
}

/// Character length of each line under the YAML 1.2 break set (`\r\n`, `\r`, `\n`),
/// keeping a trailing empty line after a final break (like `str::split('\n')`) so a
/// span on the phantom final line stays in bounds. Must match the rules' CR-aware
/// line model, else a CR-aware span reads as out-of-bounds.
#[must_use]
pub fn line_char_lengths(content: &str) -> Vec<usize> {
    let mut lengths = Vec::new();
    let mut current = 0usize;
    let mut chars = content.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\n' => {
                lengths.push(current);
                current = 0;
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                lengths.push(current);
                current = 0;
            }
            _ => current += 1,
        }
    }
    lengths.push(current);
    lengths
}

pub fn check_spans_in_bounds(content: &str, spans: &[Span]) -> Result<(), String> {
    let lengths = line_char_lengths(content);
    for span in spans {
        if span.line < 1 || span.line > lengths.len() {
            return Err(format!(
                "rule `{}` reported line {} outside 1..={} for input {content:?}",
                span.rule,
                span.line,
                lengths.len()
            ));
        }
        let max_column = lengths[span.line - 1] + 1;
        if span.column < 1 || span.column > max_column {
            return Err(format!(
                "rule `{}` reported column {} outside 1..={} on line {} for input {content:?}",
                span.rule, span.column, max_column, span.line
            ));
        }
    }
    Ok(())
}
