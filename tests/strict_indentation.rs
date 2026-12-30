use std::path::Path;
use std::process::Command;

use ryl::config::{SourceKind, YamlLintConfig};
use ryl::fix::{Rewrite, rewrite_str};
use ryl_yaml_parser::Parser;

const INPUT: &str = "---\nflow: [a,\nb,\nc]\n";
const OUTPUT: &str = "---\nflow: [a,\n       b,\n       c]\n";

#[test]
fn lint_enforces_strict_indentation_for_flow_scalars_and_properties() {
    let cfg = YamlLintConfig::from_toml_str("[lint.rules.document-start]").unwrap();
    for input in [
        INPUT,
        "key: [first\nsecond]\n",
        "key: \"first\\\nsecond\"\n",
        "? &anchor\nkey\n: value\n",
        "missing: *unknown\nflow: [a,\nb]\n",
    ] {
        let diagnostics =
            ryl::lint::lint_str(input, Path::new("case.yaml"), &cfg, Path::new("."));
        assert_eq!(diagnostics.len(), 1, "{input:?}: {diagnostics:?}");
        assert!(diagnostics[0].rule.is_none(), "{input:?}: {diagnostics:?}");
        assert!(
            diagnostics[0].message.contains("syntax"),
            "{input:?}: {diagnostics:?}"
        );
    }
}

#[test]
fn check_rejects_9c9n_until_format_or_fix_repairs_indentation() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("9C9N.yaml");
    for mode in [vec!["format"], vec!["check", "--fix"]] {
        std::fs::write(&file, INPUT).unwrap();
        let check = Command::new(env!("CARGO_BIN_EXE_ryl"))
            .args(["check", "-d", "{rules: {document-start: enable}}"])
            .arg(&file)
            .output()
            .unwrap();
        assert_eq!(check.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&check.stdout).contains("syntax")
                || String::from_utf8_lossy(&check.stderr).contains("syntax"),
            "{check:?}"
        );
        let preview = Command::new(env!("CARGO_BIN_EXE_ryl"))
            .args([
                "format",
                "--check",
                "-d",
                "{rules: {document-start: enable}}",
            ])
            .arg(&file)
            .output()
            .unwrap();
        assert_eq!(preview.status.code(), Some(1), "{preview:?}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), INPUT);
        assert!(String::from_utf8_lossy(&preview.stderr).contains("repaired it"));
        let fixed = Command::new(env!("CARGO_BIN_EXE_ryl"))
            .args(mode)
            .args(["-d", "{rules: {document-start: enable}}"])
            .arg(&file)
            .output()
            .unwrap();
        assert!(fixed.status.success(), "{fixed:?}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), OUTPUT);
        assert!(
            String::from_utf8_lossy(&fixed.stderr)
                .contains("input was YAML the spec rejects")
        );
    }
}

#[test]
fn check_explains_repairable_invalid_indentation() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("input.yaml");
    std::fs::write(&file, "---\nkey:\n  args: [\n    \"a\",\n  ]\n").unwrap();
    for no_cache in [false, true] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ryl"));
        command.args([
            "check",
            "-f",
            "standard",
            "-d",
            "[lint.rules.document-start]",
        ]);
        if no_cache {
            command.arg("--no-cache");
        }
        let output = command.arg(&file).output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            format!(
                "{}\n  5:3       error    syntax error: invalid indentation (syntax); help: ryl check --fix or ryl format can repair it\n\n",
                file.display()
            )
        );
    }
}

#[test]
fn refused_indentation_repair_has_no_help() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("case.yaml");
    std::fs::write(&file, "# ryl disable rule:indentation\nflow: [a,\nb]\n").unwrap();
    let cfg = YamlLintConfig::from_toml_str("[lint.rules.document-start]").unwrap();
    let diagnostics = ryl::lint::lint_file(&file, &cfg, temp.path()).unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(
        diagnostics[0].message,
        "syntax error: invalid indentation (syntax)"
    );
}

