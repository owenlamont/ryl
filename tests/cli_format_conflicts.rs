//! `ryl format` warns on stderr, once per config file, about each enabled lint rule whose
//! options would reject what the formatter writes; `ryl check` never does.

use std::fs;
use std::process::Command;

use tempfile::tempdir;

use crate::common;
use common::cli::{run, ryl};

const LADDER: &str = "[lint.rules]\nbraces = 'enable'\nbrackets = 'enable'\n\
    commas = 'enable'\ncomments-indentation = 'enable'\ndocument-end = 'enable'\n\
    document-start = 'enable'\nempty-lines = 'enable'\nnew-line-at-end-of-file = 'enable'\n\
    new-lines = 'enable'\ntrailing-spaces = 'enable'\n\
    [lint.rules.comments]\nmin-spaces-from-content = 2\nmax-spaces-from-content = 2\n\
    [lint.rules.quoted-strings]\nquote-type = 'single'\nrequired = 'only-when-needed'\n\
    allow-double-quotes-for-escaping = true\nallow-quoted-quotes = true\n";

const PADDED_BRACES: &str = "[format]\nbrace-spacing = true\n[lint.rules.braces]\n\
    min-spaces-inside = 1\nmax-spaces-inside = 1\nmin-spaces-inside-empty = 0\n\
    max-spaces-inside-empty = 0\n";

const DOUBLE_LADDER: &str = "[format]\nquote-style = 'double'\n\
    [lint.rules.quoted-strings]\nquote-type = 'double'\nrequired = 'only-when-needed'\n\
    allow-quoted-quotes = true\nallow-double-quotes-for-escaping = true\n";

/// The `warning: the <rule> lint rule…` lines `ryl format` prints for `config` (TOML when
/// `toml`, else inline YAML) over two files in each of two directories it covers.
fn conflicts(config: &str, toml: bool, extra: &[&str]) -> Vec<String> {
    let dir = tempdir().unwrap();
    if toml {
        fs::write(dir.path().join(".ryl.toml"), config).unwrap();
    }
    for sub in ["one", "two"] {
        let sub = dir.path().join(sub);
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join("a.yaml"), "---\na: 1\n").unwrap();
        fs::write(sub.join("b.yaml"), "---\nb: 1\n").unwrap();
    }
    let mut cmd = ryl(dir.path());
    cmd.arg("format").args(extra);
    if !toml {
        cmd.args(["-d", config]);
    }
    let (code, stdout, stderr) = run(cmd.arg(dir.path()));
    assert_eq!((code, stdout.as_str()), (0, ""), "{config}: {stderr}");
    stderr
        .lines()
        .filter(|line| line.starts_with("warning: the "))
        .map(str::to_string)
        .collect()
}

fn warned_rules(config: &str, toml: bool) -> Vec<String> {
    conflicts(config, toml, &[])
        .iter()
        .map(|line| line.split(' ').nth(2).unwrap().to_string())
        .collect()
}

#[test]
fn agreeing_configs_are_silent() {
    for (config, toml) in [
        ("extends: default", false),
        (
            "rules: {document-start: {present: true}, document-end: {present: false}}",
            false,
        ),
        (LADDER, true),
        (DOUBLE_LADDER, true),
        (PADDED_BRACES, true),
        (
            "[format]\nquote-style = 'preserve'\n[lint.rules]\nquoted-strings = 'enable'\n",
            true,
        ),
        (
            "[format]\ncomment-spacing = 3\ncomment-starting-space = 'preserve'\n\
             max-blank-lines = 1\n[lint.rules.comments]\nmin-spaces-from-content = 3\n\
             [lint.rules.empty-lines]\nmax = 1\n",
            true,
        ),
        ("[lint.rules.document-start]\npresent = false\n", true),
        ("[lint.rules.document-end]\npresent = false\n", true),
        (
            "[format]\nfold-long-lines = true\n[lint.rules.line-length]\nmax = 5\n",
            true,
        ),
        (
            "rules: {indentation: {spaces: consistent, indent-sequences: whatever, \
             check-multi-line-strings: true}}",
            false,
        ),
        (
            "indent-width = 4\n[format]\nindent-sequences = false\n\
             dash-on-own-line = true\n[lint.rules.indentation]\nspaces = 4\n\
             indent-sequences = false\n[lint.rules.hyphens]\ndash-on-own-line = true\n",
            true,
        ),
    ] {
        assert_eq!(warned_rules(config, toml), Vec::<String>::new(), "{config}");
    }
}

#[test]
fn quote_retention_warnings_recommend_options_that_accept_optional_quotes() {
    for style in ["single", "double"] {
        let config = format!(
            "[format]\nkeep-quotes = true\nquote-style = '{style}'\n\
             [lint.rules.quoted-strings]\nquote-type = '{style}'\nrequired = 'only-when-needed'\n",
        );
        let warnings = conflicts(&config, true, &[]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("keep-quotes = true"), "{warnings:?}");
        assert!(warnings[0].contains("required = false"), "{warnings:?}");
        let config = config.replace("required = 'only-when-needed'", "required = false\nallow-double-quotes-for-escaping = true\nallow-quoted-quotes = true");
        assert!(conflicts(&config, true, &[]).is_empty(), "{config}");
    }
}

