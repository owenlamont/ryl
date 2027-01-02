use std::fmt::Write;

use crate::config::YamlLintConfig;
use crate::rules::schema::{MAX_SCHEMA_BYTES, MAX_SCHEMA_RESOURCES};
use crate::user_regex::MAX_REGEXES;

/// A compiled path glob takes about 47 KB.
const MAX_PATH_GLOBS: usize = 5000;
const MAX_IGNORE_PATTERNS: usize = 50_000;
const MAX_PATTERN_BYTES: usize = 384 * 1024;
const MAX_SETTINGS_BYTES: usize = 16 * 1024 * 1024;

/// How many times the limits of one config all the configs of a run may use together.
const RUN_SHARE: usize = 4;

/// What holding a config, or every config of a run, costs.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Usage {
    pub(super) regexes: usize,
    pub(super) path_globs: usize,
    pub(super) ignore_patterns: usize,
    pub(super) pattern_bytes: usize,
    pub(super) schema_bytes: usize,
    pub(super) schema_resources: usize,
    pub(super) settings_bytes: usize,
}

impl Usage {
    fn exceeded(&self, share: usize) -> Option<String> {
        [
            (self.path_globs, MAX_PATH_GLOBS, "path globs"),
            (
                self.ignore_patterns,
                MAX_IGNORE_PATTERNS,
                "ignore and [files] patterns",
            ),
            (
                self.pattern_bytes,
                MAX_PATTERN_BYTES,
                "bytes of ignore patterns, [files] patterns and path globs",
            ),
            (self.regexes, MAX_REGEXES, "regexes"),
            (self.schema_bytes, MAX_SCHEMA_BYTES, "bytes of schemas"),
            (self.schema_resources, MAX_SCHEMA_RESOURCES, "schemas"),
            (self.settings_bytes, MAX_SETTINGS_BYTES, "bytes of settings"),
        ]
        .into_iter()
        .map(|(total, limit, what)| (total, limit * share, what))
        .find(|(total, limit, _)| total > limit)
        .map(|(total, limit, what)| format!("{total} {what}; the limit is {limit}"))
    }

    pub(super) fn check(&self) -> Result<(), String> {
        self.exceeded(1)
            .map_or(Ok(()), |excess| Err(format!("invalid config: {excess}")))
    }

    /// Adds a config to this total of a run.
    pub(crate) fn add(&mut self, config: &YamlLintConfig) -> Result<(), String> {
        let (schema_bytes, schema_resources) = config.schema_usage();
        let mut settings = Length(0);
        write!(settings, "{config:?}").expect("counting bytes is infallible");
        self.regexes += config.usage.regexes;
        self.path_globs += config.usage.path_globs;
        self.ignore_patterns += config.usage.ignore_patterns;
        self.pattern_bytes += config.usage.pattern_bytes;
        self.schema_bytes += schema_bytes;
        self.schema_resources += schema_resources;
        self.settings_bytes += settings.0;
        self.exceeded(RUN_SHARE).map_or(Ok(()), |excess| {
            Err(format!("the configs of this run together hold {excess}"))
        })
    }
}

struct Length(usize);

impl Write for Length {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.0 += text.len();
        Ok(())
    }
}