#[test]
fn hint_names_only_the_available_repair() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("case.yaml");
    std::fs::write(&file, INPUT).unwrap();
    let cfg = YamlLintConfig::from_toml_str(
        "[lint]\nfixable = []\n[lint.rules.document-start]\n",
    )
    .unwrap();
    let diagnostics = ryl::lint::lint_file(&file, &cfg, temp.path()).unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert!(
        diagnostics[0]
            .message
            .ends_with("help: ryl format can repair it"),
        "{diagnostics:?}"
    );
}

#[test]
fn markdown_indentation_has_no_yaml_file_hint() {
    let cfg = YamlLintConfig::from_toml_str("[lint.rules.document-start]").unwrap();
    let diagnostics = ryl::markdown_embed::lint_markdown_str(
        "```yaml\nflow: [a,\nb]\n```\n",
        Path::new("case.md"),
        &cfg,
        Path::new("."),
    );
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(
        diagnostics[0].message,
        "syntax error: invalid indentation (syntax)"
    );
}

#[test]
fn check_diff_previews_a_strictly_valid_repair() {
    let cfg = YamlLintConfig::from_toml_str("[lint.rules.document-start]").unwrap();
    let result = ryl::fix::diff_outcome(
        INPUT,
        &cfg,
        Path::new("case.yaml"),
        Path::new("."),
        SourceKind::Yaml,
        Rewrite::Fix,
    );
    assert!(result.changed);
    assert!(result.diff.unwrap().contains("+       b,"));
    assert_eq!(result.skipped.len(), 1);
    assert!(result.skipped[0].message.contains("repaired it"));
}

