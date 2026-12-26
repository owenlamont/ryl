//! Property tests for `--diff` (`ryl::fix::diff_outcome`).
//!
//! `--diff` is a *preview* of `--fix`: it renders the safe-fix result as a unified
//! diff instead of writing it. The invariants here pin that the preview is both
//! **faithful** and **applicable**, across the safe-fix config matrix:
//!
//!  * *faithful*: a diff is emitted exactly when `--fix` would change the file, and
//!    a plain YAML file is never both diffed and parse-skipped;
//!  * *applicable*: the emitted diff, applied by an **independent** implementation
//!    (`diffy`, not the `similar` crate that produced it), reproduces the fix output
//!    byte-for-byte. This is the contract a runner like hk relies on when it applies
//!    the diff itself rather than re-invoking ryl, and it stresses the unified-diff
//!    edge cases the generator already produces (CRLF, no-final-newline, multibyte).
//!
//! The YAML generator is reused from the safe-fix suite via `#[path]`
//! (`ast`/`strategy`/`config`) and wrapped into a markdown host (`wrap`), so the
//! embedded YAML matches the flat `--fix` suite. Deterministic siblings pin
//! known-dirty / CRLF / unparsable / markdown cases so the random property cannot
//! pass vacuously.

// Shared with the safe-fix suite (which uses every item); this binary reuses only
// the generator and a few helpers, so allow the rest to be unused.
use crate::common::encoding;
use crate::property::{config, strategy, wrap};

use proptest::prelude::*;
use ryl::config::{SourceKind, YamlLintConfig};
use ryl::fix::{Rewrite, apply_safe_fixes, diff_outcome, fix_markdown_str};

use config::{safe_fix_configs, synthetic_base_dir, synthetic_path};
use strategy::arb_document;
use wrap::arb_markdown_doc;

/// Apply a unified diff with an implementation independent of the one that produced
/// it, so a round-trip proves the emitted diff is standard-compliant. Panicking here
/// is the intended failure mode: a diff ryl emits that a conforming applier cannot
/// parse or apply is a bug, and proptest shrinks the offending input.
fn apply_unified(original: &str, diff: &str) -> String {
    let patch = diffy::Patch::from_str(diff).unwrap_or_else(|err| {
        panic!("emitted diff must parse as a patch: {err}\n{diff}")
    });
    diffy::apply(original, &patch)
        .unwrap_or_else(|err| panic!("emitted diff must apply cleanly: {err}\n{diff}"))
}

fn assert_yaml_preview(input: &str) -> Result<(), TestCaseError> {
    for prepared in safe_fix_configs() {
        let cfg = &prepared.cfg;
        let fixed =
            apply_safe_fixes(input, cfg, synthetic_path(), synthetic_base_dir());
        let outcome = diff_outcome(
            input,
            cfg,
            synthetic_path(),
            synthetic_base_dir(),
            SourceKind::Yaml,
            Rewrite::Fix,
        );
        // A bare `\r` is diffed as line *content* (the `\n`-only renderer), so it
        // round-trips through `git apply`. The one residual case `similar` can't
        // render is a side that *ends* in a bare `\r`, which `--diff` skips and
        // points at `--fix`: "no diff, one skip" instead of a diff.
        if fixed != input && (input.ends_with('\r') || fixed.ends_with('\r')) {
            prop_assert!(
                outcome.diff.is_none() && !outcome.skipped.is_empty(),
                "a trailing-bare-CR change must be skipped, not diffed, under '{}'; input {:?}",
                prepared.name,
                input
            );
            continue;
        }
        prop_assert_eq!(
            outcome.diff.is_some(),
            fixed != input,
            "a diff must be emitted exactly when the fix changes the file under '{}'; input {:?}",
            prepared.name,
            input
        );
        if let Some(diff) = &outcome.diff {
            prop_assert!(
                outcome.skipped.iter().all(|skip| {
                    skip.rule.is_some()
                        || skip.message
                            == "cannot fix this file safely: block scalar value may change"
                }),
                "a diffed YAML file may only report its scalar refusal under '{}'; input {:?}",
                prepared.name,
                input
            );
            let applied = apply_unified(input, diff);
            prop_assert_eq!(
                applied.as_str(),
                fixed.as_str(),
                "applying the emitted diff must reproduce the fix output under '{}'; input {:?}; diff {:?}",
                prepared.name,
                input,
                diff
            );
        }
    }
    Ok(())
}

