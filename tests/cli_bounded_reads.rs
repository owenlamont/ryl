//! Files ryl reads on a project's behalf are regular files of a limited size.

use std::fs;
use std::path::Path;

use tempfile::{TempDir, tempdir};

use crate::common::cli::{run, ryl};

const RULES: &str = "rules: {trailing-spaces: enable}\n";

fn project() -> TempDir {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("a.yaml"), "a: b\n").unwrap();
    dir
}

fn check(dir: &Path, args: &[&str]) -> (i32, String) {
    let (code, _, stderr) = run(ryl(dir)
        .current_dir(dir)
        .args(["check", "--no-cache"])
        .args(args)
        .arg("."));
    (code, stderr)
}

fn assert_refused((code, stderr): (i32, String), reason: &str) {
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains(reason), "{stderr}");
}

#[test]
fn a_config_over_the_size_limit_is_refused() {
    let dir = project();
    let config = format!("{RULES}# {}\n", "x".repeat(4 * 1024 * 1024));
    fs::write(dir.path().join(".yamllint"), config).unwrap();
    assert_refused(check(dir.path(), &[]), "byte limit");
}

#[test]
fn ignore_files_share_one_size_limit() {
    let dir = project();
    fs::write(dir.path().join("skip"), "#\n".repeat(600_000)).unwrap();
    let config = |copies: usize| {
        let files = vec!["skip"; copies].join(", ");
        fs::write(
            dir.path().join(".yamllint"),
            format!("ignore-from-file: [{files}]\n{RULES}"),
        )
        .unwrap();
        check(dir.path(), &[])
    };
    let (code, stderr) = config(1);
    assert_eq!(code, 0, "{stderr}");
    assert_refused(config(4), "ignore-from-file files total more than");
}

#[test]
fn ignore_patterns_too_large_to_compile_are_refused() {
    let dir = project();
    let pattern = "?".repeat(390_000);
    fs::write(
        dir.path().join(".yamllint"),
        format!("ignore: ['{pattern}']\n{RULES}"),
    )
    .unwrap();
    assert_refused(
        check(dir.path(), &[]),
        "invalid config: the ignore patterns do not compile",
    );
}

#[test]
fn a_path_glob_is_accepted_up_to_its_size_limit() {
    let dir = project();
    let check_glob = |glob: &str| {
        let config = format!(
            "[lint.rules]\ntrailing-spaces = 'enable'\n\
             [lint.per-file-ignores]\n'!{glob}' = ['trailing-spaces']\n\
             [[lint.per-line-ignores]]\npath = '{glob}'\nrules = ['trailing-spaces']\n"
        );
        fs::write(dir.path().join(".ryl.toml"), config).unwrap();
        check(dir.path(), &[])
    };
    for part in ["*a", "/**/"] {
        let (code, stderr) = check_glob(&part.repeat(16 * 1024 / part.len()));
        assert_eq!(code, 0, "{part}: {stderr}");
    }
    assert_refused(check_glob(&"?".repeat(16 * 1024 + 1)), "byte limit");
}

#[test]
fn file_kind_patterns_too_large_to_compile_are_refused() {
    let dir = project();
    let pattern = "?".repeat(390_000);
    for kind in ["yaml", "markdown"] {
        let config = format!(
            "[files]\n{kind} = ['{pattern}']\n[lint.rules]\ntrailing-spaces = 'enable'\n"
        );
        fs::write(dir.path().join(".ryl.toml"), config).unwrap();
        assert_refused(
            check(dir.path(), &[]),
            "invalid config: the file patterns do not compile",
        );
    }
}

#[test]
fn every_kind_of_pattern_counts_towards_one_text_limit() {
    const PART: usize = 72_000;
    let dir = project();
    let config_without = |skipped: Option<usize>| {
        let size = |part: usize| if skipped == Some(part) { 6 } else { PART };
        let text = |part: usize| "a".repeat(size(part));
        let ignore_file =
            |part: usize| format!("{}  \n{}\n", "# note\n".repeat(50_000), text(part));
        fs::write(dir.path().join("all"), ignore_file(0)).unwrap();
        fs::write(dir.path().join("rule"), ignore_file(1)).unwrap();
        let globs: String = ["b", "c", "d", "e", "f", "g"]
            .map(|name| format!("'{}' = ['ALL']\n", name.repeat(size(2) / 6)))
            .concat();
        let config = format!(
            "exclude-from-file = 'all'\n\
             [files]\nyaml = ['*.yaml', '{}']\nmarkdown = ['{}']\n\
             [lint.rules.comments]\nignore = ['{}']\n\
             [lint.rules.anchors]\nignore-from-file = 'rule'\n\
             [lint.per-file-ignores]\n{globs}",
            text(3),
            text(4),
            text(5),
        );
        fs::write(dir.path().join(".ryl.toml"), config).unwrap();
        check(dir.path(), &[])
    };
    assert_refused(
        config_without(None),
        "432006 bytes of ignore patterns, [files] patterns and path globs; \
         the limit is 393216",
    );
    for part in 0..6 {
        let (code, stderr) = config_without(Some(part));
        assert_eq!(code, 0, "without part {part}: {stderr}");
    }
}