#[test]
fn repair_refuses_disabled_indentation_or_unparsable_output() {
    for (input, config, rewrite) in [
        (
            "# ryl disable rule:indentation\nflow: [a,\nb]\n",
            "[format]",
            Rewrite::Format,
        ),
        ("flow: [a,\nb\n", "[format]", Rewrite::Format),
        (
            "flow: [a,\nb]\n",
            "[lint.rules.document-start]\n[[lint.per-line-ignores]]\nregex = '^b'\nrules = ['ALL']\n",
            Rewrite::Fix,
        ),
        (
            INPUT,
            "[lint]\nfixable = []\n[lint.rules.document-start]\n",
            Rewrite::Fix,
        ),
        (
            INPUT,
            "[lint]\nfixable = ['comments']\n[lint.rules.document-start]\n",
            Rewrite::Fix,
        ),
        (
            INPUT,
            "[lint.rules.indentation]\nignore = ['case.yaml']\n",
            Rewrite::Fix,
        ),
        (
            INPUT,
            "[lint.rules.document-start]\n[lint.per-file-ignores]\n'case.yaml' = ['ALL']\n",
            Rewrite::Fix,
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let config_path = temp.path().join("config.toml");
        std::fs::write(&config_path, config).unwrap();
        let context = ryl::config::discover_config(
            &[],
            &ryl::config::Overrides {
                config_file: Some(config_path),
                config_data: None,
            },
        )
        .unwrap();
        let path = temp.path().join("case.yaml");
        let (output, notices) = rewrite_str(
            input,
            &context.config,
            &path,
            &context.base_dir,
            SourceKind::Yaml,
            rewrite,
        );
        assert!(output.is_none(), "{input:?}: {output:?}");
        assert!(
            notices
                .iter()
                .any(|notice| notice.message.contains("syntax")),
            "{notices:?}"
        );
    }
}

fn rewrite(
    input: &str,
    kind: SourceKind,
    rewrite: Rewrite,
) -> (Option<String>, String) {
    let cfg = YamlLintConfig::from_toml_str(
        "[format]\nquote-style = 'preserve'\nprose-wrap = 'preserve'\n[lint.rules.anchors]\n",
    )
    .unwrap();
    let (output, notices) = rewrite_str(
        input,
        &cfg,
        Path::new("case"),
        Path::new("."),
        kind,
        rewrite,
    );
    assert_eq!(notices.len(), 1, "{input:?}: {notices:?}");
    (output, notices[0].message.clone())
}

#[test]
fn under_indented_quoted_continuations_are_repaired() {
    for (input, expected) in [
        ("a: \"one\nb\\tc\"\n", "a: \"one\n b\\tc\"\n"),
        ("a: 'it''s\n\ntwo'\n", "a: 'it''s\n\n two'\n"),
        ("a: 'one\n'\n", "a: 'one\n '\n"),
        ("a: \"one\\\ntwo\"\n", "a: \"one\\\n two\"\n"),
        (
            "a: \"one\n   two\nthree\"\n",
            "a: \"one\n    two\n three\"\n",
        ),
        ("a: \"one\n\ttwo\"\n", "a: \"one\n two\"\n"),
        ("a:\n  b: 'one\n\t\ttwo'\n", "a:\n  b: 'one\n   two'\n"),
        ("- \"one\n\ttwo\"\n", "- \"one\n two\"\n"),
        ("- - 'one\n  \ttwo'\n", "- - 'one\n   two'\n"),
        (
            "- a: \"one\ntwo\"  # keep\n",
            "- a: \"one\n   two\"  # keep\n",
        ),
        ("a: [\"one\ntwo\"]\n", "a: [\"one\n two\"]\n"),
        ("a:\n  - \"one\n ---two\"\n", "a:\n  - \"one\n   ---two\"\n"),
    ] {
        for mode in [Rewrite::Fix, Rewrite::Format] {
            let (output, notice) = rewrite(input, SourceKind::Yaml, mode);
            assert_eq!(output.as_deref(), Some(expected), "{input:?}");
            assert!(notice.contains("repaired it"), "{input:?}: {notice}");
        }
    }
}

#[test]
fn tabs_that_indent_a_node_or_a_blank_line_are_repaired() {
    for (input, expected) in [
        ("k:\n \ta: 1\n  b: 2\n", "k:\n  a: 1\n  b: 2\n"),
        ("-\tk: v\n  b: c\n", "- k: v\n  b: c\n"),
        ("\ta: 1\n", "a: 1\n"),
        ("a: b\n\t\n  c\n", "a: b\n\n  c\n"),
        ("-\t\"one\n\ttwo\"\n", "- \"one\n two\"\n"),
        ("?\t'one\ntwo'\n", "? 'one\n two'\n"),
        (
            "a: 'one\n\ttwo'\nb:\n  -\tc\n",
            "a: 'one\n two'\nb:\n  - c\n",
        ),
    ] {
        for mode in [Rewrite::Fix, Rewrite::Format] {
            let (output, notice) = rewrite(input, SourceKind::Yaml, mode);
            assert_eq!(output.as_deref(), Some(expected), "{input:?}");
            assert!(notice.contains("repaired it"), "{input:?}: {notice}");
        }
    }
}

#[test]
fn quoted_continuation_repair_works_without_tokens_from_the_first_parse() {
    let fixed = ryl::fix::apply_safe_fixes(
        "a: 'one\ntwo'\n",
        &YamlLintConfig::from_toml_str("[format]").unwrap(),
        std::path::Path::new("case.yaml"),
        std::path::Path::new("."),
    );
    assert_eq!(fixed, "a: 'one\n two'\n");
}

#[test]
fn a_tab_after_an_omitted_value_is_repaired() {
    for (input, expected) in [
        ("- ?\n-\t? &x\n", "- ?\n- ? &x\n"),
        ("-\t?\t{a: 1}\n-\ta: 1\n", "- ? {a: 1}\n- a: 1\n"),
    ] {
        for mode in [Rewrite::Fix, Rewrite::Format] {
            let (output, notice) = rewrite(input, SourceKind::Yaml, mode);
            assert_eq!(output.as_deref(), Some(expected), "{input:?}: {notice}");
        }
    }
}

#[test]
fn a_tab_after_a_multi_line_scalar_is_repaired() {
    for (input, expected) in [
        ("{a\n\t- : b}\n---\n-\tk: v\n", "{a\n- : b}\n---\n- k: v\n"),
        ("- |\n  x\n-\tk: v\n", "- |\n    x\n- k: v\n"),
        ("- >-\n  x\n-\tk: v\n", "- >-\n    x\n- k: v\n"),
    ] {
        let (output, notice) = rewrite(input, SourceKind::Yaml, Rewrite::Fix);
        assert_eq!(output.as_deref(), Some(expected), "{input:?}: {notice}");
    }
}

#[test]
fn a_tab_after_a_block_scalar_is_repaired() {
    for (input, expected) in [
        ("a: |\n  x\n\t\nb: 1\n", "a: |\n  x\n\nb: 1\n"),
        ("a: >-\n  x\n\n \t\n\t\nb: 1\n", "a: >-\n  x\n\n\n\nb: 1\n"),
        ("a: |+\n  x\n\t\n\nb: 1\n", "a: |+\n  x\nb: 1\n"),
        ("a: |\n  x\n\t# c\nb: 1\n", "a: |\n  x\n# c\nb: 1\n"),
        ("a: |\n\n\t\nb: 1\n", "a: |\n\n\nb: 1\n"),
        ("a: |\n  x\n\t\n  # c\nb: 1\n", "a: |\n  x\n\n# c\nb: 1\n"),
        (
            "- a: |\n    x\n\t\n    # c\n\n    # d\n  b: 1\n",
            "- a: |\n    x\n\n  # c\n\n  # d\n  b: 1\n",
        ),
        (
            "a: |\n  x\n\t\nb:\n-\tk: |\n    y\n\t",
            "a: |\n  x\n\nb:\n- k: |\n    y\n",
        ),
        (
            "a:\n    - |\n      x\n\t\n    - b\n",
            "a:\n    - |\n      x\n\n    - b\n",
        ),
    ] {
        let (output, notice) = rewrite(input, SourceKind::Yaml, Rewrite::Fix);
        assert_eq!(output.as_deref(), Some(expected), "{input:?}: {notice}");
        assert!(notice.contains("repaired it"), "{input:?}: {notice}");
        let (output, _) = rewrite(input, SourceKind::Yaml, Rewrite::Format);
        crate::property::reference::check_values(expected, &output.unwrap()).unwrap();
    }
}

#[test]
fn unseparated_flow_keys_before_any_other_syntax_error_are_repaired() {
    for (input, expected) in [
        (
            "k: [?,?[a],{?}]\nj: 'é\nb'\n",
            "k: [? ,? [a],{? }]\nj: 'é\n b'\n",
        ),
        ("-\t[é,?]\n", "- [é,? ]\n"),
    ] {
        let (output, notice) = rewrite(input, SourceKind::Yaml, Rewrite::Fix);
        assert_eq!(output.as_deref(), Some(expected), "{input:?}: {notice}");
    }
    for input in [
        "k: [a,\nb, ?]\n",
        "k: [?,\n?]\n",
        "k: [?] # ryl disable-line rule:indentation\n",
    ] {
        let (output, notice) = rewrite(input, SourceKind::Yaml, Rewrite::Fix);
        assert_eq!(output, None, "{input:?}: {notice}");
    }
}

#[test]
fn a_tab_in_yaml_without_a_complete_parse_is_left_alone() {
    let input = "?\tk: v\n";
    let fixed = ryl::fix::apply_safe_fixes(
        input,
        &YamlLintConfig::from_toml_str("[format]").unwrap(),
        std::path::Path::new("case.yaml"),
        std::path::Path::new("."),
    );
    assert_eq!(fixed, input);
}

#[test]
fn quoted_continuations_after_lone_carriage_returns_are_repaired() {
    for (input, expected) in [
        ("a: \"one\r\ttwo\"\r", "a: \"one\n two\"\n"),
        // The last line reads as a key only where a carriage return ends the one before it.
        (
            "a: \"one\r'two'\r b: three\"\r",
            "a: \"one\n 'two'\n  b: three\"\n",
        ),
    ] {
        for mode in [Rewrite::Fix, Rewrite::Format] {
            let (output, _) = rewrite(input, SourceKind::Yaml, mode);
            assert_eq!(output.unwrap().replace('\r', "\n"), expected, "{input:?}");
        }
    }
}

#[test]
fn quoted_continuation_repair_reaches_markdown_fences() {
    let (output, notice) = rewrite(
        "- item\n\n  ```yaml\n  a: \"one\n  two\"\n  ```\n",
        SourceKind::Markdown,
        Rewrite::Format,
    );
    assert_eq!(
        output.as_deref(),
        Some("- item\n\n  ```yaml\n  a: \"one\n   two\"\n  ```\n")
    );
    assert!(notice.contains("repaired it"), "{notice}");
}

#[test]
fn unsafe_quoted_continuation_repairs_are_refused() {
    for input in [
        "a: \"one\n---\ntwo\"\n",
        "a: 'one\n...\ntwo'\n",
        "a: \"one\nb: two\n",
        "a: \"one\n\ttwo\nb: \"\n",
        "# ryl disable rule:indentation\na: \"one\n\ttwo\"\n",
        "a: \"one\n\ttwo\" # ryl disable-line rule:indentation\n",
        "-\tk: v # ryl disable-line rule:indentation\n",
    ] {
        for mode in [Rewrite::Fix, Rewrite::Format] {
            let (output, notice) = rewrite(input, SourceKind::Yaml, mode);
            assert_eq!(output, None, "{input:?}");
            assert!(notice.contains("syntax"), "{input:?}: {notice}");
        }
    }
}

#[test]
fn quoted_continuations_that_may_be_structure_are_refused() {
    for (case, input) in [
        ("key", "a: \"one\nb: two\"\n"),
        ("key at line end", "a: 'one\nb:'\n"),
        ("key before an open quote", "a: \"one\nb: \"\n"),
        ("quoted key", "a: 'one\n\"b\": two'\n"),
        ("explicit key", "a: \"one\n? b\"\n"),
        ("dash", "- \"one\n- two\"\n"),
        ("lone dash", "- \"one\n-\"\n"),
        ("prose", "a: \"one\nNote: see below\"\n"),
        ("tab-led key", "a: \"one\n\tb: two\"\n"),
        ("nested key", "a:\n  b: 'one\n  c: two'\n"),
        ("later line", "a: \"one\ntwo\nb: three\nfour\"\n"),
        ("flow", "a: [\"one\nb: two\"]\n"),
        ("comment", "env:\n  RUST_LOG: \"debug\n  # deploy step\"\n"),
        ("nested comment", "a:\n  - \"one\n  # two\"\n"),
        ("comment without a space", "a: \"one\n#two\"\n"),
        ("key at end of file", "a: \"one\nb: two\""),
        ("dash at end of file", "- \"one\n- two\""),
        ("trailing spaces at end of file", "a: \"one\nb: two\"  "),
        ("comment at end of file", "a: \"one\nb: two\" # note"),
        ("nested key at end of file", "a:\n  - b: 'one\n    c: two'"),
    ] {
        for mode in [Rewrite::Fix, Rewrite::Format] {
            let (output, notice) = rewrite(input, SourceKind::Yaml, mode);
            assert_eq!(output, None, "{case}");
            assert!(notice.contains("syntax"), "{case}: {notice}");
        }
    }
}

#[test]
fn quoted_lines_that_may_be_document_markers_are_refused() {
    for input in [
        "a: \"one\n---\"\n",
        "a: \"one\n---two\"\n",
        "a: 'one\n...'\n",
        "a:\n  b: 'one\n...two'\n",
    ] {
        for mode in [Rewrite::Fix, Rewrite::Format] {
            let (output, notice) = rewrite(input, SourceKind::Yaml, mode);
            assert_eq!(output, None, "{input:?}");
            assert!(notice.contains("syntax"), "{input:?}: {notice}");
        }
    }
}

#[test]
fn under_indented_plain_flow_continuations_are_left_alone() {
    for input in [
        "a: [one\ntwo]\n",
        "a: [one\n- two]\n",
        "a:\n  b: [one\n  two]\n",
    ] {
        for mode in [Rewrite::Fix, Rewrite::Format] {
            let (output, notice) = rewrite(input, SourceKind::Yaml, mode);
            assert_eq!(output, None, "{input:?}");
            assert!(notice.contains("syntax"), "{input:?}: {notice}");
        }
    }
}

#[test]
fn quoted_repair_keeps_tabs_on_disabled_lines_of_other_documents() {
    let (output, _) = rewrite(
        "a: \"one\ntwo\"\n---\nb: \"x\n \ty\" # ryl disable-line rule:indentation\n",
        SourceKind::Yaml,
        Rewrite::Fix,
    );
    assert_eq!(
        output.as_deref(),
        Some(
            "a: \"one\n two\"\n---\nb: \"x\n \ty\" # ryl disable-line rule:indentation\n"
        )
    );
}

#[test]
fn yaml_config_with_a_misindented_quoted_scalar_is_rejected() {
    for (config, error) in [
        (
            "rules: {anchors: enable}\nlocale: \"en_US\n.UTF-8\"\n",
            "invalid indentation in multiline quoted scalar",
        ),
        (
            "rules: {anchors: enable}\nlocale: \"en_US\n\t.UTF-8\"\n",
            "tab cannot be used as indentation",
        ),
        (
            "x: {a: [1,\n2]}\nignore: \"a\nb\"\nrules: {truthy: enable}\n",
            "invalid indentation in multiline quoted scalar",
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("case.yaml"), "a: 1\n").unwrap();
        std::fs::write(temp.path().join(".yamllint"), config).unwrap();
        for args in [vec![], vec!["-d", config], vec!["-c", ".yamllint"]] {
            let output = Command::new(env!("CARGO_BIN_EXE_ryl"))
                .current_dir(temp.path())
                .arg("check")
                .args(&args)
                .arg("case.yaml")
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(2), "{args:?}: {stderr}");
            assert!(stderr.contains(error), "{args:?}: {stderr}");
        }
    }
}

