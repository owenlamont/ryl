use std::path::Path;

use ryl::config::YamlLintConfig;
use ryl::format::{conflicts, format_str};
use ryl::lint::lint_str;

use crate::common::cli::ryl_on;
use crate::property::reference::check_values;

const REQUIRED: &str = "[lint.rules.quoted-strings]\nrequired = true\n";

#[test]
fn retained_plain_flow_requirements_are_not_quote_style_conflicts() {
    let config = "[lint.rules.quoted-strings]\nrequired = false\nextra-required-flow = ['^a$']\n";
    let cfg = YamlLintConfig::from_toml_str(config).unwrap();
    assert!(conflicts(&cfg).is_empty());
    let (code, _, stderr, output) =
        ryl_on(Some(config), "v: [a]\n", &["format", "--no-cache"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    assert_eq!(output, "v: [a]\n");
    assert!(!lint_str(&output, Path::new("a.yaml"), &cfg, Path::new("")).is_empty());
}

#[test]
fn block_target_keeps_compatibility_plain_flow_values_and_converts_siblings() {
    let config = "[format]\nmapping-style = 'block'\n[lint.rules.quoted-strings]\nrequired = false\nextra-required = ['\\?']\n";
    let cfg = YamlLintConfig::from_toml_str(config).unwrap();
    let input = "held: {key: a?b}\nchanged: {key: word}\nouter: {held: {key: a?b}, changed: word}\n";
    let expected = "held: {key: a?b}\nchanged:\n  key: word\nouter:\n  held: {key: a?b}\n  changed: word\n";
    assert_eq!(format_str(input, &cfg, Path::new("a.yaml"), &[]), expected);
    assert_eq!(
        format_str(expected, &cfg, Path::new("a.yaml"), &[]),
        expected
    );
    check_values(input, expected).unwrap();
}

#[test]
fn block_target_keeps_compatibility_plain_flow_keys() {
    let config = "[format]\nmapping-style = 'block'\n[lint.rules.quoted-strings]\nrequired = false\ncheck-keys = true\nextra-required = ['\\?']\n";
    let cfg = YamlLintConfig::from_toml_str(config).unwrap();
    let input = "held: {a?b: word}\nchanged: {key: word}\n";
    let expected = "held: {a?b: word}\nchanged:\n  key: word\n";
    assert_eq!(format_str(input, &cfg, Path::new("a.yaml"), &[]), expected);
    assert_eq!(
        format_str(expected, &cfg, Path::new("a.yaml"), &[]),
        expected
    );
    check_values(input, expected).unwrap();
}

#[test]
fn helm_block_target_keeps_existing_plain_flow_url() {
    let config = ryl::config::init::Preset::Helm.toml().replacen(
        "[format]\n",
        "[format]\nsequence-style = 'block'\n",
        1,
    );
    let cfg = YamlLintConfig::from_toml_str(&config).unwrap();
    let input = "v: [/health?ready=true]\nother: [plain]\n";
    let expected = "v: [/health?ready=true]\nother:\n  - 'plain'\n";
    assert_eq!(
        format_str(input, &cfg, Path::new("values.yaml"), &[]),
        expected
    );
    assert_eq!(
        format_str(expected, &cfg, Path::new("values.yaml"), &[]),
        expected
    );
    check_values(input, expected).unwrap();
}

#[test]
fn block_target_retains_nested_implicit_flow_mapping() {
    let cfg = YamlLintConfig::from_toml_str("[format]\nsequence-style = 'block'\nmapping-style = 'block'\n[lint.rules.quoted-strings]\nrequired = false\nextra-required = ['\\?']\n").unwrap();
    let input = "items: [key: a?b, {other: a?b}]\nplain: [word]\n";
    let expected = "items:\n  - {key: a?b}\n  - {other: a?b}\nplain:\n  - word\n";
    assert_eq!(format_str(input, &cfg, Path::new("a.yaml"), &[]), expected);
    assert_eq!(
        format_str(expected, &cfg, Path::new("a.yaml"), &[]),
        expected
    );
    check_values(input, expected).unwrap();
}

#[test]
fn retained_implicit_flow_mapping_expands_on_the_first_format() {
    let cfg = YamlLintConfig::from_toml_str("[format]\nsequence-style = 'block'\nmapping-style = 'block'\nmapping-expand = 'always'\n[lint.rules.quoted-strings]\nrequired = false\ncheck-keys = true\nextra-required = ['\\?|^:']\n").unwrap();
    for pair in [
        "key: a?b",
        "key: ?foo",
        "?foo: value",
        "key: :foo",
        ":foo: value",
    ] {
        let input = format!("items: [{pair}]\n");
        let expected = format!("items:\n  - {{\n    {pair},\n   }}\n");
        let output = format_str(&input, &cfg, Path::new("a.yaml"), &[]);
        assert_eq!(output, expected);
        assert_eq!(format_str(&output, &cfg, Path::new("a.yaml"), &[]), output);
        check_values(&input, &output).unwrap();
    }
}

#[test]
fn retained_implicit_mapping_after_compact_dashes_stays_valid() {
    let cfg = YamlLintConfig::from_toml_str("line-length = 18\n[format]\nsequence-style = 'block'\nmapping-style = 'block'\nsequence-expand = 'auto'\nmapping-expand = 'always'\n[lint.rules.quoted-strings]\nrequired = false\nextra-required = ['\\?']\n").unwrap();
    let input = "v: [[key: a?b], [plain]]\n";
    let output = format_str(input, &cfg, Path::new("a.yaml"), &[]);
    check_values(input, &output).unwrap();
    assert_eq!(format_str(&output, &cfg, Path::new("a.yaml"), &[]), output);
    assert_eq!(
        output,
        "v:\n  - - {\n      key: a?b,\n     }\n  - - plain\n"
    );
}

#[test]
fn retained_flow_width_fallback_still_expands() {
    let cfg = YamlLintConfig::from_toml_str("line-length = 10\n[format]\nsequence-style = 'flow'\nsequence-expand = 'always'\n[lint.rules.quoted-strings]\nrequired = false\nextra-required = ['\\?']\n").unwrap();
    let input = "items: [long?word]\n";
    let expected = "items:\n  [\n    long?word,\n  ]\n";
    assert_eq!(format_str(input, &cfg, Path::new("a.yaml"), &[]), expected);
    assert_eq!(
        format_str(expected, &cfg, Path::new("a.yaml"), &[]),
        expected
    );
    check_values(input, expected).unwrap();
}

#[test]
fn explicit_string_tag_without_block_requirement_can_convert() {
    formatted(
        "v: [!!str a?b]\n",
        "[format]\nsequence-style = 'block'\n[lint.rules.quoted-strings]\nrequired = true\nextra-required-flow = ['\\?']\n",
        "v:\n  - !!str a?b\n",
    );
}

#[test]
fn multiline_implicit_flow_refusal_still_converts_siblings() {
    let cfg = YamlLintConfig::from_toml_str("[format]\nsequence-style = 'block'\nmapping-style = 'block'\n[lint.rules.quoted-strings]\nrequired = false\nextra-required = ['\\?']\n").unwrap();
    let input = "items: [key: a?b\n  tail]\nother: [word]\n";
    let expected = "items: [key: a?b\n  tail]\nother:\n  - word\n";
    assert_eq!(format_str(input, &cfg, Path::new("a.yaml"), &[]), expected);
    assert_eq!(
        format_str(expected, &cfg, Path::new("a.yaml"), &[]),
        expected
    );
    check_values(input, expected).unwrap();
}

#[test]
fn width_fallback_retains_compatibility_plain_flow() {
    let cfg = YamlLintConfig::from_toml_str("line-length = 10\n[format]\nsequence-style = 'flow'\n[lint.rules.quoted-strings]\nrequired = false\nextra-required = ['\\?']\n").unwrap();
    let input = "items: [long?word]\nother: [longword]\n";
    let output = format_str(input, &cfg, Path::new("a.yaml"), &[]);
    assert!(output.starts_with("items: [long?word]\n"), "{output}");
    assert!(output.ends_with("other:\n  - longword\n"), "{output}");
    assert_eq!(format_str(&output, &cfg, Path::new("a.yaml"), &[]), output);
    check_values(input, &output).unwrap();
}

#[test]
fn retained_flow_still_honors_line_break_targets() {
    let cfg = YamlLintConfig::from_toml_str("[format]\nsequence-style = 'block'\nsequence-expand = 'always'\n[lint.rules.quoted-strings]\nrequired = false\nextra-required = ['\\?']\n").unwrap();
    let input = "items: [a?b, plain]\n";
    let output = format_str(input, &cfg, Path::new("a.yaml"), &[]);
    assert_eq!(output, "items:\n  [\n    a?b,\n    plain,\n  ]\n");
    assert_eq!(format_str(&output, &cfg, Path::new("a.yaml"), &[]), output);
    check_values(input, &output).unwrap();
}

#[test]
fn flow_key_without_block_quote_requirement_can_convert() {
    let cfg = YamlLintConfig::from_toml_str("[format]\nmapping-style = 'block'\n[lint.rules.quoted-strings]\nrequired = true\ncheck-keys = false\nextra-required-flow = ['\\?']\n").unwrap();
    let input = "v: {a?b: word}\n";
    let expected = "v:\n  a?b: 'word'\n";
    assert_eq!(format_str(input, &cfg, Path::new("a.yaml"), &[]), expected);
    assert_eq!(
        format_str(expected, &cfg, Path::new("a.yaml"), &[]),
        expected
    );
    check_values(input, expected).unwrap();
}

#[test]
fn retained_flow_keeps_line_quote_suppression_attached() {
    let cfg = YamlLintConfig::from_toml_str("[format]\nsequence-style = 'block'\n[lint.rules.quoted-strings]\nrequired = false\nextra-required = ['\\?']\n").unwrap();
    let input = "items: [a?b]  # ryl disable-line rule:quoted-strings\n";
    assert_eq!(format_str(input, &cfg, Path::new("a.yaml"), &[]), input);
}

#[test]
fn typed_flow_scalars_do_not_block_collection_conversion() {
    formatted(
        "v: [1, !!int 1, !!str 1]\n",
        "[format]\nsequence-style = 'block'\n[lint.rules.quoted-strings]\nrequired = false\nextra-required = ['1']\n",
        "v:\n  - 1\n  - !!int 1\n  - !!str 1\n",
    );
}

#[test]
fn compatibility_patterns_preserve_plain_flow_and_protect_block_conversion() {
    for option in ["extra-required", "extra-required-flow"] {
        for value in ["?x", "?a:b", ":foo", "a?b", "/health?ready=true"] {
            let config = format!(
                "[format]\nsequence-style = 'flow'\nmapping-style = 'flow'\n[lint.rules.quoted-strings]\nrequired = false\ncheck-keys = true\n{option} = ['\\?|^:']\n"
            );
            let cfg = YamlLintConfig::from_toml_str(&config).unwrap();
            for input in [format!("v: [{value}]\n"), format!("v: {{{value}: y}}\n")] {
                assert_eq!(format_str(&input, &cfg, Path::new("a.yaml"), &[]), input);
                assert_eq!(
                    ryl::fix::apply_safe_fixes(
                        &input,
                        &cfg,
                        Path::new("a.yaml"),
                        Path::new("")
                    ),
                    input
                );
                assert!(
                    !lint_str(&input, Path::new("a.yaml"), &cfg, Path::new(""))
                        .is_empty()
                );
            }
            let input = format!("v:\n  - {value}\n");
            let output = format_str(&input, &cfg, Path::new("a.yaml"), &[]);
            assert_eq!(output, format!("v: ['{value}']\n"));
            assert_eq!(format_str(&output, &cfg, Path::new("a.yaml"), &[]), output);
        }
    }
}

fn formatted(input: &str, config: &str, expected: &str) {
    let cfg = YamlLintConfig::from_toml_str(config).unwrap();
    let output = format_str(input, &cfg, Path::new("a.yaml"), &[]);
    assert_eq!(output, expected);
    check_values(input, &output).unwrap();
    assert_eq!(format_str(&output, &cfg, Path::new("a.yaml"), &[]), output);
    assert!(lint_str(&output, Path::new("a.yaml"), &cfg, Path::new("")).is_empty());
}

#[test]
fn flow_only_requirements_still_normalize_block_quotes() {
    formatted(
        "block: a?b\nquoted: \"plain\"\nnecessary: \"a: b\"\n",
        "[lint.rules.quoted-strings]\nrequired = false\nextra-required-flow = ['\\?|^:']\n",
        "block: a?b\nquoted: plain\nnecessary: 'a: b'\n",
    );
}

#[test]
fn extra_required_preserves_plain_flow_url() {
    for required in ["false", "'only-when-needed'"] {
        let cfg = YamlLintConfig::from_toml_str(&format!(
                "[lint.rules.quoted-strings]\nrequired = {required}\nextra-required = ['\\?']\n"
            )).unwrap();
        let input = "args: [/health?ready=true]\n";
        assert_eq!(format_str(input, &cfg, Path::new("a.yaml"), &[]), input);
        assert!(!lint_str(input, Path::new("a.yaml"), &cfg, Path::new("")).is_empty());
    }
}

#[test]
fn required_quotes_values_not_keys() {
    formatted(
        "key: value\n'other': text\n",
        REQUIRED,
        "key: 'value'\nother: 'text'\n",
    );
}

#[test]
fn check_keys_quotes_keys() {
    formatted(
        "key: value\n",
        &format!("{REQUIRED}check-keys = true\n"),
        "'key': 'value'\n",
    );
}

#[test]
fn typed_scalars_stay_plain() {
    formatted(
        "a: [true, 8080, null, 011, .inf, on, 2026-01-01, text]\n",
        REQUIRED,
        "a: [true, 8080, null, 011, .inf, on, 2026-01-01, 'text']\n",
    );
    formatted(
        "a: [true, 8080, null, 011, .inf, on, 2026-01-01, text]\n",
        &format!("target-version = '1.2'\n{REQUIRED}"),
        "a: [true, 8080, null, 011, .inf, 'on', '2026-01-01', 'text']\n",
    );
}

#[test]
fn directives_override_target() {
    formatted(
        "%YAML 1.1\n---\na: [on, 2026-01-01, text]\n",
        &format!("target-version = '1.2'\n{REQUIRED}"),
        "%YAML 1.1\n---\na: [on, 2026-01-01, 'text']\n",
    );
    formatted(
        "%YAML 1.2\n---\na: [on, 2026-01-01, text]\n",
        REQUIRED,
        "%YAML 1.2\n---\na: ['on', '2026-01-01', 'text']\n",
    );
}

#[test]
fn extra_allowed_retains_without_adding() {
    formatted(
        "a: 'keep'\nb: keep\nc: 'drop'\n",
        "[lint.rules.quoted-strings]\nrequired = 'only-when-needed'\nextra-allowed = ['^keep$']\n",
        "a: 'keep'\nb: keep\nc: drop\n",
    );
}

#[test]
fn wrapped_sequence_quotes_survive_dash_spacing() {
    for style in ["single", "double"] {
        let quote = if style == "single" { '\'' } else { '"' };
        formatted(
            "a:\n-  first\n   second\n-   third\n    fourth\n",
            &format!("[format]\nquote-style = '{style}'\n{REQUIRED}"),
            &format!(
                "a:\n  - {quote}first\n     second{quote}\n  - {quote}third\n      fourth{quote}\n"
            ),
        );
    }
}

#[test]
fn wrapped_final_quotes_survive_collection_conversion() {
    for style in ["single", "double"] {
        for newline in ["\n", "\r", "\r\n"] {
            let quote = if style == "single" { '\'' } else { '"' };
            formatted(
                &format!("b: [a]{newline}a: first{newline}  café"),
                &format!(
                    "[format]\nquote-style = '{style}'\ndocument-end = 'add'\nsequence-expand = 'always'\n{REQUIRED}"
                ),
                &format!(
                    "b:\n  [\n    {quote}a{quote},\n  ]\na: {quote}first\n  café{quote}\n...\n"
                ),
            );
        }
    }
}

#[test]
fn wrapped_plain_keeps_breaks_and_value() {
    for style in ["single", "double"] {
        for input in [
            "a: first word\n  second word\n",
            "a: first 'word' \\\"x\\\"\n\n  second ''word''\n",
            "a: ${{ first &&\n  second }}\n",
            "flow: [first\n  second]\n",
        ] {
            let cfg = format!("[format]\nquote-style = '{style}'\n{REQUIRED}");
            let config = YamlLintConfig::from_toml_str(&cfg).unwrap();
            let output = format_str(input, &config, Path::new("a.yaml"), &[]);
            assert_ne!(output, input);
            assert_eq!(input.lines().count(), output.lines().count(), "{output:?}");
            formatted(input, &cfg, &output);
        }
    }
    formatted(
        "a: first word\r\n  second word\r\n",
        &format!("[format]\nline-ending = 'cr-lf'\n{REQUIRED}"),
        "a: 'first word\r\n  second word'\r\n",
    );
}

#[test]
fn required_quotes_follow_prose_and_collection_targets() {
    for mode in ["always", "never", "preserve"] {
        let cfg =
            format!("line-length = 18\n[format]\nprose-wrap = '{mode}'\n{REQUIRED}");
        let config = YamlLintConfig::from_toml_str(&cfg).unwrap();
        let input = "a: first word\n  second word and third word\n";
        let output = format_str(input, &config, Path::new("a.yaml"), &[]);
        formatted(input, &cfg, &output);
    }
    formatted(
        "a:\n  - text\n",
        &format!("[format]\nsequence-style = 'flow'\n{REQUIRED}"),
        "a: ['text']\n",
    );
    formatted(
        "a: [text]\n",
        &format!("[format]\nsequence-style = 'block'\n{REQUIRED}"),
        "a:\n  - 'text'\n",
    );
}

#[test]
fn requirements_honor_suppression_and_tags() {
    formatted(
        "a: !!str text\nb: &x text\nc: *x\nd: !local text\ne: |\n  text\n",
        REQUIRED,
        "a: !!str text\nb: &x 'text'\nc: *x\nd: !local 'text'\ne: |\n  text\n",
    );
    let cfg = YamlLintConfig::from_toml_str(REQUIRED).unwrap();
    for input in [
        "a: text  # ryl disable-line rule:quoted-strings\n",
        "# ryl format-ignore\na: text\n",
        "# ryl disable-file\na: text\n",
    ] {
        assert_eq!(format_str(input, &cfg, Path::new("a.yaml"), &[]), input);
    }
}

#[test]
fn quote_conflicts_remain_specific() {
    for required in ["false", "'only-when-needed'"] {
        let cfg = YamlLintConfig::from_toml_str(&format!("[lint.rules.quoted-strings]\nrequired = {required}\nextra-required = ['secret']\nallow-double-quotes-for-escaping = true\n")).unwrap();
        assert!(conflicts(&cfg).is_empty());
    }
    let cfg = YamlLintConfig::from_toml_str(&format!(
        "[format]\nquote-style = 'double'\n{REQUIRED}quote-type = 'single'\n"
    ))
    .unwrap();
    let warnings = conflicts(&cfg);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("format.quote-style wins"));
    assert!(!warnings[0].contains("required = false"));
    let cfg = YamlLintConfig::from_toml_str("[format]\nkeep-quotes = true\n[lint.rules.quoted-strings]\nrequired = 'only-when-needed'\n").unwrap();
    assert!(conflicts(&cfg)[0].contains("format.keep-quotes wins"));
    let cfg = YamlLintConfig::from_toml_str(&format!(
        "[format]\nquote-style = 'preserve'\n{REQUIRED}"
    ))
    .unwrap();
    assert!(conflicts(&cfg).is_empty());
    assert_eq!(
        format_str("a: text\n", &cfg, Path::new("a.yaml"), &[]),
        "a: text\n"
    );
}

#[test]
fn long_implicit_key_quote_refused() {
    let cfg = format!("{REQUIRED}check-keys = true\n");
    for key in [
        "a".repeat(1023),
        format!("{}\\''", "a".repeat(1019)),
        format!("&a {}", "é".repeat(1020)),
    ] {
        let input = format!("{key}: text\n");
        let (code, _, stderr, output) =
            ryl_on(Some(&cfg), &input, &["format", "--no-cache"]);
        assert_eq!(code, 0, "{stderr}");
        assert_eq!(output, format!("{key}: 'text'\n"));
        assert!(
            stderr.contains("implicit key would exceed 1024 characters"),
            "{stderr}"
        );
        check_values(&input, &output).unwrap();
    }
    let key = "é".repeat(1022);
    formatted(
        &format!("{key}: text\n"),
        &cfg,
        &format!("'{key}': 'text'\n"),
    );
    let key = "a".repeat(1023);
    formatted(
        &format!("? {key}\n: text\n"),
        &cfg,
        &format!("? '{key}'\n: 'text'\n"),
    );
}

#[test]
fn fix_and_format_keep_implicit_keys_within_the_length_limit() {
    let spacing = "[lint.rules]\ncommas = 'enable'\n[lint.rules.brackets]\nmin-spaces-inside = 1\nmax-spaces-inside = 1\n";
    let quotes = &format!("{REQUIRED}check-keys = true\n");
    let both = &format!("{spacing}{quotes}");
    let key = |open: &str, ch: &str, count, close: &str| {
        format!("{open}{}{close}: 1\n", ch.repeat(count))
    };
    for (command, config, ch, last, (open, close), (fixed_open, fixed_close)) in [
        ("check", quotes.as_str(), "a", 1022, ("", ""), ("'", "'")),
        ("check", quotes, "é", 1022, ("", ""), ("'", "'")),
        ("check", quotes, "a", 1016, ("[b,", "]"), ("['b','", "']")),
        ("check", spacing, "é", 1017, ("[b,", "]"), ("[ b, ", " ]")),
        ("check", both, "a", 1013, ("[b,", "]"), ("[ 'b', '", "' ]")),
        ("format", spacing, "é", 1019, ("[b,", "]"), ("[b, ", "]")),
    ] {
        let args: &[&str] = if command == "check" {
            &["check", "--fix"]
        } else {
            &["format"]
        };
        let input = key(open, ch, last, close);
        let (code, _, stderr, output) = ryl_on(Some(config), &input, args);
        assert_eq!(code, 0, "{stderr}");
        assert_eq!(output, key(fixed_open, ch, last, fixed_close));
        let input = key(open, ch, last + 1, close);
        let (code, _, stderr, output) = ryl_on(Some(config), &input, args);
        assert_eq!(code, i32::from(command == "check"), "{stderr}");
        assert_eq!(output, input);
        assert!(!stderr.contains("syntax"), "{stderr}");
    }
}

#[test]
fn a_key_that_spacing_would_make_too_long_is_reported_where_it_is() {
    let config = "[files]\nmarkdown = ['*.md']\n[lint.rules]\ncommas = 'enable'\n";
    let yaml = format!("a: é\nb: {{? é : 1, [b,{}]: v}}\n", "a".repeat(1020));
    let markdown = format!("```yaml\n{yaml}```\n");
    for (args, expected) in [
        (&["check", "--fix"][..], 1),
        (&["check", "--diff"], 0),
        (&["format"], 0),
        (&["format", "--check"], 1),
        (&["format", "--diff"], 1),
    ] {
        let verb = if args[0] == "check" { "fix" } else { "format" };
        for (input, flag, line) in
            [(&yaml, None, 2), (&markdown, Some("--markdown"), 3)]
        {
            let args: Vec<_> = args.iter().copied().chain(flag).collect();
            let (code, _, stderr, output) = ryl_on(Some(config), input, &args);
            assert_eq!(code, expected, "{args:?}: {stderr}");
            assert_eq!(&output, input);
            let reason = format!(
                "cannot {verb} this file safely: this implicit key would exceed 1024 characters"
            );
            let notices: Vec<_> = stderr
                .lines()
                .filter(|line| line.contains(&reason))
                .collect();
            assert_eq!(notices.len(), 1, "{args:?}: {stderr}");
            assert!(notices[0].contains(&format!("{line}:14 ")), "{stderr}");
        }
    }
}

#[test]
fn spacing_counts_towards_a_flow_key_on_several_lines() {
    let input = |count| format!("x: {{[b,\n    c,{}]: v}}\n", "a".repeat(count));
    let config = "[format]\n";
    let (_, _, stderr, output) = ryl_on(Some(config), &input(1010), &["format"]);
    assert_eq!(stderr, "");
    let widest = 1010 + 1024 - output[output.find("[b").unwrap()..].find(':').unwrap();
    for (count, refused) in [(widest, false), (widest + 1, true)] {
        let (_, _, stderr, output) = ryl_on(Some(config), &input(count), &["format"]);
        assert_eq!(output == input(count), refused, "{output}");
        assert_eq!(stderr.contains("would exceed"), refused, "{stderr}");
    }
}

#[test]
fn jinja_header_stays_skipped() {
    let input = "#!jinja|yaml\na: {{ value }}\n";
    let (code, _, _, output) = ryl_on(Some(REQUIRED), input, &["format", "--no-cache"]);
    assert_eq!(code, 2);
    assert_eq!(output, input);
}

#[test]
fn implicit_collection_keys_skip_required_quotes() {
    let config = format!("{REQUIRED}check-keys = true\n");
    for key in [
        format!("[{}]", "a".repeat(1021)),
        format!("[{}, b]", "a".repeat(1017)),
        format!("{{{}: b}}", "a".repeat(1017)),
    ] {
        let input = format!("{key}: 1\n");
        let (code, _, stderr, output) =
            ryl_on(Some(&config), &input, &["format", "--no-cache"]);
        assert_eq!(code, 0, "{stderr}");
        assert_eq!(output, input);
        let (code, _, _, again) =
            ryl_on(Some(&config), &output, &["format", "--no-cache"]);
        assert_eq!(code, 0);
        assert_eq!(again, output);
    }
    for input in ["[a, b]: text\n", "{a: [b]}: text\n", "[[a], b]: text\n"] {
        let (_, _, stderr, output) =
            ryl_on(Some(&config), input, &["format", "--no-cache"]);
        assert_eq!(output, input.replace("text", "'text'"));
        assert!(!stderr.contains("implicit key would exceed"));
        check_values(input, &output).unwrap();
    }
    formatted("? [a, b]\n: text\n", &config, "? ['a', 'b']\n: 'text'\n");
}

#[test]
fn implicit_collection_key_quote_refusals_are_reported() {
    for (config, expected) in [
        (format!("{REQUIRED}check-keys = true\n"), "[a?b]: 'value'\n"),
        ("[lint.rules.quoted-strings]\nrequired = false\nextra-required-flow = ['\\?']\n".to_owned(), "[a?b]: value\n"),
    ] {
        let (_, _, stderr, output) = ryl_on(Some(&config), "[a?b]: value\n", &["format", "--no-cache"]);
        assert_eq!(output, expected);
        assert_eq!(stderr.contains("cannot add quotes inside an implicit collection key"), config.contains("required = true"), "{stderr}");
    }
}

#[test]
fn formatter_requirements_ignore_lint_fix_filters() {
    formatted(
        "a: text\n",
        "[lint]\nfixable = []\nunfixable = ['quoted-strings']\n[lint.rules.quoted-strings]\nrequired = true\nignore = ['*.yaml']\n",
        "a: 'text'\n",
    );
}

#[test]
fn quote_retention_and_style_conflicts_are_both_named() {
    let cfg = YamlLintConfig::from_toml_str("[format]\nkeep-quotes = true\nquote-style = 'double'\n[lint.rules.quoted-strings]\nrequired = 'only-when-needed'\nquote-type = 'single'\n").unwrap();
    let warnings = conflicts(&cfg);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("format.keep-quotes wins"));
    assert!(warnings[0].contains("format.quote-style wins"));
}

