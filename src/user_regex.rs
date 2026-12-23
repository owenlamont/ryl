use std::sync::LazyLock;

use regex::{Captures, Error, Regex};

static BRACES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)\\[bpPxuU]\{|\\.|\{(?:[0-9]+(?:,[0-9]*)?|,[0-9]*)\}|\{")
        .expect("brace pattern is valid")
});

/// Compiles a pattern from a config, reading `{` as Python does for yamllint: a
/// literal unless it opens a repeat count, whose lower bound may be left out.
///
/// # Errors
/// Returns the regex engine's error when the pattern is invalid.
pub(crate) fn compile(pattern: &str) -> Result<Regex, Error> {
    Regex::new(
        &BRACES.replace_all(pattern, |found: &Captures<'_>| match &found[0] {
            "{" => r"\{".to_owned(),
            up_to if up_to.starts_with("{,") => up_to.replacen('{', "{0", 1),
            other => other.to_owned(),
        }),
    )
}