#[test]
fn yaml_config_with_other_relaxed_indentation_still_loads() {
    for config in [
        "rules: {anchors: enable}\nlocale: 'C\n'\n",
        "rules: {anchors: enable,\nbraces: enable}\n",
        "ignore: [x, 'a\n\n\tb']\nrules: {truthy: enable}\n",
    ] {
        assert!(YamlLintConfig::from_yaml_str(config).is_ok(), "{config:?}");
    }
}

#[test]
fn quoted_continuation_at_end_of_file_is_repaired() {
    for mode in [Rewrite::Fix, Rewrite::Format] {
        let (output, notice) = rewrite("a: \"one\ntwo\"", SourceKind::Yaml, mode);
        assert_eq!(output.unwrap().trim_end(), "a: \"one\n two\"");
        assert!(notice.contains("repaired it"), "{notice}");
    }
}

#[test]
fn repair_keeps_key_like_text_that_is_already_deep_enough() {
    for (input, expected) in [
        (
            "a: \"one\n b: two\nthree\"\n",
            "a: \"one\n  b: two\n three\"\n",
        ),
        ("a: \"one\nhttp://b\"\n", "a: \"one\n http://b\"\n"),
        ("a: {\"one\ntwo\": 1}\n", "a: {\"one\n two\": 1}\n"),
        (
            "a: \"one\n b: two\"\nc: [1,\n2]\n",
            "a: \"one\n b: two\"\nc: [1,\n    2]\n",
        ),
    ] {
        for mode in [Rewrite::Fix, Rewrite::Format] {
            let (output, _) = rewrite(input, SourceKind::Yaml, mode);
            assert_eq!(output.as_deref(), Some(expected), "{input:?}");
        }
    }
}