fn assert_markdown_preview(input: &str) -> Result<(), TestCaseError> {
    for prepared in safe_fix_configs() {
        let cfg = &prepared.cfg;
        let fixed = fix_markdown_str(
            input,
            synthetic_path(),
            cfg,
            synthetic_base_dir(),
            Rewrite::Fix,
        );
        let outcome = diff_outcome(
            input,
            cfg,
            synthetic_path(),
            synthetic_base_dir(),
            SourceKind::Markdown,
            Rewrite::Fix,
        );
        prop_assert_eq!(
            outcome.diff.is_some(),
            fixed.is_some(),
            "a host-level diff must be emitted exactly when the markdown fix changes the file under '{}'; input {:?}",
            prepared.name,
            input
        );
        if let (Some(diff), Some(fixed)) = (&outcome.diff, &fixed) {
            let applied = apply_unified(input, diff);
            prop_assert_eq!(
                applied.as_str(),
                fixed.as_str(),
                "applying the emitted markdown diff must reproduce the fix output under '{}'; input {:?}; diff {:?}",
                prepared.name,
                input,
                diff
            );
        }
    }
    Ok(())
}

fn yaml_produces_a_diff(input: &str) -> bool {
    safe_fix_configs().iter().any(|prepared| {
        diff_outcome(
            input,
            &prepared.cfg,
            synthetic_path(),
            synthetic_base_dir(),
            SourceKind::Yaml,
            Rewrite::Fix,
        )
        .diff
        .is_some()
    })
}

fn arb_encoded_preview()
-> impl Strategy<Value = ((String, SourceKind), usize, bool, bool)> {
    (
        prop_oneof![
            arb_document().prop_map(|document| (document.render(), SourceKind::Yaml)),
            arb_markdown_doc()
                .prop_map(|document| (document.render(), SourceKind::Markdown)),
        ],
        prop::sample::select(vec![1usize, 2, 4]),
        any::<bool>(),
        any::<bool>(),
    )
}

#[test]
fn encoded_preview_generator_seed_fits_default_stack() {
    let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig {
        rng_seed: proptest::test_runner::RngSeed::Fixed(8),
        failure_persistence: None,
        ..ProptestConfig::default()
    });
    runner.run(&arb_encoded_preview(), |_| Ok(())).unwrap();
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: crate::property::failure_persistence!("property_diff"),
        ..ProptestConfig::default()
    })]

    #[test]
    fn absolute_diff_paths_beneath_cwd_have_relative_headers(
        filename in "[a-z][a-z 0-9]{0,10}\\.yaml[. ]{0,3}",
        spelling in 0u8..4,
    ) {
        let cwd = std::env::current_dir().unwrap();
        let path = cwd.join("sub").join("..").join(&filename);
        let plain = path.display().to_string();
        let path = if cfg!(windows) && spelling > 0 {
            let plain = plain.strip_prefix(r"\\?\").unwrap_or(&plain);
            if spelling == 3 {
                format!("{}:sub/../{filename}", &plain[..1])
            } else if spelling == 1 {
                format!(r"\\?\{plain}")
            } else {
                format!("//?/{}", plain.replace('\\', "/"))
            }
        } else {
            plain
        };
        let cfg = YamlLintConfig::from_yaml_str("rules: {trailing-spaces: enable}").unwrap();
        for rewrite in [Rewrite::Fix, Rewrite::Format] {
            let outcome = diff_outcome(
                "key: value  \n", &cfg, std::path::Path::new(&path), &cwd,
                SourceKind::Yaml, rewrite,
            );
            let diff = outcome.diff.unwrap();
            prop_assert!(diff.starts_with(&format!("--- {filename}\n+++ {filename}\n")), "{path}: {diff}");
            prop_assert_eq!(apply_unified("key: value  \n", &diff), "key: value\n");
        }
    }

    #[test]
    fn encoded_previews_match_plain_previews(
        (input, width, little, bom) in arb_encoded_preview(),
    ) {
        let (input, kind) = input;
        let bytes = encoding::encoded(&input, width, little, bom);
        let decoded = ryl::decoder::decode_bytes_lossless(&bytes).unwrap();
        for prepared in safe_fix_configs() {
            let plain = diff_outcome(
                &input, &prepared.cfg, synthetic_path(), synthetic_base_dir(),
                kind, Rewrite::Fix,
            );
            let outcome = ryl::fix::decoded_diff_outcome(
                &decoded, &prepared.cfg, synthetic_path(), synthetic_base_dir(),
                kind, Rewrite::Fix,
            );
            prop_assert_eq!(outcome.changed, plain.changed, "{}", prepared.name);
            if !decoded.is_plain_utf8() {
                prop_assert!(outcome.diff.is_none());
            } else {
                prop_assert_eq!(outcome.diff, plain.diff);
            }
        }
    }

    #[test]
    fn yaml_diff_is_a_faithful_applicable_preview(document in arb_document()) {
        assert_yaml_preview(&document.render())?;
    }

    /// A leading `# ryl disable` mutes every rule, so the fix is a byte-for-byte
    /// no-op and `--diff` must emit nothing (mirrors property_safe_fix's strongest
    /// disable invariant).
    #[test]
    fn leading_disable_yields_no_diff(document in arb_document()) {
        let input = format!("# ryl disable\n{}", document.render());
        for prepared in safe_fix_configs() {
            let outcome = diff_outcome(
                &input,
                &prepared.cfg,
                synthetic_path(),
                synthetic_base_dir(),
                SourceKind::Yaml, Rewrite::Fix
            );
            prop_assert!(
                outcome.diff.is_none(),
                "leading `# ryl disable` must produce no diff under '{}'; input {:?}",
                prepared.name,
                input
            );
        }
    }

    #[test]
    fn markdown_diff_is_a_faithful_applicable_preview(document in arb_markdown_doc()) {
        assert_markdown_preview(&document.render())?;
    }
}