#[test]
fn ignore_patterns_are_accepted_up_to_the_text_limit() {
    let dir = project();
    let check_size = |size: usize| {
        let rule = |name: &str, bytes: usize| {
            format!("  {name}: {{ignore: ['{}']}}\n", "a".repeat(bytes))
        };
        // Windows refuses one list this long, and each rule compiles its own.
        let config = format!(
            "yaml-files: ['*.yaml']\nrules:\n{}{}{}{}",
            rule("braces", 100_000),
            rule("brackets", 100_000),
            rule("colons", 100_000),
            rule("commas", size - 300_000 - "*.yaml".len()),
        );
        fs::write(dir.path().join(".yamllint"), config).unwrap();
        check(dir.path(), &[])
    };
    let (code, stderr) = check_size(384 * 1024);
    assert_eq!(code, 0, "{stderr}");
    assert_refused(check_size(384 * 1024 + 1), "393217 bytes of");
}

#[test]
fn ignore_and_file_kind_patterns_share_one_count_limit() {
    let dir = project();
    let check_count = |rule_patterns: usize| {
        fs::write(dir.path().join("all"), "a\n#\n".repeat(20_000)).unwrap();
        let list = |count: usize| vec!["'a'"; count].join(", ");
        let config = format!(
            "exclude-from-file = 'all'\n\
             [files]\nyaml = ['*.yaml', {}]\nmarkdown = [{}]\n\
             [lint.rules.comments]\nignore = [{}]\n",
            list(9_999),
            list(10_000),
            list(rule_patterns),
        );
        fs::write(dir.path().join(".ryl.toml"), config).unwrap();
        check(dir.path(), &[])
    };
    let (code, stderr) = check_count(10_000);
    assert_eq!(code, 0, "{stderr}");
    assert_refused(
        check_count(10_001),
        "50001 ignore and [files] patterns; the limit is 50000",
    );
}

#[test]
fn a_regex_is_accepted_up_to_its_compiled_size_limit() {
    let dir = project();
    let check_regex = |regex: &str| {
        let config = format!("[lint.rules.key-ordering]\nignored-keys = ['{regex}']\n");
        fs::write(dir.path().join(".ryl.toml"), config).unwrap();
        check(dir.path(), &[])
    };
    let (code, stderr) = check_regex(r"\w{10}");
    assert_eq!(code, 0, "{stderr}");
    let reason = "exceeds size limit of 1048576 bytes";
    assert_refused(check_regex(r"\w{60}"), reason);
    assert_refused(check_regex(r"{\w{60}"), reason);
}

#[test]
fn regexes_in_every_option_share_one_count_limit() {
    let dir = project();
    let check_count = |protected: usize| {
        let list = |count: usize| vec!["'x'"; count].join(", ");
        let config = format!(
            "[lint.rules.key-ordering]\nignored-keys = [{ten}]\n\
             [lint.rules.quoted-strings]\nrequired = 'only-when-needed'\n\
             extra-required = [{ten}]\nextra-required-flow = [{ten}]\n\
             extra-allowed = [{ten}]\n\
             {per_line}\
             [[format.prose]]\nfiles = ['*.yaml']\npath = '$.a'\nbreak-before = ['&&']\n\
             protected-patterns = [{protected}]\n",
            ten = list(10),
            per_line =
                "[[lint.per-line-ignores]]\nregex = 'x'\nrules = ['ALL']\n".repeat(10),
            protected = list(protected),
        );
        fs::write(dir.path().join(".ryl.toml"), config).unwrap();
        check(dir.path(), &[])
    };
    let (code, stderr) = check_count(50);
    assert_eq!(code, 0, "{stderr}");
    assert_refused(check_count(51), "101 regexes; the limit is 100");
}