#[test]
fn check_reports_and_explains_repairable_quoted_continuations() {
    let cfg = YamlLintConfig::from_toml_str("[lint.rules.anchors]").unwrap();
    for (input, error) in [
        (
            "a: \"one\ntwo\"\n",
            "invalid indentation in multiline quoted scalar",
        ),
        ("a: 'one\n\ttwo'\n", "tab cannot be used as indentation"),
    ] {
        let problems = ryl::lint::lint_str_with_repair_help(
            input,
            Path::new("case.yaml"),
            &cfg,
            Path::new("."),
        );
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(
            problems[0].message,
            format!(
                "syntax error: {error} (syntax); help: ryl check --fix or ryl format can repair it"
            )
        );
    }
}

#[test]
fn formatting_keeps_flow_closers_deeper_than_the_enclosing_block() {
    let cfg = YamlLintConfig::from_toml_str("[format]").unwrap();
    for (input, expected) in [
        (" \na: [a\n ]", "a: [a\n ]\n"),
        ("a: [a\n]\n", "a: [a\n ]\n"),
        ("- key: {a: b\n}\n", "- key: {a: b\n   }\n"),
        ("[a\n]\n", "[a\n]\n"),
    ] {
        let output = ryl::format::format_str(input, &cfg, Path::new("case.yaml"), &[]);
        assert_eq!(output, expected);
        assert!(
            Parser::new_from_str_with_options(
                &output,
                ryl_yaml_parser::options! { strict_indentation: true }
            )
            .collect::<Result<Vec<_>, _>>()
            .is_ok()
        );
    }
}