fn arb_refusal_prone_document() -> impl Strategy<Value = String> {
    let part = prop::sample::select(vec![
        "k:   1\n",
        "k: 1\n\n\n\n",
        "q: 'x\n  y'\n",
        "f: [1,\n  2]\n",
        "f: {a: 1,  b: [x,y]}\n",
        "a:\n -\tx\n",
        "a:\n    -\tx\n",
        "b: |\n  \tx\n",
        "b: |+\n  y\n\n",
        "b: |\n\n  y\n",
        "l:\n-   # c\n  k: 1\n",
        "l:\n -  k: 1\n    m: 2\n",
        "- '-a': 1  # c\n",
        "|\nx\n\t\n",
        "# ryl format-ignore\n",
        "---\n",
    ]);
    (prop::collection::vec(part, 1..6), any::<bool>()).prop_map(|(parts, ended)| {
        let text = parts.concat();
        text[..text.len() - usize::from(!ended)].to_owned()
    })
}

/// Fences of each document in turn, the first repeated last, the second one's first line
/// dedented where `ragged`.
fn fenced(documents: &[String; 2], ragged: bool) -> String {
    let fence = |document: &String, ragged: bool| {
        let body = document.replace('\n', "\n ");
        let lead = if ragged { "" } else { " " };
        format!(
            " ~~~yaml\n{lead}{}\n ~~~\n\n",
            body.trim_end_matches(' ').trim_end()
        )
    };
    let [first, second] = documents;
    [
        fence(first, false),
        fence(second, ragged),
        fence(first, false),
    ]
    .concat()
}

