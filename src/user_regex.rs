use std::sync::LazyLock;

use regex::{Captures, Error, Regex};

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
/// Returns the engine's error for the pattern as written when both readings fail.
pub(crate) fn compile(pattern: &str) -> Result<Regex, Error> {
    Regex::new(pattern).or_else(|error| {
        let python =
            BRACES.replace_all(pattern, |found: &Captures<'_>| match &found[0] {
                "{" => r"\{".to_owned(),
                up_to if up_to.starts_with("{,") => up_to.replacen('{', "{0", 1),
                other => other.to_owned(),
            });
        Regex::new(&python).map_err(|_| error)
    })
}