#[test]
fn lint_repair_uses_the_configured_formatter_indent_width() {
    let input = "outer:\n    flow: [a,\nb]\n";
    let cfg = YamlLintConfig::from_toml_str(
        "indent-width = 4\n[lint.rules.document-start]\n",
    )
    .unwrap();
    let output =
        ryl::fix::apply_safe_fixes(input, &cfg, Path::new("case.yaml"), Path::new("."));
    assert_eq!(output, "---\nouter:\n    flow: [a,\n           b]\n");
}

#[test]
fn lint_fix_selection_does_not_gate_formatter_repair() {
    let cfg =
        YamlLintConfig::from_toml_str("[lint]\nfixable = []\n[format]\n").unwrap();
    assert_eq!(
        ryl::format::format_str(INPUT, &cfg, Path::new("case.yaml"), &[]),
        OUTPUT
    );
}

#[test]
fn markdown_repair_notices_do_not_report_a_syntax_skip() {
    let input = format!("```yaml\n{INPUT}```\n");
    let cfg = YamlLintConfig::from_toml_str("[format]").unwrap();
    for rewrite in [Rewrite::Fix, Rewrite::Format] {
        let preview = ryl::fix::diff_outcome(
            &input,
            &cfg,
            Path::new("case.md"),
            Path::new("."),
            SourceKind::Markdown,
            rewrite,
        );
        assert!(preview.changed);
        assert_eq!(preview.skipped.len(), 1, "{:?}", preview.skipped);
        assert!(preview.skipped[0].message.contains("repaired it"));
        let (output, notices) = rewrite_str(
            &input,
            &cfg,
            Path::new("case.md"),
            Path::new("."),
            SourceKind::Markdown,
            rewrite,
        );
        assert_eq!(output.unwrap(), format!("```yaml\n{OUTPUT}```\n"));
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(notices[0].message.contains("repaired it"));
    }
}