/// A format preview names what the write names, each tab at a tab of the input.
fn assert_format_notices(
    input: &str,
    cfg: &YamlLintConfig,
    kind: SourceKind,
) -> Result<(), TestCaseError> {
    let (path, base) = (synthetic_path(), synthetic_base_dir());
    let (_, written) =
        ryl::fix::rewrite_str(input, cfg, path, base, kind, Rewrite::Format);
    let outcome = diff_outcome(input, cfg, path, base, kind, Rewrite::Format);
    let previewed: Vec<_> = outcome
        .problems
        .iter()
        .chain(&outcome.skipped)
        .filter(|problem| problem.rule != Some("unformatted"))
        .collect();
    let named = |problem: &ryl::LintProblem| (problem.rule, problem.message.clone());
    let mut expected: Vec<_> = written.iter().map(named).collect();
    let mut actual: Vec<_> = previewed.iter().map(|problem| named(problem)).collect();
    expected.sort();
    actual.sort();
    prop_assert_eq!(actual, expected, "{:?}", input);
    for problem in previewed {
        let line = input.split('\n').nth(problem.line - 1);
        prop_assert!(line.is_some(), "{:?}: {:?}", problem, input);
        if problem.message.ends_with("a tab indents this line") {
            let found = line.and_then(|line| line.chars().nth(problem.column - 1));
            prop_assert_eq!(found, Some('\t'), "{:?}: {:?}", problem, input);
        }
        if problem.message.ends_with("a comment follows the `-`") {
            let entry = line.and_then(|line| line.get(problem.column - 1..));
            let entry = entry.is_some_and(|entry| entry.starts_with("- "));
            prop_assert!(entry, "{:?}: {:?}", problem, input);
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: crate::property::failure_persistence!("property_diff"),
        ..ProptestConfig::default()
    })]

    #[test]
    fn a_format_preview_reports_what_the_write_reports(
        first in arb_refusal_prone_document(),
        second in arb_refusal_prone_document(),
        ragged in any::<bool>(),
        config in crate::property::settings::arb_format_config(),
    ) {
        let cfg = YamlLintConfig::from_toml_str(&config).unwrap();
        assert_format_notices(&first, &cfg, SourceKind::Yaml)?;
        let host = fenced(&[first, second], ragged);
        assert_format_notices(&host, &cfg, SourceKind::Markdown)?;
    }
}

#[test]
fn known_dirty_yaml_diff_round_trips() {
    // commas (space before `,`) and trailing-spaces both fire, so the "diff present"
    // branch is exercised on a concrete input; the random property cannot pass
    // vacuously if the generator drifts.
    let input = "items: [a ,b]  \n";
    assert!(
        yaml_produces_a_diff(input),
        "known-dirty input must produce a diff under at least one config"
    );
    assert_yaml_preview(input).expect("known-dirty YAML invariants hold");
}

#[test]
fn crlf_without_final_newline_diff_round_trips() {
    // CRLF + space-before-comma + no final newline: new-lines (enabled in the matrix)
    // rewrites CRLF->LF across the whole file, so the diff is a multi-line transform,
    // the case most likely to expose a malformed/inapplicable unified diff.
    let input = "a: [1 ,2]\r\nb: [3 ,4]";
    assert!(
        yaml_produces_a_diff(input),
        "CRLF dirty input must produce a diff"
    );
    assert_yaml_preview(input).expect("CRLF/no-final-newline invariants hold");
}

#[test]
fn unparsable_yaml_is_skipped_not_diffed() {
    let input = "[1, 2\n[3, 4\n";
    for prepared in safe_fix_configs() {
        let outcome = diff_outcome(
            input,
            &prepared.cfg,
            synthetic_path(),
            synthetic_base_dir(),
            SourceKind::Yaml,
            Rewrite::Fix,
        );
        assert!(
            outcome.diff.is_none(),
            "an unparsable file must not be diffed under '{}'",
            prepared.name
        );
        assert!(
            !outcome.skipped.is_empty(),
            "an unparsable file must be reported as skipped under '{}'",
            prepared.name
        );
    }
}

#[test]
fn crlf_preserving_config_diff_round_trips_via_diffy() {
    // Every config in the safe-fix matrix enables `new-lines` (CRLF->LF), so the
    // property matrix never feeds diffy a CRLF-*preserved* diff (CR on both sides). A
    // trailing-spaces-only config keeps CRLF, exercising the unified-diff shape with
    // embedded CR bytes that the hk / `git apply` consumer relies on for Windows files.
    let cfg = YamlLintConfig::from_yaml_str("rules:\n  trailing-spaces: enable\n")
        .expect("config parses");
    let input = "a:   1  \r\nb: 2  \r\nc: 3\r\n";
    let fixed = apply_safe_fixes(input, &cfg, synthetic_path(), synthetic_base_dir());
    assert_ne!(fixed, input, "trailing spaces must be removed");
    assert!(
        fixed.contains("\r\n"),
        "CRLF must be preserved (no new-lines rule)"
    );
    let outcome = diff_outcome(
        input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        SourceKind::Yaml,
        Rewrite::Fix,
    );
    let diff = outcome
        .diff
        .expect("a CRLF file with trailing spaces must diff");
    assert_eq!(
        apply_unified(input, &diff),
        fixed,
        "diffy must round-trip a CRLF-preserved diff: {diff:?}"
    );
}