#[test]
fn key_requirements_keep_alias_and_empty_keys_typed() {
    let cfg = format!("{REQUIRED}check-keys = true\n");
    formatted(
        "base: &a text\n*a : value\n: text\n",
        &cfg,
        "'base': &a 'text'\n*a : 'value'\n: 'text'\n",
    );
    formatted("text\n", &cfg, "'text'\n");
    formatted("{a}\n", &cfg, "{'a'}\n");
}

#[test]
fn required_key_quotes_respect_skipped_and_suppressed_spacing() {
    let config = format!("{REQUIRED}check-keys = true\n");
    let cfg = YamlLintConfig::from_toml_str(&config).unwrap();
    assert_eq!(
        format_str(
            "a: [one,two]\n",
            &cfg,
            Path::new("a.yaml"),
            &["colons", "commas", "braces"]
        ),
        "'a': ['one','two']\n"
    );
    assert_eq!(
        format_str(
            "[a,b]: text  # ryl disable-line rule:commas\n",
            &cfg,
            Path::new("a.yaml"),
            &[]
        ),
        "[a,b]: 'text'  # ryl disable-line rule:commas\n"
    );
    let input = "a: 'text'  # ryl disable-line rule:quoted-strings\n";
    let cfg = YamlLintConfig::from_toml_str("[lint.rules.quoted-strings]\nrequired = 'only-when-needed'\ncheck-keys = true\n").unwrap();
    assert_eq!(format_str(input, &cfg, Path::new("a.yaml"), &[]), input);
}

