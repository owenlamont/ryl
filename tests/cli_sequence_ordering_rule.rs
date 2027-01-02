use std::fs;

use tempfile::tempdir;

use crate::common;
use common::cli::{command_output, run, run_with_stdin, ryl, ryl_on};

const WORDS: &str = "[[lint.rules.sequence-ordering.orders]]\npath = '$.words'\n";
const UNSORTED: &str = "words:\n  - b\n  - a\n";
const SORTED: &str = "words:\n  - a\n  - b\n";
const REASON: &str = "not sorted automatically: flow sequences are not sorted";
const NEEDS_ORDERS: &str = "sequence-ordering needs at least one `orders` entry";

#[test]
fn check_fix_and_diff_agree() {
    let (code, stdout, stderr, _) = ryl_on(Some(WORDS), UNSORTED, &["check"]);
    let out = command_output(&stdout, &stderr);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("3:3") && out.contains("sequence-ordering"),
        "{out}"
    );

    let (code, stdout, _, _) = ryl_on(Some(WORDS), UNSORTED, &["check", "--diff"]);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("+  - a\n   - b\n"), "{stdout}");

    let (code, _, stderr, fixed) = ryl_on(Some(WORDS), UNSORTED, &["check", "--fix"]);
    assert_eq!((code, fixed.as_str()), (0, SORTED), "{stderr}");
}

#[test]
fn the_reason_shows_beside_a_clean_key_ordering() {
    let config = format!("[lint.rules.key-ordering]\n{WORDS}");
    for (args, input) in [
        (&["check"][..], "words: [b, a]\n"),
        (&["check", "--fix"], "words: [b, a]\n"),
        (&["check", "--markdown"], "```yaml\nwords: [b, a]\n```\n"),
        (
            &["check", "--markdown", "--fix"],
            "```yaml\nwords: [b, a]\n```\n",
        ),
    ] {
        let (code, stdout, stderr, after) = ryl_on(Some(&config), input, args);
        let out = command_output(&stdout, &stderr);
        assert_eq!(code, 1, "{args:?}: {out}");
        assert!(out.contains(REASON), "{args:?}: {out}");
        assert_eq!(after, input, "{args:?}");
    }
}

#[test]
fn a_sequence_above_an_error_that_fix_repairs_gets_no_refusal() {
    let input = "words:\n- b\n- a\no:\n  k: [c,\nd]\n";
    let (code, stdout, stderr, _) = ryl_on(Some(WORDS), input, &["check"]);
    let out = command_output(&stdout, &stderr);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("3:1") && out.contains("6:1"), "{out}");
    assert!(!out.contains("not sorted automatically"), "{out}");
    let (code, stdout, stderr, after) = ryl_on(Some(WORDS), input, &["check", "--fix"]);
    assert_eq!(code, 0, "{}", command_output(&stdout, &stderr));
    assert!(after.starts_with("words:\n  - a\n  - b\n"), "{after}");
}

#[test]
fn a_tab_that_indents_an_entry_is_a_syntax_error_not_a_failed_sort() {
    let input = "words:\n- b\n- a\no:\n- |\n    a\n  \t\n- |\n  \t\n  \t";
    let (code, stdout, stderr, after) = ryl_on(Some(WORDS), input, &["check", "--fix"]);
    let out = command_output(&stdout, &stderr);
    assert_eq!((code, after.as_str()), (1, input), "{out}");
    assert!(out.contains("7:3") && out.contains("syntax error"), "{out}");
    assert!(!out.contains("failed verification"), "{out}");
}

