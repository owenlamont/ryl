//! The formatting passes the suite proves. Every row must satisfy every invariant in
//! `property_format.rs`; a new formatter pass joins the guarantee by adding a row here.

use std::fs;
use std::sync::LazyLock;

use regex::Regex;
use ryl::config::{Overrides, YamlLintConfig, discover_config};
use ryl::fix::apply_safe_fixes;
use ryl::format::format_str;
use tempfile::TempDir;

use super::config::{QUOTED_STRINGS_VARIANTS, synthetic_base_dir, synthetic_path};

/// The format-owned rules, each with a safe fix but `line-length` and `indentation`, which
/// only `ryl format` folds and re-indents; the lint-owned `truthy` and `key-ordering` fixes rewrite meaning-bearing text
/// and stay out.
pub const FORMAT_OWNED_RULES: [&str; 16] = [
    "braces",
    "brackets",
    "colons",
    "commas",
    "comments",
    "comments-indentation",
    "document-end",
    "document-start",
    "empty-lines",
    "hyphens",
    "indentation",
    "line-length",
    "new-line-at-end-of-file",
    "new-lines",
    "quoted-strings",
    "trailing-spaces",
];

const TOML_LADDER: &str = "[lint.rules]
braces = 'enable'
brackets = 'enable'
colons = 'enable'
commas = 'enable'
comments-indentation = 'enable'
document-end = 'enable'
document-start = 'enable'
empty-lines = 'enable'
hyphens = 'enable'
new-line-at-end-of-file = 'enable'
new-lines = 'enable'
trailing-spaces = 'enable'

[lint.rules.comments]
min-spaces-from-content = 2
max-spaces-from-content = 2

[lint.rules.schema]
directives = true

[lint.rules.quoted-strings]
quote-type = 'single'
required = 'only-when-needed'
allow-double-quotes-for-escaping = true
";

pub struct FormatPass {
    pub name: String,
    #[allow(dead_code, reason = "used by the Markdown format suite")]
    pub cfg: YamlLintConfig,
    pub format: Box<dyn Fn(&str) -> String + Send + Sync>,
}

fn fix_pass(name: String, cfg: YamlLintConfig) -> FormatPass {
    FormatPass {
        name,
        cfg: cfg.clone(),
        format: Box::new(move |input| {
            apply_safe_fixes(input, &cfg, synthetic_path(), synthetic_base_dir())
        }),
    }
}

pub fn yaml_rules_for(quoted_strings: &str) -> String {
    let others: String = FORMAT_OWNED_RULES
        .iter()
        .filter(|rule| **rule != "quoted-strings")
        .map(|rule| format!("  {rule}: enable\n"))
        .collect();
    format!("rules:\n{others}{quoted_strings}")
}

fn toml_pass(
    name: &str,
    toml: &str,
    rewrite: fn(&str, &YamlLintConfig) -> String,
) -> FormatPass {
    let dir = TempDir::new().expect("create tempdir for TOML config");
    let path = dir.path().join(".ryl.toml");
    fs::write(&path, toml).expect("write TOML config");
    let overrides = Overrides {
        config_file: Some(path),
        config_data: None,
    };
    let cfg = discover_config(&[], &overrides)
        .expect("TOML format config loads")
        .config;
    FormatPass {
        name: name.to_string(),
        cfg: cfg.clone(),
        // The config keeps paths into the tempdir, so the closure owns it.
        format: Box::new(move |input| {
            let _backing = &dir;
            rewrite(input, &cfg)
        }),
    }
}

fn fix(input: &str, cfg: &YamlLintConfig) -> String {
    apply_safe_fixes(input, cfg, synthetic_path(), synthetic_base_dir())
}

fn format(input: &str, cfg: &YamlLintConfig) -> String {
    format_str(input, cfg, synthetic_path(), &[])
}

/// The `(line-length, indent-width)` of each `format/fold-*` row.
pub const FOLD_TARGETS: [(u16, u8); 4] = [(12, 2), (1, 2), (12, 4), (12, 1)];

fn fold_toml(width: u16, indent: u8) -> String {
    format!(
        "line-length = {width}\nindent-width = {indent}\n[format]\nfold-long-lines = true\n"
    )
}

/// `input` after `ryl format`'s fold alone, with every other formatting rule skipped.
pub fn fold_alone(input: &str, width: u16, indent: u8) -> String {
    let cfg = YamlLintConfig::from_toml_str(&fold_toml(width, indent))
        .expect("fold config parses");
    let others: Vec<&str> = ryl::format::FORMAT_RULE_IDS
        .into_iter()
        .filter(|rule| *rule != "line-length")
        .collect();
    format_str(input, &cfg, synthetic_path(), &others)
}