#[test]
fn double_quote_key_refusal_is_reported_in_previews() {
    let config =
        format!("[format]\nquote-style = 'double'\n{REQUIRED}check-keys = true\n");
    let key = "a".repeat(1023);
    let input = format!("{key}: 1\n");
    for flag in ["--check", "--diff"] {
        let (code, _, stderr, output) =
            ryl_on(Some(&config), &input, &["format", "--no-cache", flag]);
        assert_eq!(code, 1, "{stderr}");
        assert_eq!(output, input);
        assert!(
            stderr.contains("implicit key would exceed 1024 characters"),
            "{stderr}"
        );
    }
}

#[test]
fn optional_escaped_quotes_warn_about_escape_avoidance() {
    let config = "[lint.rules.quoted-strings]\nrequired = 'only-when-needed'\n";
    let cfg = YamlLintConfig::from_toml_str(config).unwrap();
    let warnings = conflicts(&cfg);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("allow-double-quotes-for-escaping = false"));
    assert!(warnings[0].contains("format.quote-style wins"));
    assert!(!warnings[0].contains("format.keep-quotes wins"));
    formatted(
        "a: \"back\\\\slash\"\n",
        &format!("{config}allow-double-quotes-for-escaping = true\n"),
        "a: \"back\\\\slash\"\n",
    );
}