#[test]
fn sorts_embedded_markdown_yaml() {
    let input = "> ```yaml\n> words:\n>   - b\n>   - a\n> ```\n";
    let (code, _, stderr, fixed) =
        ryl_on(Some(WORDS), input, &["check", "--fix", "--markdown"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(fixed, "> ```yaml\n> words:\n>   - a\n>   - b\n> ```\n");
}

#[test]
fn format_never_sorts() {
    let (code, _, stderr, after) = ryl_on(Some(WORDS), UNSORTED, &["format"]);
    assert_eq!((code, after.as_str()), (0, UNSORTED), "{stderr}");
}

#[test]
fn unfixable_and_suppressed_sequences_stay_as_written() {
    let unfixable = format!("[lint]\nunfixable = ['sequence-ordering']\n{WORDS}");
    let (code, _, stderr, after) =
        ryl_on(Some(&unfixable), UNSORTED, &["check", "--fix"]);
    assert_eq!((code, after.as_str()), (1, UNSORTED), "{stderr}");

    let ignored = format!(
        "{WORDS}[[lint.per-line-ignores]]\nregex = '- a'\nrules = ['sequence-ordering']\n"
    );
    let (code, _, stderr, after) =
        ryl_on(Some(&ignored), UNSORTED, &["check", "--fix"]);
    assert_eq!((code, after.as_str()), (0, UNSORTED), "{stderr}");
}

#[test]
fn files_limits_an_order_and_its_absence_reaches_stdin() {
    let scoped = WORDS.replace("path", "files = ['a.yaml']\npath");
    let other = WORDS.replace("path", "files = ['b.yaml']\npath");
    assert_eq!(ryl_on(Some(&scoped), UNSORTED, &["check"]).0, 1);
    assert_eq!(ryl_on(Some(&other), UNSORTED, &["check"]).0, 0);

    for (config, name, expected) in [
        (WORDS, None, 1),
        (&scoped, None, 0),
        (&scoped, Some("a.yaml"), 1),
    ] {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join(".ryl.toml"), config).unwrap();
        let mut cmd = ryl(dir.path());
        cmd.current_dir(dir.path()).arg("check");
        cmd.args(name.map(|name| format!("--stdin-filename={name}")));
        let (code, stdout, stderr) = run_with_stdin(cmd.arg("-"), UNSORTED.as_bytes());
        assert_eq!(code, expected, "{config} {name:?}: {stdout}{stderr}");
    }
}

#[test]
fn naming_the_rule_without_orders_is_a_config_error() {
    for config in [
        "[lint.rules]\nsequence-ordering = true\n",
        "[lint.rules]\nsequence-ordering = 'enable'\n",
        "[lint.rules]\nALL = 'enable'\nsequence-ordering = 'enable'\n",
        "[lint.rules.sequence-ordering]\nlevel = 'warning'\n",
        "[lint.rules.sequence-ordering]\norders = []\n",
    ] {
        let (code, _, stderr, _) = ryl_on(Some(config), UNSORTED, &["check"]);
        assert_eq!(code, 2, "{config}: {stderr}");
        assert!(stderr.contains(NEEDS_ORDERS), "{config}: {stderr}");
    }
    let truthy = Some("[lint.rules.truthy]\n");
    for enable in ["sequence-ordering", "ALL,sequence-ordering"] {
        let args = ["check", "--enable", enable];
        let (code, _, stderr, _) = ryl_on(truthy, UNSORTED, &args);
        assert_eq!(code, 2, "{enable}: {stderr}");
        assert!(stderr.contains(NEEDS_ORDERS), "{enable}: {stderr}");
    }
}

#[test]
fn all_skips_the_rule_until_orders_exist() {
    let report = |config: &str, args: &[&str]| {
        let (code, stdout, stderr, _) = ryl_on(Some(config), UNSORTED, args);
        assert_eq!(code, 1, "{config}: {stdout}{stderr}");
        command_output(&stdout, &stderr).contains("sequence-ordering")
    };
    let all = "[lint.rules]\nALL = 'enable'\n";
    let enable_all = ["check", "--enable", "ALL"];
    assert!(!report(all, &["check"]));
    assert!(!report("[lint.rules.truthy]\n", &enable_all));
    assert!(report(&format!("{all}{WORDS}"), &["check"]));
    assert!(report(WORDS, &enable_all));
}

#[test]
fn invalid_orders_entries_are_rejected() {
    for (entry, expected) in [
        ("files = []\npath = '$'", "empty `files`"),
        ("files = ['a[']\npath = '$'", "invalid `files` glob 'a['"),
        ("path = '$..a'", "descendant segments"),
        ("by = 'id'", "missing field `path`"),
        ("path = '$'\nkeys = ['a']", "unknown field `keys`"),
    ] {
        let config = format!("[[lint.rules.sequence-ordering.orders]]\n{entry}\n");
        let (code, _, stderr, _) = ryl_on(Some(&config), UNSORTED, &["check"]);
        assert_eq!(code, 2, "{entry}: {stderr}");
        assert!(stderr.contains(expected), "{entry}: {stderr}");
    }
}

#[test]
fn yaml_configs_reject_the_rule() {
    let dir = tempdir().unwrap();
    let config = dir.path().join("c.yaml");
    fs::write(&config, "rules:\n  sequence-ordering: enable\n").unwrap();
    let (code, _, stderr) = run(ryl(dir.path())
        .args(["check", "-c"])
        .arg(&config)
        .arg(dir.path()));
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("sequence-ordering"), "{stderr}");
}