static PASSES: LazyLock<Vec<FormatPass>> = LazyLock::new(|| {
    QUOTED_STRINGS_VARIANTS
        .iter()
        .map(|(name, quoted_strings)| {
            let cfg = YamlLintConfig::from_yaml_str(&yaml_rules_for(quoted_strings))
                .expect("format-owned YAML config parses");
            fix_pass(format!("fix/{name}"), cfg)
        })
        .chain([
            toml_pass("fix/ladder-toml", TOML_LADDER, fix),
            toml_pass("format/default", "[format]\n", format),
            toml_pass("format/schema-directives", "[format]\n[lint.rules.schema]\ndirectives = true\n", format),
            toml_pass("format/required", "[lint.rules.quoted-strings]\nrequired = true\ncheck-keys = true\n", format),
            toml_pass("format/patterns", "[lint.rules.quoted-strings]\nrequired = 'only-when-needed'\nextra-required = ['\\?', 'secret']\nextra-allowed = ['keep']\ncheck-keys = true\n", format),
            toml_pass("format/flow-patterns", "line-length = 24\n[format]\nsequence-style = 'flow'\nmapping-style = 'flow'\n[lint.rules.quoted-strings]\nrequired = false\nextra-required-flow = ['\\?|^:|^$']\n", format),
            toml_pass("format/retained-flow-patterns", "[lint.rules.quoted-strings]\nrequired = false\nextra-required-flow = ['\\?|^:|^$']\n", format),
            toml_pass("format/block-patterns", "line-length = 24\n[format]\nsequence-style = 'block'\nmapping-style = 'block'\n[lint.rules.quoted-strings]\nrequired = false\ncheck-keys = true\nextra-required = ['\\?|^:']\n", format),
            toml_pass("format/required-double", "[format]\nquote-style = 'double'\n[lint.rules.quoted-strings]\nrequired = true\n", format),

            toml_pass("format/remove-document-start", "[format]\ndocument-start = 'remove'\n", format),
            toml_pass("fix/remove-document-start", &TOML_LADDER.replace("document-start = 'enable'", "document-start = { present = false }"), fix),
            toml_pass(
                "format/keep-quotes-single",
                "[format]\nkeep-quotes = true\n",
                format,
            ),
            toml_pass(
                "format/keep-quotes-double",
                "[format]\nkeep-quotes = true\nquote-style = 'double'\n",
                format,
            ),
            toml_pass("format/prose-preserve", "[format]\nprose-wrap = 'preserve'\nkeep-quotes = true\n", format),
            toml_pass("format/prose-always", "line-length = 20\n[format]\nprose-wrap = 'always'\nkeep-quotes = true\n", format),
            toml_pass("format/prose-expression", "line-length = 20\n[format]\nprose-wrap = 'always'\nkeep-quotes = true\n[[format.prose]]\nfiles = ['*.yaml']\npath = '$.*'\nbreak-before = ['&&', '||']\nprotected-patterns = ['\"[^\"]*\"', \"'[^']*'\"]\n", format),
            toml_pass("format/prose-never", "[format]\nprose-wrap = 'never'\nkeep-quotes = true\n", format),
            toml_pass(
                "format/quote-double",
                "[format]\nquote-style = 'double'\n",
                format,
            ),
            toml_pass(
                "format/brace-spacing",
                "[format]\nbrace-spacing = true\n",
                format,
            ),
            toml_pass("format/preview", "[format]\npreview = true\n", format),
            toml_pass("format/target-1.2", "target-version = '1.2'\n[format]\n", format),
            toml_pass(
                "format/non-defaults",
                "[format]\nquote-style = 'preserve'\nline-ending = 'cr-lf'\n\
                 document-start = 'add'\ndocument-end = 'add'\nfold-long-lines = true\n\
                 comment-spacing = 1\ncomment-starting-space = 'preserve'\n\
                 max-blank-lines = 0\nsequence-style = 'block'\nmapping-style = 'block'\n",
                format,
            ),
            toml_pass(
                "format/wide-spacing",
                "[format]\ncomment-spacing = 3\nmax-blank-lines = 1\n",
                format,
            ),
            toml_pass("format/fold-narrow", &fold_toml(12, 2), format),
            toml_pass("format/fold-1", &fold_toml(1, 2), format),
            toml_pass("format/fold-indent-4", &fold_toml(12, 4), format),
            toml_pass("format/fold-indent-1", &fold_toml(12, 1), format),
            toml_pass(
                "format/sequence-block",
                "[format]\nsequence-style = 'block'\n",
                format,
            ),
            toml_pass(
                "format/mapping-block",
                "indent-width = 4\n[format]\nmapping-style = 'block'\n",
                format,
            ),
            toml_pass(
                "format/mixed-collections",
                "[format]\nsequence-style = 'block'\nmapping-style = 'flow'\n",
                format,
            ),
            toml_pass(
                "format/both-flow",
                "line-length = 30\n[format]\nsequence-style = 'flow'\nmapping-style = 'flow'\n",
                format,
            ),
            toml_pass(
                "format/expand-auto",
                "line-length = 30\n[format]\nsequence-expand = 'auto'\nmapping-expand = 'auto'\n",
                format,
            ),
            toml_pass(
                "format/expand-always-never",
                "[format]\nsequence-expand = 'always'\nmapping-expand = 'never'\nbrace-spacing = true\n",
                format,
            ),
            toml_pass(
                "format/flow-expand-auto",
                "indent-width = 4\nline-length = 40\n[format]\nsequence-style = 'flow'\n\
                 mapping-style = 'flow'\nsequence-expand = 'auto'\nmapping-expand = 'auto'\n",
                format,
            ),
            toml_pass(
                "format/indent-4-flush",
                "indent-width = 4\n[format]\nindent-sequences = false\ndash-on-own-line = true\n",
                format,
            ),
        ])
        .collect()
});

pub fn format_passes() -> &'static [FormatPass] {
    &PASSES
}

/// Whether a second run may settle the layout: a flow collection broken after nested
/// indicators sets the indent width, which a short line limit is measured without.
pub fn may_need_second_run(cfg: &YamlLintConfig, input: &str) -> bool {
    static BROKEN_NESTED_FLOW: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^ *([-?:] +)+([-?:]|[^-?:\[{\r\n].*:) +([^\[{\r\n]* )?[\[{][^\]}\r\n]*\r?$")
            .expect("the shape's pattern compiles")
    });
    cfg.line_length().is_some()
        && cfg.indent_width().is_none()
        && BROKEN_NESTED_FLOW.is_match(input)
}

pub fn named_pass(name: &str) -> &'static FormatPass {
    format_passes()
        .iter()
        .find(|pass| pass.name == name)
        .unwrap_or_else(|| panic!("unknown format pass '{name}'"))
}
