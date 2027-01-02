//! `line-length`: lines may not exceed `max` characters (counted as characters, not
//! bytes), with an optional allowance for an unbreakable long word/URL. Mirrors
//! yamllint's `line-length`. No safe `--fix`: splitting an over-long line needs folding
//! decisions that depend on the scalar's style and whether folding is legal there, so
//! only `ryl format` folds, and only where [`fold`] proves it safe.

pub(crate) mod fold;

pub use fold::Fold;

use std::convert::TryFrom;

use ryl_yaml_parser::{Scanner, StrInput, TokenType};

use crate::config::YamlLintConfig;
use crate::rules::support::line_syntax::split_lines_preserve_endings;
use crate::rules::support::span_utils::marker_byte_offset;

pub const ID: &str = "line-length";

#[derive(Debug, Clone)]
pub struct Config {
    max: i64,
    allow_non_breakable_words: bool,
    allow_non_breakable_inline_mappings: bool,
}

impl Config {
    #[must_use]
    pub fn resolve(cfg: &YamlLintConfig) -> Self {
        let max = cfg.rule_option_int(
            ID,
            "max",
            cfg.line_length().map_or(80, |width| i64::from(width.get())),
        );
        let allow_inline =
            cfg.rule_option_bool(ID, "allow-non-breakable-inline-mappings", false);
        let allow_words =
            cfg.rule_option_bool(ID, "allow-non-breakable-words", true) || allow_inline;

        Self {
            max,
            allow_non_breakable_words: allow_words,
            allow_non_breakable_inline_mappings: allow_inline,
        }
    }

    const fn max(&self) -> i64 {
        self.max
    }

    const fn allow_non_breakable_words(&self) -> bool {
        self.allow_non_breakable_words
    }

    const fn allow_non_breakable_inline_mappings(&self) -> bool {
        self.allow_non_breakable_inline_mappings
    }

    fn diagnostic_column(&self) -> usize {
        if self.max < 0 {
            0
        } else {
            let value = self.max.saturating_add(1);
            usize::try_from(value).unwrap_or(usize::MAX)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

#[must_use]
pub fn check(buffer: &str, cfg: &Config) -> Vec<Violation> {
    let mut violations = Vec::new();
    for (idx, line, _ending) in split_lines_preserve_endings(buffer) {
        process_line(line, idx + 1, cfg, &mut violations);
    }
    violations
}

fn process_line(line: &str, line_no: usize, cfg: &Config, out: &mut Vec<Violation>) {
    if line.is_empty() {
        return;
    }

    let length = line.chars().count();
    let length_i64 = i64::try_from(length).unwrap_or(i64::MAX);

    if length_i64 <= cfg.max() {
        return;
    }

    if cfg.allow_non_breakable_words() && allows_overflow(line, cfg) {
        return;
    }

    out.push(Violation {
        line: line_no,
        column: cfg.diagnostic_column(),
        message: format!("line too long ({} > {} characters)", length, cfg.max()),
    });
}

fn allows_overflow(line: &str, cfg: &Config) -> bool {
    let mut idx = 0usize;
    let bytes = line.as_bytes();

    while idx < bytes.len() && bytes[idx] == b' ' {
        idx += 1;
    }

    if idx >= bytes.len() {
        return false;
    }

    if bytes[idx] == b'#' {
        while idx < bytes.len() && bytes[idx] == b'#' {
            idx += 1;
        }
        idx = (idx + 1).min(bytes.len());
    } else if bytes[idx] == b'-' {
        idx = (idx + 1).min(bytes.len());
        idx = (idx + 1).min(bytes.len());
    }

    let tail_bytes = &line.as_bytes()[idx..];
    if !tail_bytes.contains(&b' ') {
        return true;
    }

    cfg.allow_non_breakable_inline_mappings() && check_inline_mapping(line)
}

fn check_inline_mapping(line: &str) -> bool {
    // The scanner rejects text right after a quoted value, such as the comma in JSON.
    let quoted = line.trim_end_matches(|ch: char| {
        ch.is_ascii_punctuation() && !matches!(ch, '"' | '\'')
    });
    // It also rejects a mapping after a `:` whose `?` is on an earlier line.
    let explicit_value = line.trim_start_matches([' ', '-', '?']).strip_prefix(": ");
    ends_in_unbroken_value(line)
        || (quoted.len() < line.len() && ends_in_unbroken_value(quoted))
        || explicit_value.is_some_and(ends_in_unbroken_value)
}

/// Whether the first scalar right after a `:` in a block mapping runs to the end of `line`
/// without a space.
fn ends_in_unbroken_value(line: &str) -> bool {
    // Scanning is slow, and the only spaces such a value allows are those right after its `:`.
    let (before, word) = line.rsplit_once(' ').unwrap_or(("", line));
    if !word.contains(':') && !before.trim_end_matches([' ', '\t']).ends_with(':') {
        return false;
    }
    // Padding longer than the 1024 characters allowed for a key makes the scanner hand over
    // the collections that `line` leaves open.
    let text = format!("{line}\n{:1025}&a", "");
    let mut value = None;
    for token in Scanner::new(StrInput::new(&text))
        .map_while(Result::ok)
        .skip_while(|token| *token.token_type() != TokenType::BlockMappingStart)
    {
        if let (Some(value), TokenType::Scalar(..)) = (value, token.token_type()) {
            return !line[value..].trim_start_matches([' ', '\t']).contains(' ');
        }
        value = (*token.token_type() == TokenType::Value)
            .then(|| marker_byte_offset(token.span().start).get() + ":".len());
    }
    false
}