#[test]
fn repaired_output_preserves_tag_anchor_comment_and_events() {
    let input = "flow: &items !local [a, # keep\nb]\ncopy: *items\n";
    let cfg = YamlLintConfig::from_toml_str("[format]").unwrap();
    let output = ryl::format::format_str(input, &cfg, Path::new("case.yaml"), &[]);
    assert_ne!(output, input);
    let before: Vec<_> = Parser::new_from_str(input)
        .map(|item| item.unwrap().0)
        .collect();
    let after: Vec<_> = Parser::new_from_str_with_options(
        &output,
        ryl_yaml_parser::options! { strict_indentation: true },
    )
    .map(|item| item.unwrap().0)
    .collect();
    assert_eq!(before, after);
    assert_eq!(
        ryl::format::format_str(&output, &cfg, Path::new("case.yaml"), &[]),
        output
    );
}

#[cfg(feature = "lsp")]
#[test]
fn lsp_diagnoses_and_formats_9c9n() {
    use ryl::lsp::{analysis, encoding::PositionEncoding};
    let cfg = YamlLintConfig::from_toml_str("[lint.rules.document-start]").unwrap();
    let path = Path::new("case.yaml");
    let diagnostics = analysis::diagnostics(
        INPUT,
        path,
        &cfg,
        Path::new("."),
        SourceKind::Yaml,
        PositionEncoding::Utf16,
    );
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].message.contains("syntax"));
    let edit = analysis::rewrite_edit(
        INPUT,
        path,
        &cfg,
        Path::new("."),
        SourceKind::Yaml,
        PositionEncoding::Utf16,
        Rewrite::Format,
    )
    .unwrap();
    assert_eq!(edit.new_text, OUTPUT);
    assert!(
        analysis::diagnostics(
            &edit.new_text,
            path,
            &cfg,
            Path::new("."),
            SourceKind::Yaml,
            PositionEncoding::Utf16
        )
        .is_empty()
    );
    let cfg = YamlLintConfig::from_toml_str("[lint.rules.comments]\n").unwrap();
    assert!(
        analysis::fix_rule_edit(
            "flow: [a, #bad\nb]\n",
            path,
            &cfg,
            Path::new("."),
            SourceKind::Yaml,
            PositionEncoding::Utf16,
            "comments"
        )
        .is_none()
    );
}