#[test]
fn retention_warning_does_not_blame_permitted_quote_styles() {
    let config = "[format]\nkeep-quotes = true\n[lint.rules.quoted-strings]\nrequired = 'only-when-needed'\nallow-double-quotes-for-escaping = true\n";
    let cfg = YamlLintConfig::from_toml_str(config).unwrap();
    let warnings = conflicts(&cfg);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("format.keep-quotes wins"));
    assert!(!warnings[0].contains("format.quote-style wins"));
    let cfg =
        YamlLintConfig::from_toml_str(&format!("{config}extra-allowed = ['.*']\n"))
            .unwrap();
    assert!(conflicts(&cfg).is_empty());
}

#[test]
fn adding_quotes_avoids_escapes_in_plain_source() {
    let config = format!("[format]\nquote-style = 'double'\n{REQUIRED}");
    formatted(
        "a: say \"hi\" \\ path\n",
        &config,
        "a: 'say \"hi\" \\ path'\n",
    );
    formatted(
        "a: say \"hi\" \\ path\n  tail\n",
        &config,
        "a: 'say \"hi\" \\ path\n  tail'\n",
    );
}

#[test]
fn consistent_quotes_warn_when_the_first_style_opposes_the_formatter() {
    for (style, first) in [("single", "\"it's: x\""), ("double", "'say \"hi\": x'")] {
        for required in ["true", "false", "'only-when-needed'"] {
            let cfg = YamlLintConfig::from_toml_str(&format!("[format]\nquote-style = '{style}'\nkeep-quotes = true\n[lint.rules.quoted-strings]\nquote-type = 'consistent'\nrequired = {required}\ncheck-keys = true\nallow-quoted-quotes = true\nallow-double-quotes-for-escaping = true\n")).unwrap();
            let input = format!("- {first}\n- 'a: b'\n");
            let output = format_str(&input, &cfg, Path::new("a.yaml"), &[]);
            check_values(&input, &output).unwrap();
            assert!(
                !lint_str(&output, Path::new("a.yaml"), &cfg, Path::new("")).is_empty()
            );
            let warnings = conflicts(&cfg);
            assert_eq!(warnings.len(), 1);
            assert!(warnings[0].contains("quote-type = \"consistent\""));
            assert!(warnings[0].contains("format.quote-style wins"));
        }
    }
}
