//! All the configs of one run share limits four times those of one config.

use std::fs;
use std::path::Path;

use tempfile::{TempDir, tempdir};

use crate::common::cli::{run, ryl};

const RULES: &str = "[lint.rules]\ntrailing-spaces = 'enable'\n";

/// A project of `folders` folders, each with a file and its own config `name`.
fn project(folders: usize, name: &str, config: &str) -> TempDir {
    let dir = tempdir().unwrap();
    for index in 0..folders {
        let folder = dir.path().join(index.to_string());
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("a.yaml"), "a: b\n").unwrap();
        if !name.is_empty() {
            fs::write(folder.join(name), config).unwrap();
        }
    }
    dir
}

fn ryl_on(dir: &Path, command: &str) -> (i32, String) {
    let (code, _, stderr) = run(ryl(dir)
        .current_dir(dir)
        .env("XDG_CONFIG_HOME", dir.join("user"))
        .args([command, "--no-cache", "."]));
    (code, stderr)
}

fn assert_refused(dir: &Path, name: &str, reason: &str) {
    for command in ["check", "format"] {
        let (code, stderr) = ryl_on(dir, command);
        assert_eq!(code, 2, "{command}: {stderr}");
        assert!(stderr.contains(reason), "{command}: {stderr}");
        assert!(stderr.contains(name), "{command}: {stderr}");
    }
}

fn regexes(count: usize) -> String {
    let entry = "[[lint.per-line-ignores]]\nregex = 'x'\nrules = ['ALL']\n";
    format!("{RULES}{}", entry.repeat(count))
}

#[test]
fn configs_in_several_folders_share_one_regex_limit() {
    let dir = project(4, ".ryl.toml", &regexes(100));
    for command in ["check", "format"] {
        let (code, stderr) = ryl_on(dir.path(), command);
        assert_eq!(code, 0, "{stderr}");
    }
    let dir = project(5, ".ryl.toml", &regexes(100));
    assert_refused(
        dir.path(),
        ".ryl.toml: the configs of this run together hold",
        "500 regexes; the limit is 400",
    );
}

#[test]
fn a_config_several_folders_use_counts_once() {
    let dir = project(5, "", "");
    fs::write(dir.path().join(".ryl.toml"), regexes(100)).unwrap();
    let (code, stderr) = ryl_on(dir.path(), "check");
    assert_eq!(code, 0, "{stderr}");
}

#[test]
fn a_config_reached_by_several_spellings_of_its_folder_counts_once() {
    let dir = project(1, ".ryl.toml", &regexes(100));
    let folder = dir.path().join("0");
    let spellings = (0..5).map(|count| format!("{}a.yaml", "../0/".repeat(count)));
    let (code, _, stderr) = run(ryl(&folder)
        .current_dir(&folder)
        .args(["check", "--no-cache"])
        .args(spellings));
    assert_eq!(code, 0, "{stderr}");
}

#[cfg(unix)]
#[test]
fn a_linked_config_counts_for_each_folder() {
    let dir = project(5, "", "");
    fs::write(dir.path().join("shared.toml"), regexes(100)).unwrap();
    for index in 0..5 {
        let link = dir.path().join(index.to_string()).join(".ryl.toml");
        std::os::unix::fs::symlink("../shared.toml", link).unwrap();
    }
    assert_refused(dir.path(), ".ryl.toml", "500 regexes; the limit is 400");
}

#[cfg(unix)]
#[test]
fn a_linked_config_folder_counts_for_each_folder_holding_it() {
    let dir = project(5, "", "");
    fs::create_dir(dir.path().join("shared")).unwrap();
    fs::write(dir.path().join("shared/ryl.toml"), regexes(100)).unwrap();
    for index in 0..5 {
        let link = dir.path().join(index.to_string()).join(".config");
        std::os::unix::fs::symlink("../shared", link).unwrap();
    }
    assert_refused(dir.path(), "ryl.toml", "500 regexes; the limit is 400");
}

#[test]
fn both_configs_of_a_folder_count() {
    let dir = project(5, ".ryl.toml", RULES);
    for index in 0..5 {
        let folder = dir.path().join(index.to_string()).join(".config");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("ryl.toml"), regexes(100)).unwrap();
        fs::write(folder.join("b.yaml"), "a: b\n").unwrap();
    }
    let inputs = ["a.yaml", ".config/b.yaml"]
        .map(|file| (0..5).map(move |index| format!("{index}/{file}")));
    let (code, _, stderr) = run(ryl(dir.path())
        .current_dir(dir.path())
        .args(["check", "--no-cache"])
        .args(inputs.into_iter().flatten()));
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("500 regexes; the limit is 400"), "{stderr}");
}

#[test]
fn the_users_own_config_does_not_count_for_each_folder() {
    let dir = project(5, "", "");
    let user = dir.path().join("user/ryl");
    fs::create_dir_all(&user).unwrap();
    fs::write(user.join("ryl.toml"), regexes(100)).unwrap();
    let (code, stderr) = ryl_on(dir.path(), "check");
    assert_eq!(code, 0, "{stderr}");
}

#[test]
fn an_ignore_file_several_configs_read_counts_for_each() {
    let config = format!("exclude-from-file = '../skip'\n{RULES}");
    let dir = project(25, ".ryl.toml", &config);
    let skip = format!("{}\n", "1".repeat(1000)).repeat(70);
    fs::write(dir.path().join("skip"), skip).unwrap();
    assert_refused(
        dir.path(),
        ".ryl.toml",
        "bytes of ignore patterns, [files] patterns and path globs; \
         the limit is 1572864",
    );
}

#[test]
fn a_base_several_configs_extend_counts_for_each() {
    let dir = project(17, ".yamllint", "extends: ../base\n");
    let base = format!(
        "locale: {}\nrules: {{trailing-spaces: enable}}\n",
        "x".repeat(4_190_000)
    );
    fs::write(dir.path().join("base"), base).unwrap();
    assert_refused(
        dir.path(),
        ".yamllint",
        "bytes of settings; the limit is 67108864",
    );
}

#[test]
fn a_schema_several_configs_load_counts_for_each() {
    let config = format!(
        "{RULES}[lint.rules.schema]\nlevel = 'error'\n\
         schemas = [{{ files = ['*.yaml'], path = 'schema.json' }}]\n"
    );
    let dir = project(5, ".ryl.toml", &config);
    let schema = format!("{{\"$comment\": \"{}\"}}", "x".repeat(14_000_000));
    for index in 0..5 {
        fs::write(dir.path().join(format!("{index}/schema.json")), &schema).unwrap();
    }
    let (code, stderr) = ryl_on(dir.path(), "check");
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("bytes of schemas; the limit is 67108864"),
        "{stderr}"
    );
    let (code, stderr) = ryl_on(dir.path(), "format");
    assert_eq!(code, 0, "{stderr}");
}