#[test]
fn refused_repair_previews_report_only_the_syntax_error() {
    let cfg = YamlLintConfig::from_toml_str("[format]").unwrap();
    let input = "flow: [a,\nb, # ryl disable-line rule:indentation\nc]\n";
    for rewrite in [Rewrite::Fix, Rewrite::Format] {
        let preview = ryl::fix::diff_outcome(
            input,
            &cfg,
            Path::new("case.yaml"),
            Path::new("."),
            SourceKind::Yaml,
            rewrite,
        );
        assert!(!preview.changed);
        assert_eq!(preview.skipped.len(), 1);
        assert!(preview.skipped[0].message.contains("syntax"));
    }
}

#[test]
fn markdown_preview_keeps_empty_and_invalid_regions_beside_a_formatted_region() {
    let cfg = YamlLintConfig::from_toml_str("[format]").unwrap();
    let input = "```yaml\n\n```\n```yaml\nbad: [\n```\n```yaml\nx: 'one'\n```\n";
    let preview = ryl::fix::diff_outcome(
        input,
        &cfg,
        Path::new("case.md"),
        Path::new("."),
        SourceKind::Markdown,
        Rewrite::Format,
    );
    assert!(preview.changed);
    let diff = preview.diff.unwrap();
    assert!(diff.contains("+x: one"));
    assert!(!diff.contains("-bad: ["));
    assert_eq!(preview.skipped.len(), 1);
    assert!(preview.skipped[0].message.contains("syntax"));
}

#[test]
fn per_line_ignores_cannot_leave_a_repair_with_invalid_syntax() {
    let temp = tempfile::tempdir().unwrap();
    let config = temp.path().join("config.toml");
    let file = temp.path().join("case.yaml");
    std::fs::write(
        &config,
        "[lint.rules.document-start]\n[[lint.per-line-ignores]]\nregex = '^b,'\nrules = ['indentation']\n",
    )
    .unwrap();
    std::fs::write(&file, INPUT).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_ryl"))
        .args(["check", "--diff", "-c"])
        .arg(config)
        .arg(&file)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(std::fs::read_to_string(file).unwrap(), INPUT);
    assert!(!String::from_utf8_lossy(&output.stdout).contains("@@"));
    assert!(String::from_utf8_lossy(&output.stderr).contains("syntax"));
}
