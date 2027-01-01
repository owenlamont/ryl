use std::sync::{Arc, LazyLock};

use regex::{Captures, Error, Regex, RegexBuilder};

use crate::config::YamlLintConfig;
use crate::yaml_dom::YamlOwned;

pub(crate) const MAX_REGEXES: usize = 100;
const MAX_REGEX_BYTES: usize = 1024 * 1024;
/// Each thread that matches a regex fills its own cache.
const MAX_CACHE_BYTES: usize = 256 * 1024;

static BRACES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?s)\\[bpPxuU]\{|\\.|\[\^?\]?(?:\\.|[^\\\]])*\]",
        r"|\{(?:[0-9]+(?:,[0-9]*)?|,[0-9]*)\}|\{"
    ))
    .expect("brace pattern is valid")
});

/// Compiles a pattern from a config. One the engine rejects is retried reading `{` as
/// Python does for yamllint: a literal unless it opens a repeat count, whose lower bound
/// may be left out.
///
/// # Errors
/// Returns the engine's error for the pattern as written when both readings fail, unless
/// the retried one is only too large.
pub(crate) fn compile(pattern: &str) -> Result<Regex, Error> {
    let build = |pattern: &str| {
        RegexBuilder::new(pattern)
            .size_limit(MAX_REGEX_BYTES)
            .dfa_size_limit(MAX_CACHE_BYTES)
            .build()
    };
    build(pattern).or_else(|error| {
        let python =
            BRACES.replace_all(pattern, |found: &Captures<'_>| match &found[0] {
                "{" => r"\{".to_owned(),
                up_to if up_to.starts_with("{,") => up_to.replacen('{', "{0", 1),
                other => other.to_owned(),
            });
        build(&python).map_err(|retried| match retried {
            Error::CompiledTooBig(_) => retried,
            _ => error,
        })
    })
}

/// Compiles a rule option's validated patterns. Share the result: a cloned [`Regex`]
/// fills match caches of its own.
pub(crate) fn compile_option(
    cfg: &YamlLintConfig,
    rule: &str,
    option: &str,
) -> Arc<[Regex]> {
    let patterns = cfg.rule_option(rule, option);
    (patterns
        .and_then(YamlOwned::as_sequence)
        .into_iter()
        .flatten())
    .map(|entry| {
        let pattern = entry.as_str().expect("validated regex string");
        compile(pattern).expect("validated regex")
    })
    .collect()
}

/// Checks how many patterns a config passes to [`compile`].
///
/// # Errors
/// Returns a config error when there are too many.
pub(crate) fn check_count(count: usize) -> Result<(), String> {
    if count > MAX_REGEXES {
        return Err(format!(
            "invalid config: {count} regexes; the limit is {MAX_REGEXES}"
        ));
    }
    Ok(())
}