#[test]
fn bare_cr_as_content_diff_round_trips_via_diffy() {
    // A bare `\r` (not CRLF) mid-content is diffed as line *content* (the `\n`-only
    // renderer), so the emitted hunk lines stay `\n`-terminated and apply cleanly,
    // the contract `git apply -p0` relies on. trailing-spaces is CR-aware, so it
    // strips the run before the `\r` and before the `\n`; the file ends in `\n`, so
    // it is not the residual trailing-`\r` skip case.
    let cfg = YamlLintConfig::from_yaml_str("rules:\n  trailing-spaces: enable\n")
        .expect("config parses");
    let input = "a: 1  \rb: 2  \nc: 3\n";
    let fixed = apply_safe_fixes(input, &cfg, synthetic_path(), synthetic_base_dir());
    assert_eq!(
        fixed, "a: 1\rb: 2\nc: 3\n",
        "trailing spaces stripped, CR kept"
    );
    let outcome = diff_outcome(
        input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        SourceKind::Yaml,
        Rewrite::Fix,
    );
    let diff = outcome
        .diff
        .expect("a bare-CR-content change must still diff");
    assert_eq!(
        apply_unified(input, &diff),
        fixed,
        "diffy must round-trip a bare-CR-content diff: {diff:?}"
    );
}

#[test]
fn trailing_bare_cr_change_is_skipped_not_diffed() {
    // `similar` counts a trailing `\r` as a line terminator, so a side that *ends* in
    // a bare `\r` can't be rendered as an applicable hunk; `--diff` skips it (use
    // `--fix`) rather than emit a corrupt patch.
    let cfg = YamlLintConfig::from_yaml_str("rules:\n  trailing-spaces: enable\n")
        .expect("config parses");
    let input = "a: 1  \rb: 2  \r";
    let fixed = apply_safe_fixes(input, &cfg, synthetic_path(), synthetic_base_dir());
    assert_ne!(fixed, input, "trailing spaces must be removed");
    assert!(fixed.ends_with('\r'), "fixed still ends in a bare CR");
    let outcome = diff_outcome(
        input,
        &cfg,
        synthetic_path(),
        synthetic_base_dir(),
        SourceKind::Yaml,
        Rewrite::Fix,
    );
    assert!(
        outcome.diff.is_none() && !outcome.skipped.is_empty(),
        "a trailing-bare-CR change must be skipped, not diffed"
    );
}

#[test]
fn known_dirty_markdown_diff_round_trips() {
    // A fenced block with a space before `,` is fixed at the host level, exercising
    // the markdown branch's "diff present" path deterministically.
    let input = "# Title\n\n```yaml\nitems: [a ,b]\n```\n";
    let cfg = &safe_fix_configs()[0].cfg;
    let outcome = diff_outcome(
        input,
        cfg,
        synthetic_path(),
        synthetic_base_dir(),
        SourceKind::Markdown,
        Rewrite::Fix,
    );
    assert!(
        outcome.diff.is_some(),
        "known-dirty markdown must produce a host-level diff"
    );
    assert_markdown_preview(input).expect("known-dirty markdown invariants hold");
}

#[test]
fn markdown_diff_skips_a_bare_cr_host() {
    // `pulldown-cmark` doesn't honour CommonMark's bare-`\r` line ending, so it can't
    // locate fences in a markdown host that uses bare `\r`; `--diff` skips the whole
    // file with a notice instead of silently extracting nothing.
    let input = "```yaml\ritems: [a ,b]\r```\r";
    let cfg = &safe_fix_configs()[0].cfg;
    assert!(
        fix_markdown_str(
            input,
            synthetic_path(),
            cfg,
            synthetic_base_dir(),
            Rewrite::Fix
        )
        .is_none(),
        "a bare-CR markdown host must not be fixed"
    );
    let outcome = diff_outcome(
        input,
        cfg,
        synthetic_path(),
        synthetic_base_dir(),
        SourceKind::Markdown,
        Rewrite::Fix,
    );
    assert!(
        outcome.diff.is_none() && !outcome.skipped.is_empty(),
        "a bare-CR markdown host must be skipped, not diffed"
    );
}