#[test]
fn native_lint_endings_agree_only_with_the_native_formatter_ending() {
    assert_eq!(
        warned_rules("rules: {new-lines: {type: platform}}", false),
        if cfg!(windows) {
            vec!["new-lines"]
        } else {
            vec![]
        }
    );
    assert_eq!(
        warned_rules(
            "[format]\nline-ending = 'native'\n[lint.rules.new-lines]\ntype = 'platform'\n",
            true,
        ),
        Vec::<String>::new()
    );
}

#[test]
fn each_rejecting_rule_warns_once_naming_the_target() {
    let config = "rules: {quoted-strings: enable, new-lines: {type: dos}, \
                  braces: {min-spaces-inside: 1}, \
                  brackets: {min-spaces-inside: 1}, commas: {min-spaces-after: 2}, \
                  comments: {min-spaces-from-content: 3}, empty-lines: {max: 1}, \
                  colons: {max-spaces-before: 0, max-spaces-after: 0}, \
                  hyphens: {max-spaces-after: 0}}";
    let warnings = conflicts(config, false, &[]);
    let rules: Vec<&str> = warnings
        .iter()
        .map(|line| line.split(' ').nth(2).unwrap())
        .collect();
    assert_eq!(
        rules,
        [
            "new-lines",
            "comments",
            "commas",
            "braces",
            "brackets",
            "colons",
            "hyphens",
            "empty-lines"
        ],
        "{warnings:#?}"
    );
    assert!(
        warnings[0].contains("`[format] line-ending = \"lf\"`"),
        "{}",
        warnings[0]
    );
    assert!(
        warnings[1].contains("`[format] comment-spacing = 2`"),
        "{}",
        warnings[1]
    );
    let toml = "[format]\nmax-blank-lines = 4\n[lint.rules.empty-lines]\nmax = 3\n";
    let warnings = conflicts(toml, true, &[]);
    assert_eq!(warnings.len(), 1, "{warnings:#?}");
    assert!(
        warnings[0].contains("`[format] max-blank-lines = 4`"),
        "{}",
        warnings[0]
    );
    let toml = "[format]\ndocument-start = 'add'\ndocument-end = 'add'\n\
                quote-style = 'double'\n[lint.rules.document-start]\npresent = false\n\
                [lint.rules.document-end]\npresent = false\n\
                [lint.rules.quoted-strings]\nquote-type = 'single'\n";
    let warnings = conflicts(toml, true, &[]);
    assert_eq!(warnings.len(), 3, "{warnings:#?}");
    for (warning, target) in warnings.iter().zip([
        "quote-style = \"double\"",
        "document-start = \"add\"",
        "document-end = \"add\"",
    ]) {
        assert!(warning.contains(target), "{warning}");
    }
}

#[test]
fn the_escape_exception_must_be_allowed() {
    let without = LADDER.replace("allow-double-quotes-for-escaping = true\n", "");
    assert_eq!(warned_rules(&without, true), ["quoted-strings"]);
}

#[test]
fn the_quoted_strings_warning_names_the_options_for_the_quote_style() {
    for config in [
        LADDER.replace("allow-quoted-quotes = true\n", ""),
        format!("[format]\nquote-style = 'double'\n{LADDER}"),
    ] {
        let warnings = conflicts(&config, true, &[]);
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert!(warnings[0].contains("format.quote-style wins"));
        assert!(warnings[0].contains("lint.rules.quoted-strings.quote-type = \"any\""));
        assert!(warnings[0].contains("allow-double-quotes-for-escaping = true"));
        assert!(!warnings[0].contains("required ="));
    }
}

#[test]
fn braces_warnings_name_brace_spacing() {
    let inherited_empty = PADDED_BRACES.replace("min-spaces-inside-empty = 0\n", "");
    for (config, value) in [
        (inherited_empty.as_str(), "true"),
        (
            "[format]\nbrace-spacing = true\n[lint.rules]\nbraces = 'enable'\n",
            "true",
        ),
        ("[lint.rules.braces]\nmin-spaces-inside = 1\n", "false"),
    ] {
        let warnings = conflicts(config, true, &[]);
        assert_eq!(warnings.len(), 1, "{config}: {warnings:#?}");
        assert!(
            warnings[0].contains(&format!("`[format] brace-spacing = {value}`")),
            "{}",
            warnings[0]
        );
    }
}

#[test]
fn no_warnings_silences_them_and_check_never_prints_them() {
    let config = "rules: {empty-lines: {max: 1}}";
    assert!(conflicts(config, false, &["--no-warnings"]).is_empty());
    let dir = tempdir().unwrap();
    let file = dir.path().join("a.yaml");
    fs::write(&file, "---\na: 1\n").unwrap();
    let (_, _, stderr) = run(Command::new(env!("CARGO_BIN_EXE_ryl"))
        .args(["check", "--fix", "-d", config])
        .arg(&file));
    assert!(!stderr.contains("warning: the"), "{stderr}");
}