#[test]
fn extended_configs_share_one_regex_count_limit() {
    let dir = project();
    let write = |name: &str, head: &str, rule: &str, count: usize| {
        let patterns = vec!["x"; count].join(", ");
        let config = format!("{head}rules: {{{rule}: [{patterns}]}}}}\n");
        fs::write(dir.path().join(name), config).unwrap();
    };
    write("base", "", "key-ordering: {ignored-keys", 60);
    let extra = "quoted-strings: {required: only-when-needed, extra-allowed";
    write(".yamllint", "extends: base\n", extra, 40);
    let (code, stderr) = check(dir.path(), &[]);
    assert_eq!(code, 0, "{stderr}");
    write(".yamllint", "extends: base\n", extra, 41);
    assert_refused(check(dir.path(), &[]), "101 regexes; the limit is 100");
    write(".yamllint", "", extra, 101);
    assert_refused(check(dir.path(), &[]), "101 regexes; the limit is 100");
}

#[test]
fn path_globs_share_one_count_limit() {
    let dir = project();
    fs::write(dir.path().join("schema.json"), "{}").unwrap();
    let files = |count: usize| vec!["'a'"; count].join(", ");
    let config = |schema_files: usize| {
        let per_file: String =
            (0..1000).map(|n| format!("'{n}' = ['ALL']\n")).collect();
        let config = format!(
            "[lint.rules]\ntrailing-spaces = 'enable'\n\
             [[lint.rules.key-ordering.orders]]\npath = '$'\nkeys = ['a']\nfiles = [{}]\n\
             [[lint.rules.sequence-ordering.orders]]\npath = '$'\nfiles = [{}]\n\
             [[lint.rules.schema.schemas]]\npath = 'schema.json'\nfiles = [{}]\n\
             [[format.prose]]\npath = '$'\nbreak-before = ['x']\nfiles = [{}]\n\
             [lint.per-file-ignores]\n{per_file}\
             [[lint.per-line-ignores]]\npath = 'a'\nrules = ['ALL']\n\
             [[lint.per-line-ignores]]\nregex = 'a'\nrules = ['ALL']\n",
            files(1000),
            files(1000),
            files(schema_files),
            files(1000),
        );
        fs::write(dir.path().join(".ryl.toml"), config).unwrap();
        check(dir.path(), &[])
    };
    let (code, stderr) = config(999);
    assert_eq!(code, 0, "{stderr}");
    assert_refused(
        config(1000),
        "invalid config: 5001 path globs; the limit is 5000",
    );
}

#[cfg(unix)]
mod devices {
    use std::os::unix::fs::symlink;
    use std::process::{Command, Stdio};

    use super::*;
    use crate::common::cli::{make_pipe, run_with_deadline};

    const REASON: &str = "not a regular file";

    #[test]
    fn are_refused_as_project_configs() {
        for name in [".yamllint", ".ryl.toml"] {
            let dir = project();
            symlink("/dev/zero", dir.path().join(name)).unwrap();
            assert_refused(check(dir.path(), &[]), REASON);
        }
    }

    #[test]
    fn are_refused_as_files_a_config_names() {
        for setting in ["extends: other", "ignore-from-file: other"] {
            let dir = project();
            symlink("/dev/zero", dir.path().join("other")).unwrap();
            fs::write(dir.path().join(".yamllint"), format!("{setting}\n{RULES}"))
                .unwrap();
            assert_refused(check(dir.path(), &[]), REASON);
        }
    }

    #[test]
    fn are_refused_as_the_users_config() {
        for name in ["yamllint/config", "ryl/ryl.toml"] {
            let dir = project();
            let config = dir.path().join("user").join(name);
            fs::create_dir_all(config.parent().unwrap()).unwrap();
            make_pipe(&config);
            let (code, _, stderr) = run_with_deadline(
                ryl(dir.path())
                    .env("XDG_CONFIG_HOME", dir.path().join("user"))
                    .args(["check", "--no-cache"])
                    .arg(dir.path().join("a.yaml")),
            );
            assert_refused((code, stderr), REASON);
        }
    }

    #[test]
    fn are_refused_as_ignore_files_met_by_the_walk() {
        for name in [".gitignore", ".ignore", "sub/.gitignore", "sub/.ignore"] {
            let dir = project();
            fs::create_dir_all(dir.path().join("sub")).unwrap();
            fs::create_dir(dir.path().join(".git")).unwrap();
            symlink("/dev/zero", dir.path().join(name)).unwrap();
            let result = check(dir.path(), &["--enable", "trailing-spaces"]);
            assert!(result.1.contains(name), "{}", result.1);
            assert_refused(result, "ignore file is not a regular file");
        }
    }