#[test]
fn an_unmatched_extra_required_pattern_is_compatible() {
    let config = format!("{LADDER}extra-required = ['^secret$']\n");
    assert!(warned_rules(&config, true).is_empty());
}

#[test]
fn each_conflicting_config_file_warns_under_its_own_path() {
    let dir = tempdir().unwrap();
    for (sub, gap) in [("one", 3), ("two", 4)] {
        let sub = dir.path().join(sub);
        fs::create_dir(&sub).unwrap();
        let config =
            format!("[lint.rules.comments]\nmin-spaces-from-content = {gap}\n");
        fs::write(sub.join(".ryl.toml"), config).unwrap();
        fs::write(sub.join("a.yaml"), "---\na: 1  # c\n").unwrap();
    }
    let (code, _, stderr) = run(ryl(dir.path()).arg("format").arg(dir.path()));
    assert_eq!(code, 0, "{stderr}");
    let warnings: Vec<&str> = stderr
        .lines()
        .filter(|l| l.starts_with("warning: "))
        .collect();
    assert_eq!(warnings.len(), 2, "{stderr}");
    for sub in ["one", "two"] {
        let path = dir.path().join(sub).join(".ryl.toml");
        let prefix = format!("warning: {}: the comments lint rule", path.display());
        assert!(warnings.iter().any(|w| w.starts_with(&prefix)), "{stderr}");
    }
}

#[test]
fn a_collection_warning_names_each_setting_that_clashes() {
    for (style, options, targets) in [
        (
            "block",
            "forbid = true",
            [
                "`[format] mapping-style = \"block\"`",
                "`[format] sequence-style = \"block\"`",
            ],
        ),
        (
            "flow",
            "forbid = 'non-empty'\nmin-spaces-inside-empty = 1",
            [
                "`[format] mapping-style = \"flow\"` and `[format] brace-spacing = false`",
                "`[format] sequence-style = \"flow\"` and built-in brackets style",
            ],
        ),
        (
            "flow",
            "min-spaces-inside = 1",
            [
                "`[format] brace-spacing = false`",
                "built-in brackets style",
            ],
        ),
    ] {
        let config = format!(
            "[format]\nmapping-style = '{style}'\nsequence-style = '{style}'\n\
             [lint.rules.braces]\n{options}\n[lint.rules.brackets]\n{options}\n"
        );
        let warnings = conflicts(&config, true, &[]);
        assert_eq!(warnings.len(), 2, "{warnings:#?}");
        for (warning, target) in warnings.iter().zip(targets) {
            assert!(
                warning.contains(&format!("the formatter's {target}. Disable")),
                "{options}: {warning}"
            );
        }
    }
}

#[test]
fn layout_rules_name_the_key_they_disagree_with() {
    for (config, expected) in [
        (
            "indent-width = 2\n[lint.rules.indentation]\nspaces = 4\n",
            "`indent-width = 2`",
        ),
        (
            "[format]\nindent-sequences = false\n[lint.rules.indentation]\nspaces = 4\n\
             indent-sequences = false\n",
            "`indent-width = 2`. Disable indentation when \
             using `ryl format`, or set the top-level TOML `indent-width` to its `spaces`",
        ),
        (
            "[format]\nline-ending = 'auto'\n[lint.rules]\nnew-lines = 'enable'\n",
            "`[format] line-ending = \"auto\"`. Disable new-lines when using `ryl format`, \
             or set `[format] line-ending` to the ending its `type` names.",
        ),
        (
            "[lint.rules.indentation]\nindent-sequences = false\n",
            "`[format] indent-sequences = true`",
        ),
        (
            "[lint.rules.hyphens]\ndash-on-own-line = true\n",
            "`[format] dash-on-own-line = false`",
        ),
        (
            "[format]\ndash-on-own-line = true\n[lint.rules.hyphens]\n\
             dash-on-own-line = true\nmax-spaces-after = 0\n",
            "built-in hyphens style",
        ),
    ] {
        let warnings = conflicts(config, true, &[]);
        assert_eq!(warnings.len(), 1, "{config}: {warnings:#?}");
        assert!(warnings[0].contains(expected), "{config}: {}", warnings[0]);
    }
}

#[test]
fn yaml_indent_conflict_points_to_toml_migration() {
    let warnings = conflicts("rules:\n  indentation:\n    spaces: 4\n", false, &[]);
    assert_eq!(warnings.len(), 1, "{warnings:#?}");
    assert!(warnings[0].contains("top-level TOML `indent-width`"));
    assert!(warnings[0].contains("follow its migration warning first"));
    assert!(!warnings[0].contains("ryl --migrate-configs"));
}

#[test]
fn fixed_lint_width_two_accepts_the_unset_formatter_width() {
    assert!(conflicts("[lint.rules.indentation]\nspaces = 2\n", true, &[]).is_empty());
}