    #[test]
    fn are_refused_as_git_files_met_by_the_walk() {
        let checkout = |git: &str, common: Option<&str>, device: &str| {
            let dir = project();
            let root = dir.path().canonicalize().unwrap();
            let sub = root.join("sub");
            fs::create_dir_all(sub.join("private")).unwrap();
            fs::create_dir_all(root.join("common/info")).unwrap();
            let git = git.replace("ROOT", root.to_str().unwrap());
            if !git.is_empty() {
                fs::write(sub.join(".git"), git).unwrap();
            }
            if let Some(common) = common {
                let common = common.replace("ROOT", root.to_str().unwrap());
                fs::write(sub.join("private/commondir"), common).unwrap();
            }
            if !device.is_empty() {
                let device = root.join(device);
                fs::create_dir_all(device.parent().unwrap()).unwrap();
                symlink("/dev/zero", device).unwrap();
            }
            check(&root, &["--enable", "trailing-spaces"])
        };
        let private = "gitdir: ROOT/sub/private\r\n";
        for (git, common, device) in [
            ("", None, "sub/.git/info/exclude"),
            (private, None, "sub/private/commondir"),
            (private, Some("../../common\n"), "common/info/exclude"),
            (private, Some("ROOT/common\n"), "common/info/exclude"),
            ("gitdir: ROOT/sub/kept\r", None, "sub/kept\r/commondir"),
        ] {
            assert_refused(checkout(git, common, device), REASON);
        }
        for (git, common, unread) in [
            (private, Some("../../common\n"), ""),
            (private, Some(""), "info/exclude"),
            ("not a worktree\n", None, ""),
        ] {
            let (code, stderr) = checkout(git, common, unread);
            assert_eq!(code, 0, "{stderr}");
        }
    }

    #[test]
    fn are_not_read_as_cache_batches() {
        let home = tempdir().unwrap();
        let project = home.path().join("project");
        let batches = project.join(".ryl_cache").join(env!("CARGO_PKG_VERSION"));
        fs::create_dir_all(&batches).unwrap();
        fs::write(project.join("a.yaml"), "a: b\n").unwrap();
        make_pipe(&batches.join("lint-other"));
        let (code, _, stderr) =
            run_with_deadline(ryl(home.path()).current_dir(&project).args([
                "check",
                "--enable",
                "trailing-spaces",
                ".",
            ]));
        assert_eq!(code, 0, "{stderr}");
    }

    #[test]
    fn are_not_read_as_format_cache_entries() {
        let home = tempdir().unwrap();
        let project = home.path().join("project");
        let entries = project.join(".ryl_cache").join(env!("CARGO_PKG_VERSION"));
        fs::create_dir(&project).unwrap();
        fs::write(project.join("a.yaml"), "a: b\n").unwrap();
        let format = || {
            let (code, _, stderr) = run_with_deadline(
                ryl(home.path())
                    .current_dir(&project)
                    .args(["format", "--check", "."]),
            );
            assert_eq!(code, 0, "{stderr}");
        };
        format();
        let entry = fs::read_dir(&entries).unwrap().next().unwrap();
        let entry = entry.unwrap().path();
        fs::remove_file(&entry).unwrap();
        make_pipe(&entry);
        format();
        assert_eq!(fs::read(&entry).unwrap(), b"clean\n");
    }

    #[test]
    fn are_refused_by_init_and_migration() {
        let dir = project();
        symlink("/dev/zero", dir.path().join("pyproject.toml")).unwrap();
        let (code, _, stderr) =
            run(ryl(dir.path()).current_dir(dir.path()).arg("init"));
        assert_refused((code, stderr), REASON);

        let dir = project();
        symlink("/dev/zero", dir.path().join("base.json")).unwrap();
        fs::write(
            dir.path().join("dprint.json"),
            r#"{"extends": "base.json", "yaml": {}}"#,
        )
        .unwrap();
        let (_, _, stderr) = run(ryl(dir.path()).current_dir(dir.path()).args([
            "--migrate-configs",
            "--migrate-root",
            ".",
        ]));
        assert!(stderr.contains(REASON), "{stderr}");
    }

    #[test]
    fn a_pipe_named_on_the_command_line_is_read_up_to_the_limit() {
        for (bytes, code) in [(0, 0), (4 * 1024 * 1024, 2)] {
            let dir = project();
            let config = format!("{RULES}# {}\n", "x".repeat(bytes));
            fs::write(dir.path().join("source"), config).unwrap();
            let output = Command::new("sh")
                .args([
                    "-c",
                    "cat source | \"$0\" check --no-cache -c /dev/stdin a.yaml",
                    env!("CARGO_BIN_EXE_ryl"),
                ])
                .current_dir(dir.path())
                .stderr(Stdio::piped())
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(code), "{stderr}");
        }
    }
}
